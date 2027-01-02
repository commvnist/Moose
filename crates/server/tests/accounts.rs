//! Home accounts end to end: passwords (OPAQUE), admission,
//! sessions, the vault and identity documents, against a real PostgreSQL.
//!
//! Set MOOSE_TEST_DATABASE_URL as for the gateway tests.

mod common;
#[path = "accounts/renew.rs"]
mod renew;
#[path = "accounts/signin.rs"]
mod signin;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use moose_core::account::{RecoveryOrder, Suite};
use moose_core::pieces::{MOST, NAME, SEALED};
use opaque_ke::{
    ClientLogin, ClientLoginFinishParameters, ClientRegistration,
    ClientRegistrationFinishParameters, CredentialResponse, RegistrationResponse,
};
use renew::{By, password_change, taking_off};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU32, Ordering};
use url::Url;

const ORIGIN: &str = "http://localhost";

async fn server() -> TestServer {
    TestServer::start_configured(fresh_database().await, |c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
    })
    .await
}

/// A founded server, its owner's gateway connection, and an invite with
/// `max_uses` (0: unlimited) under `code`.
async fn founded_with_invite(code: &[u8], max_uses: u32) -> (TestServer, Person, Client) {
    let server = server().await;
    let owner = Person::new();
    let (mut client, _) = Client::login(&server, &owner).await;
    let token = server.claim_token.clone().unwrap();
    client
        .submit_with_token(found(&owner), &token)
        .await
        .unwrap();
    let change = Change::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        expires_at: 0,
        max_uses,
        ..Default::default()
    });
    let entry = client.entry(owner.signer(), change).await;
    client.submit(entry).await.unwrap();
    (server, owner, client)
}

struct Http {
    base: String,
    client: reqwest::Client,
    /// The client address a trusted proxy names for each request, if any.
    forwarded_for: Option<String>,
    /// Each request comes from another network, at a server behind a proxy:
    /// for a test that makes more than one network may.
    spread: bool,
}

#[derive(Debug)]
struct HttpReply {
    status: u16,
    body: Value,
}

impl HttpReply {
    fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or("")
    }
}

impl Http {
    fn new(server: &TestServer) -> Self {
        Self {
            base: format!("http://{}", server.addr),
            client: reqwest::Client::new(),
            forwarded_for: None,
            spread: false,
        }
    }

    async fn send(&self, mut request: reqwest::RequestBuilder) -> HttpReply {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let [_, _, a, b] = NEXT.fetch_add(1, Ordering::Relaxed).to_be_bytes();
        let spread = self.spread.then(|| format!("10.{a}.{b}.1"));
        if let Some(address) = spread.as_ref().or(self.forwarded_for.as_ref()) {
            request = request.header("x-forwarded-for", address);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        HttpReply { status, body }
    }

    async fn post(&self, path: &str, body: Value) -> HttpReply {
        self.send(self.client.post(format!("{}{path}", self.base)).json(&body))
            .await
    }

    async fn get_as(&self, path: &str, token: &str) -> HttpReply {
        self.send(
            self.client
                .get(format!("{}{path}", self.base))
                .bearer_auth(token),
        )
        .await
    }

    async fn delete_as(&self, path: &str, token: &str) -> HttpReply {
        self.send(
            self.client
                .delete(format!("{}{path}", self.base))
                .bearer_auth(token),
        )
        .await
    }

    async fn put_as(&self, path: &str, token: &str, body: Value) -> HttpReply {
        self.send(
            self.client
                .put(format!("{}{path}", self.base))
                .bearer_auth(token)
                .json(&body),
        )
        .await
    }

    async fn post_as(&self, path: &str, token: &str) -> HttpReply {
        self.send(
            self.client
                .post(format!("{}{path}", self.base))
                .bearer_auth(token),
        )
        .await
    }

    async fn post_json_as(&self, path: &str, token: &str, body: Value) -> HttpReply {
        self.send(
            self.client
                .post(format!("{}{path}", self.base))
                .bearer_auth(token)
                .json(&body),
        )
        .await
    }
}

/// A new account's identity document naming `name@chat.example`.
fn new_account(person: &Person, name: &str) -> Value {
    let document = person.document_at(&format!("{name}@{DOMAIN}"), 1);
    json!({
        "identity_document": B64.encode(document.encode_to_vec()),
        "vault": [piece("the first vault")],
    })
}

/// A piece that stands for a sealed one which holds `what`: as long as all
/// are, and always under the same name.
fn piece(what: &str) -> Value {
    let mut sealed = what.as_bytes().to_vec();
    sealed.resize(SEALED, 0);
    json!({ "name": piece_name(what), "sealed": B64.encode(sealed) })
}

fn piece_name(what: &str) -> String {
    B64.encode(&Sha256::digest(what)[..NAME])
}

/// Changes the vault from its version `base`: puts a piece there for each of
/// `put`, and drops those of `drop`.
async fn vault_change(
    http: &Http,
    token: &str,
    base: i64,
    put: &[&str],
    drop: &[&str],
) -> HttpReply {
    let change = json!({
        "base": base,
        "put": put.iter().map(|what| piece(what)).collect::<Vec<_>>(),
        "drop": drop.iter().map(|what| piece_name(what)).collect::<Vec<_>>(),
    });
    http.post_json_as("/v1/account/vault", token, change).await
}

async fn password_register(
    http: &Http,
    name: &str,
    password: &str,
    person: &Person,
    admission: Value,
) -> HttpReply {
    password_register_with(http, name, password, admission, new_account(person, name)).await
}

/// Registers with a password, sending `account` at the finish.
async fn password_register_with(
    http: &Http,
    name: &str,
    password: &str,
    admission: Value,
    account: Value,
) -> HttpReply {
    let started = password_register_start(http, name, password, admission).await;
    let Ok((started, client)) = started else {
        return started.unwrap_err();
    };
    password_register_finish(http, password, started, client, account).await
}

async fn password_register_start(
    http: &Http,
    name: &str,
    password: &str,
    admission: Value,
) -> Result<(HttpReply, ClientRegistration<Suite>), HttpReply> {
    let mut rng = rand_core::OsRng;
    let client = ClientRegistration::<Suite>::start(&mut rng, password.as_bytes()).unwrap();
    let mut start = json!({ "name": name, "request": B64.encode(client.message.serialize()) });
    start
        .as_object_mut()
        .unwrap()
        .extend(admission.as_object().unwrap().clone());
    let started = http
        .post("/v1/account/password/register/start", start)
        .await;
    if started.status != 200 {
        return Err(started);
    }
    Ok((started, client.state))
}

async fn password_register_finish(
    http: &Http,
    password: &str,
    started: HttpReply,
    state: ClientRegistration<Suite>,
    account: Value,
) -> HttpReply {
    let mut rng = rand_core::OsRng;
    let response = RegistrationResponse::<Suite>::deserialize(
        &B64.decode(started.body["response"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let finished = state
        .finish(
            &mut rng,
            password.as_bytes(),
            response,
            ClientRegistrationFinishParameters::default(),
        )
        .unwrap();
    http.post(
        "/v1/account/password/register/finish",
        json!({
            "ceremony": started.body["ceremony"],
            "upload": B64.encode(finished.message.serialize()),
            "account": account,
        }),
    )
    .await
}

/// Signs in with a password. A wrong password fails on the device, as
/// OPAQUE does, before anything is sent: the device then sends a random
/// finalization so the server sees a failed attempt.
async fn password_login(http: &Http, name: &str, password: &str) -> HttpReply {
    password_login_naming(http, name, password, None).await
}

/// As [`password_login`], naming the signing-in device's key.
async fn password_login_naming(
    http: &Http,
    name: &str,
    password: &str,
    device_key: Option<String>,
) -> HttpReply {
    let mut rng = rand_core::OsRng;
    let client = ClientLogin::<Suite>::start(&mut rng, password.as_bytes()).unwrap();
    let started = http
        .post(
            "/v1/account/password/login/start",
            json!({ "name": name, "request": B64.encode(client.message.serialize()) }),
        )
        .await;
    if started.status != 200 {
        return started;
    }
    let response = CredentialResponse::<Suite>::deserialize(
        &B64.decode(started.body["response"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let finalization = match client.state.finish(
        &mut rng,
        password.as_bytes(),
        response,
        ClientLoginFinishParameters::default(),
    ) {
        Ok(finished) => finished.message.serialize().to_vec(),
        // The finalization of some other successful exchange: well formed
        // but not this one's.
        Err(_) => other_finalization(),
    };
    http.post(
        "/v1/account/password/login/finish",
        json!({
            "ceremony": started.body["ceremony"],
            "finalization": B64.encode(finalization),
            "device_key": device_key,
        }),
    )
    .await
}

fn other_finalization() -> Vec<u8> {
    use opaque_ke::{ServerLogin, ServerLoginParameters, ServerRegistration, ServerSetup};
    let mut rng = rand_core::OsRng;
    let setup = ServerSetup::<Suite>::new(&mut rng);
    let reg = ClientRegistration::<Suite>::start(&mut rng, b"x").unwrap();
    let response = ServerRegistration::<Suite>::start(&setup, reg.message, b"x").unwrap();
    let upload = reg
        .state
        .finish(&mut rng, b"x", response.message, Default::default())
        .unwrap();
    let record = ServerRegistration::finish(upload.message);
    let login = ClientLogin::<Suite>::start(&mut rng, b"x").unwrap();
    let server = ServerLogin::start(
        &mut rng,
        &setup,
        Some(record),
        login.message,
        b"x",
        ServerLoginParameters::default(),
    )
    .unwrap();
    login
        .state
        .finish(&mut rng, b"x", server.message, Default::default())
        .unwrap()
        .message
        .serialize()
        .to_vec()
}

fn claim(server: &TestServer) -> Value {
    json!({ "claim_token": server.claim_token.clone().unwrap() })
}

fn invite_admission(code: &[u8]) -> Value {
    json!({ "invite_code": B64.encode(code) })
}

// -- Tests ----------------------------------------------------------------

#[tokio::test]
async fn the_setup_link_makes_an_account_that_signs_in_and_out() {
    let server = server().await;
    let http = Http::new(&server);
    let alice = Person::new();
    // The document names the account as it is stored.
    let account = new_account(&alice, "alice");
    let made = password_register_with(&http, "Alice", "pw", claim(&server), account).await;
    let token = token_of(&made);

    // The name is stored in its canonical form.
    let me = http.get_as("/v1/account/me", &token).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.body["name"], "alice");
    assert_eq!(me.body["identity_key"], B64.encode(alice.id().to_vec()));

    let wrong = password_login(&http, "alice", "no").await;
    assert_eq!((wrong.status, wrong.code()), (401, "BAD_SIGNATURE"));

    let signed_in = password_login(&http, "alice", "pw").await;
    assert_eq!(signed_in.status, 200, "{:?}", signed_in.body);
    assert_eq!(signed_in.body["name"], "alice");
    let second = signed_in.body["token"].as_str().unwrap().to_string();

    // Signing out ends that session only.
    assert_eq!(
        http.post_as("/v1/account/sign-out", &second).await.status,
        204
    );
    let gone = http.get_as("/v1/account/me", &second).await;
    assert_eq!((gone.status, gone.code()), (401, "NOT_AUTHENTICATED"));
    assert_eq!(http.get_as("/v1/account/me", &token).await.status, 200);
}

#[tokio::test]
async fn the_setup_link_makes_only_the_first_account() {
    let server = server().await;
    let http = Http::new(&server);
    let admission = claim(&server);
    password_register(
        &http,
        "owner",
        "pw-owner-1",
        &Person::new(),
        admission.clone(),
    )
    .await;
    let second = password_register(&http, "mallory", "pw", &Person::new(), admission).await;
    assert_eq!((second.status, second.code()), (403, "NOT_PERMITTED"));
}

#[tokio::test]
async fn an_account_needs_an_invite_or_the_setup_link() {
    let (server, _, _) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    let none = password_register(&http, "bob", "pw", &Person::new(), json!({})).await;
    assert_eq!((none.status, none.code()), (403, "NOT_PERMITTED"));
    let wrong = password_register(
        &http,
        "bob",
        "pw",
        &Person::new(),
        invite_admission(b"nope"),
    )
    .await;
    assert_eq!((wrong.status, wrong.code()), (403, "NOT_FOUND"));
    // Founding deleted the claim token.
    let stale = password_register(
        &http,
        "bob",
        "pw",
        &Person::new(),
        json!({ "claim_token": server.claim_token.clone().unwrap() }),
    )
    .await;
    assert_eq!(stale.status, 403);
    let ok = password_register(
        &http,
        "bob",
        "pw",
        &Person::new(),
        invite_admission(b"welcome"),
    )
    .await;
    assert_eq!(ok.status, 200, "{:?}", ok.body);
}

#[tokio::test]
async fn an_invite_makes_no_more_accounts_than_it_has_uses() {
    let (server, _, _) = founded_with_invite(b"two", 2).await;
    let http = Http::new(&server);
    for name in ["bob", "carol"] {
        let made =
            password_register(&http, name, "pw", &Person::new(), invite_admission(b"two")).await;
        assert_eq!(made.status, 200, "{:?}", made.body);
    }
    let third = password_register(
        &http,
        "dave",
        "pw",
        &Person::new(),
        invite_admission(b"two"),
    )
    .await;
    assert_eq!((third.status, third.code()), (403, "NOT_PERMITTED"));
}

#[tokio::test]
async fn a_password_signs_in_and_a_wrong_one_or_unknown_name_fails_alike() {
    let (server, _, _) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    let made = password_register(
        &http,
        "bob",
        "correct horse",
        &Person::new(),
        invite_admission(b"welcome"),
    )
    .await;
    assert_eq!(made.status, 200, "{:?}", made.body);

    let ok = password_login(&http, "Bob", "correct horse").await;
    assert_eq!(ok.status, 200, "{:?}", ok.body);
    assert_eq!(ok.body["name"], "bob");
    let token = ok.body["token"].as_str().unwrap();
    assert_eq!(http.get_as("/v1/account/me", token).await.status, 200);

    let wrong = password_login(&http, "bob", "battery staple").await;
    let unknown = password_login(&http, "nobody", "correct horse").await;
    assert_eq!((wrong.status, wrong.code()), (401, "BAD_SIGNATURE"));
    assert_eq!((unknown.status, unknown.code()), (401, "BAD_SIGNATURE"));
    assert_eq!(wrong.body["message"], unknown.body["message"]);
}

#[tokio::test]
async fn a_taken_name_is_refused_in_any_letter_case() {
    let (server, _, _) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    let first = password_register(
        &http,
        "bob",
        "pw",
        &Person::new(),
        invite_admission(b"welcome"),
    )
    .await;
    assert_eq!(first.status, 200);
    let again = password_register(
        &http,
        "BOB",
        "pw",
        &Person::new(),
        invite_admission(b"welcome"),
    )
    .await;
    assert_eq!((again.status, again.code()), (409, "ENTRY_REFUSED"));
}

#[tokio::test]
async fn a_ceremony_finishes_once() {
    let server = server().await;
    let http = Http::new(&server);
    let mut rng = rand_core::OsRng;
    let client = ClientRegistration::<Suite>::start(&mut rng, b"pw").unwrap();
    let mut start = json!({ "name": "owner", "request": B64.encode(client.message.serialize()) });
    start
        .as_object_mut()
        .unwrap()
        .extend(claim(&server).as_object().unwrap().clone());
    let started = http
        .post("/v1/account/password/register/start", start)
        .await;
    let response = RegistrationResponse::<Suite>::deserialize(
        &B64.decode(started.body["response"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let upload = client
        .state
        .finish(&mut rng, b"pw", response, Default::default())
        .unwrap();
    let finish = json!({
        "ceremony": started.body["ceremony"],
        "upload": B64.encode(upload.message.serialize()),
        "account": new_account(&Person::new(), "owner"),
    });
    let first = http
        .post("/v1/account/password/register/finish", finish.clone())
        .await;
    assert_eq!(first.status, 200, "{:?}", first.body);
    let second = http
        .post("/v1/account/password/register/finish", finish)
        .await;
    assert_eq!((second.status, second.code()), (400, "NOT_FOUND"));
}

#[tokio::test]
async fn the_identity_document_must_name_the_account_here() {
    let server = server().await;
    let http = Http::new(&server);
    let person = Person::new();
    let mut rng = rand_core::OsRng;
    let client = ClientRegistration::<Suite>::start(&mut rng, b"pw").unwrap();
    let mut start = json!({ "name": "owner", "request": B64.encode(client.message.serialize()) });
    start
        .as_object_mut()
        .unwrap()
        .extend(claim(&server).as_object().unwrap().clone());
    let started = http
        .post("/v1/account/password/register/start", start)
        .await;
    let response = RegistrationResponse::<Suite>::deserialize(
        &B64.decode(started.body["response"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let upload = client
        .state
        .finish(&mut rng, b"pw", response, Default::default())
        .unwrap();
    let elsewhere = person.document_at("owner@other.example", 1);
    let refused = http
        .post(
            "/v1/account/password/register/finish",
            json!({
                "ceremony": started.body["ceremony"],
                "upload": B64.encode(upload.message.serialize()),
                "account": { "identity_document": B64.encode(elsewhere.encode_to_vec()) },
            }),
        )
        .await;
    assert_eq!((refused.status, refused.code()), (400, "MALFORMED"));
    assert_eq!(
        refused.body["message"],
        "The identity document must name owner@chat.example."
    );
}

#[tokio::test]
async fn what_opens_the_vault_changes_only_by_the_way_it_is_for() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let token = made.body["token"].as_str().unwrap();
    let login = password_login(&http, "owner", "pw").await;
    let elsewhere = login.body["token"].as_str().unwrap();
    let put = async |way: &str, order: Option<String>| {
        let mut body = json!({ "sealed": B64.encode("new") });
        if let Some(order) = order {
            body["recovery"] = json!(order);
        }
        let at = format!("/v1/account/vault/wraps/{way}");
        http.put_as(&at, token, body).await
    };
    let wraps = async || {
        let listed = http.get_as("/v1/account/vault", token).await;
        (
            listed.body["wraps"].clone(),
            listed.body["recovery_key"].clone(),
        )
    };
    let by =
        |key: &RecoveryKey, order: RecoveryOrder, token: &str| Some(ordered(key, order, token));
    let (wrap, said) = (RecoveryOrder::Wrap, RecoveryOrder::Account);
    let another = RecoveryKey::generate();
    for (way, right, wrong) in [
        ("recovery", wrap(b"new"), said(b"new")),
        ("said", said(b"new"), wrap(b"new")),
        ("password", wrap(b"new"), said(b"new")),
    ] {
        let other = match right {
            RecoveryOrder::Wrap(_) => wrap(b"other"),
            _ => said(b"other"),
        };
        let refused = [
            ("no order", None),
            ("another key's", by(&another, right, token)),
            ("for another text", by(&owner.recovery, other, token)),
            ("for another session", by(&owner.recovery, right, elsewhere)),
            ("of another kind", by(&owner.recovery, wrong, token)),
        ];
        for (what, order) in refused {
            let answer = put(way, order).await;
            let code = (answer.status, answer.code());
            assert_eq!(code, (403, "NOT_PERMITTED"), "{way}, {what}");
        }
        assert_eq!(wraps().await.0.get(way), None);
        // The password's changes with the password alone.
        let taken = if way == "password" { 403 } else { 204 };
        for _ in 0..2 {
            let answer = put(way, by(&owner.recovery, right, token)).await;
            assert_eq!(answer.status, taken, "{way}");
        }
    }
    let new = B64.encode("new");
    let key = B64.encode(owner.recovery.public().sign_key);
    let all = json!({ "recovery": new, "said": new });
    assert_eq!(wraps().await, (all, json!(key)));
    let order = by(&owner.recovery, wrap(b"new"), token);
    assert_eq!(put("another", order).await.status, 400);
}

#[tokio::test]
async fn vault_pieces_conflict() {
    let server = server().await;
    let http = Http::new(&server);
    let made = password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let token = token_of(&made);
    let first = "the first vault";
    assert_eq!(vault_of(&http, &token).await, (1, vec![first.to_string()]));

    // Several items change in one request.
    let changed = vault_change(&http, &token, 1, &["a", "b"], &[first]).await;
    assert_eq!((changed.status, &changed.body["version"]), (200, &json!(2)));
    let now = (2, vec!["a".to_string(), "b".to_string()]);
    assert_eq!(vault_of(&http, &token).await, now);
    // Sent again, as where its answer was lost, it does nothing more.
    let again = vault_change(&http, &token, 1, &["a", "b"], &[first]).await;
    assert_eq!((again.status, &again.body["version"]), (200, &json!(2)));
    assert_eq!(vault_of(&http, &token).await, now);

    // Another device's, from the version before, loses it nothing: it hears
    // of the newer one.
    let stale = vault_change(&http, &token, 1, &["c"], &[first]).await;
    assert_eq!((stale.status, stale.code()), (409, "STALE_HEAD"));
    assert_eq!(stale.body["version"], 2);
    // Nor is one done of which a part is there.
    let part = vault_change(&http, &token, 1, &["a", "c"], &[]).await;
    assert_eq!(part.status, 409);
    let dropped = vault_change(&http, &token, 1, &["a"], &["b"]).await;
    assert_eq!(dropped.status, 409);
    let mut other = piece("a");
    other["sealed"] = piece("b")["sealed"].clone();
    let other = json!({ "base": 1, "put": [other, piece("b")] });
    let other = http.post_json_as("/v1/account/vault", &token, other).await;
    assert_eq!(other.status, 409);
    assert_eq!(vault_of(&http, &token).await, now);

    // Whole or not at all: each of these would do something before it fails.
    for (what, put, drop) in [
        ("a piece that is there", vec!["c", "a"], vec!["b"]),
        ("one dropped that isn't", vec!["c"], vec!["a", "d"]),
    ] {
        let refused = vault_change(&http, &token, 2, &put, &drop).await;
        assert_eq!(refused.status, 400, "{what}");
        assert_eq!(vault_of(&http, &token).await, now, "{what}");
    }

    // A device that has the pieces of a version is sent those after it.
    let next = vault_change(&http, &token, 2, &["c"], &["a"]).await;
    assert_eq!(next.body["version"], 3);
    let since = http.get_as("/v1/account/vault?after=2", &token).await;
    let given = since.body["pieces"].as_array().unwrap();
    let given: BTreeSet<_> = given
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p.get("sealed").is_some()))
        .collect();
    let (b, c) = (piece_name("b"), piece_name("c"));
    assert_eq!(given, BTreeSet::from([(&b[..], false), (&c[..], true)]));

    let outsider = vault_change(&http, "AAAA", 3, &["d"], &[]).await;
    let refused = (outsider.status, outsider.code());
    assert_eq!(refused, (401, "NOT_AUTHENTICATED"));
}

#[tokio::test]
async fn vault_pieces_of_another_form_are_refused() {
    let server = server().await;
    let http = Http::new(&server);
    let made = password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let token = token_of(&made);
    let sized =
        |length: usize| json!({ "name": piece_name("a"), "sealed": B64.encode(vec![7; length]) });
    let named = |bytes: usize| json!({ "name": B64.encode(vec![7; bytes]), "sealed": piece("a")["sealed"] });
    let many: Vec<_> = (0..=MOST).map(|i| piece_name(&i.to_string())).collect();
    for (what, put, drop) in [
        ("nothing", json!([]), json!([])),
        ("a short one", json!([sized(SEALED - 1)]), json!([])),
        ("a long one", json!([sized(SEALED + 1)]), json!([])),
        ("a short name", json!([named(NAME - 1)]), json!([])),
        ("a long name", json!([named(NAME + 1)]), json!([])),
        ("one twice", json!([piece("a"), piece("a")]), json!([])),
        (
            "one put and dropped",
            json!([piece("a")]),
            json!([piece_name("a")]),
        ),
        (
            "one dropped twice",
            json!([]),
            json!([piece_name("a"), piece_name("a")]),
        ),
        ("too many dropped", json!([]), json!(many)),
    ] {
        let change = json!({ "base": 1, "put": put, "drop": drop });
        let refused = http.post_json_as("/v1/account/vault", &token, change).await;
        assert_eq!(
            (refused.status, refused.code()),
            (400, "MALFORMED"),
            "{what}"
        );
    }
    assert_eq!(vault_of(&http, &token).await.0, 1);
}

#[tokio::test]
async fn vault_pieces_show_no_names() {
    use moose_core::{account::VaultKey, pieces};
    let server = server().await;
    let http = Http::new(&server);
    let made = password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let token = token_of(&made);
    let key = VaultKey::generate();
    let long = vec![b'x'; 40_000];
    let items: [(&str, &[u8]); 3] = [("friends", b"[]"), ("blocked", b"[1]"), ("servers", &long)];
    let put: Vec<_> = items
        .iter()
        .flat_map(|(item, bytes)| pieces::seal(&key, item, 1, bytes).unwrap())
        .map(|p| json!({ "name": B64.encode(p.name), "sealed": B64.encode(p.sealed) }))
        .collect();
    assert_eq!(put.len(), 5);
    let change = json!({ "base": 1, "put": put });
    let changed = http.post_json_as("/v1/account/vault", &token, change).await;
    assert_eq!(changed.status, 200, "{changed:?}");

    // Of the five, all that the server holds is the same but for what is
    // random.
    let held: Vec<(i32, i32, i64)> = sqlx::query_as(
        "SELECT length(piece), length(sealed), version FROM vault_pieces WHERE version = 2",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(held, [(NAME as i32, SEALED as i32, 2); 5]);
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_name = 'vault_pieces' ORDER BY column_name",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(columns, ["name", "piece", "sealed", "version"]);
}

#[tokio::test]
async fn identity_documents_are_public_for_home_accounts_only() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    password_register(&http, "owner", "pw", &owner, claim(&server)).await;

    let response = http
        .client
        .get(format!("{}/.well-known/moose/id/owner", http.base))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], "*");
    let bytes = response.bytes().await.unwrap();
    let signed = pb::Signed::decode(bytes.as_ref()).unwrap();
    let document = moose_core::identity::verify_document(&signed).unwrap();
    assert_eq!(document.identity_key, owner.id());

    let missing = http
        .client
        .get(format!("{}/.well-known/moose/id/nobody", http.base))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status(), 404);
    // In words: with none it would look like a private server's wall.
    assert!(!missing.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn account_requests_from_one_network_are_rate_limited() {
    let server = server().await;
    let http = Http::new(&server);
    let mut limited = None;
    for attempt in 0..30 {
        let reply = http
            .post("/v1/account/recovery/login/start", json!({ "name": "ada" }))
            .await;
        if reply.status == 429 {
            limited = Some((attempt, reply));
            break;
        }
    }
    let (attempt, reply) = limited.expect("a 429 within 30 attempts");
    assert_eq!(attempt, 20, "the burst is 20");
    assert_eq!(reply.code(), "RATE_LIMITED");
}

#[tokio::test]
async fn wrong_passwords_are_limited_per_name_and_network_and_starts_lock_no_one_out() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
        c.behind_proxy = true;
    })
    .await;
    let mut http = Http::new(&server);
    http.forwarded_for = Some("10.1.0.1".into());
    password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    // Anyone may start sign-ins for the name, from many networks: that
    // costs the owner nothing.
    for i in 0..15 {
        http.forwarded_for = Some(format!("10.0.{i}.1"));
        let mut rng = rand_core::OsRng;
        let client = ClientLogin::<Suite>::start(&mut rng, b"guess").unwrap();
        let reply = http
            .post(
                "/v1/account/password/login/start",
                json!({ "name": "owner", "request": B64.encode(client.message.serialize()) }),
            )
            .await;
        assert_eq!(reply.status, 200, "start {i}");
    }
    // Wrong passwords from one network: 10, and one more each 6 seconds,
    // then refused there.
    let started = std::time::Instant::now();
    let mut n = 0;
    while guess_is_taken(&mut http, "10.9.0.1".into()).await {
        n += 1;
        let most = 10 + started.elapsed().as_secs() / 6 + 1;
        assert!(n <= most, "{n} wrong passwords from one network");
    }
    assert!(n >= 10, "only {n} wrong passwords from one network");
    // The owner, on their own network, still signs in.
    http.forwarded_for = Some("10.1.0.1".into());
    assert_eq!(password_login(&http, "owner", "pw").await.status, 200);
}

/// Whether a wrong password for "owner" from `address` is looked at, and not
/// refused as one too many.
async fn guess_is_taken(http: &mut Http, address: String) -> bool {
    http.forwarded_for = Some(address);
    let answer = password_login(http, "owner", "guess").await;
    match answer.status {
        401 => true,
        429 => {
            assert_eq!(answer.code(), "RATE_LIMITED");
            false
        }
        other => panic!("{other}: {:?}", answer.body),
    }
}

/// Guesses from fresh sites, `site` the next, until the name takes no more:
/// one comes back every 36 seconds, so also in the middle of a slow test.
async fn name_is_spent(http: &mut Http, site: &mut u32) {
    while guess_is_taken(http, format!("2001:db8:{site:x}::1")).await {
        *site += 1;
    }
    *site += 1;
}

#[tokio::test]
async fn wrong_passwords_are_limited_per_site_and_per_name_across_networks() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
        c.behind_proxy = true;
    })
    .await;
    let mut http = Http::new(&server);
    http.forwarded_for = Some("10.1.0.1".into());
    let owner = Person::new();
    password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    http.forwarded_for = Some("10.2.0.1".into());
    assert_eq!(password_login(&http, "owner", "pw").await.status, 200);
    http.forwarded_for = Some("10.3.0.1".into());
    let recovered = recovery_login(&http, "owner", &owner.recovery, &owner.device).await;
    assert_eq!(recovered.status, 200, "{:?}", recovered.body);
    // Every /64 of one /56 spends the same 10 a minute, and what comes back
    // while the guesses are made.
    let started = std::time::Instant::now();
    let mut n = 0;
    while guess_is_taken(&mut http, format!("2001:db8:9:1{n:02x}::1")).await {
        n += 1;
        let most = 10 + started.elapsed().as_secs() / 6 + 1;
        assert!(n <= most, "{n} wrong passwords from one /56");
    }
    assert!(n >= 10, "only {n} wrong passwords from one /56");
    // Across sites, the name takes only so many wrong passwords an hour.
    let per_name = moose_server::account::WRONG_PASSWORDS_PER_NAME as u64;
    let mut site = 0x100;
    while guess_is_taken(&mut http, format!("2001:db8:{site:x}::1")).await {
        (n, site) = (n + 1, site + 1);
        let most = per_name + started.elapsed().as_secs() / 36 + 1;
        assert!(n <= most, "{n} wrong passwords for one name");
    }
    assert!(n >= per_name, "only {n} wrong passwords for one name");
    // The right one too, or an answer would tell that it was right.
    let mut refused = false;
    for _ in 0..5 {
        name_is_spent(&mut http, &mut site).await;
        http.forwarded_for = Some(format!("2001:db8:{site:x}::2"));
        site += 1;
        refused = password_login(&http, "owner", "pw").await.status == 429;
        if refused {
            break;
        }
    }
    assert!(refused, "the right password is taken from a fresh site");
    // Where the owner signed up or in before, a wrong one is answered alike,
    // and the right one still signs in.
    for before in ["10.1.0.1", "10.2.0.1", "10.3.0.1"] {
        let mut taken = true;
        for _ in 0..5 {
            name_is_spent(&mut http, &mut site).await;
            taken = guess_is_taken(&mut http, before.into()).await;
            if !taken {
                break;
            }
        }
        assert!(!taken, "a wrong password from {before} is told apart");
        let right = password_login(&http, "owner", "pw").await;
        assert_eq!(right.status, 200, "{before}: {:?}", right.body);
    }
}

#[tokio::test]
async fn a_place_signed_in_from_is_told_by_no_copy_of_the_database() {
    use hmac::{Hmac, Mac};
    use sha2::{Digest, Sha256};
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
        c.behind_proxy = true;
    })
    .await;
    let mut http = Http::new(&server);
    http.forwarded_for = Some("10.1.0.1".into());
    password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let places = async || -> Vec<(Vec<u8>, bool)> {
        sqlx::query_as("SELECT place, sealed FROM sign_in_places")
            .fetch_all(&server.pool)
            .await
            .unwrap()
    };
    let stored = places().await;

