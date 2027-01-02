//! What the server's operator does to the accounts whose home is here:
//! list, suspend, resume and delete them (`moosed accounts`). The command
//! runs beside the server, so it tells every running process through the
//! database, and each closes the account's connections.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_proto::Message;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use sqlx::postgres::PgListener;

use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;
use moose_identity::identity::{Document, KnownIdentity};
use moose_proto::v1::{self as pb, ErrorCode};

use crate::App;
use crate::community::CommunityService;
use crate::delivery::ended::By;
use crate::error::{ApiError, ServerError};

/// Carries the identity key (unpadded base64url) of an account that may no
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
    /// The server its person made their home since, as far as this one knows.
    pub moved: Option<String>,
}

/// The host in the address of the account's document `i`, unless it is this
/// server, `$1`.
const MOVED: &str = "nullif(split_part(i.address, '@', 2), $1)";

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
pub async fn list(pool: &PgPool, domain: &Host) -> Result<Vec<Account>, ServerError> {
    const DAY: &str = "'YYYY-MM-DD'";
    let accounts = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT a.name, to_char(a.created_at AT TIME ZONE 'UTC', {DAY}) AS made,
                to_char(max(s.used_at) AT TIME ZONE 'UTC', {DAY}) AS used,
                count(s.id) AS sign_ins,
                to_char(a.suspended_at AT TIME ZONE 'UTC', {DAY}) AS suspended,
                {MOVED} AS moved
         FROM home_accounts a
         LEFT JOIN identities i USING (identity_key)
         LEFT JOIN account_sessions s ON s.name = a.name AND s.expires_at > now()
         GROUP BY a.name, i.address ORDER BY a.name"
    )))
    .bind(domain.to_string())
    .fetch_all(pool)
    .await?;
    Ok(accounts)
}

/// Signs `name` out here and lets none of its devices in here until
/// [`resume`]. Its data stays, and people elsewhere still see it.
pub async fn suspend(pool: &PgPool, name: &str) -> Result<(), Refusal> {
    let mut tx = crate::helpers::begin(pool).await?;
    if !shut(&mut tx, name, false).await? {
        return Err(Refusal::Unknown(name.into()));
    }
    crate::delivery::ended::raise(&mut tx, By::Operator).await?;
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
    let keys = keys_here(&mut *tx, name).await?;
    if keys.is_empty() {
        return Ok(false);
    }
    let keys = with_earlier(&mut *tx, &keys).await?;
    sqlx::query("DELETE FROM account_sessions WHERE name = $1")
        .bind(name)
        .execute(&mut *tx)
        .await?;
    crate::account::signin::drop_password(&mut *tx, name).await?;
    crate::helpers::settle(&mut *tx, name).await?;
    ended(tx, &keys).await?;
    Ok(true)
}

/// The accounts here of whoever has one of `keys`, by name.
async fn named_by(
    tx: &mut sqlx::PgConnection,
    keys: &[Vec<u8>],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT name FROM home_accounts WHERE identity_key = ANY($1)
         UNION SELECT name FROM account_member_keys WHERE member_key = ANY($1)
         ORDER BY name",
    )
    .bind(keys)
    .fetch_all(tx)
    .await
}

/// Suspends the account here of whoever has one of `keys`, if there is one,
/// in the transaction that bans them from this server's community.
pub(crate) async fn suspend_banned(
    tx: &mut sqlx::PgConnection,
    keys: &[Vec<u8>],
) -> Result<(), ServerError> {
    let mut any = false;
    for name in named_by(&mut *tx, keys).await? {
        any |= shut(&mut *tx, &name, true).await?;
    }
    // Here the ban itself ends their tokens. A community that only lives
    // here knows nothing of it.
    let elsewhere: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM spaces WHERE landed AND kind = $1)")
            .bind(pb::SpaceKind::Community as i32 as i16)
            .fetch_one(&mut *tx)
            .await?;
    if any && elsewhere {
        crate::delivery::ended::raise(tx, By::Operator).await?;
    }
    Ok(())
}

