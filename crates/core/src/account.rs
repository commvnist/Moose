//! Home accounts: the OPAQUE cipher suite shared by clients and servers, and
//! the vault's encryption.
//!
//! A home account's vault holds the identity key and the user's saved data,
//! encrypted under a random vault key the server never sees. The vault key
//! is wrapped once per way in:
//!
//! * a passkey: under a key derived from the passkey's PRF output;
//! * a password: under a key derived from OPAQUE's export key;
//! * the recovery key: sealed to its X25519 key.
//!
//! The server stores the wrapped keys and the encrypted items as it gets
//! them; it can open none of them.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::identity::RecoveryKey;

/// OPAQUE as RFC 9807 defines it, on Ristretto255 with SHA-512, the 3DH key
/// exchange and Argon2id (the crate's defaults: 19 MiB, 2 passes) to
/// harden the password.
pub struct Suite;

impl opaque_ke::CipherSuite for Suite {
    type OprfCs = opaque_ke::Ristretto255;
    type KeyExchange = opaque_ke::TripleDh<opaque_ke::Ristretto255, sha2::Sha512>;
    type Ksf = argon2::Argon2<'static>;
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VaultError {
    #[error("the sealed data is malformed")]
    Malformed,
    #[error("the key does not open this data, or the data was changed")]
    WrongKey,
}

const NONCE: usize = 24;

/// The 32-byte key that encrypts a vault's items.
pub struct VaultKey(Zeroizing<[u8; 32]>);

impl VaultKey {
    pub fn generate() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, key.as_mut());
        Self(key)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Encrypts one vault item. `item` is its name, bound in so the server
    /// cannot swap two items' contents.
    pub fn seal(&self, item: &str, plaintext: &[u8]) -> Vec<u8> {
        seal(&self.0, item.as_bytes(), plaintext)
    }

    pub fn open(&self, item: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        open(&self.0, item.as_bytes(), sealed)
    }

    /// Wraps this key under a passkey's PRF output, for the credential
    /// `credential_id`.
    pub fn wrap_for_passkey(&self, prf_output: &[u8], credential_id: &[u8]) -> Vec<u8> {
        let kek = derive(prf_output, b"comvoip.v1 vault-wrap passkey");
        seal(&kek, credential_id, self.0.as_ref())
    }

    pub fn unwrap_with_passkey(
        prf_output: &[u8],
        credential_id: &[u8],
        wrapped: &[u8],
    ) -> Result<Self, VaultError> {
        let kek = derive(prf_output, b"comvoip.v1 vault-wrap passkey");
        Self::from_opened(open(&kek, credential_id, wrapped)?)
    }

    /// Wraps this key under the export key of an OPAQUE registration or login.
    pub fn wrap_for_password(&self, export_key: &[u8]) -> Vec<u8> {
        let kek = derive(export_key, b"comvoip.v1 vault-wrap password");
        seal(&kek, b"password", self.0.as_ref())
    }

    pub fn unwrap_with_password(export_key: &[u8], wrapped: &[u8]) -> Result<Self, VaultError> {
        let kek = derive(export_key, b"comvoip.v1 vault-wrap password");
        Self::from_opened(open(&kek, b"password", wrapped)?)
    }

    /// Seals this key to a recovery key's public X25519 key: an ephemeral
    /// key agreement, so only the recovery key's holder can open it.
    pub fn seal_to_recovery(&self, recovery_seal_key: &[u8; 32]) -> Vec<u8> {
        let ephemeral = x25519_dalek::EphemeralSecret::random_from_rng(rand_core::OsRng);
        let ephemeral_public = x25519_dalek::PublicKey::from(&ephemeral);
        let shared = ephemeral.diffie_hellman(&x25519_dalek::PublicKey::from(*recovery_seal_key));
        let kek = derive(shared.as_bytes(), b"comvoip.v1 vault-wrap recovery");
        let mut out = ephemeral_public.as_bytes().to_vec();
        out.extend(seal(&kek, ephemeral_public.as_bytes(), self.0.as_ref()));
        out
    }

