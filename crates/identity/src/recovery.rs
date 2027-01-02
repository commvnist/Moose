//! The recovery key.

use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use moose_crypto::keys::SigningKey;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("a recovery key is 55 characters from the recovery key alphabet with a valid checksum")]
pub struct BadRecoveryKey;

/// The recovery key: a 32-byte seed from which the key is derived that approves
/// what a device alone may not do, and to which the vault key is sealed. It is
/// shown to the person once and never stored in the vault.
pub struct RecoveryKey {
    seed: Zeroizing<[u8; 32]>,
}

pub(crate) const RECOVERY_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

impl RecoveryKey {
    pub fn generate() -> Self {
        let mut seed = Zeroizing::new([0u8; 32]);
        rand_core::RngCore::fill_bytes(&mut moose_crypto::chance::OsRng, seed.as_mut());
        Self { seed }
    }

    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self {
            seed: Zeroizing::new(seed),
        }
    }

    fn derive(&self, info: &[u8]) -> Zeroizing<[u8; 32]> {
        let hk = Hkdf::<Sha256>::new(None, self.seed.as_ref());
        let mut out = Zeroizing::new([0u8; 32]);
        hk.expand(info, out.as_mut())
            .expect("32 bytes is a valid HKDF length");
        out
    }

    /// The way it is ([`crate::ways`]).
    pub fn signing_key(&self) -> SigningKey {
        SigningKey::from_seed(&self.derive(b"moose.v1 recovery sign"))
    }

    /// The form shown to and typed by people: 32 bytes plus a 2-byte
    /// checksum in Crockford base32 (55 characters), in groups of 4 separated
    /// by `-`.
    pub fn to_display(&self) -> String {
        let mut bytes = self.seed.to_vec();
        bytes.extend_from_slice(&Sha256::digest(self.seed.as_ref())[..2]);
        let mut chars = String::new();
        let (mut buffer, mut bits) = (0u32, 0u32);
        for byte in bytes {
            buffer = (buffer << 8) | u32::from(byte);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                chars.push(RECOVERY_ALPHABET[((buffer >> bits) & 31) as usize] as char);
            }
        }
        if bits > 0 {
            chars.push(RECOVERY_ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
        }
        chars
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join("-")
    }

    /// Parses the displayed form. Case, spaces and dashes are ignored, and
    /// the letters I, L and O are read as 1, 1 and 0, as Crockford base32
    /// defines.
    pub fn parse(input: &str) -> Result<Self, BadRecoveryKey> {
        let mut values = Vec::with_capacity(55);
        for c in input.chars() {
            let c = match c.to_ascii_uppercase() {
                '-' | ' ' => continue,
                'I' | 'L' => '1',
                'O' => '0',
                other => other,
            };
            let value = RECOVERY_ALPHABET
                .iter()
                .position(|&a| a as char == c)
                .ok_or(BadRecoveryKey)?;
            values.push(value as u32);
        }
        if values.len() != 55 {
            return Err(BadRecoveryKey);
        }
        let mut bytes = Vec::with_capacity(34);
        let (mut buffer, mut bits) = (0u32, 0u32);
        for value in values {
            buffer = (buffer << 5) | value;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                bytes.push((buffer >> bits) as u8);
                buffer &= (1 << bits) - 1;
            }
        }
        if bytes.len() != 34 || buffer != 0 {
            return Err(BadRecoveryKey);
        }
        let seed: [u8; 32] = bytes[..32].try_into().unwrap();
        if Sha256::digest(seed)[..2] != bytes[32..] {
            return Err(BadRecoveryKey);
        }
        Ok(Self::from_seed(seed))
    }
}

#[cfg(test)]
mod tests;
