//! What an account's devices share and renew together: the account secret, and
//! the vault key as it is sealed to each device.
//!
//! The account secret is what the keys of names, the secrets that delete
//! messages and the names of devices are made from. It is made anew with each
//! renewal, with a number that counts up, so a device that left knows nothing
//! of what is made after it. The ones before stay with the account, as what
//! was made from them still has to open.

use zeroize::Zeroizing;

use moose_crypto::keys::{PublicKey, Purpose, SigningKey, random_bytes};
use moose_crypto::sealed_box;
use moose_proto::v1::Signed;

use crate::account::VaultKey;
use crate::ways::vault_id;

/// One account secret.
#[derive(Clone)]
pub struct Secret {
    number: u64,
    bytes: Zeroizing<[u8; 32]>,
}

impl Secret {
    /// The first one counts as 1.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// What keys are derived from.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }
}

/// All secrets of an account, the newest first; never none.
#[derive(Clone)]
pub struct Secrets(Vec<Secret>);

/// A number and a secret.
const ENCODED: usize = 8 + 32;

impl Secrets {
    /// A new account's.
    pub fn generate() -> Self {
        Self::first(random_bytes())
    }

    /// Those of an account whose first secret is `bytes`.
    pub fn first(bytes: [u8; 32]) -> Self {
        let bytes = Zeroizing::new(bytes);
        Self(vec![Secret { number: 1, bytes }])
    }

    /// These with a new one.
    pub fn renewed(&self) -> Self {
        let next = Secret {
            number: self.newest().number + 1,
            bytes: Zeroizing::new(random_bytes()),
        };
        Self(
            std::iter::once(next)
                .chain(self.0.iter().cloned())
                .collect(),
        )
    }

    pub fn newest(&self) -> &Secret {
        &self.0[0]
    }

    pub fn all(&self) -> impl Iterator<Item = &Secret> {
        self.0.iter()
    }

    /// The one numbered `number`.
    pub fn numbered(&self, number: u64) -> Option<&Secret> {
        self.all().find(|secret| secret.number == number)
    }

    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(self.0.len() * ENCODED));
        for secret in self.all() {
            bytes.extend_from_slice(&secret.number.to_be_bytes());
            bytes.extend_from_slice(secret.bytes.as_ref());
        }
        bytes
    }

    /// Reads what [`Self::to_bytes`] wrote: at least one, and each number
    /// higher than the next.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (each, rest) = bytes.as_chunks::<ENCODED>();
        let secrets: Vec<Secret> = each
            .iter()
            .map(|one| Secret {
                number: u64::from_be_bytes(one[..8].try_into().expect("8 bytes")),
                bytes: Zeroizing::new(one[8..].try_into().expect("32 bytes")),
            })
            .collect();
        let falls = secrets.windows(2).all(|w| w[0].number > w[1].number);
        // A higher one than this leaves no room to count on.
        let counts = secrets.first()?.number < u64::from(u32::MAX) && secrets.last()?.number > 0;
        (rest.is_empty() && falls && counts).then_some(Self(secrets))
    }
}

impl Secret {
    /// What is sent to the person is sealed to the public half of this X25519
    /// key, which stands in the account's chain.
    fn seal_secret(&self) -> Zeroizing<[u8; 32]> {
        let mut key = Zeroizing::new([0u8; 32]);
        hkdf::Hkdf::<sha2::Sha256>::new(None, self.as_bytes())
            .expand(b"moose.v1 account seal", key.as_mut())
            .expect("32 bytes is a valid HKDF length");
        key
    }

    /// [`crate::chain::Secrets::seal_key`].
    pub fn seal_key(&self) -> [u8; 32] {
        let secret = x25519_dalek::StaticSecret::from(*self.seal_secret());
        x25519_dalek::PublicKey::from(&secret).to_bytes()
    }
}

impl Secrets {
    /// Opens what was sealed to the person with `label`, also before the
    /// newest renewal.
    pub fn open_sealed(&self, label: &[u8], sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        self.all().find_map(|secret| {
            let key = x25519_dalek::StaticSecret::from(*secret.seal_secret());
            sealed_box::open(label, &key, sealed).ok()
        })
    }
}

const DEVICE_LABEL: &[u8] = b"moose.v1 vault-wrap device";

/// What a renewal tells each device that stays.
#[derive(Debug, PartialEq, Eq)]
pub struct Renewed {
    /// The number of the account secret that came with the key.
    pub number: u64,
    /// The device that made the renewal. Whether it is one of the account's is
    /// for whoever opens this to see.
    pub by: PublicKey,
    pub key: [u8; 32],
}

/// What `by` signs: who may open it, the key's id and the number. The rest is
/// of fixed length.
fn renewed_body(to: &PublicKey, key: &VaultKey, number: u64) -> Vec<u8> {
    [&to.as_bytes()[..], &vault_id(key), &number.to_be_bytes()].concat()
}

