//! Private mode's doors: who is told this server's, whose it keeps, and who
//! still wouldn't get in, against real servers on real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL), one behind a stand-in for its Caddy.

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::kept::{Recorder, move_there, until_ready_to_move};
use common::*;
use moose_core::address::Host;
use moose_server::doors::{self, Door, Give, Named};
use moose_server::peer::{self, PullError};
use sha2::{Digest, Sha256};

const A: &str = "a.example";
const B: &str = "b.example";
const FIRST: &str = "00112233445566778899aabbccddeeff";
const SECOND: &str = "ffeeddccbbaa99887766554433221100";
const MADE_UP: &str = "0123456789abcdef0123456789abcdef";

/// What a private server's Caddy does: takes the door off a request's path
/// and says which it was; answers 404 with nothing in it to any without.
#[derive(Clone, Default)]
struct Front(Arc<Mutex<Gate>>);

#[derive(Default)]
struct Gate {
    behind: Option<SocketAddr>,
    doors: Vec<&'static str>,
    private: bool,
    /// The doors asked through, right or not.
    asked: Vec<String>,
}

impl Front {
    async fn start(&self) -> webauthn_rs::prelude::Url {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let front = self.clone();
        let router = axum::Router::new().fallback(move |request| pass(front.clone(), request));
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        origin.parse().unwrap()
    }

    fn set(&self, change: impl FnOnce(&mut Gate)) {
        change(&mut self.0.lock().unwrap());
    }

    fn asked(&self, door: &str) -> usize {
        let gate = self.0.lock().unwrap();
        gate.asked.iter().filter(|asked| *asked == door).count()
    }
}

async fn pass(front: Front, request: axum::extract::Request) -> axum::response::Response {
    use axum::response::IntoResponse;
    let (parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().unwrap().as_str().to_owned();
    let door = path.get(1..33).filter(|d| Door::parse(d).is_some());
    let missing = || axum::http::StatusCode::NOT_FOUND.into_response();
    let (behind, through) = {
        let mut gate = front.0.lock().unwrap();
        gate.asked.extend(door.map(str::to_owned));
        let through = door.filter(|door| gate.doors.contains(door));
        if gate.private && through.is_none() {
            return missing();
        }
        (gate.behind, through)
    };
    let Some(behind) = behind else {
        return axum::http::StatusCode::BAD_GATEWAY.into_response();
    };
    let rest = if through.is_some() {
        &path[33..]
    } else {
        &path
    };
    let mut headers = parts.headers;
    headers.remove(axum::http::header::HOST);
    headers.remove(doors::CAME_THROUGH);
    if let Some(door) = through {
        headers.insert(doors::CAME_THROUGH, door.parse().unwrap());
    }
    let body = axum::body::to_bytes(body, 1 << 24).await.unwrap();
    let answer = reqwest::Client::new()
        .request(parts.method, format!("http://{behind}{rest}"))
        .headers(headers)
        .body(body)
        .send()
        .await;
    let Ok(answer) = answer else {
        return axum::http::StatusCode::BAD_GATEWAY.into_response();
    };
    let (status, mut headers) = (answer.status(), answer.headers().clone());
    headers.remove(axum::http::header::TRANSFER_ENCODING);
    (status, headers, answer.bytes().await.unwrap()).into_response()
}

fn host(name: &str) -> Host {
    Host::parse(name).unwrap()
}

/// Waits until `true`, for at most two minutes.
async fn until<F: Future<Output = bool>>(what: &str, holds: impl Fn() -> F) {
    let started = Instant::now();
    while !holds().await {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "never: {what}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `private-check`'s lines at `server`.
async fn checked(server: &TestServer) -> Vec<String> {
    doors::check_in(&server.app.config, server.pool.clone())
        .await
        .unwrap()
}

async fn until_checked(server: &TestServer, line: &str) {
    until(line, async || {
        checked(server).await.iter().any(|l| l == line)
    })
    .await;
}

/// Alice's conversation on `server`, her home, with Bob, whose home is
/// another's.
async fn conversation(server: &TestServer, alice: (&Person, &str), bob: (&Person, &str)) -> u64 {
    let (mut a, _) = Client::login_with(server, alice.0, alice.0.document_at(alice.1, 1)).await;
    let space = a.create_space(pb::SpaceKind::Direct).await.unwrap();
    a.open_space(space).await.unwrap();
    let found = Change::Found(pb::Found {
        name: "Chat".into(),
        owner_document: Some(alice.0.document_at(alice.1, 1)),
        kind: pb::SpaceKind::Direct.into(),
        ..Default::default()
    });
    a.submit(sign_entry(&alice.0.identity, 0, None, now(), found))
        .await
        .unwrap();
    let entry = a.entry(&alice.0.identity, invite_for(b"code", bob.0)).await;
    a.submit(entry).await.unwrap();
    let (mut b, _) = Client::login_with(server, bob.0, bob.0.document_at(bob.1, 1)).await;
    b.open_space(space).await.unwrap();
    let joined = Change::Join(pb::Join {
        invite_code: b"code".to_vec(),
        identity_document: Some(bob.0.document_at(bob.1, 1)),
        ..Default::default()
    });
    let entry = b.entry(&bob.0.identity, joined).await;
    b.submit(entry).await.unwrap();
    space
}

/// `person`'s account at `server`, signed in: its session's token.
async fn account(server: &TestServer, person: &Person, address: &str) -> String {
    Client::login_with(server, person, person.document_at(address, 1))
        .await
        .1
        .unwrap();
    let name = address.split('@').next().unwrap();
    make_home_account(server, person, name).await;
    session(server, name).await
}

async fn session(server: &TestServer, name: &str) -> String {
    let token: [u8; 32] = moose_server::random_bytes();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at) VALUES ($1, $2, now() + interval '1 day')",
    )
    .bind(Sha256::digest(token).as_slice())
    .bind(name)
    .execute(&server.pool)
    .await
    .unwrap();
    B64.encode(token)
}

async fn post(
    server: &TestServer,
    path: &str,
    token: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    let answer = reqwest::Client::new()
        .post(format!("http://{}{path}", server.addr))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status().as_u16(), 200);
    answer.json().await.unwrap()
}

async fn pull(from: &TestServer, at: &str, space: u64) -> Result<pb::PeerLog, PullError> {
    let path = format!("/v1/peer/spaces/{space}/log");
    peer::pull(
        &from.app,
        &host(at),
        &path,
        Duration::from_secs(10),
        1 << 20,
    )
    .await
}

/// Two servers with a conversation on each of someone of the other's: B
/// behind `front`, not private yet, and Alice's token at A.
struct Pair {
    a: TestServer,
    b: TestServer,
    /// The conversation on B.
    space: u64,
    alice: String,
}

async fn pair(front: &Front) -> Pair {
    let origin = front.start().await;
    let mut all = servers_each(&[A, B], |i, _, c| {
        if i == 0 {
            c.peer_origins.insert(host(B), origin.clone());
        }
    })
    .await;
    let (b, a) = (all.pop().unwrap(), all.pop().unwrap());
    front.set(|gate| gate.behind = Some(b.addr));
    let (alice, bob) = (Person::new(), Person::new());
    let token = account(&a, &alice, "alice@a.example").await;
    account(&b, &bob, "bob@b.example").await;
    let (alice, bob) = ((&alice, "alice@a.example"), (&bob, "bob@b.example"));
    conversation(&a, alice, bob).await;
    let space = conversation(&b, bob, alice).await;
    Pair {
        a,
        b,
        space,
        alice: token,
    }
}

