//! Home accounts end to end: passwords (OPAQUE), admission, sessions, the
//! vault and the steps of an account by request, against a real PostgreSQL.
//!
//! Set MOOSE_TEST_DATABASE_URL as for the gateway tests.

#[path = "accounts/again.rs"]
mod again;
mod common;
#[path = "accounts/device_lock.rs"]
mod device_lock;
#[path = "accounts/limits.rs"]
mod limits;
#[path = "accounts/making.rs"]
mod making;
#[path = "accounts/notices.rs"]
mod notices;
#[path = "accounts/operator.rs"]
mod operator;
#[path = "accounts/renew.rs"]
mod renew;
#[path = "accounts/signin.rs"]
mod signin;
#[path = "accounts/vault.rs"]
mod vault;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::home::*;
use common::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use url::Url;

const ORIGIN: &str = "http://localhost";

async fn server() -> TestServer {
    server_with(|_| {}).await
}

async fn server_with(configure: impl FnOnce(&mut Config)) -> TestServer {
    TestServer::start_configured(fresh_database().await, |c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
        configure(c);
    })
    .await
}

/// A server that believes a proxy which network each request comes from.
async fn server_behind_a_proxy() -> TestServer {
    server_with(|c| c.behind_proxy = true).await
}

/// Somebody's account "owner" with the password "pw", at a server of its own.
async fn owner_at(server: &TestServer) -> (Http, Person, String) {
    let http = Http::new(server);
    let (owner, token) = register(&http, "owner", "pw", claim(server)).await;
    (http, owner, token)
}

/// A founded server, its owner's gateway connection, and an invite with
/// `max_uses` (0: unlimited) under `code`.
async fn founded_with_invite(code: &[u8], max_uses: u32) -> (TestServer, Person, Client) {
    let (server, owner, client) = founded_with(|c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
        c.behind_proxy = true;
    })
    .await;
    let client = with_invite(client, &owner, code, max_uses).await;
    (server, owner, client)
}

async fn with_invite(mut client: Client, by: &Person, code: &[u8], max_uses: u32) -> Client {
    let change = Change::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        expires_at: 0,
        max_uses,
        ..Default::default()
    });
    let entry = client.entry(by.signer(), change).await;
    client.submit(entry).await.unwrap();
    client
}

/// Has `person` join the community by the invite `code`.
async fn joins(server: &TestServer, person: &Person, code: &[u8]) {
    let (mut client, _) = Client::login(server, person).await;
    let entry = client.entry(person.signer(), join(person, code)).await;
    client.submit(entry).await.unwrap();
}

/// A server that has the account "owner" with the password "pw" on a laptop
/// and a phone, both signed in.
struct Two {
    server: TestServer,
    /// Whose requests come from many networks.
    http: Http,
    /// At the laptop.
    owner: Person,
    /// The same person at the phone.
    at_phone: Person,
    laptop: String,
    phone: String,
}

impl Two {
    async fn new() -> Self {
        let server = server_behind_a_proxy().await;
        let http = Http::spread(&server);
        let (mut owner, laptop) = register(&http, "owner", "pw", claim(&server)).await;
        let (at_phone, phone) = another_at(&http, &laptop, &mut owner).await;
        Self {
            server,
            http,
            owner,
            at_phone,
            laptop,
            phone,
        }
    }

    fn phone_key(&self) -> PublicKey {
        self.at_phone.device.public()
    }

    async fn sql(&self, query: &'static str) {
        sql(&self.server, query).await;
    }

    async fn read<T>(&self, query: &'static str) -> T
    where
        T: Send + Unpin + sqlx::Type<sqlx::Postgres> + for<'r> sqlx::Decode<'r, sqlx::Postgres>,
    {
        let read = sqlx::query_scalar(query).fetch_one(&self.server.pool);
        read.await.unwrap()
    }
}

/// The hash a session or a ticket is stored under.
fn hash_of(token: &str) -> Vec<u8> {
    Sha256::digest(B64.decode(token).unwrap()).to_vec()
}

/// What `reply` was refused with.
fn refusal(reply: &HttpReply) -> (u16, &str) {
    (reply.status, reply.code())
}
