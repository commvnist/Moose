//! Which group each channel is in: what replaying the log assigns, the names
//! of the shared groups standing where the reader tracker started, and what
//! follows from both and the log alone ([`Seen`]).

use moose_core::community::{ChannelKind, Community, Id, entry_hash};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_e2ee::encryption::{
    Assignment, AssignmentChange, GroupMode, Head, NamesMismatch, ReaderTracker, Readers,
};

use crate::group_names::GroupNames;
use crate::history::Replay;
use crate::pb;

pub(crate) struct Layout {
    /// Each text channel's group, as the log replays.
    assignment: Assignment,
    group_names: GroupNames,
}

impl Layout {
    pub(crate) fn new(mode: GroupMode) -> Self {
        Self {
            assignment: Assignment::new(mode),
            group_names: GroupNames::default(),
        }
    }

    /// Shared groups, named as a saved state says.
    pub(crate) fn restored(group_names: GroupNames) -> Self {
        Self {
            assignment: Assignment::new(GroupMode::Shared),
            group_names,
        }
    }

    /// Whether text channels share groups by readers here.
    pub(crate) fn shared(&self) -> bool {
        self.assignment.mode() == GroupMode::Shared
    }

    /// The server groups channels another way, and nothing is replayed yet.
    pub(crate) fn set_mode(&mut self, mode: GroupMode) {
        self.assignment = Assignment::new(mode);
    }

    /// The log is to be replayed anew under `mode`: what was assigned and
    /// named is dropped.
    pub(crate) fn reset(&mut self, mode: GroupMode) {
        self.set_mode(mode);
        self.group_names.reset_checkpoint();
    }

    /// Takes in the state after one more entry ([`Assignment::update`]).
    pub(crate) fn update(
        &mut self,
        after: &Community,
        tracker: &ReaderTracker,
        changed: &[Id],
    ) -> AssignmentChange {
        self.assignment.update(after, tracker, changed)
    }

    /// The tracker started part way, at `sequence`: the groups found there
    /// get the saved names, or wait for the server's.
    pub(crate) fn start(&mut self, sequence: u64) {
        self.group_names.start(sequence, &mut self.assignment);
    }

    /// The entry whose groups' names are waited for, if they are.
    pub(crate) fn pending(&self) -> Option<u64> {
        self.group_names.pending()
    }

    /// Takes the server's names. Returns whether they were waited for.
    pub(crate) fn accept(&mut self, groups: pb::Groups) -> Result<bool, NamesMismatch> {
        self.group_names.accept(groups, &mut self.assignment)
    }

    /// The server refused to name the groups: asks again later. Returns
    /// whether the person is to be told.
    #[must_use = "the person may have to be told"]
    pub(crate) fn refused(&mut self, now_ms: u64) -> bool {
        self.group_names.refused(now_ms)
    }

    pub(crate) fn retry_at(&self) -> Option<u64> {
        self.group_names.retry_at()
    }

    pub(crate) fn retry_due(&mut self, now_ms: u64) -> bool {
        self.group_names.retry_due(now_ms)
    }

    pub(crate) fn signed_in(&mut self) {
        self.group_names.signed_in();
    }

    /// The groups' names at `sequence`, as saved state keeps them.
    pub(crate) fn snapshot(&self, sequence: u64) -> Vec<pb::GroupNames> {
        self.group_names.snapshot(&self.assignment, sequence)
    }

    /// [`Assignment::stays_in`].
    pub(crate) fn stays_in(&self, group: Id, sequence: u64) -> Vec<(Id, Option<u64>)> {
        self.assignment.stays_in(group, sequence)
    }
}

#[cfg(test)]
impl Layout {
    pub(crate) fn assignment(&self) -> &Assignment {
        &self.assignment
    }

    pub(crate) fn set_assignment(&mut self, assignment: Assignment) {
        self.assignment = assignment;
    }

    pub(crate) fn group_names(&self) -> &GroupNames {
        &self.group_names
    }
}

/// What follows from the log alone, for this identity and device, as it
/// stands while this is held. Made anew for each use: it holds references and
/// two keys, and works nothing out.
#[derive(Clone, Copy)]
pub(crate) struct Seen<'a> {
    pub(crate) layout: &'a Layout,
    pub(crate) replay: &'a Replay,
    /// This identity.
    pub(crate) me: PublicKey,
    /// This device's key.
    pub(crate) device: PublicKey,
    /// The clock, Unix seconds.
    pub(crate) now: u64,
}

