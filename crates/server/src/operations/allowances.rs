//! Limits on what one member gets in an hour, or in a day, counted in the database, in the
//! transaction that stores what they pay for: a restart, a second process or
//! many requests at once get nobody more. Limits that only keep the process
//! from being busy are in [`crate::limits`], in memory.
//!
//! An allowance holds so much at once and refills evenly over that time. All
//! that is kept of one is when it will be whole again, so nothing here tells
//! what somebody did, or that they did anything longer ago than that. Whose
//! it is stands there as a [`mark`], whose key is in no copy of the database.

use std::sync::OnceLock;

use hmac::{Hmac, Mac as _};
use moose_crypto::keys::PublicKey;
use sqlx::{PgConnection, PgPool};

const HOUR: f64 = 3600.0;
/// The space of an allowance over all spaces together: none has this id.
const EVERYWHERE: i64 = -1;

static KEY: OnceLock<[u8; 32]> = OnceLock::new();

/// Has this process count under `key`, which it keeps beside members' files
/// and every process of the server shares. The first one stays.
pub(crate) fn count_under(key: [u8; 32]) {
    let _ = KEY.set(key);
}

/// How `member` is named where what they used is counted: always the same, and
/// whoever has the database, or a copy of it, can't tell whose it is.
pub fn mark(member: &[u8]) -> Vec<u8> {
    let key = KEY.get_or_init(crate::random_bytes);
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key).expect("any key length");
    mac.update(member);
    mac.finalize().into_bytes().to_vec()
}

/// What an allowance is of. The numbers are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    Texts = 1,
    NewTexts = 2,
    Mentions = 3,
    NewMentions = 4,
    StoredBytes = 5,
    TimedOutBytes = 6,
    Uploads = 7,
    LibraryUploads = 8,
    TokensEnded = 9,
    Joins = 10,
    Downloads = 11,
    Publications = 12,
    LinesEnded = 20,
    LinesEndedByRenewal = 21,
    Talks = 22,
    NewTalks = 23,
    Begun = 24,
    InboxItems = 25,
    Wakes = 26,
    Pins = 27,
    WakesHere = 28,
}

impl What {
    /// Those that take a day to refill.
    const DAILY: [What; 5] = [
        What::Joins,
        What::LinesEnded,
        What::LinesEndedByRenewal,
        What::Begun,
        What::InboxItems,
    ];

    /// How long it takes to refill from empty, seconds.
    fn refill(self) -> f64 {
        if Self::DAILY.contains(&self) {
            24.0 * HOUR
        } else {
            HOUR
        }
    }
}

/// One allowance: of `most` at once, and as much again in [`What::refill`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Allowance {
    what: What,
    space: i64,
    most: f64,
}

/// Seconds until what was asked for can be taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wait(pub(crate) u64);

impl Allowance {
    pub(crate) fn everywhere(what: What, most: f64) -> Self {
        Self {
            what,
            space: EVERYWHERE,
            most,
        }
    }

    pub(crate) fn in_space(what: What, space: u64, most: f64) -> Self {
        Self {
            what,
            space: i64::try_from(space).unwrap_or(i64::MAX),
            most,
        }
    }

    /// Whether `amount` is no more than all of it. What is given out by number
    /// has to ask, as [`Self::take`] gives more than that for the price of all.
    fn holds(&self, amount: f64) -> bool {
        amount <= self.most
    }

    /// How long `amount` takes to come back. More than the allowance holds
    /// counts as all of it.
    fn seconds(&self, amount: f64) -> f64 {
        if self.most > 0.0 {
            (amount.max(0.0) / self.most).min(1.0) * self.what.refill()
        } else {
            self.what.refill()
        }
    }

