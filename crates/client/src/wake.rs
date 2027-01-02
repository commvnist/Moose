//! Waking closed apps: the tags this device leaves with the server, and the
//! ones it names for what it wrote.
//!
//! What a tag is for the server isn't told, nor, in the community, who wakes:
//! a text that went without a name has its tags named some seconds later, paid
//! with a token. Who wrote one signed in is known, and wakes at once. The rules
//! are in [`rules`]; the engine's part is in `engine/wake.rs`.

pub(crate) mod rules;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use moose_core::community::Id;
use moose_core::wake::{self, Left, Needs};
use moose_proto::v1::{self as pb, client_frame::Request};

use crate::out::{Clock, Out};
use crate::{Pending, random_below};
use rules::Naming;
pub use rules::{Choice, Level, Wanted};

/// How long after a text that went without a name its tags are named, at least
/// and at most (ms): the server isn't to tell by the time alone that both are
/// one device's.
const AFTER_MS: (u64, u64) = (2_000, 8_000);
/// How long it is tried (ms): somebody woken later wouldn't know for what.
const TRIED_MS: u64 = 10 * 60 * 1000;
/// How soon it is tried again where no token is to be had yet (ms).
pub(crate) const AGAIN_MS: u64 = 15_000;
/// The same where it is on its way.
pub(crate) const FETCHED_MS: u64 = 1_000;
/// How often the server may refuse one before it is let be.
const REFUSALS: u8 = 3;
/// How often on one connection a device changes what it left before it waits for
/// the next: as two at once would change it back and forth.
const CHANGES: u32 = 8;

/// A text whose tags are to be named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Waking {
    pub(crate) channel: Id,
    thread: u64,
    pub(crate) naming: Naming,
    /// When the server stored it.
    pub(crate) at: u64,
    /// It went without a name, and so does this.
    pub(crate) sealed: bool,
    due: u64,
    until: u64,
    refusals: u8,
}

/// One engine's wakes.
#[derive(Default)]
pub(crate) struct Wake {
    /// Texts of which nobody was woken yet.
    texts: Vec<Waking>,
    /// What this device wants to leave, once the app said.
    wants: Option<BTreeSet<Left>>,
    /// What it has left, as far as the server said on this connection.
    stands: Option<BTreeSet<Left>>,
    /// What it asked the server to have, until that answers.
    asked: Option<BTreeSet<Left>>,
    changes: u32,
}

impl Wake {
    // -- What this device leaves ---------------------------------------------

    /// What it is to leave from now on, of all spaces.
    pub(crate) fn leave(&mut self, wants: BTreeSet<Left>) {
        self.wants = Some(wants);
        self.changes = 0;
    }

    /// Asks for what isn't as it is to be. What stands isn't known on a new
    /// connection: whether it is that is asked first, by what names all of it.
    pub(crate) fn leave_due(&mut self, out: &mut Out) {
        let Some(wants) = self.wants.as_ref() else {
            return;
        };
        if self.asked.is_some() || self.stands.as_ref() == Some(wants) || self.changes >= CHANGES {
            return;
        }
        self.changes += 1;
        let stands = self.stands.as_ref().unwrap_or(wants);
        let request = pb::SetTags {
            before: wake::digest(stands).to_vec(),
            add: wants.difference(stands).map(written).collect(),
            drop: (stands.iter())
                .filter(|one| !wants.iter().any(|w| w.tag == one.tag))
                .map(|one| one.tag.to_vec())
                .collect(),
        };
        self.asked = Some(wants.clone());
        out.ask(Pending::SetTags, Request::SetTags(request));
    }

    /// The server did, or says what stands. Whether it can be read.
    pub(crate) fn left(&mut self, set: pb::TagsSet) -> bool {
        let asked = self.asked.take();
        if set.kept {
            self.stands = asked;
            return true;
        }
        self.stands = set.stands.iter().map(read).collect();
        self.stands.is_some()
    }

    /// The server refused it: no other try on this connection.
    pub(crate) fn not_left(&mut self) {
        self.asked = None;
        self.changes = CHANGES;
    }

