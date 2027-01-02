//! Whose a mask is, told to the members of its conversation alone.
//!
//! In a conversation each person goes by a mask with keys of its own
//! (moose-log `community/masks.rs`), so that its server can't tell whose
//! account is there. Beside each key stands a proof, sealed for the members: a
//! device of the account signs that the key is its own, here and under this
//! mask.
//!
//! | What is signed | What it stops |
//! |---|---|
//! | the conversation, by the mask that founded it | a proof shown again in another conversation |
//! | the mask and the key | a proof put beside somebody else's mask or key |
//! | the root that let the key in | a proof put beside a key that another root let in |
//! | the account, and its chain's number and head | a proof against another chain than the one the signer knew |
//!
//! | What is asked of the chain | What it stops |
//! |---|---|
//! | it is the newest known, or goes on from it | an account shown as it was before a device was taken off |
//! | it lists the signing device now | a lost device that speaks for the account |
//! | it reaches the head that is named | a chain that parted from the account's |
//!
//! A mask is its first key's account for good ([`whose`]): what a key added
//! later proves never makes it somebody else's.
//!
//! A proof is signed, so whoever it was shown to can show it to others.

use std::collections::BTreeMap;
use std::sync::Arc;

use moose_crypto::keys::{PublicKey, Purpose, SigningKey};
use moose_proto::Message;
use moose_proto::v1::{MaskClaim, MaskProof, Signed};

use crate::chain::{AccountState, CLOCK_SLACK, Offer, StepError};

/// The largest body of a claim.
const MAX_CLAIM_BYTES: usize = 1024;
/// The longest name one may hold, in bytes.
pub const MAX_NAME_BYTES: usize = 128;

/// Which key of which mask a proof is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seat {
    /// The mask that founded the conversation.
    pub space: PublicKey,
    pub mask: PublicKey,
    pub key: PublicKey,
    /// The root that approved the entry which lists the key. It stays this one
    /// when the mask gets another.
    pub root: PublicKey,
}

/// Why a proof doesn't count.
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProofError {
    #[error("there is no proof that can be read")]
    Missing,
    #[error("the proof is malformed")]
    Malformed,
    #[error("the proof is for another conversation, mask, key or root")]
    Elsewhere,
    #[error("the proof isn't signed by the device it names")]
    Signature,
    #[error("the account's steps are not good: {0}")]
    Steps(Arc<StepError>),
    #[error("the proof, or the account's last step, is dated ahead")]
    Ahead,
    /// Its newest steps are to be asked for.
    #[error("the account's chain is known only in part")]
    Lacks(PublicKey),
    /// A proof against the chain that counts is to be asked for.
    #[error("the proof is against a chain that the account left")]
    Parted(PublicKey),
    #[error("the account took the device off")]
    Removed(PublicKey),
    #[error("the account never listed the device")]
    Unlisted(PublicKey),
    #[error("a bot has no mask")]
    Bot,
    #[error("the key is another account's than the mask")]
    OtherAccount(PublicKey),
}

/// What a good proof says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proven {
    /// The newest that is known of the account, with what the proof brought.
    pub account: Arc<AccountState>,
    /// The device whose key it is.
    pub device: PublicKey,
    pub name: String,
    /// The number of the account's newest step when it was made.
    pub number: u32,
    pub made_at: u64,
}

impl Proven {
    /// Whether the account has gone on since. The proof counts, and a newer one
    /// is to be asked for.
    pub fn is_old(&self) -> bool {
        self.number < self.account.number()
    }
}

/// What is known of accounts: the newest chain of each.
pub type Known<'a> = dyn Fn(&PublicKey) -> Option<Arc<AccountState>> + 'a;

/// Proves by `device` that the key in `seat` is `account`'s, called `name`.
/// The members are taken to hold the account's first `held` steps; the others
/// go along.
pub fn make_proof(
    seat: &Seat,
    account: &AccountState,
    device: &SigningKey,
    name: &str,
    held: usize,
    now: u64,
) -> MaskProof {
    let claim = MaskClaim {
        space: seat.space.to_vec(),
        mask: seat.mask.to_vec(),
        key: seat.key.to_vec(),
        root: seat.root.to_vec(),
        account: account.account().to_vec(),
        device: device.public().to_vec(),
        number: account.number(),
        head: account.head().to_vec(),
        name: name.to_owned(),
        made_at: now,
    };
    MaskProof {
        claim: Some(device.sign(Purpose::ConversationProof, claim.encode_to_vec())),
        steps: account.signed_after(held),
    }
}

