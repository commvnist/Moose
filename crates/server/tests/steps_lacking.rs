//! Conversations whose server lacks steps of their groups, as their people
//! find them once it took them over (`moves::settle_steps`): run by the client
//! engine, each device over its own connection.

#[path = "common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use common::*;
use moose_core::secrets::Secrets;

const STEPS_APART: i64 = 1 << 20;

/// What a test hears of an engine.
#[derive(Clone, Debug, PartialEq)]
enum Told {
    SignedIn,
    Made(u64),
    Ready(u64),
    Text(u64, String),
    CallToken,
    /// Of so many devices of a call it has just been given keys.
    CallKeys(usize),
}

/// What a person does with a space when they first open it.
#[derive(Clone)]
enum Does {
    SignsIn,
    Founds(String),
    Starts(pb::SpaceKind, Vec<(PublicKey, Vec<u8>)>),
    Joins(Vec<u8>),
}

/// An engine of one version of the app or another.
trait Runs {
    fn frames(&mut self) -> (Vec<Vec<u8>>, Vec<Told>);
    fn sealed(&mut self) -> Vec<Vec<u8>>;
    fn hears(&mut self, frame: &[u8]);
    fn wakes(&mut self);
    fn says(&mut self, channel: u64, text: &str);
    fn opens(&mut self);
    fn looks_at(&mut self, channel: u64);
    fn lost(&mut self);
    fn makes(&mut self, kind: pb::SpaceKind);
    fn calls(&mut self, channel: u64);
    fn in_room(&mut self, channel: u64, devices: &[PublicKey]);
    fn channel(&self) -> Option<u64>;
    fn saved(&self) -> Vec<u8>;
}

type App = Box<dyn Runs>;

/// A version of the app: how it starts, and goes on from what it saved.
#[derive(Clone, Copy)]
struct Version {
    name: &'static str,
    new: fn(&Person, &SigningKey, &Signed, u64, Does) -> App,
    again: fn(&[u8]) -> App,
}

macro_rules! version {
    ($name:ident, $said:literal, $client:ident, $core:ident, $proto:ident) => {
        mod $name {
            use super::*;

            impl Runs for $client::Engine {
                fn frames(&mut self) -> (Vec<Vec<u8>>, Vec<Told>) {
                    use $client::Event;
                    let (frames, events) = self.take();
                    let _ = self.take_keep();
                    let told = events.into_iter().filter_map(|e| match e {
                        Event::SignedIn { .. } => Some(Told::SignedIn),
                        Event::SpaceCreated { space } => Some(Told::Made(space)),
                        Event::ChannelReady { channel } => Some(Told::Ready(channel)),
                        Event::Message(m) => Some(Told::Text(m.id, m.text)),
                        Event::CallToken { .. } => Some(Told::CallToken),
                        Event::CallKeys { puts, .. } => {
                            let whose: BTreeSet<_> = puts.iter().map(|p| p.device).collect();
                            Some(Told::CallKeys(whose.len()))
                        }
                        _ => None,
                    });
                    (frames, told.collect())
                }
                fn sealed(&mut self) -> Vec<Vec<u8>> {
                    self.take_sealed()
                        .into_iter()
                        .map(|(_, frame)| frame)
                        .collect()
                }
                fn hears(&mut self, frame: &[u8]) {
                    self.receive(frame, now_ms()).unwrap();
                }
                fn wakes(&mut self) {
                    if self.next_wakeup().is_some_and(|at| at <= now_ms()) {
                        self.tick(now_ms());
                    }
                }
                fn says(&mut self, channel: u64, text: &str) {
                    self.send_text(channel, text, now_ms());
                }
                fn looks_at(&mut self, channel: u64) {
                    self.set_open_channel(Some(channel));
                }

                fn opens(&mut self) {
                    self.open_space(now_ms());
                }
                fn lost(&mut self) {
                    self.disconnected();
                }
                fn makes(&mut self, kind: pb::SpaceKind) {
                    self.create_space((kind as i32).try_into().unwrap(), now_ms());
                }
                fn calls(&mut self, channel: u64) {
                    self.join_call(channel, now_ms());
                }
                fn in_room(&mut self, channel: u64, devices: &[PublicKey]) {
                    let devices: Vec<_> = devices.iter().map(key).collect();
                    self.call_room(channel, &devices, now_ms());
                }
                fn channel(&self) -> Option<u64> {
                    self.text_channels().first().map(|c| c.0)
                }
                fn saved(&self) -> Vec<u8> {
                    self.snapshot()
                }
            }

            fn key(key: &PublicKey) -> $core::keys::PublicKey {
                $core::keys::PublicKey::from_bytes(key.as_bytes()).unwrap()
            }

            fn new(
                person: &Person,
                device: &SigningKey,
                document: &Signed,
                space: u64,
                does: Does,
            ) -> App {
                use $client::Intent;
                use $core::keys::SigningKey;
                let identity = SigningKey::from_seed(&person.identity.to_seed());
                let device = SigningKey::from_seed(&device.to_seed());
                let certificate = $core::identity::issue_device_certificate(
                    &identity,
                    device.public(),
                    "Laptop",
                    1,
                );
                let document = document.encode_to_vec();
                let keys = $client::Keys {
                    secrets: Secrets::first(identity.to_seed()),
                    identity,
                    device,
                    document: $proto::Message::decode(&document[..]).unwrap(),
                    certificate,
                };
                let intent = match does {
                    Does::SignsIn => Intent::SignIn,
                    Does::Founds(claim_token) => Intent::Found {
                        claim_token,
                        name: "Friends".into(),
                        invite_code: b"welcome".to_vec(),
                    },
                    Does::Joins(invite_code) => Intent::Join { invite_code },
                    Does::Starts(kind, invitees) => Intent::Start {
                        kind: (kind as i32).try_into().unwrap(),
                        name: "chat".into(),
                        timer: 0,
                        invitees: invitees
                            .iter()
                            .map(|(who, code)| (key(who), code.clone()))
                            .collect(),
                    },
                };
                let engine = match space {
                    0 => $client::Engine::new(keys, DOMAIN, intent),
                    _ => $client::Engine::in_space(keys, DOMAIN, space, intent),
                };
                Box::new(engine.unwrap())
            }

            pub const VERSION: Version = Version {
                name: $said,
                new,
                again: |saved| Box::new($client::Engine::restore(saved, DOMAIN).unwrap()),
            };
        }
    };
}

