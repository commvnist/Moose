use std::collections::{BTreeMap, VecDeque};

use moose_core::community::{Community, Id};
use moose_core::keys::{PublicKey, SigningKey};

use super::History;
use crate::{Engine, Event, Keep, Outgoing, Pending, Queued, Request, Signed};

/// Engine's synchronous inputs and effects for the history state: the log
/// held, its head, the heads gossiped, and trust in it.
pub(super) struct HistoryHost<'a>(&'a mut Engine);

impl<'a> HistoryHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> HistoryView<'_> {
        HistoryView(self.0)
    }

    fn with_state<T>(&mut self, state: &mut History, f: impl FnOnce(&mut Engine) -> T) -> T {
        std::mem::swap(&mut self.0.history, state);
        let result = f(self.0);
        std::mem::swap(&mut self.0.history, state);
        result
    }

    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.0.out.clock.now_ms
    }

    pub(super) fn signed_in(&self) -> bool {
        self.0.signed_in()
    }

    pub(super) fn member(&self) -> bool {
        self.0.member()
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn device_key(&self) -> PublicKey {
        self.0.keys.device.public()
    }

    pub(super) fn signing_key(&self) -> &SigningKey {
        &self.0.keys.identity
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn log(&self) -> &[Signed] {
        &self.0.replay.log
    }

    pub(super) fn channels(&self) -> &BTreeMap<Id, VecDeque<Outgoing>> {
        &self.0.outbox.queues
    }

    pub(super) fn channels_mut(&mut self) -> &mut BTreeMap<Id, VecDeque<Outgoing>> {
        &mut self.0.outbox.queues
    }

    pub(super) fn appears_offline(&self) -> Option<bool> {
        self.0.appears_offline()
    }

    pub(super) fn event(&mut self, event: Event) {
        self.0.out.tell(event);
    }

    pub(super) fn keep(&mut self, what: Keep) {
        self.0.keep(what);
    }

    pub(super) fn request(&mut self, pending: Pending, request: Request) {
        self.0.request(pending, request);
    }

    pub(super) fn news(&mut self) {
        self.0.news();
    }

    pub(super) fn set_time(&mut self, state: &mut History, now_ms: u64) {
        self.with_state(state, |engine| engine.set_time(now_ms));
    }

    pub(super) fn sync_channel(&mut self, state: &mut History, channel: Id) {
        self.with_state(state, |engine| engine.sync_channel(channel));
    }

    pub(super) fn take_entry(&mut self, state: &mut History, entry: &Signed) -> Vec<Id> {
        self.with_state(state, |engine| engine.take_entry(entry))
    }

    pub(super) fn after_entry(&mut self, state: &mut History, changed: Vec<Id>) {
        self.with_state(state, |engine| engine.after_entry(changed));
    }

    pub(super) fn stop_sending(&mut self, state: &mut History) {
        self.with_state(state, |engine| engine.stop_sending());
    }

    pub(super) fn forget_queued(
        &mut self,
        state: &mut History,
        send_id: &[u8; 16],
    ) -> Option<Vec<u8>> {
        self.with_state(state, |engine| engine.forget_queued(send_id))
    }
}

/// Engine's inputs for the history methods that only read it: an engine method
/// that takes `&self` cannot lend a [`HistoryHost`].
pub(super) struct HistoryView<'a>(&'a Engine);

impl<'a> HistoryView<'a> {
    pub(super) fn new(engine: &'a Engine) -> Self {
        Self(engine)
    }

    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.0.out.clock.now_ms
    }

    pub(super) fn member(&self) -> bool {
        self.0.member()
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn log(&self) -> &[Signed] {
        &self.0.replay.log
    }

    pub(super) fn channels(&self) -> &BTreeMap<Id, VecDeque<Outgoing>> {
        &self.0.outbox.queues
    }

    pub(super) fn appears_offline(&self) -> Option<bool> {
        self.0.appears_offline()
    }

    pub(super) fn moved_away(&self) -> bool {
        self.0.moved_away().is_some()
    }

    pub(super) fn opening_exists(&self, channel: Id) -> bool {
        self.0.opening(channel).is_some()
    }

    pub(super) fn says_nothing(&self, channel: Id, text: &Queued) -> bool {
        self.0.says_nothing(channel, text)
    }

    pub(super) fn statuses_undecided_until(&self) -> Option<u64> {
        self.0.statuses_undecided_until()
    }

    pub(super) fn waits_until(&self, at: u64) -> u64 {
        self.0.waits_until(at)
    }
}
