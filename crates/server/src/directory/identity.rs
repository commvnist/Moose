//! Device login and the identity documents this server holds.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use futures_util::TryStreamExt;
use futures_util::future::BoxFuture;
use moose_crypto::keys::{PublicKey, Purpose};
use moose_identity::identity::{self, Document, IdentityError, KnownIdentity};
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode, Signed, community_entry::Change};
use sqlx::PgPool;

use crate::community::CommunityService;
use crate::error::{ApiError, ServerError};
use crate::events::Events;
use crate::limits::{Episodes, Limiter};
use crate::told;

/// How many documents of people not seen here before are kept, per site
/// (an IPv6 /56, else the IPv4 address) and in all: of one past either,
/// nothing is kept and nobody is refused, so its person signs in as before
/// and only their later documents go unchecked against this one here. It
/// bounds what invented identities can store in [`UNLISTED_DAYS`] days: at
/// 8 KiB each, about 1 GB from one site.
pub struct Newcomers {
    by_site: Limiter<String>,
    all: Limiter<()>,
    unkept: Episodes<()>,
}

impl Default for Newcomers {
    fn default() -> Self {
        Self {
            by_site: Limiter::new(60.0 / 3600.0, 100.0),
            all: Limiter::new(500.0 / 3600.0, 2000.0),
            unkept: Episodes::default(),
        }
    }
}

impl Newcomers {
    /// Whether the document of someone new here, from `ip`, is kept.
    pub fn keeps(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let site = crate::community::site(ip);
        let kept = self.by_site.take(&site, now).is_ok() && self.all.take(&(), now).is_ok();
        if !kept && self.unkept.first((), now) {
            tracing::warn!(
                "more new people sign in than documents are kept for; they sign in all the same"
            );
        }
        kept
    }
}

/// How long the document of someone without an account here, whom no space
/// here lists, is kept after they last signed in. It holds their keys and
/// removed devices to what this server saw: once gone, a device they
/// removed could sign in with a document from before, until one of their
/// own does, but to nothing, since nothing here is theirs any more.
const UNLISTED_DAYS: i32 = 90;

/// Deletes the documents of people not seen for [`UNLISTED_DAYS`] days who
/// have no account here and are in none of `spaces`.
pub async fn expire(pool: &PgPool, spaces: &[&CommunityService]) -> Result<(), sqlx::Error> {
    const OLD: &str = "updated_at < now() - make_interval(days => $1)
        AND NOT EXISTS (SELECT 1 FROM home_accounts a WHERE a.identity_key = identities.identity_key)";
    let old: Vec<Vec<u8>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT identity_key FROM identities WHERE {OLD}"
    )))
    .bind(UNLISTED_DAYS)
    .fetch_all(pool)
    .await?;
    let mut old: HashSet<Vec<u8>> = old.into_iter().collect();
    for space in spaces {
        if old.is_empty() {
            return Ok(());
        }
        space
            .inspect(|c| {
                for member in c.members.keys() {
                    old.remove(member.as_bytes().as_slice());
                }
            })
            .await;
    }
    // Someone who signed in or made an account since is kept.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM identities WHERE {OLD} AND identity_key = ANY($2)"
    )))
    .bind(UNLISTED_DAYS)
    .bind(old.into_iter().collect::<Vec<_>>())
    .execute(pool)
    .await
    .map(|_| ())
}

/// A device that proved it holds a key certified by an identity.
#[derive(Clone, Debug)]
pub struct Session {
    pub identity: PublicKey,
    pub device: PublicKey,
    /// The door its own connection came through, where one is known.
    pub way: Option<crate::doors::Door>,
}

fn bad_signature() -> ApiError {
    ApiError::new(
        ErrorCode::BadSignature,
        "This device's sign-in could not be verified. Sign in again on this device.",
    )
}

