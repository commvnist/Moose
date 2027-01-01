//! Readers and channel group assignment derived from the log.

use std::collections::{BTreeMap, BTreeSet};

use moose_crypto::keys::PublicKey;

use crate::community::{Community, Effect, Hash, Id, Subject};
use crate::permissions::{Overwrite, Permissions};

/// A log position: the sequence and hash of an accepted entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub sequence: u64,
    pub hash: Hash,
}

impl Head {
    pub fn of(community: &Community) -> Self {
        Self {
            sequence: community.head_sequence,
            hash: community.head_hash,
        }
    }

    #[doc(hidden)]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.sequence.to_be_bytes().to_vec();
        out.extend_from_slice(&self.hash);
        out
    }

    #[doc(hidden)]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (sequence, hash) = bytes.split_at_checked(8)?;
        Some(Self {
            sequence: u64::from_be_bytes(sequence.try_into().ok()?),
            hash: hash.try_into().ok()?,
        })
    }
}

/// The devices entitled to a group at one log head, each with its
/// identity, and which identities may also read history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readers {
    pub head: Head,
    pub devices: BTreeMap<PublicKey, PublicKey>,
    pub history: BTreeSet<PublicKey>,
}

/// How many devices of one person [`Readers::counted`] counts.
const COUNTED_OF_ONE: usize = 2;

impl Readers {
    /// How large the group counts as where a small one is treated otherwise:
    /// its devices, but no more than two of one person. Else a member could
    /// make any group count as large, by listing devices nobody has.
    pub fn counted(&self) -> usize {
        let mut of_each = BTreeMap::<&PublicKey, usize>::new();
        for who in self.devices.values() {
            *of_each.entry(who).or_default() += 1;
        }
        of_each.values().map(|n| (*n).min(COUNTED_OF_ONE)).sum()
    }

    /// Whether these readers differ from `earlier` in the devices entitled
    /// or the identities allowed history: whether the entries between the
    /// two heads change who can view the channel. A client replaying its
    /// log keeps, per channel, the sequence of the newest entry for which
    /// this holds; that is the `newest` that [`Group::open_live`] and
    /// [`Device::answer_keyring`] take.
    pub fn changed_since(&self, earlier: &Readers) -> bool {
        self.devices != earlier.devices || self.history != earlier.history
    }

