//! Which MLS group each text channel of a space belongs to, worked out from
//! the log alone, the same way by the server and every client.
//!
//! In [`GroupMode::PerChannel`] each text channel has a group of its own,
//! named by the channel. In [`GroupMode::Shared`] channels whose readers
//! (the devices entitled to view them) are equal share one group, so the
//! work of a change follows the number of distinct reader sets rather than
//! the number of channels.
//!
//! The shared rule, after each entry that changes the readers of a text
//! channel, creates one or deletes one:
//!
//! 1. A deleted channel leaves its group; a group left with no channel ends.
//! 2. Each group holding a channel whose readers changed is split into
//!    classes of its channels by their readers now. The class with the most
//!    channels (ties: the one holding the lowest channel id) keeps the
//!    group; every other class moves.
//! 3. Each moving class, and each class of new channels with equal readers,
//!    lowest channel id first, joins the group whose readers equal its own
//!    (the lowest-named, if several), else starts a new group. A new group
//!    is named by the lowest channel id of its class that names no group
//!    still standing; if every one does, by one past the highest text
//!    channel id or group name the assignment holds.
//! 4. Groups whose readers have become equal merge into the lowest-named.
//!
//! Which class keeps a group depends only on the classes, never on the
//! group's name: the class with the most channels keeps it, so a split
//! moves as few channels as it can (each move costs its new group a commit
//! and the channel a new segment), whichever channel names the group. Names
//! then come loose from channels, which is why rule 3 needs a fallback.
//!
//! The groups (which channels share one) follow from the state alone; only
//! their names depend on the space's history. A device that starts
//! following a space part way builds its first assignment from the state at
//! that entry and then takes the names the others use
//! ([`Assignment::rename`]), after which it agrees with every other.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};

use super::{ReaderTracker, Readers};
use crate::community::{ChannelKind, Community, Id};

/// How text channels are given groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupMode {
    /// One group per text channel, named by the channel.
    PerChannel,
    /// One group per set of readers.
    Shared,
}

/// One group's channels and what it was last committed for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedGroup {
    /// The text channels it holds, never empty.
    pub channels: BTreeSet<Id>,
    /// The digest of its readers' devices, equal for every channel it holds.
    readers: [u8; 32],
    /// The sequence of the newest entry that changed the readers of one of
    /// its channels, moved a channel into it or started it: the head its
    /// group must be committed at, at least, before its channels open live.
    pub newest: u64,
}

/// A channel placed in a group at one entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub channel: Id,
    /// The group it left; None for a new channel.
    pub from: Option<Id>,
    pub to: Id,
}

/// What one entry changed in the assignment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssignmentChange {
    /// Channels placed in a group, new ones and moves, by channel id.
    pub placed: Vec<Placement>,
    /// Groups started, by name.
    pub started: Vec<Id>,
    /// Groups that ended, with no channel left, by name.
    pub ended: Vec<Id>,
    /// Groups whose `newest` this entry set, by name.
    pub changed: Vec<Id>,
}

/// The names a device was given don't match its own groups.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the groups named don't match this space's groups")]
pub struct NamesMismatch;

/// Each text channel's group, kept as a log replays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assignment {
    mode: GroupMode,
    groups: BTreeMap<Id, SharedGroup>,
    group_of: BTreeMap<Id, Id>,
    /// Each text channel's readers' digest.
    digests: BTreeMap<Id, [u8; 32]>,
    /// Each channel's groups, by the sequence it was placed at, oldest
    /// first; kept after the channel is deleted.
    history: BTreeMap<Id, Vec<(u64, Id)>>,
    /// The sequence that deleted each deleted channel.
    deleted: BTreeMap<Id, u64>,
    /// How many entries it has taken in, and the newest's sequence.
    updates: u64,
    newest: u64,
    /// It missed an entry since its first: a digest it holds may be of
    /// readers a channel had before that.
    missed: bool,
}

/// The highest group name [`Assignment::rename`] takes. Names a space's own
/// history makes are channel ids (entry sequences) or one past the highest
/// name held, far below it; a higher name from a server could only bring
/// the fallback name near the end of the range.
const MAX_NAME: Id = 1 << 62;

impl Assignment {
    pub fn new(mode: GroupMode) -> Self {
        Assignment {
            mode,
            groups: BTreeMap::new(),
            group_of: BTreeMap::new(),
            digests: BTreeMap::new(),
            history: BTreeMap::new(),
            deleted: BTreeMap::new(),
            updates: 0,
            newest: 0,
            missed: false,
        }
    }

    pub fn mode(&self) -> GroupMode {
        self.mode
    }

