use std::collections::{BTreeMap, VecDeque};

use moose_core::community::{Community, Id};
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::names::NamesKeys;
use moose_proto::v1::{self as pb, Signed, client_frame::Request, community_entry::Change};

use super::Divergence;
use crate::divergence::lacking::Chosen;
use crate::{Channel, ChannelKeys, Engine, Event, Keep, Outgoing, Pending, SentText, Slot};

/// Engine's synchronous inputs and effects for the divergence state: what two
/// records of the log disagree on, and what is still to be settled about it.
pub(crate) struct DivergenceHost<'a>(&'a mut Engine);

impl<'a> DivergenceHost<'a> {
    pub(super) fn queues_mut(&mut self) -> &mut BTreeMap<Id, VecDeque<Outgoing>> {
        &mut self.0.outbox.queues
    }

    pub(super) fn queues(&self) -> &BTreeMap<Id, VecDeque<Outgoing>> {
        &self.0.outbox.queues
    }

    pub(super) fn key_states_mut(&mut self) -> &mut BTreeMap<Id, ChannelKeys> {
        &mut self.0.groups.channels
    }

    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> DivergenceView<'_> {
        DivergenceView(self.0)
    }

    pub(super) fn with_state<T>(
        &mut self,
        state: &mut Divergence,
        f: impl FnOnce(&mut Engine) -> T,
    ) -> T {
        std::mem::swap(&mut self.0.divergence, state);
        let result = f(self.0);
        std::mem::swap(&mut self.0.divergence, state);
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
        self.0.replay.community.as_ref()
    }

    pub(super) fn community_field(&self) -> &Option<Community> {
        &self.0.replay.community
    }

    pub(super) fn log(&self) -> &[Signed] {
        &self.0.replay.log
    }

    pub(super) fn channels(&self) -> &BTreeMap<Id, Channel> {
        &self.0.messages.channels
    }

    pub(super) fn channels_mut(&mut self) -> &mut BTreeMap<Id, Channel> {
        &mut self.0.messages.channels
    }

    pub(super) fn slots_mut(&mut self) -> &mut BTreeMap<Id, Slot> {
        &mut self.0.groups.slots
    }

    pub(super) fn sent(&self) -> &VecDeque<SentText> {
        &self.0.messages.sent
    }

    pub(super) fn sent_mut(&mut self) -> &mut VecDeque<SentText> {
        &mut self.0.messages.sent
    }

    pub(super) fn shown_community(&self) -> Option<Community> {
        self.0.shown_community()
    }

    pub(super) fn hub_name(&self) -> &str {
        self.0.hub_name()
    }

    pub(super) fn hub_space(&self) -> u64 {
        self.0.hub_space()
    }

    pub(super) fn moved_away(&self) -> bool {
        self.0.moved_away().is_some()
    }

    pub(super) fn signed_in(&self) -> bool {
        self.0.signed_in()
    }

    pub(super) fn member(&self) -> bool {
        self.0.member()
    }

    pub(super) fn removed(&self) -> bool {
        self.0.removed()
    }

    pub(super) fn is_reading(&self) -> bool {
        self.0.is_reading()
    }

    pub(super) fn fetching_entries(&self) -> bool {
        self.0.fetching_entries()
    }

    pub(super) fn reads_texts(&self, channel: Id) -> bool {
        self.0.reads_texts(channel)
    }

    pub(super) fn reference_of(&self, queued: &crate::Queued) -> [u8; 16] {
        self.0.reference_of(queued)
    }

    pub(super) fn changes(&self) -> &VecDeque<crate::requests::unanswered::Asked> {
        self.0.changes()
    }

    pub(super) fn changes_mut(&mut self) -> &mut VecDeque<crate::requests::unanswered::Asked> {
        self.0.changes_mut()
    }

    pub(super) fn submitted(&self) -> Option<&crate::requests::unanswered::Asked> {
        self.0.submitted()
    }

    pub(super) fn slot_channels(&self, slot: Id) -> Vec<Id> {
        self.0.slot_channels(slot)
    }

    pub(super) fn slot_of(&self, channel: Id) -> Option<Id> {
        self.0.slot_of(channel)
    }

    pub(super) fn group_names_pending(&self) -> bool {
        self.0.group_names.pending().is_some()
    }

    pub(super) fn set_posts_wait_for_log(&mut self) {
        self.0.messages.posts_wait_for_log = true;
    }

    pub(super) fn text_channel_ids(&self) -> Vec<Id> {
        self.0.text_channel_ids()
    }

    pub(super) fn event(&mut self, event: Event) {
        self.0.out.tell(event);
    }

    pub(super) fn keep(&mut self, state: &mut Divergence, what: Keep) {
        self.with_state(state, |engine| engine.keep(what));
    }

    pub(super) fn request(&mut self, state: &mut Divergence, pending: Pending, request: Request) {
        self.with_state(state, |engine| engine.request(pending, request));
    }

    pub(super) fn fetch_entries(&mut self, state: &mut Divergence) {
        self.with_state(state, |engine| engine.fetch_entries());
    }

    pub(super) fn submit_next(&mut self, state: &mut Divergence) {
        self.with_state(state, |engine| engine.submit_next());
    }

    pub(super) fn entries(&mut self, state: &mut Divergence, e: pb::Entries) {
        self.with_state(state, |engine| engine.entries(e));
    }

    pub(super) fn names_in_lost<'b>(
        &mut self,
        state: &mut Divergence,
        entries: impl IntoIterator<Item = &'b Signed>,
    ) {
        let entries: Vec<Signed> = entries.into_iter().cloned().collect();
        self.with_state(state, |engine| engine.names_in_lost(entries.iter()));
    }

    pub(super) fn give_way(&mut self, state: &mut Divergence, side: pb::Superseded) -> bool {
        self.with_state(state, |engine| engine.give_way(side))
    }

    pub(super) fn go_on_with(
        &mut self,
        state: &mut Divergence,
        side: pb::Superseded,
        chosen: Chosen,
    ) -> bool {
        self.with_state(state, |engine| engine.go_on_with(side, chosen))
    }

    pub(super) fn set_member(&mut self, state: &mut Divergence, member: bool) {
        self.with_state(state, |engine| engine.set_member(member));
    }

    pub(super) fn changed(&mut self, state: &mut Divergence, change: Change, now_ms: u64) -> bool {
        self.with_state(state, |engine| engine.change(change, now_ms))
    }

    pub(super) fn sealing_moved(&mut self, state: &mut Divergence) {
        self.with_state(state, |engine| engine.sealing_moved());
    }

    pub(super) fn let_go(
        &mut self,
        state: &mut Divergence,
        slot: Id,
    ) -> Result<(), crate::ClientError> {
        self.with_state(state, |engine| engine.let_go(slot))
    }

    pub(super) fn is_queued(&self, send_id: &[u8; 16]) -> bool {
        self.0.is_queued(send_id)
    }

    pub(super) fn unsent(
        &mut self,
        state: &mut Divergence,
        channel: Id,
        text: &crate::Queued,
        why: impl Into<String>,
    ) {
        let why = why.into();
        self.with_state(state, |engine| engine.unsent(channel, text, why));
    }

    pub(super) fn give_up(&mut self, state: &mut Divergence, channel: Id, text: &crate::Queued) {
        self.with_state(state, |engine| engine.give_up(channel, text));
    }

    pub(super) fn give_up_text(
        &mut self,
        state: &mut Divergence,
        channel: Id,
        text: &crate::Queued,
        why: impl Into<String>,
    ) {
        let why = why.into();
        self.with_state(state, |engine| engine.give_up_text(channel, text, why));
    }

    pub(super) fn done_with(&mut self, state: &mut Divergence, channel: Id, text: &crate::Queued) {
        self.with_state(state, |engine| engine.done_with(channel, text));
    }

    pub(super) fn drop_queued(
        &mut self,
        state: &mut Divergence,
        channel: Id,
        which: impl Fn(&crate::Queued) -> bool,
    ) {
        self.with_state(state, |engine| engine.drop_queued(channel, which));
    }

    pub(super) fn note_sent_at(
        &mut self,
        state: &mut Divergence,
        channel: Id,
        id: u64,
        text: &crate::Queued,
        taken_at: u64,
    ) {
        self.with_state(state, |engine| {
            engine.note_sent_at(channel, id, text, taken_at)
        });
    }

    pub(super) fn delete_message(
        &mut self,
        state: &mut Divergence,
        channel: Id,
        named: &[(u64, [u8; 16])],
        thread: Option<crate::ThreadRef>,
        signing: crate::Signing,
        now_ms: u64,
    ) {
        self.with_state(state, |engine| {
            engine.delete_message(channel, named, thread, signing, now_ms);
        });
    }

    pub(super) fn load_messages(&mut self, state: &mut Divergence, channel: Id, ids: Vec<u64>) {
        self.with_state(state, |engine| engine.load_messages(channel, ids));
    }

    pub(super) fn ask_names(&mut self, state: &mut Divergence) {
        self.with_state(state, |engine| engine.ask_names());
    }

    pub(super) fn sync_channel(&mut self, state: &mut Divergence, channel: Id) {
        self.with_state(state, |engine| engine.sync_channel(channel));
    }

    pub(super) fn try_page(&mut self, state: &mut Divergence, slot: Id, page: &pb::Commits) {
        let page = page.clone();
        self.with_state(state, |engine| engine.try_page(slot, &page));
    }

    pub(super) fn take_waiting_deletions(
        &mut self,
        channel: Option<Id>,
    ) -> Vec<(Id, u64, Option<[u8; 16]>)> {
        self.0.take_waiting_deletions(channel)
    }
}

