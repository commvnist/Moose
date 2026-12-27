//! How long a channel is silent while a member's changed app breaks its
//! group again and again: apps, a server's part of ordering and passing on
//! with its limits, and the breaker, all in one thread on a clock of their
//! own. The numbers of those limits are delivery.rs's in the server.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use moose_core::community::invite_code_hash;
use moose_core::encryption::{commit_frame, committer_order, group_id, parse_group_id};
use moose_core::keys::{PublicKey, SigningKey};
use moose_proto::Message as _;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::event::Event as E;
use moose_proto::v1::server_frame::Frame;
use moose_proto::v1::{self as pb, ErrorCode};

use crate::names_keys::Read;
use crate::sealed::random_below;
use crate::tests::engine;
use crate::{Assignment, Engine, Event, GroupMode, Reply, Request};

/// A frame's way to the server or back.
const WAY_MS: (u64, u64) = (20, 60);
/// How often somebody of those online writes something.
const TEXT_EACH_MS: u64 = 10_000;

/// What the member with a changed app does to the group.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Break {
    /// A change nobody can read, and a group nobody can join, by turns, as
    /// soon as others have made a new one.
    Each,
    /// The same without looking, at this pace (ms).
    Blind(u64),
    /// One person is added anew without a welcome, as soon as they are back.
    TakeOut,
    /// A new group with everybody in it, and then something for the others to
    /// change it for, by turns. Its welcomes lack keys if it `withholds` them;
    /// else it does nothing wrong.
    Start { withholds: bool },
}

/// The most changes the server orders of one member in a group of up to
/// [`PACED_DEVICES`]: so many at once, and one more after each so many ms;
/// and of one who may remove members.
const PACE: (u64, u64) = (10, 10_000);
const PACE_MANAGING: (u64, u64) = (30, 5_000);
/// The same for changes that follow somebody else's entry.
const PACE_FOLLOWING: (u64, u64) = (20, 5_000);
const PACED_DEVICES: usize = 40;
/// How long a new group stands against whoever used more of theirs.
const STANDS_MS: u64 = 3_000;
/// What a page of commits holds.
const PAGE_BYTES: usize = 4 * 1024 * 1024;
/// What one member may store at once, and in an hour.
const STORE_BYTES: f64 = 64.0 * 1024.0 * 1024.0;
/// How often a device may ask to be added anew, at once and in an hour.
const ANEW_ASKS: f64 = 4.0;
/// How long a claim to answer a request for keys stands.
const CLAIM_MS: u64 = 5 * 60_000;
/// How many one-time packages of a device one member gets at once, and in an
/// hour.
const ONE_TIME: f64 = 4.0;
const HOUR_MS: f64 = 3_600_000.0;

/// An allowance that refills: what is left of it, and when that was.
#[derive(Clone, Copy)]
struct Left(f64, u64);

impl Left {
    fn take(&mut self, most: f64, amount: f64, now: u64) -> bool {
        let refilled = self.0 + (now - self.1) as f64 * most / HOUR_MS;
        *self = Self(refilled.min(most), now);
        let enough = self.0 >= amount;
        if enough {
            self.0 -= amount;
        }
        enough
    }
}

#[derive(Clone, Copy, Debug)]
struct Setting {
    members: usize,
    online: usize,
    breakers: usize,
    how: Break,
    /// The breakers may remove members.
    managing: bool,
    /// The server bounds each member's changes, as those after 0.17.1 do.
    paced: bool,
    /// So many more members open their app only now and then.
    returning: usize,
    /// One of the breakers makes entries for the others' changes to follow.
    fed: bool,
    /// Each breaker lists devices that nobody has.
    listing: bool,
    /// What a page of commits holds.
    page: usize,
    minutes: u64,
    /// For so long after that nothing breaks it.
    calm: u64,
}

impl Setting {
    /// Everybody online.
    fn of(members: usize, breakers: usize, how: Break, minutes: u64) -> Self {
        Self {
            members,
            online: members,
            breakers,
            how,
            managing: false,
            paced: true,
            returning: 0,
            fed: false,
            listing: false,
            page: PAGE_BYTES,
            minutes,
            calm: 0,
        }
    }
}

enum What {
    ToServer(usize, Box<pb::ClientFrame>),
    ToApp(usize, Vec<u8>),
    Tick(usize),
    Breaks(usize),
    Writes,
    Returns(usize),
}

struct Text {
    body: String,
    at: u64,
    by: usize,
    stored: Option<u64>,
    heard: BTreeMap<usize, u64>,
}

type Packages = Vec<Vec<u8>>;

#[derive(Default)]
struct Server {
    epoch: u64,
    start: u64,
    head: u64,
    commits: Vec<pb::GroupCommit>,
    welcomes: BTreeMap<u64, pb::Welcome>,
    messages: Vec<pb::StoredMessage>,
    /// Of each device, those claimed once and the last resort.
    packages: BTreeMap<Vec<u8>, (Packages, Vec<u8>)>,
    lease: Option<(usize, u64)>,
    /// The requests for keys that somebody answers, until when.
    answered: BTreeMap<u64, u64>,
    /// When each member's allowance of changes is full again.
    full_at: BTreeMap<usize, u64>,
    /// The same for changes that follow somebody else's entry.
    following_full_at: BTreeMap<usize, u64>,
    /// The newest entry that changed the readers, and whose.
    entry: (u64, usize),
    refused: usize,
    /// Who started the group, and when.
    started: Option<(usize, u64)>,
    stored: BTreeMap<usize, Left>,
    over_store: usize,
    anew: BTreeMap<usize, Left>,
    one_time: BTreeMap<(usize, Vec<u8>), Left>,
    /// Who made the last change.
    by_breaker: bool,
}

