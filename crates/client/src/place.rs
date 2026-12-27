//! This device's place in a channel's group, when the log gives it one and
//! no group holds it: how long it waits to be added before it starts the
//! group again, and how often it may.

use super::*;
use crate::sealed::random_below;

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
/// open one adds this device within seconds ([`crate::OWN_TURN_MS`]), but in
/// 0.10.0 only where the server ranks it, which it doesn't where the member
/// appears offline.
const OWN_WAIT_MS: u64 = 8_000;
const OWN_SPREAD_MS: u64 = 4_000;
/// How long a device is out before the app says what it waits for.
const AWAITS_AFTER_MS: u64 = 3_000;
/// The least time between one start of a slot's group and the next. The
/// last is short on purpose: a member who keeps putting every device out
/// silences the channel for that long each time.
const RESTART_WAITS_MS: [u64; 5] = [0, 5_000, 15_000, 30_000, 60_000];
/// The same for a device put out of a group past [`RESTART_DEVICES`], which
/// is the only one that is.
const RESTART_WAITS_ALONE_MS: [u64; 5] = ROUND_WAITS_LARGE_MS;
/// The same where the server bounds each member's changes.
const RESTART_WAITS_BOUNDED_MS: [u64; 5] = [0, 0, 0, 1_000, 2_000];
/// How many devices such a group has at most ([`Engine::is_bounded`]).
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
const TAKEN_OUT_TOLD: usize = 2;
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
/// replaced, by how often it was lately. A member whose changed app spoils it
/// each time costs everyone a new group, of megabytes in a large one, for a
/// change of a few kilobytes: so in one past [`RESTART_DEVICES`] these grow
/// further. Those who can't go on wait meanwhile; it ends once that member is
/// removed.
pub(crate) const ROUND_WAITS_MS: [u64; 5] = [0, 5_000, 15_000, 30_000, 60_000];
const ROUND_WAITS_LARGE_MS: [u64; 5] = [0, 15_000, 60_000, 180_000, 600_000];
/// The same where the server bounds how many changes one member makes, which
/// then bounds what that costs. Everyone who can't go on is silent meanwhile,
/// so these stay small.
pub(crate) const ROUND_WAITS_BOUNDED_MS: [u64; 4] = [0, 0, 1_000, 2_000];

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
    /// The members `by` list the device as theirs too. Apps hold it for
    /// whoever listed it first, and those of 0.10.0 don't agree on whose it
    /// is. Where it is held for one of `by`, it is let in once they are out.
    /// With `by` empty they are: apps let it in as any other, except those of
    /// 0.10.0, which do once this member has left and joined again.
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
    /// Who the server says started that group, the log this device's stood at,
    /// and the epoch: noted if it lets this device in nowhere.
    pub(crate) started_by: Option<(PublicKey, u64, u64)>,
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
    /// Who the server says sent a change the group was given up for, as
    /// above.
    sent: Vec<(PublicKey, u64, u64)>,
    /// Told once this device is back: by whom, and how often.
    untold: Option<(PublicKey, usize)>,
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
            hash: moose_core::encryption::envelope_hash(&commit.commit),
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
    pub(crate) unread: Option<Unread>,
}

/// Who the server says sent the change that this device gave its group up
/// for: groups given up after further ones of theirs, while this device was
/// away, count as well.
pub(crate) struct Unread {
    pub(crate) by: PublicKey,
    /// The log the group stood at.
    pub(crate) before: u64,
    /// Who sent the last commit looked at.
    last: Vec<u8>,
    /// A new group was seen: the first one is for the change counted already.
    first_seen: bool,
}

impl Unread {
    pub(crate) fn of(by: PublicKey, before: u64) -> Self {
        Self {
            by,
            before,
            last: vec![],
            first_seen: false,
        }
    }

    /// The changes of theirs after which others started further groups.
    pub(crate) fn more<'a>(
        &mut self,
        slot: Id,
        commits: impl Iterator<Item = &'a pb::GroupCommit>,
    ) -> Vec<u64> {
        let mut more = vec![];
        for commit in commits {
            let by = self.by.as_bytes().as_slice();
            if crate::replaces(slot, commit) && commit.sent_by != by {
                let first = !std::mem::replace(&mut self.first_seen, true);
                if !first && self.last == by {
                    more.push(commit.epoch - 1);
                }
            }
            self.last.clone_from(&commit.sent_by);
        }
        more
    }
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
            unread: None,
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

impl Engine {
    /// This device can't go on with the slot's group, which stands at the
    /// server's epoch `at`: it replaces it, once its time came
    /// ([`ROUND_WAITS_MS`]) and its turn ([`Engine::start_turn`]).
    pub(crate) fn replace_in_turn(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        if self.contested() {
            return self.replace_group(slot, at);
        }
        let bounded = self.is_bounded(slot);
        let (waits, turn) = match (bounded, self.devices(slot) > RESTART_DEVICES) {
            // What the server lets this member do is wait enough for a text.
            (true, _) if self.writes(slot) => (&[0][..], self.start_turn(slot, at)),
            (true, _) => (&ROUND_WAITS_BOUNDED_MS[..], self.start_turn(slot, at)),
            (false, true) => (&ROUND_WAITS_LARGE_MS[..], 0),
            (false, false) => (&ROUND_WAITS_MS[..], 0),
        };
        let (now, own) = (self.now_ms, self.restart_waits(slot));
        let s = self.slots.entry(slot).or_default();
        let from = s.rounds.begin(now, waits, turn).max(s.held_until());
        if now < from {
            s.turn_at = Some(from);
            self.idle(slot);
            return Ok(());
        }
        if bounded {
            if let Err(from) = s.restarts.start(now, own) {
                s.turn_at = Some(from);
                self.idle(slot);
                return Ok(());
            }
        } else {
            match self.claim_restart(slot, at) {
                Turn::Now => {}
                Turn::Later => {
                    self.idle(slot);
                    return Ok(());
                }
                Turn::Claiming => return Ok(()),
            }
            let s = self.slots.entry(slot).or_default();
            // Not refused: the claim waited for it.
            let _ = s.restarts.start(now, own);
        }
        self.slots.entry(slot).or_default().rounds.open = None;
        self.replace_group(slot, at)
    }