    // As versions up to 0.13 stored it: with what the database holds alone.
    let seed: Vec<u8> = sqlx::query_scalar("SELECT seed FROM server_key")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let key = Sha256::digest([&b"sign-in places"[..], &seed].concat());
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).unwrap();
    mac.update(b"owner\x0010.1.0.1/32");
    let before = mac.finalize().into_bytes().to_vec();
    assert_ne!(stored, [(before.clone(), true)]);

    // One stored so counts on, whether or not the place is known already.
    for known in [false, true] {
        if !known {
            sqlx::query("DELETE FROM sign_in_places")
                .execute(&server.pool)
                .await
                .unwrap();
        }
        sqlx::query("INSERT INTO sign_in_places (name, place) VALUES ('owner', $1)")
            .bind(&before)
            .execute(&server.pool)
            .await
            .unwrap();
        server.app.places.seal_earlier(&server.pool).await.unwrap();
        assert_eq!(places().await, stored, "known before: {known}");
    }
    let exact: bool = sqlx::query_scalar(
        "SELECT bool_or(last_at <> date_trunc('day', last_at, 'UTC')) FROM sign_in_places",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert!(!exact, "the time of a sign-in is kept");

    // Backups leave the key out by its file's ending.
    let files = std::fs::read_dir(&server.app.config.media_dir).unwrap();
    for file in files.map(|f| f.unwrap()) {
        let held = std::fs::read(file.path()).unwrap();
        let name = file.file_name().into_string().unwrap();
        assert!(held.len() != 32 || name.ends_with(".part"), "{name}");
    }
}

#[tokio::test]
async fn expiry_removes_only_expired_sessions() {
    let server = server().await;
    let http = Http::new(&server);
    let made = password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let live = made.body["token"].as_str().unwrap().to_string();
    let old = password_login(&http, "owner", "pw").await.body["token"]
        .as_str()
        .unwrap()
        .to_string();
    let old_hash = <sha2::Sha256 as sha2::Digest>::digest(B64.decode(&old).unwrap());
    sqlx::query("UPDATE account_sessions SET expires_at = now() - interval '1 second' WHERE token_hash = $1")
        .bind(old_hash.as_slice())
        .execute(&server.pool)
        .await
        .unwrap();
    moose_server::account::expire(&server.pool).await.unwrap();
    let left: Vec<Vec<u8>> = sqlx::query_scalar("SELECT token_hash FROM account_sessions")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(left.len(), 1);
    assert_ne!(left[0], old_hash.as_slice());
    assert_eq!(http.get_as("/v1/account/me", &live).await.status, 200);
    assert_eq!(http.get_as("/v1/account/me", &old).await.status, 401);
}

#[tokio::test]
async fn a_ceremony_finishes_only_at_its_own_endpoint() {
    let server = server().await;
    let http = Http::new(&server);
    let started = http
        .post("/v1/account/recovery/login/start", json!({ "name": "ada" }))
        .await;
    let misused = http
        .post(
            "/v1/account/password/login/finish",
            json!({ "ceremony": started.body["ceremony"], "finalization": B64.encode(other_finalization()) }),
        )
        .await;
    assert_eq!((misused.status, misused.code()), (400, "NOT_FOUND"));
}

