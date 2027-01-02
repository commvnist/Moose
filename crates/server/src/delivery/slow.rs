//! Slow mode: one text an interval from each member in a channel, for all
//! their devices together. A note says when they wrote there last, under a
//! mark of the member and the channel whose key is in no copy of the
//! database ([`allowances::mark`]), and goes once the interval has passed.
//! The text itself names nobody.

use moose_crypto::keys::PublicKey;
use sqlx::{PgConnection, PgPool};

use crate::allowances;
use crate::community::CommunityService;

/// How far another request's clock may be ahead of this one's, seconds. A
/// note from further ahead is from before the clock was set back, and holds
/// nobody back.
const AHEAD: i64 = 60;

/// How `member`'s turn in `channel` is named.
fn mark(space: i64, channel: i64, member: &[u8]) -> Vec<u8> {
    let (space, channel) = (space.to_be_bytes(), channel.to_be_bytes());
    allowances::mark(&[b"slow mode".as_slice(), &space, &channel, member].concat())
}

/// Takes `member`'s turn to write in `channel`, noted once the transaction
/// of `tx` commits; or the seconds until they have one. Of several at once
/// the others wait for the first to commit, and are judged by it. Refused,
/// nothing is written and the transaction can go on.
pub(super) async fn take(
    tx: &mut PgConnection,
    community: &CommunityService,
    member: &PublicKey,
    channel: u64,
    now: u64,
) -> Result<Result<(), u64>, sqlx::Error> {
    let interval = community.slow_interval(member, channel, now).await as i64;
    if interval == 0 {
        return Ok(Ok(()));
    }
    let (space, channel, now) = (community.space() as i64, channel as i64, now as i64);
    let mark = mark(space, channel, member.as_bytes());
    let taken = sqlx::query(
        "INSERT INTO slow_turns AS t (mark, space, channel, wrote_at, ends_at)
         VALUES ($1, $2, $3, $4, $4 + $5)
         ON CONFLICT (mark) DO UPDATE SET wrote_at = $4, ends_at = $4 + $5
             WHERE t.ends_at <= $4 OR t.wrote_at > $4 + $6",
    )
    .bind(&mark)
    .bind(space)
    .bind(channel)
    .bind(now)
    .bind(interval)
    .bind(AHEAD)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if taken == 1 {
        return Ok(Ok(()));
    }
    let ends_at: Option<i64> = sqlx::query_scalar("SELECT ends_at FROM slow_turns WHERE mark = $1")
        .bind(&mark)
        .fetch_optional(&mut *tx)
        .await?;
    let wait = ends_at.map_or(1, |at| (at - now).clamp(1, interval));
    Ok(Err(wait as u64))
}

/// Has whoever waits in `channel` wait by its new interval. Those whose turn
/// came already keep it.
pub(crate) async fn interval_set(
    tx: &mut PgConnection,
    space: u64,
    channel: u64,
    seconds: u32,
    now: u64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE slow_turns SET ends_at = wrote_at + $3
         WHERE space = $1 AND channel = $2 AND ends_at > $4 AND ends_at <> wrote_at + $3",
    )
    .bind(space as i64)
    .bind(channel as i64)
    .bind(i64::from(seconds))
    .bind(now as i64)
    .execute(tx)
    .await?;
    Ok(())
}

/// Forgets the turns that came, and those from before the clock was set back.
pub async fn expire(pool: &PgPool, now: u64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM slow_turns WHERE ends_at <= $1 OR wrote_at > $1 + $2")
        .bind(now as i64)
        .bind(AHEAD)
        .execute(pool)
        .await?;
    Ok(())
}
