//! Devices that vanished without closing their connection, and the wakes
//! they missed: a phone switched off, out of reach or put to sleep counts as
//! connected until its connection has been silent for `idle_timeout`, and a
//! connected device is not woken (push.rs).
//!
//! What would have woken a device that is connected waits here instead, and
//! its connection is asked for a sign of life: a WebSocket ping, which every
//! browser and library answers by itself, right after the message. Nothing is
//! asked of a device nothing arrived for, so a phone at rest is left alone,
//! and one is asked at most once every `ASK_EVERY`. Then:
//!
//! - It doesn't answer within `Config::answer_within`: it is woken.
//! - It answers, and its app is one that says something after a message
//!   (`Auth.says_got`, from 0.11): only that shows that it has it. If the
//!   connection ends before, the device is woken: at once where it was closed
//!   as idle, as the app sleeps, else unless it is back within as much time
//!   and its app speaks. One closed in good order, with nothing unanswered
//!   and within `SPEAKS_WITHIN` of the message, isn't: its app may have been
//!   closed before it spoke. A proxy in front of this server closes the
//!   connections of the dead and the sleeping like that too.
//! - It answers, and its app is older: it isn't woken, as before 0.11, since
//!   nobody knows whether the message was read.
//!
//! A device that has the conversation open through its home (relay.rs) isn't
//! judged: its connection is the home's. It isn't woken while its home keeps
//! that open, as before 0.11.
//!
//! All of it is in memory, bounded, and gone with the process: nothing stored
//! says who read what when. As before, a device connected to another process
//! than the one that stores a message is woken at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use futures_util::StreamExt;
use moose_crypto::keys::PublicKey;
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::App;
use crate::push::Why;

/// How often what waits is looked through.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// The shortest time between two pings on a connection.
const ASK_EVERY: Duration = Duration::from_secs(2);
/// Devices' conversations with something waiting, in all. Past it nothing
/// more waits, and a device that vanished hears of it when opened.
const MOST: usize = 100_000;
/// How often the log says that no more may wait.
const WARN_EVERY: Duration = Duration::from_secs(60);
/// Kinds of message and channels that wait for one device in one space.
const MOST_PLACES: usize = 16;
/// Devices woken at once.
const WOKEN_AT_ONCE: usize = 16;
/// How long after a message an app that says so has spoken, unless it sleeps.
const SPEAKS_WITHIN: Duration = Duration::from_secs(3);

/// How a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Its device closed it.
    Closed,
    /// Its app said nothing for `idle_timeout`.
    Idle,
    /// Otherwise: it broke off, or this server closed it.
    Broken,
}

/// One device's connection to this process.
pub struct Line {
    number: u64,
    device: PublicKey,
    opened: Instant,
    within: Duration,
    /// Its app says something after each message (`Auth.says_got`).
    says_got: bool,
    state: Mutex<Signs>,
    wanted: Notify,
}

/// A line's signs of life.
struct Signs {
    /// When its app last said something since it signed in.
    heard: Option<Instant>,
    /// The oldest message since then.
    unsaid: Option<Instant>,
    /// All sent until then arrived at the device.
    reached: Option<Instant>,
    /// The newest event that is to be known to have arrived.
    newest: Instant,
    /// When the next ping is due, if one is.
    due: Option<Instant>,
    /// The unanswered ping: its number and when it was sent.
    asked: Option<(u64, Instant)>,
    /// The last one, answered or not.
    last_asked: Option<(u64, Instant)>,
}

impl Line {
    fn new(number: u64, device: PublicKey, within: Duration, says_got: bool) -> Self {
        let now = Instant::now();
        Self {
            number,
            device,
            opened: now,
            within,
            says_got,
            state: Mutex::new(Signs {
                heard: None,
                unsaid: None,
                reached: None,
                newest: now,
                due: None,
                asked: None,
                last_asked: None,
            }),
            wanted: Notify::new(),
        }
    }

