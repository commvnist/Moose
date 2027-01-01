//! The log held, its head, and trust in it.
//!
//! Catching up with a log head another member gossiped ([`catch_up`]) keeps
//! the entries this device fetches and gives back, and whether the server is
//! hiding changes. Trust in the log ([`trust`]) keeps what moderators
//! attested, what this member signed, and the person's choices while nobody
//! in charge is seen.
//!
//! The catch-up state, the attestations and the away answers are private
//! here. The engine reaches them through its own methods, and the history
//! logic reads and changes engine state through [`host::HistoryHost`] (which
//! gives the inputs it reads and the effects it asks for) and
//! [`host::HistoryView`] where it only reads. The `impl Engine` wrappers in
//! this file still have full access to the engine's fields.

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, Signed, client_frame::Request};

use crate::{Engine, Outgoing};
use catch_up::Gossip;
use host::{HistoryHost, HistoryView};
use trust::{Attestations, Away, AwayAnswers, InCharge};

pub(crate) mod catch_up;
mod host;
mod replay;
mod replies;
pub(crate) mod trust;

pub(crate) use replay::Replay;

/// Whether `next` is words the person wrote that wait for the person, or for
/// somebody in charge while a channel is open against the rules or the owner
/// is away: a deletion takes words away, an edit of a message deleted since
/// says none, and the rest carries none. Shared by history's owner-away
/// question and groups' outbox ordering so both keep one rule.
pub(crate) fn text_waits_for_person(
    next: &Outgoing,
    opening: bool,
    waits_for_owner: bool,
    says_nothing: bool,
) -> bool {
    (opening || waits_for_owner)
        && matches!(next, Outgoing::Text(text) if text.deletes.is_empty() && !says_nothing)
}

/// One engine's history: the log it is catching up with, what moderators
/// attested, and the person's choices while nobody in charge was seen.
#[derive(Default)]
pub(crate) struct History {
    /// Catch-up state of one connection: heads heard, what is fetched and
    /// given back.
    gossip: Gossip,
    /// What moderators attested, and when this device last attested.
    attestations: Attestations,
    /// The person's choices about sending while nobody in charge is seen.
    away: AwayAnswers,
    /// Entries are being fetched from the server.
    fetching_entries: bool,
    /// The server's log started elsewhere: nothing more is fetched.
    wrong_community: bool,
}

impl History {
    /// Built anew, it is used as `before` was: the away answers saved go on.
    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        Self {
            away: AwayAnswers::restored(state),
            ..Default::default()
        }
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        self.away.save(state);
    }

    /// What the app chose about sending while nobody in charge is seen goes
    /// on as `before` had it.
    pub(crate) fn goes_on_as(&mut self, before: &Self) {
        self.away.goes_on_as(&before.away);
    }

    /// The clock says `now`: answers before it was set back stand.
    pub(crate) fn not_after(&mut self, now: u64) {
        self.away.not_after(now);
    }

    /// Forgets what belonged to one connection: heads are heard again from
    /// the next messages, and attestations already heard stay.
    pub(crate) fn disconnected(&mut self) {
        self.fetching_entries = false;
        self.gossip = Gossip::default();
        self.attestations.reconnected();
    }

    pub(crate) fn fetching_entries(&self) -> bool {
        self.fetching_entries
    }

    pub(crate) fn set_fetching_entries(&mut self, fetching: bool) {
        self.fetching_entries = fetching;
    }

    pub(crate) fn wrong_community(&self) -> bool {
        self.wrong_community
    }

    pub(crate) fn mark_wrong_community(&mut self) {
        self.wrong_community = true;
    }

    fn hiding(&self) -> bool {
        self.gossip.hiding
    }

    #[cfg(test)]
    pub(crate) fn set_hiding(&mut self, hiding: bool) {
        self.gossip.hiding = hiding;
    }

    #[cfg(test)]
    pub(crate) fn strict_away(&self) -> bool {
        self.away.never
    }
}