/// Checks a proof for the key in `seat` against the newest that is known of
/// the account it names.
pub fn check_proof(
    proof: &MaskProof,
    seat: &Seat,
    known: &Known<'_>,
    now: u64,
) -> Result<Proven, ProofError> {
    let (proven, standing) = judge(proof, seat, known, now)?;
    standing.map(|()| proven)
}

fn key(bytes: &[u8]) -> Result<PublicKey, ProofError> {
    PublicKey::from_bytes(bytes).map_err(|_| ProofError::Malformed)
}

/// A claim for `seat` that the device it names signed, with the account and
/// that device. Nothing shows yet that the one is the other's.
fn claimed(
    proof: &MaskProof,
    seat: &Seat,
) -> Result<(MaskClaim, PublicKey, PublicKey), ProofError> {
    let signed = proof.claim.as_ref().ok_or(ProofError::Malformed)?;
    if signed.body.len() > MAX_CLAIM_BYTES {
        return Err(ProofError::Malformed);
    }
    let claim = MaskClaim::decode(signed.body.as_slice()).map_err(|_| ProofError::Malformed)?;
    let (account, device) = (key(&claim.account)?, key(&claim.device)?);
    if claim.name.len() > MAX_NAME_BYTES {
        return Err(ProofError::Malformed);
    }
    let here = [&claim.space, &claim.mask, &claim.key, &claim.root];
    let seat = [&seat.space, &seat.mask, &seat.key, &seat.root];
    if !here
        .iter()
        .zip(seat)
        .all(|(a, b)| a[..] == b.as_bytes()[..])
    {
        return Err(ProofError::Elsewhere);
    }
    device
        .verify(Purpose::ConversationProof, signed)
        .map_err(|_| ProofError::Signature)?;
    Ok((claim, account, device))
}

/// The newest of `account` with what `steps` add to what is known.
fn newest(
    account: &PublicKey,
    steps: &[Signed],
    known: &Known<'_>,
    now: u64,
) -> Result<Arc<AccountState>, ProofError> {
    let refused = |e: StepError| match e {
        // They begin after what is known ends.
        StepError::Order => ProofError::Lacks(*account),
        e => ProofError::Steps(Arc::new(e)),
    };
    let held = known(account);
    let next = match &held {
        Some(held) => match held.offer(steps).map_err(refused)? {
            Offer::Known | Offer::Parted => return Ok(held.clone()),
            Offer::Newer(next) | Offer::Replaces(next) => next,
        },
        None if steps.is_empty() => return Err(ProofError::Lacks(*account)),
        None => AccountState::replay(steps).map_err(refused)?,
    };
    if next.account() != account {
        return Err(ProofError::Steps(Arc::new(StepError::OtherAccount)));
    }
    match next.ahead_of(now) {
        true => Err(ProofError::Ahead),
        false => Ok(Arc::new(next)),
    }
}

/// What the proof says, and whether its device counts for the account now.
fn judge(
    proof: &MaskProof,
    seat: &Seat,
    known: &Known<'_>,
    now: u64,
) -> Result<(Proven, Result<(), ProofError>), ProofError> {
    let (claim, who, device) = claimed(proof, seat)?;
    if claim.made_at > now.saturating_add(CLOCK_SLACK) {
        return Err(ProofError::Ahead);
    }
    let account = newest(&who, &proof.steps, known, now)?;
    if account.is_bot() {
        return Err(ProofError::Bot);
    }
    if claim.number > account.number() {
        return Err(ProofError::Lacks(who));
    }
    let head = claim.head.as_slice().try_into();
    if !head.is_ok_and(|head| account.reaches(claim.number, head)) {
        return Err(ProofError::Parted(who));
    }
    let standing = if account.device(&device).is_some() {
        Ok(())
    } else if account.was_device(&device) {
        Err(ProofError::Removed(who))
    } else {
        return Err(ProofError::Unlisted(who));
    };
    let proven = Proven {
        account,
        device,
        name: claim.name,
        number: claim.number,
        made_at: claim.made_at,
    };
    Ok((proven, standing))
}

/// What a conversation tells of one key of a mask.
#[derive(Clone, Debug, PartialEq)]
pub struct Told {
    pub key: PublicKey,
    /// The root that approved the entry which lists it.
    pub root: PublicKey,
    /// Whether it is listed still.
    pub listed: bool,
    /// The proof that stands in the log, if it opens.
    pub in_log: Option<MaskProof>,
    /// Those that came since, as the account went on.
    pub later: Vec<MaskProof>,
}

