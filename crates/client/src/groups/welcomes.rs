//! The welcomes that may let this device into a slot's group.

use moose_core::community::Id;
use moose_e2ee::encryption::{Group, Head};

use super::Groups;
use super::place::AloneWith;
use super::slot::Early;
use crate::Candidate;

impl Groups {
    /// Leaves out of `candidates` those that can't let this device in, with
    /// the log ending at `head`.
    pub(crate) fn worth_trying(
        &self,
        slot: Id,
        candidates: &mut Vec<Candidate>,
        head: Option<Head>,
    ) {
        let Some(s) = self.slots.get(&slot) else {
            return;
        };
        candidates.retain(|c| s.out_at.is_none_or(|at| c.epoch >= at.epoch));
        candidates.retain(|c| {
            let welcome = (c.group.clone(), c.epoch);
            let early = s.early.get(&welcome).map(|e| e.tried);
            !s.no_welcome.contains(&welcome) && (early.is_none() || early != head)
        });
    }

    /// This device joined `group` by the welcome of `candidate`.
    pub(crate) fn joined(&mut self, slot: Id, group: Group, candidate: &Candidate) {
        let s = self.slots.entry(slot).or_default();
        s.group = Some(group);
        s.alone_with = AloneWith::of(candidate);
        s.early.clear();
        s.unordered = false;
        s.busy = false;
        s.traced.clear();
    }

    /// The welcome of `candidate` names an entry the log, ending at `tried`,
    /// doesn't have.
    pub(crate) fn came_early(&mut self, slot: Id, candidate: Candidate, tried: Head) {
        let early = &mut self.slots.entry(slot).or_default().early;
        early.retain(|_, e| e.tried == tried || e.logged > tried.sequence);
        let logged = candidate.logged;
        let welcome = (candidate.group, candidate.epoch);
        early.insert(welcome, Early { tried, logged });
    }
}
