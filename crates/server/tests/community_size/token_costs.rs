//! What sending tokens cost the server, the app and the database: one
//! token by the size of its batch, and an hour's tokens for everybody at
//! once in a community of 3,000 devices and 50 channels, as after a ban.
//! And what a chain of keys costs, each sealed under the next.
//!
//! Only figures of a build with optimisation say something, and only where
//! nothing else runs:
//!
//! ```sh
//! cargo test -p moose-server --release --test community_size -- \
//!     --ignored --nocapture token_costs
//! ```
//!
//! MOOSE_TOKEN_DEVICES (default 3000) changes how many devices there are.

use super::*;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use moose_core::keys::random_bytes;
use moose_core::tokens::{self, Blinded, Class, Issued, MAX_BATCH, TokenKey};
use sqlx::Row;
use std::hint::black_box;
use voprf::{BlindedElement, PoprfServer, Ristretto255};

const CHANNELS: usize = 50;
/// Batches one request may ask for.
const BATCHES: usize = 256;
/// Devices that do something at the same time where as much as possible is to
/// be done, and where the processors are to have room.
const MANY: usize = 64;
const FEW: usize = 8;
/// Changes of a channel's key in a busy day.
const COMMITS_A_DAY: usize = 100;

type Batch = (Class, u64, usize);

/// An hour's tokens of one device: class, channel and how many.
fn hour(channels: &[u64]) -> Vec<Batch> {
    let each = [
        (Class::Send, 4),
        (Class::Control, 1),
        (Class::SendFiles, 1),
        (Class::Read, 1),
        (Class::ReadOlder, 1),
    ];
    let of_channels = each
        .iter()
        .flat_map(|&(class, n)| channels.iter().map(move |&c| (class, c, n)));
    let of_space = [(Class::Mention, 3), (Class::Upload, 8)];
    of_channels
        .chain(of_space.map(|(class, n)| (class, 0, n)))
        .collect()
}

/// The requests that ask for `batches`, with the same inputs in each.
fn requests(batches: &[Batch], inputs: &Blinded) -> Vec<Request> {
    let batch = |&(class, channel, n): &Batch| pb::TokenBatch {
        class: class.to_u32(),
        channel,
        blinded: inputs.blinded[..n].to_vec(),
    };
    let request = |some: &[Batch]| {
        Request::GetSendTokens(pb::GetSendTokens {
            batches: some.iter().map(batch).collect(),
            places: vec![],
        })
    };
    batches.chunks(BATCHES).map(request).collect()
}

fn asked_bytes(request: &Request) -> usize {
    let frame = pb::ClientFrame {
        request_id: 100,
        space: 0,
        request: Some(request.clone()),
    };
    frame.encoded_len()
}

fn answered_bytes(reply: &Reply) -> usize {
    let response = pb::Response {
        request_id: 100,
        result: Some(reply.clone()),
    };
    let frame = pb::ServerFrame {
        frame: Some(Frame::Response(response)),
        ..Default::default()
    };
    frame.encoded_len()
}

/// An hour's tokens are fetched by every device whether it writes or not, so
/// what they weigh is what each pays for being there.
#[test]
fn an_hour_of_tokens_is_small_on_the_wire() {
    let key = TokenKey::generate();
    let channels: Vec<u64> = (1_000..1_000 + CHANNELS as u64).collect();
    let batches = hour(&channels);
    let inputs = Blinded::new(8);
    let asked: usize = requests(&batches, &inputs).iter().map(asked_bytes).sum();
    let answers = batches.chunks(BATCHES).map(|some| {
        let batch = |&(class, channel, n): &Batch| {
            let info = tokens::info(0, class, channel, (1_000, 1), 500_000);
            let issued = key.issue(&info, &inputs.blinded[..n]).unwrap();
            pb::IssuedTokens {
                evaluated: issued.evaluated,
                proof: issued.proof,
                ..Default::default()
            }
        };
        answered_bytes(&Reply::SendTokens(pb::SendTokens {
            key: key.public().to_vec(),
            rights: 1_000,
            ended: 1,
            period: 500_000,
            batches: some.iter().map(batch).collect(),
            places: vec![],
        }))
    });
    let answered: usize = answers.sum();
    assert!(
        asked + answered < 48 * 1024,
        "{asked} bytes asked and {answered} answered"
    );
}

/// Microseconds for each of `of` things done in `time`.
fn micros(time: Duration, of: usize) -> f64 {
    time.as_secs_f64() * 1e6 / of as f64
}

