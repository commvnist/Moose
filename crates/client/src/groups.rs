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

use std::collections::BTreeSet;

use moose_core::community::{Community, Id};
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::{EncryptionError, EpochKey, Group, KeyringSecret, KeyringTaken};
use moose_proto::v1 as pb;

use crate::{ClientError, Engine, Outgoing, Readers, Signed};
use apart::{Stays, TextKey, Unopened};
use host::{GroupsHost, GroupsView};
use missing_keys::{Answered, LateAnswers, MissingKeys};
use opened::{Opening, Openings};
use place::{Awaits, Place, Started};

pub(crate) mod apart;
mod host;
pub(crate) mod missing_keys;
pub(crate) mod opened;
pub(crate) mod place;
mod replies;
pub(crate) mod told_keys;

/// One engine's groups: the openings judged, the keys told, and the answers
/// given to others' keyring requests.
#[derive(Default)]
pub(crate) struct Groups {
    /// Channels opened against the rules, and what the person accepted there.
    openings: Box<Openings>,
    /// Keys other members told, until one opens a text.
    told: told_keys::Told,
    /// The keyring requests this device answered lately, by who asked.
    answered: Answered,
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

    pub(crate) fn told_find(&self, channel: Id, text: &Unopened) -> TextKey {
        self.told.find(channel, text)
    }

    pub(crate) fn told_done_with(&mut self, channel: Id, epoch: u64, key: &EpochKey) {
        self.told.done_with(channel, epoch, key);
    }

    pub(crate) fn answered_count(
        &mut self,
        asker: PublicKey,
        channel: Id,
        now: u64,
    ) -> Result<(), u64> {
        self.answered.count(asker, channel, now)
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
        let result = f(&mut groups, &mut GroupsHost::new(self));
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

    pub(crate) fn let_in(&self, channel: Id, member: &PublicKey) -> bool {
        self.groups.let_in(channel, member)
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

    pub(crate) fn reads_history(&self, channel: Id) -> bool {
        self.groups.reads_history(&GroupsView::new(self), channel)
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
