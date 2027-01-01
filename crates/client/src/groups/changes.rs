//! What a change of a slot's group, or of the log, does to the groups held.

use moose_core::community::Id;
use moose_e2ee::encryption::Device;

use super::Groups;
use crate::ClientError;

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
