//! The messages side of the engine: automod and reports, edits and reactions
//! a person makes on several devices, how long a message stays and when a
//! request is dated, what a message carries beyond its text, and mentions.
//! Slow mode belongs to [`crate::outbox`].
//!
//! Moderation and the timer values are private here, and [`rich`] and
//! [`mentions`] are the public paths they always were. What those rules read
//! is lent them ([`Around`]), they ask and tell through [`crate::out::Out`],
//! and leave what other modules are to do to the engine
//! (`engine/messages.rs`).

use std::collections::{BTreeMap, VecDeque};

use moose_proto::v1 as pb;

use crate::layout::Seen;
use crate::out::Clock;
use crate::session::Session;
use crate::{Id, SentText, keep_early};
use channel::ChannelMessages;
pub(crate) use channel::{FirstOpening, OPENED_KEPT, first_opening};
use moderation::Moderation;
use posts::Posts;

pub(crate) mod channel;
pub(crate) mod deletions;
pub mod mentions;
pub mod moderation;
pub(crate) mod own_changes;
pub(crate) mod pages;
pub(crate) mod pins;
pub(crate) mod posts;
pub mod rich;
#[cfg(test)]
mod tests;
pub mod timer;

/// What messages may see of the engine.
pub(crate) struct Around<'a> {
    pub(crate) session: &'a Session,
    pub(crate) seen: Seen<'a>,
    pub(crate) clock: Clock,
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
    /// The asking for webhook posts.
    pub(crate) posts: Posts,
    /// This device's texts hubs took lately, newest last, at most
    /// `SENT_KEPT`: sent again if a split drops them.
    pub(crate) sent: VecDeque<SentText>,
    /// What this connection asked of reports.
    moderation: Moderation,
}

/// A channel's message state, lent to the reading of one message there or a
/// page of them: whether one was shown before, which changes with each.
pub(crate) struct Reading<'a> {
    channel: Id,
    ch: &'a mut ChannelMessages,
    opened_recent: &'a mut VecDeque<(Id, [u8; 32])>,
    sent: &'a VecDeque<SentText>,
}

impl Reading<'_> {
    /// Whether message `id` was shown.
    pub(crate) fn seen(&self, id: u64) -> bool {
        self.ch.seen.contains(&id)
    }

    /// Message `id` is shown.
    pub(crate) fn see(&mut self, id: u64) {
        self.ch.seen.insert(id);
    }

    /// Notes `opening` of the message whose signed body is `body`, and
    /// whether it is shown ([`first_opening`]).
    pub(crate) fn first_opening(&mut self, body: [u8; 32], opening: FirstOpening) -> bool {
        first_opening(self.ch, self.opened_recent, self.channel, body, opening)
    }

    /// A message stored at `at` is written here.
    pub(crate) fn written(&mut self, at: u64) {
        self.ch.written_at = self.ch.written_at.max(at);
    }

    /// `m` waits for the group to be able to open it.
    pub(crate) fn wait_early(&mut self, m: pb::StoredMessage) {
        keep_early(&mut self.ch.early, m);
    }

    /// Message `id` is to be read from the server's history
    /// ([`Messages::ask_late`]).
    pub(crate) fn read_late(&mut self, id: u64) {
        self.ch.late.insert(id);
    }

    /// Message `id`, a deletion, arrived: it moves on up to where they are
    /// heard, where this connection heard them all.
    pub(crate) fn heard_as_it_came(&mut self, id: u64) {
        if self.ch.deletions_caught_up {
            self.ch.heard_deletions = self.ch.heard_deletions.max(Some(id));
        }
    }

    /// A deletion arrived that couldn't be opened: this connection hasn't
    /// heard them all.
    pub(crate) fn missed_as_it_came(&mut self) {
        self.ch.deletions_caught_up = false;
    }

    /// Whether this device's text, message `id`, is still to be compared.
    pub(crate) fn unread(&self, id: u64) -> bool {
        let unread = |t: &SentText| t.unread && (t.channel, t.id) == (self.channel, id);
        self.sent.iter().any(unread)
    }
}

impl Messages {
    /// `channel`'s messages, which are known from now on, to read some with.
    /// It borrows the messages alone, so the other modules stay free.
    pub(crate) fn reading(&mut self, channel: Id) -> Reading<'_> {
        Reading {
            channel,
            ch: self.channels.entry(channel).or_default(),
            opened_recent: &mut self.opened_recent,
            sent: &self.sent,
        }
    }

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
