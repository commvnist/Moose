//! This device's place in a channel's group, when the log gives it one and
//! no group holds it: how long it waits to be added before it starts the
//! group again, and how often it may.

use crate::random_below;
use crate::*;

use super::Groups;
use super::host::{GroupsHost, GroupsView};

/// The most devices a group may have for one that waited in vain to start
/// it again while somebody who could add it is online: past this, everyone
/// fetching a new group costs more than the device's place is worth.
pub(crate) const RESTART_DEVICES: usize = 64;
/// How long a device that a change took out waits for a welcome before it
/// starts the group again: this, and up to as much again at random, so that
/// of several taken out at once one starts it. A member who returned is
/// taken out and added again a moment later.
const TAKEN_OUT_WAIT_MS: u64 = 3_000;
const TAKEN_OUT_SPREAD_MS: u64 = 3_000;
/// The same once that happened lately: whoever does it on purpose would
/// else keep the device out for as long again each time.
const TAKEN_OUT_AGAIN_MS: u64 = 500;
/// The same for a device no group ever held: the devices ranked to add it
/// take their turns first ([`TURN_WAIT_MS`]).
const NOT_ADDED_WAIT_MS: u64 = 45_000;
const NOT_ADDED_SPREAD_MS: u64 = 15_000;
/// The same while nobody who could add it is online: there is no turn to
/// wait for, only the other newcomers, of whom one starts the group.
const NOBODY_ON_WAIT_MS: u64 = 3_000;
const NOBODY_ON_SPREAD_MS: u64 = 3_000;
/// The same where only this member's own other devices might add it. Who is
/// online is told by person, so whether one of them is open isn't known; an
/// open one adds this device within seconds ([`crate::OWN_TURN_MS`]).
const OWN_WAIT_MS: u64 = 8_000;
const OWN_SPREAD_MS: u64 = 4_000;
/// How long a device is out before the app says what it waits for.
const AWAITS_AFTER_MS: u64 = 3_000;
/// The least time between one start of a slot's group and the next. The
/// last is short on purpose: a member who keeps putting every device out
/// silences the channel for that long each time.
/// The server bounds what each such start costs ([`Groups::is_bounded`]).
const RESTART_WAITS_MS: [u64; 5] = [0, 0, 0, 1_000, 2_000];
/// The same for a device put out of a group past [`RESTART_DEVICES`], which
/// is the only one that is.
const RESTART_WAITS_ALONE_MS: [u64; 5] = [0, 15_000, 60_000, 180_000, 600_000];
/// In a group of at most so many devices the server bounds how many changes
/// one member makes ([`Groups::is_bounded`]).
const BOUNDED_DEVICES: usize = 40;
/// The waits begin anew once this long passed without a start.
const RESTARTS_FORGOTTEN_MS: u64 = 60 * 60 * 1000;

/// How long a device is out before the person is told: most are back
/// sooner.
const TOLD_AFTER_MS: u64 = 10_000;
/// How long before they are told that it waits for someone else.
const WAITING_AFTER_MS: u64 = 5 * 60 * 1000;
/// How often within a day one member's app may meddle with a group before
/// the person is told by whom: once can be a fault that is gone.
pub(crate) const TAKEN_OUT_TOLD: usize = 2;
/// The most of these kept: past that the person was told often enough.
const BREAKS_NOTED: usize = 200;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const HOUR_MS: u64 = 60 * 60 * 1000;

/// How long a device that can't read a change to a group, nor make one, waits
/// before it asks to be added anew: whoever else couldn't read it may replace
/// the group meanwhile. This, and up to as much again as the second at random.
const ANEW_WAIT_MS: u64 = 3_000;
const ANEW_SPREAD_MS: u64 = 7_000;
/// How long until it asks again, with nobody there to add it, or a server
/// that doesn't know the asking; and the least where somebody came online.
const ANEW_AGAIN_MS: u64 = HOUR_MS;
const ANEW_AGAIN_SPREAD_MS: u64 = 10 * 60 * 1000;
const ANEW_ONLINE_MS: u64 = 15 * 60 * 1000;
/// How long one device added anew in a group isn't again. Whoever asks
/// without need would have everyone fetch a change each time.
const ANEW_ONCE_MS: u64 = HOUR_MS;

/// How long a group that this device can't go on with waits before it is
/// replaced, by how often it was lately. The server bounds how often a member
/// whose changed app spoils it can have everyone make a new one, and everyone
/// who can't go on is silent meanwhile, so these stay small.
const ROUND_WAITS_MS: [u64; 4] = [0, 0, 1_000, 2_000];

/// Who starts a group again: whoever has something to send, within this time,
const SENDERS_TURN_MS: u64 = 1_000;
/// then one person after the other, those online first, in an order that is
/// another each time. A turn is as long as a new group takes to be ordered.
const START_TURN_MS: u64 = 2_000;
/// Within their person's turn, this for each device of theirs before it.
const START_TURN_DEVICE_MS: u64 = 500;
/// And no turn is later than this. Who is online may not be so.
const START_TURNS_MS: u64 = 60_000;

/// What keeps this device out of a channel it may read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// Nothing, as far as the person need know.
    #[default]
    In,
    /// It has no place in the channel's group for now, and is getting one.
    Out,
    /// Nor has it got one in minutes: somebody in the channel has to be
    /// online to let it in.
    Waiting,
    /// The members `by` list the device as theirs too, and apps hold it for
    /// whoever listed it first. Where that is one of `by`, it is let in once
    /// they are out.
    Contested { by: Vec<PublicKey> },
}

/// What a device waits for that has no place in a channel's group yet
/// ([`Event::Awaits`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Awaits {
    /// Another device of the same person, which seems to be online.
    OwnDevice,
    /// Somebody in the channel.
    Others,
}

/// How often the wait is saved while it lasts, so that an app opened for
/// half a minute at a time gets to its end.
const SAVED_EACH_MS: u64 = 5_000;
/// Past this the wait is over, and no longer saved.
const SAVED_UP_TO_MS: u64 = NOT_ADDED_WAIT_MS + NOT_ADDED_SPREAD_MS;

/// What a device out of a slot's group waits for before it starts the group
/// again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitFor {
    /// A welcome back, after a change took it out.
    WayBack,
    /// The devices that could add it, each in its turn: somebody online may
    /// have one, or who is online isn't known.
    Turns,
    /// Another device of this member: nobody else who could add it is
    /// online.
    Own,
    /// Nobody: no device that could add it is online.
    Nobody,
}

/// How long this device has been out of a slot's group. Only time on a
/// connection to the hub counts, where a member could have added it, over
/// all of them: the sum of the earlier ones is each channel's
/// [`Channel::out_ms`].
#[derive(Default)]
pub(crate) struct Outside {
    /// Since when, on this connection.
    since: Option<u64>,
    /// How long it was out when it last started the group again: the next
    /// wait counts from there.
    started: u64,
    /// It starts the group again once it has been out this long, and what
    /// it waits for until then.
    start_at: Option<(WaitFor, u64)>,
    /// The log head the group's last commit was made under, as the server
    /// last said: who joined after it isn't in the group.
    pub(crate) group_head: Option<u64>,
    /// The epoch where the group that replaced this device's began, if that
    /// is how it came to be out: everybody may be.
    pub(crate) replaced_at: Option<u64>,
    /// Who the server says started that group, and those in its place since:
    /// noted if they let this device in nowhere, though they could have added
    /// it.
    pub(crate) started_by: Vec<Started>,
    /// The log this device's group stood at that others took the place of, and
    /// up to which epoch it noted who did.
    pub(crate) stood_at: Option<(u64, u64)>,
    /// A member took this device alone out of a group past
    /// [`RESTART_DEVICES`].
    put_out: bool,
    /// When the wait is saved next, or there is more to tell.
    pub(crate) look_at: Option<u64>,
    /// When it next asks to be added anew, and when it last did.
    ask_at: Option<u64>,
    asked_ms: Option<u64>,
    /// Who took this device out without a reason in the log, or made a change
    /// everybody must refuse, when, and at which epoch: one that waits to be
    /// replaced is read again and again.
    taken: Vec<(PublicKey, u64, u64)>,
    /// When this device couldn't go on with the group.
    broken: Vec<Break>,
    /// Told once this device is back: by whom, and how often.
    untold: Option<(PublicKey, usize)>,
}

#[cfg(test)]
impl Outside {
    pub(crate) fn breaks(&self) -> &[Break] {
        &self.broken
    }
}

/// Whether something noted `at` then is of the last day. What is dated ahead
/// was noted before the clock was put right, nobody knows when.
fn within_a_day(at: u64, now: u64) -> bool {
    at <= now && now < at.saturating_add(DAY_MS)
}

/// A time that a device couldn't go on with a group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Break {
    at: u64,
    epoch: u64,
}

/// Who let this device into a group that stood already, while it heard nobody
/// else there. All whom a start lets in stand in one place; by a later change
/// that may differ.
#[derive(Clone)]
pub(crate) struct AloneWith {
    /// The epoch the group starts at.
    start: u64,
    by: Option<PublicKey>,
}

impl AloneWith {
    #[cfg(test)]
    pub(crate) fn nobody(start: u64) -> Self {
        Self { start, by: None }
    }

    pub(crate) fn of(candidate: &crate::Candidate) -> Option<Self> {
        let start = parse_group_id(&candidate.group).map_or(0, |(_, start)| start);
        let by = candidate.sent_by;
        (!candidate.starts()).then_some(Self { start, by })
    }
}

/// The start of a group that took the place of this device's, as the server
/// tells it.
#[derive(Clone, Copy)]
pub(crate) struct Started {
    pub(crate) by: PublicKey,
    /// The log this device's group stood at.
    pub(crate) before: u64,
    pub(crate) epoch: u64,
    /// The newest entry its starter knew.
    pub(crate) logged: u64,
}

impl Started {
    /// `before`: the log this device's group stood at.
    pub(crate) fn of(commit: &pb::GroupCommit, before: u64) -> Option<Self> {
        Some(Self {
            by: PublicKey::from_bytes(&commit.sent_by).ok()?,
            before,
            epoch: commit.epoch,
            logged: commit.head_sequence,
        })
    }
}

/// The starts of a slot's group by this device, lately.
#[derive(Default)]
pub(crate) struct Restarts {
    count: usize,
    last_ms: u64,
}

impl Restarts {
    /// When the next start may be.
    fn next(&self, waits: &[u64]) -> u64 {
        self.last_ms + waits[self.count.min(waits.len() - 1)]
    }

    /// Whether this device started the group lately.
    fn lately(&self, now: u64) -> bool {
        self.count > 0 && now < self.last_ms + RESTARTS_FORGOTTEN_MS
    }

    /// Counts a start at `now`, or says when the next may be.
    fn start(&mut self, now: u64, waits: &[u64]) -> Result<(), u64> {
        if !self.lately(now) {
            self.count = 0;
        }
        let at = self.next(waits);
        if now < at {
            return Err(at);
        }
        self.count += 1;
        self.last_ms = now;
        Ok(())
    }
}

/// How often a slot's group had to be replaced lately, as this device saw.
#[derive(Default)]
pub(crate) struct Rounds {
    count: usize,
    last_ms: u64,
    /// This device couldn't go on with the group, and no other replaced it
    /// yet: when it does.
    open: Option<u64>,
}

impl Rounds {
    fn count(&mut self, now: u64) {
        if now >= self.last_ms + HOUR_MS {
            self.count = 0;
        }
        self.count += 1;
        self.last_ms = now;
    }

    /// This device can't go on with the group: when it replaces it, with its
    /// turn `turn` ms after the first may.
    pub(crate) fn begin(&mut self, now: u64, waits: &[u64], turn: u64) -> u64 {
        if self.open.is_none() {
            self.count(now);
        }
        let from = self.last_ms + waits[self.count.min(waits.len()) - 1];
        // Something to send since makes it sooner.
        let mine = from.max(now) + turn;
        let at = self.open.map_or(from + turn, |at| at.min(mine));
        self.open = Some(at);
        at
    }

    /// Whether this device waits to replace the group.
    pub(crate) fn waits(&self) -> bool {
        self.open.is_some()
    }

    /// Whether the group was replaced lately, before the last time.
    fn again(&self, now: u64) -> bool {
        self.count > 1 && now < self.last_ms + HOUR_MS
    }

    /// Another group took its place.
    pub(crate) fn over(&mut self, now: u64) {
        if self.open.take().is_none() {
            self.count(now);
        }
    }
}

/// The commit at which a device last came to be in no group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutAt {
    pub(crate) epoch: u64,
    /// The commit's SHA-256.
    pub(crate) hash: [u8; 32],
}

impl OutAt {
    pub(crate) fn of(commit: &pb::GroupCommit) -> Self {
        Self {
            epoch: commit.epoch,
            hash: moose_e2ee::encryption::envelope_hash(&commit.commit),
        }
    }

    /// Whether the server that sent `page` still holds that commit, as far as
    /// the page tells: one put back to an older backup has not come to its
    /// epoch, or took another there, and its welcomes may lead elsewhere now.
    /// A page that begins later holds no welcome from before either.
    pub(crate) fn stands(&self, page: &pb::Commits) -> bool {
        let mut there = page.commits.iter().filter(|c| c.epoch == self.epoch);
        self.epoch < page.epoch && there.all(|c| Self::of(c) == *self)
    }
}

/// A look through the commits for one that lets this device in
/// ([`Engine::look_through`]).
pub(crate) struct Seek {
    /// Where it began, and goes on.
    pub(crate) from: u64,
    pub(crate) next: u64,
    /// A page held nothing from there on, and was asked for again.
    pub(crate) asked_again: bool,
    /// The log this device had: a commit it couldn't judge by that is looked
    /// at again with a newer one.
    pub(crate) log: u64,
    pub(crate) found: Vec<Candidate>,
    /// If there is none, this device starts a group.
    pub(crate) starts: bool,
}

impl Seek {
    pub(crate) fn new(from: u64, log: u64, starts: bool) -> Self {
        Self {
            from,
            next: from,
            asked_again: false,
            log,
            found: vec![],
            starts,
        }
    }
}

/// The commits that were looked through, and let this device in nowhere.
#[derive(Clone, Copy)]
pub(crate) struct Looked {
    pub(crate) from: u64,
    pub(crate) until: u64,
    pub(crate) log: u64,
}

impl Slot {
    /// When this member's next change that follows no entry may be.
    fn held_until(&self) -> u64 {
        self.not_before.map_or(0, |(at, _)| at)
    }
}

/// A device that asked to be added anew to a group.
pub(crate) struct Anew {
    /// The start of the group that held it: another one's first commit added
    /// it.
    start: u64,
    at: u64,
    /// A commit added it since, by whomever.
    done: bool,
}

