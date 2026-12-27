//! A server that can be killed and started again on the same files and
//! database, and the gates its connections go through.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use super::clock;
use crate::common::{self, TestServer};
use moose_core::address::Host as Domain;
use moose_core::encryption::GroupMode;

/// How long an answer counts as on its way: what takes longer waits for
/// something to happen.
const ANSWER: Duration = Duration::from_millis(150);

/// Passes connections on while it is open. Shut, it ends those there are and
/// takes no more.
#[derive(Clone)]
pub struct Gate {
    pub addr: SocketAddr,
    open: Arc<watch::Sender<bool>>,
    /// When each connection that waits for an answer asked.
    asked: Arc<Mutex<BTreeMap<u64, Duration>>>,
}

impl Gate {
    pub async fn to(target: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let gate = Self {
            addr,
            open: Arc::new(watch::channel(true).0),
            asked: Arc::default(),
        };
        let own = gate.clone();
        tokio::spawn(async move {
            let mut number = 0;
            while let Ok((inbound, _)) = listener.accept().await {
                number += 1;
                if own.is_open() {
                    tokio::spawn(own.clone().pass(number, inbound, target));
                }
            }
        });
        gate
    }

    async fn pass(self, number: u64, inbound: TcpStream, target: SocketAddr) {
        let mut open = self.open.subscribe();
        let Ok(outbound) = TcpStream::connect(target).await else {
            return;
        };
        let (mut from, mut to) = inbound.into_split();
        let (mut answers, mut asks) = outbound.into_split();
        let there = async {
            let mut bytes = vec![0; 16 * 1024];
            while let Ok(n @ 1..) = from.read(&mut bytes).await {
                self.asked.lock().unwrap().insert(number, clock::real());
                if asks.write_all(&bytes[..n]).await.is_err() {
                    break;
                }
            }
        };
        let back = async {
            let mut bytes = vec![0; 16 * 1024];
            while let Ok(n @ 1..) = answers.read(&mut bytes).await {
                self.asked.lock().unwrap().remove(&number);
                if to.write_all(&bytes[..n]).await.is_err() {
                    break;
                }
            }
        };
        tokio::select! {
            () = there => {}
            () = back => {}
            _ = open.wait_for(|open| !*open) => {}
        }
        self.asked.lock().unwrap().remove(&number);
    }

    pub fn set(&self, open: bool) {
        self.open.send_replace(open);
    }

    pub fn is_open(&self) -> bool {
        *self.open.borrow()
    }

    /// Whether something asked through it is about to be answered.
    fn is_busy(&self) -> bool {
        let now = clock::real();
        self.asked
            .lock()
            .unwrap()
            .values()
            .any(|at| now < *at + ANSWER)
    }
}

pub struct Host {
    pub domain: String,
    pub addr: SocketAddr,
    /// Straight to the database, for what the test itself looks up.
    pub pool: PgPool,
    pub claim_token: Option<String>,
    pub database: Gate,
    /// The ways from here to the other servers.
    pub ways: Vec<(String, Gate)>,
    through: PgConnectOptions,
    media: std::path::PathBuf,
    mode: GroupMode,
    running: Option<Running>,
}

struct Running {
    runtime: tokio::runtime::Runtime,
    server: TestServer,
}

impl Host {
    pub async fn new(
        domain: &str,
        addr: SocketAddr,
        ways: Vec<(String, Gate)>,
        mode: GroupMode,
    ) -> Self {
        let pool = common::fresh_database().await;
        give_clock(&pool).await;
        let options = (*pool.connect_options()).clone();
        let at = format!("{}:{}", options.get_host(), options.get_port());
        let at = tokio::net::lookup_host(at).await.unwrap().next().unwrap();
        let database = Gate::to(at).await;
        Self {
            domain: domain.into(),
            addr,
            pool,
            claim_token: None,
            through: options.host("127.0.0.1").port(database.addr.port()),
            database,
            ways,
            media: common::media_dir(),
            mode,
            running: None,
        }
    }

