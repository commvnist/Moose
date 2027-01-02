//! What the server's operator does to the accounts here:
//! list, suspend, resume and delete them (`moosed accounts`). The command
//! runs beside the server, so it tells every running process through the
//! database, and each closes the account's connections.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use sqlx::PgPool;
use sqlx::postgres::PgListener;

use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;
use moose_identity::chain::AccountState;
use moose_proto::v1::ErrorCode;

use crate::App;
use crate::account::steps;
use crate::community::CommunityService;
use crate::delivery::ended::{self as numbers, By, Of};
use crate::error::{ApiError, ServerError};

/// Carries the id (unpadded base64url) of an account that may no
/// longer be connected.
const CHANNEL: &str = "moose_account_ended";

/// An account here, as `moosed accounts` lists it.
#[derive(sqlx::FromRow)]
pub struct Account {
    pub name: String,
    /// Days as `YYYY-MM-DD`, in UTC.
    pub made: String,
    /// The last use of a sign-in it still has.
    pub used: Option<String>,
    pub sign_ins: i64,
    pub suspended: Option<String>,
}

/// Why an account wasn't changed.
#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    #[error("no account here is named {0}")]
    Unknown(String),
    #[error("{0} owns a community on this server")]
    Owner(String),
    #[error("{0}")]
    Server(#[from] ServerError),
}

impl From<sqlx::Error> for Refusal {
    fn from(e: sqlx::Error) -> Self {
        Self::Server(e.into())
    }
}

/// Every account, by name.
pub async fn list(pool: &PgPool) -> Result<Vec<Account>, ServerError> {
    const DAY: &str = "'YYYY-MM-DD'";
    let accounts = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT a.name, to_char(a.created_at AT TIME ZONE 'UTC', {DAY}) AS made,
                to_char(max(s.used_at) AT TIME ZONE 'UTC', {DAY}) AS used,
                count(s.id) AS sign_ins,
                to_char(a.suspended_at AT TIME ZONE 'UTC', {DAY}) AS suspended
         FROM home_accounts a
         LEFT JOIN account_sessions s ON s.name = a.name AND s.expires_at > now()
         GROUP BY a.name ORDER BY a.name"
    )))
    .fetch_all(pool)
    .await?;
    Ok(accounts)
}

/// Signs `name` out here and lets none of its devices in here until
/// [`resume`]. Its data stays.
pub async fn suspend(pool: &PgPool, name: &str) -> Result<(), Refusal> {
    let mut tx = pool.begin().await?;
    if !shut(&mut tx, name, false).await? {
        return Err(Refusal::Unknown(name.into()));
    }
    numbers::raise(&mut tx, Of::Community, By::Operator).await?;
    tx.commit().await?;
    Ok(())
}

/// Suspends `name` in `tx`, `by_ban` or for the operator, whose word lasts
/// longer. Returns false for a name without an account.
async fn shut(tx: &mut sqlx::PgConnection, name: &str, by_ban: bool) -> Result<bool, ServerError> {
    // The account's row is locked, so a sign-in under way ends first and
    // its session goes too, or comes after and is refused.
    sqlx::query(
        "UPDATE home_accounts SET suspended_at = coalesce(suspended_at, now()),
             suspended_by_ban = $2 AND (suspended_by_ban OR suspended_at IS NULL)
         WHERE name = $1",
    )
    .bind(name)
    .bind(by_ban)
    .execute(&mut *tx)
    .await?;
    let Some(key) = key_of(&mut *tx, name).await? else {
        return Ok(false);
    };
    crate::tags::forget(&mut *tx, name, None).await?;
    for of_name in [
        "DELETE FROM account_sessions WHERE name = $1",
        "DELETE FROM tickets WHERE name = $1",
    ] {
        sqlx::query(of_name).bind(name).execute(&mut *tx).await?;
    }
    ended(tx, &key).await?;
    numbers::raise(tx, Of::Lines, By::Operator).await?;
    Ok(true)
}

/// The name of the account here of `who`, if they have one.
async fn name_of(
    tx: &mut sqlx::PgConnection,
    who: &PublicKey,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM home_accounts WHERE identity_key = $1")
        .bind(who.as_bytes().as_slice())
        .fetch_optional(tx)
        .await
}

/// Suspends the account here of `who`, if there is one, in the transaction
/// that bans them from this server's community.
pub(crate) async fn suspend_banned(
    tx: &mut sqlx::PgConnection,
    who: &PublicKey,
) -> Result<(), ServerError> {
    if let Some(name) = name_of(&mut *tx, who).await? {
        shut(tx, &name, true).await?;
    }
    Ok(())
}

