//! The Android app's own line to its home (docs/design/0011): the pushes a
//! phone gets over a connection it keeps open, end to end against a real
//! PostgreSQL (MOOSE_TEST_DATABASE_URL), and between processes through
//! Valkey (MOOSE_TEST_VALKEY_URL).

mod common;

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A signed-in phone at `server`.
struct Phone {
    base: String,
    http: reqwest::Client,
    token: String,
    line: String,
}

impl Phone {
    /// Of a new account `name`, with a line subscribed.
    async fn new(server: &TestServer, name: &str) -> Self {
        let person = Person::new();
        Client::login(server, &person).await;
        make_home_account(server, &person, name).await;
        Self::again(server, name).await
    }

    /// Another device of the account `name`.
    async fn again(server: &TestServer, name: &str) -> Self {
        let token = random();
        sqlx::query(
            "INSERT INTO account_sessions (token_hash, name, expires_at) VALUES ($1, $2, now() + interval '1 day')",
        )
        .bind(Sha256::digest(token).as_slice())
        .bind(name)
        .execute(&server.pool)
        .await
        .unwrap();
        let phone = Self {
            base: format!("http://{}", server.addr),
            http: reqwest::Client::new(),
            token: B64.encode(token),
            line: random().iter().map(|b| format!("{b:02x}")).collect(),
        };
        assert_eq!(
            phone.subscribe(&format!("moose-line:{}", phone.line)).await,
            204
        );
        phone
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let answer = request.send().await.unwrap();
        let status = answer.status().as_u16();
        (status, answer.json().await.unwrap_or(Value::Null))
    }

    async fn subscribe(&self, endpoint: &str) -> u16 {
        let key = p256::SecretKey::random(&mut rand_core::OsRng);
        let key = key.public_key().to_encoded_point(false);
        let body = json!({ "endpoint": endpoint, "p256dh": B64.encode(key.as_bytes()), "auth": B64.encode([7; 16]) });
        self.call(Method::PUT, "/v1/push/subscription", Some(body))
            .await
            .0
    }

    /// A wake token, as the phone gives one to each server.
    async fn wake_token(&self) -> String {
        let (status, made) = self.call(Method::POST, "/v1/push/tokens", None).await;
        assert_eq!(status, 200);
        made["token"].as_str().unwrap().to_owned()
    }

    async fn wake(&self, token: &str, kind: &str) {
        let body = json!({ "wakes": [{ "token": token, "kind": kind }] });
        let (status, answer) = self.call(Method::POST, "/v1/push/wake", Some(body)).await;
        assert_eq!((status, answer), (200, json!({ "gone": [] })));
    }

    async fn ask(&self, line: &str, query: &str) -> reqwest::Response {
        self.http
            .get(format!("{}/v1/push/listen{query}", self.base))
            .bearer_auth(line)
            .send()
            .await
            .unwrap()
    }

    async fn listen(&self) -> Line {
        let answer = self.ask(&self.line, "?every=60").await;
        assert_eq!(answer.status(), 200);
        assert_eq!(answer.headers()["content-type"], "text/event-stream");
        Line {
            answer,
            read: Vec::new(),
        }
    }
}

impl Phone {
    async fn heard(&self, ids: &[&str]) -> u16 {
        self.http
            .post(format!("{}/v1/push/heard", self.base))
            .bearer_auth(&self.line)
            .json(&json!({ "ids": ids }))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }
}

struct Line {
    answer: reqwest::Response,
    read: Vec<u8>,
}

impl Line {
    /// The next push's id and body; None where the line ends.
    async fn next(&mut self) -> Option<(String, Vec<u8>)> {
        loop {
            if let Some(end) = self.read.windows(2).position(|two| two == b"\n\n") {
                let event: Vec<u8> = self.read.drain(..end + 2).collect();
                let event = String::from_utf8(event).unwrap();
                let field = |name: &str| {
                    event
                        .lines()
                        .find_map(|line| line.strip_prefix(name))
                        .map(str::to_owned)
                };
                let (Some(id), Some(data)) = (field("id: "), field("data: ")) else {
                    continue;
                };
                return Some((id, B64.decode(data).unwrap()));
            }
            match self.answer.chunk().await {
                Ok(Some(piece)) => self.read.extend(piece),
                _ => return None,
            }
        }
    }

    async fn soon(&mut self) -> (String, Vec<u8>) {
        tokio::time::timeout(Duration::from_secs(5), self.next())
            .await
            .expect("a push within 5 seconds")
            .expect("the line stays open")
    }

    async fn nothing(&mut self) {
        let next = tokio::time::timeout(Duration::from_secs(1), self.next()).await;
        assert!(next.is_err(), "a push, or the line's end: {next:?}");
    }

    async fn ends(&mut self) {
        let next = tokio::time::timeout(Duration::from_secs(5), self.next()).await;
        assert!(matches!(next, Ok(None)), "the line is still open: {next:?}");
    }
}

