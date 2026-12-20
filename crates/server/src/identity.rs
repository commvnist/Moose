//! Device login and the identity documents this server holds.

use comvoip_core::identity::{self, Document, IdentityError, KnownIdentity};
use comvoip_core::keys::{PublicKey, Purpose};
use comvoip_proto::Message;
use comvoip_proto::v1::{self as pb, ErrorCode, Signed, community_entry::Change};
use futures_util::TryStreamExt;
use sqlx::PgPool;

use crate::bus::Events;
use crate::error::{ApiError, ServerError};

/// A device that proved it holds a key certified by an identity.
#[derive(Clone, Debug)]
pub struct Session {
    pub identity: PublicKey,
    pub device: PublicKey,
}

fn bad_signature() -> ApiError {
    ApiError::new(
        ErrorCode::BadSignature,
        "This device's sign-in could not be verified. Sign in again on this device.",
    )
}

/// Checks a login: the document verifies, the device signed this server's
/// challenge, and the newest document this server knows still lists the
/// device. `known` is what the community log knows of the identity, if it
/// is a member, since its log can carry newer recovery changes.
pub async fn login(
    pool: &PgPool,
    events: &Events,
    server_name: &str,
    nonce: &[u8],
    auth: &pb::Auth,
    known: Option<KnownIdentity>,
) -> Result<Session, LoginError> {
    let presented = auth
        .identity_document
        .as_ref()
        .ok_or(LoginError::Api(ApiError::malformed()))?;
    let device = PublicKey::from_bytes(&auth.device_key)
        .map_err(|_| LoginError::Api(ApiError::malformed()))?;
    let signed = auth
        .challenge_signature
        .as_ref()
        .ok_or(LoginError::Api(ApiError::malformed()))?;
    let body = device
        .verify(Purpose::LoginChallenge, signed)
        .map_err(|_| LoginError::Api(bad_signature()))?;
    let challenge =
        pb::LoginChallenge::decode(body).map_err(|_| LoginError::Api(ApiError::malformed()))?;
    if challenge.nonce != nonce || challenge.server_name != server_name {
        return Err(LoginError::Api(bad_signature()));
    }
    let (document, _) = accept_document(pool, events, presented, known, Some(&device)).await?;
    match document.device(&device) {
        Ok(_) => Ok(Session {
            identity: document.identity_key,
            device,
        }),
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
            .and_then(|s| pb::CommunityEntry::decode(s.body.as_slice()).ok())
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
/// told; an unchanged or older one returns `None`.
pub async fn publish(
    pool: &PgPool,
    events: &Events,
    publisher: &Session,
    presented: &Signed,
    known: KnownIdentity,
) -> Result<Option<Signed>, LoginError> {
    let document =
        identity::verify_document(presented).map_err(|_| LoginError::Api(bad_signature()))?;
    if document.identity_key != publisher.identity {
        return Err(LoginError::Api(ApiError::new(
            ErrorCode::NotPermitted,
            "You can only publish your own identity.",
        )));
    }
    let (_, changed) = accept_document(
        pool,
        events,
        presented,
        Some(known),
        Some(&publisher.device),
    )
    .await?;
    Ok(changed)
}

/// Verifies a presented document against what is known of its identity and
/// stores it if it is newer. Returns the newest document known, which may
/// be the stored one when the presented one is older, and the signed
/// document if storing it changed the stored row. A stored change closes
/// the open connections of the devices it newly revokes, wherever they
/// are.
///
/// `device` is the device that signed for the request, if one did. An
/// account here takes a new address only from a device signed in to it
/// (`may_readdress`); from anyone else the document is answered for, and
/// not stored.
pub async fn accept_document(
    pool: &PgPool,
    events: &Events,
    presented: &Signed,
    known: Option<KnownIdentity>,
    device: Option<&PublicKey>,
) -> Result<(Document, Option<Signed>), LoginError> {
    loop {
        // Decided again on the document stored meanwhile, if any was.
        if let Some(accepted) =
            accept_over_stored(pool, events, presented, known.clone(), device).await?
        {
            return Ok(accepted);
        }
    }
}

/// `accept_document`, once: `None` if another document was stored between
/// reading the stored one and writing over it.
async fn accept_over_stored(
    pool: &PgPool,
    events: &Events,
    presented: &Signed,
    known: Option<KnownIdentity>,
    device: Option<&PublicKey>,
) -> Result<Option<(Document, Option<Signed>)>, LoginError> {
    let document =
        identity::verify_document(presented).map_err(|_| LoginError::Api(bad_signature()))?;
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
        (None, None) => {
            KnownIdentity::first_seen(presented).map_err(|_| LoginError::Api(bad_signature()))?
        }
    };
    match known.offer_document(presented) {
        Ok(_) | Err(IdentityError::StaleVersion) | Err(IdentityError::VersionConflict) => {}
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
    if !store(pool, &newest, presented, Some(&over.unwrap_or_default())).await? {
        let now = stored_document(pool, &document.identity_key).await?;
        return Ok((now == stored).then_some((newest, None)));
    }
    forget_other_move(pool, &newest).await?;
    // Removals new against the stored document; the rest were closed
    // when their removal was stored. With none stored, every removal:
    // a device may have signed in on the community's copy, which is
    // not stored, or alongside another first sign-in.
    let newly_revoked = match &was_revoked {
        Some(was) => newest.revoked.difference(was).copied().collect(),
        None => newest.revoked.iter().copied().collect(),
    };
    events.devices_revoked(newest.identity_key, newly_revoked);
    Ok(Some((newest, Some(presented.clone()))))
}

/// Drops what was said of a move elsewhere than `document`'s address: the
/// account went on from there, or came back.
pub(crate) async fn forget_other_move(
    db: impl sqlx::PgExecutor<'_>,
    document: &Document,
) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM announced_moves WHERE identity_key = $1 AND address <> $2")
        .bind(document.identity_key.as_bytes().as_slice())
        .bind(document.address.to_string())
        .execute(db)
        .await?;
    Ok(())
}

/// Whether an account here has this identity key.
async fn holds_account(pool: &PgPool, identity_key: &PublicKey) -> Result<bool, ServerError> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $1)")
            .bind(identity_key.as_bytes().as_slice())
            .fetch_one(pool)
            .await?,
    )
}

/// Whether `device` may give the account whose document is `held` the
/// address in `new`: only one signed in to the account, which the identity
/// key alone can't make, and only for another server or a move back, not
/// for another name here. The address is where people are sent who look the
/// account up, and where its own devices go.
async fn may_readdress(
    pool: &PgPool,
    held: &Document,
    new: &Document,
    device: Option<&PublicKey>,
) -> Result<bool, ServerError> {
    let Some(device) = device else {
        return Ok(false);
    };
    if held.address.host() == new.address.host() || held.revoked.contains(device) {
        return Ok(false);
    }
    crate::account::device_signed_in(pool, &held.identity_key, device).await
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
