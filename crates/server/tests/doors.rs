//! Private mode's doors: who is told this server's, whose it keeps, and who
//! still wouldn't get in, against real servers on real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL), one behind a stand-in for its Caddy.

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use moose_core::address::Host;
use moose_server::doors::{self, Door};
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

/// Waits until `true`, for at most half a minute.
async fn until<F: Future<Output = bool>>(what: &str, holds: impl Fn() -> F) {
    let started = Instant::now();
    while !holds().await {
        assert!(started.elapsed() < Duration::from_secs(30), "never: {what}");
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
