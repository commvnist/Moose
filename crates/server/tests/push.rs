//! Content-free push from the home, end to end: subscriptions, wake
//! tokens and wakes from servers, against a real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL) and a stand-in push service on 127.0.0.1
//! that decrypts what it receives with the subscription's own keys.

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use hkdf::Hkdf;
use moose_core::inbox::{Kind, sign_item};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

/// A push as the stand-in push service received it.
#[derive(Debug)]
struct Received {
    path: String,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

/// A stand-in push service answering every push with `status`, and what
/// it receives.
async fn push_service(status: u16) -> (String, mpsc::UnboundedReceiver<Received>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let app = axum::Router::new().fallback(
        move |uri: axum::http::Uri, headers: axum::http::HeaderMap, body: axum::body::Bytes| {
            let tx = tx.clone();
            async move {
                let _ = tx.send(Received {
                    path: uri.path().to_owned(),
                    headers,
                    body: body.to_vec(),
                });
                axum::http::StatusCode::from_u16(status).unwrap()
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), rx)
}

/// A browser's push keys.
struct Browser {
    secret: p256::SecretKey,
    auth: [u8; 16],
}

impl Browser {
    fn new() -> Self {
        Self {
            secret: p256::SecretKey::random(&mut rand_core::OsRng),
            auth: rand_core::RngCore::next_u64(&mut rand_core::OsRng)
                .to_be_bytes()
                .repeat(2)
                .try_into()
                .unwrap(),
        }
    }

    fn public(&self) -> Vec<u8> {
        self.secret
            .public_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec()
    }

    /// Decrypts an aes128gcm push body (RFC 8291 section 3.4, as a
    /// browser does) and strips its padding.
    fn open(&self, body: &[u8]) -> Vec<u8> {
        let (salt, rest) = body.split_at(16);
        let (record_size, rest) = rest.split_at(4);
        assert_eq!(u32::from_be_bytes(record_size.try_into().unwrap()), 4096);
        assert_eq!(rest[0], 65, "the key id is the sender's 65-byte key");
        let (sender, sealed) = rest[1..].split_at(65);
        let sender = p256::PublicKey::from_sec1_bytes(sender).unwrap();
        let shared =
            p256::ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), sender.as_affine());
        let mut info = b"WebPush: info\0".to_vec();
        info.extend_from_slice(&self.public());
        info.extend_from_slice(sender.to_encoded_point(false).as_bytes());
        let mut ikm = [0u8; 32];
        Hkdf::<Sha256>::new(Some(&self.auth), shared.raw_secret_bytes())
            .expand(&info, &mut ikm)
            .unwrap();
        let prk = Hkdf::<Sha256>::new(Some(salt), &ikm);
        let (mut cek, mut nonce) = ([0u8; 16], [0u8; 12]);
        prk.expand(b"Content-Encoding: aes128gcm\0", &mut cek)
            .unwrap();
        prk.expand(b"Content-Encoding: nonce\0", &mut nonce)
            .unwrap();
        let mut plain = Aes128Gcm::new(&cek.into())
            .decrypt(Nonce::from_slice(&nonce), sealed)
            .expect("the push decrypts with the browser's keys");
        assert_eq!(plain.pop(), Some(2), "one last record");
        plain
    }

    fn subscription(&self, endpoint: &str) -> Value {
        json!({ "endpoint": endpoint, "p256dh": B64.encode(self.public()), "auth": B64.encode(self.auth) })
    }
}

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

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }
}

/// A home account `name` for `person`, with an account session token.
async fn session(server: &TestServer, person: &Person, name: &str) -> String {
    // Signing in on the gateway stores the identity the account names.
    Client::login(server, person).await;
    make_home_account(server, person, name).await;
    new_session(server, name).await
}

