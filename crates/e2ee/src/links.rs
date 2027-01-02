//! Key links: the key a channel had at one step of its group, sealed under the
//! one it had at a later step. Every commit brings one for each channel, and
//! the server gives them to those who may read the history, so a new device
//! reads the past with nobody there to ask.
//!
//! Who made a link is known to nobody, and no signature covers it. What it
//! opens is therefore only a key to try: it is held as unchecked
//! ([`crate::encryption::HeldKey::unchecked`]) until messages of two members
//! open with it, and nothing is ever sealed under it.
//!
//! The price: whoever has one key of a channel and the server's links has
//! every key before it. A member who may not read the history, together with
//! whoever runs the server, can; and whoever takes a device gets the whole
//! past of what it reads, as they would from the device's own keys.
//!
//! A link opens only as what it is of: another channel's, step's or space's is
//! refused, as they are its associated data. The group needs no place there:
//! the key it is sealed under is of one group at one step.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use moose_log::community::Id;
use moose_proto::v1 as pb;
use sha2::Sha256;
use zeroize::Zeroizing;

const LABEL: &[u8] = b"moose.v1 key-link";
const NONCE_BYTES: usize = 24;
/// A nonce, a key and its tag.
pub const SEALED_BYTES: usize = NONCE_BYTES + 32 + 16;

/// What a link is of: `channel`'s key at its epoch `from`, sealed under that of
/// `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub space: u64,
    pub channel: Id,
    pub from: u64,
    pub to: u64,
}

impl Step {
    fn aad(&self) -> [u8; 32] {
        let mut aad = [0; 32];
        let parts = [self.space, self.channel, self.from, self.to];
        for (at, part) in aad.chunks_exact_mut(8).zip(parts) {
            at.copy_from_slice(&part.to_be_bytes());
        }
        aad
    }
}

fn cipher(under: &[u8; 32]) -> XChaCha20Poly1305 {
    let mut key = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<Sha256>::new(None, under)
        .expand(LABEL, key.as_mut())
        .expect("32 bytes is within HKDF-SHA-256's output");
    XChaCha20Poly1305::new((&*key).into())
}

/// The link of `step`: `key` sealed under `under`.
pub fn seal(step: Step, key: &[u8; 32], under: &[u8; 32]) -> pb::KeyLink {
    let nonce: [u8; NONCE_BYTES] = moose_crypto::keys::random_bytes();
    let (msg, aad) = (&key[..], &step.aad()[..]);
    let sealed = cipher(under)
        .encrypt(XNonce::from_slice(&nonce), Payload { msg, aad })
        .expect("a key is no long message");
    pb::KeyLink {
        channel: step.channel,
        from_epoch: step.from,
        to_epoch: step.to,
        sealed: [&nonce[..], &sealed].concat(),
    }
}

/// The key that `link` of `space` leads to, if `under` is what it was sealed
/// under and it is of the channel and the epochs it names.
pub fn open(space: u64, link: &pb::KeyLink, under: &[u8; 32]) -> Option<Zeroizing<[u8; 32]>> {
    if link.sealed.len() != SEALED_BYTES || link.from_epoch >= link.to_epoch {
        return None;
    }
    let (nonce, msg) = link.sealed.split_at(NONCE_BYTES);
    let step = Step {
        space,
        channel: link.channel,
        from: link.from_epoch,
        to: link.to_epoch,
    };
    let aad = &step.aad()[..];
    let key = cipher(under).decrypt(XNonce::from_slice(nonce), Payload { msg, aad });
    let key = Zeroizing::new(key.ok()?);
    Some(Zeroizing::new(key.as_slice().try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: Step = Step {
        space: 0,
        channel: 7,
        from: 3,
        to: 4,
    };

    #[test]
    fn a_link_opens_under_its_own_key_alone() {
        let link = seal(STEP, &[1; 32], &[2; 32]);
        assert_eq!(link.sealed.len(), SEALED_BYTES);
        assert_eq!(open(0, &link, &[2; 32]).as_deref(), Some(&[1; 32]));
        assert_eq!(open(0, &link, &[1; 32]), None);
        assert_ne!(seal(STEP, &[1; 32], &[2; 32]).sealed, link.sealed);
        for at in 0..SEALED_BYTES {
            let mut changed = link.clone();
            changed.sealed[at] ^= 1;
            assert_eq!(open(0, &changed, &[2; 32]), None, "{at}");
        }
        let mut short = link.clone();
        short.sealed.pop();
        assert_eq!(open(0, &short, &[2; 32]), None);
    }

    #[test]
    fn link_of_one_channel_opens_no_other() {
        let link = seal(STEP, &[1; 32], &[2; 32]);
        let of = |channel, from_epoch, to_epoch| pb::KeyLink {
            channel,
            from_epoch,
            to_epoch,
            sealed: link.sealed.clone(),
        };
        assert!(open(0, &of(7, 3, 4), &[2; 32]).is_some());
        for (space, link) in [
            (1, of(7, 3, 4)),
            (0, of(8, 3, 4)),
            (0, of(7, 2, 4)),
            (0, of(7, 3, 5)),
            (0, of(7, 4, 4)),
            (0, of(7, 4, 3)),
        ] {
            assert_eq!(open(space, &link, &[2; 32]), None);
        }
    }
}
