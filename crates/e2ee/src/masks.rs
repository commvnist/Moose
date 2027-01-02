//! The proofs of whose each mask in a conversation is, as its log holds them:
//! sealed under the names key, so that the members read them and its server
//! doesn't.

use std::collections::BTreeMap;
use std::sync::Arc;

use moose_crypto::keys::PublicKey;
use moose_identity::chain::AccountState;
use moose_identity::proof::{ProofError, Told, Whose, whose};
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

/// What `mask`'s log tells of its keys, the one it came in with first, and
/// `later` by the proofs that came since for each key.
pub fn told(
    mask: &Mask,
    keys: &NamesKeys,
    later: &BTreeMap<PublicKey, Vec<MaskProof>>,
) -> Vec<Told> {
    let (first, seat) = mask.first();
    let others = mask.keys().iter().filter(|(key, _)| *key != first);
    let all = [(first, seat)].into_iter().chain(others);
    let told = |(key, seat): (&PublicKey, &MaskKey)| Told {
        key: *key,
        root: seat.root,
        listed: mask.keys().contains_key(key),
        in_log: open_proof(keys, &seat.sealed_proof),
        later: later.get(key).cloned().unwrap_or_default(),
    };
    all.map(told).collect()
}

/// Whose the mask `who` is, a member of `log` or one who was. None where
/// nobody there goes by that mask.
pub fn whose_mask(
    log: &Community,
    keys: &NamesKeys,
    who: &PublicKey,
    later: &BTreeMap<PublicKey, Vec<MaskProof>>,
    known: &dyn Fn(&PublicKey) -> Option<Arc<AccountState>>,
    now: u64,
) -> Option<Result<Whose, ProofError>> {
    let (space, mask) = (log.mask_space()?, log.behind(who)?.mask()?);
    Some(whose(space, who, &told(mask, keys, later), known, now))
}

#[cfg(test)]
mod tests;
