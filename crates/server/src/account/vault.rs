//! The encrypted vault: what an account's devices keep here for each other.
//! It lies here as sealed pieces of one size under random names
//! ([`moose_identity::pieces`]), so the server sees how many there are and
//! when they change, and nothing of what they hold. Beside them is the vault
//! key, sealed for each way into the account and for each device.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_crypto::keys::PublicKey;
use moose_identity::chain::{AccountState, WayKind};
use moose_identity::pieces::{self, Name};
use moose_proto::v1::ErrorCode;
use serde::{Deserialize, Serialize};

use crate::App;
use crate::account::{
    Failure, code_name, commit_changed, decode_b64, lock_account, renew, sessions, signed_in, steps,
};
use crate::error::ServerError;
use crate::json::Json;

/// A vault key wrapped under a password is 72 bytes, and its account code
/// beside it 50.
const MAX_WRAPPED_KEY_BYTES: usize = 256;
/// The largest request that carries a vault whole: 256 pieces take up
/// 5.7 MB as text.
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;

/// A sealed piece under its random name.
#[derive(Deserialize, Serialize, Debug)]
pub struct VaultPiece {
    pub name: String,
    pub sealed: String,
}

/// The vault key sealed for each way into the account.
#[derive(Deserialize, Serialize, Debug, Default)]
pub struct Wraps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// For a recovery key that waits for its day. Given out only from that
    /// day on, as `recovery`.
    pub waiting: Option<String>,
    /// For the asking device, by its key: read only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Vault {
    pub version: i64,
    pub pieces: Vec<HeldPiece>,
    pub wraps: Wraps,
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

/// The vault key wrapped for the account's ways, as stored.
#[derive(Default)]
pub(crate) struct Ways {
    pub(crate) password: Option<Vec<u8>>,
    pub(crate) recovery: Option<Vec<u8>>,
    pub(crate) waiting: Option<Vec<u8>>,
}

impl Ways {
    /// What is given out at `now`: for the recovery key that counts then, and
    /// nothing for one that waits.
    fn given_out(self, chain: &AccountState, now: u64) -> Self {
        let counts = chain.way(WayKind::Recovery, now);
        let recovery = match chain.sealed_for() {
            Some(of) if counts == Some(of.counts) => self.recovery,
            Some(of) if counts == of.waits => self.waiting,
            _ => None,
        };
        Self {
            password: self.password,
            recovery,
            waiting: None,
        }
    }
}

pub(crate) fn parse_wraps(wraps: &Wraps) -> Result<Ways, Failure> {
    let read = |way: &Option<String>| way.as_deref().map(parse_wrap).transpose();
    Ok(Ways {
        password: read(&wraps.password)?,
        recovery: read(&wraps.recovery)?,
        waiting: read(&wraps.waiting)?,
    })
}

/// The vault key sealed to devices, by their keys.
pub(crate) fn parse_devices(
    devices: &BTreeMap<String, String>,
) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, Failure> {
    let read =
        |(device, sealed): (&String, &String)| Ok((decode_b64(device)?, parse_wrap(sealed)?));
    devices.iter().map(read).collect()
}

