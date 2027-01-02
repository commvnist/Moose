//! The database pool and its schema.

pub mod line;
mod only;
pub mod restored;

pub use only::{LOOKED_EVERY, Only, SERVING, WAIT};

use std::sync::Arc;
use std::time::{Duration, Instant};

use moose_identity::chain::CLOCK_SLACK;
use sqlx::migrate::{Migrate as _, MigrateError};
use sqlx::postgres::{PgConnectOptions, PgConnection, PgPool, PgPoolOptions};
use sqlx::{Connection as _, Executor as _};

use crate::error::ServerError;

/// A day this version was made after, in SQL: a clock that says less is wrong.
pub(crate) const MADE_ON: &str = "TIMESTAMPTZ '2026-12-27 00:00:00+00'";

/// What the database is to do about a server gone without a word, as
/// [`line`] does about the database: end its connections, and with them the
/// locks they hold, after a minute and not after two hours.
/// Set once connected, not as it connects: a pooler between refuses who asks
/// there for what it doesn't know.
const WHERE_THE_SERVER_IS_GONE: &str = "SET tcp_keepalives_idle = 30;
    SET tcp_keepalives_interval = 10;
    SET tcp_keepalives_count = 3;
    SET tcp_user_timeout = 60000";

/// Connects, retrying for up to 60 seconds while the database starts, and
/// brings the schema up to date.
pub async fn connect(url: &str) -> Result<PgPool, sqlx::Error> {
    let pool = pool(url, line::PATIENCE).await?;
    migrate(&pool).await?;
    Ok(pool)
}

/// As [`connect`], with an eye on the room left on the disk members' files
/// are on, which as installed is the database's too.
pub async fn open(config: &crate::config::Config) -> Result<PgPool, sqlx::Error> {
    let pool = pool(&config.database_url, line::PATIENCE).await?;
    migrate_within(&pool, MIGRATED_WITHIN, free_in(&config.media_dir)).await?;
    Ok(pool)
}

/// How many bytes a server may still write in `folder`; `None` where that
/// can't be told.
fn free_in(folder: &std::path::Path) -> Option<u64> {
    let disk = rustix::fs::statvfs(folder).ok()?;
    Some(disk.f_bavail.saturating_mul(disk.f_frsize))
}