/// A batch of any size evaluated as the server does, which itself takes no
/// more than [`MAX_BATCH`].
fn issue(key: &TokenKey, info: &[u8], blinded: &[Vec<u8>]) -> Issued {
    if blinded.len() <= MAX_BATCH {
        return key.issue(info, blinded).unwrap();
    }
    let server = PoprfServer::<Ristretto255>::deserialize(&key.secret()).unwrap();
    let elements: Vec<_> = blinded
        .iter()
        .map(|b| BlindedElement::deserialize(b).unwrap())
        .collect();
    let result = server
        .batch_blind_evaluate(&mut rand_core::OsRng, &elements, Some(info))
        .unwrap();
    let evaluated = result.messages.iter().map(|m| m.serialize().to_vec());
    Issued {
        evaluated: evaluated.collect(),
        proof: result.proof.serialize().to_vec(),
        ..Default::default()
    }
}

/// How long blinding, issuing and unblinding each batch of `sizes` takes, in
/// all, and then checking every token.
fn worked(key: &TokenKey, sizes: impl Iterator<Item = usize>) -> [Duration; 4] {
    let info = tokens::info(0, Class::Send, 1_000, (1_000, 1), 500_000);
    let mut spent = [Duration::ZERO; 4];
    for size in sizes {
        let began = Instant::now();
        let blinded = Blinded::new(size);
        spent[0] += began.elapsed();
        let began = Instant::now();
        let issued = issue(key, &info, &blinded.blinded);
        spent[1] += began.elapsed();
        let began = Instant::now();
        let tokens = blinded
            .finish(&key.public(), &info, &issued.evaluated, &issued.proof)
            .unwrap();
        spent[2] += began.elapsed();
        let began = Instant::now();
        assert!(tokens.iter().all(|t| key.check(&info, t)));
        spent[3] += began.elapsed();
    }
    spent
}

fn one_token_by_batch() {
    let key = TokenKey::generate();
    eprintln!("microseconds a token on one core: batch, blind, issue, finish, check");
    for size in [1, 4, 16, 64, 256, 1_000] {
        let rounds = 2_000usize.div_ceil(size);
        let spent = worked(&key, std::iter::repeat_n(size, rounds));
        let [blind, issue, finish, check] = spent.map(|time| micros(time, rounds * size));
        eprintln!("  {size:>5} {blind:>8.1} {issue:>8.1} {finish:>8.1} {check:>8.1}");
    }
    let batches = hour(&[1; CHANNELS]);
    let [blind, issue, finish, _] = worked(&key, batches.iter().map(|b| b.2));
    eprintln!(
        "an hour's: {} tokens in {} batches, {:.1?} for the app and {issue:.1?} for the server",
        batches.iter().map(|b| b.2).sum::<usize>(),
        batches.len(),
        blind + finish
    );
    let info = tokens::info(0, Class::Send, 1_000, (1_000, 1), 500_000);
    let blinded = Blinded::new(4);
    eprint!("tokens issued a second in batches of 4, by threads:");
    for threads in [1, 2, 4, 8, 16] {
        let until = Instant::now() + Duration::from_millis(500);
        let count = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    while Instant::now() < until {
                        black_box(key.issue(&info, &blinded.blinded).unwrap());
                        count.fetch_add(4, Ordering::Relaxed);
                    }
                });
            }
        });
        eprint!(" {threads}: {},", count.into_inner() * 2);
    }
    eprintln!();
}

/// The cipher that seals a channel's key before under `key`, its key after.
fn link_cipher(key: &[u8; 32]) -> XChaCha20Poly1305 {
    let mut derived = [0; 32];
    hkdf::Hkdf::<sha2::Sha256>::new(None, key)
        .expand(b"a key before", &mut derived)
        .unwrap();
    XChaCha20Poly1305::new(&derived.into())
}

