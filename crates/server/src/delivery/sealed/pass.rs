//! Passes: tokens ([`crate::sealed`]) that a member was given in this hour and
//! shows with everything they read, instead of who they are. One names nobody,
//! isn't spent, and ends like the others with a ban, a removal, a role that is
//! lost or a suspension.
//!
//! In the community a pass is for a channel. It reads the messages of each
//! channel that is in the same group at that moment, as those have the same
//! readers, so an app asks for one a group, always for the same channel of it,
//! and its asking says nothing of what it reads. There are two kinds: READ
//! reads what was sent in the last [`RECENT_SECONDS`], READ_OLDER everything,
//! and the key links that lead to what was sealed then ([`crate::delivery::links`]).
//! Each member has passes of their own, each good for so many bytes, and gets
//! so many an hour.
//!
//! READ serves files too. A file's read secret says that somebody could read
//! the message it came with once, and goes on saying so after they were banned
//! or removed; the pass beside it says that they are still here.
//!
//! In a conversation a pass is for files alone, and all members are given the
//! same one ([`moose_crypto::tokens::shared_input`]): among so few, a pass of
//! one's own would tell which files one person opened. Nothing is counted or
//! kept of it.

use std::time::Instant;

use axum::http::HeaderMap;
use base64::Engine as _;
use moose_crypto::tokens::{Class, shared_input};
use moose_log::wait;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::PgPool;

use super::Tokens;
use super::spend::{Paid, check, stale};
use crate::App;
use crate::allowances::{Allowance, What};
use crate::community::{CommunityService, Failure};
use crate::delivery::reading::Reader;
use crate::error::{ApiError, ServerError};
use crate::gateway::now_seconds;

/// The header a pass is shown in with a file: a `TokenPayment` of one READ
/// token, base64url.
pub(crate) const HEADER: &str = "moose-pass";
/// How far back READ alone reads. The same for everybody: a bound by when
/// somebody joined would name them.
pub const RECENT_SECONDS: u64 = 31 * 86_400;
/// The bytes one is good for. What goes past it is still given whole.
pub const BYTES: i64 = 1 << 30;
/// How many a member may have at once, and then in an hour, beyond the free
/// ones of each hour. Each ban or change of roles ends the one in use, so
/// there are many more than anybody's reading needs.
const HOURLY: f64 = 200.0;
/// Requests with one pass: so many a second, and at once. An app keeps below.
pub(super) const PER_SECOND: f64 = 20.0;
pub(super) const BURST: f64 = 60.0;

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
    if Class::Read.is_for_space(community.space()) != (pass.channel == 0) {
        return Err(ApiError::malformed().into());
    }
    let (of, now) = (pass.channel, now_seconds());
    check(&app.tokens, community, Some(&pass), Class::Read, of, 1, now).await
}

/// Whom `pass` lets read `channel` of the community now, and the pass, to
/// count on it what is given. STALE_TOKEN where it isn't good for that channel,
/// as where it is out of date: nobody learns which channels there are.
pub(crate) async fn reader(
    tokens: &Tokens,
    community: &CommunityService,
    pass: Option<&pb::TokenPayment>,
    channel: u64,
    now: u64,
) -> Result<(Reader, Paid), Failure> {
    let pass = pass.ok_or_else(ApiError::malformed)?;
    let paid = passed(tokens, community, pass, now).await?;
    let reader = community
        .read_by(pass.rights, pass.channel, channel, pass.older)
        .await
        .ok_or_else(stale)?;
    Ok((reader, paid))
}

/// Checks `pass`, of any channel, and that it isn't shown too often.
async fn passed(
    tokens: &Tokens,
    community: &CommunityService,
    pass: &pb::TokenPayment,
    now: u64,
) -> Result<Paid, Failure> {
    if pass.channel == 0 {
        return Err(ApiError::malformed().into());
    }
    let class = if pass.older {
        Class::ReadOlder
    } else {
        Class::Read
    };
    let paid = check(tokens, community, Some(pass), class, pass.channel, 1, now).await?;
    if let Err(wait) = tokens.by_pass.take(&paid.only().0.to_vec(), Instant::now()) {
        let why = format!("Slow down. Try again {}.", wait::after(wait));
        return Err(ApiError::new(ErrorCode::RateLimited, why).into());
    }
    Ok(paid)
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

/// What `h` asks for in the community, by the pass it shows.
pub(super) async fn history(
    app: &App,
    community: &CommunityService,
    h: &pb::GetHistory,
    now: u64,
) -> Result<pb::Messages, Failure> {
    let (reader, paid) = reader(&app.tokens, community, h.pass.as_ref(), h.channel, now).await?;
    let messages = app.delivery.history(community, &reader, h, now).await?;
    let bytes = messages.encoded_len() as u64;
    let counted = charge(&app.pool, &paid, bytes).await;
    if !counted.map_err(ServerError::from)? {
        return Err(stale().into());
    }
    Ok(messages)
}

/// The key links `g` asks for in the community, by the pass it shows.
pub(super) async fn links(
    app: &App,
    community: &CommunityService,
    g: &pb::GetKeyLinks,
    now: u64,
) -> Result<pb::KeyLinks, Failure> {
    let (reader, paid) = reader(&app.tokens, community, g.pass.as_ref(), g.channel, now).await?;
    let links = app.delivery.links(community, &reader, g).await?;
    let counted = charge(&app.pool, &paid, links.encoded_len() as u64).await;
    if !counted.map_err(ServerError::from)? {
        return Err(stale().into());
    }
    Ok(links)
}

/// The profiles that `g` asks for, by the pass it shows.
pub(super) async fn profiles(
    app: &App,
    community: &CommunityService,
    g: &pb::GetProfiles,
    now: u64,
) -> Result<pb::Profiles, Failure> {
    let of = crate::directory::profile::asked(&g.accounts).ok_or_else(ApiError::malformed)?;
    let pass = g.pass.as_ref().ok_or_else(ApiError::malformed)?;
    let paid = passed(&app.tokens, community, pass, now).await?;
    let profiles = crate::directory::profile::of_members(&app.pool, community, of)
        .await
        .map_err(ServerError::from)?;
    let bytes = profiles.encoded_len() as u64;
    let counted = charge(&app.pool, &paid, bytes).await;
    if !counted.map_err(ServerError::from)? {
        return Err(stale().into());
    }
    Ok(profiles)
}

/// Forgets the passes of hours before `open_from`, which are good for nothing.
pub(crate) async fn expire(pool: &PgPool, open_from: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM read_passes WHERE period < $1")
        .bind(open_from)
        .execute(pool)
        .await?;
    Ok(())
}