/// Lets the account in again that the ban of `who` suspended.
pub(crate) async fn resume_unbanned(
    tx: &mut sqlx::PgConnection,
    who: &PublicKey,
) -> Result<(), ServerError> {
    sqlx::query(
        "UPDATE home_accounts SET suspended_at = NULL, suspended_by_ban = false
         WHERE identity_key = $1 AND suspended_by_ban",
    )
    .bind(who.as_bytes().as_slice())
    .execute(tx)
    .await?;
    Ok(())
}

/// Lets a suspended account sign in again.
pub async fn resume(pool: &PgPool, name: &str) -> Result<(), Refusal> {
    let mut tx = pool.begin().await?;
    let changed = sqlx::query(
        "UPDATE home_accounts SET suspended_at = NULL, suspended_by_ban = false WHERE name = $1",
    )
    .bind(name)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(Refusal::Unknown(name.into()));
    }
    tx.commit().await?;
    Ok(())
}

/// Deletes `name` and what only it had here; its devices keep what they
/// have, and go on opening it. One that owns the community here, at `domain`, goes only with
/// `owner` ([`owns`]): nobody could manage that community afterwards.
pub async fn delete(pool: &PgPool, domain: &Host, name: &str, owner: bool) -> Result<(), Refusal> {
    if !owner && owns_the_community(pool, domain, name).await? {
        return Err(Refusal::Owner(name.into()));
    }
    let mut tx = pool.begin().await?;
    if !erase(&mut tx, name, false).await? {
        return Err(Refusal::Unknown(name.into()));
    }
    tx.commit().await?;
    Ok(())
}

/// Whether `name` owns this server's community, as its log in the database
/// says.
async fn owns_the_community(pool: &PgPool, domain: &Host, name: &str) -> Result<bool, Refusal> {
    let key = key_of(&mut *pool.acquire().await?, name).await?;
    let key = key.ok_or_else(|| Refusal::Unknown(name.into()))?;
    let (events, here) = (crate::events::Events::new(1), domain.clone());
    let community = CommunityService::load(pool.clone(), events, here).await?;
    Ok(owns(&community, &key).await)
}

/// Whether the holder of `key` owns `community`, this server's own, so that
/// others would miss them.
pub(crate) async fn owns(community: &CommunityService, key: &[u8]) -> bool {
    let owner = community.inspect(|c| c.owner.as_bytes().as_slice() == key);
    owner.await == Some(true)
}

/// The id of `name`'s account; `None` for a name without one.
pub(crate) async fn key_of(
    tx: &mut sqlx::PgConnection,
    name: &str,
) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
        .bind(name)
        .fetch_optional(tx)
        .await
}

/// Deletes the account `name`, and with it its ways in, its vault, what
/// waited for it and every table's note of it, but these: a hash of its id,
/// by which it never comes back; and what others' spaces, messages, requests
/// and reports hold of it, which are theirs. With `devices` the person ordered
/// it, and each device that asks deletes what it kept
/// (`changes::by_id`). Devices that aren't told so go on opening what they
/// keep, so their remote-wipe shares stay, naming nobody. Its chain goes once
/// no space here lists it (`steps::expire`).
/// Returns false for a name without an account.
pub(crate) async fn erase(
    tx: &mut sqlx::PgConnection,
    name: &str,
    devices: bool,
) -> Result<bool, ServerError> {
    let key: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1 FOR UPDATE")
            .bind(name)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(key) = key else {
        return Ok(false);
    };
    let chain = steps::named(&mut *tx, name).await?;
    crate::tags::forget(&mut *tx, name, None).await?;
    sqlx::query(if devices {
        "DELETE FROM device_locks WHERE name = $1"
    } else {
        "UPDATE device_locks SET name = NULL, device_key = '' WHERE name = $1"
    })
    .bind(name)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM home_accounts WHERE name = $1")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO closed_names (name) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    erase_from_spaces(tx, &chain, devices).await?;
    ended(tx, &key).await?;
    let by = match devices {
        true => By::Member(chain.account()),
        false => By::Operator,
    };
    numbers::raise(tx, Of::Lines, by).await?;
    numbers::raise(tx, Of::Community, by).await?;
    Ok(true)
}