    /// Whether something this person wrote waits for the slot's group. What
    /// the app itself asks others for can wait a little longer.
    fn writes(&self, slot: Id) -> bool {
        let own = |o: &Outgoing| matches!(o, Outgoing::Text(_) | Outgoing::Pins(_));
        let channels = self.slot_channels(slot);
        let mut waiting = channels.iter().filter_map(|c| self.channels.get(c));
        waiting.any(|ch| ch.outbox.iter().any(own))
    }

    fn devices(&self, slot: Id) -> usize {
        let readers = self.current_readers(self.lead(slot));
        readers.map_or(0, |r| r.counted())
    }

    /// Whether the server bounds how many changes one member makes to the
    /// slot's group, so that apps may start a new one within seconds each
    /// time. One up to 0.17.1 doesn't, nor in a large group, where each start
    /// costs everybody more.
    pub(crate) fn is_bounded(&self, slot: Id) -> bool {
        let said = self.slots.get(&slot).is_some_and(|s| s.bounded);
        said && self.devices(slot) <= BOUNDED_DEVICES
    }

    /// This device starts a group in the slot at epoch `at`, once that is its
    /// to do.
    pub(crate) fn start_again(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        let from = self.slots.get(&slot).map_or(0, Slot::held_until);
        if self.now_ms < from {
            self.slots.entry(slot).or_default().turn_at = Some(from);
            self.idle(slot);
            return Ok(());
        }
        if self.is_bounded(slot) {
            return self.restart_group(slot, at);
        }
        match self.claim_restart(slot, at) {
            Turn::Now => return self.restart_group(slot, at),
            Turn::Later => self.idle(slot),
            Turn::Claiming => {}
        }
        Ok(())
    }