    /// The database's clock follows the story's.
    pub async fn set_clock(&self) {
        let ahead = clock::ahead().as_micros() as i64;
        let set = "UPDATE story_clock SET ahead = $1 * interval '1 microsecond'";
        sqlx::query(set)
            .bind(ahead)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Whether it waits for its database or another server.
    pub fn is_busy(&self) -> bool {
        self.database.is_busy() || self.ways.iter().any(|(_, way)| way.is_busy())
    }

    pub fn is_up(&self) -> bool {
        self.running.is_some()
    }

    pub async fn start(&mut self) {
        if self.is_up() {
            return;
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let handle = runtime.handle().clone();
        let (domain, addr, media) = (self.domain.clone(), self.addr, self.media.clone());
        let (through, mode, ways) = (self.through.clone(), self.mode, self.ways.clone());
        let server = tokio::task::spawn_blocking(move || {
            handle.block_on(async move {
                // As a server connects (db.rs).
                let pool = PgPoolOptions::new()
                    .max_connections(10)
                    .acquire_timeout(Duration::from_secs(5))
                    .connect_with(through)
                    .await
                    .unwrap();
                // Another test may have the port for a moment.
                let listener = loop {
                    match TcpListener::bind(addr).await {
                        Ok(listener) => break listener,
                        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                        Err(e) => panic!("{addr}: {e}"),
                    }
                };
                TestServer::start_listening(listener, pool, |c| {
                    let _ = std::fs::remove_dir_all(&c.media_dir);
                    c.domain = Domain::parse(&domain).unwrap();
                    c.media_dir = media;
                    c.group_mode = mode;
                    c.behind_proxy = true;
                    c.livekit = Some(moose_server::config::LiveKitConfig {
                        public_url: "ws://127.0.0.1:9".into(),
                        api_url: "http://127.0.0.1:9".into(),
                        api_key: "moose".into(),
                        api_secret: "a-test-secret-of-at-least-32-chars".into(),
                    });
                    for (to, way) in ways {
                        let origin = format!("http://{}", way.addr).parse().unwrap();
                        c.peer_origins.insert(Domain::parse(&to).unwrap(), origin);
                    }
                })
                .await
            })
        })
        .await
        .unwrap();
        if server.claim_token.is_some() {
            self.claim_token = server.claim_token.clone();
        }
        self.running = Some(Running { runtime, server });
    }

    /// Ends it in the middle of what it does, as a crash or lost power would.
    pub fn kill(&mut self) {
        if let Some(Running { runtime, server }) = self.running.take() {
            let shut = !self.database.is_open();
            self.database.set(false);
            runtime.shutdown_background();
            // Its files stay for the next one.
            std::mem::forget(server);
            self.database.set(!shut);
        }
    }

    /// Stops it as an update does.
    pub async fn stop(&mut self) {
        if let Some(Running {
            runtime,
            mut server,
        }) = self.running.take()
        {
            let _ = server.stop.take().unwrap().send(());
            let task = &mut server.task;
            let _ = tokio::time::timeout(Duration::from_secs(10), task).await;
            std::mem::forget(server);
            runtime.shutdown_background();
        }
    }

    pub async fn end(mut self) {
        self.kill();
        let _ = std::fs::remove_dir_all(&self.media);
        let options = self.pool.connect_options();
        let name = options.get_database().unwrap().to_owned();
        let admin = PgPoolOptions::new().max_connections(1);
        let postgres = (*options).clone().database("postgres");
        self.pool.close().await;
        if let Ok(admin) = admin.connect_with(postgres).await {
            let drop = format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)");
            let _ = sqlx::query(sqlx::AssertSqlSafe(drop)).execute(&admin).await;
            admin.close().await;
        }
    }
}

/// Has the database ask the story what time it is: the server's statements
/// find these functions before PostgreSQL's own.
async fn give_clock(pool: &PgPool) {
    const CLOCK: &str = "
        CREATE UNLOGGED TABLE story_clock (ahead interval NOT NULL);
        INSERT INTO story_clock VALUES ('0');
        CREATE FUNCTION public.now() RETURNS timestamptz LANGUAGE sql STABLE
            AS 'SELECT pg_catalog.now() + (SELECT ahead FROM public.story_clock)';
        CREATE FUNCTION public.clock_timestamp() RETURNS timestamptz LANGUAGE sql VOLATILE
            AS 'SELECT pg_catalog.clock_timestamp() + (SELECT ahead FROM public.story_clock)';
        DO $$
        DECLARE c record;
        BEGIN
            FOR c IN SELECT table_name, column_name, column_default FROM information_schema.columns
                     WHERE table_schema = 'public' AND column_default ~ '(now|clock_timestamp)\\(\\)' LOOP
                EXECUTE format('ALTER TABLE public.%I ALTER COLUMN %I SET DEFAULT %s', c.table_name, c.column_name,
                    regexp_replace(c.column_default, '(now|clock_timestamp)\\(\\)', 'public.\\1()', 'g'));
            END LOOP;
            EXECUTE format('ALTER DATABASE %I SET search_path = public, pg_catalog', current_database());
            EXECUTE format('ALTER DATABASE %I SET synchronous_commit = off', current_database());
        END $$";
    sqlx::raw_sql(CLOCK).execute(pool).await.unwrap();
}
