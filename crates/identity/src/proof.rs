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
//! later proves never makes it somebody else's. Nor can a device that the
//! account took off make another mask in its name: what it signed before says
//! whose a mask is only where the mask is older than that.
//!
//! A proof is signed, so whoever it was shown to can show it to others.

use std::collections::BTreeMap;
use std::sync::Arc;

use moose_crypto::keys::{PublicKey, Purpose, SigningKey};
use moose_proto::Message;
use moose_proto::v1::{AccountStep, MaskClaim, MaskProof, Signed};
use sha2::{Digest, Sha256};

use crate::chain::{AccountState, CLOCK_SLACK, Offer, StepError, StepHash};

/// The largest body of a claim.
const MAX_CLAIM_BYTES: usize = 1024;
/// The longest name of a person, in characters.
pub const MAX_NAME: usize = 32;
/// What is written among masks is dated to the day, in seconds: to the second it
/// would show which masks change together, and with which account.
pub const DAY: u64 = 24 * 60 * 60;

/// The beginning of the day that `at` is in.
pub fn day_of(at: u64) -> u64 {
    at - at % DAY
}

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
    let claimed = claimed(proof, seat)?;
    ahead(&claimed.0, now)?;
    let account = newest(&claimed.1, &proof.steps, known, now)?;
    judge(&claimed, &account, now)
}

fn key(bytes: &[u8]) -> Result<PublicKey, ProofError> {
    PublicKey::from_bytes(bytes).map_err(|_| ProofError::Malformed)
}

/// A claim, with the account and the device that it names.
type Claimed = (MaskClaim, PublicKey, PublicKey);

