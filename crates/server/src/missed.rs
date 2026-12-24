//! Devices that vanished without closing their connection, and the wakes
//! they missed: a phone switched off, out of reach or put to sleep counts as
//! connected until its connection has been silent for `idle_timeout`, and a
//! connected device is not woken (push.rs).
//!
//! What would have woken a device that is connected waits here instead, and
//! its connection is asked for a sign of life: a WebSocket ping, which every
//! browser and library answers by itself, right after the message. Nothing is
//! asked of a device nothing arrived for, so a phone at rest is left alone,
//! and one is asked at most once every `Config::answer_within`. Then:
//!
//! - It answers, and its app says something afterwards, as each does within
//!   a minute: it has the message.
//! - It answers, and the app stays silent until the connection is closed as
//!   idle: the network is there and the app sleeps. It is woken then.
//! - It doesn't answer in time, or the connection breaks off unanswered and
//!   the device isn't back in as much time again: it is woken.
//! - It closes the connection itself, or connects again: it isn't woken.
//!
//! A conversation relayed through the device's home (relay.rs) has its
//! message at the hub and its connection at the home. So the home asks, and
//! tells the hub (`POST /v1/peer/spaces/{space}/unheard`), which knows what
//! the device missed and what it wants to be woken for. A home that never
//! tells, one from before 0.11, leaves things as they were.
//!
//! All of it is in memory, bounded, and gone with the process: nothing stored
//! says who read what when. As before, a device connected to another process
//! than the one that stores a message is woken at once.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use futures_util::StreamExt;
use moose_core::address::Host;
use moose_core::keys::PublicKey;
use moose_proto::Message;
use moose_proto::v1 as pb;
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::account::Failure;
use crate::push::Why;
use crate::{App, gateway, peer};

/// How often what waits is looked through.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// Devices' conversations with something waiting, in all. Past it nothing
/// more waits, and a device that vanished hears of it when opened.
const MOST: usize = 50_000;
/// Kinds of message and channels that wait for one device in one space.
const MOST_PLACES: usize = 16;
/// How long the hub waits for a home to tell it that a device didn't answer:
/// longer than a home keeps a silent connection, and asks it.
const HOME_TELLS_WITHIN: Duration = Duration::from_secs(180);
/// How much earlier than a home says a message may have been stored: on its
/// way there.
const ON_ITS_WAY: Duration = Duration::from_secs(5);
/// Hubs told, and devices woken, at once.
const TOLD_AT_ONCE: usize = 16;
const TELL_TIMEOUT: Duration = Duration::from_secs(5);
/// The most of an answer that is read, which says nothing.
const ANSWER_BYTES: usize = 1024;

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
    identity: PublicKey,
    device: PublicKey,
    opened: Instant,
    within: Duration,
    state: Mutex<Signs>,
    wanted: Notify,
}

