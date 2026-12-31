//! Deleting one's own messages: how a sender shows the server that a
//! message is theirs, when the server can't read it and may not know who
//! sent it.
//!
//! Each message goes to the server with a [`tag`], the hash of a [`secret`]
//! only its sender's devices can make: from the identity key they share and
//! the message's ref ([`crate::encryption::message_ref`]). To delete it a
//! device gives the secret, and the server compares hashes. The tag says
//! nothing about who made it, no two are alike, and a secret once shown is
//! good for the one message it deletes.

use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use moose_crypto::keys::SigningKey;

/// Messages one deletion may name: a message and its newest edits.
pub const MAX_DELETIONS: usize = 50;

/// What deletes the message with ref `reference`, sent by `identity`.
pub fn secret(identity: &SigningKey, reference: &[u8; 16]) -> [u8; 32] {
    let seed = Zeroizing::new(identity.to_seed());
    let mut info = b"moose.v1 delete-secret".to_vec();
    info.extend_from_slice(reference);
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(None, seed.as_ref())
        .expand(&info, &mut out)
        .expect("32 bytes is a valid HKDF length");
    out
}

/// What a message is stored with, for `secret` to delete it.
pub fn tag(secret: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"moose.v1 delete-tag")
        .chain_update(secret)
        .finalize()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Servers keep tags for as long as messages: a build that made others
    /// would leave people unable to delete what they sent before it.
    #[test]
    fn a_messages_tag_stays_the_same_across_versions_and_is_its_own() {
        let ana = SigningKey::from_seed(&[1; 32]);
        let made = tag(&secret(&ana, &[2; 16]));
        let hex: String = made.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "9b20e2931509d9741629f849dcb179c840f7c9573df4d797ef5960db4d8b65ef"
        );
        assert_ne!(made, tag(&secret(&ana, &[3; 16])));
        let bo = SigningKey::from_seed(&[4; 32]);
        assert_ne!(made, tag(&secret(&bo, &[2; 16])));
    }
}