struct World {
    s: Setting,
    now: u64,
    count: u64,
    queue: BinaryHeap<Reverse<(u64, u64)>>,
    what: BTreeMap<u64, What>,
    /// Those online. The last ones are the breakers.
    apps: Vec<Engine>,
    woken_at: Vec<Option<u64>>,
    arrives: Vec<(u64, u64)>,
    channel: u64,
    server: Server,
    texts: Vec<Text>,
    breaks: usize,
    starts: Vec<u64>,
    bytes: u64,
    /// Since when the first app is in no group, and for how long it was.
    out_since: Option<u64>,
    outs: Vec<u64>,
    /// Those whose app is closed, and since when an open one looks for its
    /// place in the group.
    away: BTreeSet<usize>,
    back: BTreeMap<usize, u64>,
    returns: Vec<u64>,
    /// Groups that somebody started who had just come back.
    starts_back: usize,
    trace: bool,
    /// The breakers have begun.
    armed: bool,
    /// And have stopped.
    over: bool,
    /// The server bounds the changes to a group as large as it counts.
    paced: bool,
    /// Whom each app names as whose changes broke the group.
    named: BTreeSet<(usize, PublicKey)>,
}

/// `e`'s person lists `more` devices that nobody has beside its own.
fn listing(e: &Engine, version: u64, more: usize) -> (SigningKey, Change) {
    use moose_core::identity::{issue_device_certificate, next_document};
    let who = SigningKey::from_seed(&e.keys.identity.to_seed());
    let nobodys = |_| {
        let device = SigningKey::generate().public();
        issue_device_certificate(&who, device, "Phone", 1)
    };
    let document = next_document(&who, &e.keys.document, |content| {
        content.devices.extend((0..more).map(nobodys));
        content.version = version;
    });
    let document = Some(document.unwrap());
    let change = Change::UpdateIdentity(pb::UpdateIdentity { document });
    (who, change)
}

impl World {
    fn new(s: Setting) -> Self {
        let mut r = Read::owned();
        let by = r.owner_key();
        let invite = pb::CreateInvite {
            code_hash: invite_code_hash(b"welcome").to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::CreateInvite(invite), None);
        let mut others: Vec<Engine> = (1..s.members).map(|_| engine()).collect();
        for other in &others {
            let who = SigningKey::from_seed(&other.keys.identity.to_seed());
            let join = pb::Join {
                invite_code: b"welcome".to_vec(),
                identity_document: Some(other.keys.document.clone()),
                ..Default::default()
            };
            r.write(&who, Change::Join(join), None);
        }
        if s.listing {
            for breaker in &others[s.online - s.breakers - 1..s.online - 1] {
                let (who, change) = listing(breaker, 2, 30);
                r.write(&who, change, None);
            }
        }
        let counted = r.e.current_readers(r.channel).unwrap().counted();
        let (channel, now) = (r.channel, r.e.now_ms);
        let mut server = Server::default();
        for e in others.iter().chain([&r.e]) {
            let device = &e.device;
            let some = (0..10).map(|_| device.key_package().unwrap()).collect();
            let last = device.last_resort_key_package().unwrap();
            let key = device.device_key().to_vec();
            server.packages.insert(key, (some, last));
        }
        others.truncate(s.online + s.returning - 1);
        let first = r.e.first_names_key().unwrap();
        let log = r.e.log.clone();
        for e in &mut others {
            e.assignment = Assignment::new(GroupMode::PerChannel);
            e.set_time(now);
            for entry in &log {
                e.take_entry(entry);
            }
            e.offer_names_key(first);
            (e.signed_in, e.names_key_looked, e.member) = (true, true, true);
        }
        let mut apps = vec![r.e];
        apps.append(&mut others);
        let online: BTreeSet<PublicKey> = apps.iter().map(Engine::identity).collect();
        for e in &mut apps {
            (e.online, e.presence_known) = (online.clone().into_iter().collect(), true);
            e.published = true;
        }
        let many = apps.len();
        Self {
            s,
            now,
            count: 0,
            queue: BinaryHeap::new(),
            what: BTreeMap::new(),
            apps,
            woken_at: vec![None; many],
            arrives: vec![(0, 0); many],
            channel,
            server,
            texts: vec![],
            breaks: 0,
            starts: vec![],
            bytes: 0,
            out_since: None,
            outs: vec![],
            away: BTreeSet::new(),
            back: BTreeMap::new(),
            returns: vec![],
            starts_back: 0,
            armed: false,
            over: false,
            paced: s.paced && counted <= PACED_DEVICES,
            named: BTreeSet::new(),
            trace: std::env::var("TRACE").is_ok(),
        }
    }

    fn put(&mut self, at: u64, what: What) {
        self.count += 1;
        self.queue.push(Reverse((at, self.count)));
        self.what.insert(self.count, what);
    }

    fn way() -> u64 {
        WAY_MS.0 + random_below(WAY_MS.1 - WAY_MS.0)
    }

