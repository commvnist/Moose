//! Narrow test accessors for the engine.

use crate::group_names::GroupNames;
use crate::groups::Unclaimable;
use crate::*;

/// Narrow test accessors for state `Engine` still owns directly. Tests use
/// these instead of reaching into fields; when a field moves into a module,
/// its accessor delegates to that module's interface so tests stay put.
impl Engine {
    pub(crate) fn outbox(&self) -> &crate::outbox::Outbox {
        &self.outbox
    }

    pub(crate) fn outbox_mut(&mut self) -> &mut crate::outbox::Outbox {
        &mut self.outbox
    }

    pub(crate) fn sealing_secret(&mut self, blob: &[u8], secret: Vec<u8>) {
        self.outbox.sealing_secret(blob, secret);
    }

    pub(crate) fn secrets_of(&self, files: &[pb::Attachment]) -> Vec<Vec<u8>> {
        self.outbox.secrets_of(files)
    }

    pub(crate) fn secret_done(&mut self, blob: &[u8]) -> Option<Vec<u8>> {
        self.outbox.secret_done(blob)
    }

    /// When this identity's last text in `channel` was stored.
    pub(crate) fn last_sent_in(&self, channel: Id) -> Option<u64> {
        self.outbox.last_sent_in(channel)
    }

    pub(crate) fn inflight_requests(&self) -> &BTreeMap<u64, (Pending, Request)> {
        self.out.requests.inflight_requests()
    }

    pub(crate) fn queued_requests(&self) -> &VecDeque<(u64, Pending, Request)> {
        self.out.requests.queued_requests()
    }

    pub(crate) fn allocate_request_id(&mut self) -> u64 {
        self.out.requests.allocate_request_id()
    }

    pub(crate) fn insert_inflight_request(&mut self, id: u64, pending: Pending, request: Request) {
        self.out
            .requests
            .insert_inflight_request(id, pending, request);
    }

    pub(crate) fn clear_pending_requests(&mut self) {
        self.out.requests.clear_pending_requests();
    }

    pub(crate) fn clear_changes(&mut self) {
        self.out.requests.clear_changes();
    }

    pub(crate) fn submitted_mut(&mut self) -> &mut Option<crate::requests::unanswered::Asked> {
        self.out.requests.submitted_mut()
    }

    pub(crate) fn clear_submitted(&mut self) {
        self.out.requests.clear_submitted();
    }

    pub(crate) fn set_submitting(&mut self, submitting: bool) {
        self.out.requests.set_submitting(submitting);
    }

    pub(crate) fn joins_waited(&self) -> usize {
        self.out.requests.joins_waited()
    }

    pub(crate) fn set_joins_waited(&mut self, waited: usize) {
        self.out.requests.set_joins_waited(waited);
    }

    pub(crate) fn heads_settled(&self) -> bool {
        self.history.heads_settled()
    }

    pub(crate) fn head_request(&self) -> pb::GetHead {
        self.session.head_request()
    }

    pub(crate) fn set_relays(&mut self, relays: bool) {
        self.session.set_relays(relays);
    }

    pub(crate) fn relays_posts(&self) -> bool {
        self.session.relays_posts()
    }

    pub(crate) fn hidden_said(&self) -> pb::Hidden {
        self.presence.statuses.hidden_said()
    }

    pub(crate) fn server_name(&self) -> &str {
        self.session.server_name()
    }

    pub(crate) fn published(&self) -> bool {
        self.session.published()
    }

    pub(crate) fn set_signed_in(&mut self, signed_in: bool) {
        self.session.set_signed_in(signed_in);
    }

    pub(crate) fn set_removed(&mut self, removed: bool) {
        self.session.set_removed(removed);
    }

    pub(crate) fn set_intent(&mut self, intent: Intent) {
        self.session.replace_intent(intent);
    }

    pub(crate) fn set_space(&mut self, space: u64) {
        self.session.set_space(space);
    }

    pub(crate) fn set_reading(&mut self, reading: Option<(String, u64)>) {
        self.session.seem_reading(reading);
        self.out.requests.set_reads_only(self.session.is_reading());
    }