impl Seen<'_> {
    /// The readers of `channel` at log sequence `sequence`.
    pub(crate) fn readers_at(&self, channel: Id, sequence: u64) -> Option<Readers> {
        let entry = self.replay.log.get(usize::try_from(sequence).ok()?)?;
        let mut readers = self.replay.tracker.readers_at(channel, sequence)?;
        readers.head = Head {
            sequence,
            hash: entry_hash(entry),
        };
        Some(readers)
    }

    pub(crate) fn current_readers(&self, channel: Id) -> Option<Readers> {
        self.readers_at(channel, self.replay.community.as_ref()?.head_sequence)
    }

    /// The group slot that carries `channel`: in per-channel mode the
    /// channel's own, named by it; with shared groups the one the log
    /// assigns, if any (none while the groups' names are being asked for).
    pub(crate) fn slot_of(&self, channel: Id) -> Option<Id> {
        if !self.layout.shared() {
            return Some(channel);
        }
        if self.layout.pending().is_some() {
            return None;
        }
        self.layout.assignment.group_of(channel)
    }

    /// The channels the group in `slot` carries now, by the log, in id
    /// order.
    pub(crate) fn slot_channels(&self, slot: Id) -> Vec<Id> {
        if !self.layout.shared() {
            return vec![slot];
        }
        if self.layout.pending().is_some() {
            return Vec::new();
        }
        self.layout
            .assignment
            .group(slot)
            .map(|g| g.channels.iter().copied().collect())
            .unwrap_or_default()
    }

    /// The channel whose readers stand for the slot's: every channel a
    /// group carries has the same readers.
    pub(crate) fn lead(&self, slot: Id) -> Id {
        self.slot_channels(slot).first().copied().unwrap_or(slot)
    }

    /// The readers of the group in `slot` at log sequence `sequence`, as
    /// those of a channel it carried then.
    pub(crate) fn slot_readers_at(&self, slot: Id, sequence: u64) -> Option<Readers> {
        if !self.layout.shared() {
            return self.readers_at(slot, sequence);
        }
        let names = self.layout.assignment.names_at(sequence);
        let channel = *names.get(&slot)?.first()?;
        self.readers_at(channel, sequence)
    }

    /// The sequence the slot's group must be committed at, at least,
    /// before its channels open: the newest entry that changed the readers
    /// of a channel it carries, moved one into it or started it.
    pub(crate) fn slot_newest(&self, slot: Id) -> u64 {
        let readers = self
            .slot_channels(slot)
            .into_iter()
            .filter_map(|c| self.replay.tracker.newest(c))
            .max()
            .unwrap_or(0);
        let group = if self.layout.shared() {
            self.layout.assignment.group(slot).map_or(0, |g| g.newest)
        } else {
            0
        };
        readers.max(group)
    }

    /// The readers of `channel` at the log's head, if this device is one.
    /// A device that may no longer read commits nothing: MLS can't commit
    /// one's own removal, so it leaves that to other members.
    pub(crate) fn readers_with_me(&self, channel: Id) -> Option<Readers> {
        self.current_readers(channel)
            .filter(|r| r.devices.contains_key(&self.device))
    }

    pub(crate) fn can_read(&self, channel: Id) -> bool {
        let newest = self.replay.community.as_ref().map(|c| c.head_sequence);
        newest.is_some_and(|newest| {
            self.replay
                .tracker
                .read_since(channel, &self.device, newest)
        })
    }

    /// Whether this device may send in `channel`.
    pub(crate) fn may_send(&self, channel: Id) -> bool {
        self.can_read(channel)
            && self.replay.community.as_ref().is_some_and(|c| {
                c.channel_permissions(&self.me, channel, self.now)
                    .contains(Permissions::SEND_MESSAGES)
            })
    }

    /// Whether `channel` is a text channel this identity may view.
    pub(crate) fn reads_texts(&self, channel: Id) -> bool {
        self.replay.community.as_ref().is_some_and(|c| {
            c.channels
                .get(&channel)
                .is_some_and(|ch| ch.kind == ChannelKind::Text)
                && c.channel_permissions(&self.me, channel, self.now)
                    .contains(Permissions::VIEW_CHANNEL)
        })
    }

    /// The text channels this identity may view, by position then id.
    pub(crate) fn text_channel_ids(&self) -> Vec<Id> {
        let Some(c) = &self.replay.community else {
            return Vec::new();
        };
        let ids = c.channels.keys().copied();
        let mut ids: Vec<Id> = ids.filter(|&id| self.reads_texts(id)).collect();
        ids.sort_by_key(|id| (c.channels[id].position, *id));
        ids
    }

    /// Whether this member may read `channel`'s history in the log as
    /// replayed so far.
    pub(crate) fn reads_history(&self, channel: Id) -> bool {
        self.replay.community.as_ref().is_some_and(|c| {
            c.channel_permissions(&self.me, channel, self.now)
                .contains(Permissions::READ_MESSAGE_HISTORY)
        })
    }
}
