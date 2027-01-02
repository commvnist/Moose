//! A new beginning: the owner, or the deputy they named, says that the log counts from here on, though it
//! lacks changes made before the server was put back to an older state
//! ([`pb::NewBeginning`]).
//!
//! A server can go back whenever it likes, and so could undo a ban or hand the
//! community to somebody who lost it. So an app whose own log parts from the
//! server's goes over to that one only by such a statement, judged by what the
//! app itself knows ([`Community::word_on`]): who signed it may say so
//! in the newest state the app holds, by a device and by a password or recovery
//! key that are theirs there, and the statement names that state. It
//! is an entry like any other, so it stands for the one log it is in, and at
//! one place there.
//!
//! What a statement takes to count is asked here alone: in [`begin_anew`] for
//! every log that holds one, and in [`word_on`] besides for an app whose log
//! parts.
//!
//! [`begin_anew`]: Community::begin_anew
//! [`word_on`]: Community::word_on

use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::sync::Arc;

use moose_crypto::keys::PublicKey;
use moose_proto::v1::{self as pb, Signed, SpaceKind, community_entry::Change as PbChange};

use super::{Community, Context, Effect, EntryError, Hash, entry_hash, open_entry};

/// The most entries one statement names.
pub const KNOWN_IN_ONE: usize = 400;
/// The most statements a server takes in a day.
pub const IN_A_DAY: usize = 40;

/// A new beginning in a log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Begun {
    pub sequence: u64,
    pub by: PublicKey,
    pub device: PublicKey,
    /// Their password or recovery key, which approved it. Without one no log
    /// holds it.
    pub approver: Option<PublicKey>,
    pub at: u64,
    /// The newest entry the signer knew of what this replaces.
    pub replaces: u64,
    /// The last entry that and this log both hold.
    pub parted: u64,
    /// The entries it replaces, as far as this statement names them. None where
    /// it only says who owns the community or is its deputy.
    pub known: BTreeSet<Hash>,
    /// What shows that, there.
    takes: Option<Box<pb::OwnerSince>>,
}

/// What an owner makes somebody, as [`pb::OwnerSince`] shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Made {
    Owner,
    Deputy,
}

/// What the owner said of a state this app holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Word {
    Nothing,
    /// The log counts, and the owner knew all that this app does.
    Counts(Begun),
    /// The owner said that it counts, without all that this app knows.
    KnewLess(PublicKey),
    /// Somebody said so who is neither the owner nor their deputy by what this
    /// app knows, or by a device, a password or a recovery key that isn't theirs
    /// any more.
    NotTheOwner(PublicKey),
}

impl Community {
    /// The new beginnings in this log, oldest first.
    pub fn begun(&self) -> &[Begun] {
        &self.begun
    }

    /// Whether `who` may say that this log counts from here on.
    pub fn may_begin_anew(&self, who: &PublicKey) -> bool {
        match self.kind {
            SpaceKind::Direct => self.is_member(who),
            _ => self.acts_as_owner(who) || self.deputy == Some(*who),
        }
    }

    pub(super) fn begin_anew(
        &mut self,
        cx: &Context,
        c: pb::NewBeginning,
    ) -> Result<Effect, EntryError> {
        let wrong = EntryError::Invalid("this new beginning doesn't say what it replaces");
        if c.replaces_hash.len() != 32
            || c.parted_sequence >= cx.sequence
            || c.replaces_sequence < c.parted_sequence
        {
            return Err(wrong);
        }
        let (known, rest) = c.known.as_chunks::<32>();
        let named = u64::try_from(known.len()).unwrap_or(u64::MAX);
        let last = c.known_after.saturating_add(named);
        let fits = match &c.owner_since {
            Some(_) => known.is_empty(),
            None => (1..=KNOWN_IN_ONE).contains(&known.len()),
        };
        if !rest.is_empty()
            || !fits
            || last > c.replaces_sequence
            || (last == c.replaces_sequence
                && known.last().is_some_and(|hash| *hash != *c.replaces_hash))
        {
            return Err(wrong);
        }
        let becomes = match &c.owner_since {
            Some(since) => {
                let lost = c.parted_sequence + 1..=c.replaces_sequence;
                let shown = self.made_by(&cx.author, since, Some(lost), cx.time);
                Some(shown.ok_or(EntryError::Invalid(
                    "nothing shows that the owner handed you the community or named you their deputy",
                ))?)
            }
            None if self.may_begin_anew(&cx.author) => None,
            None => return Err(EntryError::NotPermitted),
        };
        Arc::make_mut(&mut self.begun).push(Begun {
            sequence: cx.sequence,
            by: cx.author,
            device: cx.device,
            approver: cx.approver,
            at: cx.time,
            replaces: c.replaces_sequence,
            parted: c.parted_sequence,
            known: known.iter().copied().collect(),
            takes: c.owner_since.map(Box::new),
        });
        match becomes {
            None => Ok(Effect::None),
            Some(Made::Deputy) => {
                self.deputy = Some(cx.author);
                self.deputy_changed = cx.sequence;
                Ok(Effect::None)
            }
            Some(Made::Owner) => {
                self.owner_is(&cx.author, cx.time);
                Ok(Effect::AccessChanged)
            }
        }
    }