    /// Takes what an app has to say, and when it wants to be woken.
    fn after(&mut self, n: usize) {
        let (frames, events) = self.apps[n].take();
        for frame in frames {
            let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            let at = (self.now + Self::way()).max(self.arrives[n].0);
            self.arrives[n].0 = at;
            self.put(at, What::ToServer(n, Box::new(frame)));
        }
        for event in events {
            if let Event::Message(m) = &event
                && let Some(t) = self.texts.iter_mut().find(|t| t.body == m.text)
            {
                t.heard.entry(n).or_insert(self.now);
            }
            if let Event::TakenOut {
                by, signed: false, ..
            } = &event
            {
                self.named.insert((n, *by));
            }
            if let (true, Event::Failed { message, .. }) = (self.trace, &event) {
                println!("{:8} {n}: {message}", self.now - self.began());
            }
        }
        if let Some(at) = self.apps[n].next_wakeup() {
            let at = at.max(self.now + 1);
            if self.woken_at[n].is_none_or(|before| at < before || before <= self.now) {
                self.woken_at[n] = Some(at);
                self.put(at, What::Tick(n));
            }
        }
        if let Some(&since) = self.back.get(&n) {
            let slot = &self.apps[n].slots[&self.channel];
            let epoch = slot.group.as_ref().map(crate::Group::epoch);
            if epoch == Some(self.server.epoch) && !slot.unordered {
                self.returns.push(self.now - since);
                self.back.remove(&n);
            }
        }
        if n == 0 {
            let slot = self.apps[0].slots.get(&self.channel);
            let inside = slot.is_some_and(|s| s.group.is_some() && !s.unordered);
            match (inside, self.out_since) {
                (false, None) => self.out_since = Some(self.now),
                (true, Some(since)) => {
                    self.outs.push(self.now - since);
                    self.out_since = None;
                }
                _ => {}
            }
        }
    }

    fn began(&self) -> u64 {
        1_750_000_000_000
    }

    /// The breakers are the last of those always online.
    fn breakers(&self) -> std::ops::Range<usize> {
        self.s.online - self.s.breakers..self.s.online
    }

    /// Those who are always online, with the app as it is.
    fn honest(&self) -> usize {
        self.breakers().start
    }

    fn tell(&mut self, n: usize, frame: Frame) {
        if self.away.contains(&n) {
            return;
        }
        let frame = pb::ServerFrame {
            frame: Some(frame),
            ..Default::default()
        };
        let bytes = frame.encode_to_vec();
        self.bytes += bytes.len() as u64;
        let at = (self.now + Self::way()).max(self.arrives[n].1);
        self.arrives[n].1 = at;
        self.put(at, What::ToApp(n, bytes));
    }

    fn tell_all(&mut self, event: E) {
        for n in 0..self.apps.len() {
            let event = Some(event.clone());
            self.tell(n, Frame::Event(pb::Event { event }));
        }
    }

    /// Who may commit now, by the order the server names them in.
    fn ranked(&self, head: u64, but: usize) -> Vec<Vec<u8>> {
        let on = (0..self.apps.len()).filter(|n| *n != but && !self.away.contains(n));
        let on = on.filter(|n| !self.armed || !self.breakers().contains(n));
        let mut on: Vec<_> = on.map(|n| self.apps[n].device.device_key()).collect();
        on.sort_by_key(|d| committer_order(self.channel, head, d));
        on.iter().take(8).map(|d| d.to_vec()).collect()
    }

    /// How long one more change of `by`'s waits, if there were too many.
    fn too_many(&mut self, by: usize, starts: bool) -> Option<u64> {
        if !self.paced {
            return None;
        }
        let (entry, whose) = self.server.entry;
        let follows = !starts && entry > self.server.head && whose != by;
        let pace = |n: usize| match n == 0 || (self.s.managing && self.breakers().contains(&n)) {
            true => PACE_MANAGING,
            false => PACE,
        };
        let used = |n: usize, one: u64| {
            let (most, each) = pace(n);
            let left = self
                .server
                .full_at
                .get(&n)
                .map_or(0, |at| at.saturating_sub(self.now));
            left.saturating_sub(one * each) as f64 / (most * each) as f64
        };
        if let Some((who, at)) = self.server.started
            && who != by
            && self.now < at + STANDS_MS
            && (follows || used(who, 1) <= used(by, 0))
        {
            return Some(at + STANDS_MS - self.now);
        }
        let ordinary = pace(by);
        let mut wait = u64::MAX;
        let own = follows.then_some((&mut self.server.following_full_at, PACE_FOLLOWING));
        let all = own
            .into_iter()
            .chain([(&mut self.server.full_at, ordinary)]);
        for (allowance, (most, each)) in all {
            let full_at = allowance.entry(by).or_default();
            let next = (*full_at).max(self.now) + each;
            if next <= self.now + most * each {
                *full_at = next;
                return None;
            }
            wait = wait.min(next - self.now - most * each);
        }
        self.server.refused += 1;
        Some(wait)
    }

    fn stores(&mut self, by: usize, bytes: usize) -> bool {
        let left = self.server.stored.entry(by);
        let left = left.or_insert(Left(STORE_BYTES, self.now));
        let may = left.take(STORE_BYTES, bytes as f64, self.now);
        self.server.over_store += usize::from(!may);
        may
    }