/// The document and the device `auth` signs in with, if that device signed
/// `nonce` as this server's challenge and the document verifies.
pub(crate) fn read_login<'a>(
    server_name: &str,
    nonce: &[u8],
    auth: &'a pb::Auth,
) -> Result<(&'a Signed, Document, PublicKey), ApiError> {
    let presented = auth
        .identity_document
        .as_ref()
        .ok_or(ApiError::malformed())?;
    let device = PublicKey::from_bytes(&auth.device_key).map_err(|_| ApiError::malformed())?;
    let signed = auth
        .challenge_signature
        .as_ref()
        .ok_or(ApiError::malformed())?;
    let body = device
        .verify(Purpose::LoginChallenge, signed)
        .map_err(|_| bad_signature())?;
    let challenge = pb::LoginChallenge::decode(body).map_err(|_| ApiError::malformed())?;
    if challenge.nonce != nonce || challenge.server_name != server_name {
        return Err(bad_signature());
    }
    let claimed = identity::verify_document(presented).map_err(|_| bad_signature())?;
    Ok((presented, claimed, device))
}

/// Checks a login: the document verifies, the device signed this server's
/// challenge, and the newest document this server knows still lists the
/// device. `known` is what the community log knows of the identity, if it
/// is a member, since its log can carry newer recovery changes; `keeps`,
/// whether the document of someone new here is stored.
pub async fn login(
    pool: &PgPool,
    events: &Arc<Events>,
    server_name: &str,
    nonce: &[u8],
    auth: &pb::Auth,
    known: Option<KnownIdentity>,
    keeps: impl FnOnce() -> bool,
) -> Result<Session, LoginError> {
    let (presented, claimed, device) =
        read_login(server_name, nonce, auth).map_err(LoginError::Api)?;
    // Before anything of it is stored.
    let keys = crate::operator::keys_of(&claimed.identity_key, known.as_ref());
    if let Some(why) = crate::operator::shut_out(pool, &keys).await? {
        return Err(LoginError::Api(why));
    }
    let new = known.is_none()
        && stored_document(pool, &claimed.identity_key)
            .await?
            .is_none();
    let document = if new && !keeps() {
        claimed
    } else {
        accept_document(pool, events, presented, known, Some((&device, server_name)))
            .await?
            .0
    };
    match document.device(&device) {
        Ok(_) => {
            // Seen today, for [`expire`].
            sqlx::query(
                "UPDATE identities SET updated_at = now()
                 WHERE identity_key = $1 AND updated_at < now() - interval '1 day'",
            )
            .bind(document.identity_key.as_bytes().as_slice())
            .execute(pool)
            .await?;
            Ok(Session {
                identity: document.identity_key,
                device,
                way: None,
            })
        }
        Err(_) => Err(LoginError::Api(ApiError {
            newest_document: signed_form(pool, &document).await?.map(Box::new),
            ..ApiError::new(
                ErrorCode::DeviceRevoked,
                "This device was removed from your account. Sign in again to add it back.",
            )
        })),
    }
}

/// How far back in the community's log `signed_form` looks: a refused
/// device comes back again and again.
const LOOK_BACK: i64 = 10_000;

/// `document` as its identity signed it, from what is stored or else from
/// the end of the community's log, which may hold a newer one.
async fn signed_form(pool: &PgPool, document: &Document) -> Result<Option<Signed>, ServerError> {
    let is_it =
        |s: &Signed| identity::verify_document(s).is_ok_and(|d| d.digest == document.digest);
    if let Some(stored) = stored_document(pool, &document.identity_key)
        .await?
        .filter(is_it)
    {
        return Ok(Some(stored));
    }
    let mut entries = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT entry FROM (
             SELECT entry, sequence FROM governance_log WHERE space = 0
             ORDER BY sequence DESC LIMIT $2
         ) newest
         WHERE position($1 IN entry) > 0 ORDER BY sequence DESC",
    )
    .bind(document.identity_key.as_bytes().as_slice())
    .bind(LOOK_BACK)
    .fetch(pool);
    while let Some(entry) = entries.try_next().await? {
        let carried = Signed::decode(entry.as_slice())
            .ok()
            .and_then(|s| moose_log::community::decode_entry(&s.body))
            .and_then(|e| match e.change {
                Some(Change::UpdateIdentity(u)) => u.document,
                Some(Change::Join(j)) => j.identity_document,
                _ => None,
            });
        if let Some(found) = carried.filter(is_it) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("{0:?}")]
    Api(ApiError),
    #[error(transparent)]
    Server(#[from] ServerError),
}

