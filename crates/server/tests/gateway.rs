//! The gateway end to end, against a real PostgreSQL.
//!
//! Set COMVOIP_TEST_DATABASE_URL to a server URL whose user may create
//! databases (`eval "$(scripts/test-db.sh)"` starts one). Each test makes
//! its own `comvoip_test_*` database and leaves it in place; drop those
//! databases when done.

use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use comvoip_core::address::Address;
use comvoip_core::community::{Community, invite_code_hash, sign_attestation, sign_entry};
use comvoip_core::identity::{
    DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
};
use comvoip_core::keys::{PublicKey, Purpose, SigningKey};
use comvoip_proto::Message;
use comvoip_proto::v1::{
    self as pb, ErrorCode, Signed, client_frame::Request, community_entry::Change,
    response::Result as Reply, server_frame::Frame,
};
use comvoip_server::config::Config;
use futures_util::{SinkExt, StreamExt};
use sqlx::PgPool;
use tokio_tungstenite::tungstenite::Message as WsMessage;

const DOMAIN: &str = "chat.example";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

// -- A server per test ------------------------------------------------------

struct TestServer {
    addr: SocketAddr,
    pool: PgPool,
    claim_token: Option<String>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

async fn fresh_database() -> PgPool {
    let admin_url = std::env::var("COMVOIP_TEST_DATABASE_URL")
        .expect("set COMVOIP_TEST_DATABASE_URL to a PostgreSQL URL that may create databases (scripts/test-db.sh)");
    let admin = PgPool::connect(&admin_url)
        .await
        .expect("connect to the test database server");
    let name = format!(
        "comvoip_test_{:016x}",
        u64::from_le_bytes(comvoip_server::random_bytes())
    );
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&admin)
        .await
        .unwrap();
    let url = match admin_url.rsplit_once('/') {
        Some((base, _)) => format!("{base}/{name}"),
        None => panic!("COMVOIP_TEST_DATABASE_URL needs a database path"),
    };
    comvoip_server::db::connect(&url).await.unwrap()
}

impl TestServer {
    async fn start() -> Self {
        Self::start_on(fresh_database().await).await
    }

    async fn start_on(pool: PgPool) -> Self {
        Self::start_with(pool, std::time::Duration::from_secs(120)).await
    }

    async fn start_with(pool: PgPool, idle_timeout: std::time::Duration) -> Self {
        Self::start_configured(pool, |config| config.idle_timeout = idle_timeout).await
    }

    async fn start_configured(pool: PgPool, configure: impl FnOnce(&mut Config)) -> Self {
        let mut config = Config::from_lookup(|name| match name {
            "COMVOIP_DOMAIN" => Some(DOMAIN.into()),
            "COMVOIP_DATABASE_URL" => Some("unused".into()),
            "COMVOIP_LISTEN" => Some("127.0.0.1:0".into()),
            _ => None,
        })
        .unwrap();
        configure(&mut config);
        let started = comvoip_server::start_with_pool(config, pool.clone())
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let app = started.app.clone();
        let task = tokio::spawn(async move {
            comvoip_server::serve(listener, app, async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
        });
        TestServer {
            addr,
            pool,
            claim_token: started.claim_token,
            stop: Some(stop),
            task,
        }
    }

    /// Stops this server and starts another on the same database.
    async fn restart(mut self) -> Self {
        let _ = self.stop.take().unwrap().send(());
        self.task.abort();
        Self::start_on(self.pool.clone()).await
    }
}

// -- People and their connections -----------------------------------------

struct Person {
    identity: SigningKey,
    device: SigningKey,
    recovery: RecoveryKey,
}

impl Person {
    fn new() -> Self {
        Self {
            identity: SigningKey::generate(),
            device: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
        }
    }

    fn id(&self) -> PublicKey {
        self.identity.public()
    }

    fn document(&self, version: u64, revoked: Vec<PublicKey>) -> Signed {
        sign_document(
            &self.identity,
            &DocumentContent {
                recovery: self.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![issue_device_certificate(
                    &self.identity,
                    self.device.public(),
                    "Laptop",
                    1,
                )],
                revoked,
                version,
            },
        )
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    socket: Socket,
    next_id: u64,
    events: Vec<pb::Event>,
}

impl Client {
    async fn open(server: &TestServer) -> (Self, pb::Challenge) {
        Client::open_from(server, None).await
    }