impl Engine {
    // History callbacks can enqueue requests and events. Some host callbacks
    // swap the state back into the engine and call functions that enter
    // History again, so never call this while History is already borrowed.
    fn with_history<T>(&mut self, f: impl FnOnce(&mut History, &mut HistoryHost<'_>) -> T) -> T {
        let mut history = std::mem::take(&mut self.history);
        let result = f(&mut history, &mut HistoryHost::new(self));
        self.history = history;
        result
    }

    /// Entries were asked for; the next answer from the server settles it.
    pub(crate) fn fetch_entries(&mut self) {
        self.with_history(|history, host| history.fetch_entries(host));
    }

    pub(crate) fn fetching_entries(&self) -> bool {
        self.history.fetching_entries()
    }

    pub(crate) fn set_fetching_entries(&mut self, fetching: bool) {
        self.history.set_fetching_entries(fetching);
    }

    pub(crate) fn wrong_community(&self) -> bool {
        self.history.wrong_community()
    }

    pub(crate) fn mark_wrong_community(&mut self) {
        self.history.mark_wrong_community();
    }

    pub(crate) fn hiding_changes(&self) -> bool {
        self.history.hiding()
    }

    #[cfg(test)]
    pub(crate) fn set_hiding_changes(&mut self, hiding: bool) {
        self.history.set_hiding(hiding);
    }

    #[cfg(test)]
    pub(crate) fn strict_away(&self) -> bool {
        self.history.strict_away()
    }

    /// A message from another device opened, gossiping `entry` as its
    /// sender's head.
    pub(crate) fn heard(
        &mut self,
        channel: Id,
        message: u64,
        device: PublicKey,
        entry: Signed,
        server_time: u64,
    ) {
        self.with_history(|history, host| {
            history.heard(host, channel, message, device, entry, server_time);
        });
    }

    /// Whether no message names a head this device's log doesn't have yet.
    pub(crate) fn heads_settled(&self) -> bool {
        self.history.heads_settled()
    }

    /// Whether sending waits: a refusal of changes other members hold is
    /// being checked, or the server failed and is being tried again.
    /// Queued texts go once it settles.
    pub fn sending_held(&self) -> bool {
        self.history.sending_held()
    }

    /// The server refuses entries that replay and supplies nothing in
    /// their place.
    pub(crate) fn hiding_found(&mut self) {
        self.with_history(|history, host| history.hiding_found(host));
    }

    /// An entry came by itself, or this device's own was taken: it may be the
    /// one the sender is waited for, or stand in its place. While the server
    /// is asked, only its answer tells what it lacks.
    pub(crate) fn appended_for_catch_up(&mut self) {
        self.with_history(|history, host| history.appended_for_catch_up(host));
    }

    /// The log reaches the server's head: what the server supplied settles
    /// the catch-up, also while the sender is waited for, or the sender is
    /// asked for the rest.
    pub(crate) fn fetched_for_catch_up(&mut self) {
        self.with_history(|history, host| history.fetched_for_catch_up(host));
    }

    /// The server answered a fetch with an error. Before the sender is
    /// asked, that is the server supplying nothing, so the sender is asked;
    /// while checking a refusal, it is a server failure, tried again and in
    /// the end taken for hiding.
    pub(crate) fn entries_failed_for_catch_up(&mut self) {
        self.with_history(|history, host| history.entries_failed_for_catch_up(host));
    }

    /// Whether a message named entries this device looks for.
    pub(crate) fn catches_up(&self) -> bool {
        self.history.catches_up()
    }

    /// Another member asks this device for entries its message gossiped.
    pub(crate) fn entries_requested(
        &mut self,
        channel: Id,
        requester: PublicKey,
        r: &pb::EntriesRequest,
    ) {
        self.with_history(|history, host| {
            history.entries_requested(host, channel, requester, r);
        });
    }

    /// The sender's entries arrived: replay them toward the heard head.
    pub(crate) fn entries_delivered(&mut self, device: PublicKey, d: pb::EntriesDelivery) {
        self.with_history(|history, host| history.entries_delivered(host, device, d));
    }

    /// The server took an entry it lacked.
    pub(crate) fn relayed(&mut self, entry: &Signed) {
        self.with_history(|history, host| history.relayed(host, entry));
    }

    /// Whether the catch-up under way waits for the server's answer to
    /// `entry`, given back to it.
    pub(crate) fn gives_back(&self, entry: &Signed) -> bool {
        self.history.gives_back(entry)
    }

    /// Whether `request` gives back an entry whose refusal is final here
    /// also where the server says to try later: it says so for apps that
    /// take any other answer for hiding changes.
    pub(crate) fn refusal_stands(&self, request: &Request) -> bool {
        self.history
            .refusal_stands(&HistoryView::new(self), request)
    }

    /// The server refused an entry it lacked: fetch again, and stop
    /// sending if it still supplies nothing in that entry's place. An
    /// error that says nothing of the entry (the server failing) is tried
    /// again.
    pub(crate) fn relay_refused(&mut self, entry: &Signed, code: pb::ErrorCode) {
        self.with_history(|history, host| history.relay_refused(host, entry, code));
    }

    /// When the answer awaited is due, or the server is tried again (ms).
    pub(crate) fn catch_up_wakeup(&self) -> Option<u64> {
        self.history.catch_up_wakeup()
    }

    pub(crate) fn catch_up_tick(&mut self) {
        self.with_history(|history, host| history.catch_up_tick(host));
    }

    /// Once the log is caught up: fetch the stored attestations, attest
    /// if due, and show the trust that follows.
    pub(crate) fn attest_if_due(&mut self) {
        self.with_history(|history, host| history.attest_if_due(host));
    }

    /// The clock moved on by `passed` ms since the last look. After a sleep
    /// nobody is taken for unseen before the server has answered anew.
    pub(crate) fn time_passed(&mut self, passed: u64) {
        self.with_history(|history, host| history.time_passed(host, passed));
    }

    /// The server kept this member's attestation.
    pub(crate) fn attested(&mut self, signed: &Signed) {
        self.with_history(|history, host| history.attested(host, signed));
    }

    /// Trust loads as soon as the stored attestations came and the entries
    /// they name were fetched. This connection's own isn't waited for: it
    /// says nothing of who else was seen.
    pub(crate) fn load_if_answered(&mut self) {
        self.with_history(|history, host| history.load_if_answered(host));
    }

    /// Signed in.
    pub(crate) fn asking_begins(&mut self) {
        self.with_history(|history, host| history.asking_begins(host));
    }

    /// Has the app look at [`Engine::awaits_server`] once that has taken
    /// long enough to be shown.
    pub(crate) fn asking_tick(&mut self) {
        self.with_history(|history, host| history.asking_tick(host));
    }

    /// Whether something this person wrote in `channel` waits, and has for a
    /// while, for the server to say who was seen: nothing else tells them
    /// why it isn't sent.
    pub fn awaits_server(&self, channel: Id) -> bool {
        self.history.awaits_server(&HistoryView::new(self), channel)
    }

    /// Drops the text of `send_id` where [`Engine::awaits_server`] has it
    /// wait, as the person took it back: answers as
    /// [`Engine::forget_queued`].
    pub fn take_back(&mut self, send_id: &[u8; 16]) -> Option<Vec<u8>> {
        self.with_history(|history, host| history.take_back(host, send_id))
    }

    /// An attestation from the server, stored or just made.
    pub(crate) fn heard_attestation(&mut self, signer: PublicKey, signed: &Signed) {
        self.with_history(|history, host| {
            history.heard_attestation(host, signer, signed);
        });
    }

    /// The server couldn't give the stored attestations, or the entries they
    /// name: who was seen isn't known, and it is asked again.
    pub(crate) fn attestations_failed(&mut self) {
        self.with_history(|history, host| history.attestations_failed(host));
    }

    /// The stored attestations: judged together, once all are in.
    pub(crate) fn stored_attestations(&mut self, a: pb::Attestations) {
        self.with_history(|history, host| history.stored_attestations(host, a));
    }

    #[cfg(test)]
    pub(crate) fn attestations_loaded(&self) -> bool {
        self.history.attestations_loaded()
    }

    /// Shows the trust when it changes.
    pub(crate) fn update_trust(&mut self) {
        self.with_history(|history, host| history.update_trust(host));
    }

    /// Whether a text for `channel` waits to be sealed until the stored
    /// attestations load: only where a pause could apply. The owner's waits
    /// only until the log says that they still are.
    pub(crate) fn awaiting_trust(&self, channel: Id) -> bool {
        self.history
            .awaiting_trust(&HistoryView::new(self), channel)
    }

    /// Whether what is written in `channel` waits for the person or for
    /// somebody in charge. Not before the stored attestations have loaded: a
    /// text queued meanwhile is checked when it is sealed.
    pub(crate) fn waits_for_owner(&self, channel: Id) -> bool {
        self.history
            .waits_for_owner(&HistoryView::new(self), channel)
    }

    /// Why what is written in `channel` waits for somebody in charge, if it
    /// does.
    pub fn owner_away(&self, channel: Id) -> Option<Away> {
        self.history.owner_away(&HistoryView::new(self), channel)
    }

    /// The person's answer in `channel`, where [`Engine::owner_away`] asked
    /// with this `since`: to send what waits there, and what they write next,
    /// or to have it wait. It stands until somebody in charge is seen; to
    /// send, for a week at most.
    pub fn answer_away(&mut self, channel: Id, since: u64, send: bool, now_ms: u64) {
        let pump = self
            .with_history(|history, host| history.answer_away(host, channel, since, send, now_ms));
        if pump {
            self.pump();
        }
    }

    /// Whether nothing is sent, and nobody asked, while the owner or two
    /// moderators haven't been seen for a week. Not kept: the app says so
    /// each time it opens the engine, and when the person changes it.
    pub fn stop_while_away(&mut self, never: bool) {
        let pump = self.with_history(|history, host| history.stop_while_away(host, never));
        if pump {
            self.pump();
        }
    }

    /// What is known of who is in charge; nothing before the stored
    /// attestations have loaded.
    pub fn in_charge(&self) -> Option<InCharge> {
        self.history.in_charge(&HistoryView::new(self))
    }

    /// When the trust could next change or an attestation is due (ms).
    pub(crate) fn trust_wakeup(&self) -> Option<u64> {
        self.history.trust_wakeup(&HistoryView::new(self))
    }
}