/// Lets the accounts in again that the ban of whoever has one of `keys`
/// suspended.
pub(crate) async fn resume_unbanned(
    tx: &mut sqlx::PgConnection,
    keys: &[Vec<u8>],
) -> Result<(), ServerError> {
    for name in named_by(&mut *tx, keys).await? {
        let changed = sqlx::query(
            "UPDATE home_accounts SET suspended_at = NULL, suspended_by_ban = false
             WHERE name = $1 AND suspended_by_ban",
        )
        .bind(&name)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed > 0 {
            crate::helpers::settle(&mut *tx, &name).await?;
        }
    }
    Ok(())
}

/// Lets a suspended account sign in again.
pub async fn resume(pool: &PgPool, name: &str) -> Result<(), Refusal> {
    let mut tx = crate::helpers::begin(pool).await?;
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
    crate::helpers::settle(&mut tx, name).await?;
    tx.commit().await?;
    Ok(())
}

/// Deletes `name` and what only it had here; its devices keep what they
/// have, and go on opening it. One that owns a community here, at `domain`, goes only with
/// `owner` ([`owns`]): nobody could manage that community afterwards.
pub async fn delete(pool: &PgPool, domain: &Host, name: &str, owner: bool) -> Result<(), Refusal> {
    if !owner && owns_a_community(pool, domain, name).await? {
        return Err(Refusal::Owner(name.into()));
    }
    let mut tx = pool.begin().await?;
    if !erase(&mut tx, domain, name, false).await? {
        return Err(Refusal::Unknown(name.into()));
    }
    tx.commit().await?;
    Ok(())
}

/// Whether `name` owns this server's community or one it hosts, as their
/// logs in the database say.
async fn owns_a_community(pool: &PgPool, domain: &Host, name: &str) -> Result<bool, Refusal> {
    let keys = keys_here(&mut *pool.acquire().await?, name).await?;
    if keys.is_empty() {
        return Err(Refusal::Unknown(name.into()));
    }
    let hosted: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM spaces WHERE landed AND kind = $1 ORDER BY id")
            .bind(pb::SpaceKind::Community as i32 as i16)
            .fetch_all(pool)
            .await?;
    for space in std::iter::once(0).chain(hosted) {
        let (events, here) = (crate::events::Events::new(1), Some(domain.clone()));
        let community =
            CommunityService::load_space(pool.clone(), events, space as u64, None, here, None)
                .await?;
        if owns(&community, &keys).await {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the holder of `keys` owns `community`, which this server serves,
/// so that others would miss them: this server's own, or one that has other
/// members.
pub(crate) async fn owns(community: &CommunityService, keys: &[Vec<u8>]) -> bool {
    let own = community.space() == 0;
    community.is_hosted_community().await
        && community
            .inspect(|c| {
                (own || c.members.len() > 1)
                    && keys.iter().any(|k| c.owner.as_bytes().as_slice() == k)
            })
            .await
            == Some(true)
}

/// How long what was said to a deleted account's devices can still be heard:
/// as long as a device may stay away and come back.
const WORD_DAYS: i32 = crate::account::signin::RETURN_DAYS;

/// The keys by which `name` takes part here: its identity key, first, and
/// the member keys it showed when it made this server its home. None for a
/// name without an account.
pub(crate) async fn keys_here(
    tx: &mut sqlx::PgConnection,
    name: &str,
) -> Result<Vec<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT key FROM (
             SELECT identity_key AS key, 0 AS place FROM home_accounts WHERE name = $1
             UNION ALL
             SELECT member_key, 1 FROM account_member_keys WHERE name = $1) k
         ORDER BY place, key",
    )
    .bind(name)
    .fetch_all(tx)
    .await
}

/// `keys`, and each that they replaced by a key change here.
async fn with_earlier(
    tx: &mut sqlx::PgConnection,
    keys: &[Vec<u8>],
) -> Result<Vec<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar(
        // A key change's statement names the key it moved to.
        "WITH RECURSIVE earlier AS (
             SELECT unnest($1::bytea[]) AS key
             UNION
             SELECT r.old_identity_key FROM identity_rotations r JOIN earlier e
                 ON position(e.key IN r.statement) > 0)
         SELECT key FROM earlier",
    )
    .bind(keys)
    .fetch_all(tx)
    .await
}

