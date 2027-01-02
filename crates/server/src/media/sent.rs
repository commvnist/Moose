//! What each account sent lately in conversations hosted here, so that
//! sending a file doesn't free the share of file space it took
//! ([`crate::shares`]): the stored file no longer says whose it is.
//!
//! Two sums an account, in whole megabytes: this period's and the last one's,
//! which counts less each day. What goes by itself sooner, as a message that
//! disappears does, is counted apart, by about when. The rows are named by a
//! keyed mark of the account ([`crate::allowances::mark`]), name no file,
//! message or conversation, are left out of backups and are dropped once they
//! count no more.

use moose_crypto::keys::PublicKey;
use sqlx::PgPool;

use crate::limits::Episodes;

/// How long a sum is added to; it then counts for as long again, ever less.
pub const PERIOD_SECONDS: u64 = 30 * 24 * 3600;
const MEGABYTE: u64 = 1_000_000;

pub struct Sent {
    pool: PgPool,
    /// Failures to count, so that the owner is told once of each spell.
    failing: Episodes<()>,
}

impl Sent {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            failing: Episodes::default(),
        }
    }

    /// Adds `megabytes` to what `who` sent, or takes them off, at `now`
    /// (Unix seconds): of what goes at `goes` ([`goes`]), or else counts for
    /// this period and the next. Never below nothing.
    pub async fn add(&self, who: &PublicKey, megabytes: i64, goes: Option<u64>, now: u64) {
        if megabytes == 0 {
            return;
        }
        if let Err(e) = self.store(who, megabytes, goes, now).await {
            self.failed(&e);
        }
    }

    /// The bytes that count as sent by `who` at `now`; none where the
    /// database fails to say.
    pub async fn by(&self, who: &PublicKey, now: u64) -> u64 {
        self.read(who, now).await.unwrap_or_else(|e| {
            self.failed(&e);
            0
        })
    }

    fn failed(&self, error: &sqlx::Error) {
        if self.failing.first((), std::time::Instant::now()) {
            tracing::warn!(%error, "what people sent in conversations can't be counted, so for now only the files they haven't sent may count against their share");
        }
    }

    async fn read(&self, who: &PublicKey, now: u64) -> Result<u64, sqlx::Error> {
        let period = (now / PERIOD_SECONDS) as i64;
        let (this, last, timed): (i64, i64, i64) = sqlx::query_as(
            "SELECT
                 COALESCE(SUM(megabytes) FILTER (WHERE goes = 0 AND period = $2), 0)::BIGINT,
                 COALESCE(SUM(megabytes) FILTER (WHERE goes = 0 AND period = $2 - 1), 0)::BIGINT,
                 COALESCE(SUM(megabytes) FILTER (WHERE goes > $3), 0)::BIGINT
             FROM sent_sums WHERE mark = $1",
        )
        .bind(crate::allowances::mark(who.as_bytes()))
        .bind(period)
        .bind(now as i64)
        .fetch_one(&self.pool)
        .await?;
        Ok(counted(this as u64, last as u64, now) + timed as u64 * MEGABYTE)
    }

    async fn store(
        &self,
        who: &PublicKey,
        more: i64,
        goes: Option<u64>,
        now: u64,
    ) -> Result<(), sqlx::Error> {
        let mark = crate::allowances::mark(who.as_bytes());
        let this = (now / PERIOD_SECONDS) as i64;
        // What goes by itself is one row, and the rest is taken off this
        // period before the last.
        let rows = match goes {
            Some(goes) => vec![(0, goes as i64)],
            None if more > 0 => vec![(this, 0)],
            None => vec![(this, 0), (this - 1, 0)],
        };
        if more > 0 {
            let (period, goes) = rows[0];
            sqlx::query(
                "INSERT INTO sent_sums (mark, period, goes, megabytes) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (mark, period, goes)
                 DO UPDATE SET megabytes = sent_sums.megabytes + excluded.megabytes",
            )
            .bind(&mark)
            .bind(period)
            .bind(goes)
            .bind(more)
            .execute(&self.pool)
            .await?;
            return Ok(());
        }
        let mut less = -more;
        let mut tx = self.pool.begin().await?;
        for (period, goes) in rows {
            let had: Option<i64> = sqlx::query_scalar(
                "SELECT megabytes FROM sent_sums
                 WHERE mark = $1 AND period = $2 AND goes = $3 FOR UPDATE",
            )
            .bind(&mark)
            .bind(period)
            .bind(goes)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(had) = had else { continue };
            let taken = had.min(less);
            less -= taken;
            let change = if taken == had {
                "DELETE FROM sent_sums
                 WHERE mark = $1 AND period = $2 AND goes = $3 AND megabytes <= $4"
            } else {
                "UPDATE sent_sums SET megabytes = megabytes - $4
                 WHERE mark = $1 AND period = $2 AND goes = $3"
            };
            sqlx::query(change)
                .bind(&mark)
                .bind(period)
                .bind(goes)
                .bind(taken)
                .execute(&mut *tx)
                .await?;
            if less == 0 {
                break;
            }
        }
        tx.commit().await
    }
}

