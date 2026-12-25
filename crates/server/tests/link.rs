//! The link relay and sessions for linked devices, end to end against a
//! real PostgreSQL (MOOSE_TEST_DATABASE_URL, as for the gateway tests).

mod common;

use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

struct Http {
    base: String,
    client: reqwest::Client,
}

impl Http {
    fn new(server: &TestServer) -> Self {
        Self {
            base: format!("http://{}", server.addr),
            client: reqwest::Client::new(),
        }
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> (u16, Value) {
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn make(&self) -> String {
        let (status, body) = self
            .send(self.client.post(format!("{}/v1/link", self.base)))
            .await;
        assert_eq!(status, 200, "{body:?}");
        body["id"].as_str().unwrap().to_owned()
    }

    async fn put(&self, id: &str, slot: u8, message: &[u8]) -> (u16, Value) {
        self.send(
            self.client
                .put(format!("{}/v1/link/{id}/{slot}", self.base))
                .json(&json!({ "data": B64.encode(message) })),
        )
        .await
    }

    async fn get(&self, id: &str, slot: u8) -> (u16, Option<Vec<u8>>) {
        self.get_as(
            self.client
                .get(format!("{}/v1/link/{id}/{slot}", self.base)),
        )
        .await
    }

    /// As [`Http::get`], as a trusted proxy forwards it for `from`.
    async fn get_from(&self, id: &str, slot: u8, from: &str) -> (u16, Option<Vec<u8>>) {
        self.get_as(
            self.client
                .get(format!("{}/v1/link/{id}/{slot}", self.base))
                .header("x-forwarded-for", from),
        )
        .await
    }

    async fn get_as(&self, request: reqwest::RequestBuilder) -> (u16, Option<Vec<u8>>) {
        let (status, body) = self.send(request).await;
        let message = body["data"].as_str().map(|m| B64.decode(m).unwrap());
        (status, message)
    }
}

/// A home account `name` with a session that showed its device's key: its
/// bearer token, and that key.
async fn session(server: &TestServer, name: &str) -> (String, SigningKey) {
    let person = Person::new();
    Client::login(server, &person).await;
    make_home_account(server, &person, name).await;
    let token = session_naming(server, name, Some(person.device.public())).await;
    sqlx::query("UPDATE account_sessions SET proved_device = device_key")
        .execute(&server.pool)
        .await
        .unwrap();
    (token, person.device)
}

/// Another session of account `name`, naming `device`; its bearer token.
async fn session_naming(server: &TestServer, name: &str, device: Option<PublicKey>) -> String {
    let token: [u8; 32] = rand_core::RngCore::next_u64(&mut rand_core::OsRng)
        .to_be_bytes()
        .repeat(4)
        .try_into()
        .unwrap();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at, device_key)
         VALUES ($1, $2, now() + interval '1 day', $3)",
    )
    .bind(Sha256::digest(token).as_slice())
    .bind(name)
    .bind(device.map(|d| d.to_vec()))
    .execute(&server.pool)
    .await
    .unwrap();
    B64.encode(token)
}

