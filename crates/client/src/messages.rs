//! The messages side of the engine: automod and reports, edits and reactions
//! a person makes on several devices, how long a message stays and when a
//! request is dated, what a message carries beyond its text, and mentions.
//! Slow mode belongs to [`crate::outbox`].
//!
//! The moderation state and the timer values are private here, and [`rich`]
//! and [`mentions`] are the public paths they always were. What those rules
//! read and change in the engine's own fields is reached through
//! [`host::MessagesHost`] (which gives the inputs the logic reads and the
//! effects it asks for) and [`host::MessagesView`] where it only reads. The
//! `impl Engine` wrappers in this file still have full access to the engine's
//! fields.

use std::collections::{BTreeMap, VecDeque};

use moose_core::keys::PublicKey;
use moose_e2ee::encryption::Opened;
use moose_proto::v1 as pb;

use crate::{Engine, Id, Queued, SentText};
use channel::ChannelMessages;
pub(crate) use channel::{FirstOpening, OPENED_KEPT, first_opening};
use host::{MessagesHost, MessagesView};
use moderation::{Filing, Moderation};

pub(crate) mod channel;
mod host;
pub mod mentions;
pub mod moderation;
pub(crate) mod own_changes;
mod replies;
pub mod rich;
#[cfg(test)]
mod tests;
pub mod timer;

/// The messages work that spans several of the engine's states: what this
/// device sent and what came back of it, each channel's message state, and
/// the openings a snapshot keeps.
#[derive(Default)]
pub(crate) struct Messages {
    /// Each channel's message state, by channel.
    pub(crate) channels: BTreeMap<Id, ChannelMessages>,
    /// The messages opened lately, by channel and body id, newest last, at
    /// most [`OPENED_KEPT`]: the ones whose ids a snapshot keeps.
    pub(crate) opened_recent: VecDeque<(Id, [u8; 32])>,
    /// Messages this device keeps may be older than its record of the
    /// deletions it heard of: it asks for all of them in each channel it
    /// has no record for.
    pub(crate) deletions_missed: bool,
    /// Webhook posts are being asked for; another ask waits for the answer.
    pub(crate) asking_posts: bool,
    /// To be asked for once the log is read, which says what this member may
    /// relay.
    pub(crate) posts_wait_for_log: bool,
    /// Until when the posts relayed so far last ([`POST_MS`] each), and when
    /// the next are asked for where that is too far off.
    pub(crate) posts_until: u64,
    pub(crate) posts_at: Option<u64>,
    pub(crate) posts_again: bool,
    /// The last answer was a full page: more are asked for once its posts
    /// are sent.
    pub(crate) posts_more: bool,
    /// This device's texts hubs took lately, newest last, at most
    /// `SENT_KEPT`: sent again if a split drops them.
    pub(crate) sent: VecDeque<SentText>,
    /// What this connection asked of reports.
    pub(crate) moderation: Moderation,
}

