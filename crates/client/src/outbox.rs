//! The outbox: what this device has yet to send, sealed sending, slow mode
//! and token renewal.
//!
//! Sealed sending keeps the wallet of anonymous tokens, when it is filled and
//! which texts go sealed ([`sealed`]); token renewal writes the entry that
//! ends tokens ([`renewing`]); slow mode counts what this device saw sent and
//! what the server holds it back for; and verification pacing says when the
//! wait level lets this member write.
//!
//! The token wallet and what is in flight, the renewal it asked for, and the
//! slow-mode records are private here. The engine reaches them through its
//! own methods, and the outbox logic reads and changes engine state through
//! [`host::OutboxHost`] (which gives the inputs it reads and the effects it
//! asks for) and [`host::OutboxView`] where it only reads. The `impl Engine`
//! wrappers in this file still have full access to the engine's fields.

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

use moose_core::community::{Id, MAX_SLOWMODE_SECONDS, VERIFICATION_WAIT_SECONDS, Verification};
use moose_core::wait;
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

use crate::{Engine, Outgoing, Queued};
use host::{OutboxHost, OutboxView};
use sealed::{DeletionPlan, Pay, Signing, TextPlan, Upload};

mod host;
pub(crate) mod renewing;
mod replies;
pub(crate) mod sealed;

/// One engine's outbox: what waits to be sent in each channel, sealed
/// sending, token renewal, and slow mode.
#[derive(Default)]
pub(crate) struct Outbox {
    /// Texts and keyring messages waiting to be sealed and sent, oldest
    /// first, by channel.
    pub(crate) queues: BTreeMap<Id, VecDeque<Outgoing>>,
    /// Sealed sending: tokens and requests posted with no session.
    sealing: sealed::Sealing,
    /// The entry this app is to write that ends tokens ([`renewing`]).
    renewing: Option<renewing::Renewing>,
    /// When this identity's last text in each channel was stored, Unix
    /// seconds, by what this device saw.
    last_sent: BTreeMap<Id, u64>,
    /// Where the server's slow mode holds this identity back for longer than
    /// the log here says: since when and until when, by the server's clock, and
    /// as of which entry. The next one may say it too.
    held: BTreeMap<Id, (Range<u64>, u64)>,
}

impl Outbox {
    #[cfg(test)]
    pub(crate) fn queue(&self, channel: Id) -> &VecDeque<Outgoing> {
        static EMPTY: std::sync::LazyLock<VecDeque<Outgoing>> =
            std::sync::LazyLock::new(VecDeque::new);
        self.queues.get(&channel).unwrap_or(&EMPTY)
    }

    #[cfg(test)]
    pub(crate) fn queue_mut(&mut self, channel: Id) -> &mut VecDeque<Outgoing> {
        self.queues.entry(channel).or_default()
    }

    /// Built anew, it is used as `before` was: what the app set of sealed
    /// sending goes on.
    pub(crate) fn goes_on_as(&mut self, before: &mut Self) {
        self.sealing = std::mem::take(&mut before.sealing);
    }

