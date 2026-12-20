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

    /// This device may not read here for now, or isn't connected, so nobody
    /// could add it: a wait for that begins anew.
    pub(crate) fn wait_anew(&mut self) {
        for slot in self.slots.values_mut() {
            slot.restart_at = None;
        }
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

    /// No welcome the server holds opens for this device, and no group holds
    /// it. It starts the slot's group again once it waited to be added, if
    /// it may: the fetch this comes after was the last look for a welcome.
    pub(crate) fn outside(&mut self, slot: Id) {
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
        let now = self.now_ms;
        let s = self.slots.entry(slot).or_default();
        let at = *s.restart_at.get_or_insert_with(|| {
            now + if taken_out {
                TAKEN_OUT_WAIT_MS + random_below(TAKEN_OUT_SPREAD_MS)
            } else {
                NOT_ADDED_WAIT_MS + random_below(NOT_ADDED_SPREAD_MS)
            }
        });
        if now < at && !alone {
            s.turn_at = Some(at);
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
        let now = self.now_ms;
        let s = self.slots.entry(slot).or_default();
        match s.restarts.start(now) {
            Ok(()) => {
                s.restart_at = None;
                true
            }
            Err(at) => {
                s.turn_at = Some(at);
                false
            }
        }
    }
}
