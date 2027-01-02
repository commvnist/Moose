//! Whether one server process holds a community of the size Moose is made
//! for: 1,000 members with 3 devices each, all connected at once. It
//! measures and prints how long until all are signed in, how long until a
//! text reaches the last device, the server's memory, and what a ban costs.
//!
//! Not part of the ordinary suite, since it takes minutes. By name, which
//! runs it although it is ignored, and shows what it prints:
//!
//! ```sh
//! node scripts/rust-tests.mjs a_server_holds_a_thousand_members_with_three_devices_each
//! ```
//!
//! The server is `moosed` in a process of its own, so that its memory is
//! its own; the 3,000 devices share this process and the machine.
//! MOOSE_SIZE_MEMBERS (default 1000) changes how many members there are.
//! A member's app having the community open is here: signed in, its head
//! read, and every event taken as it comes.

mod common;
#[path = "community_size/token_costs.rs"]
mod token_costs;
#[path = "community_size/wake_tags.rs"]
mod wake_tags;

use common::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

const DEVICES_EACH: usize = 3;
const ONE_BY_ONE: usize = 200;
const AT_ONCE: usize = 20;
const BURSTS: usize = 10;
/// How long a measurement waits for what should come, before it says what
/// didn't.
const GIVE_UP: Duration = Duration::from_secs(600);

/// A member with their devices; the first device is `person.device`.
struct Member {
    person: Person,
    others: Vec<SigningKey>,
}

impl Member {
    fn new() -> Self {
        Self {
            person: Person::new(),
            others: (1..DEVICES_EACH).map(|_| SigningKey::generate()).collect(),
        }
    }

    fn document(&self) -> Signed {
        let devices = std::iter::once(&self.person.device).chain(&self.others);
        sign_document(
            &self.person.identity,
            &DocumentContent {
                recovery: self.person.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: devices
                    .map(|device| {
                        issue_device_certificate(
                            &self.person.identity,
                            device.public(),
                            "Laptop",
                            1,
                        )
                    })
                    .collect(),
                revoked: vec![],
                version: 1,
            },
        )
    }

    /// This member as their device number `device` signs in.
    fn with_device(&self, device: usize) -> Person {
        let key = match device {
            0 => &self.person.device,
            n => &self.others[n - 1],
        };
        Person {
            identity: SigningKey::from_seed(&self.person.identity.to_seed()),
            device: SigningKey::from_seed(&key.to_seed()),
            recovery: RecoveryKey::generate(),
        }
    }
}

/// A network of its own for each device, as the limits count networks.
fn address(index: usize) -> String {
    format!("10.{}.{}.1", index / 250, index % 250)
}

/// What reached the devices: for each thing waited for, how many have it and
/// when the last of them got it.
#[derive(Default)]
struct Arrivals {
    got: Mutex<HashMap<What, (usize, Instant)>>,
    closed: AtomicUsize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum What {
    Text(u32),
    /// The log entry that is a ban, the only one appended while measuring.
    Entry,
}

impl Arrivals {
    fn got(&self, what: What) {
        let now = Instant::now();
        let mut got = self.got.lock().unwrap();
        let of = got.entry(what).or_insert((0, now));
        of.0 += 1;
        of.1 = now;
    }