    /// Orders a change as the server does, or says why not, and for how long.
    fn order(&mut self, by: usize, c: &pb::SubmitCommit) -> Result<u64, (ErrorCode, u64)> {
        let (id, inner) = commit_frame(&c.commit).ok_or((ErrorCode::Malformed, 0))?;
        let (_, start) = parse_group_id(&id).ok_or((ErrorCode::Malformed, 0))?;
        let s = &self.server;
        if c.epoch != s.epoch
            || start + inner != c.epoch
            || (start != s.start && (start != s.epoch || inner != 0))
        {
            return Err((ErrorCode::StaleEpoch, 0));
        }
        if let Some(wait) = self.too_many(by, start != self.server.start) {
            return Err((ErrorCode::RateLimited, wait));
        }
        let bytes = c.commit.len() + c.welcome.len() + c.tree.len();
        if !self.stores(by, bytes) {
            return Err((ErrorCode::RateLimited, 60_000));
        }
        if start != self.server.start && self.back.contains_key(&by) {
            self.starts_back += 1;
        }
        let s = &mut self.server;
        if start != s.start || s.epoch == 0 {
            self.starts.push(self.now);
            s.started = Some((by, self.now));
        }
        (s.start, s.head) = (start, c.head_sequence);
        s.commits.push(pb::GroupCommit {
            channel: self.channel,
            epoch: s.epoch,
            commit: c.commit.clone(),
            head_sequence: c.head_sequence,
            has_welcome: !c.welcome.is_empty(),
            call: false,
            group: 0,
            sent_by: self.apps[by].identity().to_vec(),
        });
        if !c.welcome.is_empty() {
            let (welcome, tree) = (c.welcome.clone(), c.tree.clone());
            s.welcomes.insert(s.epoch, pb::Welcome { welcome, tree });
        }
        let epoch = s.epoch;
        s.epoch += 1;
        s.lease = None;
        self.bytes += (c.commit.len() + c.welcome.len() + c.tree.len()) as u64;
        if self.trace {
            let what = if start == epoch { "starts" } else { "changes" };
            println!("{:8} {by} {what} at {epoch}", self.now - self.began());
        }
        self.tell_all(E::Commit(pb::CommitOrdered {
            channel: self.channel,
            epoch,
            head_sequence: c.head_sequence,
            has_welcome: !c.welcome.is_empty(),
            ..Default::default()
        }));
        let breaker = self.breakers().contains(&by);
        self.server.by_breaker = breaker;
        if self.armed && !breaker && self.s.how == Break::Each {
            for n in self.breakers() {
                // It hears of it, and answers.
                self.put(self.now + Self::way() * 2, What::Breaks(n));
            }
        }
        Ok(epoch + 1)
    }

