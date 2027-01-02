//! A log that went on from an older state counts again: whoever owns the
//! community says so once for all of them, and every app goes over to it.
//!
//! An app goes over by itself where the log lacks nothing of weight
//! ([`super::lacking`]), or where the owner said that it counts and knew all
//! that this app does ([`Word::Counts`]). Who the owner is, and what there is
//! to know, this app judges by its own log: no server can bring it to drop
//! what it knows.
//!
//! The owner's app first does again what they ticked, and undoes what was done
//! by whoever may not, each as a change of its own. The statement comes last,
//! so that everybody finds those in place as they go over. What is left to do
//! is found anew after each step from both logs, so an app that was closed
//! half way goes on where it was.
//!
//! Somebody may know more than the owner does. Members whose log parts from
//! the server's hand in what it lacks ([`pb::GiveLost`]), and the owner's app
//! asks for it.

use std::collections::{BTreeSet, HashMap, HashSet};

use moose_core::community::{
    Begun, Hash, Onward, Word, beginning, entry_hash, open_entry, sign_approved, sign_entry,
};
use moose_core::keys::SigningKey;
use moose_proto::Message as _;
use moose_proto::v1::{
    self as pb, ErrorCode, Signed, client_frame::Request, community_entry::Change,
};

use super::Restoring;
use super::host::{RestoringHost, RestoringView};
use super::lacking::{Decides, Lacking, Parted, WentOn, deletes};
use crate::approval::{Approval, FOR_STARTING_OVER_MS};
use crate::{Community, Event, Pending, random_below};

/// What is lost is handed in after up to this long, at random.
const GIVE_LOST_SPREAD_MS: u64 = 3_000;
/// The most entries handed in at once, and bytes of them.
const IN_ONE: usize = 500;
const BYTES_IN_ONE: usize = 4 * 1024 * 1024;
/// The waits after answers in a row that put a change off.
const WAITS_MS: [u64; 6] = [1_000, 2_000, 5_000, 15_000, 30_000, 60_000];
/// The most ways on that are looked at in what others handed in.
const WAYS: usize = 50;

const NOT_TAKEN: &str =
    "The server didn't take it that you start over. Look at what it lacks and try again.";
const NOT_APPROVED: &str = "Starting over was stopped half way, as it takes your password or recovery key again. Look at what the server lacks and start over once more.";

/// The person starts over, until that is done.
#[derive(Default)]
pub(crate) struct Starting {
    /// The last entry both logs hold, the next of the one that goes on, and
    /// the last of what was lost.
    after: u64,
    first: Hash,
    tip: Hash,
    /// What they don't want done again, and what to undo besides, by mark.
    pub(super) leave: BTreeSet<u64>,
    pub(super) undo: BTreeSet<u64>,
    /// What was tried since this app runs: the server refuses it each time,
    /// or it changes nothing.
    tried: HashSet<Vec<u8>>,
    /// With the server now.
    sent: Option<Signed>,
    /// When to go on, where that waits, and how often it did.
    at: Option<u64>,
    waits: usize,
    /// What the person approves it by. Never saved, so an app that was closed
    /// half way asks again.
    approval: Option<Approval>,
}

impl Starting {
    fn is_at(&self, parted: &Parted) -> bool {
        Some(self.first) == parted.entries.first().map(entry_hash) && self.after == parted.after
    }

    pub(super) fn is_for(&self, parted: &Parted) -> bool {
        self.is_at(parted) && Some(self.tip) == parted.lost.last().map(entry_hash)
    }

    pub(crate) fn saved(&self) -> pb::StartingOver {
        pb::StartingOver {
            after: self.after,
            first: self.first.to_vec(),
            tip: self.tip.to_vec(),
            leave: self.leave.iter().copied().collect(),
            undo: self.undo.iter().copied().collect(),
        }
    }

    pub(crate) fn of(saved: pb::StartingOver) -> Option<Self> {
        Some(Self {
            after: saved.after,
            first: saved.first.try_into().ok()?,
            tip: saved.tip.try_into().ok()?,
            leave: saved.leave.into_iter().collect(),
            undo: saved.undo.into_iter().collect(),
            ..Self::default()
        })
    }
}

