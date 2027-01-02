//! The harness the server's integration tests share: a server on a fresh
//! database per test, people with identities, and gateway connections.
#![allow(dead_code, unused_imports)]

pub use std::net::SocketAddr;
pub use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use futures_util::{SinkExt, StreamExt};
pub use moose_core::address::Address;
pub use moose_core::community::{
    Community, entry_hash, invite_code_hash, sign_attestation, sign_entry,
};
pub use moose_core::identity::{
    DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
};
pub use moose_core::keys::{PublicKey, Purpose, SigningKey};
pub use moose_proto::Message;
pub use moose_proto::v1::{
    self as pb, ErrorCode, Signed, client_frame::Request, community_entry::Change,
    response::Result as Reply, server_frame::Frame,
};
pub use moose_server::config::Config;
pub use sqlx::PgPool;
pub use tokio_tungstenite::tungstenite::Message as WsMessage;

pub use moose_e2ee::encryption::{Device, Group, Head, Readers};

pub mod kept;
pub mod sets;
pub mod tokens;
pub mod unanswered;

pub const DOMAIN: &str = "chat.example";

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

// -- A server per test ------------------------------------------------------

pub struct TestServer {
    pub addr: SocketAddr,
    pub pool: PgPool,
    pub claim_token: Option<String>,
    pub app: std::sync::Arc<moose_server::App>,
    pub stop: Option<tokio::sync::oneshot::Sender<()>>,
    pub task: tokio::task::JoinHandle<()>,
}

/// A fresh folder for a test server's files, under the system's temporary
/// folder.
pub fn media_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "moose_media_{:016x}",
        u64::from_le_bytes(moose_server::random_bytes())
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// How long tests wait for a connection to the database.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(120);

/// A new database with the schema: a copy of one that was migrated once, which
/// takes a hundredth of the time all migrations do.
pub async fn fresh_database() -> PgPool {
    let url = new_database(Some(&migrated_template().await)).await;
    // As many connections as a server has, but waited for longer than its 5
    // seconds: a busy machine isn't what a test is about.
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(20)
        .acquire_timeout(PATIENCE)
        .connect(&url)
        .await
        .unwrap()
}

/// The URL of a new database without a schema.
pub async fn empty_database() -> String {
    new_database(None).await
}

async fn test_databases() -> (String, PgPool) {
    let url = std::env::var("MOOSE_TEST_DATABASE_URL")
        .expect("set MOOSE_TEST_DATABASE_URL to a PostgreSQL URL that may create databases (scripts/test-db.sh)");
    let admin = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(PATIENCE)
        .connect(&url)
        .await
        .expect("connect to the test database server");
    let (base, _) = url
        .rsplit_once('/')
        .expect("MOOSE_TEST_DATABASE_URL needs a database path");
    (base.to_owned(), admin)
}

/// Its name says whose it is, so that whoever ran the process can drop it.
async fn new_database(template: Option<&str>) -> String {
    let (base, admin) = test_databases().await;
    let name = format!(
        "moose_test_{}_{:016x}",
        std::process::id(),
        u64::from_le_bytes(moose_server::random_bytes())
    );
    let from = template.map_or(String::new(), |t| format!(" TEMPLATE {t}"));
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}{from}")))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
    format!("{base}/{name}")
}

/// The name of the migrated database the tests' own are copied from. It is
/// named after the migrations, so a changed one makes another, and made under
/// a lock and another name, so that nobody copies half of it.
async fn migrated_template() -> String {
    let mut all = Vec::new();
    for migration in sqlx::migrate!("./migrations").iter() {
        all.extend_from_slice(&migration.version.to_be_bytes());
        all.extend_from_slice(&migration.checksum);
    }
    let digest = <sha2::Sha256 as sha2::Digest>::digest(&all);
    let name = format!(
        "moose_template_{:016x}",
        u64::from_be_bytes(digest[..8].try_into().unwrap())
    );
    let (base, admin) = test_databases().await;
    let made = "SELECT EXISTS (SELECT FROM pg_database WHERE datname = $1)";
    let is_made = || sqlx::query_scalar::<_, bool>(made).bind(&name);
    if !is_made().fetch_one(&admin).await.unwrap() {
        let mut turn = admin.acquire().await.unwrap();
        // The lock goes with this connection.
        sqlx::query("SELECT pg_advisory_lock(7236014)")
            .execute(&mut *turn)
            .await
            .unwrap();
        if !is_made().fetch_one(&mut *turn).await.unwrap() {
            for statement in [
                format!("DROP DATABASE IF EXISTS {name}_new WITH (FORCE)"),
                format!("CREATE DATABASE {name}_new"),
            ] {
                sqlx::query(sqlx::AssertSqlSafe(statement))
                    .execute(&mut *turn)
                    .await
                    .unwrap();
            }
            moose_server::db::connect(&format!("{base}/{name}_new"))
                .await
                .unwrap()
                .close()
                .await;
            let rename = format!("ALTER DATABASE {name}_new RENAME TO {name}");
            sqlx::query(sqlx::AssertSqlSafe(rename))
                .execute(&mut *turn)
                .await
                .unwrap();
        }
    }
    admin.close().await;
    name
}