    fn answer(&mut self, n: usize, request: Request) -> Reply {
        let refuse = |code: ErrorCode| {
            Reply::Error(pb::Error {
                code: code.into(),
                ..Default::default()
            })
        };
        match request {
            Request::GetCommits(g) => {
                let s = &self.server;
                let from = s.commits.iter().filter(|c| c.epoch >= g.from_epoch);
                let most = if g.limit == 0 { 100 } else { g.limit as usize };
                let mut bytes = 0;
                let fits = |c: &&pb::GroupCommit| {
                    let first = bytes == 0;
                    bytes += c.commit.len();
                    first || bytes <= self.s.page
                };
                // The owner is told who sent each; or all, as if they too
                // might remove members.
                let is_told = n == 0 || matches!(self.s.how, Break::Start { .. });
                let told = |c: &pb::GroupCommit| pb::GroupCommit {
                    sent_by: if is_told { c.sent_by.clone() } else { vec![] },
                    ..c.clone()
                };
                Reply::Commits(pb::Commits {
                    commits: from.take(most).take_while(fits).map(told).collect(),
                    epoch: s.epoch,
                    head_sequence: s.head,
                    start: s.start,
                    paced: self.paced,
                    ..Default::default()
                })
            }
            Request::GetWelcome(g) => match self.server.welcomes.get(&g.epoch) {
                Some(w) => {
                    // Its own part of the welcome is all a device is sent.
                    self.bytes -= (w.welcome.len() - w.welcome.len().min(600)) as u64;
                    Reply::Welcome(w.clone())
                }
                None => refuse(ErrorCode::NotFound),
            },
            Request::ClaimKeyPackage(c) => {
                let left = self.server.one_time.entry((n, c.device_key.clone()));
                let left = left.or_insert(Left(ONE_TIME, self.now));
                let one = left.take(ONE_TIME, 1.0, self.now);
                match self.server.packages.get_mut(&c.device_key) {
                    Some((some, last)) => Reply::KeyPackage(pb::KeyPackage {
                        package: (one.then(|| some.pop()).flatten())
                            .unwrap_or_else(|| last.clone()),
                    }),
                    None => refuse(ErrorCode::NotFound),
                }
            }
            Request::PublishKeyPackages(p) => {
                let key = self.apps[n].device.device_key().to_vec();
                self.server
                    .packages
                    .insert(key, (p.packages, p.last_resort));
                Reply::Ok(pb::Empty {})
            }
            Request::ClaimCommit(c) => {
                if c.restart_at != 0 && c.restart_at != self.server.epoch {
                    return refuse(ErrorCode::StaleEpoch);
                }
                let held = self.server.lease.filter(|(_, until)| self.now < *until);
                match held {
                    Some((by, until)) if by != n && c.restart_at != 0 => {
                        Reply::CommitLease(pb::CommitLease {
                            expires_at: until / 1000,
                            other: true,
                        })
                    }
                    Some((by, _)) if by != n => refuse(ErrorCode::AlreadyDone),
                    _ => {
                        self.server.lease = Some((n, self.now + 60_000));
                        Reply::CommitLease(pb::CommitLease::default())
                    }
                }
            }
            Request::SubmitCommit(c) => match self.order(n, &c) {
                Ok(epoch) => Reply::CommitAccepted(pb::CommitAccepted { epoch }),
                Err((code, wait)) => Reply::Error(pb::Error {
                    code: code.into(),
                    wait_ms: u32::try_from(wait).unwrap(),
                    ..Default::default()
                }),
            },
            Request::SendMessage(m) => {
                if m.epoch != self.server.epoch {
                    return refuse(ErrorCode::StaleEpoch);
                }
                if !self.stores(n, m.envelope.len()) {
                    return refuse(ErrorCode::RateLimited);
                }
                let id = self.server.messages.len() as u64 + 1;
                let stored = pb::StoredMessage {
                    id,
                    channel: m.channel,
                    sender_device: self.apps[n].device.device_key().to_vec(),
                    epoch: m.epoch,
                    envelope: m.envelope,
                    server_time: self.now / 1000,
                    control: m.control,
                    ..Default::default()
                };
                self.server.messages.push(stored.clone());
                // Texts go one after the other, so this is its oldest.
                if !m.control
                    && let Some(t) = self
                        .texts
                        .iter_mut()
                        .find(|t| t.by == n && t.stored.is_none())
                {
                    t.stored = Some(self.now);
                }
                self.tell_all(E::Message(stored));
                Reply::MessageAccepted(pb::MessageAccepted {
                    id,
                    server_time: self.now / 1000,
                    ..Default::default()
                })
            }
            Request::GetHistory(h) => {
                let none = h.pins || h.deletions || h.thread != 0;
                let before = if h.before == 0 { u64::MAX } else { h.before };
                let rows = self.server.messages.iter().rev();
                let most = (h.limit as usize).max(h.ids.len()).max(1);
                let named = |m: &pb::StoredMessage| h.ids.is_empty() || h.ids.contains(&m.id);
                let rows = rows.filter(|m| !none && m.id < before && named(m));
                Reply::Messages(pb::Messages {
                    messages: rows.take(most).cloned().collect(),
                    ..Default::default()
                })
            }
            // Whoever is first answers a request for keys, for a while.
            Request::ClaimKeyringRequest(k) => {
                let until = self.server.answered.entry(k.message_id).or_default();
                if self.now < *until {
                    return refuse(ErrorCode::AlreadyDone);
                }
                *until = self.now + CLAIM_MS;
                Reply::Ok(pb::Empty {})
            }
            Request::AddAnew(a) => {
                let left = self.server.anew.entry(n);
                let left = left.or_insert(Left(ANEW_ASKS, self.now));
                if !left.take(ANEW_ASKS, 1.0, self.now) {
                    return refuse(ErrorCode::RateLimited);
                }
                let head_sequence = self.server.head;
                self.tell_all(E::ToAddAnew(pb::ToAddAnew {
                    group: a.group,
                    device: self.apps[n].device.device_key().to_vec(),
                    head_sequence,
                    ranked: self.ranked(head_sequence, n),
                }));
                Reply::Ok(pb::Empty {})
            }
            Request::Attest(_) => Reply::Ok(pb::Empty {}),
            Request::GetAttestations(_) => Reply::Attestations(pb::Attestations::default()),
            other => {
                if self.trace {
                    println!("{:8} {n} asks {other:?}", self.now - self.began());
                }
                refuse(ErrorCode::NotPermitted)
            }
        }
    }

    /// `n` lists one more device, or one less.
    fn feed(&mut self, n: usize) {
        let log = self.apps[0].community.as_ref().unwrap();
        let (sequence, head) = (log.head_sequence + 1, log.head_hash);
        if self.server.entry.0 >= sequence {
            // The apps haven't heard of the last one yet.
            return;
        }
        let (who, change) = listing(&self.apps[n], sequence, sequence as usize % 2);
        let at = self.now / 1000;
        let entry = moose_core::community::sign_entry(&who, sequence, Some(head), at, change);
        self.server.entry = (sequence, n);
        self.tell_all(E::EntryAppended(entry));
    }

    /// One change by the breaker `n`, from what the server told it.
    fn breaks(&mut self, n: usize) {
        if self.over {
            return;
        }
        if self.s.how == Break::TakeOut {
            return self.take_out(n);
        }
        if let Break::Start { withholds } = self.s.how {
            return self.starts_with_all(n, withholds);
        }
        if self.s.how == Break::Each && self.server.by_breaker {
            return;
        }
        if self.s.fed {
            if n + 1 == self.s.online {
                return;
            }
            self.feed(self.s.online - 1);
        }
        let (epoch, start) = (self.server.epoch, self.server.start);
        let nothing = self.breaks % 2 == 1;
        let from = if nothing { epoch } else { start };
        let mut commit = vec![0, 1, 0, 2, 16];
        commit.extend(group_id(self.channel, from));
        commit.extend((epoch - from).to_be_bytes());
        commit.extend([3, 0, 0, 0]);
        let submit = pb::SubmitCommit {
            channel: self.channel,
            epoch,
            commit,
            head_sequence: self.server.head.max(self.server.entry.0),
            ..Default::default()
        };
        match self.order(n, &submit) {
            Ok(_) => self.breaks += 1,
            Err((ErrorCode::RateLimited, wait)) => {
                if !matches!(self.s.how, Break::Blind(_)) {
                    self.put(self.now + wait, What::Breaks(n));
                }
            }
            // Somebody was faster: again, if that was an honest app.
            Err(_) if self.s.how == Break::Each && !self.server.by_breaker => {
                self.put(self.now + 50, What::Breaks(n));
            }
            Err(_) => {}
        }
        if let Break::Blind(each) = self.s.how {
            self.put(self.now + each, What::Breaks(n));
        }
    }

