//! Home accounts: the OPAQUE cipher suite shared by clients and servers, and
//! the vault's encryption.
//!
//! A home account's vault holds the account secrets and the person's saved
//! data, encrypted under a random vault key the server never sees. The vault key
//! is wrapped once per way in:
//!
//! * a password with the account code: under a key derived from OPAQUE's
//!   export key;
//! * the recovery key: sealed to it;
//! * each device the account has: sealed to its key
//!   ([`crate::secrets::seal_to_device`]).
//!
//! A renewal replaces the vault key with all of these at once.
//!
//! The server stores the wrapped keys and the vault's pieces
//! ([`crate::pieces`]) as it gets them; it can open none of them.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use moose_proto::v1::Signed;

use crate::address::Host;
use crate::recovery::{RECOVERY_ALPHABET, RecoveryKey};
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

/// The account code: random, and part of what the password opens
/// ([`AccountCode::with_password`]), so that whoever has the server can't
/// find a weak password by trying, as each try would have to guess the code
/// too. The account's devices have it from the vault
/// ([`VaultKey::account_code`]); it is typed where a password signs in
/// without one of them. Every new password brings a new one.
#[derive(Clone)]
pub struct AccountCode(Zeroizing<[u8; 10]>);

impl AccountCode {
    /// How it is written: groups of 4 of these, 75 random bits and 5 that
    /// tell a mistyped one.
    const LENGTH: usize = 16;

    pub fn generate() -> Self {
        let mut code = Zeroizing::new([0u8; 10]);
        rand_core::RngCore::fill_bytes(&mut moose_crypto::chance::OsRng, code.as_mut());
        code[9] = (code[9] & 0xe0) | Self::check(&code);
        Self(code)
    }

    /// Its last 5 bits, by the others.
    fn check(code: &[u8; 10]) -> u8 {
        let mut rest = Zeroizing::new(*code);
        rest[9] &= 0xe0;
        Sha256::digest(rest.as_ref())[0] & 0x1f
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let code = Self(Zeroizing::new(bytes.try_into().ok()?));
        (code.0[9] & 0x1f == Self::check(&code.0)).then_some(code)
    }

    pub fn to_display(&self) -> Zeroizing<String> {
        let bits = self.0.iter().fold(0u128, |n, b| (n << 8) | u128::from(*b));
        let mut text = Zeroizing::new(String::with_capacity(19));
        for n in 0..Self::LENGTH {
            if n > 0 && n % 4 == 0 {
                text.push('-');
            }
            let at = 5 * (Self::LENGTH - 1 - n);
            text.push(RECOVERY_ALPHABET[(bits >> at) as usize & 31] as char);
        }
        text
    }

    /// Reads what [`Self::to_display`] wrote, as a recovery key is read:
    /// case, spaces and dashes don't matter, nor I, L and O for 1, 1 and 0.
    /// None where it was mistyped.
    pub fn parse(text: &str) -> Option<Self> {
        let (mut bits, mut read) = (0u128, 0);
        for c in text.chars().filter(|c| !matches!(c, '-' | ' ')) {
            let c = match c.to_ascii_uppercase() {
                'I' | 'L' => '1',
                'O' => '0',
                other => other,
            };
            let value = RECOVERY_ALPHABET.iter().position(|&a| a as char == c)?;
            bits = (bits << 5) | value as u128;
            read += 1;
            if read > Self::LENGTH {
                return None;
            }
        }
        if read < Self::LENGTH {
            return None;
        }
        Self::from_bytes(&bits.to_be_bytes()[6..])
    }

    /// What goes into OPAQUE as the password: the code, of fixed length, and
    /// `password` after it.
    pub fn with_password(&self, password: &str) -> Zeroizing<Vec<u8>> {
        let label: &[u8] = b"moose.v1 account-code";
        Zeroizing::new([label, self.0.as_ref(), password.as_bytes()].concat())
    }
}

/// What a device signs to be signed in to its account at a server: the server,
/// the account, the device's key and a challenge that the server takes once.
/// So the signature starts that one session there and nothing else. A host
/// holds no NUL and the rest is of fixed length.
fn sign_in_body(
    server: &Host,
    account: &PublicKey,
    device: &PublicKey,
    challenge: &[u8; 32],
) -> Vec<u8> {
    [
        server.as_str().as_bytes(),
        &[0],
        account.as_bytes(),
        device.as_bytes(),
        challenge,
    ]
    .concat()
}

/// Signs in `device` (see [`sign_in_body`]); returns the 64-byte signature.
pub fn sign_in(
    device: &SigningKey,
    server: &Host,
    account: &PublicKey,
    challenge: &[u8; 32],
) -> Vec<u8> {
    let body = sign_in_body(server, account, &device.public(), challenge);
    device.sign(Purpose::DeviceSignIn, body).signature
}

