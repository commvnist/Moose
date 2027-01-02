//! The messages side of the engine: what of each channel was shown, read,
//! pinned and deleted and how more of it is asked for, what this device's
//! texts the server took, automod and reports, how long a message stays and when a request is dated,
//! what a message carries beyond its text, and mentions. Slow mode belongs to
//! [`crate::outbox`].
//!
//! The state and the timer values are private here, and [`rich`] and
//! [`mentions`] are the public paths they always were. What those rules read
//! is lent them ([`Around`]), they ask and tell through [`crate::out::Out`],
//! and leave what other modules are to do to the engine
//! (`engine/messages.rs`).

use std::collections::{BTreeMap, VecDeque};

use moose_core::keys::PublicKey;
use moose_e2ee::encryption::message_ref;
use moose_proto::v1 as pb;

use crate::layout::Seen;
use crate::names::Names;
use crate::out::Out;
use crate::session::Session;
use crate::{Accounts, Event, Id, SENT_KEPT, SentText, keep_early};
use channel::ChannelMessages;
use channel::first_opening;
pub(crate) use channel::{FirstOpening, OPENED_KEPT};
use moderation::Moderation;

pub(crate) mod channel;
pub(crate) mod deleted;
pub(crate) mod deletions;
pub(crate) mod filing;
pub mod library;
pub mod mentions;
pub mod moderation;
pub(crate) mod pages;
pub(crate) mod pins;
pub mod polls;
pub(crate) mod post_state;
pub mod rich;
#[cfg(test)]
mod tests;
pub mod timer;

/// What messages may see of the engine.
pub(crate) struct Around<'a> {
    pub(crate) session: &'a Session,
    pub(crate) seen: Seen<'a>,
    pub(crate) accounts: &'a Accounts,
    /// They open automod's rules.
    pub(crate) names: &'a Names,
}

/// The messages work that spans several of the engine's states: what this
/// device sent and what came back of it, each channel's message state, and
/// the openings a snapshot keeps.
#[derive(Default)]
pub(crate) struct Messages {
    /// Each channel's message state, by channel.
    channels: BTreeMap<Id, ChannelMessages>,
    /// The messages opened lately, by channel and body id, newest last, at
    /// most [`OPENED_KEPT`]: the ones whose ids a snapshot keeps.
    opened_recent: VecDeque<(Id, [u8; 32])>,
    /// Messages this device keeps may be older than its record of the
    /// deletions it heard of: it asks for all of them in each channel it
    /// has no record for.
    deletions_missed: bool,
    /// This device's texts the server took lately, newest last, at most
    /// `SENT_KEPT`.
    sent: VecDeque<SentText>,
    /// What this device knows to be deleted, whatever a server holds.
    deleted: deleted::Deleted,
    /// The numbers of the messages the server lost, as it said last.
    numbers_lost: Vec<pb::NumbersLost>,
    /// What this connection asked of reports.
    moderation: Moderation,
}

/// A channel's message state, lent to the reading of one message there or a
/// page of them: whether one was shown before, which changes with each.
pub(crate) struct Reading<'a> {
    channel: Id,
    ch: &'a mut ChannelMessages,
    opened_recent: &'a mut VecDeque<(Id, [u8; 32])>,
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
}

/// Whether a channel just got ready.
#[must_use]
pub(crate) enum Readied {
    /// It did: what a channel is read with is to be asked for.
    Now,
    /// It was before.
    Already,
}

impl Messages {
    /// `channel` is one this device keeps messages of from now on.
    pub(crate) fn know(&mut self, channel: Id) {
        self.channels.entry(channel).or_default();
    }

    /// Whether anything is kept of `channel`'s messages.
    pub(crate) fn knows(&self, channel: Id) -> bool {
        self.channels.contains_key(&channel)
    }

    /// The channels anything is kept of.
    pub(crate) fn known(&self) -> impl Iterator<Item = Id> {
        self.channels.keys().copied()
    }

