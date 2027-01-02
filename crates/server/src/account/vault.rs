//! The encrypted vault: what an account's devices keep here for each other.
//! It lies here as sealed pieces of one size under random names
//! ([`moose_identity::pieces`]), so the server sees how many there are and
//! when they change, and nothing of what they hold. Beside them are the vault
//! key, sealed for each way into the account, and the recovery key's word on
//! whose it is.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_crypto::keys::PublicKey;
use moose_identity::account::RecoveryOrder;
use moose_identity::pieces::{self, Name};
use moose_proto::v1::ErrorCode;
use serde::{Deserialize, Serialize};

use crate::App;
use crate::account::{
    Failure, account_document, bearer_hash, check_order, code_name, commit_changed, decode_b64,
    lock_account, signed_in,
};
use crate::error::ServerError;
use crate::json::Json;

/// A vault key wrapped under a password is 72 bytes, and its account code
/// beside it 50.
const MAX_WRAPPED_KEY_BYTES: usize = 256;
/// The recovery key's word names a server and an account.
const MAX_SAID_BYTES: usize = 1024;
/// The largest request that carries a vault whole: 256 pieces take up
/// 5.7 MB as text.
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;

/// A sealed piece under its random name.
#[derive(Deserialize, Serialize, Debug)]
pub struct VaultPiece {
    pub name: String,
    pub sealed: String,
}

/// The vault key sealed for each way into the account, and the recovery
/// key's word on whose it is (`said`).
#[derive(Deserialize, Serialize, Debug, Default)]
pub struct Wraps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// For the asking device, by its key: read only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Vault {
    pub version: i64,
    pub pieces: Vec<HeldPiece>,
    pub wraps: Wraps,
    /// The recovery key that the account had as `wraps.recovery` was stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_key: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct HeldPiece {
    pub name: String,
    /// Left out where the piece came by the version the request names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultAfter {
    /// A version whose pieces the device still has.
    #[serde(default)]
    pub after: i64,
}

/// A change of the vault, taken whole or not at all: of however many items,
/// their new pieces and the old ones they take the place of. `base` is the
/// version it was made from.
#[derive(Deserialize, Serialize, Debug)]
pub struct VaultChange {
    pub base: i64,
    #[serde(default)]
    pub put: Vec<VaultPiece>,
    #[serde(default)]
    pub drop: Vec<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct VaultChanged {
    pub version: i64,
}

/// The answer to a change made from another version than the newest. The
/// device reads the vault again and puts its change on top.
#[derive(Deserialize, Serialize, Debug)]
pub struct VaultConflict {
    pub code: String,
    pub message: String,
    pub version: i64,
}

/// What a wrap is replaced by, with the recovery key's order for it
/// (`RecoveryOrder::Wrap` or `RecoveryOrder::Account`).
#[derive(Deserialize, Serialize, Debug)]
pub struct WrapPut {
    pub sealed: String,
    #[serde(default)]
    pub recovery: String,
}

pub(crate) type Pieces = BTreeMap<Name, Vec<u8>>;

/// A change of the vault, checked.
pub(crate) struct Change {
    put: Pieces,
    drop: BTreeSet<Name>,
}

impl Change {
    /// How many pieces it puts there, and how many it drops.
    #[cfg(feature = "fuzzing")]
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.put.len(), self.drop.len())
    }
}

/// Checks pieces as they were sent: each of the one size, under a name of
/// its own, and no more than a vault holds.
pub(crate) fn parse_pieces(sent: &[VaultPiece]) -> Result<Pieces, Failure> {
    if sent.len() > pieces::MOST {
        return Err(full());
    }
    let mut read = Pieces::new();
    for piece in sent {
        let sealed = decode_b64(&piece.sealed)?;
        if sealed.len() != pieces::SEALED {
            return Err(Failure::bad_request(
                "A piece of the vault has another size.",
            ));
        }
        if read.insert(parse_name(&piece.name)?, sealed).is_some() {
            return Err(named_twice());
        }
    }
    Ok(read)
}

fn parse_name(name: &str) -> Result<Name, Failure> {
    decode_b64(name)?
        .try_into()
        .map_err(|_| Failure::malformed())
}

