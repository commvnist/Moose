//! Passes to read files. A file's read secret says that somebody could read
//! the message it came with once, and goes on saying so after they were
//! banned or removed. So a request shows a pass beside it: a token
//! ([`crate::sealed`]) that a member was given in this hour, which names
//! nobody and ends like the others with a ban, a removal or a suspension.
//!
//! In the community each member has passes of their own. Each is good for so
//! many bytes, and a member gets so many an hour.
//!
//! In a conversation all members are given the same one
//! ([`moose_crypto::tokens::shared_input`]): among so few, a pass of one's own
//! would tell which files one person opened. Nothing is counted or kept of it.

use axum::http::HeaderMap;
use base64::Engine as _;
use moose_crypto::tokens::{Class, shared_input};
use moose_proto::{Message as _, v1 as pb};
use sqlx::PgPool;

use crate::App;
use crate::allowances::{Allowance, What};
use crate::community::{CommunityService, Failure};
use crate::error::ApiError;
use crate::gateway::now_seconds;
use crate::sealed::Paid;

/// The header a pass is shown in: a `TokenPayment` of one READ token,
/// base64url.
pub(crate) const HEADER: &str = "moose-pass";
/// The bytes one is good for. The file that goes past it is still given whole.
const BYTES: i64 = 1 << 30;
/// How many a member may have at once, and then in an hour, beyond the free
/// ones of each hour. Each ban or change of roles ends the one in use, so
/// there are many more than anybody's files need.
const HOURLY: f64 = 200.0;

pub(crate) fn allowance() -> Allowance {
    Allowance::everywhere(What::Downloads, HOURLY)
}

/// The pass that `headers` show, if it is good now for files of `community`.
pub(crate) async fn shown(
    app: &App,
    community: &CommunityService,
    headers: &HeaderMap,
) -> Result<Paid, Failure> {
    let pass = headers
        .get(HEADER)
        .and_then(|pass| {
            let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
            engine.decode(pass.as_bytes()).ok()
        })
        .and_then(|pass| pb::TokenPayment::decode(pass.as_slice()).ok())
        .ok_or_else(ApiError::malformed)?;
    // One with another input could be known again.
    let shared = || shared_input(community.space());
    if community.is_conversation() && pass.tokens.iter().any(|t| t.input != shared()) {
        return Err(ApiError::malformed().into());
    }
    crate::sealed::check(
        &app.tokens,
        community,
        Some(&pass),
        Class::Read,
        0,
        1,
        now_seconds(),
    )
    .await
}

/// Counts `bytes` to `pass`, one of the community's. Returns false, and counts
/// nothing, for one that is used up.
pub(crate) async fn charge(pool: &PgPool, pass: &Paid, bytes: u64) -> Result<bool, sqlx::Error> {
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
