//! The database pool and its schema.

use std::time::{Duration, Instant};

use sqlx::migrate::{Migrate as _, MigrateError};
use sqlx::postgres::{PgConnection, PgPool, PgPoolOptions};
use sqlx::{Connection as _, Executor as _};

/// Connects, retrying for up to 60 seconds while the database starts, and
/// brings the schema up to date.
pub async fn connect(url: &str) -> Result<PgPool, sqlx::Error> {
    let mut attempt = 0;
    let pool = loop {
        match PgPoolOptions::new()
            .max_connections(20)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect(url)
            .await
        {
            Ok(pool) => break pool,
            Err(e) if attempt < 30 => {
                attempt += 1;
                tracing::warn!(error = %e, attempt, "database not reachable yet; retrying in 2 s");
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
            Err(e) => return Err(e),
        }
    };
    migrate(&pool).await?;
    Ok(pool)
}

/// How long a process waits while another changes the schema: an index on
/// many messages may take minutes to build.
const MIGRATED_WITHIN: Duration = Duration::from_secs(10 * 60);

/// Brings the schema up to date. Migrations the database holds that this
/// image lacks (a newer release ran here, and this is the way back to the
/// one before) are skipped rather than refused, since migrations add
/// before they remove.
pub async fn migrate(pool: &PgPool) -> Result<(), MigrateError> {
    migrate_within(pool, MIGRATED_WITHIN).await
}

/// As [`migrate`], once no other process does, which may take `within`.
pub async fn migrate_within(pool: &PgPool, within: Duration) -> Result<(), MigrateError> {
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.set_ignore_missing(true);
    // The lock goes with this connection, however this ends.
    let mut connection = pool.acquire().await?.detach();
    take_turn(&mut connection, within).await?;
    // Takes the lock again, which the connection that has it may.
    let done = migrator.run(&mut connection).await;
    connection.close().await?;
    done
}

/// Takes the migrator's own lock, which every release takes, for a moment
/// at a time. Waiting for it without end is a statement under way, and an
/// index built without blocking writes waits for each of those to end: the
/// two would wait for each other.
async fn take_turn(connection: &mut PgConnection, within: Duration) -> Result<(), MigrateError> {
    let started = Instant::now();
    // Well under the second after which the database looks for a deadlock.
    connection.execute("SET lock_timeout = '200ms'").await?;
    let mut told = false;
    while let Err(e) = connection.lock().await {
        let taken = match &e {
            MigrateError::Execute(sqlx::Error::Database(e)) => e.code().as_deref() == Some("55P03"),
            _ => false,
        };
        if !taken {
            return Err(e);
        }
        if started.elapsed() > within {
            return Err(MigrateError::Source(
                "another process is still changing the database's schema. See its log, and start this again once it is done"
                    .into(),
            ));
        }
        if !told {
            told = true;
            tracing::info!("another process is changing the database's schema; waiting for it");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    connection.execute("RESET lock_timeout").await?;
    Ok(())
}

pub async fn setting(pool: &PgPool, name: &str) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM server_settings WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

pub async fn set_setting(pool: &PgPool, name: &str, value: &[u8]) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO server_settings (name, value) VALUES ($1, $2) ON CONFLICT (name) DO UPDATE SET value = $2")
        .bind(name)
        .bind(value)
        .execute(pool)
        .await?;
    Ok(())
}

/// Setting `name`, stored as `first` where it isn't set yet: the same for
/// every process, and from then on.
pub async fn settled(pool: &PgPool, name: &str, first: &[u8]) -> Result<Vec<u8>, sqlx::Error> {
    sqlx::query("INSERT INTO server_settings (name, value) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(name)
        .bind(first)
        .execute(pool)
        .await?;
    sqlx::query_scalar("SELECT value FROM server_settings WHERE name = $1")
        .bind(name)
        .fetch_one(pool)
        .await
}

pub async fn delete_setting(pool: &PgPool, name: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM server_settings WHERE name = $1")
        .bind(name)
        .execute(pool)
        .await?;
    Ok(())
}