pub(crate) fn parse_change(sent: &VaultChange) -> Result<Change, Failure> {
    let put = parse_pieces(&sent.put)?;
    if sent.drop.len() > pieces::MOST {
        return Err(Failure::malformed());
    }
    let mut drop = BTreeSet::new();
    for name in &sent.drop {
        let name = parse_name(name)?;
        if put.contains_key(&name) || !drop.insert(name) {
            return Err(named_twice());
        }
    }
    if put.is_empty() && drop.is_empty() {
        return Err(Failure::malformed());
    }
    Ok(Change { put, drop })
}

fn full() -> Failure {
    Failure::bad_request("The vault is full.")
}

fn named_twice() -> Failure {
    Failure::bad_request("Each piece of the vault is named once.")
}

/// A vault key wrapped for a way in, as sent.
pub(crate) fn parse_wrap(sealed: &str) -> Result<Vec<u8>, Failure> {
    parse_within(sealed, MAX_WRAPPED_KEY_BYTES)
}

fn parse_within(sealed: &str, most: usize) -> Result<Vec<u8>, Failure> {
    let sealed = decode_b64(sealed)?;
    if sealed.is_empty() || sealed.len() > most {
        return Err(Failure::malformed());
    }
    Ok(sealed)
}

/// A vault sent whole, with its wraps: a new account's, or a renewal's.
pub(crate) struct Whole {
    pieces: Pieces,
    wraps: Vec<(&'static str, Vec<u8>)>,
}

pub(crate) fn parse_whole(vault: &[VaultPiece], wraps: &Wraps) -> Result<Whole, Failure> {
    let ways = [
        (PASSWORD, &wraps.password, MAX_WRAPPED_KEY_BYTES),
        (RECOVERY, &wraps.recovery, MAX_WRAPPED_KEY_BYTES),
        (SAID, &wraps.said, MAX_SAID_BYTES),
    ];
    let wraps = ways
        .into_iter()
        .filter_map(|(way, sealed, most)| Some((way, parse_within(sealed.as_deref()?, most))))
        .map(|(way, sealed)| Ok((way, sealed?)))
        .collect::<Result<_, Failure>>()?;
    Ok(Whole {
        pieces: parse_pieces(vault)?,
        wraps,
    })
}

const PASSWORD: &str = "password";
const RECOVERY: &str = "recovery";
const SAID: &str = "said";

/// Puts `whole` in place of the vault of `name` and of its wraps, with the
/// vault key sealed to each of `devices`. The account's recovery key is
/// `recovery`. That key's word on whose it is stays where `whole` has none.
pub(super) async fn replace(
    conn: &mut sqlx::PgConnection,
    name: &str,
    whole: Whole,
    recovery: &PublicKey,
    devices: &BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<(), sqlx::Error> {
    let version = next_version(conn, name).await?;
    for delete in [
        "DELETE FROM vault_pieces WHERE name = $1",
        "DELETE FROM device_wraps WHERE name = $1",
    ] {
        sqlx::query(delete).bind(name).execute(&mut *conn).await?;
    }
    sqlx::query(
        "DELETE FROM account_wraps
         WHERE name = $1 AND (way <> 'said' OR recovery_key IS DISTINCT FROM $2)",
    )
    .bind(name)
    .bind(recovery.as_bytes().as_slice())
    .execute(&mut *conn)
    .await?;
    let (keys, sealed): (Vec<&[u8]>, Vec<&[u8]>) = devices
        .iter()
        .map(|(key, sealed)| (key.as_slice(), sealed.as_slice()))
        .unzip();
    sqlx::query(
        "INSERT INTO device_wraps (name, device_key, sealed)
         SELECT $1, device, sealed FROM unnest($2::bytea[], $3::bytea[]) AS d (device, sealed)",
    )
    .bind(name)
    .bind(keys)
    .bind(sealed)
    .execute(&mut *conn)
    .await?;
    insert(conn, name, version, &whole.pieces).await?;
    for (way, sealed) in whole.wraps {
        let of = (way != PASSWORD).then_some(recovery);
        put_wrap(conn, name, way, &sealed, of).await?;
    }
    Ok(())
}

/// The version that a change under way gives the vault of `name`.
async fn next_version(conn: &mut sqlx::PgConnection, name: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO vault_versions (name, version) VALUES ($1, 1)
         ON CONFLICT (name) DO UPDATE SET version = vault_versions.version + 1
         RETURNING version",
    )
    .bind(name)
    .fetch_one(conn)
    .await
}

/// Stores `put`, and answers how many of them were new.
async fn insert(
    conn: &mut sqlx::PgConnection,
    name: &str,
    version: i64,
    put: &Pieces,
) -> Result<u64, sqlx::Error> {
    let names: Vec<&[u8]> = put.keys().map(Name::as_slice).collect();
    let sealed: Vec<&[u8]> = put.values().map(Vec::as_slice).collect();
    let stored = sqlx::query(
        "INSERT INTO vault_pieces (name, piece, sealed, version)
         SELECT $1, piece, sealed, $4 FROM unnest($2::bytea[], $3::bytea[]) AS p (piece, sealed)
         ON CONFLICT DO NOTHING",
    )
    .bind(name)
    .bind(names)
    .bind(sealed)
    .bind(version)
    .execute(conn)
    .await?;
    Ok(stored.rows_affected())
}

async fn put_wrap(
    conn: &mut sqlx::PgConnection,
    name: &str,
    way: &str,
    sealed: &[u8],
    recovery: Option<&PublicKey>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO account_wraps (name, way, sealed, recovery_key) VALUES ($1, $2, $3, $4)
         ON CONFLICT (name, way) DO UPDATE
             SET sealed = excluded.sealed, recovery_key = excluded.recovery_key",
    )
    .bind(name)
    .bind(way)
    .bind(sealed)
    .bind(recovery.map(|key| key.as_bytes().as_slice()))
    .execute(conn)
    .await?;
    Ok(())
}

