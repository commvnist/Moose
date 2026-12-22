//! Messages that disappear: their senders say how long each stays
//! (`SendMessage.disappears_after`), and the server deletes its copy after
//! that, hourly. What the log says of a timer only tells apps what to ask
//! for, so it deletes nothing here.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sqlx::PgPool;

use crate::App;
use crate::error::ServerError;

/// The longest a message is asked to stay: a year, and two hours beside for
/// an edit, which goes after its message, never before.
pub const LONGEST_SECONDS: u32 = 31_536_000 + 7_200;
const HOUR: i64 = 3600;
/// How far this server's clock may get ahead of the time that passed.
const JUMP: Duration = Duration::from_secs(3600);
/// The rows marked at once.
const BATCH: i64 = 5_000;

/// When a message stored at `server_time` that stays `after` seconds is
/// deleted: at the full hour, so that times tell less of what an edit
/// belongs to. None if it stays, as with a lifetime out of range.
pub(crate) fn expires_at(server_time: u64, after: u32) -> Option<i64> {
    if !(1..=LONGEST_SECONDS).contains(&after) {
        return None;
    }
    let at = i64::try_from(server_time)
        .ok()?
        .checked_add(i64::from(after))?;
    at.checked_add(HOUR - 1).map(|at| at / HOUR * HOUR)
}

/// The lifetime a server copying a message from here is told, which makes
/// the same time of it there.
pub(crate) fn lifetime(server_time: i64, expires_at: Option<i64>) -> u32 {
    let left = expires_at.map_or(0, |at| at.saturating_sub(server_time).max(1));
    u32::try_from(left).map_or(LONGEST_SECONDS, |left| left.min(LONGEST_SECONDS))
}

/// This server's clock held against the time that really passed. One set
/// far ahead by mistake would have every such message deleted early.
pub struct Clock(Mutex<(Instant, u64)>);

impl Default for Clock {
    fn default() -> Self {
        Self(Mutex::new((Instant::now(), crate::gateway::now_seconds())))
    }
}

impl Clock {
    /// Whether the clock, at `now`, is further on than it can be since it
    /// was last looked at ([`Clock::look`]).
    fn jumped(&self, now: u64) -> bool {
        let (at, then) = *self.0.lock().expect("clock lock");
        now > then.saturating_add((at.elapsed() + JUMP).as_secs())
    }

    /// Whether a message that goes at `at` is over at `now`, by a clock that
    /// can be right.
    pub(crate) fn over(&self, at: Option<i64>, now: u64) -> bool {
        at.is_some_and(|at| at <= i64::try_from(now).unwrap_or(i64::MAX)) && !self.jumped(now)
    }

    /// [`Clock::jumped`], and from here on it is taken as right.
    fn look(&self, now: u64) -> bool {
        let jumped = self.jumped(now);
        *self.0.lock().expect("clock lock") = (Instant::now(), now);
        jumped
    }
}

/// Deletes the messages due at `now` with their files, in every space here,
/// open or not, copies among them. One under an open report stays until
/// that closes, and the root of a thread stays emptied while replies do.
pub async fn sweep(app: &App, now: u64) -> Result<(), ServerError> {
    if app.delivery.clock.look(now) {
        tracing::error!(
            "this server's clock went more than an hour further than the time that passed, so no disappearing message is deleted for the next hour: check it before then, or they are deleted by it"
        );
        return Ok(());
    }
    while mark_due(&app.pool, now).await? {}
    // Asked of the rows, so that what a sweep cut short left marked, or a
    // copy stored so, is cleared too.
    let mut conn = app.pool.acquire().await?;
    let spaces: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT space FROM messages m
         WHERE deleted_hash IS NOT NULL
           AND (envelope <> '' OR id <> (SELECT max(id) FROM messages WHERE space = m.space))",
    )
    .fetch_all(&mut *conn)
    .await?;
    for space in spaces {
        crate::delivery::clear_deleted(&mut conn, space, 0).await?;
    }
    Ok(())
}

/// Marks a batch of due messages deleted; whether there may be more.
async fn mark_due(pool: &PgPool, now: u64) -> Result<bool, ServerError> {
    let mut tx = pool.begin().await?;
    let due: Vec<(i64, i64)> = sqlx::query_as(
        "WITH due AS MATERIALIZED (
             SELECT space, id FROM messages
             WHERE expires_at <= $1 AND expires_at IS NOT NULL AND deleted_hash IS NULL
             LIMIT $2 FOR UPDATE SKIP LOCKED)
         UPDATE messages m SET deleted_hash = sha256(m.envelope)
         FROM due WHERE m.space = due.space AND m.id = due.id
         RETURNING m.space, m.id",
    )
    .bind(i64::try_from(now).unwrap_or(i64::MAX))
    .bind(BATCH)
    .fetch_all(&mut *tx)
    .await?;
    let mut ids: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    for (space, id) in &due {
        ids.entry(*space).or_default().push(*id);
    }
    for (space, ids) in &ids {
        crate::delivery::mark_deleted(&mut tx, *space, ids).await?;
    }
    tx.commit().await?;
    Ok(due.len() as i64 == BATCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lifetime_ends_at_the_full_hour_here_and_on_a_copy() {
        let at = 1_800_000_123;
        for after in [1, 300, 86_400, 31_536_000, LONGEST_SECONDS] {
            let ends = expires_at(at, after).unwrap();
            let exact = at as i64 + i64::from(after);
            assert!(ends % HOUR == 0 && ends >= exact && ends - exact < HOUR);
            let told = lifetime(at as i64, Some(ends));
            assert_eq!(expires_at(at, told), Some(ends), "{after}");
        }
        assert_eq!(expires_at(at, 0), None);
        assert_eq!(expires_at(at, LONGEST_SECONDS + 1), None);
        assert_eq!(expires_at(u64::MAX, 1), None);
        assert_eq!(lifetime(at as i64, None), 0);
    }

    #[test]
    fn a_clock_that_jumps_ahead_is_told_once() {
        let clock = Clock::default();
        let now = crate::gateway::now_seconds();
        assert!(!clock.look(now + 3_000));
        let ahead = now + 86_400;
        let at = Some(ahead as i64);
        assert!(!clock.over(at, ahead), "deleted by it");
        assert!(clock.look(ahead));
        assert!(!clock.look(ahead + 60));
        assert!(clock.over(at, ahead) && !clock.over(at, ahead - 1));
        assert!(!clock.over(None, ahead));
        // One set back deletes later, never early.
        assert!(!clock.look(now));
    }
}