    /// Forgets what is kept of `channel`'s messages.
    pub(crate) fn forget(&mut self, channel: Id) {
        self.channels.remove(&channel);
    }

    /// Whether the group carrying `channel` follows the log.
    pub(crate) fn ready(&self, channel: Id) -> bool {
        self.channels.get(&channel).is_some_and(|c| c.ready)
    }

    /// The group carrying `channel` follows the log, which the app is told
    /// where it did not before.
    pub(crate) fn make_ready(&mut self, channel: Id, out: &mut Out) -> Readied {
        let ch = self.channels.entry(channel).or_default();
        if ch.ready {
            return Readied::Already;
        }
        (ch.ready, ch.newest_read) = (true, false);
        out.tell(Event::ChannelReady { channel });
        Readied::Now
    }

    /// `channel`'s group no longer follows the log, or is gone.
    pub(crate) fn unready(&mut self, channel: Id) {
        self.channels.entry(channel).or_default().ready = false;
    }

    /// As [`Messages::unready`], of every channel known.
    pub(crate) fn unready_all(&mut self) {
        for ch in self.channels.values_mut() {
            ch.ready = false;
        }
    }

    /// The connection dropped: no channel is in step, nor heard of all its
    /// deletions, and none of what was asked comes.
    pub(crate) fn channels_disconnected(&mut self) {
        for channel in self.channels.values_mut() {
            channel.ready = false;
            channel.deletions_caught_up = false;
            channel.asking_deletions = false;
        }
    }

    /// The messages of `channel` that arrived before the group could open
    /// them, to be tried again.
    pub(crate) fn take_early(&mut self, channel: Id) -> Vec<pb::StoredMessage> {
        std::mem::take(&mut self.channels.entry(channel).or_default().early)
    }

    /// Whether the deletions made while this device was away are asked for
    /// in `channel`.
    pub(crate) fn asking_deletions(&self, channel: Id) -> bool {
        let channel = self.channels.get(&channel);
        channel.is_some_and(|ch| ch.asking_deletions)
    }

    /// Whether all that `channel` was read with came: it is ready, its newest
    /// messages came, and none waits to be opened.
    pub(crate) fn read_to_the_end(&self, channel: Id) -> bool {
        let channel = self.channels.get(&channel);
        channel.is_some_and(|ch| ch.ready && ch.newest_read && ch.early.is_empty())
    }

    /// Whether message `id` of `channel` was shown.
    pub(crate) fn has_seen(&self, channel: Id, id: u64) -> bool {
        let channel = self.channels.get(&channel);
        channel.is_some_and(|ch| ch.seen.contains(&id))
    }

    /// Message `id` of `channel` is shown; true where it was not before.
    pub(crate) fn see(&mut self, channel: Id, id: u64) -> bool {
        self.channels.entry(channel).or_default().seen.insert(id)
    }

    /// The server refused the text with `send_id` in `channel`: true where
    /// that is another than the last one noted. It is noted where a text
    /// waits first in the channel (`of_text`).
    pub(crate) fn note_refused(&mut self, channel: Id, send_id: &[u8], of_text: bool) -> bool {
        let ch = self.channels.entry(channel).or_default();
        let first = ch.refused.as_deref() != Some(send_id);
        if of_text && first {
            ch.refused = Some(send_id.to_vec());
        }
        first
    }

    /// Messages this device keeps may be older than its record of the
    /// deletions it heard of.
    pub(crate) fn deletions_may_be_missed(&mut self) {
        self.deletions_missed = true;
    }

