//! Seals an input's content as its sender would, with what is random there
//! fixed here, so that the reader under test gets past the seal.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

pub const NONCE: [u8; 24] = [3; 24];

/// The ciphertext and its tag, under [`NONCE`].
pub fn sealed(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> Vec<u8> {
    XChaCha20Poly1305::new(key.into())
        .encrypt(XNonce::from_slice(&NONCE), Payload { msg, aad })
        .expect("a buffer in memory can be sealed")
}

/// The nonce, then [`sealed`].
pub fn with_nonce(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> Vec<u8> {
    [&NONCE[..], &sealed(key, aad, msg)].concat()
}

/// A key made from `secret` for the use `label` names.
pub fn derived(secret: &[u8; 32], label: &[u8]) -> [u8; 32] {
    let mut key = [0; 32];
    Hkdf::<Sha256>::new(None, secret)
        .expand(label, &mut key)
        .expect("32 bytes is a valid HKDF length");
    key
}

pub fn public(secret: &[u8; 32]) -> [u8; 32] {
    *PublicKey::from(&StaticSecret::from(*secret)).as_bytes()
}

/// A box for one recipient, as moose-core's `sealed_box` makes it.
pub fn boxed(label: &[u8], recipient: &[u8; 32], msg: &[u8]) -> Vec<u8> {
    let secret = StaticSecret::from([4; 32]);
    let ephemeral = PublicKey::from(&secret);
    let shared = secret.diffie_hellman(&PublicKey::from(*recipient));
    let info = [label, ephemeral.as_bytes(), recipient].concat();
    let mut key = [0; 32];
    Hkdf::<Sha256>::new(None, shared.as_bytes())
        .expand(&info, &mut key)
        .expect("32 bytes is a valid HKDF length");
    [&ephemeral.as_bytes()[..], &with_nonce(&key, &[], msg)].concat()
}

/// A report's body holding `bytes`, and the key to it for the report key `to`.
pub fn report_boxed(to: &[u8; 32], bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let key = StaticSecret::from([5; 32]);
    let public = PublicKey::from(&key);
    let body = boxed(b"moose.v1 report body", public.as_bytes(), bytes);
    (body, boxed(b"moose.v1 report key", to, key.as_bytes()))
}
