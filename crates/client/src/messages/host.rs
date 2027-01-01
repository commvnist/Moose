use std::collections::{BTreeMap, VecDeque};

use moose_core::keys::PublicKey;
use moose_proto::v1::Stay;

use crate::{Channel, Engine, Id, Keep, Queued, SentText};

/// Engine's synchronous inputs and effects for the messages state: what this
/// device sent and hears of it.
pub(super) struct MessagesHost<'a>(&'a mut Engine);

impl<'a> MessagesHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    /// The stay this device is in, which its numbers go by.
    pub(super) fn here(&self) -> Stay {
        self.0.here()
    }

    pub(super) fn sent(&self) -> &VecDeque<SentText> {
        &self.0.messages.sent
    }

    pub(super) fn sent_mut(&mut self) -> &mut VecDeque<SentText> {
        &mut self.0.messages.sent
    }

    pub(super) fn channels_mut(&mut self) -> &mut BTreeMap<Id, Channel> {
        &mut self.0.messages.channels
    }

    pub(super) fn keep(&mut self, what: Keep) {
        self.0.keep(what);
    }

    pub(super) fn ask_late(&mut self, channel: Id) {
        self.0.ask_late(channel);
    }

    pub(super) fn change_was_lost(&mut self, channel: Id, text: &Queued) {
        self.0.change_was_lost(channel, text);
    }
}
