//! What one person, one network and one other server may take of this
//! server, so that nobody's use, meant or not, stops the others'.

mod common;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::kept::*;
use common::*;
use moose_core::account::Suite;
use moose_core::address::Host;
use moose_server::config::LiveKitConfig;
use opaque_ke::ClientRegistration;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

fn url(server: &TestServer, path: &str) -> String {
    format!("http://{}{path}", server.addr)
}

/// A channel `person` may post in, in the space `client` has open.
async fn channel(person: &Person, client: &mut Client) -> u64 {
    let change = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    let entry = client.entry(&person.identity, change).await;
    client.submit(entry).await.unwrap().sequence
}

/// A conversation that `person`, with account `name` here, has here, open,
/// and its channel.
async fn own_conversation(server: &TestServer, person: &Person, name: &str) -> (Client, u64) {
    let (mut client, _) = Client::login(server, person).await;
    make_home_account(server, person, name).await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    let founding = found_conversation(person, pb::SpaceKind::Group);
    client.submit(founding).await.unwrap();
    let channel = channel(person, &mut client).await;
    (client, channel)
}

fn upload(channel: u64, size: u64) -> pb::CreateUpload {
    pb::CreateUpload {
        channel,
        size,
        read_hash: vec![1; 32],
        payment: None,
    }
}

async fn create_upload(client: &mut Client, c: pb::CreateUpload) -> Result<(), pb::Error> {
    client.request(Request::CreateUpload(c)).await.map(drop)
}

// -- File space -------------------------------------------------------------

#[tokio::test]
async fn an_account_takes_a_share_of_the_file_space_and_never_the_community_s() {
    let (server, owner, mut community) = founded_with(|c| c.media_max_gb = 1).await;
    let general = channel(&owner, &mut community).await;
    // 805 MB may be used outside the community, 604 MB of it by people who
    // aren't members. Such an account holds at most a quarter of what it
    // leaves free there.
    let mut held = 0_i64;
    for n in 0..8 {
        let person = Person::new();
        let (mut client, chat) = own_conversation(&server, &person, &format!("p{n}")).await;
        let mut own = 0_i64;
        for _ in 0..20 {
            match create_upload(&mut client, upload(chat, 20_000_000)).await {
                Ok(_) => own += 20_000_000,
                Err(e) => {
                    assert_eq!(code(&e), ErrorCode::Unavailable);
                    assert!(
                        e.message.starts_with("You've used your share"),
                        "{}",
                        e.message
                    );
                    break;
                }
            }
        }
        assert!(own > 0, "account {n} could keep no file at all");
        held += own;
        assert!(own <= (604_000_000 - held) / 4, "account {n} holds {own}");
    }
    // However many they are, a member of the community has room there,
    let grow = "UPDATE blobs SET size = size + $1 WHERE id = (SELECT id FROM blobs LIMIT 1)";
    sqlx::query(grow)
        .bind(604_000_000 - held)
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE media_usage SET bytes = 604000000")
        .execute(&server.pool)
        .await
        .unwrap();
    let shares = &server.app.media.shares;
    shares.read(Duration::ZERO).await.unwrap();
    let (mut late, theirs) = own_conversation(&server, &Person::new(), "late").await;
    let e = create_upload(&mut late, upload(theirs, 1_000)).await;
    assert_eq!(
        e.unwrap_err().message,
        "This server is out of space for files. Ask its owner for more room."
    );
    let (mut mine, chat) = own_conversation(&server, &owner, "owner").await;
    for _ in 0..4 {
        create_upload(&mut mine, upload(chat, 20_000_000))
            .await
            .unwrap();
    }
    // and whatever is kept outside it, the community has its quarter.
    sqlx::query(grow)
        .bind(200_000_000_i64)
        .execute(&server.pool)
        .await
        .unwrap();
    shares.read(Duration::ZERO).await.unwrap();
    let e = create_upload(&mut mine, upload(chat, 1_000))
        .await
        .unwrap_err();
    assert_eq!(
        e.message,
        "This server is out of space for files. Ask its owner for more room."
    );
    for _ in 0..2 {
        let file = upload(general, 99_000_000);
        create_upload(&mut community, file).await.unwrap();
    }
}

#[tokio::test]
async fn uploads_that_are_refused_count_against_no_share() {
    let (server, _, _community) = founded_with(|c| c.media_max_gb = 1).await;
    // With files from elsewhere, so that shares are judged by who holds what.
    sqlx::raw_sql(
        "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                            read_hash, complete, created_at)
         VALUES (decode(repeat('07', 16), 'hex'), 7, 1, '\\x02', 100000000, '\\x00', 0,
                 decode(repeat('00', 32), 'hex'), true, extract(epoch FROM now())::bigint);
         UPDATE media_usage SET bytes = 100000000",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let person = Person::new();
    let (mut client, chat) = own_conversation(&server, &person, "person").await;
    for _ in 0..moose_server::media::MAX_UNATTACHED {
        create_upload(&mut client, upload(chat, 1_000))
            .await
            .unwrap();
    }
    // Of the 462 MB left, with one such upload they would hold their share.
    server.app.media.shares.read(Duration::ZERO).await.unwrap();
    for _ in 0..3 {
        let e = create_upload(&mut client, upload(chat, 60_000_000)).await;
        assert_eq!(code(&e.unwrap_err()), ErrorCode::RateLimited);
    }
}

/// Sent files of a conversation don't say who uploaded them, so they count
/// against the person hosting it: neither they nor someone they invited
/// gets past a share by sending what they upload.
#[tokio::test]
async fn sent_files_count_against_the_conversation_s_host() {
    guests_fill_only_their_share(false).await;
}

/// Nor does someone who isn't a member fill a member's far larger share.
#[tokio::test]
async fn a_guest_s_sent_files_leave_a_member_s_share_to_the_member() {
    guests_fill_only_their_share(true).await;
}

async fn guests_fill_only_their_share(of_member: bool) {
    let (server, owner, _community) = founded_with(|c| c.media_max_gb = 1).await;
    let guest = Person::new();
    let host = if of_member { owner } else { Person::new() };
    let (mut hosts, chat) = own_conversation(&server, &host, "host").await;
    let space = hosts.space;
    let entry = hosts
        .entry(&host.identity, invite_for(b"for-guest", &guest))
        .await;
    hosts.submit(entry).await.unwrap();
    let (mut guests, own) = own_conversation(&server, &guest, "guest").await;
    let own_space = guests.space;
    guests.open_space(space).await.unwrap();
    let entry = guests
        .entry(&guest.identity, join(&guest, b"for-guest"))
        .await;
    guests.submit(entry).await.unwrap();

    // Of the 562 MB there, one who isn't a member holds a quarter of what
    // is left free: with 20 MB files, five.
    let mut sent = 0;
    let full = loop {
        match create_upload(&mut guests, upload(chat, 20_000_000)).await {
            Ok(()) => sent += 1,
            Err(e) => break e,
        }
        // As sending it leaves it.
        sqlx::query(
            "WITH sent AS (
                 INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
                 VALUES ($1, $2, '', 1, '\\x02', 1700000000, false) RETURNING id)
             UPDATE blobs SET complete = true, attached_at = 1, uploader = '', message = sent.id
             FROM sent WHERE attached_at IS NULL",
        )
        .bind(space as i64)
        .bind(chat as i64)
        .execute(&server.pool)
        .await
        .unwrap();
        server.app.media.shares.read(Duration::ZERO).await.unwrap();
        assert!(sent < 30, "sent files count against nobody");
    };
    assert_eq!(sent, 5);
    assert_eq!(
        full.message,
        if of_member {
            "This conversation has no room left for files from people who aren't members of this server's community."
        } else {
            "The person hosting this conversation has no room left for files on this server."
        }
    );
    let e = create_upload(&mut hosts, upload(chat, 20_000_000)).await;
    if of_member {
        e.unwrap();
    } else {
        assert!(e.unwrap_err().message.starts_with("You've used your share"));
    }
    // The guest's own share is untouched, in a conversation of theirs.
    guests.open_space(own_space).await.unwrap();
    create_upload(&mut guests, upload(own, 20_000_000))
        .await
        .unwrap();
}

