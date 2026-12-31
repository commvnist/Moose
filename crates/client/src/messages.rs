//! The messages side of the engine: moderation before and after sending,
//! edits and reactions a person makes on several devices, how long a message
//! stays and when a request is dated, what a message carries beyond its text,
//! and mentions.
//!
//! The moderation state and the timer values are private here, and [`rich`]
//! and [`mentions`] are the public paths they always were. What those rules
//! read and change in the engine's own fields is reached only through
//! [`host::MessagesHost`], which gives the inputs the logic reads and the
//! effects it asks for, and [`host::MessagesView`] where it only reads. The
//! engine keeps thin wrappers for the calls it still makes itself.

use moose_core::keys::PublicKey;
use moose_e2ee::encryption::Opened;
use moose_proto::v1 as pb;

use crate::{Engine, Id, Queued};
use host::{MessagesHost, MessagesView};
use moderation::{Filing, Moderation};

mod host;
pub mod mentions;
pub mod moderation;
pub(crate) mod own_changes;
pub mod rich;
pub mod timer;

/// The messages work that spans several of the engine's states: what this
/// device sent and what came back of it.
pub(crate) struct Messages;

impl Engine {
    // Moderation callbacks can enqueue requests and events. They do not pump
    // or dispatch them, so they cannot enter Moderation while it is borrowed
    // here; the app-facing calls that pump do so after it is put back.
    fn with_moderation<T>(
        &mut self,
        f: impl FnOnce(&mut Moderation, &mut MessagesHost<'_>) -> T,
    ) -> T {
        let mut moderation = std::mem::take(&mut self.moderation);
        let result = f(&mut moderation, &mut MessagesHost::new(self));
        self.moderation = moderation;
        result
    }

    /// Why this member may not send a text in `channel` now under its slow
    /// mode, if they may not.
    pub(crate) fn slowmode_refusal(&self, channel: Id) -> Option<String> {
        self.moderation
            .slowmode_refusal(&MessagesView::new(self), channel)
    }

    /// Why `text` may not be sent in `channel` under the automod rules
    /// now, if it may not. Checked again before a queued text is sealed,
    /// since a rule may have come meanwhile; slow mode is not, because a
    /// text resent after a lost answer may already be stored, and the
    /// server takes that one again by its send id before judging slow mode.
    pub(crate) fn automod_refusal(&self, channel: Id, text: &str) -> Option<String> {
        self.moderation
            .automod_refusal(&MessagesView::new(self), channel, text)
    }

    /// Seconds this member must still wait to send text in `channel`
    /// under its slow mode at `now` (this device's clock, Unix seconds); 0
    /// when they may send. The engine's own time stands still while nothing is
    /// asked of it.
    pub fn slowmode_wait(&self, channel: Id, now: u64) -> u64 {
        self.moderation
            .slowmode_wait(&MessagesView::new(self), channel, now)
    }

    /// Notes that slow mode lets this member write in `channel` in `wait`
    /// seconds, as the server just said: another of their devices may have
    /// written there, or this one's clock be wrong.
    pub(crate) fn held_by_slow_mode(&mut self, channel: Id, wait: u64) {
        self.with_moderation(|moderation, host| {
            moderation.held_by_slow_mode(host, channel, wait);
        });
    }

    /// Seconds until the wait verification level stops holding this
    /// member back; 0 when it doesn't hold them back.
    pub fn verification_wait(&self) -> u64 {
        self.moderation.verification_wait(&MessagesView::new(self))
    }

    /// When (Unix ms) the wait level stops holding this member back, so
    /// the view is shown again then; None when it doesn't hold them back.
    pub(crate) fn verification_wakeup(&self) -> Option<u64> {
        self.moderation
            .verification_wakeup(&MessagesView::new(self))
    }

    /// Notes a text of this identity's stored at `server_time`. One noted for
    /// later than now, before a clock was set back, gives way to any other.
    pub(crate) fn sent_at(&mut self, channel: Id, server_time: u64) {
        self.with_moderation(|moderation, host| {
            moderation.sent_at(host, channel, server_time);
        });
    }

    /// The automod rule a text from `sender` in `channel` matches, if any:
    /// such a text is hidden until someone chooses to show it.
    pub fn automod_hold(&self, sender: &PublicKey, channel: Id, text: &str) -> Option<String> {
        self.moderation
            .automod_hold(&MessagesView::new(self), sender, channel, text)
    }

    /// The automod rule a message matches, if any: its forum post title
    /// (empty for none) judged apart from its body, so no term matches
    /// across the two.
    pub fn automod_hold_post(
        &self,
        sender: &PublicKey,
        channel: Id,
        title: &str,
        body: &str,
    ) -> Option<String> {
        self.moderation
            .automod_hold_post(&MessagesView::new(self), sender, channel, title, body)
    }

    /// Publishes this device's report key, once per connection.
    pub(crate) fn publish_report_key(&mut self) {
        self.with_moderation(|moderation, host| moderation.publish_report_key(host));
    }

    /// Whether this member holds Manage Messages in any channel now.
    pub fn moderates(&self) -> bool {
        self.moderation.moderates(&MessagesView::new(self))
    }

    /// Asks for the open reports this device holds a copy of, once per
    /// connection unless `again`; they come as [`crate::Event::Reports`].
    pub fn fetch_reports(&mut self, again: bool) {
        self.with_moderation(|moderation, host| moderation.fetch_reports(host, again));
    }

    /// Closes a report for every moderator.
    pub fn close_report(&mut self, id: u64, now_ms: u64) {
        self.with_moderation(|moderation, host| moderation.close_report(host, id, now_ms));
    }

    /// Reports message `message` of `channel` to the channel's moderators.
    /// Answers [`crate::Event::Reported`], or a failure for the channel.
    pub fn report(
        &mut self,
        channel: Id,
        message: u64,
        reason: pb::ReportReason,
        comment: &str,
        now_ms: u64,
    ) {
        self.with_moderation(|moderation, host| {
            moderation.report(host, channel, message, reason, comment, now_ms);
        });
    }

    /// The reported message came: its sealed bytes are opened with the
    /// channel's keys, then the moderators' keys asked for.
    pub(crate) fn report_message(&mut self, filing: Filing, messages: Vec<pb::StoredMessage>) {
        self.with_moderation(|moderation, host| {
            moderation.report_message(host, filing, messages);
        });
    }

    /// The moderators' report keys came: the report is sealed to those
    /// this device's own replay shows are moderators' devices here, one
    /// device per moderator first (their newest), then more up to 50.
    /// Who wrote the message isn't one of them.
    pub(crate) fn report_to(&mut self, filing: Filing, sealed: Vec<u8>, keys: Vec<pb::Signed>) {
        self.with_moderation(|moderation, host| {
            moderation.report_to(host, filing, sealed, keys);
        });
    }

    /// The open reports came: each is opened with this device's key and
    /// checked against the server's record of the message it names. One of
    /// this member's own message is left out: an older app may have sealed
    /// a copy to them all the same.
    pub(crate) fn reports(&mut self, listed: Vec<pb::Report>) {
        self.with_moderation(|moderation, host| moderation.reports(host, listed));
    }

    /// `o`, stored as `m`, may be an edit or a reaction of this member's, of
    /// this device or another.
    pub(crate) fn own_change_heard(&mut self, m: &pb::StoredMessage, o: &Opened) {
        Messages.own_change_heard(&mut MessagesHost::new(self), m, o);
    }

    /// The hub has `text` as message `id` from an earlier try, whose answer
    /// never came. A failover may have come between: what was tried then may
    /// name a number that is another's here, or say the words of before an
    /// edit. The message shows it, and no server's word or clock.
    pub(crate) fn was_there(&mut self, channel: Id, id: u64, text: &Queued) {
        Messages.was_there(&mut MessagesHost::new(self), channel, id, text);
    }

    /// Reads those of `channel` that are still to be compared.
    pub(crate) fn read_what_was_there(&mut self, channel: Id) {
        Messages.read_what_was_there(&mut MessagesHost::new(self), channel);
    }

    /// `o`, stored as `m`, may be one of those: what it lacks is lost.
    pub(crate) fn is_what_was_there(&mut self, m: &pb::StoredMessage, o: &Opened) {
        Messages.is_what_was_there(&mut MessagesHost::new(self), m, o);
    }
}
