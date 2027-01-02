//! A new beginning: the owner says that the log counts from here on, though it
//! lacks changes made before the server was put back to an older state
//! ([`pb::NewBeginning`]).
//!
//! A server can go back whenever it likes, and so could undo a ban or hand the
//! community to somebody who lost it. So an app whose own log parts from the
//! server's goes over to that one only by such a statement, judged by what the
//! app itself knows ([`Community::word_on`]): who signed it owns the community
//! in the newest state the app holds, and the statement names that state. It
//! is an entry like any other, so it stands for the one log it is in, and at
//! one place there.
//!
//! What a statement takes to count is asked here alone: in [`begin_anew`] for
//! every log that holds one, and in [`word_on`] besides for an app whose log
//! parts. A further signature, or somebody else who may sign, belongs into
//! [`Community::may_begin_anew`] and [`Community::was_owners`].
//!
//! [`begin_anew`]: Community::begin_anew
//! [`word_on`]: Community::word_on

use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::sync::Arc;

use moose_crypto::keys::PublicKey;
use moose_identity::identity::verify_document;
use moose_proto::v1::{self as pb, Signed, SpaceKind, community_entry::Change as PbChange};

use super::{Community, Context, Effect, EntryError, Hash, entry_hash, key_replaced, open_entry};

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
    pub at: u64,
    /// The newest entry the signer knew of what this replaces.
    pub replaces: u64,
    /// The last entry that and this log both hold.
    pub parted: u64,
    /// The entries it replaces, as far as this statement names them. None where
    /// it only says who owns the community.
    pub known: BTreeSet<Hash>,
    /// What shows that, there.
    takes: Option<Box<pb::OwnerSince>>,
}

/// What the owner said of a state this app holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Word {
    Nothing,
    /// The log counts, and the owner knew all that this app does.
    Counts(Begun),
    /// The owner said that it counts, without all that this app knows.
    KnewLess(PublicKey),
    /// Somebody said so who isn't the owner by what this app knows, or by a
    /// device that isn't theirs any more.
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
            _ => self.acts_as_owner(who),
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
        match &c.owner_since {
            Some(since) => {
                let lost = c.parted_sequence + 1..=c.replaces_sequence;
                if !self.handed_to(&cx.author, since, Some(lost), cx.time) {
                    return Err(EntryError::Invalid(
                        "nothing shows that the owner handed you the community",
                    ));
                }
            }
            None if self.may_begin_anew(&cx.author) => {}
            None => return Err(EntryError::NotPermitted),
        }
        let takes = c.owner_since.is_some();
        Arc::make_mut(&mut self.begun).push(Begun {
            sequence: cx.sequence,
            by: cx.author,
            device: cx.device,
            at: cx.time,
            replaces: c.replaces_sequence,
            parted: c.parted_sequence,
            known: known.iter().copied().collect(),
            takes: c.owner_since.map(Box::new),
        });
        if !takes {
            return Ok(Effect::None);
        }
        self.owner_is(&cx.author, cx.time);
        Ok(Effect::AccessChanged)
    }

    /// Whether `since` shows that the owner here handed the community to `who`,
    /// by entries numbered as in `lost`. Whose devices signed those this log
    /// can't tell: it takes the order, which is the owner's recovery key's, and
    /// `who` themselves. An order serves for one offer, so none counts once this
    /// log knows another offer after it. One that was taken back in what was lost still
    /// looks good here: only an app that knows of that can tell.
    pub fn handed_to(
        &self,
        who: &PublicKey,
        since: &pb::OwnerSince,
        lost: Option<RangeInclusive<u64>>,
        time: u64,
    ) -> bool {
        let open = |signed: &Option<Signed>| open_entry(signed.as_ref()?).ok();
        let (Some((offer, from)), Some((taken, to))) = (open(&since.offer), open(&since.taken))
        else {
            return false;
        };
        let (Some(PbChange::SetCommunity(offered)), Some(PbChange::TakeOver(took))) =
            (&offer.change, &taken.change)
        else {
            return false;
        };
        let hands = offered.offer_to.as_deref().unwrap_or_default();
        lost.is_none_or(|lost| lost.contains(&offer.sequence) && lost.contains(&taken.sequence))
            && offer.sequence < taken.sequence
            && to == *who
            && hands == who.as_bytes()
            && took.from == from.as_bytes()
            && self.offer_stands(&from, hands, offered.offer_order.as_ref(), time)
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

    /// Whether whoever signed `begun`, in another log that goes on with `since`
    /// from where it parts from this one or from before, owns this log's newest
    /// state: by the key they have here, by one they moved to in there, or as
    /// its owner handed it to them. Each of those takes the recovery key that
    /// this log knows them by. And none counts by a device that they took off
    /// their account by what this log knows.
    fn was_owners(&self, theirs: &Self, begun: &Begun, parted: u64, since: &[Signed]) -> bool {
        let who = &begun.by;
        if !self.signs_for(who, theirs, begun) {
            return false;
        }
        if self.may_begin_anew(who) {
            return true;
        }
        let before = usize::try_from(begun.sequence - parted - 1).unwrap_or(usize::MAX);
        let since = &since[..before.min(since.len())];
        let said = { theirs.begun.iter() }
            .filter(|b| b.by == *who && b.sequence > parted && b.sequence <= begun.sequence);
        let mut said = said.filter_map(|b| b.takes.as_deref().cloned()).peekable();
        // By the offer that stands here.
        let takes = |signed: &Signed| {
            open_entry(signed).is_ok_and(|(entry, author)| {
                author == *who && matches!(entry.change, Some(PbChange::TakeOver(_)))
            })
        };
        if self.offered_to == Some(*who) && (said.peek().is_some() || since.iter().any(takes)) {
            return true;
        }
        if { said.chain(self.owner_since(who, since)) }
            .any(|shows| self.handed_to(who, &shows, None, begun.at))
        {
            return true;
        }
        let (mut at, mut moves) = (*who, Vec::new());
        for signed in since.iter().rev() {
            let Ok((entry, _)) = open_entry(signed) else {
                continue;
            };
            let Some(PbChange::RotateIdentity(moved)) = entry.change else {
                continue;
            };
            let to = moved.new_document.as_ref().map(verify_document);
            if to.is_some_and(|to| to.is_ok_and(|to| to.identity_key == at))
                && let Some(from) = key_replaced(&moved)
            {
                at = from;
                moves.push(moved);
            }
        }
        moves.reverse();
        let member = self.member_behind(who, &moves);
        member.is_some_and(|member| {
            self.may_begin_anew(&member) && self.signs_for(&member, theirs, begun)
        })
    }

    /// Whether the device that signed `begun` in the log `theirs` is still one
    /// of `member`'s by what this log knows: a server that went back to before
    /// they took it off lists it again.
    fn signs_for(&self, member: &PublicKey, theirs: &Self, begun: &Begun) -> bool {
        let Some(known) = self.members.get(member) else {
            return true;
        };
        let known = known.identity.document();
        if known.revoked.contains(&begun.device) {
            return false;
        }
        let there = theirs.members.get(&begun.by);
        self.lists_device(member, &begun.device)
            || there.is_some_and(|there| there.identity.document().version > known.version)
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
