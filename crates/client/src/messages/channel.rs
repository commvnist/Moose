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
    pub(crate) empty: Option<(u64, u64)>,
    /// Messages that arrived before the group could open them.
    pub(crate) early: Vec<pb::StoredMessage>,
    /// Messages that came after a change they were written before, to be read
    /// from the server's history ([`super::Messages::ask_late`]).
    pub(crate) late: BTreeSet<u64>,
    /// The group carrying the channel follows the log; its history was
    /// asked for.
    pub(crate) ready: bool,
    /// Its newest messages came since.
    pub(crate) newest_read: bool,
    /// Whether those were all it has.
    pub(crate) whole: Option<bool>,
    /// When the newest message here was stored, in any thread, as far as this
    /// device heard.
    pub(crate) written_at: u64,
    /// The last text the server refused, for which the log was fetched.
    pub(crate) refused: Option<Vec<u8>>,
    /// Message ids already shown.
    pub(crate) seen: BTreeSet<u64>,
    /// The ids of the messages opened ([`Opened::body_id`]), each with the
    /// stored message it was first opened as, so one the server stores or
    /// sends again under another id is shown once.
    pub(crate) opened: BTreeMap<[u8; 32], FirstOpening>,
    /// The pin list shown: its message id and its pins.
    pub(crate) pins: Option<(u64, Vec<ThreadRef>)>,
    /// Up to which message this device heard of every deletion here, in
    /// any thread; None while it has read nothing here that one could name.
    pub(crate) heard_deletions: Option<u64>,
    /// It heard of every deletion from this message up to `heard_deletions`;
    /// one before it may name an older message, fetched by id.
    pub(crate) deletions_from: u64,
    /// It heard of them all on this connection, so each that arrives moves
    /// `heard_deletions` on.
    pub(crate) deletions_caught_up: bool,
    /// The deletions made while this device was away are asked for: an edit
    /// waits for them, as its message may be among those deleted.
    pub(crate) asking_deletions: bool,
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
