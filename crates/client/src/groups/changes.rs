//! What a change of a slot's group, or of the log, does to the groups held.

use moose_core::community::Id;
use moose_e2ee::encryption::Device;
use moose_proto::v1 as pb;

use super::place::{OutAt, Seek};
use super::{Around, Groups};
use crate::AssignmentChange;
use crate::out::Out;
use crate::{ClientError, Keep, LEFT_TRIES, MOVING_RETRY_MS, REFUSED_WAITS_MS, STILL_MOVING};

impl Groups {
    /// Drops a group started here whose first commit another commit beat
    /// to the server, going back to the group it would have replaced.
    pub(crate) fn drop_unordered(&mut self, device: &Device, slot: Id) -> Result<(), ClientError> {
        let s = self.slots.entry(slot).or_default();
        s.unordered = false;
        if let Some(group) = s.group.take() {
            let was_given = |c: &Id| {
                let made = group.key_now(*c);
                let mut held = group.channel_keys(*c).into_iter();
                held.any(|k| made != Some((k.epoch, k.key)))
            };
            let given = group.start() > 0 || group.channels().iter().any(was_given);
            if s.previous.is_none() && given {
                // It replaced no group of this device's (a restart after
                // being left out): its keys are the ones kept from the
                // group replaced before. At epoch 0 too, where the server
                // was put back to before all of the group's changes.
                Self::keep_keys(&mut self.channels, &group);
            }
            group.delete(device)?;
        }
        s.group = s.previous.take();
        Ok(())
    }

    /// Another device replaced the slot's group, which ended for this device
    /// at `commit`: it leaves the group, keeps its keys, and joins the newest
    /// one that lets it in, by its welcome (or waits to be added). The very
    /// newest may be one that nobody can join. Returns the look for that one.
    pub(crate) fn group_replaced(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        slot: Id,
        commit: &pb::GroupCommit,
    ) -> Result<Seek, ClientError> {
        let (now, log) = (around.clock.now_ms, around.log_head());
        let s = self.slots.get_mut(&slot).expect("synced slot");
        s.rounds.over(now);
        s.out_at = Some(OutAt::of(commit));
        s.outside.replaced_at = Some(commit.epoch);
        s.outside.started_by.clear();
        if let Some(group) = s.group.take() {
            let before = group.head().map_or(0, |h| h.sequence);
            s.outside.stood_at = Some((before, commit.epoch));
            Self::keep_keys(&mut self.channels, &group);
            group.delete(around.device)?;
            out.keep(Keep::Now);
        }
        Ok(Seek::new(commit.epoch, log, false))
    }

    /// [`Groups::moved_on`] for every slot: the log went on.
    pub(crate) fn all_moved_on(&mut self, now: u64) {
        let slots: Vec<Id> = self.slots.keys().copied().collect();
        for slot in slots {
            self.moved_on(slot, now);
        }
    }

    /// Something new came that the slot's group may follow: a send or
    /// commit refused as behind is tried again now.
    pub(crate) fn moved_on(&mut self, slot: Id, now: u64) {
        if let Some(s) = self.slots.get_mut(&slot) {
            (s.refusals, s.moving) = (0, 0);
            if s.retry_at.take().is_some() {
                s.turn_at = Some(now);
            }
        }
    }

    /// The server refused the slot's send or commit as behind: what is tried
    /// next waits longer each time while that brings nothing new.
    pub(crate) fn refused_as_behind(&mut self, slot: Id, now: u64) {
        let s = self.slots.entry(slot).or_default();
        let wait = REFUSED_WAITS_MS[s.refusals.min(REFUSED_WAITS_MS.len() - 1)];
        s.refusals += 1;
        s.retry_at = (wait > 0).then_some(now + wait);
    }

    /// The server is still being given the conversation: the slot's turn
    /// comes again in a moment. Where that goes on, the person is told what
    /// it waits for.
    pub(crate) fn offer_later(&mut self, around: &Around<'_>, out: &mut Out, slot: Id) {
        let s = self.slots.entry(slot).or_default();
        s.turn_at = Some(around.clock.now_ms + MOVING_RETRY_MS);
        s.moving = s.moving.saturating_add(1);
        if s.moving == LEFT_TRIES {
            out.fail(Some(around.seen.lead(slot)), STILL_MOVING);
        }
    }