/// What someone uploads and hasn't sent counts against them wherever it is.
#[tokio::test]
async fn files_not_sent_yet_count_against_who_uploads_them() {
    let (server, owner, _community) = founded_with(|c| c.media_max_gb = 1).await;
    // The owner is a member, and may hold far more than the guest.
    let guest = Person::new();
    let (mut hosts, chat) = own_conversation(&server, &owner, "owner").await;
    let entry = hosts
        .entry(&owner.identity, invite_for(b"for-guest", &guest))
        .await;
    hosts.submit(entry).await.unwrap();
    let (mut guests, _) = Client::login(&server, &guest).await;
    guests.open_space(hosts.space).await.unwrap();
    let entry = guests
        .entry(&guest.identity, join(&guest, b"for-guest"))
        .await;
    guests.submit(entry).await.unwrap();
    for _ in 0..5 {
        create_upload(&mut guests, upload(chat, 20_000_000))
            .await
            .unwrap();
        server.app.media.shares.read(Duration::ZERO).await.unwrap();
    }
    let e = create_upload(&mut guests, upload(chat, 20_000_000)).await;
    assert!(e.unwrap_err().message.starts_with("You've used your share"));
    create_upload(&mut hosts, upload(chat, 20_000_000))
        .await
        .unwrap();
}

#[tokio::test]
async fn copies_from_one_server_leave_room_for_another_s() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.media_max_gb = 1;
        // Nothing follows the copy below, whose server doesn't exist.
        c.hub_moves = false;
        c.replicas = false;
    })
    .await;
    // A conversation copied from b.test, with 340 MB of files: more than
    // is left free of the 562 MB outside the community for copies.
    sqlx::raw_sql(
        "INSERT INTO spaces (id, creator, kind, landed, replica, moved_from, moved_space)
         VALUES (7, decode(repeat('01', 32), 'hex'), 2, false, true, 'b.test', 7);
         INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                            read_hash, complete, created_at)
         VALUES (decode(repeat('07', 16), 'hex'), 7, 1, '\\x02', 340000000, '\\x00', 0,
                 decode(repeat('00', 32), 'hex'), true, extract(epoch FROM now())::bigint);
         UPDATE media_usage SET bytes = 340000000",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let media = &server.app.media;
    media.shares.read(Duration::ZERO).await.unwrap();
    assert!(!media.takes_copies("b.test", None, 0).await.unwrap());
    assert!(media.takes_copies("c.test", None, 0).await.unwrap());
    // For a member of the community, they may use what is kept for members.
    let member = Person::new().id();
    let for_member = media.takes_copies("b.test", Some(&member), 0);
    assert!(for_member.await.unwrap());
}

/// A server whose conversations held more than their part of the cap when
/// the parts came goes on taking files for a month, then no more.
#[tokio::test]
async fn files_over_their_part_before_there_was_one_are_refused_a_month_later() {
    let (mut server, _, _community) = founded_with(|c| c.media_max_gb = 1).await;
    let db = server.pool.clone();
    let someone = Person::new();
    let (mut client, chat) = own_conversation(&server, &someone, "someone").await;
    sqlx::query(
        "WITH sent AS (
             INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
             VALUES ($1, $2, '\\x01', 1, '\\x02', 1700000000, false) RETURNING id)
         INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                            read_hash, complete, created_at, attached_at, message)
         SELECT decode(repeat('07', 16), 'hex'), $1, $2, $3, 900000000, '\\x00', 1,
                decode(repeat('00', 32), 'hex'), true, 0, 1, id FROM sent",
    )
    .bind(client.space as i64)
    .bind(chat as i64)
    .bind(someone.id().as_bytes().as_slice())
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE media_usage SET bytes = 900000000")
        .execute(&server.pool)
        .await
        .unwrap();
    server.app.media.shares.read(Duration::ZERO).await.unwrap();
    create_upload(&mut client, upload(chat, 10_000_000))
        .await
        .unwrap();
    // Of what is left now, nobody takes more than a share.
    let e = create_upload(&mut client, upload(chat, 40_000_000)).await;
    assert!(e.unwrap_err().message.starts_with("You've used your share"));

    let space = client.space;
    let month_ago = moose_server::gateway::now_seconds() - 31 * 24 * 3600;
    let since = server.app.config.media_dir.join(".parts-since");
    assert!(since.exists());
    stop(&mut server);
    let server = TestServer::start_configured(db, |c| {
        c.media_max_gb = 1;
        std::fs::write(c.media_dir.join(".parts-since"), month_ago.to_string()).unwrap();
    })
    .await;
    let (mut client, _) = Client::login(&server, &someone).await;
    client.open_space(space).await.unwrap();
    let e = create_upload(&mut client, upload(chat, 1_000)).await;
    assert_eq!(
        e.unwrap_err().message,
        "This server is out of space for files. Ask its owner for more room."
    );
}

