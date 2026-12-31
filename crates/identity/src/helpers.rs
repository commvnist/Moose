//! Getting an account back through trusted friends: a majority of the 3 to 5
//! its person chose, the helpers, together give its recovery key to a new
//! device (docs/adr/0014-getting-back-in-through-friends.md).
//!
//! Each helper has a random key of their own, their share, sealed to their
//! identity key. For each smallest majority the recovery key is sealed once
//! under a key made of that majority's shares, the boxes. The account's home
//! keeps both, and can open neither.

use std::collections::{BTreeMap, BTreeSet};

use argon2::{Algorithm, Argon2, Params, Version};
use hkdf::Hkdf;
use moose_crypto::chance::OsRng;
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::account::{open, seal};
use crate::address::Address;
use crate::identity::RecoveryKey;
use moose_crypto::keys::{PublicKey, SigningKey, random_bytes};
use moose_crypto::sealed_box;

const TOKEN: &[u8] = b"moose.v1 helper-token";
const SHARE: &[u8] = b"moose.v1 helper-share";
const ANSWER: &[u8] = b"moose.v1 helper-answer";
const BOX: &[u8] = b"moose.v1 helper-box";
const PASS: &[u8] = b"moose.v1 helper-pass";
const CODE: &[u8] = b"moose.v1 helper-code";
const MASK: &[u8] = b"moose.v1 helper-code-mask";
const TIE: &[u8] = b"moose.v1 helper-tie";
const SET: &[u8] = b"moose.v1 helper-set";
const DROP: &[u8] = b"moose.v1 helper-drop";
const REQUEST: &[u8] = b"moose.v1 helper-request";

pub const SET_ID_BYTES: usize = 16;
/// Bytes of one box: a nonce, the recovery key's seed and a tag.
pub const BOX_BYTES: usize = 24 + 32 + 16;
/// Bytes of a share or an answer key sealed to its helper: an ephemeral key,
/// a nonce, 32 bytes and a tag.
pub const SEALED_BYTES: usize = 32 + 24 + 32 + 16;
/// Bytes of a share passed on, with the identity key of its account.
pub const PASSED_BYTES: usize = SEALED_BYTES + 32;
/// Characters of a request's code, 5 bits each.
const CODE_CHARS: usize = 24;
/// Bytes of its two parts (`new_code`).
const DEVICE_BYTES: usize = 10;
const WORD_BYTES: usize = 5;
const MOST_HELPERS: u8 = 5;
/// What each guess at another request with the same code costs: Argon2id, one
/// pass over this much memory, in one lane. A friend's app works it out once
/// for each request it is shown.
const CODE_MEMORY_KIB: u32 = 2 * 1024;
/// As a recovery key's: no letter that reads as a digit.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HelperError {
    #[error("choose 3 to 5 different friends")]
    Count,
    #[error("a friend's key is one that nothing can be sealed to")]
    BadKey,
    #[error("the sealed data doesn't open: it is another's, or was changed")]
    Unopened,
}

pub type SetId = [u8; SET_ID_BYTES];

/// How many of `helpers` must agree: more than half. None where so many
/// can't be chosen.
pub fn majority(helpers: usize) -> Option<usize> {
    (3..=5).contains(&helpers).then_some(helpers / 2 + 1)
}

/// What the account's home keeps of one helper. None of it says who they
/// are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    /// The SHA-256 of the token by which their app looks the set up.
    pub token_hash: [u8; 32],
    /// The SHA-256 of the answer key.
    pub answer_hash: [u8; 32],
    /// The answer key, which every answer but looking takes, sealed to them:
    /// the token is known to each device the account ever had.
    pub answer: Vec<u8>,
    /// Their share, sealed to them.
    pub share: Vec<u8>,
}

/// What the account's home keeps of a set of helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperSet {
    pub id: SetId,
    pub slots: Vec<Slot>,
    /// One of [`BOX_BYTES`] for each smallest majority, in the order of
    /// [`majorities`].
    pub boxes: Vec<u8>,
}