version!(this, "this", moose_client, moose_core, moose_proto);

/// The versions whose apps the two people of a test have: this one alone.
const VERSIONS: &[[Version; 2]] = &[[this::VERSION; 2]];

fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_millis() as u64
}

/// One device, with its engine for the server's community and those of its
/// conversations.
struct Device {
    version: Version,
    apps: Vec<(u64, App)>,
    told: Vec<(u64, Told)>,
    /// None while it is away.
    socket: Option<Socket>,
    addr: SocketAddr,
    key: PublicKey,
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

impl Device {
    async fn of(server: &TestServer, version: Version, person: &Person, does: Does) -> Self {
        Self::with(
            server,
            version,
            person,
            &person.device,
            &person.document(1, vec![]),
            does,
        )
        .await
    }

    async fn with(
        server: &TestServer,
        version: Version,
        person: &Person,
        device: &SigningKey,
        document: &Signed,
        does: Does,
    ) -> Self {
        let mut device = Self {
            version,
            apps: vec![(0, (version.new)(person, device, document, 0, does))],
            told: Vec::new(),
            socket: None,
            addr: server.addr,
            key: device.public(),
        };
        device.connect().await;
        run([&mut device], "signing in", |[d]| d.has(0, &Told::SignedIn)).await;
        device
    }

    async fn connect(&mut self) {
        let url = format!("ws://{}/v1/gateway", self.addr);
        let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        self.socket = Some(socket);
    }

    fn open(
        &mut self,
        person: &Person,
        device: &SigningKey,
        document: &Signed,
        space: u64,
        does: Does,
    ) {
        let mut app = (self.version.new)(person, device, document, space, does);
        app.opens();
        self.apps.push((space, app));
    }

    /// The app is closed: what it sent may not have been answered.
    fn close(&mut self) {
        self.socket = None;
        for (_, app) in &mut self.apps {
            *app = (self.version.again)(&app.saved());
        }
    }

