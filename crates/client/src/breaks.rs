//! How long a channel is silent while a member's changed app breaks its
//! group again and again: apps, a server's part of ordering and passing on,
//! and the breaker, all in one thread on a clock of their own.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use moose_core::community::invite_code_hash;
use moose_core::encryption::{commit_frame, group_id, parse_group_id};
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
}

/// The most changes the server orders of one member in a group: so many at
/// once, and one more after each so many ms.
#[derive(Clone, Copy, Debug)]
struct Pace(u64, u64);

#[derive(Clone, Copy, Debug)]
struct Setting {
    members: usize,
    online: usize,
    breakers: usize,
    how: Break,
    pace: Option<Pace>,
    minutes: u64,
}

enum What {
    ToServer(usize, Box<pb::ClientFrame>),
    ToApp(usize, Vec<u8>),
    Tick(usize),
    Breaks(usize),
    Writes,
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
    /// The requests for keys that somebody answers.
    answered: BTreeSet<u64>,
    /// When each member's allowance is full again.
    full_at: BTreeMap<usize, u64>,
    refused: usize,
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
    trace: bool,
    /// The breakers have begun.
    armed: bool,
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
        let (channel, now) = (r.channel, r.e.now_ms);
        let mut server = Server::default();
        for e in others.iter().chain([&r.e]) {
            let device = &e.device;
            let some = (0..5).map(|_| device.key_package().unwrap()).collect();
            let last = device.last_resort_key_package().unwrap();
            let key = device.device_key().to_vec();
            server.packages.insert(key, (some, last));
        }
        others.truncate(s.online - 1);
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
            armed: false,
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

