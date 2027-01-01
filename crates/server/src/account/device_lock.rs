//! Remote wipe for locked devices (docs/design/0003-device-lock.md): the
//! home keeps a share each locked device needs to open what it stores,
//! and gives it only for one of the device's unlock proofs, for at most
//! ten wrong proofs since the share was stored, and until a device that may
//! erase this one removes it (`crate::account::remove_device`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_proto::v1::ErrorCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::App;
use crate::account::{Failure, bearer_hash, decode_b64, lock_account, signed_in};
use crate::gateway::client_ip;
use crate::json::Json;

/// Wrong proofs a share takes before it is deleted.
pub const MAX_FAILURES: i32 = 10;
const ID_BYTES: usize = 16;
const SECRET_BYTES: usize = 32;

/// `PUT /v1/account/device-lock`.
#[derive(Deserialize, Serialize, Debug)]
pub struct LockPut {
    pub id: String,
    pub share: String,
    /// One per way the device unlocks (a passkey, a PIN, a finger or face,
    /// or the account): 32 bytes each.
    pub auths: Vec<String>,
    /// The device's current share's id, kept while a change is under way.
    #[serde(default)]
    pub keep: Option<String>,
}

/// `POST /v1/device-lock/open`.
#[derive(Deserialize, Serialize, Debug)]
pub struct LockOpen {
    pub id: String,
    pub auth: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct LockOpened {
    pub share: String,
    /// Wrong proofs tried since the share was stored.
    pub failures: i32,
}

/// A wrong proof's answer, with 403.
#[derive(Deserialize, Serialize, Debug)]
pub struct LockWrong {
    pub code: String,
    pub message: String,
    pub tries_left: i32,
}

fn bytes<const N: usize>(text: &str) -> Result<Vec<u8>, Failure> {
    let bytes = decode_b64(text)?;
    if bytes.len() != N {
        return Err(Failure::bad_request("A field has the wrong length."));
    }
    Ok(bytes)
}

fn gone() -> Failure {
    Failure::new(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "This device's data can't be opened. It was removed from your account, or too many wrong PINs were tried.",
    )
}

/// Stores the asking device's share `id` (the same id again is the same
/// row, its failure count back at 0), deleting every other share of the
/// device except `keep`: only for a session that showed it holds the
/// device's key, as the device can't open what it keeps without its share.
pub async fn put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<LockPut>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let id = bytes::<ID_BYTES>(&body.id)?;
    let share = bytes::<SECRET_BYTES>(&body.share)?;
    if body.auths.is_empty() || body.auths.len() > 3 {
        return Err(Failure::bad_request("Give one to three proofs."));
    }
    let hashes = body
        .auths
        .iter()
        .map(|a| bytes::<SECRET_BYTES>(a).map(|b| Sha256::digest(&b).to_vec()))
        .collect::<Result<Vec<_>, _>>()?;
    let keep = body.keep.as_deref().map(bytes::<ID_BYTES>).transpose()?;
    let mut tx = app.pool.begin().await?;
    // The account's lock serialises every change of its devices' shares.
    lock_account(&mut tx, &name, &headers).await?;
    let (device, proved): (Option<Vec<u8>>, bool) = sqlx::query_as(
        "SELECT device_key, coalesce(proved_device = device_key, false)
         FROM account_sessions WHERE token_hash = $1",
    )
    .bind(bearer_hash(&headers)?)
    .fetch_one(&mut *tx)
    .await?;
    let Some(device) = device else {
        // Its own code, since the device's answer (sign in again) differs
        // from a malformed request's.
        return Err(Failure::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::NotPermitted,
            "Sign in again on this device to use remote wipe.",
        ));
    };
    let others = sqlx::query(
        "DELETE FROM device_locks
         WHERE name = $1 AND device_key = $2 AND id <> $3 AND id IS DISTINCT FROM $4",
    )
    .bind(&name)
    .bind(&device)
    .bind(&id)
    .bind(&keep)
    .execute(&mut *tx)
    .await?;
    if others.rows_affected() > 0 && !proved {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "This device has another lock on your server. Update the app and open it again, or sign in again on this device.",
        ));
    }
    let stored = sqlx::query(
        "INSERT INTO device_locks (id, name, device_key, share, auth_hashes)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (id) DO UPDATE SET share = $4, auth_hashes = $5, failures = 0
         WHERE device_locks.name = $2 AND device_locks.device_key = $3",
    )
    .bind(&id)
    .bind(&name)
    .bind(&device)
    .bind(&share)
    .bind(&hashes)
    .execute(&mut *tx)
    .await?;
    if stored.rows_affected() == 0 {
        return Err(Failure::bad_request("Make a new share and try again."));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes the account's share `id`; a repeat, or an id it doesn't hold,
/// changes nothing.
pub async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let id = bytes::<ID_BYTES>(&id)?;
    sqlx::query("DELETE FROM device_locks WHERE id = $1 AND name = $2")
        .bind(&id)
        .bind(&name)
        .execute(&app.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Gives share `id` for one of its proofs. A wrong proof is counted; the
/// tenth deletes the share. A right one changes nothing, so the count
/// holds every wrong proof since the share was stored. No session: a
/// locked device has none it can read.
pub async fn open(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<LockOpen>,
) -> Result<Response, Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    app.accounts
        .device_lock_limits
        .take(ip, Instant::now())
        .map_err(Failure::limited)?;
    let id = bytes::<ID_BYTES>(&body.id)?;
    let hash = Sha256::digest(bytes::<SECRET_BYTES>(&body.auth)?).to_vec();
    let mut tx = app.pool.begin().await?;
    let row: Option<(Vec<u8>, Vec<Vec<u8>>, i32)> = sqlx::query_as(
        "SELECT share, auth_hashes, failures FROM device_locks WHERE id = $1 FOR UPDATE",
    )
    .bind(&id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((share, hashes, failures)) = row else {
        return Err(gone());
    };
    if hashes.iter().any(|h| same(h, &hash)) {
        return Ok(Json(LockOpened {
            share: B64.encode(share),
            failures,
        })
        .into_response());
    }
    let failures = failures + 1;
    if failures >= MAX_FAILURES {
        sqlx::query("DELETE FROM device_locks WHERE id = $1")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("UPDATE device_locks SET failures = $2 WHERE id = $1")
            .bind(&id)
            .bind(failures)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let tries_left = MAX_FAILURES - failures;
    Ok((
        StatusCode::FORBIDDEN,
        Json(LockWrong {
            code: "WRONG".into(),
            message: if tries_left == 0 {
                "That PIN isn't right, and this device's data can't be opened any more.".into()
            } else {
                let tries = if tries_left == 1 { "try" } else { "tries" };
                format!("That PIN isn't right. {tries_left} {tries} left.")
            },
            tries_left,
        }),
    )
        .into_response())
}

/// Compares two hashes without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}