    /// Opened again, by `version` of the app.
    async fn back(&mut self, version: Version) {
        self.version = version;
        self.close();
        self.told.retain(|(_, told)| matches!(told, Told::Text(..)));
        self.go_on().await;
    }

    /// Connects again, and opens its conversations.
    async fn go_on(&mut self) {
        let others = self.apps.split_off(1);
        self.told.retain(|(space, _)| *space != 0);
        self.connect().await;
        let signed_in = |[d]: &[&mut Self; 1]| d.has(0, &Told::SignedIn);
        run([self], "signing in again", signed_in).await;
        self.apps.extend(others);
        self.apps[1..].iter_mut().for_each(|(_, app)| app.opens());
    }

    fn app(&mut self, space: u64) -> &mut App {
        let mut apps = self.apps.iter_mut();
        &mut apps.find(|(s, _)| *s == space).unwrap().1
    }

    fn has(&self, space: u64, told: &Told) -> bool {
        self.told.iter().any(|(s, t)| *s == space && t == told)
    }

    /// The numbers of the messages of this text shown here: one for each.
    fn heard(&self, space: u64, text: &str) -> BTreeSet<u64> {
        let of = |(s, t): &(u64, Told)| match t {
            Told::Text(id, body) if *s == space && body == text => Some(*id),
            _ => None,
        };
        self.told.iter().filter_map(of).collect()
    }

