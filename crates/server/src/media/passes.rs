//! Passes to read files of this server's community. A file's read secret says
//! that somebody could read the message it came with once, and goes on saying
//! so after they were banned. So a request shows a pass beside it: a token
//! ([`crate::sealed`]) that a member was given in this hour, which names
//! nobody and ends like the others with a ban, a removal or a suspension. Each
//! is good for so many bytes, and a member gets so many an hour.
//!
//! Files of conversations need none: whoever is in one may have their account
//! on another server.

use axum::http::HeaderMap;
use base64::Engine as _;
use moose_crypto::tokens::Class;
use moose_proto::{Message as _, v1 as pb};
use sqlx::PgPool;

use crate::App;
use crate::allowances::{Allowance, What};
use crate::community::Failure;
use crate::error::ApiError;
use crate::gateway::now_seconds;
use crate::sealed::Paid;

/// The header a pass is shown in: a `TokenPayment` of one READ token,
/// base64url.
pub(super) const HEADER: &str = "moose-pass";
/// The bytes one is good for. The file that goes past it is still given whole.
const BYTES: i64 = 1 << 30;
/// How many a member may have at once, and then in an hour, beyond the free
/// ones of each hour. Each ban or change of roles ends the one in use, so
/// there are many more than anybody's files need.
const HOURLY: f64 = 200.0;

pub(crate) fn allowance() -> Allowance {
    Allowance::everywhere(What::Downloads, HOURLY)
}

/// The pass that `headers` show, if it is good now.
pub(super) async fn shown(app: &App, headers: &HeaderMap) -> Result<Paid, Failure> {
    let pass = headers
        .get(HEADER)
        .and_then(|pass| {
            let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
            engine.decode(pass.as_bytes()).ok()
        })
        .and_then(|pass| pb::TokenPayment::decode(pass.as_slice()).ok())
        .ok_or_else(ApiError::malformed)?;
    let (tokens, community) = (&app.tokens, &app.community);
    crate::sealed::check(
        tokens,
        community,
        Some(&pass),
        Class::Read,
        0,
        1,
        now_seconds(),
    )
    .await
}

/// Counts `bytes` to `pass`. Returns false, and counts nothing, for one that
/// is used up.
pub(super) async fn charge(pool: &PgPool, pass: &Paid, bytes: u64) -> Result<bool, sqlx::Error> {
    let (hash, period) = pass.only();
    let counted = sqlx::query(
        "INSERT INTO read_passes AS p (hash, period, used) VALUES ($1, $2, $3)
         ON CONFLICT (hash) DO UPDATE SET used = p.used + EXCLUDED.used WHERE p.used < $4",
    )
    .bind(hash)
    .bind(period)
    .bind(i64::try_from(bytes).unwrap_or(i64::MAX / 2))
    .bind(BYTES)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(counted == 1)
}

/// Forgets the passes of hours before `open_from`, which are good for nothing.
pub(crate) async fn expire(pool: &PgPool, open_from: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM read_passes WHERE period < $1")
        .bind(open_from)
        .execute(pool)
        .await?;
    Ok(())
}