/// A year of one channel's keys, each sealed under the next, and the walk
/// from the newest to the oldest. Returns how long one sealed is.
fn a_year_of_keys() -> usize {
    let steps = COMMITS_A_DAY * 365;
    let bound = |step: usize| {
        let mut bound = [7; 40];
        bound[..8].copy_from_slice(&step.to_be_bytes());
        bound
    };
    let first = random_bytes::<32>();
    let mut newest = first;
    let mut links = Vec::with_capacity(steps);
    let began = Instant::now();
    for step in 0..steps {
        let (after, nonce) = (random_bytes::<32>(), random_bytes::<24>());
        let (msg, aad) = (&newest[..], &bound(step)[..]);
        let sealed = link_cipher(&after)
            .encrypt(XNonce::from_slice(&nonce), Payload { msg, aad })
            .unwrap();
        links.push([&nonce[..], &sealed].concat());
        newest = after;
    }
    let sealing = micros(began.elapsed(), steps);
    let began = Instant::now();
    for (step, link) in links.iter().enumerate().rev() {
        let (msg, aad) = (&link[24..], &bound(step)[..]);
        let before = link_cipher(&newest)
            .decrypt(XNonce::from_slice(&link[..24]), Payload { msg, aad })
            .unwrap();
        newest = before.try_into().unwrap();
    }
    let walk = began.elapsed();
    assert_eq!(newest, first);
    // A channel and two epochs in up to 2 and 3 bytes, and each field's head.
    let wire = (1 + 2) + 2 * (1 + 3) + (2 + links[0].len()) + 2;
    eprintln!(
        "keys: {sealing:.1} us to seal one, {:.1} to open; {steps} steps back in {walk:.1?}; \
         {wire} bytes each sent, {} KB for that walk",
        micros(walk, steps),
        steps * wire / 1000
    );
    links[0].len()
}

/// The server's and the database's work so far.
struct Work {
    server: f64,
    database: Option<f64>,
    wal: i64,
    writes: i64,
}