/// Starts a password registration per name, then sends every finish at once.
async fn register_at_once(http: &Http, names: &[&str], admission: Value) -> Vec<u16> {
    let mut rng = rand_core::OsRng;
    let mut finishes = Vec::new();
    for name in names {
        let client = ClientRegistration::<Suite>::start(&mut rng, b"pw").unwrap();
        let mut start = json!({ "name": name, "request": B64.encode(client.message.serialize()) });
        start
            .as_object_mut()
            .unwrap()
            .extend(admission.as_object().unwrap().clone());
        let started = http
            .post("/v1/account/password/register/start", start)
            .await;
        assert_eq!(started.status, 200, "{:?}", started.body);
        let response = RegistrationResponse::<Suite>::deserialize(
            &B64.decode(started.body["response"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        let upload = client
            .state
            .finish(&mut rng, b"pw", response, Default::default())
            .unwrap();
        finishes.push(json!({
            "ceremony": started.body["ceremony"],
            "upload": B64.encode(upload.message.serialize()),
            "account": new_account(&Person::new(), name),
        }));
    }
    let sends = finishes.into_iter().map(|f| async move {
        http.post("/v1/account/password/register/finish", f)
            .await
            .status
    });
    futures_util::future::join_all(sends).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_setup_links_make_one_account() {
    let server = server().await;
    let http = Http::new(&server);
    let statuses =
        register_at_once(&http, &["a1", "a2", "a3", "a4", "a5", "a6"], claim(&server)).await;
    assert_eq!(
        statuses.iter().filter(|s| **s == 200).count(),
        1,
        "{statuses:?}"
    );
}

/// An account made with a member's invite counts as one who joined by it,
/// whether or not it ever joins, and not once more when it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accounts_made_with_a_members_invites_count_as_who_they_brought() {
    let (server, _, _) = founded_with_invite(b"welcome", 0).await;
    let mallory = Person::new();
    let (mut theirs, _) = Client::login(&server, &mallory).await;
    for change in [join(&mallory, b"welcome"), invite(b"mine")] {
        let entry = theirs.entry(mallory.signer(), change).await;
        theirs.submit(entry).await.unwrap();
    }
    let http = Http::new(&server);
    let names: Vec<String> = (0..14).map(|n| format!("made{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let statuses = register_at_once(&http, &names, invite_admission(b"mine")).await;
    let count = |of: u16| statuses.iter().filter(|s| **s == of).count();
    assert_eq!((count(200), count(429)), (10, 4), "{statuses:?}");
    let started = password_register_start(&http, "another", "pw", invite_admission(b"mine")).await;
    assert_eq!(started.unwrap_err().status, 429);

    // Nobody else joins by it today, but for those ten.
    let (carol, made) = (Person::new(), Person::new());
    make_strangers_account(&server, &made, "made").await;
    sqlx::query("UPDATE identities SET document = $1 WHERE identity_key = $2")
        .bind(made.document(1, vec![]).encode_to_vec())
        .bind(made.id().as_bytes().as_slice())
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE account_admissions SET name = 'made'
         WHERE name = (SELECT min(name) FROM account_admissions)",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    for (person, comes) in [(&carol, false), (&made, true)] {
        let (mut client, _) = Client::login(&server, person).await;
        let preview = Request::PreviewInvite(pb::PreviewInvite {
            code_hash: invite_code_hash(b"mine").to_vec(),
        });
        assert_eq!(client.request(preview).await.is_ok(), comes);
        let entry = client.entry(person.signer(), join(person, b"mine")).await;
        assert_eq!(client.submit(entry).await.is_ok(), comes);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_registrations_respect_an_invites_uses() {
    let (server, _, _) = founded_with_invite(b"once", 1).await;
    let http = Http::new(&server);
    let statuses = register_at_once(
        &http,
        &["b1", "b2", "b3", "b4", "b5", "b6"],
        invite_admission(b"once"),
    )
    .await;
    assert_eq!(
        statuses.iter().filter(|s| **s == 200).count(),
        1,
        "{statuses:?}"
    );
}

#[tokio::test]
async fn a_session_s_use_is_kept_by_the_day() {
    let server = server().await;
    let http = Http::new(&server);
    let made = password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let token = token_of(&made);
    let other = token_of(&password_login(&http, "owner", "pw").await);
    // Last used yesterday, a day ahead by a clock since set right, and
    // earlier today.
    for (days, written) in [(1, true), (-1, true), (0, false)] {
        sqlx::query(
            "UPDATE account_sessions SET signed_in_at = now() - interval '9 days',
                 used_at = date_trunc('day', now(), 'UTC') - make_interval(days => $1)",
        )
        .bind(days)
        .execute(&server.pool)
        .await
        .unwrap();
        let version = "SELECT string_agg(xmin::text, ' ' ORDER BY id) FROM account_sessions";
        let read = async || -> String {
            let version = sqlx::query_scalar(version).fetch_one(&server.pool);
            version.await.unwrap()
        };
        let before = read().await;
        assert_eq!(http.get_as("/v1/account/me", &token).await.status, 200);
        assert_eq!(read().await != before, written, "{days} days ago");
        let days_alone: bool = sqlx::query_scalar(
            "SELECT used_at = date_trunc('day', now(), 'UTC')
             FROM account_sessions ORDER BY id LIMIT 1",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap();
        assert!(days_alone, "{days} days ago");
    }

    // The list gives a time within the day, never one to come.
    let day = 86_400;
    let today = now() as i64 / day * day;
    sqlx::query("UPDATE account_sessions SET used_at = to_timestamp($1)")
        .bind((today - 3 * day) as f64)
        .execute(&server.pool)
        .await
        .unwrap();
    let list = async |token: &str| {
        let reply = http.get_as("/v1/account/sessions", token).await;
        let listed = reply.body["sessions"].as_array().unwrap().clone();
        let used = |s: &Value| (s["current"] == true, s["used"].as_i64().unwrap());
        listed.iter().map(used).collect::<Vec<_>>()
    };
    let listed = list(&token).await;
    assert!(listed[0].0 && listed[0].1 >= today, "{listed:?}");
    assert_eq!(listed[1], (false, today - 3 * day + day / 2));
    // Midday, or midnight until then: it doesn't move along with the clock,
    // as if someone were there.
    let listed = list(&other).await;
    let expected = [today, today + day / 2];
    assert!(expected.contains(&listed[1].1), "{listed:?}");
    assert!(listed[1].1 <= now() as i64, "{listed:?}");
}

/// Starts a password registration under the setup link and returns the
/// finishing request for `account`.
async fn started_registration(http: &Http, server: &TestServer, name: &str) -> Value {
    let mut rng = rand_core::OsRng;
    let client = ClientRegistration::<Suite>::start(&mut rng, b"pw").unwrap();
    let mut start = json!({ "name": name, "request": B64.encode(client.message.serialize()) });
    start
        .as_object_mut()
        .unwrap()
        .extend(claim(server).as_object().unwrap().clone());
    let started = http
        .post("/v1/account/password/register/start", start)
        .await;
    let response = RegistrationResponse::<Suite>::deserialize(
        &B64.decode(started.body["response"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let upload = client
        .state
        .finish(&mut rng, b"pw", response, Default::default())
        .unwrap();
    json!({
        "ceremony": started.body["ceremony"],
        "upload": B64.encode(upload.message.serialize()),
        "account": new_account(&Person::new(), name),
    })
}

#[tokio::test]
async fn an_expired_ceremony_cannot_finish() {
    let server = server().await;
    let http = Http::new(&server);
    let finish = started_registration(&http, &server, "owner").await;
    sqlx::query("UPDATE ceremonies SET expires_at = now() - interval '1 second'")
        .execute(&server.pool)
        .await
        .unwrap();
    let late = http
        .post("/v1/account/password/register/finish", finish)
        .await;
    assert_eq!((late.status, late.code()), (400, "NOT_FOUND"));
}

#[tokio::test]
async fn a_first_vault_naming_a_piece_twice_is_refused_as_malformed() {
    let server = server().await;
    let http = Http::new(&server);
    let mut finish = started_registration(&http, &server, "owner").await;
    finish["account"]["vault"] = json!([piece("a"), piece("a")]);
    let refused = http
        .post("/v1/account/password/register/finish", finish)
        .await;
    assert_eq!((refused.status, refused.code()), (400, "MALFORMED"));
    let message = "Each piece of the vault is named once.";
    assert_eq!(refused.body["message"], message);
}

/// Puts `count` more pieces in the owner's vault.
async fn fill(server: &TestServer, count: i32) {
    sqlx::query(
        "INSERT INTO vault_pieces (name, piece, sealed, version)
         SELECT 'owner', decode(md5(n::text), 'hex'), decode(repeat('00', $2), 'hex'), 1
         FROM generate_series(1, $1) n",
    )
    .bind(count)
    .bind(SEALED as i32)
    .execute(&server.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_full_vault_takes_no_more_pieces_but_still_changes() {
    let server = server().await;
    let http = Http::new(&server);
    let made = password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let token = token_of(&made);
    // The account starts with one.
    fill(&server, MOST as i32 - 2).await;
    let last = vault_change(&http, &token, 1, &["a"], &[]).await;
    assert_eq!(last.status, 200, "{last:?}");
    let more = vault_change(&http, &token, 2, &["b", "c"], &["a"]).await;
    assert_eq!(more.status, 400);
    assert_eq!(more.body["message"], "The vault is full.");
    let other = vault_change(&http, &token, 2, &["b"], &["a"]).await;
    assert_eq!(other.status, 200, "{other:?}");
}

#[tokio::test]
async fn an_identity_document_is_found_by_its_name_in_any_letter_case() {
    let server = server().await;
    let http = Http::new(&server);
    password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let response = http
        .client
        .get(format!("{}/.well-known/moose/id/Owner", http.base))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_vault_changes_at_once_from_one_version_one_is_taken() {
    let server = server().await;
    let http = Http::new(&server);
    let made = password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let token = token_of(&made);
    let names: Vec<_> = (0..20).map(|i| i.to_string()).collect();
    let changes = names.iter().map(|name| {
        let (http, token) = (&http, &token);
        async move {
            let put = [name.as_str()];
            let first = ["the first vault"];
            vault_change(http, token, 1, &put, &first).await.status
        }
    });
    let statuses = futures_util::future::join_all(changes).await;
    let taken: Vec<_> = names
        .iter()
        .zip(&statuses)
        .filter(|(_, status)| **status == 200)
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(taken.len(), 1, "{statuses:?}");
    assert!(statuses.iter().all(|s| [200, 409].contains(s)));
    assert_eq!(vault_of(&http, &token).await, (2, taken));
}

#[tokio::test]
async fn an_invite_shows_its_community_before_sign_up_and_a_wrong_one_is_refused() {
    let (server, _owner, _client) = founded_with_invite(b"preview code", 0).await;
    let http = Http::new(&server);

    let good = http
        .post(
            "/v1/invite",
            json!({ "invite_code": B64.encode(b"preview code") }),
        )
        .await;
    assert_eq!(good.status, 200, "{:?}", good.body);
    // Founded by hand, unsealed: no sealed name.
    assert_eq!(
        good.body,
        json!({ "name": "Friends", "member_count": 1, "sealed_name": "", "names_steps": [] })
    );

    let wrong = http
        .post(
            "/v1/invite",
            json!({ "invite_code": B64.encode(b"another code") }),
        )
        .await;
    assert_eq!(wrong.status, 403, "{:?}", wrong.body);
    assert!(wrong.body.get("name").is_none());

    let malformed = http
        .post("/v1/invite", json!({ "invite_code": "not base64!" }))
        .await;
    assert_eq!(malformed.status, 400, "{:?}", malformed.body);
}

#[tokio::test]
async fn an_app_on_another_server_may_preview_an_invite_and_read_a_refusal() {
    let (server, _owner, _client) = founded_with_invite(b"preview code", 0).await;
    let http = Http::new(&server);
    let url = format!("{}/v1/invite", http.base);
    let elsewhere = "https://a.example";

    let preflight = http
        .client
        .request(reqwest::Method::OPTIONS, &url)
        .header("origin", elsewhere)
        .header("access-control-request-method", "POST")
        .header("access-control-request-headers", "content-type")
        .send()
        .await
        .unwrap();
    assert!(preflight.status().is_success(), "{}", preflight.status());
    let allowed = |name: &str| {
        preflight.headers()[name]
            .to_str()
            .unwrap()
            .to_ascii_lowercase()
    };
    assert_eq!(allowed("access-control-allow-origin"), "*");
    assert!(allowed("access-control-allow-methods").contains("post"));
    assert!(allowed("access-control-allow-headers").contains("content-type"));

    for (code, status) in [(&b"preview code"[..], 200), (&b"another code"[..], 403)] {
        let response = http
            .client
            .post(&url)
            .header("origin", elsewhere)
            .json(&json!({ "invite_code": B64.encode(code) }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
        assert_eq!(response.headers()["access-control-allow-origin"], "*");
    }
}

#[tokio::test]
async fn a_conversation_invite_neither_makes_an_account_nor_shows_the_conversation() {
    let (server, owner, mut client) = founded_with_invite(b"welcome", 0).await;
    make_home_account(&server, &owner, "owner").await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    client
        .submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    let bob = Person::new();
    let entry = client
        .entry(owner.signer(), invite_for(b"for-bob", &bob))
        .await;
    client.submit(entry).await.unwrap();

    let http = Http::new(&server);
    let preview = http
        .post(
            "/v1/invite",
            json!({ "invite_code": B64.encode(b"for-bob") }),
        )
        .await;
    assert_eq!(preview.status, 403, "{:?}", preview.body);
    let made = password_register(&http, "bob", "pw", &bob, invite_admission(b"for-bob")).await;
    assert_eq!((made.status, made.code()), (403, "NOT_FOUND"));
}

#[tokio::test]
async fn a_community_invite_naming_someone_makes_no_account() {
    let (server, owner, mut client) = founded_with_invite(b"welcome", 0).await;
    let bob = Person::new();
    let entry = client
        .entry(owner.signer(), invite_for(b"bound", &bob))
        .await;
    client.submit(entry).await.unwrap();
    let http = Http::new(&server);
    let made = password_register(
        &http,
        "eve",
        "pw",
        &Person::new(),
        invite_admission(b"bound"),
    )
    .await;
    assert_eq!((made.status, made.code()), (403, "NOT_PERMITTED"));
    // Not even by the one it names: a new account is a new identity.
    let made = password_register(&http, "bob", "pw", &bob, invite_admission(b"bound")).await;
    assert_eq!((made.status, made.code()), (403, "NOT_PERMITTED"));
}

/// `person`'s document at `version`, naming `address`, listing their
/// device and `more` devices, under `recovery`.
fn document_listing(
    person: &Person,
    address: &str,
    version: u64,
    more: &[PublicKey],
    recovery: &RecoveryKey,
) -> pb::Signed {
    let content = document_content(person, address, version, more, recovery);
    sign_document(&person.identity, &content)
}

fn document_content(
    person: &Person,
    address: &str,
    version: u64,
    more: &[PublicKey],
    recovery: &RecoveryKey,
) -> DocumentContent {
    let mut devices = vec![issue_device_certificate(
        &person.identity,
        person.device.public(),
        "Laptop",
        1,
    )];
    for (i, device) in more.iter().enumerate() {
        devices.push(issue_device_certificate(
            &person.identity,
            *device,
            "Phone",
            2 + i as u64,
        ));
    }
    DocumentContent {
        recovery: recovery.public(),
        address: Address::parse(address).unwrap(),
        display_name: "Someone".into(),
        devices,
        revoked: vec![],
        version,
    }
}

async fn put_identity(http: &Http, token: &str, document: &pb::Signed) -> HttpReply {
    http.put_as(
        "/v1/account/identity",
        token,
        json!({ "document": B64.encode(document.encode_to_vec()) }),
    )
    .await
}

async fn served_document(http: &Http, name: &str) -> moose_core::identity::Document {
    moose_core::identity::verify_document(&signed_document(http, name).await).unwrap()
}

async fn signed_document(http: &Http, name: &str) -> pb::Signed {
    let bytes = http
        .client
        .get(format!("{}/.well-known/moose/id/{name}", http.base))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    pb::Signed::decode(bytes.as_ref()).unwrap()
}

/// A version that adds a device may name fewer removed ones than the one
/// before it.
#[tokio::test]
async fn a_document_with_a_shortened_list_of_removed_devices_is_taken() {
    use moose_core::identity::{add_device, next_document};
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let token = made.body["token"].as_str().unwrap().to_string();
    let off: Vec<_> = (0..100).map(|_| SigningKey::generate().public()).collect();
    let by = By::Password("owner", "pw");
    let taken = taking_off(&http, &token, &owner, &off, by).await;
    assert_eq!(taken.status, 204, "{:?}", taken.body);
    let full = signed_document(&http, "owner").await;
    assert_eq!(served_document(&http, "owner").await.revoked.len(), 100);
    let phone = SigningKey::generate().public();
    let added = next_document(&owner.identity, &full, |content| {
        add_device(
            content,
            &issue_device_certificate(&owner.identity, phone, "Phone", 1),
        );
    })
    .unwrap();
    assert_eq!(put_identity(&http, &token, &added).await.status, 204);
    let served = served_document(&http, "owner").await;
    assert_eq!(served.revoked.len(), 75);
    assert!(served.device(&phone).is_ok());
}

#[tokio::test]
async fn the_home_stores_its_identity_document_one_version_at_a_time() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let token = made.body["token"].as_str().unwrap().to_string();
    let address = format!("owner@{DOMAIN}");
    let phone = SigningKey::generate().public();

    let second = document_listing(&owner, &address, 2, &[phone], &owner.recovery);
    assert_eq!(put_identity(&http, &token, &second).await.status, 204);
    let served = served_document(&http, "owner").await;
    assert_eq!(served.version, 2);
    assert!(served.device(&phone).is_ok(), "the new device is listed");

    // Another device that also made a version 2 gets the stored one back,
    // to apply its change to.
    let tablet = SigningKey::generate().public();
    let rival = document_listing(&owner, &address, 2, &[tablet], &owner.recovery);
    let stale = put_identity(&http, &token, &rival).await;
    assert_eq!((stale.status, stale.code()), (409, "STALE_HEAD"));
    let current = pb::Signed::decode(
        B64.decode(stale.body["current"].as_str().unwrap())
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    assert_eq!(current, second);
    // Skipping a version is refused the same way.
    let skipped = document_listing(&owner, &address, 4, &[tablet], &owner.recovery);
    assert_eq!(put_identity(&http, &token, &skipped).await.status, 409);

    // Nothing but this identity's own next document, keeping its recovery
    // key and address, is stored.
    let stranger = Person::new();
    let foreign = document_listing(&stranger, &address, 3, &[], &stranger.recovery);
    let refused = put_identity(&http, &token, &foreign).await;
    assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));
    let new_recovery = document_listing(&owner, &address, 3, &[], &RecoveryKey::generate());
    let refused = put_identity(&http, &token, &new_recovery).await;
    assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));
    let renamed = document_listing(&owner, &format!("other@{DOMAIN}"), 3, &[], &owner.recovery);
    let refused = put_identity(&http, &token, &renamed).await;
    assert_eq!(
        (refused.status, refused.code()),
        (400, "MALFORMED"),
        "{refused:?}"
    );
    // Nor one without another device, which a renewal alone takes off.
    let without = document_listing(&owner, &address, 3, &[], &owner.recovery);
    let refused = put_identity(&http, &token, &without).await;
    assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));
    let third = document_listing(&owner, &address, 3, &[phone, tablet], &owner.recovery);
    assert_eq!(put_identity(&http, "AAAA", &third).await.status, 401);

    assert_eq!(served_document(&http, "owner").await.version, 2);
    assert_eq!(put_identity(&http, &token, &third).await.status, 204);
    assert_eq!(served_document(&http, "owner").await.version, 3);

    // A move to another server is stored, so this server serves it to
    // whoever looks the account up here.
    assert_eq!(prove(&http, &token, &owner.device).await, 204);
    let moved = document_listing(
        &owner,
        "owner@elsewhere.example",
        4,
        &[phone, tablet],
        &owner.recovery,
    );
    assert_eq!(put_identity(&http, &token, &moved).await.status, 403);
    let allowed = signin::allow_move(&http, &token, "owner", "pw", "elsewhere.example").await;
    assert_eq!(allowed, 204);
    assert_eq!(put_identity(&http, &token, &moved).await.status, 204);
    let served = served_document(&http, "owner").await;
    assert_eq!(
        (served.version, served.address.to_string()),
        (4, "owner@elsewhere.example".to_string())
    );
}

#[tokio::test]
async fn a_session_names_the_device_that_signed_in() {
    let (server, _, _admin) = founded_with_invite(b"x", 0).await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, invite_admission(b"x")).await;
    let laptop = made.body["token"].as_str().unwrap().to_string();
    let phone = SigningKey::generate().public();
    let named =
        password_login_naming(&http, "owner", "pw", Some(B64.encode(phone.as_bytes()))).await;
    let phone_token = named.body["token"].as_str().unwrap().to_string();
    let unnamed = password_login(&http, "owner", "pw").await.body["token"]
        .as_str()
        .unwrap()
        .to_string();
    let device_of = |token: String| {
        let pool = server.pool.clone();
        async move {
            let hash = <sha2::Sha256 as sha2::Digest>::digest(B64.decode(&token).unwrap());
            sqlx::query_scalar::<_, Option<Vec<u8>>>(
                "SELECT device_key FROM account_sessions WHERE token_hash = $1",
            )
            .bind(hash.as_slice())
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    // Registration names the device its document lists.
    assert_eq!(
        device_of(laptop).await,
        Some(owner.device.public().to_vec())
    );
    assert_eq!(device_of(phone_token).await, Some(phone.to_vec()));
    assert_eq!(device_of(unnamed).await, None);
    let malformed = password_login_naming(&http, "owner", "pw", Some("AAAA".into())).await;
    assert_eq!(malformed.status, 400);
}

#[tokio::test]
async fn a_removed_device_s_open_connection_is_closed() {
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    let (server, _, _admin) = founded_with_invite(b"x", 0).await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, invite_admission(b"x")).await;
    let laptop_token = made.body["token"].as_str().unwrap().to_string();
    let phone = SigningKey::generate().public();
    let phone_token =
        password_login_naming(&http, "owner", "pw", Some(B64.encode(phone.as_bytes())))
            .await
            .body["token"]
            .as_str()
            .unwrap()
            .to_string();
    let address = format!("owner@{DOMAIN}");
    let listing = document_listing(&owner, &address, 2, &[phone], &owner.recovery);
    assert_eq!(
        put_identity(&http, &laptop_token, &listing).await.status,
        204
    );
    // The laptop (the owner's device) has the gateway open.
    let (mut laptop, ready) = Client::login_with(&server, &owner, listing.clone()).await;
    ready.unwrap();
    // The phone removes it.
    let off = [owner.device.public()];
    let by = By::Password("owner", "pw");
    let removed = taking_off(&http, &phone_token, &owner, &off, by).await;
    assert_eq!(removed.status, 204, "{:?}", removed.body);
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match laptop.socket.next().await {
                Some(Ok(WsMessage::Binary(_) | WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
                other => break other,
            }
        }
    })
    .await
    .expect("the removed device's socket is closed within 5 s");
    assert!(
        matches!(&closed, Some(Ok(WsMessage::Close(Some(f)))) if f.code == CloseCode::Policy),
        "expected the removed device's socket closed, got {closed:?}"
    );
}

#[tokio::test]
async fn refusals_say_when_to_try_again_and_keep_the_error_form() {
    let server = server().await;
    let http = reqwest::Client::new();
    // A body of the wrong shape: the usual error body, not parser text.
    let wrong = http
        .post(format!(
            "http://{}/v1/account/password/login/start",
            server.addr
        ))
        .header("content-type", "application/json")
        .body(r#"{"name":1}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), 422);
    let body: Value = wrong.json().await.unwrap();
    assert_eq!(body["code"], "MALFORMED", "{body}");
    assert!(!body["reference"].as_str().unwrap().is_empty());
    // Past the limit, the answer says how long to wait, in its header as
    // in its words.
    for _ in 0..100 {
        let r = http
            .post(format!(
                "http://{}/v1/account/recovery/login/start",
                server.addr
            ))
            .json(&json!({ "name": "ada" }))
            .send()
            .await
            .unwrap();
        if r.status() == 429 {
            let wait: u64 = r.headers()["retry-after"]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            let body: Value = r.json().await.unwrap();
            assert!(wait >= 1, "Retry-After {wait}");
            assert!(
                body["message"]
                    .as_str()
                    .unwrap()
                    .contains(&moose_core::wait::after(wait)),
                "{body}"
            );
            return;
        }
    }
    panic!("no request was limited");
}

#[tokio::test]
async fn a_removal_ends_sessions_for_devices_the_document_does_not_list() {
    let (server, _, _admin) = founded_with_invite(b"x", 0).await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, invite_admission(b"x")).await;
    let laptop = made.body["token"].as_str().unwrap().to_string();
    let address = format!("owner@{DOMAIN}");
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    let phone_key = SigningKey::generate();
    let phone = phone_key.public();
    let phone_token =
        password_login_naming(&http, "owner", "pw", Some(B64.encode(phone.as_bytes())))
            .await
            .body["token"]
            .as_str()
            .unwrap()
            .to_string();
    let listing = document_listing(&owner, &address, 2, &[phone], &owner.recovery);
    assert_eq!(put_identity(&http, &laptop, &listing).await.status, 204);
    assert_eq!(prove(&http, &phone_token, &phone_key).await, 204);
    let me = |token: String| {
        let http = &http;
        async move { http.get_as("/v1/account/me", &token).await.status }
    };
    // The phone (or whoever took its token) links a device of its own.
    let new = SigningKey::generate().public();
    let minted = signin::links(&http, &phone_token, &phone_key, &new).await;
    assert_eq!(minted.status, 200, "{:?}", minted.body);
    let minted = minted.body["token"].as_str().unwrap().to_string();
    assert_eq!(me(minted.clone()).await, 200);

    let by = By::Password("owner", "pw");
    let removed = taking_off(&http, &laptop, &owner, &[phone], by).await;
    assert_eq!(removed.status, 204, "{:?}", removed.body);
    assert_eq!(me(phone_token).await, 401);
    assert_eq!(me(minted).await, 401, "a session it made ends with it");
    assert_eq!(me(laptop.clone()).await, 200);
    // And no session is made for a removed device, nor for one the
    // document lists (which would outlive the asker's removal).
    let refused = signin::links(&http, &laptop, &owner.device, &phone).await;
    assert_eq!(refused.status, 400, "{:?}", refused.body);
    let own = owner.device.public();
    let refused = signin::links(&http, &laptop, &owner.device, &own).await;
    assert_eq!(refused.status, 400, "{:?}", refused.body);
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn token_of(reply: &HttpReply) -> String {
    reply.body["token"].as_str().unwrap().to_string()
}

/// The vault's version, and what its pieces stand for (`piece`).
async fn vault_of(http: &Http, token: &str) -> (i64, Vec<String>) {
    let listed = http.get_as("/v1/account/vault", token).await;
    assert_eq!(listed.status, 200, "{:?}", listed.body);
    let pieces = listed.body["pieces"].as_array().unwrap().iter();
    let mut held: Vec<_> = pieces
        .map(|piece| {
            let sealed = B64.decode(piece["sealed"].as_str().unwrap()).unwrap();
            let what = String::from_utf8(sealed).unwrap();
            what.trim_end_matches('\0').to_string()
        })
        .collect();
    held.sort();
    (listed.body["version"].as_i64().unwrap(), held)
}

/// Waits until `waiting` connections to this test's database wait on a
/// lock, so a test knows each side has reached the lock it holds for them.
async fn until_waiting(server: &TestServer, waiting: i64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let now: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity
             WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap();
        if now >= waiting {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{now} of {waiting} waiting on a lock after 10 s"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Every session of `name`.
async fn sessions_of(server: &TestServer, name: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM account_sessions WHERE name = $1")
        .bind(name)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// Starts a password sign-in, returning the start's reply and what the
/// device needs to finish it.
async fn password_login_begun(
    http: &Http,
    name: &str,
    password: &str,
) -> (HttpReply, ClientLogin<Suite>) {
    let client = ClientLogin::<Suite>::start(&mut rand_core::OsRng, password.as_bytes()).unwrap();
    let started = http
        .post(
            "/v1/account/password/login/start",
            json!({ "name": name, "request": B64.encode(client.message.serialize()) }),
        )
        .await;
    assert_eq!(started.status, 200, "{:?}", started.body);
    (started, client.state)
}

async fn password_login_ended(
    http: &Http,
    started: &HttpReply,
    state: ClientLogin<Suite>,
    password: &str,
) -> HttpReply {
    let response = CredentialResponse::<Suite>::deserialize(
        &B64.decode(started.body["response"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    let finished = state
        .finish(
            &mut rand_core::OsRng,
            password.as_bytes(),
            response,
            ClientLoginFinishParameters::default(),
        )
        .unwrap();
    http.post(
        "/v1/account/password/login/finish",
        json!({
            "ceremony": started.body["ceremony"],
            "finalization": B64.encode(finished.message.serialize()),
        }),
    )
    .await
}

// -- Moving home ----------------------------------------------------------

/// A founded server whose community `member` joined by its invite
/// "welcome", with their first document naming someone@home.example.
async fn community_with(member: &Person) -> TestServer {
    let (server, _owner, _client) = founded_with_invite(b"welcome", 0).await;
    let (mut client, _) = Client::login(&server, member).await;
    let entry = client
        .entry(member.signer(), join(member, b"welcome"))
        .await;
    client.submit(entry).await.unwrap();
    server
}

/// Registration's admission for a move: `signer`'s move proof for `name`
/// here at `time`, carrying `current` as the identity's document.
fn move_proof(signer: &Person, current: &pb::Signed, name: &str, time: u64) -> Value {
    let signature = moose_core::account::sign_move_proof(
        &signer.identity,
        &moose_core::address::Host::parse(DOMAIN).unwrap(),
        name,
        time,
    );
    json!({ "member_proof": {
        "document": B64.encode(current.encode_to_vec()),
        "signature": B64.encode(signature),
        "time": time,
    }})
}

/// The account a move sends: `document`, and a vault of one piece, for
/// `what`.
fn moved_account(document: &pb::Signed, what: &str) -> Value {
    json!({
        "identity_document": B64.encode(document.encode_to_vec()),
        "vault": [piece(what)],
    })
}

#[tokio::test]
async fn a_member_makes_this_server_its_home_by_proof_of_membership() {
    let alice = Person::new();
    let server = community_with(&alice).await;
    let http = Http::new(&server);
    let current = alice.document(1, vec![]);
    let next = document_listing(&alice, &format!("alice@{DOMAIN}"), 2, &[], &alice.recovery);

    let made = password_register_with(
        &http,
        "alice",
        "pw",
        move_proof(&alice, &current, "alice", now()),
        moved_account(&next, "the vault"),
    )
    .await;
    assert_eq!(made.status, 200, "{made:?}");
    let token = made.body["token"].as_str().unwrap();
    assert_eq!(
        http.get_as("/v1/account/me", token).await.body["name"],
        "alice"
    );
    let served = served_document(&http, "alice").await;
    assert_eq!((served.version, served.identity_key), (2, alice.id()));
    assert_eq!(password_login(&http, "alice", "pw").await.status, 200);
}

/// An account the server lost, made again from a device that isn't the first
/// its document lists.
#[tokio::test]
async fn an_account_s_first_session_names_the_listed_device_that_made_it() {
    let phone = SigningKey::generate();
    let tablet = SigningKey::generate();
    // Apps that don't say which device it is have just added it, as the last.
    for (says, named) in [(Some(&phone), &phone), (None, &tablet)] {
        let alice = Person::new();
        let server = community_with(&alice).await;
        let http = Http::new(&server);
        let current = alice.document(1, vec![]);
        let next = document_listing(
            &alice,
            &format!("alice@{DOMAIN}"),
            2,
            &[phone.public(), tablet.public()],
            &alice.recovery,
        );
        let make = |device: Option<&SigningKey>| {
            let mut account = moved_account(&next, "the vault");
            if let Some(device) = device {
                account["device_key"] = json!(B64.encode(device.public().as_bytes()));
            }
            password_register_with(
                &http,
                "alice",
                "pw",
                move_proof(&alice, &current, "alice", now()),
                account,
            )
        };

        let unlisted = make(Some(&SigningKey::generate())).await;
        assert_eq!(unlisted.status, 400, "{unlisted:?}");
        let made = make(says).await;
        assert_eq!(made.status, 200, "{made:?}");
        let session: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT device_key FROM account_sessions WHERE name = 'alice'")
                .fetch_one(&server.pool)
                .await
                .unwrap();
        assert_eq!(session, Some(named.public().to_vec()));
    }
}

#[tokio::test]
async fn a_move_proof_is_refused_unless_a_member_signed_it_for_this_name_just_now() {
    let alice = Person::new();
    let server = community_with(&alice).await;
    let http = Http::new(&server);
    let bob = Person::new();
    let current = alice.document(1, vec![]);
    let bobs = bob.document(1, vec![]);
    // Each is signed as it is sent: a slow run must not age it.
    let cases = [
        ("a non-member", &bob, &bobs, "alice", 0),
        ("another identity's signature", &bob, &current, "alice", 0),
        ("another name", &alice, &current, "alicia", 0),
        ("over 5 minutes old", &alice, &current, "alice", -301),
        ("over 5 minutes ahead", &alice, &current, "alice", 330),
    ];
    for (case, signer, document, name, off) in cases {
        let admission = move_proof(signer, document, name, now().saturating_add_signed(off));
        let refused = password_register_start(&http, "alice", "pw", admission).await;
        let refused = refused.err().unwrap_or_else(|| panic!("{case}: started"));
        assert_eq!(
            (refused.status, refused.code()),
            (403, "NOT_PERMITTED"),
            "{case}"
        );
    }

    // A proof made under 5 minutes ago starts; a finish whose
    // document is another identity's makes nothing.
    let (started, state) = password_register_start(
        &http,
        "alice",
        "pw",
        move_proof(&alice, &current, "alice", now() - 270),
    )
    .await
    .unwrap();
    let foreign = document_listing(&bob, &format!("alice@{DOMAIN}"), 2, &[], &bob.recovery);
    let refused =
        password_register_finish(&http, "pw", started, state, moved_account(&foreign, "k")).await;
    assert_eq!(
        (refused.status, refused.code()),
        (400, "MALFORMED"),
        "{refused:?}"
    );
    // Nor does one whose version is ahead of what changes lead to.
    let proof = move_proof(&alice, &current, "alice", now());
    let (started, state) = password_register_start(&http, "alice", "pw", proof)
        .await
        .unwrap();
    let address = format!("alice@{DOMAIN}");
    let leaping = (now() + 3_600) * 1_000;
    let leaping = document_listing(&alice, &address, leaping, &[], &alice.recovery);
    let refused =
        password_register_finish(&http, "pw", started, state, moved_account(&leaping, "k")).await;
    assert_eq!(refused.status, 400, "{refused:?}");
    assert!(
        refused.body.to_string().contains("clock may be wrong"),
        "{refused:?}"
    );
    let missing = http
        .client
        .get(format!("{}/.well-known/moose/id/alice", http.base))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status().as_u16(), 404);
}

#[tokio::test]
async fn a_move_proof_at_the_identity_s_current_home_is_refused() {
    let alice = Person::new();
    let server = community_with(&alice).await;
    let http = Http::new(&server);
    let first = alice.document(1, vec![]);
    let here = document_listing(&alice, &format!("alice@{DOMAIN}"), 2, &[], &alice.recovery);
    let made = password_register_with(
        &http,
        "alice",
        "pw",
        move_proof(&alice, &first, "alice", now()),
        moved_account(&here, "the vault"),
    )
    .await;
    assert_eq!(made.status, 200, "{made:?}");

    // Whatever document the proof carries (the one naming this server, an
    // older one, or one the identity key signs naming another server), and
    // even once the gateway stores such a document from a sign-in, the
    // identity key alone replaces nothing here.
    let away = document_listing(&alice, "alice@elsewhere.example", 3, &[], &alice.recovery);
    signin::move_let(&server, "alice", &alice.device, "elsewhere.example").await;
    let (_, signed_in) = Client::login_with(&server, &alice, away.clone()).await;
    signed_in.unwrap();
    assert_eq!(
        served_document(&http, "alice").await.address.to_string(),
        "alice@elsewhere.example"
    );
    for current in [&here, &first, &away] {
        for name in ["alice", "alicia"] {
            let refused = password_register_start(
                &http,
                name,
                "new",
                move_proof(&alice, current, name, now()),
            )
            .await
            .err()
            .unwrap_or_else(|| panic!("started"));
            assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));
            assert_eq!(
                refused.body["message"],
                "You already have an account here. Sign in to it instead."
            );
        }
    }
    assert_eq!(password_login(&http, "alice", "pw").await.status, 200);
}

#[tokio::test]
async fn a_move_back_after_a_key_change_replaces_the_retired_key_s_account_in_one_transaction() {
    // Under its own old name, and under a new one after two changes.
    for (name, changes) in [("alice", 1), ("anna", 2)] {
        move_back_after_a_key_change(name, changes).await;
    }
}

/// `person` changes keys at a home elsewhere; the community's log here
/// takes the change, signed by their recovery key. Returns the person under
/// the new key, and its first document.
async fn change_keys_elsewhere(server: &TestServer, person: &Person) -> (Person, pb::Signed) {
    let renewed = Person {
        identity: SigningKey::generate(),
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&person.recovery.to_display()).unwrap(),
    };
    let away = document_listing(
        &renewed,
        "alice@elsewhere.example",
        1,
        &[],
        &renewed.recovery,
    );
    let rotate = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(moose_core::identity::sign_rotation(
            &person.recovery,
            person.id(),
            renewed.id(),
            now(),
        )),
        new_document: Some(away.clone()),
    });
    let (mut client, _) = Client::login_with(server, &renewed, away.clone()).await;
    let entry = client.entry(renewed.signer(), rotate).await;
    client.submit(entry).await.unwrap();
    (renewed, away)
}

#[tokio::test]
async fn a_move_after_a_key_change_leaves_an_account_still_at_home_here_as_it_is() {
    let alice = Person::new();
    let server = community_with(&alice).await;
    let http = Http::new(&server);
    let here = document_listing(&alice, &format!("alice@{DOMAIN}"), 2, &[], &alice.recovery);
    let made = password_register_with(
        &http,
        "alice",
        "old",
        move_proof(&alice, &alice.document(1, vec![]), "alice", now()),
        moved_account(&here, "the old vault"),
    )
    .await;
    let token = made.body["token"].as_str().unwrap().to_string();

    // Nothing the account's own key signed says it moved away, so the new
    // key gets neither its name nor anything it holds.
    let (renewed, away) = change_keys_elsewhere(&server, &alice).await;
    let refused = password_register_start(
        &http,
        "alice",
        "new",
        move_proof(&renewed, &away, "alice", now()),
    )
    .await
    .expect_err("refused");
    assert_eq!((refused.status, refused.code()), (409, "ENTRY_REFUSED"));

    // Whoever really moved gets in under another name, with an account of
    // its own.
    let back = document_listing(
        &renewed,
        &format!("anna@{DOMAIN}"),
        2,
        &[],
        &renewed.recovery,
    );
    let moved = password_register_with(
        &http,
        "anna",
        "new",
        move_proof(&renewed, &away, "anna", now()),
        moved_account(&back, "the new vault"),
    )
    .await;
    assert_eq!(moved.status, 200, "{moved:?}");
    let new_token = moved.body["token"].as_str().unwrap();
    assert_eq!(vault_of(&http, new_token).await.1, ["the new vault"]);

    assert_eq!(vault_of(&http, &token).await.1, ["the old vault"]);
    assert_eq!(password_login(&http, "alice", "old").await.status, 200);
    assert_eq!(
        served_document(&http, "alice").await.identity_key,
        alice.id()
    );

    // Changing keys again makes no third account.
    let (again, away) = change_keys_elsewhere(&server, &renewed).await;
    let refused = password_register_start(
        &http,
        "annie",
        "new",
        move_proof(&again, &away, "annie", now()),
    )
    .await
    .expect_err("refused");
    assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));
}

#[tokio::test]
async fn a_sign_in_is_checked_against_a_document_stored_while_it_ran() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let address = format!("owner@{DOMAIN}");
    let first = owner.document_at(&address, 1);
    let new_recovery = RecoveryKey::generate();
    let changed = moose_core::identity::change_recovery(
        &owner.identity,
        &first,
        &owner.recovery,
        &new_recovery,
        now(),
    )
    .unwrap();

    // A change of recovery key is being stored, seen by nobody yet, when a
    // newer document with the old recovery key signs in and waits behind it.
    let mut storing = server.pool.begin().await.unwrap();
    sqlx::query(
        "UPDATE identities SET document = $2, version = 2, recovery_key = $3 WHERE identity_key = $1",
    )
    .bind(owner.id().to_vec())
    .bind(changed.encode_to_vec())
    .bind(new_recovery.public().sign_key)
    .execute(&mut *storing)
    .await
    .unwrap();
    let newer = document_listing(&owner, &address, 9, &[], &owner.recovery);
    let signing_in = Client::login_with(&server, &owner, newer);
    let (_, (_, signed_in)) = tokio::join!(
        async {
            until_waiting(&server, 1).await;
            storing.commit().await.unwrap();
        },
        signing_in
    );
    assert_eq!(
        signed_in.map_err(|e| code(&e)).unwrap_err(),
        ErrorCode::BadSignature
    );
    let served = served_document(&http, "owner").await;
    assert_eq!(
        (served.version, served.recovery.sign_key.to_vec()),
        (2, new_recovery.public().sign_key)
    );
}

#[tokio::test]
async fn a_member_without_an_account_signs_in_by_the_recovery_key_they_joined_with() {
    let (server, _owner, _client) = founded_with_invite(b"welcome", 0).await;
    let alice = Person::new();
    // Signing in before joining stores a document naming another recovery
    // key than the one the community's log then holds.
    let before = document_listing(&alice, "alice@elsewhere.example", 1, &[], &alice.recovery);
    let (mut client, signed_in) = Client::login_with(&server, &alice, before).await;
    signed_in.unwrap();
    let joined = Person {
        identity: SigningKey::from_seed(&alice.identity.to_seed()),
        device: SigningKey::from_seed(&alice.device.to_seed()),
        recovery: RecoveryKey::generate(),
    };
    let entry = client
        .entry(joined.signer(), join(&joined, b"welcome"))
        .await;
    client.submit(entry).await.unwrap();

    let newer = document_listing(&joined, "alice@elsewhere.example", 9, &[], &joined.recovery);
    let (_, signed_in) = Client::login_with(&server, &joined, newer).await;
    signed_in.unwrap();
}

#[tokio::test]
async fn an_account_answers_only_to_the_recovery_key_its_own_document_names() {
    let (server, _owner, _client) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    let alice = Person::new();
    let made = password_register(&http, "alice", "old", &alice, invite_admission(b"welcome")).await;
    assert_eq!(made.status, 200, "{made:?}");
    let away = document_listing(&alice, "alice@elsewhere.example", 3, &[], &alice.recovery);
    let (mut client, signed_in) = Client::login_with(&server, &alice, away.clone()).await;
    signed_in.unwrap();

    // Joined under the account's identity key, with a document naming
    // another recovery key.
    let other = Person {
        identity: SigningKey::from_seed(&alice.identity.to_seed()),
        device: SigningKey::from_seed(&alice.device.to_seed()),
        recovery: RecoveryKey::generate(),
    };
    let entry = client.entry(other.signer(), join(&other, b"welcome")).await;
    client.submit(entry).await.unwrap();

    // That recovery key doesn't become the account's by signing in, and
    // the account's own devices still sign in.
    let named = document_listing(&other, "alice@elsewhere.example", 9, &[], &other.recovery);
    let (_, signed_in) = Client::login_with(&server, &other, named).await;
    assert_eq!(
        signed_in.map_err(|e| code(&e)).unwrap_err(),
        ErrorCode::BadSignature
    );
    assert_eq!(
        served_document(&http, "alice").await.recovery.sign_key,
        moose_core::identity::verify_document(&away)
            .unwrap()
            .recovery
            .sign_key
    );
    let (_, signed_in) = Client::login_with(&server, &alice, away.clone()).await;
    signed_in.unwrap();

    // Nor does a key change it signs move the account.
    let (renewed, theirs) = change_keys_elsewhere(&server, &other).await;
    let moved = async |name: &str| {
        let address = format!("{name}@{DOMAIN}");
        let document = document_listing(&renewed, &address, 2, &[], &renewed.recovery);
        password_register_with(
            &http,
            name,
            "new",
            move_proof(&renewed, &theirs, name, now()),
            moved_account(&document, "the new vault"),
        )
        .await
    };
    let refused = moved("alice").await;
    assert_eq!(
        (refused.status, refused.code()),
        (409, "ENTRY_REFUSED"),
        "{refused:?}"
    );
    let beside = moved("anna").await;
    assert_eq!(beside.status, 200, "{beside:?}");
    assert_eq!(password_login(&http, "alice", "old").await.status, 200);
    assert_eq!(
        served_document(&http, "alice").await.identity_key,
        alice.id()
    );
    let (_, signed_in) = Client::login_with(&server, &alice, away).await;
    signed_in.unwrap();
}

#[tokio::test]
async fn an_account_takes_a_new_address_only_from_a_device_signed_in_to_it() {
    let (server, _owner, _client) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    let alice = Person::new();
    let here = format!("alice@{DOMAIN}");
    let made = password_register(&http, "alice", "pw", &alice, invite_admission(b"welcome")).await;
    assert_eq!(made.status, 200, "{made:?}");
    let (mut laptop, _) = Client::login_with(&server, &alice, alice.document_at(&here, 1)).await;
    let entry = laptop.entry(alice.signer(), join(&alice, b"welcome")).await;
    laptop.submit(entry).await.unwrap();
    // What the server serves as the account's address, and the version.
    let served = async || {
        let d = served_document(&http, "alice").await;
        (d.address.to_string(), d.version)
    };
    let naming = |address: &str, version: u64, more: &[PublicKey]| {
        document_listing(&alice, address, version, more, &alice.recovery)
    };

    // The identity key without any way in: a device it certifies itself.
    let other = Person {
        identity: SigningKey::from_seed(&alice.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&alice.recovery.to_display()).unwrap(),
    };
    let theirs = other.device.public();
    let elsewhere = "alice@elsewhere.example";
    let sign_in = async |document: pb::Signed| {
        let (client, signed_in) = Client::login_with(&server, &other, document).await;
        // It gets in as a device of the identity: only the address is kept.
        signed_in.unwrap();
        client
    };
    sign_in(naming(elsewhere, 2, &[theirs])).await;
    assert_eq!(served().await, (here.clone(), 1));
    // Nor once the stored document lists that device, at a sign-in or after.
    let mut client = sign_in(naming(&here, 3, &[theirs])).await;
    assert_eq!(served().await, (here.clone(), 3));
    let publish = |document: pb::Signed| {
        Request::PublishIdentity(pb::PublishIdentity {
            identity_document: Some(document),
        })
    };
    client
        .request(publish(naming(elsewhere, 4, &[theirs])))
        .await
        .unwrap();
    sign_in(naming(elsewhere, 5, &[theirs])).await;
    assert_eq!(served().await, (here.clone(), 3));

    // Nor from the account's own laptop, until its person showed a way in.
    laptop
        .request(publish(naming(elsewhere, 6, &[])))
        .await
        .unwrap();
    assert_eq!(served().await, (here.clone(), 3));
    signin::move_let(&server, "alice", &alice.device, "elsewhere.example").await;
    // It then tells of a move, but not of another name here.
    laptop
        .request(publish(naming(&format!("anna@{DOMAIN}"), 6, &[])))
        .await
        .unwrap();
    assert_eq!(served().await, (here.clone(), 3));
    laptop
        .request(publish(naming(elsewhere, 7, &[])))
        .await
        .unwrap();
    assert_eq!(served().await, (elsewhere.into(), 7));
    // What it named stays, whoever else names another.
    sign_in(naming("alice@third.example", 8, &[theirs])).await;
    assert_eq!(served().await, (elsewhere.into(), 7));
}

#[tokio::test]
async fn a_device_whose_sign_in_ended_or_that_was_removed_gives_no_new_address() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let here = format!("owner@{DOMAIN}");
    let away = |version| {
        document_listing(
            &owner,
            "owner@elsewhere.example",
            version,
            &[],
            &owner.recovery,
        )
    };
    // The session ends in `left` days, and was made `age` days ago.
    let set = async |left: i32, age: i32| {
        sqlx::query(
            "UPDATE account_sessions SET expires_at = now() + make_interval(days => $1),
                    created_at = now() - make_interval(days => $2)",
        )
        .bind(left)
        .bind(age)
        .execute(&server.pool)
        .await
        .unwrap();
    };
    let sign_in = async |document: pb::Signed| {
        let (_, signed_in) = Client::login_with(&server, &owner, document).await;
        signed_in.unwrap();
        served_document(&http, "owner").await.address.to_string()
    };

    set(-1, 31).await;
    assert_eq!(sign_in(away(2)).await, here);
    set(1, 91).await;
    assert_eq!(sign_in(away(3)).await, here);
    set(1, 1).await;

    // Removed by a document another device brought: its session is left,
    // and it lists itself again.
    let laptop = Person {
        identity: SigningKey::from_seed(&owner.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&owner.recovery.to_display()).unwrap(),
    };
    let removal = sign_document(
        &laptop.identity,
        &DocumentContent {
            recovery: laptop.recovery.public(),
            address: Address::parse(&here).unwrap(),
            display_name: "Someone".into(),
            devices: vec![issue_device_certificate(
                &laptop.identity,
                laptop.device.public(),
                "Laptop",
                1,
            )],
            revoked: vec![owner.device.public()],
            version: 4,
        },
    );
    let (_, signed_in) = Client::login_with(&server, &laptop, removal).await;
    signed_in.unwrap();
    assert_eq!(sign_in(away(5)).await, here);
}

/// What devices signed in to the account of `person` said of it, and of
/// `device`.
async fn word(
    http: &Http,
    person: &Person,
    device: &PublicKey,
) -> moose_server::account::AccountWord {
    let said = http
        .client
        .get(format!(
            "{}/.well-known/moose/word/{}/{}",
            http.base,
            B64.encode(person.id().to_vec()),
            B64.encode(device.to_vec()),
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(said.headers()["access-control-allow-origin"], "*");
    said.json().await.unwrap()
}

/// Shows the home that `token`'s session holds the key of `device`.
async fn prove(http: &Http, token: &str, device: &SigningKey) -> u16 {
    prove_by(http, token, device, DOMAIN, token).await
}

/// As [`prove`], with a signature for the session of `signed` at `domain`.
async fn prove_by(
    http: &Http,
    token: &str,
    device: &SigningKey,
    domain: &str,
    signed: &str,
) -> u16 {
    let signature = moose_core::account::sign_session_proof(
        device,
        &moose_core::address::Host::parse(domain).unwrap(),
        &B64.decode(signed).unwrap(),
    );
    let body = json!({ "signature": B64.encode(signature) });
    http.put_as("/v1/account/session/proof", token, body)
        .await
        .status
}

/// A sign-in names its device's key, which is public: what it takes off
/// deletes what it kept only once the sign-in signed with that key, for its
/// own session here. One that names no listed device takes nothing off.
#[tokio::test]
async fn only_a_listed_device_that_showed_its_key_has_another_delete() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    let (phone, tablet) = (SigningKey::generate(), SigningKey::generate());
    let sign_in = async |device: Option<&SigningKey>| {
        let device = device.map(|d| B64.encode(d.public().to_vec()));
        token_of(&password_login_naming(&http, "owner", "pw", device).await)
    };
    let listing = document_listing(
        &owner,
        &format!("owner@{DOMAIN}"),
        2,
        &[phone.public(), tablet.public()],
        &owner.recovery,
    );
    assert_eq!(put_identity(&http, &laptop, &listing).await.status, 204);
    let target = owner.device.public();
    let take_off = async |token: &str, device: &PublicKey| {
        let by = By::Password("owner", "pw");
        taking_off(&http, token, &owner, &[*device], by)
            .await
            .status
    };

    let nameless = sign_in(None).await;
    assert_eq!(take_off(&nameless, &target).await, 400);
    assert_eq!(prove(&http, &nameless, &phone).await, 400);
    // The phone's key named, and not held.
    let claimed = sign_in(Some(&phone)).await;
    let stranger = SigningKey::generate();
    let theirs = sign_in(Some(&stranger)).await;
    assert_eq!(prove(&http, &claimed, &stranger).await, 400);
    // Signed by the phone, for another session of its own or another server.
    let phones = sign_in(Some(&phone)).await;
    let other = prove_by(&http, &claimed, &phone, DOMAIN, &phones).await;
    assert_eq!(other, 400);
    let elsewhere = prove_by(&http, &claimed, &phone, "other.example", &claimed).await;
    assert_eq!(elsewhere, 400);
    // Its own key held, which the account doesn't list.
    assert_eq!(prove(&http, &theirs, &stranger).await, 204);
    assert_eq!(take_off(&theirs, &target).await, 400);
    // One key held, then another named.
    assert_eq!(prove(&http, &phones, &phone).await, 204);
    let name = async |device: &SigningKey| {
        let body = json!({ "device_key": B64.encode(device.public().to_vec()) });
        let reply = http.put_as("/v1/account/session", &phones, body).await;
        (reply.status, reply.body["proved"].clone())
    };
    assert_eq!(name(&phone).await, (200, json!(true)));
    assert_eq!(name(&tablet).await.0, 400);
    assert!(!word(&http, &owner, &target).await.removed);

    // The person's laptop takes off one device before it showed its key, and
    // one after.
    assert_eq!(take_off(&laptop, &tablet.public()).await, 204);
    assert!(!word(&http, &owner, &tablet.public()).await.removed);
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    assert_eq!(take_off(&laptop, &phone.public()).await, 204);
    assert!(word(&http, &owner, &phone.public()).await.removed);
}

/// An account named owner, and devices signed in to it that showed their
/// keys.
struct Devices<'a> {
    http: &'a Http,
    owner: Person,
}

impl Devices<'_> {
    /// Its document at `version`, listing the owner's own device and `more`.
    fn listing(&self, version: u64, more: &[&SigningKey]) -> pb::Signed {
        let more: Vec<_> = more.iter().map(|d| d.public()).collect();
        let here = format!("owner@{DOMAIN}");
        document_listing(&self.owner, &here, version, &more, &self.owner.recovery)
    }

    /// Signs `device` in with the password alone.
    async fn sign_in(&self, device: &SigningKey) -> String {
        let key = Some(B64.encode(device.public().to_vec()));
        let token = token_of(&password_login_naming(self.http, "owner", "pw", key).await);
        assert_eq!(prove(self.http, &token, device).await, 204);
        token
    }

    /// Whether taking `target` off tells it to delete what it kept, by the
    /// word it reads itself.
    async fn removal_erases(&self, token: &str, target: &SigningKey) -> bool {
        let by = By::Password("owner", "pw");
        let reply = taking_off(self.http, token, &self.owner, &[target.public()], by).await;
        assert_eq!(reply.status, 204, "{:?}", reply.body);
        word(self.http, &self.owner, &target.public()).await.removed
    }

    async fn put(&self, token: &str, document: &pb::Signed) {
        let reply = put_identity(self.http, token, document).await;
        assert_eq!(reply.status, 204, "{:?}", reply.body);
    }

    async fn moves(&self, token: &str) -> u16 {
        let to = "elsewhere.example";
        let allowed = signin::allow_move(self.http, token, "owner", "pw", to).await;
        if allowed != 204 {
            return allowed;
        }
        let body = json!({ "address": "owner@elsewhere.example", "version": 50 });
        let reply = self.http.put_as("/v1/account/move", token, body).await;
        reply.status
    }
}

/// Whoever learns the password can list a device of their own. It signs the
/// person's devices out and has none of them delete anything, also once it
/// took one off the account and listed it again; theirs may erase it.
#[tokio::test]
async fn a_device_listed_later_signs_an_earlier_one_out_and_erases_nothing_there() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    let account = Devices { http: &http, owner };
    let laptop_key = &account.owner.device;
    let thief_key = SigningKey::generate();
    let thief = account.sign_in(&thief_key).await;
    account
        .put(&thief, &account.listing(2, &[&thief_key]))
        .await;

    assert!(!account.removal_erases(&thief, laptop_key).await);
    assert_eq!(http.get_as("/v1/account/me", &laptop).await.status, 401);
    account
        .put(&thief, &account.listing(4, &[&thief_key]))
        .await;
    assert!(!account.removal_erases(&thief, laptop_key).await);
    account
        .put(&thief, &account.listing(6, &[&thief_key]))
        .await;

    let laptop = account.sign_in(laptop_key).await;
    assert!(account.removal_erases(&laptop, &thief_key).await);
    // It is listed no more, and takes nothing off.
    let again = account.sign_in(&thief_key).await;
    let off = [laptop_key.public()];
    let by = By::Password("owner", "pw");
    let refused = taking_off(&http, &again, &account.owner, &off, by).await;
    assert_eq!(refused.status, 400, "{:?}", refused.body);
}

/// Without its share a device with remote wipe on can't open what it keeps,
/// so the share goes only by the rule for erasing.
#[tokio::test]
async fn a_later_device_leaves_an_earlier_one_its_remote_wipe_share() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    let account = Devices { http: &http, owner };
    let laptop_key = &account.owner.device;
    let lock = async |token: &str, id| {
        let body = lock_put(id, &[7], None);
        http.put_as("/v1/account/device-lock", token, body)
            .await
            .status
    };
    assert_eq!(lock(&laptop, 1).await, 204);
    let thief_key = SigningKey::generate();
    let thief = account.sign_in(&thief_key).await;
    account
        .put(&thief, &account.listing(2, &[&thief_key]))
        .await;
    assert!(!account.removal_erases(&thief, laptop_key).await);
    assert_eq!(lock_open(&http, 1, 7).await.status, 200, "by the removal");
    // The share alone doesn't have the laptop count as signed in.
    let reply = http.get_as("/v1/account/devices", &thief).await;
    let known: moose_server::account::AccountDevices = serde_json::from_value(reply.body).unwrap();
    assert_eq!(known.signed_in, [B64.encode(thief_key.public().to_vec())]);
    // The laptop's key named, and not held.
    let named = Some(B64.encode(laptop_key.public().to_vec()));
    let claimed = token_of(&password_login_naming(&http, "owner", "pw", named).await);
    assert_eq!(lock(&claimed, 2).await, 403);
    assert_eq!(lock_open(&http, 1, 7).await.status, 200, "by another lock");
}

/// Whoever learns the password can sign in without end, naming a key of the
/// person's: that ends no session that showed it holds one.
#[tokio::test]
async fn sign_ins_that_only_name_a_device_end_no_session_that_showed_its_key() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    let key = owner.device.public().to_vec();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at, device_key)
         SELECT sha256(n::text::bytea), 'owner', now() + interval '1 year', $1
         FROM generate_series(1, 49) n",
    )
    .bind(&key)
    .execute(&server.pool)
    .await
    .unwrap();
    let named = Some(B64.encode(&key));
    token_of(&password_login_naming(&http, "owner", "pw", named).await);
    assert_eq!(sessions_of(&server, "owner").await, 50);
    assert_eq!(http.get_as("/v1/account/me", &laptop).await.status, 200);
}

