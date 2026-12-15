//! Profiles: each home account's picture, status line and description,
//! sealed on its devices under a profile key this server never sees. The
//! key travels inside the account's encrypted messages, so only those who
//! read them can open the profile; the server stores and serves bytes.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use comvoip_core::address;

use crate::App;
use crate::account::{Failure, lock_account, signed_in};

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
    // A session a key change or removal ended meanwhile writes nothing.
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

/// `GET /.well-known/comvoip/profile/{name}`: the account's sealed
/// profile, for any site's app to open with the key its messages carry.
pub async fn get(State(app): State<Arc<App>>, Path(name): Path<String>) -> Response {
    // Names are stored lowercase; one that cannot exist is simply not found.
    let name = address::parse_name(&name).unwrap_or_default();
    let sealed: Result<Option<Vec<u8>>, sqlx::Error> =
        sqlx::query_scalar("SELECT sealed FROM profiles WHERE name = $1")
            .bind(&name)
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
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}