impl From<sqlx::Error> for LoginError {
    fn from(e: sqlx::Error) -> Self {
        LoginError::Server(e.into())
    }
}

/// Stores a member's own newer document, sent by the device `publisher`
/// names. Returns it when it changed what is stored, so members can be
/// told; an unchanged or older one returns `None`. Where it fails and the
/// document was stored all the same, `late` runs.
pub async fn publish(
    pool: &PgPool,
    events: &Arc<Events>,
    server_name: &str,
    publisher: &Session,
    presented: &Signed,
    known: KnownIdentity,
    late: BoxFuture<'static, ()>,
) -> Result<Option<Signed>, LoginError> {
    let document =
        identity::verify_document(presented).map_err(|_| LoginError::Api(bad_signature()))?;
    if document.identity_key != publisher.identity {
        return Err(LoginError::Api(ApiError::new(
            ErrorCode::NotPermitted,
            "You can only publish your own identity.",
        )));
    }
    let device = Some((&publisher.device, server_name));
    let (_, changed) = accept(pool, events, presented, Some(known), device, late).await?;
    Ok(changed)
}

/// Verifies a presented document against what is known of its identity and
/// stores it if it is newer. Returns the newest document known, which may
/// be the stored one when the presented one is older, and the signed
/// document if storing it changed the stored row. A stored change closes
/// the open connections of the devices it newly revokes, wherever they
/// are.
///
/// `device` is the device that signed for the request, if one did, and this
/// server's name. An account here takes a new address only from a device
/// signed in to it (`may_readdress`); from anyone else the document is
/// answered for, and not stored.
pub async fn accept_document(
    pool: &PgPool,
    events: &Arc<Events>,
    presented: &Signed,
    known: Option<KnownIdentity>,
    device: Option<(&PublicKey, &str)>,
) -> Result<(Document, Option<Signed>), LoginError> {
    let late = Box::pin(std::future::ready(()));
    accept(pool, events, presented, known, device, late).await
}

/// `accept_document`, with `late` as [`publish`] says.
async fn accept(
    pool: &PgPool,
    events: &Arc<Events>,
    presented: &Signed,
    known: Option<KnownIdentity>,
    device: Option<(&PublicKey, &str)>,
    late: BoxFuture<'static, ()>,
) -> Result<(Document, Option<Signed>), LoginError> {
    let mut late = Some(late);
    loop {
        // Decided again on the document stored meanwhile, if any was.
        let known = known.clone();
        if let Some(accepted) =
            accept_over_stored(pool, events, presented, known, device, &mut late).await?
        {
            return Ok(accepted);
        }
    }
}