async fn new_session(server: &TestServer, name: &str) -> String {
    let token: [u8; 32] = rand_core::RngCore::next_u64(&mut rand_core::OsRng)
        .to_be_bytes()
        .repeat(4)
        .try_into()
        .unwrap();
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

async fn push_server() -> TestServer {
    TestServer::start_configured(fresh_database().await, |c| c.push_any_endpoint = true).await
}

/// The next push, within 10 seconds.
async fn next(rx: &mut mpsc::UnboundedReceiver<Received>) -> Received {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("a push within 10 seconds")
        .unwrap()
}

/// No push arrives within 2 seconds.
async fn none(rx: &mut mpsc::UnboundedReceiver<Received>) {
    if let Ok(Some(r)) = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
        panic!("an unexpected push: {r:?}");
    }
}

fn payload(text: &[u8]) -> Value {
    assert_eq!(text.len(), 64, "every push's plaintext is 64 bytes");
    serde_json::from_slice(String::from_utf8_lossy(text).trim_end().as_bytes()).unwrap()
}

#[tokio::test]
async fn an_inbox_item_pushes_a_signed_content_free_wake() {
    let server = push_server().await;
    let http = Http::new(&server);
    let (bea, erin) = (Person::new(), Person::new());
    let token = session(&server, &erin, "erin").await;
    let (endpoint, mut pushes) = push_service(201).await;
    let browser = Browser::new();
    let (status, _) = http
        .call(
            reqwest::Method::PUT,
            "/v1/push/subscription",
            Some(&token),
            Some(browser.subscription(&format!("{endpoint}/sub/erin"))),
        )
        .await;
    assert_eq!(status, 204);

    let item = sign_item(
        &bea.identity,
        bea.document(1, vec![]),
        [1; 16],
        erin.id(),
        now(),
        Kind::FriendRequest { dms_at_home: false },
    );
    let (status, body) = http
        .call(
            reqwest::Method::POST,
            "/v1/inbox/erin",
            None,
            Some(json!({ "item": B64.encode(moose_proto::Message::encode_to_vec(&item)) })),
        )
        .await;
    assert_eq!(status, 204, "{body}");

    let push = next(&mut pushes).await;
    assert_eq!(push.path, "/sub/erin");
    assert_eq!(push.headers["content-encoding"], "aes128gcm");
    assert_eq!(push.headers["urgency"], "high");
    assert_eq!(push.headers["ttl"], "86400");
    assert_eq!(
        payload(&browser.open(&push.body)),
        json!({ "t": "", "k": "message" })
    );

    // The VAPID signature verifies with the key the home publishes.
    let (_, key) = http
        .call(reqwest::Method::GET, "/v1/push/key", None, None)
        .await;
    let key = B64.decode(key["key"].as_str().unwrap()).unwrap();
    let auth = push.headers["authorization"].to_str().unwrap();
    let (jwt, k) = auth
        .strip_prefix("vapid t=")
        .unwrap()
        .split_once(", k=")
        .unwrap();
    assert_eq!(B64.decode(k).unwrap(), key);
    let (signed, signature) = jwt.rsplit_once('.').unwrap();
    let verifying = p256::ecdsa::VerifyingKey::from_sec1_bytes(&key).unwrap();
    let signature = p256::ecdsa::Signature::from_slice(&B64.decode(signature).unwrap()).unwrap();
    p256::ecdsa::signature::Verifier::verify(&verifying, signed.as_bytes(), &signature)
        .expect("the VAPID signature verifies");
    let claims: Value =
        serde_json::from_slice(&B64.decode(signed.split_once('.').unwrap().1).unwrap()).unwrap();
    assert_eq!(claims["aud"], endpoint);
    assert_eq!(claims["sub"], format!("https://{DOMAIN}"));
}

