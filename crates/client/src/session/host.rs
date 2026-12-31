use std::collections::BTreeMap;

use moose_core::community::{Community, Id};
use moose_core::keys::{PublicKey, SigningKey};
use moose_e2ee::encryption::ReaderTracker;
use moose_proto::v1::{self as pb, Signed, client_frame::Request, community_entry::Change};

use super::Session;
use crate::{Engine, Event, Slot};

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
        self.0.now
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.0.now_ms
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
        self.0.events.push(event);
    }

    pub(super) fn push_frame(&mut self, frame: Vec<u8>) {
        self.0.out.push(frame);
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

    pub(super) fn asking_begins(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.asking_begins());
    }

    pub(super) fn statuses_ready(&mut self, state: &mut Session, served: bool, hidden: bool) {
        self.with_state(state, |engine| engine.statuses_ready(served, hidden));
    }

    pub(super) fn give_way(&mut self, state: &mut Session, side: pb::Superseded) -> bool {
        self.with_state(state, |engine| engine.give_way(side))
    }

    pub(super) fn offered_lost_branch(&mut self, state: &mut Session, side: pb::LostBranch) {
        self.with_state(state, |engine| engine.offered_lost_branch(side));
    }

    pub(super) fn unsettled_hub_says(&mut self, takeovers: &[pb::Takeover]) {
        self.0.hub_says_unsettled(takeovers);
    }

    pub(super) fn has_lacks(&mut self, state: &mut Session, slot: Id) -> bool {
        self.with_state(state, |engine| !engine.lacks(slot).is_empty())
    }

    pub(super) fn lacks(&mut self, state: &mut Session, slot: Id) -> Vec<(Id, Option<u64>)> {
        self.with_state(state, |engine| engine.lacks(slot))
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.0.groups.slots
    }

    pub(super) fn device_key(&self) -> PublicKey {
        self.0.device.device_key()
    }

    pub(super) fn shared(&self) -> bool {
        self.0.shared()
    }

    pub(super) fn community_cloned(&self) -> Option<Community> {
        self.0.community.clone()
    }

    pub(super) fn tracker_cloned(&self) -> ReaderTracker {
        self.0.tracker.clone()
    }

    pub(super) fn names_keys_may_come(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.names_keys_may_come());
    }

    pub(super) fn server_clock_heard(&mut self, server_time: u64) {
        self.0.server_clock.heard(server_time, self.0.now);
    }

    pub(super) fn sealing_reached(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.sealing_reached());
    }

    pub(super) fn compare_heads(&mut self, state: &mut Session, ready: &pb::Ready) {
        self.with_state(state, |engine| engine.compare_heads(ready.head.as_ref()));
    }

    pub(super) fn set_replaced(&mut self, replaced: bool) {
        self.0.set_restoring_replaced(replaced);
    }

    pub(super) fn clear_offered(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.clear_offered());
    }

    pub(super) fn log_empty(&self) -> bool {
        self.0.log.is_empty()
    }

    pub(super) fn set_assignment_mode(&mut self, shared: bool) {
        self.0.assignment = moose_e2ee::encryption::Assignment::new(if shared {
            moose_e2ee::encryption::GroupMode::Shared
        } else {
            moose_e2ee::encryption::GroupMode::PerChannel
        });
    }

    pub(super) fn switch_mode(&mut self, state: &mut Session, shared: bool) -> Result<(), String> {
        self.with_state(state, |engine| {
            engine.switch_mode(shared).map_err(|e| e.to_string())
        })
    }

    pub(super) fn community_has_member(&self, who: &PublicKey) -> bool {
        self.0.community.as_ref().is_some_and(|c| c.is_member(who))
    }

    pub(super) fn join_lost(&mut self, state: &mut Session) -> bool {
        self.with_state(state, |engine| engine.join_lost())
    }

    pub(super) fn no_longer_member(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.no_longer_member());
    }

    pub(super) fn restores_no_more(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.restores_no_more());
    }

    pub(super) fn tell_restored(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.tell_restored());
    }

    pub(super) fn fetch_entries(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.fetch_entries());
    }

    pub(super) fn group_names_signed_in(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.group_names.signed_in());
    }

    pub(super) fn ask_names(&mut self, state: &mut Session) {
        self.with_state(state, |engine| engine.ask_names());
    }

    pub(super) fn member_ready_after(&mut self, state: &mut Session) {
        self.with_state(state, |engine| {
            engine.asking_posts = false;
            engine.posts_wait_for_log = true;
        });
    }

    pub(super) fn found_change(&mut self, state: &mut Session, found: pb::Found) -> Change {
        self.with_state(state, |engine| engine.found_change(found))
    }

    pub(super) fn sign_founding(&mut self, found: Change) -> Signed {
        self.0.sign_founding(found)
    }

    pub(super) fn document_cloned(&self) -> Signed {
        self.0.keys.document.clone()
    }
}

/// Engine's inputs for the session methods that only read it: an engine method
/// that takes `&self` cannot lend a [`SessionHost`].
pub(super) struct SessionView<'a>(&'a Engine);

impl<'a> SessionView<'a> {
    pub(super) fn now(&self) -> u64 {
        self.0.now
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.community.as_ref()
    }

    pub(super) fn signing_key(&self) -> &SigningKey {
        &self.0.keys.identity
    }
}