impl Messages {
    pub(crate) fn restore_saved(&mut self, state: &pb::ClientState) {
        let whole = state.deletions_whole;
        for heard in state.deletions.iter().filter(|_| whole) {
            let ch = self.channels.entry(heard.channel).or_default();
            ch.heard_deletions = Some(heard.up_to);
            ch.deletions_from = heard.from;
        }
        for rows in &state.empty_rows {
            if rows.oldest < rows.before {
                let ch = self.channels.entry(rows.channel).or_default();
                ch.empty = Some((rows.before, rows.oldest));
            }
        }
        for o in state.opened.iter().rev().take(OPENED_KEPT).rev() {
            let Ok(body) = <[u8; 32]>::try_from(o.body_id.as_slice()) else {
                continue;
            };
            first_opening(
                self.channels.entry(o.channel).or_default(),
                &mut self.opened_recent,
                o.channel,
                body,
                FirstOpening {
                    id: o.message_id,
                    reference: o.message_ref.as_slice().try_into().ok(),
                    since: o.since,
                    last: o.last,
                },
            );
        }
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        state.deletions = self
            .channels
            .iter()
            .filter_map(|(&channel, ch)| {
                let up_to = ch.heard_deletions?;
                Some(pb::HeardDeletions {
                    channel,
                    up_to,
                    from: ch.deletions_from,
                })
            })
            .collect();
        state.empty_rows = self
            .channels
            .iter()
            .filter_map(|(&channel, ch)| {
                let (before, oldest) = ch.empty?;
                Some(pb::EmptyRows {
                    channel,
                    before,
                    oldest,
                })
            })
            .collect();
        state.opened = self
            .opened_recent
            .iter()
            .filter_map(|&(channel, body)| {
                let opening = self.channels.get(&channel)?.opened.get(&body)?;
                let of = opening.reference;
                Some(pb::OpenedBody {
                    channel,
                    body_id: body.to_vec(),
                    message_id: opening.id,
                    message_ref: of.map_or_else(Vec::new, |of| of.to_vec()),
                    since: opening.since,
                    last: opening.last,
                })
            })
            .collect();
    }
}

impl Engine {
    // Moderation callbacks can enqueue requests and events. MessagesHost swaps
    // no state back and never enters Moderation, so a callback cannot re-enter
    // it; still never call this while Moderation is already borrowed.
    fn with_moderation<T>(
        &mut self,
        f: impl FnOnce(&mut Moderation, &mut MessagesHost<'_>) -> T,
    ) -> T {
        let mut moderation = std::mem::take(&mut self.messages.moderation);
        let result = f(&mut moderation, &mut MessagesHost::new(self));
        self.messages.moderation = moderation;
        result
    }

    /// Why `text` may not be sent in `channel` under the automod rules
    /// now, if it may not. Checked again before a queued text is sealed,
    /// since a rule may have come meanwhile; slow mode is not, because a
    /// text resent after a lost answer may already be stored, and the
    /// server takes that one again by its send id before judging slow mode.
    pub(crate) fn automod_refusal(&self, channel: Id, text: &str) -> Option<String> {
        self.messages
            .moderation
            .automod_refusal(&MessagesView::new(self), channel, text)
    }

    /// The automod rule a text from `sender` in `channel` matches, if any:
    /// such a text is hidden until someone chooses to show it.
    pub fn automod_hold(&self, sender: &PublicKey, channel: Id, text: &str) -> Option<String> {
        self.messages
            .moderation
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
        self.messages.moderation.automod_hold_post(
            &MessagesView::new(self),
            sender,
            channel,
            title,
            body,
        )
    }

    /// Publishes this device's report key, once per connection.
    pub(crate) fn publish_report_key(&mut self) {
        self.with_moderation(|moderation, host| moderation.publish_report_key(host));
    }

    /// Whether this member holds Manage Messages in any channel now.
    pub fn moderates(&self) -> bool {
        self.messages.moderation.moderates(&MessagesView::new(self))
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
        Messages::own_change_heard(&mut MessagesHost::new(self), m, o);
    }

    /// The hub has `text` as message `id` from an earlier try, whose answer
    /// never came. A failover may have come between: what was tried then may
    /// name a number that is another's here, or say the words of before an
    /// edit. The message shows it, and no server's word or clock.
    pub(crate) fn was_there(&mut self, channel: Id, id: u64, text: &Queued) {
        Messages::was_there(&mut MessagesHost::new(self), channel, id, text);
    }

    /// Reads those of `channel` that are still to be compared.
    pub(crate) fn read_what_was_there(&mut self, channel: Id) {
        Messages::read_what_was_there(&mut MessagesHost::new(self), channel);
    }

    /// `o`, stored as `m`, may be one of those: what it lacks is lost.
    pub(crate) fn is_what_was_there(&mut self, m: &pb::StoredMessage, o: &Opened) {
        Messages::is_what_was_there(&mut MessagesHost::new(self), m, o);
    }
}