    /// Opens a connection, as a proxy would forward it for `forwarded_for`.
    async fn open_from(server: &TestServer, forwarded_for: Option<&str>) -> (Self, pb::Challenge) {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut request = format!("ws://{}/v1/gateway", server.addr)
            .into_client_request()
            .unwrap();
        if let Some(address) = forwarded_for {
            request
                .headers_mut()
                .insert("x-forwarded-for", address.parse().unwrap());
        }
        let (socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        let mut client = Client {
            socket,
            next_id: 1,
            events: Vec::new(),
        };
        let Frame::Challenge(challenge) = client.frame().await else {
            panic!("expected a challenge first")
        };
        (client, challenge)
    }

    /// Signs in with `document` and the person's device.
    async fn login_with(
        server: &TestServer,
        person: &Person,
        document: Signed,
    ) -> (Self, Result<pb::Ready, pb::Error>) {
        Client::login_from(server, person, document, None).await
    }

    async fn login_from(
        server: &TestServer,
        person: &Person,
        document: Signed,
        forwarded_for: Option<&str>,
    ) -> (Self, Result<pb::Ready, pb::Error>) {
        let (mut client, challenge) = Client::open_from(server, forwarded_for).await;
        let signature = person.device.sign(
            Purpose::LoginChallenge,
            pb::LoginChallenge {
                nonce: challenge.nonce,
                server_name: challenge.server_name,
            }
            .encode_to_vec(),
        );
        let auth = pb::Auth {
            identity_document: Some(document),
            device_key: person.device.public().to_vec(),
            challenge_signature: Some(signature),
        };
        let result = match client.request(Request::Auth(auth)).await {
            Ok(Reply::Ready(ready)) => Ok(ready),
            Ok(other) => panic!("unexpected reply {other:?}"),
            Err(e) => Err(e),
        };
        (client, result)
    }

    async fn login(server: &TestServer, person: &Person) -> (Self, pb::Ready) {
        let (client, ready) = Client::login_with(server, person, person.document(1, vec![])).await;
        (client, ready.unwrap())
    }

    async fn frame(&mut self) -> Frame {
        let bytes = loop {
            let message =
                tokio::time::timeout(std::time::Duration::from_secs(10), self.socket.next())
                    .await
                    .expect("a frame within 10 s")
                    .expect("the connection stays open")
                    .unwrap();
            match message {
                WsMessage::Binary(bytes) => break bytes,
                WsMessage::Pong(_) => continue,
                other => panic!("expected a binary frame, got {other:?}"),
            }
        };
        pb::ServerFrame::decode(bytes.as_ref())
            .unwrap()
            .frame
            .unwrap()
    }

    /// Sends a request and returns its reply, keeping events that arrive
    /// meanwhile.
    async fn request(&mut self, request: Request) -> Result<Reply, pb::Error> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = pb::ClientFrame {
            request_id: id,
            request: Some(request),
        };
        self.socket
            .send(WsMessage::Binary(frame.encode_to_vec().into()))
            .await
            .unwrap();
        loop {
            match self.frame().await {
                Frame::Response(r) if r.request_id == id => {
                    return match r.result.unwrap() {
                        Reply::Error(e) => Err(e),
                        other => Ok(other),
                    };
                }
                Frame::Event(e) => self.events.push(e),
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    async fn submit(&mut self, entry: Signed) -> Result<pb::EntryAccepted, pb::Error> {
        self.submit_with_token(entry, "").await
    }

    async fn submit_with_token(
        &mut self,
        entry: Signed,
        token: &str,
    ) -> Result<pb::EntryAccepted, pb::Error> {
        let request = Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(entry),
            claim_token: token.into(),
        });
        self.request(request).await.map(|r| match r {
            Reply::EntryAccepted(a) => a,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    async fn head(&mut self) -> pb::Head {
        match self
            .request(Request::GetHead(pb::GetHead {}))
            .await
            .unwrap()
        {
            Reply::Head(h) => h,
            other => panic!("unexpected reply {other:?}"),
        }
    }

    async fn entries(&mut self) -> Result<Vec<Signed>, pb::Error> {
        let request = Request::GetEntries(pb::GetEntries {
            after: 0,
            from_start: true,
            limit: 0,
        });
        self.request(request).await.map(|r| match r {
            Reply::Entries(e) => e.entries,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    /// Signs `change` by `author` on top of the server's current head.
    async fn entry(&mut self, author: &SigningKey, change: Change) -> Signed {
        let head = self.head().await;
        sign_entry(
            author,
            head.sequence + 1,
            Some(head.hash.try_into().unwrap()),
            now(),
            change,
        )
    }
}

fn code(e: &pb::Error) -> ErrorCode {
    ErrorCode::try_from(e.code).unwrap()
}

fn found(owner: &Person) -> Signed {
    let change = Change::Found(pb::Found {
        name: "Friends".into(),
        owner_document: Some(owner.document(1, vec![])),
    });
    sign_entry(&owner.identity, 0, None, now(), change)
}

fn invite(code: &[u8]) -> Change {
    Change::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        expires_at: 0,
        max_uses: 0,
    })
}

fn join(person: &Person, code: &[u8]) -> Change {
    Change::Join(pb::Join {
        invite_code: code.to_vec(),
        identity_document: Some(person.document(1, vec![])),
    })
}

/// A founded server with its owner signed in.
async fn founded() -> (TestServer, Person, Client) {
    let server = TestServer::start().await;
    let owner = Person::new();
    let (mut client, ready) = Client::login(&server, &owner).await;
    assert!(ready.needs_founding);
    let token = server.claim_token.clone().unwrap();
    client
        .submit_with_token(found(&owner), &token)
        .await
        .unwrap();
    (server, owner, client)
}

// -- Tests ----------------------------------------------------------------

#[tokio::test]
async fn founding_needs_the_claim_token_once_and_the_log_survives_a_restart() {
    let server = TestServer::start().await;
    let owner = Person::new();
    let (mut client, ready) = Client::login(&server, &owner).await;
    assert!(ready.needs_founding && !ready.member);

    let err = client
        .submit_with_token(found(&owner), "wrong")
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    let first = found(&owner);
    let token = server.claim_token.clone().unwrap();
    let accepted = client
        .submit_with_token(first.clone(), &token)
        .await
        .unwrap();
    assert_eq!(accepted.sequence, 0);
    // A repeat of the same entry is accepted again, not stored twice.
    assert_eq!(
        client
            .submit_with_token(first.clone(), &token)
            .await
            .unwrap()
            .sequence,
        0
    );

    let general = client
        .entry(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "general".into(),
                ..Default::default()
            }),
        )
        .await;
    client.submit(general).await.unwrap();
    let head = client.head().await;

    let server = server.restart().await;
    assert_eq!(server.claim_token, None);
    let (mut client, ready) = Client::login(&server, &owner).await;
    assert!(ready.member && !ready.needs_founding);
    assert_eq!(ready.head.unwrap(), head);
    let entries = client.entries().await.unwrap();
    assert_eq!(Community::replay(&entries).unwrap().channels.len(), 1);
}

#[tokio::test]
async fn a_new_member_joins_by_invite_and_members_see_it_happen() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client
        .entry(&owner.identity, invite(b"welcome"))
        .await;
    owner_client.submit(entry).await.unwrap();

    let alice = Person::new();
    let (mut alice_client, ready) = Client::login(&server, &alice).await;
    assert!(!ready.member);
    let outsider = Person::new();
    let (mut outsider_client, _) = Client::login(&server, &outsider).await;
    let preview = match alice_client
        .request(Request::PreviewInvite(pb::PreviewInvite {
            code_hash: invite_code_hash(b"welcome").to_vec(),
        }))
        .await
        .unwrap()
    {
        Reply::InvitePreview(p) => p,
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(
        (preview.name.as_str(), preview.member_count),
        ("Friends", 1)
    );
    let missing = alice_client
        .request(Request::PreviewInvite(pb::PreviewInvite {
            code_hash: invite_code_hash(b"nope").to_vec(),
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&missing), ErrorCode::NotFound);
    // The log is for members only.
    assert_eq!(
        code(&alice_client.entries().await.unwrap_err()),
        ErrorCode::NotAMember
    );

    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"welcome"))
        .await;
    alice_client.submit(entry.clone()).await.unwrap();
    let entries = alice_client.entries().await.unwrap();
    let replayed = Community::replay(&entries).unwrap();
    assert!(replayed.is_member(&alice.id()));
    assert_eq!(replayed.root_hash.to_vec(), preview.root_hash);

    // The owner's connection hears of the join.
    owner_client.head().await;
    let appended: Vec<_> = owner_client
        .events
        .iter()
        .filter_map(|e| match &e.event {
            Some(pb::event::Event::EntryAppended(s)) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert!(appended.contains(&entry));
    // Someone who is not a member hears nothing.
    outsider_client.head().await;
    assert!(outsider_client.events.is_empty());
}

#[tokio::test]
async fn a_login_must_answer_this_challenge_with_a_listed_device() {
    let server = TestServer::start().await;
    let alice = Person::new();

    // Signed over another server's name.
    let (mut client, challenge) = Client::open(&server).await;
    let signature = alice.device.sign(
        Purpose::LoginChallenge,
        pb::LoginChallenge {
            nonce: challenge.nonce,
            server_name: "other.example".into(),
        }
        .encode_to_vec(),
    );
    let auth = pb::Auth {
        identity_document: Some(alice.document(1, vec![])),
        device_key: alice.device.public().to_vec(),
        challenge_signature: Some(signature),
    };
    assert_eq!(
        code(&client.request(Request::Auth(auth)).await.unwrap_err()),
        ErrorCode::BadSignature
    );

    // A device the document does not list.
    let stranger = Person {
        device: SigningKey::generate(),
        ..Person::new()
    };
    let foreign = alice.document(1, vec![]);
    let (_, result) = Client::login_with(&server, &stranger, foreign).await;
    assert_eq!(code(&result.unwrap_err()), ErrorCode::DeviceRevoked);

    // Once a newer document revokes the device, presenting the older one
    // does not bring it back.
    Client::login(&server, &alice).await;
    let revoking = sign_document(
        &alice.identity,
        &DocumentContent {
            recovery: alice.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![],
            revoked: vec![alice.device.public()],
            version: 2,
        },
    );
    let (_, result) = Client::login_with(&server, &alice, revoking).await;
    assert_eq!(code(&result.unwrap_err()), ErrorCode::DeviceRevoked);
    let (_, result) = Client::login_with(&server, &alice, alice.document(1, vec![])).await;
    assert_eq!(code(&result.unwrap_err()), ErrorCode::DeviceRevoked);
}

#[tokio::test]
async fn entries_must_be_the_signers_own_recent_and_on_the_head() {
    let (server, owner, mut owner_client) = founded().await;
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;

    // Alice relays an entry signed by the owner.
    let entry = owner_client.entry(&owner.identity, invite(b"x")).await;
    assert_eq!(
        code(&alice_client.submit(entry).await.unwrap_err()),
        ErrorCode::NotPermitted
    );

    // An hour off the server's clock.
    let head = owner_client.head().await;
    let late = sign_entry(
        &owner.identity,
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now() - 3600,
        invite(b"y"),
    );
    assert_eq!(
        code(&owner_client.submit(late).await.unwrap_err()),
        ErrorCode::Clock
    );

    // Two entries on one head: the second is stale.
    let a = owner_client.entry(&owner.identity, invite(b"a")).await;
    let b = owner_client.entry(&owner.identity, invite(b"b")).await;
    owner_client.submit(a).await.unwrap();
    assert_eq!(
        code(&owner_client.submit(b).await.unwrap_err()),
        ErrorCode::StaleHead
    );

    // A refused change names a reason a person can act on.
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"never made"))
        .await;
    let err = alice_client.submit(entry).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotFound);
    assert!(!err.reference.is_empty());
}

#[tokio::test]
async fn a_ban_shuts_out_the_member_and_their_network_until_a_new_invite() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(&owner.identity, invite(b"old")).await;
    owner_client.submit(entry).await.unwrap();
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"old"))
        .await;
    alice_client.submit(entry).await.unwrap();