    /// The group `channel` is in now, if it is a text channel.
    pub fn group_of(&self, channel: Id) -> Option<Id> {
        self.group_of.get(&channel).copied()
    }

    /// The group `channel` was in after the entry at `sequence`, if it was
    /// a text channel then and this assignment followed it.
    pub fn group_at(&self, channel: Id, sequence: u64) -> Option<Id> {
        if self.deleted.get(&channel).is_some_and(|&at| at <= sequence) {
            return None;
        }
        self.history
            .get(&channel)?
            .iter()
            .rev()
            .find(|(at, _)| *at <= sequence)
            .map(|(_, group)| *group)
    }

    /// The channels in `group` after the entry at `sequence`, as this
    /// assignment followed them, each with the entry that took it out of
    /// there since, if one did.
    pub fn stays_in(&self, group: Id, sequence: u64) -> Vec<(Id, Option<u64>)> {
        let mut stays = Vec::new();
        for (&channel, placed) in &self.history {
            let deleted = self.deleted.get(&channel).copied();
            let next = placed.partition_point(|(at, _)| *at <= sequence);
            let here = next.checked_sub(1).is_some_and(|i| placed[i].1 == group);
            if here && deleted.is_none_or(|at| at > sequence) {
                stays.push((channel, placed.get(next).map(|(at, _)| *at).or(deleted)));
            }
        }
        stays
    }

    /// The sequence of the entry that placed `channel` in the group it is
    /// in now.
    pub fn placed_at(&self, channel: Id) -> Option<u64> {
        if self.deleted.contains_key(&channel) {
            return None;
        }
        self.history.get(&channel)?.last().map(|(at, _)| *at)
    }

    /// Each group standing after the entry at `sequence`, with its
    /// channels, as this assignment followed them: what a device that
    /// starts following the space there takes as names
    /// ([`Assignment::rename`]).
    pub fn names_at(&self, sequence: u64) -> BTreeMap<Id, BTreeSet<Id>> {
        let mut names: BTreeMap<Id, BTreeSet<Id>> = BTreeMap::new();
        for &channel in self.history.keys() {
            if let Some(group) = self.group_at(channel, sequence) {
                names.entry(group).or_default().insert(channel);
            }
        }
        names
    }

    pub fn group(&self, group: Id) -> Option<&SharedGroup> {
        self.groups.get(&group)
    }

    pub fn groups(&self) -> &BTreeMap<Id, SharedGroup> {
        &self.groups
    }