/// Takes migration 0410 and its indexes back out of a database, for a look at
/// what they do.
pub const BEFORE_0410: &str = "DROP INDEX key_packages_init_key, key_packages_leaf_key;
     DELETE FROM _sqlx_migrations WHERE version IN (410, 411, 412)";

impl TestServer {
    pub async fn start() -> Self {
        Self::start_on(fresh_database().await).await
    }

    pub async fn start_on(pool: PgPool) -> Self {
        Self::start_with(pool, std::time::Duration::from_secs(120)).await
    }

    pub async fn start_with(pool: PgPool, idle_timeout: std::time::Duration) -> Self {
        Self::start_configured(pool, |config| config.idle_timeout = idle_timeout).await
    }

    pub async fn start_configured(pool: PgPool, configure: impl FnOnce(&mut Config)) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        Self::start_listening(listener, pool, configure).await
    }

    /// As [`TestServer::start_configured`], on `listener`: servers that
    /// must reach each other are each given the other's address first.
    pub async fn start_listening(
        listener: tokio::net::TcpListener,
        pool: PgPool,
        configure: impl FnOnce(&mut Config),
    ) -> Self {
        let (_, go) = tokio::sync::watch::channel(true);
        let server = Self::start_listening_once(listener, pool, configure, go).await;
        server.swept().await;
        server
    }

    /// Waits until the upkeep at start, which is the hourly one, is over, so
    /// that it deletes nothing of what a test stores and nobody lists yet.
    async fn swept(&self) {
        let mut swept = self.app.swept.subscribe();
        let over = swept.wait_for(|swept| *swept);
        let over = tokio::time::timeout(PATIENCE, over).await;
        over.expect("the upkeep at start ends within 2 minutes")
            .unwrap();
    }

    /// As [`TestServer::start_listening`], serving (and running its rounds
    /// with other servers) only once `go` is true.
    async fn start_listening_once(
        listener: tokio::net::TcpListener,
        pool: PgPool,
        configure: impl FnOnce(&mut Config),
        mut go: tokio::sync::watch::Receiver<bool>,
    ) -> Self {
        let mut config = Config::from_lookup(|name| match name {
            "MOOSE_DOMAIN" => Some(DOMAIN.into()),
            "MOOSE_DATABASE_URL" => Some("unused".into()),
            "MOOSE_LISTEN" => Some("127.0.0.1:0".into()),
            _ => None,
        })
        .unwrap();
        config.media_dir = media_dir();
        // On a busy machine a test may leave a connection unread for longer
        // than the 2 minutes that apps have.
        config.idle_timeout = std::time::Duration::from_secs(3600);
        configure(&mut config);
        // As one that ran until now, so that messages that disappear go when
        // a test says their time is over.
        let looked = serde_json::json!({ "at": moose_server::gateway::now_seconds() });
        let clock = moose_server::expiry::CLOCK;
        let _ = moose_server::db::settled(&pool, clock, looked.to_string().as_bytes()).await;
        let started = moose_server::start_with_pool(config, pool.clone())
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let app = started.app.clone();
        let task = tokio::spawn(async move {
            if go.wait_for(|go| *go).await.is_err() {
                return;
            }
            moose_server::serve(listener, app, async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
        });
        TestServer {
            addr,
            pool,
            claim_token: started.claim_token,
            app: started.app,
            stop: Some(stop),
            task,
        }
    }

    /// Starts a server on a fresh database with `configure`'s settings,
    /// or says why it refused to.
    pub async fn try_start(configure: impl FnOnce(&mut Config)) -> Result<(), String> {
        let mut config = Config::from_lookup(|name| match name {
            "MOOSE_DOMAIN" => Some(DOMAIN.into()),
            "MOOSE_DATABASE_URL" => Some("unused".into()),
            _ => None,
        })
        .unwrap();
        let made = media_dir();
        config.media_dir = made.clone();
        configure(&mut config);
        let dir = config.media_dir.clone();
        let started = moose_server::start_with_pool(config, fresh_database().await)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(made);
        started
    }

    /// Stops this server and starts another on the same database.
    pub async fn restart(mut self) -> Self {
        let _ = self.stop.take().unwrap().send(());
        self.task.abort();
        Self::start_on(self.pool.clone()).await
    }
}

