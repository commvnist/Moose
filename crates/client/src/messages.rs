//! The messages side of the engine: what of each channel was shown, read,
//! pinned and deleted and how more of it is asked for, what this device's
//! texts hubs took, automod and reports, edits and reactions a person makes
//! on several devices, how long a message stays and when a request is dated,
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
use moose_proto::v1::{self as pb, Stay};

use crate::divergence::taken_over::{UNNAMED, target};
use crate::layout::Seen;
use crate::out::{Clock, Out};
use crate::session::Session;
use crate::{Event, Id, Queued, SENT_KEPT, SentText, ServerClock, keep_early};
use channel::ChannelMessages;
use channel::first_opening;
pub(crate) use channel::{FirstOpening, OPENED_KEPT};
use moderation::Moderation;
use posts::Posts;

pub(crate) mod channel;
pub(crate) mod deletions;
pub mod library;
pub mod mentions;
pub mod moderation;
pub(crate) mod own_changes;
pub(crate) mod pages;
pub(crate) mod pins;
pub mod polls;
pub(crate) mod post_state;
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
    channels: BTreeMap<Id, ChannelMessages>,
    /// The messages opened lately, by channel and body id, newest last, at
    /// most [`OPENED_KEPT`]: the ones whose ids a snapshot keeps.
    opened_recent: VecDeque<(Id, [u8; 32])>,
    /// Messages this device keeps may be older than its record of the
    /// deletions it heard of: it asks for all of them in each channel it
    /// has no record for.
    deletions_missed: bool,
    /// The asking for webhook posts.
    pub(crate) posts: Posts,
    /// This device's texts hubs took lately, newest last, at most
    /// `SENT_KEPT`: sent again if a split drops them.
    sent: VecDeque<SentText>,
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
        (ch.ready, ch.newest_read, ch.whole) = (true, false, None);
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

    /// Whether a text with `send_id` is among those hubs took lately.
    pub(crate) fn sent_with(&self, send_id: [u8; 16]) -> bool {
        self.sent.iter().any(|t| t.text.send_id == send_id)
    }

    /// Whether message `id` of `channel`, in the stay that began at `since`,
    /// is noted as this device's.
    pub(crate) fn noted(&self, channel: Id, id: u64, since: u64) -> bool {
        let noted = |t: &SentText| (t.channel, t.id, t.since) == (channel, id, since);
        self.sent.iter().any(noted)
    }

    /// Makes room to note one more text: answers the one that drops out,
    /// where as many as are kept are.
    #[must_use]
    pub(crate) fn make_room_for_sent(&mut self) -> Option<SentText> {
        if self.sent.len() >= SENT_KEPT {
            return self.sent.pop_front();
        }
        None
    }

    /// Notes `text`, the newest a hub took, after
    /// [`Messages::make_room_for_sent`].
    pub(crate) fn note_sent(&mut self, text: SentText) {
        self.sent.push_back(text);
    }

    /// `author` deleted the message with ref `reference`: a split that drops
    /// it doesn't have it sent again.
    pub(crate) fn forget_sent_text(&mut self, author: &PublicKey, reference: &[u8; 16]) {
        self.sent
            .retain(|t| moose_e2ee::encryption::message_ref(author, &t.text.send_id) != *reference);
    }

    /// Nor the edits of `channel` that `named` picks.
    pub(crate) fn forget_sent_edits(&mut self, channel: Id, named: &impl Fn(&Queued) -> bool) {
        self.sent
            .retain(|t| t.channel != channel || !named(&t.text));
    }

    /// Nor what names message `id` of `channel` in the stay `there`, which
    /// was deleted: the message, a change of it, and an answer in its thread.
    pub(crate) fn forget_sent_deleted(&mut self, channel: Id, there: &Stay, id: u64) {
        self.sent.retain(|t| {
            t.channel != channel
                || t.stay() != *there
                || (t.id != id
                    && target(&t.text.content) != Some(id)
                    && t.text.thread.is_none_or(|t| t.id != id))
        });
    }

    /// Nor a text whose time to disappear is up by `clock` at `now`.
    pub(crate) fn forget_due_sent(&mut self, clock: ServerClock, now: u64) {
        self.sent
            .retain(|t| !clock.is_due(t.text.kept_from(t.taken_at), t.text.lasting.after, now));
    }

    pub(crate) fn restore_sent(&mut self, saved: Vec<pb::SentText>) {
        self.sent = saved
            .into_iter()
            .filter_map(|t| {
                let text = t.text?;
                let send_id = text.send_id.clone().try_into().ok()?;
                Some(SentText {
                    hub: t.hub,
                    space: t.space,
                    since: t.since.unwrap_or(UNNAMED),
                    id: t.id,
                    channel: t.channel,
                    text: Queued::restored(text, send_id),
                    taken_at: t.taken_at,
                    earlier: { t.earlier.into_iter() }
                        .filter_map(|e| Some((e.edited_in, e.words?)))
                        .collect(),
                    unread: t.unread,
                })
            })
            .collect();
    }

    /// Whether the saved state's record of deletions is whole (`kept`).
    pub(crate) fn restore_deletions_kept(&mut self, kept: bool) {
        self.deletions_missed = !kept;
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        state.deletions_kept = !self.deletions_missed;
        state.sent = self
            .sent
            .iter()
            .map(|t| pb::SentText {
                hub: t.hub.clone(),
                space: t.space,
                id: t.id,
                channel: t.channel,
                text: Some(t.text.saved()),
                taken_at: t.taken_at,
                since: Some(t.since),
                earlier: { t.earlier.iter() }
                    .map(|(edited_in, words)| pb::EarlierWords {
                        edited_in: *edited_in,
                        words: Some(words.clone()),
                    })
                    .collect(),
                unread: t.unread,
            })
            .collect();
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

/// The channels and what hubs took, for the delegates of the engine's Hosts.
impl Messages {
    pub(crate) fn lent_channels(&self) -> &BTreeMap<Id, ChannelMessages> {
        &self.channels
    }

    pub(crate) fn lent_channels_mut(&mut self) -> &mut BTreeMap<Id, ChannelMessages> {
        &mut self.channels
    }

    pub(crate) fn lent_sent(&self) -> &VecDeque<SentText> {
        &self.sent
    }

    pub(crate) fn lent_sent_mut(&mut self) -> &mut VecDeque<SentText> {
        &mut self.sent
    }
}

#[cfg(test)]
impl Messages {
    pub(crate) fn set_deletions_missed(&mut self, missed: bool) {
        self.deletions_missed = missed;
    }
}