    fn starts_with_all(&mut self, n: usize, withholds: bool) {
        if !self.breaks.is_multiple_of(2) {
            self.breaks += 1;
            self.put(self.now + 20_000, What::Breaks(n));
            return self.feed(n);
        }
        let readers = self.apps[0].current_readers(self.channel).unwrap();
        let epoch = self.server.epoch;
        let packages = |d: &PublicKey| {
            let (_, last) = self.server.packages.get(d.as_bytes().as_slice())?;
            Some(last.clone())
        };
        let device = &mut self.apps[n].device;
        (device.renews, device.withholds) = (true, withholds);
        let group = device.create_group(self.channel, epoch, readers.head);
        let mut group = group.unwrap();
        let commit = device.reconcile(&mut group, &readers, &packages, true);
        let commit = commit.unwrap().unwrap();
        group.delete(device).unwrap();
        let submit = pb::SubmitCommit {
            channel: self.channel,
            epoch,
            commit: commit.commit,
            welcome: commit.welcome.unwrap(),
            tree: commit.tree.unwrap(),
            head_sequence: readers.head.sequence,
            ..Default::default()
        };
        let wait = match self.order(n, &submit) {
            Ok(_) => 20_000,
            // Of a group that somebody just started.
            Err((_, wait)) => wait,
        };
        self.breaks += usize::from(wait == 20_000);
        self.put(self.now + wait, What::Breaks(n));
    }

    /// The first app is added anew without a welcome, where it is in the
    /// group and the breaker's app is in step.
    fn take_out(&mut self, n: usize) {
        self.put(self.now + 100, What::Breaks(n));
        let victim = self.apps[0].device.device_key();
        let app = &mut self.apps[n];
        let Some(readers) = app.current_readers(self.channel) else {
            return;
        };
        let Some(slot) = app.slots.get_mut(&self.channel) else {
            return;
        };
        let quiet = slot.sent_commit.is_none() && !slot.unordered;
        let Some(group) = slot.group.as_mut().filter(|_| quiet) else {
            return;
        };
        if group.epoch() != self.server.epoch || self.out_since.is_some() {
            return;
        }
        let package = self.server.packages[victim.as_bytes().as_slice()].1.clone();
        let renew = moose_core::encryption::Renew {
            regardless: [victim].into(),
            ..Default::default()
        };
        let packages = |d: &PublicKey| (*d == victim).then(|| package.clone());
        let made = app
            .device
            .reconcile_renewing(group, &readers, &renew, &packages, false);
        let Ok(Some(commit)) = made else {
            return;
        };
        let submit = pb::SubmitCommit {
            channel: self.channel,
            epoch: self.server.epoch,
            commit: commit.commit,
            head_sequence: readers.head.sequence,
            ..Default::default()
        };
        let ordered = self.order(n, &submit).is_ok();
        let app = &mut self.apps[n];
        let slot = app.slots.get_mut(&self.channel).unwrap();
        let group = slot.group.as_mut().unwrap();
        if ordered {
            group.merge_own_commit(&app.device).unwrap();
            self.breaks += 1;
        } else {
            group.discard_own_commit(&app.device).unwrap();
        }
    }

    fn step(&mut self, until: u64) -> bool {
        let Some(&Reverse((at, id))) = self.queue.peek().filter(|Reverse((at, _))| *at <= until)
        else {
            self.now = until;
            return false;
        };
        self.queue.pop();
        self.now = at;
        // The breaker's own app does nothing any more, but where it is what
        // makes the breaks.
        let breaks = |n: &usize| self.armed && self.breakers().contains(n);
        let gone =
            |n: usize| self.away.contains(&n) || (self.s.how != Break::TakeOut && breaks(&n));
        if let What::ToServer(n, _) | What::ToApp(n, _) | What::Tick(n) = &self.what[&id]
            && gone(*n)
        {
            self.what.remove(&id);
            return true;
        }
        match self.what.remove(&id).unwrap() {
            What::ToServer(n, frame) => {
                let (request_id, request) = (frame.request_id, frame.request.unwrap());
                let result = Some(self.answer(n, request));
                self.tell(n, Frame::Response(pb::Response { request_id, result }));
            }
            What::ToApp(n, bytes) => {
                if let Err(e) = self.apps[n].receive(&bytes, at)
                    && self.trace
                {
                    println!("{:8} {n}: {e}", at - self.began());
                }
                self.after(n);
            }
            What::Tick(n) => {
                if self.woken_at[n] == Some(at) {
                    self.woken_at[n] = None;
                    self.apps[n].tick(at);
                    self.after(n);
                }
            }
            What::Breaks(n) => {
                self.breaks(n);
                if self.s.how == Break::TakeOut {
                    self.after(n);
                }
            }
            What::Returns(n) => self.returns(n),
            What::Writes => {
                let honest = self.honest();
                let by = random_below(honest as u64) as usize;
                let body = format!("text {}", self.texts.len());
                self.apps[by].send_text(self.channel, &body, at);
                self.texts.push(Text {
                    body,
                    at,
                    by,
                    stored: None,
                    heard: BTreeMap::new(),
                });
                self.after(by);
                self.put(
                    at + TEXT_EACH_MS / 2 + random_below(TEXT_EACH_MS),
                    What::Writes,
                );
            }
        }
        true
    }