/// The address of a server that ended, once whoever got its port meanwhile,
/// as a connection of another test may, let go of it.
async fn bound_again(addr: SocketAddr) -> tokio::net::TcpListener {
    for _ in 0..100 {
        match tokio::net::TcpListener::bind(addr).await {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            bound => return bound.unwrap(),
        }
    }
    panic!("{addr} is still in use");
}

impl TestServer {
    /// Stops this server, its background work included, and starts
    /// another on the same database, address and settings, changed by
    /// `configure`.
    pub async fn restart_with(mut self, configure: impl FnOnce(&mut Config)) -> Self {
        let (addr, pool, mut config) = (self.addr, self.pool.clone(), self.app.config.clone());
        self.end().await;
        config.media_dir = media_dir();
        // Which may still read the files of this one.
        configure(&mut config);
        // The link shown first goes on working.
        let shown = self.claim_token.take();
        drop(self);
        let listener = bound_again(addr).await;
        let mut server = Self::start_listening(listener, pool, |c| *c = config).await;
        server.claim_token = server.claim_token.take().or(shown);
        server
    }

    /// As [`TestServer::restart_with`] with nothing changed but what
    /// `meanwhile` does to the database while no server uses it.
    pub async fn restart_after(mut self, meanwhile: impl AsyncFnOnce(&PgPool)) -> Self {
        let (addr, pool, config) = (self.addr, self.pool.clone(), self.app.config.clone());
        self.end().await;
        meanwhile(&pool).await;
        let config = Config {
            media_dir: media_dir(),
            ..config
        };
        drop(self);
        let listener = bound_again(addr).await;
        Self::start_listening(listener, pool, |c| *c = config).await
    }

    /// Stops this server, its background work included.
    pub async fn stop(mut self) {
        self.end().await;
    }

    async fn end(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        tokio::time::timeout(std::time::Duration::from_secs(10), &mut self.task)
            .await
            .expect("the server stops within 10 seconds")
            .unwrap();
    }
}

impl Drop for TestServer {
    /// Removes the server's media folder, so test runs leave no files.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.app.config.media_dir);
    }
}

// -- People and their connections -----------------------------------------

pub struct Person {
    pub identity: SigningKey,
    pub device: SigningKey,
    pub recovery: RecoveryKey,
}

impl Person {
    pub fn new() -> Self {
        Self {
            identity: SigningKey::generate(),
            device: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
        }
    }

    pub fn id(&self) -> PublicKey {
        self.identity.public()
    }

    pub fn document(&self, version: u64, revoked: Vec<PublicKey>) -> Signed {
        self.document_with("someone@home.example", version, revoked)
    }

    /// A document naming `address`.
    pub fn document_at(&self, address: &str, version: u64) -> Signed {
        self.document_with(address, version, vec![])
    }