/// `GET /v1/account/vault?after=<version>`: the names of all pieces, and the
/// pieces that came after that version.
pub async fn vault_list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(asked): Query<VaultAfter>,
) -> Result<Json<Vault>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    // All of it as it was at one moment.
    let mut tx = app.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let version = version_of(&mut tx, &name).await?;
    let held: Vec<(Vec<u8>, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT piece, CASE WHEN version > $2 THEN sealed END FROM vault_pieces
         WHERE name = $1 ORDER BY piece",
    )
    .bind(&name)
    .bind(asked.after)
    .fetch_all(&mut *tx)
    .await?;
    let ways: Vec<(String, Vec<u8>, Option<Vec<u8>>)> =
        sqlx::query_as("SELECT way, sealed, recovery_key FROM account_wraps WHERE name = $1")
            .bind(&name)
            .fetch_all(&mut *tx)
            .await?;
    let device: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT sealed FROM device_wraps JOIN account_sessions USING (name, device_key)
         WHERE name = $1 AND token_hash = $2",
    )
    .bind(&name)
    .bind(bearer_hash(&headers)?)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let pieces = held.into_iter().map(|(name, sealed)| HeldPiece {
        name: B64.encode(name),
        sealed: sealed.map(|sealed| B64.encode(sealed)),
    });
    let wrap = |of: &str| {
        let way = ways.iter().find(|(way, ..)| way == of);
        way.map(|(_, sealed, key)| (B64.encode(sealed), key.as_ref().map(|key| B64.encode(key))))
    };
    let (recovery, recovery_key) = wrap(RECOVERY).unzip();
    Ok(Json(Vault {
        version,
        pieces: pieces.collect(),
        wraps: Wraps {
            password: wrap(PASSWORD).map(|(sealed, _)| sealed),
            recovery,
            said: wrap(SAID).map(|(sealed, _)| sealed),
            device: device.map(|sealed| B64.encode(sealed)),
        },
        recovery_key: recovery_key.flatten(),
    }))
}

/// 0 where nothing was stored yet.
pub(super) async fn version_of(
    conn: &mut sqlx::PgConnection,
    name: &str,
) -> Result<i64, sqlx::Error> {
    let version: Option<i64> =
        sqlx::query_scalar("SELECT version FROM vault_versions WHERE name = $1")
            .bind(name)
            .fetch_optional(conn)
            .await?;
    Ok(version.unwrap_or(0))
}

