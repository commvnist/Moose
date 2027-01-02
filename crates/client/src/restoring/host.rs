use moose_core::community::{Community, Id};
use moose_core::keys::PublicKey;
use moose_core::names::NamesKeys;
use moose_e2ee::encryption::Group;
use moose_proto::v1::{self as pb, Signed, client_frame::Request, community_entry::Change};

use super::Restoring;
use crate::{Engine, Event, Keys, Pending};

/// Engine's synchronous inputs and effects for the restoring state.
pub(crate) struct RestoringHost<'a>(&'a mut Engine);

impl<'a> RestoringHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> RestoringView<'_> {
        RestoringView(self.0)
    }

    pub(super) fn with_state<T>(
        &mut self,
        state: &mut Restoring,
        f: impl FnOnce(&mut Engine) -> T,
    ) -> T {
        std::mem::swap(&mut self.0.restoring, state);
        let result = f(self.0);
        std::mem::swap(&mut self.0.restoring, state);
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

    pub(super) fn keys(&self) -> &Keys {
        &self.0.keys
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn log(&self) -> &[Signed] {
        &self.0.replay.log
    }

    /// [`Groups::forget_out_at`], for the Host of restoring.
    ///
    /// [`Groups::forget_out_at`]: crate::groups::Groups::forget_out_at
    pub(super) fn forget_out_at(&mut self, slot: Id) {
        self.0.hosts_forget_out_at(slot);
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

    pub(super) fn reads_texts(&self, channel: Id) -> bool {
        self.0.reads_texts(channel)
    }

    pub(super) fn slot_channels(&self, slot: Id) -> Vec<Id> {
        self.0.slot_channels(slot)
    }

    pub(super) fn group_names_pending(&self) -> bool {
        self.0.group_names_pending()
    }

    pub(super) fn event(&mut self, event: Event) {
        self.0.out.tell(event);
    }

    pub(super) fn request(&mut self, state: &mut Restoring, pending: Pending, request: Request) {
        self.with_state(state, |engine| engine.request(pending, request));
    }

    pub(super) fn fetch_entries(&mut self, state: &mut Restoring) {
        self.with_state(state, |engine| engine.fetch_entries());
    }

    pub(super) fn entries(&mut self, state: &mut Restoring, e: pb::Entries) {
        self.with_state(state, |engine| engine.entries(e));
    }

    pub(super) fn names_in_lost<'b>(
        &mut self,
        state: &mut Restoring,
        entries: impl IntoIterator<Item = &'b Signed>,
    ) {
        let entries: Vec<Signed> = entries.into_iter().cloned().collect();
        self.with_state(state, |engine| engine.names_in_lost(entries.iter()));
    }

    /// The sealed names that go with `entries`, as far as they are here.
    pub(super) fn beside_given(&self, entries: &[Signed]) -> Vec<pb::SealedName> {
        self.0.names().beside_given(entries)
    }

    /// As [`Self::beside_given`], of an entry this device makes.
    pub(super) fn beside_own(&self, entry: &Signed) -> Vec<Vec<u8>> {
        self.0.names().beside_own(entry)
    }

    /// `change` without the name it holds the hash of, where that isn't here.
    pub(super) fn with_names_held(&self, change: Change) -> Change {
        self.0.names().with_names_held(change)
    }

    pub(super) fn take_beside_lost(&mut self, page: &pb::Entries) {
        self.0
            .names_mut()
            .take_beside_lost(&page.entries, &page.names);
    }

    pub(super) fn go_on_with(
        &mut self,
        state: &mut Restoring,
        side: Vec<Signed>,
        told: Vec<String>,
    ) -> bool {
        self.with_state(state, |engine| engine.go_on_with(side, told))
    }

    pub(super) fn keep_state(&mut self, state: &mut Restoring) {
        self.with_state(state, |engine| engine.keep(crate::Keep::State));
    }

    pub(super) fn set_member(&mut self, state: &mut Restoring, member: bool) {
        self.with_state(state, |engine| engine.set_member(member));
    }

    pub(super) fn let_go(
        &mut self,
        state: &mut Restoring,
        slot: Id,
    ) -> Result<(), crate::ClientError> {
        self.with_state(state, |engine| engine.let_go(slot))
    }

    pub(super) fn ask_names(&mut self, state: &mut Restoring) {
        self.with_state(state, |engine| engine.ask_names());
    }

    pub(super) fn try_page(&mut self, state: &mut Restoring, slot: Id, page: &pb::Commits) {
        let page = page.clone();
        self.with_state(state, |engine| engine.try_page(slot, &page));
    }
}

/// Engine's inputs for the restoring methods that only read it: an engine
/// method that takes `&self` cannot lend a [`RestoringHost`].
pub(crate) struct RestoringView<'a>(&'a Engine);

impl<'a> RestoringView<'a> {
    pub(super) fn new(engine: &'a Engine) -> Self {
        Self(engine)
    }

    pub(super) fn now(&self) -> u64 {
        self.0.out.clock.now
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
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

    /// [`Groups::ordered_group`], for the Host of restoring.
    ///
    /// [`Groups::ordered_group`]: crate::groups::Groups::ordered_group
    pub(super) fn ordered_group(&self, slot: Id) -> Option<&Group> {
        self.0.hosts_ordered_group(slot)
    }

    pub(super) fn names_keys(&self) -> &NamesKeys {
        self.0.names_keys()
    }

    #[cfg(test)]
    pub(super) fn shown_community(&self) -> Option<Community> {
        self.0.shown_community()
    }

    pub(super) fn next_time(&self, c: &Community) -> u64 {
        self.0.next_time(c)
    }

    /// The numbers of the messages the server lost.
    pub(super) fn numbers_lost(&self) -> &[pb::NumbersLost] {
        self.0.numbers_lost()
    }

    pub(super) fn called_in(&self, c: Option<&Community>, member: &PublicKey) -> Option<String> {
        self.0.called_in(c, member)
    }
}
