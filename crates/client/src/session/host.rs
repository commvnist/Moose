use moose_core::community::Community;
use moose_core::keys::{PublicKey, SigningKey};
use moose_proto::v1::{self as pb, Signed, client_frame::Request, community_entry::Change};

use super::Session;
use crate::{Engine, Event};

/// Engine's synchronous inputs and effects for the session state: sign-in,
/// the connection's server and space, replicas and relays, and the moves and
/// failovers that change them.
pub(super) struct SessionHost<'a>(&'a mut Engine);

impl<'a> SessionHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> SessionView<'_> {
        SessionView(self.0)
    }

    fn with_state<T>(&mut self, state: &mut Session, f: impl FnOnce(&mut Engine) -> T) -> T {
        std::mem::swap(&mut self.0.session, state);
        let result = f(self.0);
        std::mem::swap(&mut self.0.session, state);
        result
    }

    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.0.out.clock.now_ms
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn signing_key(&self) -> &SigningKey {
        &self.0.keys.identity
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.community.as_ref()
    }

    pub(super) fn event(&mut self, event: Event) {
        self.0.out.tell(event);
    }

    pub(super) fn push_frame(&mut self, frame: Vec<u8>) {
        self.0.out.frame(frame);
    }

    /// Says whether requests other than reads are to be dropped. Call it
    /// wherever what [`Engine::is_reading`] answers may change.
    pub(super) fn reads_only(&mut self, reads_only: bool) {
        self.0.out.requests.set_reads_only(reads_only);
    }

    pub(super) fn request(
        &mut self,
        state: &mut Session,
        pending: crate::Pending,
        request: Request,
    ) {
        self.with_state(state, |engine| engine.request(pending, request));
    }

    pub(super) fn pump(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.pump());
    }

    pub(super) fn set_time(&mut self, state: &mut Session, now_ms: u64) {
        self.with_state(state, |engine| engine.set_time(now_ms));
    }

    pub(super) fn change(&mut self, state: &mut Session, change: Change, now_ms: u64) -> bool {
        self.with_state(state, |engine| engine.change(change, now_ms))
    }

    pub(super) fn disconnected(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.disconnected());
    }

    pub(super) fn here(&mut self, state: &mut Session) -> pb::Stay {
        self.with_state(state, |engine| engine.here())
    }

    pub(super) fn moved_from(&mut self, state: &mut Session, from: &pb::Stay) {
        self.with_state(state, |engine| engine.moved_from(from));
    }

    pub(super) fn queue_request_at(&mut self, at: u64, pending: crate::Pending, request: Request) {
        self.0.queue_request_at(at, pending, request);
    }

    pub(super) fn queued_gathers(&self) -> bool {
        self.0
            .queued_requests()
            .iter()
            .any(|(_, p, _)| matches!(p, crate::Pending::GatherReports { .. }))
    }

    pub(super) fn fetching_entries(&self) -> bool {
        self.0.fetching_entries()
    }

    pub(super) fn as_copied(
        &mut self,
        state: &mut Session,
        head: Option<&pb::Head>,
    ) -> Result<Community, &'static str> {
        self.with_state(state, |engine| engine.as_copied(head))
    }

    pub(super) fn failover_wins(
        &mut self,
        state: &mut Session,
        c: &Community,
        entry: &Signed,
    ) -> Result<(), &'static str> {
        self.with_state(state, |engine| engine.failover_wins(c, entry))
    }

    pub(super) fn submit(&mut self, state: &mut Session, entry: Signed, claim_token: String) {
        self.with_state(state, |engine| engine.submit(entry, claim_token));
    }

    pub(super) fn fail(
        &mut self,
        state: &mut Session,
        channel: Option<crate::Id>,
        message: impl Into<String>,
    ) {
        self.with_state(state, |engine| engine.fail(channel, message));
    }
}

/// Engine's inputs for the session methods that only read it: an engine method
/// that takes `&self` cannot lend a [`SessionHost`].
pub(super) struct SessionView<'a>(&'a Engine);

impl<'a> SessionView<'a> {
    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.community.as_ref()
    }

    pub(super) fn signing_key(&self) -> &SigningKey {
        &self.0.keys.identity
    }
}