impl Groups {
    /// This device can't go on with the slot's group, which stands at the
    /// server's epoch `at`: it replaces it, once its time came
    /// ([`ROUND_WAITS_MS`]) and its turn ([`Groups::start_turn`]).
    pub(super) fn replace_in_turn(
        &mut self,
        host: &mut GroupsHost<'_>,
        slot: Id,
        at: u64,
    ) -> Result<(), ClientError> {
        if self.contested(&host.view()) {
            return host.replace_group(self, slot, at);
        }
        let bounded = self.is_bounded(&host.view(), slot);
        let (waits, turn) = match bounded {
            // What the server lets this member do is wait enough for a text.
            true if self.writes(&host.view(), slot) => {
                (&[0][..], self.start_turn(&host.view(), slot, at))
            }
            true => (&ROUND_WAITS_MS[..], self.start_turn(&host.view(), slot, at)),
            // One of them at a time claims it.
            false => (&ROUND_WAITS_MS[..], 0),
        };
        let (now, own) = (host.now_ms(), self.restart_waits(&host.view(), slot));
        let from = {
            let s = host.slots_mut().entry(slot).or_default();
            let from = s.rounds.begin(now, waits, turn).max(s.held_until());
            if now < from {
                s.turn_at = Some(from);
            }
            from
        };
        if now < from {
            host.idle(self, slot);
            return Ok(());
        }
        if bounded {
            let started = host
                .slots_mut()
                .entry(slot)
                .or_default()
                .restarts
                .start(now, own);
            if let Err(from) = started {
                host.slots_mut().entry(slot).or_default().turn_at = Some(from);
                host.idle(self, slot);
                return Ok(());
            }
        } else {
            match self.claim_restart(host, slot, at) {
                Turn::Now => {}
                Turn::Later => {
                    host.idle(self, slot);
                    return Ok(());
                }
                Turn::Claiming => return Ok(()),
            }
            let s = host.slots_mut().entry(slot).or_default();
            // Not refused: the claim waited for it.
            let _ = s.restarts.start(now, own);
        }
        host.slots_mut().entry(slot).or_default().rounds.open = None;
        host.replace_group(self, slot, at)
    }

    /// Whether something this person wrote waits for the slot's group. What
    /// the app itself asks others for can wait a little longer.
    fn writes(&self, view: &GroupsView<'_>, slot: Id) -> bool {
        let own = |o: &Outgoing| matches!(o, Outgoing::Text(_) | Outgoing::Pins(_));
        let channels = view.slot_channels(slot);
        let mut waiting = channels.iter().filter_map(|c| view.queues().get(c));
        waiting.any(|queue| queue.iter().any(own))
    }

    fn devices(&self, view: &GroupsView<'_>, slot: Id) -> usize {
        let readers = view.current_readers(view.lead(slot));
        readers.map_or(0, |r| r.counted())
    }

    /// Whether the server bounds how many changes one member makes to the
    /// slot's group, so that apps may start a new one within seconds each
    /// time. In a larger group, where each start costs everybody more, it
    /// counts each change that others say they can't read, and each start of
    /// another, which is claimed first ([`Groups::claim_restart`]).
    pub(super) fn is_bounded(&self, view: &GroupsView<'_>, slot: Id) -> bool {
        self.devices(view, slot) <= BOUNDED_DEVICES
    }

    /// `who` was heard where this device stands.
    pub(super) fn heard_beside(&mut self, host: &mut GroupsHost<'_>, slot: Id, who: PublicKey) {
        {
            let Some(s) = host.slots_mut().get_mut(&slot) else {
                return;
            };
            if !s.alone_with.as_ref().is_some_and(|a| a.by != Some(who)) {
                return;
            }
            s.alone_with = None;
        }
        for channel in host.slot_channels(slot) {
            let ch = host.channels_mut().entry(channel).or_default();
            ch.groups.stays.heard_beside();
        }
    }

    /// Keeps the epoch of a change that its sender did wrong by: the first of
    /// the group that stands.
    fn note_unreadable(&mut self, host: &mut GroupsHost<'_>, slot: Id, epoch: u64) {
        let s = host.slots_mut().entry(slot).or_default();
        let stands = s.seen.0;
        s.unreadable_at = s.unreadable_at.filter(|at| *at >= stands).or(Some(epoch));
    }

    /// This device starts a group in the slot at epoch `at`, once that is its
    /// to do.
    pub(super) fn start_again(
        &mut self,
        host: &mut GroupsHost<'_>,
        slot: Id,
        at: u64,
    ) -> Result<(), ClientError> {
        let from = host.slots().get(&slot).map_or(0, Slot::held_until);
        if host.now_ms() < from {
            host.slots_mut().entry(slot).or_default().turn_at = Some(from);
            host.idle(self, slot);
            return Ok(());
        }
        if self.is_bounded(&host.view(), slot) {
            return host.restart_group(self, slot, at);
        }
        match self.claim_restart(host, slot, at) {
            Turn::Now => return host.restart_group(self, slot, at),
            Turn::Later => host.idle(self, slot),
            Turn::Claiming => {}
        }
        Ok(())
    }

    /// How long this device leaves others the start of a group in place of
    /// the slot's, which ended for all at epoch `at`. The server orders one
    /// start whoever else makes one, and nobody holds a turn that they don't
    /// use: a claim on it would be there for whoever ended the group, too.
    fn start_turn(&self, view: &GroupsView<'_>, slot: Id, at: u64) -> u64 {
        if self.writes(view, slot) {
            return random_below(SENDERS_TURN_MS);
        }
        let (Some(community), Some(readers)) =
            (view.community(), view.current_readers(view.lead(slot)))
        else {
            return SENDERS_TURN_MS + random_below(START_TURNS_MS);
        };
        let (me, device) = (view.identity(), view.device().device_key());
        let order = |key: &PublicKey| moose_e2ee::encryption::committer_order(slot, at, key);
        let online =
            |who: &PublicKey| !view.presence_known() || *who == me || view.online().contains(who);
        let channels = view.slot_channels(slot);
        let may_start = |who: &PublicKey| {
            let sends = |&c: &Id| {
                let may = community.channel_permissions(who, c, view.now());
                may.contains(Permissions::SEND_MESSAGES)
            };
            channels.iter().any(sends)
        };
        let mine = order(&me);
        let people: BTreeSet<&PublicKey> = readers.devices.values().collect();
        let before = |who: &&&PublicKey| online(who) && order(who) < mine && may_start(who);
        let place = people.iter().filter(before).count() as u64;
        let mine = order(&device);
        let mut own = readers.devices.iter().filter(|(_, who)| **who == me);
        let own = own.by_ref().filter(|(d, _)| order(d) < mine).count() as u64;
        let within = (own * START_TURN_DEVICE_MS).min(START_TURN_MS);
        SENDERS_TURN_MS + (place * START_TURN_MS).min(START_TURNS_MS) + within
    }

    /// Lets go of the slot's group, keeping its keys.
    pub(super) fn let_go(
        &mut self,
        host: &mut GroupsHost<'_>,
        slot: Id,
    ) -> Result<(), ClientError> {
        let s = host.slots_mut().entry(slot).or_default();
        s.sent_commit = None;
        let groups = [s.group.take(), s.previous.take()];
        for group in groups.into_iter().flatten() {
            crate::Engine::keep_keys(host.channels_mut(), &group);
            group.delete(host.device())?;
            host.keep(Keep::Now);
        }
        host.unready(slot);
        Ok(())
    }

    /// Whether a group of the slot went on without this device, which keeps
    /// its keys: it may hold this device nowhere, or in a place it can't read
    /// by, and perhaps no one.
    fn left_behind(&self, view: &GroupsView<'_>, slot: Id) -> bool {
        view.slot_channels(slot).iter().any(|c| {
            view.channels().get(c).is_some_and(|ch| {
                !ch.kept_keys.is_empty() && !ch.inherited && (ch.left_out || !view.shared())
            })
        })
    }

    /// Asks those who may commit to the slot's group to add this device anew,
    /// if a group went on without it and it may start none itself: to them it
    /// may still be in there.
    fn ask_to_add_anew(&mut self, host: &mut GroupsHost<'_>, slot: Id) {
        if host.may_commit(slot)
            || host.log_differs()
            || !self.held_as_mine(&host.view(), slot)
            || !self.left_behind(&host.view(), slot)
        {
            return;
        }
        self.ask_anew(host, slot);
    }

    /// The asking itself, and when it is next.
    fn ask_anew(&mut self, host: &mut GroupsHost<'_>, slot: Id) {
        let now = host.now_ms();
        let out = &mut host.slots_mut().entry(slot).or_default().outside;
        let first = || now + ANEW_WAIT_MS + random_below(ANEW_SPREAD_MS);
        let mut at = *out.ask_at.get_or_insert_with(first);
        if now >= at {
            at = now + ANEW_AGAIN_MS + random_below(ANEW_AGAIN_SPREAD_MS);
            out.ask_at = Some(at);
            out.asked_ms = Some(now);
            let unreadable_at = host.slots()[&slot].unreadable_at;
            let ask = Request::AddAnew(pb::AddAnew {
                group: slot,
                unreadable_at,
            });
            host.request(Pending::AddAnew, ask);
        }
        let s = host.slots_mut().entry(slot).or_default();
        s.turn_at = Some(s.turn_at.map_or(at, |turn| turn.min(at)));
    }

    /// Somebody came online: a device that asked in vain to be added anew asks
    /// again soon.
    pub(super) fn somebody_may_add_anew(&mut self, host: &mut GroupsHost<'_>) {
        let now = host.now_ms();
        for s in host.slots_mut().values_mut() {
            let out = &mut s.outside;
            if out.ask_at.is_some() && out.asked_ms.is_some_and(|at| now >= at + ANEW_ONLINE_MS) {
                let at = now + ANEW_WAIT_MS + random_below(ANEW_SPREAD_MS);
                out.ask_at = Some(at);
                s.turn_at = Some(s.turn_at.map_or(at, |turn| turn.min(at)));
            }
        }
    }

    /// A device asks to be added anew to a group: done in this device's turn,
    /// if the log entitles it and it wasn't within the hour.
    pub(super) fn asked_to_add_anew(&mut self, host: &mut GroupsHost<'_>, ask: &pb::ToAddAnew) {
        let slot = ask.group;
        let Ok(device) = PublicKey::from_bytes(&ask.device) else {
            return;
        };
        let entitled = host
            .current_readers(host.lead(slot))
            .is_some_and(|r| r.devices.contains_key(&device));
        if !entitled || device == host.device().device_key() || !host.may_commit(slot) {
            return;
        }
        let now = host.now_ms();
        {
            let Some(s) = host.slots_mut().get_mut(&slot) else {
                return;
            };
            s.anew.retain(|_, a| now < a.at + ANEW_ONCE_MS);
            let held = (s.group.as_ref()).filter(|g| g.members().iter().any(|(_, d)| *d == device));
            let Some(start) = held.map(Group::start) else {
                return;
            };
            if s.anew.contains_key(&device) {
                return;
            }
            let (at, done) = (now, false);
            s.anew.insert(device, Anew { start, at, done });
            let ranked = ask.ranked.iter();
            let ranked = ranked.filter_map(|k| PublicKey::from_bytes(k).ok());
            s.ranked = Some((ask.head_sequence, ranked.collect()));
        }
        host.unclaimable_remove(&device);
        host.sync_slot(self, slot);
    }

    /// The devices to add anew to `group`, the slot's.
    pub(super) fn asked_anew(
        &self,
        view: &GroupsView<'_>,
        slot: Id,
        group: &Group,
    ) -> BTreeSet<PublicKey> {
        let Some(s) = view.slots().get(&slot).filter(|s| !s.anew.is_empty()) else {
            return BTreeSet::new();
        };
        let (now, readers) = (view.now_ms(), view.current_readers(view.lead(slot)));
        let due = s.anew.iter().filter(|(device, a)| {
            now < a.at + ANEW_ONCE_MS
                && readers
                    .as_ref()
                    .is_some_and(|r| r.devices.contains_key(device))
                && !a.done
                && a.start == group.start()
        });
        due.map(|(device, _)| *device).collect()
    }

    /// The slot's group took a commit: who that added needs no other one.
    pub(super) fn added_anew(&mut self, host: &mut GroupsHost<'_>, slot: Id) {
        let Some(s) = host.slots_mut().get_mut(&slot) else {
            return;
        };
        let added = s.group.iter().flat_map(Group::added);
        for device in added {
            if let Some(a) = s.anew.get_mut(device) {
                a.done = true;
            }
        }
    }

    /// Whether `readers` hold this device as this identity's.
    pub(super) fn holds_me(&self, view: &GroupsView<'_>, readers: &Readers) -> bool {
        readers.devices.get(&view.device().device_key()) == Some(&view.identity())
    }

    /// Whether another member lists this device as theirs. Apps hold it for
    /// whoever listed it first (`Community::lists_before`), so where that is
    /// the other one they would replace a group this device started, again
    /// and again. It starts none while its place is in question.
    pub(super) fn contested(&self, view: &GroupsView<'_>) -> bool {
        view.community()
            .is_some_and(|c| self.contenders(view, c).next().is_some())
    }

