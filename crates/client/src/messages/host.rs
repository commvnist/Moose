use std::collections::{BTreeMap, VecDeque};

use moose_core::community::Community;
use moose_core::keys::{PublicKey, SigningKey};
use moose_proto::v1::Stay;

use crate::{Channel, Engine, Event, Id, Keep, Pending, Queued, Request, SentText, Signed, Slot};

/// Engine's synchronous inputs and effects for the messages state: what this
/// device sent and hears of it, moderation, and the clocks messages use.
pub(super) struct MessagesHost<'a>(&'a mut Engine);

impl<'a> MessagesHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> MessagesView<'_> {
        MessagesView(self.0)
    }

    pub(super) fn now(&self) -> u64 {
        self.0.now
    }

    pub(super) fn server_now(&self) -> u64 {
        self.0.server_clock.at(self.0.now)
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.community.as_ref()
    }

    pub(super) fn signed_in(&self) -> bool {
        self.0.signed_in
    }

    pub(super) fn is_relayed(&self) -> bool {
        self.0.is_relayed()
    }

    pub(super) fn device_signing_key(&self) -> &SigningKey {
        &self.0.keys.device
    }

    pub(super) fn log_head(&self) -> u64 {
        self.0.log_head()
    }

    pub(super) fn slot_of(&self, channel: Id) -> Option<Id> {
        self.0.slot_of(channel)
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.0.slots
    }

    /// The stay this device is in, which its numbers go by.
    pub(super) fn here(&self) -> Stay {
        self.0.here()
    }

    pub(super) fn sent(&self) -> &VecDeque<SentText> {
        &self.0.sent
    }

    pub(super) fn sent_mut(&mut self) -> &mut VecDeque<SentText> {
        &mut self.0.sent
    }

    pub(super) fn channels_mut(&mut self) -> &mut BTreeMap<Id, Channel> {
        &mut self.0.channels
    }

    pub(super) fn event(&mut self, event: Event) {
        self.0.events.push(event);
    }

    pub(super) fn request(&mut self, pending: Pending, request: Request) {
        self.0.request(pending, request);
    }

    pub(super) fn keep(&mut self, what: Keep) {
        self.0.keep(what);
    }

    pub(super) fn fail(&mut self, channel: Option<Id>, message: impl Into<String>) {
        self.0.fail(channel, message);
    }

    pub(super) fn set_time(&mut self, now_ms: u64) {
        self.0.set_time(now_ms);
    }

    pub(super) fn news(&mut self) {
        self.0.news();
    }

    pub(super) fn ask_late(&mut self, channel: Id) {
        self.0.ask_late(channel);
    }

    pub(super) fn change_was_lost(&mut self, channel: Id, text: &Queued) {
        self.0.change_was_lost(channel, text);
    }
}

/// Engine's inputs for the messages methods that only read it: an engine
/// method that takes `&self` cannot lend a [`MessagesHost`].
pub(super) struct MessagesView<'a>(&'a Engine);

impl<'a> MessagesView<'a> {
    pub(super) fn new(engine: &'a Engine) -> Self {
        Self(engine)
    }

    pub(super) fn now(&self) -> u64 {
        self.0.now
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.community.as_ref()
    }

    /// The server's time where this device's is `now`.
    pub(super) fn server_clock_at(&self, now: u64) -> u64 {
        self.0.server_clock.at(now)
    }

    pub(super) fn log(&self) -> &[Signed] {
        self.0.log()
    }

    pub(super) fn log_head(&self) -> u64 {
        self.0.log_head()
    }

    pub(super) fn slot_of(&self, channel: Id) -> Option<Id> {
        self.0.slot_of(channel)
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.0.slots
    }
}