    /// The devices of the members who may view `channel`, as `community`
    /// replays at its head. `documents` gives each identity's current
    /// unrevoked device keys (from the newest identity document this
    /// device holds); identities it does not know contribute the devices
    /// of the document they joined with.
    pub fn of_channel(
        community: &Community,
        channel: Id,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Self {
        Self::of_channel_noting(
            community,
            channel,
            documents,
            &mut OpenPermissions::default(),
            |_, _| {},
        )
    }

    /// [`Readers::of_channel`], telling `note` each member's access, with
    /// members' permissions in channels no overwrite touches kept in `open`
    /// across calls on the same state.
    fn of_channel_noting(
        community: &Community,
        channel: Id,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
        open: &mut OpenPermissions,
        mut note: impl FnMut(PublicKey, Access),
    ) -> Self {
        let untouched = community
            .channels
            .get(&channel)
            .is_some_and(|c| community.overwrites_of(c).is_empty());
        let mut devices = Vec::new();
        let mut history = Vec::new();
        for &identity in community.members.keys() {
            let permissions = if untouched && community.same_in_untouched_channels(&identity) {
                *open
                    .0
                    .entry(identity)
                    .or_insert_with(|| community.channel_permissions(&identity, channel, 0))
            } else {
                community.channel_permissions(&identity, channel, 0)
            };
            let access = match member_devices(community, identity, documents) {
                Some(keys) if permissions.contains(Permissions::VIEW_CHANNEL) => {
                    devices.extend(keys.into_iter().map(|device| (device, identity)));
                    let history_too = permissions.contains(Permissions::READ_MESSAGE_HISTORY);
                    if history_too {
                        history.push(identity);
                    }
                    Access {
                        views: true,
                        history: history_too,
                    }
                }
                _ => Access::default(),
            };
            note(identity, access);
        }
        // Built in bulk, unless two members list one device.
        let listed = devices.len();
        let mut owners: BTreeMap<_, _> = devices.iter().copied().collect();
        if owners.len() < listed {
            owners.clear();
            for (device, identity) in devices {
                place(&mut owners, community, device, identity);
            }
        }
        Self {
            head: Head::of(community),
            devices: owners,
            history: history.into_iter().collect(),
        }
    }

    /// The devices of the members who may join `channel`'s call at `now`
    /// (View Channel and Connect), as `community` replays at its head:
    /// who may have a frame key in it. `documents` is as for
    /// [`Readers::of_channel`]; history is never shared in a call.
    pub fn of_call(
        community: &Community,
        channel: Id,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
        now: u64,
    ) -> Self {
        let mut readers = Self {
            head: Head::of(community),
            devices: BTreeMap::new(),
            history: BTreeSet::new(),
        };
        let needed = Permissions::VIEW_CHANNEL | Permissions::CONNECT;
        for identity in community.members.keys() {
            if community
                .channel_permissions(identity, channel, now)
                .contains(needed)
            {
                readers.add_member(community, channel, *identity, documents);
            }
        }
        readers.history.clear();
        readers
    }

    /// Adds one identity's devices, and its history right, if it may view
    /// the channel.
    /// Returns whether it may view the channel and read its history.
    fn add_member(
        &mut self,
        community: &Community,
        channel: Id,
        identity: PublicKey,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Access {
        match member_part(community, channel, identity, documents) {
            Some((keys, history)) => {
                for device in keys {
                    place(&mut self.devices, community, device, identity);
                }
                if history {
                    self.history.insert(identity);
                }
                Access {
                    views: true,
                    history,
                }
            }
            None => Access::default(),
        }
    }
}

/// Puts `device` among a channel's readers as `identity`'s, unless it is
/// there as that of someone who listed it before.
fn place(
    devices: &mut BTreeMap<PublicKey, PublicKey>,
    community: &Community,
    device: PublicKey,
    identity: PublicKey,
) {
    let owner = devices.entry(device).or_insert(identity);
    if community.lists_before(device, identity, *owner) {
        *owner = identity;
    }
}

/// Members' permissions in a channel no overwrite touches, which are the
/// same in every such channel of one state.
#[derive(Default)]
struct OpenPermissions(BTreeMap<PublicKey, Permissions>);

/// One identity's devices in `channel`'s readers and whether it may read
/// history, or None if it may not view the channel.
fn member_part(
    community: &Community,
    channel: Id,
    identity: PublicKey,
    documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
) -> Option<(Vec<PublicKey>, bool)> {
    let permissions = community.channel_permissions(&identity, channel, 0);
    if !permissions.contains(Permissions::VIEW_CHANNEL) {
        return None;
    }
    let keys = member_devices(community, identity, documents)?;
    Some((
        keys,
        permissions.contains(Permissions::READ_MESSAGE_HISTORY),
    ))
}

/// A member's devices: `documents`' keys for it, else those of the
/// document the log holds; None for an identity that isn't a member.
fn member_devices(
    community: &Community,
    identity: PublicKey,
    documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
) -> Option<Vec<PublicKey>> {
    let member = community.members.get(&identity)?;
    Some(documents(&identity).unwrap_or_else(|| {
        let document = member.identity.document();
        document
            .devices
            .iter()
            .filter(|d| !document.revoked.contains(&d.device_key))
            .map(|d| d.device_key)
            .collect()
    }))
}

/// The MLS group id of the channel's group that starts at channel epoch
/// `start`: the channel id and `start`, 8 bytes each, big-endian. A
/// channel's epochs count on from one group to the next that replaces
/// it, so a group starting at `start` is at channel epoch `start + n` at
/// its MLS epoch `n`.
pub fn group_id(channel: Id, start: u64) -> [u8; 16] {
    let mut id = [0u8; 16];
    id[..8].copy_from_slice(&channel.to_be_bytes());
    id[8..].copy_from_slice(&start.to_be_bytes());
    id
}

/// The channel and start epoch a group id names; `None` unless it is one
/// [`group_id`] makes.
pub fn parse_group_id(id: &[u8]) -> Option<(Id, u64)> {
    let id: [u8; 16] = id.try_into().ok()?;
    let (channel, start) = id.split_at(8);
    Some((
        u64::from_be_bytes(channel.try_into().ok()?),
        u64::from_be_bytes(start.try_into().ok()?),
    ))
}

/// Who may read each channel as a log replays, and the sequence of the
/// newest entry that changed it: the `newest` a channel's group must have
/// been committed at before its messages open live. The server keeps one
/// to refuse messages in a group behind the log; a client keeps one per
/// community it replays.
#[derive(Clone, Debug, Default)]
pub struct ReaderTracker {
    pub readers: BTreeMap<Id, Readers>,
    pub newest_change: BTreeMap<Id, u64>,
    /// Per identity, what its part in each channel's readers was last
    /// worked out from, so a change to one member touches only the
    /// channels where its part changes.
    seen: BTreeMap<PublicKey, Seen>,
    /// The devices each member lists, sorted, and who lists each device.
    /// Nothing in the log keeps two members from listing one.
    lists: BTreeMap<PublicKey, Vec<PublicKey>>,
    listed_by: BTreeMap<PublicKey, Vec<PublicKey>>,
    /// What each entry that changed a channel's readers changed, oldest
    /// first, so its readers at an earlier head (which a commit or a
    /// welcome names) can be found by undoing the later ones.
    changes: BTreeMap<Id, Vec<ReadersChange>>,
    /// Whether `changes` is kept: only a tracker asked for readers at an
    /// earlier head needs it (a client); the server reads only the newest.
    history: bool,
    /// What the newest entry changed: see [`ReaderTracker::alike`].
    alike: Alike,
    /// While set, entries are taken in without reader work: see
    /// [`ReaderTracker::waiting_for`].
    wait: Option<Wait>,
}

/// The channels whose readers one entry changed by what it changed there: only
/// of an entry that changed a single person. Numbering them by their change is
/// a guard besides; no such entry is known to change two that had the same
/// readers differently.
#[derive(Clone, Debug, Default)]
struct Alike {
    sequence: u64,
    /// Channels with the same number had the same devices added and removed.
    changes: BTreeMap<Id, usize>,
}

/// When a tracker that skips reader work starts it.
#[derive(Clone, Debug)]
struct Wait {
    identity: PublicKey,
    device: PublicKey,
    from: u64,
}

/// Whether a member may view a channel, and read its history there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Access {
    views: bool,
    history: bool,
}

/// One identity's part in the readers, as last worked out.
#[derive(Clone, Debug, Default)]
struct Seen {
    /// Every device key any channel's readers ever gave it: a superset of
    /// its devices in any one channel.
    placed: BTreeSet<PublicKey>,
    /// Its access in each channel where it views (others: none).
    access: BTreeMap<Id, Access>,
}

/// What one entry changed in one channel's readers.
#[derive(Clone, Debug, Default)]
struct ReadersChange {
    sequence: u64,
    /// (device, identity) pairs.
    added: Vec<(PublicKey, PublicKey)>,
    removed: Vec<(PublicKey, PublicKey)>,
    history_added: Vec<PublicKey>,
    history_removed: Vec<PublicKey>,
}

impl ReadersChange {
    /// The change from `before` (None: the channel is new) to `after`.
    fn between(sequence: u64, before: Option<&Readers>, after: &Readers) -> Self {
        let empty = Readers {
            head: after.head,
            devices: BTreeMap::new(),
            history: BTreeSet::new(),
        };
        let before = before.unwrap_or(&empty);
        // Both lists are sorted by device: one walk through each.
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        let mut old = before.devices.iter().peekable();
        let mut new = after.devices.iter().peekable();
        loop {
            match (old.peek(), new.peek()) {
                (None, None) => break,
                (Some(&(d, o)), None) => {
                    removed.push((*d, *o));
                    old.next();
                }
                (None, Some(&(d, o))) => {
                    added.push((*d, *o));
                    new.next();
                }
                (Some(&(a, ao)), Some(&(b, bo))) => match a.cmp(b) {
                    std::cmp::Ordering::Less => {
                        removed.push((*a, *ao));
                        old.next();
                    }
                    std::cmp::Ordering::Greater => {
                        added.push((*b, *bo));
                        new.next();
                    }
                    std::cmp::Ordering::Equal => {
                        if ao != bo {
                            removed.push((*a, *ao));
                            added.push((*b, *bo));
                        }
                        old.next();
                        new.next();
                    }
                },
            }
        }
        ReadersChange {
            sequence,
            added,
            removed,
            history_added: after.history.difference(&before.history).copied().collect(),
            history_removed: before.history.difference(&after.history).copied().collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.history_added.is_empty()
            && self.history_removed.is_empty()
    }

    /// Turns `readers` back to how they were before this change.
    fn undo(&self, readers: &mut Readers) {
        for (device, _) in &self.added {
            readers.devices.remove(device);
        }
        for (device, owner) in &self.removed {
            readers.devices.insert(*device, *owner);
        }
        for identity in &self.history_added {
            readers.history.remove(identity);
        }
        readers.history.extend(self.history_removed.iter().copied());
    }
}

impl ReaderTracker {
    /// A tracker that also keeps each channel's reader changes, so
    /// [`ReaderTracker::readers_at`] can answer for earlier heads. Without
    /// it (`default()`), `readers_at` answers None.
    pub fn with_history() -> Self {
        ReaderTracker {
            history: true,
            ..Default::default()
        }
    }

