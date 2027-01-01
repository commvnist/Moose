use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::Device;

use super::{Around, Groups};
use crate::divergence::taken_over::Unsettled;
use crate::out::Out;
use crate::{
    ChannelKeys, ClientError, Engine, Event, Id, Keep, Keys, Outgoing, Pending, Readers, Request,
    ServerClock, Signed, Slot,
};

/// Engine's synchronous inputs and effects for the groups state: this
/// device's place in each channel group, the keys it lacks and the openings
/// it judges.
pub(super) struct GroupsHost<'a>(&'a mut Engine);

impl<'a> GroupsHost<'a> {
    pub(super) fn queues_mut(&mut self) -> &mut BTreeMap<Id, VecDeque<Outgoing>> {
        self.0.hosts_queues_mut()
    }

    pub(super) fn queues(&self) -> &BTreeMap<Id, VecDeque<Outgoing>> {
        self.0.hosts_queues()
    }

    /// The channels whose group follows the log.
    pub(super) fn ready_channels(&self) -> BTreeSet<Id> {
        let channels = self.0.hosts_channels().iter();
        channels
            .filter(|(_, c)| c.ready())
            .map(|(&id, _)| id)
            .collect()
    }

    /// Whether the channel's group follows the log.
    pub(super) fn ready(&self, channel: Id) -> bool {
        self.0
            .hosts_channels()
            .get(&channel)
            .is_some_and(|c| c.ready())
    }

    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    /// The engine's inputs alone, for the calls that change nothing.
    pub(super) fn view(&self) -> GroupsView<'_> {
        GroupsView(self.0)
    }

    fn with_state<T>(&mut self, state: &mut Groups, f: impl FnOnce(&mut Engine) -> T) -> T {
        std::mem::swap(&mut self.0.groups.openings, &mut state.openings);
        std::mem::swap(&mut self.0.groups.told, &mut state.told);
        std::mem::swap(&mut self.0.groups.answered, &mut state.answered);
        let result = f(self.0);
        std::mem::swap(&mut self.0.groups.openings, &mut state.openings);
        std::mem::swap(&mut self.0.groups.told, &mut state.told);
        std::mem::swap(&mut self.0.groups.answered, &mut state.answered);
        result
    }

    /// Runs a method that no longer takes the host.
    pub(super) fn turned<T>(
        &mut self,
        state: &mut Groups,
        f: impl FnOnce(&mut Groups, &Around<'_>, &mut Out) -> T,
    ) -> T {
        self.with_state(state, |engine| {
            let (groups, around, out) = engine.groups_parts();
            f(groups, &around, out)
        })
    }

    pub(super) fn load_told(&mut self, state: &mut Groups, channel: Id, ids: Vec<u64>) {
        self.with_state(state, |engine| engine.load_told(channel, ids));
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

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn device(&self) -> &Device {
        &self.0.device
    }

    pub(super) fn keys(&self) -> &Keys {
        &self.0.keys
    }

    pub(super) fn server_clock(&self) -> &ServerClock {
        self.0.hosts_server_clock()
    }

    pub(super) fn channels(&self) -> &BTreeMap<Id, ChannelKeys> {
        &self.0.groups.channels
    }

    pub(super) fn channels_mut(&mut self) -> &mut BTreeMap<Id, ChannelKeys> {
        &mut self.0.groups.channels
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.0.groups.slots
    }

    pub(super) fn slots_mut(&mut self) -> &mut BTreeMap<Id, Slot> {
        &mut self.0.groups.slots
    }

    pub(super) fn channels_and_slots_mut(
        &mut self,
    ) -> (&mut BTreeMap<Id, ChannelKeys>, &mut BTreeMap<Id, Slot>) {
        (&mut self.0.groups.channels, &mut self.0.groups.slots)
    }

    pub(super) fn channels_mut_and_slots(
        &mut self,
    ) -> (&mut BTreeMap<Id, ChannelKeys>, &BTreeMap<Id, Slot>) {
        (&mut self.0.groups.channels, &self.0.groups.slots)
    }

    pub(super) fn is_reading(&self) -> bool {
        self.0.is_reading()
    }

    pub(super) fn slot_of(&self, channel: Id) -> Option<Id> {
        self.0.slot_of(channel)
    }

    pub(super) fn slot_channels(&self, slot: Id) -> Vec<Id> {
        self.0.slot_channels(slot)
    }

    pub(super) fn lead(&self, slot: Id) -> Id {
        self.0.lead(slot)
    }

    pub(super) fn slot_carries(&self, slot: Id) -> Vec<Id> {
        self.0.slot_carries(slot)
    }

    pub(super) fn current_readers(&self, channel: Id) -> Option<Readers> {
        self.0.current_readers(channel)
    }

    pub(super) fn readers_with_me(&self, channel: Id) -> Option<Readers> {
        self.0.readers_with_me(channel)
    }

    pub(super) fn slot_newest(&self, slot: Id) -> u64 {
        self.0.slot_newest(slot)
    }

    pub(super) fn can_read(&self, channel: Id) -> bool {
        self.0.can_read(channel)
    }

    pub(super) fn may_commit(&self, slot: Id) -> bool {
        self.0.may_commit(slot)
    }

    pub(super) fn log_differs(&self) -> bool {
        self.0.log_differs()
    }

    pub(super) fn log_head(&self) -> u64 {
        self.0.log_head()
    }

    pub(super) fn log_lists_this_device(&self) -> bool {
        self.0.log_lists_this_device()
    }

    pub(super) fn statuses_undecided_until(&self) -> Option<u64> {
        self.0.statuses_undecided_until()
    }

    pub(super) fn unclaimable_remove(&mut self, device: &PublicKey) {
        self.0.hosts_unclaimable().remove(device);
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

    pub(super) fn request(&mut self, pending: Pending, request: Request) {
        self.0.request(pending, request);
    }

    pub(super) fn news(&mut self) {
        self.0.news();
    }

    pub(super) fn set_time(&mut self, state: &mut Groups, now_ms: u64) {
        self.with_state(state, |engine| engine.set_time(now_ms));
    }

    pub(super) fn sync_channel(&mut self, state: &mut Groups, channel: Id) {
        self.with_state(state, |engine| engine.sync_channel(channel));
    }

    pub(super) fn sync_slot(&mut self, state: &mut Groups, slot: Id) {
        self.with_state(state, |engine| engine.sync_slot(slot));
    }

    pub(super) fn idle(&mut self, state: &mut Groups, slot: Id) {
        self.with_state(state, |engine| engine.idle(slot));
    }

    pub(super) fn replace_group(
        &mut self,
        state: &mut Groups,
        slot: Id,
        at: u64,
    ) -> Result<(), ClientError> {
        self.with_state(state, |engine| engine.replace_group(slot, at))
    }

    pub(super) fn restart_group(
        &mut self,
        state: &mut Groups,
        slot: Id,
        at: u64,
    ) -> Result<(), ClientError> {
        self.with_state(state, |engine| engine.restart_group(slot, at))
    }

    pub(super) fn look_through(&mut self, slot: Id, starts: bool) {
        self.0.look_through(slot, starts);
    }

    pub(super) fn lost_no_more(&mut self, slot: Id) {
        self.0.lost_no_more(slot);
    }

    pub(super) fn unready(&mut self, slot: Id) {
        self.0.unready(slot);
    }

    pub(super) fn load_messages(&mut self, channel: Id, ids: Vec<u64>) {
        self.0.load_messages(channel, ids);
    }
}

/// Engine's inputs for the groups methods that only read it: an engine method
/// that takes `&self` cannot lend a [`GroupsHost`].
pub(super) struct GroupsView<'a>(&'a Engine);

impl<'a> GroupsView<'a> {
    pub(super) fn queues(&self) -> &BTreeMap<Id, VecDeque<Outgoing>> {
        self.0.hosts_queues()
    }

    /// Whether the channel's group follows the log.
    pub(super) fn ready(&self, channel: Id) -> bool {
        self.0
            .hosts_channels()
            .get(&channel)
            .is_some_and(|c| c.ready())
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

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn community(&self) -> Option<&Community> {
        self.0.replay.community.as_ref()
    }

    pub(super) fn log(&self) -> &[Signed] {
        self.0.log()
    }

    pub(super) fn device(&self) -> &Device {
        &self.0.device
    }

    pub(super) fn online(&self) -> &BTreeSet<PublicKey> {
        self.0.online()
    }

    pub(super) fn presence_known(&self) -> bool {
        self.0.online_known()
    }

    pub(super) fn packages_dated(&self) -> Option<(u64, u64)> {
        self.0.packages_dated()
    }

    pub(super) fn server_clock(&self) -> &ServerClock {
        self.0.hosts_server_clock()
    }

    pub(super) fn channels(&self) -> &BTreeMap<Id, ChannelKeys> {
        &self.0.groups.channels
    }

    pub(super) fn slots(&self) -> &BTreeMap<Id, Slot> {
        &self.0.groups.slots
    }

    pub(super) fn unsettled(&self) -> &Unsettled {
        self.0.unsettled()
    }

    pub(super) fn is_reading(&self) -> bool {
        self.0.is_reading()
    }

    pub(super) fn shared(&self) -> bool {
        self.0.shared()
    }

    pub(super) fn slot_of(&self, channel: Id) -> Option<Id> {
        self.0.slot_of(channel)
    }

    pub(super) fn slot_channels(&self, slot: Id) -> Vec<Id> {
        self.0.slot_channels(slot)
    }

    pub(super) fn lead(&self, slot: Id) -> Id {
        self.0.lead(slot)
    }

    pub(super) fn slot_readers_at(&self, slot: Id, sequence: u64) -> Option<Readers> {
        self.0.slot_readers_at(slot, sequence)
    }

    pub(super) fn reads_history(&self, channel: Id) -> bool {
        self.0.reads_history(channel)
    }

    pub(super) fn current_readers(&self, channel: Id) -> Option<Readers> {
        self.0.current_readers(channel)
    }

    pub(super) fn log_differs(&self) -> bool {
        self.0.log_differs()
    }

    pub(super) fn appears_offline(&self) -> Option<bool> {
        self.0.appears_offline()
    }

    pub(super) fn says_nothing(&self, channel: Id, text: &crate::Queued) -> bool {
        self.0.says_nothing(channel, text)
    }

    pub(super) fn waits_for_owner(&self, channel: Id) -> bool {
        self.0.waits_for_owner(channel)
    }
}