#[tokio::test]
async fn an_upload_takes_more_of_the_hour_s_allowance_as_space_runs_out() {
    let (server, owner, mut community) = founded_with(|c| c.media_max_gb = 20).await;
    let general = channel(&owner, &mut community).await;
    let file = || upload(general, 20_000_000);
    for used in [0, 19_900_000_000_i64] {
        sqlx::query("UPDATE media_usage SET bytes = $1")
            .bind(used)
            .execute(&server.pool)
            .await
            .unwrap();
        create_upload(&mut community, file()).await.unwrap();
    }
    let e = create_upload(&mut community, file()).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::RateLimited);
}

// -- Pushes -----------------------------------------------------------------

/// A push service that answers after `delay` and tells when it was asked.
async fn push_service(delay: Duration) -> (String, tokio::sync::mpsc::UnboundedReceiver<Instant>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let app = axum::Router::new().fallback(move || {
        let tx = tx.clone();
        async move {
            let _ = tx.send(Instant::now());
            tokio::time::sleep(delay).await;
            axum::http::StatusCode::CREATED
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/push"), rx)
}

/// A session of `name`'s on the server, for `device` if given.
async fn session(server: &TestServer, name: &str, device: Option<&Person>) -> String {
    let token: [u8; 32] = moose_server::random_bytes();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at, device_key)
         VALUES ($1, $2, now() + interval '30 days', $3)",
    )
    .bind(Sha256::digest(token).as_slice())
    .bind(name)
    .bind(device.map(|p| p.device.public().to_vec()))
    .execute(&server.pool)
    .await
    .unwrap();
    B64.encode(token)
}

/// Has `session`'s device pushed at `endpoint`.
async fn subscribe(server: &TestServer, session: &str, endpoint: &str) {
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    let key = p256::SecretKey::random(&mut rand_core::OsRng).public_key();
    let body = json!({
        "endpoint": endpoint,
        "p256dh": B64.encode(key.to_encoded_point(false).as_bytes()),
        "auth": B64.encode([1u8; 16]),
    });
    let answer = reqwest::Client::new()
        .put(url(server, "/v1/push/subscription"))
        .bearer_auth(session)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 204);
}