/// Those an account had before the server kept the order they came in are
/// equals, and before any device added since, by whatever document.
#[tokio::test]
async fn devices_from_before_the_order_was_kept_erase_each_other_and_no_later_one_does() {
    for (asking, off, erases) in [
        ("tablet", "laptop", false),
        ("tablet", "phone", false),
        ("phone", "laptop", true),
        ("laptop", "phone", true),
    ] {
        let server = server().await;
        let http = Http::new(&server);
        let owner = Person::new();
        let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
        let laptop = token_of(&made);
        assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
        let account = Devices { http: &http, owner };
        let laptop_key = &account.owner.device;
        let (phone_key, tablet_key) = (SigningKey::generate(), SigningKey::generate());
        account
            .put(&laptop, &account.listing(2, &[&phone_key]))
            .await;
        sqlx::query("DELETE FROM listed_devices")
            .execute(&server.pool)
            .await
            .unwrap();
        // The next document comes by the gateway.
        let listed = account.listing(3, &[&phone_key, &tablet_key]);
        moose_server::identity::accept_document(
            &server.pool,
            &server.app.events,
            &listed,
            None,
            None,
        )
        .await
        .unwrap();
        let key = |name| match name {
            "laptop" => laptop_key,
            "phone" => &phone_key,
            _ => &tablet_key,
        };
        let asks = account.sign_in(key(asking)).await;
        let target = account.sign_in(key(off)).await;
        assert_eq!(account.removal_erases(&asks, key(off)).await, erases);
        assert_eq!(http.get_as("/v1/account/me", &target).await.status, 401);
    }
}