impl HelperSet {
    /// Has `helpers` able to give `recovery` back to the account of
    /// `identity` at `address`.
    pub fn make(
        identity: &SigningKey,
        address: &Address,
        helpers: &[PublicKey],
        recovery: &RecoveryKey,
    ) -> Result<Self, HelperError> {
        let majorities = majorities(helpers.len()).ok_or(HelperError::Count)?;
        let owner = identity.public();
        for (i, helper) in helpers.iter().enumerate() {
            if *helper == owner || helpers[..i].contains(helper) {
                return Err(HelperError::Count);
            }
        }
        let id: SetId = random_bytes();
        let mut shares = Zeroizing::new(Vec::new());
        let mut slots = Vec::new();
        for (slot, helper) in helpers.iter().enumerate() {
            let to = helper.agreement_key().ok_or(HelperError::BadKey)?;
            let share: Zeroizing<[u8; 32]> = Zeroizing::new(random_bytes());
            let answer: Zeroizing<[u8; 32]> = Zeroizing::new(random_bytes());
            let sealed = |label, plain: &[u8; 32]| {
                sealed_box::seal(&bound(label, address, &id, slot as u8), &to, plain)
            };
            slots.push(Slot {
                token_hash: hash(token(identity, helper, &owner, address)?.as_ref()),
                answer_hash: hash(answer.as_ref()),
                answer: sealed(ANSWER, &answer),
                share: sealed(SHARE, &share),
            });
            shares.push(share);
        }
        let mut boxes = Vec::new();
        for slots in majorities {
            let shares = slots
                .iter()
                .map(|&slot| (slot, &*shares[usize::from(slot)]));
            let (key, about) = box_key(address, &id, shares);
            boxes.extend(seal(&key, &about, recovery.seed().as_ref()));
        }
        Ok(Self { id, slots, boxes })
    }

    /// Whether it has the form of one that [`HelperSet::make`] makes.
    pub fn is_whole(&self) -> bool {
        majorities(self.slots.len()).is_some_and(|m| self.boxes.len() == m.len() * BOX_BYTES)
            && self.slots.iter().enumerate().all(|(i, slot)| {
                slot.answer.len() == SEALED_BYTES
                    && slot.share.len() == SEALED_BYTES
                    && self.slots[..i]
                        .iter()
                        .all(|s| s.token_hash != slot.token_hash)
            })
    }

    /// What the recovery key signs to have the home keep this set. Every
    /// field of a whole one is of fixed length, so its number of helpers
    /// says where each begins.
    pub fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new().chain_update(SET).chain_update(self.id);
        hash.update([self.slots.len() as u8]);
        for slot in &self.slots {
            hash.update(slot.token_hash);
            hash.update(slot.answer_hash);
            hash.update(&slot.answer);
            hash.update(&slot.share);
        }
        hash.chain_update(&self.boxes).finalize().into()
    }
}

/// What the recovery key signs to have the home drop the helper in `slot`
/// of the set `id`, or all of it, at once.
pub fn drop_digest(id: &SetId, slot: Option<u8>) -> [u8; 32] {
    Sha256::new()
        .chain_update(DROP)
        .chain_update(id)
        .chain_update([slot.unwrap_or(u8::MAX)])
        .finalize()
        .into()
}

/// The token by which a helper's app looks up the set of the account of
/// `owner` at `address`: only the two of them can make it, each from their
/// own key `own` and the `other`'s.
pub fn token(
    own: &SigningKey,
    other: &PublicKey,
    owner: &PublicKey,
    address: &Address,
) -> Result<Zeroizing<[u8; 32]>, HelperError> {
    let other = other.agreement_key().ok_or(HelperError::BadKey)?;
    let shared = own
        .agreement_secret()
        .diffie_hellman(&x25519_dalek::PublicKey::from(other));
    let mut info = TOKEN.to_vec();
    info.extend_from_slice(owner.as_bytes());
    info.extend_from_slice(address.to_string().as_bytes());
    Ok(expand(shared.as_bytes(), &info))
}

/// The id of the request whose holder has `token`: nobody else can make a
/// request of the same one.
pub fn request_id(token: &[u8; 32]) -> [u8; 32] {
    Sha256::new()
        .chain_update(REQUEST)
        .chain_update(token)
        .finalize()
        .into()
}