    let ban = Change::Ban(pb::Ban {
        member: alice.id().to_vec(),
        reason: "spam".into(),
    });
    let entry = owner_client.entry(&owner.identity, ban).await;
    owner_client.submit(entry).await.unwrap();
    let (_, result) = Client::login_with(&server, &alice, alice.document(1, vec![])).await;
    assert_eq!(code(&result.unwrap_err()), ErrorCode::Banned);

    // Bob connects from the same network (all tests run on 127.0.0.1).
    let bob = Person::new();
    let (mut bob_client, _) = Client::login(&server, &bob).await;
    let entry = bob_client.entry(&bob.identity, join(&bob, b"old")).await;
    assert_eq!(
        code(&bob_client.submit(entry).await.unwrap_err()),
        ErrorCode::Banned
    );
    let entry = owner_client.entry(&owner.identity, invite(b"new")).await;
    owner_client.submit(entry).await.unwrap();
    let entry = bob_client.entry(&bob.identity, join(&bob, b"new")).await;
    bob_client.submit(entry).await.unwrap();
}

#[tokio::test]
async fn a_member_attests_only_a_head_this_server_holds() {
    let (server, owner, mut owner_client) = founded().await;
    let entries = owner_client.entries().await.unwrap();
    let mut state = Community::replay(&entries).unwrap();
    let attest = |signed| {
        Request::Attest(pb::Attest {
            attestation: Some(signed),
        })
    };
    owner_client
        .request(attest(sign_attestation(&owner.identity, &state, now())))
        .await
        .unwrap();

    state.head_hash = [9; 32];
    let err = owner_client
        .request(attest(sign_attestation(&owner.identity, &state, now())))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleHead);

    let stranger = Person::new();
    let (mut client, _) = Client::login(&server, &stranger).await;
    let err = client
        .request(attest(sign_attestation(&stranger.identity, &state, now())))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotAMember);
}

