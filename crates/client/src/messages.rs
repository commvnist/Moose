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

use moose_e2ee::encryption::Opened;
use moose_proto::v1 as pb;

use crate::layout::Seen;
use crate::session::Session;
use crate::{Engine, Id, Queued, SentText};
use channel::ChannelMessages;
pub(crate) use channel::{FirstOpening, OPENED_KEPT, first_opening};
use host::MessagesHost;
use moderation::Moderation;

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

/// What messages may see of the engine.
pub(crate) struct Around<'a> {
    pub(crate) session: &'a Session,
    pub(crate) seen: Seen<'a>,
}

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
    moderation: Moderation,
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