/// What members handed in of what the log lacks.
#[derive(Default)]
pub(crate) struct Lost {
    /// The server has some that weren't asked for on this connection.
    waits: bool,
    /// Asked for, with what came so far.
    coming: Option<Vec<Signed>>,
    came: Vec<Signed>,
    /// When this device hands in what it knows, whether it did on this
    /// connection, and how many entries of it.
    give_at: Option<u64>,
    gives: bool,
    gave: usize,
}

fn bytes_of(change: &Change) -> Vec<u8> {
    let entry = pb::CommunityEntry {
        change: Some(change.clone()),
        ..Default::default()
    };
    entry.encode_to_vec()
}

/// The ways on from `log` in `given`, each with the number of the entry it goes
/// on from, longest first.
fn ways_on(log: &[Signed], given: &[Signed]) -> Vec<(u64, Vec<Signed>)> {
    if given.is_empty() {
        return Vec::new();
    }
    let held: HashMap<Hash, u64> = (0..).zip(log).map(|(at, e)| (entry_hash(e), at)).collect();
    let mut all: HashMap<Hash, (&Signed, Hash)> = HashMap::new();
    for signed in given {
        let hash = entry_hash(signed);
        let Ok((entry, _)) = open_entry(signed) else {
            continue;
        };
        if let Ok(previous) = Hash::try_from(entry.previous_hash.as_slice())
            && !held.contains_key(&hash)
        {
            all.insert(hash, (signed, previous));
        }
    }
    let before: HashSet<Hash> = all.values().map(|(_, previous)| *previous).collect();
    let mut ways = Vec::new();
    for last in all.keys().filter(|hash| !before.contains(*hash)) {
        let (mut at, mut way) = (*last, Vec::new());
        // No entry names one after it, so this ends.
        while let Some((signed, previous)) = all.get(&at) {
            way.push((*signed).clone());
            at = *previous;
        }
        way.reverse();
        if let Some(after) = held.get(&at) {
            ways.push((*after, way));
        }
    }
    ways.sort_by_key(|(after, way)| std::cmp::Reverse((way.len(), *after)));
    ways.truncate(WAYS);
    ways
}

fn with(base: &Community, entries: &[Signed]) -> Option<Community> {
    let mut c = base.clone();
    entries.iter().all(|e| c.apply(e).is_ok()).then_some(c)
}

impl Restoring {
    pub(super) fn starting_disconnected(&mut self) {
        if let Some(starting) = &mut self.starting {
            (starting.sent, starting.at, starting.waits) = (None, None, 0);
        }
        self.lost_known = Lost::default();
    }

    pub(super) fn starting_wakeup(&self) -> Option<u64> {
        let starting = self.starting.as_ref().and_then(|s| s.at);
        let approval = { self.starting.as_ref() }.and_then(|s| s.approval.as_ref()?.ends_at());
        let waits = starting.into_iter().chain(self.lost_known.give_at);
        waits.chain(approval).min()
    }

    pub(super) fn starting_tick(&mut self, host: &mut RestoringHost<'_>) {
        let now = host.now_ms();
        let due = |at: Option<u64>| at.is_some_and(|at| now >= at);
        if self.lost_known.give_at.is_some_and(|at| now >= at) {
            self.lost_known.give_at = None;
            self.give_lost(host);
        }
        let approval = { self.starting.as_mut() }.and_then(|s| s.approval.as_mut());
        approval.map(|approval| approval.end(now));
        if let Some(starting) = &mut self.starting
            && due(starting.at)
        {
            starting.at = None;
            self.start_on(host);
        }
    }

