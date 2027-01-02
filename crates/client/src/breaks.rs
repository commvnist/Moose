//! How long a channel is silent while a member's changed app breaks its
//! group again and again: apps, a server's part of ordering and passing on
//! with its limits, and the breaker, all in one thread on a clock of their
//! own. The numbers of those limits are delivery.rs's in the server.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use moose_core::chain::AccountState;
use moose_core::community::hashed::{hashes_of, placed};
use moose_core::community::{Community, invite_code_hash};
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::names::hash_of;
use moose_core::permissions::Permissions;
use moose_core::testing::Person;
use moose_e2ee::encryption::{commit_frame, committer_order, group_id, parse_group_id};
use moose_proto::Message as _;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::event::Event as E;
use moose_proto::v1::server_frame::Frame;
use moose_proto::v1::{self as pb, ErrorCode};

use crate::engine::tests::engine_of;
use crate::names::names_keys::Read;
use crate::random_below;
use crate::signing::{goes_to, me_of, sign_entry, steps_for};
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
    /// else it does nothing wrong. It `spares` the owner, who alone may remove
    /// members.
    Start { withholds: bool, spares: bool },
    /// A new group with one other member in it, again and again.
    LeaveOut,
    /// A good group in the place of each that somebody else changed or
    /// started, naming that change as one it can't read.
    Falsely,
    /// By turns one does as in [`Break::Each`], one as in [`Break::Falsely`],
    /// and one starts groups for no change.
    Mixed,
    /// Each breaker what [`Trick`] says, by turns against another member.
    Tricks,
}

/// In a larger group, how many changes that others can't read count against a
/// member at once, and how many complaints; one of each is over in an hour.
const COMPLAINTS: f64 = 3.0;
/// How many more for a change that follows an entry, and how long nobody may
/// have followed one for one past that.
const FOLLOWING: f64 = 1.0;
const LEFT_UNFOLLOWED_MS: u64 = 60_000;
/// The same of one that takes a device away.
const LEFT_UNREMOVED_MS: u64 = 40_000;
/// What a start of a group takes an app for each device, and to send.
const MAKES_MS: u64 = 2;
const UPLOADS_PER_MS: u64 = 2_500;

/// What a breaker does so that somebody else seems to have broken the group.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Trick {
    /// Starts a group without somebody, and lets them in by the welcome of
    /// another change than the one it has ordered.
    Mislead,
    /// A change nobody can read, after which another breaker starts a group.
    Unreadable,
    /// A group without somebody, after such a change or not.
    LeaveOut,
    /// A change nobody can read, and another device after each.
    Moves,
}

const TRICKS: [Trick; 4] = [
    Trick::Mislead,
    Trick::Unreadable,
    Trick::LeaveOut,
    Trick::Moves,
];
/// How long a breaker waits between two.
const TRICK_MS: u64 = 25_000;

/// The most changes the server orders of one member in a group of up to
/// [`PACED_DEVICES`]: so many at once, and one more after each so many ms;
/// and of one who may remove members.
const PACE: (u64, u64) = (10, 10_000);
const PACE_MANAGING: (u64, u64) = (30, 5_000);
/// The same for changes that follow somebody else's entry.
const PACE_FOLLOWING: (u64, u64) = (20, 5_000);
const PACED_DEVICES: usize = 40;
/// The most entries and bytes the server's log takes of a member who manages
/// nothing, and in how long as much again.
const WRITTEN: (f64, f64) = (200.0, 128.0 * 1024.0);
const WRITTEN_MS: f64 = 12.0 * 3_600_000.0;
/// How long a new group stands against whoever used more of theirs.
const STANDS_MS: u64 = 3_000;
/// What a page of commits holds.
const PAGE_BYTES: usize = 4 * 1024 * 1024;
/// What one member may store at once, and in an hour.
const STORE_BYTES: f64 = 64.0 * 1024.0 * 1024.0;
/// How often a device may ask to be added anew, at once and in an hour.
const ANEW_ASKS: f64 = 4.0;
/// How many links stand for one step of the channel.
const LINKS_EACH: usize = 4;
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
    /// So many more members open their app only now and then.
    returning: usize,
    /// One of the breakers makes entries for the others' changes to follow.
    fed: bool,
    /// Each breaker lists devices that nobody has.
    listing: bool,
    /// The breakers claim the start of each group that would take the place of
    /// one they broke.
    holding: bool,
    /// Somebody else makes an entry each so often (ms) that changes the
    /// readers; 0 for never.
    entries: u64,
    /// What a page of commits holds.
    page: usize,
    minutes: u64,
    /// For so long after that nothing breaks it.
    calm: u64,
    /// Everybody may read what was there before them.
    history: bool,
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
            returning: 0,
            fed: false,
            listing: false,
            holding: false,
            entries: 0,
            page: PAGE_BYTES,
            minutes,
            calm: 0,
            history: true,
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
    Enters,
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
    /// The sealed names that came beside the log's entries.
    names: Vec<pb::SealedName>,
    epoch: u64,
    start: u64,
    head: u64,
    commits: Vec<pb::GroupCommit>,
    welcomes: BTreeMap<u64, pb::Welcome>,
    messages: Vec<pb::StoredMessage>,
    /// Of each device, those claimed once and the last resort.
    packages: BTreeMap<Vec<u8>, (Packages, Vec<u8>)>,
    /// Who holds the group, until when, and whether that counted.
    lease: Option<(usize, u64, bool)>,
    /// Taking it was a complaint.
    lease_complains: bool,
    /// Of a larger group, what counts against each: how many changes others
    /// couldn't read, and complaints; and when that was.
    faults: BTreeMap<usize, (f64, u64)>,
    complaints: BTreeMap<usize, (f64, u64)>,
    /// The changes somebody complained of, and who sent each.
    complained: BTreeSet<u64>,
    /// Who asked to be added anew for one, and hasn't started a group for it.
    start_by: BTreeMap<u64, usize>,
    sent: BTreeMap<u64, usize>,
    /// The links of the channel's steps.
    links: Vec<pb::KeyLink>,
    /// When each member's allowance of changes is full again.
    full_at: BTreeMap<usize, u64>,
    /// The same for changes that follow somebody else's entry.
    following_full_at: BTreeMap<usize, u64>,
    /// The newest entry that changed the readers, and whose.
    entry: (u64, usize),
    /// The log, and what it makes: the server takes only what its rules do.
    log: Vec<pb::Signed>,
    community: Option<Community>,
    /// What each member wrote to it, entries and bytes, and when that was.
    written: BTreeMap<usize, ([f64; 2], u64)>,
    /// When each entry that no change follows yet was made, and whether it
    /// takes a device away.
    unfollowed: Vec<(u64, u64, bool)>,
    /// How many devices more than at first each member listed last, and the
    /// entries that list what the one before did: no change need follow them.
    listed: BTreeMap<usize, usize>,
    idle: BTreeSet<u64>,
    refused: usize,
    /// Who started the group, and when.
    started: Option<(usize, u64)>,
    stored: BTreeMap<usize, Left>,
    /// What came so far of a change that is too large for one frame.
    parts: BTreeMap<usize, Vec<u8>>,
    over_store: usize,
    anew: BTreeMap<usize, Left>,
    one_time: BTreeMap<(usize, Vec<u8>), Left>,
    /// Who made the last change.
    by_breaker: bool,
    /// Until when it fails at key packages.
    fails_until: u64,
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
    /// The server bounds the changes that others can't read, as in a larger
    /// group than one of [`PACED_DEVICES`], and not each member's.
    counts: bool,
    /// How long entries waited to be followed, and how often somebody who
    /// broke nothing was refused a change.
    followed: Vec<u64>,
    honest_refused: usize,
    /// The apps that told their person that the group keeps breaking.
    told: BTreeSet<usize>,
    /// The device that each breaker lets in and takes off in turn.
    beside: BTreeMap<usize, SigningKey>,
    /// The breakers that come back on another device, with their ways.
    moving: BTreeMap<usize, Person>,
    /// Each key that a group gave some app, and the entry it was under.
    made: BTreeMap<(u64, [u8; 32]), u64>,
    /// Under which entry the group was as each control message was sent.
    said_at: BTreeMap<u64, u64>,
}

/// As many devices as an account may have, beside the one it has and one more
/// ([`World::feed`]).
const MOST_MORE: usize = moose_core::chain::MAX_DEVICES - 2;