    /// This tracker, skipping all reader work until the log lists `device`
    /// among `identity`'s devices, as a member, at sequence `from` or later;
    /// it then works out every channel's readers whole at that entry.
    ///
    /// Readers before that entry are not known ([`ReaderTracker::readers_at`]
    /// answers None), and every channel's newest change is that entry. Both
    /// hold for what `device` reads, given `from` is at most the head of
    /// every group it holds: a commit or welcome that `device` judges names
    /// a head no older than the one its group stands at, or than the entry
    /// that made `device` a reader; and the entry that lists `device` changes
    /// the readers of every channel `identity` views, so a channel `device`
    /// reads changed there.
    pub fn waiting_for(mut self, identity: PublicKey, device: PublicKey, from: u64) -> Self {
        self.wait = Some(Wait {
            identity,
            device,
            from,
        });
        self
    }

    /// `channel`'s readers as they stood at log sequence `sequence`, or
    /// None if the channel didn't exist then (or no longer does). The head
    /// is left at the newest entry this tracker took in: the caller, who
    /// holds the log, names the head it asked for.
    pub fn readers_at(&self, channel: Id, sequence: u64) -> Option<Readers> {
        let changes = self.changes.get(&channel)?;
        if changes.first().is_none_or(|c| c.sequence > sequence) {
            return None;
        }
        let mut readers = self.readers.get(&channel)?.clone();
        for change in changes.iter().rev().take_while(|c| c.sequence > sequence) {
            change.undo(&mut readers);
        }
        Some(readers)
    }

