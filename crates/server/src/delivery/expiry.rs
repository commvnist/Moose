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
/// at and what waits since it jumped ([`Kept`]).
pub const CLOCK: &str = "expiry_clock";
/// How long the server runs after a jump before anything else goes by its
/// age than what people count on going, which waits for [`JUMP`].
const HELD: u64 = 3 * 86_400;
/// A jump from which on the owner is told.
const FAR: u64 = 86_400;

/// Waiting since a jump of the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Hold {
    /// Seconds it went further than the time that passed, as far as that can
    /// be told; 0 where it was never looked at before.
    by: u64,
    /// Unix seconds, by the clock after it.
    on: u64,
    /// Seconds the server ran since, all its runs together.
    ran: u64,
}

impl Hold {
    /// The wait after a jump of `by` seconds at `now`. One during a wait
    /// begins it anew only where it is more than twice as far: a machine
    /// that is off each night, or runs for minutes, would never be done.
    fn after(before: Option<Self>, by: u64, now: u64) -> Self {
        before
            .filter(|hold| by <= hold.by.saturating_mul(2))
            .unwrap_or(Self {
                by,
                on: now,
                ran: 0,
            })
    }

    fn later(self, ran: u64, limit: u64) -> Option<Self> {
        let ran = self.ran.saturating_add(ran);
        (ran < limit).then_some(Self { ran, ..self })
    }
}

/// What waits since the clock jumped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Holds {
    /// Of what people count on going, messages that disappear above all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    disappearing: Option<Hold>,
    /// Of all else that goes by its age.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rest: Option<Hold>,
    /// What the clock would say now without the jump.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    without: Option<u64>,
}

impl Holds {
    /// These once the server ran for `ran` seconds more.
    fn later(self, ran: u64) -> Self {
        let rest = self.rest.and_then(|hold| hold.later(ran, HELD));
        Self {
            disappearing: self.disappearing.and_then(|h| h.later(ran, JUMP.as_secs())),
            rest,
            without: self
                .without
                .filter(|_| rest.is_some())
                .map(|at| at.saturating_add(ran)),
        }
    }

    /// These after a jump to `now`, where the clock should have said
    /// `expected`; None: nobody knows.
    fn jumped(self, expected: Option<u64>, now: u64) -> Self {
        let by = expected.map_or(0, |at| now.saturating_sub(at));
        let rest = Hold::after(self.rest, by, now);
        Self {
            disappearing: Some(Hold::after(self.disappearing, by, now)),
            rest: Some(rest),
            without: if Some(rest) == self.rest {
                self.without
            } else {
                expected
            },
        }
    }

