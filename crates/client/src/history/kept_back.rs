//! Whether the server keeps a removal from another member.
//!
//! An entry that took something away counts here from ten minutes after it
//! was made: an app that is connected has it within seconds, and one that
//! isn't says nothing. A device that names an older head after that is sent
//! the entries it lacks, by one of those who see it. Where it names an older
//! one again though it had two minutes to catch up, the server keeps them
//! from it, and the app says so until that device names a head at or past the
//! entry.
//!
//! Only what a device names counts, never its silence: who is offline or
//! slow is no reason. Nor does anything while the server itself lacks changes
//! this device holds, as one put back to a backup does.
//!
//! A member whose app was changed can name an old head for as long as they
//! like, which looks the same as a server that hides the rest: then the
//! notice stands, with their name alone. Nobody can bring about that it names
//! somebody else, as each device signs what it names.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::community::{Hash, Id, entry_hash};
use moose_core::gossip::{self, ATTESTED_AHEAD_SECONDS};
use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, Signed};

use crate::accounts::brings_ahead;
use crate::out::Out;
use crate::{Event, decode_entry};

use super::{Around, History};

/// How long after an entry was made everybody connected has it.
const COUNTS_AFTER_SECONDS: u64 = 10 * 60;
/// Of those who see a device lack entries, this many send them, each this
/// long (ms) after the one before and only where none did: in a large community
/// one old head must not bring an answer from everybody.
const TELLERS: usize = 6;
const TURN_MS: u64 = 5_000;
/// How long a device has to catch up once it was seen to lack an entry: two
/// minutes after the last who may send it did.
pub(crate) const MENDS_SECONDS: u64 = 2 * 60 + TELLERS as u64 * TURN_MS / 1000;
/// How long after that it is sent the entries again, if it still lacks them.
const AGAIN_SECONDS: u64 = 60 * 60;

/// What a device named as the newest entry it holds.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Named {
    pub(crate) who: PublicKey,
    pub(crate) device: PublicKey,
    pub(crate) sequence: u64,
    pub(crate) hash: Hash,
    /// When, by the server's clock.
    pub(crate) at: u64,
    /// When, by the device's own.
    pub(crate) signed_at: u64,
    /// A message names the newest entry it has room for, an attestation the
    /// newest.
    pub(crate) in_message: bool,
}

/// A device that lacks an entry that took something away.
#[derive(Clone, Copy, Debug)]
struct Behind {
    who: PublicKey,
    /// The head it named last; none where this log holds another entry there.
    holds: Option<u64>,
    /// The newest it lacks of those that count.
    lacks: u64,
    /// From when on naming an older head shows that the server hides it (by
    /// the server's clock).
    mends_by: u64,
    /// When this device sends it the entries (ms), and in which channel.
    sends_at: Option<(u64, Id)>,
    /// When it may be sent them again (by the server's clock).
    again_at: u64,
    /// The person is told.
    shown: bool,
}

/// What this device watches of others' heads. It outlives a connection, and
/// is made anew with the engine.
#[derive(Debug, Default)]
pub(crate) struct Watch {
    /// The entries that took something away, with when each was made: the
    /// newest that counted as the last was added, and those after it.
    took: VecDeque<(u64, u64)>,
    /// Whose each device is that named a head of this log, and the furthest
    /// it named.
    named: BTreeMap<PublicKey, (PublicKey, u64)>,
    behind: BTreeMap<PublicKey, Behind>,
}

impl Watch {
    /// The log took in the entry at `sequence`, made at `made_at`.
    fn took(&mut self, sequence: u64, made_at: u64) {
        self.took.push_back((sequence, made_at));
        while (self.took.get(1))
            .is_some_and(|(_, at)| at.saturating_add(COUNTS_AFTER_SECONDS) <= made_at)
        {
            self.took.pop_front();
        }
    }