/// The first document stored after the update may come from the app itself.
#[tokio::test]
async fn a_device_added_first_after_the_order_was_kept_erases_none_from_before() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    sqlx::query("DELETE FROM listed_devices")
        .execute(&server.pool)
        .await
        .unwrap();
    let account = Devices { http: &http, owner };
    let added_key = SigningKey::generate();
    let added = account.sign_in(&added_key).await;
    account
        .put(&added, &account.listing(2, &[&added_key]))
        .await;
    assert!(!account.removal_erases(&added, &account.owner.device).await);
}

/// The account's devices follow it to another server and take that one's
/// word to delete what they keep, so it moves by the rule for that.
#[tokio::test]
async fn only_a_device_listed_before_the_others_moves_the_account_elsewhere() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    let account = Devices { http: &http, owner };
    let laptop_key = &account.owner.device;
    let password_only = token_of(&password_login_naming(&http, "owner", "pw", None).await);
    assert_eq!(account.moves(&password_only).await, 403);
    assert_eq!(account.moves(&laptop).await, 403);
    assert_eq!(prove(&http, &laptop, laptop_key).await, 204);
    assert_eq!(account.moves(&laptop).await, 204);

    let newer_key = SigningKey::generate();
    let newer = account.sign_in(&newer_key).await;
    account
        .put(&laptop, &account.listing(2, &[&newer_key]))
        .await;
    assert_eq!(account.moves(&newer).await, 403);
    // Nor by a document with another address, by whichever way it comes.
    let at = |address: &str, version| {
        let recovery = &account.owner.recovery;
        document_listing(
            &account.owner,
            address,
            version,
            &[newer_key.public()],
            recovery,
        )
    };
    let (here, there) = (format!("owner@{DOMAIN}"), "owner@elsewhere.example");
    let served = async || served_document(&http, "owner").await.address.to_string();
    let by_gateway = async |document: pb::Signed| {
        let newer = Person {
            identity: SigningKey::from_seed(&account.owner.identity.to_seed()),
            device: SigningKey::from_seed(&newer_key.to_seed()),
            recovery: RecoveryKey::parse(&account.owner.recovery.to_display()).unwrap(),
        };
        let (_, signed_in) = Client::login_with(&server, &newer, document).await;
        signed_in.unwrap();
    };
    for token in [&newer, &password_only] {
        let refused = put_identity(&http, token, &at(there, 3)).await;
        assert_eq!(refused.status, 403, "{:?}", refused.body);
    }
    // Nor to another name here, which is another account's.
    for token in [&newer, &password_only] {
        let body = json!({ "address": format!("other@{DOMAIN}"), "version": 50 });
        let refused = http.put_as("/v1/account/move", token, body).await;
        assert_eq!(refused.status, 400, "{:?}", refused.body);
    }
    by_gateway(at(there, 3)).await;
    assert_eq!(served().await, here);
    // The laptop's document moves it, and the newer device brings it back.
    account.put(&laptop, &at(there, 3)).await;
    assert_eq!(served().await, there);
    by_gateway(at(&here, 4)).await;
    assert_eq!(served().await, here);

    // The laptop taken off, it could be listed again after the move.
    assert!(!account.removal_erases(&newer, laptop_key).await);
    assert_eq!(account.moves(&newer).await, 403);

    // Signed out from its own page, it holds up no move.
    account
        .put(&newer, &account.listing(6, &[&newer_key]))
        .await;
    let laptop = account.sign_in(laptop_key).await;
    account
        .put(&laptop, &document_of_only(&account.owner, 7, &newer_key))
        .await;
    assert_eq!(account.moves(&newer).await, 204);
}

/// The owner's document at `version` that lists `device` alone and revokes
/// the owner's own.
fn document_of_only(owner: &Person, version: u64, device: &SigningKey) -> pb::Signed {
    sign_document(
        &owner.identity,
        &DocumentContent {
            recovery: owner.recovery.public(),
            address: Address::parse(&format!("owner@{DOMAIN}")).unwrap(),
            display_name: "Someone".into(),
            devices: vec![issue_device_certificate(
                &owner.identity,
                device.public(),
                "Phone",
                2,
            )],
            revoked: vec![owner.device.public()],
            version,
        },
    )
}

/// The account's devices take another address only on the word of one that
/// is signed in, the address of this home included.
#[tokio::test]
async fn only_a_signed_in_device_says_where_the_account_moved_or_stays() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let token = made.body["token"].as_str().unwrap();
    let (here, there) = (format!("owner@{DOMAIN}"), "owner@elsewhere.example");
    let at =
        |address: &str, version| document_listing(&owner, address, version, &[], &owner.recovery);
    let gateway = async |document: pb::Signed| {
        let (_, signed_in) = Client::login_with(&server, &owner, document).await;
        signed_in.unwrap();
    };
    let said = async || {
        let word = word(&http, &owner, &owner.device.public()).await;
        word.moved_to.map(|a| (a, word.version.unwrap()))
    };
    let say = async |token: &str, version: u64| {
        http.put_as(
            "/v1/account/move",
            token,
            json!({ "address": there, "version": version }),
        )
        .await
        .status
    };
    // Brought at the gateway, a version with this home's address is no word.
    gateway(at(&here, 2)).await;
    assert_eq!(said().await, None);
    assert_eq!(put_identity(&http, token, &at(&here, 3)).await.status, 204);
    assert_eq!(said().await, Some((here.clone(), 3)));
    gateway(at(&here, 9)).await;
    assert_eq!(said().await, Some((here.clone(), 3)));

    assert_eq!(say(&B64.encode([7; 32]), 10).await, 401);
    assert_eq!(prove(&http, token, &owner.device).await, 204);
    let allowed = signin::allow_move(&http, token, "owner", "pw", "elsewhere.example").await;
    assert_eq!(allowed, 204);
    assert_eq!(say(token, 10).await, 204);
    gateway(at(there, 10)).await;
    assert_eq!(said().await, Some((there.into(), 10)));
    // Taken back.
    assert_eq!(put_identity(&http, token, &at(&here, 11)).await.status, 204);
    assert_eq!(said().await, Some((here, 11)));
}

/// A device that was away while the community's log left it out learns
/// which document did, though its home didn't store that one.
#[tokio::test]
async fn a_refused_device_is_shown_the_document_that_leaves_it_out() {
    let (server, _owner, _client) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    let alice = Person::new();
    let here = format!("alice@{DOMAIN}");
    password_register(&http, "alice", "pw", &alice, invite_admission(b"welcome")).await;
    let other = Person {
        identity: SigningKey::from_seed(&alice.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&alice.recovery.to_display()).unwrap(),
    };
    let listing = document_listing(&alice, &here, 2, &[other.device.public()], &alice.recovery);
    let (mut client, _) = Client::login_with(&server, &other, listing.clone()).await;
    let joined = Change::Join(pb::Join {
        invite_code: b"welcome".to_vec(),
        identity_document: Some(listing.clone()),
        ..Default::default()
    });
    let entry = client.entry(other.signer(), joined).await;
    client.submit(entry).await.unwrap();
    let away = moose_core::identity::next_document(&alice.identity, &listing, |c| {
        c.address = Address::parse("alice@elsewhere.example").unwrap();
        c.revoked.push(alice.device.public());
    })
    .unwrap();
    let update = Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(away.clone()),
    });
    let entry = client.entry(other.signer(), update).await;
    client.submit(entry).await.unwrap();

    let (_, refused) = Client::login_with(&server, &alice, listing).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::DeviceRevoked);
    assert_eq!(refused.newest_document, Some(away));
    assert_eq!(served_document(&http, "alice").await.version, 2);
}

/// Alice's account came here by a move: its document lists the device of
/// her old home first, then the one that moved it. Then she moves on, and
/// this server is told as apps up to 0.6.2 tell it: that device signs in
/// to the gateway with the moved document.
#[tokio::test]
async fn an_account_that_moved_here_is_followed_when_it_moves_on() {
    let alice = Person::new();
    let server = community_with(&alice).await;
    let http = Http::new(&server);
    let mover = Person {
        identity: SigningKey::from_seed(&alice.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&alice.recovery.to_display()).unwrap(),
    };
    let here = format!("alice@{DOMAIN}");
    let phone = [mover.device.public()];
    let made = password_register_with(
        &http,
        "alice",
        "pw",
        move_proof(&alice, &alice.document(1, vec![]), "alice", now()),
        moved_account(
            &document_listing(&alice, &here, 2, &phone, &alice.recovery),
            "the vault",
        ),
    )
    .await;
    assert_eq!(made.status, 200, "{made:?}");
    let token = made.body["token"].as_str().unwrap();
    let move_on = async |address: &str, version| {
        let away = document_listing(&alice, address, version, &phone, &alice.recovery);
        let to = address.split_once('@').unwrap().1;
        signin::move_let(&server, "alice", &mover.device, to).await;
        let (_, signed_in) = Client::login_with(&server, &mover, away).await;
        signed_in.unwrap();
        served_document(&http, "alice").await.address.to_string()
    };
    let first = "alice@elsewhere.example";
    assert_eq!(move_on(first, 3).await, first);

    // A session made here by 0.6.2 names the other device, until its own
    // says which it is; one the account doesn't list is no answer.
    sqlx::query("UPDATE account_sessions SET device_key = $1 WHERE name = 'alice'")
        .bind(alice.device.public().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let second = "alice@third.example";
    assert_eq!(move_on(second, 4).await, first);
    let name_device = async |device: PublicKey| {
        let body = json!({ "device_key": B64.encode(device.to_vec()) });
        http.put_as("/v1/account/session", token, body).await.status
    };
    assert_eq!(name_device(SigningKey::generate().public()).await, 400);
    assert_eq!(move_on(second, 4).await, first);
    assert_eq!(name_device(phone[0]).await, 200);
    assert_eq!(move_on(second, 4).await, second);
}

/// The log here knows Alice, but no document of hers is stored: as after
/// her community moved here from another server.
#[tokio::test]
async fn an_invite_makes_no_account_for_an_identity_with_a_recovery_key_the_log_does_not_know() {
    let alice = Person::new();
    let server = community_with(&alice).await;
    let http = Http::new(&server);
    let forget = async || {
        sqlx::query("DELETE FROM identities WHERE identity_key = $1")
            .bind(alice.id().to_vec())
            .execute(&server.pool)
            .await
            .unwrap();
    };
    forget().await;
    let other = Person {
        identity: SigningKey::from_seed(&alice.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::generate(),
    };
    let address = format!("alice@{DOMAIN}");
    let sign_up = async |document: pb::Signed| {
        password_register_with(
            &http,
            "alice",
            "pw",
            invite_admission(b"welcome"),
            moved_account(&document, "the vault"),
        )
        .await
    };
    let refused = sign_up(document_listing(&other, &address, 9, &[], &other.recovery)).await;
    assert_ne!(refused.status, 200, "{refused:?}");
    // One older than the log's is no account's document either.
    let stale = sign_up(document_listing(&alice, &address, 1, &[], &alice.recovery)).await;
    assert_eq!(
        (stale.status, stale.code()),
        (400, "MALFORMED"),
        "{stale:?}"
    );
    let stored: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM identities WHERE identity_key = $1)")
            .bind(alice.id().to_vec())
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert!(!stored);
    let made = sign_up(document_listing(&alice, &address, 2, &[], &alice.recovery)).await;
    assert_eq!(made.status, 200, "{made:?}");
}

async fn move_back_after_a_key_change(name: &str, changes: usize) {
    let alice = Person::new();
    let server = community_with(&alice).await;
    let http = Http::new(&server);
    let first = alice.document(1, vec![]);
    let here = document_listing(&alice, &format!("alice@{DOMAIN}"), 2, &[], &alice.recovery);
    let made = password_register_with(
        &http,
        "alice",
        "old",
        move_proof(&alice, &first, "alice", now()),
        moved_account(&here, "the old vault"),
    )
    .await;
    let old_token = made.body["token"].as_str().unwrap().to_string();
    let friend = Person::new();
    let contact = format!("/v1/inbox/contacts/{}", B64.encode(friend.id().as_bytes()));
    assert_eq!(
        http.put_as(&contact, &old_token, json!({ "friend": true }))
            .await
            .status,
        204
    );

    // Alice moves away, which this server hears of from her own device.
    signin::move_let(&server, "alice", &alice.device, "elsewhere.example").await;
    let moved = document_listing(&alice, "alice@elsewhere.example", 3, &[], &alice.recovery);
    let (_, signed_in) = Client::login_with(&server, &alice, moved).await;
    signed_in.unwrap();
    let (mut renewed, mut away) = change_keys_elsewhere(&server, &alice).await;
    for _ in 1..changes {
        (renewed, away) = change_keys_elsewhere(&server, &renewed).await;
    }

    // A move back under a name someone takes between its start and its
    // finish is refused and changes nothing.
    let back = document_listing(
        &renewed,
        &format!("ana@{DOMAIN}"),
        2,
        &[],
        &renewed.recovery,
    );
    let (started, state) = password_register_start(
        &http,
        "ana",
        "new",
        move_proof(&renewed, &away, "ana", now()),
    )
    .await
    .unwrap();
    let taker = Person::new();
    let taken = password_register(&http, "ana", "pw", &taker, invite_admission(b"welcome")).await;
    assert_eq!(taken.status, 200, "{taken:?}");
    let refused = password_register_finish(
        &http,
        "new",
        started,
        state,
        moved_account(&back, "the new vault"),
    )
    .await;
    assert_eq!(
        (refused.status, refused.code()),
        (409, "ENTRY_REFUSED"),
        "{refused:?}"
    );
    assert_eq!(http.get_as("/v1/account/me", &old_token).await.status, 200);
    assert_eq!(vault_of(&http, &old_token).await.1, ["the old vault"]);

    // Under a name no other account holds, its own old one or another, the
    // move back takes the retired key's account: the new key, name,
    // password and vault; the old password and session end; its contacts
    // follow it.
    let back = document_listing(
        &renewed,
        &format!("{name}@{DOMAIN}"),
        2,
        &[],
        &renewed.recovery,
    );
    let moved = password_register_with(
        &http,
        name,
        "new",
        move_proof(&renewed, &away, name, now()),
        moved_account(&back, "the new vault"),
    )
    .await;
    assert_eq!(moved.status, 200, "{moved:?}");
    let token = moved.body["token"].as_str().unwrap();
    let me = http.get_as("/v1/account/me", token).await;
    assert_eq!(me.body["name"], name);
    assert_eq!(me.body["identity_key"], B64.encode(renewed.id().to_vec()));
    assert_eq!(vault_of(&http, token).await.1, ["the new vault"]);
    assert_eq!(http.get_as("/v1/account/me", &old_token).await.status, 401);
    assert_eq!(password_login(&http, "alice", "old").await.status, 401);
    assert_eq!(password_login(&http, name, "new").await.status, 200);
    assert_eq!(
        served_document(&http, name).await.identity_key,
        renewed.id()
    );
    let contacts: Vec<String> =
        sqlx::query_scalar("SELECT name FROM inbox_contacts WHERE identity = $1")
            .bind(friend.id().to_vec())
            .fetch_all(&server.pool)
            .await
            .unwrap();
    assert_eq!(contacts, [name]);
}

// -- Recovery key changes, profiles, open sign-up ------------------------------

#[tokio::test]
async fn a_server_holding_an_older_document_signs_in_a_device_whose_recovery_key_changed() {
    let (server, owner, _client) = founded().await;
    let changed = moose_core::identity::change_recovery(
        &owner.identity,
        &owner.document(1, vec![]),
        &owner.recovery,
        &RecoveryKey::generate(),
        now(),
    )
    .unwrap();
    let (_, ready) = Client::login_with(&server, &owner, changed).await;
    ready.expect("the carried change is followed");
    // Without the change it carries, a new recovery key is refused.
    let stranger = RecoveryKey::generate();
    let bare = sign_document(
        &owner.identity,
        &DocumentContent {
            recovery: stranger.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![issue_device_certificate(
                &owner.identity,
                owner.device.public(),
                "Laptop",
                1,
            )],
            revoked: vec![],
            version: 3,
        },
    );
    let (_, refused) = Client::login_with(&server, &owner, bare).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::BadSignature);
}