#[tokio::test]
async fn sign_ins_from_one_address_are_rate_limited() {
    let server = TestServer::start().await;
    let alice = Person::new();
    let mut limited = None;
    for _ in 0..25 {
        let (_, result) = Client::login_with(&server, &alice, alice.document(1, vec![])).await;
        if let Err(e) = result {
            limited = Some(e);
            break;
        }
    }
    let e = limited.expect("a refusal within 25 sign-ins");
    assert_eq!(code(&e), ErrorCode::RateLimited);
    assert!(e.message.starts_with("Slow down. Try again in"));
}

#[tokio::test]
async fn entries_are_refused_past_five_minutes_from_the_servers_clock() {
    let (_server, owner, mut owner_client) = founded().await;
    let head = owner_client.head().await;
    let at = |offset: u64, code_: &[u8]| {
        sign_entry(
            &owner.identity,
            head.sequence + 1,
            Some(head.hash.clone().try_into().unwrap()),
            now() + offset,
            invite(code_),
        )
    };
    // Six minutes ahead: refused, and nothing is stored.
    let err = owner_client.submit(at(360, b"six")).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Clock);
    assert_eq!(owner_client.head().await, head);
    // Four minutes ahead: within the bound.
    owner_client.submit(at(240, b"four")).await.unwrap();
}

