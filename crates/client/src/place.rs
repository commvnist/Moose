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
/// The waits begin anew once this long passed without a start.
const RESTARTS_FORGOTTEN_MS: u64 = 60 * 60 * 1000;

/// How long a device is out before the person is told: most are back
/// sooner.
const TOLD_AFTER_MS: u64 = 10_000;
/// How long before they are told that it waits for someone else.
const WAITING_AFTER_MS: u64 = 5 * 60 * 1000;
/// How often within a day one member's app may take this device out before
/// the person is told by whom: once can be a fault that is gone.
const TAKEN_OUT_TOLD: usize = 2;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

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
    /// When the wait is saved next, or there is more to tell.
    pub(crate) look_at: Option<u64>,
    /// Who took this device out without a reason in the log, and when.
    taken: Vec<(PublicKey, u64)>,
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
    fn next(&self) -> u64 {
        self.last_ms + RESTART_WAITS_MS[self.count.min(RESTART_WAITS_MS.len() - 1)]
    }

    /// Whether this device started the group lately.
    fn lately(&self, now: u64) -> bool {
        self.count > 0 && now < self.last_ms + RESTARTS_FORGOTTEN_MS
    }

    /// Counts a start at `now`, or says when the next may be.
    fn start(&mut self, now: u64) -> Result<(), u64> {
        if !self.lately(now) {
            self.count = 0;
        }
        let at = self.next();
        if now < at {
            return Err(at);
        }
        self.count += 1;
        self.last_ms = now;
        Ok(())
    }
}

impl Engine {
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
            out.look_at = None;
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
    pub(crate) fn taken_out(&mut self, group: &Group, readers: &Readers) {
        Self::keep_keys(&mut self.channels, group);
        if readers.devices.len() > RESTART_DEVICES {
            // Kept to read by, and no reason to start a group this large.
            for channel in group.channels() {
                self.channels.entry(channel).or_default().inherited = true;
            }
        }
    }

    /// `by`'s commit took this device out of the slot's group, which stood at
    /// the log entry `before`, though the log entitles it: kept to tell the
    /// person, unless there was a reason. A member who came back since has
    /// their devices added anew, and an app may take a device that another
    /// member lists for that member's.
    pub(crate) fn note_taken_out(&mut self, slot: Id, by: PublicKey, before: u64) {
        let me = self.identity();
        let returned = self
            .community
            .as_ref()
            .and_then(|c| c.members.get(&me))
            .is_none_or(|m| m.joined_sequence > before);
        if by == me || returned || self.contested_since(before) {
            return;
        }
        let now = self.now_ms;
        let out = &mut self.slots.entry(slot).or_default().outside;
        out.taken.retain(|(_, at)| now < at + DAY_MS);
        out.taken.push((by, now));
        let times = out.taken.iter().filter(|(who, _)| *who == by).count();
        if times >= TAKEN_OUT_TOLD {
            out.untold = Some((by, times));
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
        self.still_outside(slot);
        let may = self.may_commit(slot) && !self.contested();
        let readers = self
            .readers_with_me(self.lead(slot))
            .filter(|r| may && self.holds_me(r));
        let Some(devices) = readers.map(|r| r.devices.len()) else {
            return self.idle(slot);
        };
        // A group that went on without this device may hold it nowhere, and
        // perhaps no one.
        let taken_out = self.slot_channels(slot).iter().any(|c| {
            self.channels.get(c).is_some_and(|ch| {
                !ch.kept_keys.is_empty() && !ch.inherited && (ch.left_out || !self.shared())
            })
        });
        // No other device may read here, so none will ever add this one: an
        // identity that was the channel's only reader moved to new keys,
        // say.
        let alone = devices == 1;
        let wait = if taken_out {
            WaitFor::WayBack
        } else {
            self.who_could_add_it(slot)
        };
        let (now, out_ms) = (self.now_ms, self.out_ms(slot));
        let s = self.slots.entry(slot).or_default();
        let started = s.outside.started;
        let at = match (wait, s.outside.start_at) {
            (_, Some((before, at))) if before == wait => at,
            (WaitFor::WayBack, _) => {
                started + TAKEN_OUT_WAIT_MS + random_below(TAKEN_OUT_SPREAD_MS)
            }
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
        if others && devices > RESTART_DEVICES {
            return self.idle(slot);
        }
        let s = self.slots.entry(slot).or_default();
        if out_ms < at && !alone {
            s.turn_at = Some(now + (at - out_ms));
            return self.idle(slot);
        }
        // Started at the epoch the next page gives.
        s.orphan = true;
        self.get_commits(slot, 0, 1, false);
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
        let now = self.now_ms;
        let s = self.slots.entry(slot).or_default();
        // Nothing is claimed that can't be used at once.
        let from = s.restart_from.unwrap_or(0).max(s.restarts.next());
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
        let s = self.slots.entry(slot).or_default();
        match s.restarts.start(now) {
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

    #[test]
    fn a_group_nobody_can_change_any_more_is_replaced() {
        let (mut r, them) = four();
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
        (slot.group, slot.busy) = (Some(group), true);
        let readers = r.e.current_readers(channel).unwrap();
        r.e.commit(channel, &readers).unwrap();
        r.e.pump();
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