/// Checks what [`sign_in`] made. Whether the device is the account's is for the
/// chain to say.
pub fn verify_sign_in(
    device: &PublicKey,
    signature: &[u8],
    server: &Host,
    account: &PublicKey,
    challenge: &[u8; 32],
) -> Result<(), KeyError> {
    let signed = Signed {
        body: sign_in_body(server, account, device, challenge),
        signature: signature.to_vec(),
        second: Vec::new(),
    };
    device.verify(Purpose::DeviceSignIn, &signed).map(|_| ())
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
        second: Vec::new(),
    };
    device.verify(Purpose::NoticeAnswer, &signed).map(|_| ())
}

/// What [`crate::chain::Secrets::kept`] stands for: the password's OPAQUE
/// record as the server keeps it, the vault key as that password wraps it, and
/// the vault key sealed to the recovery key and to the one that waits, if any.
/// So nobody can put others in their place, and any device can give them back.
pub fn kept(record: &[u8], password: &[u8], recovery: &[u8], waiting: &[u8]) -> [u8; 32] {
    let parts = [record, password, recovery, waiting].map(Sha256::digest);
    Sha256::digest(parts.concat()).into()
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum VaultError {
    #[error("the sealed data is malformed")]
    Malformed,
    #[error("the key does not open this data, or the data was changed")]
    WrongKey,
}

pub(crate) const NONCE: usize = 24;
/// The vault key as one way in wraps it.
const WRAPPED: usize = NONCE + 32 + 16;

/// The 32-byte key that encrypts a vault.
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

    /// Encrypts something that lies beside the vault, such as a profile under
    /// its own key. `item` says what it is, and is bound in, so the server
    /// can't swap two of them. The vault's own items go into
    /// [`crate::pieces`].
    pub fn seal(&self, item: &str, plaintext: &[u8]) -> Vec<u8> {
        seal(&self.0, item.as_bytes(), plaintext)
    }

    pub fn open(&self, item: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        open(&self.0, item.as_bytes(), sealed)
    }

    /// Wraps this key under the export key of an OPAQUE registration or login.
    pub fn wrap_for_password(&self, export_key: &[u8]) -> Vec<u8> {
        let kek = derive(export_key, b"moose.v1 vault-wrap password");
        seal(&kek, b"password", self.0.as_ref())
    }

    /// As [`Self::wrap_for_password`], with the account code sealed under
    /// this key after it: so the two change in one step, and every device of
    /// the account has the code that goes with the password.
    pub fn wrap_for_account(&self, export_key: &[u8], code: &AccountCode) -> Vec<u8> {
        let mut wrapped = self.wrap_for_password(export_key);
        wrapped.extend(self.seal("account-code", code.0.as_ref()));
        wrapped
    }

    /// The account code in what [`Self::wrap_for_account`] made.
    pub fn account_code(&self, wrapped: &[u8]) -> Result<AccountCode, VaultError> {
        let (_, sealed) = wrapped
            .split_at_checked(WRAPPED)
            .ok_or(VaultError::Malformed)?;
        AccountCode::from_bytes(&self.open("account-code", sealed)?).ok_or(VaultError::Malformed)
    }

    /// Opens what either made.
    pub fn unwrap_with_password(export_key: &[u8], wrapped: &[u8]) -> Result<Self, VaultError> {
        let kek = derive(export_key, b"moose.v1 vault-wrap password");
        let wrapped = wrapped.get(..WRAPPED).ok_or(VaultError::Malformed)?;
        Self::from_opened(open(&kek, b"password", wrapped)?)
    }

    /// Seals this key to a recovery key, by its public half in the account's
    /// chain, so only that key's holder can open it. None where nothing can be
    /// sealed to it.
    pub fn seal_to_recovery(&self, recovery: &PublicKey) -> Option<Vec<u8>> {
        sealed_box::seal_to(RECOVERY_LABEL, recovery, self.0.as_ref())
    }

    pub fn open_with_recovery(recovery: &RecoveryKey, sealed: &[u8]) -> Result<Self, VaultError> {
        let opened = sealed_box::open_for(RECOVERY_LABEL, &recovery.signing_key(), sealed)
            .map_err(|e| match e {
                sealed_box::Unopened::Short => VaultError::Malformed,
                sealed_box::Unopened::Failed => VaultError::WrongKey,
            })?;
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
    fn a_sign_in_counts_for_its_server_account_device_and_challenge() {
        let (device, other) = (SigningKey::generate(), SigningKey::generate().public());
        let host = |name: &str| Host::parse(name).unwrap();
        let (server, account) = (host("chat.example"), SigningKey::generate().public());
        let challenge = [7; 32];
        let signature = sign_in(&device, &server, &account, &challenge);
        let by = device.public();
        let good = verify_sign_in(&by, &signature, &server, &account, &challenge);
        assert_eq!(good, Ok(()));
        for bad in [
            verify_sign_in(&other, &signature, &server, &account, &challenge),
            verify_sign_in(&by, &signature, &host("b.example"), &account, &challenge),
            verify_sign_in(&by, &signature, &server, &other, &challenge),
            verify_sign_in(&by, &signature, &server, &account, &[8; 32]),
        ] {
            assert_eq!(bad, Err(KeyError::BadSignature));
        }
    }

    #[test]
    fn kept_changes_with_each_part_and_their_places() {
        let all = [
            kept(b"a", b"b", b"c", b"d"),
            kept(b"b", b"a", b"c", b"d"),
            kept(b"a", b"b", b"d", b"c"),
            kept(b"ab", b"", b"c", b"d"),
            kept(b"a", b"b", b"c", b""),
        ];
        let apart: std::collections::BTreeSet<_> = all.iter().collect();
        assert_eq!(apart.len(), all.len());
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
    fn an_account_code_is_read_as_it_was_written_and_a_mistyped_one_is_not() {
        for _ in 0..50 {
            let code = AccountCode::generate();
            let text = code.to_display();
            assert_eq!(text.len(), 19);
            let typed = text.to_lowercase().replace('-', " ").replace('1', "l");
            let read = AccountCode::parse(&typed).unwrap();
            assert_eq!(read.0, code.0);
            assert!(AccountCode::parse(&text[..18]).is_none());
            assert!(AccountCode::parse(&format!("{}0", *text)).is_none());
        }
        // One letter wrong is found 31 times in 32.
        let text = AccountCode::generate().to_display();
        let wrong = RECOVERY_ALPHABET.iter().filter(|&&c| {
            let other = format!("{}{}", c as char, &text[1..]);
            other != *text && AccountCode::parse(&other).is_none()
        });
        assert!(wrong.count() > 20);
    }

    #[test]
    fn the_account_code_goes_with_the_password_and_only_the_account_reads_it() {
        let (key, code) = (VaultKey::generate(), AccountCode::generate());
        let wrapped = key.wrap_for_account(&[1; 64], &code);
        let opened = VaultKey::unwrap_with_password(&[1; 64], &wrapped).unwrap();
        assert_eq!(opened.as_bytes(), key.as_bytes());
        assert_eq!(key.account_code(&wrapped).unwrap().0, code.0);
        assert!(VaultKey::generate().account_code(&wrapped).is_err());
        assert!(
            key.account_code(&key.wrap_for_password(&[1; 64])).is_err(),
            "a copy that holds no code says so"
        );
        // Neither part of what OPAQUE takes can pass for the other's.
        let other = AccountCode::generate();
        assert_ne!(code.with_password("pw"), other.with_password("pw"));
        assert_ne!(code.with_password("pw"), code.with_password("pw2"));
    }

    #[test]
    fn whoever_has_the_servers_record_and_secret_cannot_try_a_password_without_the_code() {
        use opaque_ke::{
            ClientLogin, ClientRegistration, ServerLogin, ServerRegistration, ServerSetup,
        };

        let mut rng = moose_crypto::chance::OsRng;
        let setup = ServerSetup::<Suite>::new(&mut rng);
        let code = AccountCode::generate();
        let secret = code.with_password("hunter2");
        let start = ClientRegistration::<Suite>::start(&mut rng, &secret).unwrap();
        let answer = ServerRegistration::<Suite>::start(&setup, start.message, b"ada").unwrap();
        let made = start
            .state
            .finish(&mut rng, &secret, answer.message, Default::default())
            .unwrap();
        let record = ServerRegistration::<Suite>::finish(made.message);

        // One guess at home, as both sides of a sign-in.
        let passes = |tried: &[u8]| {
            let mut rng = moose_crypto::chance::OsRng;
            let client = ClientLogin::<Suite>::start(&mut rng, tried).unwrap();
            let server = ServerLogin::start(
                &mut rng,
                &setup,
                Some(record.clone()),
                client.message,
                b"ada",
                Default::default(),
            )
            .unwrap();
            client
                .state
                .finish(&mut rng, tried, server.message, Default::default())
                .is_ok()
        };
        assert!(passes(&secret));
        assert!(!passes(b"hunter2"));
        assert!(!passes(&AccountCode::generate().with_password("hunter2")));
    }

    #[test]
    fn each_wrapping_opens_with_its_own_secret_only() {
        let key = VaultKey::generate();
        let by_password = key.wrap_for_password(&[1; 64]);
        assert_eq!(
            VaultKey::unwrap_with_password(&[1; 64], &by_password)
                .unwrap()
                .as_bytes(),
            key.as_bytes()
        );
        assert!(VaultKey::unwrap_with_password(&[2; 64], &by_password).is_err());

        let recovery = RecoveryKey::generate();
        let public = recovery.signing_key().public();
        let sealed = key.seal_to_recovery(&public).unwrap();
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
