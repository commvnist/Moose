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
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use moose_proto::v1::Signed;

use crate::address::Host;
use crate::identity::RecoveryKey;
use moose_crypto::keys::{KeyError, PublicKey, Purpose, SigningKey};
use moose_crypto::sealed_box;

const RECOVERY_LABEL: &[u8] = b"moose.v1 vault-wrap recovery";

/// OPAQUE as RFC 9807 defines it, on Ristretto255 with SHA-512, the 3DH key
/// exchange and Argon2id (the crate's defaults: 19 MiB, 2 passes) to
/// harden the password.
pub struct Suite;

impl opaque_ke::CipherSuite for Suite {
    type OprfCs = opaque_ke::Ristretto255;
    type KeyExchange = opaque_ke::TripleDh<opaque_ke::Ristretto255, sha2::Sha512>;
    type Ksf = argon2::Argon2<'static>;
}

/// What an identity signs to make a server whose community it belongs to
/// its home: the server, the account name it asks for there and the time
/// (seconds since the Unix epoch), so the signature admits only that
/// account at that server, and only briefly. Neither a host nor a name
/// holds a NUL, so the fields cannot be shifted into one another.
fn move_proof_body(server: &Host, name: &str, time: u64) -> Vec<u8> {
    let mut body = Vec::with_capacity(server.as_str().len() + name.len() + 10);
    body.extend_from_slice(server.as_str().as_bytes());
    body.push(0);
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    body.extend_from_slice(&time.to_be_bytes());
    body
}

/// Signs a move proof (see [`move_proof_body`]); returns the 64-byte
/// signature.
pub fn sign_move_proof(identity: &SigningKey, server: &Host, name: &str, time: u64) -> Vec<u8> {
    identity
        .sign(Purpose::MoveProof, move_proof_body(server, name, time))
        .signature
}

/// Checks that `identity` signed a move proof for exactly this server,
/// name and time.
pub fn verify_move_proof(
    identity: &PublicKey,
    signature: &[u8],
    server: &Host,
    name: &str,
    time: u64,
) -> Result<(), KeyError> {
    let signed = Signed {
        body: move_proof_body(server, name, time),
        signature: signature.to_vec(),
    };
    identity.verify(Purpose::MoveProof, &signed).map(|_| ())
}

/// What a device signs to show that it holds the key its account session
/// names, which is public: the session's server, that key and the SHA-256
/// of the session's bearer token, which is how the server keeps it. So the
/// signature proves that key for that session there, and nothing else. A
/// host holds no NUL and the rest is of fixed length.
fn session_proof_body(server: &Host, device: &PublicKey, token_hash: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(server.as_str().len() + 65);
    body.extend_from_slice(server.as_str().as_bytes());
    body.push(0);
    body.extend_from_slice(device.as_bytes());
    body.extend_from_slice(token_hash);
    body
}

/// Signs the proof (see [`session_proof_body`]) for the session at `server`
/// whose bearer token is `token`; returns the 64-byte signature.
pub fn sign_session_proof(device: &SigningKey, server: &Host, token: &[u8]) -> Vec<u8> {
    let body = session_proof_body(server, &device.public(), &Sha256::digest(token));
    device.sign(Purpose::SessionProof, body).signature
}

/// Checks that `device` signed the proof for the session at `server` whose
/// bearer token hashes to `token_hash`.
pub fn verify_session_proof(
    device: &PublicKey,
    signature: &[u8],
    server: &Host,
    token_hash: &[u8],
) -> Result<(), KeyError> {
    let signed = Signed {
        body: session_proof_body(server, device, token_hash),
        signature: signature.to_vec(),
    };
    device.verify(Purpose::SessionProof, &signed).map(|_| ())
}

