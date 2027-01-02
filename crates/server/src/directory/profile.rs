//! Profiles: each home account's picture, status line and description,
//! sealed on its devices under a profile key this server never sees. The
//! key travels inside the account's encrypted messages, so only those who
//! read them can open the profile; the server stores and serves bytes. Somebody
//! else's is asked for with a pass that names nobody
//! ([`crate::sealed`]), so this server doesn't know who looks at whose.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use moose_crypto::keys::PublicKey;
use moose_proto::v1 as pb;
use sqlx::PgPool;

use crate::App;
use crate::account::{Failure, lock_account, signed_in};
use crate::community::CommunityService;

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

/// `GET /v1/account/profile` (session required): this account's own sealed
/// profile, for its devices.
pub async fn own(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let sealed: Option<Vec<u8>> = sqlx::query_scalar("SELECT sealed FROM profiles WHERE name = $1")
        .bind(&name)
        .fetch_optional(&app.pool)
        .await?;
    let Some(bytes) = sealed else {
        return Ok(crate::account::no_such_thing());
    };
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    Ok((StatusCode::OK, headers, bytes).into_response())
}

/// Accounts whose profiles one request asks for: with the largest of each, an
/// answer is a little over 3 MiB.
const MAX_ASKED: usize = 50;

/// The accounts a `GetProfiles` names, if they are 1 to [`MAX_ASKED`].
pub(crate) fn asked(accounts: &[Vec<u8>]) -> Option<BTreeSet<PublicKey>> {
    if accounts.is_empty() || accounts.len() > MAX_ASKED {
        return None;
    }
    let accounts = accounts.iter().map(|a| PublicKey::from_bytes(a).ok());
    accounts.collect()
}

/// The sealed profiles of those of `accounts` who are members of `community`
/// now. Nothing is said of the others: neither whether there is such an
/// account nor whether it has a profile.
pub(crate) async fn of_members(
    pool: &PgPool,
    community: &CommunityService,
    mut accounts: BTreeSet<PublicKey>,
) -> Result<pb::Profiles, sqlx::Error> {
    let members = community.inspect(|c| accounts.retain(|a| c.is_member(a)));
    if members.await.is_none() {
        return Ok(pb::Profiles::default());
    }
    let accounts: Vec<&[u8]> = accounts.iter().map(|a| a.as_bytes().as_slice()).collect();
    let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT a.identity_key, p.sealed FROM home_accounts a JOIN profiles p ON p.name = a.name
         WHERE a.identity_key = ANY($1)",
    )
    .bind(accounts)
    .fetch_all(pool)
    .await?;
    let profiles = rows.into_iter();
    let profiles = profiles.map(|(account, sealed)| pb::AccountProfile { account, sealed });
    Ok(pb::Profiles {
        profiles: profiles.collect(),
    })
}
