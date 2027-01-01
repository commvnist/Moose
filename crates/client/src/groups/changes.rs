//! What a change of a slot's group, or of the log, does to the groups held.

use moose_core::community::Id;
use moose_e2ee::encryption::Device;
use moose_proto::v1 as pb;

use super::place::{OutAt, Seek};
use super::{Around, Groups};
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
