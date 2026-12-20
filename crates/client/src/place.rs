//! This device's place in a channel's group, when the log gives it one and
//! no group holds it: how long it waits to be added before it starts the
//! group again, and how often it may.

use super::*;
use crate::sealed::random_below;

/// The most devices a group may have for one that waited in vain to start
/// it again: past this, everyone fetching a new group costs more than the
/// device's place is worth.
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
/// The least time between one start of a slot's group and the next. The
/// last is short on purpose: a member who keeps putting every device out
/// silences the channel for that long each time.
const RESTART_WAITS_MS: [u64; 5] = [0, 5_000, 15_000, 30_000, 60_000];
/// The waits begin anew once this long passed without a start.
const RESTARTS_FORGOTTEN_MS: u64 = 60 * 60 * 1000;

/// How often the wait is saved while it lasts, so that an app opened for
/// half a minute at a time gets to its end.
const SAVED_EACH_MS: u64 = 5_000;
/// Past this the wait is over, and no longer saved.
const SAVED_UP_TO_MS: u64 = NOT_ADDED_WAIT_MS + NOT_ADDED_SPREAD_MS;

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
    /// It starts the group again once it has been out this long.
    start_at: Option<u64>,
    /// When the wait is saved next.
    pub(crate) look_at: Option<u64>,
}

/// The starts of a slot's group by this device, lately.
#[derive(Default)]
pub(crate) struct Restarts {
    count: usize,
    last_ms: u64,
}

impl Restarts {
    /// Counts a start at `now`, or says when the next may be.
    fn start(&mut self, now: u64) -> Result<(), u64> {
        if self.count > 0 && now >= self.last_ms + RESTARTS_FORGOTTEN_MS {
            self.count = 0;
        }
        let at = self.last_ms + RESTART_WAITS_MS[self.count.min(RESTART_WAITS_MS.len() - 1)];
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

    /// Whether another member lists this device as theirs. Members' apps may
    /// then disagree on whose it is, for good, so one that starts a group
    /// only has it replaced: this device starts none.
    pub(crate) fn contested(&self) -> bool {
        let (me, device) = (self.identity(), self.device.device_key());
        self.community.as_ref().is_some_and(|c| {
            c.members.iter().any(|(who, member)| {
                let listed = &member.identity.document().devices;
                *who != me && listed.iter().any(|d| d.device_key == device)
            })
        })
    }

    /// The connection to the hub ended: the time until the next doesn't
    /// count as waited.
    pub(crate) fn outside_paused(&mut self) {
        let slots: Vec<Id> = self.slots.keys().copied().collect();
        for slot in slots {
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
        for channel in self.slot_channels(slot) {
            if let Some(ch) = self.channels.get_mut(&channel) {
                self.unsaved |= ch.out_ms > 0;
                ch.out_ms = 0;
            }
        }
        if let Some(s) = self.slots.get_mut(&slot) {
            let out = &mut s.outside;
            out.since = None;
            out.started = 0;
            out.start_at = None;
            out.look_at = None;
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

    /// This device is out of the slot's group: counts for how long,
    /// and sets when to save that next.
    fn still_outside(&mut self, slot: Id) {
        let now = self.now_ms;
        let s = self.slots.entry(slot).or_default();
        s.outside.since.get_or_insert(now);
        let waited = self.waited_ms(self.lead(slot));
        self.unsaved |= (SAVED_EACH_MS..=SAVED_UP_TO_MS).contains(&waited);
        let next = (waited < SAVED_UP_TO_MS).then(|| SAVED_EACH_MS - waited % SAVED_EACH_MS);
        let s = self.slots.entry(slot).or_default();
        s.outside.look_at = next.map(|after| now + after);
        for channel in self.slot_channels(slot) {
            // Where the wait is kept.
            self.channels.entry(channel).or_default();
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
        if !taken_out && devices > RESTART_DEVICES {
            return self.idle(slot);
        }
        let (now, out_ms) = (self.now_ms, self.out_ms(slot));
        let s = self.slots.entry(slot).or_default();
        let started = s.outside.started;
        let at = *s.outside.start_at.get_or_insert_with(|| {
            started
                + if taken_out {
                    TAKEN_OUT_WAIT_MS + random_below(TAKEN_OUT_SPREAD_MS)
                } else {
                    NOT_ADDED_WAIT_MS + random_below(NOT_ADDED_SPREAD_MS)
                }
        });
        if out_ms < at && !alone {
            s.turn_at = Some(now + (at - out_ms));
            return self.idle(slot);
        }
        // Started at the epoch the next page gives.
        s.orphan = true;
        self.get_commits(slot, 0, 1, false);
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