/// Engine's inputs for the divergence methods that only read it: an engine
/// method that takes `&self` cannot lend a [`DivergenceHost`].
pub(crate) struct DivergenceView<'a>(&'a Engine);

impl<'a> DivergenceView<'a> {
    pub(super) fn queues(&self) -> &BTreeMap<Id, VecDeque<Outgoing>> {
        &self.0.outbox.queues
    }

    pub(super) fn new(engine: &'a Engine) -> Self {
        Self(engine)
    }

    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn signing_key(&self) -> &SigningKey {
        &self.0.keys.identity
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn community_field(&self) -> &Option<Community> {
        &self.0.replay.community
    }

    pub(super) fn log(&self) -> &[Signed] {
        &self.0.replay.log
    }

    pub(super) fn channels(&self) -> &BTreeMap<Id, Channel> {
        &self.0.messages.channels
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.0.groups.slots
    }

    pub(super) fn sent(&self) -> &VecDeque<SentText> {
        &self.0.messages.sent
    }

    pub(super) fn names_keys(&self) -> &NamesKeys {
        self.0.names_keys()
    }

    pub(super) fn shown_community(&self) -> Option<Community> {
        self.0.shown_community()
    }

    pub(super) fn hub_name(&self) -> &str {
        self.0.hub_name()
    }

    pub(super) fn hub_space(&self) -> u64 {
        self.0.hub_space()
    }

    pub(super) fn is_reading(&self) -> bool {
        self.0.is_reading()
    }

    pub(super) fn reads_texts(&self, channel: Id) -> bool {
        self.0.reads_texts(channel)
    }

    pub(super) fn reference_of(&self, queued: &crate::Queued) -> [u8; 16] {
        self.0.reference_of(queued)
    }

    pub(super) fn next_time(&self, c: &Community) -> u64 {
        self.0.next_time(c)
    }

    pub(super) fn called_in(&self, c: Option<&Community>, member: &PublicKey) -> crate::Called {
        self.0.called_in(c, member)
    }
}
