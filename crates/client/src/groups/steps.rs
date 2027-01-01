//! The step a slot runs: one at a time, and what asks for another, or
//! waits for its time.

use moose_core::community::Id;

use super::Groups;

impl Groups {
    /// The slot's step ended.
    pub(crate) fn step_over(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().busy = false;
    }

    /// Takes back [`Groups::sync_again`]: the sync that follows now covers
    /// it.
    pub(crate) fn sync_covered(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().again = false;
    }
}
