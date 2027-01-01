//! The engine's part in the outbox: what it lends it, the order of what they
//! do together with other modules, what the app asks of it, and what the
//! server answers to the requests of sending, with its refusals.

use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::out::{Clock, Out};
use crate::outbox::renewing::Renewal;
use crate::outbox::sealed::{CarriesNone, NotServed, Signing, Upload, Waiting};
use crate::outbox::{Around, Outbox};
use crate::session::Session;
use crate::*;

/// What the outbox may see, of the parts of the engine that are lent to it.
fn around<'a>(
    keys: &'a Keys,
    session: &'a Session,
    layout: &'a Layout,
    replay: &'a Replay,
    device: PublicKey,
    clock: Clock,
) -> Around<'a> {
    Around {
        session,
        seen: Seen {
            layout,
            replay,
            me: keys.identity.public(),
            device,
            now: clock.now,
        },
        clock,
    }
}

impl Engine {
    /// What the outbox is read by.
    fn outbox_around(&self) -> Around<'_> {
        around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        )
    }

    /// The outbox, to be changed, with what it may see and where what it asks
    /// and tells goes.
    fn outbox_parts(&mut self) -> (&mut Outbox, Around<'_>, &mut Out) {
        // As [`Engine::outbox_around`], field by field, which leaves the
        // outbox and the way out free.
        let around = around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        );
        (&mut self.outbox, around, &mut self.out)
    }

    /// Sends texts sealed where the server allows it (decision record
    /// 0006), or stops; texts already queued follow the setting when sent.
    pub fn set_sealed_sending(&mut self, on: bool) {
        self.outbox.set_sealed_sending(on);
        self.pump();
    }

    /// Sealed requests for the app to post, each its request id and an
    /// encoded `ClientFrame`: POST each to `https://{server}/v1/sealed`
    /// and pass the answer's body to [`Engine::receive`], or call
    /// [`Engine::sealed_unposted`] when it couldn't be posted.
    pub fn take_sealed(&mut self) -> Vec<(u64, Vec<u8>)> {
        self.outbox.take_sealed()
    }

    /// The sealed request `id` couldn't be posted (no answer, or one that
    /// isn't a frame): it is tried again later, with the same tokens and
    /// send id, so the server stores it once.
    pub fn sealed_unposted(&mut self, id: u64, now_ms: u64) {
        self.set_time(now_ms);
        let Some((pending, request)) = self.take_inflight_request(id) else {
            return;
        };
        if !self.taken_back_since(&pending) {
            self.outbox.sealed_unposted(&mut self.out, pending, request);
        }
        self.pump();
    }

    /// The server has no sealed path (`/v1/sealed` answered not found: an
    /// older server, or one rolled back to it), so request `id` stored
    /// nothing: it and every later text go signed in on this connection.
    pub fn sealed_not_served(&mut self, id: u64, now_ms: u64) {
        self.set_time(now_ms);
        let taken = self.take_inflight_request(id).map(|(pending, _)| pending);
        match self.outbox.sealed_not_served(taken) {
            NotServed::Nothing => {}
            NotServed::Pump => self.pump(),
            NotServed::SendAgain(slot) => {
                let s = self.groups.slots.entry(slot).or_default();
                s.busy = false;
                s.again = true;
                self.sync_slot(slot);
                self.pump();
            }
        }
    }

    /// Whether texts in `channel` may go sealed now, tokens aside.
    #[cfg(test)]
    pub(crate) fn seals_in(&self, channel: Id) -> bool {
        self.outbox.seals_in(&self.outbox_around(), channel)
    }

    /// Whether a deletion in `channel` may go sealed now, tokens aside:
    /// wherever a text may, and in slow mode.
    pub fn seals_deletions(&self, channel: Id) -> bool {
        self.outbox.seals_deletions(&self.outbox_around(), channel)
    }

    /// How the deletion `text` goes out of `channel` now, passing over what
    /// was refused or can't be paid for.
    pub(crate) fn deletion_plan(
        &mut self,
        channel: Id,
        pay: &mut Pay,
        signing: Signing,
    ) -> DeletionPlan {
        let (outbox, around, out) = self.outbox_parts();
        outbox.deletion_plan(&around, out, channel, pay, signing)
    }

    /// How long `content` is once it is sealed, or a little longer, never less:
    /// a text that takes more tokens than it asked for would go signed in.
    pub(crate) fn sealed_bytes(&self, content: &pb::Content) -> usize {
        self.outbox.sealed_bytes(&self.outbox_around(), content)
    }

    /// How a text of about `bytes` sealed goes out in `channel`, before it is
    /// sealed. `files`: it carries some, each uploaded sealed; `wake`: whom
    /// it names.
    pub(crate) fn text_plan(
        &mut self,
        channel: Id,
        files: bool,
        wake: Option<&pb::Wake>,
        bytes: usize,
    ) -> TextPlan {
        let (outbox, around, out) = self.outbox_parts();
        outbox.text_plan(&around, out, channel, files, wake, bytes)
    }

    /// Announces the files waiting, each sealed where the wallet pays for it.
    pub(crate) fn start_uploads(&mut self) {
        let (outbox, around, out) = self.outbox_parts();
        outbox.start_uploads(&around, out);
    }

    /// The server refused `upload`'s tokens or, with another `code`, the file
    /// itself: whether it is announced again.
    pub(crate) fn sealed_upload_refused(&mut self, upload: Upload, code: ErrorCode) -> bool {
        self.outbox.sealed_upload_refused(upload, code)
    }

    /// Queues a file to announce.
    pub(crate) fn upload(&mut self, upload: Upload) {
        self.outbox.upload(upload);
    }

    /// The files that wait for tokens, which are forgotten.
    pub(crate) fn uploads_dropped(&mut self) -> Vec<u64> {
        self.outbox.uploads_dropped()
    }

    /// The server took a file; `secret` is empty for one uploaded signed in.
    pub(crate) fn uploaded(&mut self, blob: &[u8], secret: Vec<u8>) {
        self.outbox.uploaded(blob, secret);
    }

    /// The attach secret of each of `files`, empty for one uploaded signed in.
    pub(crate) fn secrets_of(&self, files: &[pb::Attachment]) -> Vec<Vec<u8>> {
        self.outbox.secrets_of(files)
    }

    #[cfg(test)]
    pub(crate) fn sealing_secret(&mut self, blob: &[u8], secret: Vec<u8>) {
        self.outbox.sealing_secret(blob, secret);
    }

    /// Knows the attach secrets of `files` again, for a message of an earlier
    /// run that is to be sent anew.
    pub(crate) fn keep_secrets(&mut self, files: &[pb::Attachment], secrets: &[Vec<u8>]) {
        self.outbox.keep_secrets(files, secrets);
    }

    /// A file went with a message, or was given up: its secret, if it was
    /// uploaded sealed, which is forgotten.
    pub(crate) fn secret_done(&mut self, blob: &[u8]) -> Option<Vec<u8>> {
        self.outbox.secret_done(blob)
    }

    /// Takes `count` tokens of `class` for `channel`, if the wallet holds
    /// them all.
    pub(crate) fn pay(
        &mut self,
        channel: Id,
        class: moose_core::tokens::Class,
        count: usize,
    ) -> Option<pb::TokenPayment> {
        self.outbox.pay(channel, class, count)
    }

    /// Schedules and makes the fixed fetches; called as time passes and
    /// as answers arrive.
    pub(crate) fn sealing_tick(&mut self) {
        let (outbox, around, out) = self.outbox_parts();
        outbox.sealing_tick(&around, out);
    }

    /// The server answered what it was asked after the tokens asked for at
    /// `asked_ms`: if those still haven't come they aren't waited for, and
    /// count for nothing when they do. Texts in every channel go signed in
    /// until a later fetch brings some.
    pub(crate) fn tokens_unanswered(&mut self, asked_ms: u64) {
        let (outbox, around, out) = self.outbox_parts();
        let waiting = outbox.tokens_unanswered(&around, out, asked_ms);
        self.resume_sealed_texts(waiting);
    }

    /// When [`Engine::sealing_tick`] next has work, Unix ms. One fetch is
    /// made at a time: the answer to it goes on with the next.
    pub(crate) fn sealing_wakeup(&self) -> Option<u64> {
        self.outbox.sealing_wakeup(&self.outbox_around())
    }

    /// The tokens asked for came. Only those for this device's own hour
    /// and for rights as new as its log's are taken: a server could
    /// otherwise give one member tokens of another hour than everyone else,
    /// and know their texts by it.
    pub(crate) fn tokens_came(&mut self, answer: pb::SendTokens) {
        let (outbox, around, _) = self.outbox_parts();
        let came = outbox.tokens_came(&around, answer);
        // Before anything goes on: what is sealed next names it.
        if let Some(key) = came.carry {
            self.device.carry_token_key(key);
        }
        self.resume_sealed_texts(came.waiting);
    }

    /// The server refused a token fetch: one that predates sealed sending
    /// is not asked again on this connection; otherwise texts go signed in
    /// until the next fetch.
    pub(crate) fn tokens_refused(&mut self, code: ErrorCode) {
        let (outbox, around, _) = self.outbox_parts();
        let waiting = outbox.tokens_refused(&around, code);
        self.resume_sealed_texts(waiting);
    }

    /// Texts waiting for tokens go on.
    fn resume_sealed_texts(&mut self, waiting: Waiting) {
        match waiting {
            Waiting::Stays => {}
            Waiting::GoOn => {
                let idle = self.groups.slots.iter().filter(|(_, s)| !s.busy);
                let idle: Vec<Id> = idle.map(|(&slot, _)| slot).collect();
                for slot in idle {
                    self.sync_slot(slot);
                }
            }
        }
    }

    /// A sealed text paid for with tokens of `paid` was refused with `code`:
    /// whether it goes again (its tokens were stale, or it must go signed
    /// in).
    pub(crate) fn sealed_refused(
        &mut self,
        channel: Id,
        paid: &[(Id, moose_core::tokens::Class)],
        code: ErrorCode,
    ) -> bool {
        self.outbox.sealed_refused(channel, paid, code)
    }

    /// The sealed deletion at the head of `channel`'s queue was refused
    /// with `code`: whether it goes again, paid for in the next way.
    pub(crate) fn sealed_deletion_refused(&mut self, channel: Id, code: ErrorCode) -> bool {
        let (outbox, around, _) = self.outbox_parts();
        outbox.sealed_deletion_refused(&around, channel, code)
    }

    /// A message another member sealed named `key` as its server's token
    /// key: told once when it differs from the one this device was given.
    pub(crate) fn token_key_heard(&mut self, key: Option<[u8; 32]>) {
        self.outbox.token_key_heard(&mut self.out, key);
    }

    /// Routes a request to the sealed outbox if it is one; gives it back
    /// otherwise.
    pub(crate) fn route_sealed(&mut self, id: u64, request: &Request) -> bool {
        let space = self.space();
        self.outbox.route_sealed(space, id, request)
    }

    /// Clears what a connection held: fetches and posts in flight, and a
    /// server's refusal of sealed sending, asked again on the next one
    /// (the server may have been upgraded meanwhile).
    pub(crate) fn sealing_disconnected(&mut self) {
        self.outbox.sealing_disconnected();
    }

    /// The community went on at another server, whose tokens and token key
    /// are its own. Members may name the key of the one before for a while.
    pub(crate) fn sealing_moved(&mut self) {
        let CarriesNone = self.outbox.sealing_moved();
        self.device.carry_no_token_key();
    }

    /// Signed in on a new connection: posts that failed before say nothing
    /// of the server now, so a text's next failure waits as its first did.
    pub(crate) fn sealing_reached(&mut self) {
        self.outbox.sealing_reached();
    }

    /// A sealed message was accepted: its retries are forgotten.
    pub(crate) fn sealed_accepted(&mut self, send_id: &[u8]) {
        self.outbox.sealed_accepted(send_id);
    }

    /// The server asks for one.
    pub(crate) fn asked_to_renew_rights(&mut self) {
        let (differs, offline) = (self.log_differs(), self.appears_offline());
        let (outbox, around, _) = self.outbox_parts();
        outbox.asked_to_renew_rights(&around, differs, offline);
    }

    /// Whether one this app is about to write is still needed: nothing has
    /// ended tokens since it was asked.
    pub(crate) fn renewal_is_due(&self) -> bool {
        let (differs, offline) = (self.log_differs(), self.appears_offline());
        self.outbox
            .renewal_is_due(&self.outbox_around(), differs, offline)
    }

    pub(crate) fn renewing_wakeup(&self) -> Option<u64> {
        self.outbox
            .renewing_wakeup(&self.outbox_around(), &self.out)
    }

    pub(crate) fn renewing_tick(&mut self) {
        let (differs, offline) = (self.log_differs(), self.appears_offline());
        let (outbox, around, out) = self.outbox_parts();
        match outbox.renewing_tick(&around, out, differs, offline) {
            Renewal::Nothing => {}
            Renewal::Submit => self.submit_next(),
        }
    }

    /// One not sent, or whose answer was lost, isn't kept for the next
    /// connection: the server asks again there if none landed.
    pub(crate) fn renewing_disconnected(&mut self) {
        self.outbox.renewing_disconnected(&mut self.out);
    }

    /// The entry was taken, or refused: the server asks again if it must.
    pub(crate) fn renewing_over(&mut self) {
        self.outbox.renewing_over();
    }

    /// Why this member may not send a text in `channel` now under its slow
    /// mode, if they may not.
    pub(crate) fn slowmode_refusal(&self, channel: Id) -> Option<String> {
        self.outbox.slowmode_refusal(&self.outbox_around(), channel)
    }

    /// Seconds this member must still wait to send text in `channel`
    /// under its slow mode at `now` (this device's clock, Unix seconds); 0
    /// when they may send. The engine's own time stands still while nothing is
    /// asked of it.
    pub fn slowmode_wait(&self, channel: Id, now: u64) -> u64 {
        self.outbox
            .slowmode_wait(&self.outbox_around(), channel, now)
    }

    /// Notes that slow mode lets this member write in `channel` in `wait`
    /// seconds, as the server just said: another of their devices may have
    /// written there, or this one's clock be wrong.
    pub(crate) fn held_by_slow_mode(&mut self, channel: Id, wait: u64) {
        let (outbox, around, _) = self.outbox_parts();
        outbox.held_by_slow_mode(&around, channel, wait);
    }

    /// Seconds until the wait verification level stops holding this
    /// member back; 0 when it doesn't hold them back.
    pub fn verification_wait(&self) -> u64 {
        self.outbox.verification_wait(&self.outbox_around())
    }

    /// When (Unix ms) the wait level stops holding this member back, so
    /// the view is shown again then; None when it doesn't hold them back.
    pub(crate) fn verification_wakeup(&self) -> Option<u64> {
        self.outbox.verification_wakeup(&self.outbox_around())
    }

    /// Notes a text of this identity's stored at `server_time`. One noted for
    /// later than now, before a clock was set back, gives way to any other.
    pub(crate) fn sent_at(&mut self, channel: Id, server_time: u64) {
        let (outbox, around, _) = self.outbox_parts();
        outbox.sent_at(&around, channel, server_time);
    }

    /// When this identity's last text in `channel` was stored, for tests.
    #[cfg(test)]
    pub(crate) fn last_sent_in(&self, channel: Id) -> Option<u64> {
        self.outbox.last_sent_in(channel)
    }
}