/// Whether a session of `device`, which showed that it holds its key, is
/// signed in to an account here that none of `keys` is or was the key of. One
/// that moved away may have changed its key there, so it doesn't count.
pub(crate) async fn signed_in_to_another(
    pool: &PgPool,
    device: &PublicKey,
    keys: &[PublicKey],
) -> Result<bool, sqlx::Error> {
    let accounts: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT DISTINCT a.identity_key FROM account_sessions s JOIN home_accounts a USING (name)
         WHERE s.proved_device = $1 AND s.device_key = $1
           AND NOT EXISTS (SELECT 1 FROM announced_moves m WHERE m.identity_key = a.identity_key)",
    )
    .bind(device.to_vec())
    .fetch_all(pool)
    .await?;
    if accounts.is_empty() {
        return Ok(false);
    }
    let known = with_earlier(&mut *pool.acquire().await?, &accounts).await?;
    Ok(!keys.iter().any(|k| known.contains(&k.to_vec())))
}

/// Deletes the account `name`, and with it its ways in, its vault, what
/// waited for it and every table's note of its keys, earlier ones too, but
/// these: a hash of each, by which none comes back; the word to a device to
/// delete what it kept, for [`WORD_DAYS`], which the person had ordered or,
/// with `devices`, goes to each; and what others' spaces, messages, requests
/// and reports hold of it, which are theirs. Devices that aren't told so go
/// on opening what they keep, so their remote-wipe shares stay, naming
/// nobody. Its document goes once no space here lists it
/// (`identity::expire`). What someone left behind who made another server
/// their home goes alone: they stay who they are in spaces here, and their
/// devices still hear where they went, for as long.
/// Returns false for a name without an account.
pub(crate) async fn erase(
    tx: &mut sqlx::PgConnection,
    domain: &Host,
    name: &str,
    devices: bool,
) -> Result<bool, ServerError> {
    let moved: Option<bool> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {MOVED} IS NOT NULL
         FROM home_accounts a LEFT JOIN identities i USING (identity_key)
         WHERE a.name = $2 FOR UPDATE OF a"
    )))
    .bind(domain.to_string())
    .bind(name)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(moved) = moved else {
        return Ok(false);
    };
    let keys = keys_here(&mut *tx, name).await?;
    let keys = with_earlier(&mut *tx, &keys).await?;
    let devices = devices && !moved;
    // An account from before the table may have none of its devices noted.
    for document in documents_of(&mut *tx, &keys).await? {
        crate::identity::note_listed(&mut *tx, &document).await?;
    }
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
    if devices {
        sqlx::query(
            "INSERT INTO removed_devices (identity_key, device_key)
             SELECT identity_key, device_key FROM listed_devices WHERE identity_key = ANY($1)
             ON CONFLICT DO NOTHING",
        )
        .bind(&keys)
        .execute(&mut *tx)
        .await?;
    }
    if !moved {
        erase_from_spaces(tx, &keys).await?;
        sqlx::query("DELETE FROM announced_moves WHERE identity_key = ANY($1)")
            .bind(&keys)
            .execute(&mut *tx)
            .await?;
    }
    for table in ["removed_devices", "announced_moves"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET lapses_at = now() + make_interval(days => $2)
             WHERE identity_key = ANY($1)"
        )))
        .bind(&keys)
        .bind(WORD_DAYS)
        .execute(&mut *tx)
        .await?;
    }
    crate::identity::erase_listed(&mut *tx, &keys).await?;
    sqlx::query("DELETE FROM signed_out_devices WHERE identity_key = ANY($1)")
        .bind(&keys)
        .execute(&mut *tx)
        .await?;
    if !moved {
        ended(tx, &keys).await?;
        let own = keys.first().and_then(|k| PublicKey::from_bytes(k).ok());
        let by = own
            .as_ref()
            .filter(|_| devices)
            .map_or(By::Operator, By::Member);
        crate::delivery::ended::raise(tx, by).await?;
    }
    Ok(true)
}

