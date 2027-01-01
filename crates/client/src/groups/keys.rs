//! The channels' keys: those a group holds, and those kept for a channel
//! that no group held carries.

use std::collections::BTreeMap;

use moose_core::community::Id;
use moose_e2ee::encryption::{Device, Group, HeldKey};

use super::{Around, ChannelKeys, Groups};
use crate::out::Out;
use crate::{ClientError, Keep};

/// A channel's keys kept outside a group, as [`ChannelKeys`] says of them.
pub(crate) struct Kept<'a> {
    pub(crate) keys: &'a [HeldKey],
    pub(crate) inherited: bool,
    pub(crate) left_out: bool,
}

/// What keeping inherited keys of a channel found there.
#[must_use]
pub(crate) enum Inherited {
    /// None were kept: the channel's messages may be from before.
    First,
    /// Some were.
    More,
}

impl Groups {
    /// Whether anything is noted of `channel`.
    pub(crate) fn knows(&self, channel: Id) -> bool {
        self.channels.contains_key(&channel)
    }

    /// The channels something is noted of.
    pub(crate) fn known(&self) -> impl Iterator<Item = Id> {
        self.channels.keys().copied()
    }

    /// Notes `channel` as one to save and look after.
    pub(crate) fn know(&mut self, channel: Id) {
        self.channels.entry(channel).or_default();
    }

    /// What is kept of `channel` outside a group.
    pub(crate) fn kept(&self, channel: Id) -> Kept<'_> {
        let ch = self.channels.get(&channel);
        Kept {
            keys: ch.map_or(&[][..], |k| k.kept_keys.as_slice()),
            inherited: ch.is_some_and(|k| k.inherited),
            left_out: ch.is_some_and(|k| k.left_out),
        }
    }

    /// Keeps keys of `channel` from before a key change, for a channel no
    /// group held carries.
    pub(crate) fn inherit(&mut self, channel: Id, keys: Vec<HeldKey>) -> Inherited {
        let ch = self.channels.entry(channel).or_default();
        let first = ch.kept_keys.is_empty();
        if first {
            ch.inherited = true;
        }
        ch.kept_keys.extend(keys);
        match first {
            true => Inherited::First,
            false => Inherited::More,
        }
    }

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

    /// Leaves every group held, keeping its keys for what comes next.
    pub(crate) fn leave_all(&mut self, device: &Device, out: &mut Out) -> Result<(), ClientError> {
        for (_, s) in std::mem::take(&mut self.slots) {
            for group in [s.group, s.previous].into_iter().flatten() {
                Self::keep_keys(&mut self.channels, &group);
                group.delete(device)?;
                out.keep(Keep::Now);
            }
        }
        Ok(())
    }

    /// Hands on the keys the slot's group reached for channels on their way
    /// out of it ([`Group::leave`]): to the group that carries the channel
    /// now, else kept for it, as those held when it left were. Returns the
    /// channels whose carrying group got some.
    #[must_use = "older messages of these may open now"]
    pub(crate) fn hand_on_left(&mut self, around: &Around<'_>, out: &mut Out, slot: Id) -> Vec<Id> {
        let mut handed_on = Vec::new();
        let group = self.slots.get_mut(&slot).and_then(|s| s.group.as_mut());
        let left = group.map(Group::take_left).unwrap_or_default();
        for (channel, mut keys) in left {
            let now = around
                .seen
                .slot_of(channel)
                .and_then(|to| self.slots.get_mut(&to));
            let carrying = now.into_iter().flat_map(|s| {
                let groups = [s.group.as_mut(), s.previous.as_mut()];
                groups.into_iter().flatten()
            });
            let mut handed = false;
            for group in carrying {
                let Some(start) = group.segment_start(channel) else {
                    continue;
                };
                // From there on the channel's epochs are that group's.
                keys.retain(|k| k.epoch < start);
                group.adopt_channel_keys(channel, keys.clone());
                handed = true;
            }
            let ch = self.channels.entry(channel).or_default();
            if handed {
                handed_on.push(channel);
            } else {
                let held = |k: &HeldKey| (k.epoch, k.key);
                keys.retain(|k| !ch.kept_keys.iter().any(|h| held(h) == held(k)));
                ch.kept_keys.extend(keys);
            }
            out.keep(Keep::Now);
        }
        handed_on
    }
}