fn random() -> [u8; 32] {
    let mut bytes = [0; 32];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut bytes);
    bytes
}

async fn server() -> TestServer {
    TestServer::start().await
}

#[tokio::test]
async fn a_push_reaches_the_phone_over_its_line() {
    let server = server().await;
    let phone = Phone::new(&server, "erin").await;
    let token = phone.wake_token().await;
    let mut line = phone.listen().await;
    phone.wake(&token, "message").await;
    let (_, body) = line.soon().await;
    // As a push service gets it: the phone alone opens it.
    assert_eq!(body.len(), 16 + 4 + 1 + 65 + 64 + 1 + 16);
    line.nothing().await;
}

#[tokio::test]
async fn what_came_while_the_line_was_down_comes_once_it_is_back() {
    let server = server().await;
    let phone = Phone::new(&server, "erin").await;
    let (one, other) = (phone.wake_token().await, phone.wake_token().await);
    phone.wake(&one, "all").await;
    phone.wake(&other, "message").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut line = phone.listen().await;
    let (first, _) = line.soon().await;
    let (second, _) = line.soon().await;
    // Cut off before the phone took in the second one.
    assert_eq!(phone.heard(&[&first]).await, 204);
    drop(line);
    let mut line = phone.listen().await;
    assert_eq!(line.soon().await.0, second);
    assert_eq!(phone.heard(&[&second]).await, 204);
    drop(line);
    phone.listen().await.nothing().await;
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM push_waiting")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0, "what the phone took in is forgotten");
}

#[tokio::test]
async fn a_phone_names_only_what_it_was_sent() {
    let server = server().await;
    let (erin, bea) = (
        Phone::new(&server, "erin").await,
        Phone::new(&server, "bea").await,
    );
    let token = erin.wake_token().await;
    erin.wake(&token, "all").await;
    let mut line = erin.listen().await;
    let (old, _) = line.soon().await;
    // A newer one of the same place and kind, under an id of its own.
    sqlx::query("UPDATE push_waiting SET id = $1")
        .bind([9u8; 16].as_slice())
        .execute(&server.pool)
        .await
        .unwrap();
    let left = async || -> i64 {
        let count = sqlx::query_scalar("SELECT count(*) FROM push_waiting");
        count.fetch_one(&server.pool).await.unwrap()
    };
    let new = B64.encode([9; 16]);
    assert_eq!(erin.heard(&[&old]).await, 204);
    assert_eq!(bea.heard(&[&new]).await, 204);
    assert_eq!(erin.heard(&["~"]).await, 400);
    assert_eq!(erin.heard(&vec![new.as_str(); 101]).await, 400);
    assert_eq!(left().await, 1);
    // A day later nobody is told of it any more.
    sqlx::query("UPDATE push_waiting SET at = now() - interval '25 hours'")
        .execute(&server.pool)
        .await
        .unwrap();
    drop(line);
    erin.listen().await.nothing().await;
    assert_eq!(erin.heard(&[&new]).await, 204);
    assert_eq!(left().await, 0);
}

#[tokio::test]
async fn of_many_pushes_for_a_place_the_newest_of_each_kind_waits() {
    let server = server().await;
    let phone = Phone::new(&server, "erin").await;
    let token = phone.wake_token().await;
    for kind in ["all", "mention"] {
        phone.wake(&token, kind).await;
    }
    let mut line = phone.listen().await;
    line.soon().await;
    line.soon().await;
    line.nothing().await;
}

#[tokio::test]
async fn a_newer_line_ends_the_older_one() {
    let server = server().await;
    let phone = Phone::new(&server, "erin").await;
    let mut old = phone.listen().await;
    let mut new = phone.listen().await;
    old.ends().await;
    let token = phone.wake_token().await;
    phone.wake(&token, "message").await;
    new.soon().await;
}

#[tokio::test]
async fn a_line_ends_with_its_sign_in() {
    let server = server().await;
    let (gone, stays) = (
        Phone::new(&server, "erin").await,
        Phone::again(&server, "erin").await,
    );
    let (mut line, mut other) = (gone.listen().await, stays.listen().await);
    let (status, _) = gone
        .call(Method::DELETE, "/v1/push/subscription", None)
        .await;
    assert_eq!(status, 204);
    line.ends().await;
    assert_eq!(gone.ask(&gone.line, "").await.status(), 401);
    // However else the sign-in goes, the next push finds it gone.
    let token = stays.wake_token().await;
    sqlx::query("UPDATE account_sessions SET expires_at = now()")
        .execute(&server.pool)
        .await
        .unwrap();
    assert_eq!(stays.ask(&stays.line, "").await.status(), 401);
    let body = json!({ "wakes": [{ "token": token, "kind": "message" }] });
    stays.call(Method::POST, "/v1/push/wake", Some(body)).await;
    other.nothing().await;
}