fn identity_updates(client: &Client) -> usize {
    client
        .events
        .iter()
        .filter(|e| matches!(e.event, Some(pb::event::Event::IdentityUpdated(_))))
        .count()
}

#[tokio::test]
async fn only_a_members_newer_document_reaches_other_members_once() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(&owner.identity, invite(b"in")).await;
    owner_client.submit(entry).await.unwrap();
    let publish = |document| {
        Request::PublishIdentity(pb::PublishIdentity {
            identity_document: Some(document),
        })
    };

    let stranger = Person::new();
    let (mut stranger_client, _) = Client::login(&server, &stranger).await;
    let err = stranger_client
        .request(publish(stranger.document(2, vec![])))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotAMember);

    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"in"))
        .await;
    alice_client.submit(entry).await.unwrap();
    // Her own document again changes nothing and tells no one.
    alice_client
        .request(publish(alice.document(1, vec![])))
        .await
        .unwrap();
    // Someone else's document is refused.
    let err = alice_client
        .request(publish(owner.document(2, vec![])))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::NotPermitted);
    alice_client
        .request(publish(alice.document(2, vec![])))
        .await
        .unwrap();
    alice_client
        .request(publish(alice.document(2, vec![])))
        .await
        .unwrap();

    owner_client.head().await;
    assert_eq!(identity_updates(&owner_client), 1);
}

#[tokio::test]
async fn requests_are_limited_per_connection() {
    let (_server, _owner, mut owner_client) = founded().await;
    let mut refused = None;
    for _ in 0..70 {
        if let Err(e) = owner_client.request(Request::GetHead(pb::GetHead {})).await {
            refused = Some(e);
            break;
        }
    }
    assert_eq!(
        code(&refused.expect("a refusal within 70 requests")),
        ErrorCode::RateLimited
    );
}

