//! Messages that disappear: their senders say how long each stays
//! (`SendMessage.disappears_after`), and the server deletes its copy after
//! that, hourly. What the log says of a timer only tells apps what to ask
//! for, so it deletes nothing here.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sqlx::{PgConnection, PgPool};

use crate::App;
use crate::error::ServerError;

/// The longest a message is asked to stay: a year, and two hours beside for
/// an edit, which goes after its message, never before.
pub const LONGEST_SECONDS: u32 = 31_536_000 + 7_200;
const HOUR: i64 = 3600;
/// Seconds a sweep waits past the full hour, for what is stored by then.
const AFTER_THE_HOUR: u64 = 5;
/// How far this server's clock may get ahead of the time that passed.
const JUMP: Duration = Duration::from_secs(3600);
/// How often the clock's last look is kept for the next start.
pub const NOTED_EVERY: Duration = Duration::from_secs(300);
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

/// The setting that keeps, for the next start, when the clock was last looked
/// at and since when nothing is deleted by it, if so ([`Kept`]).
pub const CLOCK: &str = "expiry_clock";

#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    /// Unix seconds.
    at: u64,
    held_since: Option<u64>,
}

impl Kept {
    /// What is kept, for nobody else to change before `tx` is over.
    async fn locked(tx: &mut PgConnection) -> Result<Option<Self>, ServerError> {
        let kept: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT value FROM server_settings WHERE name = $1 FOR UPDATE")
                .bind(CLOCK)
                .fetch_optional(tx)
                .await?;
        Ok(kept.and_then(|kept| serde_json::from_slice(&kept).ok()))
    }
}

async fn kept_at(
    tx: &mut PgConnection,
    at: u64,
    held_since: Option<u64>,
) -> Result<(), ServerError> {
    let kept = serde_json::to_vec(&Kept { at, held_since }).expect("plain JSON");
    crate::db::set_setting(tx, CLOCK, &kept).await?;
    Ok(())
}

/// This server's clock held against the time that really passed, also while
/// it was off. One set far ahead by mistake would have every such message
/// deleted early, so after a jump nothing is for an hour, in which its owner
/// can put it right.
pub struct Clock(Mutex<Looked>);

struct Looked {
    at: Instant,
    /// The clock then, Unix seconds.
    then: u64,
    held_since: Option<u64>,
}

impl Clock {
    /// The clock at start, `now`. Where it is further on than an hour after
    /// it was last looked at, nobody can tell whether it is right or the
    /// server was off for so long.
    pub async fn start(pool: &PgPool, now: u64) -> Result<Self, ServerError> {
        let kept = crate::db::setting(pool, CLOCK).await?;
        let kept: Option<Kept> = kept.and_then(|kept| serde_json::from_slice(&kept).ok());
        let known = kept.is_some();
        let clock = Self(Mutex::new(Looked {
            at: Instant::now(),
            then: kept.map_or(0, |kept| kept.at),
            held_since: None,
        }));
        if clock.look(pool, now).await? && known {
            tracing::warn!(
                "this server was off for more than an hour, or its clock is ahead: no disappearing message is deleted for an hour, so check the clock before then"
            );
        }
        Ok(clock)
    }

    /// Whether the clock, at `now`, is further on than it can be since it
    /// was last looked at ([`Clock::look`]).
    fn jumped(&self, now: u64) -> bool {
        let looked = self.0.lock().expect("clock lock");
        now > looked
            .then
            .saturating_add((looked.at.elapsed() + JUMP).as_secs())
    }

    fn held(&self, now: u64) -> bool {
        let since = self.0.lock().expect("clock lock").held_since;
        since.is_some_and(|since| now < since + JUMP.as_secs())
    }

    /// Whether a message that goes at `at` is over at `now`, by a clock that
    /// can be right.
    pub(crate) fn over(&self, at: Option<i64>, now: u64) -> bool {
        at.is_some_and(|at| at <= i64::try_from(now).unwrap_or(i64::MAX)) && self.is_sure(now)
    }

    /// Whether the clock, at `now`, can be right. Until then nothing goes by
    /// its age that nobody could bring back.
    pub(crate) fn is_sure(&self, now: u64) -> bool {
        !self.jumped(now) && !self.held(now)
    }