    /// The server's log was read from `after` on, where it parts from this
    /// one, up to where `onward` is.
    pub(super) fn parted(
        &mut self,
        host: &mut RestoringHost<'_>,
        after: u64,
        entries: Vec<Signed>,
        onward: Box<Onward>,
    ) {
        let log = host.log();
        let split = usize::try_from(after).ok().and_then(|at| at.checked_add(1));
        let split = split.and_then(|at| log.split_at_checked(at));
        let (Some((both, lost)), Some(ours)) = (split, host.community()) else {
            return self.cannot_read_split(host);
        };
        let Ok(base) = Community::replay(both) else {
            return self.cannot_read_split(host);
        };
        let mut parted = Parted {
            after,
            base: Box::new(base),
            deleted: entries.iter().filter_map(deletes).collect(),
            entries,
            onward,
            lost: lost.to_vec(),
            ours: Box::new(ours.clone()),
            given: false,
            lacking: Lacking::default(),
        };
        self.add_what_others_know(&host.view(), &mut parted);
        host.names_in_lost(self, &parted.entries);
        self.settle(host, parted, true);
    }

    /// What others handed in goes on from the last entry this device knows.
    /// While the person starts over, what they were shown stays all of it.
    fn add_what_others_know(&self, view: &RestoringView<'_>, parted: &mut Parted) {
        let head = parted.ours.head_sequence;
        let ways = ways_on(view.log(), &self.lost_known.came);
        let mut ways = ways.into_iter().filter(|(after, _)| *after == head);
        let more = ways.find_map(|(_, way)| Some((with(&parted.ours, &way)?, way)));
        let Some((ours, way)) = more else {
            return;
        };
        let mut lost = parted.lost.clone();
        lost.extend(way);
        self.knows(parted, lost, ours);
    }

    /// `lost` is what the log lacks, and `ours` the record with it.
    fn knows(&self, parted: &mut Parted, mut lost: Vec<Signed>, mut ours: Community) {
        if let Some(starting) = self.starting.as_ref().filter(|s| s.is_at(parted))
            && let Some(at) = lost.iter().position(|e| entry_hash(e) == starting.tip)
            && at + 1 < lost.len()
        {
            lost.truncate(at + 1);
            let Some(shown) = with(&parted.base, &lost) else {
                return;
            };
            ours = shown;
        }
        let mut onward = Onward::new((*parted.base).clone(), ours.clone());
        if parted.entries.iter().any(|e| onward.take(e).is_err()) {
            return;
        }
        (parted.onward, parted.ours) = (Box::new(onward), Box::new(ours));
        parted.lost = lost;
    }

    /// Goes over to the log where it counts, or else says what it lacks and
    /// goes on with what the person started. Unless it may do so `now`, the log
    /// is read once more before.
    fn settle(&mut self, host: &mut RestoringHost<'_>, mut parted: Parted, now: bool) {
        if self.starting.as_ref().is_some_and(|s| !s.is_at(&parted)) {
            self.starting = None;
            host.keep_state(self);
        }
        let shown = parted.lacking.is.clone();
        parted.lacking = self.lacking(&host.view(), &parted);
        if let Some(word) = self.counts(&host.view(), &parted) {
            if !now && !parted.given {
                self.parted = Some(parted);
                if self.split.is_none() {
                    self.read_split_anew(host);
                }
                return;
            }
            if self.goes_over(host, &parted, &word) {
                return;
            }
        }
        let changed = parted.lacking.is != shown;
        let (decides, given) = (&parted.lacking.is.decides, parted.given);
        let theirs = parted.onward.there();
        if *decides != Decides::You && !given && theirs.is_member(&host.identity()) {
            self.gives_lost_soon(host.now_ms());
        }
        self.parted = Some(parted);
        if let Some(starting) = &mut self.starting {
            starting.at = None;
        }
        self.give_steps_there(host);
        self.start_on(host);
        self.tell_restored(host);
        if changed {
            host.event(Event::CommunityChanged);
        }
    }

