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
//!   and its app speaks. One closed in good order with nothing unanswered
//!   isn't. A proxy in front of this server closes a dead one like that too.
//! - It answers, and its app is older: it isn't woken, as before 0.11, since
//!   nobody knows whether the message was read.
//!
//! A conversation relayed through the device's home (relay.rs) has its
//! message at the hub and its connection at the home. So the home asks, and
//! tells the hub (`POST /v1/peer/unheard`), which knows what
//! the device missed and what it wants to be woken for. A home that never
//! tells, one from before 0.11, leaves things as they were.
//!
//! All of it is in memory, bounded, and gone with the process: nothing stored
//! says who read what when. As before, a device connected to another process
//! than the one that stores a message is woken at once.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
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
use crate::{App, ServerError, gateway, peer};

/// How often what waits is looked through.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// The shortest time between two pings on a connection.
const ASK_EVERY: Duration = Duration::from_secs(2);
/// Devices' conversations with something waiting, in all. Past it nothing
/// more waits, and a device that vanished hears of it when opened.
const MOST: usize = 100_000;
/// Of them, those relayed through homes, and through each.
const MOST_RELAYED: usize = MOST / 2;
const MOST_OF_A_HOME: usize = 5_000;
/// How often the log says that no more may wait.
const WARN_EVERY: Duration = Duration::from_secs(60);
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
/// Devices one request tells of, and the most bytes it takes.
const DEVICES_PER_REQUEST: usize = 200;
/// Devices one home may tell of: at once, all that may wait for it.
pub const DEVICES_PER_SECOND: f64 = DEVICES_PER_REQUEST as f64;
pub const DEVICES_BURST: f64 = MOST_OF_A_HOME as f64;
pub const MAX_BODY_BYTES: usize = 32 * 1024;
/// Devices in a request that aren't the home's to tell of, as of members who
/// left just now, before the rest isn't looked at; and conversations in it
/// that can't be read.
const NOT_ITS: usize = 10;
const TELL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long after a hub couldn't be told it is told once more.
const TELL_AGAIN_AFTER: Duration = Duration::from_secs(10);
/// Where a home tells its members' hubs.
const PATH: &str = "/v1/peer/unheard";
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
    /// Its app says something after each message (`Auth.says_got`).
    says_got: bool,
    state: Mutex<Signs>,
    wanted: Notify,
}