    /// The newest entry that counts at `at`.
    fn counts(&self, at: u64) -> Option<u64> {
        let old = |(_, made): &&(u64, u64)| made.saturating_add(COUNTS_AFTER_SECONDS) <= at;
        self.took.iter().rev().find(old).map(|(s, _)| *s)
    }
}

/// How many of `others`, who see `device` too, send it the entries before
/// `me` does.
fn turn<'a>(
    me: &PublicKey,
    device: &PublicKey,
    others: impl Iterator<Item = &'a PublicKey>,
) -> usize {
    let far = |who: &PublicKey| -> [u8; 32] {
        let (who, device) = (who.as_bytes(), device.as_bytes());
        std::array::from_fn(|i| who[i] ^ device[i])
    };
    let mine = far(me);
    others.filter(|who| *who != me && far(who) < mine).count()
}

impl History {
    /// The log took in an entry; `took_away` where it moved
    /// [`Community::rights`](moose_core::community::Community::rights).
    pub(crate) fn watch_entry(
        &mut self,
        around: &Around<'_>,
        sequence: u64,
        made_at: u64,
        took_away: bool,
    ) {
        if sequence == 0 {
            self.watch = Watch::default();
        }
        if took_away {
            self.watch.took(sequence, made_at);
            // Who is gone, or a device that is, is waited for no longer.
            let whose = around.whose();
            let watch = &mut self.watch;
            watch.behind.retain(|device, b| whose.lists(&b.who, device));
            watch
                .named
                .retain(|device, (who, _)| whose.lists(who, device));
        }
    }

    /// Forgets who was behind: the server lacked what they do.
    pub(crate) fn watch_anew(&mut self, out: &mut Out) {
        let shown = self.watch.behind.values().any(|b| b.shown);
        self.watch.behind.clear();
        if shown {
            out.tell(Event::CommunityChanged);
        }
    }

    /// Another device named its head. Whether it is to be sent the entries it
    /// lacks: then [`History::send_in_turn`] follows.
    pub(crate) fn head_named(&mut self, around: &Around<'_>, out: &mut Out, n: &Named) -> bool {
        if n.device == around.device || !around.whose().lists(&n.who, &n.device) {
            return false;
        }
        let log = &around.replay.log;
        let held = usize::try_from(n.sequence).ok().and_then(|i| log.get(i));
        // One further on is caught up with, and says more once it is here.
        let Some(held) = held else {
            return false;
        };
        let holds = (entry_hash(held) == n.hash).then_some(n.sequence);
        if let Some(head) = holds {
            let named = self.watch.named.entry(n.device).or_insert((n.who, 0));
            named.1 = head.max(named.1);
        }
        let furthest = self.watch.named.get(&n.device).map(|(_, head)| *head);
        if (self.watch.behind.get(&n.device)).is_some_and(|b| furthest >= Some(b.lacks)) {
            let ended = self.watch.behind.remove(&n.device);
            if ended.is_some_and(|b| b.shown) {
                out.tell(Event::CommunityChanged);
            }
        }
        // What it held once it holds still, whatever it says later.
        let lacks = (self.watch.counts(n.at)).filter(|&newest| furthest < Some(newest));
        let Some(lacks) = lacks else {
            return false;
        };
        if let Some(head) = holds {
            if n.in_message && !gossip::message_lacks(log, head, lacks) {
                return false;
            }
            // An app whose clock is slow lets such an entry wait.
            let next = usize::try_from(head + 1).ok().and_then(|i| log.get(i));
            let next = next.and_then(decode_entry).and_then(|e| e.change);
            if next.is_some_and(|c| brings_ahead(&c, n.signed_at)) {
                return false;
            }
        }
        let now = around.server_now();
        let Some(b) = self.watch.behind.get_mut(&n.device) else {
            let new = Behind {
                who: n.who,
                holds,
                lacks,
                mends_by: now.saturating_add(MENDS_SECONDS),
                sends_at: None,
                again_at: now.saturating_add(AGAIN_SECONDS),
                shown: false,
            };
            self.watch.behind.insert(n.device, new);
            return holds.is_some();
        };
        b.holds = holds;
        b.lacks = lacks.max(b.lacks);
        let again = now >= b.again_at;
        if again {
            b.again_at = now.saturating_add(AGAIN_SECONDS);
        }
        if n.at >= b.mends_by && !b.shown {
            b.shown = true;
            out.tell(Event::CommunityChanged);
        }
        again && holds.is_some()
    }