#[tokio::test]
async fn a_page_of_entries_holds_at_most_500() {
    let owner = Person::new();
    let mut entries = vec![found(&owner)];
    let mut state = Community::replay(&entries).unwrap();
    for n in 0..500u32 {
        let entry = sign_entry(
            &owner.identity,
            state.head_sequence + 1,
            Some(state.head_hash),
            now(),
            invite(&n.to_le_bytes()),
        );
        state.apply(&entry).unwrap();
        entries.push(entry);
    }
    let pool = fresh_database().await;
    for (sequence, entry) in entries.iter().enumerate() {
        sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES ($1, $2, $3)")
            .bind(sequence as i64)
            .bind(comvoip_core::community::entry_hash(entry).as_slice())
            .bind(entry.encode_to_vec())
            .execute(&pool)
            .await
            .unwrap();
    }
    let server = TestServer::start_on(pool).await;
    let (mut client, _) = Client::login(&server, &owner).await;
    let request = Request::GetEntries(pb::GetEntries {
        after: 0,
        from_start: true,
        limit: 1000,
    });
    let Ok(Reply::Entries(page)) = client.request(request).await else {
        panic!("expected entries")
    };
    assert_eq!(page.entries.len(), 500);
    assert_eq!(page.head.unwrap().sequence, 500);
}