    fn signs(&self) -> std::sync::MutexGuard<'_, Signs> {
        self.state.lock().expect("line lock")
    }

    /// Its app said something.
    pub fn heard(&self) {
        let mut signs = self.signs();
        signs.heard = Some(Instant::now());
        signs.unsaid = None;
    }

    /// Asks for a sign of life after what was just sent, or is about to be:
    /// a message stored then.
    fn want(&self, now: Instant, stored: Instant) {
        let mut signs = self.signs();
        signs.unsaid.get_or_insert(stored);
        signs.newest = now;
        if signs.asked.is_none() && signs.due.is_none() {
            signs.due = Some(self.next(&signs, now));
            drop(signs);
            self.wanted.notify_one();
        }
    }

    fn next(&self, signs: &Signs, now: Instant) -> Instant {
        signs
            .last_asked
            .map_or(now, |(_, at)| now.max(at + ASK_EVERY.min(self.within)))
    }

    /// Returns once a ping is due. Safe to cancel.
    pub async fn due(&self) {
        loop {
            let due = self.signs().due;
            match due {
                None => self.wanted.notified().await,
                Some(due) => {
                    tokio::time::sleep_until(due).await;
                    return;
                }
            }
        }
    }

    /// Notes that a ping goes now: what it carries.
    pub fn ask(&self) -> Bytes {
        let mut signs = self.signs();
        let number = signs.last_asked.map_or(1, |(n, _)| n + 1);
        signs.due = None;
        signs.asked = Some((number, Instant::now()));
        signs.last_asked = signs.asked;
        Bytes::copy_from_slice(&number.to_be_bytes())
    }

    /// Whether `answer`, a pong's, is to a ping sent here: a browser sends it
    /// though the page sleeps, so it says nothing of the app.
    pub fn answered(&self, answer: &[u8]) -> bool {
        let mut signs = self.signs();
        let Some((number, at)) = signs.last_asked else {
            return false;
        };
        if answer != number.to_be_bytes() {
            return false;
        }
        signs.asked = None;
        signs.reached = Some(at);
        if signs.newest > at {
            signs.due = Some(self.next(&signs, Instant::now()));
            drop(signs);
            self.wanted.notify_one();
        }
        true
    }

    /// Until when its app had all there was. `end` is how the connection
    /// ended, if it did.
    fn had(&self, end: Option<End>) -> Option<Instant> {
        let now = Instant::now();
        let signs = self.signs();
        let late = signs.unsaid.is_some_and(|at| now > at + SPEAKS_WITHIN);
        if self.says_got && (late || end != Some(End::Closed)) {
            return signs.heard;
        }
        // What came since the last answer, too soon for another ping, counts
        // as arrived.
        let all = end.is_some() && signs.asked.is_none() && signs.due.is_none_or(|due| due > now);
        let arrived = signs.reached.map(|at| if all { now } else { at });
        // An older app that speaks read what came before it signed in.
        let heard = if self.says_got {
            signs.heard
        } else {
            signs.heard.map(|_| self.opened)
        };
        heard.max(arrived)
    }

    /// Whether it left a ping unanswered, or couldn't even be sent one.
    fn is_silent(&self, now: Instant) -> bool {
        let signs = self.signs();
        let since = signs.asked.map(|(_, at)| at).or(signs.due);
        since.is_some_and(|since| now >= since + self.within)
    }

    /// When it last gave a sign of life.
    fn alive(&self) -> Instant {
        self.signs().reached.unwrap_or(self.opened)
    }
}

/// A connection's line while it lasts. Kept until the spaces it opened count
/// as closed, so that a device connected here has one.
pub(crate) struct Held {
    app: Arc<App>,
    line: Arc<Line>,
    pub end: End,
}

impl Held {
    pub fn new(app: &Arc<App>, device: PublicKey, says_got: bool) -> Self {
        let within = app.config.answer_within;
        Self {
            app: app.clone(),
            line: app.missed.open(device, within, says_got),
            end: End::Broken,
        }
    }
}

impl std::ops::Deref for Held {
    type Target = Arc<Line>;

    fn deref(&self) -> &Arc<Line> {
        &self.line
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.app.missed.close(&self.line, self.end);
    }
}

/// What a device is to be woken for in one space: messages of these
/// channels and threads, the newest of each kind stored then.
type Places = Vec<(Instant, u64, u64, Why)>;

/// Leaves out what came until `then`; whether anything is left.
fn left_after(places: &mut Places, then: Instant) -> bool {
    places.retain(|(at, ..)| *at > then);
    !places.is_empty()
}

fn join(places: &mut Places, more: Places) {
    for new in more {
        places
            .retain(|(_, channel, thread, why)| (*channel, *thread, *why) != (new.1, new.2, new.3));
        places.push(new);
    }
    // The oldest first.
    let over = places.len().saturating_sub(MOST_PLACES);
    places.drain(..over);
}

struct Waiting {
    places: Places,
    /// The device had all that came until then.
    since: Instant,
    /// When it is looked at next.
    due: Instant,
}

/// What a device missed in one space.
#[derive(Debug)]
pub(crate) struct Miss {
    pub space: u64,
    pub device: PublicKey,
    pub places: Places,
    pub since: Instant,
}