/// As [`connect`], with the schema as it is and `patience` with a database
/// that doesn't answer.
pub async fn pool(url: &str, patience: line::Patience) -> Result<PgPool, sqlx::Error> {
    let options = url.parse::<PgConnectOptions>()?;
    let mut attempt = 0;
    loop {
        let connecting = async {
            // One reached through a file is on this machine, and gone with it.
            if options.get_socket().is_some() || options.get_host().starts_with('/') {
                return pooled(None).connect_with(options.clone()).await;
            }
            let database = line::Database {
                host: address_in(url)
                    .unwrap_or_else(|| options.get_host().trim_matches(['[', ']']).to_owned()),
                port: options.get_port(),
            };
            database.is_there(Duration::from_secs(5)).await?;
            let mut first = PgConnection::connect_with(&options).await?;
            let own = line::socket_of(&mut first, database.port).await?.is_some();
            first.close().await?;
            if own {
                let watch = line::Watch::start(patience);
                pooled(Some((watch, options.get_port())))
                    .connect_with(options.clone())
                    .await
            } else {
                let port = line::start(database, patience).await?;
                // The host stays named for TLS, which checks it.
                let options = options.clone();
                let options = options.hostaddr(std::net::Ipv4Addr::LOCALHOST).port(port);
                pooled(None).connect_with(options).await
            }
        };
        match connecting.await {
            Ok(pool) => return Ok(pool),
            Err(e) if attempt < 30 => {
                attempt += 1;
                tracing::warn!(error = %e, attempt, "database not reachable yet; retrying in 2 s");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// `watch` ends its connections, to the port beside it, once the database is
/// gone.
fn pooled(watch: Option<(Arc<line::Watch>, u16)>) -> PgPoolOptions {
    PgPoolOptions::new()
        .max_connections(20)
        .acquire_timeout(Duration::from_secs(5))
        .after_connect(move |connection, _| {
            let watch = watch.clone();
            Box::pin(async move {
                if let Some((watch, port)) = watch {
                    watch.hold(connection, port).await?;
                }
                match connection.execute(WHERE_THE_SERVER_IS_GONE).await {
                    // Only what the database does about a lost server.
                    Err(e @ sqlx::Error::Database(_)) => {
                        tracing::debug!(error = %e, "the database takes no settings for a lost server");
                    }
                    done => {
                        done?;
                    }
                }
                Ok(())
            })
        })
}

/// The address `url` or the environment gives beside the host's name, which
/// the library connects to in its place and doesn't tell.
fn address_in(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    let given = url.query_pairs().filter(|(name, _)| name == "hostaddr");
    let given = given.last().map(|(_, address)| address.into_owned());
    let set = || std::env::var("PGHOSTADDR").ok();
    let is_one = |address: &String| address.parse::<std::net::IpAddr>().is_ok();
    given.or_else(|| set().filter(is_one))
}

/// How long a process waits while another changes the schema: an index on
/// many messages may take minutes to build.
const MIGRATED_WITHIN: Duration = Duration::from_secs(10 * 60);
/// How long a database that ended while it built an index has to start again.
const COMES_BACK_WITHIN: Duration = Duration::from_secs(60);

/// Brings the schema up to date. Migrations the database holds that this
/// image lacks (a newer release ran here, and this is the way back to the
/// one before) are skipped rather than refused, since migrations add
/// before they remove.
pub async fn migrate(pool: &PgPool) -> Result<(), MigrateError> {
    migrate_within(pool, MIGRATED_WITHIN, None).await
}

/// As [`migrate`], once no other process does, which may take `within`, on a
/// disk with `free` bytes left if that is known.
///
/// An index makes queries quick and changes nothing else, so one there is no
/// room for waits for a start with more. That is looked at before: the
/// database ends when its disk is full, and doesn't start again until
/// somebody makes room.
pub async fn migrate_within(
    pool: &PgPool,
    within: Duration,
    free: Option<u64>,
) -> Result<(), MigrateError> {
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.set_ignore_missing(true);
    // The lock goes with this connection, however this ends.
    let mut connection = pool.acquire().await?.detach();
    take_turn(&mut connection, within).await?;
    let done = match drop_unfinished_indexes(&mut connection, &migrator).await {
        Ok(()) => bring_up_to_date(&mut connection, &migrator, free).await,
        Err(e) => Err(e),
    };
    let e = match done {
        Err(e) if lacks_room(&e) => e,
        done => {
            if done.is_ok() {
                without_calls_of_before(&mut connection).await?;
            }
            connection.close().await?;
            return done;
        }
    };
    // Lost with the database, or in a state nobody knows.
    drop(connection);
    let started = Instant::now();
    let mut connection = loop {
        match pool.acquire().await {
            Ok(connection) => break connection.detach(),
            Err(_) if started.elapsed() < COMES_BACK_WITHIN => {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Err(_) => return Err(e),
        }
    };
    take_turn(&mut connection, within).await?;
    let left = without_indexes(&mut connection, &migrator).await?;
    if left > 0 {
        tracing::error!(error = %e, "{NO_ROOM}");
    }
    // Unfinished, it takes room, and time of each write.
    if let Err(e) = drop_unfinished_indexes(&mut connection, &migrator).await {
        tracing::warn!(error = %e, "what was built of the index couldn't be dropped; dropped at the next start");
    }
    without_calls_of_before(&mut connection).await?;
    connection.close().await?;
    Ok(())
}

/// Where an update was taken back and made again, 0.17 stored key packages for
/// calls meanwhile. Nothing here tells them from those for channels.
async fn without_calls_of_before(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    connection
        .execute(
            "DELETE FROM key_packages WHERE call;
             DELETE FROM claimed_key_packages WHERE call",
        )
        .await?;
    Ok(())
}

const NO_ROOM: &str = "an index of the database isn't built yet: the disk had too little room, or the database stopped meanwhile; the server runs without it, slower at times, and builds it at its next start, once there is room";

/// Runs the migrations yet to be done, but for the indexes where `free`
/// bytes are too few to build them.
async fn bring_up_to_date(
    connection: &mut PgConnection,
    migrator: &sqlx::migrate::Migrator,
    free: Option<u64>,
) -> Result<(), MigrateError> {
    if let Some(free) = free {
        let size: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
            .fetch_one(&mut *connection)
            .await?;
        // An index and the log of its build took a fifteenth of a database of
        // 2.3 GB. The rest is for all that is written beside it.
        let enough = 256 * 1024 * 1024 + size.unsigned_abs() / 8;
        if free < enough {
            if without_indexes(connection, migrator).await? > 0 {
                tracing::error!(free, enough, "{NO_ROOM}");
            }
            return Ok(());
        }
    }
    // Takes the lock again, which the connection that has it may.
    migrator.run(connection).await
}

/// Runs the migrations yet to be done but for those that only build an index
/// without blocking writes, and says how many those are.
async fn without_indexes(
    connection: &mut PgConnection,
    migrator: &sqlx::migrate::Migrator,
) -> Result<usize, MigrateError> {
    connection
        .ensure_migrations_table(&migrator.table_name)
        .await?;
    let done = connection
        .list_applied_migrations(&migrator.table_name)
        .await?;
    let waits = |m: &sqlx::migrate::Migration| {
        !built_without_blocking(m.sql.as_str()).is_empty()
            && !done.iter().any(|d| d.version == m.version)
    };
    let (left, now): (Vec<_>, Vec<_>) = migrator.iter().cloned().partition(waits);
    let mut now = sqlx::migrate::Migrator::with_migrations(now);
    now.set_ignore_missing(true);
    now.run(connection).await?;
    Ok(left.len())
}

/// How many indexes a database with the migrations `done` still waits for.
pub fn indexes_left(done: &[i64]) -> usize {
    sqlx::migrate!("./migrations")
        .iter()
        .filter(|m| !done.contains(&m.version))
        .map(|m| built_without_blocking(m.sql.as_str()).len())
        .sum()
}

/// Whether the database ran out of disk space or memory, or ended meanwhile,
/// as it does where there is no room for its own log.
fn lacks_room(e: &MigrateError) -> bool {
    let (MigrateError::Execute(e) | MigrateError::ExecuteMigration(e, _)) = e else {
        return false;
    };
    let code = e.as_database_error().and_then(|e| e.code());
    matches!(e, sqlx::Error::Io(_))
        || code.is_some_and(|code| ["53100", "53200", "57P02"].contains(&code.as_ref()))
}

/// Drops each index a migration builds without blocking writes that is
/// left invalid. Such a build, cut off part way, leaves its index behind
/// invalid and its migration not recorded as done; the migration's
/// `IF NOT EXISTS` would then keep the invalid index, which no query uses.
/// Dropped, the migration builds it again. Only migrations build these
/// indexes, and none does while this process holds the migrator's lock.
async fn drop_unfinished_indexes(
    connection: &mut PgConnection,
    migrator: &sqlx::migrate::Migrator,
) -> Result<(), MigrateError> {
    let built: Vec<String> = migrator
        .iter()
        .flat_map(|m| built_without_blocking(m.sql.as_str()))
        .collect();
    let unfinished: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid
         WHERE NOT i.indisvalid AND c.relnamespace = current_schema()::regnamespace
           AND c.relname = ANY($1)",
    )
    .bind(&built)
    .fetch_all(&mut *connection)
    .await?;
    for name in unfinished {
        tracing::warn!(
            index = name,
            "an index whose build was cut off is dropped, to be built again"
        );
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DROP INDEX CONCURRENTLY IF EXISTS \"{name}\""
        )))
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

/// The names of the indexes `sql` builds without blocking writes.
fn built_without_blocking(sql: &str) -> Vec<String> {
    sql.split("CREATE INDEX CONCURRENTLY IF NOT EXISTS ")
        .skip(1)
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect()
        })
        .collect()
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

/// What a database put back from a backup needs before it's used.
const AFTER_RESTORE: &str = include_str!("db/after-restore.sql");

/// Moves the steps of the encryption groups past every one given out since
/// the backup: given out again, a step would have two keys, and whoever
/// holds one can't read what is sealed with the other. Apps take a group
/// whose step jumped this far for lost, keep its keys and start it again
/// (moose-client's `restored`).
///
/// How far goes by the clock, 2^20 steps for each minute since 2026, so
/// that the same backup put back twice repeats none either. A group past
/// step 2^62 stays where it is, so that no step goes past what the database
/// can hold.
const MOVE_STEPS: &str = r"
DO $$
DECLARE
    further CONSTANT BIGINT := greatest(1,
        floor(extract(epoch FROM now() - TIMESTAMPTZ '2026-01-01 00:00:00+00') / 60)::bigint) << 20;
BEGIN
    -- Where each channel really was: no key is of the steps between.
    UPDATE group_segments s SET last_epoch = s.channel_start + g.epoch - s.group_start
        FROM groups g
        WHERE g.space = s.space AND g.channel = s.group_name AND g.epoch >= s.group_start
            AND g.epoch BETWEEN 1 AND 1::bigint << 62
            AND s.ended_at_head IS NULL AND s.last_epoch IS NULL;
    UPDATE groups SET epoch = epoch + further
        WHERE epoch BETWEEN 1 AND 1::bigint << 62;
    UPDATE server_settings
        SET value = convert_to(jsonb_set(convert_from(value, 'UTF8')::jsonb, '{steps_moved}', 'true')::text, 'UTF8')
        WHERE name = 'restored';
END
$$";

/// The other half of what a restore does to message numbers, for a backup that
/// lacked the column for it until it was migrated: [`AFTER_RESTORE`] does the
/// same in one that has it. Each conversation keeps the last number that may
/// have been given, even where nobody writes there again.
///
/// Done once for each mark.
const NOTE_NUMBERS: &str = r"
DO $$
DECLARE
    last CONSTANT BIGINT := nextval('messages_id_seq');
BEGIN
    INSERT INTO messages (space, id, channel, sender_device, epoch, envelope, server_time, deleted_hash)
        SELECT s.id, last, 0, '', 0, '', 0, sha256('')
        FROM (SELECT id FROM spaces
              UNION SELECT 0 WHERE EXISTS (SELECT 1 FROM governance_log WHERE space = 0)) s
        ON CONFLICT DO NOTHING;
    UPDATE server_settings
        SET value = convert_to(jsonb_set(convert_from(value, 'UTF8')::jsonb, '{numbers_noted}', 'true')::text, 'UTF8')
        WHERE name = 'restored';
END
$$";

/// When this database last went back in time, in Unix seconds, or null. The
/// newest restore's mark alone doesn't tell: where the database is moved by
/// hand later, with nothing lost, that move's mark takes its place. So a
/// server keeps the time beside it ([`KEEP_WENT_BACK`]).
pub(crate) const WENT_BACK: &str = "
    SELECT coalesce(
        (SELECT floor((r->>'at')::float8)::bigint
         FROM (SELECT convert_from(value, 'UTF8')::jsonb AS r
               FROM server_settings WHERE name = 'restored') AS mark
         WHERE (r->>'went_back')::boolean),
        (SELECT convert_from(value, 'UTF8')::bigint
         FROM server_settings WHERE name = 'went_back_at'))";

const KEEP_WENT_BACK: &str = r"
INSERT INTO server_settings (name, value)
    SELECT 'went_back_at', convert_to(floor((r->>'at')::float8)::bigint::text, 'UTF8')
    FROM (SELECT convert_from(value, 'UTF8')::jsonb AS r
          FROM server_settings WHERE name = 'restored') AS mark
    WHERE (r->>'went_back')::boolean
    ON CONFLICT (name) DO UPDATE SET value = excluded.value";

/// Runs [`AFTER_RESTORE`] when this database isn't the one the server last
/// ran on, as when someone restored a backup by hand. PostgreSQL numbers
/// each database and table as it makes them, and a backup doesn't carry the
/// numbers: the database's own changes when it is made again, the table's
/// when `pg_restore --clean` makes the tables again in the same one, and
/// the system's on another machine. A server that has no numbers saved yet
/// saves them and changes nothing. A copy of the whole disk put back has
/// the same numbers, so it isn't noticed.
///
/// Then runs [`MOVE_STEPS`], which puts every device out of every group
/// until it is started again, so only where the owner said that the database
/// went back in time (`moose restore`). A database noticed here may as well
/// have been moved to another machine with nothing lost.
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
        // Before a move by hand, noticed below, takes the mark's place.
        sqlx::raw_sql(KEEP_WENT_BACK)
            .execute(&mut *connection)
            .await?;
        match seen {
            Some(seen) if seen == now => {}
            Some(_) => {
                tracing::warn!(
                    "this database was put in place by hand; moving its message numbers on and \
                     deleting one-time keys, in case it is from a backup"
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
        let restored: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT value FROM server_settings WHERE name = 'restored'")
                .fetch_optional(&mut *connection)
                .await?;
        let restored: Option<serde_json::Value> =
            restored.and_then(|r| serde_json::from_slice(&r).ok());
        if let Some(restored) = &restored
            && restored["numbers_noted"] != true
        {
            sqlx::raw_sql(NOTE_NUMBERS)
                .execute(&mut *connection)
                .await?;
        }
        if let Some(restored) = restored
            && restored["steps_moved"] == false
        {
            if restored["went_back"] == true {
                tracing::info!(
                    "moving the encryption groups' steps on after a restore; apps start the \
                     groups again by themselves"
                );
                sqlx::raw_sql(MOVE_STEPS).execute(&mut *connection).await?;
            } else {
                tracing::warn!(
                    "whoever put this database in place has to say whether anything written \
                     since is missing from it: run `sudo /opt/moose/moose doctor`"
                );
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

/// Whether this database was put back to an earlier state within the last
/// `days`, as the owner said (`moose restore`).
pub(crate) async fn went_back_within(
    db: impl sqlx::PgExecutor<'_>,
    days: i32,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT coalesce(to_timestamp(({WENT_BACK})) > now() - make_interval(days => $1), false)"
    )))
    .bind(days)
    .fetch_one(db)
    .await
}

/// When the steps were made that a restore lost: after the backup, where it is
/// known of when that is, and before the restore. Unix seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lost {
    pub(crate) since: Option<u64>,
    pub(crate) until: u64,
}

impl Lost {
    pub(crate) fn has(&self, at: u64) -> bool {
        let since = self.since.unwrap_or(0).saturating_sub(CLOCK_SLACK);
        (since..=self.until.saturating_add(CLOCK_SLACK)).contains(&at)
    }
}

/// As [`went_back_within`]: what that restore can have lost. When its backup
/// was made isn't known where the mark was replaced since.
pub(crate) async fn lost_within(
    db: impl sqlx::PgExecutor<'_>,
    days: i32,
) -> Result<Option<Lost>, sqlx::Error> {
    let lost: Option<(i64, Option<i64>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT at, (SELECT (r->>'backup')::bigint
                     FROM (SELECT convert_from(value, 'UTF8')::jsonb AS r
                           FROM server_settings WHERE name = 'restored') AS mark
                     WHERE (r->>'went_back')::boolean)
         FROM (SELECT ({WENT_BACK}) AS at) AS back
         WHERE to_timestamp(at) > now() - make_interval(days => $1)"
    )))
    .bind(days)
    .fetch_optional(db)
    .await?;
    let seconds = |at: i64| u64::try_from(at).unwrap_or(0);
    Ok(lost.map(|(at, backup)| Lost {
        since: backup.map(seconds),
        until: seconds(at),
    }))
}

pub async fn setting(pool: &PgPool, name: &str) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM server_settings WHERE name = $1")
        .bind(name)
        .fetch_optional(pool)
        .await
}