#[tokio::test]
async fn pings_keep_a_connection_open_and_silence_closes_it() {
    let server =
        TestServer::start_with(fresh_database().await, std::time::Duration::from_secs(2)).await;
    let alice = Person::new();
    let (mut client, _) = Client::login(&server, &alice).await;
    for _ in 0..4 {
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        client
            .socket
            .send(WsMessage::Ping(vec![1].into()))
            .await
            .unwrap();
    }
    // 3.2 s of pings, past the 2 s timeout: still open.
    client.head().await;
    // Then silence: the server closes the connection.
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match client.socket.next().await {
                Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the server closes a silent connection");
}

#[tokio::test]
async fn an_append_lost_to_a_database_outage_leaves_no_gap() {
    let (server, owner, mut owner_client) = founded().await;
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    // Inserts into the log now take 2 seconds, leaving time to cut the
    // database off in the middle of one.
    sqlx::query(
        "CREATE FUNCTION slow_insert() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN PERFORM pg_sleep(2); RETURN NEW; END $$",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER slow BEFORE INSERT ON governance_log FOR EACH ROW EXECUTE FUNCTION slow_insert()")
        .execute(&server.pool)
        .await
        .unwrap();
    let admin = PgPool::connect(&std::env::var("COMVOIP_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let cut = {
        let admin = admin.clone();
        let database = database.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            sqlx::query(&format!(
                "ALTER DATABASE {database} ALLOW_CONNECTIONS false"
            ))
            .execute(&admin)
            .await
            .unwrap();
            sqlx::query(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1",
            )
            .bind(&database)
            .execute(&admin)
            .await
            .unwrap();
        })
    };
    let entry = owner_client.entry(&owner.identity, invite(b"lost")).await;
    let err = owner_client.submit(entry).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Internal);
    cut.await.unwrap();
    // While the database is still unreachable, the head has not moved.
    assert_eq!(owner_client.head().await.sequence, 0);

    sqlx::query(&format!("ALTER DATABASE {database} ALLOW_CONNECTIONS true"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = comvoip_server::db::connect(&format!(
        "{}/{database}",
        std::env::var("COMVOIP_TEST_DATABASE_URL")
            .unwrap()
            .rsplit_once('/')
            .unwrap()
            .0
    ))
    .await
    .unwrap();
    sqlx::query("DROP TRIGGER slow ON governance_log")
        .execute(&pool)
        .await
        .unwrap();
    let entry = owner_client.entry(&owner.identity, invite(b"kept")).await;
    assert_eq!(owner_client.submit(entry).await.unwrap().sequence, 1);
    let sequences: Vec<i64> =
        sqlx::query_scalar("SELECT sequence FROM governance_log ORDER BY sequence")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(sequences, vec![0, 1]);
}

#[tokio::test]
async fn an_append_stored_without_its_acknowledgement_is_picked_up_from_the_table() {
    let (server, owner, mut owner_client) = founded().await;
    // The table moves ahead of the server's state, as when a commit lands
    // and its acknowledgement is lost.
    let landed = owner_client.entry(&owner.identity, invite(b"landed")).await;
    sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES (1, $1, $2)")
        .bind(comvoip_core::community::entry_hash(&landed).as_slice())
        .bind(landed.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let clash = owner_client.entry(&owner.identity, invite(b"clash")).await;
    owner_client.submit(clash).await.unwrap_err();
    // The failed append re-reads the table: the head is the stored entry,
    // and the next append follows it.
    let head = owner_client.head().await;
    assert_eq!(head.sequence, 1);
    assert_eq!(
        head.hash,
        comvoip_core::community::entry_hash(&landed).to_vec()
    );
    let next = owner_client.entry(&owner.identity, invite(b"next")).await;
    assert_eq!(owner_client.submit(next).await.unwrap().sequence, 2);
}

#[tokio::test]
async fn an_entry_whose_commit_landed_unacknowledged_is_accepted_and_announced() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(&owner.identity, invite(b"in")).await;
    owner_client.submit(entry).await.unwrap();
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"in"))
        .await;
    alice_client.submit(entry).await.unwrap();

    let landed = owner_client.entry(&owner.identity, invite(b"landed")).await;
    sqlx::query("INSERT INTO governance_log (sequence, hash, entry) VALUES (3, $1, $2)")
        .bind(comvoip_core::community::entry_hash(&landed).as_slice())
        .bind(landed.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    // The insert fails on the stored row; the re-read finds this very entry.
    assert_eq!(
        owner_client.submit(landed.clone()).await.unwrap().sequence,
        3
    );
    alice_client.head().await;
    let announced = alice_client
        .events
        .iter()
        .any(|e| matches!(&e.event, Some(pb::event::Event::EntryAppended(s)) if *s == landed));
    assert!(announced, "members hear of the entry");
}

#[tokio::test]
async fn a_removed_members_attestation_is_not_kept() {
    let (server, owner, mut owner_client) = founded().await;
    let entry = owner_client.entry(&owner.identity, invite(b"in")).await;
    owner_client.submit(entry).await.unwrap();
    let alice = Person::new();
    let (mut alice_client, _) = Client::login(&server, &alice).await;
    let entry = alice_client
        .entry(&alice.identity, join(&alice, b"in"))
        .await;
    alice_client.submit(entry).await.unwrap();
    let state = Community::replay(&alice_client.entries().await.unwrap()).unwrap();
    // Storing an attestation now takes a second, so the ban arrives meanwhile.
    sqlx::query(
        "CREATE FUNCTION slow_attest() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN PERFORM pg_sleep(1); RETURN NEW; END $$",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER slow BEFORE INSERT ON attestations FOR EACH ROW EXECUTE FUNCTION slow_attest()")
        .execute(&server.pool)
        .await
        .unwrap();
    let ban = owner_client
        .entry(
            &owner.identity,
            Change::Ban(pb::Ban {
                member: alice.id().to_vec(),
                reason: String::new(),
            }),
        )
        .await;
    let attest = Request::Attest(pb::Attest {
        attestation: Some(sign_attestation(&alice.identity, &state, now())),
    });
    let banning = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        owner_client.submit(ban).await
    };
    let (_, banned) = tokio::join!(alice_client.request(attest), banning);
    banned.unwrap();
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM attestations WHERE signer = $1")
        .bind(alice.id().as_bytes().as_slice())
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(kept, 0, "a removed member's attestation is kept");
}

#[tokio::test]
async fn sign_ins_are_limited_per_network_behind_a_proxy() {
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.behind_proxy = true).await;
    let alice = Person::new();
    let mut refused_at = None;
    for n in 0..25 {
        // A different address in one /64 each time.
        let address = format!("2001:db8:1:2::{:x}", n + 1);
        let (_, result) =
            Client::login_from(&server, &alice, alice.document(1, vec![]), Some(&address)).await;
        if result.is_err() {
            refused_at = Some(n);
            break;
        }
    }
    assert!(refused_at.is_some(), "one /64 shares one limit");
    let (_, result) = Client::login_from(
        &server,
        &alice,
        alice.document(1, vec![]),
        Some("2001:db8:9::1"),
    )
    .await;
    result.unwrap();
}

#[tokio::test]
async fn presence_is_kept_only_for_members() {
    let (server, owner, _owner_client) = founded().await;
    let stranger = Person::new();
    Client::login(&server, &stranger).await;
    let rows: Vec<Vec<u8>> = sqlx::query_scalar("SELECT identity_key FROM member_presence")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert!(!rows.contains(&stranger.id().to_vec()));
    // The owner signed in before founding, so is recorded at the next sign-in.
    Client::login(&server, &owner).await;
    let rows: Vec<Vec<u8>> = sqlx::query_scalar("SELECT identity_key FROM member_presence")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert!(rows.contains(&owner.id().to_vec()));
}
