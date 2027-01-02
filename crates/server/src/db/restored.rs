//! Readies a database that a backup was loaded into, beside the server's own,
//! before it takes that one's place: `moosed after-restore`. What can't be
//! known from the backup alone is read in the one in use.

use sqlx::postgres::{PgConnectOptions, PgConnection};
use sqlx::{AssertSqlSafe, Connection as _};

use super::{AFTER_RESTORE, WENT_BACK};

/// What the database in use holds and the restored one doesn't.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Lost {
    pub messages: u64,
    pub accounts: u64,
    /// Entries of the log: who is in a community, its channels and roles.
    pub changes: u64,
    /// Devices whose half of the key to what they hold is only in the one in use.
    pub devices: u64,
    /// The names of files that the restored one names, and that were deleted
    /// since the backup was made.
    pub files: Vec<String>,
}

/// The last message number that was given in the one in use.
const NUMBERED: &str =
    "SELECT coalesce(max(last_value), 0) FROM pg_sequences WHERE sequencename = 'messages_id_seq'";

/// Readies the database `beside`, all of it or nothing. Doing it twice does no
/// harm. `url` names the one in use, which is only read. `made` is when the
/// backup was made, in Unix seconds, where that is known; `name`, where the
/// server goes on under another name, that one.
pub async fn ready(
    url: &str,
    beside: &str,
    made: Option<i64>,
    name: Option<&moose_identity::address::Host>,
) -> Result<Lost, sqlx::Error> {
    let options = url.parse::<PgConnectOptions>()?;
    if options.get_database() == Some(beside) {
        return Err(sqlx::Error::Configuration(
            "the server uses that database itself".into(),
        ));
    }
    let mut restored = PgConnection::connect_with(&options.clone().database(beside)).await?;
    let mut in_use = in_use(&options).await?;
    let mut lost = Lost::default();
    let mut numbered = None;
    if let Some(in_use) = &mut in_use {
        numbered = Some(
            sqlx::query_scalar::<_, i64>(NUMBERED)
                .fetch_one(&mut *in_use)
                .await?,
        );
        lost = missing(in_use, &mut restored).await?;
    }
    sqlx::query("SELECT set_config('moose.backup_made', $1, false), set_config('moose.numbered', $2, false), set_config('moose.went_back', 'yes', false)")
        .bind(made.map_or(String::new(), |made| made.to_string()))
        .bind(numbered.map_or(String::new(), |last| last.to_string()))
        .execute(&mut restored)
        .await?;
    // `AFTER_RESTORE` ends it.
    sqlx::raw_sql("BEGIN").execute(&mut restored).await?;
    end_what_was_open(&mut restored).await?;
    if let Some(in_use) = &mut in_use
        && goes_on_from(in_use, &mut restored, made).await?
    {
        end_sessions(in_use, &mut restored).await?;
        lost.files = deleted_files(in_use, &mut restored).await?;
        past_its_rights_number(in_use, &mut restored).await?;
    }
    if let Some(name) = name {
        super::set_setting(&mut restored, super::DOMAIN, name.as_str().as_bytes()).await?;
    }
    sqlx::raw_sql(AFTER_RESTORE).execute(&mut restored).await?;
    restored.close().await?;
    if let Some(in_use) = in_use {
        in_use.close().await?;
    }
    Ok(lost)
}

/// None where there is none, or nothing in it yet.
async fn in_use(options: &PgConnectOptions) -> Result<Option<PgConnection>, sqlx::Error> {
    let mut connection = match PgConnection::connect_with(options).await {
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("3D000") => return Ok(None),
        connection => connection?,
    };
    let there = has(&mut connection, "server_settings").await?;
    Ok(there.then_some(connection))
}

async fn has(conn: &mut PgConnection, table: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(table)
        .fetch_one(conn)
        .await
}

async fn both_have(
    one: &mut PgConnection,
    other: &mut PgConnection,
    table: &str,
) -> Result<bool, sqlx::Error> {
    Ok(has(one, table).await? && has(other, table).await?)
}

/// Whether the one in use is the same server's, and went on from this backup:
/// then what it lacks was ended or deleted. After another restore in between
/// it may lack what was merely left behind by that.
async fn goes_on_from(
    in_use: &mut PgConnection,
    restored: &mut PgConnection,
    made: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let Some(made) = made else { return Ok(false) };
    if !both_have(in_use, restored, "server_key").await? {
        return Ok(false);
    }
    let key = "SELECT seed FROM server_key WHERE id = 1";
    let ours: Option<Vec<u8>> = sqlx::query_scalar(key).fetch_optional(&mut *in_use).await?;
    let theirs: Option<Vec<u8>> = sqlx::query_scalar(key).fetch_optional(restored).await?;
    let went_back: Option<i64> = sqlx::query_scalar(AssertSqlSafe(WENT_BACK))
        .fetch_one(in_use)
        .await?;
    Ok(ours.is_some() && ours == theirs && went_back.is_none_or(|at| at < made))
}