/// Drops the sums that count no more at `now`.
pub async fn expire(pool: &PgPool, now: u64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM sent_sums
         WHERE (goes = 0 AND period < $1) OR (goes > 0 AND goes <= $2)",
    )
    .bind((now / PERIOD_SECONDS) as i64 - 1)
    .bind(now as i64)
    .execute(pool)
    .await?;
    Ok(())
}

/// Until when the files of a message stored at `stored_at`, which goes at
/// `expires_at`, count for whoever sent it, if not as long as other files:
/// never after it went, and up to an eighth of its time sooner, since the
/// sums say no more nearly than that when somebody sent something.
pub fn goes(stored_at: u64, expires_at: Option<i64>) -> Option<u64> {
    const HOUR: u64 = 3600;
    let expires_at = u64::try_from(expires_at?).ok()?;
    let lives = expires_at.saturating_sub(stored_at);
    if lives >= 2 * PERIOD_SECONDS {
        return None;
    }
    let steps = (lives / 8 / HOUR).max(1);
    let step = HOUR << steps.ilog2();
    Some(expires_at / step * step)
}

/// The bytes that two sums of megabytes count for at `now`: the last
/// period's less the further into this one it is.
fn counted(this: u64, last: u64, now: u64) -> u64 {
    let left = PERIOD_SECONDS - now % PERIOD_SECONDS;
    let last = u128::from(last * MEGABYTE) * u128::from(left) / u128::from(PERIOD_SECONDS);
    this * MEGABYTE + last as u64
}

/// `bytes` as whole megabytes, right on average: what is over a whole one
/// counts as one as often as it is large, by the chance number `roll`. Small
/// files then count for what they are, and no sum tells a file's size.
pub fn megabytes(bytes: u64, roll: u64) -> i64 {
    let up = roll % MEGABYTE < bytes % MEGABYTE;
    (bytes / MEGABYTE + u64::from(up)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn megabytes_are_right_on_average() {
        assert_eq!(megabytes(20_000_000, 0), 20);
        assert_eq!(megabytes(20_000_000, 999_999), 20);
        assert_eq!(megabytes(1, 0), 1);
        assert_eq!(megabytes(1, 1), 0);
        // A photo of 100 KB: one in ten, whatever the chance number's size.
        let ups =
            |from: u64| -> i64 { (0..1000).map(|n| megabytes(100_000, from + n * 1000)).sum() };
        assert_eq!(ups(0), 100);
        assert_eq!(ups(7_000_000), 100);
    }

    #[test]
    fn a_file_that_goes_by_itself_counts_for_nearly_as_long_as_it_stays() {
        let day = 24 * 3600;
        let at = 700 * PERIOD_SECONDS + 12_345;
        for lives in [3600, 7200, day, 7 * day, 30 * day, 59 * day] {
            for later in [0, 5000, 100_000] {
                let (stored, over) = (at + later, at + later + lives);
                let goes = goes(stored, Some(over as i64)).unwrap();
                assert!(goes <= over, "{lives} counts longer than it stays");
                let least = lives - (lives / 8).max(3600);
                assert!(goes >= stored + least, "{lives} counts too short");
            }
        }
        assert_eq!(goes(at, None), None);
        assert_eq!(goes(at, Some((at + 365 * day) as i64)), None);
    }

    #[test]
    fn the_last_period_counts_less_each_day() {
        let start = 700 * PERIOD_SECONDS;
        let day = PERIOD_SECONDS / 30;
        assert_eq!(counted(5, 30, start), 35_000_000);
        assert_eq!(counted(5, 30, start + day), 34_000_000);
        assert_eq!(counted(5, 30, start + 29 * day), 6_000_000);
    }
}
