//! Telling others of what was stored, once it was: also where the
//! database's answer to a commit got lost, as when it stops or stands still
//! just then. Whoever asked for it is told that it failed, and may be answered
//! as a repeat when they try again, so nobody else would hear of it.

use std::time::Duration;

use sqlx::{PgConnection, PgPool, Postgres, Transaction};

/// How often the database is asked what became of a commit, until it says.
/// No more of them wait than connections had a commit under way as it went.
pub(crate) const ASKED_EVERY: Duration = Duration::from_secs(1);

/// A transaction, by the number the database gave it.
pub(crate) struct Stamp(String);

impl Stamp {
    /// As a statement of the transaction returned `pg_current_xact_id()`.
    pub fn given(number: String) -> Self {
        Self(number)
    }

    pub async fn of(tx: &mut PgConnection) -> Result<Self, sqlx::Error> {
        sqlx::query_scalar("SELECT pg_current_xact_id()::text")
            .fetch_one(tx)
            .await
            .map(Self)
    }

    /// Whether it was stored; None while it is under way, as a commit is that
    /// a database standing still has yet to read. One the database lost as it
    /// crashed may have its number given out again: where something would be
    /// told that isn't so, what it stored is looked for too.
    pub async fn stored(&self, pool: &PgPool) -> Result<Option<bool>, sqlx::Error> {
        let status: Result<Option<String>, _> =
            sqlx::query_scalar("SELECT pg_xact_status($1::text::xid8)")
                .bind(&self.0)
                .fetch_one(pool)
                .await;
        match status {
            Ok(status) => Ok(match status.as_deref() {
                Some("in progress") => None,
                Some("committed") => Some(true),
                _ => Some(false),
            }),
            // A number not given out yet: lost in a crash.
            Err(e) if code(&e).as_deref() == Some("22023") => Ok(Some(false)),
            Err(e) => Err(e),
        }
    }

    /// Whether it was stored, once the database says so.
    pub async fn settled(&self, pool: &PgPool) -> bool {
        loop {
            if let Ok(Some(stored)) = self.stored(pool).await {
                return stored;
            }
            tokio::time::sleep(ASKED_EVERY).await;
        }
    }
}

fn code(e: &sqlx::Error) -> Option<String> {
    let code = e.as_database_error()?.code()?;
    Some(code.into_owned())
}

/// Commits `tx`. Where that fails and it was stored all the same, `late` runs
/// once the database says so.
pub(crate) async fn commit(
    pool: &PgPool,
    mut tx: Transaction<'_, Postgres>,
    late: impl Future<Output = ()> + Send + 'static,
) -> Result<(), sqlx::Error> {
    let stamp = Stamp::of(&mut tx).await?;
    let done = tx.commit().await;
    if done.is_err() {
        let pool = pool.clone();
        tokio::spawn(async move {
            if stamp.settled(&pool).await {
                late.await;
            }
        });
    }
    done
}

/// Commits `tx`, and has `tell` run once it is stored: at once, or as
/// [`commit`] says.
pub(crate) async fn commit_and_tell(
    pool: &PgPool,
    mut tx: Transaction<'_, Postgres>,
    tell: impl Future<Output = ()> + Send + 'static,
) -> Result<(), sqlx::Error> {
    let stamp = Stamp::of(&mut tx).await?;
    match tx.commit().await {
        Ok(()) => {
            tell.await;
            Ok(())
        }
        Err(lost) => {
            let pool = pool.clone();
            tokio::spawn(async move {
                if stamp.settled(&pool).await {
                    tell.await;
                }
            });
            Err(lost)
        }
    }
}
