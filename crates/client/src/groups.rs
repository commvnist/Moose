//! This device's place in each channel's group, the keys it lacks, the keys
//! others told it, and channels opened against the rules.
//!
//! The group state is private here: the openings judged from the log, the
//! keys told to the whole channel, the answers given to keyring requests, and
//! each channel's place in its group, what it lacks and what it waits for.
//! The engine reaches it through its own methods, and the groups logic reads
//! and changes engine state through [`host::GroupsHost`] (which gives the
//! inputs it reads and the effects it asks for) and [`host::GroupsView`] where
//! it only reads. The `impl Engine` wrappers in this file still have full
//! access to the engine's fields.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{Community, Id};
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::{
    Device, EncryptionError, Group, Head, HeldKey, KeyringSecret, KeyringTaken, group_id,
};
use moose_proto::v1 as pb;

use crate::layout::Seen;
use crate::out::Clock;
use crate::session::Session;
use crate::{ClientError, Engine, Keys, Outgoing, Readers, Signed};
use apart::{Stays, TextKey, Unopened};
use host::{GroupsHost, GroupsView};
use missing_keys::{Answered, LateAnswers, MissingKeys};
use opened::{Opening, Openings};
use place::{Awaits, Place, Started};
use slot::Slot;

pub(crate) mod apart;
mod host;
pub(crate) mod missing_keys;
pub(crate) mod opened;
pub(crate) mod place;
mod replies;
pub(crate) mod slot;
pub(crate) mod told_keys;

/// What groups may see of the engine. Made anew each time it is lent: nothing
/// in it changes while a method of the groups runs, as that calls nobody.
#[expect(dead_code, reason = "read as the methods are turned around")]
pub(crate) struct Around<'a> {
    pub(crate) keys: &'a Keys,
    pub(crate) device: &'a Device,
    pub(crate) session: &'a Session,
    pub(crate) seen: Seen<'a>,
    pub(crate) clock: Clock,
    pub(crate) online: Online<'a>,
    /// This device's log isn't the one the server keeps.
    pub(crate) log_differs: bool,
}

/// What presence knows of who is online, as groups may see it.
#[expect(dead_code, reason = "read as the methods are turned around")]
pub(crate) struct Online<'a> {
    pub(crate) who: &'a BTreeSet<PublicKey>,
    /// This connection has heard who is online.
    pub(crate) known: bool,
    /// Whether this member appears offline; `None` while that isn't known
    /// and still may be.
    pub(crate) appears_offline: Option<bool>,
    /// When that stops waiting for the app (ms).
    pub(crate) undecided_until: Option<u64>,
}

impl Around<'_> {
    /// Whether this device may send in a channel the slot carries, and so
    /// move its group; a replica's it never moves, nor one whose followers
    /// go by another log.
    pub(crate) fn may_commit(&self, slot: Id) -> bool {
        let may_send = |c| self.seen.may_send(c);
        !self.session.is_reading()
            && !self.log_differs
            && self.seen.slot_channels(slot).into_iter().any(may_send)
    }
}

/// One engine's groups: the openings judged, the keys told, the answers
/// given to others' keyring requests, each channel's place in its group, and
/// the groups this device holds.
#[derive(Default)]
pub(crate) struct Groups {
    /// Channels opened against the rules, and what the person accepted there.
    openings: Box<Openings>,
    /// Keys other members told, until one opens a text.
    pub(crate) told: told_keys::Told,
    /// The keyring requests this device answered lately, by who asked.
    pub(crate) answered: Answered,
    /// Each channel's keys kept outside a group, its place in one, and what
    /// it waits for.
    pub(crate) channels: BTreeMap<Id, ChannelKeys>,
    /// Each group this device holds or works on, by its named slot.
    pub(crate) slots: BTreeMap<Id, Slot>,
}

