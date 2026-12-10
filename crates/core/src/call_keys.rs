//! Frame keys for a call, in the shape RFC 9605 (SFrame) §4.4.2 and §5.2
//! derive them from an MLS group.
//!
//! Each epoch of a call's group exports one base key; each sender's key
//! is derived from it and the sender's KID, which packs the sender's leaf
//! index above the epoch's low 4 bits. LiveKit receives the key as key
//! material for that sender's participant, in key slot `epoch mod 16`.

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

/// The MLS exporter label of an epoch's base key (RFC 9605 §5.2).
pub const BASE_KEY_LABEL: &str = "SFrame 1.0 Base Key";

/// Bytes in a base key and a frame key: AEAD.Nk of AES-128-GCM, the
/// cipher LiveKit's frame encryption uses.
pub const KEY_BYTES: usize = 16;

/// Epoch bits in a KID (RFC 9605 §5.2's E): 16 key slots per sender.
pub const EPOCH_BITS: u32 = 4;

/// RFC 9605's identifier of AES_128_GCM_SHA256_128, which fixes the
/// derivation's hash (SHA-256) and key length.
const CIPHER_SUITE: u16 = 0x0004;

const KEY_LABEL: &[u8] = b"SFrame 1.0 Secret key ";

/// The key slot an epoch's keys sit in: its low [`EPOCH_BITS`] bits.
pub fn key_index(epoch: u64) -> u8 {
    (epoch % (1 << EPOCH_BITS)) as u8
}

/// The KID of the sender at MLS leaf `leaf` in `epoch`:
/// `(leaf << 4) + (epoch mod 16)`.
pub fn kid(leaf: u32, epoch: u64) -> u64 {
    (u64::from(leaf) << EPOCH_BITS) + u64::from(key_index(epoch))
}

/// The frame key of the sender with `kid` under `base_key`:
/// `HKDF-Expand(HKDF-Extract("", base_key), "SFrame 1.0 Secret key " ||
/// KID || 0x0004, 16)`, KID as 8 bytes big-endian.
pub fn frame_key(base_key: &[u8; KEY_BYTES], kid: u64) -> Zeroizing<[u8; KEY_BYTES]> {
    let secret = Hkdf::<Sha256>::new(Some(&[]), base_key);
    let mut label = Vec::with_capacity(KEY_LABEL.len() + 10);
    label.extend_from_slice(KEY_LABEL);
    label.extend_from_slice(&kid.to_be_bytes());
    label.extend_from_slice(&CIPHER_SUITE.to_be_bytes());
    let mut key = Zeroizing::new([0u8; KEY_BYTES]);
    secret
        .expand(&label, key.as_mut())
        .expect("16 bytes is a valid HKDF-SHA256 output length");
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn the_key_matches_rfc_9605s_vector_for_aes_128_gcm() {
        // RFC 9605 Appendix C.3, cipher suite 0x0004.
        let base: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        assert_eq!(
            frame_key(&base, 0x123).to_vec(),
            hex("d34f547f4ca4f9a7447006fe7fcbf768")
        );
    }

    #[test]
    fn a_kid_puts_the_leaf_above_the_epochs_low_four_bits() {
        assert_eq!(kid(0, 0), 0);
        assert_eq!(kid(0, 15), 15);
        assert_eq!(kid(0, 16), 0, "epoch 16 reuses slot 0");
        assert_eq!(kid(1, 0), 16);
        assert_eq!(kid(3, 17), 0x31);
        assert_eq!(kid(u32::MAX, 31), (u64::from(u32::MAX) << 4) | 15);
        assert_eq!(key_index(17), 1);
    }

    #[test]
    fn each_sender_and_epoch_slot_gets_its_own_key() {
        let base = [7u8; 16];
        let keys = [
            frame_key(&base, kid(0, 0)),
            frame_key(&base, kid(1, 0)),
            frame_key(&base, kid(0, 1)),
            frame_key(&[8u8; 16], kid(0, 0)),
        ];
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                assert_ne!(a.as_ref(), b.as_ref());
            }
        }
    }
}
