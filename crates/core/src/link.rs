//! Linking a device from one that is signed in. The new device shows its
//! one-time X25519 public key in a link (a QR code), so the signed-in
//! device learns it from the screen, not the relay. The signed-in
//! device's one-time key reaches the new device through the relay, so the
//! new device shows a 4-digit code made from both keys and the person
//! types it into the signed-in device: a relay that swapped keys doesn't
//! know the new device's key, so its key gives the same code only by a
//! 1 in 10,000 chance. Each message after the first is sealed to the
//! other side's one-time key, with a label of its own.

use rand_core::OsRng;
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::sealed_box;

const TO_SIGNED_IN: &[u8] = b"comvoip link v1: to the signed-in device";
const TO_NEW_DEVICE: &[u8] = b"comvoip link v1: to the new device";
const CODE: &[u8] = b"comvoip link v1: code";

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

/// The 4-digit code both devices show for this pair of keys.
pub fn code(new_device: &[u8; 32], signed_in: &[u8; 32]) -> String {
    let digest = Sha256::new()
        .chain_update(CODE)
        .chain_update(new_device)
        .chain_update(signed_in)
        .finalize();
    let n = u32::from_be_bytes(digest[..4].try_into().expect("4 bytes")) % 10_000;
    format!("{n:04}")
}

/// Seals a message from the new device to the signed-in device's key.
pub fn seal_to_signed_in(signed_in: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    sealed_box::seal(TO_SIGNED_IN, signed_in, plaintext)
}

/// Opens a message the new device sealed, with the signed-in device's
/// secret.
pub fn open_as_signed_in(
    secret: &[u8; 32],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, LinkError> {
    open(TO_SIGNED_IN, secret, sealed)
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
        let up = seal_to_signed_in(&signed_public, b"device key");
        assert_eq!(
            open_as_signed_in(&signed_secret, &up).unwrap().as_slice(),
            b"device key"
        );
        assert_eq!(
            open_as_signed_in(&new_secret, &up),
            Err(LinkError::Unopened)
        );
        // A message sealed one way never opens as the other, even under the
        // same key.
        let down = seal_to_new_device(&new_public, b"account");
        assert_eq!(
            open_as_new_device(&new_secret, &down).unwrap().as_slice(),
            b"account"
        );
        let reflected = seal_to_signed_in(&new_public, b"account");
        assert_eq!(
            open_as_new_device(&new_secret, &reflected),
            Err(LinkError::Unopened)
        );
        assert_eq!(
            open_as_new_device(&new_secret, b"short"),
            Err(LinkError::Unopened)
        );
    }

    #[test]
    fn the_code_is_four_digits_that_depend_on_both_keys_and_their_roles() {
        // SHA-256("comvoip link v1: code" || [1; 32] || [2; 32]), first 4
        // bytes big-endian, mod 10,000, worked out apart from this code
        // (Python hashlib).
        assert_eq!(code(&[1; 32], &[2; 32]), "2124");
        let codes: std::collections::BTreeSet<String> =
            (0..=255u8).map(|b| code(&[1; 32], &[b; 32])).collect();
        assert!(codes.len() > 240, "{} distinct codes", codes.len());
        assert!(
            codes
                .iter()
                .all(|c| c.len() == 4 && c.bytes().all(|b| b.is_ascii_digit()))
        );
        assert_ne!(code(&[1; 32], &[2; 32]), code(&[2; 32], &[1; 32]));
    }
}