#[tokio::test]
async fn a_relay_carries_its_three_messages_in_order_each_given_once() {
    let server = TestServer::start_on(fresh_database().await).await;
    let http = Http::new(&server);
    let id = http.make().await;
    assert_eq!(B64.decode(&id).unwrap().len(), 16);

    // The new device waits for the first message; it comes when stored.
    let waiting = {
        let http = Http::new(&server);
        let id = id.clone();
        tokio::spawn(async move { http.get(&id, 1).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(http.put(&id, 1, b"signed-in device's key").await.0, 204);
    assert_eq!(
        waiting.await.unwrap(),
        (200, Some(b"signed-in device's key".to_vec()))
    );
    // Given once.
    assert_eq!(http.get(&id, 1).await.0, 404);
    // Each slot is stored once, and only after the one before it.
    assert_eq!(http.put(&id, 1, b"again").await.0, 409);
    assert_eq!(http.put(&id, 3, b"early").await.0, 409);
    assert_eq!(http.put(&id, 2, b"new device's key, sealed").await.0, 204);
    assert_eq!(http.put(&id, 2, b"swapped").await.0, 409);
    assert_eq!(http.put(&id, 3, b"the account, sealed").await.0, 204);
    assert_eq!(
        http.get(&id, 3).await,
        (200, Some(b"the account, sealed".to_vec()))
    );
    assert_eq!(
        http.get(&id, 2).await,
        (200, Some(b"new device's key, sealed".to_vec()))
    );
    assert_eq!(http.get(&id, 2).await.0, 404);
}

#[tokio::test]
async fn a_relay_refuses_large_messages_unknown_ids_and_other_slots() {
    let server = TestServer::start_on(fresh_database().await).await;
    let http = Http::new(&server);
    let id = http.make().await;
    let (status, body) = http.put(&id, 1, &[7; 4097]).await;
    assert_eq!((status, body["code"].as_str()), (413, Some("TOO_LARGE")));
    assert_eq!(http.put(&id, 1, &[7; 4096]).await.0, 204);
    assert_eq!(http.get(&id, 1).await, (200, Some(vec![7; 4096])));
    let unknown = B64.encode([9u8; 16]);
    assert_eq!(http.put(&unknown, 1, b"x").await.0, 404);
    assert_eq!(http.get(&unknown, 1).await.0, 404);
    assert_eq!(http.put(&B64.encode([9u8; 15]), 1, b"x").await.0, 404);
    assert_eq!(http.put(&id, 4, b"x").await.0, 404);
    assert_eq!(http.get(&id, 0).await.0, 404);
    // A slot that isn't a small number gets the same answer, in the API's
    // error form.
    for slot in ["300", "x", "01"] {
        let (status, body) = http
            .send(
                http.client
                    .get(format!("{}/v1/link/{id}/{slot}", http.base)),
            )
            .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (404, Some("NOT_FOUND")),
            "{slot}"
        );
    }
}

#[tokio::test]
async fn a_relay_answers_404_once_five_minutes_old_and_is_deleted() {
    let server = TestServer::start_on(fresh_database().await).await;
    let http = Http::new(&server);
    let id = http.make().await;
    assert_eq!(http.put(&id, 1, b"key").await.0, 204);
    let age = |seconds: i64| {
        sqlx::query(
            "UPDATE link_relays SET created_at = now() - make_interval(secs => $2) WHERE id = $1",
        )
        .bind(B64.decode(&id).unwrap())
        .bind(seconds as f64)
        .execute(&server.pool)
    };
    age(290).await.unwrap();
    assert_eq!(http.put(&id, 2, b"in time").await.0, 204);
    age(301).await.unwrap();
    assert_eq!(http.get(&id, 1).await.0, 404);
    assert_eq!(http.put(&id, 3, b"late").await.0, 404);
    moose_server::link::expire(&server.pool).await.unwrap();
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM link_relays) + (SELECT count(*) FROM link_messages)",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_waiting_read_finds_a_message_another_process_stored_and_ends_after_30_seconds() {
    let server = TestServer::start_on(fresh_database().await).await;
    let http = Http::new(&server);
    let id = http.make().await;
    let waiting = {
        let http = Http::new(&server);
        let id = id.clone();
        tokio::spawn(async move { http.get(&id, 1).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    // Stored without this process hearing of it.
    sqlx::query("INSERT INTO link_messages (id, slot, message) VALUES ($1, 1, 'elsewhere')")
        .bind(B64.decode(&id).unwrap())
        .execute(&server.pool)
        .await
        .unwrap();
    assert_eq!(waiting.await.unwrap(), (200, Some(b"elsewhere".to_vec())));

    let asked = Instant::now();
    assert_eq!(http.get(&id, 2).await, (204, None));
    let waited = asked.elapsed();
    assert!(
        waited >= Duration::from_secs(29) && waited < Duration::from_secs(33),
        "{waited:?}"
    );
}

#[tokio::test]
async fn waiting_reads_are_one_per_message_and_few_per_network() {
    let server = TestServer::start_on(fresh_database().await).await;
    let http = Http::new(&server);
    let first = http.make().await;
    let second = http.make().await;
    let wait = |id: &String, slot: u8| {
        let http = Http::new(&server);
        let id = id.clone();
        tokio::spawn(async move { http.get(&id, slot).await })
    };
    let key = wait(&first, 1);
    tokio::time::sleep(Duration::from_millis(200)).await;
    // A second read of a message already waited on.
    assert_eq!(http.get(&first, 1).await.0, 429);
    let others = [wait(&first, 2), wait(&first, 3), wait(&second, 1)];
    tokio::time::sleep(Duration::from_millis(200)).await;
    // A fifth read from this network.
    assert_eq!(http.get(&second, 2).await.0, 429);
    // The read waited on still gets its message.
    assert_eq!(http.put(&first, 1, b"key").await.0, 204);
    assert_eq!(key.await.unwrap(), (200, Some(b"key".to_vec())));
    for other in others {
        other.abort();
    }
}

#[tokio::test]
async fn waiting_reads_are_few_per_site_across_its_networks() {
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.behind_proxy = true).await;
    let http = Http::new(&server);
    let mut slots = Vec::new();
    for _ in 0..4 {
        let id = http.make().await;
        slots.extend((1..=3).map(|slot| (id.clone(), slot)));
    }
    let mut slots = slots.into_iter();
    let wait = |(id, slot): (String, u8), from: String| {
        let http = Http::new(&server);
        tokio::spawn(async move { http.get_from(&id, slot, &from).await })
    };
    // Two /64s of one /56 (2001:db8:0:100::/56), each with a network's
    // share of waits: the site's share.
    let mut waits = Vec::new();
    for network in 0..2 {
        for _ in 0..4 {
            let from = format!("2001:db8:0:1{network:02x}::1");
            waits.push(wait(slots.next().unwrap(), from));
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    // A third /64 of the site is refused, at once.
    let (id, slot) = slots.next().unwrap();
    let third = tokio::time::timeout(
        Duration::from_secs(5),
        http.get_from(&id, slot, "2001:db8:0:1ff::1"),
    )
    .await;
    assert!(
        matches!(third, Ok((429, _))),
        "a wait past its site's share: {third:?}"
    );
    // Another site still waits, and gets its message.
    let (id, slot) = slots.next().unwrap();
    let other = wait((id.clone(), slot), "2001:db8:0:200::1".into());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(http.put(&id, slot, b"key").await.0, 204);
    assert_eq!(other.await.unwrap(), (200, Some(b"key".to_vec())));
    for wait in waits {
        wait.abort();
    }
}

#[tokio::test]
async fn relays_are_limited_per_network() {
    let server = TestServer::start_on(fresh_database().await).await;
    let http = Http::new(&server);
    for _ in 0..10 {
        http.make().await;
    }
    let (status, body) = http
        .send(http.client.post(format!("{}/v1/link", http.base)))
        .await;
    assert_eq!((status, body["code"].as_str()), (429, Some("RATE_LIMITED")));
}

#[tokio::test]
async fn a_signed_in_device_gets_a_session_naming_the_device_it_links() {
    let server = TestServer::start_on(fresh_database().await).await;
    let http = Http::new(&server);
    let (token, device) = session(&server, "bea").await;
    let linked = Person::new().device.public();
    let ask = async |bearer: &str, new: &PublicKey| {
        let body = link_ordered(&server, &device, new).await;
        let asked = http
            .client
            .post(format!("{}/v1/account/sessions", http.base));
        http.send(asked.bearer_auth(bearer).json(&body)).await
    };
    let (status, body) = ask(&token, &linked).await;
    assert_eq!(status, 200, "{body:?}");
    assert_eq!(body["name"], "bea");
    let new_token = B64.decode(body["token"].as_str().unwrap()).unwrap();
    let named: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT device_key FROM account_sessions WHERE token_hash = $1")
            .bind(Sha256::digest(&new_token).as_slice())
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(named.as_deref(), Some(linked.as_bytes().as_slice()));
    let (status, me) = http
        .send(
            http.client
                .get(format!("{}/v1/account/me", http.base))
                .bearer_auth(B64.encode(&new_token)),
        )
        .await;
    assert_eq!((status, me["name"].as_str()), (200, Some("bea")));

    // Only a signed-in device asks, and for a real key.
    assert_eq!(ask(&B64.encode([1u8; 32]), &linked).await.0, 401);
    let short = http
        .client
        .post(format!("{}/v1/account/sessions", http.base))
        .bearer_auth(&token)
        .json(&json!({ "device_key": B64.encode([1u8; 31]) }));
    assert_eq!(http.send(short).await.0, 400);

    // Only a session of a device the account lists asks: not one naming
    // no device, nor one naming a device the account doesn't list.
    let other = Person::new().device.public();
    for asking in [
        session_naming(&server, "bea", None).await,
        session_naming(&server, "bea", Some(other)).await,
    ] {
        let (status, body) = ask(&asking, &other).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (403, Some("NOT_PERMITTED"))
        );
    }
}
