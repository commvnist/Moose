//! Time: what is due, and when the engine wants to be woken.

use crate::*;

impl Engine {
    /// When [`Engine::tick`] should next be called (Unix ms): requests
    /// are waiting for the rate allowance. None when nothing waits. Every
    /// time given is one that `tick` acts on, offline too: one it left
    /// standing would have the app call it without end.
    pub fn next_wakeup(&self) -> Option<u64> {
        let waiting = self.out.requests.wakeup();
        waiting
            .into_iter()
            .chain(self.catch_up_wakeup())
            .chain(self.restoring_wakeup())
            .chain(self.divergence_wakeup())
            .chain(self.missing_keys_wakeup())
            .chain(self.told_keys_wakeup())
            .chain(self.names_ask_wakeup())
            .chain(self.trust_wakeup())
            .chain(self.statuses_wakeup())
            .chain(self.calls.calls_wakeup(self.out.clock.now_ms))
            .chain(self.group_names.retry_at())
            .chain(self.messages.posts_at)
            .chain(self.session.unlisted_at.filter(|&at| at != 0))
            .chain(self.telling_wakeup())
            .chain(self.names_key_due_wakeup())
            .chain(self.renewing_wakeup())
            .chain(self.binding_wakeup())
            .chain(self.groups.slots.values().filter_map(|s| s.turn_at))
            .chain(self.groups.slots.values().filter_map(|s| s.outside.look_at))
            .chain(self.verification_wakeup().map(|at| self.waits_until(at)))
            .chain(self.sealing_wakeup())
            .min()
            .map(|at| at.saturating_sub(self.out.clock.set_back_ms))
    }

    /// Lets time pass: sends requests whose turn has come.
    pub fn tick(&mut self, now_ms: u64) {
        let verified_at = self.verification_wakeup();
        self.set_time(now_ms);
        if verified_at.is_some_and(|at| now_ms >= at) {
            // The member may send now; nothing else marks the change.
            self.out.tell(Event::CommunityChanged);
        }
        self.catch_up_tick();
        self.restoring_tick();
        self.missing_keys_tick();
        self.told_keys_tick();
        self.ask_for_names();
        self.attest_if_due();
        self.asking_tick();
        if self
            .messages
            .posts_at
            .is_some_and(|at| self.out.clock.now_ms >= at)
        {
            self.ask_posts();
        }
        self.calls_tick();
        if self.group_names.retry_due(self.out.clock.now_ms) {
            self.ask_names();
        }
        self.telling_tick();
        self.settling_tick();
        self.divergence_tick(self.out.clock.now_ms);
        if self
            .session
            .unlisted_at
            .is_some_and(|at| at != 0 && at <= self.out.clock.now_ms)
        {
            self.session.unlisted_at = None;
            self.look_unlisted();
            if self.signed_in() && self.session.unlisted_at.is_some() {
                self.session.unlisted_at = Some(0);
                self.fail(None, UNLISTED);
            }
        }
        self.names_key_due_tick();
        self.renewing_tick();
        self.binding_tick();
        self.look_outside();
        // One that is due isn't sent again after a split that dropped it.
        let (clock, now) = (self.session.server_clock, self.out.clock.now);
        self.messages
            .sent
            .retain(|t| !clock.is_due(t.text.kept_from(t.taken_at), t.text.lasting.after, now));
        let now_ms = self.out.clock.now_ms;
        let turns: Vec<Id> = self
            .groups
            .slots
            .iter_mut()
            .filter(|(_, s)| s.turn_at.is_some_and(|at| now_ms >= at))
            .map(|(&slot, s)| {
                s.turn_at = None;
                slot
            })
            .collect();
        for slot in turns {
            self.sync_slot(slot);
        }
        self.pump();
    }

    pub(crate) fn set_time(&mut self, now_ms: u64) {
        let before = self.out.clock.now_ms;
        self.out.clock.now_ms = self.waits_until(now_ms).max(before);
        self.out.clock.set_back_ms = self.out.clock.now_ms - now_ms;
        self.out.clock.now = now_ms / 1000;
        self.history.not_after(self.out.clock.now);
        self.calls
            .calls_slept(self.out.clock.now_ms - before, self.out.clock.now_ms);
        self.time_passed(self.out.clock.now_ms - before);
    }

    /// The clock as last given, Unix ms.
    pub(crate) fn clock_ms(&self) -> u64 {
        self.out.clock.now_ms - self.out.clock.set_back_ms
    }

    /// When the clock says `at` (Unix ms), as waits count (`now_ms`).
    pub(crate) fn waits_until(&self, at: u64) -> u64 {
        self.out.clock.waits_until(at)
    }
}