    /// Sends what waits, and takes what comes within a moment.
    async fn turn(&mut self) {
        let Some(socket) = &mut self.socket else {
            return;
        };
        loop {
            let (mut frames, mut sealed) = (Vec::new(), Vec::new());
            for (space, app) in &mut self.apps {
                let (more, told) = app.frames();
                frames.extend(more);
                self.told.extend(told.into_iter().map(|t| (*space, t)));
                if *space == 0 {
                    sealed = app.sealed();
                }
            }
            if frames.is_empty() && sealed.is_empty() {
                break;
            }
            for frame in frames {
                socket.send(WsMessage::Binary(frame.into())).await.unwrap();
            }
            for frame in sealed {
                let post = reqwest::Client::new().post(format!("http://{}/v1/sealed", self.addr));
                let answer = post
                    .body(frame)
                    .send()
                    .await
                    .unwrap()
                    .bytes()
                    .await
                    .unwrap();
                self.apps[0].1.hears(&answer);
            }
        }
        while let Ok(message) = tokio::time::timeout(Duration::from_millis(2), socket.next()).await
        {
            if let WsMessage::Binary(bytes) = message.expect("the connection stays open").unwrap() {
                self.apps.iter_mut().for_each(|(_, app)| app.hears(&bytes));
            }
        }
        self.apps.iter_mut().for_each(|(_, app)| app.wakes());
    }
}

/// Runs `devices` side by side until `done`; how long that took.
async fn run<const N: usize>(
    mut devices: [&mut Device; N],
    what: &str,
    done: impl Fn(&[&mut Device; N]) -> bool,
) -> Duration {
    let began = Instant::now();
    while !done(&devices) {
        if began.elapsed() > Duration::from_secs(120) {
            for d in &devices {
                eprintln!("{:?}", d.told);
            }
            panic!("not in time: {what}");
        }
        futures_util::future::join_all(devices.iter_mut().map(|d| d.turn())).await;
    }
    began.elapsed()
}

async fn run_for<const N: usize>(devices: [&mut Device; N], wait: Duration) {
    let until = Instant::now() + wait;
    run(devices, "", |_| Instant::now() >= until).await;
}

/// Whether each of `devices` shows each of `texts`.
fn all_heard<const N: usize>(devices: &[&mut Device; N], space: u64, texts: &[&str]) -> bool {
    let heard = |d: &&mut Device| texts.iter().all(|t| !d.heard(space, t).is_empty());
    devices.iter().all(heard)
}

fn once(device: &Device, space: u64, text: &str) {
    assert_eq!(device.heard(space, text).len(), 1, "{text}");
}

const PEOPLE: [&str; 4] = ["alice", "bob", "carol", "dave"];

/// A server with a conversation of `N` people, each reading it from a device
/// with the version of the app given; its number and its channel.
async fn conversation_of<const N: usize>(
    kind: pb::SpaceKind,
    versions: [Version; N],
) -> (TestServer, [Person; N], [Device; N], u64, u64) {
    let server = TestServer::start_configured(fresh_database().await, |config| {
        config.livekit = Some(moose_server::config::LiveKitConfig {
            public_url: "ws://127.0.0.1:9".into(),
            api_url: "http://127.0.0.1:9".into(),
            api_key: "moose".into(),
            api_secret: "a-test-secret-of-at-least-32-chars".into(),
        });
    })
    .await;
    let people: [Person; N] = std::array::from_fn(|_| Person::new());
    let mut devices = Vec::new();
    for (n, person) in people.iter().enumerate() {
        let does = match n {
            0 => Does::Founds(server.claim_token.clone().unwrap()),
            _ => Does::SignsIn,
        };
        devices.push(Device::of(&server, versions[n], person, does).await);
        make_home_account(&server, person, PEOPLE[n]).await;
    }
    let Ok(mut devices): Result<[Device; N], _> = devices.try_into() else {
        unreachable!()
    };
    let (space, chat) = started(&server.pool, &mut devices, &people, kind).await;
    (server, people, devices, space, chat)
}

/// The first of `devices` starts a conversation with the others.
async fn started<const N: usize>(
    pool: &PgPool,
    devices: &mut [Device; N],
    people: &[Person; N],
    kind: pb::SpaceKind,
) -> (u64, u64) {
    devices[0].told.retain(|(_, t)| !matches!(t, Told::Made(_)));
    devices[0].app(0).makes(kind);
    let made = |d: &Device| {
        let mut told = d.told.iter();
        told.find_map(|(_, t)| match t {
            Told::Made(space) => Some(*space),
            _ => None,
        })
    };
    run([&mut devices[0]], "a conversation", |[d]| made(d).is_some()).await;
    let space = made(&devices[0]).unwrap();
    let code = |n: usize| vec![n as u8; 16];
    let invited: Vec<_> = (1..N).map(|n| (people[n].id(), code(n))).collect();
    for n in 0..N {
        let does = match n {
            0 => Does::Starts(kind, invited.clone()),
            _ => Does::Joins(code(n)),
        };
        let person = &people[n];
        devices[n].open(
            person,
            &person.device,
            &person.document(1, vec![]),
            space,
            does,
        );
        let ready = |d: &Device| {
            let of = |(s, t): &(u64, Told)| *s == space && matches!(t, Told::Ready(_));
            d.told.iter().any(of)
        };
        run(devices.each_mut(), "the channel", |all| ready(all[n])).await;
        // Nobody follows an invite before it is there. An app that is told to
        // slow down makes it a little after its channel is ready.
        while n == 0 && invites(pool, space).await < N - 1 {
            run_for(devices.each_mut(), Duration::from_millis(20)).await;
        }
    }
    let chat = devices[0].app(space).channel().unwrap();
    (space, chat)
}

/// How many invites there are to `space`.
async fn invites(pool: &PgPool, space: u64) -> usize {
    let log: Vec<Vec<u8>> = sqlx::query_scalar("SELECT entry FROM governance_log WHERE space = $1")
        .bind(space as i64)
        .fetch_all(pool)
        .await
        .unwrap();
    let change = |entry: &Vec<u8>| {
        let signed = Signed::decode(&entry[..]).unwrap();
        let entry = pb::CommunityEntry::decode(&signed.body[..]).unwrap();
        entry.change
    };
    let made = log.iter().filter_map(change);
    made.filter(|c| matches!(c, Change::CreateInvite(_)))
        .count()
}

/// The steps a group is at and began at, those stored, and its segments.
type Shape = (i64, i64, Vec<i64>, Vec<(i64, i64)>);

async fn shape(pool: &PgPool, space: u64) -> Shape {
    let (epoch, start) = sqlx::query_as("SELECT epoch, start_epoch FROM groups WHERE space = $1")
        .bind(space as i64)
        .fetch_one(pool)
        .await
        .unwrap();
    let steps = sqlx::query_scalar("SELECT epoch FROM group_commits WHERE space = $1 ORDER BY 1")
        .bind(space as i64)
        .fetch_all(pool)
        .await
        .unwrap();
    let segments = sqlx::query_as(
        "SELECT channel_start, group_start FROM group_segments WHERE space = $1 ORDER BY 1",
    )
    .bind(space as i64)
    .fetch_all(pool)
    .await
    .unwrap();
    (epoch, start, steps, segments)
}

/// The server's database as if it had taken `space` over from another server
/// without the steps of its group from `first` on.
async fn lose_steps(pool: &PgPool, space: u64, first: i64) {
    for sql in [
        "UPDATE spaces SET moved_from = 'a.example', moved_space = id WHERE id = $1 AND $2 >= 0",
        "DELETE FROM group_commits WHERE space = $1 AND epoch >= $2",
    ] {
        let sql = sqlx::query(sql).bind(space as i64).bind(first);
        sql.execute(pool).await.unwrap();
    }
    settle(pool, space).await;
}

async fn settle(pool: &PgPool, space: u64) {
    let mut tx = pool.begin().await.unwrap();
    moose_server::moves::settle_steps(&mut tx, space as i64)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// The group takes a step no app can read, so that they start it again.
async fn spoil_a_step(pool: &PgPool, space: u64) {
    for sql in [
        "INSERT INTO group_commits (space, channel, epoch, commit, head_sequence)
         SELECT space, channel, epoch, 'spoiled', head_sequence FROM groups WHERE space = $1",
        "UPDATE groups SET epoch = epoch + 1 WHERE space = $1",
    ] {
        sqlx::query(sql)
            .bind(space as i64)
            .execute(pool)
            .await
            .unwrap();
    }
}

/// Four people, of whom one is away since before the group began again, which
/// it did among the steps its server lacks: everybody reads what was written
/// before the server's start, during and after it.
#[tokio::test]
async fn everybody_reads_on_where_the_server_lacks_steps_the_group_began_again_in() {
    for &[one, other] in VERSIONS {
        for all_lost in [false, true] {
            println!("== {} and {}, all lost: {all_lost}", one.name, other.name);
            let versions = [one, other, one, other];
            let (server, _, all, space, chat) =
                conversation_of(pb::SpaceKind::Group, versions).await;
            let [mut alice, mut bob, mut carol, mut dave] = all;
            alice.app(space).says(chat, "first");
            run(
                [&mut alice, &mut bob, &mut carol, &mut dave],
                "first",
                |all| all_heard(all, space, &["first"]),
            )
            .await;
            dave.close();
            for d in [&mut alice, &mut bob, &mut carol] {
                d.close();
            }
            let server = server
                .restart_after(async |pool| spoil_a_step(pool, space).await)
                .await;
            for d in [&mut alice, &mut bob, &mut carol] {
                d.back(d.version).await;
            }
            alice.app(space).says(chat, "before");
            run([&mut alice, &mut bob, &mut carol], "before", |all| {
                all_heard(all, space, &["before"])
            })
            .await;
            for d in [&mut alice, &mut bob, &mut carol] {
                d.close();
            }
            alice.app(space).says(chat, "during");
            let server = server
                .restart_after(async |pool| {
                    let first = if all_lost { 0 } else { 2 };
                    lose_steps(pool, space, first).await;
                    let (epoch, start, held, segments) = shape(pool, space).await;
                    println!("{epoch}/{start}, {held:?}, {segments:?}");
                    assert!(start >= 2 && epoch >= STEPS_APART && segments.len() == 2);
                })
                .await;
            println!("moved on: {:?}", shape(&server.pool, space).await);
            for d in [&mut alice, &mut bob, &mut carol] {
                d.back(d.version).await;
            }
            let took = run([&mut alice, &mut bob, &mut carol], "during", |all| {
                all_heard(all, space, &["during"])
            })
            .await;
            println!("the first text was read after {took:?}");
            bob.app(space).says(chat, "after");
            run([&mut alice, &mut bob, &mut carol], "after", |all| {
                all_heard(all, space, &["after"])
            })
            .await;
            dave.back(dave.version).await;
            let texts = ["first", "before", "during", "after"];
            let took = run(
                [&mut alice, &mut bob, &mut carol, &mut dave],
                "dave",
                |all| all_heard(all, space, &texts),
            )
            .await;
            println!("who was away has read all after {took:?}");
            dave.app(space).says(chat, "back");
            carol.app(space).says(chat, "hello");
            run(
                [&mut alice, &mut bob, &mut carol, &mut dave],
                "back",
                |all| all_heard(all, space, &["back", "hello"]),
            )
            .await;
            for d in [&alice, &bob, &carol, &dave] {
                for text in texts.iter().chain(&["back", "hello"]) {
                    once(d, space, text);
                }
            }
            let (epoch, start, _, segments) = shape(&server.pool, space).await;
            println!("{epoch}/{start}, {segments:?}");
            assert!(start >= STEPS_APART && segments.last().unwrap().1 > start);
        }
    }
}

/// Another device of `person`'s, whose document of `version` lists it besides
/// the first; it opens `space`.
async fn another_device(
    server: &TestServer,
    app: Version,
    person: &Person,
    version: u64,
    space: u64,
) -> Device {
    let key = SigningKey::generate();
    let certified = [&person.device, &key]
        .map(|d| issue_device_certificate(&person.identity, d.public(), "Laptop", 1));
    let document = sign_document(
        &person.identity,
        &DocumentContent {
            recovery: person.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: certified.into(),
            revoked: vec![],
            version,
        },
    );
    let mut device = Device::with(server, app, person, &key, &document, Does::SignsIn).await;
    device.open(person, &key, &document, space, Does::SignsIn);
    device
}

/// Where a group lacks steps and newer ones follow after the gap, one who was
/// away since before it reads on.
#[tokio::test]
async fn who_was_away_reads_on_where_steps_between_are_lacking() {
    for &[one, other] in VERSIONS {
        let (server, people, all, space, chat) =
            conversation_of(pb::SpaceKind::Group, [one, other]).await;
        let [mut alice, mut bob] = all;
        alice.app(space).says(chat, "first");
        run([&mut alice, &mut bob], "first", |all| {
            all_heard(all, space, &["first"])
        })
        .await;
        bob.close();
        let mut others = Vec::new();
        for version in 2..5 {
            let mut device = another_device(&server, one, &people[0], version, space).await;
            let ready = |(s, t): &(u64, Told)| *s == space && matches!(t, Told::Ready(_));
            run([&mut alice, &mut device], "another device", |[_, d]| {
                d.told.iter().any(ready)
            })
            .await;
            others.push(device);
        }
        alice.close();
        drop(others);
        let server = server
            .restart_after(async |pool| {
                let (epoch, ..) = shape(pool, space).await;
                lose_steps(pool, space, i64::MAX).await;
                sqlx::query(
                    "DELETE FROM group_commits WHERE space = $1 AND epoch >= 2 AND epoch < $2",
                )
                .bind(space as i64)
                .bind(epoch - 1)
                .execute(pool)
                .await
                .unwrap();
                println!(
                    "{} and {}: {:?}",
                    one.name,
                    other.name,
                    shape(pool, space).await
                );
            })
            .await;
        println!("then: {:?}", shape(&server.pool, space).await);
        alice.back(one).await;
        alice.app(space).says(chat, "after");
        run([&mut alice], "her own", |all| {
            all_heard(all, space, &["after"])
        })
        .await;
        bob.back(other).await;
        let took = run([&mut alice, &mut bob], "after", |all| {
            all_heard(all, space, &["after"])
        })
        .await;
        println!("who was away has read it after {took:?}");
        bob.app(space).says(chat, "back");
        run([&mut alice, &mut bob], "back", |all| {
            all_heard(all, space, &["back"])
        })
        .await;
    }
}

/// Texts, and the change that lets a new device in, are on their way as the
/// server stops and its next start moves the group on: each text is there
/// once, whoever sent it, and the device is in.
#[tokio::test]
async fn what_is_on_its_way_as_a_group_is_moved_on_arrives_once() {
    for &[one, other] in VERSIONS {
        for turns in [0, 1, 2, 3, 5, 8, 13, 21] {
            let (server, people, all, space, chat) =
                conversation_of(pb::SpaceKind::Group, [one, other]).await;
            let [mut alice, mut bob] = all;
            alice.app(space).says(chat, "first");
            run([&mut alice, &mut bob], "first", |all| {
                all_heard(all, space, &["first"])
            })
            .await;
            let mut phone = another_device(&server, one, &people[1], 2, space).await;
            let texts: Vec<String> = (0..10).map(|n| format!("text {n}")).collect();
            for (n, text) in texts.iter().enumerate() {
                let from = if n % 2 == 0 { &mut alice } else { &mut bob };
                from.app(space).says(chat, text);
            }
            for _ in 0..turns {
                futures_util::future::join_all(
                    [&mut alice, &mut bob, &mut phone].map(|d| d.turn()),
                )
                .await;
            }
            for d in [&mut alice, &mut bob, &mut phone] {
                d.close();
            }
            let shown = |d: &Device| {
                texts
                    .iter()
                    .filter(|t| !d.heard(space, t).is_empty())
                    .count()
            };
            let shown = [shown(&alice), shown(&bob)];
            let server = server
                .restart_after(async |pool| {
                    // What it was at as it stopped ends with a real one's process.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    lose_steps(pool, space, 1).await
                })
                .await;
            let (epoch, _, held, _) = shape(&server.pool, space).await;
            println!(
                "{} {turns} turns: shown {shown:?}, {epoch}, {held:?}",
                other.name
            );
            assert!(epoch >= STEPS_APART);
            for d in [&mut alice, &mut bob, &mut phone] {
                d.back(d.version).await;
            }
            let texts: Vec<&str> = texts.iter().map(|t| &t[..]).collect();
            run(
                [&mut alice, &mut bob, &mut phone],
                "the texts",
                |[a, b, p]| {
                    let ready = |(s, t): &(u64, Told)| *s == space && matches!(t, Told::Ready(_));
                    let heard =
                        |t: &&str| !a.heard(space, t).is_empty() && !b.heard(space, t).is_empty();
                    texts.iter().all(heard) && p.told.iter().any(ready)
                },
            )
            .await;
            alice.app(space).says(chat, "last");
            run([&mut alice, &mut bob, &mut phone], "the last", |all| {
                all_heard(all, space, &["last"])
            })
            .await;
            for d in [&alice, &bob] {
                texts
                    .iter()
                    .chain(&["last"])
                    .for_each(|t| once(d, space, t));
            }
            let stored: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM messages WHERE space = $1 AND channel = $2 AND NOT control",
            )
            .bind(space as i64)
            .bind(chat as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
            assert_eq!(stored, 12);
        }
    }
}

/// A conversation of two is moved on like any; the call its people are in needs
/// no group.
#[tokio::test]
async fn a_call_goes_on_where_its_conversation_s_group_is_moved_on() {
    for &[one, other] in VERSIONS {
        let (server, _, all, space, chat) =
            conversation_of(pb::SpaceKind::Direct, [one, other]).await;
        let [mut alice, mut bob] = all;
        // Its own at once, then the other's.
        let given = |d: &Device| -> usize {
            let given = d.told.iter().map(|(s, t)| match t {
                Told::CallKeys(devices) if *s == space => *devices,
                _ => 0,
            });
            given.sum()
        };
        alice.app(space).calls(chat);
        run([&mut alice, &mut bob], "her call", |[a, _]| {
            a.has(space, &Told::CallToken)
        })
        .await;
        bob.app(space).calls(chat);
        run([&mut alice, &mut bob], "his call", |[_, b]| {
            b.has(space, &Told::CallToken)
        })
        .await;
        let room = [alice.key, bob.key];
        alice.app(space).in_room(chat, &room);
        bob.app(space).in_room(chat, &room);
        run([&mut alice, &mut bob], "the call's keys", |all| {
            all.iter().all(|d| given(d) >= 2)
        })
        .await;
        run_for([&mut alice, &mut bob], Duration::from_secs(5)).await;
        let before = [given(&alice), given(&bob)];

        // The apps stay open as the server starts anew.
        let server = server
            .restart_after(async |pool| lose_steps(pool, space, 1).await)
            .await;
        assert!(shape(&server.pool, space).await.0 >= STEPS_APART);
        for d in [&mut alice, &mut bob] {
            // Its connection is gone, and the app stays open.
            d.apps.iter_mut().for_each(|(_, app)| app.lost());
            d.go_on().await;
        }
        alice.app(space).says(chat, "still there?");
        run([&mut alice, &mut bob], "a text", |all| {
            all_heard(all, space, &["still there?"])
        })
        .await;
        run_for([&mut alice, &mut bob], Duration::from_secs(5)).await;
        assert_eq!([given(&alice), given(&bob)], before);
    }
}

/// `MOOSE_TEST_GROUPS` conversations whose people are there, and
/// `MOOSE_TEST_MORE_GROUPS` others, all moved on together:
/// how long that takes, and the apps to go on in all of theirs. With
/// `MOOSE_TEST_NONE_LOST`, the same where no step is lacking.
#[tokio::test]
async fn many_conversations_are_moved_on_at_once() {
    let of = |name: &str, or: usize| std::env::var(name).map_or(or, |n| n.parse().unwrap());
    let (count, more) = (of("MOOSE_TEST_GROUPS", 5), of("MOOSE_TEST_MORE_GROUPS", 50));
    let lost = std::env::var_os("MOOSE_TEST_NONE_LOST").is_none();
    let version = VERSIONS[0][0];
    let (server, people, mut all, space, chat) =
        conversation_of(pb::SpaceKind::Direct, [version; 2]).await;
    let mut rooms = BTreeMap::from([(space, chat)]);
    for _ in 1..count {
        // How many somebody may start in a while isn't what this is about.
        sqlx::raw_sql("UPDATE spaces SET created_at = created_at - interval '2 days'")
            .execute(&server.pool)
            .await
            .unwrap();
        let (space, chat) = started(&server.pool, &mut all, &people, pb::SpaceKind::Direct).await;
        rooms.insert(space, chat);
    }
    let [mut alice, mut bob] = all;
    let closing = Instant::now();
    alice.close();
    bob.close();
    println!("closed in {:?}", closing.elapsed());
    let server = server
        .restart_after(async |pool| {
            if lost {
                sqlx::query("DELETE FROM group_commits WHERE epoch >= 1")
                    .execute(pool)
                    .await
                    .unwrap();
            }
            // And as many more that nobody opens.
            for sql in [
                "INSERT INTO spaces (id, creator, kind, moved_from, moved_space)
                 SELECT n, creator, kind, 'b.example', n FROM (SELECT * FROM spaces WHERE id = $1) s,
                        generate_series(1, $2) n",
                "INSERT INTO governance_log (space, sequence, hash, entry)
                 SELECT n, sequence, hash, entry FROM governance_log, generate_series(1, $2) n WHERE space = $1",
                "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
                 SELECT n, channel, epoch, head_sequence, start_epoch FROM groups, generate_series(1, $2) n WHERE space = $1",
                "INSERT INTO group_commits (space, channel, epoch, commit, head_sequence)
                 SELECT n, channel, epoch, commit, head_sequence FROM group_commits, generate_series(1, $2) n WHERE space = $1",
            ] {
                let sql = sqlx::query(sql).bind(space as i64).bind(more as i64);
                sql.execute(pool).await.unwrap();
            }
            let settling = Instant::now();
            for space in rooms.keys().copied().chain(1..=more as u64) {
                settle(pool, space).await;
            }
            println!("{} moved on in {:?}", count + more, settling.elapsed());
        })
        .await;
    let moved: i64 = sqlx::query_scalar("SELECT count(*) FROM groups WHERE epoch >= 1 << 20")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(moved as usize, if lost { count + more } else { 0 });
    let back = Instant::now();
    futures_util::future::join(alice.go_on(), bob.go_on()).await;
    println!("the apps are back after {:?}", back.elapsed());
    for (space, chat) in &rooms {
        alice.app(*space).says(*chat, "all of them");
    }
    // Bob looks at the last of them.
    let (open, chat) = rooms.last_key_value().unwrap();
    bob.app(*open).looks_at(*chat);
    let began = Instant::now();
    let looked_at = std::cell::OnceCell::new();
    let took = run([&mut alice, &mut bob], "all of them", |all| {
        if all_heard(all, *open, &["all of them"]) {
            looked_at.get_or_init(|| began.elapsed());
        }
        rooms
            .keys()
            .all(|space| all_heard(all, *space, &["all of them"]))
    })
    .await;
    println!("{count} conversations read again after {took:?}, the open one after {looked_at:?}");
    let busiest: Vec<i64> = sqlx::query_scalar(
        "SELECT count(*) FROM group_commits WHERE epoch >= 1 << 20
         GROUP BY date_trunc('second', created_at) ORDER BY date_trunc('second', created_at)",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    println!("groups begun again in each second: {busiest:?}");
}