    /// The connection is gone: what was being named on it is named again.
    pub(crate) fn disconnected(&mut self, lost: Vec<Waking>) {
        self.stands = None;
        self.asked = None;
        self.changes = 0;
        self.texts.extend(lost);
    }

    // -- What this device wrote ----------------------------------------------

    /// A text in `thread` of `channel` was stored `at`, in place of others
    /// there that still wait where one request can name all.
    pub(crate) fn sent(
        &mut self,
        clock: Clock,
        (channel, thread): (Id, u64),
        naming: Naming,
        at: u64,
        sealed: bool,
    ) {
        if naming.who.is_empty() {
            return;
        }
        let (least, most) = AFTER_MS;
        let after = match sealed {
            true => least + random_below(most - least),
            false => 0,
        };
        if sealed
            && let Some(before) = (self.texts.iter_mut())
                .find(|w| w.sealed && (w.channel, w.thread) == (channel, thread))
            && before.naming.who.union(&naming.who).count() <= wake::MOST_NAMED
        {
            before.naming.who.extend(naming.who);
            before.naming.shows = before.naming.shows.max(naming.shows);
            before.at = before.at.max(at);
            return;
        }
        // What a request has to say together, it says in the first.
        let (texts, named): (Vec<_>, Vec<_>) =
            (naming.who.into_iter()).partition(|(_, who)| who.is_of_texts());
        let who: Vec<_> = texts.into_iter().chain(named).collect();
        for part in who.chunks(wake::MOST_NAMED) {
            self.texts.push(Waking {
                channel,
                thread,
                naming: Naming {
                    shows: naming.shows,
                    who: part.iter().copied().collect(),
                },
                at,
                sealed,
                due: clock.now_ms + after,
                until: clock.now_ms + TRIED_MS,
                refusals: 0,
            });
        }
    }

    /// Names all that waits now: the app may be closed the next moment.
    pub(crate) fn hurry(&mut self) {
        self.texts.iter_mut().for_each(|text| text.due = 0);
    }

    /// The texts whose turn it is, which are no longer kept here.
    pub(crate) fn due(&mut self, clock: Clock) -> Vec<Waking> {
        let now = clock.now_ms;
        self.texts.retain(|text| text.until > now);
        let (due, rest) = std::mem::take(&mut self.texts)
            .into_iter()
            .partition(|text| text.due <= now);
        self.texts = rest;
        due
    }

    /// `text` can't be named for `wait` ms yet.
    pub(crate) fn later(&mut self, clock: Clock, mut text: Waking, wait: u64) {
        text.due = clock.now_ms + wait;
        self.texts.push(text);
    }

    /// The server didn't wake for `text`.
    pub(crate) fn refused(&mut self, clock: Clock, mut text: Waking) {
        text.refusals += 1;
        if text.refusals < REFUSALS {
            self.later(clock, text, AGAIN_MS);
        }
    }

    /// When [`Wake::due`] has something next.
    pub(crate) fn wakeup(&self) -> Option<u64> {
        self.texts.iter().map(|text| text.due).min()
    }
}

/// `text` where the right to name people can't be had: who hears of every text
/// is woken all the same.
pub(crate) fn unnamed(mut text: Waking) -> Option<Waking> {
    text.naming.shows = Needs::Text;
    text.naming.who.retain(|(_, who)| who.is_of_texts());
    (!text.naming.who.is_empty()).then_some(text)
}

#[cfg(test)]
impl Waking {
    pub(crate) fn of_nobody() -> Self {
        Self {
            channel: 1,
            thread: 0,
            naming: Naming {
                shows: Needs::Text,
                who: Default::default(),
            },
            at: 0,
            sealed: false,
            due: 0,
            until: 0,
            refusals: 0,
        }
    }
}

fn written(left: &Left) -> pb::WakeTag {
    pb::WakeTag {
        tag: left.tag.to_vec(),
        needs: left.needs.number().into(),
        urgent: left.urgent,
        period: left.period,
    }
}

fn read(tag: &pb::WakeTag) -> Option<Left> {
    Some(Left {
        tag: tag.tag.as_slice().try_into().ok()?,
        needs: Needs::of(tag.needs)?,
        urgent: tag.urgent,
        period: tag.period,
    })
}