    /// What `since` shows that the owner here made `who`, by entries numbered as
    /// in `lost`: the owner, or their deputy. Whose devices signed those this log
    /// can't tell: it takes the owner's second signature, by what their password
    /// and recovery key are at `time`, for this community, and `who` themselves. None counts once
    /// this log knows of a later offer or deputy. One that was taken back in what
    /// was lost still looks good here: only an app that knows of that can tell.
    pub fn made_by(
        &self,
        who: &PublicKey,
        since: &pb::OwnerSince,
        lost: Option<RangeInclusive<u64>>,
        time: u64,
    ) -> Option<Made> {
        let (said, from) = open_entry(since.offer.as_ref()?).ok()?;
        let within = |sequence, changed| match &lost {
            Some(lost) => lost.contains(&sequence) && changed < *lost.start(),
            None => sequence > changed,
        };
        let way = PublicKey::from_bytes(&said.approver).ok()?;
        let here = said.root_hash == self.root_hash;
        if !here || !self.acts_as_owner(&from) || !self.is_way(&from, &way, time) {
            return None;
        }
        match said.change? {
            PbChange::Deputy(named) => {
                let counts = since.taken.is_none()
                    && named.member == who.as_bytes()
                    && self.may_own(who, time)
                    && within(said.sequence, self.deputy_changed);
                counts.then_some(Made::Deputy)
            }
            PbChange::SetCommunity(offered) => {
                let (taken, to) = open_entry(since.taken.as_ref()?).ok()?;
                let Some(PbChange::TakeOver(took)) = taken.change else {
                    return None;
                };
                let hands = offered.offer_to.unwrap_or_default();
                let counts = within(said.sequence, self.offer_changed)
                    && { lost.as_ref() }.is_none_or(|lost| lost.contains(&taken.sequence))
                    && said.sequence < taken.sequence
                    && to == *who
                    && hands == who.as_bytes()
                    && took.from == from.as_bytes()
                    && self.offer_stands(&from, &hands, time);
                counts.then_some(Made::Owner)
            }
            _ => None,
        }
    }

    /// What shows that `me` became the owner in `lost`, the entries this log
    /// lacks.
    pub fn owner_since(&self, me: &PublicKey, lost: &[Signed]) -> Option<pb::OwnerSince> {
        let mut offer = None;
        let mut since = None;
        for signed in lost {
            let Ok((entry, author)) = open_entry(signed) else {
                continue;
            };
            match entry.change {
                Some(PbChange::SetCommunity(c)) if c.offer_to.as_deref() == Some(me.as_bytes()) => {
                    offer = Some(signed);
                }
                Some(PbChange::TakeOver(_)) if author == *me => {
                    since = offer.map(|offer| pb::OwnerSince {
                        offer: Some(offer.clone()),
                        taken: Some(signed.clone()),
                    });
                }
                _ => {}
            }
        }
        since
    }

    /// What shows that `me` was named the owner's deputy in `lost`, the entries
    /// this log lacks: the last that names one, where it names them.
    pub fn deputy_since(&self, me: &PublicKey, lost: &[Signed]) -> Option<pb::OwnerSince> {
        let named =
            lost.iter()
                .rev()
                .find_map(|signed| match open_entry(signed).ok()?.0.change? {
                    PbChange::Deputy(named) => Some((signed, named.member)),
                    _ => None,
                });
        let (signed, _) = named.filter(|(_, member)| member == me.as_bytes())?;
        Some(pb::OwnerSince {
            offer: Some(signed.clone()),
            taken: None,
        })
    }