fn private(door: &str) -> impl FnOnce(&mut moose_server::config::Config) {
    let door = Door::parse(door);
    move |c| {
        c.door = door;
        c.private = true;
    }
}

#[tokio::test]
async fn a_private_server_tells_those_it_deals_with_its_door_and_is_reached_by_it() {
    let log = Log::of_all_threads();
    let front = Front::default();
    let Pair {
        mut a,
        mut b,
        space,
        alice,
    } = pair(&front).await;

    // Private, and told at once at its start.
    front.set(|gate| {
        gate.private = true;
        gate.doors = vec![FIRST];
    });
    b = b.restart_with(private(FIRST)).await;
    until_checked(&b, "server: a.example ok").await;
    pull(&a, B, space).await.unwrap();
    assert!(a.app.peers.key(&host(B), false).await.is_ok());

    // Those who know it from no request of B's don't get in.
    let stranger = servers_each(&["c.example"], |_, _, c| {
        c.peer_origins = a.app.config.peer_origins.clone();
    })
    .await;
    assert!(stranger[0].app.peers.key(&host(B), false).await.is_err());

    // Alice's app gets the door of the home of someone she talks to, and
    // of no server she only asks about.
    let ask = serde_json::json!({ "servers": [B, "d.example", "not a server"] });
    let known = post(&a, "/v1/account/doors", &alice, ask.clone()).await;
    assert_eq!(known, serde_json::json!({ "doors": { B: FIRST } }));
    account(&a, &Person::new(), "carol@a.example").await;
    let carol = session(&a, "carol").await;
    let known = post(&a, "/v1/account/doors", &carol, ask).await;
    assert_eq!(known, serde_json::json!({ "doors": {} }));

    // The door is stored: A, started again, needs no word from B.
    until("B's door is stored", async || {
        let stored = "SELECT EXISTS (SELECT 1 FROM doors WHERE domain = $1 AND door = $2)";
        sqlx::query_scalar(stored)
            .bind(B)
            .bind(FIRST)
            .fetch_one(&a.pool)
            .await
            .unwrap()
    })
    .await;

    // The door changes while A is off: B says A doesn't know, and tells it
    // once it is back.
    let (addr, config) = (a.addr, a.app.config.clone());
    let pool = a.pool.clone();
    a.stop().await;
    front.set(|gate| gate.doors = vec![SECOND]);
    b = b.restart_with(private(SECOND)).await;
    until_checked(&b, "server: a.example waiting").await;
    // Not before the test has seen that it is needed.
    sqlx::query("UPDATE doors SET next_at = 1 << 40")
        .execute(&b.pool)
        .await
        .unwrap();
    std::fs::create_dir_all(&config.media_dir).unwrap();
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    a = TestServer::start_listening(listener, pool, |c| *c = config).await;
    until("A took up B's first door", async || {
        a.app.peers.key(&host(B), false).await.is_err() && front.asked(FIRST) > 0
    })
    .await;
    sqlx::query("UPDATE doors SET next_at = 0")
        .execute(&b.pool)
        .await
        .unwrap();
    until_checked(&b, "server: a.example ok").await;
    pull(&a, B, space).await.unwrap();

    // And while A is there: at B's start, though it was greeted lately.
    front.set(|gate| gate.doors = vec![FIRST]);
    b = b.restart_with(private(FIRST)).await;
    until_checked(&b, "server: a.example ok").await;

    // Private mode off again, and its door with it: reached as before.
    front.set(|gate| {
        gate.private = false;
        gate.doors = vec![];
    });
    pull(&a, B, space).await.unwrap();

    let log = log.text();
    assert!(log.contains(A), "nothing was logged of A");
    for door in [FIRST, SECOND] {
        assert!(!log.contains(door), "a door is in the log");
    }
}

#[tokio::test]
async fn a_door_is_kept_only_with_its_servers_signature_and_card_behind_it() {
    let front = Front::default();
    let Pair { a, b, space, .. } = pair(&front).await;
    front.set(|gate| gate.doors = vec![FIRST, SECOND]);
    let b = b.restart_with(|c| c.door = Door::parse(FIRST)).await;
    until_checked(&b, "server: a.example ok").await;
    pull(&a, B, space).await.unwrap();

    let time = moose_server::gateway::now_seconds();
    let hello = async |signature: String, door: &str| {
        let answer = reqwest::Client::new()
            .get(format!("http://{}{}", a.addr, doors::HELLO))
            .header(peer::HEADER, signature)
            .header(doors::HEADER, door)
            .send()
            .await
            .unwrap();
        answer.status().as_u16()
    };
    let signed = || peer::sign(&b.app, &host(A), "GET", doors::HELLO, &[], time);
    let forged = format!("{B} {time} {}", B64.encode([7; 64]));
    let passes = async || pull(&a, B, space).await.unwrap();

    // One that works, but that B's key didn't sign a request with.
    assert_eq!(hello(forged, SECOND).await, 401);
    let asked = front.asked(SECOND);
    assert!(asked > 0, "it wasn't tried");
    passes().await;
    assert_eq!(front.asked(SECOND), asked, "a forged door was kept");

    // One that B's key signed a request with, but leads nowhere.
    assert_eq!(hello(signed(), MADE_UP).await, 401);
    let asked = front.asked(MADE_UP);
    assert!(asked > 0, "it wasn't tried");
    passes().await;
    assert_eq!(front.asked(MADE_UP), asked, "a door to nowhere was kept");

    // And both.
    assert_eq!(hello(signed(), SECOND).await, 204);
    let asked = front.asked(SECOND);
    passes().await;
    assert!(front.asked(SECOND) > asked);
}

