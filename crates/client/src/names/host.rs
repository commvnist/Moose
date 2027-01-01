use std::collections::{BTreeMap, VecDeque};

use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_proto::v1::{Signed, community_entry::Change};

use super::{Around, Names};
use crate::requests::unanswered::Asked;
use crate::{Channel, Engine, Event, Id, Keep, Keys, Pending, Slot};

/// Engine's synchronous inputs and effects for the names state: names keys
/// held, made and told, the leaving schedule, lost-key state, member profiles
/// and bindings, and names read from the log.
pub(crate) struct NamesHost<'a> {
    pub(super) engine: &'a mut Engine,
}

impl<'a> NamesHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self { engine }
    }

    /// The engine's inputs alone, for calls that change nothing.
    pub(super) fn view(&self) -> NamesView<'_> {
        NamesView(self.engine)
    }

    pub(super) fn with_state<T>(
        &mut self,
        state: &mut Names,
        f: impl FnOnce(&mut Engine) -> T,
    ) -> T {
        std::mem::swap(&mut self.engine.names, state);
        let result = f(self.engine);
        std::mem::swap(&mut self.engine.names, state);
        result
    }

    pub(super) fn now(&self) -> u64 {
        self.engine.out.clock.now
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.engine.out.clock.now_ms
    }

    pub(super) fn clock_ms(&self) -> u64 {
        self.engine.clock_ms()
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.engine.identity()
    }

    pub(super) fn device_key(&self) -> PublicKey {
        self.engine.device.device_key()
    }

    pub(super) fn keys(&self) -> &Keys {
        &self.engine.keys
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.engine.replay.community.as_ref()
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.engine.groups.slots
    }

    #[allow(dead_code)]
    pub(super) fn channels(&self) -> &BTreeMap<Id, Channel> {
        &self.engine.messages.channels
    }

    #[allow(dead_code)]
    pub(super) fn channels_mut(&mut self) -> &mut BTreeMap<Id, Channel> {
        &mut self.engine.messages.channels
    }

    pub(super) fn signed_in(&self) -> bool {
        self.engine.signed_in()
    }

    pub(super) fn member(&self) -> bool {
        self.engine.member()
    }

    pub(super) fn is_reading(&self) -> bool {
        self.engine.is_reading()
    }

    pub(super) fn fetching_entries(&self) -> bool {
        self.engine.fetching_entries()
    }

    pub(super) fn submitting(&self) -> bool {
        self.engine.submitting()
    }

    pub(super) fn appears_offline(&self) -> Option<bool> {
        self.engine.appears_offline()
    }

    pub(super) fn text_channel_ids(&self) -> Vec<Id> {
        self.engine.text_channel_ids()
    }

    pub(super) fn slot_of(&self, channel: Id) -> Option<Id> {
        self.engine.slot_of(channel)
    }

    pub(super) fn slot_channels(&self, slot: Id) -> Vec<Id> {
        self.engine.slot_channels(slot)
    }

    pub(super) fn reads_texts(&self, channel: Id) -> bool {
        self.engine.reads_texts(channel)
    }

    pub(super) fn changes(&self) -> &VecDeque<Asked> {
        self.engine.changes()
    }

    pub(super) fn changes_mut(&mut self) -> &mut VecDeque<Asked> {
        self.engine.changes_mut()
    }

    pub(super) fn retried(&self) -> bool {
        self.engine.retried()
    }

    pub(super) fn set_retried(&mut self, retried: bool) {
        self.engine.set_retried(retried);
    }

    pub(super) fn event(&mut self, event: Event) {
        self.engine.out.tell(event);
    }

    pub(super) fn keep(&mut self, what: Keep) {
        self.engine.keep(what);
    }

    pub(super) fn fail(&mut self, channel: Option<Id>, message: impl Into<String>) {
        self.engine.fail(channel, message);
    }

    pub(super) fn reopen_statuses(&mut self) {
        self.engine.reopen_statuses();
    }

    pub(super) fn carry_names_key(&mut self, key: moose_core::names::NamesKey) {
        self.engine.device.carry_names_key(key);
    }

    pub(super) fn submit_next(&mut self, state: &mut Names) {
        self.with_state(state, |engine| engine.submit_next());
    }

    pub(super) fn pump(&mut self, state: &mut Names) {
        self.with_state(state, |engine| engine.pump());
    }

    pub(super) fn fetch_entries(&mut self, state: &mut Names) {
        self.with_state(state, |engine| engine.fetch_entries());
    }

    pub(super) fn set_time(&mut self, state: &mut Names, now_ms: u64) {
        self.with_state(state, |engine| engine.set_time(now_ms));
    }

    pub(super) fn sync_slot(&mut self, state: &mut Names, slot: Id) {
        self.with_state(state, |engine| engine.sync_slot(slot));
    }

    pub(super) fn queue_change(
        &mut self,
        state: &mut Names,
        change: Change,
        of: Option<[u8; 16]>,
        now_ms: u64,
        anew: bool,
    ) -> bool {
        self.with_state(state, |engine| {
            engine.queue_change(change, of, now_ms, anew)
        })
    }

    pub(super) fn ask_for_keyring(
        &mut self,
        state: &mut Names,
        channel: Id,
        below: Option<u64>,
        epochs: &[u64],
        not_from: &[PublicKey],
        for_names: bool,
    ) {
        self.with_state(state, |engine| {
            engine.ask_for_keyring(channel, below, epochs, not_from, for_names);
        });
    }
}