    /// Whether whoever signed `begun`, in another log that goes on with `since`
    /// from where it parts from this one or from before, may say so by this
    /// log's newest state, or as its owner made them the owner or the deputy
    /// after, which takes a password or recovery key that this log knows the
    /// owner by. Neither counts by a device that they took off their account, or
    /// a password or recovery key that they replaced, by what this log knows.
    fn was_owners(&self, theirs: &Self, begun: &Begun, parted: u64, since: &[Signed]) -> bool {
        let who = &begun.by;
        let there = theirs.members.get(who).map(|there| &there.account);
        // Where members go by masks no such thing is asked of anybody.
        let approved = self.masks.is_some() || { begun.approver.as_ref() }
            .is_some_and(|way| self.takes_way(who, way, begun.at, there));
        if !approved || !self.takes_device(who, &begun.device, there) {
            return false;
        }
        if self.may_begin_anew(who) {
            return true;
        }
        let before = usize::try_from(begun.sequence - parted - 1).unwrap_or(usize::MAX);
        let since = &since[..before.min(since.len())];
        let said = { theirs.begun.iter() }
            .filter(|b| b.by == *who && b.sequence > parted && b.sequence <= begun.sequence);
        let said: Vec<_> = said.filter_map(|b| b.takes.as_deref().cloned()).collect();
        // By the offer that stands here.
        let takes = |signed: &Signed| {
            open_entry(signed).is_ok_and(|(entry, author)| {
                author == *who && matches!(entry.change, Some(PbChange::TakeOver(_)))
            })
        };
        let took = said.iter().any(|shows| shows.taken.is_some()) || since.iter().any(takes);
        if self.offered_to == Some(*who) && took {
            return true;
        }
        let shown = [self.owner_since(who, since), self.deputy_since(who, since)];
        { said.into_iter().chain(shown.into_iter().flatten()) }
            .any(|shows| self.made_by(who, &shows, None, begun.at).is_some())
    }

    /// What the owner said of this state in `theirs`, a log that parts from
    /// this one and goes on with `since`.
    pub fn word_on(&self, theirs: &Self, since: &[Signed]) -> Word {
        let from = theirs.head_sequence.saturating_sub(since.len() as u64);
        let mut word = Word::Nothing;
        let said = theirs.begun.iter().filter(|b| b.sequence > from);
        for begun in said.filter(|b| !b.known.is_empty()) {
            if !self.was_owners(theirs, begun, from, since) {
                if word == Word::Nothing {
                    word = Word::NotTheOwner(begun.by);
                }
            } else if begun.known.contains(&self.head_hash) {
                return Word::Counts(begun.clone());
            } else {
                word = Word::KnewLess(begun.by);
            }
        }
        word
    }

    /// Whether `known`, a state that was lost, shows that somebody began anew
    /// in this log who wasn't the owner. Its last entry that both hold is the
    /// one numbered `parted`, and `since` is what follows here.
    pub fn misled_by(&self, known: &Self, parted: u64, since: &[Signed]) -> bool {
        let mut said = self.begun.iter().filter(|b| b.sequence > parted);
        said.any(|begun| !known.was_owners(self, begun, parted, since))
    }

    /// Whether the owner knew of the entry with `hash` as they began anew.
    pub fn is_replaced(&self, hash: &Hash) -> bool {
        self.begun.iter().any(|begun| begun.known.contains(hash))
    }
}

/// What the owner signs so that a log counts from here on, which parts from
/// `lost`, all that they know of the other one, after entry `parted`. Each app
/// looks for the last entry of its own log in them, so they name all of it,
/// and what the new beginnings among `lost` replaced in their turn.
pub fn beginnings(parted: u64, lost: &[Signed]) -> Vec<pb::NewBeginning> {
    let Some(last) = lost.last() else {
        return Vec::new();
    };
    let hashes: Vec<Hash> = lost.iter().map(entry_hash).collect();
    let statement = |known_after: u64, known: Vec<u8>| pb::NewBeginning {
        replaces_sequence: parted + lost.len() as u64,
        replaces_hash: entry_hash(last).to_vec(),
        parted_sequence: parted,
        known_after,
        known,
        owner_since: None,
    };
    let earlier = lost
        .iter()
        .filter_map(|signed| match open_entry(signed).ok()?.0.change? {
            PbChange::NewBeginning(c) if !c.known.is_empty() => Some(pb::NewBeginning {
                parted_sequence: c.parted_sequence.min(parted),
                ..c
            }),
            _ => None,
        });
    let own = hashes.chunks(KNOWN_IN_ONE).enumerate().map(|(n, known)| {
        let after = parted + (n * KNOWN_IN_ONE) as u64;
        statement(after, known.concat())
    });
    earlier.chain(own).collect()
}