    /// Takes `amount` of `member`'s, all or nothing, for good once the
    /// transaction of `tx` commits. Refused, nothing is written and the
    /// transaction can go on.
    pub(crate) async fn take(
        &self,
        tx: &mut PgConnection,
        member: &PublicKey,
        amount: f64,
    ) -> Result<Result<(), Wait>, sqlx::Error> {
        let seconds = self.seconds(amount);
        // A thousandth over is no more than many roundings.
        let taken = sqlx::query(
            "INSERT INTO allowances AS a (member, space, what, full_at)
             VALUES ($1, $2, $3, now() + make_interval(secs => $4))
             ON CONFLICT (member, space, what) DO UPDATE
                 SET full_at = greatest(a.full_at, now()) + make_interval(secs => $4)
                 WHERE greatest(a.full_at, now()) + make_interval(secs => $4)
                     <= now() + make_interval(secs => $5)",
        )
        .bind(mark(member.as_bytes()))
        .bind(self.space)
        .bind(self.what as i16)
        .bind(seconds)
        .bind(self.what.refill() + 0.001)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if taken == 1 {
            return Ok(Ok(()));
        }
        let wait: Option<f64> = sqlx::query_scalar(
            "SELECT extract(epoch FROM full_at - now())::float8 + $4 - $5 FROM allowances
             WHERE member = $1 AND space = $2 AND what = $3",
        )
        .bind(mark(member.as_bytes()))
        .bind(self.space)
        .bind(self.what as i16)
        .bind(seconds)
        .bind(self.what.refill())
        .fetch_optional(&mut *tx)
        .await?;
        let wait = wait.unwrap_or(0.0).ceil().max(1.0);
        Ok(Err(Wait(wait as u64)))
    }

    /// As [`Self::take`], for what is given out by number, such as tokens:
    /// never more at once than the allowance holds. Whether it was taken.
    pub(crate) async fn take_within(
        &self,
        tx: &mut PgConnection,
        member: &PublicKey,
        amount: f64,
    ) -> Result<bool, sqlx::Error> {
        Ok(self.holds(amount) && self.take(tx, member, amount).await?.is_ok())
    }

    /// Whether `member` could take `amount` now, without taking it.
    pub(crate) async fn room(
        &self,
        pool: &PgPool,
        member: &PublicKey,
        amount: f64,
    ) -> Result<Result<(), Wait>, sqlx::Error> {
        let wait: Option<f64> = sqlx::query_scalar(
            "SELECT extract(epoch FROM full_at - now())::float8 + $4 - $5 FROM allowances
             WHERE member = $1 AND space = $2 AND what = $3",
        )
        .bind(mark(member.as_bytes()))
        .bind(self.space)
        .bind(self.what as i16)
        .bind(self.seconds(amount))
        .bind(self.what.refill())
        .fetch_optional(pool)
        .await?;
        Ok(match wait {
            Some(wait) if wait > 0.001 => Err(Wait(wait.ceil().max(1.0) as u64)),
            _ => Ok(()),
        })
    }

    /// Puts back `amount` that [`Allowance::take`] took in this transaction.
    pub(crate) async fn give_back(
        &self,
        tx: &mut PgConnection,
        member: &PublicKey,
        amount: f64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE allowances SET full_at = full_at - make_interval(secs => $4)
             WHERE member = $1 AND space = $2 AND what = $3",
        )
        .bind(mark(member.as_bytes()))
        .bind(self.space)
        .bind(self.what as i16)
        .bind(self.seconds(amount))
        .execute(&mut *tx)
        .await?;
        Ok(())
    }
}

/// Forgets allowances that are whole again. One that a clock set ahead says
/// will be whole much later than it can be goes too.
pub(crate) async fn expire(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM allowances
         WHERE full_at <= now() OR full_at > now() + 2 * make_interval(
             secs => CASE WHEN what = ANY($1) THEN $2 ELSE $3 END)",
    )
    .bind(What::DAILY.map(|what| what as i16).to_vec())
    .bind(24.0 * HOUR)
    .bind(HOUR)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_than_an_allowance_holds_is_never_within_it() {
        let five = Allowance::everywhere(What::Publications, 5.0);
        assert!(five.holds(5.0) && !five.holds(6.0));
        // One file may be larger than an hour's allowance, and takes all of it.
        assert!((five.seconds(6.0) - five.seconds(5.0)).abs() < f64::EPSILON);
        assert!(!Allowance::everywhere(What::Publications, 0.0).holds(1.0));
    }
}
