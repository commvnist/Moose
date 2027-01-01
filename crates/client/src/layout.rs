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
    /// The log's document of this identity lists this device.
    pub(crate) fn lists_this_device(&self) -> bool {
        self.replay
            .community
            .as_ref()
            .and_then(|c| c.members.get(&self.me))
            .is_some_and(|m| {
                m.identity
                    .document()
                    .devices
                    .iter()
                    .any(|d| d.device_key == self.device)
            })
    }

    /// Whether text channels share groups by readers here.
    pub(crate) fn shared(&self) -> bool {
        self.layout.shared()
    }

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
        if !self.shared() {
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
        if !self.shared() {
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
        if !self.shared() {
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
        let group = if self.shared() {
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use moose_core::address::Address;
    use moose_core::community::{Effect, sign_entry};
    use moose_core::identity::{
        DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
    };
    use moose_core::keys::SigningKey;
    use moose_proto::v1::community_entry::Change;

    use super::*;

    /// A community of one with two text channels, replayed by a tracker that
    /// starts at its head, as one that skips a long log does.
    fn started_part_way(
        owner: &SigningKey,
        device: PublicKey,
        mode: GroupMode,
    ) -> (Layout, Replay, [Id; 2]) {
        let certificate = issue_device_certificate(owner, device, "Laptop", 1);
        let document = sign_document(
            owner,
            &DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![certificate],
                revoked: vec![],
                version: 1,
            },
        );
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(document),
            ..Default::default()
        });
        let mut log = vec![sign_entry(owner, 0, None, 1_000, found)];
        let (mut community, _) = Community::found(&log[0]).unwrap();
        for name in ["general", "random"] {
            let channel = Change::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Text.into(),
                name: name.into(),
                ..Default::default()
            });
            let (next, head) = (community.head_sequence + 1, Some(community.head_hash));
            log.push(sign_entry(owner, next, head, 1_000, channel));
            community.apply(log.last().unwrap()).unwrap();
        }
        let mut tracker = ReaderTracker::with_history();
        let changed = tracker.observe(&community, &Effect::AccessChanged, &|_| None);
        let mut layout = Layout::new(mode);
        layout.update(&community, &tracker, &changed);
        let replay = Replay {
            log,
            community: Some(community),
            tracker,
            log_moved: false,
        };
        (layout, replay, [1, 2])
    }

    fn seen<'a>(
        layout: &'a Layout,
        replay: &'a Replay,
        me: PublicKey,
        device: PublicKey,
    ) -> Seen<'a> {
        Seen {
            layout,
            replay,
            me,
            device,
            now: 1_000,
        }
    }

    #[test]
    fn a_channel_is_in_no_shared_group_until_the_groups_have_their_names() {
        let owner = SigningKey::generate();
        let (me, device) = (owner.public(), SigningKey::generate().public());
        let (mut layout, replay, [first, second]) =
            started_part_way(&owner, device, GroupMode::Shared);
        let sequence = replay.community.as_ref().unwrap().head_sequence;
        let here = seen(&layout, &replay, me, device);
        let slot = here.slot_of(first).expect("a group");
        assert_eq!(here.slot_channels(slot), [first, second]);

        layout.start(sequence);
        assert_eq!(layout.pending(), Some(sequence));
        let here = seen(&layout, &replay, me, device);
        assert_eq!(here.slot_of(first), None);
        assert!(here.slot_channels(slot).is_empty());
        // Who reads and sends doesn't hang on the names.
        assert_eq!(here.text_channel_ids(), [first, second]);
        assert!(here.may_send(first) && here.reads_history(first));
        let other = SigningKey::generate().public();
        assert!(!seen(&layout, &replay, me, other).can_read(first));
        assert!(!seen(&layout, &replay, other, device).may_send(first));
        assert!(layout.snapshot(sequence).is_empty());

        let named = pb::Groups {
            groups: vec![pb::GroupChannels {
                group: 99,
                channels: vec![first, second],
            }],
        };
        assert_eq!(layout.accept(named.clone()), Ok(true));
        assert_eq!(layout.accept(named), Ok(false));
        let here = seen(&layout, &replay, me, device);
        assert_eq!(here.slot_of(second), Some(99));
        assert_eq!(here.lead(99), first);
        let saved = layout.snapshot(sequence).into_iter();
        let saved: BTreeMap<_, _> = saved.map(|g| (g.group, g.channels)).collect();
        assert_eq!(saved, BTreeMap::from([(99, vec![first, second])]));
    }

    #[test]
    fn without_shared_groups_each_channel_is_its_own() {
        let owner = SigningKey::generate();
        let (me, device) = (owner.public(), SigningKey::generate().public());
        let (layout, replay, [first, second]) =
            started_part_way(&owner, device, GroupMode::PerChannel);
        let here = seen(&layout, &replay, me, device);
        assert_eq!(here.slot_of(second), Some(second));
        assert_eq!(here.slot_channels(second), [second]);
        assert_eq!(here.lead(second), second);
        assert_eq!(
            here.slot_newest(first),
            replay.tracker.newest(first).unwrap()
        );
    }
}