/// Checks that the vault key is `sealed` to each device that `chain` lists.
pub(super) fn check_sealed(
    chain: &AccountState,
    sealed: &BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<(), Failure> {
    let listed = chain.devices().keys().map(|d| d.as_bytes().as_slice());
    match listed.eq(sealed.keys().map(Vec::as_slice)) {
        true => Ok(()),
        false => Err(Failure::bad_request(
            "The vault key is sealed to each of the account's devices, and to no other.",
        )),
    }
}

/// A vault sent whole, with its wraps: a new account's, or a renewal's.
pub(crate) struct Whole {
    pieces: Pieces,
    wraps: Ways,
}

pub(crate) fn parse_whole(vault: &[VaultPiece], wraps: &Wraps) -> Result<Whole, Failure> {
    Ok(Whole {
        pieces: parse_pieces(vault)?,
        wraps: parse_wraps(wraps)?,
    })
}

impl Whole {
    /// Checks that it came with `record` and the newest renewal of `chain`:
    /// wrapped for each of the account's ways, and nothing put in its place.
    pub(super) fn fits(&self, chain: &AccountState, record: &[u8]) -> Result<(), Failure> {
        let wraps = &self.wraps;
        let waits = chain.sealed_for().is_some_and(|of| of.waits.is_some());
        if wraps.password.is_none() || wraps.recovery.is_none() || waits != wraps.waiting.is_some()
        {
            return Err(Failure::bad_request(
                "The vault key is wrapped for each way into the account.",
            ));
        }
        match renew::fits(chain, record, wraps) {
            true => Ok(()),
            false => Err(Failure::bad_request(
                "The password and the wrapped keys aren't those that the account's step names.",
            )),
        }
    }
}

const PASSWORD: &str = "password";
const RECOVERY: &str = "recovery";
const WAITING: &str = "waiting";

/// Puts `whole` in place of the vault of `name` and of its wraps, with the
/// vault key sealed to each of `devices`.
pub(super) async fn replace(
    conn: &mut sqlx::PgConnection,
    name: &str,
    whole: Whole,
    devices: &BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<(), sqlx::Error> {
    let version = next_version(conn, name).await?;
    for delete in [
        "DELETE FROM vault_pieces WHERE name = $1",
        "DELETE FROM device_wraps WHERE name = $1",
    ] {
        sqlx::query(delete).bind(name).execute(&mut *conn).await?;
    }
    seal_to(conn, name, devices).await?;
    insert(conn, name, version, &whole.pieces).await?;
    put_wraps(conn, name, &whole.wraps).await
}

/// Stores the vault key sealed to `devices`.
pub(super) async fn seal_to(
    conn: &mut sqlx::PgConnection,
    name: &str,
    devices: &BTreeMap<Vec<u8>, Vec<u8>>,
) -> Result<(), sqlx::Error> {
    let (keys, sealed): (Vec<&[u8]>, Vec<&[u8]>) = devices
        .iter()
        .map(|(key, sealed)| (key.as_slice(), sealed.as_slice()))
        .unzip();
    sqlx::query(
        "INSERT INTO device_wraps (name, device_key, sealed)
         SELECT $1, device, sealed FROM unnest($2::bytea[], $3::bytea[]) AS d (device, sealed)
         ON CONFLICT (name, device_key) DO UPDATE SET sealed = excluded.sealed",
    )
    .bind(name)
    .bind(keys)
    .bind(sealed)
    .execute(conn)
    .await?;
    Ok(())
}

/// Puts `wraps` in place of those of `name`.
pub(super) async fn put_wraps(
    conn: &mut sqlx::PgConnection,
    name: &str,
    wraps: &Ways,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM account_wraps WHERE name = $1")
        .bind(name)
        .execute(&mut *conn)
        .await?;
    for (way, sealed) in [
        (PASSWORD, &wraps.password),
        (RECOVERY, &wraps.recovery),
        (WAITING, &wraps.waiting),
    ] {
        let Some(sealed) = sealed else { continue };
        sqlx::query("INSERT INTO account_wraps (name, way, sealed) VALUES ($1, $2, $3)")
            .bind(name)
            .bind(way)
            .bind(sealed)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

async fn ways_of(conn: &mut sqlx::PgConnection, name: &str) -> Result<Ways, sqlx::Error> {
    let held: Vec<(String, Vec<u8>)> =
        sqlx::query_as("SELECT way, sealed FROM account_wraps WHERE name = $1")
            .bind(name)
            .fetch_all(conn)
            .await?;
    let of = |way: &str| {
        let held = held.iter().find(|(of, _)| of == way);
        held.map(|(_, sealed)| sealed.clone())
    };
    Ok(Ways {
        password: of(PASSWORD),
        recovery: of(RECOVERY),
        waiting: of(WAITING),
    })
}

/// Whether this server holds the password's record and the wraps that the
/// newest renewal of `chain` names.
pub(super) async fn keeps(
    conn: &mut sqlx::PgConnection,
    name: &str,
    chain: &AccountState,
) -> Result<bool, sqlx::Error> {
    let record: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT opaque_record FROM home_accounts WHERE name = $1")
            .bind(name)
            .fetch_one(&mut *conn)
            .await?;
    let wraps = ways_of(conn, name).await?;
    Ok(record.is_some_and(|record| renew::fits(chain, &record, &wraps)))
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

/// `GET /v1/account/vault?after=<version>` (a session or a ticket): the names of all pieces, and the
/// pieces that came after that version.
pub async fn vault_list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(asked): Query<VaultAfter>,
) -> Result<Json<Vault>, Failure> {
    let (name, asking) = sessions::asking(&app.pool, &headers).await?;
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
    let ways = ways_of(&mut tx, &name).await?;
    let chain = steps::named(&mut tx, &name).await?;
    let device: Option<Vec<u8>> = match asking {
        sessions::Asking::Ticket => None,
        sessions::Asking::Device(device) => {
            sqlx::query_scalar(
                "SELECT sealed FROM device_wraps WHERE name = $1 AND device_key = $2",
            )
            .bind(&name)
            .bind(device.to_vec())
            .fetch_optional(&mut *tx)
            .await?
        }
    };
    tx.commit().await?;
    let pieces = held.into_iter().map(|(name, sealed)| HeldPiece {
        name: B64.encode(name),
        sealed: sealed.map(|sealed| B64.encode(sealed)),
    });
    let ways = ways.given_out(&chain, crate::gateway::now_seconds());
    let shown = |sealed: Option<Vec<u8>>| sealed.map(|sealed| B64.encode(sealed));
    Ok(Json(Vault {
        version,
        pieces: pieces.collect(),
        wraps: Wraps {
            password: shown(ways.password),
            recovery: shown(ways.recovery),
            waiting: None,
            device: shown(device),
        },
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

#[cfg(test)]
mod tests {
    use moose_crypto::keys::SigningKey;
    use moose_identity::chain::{Secrets, StepDraft, WAIT, consent};
    use moose_proto::v1::DeviceKind;

    use super::*;

    const T0: u64 = 1_800_000_000;

    fn key(n: u8) -> SigningKey {
        SigningKey::from_seed(&[n; 32])
    }

    /// New secrets by the number `n`, and the password's key that goes with it.
    fn renewed(draft: StepDraft, n: u8) -> StepDraft {
        draft.password(&key(100 + n)).secrets(&Secrets {
            seal_key: [n; 32],
            vault_id: [n; 16],
            kept: [n; 32],
        })
    }

    /// Lets in the device `n`.
    fn with(draft: StepDraft, n: u8) -> StepDraft {
        let agrees = consent(draft.account(), &key(n));
        draft.add(&key(n).public(), agrees, vec![n; 73], DeviceKind::App)
    }

    /// The recovery key 60 counts, and 61 waits: it came by the password at T0.
    fn waits() -> AccountState {
        let first = StepDraft::begin(T0, |d| renewed(with(d, 1), 3).recovery(&key(60)));
        let first = AccountState::begin(&first).unwrap();
        let asks = renewed(StepDraft::after(&first, T0), 1).recovery(&key(61));
        first.apply(&asks.sign_with(&key(1), &key(103))).unwrap()
    }

    fn given(chain: &AccountState, now: u64) -> Option<Vec<u8>> {
        let ways = Ways {
            password: Some(b"password".to_vec()),
            recovery: Some(b"old".to_vec()),
            waiting: Some(b"new".to_vec()),
        };
        let given = ways.given_out(chain, now);
        assert!(given.password.is_some() && given.waiting.is_none());
        given.recovery
    }

    #[test]
    fn recovery_waiting_wrap_is_held_back() {
        let (old, new) = (Some(b"old".to_vec()), Some(b"new".to_vec()));
        let (chain, due) = (waits(), T0 + WAIT);
        assert_eq!(given(&chain, due - 1), old);
        assert_eq!(given(&chain, due), new);
        // A step after that day seals nothing anew.
        let later = with(StepDraft::after(&chain, due + 1), 2).sign(&key(1));
        let later = chain.apply(&later).unwrap();
        assert_eq!(given(&later, due + 1), new);
        // The device that brought it left: the old one counts for good.
        let left = StepDraft::after(&chain, T0 + 1).remove(&key(1).public());
        let left = chain.apply(&left.sign(&key(1))).unwrap();
        assert_eq!(given(&left, due + 1), old);
    }

    /// What is given back after a restore is what the renewal sealed, whether
    /// the key it was sealed for still waits or not.
    #[test]
    fn recovery_waiting_wrap_comes_with_its_renewal_at_any_time() {
        let whole = |waiting: bool| Whole {
            pieces: Pieces::new(),
            wraps: Ways {
                password: Some(vec![1]),
                recovery: Some(vec![2]),
                waiting: waiting.then(|| vec![3]),
            },
        };
        let chain = waits();
        let later = with(StepDraft::after(&chain, T0 + WAIT + 1), 2).sign(&key(1));
        for chain in [&chain, &chain.apply(&later).unwrap()] {
            // Another's hash, so neither fits; what is missing is said first.
            let says = |waiting| match whole(waiting).fits(chain, b"record") {
                Ok(()) => String::new(),
                Err(failure) => format!("{failure:?}"),
            };
            assert!(says(false).contains("for each way"), "{}", says(false));
            assert!(says(true).contains("step names"), "{}", says(true));
        }
    }
}