#[tokio::test]
async fn an_answer_from_who_is_a_friend_already_is_kept_and_wakes_nobody() {
    let server = push_server().await;
    let http = Http::new(&server);
    let (bea, cal, erin) = (Person::new(), Person::new(), Person::new());
    let token = session(&server, &erin, "erin").await;
    let (endpoint, mut pushes) = push_service(201).await;
    let browser = Browser::new();
    let subscription = browser.subscription(&format!("{endpoint}/sub/erin"));
    let put = async |path: &str, body: Value| {
        let put = reqwest::Method::PUT;
        let (status, _) = http.call(put, path, Some(&token), Some(body)).await;
        assert_eq!(status, 204);
    };
    put("/v1/push/subscription", subscription).await;
    let contact = |who: &Person| format!("/v1/inbox/contacts/{}", B64.encode(who.id().as_bytes()));
    let answer = async |who: &Person, id: u8| {
        let kind = Kind::FriendAccept { dms_at_home: false };
        let item = sign_item(
            &who.identity,
            who.document(1, vec![]),
            [id; 16],
            erin.id(),
            now(),
            kind,
        );
        let body = json!({ "item": B64.encode(moose_proto::Message::encode_to_vec(&item)) });
        let post = reqwest::Method::POST;
        let (status, _) = http.call(post, "/v1/inbox/erin", None, Some(body)).await;
        assert_eq!(status, 204);
    };
    // First, as pushes soon after another are left out anyway.
    put(&contact(&bea), json!({ "friend": true })).await;
    answer(&bea, 1).await;
    none(&mut pushes).await;
    // Asked, and so waited for.
    put(&contact(&cal), json!({ "friend": false })).await;
    answer(&cal, 2).await;
    assert_eq!(next(&mut pushes).await.path, "/sub/erin");
    let (_, inbox) = http
        .call(reqwest::Method::GET, "/v1/inbox", Some(&token), None)
        .await;
    assert_eq!(inbox["items"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn wakes_by_token_push_once_per_30_seconds_and_report_unknown_tokens() {
    let server = push_server().await;
    let http = Http::new(&server);
    let erin = Person::new();
    let token = session(&server, &erin, "erin").await;
    let (endpoint, mut pushes) = push_service(201).await;
    let browser = Browser::new();
    http.call(
        reqwest::Method::PUT,
        "/v1/push/subscription",
        Some(&token),
        Some(browser.subscription(&endpoint)),
    )
    .await;
    let (status, made) = http
        .call(reqwest::Method::POST, "/v1/push/tokens", Some(&token), None)
        .await;
    assert_eq!(status, 200);
    let wake_token = made["token"].as_str().unwrap().to_owned();
    let unknown = B64.encode([7u8; 40]);
    // The token's id with another secret: a guess at a known id.
    let mut forged = B64.decode(&wake_token).unwrap();
    forged[39] ^= 1;
    let forged = B64.encode(forged);

    let (status, answer) = http
        .call(
            reqwest::Method::POST,
            "/v1/push/wake",
            None,
            Some(json!({ "wakes": [
                { "token": unknown, "kind": "mention" },
                { "token": forged, "kind": "mention" },
                { "token": wake_token, "kind": "all" },
            ]})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(answer, json!({ "gone": [0, 1] }));
    let push = next(&mut pushes).await;
    assert_eq!(push.headers["urgency"], "normal");
    assert_eq!(
        payload(&browser.open(&push.body)),
        json!({ "t": made["id"], "k": "all" })
    );

    // Another "all" within 30 seconds is taken and dropped; a mention
    // still goes, and then nothing more within the 30 seconds.
    let wake = |kind: &str| json!({ "wakes": [{ "token": wake_token, "kind": kind }] });
    http.call(
        reqwest::Method::POST,
        "/v1/push/wake",
        None,
        Some(wake("all")),
    )
    .await;
    none(&mut pushes).await;
    http.call(
        reqwest::Method::POST,
        "/v1/push/wake",
        None,
        Some(wake("mention")),
    )
    .await;
    assert_eq!(
        payload(&browser.open(&next(&mut pushes).await.body))["k"],
        "mention"
    );
    http.call(
        reqwest::Method::POST,
        "/v1/push/wake",
        None,
        Some(wake("message")),
    )
    .await;
    none(&mut pushes).await;

    // A token whose session ended is gone.
    sqlx::query("DELETE FROM account_sessions")
        .execute(&server.pool)
        .await
        .unwrap();
    let (_, answer) = http
        .call(
            reqwest::Method::POST,
            "/v1/push/wake",
            None,
            Some(wake("message")),
        )
        .await;
    assert_eq!(answer, json!({ "gone": [0] }));
}

/// One place's wakes keep none of another's from going, and all of them
/// together push a device 20 times a minute at most.
#[tokio::test]
async fn each_place_pushes_on_its_own_and_all_together_20_times_a_minute() {
    let server = push_server().await;
    let http = Http::new(&server);
    let token = session(&server, &Person::new(), "erin").await;
    let (endpoint, mut pushes) = push_service(201).await;
    let browser = Browser::new();
    http.call(
        reqwest::Method::PUT,
        "/v1/push/subscription",
        Some(&token),
        Some(browser.subscription(&endpoint)),
    )
    .await;
    let mut places = Vec::new();
    for _ in 0..21 {
        let (status, made) = http
            .call(reqwest::Method::POST, "/v1/push/tokens", Some(&token), None)
            .await;
        assert_eq!(status, 200);
        places.push(made);
    }
    // Each twice: one dropped as too soon takes none of the 20.
    let wakes: Vec<Value> = places
        .iter()
        .flat_map(|p| [p, p])
        .map(|p| json!({ "token": p["token"], "kind": "message" }))
        .collect();
    let body = json!({ "wakes": wakes });
    http.call(reqwest::Method::POST, "/v1/push/wake", None, Some(body))
        .await;
    // They arrive in any order.
    let ids = |of: &[Value], key: &str| -> BTreeSet<String> {
        of.iter().map(|v| v[key].as_str().unwrap().into()).collect()
    };
    let mut pushed = Vec::new();
    for _ in 0..20 {
        pushed.push(payload(&browser.open(&next(&mut pushes).await.body)));
    }
    assert_eq!(ids(&pushed, "t"), ids(&places[..20], "id"));
    none(&mut pushes).await;
}

/// A message just before must not hold it back, and the session that made
/// the change isn't told.
#[tokio::test]
async fn a_change_to_the_account_wakes_its_other_sessions_at_once() {
    let server = push_server().await;
    let http = Http::new(&server);
    let erin = Person::new();
    let hers = session(&server, &erin, "erin").await;
    let acting = new_session(&server, "erin").await;
    let (endpoint, mut pushes) = push_service(201).await;
    let (phone, laptop) = (Browser::new(), Browser::new());
    for (token, browser, path) in [(&hers, &phone, "phone"), (&acting, &laptop, "laptop")] {
        let subscription = browser.subscription(&format!("{endpoint}/{path}"));
        http.call(
            reqwest::Method::PUT,
            "/v1/push/subscription",
            Some(token),
            Some(subscription),
        )
        .await;
    }
    let push = &server.app.push;
    use moose_server::push::Kind;
    push.wake_account(&server.pool, "erin", Kind::Message).await;
    next(&mut pushes).await;
    next(&mut pushes).await;
    let acting = Sha256::digest(B64.decode(acting).unwrap());
    push.wake_account_but(&server.pool, "erin", Kind::Account, &acting)
        .await;
    let told = next(&mut pushes).await;
    assert_eq!(told.path, "/phone");
    assert_eq!(
        payload(&phone.open(&told.body)),
        json!({ "t": "", "k": "account" })
    );
    none(&mut pushes).await;
}

#[tokio::test]
async fn a_subscription_its_push_service_calls_gone_is_deleted() {
    let server = push_server().await;
    let http = Http::new(&server);
    let erin = Person::new();
    let token = session(&server, &erin, "erin").await;
    let (endpoint, mut pushes) = push_service(410).await;
    http.call(
        reqwest::Method::PUT,
        "/v1/push/subscription",
        Some(&token),
        Some(Browser::new().subscription(&endpoint)),
    )
    .await;
    server
        .app
        .push
        .wake_account(&server.pool, "erin", moose_server::push::Kind::Message)
        .await;
    next(&mut pushes).await;
    // The push service answered before the row goes; wait for it.
    for _ in 0..100 {
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM push_subscriptions")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        if left == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the gone subscription was kept");
}

/// What a name server says of the names these tests give, so that they need
/// none.
fn looked_up(name: &str) -> std::io::Result<Vec<std::net::IpAddr>> {
    let failed = |why| {
        let why = format!("failed to lookup address information: {why}");
        Err(std::io::Error::other(why))
    };
    match name {
        "push.example" => Ok(vec!["9.9.9.9".parse().unwrap()]),
        "inside.example" => Ok(vec!["10.0.0.1".parse().unwrap()]),
        "nobody.example" => failed("Name or service not known"),
        "unanswered.example" => failed("Temporary failure in name resolution"),
        _ => panic!("{name} was looked up"),
    }
}

#[tokio::test]
async fn subscriptions_must_be_https_and_well_formed() {
    let configure = |c: &mut moose_server::config::Config| c.push_look_up = Some(looked_up);
    let server = TestServer::start_configured(fresh_database().await, configure).await;
    let http = Http::new(&server);
    let erin = Person::new();
    let token = session(&server, &erin, "erin").await;
    let browser = Browser::new();
    let put = |body: Value| {
        http.call(
            reqwest::Method::PUT,
            "/v1/push/subscription",
            Some(&token),
            Some(body),
        )
    };
    assert_eq!(
        put(browser.subscription("http://push.example/sub")).await.0,
        400
    );
    assert_eq!(
        put(browser.subscription("https://user@push.example/sub"))
            .await
            .0,
        400
    );
    // Addresses given as IPs would bypass the public-address check.
    for endpoint in [
        "https://127.0.0.1:8443/sub",
        "https://[::1]/sub",
        "https://10.0.0.1/sub",
    ] {
        assert_eq!(
            put(browser.subscription(endpoint)).await.0,
            400,
            "{endpoint}"
        );
    }
    let mut wrong_key = browser.subscription("https://push.example/sub");
    wrong_key["p256dh"] = json!(B64.encode([4u8; 65]));
    assert_eq!(put(wrong_key).await.0, 400);
    assert_eq!(
        put(browser.subscription("https://push.example/sub"))
            .await
            .0,
        204
    );
    // A name that leads nowhere public is refused, and why is said.
    let (status, inside) = put(browser.subscription("https://inside.example/sub")).await;
    assert_eq!(status, 403, "{inside}");
    assert!(inside.to_string().contains("public address"), "{inside}");
    // One that nobody has gets the same answer.
    let (status, nobody) = put(browser.subscription("https://nobody.example/sub")).await;
    assert_eq!(status, 403, "{nobody}");
    for part in ["code", "message"] {
        assert_eq!(nobody[part], inside[part]);
    }
    // One that can't be looked up now may be there later.
    assert_eq!(
        put(browser.subscription("https://unanswered.example/sub"))
            .await
            .0,
        204
    );
    let (status, _) = http
        .call(
            reqwest::Method::PUT,
            "/v1/push/subscription",
            None,
            Some(browser.subscription("https://push.example/sub")),
        )
        .await;
    assert_eq!(status, 401);
    // A second session's tokens are its own; signing out drops them.
    let other = new_session(&server, "erin").await;
    let (_, made) = http
        .call(reqwest::Method::POST, "/v1/push/tokens", Some(&other), None)
        .await;
    http.call(
        reqwest::Method::POST,
        "/v1/account/sign-out",
        Some(&other),
        None,
    )
    .await;
    let (_, answer) = http
        .call(
            reqwest::Method::POST,
            "/v1/push/wake",
            None,
            Some(json!({ "wakes": [{ "token": made["token"], "kind": "message" }] })),
        )
        .await;
    assert_eq!(answer, json!({ "gone": [0] }));
}

#[tokio::test]
async fn a_push_that_fails_is_logged_without_the_device_s_push_address() {
    let (log, _logged) = Log::kept();
    let server = push_server().await;
    let http = Http::new(&server);
    let token = session(&server, &Person::new(), "erin").await;
    // Nothing listens there.
    let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let nowhere = taken.local_addr().unwrap();
    drop(taken);
    let subscription = Browser::new().subscription(&format!("http://{nowhere}/sub/of-erin"));
    http.call(
        reqwest::Method::PUT,
        "/v1/push/subscription",
        Some(&token),
        Some(subscription),
    )
    .await;
    let push = &server.app.push;
    push.wake_account(&server.pool, "erin", moose_server::push::Kind::Message)
        .await;
    let line = log.line("push service unreachable").await;
    // Nor its host, which may be a push service of one person's own.
    for told in ["of-erin", "127.0.0.1", "session"] {
        assert!(!line.contains(told), "{line}");
    }
    assert!(line.contains("service=\"another\""), "{line}");
}

/// Keeps `subscription` for a new account's device on `server`, and pushes
/// to it.
async fn push_to(server: &TestServer, subscription: Value) {
    let http = Http::new(server);
    let token = session(server, &Person::new(), "erin").await;
    let (status, answer) = http
        .call(
            reqwest::Method::PUT,
            "/v1/push/subscription",
            Some(&token),
            Some(subscription),
        )
        .await;
    assert_eq!(status, 204, "{answer:?}");
    let push = &server.app.push;
    push.wake_account(&server.pool, "erin", moose_server::push::Kind::Message)
        .await;
}

/// A device names its push service, so the name could lead into the
/// server's own network, also only after it was given.
#[tokio::test]
async fn a_push_service_s_name_is_reached_at_public_addresses_only() {
    let (log, _logged) = Log::kept();
    let configure = |c: &mut moose_server::config::Config| c.push_look_up = Some(looked_up);
    let server = TestServer::start_configured(fresh_database().await, configure).await;
    let inside = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = inside.local_addr().unwrap().port();
    let endpoint = format!("https://localhost:{port}/sub");
    let http = Http::new(&server);
    let token = session(&server, &Person::new(), "erin").await;
    let (status, answer) = http
        .call(
            reqwest::Method::PUT,
            "/v1/push/subscription",
            Some(&token),
            Some(Browser::new().subscription("https://push.example/sub")),
        )
        .await;
    assert_eq!(status, 204, "{answer}");
    sqlx::query("UPDATE push_subscriptions SET endpoint = $1")
        .bind(&endpoint)
        .execute(&server.pool)
        .await
        .unwrap();
    let push = &server.app.push;
    push.wake_account(&server.pool, "erin", moose_server::push::Kind::Message)
        .await;
    log.line("push service unreachable").await;
    let reached = tokio::time::timeout(Duration::from_millis(200), inside.accept()).await;
    assert!(reached.is_err(), "the server connected to itself");
}

/// An answer that sends the push on would choose where the server connects.
#[tokio::test]
async fn a_push_is_not_sent_on_to_where_its_answer_points() {
    let server = push_server().await;
    let (inside, mut reached) = push_service(201).await;
    let (asked, mut pushed) = mpsc::unbounded_channel();
    let pointing = axum::Router::new().fallback(move || {
        let _ = asked.send(());
        let to = [("location", format!("{inside}/inside"))];
        async move { (axum::http::StatusCode::TEMPORARY_REDIRECT, to) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/sub", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, pointing).await.unwrap() });
    push_to(&server, Browser::new().subscription(&endpoint)).await;
    tokio::time::timeout(Duration::from_secs(10), pushed.recv())
        .await
        .expect("a push within 10 seconds")
        .unwrap();
    none(&mut reached).await;
}

#[tokio::test]
async fn wakes_are_limited_by_the_request_and_by_the_network() {
    let server = push_server().await;
    let http = Http::new(&server);
    let wake = async |wakes: usize| {
        let one = json!({ "token": B64.encode([7u8; 40]), "kind": "message" });
        let body = json!({ "wakes": vec![one; wakes] });
        http.call(reqwest::Method::POST, "/v1/push/wake", None, Some(body))
            .await
            .0
    };
    assert_eq!(wake(100).await, 200);
    assert_eq!(wake(101).await, 400);
    // The network's requests spent as of a minute from now, so that none
    // comes back meanwhile.
    let later = std::time::Instant::now() + Duration::from_secs(60);
    let limits = &server.app.push.wake_limits;
    while limits.take([127, 0, 0, 1].into(), later).is_ok() {}
    assert_eq!(wake(1).await, 429);
}

/// While someone doesn't want to be disturbed, no device of theirs is
/// woken, whichever server asks, and none of those is told. What is about
/// the account's safety goes. It ends by itself, with no device open.
#[tokio::test]
async fn a_quiet_account_is_pushed_only_what_is_about_its_safety() {
    use moose_server::push::Kind;
    let server = push_server().await;
    let http = Http::new(&server);
    let token = session(&server, &Person::new(), "erin").await;
    let (endpoint, mut pushes) = push_service(201).await;
    let browser = Browser::new();
    let subscription = browser.subscription(&endpoint);
    let put = reqwest::Method::PUT;
    http.call(
        put.clone(),
        "/v1/push/subscription",
        Some(&token),
        Some(subscription),
    )
    .await;
    let mut places = Vec::new();
    for _ in 0..4 {
        let made = http.call(reqwest::Method::POST, "/v1/push/tokens", Some(&token), None);
        places.push(made.await.1);
    }
    let wake = async |place: &Value| {
        let body = json!({ "wakes": [{ "token": place["token"], "kind": "mention" }] });
        let path = "/v1/push/wake";
        let answer = http
            .call(reqwest::Method::POST, path, None, Some(body))
            .await;
        assert_eq!(answer, (200, json!({ "gone": [] })));
    };
    let quiet = async |until: Value| {
        let body = Some(json!({ "until": until }));
        let set = http.call(put.clone(), "/v1/account/quiet", Some(&token), body);
        assert_eq!(set.await.0, 204);
    };
    let me = async || {
        let path = "/v1/account/me";
        let me = http.call(reqwest::Method::GET, path, Some(&token), None);
        me.await.1["quiet"].clone()
    };
    let safety = async |pushes: &mut mpsc::UnboundedReceiver<Received>| {
        for (kind, name) in [(Kind::SignIn, "sign-in"), (Kind::Account, "account")] {
            let account = server.app.push.wake_account(&server.pool, "erin", kind);
            account.await;
            let told = payload(&browser.open(&next(pushes).await.body));
            assert_eq!(told, json!({ "t": "", "k": name }));
        }
    };
    assert_eq!(me().await, Value::Null);

    quiet(Value::Null).await;
    assert_eq!(me().await, json!({ "until": null }));
    for kind in [Kind::Message, Kind::Mention] {
        server
            .app
            .push
            .wake_account(&server.pool, "erin", kind)
            .await;
    }
    wake(&places[0]).await;
    none(&mut pushes).await;
    safety(&mut pushes).await;

    let soon = now() + 3;
    quiet(json!(soon)).await;
    assert_eq!(me().await, json!({ "until": soon }));
    wake(&places[1]).await;
    none(&mut pushes).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(me().await, Value::Null);
    // Held back, they count as sent nowhere: the same place goes at once.
    wake(&places[1]).await;
    next(&mut pushes).await;

    quiet(Value::Null).await;
    let over = http.call(
        reqwest::Method::DELETE,
        "/v1/account/quiet",
        Some(&token),
        None,
    );
    assert_eq!(over.await.0, 204);
    wake(&places[2]).await;
    next(&mut pushes).await;

    // One asked for just before, and not sent yet.
    let mut held = server.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE push_subscriptions IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    wake(&places[3]).await;
    quiet(Value::Null).await;
    held.commit().await.unwrap();
    none(&mut pushes).await;
    let (status, _) = http
        .call(
            put,
            "/v1/account/quiet",
            None,
            Some(json!({ "until": null })),
        )
        .await;
    assert_eq!(status, 401);
}