/// The code of the `request` with this `key` for the account at `address`,
/// which its device says it `asked` for then (Unix seconds), and what ties it
/// to what the helpers pass on (`tie`). Its person reads it to them.
///
/// The first 80 bits say which device: they are made of the request, so it is
/// the code of no other. They are no secret. Whoever knows the code can't
/// have a request of their own answered with it, nor the home change this one.
///
/// The other 40, the word, say that what the device is given comes from who
/// was told the code, and not from the home alone. They are random, and
/// nothing the home has can show it whether a guess is right. They also cover
/// the first part, so that a slip anywhere makes the code no request's.
pub fn new_code(
    address: &Address,
    request: &[u8; 32],
    key: &[u8; 32],
    asked: i64,
) -> (String, Zeroizing<[u8; 32]>) {
    let word: [u8; WORD_BYTES] = random_bytes();
    let digest = request_digest(address, request, key, asked);
    let mut bytes = masked(device_part(&digest), &word).to_vec();
    bytes.extend_from_slice(&word);
    let bits = bytes.iter().fold(0u128, |n, b| n << 8 | u128::from(*b));
    let mut code = String::new();
    for i in 0..CODE_CHARS {
        if i > 0 && i % 4 == 0 {
            code.push('-');
        }
        let value = bits >> (5 * (CODE_CHARS - 1 - i)) & 31;
        code.push(ALPHABET[value as usize] as char);
    }
    (code, tie_of(&word, &digest))
}

/// What ties what is passed on for this request to its code, where `typed`
/// is that; None where it isn't. Case, spaces and dashes don't matter, and I,
/// L and O are read as 1, 1 and 0.
pub fn tie(
    typed: &str,
    address: &Address,
    request: &[u8; 32],
    key: &[u8; 32],
    asked: i64,
) -> Option<Zeroizing<[u8; 32]>> {
    let (device, word) = parts(typed)?;
    let digest = request_digest(address, request, key, asked);
    (masked(device_part(&digest), &word) == device).then(|| tie_of(&word, &digest))
}

/// Whether `typed` has the form of a code.
pub fn is_code(typed: &str) -> bool {
    parts(typed).is_some()
}

fn parts(typed: &str) -> Option<([u8; DEVICE_BYTES], [u8; WORD_BYTES])> {
    let mut bits = 0u128;
    let mut chars = 0;
    for c in typed.chars().filter(|c| !matches!(c, '-' | ' ')) {
        let c = match c.to_ascii_uppercase() {
            'I' | 'L' => '1',
            'O' => '0',
            c => c,
        };
        let value = ALPHABET.iter().position(|a| char::from(*a) == c)?;
        chars += 1;
        if chars > CODE_CHARS {
            return None;
        }
        bits = bits << 5 | value as u128;
    }
    if chars != CODE_CHARS {
        return None;
    }
    let bytes = bits.to_be_bytes();
    let (device, word) = bytes[1..].split_at(DEVICE_BYTES);
    Some((device.try_into().ok()?, word.try_into().ok()?))
}

/// All that a request is. Everything but the address, which comes last, is
/// of fixed length.
fn request_digest(address: &Address, request: &[u8; 32], key: &[u8; 32], asked: i64) -> [u8; 32] {
    Sha256::new()
        .chain_update(CODE)
        .chain_update(request)
        .chain_update(key)
        .chain_update(asked.to_be_bytes())
        .chain_update(address.to_string())
        .finalize()
        .into()
}

fn device_part(digest: &[u8; 32]) -> [u8; DEVICE_BYTES] {
    let mut part = [0u8; DEVICE_BYTES];
    let params = Params::new(CODE_MEMORY_KIB, 1, 1, Some(DEVICE_BYTES)).expect("valid parameters");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(digest, CODE, &mut part)
        .expect("the label is long enough a salt");
    part
}

/// Whoever has the code can take this off again.
fn masked(mut part: [u8; DEVICE_BYTES], word: &[u8; WORD_BYTES]) -> [u8; DEVICE_BYTES] {
    for (byte, mask) in part.iter_mut().zip(expand(word, MASK).iter()) {
        *byte ^= mask;
    }
    part
}

fn tie_of(word: &[u8; WORD_BYTES], digest: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    expand(word, &[TIE, digest].concat())
}

