//! One server for a database. What a server tells its connections it keeps
//! in memory, so a second one on the same database would leave each to tell
//! half. As it starts to serve, `moosed` takes an advisory lock of the
//! session of a connection it keeps for nothing else. Its other commands take
//! none and run beside it.

use std::time::{Duration, Instant};

use sqlx::{PgConnection, PgPool};

use super::line;
use crate::error::ServerError;

/// The lock's number, which nothing else in the database takes.
pub const SERVING: i64 = i64::from_be_bytes(*b"\0\0\0moose");
/// How long a server that starts waits for one that is still stopping.
pub const WAIT: Duration = Duration::from_secs(30);
/// How often the connection that holds the lock is asked whether it is there.
pub const LOOKED_EVERY: Duration = Duration::from_secs(5);
/// How long it has to answer.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// How long the lock of a connection of this server's own, which it ended,
/// may take to be free.
const LET_GO: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_millis(250);

/// The lock, held as long as this lives.
pub struct Only {
    /// Where the connection came from, which watches over it (`line`).
    pool: PgPool,
    held: PgConnection,
    /// The database's process at the other end of it.
    backend: i32,
}

impl Only {
    /// Takes the lock of the database at `url`, waiting `wait` for whoever
    /// holds it to stop.
    pub async fn take(url: &str, wait: Duration) -> Result<Self, ServerError> {
        let pool = super::pool(url, line::PATIENCE).await?;
        let (mut held, backend) = connection(&pool).await?;
        if !locked_within(&mut held, wait, true).await? {
            return Err(ServerError::Served);
        }
        Ok(Self {
            pool,
            held,
            backend,
        })
    }

    /// Looks `every` so often that the lock is still held, and takes it again
    /// where the connection was lost. Returns once another server has it:
    /// then this one has to end.
    pub async fn lost(mut self, every: Duration) {
        loop {
            tokio::time::sleep(every).await;
            let asked = sqlx::query("SELECT 1").execute(&mut self.held);
            if matches!(tokio::time::timeout(ANSWERS_WITHIN, asked).await, Ok(Ok(_))) {
                continue;
            }
            tracing::warn!("lost the connection that holds this server's lock; taking it again");
            loop {
                match self.again().await {
                    Ok(true) => break,
                    Ok(false) => return,
                    Err(e) => {
                        tracing::warn!(error = %e, "the database can't be asked for the lock yet");
                        tokio::time::sleep(every).await;
                    }
                }
            }
            tracing::info!("this server holds its lock again");
        }
    }

    /// Takes the lock on a new connection; false where another has it.
    async fn again(&mut self) -> Result<bool, ServerError> {
        let (mut held, backend) = connection(&self.pool).await?;
        // The database may not have noticed yet that the one before is gone.
        sqlx::query(
            "SELECT pg_terminate_backend(pid) FROM pg_locks
             WHERE locktype = 'advisory' AND granted AND pid = $1",
        )
        .bind(self.backend)
        .execute(&mut held)
        .await?;
        if !locked_within(&mut held, LET_GO, false).await? {
            return Ok(false);
        }
        (self.held, self.backend) = (held, backend);
        Ok(true)
    }
}

async fn connection(pool: &PgPool) -> Result<(PgConnection, i32), ServerError> {
    let mut held = pool.acquire().await?.detach();
    let backend = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut held)
        .await?;
    Ok((held, backend))
}

/// Whether `held` got the lock within `wait`, saying once that it waits for
/// another server where `say` so.
async fn locked_within(
    held: &mut PgConnection,
    wait: Duration,
    say: bool,
) -> Result<bool, ServerError> {
    let began = Instant::now();
    let mut said = !say;
    loop {
        let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
            .bind(SERVING)
            .fetch_one(&mut *held)
            .await?;
        if locked || began.elapsed() >= wait {
            return Ok(locked);
        }
        if !said {
            said = true;
            tracing::info!(
                seconds = wait.as_secs(),
                "another moosed serves this database; waiting for it to stop"
            );
        }
        tokio::time::sleep(AGAIN).await;
    }
}