async fn put_profile(http: &Http, token: &str, sealed: Vec<u8>) -> u16 {
    http.client
        .put(format!("{}/v1/account/profile", http.base))
        .bearer_auth(token)
        .body(sealed)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

#[tokio::test]
async fn a_sealed_profile_is_stored_by_its_account_and_served_to_anyone() {
    let server = server().await;
    let http = Http::new(&server);
    let made = password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let token = made.body["token"].as_str().unwrap().to_string();
    let get = |name: &str| {
        http.client
            .get(format!("{}/.well-known/moose/profile/{name}", http.base))
            .send()
    };
    let none = get("owner").await.unwrap();
    assert_eq!(none.status(), 404);
    assert!(!none.bytes().await.unwrap().is_empty());
    assert_eq!(put_profile(&http, "AAAA", vec![1; 10]).await, 401);
    assert_eq!(put_profile(&http, &token, vec![]).await, 400);
    assert_eq!(
        put_profile(&http, &token, vec![1; 64 * 1024 + 1]).await,
        413
    );

    assert_eq!(put_profile(&http, &token, vec![1; 64 * 1024]).await, 204);
    assert_eq!(put_profile(&http, &token, vec![2; 100]).await, 204);
    let served = get("OWNER").await.unwrap();
    assert_eq!(served.status(), 200);
    assert_eq!(served.headers()["access-control-allow-origin"], "*");
    assert_eq!(served.bytes().await.unwrap().as_ref(), &[2; 100]);
    assert_eq!(get("nobody").await.unwrap().status(), 404);
}

#[tokio::test]
async fn open_sign_up_makes_accounts_without_an_invite_only_where_turned_on() {
    // Off by default: no invite, no account.
    let (closed, _, _) = founded_with_invite(b"x", 0).await;
    let http = Http::new(&closed);
    let signup = http.client.get(format!("{}/v1/signup", http.base));
    let body: Value = signup.send().await.unwrap().json().await.unwrap();
    assert_eq!(body["open"], false);
    let refused =
        password_register(&http, "bob", "pw", &Person::new(), json!({ "open": true })).await;
    assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));

    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
        c.open_signup = true;
    })
    .await;
    let http = Http::new(&server);
    let open = || async {
        let reply = http
            .client
            .get(format!("{}/v1/signup", http.base))
            .send()
            .await
            .unwrap();
        reply.json::<Value>().await.unwrap()["open"].clone()
    };
    // Until the owner claims the server, nobody else takes it.
    assert_eq!(open().await, false);
    let early =
        password_register(&http, "bob", "pw", &Person::new(), json!({ "open": true })).await;
    assert_eq!((early.status, early.code()), (403, "NOT_PERMITTED"));
    password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    assert_eq!(open().await, true);

    for name in ["bob", "carol", "dave"] {
        let made =
            password_register(&http, name, "pw", &Person::new(), json!({ "open": true })).await;
        assert_eq!(made.status, 200, "{:?}", made.body);
        // A taken name costs no sign-up.
        let taken =
            password_register(&http, name, "pw", &Person::new(), json!({ "open": true })).await;
        assert_eq!(taken.status, 409);
    }
    // Kept apart from those an invite or the setup link made, as they
    // count as members when connecting only once they join.
    let opened: Vec<(String, bool)> =
        sqlx::query_as("SELECT name, open_signup FROM home_accounts ORDER BY name")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    let by = |name: &str, open: bool| (name.to_string(), open);
    assert_eq!(
        opened,
        [
            by("bob", true),
            by("carol", true),
            by("dave", true),
            by("owner", false)
        ]
    );
    let limited =
        password_register(&http, "erin", "pw", &Person::new(), json!({ "open": true })).await;
    assert_eq!((limited.status, limited.code()), (429, "RATE_LIMITED"));
}

#[tokio::test]
async fn open_sign_up_tells_someone_who_has_an_account_so_under_any_name() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
        c.open_signup = true;
    })
    .await;
    let http = Http::new(&server);
    password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await;
    let bob = Person::new();
    let made = password_register(&http, "bob", "pw", &bob, json!({ "open": true })).await;
    assert_eq!(made.status, 200, "{:?}", made.body);
    let second = password_register(&http, "bob2", "pw", &bob, json!({ "open": true })).await;
    assert_eq!(
        (second.status, second.body["message"].as_str()),
        (
            403,
            Some("You already have an account here. Sign in to it instead.")
        )
    );
}

#[tokio::test]
async fn an_invite_named_by_its_code_hash_shows_its_community_but_makes_no_account() {
    let (server, _owner, _client) = founded_with_invite(b"hashed code", 1).await;
    let http = Http::new(&server);
    let hash = B64.encode(invite_code_hash(b"hashed code"));
    let preview = http
        .post("/v1/invite", json!({ "invite_code_hash": hash }))
        .await;
    assert_eq!(preview.status, 200, "{:?}", preview.body);
    assert_eq!(preview.body["name"], "Friends");
    let short = http
        .post(
            "/v1/invite",
            json!({ "invite_code_hash": B64.encode([1u8; 31]) }),
        )
        .await;
    assert_eq!(short.status, 400, "{:?}", short.body);

    // Every reader of the log holds the hash, so it admits no one.
    let by_hash = json!({ "invite_code_hash": hash });
    let refused = password_register(&http, "bob", "pw", &Person::new(), by_hash).await;
    assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));
    let by_code = json!({ "invite_code": B64.encode(b"hashed code") });
    let made = password_register(&http, "bob", "pw", &Person::new(), by_code).await;
    assert_eq!(made.status, 200, "{:?}", made.body);
}

// -- Remote wipe -------------------------------------------------------------

fn lock_put(id: u8, auths: &[u8], keep: Option<u8>) -> Value {
    json!({
        "id": B64.encode([id; 16]),
        "share": B64.encode([id ^ 0xff; 32]),
        "auths": auths.iter().map(|a| B64.encode([*a; 32])).collect::<Vec<_>>(),
        "keep": keep.map(|k| B64.encode([k; 16])),
    })
}

async fn lock_open(http: &Http, id: u8, auth: u8) -> HttpReply {
    http.post(
        "/v1/device-lock/open",
        json!({ "id": B64.encode([id; 16]), "auth": B64.encode([auth; 32]) }),
    )
    .await
}

#[tokio::test]
async fn a_network_tries_to_open_shares_60_times_an_hour() {
    let server = server().await;
    let http = Http::new(&server);
    for _ in 0..60 {
        assert_eq!(lock_open(&http, 1, 7).await.status, 404);
    }
    assert_eq!(lock_open(&http, 1, 7).await.status, 429);
}

#[tokio::test]
async fn a_device_s_share_opens_only_for_its_proofs_and_goes_after_ten_wrong_ones() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let laptop = token_of(&password_register(&http, "owner", "pw", &owner, claim(&server)).await);
    // A session naming no device can't hold a share.
    let unnamed = token_of(&password_login(&http, "owner", "pw").await);
    let refused = http
        .put_as(
            "/v1/account/device-lock",
            &unnamed,
            lock_put(1, &[7, 8], None),
        )
        .await;
    assert_eq!(refused.status, 400, "{:?}", refused.body);
    let put = http
        .put_as(
            "/v1/account/device-lock",
            &laptop,
            lock_put(1, &[7, 8], None),
        )
        .await;
    assert_eq!(put.status, 204, "{:?}", put.body);

    // Either proof opens it; a wrong one is counted, and a right one
    // after doesn't reset the count.
    let opened = lock_open(&http, 1, 8).await;
    assert_eq!(opened.status, 200);
    assert_eq!(opened.body["share"], B64.encode([1 ^ 0xff; 32]));
    assert_eq!(opened.body["failures"], 0);
    for left in [9, 8, 7] {
        let wrong = lock_open(&http, 1, 9).await;
        assert_eq!(wrong.status, 403);
        assert_eq!(wrong.body["tries_left"], left);
    }
    assert_eq!(lock_open(&http, 1, 7).await.body["failures"], 3);
    assert_eq!(
        lock_open(&http, 1, 9).await.body["tries_left"],
        6,
        "a right proof doesn't reset the count"
    );
    // Three ways at most.
    let four = http
        .put_as(
            "/v1/account/device-lock",
            &laptop,
            lock_put(1, &[7, 8, 9, 10], None),
        )
        .await;
    assert_eq!(four.status, 400);
    let three = http
        .put_as(
            "/v1/account/device-lock",
            &laptop,
            lock_put(1, &[7, 8, 9], None),
        )
        .await;
    assert_eq!(three.status, 204, "{:?}", three.body);
    assert_eq!(lock_open(&http, 1, 9).await.status, 200);
    // Stored again (a new lock set), it counts from 0.
    let again = http
        .put_as("/v1/account/device-lock", &laptop, lock_put(1, &[7], None))
        .await;
    assert_eq!(again.status, 204);
    assert_eq!(lock_open(&http, 1, 7).await.body["failures"], 0);
    assert_eq!(
        lock_open(&http, 1, 8).await.status,
        403,
        "the dropped proof no longer opens it"
    );

    // The tenth wrong proof deletes it.
    for left in (0..9).rev() {
        assert_eq!(lock_open(&http, 1, 9).await.body["tries_left"], left);
    }
    assert_eq!(lock_open(&http, 1, 7).await.status, 404);
}

#[tokio::test]
async fn a_device_s_shares_go_with_the_device() {
    let (server, _, _admin) = founded_with_invite(b"x", 0).await;
    let http = Http::new(&server);
    let owner = Person::new();
    let laptop =
        token_of(&password_register(&http, "owner", "pw", &owner, invite_admission(b"x")).await);
    let other = token_of(
        &password_register(&http, "other", "pw", &Person::new(), invite_admission(b"x")).await,
    );
    let address = format!("owner@{DOMAIN}");
    let phone = SigningKey::generate().public();
    let tablet_key = SigningKey::generate();
    let tablet = tablet_key.public();
    let named = |device: &PublicKey| {
        let device = Some(B64.encode(device.as_bytes()));
        let http = &http;
        async move { token_of(&password_login_naming(http, "owner", "pw", device).await) }
    };
    let phone_token = named(&phone).await;
    let tablet_token = named(&tablet).await;
    assert_eq!(prove(&http, &tablet_token, &tablet_key).await, 204);
    let put = |token: &str, body: Value| {
        let (http, token) = (&http, token.to_string());
        async move {
            http.put_as("/v1/account/device-lock", &token, body)
                .await
                .status
        }
    };
    assert_eq!(put(&phone_token, lock_put(1, &[1], None)).await, 204);
    assert_eq!(put(&tablet_token, lock_put(2, &[2], None)).await, 204);
    assert_eq!(put(&laptop, lock_put(3, &[3], None)).await, 204);

    // A change keeps the current share beside the new one, and drops any
    // other of the device's.
    assert_eq!(put(&tablet_token, lock_put(4, &[4], Some(2))).await, 204);
    assert_eq!(lock_open(&http, 2, 2).await.status, 200);
    assert_eq!(lock_open(&http, 4, 4).await.status, 200);
    assert_eq!(put(&tablet_token, lock_put(5, &[5], Some(4))).await, 204);
    assert_eq!(lock_open(&http, 2, 2).await.status, 404);
    assert_eq!(lock_open(&http, 4, 4).await.status, 200);

    // Another account can't take, change or delete a share it doesn't hold.
    assert_eq!(put(&other, lock_put(4, &[9], None)).await, 400);
    let deleted = http
        .send(
            http.client
                .delete(format!(
                    "{}/v1/account/device-lock/{}",
                    http.base,
                    B64.encode([4u8; 16])
                ))
                .bearer_auth(&other),
        )
        .await;
    assert_eq!(deleted.status, 204);
    assert_eq!(lock_open(&http, 4, 4).await.status, 200);
    // Its own device deletes it.
    let deleted = http
        .send(
            http.client
                .delete(format!(
                    "{}/v1/account/device-lock/{}",
                    http.base,
                    B64.encode([4u8; 16])
                ))
                .bearer_auth(&tablet_token),
        )
        .await;
    assert_eq!(deleted.status, 204);
    assert_eq!(lock_open(&http, 4, 4).await.status, 404);

    // Removing the phone deletes its share, as it was listed no earlier than
    // the tablet; the others' stay.
    let listing = document_listing(&owner, &address, 2, &[phone, tablet], &owner.recovery);
    assert_eq!(put_identity(&http, &laptop, &listing).await.status, 204);
    let by = By::Password("owner", "pw");
    let removed = taking_off(&http, &tablet_token, &owner, &[phone], by).await;
    assert_eq!(removed.status, 204, "{:?}", removed.body);
    assert_eq!(lock_open(&http, 1, 1).await.status, 404);
    assert_eq!(lock_open(&http, 5, 5).await.status, 200);
    assert_eq!(lock_open(&http, 3, 3).await.status, 200);
}

#[tokio::test]
async fn a_device_s_share_counts_every_wrong_proof_sent_at_once() {
    let server = server().await;
    let http = Http::new(&server);
    let laptop =
        token_of(&password_register(&http, "owner", "pw", &Person::new(), claim(&server)).await);
    let put = http
        .put_as("/v1/account/device-lock", &laptop, lock_put(1, &[7], None))
        .await;
    assert_eq!(put.status, 204, "{:?}", put.body);
    // 50 wrong proofs at once, within the per-network limit of 60: each is
    // counted, so only ten are answered before the share goes.
    let replies = futures_util::future::join_all((0..50).map(|_| lock_open(&http, 1, 9))).await;
    let wrong = replies.iter().filter(|r| r.status == 403).count();
    let gone = replies.iter().filter(|r| r.status == 404).count();
    assert_eq!((wrong, gone), (10, 40));
}

/// Registration's admission for a move by the holder of `member`'s key:
/// `alice`'s move proof with `profile` beside it and `member`'s signature
/// on the same proof, when given.
fn member_key_proof(
    alice: &Person,
    current: &pb::Signed,
    profile: &[u8],
    member: Option<&SigningKey>,
    time: u64,
) -> Value {
    let mut admission = move_proof(alice, current, "alice", time);
    let proof = admission["member_proof"].as_object_mut().unwrap();
    proof.insert("member_profile".into(), json!(B64.encode(profile)));
    if let Some(member) = member {
        let signature = moose_core::account::sign_move_proof(
            member,
            &moose_core::address::Host::parse(DOMAIN).unwrap(),
            "alice",
            time,
        );
        proof.insert("member_signature".into(), json!(B64.encode(signature)));
    }
    admission
}

#[tokio::test]
async fn a_member_under_a_member_key_makes_this_server_its_home_by_showing_the_link() {
    let alice = Person::new();
    // Alice took part here under a member key only.
    let member = Person::new();
    let server = community_with(&member).await;
    let http = Http::new(&server);
    let current = alice.document(1, vec![]);
    let profile = moose_core::member::profile(&alice.identity, &verified(&current), &member.id());
    let at = now();

    let stranger = Person::new();
    let cases = [
        (
            "no member key signature",
            member_key_proof(&alice, &current, &profile, None, at),
        ),
        (
            "a key that is no member's",
            member_key_proof(
                &alice,
                &current,
                &moose_core::member::profile(&alice.identity, &verified(&current), &stranger.id()),
                Some(&stranger.identity),
                at,
            ),
        ),
        (
            "another member key's signature",
            member_key_proof(&alice, &current, &profile, Some(&stranger.identity), at),
        ),
        (
            "a profile naming another identity",
            member_key_proof(
                &alice,
                &current,
                &moose_core::member::profile(
                    &stranger.identity,
                    &verified(&stranger.document(1, vec![])),
                    &member.id(),
                ),
                Some(&member.identity),
                at,
            ),
        ),
    ];
    for (case, admission) in cases {
        let refused = password_register_start(&http, "alice", "pw", admission).await;
        let refused = refused.err().unwrap_or_else(|| panic!("{case}: started"));
        assert_eq!(
            (refused.status, refused.code()),
            (403, "NOT_PERMITTED"),
            "{case}"
        );
    }

    let next = document_listing(&alice, &format!("alice@{DOMAIN}"), 2, &[], &alice.recovery);
    let made = password_register_with(
        &http,
        "alice",
        "pw",
        member_key_proof(&alice, &current, &profile, Some(&member.identity), at),
        moved_account(&next, "the vault"),
    )
    .await;
    assert_eq!(made.status, 200, "{made:?}");
    let served = served_document(&http, "alice").await;
    assert_eq!((served.version, served.identity_key), (2, alice.id()));
}

/// `order` signed by `recovery` for the session of `token`.
fn ordered(recovery: &RecoveryKey, order: RecoveryOrder, token: &str) -> String {
    let host = moose_core::address::Host::parse(DOMAIN).unwrap();
    B64.encode(order.sign(&recovery.signing_key(), &host, &B64.decode(token).unwrap()))
}

/// Signs in to `name` here with a recovery key.
async fn recovery_login(
    http: &Http,
    name: &str,
    recovery: &RecoveryKey,
    device: &SigningKey,
) -> HttpReply {
    let path = "/v1/account/recovery/login";
    let started = http
        .post(&format!("{path}/start"), json!({ "name": name }))
        .await;
    assert_eq!(started.status, 200, "{:?}", started.body);
    let challenge = B64
        .decode(started.body["challenge"].as_str().unwrap())
        .unwrap();
    let challenge = challenge.as_slice().try_into().unwrap();
    let signature = RecoveryOrder::SignIn(challenge).sign(
        &recovery.signing_key(),
        &moose_core::address::Host::parse(DOMAIN).unwrap(),
        name.as_bytes(),
    );
    let body = json!({
        "ceremony": started.body["ceremony"],
        "signature": B64.encode(signature),
        "device_key": B64.encode(device.public().to_vec()),
    });
    http.post(&format!("{path}/finish"), body).await
}

/// A connection that the server closes within ten seconds.
async fn closes(mut client: Client) -> bool {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let closed = async {
        loop {
            match client.socket.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => {}
            }
        }
    };
    let within = std::time::Duration::from_secs(10);
    tokio::time::timeout(within, closed).await.is_ok()
}

