//! The queues: what waits to be sealed and sent in each channel, oldest first.
//!
//! While a channel's oldest item is with the server ([`Pending::Send`]), it
//! stays at the head of its queue until that is answered: what drops items
//! spares that one.

use std::collections::{BTreeSet, VecDeque};

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_proto::v1 as pb;

use super::Outbox;
use super::sealed::{Pay, Signing};
use crate::groups::told_keys;
use crate::out::Out;
use crate::{Keep, MAX_DELETIONS, Outgoing, Pending, Queued, UnsentEdit, no_longer_queued};
use moose_proto::Message as _;

/// Whether [`Outbox::drop_queued`] dropped anything, which the person may
/// have been asked about.
#[must_use]
pub(crate) enum Dropped {
    Nothing,
    Some,
}

/// [`Outbox::recall`] took a send back: its slot is no longer busy.
#[must_use]
pub(crate) struct Recalled {
    pub(crate) slot: Id,
}

/// What [`Outbox::silence_edits`] found of the edits that had been tried.
#[must_use]
pub(crate) struct Silenced {
    /// The server may keep one that no deletion waiting here names.
    pub(crate) left: bool,
    /// The send ids of those a deletion waiting here still needs.
    pub(crate) waited_for: BTreeSet<[u8; 16]>,
}

impl Outbox {
    /// Puts `item` behind what waits in `channel`.
    pub(crate) fn push(&mut self, channel: Id, item: Outgoing) {
        self.queues.entry(channel).or_default().push_back(item);
    }

    /// Puts `item` before what waits in `channel`.
    pub(crate) fn push_front(&mut self, channel: Id, item: Outgoing) {
        self.queues.entry(channel).or_default().push_front(item);
    }

    /// Whether a text or a pin change waits in one of `channels`.
    pub(crate) fn any_written(&self, channels: &[Id]) -> bool {
        let written = |o: &Outgoing| matches!(o, Outgoing::Text(_) | Outgoing::Pins(..));
        let mut waiting = channels.iter().filter_map(|c| self.queues.get(c));
        waiting.any(|queue| queue.iter().any(written))
    }

    /// Puts what waits in `channel` that `waits` says is held, one for each
    /// item, behind the rest, each side in the order it had.
    pub(crate) fn pass(&mut self, channel: Id, waits: &[bool]) {
        let Some(queue) = self.queues.get_mut(&channel) else {
            return;
        };
        let mut waits = waits.iter();
        let (held, next): (Vec<_>, Vec<_>) =
            (queue.drain(..)).partition(|_| *waits.next().expect("one for each"));
        queue.extend(next.into_iter().chain(held));
    }

    /// The oldest item waiting in `channel`.
    pub(crate) fn front(&self, channel: Id) -> Option<&Outgoing> {
        self.queues.get(&channel).and_then(VecDeque::front)
    }

    /// The oldest item waiting in `channel` where it is a text, to be
    /// changed.
    pub(crate) fn front_text_mut(&mut self, channel: Id) -> Option<&mut Queued> {
        match self.queues.get_mut(&channel)?.front_mut()? {
            Outgoing::Text(text) => Some(text),
            Outgoing::Control(_) | Outgoing::Pins(..) | Outgoing::NamesKey => None,
        }
    }

    /// Takes the oldest item waiting in `channel`.
    pub(crate) fn pop(&mut self, channel: Id) -> Option<Outgoing> {
        self.queues.entry(channel).or_default().pop_front()
    }

    /// What waits in `channel`, oldest first.
    pub(crate) fn in_channel(&self, channel: Id) -> impl DoubleEndedIterator<Item = &Outgoing> {
        self.queues.get(&channel).into_iter().flatten()
    }

    /// Everything that waits, channel by channel, oldest first.
    pub(crate) fn all(&self) -> impl Iterator<Item = (Id, &Outgoing)> {
        self.queues
            .iter()
            .flat_map(|(&channel, queue)| queue.iter().map(move |item| (channel, item)))
    }

    /// The channels something was ever queued in since the engine started,
    /// whether or not anything waits there now.
    pub(crate) fn channels(&self) -> impl Iterator<Item = Id> {
        self.queues.keys().copied()
    }

    /// Whether `channel` is one of [`Outbox::channels`].
    pub(crate) fn has_queue(&self, channel: Id) -> bool {
        self.queues.contains_key(&channel)
    }