    /// None where the clock, at `now`, says again what it would have said
    /// without the jump: it was set right.
    fn unless_set_right(self, now: u64) -> Self {
        let right = |at: u64| now <= at.saturating_add(JUMP.as_secs());
        if self.without.is_some_and(right) {
            Self::default()
        } else {
            self
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    /// Unix seconds.
    at: u64,
    #[serde(flatten)]
    holds: Holds,
}

impl Kept {
    fn read(kept: &[u8]) -> Option<Self> {
        serde_json::from_slice(kept).ok()
    }

    /// What is kept, for nobody else to change before `tx` is over.
    async fn locked(tx: &mut PgConnection) -> Result<Option<Self>, ServerError> {
        let kept: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT value FROM server_settings WHERE name = $1 FOR UPDATE")
                .bind(CLOCK)
                .fetch_optional(tx)
                .await?;
        Ok(kept.and_then(|kept| Self::read(&kept)))
    }

    async fn keep(tx: &mut PgConnection, at: u64, holds: Holds) -> Result<(), ServerError> {
        let kept = Self { at, holds };
        let kept = serde_json::to_vec(&kept).expect("plain JSON");
        crate::db::set_setting(tx, CLOCK, &kept).await?;
        Ok(())
    }
}

/// This server's clock held against the time that really passed, also while
/// it was off. One set far ahead by mistake would have all that goes by its
/// age deleted early, so after a jump that waits, for its owner to put the
/// clock right: messages that disappear, and what else people count on
/// going, for an hour, and all the rest, which nothing brings back and nobody
/// misses the going of, for three days. Only the time the server runs counts.
pub struct Clock(Mutex<Looked>);

struct Looked {
    at: Instant,
    /// The clock then, Unix seconds.
    then: u64,
    holds: Holds,
}

impl Clock {
    /// The clock at start, `now`. Where it is further on than an hour after
    /// it was last looked at, nobody can tell whether it is right or the
    /// server was off for so long.
    pub async fn start(pool: &PgPool, now: u64) -> Result<Self, ServerError> {
        let kept = crate::db::setting(pool, CLOCK).await?;
        let kept = kept.and_then(|kept| Kept::read(&kept));
        let known = kept.is_some();
        let clock = Self(Mutex::new(Looked {
            at: Instant::now(),
            then: kept.map_or(0, |kept| kept.at),
            holds: Holds::default(),
        }));
        if clock.look(pool, now).await? && known {
            tracing::warn!(
                "this server was off for more than an hour, or its clock is ahead: messages that disappear or are past their community's limit stay for an hour more, and what else goes by its age (conversations that moved away, devices taken out, servers not met any more) until the server has run for three days. Check the clock before then"
            );
        }
        Ok(clock)
    }

    /// Whether the clock, at `now`, is further on than it can be since it
    /// was last looked at ([`Clock::look`]), and then by how much.
    fn ahead(&self, now: u64) -> Option<u64> {
        let looked = self.0.lock().expect("clock lock");
        let expected = looked.then.saturating_add(looked.at.elapsed().as_secs());
        let by = now.saturating_sub(expected);
        (by > JUMP.as_secs()).then_some(by)
    }

    /// What waits at `now`.
    fn holds(&self, now: u64) -> Holds {
        let looked = self.0.lock().expect("clock lock");
        looked.holds.later(now.saturating_sub(looked.then))
    }

    /// Whether a message that goes at `at` is over at `now`, by a clock that
    /// can be right.
    pub(crate) fn over(&self, at: Option<i64>, now: u64) -> bool {
        at.is_some_and(|at| at <= i64::try_from(now).unwrap_or(i64::MAX)) && self.is_likely(now)
    }

    /// Whether the clock, at `now`, can be right: enough for what people
    /// count on going.
    pub(crate) fn is_likely(&self, now: u64) -> bool {
        self.ahead(now).is_none() && self.holds(now).disappearing.is_none()
    }

    /// Whether the clock, at `now`, has been taken as right for long enough
    /// for what nobody could bring back.
    pub(crate) fn is_sure(&self, now: u64) -> bool {
        self.is_likely(now) && self.holds(now).rest.is_none()
    }

    /// Whether only a jump keeps the clock, at `now`, from being sure, which
    /// another server's word ends ([`Clock::agreed`]).
    pub(crate) fn waits(&self, now: u64) -> bool {
        self.ahead(now).is_none() && self.holds(now).rest.is_some()
    }

    /// Whether the clock, at `now`, went so far ahead that its owner should
    /// look, and still waits.
    pub(crate) fn is_far_ahead(&self, now: u64) -> bool {
        let rest = self.holds(now).rest;
        rest.is_some_and(|hold| hold.by >= FAR) || self.ahead(now).is_some_and(|by| by >= FAR)
    }

    /// Another server, on another machine, signed something just now by a
    /// clock that says the same: what waited for three days needn't.
    pub(crate) async fn agreed(&self, pool: &PgPool, now: u64) -> Result<(), ServerError> {
        let mut tx = pool.begin().await?;
        let kept = Kept::locked(&mut tx).await?;
        if self.ahead(now).is_some() {
            return Ok(());
        }
        let mut holds = match &kept {
            Some(kept) => kept.holds.later(now.saturating_sub(kept.at)),
            None => self.holds(now),
        };
        (holds.rest, holds.without) = (None, None);
        Kept::keep(&mut tx, now, holds).await?;
        tx.commit().await?;
        let mut looked = self.0.lock().expect("clock lock");
        (looked.holds.rest, looked.holds.without) = (None, None);
        Ok(())
    }

    /// Keeps for the next start that the clock was looked at, `now`, so that
    /// a short time off isn't taken for a long one, and how long the server
    /// ran. What it is held against until the next sweep stays as it is.
    pub async fn note(&self, pool: &PgPool, now: u64) -> Result<(), ServerError> {
        if self.ahead(now).is_some() {
            return Ok(());
        }
        let mut tx = pool.begin().await?;
        if let Some(kept) = Kept::locked(&mut tx).await? {
            let holds = kept.holds.later(now.saturating_sub(kept.at));
            Kept::keep(&mut tx, now, holds).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// [`Clock::ahead`], after which what goes by its age waits; from here on
    /// the clock is taken as it is. Kept for the next start, which a wait that
    /// isn't over outlasts, another process's too.
    async fn look(&self, pool: &PgPool, now: u64) -> Result<bool, ServerError> {
        let mut tx = pool.begin().await?;
        let kept = Kept::locked(&mut tx).await?;
        let ahead = self.ahead(now);
        let holds = {
            let mut looked = self.0.lock().expect("clock lock");
            let (holds, at) = match kept {
                Some(kept) => (kept.holds, kept.at),
                None => (looked.holds, looked.then),
            };
            let holds = match ahead {
                Some(by) => holds.jumped((looked.then > 0).then_some(now - by), now),
                None => holds.later(now.saturating_sub(at)).unless_set_right(now),
            };
            *looked = Looked {
                at: Instant::now(),
                then: now,
                holds,
            };
            holds
        };
        Kept::keep(&mut tx, now, holds).await?;
        tx.commit().await?;
        Ok(ahead.is_some())
    }

    /// From `now` until something that waits needn't any more, and the upkeep
    /// is due for it: this machine may not run until the next full round.
    pub(crate) fn hold_ends(&self, now: u64) -> Option<Duration> {
        let holds = self.holds(now);
        let hour = holds.disappearing.map(|hold| JUMP.as_secs() - hold.ran);
        let days = holds.rest.map(|hold| HELD - hold.ran);
        let left = hour.into_iter().chain(days).min()?;
        Some(Duration::from_secs(left + 1))
    }

    /// From the start, at `now`, until the first sweep: at once, for what was
    /// due while the server was off, or once a hold is over.
    pub fn first_sweep(&self, now: u64) -> Duration {
        if self.holds(now).disappearing.is_some() {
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
        let over = self.holds(now).disappearing.map(|hold| hour - hold.ran);
        Duration::from_secs(over.map_or(full, |over| over.min(full)))
    }
}

/// A day this version was made after, in SQL: a clock that says less is wrong.
macro_rules! made_on {
    () => {
        "TIMESTAMPTZ '2026-12-27 00:00:00+00'"
    };
}
pub(crate) use made_on;

/// Pulls back what a clock that was ahead set to times which are yet to come,
/// now that it is right: until then nobody would follow a copy, take it over
/// from a server that is gone, tell of a failover or ask a server again. What
/// is ahead by no more than it may rightly be, and an hour, stays.
pub(crate) async fn pull_back(pool: &PgPool) -> Result<(), ServerError> {
    let times = |table: &str, columns: &[&str]| {
        let set: Vec<String> = columns
            .iter()
            .map(|c| format!("{c} = CASE WHEN {c} > now() THEN now() ELSE {c} END"))
            .collect();
        format!(
            "UPDATE {table} SET {} WHERE greatest({}) > now() + interval '1 hour'",
            set.join(", "),
            columns.join(", ")
        )
    };
    // Contact with a server that had yet to come would count until then
    // against going on without it, and hide what contact there is.
    let contact = |table: &str| {
        format!(
            "WITH ahead AS (
                 DELETE FROM {table} WHERE last_at > now() + interval '1 hour' AND now() > {}
                 RETURNING space, domain, least(started_at, now()) AS started_at)
             INSERT INTO {table} (space, domain, started_at, last_at)
             SELECT space, domain, min(started_at), now() FROM ahead GROUP BY space, domain
             ON CONFLICT DO NOTHING",
            made_on!()
        )
    };
    for table in ["peer_contact", "founding_contact"] {
        let sql = sqlx::AssertSqlSafe(contact(table));
        sqlx::query(sql).execute(pool).await?;
    }
    for sql in [
        times(
            "spaces",
            &[
                "progress_at",
                "ready_at",
                "created_at",
                "hub_unreachable_since",
            ],
        ),
        times("failover_notices", &["next_at", "created_at"]),
        "UPDATE doors SET next_at = 0 WHERE next_at > extract(epoch FROM now()) + 7200".into(),
        "UPDATE webhook_posts SET claimed_until = 0
         WHERE claimed_until > extract(epoch FROM now()) + 3600"
            .into(),
    ] {
        // Not by a clock that is behind, to which all is yet to come.
        let sql = format!("{sql} AND now() > {}", made_on!());
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
    }
    Ok(())
}

/// How the clock stands for `moosed status`: "ok", or that it jumped and
/// what waits for that.
pub const STATUS: &str = "SELECT coalesce((
         SELECT 'jumped by '
                || CASE WHEN (r->>'by')::bigint >= 172800
                        THEN (r->>'by')::bigint / 86400 || ' days'
                        ELSE (r->>'by')::bigint / 3600 || ' h' END
                || ' on ' || to_char(to_timestamp((r->>'on')::bigint) AT TIME ZONE 'UTC',
                                     'FMDD Mon YYYY \"at\" HH24:MI \"UTC\"')
                || ', or the server was off for so long; what goes by its age stays until it has run for another '
                || greatest(1, (259200 - (r->>'ran')::bigint) / 3600) || ' h'
         FROM (SELECT convert_from(value, 'UTF8')::jsonb->'rest' AS r
               FROM server_settings WHERE name = 'expiry_clock') AS kept
         WHERE (r->>'by')::bigint > 0), 'ok')";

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
            "this server's clock went more than an hour further than the time that passed: messages that disappear or are past their community's limit stay for an hour more, and what else goes by its age (conversations that moved away, devices taken out, servers not met any more) until the server has run for three days. Check the clock before then, or they go by it"
        );
    }
    if !app.delivery.clock.is_likely(now) {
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

    fn waiting(disappearing: Option<u64>, then: u64) -> Clock {
        let hold = disappearing.map(|ran| Hold {
            by: 7200,
            on: then,
            ran,
        });
        Clock(Mutex::new(Looked {
            at: Instant::now(),
            then,
            holds: Holds {
                disappearing: hold,
                rest: hold,
                without: None,
            },
        }))
    }

    #[test]
    fn no_message_is_over_while_deleting_is_held_off() {
        let now = 1_800_000_000;
        let over = |ran, at: u64| waiting(ran, now).over(Some(at as i64), now);
        assert!(over(None, now) && !over(None, now + 1));
        assert!(!over(Some(3_599), now));
        assert!(waiting(Some(3_599), now - 1).over(Some(now as i64), now));
        // By a clock that is further on than it can be.
        assert!(!waiting(None, now).over(Some(1), now + 3_700));
        assert!(!waiting(None, now).over(None, now));
    }

    #[test]
    fn a_sweep_comes_just_after_each_full_hour_and_once_a_hold_is_over() {
        let full = 1_800_000_000;
        assert_eq!(full % 3600, 0);
        let wait = |ran, now| waiting(ran, now).next_sweep(now).as_secs();
        assert_eq!(wait(None, full), 3605);
        assert_eq!(wait(None, full + 10), 3595);
        assert_eq!(wait(None, full + 3599), 6);
        assert_eq!(wait(Some(3_005), full + 3605), 595);
        assert_eq!(wait(Some(0), full + 3500), 105);
        let first = |ran, now| waiting(ran, now).first_sweep(now).as_secs();
        assert_eq!(first(None, full + 10), 5);
        assert_eq!(first(Some(10), full + 10), 3590);
    }

    /// A machine that is never on for long, or off each night, deletes by age
    /// in the end; a jump much further than those before has its own wait.
    #[test]
    fn the_wait_after_a_jump_counts_over_many_runs() {
        const HOUR: u64 = 3600;
        let run = |each: u64, off: u64| {
            let (mut now, mut holds, mut runs) = (1_800_000_000, Holds::default(), 0);
            loop {
                holds = holds.jumped(Some(now), now + off);
                now += off + each;
                holds = holds.later(each).unless_set_right(now);
                runs += 1;
                if holds.rest.is_none() {
                    return runs;
                }
            }
        };
        assert_eq!(run(8 * HOUR, 16 * HOUR), 9);
        assert_eq!(run(HOUR / 2, 23 * HOUR), 144);
        let now = 1_800_000_000;
        let nights = Holds::default().jumped(Some(now), now + 16 * HOUR);
        let nights = nights.later(HELD - 1);
        let wrong = nights.jumped(Some(now), now + 8 * 24 * HOUR);
        assert_eq!(wrong.rest.map(|hold| hold.ran), Some(0));
        // Set right again, with what the server ran since.
        let right = wrong.later(5 * HOUR).unless_set_right(now + 5 * HOUR);
        assert_eq!(right, Holds::default());
    }
}
