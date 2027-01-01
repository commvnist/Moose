use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, community_entry::Change};

use super::sealed::Pay;
use crate::{Engine, Event, Id, Outgoing, Pending, Request, Signed, only_renews};

/// Engine's synchronous inputs and effects for the outbox state: sealed
/// sending, token renewal, and the slow-mode records.
pub(super) struct OutboxHost<'a>(&'a mut Engine);

impl<'a> OutboxHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> OutboxView<'_> {
        OutboxView(self.0)
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.0.out.clock.now_ms
    }

    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn space(&self) -> u64 {
        self.0.space()
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn log_head(&self) -> u64 {
        self.0.log_head()
    }

    pub(super) fn server_now(&self) -> u64 {
        self.0.session.server_clock().at(self.0.out.clock.now)
    }

    pub(super) fn waits_until(&self, at: u64) -> u64 {
        self.0.waits_until(at)
    }

    pub(super) fn may_send(&self, channel: Id) -> bool {
        self.0.may_send(channel)
    }

    pub(super) fn event(&mut self, event: Event) {
        self.0.out.tell(event);
    }

    pub(super) fn request(&mut self, pending: Pending, request: Request) {
        self.0.request(pending, request);
    }

    pub(super) fn set_time(&mut self, now_ms: u64) {
        self.0.set_time(now_ms);
    }

    pub(super) fn take_request(&mut self, id: u64) -> Option<(Pending, Request)> {
        self.0.take_inflight_request(id)
    }

    pub(super) fn requeue(&mut self, at: u64, pending: Pending, request: Request) {
        self.0.queue_request_at(at, pending, request);
    }

    pub(super) fn taken_back_since(&mut self, pending: &Pending) -> bool {
        self.0.taken_back_since(pending)
    }

    pub(super) fn drop_token_pending(&mut self) {
        self.0
            .out
            .requests
            .retain_pending_requests(|pending| !matches!(pending, Pending::Tokens));
    }

    pub(super) fn carry_token_key(&mut self, key: [u8; 32]) {
        self.0.device.carry_token_key(key);
    }

    pub(super) fn carry_no_token_key(&mut self) {
        self.0.device.carry_no_token_key();
    }

    pub(super) fn idle_slots(&self) -> Vec<Id> {
        self.0
            .groups
            .slots
            .iter()
            .filter(|(_, s)| !s.busy)
            .map(|(&slot, _)| slot)
            .collect()
    }

    pub(super) fn sync_slot(&mut self, slot: Id) {
        self.0.sync_slot(slot);
    }

    /// The slot's send is refused: it goes again, and its group is synced.
    pub(super) fn send_slot_again(&mut self, slot: Id) {
        let s = self.0.groups.slots.entry(slot).or_default();
        s.busy = false;
        s.again = true;
        self.0.sync_slot(slot);
    }

    pub(super) fn queue_renewal_change(&mut self) {
        self.0
            .changes_mut()
            .push_back(Change::SetCommunity(pb::SetCommunity::default()).into());
    }

    pub(super) fn drop_renewal_changes(&mut self) {
        self.0
            .changes_mut()
            .retain(|asked| !only_renews(&asked.change));
    }

    /// Lets `f` change the payment of the text at the front of `channel`'s
    /// queue, if it is one.
    pub(super) fn front_text_pay(&mut self, channel: Id, f: impl FnOnce(&mut Pay) -> bool) -> bool {
        let Some(Outgoing::Text(text)) = self
            .0
            .outbox
            .queues
            .get_mut(&channel)
            .and_then(|q| q.front_mut())
        else {
            return false;
        };
        f(&mut text.pay)
    }
}

/// Engine's inputs for the outbox methods that only read it: an engine method
/// that takes `&self` cannot lend an [`OutboxHost`].
pub(super) struct OutboxView<'a>(&'a Engine);

impl<'a> OutboxView<'a> {
    pub(super) fn new(engine: &'a Engine) -> Self {
        Self(engine)
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.0.out.clock.now_ms
    }

    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn signed_in(&self) -> bool {
        self.0.signed_in()
    }

    pub(super) fn member(&self) -> bool {
        self.0.member()
    }

    pub(super) fn space(&self) -> u64 {
        self.0.space()
    }

    pub(super) fn relaying(&self) -> bool {
        self.0.relaying()
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn log(&self) -> &[Signed] {
        self.0.log()
    }

    pub(super) fn log_head(&self) -> u64 {
        self.0.log_head()
    }

    pub(super) fn is_reading(&self) -> bool {
        self.0.is_reading()
    }

    pub(super) fn log_differs(&self) -> bool {
        self.0.log_differs()
    }

    pub(super) fn appears_offline(&self) -> Option<bool> {
        self.0.appears_offline()
    }

    pub(super) fn submitting(&self) -> bool {
        self.0.submitting()
    }

    pub(super) fn changes_empty(&self) -> bool {
        self.0.changes().is_empty()
    }

    pub(super) fn server_clock_at(&self, now: u64) -> u64 {
        self.0.session.server_clock().at(now)
    }

    pub(super) fn waits_until(&self, at: u64) -> u64 {
        self.0.waits_until(at)
    }

    pub(super) fn text_channel_ids(&self) -> Vec<Id> {
        self.0.text_channel_ids()
    }

    pub(super) fn may_send(&self, channel: Id) -> bool {
        self.0.may_send(channel)
    }
}
