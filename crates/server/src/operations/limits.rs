//! Token-bucket rate limits, places held at once, and what is told of them.

use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::community;

/// Buckets a [`Limiter`]'s current generation holds before it turns early,
/// within one refill time (a flood from as many networks). An early turn
/// drops only the older generation's full buckets and carries the rest, so
/// no partly spent limit restarts; memory follows the keys active within
/// the last two refill times.
const KEYS_PER_GENERATION: usize = 65_536;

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

    /// Puts back one token taken at or before `now`, up to the burst.
    fn give_back(&mut self, now: Instant) {
        self.refill(now);
        self.tokens = (self.tokens + 1.0).min(self.burst);
    }

    /// Whether the bucket has refilled to its burst by `now`, the same as
    /// a new one.
    fn is_full(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens + elapsed * self.per_second >= self.burst
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.per_second).min(self.burst);
        self.last = now;
    }
}

/// One bucket per key (a client address, an account).
///
/// Buckets live in two generations. Each take finds its key's bucket in
/// either, moving it to the current one; once a refill time has passed
/// since the last turn, the older generation is dropped and the current
/// one becomes it. A bucket dropped so went untouched for a whole refill
/// time, so it was full, the same as the new bucket its key gets next.
/// Before then, a current generation of `KEYS_PER_GENERATION` keys, and at
/// least as many as the older one, turns early: the older one's full
/// buckets are dropped and the rest carried. That scan is paid for by as
/// many new keys, so takes cost a few hash lookups each on average however
/// many keys are held, though the take that turns early scans the older
/// generation once; memory follows the keys active within the last two
/// refill times.
pub struct Limiter<K> {
    buckets: Mutex<Generations<K>>,
    per_second: f64,
    burst: f64,
    /// How long an untouched bucket takes to fill from empty.
    refill: Duration,
}

struct Generations<K> {
    current: HashMap<K, Bucket>,
    previous: HashMap<K, Bucket>,
    /// When `current` was started; unset until the first take.
    turned: Option<Instant>,
    /// Buckets looked at by early turns, for tests of their cost.
    #[cfg(test)]
    scanned: usize,
}

impl<K: Eq + Hash + Clone> Generations<K> {
    /// Starts a new generation if one is due at `now`, returning the
    /// buckets it drops, to be freed once the lock is let go.
    fn turn(&mut self, now: Instant, refill: Duration) -> Vec<HashMap<K, Bucket>> {
        let since = now.saturating_duration_since(*self.turned.get_or_insert(now));
        if since >= refill {
            self.turned = Some(now);
            let older = std::mem::replace(&mut self.previous, std::mem::take(&mut self.current));
            return if since >= refill.saturating_mul(2) {
                // Idle a whole generation too: what it holds is full as well.
                vec![older, std::mem::take(&mut self.previous)]
            } else {
                vec![older]
            };
        }
        if self.current.len() < KEYS_PER_GENERATION.max(self.previous.len()) {
            return Vec::new();
        }
        // Crowded within one refill time: the older generation may still
        // hold partly spent buckets, which are carried so their limits hold.
        self.turned = Some(now);
        let mut older = std::mem::replace(&mut self.previous, std::mem::take(&mut self.current));
        #[cfg(test)]
        {
            self.scanned += older.len();
        }
        let mut full = HashMap::new();
        for (key, bucket) in older.drain() {
            if bucket.is_full(now) {
                full.insert(key, bucket);
            } else {
                self.previous.insert(key, bucket);
            }
        }
        vec![older, full]
    }

    fn bucket(&mut self, key: &K, new: impl FnOnce() -> Bucket) -> &mut Bucket {
        let Self {
            current, previous, ..
        } = self;
        current
            .entry(key.clone())
            .or_insert_with(|| previous.remove(key).unwrap_or_else(new))
    }

    fn get_mut(&mut self, key: &K) -> Option<&mut Bucket> {
        match self.current.get_mut(key) {
            Some(bucket) => Some(bucket),
            None => self.previous.get_mut(key),
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.current.len() + self.previous.len()
    }
}

impl<K: Eq + Hash + Clone> Limiter<K> {
    pub fn new(per_second: f64, burst: f64) -> Self {
        Self {
            buckets: Mutex::new(Generations {
                current: HashMap::new(),
                previous: HashMap::new(),
                turned: None,
                #[cfg(test)]
                scanned: 0,
            }),
            per_second,
            burst,
            // A rate of 0 never refills: such buckets are dropped only
            // while full. Every limit here refills.
            refill: Duration::try_from_secs_f64(burst / per_second).unwrap_or(Duration::MAX),
        }
    }