    /// The channels where something waits.
    pub(crate) fn waiting_channels(&self) -> impl Iterator<Item = Id> {
        let waits = self.queues.iter().filter(|(_, queue)| !queue.is_empty());
        waits.map(|(&channel, _)| channel)
    }

    /// Whether the oldest item queued in `channel` is with the server.
    pub(crate) fn with_server(&self, out: &Out, channel: Id) -> bool {
        out.requests
            .pending_requests()
            .any(|p| matches!(p, Pending::Send { channel: c, .. } if *c == channel))
    }

    /// Whether the text or pin list sent as `send_id` is no longer the oldest queued in
    /// `channel`: this answers a second try of it, and the text that is there
    /// now hasn't been sent.
    pub(crate) fn answered_before(&self, channel: Id, send_id: &[u8]) -> bool {
        let front = self.front(channel);
        let same = match front {
            Some(Outgoing::Text(t)) => t.send_id == send_id,
            Some(Outgoing::Pins(_, id)) => id == send_id,
            _ => false,
        };
        !send_id.is_empty() && !same
    }

    /// Whether the oldest item queued in `channel` is an edit of a message
    /// deleted since. It says nothing then: it goes only to learn what
    /// became of an earlier try, whose id the deletion behind it names.
    pub(crate) fn front_says_nothing(&self, channel: Id) -> bool {
        let front = self.front(channel);
        matches!(front, Some(Outgoing::Text(t)) if self.says_nothing(channel, t))
    }

    /// The person agreed that the texts `send_ids` of `channel` tell who
    /// wrote them.
    pub(crate) fn agreed_to_sign(&mut self, out: &mut Out, channel: Id, send_ids: &[[u8; 16]]) {
        let mut agreed = Vec::new();
        for item in self.queues.get_mut(&channel).into_iter().flatten() {
            if let Outgoing::Text(text) = item
                && send_ids.contains(&text.send_id)
            {
                text.agreed = true;
                agreed.push(text.saved());
            }
        }
        for text in agreed {
            self.keep_queued(out, channel, text);
        }
    }

    /// The person said that the texts `send_ids` of `channel` wait until they can
    /// go without their name.
    pub(crate) fn hold_back(&mut self, channel: Id, send_ids: &[[u8; 16]]) {
        for item in self.queues.get_mut(&channel).into_iter().flatten() {
            if let Outgoing::Text(text) = item
                && send_ids.contains(&text.send_id)
            {
                text.held_back = true;
            }
        }
    }

    /// The texts queued, and those done with, since the last call, encoded.
    pub(crate) fn take_queued(&mut self) -> Vec<Vec<u8>> {
        self.queued
            .drain(..)
            .map(|text| text.encode_to_vec())
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn queued_since(&self) -> &Vec<pb::QueuedSince> {
        &self.queued
    }

    /// Has the app keep `text` as it now waits in `channel`, in the place of
    /// what it was to keep of it before.
    pub(crate) fn keep_queued(&mut self, out: &mut Out, channel: Id, text: pb::QueuedText) {
        let same = |q: &&mut pb::QueuedSince| {
            !q.done && q.text.as_ref().is_some_and(|t| t.send_id == text.send_id)
        };
        match self.queued.iter_mut().find(same) {
            Some(before) => before.text = Some(text),
            None => self.queued.push(pb::QueuedSince {
                channel,
                text: Some(text),
                done: false,
            }),
        }
        out.keep(Keep::Queued);
    }

    /// Has the app keep that `text` left the queue, before anything after it
    /// goes out: a restart from an older state doesn't send it again.
    pub(crate) fn done_with(&mut self, out: &mut Out, channel: Id, text: &Queued) {
        self.queued.push(no_longer_queued(channel, &text.send_id));
        out.keep(Keep::Queued);
    }

    /// Puts `text`, kept by the app as `send_id`, in the place of what waits
    /// of it in `channel`, or behind what waits there, unless it `was_sent`;
    /// drops it where it is `done` with.
    pub(crate) fn queue_again(
        &mut self,
        channel: Id,
        text: pb::QueuedText,
        send_id: [u8; 16],
        done: bool,
        was_sent: impl FnOnce() -> bool,
    ) {
        let queue = self.queues.entry(channel).or_default();
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == send_id);
        if done {
            queue.retain(|o| !held(o));
            return;
        }
        let text = Outgoing::Text(Queued::restored(text, send_id));
        if let Some(before) = queue.iter_mut().find(|o| held(o)) {
            *before = text;
        } else if !was_sent() {
            queue.push_back(text);
        }
    }