/// A server that knows no hello says so with Moose's own 404.
#[tokio::test]
async fn a_server_of_an_older_version_is_told_apart_from_one_that_doesnt_answer() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let json = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let as_json = json.clone();
    let router = axum::Router::new().fallback(move || {
        let json = as_json.load(std::sync::atomic::Ordering::SeqCst);
        async move {
            use axum::response::IntoResponse;
            let missing = axum::http::StatusCode::NOT_FOUND;
            if json {
                let body =
                    serde_json::json!({ "code": "NOT_FOUND", "message": "No.", "reference": "r" });
                (missing, axum::Json(body)).into_response()
            } else {
                missing.into_response()
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.domain = host(A);
        c.door = Door::parse(FIRST);
        c.peer_origins.insert(host(B), origin.parse().unwrap());
    })
    .await;
    let (alice, bob) = (Person::new(), Person::new());
    account(&server, &alice, "alice@a.example").await;
    let (alice, bob) = ((&alice, "alice@a.example"), (&bob, "bob@b.example"));
    conversation(&server, alice, bob).await;
    let server = server.restart_with(|_| {}).await;
    until_checked(&server, "server: b.example waiting").await;
    json.store(true, std::sync::atomic::Ordering::SeqCst);
    sqlx::query("UPDATE doors SET next_at = 0")
        .execute(&server.pool)
        .await
        .unwrap();
    until_checked(&server, "server: b.example old").await;
}

#[tokio::test]
async fn who_wouldnt_get_in_is_counted_until_they_come_through_the_door() {
    let (server, owner, mut client) = founded_with(|c| {
        c.bots = true;
        c.door = Door::parse(FIRST);
    })
    .await;
    // At home here, on two devices.
    let home = format!("owner@{DOMAIN}");
    Client::login_with(&server, &owner, owner.document_at(&home, 2))
        .await
        .1
        .unwrap();
    make_home_account(&server, &owner, "owner").await;
    let laptop = session(&server, "owner").await;
    session(&server, "owner").await;
    // From elsewhere.
    let entry = client.entry(&owner.identity, invite(b"open")).await;
    client.submit(entry).await.unwrap();
    let guest = Person::new();
    let (mut joining, ready) = Client::login(&server, &guest).await;
    assert_eq!(ready.door, "", "a stranger was given the door");
    let entry = joining.entry(&guest.identity, join(&guest, b"open")).await;
    joining.submit(entry).await.unwrap();
    // And a webhook.
    let text = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, text).await;
    let channel = client.submit(entry).await.unwrap().sequence;
    let hook = Change::CreateWebhook(pb::CreateWebhook {
        channel,
        name: "CI".into(),
        token_hash: Sha256::digest(b"token").to_vec(),
        relay_bot: vec![],
    });
    let entry = client.entry(&owner.identity, hook).await;
    let hook = client.submit(entry).await.unwrap().sequence;
    let counts = async |server: &TestServer| checked(server).await[..4].join(", ");
    let outside = "devices: 2, elsewhere: 1, webhooks: 1, invites: 1";
    assert_eq!(counts(&server).await, outside);

    // The app's word counts for this device alone, and for this door.
    let door = |door: &str| serde_json::json!({ "door": door });
    let answer = post(&server, "/v1/account/door", &laptop, door(SECOND)).await;
    let known = serde_json::json!({ "door": FIRST, "private": false });
    assert_eq!(answer, known);
    assert_eq!(counts(&server).await, outside);
    post(&server, "/v1/account/door", &laptop, door(FIRST)).await;
    let refused = reqwest::Client::new()
        .get(format!("http://{}/v1/account/door", server.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status().as_u16(), 401);

    // A member's app that connects, and a post that comes, through it.
    let front = Front::default();
    let through = front.start().await;
    front.set(|gate| {
        gate.behind = Some(server.addr);
        gate.doors = vec![FIRST];
    });
    let token = B64.encode(b"token");
    let posted = async |at: String| {
        let answer = reqwest::Client::new()
            .post(format!("{at}/v1/hooks/{hook}/{token}"))
            .body(r#"{"content":"built"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status().as_u16(), 204);
    };
    posted(format!("http://{}", server.addr)).await;
    Client::login(&server, &guest).await;
    let one = "devices: 1, elsewhere: 1, webhooks: 1, invites: 1";
    assert_eq!(counts(&server).await, one);
    posted(format!("{through}{FIRST}")).await;
    let (mut came, challenge) = Client::open_through(&server, FIRST).await;
    let ready = came
        .sign_in(&guest, guest.document(1, vec![]), challenge)
        .await
        .unwrap();
    assert_eq!(ready.door, FIRST);
    until("the member's app is counted in", async || {
        counts(&server).await == "devices: 1, elsewhere: 0, webhooks: 0, invites: 1"
    })
    .await;

    // Private: what is made from now on carries the door, and what was made
    // before counts on. Under another door everything counts again.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let server = server.restart_with(private(FIRST)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (mut client, _) = Client::login_with(&server, &owner, owner.document_at(&home, 2)).await;
    let entry = client
        .entry(&owner.identity, invite(b"with the door"))
        .await;
    client.submit(entry).await.unwrap();
    let one = "devices: 1, elsewhere: 0, webhooks: 0, invites: 1";
    assert_eq!(counts(&server).await, one);
    let server = server.restart_with(private(SECOND)).await;
    let all = "devices: 2, elsewhere: 1, webhooks: 1, invites: 2";
    assert_eq!(counts(&server).await, all);
}

#[tokio::test]
async fn the_setup_link_carries_the_door_while_private() {
    // Its own folder and settings, on a database `new_claim_link` can open.
    let mut config = TestServer::start().await.app.config.clone();
    config.database_url = empty_database().await;
    std::fs::create_dir_all(&config.media_dir).unwrap();
    private(FIRST)(&mut config);
    let begins = format!("https://{DOMAIN}/{FIRST}/claim#");
    let started = moose_server::start(config.clone()).await.unwrap();
    assert!(started.claim_link().unwrap().starts_with(&begins));
    let made = moose_server::new_claim_link(&config).await.unwrap();
    assert!(made.unwrap().starts_with(&begins));
    std::fs::remove_dir_all(&config.media_dir).unwrap();
}

/// A request's path, and the door that came with it.
type Asked = (String, Option<String>);

/// A server of another's making: what it is asked, with the door each
/// request carried.
#[derive(Clone)]
struct Other {
    asked: Arc<Mutex<Vec<Asked>>>,
    origin: webauthn_rs::prelude::Url,
}

impl Other {
    /// Answers after `wait`: 204 to a hello, where `greets`, and 404 with
    /// nothing in it to all else.
    async fn start(greets: bool, wait: Duration) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::<Mutex<Vec<_>>>::default();
        let heard = asked.clone();
        let router = axum::Router::new().fallback(move |request: axum::extract::Request| {
            let door = request.headers().get(doors::HEADER);
            let door = door.map(|door| door.to_str().unwrap().to_owned());
            let path = request.uri().path().to_owned();
            let hello = path == doors::HELLO;
            heard.lock().unwrap().push((path, door));
            async move {
                tokio::time::sleep(wait).await;
                if greets && hello {
                    axum::http::StatusCode::NO_CONTENT
                } else {
                    axum::http::StatusCode::NOT_FOUND
                }
            }
        });
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            asked,
            origin: origin.parse().unwrap(),
        }
    }

    /// The doors that came with requests whose path begins with `path`.
    fn doors(&self, path: &str) -> Vec<Option<String>> {
        let asked = self.asked.lock().unwrap();
        let asked = asked.iter().filter(|(at, _)| at.starts_with(path));
        asked.map(|(_, door)| door.clone()).collect()
    }
}