    pub(crate) fn set_relaying_state(&mut self, relaying: bool) {
        self.session.seem_relaying(relaying);
        self.out.requests.set_reads_only(self.session.is_reading());
    }

    pub(crate) fn set_published(&mut self, published: bool) {
        self.session.set_published(published);
    }

    pub(crate) fn set_packages_dated(&mut self, dated: Option<(u64, u64)>) {
        self.session.set_packages_dated(dated);
    }

    pub(crate) fn set_packages_held(&mut self, held: (Vec<u8>, u32)) {
        self.session.seem_holding_packages(held);
    }

    pub(crate) fn now(&self) -> u64 {
        self.out.clock.now
    }

    pub(crate) fn set_now(&mut self, now: u64) {
        self.out.clock.now = now;
    }

    pub(crate) fn advance_now(&mut self, by: u64) {
        self.out.clock.now += by;
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.out.clock.now_ms
    }

    pub(crate) fn set_now_ms(&mut self, now_ms: u64) {
        self.out.clock.now_ms = now_ms;
    }

    pub(crate) fn advance_now_ms(&mut self, by: u64) {
        self.out.clock.now_ms += by;
    }

    pub(crate) fn keys(&self) -> &Keys {
        &self.keys
    }

    pub(crate) fn keys_mut(&mut self) -> &mut Keys {
        &mut self.keys
    }

    pub(crate) fn device(&self) -> &Device {
        &self.device
    }

    pub(crate) fn device_mut(&mut self) -> &mut Device {
        &mut self.device
    }

    pub(crate) fn channels(&self) -> &BTreeMap<Id, Channel> {
        self.messages.lent_channels()
    }

    pub(crate) fn channels_mut(&mut self) -> &mut BTreeMap<Id, Channel> {
        self.messages.lent_channels_mut()
    }

    pub(crate) fn slots(&self) -> &BTreeMap<Id, Slot> {
        self.groups.slots()
    }

    pub(crate) fn slots_mut(&mut self) -> &mut BTreeMap<Id, Slot> {
        self.groups.slots_mut()
    }

    pub(crate) fn groups(&self) -> &crate::groups::Groups {
        &self.groups
    }

    pub(crate) fn groups_mut(&mut self) -> &mut crate::groups::Groups {
        &mut self.groups
    }

    pub(crate) fn set_hiding_changes(&mut self, hiding: bool) {
        self.history.set_hiding(hiding);
    }

    pub(crate) fn strict_away(&self) -> bool {
        self.history.strict_away()
    }

    pub(crate) fn attestations_loaded(&self) -> bool {
        self.history.attestations_loaded()
    }

    pub(crate) fn log_mut(&mut self) -> &mut Vec<Signed> {
        &mut self.replay.log
    }

    pub(crate) fn set_log(&mut self, log: Vec<Signed>) {
        self.replay.log = log;
    }

    pub(crate) fn community_mut(&mut self) -> &mut Option<Community> {
        &mut self.replay.community
    }

    pub(crate) fn set_community(&mut self, community: Option<Community>) {
        self.replay.community = community;
    }

    pub(crate) fn events(&self) -> &Vec<Event> {
        self.out.events()
    }

    pub(crate) fn events_mut(&mut self) -> &mut Vec<Event> {
        self.out.events_mut()
    }

    pub(crate) fn sent(&self) -> &VecDeque<SentText> {
        self.messages.lent_sent()
    }

    pub(crate) fn sent_mut(&mut self) -> &mut VecDeque<SentText> {
        self.messages.lent_sent_mut()
    }

    pub(crate) fn server_clock_mut(&mut self) -> &mut ServerClock {
        self.session.server_clock_mut()
    }

    pub(crate) fn hear_server_clock(&mut self, server_time: u64, now: u64) {
        self.session.server_clock_mut().heard(server_time, now);
    }

    pub(crate) fn assignment(&self) -> &Assignment {
        self.layout.assignment()
    }

    pub(crate) fn set_assignment(&mut self, assignment: Assignment) {
        self.layout.set_assignment(assignment);
    }