/// Every key of the people whom the keys `banned` name: those they changed
/// to since, and those by which an account here takes part. Asked for each
/// conversation someone opens, so it reads nobody else's.
pub(crate) async fn all_keys_of(
    pool: &PgPool,
    banned: Vec<Vec<u8>>,
) -> Result<std::collections::HashSet<Vec<u8>>, ServerError> {
    let mut named: std::collections::HashSet<Vec<u8>> = banned.iter().cloned().collect();
    let mut changed = banned;
    while !changed.is_empty() {
        let statements: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT statement FROM identity_rotations WHERE old_identity_key = ANY($1)",
        )
        .bind(&changed)
        .fetch_all(pool)
        .await?;
        changed.clear();
        for statement in statements {
            let corrupt = |e| ServerError::Corrupt(format!("a stored key change: {e}"));
            let signed = pb::Signed::decode(statement.as_slice()).map_err(corrupt)?;
            let to = pb::RotationStatement::decode(signed.body.as_slice()).map_err(corrupt)?;
            if named.insert(to.new_identity_key.clone()) {
                changed.push(to.new_identity_key);
            }
        }
    }
    if named.is_empty() {
        return Ok(named);
    }
    let theirs: Vec<Vec<u8>> = sqlx::query_scalar(
        "WITH accounts AS (
             SELECT name FROM home_accounts WHERE identity_key = ANY($1)
             UNION SELECT name FROM account_member_keys WHERE member_key = ANY($1))
         SELECT identity_key FROM home_accounts WHERE name IN (SELECT name FROM accounts)
         UNION SELECT member_key FROM account_member_keys
               WHERE name IN (SELECT name FROM accounts)",
    )
    .bind(named.iter().cloned().collect::<Vec<_>>())
    .fetch_all(pool)
    .await?;
    named.extend(theirs);
    Ok(named)
}

/// The stored documents of `keys`.
async fn documents_of(
    tx: &mut sqlx::PgConnection,
    keys: &[Vec<u8>],
) -> Result<Vec<Document>, ServerError> {
    let stored: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT document FROM identities WHERE identity_key = ANY($1)")
            .bind(keys)
            .fetch_all(tx)
            .await?;
    let corrupt = |e: String| ServerError::Corrupt(format!("a stored document: {e}"));
    stored
        .iter()
        .map(|document| {
            let signed =
                pb::Signed::decode(document.as_slice()).map_err(|e| corrupt(e.to_string()))?;
            moose_identity::identity::verify_document(&signed).map_err(|e| corrupt(e.to_string()))
        })
        .collect()
}

/// Deletes what the holder of `keys` left ready for others in spaces here
/// and where they were seen, and lets none of the keys in again.
async fn erase_from_spaces(
    tx: &mut sqlx::PgConnection,
    keys: &[Vec<u8>],
) -> Result<(), ServerError> {
    for of_keys in [
        "DELETE FROM key_packages WHERE device_key IN
             (SELECT device_key FROM listed_devices WHERE identity_key = ANY($1))",
        "DELETE FROM claimed_key_packages WHERE device_key IN
             (SELECT device_key FROM listed_devices WHERE identity_key = ANY($1))",
        "DELETE FROM push_wakes WHERE device IN
             (SELECT device_key FROM listed_devices WHERE identity_key = ANY($1))",
        "DELETE FROM member_presence WHERE identity_key = ANY($1)",
        "DELETE FROM attestations WHERE signer = ANY($1)",
        "DELETE FROM member_statuses WHERE member = ANY($1)",
        "DELETE FROM commit_senders WHERE identity = ANY($1)",
        "UPDATE commit_senders SET start_by = NULL WHERE start_by = ANY($1)",
        "DELETE FROM commit_pace WHERE identity = ANY($1)",
        "INSERT INTO closed_identities (key_hash) SELECT sha256(key) FROM unnest($1::bytea[]) key
         ON CONFLICT DO NOTHING",
        "DELETE FROM identity_rotations WHERE old_identity_key = ANY($1)",
    ] {
        sqlx::query(of_keys).bind(keys).execute(&mut *tx).await?;
    }
    // Kept as anyone's who has no account here: until no space lists it.
    crate::identity::mark_erased(tx, keys).await?;
    Ok(())
}

