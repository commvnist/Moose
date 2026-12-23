//! Private mode's doors: who is told this server's, and who still wouldn't get in, against real servers on real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL), one behind a stand-in for its Caddy.

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use moose_server::doors::{self, Door};
use sha2::{Digest, Sha256};

const FIRST: &str = "00112233445566778899aabbccddeeff";
const SECOND: &str = "ffeeddccbbaa99887766554433221100";
/// What a private server's Caddy does: takes the door off a request's path
/// and says which it was; answers 404 with nothing in it to any without.
#[derive(Clone, Default)]
struct Front(Arc<Mutex<Gate>>);

#[derive(Default)]
struct Gate {
    behind: Option<SocketAddr>,
    doors: Vec<&'static str>,
    private: bool,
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
}

async fn pass(front: Front, request: axum::extract::Request) -> axum::response::Response {
    use axum::response::IntoResponse;
    let (parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().unwrap().as_str().to_owned();
    let door = path.get(1..33).filter(|d| Door::parse(d).is_some());
    let missing = || axum::http::StatusCode::NOT_FOUND.into_response();
    let (behind, through) = {
        let gate = front.0.lock().unwrap();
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

fn private(door: &str) -> impl FnOnce(&mut moose_server::config::Config) {
    let door = Door::parse(door);
    move |c| {
        c.door = door;
        c.private = true;
    }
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