    /// The other members of `c` who list this device as theirs.
    fn contenders<'a>(
        &self,
        view: &GroupsView<'_>,
        c: &'a Community,
    ) -> impl Iterator<Item = PublicKey> + use<'a> {
        let (me, device) = (view.identity(), view.device().device_key());
        c.members.iter().filter_map(move |(who, member)| {
            let listed = &member.identity.document().devices;
            (*who != me && listed.iter().any(|d| d.device_key == device)).then_some(*who)
        })
    }

    /// Whether another member listed this device as theirs at the log entry
    /// `sequence` or has since.
    fn contested_since(&self, view: &GroupsView<'_>, sequence: u64) -> bool {
        let device = view.device().device_key();
        // Its key in any other field, which a member can write into a name
        // or a topic, lists nothing.
        let lists = |entry: &Signed| {
            entry.body.windows(32).any(|w| w == device.as_bytes())
                && carried_document(entry).is_some_and(|d| {
                    d.devices.iter().any(|d| d.device_key == device)
                        && !self.is_or_was_mine(view, d.identity_key)
                })
        };
        let after = usize::try_from(sequence).map_or(usize::MAX, |s| s.saturating_add(1));
        let (until, since) = view.log().split_at(after.min(view.log().len()));
        since.iter().any(lists)
            || (until.iter().any(lists)
                && Community::replay(until)
                    .is_ok_and(|c| self.contenders(view, &c).next().is_some()))
    }

    /// Whether `key` is this member's identity key, or one the log replaced
    /// by it. A rotation into a key the community holds as disputed replaced
    /// nobody's: the log keeps one that only disputed an identity, and it
    /// may name this member's key.
    fn is_or_was_mine(&self, view: &GroupsView<'_>, mut key: PublicKey) -> bool {
        let me = view.identity();
        for entry in view.log() {
            if key == me {
                break;
            }
            if let Some(Change::RotateIdentity(r)) = decode_entry(entry).and_then(|e| e.change)
                && let Some(named) = r
                    .statement
                    .and_then(|s| pb::RotationStatement::decode(s.body.as_slice()).ok())
                && named.old_identity_key == key.to_vec()
                && let Ok(new) = PublicKey::from_bytes(&named.new_identity_key)
                && !view
                    .community()
                    .is_some_and(|c| c.disputed.contains_key(&new))
            {
                key = new;
            }
        }
        key == me
    }

    /// The connection to the hub ended: the time until the next doesn't
    /// count as waited.
    pub(super) fn outside_paused(&mut self, host: &mut GroupsHost<'_>) {
        let slots: Vec<Id> = host.slots().keys().copied().collect();
        for slot in slots {
            self.set_awaits(host, slot, None);
            let waited = self.out_ms(&host.view(), slot);
            for channel in host.slot_channels(slot) {
                if let Some(ch) = host.channels_mut().get_mut(&channel) {
                    ch.groups.out_ms = waited;
                }
            }
            let out = &mut host.slots_mut().get_mut(&slot).expect("present").outside;
            out.since = None;
            out.look_at = None;
        }
    }

    /// A group holds this device, or the log gives it no place in one: the
    /// next time it is out counts from nothing.
    pub(super) fn outside_ended(&mut self, host: &mut GroupsHost<'_>, slot: Id) {
        self.set_awaits(host, slot, None);
        for channel in host.slot_channels(slot) {
            let ended = host
                .channels_mut()
                .get_mut(&channel)
                .is_some_and(|ch| std::mem::take(&mut ch.groups.out_ms) > 0);
            if ended {
                host.keep(Keep::Soon);
            }
        }
        if let Some(s) = host.slots_mut().get_mut(&slot) {
            let out = &mut s.outside;
            out.since = None;
            out.started = 0;
            out.start_at = None;
            out.group_head = None;
            out.replaced_at = None;
            out.started_by.clear();
            out.stood_at = None;
            out.put_out = false;
            out.look_at = None;
            out.ask_at = None;
            (s.restart_from, s.start_claimed, s.unreadable_at) = (None, false, None);
        }
    }

    /// This member is out of the community: so for every slot.
    pub(super) fn all_outside_ended(&mut self, host: &mut GroupsHost<'_>) {
        let slots: Vec<Id> = host.slots().keys().copied().collect();
        for slot in slots {
            self.outside_ended(host, slot);
        }
    }

    /// How long this device has been out of the slot's group.
    fn out_ms(&self, view: &GroupsView<'_>, slot: Id) -> u64 {
        let channels = view.slot_channels(slot);
        let before = channels
            .iter()
            .filter_map(|c| view.channels().get(c))
            .map(|ch| ch.groups.out_ms)
            .max();
        let since = view.slots().get(&slot).and_then(|s| s.outside.since);
        before.unwrap_or(0) + since.map_or(0, |at| view.now_ms().saturating_sub(at))
    }

    /// How long this device has waited to be added to `channel`'s group, as
    /// the state keeps it.
    pub(super) fn waited_ms(&self, view: &GroupsView<'_>, channel: Id) -> u64 {
        let Some(slot) = view.slot_of(channel) else {
            return 0;
        };
        let started = view.slots().get(&slot).map_or(0, |s| s.outside.started);
        self.out_ms(view, slot).saturating_sub(started)
    }

    /// A change took this device out of `group`, though `readers`, those at
    /// the change's own head, hold it: it keeps the keys it held.
    pub(super) fn taken_out(
        &mut self,
        host: &mut GroupsHost<'_>,
        slot: Id,
        group: &Group,
        readers: &Readers,
    ) {
        crate::Engine::keep_keys(host.channels_mut(), group);
        if readers.counted() > RESTART_DEVICES {
            // Kept to read by, and no reason to start a group this large
            // before others were asked to add it.
            for channel in group.channels() {
                host.channels_mut().entry(channel).or_default().inherited = true;
            }
            host.slots_mut().entry(slot).or_default().outside.put_out = true;
        }
    }

    /// `by`'s commit took this device out of the slot's group, which stood at
    /// the log entry `before`, though the log entitles it, or was refused for
    /// the group it leads to: kept to tell the person, unless there was a
    /// reason. A member who came back since has their devices added anew, and
    /// an app may take a device that another member lists for that member's.
    pub(super) fn note_meddling(
        &mut self,
        host: &mut GroupsHost<'_>,
        slot: Id,
        by: PublicKey,
        before: u64,
        epoch: u64,
    ) {
        if self.has_reason(&host.view(), by, before) {
            return;
        }
        self.note_unreadable(host, slot, epoch);
        let now = host.now_ms();
        let out = &mut host.slots_mut().entry(slot).or_default().outside;
        out.taken.retain(|(_, at, _)| within_a_day(*at, now));
        if out.taken.iter().any(|(_, _, e)| *e == epoch) {
            return;
        }
        out.taken.push((by, now, epoch));
        let times = out.taken.iter().filter(|(who, ..)| *who == by).count();
        if times >= TAKEN_OUT_TOLD {
            out.untold = Some((by, times));
        }
    }

    /// Whether there may be a good reason for what `by` did to a group that
    /// stood at the log entry `before`.
    fn has_reason(&self, view: &GroupsView<'_>, by: PublicKey, before: u64) -> bool {
        let me = view.identity();
        let returned = view
            .community()
            .and_then(|c| c.members.get(&me))
            .is_none_or(|m| m.joined_sequence > before);
        by == me || returned || self.contested_since(view, before)
    }

    /// This device couldn't go on with the slot's group, which stood at the
    /// log entry `before`, for what the server says `by` did at `epoch`. The
    /// person is told at once that it happens: until somebody sees to it, the
    /// group may be broken more than it works. Not `sure`: that can be for
    /// what this device lacks itself, or for its clock.
    pub(super) fn note_broken(
        &mut self,
        host: &mut GroupsHost<'_>,
        slot: Id,
        by: Option<PublicKey>,
        before: u64,
        epoch: u64,
        sure: bool,
    ) {
        let me = host.identity();
        if by.is_some_and(|by| by != me && self.has_reason(&host.view(), by, before)) {
            return;
        }
        // One that may stand where nobody else does knows of no change that
        // others can't read either.
        let alone = {
            let s = host.slots_mut().entry(slot).or_default();
            let alone_since = s.alone_with.as_ref().map(|a| a.start);
            alone_since.is_some() && s.group.as_ref().map(Group::start) == alone_since
        };
        if sure && !alone {
            self.note_unreadable(host, slot, epoch);
        }
        let now = host.now_ms();
        {
            let broken = &mut host.slots_mut().entry(slot).or_default().outside.broken;
            broken.retain(|b| within_a_day(b.at, now));
            if broken.iter().any(|b| b.epoch == epoch) {
                return;
            }
            if broken.len() == BREAKS_NOTED {
                broken.remove(0);
            }
            broken.push(Break { at: now, epoch });
        }
        host.keep(Keep::Soon);
        let times = host.slots()[&slot].outside.broken.len();
        // The second time, the fourth, the eighth and so on.
        if times < TAKEN_OUT_TOLD || !times.is_power_of_two() {
            return;
        }
        let channels = host.slot_channels(slot);
        host.event(Event::Broken { channels, times });
    }

    /// The server ordered a change of this device's, which `started` the
    /// group or not.
    pub(super) fn own_change_ordered(
        &mut self,
        host: &mut GroupsHost<'_>,
        slot: Id,
        started: bool,
    ) {
        if started {
            host.slots_mut().entry(slot).or_default().alone_with = None;
            for channel in host.slot_carries(slot) {
                host.stands_in_another(self, slot, channel);
            }
        } else {
            host.stepped(self, slot);
        }
    }

    /// What this device noted of its groups, to be saved with them: an app is
    /// closed and opened many times a day.
    pub(super) fn noted_saved(&self, view: &GroupsView<'_>) -> Vec<pb::GroupNoted> {
        let saved = |(&group, s): (&Id, &Slot)| {
            let out = &s.outside;
            let broke = out.broken.iter().map(|b| pb::GroupBroke {
                at_ms: b.at,
                epoch: b.epoch,
                ..Default::default()
            });
            let taken = out.taken.iter().map(|(by, at, epoch)| pb::GroupBroke {
                at_ms: *at,
                epoch: *epoch,
                by: by.to_vec(),
            });
            let started = out.started_by.iter().map(|s| s.epoch).min();
            let noted = pb::GroupNoted {
                group,
                broke: broke.collect(),
                taken: taken.collect(),
                alone_since: s.alone_with.as_ref().map(|a| a.start),
                alone_with: (s.alone_with.as_ref())
                    .and_then(|a| Some(a.by?.to_vec()))
                    .unwrap_or_default(),
                stood_at: out.stood_at.map(|(at, _)| at),
                noted_to: started.or(out.stood_at.map(|(_, to)| to)).unwrap_or(0),
            };
            let empty = pb::GroupNoted {
                group,
                ..Default::default()
            };
            (noted != empty).then_some(noted)
        };
        view.slots().iter().filter_map(saved).collect()
    }

    pub(super) fn restore_noted(&mut self, host: &mut GroupsHost<'_>, groups: &[pb::GroupNoted]) {
        for g in groups {
            let s = host.slots_mut().entry(g.group).or_default();
            s.alone_with = g.alone_since.map(|start| AloneWith {
                start,
                by: super::apart::key(&g.alone_with),
            });
            let out = &mut s.outside;
            let broke = g.broke.iter().map(|b| Break {
                at: b.at_ms,
                epoch: b.epoch,
            });
            out.broken = broke.collect();
            out.taken = (g.taken.iter())
                .filter_map(|b| Some((super::apart::key(&b.by)?, b.at_ms, b.epoch)))
                .collect();
            out.stood_at = g.stood_at.map(|at| (at, g.noted_to));
        }
    }

    /// A member has another key from now on: what was noted of them stays.
    pub(super) fn renamed(&mut self, host: &mut GroupsHost<'_>, old: PublicKey, new: PublicKey) {
        let rename = |who: &mut PublicKey| {
            if *who == old {
                *who = new;
            }
        };
        for s in host.slots_mut().values_mut() {
            let out = &mut s.outside;
            out.taken.iter_mut().for_each(|(who, ..)| rename(who));
            out.untold.iter_mut().for_each(|(who, _)| rename(who));
            out.started_by.iter_mut().for_each(|s| rename(&mut s.by));
        }
    }

    /// How far the server's clock is ahead of this device's, in seconds.
    pub(super) fn server_ahead(&self, view: &GroupsView<'_>) -> Option<i64> {
        view.server_clock().ahead
    }

    /// Whether this device's clock and the server's agree.
    pub(super) fn clocks_agree(&self, view: &GroupsView<'_>) -> bool {
        self.server_ahead(view)
            .is_some_and(|ahead| ahead.unsigned_abs() <= CLOCK_OFF)
    }

    /// Whether what this device refused with `e` is the doing of whoever sent
    /// it. The dates of a package they added may be fine but for this device's
    /// clock: they count only where the server's says the same. That is known to
    /// a few seconds, and an adder's clock may be off as well, but a server
    /// hands out no package that begins less than ten minutes before
    /// ([`CLOCKS_OFF`](moose_e2ee::encryption::CLOCKS_OFF)), and none that
    /// doesn't see to it says who sent a change.
    pub(super) fn is_their_doing(&self, view: &GroupsView<'_>, e: &EncryptionError) -> bool {
        let server_now = view.server_clock().at(view.now());
        match e {
            EncryptionError::NotValidYet(from) => self.clocks_agree(view) && *from > server_now,
            EncryptionError::RanOut(until) => self.clocks_agree(view) && *until <= server_now,
            _ => true,
        }
    }

    /// Who started a group in place of this device's that has no place for it,
    /// though the log they knew gave it one.
    pub(super) fn left_out_by(&self, view: &GroupsView<'_>, slot: Id) -> Vec<Started> {
        if view.log_differs() {
            return vec![];
        }
        let started_by = view.slots().get(&slot).map(|s| &s.outside.started_by);
        let placed = |s: &&Started| {
            let readers = view.slot_readers_at(slot, s.logged);
            readers.is_some_and(|r| self.holds_me(view, &r))
        };
        let left_out = started_by.into_iter().flatten().filter(placed);
        left_out.copied().collect()
    }

    /// Whether they could surely have added it: the server had packages of
    /// its to do so by, which this device holds the secrets of and any clock
    /// takes that is off by less than a day.
    pub(super) fn could_be_added(&self, view: &GroupsView<'_>) -> bool {
        let server_now = view.server_clock().at(view.now());
        let lasts = moose_e2ee::encryption::PACKAGE_VALID_FOR + PACKAGES_SETTLED;
        self.clocks_agree(view)
            && view.packages_dated().is_some_and(|(from, until)| {
                from.saturating_add(PACKAGES_SETTLED) <= server_now
                    && until >= server_now.saturating_add(lasts)
            })
    }

    /// Whether the log gives this device to its own member in the slot's
    /// channels, whoever else lists it.
    fn held_as_mine(&self, view: &GroupsView<'_>, slot: Id) -> bool {
        view.current_readers(view.lead(slot))
            .is_some_and(|r| self.holds_me(view, &r))
    }

    /// This device is out of the slot's group: counts for how long, tells
    /// what keeps it out of the channels, if that changed, and sets when to
    /// look again.
    fn still_outside(&mut self, host: &mut GroupsHost<'_>, slot: Id) {
        let by: Vec<PublicKey> = {
            let view = host.view();
            view.community()
                .into_iter()
                .flat_map(|c| self.contenders(&view, c))
                .collect()
        };
        let now = host.now_ms();
        host.slots_mut()
            .entry(slot)
            .or_default()
            .outside
            .since
            .get_or_insert(now);
        let (out_ms, waited) = {
            let view = host.view();
            (
                self.out_ms(&view, slot),
                self.waited_ms(&view, view.lead(slot)),
            )
        };
        if (SAVED_EACH_MS..=SAVED_UP_TO_MS).contains(&waited) {
            host.keep(Keep::Soon);
        }
        // Whom it waits for turns on whether its member appears offline too.
        self.online_changed(host);
        let undecided = host.statuses_undecided_until();
        let next = [
            undecided.map(|until| until.saturating_sub(now)),
            (out_ms < AWAITS_AFTER_MS).then(|| AWAITS_AFTER_MS - out_ms),
            (out_ms < TOLD_AFTER_MS).then(|| TOLD_AFTER_MS - out_ms),
            (out_ms < WAITING_AFTER_MS).then(|| WAITING_AFTER_MS - out_ms),
            (waited < SAVED_UP_TO_MS).then(|| SAVED_EACH_MS - waited % SAVED_EACH_MS),
        ];
        {
            let s = host.slots_mut().entry(slot).or_default();
            s.outside.look_at = next.into_iter().flatten().min().map(|after| now + after);
        }
        // Where the log holds it for its own member, apps let it in as any
        // other: only where that takes long does the other one matter.
        let mine = self.held_as_mine(&host.view(), slot);
        let place = if !by.is_empty() && (!mine || out_ms >= TOLD_AFTER_MS) {
            Place::Contested { by }
        } else if out_ms < TOLD_AFTER_MS {
            Place::In
        } else if out_ms < WAITING_AFTER_MS {
            Place::Out
        } else {
            Place::Waiting
        };
        for channel in host.slot_channels(slot) {
            self.set_place(host, channel, &place);
        }
        self.tell_awaits(host, slot);
    }

    /// Tells the app what the slot's channels wait for, if that changed.
    fn tell_awaits(&mut self, host: &mut GroupsHost<'_>, slot: Id) {
        let wait = host.slots().get(&slot).and_then(|s| s.outside.start_at);
        let long =
            self.out_ms(&host.view(), slot) >= AWAITS_AFTER_MS && !self.contested(&host.view());
        let what = match wait.filter(|_| long) {
            Some((WaitFor::Own, _)) => Some(Awaits::OwnDevice),
            Some((WaitFor::Turns, _)) => Some(Awaits::Others),
            // It is in within seconds.
            Some((WaitFor::WayBack | WaitFor::Nobody, _)) | None => None,
        };
        self.set_awaits(host, slot, what);
    }

    fn set_awaits(&mut self, host: &mut GroupsHost<'_>, slot: Id, what: Option<Awaits>) {
        for channel in host.slot_channels(slot) {
            let changed = host.channels_mut().get_mut(&channel).is_some_and(|ch| {
                if ch.groups.awaits == what {
                    false
                } else {
                    ch.groups.awaits = what;
                    true
                }
            });
            if changed {
                host.event(Event::Awaits { channel, what });
            }
        }
    }

    fn set_place(&mut self, host: &mut GroupsHost<'_>, channel: Id, place: &Place) {
        let changed = {
            let ch = host.channels_mut().entry(channel).or_default();
            if ch.groups.place != *place {
                ch.groups.place = place.clone();
                true
            } else {
                false
            }
        };
        if changed {
            host.event(Event::Place {
                channel,
                place: place.clone(),
            });
        }
    }

    /// Looks at each slot whose time to has come.
    pub(super) fn look_outside(&mut self, host: &mut GroupsHost<'_>) {
        let now = host.now_ms();
        let due = |s: &Slot| s.outside.look_at.is_some_and(|at| now >= at);
        let slots: Vec<Id> = host
            .slots()
            .iter()
            .filter(|(_, s)| due(s))
            .map(|(&slot, _)| slot)
            .collect();
        for slot in slots {
            self.still_outside(host, slot);
        }
    }

    /// The log moved: who lists this device may have changed.
    pub(super) fn tell_contested(&mut self, host: &mut GroupsHost<'_>) {
        let listed = {
            let view = host.view();
            let community = view.community();
            community.is_some_and(|c| self.contenders(&view, c).next().is_some())
        };
        let slots: Vec<Id> = {
            let view = host.view();
            let told = |c: &Id| {
                view.channels()
                    .get(c)
                    .is_some_and(|ch| matches!(ch.groups.place, Place::Contested { .. }))
            };
            view.slots()
                .iter()
                .filter(|(slot, s)| {
                    (listed && s.group.is_none()) || view.slot_channels(**slot).iter().any(told)
                })
                .map(|(&slot, _)| slot)
                .collect()
        };
        for slot in slots {
            let channels = host.slot_channels(slot);
            if channels.iter().any(|&c| host.can_read(c)) {
                self.still_outside(host, slot);
            } else {
                self.tell_unlisted(host, &channels);
            }
        }
    }

    /// The log gives this device no place in `channels`. Where this member
    /// may view one and lists the device, that is because another member
    /// listed it first: once they are out, it is this member's.
    pub(super) fn tell_unlisted(&mut self, host: &mut GroupsHost<'_>, channels: &[Id]) {
        if !host.log_lists_this_device() {
            return;
        }
        let me = host.identity();
        let by: Vec<PublicKey> = {
            let view = host.view();
            view.community()
                .into_iter()
                .flat_map(|c| self.contenders(&view, c))
                .collect()
        };
        let now = host.now();
        for &channel in channels {
            let known = host.current_readers(channel).is_some();
            let views = host.community().is_some_and(|c| {
                c.channel_permissions(&me, channel, now)
                    .contains(Permissions::VIEW_CHANNEL)
            });
            if known && views {
                self.set_place(host, channel, &Place::Contested { by: by.clone() });
            }
        }
    }

    /// The slot's group holds this device and follows the log.
    pub(super) fn inside(&mut self, host: &mut GroupsHost<'_>, slot: Id) {
        let channels = host.slot_channels(slot);
        for &channel in &channels {
            self.set_place(host, channel, &Place::In);
        }
        self.outside_ended(host, slot);
        host.lost_no_more(slot);
        let untold = host
            .slots_mut()
            .get_mut(&slot)
            .and_then(|s| s.outside.untold.take());
        if let Some((by, times)) = untold {
            host.event(Event::TakenOut {
                channels,
                by,
                times,
            });
        }
    }

    /// No welcome the server holds opens for this device, and no group holds
    /// it. It starts the slot's group again once it waited to be added, if
    /// it may: the fetch this comes after was the last look for a welcome.
    pub(super) fn outside(&mut self, host: &mut GroupsHost<'_>, slot: Id) {
        if host.is_reading() {
            // A replica adds nobody and takes no group: the wait goes on
            // once the hub is back.
            return host.idle(self, slot);
        }
        let log = host.log_head();
        let needs_look = {
            let s = host.slots_mut().entry(slot).or_default();
            match s.out_at {
                None => false,
                Some(out) => {
                    let covers =
                        |l: Looked| l.log == log && l.from <= out.epoch && l.until >= s.seen.1;
                    !s.looked.is_some_and(covers)
                }
            }
        };
        if needs_look {
            return host.look_through(slot, false);
        }
        self.still_outside(host, slot);
        // Judged by the log its starter knew, once that is here.
        let left_out = self.left_out_by(&host.view(), slot);
        for s in left_out {
            if s.logged <= log {
                let sure = self.could_be_added(&host.view());
                self.note_broken(host, slot, Some(s.by), s.before, s.epoch, sure);
            }
        }
        {
            let started_by = &mut host.slots_mut().entry(slot).or_default().outside.started_by;
            started_by.retain(|s| s.logged > log);
        }
        let may = host.may_commit(slot) && !self.contested(&host.view());
        let readers = host
            .readers_with_me(host.lead(slot))
            .filter(|r| may && self.holds_me(&host.view(), r));
        let Some((devices, large)) =
            readers.map(|r| (r.devices.len(), r.counted() > RESTART_DEVICES))
        else {
            self.ask_to_add_anew(host, slot);
            return host.idle(self, slot);
        };
        // No other device may read here, so none will ever add this one: an
        // identity that was the channel's only reader moved to new keys,
        // say.
        let alone = devices == 1;
        let wait = if self.left_behind(&host.view(), slot) {
            WaitFor::WayBack
        } else {
            self.who_could_add_it(&host.view(), slot)
        };
        let (now, out_ms) = (host.now_ms(), self.out_ms(&host.view(), slot));
        // Everybody out at once takes turns; one taken out alone can't wait
        // for the turns of others who are in.
        let bounded = self.is_bounded(&host.view(), slot);
        let replaced = host.slots().get(&slot).and_then(|s| s.outside.replaced_at);
        let turn = (replaced.filter(|_| bounded)).map(|at| self.start_turn(&host.view(), slot, at));
        let at = {
            let s = host.slots_mut().entry(slot).or_default();
            let started = s.outside.started;
            let again = bounded && (s.restarts.lately(now) || s.rounds.again(now));
            let way_back = match (again, turn) {
                (true, Some(turn)) => TAKEN_OUT_AGAIN_MS + turn,
                (true, None) => TAKEN_OUT_AGAIN_MS + random_below(TAKEN_OUT_AGAIN_MS),
                (false, Some(turn)) => TAKEN_OUT_WAIT_MS + turn,
                (false, None) => TAKEN_OUT_WAIT_MS + random_below(TAKEN_OUT_SPREAD_MS),
            };
            let at = match (wait, s.outside.start_at) {
                // Something to send since makes it sooner.
                (WaitFor::WayBack, Some((WaitFor::WayBack, at))) if bounded => {
                    at.min(out_ms.max(started) + way_back)
                }
                (_, Some((before, at))) if before == wait => at,
                (WaitFor::WayBack, _) => started + way_back,
                // Counted from now, also where it waited before: whoever just
                // went may be back at once, as when the server restarted.
                (WaitFor::Nobody, before) => {
                    let at = out_ms + NOBODY_ON_WAIT_MS + random_below(NOBODY_ON_SPREAD_MS);
                    before.map_or(at, |(_, before)| at.min(before))
                }
                (WaitFor::Own, before) => {
                    let at = out_ms + OWN_WAIT_MS + random_below(OWN_SPREAD_MS);
                    before.map_or(at, |(_, before)| at.min(before))
                }
                // Someone who could add it came online: their turn first.
                (WaitFor::Turns, Some((WaitFor::Nobody | WaitFor::Own, _))) => {
                    out_ms + TURN_WAIT_MS + random_below(NOBODY_ON_SPREAD_MS)
                }
                (WaitFor::Turns, _) => {
                    started + NOT_ADDED_WAIT_MS + random_below(NOT_ADDED_SPREAD_MS)
                }
            };
            s.outside.start_at = Some((wait, at));
            at
        };
        self.tell_awaits(host, slot);
        let others = matches!(wait, WaitFor::Turns | WaitFor::Own);
        if others && large {
            // To the others it may be in there still. That one of them adds it
            // anew costs everybody far less than a new group.
            if !host.log_differs() {
                self.ask_anew(host, slot);
            }
            if !host.slots()[&slot].outside.put_out {
                return host.idle(self, slot);
            }
        }
        if out_ms < at && !alone {
            let s = host.slots_mut().entry(slot).or_default();
            let at = now + (at - out_ms);
            s.turn_at = Some(s.turn_at.filter(|t| *t > now).map_or(at, |t| t.min(at)));
            return host.idle(self, slot);
        }
        // Started at the epoch the last page gives.
        host.look_through(slot, true);
    }

    /// Who online could have a device in the slot's group: one that may read
    /// there, of a member who was one by the group's last commit. Who is
    /// online is told by person, so another device of this member's own may
    /// be open or not. Not known: as if somebody could.
    fn who_could_add_it(&self, view: &GroupsView<'_>, slot: Id) -> WaitFor {
        let (Some(community), Some(readers), Some(at)) = (
            view.community(),
            view.current_readers(view.lead(slot)),
            view.slots().get(&slot).and_then(|s| s.outside.group_head),
        ) else {
            return WaitFor::Turns;
        };
        let (me, device) = (view.identity(), view.device().device_key());
        let was_there = |who| {
            let member = community.members.get(who);
            member.is_some_and(|m| m.joined_sequence <= at)
        };
        let devices = readers.devices.iter().filter(|(d, _)| **d != device);
        let mut there = devices.map(|(_, who)| who).filter(|who| was_there(who));
        let others = |who: &PublicKey| *who != me && view.online().contains(who);
        if !view.presence_known() || there.clone().any(others) {
            WaitFor::Turns
        } else if there.any(|who| *who == me) {
            match view.appears_offline() {
                Some(false) => WaitFor::Own,
                _ => WaitFor::Turns,
            }
        } else {
            WaitFor::Nobody
        }
    }

    /// Who is online, or whether this member appears so, may have changed:
    /// where that changes what this device waits for
    /// to be in a group, it looks again now.
    pub(super) fn online_changed(&mut self, host: &mut GroupsHost<'_>) {
        let waiting: Vec<Id> = {
            let view = host.view();
            view.slots()
                .iter()
                .filter(|(slot, s)| match s.outside.start_at {
                    Some((WaitFor::WayBack, _)) | None => false,
                    Some((wait, _)) => wait != self.who_could_add_it(&view, **slot),
                })
                .map(|(&slot, _)| slot)
                .collect()
        };
        let now = host.now_ms();
        for slot in waiting {
            host.slots_mut().get_mut(&slot).expect("present").turn_at = Some(now);
        }
    }

    /// How long this device leaves between its starts of the slot's group.
    fn restart_waits(&self, view: &GroupsView<'_>, slot: Id) -> &'static [u64] {
        if self.is_bounded(view, slot) {
            if self.writes(view, slot) {
                return &[0];
            }
            &RESTART_WAITS_MS
        } else if view.slots().get(&slot).is_some_and(|s| s.outside.put_out) {
            &RESTART_WAITS_ALONE_MS
        } else {
            &RESTART_WAITS_MS
        }
    }

    /// Whether this device starts the slot's group, a large one, again now,
    /// at epoch `at`: once the server told it that no other device is doing
    /// so. It asks each time, also after another's: the server counts claims,
    /// so nobody can hold one for long, and changes wait for whoever does.
    pub(super) fn claim_restart(&mut self, host: &mut GroupsHost<'_>, slot: Id, at: u64) -> Turn {
        if self.contested(&host.view()) {
            return Turn::Later;
        }
        let Some(readers) = host.readers_with_me(host.lead(slot)) else {
            return Turn::Later;
        };
        let (now, waits) = (host.now_ms(), self.restart_waits(&host.view(), slot));
        {
            let s = host.slots_mut().entry(slot).or_default();
            // Nothing is claimed that can't be used at once.
            let from = s.restart_from.unwrap_or(0).max(s.restarts.next(waits));
            if now < from {
                s.turn_at = Some(from);
                return Turn::Later;
            }
            s.restart_from = None;
            if std::mem::take(&mut s.start_claimed) {
                return Turn::Now;
            }
        }
        host.request(
            Pending::RestartLease { slot },
            Request::ClaimCommit(pb::ClaimCommit {
                group: slot,
                head_sequence: readers.head.sequence,
                restart_at: at,
            }),
        );
        Turn::Claiming
    }

    /// The server answered the claim to start the slot's group again:
    /// another device holds it (`other`), or this one goes on, after a look
    /// at what the group has become meanwhile.
    pub(super) fn restart_claimed(
        &mut self,
        host: &mut GroupsHost<'_>,
        slot: Id,
        lease: &pb::CommitLease,
    ) {
        let now = host.now_ms();
        let left = lease
            .expires_at
            .saturating_sub(host.server_clock().at(host.now()));
        let left = match self.clocks_agree(&host.view()) {
            true => (left.max(1) * 1000).min(LEASE_WAIT_MS),
            false => LEASE_WAIT_MS,
        };
        {
            let s = host.slots_mut().entry(slot).or_default();
            if lease.other {
                let from = now + left + random_below(TAKEN_OUT_SPREAD_MS);
                s.restart_from = Some(from);
                s.turn_at = Some(from);
            } else {
                (s.restart_from, s.start_claimed) = (Some(now), true);
                s.again = true;
            }
        }
        host.idle(self, slot);
    }

    /// Whether this device may start the slot's group again now; if only
    /// later, it looks again then.
    pub(super) fn may_restart(&mut self, host: &mut GroupsHost<'_>, slot: Id) -> bool {
        if self.contested(&host.view()) {
            return false;
        }
        let (now, out_ms) = (host.now_ms(), self.out_ms(&host.view(), slot));
        let waits = self.restart_waits(&host.view(), slot);
        let s = host.slots_mut().entry(slot).or_default();
        match s.restarts.start(now, waits) {
            Ok(()) => {
                s.outside.started = out_ms;
                s.outside.start_at = None;
                true
            }
            Err(at) => {
                s.turn_at = Some(at);
                false
            }
        }
    }
}