#[tokio::test]
async fn one_account_s_devices_never_hold_up_another_s_pushes() {
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.push_any_endpoint = true).await;
    let http = reqwest::Client::new();
    let (many, one) = (Person::new(), Person::new());
    for (person, name) in [(&many, "many"), (&one, "one")] {
        Client::login(&server, person).await;
        make_home_account(&server, person, name).await;
    }
    // An account links 64 devices, each pushed through a service that
    // never answers in time.
    let first = session(&server, "many", Some(&many)).await;
    let (slow, mut slow_asked) = push_service(Duration::from_secs(60)).await;
    let mut wakes = Vec::new();
    for _ in 0..64 {
        let device = B64.encode(Person::new().device.public().to_vec());
        let made: Value = http
            .post(url(&server, "/v1/account/sessions"))
            .bearer_auth(&first)
            .json(&json!({ "device_key": device }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let made = made["token"].as_str().unwrap();
        subscribe(&server, made, &slow).await;
        let wake: Value = http
            .post(url(&server, "/v1/push/tokens"))
            .bearer_auth(made)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        wakes.push(json!({ "token": wake["token"], "kind": "message" }));
    }
    let (kept, asks_still): (i64, bool) = sqlx::query_as(
        "SELECT count(*), bool_or(token_hash = $1) FROM account_sessions WHERE name = 'many'",
    )
    .bind(Sha256::digest(B64.decode(&first).unwrap()).as_slice())
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!((kept, asks_still), (50, true), "the one in use is kept");

    let (fast, mut asked) = push_service(Duration::ZERO).await;
    subscribe(&server, &session(&server, "one", None).await, &fast).await;
    let answer = http
        .post(url(&server, "/v1/push/wake"))
        .json(&json!({ "wakes": wakes }))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    tokio::time::timeout(Duration::from_secs(5), slow_asked.recv())
        .await
        .expect("the slow service is asked too");
    let pushed = Instant::now();
    server
        .app
        .push
        .wake_account(&server.pool, "one", moose_server::push::Kind::Message)
        .await;
    let at = tokio::time::timeout(Duration::from_secs(30), asked.recv())
        .await
        .unwrap()
        .unwrap();
    let waited = at.duration_since(pushed);
    assert!(waited < Duration::from_secs(3), "it waited {waited:?}");
}

// -- Other servers ----------------------------------------------------------

/// How another server misbehaves towards the one asking it.
#[derive(Clone, Copy)]
enum Bad {
    /// Says how far its conversations got only after 8 seconds.
    Slow,
    /// Lists one more message id for ever.
    Endless,
    /// Nothing: how often it is asked for message ids is counted.
    Counted(&'static AtomicUsize),
    /// Sends a relay stream all but the end of the largest frame.
    HalfFrame(&'static AtomicUsize),
    /// Refuses the first five requests for files for now, naming a second to
    /// wait.
    Busy(&'static AtomicUsize),
    /// Never answers a request for a file.
    NoFile,
    /// Refuses some requests for now, naming `WAIT_NAMED`.
    Later(&'static Refusing),
}

/// Which requests a server refuses, whether it does now, and when it did.
struct Refusing {
    path: &'static str,
    now: AtomicBool,
    refused: Mutex<Vec<Instant>>,
}

impl Refusing {
    const fn new(path: &'static str, now: bool) -> Self {
        Refusing {
            path,
            now: AtomicBool::new(now),
            refused: Mutex::new(Vec::new()),
        }
    }
}

/// Longer than a server waits before it asks again one that names no time:
/// 2 seconds after its first failure to follow it, 5 while it copies.
const WAIT_NAMED: Duration = Duration::from_secs(8);

fn refused_for_now(wait: Duration) -> String {
    let body = r#"{"code":"RATE_LIMITED","message":"Slow down.","reference":""}"#;
    let (wait, length) = (wait.as_secs(), body.len());
    format!(
        "HTTP/1.1 429 Too Many Requests\r\nretry-after: {wait}\r\ncontent-length: {length}\r\n\r\n{body}"
    )
}

/// Passes requests from `listener` on to `target`, but for what is `bad`.
fn front(listener: TcpListener, target: SocketAddr, bad: Bad) {
    tokio::spawn(async move {
        while let Ok((inbound, _)) = listener.accept().await {
            tokio::spawn(passed_on(inbound, target, bad));
        }
    });
}

async fn passed_on(inbound: TcpStream, target: SocketAddr, bad: Bad) -> std::io::Result<()> {
    let outbound = TcpStream::connect(target).await?;
    let (mut from_client, to_client) = inbound.into_split();
    let (mut from_server, mut to_server) = outbound.into_split();
    let to_client = Arc::new(tokio::sync::Mutex::new(to_client));
    let back = to_client.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65536];
        while let Ok(n @ 1..) = from_server.read(&mut buf).await {
            if back.lock().await.write_all(&buf[..n]).await.is_err() {
                return;
            }
        }
    });
    let mut buf = vec![0u8; 65536];
    loop {
        let n = from_client.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
        let line = text.lines().next().unwrap_or_default();
        match bad {
            Bad::Slow if line.starts_with("GET /v1/peer/heads") => {
                tokio::time::sleep(Duration::from_secs(8)).await;
            }
            Bad::Endless if line.contains("/message-ids?after=") => {
                let after = line.split("after=").nth(1).unwrap();
                let next: u64 = after.split(' ').next().unwrap().parse::<u64>().unwrap() + 1;
                let body = pb::PeerMessageIds {
                    through: next,
                    ids: vec![next],
                }
                .encode_to_vec();
                let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len());
                let answer = [head.into_bytes(), body].concat();
                tokio::time::sleep(Duration::from_millis(50)).await;
                to_client.lock().await.write_all(&answer).await?;
                continue;
            }
            Bad::Counted(asked) if line.contains("/message-ids?after=") => {
                asked.fetch_add(1, Ordering::SeqCst);
            }
            Bad::NoFile if line.contains("/blobs/") => continue,
            Bad::Busy(asked)
                if line.contains("/blobs/") && asked.fetch_add(1, Ordering::SeqCst) < 5 =>
            {
                let answer = refused_for_now(Duration::from_secs(1));
                to_client.lock().await.write_all(answer.as_bytes()).await?;
                continue;
            }
            Bad::Later(some) if line.contains(some.path) && some.now.load(Ordering::SeqCst) => {
                some.refused.lock().unwrap().push(Instant::now());
                let answer = refused_for_now(WAIT_NAMED);
                to_client.lock().await.write_all(answer.as_bytes()).await?;
                continue;
            }
            Bad::HalfFrame(written) if line.contains("/listen") => {
                let mut out = to_client.lock().await;
                out.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2000000000\r\n\r\n")
                    .await?;
                out.write_all(&(16u32 * 1024 * 1024).to_be_bytes()).await?;
                for _ in 0..15 {
                    out.write_all(&vec![7u8; 1024 * 1024]).await?;
                }
                drop(out);
                written.fetch_add(1, Ordering::SeqCst);
                while from_client.read(&mut buf).await? > 0 {}
                return Ok(());
            }
            _ => {}
        }
        to_server.write_all(&buf[..n]).await?;
    }
}

/// a.example, one server for each `bad` (m0.example and so on), and
/// b.example, which reaches each of those through its front.
async fn with_bad(bad: &[Bad]) -> Vec<TestServer> {
    with_bad_and(bad, |_| {}).await
}

/// As [`with_bad`], with b.example configured by `configure`.
async fn with_bad_and(
    bad: &[Bad],
    configure: impl Fn(&mut moose_server::config::Config),
) -> Vec<TestServer> {
    let names: Vec<String> = (0..bad.len()).map(|n| format!("m{n}.example")).collect();
    let mut domains = vec!["a.example"];
    domains.extend(names.iter().map(String::as_str));
    domains.push("b.example");
    let mut fronts = Vec::new();
    for _ in bad {
        fronts.push(TcpListener::bind("127.0.0.1:0").await.unwrap());
    }
    let at: Vec<SocketAddr> = fronts.iter().map(|l| l.local_addr().unwrap()).collect();
    let last = domains.len() - 1;
    let all = servers_each(&domains, |n, _, c| {
        if n == last {
            configure(c);
            for (name, addr) in names.iter().zip(&at) {
                let url = format!("http://{addr}").parse().unwrap();
                c.peer_origins.insert(Host::parse(name).unwrap(), url);
            }
        }
    })
    .await;
    for ((listener, bad), server) in fronts.into_iter().zip(bad).zip(&all[1..]) {
        front(listener, server.addr, *bad);
    }
    all
}

/// A copy asks again for a file soon after its hub, asked for too much for
/// now, says when.
#[tokio::test]
async fn a_file_its_hub_refuses_for_now_is_asked_for_again_when_it_says() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let all = with_bad(&[Bad::Busy(&ASKED)]).await;
    let (m, b) = (&all[1], &all[2]);
    let chat = conversation(m, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    until_kept(&mut bob, "m0.example", chat.space, &chat.root).await;
    message_with_file(m, &chat).await;
    until("the copy having the file", || async {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM blobs WHERE complete)")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
}

/// A server asked for too much for now isn't asked again before the time it
/// names, whatever it refused and whoever says that it is back.
#[tokio::test]
async fn a_busy_hub_is_left_alone_for_as_long_as_it_says() {
    static HEADS: Refusing = Refusing::new("/v1/peer/heads", false);
    static FOLLOWED: Refusing = Refusing::new("/messages?after=", false);
    static COPIED: Refusing = Refusing::new("/messages?after=", true);
    let busy = [&HEADS, &FOLLOWED, &COPIED];
    let all = with_bad(&busy.map(Bad::Later)).await;
    let b = &all[4];
    let mut members = Vec::new();
    for (n, refusing) in busy.into_iter().enumerate() {
        let chat = conversation(&all[n + 1], pb::SpaceKind::Group).await;
        let mut bob = at_home(b, &chat.bob, &format!("bob{n}@b.example")).await;
        let from = format!("m{n}.example");
        if !refusing.now.load(Ordering::SeqCst) {
            until_kept(&mut bob, &from, chat.space, &chat.root).await;
            refusing.now.store(true, Ordering::SeqCst);
            message(&all[n + 1], &chat).await;
        }
        members.push((chat, bob, from));
    }
    let twice = |r: &Refusing| r.refused.lock().unwrap().len() >= 2;
    let began = Instant::now();
    while !busy.iter().all(|r| twice(r)) {
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "a busy server wasn't asked again"
        );
        for (chat, bob, from) in &mut members {
            let _ = keep(bob, from, chat.space, &chat.root).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for refusing in busy {
        let refused = refusing.refused.lock().unwrap();
        let waited = refused[1] - refused[0];
        assert!(waited >= WAIT_NAMED, "{}: {waited:?}", refusing.path);
    }
}

/// A conversation lands where its move says though the old server never
/// sends a file that came just before it.
#[tokio::test]
async fn a_moved_conversation_lands_without_a_file_its_old_server_never_sends() {
    let all = with_bad(&[Bad::NoFile]).await;
    let (m, b) = (&all[1], &all[2]);
    let mut chat = conversation(m, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    let began = Instant::now();
    let at_b = loop {
        bob.space = 0;
        let ask = Request::MoveSpace(pb::MoveSpace {
            from: "m0.example".into(),
            space: chat.space,
            root_hash: chat.root.clone(),
            grant: None,
        });
        match bob.request(ask).await.unwrap() {
            Reply::MoveState(s) if s.state == pb::move_state::State::Ready as i32 => break s.space,
            other => assert!(began.elapsed() < Duration::from_secs(30), "{other:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let change = Change::HubMove(pb::HubMove {
        space: at_b,
        to_domain: "b.example".into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: chat.at_a_alice.entries().await.unwrap().len() as u64 - 1,
        reachability: vec![],
    });
    let moved = chat.at_a_alice.entry(&chat.alice.identity, change).await;
    chat.at_a_alice.submit(moved).await.unwrap();
    message_with_file(m, &chat).await;

    let moved = Instant::now();
    while !sqlx::query_scalar::<_, bool>("SELECT landed FROM spaces WHERE id = $1")
        .bind(at_b as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap()
    {
        let waited = moved.elapsed();
        assert!(
            waited < Duration::from_secs(110),
            "still closed after {waited:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE space = $1")
        .bind(at_b as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert_eq!(messages, 1);
}

/// Stores a message that carries a file in `chat`, hosted on `server`, both
/// at once.
async fn message_with_file(server: &TestServer, chat: &Conversation) {
    std::fs::write(
        server.app.config.media_dir.join("07".repeat(16)),
        [7, 1, 2, 3],
    )
    .unwrap();
    sqlx::query(
        "WITH m AS (
             INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
             VALUES ($1, $2, '\\x01', 1, '\\x02', 1700000000, false) RETURNING id)
         INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash,
                            complete, message, attached_at, created_at)
         SELECT $3, $1, $2, '\\x01', 4, '\\x00', 0, sha256('\\x03'), true, id, 1700000001, 1700000000 FROM m",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .bind([7u8; 16].as_slice())
    .execute(&server.pool)
    .await
    .unwrap();
}

/// Stores a message in `chat`, hosted on `server`; its id.
async fn message(server: &TestServer, chat: &Conversation) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES ($1, $2, '\\x01', 1, '\\x02', 1700000000, false) RETURNING id",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .fetch_one(&server.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn slow_and_endless_servers_never_hold_up_copies_from_another() {
    let all = with_bad(&[Bad::Slow, Bad::Slow, Bad::Endless]).await;
    let (a, b) = (&all[0], &all[4]);
    let good = conversation(a, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &good.bob, "bob@b.example").await;
    let copy = until_kept(&mut bob, "a.example", good.space, &good.root).await;
    for (n, m) in all[1..4].iter().enumerate() {
        let bad = conversation(m, pb::SpaceKind::Group).await;
        message(m, &bad).await;
        let mut member = at_home(b, &bad.bob, &format!("m{n}@b.example")).await;
        until_kept(&mut member, &format!("m{n}.example"), bad.space, &bad.root).await;
    }
    // Through the 10 seconds after which a list of ids is asked for.
    for _ in 0..6 {
        let id = message(a, &good).await;
        let stored = Instant::now();
        until("the message reaching its copy", || async {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)",
            )
            .bind(copy as i64)
            .bind(id)
            .fetch_one(&b.pool)
            .await
            .unwrap()
        })
        .await;
        let took = stored.elapsed();
        assert!(took < Duration::from_secs(4), "a message took {took:?}");
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

/// A machine that answers for any name: how far its conversations got at
/// once, and nothing else in time. Its address.
async fn silent() -> SocketAddr {
    use axum::extract::Query;
    use moose_proto::Message as _;
    let heads = |Query(q): Query<std::collections::HashMap<String, String>>| async move {
        let head = |s: &str| pb::PeerHead {
            space: s.parse().unwrap(),
            log_head: 1_000,
            messages_through: 1_000,
            ..Default::default()
        };
        let heads = q["spaces"].split(',').map(head).collect();
        pb::PeerHeads { heads }.encode_to_vec()
    };
    let app = axum::Router::new()
        .route("/v1/peer/heads", axum::routing::get(heads))
        .fallback(|| tokio::time::sleep(Duration::from_secs(120)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    at
}

/// a.example, c.example, and b.example, which finds `names` names (w0.example and so
/// on) at [`silent`]; and a conversation on a.example, which b.example keeps
/// a copy of, with its id there.
async fn with_silent(names: usize) -> (Vec<TestServer>, Conversation, u64) {
    let at = silent().await;
    let all = servers_each(&["a.example", "b.example", "c.example"], |n, _, c| {
        for k in (0..names).filter(|_| n == 1) {
            let name = Host::parse(&format!("w{k}.example")).unwrap();
            let url = format!("http://{at}").parse().unwrap();
            c.peer_origins.insert(name, url);
        }
    })
    .await;
    let good = conversation(&all[0], pb::SpaceKind::Group).await;
    let mut bob = at_home(&all[1], &good.bob, "bob@b.example").await;
    let copy = until_kept(&mut bob, "a.example", good.space, &good.root).await;
    (all, good, copy)
}

/// Has `server` keep conversation `id` from w`name`.example as it keeps
/// `like`, charged to `creator` if given, its copy complete or not.
async fn copied_from(
    server: &TestServer,
    name: usize,
    id: i64,
    like: u64,
    creator: Option<&Person>,
    complete: bool,
) {
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, replica, moved_from, moved_space,
                             moved_root, copied_at)
         SELECT $1, coalesce($4, creator), kind, false, true, $2, $1, moved_root,
                CASE WHEN $5 THEN now() END
         FROM spaces WHERE id = $3",
    )
    .bind(id)
    .bind(format!("w{name}.example"))
    .bind(like as i64)
    .bind(creator.map(|c| c.id().as_bytes().to_vec()))
    .bind(complete)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO governance_log (space, sequence, hash, entry)
         SELECT $1, sequence, hash, entry FROM governance_log WHERE space = $2",
    )
    .bind(id)
    .bind(like as i64)
    .execute(&server.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn many_names_of_one_machine_never_hold_up_copies_from_another() {
    let (all, good, copy) = with_silent(40).await;
    let (a, b) = (&all[0], &all[1]);
    for name in 0..40 {
        for n in 0..4 {
            copied_from(b, name, (1_000 + name * 10 + n) as i64, copy, None, true).await;
        }
    }
    // As they are found, and as they prove slow.
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let id = message(a, &good).await;
        let stored = Instant::now();
        until("the message reaching its copy", || async {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)",
            )
            .bind(copy as i64)
            .bind(id)
            .fetch_one(&b.pool)
            .await
            .unwrap()
        })
        .await;
        let took = stored.elapsed();
        assert!(took < Duration::from_secs(4), "a message took {took:?}");
    }
}

#[tokio::test]
async fn first_copies_from_silent_servers_leave_their_places_to_others() {
    let (all, _, copy) = with_silent(4).await;
    let (b, c) = (&all[1], &all[2]);
    let people: Vec<Person> = (0..4).map(|_| Person::new()).collect();
    for (name, person) in people.iter().enumerate() {
        copied_from(b, name, 1_000 + name as i64, copy, Some(person), false).await;
    }
    moose_server::moves::sweep(&b.app).await.unwrap();
    assert_eq!(b.app.copies.available_permits(), 0);
    let other = conversation(c, pb::SpaceKind::Group).await;
    let mut carol = at_home(b, &other.bob, "carol@b.example").await;
    let waits = Request::KeepReplica(pb::KeepReplica {
        from: "c.example".into(),
        space: other.space,
        root_hash: other.root.clone(),
    });
    let asked = Instant::now();
    loop {
        carol.space = 0;
        let sent = Instant::now();
        let Reply::ReplicaState(s) = carol.request(waits.clone()).await.unwrap() else {
            panic!("not how far the copy got");
        };
        if s.state == pb::replica_state::State::Ready as i32 {
            break;
        }
        // While it waits for a place, its app asks every few seconds only.
        if s.space == 0 {
            assert!(sent.elapsed() > Duration::from_secs(3));
        }
        assert!(asked.elapsed() < Duration::from_secs(60), "still waiting");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn strangers_never_hold_the_copy_places_of_people_here() {
    use axum::extract::{Query, State};
    use std::collections::HashMap;
    // A log that comes one entry a second, for minutes.
    let stranger = Person::new();
    let mut log = vec![found_conversation(&stranger, pb::SpaceKind::Group)];
    let root = entry_hash(&log[0]).to_vec();
    for n in 1..200u64 {
        let previous = entry_hash(log.last().unwrap());
        let change = invite(format!("code-{n}").as_bytes());
        log.push(sign_entry(
            &stranger.identity,
            n,
            Some(previous),
            now(),
            change,
        ));
    }
    let slowly = |State(log): State<Arc<Vec<Signed>>>, Query(q): Query<HashMap<String, usize>>| async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let at = q.get("after").map_or(0, |after| after + 1);
        pb::PeerLog {
            entries: log.iter().skip(at).take(2).cloned().collect(),
            head: None,
            attestations: vec![],
        }
        .encode_to_vec()
    };
    let fake = axum::Router::new()
        .route("/v1/peer/spaces/{space}/log", axum::routing::get(slowly))
        .with_state(Arc::new(log));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    let all = servers_with(&["a.example", "b.example"], move |c| {
        for n in 0..4 {
            let name = Host::parse(&format!("evil{n}.example")).unwrap();
            let url = format!("http://{addr}").parse().unwrap();
            c.peer_origins.insert(name, url);
        }
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    for n in 0..4 {
        let person = Person::new();
        let (mut client, _) = Client::login(b, &person).await;
        let ask = pb::ClientFrame {
            request_id: 99,
            space: 0,
            request: Some(Request::MoveSpace(pb::MoveSpace {
                from: format!("evil{n}.example"),
                space: 10,
                root_hash: root.clone(),
                grant: None,
            })),
        };
        let ask = WsMessage::Binary(ask.encode_to_vec().into());
        client.socket.send(ask).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    until_kept(&mut bob, "a.example", chat.space, &chat.root).await;
}

#[tokio::test]
async fn a_copy_takes_only_the_groups_its_log_knows() {
    let all = servers(&["a.example", "b.example"]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    sqlx::query(
        "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
         SELECT $1, c, 0, c, 0 FROM generate_series($2, $2 + 1000) AS c",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .execute(&a.pool)
    .await
    .unwrap();
    let copy = until_kept(&mut bob, "a.example", chat.space, &chat.root).await;
    let held: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT channel FROM group_segments WHERE space = $1 AND channel > $2",
    )
    .bind(copy as i64)
    // Bob's invite and joining follow the channel in the log.
    .bind(chat.channel as i64 + 2)
    .fetch_all(&b.pool)
    .await
    .unwrap();
    assert!(held.is_empty(), "{} of them are held", held.len());
}

// -- Relayed conversations ----------------------------------------------------

#[tokio::test]
async fn one_person_s_relays_hold_little_memory_and_no_unfinished_frame() {
    static WRITTEN: AtomicUsize = AtomicUsize::new(0);
    let all = with_bad_and(&[Bad::HalfFrame(&WRITTEN)], |c| {
        // The frames, which never end, are given ten seconds.
        c.slowest_link_bytes_per_second = 1 << 30;
    })
    .await;
    let (m, b) = (&all[1], &all[2]);
    let bad = conversation(m, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &bad.bob, "bob@b.example").await;
    let copy = until_kept(&mut bob, "m0.example", bad.space, &bad.root).await;
    let mut relays = Vec::new();
    for _ in 0..8 {
        let document = bad.bob.document_at("bob@b.example", 1);
        let (mut client, _) = Client::login_with(b, &bad.bob, document).await;
        let request = pb::HubRequest {
            hub: "m0.example".into(),
            space: bad.space,
            frame: Some(pb::ClientFrame {
                request_id: 5,
                space: bad.space,
                request: Some(Request::OpenSpace(pb::OpenSpace::default())),
            }),
            time: now(),
            nonce: moose_server::random_bytes::<16>().to_vec(),
            device_key: bad.bob.device.public().to_vec(),
        };
        let signed = bad
            .bob
            .device
            .sign(Purpose::HubRequest, request.encode_to_vec());
        let frame = pb::ClientFrame {
            request_id: 5,
            space: copy,
            request: Some(Request::ToHub(pb::ToHub {
                request: Some(signed),
                ..Default::default()
            })),
        };
        let frame = WsMessage::Binary(frame.encode_to_vec().into());
        client.socket.send(frame).await.unwrap();
        relays.push(client);
    }
    until("two frames being taken in", || async {
        WRITTEN.load(Ordering::SeqCst) >= 2
    })
    .await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(WRITTEN.load(Ordering::SeqCst), 2, "frames taken in at once");
    // Those two end for the others' turn.
    until("more of them having their turn", || async {
        WRITTEN.load(Ordering::SeqCst) >= 4
    })
    .await;
}

/// A copy checks a hub's list of message ids once for what it holds, also
/// where the newest of them was deleted there since.
#[tokio::test]
async fn a_message_deleted_at_its_hub_is_not_asked_about_again_and_again() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let all = with_bad(&[Bad::Counted(&ASKED)]).await;
    let (m, b) = (&all[1], &all[2]);
    let chat = conversation(m, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    let copy = until_kept(&mut bob, "m0.example", chat.space, &chat.root).await;
    message(m, &chat).await;
    let newest = message(m, &chat).await;
    until("copying the messages", || async {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)")
            .bind(copy as i64)
            .bind(newest)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    sqlx::query("DELETE FROM messages WHERE space = $1 AND id = $2")
        .bind(chat.space as i64)
        .bind(newest)
        .execute(&m.pool)
        .await
        .unwrap();
    until("checking the list of ids", || async {
        sqlx::query_scalar("SELECT coalesce(replica_checked, 0) >= $2 FROM spaces WHERE id = $1")
            .bind(copy as i64)
            .bind(newest)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    let asked = ASKED.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(ASKED.load(Ordering::SeqCst), asked);
}

// -- Servers not known yet ----------------------------------------------------

/// Requests that only say which server they are from wait for its card in
/// limited number, so they never fill what may be under way.
#[tokio::test]
async fn one_network_has_few_requests_waiting_for_an_unknown_server() {
    // Takes connections, and answers nothing.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            open.push(socket);
        }
    });
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.behind_proxy = true;
        let name = Host::parse("slow.example").unwrap();
        c.peer_origins
            .insert(name, format!("http://{silent}").parse().unwrap());
    })
    .await;
    let http = reqwest::Client::new();
    let ask = async |n: usize| {
        http.post(url(&server, "/v1/peer/spaces/1/submit"))
            .header("x-forwarded-for", format!("2a00:1450:4001:ab0{}::1", n % 8))
            .header("moose-peer", format!("slow.example {} AAAA", now()))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let answers = futures_util::future::join_all((0..120).map(ask)).await;
    let refused = answers.iter().filter(|s| **s == 429).count();
    assert_eq!(refused, 20, "{answers:?}");
}

/// A server without a card, where `victim0.example` to `victim59.example`
/// are: its address, how often it was asked, and the milliseconds it takes
/// to answer.
async fn victims() -> (SocketAddr, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (asked, slowly) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (counted, delay) = (asked.clone(), slowly.clone());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let delay = delay.load(Ordering::SeqCst) as u64;
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let answer =
                b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            let _ = socket.write_all(answer).await;
        }
    });
    (addr, asked, slowly)
}

fn know_victims(c: &mut Config, addr: SocketAddr) {
    for n in 0..60 {
        let name = Host::parse(&format!("victim{n}.example")).unwrap();
        let at = format!("http://{addr}").parse().unwrap();
        c.peer_origins.insert(name, at);
    }
}

#[tokio::test]
async fn one_network_has_few_unknown_servers_looked_up() {
    let (addr, asked, slowly) = victims().await;
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.behind_proxy = true;
        know_victims(c, addr);
    })
    .await;
    let http = reqwest::Client::new();
    let ask = async |from: &str, n: usize| {
        http.post(url(&server, "/v1/peer/spaces/1/listen"))
            .header("x-forwarded-for", from)
            .header("moose-peer", format!("victim{n}.example {} AAAA", now()))
            .body("x")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let mut refused = 0;
    for n in 0..50 {
        // Four /64s of one site.
        let from = format!("2a00:1450:4001:ab0{}::1", n % 4);
        refused += usize::from(ask(&from, n).await == 429);
    }
    let fetched = asked.load(Ordering::SeqCst);
    assert!((30..=32).contains(&fetched), "{fetched} were looked up");
    assert_eq!(refused, 50 - fetched);
    // Another network's servers are looked up all the same, once for all
    // the requests that come meanwhile.
    slowly.store(1000, Ordering::SeqCst);
    let together = (0..40).map(|_| ask("2a00:1450:4002::1", 55));
    let answers = futures_util::future::join_all(together).await;
    assert!(!answers.contains(&429), "{answers:?}");
    slowly.store(0, Ordering::SeqCst);
    assert_eq!(asked.load(Ordering::SeqCst), fetched + 1);
    // And so is, from where the first came, one a space here deals with.
    sqlx::raw_sql(
        "INSERT INTO spaces (id, creator, kind) VALUES (7, decode(repeat('01', 32), 'hex'), 2);
         INSERT INTO space_replicas (space, domain) VALUES (7, 'victim56.example')",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let from = "2a00:1450:4001:ab00::1";
    assert_eq!(ask(from, 57).await, 429);
    assert_ne!(ask(from, 56).await, 429);
    assert_eq!(asked.load(Ordering::SeqCst), fetched + 2);
}

// -- Sessions ---------------------------------------------------------------

#[tokio::test]
async fn sign_ins_never_end_the_sessions_of_the_account_s_own_devices() {
    let server = TestServer::start_on(fresh_database().await).await;
    let alice = Person::new();
    Client::login(&server, &alice).await;
    make_home_account(&server, &alice, "alice").await;
    let own = session(&server, "alice", Some(&alice)).await;
    let idle = session(&server, "alice", Some(&alice)).await;
    for _ in 0..50 {
        session(&server, "alice", None).await;
    }
    sqlx::query("UPDATE account_sessions SET expires_at = now() + interval '1 day' WHERE device_key IS NOT NULL")
        .execute(&server.pool)
        .await
        .unwrap();
    let http = reqwest::Client::new();
    let sign_in = async || -> String {
        let device = B64.encode(Person::new().device.public().to_vec());
        let made: Value = http
            .post(url(&server, "/v1/account/sessions"))
            .bearer_auth(&own)
            .json(&json!({ "device_key": device }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        made["token"].as_str().unwrap().to_owned()
    };
    let kept = async |token: &str| -> bool {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account_sessions WHERE token_hash = $1)")
            .bind(Sha256::digest(B64.decode(token).unwrap()).as_slice())
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    sign_in().await;
    assert!(kept(&idle).await);
    // A device is listed only after it signed in: however many of the
    // account's own devices there are, its session isn't the one to end.
    sqlx::query("UPDATE account_sessions SET device_key = $1")
        .bind(alice.device.public().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let new = sign_in().await;
    assert!(kept(&new).await);
}

// -- People and devices nobody lists ------------------------------------------

async fn held(server: &TestServer, person: &Person) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM identities WHERE identity_key = $1)")
        .bind(person.id().as_bytes().as_slice())
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn documents_and_report_keys_go_only_of_those_nobody_lists() {
    // Another process on the same database sweeps, which hasn't served the
    // conversation below.
    let (server, owner, _community) = founded().await;
    let sweeps = TestServer::start_on(server.pool.clone()).await;
    let (homed, alice, bob) = (Person::new(), Person::new(), Person::new());
    let (stranger, returning, recent) = (Person::new(), Person::new(), Person::new());
    let people = [&homed, &alice, &bob, &stranger, &returning, &recent];
    for person in people {
        Client::login(&server, person).await;
    }
    make_home_account(&server, &homed, "homed").await;
    // Bob, at home elsewhere, is in a conversation of Alice's here.
    let (mut alices, _) = own_conversation(&server, &alice, "alice").await;
    join_by_invite(&server, &mut alices, &alice, &bob, "bob@elsewhere.example").await;
    for person in people.into_iter().chain([&owner]) {
        sqlx::query(
            "INSERT INTO report_keys (device, signed, updated_at)
             VALUES ($1, '\\x01', now() - interval '2 days')",
        )
        .bind(person.device.public().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    }
    let age = async |person: &Person, days: i32| {
        sqlx::query(
            "UPDATE identities SET updated_at = now() - make_interval(days => $2)
             WHERE identity_key = $1",
        )
        .bind(person.id().as_bytes().as_slice())
        .bind(days)
        .execute(&server.pool)
        .await
        .unwrap();
    };
    for person in people.into_iter().chain([&owner]) {
        age(person, 100).await;
    }
    age(&recent, 80).await;
    Client::login(&server, &returning).await;

    moose_server::forget_unlisted(&sweeps.app).await.unwrap();
    for person in [&owner, &homed, &alice, &bob, &returning, &recent] {
        assert!(held(&server, person).await);
    }
    assert!(!held(&server, &stranger).await);
    let keys: Vec<Vec<u8>> = sqlx::query_scalar("SELECT device FROM report_keys")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    let keys: std::collections::BTreeSet<_> = keys.into_iter().collect();
    let listed = [&owner, &alice, &bob].map(|p| p.device.public().to_vec());
    assert_eq!(keys, listed.into_iter().collect());
}

#[tokio::test]
async fn invented_people_sign_in_but_few_of_their_documents_are_kept() {
    let server = TestServer::start_on(fresh_database().await).await;
    for _ in 0..120 {
        Client::login(&server, &Person::new()).await;
    }
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM identities")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!((100..=102).contains(&kept), "{kept} are kept");
}

// -- Open sign-up -------------------------------------------------------------

#[tokio::test]
async fn one_site_makes_three_accounts_an_hour_however_many_networks_it_has() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.open_signup = true;
        c.behind_proxy = true;
    })
    .await;
    let owner = Person::new();
    Client::login(&server, &owner).await;
    make_home_account(&server, &owner, "owner").await;
    let http = reqwest::Client::new();
    let sign_up = async |from: String, name: String| {
        let start = ClientRegistration::<Suite>::start(&mut rand_core::OsRng, b"password").unwrap();
        http.post(url(&server, "/v1/account/password/register/start"))
            .header("x-forwarded-for", from)
            .json(&json!({
                "name": name,
                "request": B64.encode(start.message.serialize()),
                "open": true,
            }))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let mut made = 0;
    for network in 0..4 {
        for n in 0..2 {
            let from = format!("2a00:1450:4001:ab0{network}::1");
            made += usize::from(sign_up(from, format!("u{network}x{n}")).await == 200);
        }
    }
    assert_eq!(made, 3);
    // Nor does one hoster's whole network use up what the server takes.
    let mut made = 0;
    for site in 0..120 {
        let from = format!("2a01:4f8:{site:x}::1");
        made += usize::from(sign_up(from, format!("h{site}")).await == 200);
    }
    assert!((100..=101).contains(&made), "{made} from one hoster");
    assert_eq!(sign_up("2a02::1".into(), "someone".into()).await, 200);
}

#[tokio::test]
async fn a_call_ticket_has_another_server_asked_only_for_who_showed_who_they_are() {
    let (addr, asked, _) = victims().await;
    let server = TestServer::start_configured(fresh_database().await, |c| {
        know_victims(c, addr);
        c.federated_calls = true;
        c.livekit = Some(LiveKitConfig {
            public_url: "ws://livekit.invalid".into(),
            api_url: "http://127.0.0.1:9".into(),
            api_key: "moose".into(),
            api_secret: "a-test-secret-of-at-least-32-chars".into(),
        });
    })
    .await;
    let (alice, bob, mallory) = (Person::new(), Person::new(), Person::new());
    for (person, name) in [(&alice, "alice"), (&bob, "bob")] {
        Client::login(&server, person).await;
        make_home_account(&server, person, name).await;
    }
    let here = server.app.config.domain.to_string();
    // A ticket for `person` and `device` that names server `n`, whose key
    // nobody here has yet.
    let redeem = async |person: &Person, device: &SigningKey, n: usize| {
        let ticket = pb::CallTicket {
            issuer: format!("victim{n}.example"),
            via: here.clone(),
            space: 1,
            channel: 1,
            identity: person.id().to_vec(),
            device: device.public().to_vec(),
            publish: vec![],
            expires: now() + 60,
        };
        let presentation = pb::TicketPresentation {
            ticket: Some(
                mallory
                    .identity
                    .sign(Purpose::CallTicket, ticket.encode_to_vec()),
            ),
            via: here.clone(),
            time: now(),
            nonce: moose_server::random_bytes::<16>().to_vec(),
        };
        let body = pb::RedeemTicket {
            presentation: Some(
                device.sign(Purpose::TicketPresentation, presentation.encode_to_vec()),
            ),
            identity_document: Some(person.document(1, vec![])),
        };
        reqwest::Client::new()
            .post(url(&server, "/v1/calls/ticket"))
            .body(body.encode_to_vec())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    // Mallory names Alice, whose document anyone may have.
    assert_eq!(redeem(&alice, &mallory.device, 0).await, 403);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    // Alice has ten servers asked, and then waits; Bob doesn't.
    for n in 0..10 {
        assert_eq!(redeem(&alice, &alice.device, n).await, 503);
    }
    assert_eq!(redeem(&alice, &alice.device, 10).await, 429);
    assert_eq!(asked.load(Ordering::SeqCst), 10);
    assert_eq!(redeem(&bob, &bob.device, 10).await, 503);
    assert_eq!(asked.load(Ordering::SeqCst), 11);
}
