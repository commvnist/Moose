//! What an account's own devices know of each of them: its name, when it was
//! added, and which of the account's saved lists it started from. It stands
//! sealed in the step that adds the device ([`crate::chain::Device::sealed`]).

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use moose_crypto::keys::PublicKey;

use crate::secrets::{Secret, Secrets};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Details {
    /// The device's name, such as "Firefox on Linux".
    pub label: String,
    /// Unix seconds.
    pub added_at: u64,
    /// The counter of the saved lists it started from. The account's other
    /// devices tell by it that it was given older ones.
    pub started_from: Option<u64>,
}

/// The longest name kept, in bytes; "Firefox on Windows" has 18.
const MAX_LABEL: usize = 24;
/// Before sealing: a time, a counter and one (0: none), a length and the
/// padded name.
const PLAIN: usize = 8 + 8 + 1 + MAX_LABEL;

/// The key that seals them, from the account secret.
fn key(secret: &Secret) -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, secret.as_bytes())
        .expand(b"moose.v1 device-details", key.as_mut())
        .expect("32 bytes is a valid HKDF length");
    key
}

/// Bound in, so they stand for no other device.
fn bound(device: &PublicKey) -> Vec<u8> {
    [b"moose.v1 device-details".as_slice(), device.as_bytes()].concat()
}

impl Details {
    /// Always of one length. Of a longer name the end is left out.
    pub fn seal(&self, secrets: &Secrets, device: &PublicKey) -> Vec<u8> {
        let mut end = self.label.len().min(MAX_LABEL);
        while !self.label.is_char_boundary(end) {
            end -= 1;
        }
        let mut plain = [0u8; PLAIN];
        plain[..8].copy_from_slice(&self.added_at.to_le_bytes());
        let from = self.started_from.map_or(0, |n| n.saturating_add(1));
        plain[8..16].copy_from_slice(&from.to_le_bytes());
        plain[16] = end as u8;
        plain[17..17 + end].copy_from_slice(&self.label.as_bytes()[..end]);
        crate::account::seal(&key(secrets.newest()), &bound(device), &plain)
    }

    /// None where none of the account's secrets opens it for `device`.
    pub fn open(secrets: &Secrets, device: &PublicKey, sealed: &[u8]) -> Option<Self> {
        let plain = secrets
            .all()
            .find_map(|secret| crate::account::open(&key(secret), &bound(device), sealed).ok())?;
        let (added_at, rest) = plain.split_first_chunk::<8>()?;
        let (from, rest) = rest.split_first_chunk::<8>()?;
        let (length, label) = rest.split_first()?;
        Some(Self {
            label: String::from_utf8(label.get(..usize::from(*length))?.to_vec()).ok()?,
            added_at: u64::from_le_bytes(*added_at),
            started_from: u64::from_le_bytes(*from).checked_sub(1),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_crypto::keys::SigningKey;

    #[test]
    fn details_open_for_the_accounts_own_devices_and_for_that_device() {
        let (mine, device) = (Secrets::generate(), SigningKey::generate().public());
        let details = |label: &str, started_from| Details {
            label: label.into(),
            added_at: 1_700_000_000,
            started_from,
        };
        let all = [
            details("Firefox on Linux", Some(0)),
            details("", None),
            details("A", Some(u64::MAX - 1)),
        ];
        let mut length = None;
        for one in all {
            let sealed = one.seal(&mine, &device);
            assert_eq!(*length.get_or_insert(sealed.len()), sealed.len());
            // Also after a renewal.
            for secrets in [&mine, &mine.renewed()] {
                assert_eq!(Details::open(secrets, &device, &sealed), Some(one.clone()));
            }
            assert_eq!(Details::open(&Secrets::generate(), &device, &sealed), None);
            let other = SigningKey::generate().public();
            assert_eq!(Details::open(&mine, &other, &sealed), None);
        }
        // Cut between letters.
        let long = details(&"\u{e4}".repeat(20), None).seal(&mine, &device);
        let read = Details::open(&mine, &device, &long).unwrap();
        assert_eq!(read.label, "\u{e4}".repeat(12));
    }
}