    /// Hands in what the log that went on lacks of this account, which needs
    /// nobody's word: until then it takes nothing that this device signs, and
    /// counts for lacking a device that left. Once for each entry it ends at.
    fn give_steps_there(&mut self, host: &mut RestoringHost<'_>) {
        let Some(parted) = self.parted.as_ref().filter(|p| !p.given) else {
            return;
        };
        let theirs = parted.onward.there();
        let ready = self.starting.is_none() && host.signed_in() && host.member();
        if !ready || self.steps_given_at == Some(theirs.head_hash) {
            return;
        }
        let Some(change) = host.keys().steps_for(theirs) else {
            return;
        };
        let entry = sign_entry(
            host.keys().signer(),
            theirs.head_sequence + 1,
            Some(theirs.head_hash),
            host.view().next_time(theirs),
            change,
        );
        self.steps_given_at = Some(theirs.head_hash);
        host.request(
            self,
            Pending::StepsThere,
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                ..Default::default()
            }),
        );
    }

    /// By which word the log counts for this device, if it does.
    fn counts(&self, view: &RestoringView<'_>, parted: &Parted) -> Option<Word> {
        let theirs = parted.onward.there();
        // Whom it doesn't know goes on by a new invite.
        if !theirs.is_member(&view.identity()) {
            return None;
        }
        let word = parted.ours.word_on(theirs, &parted.entries);
        let starts = self.starting.as_ref().is_some_and(|s| s.is_for(parted));
        let counts = matches!(word, Word::Counts(_)) || !(parted.lacking.weighs || starts);
        counts.then_some(word)
    }

    /// Goes over to the log, which counts by `word`. False where that fails.
    fn goes_over(&mut self, host: &mut RestoringHost<'_>, parted: &Parted, word: &Word) -> bool {
        let mut told = match word {
            Word::Counts(Begun { by, .. }) if *by == host.identity() => {
                match self.starting.as_ref().is_some_and(|s| s.is_for(parted)) {
                    true => parted.lacking.left_to_me(),
                    false => Vec::new(),
                }
            }
            Word::Counts(Begun { by, .. }) => {
                let who = self.name_of(&host.view(), parted, by);
                parted.lacking.no_longer_counts(&who)
            }
            _ => Vec::new(),
        };
        match self.own_invites_lost(&host.view(), parted) {
            0 => {}
            1 => told.push("An invite you made no longer works, as the server was put back to an older state. Make another one if you need it.".to_owned()),
            n => told.push(format!("{n} invites you made no longer work, as the server was put back to an older state. Make others if you need them.")),
        }
        if !parted.given {
            return host.go_on_with(self, parted.entries.clone(), told);
        }
        if self.starting.take().is_some() {
            host.keep_state(self);
        }
        for message in told {
            host.event(Event::ChangeLost { message });
        }
        host.event(Event::CommunityChanged);
        true
    }

    /// The log took `entry`: it may be what was missing.
    pub(crate) fn parted_goes_on(&mut self, host: &mut RestoringHost<'_>, entry: &Signed) {
        let Some(mut parted) = self.parted.take() else {
            return;
        };
        let hash = entry_hash(entry);
        let sent = self.starting.as_ref().and_then(|s| s.sent.as_ref());
        let own = sent.is_some_and(|sent| entry_hash(sent) == hash);
        // It came already, or doesn't follow.
        if parted.onward.take(entry).is_err() {
            self.parted = Some(parted);
            return;
        }
        parted.entries.push(entry.clone());
        parted.deleted.extend(deletes(entry));
        if !parted.given {
            host.names_in_lost(self, [entry]);
        }
        if own && !parted.lacking.again.is_empty() {
            self.parted = Some(parted);
            return;
        }
        self.settle(host, parted, false);
    }

    /// The person starts over, having seen what [`crate::Engine::went_on`] said
    /// as `id`, and wants done again what the lines `done` say. False where
    /// that isn't theirs to say, or something else is missing by now.
    pub(crate) fn start_over(
        &mut self,
        host: &mut RestoringHost<'_>,
        id: &str,
        done: &[String],
        way: SigningKey,
    ) -> bool {
        let Some(parted) = self.parted.take() else {
            return false;
        };
        let is = &parted.lacking.is;
        let first = parted.entries.first().map(entry_hash);
        let tip = parted.lost.last().map(entry_hash);
        let (true, Some(first), Some(tip)) =
            (is.id == id && is.decides == Decides::You, first, tip)
        else {
            self.parted = Some(parted);
            return false;
        };
        let (leave, undo) = parted.lacking.chosen(done);
        self.starting = Some(Starting {
            after: parted.after,
            first,
            tip,
            leave,
            undo,
            approval: Some(Approval::new(way, host.now_ms() + FOR_STARTING_OVER_MS)),
            ..Starting::default()
        });
        host.keep_state(self);
        // Worked out anew, for what they want alone.
        self.settle(host, parted, true);
        true
    }

    /// The next step: what the person wants done again, and then what says that
    /// the log counts.
    fn start_on(&mut self, host: &mut RestoringHost<'_>) {
        let (Some(starting), Some(parted)) = (&mut self.starting, &mut self.parted) else {
            return;
        };
        let waits = starting.sent.is_some() || starting.at.is_some();
        if waits || !starting.is_for(parted) || !host.signed_in() || !host.member() {
            return;
        }
        let me = host.identity();
        let theirs = parted.onward.there();
        let keys = host.keys();
        // First the steps that the log lacks of this account: it takes nothing of a
        // device, a password or a recovery key that it doesn't know.
        let steps = keys.steps_for(theirs);
        let steps = steps.filter(|steps| !starting.tried.contains(&bytes_of(steps)));
        let change = if steps.is_some() || !theirs.lists_device(&me, &keys.device.public()) {
            steps
        } else if theirs.may_begin_anew(&me) {
            let mut next = None;
            while let Some(change) = parted.lacking.again.pop_front() {
                if !starting.tried.contains(&bytes_of(&change)) {
                    next = Some(change);
                    break;
                }
            }
            next.or_else(|| {
                let all = beginning::beginnings(parted.after, &parted.lost).into_iter();
                let said = |known: &[u8]| {
                    let (known, _) = known.as_chunks::<32>();
                    { theirs.begun().iter() }.any(|begun| {
                        begun.sequence > parted.after
                            && begun.by == me
                            && known.iter().all(|hash| begun.known.contains(hash))
                    })
                };
                { all }
                    .find(|beginning| !said(&beginning.known))
                    .map(Change::NewBeginning)
            })
        } else if theirs.offered_to == Some(me) && parted.ours.acts_as_owner(&me) {
            let from = theirs.owner.to_vec();
            Some(Change::TakeOver(pb::TakeOver { from }))
        } else {
            let (ours, lost) = (&parted.ours, &parted.lost);
            let owned = ours.acts_as_owner(&me);
            let owned = owned.then(|| ours.owner_since(&me, lost)).flatten();
            let since = owned.or_else(|| ours.deputy_since(&me, lost));
            since.map(|since| {
                Change::NewBeginning(pb::NewBeginning {
                    replaces_sequence: parted.after + parted.lost.len() as u64,
                    replaces_hash: starting.tip.to_vec(),
                    parted_sequence: parted.after,
                    owner_since: Some(since),
                    ..Default::default()
                })
            })
        };
        // It counts already, and is being read once more.
        if change.is_none() && self.split.is_some() {
            return;
        }
        let change = change.filter(|change| starting.tried.insert(bytes_of(change)));
        let Some(change) = change else {
            return self.cannot_start(host);
        };
        let change = host.with_names_held(change);
        let time = host.view().next_time(theirs);
        let way = { starting.approval.as_ref() }.and_then(|a| a.way(host.now_ms()));
        let needs = parted.onward.needs_second(&me, &change, time);
        let theirs = parted.onward.there();
        let way = match needs {
            true if way.is_none() => return self.stop_starting(host, NOT_APPROVED),
            true => way,
            false => None,
        };
        let entry = sign_approved(
            host.keys().signer(),
            way.map(|way| (way, &theirs.root_hash)),
            theirs.head_sequence + 1,
            Some(theirs.head_hash),
            time,
            change,
            None,
        );
        starting.sent = Some(entry.clone());
        let names = host.beside_own(&entry);
        host.request(
            self,
            Pending::StartOver,
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                names,
                ..Default::default()
            }),
        );
    }

    /// The server took the last step.
    pub(super) fn start_accepted(&mut self, host: &mut RestoringHost<'_>) {
        let sent = self.starting.as_ref().and_then(|s| s.sent.clone());
        if let Some(sent) = sent {
            self.parted_goes_on(host, &sent);
        }
        if let Some(starting) = &mut self.starting {
            (starting.sent, starting.waits) = (None, 0);
        }
        self.start_on(host);
    }

    pub(super) fn start_refused(&mut self, host: &mut RestoringHost<'_>, code: ErrorCode) {
        let Some(starting) = &mut self.starting else {
            return;
        };
        let Some(sent) = starting.sent.take() else {
            return;
        };
        let change = open_entry(&sent).ok().and_then(|(entry, _)| entry.change);
        let wait = WAITS_MS[starting.waits.min(WAITS_MS.len() - 1)];
        match code {
            ErrorCode::NotPermitted
            | ErrorCode::EntryRefused
            | ErrorCode::Malformed
            | ErrorCode::TooLarge
            | ErrorCode::BadSignature
            | ErrorCode::NotFound => match change {
                // It stays undone, and the person hears of it in the end.
                Some(change)
                    if !matches!(change, Change::NewBeginning(_) | Change::TakeOver(_)) =>
                {
                    self.start_on(host)
                }
                _ => self.cannot_start(host),
            },
            _ => {
                let change = change.map(|change| bytes_of(&change));
                change.map(|change| starting.tried.remove(&change));
                starting.at = Some(host.now_ms() + wait);
                starting.waits += 1;
                if code == ErrorCode::StaleHead {
                    match self.log_differs() {
                        true => self.read_split_anew(host),
                        false => host.fetch_entries(self),
                    }
                }
            }
        }
    }

    /// The server doesn't take it: the person can try again.
    fn cannot_start(&mut self, host: &mut RestoringHost<'_>) {
        self.stop_starting(host, NOT_TAKEN);
    }

    fn stop_starting(&mut self, host: &mut RestoringHost<'_>, why: &str) {
        self.starting = None;
        host.keep_state(self);
        host.event(Event::ChangeLost {
            message: why.to_owned(),
        });
        if let Some(parted) = self.parted.take() {
            self.settle(host, parted, true);
        }
    }

    // -- What others know ---------------------------------------------------------

    fn gives_lost_soon(&mut self, now_ms: u64) {
        if !self.lost_known.gives {
            self.lost_known.gives = true;
            self.lost_known.give_at = Some(now_ms + random_below(GIVE_LOST_SPREAD_MS));
        }
    }

    /// Hands in what the server's log lacks, from where the last answer was.
    fn give_lost(&mut self, host: &mut RestoringHost<'_>) {
        let Some(parted) = self.parted.as_ref().filter(|parted| !parted.given) else {
            return;
        };
        let mut bytes = 0;
        let lost = parted.lost.iter().skip(self.lost_known.gave).take(IN_ONE);
        let entries: Vec<Signed> = lost
            .take_while(|entry| {
                let first = bytes == 0;
                bytes += entry.encoded_len();
                first || bytes <= BYTES_IN_ONE
            })
            .cloned()
            .collect();
        if entries.is_empty() {
            return;
        }
        self.lost_known.gave += entries.len();
        let names = host.beside_given(&entries);
        let request = Request::GiveLost(pb::GiveLost { entries, names });
        host.request(self, Pending::GiveLost, request);
    }

    pub(super) fn lost_taken(&mut self, host: &mut RestoringHost<'_>) {
        self.give_lost(host);
    }

    /// Members handed in what the log lacks.
    pub(crate) fn lost_was_given(&mut self) {
        self.lost_known.waits = true;
    }

    /// Asks for what members handed in, where it matters to this device: it is
    /// the owner's, or somebody started over, so that it may say who wasn't
    /// the owner then.
    pub(crate) fn look_at_lost(&mut self, host: &mut RestoringHost<'_>) {
        let matters = host
            .community()
            .is_some_and(|c| c.may_begin_anew(&host.identity()) || !c.begun().is_empty());
        if !self.lost_known.waits
            || self.lost_known.coming.is_some()
            || !matters
            || !host.signed_in()
            || !host.member()
        {
            return;
        }
        self.lost_known.waits = false;
        self.lost_known.coming = Some(Vec::new());
        self.ask_lost(host);
    }

    fn ask_lost(&mut self, host: &mut RestoringHost<'_>) {
        let came = self.lost_known.coming.as_ref().map_or(0, Vec::len);
        let skip = u32::try_from(came).unwrap_or(u32::MAX);
        let request = Request::GetLost(pb::GetLost { skip });
        host.request(self, Pending::GetLost, request);
    }

    /// More of what members handed in, or none (`None`).
    pub(super) fn lost_came(&mut self, host: &mut RestoringHost<'_>, page: Option<pb::Entries>) {
        let Some(mut coming) = self.lost_known.coming.take() else {
            return;
        };
        let Some(page) = page else {
            return;
        };
        if !page.entries.is_empty() {
            host.take_beside_lost(&page);
            coming.extend(page.entries);
            self.lost_known.coming = Some(coming);
            return self.ask_lost(host);
        }
        self.lost_known.came = coming;
        // More may have been handed in meanwhile.
        self.look_at_lost(host);
        if !self.log_differs() {
            return self.look_where_others_are(host);
        }
        if let Some(mut parted) = self.parted.take() {
            self.add_what_others_know(&host.view(), &mut parted);
            self.settle(host, parted, true);
        }
    }

    /// This device follows the log. Others may know what it lacks: that is the
    /// owner's to decide. Or it shows that whoever started over wasn't the
    /// owner, and then this device goes over to what was lost.
    fn look_where_others_are(&mut self, host: &mut RestoringHost<'_>) {
        let me = host.identity();
        self.parted = None;
        let (log, Some(c)) = (host.log().to_vec(), host.community().cloned()) else {
            return;
        };
        for (after, way) in ways_on(&log, &self.lost_known.came) {
            let split = usize::try_from(after).map_or(log.len(), |at| at + 1);
            let (both, since) = log.split_at(split.min(log.len()));
            let Ok(base) = Community::replay(both) else {
                continue;
            };
            let Some(known) = with(&base, &way).filter(|_| !since.is_empty()) else {
                continue;
            };
            if known.is_member(&me) && c.misled_by(&known, after, since) {
                if host.go_on_with(self, way, Vec::new()) {
                    return self.found_to_differ(host);
                }
                continue;
            }
            let replaced = way
                .last()
                .is_some_and(|last| c.is_replaced(&entry_hash(last)));
            if replaced || !known.may_begin_anew(&me) {
                continue;
            }
            let mut parted = Parted {
                after,
                onward: Box::new(Onward::new(base.clone(), known.clone())),
                base: Box::new(base),
                deleted: since.iter().filter_map(deletes).collect(),
                entries: since.to_vec(),
                lost: Vec::new(),
                ours: Box::new(known.clone()),
                given: true,
                lacking: Lacking::default(),
            };
            self.knows(&mut parted, way, known);
            host.names_in_lost(self, &parted.lost);
            let weighs = self.lacking(&host.view(), &parted).weighs;
            if parted.lost.is_empty() || !weighs {
                continue;
            }
            return self.settle(host, parted, true);
        }
        host.event(Event::CommunityChanged);
    }
}

impl Restoring {
    /// What the log lacks where the server went back to an older state and on
    /// from there, until whoever owns it says that it counts all the same.
    pub(crate) fn went_on(&self) -> Option<WentOn> {
        let parted = self.parted.as_ref();
        let differs = self.log_differs() && self.restored() == crate::Restored::Differs;
        if !differs && !parted.is_some_and(|parted| parted.given) {
            return None;
        }
        Some(parted.map_or_else(
            || WentOn {
                looking: !self.unreadable,
                ..WentOn::default()
            },
            |parted| parted.lacking.is.clone(),
        ))
    }
}

#[cfg(test)]
impl Restoring {
    /// The server's log is read from `after` on, `entries` all of it.
    pub(crate) fn reads_on(
        &mut self,
        host: &mut RestoringHost<'_>,
        after: u64,
        entries: Vec<Signed>,
    ) {
        let at = usize::try_from(after).unwrap();
        let base = Community::replay(&host.log()[..=at]).unwrap();
        let ours = host.community().cloned().unwrap();
        let mut onward = Box::new(Onward::new(base, ours));
        for entry in &entries {
            onward.take(entry).unwrap();
        }
        self.parted(host, after, entries, onward);
    }
}