async fn end_what_was_open(restored: &mut PgConnection) -> Result<(), sqlx::Error> {
    // A device that saw a later version of a vault mustn't take one that is made
    // from here on for it.
    if has(restored, "vault_versions").await? {
        sqlx::query("UPDATE vault_versions SET version = version + (1::bigint << 32)")
            .execute(restored)
            .await?;
    }
    Ok(())
}

/// How much of each kind is in the one in use alone.
async fn missing(
    in_use: &mut PgConnection,
    restored: &mut PgConnection,
) -> Result<Lost, sqlx::Error> {
    let mut lost = Lost::default();
    if both_have(in_use, restored, "messages").await? {
        // Numbers only rise. The place of a deleted one may be far ahead.
        let last: i64 = sqlx::query_scalar(
            "SELECT coalesce(max(id), 0) FROM messages WHERE deleted_hash IS NULL",
        )
        .fetch_one(&mut *restored)
        .await?;
        let later: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM messages WHERE id > $1 AND deleted_hash IS NULL",
        )
        .bind(last)
        .fetch_one(&mut *in_use)
        .await?;
        lost.messages = later as u64;
    }
    for (table, column, count) in [
        ("home_accounts", "name", &mut lost.accounts),
        ("governance_log", "hash", &mut lost.changes),
        ("device_locks", "id", &mut lost.devices),
    ] {
        if !both_have(in_use, restored, table).await? {
            continue;
        }
        let all: Vec<String> =
            sqlx::query_scalar(AssertSqlSafe(format!("SELECT {column}::text FROM {table}")))
                .fetch_all(&mut *in_use)
                .await?;
        let gone: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT count(*) FROM unnest($1::text[]) AS a (one)
             WHERE NOT EXISTS (SELECT FROM {table} WHERE {column}::text = one)"
        )))
        .bind(all)
        .fetch_one(&mut *restored)
        .await?;
        *count = gone as u64;
    }
    Ok(lost)
}

/// Ends the sign-ins that ended since: signed out, of a device that was
/// removed, or before a new password.
async fn end_sessions(
    in_use: &mut PgConnection,
    restored: &mut PgConnection,
) -> Result<(), sqlx::Error> {
    if !both_have(in_use, restored, "account_sessions").await? {
        return Ok(());
    }
    let open: Vec<Vec<u8>> = sqlx::query_scalar("SELECT token_hash FROM account_sessions")
        .fetch_all(in_use)
        .await?;
    sqlx::query(
        "DELETE FROM account_sessions
         WHERE NOT EXISTS (SELECT FROM unnest($1::bytea[]) AS o (one) WHERE one = token_hash)",
    )
    .bind(open)
    .execute(restored)
    .await?;
    Ok(())
}

async fn deleted_files(
    in_use: &mut PgConnection,
    restored: &mut PgConnection,
) -> Result<Vec<String>, sqlx::Error> {
    if !both_have(in_use, restored, "blobs").await? {
        return Ok(Vec::new());
    }
    let there: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT id FROM blobs WHERE NOT removed AND NOT doomed")
            .fetch_all(in_use)
            .await?;
    sqlx::query_scalar(
        "SELECT encode(id, 'hex') FROM blobs
         WHERE complete AND NOT EXISTS (SELECT FROM unnest($1::bytea[]) AS t (one) WHERE one = id)
         ORDER BY id",
    )
    .bind(there)
    .fetch_all(restored)
    .await
}

/// No token that the one in use ended counts again, whatever the clock says.
async fn past_its_rights_number(
    in_use: &mut PgConnection,
    restored: &mut PgConnection,
) -> Result<(), sqlx::Error> {
    if !both_have(in_use, restored, "tokens_ended").await? {
        return Ok(());
    }
    let numbers: Vec<(i16, i64)> = sqlx::query_as("SELECT id, number FROM tokens_ended")
        .fetch_all(in_use)
        .await?;
    for (id, number) in numbers {
        sqlx::query("UPDATE tokens_ended SET number = greatest(number, $2) WHERE id = $1")
            .bind(id)
            .bind(number)
            .execute(&mut *restored)
            .await?;
    }
    Ok(())
}