/// `accept_document`, once: `None` if another document was stored between
/// reading the stored one and writing over it.
async fn accept_over_stored(
    pool: &PgPool,
    events: &Arc<Events>,
    presented: &Signed,
    known: Option<KnownIdentity>,
    device: Option<(&PublicKey, &str)>,
    late: &mut Option<BoxFuture<'static, ()>>,
) -> Result<Option<(Document, Option<Signed>)>, LoginError> {
    let document =
        identity::verify_document(presented).map_err(|_| LoginError::Api(bad_signature()))?;
    let leaps = identity::version_leaps(document.version, crate::gateway::now_seconds());
    let stored = stored_document(pool, &document.identity_key).await?;
    // What the stored document revokes; all is new against one that no
    // longer verifies.
    let was_revoked = stored.as_ref().map(|s| {
        identity::verify_document(s)
            .map(|d| d.revoked)
            .unwrap_or_default()
    });
    let mut known = match (known, &stored) {
        (Some(mut k), Some(s)) => {
            // Either may be newer; the community's view pins the recovery
            // key, except an account's here: its own document does, since
            // anyone with the identity key could join naming another.
            let _ = k.offer_document(s);
            let follows = identity::verify_document(s).is_ok_and(|held| k.follows_from(&held));
            if !follows && holds_account(pool, &document.identity_key).await? {
                k = KnownIdentity::first_seen(s)
                    .map_err(|e| ServerError::Corrupt(e.to_string()))?;
            }
            k
        }
        (Some(k), None) => k,
        (None, Some(s)) => {
            KnownIdentity::first_seen(s).map_err(|e| ServerError::Corrupt(e.to_string()))?
        }
        (None, None) if leaps => {
            return Err(LoginError::Api(ApiError::new(
                ErrorCode::EntryRefused,
                crate::community::CLOCK_MAY_BE_WRONG,
            )));
        }
        (None, None) => {
            KnownIdentity::first_seen(presented).map_err(|_| LoginError::Api(bad_signature()))?
        }
    };
    // One whose version leaps is passed over like an older one, unless it is
    // held already.
    if leaps && known.document().digest != document.digest {
        return Ok(Some((known.document().clone(), None)));
    }
    match known.offer_document(presented) {
        Ok(_) | Err(IdentityError::StaleVersion) | Err(IdentityError::VersionConflict) => {}
        // From before the recovery key changed: passed over like any older one.
        Err(IdentityError::RecoveryMismatch) if document.version < known.document().version => {}
        Err(IdentityError::Disputed) => {
            return Err(LoginError::Api(ApiError::new(
                ErrorCode::NotPermitted,
                "This identity is disputed: two people hold its recovery key. Create a new identity, then ask to be invited again.",
            )));
        }
        Err(_) => {
            return Err(LoginError::Api(ApiError::new(
                ErrorCode::BadSignature,
                "This identity's keys changed without a signed recovery statement. Use your recovery key to sign in again.",
            )));
        }
    }
    let newest = known.document().clone();
    if newest.identity_key != document.identity_key {
        // The identity rotated away from the presented key.
        return Err(LoginError::Api(bad_signature()));
    }
    // Store the presented document if it is the newest. When the stored one
    // is, nothing changes; when the community's copy is newer than both,
    // its log already holds it.
    if newest.digest != document.digest || stored.as_ref() == Some(presented) {
        return Ok(Some((newest, None)));
    }
    // One that no longer verifies names no address to keep.
    if let Some(held) = stored
        .as_ref()
        .and_then(|s| identity::verify_document(s).ok())
        && held.address != newest.address
        && holds_account(pool, &newest.identity_key).await?
        && !may_readdress(pool, &held, &newest, device).await?
    {
        return Ok(Some((newest, None)));
    }
    let over = stored.as_ref().map(|s| s.encode_to_vec());
    let account = holds_account(pool, &newest.identity_key).await?;
    let before = stored
        .as_ref()
        .and_then(|s| identity::verify_document(s).ok());
    let by = match device {
        Some((d, _))
            if account
                && crate::account::device_signed_in(pool, &newest.identity_key, d).await? =>
        {
            Some(d)
        }
        _ => None,
    };
    let mut tx = pool.begin().await.map_err(ServerError::from)?;
    if account && let Some(before) = &before {
        crate::account::signin::document_brought(&mut tx, before, &newest, by).await?;
    }
    if !store(
        &mut *tx,
        &newest,
        presented,
        Some(&over.unwrap_or_default()),
    )
    .await?
    {
        drop(tx);
        let now = stored_document(pool, &document.identity_key).await?;
        return Ok((now == stored).then_some((newest, None)));
    }
    if account {
        for listing in before.iter().chain([&newest]) {
            note_listed(&mut tx, listing).await?;
        }
    }
    forget_other_move(&mut *tx, &newest).await?;
    // Removals new against the stored document; the rest were closed
    // when their removal was stored. With none stored, every removal:
    // a device may have signed in on the community's copy, which is
    // not stored, or alongside another first sign-in.
    let newly_revoked: Vec<PublicKey> = match &was_revoked {
        Some(was) => newest.revoked.difference(was).copied().collect(),
        None => newest.revoked.iter().copied().collect(),
    };
    let (identity, removed, to) = (newest.identity_key, newly_revoked.clone(), events.clone());
    let late = late.take();
    told::commit(pool, tx, async move {
        to.devices_revoked(identity, removed);
        if let Some(late) = late {
            late.await;
        }
    })
    .await
    .map_err(ServerError::from)?;
    events.devices_revoked(identity, newly_revoked);
    Ok(Some((newest, Some(presented.clone()))))
}

