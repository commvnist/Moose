//! Token-bucket rate limits.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};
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
        self.refill(now);
        let amount = amount.min(self.burst);
        if self.tokens >= amount {
            self.tokens -= amount;
            Ok(())
        } else {
            Err(((amount - self.tokens) / self.per_second).ceil() as u64)
        }
    }

    /// Whether a token is there at `now`, taking none; on refusal, as
    /// [`Bucket::take`].
    pub fn ready(&mut self, now: Instant) -> Result<(), u64> {
        self.refill(now);
        if self.tokens >= 1.0 {
            Ok(())
        } else {
            Err(((1.0 - self.tokens) / self.per_second).ceil() as u64)
        }
    }

    /// Puts back one token taken at or before `now`, up to the burst.
    fn give_back(&mut self, now: Instant) {
        self.refill(now);
        self.tokens = (self.tokens + 1.0).min(self.burst);
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.per_second).min(self.burst);
        self.last = now;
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

    /// Whether `key`'s bucket has a token, taking none, as
    /// [`Bucket::ready`]: for limits charged only once a request turns out
    /// to count.
    pub fn ready(&self, key: &K, now: Instant) -> Result<(), u64> {
        let mut buckets = self.buckets.lock().expect("limiter lock");
        match buckets.get_mut(key) {
            Some(bucket) => bucket.ready(now),
            None => Ok(()),
        }
    }

    /// Takes a token from `key`'s bucket, as [`Limiter::take`], to be
    /// put back unless the returned charge is kept: for limits that count
    /// only requests that turn out to count, checked and spent at once so
    /// requests made together can't all pass one check.
    pub fn charge(&self, key: &K, now: Instant) -> Result<Charge<'_, K>, u64> {
        self.take(key, now)?;
        Ok(Charge {
            limiter: self,
            key: Some(key.clone()),
        })
    }
}

/// One token taken from a [`Limiter`] before the work it limits, put
/// back when dropped unless kept: so checking and spending are one step,
/// and work that turns out not to count costs nothing.
pub struct Charge<'a, K: Eq + Hash + Clone> {
    limiter: &'a Limiter<K>,
    key: Option<K>,
}

impl<K: Eq + Hash + Clone> Charge<'_, K> {
    /// Spends the token for good.
    pub fn keep(mut self) {
        self.key = None;
    }
}

impl<K: Eq + Hash + Clone> Drop for Charge<'_, K> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let now = Instant::now();
            let mut buckets = self.limiter.buckets.lock().expect("limiter lock");
            if let Some(bucket) = buckets.get_mut(&key) {
                bucket.give_back(now);
            }
        }
    }
}

/// Things held at once (connections, waiters): at most `each` per key and
/// `total` in all, each given back when its [`Place`] drops.
pub struct Places<K: Eq + Hash> {
    held: Mutex<(HashMap<K, usize>, usize)>,
    each: usize,
    total: usize,
}

impl<K: Eq + Hash + Clone> Places<K> {
    pub fn new(each: usize, total: usize) -> Arc<Self> {
        Arc::new(Self {
            held: Mutex::new((HashMap::new(), 0)),
            each,
            total,
        })
    }

    /// Takes a place for `key`, unless it holds `each` or all `total` are
    /// held.
    pub fn take(self: &Arc<Self>, key: K) -> Option<Place<K>> {
        let mut held = self.held.lock().expect("places lock");
        let (by_key, all) = &mut *held;
        if *all >= self.total {
            return None;
        }
        let count = by_key.entry(key.clone()).or_insert(0);
        if *count >= self.each {
            return None;
        }
        *count += 1;
        *all += 1;
        Some(Place {
            places: self.clone(),
            key,
        })
    }
}

/// One place taken from [`Places`].
pub struct Place<K: Eq + Hash> {
    places: Arc<Places<K>>,
    key: K,
}

impl<K: Eq + Hash> Drop for Place<K> {
    fn drop(&mut self) {
        let mut held = self.places.held.lock().expect("places lock");
        let (by_key, all) = &mut *held;
        *all -= 1;
        if let Some(count) = by_key.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                by_key.remove(&self.key);
            }
        }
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
    fn a_charge_is_given_back_unless_kept() {
        let now = Instant::now();
        let limiter = Limiter::new(1.0 / 60.0, 1.0);
        drop(limiter.charge(&"a", now).unwrap());
        limiter.charge(&"a", now).unwrap().keep();
        assert!(limiter.charge(&"a", now).is_err());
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
