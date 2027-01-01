//! One channel's message state: what has been shown, opened, pinned and
//! deleted, and what still has to be read there.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_e2ee::encryption::Opened;
use moose_proto::v1 as pb;

use crate::{Id, ThreadRef};

/// The most recently opened messages whose body ids a snapshot keeps
/// (about 200 KiB), so a reload still shows a message once.
pub(crate) const OPENED_KEPT: usize = 4096;

/// A channel's messages: what waits to be read, and what was shown.
#[derive(Default)]
pub(crate) struct ChannelMessages {
    /// The longest run of rows read that show nothing: from below the first
    /// id down to the second.
    pub(super) empty: Option<(u64, u64)>,
    /// Messages that arrived before the group could open them.
    pub(super) early: Vec<pb::StoredMessage>,
    /// Messages that came after a change they were written before, to be read
    /// from the server's history ([`super::Messages::ask_late`]).
    pub(super) late: BTreeSet<u64>,
    /// The group carrying the channel follows the log; its history was
    /// asked for.
    pub(super) ready: bool,
    /// Its newest messages came since.
    pub(super) newest_read: bool,
    /// Whether those were all it has.
    pub(super) whole: Option<bool>,
    /// When the newest message here was stored, in any thread, as far as this
    /// device heard.
    pub(super) written_at: u64,
    /// The last text the server refused, for which the log was fetched.
    pub(super) refused: Option<Vec<u8>>,
    /// Message ids already shown.
    pub(super) seen: BTreeSet<u64>,
    /// The ids of the messages opened ([`Opened::body_id`]), each with the
    /// stored message it was first opened as, so one the server stores or
    /// sends again under another id is shown once.
    pub(super) opened: BTreeMap<[u8; 32], FirstOpening>,
    /// The pin list shown: its message id and its pins.
    pub(super) pins: Option<(u64, Vec<ThreadRef>)>,
    /// Up to which message this device heard of every deletion here, in
    /// any thread; None while it has read nothing here that one could name.
    pub(super) heard_deletions: Option<u64>,
    /// It heard of every deletion from this message up to `heard_deletions`;
    /// one before it may name an older message, fetched by id.
    pub(super) deletions_from: u64,
    /// It heard of them all on this connection, so each that arrives moves
    /// `heard_deletions` on.
    pub(super) deletions_caught_up: bool,
    /// The deletions made while this device was away are asked for: an edit
    /// waits for them, as its message may be among those deleted.
    pub(super) asking_deletions: bool,
}

/// What groups and divergence read and change of a channel's messages, which
/// are lent them until Phase 3 of the modularization converts those two.
impl ChannelMessages {
    pub(crate) fn ready(&self) -> bool {
        self.ready
    }

    pub(crate) fn asking_deletions(&self) -> bool {
        self.asking_deletions
    }

    /// Whether the newest messages were all it has.
    pub(crate) fn whole(&self) -> Option<bool> {
        self.whole
    }

    pub(crate) fn set_whole(&mut self, whole: bool) {
        self.whole = Some(whole);
    }

    /// When the newest message here was stored, as far as this device heard.
    pub(crate) fn written_at(&self) -> u64 {
        self.written_at
    }

    /// The highest number shown.
    pub(crate) fn newest_seen(&self) -> Option<u64> {
        self.seen.iter().max().copied()
    }

    /// The messages opened here, as they were first.
    pub(crate) fn openings(&self) -> impl Iterator<Item = &FirstOpening> {
        self.opened.values()
    }

    pub(crate) fn openings_mut(&mut self) -> impl Iterator<Item = &mut FirstOpening> {
        self.opened.values_mut()
    }

    /// The numbers the old hub gave mean other messages now, or none: what
    /// was read by them is read anew.
    pub(crate) fn forget_numbers(&mut self) {
        self.seen.clear();
        self.early.clear();
        self.late.clear();
        self.empty = None;
        self.pins = None;
        // One in step already begins anew.
        (self.ready, self.newest_read, self.whole) = (false, false, None);
        (self.asking_deletions, self.deletions_caught_up) = (false, false);
        if let Some(heard) = &mut self.heard_deletions {
            (*heard, self.deletions_from) = (0, 0);
        }
    }
}

/// What tests set and look at.
#[cfg(test)]
impl ChannelMessages {
    pub(crate) fn set_ready(&mut self, ready: bool) {
        self.ready = ready;
    }

    pub(crate) fn set_newest_read(&mut self, read: bool) {
        self.newest_read = read;
    }

    pub(crate) fn seen(&self) -> &BTreeSet<u64> {
        &self.seen
    }

    pub(crate) fn seen_mut(&mut self) -> &mut BTreeSet<u64> {
        &mut self.seen
    }

    pub(crate) fn early(&self) -> &[pb::StoredMessage] {
        &self.early
    }

    pub(crate) fn early_mut(&mut self) -> &mut Vec<pb::StoredMessage> {
        &mut self.early
    }

    pub(crate) fn late_mut(&mut self) -> &mut BTreeSet<u64> {
        &mut self.late
    }

    pub(crate) fn empty_rows(&self) -> Option<(u64, u64)> {
        self.empty
    }

    pub(crate) fn heard_deletions(&self) -> Option<u64> {
        self.heard_deletions
    }

    pub(crate) fn deletions_from(&self) -> u64 {
        self.deletions_from
    }

    pub(crate) fn set_heard(&mut self, up_to: Option<u64>, from: u64) {
        (self.heard_deletions, self.deletions_from) = (up_to, from);
    }

    pub(crate) fn set_deletions_from(&mut self, from: u64) {
        self.deletions_from = from;
    }

    pub(crate) fn deletions_caught_up(&self) -> bool {
        self.deletions_caught_up
    }
}

/// A message opened: its number and ref, and the first and the last stay
/// (`pb::Stay::since`) it was opened in under that number.
pub(crate) struct FirstOpening {
    pub(crate) id: u64,
    pub(crate) reference: Option<[u8; 16]>,
    pub(crate) since: u64,
    pub(crate) last: u64,
}

impl FirstOpening {
    pub(crate) fn of(o: &Opened, id: u64, stay: u64) -> Self {
        Self {
            id,
            reference: Some(moose_e2ee::encryption::message_ref(&o.identity, &o.nonce)),
            since: stay,
            last: stay,
        }
    }
}

/// Notes message `opening` of `channel`, whose signed body is `body`, among
/// the openings a snapshot keeps, and whether it is shown: unless that body
/// was opened before as another stored message. The same stored message again
/// is shown again, as when a reload reads it anew; within one run of the
/// engine `seen` keeps it from coming here twice.
pub(crate) fn first_opening(
    ch: &mut ChannelMessages,
    recent: &mut VecDeque<(Id, [u8; 32])>,
    channel: Id,
    body: [u8; 32],
    opening: FirstOpening,
) -> bool {
    match ch.opened.entry(body) {
        std::collections::btree_map::Entry::Occupied(mut first) => {
            let first = first.get_mut();
            if first.id != opening.id {
                return false;
            }
            if first.reference.is_none() || first.since == u64::MAX {
                *first = opening;
            } else {
                first.last = opening.last;
            }
            true
        }
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(opening);
            if recent.len() == OPENED_KEPT {
                recent.pop_front();
            }
            recent.push_back((channel, body));
            true
        }
    }
}
