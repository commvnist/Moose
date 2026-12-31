//! Linking a device from one that is signed in. The new device shows, in a
//! link (a QR code), only what its one-time X25519 public key hashes to. The
//! signed-in device then sends its own one-time key through the relay, and
//! only after that does the new device send its key, sealed to that one. Both
//! work out a 6-digit code from the two keys: the new device shows it, and the
//! person types it into the signed-in one.
//!
//! So whoever stands between the two, in the relay or in place of the link,
//! must settle on the keys it puts there before it sees the other side's: it
//! has one guess at the code, 1 in 1,000,000. Were a key shown first, it
//! could try keys until one gave the same code. One side's hash is enough for
//! that, as the other's key is sent only once that hash is known.
//!
//! Each message after the first is sealed to the other side's one-time key,
//! with a label of its own.

use moose_crypto::chance::OsRng;
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

use moose_crypto::sealed_box;

const TO_SIGNED_IN: &[u8] = b"moose link v2: to the signed-in device";
const TO_NEW_DEVICE: &[u8] = b"moose link v2: to the new device";
const CODE: &[u8] = b"moose link v2: code";
const SHOWN: &[u8] = b"moose link v2: key";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LinkError {
    #[error("that message isn't from this link")]
    Unopened,
}

/// A one-time X25519 key: its secret and public halves.
pub fn new_key() -> ([u8; 32], [u8; 32]) {
    let secret = x25519_dalek::StaticSecret::random_from_rng(OsRng);
    let public = x25519_dalek::PublicKey::from(&secret);
    (secret.to_bytes(), public.to_bytes())
}

/// What the new device's link shows of its key: the key itself comes later,
/// and no other one can take its place.
pub fn shown(new_device: &[u8; 32]) -> [u8; 32] {
    Sha256::new()
        .chain_update(SHOWN)
        .chain_update(new_device)
        .finalize()
        .into()
}

/// The 6-digit code for this pair of keys.
pub fn code(new_device: &[u8; 32], signed_in: &[u8; 32]) -> String {
    let digest = Sha256::new()
        .chain_update(CODE)
        .chain_update(new_device)
        .chain_update(signed_in)
        .finalize();
    let n = u32::from_be_bytes(digest[..4].try_into().expect("4 bytes")) % 1_000_000;
    format!("{n:06}")
}

/// Seals the new device's key and a message to the signed-in device's key.
pub fn seal_to_signed_in(signed_in: &[u8; 32], new_device: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    let whole = [new_device.as_slice(), plaintext].concat();
    sealed_box::seal(TO_SIGNED_IN, signed_in, &whole)
}

/// Opens what the new device sealed, with the signed-in device's secret: its
/// key, which has to be the one its link showed (`shown`), and the message.
pub fn open_as_signed_in(
    secret: &[u8; 32],
    link: &[u8; 32],
    sealed: &[u8],
) -> Result<([u8; 32], Vec<u8>), LinkError> {
    let whole = open(TO_SIGNED_IN, secret, sealed)?;
    let (key, message) = whole.split_first_chunk().ok_or(LinkError::Unopened)?;
    if shown(key) != *link {
        return Err(LinkError::Unopened);
    }
    Ok((*key, message.to_vec()))
}

/// Seals a message from the signed-in device to the new device's key.
pub fn seal_to_new_device(new_device: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    sealed_box::seal(TO_NEW_DEVICE, new_device, plaintext)
}

/// Opens a message the signed-in device sealed, with the new device's
/// secret.
pub fn open_as_new_device(
    secret: &[u8; 32],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, LinkError> {
    open(TO_NEW_DEVICE, secret, sealed)
}

fn open(label: &[u8], secret: &[u8; 32], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, LinkError> {
    let secret = x25519_dalek::StaticSecret::from(*secret);
    sealed_box::open(label, &secret, sealed).map_err(|_| LinkError::Unopened)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_opens_only_for_its_recipient_and_direction() {
        let (new_secret, new_public) = new_key();
        let (signed_secret, signed_public) = new_key();
        let link = shown(&new_public);
        let up = seal_to_signed_in(&signed_public, &new_public, b"device key");
        assert_eq!(
            open_as_signed_in(&signed_secret, &link, &up),
            Ok((new_public, b"device key".to_vec()))
        );
        assert_eq!(
            open_as_signed_in(&new_secret, &link, &up),
            Err(LinkError::Unopened)
        );
        // A message sealed one way never opens as the other, even under the
        // same key.
        let down = seal_to_new_device(&new_public, b"account");
        assert_eq!(
            open_as_new_device(&new_secret, &down).unwrap().as_slice(),
            b"account"
        );
        let reflected = seal_to_signed_in(&new_public, &signed_public, b"account");
        assert_eq!(
            open_as_new_device(&new_secret, &reflected),
            Err(LinkError::Unopened)
        );
        assert_eq!(
            open_as_new_device(&new_secret, b"short"),
            Err(LinkError::Unopened)
        );
    }

    /// Someone between the two devices, who has the new device's link and
    /// gave the signed-in one a link of its own.
    #[test]
    fn who_picks_a_key_after_seeing_the_other_s_gets_no_further_than_one_guess() {
        let (_, new_public) = new_key();
        let (signed_secret, signed_public) = new_key();
        let between = |n: u32| {
            let mut key = [7; 32];
            key[..4].copy_from_slice(&n.to_be_bytes());
            key
        };
        // Its link says which key it will have towards the signed-in device,
        // whose key it hears then: another that would give the code the new
        // device shows isn't taken.
        let link = shown(&between(0));
        let shows = code(&new_public, &between(1));
        let fits = (0..)
            .map(between)
            .find(|k| code(k, &signed_public) == shows)
            .unwrap();
        let sealed = seal_to_signed_in(&signed_public, &fits, b"its device key");
        assert_eq!(
            open_as_signed_in(&signed_secret, &link, &sealed),
            Err(LinkError::Unopened)
        );
        // And while it picks its key towards the new device, all it has of
        // that one's is what the link shows: a key that fits this gives
        // another code with the key itself.
        let wants = code(&between(0), &signed_public);
        let link = shown(&new_public);
        let misses = (0..)
            .map(between)
            .filter(|k| code(&link, k) == wants)
            .take(3)
            .filter(|k| code(&new_public, k) != wants)
            .count();
        assert!(misses >= 2, "{misses} of 3 missed");
    }

    #[test]
    fn the_code_is_six_digits_that_depend_on_both_keys_and_their_roles() {
        // SHA-256("moose link v2: code" || [1; 32] || [2; 32]), first 4
        // bytes big-endian, mod 1,000,000, worked out apart from this code
        // (Python hashlib).
        assert_eq!(code(&[1; 32], &[2; 32]), "409629");
        let codes: std::collections::BTreeSet<String> =
            (0..=255u8).map(|b| code(&[1; 32], &[b; 32])).collect();
        assert!(codes.len() > 250, "{} distinct codes", codes.len());
        assert!(
            codes
                .iter()
                .all(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit()))
        );
        assert_ne!(code(&[1; 32], &[2; 32]), code(&[2; 32], &[1; 32]));
    }
}