impl Work {
    async fn so_far(pool: &PgPool, moosed: &Moosed) -> Self {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", moosed.process.id())).unwrap();
        let fields = stat.rsplit(')').next().unwrap().split_whitespace();
        // In user and system mode, hundredths of a second.
        let ticks = fields.skip(11).take(2).map(|t| t.parse::<f64>().unwrap());
        let row = sqlx::query(
            "SELECT (pg_current_wal_lsn() - '0/0')::bigint,
                 pg_snapshot_xmax(pg_current_snapshot())::text::bigint",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        // Known where the database has a container of its own.
        let usage: Result<String, _> =
            sqlx::query_scalar("SELECT pg_read_file('/sys/fs/cgroup/cpu.stat')")
                .fetch_one(pool)
                .await;
        let usage = usage.ok().and_then(|stat| {
            let line = stat.lines().next()?.strip_prefix("usage_usec ")?;
            line.parse::<f64>().ok()
        });
        Self {
            server: ticks.sum::<f64>() / 100.0,
            database: usage.map(|usec| usec / 1e6),
            wal: row.get(0),
            writes: row.get(1),
        }
    }

    async fn since(before: &Self, pool: &PgPool, moosed: &Moosed) -> String {
        let now = Self::so_far(pool, moosed).await;
        let database = now.database.zip(before.database);
        let database = database.map_or("?".into(), |(now, then)| format!("{:.1}", now - then));
        format!(
            "{:.1} s of processor for moosed, {database} for PostgreSQL; \
             {:.1} MB of WAL in {} transactions",
            now.server - before.server,
            (now.wal - before.wal) as f64 / 1e6,
            now.writes - before.writes
        )
    }
}

/// Every one of `devices` fetches what `asked` asks for, `at_once` of
/// them at a time; every batch is to be given.
async fn all_fetch(
    name: &str,
    (pool, moosed): (&PgPool, &Moosed),
    devices: &[mpsc::UnboundedSender<Asked>],
    asked: &[Request],
    at_once: usize,
) {
    // What was given free and charged counts for one hour's tokens.
    sqlx::query("TRUNCATE free_tokens, allowances")
        .execute(pool)
        .await
        .unwrap();
    let before = Work::so_far(pool, moosed).await;
    let bytes = AtomicUsize::new(0);
    let began = Instant::now();
    let bytes_answered = &bytes;
    futures_util::stream::iter(devices)
        .for_each_concurrent(at_once, async |device| {
            for request in asked {
                let reply = ask(device, request.clone()).await;
                let Reply::SendTokens(given) = &reply else {
                    panic!("unexpected reply {reply:?}");
                };
                assert!(given.batches.iter().all(|b| !b.evaluated.is_empty()));
                bytes_answered.fetch_add(answered_bytes(&reply), Ordering::Relaxed);
            }
        })
        .await;
    let took = began.elapsed();
    eprintln!(
        "{name}: {} devices, {at_once} at once, in {took:.1?}, each {} requests, {} bytes asked and {} answered; {}",
        devices.len(),
        asked.len(),
        asked.iter().map(asked_bytes).sum::<usize>(),
        bytes.into_inner() / devices.len(),
        Work::since(&before, pool, moosed).await
    );
}

/// What rows of sealed keys take, in a table as the server would keep them.
async fn keys_stored(pool: &PgPool, moosed: &Moosed, sealed: usize) {
    let create = "CREATE TABLE keys_before (space BIGINT, channel BIGINT, from_epoch BIGINT,
         to_epoch BIGINT, sealed BYTEA, PRIMARY KEY (space, channel, to_epoch))";
    sqlx::query(create).execute(pool).await.unwrap();
    let before = Work::so_far(pool, moosed).await;
    let commits = 1_000;
    let mut times = Vec::new();
    for epoch in 0..commits {
        let began = Instant::now();
        sqlx::query(
            "INSERT INTO keys_before
             SELECT 0, c, $1, $1 + 1, decode(repeat('5a', $2), 'hex') FROM generate_series(1, $3) c",
        )
        .bind(epoch)
        .bind(sealed as i32)
        .bind(CHANNELS as i32)
        .execute(pool)
        .await
        .unwrap();
        times.push(began.elapsed());
    }
    let size: i64 = sqlx::query_scalar("SELECT pg_total_relation_size('keys_before')")
        .fetch_one(pool)
        .await
        .unwrap();
    eprintln!(
        "keys stored, {CHANNELS} channels a commit: {}; {} bytes a row with its index; \
         {commits} commits: {}",
        median_and_worst(times),
        size / (commits * CHANNELS as i64),
        Work::since(&before, pool, moosed).await
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: run it by name, in release and alone, when tokens or their amounts change"]
async fn what_tokens_cost() {
    one_token_by_batch();
    let sealed = a_year_of_keys();

    // A community of so many members with a device each, and its channels.
    let count: usize =
        std::env::var("MOOSE_TOKEN_DEVICES").map_or(3000, |v| v.parse().expect("a whole number"));
    let database = empty_database().await;
    let pool = moose_server::db::connect(&database).await.unwrap();
    let began = Instant::now();
    let server = TestServer::start_configured(pool.clone(), |c| c.behind_proxy = true).await;
    let owner = Person::new();
    let (mut client, _) = Client::login(&server, &owner).await;
    let token = server.claim_token.clone().unwrap();
    client
        .submit_with_token(found(&owner), &token)
        .await
        .unwrap();
    let mut channels = Vec::new();
    for n in 0..CHANNELS {
        let change = Change::CreateChannel(pb::CreateChannel {
            name: format!("channel-{n}"),
            ..Default::default()
        });
        let entry = client.entry(owner.signer(), change).await;
        channels.push(client.submit(entry).await.unwrap().sequence);
        // A connection makes 20 requests a second.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let entry = client.entry(owner.signer(), invite(b"size")).await;
    client.submit(entry).await.unwrap();
    drop(client);
    let people: Vec<Person> = (0..count).map(|_| Person::new()).collect();
    let sign_in = async |at: &TestServer, index: usize| {
        let person = &people[index];
        let (client, ready) = Client::login_from(at, person, Some(&address(index))).await;
        ready.unwrap();
        client
    };
    for (index, person) in people.iter().enumerate() {
        let mut joining = sign_in(&server, index).await;
        let entry = joining.entry(person.signer(), join(person, b"size")).await;
        joining.submit(entry).await.unwrap();
    }
    server.stop().await;
    let moosed = Moosed::start(&database).await;
    let mut at = TestServer::start().await;
    at.addr = moosed.addr;
    let arrivals = Arc::new(Arrivals::default());
    let mut devices = Vec::with_capacity(count);
    for first in (0..count).step_by(MANY) {
        let some = (first..count.min(first + MANY)).map(|index| sign_in(&at, index));
        let some = futures_util::future::join_all(some).await;
        devices.extend(
            some.into_iter()
                .map(|c| keep_open(c, arrivals.clone(), false)),
        );
    }
    eprintln!("{count} devices ready in {:.0?}", began.elapsed());

    let asked = requests(&hour(&channels), &Blinded::new(8));
    let on = (&pool, &moosed);
    all_fetch("an hour's tokens", on, &devices, &asked, MANY).await;

    // A ban makes them all void: everybody who stays fetches again.
    let (mut client, _) = Client::login(&at, &owner).await;
    let ban = Change::Ban(pb::Ban {
        member: people[count - 1].id().to_vec(),
        ..Default::default()
    });
    let entry = client.entry(owner.signer(), ban).await;
    client.submit(entry).await.unwrap();
    let staying = &devices[..count - 1];
    all_fetch("the same after a ban", on, staying, &asked, FEW).await;

    // As where somebody wrote.
    let more = requests(&[(Class::Send, channels[0], 16)], &Blinded::new(16));
    all_fetch("16 more in one channel", on, staying, &more, FEW).await;

    keys_stored(&pool, &moosed, sealed).await;
}
