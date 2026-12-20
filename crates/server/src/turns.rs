//! Work for many others (accounts, homes) sent by a few senders at once, so
//! that none of them keeps the rest waiting: each takes its turn, holds few
//! senders, and once slow shares a few with the other slow ones.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::hash::Hash;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tokio::task::JoinSet;

/// Senders at once.
const SENDERS: usize = 20;
/// Of them, kept for the slow, and for the rest: a slow one takes any other
/// that is idle, so what waits for many slow ones still goes.
const FOR_SLOW: usize = 4;
const FOR_QUICK: usize = 4;
/// Senders one of them holds at once.
const EACH: usize = 2;
/// One that took this long to be sent something is slow, until it is sent
/// something sooner or this long has passed.
const SLOW: Duration = Duration::from_secs(2);
const SLOW_FOR: Duration = Duration::from_secs(600);
/// What may wait for one of them, as many devices as one message may wake
/// at one home; more is dropped. Once this much waits for all of them, about
/// 10 MB, only a few for each are taken.
const WAITING_EACH: usize = 10_000;
pub const WAITING: usize = 50_000;
const WAITING_EACH_THEN: usize = 10;
/// What waited this long is dropped: it was a hint for then. Pushing to
/// 5,000 devices whose push service takes over 2 seconds each takes 11
/// minutes.
const STALE: Duration = Duration::from_secs(900);

struct Turns<K, T> {
    waiting: HashMap<K, VecDeque<(Instant, T)>>,
    /// How much waits for all of them.
    queued: usize,
    /// Those something waits for, the next to be served first.
    order: VecDeque<K>,
    /// Senders held by each, and whether they are the slow ones'.
    running: HashMap<K, usize>,
    slow: HashMap<K, Instant>,
    /// Senders held in all: for the quick, for the slow.
    held: [usize; 2],
}

/// Something sent: to whom, whether as to a slow one, since when.
struct Sending<K> {
    to: K,
    slow: bool,
    since: Instant,
}

impl<K: Eq + Hash + Clone, T> Turns<K, T> {
    fn new() -> Self {
        Self {
            waiting: HashMap::new(),
            queued: 0,
            order: VecDeque::new(),
            running: HashMap::new(),
            slow: HashMap::new(),
            held: [0; 2],
        }
    }

    /// Adds `what` for `to`; whether there was room.
    fn add(&mut self, to: K, what: T, now: Instant) -> bool {
        let waiting = self.waiting.entry(to.clone()).or_default();
        if waiting.is_empty() {
            self.order.push_back(to);
        }
        let room = if self.queued >= WAITING {
            WAITING_EACH_THEN
        } else {
            WAITING_EACH
        };
        if waiting.len() >= room {
            return false;
        }
        self.queued += 1;
        waiting.push_back((now, what));
        true
    }

    /// Whether a sender is free for one that is `slow` or not.
    fn free(&self, slow: bool) -> bool {
        let [quick_ones, slow_ones] = self.held;
        let all = quick_ones + slow_ones;
        if slow {
            slow_ones < FOR_SLOW || all < SENDERS - FOR_QUICK
        } else {
            quick_ones < SENDERS - FOR_SLOW && all < SENDERS
        }
    }

    /// The next to be sent something, with at most `most` of what waits.
    fn next(&mut self, most: usize, now: Instant) -> Option<(Sending<K>, Vec<T>)> {
        if !self.free(false) && !self.free(true) {
            return None;
        }
        for _ in 0..self.order.len() {
            let to = self.order.pop_front()?;
            let slow = self
                .slow
                .get(&to)
                .is_some_and(|at| now.saturating_duration_since(*at) < SLOW_FOR);
            if !self.free(slow) || self.running.get(&to).is_some_and(|n| *n >= EACH) {
                self.order.push_back(to);
                continue;
            }
            let Some(waiting) = self.waiting.get_mut(&to) else {
                continue;
            };
            let waited = waiting.len();
            waiting.retain(|(at, _)| now.saturating_duration_since(*at) < STALE);
            let batch: Vec<T> = (0..most)
                .map_while(|_| waiting.pop_front().map(|(_, what)| what))
                .collect();
            self.queued -= waited - waiting.len();
            if waiting.is_empty() {
                self.waiting.remove(&to);
            } else {
                self.order.push_back(to.clone());
            }
            if batch.is_empty() {
                continue;
            }
            self.held[usize::from(slow)] += 1;
            *self.running.entry(to.clone()).or_default() += 1;
            let since = now;
            return Some((Sending { to, slow, since }, batch));
        }
        None
    }

    /// Notes that `sent` ended at `now`.
    fn done(&mut self, sent: Sending<K>, now: Instant) {
        self.held[usize::from(sent.slow)] -= 1;
        if let Some(n) = self.running.get_mut(&sent.to) {
            *n -= 1;
            if *n == 0 {
                self.running.remove(&sent.to);
            }
        }
        if now.saturating_duration_since(sent.since) >= SLOW {
            if self.slow.len() >= 10_000 {
                self.slow
                    .retain(|_, at| now.saturating_duration_since(*at) < SLOW_FOR);
            }
            self.slow.insert(sent.to, now);
        } else {
            self.slow.remove(&sent.to);
        }
    }
}