    pub(crate) fn online_mut(&mut self) -> &mut BTreeSet<PublicKey> {
        self.presence.online_mut()
    }

    pub(crate) fn calls(&self) -> &crate::call::Calls {
        &self.calls
    }

    /// A call of `channel`'s with nothing known of it yet.
    pub(crate) fn seed_call(&mut self, channel: Id) {
        self.calls.seed(channel);
    }

    pub(crate) fn calls_wakeup(&self) -> Option<u64> {
        self.calls.calls_wakeup(self.out.clock.now_ms)
    }

    pub(crate) fn is_call_channel(&mut self, channel: Id) -> bool {
        self.calls_parts().1.is_call_channel(channel)
    }

    pub(crate) fn call_readers_with_me(&mut self, channel: Id) -> Option<Readers> {
        self.calls_parts().1.call_readers_with_me(channel)
    }

    pub(crate) fn let_in(&self, channel: Id, member: &PublicKey) -> bool {
        self.groups.let_in(channel, member)
    }

    pub(crate) fn set_online(&mut self, online: BTreeSet<PublicKey>) {
        *self.presence.online_mut() = online;
    }

    pub(crate) fn group_names(&self) -> &GroupNames {
        self.layout.group_names()
    }

    pub(crate) fn start_group_names(&mut self, at: u64) {
        self.layout.start(at);
    }

    pub(crate) fn tracker(&self) -> &ReaderTracker {
        &self.replay.tracker
    }

    pub(crate) fn set_names_keys(&mut self, keys: moose_core::names::NamesKeys) {
        self.names.set_names_keys(keys);
    }

    pub(crate) fn names_keys_told(&self) -> &BTreeSet<KeyId> {
        self.names.names_keys_told()
    }

    pub(crate) fn names_keys_told_mut(&mut self) -> &mut BTreeSet<KeyId> {
        self.names.names_keys_told_mut()
    }

    pub(crate) fn names_key_telling(&self) -> Option<&names::telling::Telling> {
        self.names.names_key_telling()
    }

    pub(crate) fn names_key_to_tell(&self) -> Option<KeyId> {
        self.names.names_key_to_tell(&self.names_around())
    }

    pub(crate) fn first_names_key(&self) -> Option<NamesKey> {
        let community = self.replay.community.as_ref();
        self.names.first_names_key(community)
    }

    pub(crate) fn own_profile(&self) -> &Vec<u8> {
        self.names.own_profile()
    }

    pub(crate) fn set_names_key_telling(&mut self, telling: Option<names::telling::Telling>) {
        self.names.set_names_key_telling(telling);
    }

    pub(crate) fn names_key_due_at(&self) -> Option<u64> {
        self.names.names_key_due_at()
    }

    pub(crate) fn bind_at(&self) -> Option<u64> {
        self.names.bind_at()
    }

    pub(crate) fn set_bind_at(&mut self, at: Option<u64>) {
        self.names.set_bind_at(at);
    }

    pub(crate) fn names_keys_waiting(&self) -> &Vec<(NamesKey, Option<PublicKey>)> {
        self.names.names_keys_waiting()
    }

    pub(crate) fn names_ask(&self) -> Option<&names::lost::NamesAsk> {
        self.names.names_ask()
    }

    pub(crate) fn set_names_ask(&mut self, ask: Option<names::lost::NamesAsk>) {
        self.names.set_names_ask(ask);
    }

    pub(crate) fn set_names_key_looked(&mut self, looked: bool) {
        self.names.set_names_key_looked(looked);
    }

    pub(crate) fn newest_missing_until(&self) -> Option<u64> {
        self.names.newest_missing_until()
    }

    pub(crate) fn names_lacked_since(&self) -> Option<u64> {
        self.names.names_lacked_since()
    }

    pub(crate) fn set_anew(&mut self, anew: Vec<Change>) {
        self.names.set_anew(anew);
    }

    pub(crate) fn set_names_keys_waiting(&mut self, waiting: Vec<(NamesKey, Option<PublicKey>)>) {
        self.names.set_names_keys_waiting(waiting);
    }