    /// The first entry this tracker knows of after which `device` read a
    /// channel; 0 if none.
    pub fn reads_from(&self, device: &PublicKey) -> u64 {
        let first = |(channel, changes): (&Id, &Vec<ReadersChange>)| {
            let added = |c: &&ReadersChange| c.added.iter().any(|(d, _)| d == device);
            let from = changes.iter().find(added).or_else(|| {
                // There from the start, as far as is known.
                let now = self.readers.get(channel)?;
                now.devices
                    .contains_key(device)
                    .then(|| changes.first())
                    .flatten()
            });
            from.map(|c| c.sequence)
        };
        self.changes.iter().filter_map(first).min().unwrap_or(0)
    }

    /// Whether `device` has read `channel` without a break since the entry
    /// at `sequence`, that one and the newest included.
    pub fn read_since(&self, channel: Id, device: &PublicKey, sequence: u64) -> bool {
        let Some(changes) = self.changes.get(&channel) else {
            return false;
        };
        let reads = self.readers.get(&channel);
        let mut later = changes.iter().rev().take_while(|c| c.sequence > sequence);
        changes.first().is_some_and(|c| c.sequence <= sequence)
            && reads.is_some_and(|r| r.devices.contains_key(device))
            && later.all(|c| {
                let mut moved = c.added.iter().chain(&c.removed);
                moved.all(|(d, _)| d != device)
            })
    }

