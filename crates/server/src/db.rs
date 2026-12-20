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

/// What a database put back from a backup needs before it's used; the
/// installer runs the same file when it restores one.
const AFTER_RESTORE: &str = include_str!("../../../deploy/after-restore.sql");

/// Runs [`AFTER_RESTORE`] when this database isn't the one the server last
/// ran on, as when someone restored a backup by hand. PostgreSQL numbers
/// each database and table as it makes them, and a backup doesn't carry the
/// numbers: the database's own changes when it is made again, the table's
/// when `pg_restore --clean` makes the tables again in the same one, and
/// the system's on another machine. A server that has no numbers saved yet
/// saves them and changes nothing. A copy of the whole disk put back has
/// the same numbers, so it isn't noticed.
pub async fn after_restore(pool: &PgPool) -> Result<(), sqlx::Error> {
    // Held until the connection goes back, so that of several processes
    // starting together only the first does it.
    let mut connection = pool.acquire().await?;
    sqlx::raw_sql("SELECT pg_advisory_lock(hashtext('after_restore'))")
        .execute(&mut *connection)
        .await?;
    let done = async {
        let (now, seen): (String, Option<String>) = sqlx::query_as(
            "SELECT s.system_identifier || '/' || d.oid || '/' || 'server_settings'::regclass::oid, \
             (SELECT convert_from(value, 'UTF8') FROM server_settings WHERE name = 'database_seen') \
             FROM pg_database d, pg_control_system() s WHERE d.datname = current_database()",
        )
        .fetch_one(&mut *connection)
        .await?;
        match seen {
            Some(seen) if seen == now => {}
            Some(_) => {
                tracing::warn!(
                    "this database was put back from a backup; moving its message numbers on and \
                     deleting what may have been used since"
                );
                sqlx::raw_sql(AFTER_RESTORE)
                    .execute(&mut *connection)
                    .await?;
            }
            None => {
                sqlx::query("INSERT INTO server_settings (name, value) VALUES ('database_seen', convert_to($1, 'UTF8'))")
                    .bind(now)
                    .execute(&mut *connection)
                    .await?;
            }
        }
        Ok(())
    }
    .await;
    sqlx::raw_sql("SELECT pg_advisory_unlock(hashtext('after_restore'))")
        .execute(&mut *connection)
        .await?;
    done
}

pub async fn setting(pool: &PgPool, name: &str) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM server_settings WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

pub async fn set_setting(
    to: impl sqlx::PgExecutor<'_>,
    name: &str,
    value: &[u8],
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO server_settings (name, value) VALUES ($1, $2) ON CONFLICT (name) DO UPDATE SET value = $2")
        .bind(name)
        .bind(value)
        .execute(to)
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

/// The setting that holds the server's name, from the moment its community
/// is founded.
pub const DOMAIN: &str = "domain";

/// Refuses a name other than the one this database's community was set up
/// under: its members' accounts, links and passkeys carry that name, so
/// under another they'd all be stranded. A server set up before the name
/// was kept keeps the one it runs under now.
pub async fn keep_domain(
    pool: &PgPool,
    domain: &comvoip_core::address::Host,
) -> Result<(), ServerError> {
    if let Some(stored) = setting(pool, DOMAIN).await? {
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
        set_setting(pool, DOMAIN, domain.to_string().as_bytes()).await?;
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