/// A line's signs of life.
struct Signs {
    /// When its app last said something.
    heard: Instant,
    /// All sent until then arrived at the device.
    reached: Instant,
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
    fn new(number: u64, identity: PublicKey, device: PublicKey, within: Duration) -> Self {
        let now = Instant::now();
        Self {
            number,
            identity,
            device,
            opened: now,
            within,
            state: Mutex::new(Signs {
                heard: now,
                reached: now,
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
        self.signs().heard = Instant::now();
    }

    /// Asks for a sign of life after what was just sent, or is about to be.
    fn want(&self, now: Instant) {
        let mut signs = self.signs();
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
            .map_or(now, |(_, at)| now.max(at + self.within))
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
        signs.reached = at;
        if signs.newest > at {
            signs.due = Some(self.next(&signs, Instant::now()));
            drop(signs);
            self.wanted.notify_one();
        }
        true
    }

    /// Whether it left a ping unanswered, or couldn't even be sent one.
    fn is_silent(&self, now: Instant) -> bool {
        let signs = self.signs();
        let since = signs.asked.map(|(_, at)| at).or(signs.due);
        since.is_some_and(|since| now >= since + self.within)
    }

    fn reached(&self) -> Instant {
        self.signs().reached
    }

    /// Until when its app had all that was sent.
    fn had(&self) -> Instant {
        let signs = self.signs();
        signs.reached.min(signs.heard).max(self.opened)
    }
}

/// A connection's line while it lasts. Kept until the spaces it opened count
/// as closed, so that nothing is taken for relayed meanwhile.
pub(crate) struct Held {
    app: Arc<App>,
    line: Arc<Line>,
    pub end: End,
}

impl Held {
    pub fn new(app: &Arc<App>, identity: PublicKey, device: PublicKey) -> Self {
        Self {
            app: app.clone(),
            line: app.missed.open(identity, device, app.config.answer_within),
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

/// What waits for a device in one space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum What {
    /// It is to be woken for messages of these channels, the newest of each
    /// kind stored then.
    Wake(Vec<(Instant, u64, Why)>),
    /// The space's hub, which has it under this number, is to be told. The
    /// newest message was passed on then.
    Tell(Instant, PublicKey, Host, u64),
}

impl What {
    /// Leaves out what came until `then`; whether anything is left.
    fn left_after(&mut self, then: Instant) -> bool {
        match self {
            What::Wake(places) => {
                places.retain(|(at, ..)| *at > then);
                !places.is_empty()
            }
            What::Tell(newest, ..) => *newest > then,
        }
    }

    fn join(&mut self, more: What) {
        match (self, more) {
            (What::Wake(places), What::Wake(more)) => {
                for new in more {
                    places.retain(|(_, channel, why)| (*channel, *why) != (new.1, new.2));
                    places.push(new);
                }
                // The oldest first.
                let over = places.len().saturating_sub(MOST_PLACES);
                places.drain(..over);
            }
            (what, more) => *what = more,
        }
    }
}

struct Waiting {
    what: What,
    /// The device had all that came until then.
    since: Instant,
    /// When it is looked at next.
    due: Instant,
    /// The device's connection is at its home, which tells.
    relayed: bool,
}

/// What a device missed in one space.
#[derive(Debug)]
pub(crate) struct Miss {
    pub space: u64,
    pub device: PublicKey,
    pub what: What,
    pub since: Instant,
}

#[derive(Default)]
struct Inner {
    opened: u64,
    lines: HashMap<PublicKey, Vec<Arc<Line>>>,
    waiting: HashMap<PublicKey, HashMap<u64, Waiting>>,
    /// Of all devices in `waiting`.
    count: usize,
}

impl Inner {
    fn add(&mut self, space: u64, device: &PublicKey, new: Waiting) {
        let known = self.waiting.get_mut(device).and_then(|w| w.get_mut(&space));
        if let Some(waiting) = known {
            waiting.what.join(new.what);
            waiting.relayed &= new.relayed;
            waiting.due = if waiting.relayed {
                new.due
            } else {
                waiting.due.min(new.due)
            };
        } else if self.count < MOST {
            self.count += 1;
            self.waiting.entry(*device).or_default().insert(space, new);
        }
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

    fn open(&self, identity: PublicKey, device: PublicKey, within: Duration) -> Arc<Line> {
        let mut inner = self.inner();
        inner.opened += 1;
        let line = Arc::new(Line::new(inner.opened, identity, device, within));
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
        inner.keep(&line.device, |_, waiting| {
            if waiting.relayed {
                return true;
            }
            let (had, due) = match end {
                End::Closed => return false,
                End::Idle => (line.had(), now),
                // It may be on its way back.
                End::Broken => (line.reached(), now + line.within),
            };
            waiting.since = waiting.since.max(had);
            waiting.due = due;
            waiting.what.left_after(had)
        });
    }

    /// Notes that `device`, connected, is to be woken in `space` for a
    /// message of `channel` unless it shows that it has it.
    pub(crate) fn waits(&self, space: u64, device: &PublicKey, channel: u64, why: Why) {
        let now = Instant::now();
        let mut inner = self.inner();
        let lines = inner.lines.get(device).cloned().unwrap_or_default();
        for line in &lines {
            line.want(now);
        }
        let reached = lines.iter().map(|l| l.reached()).max();
        let due = match lines.first() {
            None => now + HOME_TELLS_WITHIN,
            // A ping is unanswered already.
            Some(_) if lines.iter().all(|l| l.is_silent(now)) => now,
            Some(line) => now + line.within,
        };
        let waiting = Waiting {
            what: What::Wake(vec![(now, channel, why)]),
            since: reached.unwrap_or(now),
            due,
            relayed: lines.is_empty(),
        };
        inner.add(space, device, waiting);
    }

    /// Notes that a message of replica `space`, which `hub` hosts as
    /// `hub_space`, was passed on over `line`.
    pub(crate) fn passed(&self, line: &Line, space: u64, hub: Host, hub_space: u64) {
        let now = Instant::now();
        let mut inner = self.inner();
        // An older one of the device's that is dead shows nothing unasked.
        for line in inner.lines.get(&line.device).into_iter().flatten() {
            line.want(now);
        }
        let waiting = Waiting {
            what: What::Tell(now, line.identity, hub, hub_space),
            since: line.reached(),
            due: now + line.within,
            relayed: false,
        };
        inner.add(space, &line.device, waiting);
    }

    /// Notes that `device` opened `space` anew through its home: it reads
    /// there what it missed.
    pub(crate) fn back(&self, space: u64, device: &PublicKey) {
        self.inner().keep(device, |at, _| at != space);
    }

    /// What waits for `device` in `space` of what came after `since`, as its
    /// home says that it didn't answer.
    fn unheard(&self, space: u64, device: &PublicKey, since: Instant) -> Option<Miss> {
        let mut found = None;
        self.inner().keep(device, |at, waiting| {
            if at != space || !waiting.relayed {
                return true;
            }
            if waiting.what.left_after(since) {
                let what = waiting.what.clone();
                found = Some(Miss {
                    space,
                    device: *device,
                    what,
                    since,
                });
            }
            false
        });
        found
    }

    /// Has a wake that may not go yet wait until `due`.
    fn again(&self, miss: Miss, due: Instant) {
        let waiting = Waiting {
            what: miss.what,
            since: miss.since,
            due,
            relayed: false,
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
            let had = lines.iter().map(|l| l.had()).max();
            let reached = lines.iter().map(|l| l.reached()).max();
            let answers = lines.iter().any(|l| !l.is_silent(now));
            inner.keep(&device, |space, waiting| {
                if waiting.due > now {
                    return true;
                }
                if waiting.relayed || had.is_some_and(|had| !waiting.what.left_after(had)) {
                    return false;
                }
                // What arrived is missed only if the app turns out asleep.
                let mut what = waiting.what.clone();
                let arrived = reached.is_some_and(|reached| !what.left_after(reached));
                if answers || arrived {
                    waiting.due = now + LOOK_EVERY;
                    return true;
                }
                found.push(Miss {
                    space,
                    device,
                    what,
                    since: reached.map_or(waiting.since, |r| r.max(waiting.since)),
                });
                false
            });
        }
        found
    }
}

/// Wakes, or tells their hubs of, the devices found to have missed
/// something, until the server stops.
pub async fn run(app: Arc<App>) {
    let mut tick = tokio::time::interval(LOOK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let found = app.missed.look(Instant::now());
        if found.is_empty() {
            continue;
        }
        let app = app.clone();
        // Off the beat: a hub may take long to answer.
        tokio::spawn(async move {
            futures_util::stream::iter(found)
                .for_each_concurrent(TOLD_AT_ONCE, |miss| settle(&app, miss))
                .await;
        });
    }
}

async fn settle(app: &App, miss: Miss) {
    match &miss.what {
        What::Wake(places) => {
            let since = miss.since.into_std();
            let wait = crate::push::wake_missed(app, miss.space, &miss.device, places, since).await;
            if let Some(until) = wait {
                app.missed.again(miss, until.into());
            }
        }
        What::Tell(_, identity, hub, hub_space) => {
            let body = pb::PeerUnheard {
                identity: identity.as_bytes().to_vec(),
                device: miss.device.as_bytes().to_vec(),
                milliseconds: miss.since.elapsed().as_millis() as u64,
            }
            .encode_to_vec();
            let path = format!("/v1/peer/spaces/{hub_space}/unheard");
            let now = gateway::now_seconds();
            let signature = peer::sign(app, hub, "POST", &path, &body, now);
            let give = crate::doors::Give::IfTold;
            let told = app
                .peers
                .post(
                    hub,
                    &path,
                    (&signature, give),
                    body,
                    TELL_TIMEOUT,
                    ANSWER_BYTES,
                )
                .await;
            // A hub from before 0.11 knows no such path.
            if let Err(e) = told {
                tracing::debug!(error = %e, %hub, "a hub couldn't be told of a device that doesn't answer");
            }
        }
    }
}

/// `POST /v1/peer/spaces/{space}/unheard`: the home of a member's device
/// passed something of the conversation on to it and had no sign of life
/// since. The device is woken for what it missed.
pub async fn unheard(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    uri: axum::http::Uri,
    body: Bytes,
) -> Result<Response, Failure> {
    let ip = gateway::client_ip(app.config.behind_proxy, addr, &headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let home = peer::authenticate(&app, ip, "POST", path, &headers, &body).await?;
    let unread = || Failure::bad_request("That couldn't be read.");
    let said = pb::PeerUnheard::decode(body).map_err(|_| unread())?;
    let identity = PublicKey::from_bytes(&said.identity).map_err(|_| unread())?;
    let device = PublicKey::from_bytes(&said.device).map_err(|_| unread())?;
    // Of its own members alone, whose devices it wakes anyway.
    let conversation = match space {
        0 => None,
        _ => app.spaces.get(space).await?,
    };
    let its = match &conversation {
        Some(c) => {
            c.home_of(&identity).await.as_ref() == Some(&home)
                && c.is_member_device_of(&identity, &device).await
        }
        None => false,
    };
    if !its {
        return Err(peer::not_named("a device of no member at home there"));
    }
    let ago = Duration::from_millis(said.milliseconds).min(HOME_TELLS_WITHIN);
    app.events.unheard(space, &device, ago);
    unheard_here(&app, space, &device, ago).await;
    Ok(peer::answer(pb::Empty {}))
}

/// Wakes `device` for what waits for it in `space` in this process.
pub(crate) async fn unheard_here(app: &App, space: u64, device: &PublicKey, ago: Duration) {
    let Some(since) = Instant::now().checked_sub(ago + ON_ITS_WAY) else {
        return;
    };
    if let Some(miss) = app.missed.unheard(space, device, since) {
        settle(app, miss).await;
    }
}

#[cfg(test)]
mod tests {
    use moose_core::keys::SigningKey;

    use super::*;

    fn device() -> PublicKey {
        SigningKey::generate().public()
    }

    #[test]
    fn what_waits_is_bounded_and_counted() {
        let missed = Missed::default();
        let first = device();
        let line = missed.open(first, first, Duration::ZERO);
        for channel in 0..100 {
            missed.waits(1, &first, channel, Why::Direct);
        }
        let found = missed.look(Instant::now());
        let [
            Miss {
                what: What::Wake(places),
                ..
            },
        ] = found.as_slice()
        else {
            panic!("one wake expected: {found:?}");
        };
        assert_eq!(places.len(), MOST_PLACES);
        assert_eq!(places.last().unwrap().1, 99, "the newest are kept");
        assert_eq!(missed.inner().count, 0);
        // Many conversations of one device, as no key need be made for each.
        for space in 0..MOST as u64 + 10 {
            missed.waits(space, &first, 1, Why::Direct);
        }
        assert_eq!(missed.inner().count, MOST);
        missed.close(&line, End::Closed);
        let inner = missed.inner();
        assert!(inner.count == 0 && inner.waiting.is_empty() && inner.lines.is_empty());
    }

    /// Asked at most once every `within`, and again for what came meanwhile.
    #[tokio::test(start_paused = true)]
    async fn a_line_is_asked_seldom_and_only_after_something_was_sent() {
        let line = Line::new(1, device(), device(), Duration::from_secs(15));
        let asked = async |seconds| {
            let due = tokio::time::timeout(Duration::from_secs(seconds), line.due());
            due.await.is_ok()
        };
        assert!(!asked(3600).await, "asked though nothing was sent");
        line.want(Instant::now());
        assert!(asked(0).await);
        let ping = line.ask();
        tokio::time::advance(Duration::from_secs(1)).await;
        line.want(Instant::now());
        assert!(!line.answered(b"another's"));
        assert!(line.answered(&ping));
        assert!(!asked(13).await, "asked again too soon");
        assert!(asked(2).await, "not asked for the second message");
        line.ask();
        tokio::time::advance(Duration::from_secs(14)).await;
        assert!(!line.is_silent(Instant::now()));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(line.is_silent(Instant::now()));
    }
}
