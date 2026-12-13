//! Token-bucket rate limits.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Mutex;
use std::time::Instant;

/// Allows `burst` requests at once, refilled at `per_second`.
#[derive(Debug, Clone)]
pub struct Bucket {
    tokens: f64,
    last: Instant,
    per_second: f64,
    burst: f64,
}

impl Bucket {
    pub fn new(per_second: f64, burst: f64) -> Self {
        Self {
            tokens: burst,
            last: Instant::now(),
            per_second,
            burst,
        }
    }

    /// Takes one token at `now`. On refusal, returns how long until one is
    /// available, in whole seconds rounded up.
    pub fn take(&mut self, now: Instant) -> Result<(), u64> {
        self.take_amount(now, 1.0)
    }

    /// Takes `amount` tokens at `now` (at most the burst). On refusal,
    /// takes none and returns how long until that many are available, in
    /// whole seconds rounded up.
    pub fn take_amount(&mut self, now: Instant, amount: f64) -> Result<(), u64> {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.per_second).min(self.burst);
        self.last = now;
        let amount = amount.min(self.burst);
        if self.tokens >= amount {
            self.tokens -= amount;
            Ok(())
        } else {
            Err(((amount - self.tokens) / self.per_second).ceil() as u64)
        }
    }

    fn is_full(&self, now: Instant) -> bool {
        self.tokens + now.saturating_duration_since(self.last).as_secs_f64() * self.per_second
            >= self.burst
    }
}

/// One bucket per key (a client address, an account).
pub struct Limiter<K> {
    buckets: Mutex<HashMap<K, Bucket>>,
    per_second: f64,
    burst: f64,
}

impl<K: Eq + Hash + Clone> Limiter<K> {
    pub fn new(per_second: f64, burst: f64) -> Self {
        Self {
            buckets: Mutex::new(HashMap::new()),
            per_second,
            burst,
        }
    }

    pub fn take(&self, key: &K, now: Instant) -> Result<(), u64> {
        self.take_amount(key, now, 1.0)
    }

    /// Takes `amount` from `key`'s bucket, as [`Bucket::take_amount`].
    pub fn take_amount(&self, key: &K, now: Instant, amount: f64) -> Result<(), u64> {
        let mut buckets = self.buckets.lock().expect("limiter lock");
        // Forget full buckets now and then, so memory follows active keys.
        if buckets.len() > 10_000 {
            buckets.retain(|_, b| !b.is_full(now));
        }
        buckets
            .entry(key.clone())
            .or_insert_with(|| Bucket::new(self.per_second, self.burst))
            .take_amount(now, amount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_bucket_allows_its_burst_then_refills_at_its_rate() {
        let start = Instant::now();
        let mut bucket = Bucket::new(1.0, 3.0);
        for _ in 0..3 {
            bucket.take(start).unwrap();
        }
        assert_eq!(bucket.take(start), Err(1));
        assert_eq!(bucket.take(start + Duration::from_millis(500)), Err(1));
        bucket.take(start + Duration::from_millis(1000)).unwrap();
    }

    #[test]
    fn an_amount_is_taken_whole_or_not_at_all() {
        let start = Instant::now();
        let mut bucket = Bucket::new(10.0, 100.0);
        bucket.take_amount(start, 60.0).unwrap();
        assert_eq!(bucket.take_amount(start, 50.0), Err(1));
        bucket.take_amount(start, 40.0).unwrap();
        assert_eq!(bucket.take_amount(start, 1.0), Err(1));
    }

    #[test]
    fn keys_have_separate_buckets() {
        let now = Instant::now();
        let limiter = Limiter::new(1.0 / 60.0, 1.0);
        limiter.take(&"a", now).unwrap();
        assert_eq!(limiter.take(&"a", now), Err(60));
        limiter.take(&"b", now).unwrap();
    }
}