    pub fn take(&self, key: &K, now: Instant) -> Result<(), u64> {
        self.take_amount(key, now, 1.0)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.buckets.lock().expect("limiter lock").len()
    }

    #[cfg(test)]
    fn scanned(&self) -> usize {
        self.buckets.lock().expect("limiter lock").scanned
    }

    /// Takes `amount` from `key`'s bucket, as [`Bucket::take_amount`].
    pub fn take_amount(&self, key: &K, now: Instant, amount: f64) -> Result<(), u64> {
        let (dropped, taken) = {
            let mut buckets = self.buckets.lock().expect("limiter lock");
            let dropped = buckets.turn(now, self.refill);
            let taken = buckets
                .bucket(key, || Bucket::new(self.per_second, self.burst))
                .take_amount(now, amount);
            (dropped, taken)
        };
        drop(dropped);
        taken
    }

    /// Takes a token from `key`'s bucket even where it has none: it has that
    /// many fewer later, down to a whole burst.
    pub fn owe(&self, key: &K, now: Instant) {
        self.add(key, now, -1.0);
    }

    /// Puts a token taken from `key`'s bucket back.
    pub fn give_back(&self, key: &K, now: Instant) {
        self.add(key, now, 1.0);
    }

    /// Puts `amount` taken from `key`'s bucket back.
    pub fn give_back_amount(&self, key: &K, now: Instant, amount: f64) {
        self.add(key, now, amount);
    }

    fn add(&self, key: &K, now: Instant, amount: f64) {
        let mut buckets = self.buckets.lock().expect("limiter lock");
        let bucket = buckets.bucket(key, || Bucket::new(self.per_second, self.burst));
        bucket.refill(now);
        bucket.tokens = (bucket.tokens + amount).clamp(-bucket.burst, bucket.burst);
    }