    /// Opens or closes the app of somebody who isn't here all the time.
    fn returns(&mut self, n: usize) {
        let who = self.apps[n].identity();
        let mut online = self.apps[0].online.clone();
        let opens = self.away.remove(&n);
        if opens {
            online.insert(who);
        } else {
            online.remove(&who);
            self.away.insert(n);
            self.back.remove(&n);
            self.apps[n].disconnected();
            self.apps[n].take();
            self.woken_at[n] = None;
        }
        for e in &mut self.apps {
            e.online.clone_from(&online);
        }
        // Open for two minutes, and closed for five to ten.
        let after = if opens {
            120_000
        } else {
            300_000 + random_below(300_000)
        };
        self.put(self.now + after, What::Returns(n));
        if opens {
            let e = &mut self.apps[n];
            e.set_time(self.now);
            (e.signed_in, e.names_key_looked) = (true, true);
            (e.presence_known, e.published) = (true, true);
            e.sync_slot(self.channel);
            e.pump();
            self.back.insert(n, self.now);
            self.after(n);
        }
    }

    fn run(&mut self, ms: u64) {
        let until = self.now + ms;
        while self.step(until) {}
    }

    /// Everyone in the group, and talking.
    fn settle(&mut self) {
        // Something to say, so that the first starts the group at once,
        // and time to ask for each device's keys.
        self.apps[0].send_text(self.channel, "hello", self.now);
        let first = 60_000 + 100 * self.apps.len() as u64;
        for n in 0..self.apps.len() {
            let channel = self.channel;
            self.apps[n].sync_slot(channel);
            self.apps[n].pump();
            self.after(n);
            self.run(if n == 0 { first } else { 100 });
        }
        // Others may have begun one as well.
        self.run(first + 30_000);
        let epoch = self.server.epoch;
        for (n, e) in self.apps.iter().enumerate() {
            let group = e.slots[&self.channel].group.as_ref();
            assert_eq!(group.map(crate::Group::epoch), Some(epoch), "app {n}");
        }
    }
}

struct Told {
    /// The longest a text waited to be stored, and to be read by all.
    sent_ms: u64,
    read_ms: u64,
    middle_ms: u64,
    never: usize,
    /// How many weren't read by all in the end.
    unread: usize,
    /// The longest somebody who came back took to be in the group, and how
    /// many of them started a new one.
    back_ms: u64,
    starts_back: usize,
    breaks: usize,
    /// New groups, the breakers' own too.
    starts: usize,
    /// Every breaker was named to the owner, and nobody to anybody else.
    named: bool,
    /// To how many somebody was named.
    named_by: usize,
    /// Somebody who broke nothing was named to anybody.
    wronged: bool,
    /// How often the first app was back, and the longest it was out.
    outs: usize,
    out_ms: u64,
}

fn broken(s: Setting) -> Told {
    let started = std::time::Instant::now();
    let mut w = World::new(s);
    w.settle();
    (w.bytes, w.starts, w.outs) = (0, vec![], vec![]);
    let honest = w.honest();
    (w.armed, w.server.by_breaker) = (true, false);
    w.put(w.now, What::Writes);
    for n in w.breakers() {
        w.put(w.now + 5_000 + random_below(3_000), What::Breaks(n));
    }
    for n in s.online..w.apps.len() {
        w.put(w.now, What::Returns(n));
    }
    let end = w.now + s.minutes * 60_000;
    w.run(s.minutes * 60_000);
    w.over = true;
    w.run(s.calm * 60_000);
    // How long it takes once they stop is measured too, for what waited.
    let texts: Vec<_> = w.texts.iter().filter(|t| t.at + 1_000 < end).collect();
    let until = |at: Option<u64>, t: &Text| at.unwrap_or(end) - t.at;
    let read = |t: &Text| {
        let all = (0..honest)
            .filter(|n| *n != t.by)
            .map(|n| t.heard.get(&n).copied());
        let all = all.chain([t.stored]);
        all.max_by_key(|at| at.unwrap_or(u64::MAX)).flatten()
    };
    let mut sent: Vec<u64> = texts.iter().map(|t| until(t.stored, t)).collect();
    sent.sort_unstable();
    let late = texts.iter().filter(|t| read(t).is_none()).count();
    let told = Told {
        sent_ms: *sent.last().unwrap(),
        middle_ms: sent[sent.len() / 2],
        read_ms: texts.iter().map(|t| until(read(t), t)).max().unwrap(),
        never: texts.iter().filter(|t| t.stored.is_none()).count(),
        unread: late,
        back_ms: (w.returns.iter().copied())
            .chain(w.back.values().map(|since| end - since))
            .max()
            .unwrap_or(0),
        starts_back: w.starts_back,
        breaks: w.breaks,
        starts: w.starts.len(),
        named: {
            let breaking = w.breakers().take(s.breakers - usize::from(s.fed));
            let who = breaking.map(|n| (0, w.apps[n].identity()));
            who.collect::<BTreeSet<_>>() == w.named
        },
        named_by: {
            let to: BTreeSet<_> = w.named.iter().map(|(n, _)| n).collect();
            to.len()
        },
        wronged: {
            let who: BTreeSet<_> = w.breakers().map(|n| w.apps[n].identity()).collect();
            w.named.iter().any(|(_, by)| !who.contains(by))
        },
        outs: w.outs.len(),
        out_ms: (w.outs.iter().copied())
            .chain(w.out_since.map(|since| end - since))
            .max()
            .unwrap_or(0),
    };
    println!(
        "{s:?}\n  {} breaks, {} new groups, {} MB sent and fetched; {} texts: {} changes refused as too many, {} for their size; waited {:.1} s in the middle, {:.1} s at most, {:.1} s to be read by all; not sent {}, not read by all {late}; the first out {} times, {:.1} s at most; {} came back, in {:.1} s at most, and started {} groups; {:?}",
        w.breaks,
        w.starts.len(),
        w.bytes / 1_000_000,
        texts.len(),
        w.server.refused,
        w.server.over_store,
        told.middle_ms as f64 / 1e3,
        told.sent_ms as f64 / 1e3,
        told.read_ms as f64 / 1e3,
        told.never,
        w.outs.len(),
        told.out_ms as f64 / 1e3,
        w.returns.len(),
        told.back_ms as f64 / 1e3,
        told.starts_back,
        started.elapsed()
    );
    told
}

