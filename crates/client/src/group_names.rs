//! Names for the shared groups standing where the reader tracker started.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::encryption::{Assignment, NamesMismatch};

use crate::{Id, pb};

const RETRY_MS: u64 = 1_000;
pub(super) const RETRY_MAX_MS: u64 = 60_000;
const TOLD_AFTER: u32 = 3;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Checkpoint {
    sequence: u64,
    names: BTreeMap<Id, BTreeSet<Id>>,
}

impl Checkpoint {
    pub(super) fn from_snapshot(state: &pb::ClientState) -> Self {
        Self {
            sequence: state.names_at,
            names: state
                .names
                .iter()
                .map(|g| (g.group, g.channels.iter().copied().collect()))
                .collect(),
        }
    }
}

#[derive(Default)]
pub(super) struct GroupNames {
    saved: Option<Checkpoint>,
    pending: Option<u64>,
    refused: u32,
    retry_at: Option<u64>,
}

impl GroupNames {
    pub(super) fn restored(saved: Option<Checkpoint>) -> Self {
        Self {
            saved,
            ..Self::default()
        }
    }

    pub(super) fn pending(&self) -> Option<u64> {
        self.pending
    }

    /// Use a saved map only where it matches the actual replay checkpoint
    /// and the groups reconstructed there. Otherwise entries wait for names.
    pub(super) fn start(&mut self, sequence: u64, assignment: &mut Assignment) {
        if let Some(saved) = self.saved.take()
            && saved.sequence == sequence
            && assignment.rename(&saved.names).is_ok()
        {
            return;
        }
        self.pending = Some(sequence);
    }

    /// A reply resumes replay only if it names exactly the current groups.
    pub(super) fn accept(
        &mut self,
        groups: pb::Groups,
        assignment: &mut Assignment,
    ) -> Result<bool, NamesMismatch> {
        if self.pending.is_none() {
            return Ok(false);
        }
        let names = groups
            .groups
            .into_iter()
            .map(|g| (g.group, g.channels.into_iter().collect()))
            .collect();
        assignment.rename(&names)?;
        *self = Self::default();
        Ok(true)
    }

    /// Schedule another request and report whether the refusal should be shown.
    pub(super) fn refused(&mut self, now_ms: u64) -> bool {
        self.refused = self.refused.saturating_add(1);
        let wait = RETRY_MS
            .saturating_mul(1 << self.refused.min(6))
            .min(RETRY_MAX_MS);
        self.retry_at = Some(now_ms + wait);
        self.refused == TOLD_AFTER
    }

    pub(super) fn retry_at(&self) -> Option<u64> {
        self.retry_at
    }

    pub(super) fn retry_due(&mut self, now_ms: u64) -> bool {
        let due = self.retry_at.is_some_and(|at| now_ms >= at);
        if due {
            self.retry_at = None;
        }
        due
    }

    pub(super) fn signed_in(&mut self) {
        self.retry_at = None;
    }

    pub(super) fn reset_checkpoint(&mut self) {
        self.pending = None;
        self.saved = None;
    }

    pub(super) fn snapshot(&self, assignment: &Assignment, sequence: u64) -> Vec<pb::GroupNames> {
        if self.pending.is_some() || sequence == 0 {
            return Vec::new();
        }
        assignment
            .names_at(sequence)
            .into_iter()
            .map(|(group, channels)| pb::GroupNames {
                group,
                channels: channels.into_iter().collect(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use moose_core::encryption::GroupMode;

    use super::*;

    #[test]
    fn only_a_saved_map_for_the_reconstructed_checkpoint_is_used() {
        let read = crate::names::names_keys::Read::owned();
        let sequence = read.log().head_sequence;
        let channel = read.channel;
        for (saved_at, saved_channel, pending) in [
            (sequence, channel, None),
            (sequence + 1, channel, Some(sequence)),
            (sequence, channel + 1, Some(sequence)),
        ] {
            let mut assignment = Assignment::new(GroupMode::Shared);
            assignment.update(read.log(), read.e.tracker(), &[channel]);
            let saved = Checkpoint {
                sequence: saved_at,
                names: BTreeMap::from([(99, BTreeSet::from([saved_channel]))]),
            };
            let mut names = GroupNames::restored(Some(saved));
            names.start(sequence, &mut assignment);
            assert_eq!(names.pending(), pending);
            let offered = pb::Groups {
                groups: vec![pb::GroupChannels {
                    group: 99,
                    channels: vec![channel],
                }],
            };
            assert_eq!(
                names.accept(offered, &mut assignment).unwrap(),
                pending.is_some()
            );
            assert_eq!(names.pending(), None);
            assert_eq!(assignment.group_of(channel), Some(99));
        }
    }
}