/// `POST /v1/account/vault`: changes the vault. One sent again after its
/// answer was lost is answered as done.
pub async fn vault_change(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<VaultChange>,
) -> Result<Response, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let change = parse_change(&body)?;
    let mut tx = app.pool.begin().await?;
    // The account's row is locked, so changes come one after another.
    lock_account(&mut tx, &name, &headers).await?;
    let version = version_of(&mut tx, &name).await?;
    if body.base != version {
        if is_done(&mut tx, &name, &change).await? {
            return Ok(Json(VaultChanged { version }).into_response());
        }
        let conflict = VaultConflict {
            code: code_name(ErrorCode::StaleHead),
            message: "This changed on another device. The app will merge and save again.".into(),
            version,
        };
        return Ok((StatusCode::CONFLICT, Json(conflict)).into_response());
    }
    let gone = sqlx::query("DELETE FROM vault_pieces WHERE name = $1 AND piece = ANY($2)")
        .bind(&name)
        .bind(change.drop.iter().map(Name::as_slice).collect::<Vec<_>>())
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() != change.drop.len() as u64 {
        return Err(Failure::bad_request("The vault has no such piece."));
    }
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM vault_pieces WHERE name = $1")
        .bind(&name)
        .fetch_one(&mut *tx)
        .await?;
    if held as usize + change.put.len() > pieces::MOST {
        return Err(full());
    }
    let version = next_version(&mut tx, &name).await?;
    if insert(&mut tx, &name, version, &change.put).await? != change.put.len() as u64 {
        return Err(named_twice());
    }
    let identity = identity_of(&mut tx, &name).await?;
    commit_changed(&app, tx, identity).await?;
    Ok(Json(VaultChanged { version }).into_response())
}

/// Whether the vault of `name` has all that `change` puts there, and nothing
/// that it drops.
async fn is_done(
    conn: &mut sqlx::PgConnection,
    name: &str,
    change: &Change,
) -> Result<bool, sqlx::Error> {
    let named = change.put.keys().chain(&change.drop);
    let held: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT piece, sealed FROM vault_pieces WHERE name = $1 AND piece = ANY($2)",
    )
    .bind(name)
    .bind(named.map(Name::as_slice).collect::<Vec<_>>())
    .fetch_all(conn)
    .await?;
    let same = |(piece, sealed): &(Vec<u8>, Vec<u8>)| {
        let put = change.put.iter().find(|(name, _)| name[..] == piece[..]);
        put.is_some_and(|(_, put)| put == sealed)
    };
    Ok(held.len() == change.put.len() && held.iter().all(same))
}

async fn identity_of(conn: &mut sqlx::PgConnection, name: &str) -> Result<PublicKey, Failure> {
    let identity: Vec<u8> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
            .bind(name)
            .fetch_one(conn)
            .await?;
    PublicKey::from_bytes(&identity).map_err(|e| ServerError::Corrupt(e.to_string()).into())
}

/// `PUT /v1/account/vault/wraps/{way}`: stores the vault key sealed to the
/// recovery key (`recovery`), or that key's word on whose it is (`said`), by
/// its own order. A session alone changes neither. The password's wrap
/// changes only in a renewal.
pub async fn wrap_put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(way): Path<String>,
    Json(body): Json<WrapPut>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let (way, most) = match way.as_str() {
        RECOVERY => (RECOVERY, MAX_WRAPPED_KEY_BYTES),
        SAID => (SAID, MAX_SAID_BYTES),
        PASSWORD => {
            return Err(Failure::new(
                StatusCode::FORBIDDEN,
                ErrorCode::NotPermitted,
                "That changes only with the password it belongs to.",
            ));
        }
        _ => return Err(Failure::malformed()),
    };
    let sealed = parse_within(&body.sealed, most)?;
    let order = match way {
        RECOVERY => RecoveryOrder::Wrap(&sealed),
        _ => RecoveryOrder::Account(&sealed),
    };
    let mut tx = app.pool.begin().await?;
    lock_account(&mut tx, &name, &headers).await?;
    let session = bearer_hash(&headers)?;
    check_order(&app, &mut tx, &name, order, &body.recovery, &session).await?;
    let document = account_document(&mut tx, &name)
        .await?
        .ok_or_else(|| ServerError::Corrupt("an account without a document".into()))?;
    let recovery = &document.recovery.sign_key;
    put_wrap(&mut tx, &name, way, &sealed, Some(recovery)).await?;
    commit_changed(&app, tx, document.identity_key).await?;
    Ok(StatusCode::NO_CONTENT)
}
