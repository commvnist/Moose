use std::collections::{BTreeMap, VecDeque};

use moose_core::community::{Community, Id};
use moose_core::keys::{PublicKey, SigningKey};
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::Requests;
use crate::{Channel, ClientError, Engine, Event, Keep, Outgoing, Pending, Readers, Request, Slot};

/// Engine's synchronous inputs and effects for the requests state: request
/// ids and what awaits an answer, the rate and retries, and the changes
/// waiting to be submitted.
pub(super) struct RequestsHost<'a>(&'a mut Engine);

impl<'a> RequestsHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> RequestsView<'_> {
        RequestsView(self.0)
    }

    fn with_state<T>(&mut self, state: &mut Requests, f: impl FnOnce(&mut Engine) -> T) -> T {
        std::mem::swap(&mut self.0.out.requests, state);
        let result = f(self.0);
        std::mem::swap(&mut self.0.out.requests, state);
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

    pub(super) fn relaying(&self) -> bool {
        self.0.relaying()
    }

    pub(super) fn is_reading(&self) -> bool {
        self.0.is_reading()
    }

    pub(super) fn space(&self) -> u64 {
        self.0.space()
    }

    pub(super) fn event(&mut self, event: Event) {
        self.0.out.tell(event);
    }

    pub(super) fn keep(&mut self, what: Keep) {
        self.0.keep(what);
    }

    pub(super) fn fail(&mut self, channel: Option<Id>, message: impl Into<String>) {
        self.0.fail(channel, message);
    }

    pub(super) fn push_frame(&mut self, frame: Vec<u8>) {
        self.0.out.frame(frame);
    }

    pub(super) fn fetch_entries(&mut self, state: &mut Requests) {
        self.with_state(state, |engine| engine.fetch_entries());
    }

    pub(super) fn named_names_key(
        &mut self,
        state: &mut Requests,
        entry: &Signed,
        plain: Option<&Change>,
    ) {
        self.with_state(state, |engine| engine.named_names_key(entry, plain));
    }

    pub(super) fn submit(&mut self, state: &mut Requests, entry: Signed, claim_token: String) {
        self.with_state(state, |engine| engine.submit(entry, claim_token));
    }

    pub(super) fn submit_next(&mut self, state: &mut Requests) {
        self.with_state(state, |engine| engine.submit_next());
    }

    pub(super) fn statuses_due(&mut self, state: &mut Requests) {
        self.with_state(state, |engine| engine.statuses_due());
    }

    pub(super) fn sealing_tick(&mut self, state: &mut Requests) {
        self.with_state(state, |engine| engine.sealing_tick());
    }

    pub(super) fn start_uploads(&mut self, state: &mut Requests) {
        self.with_state(state, |engine| engine.start_uploads());
    }

    pub(super) fn send_relayed(
        &mut self,
        state: &mut Requests,
        pending: Pending,
        request: Request,
        tries: u8,
    ) {
        self.with_state(state, |engine| engine.send_relayed(pending, request, tries));
    }

    pub(super) fn send_part(
        &mut self,
        state: &mut Requests,
        whole: Box<(Pending, Request)>,
        bytes: Vec<u8>,
        index: usize,
    ) {
        self.with_state(state, |engine| engine.send_part(whole, bytes, index));
    }

    pub(super) fn route_sealed(
        &mut self,
        state: &mut Requests,
        id: u64,
        request: &Request,
    ) -> bool {
        self.with_state(state, |engine| engine.route_sealed(id, request))
    }

    pub(super) fn failed(
        &mut self,
        state: &mut Requests,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        self.with_state(state, |engine| engine.failed(pending, e))
    }
}

/// Engine's inputs for the requests methods that only read it: an engine
/// method that takes `&self` cannot lend a [`RequestsHost`].
pub(super) struct RequestsView<'a>(&'a Engine);

impl<'a> RequestsView<'a> {
    pub(super) fn queues(&self) -> &BTreeMap<Id, VecDeque<Outgoing>> {
        &self.0.outbox.queues
    }

    pub(super) fn new(engine: &'a Engine) -> Self {
        Self(engine)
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

    pub(super) fn relaying(&self) -> bool {
        self.0.relaying()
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

    pub(super) fn log(&self) -> &[Signed] {
        &self.0.log
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.0.groups.slots
    }

    pub(super) fn channels(&self) -> &BTreeMap<Id, Channel> {
        &self.0.messages.channels
    }

    pub(super) fn open_channel(&self) -> Option<Id> {
        self.0.open_channel
    }

    pub(super) fn fetching_entries(&self) -> bool {
        self.0.fetching_entries()
    }

    pub(super) fn current_readers(&self, channel: Id) -> Option<Readers> {
        self.0.current_readers(channel)
    }

    pub(super) fn lead(&self, slot: Id) -> Id {
        self.0.lead(slot)
    }

    pub(super) fn catches_up(&self) -> bool {
        self.0.catches_up()
    }

    pub(super) fn giving_back(&self) -> bool {
        self.0.giving_back()
    }

    pub(super) fn renews_names_key(&self, change: &Change) -> bool {
        self.0.renews_names_key(change)
    }

    pub(super) fn reference_at(&self, channel: Id, id: u64, stay: &pb::Stay) -> Option<[u8; 16]> {
        self.0.reference_at(channel, id, stay)
    }

    pub(super) fn here(&self) -> pb::Stay {
        self.0.here()
    }

    pub(super) fn next_time(&self, c: &Community) -> u64 {
        self.0.next_time(c)
    }
}