    #[cfg(test)]
    pub fn left(&self, key: &K, now: Instant) -> f64 {
        self.add(key, now, 0.0);
        let mut buckets = self.buckets.lock().expect("limiter lock");
        buckets.get_mut(key).map_or(self.burst, |b| b.tokens)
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

/// Requests per client address: per network (`community::prefix`, an IPv6
/// /64), and per site (`community::site`, a /56) `NETWORKS_PER_SITE` times
/// that. One home or office is commonly given a /56, so by the /64 alone it
/// would have 256 times the limit.
pub struct ClientLimiter {
    by_network: Limiter<String>,
    by_site: Limiter<String>,
}

/// Room for the few homes that some providers put in one /56.
const NETWORKS_PER_SITE: f64 = 4.0;

impl ClientLimiter {
    /// `burst` requests at once from one network, refilled at `per_second`.
    pub fn new(per_second: f64, burst: f64) -> Self {
        Self {
            by_network: Limiter::new(per_second, burst),
            by_site: Limiter::new(per_second * NETWORKS_PER_SITE, burst * NETWORKS_PER_SITE),
        }
    }

    /// Takes one request of `ip`'s network and its site at `now`, or of
    /// neither, as [`Limiter::take`].
    pub fn take(&self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        let site = self.by_site.charge(&community::site(ip), now)?;
        self.by_network.take(&community::prefix(ip), now)?;
        site.keep();
        Ok(())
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

    /// Places held now, for all keys.
    pub fn held(&self) -> usize {
        self.held.lock().expect("places lock").1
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

/// How long after the last refusal a spell of them is over.
const EPISODE_OVER: Duration = Duration::from_secs(3600);

/// Spells of refusals by key, so each is told of once, as it starts: one
/// ends when nothing was refused for an hour.
pub struct Episodes<K>(Mutex<HashMap<K, Instant>>);

impl<K> Default for Episodes<K> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl<K: Eq + Hash> Episodes<K> {
    /// Notes a refusal of `key`'s at `now`; whether it starts a spell.
    pub fn first(&self, key: K, now: Instant) -> bool {
        let over = |at: &Instant| now.saturating_duration_since(*at) >= EPISODE_OVER;
        let mut last = self.0.lock().expect("episodes lock");
        // Only so many are told apart: a flood of keys is one spell.
        if last.len() >= 1000 && !last.contains_key(&key) {
            last.retain(|_, at| !over(at));
            if last.len() >= 1000 {
                return false;
            }
        }
        last.insert(key, now).is_none_or(|at| over(&at))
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
    fn many_keys_cost_little_each_and_memory_stays_bounded() {
        // Every take comes from a new network within one refill time (2
        // minutes), so no bucket is full and none may be forgotten.
        let now = Instant::now();
        let limiter = Limiter::new(10.0 / 60.0, 20.0);
        let keys = 6 * KEYS_PER_GENERATION as u32;
        for key in 0..keys {
            limiter.take(&key, now).unwrap();
        }
        // Early turns look at no more buckets in all than there were new
        // keys, not every bucket at every turn: a few hash lookups a take on
        // average, however many keys are held.
        let scanned = limiter.scanned();
        assert!(
            scanned <= keys as usize,
            "{scanned} buckets looked at for {keys} takes"
        );
        assert_eq!(
            limiter.len(),
            keys as usize,
            "a partly spent bucket was dropped"
        );
        // The newest keys are still counted.
        let last = keys - 1;
        for _ in 1..20 {
            limiter.take(&last, now).unwrap();
        }
        assert_eq!(limiter.take(&last, now), Err(6));
        // Memory follows the keys active within the last two refill times.
        limiter.take(&0, now + Duration::from_secs(241)).unwrap();
        assert_eq!(limiter.len(), 1);
    }

    #[test]
    fn a_spent_bucket_outlasts_a_flood_of_other_keys() {
        // As account.rs `WrongPasswords::by_name`: 100 an hour, 100 at once.
        let now = Instant::now();
        let limiter = Limiter::new(100.0 / 3600.0, 100.0);
        for _ in 0..100 {
            limiter.take(&0u32, now).unwrap();
        }
        for key in 1..=(2 * KEYS_PER_GENERATION as u32) {
            let _ = limiter.take(&key, now);
        }
        assert!(
            limiter.take(&0u32, now).is_err(),
            "a flood of other keys restarted a spent limit"
        );
    }

    #[test]
    fn a_bucket_is_forgotten_only_once_it_would_be_full() {
        // 1 a second, 10 at once: an untouched bucket is full after 10 s.
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);
        let limiter = Limiter::new(1.0, 10.0);
        limiter.take_amount(&"spent", at(0.0), 10.0).unwrap();
        // Other keys' takes over the next 9 seconds, untouched "spent".
        for (n, secs) in [1.0, 5.0, 9.0].into_iter().enumerate() {
            limiter.take(&["a", "b", "c"][n], at(secs)).unwrap();
        }
        // 9 refilled, so 10 are still out of reach.
        assert_eq!(limiter.take_amount(&"spent", at(9.0), 10.0), Err(1));
        // Idle long enough, every bucket is dropped.
        limiter.take(&"d", at(40.0)).unwrap();
        assert_eq!(limiter.len(), 1);
    }

    #[test]
    fn a_spell_of_refusals_is_told_of_once_and_again_after_a_quiet_hour() {
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(60 * minutes);
        let told = Episodes::default();
        assert!(told.first("a", at(0)));
        assert!(told.first("b", at(1)));
        assert!(!told.first("a", at(50)));
        assert!(!told.first("a", at(100)), "still the same spell");
        assert!(told.first("a", at(160)));
    }

    #[test]
    fn a_site_s_many_networks_get_four_networks_worth_and_not_more() {
        let limits = ClientLimiter::new(1.0, 10.0);
        let now = Instant::now();
        let from = |site: u16, network: u16| {
            IpAddr::from([0x2001, 0xdb8, 0, site << 8 | network, 0, 0, 0, 1])
        };
        let mut taken = 0;
        for network in 0..256 {
            for _ in 0..11 {
                taken += u32::from(limits.take(from(1, network), now).is_ok());
            }
        }
        assert_eq!(taken, 40);
        // Another site is its own, and what one network is refused takes
        // nothing from its neighbours in the site.
        let alone = (0..100).filter(|_| limits.take(from(2, 0), now).is_ok());
        assert_eq!(alone.count(), 10);
        let beside = (0..100).filter(|_| limits.take(from(2, 1), now).is_ok());
        assert_eq!(beside.count(), 10);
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
