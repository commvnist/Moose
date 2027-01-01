//! Going over to another side of a split of the log: a second engine is built
//! on that side, takes along what the app set, and replaces this one.
//!
//! This is the engine's own, not divergence's, as no module outlives it. What
//! is given back or settled afterwards is divergence's.

use crate::divergence::lacking;
use crate::groups::opened;
use crate::*;

impl Engine {
    /// Gives way to `side`, the side of a split of this conversation's log
    /// that its server says won against the copy this engine follows, by
    /// the rule a failover settles splits by (the server stored it, and
    /// refuses writes), once the same rule picks it against this log too:
    /// this engine is rebuilt on the log up to the entry the side split
    /// at followed by the side's entries, then follows the hub that log
    /// names, raising [`Event::Superseded`]. Its own texts that copy took
    /// after the side's `messages_after` are sent again; where the side
    /// starts with a failover, the entries this log took after the split
    /// are carried over once caught up ([`Engine::carry_lost_branch`]).
    /// A log that doesn't reach the split yet settles it once caught up.
    /// False, changing nothing, where the side doesn't follow on from
    /// this log, this log holds it already, or the rule keeps this log's
    /// side.
    ///
    /// A side the old hub won by refusing a failover (`side.refused`) is
    /// given way to whatever the rule picks, but only where this log holds
    /// that failover right after the split and the failover named this
    /// engine's hub: so only the failover's own server, which could refuse
    /// this log's writes anyway, undoes it, and only back to the hub the
    /// log named before it.
    pub(crate) fn give_way(&mut self, side: pb::Superseded) -> bool {
        self.goes_over_to(side, None)
    }

    /// The person goes on with the hub's own log, `side` from where it parts
    /// from this one, though no rule says that it counts.
    pub(crate) fn go_on_with(&mut self, side: pb::Superseded, chosen: lacking::Chosen) -> bool {
        self.goes_over_to(side, Some(chosen))
    }

    pub(crate) fn goes_over_to(
        &mut self,
        side: pb::Superseded,
        chosen: Option<lacking::Chosen>,
    ) -> bool {
        let Some(from) = side.refused.as_ref().or(side.entries.first()) else {
            return false;
        };
        let Some((base, reaches, previous_hash)) = decode_entry(from).and_then(|e| {
            let (base, reaches) = split_at::<usize>(e.sequence, side.refused.is_some())?;
            Some((base, reaches, e.previous_hash))
        }) else {
            return false;
        };
        if self.replay.log.len() <= reaches {
            // Settled once the log reaches the split.
            self.divergence.waits_for_split(side);
            return false;
        }
        if entry_hash(&self.replay.log[base]).as_slice() != previous_hash.as_slice() {
            return false;
        }
        let lost: Vec<Signed> = self.replay.log.iter().skip(base + 1).cloned().collect();
        if let Some(first) = side.entries.first()
            && lost.first().map(entry_hash) == Some(entry_hash(first))
        {
            return false;
        }
        let Ok(at_fork) = Community::replay(&self.replay.log[..=base]) else {
            return false;
        };
        match &side.refused {
            Some(refused) => {
                if lost.first().map(entry_hash) != Some(entry_hash(refused))
                    || !self.failover_to_hub(refused)
                {
                    return false;
                }
            }
            None => {
                if !lost.is_empty()
                    && chosen.is_none()
                    && moose_core::community::winning_side(&at_fork, &lost, &side.entries)
                        != Some(moose_core::community::Side::Theirs)
                {
                    return false;
                }
            }
        }
        let mut rebuilt = at_fork;
        if side.entries.iter().any(|e| rebuilt.apply(e).is_err()) {
            return false;
        }
        // The hub the rebuilt log names; one that names none is on the
        // server it was founded on, which no entry names: the server the
        // lost failover left (its signer's own report names it), else the
        // one this engine treats as its hub.
        let (to_domain, to_space) = match rebuilt.hub {
            Some(hub) => (hub.domain.to_string(), hub.space),
            None if chosen.is_some() => (self.hub_name().to_owned(), self.hub_space()),
            None => match lost.first().and_then(left_by_failover) {
                Some(domain) => (domain, side.space),
                None if lost.is_empty() => (self.hub_name().to_owned(), self.hub_space()),
                None => return false,
            },
        };
        let Ok(mut state) = pb::ClientState::decode(self.snapshot().as_slice()) else {
            return false;
        };
        state.log.truncate(base + 1);
        state.changes_landed.retain(|&at| at <= base as u64);
        // What the winning side holds is new here.
        opened::on_another_side(&mut state, base as u64);
        state.log.extend(side.entries.iter().cloned());
        if !lost.is_empty() {
            state.replay_from = state.replay_from.min(base as u64);
            if state.names_at > base as u64 {
                state.names_at = 0;
                state.names.clear();
            }
        }
        // Nor do the losing side's commits say anything of the hub's groups.
        state.groups_left.clear();
        state.space = to_space;
        let Ok(mut next) = Self::restore(&state.encode_to_vec(), &to_domain) else {
            return false;
        };
        next.set_time(self.clock_ms());
        let failover = side.refused.is_none() && side.entries.first().is_some_and(is_failover);
        next.divergence
            .lost_a_side(&lost, failover, chosen.is_some());
        // A group that went on on the losing side can't follow the winner's.
        next.let_go_of_groups_past(base as u64);
        // The texts the losing copy took after the split are gone with it;
        // their files too, so they go again as text alone.
        next.set_fetching_entries(false);
        next.keep_what_the_app_set(self);
        next.gave_way(&self.here(), &self.moves(), base as u64 + 1, &lost);
        next.out.tell_after(&mut self.out);
        next.out.tell(Event::Superseded {
            domain: to_domain,
            space: to_space,
        });
        let chosen = chosen.unwrap_or_default();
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
    pub(crate) fn keep_what_the_app_set(&mut self, before: &mut Self) {
        self.session
            .set_profile_key(before.session.take_profile_key());
        self.keep_app_set_names(before);
        let relays = before.session.relays_posts();
        self.session.set_relays(relays);
        self.open_channel = before.open_channel;
        self.outbox.goes_on_as(&mut before.outbox);
        self.history.goes_on_as(&before.history);
        self.presence.goes_on_as(&before.presence);
    }
}