impl Engine {
    pub(crate) fn outbox_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::TokensOverdue(asked), _) => self.tokens_unanswered(asked),
            (
                Pending::Send {
                    channel,
                    slot,
                    hash,
                    paid,
                    repeat,
                    names_key,
                    send_id,
                    ..
                },
                Reply::MessageAccepted(a),
            ) => {
                let sealed = !paid.is_empty();
                let s = self.groups.slots.entry(slot).or_default();
                (s.busy, s.left, s.moving) = (false, 0, 0);
                if self.answered_before(channel, &send_id) {
                    self.sync_slot(slot);
                    return Ok(());
                }
                self.news();
                self.moved_on(slot);
                self.session
                    .server_clock_mut()
                    .heard(a.server_time, self.out.clock.now);
                if sealed
                    && let Some(Outgoing::Text(text)) =
                        self.outbox.queues.get(&channel).and_then(|q| q.front())
                {
                    let send_id = text.send_id;
                    self.sealed_accepted(&send_id);
                }
                // Slow mode counts what the server knows this member sent:
                // texts, which go signed in where it is on, and deletions.
                if self.outbox.queues.get(&channel).is_some_and(
                    |q| matches!(q.front(), Some(Outgoing::Text(t)) if t.deletes.is_empty() || !sealed),
                ) {
                    self.sent_at(channel, a.server_time);
                }
                let queue = self.outbox.queues.entry(channel).or_default();
                let sent = queue.pop_front();
                if let Some(Outgoing::Control(content)) = &sent {
                    self.said(channel, content, (a.id, a.server_time));
                }
                if let Some(id) = names_key {
                    self.told_names_key(slot, id);
                }
                // One named since that was sealed is still to be told.
                self.tell_in(slot);
                if let Some(Outgoing::Text(text)) = &sent {
                    self.done_with(channel, text);
                    self.wrote(channel, text);
                    for file in text.files() {
                        self.secret_done(&file.blob);
                    }
                    if !a.deleted.contains(&a.id) {
                        self.name_in_deletion(channel, text, a.id, sealed, !repeat);
                    }
                }
                let ch = self.messages.channels.entry(channel).or_default();
                if let Some(Outgoing::Pins(content)) = &sent
                    && ch.seen.insert(a.id)
                    && let Some(pb::content::Kind::Pins(list)) = &content.kind
                {
                    let me = self.keys.identity.public();
                    self.pins_seen(channel, a.id, me, list);
                }
                if let Some(Outgoing::Text(queued)) = &sent
                    && let Some(&(id, _)) = queued.deletes.first()
                {
                    let left = queued.deletes.iter().any(|(id, _)| !a.deleted.contains(id));
                    if left {
                        self.out.tell(Event::DeletionKept { channel, id });
                    }
                    let deletes = queued.deletes.clone();
                    self.forget_sent(channel, &deletes[0].1);
                    let me = self.identity();
                    for &(id, of) in deletes.iter().filter(|(id, _)| a.deleted.contains(id)) {
                        self.heard_deletion(channel, a.id, (id, of), &me);
                    }
                    self.own_deleted(channel, |id| deletes.iter().any(|(of, _)| *of == id));
                }
                if let Some(Outgoing::Text(queued)) = &sent
                    && queued.deletes.is_empty()
                    && self.messages.channels[&channel].seen.contains(&a.id)
                {
                    let reference = self.reference_of(queued);
                    self.out.tell(Event::Stored { channel, reference });
                }
                // Stored by an earlier try, whose answer didn't arrive, and
                // deleted since: never sent again, and shown no more.
                let deleted = a.deleted.contains(&a.id);
                if let Some(Outgoing::Text(queued)) = &sent
                    && !deleted
                {
                    self.note_sent(channel, a.id, queued);
                    if repeat {
                        self.was_there(channel, a.id, queued);
                    }
                }
                let ch = self.messages.channels.entry(channel).or_default();
                if let Some(Outgoing::Text(queued)) = sent
                    && !ch.seen.contains(&a.id)
                {
                    // Shown from here only where this try is what's
                    // stored: an earlier one has another envelope, and
                    // perhaps other uploads of the same files.
                    if !repeat || deleted {
                        ch.seen.insert(a.id);
                    }
                    if repeat && !deleted {
                        ch.late.insert(a.id);
                        self.ask_late(channel);
                    } else if let Some(shown) = rich::shown(&queued.content) {
                        let at = Sent {
                            channel,
                            id: a.id,
                            sender: self.keys.identity.public(),
                            device: self.keys.device.public(),
                            sent_at: self.out.clock.now,
                            server_time: a.server_time,
                            disappears_after: queued.stays(self.out.clock.now).unwrap_or(0),
                            nonce: queued.send_id.to_vec(),
                            hash,
                        };
                        let mut message = Message::new(at, shown, false);
                        message.server_knows = !sealed;
                        if matches!(message.kind, rich::Kind::Text) {
                            message.profile_key = self.session.profile_key().clone();
                            message.thread = queued.thread();
                            message.title = queued.title().to_owned();
                            if let Some(pb::content::Kind::Text(t)) = &queued.content.kind {
                                let me = self.identity();
                                message.webhook =
                                    self.webhook_shown(channel, &me, t, a.server_time);
                                message.webhook_gone =
                                    t.webhook.is_some() && message.webhook.is_none();
                                message.command.clone_from(&t.command);
                                message.first_sent_at = t.first_sent_at;
                            }
                        }
                        self.seen_from(&message.sender);
                        self.out.tell(Event::Message(Box::new(message)));
                    }
                    if deleted {
                        // Shown first, so the app's copy waiting to be sent
                        // goes with it.
                        self.out.tell(Event::MessageDeleted { channel, id: a.id });
                    }
                    if queued.relay.is_some() {
                        self.relayed_one();
                    }
                }
                self.sync_slot(slot);
            }
            (Pending::Tokens, Reply::SendTokens(t)) => self.tokens_came(t),
            (Pending::Upload { handle, .. }, Reply::UploadReady(u)) => {
                self.uploaded(&u.blob, u.attach_secret.clone());
                self.out.tell(Event::UploadReady {
                    handle,
                    blob: u.blob,
                    token: u.token,
                    attach_secret: u.attach_secret,
                });
            }
            (Pending::RemoveUpload, Reply::Ok(_)) => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn outbox_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            Pending::TokensOverdue(asked) => self.tokens_unanswered(asked),
            Pending::Upload { handle, sealed } => {
                if !sealed.is_some_and(|upload| self.sealed_upload_refused(*upload, code)) {
                    self.out.tell(Event::UploadRefused {
                        handle,
                        message: e.message,
                    });
                }
            }
            // The sweep deletes it either way.
            Pending::RemoveUpload => {}
            Pending::Tokens => self.tokens_refused(code),
            Pending::Send { channel, slot, .. } if self.slowed(&pending, &e) => {
                let s = self.groups.slots.entry(slot).or_default();
                (s.busy, s.left) = (false, 0);
                self.held_by_slow_mode(channel, e.slow_mode_seconds.into());
                let queue = self.outbox.queues.entry(channel).or_default();
                if let Some(Outgoing::Text(text)) = queue.pop_front() {
                    self.give_back_slowed(channel, &text, e.message);
                }
                self.sync_slot(slot);
            }
            Pending::Send {
                channel,
                slot,
                paid,
                repeat,
                send_id,
                ..
            } => {
                if self.answered_before(channel, &send_id) {
                    self.idle(slot);
                    return Ok(());
                }
                if let Some(content) = self.take_telling(channel) {
                    // Made anew for each try.
                    let moving = matches!(code, ErrorCode::SpaceMoving | ErrorCode::SpaceMoved);
                    let behind = matches!(code, ErrorCode::StaleEpoch | ErrorCode::GroupBehind);
                    self.unsaid(channel, &content, moving || behind);
                    self.groups.slots.entry(slot).or_default().busy = false;
                    match () {
                        () if behind => self.refused_as_behind(slot),
                        () if moving => self.offer_later(slot),
                        () => self.sync_slot(slot),
                    }
                    return Ok(());
                }
                // This try isn't stored; one before it may be.
                if let Some(Outgoing::Text(text)) = self
                    .outbox
                    .queues
                    .get_mut(&channel)
                    .and_then(|q| q.front_mut())
                {
                    text.tried = repeat;
                }
                // Tokens that went stale, or a message the server takes
                // only signed in: the text stays queued and goes again.
                let deletion = matches!(
                    self.outbox.queues.get(&channel).and_then(|q| q.front()),
                    Some(Outgoing::Text(t)) if !t.deletes.is_empty()
                );
                let again = !paid.is_empty()
                    && if deletion {
                        self.sealed_deletion_refused(channel, code)
                    } else {
                        self.sealed_refused(channel, &paid, code)
                    };
                let s = self.groups.slots.entry(slot).or_default();
                s.busy = false;
                if again || matches!(code, ErrorCode::StaleEpoch | ErrorCode::GroupBehind) {
                    // It would go again, but where to?
                    self.give_up_unreadable();
                }
                let front = self.outbox.queues.get(&channel).and_then(|q| q.front());
                let keys = matches!(front, Some(Outgoing::Control(_)));
                let refused = !again && code == ErrorCode::NotPermitted;
                let unlisted = !self.log_lists_this_device() && self.reads_texts(channel);
                let asks = refused && !unlisted && self.asks_the_log(channel, &send_id);
                let s = self.groups.slots.entry(slot).or_default();
                match code {
                    _ if again => {
                        s.again = true;
                        self.sync_slot(slot);
                    }
                    // The group moved or must follow the log first; the
                    // text stays queued and is sealed again.
                    ErrorCode::StaleEpoch | ErrorCode::GroupBehind => {
                        self.refused_as_behind(slot);
                    }
                    // Still on its way here.
                    ErrorCode::SpaceMoving => self.offer_later(slot),
                    // Somebody waits for these keys, or to be given them.
                    ErrorCode::Internal | ErrorCode::Unavailable if keys && s.left < KEYS_TRIES => {
                        s.left += 1;
                        s.turn_at = Some(self.out.clock.now_ms + MOVING_RETRY_MS);
                        self.idle(slot);
                    }
                    ErrorCode::SpaceMoved if s.left < LEFT_TRIES => {
                        s.left += 1;
                        self.offer_later(slot);
                    }
                    // Refused for this device alone, which the log doesn't
                    // list for now: it goes once the log does.
                    ErrorCode::NotPermitted if unlisted => {
                        self.idle(slot);
                        self.look_unlisted();
                    }
                    // The log may say why, and not have come yet: it decides
                    // whether the text waits or is given back.
                    ErrorCode::NotPermitted if asks => {
                        self.idle(slot);
                        self.fetch_entries();
                    }
                    _ => {
                        s.left = 0;
                        let queue = self.outbox.queues.entry(channel).or_default();
                        match queue.front() {
                            Some(Outgoing::Text(t))
                                if code == ErrorCode::NotFound && !t.deletes.is_empty() =>
                            {
                                if let Some(Outgoing::Text(text)) = queue.pop_front() {
                                    self.nothing_deleted(channel, &text);
                                }
                            }
                            Some(Outgoing::Text(_)) => {
                                if let Some(Outgoing::Text(text)) = queue.pop_front() {
                                    self.give_up_text(channel, &text, e.message);
                                    if e.files_missing
                                        && let Some(Event::Failed {
                                            unsent: Some(unsent),
                                            ..
                                        }) = self.out.last_event_mut()
                                    {
                                        unsent.files_missing = true;
                                    }
                                    if let Some(&(id, _)) = text.deletes.first()
                                        && refuses_for_good(code)
                                    {
                                        self.stays_undeleted(channel, id);
                                    }
                                    if text.relay.is_some() {
                                        self.relayed_one();
                                    }
                                }
                            }
                            Some(Outgoing::Pins(_)) => {
                                queue.pop_front();
                                self.fail(Some(channel), e.message);
                            }
                            // A refused keyring message is dropped, as
                            // before: the texts behind it still go.
                            Some(Outgoing::Control(content)) => {
                                let content = content.clone();
                                queue.pop_front();
                                self.unsaid(channel, &content, false);
                            }
                            Some(Outgoing::NamesKey) => {
                                queue.pop_front();
                                self.names_key_untold(slot);
                            }
                            None => {}
                        }
                        self.sync_slot(slot);
                    }
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
