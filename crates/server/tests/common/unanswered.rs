//! A database that gives no answer to a commit, on the way to the real one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

use super::*;

/// What becomes of the next commit. The server's connection closes at once.
#[derive(Clone, Copy, Debug)]
pub enum Lost {
    /// It is stored, and the answer lost; nobody gets through for so long.
    Answer(Duration),
    /// It is read only after so long, as by a database that stood still, while
    /// others get through.
    Commit(Duration),
    /// The server loses its connection and the test releases the commit later.
    HeldCommit,
    /// The transaction rolls back. The test chooses when the server hears
    /// that its connection was lost.
    HeldRollback,
}

#[derive(Default)]
struct CommitGate {
    intercepted: Notify,
    release: Notify,
}

pub struct Unanswered {
    pub pool: PgPool,
    lose_next: Arc<AtomicBool>,
    gate: Arc<CommitGate>,
}

impl Unanswered {
    /// Before the database of `pool`.
    pub async fn before(pool: &PgPool, lost: Lost) -> Self {
        Self::losing(pool, lost, false).await
    }

    /// As [`Self::before`], but the commit lost is that of a transaction that
    /// appends to a log: not of whatever else the server commits meanwhile.
    pub async fn before_append(pool: &PgPool, lost: Lost) -> Self {
        Self::losing(pool, lost, true).await
    }

    async fn losing(pool: &PgPool, lost: Lost, appends_only: bool) -> Self {
        let options = pool.connect_options();
        let to = (options.get_host().to_owned(), options.get_port());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let lose_next = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(CommitGate::default());
        let intercept = gate.clone();
        let (losing, away) = (lose_next.clone(), Arc::new(AtomicBool::new(false)));
        tokio::spawn(async move {
            loop {
                let (near, _) = listener.accept().await.unwrap();
                if !away.load(SeqCst) {
                    let far = TcpStream::connect(&to).await.unwrap();
                    tokio::spawn(carry(
                        near,
                        far,
                        lost,
                        losing.clone(),
                        away.clone(),
                        intercept.clone(),
                        appends_only,
                    ));
                }
            }
        });
        let options = (*options).clone().host("127.0.0.1").port(at.port());
        let mut options = options.ssl_mode(sqlx::postgres::PgSslMode::Disable);
        if appends_only {
            // Every statement then arrives with its text, to be told by.
            options = options.statement_cache_capacity(0);
        }
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(20)
            // As the server's own.
            .acquire_timeout(Duration::from_secs(5))
            .connect_with(options)
            .await
            .unwrap();
        Self {
            pool,
            lose_next,
            gate,
        }
    }

    pub fn lose_next(&self) {
        self.lose_next.store(true, SeqCst);
    }

    pub async fn intercepted(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.gate.intercepted.notified())
            .await
            .expect("the append reaches COMMIT");
    }

    pub fn release(&self) {
        self.gate.release.notify_one();
    }
}

async fn carry(
    mut near: TcpStream,
    mut far: TcpStream,
    lost: Lost,
    losing: Arc<AtomicBool>,
    away: Arc<AtomicBool>,
    gate: Arc<CommitGate>,
    appends_only: bool,
) {
    // Whether the transaction under way has written to a log.
    let mut appending = false;
    let (mut asked, mut said) = (vec![0; 65536], vec![0; 65536]);
    loop {
        tokio::select! {
            n = near.read(&mut asked) => {
                let Ok(n @ 1..) = n else { return };
                let says = |what: &[u8]| asked[..n].windows(what.len()).any(|w| w == what);
                appending |= says(b"INSERT INTO governance_log");
                let commits = says(b"COMMIT");
                let wanted = commits && (appending || !appends_only);
                if commits || says(b"ROLLBACK") {
                    appending = false;
                }
                if !wanted || !losing.swap(false, SeqCst) {
                    far.write_all(&asked[..n]).await.unwrap();
                    continue;
                }
                match lost {
                    Lost::Answer(away_for) => {
                        far.write_all(&asked[..n]).await.unwrap();
                        let _ = far.read(&mut said).await;
                        away.store(true, SeqCst);
                        drop(near);
                        tokio::time::sleep(away_for).await;
                        away.store(false, SeqCst);
                    }
                    Lost::Commit(after) => {
                        drop(near);
                        tokio::time::sleep(after).await;
                        far.write_all(&asked[..n]).await.unwrap();
                        let _ = far.read(&mut said).await;
                    }
                    Lost::HeldCommit => {
                        drop(near);
                        gate.intercepted.notify_one();
                        gate.release.notified().await;
                        far.write_all(&asked[..n]).await.unwrap();
                        let _ = far.read(&mut said).await;
                    }
                    Lost::HeldRollback => {
                        drop(far);
                        gate.intercepted.notify_one();
                        gate.release.notified().await;
                        drop(near);
                    }
                }
                return;
            }
            n = far.read(&mut said) => {
                let Ok(n @ 1..) = n else { return };
                if near.write_all(&said[..n]).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// The ways a commit's answer gets lost, each on a database of its own.
pub async fn ways() -> Vec<(Lost, Unanswered)> {
    let mut ways = Vec::new();
    for lost in [
        Lost::Answer(Duration::ZERO),
        // Longer than anyone waits for a connection.
        Lost::Answer(Duration::from_secs(8)),
        Lost::Commit(Duration::from_secs(3)),
    ] {
        let database = fresh_database().await;
        ways.push((lost, Unanswered::before(&database, lost).await));
    }
    ways
}

pub async fn founded_on(pool: PgPool) -> (TestServer, Person, Client) {
    let server = TestServer::start_on(pool).await;
    let owner = Person::new();
    let (mut client, _) = Client::login(&server, &owner).await;
    let token = server.claim_token.clone().unwrap();
    let founding = found(&owner);
    client.submit_with_token(founding, &token).await.unwrap();
    (server, owner, client)
}

/// The first event `pick` takes, which has to come within a minute.
pub async fn told<T>(
    client: &mut Client,
    pick: impl Fn(pb::event::Event) -> Option<T>,
    of: &str,
) -> T {
    let told = tokio::time::timeout(Duration::from_secs(60), client.event_where(pick)).await;
    told.unwrap_or_else(|_| panic!("never told of {of}"))
}