    /// What slow mode may still count at `now`, by the server's clock.
    pub(crate) fn save(&self, state: &mut pb::ClientState, now: u64) {
        state.last_sent = self
            .last_sent
            .iter()
            .filter(|&(_, at)| at.saturating_add(MAX_SLOWMODE_SECONDS.into()) > now)
            .map(|(&channel, &at)| pb::LastSent { channel, at })
            .collect();
    }

    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        let last_sent = state.last_sent.iter().map(|l| (l.channel, l.at)).collect();
        let mut queues = BTreeMap::new();
        for g in &state.groups {
            if g.queued.is_empty() {
                continue;
            }
            let queue = g
                .queued
                .iter()
                .map(|q| {
                    let send_id = q
                        .send_id
                        .clone()
                        .try_into()
                        .unwrap_or_else(|_| moose_core::keys::random_bytes());
                    Outgoing::Text(Queued::restored(q.clone(), send_id))
                })
                .collect();
            queues.insert(g.channel, queue);
        }
        Self {
            queues,
            last_sent,
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn last_sent_in(&self, channel: Id) -> Option<u64> {
        self.last_sent.get(&channel).copied()
    }

    /// Whether `edit` edits a message whose deletion waits to be sent.
    pub(crate) fn deletion_waits(&self, channel: Id, edit: &Queued) -> bool {
        let Some(named) = edit.edits() else {
            return false;
        };
        self.queues.get(&channel).is_some_and(|q| {
            q.iter()
                .any(|o| matches!(o, Outgoing::Text(t) if t.deletes.first() == Some(&named)))
        })
    }

    /// Whether `text`, queued in `channel`, is an edit of a message deleted
    /// since.
    pub(crate) fn says_nothing(&self, channel: Id, text: &Queued) -> bool {
        text.content.kind.is_none() || self.deletion_waits(channel, text)
    }

    /// Why this member may not send a text in `channel` now under its slow
    /// mode, if they may not.
    fn slowmode_refusal(&self, view: &OutboxView<'_>, channel: Id) -> Option<String> {
        let wait = self.slowmode_wait(view, channel, view.now());
        (wait > 0).then(|| {
            format!(
                "Slow mode is on here. You can send again {}.",
                wait::after(wait)
            )
        })
    }

    /// Seconds this member must still wait to send text in `channel`
    /// under its slow mode at `now` (this device's clock, Unix seconds); 0
    /// when they may send. The engine's own time stands still while nothing is
    /// asked of it.
    fn slowmode_wait(&self, view: &OutboxView<'_>, channel: Id, now: u64) -> u64 {
        let now = view.server_clock_at(now);
        let held = self.held.get(&channel);
        // Before it began, a clock was set back since: it says nothing more.
        let held = held.filter(|(at, as_of)| at.contains(&now) && *as_of == view.log_head());
        let held = held.map_or(0, |(at, _)| at.end - now);
        held.max(self.slowmode_here(view, channel, now))
    }

    /// The same by the log and what this device saw alone, `now` being the
    /// server's time.
    fn slowmode_here(&self, view: &OutboxView<'_>, channel: Id, now: u64) -> u64 {
        let last = self.last_sent.get(&channel);
        view.community().zip(last).map_or(0, |(c, &last)| {
            c.slowmode_wait(&view.identity(), channel, last, now)
        })
    }

    /// Notes that slow mode lets this member write in `channel` in `wait`
    /// seconds, as the server just said: another of their devices may have
    /// written there, or this one's clock be wrong.
    fn held_by_slow_mode(&mut self, host: &mut OutboxHost<'_>, channel: Id, wait: u64) {
        // It may count more than the log here says yet, but never more than a
        // channel can be set to.
        let wait = wait.min(MAX_SLOWMODE_SECONDS.into());
        let now = host.server_now();
        let interval = host
            .community()
            .and_then(|c| c.channels.get(&channel))
            .map_or(0, |c| u64::from(c.slowmode_seconds));
        if wait <= interval {
            self.sent_at(host, channel, now.saturating_add(wait) - interval.min(now));
        }
        if self.slowmode_here(&host.view(), channel, now) < wait {
            let until = now.saturating_add(wait);
            let held = (now..until, host.log_head());
            self.held.insert(channel, held);
        }
    }

    /// Seconds until the wait verification level stops holding this
    /// member back; 0 when it doesn't hold them back.
    fn verification_wait(&self, view: &OutboxView<'_>) -> u64 {
        let Some(c) = view.community() else { return 0 };
        let me = view.identity();
        if c.verification != Verification::Wait || !c.is_unverified(&me, view.now()) {
            return 0;
        }
        c.members.get(&me).map_or(0, |m| {
            m.joined_at
                .saturating_add(VERIFICATION_WAIT_SECONDS)
                .saturating_sub(view.now())
        })
    }

    /// When (Unix ms) the wait level stops holding this member back, so
    /// the view is shown again then; None when it doesn't hold them back.
    fn verification_wakeup(&self, view: &OutboxView<'_>) -> Option<u64> {
        let wait = self.verification_wait(view);
        (wait > 0).then(|| (view.now() + wait) * 1000)
    }

    /// Notes a text of this identity's stored at `server_time`. One noted for
    /// later than now, before a clock was set back, gives way to any other.
    fn sent_at(&mut self, host: &mut OutboxHost<'_>, channel: Id, server_time: u64) {
        let now = host.server_now();
        let last = self.last_sent.entry(channel).or_default();
        if *last > now {
            *last = 0;
        }
        *last = (*last).max(server_time);
    }
}

impl Engine {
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
        self.with_outbox(|outbox, host| outbox.asked_to_renew_rights(&host.view()));
    }

