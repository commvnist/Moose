//! Sealing to an X25519 public key, for one recipient who holds the private
//! half: an ephemeral key agreement, HKDF-SHA256 over the shared secret with
//! a label and both public keys in its info, then XChaCha20-Poly1305. The
//! output is the ephemeral public key, the nonce and the ciphertext.
//!
//! Each use has its own label, so a box sealed for one purpose never opens
//! as another. Binding the recipient's key into the derivation means a box
//! opens only under the key it was sealed to.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand_core::RngCore;

use crate::chance::OsRng;
use sha2::Sha256;
use zeroize::Zeroizing;

const KEY: usize = 32;
const NONCE: usize = 24;

const TAG: usize = 16;

/// Why a box did not open.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unopened {
    /// Shorter than its ephemeral key, nonce and tag: not a box at all.
    Short,
    /// The key or label does not open it, or it was changed.
    Failed,
}

pub(crate) fn seal(label: &[u8], recipient: &[u8; KEY], plaintext: &[u8]) -> Vec<u8> {
    let ephemeral = x25519_dalek::StaticSecret::random_from_rng(OsRng);
    let mut nonce = [0u8; NONCE];
    OsRng.fill_bytes(&mut nonce);
    let ephemeral_public = x25519_dalek::PublicKey::from(&ephemeral);
    let shared = ephemeral.diffie_hellman(&x25519_dalek::PublicKey::from(*recipient));
    let key = derive(
        label,
        shared.as_bytes(),
        ephemeral_public.as_bytes(),
        recipient,
    );
    let ciphertext = XChaCha20Poly1305::new(key.as_ref().into())
        .encrypt(XNonce::from_slice(&nonce), plaintext)
        .expect("XChaCha20-Poly1305 encryption cannot fail for in-memory buffers");
    let mut out = ephemeral_public.as_bytes().to_vec();
    out.extend_from_slice(&nonce);
    out.extend(ciphertext);
    out
}

pub(crate) fn open(
    label: &[u8],
    secret: &x25519_dalek::StaticSecret,
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, Unopened> {
    if sealed.len() < KEY + NONCE + TAG {
        return Err(Unopened::Short);
    }
    let (ephemeral, rest) = sealed.split_at(KEY);
    let (nonce, ciphertext) = rest.split_at(NONCE);
    let ephemeral: [u8; KEY] = ephemeral.try_into().expect("split at 32");
    let recipient = x25519_dalek::PublicKey::from(secret);
    let shared = secret.diffie_hellman(&x25519_dalek::PublicKey::from(ephemeral));
    let key = derive(label, shared.as_bytes(), &ephemeral, recipient.as_bytes());
    XChaCha20Poly1305::new(key.as_ref().into())
        .decrypt(XNonce::from_slice(nonce), ciphertext)
        .map(Zeroizing::new)
        .map_err(|_| Unopened::Failed)
}

fn derive(
    label: &[u8],
    shared: &[u8],
    ephemeral: &[u8; KEY],
    recipient: &[u8; KEY],
) -> Zeroizing<[u8; KEY]> {
    let mut info = label.to_vec();
    info.extend_from_slice(ephemeral);
    info.extend_from_slice(recipient);
    let mut out = Zeroizing::new([0u8; KEY]);
    Hkdf::<Sha256>::new(None, shared)
        .expand(&info, out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_opens_only_with_its_recipients_key_and_label() {
        let secret = x25519_dalek::StaticSecret::random_from_rng(OsRng);
        let public = *x25519_dalek::PublicKey::from(&secret).as_bytes();
        let sealed = seal(b"label a", &public, b"hello");
        assert_eq!(
            open(b"label a", &secret, &sealed).unwrap().as_slice(),
            b"hello"
        );
        assert_eq!(open(b"label b", &secret, &sealed), Err(Unopened::Failed));
        let other = x25519_dalek::StaticSecret::random_from_rng(OsRng);
        assert_eq!(open(b"label a", &other, &sealed), Err(Unopened::Failed));
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(open(b"label a", &secret, &changed), Err(Unopened::Failed));
        // An empty plaintext gives the shortest box; one byte less is short.
        let empty = seal(b"label a", &public, b"");
        assert_eq!(empty.len(), KEY + NONCE + TAG);
        assert!(open(b"label a", &secret, &empty).unwrap().is_empty());
        assert_eq!(
            open(b"label a", &secret, &empty[..KEY + NONCE + TAG - 1]),
            Err(Unopened::Short)
        );
    }

    #[test]
    fn the_derived_key_binds_the_recipients_public_key() {
        // A low-order "recipient" key gives the all-zero shared secret
        // whatever the ephemeral key; only the recipient key in the
        // derivation tells two such boxes apart.
        let shared = [0u8; KEY];
        let ephemeral = [9u8; KEY];
        assert_ne!(
            *derive(b"l", &shared, &ephemeral, &[1u8; KEY]),
            *derive(b"l", &shared, &ephemeral, &[2u8; KEY])
        );
    }
}
