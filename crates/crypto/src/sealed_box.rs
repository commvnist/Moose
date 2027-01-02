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
use crate::keys::{PublicKey, SigningKey};
use sha2::Sha256;
use zeroize::Zeroizing;

const KEY: usize = 32;
const NONCE: usize = 24;

const TAG: usize = 16;
/// How much longer a box is than what it holds.
pub const OVERHEAD: usize = KEY + NONCE + TAG;

/// The X25519 public half of a validated key, or None for a low-order point.
/// Used across crates by identity and e2ee; this module is deliberately not
/// re-exported by the `moose-core` compatibility crate.
pub fn agreement_key(public: &PublicKey) -> Option<[u8; KEY]> {
    public.agreement_key()
}

/// The X25519 public key in `bytes`, if something can be sealed to it: none of
/// another length, written in another way than the usual one, or of small
/// order, whose boxes anybody opens.
pub fn seal_key(bytes: &[u8]) -> Option<[u8; KEY]> {
    let key: [u8; KEY] = bytes.try_into().ok()?;
    // The prime is 2^255 - 19: what is as high stands for a lower number too.
    let high = key[31] & 0x80 != 0
        || key[31] == 0x7f && key[1..31].iter().all(|b| *b == 0xff) && key[0] >= 0xed;
    // Any secret is a multiple of 8, so a point of small order gives zero.
    let shared = x25519_dalek::StaticSecret::from([1; KEY])
        .diffie_hellman(&x25519_dalek::PublicKey::from(key));
    (!high && shared.was_contributory()).then_some(key)
}

/// Seals `plaintext` to `recipient` under `label`, or None when the key has
/// no usable X25519 half.
pub fn seal_to(label: &[u8], recipient: &PublicKey, plaintext: &[u8]) -> Option<Vec<u8>> {
    Some(seal(label, &recipient.agreement_key()?, plaintext))
}

/// Opens a box sealed to the signing key `secret`'s agreement half.
pub fn open_for(
    label: &[u8],
    secret: &SigningKey,
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, Unopened> {
    open(label, &secret.agreement_secret(), sealed)
}

/// The X25519 shared secret between `secret` and `public`, or None when
/// `public` has no usable agreement half.
pub fn agree(secret: &SigningKey, public: &PublicKey) -> Option<Zeroizing<[u8; KEY]>> {
    Some(agree_bytes(secret, &public.agreement_key()?))
}

/// The X25519 shared secret between `secret` and an X25519 public key.
pub fn agree_bytes(secret: &SigningKey, public: &[u8; KEY]) -> Zeroizing<[u8; KEY]> {
    let shared = secret
        .agreement_secret()
        .diffie_hellman(&x25519_dalek::PublicKey::from(*public));
    Zeroizing::new(*shared.as_bytes())
}

/// Why a box did not open.
#[derive(Debug, PartialEq, Eq)]
pub enum Unopened {
    /// Shorter than its ephemeral key, nonce and tag: not a box at all.
    Short,
    /// The key or label does not open it, or it was changed.
    Failed,
}

pub fn seal(label: &[u8], recipient: &[u8; KEY], plaintext: &[u8]) -> Vec<u8> {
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

pub fn open(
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
    fn seal_key_refuses_what_anybody_opens() {
        let secret = x25519_dalek::StaticSecret::random_from_rng(OsRng);
        let good = *x25519_dalek::PublicKey::from(&secret).as_bytes();
        assert_eq!(seal_key(&good), Some(good));
        let number = |low: u8| {
            let mut key = [0; KEY];
            key[0] = low;
            key
        };
        let prime = |low: u8| {
            let mut key = [0xff; KEY];
            (key[0], key[31]) = (low, 0x7f);
            key
        };
        let order_8 = [
            0xe0, 0xeb, 0x7a, 0x7c, 0x3b, 0x41, 0xb8, 0xae, 0x16, 0x56, 0xe3, 0xfa, 0xf1, 0x9f,
            0xc4, 0x6a, 0xda, 0x09, 0x8d, 0xeb, 0x9c, 0x32, 0xb1, 0xfd, 0x86, 0x62, 0x05, 0x16,
            0x5f, 0x49, 0xb8, 0x00,
        ];
        // The prime less one, the prime, and nine in another way of writing.
        for bad in [
            number(0),
            number(1),
            order_8,
            prime(0xec),
            prime(0xed),
            prime(0xf6),
        ] {
            assert_eq!(seal_key(&bad), None, "{bad:?}");
        }
        assert_eq!(seal_key(&number(9)), Some(number(9)));
        let mut high = good;
        high[31] |= 0x80;
        assert_eq!(seal_key(&high), None);
        assert_eq!(seal_key(&good[..31]), None);
        assert_eq!(seal_key(&[good.as_slice(), &[0]].concat()), None);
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