/// Kept keys as they are saved: each epoch's first confirmed key, else its
/// first key held, in epoch_keys, the only keys a version that knows no other
/// kind reads; every key but a confirmed one written there in more_keys, so a
/// key keeps its vouchers, or stays unchecked, here.
pub(crate) fn saved_keys(keys: &[HeldKey]) -> (Vec<pb::EpochKey>, Vec<pb::HeldKey>) {
    let mut first = BTreeMap::new();
    for k in keys.iter().filter(|k| k.is_confirmed()) {
        first.entry(k.epoch).or_insert(k.key);
    }
    for k in keys.iter().filter(|k| !k.is_confirmed()) {
        first.entry(k.epoch).or_insert(k.key);
    }
    let mut more = Vec::new();
    for k in keys {
        if !(k.is_confirmed() && first.get(&k.epoch) == Some(&k.key)) {
            more.push(pb::HeldKey {
                epoch: k.epoch,
                key: k.key.to_vec(),
                vouched_by: k.vouched_by.iter().map(|v| v.as_bytes().to_vec()).collect(),
                unchecked: k.unchecked,
            });
        }
    }
    let first = first
        .into_iter()
        .map(|(epoch, key)| pb::EpochKey {
            epoch,
            key: key.to_vec(),
        })
        .collect();
    (first, more)
}

/// One channel's group state: its keys kept outside a group, its place in
/// its group, what it lacks and what it waits for.
#[derive(Default)]
pub(crate) struct ChannelKeys {
    /// The channel's keys from a group no longer held (another device
    /// replaced it, or the channel moved out of it), kept until a group
    /// carrying the channel holds this device; or, when `inherited`, the
    /// keys this browser held under the account's keys before a key
    /// change, or those of a group too large for this device to start
    /// again ([`crate::Engine::taken_out`]), kept until a group holds this device.
    pub(crate) kept_keys: Vec<HeldKey>,
    /// This channel's place in its group, the keys it lacks and what it
    /// waits for.
    pub(crate) groups: ChannelGroups,
    /// `kept_keys` came from before a key change or from a large group: they
    /// open history, but don't make this device start a group of its own,
    /// since the members add it as they would any new device.
    pub(crate) inherited: bool,
    /// `kept_keys` came from a group that went on without this device (a
    /// replacement that left it out, or groups left when the server
    /// changed mode), so with shared groups this device may start one.
    /// Keys kept from a channel moving between groups don't count: the
    /// group it moved to is standing, and adds this device.
    pub(crate) left_out: bool,
}

/// Per-channel group state: this device's place, what it lacks and waits for,
/// and the keys it was told there.
#[derive(Default)]
pub(crate) struct ChannelGroups {
    stays: Stays,
    telling: told_keys::Telling,
    missing: MissingKeys,
    awaits: Option<Awaits>,
    lacks_told: bool,
    late_answers: LateAnswers,
    keyring: Vec<KeyringSecret>,
    keyring_claimed: BTreeSet<u64>,
    place: Place,
    out_ms: u64,
}

impl Groups {
    #[cfg(test)]
    pub(crate) fn keys_mut(&mut self, channel: Id) -> &mut ChannelKeys {
        self.channels.entry(channel).or_default()
    }