    /// The readers of `group`'s channels, as `tracker` holds them.
    pub fn readers<'a>(&self, tracker: &'a ReaderTracker, group: Id) -> Option<&'a Readers> {
        let channel = self.groups.get(&group)?.channels.first()?;
        tracker.readers.get(channel)
    }

    /// Takes in the state after one more entry, the tracker that took it
    /// in, and the channels whose readers the tracker says it changed.
    pub fn update(
        &mut self,
        after: &Community,
        tracker: &ReaderTracker,
        changed: &[Id],
    ) -> AssignmentChange {
        let sequence = after.head_sequence;
        // Where it took in every entry since its first, its digests are of
        // the readers this one changed.
        self.missed |= self.updates > 0 && self.newest + 1 != sequence;
        let follows = self.updates > 0 && !self.missed;
        self.updates += 1;
        self.newest = sequence;
        let mut out = AssignmentChange::default();
        let text: BTreeSet<Id> = after
            .channels
            .iter()
            .filter(|(_, c)| c.kind == ChannelKind::Text)
            .map(|(&id, _)| id)
            .collect();

        // 1. Deleted channels leave.
        let gone: Vec<Id> = self
            .group_of
            .keys()
            .filter(|c| !text.contains(c))
            .copied()
            .collect();
        for channel in gone {
            let group = self.group_of.remove(&channel).expect("listed above");
            self.digests.remove(&channel);
            self.deleted.insert(channel, sequence);
            let g = self
                .groups
                .get_mut(&group)
                .expect("a channel's group stands");
            g.channels.remove(&channel);
            if g.channels.is_empty() {
                self.groups.remove(&group);
                out.ended.push(group);
            }
        }

        // Readers now of every new channel and every changed one.
        let fresh: Vec<Id> = text
            .iter()
            .filter(|c| !self.group_of.contains_key(c))
            .copied()
            .collect();
        let updated: BTreeSet<Id> = changed
            .iter()
            .filter(|c| self.group_of.contains_key(c))
            .copied()
            .collect();
        // Channels that had the same readers, and the same change, have the
        // same readers still: one digest does for all of them.
        let alike = tracker.alike(sequence).filter(|_| follows);
        let mut known: BTreeMap<([u8; 32], usize), [u8; 32]> = BTreeMap::new();
        for &channel in fresh.iter().chain(&updated) {
            let work_out = || {
                let readers = tracker.readers.get(&channel);
                readers.map(digest).unwrap_or_default()
            };
            let was = self.digests.get(&channel).copied();
            let kind = alike.and_then(|a| a.get(&channel).copied());
            let digest = match was.zip(kind) {
                Some(same) => *known.entry(same).or_insert_with(work_out),
                None => work_out(),
            };
            self.digests.insert(channel, digest);
        }
        let mut touched = BTreeSet::new();
        for &channel in &updated {
            touched.insert(self.group_of[&channel]);
        }

        // Classes to place: (readers, channels, the group they leave).
        let mut moving: Vec<([u8; 32], BTreeSet<Id>, Option<Id>)> = Vec::new();
        match self.mode {
            GroupMode::PerChannel => {
                for &group in &touched {
                    let g = self.groups.get_mut(&group).expect("touched groups stand");
                    g.readers = self.digests[&group];
                    self.note(group, sequence, &mut out);
                }
                for &channel in &fresh {
                    moving.push((self.digests[&channel], BTreeSet::from([channel]), None));
                }
            }
            GroupMode::Shared => {
                // 2. Split each touched group.
                for &group in &touched {
                    let g = self.groups.get_mut(&group).expect("touched groups stand");
                    let mut classes: BTreeMap<[u8; 32], BTreeSet<Id>> = BTreeMap::new();
                    for &channel in &g.channels {
                        classes
                            .entry(self.digests[&channel])
                            .or_default()
                            .insert(channel);
                    }
                    let mut classes: Vec<([u8; 32], BTreeSet<Id>)> = classes.into_iter().collect();
                    classes.sort_by(|a, b| {
                        b.1.len()
                            .cmp(&a.1.len())
                            .then_with(|| a.1.first().cmp(&b.1.first()))
                    });
                    let mut classes = classes.into_iter();
                    let (keep, _) = classes.next().expect("a group holds a channel");
                    g.readers = keep;
                    for (readers, channels) in classes {
                        for channel in &channels {
                            g.channels.remove(channel);
                        }
                        moving.push((readers, channels, Some(group)));
                    }
                    // Committed again only for a change to a channel it
                    // keeps: one that leaves ends its segment here alone.
                    if g.channels.iter().any(|c| updated.contains(c)) {
                        self.note(group, sequence, &mut out);
                    }
                }
                // New channels, by readers.
                let mut classes: BTreeMap<[u8; 32], BTreeSet<Id>> = BTreeMap::new();
                for &channel in &fresh {
                    classes
                        .entry(self.digests[&channel])
                        .or_default()
                        .insert(channel);
                }
                moving.extend(classes.into_iter().map(|(r, c)| (r, c, None)));
            }
        }

        // 3. Place each class, lowest channel id first.
        moving.sort_by(|a, b| a.1.first().cmp(&b.1.first()));
        for (readers, channels, from) in moving {
            let joined = match self.mode {
                GroupMode::PerChannel => None,
                GroupMode::Shared => self
                    .groups
                    .iter()
                    .find(|(_, g)| g.readers == readers)
                    .map(|(&name, _)| name),
            };
            let to = match joined {
                Some(name) => name,
                None => {
                    let name = self.new_name(&channels);
                    debug_assert!(!self.groups.contains_key(&name), "a new name");
                    self.groups.insert(
                        name,
                        SharedGroup {
                            channels: BTreeSet::new(),
                            readers,
                            newest: sequence,
                        },
                    );
                    out.started.push(name);
                    name
                }
            };
            for channel in channels {
                self.place(channel, from, to, sequence, &mut out);
            }
            self.note(to, sequence, &mut out);
        }

        // 4. Merge groups whose readers became equal.
        if self.mode == GroupMode::Shared {
            let mut by_readers: BTreeMap<[u8; 32], Vec<Id>> = BTreeMap::new();
            for (&name, g) in &self.groups {
                by_readers.entry(g.readers).or_default().push(name);
            }
            for names in by_readers.into_values().filter(|n| n.len() > 1) {
                let (&to, rest) = names.split_first().expect("more than one");
                for &from in rest {
                    let g = self.groups.remove(&from).expect("listed above");
                    for channel in g.channels {
                        self.place(channel, Some(from), to, sequence, &mut out);
                    }
                    out.ended.push(from);
                }
                self.note(to, sequence, &mut out);
            }
        }
        out.placed.sort_by_key(|p| p.channel);
        out.started.sort_unstable();
        out.ended.sort_unstable();
        out.changed.sort_unstable();
        out.changed.dedup();
        out.changed.retain(|g| self.groups.contains_key(g));
        out
    }

    /// Takes the names the other devices of a space use for the groups this
    /// assignment holds, given as each group's name and channels; every
    /// group must be named, with exactly its channels, no higher than
    /// 2^62. For a device that started following the space part way, right
    /// after its first entry, whose groups it named by their lowest channels;
    /// refused after any later entry, as past placements of groups since
    /// ended would keep their old names.
    pub fn rename(&mut self, named: &BTreeMap<Id, BTreeSet<Id>>) -> Result<(), NamesMismatch> {
        if self.updates != 1
            || named.len() != self.groups.len()
            || named.keys().any(|&name| name > MAX_NAME)
        {
            return Err(NamesMismatch);
        }
        let mut renames: BTreeMap<Id, Id> = BTreeMap::new();
        for (&name, channels) in named {
            let first = channels.first().ok_or(NamesMismatch)?;
            let old = *self.group_of.get(first).ok_or(NamesMismatch)?;
            if self.groups[&old].channels != *channels || renames.insert(old, name).is_some() {
                return Err(NamesMismatch);
            }
        }
        let groups = std::mem::take(&mut self.groups);
        self.groups = groups
            .into_iter()
            .map(|(old, g)| (renames[&old], g))
            .collect();
        for group in self.group_of.values_mut() {
            *group = renames[group];
        }
        for placements in self.history.values_mut() {
            for (_, group) in placements.iter_mut() {
                if let Some(&name) = renames.get(group) {
                    *group = name;
                }
            }
        }
        Ok(())
    }

    fn place(
        &mut self,
        channel: Id,
        from: Option<Id>,
        to: Id,
        sequence: u64,
        out: &mut AssignmentChange,
    ) {
        self.groups
            .get_mut(&to)
            .expect("placed in a standing group")
            .channels
            .insert(channel);
        self.group_of.insert(channel, to);
        let history = self.history.entry(channel).or_default();
        match history.last_mut() {
            Some(last) if last.0 == sequence => last.1 = to,
            _ => history.push((sequence, to)),
        }
        // A channel placed twice in one entry (moved, then its new group
        // merged) is reported once, from where it started. It never ends
        // back where it started: a split-off class's readers differ from
        // the group it left, whose readers don't change again that entry.
        match out.placed.iter().position(|p| p.channel == channel) {
            Some(i) => {
                debug_assert_ne!(out.placed[i].from, Some(to), "moved out and back");
                out.placed[i].to = to;
            }
            None => out.placed.push(Placement { channel, from, to }),
        }
    }

    fn note(&mut self, group: Id, sequence: u64, out: &mut AssignmentChange) {
        if let Some(g) = self.groups.get_mut(&group) {
            g.newest = sequence;
            out.changed.push(group);
        }
    }

    /// A name for a new group of `channels`: see the module's rule 3.
    fn new_name(&self, channels: &BTreeSet<Id>) -> Id {
        match self.mode {
            GroupMode::PerChannel => *channels.first().expect("a class holds a channel"),
            GroupMode::Shared => channels
                .iter()
                .find(|c| !self.groups.contains_key(c))
                .copied()
                .unwrap_or_else(|| {
                    // Below 2^62 + the groups started since: never near the
                    // end of the range.
                    let highest = self.groups.keys().chain(self.group_of.keys()).max();
                    highest.map_or(0, |h| {
                        h.checked_add(1).expect("names stay far below u64::MAX")
                    })
                }),
        }
    }
}

#[cfg(feature = "spoiling")]
impl Assignment {
    /// [`Assignment::update`], with every changed channel's digest worked
    /// out by itself.
    pub fn update_one_by_one(
        &mut self,
        after: &Community,
        tracker: &ReaderTracker,
        changed: &[Id],
    ) -> AssignmentChange {
        let missed = std::mem::replace(&mut self.missed, true);
        let change = self.update(after, tracker, changed);
        self.missed = missed;
        change
    }
}

/// A digest of the devices entitled to view a channel, each with its owner.
fn digest(readers: &Readers) -> [u8; 32] {
    let mut hash = Sha256::new();
    for (device, owner) in &readers.devices {
        hash.update(device.as_bytes());
        hash.update(owner.as_bytes());
    }
    hash.finalize().into()
}

/// The key devices are ordered by to commit a change to `group` made at
/// `head`, lowest first: the server lists the devices connected to it in
/// this order, and a device it doesn't list waits by its place in this
/// order among the group's leaves.
pub fn committer_order(group: Id, head: u64, device: &moose_crypto::keys::PublicKey) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"moose.v1 committer");
    hash.update(group.to_be_bytes());
    hash.update(head.to_be_bytes());
    hash.update(device.as_bytes());
    hash.finalize().into()
}
