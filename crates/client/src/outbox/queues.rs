//! The queues: what waits to be sealed and sent in each channel, oldest first.
//!
//! What a channel's oldest item is with the server for ([`Pending::Send`]),
//! it stays in its queue until that is answered.

use std::collections::VecDeque;

use moose_core::community::Id;

use super::Outbox;
use crate::{Outgoing, Queued};

impl Outbox {
    /// Puts `item` behind what waits in `channel`.
    pub(crate) fn push(&mut self, channel: Id, item: Outgoing) {
        self.queues.entry(channel).or_default().push_back(item);
    }

    /// Puts `item` before what waits in `channel`.
    pub(crate) fn push_front(&mut self, channel: Id, item: Outgoing) {
        self.queues.entry(channel).or_default().push_front(item);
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
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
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
}
