//! What each key (a person, another server, a group of them) may still take
//! of something, in things and in their bytes.
//!
//! Where a [`crate::limits::Limiter`] counts one amount at one rate, a
//! [`Budget`] keeps what was spent as a share of an [`Allowance`], which the
//! caller names each time: a key may be held to another one later without
//! owing what it spent of the first, and what was stored may be counted
//! again, at the time it was, after a restart. Times are Unix seconds.

use std::collections::HashMap;
use std::hash::Hash;

/// `count` things and `bytes` at once, all back `seconds` after they were
/// spent.
pub struct Allowance {
    pub count: f64,
    pub bytes: f64,
    pub seconds: f64,
}

/// The share below which a spell of refusals is over, and the next one is
/// told of again.
const OVER: f64 = 0.5;

/// What was spent of an allowance, as shares of it.
#[derive(Debug, Default, Clone)]
pub struct Spent {
    count: f64,
    bytes: f64,
    at: u64,
    /// Whether this spell of refusals was told of.
    told: bool,
}

impl Spent {
    fn share(&self) -> f64 {
        self.count.max(self.bytes)
    }

    fn refill(&mut self, of: &Allowance, now: u64) {
        let back = now.saturating_sub(self.at) as f64 / of.seconds;
        self.count = (self.count - back).max(0.0);
        self.bytes = (self.bytes - back).max(0.0);
        self.at = self.at.max(now);
        self.told &= self.share() >= OVER;
    }

    /// The seconds until one more thing of `bytes` fits within the
    /// allowance, if it doesn't at `now`. Spends nothing.
    pub fn wait(&mut self, of: &Allowance, bytes: usize, now: u64) -> Option<u64> {
        self.refill(of, now);
        let with = (self.count + 1.0 / of.count).max(self.bytes + bytes as f64 / of.bytes);
        let over = with - 1.0;
        // Beyond what adding up shares can be off by.
        (over > 1e-9).then(|| (over * of.seconds).ceil() as u64)
    }

    /// Spends one thing of `bytes`, never past the allowance: what was taken
    /// unasked (before there was a limit, or by another process) leaves no
    /// one waiting longer than one whole refill.
    pub fn spend(&mut self, of: &Allowance, bytes: usize, now: u64) {
        self.refill(of, now);
        let sum = |spent: f64, more: f64| (spent + more).min(1.0);
        self.count = sum(self.count, 1.0 / of.count);
        self.bytes = sum(self.bytes, bytes as f64 / of.bytes);
    }

    /// Whether a refusal now is the first of its spell, to be told of.
    pub fn first_refusal(&mut self) -> bool {
        !std::mem::replace(&mut self.told, true)
    }
}

/// What each key spent.
#[derive(Debug)]
pub struct Budget<K> {
    each: HashMap<K, Spent>,
    /// Keys held when the last of those with nothing spent were dropped.
    swept: usize,
}

impl<K> Default for Budget<K> {
    fn default() -> Self {
        Self {
            each: HashMap::new(),
            swept: 0,
        }
    }
}

impl<K: Eq + Hash> Budget<K> {
    /// What `key` spent, nothing for one not seen lately.
    pub fn of(&mut self, key: K, allowance: &Allowance, now: u64) -> &mut Spent {
        if self.each.len() > 2 * self.swept + 64 {
            self.each.retain(|_, spent| {
                spent.refill(allowance, now);
                spent.share() > 0.0
            });
            self.swept = self.each.len();
        }
        self.each.entry(key).or_default()
    }

    /// The keys `of` names an allowance for that spent the largest shares of
    /// it at `now`, at most `count`, the largest first.
    pub fn most<'a>(
        &mut self,
        count: usize,
        now: u64,
        of: impl Fn(&K) -> Option<&'a Allowance>,
    ) -> Vec<&K> {
        let mut spent: Vec<(&K, f64)> = Vec::new();
        for (key, each) in &mut self.each {
            if let Some(allowance) = of(key) {
                each.refill(allowance, now);
                spent.push((key, each.share()));
            }
        }
        spent.sort_by(|(_, a), (_, b)| b.total_cmp(a));
        spent.truncate(count);
        spent.into_iter().map(|(key, _)| key).collect()
    }

    /// `old` goes on as `new`, with what it spent.
    pub fn rename(&mut self, old: &K, new: K) {
        if let Some(spent) = self.each.remove(old) {
            self.each.insert(new, spent);
        }
    }
}