/// Drops what was said of a move elsewhere than `document`'s address: the
/// account went on from there, or came back.
pub(crate) async fn forget_other_move(
    db: impl sqlx::PgExecutor<'_>,
    document: &Document,
) -> Result<(), ServerError> {
    crate::account::records::forget_other_move(db, document).await
}

/// Stores the account's new document, as `identity_put` verified it.
pub(crate) async fn update_stored_document(
    conn: &mut sqlx::PgConnection,
    document: &Document,
    presented: &Signed,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE identities SET document = $2, version = $3, address = $4, recovery_key = $5,
                updated_at = now()
         WHERE identity_key = $1",
    )
    .bind(document.identity_key.as_bytes().as_slice())
    .bind(presented.encode_to_vec())
    .bind(document.version as i64)
    .bind(document.address.to_string())
    .bind(document.recovery.sign_key.as_bytes().as_slice())
    .execute(conn)
    .await?;
    Ok(())
}

/// Records that `member`'s app connected through this server's door.
pub(crate) async fn set_door_known(
    db: impl sqlx::PgExecutor<'_>,
    member: &[u8],
    door: Option<Vec<u8>>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE identities SET door_known = $2 WHERE identity_key = $1 AND door_known IS DISTINCT FROM $2",
    )
    .bind(member)
    .bind(door)
    .execute(db)
    .await?;
    Ok(())
}

/// Marks the identities of `keys` erased from spaces, keeping their rows as
/// anyone's until no space here lists them.
pub(crate) async fn mark_erased(
    conn: &mut sqlx::PgConnection,
    keys: &[Vec<u8>],
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE identities SET updated_at = '-infinity' WHERE identity_key = ANY($1)")
        .bind(keys)
        .execute(conn)
        .await?;
    Ok(())
}

/// A device signed itself out of the account: it no longer stands before
/// the others.
pub(crate) async fn mark_left_itself(
    conn: &mut sqlx::PgConnection,
    identity_key: &[u8],
    device_key: Option<&[u8]>,
    revoked: &[Vec<u8>],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE listed_devices SET left_itself = true
         WHERE identity_key = $1 AND device_key = $2 AND device_key = ANY($3)",
    )
    .bind(identity_key)
    .bind(device_key)
    .bind(revoked)
    .execute(conn)
    .await?;
    Ok(())
}

/// Deletes the listed devices of the identities `keys`.
pub(crate) async fn erase_listed(
    conn: &mut sqlx::PgConnection,
    keys: &[Vec<u8>],
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM listed_devices WHERE identity_key = ANY($1)")
        .bind(keys)
        .execute(conn)
        .await?;
    Ok(())
}

/// Keeps when this server first took a document listing each device of
/// `document`, an account's (see the table `listed_devices`). Of a document
/// that replaces another, the one before is noted first: an account from
/// before the table has nothing noted yet. Those of the first count as on
/// the account for ever.
pub(crate) async fn note_listed(
    conn: &mut sqlx::PgConnection,
    document: &Document,
) -> Result<(), ServerError> {
    let listed: Vec<Vec<u8>> = document
        .devices
        .iter()
        .filter(|d| !document.revoked.contains(&d.device_key))
        .map(|d| d.device_key.to_vec())
        .collect();
    sqlx::query(
        "INSERT INTO listed_devices (identity_key, device_key, turn, listed_at)
         SELECT $1, device, coalesce(last + 1, 0),
                CASE WHEN last IS NULL THEN '-infinity' ELSE now() END
         FROM unnest($2::bytea[]) device,
              (SELECT max(turn) AS last FROM listed_devices WHERE identity_key = $1) noted
         ON CONFLICT (identity_key, device_key) DO UPDATE SET left_itself = false
           WHERE listed_devices.left_itself",
    )
    .bind(document.identity_key.as_bytes().as_slice())
    .bind(listed)
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether an account here has this identity key.
pub(crate) async fn holds_account(
    pool: &PgPool,
    identity_key: &PublicKey,
) -> Result<bool, ServerError> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)")
            .bind(identity_key.as_bytes().as_slice())
            .fetch_one(pool)
            .await?,
    )
}