/// A claim for `seat` that the device it names signed, with the account and
/// that device. Nothing shows yet that the one is the other's.
fn claimed(proof: &MaskProof, seat: &Seat) -> Result<Claimed, ProofError> {
    let signed = proof.claim.as_ref().ok_or(ProofError::Malformed)?;
    if signed.body.len() > MAX_CLAIM_BYTES {
        return Err(ProofError::Malformed);
    }
    let claim = MaskClaim::decode(signed.body.as_slice()).map_err(|_| ProofError::Malformed)?;
    let (account, device) = (key(&claim.account)?, key(&claim.device)?);
    let length = claim.name.chars().count();
    if length == 0 || length > MAX_NAME || claim.name.chars().any(char::is_control) {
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

/// The number of the first of `steps`.
fn number_of(steps: &[Signed]) -> Option<u64> {
    let first = AccountStep::decode(steps.first()?.body.as_slice()).ok()?;
    Some(first.number.into())
}

/// The newest of `account` with what `steps` add to what is known.
fn newest(
    account: &PublicKey,
    steps: &[Signed],
    known: &Known<'_>,
    now: u64,
) -> Result<Arc<AccountState>, ProofError> {
    let held = known(account);
    let count = held.as_ref().map_or(0, |held| held.steps().len() as u64);
    let refused = |e: StepError| match e {
        // They begin after what is known ends. Out of order among themselves
        // they never fit, and aren't to be read again.
        StepError::Order if number_of(steps).is_some_and(|first| first > count) => {
            ProofError::Lacks(*account)
        }
        e => ProofError::Steps(Arc::new(e)),
    };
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

fn ahead(claim: &MaskClaim, now: u64) -> Result<(), ProofError> {
    match claim.made_at > now.saturating_add(CLOCK_SLACK) {
        true => Err(ProofError::Ahead),
        false => Ok(()),
    }
}

/// What a claim says, if its device counts for `account`, the newest that is
/// known of the one it names.
fn judge(
    (claim, who, device): &Claimed,
    account: &Arc<AccountState>,
    now: u64,
) -> Result<Proven, ProofError> {
    ahead(claim, now)?;
    if account.is_bot() {
        return Err(ProofError::Bot);
    }
    if claim.number > account.number() {
        return Err(ProofError::Lacks(*who));
    }
    let head = claim.head.as_slice().try_into();
    if !head.is_ok_and(|head| account.reaches(claim.number, head)) {
        return Err(ProofError::Parted(*who));
    }
    if account.was_device(device) {
        return Err(ProofError::Removed(*who));
    }
    if account.device(device).is_none() {
        return Err(ProofError::Unlisted(*who));
    }
    Ok(Proven {
        account: account.clone(),
        device: *device,
        name: claim.name.clone(),
        number: claim.number,
        made_at: claim.made_at,
    })
}

/// What a conversation tells of one key of a mask.
#[derive(Clone, Debug, PartialEq)]
pub struct Told {
    pub key: PublicKey,
    /// The root that approved the entry which lists it.
    pub root: PublicKey,
    /// The day that entry is dated to.
    pub added_at: u64,
    /// Whether it is listed still.
    pub listed: bool,
    /// The proof that stands in the log, if it opens.
    pub in_log: Option<MaskProof>,
    /// The newest that came since and was good then, as the account went on.
    pub later: Option<MaskProof>,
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
/// they add: that one alone is left out.
///
/// That proof has to be backed by the account: by a listed key that is shown to
/// be one of its devices now; or, where the app saw such a key before, by a
/// device that is listed still or was until after the day it did. `good_since`
/// is that day, the first one, by the app's own clock: a lost device can date
/// what it writes back, and a server can hold back that it was taken off. Of a
/// device taken off on that same day nobody can say which was first, so it
/// backs nothing. On which of two chains that parted a proof was made doesn't
/// matter for this.
///
/// Where nothing backs it the error says what to ask for, if anything would
/// help: steps first, then a proof on the chain that counts.
pub fn whose(
    space: &PublicKey,
    mask: &PublicKey,
    told: &[Told],
    known: &Known<'_>,
    good_since: Option<u64>,
    now: u64,
) -> Result<Whose, ProofError> {
    let first = told.first().ok_or(ProofError::Missing)?;
    let in_log = first.in_log.as_ref().ok_or(ProofError::Missing)?;
    let seat = |told: &Told| Seat {
        space: *space,
        mask: *mask,
        key: told.key,
        root: told.root,
    };
    let (named, who, _) = claimed(in_log, &seat(first))?;

    /// A proof as it was read.
    struct Read<'a> {
        claimed: Result<Claimed, ProofError>,
        steps: &'a [Signed],
        /// Why its steps added nothing, while they may still.
        lacks: Option<ProofError>,
    }
    let read = |told| {
        let seat = seat(told);
        let proofs = told.in_log.iter().chain(&told.later);
        let read = proofs.map(|proof| Read {
            claimed: claimed(proof, &seat).and_then(|claimed| match claimed.1 == who {
                true => Ok(claimed),
                false => Err(ProofError::OtherAccount(claimed.1)),
            }),
            steps: &proof.steps,
            lacks: None,
        });
        read.collect::<Vec<_>>()
    };
    let mut all: Vec<Vec<Read<'_>>> = told.iter().map(read).collect();

    // Any of the proofs may bring the steps that another lacks.
    let mut account = known(&who);
    let mut refused = None;
    let mut seen: Vec<&[Signed]> = Vec::new();
    let mut waiting: Vec<&mut Read<'_>> = (all.iter_mut().flatten())
        .filter(|read| read.claimed.is_ok())
        .collect();
    loop {
        let before = waiting.len();
        waiting.retain_mut(|read| {
            if seen.contains(&read.steps) {
                return false;
            }
            let held = account.clone();
            match newest(&who, read.steps, &|_| held.clone(), now) {
                Ok(next) => account = Some(next),
                Err(e @ ProofError::Lacks(_)) => {
                    read.lacks = Some(e);
                    return true;
                }
                Err(e) => {
                    read.lacks = Some(e.clone());
                    refused.get_or_insert(e);
                }
            }
            seen.push(read.steps);
            false
        });
        if waiting.is_empty() || waiting.len() == before {
            break;
        }
    }
    let Some(account) = account else {
        return Err(refused.unwrap_or(ProofError::Lacks(who)));
    };
    if account.is_bot() {
        return Err(ProofError::Bot);
    }

    // The newest that counts of what is told of a key; if none does, why the
    // last one doesn't.
    let best = |read: &[Read<'_>]| {
        let mut best = Err(ProofError::Missing);
        for read in read {
            let judged = match &read.claimed {
                Ok(claimed) => judge(claimed, &account, now).map_err(|e| match (e, &read.lacks) {
                    (ProofError::Lacks(_), Some(why)) => why.clone(),
                    (e, _) => e,
                }),
                Err(e) => Err(e.clone()),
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
    let (mut keys, mut others) = (BTreeMap::new(), BTreeMap::new());
    for (told, read) in told.iter().zip(&all).filter(|(told, _)| told.listed) {
        match best(read) {
            Ok(proven) => drop(keys.insert(told.key, proven)),
            Err(e) => drop(others.insert(told.key, e)),
        }
    }
    if keys.is_empty() {
        let backed = good_since.is_some_and(|since| {
            let claims = |read: &Read<'_>| Some(read.claimed.as_ref().ok()?.2);
            told.iter().zip(&all).any(|(told, read)| {
                // Whoever dated either may have had a clock that was off.
                let since = since.max(told.added_at);
                let day_over = since.saturating_add(DAY + 2 * CLOCK_SLACK);
                read.iter().filter_map(claims).any(|device| {
                    let left = account.removed_at(&device);
                    account.device(&device).is_some() || left.is_some_and(|left| day_over <= left)
                })
            })
        });
        if !backed {
            let all_why = || others.values().cloned().chain(best(&all[0]).err());
            let lacks = all_why().find(|e| matches!(e, ProofError::Lacks(_)));
            let parted = || all_why().find(|e| matches!(e, ProofError::Parted(_)));
            let first = || best(&all[0]).err().or_else(|| all_why().next());
            let why = lacks.or_else(parted).or_else(first);
            return Err(why.unwrap_or(ProofError::Missing));
        }
    }
    let newest = keys.values().max_by_key(|p| (p.number, p.made_at));
    Ok(Whose {
        name: newest.map_or(named.name, |proven| proven.name.clone()),
        account,
        keys,
        others,
    })
}

/// The account that the first proof of a mask in its log names, which the device
/// it names has signed. Where [`whose`] finds nobody that shows nothing, but that
/// the mask was never anybody else's.
pub fn named(space: &PublicKey, mask: &PublicKey, first: &Told) -> Option<PublicKey> {
    let seat = Seat {
        space: *space,
        mask: *mask,
        key: first.key,
        root: first.root,
    };
    Some(claimed(first.in_log.as_ref()?, &seat).ok()?.1)
}

/// What [`whose`] found of the masks of one conversation, kept until something
/// it rests on changes: to read a whole mask takes thousands of signatures
/// where somebody means it to.
#[derive(Debug, Default)]
pub struct Found(BTreeMap<PublicKey, Kept>);

#[derive(Debug)]
struct Kept {
    told: [u8; 32],
    known: Option<StepHash>,
    good_since: Option<u64>,
    whose: Arc<Result<Whose, ProofError>>,
}

impl Found {
    /// As [`whose`], which is asked only where it may say something else.
    pub fn whose(
        &mut self,
        space: &PublicKey,
        mask: &PublicKey,
        told: &[Told],
        known: &Known<'_>,
        good_since: Option<u64>,
        now: u64,
    ) -> Arc<Result<Whose, ProofError>> {
        let named = told.first().and_then(|first| first.in_log.as_ref());
        let named = named.and_then(|proof| proof.claim.as_ref());
        let named = named.and_then(|claim| MaskClaim::decode(claim.body.as_slice()).ok());
        let named = named.and_then(|claim| PublicKey::from_bytes(&claim.account).ok());
        let head = named.and_then(|who| known(&who)).map(|held| *held.head());
        let digest = digest_of(space, told);
        if let Some(kept) = self.0.get(mask)
            && (kept.told, kept.known) == (digest, head)
            && (kept.good_since == good_since || has_good_key(&kept.whose))
        {
            return kept.whose.clone();
        }
        let whose = Arc::new(whose(space, mask, told, known, good_since, now));
        // What is dated ahead counts when its time has come.
        let waits = match &*whose {
            Ok(whose) => whose.others.values().any(|e| *e == ProofError::Ahead),
            Err(e) => *e == ProofError::Ahead,
        };
        if waits {
            self.0.remove(mask);
            return whose;
        }
        let kept = Kept {
            told: digest,
            known: head,
            good_since,
            whose: whose.clone(),
        };
        self.0.insert(*mask, kept);
        whose
    }
}

/// Whether one of the mask's keys is shown to be its person's device now.
pub fn has_good_key(whose: &Result<Whose, ProofError>) -> bool {
    whose.as_ref().is_ok_and(|whose| !whose.keys.is_empty())
}

fn digest_of(space: &PublicKey, told: &[Told]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(space.as_bytes());
    for told in told {
        hash.update(told.key.as_bytes());
        hash.update(told.root.as_bytes());
        hash.update(told.added_at.to_be_bytes());
        hash.update([u8::from(told.listed)]);
        for proof in [&told.in_log, &told.later] {
            let bytes = proof.as_ref().map(Message::encode_to_vec);
            let length = bytes.as_ref().map_or(u64::MAX, |bytes| bytes.len() as u64);
            hash.update(length.to_be_bytes());
            hash.update(bytes.unwrap_or_default());
        }
    }
    hash.finalize().into()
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