    /// Keeps for the next start that the clock was looked at, `now`, so that
    /// a short time off isn't taken for a long one. What it is held against
    /// until the next sweep stays as it is.
    pub async fn note(&self, pool: &PgPool, now: u64) -> Result<(), ServerError> {
        if self.jumped(now) {
            return Ok(());
        }
        let mut tx = pool.begin().await?;
        if let Some(kept) = Kept::locked(&mut tx).await? {
            kept_at(&mut tx, now, kept.held_since).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// [`Clock::jumped`], which holds deleting off for an hour from `now`;
    /// from here on the clock is taken as right. Kept for the next start,
    /// which a hold that isn't over outlasts, another process's too.
    async fn look(&self, pool: &PgPool, now: u64) -> Result<bool, ServerError> {
        let mut tx = pool.begin().await?;
        let kept = Kept::locked(&mut tx).await?;
        let jumped = self.jumped(now);
        let held_since = {
            let mut looked = self.0.lock().expect("clock lock");
            let running = looked
                .held_since
                .max(kept.and_then(|kept| kept.held_since))
                .filter(|since| now < since + JUMP.as_secs())
                // Set back meanwhile, the clock has an hour again.
                .map(|since| since.min(now));
            *looked = Looked {
                at: Instant::now(),
                then: now,
                held_since: if jumped { Some(now) } else { running },
            };
            looked.held_since
        };
        kept_at(&mut tx, now, held_since).await?;
        tx.commit().await?;
        Ok(jumped)
    }

    /// From the start, at `now`, until the first sweep: at once, for what was
    /// due while the server was off, or once a hold is over.
    pub fn first_sweep(&self, now: u64) -> Duration {
        if self.held(now) {
            self.next_sweep(now)
        } else {
            Duration::from_secs(AFTER_THE_HOUR)
        }
    }

    /// From `now` until the next sweep: just after the next full hour, when
    /// messages are due, or once a hold is over, if that is sooner.
    pub fn next_sweep(&self, now: u64) -> Duration {
        let hour = JUMP.as_secs();
        let full = hour - now % hour + AFTER_THE_HOUR;
        let since = self.0.lock().expect("clock lock").held_since;
        let over = since.map(|since| (since + hour).saturating_sub(now));
        Duration::from_secs(
            over.filter(|over| *over > 0)
                .map_or(full, |over| over.min(full)),
        )
    }
}

/// [`Clock::note`] now, every few minutes and at a stop.
pub(crate) async fn note(app: &App) {
    let now = crate::gateway::now_seconds();
    if let Err(e) = app.delivery.clock.note(&app.pool, now).await {
        tracing::warn!(error = %e, "keeping when the clock was last looked at failed; retrying in 5 minutes");
    }
}

/// Deletes the messages due at `now` with their files, in every space here,
/// open or not, copies among them. One under an open report stays until
/// that closes, and the root of a thread stays emptied while replies do.
pub async fn sweep(app: &App, now: u64) -> Result<(), ServerError> {
    if app.delivery.clock.look(&app.pool, now).await? {
        tracing::error!(
            "this server's clock went more than an hour further than the time that passed, so no disappearing message is deleted for the next hour: check it before then, or they are deleted by it"
        );
    }
    if app.delivery.clock.held(now) {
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
    fn no_message_is_over_while_deleting_is_held_off() {
        let now = 1_800_000_000;
        let clock = |held_since| {
            Clock(Mutex::new(Looked {
                at: Instant::now(),
                then: now,
                held_since,
            }))
        };
        let over = |held_since, at: u64| clock(held_since).over(Some(at as i64), now);
        assert!(over(None, now) && !over(None, now + 1));
        assert!(!over(Some(now - 3_599), now));
        assert!(over(Some(now - 3_600), now));
        // By a clock that is further on than it can be.
        assert!(!clock(None).over(Some(1), now + 3_700));
        assert!(!clock(None).over(None, now));
    }

    #[test]
    fn a_sweep_comes_just_after_each_full_hour_and_once_a_hold_is_over() {
        let clock = |held_since| {
            Clock(Mutex::new(Looked {
                at: Instant::now(),
                then: 0,
                held_since,
            }))
        };
        let full = 1_800_000_000;
        assert_eq!(full % 3600, 0);
        let wait = |since, now| clock(since).next_sweep(now).as_secs();
        assert_eq!(wait(None, full), 3605);
        assert_eq!(wait(None, full + 10), 3595);
        assert_eq!(wait(None, full + 3599), 6);
        assert_eq!(wait(Some(full + 600), full + 3605), 595);
        assert_eq!(wait(Some(full), full + 3600), 3605);
        assert_eq!(wait(Some(full + 3500), full + 3500), 105);
        let first = |since, now| clock(since).first_sweep(now).as_secs();
        assert_eq!(first(None, full + 10), 5);
        assert_eq!(first(Some(full), full + 10), 3590);
    }
}
