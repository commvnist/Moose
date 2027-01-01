//! What a slot's group lacks of the channels the log places there, and what
//! to ask the server about it.

use moose_core::community::Id;
use moose_e2ee::encryption::LeavingChannel;
use moose_proto::v1 as pb;

use super::{Around, Groups};
use crate::{Request, SEGMENTS_FAILED_WAITS_MS};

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

    /// The segments of the channels `slot`'s group carries now, or of one
    /// channel from its first: each channel the log places there that the
    /// group doesn't carry yet is carried from where its segment starts,
    /// with the keys it held, and one that moved out since gives its keys up
    /// to there. A segment is taken only for a channel the log places in
    /// the group: the server can delay a channel, never move it.
    /// Returns the channels the group took.
    #[must_use = "the engine tells where this device stands there, and saves"]
    pub(crate) fn place(
        &mut self,
        around: &Around<'_>,
        slot: Id,
        segments: &[pb::Segment],
    ) -> Vec<Id> {
        let channels = around.seen.slot_channels(slot);
        let lacks = self.lacks(around, slot);
        let Some(group) = self.slots.get_mut(&slot).and_then(|s| s.group.as_mut()) else {
            return Vec::new();
        };
        let carried = group.channels();
        let epoch = group.epoch();
        let current = segments.iter().filter(|s| {
            s.group == slot
                && s.ended_at_head == 0
                && channels.contains(&s.channel)
                && !carried.contains(&s.channel)
        });
        // The one that ran at the group's epoch, where that is over.
        let past = lacks.iter().filter_map(|&(channel, until)| {
            let at = |s: &pb::Segment| {
                let run = epoch.checked_sub(s.group_start)?;
                s.channel_start.checked_add(run)
            };
            let of = || segments.iter().filter(|s| s.channel == channel);
            let ran = of().find(|s| {
                let next = of().map(|n| n.channel_start);
                let next = next.filter(|n| *n > s.channel_start).min();
                // A channel's run in a group it left stands open until the
                // next one carries it.
                s.group == slot
                    && (s.ended_at_head != 0 || until.is_some())
                    && at(s).is_some_and(|e| next.is_none_or(|n| e < n))
            })?;
            Some((ran, until))
        });
        let mut taken = vec![];
        for (segment, until) in current.map(|s| (s, None)).chain(past) {
            if let Some(until) = until {
                group.follow_leaving(LeavingChannel {
                    channel: segment.channel,
                    channel_start: segment.channel_start,
                    group_start: segment.group_start,
                    until,
                });
                continue;
            }
            let ch = self.channels.entry(segment.channel).or_default();
            group.carry(
                segment.channel,
                segment.channel_start,
                segment.group_start,
                std::mem::take(&mut ch.kept_keys),
            );
            ch.inherited = false;
            ch.left_out = false;
            taken.push(segment.channel);
        }
        taken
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

    /// The server answered about the slot's segments.
    pub(crate) fn segments_came(&mut self, slot: Id) {
        if let Some(s) = self.slots.get_mut(&slot) {
            s.segments_failed = 0;
        }
    }

    /// Whether a question the server failed at is asked again.
    pub(crate) fn asks_segments_again(&self, slot: Id) -> bool {
        let failed = self.slots.get(&slot).map(|s| s.segments_failed);
        failed.is_some_and(|n| n < SEGMENTS_FAILED_WAITS_MS.len())
    }

    /// The server failed at a question about the slot's segments: when it is
    /// asked again ([`Groups::asks_segments_again`]).
    pub(crate) fn segments_failed(&mut self, slot: Id, now: u64) -> u64 {
        let s = self.slots.get_mut(&slot).expect("checked above");
        let at = now + SEGMENTS_FAILED_WAITS_MS[s.segments_failed];
        s.segments_failed += 1;
        at
    }
}
