//! The step a slot runs: one at a time, and what asks for another, or
//! waits for its time.

use moose_core::community::Id;

use super::Groups;
use crate::{KEYS_TRIES, LEFT_TRIES, MOVING_RETRY_MS, WELCOME_SEARCH};

/// The commits a step of a slot goes on by.
#[must_use]
pub(crate) enum NextCommits {
    /// Those from `epoch` on, at most `limit` (0 for all).
    From { epoch: u64, limit: u32 },
    /// A look for the way in, from where this device came to be out.
    Look,
}

impl Groups {
    /// Begins a step of the slot at `now` (ms); not while one runs, or while
    /// it waits to try again, which is noted.
    #[must_use]
    pub(crate) fn begins_step(&mut self, slot: Id, now: u64) -> bool {
        let s = self.slots.entry(slot).or_default();
        if s.busy {
            s.again = true;
            return false;
        }
        if s.retry_at.is_some_and(|at| now < at) {
            s.turn_at = s.retry_at;
            return false;
        }
        s.retry_at = None;
        s.busy = true;
        s.again = false;
        true
    }

    /// Where this device's step of the slot goes on. In no group it looks for
    /// a welcome.
    pub(crate) fn next_commits(&mut self, slot: Id) -> NextCommits {
        let s = self.slots.entry(slot).or_default();
        s.seek = None;
        if let Some(group) = &s.group {
            let epoch = group.epoch();
            NextCommits::From { epoch, limit: 0 }
        } else if s.out_at.is_some() {
            NextCommits::Look
        } else {
            // Once it was looked through before, from the group that stands.
            let (start, epoch) = s.seen;
            let from = if epoch.saturating_sub(start) <= WELCOME_SEARCH {
                start
            } else {
                0
            };
            NextCommits::From {
                epoch: from,
                limit: WELCOME_SEARCH as u32,
            }
        }
    }

    /// The slot's step ended; whether another sync was asked for meanwhile.
    #[must_use]
    pub(crate) fn step_done(&mut self, slot: Id) -> bool {
        let s = self.slots.entry(slot).or_default();
        s.busy = false;
        s.again
    }

    /// The slot's step ended.
    pub(crate) fn step_over(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().busy = false;
    }

    /// Takes back [`Groups::sync_again`]: the sync that follows now covers
    /// it.
    pub(crate) fn sync_covered(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().again = false;
    }

    /// A step of the slot starts, without a look at what waits.
    pub(crate) fn take_step(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().busy = true;
    }

    /// Something happened that the step may have missed: the slot is synced
    /// again.
    pub(crate) fn sync_again(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().again = true;
    }

    /// The slot is looked at again at `at` (ms), unless sooner.
    pub(crate) fn look_again(&mut self, slot: Id, at: u64) {
        let s = self.slots.entry(slot).or_default();
        s.turn_at = s.turn_at.or(Some(at));
    }

    /// The slot is looked at again by `at` (ms), or sooner.
    pub(crate) fn look_by(&mut self, slot: Id, at: u64) {
        let s = self.slots.entry(slot).or_default();
        s.turn_at = Some(s.turn_at.map_or(at, |turn| turn.min(at)));
    }

    /// The server took a message sealed in the slot's group.
    pub(crate) fn send_went(&mut self, slot: Id) {
        let s = self.slots.entry(slot).or_default();
        (s.busy, s.left, s.moving) = (false, 0, 0);
    }

    /// The server held a message back, by slow mode or the allowance of
    /// texts.
    pub(crate) fn send_slowed(&mut self, slot: Id) {
        let s = self.slots.entry(slot).or_default();
        (s.busy, s.left) = (false, 0);
    }

    /// Whether a keyring message the server failed at is tried again, and
    /// when.
    pub(crate) fn tries_keys_again(&mut self, slot: Id, now: u64) -> bool {
        let s = self.slots.entry(slot).or_default();
        if s.left >= KEYS_TRIES {
            return false;
        }
        s.left += 1;
        s.turn_at = Some(now + MOVING_RETRY_MS);
        true
    }

    /// Whether a message is offered again though the server says that the
    /// conversation left it.
    pub(crate) fn tries_left_again(&mut self, slot: Id) -> bool {
        let s = self.slots.entry(slot).or_default();
        if s.left >= LEFT_TRIES {
            return false;
        }
        s.left += 1;
        true
    }

    /// The refusal is the message's to bear: the count starts anew.
    pub(crate) fn left_told(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().left = 0;
    }
}
