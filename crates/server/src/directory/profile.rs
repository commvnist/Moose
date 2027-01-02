//! Profiles: each home account's picture, status line and description,
//! sealed on its devices under a profile key this server never sees. The
//! key travels inside the account's encrypted messages, so only those who
//! read them can open the profile; the server stores and serves bytes.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::App;
use crate::account::{Failure, key, lock_account, signed_in};

/// The largest sealed profile: the app pads every profile to one size
/// below this (a 48 KiB plaintext plus sealing).
pub const MAX_PROFILE_BYTES: usize = 64 * 1024;

/// `PUT /v1/account/profile` (session required): replaces the account's
/// sealed profile with the request's body.
pub async fn put(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    if body.is_empty() || body.len() > MAX_PROFILE_BYTES {
        return Err(Failure::bad_request(
            "A sealed profile has 1 byte to 64 KiB.",
        ));
    }
    let mut tx = app.pool.begin().await?;
    // A session that ended meanwhile writes nothing.
    lock_account(&mut tx, &name, &headers).await?;
    sqlx::query(
        "INSERT INTO profiles (name, sealed) VALUES ($1, $2)
         ON CONFLICT (name) DO UPDATE SET sealed = EXCLUDED.sealed, updated_at = now()",
    )
    .bind(&name)
    .bind(body.as_ref())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /.well-known/moose/profile/{id}`: the sealed profile of the account
/// with this id (unpadded base64url), for any site's app to open with the key
/// its messages carry.
pub async fn get(State(app): State<Arc<App>>, Path(id): Path<String>) -> Response {
    let Ok(id) = key(&id) else {
        return crate::account::no_such_thing();
    };
    let sealed: Result<Option<Vec<u8>>, sqlx::Error> = sqlx::query_scalar(
        "SELECT p.sealed FROM profiles p JOIN home_accounts a ON a.name = p.name
         WHERE a.identity_key = $1",
    )
    .bind(id.as_bytes().as_slice())
    .fetch_optional(&app.pool)
    .await;
    match sealed {
        Ok(Some(bytes)) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            bytes,
        )
            .into_response(),
        Ok(None) => crate::account::no_such_thing(),
        Err(e) => Failure::from(e).into_response(),
    }
}