/// The answer key that `sealed` holds for the helper with the key `own`, in
/// `slot` of the set `id` of the account at `address`.
pub fn open_answer(
    own: &SigningKey,
    address: &Address,
    id: &SetId,
    slot: u8,
    sealed: &[u8],
) -> Result<Zeroizing<[u8; 32]>, HelperError> {
    opened(
        &bound(ANSWER, address, id, slot),
        &own.agreement_secret(),
        sealed,
    )
}

/// Seals the helper's share, as the home keeps it in `sealed`, to the `key`
/// of the `request` they said yes to, with the identity key of the `owner`
/// as they know it. Only who has the code can make or open it (`tie`).
#[allow(clippy::too_many_arguments)]
pub fn pass_on(
    own: &SigningKey,
    owner: &PublicKey,
    address: &Address,
    id: &SetId,
    slot: u8,
    sealed: &[u8],
    tie: &[u8; 32],
    key: &[u8; 32],
) -> Result<Vec<u8>, HelperError> {
    let share = opened(
        &bound(SHARE, address, id, slot),
        &own.agreement_secret(),
        sealed,
    )?;
    let mut plain = Zeroizing::new([0u8; 64]);
    plain[..32].copy_from_slice(share.as_ref());
    plain[32..].copy_from_slice(owner.as_bytes());
    let label = passing(address, id, slot, tie);
    Ok(sealed_box::seal(&label, key, plain.as_ref()))
}

/// Why what was passed on gives no account back.
#[derive(Debug, PartialEq, Eq)]
pub struct Short {
    /// The slots whose parts open: they come from who knows the code's word.
    pub opened: BTreeSet<u8>,
    /// Those who sent them know the account by different keys.
    pub differ: bool,
}

/// The recovery key and the identity key of its account, from the shares
/// `passed` on to the request of which this device has the `secret` and the
/// `tie`, by slot. Those of a majority must name the same account: the home
/// alone could have made up another. One that was changed or isn't the
/// helper's is no matter where a majority of the others is there. The first
/// of each slot counts alone, and there are five at most, so whoever doesn't
/// know the code's word can't try many at once.
pub fn give_back(
    secret: &[u8; 32],
    address: &Address,
    id: &SetId,
    tie: &[u8; 32],
    passed: &[(u8, Vec<u8>)],
    boxes: &[u8],
) -> Result<(RecoveryKey, PublicKey), Short> {
    let secret = x25519_dalek::StaticSecret::from(*secret);
    let mut accounts: BTreeMap<[u8; 32], BTreeMap<u8, Zeroizing<[u8; 32]>>> = BTreeMap::new();
    let mut seen: BTreeSet<u8> = BTreeSet::new();
    for (slot, sealed) in passed {
        if *slot >= MOST_HELPERS || !seen.insert(*slot) {
            continue;
        }
        let label = passing(address, id, *slot, tie);
        let Ok(plain) = sealed_box::open(&label, &secret, sealed) else {
            continue;
        };
        let Some((share, owner)) = plain.split_first_chunk::<32>() else {
            continue;
        };
        let Ok(owner) = <[u8; 32]>::try_from(owner) else {
            continue;
        };
        let shares = accounts.entry(owner).or_default();
        shares.insert(*slot, Zeroizing::new(*share));
    }
    let majorities = (3..=5)
        .filter_map(majorities)
        .find(|m| m.len() * BOX_BYTES == boxes.len())
        .unwrap_or_default();
    for (owner, shares) in &accounts {
        let Ok(owner) = PublicKey::from_bytes(owner) else {
            continue;
        };
        for (slots, sealed) in majorities.iter().zip(boxes.chunks(BOX_BYTES)) {
            let Some(shares) = slots
                .iter()
                .map(|slot| Some((*slot, &**shares.get(slot)?)))
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let (key, about) = box_key(address, id, shares.into_iter());
            if let Ok(seed) = open(&key, &about, sealed)
                && let Ok(seed) = seed.as_slice().try_into()
            {
                return Ok((RecoveryKey::from_seed(seed), owner));
            }
        }
    }
    Err(Short {
        opened: accounts
            .values()
            .flat_map(BTreeMap::keys)
            .copied()
            .collect(),
        differ: accounts.len() > 1,
    })
}

