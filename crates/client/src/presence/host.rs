use moose_core::community::Community;
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::names::{NamesKey, NamesKeys};

use crate::names::lost::Missing;
use crate::{Engine, Event, Keep, Pending, Request};

/// Engine's synchronous inputs and effects for the status state machine.
pub(super) struct PresenceHost<'a>(&'a mut Engine);

impl<'a> PresenceHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> PresenceView<'_> {
        PresenceView(self.0)
    }

    pub(super) fn look_for_names_key(&mut self) {
        self.0.look_for_names_key();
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

    pub(super) fn set_time(&mut self, now_ms: u64) {
        self.0.set_time(now_ms);
    }
}

/// Engine's inputs for the status methods that only read it: an engine
/// method that takes `&self` cannot lend a [`PresenceHost`].
pub(super) struct PresenceView<'a>(&'a Engine);

impl<'a> PresenceView<'a> {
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
        self.0.community.as_ref()
    }

    pub(super) fn names_keys(&self) -> &NamesKeys {
        self.0.names_keys()
    }

    pub(super) fn device_signing_key(&self) -> &SigningKey {
        &self.0.keys.device
    }

    pub(super) fn newest_names_key_held(&self) -> Option<NamesKey> {
        self.0.newest_names_key_held()
    }

    pub(super) fn newest_missing(&self) -> Option<&Missing> {
        self.0.newest_missing()
    }

    pub(super) fn server_now(&self) -> u64 {
        self.0.session.server_clock.at(self.0.out.clock.now)
    }

    pub(super) fn is_reading(&self) -> bool {
        self.0.is_reading()
    }

    pub(super) fn waits_until(&self, at: u64) -> u64 {
        self.0.waits_until(at)
    }
}
