//! Going on with the server's log where it parts from this device's: a second
//! engine is built on that log, takes along what the app set, and replaces
//! this one.
//!
//! This is the engine's own, as no module outlives it. What the server lacks
//! and whether to go on without it is `restoring`'s to find, and the person's
//! to say.

use crate::groups::opened;
use crate::restoring::lacking::Chosen;
use crate::*;

impl Engine {
    /// The person goes on with the server's own log, `side` from where it parts
    /// from this one: this engine is rebuilt on the log up to there and on with
    /// `side`, raising [`Event::Superseded`]. What waits to be sent, what is
    /// being written and what was read stay. False, changing nothing, where
    /// `side` doesn't follow on from this log, or this log holds it already.
    pub(crate) fn go_on_with(&mut self, side: Vec<Signed>, chosen: Chosen) -> bool {
        let Some((base, previous_hash)) = side.first().and_then(decode_entry).and_then(|e| {
            let base = usize::try_from(e.sequence.checked_sub(1)?).ok()?;
            Some((base, e.previous_hash))
        }) else {
            return false;
        };
        let last = self.replay.log.get(base).map(entry_hash);
        if last.is_none_or(|hash| hash.as_slice() != previous_hash.as_slice()) {
            return false;
        }
        let lost: Vec<Signed> = self.replay.log.iter().skip(base + 1).cloned().collect();
        if lost.first().map(entry_hash) == side.first().map(entry_hash) {
            return false;
        }
        let Ok(mut rebuilt) = Community::replay(&self.replay.log[..=base]) else {
            return false;
        };
        if side.iter().any(|e| rebuilt.apply(e).is_err()) {
            return false;
        }
        let Ok(mut state) = pb::ClientState::decode(self.snapshot().as_slice()) else {
            return false;
        };
        state.log.truncate(base + 1);
        state.changes_landed.retain(|&at| at <= base as u64);
        // What the server's log holds from there is new here.
        opened::goes_on_otherwise(&mut state, base as u64);
        state.log.extend(side.iter().cloned());
        if !lost.is_empty() {
            state.replay_from = state.replay_from.min(base as u64);
            if state.names_at > base as u64 {
                state.names_at = 0;
                state.names.clear();
            }
        }
        // Nor do commits that are lost say anything of the server's groups.
        state.groups_left.clear();
        let Ok(mut next) = Self::restore(&state.encode_to_vec(), self.server_name()) else {
            return false;
        };
        next.set_time(self.clock_ms());
        // A group that went on past there can't follow the server's.
        next.let_go_of_groups_past(base as u64);
        next.set_fetching_entries(false);
        next.keep_what_the_app_set(self);
        // The server ended the tokens of before as it was put back.
        next.sealing_moved();
        next.deletions_were_lost(&lost);
        next.out.tell_after(&mut self.out);
        next.out.tell(Event::Superseded);
        for again in chosen.again {
            let mut again = next.made_now(again);
            // Of the whole log, which `next` reads on in once it has the
            // groups' names.
            if let Some(made) = &mut again.made {
                (made.on, made.hash) = (rebuilt.head_sequence, rebuilt.head_hash);
            }
            next.changes_mut().push_back(again);
        }
        for message in chosen.left {
            next.out.tell(Event::ChangeLost { message });
        }
        next.keep(Keep::State);
        *self = next;
        true
    }

    /// What the app sets once, as it starts an engine, and no snapshot holds,
    /// goes on as `before` had it.
    fn keep_what_the_app_set(&mut self, before: &mut Self) {
        self.session
            .set_profile_key(before.session.take_profile_key());
        self.keep_app_set_names(before);
        self.open_channel = before.open_channel;
        self.outbox.goes_on_as(&mut before.outbox);
        self.history.goes_on_as(&before.history);
        self.presence.goes_on_as(&before.presence);
    }
}