    /// Built anew, it is used as `before` was: nothing of the groups is the
    /// app's own choice.
    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        Self {
            openings: Box::new(Openings::restored(state)),
            ..Default::default()
        }
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        self.openings.save(state);
        let carried = |group: &Group| -> Vec<pb::CarriedChannel> {
            group
                .carried()
                .into_iter()
                .map(|c| {
                    let (epoch_keys, more_keys) = saved_keys(&c.keys);
                    pb::CarriedChannel {
                        channel: c.channel,
                        channel_start: c.channel_start,
                        group_start: c.group_start,
                        epoch_keys,
                        more_keys,
                        keys_checked: true,
                    }
                })
                .collect()
        };
        state.saved_groups = self
            .slots
            .iter()
            .filter_map(|(&name, s)| {
                let group = s.group.as_ref()?;
                let previous_head = s.previous.as_ref().and_then(Group::head);
                Some(pb::SavedGroup {
                    name,
                    start: group.start(),
                    channels: carried(group),
                    has_previous: s.previous.is_some(),
                    previous_start: s.previous.as_ref().map_or(0, Group::start),
                    previous_channels: s.previous.as_ref().map(carried).unwrap_or_default(),
                    sent_commit: s.sent_commit.clone().unwrap_or_default(),
                    unordered: s.unordered,
                    head_sequence: group.head().map_or(0, |h| h.sequence),
                    head_hash: group.head().map(|h| h.hash.to_vec()).unwrap_or_default(),
                    previous_head_sequence: previous_head.map_or(0, |h| h.sequence),
                    previous_head_hash: previous_head.map(|h| h.hash.to_vec()).unwrap_or_default(),
                })
            })
            .collect();
        state.groups_left = self
            .slots
            .iter()
            .filter_map(|(&group, s)| {
                let crate::groups::place::OutAt { epoch, hash } = s.out_at?;
                Some(pb::GroupLeft {
                    group,
                    epoch,
                    commit_hash: hash.to_vec(),
                })
            })
            .collect();
    }

    /// Restores the groups this device held and each channel's kept keys,
    /// once the log has been replayed so the device can load them.
    pub(crate) fn restore_saved(&mut self, state: &pb::ClientState, device: &mut Device) {
        // Kept keys as `save` splits them: each epoch's first confirmed
        // key, else its first key held, which more_keys lists too (read
        // as listed there), and every other. A state saved before keys
        // recorded who vouched for them (`checked` false) may hold a key a
        // member's keyring offered as its first: unchecked.
        // One that is damaged is left out: a keyring may bring it again.
        let held = |first: Vec<pb::EpochKey>, more: Vec<pb::HeldKey>, checked: bool| {
            let listed: BTreeSet<(u64, Vec<u8>)> =
                more.iter().map(|k| (k.epoch, k.key.clone())).collect();
            let first = first
                .into_iter()
                .filter(move |k| !listed.contains(&(k.epoch, k.key.clone())))
                .filter_map(|k| {
                    let key: [u8; 32] = k.key.try_into().ok()?;
                    Some(if checked {
                        HeldKey::confirmed(k.epoch, key)
                    } else {
                        HeldKey::unchecked(k.epoch, key)
                    })
                });
            let more = more.into_iter().filter_map(|k| {
                Some(HeldKey {
                    epoch: k.epoch,
                    key: k.key.try_into().ok()?,
                    vouched_by: k
                        .vouched_by
                        .iter()
                        .map(|v| PublicKey::from_bytes(v).ok())
                        .collect::<Option<_>>()?,
                    unchecked: k.unchecked,
                })
            });
            first.chain(more).collect::<Vec<_>>()
        };
        // A group that doesn't load is let go of, its keys kept: this device
        // comes into it again as one that a group went on without.
        let load = |device: &mut Device,
                    name: Id,
                    start: u64,
                    carried: Vec<moose_e2ee::encryption::CarriedChannel>,
                    head: Option<Head>| {
            let id = group_id(name, start);
            match device.load_group(&id, Vec::new(), head) {
                Ok(mut group) => {
                    for c in carried {
                        group.carry(c.channel, c.channel_start, c.group_start, c.keys);
                    }
                    Ok(group)
                }
                Err(_) => {
                    device.forget_group(&id);
                    Err(carried
                        .into_iter()
                        .map(|c| (c.channel, c.keys))
                        .collect::<Vec<_>>())
                }
            }
        };
        let mut lost: Vec<(Id, Vec<HeldKey>)> = Vec::new();
        for g in &state.saved_groups {
            let saved_head = |sequence: u64, hash: &[u8]| {
                <[u8; 32]>::try_from(hash)
                    .ok()
                    .map(|hash| Head { sequence, hash })
            };
            let head = saved_head(g.head_sequence, &g.head_hash);
            let previous_head = saved_head(g.previous_head_sequence, &g.previous_head_hash);
            let carried = |channels: &[pb::CarriedChannel]| {
                let carried = |c: &pb::CarriedChannel| moose_e2ee::encryption::CarriedChannel {
                    channel: c.channel,
                    channel_start: c.channel_start,
                    group_start: c.group_start,
                    keys: held(c.epoch_keys.clone(), c.more_keys.clone(), c.keys_checked),
                };
                channels.iter().map(carried).collect::<Vec<_>>()
            };
            let group = load(device, g.name, g.start, carried(&g.channels), head);
            let previous = g.has_previous.then(|| {
                let channels = carried(&g.previous_channels);
                load(device, g.name, g.previous_start, channels, previous_head)
            });
            let mut group = match group {
                Ok(group) => group,
                Err(keys) => {
                    lost.extend(keys);
                    match previous {
                        Some(Ok(previous)) => {
                            for c in previous.carried() {
                                lost.push((c.channel, c.keys));
                            }
                            device.forget_group(&group_id(g.name, g.previous_start));
                        }
                        Some(Err(keys)) => lost.extend(keys),
                        None => {}
                    }
                    continue;
                }
            };
            let previous = match previous {
                Some(Ok(previous)) => Some(previous),
                Some(Err(keys)) => {
                    for (channel, keys) in keys {
                        group.adopt_channel_keys(channel, keys);
                    }
                    None
                }
                None => None,
            };
            if !g.sent_commit.is_empty() {
                group.expect_own_commit(&g.sent_commit);
            }
            self.slots.insert(
                g.name,
                Slot {
                    group: Some(group),
                    previous,
                    unordered: g.unordered,
                    sent_commit: (!g.sent_commit.is_empty()).then_some(g.sent_commit.clone()),
                    ..Slot::default()
                },
            );
        }
        for left in &state.groups_left {
            let (epoch, hash) = (left.epoch, left.commit_hash.clone().try_into());
            self.slots.entry(left.group).or_default().out_at = hash
                .ok()
                .map(|hash| crate::groups::place::OutAt { epoch, hash });
        }
        for g in &state.groups {
            let keys = held(g.epoch_keys.clone(), g.more_keys.clone(), g.keys_checked);
            // Saved before groups were kept apart: the channel's own group,
            // whose epochs are the channel's.
            let mut load_channel = |start: u64| {
                let carried = moose_e2ee::encryption::CarriedChannel {
                    channel: g.channel,
                    channel_start: start,
                    group_start: start,
                    keys: keys.clone(),
                };
                load(device, g.channel, start, vec![carried], None).ok()
            };
            let group = g.has_group.then(|| load_channel(g.start)).flatten();
            let previous = g
                .has_previous
                .then(|| load_channel(g.previous_start))
                .flatten();
            let has_group = group.is_some();
            if let Some(group) = group {
                self.slots.insert(
                    g.channel,
                    Slot {
                        group: Some(group),
                        previous,
                        unordered: g.unordered,
                        sent_commit: (!g.sent_commit.is_empty()).then_some(g.sent_commit.clone()),
                        ..Slot::default()
                    },
                );
            }
            let (kept_keys, inherited, left_out) = if has_group {
                (Vec::new(), false, false)
            } else if g.has_group {
                (keys, false, true)
            } else {
                (keys, g.inherited, g.left_out)
            };
            let mut channel = ChannelKeys {
                kept_keys,
                inherited,
                left_out,
                ..ChannelKeys::default()
            };
            channel
                .groups
                .set_out_ms(g.waited_seconds.saturating_mul(1000));
            self.channels.insert(g.channel, channel);
        }
        // After the channels the loop above makes anew.
        for (channel, keys) in lost {
            let ch = self.channels.entry(channel).or_default();
            ch.kept_keys.extend(keys);
            ch.left_out = true;
        }
    }

    pub(crate) fn start_openings(&mut self, head: u64) {
        self.openings.start(head);
    }

    pub(crate) fn replay_openings(&mut self) {
        self.openings.replay();
    }

    pub(crate) fn replayed_openings(&mut self, community: Option<&Community>, me: &PublicKey) {
        self.openings.replayed(community, me);
    }

    pub(crate) fn answered_take_back(&mut self, asker: &PublicKey, channel: Id) {
        self.answered.take_back(asker, channel);
    }
}