    /// `channel`'s messages, which are known from now on, to read some with.
    /// It borrows the messages alone, so the other modules stay free.
    pub(crate) fn reading(&mut self, channel: Id) -> Reading<'_> {
        Reading {
            channel,
            ch: self.channels.entry(channel).or_default(),
            opened_recent: &mut self.opened_recent,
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
                },
            );
        }
    }

    /// Whether a text with `send_id` is among those the server took lately.
    pub(crate) fn sent_with(&self, send_id: [u8; 16]) -> bool {
        self.sent.iter().any(|t| t.send_id == send_id)
    }

    /// Notes that the server took the text with `send_id` as message `id` of
    /// `channel`.
    pub(crate) fn note_sent(&mut self, channel: Id, id: u64, send_id: [u8; 16]) {
        if self.sent.iter().any(|t| (t.channel, t.id) == (channel, id)) {
            return;
        }
        if self.sent.len() >= SENT_KEPT {
            self.sent.pop_front();
        }
        self.sent.push_back(SentText {
            id,
            channel,
            send_id,
        });
    }

    /// `author`, this member, deleted the message with ref `reference`.
    pub(crate) fn forget_sent_text(&mut self, author: &PublicKey, reference: &[u8; 16]) {
        self.sent
            .retain(|t| message_ref(author, &t.send_id) != *reference);
    }

    /// Message `id` of `channel` was deleted.
    pub(crate) fn forget_sent_deleted(&mut self, channel: Id, id: u64) {
        self.sent.retain(|t| (t.channel, t.id) != (channel, id));
    }

    /// The ref of message `id` of `channel`, where this device sent it, as
    /// `me`, or opened it.
    pub(crate) fn reference_at(&self, channel: Id, id: u64, me: &PublicKey) -> Option<[u8; 16]> {
        let sent = self
            .sent
            .iter()
            .find(|t| (t.channel, t.id) == (channel, id));
        if let Some(sent) = sent {
            return Some(message_ref(me, &sent.send_id));
        }
        let mut opened = self.channels.get(&channel)?.opened.values();
        opened.find(|o| o.id == id)?.reference
    }

    pub(crate) fn deleted(&self) -> &deleted::Deleted {
        &self.deleted
    }

    pub(crate) fn deleted_mut(&mut self) -> &mut deleted::Deleted {
        &mut self.deleted
    }

    /// The server lost the messages with these numbers. Whether that is new.
    pub(crate) fn set_numbers_lost(&mut self, lost: Vec<pb::NumbersLost>) -> bool {
        let new = self.numbers_lost != lost;
        self.numbers_lost = lost;
        new
    }

    pub(crate) fn numbers_lost(&self) -> &[pb::NumbersLost] {
        &self.numbers_lost
    }

    pub(crate) fn restore_sent(&mut self, saved: Vec<pb::SentText>) {
        let saved = saved.into_iter().filter_map(|t| {
            Some(SentText {
                id: t.id,
                channel: t.channel,
                send_id: t.send_id.try_into().ok()?,
            })
        });
        self.sent = saved.collect();
    }

    /// Whether the saved state's record of deletions is whole (`kept`).
    pub(crate) fn restore_deletions_kept(&mut self, kept: bool) {
        self.deletions_missed = !kept;
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        state.deletions_kept = !self.deletions_missed;
        self.deleted.save(state);
        state.numbers_lost.clone_from(&self.numbers_lost);
        let sent = self.sent.iter().map(|t| pb::SentText {
            id: t.id,
            channel: t.channel,
            send_id: t.send_id.to_vec(),
        });
        state.sent = sent.collect();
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
                })
            })
            .collect();
    }
}

#[cfg(test)]
impl Messages {
    pub(crate) fn channels(&self) -> &BTreeMap<Id, ChannelMessages> {
        &self.channels
    }

    pub(crate) fn channels_mut(&mut self) -> &mut BTreeMap<Id, ChannelMessages> {
        &mut self.channels
    }

    pub(crate) fn sent_mut(&mut self) -> &mut VecDeque<SentText> {
        &mut self.sent
    }

    pub(crate) fn set_deletions_missed(&mut self, missed: bool) {
        self.deletions_missed = missed;
    }
}