    /// When the `devices`th device got `what`.
    async fn last(&self, what: What, devices: usize) -> Instant {
        let since = Instant::now();
        loop {
            let so_far = self.got.lock().unwrap().get(&what).copied();
            match so_far {
                Some((count, at)) if count >= devices => return at,
                _ => assert!(
                    since.elapsed() < GIVE_UP,
                    "{what:?} reached {} of {devices} devices; {} connections closed",
                    so_far.map_or(0, |(count, _)| count),
                    self.closed.load(Ordering::SeqCst),
                ),
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

type Asked = (Request, oneshot::Sender<Reply>);

/// A connection kept open: everything sent to it is read, and requests can be
/// made on it. Where its member `stays`, the entries it gets are counted.
fn keep_open(
    mut client: Client,
    arrivals: Arc<Arrivals>,
    stays: bool,
) -> mpsc::UnboundedSender<Asked> {
    let (ask, mut asked) = mpsc::unbounded_channel::<Asked>();
    tokio::spawn(async move {
        let mut waiting = HashMap::new();
        let mut next = client.next_id;
        let mut ping = tokio::time::interval(Duration::from_secs(30));
        loop {
            tokio::select! {
                message = client.socket.next() => {
                    let bytes = match message {
                        Some(Ok(WsMessage::Binary(bytes))) => bytes,
                        Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => continue,
                        _ => break,
                    };
                    match pb::ServerFrame::decode(bytes.as_ref()).unwrap().frame {
                        Some(Frame::Event(event)) => match event.event {
                            Some(pb::event::Event::Message(m)) => {
                                let number = m.envelope[..4].try_into().unwrap();
                                arrivals.got(What::Text(u32::from_be_bytes(number)));
                            }
                            Some(pb::event::Event::EntryAppended(_)) if stays => {
                                arrivals.got(What::Entry);
                            }
                            _ => {}
                        },
                        Some(Frame::Response(response)) => {
                            let waits: Option<oneshot::Sender<Reply>> =
                                waiting.remove(&response.request_id);
                            if let Some(waits) = waits {
                                let _ = waits.send(response.result.unwrap());
                            }
                        }
                        _ => {}
                    }
                }
                Some((request, answer)) = asked.recv() => {
                    let frame = pb::ClientFrame { request_id: next, space: 0, request: Some(request) };
                    waiting.insert(next, answer);
                    next += 1;
                    let sent = client.socket.send(WsMessage::Binary(frame.encode_to_vec().into()));
                    if sent.await.is_err() {
                        break;
                    }
                }
                _ = ping.tick() => {
                    if client.socket.send(WsMessage::Ping(vec![].into())).await.is_err() {
                        break;
                    }
                }
            }
        }
        arrivals.closed.fetch_add(1, Ordering::SeqCst);
    });
    ask
}

async fn ask(connection: &mpsc::UnboundedSender<Asked>, request: Request) -> Reply {
    let (answer, answered) = oneshot::channel();
    connection.send((request, answer)).unwrap();
    let reply = tokio::time::timeout(GIVE_UP, answered).await;
    reply
        .expect("an answer")
        .expect("the connection stays open")
}

/// `moosed` as its own process, which ends with this value.
struct Moosed {
    process: std::process::Child,
    addr: SocketAddr,
    media: std::path::PathBuf,
}

impl Moosed {
    async fn start(database: &str) -> Self {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = free.local_addr().unwrap();
        drop(free);
        let media = media_dir();
        let process = std::process::Command::new(env!("CARGO_BIN_EXE_moosed"))
            .env_clear()
            .env("MOOSE_DOMAIN", DOMAIN)
            .env("MOOSE_DATABASE_URL", database)
            .env("MOOSE_LISTEN", addr.to_string())
            .env("MOOSE_BEHIND_PROXY", "true")
            .env("MOOSE_MEDIA_DIR", &media)
            .env("RUST_LOG", "warn")
            .spawn()
            .unwrap();
        let since = Instant::now();
        while tokio::net::TcpStream::connect(addr).await.is_err() {
            assert!(since.elapsed() < GIVE_UP, "moosed doesn't listen");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Self {
            process,
            addr,
            media,
        }
    }

    /// What the system says of the process's memory under `name`, in MB.
    fn memory(&self, name: &str) -> u64 {
        let status = format!("/proc/{}/status", self.process.id());
        let status = std::fs::read_to_string(status).expect("moosed runs");
        let line = status.lines().find(|l| l.starts_with(name)).unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u64>()
            .unwrap()
            / 1024
    }
}

impl Drop for Moosed {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.media);
    }
}

fn median_and_worst(mut times: Vec<Duration>) -> String {
    times.sort_unstable();
    format!(
        "median {:.0?}, worst {:.0?}",
        times[times.len() / 2],
        times[times.len() - 1]
    )
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement of minutes: run it by name, when what one process holds may have changed"]
async fn a_server_holds_a_thousand_members_with_three_devices_each() {
    let count: usize =
        std::env::var("MOOSE_SIZE_MEMBERS").map_or(1000, |v| v.parse().expect("a whole number"));
    let database = empty_database().await;
    let pool = moose_server::db::connect(&database).await.unwrap();

    // Setup, with a server in this process: a community with one channel all
    // can see, and its members, each joined with all their devices.
    let started = Instant::now();
    let server = TestServer::start_configured(pool, |config| config.behind_proxy = true).await;
    let owner = Person::new();
    let (mut client, ready) = Client::login(&server, &owner).await;
    assert!(ready.needs_founding);
    let token = server.claim_token.clone().unwrap();
    client
        .submit_with_token(found(&owner), &token)
        .await
        .unwrap();
    let change = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, change).await;
    let general = client.submit(entry).await.unwrap().sequence;
    let entry = client.entry(&owner.identity, invite(b"size")).await;
    client.submit(entry).await.unwrap();
    // The owner, with one device, is one more.
    let members: Vec<Member> = (0..count).map(|_| Member::new()).collect();
    for (index, member) in members.iter().enumerate() {
        let document = member.document();
        let (mut joining, ready) = Client::login_from(
            &server,
            &member.person,
            document.clone(),
            Some(&address(index * DEVICES_EACH)),
        )
        .await;
        ready.unwrap();
        let change = Change::Join(pb::Join {
            invite_code: b"size".to_vec(),
            identity_document: Some(document),
            ..Default::default()
        });
        let entry = joining.entry(&member.person.identity, change).await;
        joining.submit(entry).await.unwrap();
    }
    // The channel's group, which the server wants before it takes a text:
    // the server doesn't read who is in it, so the owner alone is.
    let mut entries = client.entries().await.unwrap();
    let readers = readers_at(&entries, general, entries.len() as u64 - 1);
    let owner_device = device(&owner);
    let mut group = owner_device
        .create_group(general, 0, readers_at(&entries, general, 0).head)
        .unwrap();
    let commit = owner_device
        .reconcile(&mut group, &readers, &|_| None, false)
        .unwrap()
        .expect("the group needs a commit");
    let submit = pb::SubmitCommit {
        channel: general,
        epoch: group.epoch(),
        commit: commit.commit,
        welcome: commit.welcome.unwrap_or_default(),
        head_sequence: readers.head.sequence,
        tree: commit.tree.unwrap_or_default(),
        ..Default::default()
    };
    match client.request(Request::SubmitCommit(submit)).await.unwrap() {
        Reply::CommitAccepted(_) => {}
        other => panic!("unexpected reply {other:?}"),
    }
    group.merge_own_commit(&owner_device).unwrap();
    drop(client);
    server.stop().await;
    eprintln!("{count} members set up in {:.0?}", started.elapsed());

    let mut moosed = Moosed::start(&database).await;
    let idle_memory = moosed.memory("VmRSS:");
    // `Client` opens at a server's address; this one's is moosed's.
    let mut at = TestServer::start().await;
    at.addr = moosed.addr;
    let at = Arc::new(at);

    // (a) Everybody signs in, 100 at a time, and reads the head.
    let arrivals = Arc::new(Arrivals::default());
    let me = Person {
        identity: SigningKey::from_seed(&owner.identity.to_seed()),
        device: SigningKey::from_seed(&owner.device.to_seed()),
        recovery: RecoveryKey::generate(),
    };
    let everyone: Vec<(Person, Signed)> = std::iter::once((me, owner.document(1, vec![])))
        .chain(members.iter().flat_map(|member| {
            (0..DEVICES_EACH).map(|n| (member.with_device(n), member.document()))
        }))
        .collect();
    let all = everyone.len();
    let started = Instant::now();
    let turns = Arc::new(tokio::sync::Semaphore::new(100));
    let mut signing_in = tokio::task::JoinSet::new();
    for (index, (person, document)) in everyone.into_iter().enumerate() {
        let turn = turns.clone().acquire_owned().await.unwrap();
        let (at, arrivals) = (at.clone(), arrivals.clone());
        signing_in.spawn(async move {
            let (mut client, ready) =
                Client::login_from(&at, &person, document, Some(&address(index))).await;
            ready.unwrap();
            client.head().await;
            drop(turn);
            // The one who is banned later joined last.
            (
                index,
                keep_open(client, arrivals, index < all - DEVICES_EACH),
            )
        });
    }
    let mut connections = Vec::new();
    while let Some(one) = signing_in.join_next().await {
        connections.push(one.unwrap());
    }
    let all_open = started.elapsed();
    connections.sort_by_key(|(index, _)| *index);
    let connections: Vec<_> = connections.into_iter().map(|(_, c)| c).collect();
    let devices = connections.len();
    eprintln!("(a) {devices} devices signed in with the community open in {all_open:.1?}");
    // What tells of all who came has gone out.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let open_memory = moosed.memory("VmRSS:");

    // (b) Texts, each from one of 20 members in turn.
    let text = |number: u32, epoch: u64| {
        let mut envelope = number.to_be_bytes().to_vec();
        envelope.resize(256, 0x5a);
        Request::SendMessage(pb::SendMessage {
            channel: general,
            epoch,
            envelope,
            ..Default::default()
        })
    };
    let sender = |number: u32| &connections[1 + (number as usize % AT_ONCE) * DEVICES_EACH];
    let epoch = group.epoch();
    let send = async |number: u32, epoch: u64| {
        let sent = Instant::now();
        match ask(sender(number), text(number, epoch)).await {
            Reply::MessageAccepted(_) => {}
            other => panic!("unexpected reply {other:?}"),
        }
        // The sender's own device gets no event of its text.
        arrivals.last(What::Text(number), devices - 1).await - sent
    };
    let mut times = Vec::new();
    for number in 0..ONE_BY_ONE as u32 {
        times.push(send(number, epoch).await);
    }
    eprintln!(
        "(b) {ONE_BY_ONE} texts one after another, until the last device has each: {}",
        median_and_worst(times)
    );
    let mut times = Vec::new();
    for burst in 0..BURSTS {
        let first = (ONE_BY_ONE + burst * AT_ONCE) as u32;
        let sent = (first..first + AT_ONCE as u32).map(|number| send(number, epoch));
        times.extend(futures_util::future::join_all(sent).await);
    }
    eprintln!(
        "(b) {BURSTS} times {AT_ONCE} texts at once, until the last device has each: {}",
        median_and_worst(times)
    );
    let texts_memory = moosed.memory("VmRSS:");

    // (d) A ban, and what follows it: the entry at every device that stays,
    // then the group's next commit and a text.
    let banned = members.last().unwrap().person.id();
    let change = Change::Ban(pb::Ban {
        member: banned.to_vec(),
        ..Default::default()
    });
    let head = match ask(&connections[0], Request::GetHead(pb::GetHead::default())).await {
        Reply::Head(head) => head,
        other => panic!("unexpected reply {other:?}"),
    };
    let entry = sign_entry(
        &owner.identity,
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now(),
        change,
    );
    let staying = devices - DEVICES_EACH;
    let banned_at = Instant::now();
    let submit = Request::SubmitEntry(pb::SubmitEntry {
        entry: Some(entry.clone()),
        ..Default::default()
    });
    match ask(&connections[0], submit).await {
        Reply::EntryAccepted(_) => {}
        other => panic!("unexpected reply {other:?}"),
    }
    let accepted = banned_at.elapsed();
    // Every device that stays, less perhaps the one that submitted it.
    let entry_everywhere = arrivals.last(What::Entry, staying - 1).await - banned_at;
    entries.push(entry);
    let readers = readers_at(&entries, general, entries.len() as u64 - 1);
    let commit = owner_device
        .reconcile(&mut group, &readers, &|_| None, true)
        .unwrap()
        .expect("a commit after the ban");
    let submit = Request::SubmitCommit(pb::SubmitCommit {
        channel: general,
        epoch: group.epoch(),
        commit: commit.commit,
        welcome: commit.welcome.unwrap_or_default(),
        head_sequence: readers.head.sequence,
        tree: commit.tree.unwrap_or_default(),
        ..Default::default()
    });
    let epoch = match ask(&connections[0], submit).await {
        Reply::CommitAccepted(accepted) => accepted.epoch,
        other => panic!("unexpected reply {other:?}"),
    };
    group.merge_own_commit(&owner_device).unwrap();
    let number = (ONE_BY_ONE + BURSTS * AT_ONCE) as u32;
    match ask(sender(number), text(number, epoch)).await {
        Reply::MessageAccepted(_) => {}
        other => panic!("unexpected reply {other:?}"),
    }
    let text_everywhere = arrivals.last(What::Text(number), staying - 1).await - banned_at;
    eprintln!(
        "(d) a ban: accepted in {accepted:.0?}, at the last device that stays in {entry_everywhere:.0?}, \
         a text after it at the last in {text_everywhere:.0?}"
    );
    eprintln!(
        "(c) moosed's memory in MB: {idle_memory} before anybody, {open_memory} with all open, \
         {texts_memory} after the texts, {} at its most",
        moosed.memory("VmHWM:")
    );
    assert!(moosed.process.try_wait().unwrap().is_none(), "moosed ended");
    assert_eq!(
        arrivals.closed.load(Ordering::SeqCst),
        0,
        "connections closed"
    );
    assert!(
        all_open < Duration::from_secs(120),
        "sign-in took {all_open:.0?}"
    );
}
