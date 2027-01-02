//! The two ways into an account besides its devices: the password, with the
//! account code, and the recovery key. Each is a signing key whose public half
//! stands in the account's chain ([`crate::chain`]). It approves what a device
//! alone may not do, and opens the account to a new device.

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use moose_proto::v1::Signed;

use crate::account::VaultKey;
use crate::address::Host;
use moose_crypto::keys::{KeyError, PublicKey, Purpose, SigningKey};

/// The password's key, from the export key of an OPAQUE registration or
/// login. It is stored nowhere: made where the password was typed, used once
/// and wiped when dropped. The recovery key's is
/// [`crate::recovery::RecoveryKey::signing_key`].
pub fn password_way(export_key: &[u8]) -> SigningKey {
    let mut seed = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, export_key)
        .expand(b"moose.v1 way password", seed.as_mut())
        .expect("32 bytes is a valid HKDF length");
    SigningKey::from_seed(&seed)
}

/// What the account's newest renewal says of its vault key, so that a device
/// knows the right one. It tells nothing about the key.
pub fn vault_id(key: &VaultKey) -> [u8; 16] {
    let mut id = [0u8; 16];
    Hkdf::<Sha256>::new(None, key.as_bytes())
        .expand(b"moose.v1 vault-id", &mut id)
        .expect("16 bytes is a valid HKDF length");
    id
}

/// What a way orders an account's server to do, where no device of the account
/// signs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WayOrder {
    /// Let a new device read what it needs to add itself. With the recovery key
    /// it names that key in the account's place: whoever signs in so knows the
    /// login name alone, and no server tells whose id goes with one.
    SignIn,
    /// Delete the account.
    Delete,
}

impl WayOrder {
    /// The order for `account` at `server` in answer to `challenge`, which the
    /// server takes once: no other server, account or order can use it. The
    /// host and the order's name hold no NUL and the rest is of fixed length.
    fn body(self, server: &Host, account: &PublicKey, challenge: &[u8; 32]) -> Vec<u8> {
        let name: &[u8] = match self {
            Self::SignIn => b"sign-in",
            Self::Delete => b"delete",
        };
        [
            server.as_str().as_bytes(),
            &[0],
            name,
            &[0],
            account.as_bytes(),
            challenge,
        ]
        .concat()
    }

    /// The 64-byte signature of `way`.
    pub fn sign(
        self,
        way: &SigningKey,
        server: &Host,
        account: &PublicKey,
        challenge: &[u8; 32],
    ) -> Vec<u8> {
        let body = self.body(server, account, challenge);
        way.sign(Purpose::WayOrder, body).signature
    }

    /// Checks that `way` signed this in answer to `challenge`. Whether it is a
    /// way of the account's is for the chain to say
    /// ([`crate::chain::AccountState::which_way`]).
    pub fn verify(
        self,
        way: &PublicKey,
        signature: &[u8],
        server: &Host,
        account: &PublicKey,
        challenge: &[u8; 32],
    ) -> Result<(), KeyError> {
        let signed = Signed {
            body: self.body(server, account, challenge),
            signature: signature.to_vec(),
            second: Vec::new(),
        };
        way.verify(Purpose::WayOrder, &signed).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ways_order_counts_for_what_it_names_alone() {
        let (way, account) = (SigningKey::generate(), SigningKey::generate().public());
        let host = |name: &str| Host::parse(name).unwrap();
        let (server, challenge) = (host("moose.example"), [7; 32]);
        let signature = WayOrder::SignIn.sign(&way, &server, &account, &challenge);
        let other = SigningKey::generate().public();
        let (by, home) = (way.public(), &server);
        let good = WayOrder::SignIn.verify(&by, &signature, home, &account, &challenge);
        assert_eq!(good, Ok(()));
        for bad in [
            WayOrder::Delete.verify(&by, &signature, home, &account, &challenge),
            WayOrder::SignIn.verify(&other, &signature, home, &account, &challenge),
            WayOrder::SignIn.verify(
                &by,
                &signature,
                &host("other.example"),
                &account,
                &challenge,
            ),
            WayOrder::SignIn.verify(&by, &signature, home, &other, &challenge),
            WayOrder::SignIn.verify(&by, &signature, home, &account, &[8; 32]),
        ] {
            assert_eq!(bad, Err(KeyError::BadSignature));
        }
    }

    #[test]
    fn ways_from_one_secret_are_apart() {
        let export = [5; 64];
        let way = password_way(&export);
        assert_eq!(way.public(), password_way(&export).public());
        assert_ne!(way.public(), password_way(&[6; 64]).public());
        let (key, other) = (VaultKey::from_bytes([5; 32]), VaultKey::from_bytes([6; 32]));
        assert_eq!(vault_id(&key), vault_id(&VaultKey::from_bytes([5; 32])));
        assert_ne!(vault_id(&key), vault_id(&other));
        // Nor is the one the beginning of the other.
        assert_ne!(vault_id(&key)[..], password_way(&[5; 32]).to_seed()[..16]);
    }
}