impl ChannelGroups {
    /// Forgets what belonged to one connection; the place and what it lacks
    /// go on.
    pub(crate) fn disconnected(&mut self) {
        self.keyring.clear();
        self.missing.reconnected();
        self.stays.disconnected();
        self.telling.interrupted();
        self.keyring_claimed.clear();
        self.late_answers = LateAnswers::default();
    }

    pub(crate) fn set_out_ms(&mut self, out_ms: u64) {
        self.out_ms = out_ms;
    }

    pub(crate) fn forget_missing(&mut self) {
        self.missing = Default::default();
    }

    pub(crate) fn stays_rows_read(&mut self, rows: &[pb::StoredMessage], more: bool) {
        self.stays.rows_read(rows, more);
    }

    pub(crate) fn stays_unopened(&mut self, id: u64, text: Unopened, reads: bool) -> bool {
        self.stays.unopened(id, text, reads)
    }

    pub(crate) fn stays_done_with(&mut self, id: u64) {
        self.stays.done_with(id);
    }

    pub(crate) fn stays_key_of(&self, id: u64) -> TextKey {
        self.stays.key_of(id)
    }

    pub(crate) fn stays_row_came(&mut self, id: u64) {
        self.stays.row_came(id);
    }

    pub(crate) fn stays_ask_soon(&mut self, now: apart::Now) {
        self.stays.ask_soon(now);
    }