    /// Whether one this app is about to write is still needed: nothing has
    /// ended tokens since it was asked.
    pub(crate) fn renewal_is_due(&self) -> bool {
        self.outbox.renewal_is_due(&OutboxView::new(self))
    }

    pub(crate) fn renewing_wakeup(&self) -> Option<u64> {
        self.outbox.renewing_wakeup(&OutboxView::new(self))
    }

    pub(crate) fn renewing_tick(&mut self) {
        let queued = self.with_outbox(|outbox, host| outbox.renewing_tick(host));
        if queued {
            self.submit_next();
        }
    }

    /// One not sent, or whose answer was lost, isn't kept for the next
    /// connection: the server asks again there if none landed.
    pub(crate) fn renewing_disconnected(&mut self) {
        self.with_outbox(|outbox, host| outbox.renewing_disconnected(host));
    }

    /// The entry was taken, or refused: the server asks again if it must.
    pub(crate) fn renewing_over(&mut self) {
        self.outbox.renewing_over();
    }

    /// Why this member may not send a text in `channel` now under its slow
    /// mode, if they may not.
    pub(crate) fn slowmode_refusal(&self, channel: Id) -> Option<String> {
        self.outbox
            .slowmode_refusal(&OutboxView::new(self), channel)
    }

    /// Seconds this member must still wait to send text in `channel`
    /// under its slow mode at `now` (this device's clock, Unix seconds); 0
    /// when they may send. The engine's own time stands still while nothing is
    /// asked of it.
    pub fn slowmode_wait(&self, channel: Id, now: u64) -> u64 {
        self.outbox
            .slowmode_wait(&OutboxView::new(self), channel, now)
    }

    /// Notes that slow mode lets this member write in `channel` in `wait`
    /// seconds, as the server just said: another of their devices may have
    /// written there, or this one's clock be wrong.
    pub(crate) fn held_by_slow_mode(&mut self, channel: Id, wait: u64) {
        self.with_outbox(|outbox, host| outbox.held_by_slow_mode(host, channel, wait));
    }

    /// Seconds until the wait verification level stops holding this
    /// member back; 0 when it doesn't hold them back.
    pub fn verification_wait(&self) -> u64 {
        self.outbox.verification_wait(&OutboxView::new(self))
    }

    /// When (Unix ms) the wait level stops holding this member back, so
    /// the view is shown again then; None when it doesn't hold them back.
    pub(crate) fn verification_wakeup(&self) -> Option<u64> {
        self.outbox.verification_wakeup(&OutboxView::new(self))
    }

    /// Notes a text of this identity's stored at `server_time`. One noted for
    /// later than now, before a clock was set back, gives way to any other.
    pub(crate) fn sent_at(&mut self, channel: Id, server_time: u64) {
        self.with_outbox(|outbox, host| outbox.sent_at(host, channel, server_time));
    }

    /// When this identity's last text in `channel` was stored, for tests.
    #[cfg(test)]
    pub(crate) fn last_sent_in(&self, channel: Id) -> Option<u64> {
        self.outbox.last_sent_in(channel)
    }
}

#[cfg(test)]
mod tests {
    use crate::names::names_keys::Read;

    #[test]
    fn a_wait_the_server_says_counts_whether_the_log_says_more_or_less() {
        let mut r = Read::joined();
        let ch = r.channel;
        let community = r.e.community_mut().as_mut().unwrap();
        community.channels.get_mut(&ch).unwrap().slowmode_seconds = 600;
        let now = r.e.now();

        // Less than a whole wait: the text it counts from was sent before.
        r.e.held_by_slow_mode(ch, 100);
        assert_eq!(r.e.slowmode_wait(ch, now), 100);
        assert_eq!(r.e.last_sent_in(ch), Some(now - 500));

        // More than the log says: held for as long, until the log moves on.
        r.e.held_by_slow_mode(ch, 900);
        assert_eq!(r.e.slowmode_wait(ch, now), 900);
        assert_eq!(r.e.last_sent_in(ch), Some(now - 500));
        let by = r.owner_key();
        r.write(&by, crate::names::names_keys::channel("more"), None);
        assert_eq!(r.e.slowmode_wait(ch, now), 100);
    }
}