#[tokio::test]
async fn a_suspended_account_is_closed_out_at_once_until_it_is_resumed() {
    use moose_server::operator;
    let (server, _owner, mut owner_client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let invited = || json!({ "invite_code": B64.encode(b"code") });
    let ada = Person::new();
    let made = password_register(&http, "ada", "pw", &ada, invited()).await;
    let token = token_of(&made);
    joins(&server, &ada, signed_document(&http, "ada").await).await;
    let sign_in = async || {
        let document = signed_document(&http, "ada").await;
        Client::login_with(&server, &ada, document).await
    };
    let (open, ready) = sign_in().await;
    ready.unwrap();

    operator::suspend(&server.pool, "ada").await.unwrap();
    assert!(closes(open).await, "its connection");
    assert_eq!(http.get_as("/v1/account/me", &token).await.status, 401);
    let refused = password_login(&http, "ada", "pw").await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    let refused = recovery_login(&http, "ada", &ada.recovery, &ada.device).await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    let refused = sign_in().await.1.unwrap_err();
    assert!(refused.message.contains("suspended"), "{refused:?}");
    // Nor by a new key put in the community's log in place of the old.
    let renewed = Person {
        recovery: RecoveryKey::parse(&ada.recovery.to_display()).unwrap(),
        ..Person::new()
    };
    let away = document_listing(&renewed, "ada@elsewhere.example", 1, &[], &renewed.recovery);
    let (mut stranger, ready) = Client::login_with(&server, &renewed, away.clone()).await;
    ready.unwrap();
    let statement =
        moose_core::identity::sign_rotation(&ada.recovery, ada.id(), renewed.id(), now());
    let rotate = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(away),
    });
    let entry = owner_client.entry(renewed.signer(), rotate.clone()).await;
    let refused = stranger.submit(entry).await.unwrap_err();
    assert!(refused.message.contains("suspended"), "{refused:?}");

    operator::resume(&server.pool, "ada").await.unwrap();
    let made = password_login(&http, "ada", "pw").await;
    let token = token_of(&made);
    sign_in().await.1.unwrap();

    // Suspended while the server can't hear of it, as when the database was
    // out of its reach: it looks once it can again.
    let (open, ready) = sign_in().await;
    ready.unwrap();
    let meanwhile = "UPDATE home_accounts SET suspended_at = now() WHERE name = 'ada';
                     DELETE FROM account_sessions WHERE name = 'ada'";
    sqlx::raw_sql(meanwhile)
        .execute(&server.pool)
        .await
        .unwrap();
    let cut: Vec<bool> = sqlx::query_scalar(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
         WHERE datname = current_database() AND query LIKE 'LISTEN%moose_account_ended%'",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(cut, [true]);
    assert!(closes(open).await, "its connection");
    assert_eq!(http.get_as("/v1/account/me", &token).await.status, 401);
    // Changed in the community's log alone, a key is still hers.
    operator::resume(&server.pool, "ada").await.unwrap();
    let entry = owner_client.entry(renewed.signer(), rotate).await;
    stranger.submit(entry).await.unwrap();
    operator::suspend(&server.pool, "ada").await.unwrap();
    assert!(closes(stranger).await, "the new key's connection");
    owner_client.head().await;
    let unknown = operator::suspend(&server.pool, "nobody").await;
    assert!(matches!(unknown, Err(operator::Refusal::Unknown(_))));
}

/// What an account's person signs once it is suspended or deleted here
/// doesn't come in by way of another member, by a key only the community's
/// log says is theirs, or by a clock that runs ahead. What they signed before
/// goes back, as after a restore.
#[tokio::test]
async fn what_a_suspended_or_deleted_account_signs_is_not_passed_on() {
    use moose_core::community::entry_hash;
    use moose_proto::Message as _;
    use moose_server::operator;
    let (server, first, mut client) = founded_with_invite(b"code", 0).await;
    let (bob, cy) = (Person::new(), Person::new());
    for person in [&bob, &cy] {
        joins(&server, person, person.document(1, vec![])).await;
    }
    let root = entry_hash(&client.entries().await.unwrap()[0]).to_vec();
    make_home_account(&server, &first, "owner").await;
    // At home here, as their document says.
    let address = format!("owner@{DOMAIN}");
    sqlx::query("UPDATE identities SET address = $2 WHERE identity_key = $1")
        .bind(first.id().to_vec())
        .bind(&address)
        .execute(&server.pool)
        .await
        .unwrap();
    let owner = Person {
        recovery: RecoveryKey::parse(&first.recovery.to_display()).unwrap(),
        ..Person::new()
    };
    let document = document_listing(&owner, &address, 1, &[], &owner.recovery);
    let (mut renewed, _) = Client::login_with(&server, &owner, document.clone()).await;
    let statement =
        moose_core::identity::sign_rotation(&first.recovery, first.id(), owner.id(), now());
    let rotate = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(document),
    });
    let entry = client.entry(owner.signer(), rotate).await;
    renewed.submit(entry).await.unwrap();

    let (mut passing, _) = Client::login(&server, &bob).await;
    let head = passing.head().await;
    let signed = |head: &pb::Head, at: u64, change: Change| {
        let before = Some(head.hash.clone().try_into().unwrap());
        sign_entry(owner.signer(), head.sequence + 1, before, at, change)
    };
    let relay = |entry: &Signed, sequence: u64| {
        let attestation = pb::Attestation {
            root_hash: root.clone(),
            head_sequence: sequence,
            head_hash: entry_hash(entry).to_vec(),
            created_at: now(),
            account: bob.id().to_vec(),
            device: bob.device.public().to_vec(),
        };
        let attestation = attestation.encode_to_vec();
        pb::Relay {
            replaced: vec![],
            attester: bob.id().to_vec(),
            attestation: Some(bob.device.sign(Purpose::Vouch, attestation)),
        }
    };
    let before = signed(&head, now(), invite(b"before"));
    let next_second = || tokio::time::sleep(std::time::Duration::from_millis(1100));
    next_second().await;
    operator::suspend(&server.pool, "owner").await.unwrap();
    let role = pb::CreateRole {
        name: "Helpers".into(),
        ..Default::default()
    };
    let kick = pb::Kick {
        member: cy.id().to_vec(),
        ..Default::default()
    };
    for (case, at, change) in [
        ("an invite", now(), invite(b"since")),
        ("an invite, dated ahead", now() + 200, invite(b"ahead")),
        ("a role", now(), Change::CreateRole(role)),
        ("a removal", now(), Change::Kick(kick)),
    ] {
        let entry = signed(&head, at, change);
        let vouched = relay(&entry, head.sequence + 1);
        let refused = passing.relay(entry, vouched).await;
        let refused = refused.expect_err(case);
        // Apps take any other refusal of it for a server hiding changes.
        assert_eq!(code(&refused), ErrorCode::RateLimited, "{case}");
        assert_eq!(passing.head().await.sequence, head.sequence, "{case}");
    }
    let vouched = relay(&before, head.sequence + 1);
    passing.relay(before, vouched).await.unwrap();

    // Resumed, they are taken at their word again, for the time before too.
    let head = passing.head().await;
    let meanwhile = signed(&head, now(), invite(b"meanwhile"));
    operator::resume(&server.pool, "owner").await.unwrap();
    let vouched = relay(&meanwhile, head.sequence + 1);
    passing.relay(meanwhile, vouched).await.unwrap();

    let head = passing.head().await;
    let before = signed(&head, now(), invite(b"before it went"));
    next_second().await;
    let here = &server.app.config.domain;
    operator::delete(&server.pool, here, "owner", true)
        .await
        .unwrap();
    let since = signed(&head, now(), invite(b"since it went"));
    let vouched = relay(&since, head.sequence + 1);
    let refused = passing.relay(since, vouched).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited);
    let vouched = relay(&before, head.sequence + 1);
    passing.relay(before, vouched).await.unwrap();
}

/// Has `person` join the community by the invite "code".
async fn joins(server: &TestServer, person: &Person, document: Signed) {
    let (mut client, ready) = Client::login_with(server, person, document.clone()).await;
    ready.unwrap();
    let join = Change::Join(pb::Join {
        invite_code: b"code".to_vec(),
        identity_document: Some(document),
        ..Default::default()
    });
    let entry = client.entry(person.signer(), join).await;
    client.submit(entry).await.unwrap();
}

/// The tables in which any column holds `key`.
async fn tables_holding(pool: &sqlx::PgPool, key: &PublicKey) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE' ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    // One question for all: one for each column took minutes among other tests.
    let each: Vec<String> = tables
        .iter()
        .map(|t| {
            format!(
                "SELECT '{t}'::text WHERE EXISTS (SELECT 1 FROM \"{t}\" AS r
                 WHERE position($1 IN r::text) > 0 OR position($2 IN r::text) > 0)"
            )
        })
        .collect();
    let hex: String = key.to_vec().iter().map(|b| format!("{b:02x}")).collect();
    let mut holding: Vec<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(each.join(" UNION ALL ")))
            .bind(hex)
            .bind(B64.encode(key.to_vec()))
            .fetch_all(pool)
            .await
            .unwrap();
    holding.sort();
    holding
}