/// The slots of each smallest majority of `helpers`, the lowest first.
fn majorities(helpers: usize) -> Option<Vec<Vec<u8>>> {
    let needed = majority(helpers)?;
    Some(
        (0u8..1 << helpers)
            .filter(|chosen| chosen.count_ones() as usize == needed)
            .map(|chosen| {
                (0..helpers as u8)
                    .filter(|s| chosen >> s & 1 == 1)
                    .collect()
            })
            .collect(),
    )
}

/// The key of the box that these shares open together, given in the order
/// of their slots, and what is bound into it.
fn box_key<'a>(
    address: &Address,
    id: &SetId,
    shares: impl Iterator<Item = (u8, &'a [u8; 32])>,
) -> (Zeroizing<[u8; 32]>, Vec<u8>) {
    let mut about = bound(BOX, address, id, u8::MAX);
    let mut together = Zeroizing::new(Vec::with_capacity(5 * 32));
    for (slot, share) in shares {
        about.push(slot);
        together.extend_from_slice(share);
    }
    (expand(&together, &about), about)
}

/// `label` for one slot of one set of one account. The parts before the
/// address, which comes last but for a box's slots, are of fixed length.
fn bound(label: &[u8], address: &Address, id: &SetId, slot: u8) -> Vec<u8> {
    let mut bound = label.to_vec();
    bound.extend_from_slice(id);
    bound.push(slot);
    bound.extend_from_slice(address.to_string().as_bytes());
    bound.push(0);
    bound
}

fn passing(address: &Address, id: &SetId, slot: u8, tie: &[u8; 32]) -> Vec<u8> {
    let mut label = bound(PASS, address, id, slot);
    label.extend_from_slice(tie);
    label
}

fn opened(
    label: &[u8],
    secret: &x25519_dalek::StaticSecret,
    sealed: &[u8],
) -> Result<Zeroizing<[u8; 32]>, HelperError> {
    let plain = sealed_box::open(label, secret, sealed).map_err(|_| HelperError::Unopened)?;
    let mut key: [u8; 32] = plain
        .as_slice()
        .try_into()
        .map_err(|_| HelperError::Unopened)?;
    let kept = Zeroizing::new(key);
    key.zeroize();
    Ok(kept)
}