    /// How long this device leaves others the start of a group in place of
    /// the slot's, which ended for all at epoch `at`. The server orders one
    /// start whoever else makes one, and nobody holds a turn that they don't
    /// use: a claim on it would be there for whoever ended the group, too.
    fn start_turn(&self, slot: Id, at: u64) -> u64 {
        if self.writes(slot) {
            return random_below(SENDERS_TURN_MS);
        }
        let (Some(community), Some(readers)) = (
            self.community.as_ref(),
            self.current_readers(self.lead(slot)),
        ) else {
            return SENDERS_TURN_MS + random_below(START_TURNS_MS);
        };
        let (me, device) = (self.identity(), self.device.device_key());
        let order = |key: &PublicKey| moose_core::encryption::committer_order(slot, at, key);
        let online =
            |who: &PublicKey| !self.presence_known || *who == me || self.online.contains(who);
        let channels = self.slot_channels(slot);
        let may_start = |who: &PublicKey| {
            let sends = |&c: &Id| {
                let may = community.channel_permissions(who, c, self.now);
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
    pub(crate) fn let_go(&mut self, slot: Id) -> Result<(), ClientError> {
        let s = self.slots.entry(slot).or_default();
        s.sent_commit = None;
        let groups = [s.group.take(), s.previous.take()];
        for group in groups.into_iter().flatten() {
            Self::keep_keys(&mut self.channels, &group);
            group.delete(&self.device)?;
            self.keep(Keep::Now);
        }
        self.unready(slot);
        Ok(())
    }

    /// Whether a group of the slot went on without this device, which keeps
    /// its keys: it may hold this device nowhere, or in a place it can't read
    /// by, and perhaps no one.
    fn left_behind(&self, slot: Id) -> bool {
        self.slot_channels(slot).iter().any(|c| {
            self.channels.get(c).is_some_and(|ch| {
                !ch.kept_keys.is_empty() && !ch.inherited && (ch.left_out || !self.shared())
            })
        })
    }

    /// Asks those who may commit to the slot's group to add this device anew,
    /// if a group went on without it and it may start none itself: to them it
    /// may still be in there.
    fn ask_to_add_anew(&mut self, slot: Id) {
        if self.may_commit(slot)
            || self.log_differs()
            || !self.held_as_mine(slot)
            || !self.left_behind(slot)
        {
            return;
        }
        self.ask_anew(slot);
    }

    /// The asking itself, and when it is next.
    fn ask_anew(&mut self, slot: Id) {
        let now = self.now_ms;
        let out = &mut self.slots.entry(slot).or_default().outside;
        let first = || now + ANEW_WAIT_MS + random_below(ANEW_SPREAD_MS);
        let mut at = *out.ask_at.get_or_insert_with(first);
        if now >= at {
            at = now + ANEW_AGAIN_MS + random_below(ANEW_AGAIN_SPREAD_MS);
            out.ask_at = Some(at);
            out.asked_ms = Some(now);
            let ask = Request::AddAnew(pb::AddAnew { group: slot });
            self.request(Pending::AddAnew, ask);
        }
        let s = self.slots.entry(slot).or_default();
        s.turn_at = Some(s.turn_at.map_or(at, |turn| turn.min(at)));
    }

    /// Somebody came online: a device that asked in vain to be added anew asks
    /// again soon.
    pub(crate) fn somebody_may_add_anew(&mut self) {
        let now = self.now_ms;
        for s in self.slots.values_mut() {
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
    pub(crate) fn asked_to_add_anew(&mut self, ask: &pb::ToAddAnew) {
        let slot = ask.group;
        let Ok(device) = PublicKey::from_bytes(&ask.device) else {
            return;
        };
        let entitled = self
            .current_readers(self.lead(slot))
            .is_some_and(|r| r.devices.contains_key(&device));
        if !entitled || device == self.device.device_key() || !self.may_commit(slot) {
            return;
        }
        let now = self.now_ms;
        let Some(s) = self.slots.get_mut(&slot) else {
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
        self.unclaimable.remove(&device);
        self.sync_slot(slot);
    }

    /// The devices to add anew to `group`, the slot's.
    pub(crate) fn asked_anew(&self, slot: Id, group: &Group) -> BTreeSet<PublicKey> {
        let Some(s) = self.slots.get(&slot).filter(|s| !s.anew.is_empty()) else {
            return BTreeSet::new();
        };
        let (now, readers) = (self.now_ms, self.current_readers(self.lead(slot)));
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
    pub(crate) fn added_anew(&mut self, slot: Id) {
        let Some(s) = self.slots.get_mut(&slot) else {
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
    pub(crate) fn holds_me(&self, readers: &Readers) -> bool {
        readers.devices.get(&self.device.device_key()) == Some(&self.identity())
    }

    /// Whether another member lists this device as theirs. Apps now hold it
    /// for whoever listed it first (`Community::lists_before`), but those of
    /// 0.10.0 may disagree with them and with each other. They would replace
    /// a group this device started, again and again, so while such apps are
    /// about it starts none.
    pub(crate) fn contested(&self) -> bool {
        self.community
            .as_ref()
            .is_some_and(|c| self.contenders(c).next().is_some())
    }

    /// The other members of `c` who list this device as theirs.
    fn contenders<'a>(&self, c: &'a Community) -> impl Iterator<Item = PublicKey> + use<'a> {
        let (me, device) = (self.identity(), self.device.device_key());
        c.members.iter().filter_map(move |(who, member)| {
            let listed = &member.identity.document().devices;
            (*who != me && listed.iter().any(|d| d.device_key == device)).then_some(*who)
        })
    }

    /// Whether another member listed this device as theirs at the log entry
    /// `sequence` or has since.
    fn contested_since(&self, sequence: u64) -> bool {
        let device = self.device.device_key();
        // Its key in any other field, which a member can write into a name
        // or a topic, lists nothing.
        let lists = |entry: &Signed| {
            entry.body.windows(32).any(|w| w == device.as_bytes())
                && carried_document(entry).is_some_and(|d| {
                    d.devices.iter().any(|d| d.device_key == device)
                        && !self.is_or_was_mine(d.identity_key)
                })
        };
        let after = usize::try_from(sequence).map_or(usize::MAX, |s| s.saturating_add(1));
        let (until, since) = self.log.split_at(after.min(self.log.len()));
        since.iter().any(lists)
            || (until.iter().any(lists)
                && Community::replay(until).is_ok_and(|c| self.contenders(&c).next().is_some()))
    }

    /// Whether `key` is this member's identity key, or one the log replaced
    /// by it. A rotation into a key the community holds as disputed replaced
    /// nobody's: the log keeps one that only disputed an identity, and it
    /// may name this member's key.
    fn is_or_was_mine(&self, mut key: PublicKey) -> bool {
        let me = self.identity();
        for entry in &self.log {
            if key == me {
                break;
            }
            if let Some(Change::RotateIdentity(r)) = decode_entry(entry).and_then(|e| e.change)
                && let Some(named) = r
                    .statement
                    .and_then(|s| pb::RotationStatement::decode(s.body.as_slice()).ok())
                && named.old_identity_key == key.to_vec()
                && let Ok(new) = PublicKey::from_bytes(&named.new_identity_key)
                && !self
                    .community
                    .as_ref()
                    .is_some_and(|c| c.disputed.contains_key(&new))
            {
                key = new;
            }
        }
        key == me
    }

    /// The connection to the hub ended: the time until the next doesn't
    /// count as waited.
    pub(crate) fn outside_paused(&mut self) {
        let slots: Vec<Id> = self.slots.keys().copied().collect();
        for slot in slots {
            self.set_awaits(slot, None);
            let waited = self.out_ms(slot);
            for channel in self.slot_channels(slot) {
                if let Some(ch) = self.channels.get_mut(&channel) {
                    ch.out_ms = waited;
                }
            }
            let out = &mut self.slots.get_mut(&slot).expect("present").outside;
            out.since = None;
            out.look_at = None;
        }
    }

    /// A group holds this device, or the log gives it no place in one: the
    /// next time it is out counts from nothing.
    pub(crate) fn outside_ended(&mut self, slot: Id) {
        self.set_awaits(slot, None);
        for channel in self.slot_channels(slot) {
            if let Some(ch) = self.channels.get_mut(&channel)
                && std::mem::take(&mut ch.out_ms) > 0
            {
                self.keep(Keep::Soon);
            }
        }
        if let Some(s) = self.slots.get_mut(&slot) {
            let out = &mut s.outside;
            out.since = None;
            out.started = 0;
            out.start_at = None;
            out.group_head = None;
            out.replaced_at = None;
            out.started_by = None;
            out.put_out = false;
            out.look_at = None;
            out.ask_at = None;
            s.restart_from = None;
        }
    }

    /// This member is out of the community: so for every slot.
    pub(crate) fn all_outside_ended(&mut self) {
        let slots: Vec<Id> = self.slots.keys().copied().collect();
        for slot in slots {
            self.outside_ended(slot);
        }
    }

    /// How long this device has been out of the slot's group.
    fn out_ms(&self, slot: Id) -> u64 {
        let channels = self.slot_channels(slot);
        let before = channels
            .iter()
            .filter_map(|c| self.channels.get(c))
            .map(|ch| ch.out_ms)
            .max();
        let since = self.slots.get(&slot).and_then(|s| s.outside.since);
        before.unwrap_or(0) + since.map_or(0, |at| self.now_ms.saturating_sub(at))
    }

    /// How long this device has waited to be added to `channel`'s group, as
    /// the state keeps it.
    pub(crate) fn waited_ms(&self, channel: Id) -> u64 {
        let Some(slot) = self.slot_of(channel) else {
            return 0;
        };
        let started = self.slots.get(&slot).map_or(0, |s| s.outside.started);
        self.out_ms(slot).saturating_sub(started)
    }

    /// A change took this device out of `group`, though `readers`, those at
    /// the change's own head, hold it: it keeps the keys it held.
    pub(crate) fn taken_out(&mut self, slot: Id, group: &Group, readers: &Readers) {
        Self::keep_keys(&mut self.channels, group);
        if readers.counted() > RESTART_DEVICES {
            // Kept to read by, and no reason to start a group this large
            // before others were asked to add it.
            for channel in group.channels() {
                self.channels.entry(channel).or_default().inherited = true;
            }
            self.slots.entry(slot).or_default().outside.put_out = true;
        }
    }

    /// `by`'s commit took this device out of the slot's group, which stood at
    /// the log entry `before`, though the log entitles it, or was refused for
    /// the group it leads to: kept to tell the person, unless there was a
    /// reason. A member who came back since has their devices added anew, and
    /// an app may take a device that another member lists for that member's.
    pub(crate) fn note_meddling(&mut self, slot: Id, by: PublicKey, before: u64, epoch: u64) {
        if self.has_reason(by, before) {
            return;
        }
        let now = self.now_ms;
        let out = &mut self.slots.entry(slot).or_default().outside;
        out.taken.retain(|(_, at, _)| now < at + DAY_MS);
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
    fn has_reason(&self, by: PublicKey, before: u64) -> bool {
        let me = self.identity();
        let returned = self
            .community
            .as_ref()
            .and_then(|c| c.members.get(&me))
            .is_none_or(|m| m.joined_sequence > before);
        by == me || returned || self.contested_since(before)
    }

    /// The slot's group was given up for changes at `epochs` that nobody can
    /// read, or join by, and that the server says `by` sent. It says so only to those who may
    /// remove members, who are told at once: until somebody does, the group may
    /// be broken more than it works.
    pub(crate) fn note_unread(&mut self, slot: Id, by: PublicKey, before: u64, epochs: &[u64]) {
        if self.has_reason(by, before) {
            return;
        }
        let now = self.now_ms;
        let sent = &mut self.slots.entry(slot).or_default().outside.sent;
        sent.retain(|(_, at, _)| now < at + DAY_MS);
        let count = |sent: &[(PublicKey, u64, u64)]| {
            let theirs = sent.iter().filter(|(who, ..)| *who == by);
            theirs.count()
        };
        let earlier = count(sent);
        for epoch in epochs {
            if !sent.iter().any(|(_, _, e)| e == epoch) {
                sent.push((by, now, *epoch));
            }
        }
        let times = count(sent);
        // The second time, the fourth, the eighth and so on.
        let due = |t: usize| t >= TAKEN_OUT_TOLD && t.is_power_of_two();
        if (earlier + 1..=times).any(due) {
            let channels = self.slot_channels(slot);
            self.events.push(Event::TakenOut {
                channels,
                by,
                times,
                signed: false,
            });
        }
    }

    /// Whether the log gives this device to its own member in the slot's
    /// channels, whoever else lists it.
    fn held_as_mine(&self, slot: Id) -> bool {
        self.current_readers(self.lead(slot))
            .is_some_and(|r| self.holds_me(&r))
    }

    /// This device is out of the slot's group: counts for how long, tells
    /// what keeps it out of the channels, if that changed, and sets when to
    /// look again.
    fn still_outside(&mut self, slot: Id) {
        let by: Vec<PublicKey> = self
            .community
            .iter()
            .flat_map(|c| self.contenders(c))
            .collect();
        // Once that member is gone the device is its own member's again, but
        // to apps of 0.10.0 it stays nobody's until that member joins again.
        let me = self.identity();
        let community = self.community.as_ref();
        let joined = community
            .and_then(|c| c.members.get(&me))
            .map(|m| m.joined_sequence);
        let contested = self.contested() || joined.is_some_and(|at| self.contested_since(at));
        let now = self.now_ms;
        let s = self.slots.entry(slot).or_default();
        s.outside.since.get_or_insert(now);
        let out_ms = self.out_ms(slot);
        let waited = self.waited_ms(self.lead(slot));
        if (SAVED_EACH_MS..=SAVED_UP_TO_MS).contains(&waited) {
            self.keep(Keep::Soon);
        }
        // Whom it waits for turns on whether its member appears offline too.
        self.online_changed();
        let undecided = self.statuses_undecided_until();
        let next = [
            undecided.map(|until| until.saturating_sub(now)),
            (out_ms < AWAITS_AFTER_MS).then(|| AWAITS_AFTER_MS - out_ms),
            (out_ms < TOLD_AFTER_MS).then(|| TOLD_AFTER_MS - out_ms),
            (out_ms < WAITING_AFTER_MS).then(|| WAITING_AFTER_MS - out_ms),
            (waited < SAVED_UP_TO_MS).then(|| SAVED_EACH_MS - waited % SAVED_EACH_MS),
        ];
        let s = self.slots.entry(slot).or_default();
        s.outside.look_at = next.into_iter().flatten().min().map(|after| now + after);
        // Where the log holds it for its own member, apps let it in as any
        // other: only one that waits longer has met those of 0.10.0.
        let mine = self.held_as_mine(slot);
        let place = if contested && (!mine || out_ms >= TOLD_AFTER_MS) {
            Place::Contested { by }
        } else if out_ms < TOLD_AFTER_MS {
            Place::In
        } else if out_ms < WAITING_AFTER_MS {
            Place::Out
        } else {
            Place::Waiting
        };
        for channel in self.slot_channels(slot) {
            self.set_place(channel, &place);
        }
        self.tell_awaits(slot);
    }

    /// Tells the app what the slot's channels wait for, if that changed.
    fn tell_awaits(&mut self, slot: Id) {
        let wait = self.slots.get(&slot).and_then(|s| s.outside.start_at);
        let long = self.out_ms(slot) >= AWAITS_AFTER_MS && !self.contested();
        let what = match wait.filter(|_| long) {
            Some((WaitFor::Own, _)) => Some(Awaits::OwnDevice),
            Some((WaitFor::Turns, _)) => Some(Awaits::Others),
            // It is in within seconds.
            Some((WaitFor::WayBack | WaitFor::Nobody, _)) | None => None,
        };
        self.set_awaits(slot, what);
    }

    fn set_awaits(&mut self, slot: Id, what: Option<Awaits>) {
        for channel in self.slot_channels(slot) {
            if let Some(ch) = self.channels.get_mut(&channel)
                && ch.awaits != what
            {
                ch.awaits = what;
                self.events.push(Event::Awaits { channel, what });
            }
        }
    }

    fn set_place(&mut self, channel: Id, place: &Place) {
        let ch = self.channels.entry(channel).or_default();
        if ch.place != *place {
            ch.place = place.clone();
            self.events.push(Event::Place {
                channel,
                place: place.clone(),
            });
        }
    }

    /// Looks at each slot whose time to has come.
    pub(crate) fn look_outside(&mut self) {
        let now = self.now_ms;
        let due = |s: &Slot| s.outside.look_at.is_some_and(|at| now >= at);
        let slots: Vec<Id> = self
            .slots
            .iter()
            .filter(|(_, s)| due(s))
            .map(|(&slot, _)| slot)
            .collect();
        for slot in slots {
            self.still_outside(slot);
        }
    }

    /// The log moved: who lists this device may have changed.
    pub(crate) fn tell_contested(&mut self) {
        let told = |c: &Id| {
            self.channels
                .get(c)
                .is_some_and(|ch| matches!(ch.place, Place::Contested { .. }))
        };
        let community = self.community.as_ref();
        let listed = community.is_some_and(|c| self.contenders(c).next().is_some());
        let slots: Vec<Id> = self
            .slots
            .iter()
            .filter(|(slot, s)| {
                (listed && s.group.is_none()) || self.slot_channels(**slot).iter().any(told)
            })
            .map(|(&slot, _)| slot)
            .collect();
        for slot in slots {
            let channels = self.slot_channels(slot);
            if channels.iter().any(|&c| self.can_read(c)) {
                self.still_outside(slot);
            } else {
                self.tell_unlisted(&channels);
            }
        }
    }

    /// The log gives this device no place in `channels`. Where this member
    /// may view one and lists the device, that is because another member
    /// listed it first: once they are out, it is this member's.
    pub(crate) fn tell_unlisted(&mut self, channels: &[Id]) {
        if !self.log_lists_this_device() {
            return;
        }
        let me = self.identity();
        let by: Vec<PublicKey> = self
            .community
            .iter()
            .flat_map(|c| self.contenders(c))
            .collect();
        for &channel in channels {
            let known = self.current_readers(channel).is_some();
            let views = self.community.as_ref().is_some_and(|c| {
                c.channel_permissions(&me, channel, self.now)
                    .contains(Permissions::VIEW_CHANNEL)
            });
            if known && views {
                self.set_place(channel, &Place::Contested { by: by.clone() });
            }
        }
    }

    /// The slot's group holds this device and follows the log.
    pub(crate) fn inside(&mut self, slot: Id) {
        let channels = self.slot_channels(slot);
        for &channel in &channels {
            self.set_place(channel, &Place::In);
        }
        self.outside_ended(slot);
        self.lost_no_more(slot);
        let untold = self
            .slots
            .get_mut(&slot)
            .and_then(|s| s.outside.untold.take());
        if let Some((by, times)) = untold {
            self.events.push(Event::TakenOut {
                channels,
                by,
                times,
                signed: true,
            });
        }
    }

    /// No welcome the server holds opens for this device, and no group holds
    /// it. It starts the slot's group again once it waited to be added, if
    /// it may: the fetch this comes after was the last look for a welcome.
    pub(crate) fn outside(&mut self, slot: Id) {
        if self.is_reading() {
            // A replica adds nobody and takes no group: the wait goes on
            // once the hub is back.
            return self.idle(slot);
        }
        let log = self.log_head();
        let s = self.slots.entry(slot).or_default();
        if let Some(out) = s.out_at {
            let covers = |l: Looked| l.log == log && l.from <= out.epoch && l.until >= s.seen.1;
            if !s.looked.is_some_and(covers) {
                return self.look_through(slot, false);
            }
        }
        self.still_outside(slot);
        let may = self.may_commit(slot) && !self.contested();
        let readers = self
            .readers_with_me(self.lead(slot))
            .filter(|r| may && self.holds_me(r));
        let Some((devices, large)) =
            readers.map(|r| (r.devices.len(), r.counted() > RESTART_DEVICES))
        else {
            self.ask_to_add_anew(slot);
            return self.idle(slot);
        };
        let s = self.slots.entry(slot).or_default();
        if let Some((by, before, epoch)) = s.outside.started_by.take() {
            self.note_unread(slot, by, before, &[epoch]);
        }
        // No other device may read here, so none will ever add this one: an
        // identity that was the channel's only reader moved to new keys,
        // say.
        let alone = devices == 1;
        let wait = if self.left_behind(slot) {
            WaitFor::WayBack
        } else {
            self.who_could_add_it(slot)
        };
        let (now, out_ms) = (self.now_ms, self.out_ms(slot));
        // Everybody out at once takes turns; one taken out alone can't wait
        // for the turns of others who are in.
        let bounded = self.is_bounded(slot);
        let replaced = self.slots.get(&slot).and_then(|s| s.outside.replaced_at);
        let turn = (replaced.filter(|_| bounded)).map(|at| self.start_turn(slot, at));
        let s = self.slots.entry(slot).or_default();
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
            (WaitFor::Turns, _) => started + NOT_ADDED_WAIT_MS + random_below(NOT_ADDED_SPREAD_MS),
        };
        s.outside.start_at = Some((wait, at));
        self.tell_awaits(slot);
        let others = matches!(wait, WaitFor::Turns | WaitFor::Own);
        if others && large {
            // To the others it may be in there still. That one of them adds it
            // anew costs everybody far less than a new group.
            if !self.log_differs() {
                self.ask_anew(slot);
            }
            if !self.slots[&slot].outside.put_out {
                return self.idle(slot);
            }
        }
        if out_ms < at && !alone {
            let s = self.slots.entry(slot).or_default();
            let at = now + (at - out_ms);
            s.turn_at = Some(s.turn_at.filter(|t| *t > now).map_or(at, |t| t.min(at)));
            return self.idle(slot);
        }
        // Started at the epoch the last page gives.
        self.look_through(slot, true);
    }

    /// Who online could have a device in the slot's group: one that may read
    /// there, of a member who was one by the group's last commit. Who is
    /// online is told by person, so another device of this member's own may
    /// be open or not. Not known: as if somebody could.
    fn who_could_add_it(&self, slot: Id) -> WaitFor {
        let (Some(community), Some(readers), Some(at)) = (
            self.community.as_ref(),
            self.current_readers(self.lead(slot)),
            self.slots.get(&slot).and_then(|s| s.outside.group_head),
        ) else {
            return WaitFor::Turns;
        };
        let (me, device) = (self.identity(), self.device.device_key());
        let was_there = |who| {
            let member = community.members.get(who);
            member.is_some_and(|m| m.joined_sequence <= at)
        };
        let devices = readers.devices.iter().filter(|(d, _)| **d != device);
        let mut there = devices.map(|(_, who)| who).filter(|who| was_there(who));
        let others = |who: &PublicKey| *who != me && self.online.contains(who);
        if !self.presence_known || there.clone().any(others) {
            WaitFor::Turns
        } else if there.any(|who| *who == me) {
            match self.appears_offline() {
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
    pub(crate) fn online_changed(&mut self) {
        let waiting: Vec<Id> = self
            .slots
            .iter()
            .filter(|(slot, s)| match s.outside.start_at {
                Some((WaitFor::WayBack, _)) | None => false,
                Some((wait, _)) => wait != self.who_could_add_it(**slot),
            })
            .map(|(&slot, _)| slot)
            .collect();
        for slot in waiting {
            self.slots.get_mut(&slot).expect("present").turn_at = Some(self.now_ms);
        }
    }

    /// How long this device leaves between its starts of the slot's group.
    fn restart_waits(&self, slot: Id) -> &'static [u64] {
        if self.is_bounded(slot) {
            if self.writes(slot) {
                return &[0];
            }
            &RESTART_WAITS_BOUNDED_MS
        } else if self.slots.get(&slot).is_some_and(|s| s.outside.put_out) {
            &RESTART_WAITS_ALONE_MS
        } else {
            &RESTART_WAITS_MS
        }
    }

    /// Whether this device starts the slot's group again now, at epoch
    /// `at`: once the server told it that no other device is doing so. One
    /// that is gets a minute, once until a group holds this device again,
    /// whatever epochs pass meanwhile; then this device starts it all the
    /// same, and the server orders one group. After a start within the last
    /// hour it asks for nothing: a member who keeps replacing the group
    /// could claim it each time as well, and double every wait.
    pub(crate) fn claim_restart(&mut self, slot: Id, at: u64) -> Turn {
        if self.contested() {
            return Turn::Later;
        }
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            return Turn::Later;
        };
        let (now, waits) = (self.now_ms, self.restart_waits(slot));
        let s = self.slots.entry(slot).or_default();
        // Nothing is claimed that can't be used at once.
        let from = s.restart_from.unwrap_or(0).max(s.restarts.next(waits));
        if now < from {
            s.turn_at = Some(from);
            return Turn::Later;
        }
        if s.restart_from.is_some() || s.restarts.lately(now) {
            return Turn::Now;
        }
        self.request(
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
    pub(crate) fn restart_claimed(&mut self, slot: Id, other: bool) {
        let now = self.now_ms;
        let s = self.slots.entry(slot).or_default();
        if other {
            let from = now + LEASE_WAIT_MS + random_below(TAKEN_OUT_SPREAD_MS);
            s.restart_from = Some(from);
            s.turn_at = Some(from);
        } else {
            s.restart_from = Some(now);
            s.again = true;
        }
        self.idle(slot);
    }

    /// Whether this device may start the slot's group again now; if only
    /// later, it looks again then.
    pub(crate) fn may_restart(&mut self, slot: Id) -> bool {
        if self.contested() {
            return false;
        }
        let (now, out_ms) = (self.now_ms, self.out_ms(slot));
        let waits = self.restart_waits(slot);
        let s = self.slots.entry(slot).or_default();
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
    use crate::names_keys::Read;
    use crate::tests::{T0, engine};
    use moose_core::address::Address;
    use moose_core::community::invite_code_hash;
    use moose_core::identity::{
        DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
    };

    #[test]
    fn only_another_members_document_lists_a_device() {
        let mut e = engine();
        let device = e.device.device_key();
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
        let own = update(&e.keys.document);
        for (change, listed) in [(nickname, false), (own, false), (update(&theirs), true)] {
            let entry = |n, change| sign_entry(&other, n, Some([0; 32]), T0 / 1000, change);
            e.log = vec![entry(0, Change::Leave(pb::Leave {})), entry(1, change)];
            assert_eq!(e.contested_since(0), listed, "{:?}", e.log[1]);
        }
    }

    #[test]
    fn a_rotation_that_only_disputed_an_identity_makes_nobody_else_this_member() {
        let mut e = engine();
        let (me, device) = (e.identity(), e.device.device_key());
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
        e.log = vec![
            entry(0, rotation),
            entry(
                1,
                Change::UpdateIdentity(pb::UpdateIdentity {
                    document: Some(theirs),
                }),
            ),
        ];
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(e.keys.document.clone()),
            kind: pb::SpaceKind::Community.into(),
            ..Default::default()
        });
        let mine = SigningKey::from_seed(&e.keys.identity.to_seed());
        let (mut community, _) = Community::found(&sign_entry(&mine, 0, None, 1, found)).unwrap();
        // Applied, the rotation made the other member's document this one's.
        e.community = Some(community.clone());
        assert!(!e.contested_since(0));
        // Kept only as a dispute, it made nobody this member.
        community.disputed.insert(me, 0);
        e.community = Some(community);
        assert!(e.contested_since(0));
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
        let hint = moose_core::encryption::commit_head_hint(&commit.commit);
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
        let mut r = Read::owned();
        let by = r.owner_key();
        let them = [engine(), engine(), engine()];
        for other in &them {
            let who = SigningKey::from_seed(&other.keys.identity.to_seed());
            let invite = pb::CreateInvite {
                code_hash: invite_code_hash(who.public().as_bytes()).to_vec(),
                ..Default::default()
            };
            r.write(&by, Change::CreateInvite(invite), None);
            let join = pb::Join {
                invite_code: who.public().to_vec(),
                identity_document: Some(other.keys.document.clone()),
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
        let group = r.e.slots[&channel].group.as_ref().unwrap();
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
    fn asked_by_a_reader(
        r: &mut Read,
        them: &[Engine; 3],
    ) -> (Group, impl Fn(PublicKey) -> pb::ToAddAnew + use<>) {
        let channel = r.channel;
        let readers = r.e.current_readers(channel).unwrap();
        let device = &r.e.device;
        let mut group = device.create_group(channel, 0, readers.head).unwrap();
        let packages = them
            .each_ref()
            .map(|o| (o.device.device_key(), o.device.key_package().unwrap()));
        let packages = BTreeMap::from(packages);
        let commit = device
            .reconcile(&mut group, &readers, &|d| packages.get(d).cloned(), true)
            .unwrap()
            .unwrap();
        group.merge_own_commit(device).unwrap();
        r.e.slots.entry(channel).or_default().group = Some(group);
        let hint = moose_core::encryption::commit_head_hint(&commit.commit);
        let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
        let theirs = &them[1].device;
        let theirs = theirs.join_at(&welcome, &tree, hint, |_| Ok(readers.clone()));
        let (me, head_sequence) = (device.device_key(), readers.head.sequence);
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

    #[test]
    fn a_device_that_asks_to_be_added_anew_is_at_most_once_an_hour() {
        for last_resort in [false, true] {
            let (mut r, them) = four();
            let channel = r.channel;
            let (_, ask) = asked_by_a_reader(&mut r, &them);
            let asker = &them[0].device;
            let key = asker.device_key();
            let always = asker.last_resort_key_package().unwrap();
            let epoch = |r: &Read| r.e.slots[&channel].group.as_ref().unwrap().epoch();

            // One that reads nothing there isn't.
            r.e.asked_to_add_anew(&ask(engine().device.device_key()));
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
                r.e.set_time(r.e.now_ms + HOUR_MS);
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
                r.e.set_time(r.e.now_ms + hours * HOUR_MS);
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
        let asker = them[0].device.device_key();
        let package = them[0].device.last_resort_key_package().unwrap();
        // Their package stood there before, so the leaf stays the same.
        for asked in [false, true] {
            if asked {
                r.e.asked_to_add_anew(&ask(asker));
            } else {
                r.e.sync_slot(channel);
            }
            r.e.pump();
            r.requests();
            let renew = moose_core::encryption::Renew {
                if_added: [asker].into(),
                ..Default::default()
            };
            let (own, epoch) = (&them[1].device, theirs.epoch());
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
            let group = r.e.slots[&channel].group.as_ref().unwrap();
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
        let (event, now) = ([0x1a, 3, 0xba, 0x3e, 0], r.e.now_ms);
        let frame = pb::ServerFrame::decode(event.as_slice()).unwrap();
        let unknown = moose_proto::v1::server_frame::Frame::Event(pb::Event { event: None });
        assert_eq!(frame.frame, Some(unknown));
        r.e.receive(&event, now).unwrap();
        assert!(r.requests().is_empty());
        assert!(r.e.take().1.is_empty());
    }

    #[test]
    fn a_group_spoiled_again_and_again_is_replaced_within_seconds_only_where_that_is_bounded() {
        for (waits, most) in [
            (&ROUND_WAITS_BOUNDED_MS[..], 2_000),
            (&ROUND_WAITS_MS[..], 60_000),
            (&ROUND_WAITS_LARGE_MS[..], 600_000),
        ] {
            assert_eq!(waits.last(), Some(&most));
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
        let (mut rounds, waits) = (Rounds::default(), &ROUND_WAITS_BOUNDED_MS);
        assert_eq!(rounds.begin(T0, waits, 9_000), T0 + 9_000);
        assert_eq!(rounds.begin(T0 + 100, waits, 400), T0 + 500);
        assert_eq!(rounds.begin(T0 + 300, waits, 9_000), T0 + 500);
    }

    #[test]
    fn one_after_the_other_starts_a_group_those_who_write_first_and_those_online_next() {
        let (mut r, them) = four();
        let slot = r.channel;
        let turn = |e: &Engine, at| e.start_turn(slot, at);
        let mut engines = vec![];
        for other in them {
            let mut o = r.beside(other).e;
            o.assignment = Assignment::new(GroupMode::PerChannel);
            for entry in &r.e.log {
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
        r.e.presence_known = true;
        r.e.online = [people[0]].into_iter().collect();
        assert!((1..40).all(|at| turn(&r.e, at) <= SENDERS_TURN_MS + START_TURN_MS));
        assert!((1..40).any(|at| turn(&r.e, at) == SENDERS_TURN_MS + START_TURN_MS));
        r.e.send_text(slot, "hello", r.e.now_ms);
        assert!((1..40).all(|at| turn(&r.e, at) < SENDERS_TURN_MS));
    }

    #[test]
    fn a_group_nobody_can_change_any_more_is_replaced() {
        for bounded in [false, true] {
            nobody_can_change_it(bounded);
        }
    }

    #[test]
    fn a_device_let_in_by_a_commit_past_the_page_finds_it() {
        let (mut r, _) = four();
        let channel = r.channel;
        r.e.slots.entry(channel).or_default().group = None;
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
            commit.extend(moose_core::encryption::group_id(channel, start));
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

    #[test]
    fn groups_given_up_after_one_persons_changes_are_counted_while_a_device_is_away() {
        let [one, two, three] = [1, 2, 3].map(|n| SigningKey::from_seed(&[n; 32]).public());
        let commit = |epoch: u64, starts: bool, by: PublicKey| {
            let start = if starts { epoch } else { 0 };
            let mut commit = vec![0, 1, 0, 2, 16];
            commit.extend(moose_core::encryption::group_id(7, start));
            commit.extend((epoch - start).to_be_bytes());
            commit.extend([3, 0, 0, 0]);
            pb::GroupCommit {
                epoch,
                commit,
                sent_by: by.to_vec(),
                ..Default::default()
            }
        };
        let mut unread = Unread::of(one, 0);
        // The first new group is for the change that this device met.
        let first = [commit(5, false, one), commit(6, true, two)];
        assert_eq!(unread.more(7, first.iter()), [0; 0]);
        let then = [
            commit(7, false, one),
            commit(8, true, three),
            commit(9, true, one),
        ];
        assert_eq!(unread.more(7, then.iter()), [7]);
        // On another page, and one after somebody else's change.
        let last = [
            commit(10, true, two),
            commit(11, false, three),
            commit(12, true, two),
            commit(13, false, one),
            commit(14, false, two),
        ];
        assert_eq!(unread.more(7, last.iter()), [9]);
    }

    #[test]
    fn a_page_that_lacks_the_newest_commit_is_asked_for_again_before_a_group_is_started() {
        let (mut r, _) = four();
        let channel = r.channel;
        let slot = r.e.slots.entry(channel).or_default();
        (slot.busy, slot.bounded, slot.seen) = (true, true, (4, 5));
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
                    paced: true,
                    ..Default::default()
                }),
            );
            asked
        };
        r.e.pump();
        assert_eq!(from(&mut r), Some(4));
        assert!(!r.e.slots[&channel].unordered);
        assert_eq!(from(&mut r), Some(4));
        // Gone, not only late.
        assert!(r.e.slots[&channel].unordered);
    }

    fn nobody_can_change_it(bounded: bool) {
        let (mut r, mut them) = four();
        // In the order they are added: with one of the last two gone, what
        // stands above them would be too.
        them.sort_by_key(|o| o.device.device_key());
        let channel = r.channel;
        let readers = r.e.current_readers(channel).unwrap();
        assert_eq!(readers.devices.len(), 4);
        let device = &r.e.device;
        let start = device.create_group(channel, 0, readers.head).unwrap();
        let others = them.each_ref().map(|o| &o.device);
        let group = nobody_can_change(device, start, others, &readers);
        let epoch = group.epoch();

        // One of them leaves, which only a new group follows.
        let gone = SigningKey::from_seed(&them[0].keys.identity.to_seed());
        r.write(&gone, Change::Leave(pb::Leave {}), None);
        let slot = r.e.slots.entry(channel).or_default();
        (slot.group, slot.busy, slot.bounded) = (Some(group), true, bounded);
        // The third within the hour waits.
        slot.rounds.over(r.e.now_ms);
        slot.rounds.over(r.e.now_ms);
        let readers = r.e.current_readers(channel).unwrap();
        r.e.commit(channel, &readers).unwrap();
        r.e.pump();
        assert!(r.requests().is_empty());
        let at = r.e.slots[&channel].turn_at.unwrap();
        if bounded {
            assert!(at >= r.e.now_ms + ROUND_WAITS_BOUNDED_MS[2] + SENDERS_TURN_MS);
            assert!(at <= r.e.now_ms + 60_000);
        } else {
            assert_eq!(at, r.e.now_ms + ROUND_WAITS_MS[2]);
        }
        assert!(!r.e.slots[&channel].unordered);
        r.e.set_time(at);
        r.e.commit(channel, &readers).unwrap();
        r.e.pump();
        if !bounded {
            // Not before the server said that nobody else does.
            assert!(!r.e.slots[&channel].unordered);
            r.requests();
            r.answer(
                |p| matches!(p, Pending::RestartLease { .. }),
                Reply::CommitLease(pb::CommitLease::default()),
            );
            r.e.commit(channel, &readers).unwrap();
            r.e.pump();
        }
        let slot = &r.e.slots[&channel];
        assert!(slot.unordered && slot.previous.is_some());
        let claims = r.requests().into_iter();
        let claims = claims.filter_map(|(_, request)| match request {
            Request::ClaimKeyPackage(c) => Some(c.device_key),
            _ => None,
        });
        let claims: BTreeSet<_> = claims.collect();
        assert_eq!(claims.len(), 2);
        for other in &them[1..] {
            let device = other.device.device_key();
            assert!(claims.contains(&device.to_vec()));
            let package = other.device.key_package().unwrap();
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
            (epoch, group_id(channel, epoch).to_vec())
        );
    }
}