#[tokio::test]
async fn only_the_phone_s_own_token_opens_a_line_and_it_opens_nothing_else() {
    let server = server().await;
    let phone = Phone::new(&server, "erin").await;
    for wrong in [
        phone.token.as_str(),
        &"0".repeat(64),
        "",
        "moose-line:",
        &phone.line[..63],
    ] {
        assert_eq!(phone.ask(wrong, "").await.status(), 401, "{wrong}");
    }
    // Nor what the database holds.
    let kept: String = sqlx::query_scalar("SELECT endpoint FROM push_subscriptions")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!(!kept.contains(&phone.line));
    let hash = kept.strip_prefix("moose-line:").unwrap();
    assert_eq!(phone.ask(hash, "").await.status(), 401);
    let answer = phone
        .http
        .post(format!("{}/v1/push/tokens", phone.base))
        .bearer_auth(&phone.line)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 401);
    for wrong in [
        "moose-line:",
        "moose-line:xyz",
        &format!("moose-line:{}", "A".repeat(64)),
        &format!("moose-line:{}/", phone.line),
    ] {
        assert_eq!(phone.subscribe(wrong).await, 400, "{wrong}");
    }
}

#[tokio::test]
async fn guesses_at_line_tokens_are_limited_by_the_network() {
    let server = server().await;
    let phone = Phone::new(&server, "erin").await;
    let mut limited = false;
    for _ in 0..200 {
        match phone.ask(&"1".repeat(64), "").await.status().as_u16() {
            401 => {}
            429 => {
                limited = true;
                break;
            }
            other => panic!("answered {other}"),
        }
    }
    assert!(limited, "200 guesses at once were all looked up");
}

#[tokio::test]
async fn a_push_taken_in_by_one_process_reaches_a_line_at_another() {
    let pool = fresh_database().await;
    let valkey = std::env::var("MOOSE_TEST_VALKEY_URL").expect("set MOOSE_TEST_VALKEY_URL");
    let start = async || {
        let valkey = valkey.clone();
        TestServer::start_configured(pool.clone(), move |c| c.valkey_url = Some(valkey)).await
    };
    let (a, b) = (start().await, start().await);
    let phone = Phone::new(&a, "erin").await;
    let mut line = phone.listen().await;
    let token = phone.wake_token().await;
    let body = json!({ "wakes": [{ "token": token, "kind": "message" }] });
    let elsewhere = format!("http://{}/v1/push/wake", b.addr);
    let answer = phone.http.post(elsewhere).json(&body).send().await.unwrap();
    assert_eq!(answer.status(), 200);
    line.soon().await;
    // And a line opened there ends the one here.
    let there = Phone {
        base: format!("http://{}", b.addr),
        http: phone.http.clone(),
        token: phone.token.clone(),
        line: phone.line.clone(),
    };
    let _new = there.listen().await;
    line.ends().await;
}

#[tokio::test]
async fn a_line_belongs_to_one_account() {
    let server = server().await;
    let phone = Phone::new(&server, "ada").await;
    let mut line = phone.listen().await;
    let token = phone.wake_token().await;
    // Someone who got hold of the line's token, with an account here.
    let mut other = Phone::new(&server, "eve").await;
    let stolen = format!("moose-line:{}", phone.line);
    assert_eq!(other.subscribe(&stolen).await, 409);
    phone.wake(&token, "message").await;
    line.soon().await;
    // Refused, theirs is as it was.
    other.listen().await;
    // The phone signs in again: the line goes along, and nothing is left of before.
    let again = Phone::again(&server, "ada").await;
    let mine = std::mem::replace(&mut other, again);
    assert_eq!(other.subscribe(&stolen).await, 204);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM push_subscriptions p JOIN account_sessions s ON s.token_hash = p.session WHERE s.name = 'ada'")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1);
    // Once it is given up, whoever comes first has it; the phone is told, and makes another.
    let ends = other.call(Method::DELETE, "/v1/push/subscription", None);
    assert_eq!(ends.await.0, 204);
    assert_eq!(mine.subscribe(&stolen).await, 204);
    assert_eq!(phone.subscribe(&stolen).await, 409);
}

#[tokio::test]
async fn many_that_waited_all_come_and_once() {
    let server = server().await;
    let phone = Phone::new(&server, "ada").await;
    let session = Sha256::digest(B64.decode(&phone.token).unwrap());
    sqlx::query(
        "INSERT INTO push_waiting (session, place, kind, id, at)
         SELECT $1, decode(md5(n::text), 'hex'), 'message', decode(md5('id' || n), 'hex'), now() FROM generate_series(1, 250) n",
    )
    .bind(session.as_slice())
    .execute(&server.pool)
    .await
    .unwrap();
    let mut line = phone.listen().await;
    let mut ids = std::collections::HashSet::new();
    for _ in 0..250 {
        assert!(ids.insert(line.soon().await.0));
    }
    line.nothing().await;
}