/// Anyone can sign in and name any server to copy a conversation from.
#[tokio::test]
async fn a_server_only_a_stranger_named_isnt_told_the_door() {
    let far = Other::start(true, Duration::ZERO).await;
    let server = servers_each(&[A], |_, _, c| {
        c.door = Door::parse(FIRST);
        c.peer_origins
            .insert(host("far.example"), far.origin.clone());
    })
    .await
    .remove(0);
    let ask = async |person: &Person, address: &str| {
        let (mut client, _) =
            Client::login_with(&server, person, person.document_at(address, 1)).await;
        let _ = client
            .request(Request::MoveSpace(pb::MoveSpace {
                from: "far.example".into(),
                space: 7,
                root_hash: vec![7; 32],
                grant: None,
            }))
            .await;
        let _ = client
            .request(Request::KeepReplica(pb::KeepReplica {
                from: "far.example".into(),
                space: 7,
                root_hash: vec![7; 32],
            }))
            .await;
    };
    ask(&Person::new(), "mallory@far.example").await;
    let told = far.doors("/v1/peer/spaces/7/log");
    assert!(!told.is_empty(), "it wasn't asked at all");
    assert!(
        told.iter().all(Option::is_none),
        "a stranger's server got the door"
    );

    // Someone with an account here answers for what they name.
    let alice = Person::new();
    account(&server, &alice, "alice@a.example").await;
    ask(&alice, "alice@a.example").await;
    let told = far.doors("/v1/peer/spaces/7/log");
    assert!(told.contains(&Some(FIRST.into())));
    // Neither made it one this server deals with.
    assert!(far.doors(doors::HELLO).is_empty());
}

/// Any member may name any server to move a conversation to.
#[tokio::test]
async fn a_server_named_to_move_a_conversation_to_isnt_told_the_door() {
    let far = Other::start(true, Duration::ZERO).await;
    let server = servers_each(&[A], |_, _, c| {
        c.door = Door::parse(FIRST);
        c.peer_origins
            .insert(host("far.example"), far.origin.clone());
    })
    .await
    .remove(0);
    let (alice, bob) = (Person::new(), Person::new());
    account(&server, &alice, "alice@a.example").await;
    let who = ((&alice, "alice@a.example"), (&bob, "bob@b.example"));
    let space = conversation(&server, who.0, who.1).await;
    let (mut b, _) = Client::login_with(&server, &bob, bob.document_at("bob@b.example", 1)).await;
    b.open_space(space).await.unwrap();
    let head = b.head().await.sequence;
    let to_far = Change::HubMove(pb::HubMove {
        space: 9,
        to_domain: "far.example".into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: head,
        reachability: vec![],
    });
    let entry = b.entry(&bob.identity, to_far).await;
    b.submit(entry).await.unwrap_err();
    let told = far.doors("/v1/peer/moves/9");
    assert_eq!(told, [None]);
}