/// Sends what arrives on `jobs`, each for the one it names, by `send`, at
/// most `most` at once to one, until `jobs` closes. `what` names it in
/// logs.
pub async fn run<K, T, F>(
    mut jobs: mpsc::Receiver<(K, T)>,
    most: usize,
    what: &'static str,
    send: impl Fn(K, Vec<T>) -> F,
) where
    K: Eq + Hash + Clone + Send + 'static,
    T: Send + 'static,
    F: Future<Output = ()> + Send + 'static,
{
    let mut turns = Turns::new();
    let mut sending = JoinSet::new();
    let told = crate::limits::Episodes::default();
    let add = |turns: &mut Turns<K, T>, (to, job): (K, T)| {
        let now = Instant::now();
        if !turns.add(to, job, now) && told.first((), now) {
            tracing::warn!(
                what,
                "too many wait for one destination; more for it are dropped (devices catch up when opened)"
            );
        }
    };
    loop {
        tokio::select! {
            job = jobs.recv() => {
                let Some(job) = job else { return };
                add(&mut turns, job);
                while let Ok(job) = jobs.try_recv() {
                    add(&mut turns, job);
                }
            }
            Some(sent) = sending.join_next() => match sent {
                Ok(sent) => turns.done(sent, Instant::now()),
                Err(e) => tracing::error!(error = %e, what, "a sender stopped"),
            },
        }
        while let Some((to, batch)) = turns.next(most, Instant::now()) {
            let sent = tokio::spawn(send(to.to.clone(), batch));
            sending.spawn(async move {
                if let Err(e) = sent.await {
                    tracing::error!(error = %e, what, "sending failed");
                }
                to
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_ones_never_take_the_senders_of_the_rest() {
        let start = Instant::now();
        let mut turns = Turns::new();
        for who in 0..40 {
            for _ in 0..5 {
                assert!(turns.add(who, (), start));
            }
        }
        // Everyone takes a turn before anyone's second, none holding more
        // than two senders.
        let first: Vec<_> = std::iter::from_fn(|| turns.next(1, start)).collect();
        let who: Vec<i32> = first.iter().map(|(s, _)| s.to).collect();
        assert_eq!(who, (0..16).collect::<Vec<_>>());
        // They all prove slow: those next are served at once, and of the
        // slow only as many as their own senders.
        let later = start + Duration::from_secs(5);
        for (sent, _) in first {
            turns.done(sent, later);
        }
        let next: Vec<_> = std::iter::from_fn(|| turns.next(1, later)).collect();
        assert_eq!(next.iter().filter(|(s, _)| s.to >= 16).count(), 16);
        assert_eq!(next.iter().filter(|(s, _)| s.to < 16).count(), FOR_SLOW);
        // What waited too long isn't sent any more.
        for (sent, _) in next {
            turns.done(sent, later);
        }
        assert!(turns.next(1, start + STALE).is_none());
        assert!(turns.waiting.is_empty());
        assert_eq!(turns.queued, 0);
    }

    /// Where all are slow, they take the idle senders too, and everyone's
    /// push still goes; one that isn't known to be slow is sent its at once.
    #[test]
    fn a_slow_push_service_still_gets_every_push() {
        let start = Instant::now();
        let mut turns = Turns::new();
        for who in 0..5000 {
            assert!(turns.add(who, (), start));
        }
        let (mut now, mut sent) = (start, 0);
        loop {
            let held: Vec<_> = std::iter::from_fn(|| turns.next(1, now)).collect();
            if held.is_empty() {
                break;
            }
            sent += held.len();
            now += Duration::from_millis(2100);
            for (one, _) in held {
                turns.done(one, now);
            }
        }
        assert_eq!(sent, 5000);

        for who in 0..40 {
            turns.slow.insert(who, now);
            turns.add(who, (), now);
        }
        let slow: Vec<_> = std::iter::from_fn(|| turns.next(1, now)).collect();
        assert_eq!(slow.len(), SENDERS - FOR_QUICK);
        turns.add(5000, (), now);
        assert_eq!(turns.next(1, now).map(|(s, _)| s.to), Some(5000));
    }

    /// One message for everyone wakes thousands of devices at one home.
    #[test]
    fn a_home_is_woken_for_everyone_in_a_large_community() {
        let mut turns = Turns::new();
        let now = Instant::now();
        assert!((0..5000).all(|n| turns.add("home", n, now)));
        let mut got = 0;
        while let Some((sent, batch)) = turns.next(100, now) {
            got += batch.len();
            turns.done(sent, now);
        }
        assert_eq!(got, 5000);
    }
}