    pub fn open_with_recovery(recovery: &RecoveryKey, sealed: &[u8]) -> Result<Self, VaultError> {
        let (ephemeral, rest) = sealed.split_at_checked(32).ok_or(VaultError::Malformed)?;
        let ephemeral: [u8; 32] = ephemeral.try_into().expect("split at 32");
        let shared = recovery
            .seal_secret()
            .diffie_hellman(&x25519_dalek::PublicKey::from(ephemeral));
        let kek = derive(shared.as_bytes(), b"comvoip.v1 vault-wrap recovery");
        Self::from_opened(open(&kek, &ephemeral, rest)?)
    }

    fn from_opened(opened: Zeroizing<Vec<u8>>) -> Result<Self, VaultError> {
        let bytes: [u8; 32] = opened
            .as_slice()
            .try_into()
            .map_err(|_| VaultError::Malformed)?;
        Ok(Self::from_bytes(bytes))
    }
}

fn derive(input: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, input)
        .expand(info, out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    out
}

fn seal(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; NONCE];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut nonce);
    let cipher = XChaCha20Poly1305::new(key.into());
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .expect("XChaCha20-Poly1305 encryption cannot fail for in-memory buffers");
    let mut out = nonce.to_vec();
    out.extend(ciphertext);
    out
}

fn open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let (nonce, ciphertext) = sealed
        .split_at_checked(NONCE)
        .ok_or(VaultError::Malformed)?;
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| VaultError::WrongKey)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_opens_only_under_its_own_name_and_key() {
        let key = VaultKey::generate();
        let sealed = key.seal("servers", b"chat.example");
        assert_eq!(
            key.open("servers", &sealed).unwrap().as_slice(),
            b"chat.example"
        );
        assert_eq!(
            key.open("friends", &sealed).unwrap_err(),
            VaultError::WrongKey
        );
        assert_eq!(
            VaultKey::generate().open("servers", &sealed).unwrap_err(),
            VaultError::WrongKey
        );
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert_eq!(
            key.open("servers", &changed).unwrap_err(),
            VaultError::WrongKey
        );
        assert_eq!(
            key.open("servers", &sealed[..10]).unwrap_err(),
            VaultError::Malformed
        );
    }

    #[test]
    fn each_wrapping_opens_with_its_own_secret_only() {
        let key = VaultKey::generate();
        let by_passkey = key.wrap_for_passkey(&[7; 32], b"credential-1");
        let opened = VaultKey::unwrap_with_passkey(&[7; 32], b"credential-1", &by_passkey).unwrap();
        assert_eq!(opened.as_bytes(), key.as_bytes());
        assert!(VaultKey::unwrap_with_passkey(&[8; 32], b"credential-1", &by_passkey).is_err());
        assert!(VaultKey::unwrap_with_passkey(&[7; 32], b"credential-2", &by_passkey).is_err());

        let by_password = key.wrap_for_password(&[1; 64]);
        assert_eq!(
            VaultKey::unwrap_with_password(&[1; 64], &by_password)
                .unwrap()
                .as_bytes(),
            key.as_bytes()
        );
        assert!(VaultKey::unwrap_with_password(&[2; 64], &by_password).is_err());
        // The two derivations differ even for the same secret.
        assert!(
            VaultKey::unwrap_with_password(&[7; 32], &key.wrap_for_passkey(&[7; 32], b"password"))
                .is_err()
        );

        let recovery = RecoveryKey::generate();
        let seal_key: [u8; 32] = recovery.public().seal_key.try_into().unwrap();
        let sealed = key.seal_to_recovery(&seal_key);
        assert_eq!(
            VaultKey::open_with_recovery(&recovery, &sealed)
                .unwrap()
                .as_bytes(),
            key.as_bytes()
        );
        assert!(VaultKey::open_with_recovery(&RecoveryKey::generate(), &sealed).is_err());
    }
}
