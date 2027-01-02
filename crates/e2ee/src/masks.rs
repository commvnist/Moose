//! The proofs of whose each mask in a conversation is, as its log holds them:
//! sealed under the names key, so that the members read them and its server
//! doesn't.

use std::collections::BTreeMap;
use std::sync::Arc;

use moose_crypto::keys::PublicKey;
use moose_identity::proof::{
    Found, Known, ProofError, Proven, Seat, Told, Whose, check_proof, day_of, has_good_key, named,
};
use moose_log::community::{Community, Mask, MaskKey};
use moose_log::names::PROOF_PLAIN;
use moose_proto::Message;
use moose_proto::v1::MaskProof;

use crate::names::{self, Field, NamesKey, NamesKeys};

/// The most bytes of a proof that can be sealed.
const MAX_PROOF_BYTES: usize = PROOF_PLAIN[PROOF_PLAIN.len() - 1] - 4;

/// Seals a proof for a log. None where its steps are more than an entry holds:
/// then it goes without those, which the members ask for.
pub fn seal_proof(key: &NamesKey, proof: &MaskProof) -> Option<Vec<u8>> {
    let plain = proof.encode_to_vec();
    (plain.len() <= MAX_PROOF_BYTES).then(|| names::seal(key, Field::Proof, &plain))
}

/// Opens what [`seal_proof`] sealed, under whichever key held opens it.
pub fn open_proof(keys: &NamesKeys, sealed: &[u8]) -> Option<MaskProof> {
    let plain = keys.open(Field::Proof, sealed)?;
    MaskProof::decode(plain.as_slice()).ok()
}

/// The proofs of one conversation, as its app holds them: those that came since
/// the ones in its log, and whose each mask was found to be.
#[derive(Debug, Default)]
pub struct Proofs {
    /// By the key each is for, the newest alone.
    later: BTreeMap<PublicKey, MaskProof>,
    /// For each mask the day, by this device's clock, on which one of its keys was
    /// first shown to be its person's.
    good_since: BTreeMap<PublicKey, u64>,
    found: Found,
}

impl Proofs {
    /// With what was saved ([`Self::later`], [`Self::good_since`]).
    pub fn holding(
        later: BTreeMap<PublicKey, MaskProof>,
        good_since: BTreeMap<PublicKey, u64>,
    ) -> Self {
        Self {
            later,
            good_since,
            found: Found::default(),
        }
    }

    /// Those that came since, to be saved.
    pub fn later(&self) -> &BTreeMap<PublicKey, MaskProof> {
        &self.later
    }

    /// Since when each mask is known here as somebody's, to be saved as well. Lost,
    /// a mask whose person has no device here any more is nobody's.
    pub fn good_since(&self) -> &BTreeMap<PublicKey, u64> {
        &self.good_since
    }

    /// Takes a newer proof for `key`, listed by the mask `who`, if it is good. One
    /// that is held stays where it counts still and is the newer.
    pub fn take(
        &mut self,
        log: &Community,
        who: &PublicKey,
        key: &PublicKey,
        proof: MaskProof,
        known: &Known<'_>,
        now: u64,
    ) -> Result<Proven, ProofError> {
        let space = log.mask_space().ok_or(ProofError::Elsewhere)?;
        let listed = log.behind(who).and_then(|behind| behind.mask());
        let listed = listed.and_then(|mask| mask.keys().get(key));
        let seat = Seat {
            space: *space,
            mask: *who,
            key: *key,
            root: listed.ok_or(ProofError::Elsewhere)?.root,
        };
        let proven = check_proof(&proof, &seat, known, now)?;
        let held = self.later.get(key);
        let held = held.and_then(|held| check_proof(held, &seat, known, now).ok());
        let order = |p: &Proven| (p.number, p.made_at);
        if held.is_none_or(|held| order(&held) < order(&proven)) {
            self.later.retain(|key, _| log.lists_any(key));
            self.later.insert(*key, proof);
        }
        Ok(proven)
    }

    /// Whose the mask `who` is, a member of `log` or one who was. None where
    /// nobody there goes by that mask.
    pub fn whose(
        &mut self,
        log: &Community,
        keys: &NamesKeys,
        who: &PublicKey,
        known: &Known<'_>,
        now: u64,
    ) -> Option<Arc<Result<Whose, ProofError>>> {
        let (space, mask) = (log.mask_space()?, log.behind(who)?.mask()?);
        let told = told(mask, keys, &self.later);
        let since = self.good_since.get(who).copied();
        let whose = self.found.whose(space, who, &told, known, since, now);
        if since.is_none() && has_good_key(&whose) {
            self.good_since.insert(*who, day_of(now));
        }
        Some(whose)
    }

    /// The account that `who` came in as, where [`Self::whose`] finds nobody: for
    /// its person, who asks to be put back under another mask, and to show nobody.
    pub fn named(&self, log: &Community, keys: &NamesKeys, who: &PublicKey) -> Option<PublicKey> {
        let (space, mask) = (log.mask_space()?, log.behind(who)?.mask()?);
        named(space, who, told(mask, keys, &self.later).first()?)
    }
}

/// What `mask`'s log tells of its keys, the one it came in with first, and
/// `later` by the proof that came since for each key.
fn told(mask: &Mask, keys: &NamesKeys, later: &BTreeMap<PublicKey, MaskProof>) -> Vec<Told> {
    let (first, seat) = mask.first();
    let others = mask.keys().iter().filter(|(key, _)| *key != first);
    let all = [(first, seat)].into_iter().chain(others);
    let told = |(key, seat): (&PublicKey, &MaskKey)| Told {
        key: *key,
        root: seat.root,
        added_at: seat.added_at,
        listed: mask.keys().contains_key(key),
        in_log: open_proof(keys, &seat.sealed_proof),
        later: later.get(key).cloned(),
    };
    all.map(told).collect()
}

#[cfg(test)]
mod tests;
