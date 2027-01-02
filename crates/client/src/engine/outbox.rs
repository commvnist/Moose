//! The engine's part in the outbox: what it lends it, the order of what they
//! do together with other modules, what the app asks of it, and what the
//! server answers to the requests of sending, with its refusals.

use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::messages::filing::{Next, Refused};
use crate::out::{Clock, Out};
use crate::outbox::passes::Reads;
use crate::outbox::sealed::{NotServed, PinsPlan, ReportPass, Signing};
use crate::outbox::wallet::{CarriesNone, Waiting};
use crate::outbox::{Around, Outbox};
use crate::requests::by_pass;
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
        secrets: &keys.secrets,
        session,
        seen: Seen {
            layout,
            replay,
            me: keys.id(),
            device,
            now: clock.now,
        },
        clock,
    }
}

impl Engine {
    /// What the outbox is read by.
    pub(crate) fn outbox_around(&self) -> Around<'_> {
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
    /// and pass the answer's body to [`Engine::receive_sealed`], or call
    /// [`Engine::sealed_unposted`] when it couldn't be posted.
    pub fn take_sealed(&mut self) -> Vec<(u64, Vec<u8>)> {
        self.outbox.take_sealed()
    }

    /// The sealed request `id` couldn't be posted (no answer, or one that
    /// isn't a frame): it is tried again later, with the same tokens and
    /// send id, so the server stores it once.
    pub fn sealed_unposted(&mut self, id: u64, now_ms: u64) {
        self.set_time(now_ms);
        let Some((pending, request)) = self.out.requests.take_inflight_request(id) else {
            return;
        };
        self.outbox.pass_unanswered(id);
        if !self.taken_back_since(&pending) {
            self.outbox.sealed_unposted(&mut self.out, pending, request);
        }
        self.pump();
    }