    fn tell(&mut self, n: usize, frame: Frame) {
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

    /// Orders a change as the server does, or says why not.
    fn order(&mut self, by: usize, c: &pb::SubmitCommit) -> Result<u64, ErrorCode> {
        let (id, inner) = commit_frame(&c.commit).ok_or(ErrorCode::Malformed)?;
        let (_, start) = parse_group_id(&id).ok_or(ErrorCode::Malformed)?;
        let s = &mut self.server;
        if c.epoch != s.epoch || start + inner != c.epoch {
            return Err(ErrorCode::StaleEpoch);
        }
        if start != s.start && (start != s.epoch || inner != 0) {
            return Err(ErrorCode::StaleEpoch);
        }
        if let Some(Pace(burst, each)) = self.s.pace.filter(|_| by != 0) {
            let full_at = s.full_at.entry(by).or_default();
            let next = (*full_at).max(self.now) + each;
            if next > self.now + burst * each {
                s.refused += 1;
                return Err(ErrorCode::RateLimited);
            }
            *full_at = next;
        }
        if start != s.start || s.epoch == 0 {
            self.starts.push(self.now);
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
        let breaker = by >= self.apps.len() - self.s.breakers;
        self.server.by_breaker = breaker;
        if self.armed
            && !breaker
            && self.s.how != Break::TakeOut
            && !matches!(self.s.how, Break::Blind(_))
        {
            for n in self.apps.len() - self.s.breakers..self.apps.len() {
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
                Reply::Commits(pb::Commits {
                    commits: from.take(most).cloned().collect(),
                    epoch: s.epoch,
                    head_sequence: s.head,
                    start: s.start,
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
            Request::ClaimKeyPackage(c) => match self.server.packages.get_mut(&c.device_key) {
                Some((some, last)) => Reply::KeyPackage(pb::KeyPackage {
                    package: some.pop().unwrap_or_else(|| last.clone()),
                }),
                None => refuse(ErrorCode::NotFound),
            },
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
                Err(code) => refuse(code),
            },
            Request::SendMessage(m) => {
                if m.epoch != self.server.epoch {
                    return refuse(ErrorCode::StaleEpoch);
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
                let none = h.pins || h.deletions || h.thread != 0 || !h.ids.is_empty();
                let before = if h.before == 0 { u64::MAX } else { h.before };
                let rows = self.server.messages.iter().rev();
                let rows = rows.filter(|m| !none && m.id < before);
                Reply::Messages(pb::Messages {
                    messages: rows.take(h.limit.max(1) as usize).cloned().collect(),
                    ..Default::default()
                })
            }
            // Whoever is first answers a request for keys.
            Request::ClaimKeyringRequest(k) => {
                if self.server.answered.insert(k.message_id) {
                    Reply::Ok(pb::Empty {})
                } else {
                    refuse(ErrorCode::AlreadyDone)
                }
            }
            Request::AddAnew(_) | Request::Attest(_) => Reply::Ok(pb::Empty {}),
            Request::GetAttestations(_) => Reply::Attestations(pb::Attestations::default()),
            other => {
                if self.trace {
                    println!("{:8} {n} asks {other:?}", self.now - self.began());
                }
                refuse(ErrorCode::NotPermitted)
            }
        }
    }

    /// One change by the breaker `n`, from what the server told it.
    fn breaks(&mut self, n: usize) {
        if self.s.how == Break::TakeOut {
            return self.take_out(n);
        }
        if self.s.how == Break::Each && self.server.by_breaker {
            return;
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
            head_sequence: self.server.head,
            ..Default::default()
        };
        match self.order(n, &submit) {
            Ok(_) => self.breaks += 1,
            Err(ErrorCode::RateLimited) => {
                if !matches!(self.s.how, Break::Blind(_)) {
                    let wait = self.server.full_at[&n] - self.now;
                    let Pace(burst, each) = self.s.pace.unwrap();
                    self.put(self.now + wait - (burst - 1) * each, What::Breaks(n));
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
        let honest = self.apps.len() - self.s.breakers;
        let gone = |n: usize| self.armed && self.s.how != Break::TakeOut && n >= honest;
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
            What::Writes => {
                let honest = self.apps.len() - self.s.breakers;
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

    fn run(&mut self, ms: u64) {
        let until = self.now + ms;
        while self.step(until) {}
    }

    /// Everyone in the group, and talking.
    fn settle(&mut self) {
        for n in 0..self.apps.len() {
            let channel = self.channel;
            self.apps[n].sync_slot(channel);
            self.apps[n].pump();
            self.after(n);
            self.run(if n == 0 { 60_000 } else { 100 });
        }
        self.run(90_000);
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
    /// How often the first app was back, and the longest it was out.
    outs: usize,
    out_ms: u64,
}

fn broken(s: Setting) -> Told {
    let started = std::time::Instant::now();
    let mut w = World::new(s);
    w.settle();
    (w.bytes, w.starts, w.outs) = (0, vec![], vec![]);
    let honest = w.apps.len() - s.breakers;
    (w.armed, w.server.by_breaker) = (true, false);
    w.put(w.now, What::Writes);
    for n in honest..w.apps.len() {
        w.put(w.now + 5_000 + random_below(3_000), What::Breaks(n));
    }
    let end = w.now + s.minutes * 60_000;
    w.run(s.minutes * 60_000);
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
    let told = Told {
        sent_ms: *sent.last().unwrap(),
        middle_ms: sent[sent.len() / 2],
        read_ms: texts.iter().map(|t| until(read(t), t)).max().unwrap(),
        never: texts.iter().filter(|t| t.stored.is_none()).count(),
        outs: w.outs.len(),
        out_ms: (w.outs.iter().copied())
            .chain(w.out_since.map(|since| end - since))
            .max()
            .unwrap_or(0),
    };
    let late = texts.iter().filter(|t| read(t).is_none()).count();
    println!(
        "{s:?}\n  {} breaks, {} new groups, {} MB sent and fetched; {} texts: {} changes refused as too many; waited {:.1} s in the middle, {:.1} s at most, {:.1} s to be read by all; not sent {}, not read by all {late}; the first out {} times, {:.1} s at most; {:?}",
        w.breaks,
        w.starts.len(),
        w.bytes / 1_000_000,
        texts.len(),
        w.server.refused,
        told.middle_ms as f64 / 1e3,
        told.sent_ms as f64 / 1e3,
        told.read_ms as f64 / 1e3,
        told.never,
        w.outs.len(),
        told.out_ms as f64 / 1e3,
        started.elapsed()
    );
    told
}

fn number(name: &str, or: u64) -> u64 {
    let set = std::env::var(name).ok().and_then(|v| v.parse().ok());
    set.unwrap_or(or)
}

/// `MEMBERS=30 ONLINE=30 BREAKERS=2 HOW=each cargo test … -- --ignored`
#[test]
#[ignore = "a measurement: run it by hand, in release"]
fn how_long_texts_wait_while_a_group_is_broken_all_the_time() {
    let members = number("MEMBERS", 3) as usize;
    let how = match std::env::var("HOW").as_deref() {
        Ok("out") => Break::TakeOut,
        Ok("blind") => Break::Blind(number("EVERY_MS", 300)),
        _ => Break::Each,
    };
    let burst = number("BURST", 0);
    broken(Setting {
        members,
        online: number("ONLINE", members as u64) as usize,
        breakers: number("BREAKERS", 1) as usize,
        how,
        pace: (burst > 0).then(|| Pace(burst, number("EACH_S", 10) * 1000)),
        minutes: number("MINUTES", 60),
    });
}

/// What the server allows one member, as in delivery.rs.
fn paced(devices: u64) -> Option<Pace> {
    Some(Pace(10, (devices / 5).max(10) * 1000))
}

#[test]
fn a_member_who_breaks_a_group_all_the_time_delays_texts_and_stops_none() {
    for (members, breakers, most_ms) in [(3, 1, 30_000), (3, 2, 90_000), (12, 1, 45_000)] {
        // Those with a changed app are of the group.
        let told = broken(Setting {
            members: members + breakers - 1,
            online: members + breakers - 1,
            breakers,
            how: Break::Each,
            pace: paced(members as u64),
            minutes: 10,
        });
        // One that was never sent counts until the end.
        assert!(told.sent_ms <= most_ms, "a text waited {} ms", told.sent_ms);
    }
}

/// In a group of more than 64 devices too, where nobody else has a reason to
/// start another: to them, the one taken out is in it.
#[test]
fn someone_taken_out_again_and_again_is_back_within_seconds_each_time() {
    for (members, online) in [(4, 4), (70, 4)] {
        let told = broken(Setting {
            members,
            online,
            breakers: 1,
            how: Break::TakeOut,
            pace: paced(members as u64),
            minutes: 5,
        });
        assert!(told.outs > 5, "back {} times", told.outs);
        assert!(told.out_ms <= 45_000, "out for {} ms", told.out_ms);
        assert!(told.sent_ms <= 90_000, "a text waited {} ms", told.sent_ms);
    }
}