    /// Takes in what one entry changed in the groups: a channel that left a
    /// group (moved, or deleted) is no longer carried there, its keys kept
    /// for the group it moves to; a group with no channel left is dropped.
    /// Commits made before a channel moved may not be read yet, as after
    /// time away: its keys at the epochs they start are handed on too
    /// ([`Groups::hand_on_left`]), unless this device reads it no more.
    /// Returns the channels that left a group, which aren't ready any more.
    #[must_use = "these channels aren't ready any more"]
    pub(crate) fn assignment_changed(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        change: &AssignmentChange,
        sequence: u64,
    ) -> Vec<Id> {
        let mut unready = Vec::new();
        for &name in &change.started {
            self.slots.entry(name).or_default().started_at = Some(sequence);
        }
        let me = around.seen.device;
        let readers = &around.seen.replay.tracker.readers;
        let reads = |c: Id| {
            let of = readers.get(&c);
            of.is_some_and(|r| r.devices.contains_key(&me))
        };
        let slots: Vec<Id> = self.slots.keys().copied().collect();
        for slot in slots {
            let channels = around.seen.slot_channels(slot);
            let s = self.slots.get_mut(&slot).expect("listed");
            for group in [s.group.as_mut(), s.previous.as_mut()]
                .into_iter()
                .flatten()
            {
                for channel in group.channels() {
                    if channels.contains(&channel) {
                        continue;
                    }
                    let keys = group.leave(channel, sequence).unwrap_or_default();
                    let ch = self.channels.entry(channel).or_default();
                    ch.kept_keys.extend(keys);
                    unready.push(channel);
                }
                // One this device reads no more is followed no further.
                let leaving: Vec<Id> = group.leaving().map(|l| l.channel).collect();
                for channel in leaving.into_iter().filter(|&c| !reads(c)) {
                    group.uncarry(channel);
                }
            }
        }
        for name in &change.ended {
            if let Some(s) = self.slots.remove(name) {
                for group in [s.group, s.previous].into_iter().flatten() {
                    // Its state stays in the store, unused: nothing reads
                    // a group whose name holds no channel.
                    if let Err(e) = group.delete(around.device) {
                        out.fail(
                            None,
                            format!("An ended encryption group couldn't be removed ({e})."),
                        );
                    }
                }
            }
        }
        unready
    }

    /// Forgets what of the groups belonged to one connection.
    pub(crate) fn slots_disconnected(&mut self) {
        for slot in self.slots.values_mut() {
            slot.no_welcome.clear();
            slot.early.clear();
            slot.busy = false;
            slot.claims.clear();
            slot.segments_asked = None;
            slot.traced.clear();
            slot.segments_failed = 0;
            slot.refusals = 0;
            slot.retry_at = None;
        }
    }

    /// The same of each channel: keyring requests and answers belong to the
    /// connection's view; history is asked for again on the next one, which
    /// brings what was sent while this device was away.
    pub(crate) fn channels_disconnected(&mut self) {
        for channel in self.channels.values_mut() {
            channel.groups.disconnected();
        }
    }

    /// The server has no welcome for this device from the change to `group`
    /// at `epoch`: not asked about at each newer one.
    pub(crate) fn no_welcome(&mut self, slot: Id, group: Vec<u8>, epoch: u64) {
        let s = self.slots.entry(slot).or_default();
        s.no_welcome.insert((group, epoch));
    }

    /// The group in `slot` stands where this device started it: it may be
    /// nobody else's no longer.
    pub(crate) fn no_longer_alone(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().alone_with = None;
    }

    /// A member was taken out, who may have been the one that spoiled groups:
    /// one that waits to be replaced is now.
    pub(crate) fn rounds_forgotten(&mut self, now: u64) {
        for s in self.slots.values_mut() {
            if std::mem::take(&mut s.rounds).waits() {
                s.turn_at = Some(now);
            }
        }
    }
}