/// Whose a mask is.
#[derive(Clone, Debug, PartialEq)]
pub struct Whose {
    /// The newest known of the account.
    pub account: Arc<AccountState>,
    /// What the person is called here, by the newest proof that counts.
    pub name: String,
    /// The listed keys that are shown to be the account's devices now. Only
    /// these get what is written, and only what they write is the person's.
    /// There may be none.
    pub keys: BTreeMap<PublicKey, Proven>,
    /// The listed keys that aren't, and why.
    pub others: BTreeMap<PublicKey, ProofError>,
}

/// Whose `mask` is, in the conversation that `space` founded. `told` has the
/// key that the mask came in with first, listed or not, then the others.
///
/// The account is the one that the first key's proof in the log names, for
/// good. So everybody comes to the same, whatever they were sent since, and
/// whoever gets hold of the root can't make the mask somebody else's by a key
/// they add: that one alone is left out. The device that signed the first proof
/// may be gone since; its key then counts for nothing else.
pub fn whose(
    space: &PublicKey,
    mask: &PublicKey,
    told: &[Told],
    known: &Known<'_>,
    now: u64,
) -> Result<Whose, ProofError> {
    let seat = |told: &Told| Seat {
        space: *space,
        mask: *mask,
        key: told.key,
        root: told.root,
    };
    let first = told.first().ok_or(ProofError::Missing)?;
    let in_log = first.in_log.as_ref().ok_or(ProofError::Missing)?;
    let (_, who, _) = claimed(in_log, &seat(first))?;

    // Any of the proofs may bring the steps that another lacks. The second
    // time takes what followed on steps that came after it.
    let mut account = known(&who);
    for _ in 0..2 {
        for told in told {
            for proof in told.in_log.iter().chain(&told.later) {
                let ours = claimed(proof, &seat(told)).is_ok_and(|(_, of, _)| of == who);
                if !ours {
                    continue;
                }
                let held = account.clone();
                let next = newest(&who, &proof.steps, &|_| held.clone(), now);
                account = next.ok().or(account);
            }
        }
    }
    let known = |of: &PublicKey| match *of == who {
        true => account.clone(),
        false => None,
    };
    // The newest that counts of what is told of a key; if none does, why the
    // last one doesn't.
    let best = |told: &Told, gone_counts: bool| {
        let mut best = Err(ProofError::Missing);
        for proof in told.in_log.iter().chain(&told.later) {
            let seat = seat(told);
            let judged =
                match claimed(proof, &seat) {
                    Ok((_, of, _)) if of != who => Err(ProofError::OtherAccount(of)),
                    _ => judge(proof, &seat, &known, now).and_then(|(proven, standing)| {
                        match gone_counts {
                            true => Ok(proven),
                            false => standing.map(|()| proven),
                        }
                    }),
                };
            let order = |p: &Proven| (p.number, p.made_at);
            best = match (best, judged) {
                (Ok(held), Ok(next)) if order(&next) >= order(&held) => Ok(next),
                (Ok(held), _) => Ok(held),
                (Err(_), judged) => judged,
            };
        }
        best
    };
    let ties = best(first, true)?;
    let (mut keys, mut others) = (BTreeMap::new(), BTreeMap::new());
    for told in told.iter().filter(|told| told.listed) {
        match best(told, false) {
            Ok(proven) => drop(keys.insert(told.key, proven)),
            Err(e) => drop(others.insert(told.key, e)),
        }
    }
    let newest = keys.values().max_by_key(|p| (p.number, p.made_at));
    Ok(Whose {
        name: newest.unwrap_or(&ties).name.clone(),
        account: ties.account,
        keys,
        others,
    })
}

/// The accounts that go by more than one of `masks`, each with those: one
/// person, whom an app shows as one.
pub fn behind_several<'a>(
    masks: impl IntoIterator<Item = (PublicKey, &'a Whose)>,
) -> BTreeMap<PublicKey, Vec<PublicKey>> {
    let mut all: BTreeMap<PublicKey, Vec<PublicKey>> = BTreeMap::new();
    for (mask, whose) in masks {
        all.entry(*whose.account.account()).or_default().push(mask);
    }
    all.retain(|_, masks| masks.len() > 1);
    all
}

#[cfg(test)]
mod tests;