#[derive(Default)]
struct Inner {
    opened: u64,
    lines: HashMap<PublicKey, Vec<Arc<Line>>>,
    waiting: HashMap<PublicKey, HashMap<u64, Waiting>>,
    /// Of all devices in `waiting`.
    count: usize,
    warned: Option<Instant>,
}

impl Inner {
    fn add(&mut self, space: u64, device: &PublicKey, new: Waiting) {
        let known = self.waiting.get_mut(device).and_then(|w| w.get_mut(&space));
        if let Some(waiting) = known {
            join(&mut waiting.places, new.places);
            waiting.due = waiting.due.min(new.due);
            return;
        }
        if self.count >= MOST {
            let now = Instant::now();
            if self.warned.is_none_or(|at| now >= at + WARN_EVERY) {
                self.warned = Some(now);
                tracing::warn!(
                    most = MOST,
                    "as many messages as may wait for a sign that a device took them; for one more, a device that vanished isn't woken (it catches up when opened)"
                );
            }
            return;
        }
        self.count += 1;
        self.waiting.entry(*device).or_default().insert(space, new);
    }

    /// Goes through what waits for `device`; what `keep` refuses waits no
    /// longer.
    fn keep(&mut self, device: &PublicKey, mut keep: impl FnMut(u64, &mut Waiting) -> bool) {
        let Some(spaces) = self.waiting.get_mut(device) else {
            return;
        };
        let before = spaces.len();
        spaces.retain(|space, waiting| keep(*space, waiting));
        let after = spaces.len();
        if after == 0 {
            self.waiting.remove(device);
        }
        self.count -= before - after;
    }
}

/// The connections of this process, and what waits for a sign from them.
#[derive(Default)]
pub struct Missed(Mutex<Inner>);

impl Missed {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().expect("missed lock")
    }

    fn open(&self, device: PublicKey, within: Duration, says_got: bool) -> Arc<Line> {
        let mut inner = self.inner();
        inner.opened += 1;
        let number = inner.opened;
        let line = Arc::new(Line::new(number, device, within, says_got));
        // It may vanish before its app reads what waits.
        let waiting = inner.waiting.get(&device).into_iter().flatten();
        if let Some(since) = waiting.map(|(_, waiting)| waiting.since).min() {
            line.want(line.opened, since);
        }
        inner.lines.entry(device).or_default().push(line.clone());
        line
    }

    fn close(&self, line: &Line, end: End) {
        let now = Instant::now();
        let mut inner = self.inner();
        if let Some(lines) = inner.lines.get_mut(&line.device) {
            lines.retain(|l| l.number != line.number);
            if lines.is_empty() {
                inner.lines.remove(&line.device);
            }
        }
        let had = line.had(Some(end));
        inner.keep(&line.device, |_, waiting| {
            // It may be on its way back.
            waiting.due = match end {
                End::Idle => now,
                End::Closed | End::Broken => now + line.within,
            };
            let Some(had) = had else { return true };
            waiting.since = waiting.since.max(had);
            left_after(&mut waiting.places, had)
        });
    }

    /// Notes that `device`, connected, is to be woken in `space` for a
    /// message of `thread` in `channel` unless it shows that it has it.
    pub(crate) fn waits(
        &self,
        space: u64,
        device: &PublicKey,
        channel: u64,
        thread: u64,
        why: Why,
    ) {
        let now = Instant::now();
        let mut inner = self.inner();
        let lines = inner.lines.get(device).cloned().unwrap_or_default();
        // Its stream through its home is just ending.
        let Some(alive) = lines.iter().map(|l| l.alive()).max() else {
            return;
        };
        for line in &lines {
            line.want(now, now);
        }
        // Where each has a ping unanswered already, no other is waited for.
        let silent = lines.iter().all(|l| l.is_silent(now));
        let due = if silent { now } else { now + lines[0].within };
        let waiting = Waiting {
            places: vec![(now, channel, thread, why)],
            since: alive,
            due,
        };
        inner.add(space, device, waiting);
    }

    /// Notes that `device`'s app opened `space` through its home: it reads
    /// there what it missed.
    pub(crate) fn back(&self, space: u64, device: &PublicKey) {
        self.inner().keep(device, |at, _| at != space);
    }

    /// Has a wake that may not go yet wait until `due`.
    fn again(&self, miss: Miss, due: Instant) {
        let waiting = Waiting {
            places: miss.places,
            since: miss.since,
            due,
        };
        self.inner().add(miss.space, &miss.device, waiting);
    }

    /// Who missed what, as far as can be told by `now`: it waits no longer.
    fn look(&self, now: Instant) -> Vec<Miss> {
        let mut inner = self.inner();
        let mut found = Vec::new();
        let devices: Vec<PublicKey> = inner
            .waiting
            .iter()
            .filter(|(_, spaces)| spaces.values().any(|w| w.due <= now))
            .map(|(device, _)| *device)
            .collect();
        for device in devices {
            let lines = inner.lines.get(&device).cloned().unwrap_or_default();
            let had = lines.iter().filter_map(|l| l.had(None)).max();
            let answers = lines.iter().any(|l| !l.is_silent(now));
            inner.keep(&device, |space, waiting| {
                if waiting.due > now {
                    return true;
                }
                if had.is_some_and(|had| !left_after(&mut waiting.places, had)) {
                    return false;
                }
                if answers {
                    waiting.due = now + LOOK_EVERY;
                    return true;
                }
                found.push(Miss {
                    space,
                    device,
                    places: waiting.places.clone(),
                    since: had.map_or(waiting.since, |had| had.max(waiting.since)),
                });
                false
            });
        }
        found
    }
}