    /// The server has no sealed path (`/v1/sealed` answered not found: an
    /// older server, or one rolled back to it), so request `id` stored
    /// nothing: it and every later text go signed in on this connection.
    pub fn sealed_not_served(&mut self, id: u64, now_ms: u64) {
        let taken = self.out.requests.inflight_request(id);
        let only_so = |request: &Request| {
            by_pass(request).is_some()
                || matches!(request, Request::OpenSet(_) | Request::SubmitReport(_))
        };
        if taken.is_some_and(|(_, request)| only_so(request)) {
            // There is no other way to ask or report: it may be there again later.
            return self.sealed_unposted(id, now_ms);
        }
        self.set_time(now_ms);
        let taken = self
            .out
            .requests
            .take_inflight_request(id)
            .map(|(pending, _)| pending);
        match self.outbox.sealed_not_served(taken) {
            NotServed::Nothing => {}
            NotServed::Pump => self.pump(),
            NotServed::SendAgain(slot) => {
                self.groups.step_over(slot);
                self.groups.sync_again(slot);
                self.sync_slot(slot);
                self.pump();
            }
        }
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

    /// How a text that takes `count` tokens goes out in `channel`, before it
    /// is sealed. `files`: it carries some, each uploaded sealed.
    pub(crate) fn text_plan(&mut self, channel: Id, files: bool, count: usize) -> TextPlan {
        let (outbox, around, out) = self.outbox_parts();
        outbox.text_plan(&around, out, channel, files, count)
    }

    /// A token that pays for waking people, of `class` for `channel`: none
    /// inside where it can't be had, and none at all while it is fetched.
    pub(crate) fn pay_to_wake(
        &mut self,
        channel: Id,
        class: moose_core::tokens::Class,
    ) -> Option<Option<pb::TokenPayment>> {
        let (outbox, around, out) = self.outbox_parts();
        outbox.pay_to_wake(&around, out, channel, class)
    }

    /// How a pin list that takes `count` tokens goes out in `channel`.
    pub(crate) fn pins_plan(&mut self, channel: Id, count: usize) -> PinsPlan {
        let (outbox, around, out) = self.outbox_parts();
        outbox.pins_plan(&around, out, channel, count)
    }

    /// Sends the oldest report that waits here, where there is what it takes.
    pub(crate) fn file_reports(&mut self) {
        while self.signed_in() && self.member() && self.file_report() {}
    }

    /// Whether the next report may be looked at.
    fn file_report(&mut self) -> bool {
        let channel = match self.messages.filings().next() {
            Next::Nothing => return false,
            Next::Again(request) => {
                self.messages.filings().sent(None);
                self.request(Pending::Report, Request::SubmitReport(*request));
                return false;
            }
            Next::Make(channel) => channel,
        };
        let (outbox, around, out) = self.outbox_parts();
        let pass = match outbox.report_pass(&around, out, channel) {
            ReportPass::With(pass) => pass,
            ReportPass::Later => {
                self.report_waits();
                return false;
            }
            ReportPass::Never(why) => {
                self.messages.filings().give_up();
                self.fail(Some(channel), why);
                return true;
            }
        };
        match self.make_report() {
            None => {
                self.report_waits();
                false
            }
            Some(Err(why)) => {
                self.messages.filings().give_up();
                self.fail(Some(channel), why);
                true
            }
            Some(Ok(mut made)) => {
                made.request.payment = self.outbox.pay(0, Class::Report, 1);
                made.request.pass = Some(*pass);
                let request = made.request.clone();
                self.messages.filings().sent(Some(made));
                self.request(Pending::Report, Request::SubmitReport(request));
                false
            }
        }
    }

    fn report_waits(&mut self) {
        if let Some(channel) = self.messages.filings().tell_waits() {
            self.out.tell(Event::ReportWaits { channel });
        }
    }

    /// The server refused the oldest report.
    pub(crate) fn report_refused(&mut self, e: pb::Error) {
        // Which of the two isn't good any more it doesn't say.
        if e.code() == ErrorCode::StaleToken {
            self.outbox.report_stale();
        }
        if let Some(Refused::GivenUp(channel)) = self.messages.filings().refused(e.code()) {
            self.fail(Some(channel), e.message);
        }
    }

    /// What a file of `channel` is asked for with now.
    pub fn read_pass(&mut self, channel: Id, now_ms: u64) -> ReadPass {
        self.set_time(now_ms);
        let (outbox, around, out) = self.outbox_parts();
        outbox.read_pass(&around, out, channel)
    }

    /// The passes of the channels whose messages are asked for next, in the
    /// community. What the log lets this device read no more is refused here,
    /// as the server would say nothing of why.
    pub(super) fn passes_to_read(&mut self) -> BTreeMap<Id, pb::TokenPayment> {
        let mut passes = BTreeMap::new();
        let mut closed = Vec::new();
        for channel in self.out.requests.channels_read(self.out.clock.now_ms) {
            let (outbox, around, out) = self.outbox_parts();
            match outbox.reads_with(&around, out, channel) {
                Reads::With(pass) => drop(passes.insert(channel, *pass)),
                Reads::Later => {}
                Reads::Never => closed.push(channel),
            }
        }
        for (pending, _) in self.out.requests.take_reads(&closed) {
            let e = pb::Error {
                code: ErrorCode::NotPermitted.into(),
                message: "You can't read this channel any more.".into(),
                ..Default::default()
            };
            // Each way of reading takes a refusal.
            let _ = self.failed(pending, e);
        }
        passes
    }

    pub(super) fn reads_by_pass(&self) -> bool {
        self.outbox.reads_by_pass(&self.outbox_around())
    }

    /// When the queue is next looked at, and with it what waits for a pass.
    pub(super) fn queue_wakeup(&self) -> Option<u64> {
        let around = self.outbox_around();
        let may_read = |channel| self.outbox.may_read_now(&around, channel);
        let (at, waits) = if self.reads_by_pass() {
            self.out.requests.wakeup(may_read)
        } else {
            self.out.requests.wakeup(|_| true)
        };
        let report = self.messages.report_waits_in();
        let waits = waits || report.is_some_and(|channel| !may_read(channel));
        let reads = waits.then(|| self.outbox.reads_wakeup(&around)).flatten();
        at.into_iter().chain(reads).min()
    }

    /// The server answered 401 to `pass`: it ended or is used up.
    pub fn read_pass_over(&mut self, pass: &[u8]) {
        self.outbox.read_pass_over(pass);
    }

    /// Announces the files waiting, each sealed where the wallet pays for it.
    pub(crate) fn start_uploads(&mut self) {
        let (outbox, around, out) = self.outbox_parts();
        outbox.start_uploads(&around, out);
    }

    /// Opens the release sets that wait, and announces their files, each as
    /// there are tokens for it.
    pub(crate) fn start_publishing(&mut self) {
        let (outbox, around, out) = self.outbox_parts();
        outbox.start_openings(&around, out);
        outbox.start_set_uploads(&around, out);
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
        self.tokens_ended(answer.ended);
        let (outbox, around, out) = self.outbox_parts();
        let came = outbox.tokens_came(&around, out, answer);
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
                for slot in self.groups.idle_slots() {
                    self.sync_slot(slot);
                }
            }
        }
    }

    /// The sealed deletion at the head of `channel`'s queue was refused
    /// with `code`: whether it goes again, paid for in the next way.
    pub(crate) fn sealed_deletion_refused(&mut self, channel: Id, code: ErrorCode) -> bool {
        let (outbox, around, _) = self.outbox_parts();
        outbox.sealed_deletion_refused(&around, channel, code)
    }

    /// The server went back to an older state, and its tokens of before ended.
    /// Members may name the token key of before for a while.
    pub(crate) fn sealing_moved(&mut self) {
        let CarriesNone = self.outbox.sealing_moved();
        self.device.carry_no_token_key();
    }

    /// The server ended the tokens of before, and says so by `number`; 0
    /// where it has none.
    pub(crate) fn tokens_ended(&mut self, number: u64) {
        if number == 0 {
            return;
        }
        let (outbox, around, out) = self.outbox_parts();
        // Not `number` itself: an answer from before the newest rise may come
        // after the word of it.
        let held = outbox.tokens_ended(&around, out, number);
        self.device.carry_tokens_ended(held);
    }

    /// Another member's message, stored at `stored`, names the number they
    /// were told.
    pub(crate) fn tokens_ended_heard(&mut self, number: Option<u64>, stored: u64) {
        let (outbox, around, out) = self.outbox_parts();
        outbox.tokens_ended_heard(&around, out, number, stored);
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

    /// Gives back a text for `channel` that slow mode refused. A message
    /// keeps its files.
    pub(crate) fn give_back_slowed(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        let (outbox, around, out) = self.outbox_parts();
        outbox.give_back_slowed(&around, out, channel, text, why);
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
}

impl Engine {
    /// Whether the server keeps who sent this member's messages in
    /// `channel`: in a conversation, and a bot's anywhere.
    fn server_keeps_sender(&self) -> bool {
        let me = self.identity();
        self.community().is_none_or(|c| {
            c.is_conversation() || c.members.get(&me).is_some_and(|m| m.bot.is_some())
        })
    }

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
                self.groups.send_went(slot);
                if self.outbox.answered_before(channel, &send_id) {
                    self.sync_slot(slot);
                    return Ok(());
                }
                self.news();
                self.groups.moved_on(slot, self.out.clock.now_ms);
                self.session
                    .server_clock_mut()
                    .heard(a.server_time, self.out.clock.now);
                if sealed {
                    self.outbox.sealed_accepted(&send_id);
                }
                // Slow mode counts texts, not what takes one back.
                if matches!(
                    self.outbox.front(channel),
                    Some(Outgoing::Text(t)) if t.deletes.is_empty()
                ) {
                    self.sent_at(channel, a.server_time);
                }
                let sent = self.outbox.pop(channel);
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
                    self.outbox.set_done(&text.set);
                    for file in text.files() {
                        self.outbox.secret_done(&file.blob);
                    }
                    if !a.deleted.contains(&a.id) {
                        self.wake_for(channel, text, a.server_time, sealed);
                        let me = self.keys.id();
                        self.outbox.name_in_deletion(
                            &mut self.out,
                            &me,
                            channel,
                            text,
                            a.id,
                            sealed,
                            !repeat,
                        );
                    }
                }
                self.messages.know(channel);
                if !sealed && matches!(&sent, Some(Outgoing::Text(t)) if t.deletes.is_empty()) {
                    self.outbox.answered_who(channel);
                }
                if let Some(Outgoing::Pins(content, _)) = &sent
                    && self.messages.see(channel, a.id)
                    && let Some(pb::content::Kind::Pins(list)) = &content.kind
                {
                    let me = self.keys.id();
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
                }
                if let Some(Outgoing::Text(queued)) = &sent
                    && queued.deletes.is_empty()
                    && self.messages.has_seen(channel, a.id)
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
                    self.messages.note_sent(channel, a.id, queued.send_id);
                }
                let mut ch = self.messages.reading(channel);
                if let Some(Outgoing::Text(queued)) = sent
                    && !ch.seen(a.id)
                {
                    // Shown from here only where this try is what's
                    // stored: an earlier one has another envelope, and
                    // perhaps other uploads of the same files.
                    if !repeat || deleted {
                        ch.see(a.id);
                    }
                    if repeat && !deleted {
                        ch.read_late(a.id);
                        self.messages.ask_late(channel, &mut self.out);
                    } else if let Some(shown) = rich::shown(&queued.content) {
                        let at = Sent {
                            channel,
                            id: a.id,
                            sender: self.keys.id(),
                            device: self.keys.device.public(),
                            sent_at: self.out.clock.now,
                            server_time: a.server_time,
                            disappears_after: queued.lasting.after,
                            nonce: queued.send_id.to_vec(),
                            secret: queued.secret,
                            hash,
                        };
                        let mut message = Message::new(at, shown, false);
                        message.server_knows = !sealed && self.server_keeps_sender();
                        let me = self.identity();
                        message.by_moderator = self.is_moderator(channel, &me);
                        if matches!(message.kind, rich::Kind::Text) {
                            message.profile_key = self.session.profile_key().clone();
                            message.thread = queued.thread();
                            message.title = queued.title().to_owned();
                            if let Some(pb::content::Kind::Text(t)) = &queued.content.kind {
                                message.command.clone_from(&t.command);
                            }
                        }
                        self.out.tell(Event::Message(Box::new(message)));
                    }
                    if deleted {
                        // Shown first, so the app's copy waiting to be sent
                        // goes with it.
                        self.out.tell(Event::MessageDeleted { channel, id: a.id });
                    }
                }
                self.sync_slot(slot);
            }
            (Pending::Tokens, Reply::SendTokens(t)) => self.tokens_came(t),
            (Pending::Upload { handle, .. }, Reply::UploadReady(u)) => {
                self.outbox.uploaded(&u.blob, u.attach_secret.clone());
                self.out.tell(Event::UploadReady {
                    handle,
                    blob: u.blob,
                    token: u.token,
                    attach_secret: u.attach_secret,
                });
            }
            (Pending::RemoveUpload, Reply::Ok(_)) => {}
            (Pending::OpenSet { opening }, Reply::SetOpened(s)) => {
                let room = s.room.min(MAX_RELEASE_FILES);
                self.outbox.set_opened(&mut self.out, &opening, room);
            }
            (Pending::Sets { channel, own }, Reply::Sets(s)) if own.is_empty() => {
                let own = Outbox::own_sets(&self.keys.secrets, &s.sets);
                if own.is_empty() {
                    let sets = Vec::new();
                    self.out.tell(Event::SetsRead { channel, sets });
                } else {
                    self.ask_sets(channel, own);
                }
            }
            (Pending::Sets { channel, own }, Reply::Sets(s)) => {
                let mut sets = self.outbox.sets_told(&own, s.sets);
                // No more than an app would show, whatever a server sends.
                sets.truncate(MAX_UNFINISHED_SETS);
                for set in &mut sets {
                    // The files and the list of them.
                    set.files.truncate(MAX_RELEASE_FILES as usize + 1);
                }
                self.out.tell(Event::SetsRead { channel, sets });
            }
            (Pending::DropSet { set }, Reply::Ok(_)) => self.out.tell(Event::SetDropped { set }),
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
                if !sealed.is_some_and(|upload| self.outbox.sealed_upload_refused(*upload, code)) {
                    self.out.tell(Event::UploadRefused {
                        handle,
                        message: e.message,
                    });
                }
            }
            // The sweep deletes it either way.
            Pending::RemoveUpload => {}
            Pending::OpenSet { opening } => self.outbox.set_refused(&mut self.out, *opening, e),
            Pending::Sets { channel, .. } => {
                self.fail(Some(channel), e.message);
                self.out.tell(Event::SetsRead {
                    channel,
                    sets: Vec::new(),
                });
            }
            // One already gone is what was asked for.
            Pending::DropSet { set } => {
                if code != ErrorCode::NotFound {
                    self.fail(None, e.message);
                }
                self.out.tell(Event::SetDropped { set });
            }
            Pending::Tokens => self.tokens_refused(code),
            Pending::Send { channel, slot, .. } if self.outbox.slowed(&pending, &e) => {
                self.groups.send_slowed(slot);
                self.held_by_slow_mode(channel, e.slow_mode_seconds.into());
                if let Some(Outgoing::Text(text)) = self.outbox.pop(channel) {
                    self.give_back_slowed(channel, &text, e.message);
                }
                self.sync_slot(slot);
            }
            Pending::Send {
                channel,
                slot,
                repeat,
                ..
            } if self.outbox.over_allowance(&pending, &e) => {
                self.groups.send_slowed(slot);
                // This try isn't stored; one before it may be.
                if let Some(text) = self.outbox.front_text_mut(channel) {
                    text.tried = repeat;
                }
                let now = self.out.clock.now_ms;
                if self
                    .outbox
                    .hold_texts(channel, now, now + u64::from(e.wait_ms))
                {
                    self.fail(Some(channel), e.message);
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
                if self.outbox.answered_before(channel, &send_id) {
                    self.idle(slot);
                    return Ok(());
                }
                if let Some(content) = self.outbox.take_telling(channel) {
                    // Made anew for each try.
                    let behind = matches!(code, ErrorCode::StaleEpoch | ErrorCode::GroupBehind);
                    self.unsaid(channel, &content, behind);
                    self.groups.step_over(slot);
                    if behind {
                        self.refused_as_behind(slot);
                    } else {
                        self.sync_slot(slot);
                    }
                    return Ok(());
                }
                // This try isn't stored; one before it may be.
                if let Some(text) = self.outbox.front_text_mut(channel) {
                    text.tried = repeat;
                }
                // Tokens that went stale, or a message the server takes
                // only signed in: the text stays queued and goes again.
                let deletion = matches!(
                    self.outbox.front(channel),
                    Some(Outgoing::Text(t)) if !t.deletes.is_empty()
                );
                let pins = matches!(self.outbox.front(channel), Some(Outgoing::Pins(..)));
                let again = !paid.is_empty()
                    && !(pins && code == ErrorCode::SendSignedIn)
                    && if deletion {
                        self.sealed_deletion_refused(channel, code)
                    } else {
                        self.outbox.sealed_refused(channel, &paid, code)
                    };
                self.groups.step_over(slot);
                if again || matches!(code, ErrorCode::StaleEpoch | ErrorCode::GroupBehind) {
                    // It would go again, but where to?
                    self.give_up_unreadable();
                }
                let front = self.outbox.front(channel);
                let keys = matches!(front, Some(Outgoing::Control(_)));
                let refused = !again && code == ErrorCode::NotPermitted;
                let unlisted = !self.log_lists_this_device() && self.reads_texts(channel);
                let asks = refused && !unlisted && self.asks_the_log(channel, &send_id);
                let now = self.out.clock.now_ms;
                match code {
                    _ if again => {
                        // The log may have slow mode there, which explains
                        // it. Otherwise the text waits for the person.
                        if code == ErrorCode::SendSignedIn && !deletion {
                            self.fetch_entries();
                        }
                        self.groups.sync_again(slot);
                        self.sync_slot(slot);
                    }
                    // The group moved or must follow the log first; the
                    // text stays queued and is sealed again.
                    ErrorCode::StaleEpoch | ErrorCode::GroupBehind => {
                        self.refused_as_behind(slot);
                    }
                    // Somebody waits for these keys, or to be given them.
                    ErrorCode::Internal | ErrorCode::Unavailable
                        if keys && self.groups.tries_keys_again(slot, now) =>
                    {
                        self.idle(slot);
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
                        self.groups.left_told(slot);
                        match self.outbox.front(channel) {
                            Some(Outgoing::Text(t))
                                if code == ErrorCode::NotFound && !t.deletes.is_empty() =>
                            {
                                if let Some(Outgoing::Text(text)) = self.outbox.pop(channel) {
                                    self.nothing_deleted(channel, &text);
                                }
                            }
                            Some(Outgoing::Text(_)) => {
                                if let Some(Outgoing::Text(text)) = self.outbox.pop(channel) {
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
                                }
                            }
                            Some(Outgoing::Pins(..)) => {
                                self.outbox.pop(channel);
                                self.fail(Some(channel), e.message);
                            }
                            // A refused keyring message is dropped, as
                            // before: the texts behind it still go.
                            Some(Outgoing::Control(content)) => {
                                let content = content.clone();
                                self.outbox.pop(channel);
                                self.unsaid(channel, &content, false);
                            }
                            Some(Outgoing::NamesKey) => {
                                self.outbox.pop(channel);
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