fn number(name: &str, or: u64) -> u64 {
    let set = std::env::var(name).ok().and_then(|v| v.parse().ok());
    set.unwrap_or(or)
}

/// `MEMBERS=30 ONLINE=30 BREAKERS=2 HOW=each RETURNING=5 cargo test … -- --ignored`
#[test]
#[ignore = "a measurement: run it by hand, in release"]
fn how_long_texts_wait_while_a_group_is_broken_all_the_time() {
    let members = number("MEMBERS", 3) as usize;
    let how = match std::env::var("HOW").as_deref() {
        Ok("out") => Break::TakeOut,
        Ok("start") => Break::Start {
            withholds: number("WITHHOLDS", 1) == 1,
        },
        Ok("blind") => Break::Blind(number("EVERY_MS", 300)),
        _ => Break::Each,
    };
    broken(Setting {
        online: number("ONLINE", members as u64) as usize,
        managing: number("MANAGING", 0) == 1,
        paced: number("PACED", 1) == 1,
        returning: number("RETURNING", 0) as usize,
        fed: number("FED", 0) == 1,
        listing: number("LISTING", 0) == 1,
        page: number("PAGE", PAGE_BYTES as u64) as usize,
        calm: number("CALM", 0),
        ..Setting::of(
            members,
            number("BREAKERS", 1) as usize,
            how,
            number("MINUTES", 60),
        )
    });
}

#[test]
fn a_member_who_breaks_a_group_all_the_time_delays_texts_and_stops_none() {
    for (members, breakers, most_ms) in [(3, 1, 30_000), (4, 2, 90_000), (12, 1, 45_000)] {
        // Those with a changed app are of the group.
        let told = broken(Setting::of(members, breakers, Break::Each, 10));
        // One that was never sent counts until the end.
        assert!(told.sent_ms <= most_ms, "a text waited {} ms", told.sent_ms);
    }
}

/// Neither by entries that one of two makes for the other's changes to follow,
/// nor by devices listed that nobody has.
#[test]
fn a_member_who_breaks_a_group_has_no_way_round_the_bound() {
    for (fed, listing) in [(true, false), (false, true)] {
        let told = broken(Setting {
            fed,
            listing,
            ..Setting::of(12, 1 + usize::from(fed), Break::Each, 10)
        });
        assert!(told.sent_ms <= 90_000, "a text waited {} ms", told.sent_ms);
        assert!(told.named);
    }
}

/// As a new group's first commit is where the group is large.
#[test]
fn a_group_whose_commits_are_a_page_each_is_started_once_for_each_break() {
    for paced in [true, false] {
        let told = broken(Setting {
            page: 1,
            paced,
            ..Setting::of(12, 1, Break::Each, 10)
        });
        // Every second break is a new group itself.
        let most = told.breaks + told.breaks.div_ceil(2) + 1;
        assert!(told.breaks > 1 && told.starts <= most, "{}", told.starts);
        assert!(!paced || told.sent_ms <= 45_000, "{} ms", told.sent_ms);
        assert!(told.named);
    }
}

/// What breaks a group may show only at a later change of somebody else.
#[test]
fn who_starts_groups_that_break_later_is_named_and_nobody_else() {
    for (members, withholds) in [(5, true), (12, true), (12, false)] {
        let told = broken(Setting {
            calm: 5,
            ..Setting::of(members, 1, Break::Start { withholds }, 6)
        });
        assert!(told.breaks > 10, "{} breaks", told.breaks);
        assert_eq!((told.never, told.unread, told.wronged), (0, 0, false));
        assert!(told.sent_ms <= 45_000, "a text waited {} ms", told.sent_ms);
        // Every app is told who sent what, and sees it by itself.
        assert_eq!(told.named_by, if withholds { members - 1 } else { 0 });
    }
}

#[test]
fn someone_taken_out_again_and_again_is_back_within_seconds_each_time() {
    let told = broken(Setting::of(4, 1, Break::TakeOut, 5));
    assert!(told.outs > 5, "back {} times", told.outs);
    assert!(told.out_ms <= 45_000, "out for {} ms", told.out_ms);
    assert!(told.sent_ms <= 90_000, "a text waited {} ms", told.sent_ms);
}