/// What a device signs as its person says who some sign-ins were, for all of
/// the account's devices: the account's server, the device's key and the
/// server's own numbers of the notices. A session's bearer token alone, which
/// may have been stolen, answers for nobody else. A host holds no NUL, and the
/// rest is of fixed lengths.
fn notice_answer_body(server: &Host, device: &PublicKey, notices: &[i64]) -> Vec<u8> {
    let mut body = Vec::with_capacity(server.as_str().len() + 33 + 8 * notices.len());
    body.extend_from_slice(server.as_str().as_bytes());
    body.push(0);
    body.extend_from_slice(device.as_bytes());
    for notice in notices {
        body.extend_from_slice(&notice.to_be_bytes());
    }
    body
}

/// Signs the answer to `notices` (see [`notice_answer_body`]); returns the
/// 64-byte signature.
pub fn sign_notice_answer(device: &SigningKey, server: &Host, notices: &[i64]) -> Vec<u8> {
    let body = notice_answer_body(server, &device.public(), notices);
    device.sign(Purpose::NoticeAnswer, body).signature
}

/// Checks that `device` signed the answer to exactly `notices` at `server`.
pub fn verify_notice_answer(
    device: &PublicKey,
    signature: &[u8],
    server: &Host,
    notices: &[i64],
) -> Result<(), KeyError> {
    let signed = Signed {
        body: notice_answer_body(server, device, notices),
        signature: signature.to_vec(),
    };
    device.verify(Purpose::NoticeAnswer, &signed).map(|_| ())
}