    /// Drops the text of `send_id` if one still waits, and answers what the
    /// app is to keep of that.
    pub(crate) fn forget_queued(&mut self, send_id: &[u8; 16]) -> Option<Vec<u8>> {
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == *send_id);
        let channel = self.queues.iter_mut().find_map(|(id, queue)| {
            let before = queue.len();
            queue.retain(|o| !held(o));
            (queue.len() < before).then_some(*id)
        })?;
        Some(no_longer_queued(channel, send_id).encode_to_vec())
    }

    /// Drops the texts queued in `channel` that `which` picks, but for one
    /// with the server now, and has the app keep that they are gone.
    pub(crate) fn drop_queued(
        &mut self,
        out: &mut Out,
        channel: Id,
        which: impl Fn(&Queued) -> bool,
    ) -> Dropped {
        let mut first = self.with_server(out, channel);
        let Some(queue) = self.queues.get_mut(&channel) else {
            return Dropped::Nothing;
        };
        let mut gone = Vec::new();
        queue.retain(|o| match o {
            _ if std::mem::take(&mut first) => true,
            Outgoing::Text(t) if which(t) => {
                gone.push(no_longer_queued(channel, &t.send_id));
                false
            }
            _ => true,
        });
        if gone.is_empty() {
            return Dropped::Nothing;
        }
        self.queued.append(&mut gone);
        out.keep(Keep::Queued);
        Dropped::Some
    }

    /// Takes back the oldest item queued in `channel`, where `which` picks
    /// it and its request waits here to go out or to go again: it is sealed
    /// anew, or dropped, as things now stand.
    pub(crate) fn recall(
        &mut self,
        out: &mut Out,
        channel: Id,
        which: impl Fn(&Queued) -> bool,
    ) -> Option<Recalled> {
        let front = self.front(channel);
        if !front.is_some_and(|o| matches!(o, Outgoing::Text(t) if which(t))) {
            return None;
        }
        let (not_before, pending, _) = out.requests.take_queued_request(
            |p| matches!(p, Pending::Send { channel: c, .. } if *c == channel),
        )?;
        let Pending::Send { slot, repeat, .. } = pending else {
            return None;
        };
        if not_before == 0 {
            // This try never left.
            if let Some(front) = self.front_text_mut(channel) {
                front.tried = repeat;
            }
        }
        Some(Recalled { slot })
    }

    /// The newest edit of the message `named` that waits in `channel`.
    pub(crate) fn newest_edit(&self, channel: Id, named: (Id, [u8; 16])) -> Option<UnsentEdit> {
        self.in_channel(channel).rev().find_map(|o| match o {
            Outgoing::Text(t) if t.edits() == Some(named) => t.as_edit(channel),
            _ => None,
        })
    }

    /// Of the edits that `named` picks in `channel`: one with the server now,
    /// which no deletion waiting here needs, says nothing should it go again.
    pub(crate) fn silence_edits(
        &mut self,
        out: &mut Out,
        channel: Id,
        named: impl Fn(&Queued) -> bool,
    ) -> Silenced {
        let mut left = false;
        let sending = self.with_server(out, channel);
        let mut waited_for = BTreeSet::new();
        for o in self.in_channel(channel) {
            if let Outgoing::Text(t) = o
                && named(t)
                && t.tried
            {
                if self.deletion_waits(channel, t) {
                    waited_for.insert(t.send_id);
                } else {
                    left = true;
                }
            }
        }
        if sending
            && let Some(t) = self.front_text_mut(channel)
            && named(t)
            && !waited_for.contains(&t.send_id)
        {
            t.content = pb::Content::default();
            let text = t.saved();
            self.keep_queued(out, channel, text);
        }
        Silenced { left, waited_for }
    }

    /// The server stores `edit`, by `me`, as message `id`: a deletion of the
    /// message it edits that waits here takes it back too. `sealed`: the
    /// server wasn't told who sent it, so nor may that deletion say so
    /// unasked. `said`: it is stored with its words, which stand should the
    /// deletion not go through.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn name_in_deletion(
        &mut self,
        out: &mut Out,
        me: &PublicKey,
        channel: Id,
        edit: &Queued,
        id: Id,
        sealed: bool,
        said: bool,
    ) {
        let Some(named) = edit.edits() else { return };
        let reference = moose_e2ee::encryption::message_ref(me, &edit.send_id);
        let queue = self.queues.get_mut(&channel);
        let Some(deletion) = queue.into_iter().flatten().find_map(|o| match o {
            Outgoing::Text(t) if t.deletes.first() == Some(&named) => Some(t),
            _ => None,
        }) else {
            return;
        };
        if said && deletion.edit.as_deref() == edit.as_edit(channel).map(|e| e.edit).as_ref() {
            deletion.edit = None;
        }
        if deletion.deletes.iter().any(|(named, _)| *named == id) {
            let text = deletion.saved();
            return self.keep_queued(out, channel, text);
        }
        if deletion.deletes.len() >= MAX_DELETIONS {
            // The oldest edit: it names a message no app shows.
            let (oldest, _) = deletion.deletes.remove(1);
            deletion.sent_with.remove(&oldest);
        }
        deletion.deletes.push((id, reference));
        if edit.secret > 0 {
            deletion.sent_with.insert(id, edit.secret);
        }
        if sealed && deletion.signing == Signing::Known {
            deletion.signing = Signing::Never;
            deletion.pay = Pay::first(Signing::Never);
        }
        let text = deletion.saved();
        self.keep_queued(out, channel, text);
    }

    /// The edits waiting, in the order they go. Not a deletion, nor an edit of
    /// a message whose deletion waits behind it.
    pub(crate) fn edits_queued(&self) -> Vec<UnsentEdit> {
        self.all()
            .filter_map(|(channel, o)| match o {
                Outgoing::Text(text) if self.deletion_waits(channel, text) => None,
                Outgoing::Text(text) => text.as_edit(channel),
                Outgoing::Control(_) | Outgoing::Pins(..) | Outgoing::NamesKey => None,
            })
            .collect()
    }

    /// The messages whose deletion still waits, by channel and id.
    pub(crate) fn deletions_queued(&self) -> Vec<(Id, u64)> {
        self.all()
            .filter_map(|(channel, o)| match o {
                Outgoing::Text(t) => t.deletes.first().map(|(id, _)| (channel, *id)),
                _ => None,
            })
            .collect()
    }

    /// When the oldest text was written of those waiting in the channels that
    /// `reads` picks, Unix ms.
    pub(crate) fn oldest_text_at(&self, reads: impl Fn(Id) -> bool) -> Option<u64> {
        let waits = |o: &Outgoing| match o {
            Outgoing::Text(t) => Some(t.queued_at.saturating_mul(1_000)),
            _ => None,
        };
        let waiting = |(&id, queue): (&Id, &VecDeque<Outgoing>)| {
            let first = queue.iter().filter_map(waits).min()?;
            reads(id).then_some(first)
        };
        self.queues.iter().filter_map(waiting).min()
    }

    /// Takes the message that tells keys from the head of what is queued in
    /// `channel`, if that is one.
    pub(crate) fn take_telling(&mut self, channel: Id) -> Option<pb::Content> {
        let queue = self.queues.get_mut(&channel)?;
        match queue.pop_front_if(|next| told_keys::is_telling(next))? {
            Outgoing::Control(content) => Some(content),
            _ => None,
        }
    }

    /// Takes all that waits in `channel` but for an item with the server now,
    /// and answers the texts of it.
    pub(crate) fn take_unsent(&mut self, out: &Out, channel: Id) -> Vec<Queued> {
        let from = usize::from(self.with_server(out, channel));
        let Some(queue) = self.queues.get_mut(&channel) else {
            return Vec::new();
        };
        let from = from.min(queue.len());
        let taken = queue.split_off(from).into_iter();
        taken
            .filter_map(|item| match item {
                Outgoing::Text(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    /// As [`Outbox::take_unsent`], in every channel.
    pub(crate) fn take_all_unsent(&mut self, out: &Out) -> Vec<(Id, Queued)> {
        let sending: BTreeSet<Id> = out
            .requests
            .pending_requests()
            .filter_map(|p| match p {
                Pending::Send { channel, .. } => Some(*channel),
                _ => None,
            })
            .collect();
        let mut taken = Vec::new();
        for (&id, queue) in &mut self.queues {
            let keep = usize::from(sending.contains(&id)).min(queue.len());
            for item in queue.drain(keep..) {
                if let Outgoing::Text(text) = item {
                    taken.push((id, text));
                }
            }
        }
        taken
    }

    /// Takes all that waits, in every channel, what is with the server too,
    /// and answers the texts the person wrote.
    pub(crate) fn take_all_written(&mut self) -> Vec<(Id, Queued)> {
        let mut written = Vec::new();
        for (&id, queue) in &mut self.queues {
            for item in queue.drain(..) {
                if let Outgoing::Text(text) = item {
                    written.push((id, text));
                }
            }
        }
        written
    }

    /// The connection closed: texts and pin changes wait for the next one.
    pub(crate) fn queues_disconnected(&mut self) {
        for queue in self.queues.values_mut() {
            // A pin change goes as made: the whole list, sent again.
            queue.retain(|o| matches!(o, Outgoing::Text(_) | Outgoing::Pins(..)));
        }
    }

    /// The texts waiting in `channel`, as they are saved.
    pub(crate) fn saved_texts(&self, channel: Id) -> Vec<pb::QueuedText> {
        self.in_channel(channel)
            .filter_map(|o| match o {
                Outgoing::Text(text) => Some(text.saved()),
                // A pin change still queued isn't kept across a restart: the
                // moderator makes it again.
                Outgoing::Control(_) | Outgoing::Pins(..) | Outgoing::NamesKey => None,
            })
            .collect()
    }

    /// Forgets what waits in `channel`, of which the saved state says what
    /// waits.
    pub(crate) fn remove_channel(&mut self, channel: Id) {
        self.queues.remove(&channel);
    }
}

#[cfg(test)]
mod tests {
    use moose_proto::v1::client_frame::Request;

    use super::*;

    /// A send of `channel` that the server has or is about to.
    fn with_the_server(out: &mut Out, channel: Id) {
        let pending = Pending::Send {
            channel,
            slot: channel,
            send_id: Vec::new(),
            hash: [0; 32],
            paid: Vec::new(),
            repeat: false,
            emptied: false,
            names_key: None,
        };
        out.ask(pending, Request::GetHead(pb::GetHead::default()));
    }

    fn bodies(texts: &[(Id, Queued)]) -> Vec<(Id, &str)> {
        texts.iter().map(|(ch, t)| (*ch, t.body())).collect()
    }

    /// What is taken out of the queues spares the oldest item of a channel
    /// that has a send with the server, and no other.
    #[test]
    fn what_empties_the_queues_spares_the_item_with_the_server_alone() {
        let mut out = Out::default();
        let mut outbox = Outbox::default();
        for channel in [2, 1] {
            for body in ["first", "second", "third"] {
                outbox.push(channel, Outgoing::Text(Queued::text(body)));
            }
            outbox.push(channel, Outgoing::Control(pb::Content::default()));
        }
        with_the_server(&mut out, 2);

        let second = |t: &Queued| t.body() == "second";
        assert!(matches!(
            outbox.drop_queued(&mut out, 1, second),
            Dropped::Some
        ));
        assert!(matches!(
            outbox.drop_queued(&mut out, 1, second),
            Dropped::Nothing
        ));
        // The head of channel 2 stays though it is picked.
        assert!(matches!(
            outbox.drop_queued(&mut out, 2, |t| t.body() == "first"),
            Dropped::Nothing
        ));
        assert_eq!(outbox.take_queued().len(), 1);

        let taken = outbox.take_all_unsent(&out);
        let all = [(1, "first"), (1, "third"), (2, "second"), (2, "third")];
        assert_eq!(bodies(&taken), all);
        assert_eq!(outbox.waiting_channels().collect::<Vec<_>>(), [2]);
        assert_eq!(outbox.channels().collect::<Vec<_>>(), [1, 2]);
        assert!(outbox.take_unsent(&out, 2).is_empty());
        let front = outbox.front(2);
        assert!(matches!(front, Some(Outgoing::Text(t)) if t.body() == "first"));

        // Who was removed gets back what is with the server too.
        let written = outbox.take_all_written();
        assert_eq!(bodies(&written), [(2, "first")]);
        assert_eq!(outbox.waiting_channels().count(), 0);
    }
}