/// A new link is meant to shut a banned person out.
#[tokio::test]
async fn someone_banned_gets_no_new_door_and_their_server_neither() {
    let far = Other::start(true, Duration::ZERO).await;
    let (server, owner, mut client) = founded_with(|c| {
        c.door = Door::parse(FIRST);
        for name in ["far.example", "near.example"] {
            c.peer_origins.insert(host(name), far.origin.clone());
        }
    })
    .await;
    // Bob is a member with an account here, and has a conversation here with
    // Mallory, whose home is elsewhere.
    let entry = client.entry(&owner.identity, invite(b"open")).await;
    client.submit(entry).await.unwrap();
    let (bob, mallory) = (Person::new(), Person::new());
    let (home, away) = (format!("bob@{DOMAIN}"), "mallory@far.example");
    let token = account(&server, &bob, &home).await;
    let (mut at, _) = Client::login_with(&server, &bob, bob.document_at(&home, 1)).await;
    let joined = Change::Join(pb::Join {
        invite_code: b"open".to_vec(),
        identity_document: Some(bob.document_at(&home, 1)),
        ..Default::default()
    });
    let entry = at.entry(&bob.identity, joined).await;
    at.submit(entry).await.unwrap();
    let space = conversation(&server, (&bob, &home), (&mallory, away)).await;
    let door = async |server: &TestServer| -> serde_json::Value {
        let answer = reqwest::Client::new()
            .get(format!("http://{}/v1/account/door", server.addr))
            .bearer_auth(&token)
            .send();
        answer.await.unwrap().json().await.unwrap()
    };
    let in_conversation = async |server: &TestServer| {
        let (mut at, _) = Client::login_with(server, &bob, bob.document_at(&home, 1)).await;
        at.open_space(space).await.unwrap().door
    };
    assert_eq!(door(&server).await["door"], FIRST);
    assert_eq!(in_conversation(&server).await, FIRST);
    assert!(checked(&server).await.contains(&"banned: 0".into()));
    let server = server.restart_with(|_| {}).await;
    until("Mallory's server is greeted", async || {
        !far.doors(doors::HELLO).is_empty()
    })
    .await;

    let (mut client, _) = Client::login(&server, &owner).await;
    let ban = Change::Ban(pb::Ban {
        member: bob.id().to_vec(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, ban).await;
    client.submit(entry).await.unwrap();
    // Nor does one this server no longer deals with.
    sqlx::query("INSERT INTO doors (domain) VALUES ('near.example')")
        .execute(&server.pool)
        .await
        .unwrap();
    let server = server.restart_with(|c| c.door = Door::parse(SECOND)).await;
    assert_eq!(door(&server).await["door"], serde_json::Value::Null);
    assert_eq!(in_conversation(&server).await, "");
    let lines = checked(&server).await;
    assert!(lines.contains(&"devices: 0".into()), "{lines:?}");
    assert!(lines.contains(&"banned: 1".into()), "{lines:?}");
    let greeted = far.doors(doors::HELLO).len();
    tokio::time::sleep(Duration::from_secs(8)).await;
    let told = far.doors("/");
    assert!(
        !told.contains(&Some(SECOND.into())),
        "the new door went out"
    );
    assert_eq!(far.doors(doors::HELLO).len(), greeted);
    // It is named all the same: it loses its way in with the old one.
    let lines = checked(&server).await;
    assert!(
        lines.contains(&"server: far.example untold".into()),
        "{lines:?}"
    );
    // Who has the door goes on using it.
    let known = post(
        &server,
        "/v1/account/door",
        &token,
        serde_json::json!({ "door": SECOND }),
    );
    assert_eq!(known.await["door"], SECOND);

    // Once the ban is lifted they get it as anyone does, removed from the
    // community though they still are.
    let (mut client, _) = Client::login(&server, &owner).await;
    let unban = Change::Unban(pb::Unban {
        member: bob.id().to_vec(),
    });
    let entry = client.entry(&owner.identity, unban).await;
    client.submit(entry).await.unwrap();
    assert_eq!(door(&server).await["door"], SECOND);
    assert_eq!(in_conversation(&server).await, SECOND);
    let server = server.restart_with(|_| {}).await;
    until("Mallory's server is told", async || {
        far.doors(doors::HELLO).contains(&Some(SECOND.into()))
    })
    .await;
    drop(server);
}

/// People of other servers may be in no community here, only in a
/// conversation.
#[tokio::test]
async fn someone_who_only_shares_a_conversation_is_counted_until_they_come_through() {
    let server = servers_each(&[A], |_, _, c| c.door = Door::parse(FIRST))
        .await
        .remove(0);
    let (alice, bob) = (Person::new(), Person::new());
    account(&server, &alice, "alice@a.example").await;
    let space = conversation(
        &server,
        (&alice, "alice@a.example"),
        (&bob, "bob@b.example"),
    )
    .await;
    assert!(checked(&server).await.contains(&"elsewhere: 1".into()));
    let (mut came, challenge) = Client::open_through(&server, FIRST).await;
    let document = bob.document_at("bob@b.example", 1);
    came.sign_in(&bob, document, challenge).await.unwrap();
    assert!(checked(&server).await.contains(&"elsewhere: 1".into()));
    assert!(came.open_space(space).await.unwrap().member);
    assert!(checked(&server).await.contains(&"elsewhere: 0".into()));
}

/// One that knew no hello may have been updated: its next request brings
/// one, and not each of them does.
#[tokio::test]
async fn a_server_that_knew_no_hello_is_asked_again_once_it_calls() {
    let front = Front::default();
    let Pair { a, b, space, .. } = pair(&front).await;
    front.set(|gate| gate.doors = vec![FIRST]);
    let b = b.restart_with(private(FIRST)).await;
    until_checked(&b, "server: a.example ok").await;
    let asked = async |ago: i64| {
        sqlx::query("UPDATE doors SET old = true, asked_at = $1, next_at = $1 + 3600")
            .bind(moose_server::gateway::now_seconds() as i64 - ago)
            .execute(&b.pool)
            .await
            .unwrap();
        // Until a round took that in.
        tokio::time::sleep(Duration::from_secs(6)).await;
        pull(&a, B, space).await.unwrap();
    };
    asked(5).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(checked(&b).await.contains(&"server: a.example old".into()));
    asked(120).await;
    until_checked(&b, "server: a.example ok").await;
}

/// Neither's door leads anywhere, so neither takes the other's hello.
#[tokio::test]
async fn servers_whose_doors_lead_nowhere_dont_greet_each_other_without_end() {
    let Pair { a, b, .. } = pair(&Front::default()).await;
    let began = Instant::now();
    let a = a.restart_with(|c| c.door = Door::parse(MADE_UP)).await;
    let b = b.restart_with(|c| c.door = Door::parse(MADE_UP)).await;
    let tries = async |server: &TestServer| -> i32 {
        sqlx::query_scalar("SELECT coalesce(max(tries), 0) FROM doors")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    for server in [&a, &b] {
        until("the first hello", async || tries(server).await > 0).await;
    }
    for _ in 0..100 {
        for (from, to) in [(&a, B), (&b, A)] {
            let _ = pull(from, to, 1).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let made = (tries(&a).await, tries(&b).await);
    // The time between two tries doubles from 5 seconds, however long this took.
    let most = 2 + (began.elapsed().as_secs() / 10) as i32;
    assert!(
        made.0 <= most && made.1 <= most,
        "greeted {made:?} times in {:?}",
        began.elapsed()
    );
}

/// Servers that take their time hold up nobody's hello but their own, and
/// one that answered before comes ahead of them.
#[tokio::test]
async fn servers_that_dont_answer_hold_up_no_other() {
    let slow = Other::start(true, Duration::from_secs(60)).await;
    let quick = Other::start(true, Duration::ZERO).await;
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.door = Door::parse(FIRST);
        c.peer_origins
            .insert(host("quick.example"), quick.origin.clone());
        for n in 0..80 {
            let name = format!("dead{n}.example");
            c.peer_origins.insert(host(&name), slow.origin.clone());
        }
        let listed = c.peer_origins.keys().cloned().collect();
        c.network = Some(moose_server::config::NetworkConfig::Keep(listed));
    })
    .await;
    until_checked(&server, "server: quick.example ok").await;
    let server = server.restart_with(|c| c.door = Door::parse(SECOND)).await;
    let started = Instant::now();
    until_checked(&server, "server: quick.example ok").await;
    assert!(started.elapsed() < Duration::from_secs(8));
}

/// What an app asks makes this server ask others: once each, however the
/// question is put, and not again right after.
#[tokio::test]
async fn a_question_for_doors_asks_each_server_once() {
    let far = Other::start(true, Duration::ZERO).await;
    let server = servers_each(&[A], |_, _, c| {
        c.peer_origins
            .insert(host("far.example"), far.origin.clone());
    })
    .await
    .remove(0);
    let alice = Person::new();
    let token = account(&server, &alice, "alice@a.example").await;
    let bob = Person::new();
    conversation(
        &server,
        (&alice, "alice@a.example"),
        (&bob, "bob@far.example"),
    )
    .await;
    // Its door, as if it had given it.
    sqlx::query(
        "INSERT INTO doors (domain, door) VALUES ('far.example', $1)
         ON CONFLICT (domain) DO UPDATE SET door = $1",
    )
    .bind(FIRST)
    .execute(&server.pool)
    .await
    .unwrap();
    let server = server.restart_with(|_| {}).await;
    until("its door is known", async || {
        let known = "/v1/x";
        let _ = server
            .app
            .peers
            .get_public(&host("far.example"), known, Duration::from_secs(5), 10)
            .await;
        far.doors(&format!("/{FIRST}")).len() > 1
    })
    .await;
    let confirmed = || {
        let asked = far.asked.lock().unwrap();
        let asked = asked.iter().filter(|(at, _)| at.contains("/moose/id/bob"));
        asked.count()
    };
    let before = confirmed();
    let ways = ["far.example", "FAR.example", "Far.Example"];
    let servers: Vec<&str> = (0..50).map(|n| ways[n % 3]).collect();
    let ask = serde_json::json!({ "servers": servers });
    for _ in 0..3 {
        let known = post(&server, "/v1/account/doors", &token, ask.clone()).await;
        assert_eq!(known, serde_json::json!({ "doors": {} }));
    }
    // Through the door, and without it, as where Moose doesn't answer.
    let asked = confirmed() - before;
    assert!((1..=2).contains(&asked), "asked {asked} times");
}

/// A ban names one key: the person's others count as banned too, those they
/// changed to and the one they take part under with their account.
#[tokio::test]
async fn a_banned_persons_other_keys_get_no_new_door_either() {
    let (server, owner, mut client) = founded_with(|c| c.door = Door::parse(FIRST)).await;
    let (carol, changed, dave, member) =
        (Person::new(), Person::new(), Person::new(), Person::new());
    let with_changed = account(&server, &changed, &format!("carol@{DOMAIN}")).await;
    let with_member = account(&server, &dave, &format!("dave@{DOMAIN}")).await;
    let (from, to) = (carol.id(), changed.id());
    let statement = moose_core::identity::sign_rotation(&carol.recovery, from, to, now());
    sqlx::query("INSERT INTO identity_rotations (old_identity_key, statement) VALUES ($1, $2)")
        .bind(carol.id().to_vec())
        .bind(statement.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO account_member_keys (name, member_key) VALUES ('dave', $1)")
        .bind(member.id().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let doors = async || {
        let mut doors = Vec::new();
        for token in [&with_changed, &with_member] {
            let answer = reqwest::Client::new()
                .get(format!("http://{}/v1/account/door", server.addr))
                .bearer_auth(token)
                .send();
            let answer: serde_json::Value = answer.await.unwrap().json().await.unwrap();
            doors.push(answer["door"].as_str().map(str::to_owned));
        }
        doors
    };
    assert_eq!(doors().await, [Some(FIRST.into()), Some(FIRST.into())]);
    for person in [&carol, &member] {
        let ban = Change::Ban(pb::Ban {
            member: person.id().to_vec(),
            ..Default::default()
        });
        let entry = client.entry(&owner.identity, ban).await;
        client.submit(entry).await.unwrap();
    }
    assert_eq!(doors().await, [None, None]);
}

/// Someone who once shared a conversation with a person here can bring its
/// log from then, or have another server serve it: neither they nor its hub
/// get the door by that, until the person here opens it.
#[tokio::test]
async fn a_copy_only_a_stranger_asked_for_tells_nobody_the_door() {
    for moves in [false, true] {
        let mut all = servers_each(&["c.example", A], |i, _, c| {
            if i == 1 {
                (c.door, c.private) = (Door::parse(FIRST), true);
            }
        })
        .await;
        let (a, c) = (all.pop().unwrap(), all.pop().unwrap());
        let (alice, mallory) = (Person::new(), Person::new());
        account(&a, &alice, "alice@a.example").await;
        account(&c, &mallory, "mallory@c.example").await;
        let who = ((&mallory, "mallory@c.example"), (&alice, "alice@a.example"));
        let space = conversation(&c, who.0, who.1).await;
        let document = || mallory.document_at("mallory@c.example", 1);
        let (mut at_c, _) = Client::login_with(&c, &mallory, document()).await;
        at_c.open_space(space).await.unwrap();
        let root = entry_hash(&at_c.entries().await.unwrap()[0]).to_vec();

        let (mut at_a, _) = Client::login_with(&a, &mallory, document()).await;
        let copy = if moves {
            let to = until_ready_to_move(&mut at_a, "c.example", space, &root).await;
            move_there(&mut at_c, &mallory, A, to).await;
            until("it lands", async || {
                sqlx::query_scalar::<_, bool>("SELECT landed FROM spaces WHERE id = $1")
                    .bind(to as i64)
                    .fetch_one(&a.pool)
                    .await
                    .unwrap()
            })
            .await;
            to
        } else {
            common::kept::until_kept(&mut at_a, "c.example", space, &root).await
        };
        until("it is served", async || {
            a.app.spaces.loaded(copy).await.is_some()
        })
        .await;
        let ready = at_a.open_space(copy).await.unwrap();
        assert!(ready.member);
        assert_eq!(ready.door, "", "moves: {moves}");
        // Whom it deals with is looked at when it starts, and each minute.
        let a = a.restart_with(|_| {}).await;
        until_checked(&a, "server: c.example unopened").await;

        let mine = alice.document_at("alice@a.example", 1);
        let (mut hers, _) = Client::login_with(&a, &alice, mine).await;
        if moves {
            // Her app asks for it before she opens it.
            hers.space = 0;
            let ask = Request::MoveSpace(pb::MoveSpace {
                from: "c.example".into(),
                space,
                root_hash: root.clone(),
                grant: None,
            });
            hers.request(ask).await.unwrap();
        } else {
            assert_eq!(hers.open_space(copy).await.unwrap().door, FIRST);
        }
        // Told, though no such door leads to A.
        until_checked(&a, "server: c.example waiting").await;
        // From now on it is a conversation with someone here.
        let (mut at_a, _) = Client::login_with(&a, &mallory, document()).await;
        assert_eq!(at_a.open_space(copy).await.unwrap().door, FIRST);
    }
}

/// As above, but Alice's app asks for the copy, which it does each time it
/// starts, and never opens it.
#[tokio::test]
async fn a_strangers_copy_counts_once_someone_here_asks_for_it() {
    let mut all = servers_each(&["c.example", A], |i, _, c| {
        if i == 1 {
            (c.door, c.private) = (Door::parse(FIRST), true);
        }
    })
    .await;
    let (a, c) = (all.pop().unwrap(), all.pop().unwrap());
    let (alice, mallory) = (Person::new(), Person::new());
    account(&a, &alice, "alice@a.example").await;
    account(&c, &mallory, "mallory@c.example").await;
    let who = ((&mallory, "mallory@c.example"), (&alice, "alice@a.example"));
    let space = conversation(&c, who.0, who.1).await;
    let (mut at_c, _) = Client::login_with(&c, who.0.0, mallory.document_at(who.0.1, 1)).await;
    at_c.open_space(space).await.unwrap();
    let root = entry_hash(&at_c.entries().await.unwrap()[0]).to_vec();
    let mut told = Vec::new();
    for (person, address) in [who.0, who.1] {
        let (mut at, _) = Client::login_with(&a, person, person.document_at(address, 1)).await;
        let copy = common::kept::until_kept(&mut at, "c.example", space, &root).await;
        until("it is served", async || {
            a.app.spaces.loaded(copy).await.is_some()
        })
        .await;
        common::kept::until_kept(&mut at, "c.example", space, &root).await;
        let mallorys = mallory.document_at("mallory@c.example", 1);
        let (mut hers, _) = Client::login_with(&a, &mallory, mallorys).await;
        told.push(hers.open_space(copy).await.unwrap().door);
    }
    assert_eq!(told, ["", FIRST]);
}

/// A copy that this server's own people don't count for follows its
/// conversation to whatever server somebody moves it to: that one is told
/// nothing, though the hub before it was told the door for others here.
#[tokio::test]
async fn a_copy_hands_no_door_to_the_server_its_conversation_moves_to() {
    let (to_a, to_c) = (Recorder::start().await, Recorder::start().await);
    let all = servers_each(&[A, "c.example", B], |i, _, c| {
        if i == 2 {
            c.door = Door::parse(FIRST);
            to_a.between(c, A);
            to_c.between(c, "c.example");
        }
    })
    .await;
    let (a, c, b) = (&all[0], &all[1], &all[2]);
    let mut chat = common::kept::conversation(a, pb::SpaceKind::Group).await;
    let mallory = Person::new();
    let theirs = "mallory@c.example";
    let alice = &chat.alice;
    common::kept::join_by_invite(a, &mut chat.at_a_alice, alice, &mallory, theirs).await;
    // Bob, at home on B, has another conversation with Alice, so A is told,
    // and never opens this one there.
    account(b, &chat.bob, "bob@b.example").await;
    let (alice, bob) = ((alice, "alice@a.example"), (&chat.bob, "bob@b.example"));
    conversation(b, bob, alice).await;
    let document = || mallory.document_at(theirs, 1);
    let (mut at_b, _) = Client::login_with(b, &mallory, document()).await;
    let copy = common::kept::until_kept(&mut at_b, A, chat.space, &chat.root).await;
    until("the hub is asked with the door", async || {
        to_a.doors("/v1/peer/heads").last() == Some(&Some(FIRST.into()))
    })
    .await;

    let mut at_c = common::kept::at_home(c, &mallory, theirs).await;
    let to = until_ready_to_move(&mut at_c, A, chat.space, &chat.root).await;
    let (mut at_a, _) = Client::login_with(a, &mallory, document()).await;
    at_a.open_space(chat.space).await.unwrap();
    move_there(&mut at_a, &mallory, "c.example", to).await;
    until("the copy follows", async || {
        to_c.doors("/v1/peer/heads").len() > 2
    })
    .await;
    let told = to_c.doors("/");
    assert!(told.iter().all(Option::is_none), "the door went out");

    // Once Bob opens it, its hub is told, as any he deals with.
    let (mut at_b, _) = Client::login_with(b, &chat.bob, bob.0.document_at(bob.1, 1)).await;
    at_b.open_space(copy).await.unwrap();
    until("its hub is told", async || {
        to_c.doors("/v1/peer/heads").last() == Some(&Some(FIRST.into()))
    })
    .await;
}

/// Who may be told is looked at as each request goes out.
#[tokio::test]
async fn a_ban_or_a_suspension_keeps_the_door_from_the_next_request() {
    for suspends in [false, true] {
        let (to_a, to_c) = (Recorder::start().await, Recorder::start().await);
        let all = servers_each(&[A, B], |i, _, c| {
            if i == 1 {
                c.door = Door::parse(FIRST);
                to_a.between(c, A);
                to_c.between(c, "c.example");
            }
        })
        .await;
        let (a, b) = (&all[0], &all[1]);
        let chat = common::kept::conversation(a, pb::SpaceKind::Group).await;
        let mut at_b = common::kept::at_home(b, &chat.bob, "bob@b.example").await;
        common::kept::until_kept(&mut at_b, A, chat.space, &chat.root).await;
        until("the hub is asked for its head", async || {
            !to_a.doors("/v1/peer/heads").is_empty()
        })
        .await;
        // From the first one on, which came before there was a copy.
        assert!(to_a.doors("/v1/").iter().all(Option::is_some));

        // Naming a server is good for that one alone.
        for (named, door) in [(A, None), ("c.example", Some(FIRST.to_string()))] {
            to_c.forget();
            let named = Named::new(chat.bob.id(), host(named));
            let (to, within) = (host("c.example"), Duration::from_secs(5));
            let give = Give::Named(&named);
            let asked = b.app.peers.get(&to, "/v1/x", ("", give), None, within, 99);
            asked.await.unwrap();
            assert_eq!(to_c.doors("/v1/x"), [door]);
        }

        if suspends {
            moose_server::operator::suspend(&b.pool, "bob")
                .await
                .unwrap();
        } else {
            common::kept::banned_from(b, &chat.bob).await;
        }
        // One under way meanwhile may still carry it.
        tokio::time::sleep(Duration::from_millis(500)).await;
        to_a.forget();
        until("the hub is asked again", async || {
            !to_a.doors("/v1/peer/heads").is_empty()
        })
        .await;
        let told = to_a.doors("/");
        assert!(told.iter().all(Option::is_none), "suspends: {suspends}");

        // What this process hears nothing of counts within seconds.
        if suspends {
            sqlx::query("UPDATE home_accounts SET suspended_at = NULL")
                .execute(&b.pool)
                .await
                .unwrap();
            until("the hub is asked with the door again", async || {
                to_a.doors("/v1/peer/heads").last() == Some(&Some(FIRST.into()))
            })
            .await;
        }
    }
}

/// Requests that wait for who is told to be worked out take one answer,
/// however fast what it rests on changes, and none misses a ban made before
/// it was asked for.
#[tokio::test]
async fn who_is_told_is_worked_out_once_for_all_who_wait_and_misses_no_ban() {
    let all = servers_each(&[A, B], |i, _, c| {
        if i == 1 {
            c.door = Door::parse(FIRST);
        }
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let chat = common::kept::conversation(a, pb::SpaceKind::Group).await;
    let mut at_b = common::kept::at_home(b, &chat.bob, "bob@b.example").await;
    common::kept::until_kept(&mut at_b, A, chat.space, &chat.root).await;
    let hub = host(A);
    let within = Duration::from_secs(20);
    let ask = async || {
        let asked = b
            .app
            .peers
            .get(&hub, "/v1/x", ("", Give::IfTold), None, within, 4096);
        asked.await.unwrap().door
    };
    assert!(ask().await);

    let app = b.app.clone();
    let changing = tokio::spawn(async move {
        loop {
            app.doors.changed();
            tokio::task::yield_now().await;
        }
    });
    tokio::task::yield_now().await;
    let worked_out = || {
        let times = &b.app.doors.worked_out;
        times.load(std::sync::atomic::Ordering::Relaxed)
    };
    let before = worked_out();
    let asked = futures_util::future::join_all((0..64).map(|_| ask())).await;
    let times = worked_out() - before;
    assert!(asked.iter().all(|door| *door));
    // The hub is asked for its head each second too.
    assert!(times <= 4, "worked out {times} times for 64");

    let owner = Person::new();
    let (mut client, _) = Client::login(b, &owner).await;
    let claim = b.claim_token.clone().unwrap();
    client
        .submit_with_token(found(&owner), &claim)
        .await
        .unwrap();
    let member = chat.bob.id().to_vec();
    for _ in 0..8 {
        for banned in [true, false] {
            let member = member.clone();
            let change = if banned {
                Change::Ban(pb::Ban {
                    member,
                    ..Default::default()
                })
            } else {
                Change::Unban(pb::Unban { member })
            };
            let entry = client.entry(&owner.identity, change).await;
            // Others wait as it is made.
            let others = futures_util::future::join_all((0..16).map(|_| ask()));
            let made = async {
                client.submit(entry).await.unwrap();
                ask().await
            };
            let (door, _) = tokio::join!(made, others);
            assert_eq!(door, !banned);
        }
    }
    changing.abort();
}

/// A copy counts for whoever here opened it, also once the one who asked
/// for it is gone, and after them for the next to open it.
#[tokio::test]
async fn a_copy_counts_as_long_as_one_who_opened_it_is_here() {
    let mut all = servers_each(&[A, B], |i, _, c| {
        if i == 1 {
            c.door = Door::parse(FIRST);
        }
    })
    .await;
    let (mut b, a) = (all.pop().unwrap(), all.pop().unwrap());
    let mut chat = common::kept::conversation(&a, pb::SpaceKind::Group).await;
    let (carol, dave) = (Person::new(), Person::new());
    let others = [(&carol, "carol@b.example"), (&dave, "dave@b.example")];
    for (person, address) in others {
        let alice = &chat.alice;
        common::kept::join_by_invite(&a, &mut chat.at_a_alice, alice, person, address).await;
        account(&b, person, address).await;
    }
    let mut at_b = common::kept::at_home(&b, &chat.bob, "bob@b.example").await;
    let copy = common::kept::until_kept(&mut at_b, A, chat.space, &chat.root).await;
    until("it is served", async || {
        b.app.spaces.loaded(copy).await.is_some()
    })
    .await;
    let opens = async |b: &TestServer, (person, address): (&Person, &str)| {
        let (mut at, _) = Client::login_with(b, person, person.document_at(address, 1)).await;
        at.open_space(copy).await.unwrap().door
    };
    let alice = (&chat.alice, "alice@a.example");
    assert_eq!(opens(&b, others[0]).await, FIRST);
    assert_eq!(opens(&b, others[1]).await, FIRST);

    common::kept::banned_from(&b, &chat.bob).await;
    // Whom it deals with is looked at when it starts, and each minute.
    b = b.restart_with(|_| {}).await;
    assert_eq!(opens(&b, alice).await, FIRST);
    until_checked(&b, "server: a.example waiting").await;

    // Noted beside the one who asked is Carol alone.
    moose_server::operator::suspend(&b.pool, "carol")
        .await
        .unwrap();
    b = b.restart_with(|_| {}).await;
    assert_eq!(opens(&b, alice).await, "");
    until_checked(&b, "server: a.example unopened").await;
    assert_eq!(opens(&b, others[1]).await, FIRST);
    until_checked(&b, "server: a.example waiting").await;
}

/// A hello due when its server is no longer told the door goes without it,
/// and the answer says nothing of the door.
#[tokio::test]
async fn an_answer_to_a_hello_without_the_door_doesnt_count() {
    let far = Other::start(true, Duration::ZERO).await;
    let (server, owner, mut client) = founded_with(|c| {
        c.door = Door::parse(FIRST);
        c.peer_origins
            .insert(host("far.example"), far.origin.clone());
    })
    .await;
    let (bob, mallory) = (Person::new(), Person::new());
    let home = format!("bob@{DOMAIN}");
    account(&server, &bob, &home).await;
    conversation(&server, (&bob, &home), (&mallory, "mallory@far.example")).await;
    let server = server.restart_with(|_| {}).await;
    until_checked(&server, "server: far.example ok").await;

    drop(client);
    (client, _) = Client::login(&server, &owner).await;
    let ban = Change::Ban(pb::Ban {
        member: bob.id().to_vec(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, ban).await;
    client.submit(entry).await.unwrap();
    // Due before who is dealt with is looked at again, a minute after the
    // start.
    sqlx::query("UPDATE doors SET next_at = 0, told = NULL")
        .execute(&server.pool)
        .await
        .unwrap();
    until("the hello goes without the door", async || {
        far.doors(doors::HELLO).last() == Some(&None)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let lines = checked(&server).await;
    assert!(
        !lines.contains(&"server: far.example ok".into()),
        "{lines:?}"
    );
}

/// Someone banned can found a conversation, and be in it as somebody else
/// too, whom nobody here knows.
#[tokio::test]
async fn a_conversation_nobody_of_this_servers_own_is_in_tells_no_door() {
    let (server, owner, mut client) = founded_with(|c| c.door = Door::parse(FIRST)).await;
    let (mallory, other) = (Person::new(), Person::new());
    let home = format!("mallory@{DOMAIN}");
    account(&server, &mallory, &home).await;
    let who = ((&mallory, home.as_str()), (&other, "other@far.example"));
    let space = conversation(&server, who.0, who.1).await;
    let door = async || {
        let document = other.document_at("other@far.example", 1);
        let (mut at, _) = Client::login_with(&server, &other, document).await;
        at.open_space(space).await.unwrap().door
    };
    assert_eq!(door().await, FIRST);
    let ban = Change::Ban(pb::Ban {
        member: mallory.id().to_vec(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, ban).await;
    client.submit(entry).await.unwrap();
    assert_eq!(door().await, "");
    let unban = Change::Unban(pb::Unban {
        member: mallory.id().to_vec(),
    });
    let entry = client.entry(&owner.identity, unban).await;
    client.submit(entry).await.unwrap();
    assert_eq!(door().await, FIRST);
    moose_server::operator::suspend(&server.pool, "mallory")
        .await
        .unwrap();
    assert_eq!(door().await, "");
}

/// People whom a log makes up don't keep the others of a server from being
/// asked about.
#[tokio::test]
async fn made_up_members_keep_no_real_ones_server_unreachable() {
    let front = Front::default();
    let Pair { a, b, .. } = pair(&front).await;
    front.set(|gate| gate.doors = vec![FIRST]);
    let b = b.restart_with(|c| c.door = Door::parse(FIRST)).await;
    until_checked(&b, "server: a.example ok").await;

    // The real one last, as a log has them.
    let mut people: Vec<Person> = (0..8).map(|_| Person::new()).collect();
    people.sort_by_key(Person::id);
    let real = people.last().unwrap();
    account(&b, real, "real@b.example").await;
    let carol = Person::new();
    let token = account(&a, &carol, "carol@a.example").await;
    let (mut client, _) =
        Client::login_with(&a, &carol, carol.document_at("carol@a.example", 1)).await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    let found = Change::Found(pb::Found {
        name: "Chat".into(),
        owner_document: Some(carol.document_at("carol@a.example", 1)),
        kind: pb::SpaceKind::Group.into(),
        ..Default::default()
    });
    let found = sign_entry(&carol.identity, 0, None, now(), found);
    client.submit(found).await.unwrap();
    for (n, person) in people.iter().enumerate() {
        let name = if n == 7 {
            "real".into()
        } else {
            format!("x{n}")
        };
        let address = format!("{name}@b.example");
        common::kept::join_by_invite(&a, &mut client, &carol, person, &address).await;
    }
    let ask = serde_json::json!({ "servers": [B] });
    let mut known = Vec::new();
    for _ in 0..2 {
        let doors = post(&a, "/v1/account/doors", &token, ask.clone()).await;
        known.push(doors["doors"][B] == FIRST);
    }
    assert_eq!(known, [false, true]);
}

/// A request brings the hello that is due sooner, but not a hello itself,
/// or two servers would go on greeting each other, nor one past the
/// allowance of its sender.
#[tokio::test]
async fn only_a_request_within_its_allowance_brings_a_hello_sooner() {
    let front = Front::default();
    // Its door leads nowhere, so A goes on being one to greet.
    let Pair { a, b, space, .. } = pair(&front).await;
    let b = b.restart_with(|c| c.door = Door::parse(FIRST)).await;
    until_checked(&b, "server: a.example waiting").await;
    let later = 1i64 << 40;
    let none_due = async || {
        sqlx::query("UPDATE doors SET next_at = $1, asked_at = 0")
            .bind(later)
            .execute(&b.pool)
            .await
            .unwrap();
        // A round has noted since that A is one to greet.
        tokio::time::sleep(Duration::from_secs(8)).await;
    };
    none_due().await;
    let due = async || -> i64 {
        sqlx::query_scalar("SELECT next_at FROM doors WHERE domain = $1")
            .bind(A)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    };
    assert_eq!(due().await, later);
    let ask = async |path: &str| {
        let time = moose_server::gateway::now_seconds();
        let answer = reqwest::Client::new()
            .get(format!("http://{}{path}", b.addr))
            .header(
                peer::HEADER,
                peer::sign(&a.app, &host(B), "GET", path, &[], time),
            )
            .send();
        answer.await.unwrap().status().as_u16()
    };
    let log = format!("/v1/peer/spaces/{space}/log");
    assert_eq!(ask(doors::HELLO).await, 204);
    assert_eq!(due().await, later, "a hello brought one");

    // On a busy machine one may get in between two that spend it, and brings
    // a hello: from the start again then.
    let mut refused = 0;
    for _ in 0..10 {
        let spent = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (app, spending) = (b.app.clone(), spent.clone());
        let spender = std::thread::spawn(move || {
            while spending.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = app.peer_limits.take(&host(A), Instant::now());
            }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        refused = ask(&log).await;
        spent.store(false, std::sync::atomic::Ordering::SeqCst);
        spender.join().unwrap();
        if refused == 429 {
            break;
        }
        none_due().await;
    }
    assert_eq!(refused, 429);
    assert_eq!(due().await, later, "one past its allowance brought one");

    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(ask(&log).await, 200);
    assert!(due().await < later);
}