/// Seals `key`, the vault key that came with the account secret `number`, to
/// the device `to`. The device `by` signs it, so that a server can't put a key
/// of its own there. None where nothing can be sealed to `to`.
pub fn seal_to_device(
    key: &VaultKey,
    number: u64,
    by: &SigningKey,
    to: &PublicKey,
) -> Option<Vec<u8>> {
    let signature = by.sign(Purpose::VaultRenewed, renewed_body(to, key, number));
    let plain = Zeroizing::new(
        [
            &key.as_bytes()[..],
            &number.to_be_bytes(),
            by.public().as_bytes(),
            &signature.signature,
        ]
        .concat(),
    );
    sealed_box::seal_to(DEVICE_LABEL, to, &plain)
}

/// Opens what [`seal_to_device`] sealed to `device`. None where it doesn't
/// open or isn't signed by the device it names.
pub fn open_as_device(device: &SigningKey, sealed: &[u8]) -> Option<Renewed> {
    let plain = sealed_box::open_for(DEVICE_LABEL, device, sealed).ok()?;
    let (key, rest) = plain.split_first_chunk::<32>()?;
    let (number, rest) = rest.split_first_chunk::<8>()?;
    let (by, signature) = rest.split_first_chunk::<32>()?;
    let (number, by) = (u64::from_be_bytes(*number), PublicKey::from_bytes(by).ok()?);
    let signed = Signed {
        body: renewed_body(&device.public(), &VaultKey::from_bytes(*key), number),
        signature: signature.to_vec(),
        second: Vec::new(),
    };
    by.verify(Purpose::VaultRenewed, &signed).ok()?;
    let key = *key;
    Some(Renewed { number, by, key })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_count_up_and_keep_the_ones_before() {
        let first = Secrets::generate();
        let second = first.renewed();
        assert_eq!((first.newest().number(), second.newest().number()), (1, 2));
        assert_ne!(first.newest().as_bytes(), second.newest().as_bytes());
        let before = second.numbered(1).unwrap();
        assert_eq!(before.as_bytes(), first.newest().as_bytes());
        assert!(second.numbered(3).is_none());

        let bytes = second.to_bytes();
        let read = Secrets::from_bytes(&bytes).unwrap();
        assert_eq!(read.to_bytes(), bytes);
        let (newest, oldest) = bytes.split_at(ENCODED);
        for bad in [
            &[][..],
            &bytes[1..],
            &[oldest, newest].concat(),
            &[newest, newest].concat(),
            &[0; ENCODED],
            &[0xff; ENCODED],
        ] {
            assert!(Secrets::from_bytes(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn what_was_sealed_to_the_person_opens_after_a_renewal_and_for_nobody_else() {
        let mine = Secrets::generate();
        let sealed = sealed_box::seal(b"label", &mine.newest().seal_key(), b"hello");
        for secrets in [&mine, &mine.renewed()] {
            let opened = secrets.open_sealed(b"label", &sealed).unwrap();
            assert_eq!(opened.as_slice(), b"hello");
            assert!(secrets.open_sealed(b"other", &sealed).is_none());
        }
        assert!(Secrets::generate().open_sealed(b"label", &sealed).is_none());
        // Nobody who left reads what is sent after the renewal.
        let after = sealed_box::seal(b"label", &mine.renewed().newest().seal_key(), b"hello");
        assert!(mine.open_sealed(b"label", &after).is_none());
    }

    #[test]
    fn a_renewed_key_opens_on_its_own_device_and_names_who_made_it() {
        let (by, to) = (SigningKey::generate(), SigningKey::generate());
        let key = VaultKey::generate();
        let sealed = seal_to_device(&key, 7, &by, &to.public()).unwrap();
        let opened = open_as_device(&to, &sealed).unwrap();
        assert_eq!((opened.number, opened.by), (7, by.public()));
        assert_eq!(&opened.key, key.as_bytes());
        assert_eq!(open_as_device(&by, &sealed), None);

        // Sealed on by somebody who holds no device's key.
        let plain = sealed_box::open_for(DEVICE_LABEL, &to, &sealed).unwrap();
        let again = |change: fn(&mut Vec<u8>)| {
            let mut plain = plain.to_vec();
            change(&mut plain);
            let sealed = sealed_box::seal_to(DEVICE_LABEL, &to.public(), &plain).unwrap();
            open_as_device(&to, &sealed)
        };
        assert!(again(|_| ()).is_some());
        assert_eq!(again(|plain| plain[0] ^= 1), None, "another key");
        assert_eq!(again(|plain| plain[39] ^= 1), None, "another number");
        assert_eq!(again(|plain| plain.truncate(100)), None);
        let other = SigningKey::generate();
        let theirs = sealed_box::seal_to(DEVICE_LABEL, &other.public(), &plain).unwrap();
        assert_eq!(open_as_device(&other, &theirs), None, "another device");
    }
}
