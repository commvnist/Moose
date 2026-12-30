//! Coordinates reader replay and shared-group naming before Engine loads state.

use crate::group_names::{Checkpoint, GroupNames};
use crate::pb;

pub(super) struct RestorePlan {
    pub(super) replay_from: u64,
    pub(super) naming: NamingCheckpoint,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum NamingCheckpoint {
    PerChannel,
    /// Replay from zero. The first entry listing this device may be later.
    FirstRead(Option<Checkpoint>),
    Saved(Checkpoint),
    /// Fetch names when the tracker starts, using the sequence it observes.
    Fetch,
}

impl RestorePlan {
    pub(super) fn prepare(state: &pb::ClientState) -> Self {
        let replay_from = replay_stays_from(state.replay_from, &state.channel_stays);
        let naming = if !state.shared_groups {
            NamingCheckpoint::PerChannel
        } else if replay_from == 0 {
            // Old and new snapshots can name the first readable checkpoint
            // even when their replay limit is zero. Check it during replay.
            let saved = (state.names_at > 0).then(|| Checkpoint::from_snapshot(state));
            NamingCheckpoint::FirstRead(saved)
        } else if state.names_at == replay_from {
            NamingCheckpoint::Saved(Checkpoint::from_snapshot(state))
        } else {
            // Older snapshots could save names at a later group head than
            // the channel-key history requires.
            NamingCheckpoint::Fetch
        };
        Self {
            replay_from,
            naming,
        }
    }
}

impl NamingCheckpoint {
    pub(super) fn shared(self) -> Option<GroupNames> {
        let saved = match self {
            Self::PerChannel => return None,
            Self::FirstRead(saved) => saved,
            Self::Saved(saved) => Some(saved),
            Self::Fetch => None,
        };
        Some(GroupNames::restored(saved))
    }
}

/// Key sharing also needs the readers under the heads of older channel keys.
pub(super) fn replay_stays_from(from: u64, stays: &[pb::ChannelStay]) -> u64 {
    stays
        .iter()
        .flat_map(|channel| &channel.stood)
        .filter(|stood| stood.keys.len() >= 32 && stood.head_hash.len() == 32)
        .fold(from, |from, stood| from.min(stood.head))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_prepares_the_naming_checkpoint_with_reader_history() {
        let mut state = pb::ClientState {
            replay_from: 12,
            names_at: 12,
            names: vec![pb::GroupNames {
                group: 3,
                channels: vec![8],
            }],
            channel_stays: vec![pb::ChannelStay {
                stood: vec![
                    pb::StoodUnder {
                        head: 7,
                        head_hash: vec![0; 32],
                        keys: vec![0; 32],
                        ..Default::default()
                    },
                    pb::StoodUnder {
                        head: 1,
                        head_hash: vec![0; 31],
                        keys: vec![0; 32],
                        ..Default::default()
                    },
                    pb::StoodUnder {
                        head: 2,
                        head_hash: vec![0; 32],
                        keys: vec![0; 31],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let plan = RestorePlan::prepare(&state);
        assert_eq!(plan.replay_from, 7);
        assert_eq!(plan.naming, NamingCheckpoint::PerChannel);

        state.shared_groups = true;
        assert_eq!(RestorePlan::prepare(&state).naming, NamingCheckpoint::Fetch);
        state.names_at = 0;
        assert_eq!(RestorePlan::prepare(&state).naming, NamingCheckpoint::Fetch);
        state.names_at = 7;
        assert_eq!(
            RestorePlan::prepare(&state).naming,
            NamingCheckpoint::Saved(Checkpoint::from_snapshot(&state))
        );

        state.replay_from = 0;
        assert_eq!(
            RestorePlan::prepare(&state).naming,
            NamingCheckpoint::FirstRead(Some(Checkpoint::from_snapshot(&state)))
        );
        state.names_at = 0;
        let plan = RestorePlan::prepare(&state);
        assert_eq!(plan.replay_from, 0);
        assert_eq!(plan.naming, NamingCheckpoint::FirstRead(None));
    }
}