    pub(crate) fn late_answers_drop_request(&mut self, message: u64) {
        self.late_answers.drop_request(message);
    }

    pub(crate) fn late_answers_refused(&mut self, message: u64, now: u64) {
        self.late_answers.refused(message, now);
    }

    pub(crate) fn late_answers_put_off(&mut self, message: u64, at: u64) {
        self.late_answers.put_off(message, at);
    }

    pub(crate) fn late_answers_answered(&mut self, delivery: &pb::KeyringDelivery, by: &PublicKey) {
        self.late_answers.answered(delivery, by);
    }

    pub(crate) fn late_answers_keep(
        &mut self,
        message: u64,
        request: &crate::Opened,
        among: usize,
    ) {
        self.late_answers.keep(message, request, among);
    }

    pub(crate) fn keyring_position(&self, delivery: &pb::KeyringDelivery) -> Option<usize> {
        self.keyring.iter().position(|s| s.asked_for(delivery))
    }

    pub(crate) fn keyring_len(&self) -> usize {
        self.keyring.len()
    }

    pub(crate) fn keyring_at(&self, i: usize) -> Option<&KeyringSecret> {
        self.keyring.get(i)
    }

    pub(crate) fn keyring_claimed(&self, id: u64) -> bool {
        self.keyring_claimed.contains(&id)
    }

    pub(crate) fn claim_keyring(&mut self, id: u64) {
        self.keyring_claimed.insert(id);
    }

    pub(crate) fn missing_answered(
        &mut self,
        by: PublicKey,
        newest_request: bool,
        taken: &KeyringTaken,
        group: &Group,
        channel: Id,
    ) {
        self.missing
            .answered(by, newest_request, taken, group, channel);
    }

    pub(crate) fn missing_may_open(&self, group: &Group, channel: Id) -> Vec<u64> {
        self.missing.may_open(group, channel)
    }

    pub(crate) fn missing_note(&mut self, id: u64, epoch: u64, failed: bool) {
        self.missing.note(id, epoch, failed);
    }

    pub(crate) fn missing_done_with(&mut self, id: u64) {
        self.missing.done_with(id);
    }