/// What an account's recovery key orders its home to do, and to what.
#[derive(Clone, Copy, Debug)]
pub enum RecoveryOrder<'a> {
    /// The device with this key deletes what it kept.
    Erase(&'a PublicKey),
    /// A sign-in that answers this challenge of the server's. There is no
    /// session yet: the account's name stands for its token.
    SignIn(&'a [u8; 32]),
    /// The password of this OPAQUE registration upload takes the place of
    /// the account's.
    Password(&'a [u8]),
    /// The account with this identity key is deleted.
    Delete(&'a PublicKey),
    /// The account may move to this server.
    Move(&'a Host),
    /// The passkey with this credential id becomes a way in...
    AddPasskey(&'a [u8]),
    /// ...or is one no more.
    RemovePasskey(&'a [u8]),
    /// The set of helpers with this digest
    /// ([`crate::helpers::HelperSet::digest`]) takes the place of the
    /// account's.
    Helpers(&'a [u8; 32]),
    /// Helpers are dropped at once, those of this digest
    /// ([`crate::helpers::drop_digest`]).
    DropHelpers(&'a [u8; 32]),
    /// This is what the vault keeps as the key's word on whose it is
    /// ([`crate::identity::RecoveryAccount`]).
    Account(&'a [u8]),
}

impl RecoveryOrder<'_> {
    /// The order at `server` for the session whose bearer token has the
    /// SHA-256 `session`: no other server, session or subject can use it.
    /// The host and the order's name hold no NUL and the rest is of fixed
    /// length.
    fn body(self, server: &Host, session: &[u8]) -> Vec<u8> {
        let (name, subject) = match self {
            Self::Erase(device) => ("erase", *device.as_bytes()),
            Self::SignIn(challenge) => ("sign-in", *challenge),
            Self::Password(upload) => ("password", Sha256::digest(upload).into()),
            Self::Delete(identity) => ("delete", *identity.as_bytes()),
            Self::Move(to) => ("move", Sha256::digest(to.as_str()).into()),
            Self::AddPasskey(id) => ("add-passkey", Sha256::digest(id).into()),
            Self::RemovePasskey(id) => ("remove-passkey", Sha256::digest(id).into()),
            Self::Helpers(digest) => ("helpers", *digest),
            Self::DropHelpers(digest) => ("drop-helpers", *digest),
            Self::Account(said) => ("account", Sha256::digest(said).into()),
        };
        let mut body = server.as_str().as_bytes().to_vec();
        body.push(0);
        body.extend_from_slice(name.as_bytes());
        body.push(0);
        body.extend_from_slice(&subject);
        body.extend_from_slice(session);
        body
    }

    /// The 64-byte signature of `recovery`, the recovery key's signing key,
    /// for the session whose bearer token is `token`.
    pub fn sign(self, recovery: &SigningKey, server: &Host, token: &[u8]) -> Vec<u8> {
        let body = self.body(server, &Sha256::digest(token));
        recovery.sign(Purpose::RecoveryOrder, body).signature
    }

    /// Checks that `recovery` signed this for the session whose bearer token
    /// hashes to `session`.
    pub fn verify(
        self,
        recovery: &PublicKey,
        signature: &[u8],
        server: &Host,
        session: &[u8],
    ) -> Result<(), KeyError> {
        let signed = Signed {
            body: self.body(server, session),
            signature: signature.to_vec(),
        };
        recovery.verify(Purpose::RecoveryOrder, &signed).map(|_| ())
    }
}

/// What a device of an account asks of its home by a fresh signature: what
/// a sign-in alone, which someone may have copied, can't have done.
#[derive(Clone, Copy, Debug)]
pub enum DeviceOrder<'a> {
    /// A new token for the device's own sign-in.
    Renew,
    /// A sign-in for the new device with this key.
    Link(&'a PublicKey),
    /// The password of this OPAQUE registration upload takes the place of
    /// the account's after the wait, with the vault key wrapped under it.
    Password { upload: &'a [u8], wrapped: &'a [u8] },
    /// Whether such a password waits.
    Waiting,
    /// It is dropped.
    Cancel,
    /// The passkey with this credential id becomes a way in...
    AddPasskey(&'a [u8]),
    /// ...or is one no more.
    RemovePasskey(&'a [u8]),
    /// The device leaves the account.
    SignOut,
}

impl DeviceOrder<'_> {
    /// The order of `device` at `server` in answer to `challenge`, which the
    /// server takes once: no other server, device, order or subject can use
    /// it. The host and the order's name hold no NUL and the rest is of
    /// fixed length.
    fn body(self, server: &Host, device: &PublicKey, challenge: &[u8; 32]) -> Vec<u8> {
        let (name, subject) = match self {
            Self::Renew => ("renew", [0; 32]),
            Self::Link(new) => ("link", *new.as_bytes()),
            Self::Password { upload, wrapped } => {
                let both = [Sha256::digest(upload), Sha256::digest(wrapped)].concat();
                ("password", Sha256::digest(both).into())
            }
            Self::Waiting => ("waiting", [0; 32]),
            Self::Cancel => ("cancel", [0; 32]),
            Self::AddPasskey(id) => ("add-passkey", Sha256::digest(id).into()),
            Self::RemovePasskey(id) => ("remove-passkey", Sha256::digest(id).into()),
            Self::SignOut => ("sign-out", [0; 32]),
        };
        let mut body = server.as_str().as_bytes().to_vec();
        body.push(0);
        body.extend_from_slice(name.as_bytes());
        body.push(0);
        body.extend_from_slice(device.as_bytes());
        body.extend_from_slice(&subject);
        body.extend_from_slice(challenge);
        body
    }

    /// The 64-byte signature of `device`.
    pub fn sign(self, device: &SigningKey, server: &Host, challenge: &[u8; 32]) -> Vec<u8> {
        let body = self.body(server, &device.public(), challenge);
        device.sign(Purpose::DeviceOrder, body).signature
    }

    /// Checks that `device` signed this in answer to `challenge`.
    pub fn verify(
        self,
        device: &PublicKey,
        signature: &[u8],
        server: &Host,
        challenge: &[u8; 32],
    ) -> Result<(), KeyError> {
        let signed = Signed {
            body: self.body(server, device, challenge),
            signature: signature.to_vec(),
        };
        device.verify(Purpose::DeviceOrder, &signed).map(|_| ())
    }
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
        rand_core::RngCore::fill_bytes(&mut moose_crypto::chance::OsRng, key.as_mut());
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

    /// The counter of the saved lists `device` started from, for its
    /// certificate ([`crate::identity::issue_own_certificate`]).
    pub fn seal_start(&self, device: &PublicKey, counter: u64) -> Vec<u8> {
        seal(&self.0, &start_label(device), &counter.to_le_bytes())
    }

    /// The counter [`VaultKey::seal_start`] sealed for `device`.
    pub fn open_start(&self, device: &PublicKey, sealed: &[u8]) -> Option<u64> {
        let counter = open(&self.0, &start_label(device), sealed).ok()?;
        Some(u64::from_le_bytes(counter.as_slice().try_into().ok()?))
    }

    /// Wraps this key under a passkey's PRF output, for the credential
    /// `credential_id`.
    pub fn wrap_for_passkey(&self, prf_output: &[u8], credential_id: &[u8]) -> Vec<u8> {
        let kek = derive(prf_output, b"moose.v1 vault-wrap passkey");
        seal(&kek, credential_id, self.0.as_ref())
    }

    pub fn unwrap_with_passkey(
        prf_output: &[u8],
        credential_id: &[u8],
        wrapped: &[u8],
    ) -> Result<Self, VaultError> {
        let kek = derive(prf_output, b"moose.v1 vault-wrap passkey");
        Self::from_opened(open(&kek, credential_id, wrapped)?)
    }

    /// Wraps this key under the export key of an OPAQUE registration or login.
    pub fn wrap_for_password(&self, export_key: &[u8]) -> Vec<u8> {
        let kek = derive(export_key, b"moose.v1 vault-wrap password");
        seal(&kek, b"password", self.0.as_ref())
    }

    pub fn unwrap_with_password(export_key: &[u8], wrapped: &[u8]) -> Result<Self, VaultError> {
        let kek = derive(export_key, b"moose.v1 vault-wrap password");
        Self::from_opened(open(&kek, b"password", wrapped)?)
    }

    /// Seals this key to a recovery key's public X25519 key, so only the
    /// recovery key's holder can open it.
    pub fn seal_to_recovery(&self, recovery_seal_key: &[u8; 32]) -> Vec<u8> {
        sealed_box::seal(RECOVERY_LABEL, recovery_seal_key, self.0.as_ref())
    }

    pub fn open_with_recovery(recovery: &RecoveryKey, sealed: &[u8]) -> Result<Self, VaultError> {
        let opened = sealed_box::open(RECOVERY_LABEL, &recovery.seal_secret(), sealed).map_err(
            |e| match e {
                sealed_box::Unopened::Short => VaultError::Malformed,
                sealed_box::Unopened::Failed => VaultError::WrongKey,
            },
        )?;
        Self::from_opened(opened)
    }

    fn from_opened(opened: Zeroizing<Vec<u8>>) -> Result<Self, VaultError> {
        let bytes: [u8; 32] = opened
            .as_slice()
            .try_into()
            .map_err(|_| VaultError::Malformed)?;
        Ok(Self::from_bytes(bytes))
    }
}

/// Bound into the counter a device's certificate carries, so it stands for
/// no other device and no vault item.
fn start_label(device: &PublicKey) -> Vec<u8> {
    [b"moose.v1 device-start".as_slice(), device.as_bytes()].concat()
}

fn derive(input: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, input)
        .expand(info, out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    out
}

pub(crate) fn seal(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; NONCE];
    rand_core::RngCore::fill_bytes(&mut moose_crypto::chance::OsRng, &mut nonce);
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

pub(crate) fn open(
    key: &[u8; 32],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VaultError> {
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
    fn a_move_proof_admits_only_its_own_server_name_time_and_key() {
        let identity = SigningKey::generate();
        let server = Host::parse("chat.example").unwrap();
        let signature = sign_move_proof(&identity, &server, "ana", 1_700_000_000);
        let public = identity.public();
        assert_eq!(
            verify_move_proof(&public, &signature, &server, "ana", 1_700_000_000),
            Ok(())
        );
        let other_server = Host::parse("chat.example:8443").unwrap();
        let cases: [(&PublicKey, &Host, &str, u64); 4] = [
            (&public, &other_server, "ana", 1_700_000_000),
            (&public, &server, "bea", 1_700_000_000),
            (&public, &server, "ana", 1_700_000_001),
            (
                &SigningKey::generate().public(),
                &server,
                "ana",
                1_700_000_000,
            ),
        ];
        for (key, host, name, time) in cases {
            assert_eq!(
                verify_move_proof(key, &signature, host, name, time),
                Err(KeyError::BadSignature),
                "{host} {name} {time}"
            );
        }
        // The same body signed for another purpose is no move proof.
        let other = identity.sign(Purpose::Message, move_proof_body(&server, "ana", 1));
        assert_eq!(
            verify_move_proof(&public, &other.signature, &server, "ana", 1),
            Err(KeyError::BadSignature)
        );
        // A name cannot run into the host: "a" at "b.example\0c" isn't
        // "a\0..." at another host, since neither part may hold a NUL.
        assert!(Host::parse("chat.example\0ana").is_err());
    }

    #[test]
    fn a_device_order_stands_for_nothing_else() {
        let device = SigningKey::generate();
        let public = device.public();
        let server = Host::parse("chat.example").unwrap();
        let other = SigningKey::generate().public();
        let challenge = [7; 32];
        let all = [
            DeviceOrder::Renew,
            DeviceOrder::Link(&other),
            DeviceOrder::Link(&public),
            DeviceOrder::Password {
                upload: b"ab",
                wrapped: b"c",
            },
            DeviceOrder::Password {
                upload: b"a",
                wrapped: b"bc",
            },
            DeviceOrder::Waiting,
            DeviceOrder::Cancel,
            DeviceOrder::AddPasskey(b"id"),
            DeviceOrder::RemovePasskey(b"id"),
        ];
        for (i, order) in all.iter().enumerate() {
            let signature = order.sign(&device, &server, &challenge);
            for (j, asked) in all.iter().enumerate() {
                let taken = asked.verify(&public, &signature, &server, &challenge);
                assert_eq!(taken.is_ok(), i == j, "{order:?} as {asked:?}");
            }
            let elsewhere = Host::parse("other.example").unwrap();
            assert!(
                order
                    .verify(&public, &signature, &elsewhere, &challenge)
                    .is_err()
            );
            assert!(
                order
                    .verify(&other, &signature, &server, &challenge)
                    .is_err()
            );
            assert!(
                order
                    .verify(&public, &signature, &server, &[8; 32])
                    .is_err()
            );
        }
    }

    #[test]
    fn an_answer_to_notices_counts_for_those_there_and_for_its_device_only() {
        let (device, other) = (SigningKey::generate(), SigningKey::generate());
        let server = Host::parse("chat.example").unwrap();
        let signature = sign_notice_answer(&device, &server, &[3, 4]);
        let check = |by: &SigningKey, at: &str, notices: &[i64]| {
            verify_notice_answer(&by.public(), &signature, &Host::parse(at).unwrap(), notices)
        };
        assert_eq!(check(&device, "chat.example", &[3, 4]), Ok(()));
        for (by, at, notices) in [
            (&other, "chat.example", &[3, 4][..]),
            (&device, "b.example", &[3, 4]),
            (&device, "chat.example", &[3]),
            (&device, "chat.example", &[4, 3]),
        ] {
            assert_eq!(check(by, at, notices), Err(KeyError::BadSignature));
        }
    }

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
        assert_eq!(
            VaultKey::open_with_recovery(&RecoveryKey::generate(), &sealed).err(),
            Some(VaultError::WrongKey)
        );
        assert_eq!(
            VaultKey::open_with_recovery(&recovery, &sealed[..10]).err(),
            Some(VaultError::Malformed)
        );
    }
}