/// Engine's inputs for the names methods that only read it: an engine method
/// that takes `&self` cannot lend a [`NamesHost`].
pub(crate) struct NamesView<'a>(&'a Engine);

impl<'a> NamesView<'a> {
    pub(super) fn new(engine: &'a Engine) -> Self {
        Self(engine)
    }

    /// What those read that no longer go by a view.
    pub(super) fn around(&self) -> Around<'a> {
        self.0.names_around()
    }

    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.0.out.clock.now_ms
    }

    pub(super) fn clock_ms(&self) -> u64 {
        self.0.clock_ms()
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn device_key(&self) -> PublicKey {
        self.0.device.device_key()
    }

    pub(super) fn keys(&self) -> &Keys {
        &self.0.keys
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn log(&self) -> &[Signed] {
        &self.0.replay.log
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.0.groups.slots
    }

    pub(super) fn channels(&self) -> &BTreeMap<Id, Channel> {
        &self.0.messages.channels
    }

    pub(super) fn signed_in(&self) -> bool {
        self.0.signed_in()
    }

    pub(super) fn member(&self) -> bool {
        self.0.member()
    }

    pub(super) fn is_reading(&self) -> bool {
        self.0.is_reading()
    }

    pub(super) fn fetching_entries(&self) -> bool {
        self.0.fetching_entries()
    }

    pub(super) fn giving_back(&self) -> bool {
        self.0.giving_back()
    }

    pub(super) fn log_differs(&self) -> bool {
        self.0.log_differs()
    }

    pub(super) fn lost_branch_empty(&self) -> bool {
        self.0.lost_branch_empty()
    }

    pub(super) fn offered_branch_empty(&self) -> bool {
        self.0.offered_branch_empty()
    }

    pub(super) fn heads_settled(&self) -> bool {
        self.0.heads_settled()
    }

    pub(super) fn submitting(&self) -> bool {
        self.0.submitting()
    }

    pub(super) fn appears_offline(&self) -> Option<bool> {
        self.0.appears_offline()
    }

    pub(super) fn statuses_undecided_until(&self) -> Option<u64> {
        self.0.statuses_undecided_until()
    }

    pub(super) fn text_channel_ids(&self) -> Vec<Id> {
        self.0.text_channel_ids()
    }

    pub(super) fn slot_of(&self, channel: Id) -> Option<Id> {
        self.0.slot_of(channel)
    }

    pub(super) fn slot_newest(&self, slot: Id) -> u64 {
        self.0.slot_newest(slot)
    }

    pub(super) fn lead(&self, slot: Id) -> Id {
        self.0.lead(slot)
    }

    pub(super) fn reads_history(&self, channel: Id) -> bool {
        self.0.reads_history(channel)
    }

    pub(super) fn may_send(&self, channel: Id) -> bool {
        self.0.may_send(channel)
    }

    pub(super) fn may_commit(&self, slot: Id) -> bool {
        self.0.may_commit(slot)
    }

    pub(super) fn changes(&self) -> &VecDeque<Asked> {
        self.0.changes()
    }

    pub(super) fn submitted(&self) -> Option<&Asked> {
        self.0.submitted()
    }

    pub(super) fn pending_request(&self, such: impl Fn(&Pending) -> bool) -> bool {
        self.0.pending_requests().any(such)
    }
}