    pub(crate) fn profile_key(&self) -> &Vec<u8> {
        self.session.profile_key()
    }

    pub(crate) fn set_own_profile(&mut self, profile: Vec<u8>) {
        self.names.set_own_profile(profile);
    }

    pub(crate) fn open_channel(&self) -> Option<Id> {
        self.open_channel
    }

    pub(crate) fn unlisted_at(&self) -> Option<u64> {
        self.session.unlisted_at()
    }

    pub(crate) fn set_presence_known(&mut self, known: bool) {
        self.presence.set_online_known(known);
    }

    pub(crate) fn presence(&self) -> &crate::presence::Presence {
        &self.presence
    }

    pub(crate) fn presence_mut(&mut self) -> &mut crate::presence::Presence {
        &mut self.presence
    }

    pub(crate) fn seem_offline(&mut self) {
        self.presence.statuses.seem_offline();
    }

    /// As right after signing in, before the app said whether they do.
    pub(crate) fn seem_undecided(&mut self) {
        let now_ms = self.out.clock.now_ms;
        self.presence.statuses.seem_undecided(now_ms);
    }

    /// See [`crate::presence::Statuses::set_hidden`].
    pub(crate) fn set_statuses_hidden(&mut self, hidden: Option<bool>) {
        self.presence.statuses.set_hidden(hidden);
    }

    pub(crate) fn posts_at(&self) -> Option<u64> {
        self.messages.posts.due_at()
    }

    pub(crate) fn set_posts_until(&mut self, until: u64) {
        self.messages.posts.set_until(until);
    }

    pub(crate) fn set_asking_posts(&mut self, asking: bool) {
        self.messages.posts.set_asking(asking);
    }

    pub(crate) fn ask_late(&mut self, channel: Id) {
        self.messages.ask_late(channel, &mut self.out);
    }

    pub(crate) fn ask_pins(&mut self, channel: Id, before: u64, page: u8) {
        crate::messages::pins::ask_pins(&mut self.out, channel, before, page);
    }

    pub(crate) fn ask_control_rows(&mut self, channel: Id) {
        crate::messages::pages::ask_control_rows(&mut self.out, channel);
    }

    /// As one the server sends.
    pub(crate) fn arrives(&mut self, m: pb::StoredMessage) {
        self.arrived(m, false);
    }

    pub(crate) fn set_deletions_missed(&mut self, missed: bool) {
        self.messages.set_deletions_missed(missed);
    }

    pub(crate) fn queued_since(&self) -> &Vec<pb::QueuedSince> {
        self.outbox.queued_since()
    }

    pub(crate) fn unclaimable_mut(&mut self) -> &mut BTreeMap<PublicKey, Unclaimable> {
        self.groups.unclaimable_mut()
    }

    /// [`crate::groups::Groups::may_be_claimed`].
    pub(crate) fn may_be_claimed(&self, device: &PublicKey) -> bool {
        self.groups.may_be_claimed(device, self.out.clock.now_ms)
    }

    /// [`crate::groups::Groups::drop_unordered`].
    pub(crate) fn drop_unordered(&mut self, slot: Id) -> Result<(), ClientError> {
        self.groups.drop_unordered(&self.device, slot)
    }

    pub(crate) fn clear_inflight_requests(&mut self) {
        self.out.requests.clear_inflight_requests();
    }

    pub(crate) fn clear_queued_requests(&mut self) {
        self.out.requests.clear_queued_requests();
    }

    pub(crate) fn clear_changes_and_submitted(&mut self) {
        self.out.requests.clear_changes_and_submitted();
    }

    pub(crate) fn spend_tokens(&mut self) {
        self.out.requests.set_tokens(0.0);
    }

    pub(crate) fn set_refilled_ms(&mut self, refilled_ms: u64) {
        self.out.requests.set_refilled_ms(refilled_ms);
    }

    /// When `request` may go, having been asked before: 0 for at once.
    pub(crate) fn asks_at(&mut self, pending: &Pending, request: &Request) -> u64 {
        let now_ms = self.out.clock.now_ms;
        self.out.requests.asks_at(now_ms, pending, request)
    }
}
