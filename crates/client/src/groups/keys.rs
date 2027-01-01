//! The channels' keys: those a group holds, and those kept for a channel
//! that no group held carries.

use std::collections::BTreeMap;

use moose_core::community::Id;
use moose_e2ee::encryption::{Group, HeldKey};

use super::{ChannelKeys, Groups};

impl Groups {
    /// Every epoch key held, by channel ([`crate::Engine::epoch_keys`]).
    pub(crate) fn epoch_keys(&self) -> BTreeMap<Id, Vec<HeldKey>> {
        let mut all: BTreeMap<Id, Vec<HeldKey>> = BTreeMap::new();
        for (&channel, ch) in &self.channels {
            if !ch.kept_keys.is_empty() {
                all.entry(channel)
                    .or_default()
                    .extend(ch.kept_keys.iter().cloned());
            }
        }
        for group in self.slots.values().filter_map(|s| s.group.as_ref()) {
            for channel in group.channels() {
                let keys = group.channel_keys(channel);
                if !keys.is_empty() {
                    all.entry(channel).or_default().extend(keys);
                }
            }
        }
        all
    }

    /// Keeps the keys `group` holds for each channel it carries, for the
    /// group that carries the channel next, which went on without this
    /// device ([`ChannelKeys::left_out`]).
    pub(crate) fn keep_keys(channels: &mut BTreeMap<Id, ChannelKeys>, group: &Group) {
        for channel in group.channels() {
            let ch = channels.entry(channel).or_default();
            ch.kept_keys.extend(group.channel_keys(channel));
            ch.left_out = true;
        }
    }

    /// Gives `group` the keys kept for the channels it carries.
    pub(crate) fn takes_kept_keys(&mut self, group: &mut Group) {
        for channel in group.channels() {
            let ch = self.channels.entry(channel).or_default();
            group.adopt_channel_keys(channel, std::mem::take(&mut ch.kept_keys));
            (ch.inherited, ch.left_out) = (false, false);
        }
    }

    /// The channels the slot's group carries, by what this device knows.
    pub(crate) fn slot_carries(&self, slot: Id) -> Vec<Id> {
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
        group.map(Group::channels).unwrap_or_default()
    }
}