/// The identity document a log entry brings into the log, if any: a
/// founder's, a joiner's, a member's newer one or a bot's.
fn carried_document(entry: &Signed) -> Option<Document> {
    let document = match decode_entry(entry)?.change? {
        Change::Found(c) => c.owner_document,
        Change::Join(c) => c.identity_document,
        Change::UpdateIdentity(c) => c.document,
        Change::RotateIdentity(c) => c.new_document,
        Change::AddBot(pb::AddBot { card, .. }) | Change::EditBot(pb::EditBot { card, .. }) => {
            pb::BotCard::decode(card?.body.as_slice())
                .ok()?
                .identity_document
        }
        _ => None,
    };
    moose_core::identity::verify_document(&document?).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::engine::tests::{T0, engine};
    use crate::names::names_keys::Read;
    use moose_core::address::Address;
    use moose_core::community::invite_code_hash;
    use moose_core::identity::{
        DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
    };

    #[test]
    fn only_another_members_document_lists_a_device() {
        let mut e = engine();
        let device = e.device().device_key();
        let other = SigningKey::generate();
        let theirs = sign_document(
            &other,
            &DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("other@home.example").unwrap(),
                display_name: "Other".into(),
                devices: vec![issue_device_certificate(&other, device, "Theirs", 1)],
                revoked: vec![],
                version: 1,
            },
        );
        let update = |document: &Signed| {
            Change::UpdateIdentity(pb::UpdateIdentity {
                document: Some(document.clone()),
            })
        };
        let nickname = Change::SetNickname(pb::SetNickname {
            member: other.public().to_vec(),
            nickname: "\u{2026}".into(),
            sealed_nickname: device.to_vec(),
        });
        // Another member's app may post this member's newer document.
        let own = update(&e.keys().document);
        for (change, listed) in [(nickname, false), (own, false), (update(&theirs), true)] {
            let entry = |n, change| sign_entry(&other, n, Some([0; 32]), T0 / 1000, change);
            e.set_log(vec![
                entry(0, Change::Leave(pb::Leave {})),
                entry(1, change),
            ]);
            assert_eq!(
                e.groups.contested_since(&GroupsView::new(&e), 0),
                listed,
                "{:?}",
                e.log()[1]
            );
        }
    }

    #[test]
    fn a_rotation_that_only_disputed_an_identity_makes_nobody_else_this_member() {
        let mut e = engine();
        let (me, device) = (e.identity(), e.device().device_key());
        let other = SigningKey::generate();
        let theirs = sign_document(
            &other,
            &DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("other@home.example").unwrap(),
                display_name: "Other".into(),
                devices: vec![issue_device_certificate(&other, device, "Theirs", 1)],
                revoked: vec![],
                version: 1,
            },
        );
        // A rotation from the other member's key naming this member's.
        let statement = pb::RotationStatement {
            old_identity_key: other.public().to_vec(),
            new_identity_key: me.to_vec(),
            ..Default::default()
        };
        let rotation = Change::RotateIdentity(pb::RotateIdentity {
            statement: Some(Signed {
                body: statement.encode_to_vec(),
                ..Default::default()
            }),
            ..Default::default()
        });
        let entry = |n, change| sign_entry(&other, n, Some([0; 32]), T0 / 1000, change);
        e.set_log(vec![
            entry(0, rotation),
            entry(
                1,
                Change::UpdateIdentity(pb::UpdateIdentity {
                    document: Some(theirs),
                }),
            ),
        ]);
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(e.keys().document.clone()),
            kind: pb::SpaceKind::Community.into(),
            ..Default::default()
        });
        let mine = SigningKey::from_seed(&e.keys().identity.to_seed());
        let (mut community, _) = Community::found(&sign_entry(&mine, 0, None, 1, found)).unwrap();
        // Applied, the rotation made the other member's document this one's.
        e.set_community(Some(community.clone()));
        assert!(!e.groups.contested_since(&GroupsView::new(&e), 0));
        // Kept only as a dispute, it made nobody this member.
        community.disputed.insert(me, 0);
        e.set_community(Some(community));
        assert!(e.groups.contested_since(&GroupsView::new(&e), 0));
    }

    /// Puts something nothing can be sealed to in place of every key above
    /// the leaves of the groups stored here.
    fn spoil_above_the_leaves(device: &Device) {
        let mut spoiled = 0;
        let mut store = device.export_store();
        for (_, value) in &mut store {
            let text = String::from_utf8_lossy(value).into_owned();
            let mut parts = text.split("\"encryption_key\":");
            let mut out = parts.next().unwrap_or_default().to_owned();
            for part in parts {
                out.push_str("\"encryption_key\":");
                let key = part.find('[').zip(part.find(']'));
                match key {
                    Some((from, to))
                        if part[to..]
                            .trim_start_matches([']', '}'])
                            .starts_with(",\"parent_hash") =>
                    {
                        let len = part[from..to].split(',').count();
                        out.push_str(&part[..=from]);
                        out.push_str(&vec!["255"; len].join(","));
                        out.push_str(&part[to..]);
                        spoiled += 1;
                    }
                    _ => out.push_str(part),
                }
            }
            if out != text {
                *value = out.into_bytes();
            }
        }
        assert!(spoiled > 0);
        device.import_store(store);
    }

    /// `group`, started by `device`, once `them` were added and what one of
    /// them put there keeps `device` from changing it.
    pub(crate) fn nobody_can_change(
        device: &Device,
        mut group: Group,
        them: [&Device; 3],
        readers: &Readers,
    ) -> Group {
        let packages = them.map(|o| (o.device_key(), o.key_package().unwrap()));
        let packages = BTreeMap::from(packages);
        let commit = device
            .reconcile(&mut group, readers, &|d| packages.get(d).cloned(), true)
            .unwrap()
            .unwrap();
        group.merge_own_commit(device).unwrap();
        let hint = moose_e2ee::encryption::commit_head_hint(&commit.commit);
        let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
        let mut groups = them.map(|o| {
            o.join_at(&welcome, &tree, hint, |_| Ok(readers.clone()))
                .unwrap()
        });
        // Each commits once, so that keys of theirs stand above the leaves.
        for (n, own) in them.into_iter().enumerate() {
            let commit = own
                .reconcile(&mut groups[n], readers, &|_| None, true)
                .unwrap()
                .unwrap();
            groups[n].merge_own_commit(own).unwrap();
            let theirs = them.into_iter().zip(&mut groups).enumerate();
            let theirs = theirs.filter(|(other, _)| *other != n).map(|(_, at)| at);
            for (device, group) in theirs.chain([(device, &mut group)]) {
                device
                    .process_commit(group, &commit.commit, |_| Ok(readers.clone()))
                    .unwrap();
            }
        }
        spoil_above_the_leaves(device);
        let (id, carried) = (group.group_id().to_vec(), group.carried());
        let mut group = device.load_group(&id, carried, group.head()).unwrap();
        let made = device.reconcile(&mut group, readers, &|_| None, true);
        assert!(made.is_err());
        group
    }

    /// A community of this member's and three others, each with a device.
    pub(crate) fn four() -> (Read, [Engine; 3]) {
        with_three(Read::owned())
    }

    /// Three others come in, each with a device.
    fn with_three(mut r: Read) -> (Read, [Engine; 3]) {
        let by = r.owner_key();
        let them = [engine(), engine(), engine()];
        for other in &them {
            let who = SigningKey::from_seed(&other.keys().identity.to_seed());
            let invite = pb::CreateInvite {
                code_hash: invite_code_hash(who.public().as_bytes()).to_vec(),
                ..Default::default()
            };
            r.write(&by, Change::CreateInvite(invite), None);
            let join = pb::Join {
                invite_code: who.public().to_vec(),
                identity_document: Some(other.keys().document.clone()),
                ..Default::default()
            };
            r.write(&who, Change::Join(join), None);
        }
        (r, them)
    }

    /// What the engine asks for once the server told it that the group of
    /// `channel` stands where it does here: the devices whose key packages it
    /// claims.
    fn claims_in_step(r: &mut Read, channel: Id) -> Vec<Vec<u8>> {
        r.requests();
        let group = r.e.slots()[&channel].group.as_ref().unwrap();
        let (epoch, head) = (group.epoch(), group.head().unwrap().sequence);
        r.answer(
            |p| matches!(p, Pending::Commits { .. }),
            Reply::Commits(pb::Commits {
                epoch,
                head_sequence: head,
                ..Default::default()
            }),
        );
        let asked = r.requests().into_iter();
        let claims = asked.filter_map(|(_, request)| match request {
            Request::ClaimKeyPackage(c) => Some(c.device_key),
            _ => None,
        });
        claims.collect()
    }

    /// The group of `r`'s channel with `them` in it, held by `r`, and by the
    /// second of them; and what asks `r` to add a device anew.
    pub(crate) fn asked_by_a_reader(
        r: &mut Read,
        them: &[Engine; 3],
    ) -> (Group, impl Fn(PublicKey) -> pb::ToAddAnew + use<>) {
        let channel = r.channel;
        let readers = r.e.current_readers(channel).unwrap();
        let device = &r.e.device();
        let mut group = device.create_group(channel, 0, readers.head).unwrap();
        let packages = them
            .each_ref()
            .map(|o| (o.device().device_key(), o.device().key_package().unwrap()));
        let packages = BTreeMap::from(packages);
        let commit = device
            .reconcile(&mut group, &readers, &|d| packages.get(d).cloned(), true)
            .unwrap()
            .unwrap();
        group.merge_own_commit(device).unwrap();
        let me = device.device_key();
        r.e.slots_mut().entry(channel).or_default().group = Some(group);
        let hint = moose_e2ee::encryption::commit_head_hint(&commit.commit);
        let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
        let theirs = them[1].device();
        let theirs = theirs.join_at(&welcome, &tree, hint, |_| Ok(readers.clone()));
        let head_sequence = readers.head.sequence;
        let ask = move |device: PublicKey| pb::ToAddAnew {
            group: channel,
            device: device.to_vec(),
            head_sequence,
            ranked: vec![me.to_vec()],
        };
        (theirs.unwrap(), ask)
    }

    fn is_claim(p: &Pending) -> bool {
        matches!(p, Pending::Claim { .. })
    }

    fn commits(r: &mut Read) -> usize {
        let asked = r.requests().into_iter();
        asked
            .filter(|(_, request)| matches!(request, Request::SubmitCommit(_)))
            .count()
    }

    /// Servers up to 0.17.2 may order a commit while they put a page together,
    /// which then names a step whose commit it lacks.
    #[test]
    fn a_group_is_kept_where_a_page_lacks_the_newest_commit() {
        let (mut r, them) = four();
        let channel = r.channel;
        let _ = asked_by_a_reader(&mut r, &them);
        let step = |r: &Read| {
            let group = r.e.slots()[&channel].group.as_ref();
            group.map(|g| (g.start(), g.epoch(), g.head().unwrap().sequence))
        };
        let held = step(&r);
        let (start, epoch, head_sequence) = held.unwrap();
        for _ in 0..3 {
            r.e.sync_slot(channel);
            r.e.pump();
            r.answer(
                |p| matches!(p, Pending::Commits { .. }),
                Reply::Commits(pb::Commits {
                    epoch: epoch + 1,
                    head_sequence,
                    start,
                    ..Default::default()
                }),
            );
            assert_eq!(step(&r), held);
        }
    }

    /// Has `r` look at its channel's group, which stands where it does here,
    /// and gives what it asks for then.
    fn looks(r: &mut Read) -> Vec<Request> {
        let channel = r.channel;
        r.e.sync_slot(channel);
        r.e.pump();
        stands(r)
    }

    /// Answers `r` that the group stands where it does here.
    fn stands(r: &mut Read) -> Vec<Request> {
        let group = r.e.slots()[&r.channel].group.as_ref().unwrap();
        let page = pb::Commits {
            epoch: group.epoch(),
            head_sequence: group.head().unwrap().sequence,
            ..Default::default()
        };
        r.requests();
        r.answer(
            |p| matches!(p, Pending::Commits { .. }),
            Reply::Commits(page),
        );
        r.requests().into_iter().map(|(_, asked)| asked).collect()
    }

    /// The newest entry comes with the server naming `r`'s device first.
    fn is_first(r: &mut Read) -> u64 {
        let head = r.e.current_readers(r.channel).unwrap().head.sequence;
        let me = r.e.device().device_key();
        r.e.slots_mut().get_mut(&r.channel).unwrap().ranked = Some((head, vec![me]));
        head
    }

    fn claimed(asked: &[Request]) -> Vec<u64> {
        let claims = asked.iter().filter_map(|asked| match asked {
            Request::ClaimCommit(c) => Some(c.head_sequence),
            _ => None,
        });
        claims.collect()
    }

    fn changed(asked: &[Request]) -> usize {
        let changes = |asked: &&Request| matches!(asked, Request::SubmitCommit(_));
        asked.iter().filter(changes).count()
    }

    fn overtaken(r: &mut Read) {
        let refused = pb::Error {
            code: ErrorCode::StaleHead.into(),
            ..Default::default()
        };
        r.answer(
            |p| matches!(p, Pending::Lease { .. }),
            Reply::Error(refused),
        );
    }

    #[test]
    fn a_claim_that_newer_entries_overtook_keeps_nobody_out() {
        let (mut r, them) = four();
        let _ = asked_by_a_reader(&mut r, &them);
        r.admit(&SigningKey::generate());
        let head = is_first(&mut r);
        assert_eq!(claimed(&looks(&mut r)), [head]);
        overtaken(&mut r);
        let asked = stands(&mut r);
        assert_eq!((claimed(&asked), changed(&asked)), (vec![], 1));
    }

    /// Nobody hears that the other's change was refused, which ends its claim.
    #[test]
    fn a_claim_that_another_holds_is_tried_for_again_within_seconds() {
        let (mut r, them) = four();
        let _ = asked_by_a_reader(&mut r, &them);
        r.admit(&SigningKey::generate());
        let head = is_first(&mut r);
        assert_eq!(claimed(&looks(&mut r)), [head]);
        let held = pb::Error {
            code: ErrorCode::AlreadyDone.into(),
            ..Default::default()
        };
        r.answer(|p| matches!(p, Pending::Lease { .. }), Reply::Error(held));
        assert!(claimed(&stands(&mut r)).is_empty());
        r.e.set_time(r.e.now_ms() + 15_000);
        assert_eq!(claimed(&looks(&mut r)), [head]);
    }

    #[test]
    fn a_claim_goes_for_what_comes_until_a_change_is_made() {
        let (mut r, them) = four();
        let _ = asked_by_a_reader(&mut r, &them);
        r.admit(&SigningKey::generate());
        let head = is_first(&mut r);
        assert_eq!(claimed(&looks(&mut r)), [head]);
        r.admit(&SigningKey::generate());
        let lease = Reply::CommitLease(pb::CommitLease::default());
        r.answer(|p| matches!(p, Pending::Lease { .. }), lease);
        let asked = stands(&mut r);
        assert_eq!((claimed(&asked), changed(&asked)), (vec![], 1));
        // The next change is anybody's again.
        r.admit(&SigningKey::generate());
        let head = is_first(&mut r);
        let taken = Reply::CommitAccepted(pb::CommitAccepted::default());
        r.answer(|p| matches!(p, Pending::Commit { .. }), taken);
        assert_eq!(claimed(&stands(&mut r)), [head]);
    }

    /// An entry that comes while the claim is under way takes somebody out:
    /// the one change that follows takes them out as well.
    #[test]
    fn a_change_made_after_its_claim_was_overtaken_leaves_out_whoever_was_removed() {
        let (mut r, them) = four();
        let _ = asked_by_a_reader(&mut r, &them);
        let by = r.owner_key();
        r.admit(&SigningKey::generate());
        let head = is_first(&mut r);
        assert_eq!(claimed(&looks(&mut r)), [head]);
        let kick = pb::Kick {
            member: them[0].identity().to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::Kick(kick), None);
        overtaken(&mut r);
        stands(&mut r);
        let taken = Reply::CommitAccepted(pb::CommitAccepted::default());
        r.answer(|p| matches!(p, Pending::Commit { .. }), taken);
        let group = r.e.slots()[&r.channel].group.as_ref().unwrap();
        let held: Vec<PublicKey> = group.members().into_iter().map(|(_, d)| d).collect();
        assert_eq!(group.head().unwrap().sequence, head + 1);
        let holds = |n: usize| held.contains(&them[n].device().device_key());
        assert_eq!([holds(0), holds(1), holds(2)], [false, true, true]);
    }

    #[test]
    fn a_device_shut_out_while_its_claim_was_under_way_changes_nothing() {
        for removed in [false, true] {
            let (mut r, them) = with_three(Read::joined());
            let (channel, by) = (r.channel, r.owner_key());
            let _ = asked_by_a_reader(&mut r, &them);
            r.admit(&SigningKey::generate());
            let head = is_first(&mut r);
            assert_eq!(claimed(&looks(&mut r)), [head]);
            let shut_out = if removed {
                Change::Kick(pb::Kick {
                    member: r.e.identity().to_vec(),
                    ..Default::default()
                })
            } else {
                use pb::set_overwrite::{Subject, Target};
                Change::SetOverwrite(pb::SetOverwrite {
                    target: Some(Target::Channel(channel)),
                    subject: Some(Subject::Role(moose_core::community::EVERYONE)),
                    allow: 0,
                    deny: Permissions::VIEW_CHANNEL.0,
                })
            };
            r.write(&by, shut_out, None);
            overtaken(&mut r);
            r.e.sync_slot(channel);
            r.e.pump();
            let asked: Vec<Request> = r.requests().into_iter().map(|(_, asked)| asked).collect();
            let commits = |asked: &Request| matches!(asked, Request::GetCommits(_));
            assert!(!asked.iter().any(commits), "{removed}");
            assert_eq!((claimed(&asked), changed(&asked)), (vec![], 0));
        }
    }

    #[test]
    fn a_change_without_a_welcome_is_asked_about_once_a_connection() {
        let mut r = Read::owned();
        let channel = r.channel;
        let changes = |epochs: std::ops::Range<u64>| {
            let one = |epoch| Candidate {
                epoch,
                group: vec![1],
                head: None,
                sent_by: None,
                logged: 0,
            };
            epochs.map(one).collect::<Vec<_>>()
        };
        let asked = |r: &mut Read, epochs| {
            r.e.try_welcomes(channel, changes(epochs));
            r.e.pump();
            let mut asked = vec![];
            loop {
                let next = r.requests().into_iter().find_map(|(_, asked)| match asked {
                    Request::GetWelcome(w) => Some(w.epoch),
                    _ => None,
                });
                let Some(epoch) = next else { return asked };
                asked.push(epoch);
                let none = pb::Error {
                    code: ErrorCode::NotFound.into(),
                    ..Default::default()
                };
                r.answer(|p| matches!(p, Pending::Welcome { .. }), Reply::Error(none));
            }
        };
        assert_eq!(asked(&mut r, 1..4), [3, 2, 1]);
        assert_eq!(asked(&mut r, 1..6), [5, 4]);
        r.e.slots_mut()
            .get_mut(&channel)
            .unwrap()
            .no_welcome
            .clear();
        assert_eq!(asked(&mut r, 1..3), [2, 1]);
    }

    /// The entry a welcome names may never come: whoever made it may have
    /// made up the entry as well.
    #[test]
    fn a_welcome_that_came_before_its_entry_is_asked_for_once_until_the_log_goes_on() {
        let (mut r, them) = with_three(Read::joined());
        let channel = r.channel;
        let mut readers = r.e.current_readers(channel).unwrap();
        readers.head.sequence += 2;
        readers.head.hash = [7; 32];
        let device = them[0].device();
        let mut group = device.create_group(channel, 0, readers.head).unwrap();
        let package = r.e.device().key_package().unwrap();
        let mine = r.e.device().device_key();
        let packages = |d: &PublicKey| (*d == mine).then(|| package.clone());
        let commit = device
            .reconcile(&mut group, &readers, &packages, true)
            .unwrap()
            .unwrap();
        let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
        let change = pb::GroupCommit {
            channel,
            commit: commit.commit,
            head_sequence: readers.head.sequence,
            has_welcome: true,
            ..Default::default()
        };
        let asks = |r: &mut Read| {
            r.requests();
            let found = Candidate::among(std::slice::from_ref(&change));
            r.e.try_welcomes(channel, found);
            r.e.pump();
            let mut asked = r.requests().into_iter();
            let asked = asked.any(|(_, asked)| matches!(asked, Request::GetWelcome(_)));
            if asked {
                let (welcome, tree) = (welcome.clone(), tree.clone());
                r.answer(
                    |p| matches!(p, Pending::Welcome { .. }),
                    Reply::Welcome(pb::Welcome { welcome, tree }),
                );
            }
            asked
        };
        let looks = |r: &Read| {
            let mut asked = r.e.inflight_requests().values();
            asked.any(|(p, _)| matches!(p, Pending::Commits { .. }))
        };
        assert!(asks(&mut r));
        for _ in 0..3 {
            assert!(!asks(&mut r));
        }
        let by = r.owner_key();
        for came in [false, true] {
            let invite = pb::CreateInvite {
                code_hash: invite_code_hash(&[u8::from(came)]).to_vec(),
                ..Default::default()
            };
            r.write(&by, Change::CreateInvite(invite), None);
            r.e.after_entry(vec![]);
            r.e.pump();
            // By itself only for the entry the server knows it by.
            assert_eq!(looks(&r), came);
            assert!(asks(&mut r));
            assert!(!asks(&mut r));
        }
        // Another entry stands where it names one, and it is left at that.
        r.e.clear_inflight_requests();
        r.e.after_entry(vec![]);
        assert!(!looks(&r));
    }

    /// No event comes between them, only the server's answers.
    #[test]
    fn changes_that_get_somewhere_follow_each_other_at_once() {
        let taken = |r: &mut Read| {
            r.answer(
                |p| matches!(p, Pending::Commit { .. }),
                Reply::CommitAccepted(pb::CommitAccepted::default()),
            );
        };
        let (mut r, them) = four();
        let channel = r.channel;
        let _ = asked_by_a_reader(&mut r, &them);
        for n in 0..30 {
            r.e.set_time(r.e.now_ms() + 1_000);
            r.admit(&SigningKey::generate());
            let head = r.e.current_readers(channel).unwrap().head.sequence;
            r.e.slots_mut().get_mut(&channel).unwrap().lease = Some(head);
            r.e.sync_slot(channel);
            r.e.pump();
            r.requests();
            let group = r.e.slots()[&channel].group.as_ref().unwrap();
            let (epoch, head_sequence) = (group.epoch(), group.head().unwrap().sequence);
            r.answer(
                |p| matches!(p, Pending::Commits { .. }),
                Reply::Commits(pb::Commits {
                    epoch,
                    head_sequence,
                    ..Default::default()
                }),
            );
            assert_eq!(commits(&mut r), 1, "{n}");
            taken(&mut r);
        }
        // Each is taken, and the group is where it was.
        let mut went = 0;
        for _ in 0..30 {
            r.e.set_time(r.e.now_ms() + 1_000);
            let change = pb::SubmitCommit {
                channel,
                ..Default::default()
            };
            let pending = Pending::Commit { slot: channel };
            r.e.request(pending, Request::SubmitCommit(change));
            r.e.pump();
            if commits(&mut r) == 0 {
                break;
            }
            went += 1;
            taken(&mut r);
        }
        assert!((1..=11).contains(&went), "{went}");
    }

    #[test]
    fn a_device_that_asks_to_be_added_anew_is_at_most_once_an_hour() {
        for last_resort in [false, true] {
            let (mut r, them) = four();
            let channel = r.channel;
            let (_, ask) = asked_by_a_reader(&mut r, &them);
            let asker = them[0].device();
            let key = asker.device_key();
            let always = asker.last_resort_key_package().unwrap();
            let epoch = |r: &Read| r.e.slots()[&channel].group.as_ref().unwrap().epoch();

            // One that reads nothing there isn't.
            r.e.asked_to_add_anew(&ask(engine().device().device_key()));
            r.e.pump();
            assert!(r.requests().is_empty());

            // Without a key package that can be used it isn't taken out
            // either, nor asked for another at once.
            let first = epoch(&r);
            let none = Reply::Error(pb::Error {
                code: ErrorCode::NotFound.into(),
                ..Default::default()
            });
            let package = vec![7; 100];
            let damaged = Reply::KeyPackage(pb::KeyPackage { package });
            for unusable in [none, damaged] {
                r.e.set_time(r.e.now_ms() + HOUR_MS);
                r.e.asked_to_add_anew(&ask(key));
                r.e.pump();
                assert_eq!(claims_in_step(&mut r, channel), [key.to_vec()]);
                r.answer(is_claim, unusable);
                assert_eq!(commits(&mut r), 0);
                r.e.sync_slot(channel);
                r.e.pump();
                assert!(claims_in_step(&mut r, channel).is_empty());
            }
            assert_eq!(epoch(&r), first);

            for (hours, added) in [(1, true), (0, false), (1, true)] {
                let before = epoch(&r);
                r.e.set_time(r.e.now_ms() + hours * HOUR_MS);
                r.e.asked_to_add_anew(&ask(key));
                r.e.pump();
                if !added {
                    assert!(r.requests().is_empty(), "in step, and nothing to do");
                    continue;
                }
                assert_eq!(claims_in_step(&mut r, channel), [key.to_vec()]);
                let package = match last_resort {
                    true => always.clone(),
                    false => asker.key_package().unwrap(),
                };
                r.answer(is_claim, Reply::KeyPackage(pb::KeyPackage { package }));
                assert_eq!(commits(&mut r), 1);
                r.answer(
                    |p| matches!(p, Pending::Commit { .. }),
                    Reply::CommitAccepted(pb::CommitAccepted::default()),
                );
                assert_eq!(epoch(&r), before + 1);
                assert!(claims_in_step(&mut r, channel).is_empty());
            }
        }
    }

    #[test]
    fn a_device_somebody_else_added_anew_is_not_added_once_more() {
        let (mut r, them) = four();
        let channel = r.channel;
        let readers = r.e.current_readers(channel).unwrap();
        let (mut theirs, ask) = asked_by_a_reader(&mut r, &them);
        let asker = them[0].device().device_key();
        let package = them[0].device().last_resort_key_package().unwrap();
        // Their package stood there before, so the leaf stays the same.
        for asked in [false, true] {
            if asked {
                r.e.asked_to_add_anew(&ask(asker));
            } else {
                r.e.sync_slot(channel);
            }
            r.e.pump();
            r.requests();
            let renew = moose_e2ee::encryption::Renew {
                if_added: [asker].into(),
                ..Default::default()
            };
            let (own, epoch) = (them[1].device(), theirs.epoch());
            let packages = |_: &PublicKey| Some(package.clone());
            let commit = own
                .reconcile_renewing(&mut theirs, &readers, &renew, &packages, false)
                .unwrap()
                .unwrap();
            theirs.merge_own_commit(own).unwrap();
            let commit = pb::GroupCommit {
                epoch,
                commit: commit.commit,
                head_sequence: readers.head.sequence,
                has_welcome: true,
                ..Default::default()
            };
            r.answer(
                |p| matches!(p, Pending::Commits { .. }),
                Reply::Commits(pb::Commits {
                    epoch: epoch + 1,
                    head_sequence: readers.head.sequence,
                    commits: vec![commit],
                    ..Default::default()
                }),
            );
            let group = r.e.slots()[&channel].group.as_ref().unwrap();
            assert_eq!(group.epoch(), epoch + 1);
            let claims =
                |(_, request): &(u64, Request)| matches!(request, Request::ClaimKeyPackage(_));
            assert!(!r.requests().iter().any(claims), "{asked}");
        }
    }

    /// As an app from before [`pb::ToAddAnew`] reads that.
    #[test]
    fn an_event_that_this_app_does_not_know_changes_nothing() {
        let (mut r, _) = four();
        r.requests();
        r.e.take();
        // Event { 999: "" } in a ServerFrame.
        let (event, now) = ([0x1a, 3, 0xba, 0x3e, 0], r.e.now_ms());
        let frame = pb::ServerFrame::decode(event.as_slice()).unwrap();
        let unknown = moose_proto::v1::server_frame::Frame::Event(pb::Event { event: None });
        assert_eq!(frame.frame, Some(unknown));
        r.e.receive(&event, now).unwrap();
        assert!(r.requests().is_empty());
        assert!(r.e.take().1.is_empty());
    }

    #[test]
    fn a_group_spoiled_again_and_again_is_replaced_within_seconds() {
        {
            let waits = &ROUND_WAITS_MS[..];
            assert_eq!(waits.last(), Some(&2_000));
            let (mut rounds, mut now) = (Rounds::default(), T0);
            for n in 0..8 {
                let from = rounds.begin(now, waits, 7);
                assert_eq!(from - now, waits[n.min(waits.len() - 1)] + 7);
                // Looked at again meanwhile, it is the same round.
                assert_eq!(rounds.begin(now + 1, waits, 7), from);
                now = from;
                rounds.over(now);
            }
            // One that others replaced counts too, and an hour ends it.
            let mut rounds = Rounds::default();
            rounds.over(now);
            rounds.over(now);
            assert_eq!(rounds.begin(now, waits, 0) - now, waits[2]);
            rounds.over(now);
            assert_eq!(rounds.begin(now + HOUR_MS, waits, 0) - now, HOUR_MS);
        }
    }

    #[test]
    fn a_turn_to_replace_a_group_comes_sooner_once_there_is_something_to_send() {
        let (mut rounds, waits) = (Rounds::default(), &ROUND_WAITS_MS);
        assert_eq!(rounds.begin(T0, waits, 9_000), T0 + 9_000);
        assert_eq!(rounds.begin(T0 + 100, waits, 400), T0 + 500);
        assert_eq!(rounds.begin(T0 + 300, waits, 9_000), T0 + 500);
    }

    #[test]
    fn one_after_the_other_starts_a_group_those_who_write_first_and_those_online_next() {
        let (mut r, them) = four();
        let slot = r.channel;
        let turn = |e: &Engine, at| e.groups.start_turn(&GroupsView::new(e), slot, at);
        let mut engines = vec![];
        for other in them {
            let mut o = r.beside(other).e;
            o.set_assignment(Assignment::new(GroupMode::PerChannel));
            for entry in r.e.log() {
                o.take_entry(entry);
            }
            engines.push(o);
        }
        let people: Vec<_> = engines.iter().map(Engine::identity).collect();
        // With everyone online each has another turn, and another person the
        // first each time.
        let mut firsts = BTreeSet::new();
        for at in 1..40 {
            let turns = engines.iter().chain([&r.e]).map(|e| turn(e, at));
            let turns: Vec<u64> = turns.collect();
            let apart: BTreeSet<_> = turns
                .iter()
                .map(|t| (t - SENDERS_TURN_MS) / START_TURN_MS)
                .collect();
            assert_eq!(apart, (0..4).collect(), "{turns:?}");
            firsts.insert(turns.iter().position(|t| *t == SENDERS_TURN_MS));
        }
        assert_eq!(firsts.len(), 4);
        // Nobody waits for someone who isn't there.
        r.e.set_presence_known(true);
        r.e.set_online([people[0]].into_iter().collect());
        assert!((1..40).all(|at| turn(&r.e, at) <= SENDERS_TURN_MS + START_TURN_MS));
        assert!((1..40).any(|at| turn(&r.e, at) == SENDERS_TURN_MS + START_TURN_MS));
        r.e.send_text(slot, "hello", r.e.now_ms());
        assert!((1..40).all(|at| turn(&r.e, at) < SENDERS_TURN_MS));
    }

    #[test]
    fn a_device_let_in_by_a_commit_past_the_page_finds_it() {
        let (mut r, _) = four();
        let channel = r.channel;
        r.e.slots_mut().entry(channel).or_default().group = None;
        r.e.sync_slot(channel);
        r.e.pump();
        let mut page = |commits: Vec<pb::GroupCommit>| {
            r.requests();
            r.answer(
                |p| matches!(p, Pending::Commits { .. }),
                Reply::Commits(pb::Commits {
                    epoch: 9,
                    start: 6,
                    commits,
                    ..Default::default()
                }),
            );
            r.e.pump();
            let asked = r.requests().into_iter().filter_map(|(_, q)| match q {
                Request::GetCommits(g) => Some((g.from_epoch, "commits")),
                Request::GetWelcome(w) => Some((w.epoch, "welcome")),
                _ => None,
            });
            asked.collect::<Vec<_>>()
        };
        let commit = |epoch: u64, start: u64, has_welcome: bool| {
            let mut commit = vec![0, 1, 0, 2, 16];
            commit.extend(moose_e2ee::encryption::group_id(channel, start));
            commit.extend((epoch - start).to_be_bytes());
            commit.extend([3, 0, 0, 0]);
            pb::GroupCommit {
                epoch,
                commit,
                has_welcome,
                ..Default::default()
            }
        };
        assert_eq!(page(vec![commit(0, 0, true)]), [(6, "commits")]);
        assert_eq!(page(vec![commit(6, 6, true)]), [(7, "commits")]);
        assert_eq!(page(vec![commit(7, 6, false)]), [(8, "commits")]);
        assert_eq!(page(vec![commit(8, 6, true)]), [(8, "welcome")]);
    }

    /// Packages the server has held for long, and that last.
    const LONG: Option<(u64, u64)> = Some((0, u64::MAX));

    /// How often the person was told that a group broke.
    fn told_broken(e: &Engine) -> Vec<usize> {
        let told = e.events().iter().filter_map(|e| match e {
            Event::Broken { times, .. } => Some(*times),
            _ => None,
        });
        told.collect()
    }

    /// The app is closed and opened again.
    fn reopened(r: &mut Read) {
        let mut state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        let (noted, stays) = (
            std::mem::take(&mut state.groups_noted),
            std::mem::take(&mut state.channel_stays),
        );
        for s in r.e.slots_mut().values_mut() {
            (s.outside, s.alone_with) = Default::default();
        }
        for ch in r.e.groups.channels.values_mut() {
            ch.groups.stays = Default::default();
        }
        r.e.restore_noted(&noted);
        r.e.restore_stays(&stays);
        assert_eq!(r.e.noted_saved(), noted);
        // A group held is a stay too where none was saved.
        let again = r.e.stays_saved();
        assert!(stays.iter().all(|s| again.contains(s)));
    }

    /// What this device notes of two groups in place of its own that have no
    /// place for it, or that began since the server `lost` its own: how many,
    /// and whether it complains of who started them.
    fn left_out_twice(lost: bool, set: impl Fn(&mut Engine)) -> (usize, bool) {
        let (mut r, them) = four();
        let (channel, by) = (r.channel, them[0].identity());
        r.e.set_packages_dated(LONG);
        r.e.hear_server_clock(r.e.now(), r.e.now());
        set(&mut r.e);
        r.e.events_mut().clear();
        for epoch in [5, 9] {
            let head = r.e.current_readers(channel).unwrap().head;
            let group = r.e.device().create_group(channel, epoch - 1, head).unwrap();
            let slot = r.e.slots_mut().entry(channel).or_default();
            (slot.group, slot.busy) = (Some(group), true);
            let mut commit = vec![0, 1, 0, 2, 16];
            commit.extend(moose_e2ee::encryption::group_id(channel, epoch));
            commit.extend(0u64.to_be_bytes());
            commit.extend([3, 0, 0, 0]);
            let page = pb::Commits {
                commits: vec![pb::GroupCommit {
                    epoch,
                    commit,
                    head_sequence: head.sequence,
                    has_welcome: true,
                    sent_by: by.to_vec(),
                    ..Default::default()
                }],
                epoch: epoch + 1,
                start: epoch,
                ..Default::default()
            };
            if lost {
                r.e.let_go_of_lost(channel, &page).unwrap();
            } else {
                r.e.group_replaced(channel, &page.commits[0], &page)
                    .unwrap();
            }
            r.e.pump();
            r.requests();
            r.answer(
                |p| matches!(p, Pending::Welcome { .. }),
                Reply::Error(pb::Error {
                    code: pb::ErrorCode::NotFound.into(),
                    ..Default::default()
                }),
            );
        }
        let s = &r.e.slots()[&channel];
        let noted = s.outside.breaks().len();
        assert_eq!(told_broken(&r.e).len(), noted / 2);
        (noted, s.unreadable_at.is_some())
    }

    #[test]
    fn every_group_without_a_device_is_noted_and_complained_of_if_it_could_have_been_added() {
        assert_eq!(left_out_twice(false, |_| {}), (2, true));
        // A page that lacks commits looks like a server that lost some.
        assert_eq!(left_out_twice(true, |_| {}).0, 0);
        // None are known to be there.
        let unknown = left_out_twice(false, |e| e.set_packages_dated(None));
        assert_eq!(unknown, (2, false));
        // They are of today, so that an app with a slow clock can't add them,
        // or run out soon, or were made while this device's clock was fast.
        let day = 24 * 60 * 60;
        for (from, until, sure) in [
            (-day, 90 * day, true),
            (-day + 60, 90 * day, false),
            (-60 * day, 24 * day, false),
            (60 * day, 150 * day, false),
        ] {
            let dated = |e: &mut Engine| {
                let at = |days| e.now().saturating_add_signed(days);
                e.set_packages_dated(Some((at(from), at(until))));
            };
            assert_eq!(left_out_twice(false, dated), (2, sure), "{from}");
        }
        // Its clock is off, so its packages may be dated wrongly.
        for off in [-400_i64, 400] {
            let clock = |e: &mut Engine| {
                let server = e.now().saturating_add_signed(off);
                e.hear_server_clock(server, e.now());
            };
            assert_eq!(left_out_twice(false, clock), (2, false));
        }
    }

    /// Tells `r` twice of a change by the first of `them` that can't be read,
    /// and of a group by the second after it that leaves this device out;
    /// `then` after each.
    fn broken_and_left_out(
        r: &mut Read,
        them: &[Engine; 3],
        refused: bool,
        mut then: impl FnMut(&mut Read),
    ) {
        let channel = r.channel;
        let keys = [them[0].identity(), them[1].identity()];
        for epoch in [5, 9] {
            let head = r.e.current_readers(channel).unwrap().head;
            let group = r.e.device().create_group(channel, epoch - 1, head).unwrap();
            let slot = r.e.slots_mut().entry(channel).or_default();
            (slot.group, slot.busy) = (Some(group), true);
            // As on another connection: the same numbers come again a day on.
            slot.no_welcome.clear();
            let commit = |at: u64, start: u64, by: PublicKey| {
                let mut commit = vec![0, 1, 0, 2, 16];
                commit.extend(moose_e2ee::encryption::group_id(channel, start));
                commit.extend((at - start).to_be_bytes());
                commit.extend([3, 0, 0, 0]);
                pb::GroupCommit {
                    epoch: at,
                    commit,
                    head_sequence: head.sequence,
                    has_welcome: at == start,
                    sent_by: by.to_vec(),
                    ..Default::default()
                }
            };
            let page = pb::Commits {
                commits: vec![
                    commit(epoch, epoch - 1, keys[0]),
                    commit(epoch + 1, epoch + 1, keys[1]),
                ],
                epoch: epoch + 2,
                start: epoch + 1,
                ..Default::default()
            };
            if refused {
                r.e.note_broken(channel, Some(keys[0]), head.sequence, epoch, true);
            }
            r.e.group_replaced(channel, &page.commits[0], &page)
                .unwrap();
            r.e.pump();
            r.requests();
            r.answer(
                |p| matches!(p, Pending::Welcome { .. }),
                Reply::Error(pb::Error {
                    code: pb::ErrorCode::NotFound.into(),
                    ..Default::default()
                }),
            );
            then(r);
        }
    }

    /// Also where the app was closed before, between and after, and a member
    /// has another key since.
    #[test]
    fn each_break_is_noted_and_kept_for_a_day() {
        for reopens in [false, true] {
            let (mut r, them) = four();
            let new = SigningKey::generate().public();
            let old = them[0].identity();
            let mut told = vec![];
            broken_and_left_out(&mut r, &them, true, |r| {
                told.extend(told_broken(&r.e));
                r.e.events_mut().clear();
                if reopens {
                    reopened(r);
                }
                r.e.renamed(old, new);
            });
            // Each time is two: a change, and a group.
            assert_eq!(told, [2, 4]);
            r.e.advance_now_ms(DAY_MS);
            broken_and_left_out(&mut r, &them, false, |_| {});
            assert_eq!(
                r.e.slots()[&r.channel].outside.breaks().len(),
                2,
                "a day on"
            );
        }
    }

    /// Until somebody else is heard, also once the app was opened again.
    #[test]
    fn whoever_may_stand_alone_complains_of_nobody() {
        let (mut r, them) = four();
        let [by, other] = [0, 1].map(|n| them[n].identity());
        let head = r.e.current_readers(r.channel).unwrap().head;
        let group = r.e.device().create_group(r.channel, 4, head).unwrap();
        let slot = r.e.slots_mut().entry(r.channel).or_default();
        let start = group.start();
        slot.alone_with = Some(AloneWith {
            start,
            by: Some(by),
        });
        slot.group = Some(group);
        for (n, heard) in [by, other].into_iter().enumerate() {
            r.e.heard_beside(r.channel, heard);
            reopened(&mut r);
            r.e.note_broken(r.channel, None, 0, 5 + n as u64, true);
            let noted = r.e.slots()[&r.channel].unreadable_at;
            assert_eq!(noted, (n == 1).then_some(6));
        }
    }

    /// The app was closed and opened again in between.
    #[test]
    fn breaks_noted_while_the_clock_was_fast_are_not_of_today() {
        let (mut r, them) = four();
        broken_and_left_out(&mut r, &them, true, |_| {});
        let by = them[0].identity();
        let days = 60 * DAY_MS;
        let fast = |r: &mut Read| {
            let now = r.e.now_ms();
            let out = &mut r.e.slots_mut().get_mut(&r.channel).unwrap().outside;
            out.broken.iter_mut().for_each(|b| b.at += days);
            out.taken = vec![(by, now + days, 1), (by, now + days, 2)];
        };
        fast(&mut r);
        reopened(&mut r);
        r.e.events_mut().clear();
        r.e.note_broken(r.channel, None, 0, 20, true);
        r.e.note_meddling(r.channel, by, r.log().head_sequence, 20);
        let out = &r.e.slots()[&r.channel].outside;
        assert_eq!((out.broken.len(), out.taken.len()), (1, 1));
        assert_eq!(told_broken(&r.e), [0; 0]);
        assert_eq!(out.untold, None);
    }

    /// Whether or not what it last had of a device was of any use.
    #[test]
    fn whoever_starts_a_group_asks_for_every_devices_packages() {
        let (mut r, them) = four();
        let (channel, now) = (r.channel, r.e.now_ms());
        let [unusable, had_none, had_none_long_ago] =
            them.each_ref().map(|o| o.device().device_key());
        for (device, at, none) in [
            (unusable, now, false),
            (had_none, now, true),
            (had_none_long_ago, now - HAD_NONE_MS, true),
        ] {
            let found = Unclaimable { at, times: 9, none };
            r.e.unclaimable_mut().insert(device, found);
        }
        for (at, unordered, asked) in [
            (4, true, vec![unusable, had_none_long_ago]),
            (8, false, vec![]),
        ] {
            let head = r.e.current_readers(channel).unwrap().head;
            let group = r.e.device().create_group(channel, at, head).unwrap();
            let slot = r.e.slots_mut().entry(channel).or_default();
            (slot.group, slot.unordered, slot.busy) = (Some(group), unordered, true);
            slot.claims.clear();
            r.e.follow_log(channel).unwrap();
            let claims: BTreeSet<_> = r.e.slots()[&channel].claims.keys().copied().collect();
            assert_eq!(claims, asked.into_iter().collect());
        }
    }

    /// The server says its time as a device connects.
    #[test]
    fn a_device_whose_clock_was_set_asks_for_the_time_and_then_tells() {
        let (mut r, them) = four();
        let real = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let real = real.unwrap().as_millis() as u64;
        r.e.set_time(real);
        let channel = r.channel;
        r.e.hear_server_clock(r.e.now(), r.e.now());
        r.e.server_clock_mut().ahead = None;
        let readers = r.e.current_readers(channel).unwrap();
        for (n, wait) in [
            CLOCK_UNHEARD_WAIT_MS,
            CLOCK_UNHEARD_WAIT_MS,
            WRONG_CLOCK_WAIT_MS,
        ]
        .into_iter()
        .enumerate()
        {
            r.e.events_mut().clear();
            let device = &r.e.device();
            let [old, new] = [0, 4]
                .map(|at| 8 * n as u64 + at)
                .map(|at| device.create_group(channel, at, readers.head));
            let made = r.e.now() + 86_400;
            let slot = r.e.slots_mut().entry(channel).or_default();
            (slot.previous, slot.group) = (Some(old.unwrap()), Some(new.unwrap()));
            (slot.unordered, slot.busy) = (true, true);
            for other in &them {
                let package = other.device().key_package_dated(made, made + 90 * 86_400);
                slot.claims
                    .insert(other.device().device_key(), Some(package));
            }
            r.e.commit(channel, &readers).unwrap();
            let asks = r.e.events().iter().any(|e| matches!(e, Event::TimeUnheard));
            let tells =
                r.e.events()
                    .iter()
                    .any(|e| matches!(e, Event::Failed { .. }));
            assert_eq!((asks, tells), (n == 0, n == 1), "{n}");
            let at = r.e.slots()[&channel].held_until();
            assert_eq!(at - r.e.now_ms(), wait);
        }
    }

    /// The change it was for is on its way, or gone.
    #[test]
    fn a_package_that_comes_late_makes_no_second_change() {
        let (mut r, them) = four();
        let channel = r.channel;
        let head = r.e.current_readers(channel).unwrap().head;
        let group = r.e.device().create_group(channel, 4, head).unwrap();
        let slot = r.e.slots_mut().entry(channel).or_default();
        (slot.group, slot.unordered, slot.busy) = (Some(group), true, true);
        let device = them[0].device().device_key();
        r.e.claimed(channel, device, vec![1]).unwrap();
        r.e.pump();
        assert_eq!(commits(&mut r), 0);
    }

    /// One put back to an older copy finds others there.
    #[test]
    fn packages_a_device_holds_no_secrets_of_are_not_ones_it_can_be_added_by() {
        let (mut r, _) = four();
        let of = |e: &Engine| {
            let package = e.device().last_resort_key_package().unwrap();
            moose_e2ee::encryption::key_package_ref(&package).unwrap()
        };
        // Packages are dated by the real time.
        let real = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let real = real.unwrap().as_millis() as u64;
        r.e.set_time(real);
        let lost = of(&engine());
        let held = of(&r.e);
        for (reference, known) in [(held, true), (lost, false)] {
            r.e.set_published(false);
            r.e.set_packages_dated(None);
            r.e.set_packages_held((reference, 50));
            r.e.publish_once_listed();
            assert_eq!(r.e.packages_dated().is_some(), known);
        }
    }

    #[test]
    fn dates_of_a_package_count_against_whoever_added_it_by_both_clocks_only() {
        let (mut r, _) = four();
        let now = r.e.now();
        let their = |e: &Engine, error| e.is_their_doing(&error);
        let (early, late) = (
            |from| EncryptionError::NotValidYet(from),
            |until| EncryptionError::RanOut(until),
        );
        // Not before the server said what time it is.
        assert!(!their(&r.e, early(now + 60)));
        r.e.hear_server_clock(now, now);
        assert!(their(&r.e, early(now + 60)) && their(&r.e, late(now - 60)));
        assert!(their(&r.e, EncryptionError::Malformed));
        // Two minutes slow, and two minutes fast.
        r.e.hear_server_clock(now + 120, now);
        assert!(!their(&r.e, early(now + 60)));
        r.e.hear_server_clock(now - 120, now);
        assert!(!their(&r.e, late(now - 60)));
        // Over an hour slow.
        r.e.hear_server_clock(now + 4_300, now);
        assert!(!their(&r.e, early(now + 60)) && !their(&r.e, early(now + 9_000)));
    }

    /// Of whoever adds what the server handed out, by a clock right or not,
    /// nobody complains whose clock is a little off, however late the server's
    /// time came; of whoever adds what no server hands out they do.
    #[test]
    fn no_clock_a_little_off_complains_of_a_package_the_server_handed_out() {
        let (mut r, _) = four();
        let server = r.e.now();
        let margin = moose_e2ee::encryption::CLOCKS_OFF;
        for off in [0i64, 1, 2, 30, 200, 270] {
            for off in [off, -off] {
                for late in [0, 1, 30] {
                    // It heard the time `late` seconds after it was told.
                    r.e.set_now(server.saturating_add_signed(off));
                    r.e.hear_server_clock(server - late, r.e.now());
                    for from in [server - margin, server - margin - 1] {
                        let refused = EncryptionError::NotValidYet(from);
                        assert!(!r.e.is_their_doing(&refused), "{off} {late}");
                        assert!(from <= r.e.now(), "it isn't even refused");
                    }
                    let refused = EncryptionError::NotValidYet(server + 1);
                    assert!(r.e.is_their_doing(&refused), "{off} {late}");
                }
            }
        }
    }

    /// It would be started without those whose packages are new, or seem old.
    #[test]
    fn a_device_whose_clock_is_wrong_leaves_others_out_of_no_group() {
        const DAY: i64 = 86_400;
        // How far the server is ahead, when the others' packages were made by
        // this device's clock, and whether it heard the server since that was
        // set.
        for (ahead, made, heard, starts) in [
            (0, 0, true, true),
            (7_200, 6_600, true, false),
            (-60 * DAY, -61 * DAY, true, false),
            (-60 * DAY, -61 * DAY, false, false),
            (0, 0, false, true),
            // By the server's clock they are of no use either.
            (0, -61 * DAY, true, true),
        ] {
            let (mut r, them) = four();
            // Packages are dated by the real time.
            let real = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            let real = real.unwrap().as_millis() as u64;
            r.e.set_time(real);
            let channel = r.channel;
            let server = r.e.now().saturating_add_signed(ahead);
            r.e.hear_server_clock(server, r.e.now());
            if !heard {
                r.e.server_clock_mut().ahead = None;
            }
            let readers = r.e.current_readers(channel).unwrap();
            let device = &r.e.device();
            let [old, new] = [0, 4].map(|at| device.create_group(channel, at, readers.head));
            let made = r.e.now().saturating_add_signed(made) - 3_600;
            let slot = r.e.slots_mut().entry(channel).or_default();
            (slot.previous, slot.group) = (Some(old.unwrap()), Some(new.unwrap()));
            (slot.unordered, slot.busy) = (true, true);
            for other in &them {
                let package = other.device().key_package_dated(made, made + 90 * 86_400);
                slot.claims
                    .insert(other.device().device_key(), Some(package));
            }
            r.e.commit(channel, &readers).unwrap();
            r.e.pump();
            let sent = |(_, q): (_, Request)| matches!(q, Request::SubmitCommit(_));
            assert_eq!(r.requests().into_iter().any(sent), starts);
            let slot = &r.e.slots()[&channel];
            assert_eq!(
                slot.group.as_ref().unwrap().start(),
                if starts { 4 } else { 0 }
            );
            assert_eq!(slot.held_until() > r.e.now_ms(), !starts);
        }
    }

    #[test]
    fn a_page_that_lacks_the_newest_commit_is_asked_for_again_before_a_group_is_started() {
        let (mut r, _) = four();
        let channel = r.channel;
        let slot = r.e.slots_mut().entry(channel).or_default();
        (slot.busy, slot.seen) = (true, (4, 5));
        r.e.look_through(channel, true);
        let from = |r: &mut Read| {
            let asked = r.requests().into_iter().find_map(|(_, q)| match q {
                Request::GetCommits(g) => Some(g.from_epoch),
                _ => None,
            });
            r.answer(
                |p| matches!(p, Pending::Commits { .. }),
                Reply::Commits(pb::Commits {
                    epoch: 5,
                    start: 4,
                    ..Default::default()
                }),
            );
            asked
        };
        r.e.pump();
        assert_eq!(from(&mut r), Some(4));
        assert!(!r.e.slots()[&channel].unordered);
        assert_eq!(from(&mut r), Some(4));
        // Gone, not only late.
        assert!(r.e.slots()[&channel].unordered);
    }

    /// One by one they would use up what a large group's change may ask for.
    #[test]
    fn packages_of_many_that_were_refused_are_asked_for_together_again() {
        let (mut r, them) = four();
        let slot = r.channel;
        let devices: Vec<PublicKey> = them.iter().map(|o| o.device().device_key()).collect();
        let s = r.e.slots_mut().entry(slot).or_default();
        s.busy = true;
        s.claims = devices.iter().map(|d| (*d, None)).collect();
        let device_keys = devices.iter().map(|d| d.to_vec()).collect();
        r.e.request(
            Pending::Claims { slot, devices },
            Request::ClaimKeyPackages(pb::ClaimKeyPackages { device_keys }),
        );
        r.e.pump();
        r.requests();
        r.answer(
            |p| matches!(p, Pending::Claims { .. }),
            Reply::Error(pb::Error {
                code: ErrorCode::NotAMember.into(),
                ..Default::default()
            }),
        );
        r.e.pump();
        assert!(r.requests().is_empty());
        let s = &r.e.slots()[&slot];
        assert!(!s.busy && s.claims.is_empty());
        assert_eq!(s.turn_at, Some(r.e.now_ms() + CLAIMS_AGAIN_MS));
    }

    #[test]
    fn a_group_nobody_can_change_any_more_is_replaced() {
        let (mut r, mut them) = four();
        // In the order they are added: with one of the last two gone, what
        // stands above them would be too.
        them.sort_by_key(|o| o.device().device_key());
        let channel = r.channel;
        let readers = r.e.current_readers(channel).unwrap();
        assert_eq!(readers.devices.len(), 4);
        let device = &r.e.device();
        let start = device.create_group(channel, 0, readers.head).unwrap();
        let others = them.each_ref().map(|o| o.device());
        let group = nobody_can_change(device, start, others, &readers);
        let epoch = group.epoch();

        // One of them leaves, which only a new group follows.
        let gone = SigningKey::from_seed(&them[0].keys().identity.to_seed());
        r.write(&gone, Change::Leave(pb::Leave {}), None);
        let now = r.e.now_ms();
        let slot = r.e.slots_mut().entry(channel).or_default();
        (slot.group, slot.busy) = (Some(group), true);
        // The third within the hour waits.
        slot.rounds.over(now);
        slot.rounds.over(now);
        let readers = r.e.current_readers(channel).unwrap();
        r.e.commit(channel, &readers).unwrap();
        r.e.pump();
        assert!(r.requests().is_empty());
        let at = r.e.slots()[&channel].turn_at.unwrap();
        assert!(at >= r.e.now_ms() + ROUND_WAITS_MS[2] + SENDERS_TURN_MS);
        assert!(at <= r.e.now_ms() + 60_000);
        assert!(!r.e.slots()[&channel].unordered);
        r.e.set_time(at);
        r.e.commit(channel, &readers).unwrap();
        r.e.pump();
        let slot = &r.e.slots()[&channel];
        assert!(slot.unordered && slot.previous.is_some());
        let claims = r.requests().into_iter();
        let claims = claims.filter_map(|(_, request)| match request {
            Request::ClaimKeyPackage(c) => Some(c.device_key),
            _ => None,
        });
        let claims: BTreeSet<_> = claims.collect();
        assert_eq!(claims.len(), 2);
        for other in &them[1..] {
            let device = other.device().device_key();
            assert!(claims.contains(&device.to_vec()));
            let package = other.device().key_package().unwrap();
            r.answer(
                |p| matches!(p, Pending::Claim { device: d, .. } if *d == device),
                Reply::KeyPackage(pb::KeyPackage { package }),
            );
        }
        let submitted = r
            .requests()
            .into_iter()
            .find_map(|(_, request)| match request {
                Request::SubmitCommit(c) => Some(c),
                _ => None,
            });
        let submitted = submitted.unwrap();
        let (id, _) = commit_frame(&submitted.commit).unwrap();
        assert_eq!(
            (submitted.epoch, id),
            (
                epoch,
                moose_e2ee::encryption::group_id(channel, epoch).to_vec()
            )
        );
    }
}