fn expand(secret: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, secret)
        .expand(info, out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    out
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// A one-time key for a request: its secret and public halves.
pub fn request_key() -> ([u8; 32], [u8; 32]) {
    let secret = x25519_dalek::StaticSecret::random_from_rng(OsRng);
    let public = x25519_dalek::PublicKey::from(&secret);
    (secret.to_bytes(), public.to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Case {
        owner: SigningKey,
        address: Address,
        helpers: Vec<SigningKey>,
        recovery: RecoveryKey,
        set: HelperSet,
    }

    fn case(count: usize) -> Case {
        let owner = SigningKey::generate();
        let address = Address::parse("ada@home.example").unwrap();
        let helpers: Vec<SigningKey> = (0..count).map(|_| SigningKey::generate()).collect();
        let keys: Vec<PublicKey> = helpers.iter().map(SigningKey::public).collect();
        let recovery = RecoveryKey::generate();
        let set = HelperSet::make(&owner, &address, &keys, &recovery).unwrap();
        Case {
            owner,
            address,
            helpers,
            recovery,
            set,
        }
    }

    impl Case {
        fn passes(&self, slot: u8, tie: &[u8; 32], key: &[u8; 32]) -> Vec<u8> {
            self.passes_of(&self.owner.public(), slot, tie, key)
        }

        fn passes_of(
            &self,
            owner: &PublicKey,
            slot: u8,
            tie: &[u8; 32],
            key: &[u8; 32],
        ) -> Vec<u8> {
            let i = usize::from(slot);
            let (own, sealed) = (&self.helpers[i], &self.set.slots[i].share);
            let id = &self.set.id;
            pass_on(own, owner, &self.address, id, slot, sealed, tie, key).unwrap()
        }
    }

    #[test]
    fn every_majority_gives_the_recovery_key_back_and_no_smaller_group_does() {
        for count in 3..=5 {
            let case = case(count);
            assert!(case.set.is_whole());
            let (secret, key) = request_key();
            let tie = [7; 32];
            for chosen in 0u8..1 << count {
                let passed: Vec<_> = (0..count as u8)
                    .filter(|s| chosen >> s & 1 == 1)
                    .map(|s| (s, case.passes(s, &tie, &key)))
                    .collect();
                let back = give_back(
                    &secret,
                    &case.address,
                    &case.set.id,
                    &tie,
                    &passed,
                    &case.set.boxes,
                );
                if passed.len() > count / 2 {
                    let (back, owner) = back.unwrap();
                    assert_eq!(owner, case.owner.public());
                    assert_eq!(back.to_display(), case.recovery.to_display());
                } else {
                    let opened = passed.iter().map(|(slot, _)| *slot).collect();
                    let short = Short {
                        opened,
                        differ: false,
                    };
                    assert_eq!(back.err(), Some(short), "{chosen:b}");
                }
            }
        }
        for count in [0, 1, 2, 6] {
            let keys: Vec<_> = (0..count)
                .map(|_| SigningKey::generate().public())
                .collect();
            let (owner, address) = (
                SigningKey::generate(),
                Address::parse("a@b.example").unwrap(),
            );
            let made = HelperSet::make(&owner, &address, &keys, &RecoveryKey::generate());
            assert_eq!(made.err(), Some(HelperError::Count));
        }
    }

    #[test]
    fn a_false_share_among_enough_true_ones_is_no_matter() {
        let case = case(5);
        let (secret, key) = request_key();
        let tie = [7; 32];
        let mut passed: Vec<_> = (0..4).map(|s| (s, case.passes(s, &tie, &key))).collect();
        // One of no form, and one sealed as it should be with another share in it.
        passed[0].1 = vec![1; SEALED_BYTES];
        let label = passing(&case.address, &case.set.id, 0, &tie);
        for false_one in [
            passed[0].1.clone(),
            sealed_box::seal(&label, &key, &[9; 32]),
            sealed_box::seal(&label, &key, &[9; 64]),
        ] {
            passed[0].1 = false_one;
            let set = &case.set;
            let back = give_back(&secret, &case.address, &set.id, &tie, &passed, &set.boxes);
            assert_eq!(back.unwrap().0.to_display(), case.recovery.to_display());
        }
    }

    #[test]
    fn what_is_sealed_opens_for_its_helper_account_set_slot_and_request_alone() {
        let case = case(3);
        let (secret, key) = request_key();
        let tie = [7; 32];
        let (own, id, share) = (&case.helpers[0], &case.set.id, &case.set.slots[0].share);
        let elsewhere = Address::parse("ada@other.example").unwrap();
        let pass = |own, address, id, slot, sealed| {
            pass_on(
                own,
                &case.owner.public(),
                address,
                id,
                slot,
                sealed,
                &tie,
                &key,
            )
            .is_ok()
        };
        assert!(pass(own, &case.address, id, 0, share));
        assert!(!pass(&case.helpers[1], &case.address, id, 0, share));
        assert!(!pass(own, &elsewhere, id, 0, share));
        assert!(!pass(own, &case.address, &[0; 16], 0, share));
        assert!(!pass(own, &case.address, id, 1, share));
        // An answer key is no share, and opens as one alone.
        let answer = &case.set.slots[0].answer;
        assert!(!pass(own, &case.address, id, 0, answer));
        let answer = open_answer(own, &case.address, id, 0, answer).unwrap();
        assert_eq!(hash(answer.as_ref()), case.set.slots[0].answer_hash);
        assert!(open_answer(own, &case.address, id, 0, share).is_err());

        let passed: Vec<_> = (0..2).map(|s| (s, case.passes(s, &tie, &key))).collect();
        let back = |secret: &[u8; 32], address, tie: &[u8; 32], passed: &[_]| {
            give_back(secret, address, id, tie, passed, &case.set.boxes).is_ok()
        };
        assert!(back(&secret, &case.address, &tie, &passed));
        assert!(!back(&request_key().0, &case.address, &tie, &passed));
        assert!(!back(&secret, &elsewhere, &tie, &passed));
        assert!(!back(&secret, &case.address, &[8; 32], &passed));
        let swapped = [(1, passed[0].1.clone()), (0, passed[1].1.clone())];
        assert!(!back(&secret, &case.address, &tie, &swapped));
    }

    #[test]
    fn both_make_the_same_token_and_nobody_else_does() {
        let case = case(3);
        let (owner, helper) = (&case.owner, &case.helpers[0]);
        let of = |own: &SigningKey, other: &SigningKey, address: &Address| {
            hash(
                token(own, &other.public(), &owner.public(), address)
                    .unwrap()
                    .as_ref(),
            )
        };
        let kept = case.set.slots[0].token_hash;
        assert_eq!(of(helper, owner, &case.address), kept);
        assert_eq!(of(owner, helper, &case.address), kept);
        assert_ne!(of(&case.helpers[1], owner, &case.address), kept);
        let elsewhere = Address::parse("ada@other.example").unwrap();
        assert_ne!(of(helper, owner, &elsewhere), kept);
        // Two who help each other look two sets up.
        let back = token(helper, &owner.public(), &helper.public(), &case.address).unwrap();
        assert_ne!(hash(back.as_ref()), kept);
    }

    #[test]
    fn a_home_that_was_not_told_the_code_makes_up_no_account() {
        // The home seals a set of its own making to the request's key, and
        // says that friends passed it on.
        let (real, false_one) = (case(3), case(3));
        let (secret, key) = request_key();
        let tie = [7; 32];
        let set = &false_one.set;
        let back = |passed: &[_]| {
            give_back(&secret, &real.address, &set.id, &tie, passed, &set.boxes).ok()
        };
        let made_up = |tie: &[u8; 32]| -> Vec<_> {
            (0..3)
                .map(|s| (s, false_one.passes(s, tie, &key)))
                .collect()
        };
        assert!(back(&made_up(&[0; 32])).is_none());
        // Real friends pass on what it handed them as their share, and each
        // names the account they know.
        let named: Vec<_> = (0..3)
            .map(|s| {
                let owner = real.owner.public();
                (s, false_one.passes_of(&owner, s, &tie, &key))
            })
            .collect();
        assert_eq!(back(&named).unwrap().1, real.owner.public());
        // No majority where they don't name the same one.
        let mut split = made_up(&tie);
        split[0] = named[0].clone();
        split.pop();
        assert!(back(&split).is_none());
        let differ = give_back(&secret, &real.address, &set.id, &tie, &split, &set.boxes);
        let short = Short {
            opened: [0, 1].into(),
            differ: true,
        };
        assert_eq!(differ.err(), Some(short));
    }

    /// Worked out apart from this code (Python's hashlib and hmac, OpenSSL's
    /// Argon2id): the request is 32 bytes of 1, its key 32 of 2, its time 7,
    /// and the word 12 34 56 78 9a.
    const SHOWN: &str = "ETYY-JSTN-WAR0-9HZ2-28T5-CY4T";

    fn shown(typed: &str) -> Option<Zeroizing<[u8; 32]>> {
        let address = Address::parse("ada@home.example").unwrap();
        tie(typed, &address, &[1; 32], &[2; 32], 7)
    }

    #[test]
    fn a_code_is_made_of_its_request_as_written_down() {
        let tied = shown(SHOWN).unwrap();
        assert_eq!(
            hex(tied.as_ref()),
            "3105b1defdd4c1e39497bea202301fc20dd9e0d5b27b86c74f4626a2647681e9"
        );
        assert_eq!(
            shown(&SHOWN.to_lowercase().replace('-', " ")).unwrap(),
            tied
        );
        let address = Address::parse("ada@home.example").unwrap();
        let (first, tied) = new_code(&address, &[1; 32], &[2; 32], 7);
        assert_eq!(first.len(), 29);
        assert_eq!(shown(&first).unwrap(), tied);
        // The word is another each time.
        let (second, _) = new_code(&address, &[1; 32], &[2; 32], 7);
        assert_ne!(shown(&second).unwrap(), tied);
        // Read as people write: a code with these in it.
        let (code, asked) = (0..)
            .map(|asked| (new_code(&address, &[1; 32], &[2; 32], asked).0, asked))
            .find(|(code, _)| code.contains('1') && code.contains('0'))
            .unwrap();
        for one in ["i", "L"] {
            let typed = code.replace('1', one).replace('0', "o");
            assert!(tie(&typed, &address, &[1; 32], &[2; 32], asked).is_some());
        }
    }

    #[test]
    fn whoever_knows_a_code_has_no_other_request_answered_with_it() {
        let address = Address::parse("ada@home.example").unwrap();
        let elsewhere = Address::parse("ada@other.example").unwrap();
        for (address, id, key, asked) in [
            (&elsewhere, 1, 2, 7),
            (&address, 3, 2, 7),
            (&address, 1, 3, 7),
            (&address, 1, 2, 8),
        ] {
            assert!(tie(SHOWN, address, &[id; 32], &[key; 32], asked).is_none());
        }
    }

    #[test]
    fn a_slip_anywhere_in_a_code_makes_it_no_requests() {
        for at in (0..SHOWN.len()).filter(|at| at % 5 != 4) {
            let mut typed = SHOWN.as_bytes().to_vec();
            typed[at] = if typed[at] == b'7' { b'8' } else { b'7' };
            let typed = String::from_utf8(typed).unwrap();
            assert!(is_code(&typed) && shown(&typed).is_none(), "{at}");
        }
        for none in [
            "",
            &SHOWN[1..],
            &format!("{SHOWN}A"),
            &format!("U{}", &SHOWN[1..]),
        ] {
            assert!(!is_code(none) && shown(none).is_none(), "{none}");
        }
    }

    #[test]
    fn the_word_of_a_code_is_guessed_once_each_time() {
        let case = case(3);
        let (secret, key) = request_key();
        let (wrong, right) = ([6; 32], [7; 32]);
        let of = |tie: &[u8; 32]| [0, 1].map(|s| (s, case.passes(s, tie, &key)));
        let set = &case.set;
        let back =
            |passed: &[_]| give_back(&secret, &case.address, &set.id, &right, passed, &set.boxes);
        let none = Some(Short {
            opened: BTreeSet::new(),
            differ: false,
        });
        assert!(back(&of(&right)).is_ok());
        assert_eq!(back(&[of(&wrong), of(&right)].concat()).err(), none);
        // Nor in places that no friend has.
        let beyond = [5, 6, 255].map(|s| {
            let label = passing(&case.address, &set.id, s, &right);
            (s, sealed_box::seal(&label, &key, &[1; 64]))
        });
        assert_eq!(back(&beyond).err(), none);
        // One that doesn't open is told from the others.
        let mixed = [of(&right)[0].clone(), of(&wrong)[1].clone()];
        assert_eq!(back(&mixed).err().unwrap().opened, [0].into());
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn an_order_covers_all_that_is_kept() {
        let set = case(4).set;
        let mut seen = std::collections::BTreeSet::from([set.digest()]);
        let changes: [fn(&mut HelperSet); 7] = [
            |s| s.id[0] ^= 1,
            |s| s.slots[3].token_hash[0] ^= 1,
            |s| s.slots[3].answer_hash[0] ^= 1,
            |s| s.slots[3].answer[0] ^= 1,
            |s| s.slots[3].share[0] ^= 1,
            |s| s.boxes[0] ^= 1,
            |s| s.slots.swap(0, 1),
        ];
        for change in changes {
            let mut changed = set.clone();
            change(&mut changed);
            assert!(seen.insert(changed.digest()));
        }
        assert!(seen.insert(drop_digest(&set.id, None)));
        assert!(seen.insert(drop_digest(&set.id, Some(0))));
        for spoil in [
            |s: &mut HelperSet| s.boxes.truncate(BOX_BYTES * 3),
            |s: &mut HelperSet| s.slots.truncate(3),
            |s: &mut HelperSet| s.slots[0].share.push(0),
            |s: &mut HelperSet| s.slots[0] = s.slots[1].clone(),
        ] {
            let mut spoiled = set.clone();
            spoil(&mut spoiled);
            assert!(!spoiled.is_whole());
        }
    }
}