/// Tells every process, once the transaction commits, to close the
/// connections of `keys`.
async fn ended(tx: &mut sqlx::PgConnection, keys: &[Vec<u8>]) -> Result<(), ServerError> {
    for key in keys {
        sqlx::query("SELECT pg_notify($1, $2)")
            .bind(CHANNEL)
            .bind(B64.encode(key))
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// What someone hears whose account here is suspended.
pub(crate) const SUSPENDED: &str = "Your account is suspended on this server. Ask whoever runs it.";
/// And whose account here was deleted.
const DELETED: &str = "Your account on this server was deleted.";

/// Every key that `identity` is known by here: those `known`, a log's
/// record of it, holds too, so that a key change leaves no way past what the
/// operator did.
pub(crate) fn keys_of(identity: &PublicKey, known: Option<&KnownIdentity>) -> Vec<PublicKey> {
    let mut keys = known.map(KnownIdentity::key_history).unwrap_or_default();
    if !keys.contains(identity) {
        keys.push(*identity);
    }
    keys
}

/// Why nobody signs in at this server with an identity that had `keys`:
/// its account here is suspended, or was deleted. An older key of a
/// suspended account counts as its present one.
pub(crate) async fn shut_out(
    db: impl sqlx::PgExecutor<'_>,
    keys: &[PublicKey],
) -> Result<Option<ApiError>, sqlx::Error> {
    Ok(shut_out_since(db, keys).await?.map(|(why, _)| why))
}

/// As [`shut_out`], with the time since when, in Unix seconds.
pub(crate) async fn shut_out_since(
    db: impl sqlx::PgExecutor<'_>,
    keys: &[PublicKey],
) -> Result<Option<(ApiError, u64)>, sqlx::Error> {
    let hashes: Vec<Vec<u8>> = keys
        .iter()
        .map(|k| Sha256::digest(k.as_bytes()).to_vec())
        .collect();
    let keys: Vec<Vec<u8>> = keys.iter().map(PublicKey::to_vec).collect();
    let (suspended, deleted): (Option<i64>, Option<i64>) = sqlx::query_as(
        "WITH RECURSIVE later AS (
             SELECT old_identity_key, statement FROM identity_rotations
             WHERE old_identity_key = ANY($1)
             UNION
             SELECT r.old_identity_key, r.statement FROM identity_rotations r JOIN later l
                 ON position(r.old_identity_key IN l.statement) > 0)
         SELECT (SELECT floor(extract(epoch FROM min(suspended_at)))::bigint FROM (
                     SELECT identity_key AS key, suspended_at FROM home_accounts
                     WHERE suspended_at IS NOT NULL
                     UNION ALL
                     SELECT member_key, suspended_at FROM account_member_keys
                     JOIN home_accounts USING (name)
                     WHERE suspended_at IS NOT NULL) suspended
                 WHERE key = ANY($1)
                    OR EXISTS (SELECT 1 FROM later
                               WHERE position(suspended.key IN statement) > 0)),
                (SELECT floor(extract(epoch FROM min(closed_at)))::bigint
                 FROM closed_identities WHERE key_hash = ANY($2))",
    )
    .bind(keys)
    .bind(hashes)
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

/// Every key that `identity` is known by in a space here: a log may hold a
/// key change that this server, as the account's home, doesn't.
pub(crate) async fn keys_anywhere(app: &App, identity: &PublicKey) -> Vec<PublicKey> {
    let known = app.community.member_identity(identity).await;
    let mut keys = keys_of(identity, known.as_ref());
    for space in app.spaces.all().await {
        let known = space.member_identity(identity).await;
        for key in known.iter().flat_map(KnownIdentity::key_history) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

/// Everyone connected here, by a relay (relay.rs) too, with every key they
/// are known by.
async fn connected(app: &App) -> Vec<(PublicKey, Vec<PublicKey>)> {
    let identities: Vec<PublicKey> = {
        let presence = app.presence.lock().expect("presence lock");
        presence.keys().copied().collect()
    };
    let mut connected = Vec::with_capacity(identities.len());
    for identity in identities {
        connected.push((identity, keys_anywhere(app, &identity).await));
    }
    connected
}

/// Closes the connections here of accounts that ended unheard, and has the
/// calls checked.
async fn close_ended(app: &App) -> Result<(), sqlx::Error> {
    for (identity, keys) in connected(app).await {
        if shut_out(&app.pool, &keys).await?.is_some() {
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
                app.doors.changed();
                app.events.shut_out(ended);
                for (identity, keys) in connected(app).await {
                    if identity != ended && keys.contains(&ended) {
                        app.events.shut_out(identity);
                    }
                }
                // Its connection to a call isn't to this server.
                app.calls.recheck_all();
            }
        }
    }
}