/// A line's signs of life.
struct Signs {
    /// When its app last said something since it signed in.
    heard: Option<Instant>,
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
    fn new(
        number: u64,
        identity: PublicKey,
        device: PublicKey,
        within: Duration,
        says_got: bool,
    ) -> Self {
        let now = Instant::now();
        Self {
            number,
            identity,
            device,
            opened: now,
            within,
            says_got,
            state: Mutex::new(Signs {
                heard: None,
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
        self.signs().heard = Some(Instant::now());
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
        if self.says_got && end != Some(End::Closed) {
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
/// as closed, so that nothing is taken for relayed meanwhile.
pub(crate) struct Held {
    app: Arc<App>,
    line: Arc<Line>,
    pub end: End,
}

impl Held {
    pub fn new(app: &Arc<App>, identity: PublicKey, device: PublicKey, says_got: bool) -> Self {
        let within = app.config.answer_within;
        Self {
            app: app.clone(),
            line: app.missed.open(identity, device, within, says_got),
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
    /// The home the device's connection is at, which tells.
    relayed: Option<String>,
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
    /// Of all devices in `waiting`, and of those relayed, by home.
    count: usize,
    relayed: HashMap<String, usize>,
    count_relayed: usize,
    warned: Option<Instant>,
}

impl Inner {
    fn add(&mut self, space: u64, device: &PublicKey, new: Waiting) {
        let known = self.waiting.get_mut(device).and_then(|w| w.get_mut(&space));
        if let Some(waiting) = known {
            waiting.what.join(new.what);
            let direct = new.relayed.is_none();
            let was = if direct { waiting.relayed.take() } else { None };
            waiting.due = if direct {
                waiting.due.min(new.due)
            } else {
                new.due
            };
            if let Some(home) = was {
                self.uncount(&home);
            }
            return;
        }
        let home = new.relayed.as_ref();
        let of_home = home.map_or(0, |h| self.relayed.get(h).copied().unwrap_or_default());
        let full = if self.count >= MOST {
            Some(("in all", MOST))
        } else if home.is_some() && self.count_relayed >= MOST_RELAYED {
            Some(("at other homes", MOST_RELAYED))
        } else if of_home >= MOST_OF_A_HOME {
            Some(("at this home", MOST_OF_A_HOME))
        } else {
            None
        };
        if let Some((counted, most)) = full {
            let now = Instant::now();
            if self.warned.is_none_or(|at| now >= at + WARN_EVERY) {
                self.warned = Some(now);
                tracing::warn!(
                    home,
                    counted,
                    most,
                    "as many messages as may wait for a sign that a device took them; for one more, a device that vanished isn't woken (it catches up when opened)"
                );
            }
            return;
        }
        self.count += 1;
        if let Some(home) = &new.relayed {
            self.count_relayed += 1;
            *self.relayed.entry(home.clone()).or_default() += 1;
        }
        self.waiting.entry(*device).or_default().insert(space, new);
    }

    /// Counts one less of those relayed through `home`.
    fn uncount(&mut self, home: &str) {
        self.count_relayed -= 1;
        if let Some(its) = self.relayed.get_mut(home) {
            *its -= 1;
            if *its == 0 {
                self.relayed.remove(home);
            }
        }
    }

    /// Goes through what waits for `device`; what `keep` refuses waits no
    /// longer.
    fn keep(&mut self, device: &PublicKey, mut keep: impl FnMut(u64, &mut Waiting) -> bool) {
        let Some(spaces) = self.waiting.get_mut(device) else {
            return;
        };
        let before = spaces.len();
        let mut homes = Vec::new();
        spaces.retain(|space, waiting| {
            let kept = keep(*space, waiting);
            if !kept {
                homes.extend(waiting.relayed.take());
            }
            kept
        });
        let after = spaces.len();
        if after == 0 {
            self.waiting.remove(device);
        }
        self.count -= before - after;
        for home in homes {
            self.uncount(&home);
        }
    }
}

/// The connections of this process, and what waits for a sign from them.
#[derive(Default)]
pub struct Missed(Mutex<Inner>);

impl Missed {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().expect("missed lock")
    }

    fn open(
        &self,
        identity: PublicKey,
        device: PublicKey,
        within: Duration,
        says_got: bool,
    ) -> Arc<Line> {
        let mut inner = self.inner();
        inner.opened += 1;
        let number = inner.opened;
        let line = Arc::new(Line::new(number, identity, device, within, says_got));
        // It may vanish before its app reads what waits.
        if inner.waiting.contains_key(&device) {
            line.want(line.opened);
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
            if waiting.relayed.is_some() {
                return true;
            }
            // It may be on its way back.
            waiting.due = match end {
                End::Idle => now,
                End::Closed | End::Broken => now + line.within,
            };
            let Some(had) = had else { return true };
            waiting.since = waiting.since.max(had);
            waiting.what.left_after(had)
        });
    }

    /// Notes that `device`, connected, is to be woken in `space` for a
    /// message of `channel` unless it shows that it has it. `home` is its
    /// member's.
    pub(crate) fn waits(&self, space: u64, device: &PublicKey, home: &str, channel: u64, why: Why) {
        let now = Instant::now();
        let mut inner = self.inner();
        let lines = inner.lines.get(device).cloned().unwrap_or_default();
        for line in &lines {
            line.want(now);
        }
        let alive = lines.iter().map(|l| l.alive()).max();
        let due = match lines.first() {
            None => now + HOME_TELLS_WITHIN,
            // A ping is unanswered already.
            Some(_) if lines.iter().all(|l| l.is_silent(now)) => now,
            Some(line) => now + line.within,
        };
        let waiting = Waiting {
            what: What::Wake(vec![(now, channel, why)]),
            since: alive.unwrap_or(now),
            due,
            relayed: lines.is_empty().then(|| home.to_owned()),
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
            since: line.alive(),
            due: now + line.within,
            relayed: None,
        };
        inner.add(space, &line.device, waiting);
    }

    /// What waits for `device` in `space` of what came after `since`, as its
    /// home says that it didn't answer.
    fn unheard(&self, space: u64, device: &PublicKey, since: Instant) -> Option<Miss> {
        let mut found = None;
        self.inner().keep(device, |at, waiting| {
            if at != space || waiting.relayed.is_none() {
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
            relayed: None,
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
                if waiting.relayed.is_some() || had.is_some_and(|had| !waiting.what.left_after(had))
                {
                    return false;
                }
                if answers {
                    waiting.due = now + LOOK_EVERY;
                    return true;
                }
                found.push(Miss {
                    space,
                    device,
                    what: waiting.what.clone(),
                    since: had.map_or(waiting.since, |had| had.max(waiting.since)),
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
        let mut wakes = Vec::new();
        let mut hubs: HashMap<Host, Vec<pb::UnheardDevice>> = HashMap::new();
        for miss in found {
            match miss.what {
                What::Wake(_) => wakes.push(miss),
                What::Tell(_, identity, hub, space) => {
                    // Rounded up: more isn't the hub's to know.
                    let seconds = miss.since.elapsed().as_secs() + 1;
                    hubs.entry(hub).or_default().push(pb::UnheardDevice {
                        space,
                        identity: identity.as_bytes().to_vec(),
                        device: miss.device.as_bytes().to_vec(),
                        seconds,
                    });
                }
            }
        }
        // Off the beat: a hub may take long to answer.
        let (to_wake, to_tell) = (app.clone(), app.clone());
        tokio::spawn(async move {
            wake_all(&to_wake, wakes).await;
        });
        tokio::spawn(async move {
            futures_util::stream::iter(hubs)
                .for_each_concurrent(TOLD_AT_ONCE, |(hub, devices)| tell(&to_tell, hub, devices))
                .await;
        });
    }
}

async fn wake_all(app: &App, missed: Vec<Miss>) {
    futures_util::stream::iter(missed)
        .for_each_concurrent(TOLD_AT_ONCE, |miss| wake(app, miss))
        .await;
}

async fn wake(app: &App, miss: Miss) {
    let What::Wake(places) = &miss.what else {
        return;
    };
    let since = miss.since.into_std();
    let wait = crate::push::wake_missed(app, miss.space, &miss.device, places, since).await;
    if let Some(until) = wait {
        app.missed.again(miss, until.into());
    }
}

async fn tell(app: &App, hub: Host, devices: Vec<pb::UnheardDevice>) {
    let found = Instant::now();
    for devices in devices.chunks(DEVICES_PER_REQUEST) {
        let mut told = tell_once(app, &hub, devices, found).await;
        if told.is_err() {
            tokio::time::sleep(TELL_AGAIN_AFTER).await;
            told = tell_once(app, &hub, devices, found).await;
        }
        if let Err(error) = told {
            tracing::warn!(error, %hub, "a conversation's server couldn't be told of devices that don't answer; they aren't woken for what they missed there");
            return;
        }
    }
}

/// Tells `hub` of `devices`, as `found` then.
async fn tell_once(
    app: &App,
    hub: &Host,
    devices: &[pb::UnheardDevice],
    found: Instant,
) -> Result<(), String> {
    let mut devices = devices.to_vec();
    for device in &mut devices {
        device.seconds += found.elapsed().as_secs();
    }
    let body = pb::PeerUnheard { devices }.encode_to_vec();
    let now = gateway::now_seconds();
    let signature = peer::sign(app, hub, "POST", PATH, &body, now);
    let signed = (signature.as_str(), crate::doors::Give::IfTold);
    let (status, _) = app
        .peers
        .post(hub, PATH, signed, body, TELL_TIMEOUT, ANSWER_BYTES)
        .await?;
    // A hub from before 0.11 knows no such path.
    let unknown = [StatusCode::NOT_FOUND, StatusCode::METHOD_NOT_ALLOWED];
    if status.is_success() || unknown.contains(&status) {
        return Ok(());
    }
    Err(format!("it answered {status}"))
}

/// `POST /v1/peer/unheard`: the home of members' devices passed something of
/// conversations here on to them and had no sign of life since. Each is
/// woken for what it missed.
pub async fn unheard(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Result<Response, Failure> {
    let ip = gateway::client_ip(app.config.behind_proxy, addr, &headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let home = peer::authenticate(&app, ip, "POST", path, &headers, &body).await?;
    let said = pb::PeerUnheard::decode(body)
        .ok()
        .filter(|said| said.devices.len() <= DEVICES_PER_REQUEST)
        .ok_or_else(|| Failure::bad_request("That couldn't be read."))?;
    app.unheard_limits
        .take_amount(&home, Instant::now().into_std(), said.devices.len() as f64)
        .map_err(Failure::limited)?;
    let mut not_its = 0;
    let mut unread = HashSet::new();
    let mut looked_at = HashSet::new();
    let mut silent = Vec::new();
    for said in said.devices {
        if not_its == NOT_ITS || unread.len() == NOT_ITS {
            break;
        }
        if unread.contains(&said.space) || !looked_at.insert((said.space, said.device.clone())) {
            continue;
        }
        match its_device(&app, &home, &said).await {
            Ok(Some(device)) => {
                let ago = Duration::from_secs(said.seconds).min(HOME_TELLS_WITHIN);
                silent.push((said.space, device, ago));
            }
            Ok(None) => not_its += 1,
            Err(e) => {
                tracing::warn!(error = %e, space = said.space, %home, "a conversation can't be read; its members' devices that don't answer aren't woken");
                unread.insert(said.space);
            }
        }
    }
    if !silent.is_empty() {
        app.events.unheard(&silent);
        unheard_here(&app, &silent);
    }
    Ok(peer::answer(pb::Empty {}))
}

/// The device `home` tells of, if it is one of a member at home there, whose
/// devices it wakes anyway.
async fn its_device(
    app: &App,
    home: &Host,
    said: &pb::UnheardDevice,
) -> Result<Option<PublicKey>, ServerError> {
    let keys = (
        PublicKey::from_bytes(&said.identity),
        PublicKey::from_bytes(&said.device),
    );
    let (Ok(identity), Ok(device), true) = (keys.0, keys.1, said.space != 0) else {
        return Ok(None);
    };
    let Some(conversation) = app.spaces.get(said.space).await? else {
        return Ok(None);
    };
    let its = conversation.home_of(&identity).await.as_ref() == Some(home)
        && conversation.is_member_device_of(&identity, &device).await;
    Ok(its.then_some(device))
}

/// Wakes each of `silent`, a space, a device and for how long its home had
/// no sign of it, for what waits for it in this process.
pub(crate) fn unheard_here(app: &Arc<App>, silent: &[(u64, PublicKey, Duration)]) {
    let now = Instant::now();
    let missed: Vec<Miss> = silent
        .iter()
        .filter_map(|(space, device, ago)| {
            let since = now.checked_sub(*ago + ON_ITS_WAY)?;
            app.missed.unheard(*space, device, since)
        })
        .collect();
    if missed.is_empty() {
        return;
    }
    // Apart, so that neither the home nor the bus waits for it.
    let app = app.clone();
    tokio::spawn(async move { wake_all(&app, missed).await });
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
        let line = missed.open(first, first, Duration::ZERO, true);
        for channel in 0..100 {
            missed.waits(1, &first, "a.example", channel, Why::Direct);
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
            missed.waits(space, &first, "a.example", 1, Why::Direct);
        }
        assert_eq!(missed.inner().count, MOST);
        // Closed for it, as it answered nothing.
        missed.close(&line, End::Closed);
        assert_eq!(missed.look(Instant::now()).len(), MOST);
        let inner = missed.inner();
        assert!(inner.count == 0 && inner.waiting.is_empty() && inner.lines.is_empty());
    }

    /// Relayed ones take no place of others, nor one home's of another's.
    #[test]
    fn a_home_s_devices_take_a_part_of_the_places() {
        let missed = Missed::default();
        let first = device();
        let fill = |home: &str, from: usize, count: usize| {
            for space in from..from + count {
                missed.waits(space as u64, &first, home, 1, Why::Direct);
            }
            missed.inner().count_relayed
        };
        assert_eq!(fill("0.example", 0, MOST_OF_A_HOME + 5), MOST_OF_A_HOME);
        for n in 1..12 {
            fill(&format!("{n}.example"), n * MOST, MOST_OF_A_HOME);
        }
        assert_eq!(missed.inner().count_relayed, MOST_RELAYED);
        assert!(missed.inner().warned.is_some(), "nobody is told");
        let direct = device();
        missed.open(direct, direct, Duration::from_secs(15), true);
        missed.waits(1, &direct, "0.example", 1, Why::Direct);
        assert_eq!(missed.inner().count, MOST_RELAYED + 1);
        // Counted no more once connected here, or gone.
        missed.open(first, first, Duration::from_secs(15), true);
        missed.waits(0, &first, "0.example", 1, Why::Direct);
        assert_eq!(missed.inner().relayed["0.example"], MOST_OF_A_HOME - 1);
        missed.inner().keep(&first, |_, _| false);
        let inner = missed.inner();
        assert!(inner.count == 1 && inner.count_relayed == 0 && inner.relayed.is_empty());
    }

    /// Asked at most once every `ASK_EVERY`, and again for what came meanwhile.
    #[tokio::test(start_paused = true)]
    async fn a_line_is_asked_seldom_and_only_after_something_was_sent() {
        let line = Line::new(1, device(), device(), Duration::from_secs(15), true);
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