/// Whether `device` may give the account whose document is `held` the
/// address in `new`: only one signed in to the account, which the identity
/// key alone can't make, and only for another server, by the rule for moves
/// (`crate::account::device_may_move`), or a move back to `server_name`,
/// this one, not for another name here. The address is where people are sent
/// who look the account up, and where its own devices go.
async fn may_readdress(
    pool: &PgPool,
    held: &Document,
    new: &Document,
    device: Option<(&PublicKey, &str)>,
) -> Result<bool, ServerError> {
    let Some((device, server_name)) = device else {
        return Ok(false);
    };
    if held.address.host() == new.address.host() || held.revoked.contains(device) {
        return Ok(false);
    }
    Ok(
        crate::account::device_signed_in(pool, &held.identity_key, device).await?
            && (new.address.host().to_string() == server_name
                || crate::account::device_may_move(pool, held, device, &new.address).await?),
    )
}

pub(crate) async fn stored_document(
    pool: &PgPool,
    identity_key: &PublicKey,
) -> Result<Option<Signed>, ServerError> {
    let row: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT document FROM identities WHERE identity_key = $1")
            .bind(identity_key.as_bytes().as_slice())
            .fetch_optional(pool)
            .await?;
    row.map(|bytes| {
        Signed::decode(bytes.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))
    })
    .transpose()
}

/// Whether the newest document known of `identity`, the one stored here or one
/// of `others`, lists `device` and doesn't revoke it.
pub(crate) async fn lists_device(
    pool: &PgPool,
    identity: &PublicKey,
    device: &PublicKey,
    others: impl Iterator<Item = &Document>,
) -> Result<bool, ServerError> {
    let stored = stored_document(pool, identity).await?;
    let stored = stored.and_then(|signed| identity::verify_document(&signed).ok());
    let others = others.filter(|d| d.identity_key == *identity);
    let newest = [others.max_by_key(|d| d.version), stored.as_ref()];
    let newest = newest.into_iter().flatten().max_by_key(|d| d.version);
    Ok(newest.is_some_and(|d| d.device(device).is_ok()))
}

/// Stores a document unless a newer version is already stored. Returns
/// whether the stored row changed. `over` is the encoded document this one
/// was checked against (empty if none was stored): another stored since
/// stays. `None` where the caller holds the row, or stores a new key's.
pub(crate) async fn store(
    db: impl sqlx::PgExecutor<'_>,
    document: &Document,
    signed: &Signed,
    over: Option<&[u8]>,
) -> Result<bool, ServerError> {
    let changed = sqlx::query(
        "INSERT INTO identities (identity_key, document, version, recovery_key, address)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (identity_key) DO UPDATE
           SET document = EXCLUDED.document, version = EXCLUDED.version,
               recovery_key = EXCLUDED.recovery_key, address = EXCLUDED.address, updated_at = now()
         WHERE (identities.version < EXCLUDED.version OR identities.recovery_key <> EXCLUDED.recovery_key)
           AND ($6::bytea IS NULL OR identities.document = $6)",
    )
    .bind(document.identity_key.as_bytes().as_slice())
    .bind(signed.encode_to_vec())
    .bind(document.version as i64)
    .bind(document.recovery.sign_key.as_bytes().as_slice())
    .bind(document.address.to_string())
    .bind(over)
    .execute(db)
    .await?
    .rows_affected();
    Ok(changed > 0)
}