    /// Has `device` be sent what it lacks in `channel`, where nobody whose
    /// turn is before this one's did. `see_it` are the members who can see
    /// too what it lacks.
    pub(crate) fn send_in_turn(
        &mut self,
        around: &Around<'_>,
        device: PublicKey,
        channel: Id,
        see_it: &BTreeSet<PublicKey>,
    ) {
        let Some(b) = self.watch.behind.get_mut(&device) else {
            return;
        };
        let others = see_it.iter().filter(|who| **who != b.who);
        let turn = turn(&around.me, &device, others);
        let at = around.clock.now_ms + turn as u64 * TURN_MS;
        b.sends_at = (turn < TELLERS).then_some((at, channel));
    }

    /// Another device sent `entries` to whoever lacks them: this one needn't.
    pub(crate) fn entries_told(&mut self, entries: &[Signed]) {
        if self.watch.behind.values().all(|b| b.sends_at.is_none()) {
            return;
        }
        let at = |e: Option<&Signed>| e.and_then(decode_entry).map(|e| e.sequence);
        let (Some(first), Some(last)) = (at(entries.first()), at(entries.last())) else {
            return;
        };
        for b in self.watch.behind.values_mut() {
            if b.holds.is_some_and(|h| first <= h + 1 && h < last) {
                b.sends_at = None;
            }
        }
    }

    /// The devices to be sent now what they lack: each with the channel, and
    /// what goes there.
    pub(crate) fn sends_lacking(
        &mut self,
        around: &Around<'_>,
    ) -> Vec<(PublicKey, Id, pb::Content)> {
        if !around.session.signed_in() || !around.session.member() {
            return Vec::new();
        }
        let now_ms = around.clock.now_ms;
        let log = &around.replay.log;
        let due = self.watch.behind.iter_mut().filter_map(|(device, b)| {
            let (_, channel) = b.sends_at.take_if(|(at, _)| now_ms >= *at)?;
            let entries = gossip::answer(log, b.holds?, log.len() as u64);
            // One too long for a message is the server's to give.
            if entries.is_empty() {
                return None;
            }
            let delivery = pb::content::Kind::EntriesDelivery(pb::EntriesDelivery { entries });
            let content = pb::Content {
                kind: Some(delivery),
            };
            Some((*device, channel, content))
        });
        due.collect()
    }

    /// When the next of them is sent (ms).
    pub(crate) fn watch_wakeup(&self, around: &Around<'_>) -> Option<u64> {
        if !around.session.signed_in() || !around.session.member() {
            return None;
        }
        let sends = self.watch.behind.values().filter_map(|b| b.sends_at);
        sends.map(|(at, _)| at).min()
    }

    /// The members from whom the server keeps what took something away.
    pub(crate) fn kept_from(&self, around: &Around<'_>) -> BTreeSet<PublicKey> {
        let whose = around.whose();
        let shown = self.watch.behind.iter().filter(|(_, b)| b.shown);
        shown
            .filter(|(device, b)| whose.lists(&b.who, device))
            .map(|(_, b)| b.who)
            .collect()
    }

    /// Whether what `device` sends was asked for on this connection.
    pub(crate) fn awaits_entries_of(&self, device: &PublicKey) -> bool {
        self.gossip.awaits(device)
    }
}

/// When a stored attestation dated `created_at` was made at the earliest: the
/// server takes one dated that far ahead.
pub(crate) fn stored_at(created_at: u64) -> u64 {
    created_at.saturating_sub(ATTESTED_AHEAD_SECONDS)
}