/// The numbers of the messages that this server lost, each time it was put back
/// to an older backup (db/after-restore.sql): those after the first of two,
/// up to and with the second.
pub async fn numbers_lost(pool: &PgPool) -> Result<Vec<(u64, u64)>, sqlx::Error> {
    let lost = setting(pool, "numbers_lost").await?;
    Ok(lost
        .and_then(|lost| serde_json::from_slice(&lost).ok())
        .unwrap_or_default())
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
/// under: its members' accounts and links carry that name, so under
/// another they'd all be stranded. A server set up before the name was kept
/// keeps the one it runs under now.
pub async fn keep_domain(
    pool: &PgPool,
    domain: &moose_identity::address::Host,
) -> Result<(), ServerError> {
    if let Some(stored) = setting(pool, DOMAIN).await? {
        let stored = String::from_utf8_lossy(&stored);
        if *stored != domain.to_string() {
            return Err(ServerError::Config(format!(
                "this server is {stored}, and another name here would strand everybody in it; set \
                 MOOSE_DOMAIN back to {stored}. To move it, see \"Move to another address\" in \
                 docs/self-hosting.md"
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

/// The step at which a group begins that this database holds nothing of, if
/// it went back in time: as far on as [`MOVE_STEPS`] moved the others.
/// However long ago that was: a device may hold the lost group until it
/// connects again.
pub async fn steps_lost(conn: &mut PgConnection) -> Result<Option<u64>, sqlx::Error> {
    let further: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT greatest(1, floor((at
                    - extract(epoch FROM TIMESTAMPTZ '2026-01-01 00:00:00+00')::float8) / 60)::bigint) << 20
         FROM (SELECT ({WENT_BACK}) AS at) AS back
         WHERE at IS NOT NULL"
    )))
    .fetch_optional(conn)
    .await?;
    Ok(further.map(|f| f as u64))
}