impl World {
    fn new(s: Setting) -> Self {
        let mut r = Read::owned();
        let by = r.owner_key();
        let invite = pb::CreateInvite {
            code_hash: invite_code_hash(b"welcome").to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::CreateInvite(invite), None);
        if !s.history {
            let from_now_on = Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(r.channel)),
                subject: Some(pb::set_overwrite::Subject::Role(0)),
                allow: 0,
                deny: Permissions::READ_MESSAGE_HISTORY.0,
            });
            r.write(&by, from_now_on, None);
        }
        let people: Vec<Person> = (1..s.members).map(|_| Person::new()).collect();
        let mut others: Vec<Engine> = people.iter().map(engine_of).collect();
        let mut moving = BTreeMap::new();
        if s.how == Break::Tricks {
            for n in s.online - s.breakers..s.online {
                moving.insert(n, people[n - 1].clone());
            }
        }
        for other in &others {
            let who = me_of(other);
            let join = pb::Join {
                invite_code: b"welcome".to_vec(),
                steps: other.keys().account.signed(),
                ..Default::default()
            };
            r.write(&who, Change::Join(join), None);
        }
        if s.listing {
            for breaker in &others[s.online - s.breakers - 1..s.online - 1] {
                let mut who = me_of(breaker);
                for _ in 0..MOST_MORE {
                    who.add_device();
                }
                r.write(&who, steps_for(r.log(), &who), None);
            }
        }
        let counted = r.e.current_readers(r.channel).unwrap().counted();
        let (channel, now) = (r.channel, r.e.now_ms());
        let mut server = Server {
            log: r.e.log().to_vec(),
            community: r.e.community().cloned(),
            ..Server::default()
        };
        for e in others.iter().chain([&r.e]) {
            let device = &e.device();
            let some = (0..10).map(|_| device.key_package().unwrap()).collect();
            let last = device.last_resort_key_package().unwrap();
            let key = device.device_key().to_vec();
            server.packages.insert(key, (some, last));
        }
        others.truncate(s.online + s.returning - 1);
        let first = r.e.first_names_key().unwrap();
        let log = r.e.log().to_vec();
        for e in &mut others {
            e.set_assignment(Assignment::new(GroupMode::PerChannel));
            e.set_time(now);
            for entry in &log {
                e.take_entry(entry);
            }
            e.offer_names_key(first);
            e.set_signed_in(true);
            e.set_names_key_looked(true);
            e.set_member(true);
        }
        let mut apps = vec![r.e];
        apps.append(&mut others);
        let online: BTreeSet<PublicKey> = apps.iter().map(Engine::identity).collect();
        for e in &mut apps {
            e.set_online(online.clone().into_iter().collect());
            e.set_presence_known(true);
            e.set_published(true);
            e.set_packages_dated(Some((0, u64::MAX)));
            e.hear_server_clock(e.now(), e.now());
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
            counts: counted > PACED_DEVICES,
            followed: vec![],
            honest_refused: 0,
            told: BTreeSet::new(),
            beside: BTreeMap::new(),
            moving,
            made: BTreeMap::new(),
            said_at: BTreeMap::new(),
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
        self.notes_key(n);
        let (frames, events) = self.apps[n].take();
        for frame in frames {
            let bytes = frame.len() as u64;
            let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            let mut at = (self.now + Self::way()).max(self.arrives[n].0);
            if let Some(Request::SubmitCommit(c)) = &frame.request
                && !c.welcome.is_empty()
            {
                at += MAKES_MS * self.s.members as u64 + bytes / UPLOADS_PER_MS;
            }
            self.arrives[n].0 = at;
            self.put(at, What::ToServer(n, Box::new(frame)));
        }
        for event in events {
            if let Event::Message(m) = &event
                && let Some(t) = self.texts.iter_mut().find(|t| t.body == m.text)
            {
                t.heard.entry(n).or_insert(self.now);
            }
            if let Event::Broken { .. } = &event
                && !(self.armed && self.breakers().contains(&n))
            {
                self.told.insert(n);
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
            let slot = &self.apps[n].slots()[&self.channel];
            let epoch = slot.group().as_ref().map(crate::Group::epoch);
            if epoch == Some(self.server.epoch) && !slot.unordered() {
                self.returns.push(self.now - since);
                self.back.remove(&n);
            }
        }
        if n == 0 {
            let slot = self.apps[0].slots().get(&self.channel);
            let inside = slot.is_some_and(|s| s.group().is_some() && !s.unordered());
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
            self.tell(
                n,
                Frame::Event(pb::Event {
                    event,
                    names: vec![],
                }),
            );
        }
    }

    /// Who may commit now, by the order the server names them in.
    fn ranked(&self, head: u64, but: usize) -> Vec<Vec<u8>> {
        let on = (0..self.apps.len()).filter(|n| *n != but && !self.away.contains(n));
        let on = on.filter(|n| !self.armed || !self.breakers().contains(n));
        let mut on: Vec<_> = on.map(|n| self.apps[n].device().device_key()).collect();
        on.sort_by_key(|d| committer_order(self.channel, head, d));
        on.iter().take(8).map(|d| d.to_vec()).collect()
    }

    /// How long one more change of `by`'s waits, if there were too many.
    fn too_many(&mut self, by: usize, starts: bool) -> Option<u64> {
        if self.counts {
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

    /// How many still count.
    fn standing(of: &BTreeMap<usize, (f64, u64)>, who: usize, now: u64) -> f64 {
        let (count, at) = of.get(&who).copied().unwrap_or_default();
        (count - (now - at) as f64 / HOUR_MS).max(0.0)
    }

    fn faulty(&mut self, who: usize) {
        let faults = Self::standing(&self.server.faults, who, self.now) + 1.0;
        let faults = faults.min(COMPLAINTS + FOLLOWING);
        self.server.faults.insert(who, (faults, self.now));
    }

    fn start_paid(&mut self, by: usize, uses: bool) -> bool {
        let from = self.server.start;
        let mut found = self.server.start_by.range(from..);
        let Some((&epoch, _)) = found.find(|(_, who)| **who == by) else {
            return false;
        };
        if uses {
            self.server.start_by.remove(&epoch);
        }
        true
    }

    /// `claimed`: `by` holds the claim to start one, which counted or not.
    fn complain(
        &mut self,
        by: usize,
        claimed: Option<bool>,
        asks: bool,
        of: Option<u64>,
    ) -> Option<u64> {
        let stands = Self::standing(&self.server.complaints, by, self.now);
        let s = &self.server;
        let named = of.filter(|epoch| !s.complained.contains(epoch));
        let named = named.and_then(|epoch| Some((epoch, *s.sent.get(&epoch)?)));
        let named = named.filter(|(_, sender)| *sender != by);
        let costs = match asks {
            true => named.is_some(),
            false => claimed.is_none() && !self.start_paid(by, true),
        };
        if costs {
            let over = stands - (COMPLAINTS - 1.0);
            if over > 0.0 {
                return Some((over * HOUR_MS).ceil() as u64);
            }
            self.server.complaints.insert(by, (stands + 1.0, self.now));
        }
        if let Some((epoch, sender)) = named
            && (costs || claimed == Some(true))
        {
            self.server.complained.insert(epoch);
            if asks {
                self.server.start_by.insert(epoch, by);
            }
            self.faulty(sender);
        }
        None
    }

    /// The same in a larger group, for one that others can't read.
    fn weigh(&mut self, by: usize, starts: bool, c: &pb::SubmitCommit) -> Option<u64> {
        if !self.counts || self.server.head == 0 {
            return None;
        }
        let claim = self.server.lease.filter(|(.., counted)| *counted);
        let another = claim.filter(|(who, until, _)| *who != by && self.now < *until);
        if starts {
            let claimed = claim.filter(|(who, ..)| *who == by);
            let claimed = claimed.map(|_| self.server.lease_complains);
            let wait = self.complain(by, claimed, false, c.unreadable_at);
            if let (None, Some((who, ..))) = (wait, another) {
                let stands = Self::standing(&self.server.complaints, who, self.now);
                let less = ((stands - 1.0).max(0.0), self.now);
                self.server.complaints.insert(who, less);
            }
            return wait;
        }
        let faults = Self::standing(&self.server.faults, by, self.now);
        let since = &self.server.unfollowed;
        let since = since.iter().filter(|(e, ..)| *e <= c.head_sequence);
        let until = |(_, at, takes): &(u64, u64, bool)| {
            let left = match takes {
                true => LEFT_UNREMOVED_MS,
                false => LEFT_UNFOLLOWED_MS,
            };
            at + left
        };
        let removes = since.clone().any(|(.., takes)| *takes);
        let first = since.map(until).min();
        if let Some((_, until, _)) = another {
            if removes && faults <= COMPLAINTS - 1.0 + FOLLOWING {
                self.faulty(by);
                return None;
            }
            return Some(until - self.now);
        }
        let wait = |most: f64| ((faults - most).max(0.0) * HOUR_MS).ceil() as u64;
        let wait = match first {
            None => wait(COMPLAINTS - 1.0),
            Some(at) => wait(COMPLAINTS - 1.0 + FOLLOWING).min(at.saturating_sub(self.now)),
        };
        (wait > 0).then_some(wait)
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
        if let Some(wait) = self.weigh(by, start != self.server.start, c) {
            self.server.refused += 1;
            self.honest_refused += usize::from(!self.breakers().contains(&by));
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
        s.sent.insert(s.epoch, by);
        s.unfollowed.retain(|(entry, at, _)| {
            let waits = *entry > c.head_sequence;
            if !waits && !s.idle.contains(entry) {
                self.followed.push(self.now - at);
            }
            waits
        });
        s.commits.push(pb::GroupCommit {
            channel: self.channel,
            epoch: s.epoch,
            commit: c.commit.clone(),
            head_sequence: c.head_sequence,
            has_welcome: !c.welcome.is_empty(),
            group: 0,
            sent_by: self.apps[by].identity().to_vec(),
            links: c.links.clone(),
        });
        if !c.welcome.is_empty() {
            let (welcome, tree) = (c.welcome.clone(), c.tree.clone());
            s.welcomes.insert(s.epoch, pb::Welcome { welcome, tree });
        }
        let epoch = s.epoch;
        s.epoch += 1;
        s.lease = None;
        for link in &c.links {
            self.links(link.clone());
        }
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
        if self.armed && breaker && self.s.holding {
            for n in self.breakers() {
                self.claims(n);
            }
        }
        if self.armed && !breaker {
            let each = |n: &usize| self.how(*n) == Break::Each;
            let each: Vec<usize> = self.breakers().filter(each).collect();
            for n in each {
                // It hears of it, and answers.
                self.put(self.now + Self::way() * 2, What::Breaks(n));
            }
        }
        Ok(epoch + 1)
    }

    /// A link is put there, if there is room for it.
    fn links(&mut self, link: pb::KeyLink) {
        let all = &mut self.server.links;
        let stand = all.iter().filter(|l| l.to_epoch == link.to_epoch).count();
        if stand < LINKS_EACH {
            all.push(link);
        }
    }

    /// What the breaker `n` does.
    fn how(&self, n: usize) -> Break {
        match self.s.how {
            Break::Mixed => [Break::Each, Break::Falsely, Break::Mixed][n % 3],
            how => how,
        }
    }

    /// The breaker `n` claims the start of the next group, and says nothing.
    fn claims(&mut self, n: usize) {
        let claim = Request::ClaimCommit(pb::ClaimCommit {
            restart_at: self.server.epoch,
            ..Default::default()
        });
        self.answer(n, claim);
    }

    fn package(&mut self, n: usize, device: &[u8]) -> Option<Vec<u8>> {
        let left = self.server.one_time.entry((n, device.to_vec()));
        let left = left.or_insert(Left(ONE_TIME, self.now));
        let one = left.take(ONE_TIME, 1.0, self.now);
        let (some, last) = self.server.packages.get_mut(device)?;
        Some((one.then(|| some.pop()).flatten()).unwrap_or_else(|| last.clone()))
    }

    fn is_in(&self, n: usize, tree: &[u8]) -> bool {
        let device = self.apps[n].device().device_key();
        tree.windows(32).any(|w| w == device.as_bytes())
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
                Reply::Commits(pb::Commits {
                    commits: from.take(most).take_while(fits).cloned().collect(),
                    epoch: s.epoch,
                    head_sequence: s.head,
                    start: s.start,
                    ..Default::default()
                })
            }
            Request::GetWelcome(g) => match self.server.welcomes.get(&g.epoch) {
                // It has a part for those the group holds.
                Some(w) if self.is_in(n, &w.tree) => {
                    // Its own part of the welcome is all a device is sent.
                    self.bytes -= (w.welcome.len() - w.welcome.len().min(600)) as u64;
                    Reply::Welcome(w.clone())
                }
                _ => refuse(ErrorCode::NotFound),
            },
            Request::ClaimKeyPackage(c) => match self.package(n, &c.device_key) {
                Some(package) => Reply::KeyPackage(pb::KeyPackage { package }),
                None => refuse(ErrorCode::NotFound),
            },
            Request::ClaimKeyPackages(c) => {
                let all = c.device_keys.iter();
                let all = all.map(|d| self.package(n, d).unwrap_or_default());
                Reply::KeyPackages(pb::KeyPackages {
                    packages: all.collect(),
                })
            }
            Request::PublishKeyPackages(_) if self.now < self.server.fails_until => {
                refuse(ErrorCode::Unavailable)
            }
            Request::PublishKeyPackages(p) => {
                let key = self.apps[n].device().device_key().to_vec();
                let adds = moose_e2ee::encryption::key_package_adds;
                let had = self.server.packages.get(&key);
                let first = had.is_none_or(|(_, last)| !adds(last)) && adds(&p.last_resort);
                self.server
                    .packages
                    .insert(key, (p.packages, p.last_resort));
                if first {
                    let head_sequence = self.server.head.max(self.server.entry.0);
                    self.tell_all(E::GroupBehind(pb::GroupBehind {
                        channel: self.channel,
                        head_sequence,
                        group: self.channel,
                        ranked: self.ranked(head_sequence, n),
                    }));
                }
                Reply::Ok(pb::Empty {})
            }
            Request::ClaimCommit(c) => {
                if c.restart_at != 0 && c.restart_at != self.server.epoch {
                    return refuse(ErrorCode::StaleEpoch);
                }
                let counts = self.counts && c.restart_at != 0;
                let stands = Self::standing(&self.server.complaints, n, self.now);
                let held = self.server.lease;
                let held = held.filter(|(_, until, _)| self.now < *until);
                let held = held.filter(|(.., counted)| *counted || !counts);
                let mine = held.is_some_and(|(by, ..)| by == n);
                if counts && !mine && stands > COMPLAINTS - 1.0 && !self.start_paid(n, false) {
                    return Reply::CommitLease(pb::CommitLease {
                        expires_at: self.now / 1000 + 60,
                        other: true,
                    });
                }
                match held {
                    Some((by, until, _)) if by != n && c.restart_at != 0 => {
                        Reply::CommitLease(pb::CommitLease {
                            expires_at: until / 1000,
                            other: true,
                        })
                    }
                    Some((by, ..)) if by != n => refuse(ErrorCode::AlreadyDone),
                    Some(_) => Reply::CommitLease(pb::CommitLease::default()),
                    None => {
                        let lasts = match counts {
                            true => 15_000 + 10 * self.s.members as u64,
                            false => 60_000,
                        };
                        self.server.lease = Some((n, self.now + lasts.min(60_000), counts));
                        let complains = counts && !self.start_paid(n, true);
                        self.server.lease_complains = complains;
                        if complains {
                            self.server.complaints.insert(n, (stands + 1.0, self.now));
                        }
                        Reply::CommitLease(pb::CommitLease::default())
                    }
                }
            }
            Request::SubmitCommitPart(part) => {
                if part.index == 0 {
                    self.server.parts.remove(&n);
                }
                let whole = self.server.parts.entry(n).or_default();
                whole.extend(part.bytes);
                if !part.last {
                    return Reply::Ok(pb::Empty {});
                }
                let whole = self.server.parts.remove(&n).unwrap();
                let whole = pb::SubmitCommit::decode(whole.as_slice()).unwrap();
                self.answer(n, Request::SubmitCommit(whole))
            }
            Request::SubmitCommit(c) => match self.order(n, &c) {
                Ok(epoch) => Reply::CommitAccepted(pb::CommitAccepted { epoch }),
                Err((code, wait)) => {
                    // As the server ends it.
                    if let Some((by, until, _)) = &mut self.server.lease
                        && *by == n
                    {
                        *until = self.now.min(*until);
                    }
                    Reply::Error(pb::Error {
                        code: code.into(),
                        wait_ms: u32::try_from(wait).unwrap(),
                        ..Default::default()
                    })
                }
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
                    sender_device: self.apps[n].device().device_key().to_vec(),
                    epoch: m.epoch,
                    envelope: m.envelope,
                    server_time: self.now / 1000,
                    control: m.control,
                    ..Default::default()
                };
                self.server.messages.push(stored.clone());
                if m.control {
                    self.said_at.insert(id, self.server.head);
                }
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
                let which = h.control();
                let counts = |m: &pb::StoredMessage| match which {
                    pb::ControlRows::Without => !m.control,
                    pb::ControlRows::Only => m.control,
                    pb::ControlRows::With => true,
                };
                let counts = |m: &pb::StoredMessage| !h.ids.is_empty() || counts(m);
                let rows = rows.filter(|m| !none && m.id < before && named(m) && counts(m));
                Reply::Messages(pb::Messages {
                    messages: rows.take(most).cloned().collect(),
                    control_apart: h.ids.is_empty() && which != pb::ControlRows::With,
                    next: 0,
                    recent_only: false,
                })
            }
            Request::GetKeyLinks(g) => {
                let asked = |l: &&pb::KeyLink| l.to_epoch > g.above && l.to_epoch <= g.through;
                let links = self.server.links.iter().filter(asked).cloned();
                Reply::KeyLinks(pb::KeyLinks {
                    links: links.collect(),
                    ..Default::default()
                })
            }
            Request::PutKeyLinks(p) => {
                p.links.into_iter().for_each(|link| self.links(link));
                Reply::KeyLinksPut(Default::default())
            }
            Request::AddAnew(a) => {
                let left = self.server.anew.entry(n);
                let left = left.or_insert(Left(ANEW_ASKS, self.now));
                if !left.take(ANEW_ASKS, 1.0, self.now) {
                    return refuse(ErrorCode::RateLimited);
                }
                if self.counts && a.unreadable_at.is_some() {
                    self.complain(n, None, true, a.unreadable_at);
                }
                let head_sequence = self.server.head;
                self.tell_all(E::ToAddAnew(pb::ToAddAnew {
                    group: a.group,
                    device: self.apps[n].device().device_key().to_vec(),
                    head_sequence,
                    ranked: self.ranked(head_sequence, n),
                }));
                Reply::Ok(pb::Empty {})
            }
            // As who changed their keys has the names sealed anew.
            Request::SubmitEntry(s) => {
                let log = self.apps[0].community().unwrap().head_sequence;
                let next = log.max(self.server.entry.0) + 1;
                let entry = s.entry.unwrap();
                if crate::decode_entry(&entry).is_none_or(|e| e.sequence != next) {
                    return refuse(ErrorCode::StaleHead);
                }
                self.server.entry = (next, n);
                let named = crate::decode_entry(&entry).and_then(|e| hashes_of(&e.change?, next));
                if let Some((place, hashes)) = named {
                    assert_eq!(s.names.len(), hashes.len(), "every name came");
                    let names = s.names.into_iter().map(|sealed| (place, sealed));
                    self.server.names.extend(placed(names));
                }
                self.appended(entry);
                Reply::EntryAccepted(pb::EntryAccepted::default())
            }
            Request::GetEntries(g) => {
                let after = if g.from_start {
                    0
                } else {
                    g.after as usize + 1
                };
                let log = &self.server.log;
                Reply::Entries(pb::Entries {
                    entries: log[after.min(log.len())..].to_vec(),
                    head: None,
                    names: Vec::new(),
                })
            }
            Request::GetNames(asked) => {
                let wanted = |sealed: &[u8]| asked.hashes.iter().any(|h| h[..] == hash_of(sealed));
                let names = self.server.names.iter().filter(|name| wanted(&name.sealed));
                Reply::Names(pb::Names {
                    names: names.cloned().collect(),
                })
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

    fn appended(&mut self, entry: pb::Signed) {
        let community = self.server.community.as_mut().unwrap();
        community.apply(&entry).expect("one that the log takes");
        self.server.log.push(entry.clone());
        self.tell_all(E::EntryAppended(entry));
    }

    /// Whether the log takes an entry of `n`, of so many bytes.
    fn may_write(&mut self, n: usize, bytes: usize) -> bool {
        let now = self.now;
        let written = self.server.written.entry(n).or_default();
        let next = [1.0, bytes as f64];
        let full = [WRITTEN.0, WRITTEN.1];
        let back = (now - written.1) as f64 / WRITTEN_MS;
        let spent = [0, 1].map(|i| (written.0[i] - back * full[i]).max(0.0) + next[i]);
        let fits = spent[0] <= full[0] && spent[1] <= full[1];
        if fits {
            *written = (spent, now);
        }
        fits
    }

    /// `n` has one more device, or one less, or else another name: one at this
    /// place once their account takes no more steps of a device alone.
    fn feed(&mut self, n: usize) {
        let log = self.apps[0].community().unwrap();
        let (sequence, head) = (log.head_sequence + 1, log.head_hash);
        if self.server.entry.0 >= sequence {
            // The apps haven't heard of the last one yet.
            return;
        }
        let more = sequence as usize % 2;
        let server = self.server.community.as_ref().unwrap();
        let mut who = me_of(&self.apps[n]);
        who.state = AccountState::clone(server.account(&who.id()).unwrap());
        let held = self.beside.get(&n);
        let same = held.map(|key| SigningKey::from_seed(&key.to_seed()));
        let full = who.state.steps().len() >= moose_core::chain::WAYS_ONLY_FROM;
        let beside = match held {
            _ if full => same,
            None if more == 1 => Some(who.add_device()),
            Some(one) if more == 0 => {
                let step = who.draft(one, None, |draft| draft.remove(&one.public()));
                who.take(step);
                None
            }
            _ => {
                who.step();
                same
            }
        };
        let more = usize::from(beside.is_some());
        let change = match full {
            true => Change::SetNickname(pb::SetNickname {
                member: who.id().to_vec(),
                nickname: format!("The {sequence}th"),
                ..Default::default()
            }),
            false => steps_for(server, &who),
        };
        let at = self.now / 1000;
        let entry = sign_entry(&who, sequence, Some(head), at, change);
        if !self.may_write(n, entry.encoded_len()) {
            return;
        }
        match beside {
            Some(beside) => self.beside.insert(n, beside),
            None => self.beside.remove(&n),
        };
        (self.server.unfollowed).push((sequence, self.now, more == 0));
        if self.server.listed.insert(n, more).unwrap_or(0) == more {
            self.server.idle.insert(sequence);
        }
        self.server.entry = (sequence, n);
        self.appended(entry);
    }

    /// Somebody new comes in, unless the apps haven't heard of the last entry yet.
    fn somebody_joins(&mut self) {
        let log = self.apps[0].community().unwrap();
        let (sequence, head) = (log.head_sequence + 1, log.head_hash);
        if self.server.entry.0 >= sequence {
            return;
        }
        let who = Person::new();
        let new = engine_of(&who);
        let join = pb::Join {
            invite_code: b"welcome".to_vec(),
            steps: new.keys().account.signed(),
            ..Default::default()
        };
        let (at, change) = (self.now / 1000, Change::Join(join));
        let entry = sign_entry(&who, sequence, Some(head), at, change);
        (self.server.unfollowed).push((sequence, self.now, false));
        self.server.entry = (sequence, 0);
        self.appended(entry);
    }

    /// One change by the breaker `n`, from what the server told it.
    fn breaks(&mut self, n: usize) {
        if self.over {
            return;
        }
        if self.s.how == Break::TakeOut {
            return self.take_out(n);
        }
        if self.s.how == Break::Tricks {
            return self.trick(n);
        }
        let how = self.how(n);
        if let Break::Start { .. } | Break::LeaveOut | Break::Falsely | Break::Mixed = how {
            return self.starts(n);
        }
        if how == Break::Each && self.server.by_breaker {
            return;
        }
        if self.s.fed {
            if n + 1 == self.s.online {
                return;
            }
            self.feed(self.s.online - 1);
        }
        let from = match self.breaks % 2 == 1 {
            true => self.server.epoch,
            false => self.server.start,
        };
        let submit = self.unreadable(from);
        match self.order(n, &submit) {
            Ok(_) => self.breaks += 1,
            Err((_, wait)) if wait > 0 => {
                // One that follows an entry may be ordered all the same.
                let again = if self.s.fed { wait.min(1_000) } else { wait };
                if !matches!(how, Break::Blind(_)) {
                    self.put(self.now + again, What::Breaks(n));
                }
            }
            // Somebody was faster: again, if that was an honest app.
            Err(_) if how == Break::Each && !self.server.by_breaker => {
                self.put(self.now + 50, What::Breaks(n));
            }
            Err(_) => {}
        }
        if let Break::Blind(each) = self.s.how {
            self.put(self.now + each, What::Breaks(n));
        }
    }

    /// A change nobody can read to the group that starts at `from`.
    fn unreadable(&self, from: u64) -> pb::SubmitCommit {
        let epoch = self.server.epoch;
        let mut commit = vec![0, 1, 0, 2, 16];
        commit.extend(group_id(self.channel, from));
        commit.extend((epoch - from).to_be_bytes());
        commit.extend([3, 0, 0, 0]);
        pb::SubmitCommit {
            channel: self.channel,
            epoch,
            commit,
            head_sequence: self.server.head.max(self.server.entry.0),
            ..Default::default()
        }
    }

    fn trick(&mut self, n: usize) {
        let first = self.breakers().start;
        let trick = |n: usize| TRICKS[(n - first) % TRICKS.len()];
        // Not all against the same one.
        let whom = (self.breaks + n) % self.honest();
        let whom = self.apps[whom].device().device_key();
        let (epoch, start) = (self.server.epoch, self.server.start);
        let ordered = match trick(n) {
            Trick::Unreadable | Trick::Moves => {
                let submit = self.unreadable(start);
                self.order(n, &submit).map(|_| ())
            }
            Trick::Mislead | Trick::LeaveOut => {
                self.starts_without(n, whom, trick(n) == Trick::Mislead)
            }
        };
        let wait = match ordered {
            Ok(()) => TRICK_MS + random_below(TRICK_MS),
            Err((_, wait)) => wait.max(500),
        };
        self.put(self.now + wait, What::Breaks(n));
        if ordered.is_err() {
            return;
        }
        self.breaks += 1;
        if self.trace {
            println!("{:8} {n} tricks at {epoch}", self.now - self.began());
        }
        match trick(n) {
            Trick::Unreadable => {
                let mut next = self.breakers().filter(|n| trick(*n) == Trick::LeaveOut);
                if let Some(next) = next.next() {
                    self.put(self.now + 1, What::Breaks(next));
                }
            }
            Trick::Moves => self.moves(n),
            // The others change the group next, which whoever was misled
            // can't read.
            Trick::Mislead => self.feed(n),
            Trick::LeaveOut => {}
        }
    }

    /// Starts a group without `whom`, and `misleads` them into it.
    fn starts_without(
        &mut self,
        n: usize,
        whom: PublicKey,
        misleads: bool,
    ) -> Result<(), (ErrorCode, u64)> {
        let readers = self.apps[0].current_readers(self.channel).unwrap();
        let (epoch, channel) = (self.server.epoch, self.channel);
        let submit =
            |epoch: u64, commit: Vec<u8>, of: &moose_e2ee::encryption::Commit| pb::SubmitCommit {
                channel,
                epoch,
                commit,
                welcome: of.welcome.clone().unwrap(),
                tree: of.tree.clone().unwrap(),
                head_sequence: readers.head.sequence,
                ..Default::default()
            };
        let last = |d: &PublicKey| {
            let (_, last) = self.server.packages.get(d.as_bytes().as_slice())?;
            Some(last.clone())
        };
        let device = self.apps[n].device_mut();
        // With no new keys in them, both changes would be the same.
        device.renews = true;
        let device = &*device;
        let mut group = device.create_group(channel, epoch, readers.head).unwrap();
        let others = |d: &PublicKey| (*d != whom).then(|| last(d)).flatten();
        let started = device.reconcile(&mut group, &readers, &others, true);
        let started = started.unwrap().unwrap();
        group.merge_own_commit(device).unwrap();
        let mut both = vec![];
        for _ in 0..2 {
            let adds = device.reconcile(&mut group, &readers, &last, false);
            both.push(adds.unwrap().unwrap());
            group.discard_own_commit(device).unwrap();
        }
        group.delete(device).unwrap();
        let start = submit(epoch, started.commit.clone(), &started);
        let misled = submit(epoch + 1, both[0].commit.clone(), &both[1]);
        self.order(n, &start)?;
        if misleads {
            self.order(n, &misled)?;
        }
        Ok(())
    }

    /// The breaker `n` comes back on another device, which takes off those
    /// before.
    fn moves(&mut self, n: usize) {
        let log = self.apps[0].community().unwrap();
        let (sequence, head) = (log.head_sequence + 1, log.head_hash);
        if self.server.entry.0 >= sequence {
            // The apps haven't heard of the last one yet.
            return;
        }
        let at = self.now / 1000;
        let server = self.server.community.as_ref().unwrap();
        let who = self.moving.get_mut(&n).unwrap();
        who.state = AccountState::clone(server.account(&who.id()).unwrap());
        who.come_back();
        let entry = sign_entry(who, sequence, Some(head), at, steps_for(server, who));
        let app = &mut self.apps[n];
        goes_to(app, who);
        self.beside.remove(&n);
        let again = || SigningKey::from_seed(&who.device.to_seed());
        let before = std::mem::replace(&mut app.keys_mut().device, again()).public();
        let device = crate::Device::new(again(), who.id()).unwrap();
        let some = (0..10).map(|_| device.key_package().unwrap()).collect();
        let last = device.last_resort_key_package().unwrap();
        let packages = &mut self.server.packages;
        packages.remove(before.as_bytes().as_slice());
        packages.insert(device.device_key().to_vec(), (some, last));
        *app.device_mut() = device;
        self.server.entry = (sequence, n);
        self.appended(entry);
    }

    fn starts(&mut self, n: usize) {
        let (withholds, spares) = match self.s.how {
            Break::Start { withholds, spares } => (withholds, spares),
            _ => (false, false),
        };
        let how = self.how(n);
        let leaves_out = how == Break::LeaveOut;
        let own = matches!(how, Break::Falsely | Break::Mixed);
        let last = self.server.epoch - 1;
        let unreadable_at = (how == Break::Falsely).then_some(last);
        if unreadable_at.is_some_and(|at| {
            self.server.complained.contains(&at) || self.breakers().contains(&self.server.sent[&at])
        }) {
            return self.put(self.now + 200, What::Breaks(n));
        }
        if !leaves_out && !own && !self.breaks.is_multiple_of(2) {
            self.breaks += 1;
            self.put(self.now + 20_000, What::Breaks(n));
            return self.feed(n);
        }
        let readers = self.apps[0].current_readers(self.channel).unwrap();
        let epoch = self.server.epoch;
        let one = self.apps[1].device().device_key();
        let packages = |d: &PublicKey| {
            let (_, last) = self.server.packages.get(d.as_bytes().as_slice())?;
            (!leaves_out || *d == one).then(|| last.clone())
        };
        let owner = packages(&self.apps[0].device().device_key());
        let device = self.apps[n].device_mut();
        (device.renews, device.withholds) = (true, withholds);
        device.spares = owner.filter(|_| spares).into_iter().collect();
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
            unreadable_at,
            ..Default::default()
        };
        let wait = match self.order(n, &submit) {
            Ok(_) => 20_000,
            // Of a group that somebody just started.
            Err((_, wait)) => wait.max(50),
        };
        self.breaks += usize::from(wait == 20_000);
        self.put(self.now + wait, What::Breaks(n));
    }

    /// The first app is added anew without a welcome, where it is in the
    /// group and the breaker's app is in step.
    fn take_out(&mut self, n: usize) {
        self.put(self.now + 100, What::Breaks(n));
        let victim = self.apps[0].device().device_key();
        let app = &mut self.apps[n];
        let Some(readers) = app.current_readers(self.channel) else {
            return;
        };
        let mut group = {
            let Some(slot) = app.slots_mut().get_mut(&self.channel) else {
                return;
            };
            if slot.sent_commit().is_some() || slot.unordered() {
                return;
            }
            let Some(group) = slot.group_mut().take() else {
                return;
            };
            if group.epoch() != self.server.epoch || self.out_since.is_some() {
                *slot.group_mut() = Some(group);
                return;
            }
            group
        };
        let package = self.server.packages[victim.as_bytes().as_slice()].1.clone();
        let renew = moose_e2ee::encryption::Renew {
            regardless: [victim].into(),
            ..Default::default()
        };
        let packages = |d: &PublicKey| (*d == victim).then(|| package.clone());
        let made = app
            .device()
            .reconcile_renewing(&mut group, &readers, &renew, &packages, false);
        *app.slots_mut().get_mut(&self.channel).unwrap().group_mut() = Some(group);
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
        let mut group = app
            .slots_mut()
            .get_mut(&self.channel)
            .unwrap()
            .group_mut()
            .take()
            .unwrap();
        if ordered {
            group.merge_own_commit(app.device()).unwrap();
            self.breaks += 1;
        } else {
            group.discard_own_commit(app.device()).unwrap();
        }
        *app.slots_mut().get_mut(&self.channel).unwrap().group_mut() = Some(group);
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
            What::Enters => {
                self.feed(1);
                self.put(at + self.s.entries, What::Enters);
            }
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
        let mut online = self.apps[0].online().clone();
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
            e.online_mut().clone_from(&online);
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
            e.set_signed_in(true);
            e.set_names_key_looked(true);
            e.set_presence_known(true);
            e.set_published(true);
            e.set_packages_dated(Some((0, u64::MAX)));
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
            let group = e.slots()[&self.channel].group().as_ref();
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
    /// Whether the owner was told that the group keeps breaking, and how many
    /// apps told their person.
    told_owner: bool,
    told: usize,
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
    if s.entries > 0 {
        w.put(w.now + s.entries, What::Enters);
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
    if w.trace {
        for t in texts.iter().filter(|t| until(t.stored, t) > 60_000) {
            let (at, waited) = (t.at - w.began(), until(t.stored, t));
            println!("{at:8} {} wrote, stored after {waited} ms", t.by);
        }
        for t in texts.iter().filter(|t| read(t).is_none()) {
            let lacks = (0..honest).filter(|n| *n != t.by && !t.heard.contains_key(n));
            let lacks: Vec<_> = lacks.collect();
            println!(
                "{:8} {} wrote, stored {:?}: unread by {lacks:?}",
                t.at - w.began(),
                t.by,
                t.stored.map(|at| at - w.began())
            );
        }
    }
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
        told_owner: w.told.contains(&0),
        told: w.told.len(),
        outs: w.outs.len(),
        out_ms: (w.outs.iter().copied())
            .chain(w.out_since.map(|since| end - since))
            .max()
            .unwrap_or(0),
    };
    if s.entries > 0 || w.counts {
        let mut waited = w.followed.clone();
        waited.extend(w.server.unfollowed.iter().map(|(_, at, _)| end - at));
        waited.sort_unstable();
        let (all, now) = (waited.len(), w.now);
        let left = |of| {
            (0..honest)
                .filter(|n| World::standing(of, *n, now) <= 2.0)
                .count()
        };
        println!(
            "  {all} entries, followed after {:.1} s in the middle and {:.1} s at most; {} changes refused of those who broke nothing; at the end {} of {honest} may make changes, {} start groups; new groups after {:?} s",
            waited.get(all / 2).map_or(0.0, |ms| *ms as f64 / 1e3),
            waited.last().map_or(0.0, |ms| *ms as f64 / 1e3),
            w.honest_refused,
            left(&w.server.faults),
            left(&w.server.complaints),
            w.starts
                .iter()
                .map(|at| at.saturating_sub(end - s.minutes * 60_000) / 1000)
                .collect::<Vec<_>>(),
        );
    }
    let of_keys = |(id, kind): (u64, pb::content::Kind)| {
        let told = matches!(kind, pb::content::Kind::KeysTold(_));
        told.then(|| w.server.messages[id as usize - 1].envelope.len())
    };
    let of_keys: Vec<usize> = w.controls(0).into_iter().filter_map(of_keys).collect();
    println!(
        "  keys told {} times, {} bytes to all",
        of_keys.len(),
        of_keys.iter().sum::<usize>() * w.apps.len()
    );
    println!(
        "{s:?}\n  {} breaks, {} new groups, {} MB sent and fetched; {} texts: {} changes refused as too many, {} for their size; waited {:.1} s in the middle, {:.1} s at most, {:.1} s to be read by all; not sent {}, not read by all {late}; the first out {} times, {:.1} s at most; {} came back, in {:.1} s at most, and started {} groups; {} apps told; {:?}",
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
        told.told,
        started.elapsed()
    );
    told
}

fn number(name: &str, or: u64) -> u64 {
    let set = std::env::var(name).ok().and_then(|v| v.parse().ok());
    set.unwrap_or(or)
}

/// Two people open the app while the server takes the conversation over and
/// has no key packages of theirs. Neither can add the other, so each starts the
/// group anew; that ends once the server takes their packages.
#[test]
fn two_whose_key_packages_came_late_end_in_one_group() {
    for _ in 0..5 {
        two_come_late();
    }
}

fn two_come_late() {
    let mut w = World::new(Setting::of(3, 0, Break::Each, 0));
    let channel = w.channel;
    w.server.packages.clear();
    // Somebody else's group, who is gone by then.
    w.away.extend([0, 1]);
    w.apps[2].send_text(channel, "hello", w.now);
    w.apps[2].sync_slot(channel);
    w.apps[2].pump();
    w.after(2);
    w.run(60_000);
    assert_eq!(w.starts.len(), 1);
    w.returns(2);
    // And never comes back.
    w.what.insert(w.count, What::Tick(2));
    // Each leaves the others the first minute to add it.
    let fails_ms = 180_000;
    w.server.fails_until = w.now + fails_ms;
    for n in 0..2 {
        w.away.remove(&n);
        w.apps[n].set_time(w.now);
        w.apps[n].set_published(false);
        w.apps[n].publish_once_listed();
        w.apps[n].sync_slot(channel);
        w.apps[n].pump();
        w.after(n);
    }
    w.run(fails_ms);
    let apart = w.starts.len();
    assert!(apart > 2, "each took the other's place");
    let waited = w.now;
    while w.server.packages.len() < 2 {
        assert!(w.now < waited + 100_000, "no packages came");
        w.run(100);
    }
    let there = w.starts.len();
    w.run(120_000);
    println!("{apart} starts, {} after", w.starts.len() - there);
    assert!(w.starts.len() <= there + 1);
    for by in 0..2 {
        let (at, body) = (w.now, format!("from {by}"));
        w.apps[by].send_text(channel, &body, at);
        let (stored, heard) = (None, BTreeMap::new());
        w.texts.push(Text {
            body,
            at,
            by,
            stored,
            heard,
        });
        w.after(by);
        w.run(10_000);
        assert!(w.texts[by].heard.contains_key(&(1 - by)), "from {by}");
    }
}

/// The packages of somebody away for weeks ran out, and the others found so
/// again and again. They let that person in as they come back, who starts no
/// group: many may only read.
#[test]
fn who_is_back_after_weeks_is_let_in_within_seconds() {
    for members in [3, 70] {
        let mut w = World::new(Setting {
            online: 3,
            ..Setting::of(members, 0, Break::Each, 0)
        });
        let channel = w.channel;
        let back = w.apps[2].device().device_key();
        let ran_out = (vec![], b"ran out".to_vec());
        w.server.packages.insert(back.to_vec(), ran_out);
        w.returns(2);
        // Only as this test says.
        w.what.insert(w.count, What::Tick(2));
        w.apps[0].send_text(channel, "hello", w.now);
        for n in 0..2 {
            w.apps[n].sync_slot(channel);
            w.apps[n].pump();
            w.after(n);
            w.run(70_000);
        }
        for n in 0..2 {
            let entry = w.apps[n].unclaimable_mut().entry(back).or_default();
            (entry.at, entry.times) = (w.now, 8);
        }
        let (starts, epoch) = (w.starts.len(), w.server.epoch);
        w.returns(2);
        w.apps[2].set_published(false);
        w.apps[2].publish_once_listed();
        w.apps[2].pump();
        w.after(2);
        w.run(5_000);
        assert!(!w.back.contains_key(&2), "{members}: still out");
        assert_eq!((w.starts.len(), w.server.epoch), (starts, epoch + 1));
    }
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
            spares: number("SPARES", 0) == 1,
        },
        Ok("leave") => Break::LeaveOut,
        Ok("falsely") => Break::Falsely,
        Ok("mixed") => Break::Mixed,
        Ok("tricks") => Break::Tricks,
        Ok("blind") => Break::Blind(number("EVERY_MS", 300)),
        _ => Break::Each,
    };
    broken(Setting {
        online: number("ONLINE", members as u64) as usize,
        managing: number("MANAGING", 0) == 1,
        returning: number("RETURNING", 0) as usize,
        fed: number("FED", 0) == 1,
        listing: number("LISTING", 0) == 1,
        holding: number("HOLDING", 0) == 1,
        entries: number("ENTRIES_MS", 0),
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
        assert!(told.told_owner);
    }
}

/// As a new group's first commit is where the group is large.
#[test]
fn a_group_whose_commits_are_a_page_each_is_started_once_for_each_break() {
    let told = broken(Setting {
        page: 1,
        ..Setting::of(12, 1, Break::Each, 10)
    });
    // Every second break is a new group itself.
    let most = told.breaks + told.breaks.div_ceil(2) + 1;
    assert!(told.breaks > 1 && told.starts <= most, "{}", told.starts);
    assert!(told.sent_ms <= 45_000, "{} ms", told.sent_ms);
    assert!(told.told_owner);
}

/// What breaks a group may show only at a later change of somebody else.
#[test]
fn groups_that_break_later_are_told_by_every_app_that_meets_it() {
    for (members, withholds, spares) in [
        (5, true, false),
        (12, true, false),
        (12, true, true),
        (12, false, false),
    ] {
        let how = Break::Start { withholds, spares };
        let told = broken(Setting {
            calm: 5,
            ..Setting::of(members, 1, how, 6)
        });
        assert!(told.breaks > 10, "{} breaks", told.breaks);
        assert_eq!((told.never, told.unread), (0, 0));
        assert!(told.sent_ms <= 45_000, "a text waited {} ms", told.sent_ms);
        let met = members - 1 - usize::from(spares);
        assert_eq!(told.told, if withholds { met } else { 0 });
    }
}

/// The one who isn't left out sees nothing wrong.
#[test]
fn groups_without_most_members_are_told_by_each_of_those() {
    for members in [5, 12] {
        let told = broken(Setting {
            calm: 5,
            ..Setting::of(members, 1, Break::LeaveOut, 6)
        });
        assert!(told.breaks > 10, "{} breaks", told.breaks);
        assert_eq!((told.never, told.unread), (0, 0));
        assert!(told.sent_ms <= 45_000, "a text waited {} ms", told.sent_ms);
        assert_eq!(told.told, members - 2);
    }
}

/// Whatever they do so that it shows only later, or elsewhere.
#[test]
fn tricks_delay_texts_and_stop_none() {
    let told = broken(Setting {
        calm: 5,
        ..Setting::of(12, 4, Break::Tricks, 6)
    });
    assert!(told.breaks > 20, "{} breaks", told.breaks);
    assert!(told.told_owner);
    assert_eq!(told.never, 0);
    assert!(told.sent_ms <= 45_000, "a text waited {} ms", told.sent_ms);
}

/// In a group too large to bound every change, those others can't read are,
/// and complaints with them.
#[test]
fn a_member_who_breaks_a_larger_group_soon_can_no_more() {
    for how in [Break::Each, Break::Falsely] {
        let told = broken(Setting {
            online: 8,
            entries: 60_000,
            ..Setting::of(42, 1, how, 10)
        });
        assert!(told.breaks > 0 && told.starts <= 11, "{}", told.starts);
        assert_eq!(told.never, 0);
        assert!(told.sent_ms <= 60_000, "a text waited {} ms", told.sent_ms);
    }
}

#[test]
fn someone_taken_out_again_and_again_is_back_within_seconds_each_time() {
    let told = broken(Setting::of(4, 1, Break::TakeOut, 5));
    assert!(told.outs > 5, "back {} times", told.outs);
    assert!(told.out_ms <= 45_000, "out for {} ms", told.out_ms);
    assert!(told.sent_ms <= 90_000, "a text waited {} ms", told.sent_ms);
}

impl World {
    fn quiet(members: usize) -> Setting {
        Setting::of(members, 0, Break::Each, 0)
    }

    /// The app `n` is let into a group that all seem to be in and nobody else
    /// is, at the step where the others are.
    fn stands_apart(&mut self, n: usize) {
        let (channel, epoch) = (self.channel, self.server.epoch);
        let e = &mut self.apps[n];
        let readers = e.current_readers(channel).unwrap();
        let old = e
            .slots_mut()
            .get_mut(&channel)
            .unwrap()
            .group_mut()
            .take()
            .unwrap();
        assert_eq!(old.epoch(), epoch);
        let mut keys = old.channel_keys(channel);
        keys.retain(|k| k.epoch < epoch);
        old.delete(e.device()).unwrap();
        let last = |d: &PublicKey| {
            let (_, last) = self.server.packages.get(d.as_bytes().as_slice())?;
            Some(last.clone())
        };
        let device = e.device();
        let mut group = device
            .create_group(channel, epoch - 1, readers.head)
            .unwrap();
        let adds = device.reconcile(&mut group, &readers, &last, true);
        adds.unwrap().unwrap();
        group.merge_own_commit(device).unwrap();
        group.adopt_channel_keys(channel, keys);
        assert_eq!(group.epoch(), epoch);
        let slot = e.slots_mut().get_mut(&channel).unwrap();
        *slot.alone_with_mut() = Some(crate::groups::place::AloneWith::nobody(group.start()));
        *slot.group_mut() = Some(group);
        e.stands_in_another(channel, channel);
        self.notes_key(n);
    }

    /// Keeps under which entry the key was made that the app `n` seals with.
    fn notes_key(&mut self, n: usize) {
        let slot = self.apps[n].slots().get(&self.channel);
        let group = slot.and_then(|s| s.group().as_ref());
        let key = group.and_then(|g| Some((g.key_now(self.channel)?, g.head()?.sequence)));
        if let Some((key, head)) = key {
            self.made.entry(key).or_insert(head);
        }
    }

    /// The server is put back to where the group had made so many steps less, but
    /// for what was written.
    fn put_back(&mut self, steps: u64) {
        let s = &mut self.server;
        s.epoch = s.start.max(s.epoch.saturating_sub(steps));
        let epoch = s.epoch;
        s.commits.retain(|c| c.epoch < epoch);
        s.welcomes.retain(|of, _| *of < epoch);
        s.links.retain(|link| link.to_epoch <= epoch);
        s.head = s.commits.last().map_or(0, |c| c.head_sequence);
        (s.lease, s.started) = (None, None);
    }

    fn writes(&mut self, by: usize, body: &str) {
        self.apps[by].send_text(self.channel, body, self.now);
        self.texts.push(Text {
            body: body.into(),
            at: self.now,
            by,
            stored: None,
            heard: BTreeMap::new(),
        });
        self.after(by);
    }

    /// The app `n` is opened again, and has the log's entries since.
    fn is_back(&mut self, n: usize) {
        let log = self.apps[0].log().to_vec();
        let known = self.apps[n].log().len();
        for entry in &log[known..] {
            self.apps[n].take_entry(entry);
        }
        self.returns(n);
    }

    /// The app `n` is closed from now on.
    fn closes(&mut self, n: usize) {
        let next = self.count + 1;
        self.returns(n);
        // Only as a test says.
        self.what.insert(next, What::Tick(n));
    }

    /// It was closed, and is opened for good; or only its line was gone.
    fn opens(&mut self, n: usize, closed: bool) {
        if closed {
            let e = &mut self.apps[n];
            let mut restored = Engine::restore(&e.snapshot(), e.server_name()).unwrap();
            restored.online_mut().clone_from(e.online());
            restored.hear_server_clock(self.now / 1000, self.now / 1000);
            *e = restored;
        }
        let next = self.count + 1;
        self.is_back(n);
        self.what.insert(next, What::Tick(n));
    }

    /// The others take the place of a group that one stands apart from.
    fn come_together(&mut self) {
        let epoch = self.server.epoch;
        while self.server.epoch == epoch {
            // Nothing may follow an entry that adds no device.
            self.somebody_joins();
            let until = self.now + 180_000;
            while self.server.epoch == epoch && self.now < until {
                self.run(100);
            }
        }
    }

    /// The member of the app `n` says these things of keys at once, if it is in
    /// the group.
    fn says(&mut self, n: usize, kinds: impl IntoIterator<Item = pb::content::Kind>) -> bool {
        let (channel, epoch) = (self.channel, self.server.epoch);
        for kind in kinds {
            let e = &self.apps[n];
            let group = e.slots()[&channel].group().as_ref();
            let Some(group) = group.filter(|g| g.epoch() == epoch) else {
                return false;
            };
            let content = pb::Content { kind: Some(kind) };
            // Not while its group forms anew.
            let Ok(envelope) = e.device().seal(group, content, None, e.now()) else {
                return false;
            };
            let said = pb::SendMessage {
                channel,
                epoch,
                envelope,
                control: true,
                ..Default::default()
            };
            self.answer(n, Request::SendMessage(said));
        }
        true
    }

    /// The keys the app `n` had where it stood, up to now.
    fn keys_of(&self, n: usize) -> Vec<pb::EpochKey> {
        let group = self.apps[n].slots()[&self.channel]
            .group()
            .as_ref()
            .unwrap();
        let own = |epoch| group.own_keys(self.channel, epoch).into_iter();
        let key = |epoch| {
            own(epoch).map(move |key| pb::EpochKey {
                epoch,
                key: key.to_vec(),
            })
        };
        (0..=self.server.epoch).flat_map(key).collect()
    }

    /// Something else is said that isn't shown, so many times.
    fn much_is_said(&mut self, times: usize) {
        (0..times).for_each(|_| self.stores_unread(true));
    }

    /// Something is stored that no key opens, marked as if one did.
    fn stores_made_up(&mut self) {
        self.stores_unread(false);
    }

    fn stores_unread(&mut self, control: bool) {
        let id = self.server.messages.len() as u64 + 1;
        let epoch = self.server.epoch;
        let envelope = pb::Envelope {
            group_id: self.channel.to_be_bytes().to_vec(),
            epoch,
            nonce: moose_core::keys::random_bytes::<24>().to_vec(),
            ciphertext: vec![1; 600],
            key_mark: moose_core::keys::random_bytes::<32>().to_vec(),
        };
        let stored = pb::StoredMessage {
            id,
            channel: self.channel,
            epoch,
            envelope: envelope.encode_to_vec(),
            server_time: self.now / 1000,
            control,
            ..Default::default()
        };
        self.server.messages.push(stored.clone());
        self.tell_all(E::Message(stored));
    }

    /// What the control messages say that `reader` can open.
    fn controls(&self, reader: usize) -> Vec<(u64, pb::content::Kind)> {
        let group = self.apps[reader].slots()[&self.channel].group().as_ref();
        let opened = |m: &pb::StoredMessage| {
            let opened = group?.open(&m.envelope).ok()?;
            Some((m.id, opened.content.kind?))
        };
        let control = self.server.messages.iter().filter(|m| m.control);
        control.filter_map(opened).collect()
    }

    /// How many messages told keys, and asked for some.
    fn told_and_asked(&self, reader: usize) -> (usize, usize) {
        let kinds = self.controls(reader);
        let told = |(_, k): &&(u64, _)| matches!(k, pb::content::Kind::KeysTold(_));
        let asked = |(_, k): &&(u64, _)| matches!(k, pb::content::Kind::KeysWanted(_));
        let count = |of: &dyn Fn(&&(u64, pb::content::Kind)) -> bool| {
            kinds.iter().filter(|k| of(k)).count()
        };
        (count(&told), count(&asked))
    }

    fn unread(&self) -> Vec<(String, Vec<usize>)> {
        let lacks = |t: &Text| {
            let all = (0..self.apps.len()).filter(|n| *n != t.by && !t.heard.contains_key(n));
            (t.body.clone(), all.collect::<Vec<_>>())
        };
        let all = self.texts.iter().map(lacks);
        all.filter(|(_, n)| !n.is_empty()).collect()
    }
}

/// One app writes in a group of its own, and so do the others in theirs. One of
/// them is away meanwhile, and one comes back only once all is told.
#[test]
fn what_was_written_apart_is_read_by_all_once_they_are_together() {
    for members in [3, 6, 12] {
        let mut w = World::new(World::quiet(members));
        w.settle();
        let away = members - 1;
        w.returns(away);
        // Only as this test says.
        w.what.insert(w.count, What::Tick(away));
        w.stands_apart(1);
        w.writes(1, "apart");
        w.run(2_000);
        w.writes(0, "together");
        w.run(2_000);
        assert!(w.unread().len() == 2);
        // Nothing shows it before the group changes, as for a device that
        // somebody lists.
        let epoch = w.server.epoch;
        while w.server.epoch == epoch {
            w.somebody_joins();
            w.run(180_000);
        }
        w.unread().iter().for_each(|(_, n)| assert_eq!(n, &[away]));
        w.is_back(away);
        w.run(90_000);
        assert_eq!(w.unread(), []);
        let (told, asked) = w.told_and_asked(0);
        // A few for each text: each believes half of the others.
        assert!(
            (1..=6).contains(&told) && asked <= 16,
            "{told} told, {asked} asked"
        );
    }
}

/// Whoever was apart closes the app before the key is told, or as it is; or only
/// the line is gone.
#[test]
fn a_key_is_told_however_long_after() {
    const DAY_MS: u64 = 86_400_000;
    for (away_ms, closed, telling) in [
        (7_200_000, true, false),
        (7_200_000, false, true),
        (3 * DAY_MS, true, true),
        (3 * DAY_MS, false, false),
    ] {
        let mut w = World::new(World::quiet(3));
        w.settle();
        w.stands_apart(1);
        w.writes(1, "apart");
        w.run(2_000);
        w.come_together();
        let telling_now = |w: &World| {
            let said = |o: &crate::Outgoing| matches!(o, crate::Outgoing::Control(_));
            w.apps[1].outbox().queue(w.channel).iter().any(said)
        };
        let until = w.now + 60_000;
        let mut due = false;
        while !(due && (!telling || telling_now(&w))) {
            assert!(w.now < until, "nothing to tell");
            w.run(1);
            due |= w.apps[1].told_keys_wakeup().is_some();
        }
        w.closes(1);
        w.run(away_ms);
        assert_eq!(w.unread(), [("apart".into(), vec![0, 2])]);
        w.opens(1, closed);
        w.run(120_000);
        assert_eq!(w.unread(), [], "{away_ms} {closed} {telling}");
    }
}

/// And whoever is back, when nobody else is there who could tell it.
#[test]
fn who_was_away_as_a_key_was_told_reads_the_text_once_somebody_has_it() {
    for closed in [false, true] {
        let mut w = World::new(Setting {
            history: false,
            ..World::quiet(4)
        });
        w.settle();
        w.stands_apart(1);
        w.writes(1, "apart");
        w.run(2_000);
        assert_eq!(w.unread(), [("apart".into(), vec![0, 2, 3])]);
        w.closes(3);
        w.come_together();
        w.run(120_000);
        assert_eq!(w.unread(), [("apart".into(), vec![3])]);
        w.much_is_said(120);
        (0..3).for_each(|n| w.closes(n));
        w.opens(3, closed);
        w.run(65 * 60_000);
        assert_eq!(w.unread(), [("apart".into(), vec![3])]);
        (0..3).for_each(|n| w.opens(n, closed));
        w.run(120_000);
        assert_eq!(w.unread(), [], "{closed}");
    }
}

/// By telling its key among many others, so that those who have it are silent
/// and those who lack it can't keep it; before they can try it, and whenever
/// somebody asks, from more than one device. Where not all may read it, by
/// telling it only those who have it.
#[test]
fn nobody_hides_what_was_written_apart() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Way {
        AmongOthers,
        ToWhoHasIt,
        PastTheMost,
        AfterBrokenBoxes,
    }
    use Way::*;
    for way in [AmongOthers, ToWhoHasIt, PastTheMost, AfterBrokenBoxes] {
        let history = way == AmongOthers;
        let mut w = World::new(Setting {
            history,
            ..World::quiet(7)
        });
        w.settle();
        w.stands_apart(1);
        w.writes(1, "apart");
        w.run(2_000);
        let mut right = w.keys_of(1);
        let (right, before) = (right.pop().unwrap(), right.pop().unwrap());
        let made_up = |_| pb::EpochKey {
            epoch: right.epoch,
            key: moose_core::keys::random_bytes::<32>().to_vec(),
        };
        let hide = |w: &mut World, by: usize| {
            let readers = w.apps[by].current_readers(w.channel).unwrap();
            let mut holders: Vec<PublicKey> = readers.devices.into_keys().collect();
            if way == ToWhoHasIt {
                holders = [1, 5, 6].map(|n| w.apps[n].device().device_key()).to_vec();
            }
            let mut keys: Vec<_> = (1..64).map(made_up).collect();
            let mut first = pb::KeysTold::default();
            let step = |k: &pb::EpochKey| (k.epoch, k.key.as_slice().try_into().unwrap());
            let to: Vec<_> = holders.iter().map(|holder| (*holder, 0)).collect();
            let mut sealed = moose_core::told::seal(&[step(&before), step(&right)], &to).0;
            if way == AmongOthers {
                keys.push(right.clone());
            } else {
                first.sealed = vec![sealed.clone()];
            }
            if way == AfterBrokenBoxes {
                for holder in &holders {
                    let mut broken = [7; 38];
                    broken[..6].copy_from_slice(&holder.as_bytes()[..6]);
                    let to = &mut sealed.steps[0].to;
                    (0..4).for_each(|_| drop(to.splice(..0, broken)));
                }
                first.sealed = vec![sealed];
            }
            if matches!(way, AmongOthers | PastTheMost) {
                first.keys = keys;
            }
            let more = (0..2).map(|_| pb::KeysTold {
                keys: (0..64).map(made_up).collect(),
                ..Default::default()
            });
            let kinds = [first].into_iter().chain(more);
            w.says(by, kinds.map(pb::content::Kind::KeysTold))
        };
        assert!([5, 6].map(|by| hide(&mut w, by)) == [true; 2]);
        w.come_together();
        let mut hidden = [0; 2];
        let end = w.now + 120_000;
        while w.now < end {
            let (_, asked) = w.told_and_asked(5);
            for (n, hidden) in hidden.iter_mut().enumerate() {
                if *hidden <= asked && hide(&mut w, 5 + n) {
                    *hidden = asked + 1;
                }
            }
            w.run(50);
        }
        assert!(hidden.iter().all(|n| *n > 0));
        let honest = |(_, n): &(String, Vec<usize>)| n.iter().any(|n| *n < 5);
        assert!(!w.unread().iter().any(honest), "{way:?}: {:?}", w.unread());
    }
}

/// Each time for the key of another step, which those who have it tell.
#[test]
fn who_asks_for_many_keys_keeps_nobody_from_theirs() {
    let mut w = World::new(World::quiet(4));
    w.settle();
    for _ in 0..12 {
        w.come_together();
        w.run(20_000);
    }
    w.stands_apart(1);
    w.writes(1, "apart");
    w.run(2_000);
    let apart = w.keys_of(1).pop().unwrap().epoch;
    w.closes(2);
    w.come_together();
    w.run(400_000);
    w.much_is_said(120);
    let mut keys = w.keys_of(3);
    keys.retain(|k| k.epoch != apart);
    assert!(keys.len() > 12, "{} keys", keys.len());
    for key in keys.iter().cycle().take(24) {
        let nonce = moose_core::keys::random_bytes::<24>();
        let of = key.key.as_slice().try_into().unwrap();
        let texts = vec![pb::MarkedText {
            epoch: key.epoch,
            nonce: nonce.to_vec(),
            key_mark: moose_e2ee::encryption::key_mark(of, &nonce)[..moose_core::told::MARK]
                .to_vec(),
        }];
        let wanted = pb::KeysWanted { texts };
        assert!(w.says(3, [pb::content::Kind::KeysWanted(wanted)]));
        w.run(22_000);
    }
    assert_eq!(w.unread(), [("apart".into(), vec![2])]);
    w.closes(3);
    w.opens(2, true);
    w.run(120_000);
    assert_eq!(w.unread(), []);
}

/// As one who wrote would, so nobody sees who did.
#[test]
fn who_stood_apart_and_wrote_nothing_tells_the_keys_too() {
    let mut w = World::new(World::quiet(3));
    w.settle();
    w.stands_apart(1);
    w.run(2_000);
    let key = w.keys_of(1).pop().unwrap();
    w.come_together();
    w.run(60_000);
    let of = |(_, kind)| match kind {
        pb::content::Kind::KeysTold(told) => told.keys,
        _ => vec![],
    };
    assert!(w.controls(0).into_iter().flat_map(of).any(|k| k == key));
}

/// Where nobody may read what was there before them, those who were there when
/// it was written read it all the same, and who came later gets no key of it.
#[test]
fn who_was_there_reads_what_was_written_apart_and_who_came_later_does_not() {
    for newcomer in [false, true] {
        let mut w = World::new(Setting {
            history: false,
            ..World::quiet(4)
        });
        w.settle();
        // The next change of who reads adds a device, or takes one away.
        while (w.apps[0].log_head() % 2 == 1) == newcomer {
            w.feed(2);
            w.run(30_000);
        }
        w.stands_apart(1);
        w.writes(1, "apart");
        w.run(2_000);
        w.writes(0, "together");
        w.run(2_000);
        let epoch = w.server.epoch;
        w.feed(2);
        // What is on its way as they hear of it was told before.
        w.run(200);
        let before = w.server.messages.len() as u64;
        // Also where the one who stands apart claims the change first.
        w.run(60_000);
        assert_eq!(w.unread(), []);
        let told: Vec<pb::KeysTold> = (w.controls(0).into_iter())
            .filter_map(|(id, k)| match k {
                pb::content::Kind::KeysTold(told) if id > before => Some(told),
                _ => None,
            })
            .collect();
        // Of the steps before; those since are the newcomer's too.
        let to_all = |t: &pb::KeysTold| t.keys.iter().any(|k| k.epoch <= epoch);
        assert_eq!(told.iter().any(to_all), !newcomer);
        assert_eq!(told.iter().any(|t| !t.sealed.is_empty()), newcomer);
        let there: Vec<PublicKey> = w.apps.iter().map(|e| e.device().device_key()).collect();
        let there = |of: &[u8]| there.iter().any(|d| d.as_bytes().starts_with(&of[..6]));
        for told in told {
            let steps = told.sealed.iter().flat_map(|s| &s.steps);
            assert!(steps.flat_map(|s| s.to.chunks_exact(38)).all(there));
        }
    }
}

/// However many steps the group took since.
#[test]
fn who_was_away_reads_what_was_written_apart_after_hundreds_of_steps() {
    let mut w = World::new(Setting {
        history: false,
        ..World::quiet(4)
    });
    w.settle();
    w.stands_apart(1);
    w.writes(1, "apart");
    w.run(2_000);
    w.closes(3);
    let from = w.server.epoch;
    while w.server.epoch < from + 260 {
        w.come_together();
    }
    w.run(60_000);
    assert_eq!(w.unread(), [("apart".into(), vec![3])]);
    w.opens(3, true);
    w.run(180_000);
    assert_eq!(w.unread(), []);
    nobody_was_told_too_much(&w, 2);
}

/// It may be one that somebody tells the key of, so it is asked for all the
/// time, ever less often.
#[test]
fn a_text_nobody_can_open_costs_no_more_than_twice_what_is_sent_without() {
    for members in [20, 40] {
        let sent = |bad: usize, hours: u64| {
            let mut w = World::new(World::quiet(members));
            w.settle();
            w.bytes = 0;
            (0..bad).for_each(|_| w.stores_made_up());
            for n in 1..8 {
                w.writes(n, &format!("text {n}"));
                w.feed(n);
                w.run(60_000);
            }
            // Whoever was away reads it back.
            for n in 8..12 {
                w.closes(n);
                w.run(10_000);
                w.opens(n, false);
                w.run(60_000);
            }
            w.run(hours * 3_600_000);
            assert_eq!(w.unread(), []);
            let (told, asked) = w.told_and_asked(0);
            // What says who the sender is takes 480 bytes of each.
            let of_4_kib = |m: &pb::StoredMessage| m.envelope.len() < 4_300;
            let controls = |m: &&pb::StoredMessage| m.control;
            assert!(w.server.messages.iter().filter(controls).all(of_4_kib));
            println!(
                "{members}, {bad} bad, {hours} h: {} bytes, {told} told, {asked} asked",
                w.bytes
            );
            // A few each time, as each believes half of the others.
            assert!(bad > 1 || asked <= 30, "{asked} asked");
            w.bytes
        };
        let hours = number("HOURS", 6);
        let (without, with) = (sent(0, hours), sent(1, hours));
        assert!(with <= 2 * without, "{with} bytes, and {without} without");
        if members == 20 {
            // To each device for each such text, of which it is 1 KiB itself.
            let many = sent(200, hours).saturating_sub(without) / (200 * members as u64);
            assert!(many <= 5 * 1024, "{many} bytes");
        }
    }
}

/// What a member's changed app may do about keys, at random.
fn attack(w: &mut World, by: usize) {
    use moose_core::told::{self, MARK, Step};
    let channel = w.channel;
    let below = |n: usize| random_below(n as u64) as usize;
    let made_up = |epoch: u64| (epoch, moose_core::keys::random_bytes::<32>());
    let epoch = w.server.epoch;
    let some_epoch = || epoch.saturating_sub(random_below(6));
    // It has every key there is, and tells nobody by whom.
    let all: Vec<Step> = w.made.keys().copied().collect();
    let one = || match below(3) {
        0 => made_up(some_epoch()),
        _ => all[all.len().saturating_sub(1 + below(12))],
    };
    let texts: Vec<pb::MarkedText> = (w.server.messages.iter().rev())
        .filter(|m| !m.control)
        .take(40)
        .map(|m| {
            let e = pb::Envelope::decode(m.envelope.as_slice()).unwrap();
            pb::MarkedText {
                epoch: m.epoch,
                nonce: e.nonce,
                key_mark: e.key_mark[..MARK].to_vec(),
            }
        })
        .collect();
    let devices: Vec<PublicKey> = {
        let readers = w.apps[by].current_readers(channel).unwrap();
        readers.devices.keys().copied().collect()
    };
    let told = |told| pb::content::Kind::KeysTold(told);
    let kind = match below(6) {
        // The right key among many others, before or after them.
        0 => {
            let mut keys: Vec<Step> = (0..63).map(|_| made_up(some_epoch())).collect();
            keys.insert(below(64), one());
            let key = |(epoch, key): Step| pb::EpochKey {
                epoch,
                key: key.to_vec(),
            };
            told(pb::KeysTold {
                keys: keys.into_iter().map(key).collect(),
                ..Default::default()
            })
        }
        // Sealed to some, with boxes that are of no use before the right ones.
        1 | 2 => {
            let sealed = (0..1 + below(3)).map(|_| {
                let steps: Vec<Step> = (0..1 + below(4)).map(|_| one()).collect();
                let to = (0..below(devices.len() + 1))
                    .map(|_| (devices[below(devices.len())], below(steps.len())));
                let to: Vec<_> = to.collect();
                let (mut sealed, _) = told::seal(&steps, &to);
                let i = below(sealed.steps.len());
                let step = &mut sealed.steps[i];
                match below(4) {
                    0 => {
                        let mut broken = devices[below(devices.len())].as_bytes()[..6].to_vec();
                        broken.extend(moose_core::keys::random_bytes::<32>());
                        step.to.splice(..0, broken);
                    }
                    1 if !step.to.is_empty() => {
                        let at = below(step.to.len());
                        step.to[at] ^= 1;
                    }
                    2 => {
                        let at = below(step.key.len());
                        step.key[at] ^= 1;
                    }
                    _ => {}
                }
                sealed
            });
            told(pb::KeysTold {
                sealed: sealed.collect(),
                ..Default::default()
            })
        }
        // For what waits, or what looks much like it.
        n => {
            let mut wanted: Vec<_> = texts.into_iter().take(1 + below(40)).collect();
            if n == 3 {
                let nonce = |t: &mut pb::MarkedText| t.nonce[0] ^= 1;
                wanted.iter_mut().for_each(nonce);
            }
            if n == 5 {
                w.stores_made_up();
            }
            pb::content::Kind::KeysWanted(pb::KeysWanted { texts: wanted })
        }
    };
    w.says(by, [kind]);
}

/// No app but `but` told a key to a device that may not have it.
fn nobody_was_told_too_much(w: &World, but: usize) {
    let (e, channel) = (&w.apps[0], w.channel);
    let group = e.slots()[&channel].group().as_ref().unwrap();
    let but = w.apps[but].device().device_key();
    let mut told_keys = 0;
    for m in w.server.messages.iter().filter(|m| m.control) {
        let (Ok(o), Some(&head)) = (group.open(&m.envelope), w.said_at.get(&m.id)) else {
            continue;
        };
        let Some(pb::content::Kind::KeysTold(told)) = o.content.kind.filter(|_| o.device != but)
        else {
            continue;
        };
        let there = e.readers_at(channel, head).unwrap();
        let may = |device: &PublicKey, step: (u64, [u8; 32])| {
            let who = there.devices[device];
            let then = e.readers_at(channel, w.made[&step]).unwrap();
            there.history.contains(&who) || then.devices.get(device) == Some(&who)
        };
        for k in told.keys {
            let step = (k.epoch, k.key.try_into().unwrap());
            let all = there.devices.keys().filter(|d| **d != o.device);
            all.for_each(|d| assert!(may(d, step), "{} to all", k.epoch));
            told_keys += 1;
        }
        for sealed in told.sealed {
            let held = |s: &pb::SealedStep| {
                let of = |(epoch, key): &&(u64, [u8; 32])| {
                    *epoch == s.epoch && moose_core::told::is_mark_of(&s.mark, key, &sealed.nonce)
                };
                *w.made.keys().find(of).expect("a key that some group had")
            };
            let steps: Vec<_> = sealed.steps.iter().map(held).collect();
            for (i, step) in sealed.steps.iter().enumerate() {
                for to in step.to.chunks_exact(38) {
                    let named = |d: &&PublicKey| d.as_bytes().starts_with(&to[..6]);
                    let device = there.devices.keys().find(named).expect("a reader");
                    let from = steps[i..].iter();
                    from.for_each(|step| assert!(may(device, *step), "{} to some", step.0));
                    told_keys += 1;
                }
            }
        }
    }
    assert!(told_keys > 0);
}

/// Whatever one member says and stores, also where the server is put back to
/// before: what the others wrote is read by all of them who may, and no key goes
/// to anybody who may not.
#[test]
fn no_attack_keeps_a_key_from_who_may_have_it_or_gives_it_to_others() {
    let runs = number("RUNS", 6);
    for run in 0..runs {
        let (history, put_back) = (run % 4 == 3, run % 2 == 1);
        let mut w = World::new(Setting {
            history,
            ..World::quiet(7)
        });
        let (away, by) = (5, 6);
        w.settle();
        let attacked = |w: &mut World, ms: u64| {
            let end = w.now + ms;
            while w.now < end {
                attack(w, by);
                w.run(1_000 + random_below(12_000));
            }
        };
        for round in 0..3 {
            for _ in 0..random_below(3) {
                w.come_together();
                attacked(&mut w, 10_000);
            }
            let apart = 1 + random_below(3) as usize;
            w.stands_apart(apart);
            w.writes(apart, &format!("apart {round}"));
            w.run(2_000);
            w.writes(0, &format!("together {round}"));
            attacked(&mut w, 5_000);
            w.closes(away);
            let step = w.server.epoch;
            if put_back {
                w.put_back(1 + random_below(2));
            }
            if random_below(2) == 0 {
                w.somebody_joins();
                w.run(1_000);
            }
            // Nobody reads what is of a step that the group hasn't come to.
            while w.server.epoch <= step {
                w.come_together();
            }
            attacked(&mut w, 240_000);
            w.opens(away, random_below(2) == 0);
            attacked(&mut w, 240_000);
            let honest = |(_, n): &(String, Vec<usize>)| n.iter().any(|n| *n != by);
            let left: Vec<_> = w.unread().into_iter().filter(honest).collect();
            assert_eq!(left, [], "run {run}, round {round}, {history} {put_back}");
        }
        nobody_was_told_too_much(&w, by);
        let late = |t: &Text| {
            let read = t.heard.iter().filter(|(n, _)| **n != by && **n != away);
            read.map(|(_, at)| at - t.at).max()
        };
        let late = w.texts.iter().filter_map(late).max();
        println!(
            "run {run}: read after {} s at most",
            late.unwrap_or(0) / 1_000
        );
    }
}

/// Whatever becomes of the group: it takes steps, one stands apart and another
/// group takes its place, and the server is put back to a backup.
#[test]
fn links_lead_from_every_step_to_the_one_before() {
    let mut w = World::new(World::quiet(4));
    w.settle();
    let mended = crate::groups::links::MENDED_WITHIN_MS + 60_000;
    let all_lead = |w: &World, what: &str| {
        let group = w.apps[0].slots()[&w.channel].group().as_ref().unwrap();
        for to in 2..=w.server.epoch {
            let links = &w.server.links;
            let found = group.judge_links(0, w.channel, to, links);
            assert!(
                matches!(found, moose_e2ee::encryption::LinkFound::Good { .. }),
                "{what}: {to} of {}: {found:?}",
                w.server.epoch
            );
        }
    };
    for _ in 0..3 {
        w.somebody_joins();
        w.run(60_000);
    }
    assert!(w.server.epoch > 3);
    all_lead(&w, "as it goes");
    w.stands_apart(1);
    w.come_together();
    w.run(mended);
    all_lead(&w, "started anew");
    w.put_back(2);
    w.come_together();
    w.run(mended);
    all_lead(&w, "put back");
}