    /// A document naming `address`, with `revoked` removed.
    pub fn document_with(&self, address: &str, version: u64, revoked: Vec<PublicKey>) -> Signed {
        sign_document(
            &self.identity,
            &DocumentContent {
                recovery: self.recovery.public(),
                address: Address::parse(address).unwrap(),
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

pub type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub struct Client {
    pub socket: Socket,
    pub next_id: u64,
    pub events: Vec<pb::Event>,
    /// The space requests name (0: the community).
    pub space: u64,
    /// The space of every frame received, in order.
    pub frame_spaces: Vec<u64>,
    /// Said as it signs in (`Auth.says_got`).
    pub says_got: bool,
}

impl Client {
    pub async fn open(server: &TestServer) -> (Self, pb::Challenge) {
        Client::open_from(server, None).await
    }

    /// Opens a connection, as a proxy would forward it for `forwarded_for`.
    pub async fn open_from(
        server: &TestServer,
        forwarded_for: Option<&str>,
    ) -> (Self, pb::Challenge) {
        let header = forwarded_for.map(|address| ("x-forwarded-for", address));
        Client::open_with(server, header).await
    }

    /// Opens a connection, as Caddy would forward one that came through
    /// `door`.
    #[allow(dead_code)]
    pub async fn open_through(server: &TestServer, door: &str) -> (Self, pb::Challenge) {
        Client::open_with(server, Some((moose_server::doors::CAME_THROUGH, door))).await
    }

    async fn open_with(
        server: &TestServer,
        header: Option<(&'static str, &str)>,
    ) -> (Self, pb::Challenge) {
        use tokio_tungstenite::tungstenite::{Error, client::IntoClientRequest};
        let mut request = format!("ws://{}/v1/gateway", server.addr)
            .into_client_request()
            .unwrap();
        if let Some((name, value)) = header {
            request.headers_mut().insert(name, value.parse().unwrap());
        }
        let deadline = tokio::time::Instant::now() + PATIENCE;
        let socket = loop {
            // In a box, so that no caller's stack has to hold all of it.
            let connects = Box::pin(tokio_tungstenite::connect_async(request.clone()));
            match connects.await {
                Ok((socket, _)) => break socket,
                // A process that can't reach Valkey says so until it knows
                // that no other serves the community. Apps come again too.
                Err(Error::Http(refused))
                    if refused.status() == 503 && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                Err(e) => panic!("{e:?}"),
            }
        };
        let mut client = Client {
            socket,
            next_id: 1,
            events: Vec::new(),
            space: 0,
            frame_spaces: Vec::new(),
            says_got: false,
        };
        let Frame::Challenge(challenge) = client.frame().await else {
            panic!("expected a challenge first")
        };
        (client, challenge)
    }

    /// Signs in with `document` and the person's device.
    pub async fn login_with(
        server: &TestServer,
        person: &Person,
        document: Signed,
    ) -> (Self, Result<pb::Ready, pb::Error>) {
        Client::login_from(server, person, document, None).await
    }

    pub async fn login_from(
        server: &TestServer,
        person: &Person,
        document: Signed,
        forwarded_for: Option<&str>,
    ) -> (Self, Result<pb::Ready, pb::Error>) {
        let (mut client, challenge) = Client::open_from(server, forwarded_for).await;
        let result = client.sign_in(person, document, challenge).await;
        (client, result)
    }

    /// Answers `challenge` with `document` and the person's device.
    pub async fn sign_in(
        &mut self,
        person: &Person,
        document: Signed,
        challenge: pb::Challenge,
    ) -> Result<pb::Ready, pb::Error> {
        self.sign_in_saying(person, document, challenge, pb::Hidden::No)
            .await
    }

    /// As [`Client::sign_in`], with what the app says of appearing offline.
    pub async fn sign_in_saying(
        &mut self,
        person: &Person,
        document: Signed,
        challenge: pb::Challenge,
        hidden: pb::Hidden,
    ) -> Result<pb::Ready, pb::Error> {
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
            hidden: hidden.into(),
            says_got: self.says_got,
        };
        match self.request(Request::Auth(auth)).await {
            Ok(Reply::Ready(ready)) => Ok(ready),
            Ok(other) => panic!("unexpected reply {other:?}"),
            Err(e) => Err(e),
        }
    }

    pub async fn login(server: &TestServer, person: &Person) -> (Self, pb::Ready) {
        let (client, ready) = Client::login_with(server, person, person.document(1, vec![])).await;
        (client, ready.unwrap())
    }

    /// Signs in as an app that says `hidden` of appearing offline.
    pub async fn login_saying(
        server: &TestServer,
        person: &Person,
        hidden: pb::Hidden,
    ) -> (Self, pb::Ready) {
        let (mut client, challenge) = Client::open(server).await;
        let document = person.document(1, vec![]);
        let ready = client
            .sign_in_saying(person, document, challenge, hidden)
            .await;
        (client, ready.unwrap())
    }

    pub async fn frame(&mut self) -> Frame {
        let bytes = loop {
            let message = tokio::time::timeout(PATIENCE, self.socket.next())
                .await
                .expect("a frame within 2 minutes")
                .expect("the connection stays open")
                .unwrap();
            match message {
                WsMessage::Binary(bytes) => break bytes,
                WsMessage::Ping(_) | WsMessage::Pong(_) => continue,
                other => panic!("expected a binary frame, got {other:?}"),
            }
        };
        let frame = pb::ServerFrame::decode(bytes.as_ref()).unwrap();
        self.frame_spaces.push(frame.space);
        frame.frame.unwrap()
    }

    /// Sends a request and returns its reply, keeping events that arrive
    /// meanwhile.
    pub async fn request(&mut self, request: Request) -> Result<Reply, pb::Error> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = pb::ClientFrame {
            request_id: id,
            space: self.space,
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

    /// The next event, from those kept while waiting for replies or the
    /// next frame.
    pub async fn event(&mut self) -> pb::event::Event {
        if !self.events.is_empty() {
            return self.events.remove(0).event.unwrap();
        }
        match self.frame().await {
            Frame::Event(e) => e.event.unwrap(),
            other => panic!("expected an event, got {other:?}"),
        }
    }

    /// Skips events until one `pick` returns something for.
    pub async fn event_where<T>(&mut self, pick: impl Fn(pb::event::Event) -> Option<T>) -> T {
        loop {
            if let Some(found) = pick(self.event().await) {
                return found;
            }
        }
    }

    pub async fn submit(&mut self, entry: Signed) -> Result<pb::EntryAccepted, pb::Error> {
        self.submit_with_token(entry, "").await
    }

    pub async fn submit_with_token(
        &mut self,
        entry: Signed,
        token: &str,
    ) -> Result<pb::EntryAccepted, pb::Error> {
        let request = Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(entry),
            claim_token: token.into(),
            relay: None,
            key_packages: None,
        });
        self.request(request).await.map(|r| match r {
            Reply::EntryAccepted(a) => a,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    /// Submits an entry someone else signed, or signed long ago, vouched
    /// for by `relay`.
    pub async fn relay(
        &mut self,
        entry: Signed,
        relay: pb::Relay,
    ) -> Result<pb::EntryAccepted, pb::Error> {
        let request = Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(entry),
            claim_token: String::new(),
            relay: Some(relay),
            key_packages: None,
        });
        self.request(request).await.map(|r| match r {
            Reply::EntryAccepted(a) => a,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    pub async fn head(&mut self) -> pb::Head {
        match self
            .request(Request::GetHead(pb::GetHead::default()))
            .await
            .unwrap()
        {
            Reply::Head(h) => h,
            other => panic!("unexpected reply {other:?}"),
        }
    }

    /// The whole log, read a page at a time.
    pub async fn entries(&mut self) -> Result<Vec<Signed>, pb::Error> {
        let mut all: Vec<Signed> = Vec::new();
        loop {
            let request = Request::GetEntries(pb::GetEntries {
                after: all.len().saturating_sub(1) as u64,
                from_start: all.is_empty(),
                limit: 500,
                reads_take_over: true,
            });
            let page = match self.request(request).await? {
                Reply::Entries(e) => e.entries,
                other => panic!("unexpected reply {other:?}"),
            };
            if page.is_empty() {
                return Ok(all);
            }
            all.extend(page);
        }
    }

    /// Signs `change` by `author` on top of the server's current head.
    pub async fn entry(&mut self, author: &SigningKey, change: Change) -> Signed {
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

pub fn verified(document: &Signed) -> moose_core::identity::Document {
    moose_core::identity::verify_document(document).unwrap()
}

pub fn code(e: &pb::Error) -> ErrorCode {
    ErrorCode::try_from(e.code).unwrap()
}

pub fn found(owner: &Person) -> Signed {
    let change = Change::Found(pb::Found {
        name: "Friends".into(),
        owner_document: Some(owner.document(1, vec![])),
        ..Default::default()
    });
    sign_entry(&owner.identity, 0, None, now(), change)
}

pub fn invite(code: &[u8]) -> Change {
    Change::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        expires_at: 0,
        max_uses: 0,
        ..Default::default()
    })
}

pub fn join(person: &Person, code: &[u8]) -> Change {
    Change::Join(pb::Join {
        invite_code: code.to_vec(),
        identity_document: Some(person.document(1, vec![])),
        ..Default::default()
    })
}

/// A founded server with its owner signed in.
pub async fn founded() -> (TestServer, Person, Client) {
    founded_with(|_| {}).await
}

/// A founded server giving each text channel a group of its own, for
/// tests that build channel groups by hand, one per channel.
#[allow(dead_code)]
pub async fn founded_per_channel() -> (TestServer, Person, Client) {
    founded_with(|c| c.group_mode = moose_core::encryption::GroupMode::PerChannel).await
}

/// Turns calls on. None answers there: only that there are calls counts.
pub fn with_calls(config: &mut Config) {
    config.livekit = Some(moose_server::config::LiveKitConfig {
        public_url: "ws://127.0.0.1:9".into(),
        api_url: "http://127.0.0.1:9".into(),
        api_key: "moose".into(),
        api_secret: "a-test-secret-of-at-least-32-chars".into(),
    });
}

/// Has `client` tell these devices this of its keys in the call in `channel`.
pub async fn tell_call_keys(
    client: &mut Client,
    channel: u64,
    to: &[(&Person, &[u8])],
) -> Result<pb::CallKeysSent, ErrorCode> {
    let to = to.iter().map(|(person, message)| pb::CallKeysTo {
        device: person.device.public().to_vec(),
        message: message.to_vec(),
    });
    let to = to.collect();
    let sent = client.request(Request::SendCallKeys(pb::SendCallKeys { channel, to }));
    match sent.await {
        Ok(Reply::CallKeysSent(sent)) => Ok(sent),
        Ok(other) => panic!("unexpected reply {other:?}"),
        Err(e) => Err(e.code()),
    }
}

/// The next message of that kind that `client` hears within `wait`.
pub async fn hear_call_keys(client: &mut Client, wait: Duration) -> Option<pb::CallKeysFrom> {
    let next = client.event_where(|e| match e {
        pb::event::Event::CallKeys(from) => Some(from),
        _ => None,
    });
    tokio::time::timeout(wait, next).await.ok()
}

/// A founded server, configured by `configure`, with its owner signed in.
pub async fn founded_with(configure: impl FnOnce(&mut Config)) -> (TestServer, Person, Client) {
    let server = TestServer::start_configured(fresh_database().await, configure).await;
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

/// Makes `person`, signed in here at least once, a home account of
/// `server`, as registering would.
/// Servers named `domains`, with hub moves on, each reaching the others
/// at their test addresses.
pub async fn servers(domains: &[&str]) -> Vec<TestServer> {
    servers_with(domains, |_| {}).await
}

/// As [`servers`], each also configured by `configure`.
pub async fn servers_with(
    domains: &[&str],
    configure: impl Fn(&mut Config) + Clone,
) -> Vec<TestServer> {
    servers_each(domains, |_, _, c| configure(c)).await
}

/// As [`servers`], started in order, the `i`th also configured by
/// `configure(i, the servers started before it, its config)`.
pub async fn servers_each(
    domains: &[&str],
    configure: impl Fn(usize, &[TestServer], &mut Config),
) -> Vec<TestServer> {
    let mut listeners = Vec::new();
    for _ in domains {
        listeners.push(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
    }
    let origins: Vec<(moose_core::address::Host, webauthn_rs::prelude::Url)> = domains
        .iter()
        .zip(&listeners)
        .map(|(d, l)| {
            let origin = format!("http://{}", l.local_addr().unwrap());
            (
                moose_core::address::Host::parse(d).unwrap(),
                origin.parse().unwrap(),
            )
        })
        .collect();
    // None serves before all are started: a server's rounds with the
    // others start as it serves, and a peer's card that can't be read
    // while that peer is still starting isn't read again for a minute.
    let (go, waiting) = tokio::sync::watch::channel(false);
    let mut started: Vec<TestServer> = Vec::new();
    for (i, (domain, listener)) in domains.iter().zip(listeners).enumerate() {
        let origins = origins.clone();
        let server = TestServer::start_listening_once(
            listener,
            fresh_database().await,
            |c| {
                c.domain = moose_core::address::Host::parse(domain).unwrap();
                c.hub_moves = true;
                c.peer_origins = origins.into_iter().collect();
                configure(i, &started, c);
            },
            waiting.clone(),
        )
        .await;
        started.push(server);
    }
    go.send_replace(true);
    for server in &started {
        server.swept().await;
    }
    started
}

/// Waits until each of `servers` set in a network holds its list: one
/// kept there holds it from the start, one joined once its rounds, which
/// start as it serves, read it from the keeper. Until then it takes no
/// server for a network peer.
pub async fn until_networks_held(servers: &[TestServer]) {
    let started = std::time::Instant::now();
    for server in servers.iter().filter(|s| s.app.config.network.is_some()) {
        while !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM network_lists)")
            .fetch_one(&server.pool)
            .await
            .unwrap()
        {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(30),
                "{} didn't read its network's list within 30 seconds",
                server.app.config.domain
            );
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}

/// What the server logs, kept for the test to read.
#[derive(Clone, Default)]
pub struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// Keeps what is logged on this thread, which runs the test's whole
    /// servers, until the guard is dropped.
    pub fn kept() -> (Self, tracing::subscriber::DefaultGuard) {
        let log = Self::default();
        let to = log.clone();
        let kept = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(move || to.clone())
                .finish(),
        );
        (log, kept)
    }

    /// Keeps what every test of the file logs from now on, also what matters
    /// less. For a line that other tests log too, which what is kept of one
    /// thread can lack.
    pub fn of_all_threads() -> Self {
        static LOG: std::sync::OnceLock<Log> = std::sync::OnceLock::new();
        let start = || {
            let log = Self::default();
            let to = log.clone();
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_max_level(tracing::Level::DEBUG)
                .with_writer(move || to.clone())
                .init();
            log
        };
        LOG.get_or_init(start).clone()
    }

    /// Forgets what was logged so far.
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }

    /// The first line holding `text`, within 10 seconds.
    pub async fn line(&self, text: &str) -> String {
        for _ in 0..200 {
            let log = String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned();
            if let Some(line) = log.lines().find(|l| l.contains(text)) {
                return line.to_owned();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("nothing logged of {text:?} within 10 seconds");
    }
}

/// Stores, for `space` on `server`, a group with two commits (one with a
/// welcome and a tree), a segment, three messages from `first_id` on (one
/// carrying a file) and the file itself, as delivery would have.
pub async fn stored_traffic(server: &TestServer, space: u64, first_id: i64, tag: u8) {
    let pool = &server.pool;
    let space = space as i64;
    sqlx::query("INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch) VALUES ($1, 5, 3, 3, 0)")
        .bind(space)
        .execute(pool)
        .await
        .unwrap();
    for (epoch, welcome, tree) in [
        (1i64, None, None),
        (2, Some(vec![tag, 2]), Some(vec![tag, 3])),
    ] {
        sqlx::query(
            "INSERT INTO group_commits (space, channel, epoch, commit, welcome, tree, head_sequence)
             VALUES ($1, 5, $2, $3, $4, $5, 3)",
        )
        .bind(space)
        .bind(epoch)
        .bind(vec![tag, epoch as u8])
        .bind(welcome)
        .bind(tree)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
         VALUES ($1, 5, 0, 5, 0)",
    )
    .bind(space)
    .execute(pool)
    .await
    .unwrap();
    for n in 0..3 {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control, send_id)
             VALUES ($1, $2, 5, $3, 2, $4, $5, $6, $7)",
        )
        .bind(first_id + n)
        .bind(space)
        .bind(vec![tag; 32])
        .bind(vec![tag, n as u8, 9])
        .bind(1_700_000_000 + n)
        .bind(n == 1)
        .bind((n == 0).then(|| vec![tag; 16]))
        .execute(pool)
        .await
        .unwrap();
    }
    let blob = [tag; 16];
    sqlx::query(
        "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash,
                            complete, message, attached_at, created_at)
         VALUES ($1, $2, 5, $3, 4, '\\x00', 0, $4, true, $5, 1700000001, 1700000000)",
    )
    .bind(blob.as_slice())
    .bind(space)
    .bind(vec![tag; 32])
    .bind(vec![tag; 32])
    .bind(first_id)
    .execute(pool)
    .await
    .unwrap();
    let hex: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(server.app.config.media_dir.join(hex), [tag, 1, 2, 3]).unwrap();
}

/// As [`make_home_account`], for `person` who may have come here only once.
pub async fn make_strangers_account(server: &TestServer, person: &Person, name: &str) {
    sqlx::query(
        "INSERT INTO identities (identity_key, document, version, recovery_key, address)
         VALUES ($1, '', 1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(person.id().to_vec())
    .bind(person.recovery.public().sign_key.to_vec())
    .bind(format!("{name}@home.example"))
    .execute(&server.pool)
    .await
    .unwrap();
    make_home_account(server, person, name).await;
}

pub async fn make_home_account(server: &TestServer, person: &Person, name: &str) {
    sqlx::query("INSERT INTO home_accounts (name, identity_key, user_handle) VALUES ($1, $2, $3)")
        .bind(name)
        .bind(person.id().as_bytes().as_slice())
        .bind(name.as_bytes())
        .execute(&server.pool)
        .await
        .unwrap();
}

/// What the device `device` asks with to have `new` linked: its key and the
/// signed order for it, over a challenge the server gave out just now.
pub async fn link_ordered(
    server: &TestServer,
    device: &SigningKey,
    new: &PublicKey,
) -> serde_json::Value {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    let (id, challenge): ([u8; 16], [u8; 32]) =
        (moose_server::random_bytes(), moose_server::random_bytes());
    sqlx::query(
        "INSERT INTO ceremonies (id, kind, state, expires_at)
         VALUES ($1, 'device', $2, now() + interval '5 minutes')",
    )
    .bind(id.as_slice())
    .bind(challenge.as_slice())
    .execute(&server.pool)
    .await
    .unwrap();
    let home = moose_core::address::Host::parse(DOMAIN).unwrap();
    let signature = moose_core::account::DeviceOrder::Link(new).sign(device, &home, &challenge);
    serde_json::json!({
        "device_key": B64.encode(new.as_bytes()),
        "ceremony": B64.encode(id),
        "signature": B64.encode(signature),
    })
}

impl Client {
    /// Asks for an empty space of `kind`, on space 0.
    pub async fn create_space(&mut self, kind: pb::SpaceKind) -> Result<u64, pb::Error> {
        let at = self.space;
        self.space = 0;
        let reply = self
            .request(Request::CreateSpace(pb::CreateSpace { kind: kind.into() }))
            .await;
        self.space = at;
        reply.map(|r| match r {
            Reply::SpaceCreated(c) => c.space,
            other => panic!("unexpected reply {other:?}"),
        })
    }

    /// Opens `space` and directs requests there from now on.
    pub async fn open_space(&mut self, space: u64) -> Result<pb::Ready, pb::Error> {
        self.space = space;
        self.request(Request::OpenSpace(pb::OpenSpace {}))
            .await
            .map(|r| match r {
                Reply::Ready(ready) => ready,
                other => panic!("unexpected reply {other:?}"),
            })
    }
}

/// The founding entry of a conversation of `kind`.
pub fn found_conversation(owner: &Person, kind: pb::SpaceKind) -> Signed {
    let change = Change::Found(pb::Found {
        everyone: None,
        names_key_id: Default::default(),
        sealed_name: Default::default(),
        name: "Chat".into(),
        owner_document: Some(owner.document(1, vec![])),
        kind: kind.into(),
    });
    sign_entry(&owner.identity, 0, None, now(), change)
}

/// An invite only `invitee` may use.
pub fn invite_for(code: &[u8], invitee: &Person) -> Change {
    Change::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        invitee: invitee.id().to_vec(),
        ..Default::default()
    })
}

/// The person's device as the shared core holds it.
pub fn device(person: &Person) -> Device {
    Device::new(
        SigningKey::from_seed(&person.device.to_seed()),
        issue_device_certificate(&person.identity, person.device.public(), "Laptop", 1),
    )
    .unwrap()
}

/// Starts `channel`'s group as `owner`, committed at the server; the
/// channel's epoch after.
pub async fn start_group(client: &mut Client, owner: &Person, channel: u64) -> u64 {
    let me = device(owner);
    let entries = client.entries().await.unwrap();
    let readers = readers_at(&entries, channel, entries.len() as u64 - 1);
    let mut group = me
        .create_group(channel, 0, readers_at(&entries, channel, 0).head)
        .unwrap();
    let commit = me
        .reconcile(&mut group, &readers, &|_| None, false)
        .unwrap()
        .expect("the group needs a commit");
    let submit = pb::SubmitCommit {
        unreadable_at: None,
        group: 0,
        channel,
        epoch: group.epoch(),
        commit: commit.commit,
        welcome: commit.welcome.unwrap_or_default(),
        head_sequence: readers.head.sequence,
        tree: commit.tree.unwrap_or_default(),
    };
    let reply = client.request(Request::SubmitCommit(submit)).await.unwrap();
    let Reply::CommitAccepted(accepted) = reply else {
        panic!("unexpected reply {reply:?}")
    };
    accepted.epoch
}

/// Who may read `channel` at log sequence `through`, replayed from the
/// server's entries, as a client computes it.
pub fn readers_at(entries: &[Signed], channel: u64, through: u64) -> Readers {
    let upto = usize::try_from(through).unwrap() + 1;
    let state = Community::replay(&entries[..upto]).unwrap();
    Readers::of_channel(&state, channel, &|_| None)
}

/// A pass to read the community's files at `server` with, as a member gets
/// one now, for the header `moose-pass`.
pub async fn read_pass(server: &TestServer) -> String {
    use base64::Engine as _;
    use moose_core::tokens::{Blinded, Class, TokenKey, info, period};
    let secret: Vec<u8> = sqlx::query_scalar("SELECT secret FROM token_key")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let ended: i64 = sqlx::query_scalar("SELECT number FROM tokens_ended")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let key = TokenKey::from_secret(&secret).unwrap();
    let (rights, ended) = (server.app.community.rights().await, ended as u64);
    let period = period(now());
    let what = info(0, Class::Read, 0, (rights, ended), period);
    let blinded = Blinded::new(1);
    let issued = key.issue(&what, &blinded.blinded).unwrap();
    let token = blinded
        .finish(&key.public(), &what, &issued.evaluated, &issued.proof)
        .unwrap()
        .remove(0);
    let pass = pb::TokenPayment {
        rights,
        ended,
        period,
        tokens: vec![pb::SendToken {
            input: token.input.to_vec(),
            output: token.output,
        }],
    };
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pass.encode_to_vec())
}

/// `attester`'s vouch that `entry` is the log's entry at `sequence`.
pub fn vouch(attester: &Person, root: &[u8], sequence: u64, entry: &Signed) -> pb::Relay {
    let attestation = pb::Attestation {
        root_hash: root.to_vec(),
        head_sequence: sequence,
        head_hash: entry_hash(entry).to_vec(),
        created_at: now(),
    };
    let attestation = attester
        .identity
        .sign(Purpose::Vouch, attestation.encode_to_vec());
    pb::Relay {
        replaced: vec![],
        attester: attester.id().to_vec(),
        attestation: Some(attestation),
    }
}
