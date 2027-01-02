//! The engine's part in the log's history: what it lends it, the order of
//! what it does together with other modules, and the server's answers to the
//! requests of the community log, with its refusals.

use crate::history::kept_back::{Named, stored_at};
use crate::history::trust::{Away, InCharge};
use crate::history::{Around, History, Left, Waiting};
use crate::*;
use moose_core::community::verify_attestation;

/// A message's part in what its device holds of the log.
pub(crate) struct Naming {
    who: PublicKey,
    pub(crate) device: PublicKey,
    sent_at: u64,
    pub(crate) entry: Signed,
}

impl Naming {
    /// None where it names no entry.
    pub(crate) fn of(opened: &Opened) -> Option<Self> {
        Some(Self {
            who: opened.identity,
            device: opened.device,
            sent_at: opened.sent_at,
            entry: opened.gossip.clone()?,
        })
    }
}

impl Engine {
    /// What history may see.
    fn history_around(&self) -> Around<'_> {
        Around::new(
            &self.keys,
            &self.session,
            (&self.replay, &self.accounts),
            &self.groups,
            &self.outbox,
            self.out.clock,
        )
    }

    /// History, to be changed, with what it may see and where what it asks and
    /// tells goes.
    fn history_parts(&mut self) -> (&mut History, Around<'_>, &mut Out) {
        // As [`Engine::history_around`], field by field, which leaves history
        // and the way out free.
        let around = Around::new(
            &self.keys,
            &self.session,
            (&self.replay, &self.accounts),
            &self.groups,
            &self.outbox,
            self.out.clock,
        );
        (&mut self.history, around, &mut self.out)
    }

    /// Entries were asked for; the next answer from the server settles it.
    pub(crate) fn fetch_entries(&mut self) {
        self.history
            .fetch(self.replay.community.as_ref(), &mut self.out);
    }

    pub(crate) fn fetching_entries(&self) -> bool {
        self.history.fetching_entries()
    }

    pub(crate) fn set_fetching_entries(&mut self, fetching: bool) {
        self.history.set_fetching_entries(fetching);
    }

    /// Does what a step of catching up left, until nothing is left.
    fn goes_on_catching_up(&mut self, mut left: Left) {
        loop {
            match left {
                Left::Nothing => return,
                // Anything held while the catch-up ran goes now (a busy
                // channel ignores this and sends when its step ends).
                Left::Ended => {
                    self.sync_queued();
                    let (history, around, out) = self.history_parts();
                    left = history.next_heard(&around, out);
                }
                Left::Ask { channel, content } => {
                    self.outbox.push(channel, Outgoing::Control(*content));
                    return self.sync_channel(channel);
                }
                Left::Stop => return self.stop_sending(),
            }
        }
    }

    /// Has each channel with something queued send what may go now.
    fn sync_queued(&mut self) {
        let queued: Vec<Id> = self.outbox.waiting_channels().collect();
        for channel in queued {
            self.sync_channel(channel);
        }
    }

    fn sends_what_waited(&mut self, waiting: Waiting) {
        match waiting {
            Waiting::Stays => {}
            Waiting::GoesNow => self.sync_queued(),
        }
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
        let (history, around, out) = self.history_parts();
        let left = history.heard(&around, out, (channel, message), device, entry, server_time);
        self.goes_on_catching_up(left);
    }

    /// What `naming`, of a message in `channel` that the server dates `at`, says
    /// of the head its device holds.
    pub(crate) fn message_named(&mut self, channel: Id, naming: &Naming, at: u64) {
        let Some(entry) = decode_entry(&naming.entry) else {
            return;
        };
        let named = Named {
            who: naming.who,
            device: naming.device,
            sequence: entry.sequence,
            hash: entry_hash(&naming.entry),
            at,
            signed_at: naming.sent_at,
            in_message: true,
        };
        self.head_named(Some(channel), &named);
    }

    /// What `signer`'s attestation says of the head their device holds: as it
    /// was made, or one the server had `stored`.
    pub(crate) fn attestation_named(&mut self, signer: PublicKey, signed: &Signed, stored: bool) {
        let c = self.replay.community.as_ref();
        let Some(a) = c.and_then(|c| verify_attestation(c, &signer, signed).ok()) else {
            return;
        };
        let now = self.server_now();
        let named = Named {
            who: signer,
            device: a.device,
            sequence: a.head_sequence,
            hash: a.head_hash,
            at: if stored {
                stored_at(a.created_at).min(now)
            } else {
                now
            },
            signed_at: a.created_at,
            in_message: false,
        };
        self.head_named(None, &named);
    }

    /// The server's time, as far as this device knows it.
    pub(crate) fn server_now(&self) -> u64 {
        self.session.server_clock().at(self.out.clock.now)
    }

    /// Whether others' heads say what the server keeps from them: not while
    /// it lacks changes that this device holds, as it was put back to a
    /// backup, or its log parted from this one.
    fn watches(&self) -> bool {
        !self.giving_back() && !self.log_differs()
    }

    fn head_named(&mut self, channel: Option<Id>, named: &Named) {
        if !self.watches() {
            return;
        }
        let (history, around, out) = self.history_parts();
        if !history.head_named(&around, out, named) {
            return;
        }
        let device = named.device;
        let channels = channel.into_iter().chain(self.text_channel_ids());
        let read = channels.filter_map(|id| Some((id, self.current_readers(id)?)));
        let mine = self.device_key();
        let both = |r: &Readers| [mine, device].iter().all(|d| r.devices.contains_key(d));
        let Some((channel, readers)) = read.into_iter().find(|(_, r)| both(r)) else {
            return;
        };
        let online = |who: &PublicKey| !self.presence.online_known() || self.online().contains(who);
        let see_it = readers.devices.values().copied().filter(online).collect();
        let (history, around, _) = self.history_parts();
        history.send_in_turn(&around, device, channel, &see_it);
    }

    /// Sends each device what it lacks, once it is this one's turn.
    pub(crate) fn kept_back_tick(&mut self) {
        if !self.watches() {
            return self.history.watch_anew(&mut self.out);
        }
        let (history, around, _) = self.history_parts();
        let sends = history.sends_lacking(&around);
        for (device, channel, content) in sends {
            let readers = self.current_readers(channel);
            if readers.is_some_and(|r| r.devices.contains_key(&device)) {
                self.outbox.push(channel, Outgoing::Control(content));
                self.sync_channel(channel);
            }
        }
    }

    /// When the next device is sent what it lacks (ms).
    pub(crate) fn kept_back_wakeup(&self) -> Option<u64> {
        self.history.watch_wakeup(&self.history_around())
    }

    /// The members from whom the server keeps entries that took something
    /// away, such as a removal: each went on naming an older head after
    /// others sent them those. Someone whose app was changed can bring that
    /// about for themselves, and for nobody else.
    pub fn kept_from(&self) -> BTreeSet<PublicKey> {
        self.history.kept_from(&self.history_around())
    }

    /// The log took in `entry`: one that took something away is watched.
    pub(crate) fn watch_entry(&mut self, entry: &pb::CommunityEntry) {
        let c = self.replay.community.as_ref();
        let took_away = c.is_some_and(|c| c.rights == entry.sequence && entry.sequence > 0);
        if !took_away && entry.sequence > 0 {
            return;
        }
        let (history, around, _) = self.history_parts();
        history.watch_entry(&around, entry.sequence, entry.created_at, took_away);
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
        let left = self.history.hiding_found(&mut self.out);
        self.goes_on_catching_up(left);
    }

    /// An entry came by itself, or this device's own was taken: it may be the
    /// one the sender is waited for, or stand in its place. While the server
    /// is asked, only its answer tells what it lacks.
    pub(crate) fn appended_for_catch_up(&mut self) {
        let (history, around, out) = self.history_parts();
        let left = history.appended_for_catch_up(&around, out);
        self.goes_on_catching_up(left);
    }

    /// The log reaches the server's head: what the server supplied settles
    /// the catch-up, also while the sender is waited for, or the sender is
    /// asked for the rest.
    pub(crate) fn fetched_for_catch_up(&mut self) {
        let (history, around, out) = self.history_parts();
        let left = history.fetched_for_catch_up(&around, out);
        self.goes_on_catching_up(left);
    }

    /// The server answered a fetch with an error. Before the sender is
    /// asked, that is the server supplying nothing, so the sender is asked;
    /// while checking a refusal, it is a server failure, tried again and in
    /// the end taken for hiding.
    pub(crate) fn entries_failed_for_catch_up(&mut self) {
        let (history, around, out) = self.history_parts();
        let left = history.entries_failed_for_catch_up(&around, out);
        self.goes_on_catching_up(left);
    }

    /// Another member asks this device for entries its message gossiped.
    pub(crate) fn entries_requested(
        &mut self,
        channel: Id,
        requester: PublicKey,
        r: &pb::EntriesRequest,
    ) {
        let (history, around, _) = self.history_parts();
        let left = history.entries_requested(&around, channel, requester, r);
        self.goes_on_catching_up(left);
    }

    /// `d` came in the message `id` of `channel`, by `device`. What it wasn't
    /// asked for it sends whoever lacks it: to this device that names a head,
    /// as a message does.
    pub(crate) fn entries_came(
        &mut self,
        channel: Id,
        (id, server_time): (u64, u64),
        device: PublicKey,
        d: pb::EntriesDelivery,
    ) {
        if self.history.awaits_entries_of(&device) {
            return self.entries_delivered(device, d);
        }
        self.history.entries_told(&d.entries);
        if let Some(last) = d.entries.into_iter().next_back() {
            self.heard(channel, id, device, last, server_time);
        }
    }

    /// The sender's entries arrived: replay them toward the heard head.
    pub(crate) fn entries_delivered(&mut self, device: PublicKey, d: pb::EntriesDelivery) {
        let (history, around, out) = self.history_parts();
        let left = history.entries_delivered(&around, out, device, d);
        self.goes_on_catching_up(left);
    }

    /// The server took an entry it lacked.
    pub(crate) fn relayed(&mut self, entry: &Signed) {
        let changed = self.take_entry(entry);
        self.after_entry(changed);
        if self.history.gives_back(entry) {
            let (history, around, out) = self.history_parts();
            let left = history.resubmit_next(&around, out);
            self.goes_on_catching_up(left);
        }
    }

    /// Whether `request` gives back an entry whose refusal is final here
    /// also where the server says to try later: it says so for apps that
    /// take any other answer for hiding changes.
    pub(crate) fn refusal_stands(&self, request: &Request) -> bool {
        self.history.refusal_stands(&self.history_around(), request)
    }

    /// The server refused an entry it lacked: fetch again, and stop
    /// sending if it still supplies nothing in that entry's place. An
    /// error that says nothing of the entry (the server failing) is tried
    /// again.
    pub(crate) fn relay_refused(&mut self, entry: &Signed, code: pb::ErrorCode) {
        let (history, around, out) = self.history_parts();
        let left = history.relay_refused(&around, out, entry, code);
        self.goes_on_catching_up(left);
    }

    pub(crate) fn catch_up_tick(&mut self) {
        let (history, around, out) = self.history_parts();
        let left = history.catch_up_tick(&around, out);
        self.goes_on_catching_up(left);
    }

    /// Once the log is caught up: fetch the stored attestations, attest
    /// if due, and show the trust that follows.
    pub(crate) fn attest_if_due(&mut self) {
        let (history, around, out) = self.history_parts();
        let Some(attesting) = history.ask_if_due(&around, out) else {
            return;
        };
        self.load_if_answered();
        let offline = self.appears_offline();
        let (history, around, out) = self.history_parts();
        history.attest(attesting, &around, out, offline);
        self.update_trust();
    }

    /// The clock moved on by `passed` ms since the last look. After a sleep
    /// nobody is taken for unseen before the server has answered anew.
    pub(crate) fn time_passed(&mut self, passed: u64) {
        let (history, around, out) = self.history_parts();
        history.time_passed(&around, out, passed);
    }

    /// Trust loads as soon as the stored attestations came and the entries
    /// they name were fetched. This connection's own isn't waited for: it
    /// says nothing of who else was seen.
    pub(crate) fn load_if_answered(&mut self) {
        let answered = self.history.answered_now();
        if matches!(answered, Waiting::Stays) {
            return;
        }
        self.update_trust();
        // Texts held until then go, or wait for the person, now.
        self.sends_what_waited(answered);
        self.history.tell_if_was_slow(&mut self.out);
    }

    /// Whether something this person wrote in `channel` waits, and has for a
    /// while, for the server to say who was seen: nothing else tells them
    /// why it isn't sent.
    pub fn awaits_server(&self, channel: Id) -> bool {
        self.history.awaits_server(&self.history_around(), channel)
    }

    /// Drops the text of `send_id` where [`Engine::awaits_server`] or
    /// [`Engine::held_for_signed`] has it wait, as the person took it back:
    /// answers as [`Engine::forget_queued`].
    pub fn take_back(&mut self, send_id: &[u8; 16]) -> Option<Vec<u8>> {
        let mut waiting = self.outbox.waiting_channels();
        let held = waiting.find(|channel| self.held_for_signed(*channel).contains(send_id));
        drop(waiting);
        if held.is_none() && !self.history.may_take_back(&self.history_around(), send_id) {
            return None;
        }
        let taken = self.forget_queued(send_id);
        if let Some(channel) = held
            && self.held_for_signed(channel).is_empty()
        {
            self.outbox.answered_who(channel);
        }
        taken
    }

    /// An attestation from the server, stored or just made.
    pub(crate) fn heard_attestation(&mut self, signer: PublicKey, signed: &Signed) {
        let (history, around, out) = self.history_parts();
        let waiting = history.heard_attestation(&around, out, signer, signed);
        self.sends_what_waited(waiting);
    }

    /// The stored attestations: judged together, once all are in.
    pub(crate) fn stored_attestations(&mut self, a: pb::Attestations) {
        for event in a.attestations {
            let (Ok(signer), Some(signed)) =
                (PublicKey::from_bytes(&event.signer), event.attestation)
            else {
                continue;
            };
            self.heard_attestation(signer, &signed);
            self.attestation_named(signer, &signed, true);
        }
        self.history.stored_all_in();
        self.load_if_answered();
    }

    /// Shows the trust when it changes.
    pub(crate) fn update_trust(&mut self) {
        let (history, around, out) = self.history_parts();
        let waiting = history.update_trust(&around, out);
        self.sends_what_waited(waiting);
    }

    /// Whether a text for `channel` waits to be sealed until the stored
    /// attestations load: only where a pause could apply. The owner's waits
    /// only until the log says that they still are.
    pub(crate) fn awaiting_trust(&self, channel: Id) -> bool {
        self.history.awaiting_trust(&self.history_around(), channel)
    }

    /// Whether what is written in `channel` waits for the person or for
    /// somebody in charge. Not before the stored attestations have loaded: a
    /// text queued meanwhile is checked when it is sealed.
    pub(crate) fn waits_for_owner(&self, channel: Id) -> bool {
        self.history
            .waits_for_owner(&self.history_around(), channel)
    }

    /// Why what is written in `channel` waits for somebody in charge, if it
    /// does.
    pub fn owner_away(&self, channel: Id) -> Option<Away> {
        self.history.owner_away(&self.history_around(), channel)
    }

    /// The person's answer in `channel`, where [`Engine::owner_away`] asked
    /// with this `since`: to send what waits there, and what they write next,
    /// or to have it wait. It stands until somebody in charge is seen; to
    /// send, for a week at most.
    pub fn answer_away(&mut self, channel: Id, since: u64, send: bool, now_ms: u64) {
        // As it was asked: time alone may have it looked into anew.
        let asked = self.owner_away(channel);
        self.set_time(now_ms);
        self.news();
        let (history, around, out) = self.history_parts();
        match history.answer_away(&around, out, asked, channel, since, send) {
            Waiting::Stays => {}
            Waiting::GoesNow => {
                self.sync_channel(channel);
                self.pump();
            }
        }
    }

    /// Whether nothing is sent, and nobody asked, while the owner or two
    /// moderators haven't been seen for a week. Not kept: the app says so
    /// each time it opens the engine, and when the person changes it.
    pub fn stop_while_away(&mut self, never: bool) {
        match self.history.stop_while_away(&mut self.out, never) {
            Waiting::Stays => {}
            Waiting::GoesNow => {
                self.sync_queued();
                self.pump();
            }
        }
    }

    /// What is known of who is in charge; nothing before the stored
    /// attestations have loaded.
    pub fn in_charge(&self) -> Option<InCharge> {
        self.history.in_charge(&self.history_around())
    }

    /// When the trust could next change or an attestation is due (ms).
    pub(crate) fn trust_wakeup(&self) -> Option<u64> {
        self.history.trust_wakeup(
            &self.history_around(),
            self.appears_offline(),
            self.statuses_undecided_until(),
        )
    }

    pub(crate) fn history_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Entries, Reply::Entries(e)) => self.entries(e),
            (Pending::Submit(entry), Reply::EntryAccepted(_)) => {
                self.out.requests.set_submitting(false);
                self.set_retried(false);
                self.out.requests.set_joins_waited(0);
                self.out.requests.set_races(0);
                self.out.requests.clear_offered();
                self.news();
                let plain = self
                    .out
                    .requests
                    .submitted_mut()
                    .take()
                    .map(|asked| asked.change);
                self.out.requests.change_landed(&entry);
                let changed = self.take_entry(&entry);
                self.named_names_key(&entry, plain.as_ref());
                self.after_entry(changed);
            }
            (Pending::Relay(entry), Reply::EntryAccepted(_)) => self.relayed(&entry),
            (Pending::Attestations, Reply::Attestations(a)) => self.stored_attestations(a),
            (Pending::Attest(signed), Reply::Ok(_)) => {
                self.heard_attestation(self.identity(), &signed);
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn history_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            // Removed since it signed in, by a change it didn't hear of or
            // couldn't follow: no server gives it that one any more.
            Pending::Entries
                if code == ErrorCode::NotAMember
                    && self.member()
                    && self.replay.community.is_some()
                    && !self.join_lost() =>
            {
                self.set_fetching_entries(false);
                self.no_longer_member();
            }
            Pending::Entries => {
                self.set_fetching_entries(false);
                self.asks_who_waits();
                self.fail(None, e.message);
                self.entries_failed_for_catch_up();
                self.giving_look_failed();
                self.history.attestations_failed(self.out.clock.now_ms);
            }
            Pending::Submit(entry) => {
                self.out.requests.set_submitting(false);
                if matches!(
                    open_change(&entry),
                    Some(Change::Found(_) | Change::Join(_) | Change::Account(_))
                ) {
                    // The key packages it carried were never stored.
                    self.session.clear_published();
                }
                // This account's steps meeting another entry are caught up
                // and tried again for as long as entries keep landing first
                // (each of an account's devices brings them); once the log
                // holds them, they are dropped (submit_next).
                // A join is signed again on the new head in the same way.
                let tries = match open_change(&entry) {
                    Some(Change::Account(_)) if self.member() => STEPS_RACES,
                    Some(Change::Join(_)) if !self.member() => ADMISSION_RACES,
                    _ => 0,
                };
                // The log may end at a change dated later than this device's
                // clock says, which only its members know.
                let early = code == ErrorCode::EntryRefused
                    && tries == ADMISSION_RACES
                    && !self.out.requests.replace_joins_late(true);
                // Nor may that be late enough, for some seconds.
                let still_early = !early
                    && code == ErrorCode::EntryRefused
                    && tries == ADMISSION_RACES
                    && e.message
                        .contains(&EntryError::TimeWentBackwards.to_string());
                if still_early && self.out.requests.joins_waited() < JOINS_AGAIN {
                    self.out
                        .requests
                        .set_joins_waited(self.out.requests.joins_waited() + 1);
                    self.out.requests.clear_submitted();
                    self.queue_request_at(
                        self.out.clock.now_ms + JOINS_AGAIN_MS,
                        Pending::Head,
                        Request::GetHead(self.session.head_request()),
                    );
                    return Ok(());
                }
                self.out.requests.set_joins_waited(0);
                let racing =
                    early || code == ErrorCode::StaleHead && self.out.requests.races() < tries;
                self.out.requests.set_races(if racing {
                    self.out.requests.races() + 1
                } else {
                    0
                });
                let submitted = self.out.requests.submitted_mut().take();
                let submitted = match submitted {
                    // Another entry has its place: the log says what became
                    // of a person's change.
                    Some(asked) if asked.made.is_some() && code == ErrorCode::StaleHead => {
                        self.unanswered_refused(&entry, asked);
                        return Ok(());
                    }
                    other => other,
                };
                let deletes = open_change(&entry)
                    .as_ref()
                    .and_then(messages::deletions::deleted_by);
                if let (ErrorCode::NotFound, Some((channel, id))) = (code, deletes) {
                    self.set_retried(false);
                    self.nothing_to_delete(channel, id);
                    self.submit_next();
                    return Ok(());
                }
                let renews = |a: &Asked| self.renews_names_key(&a.change);
                if submitted.as_ref().is_some_and(renews) {
                    if self.names.holds_no_key() {
                        self.not_named_anew(code == ErrorCode::StaleHead);
                        return Ok(());
                    }
                    // Another entry landed first, or this server takes none
                    // like it: nobody asked for it, so nobody is told.
                    self.set_retried(false);
                    if code == ErrorCode::StaleHead {
                        self.fetch_entries();
                    } else {
                        self.submit_next();
                    }
                    return Ok(());
                }
                let submitted = submitted.or_else(|| open_change(&entry).map(Asked::from));
                let refused = submitted.clone();
                // A server that shows it as taken isn't sent another.
                let made = submitted.as_ref().is_some_and(|a| a.made.is_some());
                let seen = made && self.out.requests.is_in_the_log(&self.replay.log, &entry);
                let change = submitted
                    .filter(|_| self.member() && !seen && (!self.out.requests.retried() || racing));
                if let (Some(change), ErrorCode::EntryRefused | ErrorCode::StaleHead) =
                    (change, code)
                {
                    // Perhaps another entry landed first: catch up, then
                    // sign it once more on top of the new head.
                    self.out.requests.signs_anew(&entry, change);
                    self.fetch_entries();
                } else if racing {
                    // Another entry landed between the head and the join.
                    self.request(Pending::Head, Request::GetHead(self.session.head_request()));
                } else {
                    let again = self.out.requests.take_retried();
                    if self.member() {
                        if let Some((channel, id)) = deletes.filter(|_| refuses_for_good(code))
                            && self.stays_undeleted(channel, id)
                        {
                            self.out.tell(Event::DeletionRefused {
                                channel,
                                id,
                                message: e.message,
                                ask: false,
                            });
                            self.submit_next();
                            return Ok(());
                        }
                        let anew = code == ErrorCode::Clock && !again && !seen;
                        self.change_refused_for_good(&entry, refused, anew, e.message);
                        return Ok(());
                    }
                    self.out.requests.clear_changes();
                    let admission = matches!(
                        open_change(&entry),
                        Some(Change::Join(_) | Change::Found(_))
                    );
                    if admission {
                        let message = if code == ErrorCode::StaleHead {
                            // The server's own text promises a retry.
                            "Many changes reached this server at once. Try joining again.".into()
                        } else {
                            e.message
                        };
                        self.out.tell(Event::AdmissionRefused { message });
                    } else {
                        self.fail(None, e.message);
                    }
                }
            }
            Pending::Relay(entry) => self.relay_refused(&entry, code),
            // Asked again on the next connection; a refused attestation is
            // made again at the next hourly one or on reconnecting.
            Pending::Attestations => self.history.attestations_failed(self.out.clock.now_ms),
            // Made again in an hour.
            Pending::Attest(_) => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