/// Wakes the devices found to have missed something, until the server stops.
pub async fn run(app: Arc<App>) {
    let mut tick = tokio::time::interval(LOOK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let found = app.missed.look(Instant::now());
        if found.is_empty() {
            continue;
        }
        // Off the beat, which may take longer.
        tokio::spawn(wake_all(app.clone(), found));
    }
}

async fn wake_all(app: Arc<App>, missed: Vec<Miss>) {
    futures_util::stream::iter(missed)
        .for_each_concurrent(WOKEN_AT_ONCE, |miss| wake(&app, miss))
        .await;
}

async fn wake(app: &App, miss: Miss) {
    let since = miss.since.into_std();
    let wait = crate::push::wake_missed(app, miss.space, &miss.device, &miss.places, since).await;
    if let Some(until) = wait {
        app.missed.again(miss, until.into());
    }
}

#[cfg(test)]
mod tests {
    use moose_crypto::keys::SigningKey;

    use super::*;

    fn device() -> PublicKey {
        SigningKey::generate().public()
    }

    #[test]
    fn what_waits_is_bounded_and_counted() {
        let missed = Missed::default();
        let first = device();
        let line = missed.open(first, Duration::ZERO, true);
        for channel in 0..100 {
            missed.waits(1, &first, channel, 0, Why::Direct);
        }
        let found = missed.look(Instant::now());
        let [Miss { places, .. }] = found.as_slice() else {
            panic!("one wake expected: {found:?}");
        };
        assert_eq!(places.len(), MOST_PLACES);
        assert_eq!(places.last().unwrap().1, 99, "the newest are kept");
        assert_eq!(missed.inner().count, 0);
        // Many conversations of one device, as no key need be made for each.
        for space in 0..MOST as u64 + 10 {
            missed.waits(space, &first, 1, 0, Why::Direct);
        }
        assert_eq!(missed.inner().count, MOST);
        // Closed for it, as it answered nothing.
        missed.close(&line, End::Closed);
        assert_eq!(missed.look(Instant::now()).len(), MOST);
        let inner = missed.inner();
        assert!(inner.count == 0 && inner.waiting.is_empty() && inner.lines.is_empty());
    }

    /// Asked at most once every `ASK_EVERY`, and again for what came meanwhile.
    #[tokio::test(start_paused = true)]
    async fn a_line_is_asked_seldom_and_only_after_something_was_sent() {
        let line = Line::new(1, device(), Duration::from_secs(15), true);
        let asked = async |seconds| {
            let due = tokio::time::timeout(Duration::from_secs(seconds), line.due());
            due.await.is_ok()
        };
        assert!(!asked(3600).await, "asked though nothing was sent");
        line.want(Instant::now(), Instant::now());
        assert!(asked(0).await);
        let ping = line.ask();
        tokio::time::advance(Duration::from_secs(1)).await;
        line.want(Instant::now(), Instant::now());
        assert!(!line.answered(b"another's"));
        assert!(line.answered(&ping));
        tokio::time::advance(Duration::from_millis(500)).await;
        assert!(!asked(0).await, "asked again too soon");
        assert!(asked(1).await, "not asked for the second message");
        line.ask();
        tokio::time::advance(Duration::from_secs(14)).await;
        assert!(!line.is_silent(Instant::now()));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(line.is_silent(Instant::now()));
    }
}
