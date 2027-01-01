//! What a slot's group lacks of the channels the log places there, and what
//! to ask the server about it.

use moose_core::community::Id;
use moose_proto::v1 as pb;

use super::{Around, Groups};
use crate::Request;

impl Groups {
    /// With shared groups: the channels the slot's group ran for where it
    /// stands, by the log, whose segment there isn't known: a group is joined
    /// without any, and a channel is placed in one, or moved out of it again,
    /// while this device is away. Each comes with the entry that took it out
    /// since, if one did. Only channels this device has read ever since that
    /// point: what it stopped reading in between, it gets no keys of.
    pub(crate) fn lacks(&self, around: &Around<'_>, slot: Id) -> Vec<(Id, Option<u64>)> {
        let Some(s) = self.slots.get(&slot).filter(|_| around.seen.shared()) else {
            return Vec::new();
        };
        let ordered = s.group.as_ref().filter(|_| !s.unordered);
        let Some(group) = ordered.filter(|_| around.seen.layout.pending().is_none()) else {
            return Vec::new();
        };
        let head = group.head().map_or(0, |h| h.sequence);
        let me = around.seen.device;
        let mut stays = around.seen.layout.stays_in(slot, head);
        stays.retain(|&(channel, until)| {
            let known = match until {
                None => group.channel_epoch(channel).is_some(),
                Some(until) => group
                    .leaving()
                    .any(|l| (l.channel, l.until) == (channel, until)),
            };
            !known && around.seen.replay.tracker.read_since(channel, &me, head)
        });
        stays
    }

    /// What to ask the server for the channels the slot's group lacks
    /// ([`Groups::lacks`]), if it wasn't asked yet: where each channel the
    /// group carries starts, once per group epoch; then, for one that
    /// doesn't say of (the group was replaced since, or the channel moved
    /// out), that channel's whole run.
    pub(crate) fn ask_segments(
        &mut self,
        around: &Around<'_>,
        slot: Id,
    ) -> Option<(Option<Id>, Request)> {
        let lacks = self.lacks(around, slot);
        let channel = around.seen.lead(slot);
        let s = self.slots.get_mut(&slot)?;
        let epoch = s.group.as_ref()?.epoch();
        let (of, request) =
            if lacks.iter().any(|(_, until)| until.is_none()) && s.segments_asked != Some(epoch) {
                s.segments_asked = Some(epoch);
                (
                    None,
                    pb::GetSegments {
                        channel,
                        group: slot,
                    },
                )
            } else {
                let next = lacks.into_iter().find(|l| s.traced.insert(*l))?;
                let (channel, _) = next;
                (Some(channel), pb::GetSegments { channel, group: 0 })
            };
        Some((of, Request::GetSegments(request)))
    }
}