    /// Notes the devices each of `members` lists now, and returns those of
    /// them who listed others before; None where one of these devices, now
    /// or before, is listed by a member beside them.
    fn note_lists(
        &mut self,
        after: &Community,
        members: &[PublicKey],
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Option<BTreeSet<PublicKey>> {
        let (mut devices, mut relisted) = (BTreeSet::new(), BTreeSet::new());
        for &m in members {
            let mut now = member_devices(after, m, documents).unwrap_or_default();
            now.sort_unstable();
            now.dedup();
            let was = self.lists.remove(&m).unwrap_or_default();
            devices.extend(was.iter().chain(&now).copied());
            if was != now {
                relisted.insert(m);
                for device in was {
                    if let Some(by) = self.listed_by.get_mut(&device) {
                        by.retain(|other| *other != m);
                        if by.is_empty() {
                            self.listed_by.remove(&device);
                        }
                    }
                }
                for &device in &now {
                    self.listed_by.entry(device).or_default().push(m);
                }
            }
            if !now.is_empty() {
                self.lists.insert(m, now);
            }
        }
        let by = devices.iter().filter_map(|d| self.listed_by.get(d));
        let shared = by.flatten().any(|m| !members.contains(m));
        (!shared).then_some(relisted)
    }

    /// Works every channel's readers out whole.
    fn recompute_all(
        &mut self,
        after: &Community,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Vec<Id> {
        self.lists.clear();
        self.listed_by.clear();
        let members: Vec<PublicKey> = after.members.keys().copied().collect();
        self.note_lists(after, &members, documents);
        self.recompute(after, documents, |_, _| true)
    }

    /// Takes in the state after one more entry and what it did (for the
    /// founding entry, [`Effect::AccessChanged`]), and returns the channels
    /// whose readers it changed. A change to one member's membership
    /// recomputes only that member's part; a deleted channel is forgotten.
    pub fn observe(
        &mut self,
        after: &Community,
        effect: &Effect,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Vec<Id> {
        self.readers.retain(|id, _| after.channels.contains_key(id));
        self.newest_change
            .retain(|id, _| after.channels.contains_key(id));
        self.changes.retain(|id, _| after.channels.contains_key(id));
        self.alike = Alike::default();
        if let Some(wait) = &self.wait {
            let listed = after.head_sequence >= wait.from
                && member_devices(after, wait.identity, documents)
                    .is_some_and(|keys| keys.contains(&wait.device));
            if !listed {
                return Vec::new();
            }
            self.wait = None;
            return self.recompute_all(after, documents);
        }
        let members: Vec<PublicKey> = match effect {
            Effect::None
            | Effect::MessageDeleted { .. }
            | Effect::HubMoved(_)
            | Effect::ReplicasChanged => vec![],
            Effect::MemberJoined(m) | Effect::IdentityDisputed(m) | Effect::MemberChanged(m) => {
                vec![*m]
            }
            Effect::MemberRemoved { member, .. } => vec![*member],
            Effect::IdentityRotated { old, new } => vec![*old, *new],
            Effect::AccessChanged => return self.recompute_all(after, documents),
            Effect::ChannelsChanged(channels) => {
                let changed = self.recompute(after, documents, |id, tracked| {
                    !tracked || channels.contains(&id)
                });
                for readers in self.readers.values_mut() {
                    readers.head = Head::of(after);
                }
                return changed;
            }
        };
        // Whose a device is that others list too depends on them all: a
        // tracker begun later must come out the same.
        let Some(relisted) = self.note_lists(after, &members, documents) else {
            for m in members.iter().filter(|m| !after.is_member(m)) {
                self.seen.entry(*m).or_default().access.clear();
            }
            return self.recompute(after, documents, |_, _| true);
        };
        let mut changed = self.recompute(after, documents, |_, tracked| !tracked);
        for readers in self.readers.values_mut() {
            readers.head = Head::of(after);
        }
        let mut changes: BTreeMap<Id, ReadersChange> = BTreeMap::new();
        for &m in &members {
            let keys = self.lists.get(&m).map(Vec::as_slice).unwrap_or_default();
            let seen = self.seen.entry(m).or_default();
            let keys_changed = relisted.contains(&m);
            seen.placed.extend(keys.iter().copied());
            // Its permissions in a channel no overwrite touches, the same
            // in all of them, except for a bot, whose grants differ per
            // channel.
            let uniform = after.same_in_untouched_channels(&m);
            let mut open_permissions = None;
            let mut before: Vec<PublicKey> = Vec::new();
            for (&channel, c) in &after.channels {
                let open = uniform && after.overwrites_of(c).is_empty();
                let permissions = match (open, open_permissions) {
                    (true, Some(p)) => p,
                    _ => {
                        let p = after.channel_permissions(&m, channel, 0);
                        if open {
                            open_permissions = Some(p);
                        }
                        p
                    }
                };
                let views = permissions.contains(Permissions::VIEW_CHANNEL);
                let access = Access {
                    views,
                    history: views && permissions.contains(Permissions::READ_MESSAGE_HISTORY),
                };
                let was = seen.access.get(&channel).copied().unwrap_or_default();
                if !keys_changed && was == access {
                    continue;
                }
                if access.views {
                    seen.access.insert(channel, access);
                } else {
                    seen.access.remove(&channel);
                }
                let readers = self.readers.get_mut(&channel).expect("recomputed above");
                let change = changes.entry(channel).or_insert_with(|| ReadersChange {
                    sequence: after.head_sequence,
                    ..ReadersChange::default()
                });
                let now: &[PublicKey] = if views { keys } else { &[] };
                before.clear();
                before.extend(
                    seen.placed
                        .iter()
                        .filter(|d| readers.devices.get(d) == Some(&m))
                        .copied(),
                );
                for &device in before.iter().filter(|d| now.binary_search(d).is_err()) {
                    readers.devices.remove(&device);
                    change.removed.push((device, m));
                }
                for &device in now.iter().filter(|d| !before.contains(d)) {
                    // One another member lists too was worked out above.
                    if let std::collections::btree_map::Entry::Vacant(v) =
                        readers.devices.entry(device)
                    {
                        v.insert(m);
                        change.added.push((device, m));
                    }
                }
                match (readers.history.contains(&m), access.history) {
                    (false, true) => {
                        readers.history.insert(m);
                        change.history_added.push(m);
                    }
                    (true, false) => {
                        readers.history.remove(&m);
                        change.history_removed.push(m);
                    }
                    _ => {}
                }
            }
        }
        // Said only here, where the entry changed one person's sight or
        // devices: channels that had the same readers then have the same ones
        // still, if each changed. Where one entry takes different people out
        // of two such channels, they were found whole above, and nothing is
        // said of them.
        let mut kinds = BTreeMap::new();
        self.alike.sequence = after.head_sequence;
        for (channel, change) in changes {
            if change.is_empty() {
                continue;
            }
            let next = kinds.len();
            let devices = (change.added.clone(), change.removed.clone());
            let kind = *kinds.entry(devices).or_insert(next);
            self.alike.changes.insert(channel, kind);
            self.newest_change.insert(channel, after.head_sequence);
            if self.history {
                self.changes.entry(channel).or_default().push(change);
            }
            if !changed.contains(&channel) {
                changed.push(channel);
            }
        }
        changed
    }

    /// Recomputes whole every channel `whole` picks (given the channel and
    /// whether it is already tracked: new channels are always computed), and
    /// returns those whose readers changed.
    fn recompute(
        &mut self,
        after: &Community,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
        whole: impl Fn(Id, bool) -> bool,
    ) -> Vec<Id> {
        let mut changed = Vec::new();
        let mut open = OpenPermissions::default();
        // Channels with the same overwrites, as those of one category have,
        // all have the readers worked out for the first of them, unless a
        // bot's grants differ between them.
        let alike = after.members.values().all(|m| m.bot.is_none());
        let mut shared: Vec<(&BTreeMap<Subject, Overwrite>, Id)> = Vec::new();
        for (&channel, c) in &after.channels {
            let tracked = self.readers.contains_key(&channel);
            if tracked && !whole(channel, tracked) {
                continue;
            }
            let overwrites = after.overwrites_of(c);
            let like = shared.iter().find(|(o, _)| *o == overwrites);
            let like = like.map(|&(_, like)| like).filter(|_| alike);
            if let Some(like) = like {
                for seen in self.seen.values_mut() {
                    match seen.access.get(&like) {
                        Some(&access) => seen.access.insert(channel, access),
                        None => seen.access.remove(&channel),
                    };
                }
            }
            if let Some(like) = like.filter(|_| !tracked) {
                let readers = self.readers[&like].clone();
                self.newest_change.insert(channel, after.head_sequence);
                if self.history {
                    self.changes
                        .entry(channel)
                        .or_default()
                        .push(ReadersChange {
                            sequence: after.head_sequence,
                            ..Default::default()
                        });
                }
                changed.push(channel);
                self.readers.insert(channel, readers);
                continue;
            }
            let now = if let Some(like) = like {
                self.readers[&like].clone()
            } else {
                shared.push((overwrites, channel));
                let seen = &mut self.seen;
                Readers::of_channel_noting(after, channel, documents, &mut open, |m, access| {
                    let entry = seen.entry(m).or_default();
                    if access.views {
                        entry.access.insert(channel, access);
                    } else {
                        entry.access.remove(&channel);
                    }
                })
            };
            // A new channel's first change is never undone (before it the
            // channel had no readers to find), so it records only when.
            let change = match self.readers.get(&channel) {
                Some(before) => ReadersChange::between(after.head_sequence, Some(before), &now),
                None => ReadersChange {
                    sequence: after.head_sequence,
                    ..Default::default()
                },
            };
            // A device already among the readers was placed when it came.
            let added = if tracked {
                Box::new(change.added.iter().map(|(d, o)| (d, o)))
                    as Box<dyn Iterator<Item = (&PublicKey, &PublicKey)>>
            } else {
                Box::new(now.devices.iter())
            };
            for (&device, &owner) in added {
                self.seen.entry(owner).or_default().placed.insert(device);
            }
            if !tracked || !change.is_empty() {
                self.newest_change.insert(channel, after.head_sequence);
                if self.history {
                    self.changes.entry(channel).or_default().push(change);
                }
                changed.push(channel);
            }
            self.readers.insert(channel, now);
        }
        changed
    }

    /// Of the channels whose readers the entry at `sequence`, the newest,
    /// changed, those known to have had the same devices added and removed:
    /// they have the same number.
    fn alike(&self, sequence: u64) -> Option<&BTreeMap<Id, usize>> {
        (self.alike.sequence == sequence).then_some(&self.alike.changes)
    }

    #[cfg(feature = "spoiling")]
    pub fn observed_alike(&self, sequence: u64) -> Option<&BTreeMap<Id, usize>> {
        self.alike(sequence)
    }

    #[cfg(feature = "spoiling")]
    pub fn observed_access(&self, channel: Id) -> BTreeMap<PublicKey, (bool, bool)> {
        self.seen
            .iter()
            .filter_map(|(&member, seen)| {
                let access = seen.access.get(&channel)?;
                Some((member, (access.views, access.history)))
            })
            .collect()
    }

    /// Whether this tracker still skips reader work
    /// ([`ReaderTracker::waiting_for`]).
    pub fn waiting(&self) -> bool {
        self.wait.is_some()
    }

    /// The sequence a channel's group must be committed at, at least.
    pub fn newest(&self, channel: Id) -> Option<u64> {
        self.newest_change.get(&channel).copied()
    }
}

mod assignment;
pub use assignment::{
    Assignment, AssignmentChange, GroupMode, NamesMismatch, Placement, SharedGroup, committer_order,
};
