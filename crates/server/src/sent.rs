//! What each account sent lately in conversations hosted here, so that
//! sending a file doesn't free the share of file space it took
//! ([`crate::shares`]): the stored file no longer says whose it is.
//!
//! Two sums an account, in whole megabytes, in Valkey alone: this period's
//! and the last one's, which counts less each day. They name no file,
//! message or conversation, are never written to the database, a log or a
//! backup, and are gone when Valkey restarts, as they are where there is
//! none. Sending goes on then, bounded by the parts of the media cap.

use std::sync::{Arc, LazyLock};

use moose_core::keys::PublicKey;

use crate::bus::Bus;
use crate::limits::Episodes;
use crate::media::hex;

/// How long a sum is added to; it then counts for as long again, ever less.
pub const PERIOD_SECONDS: u64 = 30 * 24 * 3600;
const MEGABYTE: u64 = 1_000_000;

/// KEYS: this period's sum and the last one's. ARGV: megabytes to add, or
/// below 0 to take off, of this one's first and of neither past nothing;
/// and the seconds until this one no longer counts. Answers with both.
const SUMS_SCRIPT: &str = r"
local more = tonumber(ARGV[1])
if more > 0 then
  redis.call('INCRBY', KEYS[1], more)
  redis.call('EXPIRE', KEYS[1], ARGV[2])
end
local sums = {}
for n, key in ipairs(KEYS) do
  local sum = tonumber(redis.call('GET', key) or 0)
  local less = math.min(sum, math.max(-more, 0))
  if less > 0 then
    more = more + less
    sum = sum - less
    if sum == 0 then redis.call('DEL', key) else redis.call('DECRBY', key, less) end
  end
  sums[n] = sum
end
return sums
";

pub struct Sent {
    bus: Option<Arc<Bus>>,
    /// Failures to count, so that the owner is told once of each spell.
    failing: Episodes<()>,
}

impl Sent {
    pub fn new(bus: Option<Arc<Bus>>) -> Self {
        Self {
            bus,
            failing: Episodes::default(),
        }
    }

    /// Adds `megabytes` to what `who` sent, or takes them off, at `now`
    /// (Unix seconds).
    pub async fn add(&self, who: &PublicKey, megabytes: i64, now: u64) {
        if megabytes != 0 {
            self.sums(who, megabytes, now).await;
        }
    }

    /// The bytes that count as sent by `who` at `now`.
    pub async fn by(&self, who: &PublicKey, now: u64) -> u64 {
        let (this, last) = self.sums(who, 0, now).await;
        counted(this, last, now)
    }

    /// Nothing where there is no Valkey, or this process is cut off from it,
    /// which [`crate::bus`] logs; and nothing where it fails to count, which
    /// is logged here.
    async fn sums(&self, who: &PublicKey, more: i64, now: u64) -> (u64, u64) {
        static SCRIPT: LazyLock<redis::Script> = LazyLock::new(|| redis::Script::new(SUMS_SCRIPT));
        let Some(bus) = self.bus.as_ref().filter(|bus| !bus.cut_off()) else {
            return (0, 0);
        };
        let period = now / PERIOD_SECONDS;
        let who = hex(who.as_bytes());
        let mut call = SCRIPT.prepare_invoke();
        for period in [period, period.saturating_sub(1)] {
            call.key(bus.key(&format!("sent:{period}:{who}")));
        }
        call.arg(more).arg((period + 2) * PERIOD_SECONDS - now);
        bus.run_script(call).await.unwrap_or_else(|error| {
            if self.failing.first((), std::time::Instant::now()) {
                tracing::warn!(%error, "what people sent in conversations can't be counted in Valkey, so for now only the files they haven't sent count against their share");
            }
            Default::default()
        })
    }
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
    fn the_last_period_counts_less_each_day() {
        let start = 700 * PERIOD_SECONDS;
        let day = PERIOD_SECONDS / 30;
        assert_eq!(counted(5, 30, start), 35_000_000);
        assert_eq!(counted(5, 30, start + day), 34_000_000);
        assert_eq!(counted(5, 30, start + 29 * day), 6_000_000);
    }
}