/// Deletes what the account of `chain` left ready for others in spaces here
/// and where it was seen, and lets it in never again. `ordered`: by the
/// person, and not by whoever runs the server.
async fn erase_from_spaces(
    tx: &mut sqlx::PgConnection,
    chain: &AccountState,
    ordered: bool,
) -> Result<(), ServerError> {
    let account = chain.account().as_bytes().as_slice();
    let devices: Vec<Vec<u8>> = chain.devices().keys().map(PublicKey::to_vec).collect();
    for of_devices in [
        "DELETE FROM key_packages WHERE device_key = ANY($1)",
        "DELETE FROM claimed_key_packages WHERE device_key = ANY($1)",
    ] {
        sqlx::query(of_devices)
            .bind(&devices)
            .execute(&mut *tx)
            .await?;
    }
    for of_account in [
        "DELETE FROM member_presence WHERE identity_key = $1",
        "DELETE FROM attestations WHERE signer = $1",
        "DELETE FROM lost_entries WHERE giver = $1",
        "DELETE FROM member_statuses WHERE member = $1",
        "DELETE FROM commit_senders WHERE identity = $1",
        "UPDATE commit_senders SET start_by = NULL WHERE start_by = $1",
        "DELETE FROM commit_pace WHERE identity = $1",
    ] {
        sqlx::query(of_account)
            .bind(account)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "INSERT INTO closed_identities (key_hash, ordered) VALUES (sha256($1), $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(account)
    .bind(ordered)
    .execute(&mut *tx)
    .await?;
    // Kept as anyone's who has no account here: until no space lists it.
    steps::mark_erased(tx, account).await?;
    Ok(())
}

/// Tells every process, once the transaction commits, to close the
/// connections of the account `key`.
async fn ended(tx: &mut sqlx::PgConnection, key: &[u8]) -> Result<(), ServerError> {
    sqlx::query("SELECT pg_notify($1, $2)")
        .bind(CHANNEL)
        .bind(B64.encode(key))
        .execute(tx)
        .await?;
    Ok(())
}

/// What someone hears whose account here is suspended.
pub(crate) const SUSPENDED: &str = "Your account is suspended on this server. Ask whoever runs it.";
/// And whose account here was deleted.
const DELETED: &str = "Your account on this server was deleted.";

/// Why nobody signs in at this server as `account`: it is suspended here, or
/// was deleted.
pub(crate) async fn shut_out(
    db: impl sqlx::PgExecutor<'_>,
    account: &PublicKey,
) -> Result<Option<ApiError>, sqlx::Error> {
    Ok(shut_out_since(db, account).await?.map(|(why, _)| why))
}

/// As [`shut_out`], with the time since when, in Unix seconds.
pub(crate) async fn shut_out_since(
    db: impl sqlx::PgExecutor<'_>,
    account: &PublicKey,
) -> Result<Option<(ApiError, u64)>, sqlx::Error> {
    let (suspended, deleted): (Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT (SELECT floor(extract(epoch FROM suspended_at))::bigint
                 FROM home_accounts WHERE identity_key = $1),
                (SELECT floor(extract(epoch FROM closed_at))::bigint
                 FROM closed_identities WHERE key_hash = sha256($1))",
    )
    .bind(account.as_bytes().as_slice())
    .fetch_one(db)
    .await?;
    let Some(since) = suspended.into_iter().chain(deleted).min() else {
        return Ok(None);
    };
    let why = if suspended.is_some() {
        ApiError::new(ErrorCode::NotPermitted, SUSPENDED)
    } else {
        // Has the app ask whether it is to delete what it kept.
        ApiError::new(ErrorCode::DeviceRevoked, DELETED)
    };
    Ok(Some((why, u64::try_from(since).unwrap_or(0))))
}

/// Everyone connected here.
fn connected(app: &App) -> Vec<PublicKey> {
    let presence = app.presence.lock().expect("presence lock");
    presence.keys().copied().collect()
}

/// Closes the connections here of accounts that ended unheard, and has the
/// calls checked.
async fn close_ended(app: &App) -> Result<(), sqlx::Error> {
    for identity in connected(app) {
        if shut_out(&app.pool, &identity).await?.is_some() {
            app.events.shut_out(identity);
        }
    }
    app.calls.recheck_all();
    Ok(())
}

/// Closes the connections here of each account that a command ends, and
/// has its calls checked, for as long as the server runs. What was told
/// before this listened, or while the database was out of reach, is lost, so
/// each account connected here is looked up then.
pub(crate) async fn watch(app: &App) {
    loop {
        match listen(app).await {
            Ok(never) => match never {},
            Err(e) => {
                tracing::warn!(error = %e, "listening for suspended accounts failed; trying again in 5 s");
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    }

    async fn listen(app: &App) -> Result<std::convert::Infallible, sqlx::Error> {
        let mut listener = PgListener::connect_with(&app.pool).await?;
        listener.listen(CHANNEL).await?;
        close_ended(app).await?;
        loop {
            // `None`: the connection was lost and made again.
            let Some(told) = listener.try_recv().await? else {
                close_ended(app).await?;
                continue;
            };
            let identity = B64
                .decode(told.payload())
                .ok()
                .and_then(|k| PublicKey::from_bytes(&k).ok());
            if let Some(ended) = identity {
                app.events.shut_out(ended);
                // Its connection to a call isn't to this server.
                app.calls.recheck_all();
            }
        }
    }
}
