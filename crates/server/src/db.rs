//! The database pool and its schema.

use sqlx::postgres::{PgPool, PgPoolOptions};

use crate::error::ServerError;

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

/// Brings the schema up to date. Migrations the database holds that this
/// image lacks (a newer release ran here, and this is the way back to the
/// one before) are skipped rather than refused, since migrations add
/// before they remove.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.set_ignore_missing(true);
    migrator.run(pool).await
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

/// Refuses a name other than the one this database's community was set up
/// under: its members' accounts, links and passkeys carry that name, so
/// under another they'd all be stranded. A server set up before the name
/// was kept keeps the one it runs under now.
pub async fn keep_domain(
    pool: &PgPool,
    domain: &comvoip_core::address::Host,
) -> Result<(), ServerError> {
    const NAME: &str = "domain";
    if let Some(stored) = setting(pool, NAME).await? {
        let stored = String::from_utf8_lossy(&stored);
        if *stored != domain.to_string() {
            return Err(ServerError::Config(format!(
                "this server is {stored}, and a server's name can't change, since accounts and \
                 invite links carry it; set COMVOIP_DOMAIN back to {stored}"
            )));
        }
        return Ok(());
    }
    let set_up: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM governance_log WHERE space = 0)")
            .fetch_one(pool)
            .await?;
    if set_up {
        set_setting(pool, NAME, domain.to_string().as_bytes()).await?;
    }
    Ok(())
}

pub async fn delete_setting(pool: &PgPool, name: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM server_settings WHERE name = $1")
        .bind(name)
        .execute(pool)
        .await?;
    Ok(())
}
