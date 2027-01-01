//! The engine's part in the outbox: what it lends it, the order of what they
//! do together with other modules, and what the app asks of it.

use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::out::{Clock, Out};
use crate::outbox::host::{OutboxHost, OutboxView};
use crate::outbox::renewing::Renewal;
use crate::outbox::sealed::{Signing, Upload};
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

    // Outbox callbacks can enqueue requests and events. OutboxHost swaps no
    // state back and never enters Outbox, so a callback cannot re-enter it;
    // still never call this while Outbox is already borrowed.
    fn with_outbox<T>(&mut self, f: impl FnOnce(&mut Outbox, &mut OutboxHost<'_>) -> T) -> T {
        let mut outbox = std::mem::take(&mut self.outbox);
        // The queues stay in the engine, which the host's calls read and add to.
        self.outbox.queues = std::mem::take(&mut outbox.queues);
        let result = f(&mut outbox, &mut OutboxHost::new(self));
        outbox.queues = std::mem::take(&mut self.outbox.queues);
        self.outbox = outbox;
        result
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
        let pump = self.with_outbox(|outbox, host| outbox.sealed_unposted(host, id, now_ms));
        if pump {
            self.pump();
        }
    }

    /// The server has no sealed path (`/v1/sealed` answered not found: an
    /// older server, or one rolled back to it), so request `id` stored
    /// nothing: it and every later text go signed in on this connection.
    pub fn sealed_not_served(&mut self, id: u64, now_ms: u64) {
        let pump = self.with_outbox(|outbox, host| outbox.sealed_not_served(host, id, now_ms));
        if pump {
            self.pump();
        }
    }

    /// Whether texts in `channel` may go sealed now, tokens aside.
    #[cfg(test)]
    pub(crate) fn seals_in(&self, channel: Id) -> bool {
        self.outbox.seals_in(&OutboxView::new(self), channel)
    }

    /// Whether a deletion in `channel` may go sealed now, tokens aside:
    /// wherever a text may, and in slow mode.
    pub fn seals_deletions(&self, channel: Id) -> bool {
        self.outbox.seals_deletions(&OutboxView::new(self), channel)
    }

    /// How the deletion `text` goes out of `channel` now, passing over what
    /// was refused or can't be paid for.
    pub(crate) fn deletion_plan(
        &mut self,
        channel: Id,
        pay: &mut Pay,
        signing: Signing,
    ) -> DeletionPlan {
        self.with_outbox(|outbox, host| outbox.deletion_plan(host, channel, pay, signing))
    }

    /// How long `content` is once it is sealed, or a little longer, never less:
    /// a text that takes more tokens than it asked for would go signed in.
    pub(crate) fn sealed_bytes(&self, content: &pb::Content) -> usize {
        self.outbox.sealed_bytes(&OutboxView::new(self), content)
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
        self.with_outbox(|outbox, host| outbox.text_plan(host, channel, files, wake, bytes))
    }

    /// Announces the files waiting, each sealed where the wallet pays for it.
    pub(crate) fn start_uploads(&mut self) {
        self.with_outbox(|outbox, host| outbox.start_uploads(host));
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
        self.with_outbox(|outbox, host| outbox.sealing_tick(host));
    }

    /// The server answered what it was asked after the tokens asked for at
    /// `asked_ms`: if those still haven't come they aren't waited for, and
    /// count for nothing when they do. Texts in every channel go signed in
    /// until a later fetch brings some.
    pub(crate) fn tokens_unanswered(&mut self, asked_ms: u64) {
        self.with_outbox(|outbox, host| outbox.tokens_unanswered(host, asked_ms));
    }

    /// When [`Engine::sealing_tick`] next has work, Unix ms. One fetch is
    /// made at a time: the answer to it goes on with the next.
    pub(crate) fn sealing_wakeup(&self) -> Option<u64> {
        self.outbox.sealing_wakeup(&OutboxView::new(self))
    }

    /// The tokens asked for came. Only those for this device's own hour
    /// and for rights as new as its log's are taken: a server could
    /// otherwise give one member tokens of another hour than everyone else,
    /// and know their texts by it.
    pub(crate) fn tokens_came(&mut self, answer: pb::SendTokens) {
        self.with_outbox(|outbox, host| outbox.tokens_came(host, answer));
    }

    /// The server refused a token fetch: one that predates sealed sending
    /// is not asked again on this connection; otherwise texts go signed in
    /// until the next fetch.
    pub(crate) fn tokens_refused(&mut self, code: ErrorCode) {
        self.with_outbox(|outbox, host| outbox.tokens_refused(host, code));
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
        self.with_outbox(|outbox, host| outbox.sealed_deletion_refused(host, channel, code))
    }

    /// A message another member sealed named `key` as its server's token
    /// key: told once when it differs from the one this device was given.
    pub(crate) fn token_key_heard(&mut self, key: Option<[u8; 32]>) {
        self.with_outbox(|outbox, host| outbox.token_key_heard(host, key));
    }

    /// Routes a request to the sealed outbox if it is one; gives it back
    /// otherwise.
    pub(crate) fn route_sealed(&mut self, id: u64, request: &Request) -> bool {
        self.with_outbox(|outbox, host| outbox.route_sealed(host, id, request))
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
        self.with_outbox(|outbox, host| outbox.sealing_moved(host));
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