/// Deleted, an account's keys stand
/// only in the word to its devices: to each where its person deleted it, by
/// the operator to those alone that the person had erased. In a community, its log keeps them,
/// and with it the document. Its name goes to nobody else, and nobody makes
/// an account with its keys again, a member of the community included.
#[tokio::test]
async fn a_deleted_account_leaves_its_keys_nowhere_else() {
    let (server, _owner, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let invited = || json!({ "invite_code": B64.encode(b"code") });
    let (ada, bob, cy) = (Person::new(), Person::new(), Person::new());
    let made = password_register(&http, "ada", "pw", &ada, invited()).await;
    let token = token_of(&made);
    let at = |name: &str| format!("{name}@{DOMAIN}");
    // As of an account from before the devices were noted.
    sqlx::query("DELETE FROM listed_devices WHERE identity_key = $1")
        .bind(ada.id().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let made = password_register(&http, "bob", "pw", &bob, invited()).await;
    let bobs = token_of(&made);
    let made = password_register(&http, "cy", "pw", &cy, invited()).await;
    assert_eq!(made.status, 200, "{:?}", made.body);
    // Bob had a stolen phone erased, which was off since.
    let stolen = SigningKey::generate().public();
    let listing = document_listing(&bob, &at("bob"), 2, &[stolen], &bob.recovery);
    assert_eq!(put_identity(&http, &bobs, &listing).await.status, 204);
    assert_eq!(prove(&http, &bobs, &bob.device).await, 204);
    let by = By::Password("bob", "pw");
    let ordered_off = taking_off(&http, &bobs, &bob, &[stolen], by).await;
    assert_eq!(ordered_off.status, 204, "{:?}", ordered_off.body);
    // Two of the devices open what they keep by a share here.
    for (token, id) in [(&token, 1), (&bobs, 2)] {
        let share = lock_put(id, &[7], None);
        let put = http.put_as("/v1/account/device-lock", token, share).await;
        assert_eq!(put.status, 204, "{:?}", put.body);
    }
    let of_cy = signed_document(&http, "cy").await;
    joins(&server, &cy, of_cy.clone()).await;
    // What a member's device leaves ready, and where it was last seen.
    for kept in [
        "INSERT INTO key_packages (device_key, package) VALUES ($1, '')",
        "INSERT INTO member_presence (identity_key, prefix) VALUES ($2, 'x')",
        "INSERT INTO attestations (signer, head_sequence, created_at, attestation)
         VALUES ($2, 1, 1, '')",
        "INSERT INTO commit_senders (space, group_name, epoch, identity) VALUES (0, 1, 1, $2)",
        "INSERT INTO commit_pace (space, group_name, identity, full_at, following_full_at, counted_at)
         VALUES (0, 1, $2, now() + interval '1 day', now(), now())",
    ] {
        let kept = format!("WITH keys AS (SELECT $1::bytea, $2::bytea) {kept}");
        sqlx::query(sqlx::AssertSqlSafe(kept))
            .bind(cy.device.public().to_vec())
            .bind(cy.id().to_vec())
            .execute(&server.pool)
            .await
            .unwrap();
    }
    let held = tables_holding(&server.pool, &ada.id()).await;
    assert!(held.contains(&"home_accounts".into()), "{held:?}");
    let document = signed_document(&http, "ada").await;
    let (open, ready) = Client::login_with(&server, &ada, document.clone()).await;
    ready.unwrap();

    let delete = async |signer: &RecoveryKey, of: &PublicKey, check: bool| {
        let order = ordered(signer, RecoveryOrder::Delete(of), &token);
        let body = json!({ "recovery": order, "check": check });
        let answer = http.post_json_as("/v1/account/delete", &token, body);
        answer.await.status
    };
    assert_eq!(delete(&bob.recovery, &ada.id(), false).await, 403);
    assert_eq!(delete(&ada.recovery, &bob.id(), false).await, 403);
    assert_eq!(delete(&bob.recovery, &ada.id(), true).await, 403);
    assert_eq!(delete(&ada.recovery, &ada.id(), true).await, 204);
    assert_eq!(http.get_as("/v1/account/me", &token).await.status, 200);
    assert_eq!(delete(&ada.recovery, &ada.id(), false).await, 204);
    assert!(closes(open).await, "its connection");
    assert!(word(&http, &ada, &ada.device.public()).await.removed);
    assert_eq!(lock_open(&http, 1, 7).await.status, 404);
    let refused = Client::login_with(&server, &ada, document.clone()).await.1;
    assert!(refused.unwrap_err().message.contains("deleted"));
    let here = server.app.config.domain.clone();
    for name in ["bob", "cy"] {
        moose_server::operator::delete(&server.pool, &here, name, false)
            .await
            .unwrap();
    }
    // As the hourly upkeep does.
    moose_server::forget_unlisted(&server.app).await.unwrap();
    for key in [ada.id(), ada.device.public(), bob.id(), stolen] {
        assert_eq!(
            tables_holding(&server.pool, &key).await,
            ["removed_devices"]
        );
    }
    let held = tables_holding(&server.pool, &bob.device.public()).await;
    assert!(held.is_empty(), "{held:?}");
    assert!(word(&http, &bob, &stolen).await.removed);
    assert_eq!(lock_open(&http, 2, 7).await.status, 200, "still his");
    let lasting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM removed_devices WHERE lapses_at IS NULL")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(lasting, 0, "for good");
    // A device may come back within 180 days, and still hears it.
    gone_by(&server, "removed_devices", 179).await;
    assert!(word(&http, &ada, &ada.device.public()).await.removed);
    assert!(word(&http, &bob, &stolen).await.removed);
    for key in [cy.id(), cy.device.public()] {
        let held = tables_holding(&server.pool, &key).await;
        assert_eq!(held, ["governance_log", "identities"]);
    }

    for person in [&ada, &bob] {
        let again = password_register(&http, "again", "pw", person, invited()).await;
        assert_eq!(again.status, 403, "{:?}", again.body);
    }
    let member = move_proof(&cy, &of_cy, "again", now());
    let again = password_register(&http, "again", "pw", &cy, member).await;
    assert_eq!(again.status, 403, "{:?}", again.body);
    assert!(word(&http, &cy, &cy.device.public()).await.closed);
    let again = password_register(&http, "ada", "pw", &Person::new(), invited()).await;
    assert_eq!(again.status, 409, "{:?}", again.body);
}

/// Without its owner, nobody could manage a community here.
#[tokio::test]
async fn the_owner_of_a_community_here_is_deleted_only_by_the_operator_who_insists() {
    use moose_server::operator;
    let (server, owner, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    make_home_account(&server, &owner, "owner").await;
    let made = recovery_login(&http, "owner", &owner.recovery, &owner.device).await;
    let token = token_of(&made);
    let order = ordered(&owner.recovery, RecoveryOrder::Delete(&owner.id()), &token);
    let refused = http
        .post_json_as("/v1/account/delete", &token, json!({ "recovery": order }))
        .await;
    assert_eq!(refused.status, 409, "{:?}", refused.body);
    let here = &server.app.config.domain;
    let refused = operator::delete(&server.pool, here, "owner", false).await;
    assert!(matches!(refused, Err(operator::Refusal::Owner(_))));
    operator::delete(&server.pool, here, "owner", true)
        .await
        .unwrap();
}

/// Someone who made this server their home still takes part here under the
/// member key they had: what the operator does to the account goes for it.
#[tokio::test]
async fn what_the_operator_does_to_an_account_goes_for_its_member_key() {
    use moose_server::operator;
    let (server, member, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let alice = Person::new();
    let current = alice.document(1, vec![]);
    let profile = moose_core::member::profile(&alice.identity, &verified(&current), &member.id());
    let next = document_listing(&alice, &format!("alice@{DOMAIN}"), 2, &[], &alice.recovery);
    let made = password_register_with(
        &http,
        "alice",
        "pw",
        member_key_proof(&alice, &current, &profile, Some(&member.identity), now()),
        moved_account(&next, "the vault"),
    )
    .await;
    assert_eq!(made.status, 200, "{made:?}");

    let (open, ready) = Client::login(&server, &member).await;
    assert!(ready.member);
    operator::suspend(&server.pool, "alice").await.unwrap();
    assert!(closes(open).await, "the member key's connection");
    let sign_in = async || Client::login_with(&server, &member, member.document(1, vec![])).await;
    let refused = sign_in().await.1.unwrap_err();
    assert!(refused.message.contains("suspended"), "{refused:?}");
    operator::resume(&server.pool, "alice").await.unwrap();
    sign_in().await.1.unwrap();

    let here = &server.app.config.domain;
    let refused = operator::delete(&server.pool, here, "alice", false).await;
    assert!(matches!(refused, Err(operator::Refusal::Owner(_))));
    operator::delete(&server.pool, here, "alice", true)
        .await
        .unwrap();
    let refused = sign_in().await.1.unwrap_err();
    assert!(refused.message.contains("deleted"), "{refused:?}");
}

/// Deleting what someone left behind who made another server their home
/// doesn't shut them out of the community here.
#[tokio::test]
async fn deleting_an_account_left_behind_leaves_its_person_a_member() {
    use moose_server::operator;
    let (server, _owner, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let bob = Person::new();
    let invited = json!({ "invite_code": B64.encode(b"code") });
    let made = password_register(&http, "bob", "pw", &bob, invited).await;
    let token = token_of(&made);
    let put = http
        .put_as("/v1/account/device-lock", &token, lock_put(1, &[7], None))
        .await;
    assert_eq!(put.status, 204, "{:?}", put.body);
    joins(&server, &bob, signed_document(&http, "bob").await).await;
    let away = document_listing(&bob, "bob@elsewhere.example", 9, &[], &bob.recovery);
    signin::move_let(&server, "bob", &bob.device, "elsewhere.example").await;
    Client::login_with(&server, &bob, away.clone())
        .await
        .1
        .unwrap();
    assert_eq!(prove(&http, &token, &bob.device).await, 204);
    let said = json!({ "address": "bob@elsewhere.example", "version": 9 });
    let said = http.put_as("/v1/account/move", &token, said).await;
    assert_eq!(said.status, 204, "{:?}", said.body);
    let here = &server.app.config.domain;
    let listed = operator::list(&server.pool, here).await.unwrap();
    let moved = listed.iter().find(|a| a.name == "bob").unwrap();
    assert_eq!(moved.moved.as_deref(), Some("elsewhere.example"));

    operator::delete(&server.pool, here, "bob", false)
        .await
        .unwrap();
    assert!(operator::list(&server.pool, here).await.unwrap().is_empty());
    let (_client, ready) = Client::login_with(&server, &bob, away).await;
    assert!(ready.unwrap().member);
    // A device that was off opens what it keeps, and hears where he went.
    assert_eq!(lock_open(&http, 1, 7).await.status, 200);
    gone_by(&server, "announced_moves", 179).await;
    let said = word(&http, &bob, &bob.device.public()).await;
    assert_eq!(said.moved_to.as_deref(), Some("bob@elsewhere.example"));
    gone_by(&server, "announced_moves", 2).await;
    let said = word(&http, &bob, &bob.device.public()).await;
    assert_eq!(said.moved_to, None);
}

/// As if `days` went by for what `table` keeps for a time.
async fn gone_by(server: &TestServer, table: &str, days: i32) {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {table} SET lapses_at = lapses_at - make_interval(days => $1)"
    )))
    .bind(days)
    .execute(&server.pool)
    .await
    .unwrap();
    moose_server::account::expire(&server.pool).await.unwrap();
}

#[tokio::test]
async fn a_password_changes_only_with_the_current_one_and_its_wrapped_key_with_it() {
    let (server, _owner, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let invited = || json!({ "invite_code": B64.encode(b"code") });
    let person = Person::new();
    let ada = password_register(&http, "ada", "old", &person, invited()).await;
    let token = ada.body["token"].as_str().unwrap();
    assert_eq!(prove(&http, token, &person.device).await, 204);
    let bob = password_register(&http, "bob", "bobs", &Person::new(), invited()).await;
    assert_eq!(bob.status, 200, "{:?}", bob.body);
    let wrapped = async || {
        let vault = http.get_as("/v1/account/vault", token).await;
        vault.body["wraps"].get("password").cloned()
    };
    let before = wrapped().await;

    // A session is not enough: neither a wrong password nor the sign-in of
    // another account changes it.
    let wrong = password_change(&http, token, "ada", "guess", "new").await;
    assert_eq!(wrong.status, 401, "{:?}", wrong.body);
    let others = password_change(&http, token, "bob", "bobs", "new").await;
    assert_eq!(others.status, 400, "{:?}", others.body);
    assert_eq!(wrapped().await, before);
    assert_eq!(password_login(&http, "ada", "old").await.status, 200);

    let changed = password_change(&http, token, "ada", "old", "new").await;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    assert_eq!(
        wrapped().await,
        Some(json!(B64.encode("for the password new")))
    );
    assert_eq!(password_login(&http, "ada", "new").await.status, 200);
    assert_eq!(password_login(&http, "ada", "old").await.status, 401);
}

/// What the session of `token` has yet to answer, of `kind`.
async fn notices(http: &Http, token: &str, kind: &str) -> Vec<Value> {
    let reply = http.get_as("/v1/account/notices", token).await;
    assert_eq!(reply.status, 200, "{:?}", reply.body);
    let mut told = reply.body["notices"].as_array().unwrap().clone();
    told.retain(|n| n["kind"] == kind);
    told
}

/// Whoever learned a password can change it: every other session hears of
/// it until it answers for itself, however many others answered.
#[tokio::test]
async fn a_password_change_is_told_to_each_other_session_until_that_one_answers() {
    let (server, _owner, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let invited = json!({ "invite_code": B64.encode(b"code") });
    let person = Person::new();
    let ada = password_register(&http, "ada", "old", &person, invited).await;
    let hers = ada.body["token"].as_str().unwrap();
    assert_eq!(prove(&http, hers, &person.device).await, 204);
    // It names a device of hers, without its key.
    let named = Some(B64.encode(person.device.public().to_vec()));
    let thief = password_login_naming(&http, "ada", "old", named).await;
    let thiefs = thief.body["token"].as_str().unwrap();
    let told = async |token: &str| notices(&http, token, "password").await;
    let seen = async |token: &str, id: &Value| {
        let ids = json!({ "ids": [id] });
        let reply = http
            .post_json_as("/v1/account/notices/seen", token, ids)
            .await;
        assert_eq!(reply.status, 204, "{:?}", reply.body);
    };

    let refused = password_change(&http, thiefs, "ada", "guess", "new").await;
    assert_eq!(refused.status, 401, "{:?}", refused.body);
    assert!(told(hers).await.is_empty(), "nothing was changed");
    let changed = password_change(&http, thiefs, "ada", "old", "new").await;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    let notice = told(hers).await;
    assert_eq!(notice.len(), 1);
    assert_eq!(notice[0]["kind"], "password");
    assert!(told(thiefs).await.is_empty());

    // The thief answers, from the session that did it and from another.
    let again = password_login(&http, "ada", "new").await;
    let second = again.body["token"].as_str().unwrap();
    assert_eq!(told(second).await.len(), 1, "a later sign-in is told too");
    seen(thiefs, &notice[0]["id"]).await;
    seen(second, &notice[0]["id"]).await;
    assert!(told(second).await.is_empty());
    assert_eq!(told(hers).await.len(), 1);
    seen(hers, &notice[0]["id"]).await;
    assert!(told(hers).await.is_empty());
}

/// Whoever learned a password signs in without a word to the person it
/// belongs to, unless their devices are told, can see it and can end it.
#[tokio::test]
async fn a_sign_in_is_told_to_the_others_and_ended_by_a_proved_device() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "old", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    let told = async |token: &str| notices(&http, token, "sign-in").await;
    let sessions = async |token: &str| {
        let reply = http.get_as("/v1/account/sessions", token).await;
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        reply.body["sessions"].as_array().unwrap().clone()
    };
    let end = async |token: &str, id: &Value| {
        let path = format!("/v1/account/sessions/{id}");
        http.delete_as(&path, token).await.status
    };

    // It claims to be the laptop, whose key it doesn't hold.
    let claimed = B64.encode(owner.device.public().to_vec());
    let thief = password_login_naming(&http, "owner", "old", Some(claimed.clone())).await;
    let thief = token_of(&thief);
    let notice = told(&laptop).await;
    assert_eq!(notice.len(), 1);
    assert!(told(&thief).await.is_empty(), "what it did, or came before");
    let listed = sessions(&laptop).await;
    assert_eq!(listed.len(), 2);
    let of = |current: bool| listed.iter().find(|s| s["current"] == current).unwrap();
    assert_eq!(of(true)["proved"], true);
    assert_eq!(of(false)["proved"], false);
    assert_eq!(of(false)["device_key"], json!(claimed));

    assert_eq!(end(&thief, &of(true)["id"]).await, 403, "a password alone");
    assert_eq!(end(&laptop, &of(true)["id"]).await, 400, "its own");
    assert_eq!(end(&laptop, &of(false)["id"]).await, 204);
    let me = async |token: &str| http.get_as("/v1/account/me", token).await.status;
    assert_eq!((me(&laptop).await, me(&thief).await), (200, 401));

    // The person's own laptop signs in again: told until it shows its key.
    let again = password_login_naming(&http, "owner", "old", Some(claimed)).await;
    let again = token_of(&again);
    assert_eq!(told(&laptop).await.len(), 2);
    assert_eq!(prove(&http, &again, &owner.device).await, 204);
    assert_eq!(
        me(&laptop).await,
        401,
        "its earlier sign-in ended with that"
    );
    let laptop = again.clone();
    assert_eq!(told(&laptop).await.len(), 1, "the thief's alone");

    // A device added since is told however often it signs in, and signs no
    // earlier one out.
    let phone = SigningKey::generate();
    let address = format!("owner@{DOMAIN}");
    let listing = document_listing(&owner, &address, 2, &[phone.public()], &owner.recovery);
    assert_eq!(put_identity(&http, &again, &listing).await.status, 204);
    let named = Some(B64.encode(phone.public().to_vec()));
    let phones = token_of(&password_login_naming(&http, "owner", "old", named).await);
    assert_eq!(prove(&http, &phones, &phone).await, 204);
    assert_eq!(told(&laptop).await.len(), 2, "the phone too");
    for session in sessions(&phones).await {
        if session["proved"] == true && session["current"] == false {
            assert_eq!(end(&phones, &session["id"]).await, 403, "the laptop's");
        }
    }
    // The laptop, taken off the account but not erased, signed in to by
    // whoever has it now: told, also once they list it again, and ended by
    // the phone while it is off.
    let off = [owner.device.public()];
    let by = By::Password("owner", "old");
    let taken = taking_off(&http, &phones, &owner, &off, by).await;
    assert_eq!(taken.status, 204, "{:?}", taken.body);
    assert!(!word(&http, &owner, &off[0]).await.removed);
    let named = Some(B64.encode(owner.device.public().to_vec()));
    let found = async || {
        let made = password_login_naming(&http, "owner", "old", named.clone()).await;
        token_of(&made)
    };
    let first = found().await;
    assert_eq!(prove(&http, &first, &owner.device).await, 204);
    let listed = sessions(&phones).await;
    let of_laptop = listed.iter().find(|s| s["current"] == false).unwrap();
    assert_eq!(end(&phones, &of_laptop["id"]).await, 204);
    let listing = document_listing(&owner, &address, 4, &[phone.public()], &owner.recovery);
    assert_eq!(put_identity(&http, &phones, &listing).await.status, 204);
    let again = found().await;
    assert_eq!(prove(&http, &again, &owner.device).await, 204);
    let ids = told(&phones).await;
    assert_eq!(ids.len(), 2, "both sign-ins of the lost laptop");

    // Signed out meanwhile, the phone still hears of them, until it answers.
    let named = Some(B64.encode(phone.public().to_vec()));
    let phone_again = async || {
        let made = password_login_naming(&http, "owner", "old", named.clone()).await;
        let token = token_of(&made);
        assert_eq!(prove(&http, &token, &phone).await, 204);
        token
    };
    let phones = phone_again().await;
    assert_eq!(told(&phones).await.len(), 2);
    let seen = json!({ "ids": ids.iter().map(|n| n["id"].clone()).collect::<Vec<_>>() });
    let seen = http
        .post_json_as("/v1/account/notices/seen", &phones, seen)
        .await;
    assert_eq!(seen.status, 204);
    let phones = phone_again().await;
    assert!(told(&phones).await.is_empty());

    // However often someone signs in, a changed password is still told.
    let changed = password_change(&http, &again, "owner", "old", "new").await;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    sqlx::query(
        "INSERT INTO account_notices (name, kind, session)
         SELECT 'owner', 'sign-in', 'x' FROM generate_series(1, 21)",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    assert_eq!(told(&phones).await.len(), 20);
    // With the renewal that took the laptop off.
    assert_eq!(notices(&http, &phones, "password").await.len(), 2);
}

/// One answer is enough for all of a person's devices, but not one of
/// whoever signed in, nor of whoever has a device's sign-in without its key.
#[tokio::test]
async fn a_new_sign_in_is_answered_for_all_by_a_device_listed_before_it_alone() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    let (phone, tablet) = (SigningKey::generate(), SigningKey::generate());
    let address = format!("owner@{DOMAIN}");
    let list = async |version: u64, devices: &[PublicKey]| {
        let listing = document_listing(&owner, &address, version, devices, &owner.recovery);
        assert_eq!(put_identity(&http, &laptop, &listing).await.status, 204);
    };
    let sign_in = async |device: &SigningKey| {
        let named = Some(B64.encode(device.public().to_vec()));
        let token = token_of(&password_login_naming(&http, "owner", "pw", named).await);
        assert_eq!(prove(&http, &token, device).await, 204);
        token
    };
    list(2, &[phone.public()]).await;
    let phones = sign_in(&phone).await;
    let of_phone = notices(&http, &laptop, "sign-in").await;
    list(3, &[phone.public(), tablet.public()]).await;
    let tablets = sign_in(&tablet).await;

    let told = async |token: &str| notices(&http, token, "sign-in").await;
    let ids = |told: &[Value]| {
        told.iter()
            .map(|n| n["id"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    let answer = async |token: &str, by: &SigningKey, ids: &[i64], signed: &[i64]| {
        let server = moose_core::address::Host::parse(DOMAIN).unwrap();
        let signature = moose_core::account::sign_notice_answer(by, &server, signed);
        let body = json!({ "ids": ids, "signature": B64.encode(signature) });
        http.post_json_as("/v1/account/notices/seen", token, body)
            .await
            .status
    };
    let of_tablet = told(&phones).await;
    assert_eq!((of_phone.len(), of_tablet.len()), (1, 1));
    let both = ids(&told(&laptop).await);
    assert_eq!(both.len(), 2);

    // Neither the tablet itself, nor the phone for its own sign-in, answers
    // for the laptop.
    assert_eq!(answer(&tablets, &tablet, &both, &both).await, 204);
    assert_eq!(
        answer(&phones, &phone, &ids(&of_phone), &ids(&of_phone)).await,
        204
    );
    assert_eq!(told(&laptop).await.len(), 2);
    // Nor who has the phone's token and not its key, or an old signature.
    assert_eq!(
        answer(&phones, &tablet, &ids(&of_tablet), &ids(&of_tablet)).await,
        400
    );
    assert_eq!(
        answer(&phones, &phone, &ids(&of_tablet), &ids(&of_phone)).await,
        400
    );
    // Without a signature, as an app up to 0.15 answers, for the phone alone.
    let body = json!({ "ids": ids(&of_tablet) });
    let reply = http
        .post_json_as("/v1/account/notices/seen", &phones, body)
        .await;
    assert_eq!(reply.status, 204);
    assert!(told(&phones).await.is_empty());
    assert_eq!(told(&laptop).await.len(), 2);

    // The phone was there before the tablet.
    assert_eq!(answer(&phones, &phone, &both, &both).await, 204);
    assert_eq!(ids(&told(&laptop).await), ids(&of_phone));
    assert_eq!(answer(&laptop, &owner.device, &both, &both).await, 204);
    assert!(told(&laptop).await.is_empty());

    // A changed password is still told to each.
    let changed = password_change(&http, &tablets, "owner", "pw", "new").await;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    let change = ids(&notices(&http, &laptop, "password").await);
    assert_eq!(answer(&laptop, &owner.device, &change, &change).await, 204);
    assert!(notices(&http, &laptop, "password").await.is_empty());
    assert_eq!(notices(&http, &phones, "password").await.len(), 1);
}

/// A sign-in cut short leaves a session of the person's own device that
/// never showed its key, which would look like a stranger's from then on.
#[tokio::test]
async fn a_device_that_shows_its_key_ends_its_own_earlier_sign_ins_that_did_not() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    let phone = SigningKey::generate();
    let named = async |device: &SigningKey| {
        let device = Some(B64.encode(device.public().to_vec()));
        token_of(&password_login_naming(&http, "owner", "pw", device).await)
    };
    let me = async |token: &str| http.get_as("/v1/account/me", token).await.status;

    let cut_short = named(&phone).await;
    let phones = named(&phone).await;
    assert_eq!(me(&cut_short).await, 200, "a name alone ends nothing");
    assert_eq!(prove(&http, &phones, &phone).await, 204);
    assert_eq!(me(&cut_short).await, 401);
    assert_eq!((me(&phones).await, me(&laptop).await), (200, 200));

    // Someone who knows the password names the phone after it.
    let later = named(&phone).await;
    assert_eq!(prove(&http, &phones, &phone).await, 204);
    assert_eq!(me(&later).await, 200, "left for the person to see and end");
    let reply = http.get_as("/v1/account/sessions", &laptop).await;
    assert_eq!(reply.body["sessions"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn a_sign_in_that_named_no_device_is_told_by_the_one_that_showed_its_key() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    let phone = SigningKey::generate();
    let listing = document_listing(
        &owner,
        &format!("owner@{DOMAIN}"),
        2,
        &[phone.public()],
        &owner.recovery,
    );
    assert_eq!(put_identity(&http, &laptop, &listing).await.status, 204);
    let phones = token_of(&password_login(&http, "owner", "pw").await);
    let told = async || notices(&http, &laptop, "sign-in").await[0]["device_key"].clone();
    assert_eq!(told().await, Value::Null);
    let key = B64.encode(phone.public().to_vec());
    let named = json!({ "device_key": key });
    let reply = http.put_as("/v1/account/session", &phones, named).await;
    assert_eq!(reply.status, 200, "{:?}", reply.body);
    assert_eq!(told().await, Value::Null, "a name alone tells nothing");
    assert_eq!(prove(&http, &phones, &phone).await, 204);
    assert_eq!(told().await, json!(key));
}

#[tokio::test]
async fn a_device_back_by_a_link_is_named_in_the_notice_and_not_told_itself() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
    let (phone, tablet) = (SigningKey::generate(), SigningKey::generate());
    let listing = document_listing(
        &owner,
        &format!("owner@{DOMAIN}"),
        2,
        &[phone.public(), tablet.public()],
        &owner.recovery,
    );
    assert_eq!(put_identity(&http, &laptop, &listing).await.status, 204);
    let key = |device: &SigningKey| B64.encode(device.public().to_vec());
    let tablets = token_of(&password_login_naming(&http, "owner", "pw", Some(key(&tablet))).await);
    assert_eq!(prove(&http, &tablets, &tablet).await, 204);

    // The laptop links it under a key made for that.
    let under_key = SigningKey::generate();
    let under = key(&under_key);
    let reply = signin::links(&http, &laptop, &owner.device, &under_key.public()).await;
    let phones = token_of(&reply);
    let told = async |token: &str| notices(&http, token, "sign-in").await;
    assert_eq!(told(&tablets).await[0]["device_key"], json!(under));
    let named = json!({ "device_key": key(&phone) });
    let reply = http.put_as("/v1/account/session", &phones, named).await;
    assert_eq!(reply.status, 200, "{:?}", reply.body);
    assert_eq!(prove(&http, &phones, &phone).await, 204);
    assert_eq!(told(&tablets).await[0]["device_key"], json!(key(&phone)));
    let own = told(&phones).await;
    assert!(own.iter().all(|n| n["device_key"] != json!(key(&phone))));

    // Someone who read that key and signs in naming it is told all the same.
    let thief = password_login_naming(&http, "owner", "pw", Some(under.clone())).await;
    assert_eq!(thief.status, 200, "{:?}", thief.body);
    assert_eq!(prove(&http, &phones, &phone).await, 204);
    for token in [&phones, &tablets] {
        assert_eq!(told(token).await[0]["device_key"], json!(under));
    }
}

/// The new password is to be rid of whoever learned the old one: of the
/// other sessions only those stay that showed the key of a listed device.
#[tokio::test]
async fn a_password_change_ends_the_other_sessions_that_showed_no_listed_device_s_key() {
    let server = server().await;
    let http = Http::new(&server);
    let owner = Person::new();
    let made = password_register(&http, "owner", "old", &owner, claim(&server)).await;
    let laptop = token_of(&made);
    let (phone, stranger) = (SigningKey::generate(), SigningKey::generate());
    let sign_in = async |device: Option<&SigningKey>| {
        let device = device.map(|d| B64.encode(d.public().to_vec()));
        token_of(&password_login_naming(&http, "owner", "old", device).await)
    };
    let listing = document_listing(
        &owner,
        &format!("owner@{DOMAIN}"),
        2,
        &[phone.public()],
        &owner.recovery,
    );
    assert_eq!(put_identity(&http, &laptop, &listing).await.status, 204);
    let phones = sign_in(Some(&phone)).await;
    assert_eq!(prove(&http, &phones, &phone).await, 204);
    let unlisted = sign_in(Some(&stranger)).await;
    assert_eq!(prove(&http, &unlisted, &stranger).await, 204);
    let (nameless, claimed) = (sign_in(None).await, sign_in(Some(&phone)).await);

    let changed = password_change(&http, &laptop, "owner", "old", "new").await;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    let me = async |token: &str| http.get_as("/v1/account/me", token).await.status;
    assert_eq!(me(&laptop).await, 200);
    assert_eq!(me(&phones).await, 200);
    for (ended, which) in [
        (nameless, "names no device"),
        (unlisted, "of a device not listed"),
        (claimed, "names the phone without its key"),
    ] {
        assert_eq!(me(&ended).await, 401, "{which}");
    }
}

#[tokio::test]
async fn a_password_change_is_told_though_the_session_that_made_it_signs_out_meanwhile() {
    let (server, _owner, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let invited = json!({ "invite_code": B64.encode(b"code") });
    let person = Person::new();
    let ada = password_register(&http, "ada", "first", &person, invited).await;
    let hers = ada.body["token"].as_str().unwrap();
    assert_eq!(prove(&http, hers, &person.device).await, 204);
    let changed = password_change(&http, hers, "ada", "first", "old").await;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    let named = Some(B64.encode(person.device.public().to_vec()));
    let thief = password_login_naming(&http, "ada", "old", named).await;
    let thiefs = thief.body["token"].as_str().unwrap().to_owned();
    // Hold the key wrapped under the old password, so the change waits past
    // its check of the session, before it writes the notice.
    let mut hold = server.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM account_wraps WHERE name = 'ada' AND way = 'password' FOR UPDATE")
        .execute(&mut *hold)
        .await
        .unwrap();
    let changing = tokio::spawn({
        let http = Http::new(&server);
        let token = thiefs.clone();
        async move { password_change(&http, &token, "ada", "old", "new").await }
    });
    until_waiting(&server, 1).await;
    let leaving = tokio::spawn({
        let http = Http::new(&server);
        async move { http.post_as("/v1/account/sign-out", &thiefs).await }
    });
    until_waiting(&server, 2).await;
    hold.commit().await.unwrap();
    assert_eq!(changing.await.unwrap().status, 204);
    assert_eq!(leaving.await.unwrap().status, 204);
    assert_eq!(notices(&http, hers, "password").await.len(), 1);
}

/// Nobody hands the community to someone whose account the operator
/// suspended, whoever sends what they signed before.
#[tokio::test]
async fn a_suspended_account_is_not_offered_the_community_and_does_not_take_it() {
    use moose_core::community::{Community, entry_hash};
    use moose_proto::Message as _;
    use moose_server::operator;
    let (server, owner, mut client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let ada = Person::new();
    let invited = json!({ "invite_code": B64.encode(b"code") });
    password_register(&http, "ada", "pw", &ada, invited).await;
    joins(&server, &ada, signed_document(&http, "ada").await).await;
    let log = client.entries().await.unwrap();
    let root = entry_hash(&log[0]).to_vec();
    let offer = |log: &[Signed]| {
        let log = Community::replay(log).unwrap();
        Change::SetCommunity(log.offer(&owner.recovery, &ada.id()).unwrap())
    };

    operator::suspend(&server.pool, "ada").await.unwrap();
    let entry = client.entry(owner.signer(), offer(&log)).await;
    let refused = client.submit(entry).await.unwrap_err();
    assert!(refused.message.starts_with("Their account"), "{refused:?}");

    // Offered before, and accepted after, by way of a member.
    operator::resume(&server.pool, "ada").await.unwrap();
    let entry = client.entry(owner.signer(), offer(&log)).await;
    client.submit(entry).await.unwrap();
    operator::suspend(&server.pool, "ada").await.unwrap();
    let from = owner.id().to_vec();
    let take_over = Change::TakeOver(pb::TakeOver { from });
    let entry = client.entry(ada.signer(), take_over).await;
    let attestation = pb::Attestation {
        root_hash: root,
        head_sequence: client.head().await.sequence + 1,
        head_hash: entry_hash(&entry).to_vec(),
        created_at: now(),
        account: owner.id().to_vec(),
        device: owner.device.public().to_vec(),
    };
    let relay = pb::Relay {
        replaced: vec![],
        attester: owner.id().to_vec(),
        attestation: Some(
            owner
                .device
                .sign(Purpose::Vouch, attestation.encode_to_vec()),
        ),
    };
    // Apps take any other refusal of it for a server hiding changes.
    let refused = client.relay(entry.clone(), relay.clone()).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::RateLimited);

    operator::resume(&server.pool, "ada").await.unwrap();
    let document = signed_document(&http, "ada").await;
    let (mut hers, _) = Client::login_with(&server, &ada, document).await;
    hers.submit(entry).await.unwrap();
    let here = &server.app.config.domain;
    let refused = operator::delete(&server.pool, here, "ada", false).await;
    assert!(matches!(refused, Err(operator::Refusal::Owner(_))));
}