    pub(crate) fn missing_opened(&mut self, id: u64, now: u64) {
        self.missing.opened(id, now);
    }

    #[cfg(test)]
    pub(crate) fn missing_remembers(&self, id: u64) -> bool {
        self.missing.remembers(id)
    }
}

impl Engine {
    // Groups work can enqueue requests and events. Some host callbacks swap
    // the state back into the engine and call functions that enter Groups
    // again, so never call this while Groups is already borrowed here.
    fn with_groups<T>(&mut self, f: impl FnOnce(&mut Groups, &mut GroupsHost<'_>) -> T) -> T {
        let mut groups = std::mem::take(&mut self.groups);
        self.groups.channels = std::mem::take(&mut groups.channels);
        self.groups.slots = std::mem::take(&mut groups.slots);
        let result = f(&mut groups, &mut GroupsHost::new(self));
        groups.channels = std::mem::take(&mut self.groups.channels);
        groups.slots = std::mem::take(&mut self.groups.slots);
        self.groups = groups;
        result
    }

    pub(crate) fn stands_in_another(&mut self, slot: Id, channel: Id) {
        self.with_groups(|groups, host| groups.stands_in_another(host, slot, channel));
    }

    pub(crate) fn now_in(&self, channel: Id) -> apart::Now {
        self.groups.now_in(&GroupsView::new(self), channel)
    }

    pub(crate) fn stepped(&mut self, slot: Id) {
        self.with_groups(|groups, host| groups.stepped(host, slot));
    }

    pub(crate) fn stays_saved(&self) -> Vec<pb::ChannelStay> {
        self.groups.stays_saved(&GroupsView::new(self))
    }

    pub(crate) fn restore_stays(&mut self, stays: &[pb::ChannelStay]) {
        self.with_groups(|groups, host| groups.restore_stays(host, stays));
    }

    pub(crate) fn judge_opening(
        &self,
        signed: &Signed,
        entry: &pb::CommunityEntry,
    ) -> opened::Judged {
        self.groups
            .judge_opening(&GroupsView::new(self), signed, entry)
    }

    pub(crate) fn openings_after(
        &mut self,
        entry: &pb::CommunityEntry,
        effect: &moose_core::community::Effect,
        judged: opened::Judged,
    ) -> Vec<Id> {
        self.with_groups(|groups, host| groups.openings_after(host, entry, effect, judged))
    }

    pub(crate) fn waits(&self, channel: Id, next: &Outgoing) -> bool {
        self.groups.waits(&GroupsView::new(self), channel, next)
    }

    pub(crate) fn pass_waiting(&mut self, channel: Id) {
        self.with_groups(|groups, host| groups.pass_waiting(host, channel));
    }

    pub fn texts_waiting(&self) -> Vec<(Id, u64)> {
        self.groups.texts_waiting(&GroupsView::new(self))
    }

    pub fn opening(&self, channel: Id) -> Option<&Opening> {
        self.groups.opening(channel)
    }

    pub(crate) fn gets_no_keys(&self, channel: Id, member: &PublicKey) -> bool {
        self.groups
            .gets_no_keys(&GroupsView::new(self), channel, member)
    }

    pub fn send_anyway(&mut self, channel: Id, mark: u64, now_ms: u64) {
        let changed =
            self.with_groups(|groups, host| groups.send_anyway(host, channel, mark, now_ms));
        if changed {
            self.pump();
        }
    }

    pub(crate) fn ask_keyring(
        &mut self,
        channel: Id,
        missing_older: bool,
        wrong_key: Option<u64>,
        failed_from: BTreeSet<PublicKey>,
    ) {
        self.with_groups(|groups, host| {
            groups.ask_keyring(host, channel, missing_older, wrong_key, failed_from);
        });
    }

    pub(crate) fn no_longer_there(&mut self, channel: Id, ids: &[u64], came: &pb::Messages) {
        self.with_groups(|groups, host| groups.no_longer_there(host, channel, ids, came));
    }

    pub(crate) fn ask_for_keyring(
        &mut self,
        channel: Id,
        below: Option<u64>,
        epochs: &[u64],
        not_from: &[PublicKey],
        for_names: bool,
    ) {
        self.with_groups(|groups, host| {
            groups.ask_for_keyring(host, channel, below, epochs, not_from, for_names);
        });
    }

    pub(crate) fn tell_lacking(&mut self) {
        self.with_groups(|groups, host| groups.tell_lacking(host));
    }

    pub(crate) fn missing_keys_wakeup(&self) -> Option<u64> {
        self.groups.missing_keys_wakeup(&GroupsView::new(self))
    }

    pub(crate) fn missing_keys_tick(&mut self) {
        self.with_groups(|groups, host| groups.missing_keys_tick(host));
    }

    pub(crate) fn told_keys_wakeup(&self) -> Option<u64> {
        self.groups.told_keys_wakeup(&GroupsView::new(self))
    }

    pub(crate) fn told_keys_tick(&mut self) {
        self.with_groups(|groups, host| groups.told_keys_tick(host));
    }

    pub(crate) fn tells_next(&mut self, channel: Id) -> Option<pb::Content> {
        self.with_groups(|groups, host| groups.tells_next(host, channel))
    }

    pub(crate) fn said(&mut self, channel: Id, content: &pb::Content, (id, at): (u64, u64)) {
        self.with_groups(|groups, host| groups.said(host, channel, content, (id, at)));
    }

    pub(crate) fn unsaid(&mut self, channel: Id, content: &pb::Content, behind: bool) {
        self.with_groups(|groups, host| groups.unsaid(host, channel, content, behind));
    }

    pub(crate) fn keys_said(
        &mut self,
        channel: Id,
        (id, at): (u64, u64),
        (device, by, epoch): (PublicKey, PublicKey, u64),
        kind: &pb::content::Kind,
    ) {
        self.with_groups(|groups, host| {
            groups.keys_said(host, channel, (id, at), (device, by, epoch), kind);
        });
    }

    pub(crate) fn open_with_told(&mut self, channel: Id) {
        self.with_groups(|groups, host| groups.open_with_told(host, channel));
    }

    pub(crate) fn replace_in_turn(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        self.with_groups(|groups, host| groups.replace_in_turn(host, slot, at))
    }

    pub(crate) fn is_bounded(&self, slot: Id) -> bool {
        self.groups.is_bounded(&GroupsView::new(self), slot)
    }

    pub(crate) fn heard_beside(&mut self, slot: Id, who: PublicKey) {
        self.with_groups(|groups, host| groups.heard_beside(host, slot, who));
    }

    pub(crate) fn start_again(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        self.with_groups(|groups, host| groups.start_again(host, slot, at))
    }

    pub(crate) fn let_go(&mut self, slot: Id) -> Result<(), ClientError> {
        self.with_groups(|groups, host| groups.let_go(host, slot))
    }

    pub(crate) fn somebody_may_add_anew(&mut self) {
        self.with_groups(|groups, host| groups.somebody_may_add_anew(host));
    }

    pub(crate) fn asked_to_add_anew(&mut self, ask: &pb::ToAddAnew) {
        self.with_groups(|groups, host| groups.asked_to_add_anew(host, ask));
    }

    pub(crate) fn asked_anew(&self, slot: Id, group: &Group) -> BTreeSet<PublicKey> {
        self.groups.asked_anew(&GroupsView::new(self), slot, group)
    }

    pub(crate) fn added_anew(&mut self, slot: Id) {
        self.with_groups(|groups, host| groups.added_anew(host, slot));
    }

    pub(crate) fn holds_me(&self, readers: &Readers) -> bool {
        self.groups.holds_me(&GroupsView::new(self), readers)
    }

    pub(crate) fn contested(&self) -> bool {
        self.groups.contested(&GroupsView::new(self))
    }

    pub(crate) fn outside_paused(&mut self) {
        self.with_groups(|groups, host| groups.outside_paused(host));
    }

    pub(crate) fn outside_ended(&mut self, slot: Id) {
        self.with_groups(|groups, host| groups.outside_ended(host, slot));
    }

    pub(crate) fn all_outside_ended(&mut self) {
        self.with_groups(|groups, host| groups.all_outside_ended(host));
    }

    pub(crate) fn waited_ms(&self, channel: Id) -> u64 {
        self.groups.waited_ms(&GroupsView::new(self), channel)
    }

    pub(crate) fn taken_out(&mut self, slot: Id, group: &Group, readers: &Readers) {
        self.with_groups(|groups, host| groups.taken_out(host, slot, group, readers));
    }

    pub(crate) fn note_meddling(&mut self, slot: Id, by: PublicKey, before: u64, epoch: u64) {
        self.with_groups(|groups, host| {
            groups.note_meddling(host, slot, by, before, epoch);
        });
    }

    pub(crate) fn note_broken(
        &mut self,
        slot: Id,
        by: Option<PublicKey>,
        before: u64,
        epoch: u64,
        sure: bool,
    ) {
        self.with_groups(|groups, host| {
            groups.note_broken(host, slot, by, before, epoch, sure);
        });
    }

    pub(crate) fn own_change_ordered(&mut self, slot: Id, started: bool) {
        self.with_groups(|groups, host| groups.own_change_ordered(host, slot, started));
    }

    pub(crate) fn noted_saved(&self) -> Vec<pb::GroupNoted> {
        self.groups.noted_saved(&GroupsView::new(self))
    }

    pub(crate) fn restore_noted(&mut self, groups: &[pb::GroupNoted]) {
        self.with_groups(|state, host| state.restore_noted(host, groups));
    }

    pub(crate) fn renamed(&mut self, old: PublicKey, new: PublicKey) {
        self.with_groups(|groups, host| groups.renamed(host, old, new));
    }

    pub(crate) fn server_ahead(&self) -> Option<i64> {
        self.groups.server_ahead(&GroupsView::new(self))
    }

    pub(crate) fn clocks_agree(&self) -> bool {
        self.groups.clocks_agree(&GroupsView::new(self))
    }

    pub(crate) fn is_their_doing(&self, e: &EncryptionError) -> bool {
        self.groups.is_their_doing(&GroupsView::new(self), e)
    }

    pub(crate) fn left_out_by(&self, slot: Id) -> Vec<Started> {
        self.groups.left_out_by(&GroupsView::new(self), slot)
    }

    pub(crate) fn could_be_added(&self) -> bool {
        self.groups.could_be_added(&GroupsView::new(self))
    }

    pub(crate) fn look_outside(&mut self) {
        self.with_groups(|groups, host| groups.look_outside(host));
    }

    pub(crate) fn tell_contested(&mut self) {
        self.with_groups(|groups, host| groups.tell_contested(host));
    }

    pub(crate) fn tell_unlisted(&mut self, channels: &[Id]) {
        self.with_groups(|groups, host| groups.tell_unlisted(host, channels));
    }

    pub(crate) fn inside(&mut self, slot: Id) {
        self.with_groups(|groups, host| groups.inside(host, slot));
    }

    pub(crate) fn outside(&mut self, slot: Id) {
        self.with_groups(|groups, host| groups.outside(host, slot));
    }

    pub(crate) fn online_changed(&mut self) {
        self.with_groups(|groups, host| groups.online_changed(host));
    }

    pub(crate) fn restart_claimed(&mut self, slot: Id, lease: &pb::CommitLease) {
        self.with_groups(|groups, host| groups.restart_claimed(host, slot, lease));
    }

    pub(crate) fn may_restart(&mut self, slot: Id) -> bool {
        self.with_groups(|groups, host| groups.may_restart(host, slot))
    }
}
