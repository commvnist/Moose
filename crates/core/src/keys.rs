//! Ed25519 keys and the signed-bytes envelope.
//!
//! Every signature binds a fixed context string for its kind, so a signature
//! made for one kind of message can never be replayed as another.

use comvoip_proto::v1::Signed;
use ed25519_dalek::{Signature, Signer};
use rand_core::{OsRng, RngCore};

/// What a signature is for. Each value fixes the context string that is
/// signed before the body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    DeviceCertificate,
    IdentityDocument,
    RotationStatement,
    RecoveryChange,
    LoginChallenge,
    CommunityEntry,
    Attestation,
    Vouch,
    Message,
    InboxItem,
    MoveProof,
    ServerCard,
    LoadCard,
    CallTicket,
    TicketPresentation,
    PeerRequest,
    CopyGrant,
    HubRequest,
    NetworkList,
    Reachability,
    InviteProof,
}

impl Purpose {
    fn context(self) -> &'static [u8] {
        match self {
            Purpose::DeviceCertificate => b"comvoip.v1 device-certificate",
            Purpose::IdentityDocument => b"comvoip.v1 identity-document",
            Purpose::RotationStatement => b"comvoip.v1 rotation-statement",
            Purpose::RecoveryChange => b"comvoip.v1 recovery-change",
            Purpose::LoginChallenge => b"comvoip.v1 login-challenge",
            Purpose::CommunityEntry => b"comvoip.v1 community-entry",
            Purpose::Attestation => b"comvoip.v1 attestation",
            Purpose::Vouch => b"comvoip.v1 vouch",
            Purpose::Message => b"comvoip.v1 message",
            Purpose::InboxItem => b"comvoip.v1 inbox-item",
            Purpose::MoveProof => b"comvoip.v1 move-proof",
            Purpose::ServerCard => b"comvoip.v1 server-card",
            Purpose::LoadCard => b"comvoip.v1 load-card",
            Purpose::CallTicket => b"comvoip.v1 call-ticket",
            Purpose::TicketPresentation => b"comvoip.v1 ticket-presentation",
            Purpose::PeerRequest => b"comvoip.v1 peer-request",
            Purpose::CopyGrant => b"comvoip.v1 copy-grant",
            Purpose::HubRequest => b"comvoip.v1 hub-request",
            Purpose::NetworkList => b"comvoip.v1 network-list",
            Purpose::Reachability => b"comvoip.v1 reachability",
            Purpose::InviteProof => b"comvoip.v1 invite-proof",
        }
    }

    fn signed_bytes(self, body: &[u8]) -> Vec<u8> {
        let context = self.context();
        let mut bytes = Vec::with_capacity(context.len() + 1 + body.len());
        bytes.extend_from_slice(context);
        bytes.push(0);
        bytes.extend_from_slice(body);
        bytes
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KeyError {
    #[error("a public key must be 32 bytes and a valid Ed25519 point")]
    BadPublicKey,
    #[error("a signature must be 64 bytes")]
    BadSignatureLength,
    #[error("the signature does not verify for this key and purpose")]
    BadSignature,
}

/// A validated Ed25519 public key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PublicKey([u8; 32]);

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey({})", hex_prefix(&self.0))
    }
}

fn hex_prefix(bytes: &[u8]) -> String {
    bytes.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

impl PublicKey {
    /// Parses 32 bytes, refusing anything that is not a valid point.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, KeyError> {
        let array: [u8; 32] = bytes.try_into().map_err(|_| KeyError::BadPublicKey)?;
        ed25519_dalek::VerifyingKey::from_bytes(&array).map_err(|_| KeyError::BadPublicKey)?;
        Ok(Self(array))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_vec(&self) -> Vec<u8> {
        self.0.to_vec()
    }

    /// Verifies `signed` for this key and purpose and returns its body.
    pub fn verify<'a>(&self, purpose: Purpose, signed: &'a Signed) -> Result<&'a [u8], KeyError> {
        let signature: [u8; 64] = signed
            .signature
            .as_slice()
            .try_into()
            .map_err(|_| KeyError::BadSignatureLength)?;
        let key = ed25519_dalek::VerifyingKey::from_bytes(&self.0)
            .expect("PublicKey holds only valid points");
        key.verify_strict(
            &purpose.signed_bytes(&signed.body),
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| KeyError::BadSignature)?;
        Ok(&signed.body)
    }

    /// A stable fingerprint people compare: 60 decimal digits in 12 groups
    /// of five. Each group is a 5-byte chunk of SHA-512 of the key, taken
    /// modulo 100000, so every digit is close to uniform.
    pub fn safety_number(&self) -> String {
        use sha2::{Digest, Sha512};
        let digest = Sha512::digest(self.0);
        digest
            .chunks(5)
            .take(12)
            .map(|chunk| {
                let value = chunk.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)) % 100_000;
                format!("{value:05}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// An Ed25519 signing key. Its bytes are wiped when dropped.
pub struct SigningKey(ed25519_dalek::SigningKey);

impl SigningKey {
    pub fn generate() -> Self {
        Self(ed25519_dalek::SigningKey::generate(&mut OsRng))
    }

    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(ed25519_dalek::SigningKey::from_bytes(seed))
    }

    /// The 32-byte seed, for storing the key in an encrypted vault.
    pub fn to_seed(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    pub fn public(&self) -> PublicKey {
        PublicKey(self.0.verifying_key().to_bytes())
    }

    /// Signs bytes as they are, with no context string: only for a protocol
    /// that binds its own labels into what it signs. MLS signs a TLS-encoded
    /// SignContent whose first byte is the short length prefix of
    /// `"MLS 1.0 " || label`, never the 'c' (0x63) every context string here
    /// begins with.
    pub(crate) fn sign_raw(&self, message: &[u8]) -> [u8; 64] {
        self.0.sign(message).to_bytes()
    }

    pub fn sign(&self, purpose: Purpose, body: Vec<u8>) -> Signed {
        let signature = self.0.sign(&purpose.signed_bytes(&body));
        Signed {
            body,
            signature: signature.to_bytes().to_vec(),
        }
    }
}

impl std::fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SigningKey(public {:?})", self.public())
    }
}

/// `N` bytes from the operating system's random source.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_verifies_for_its_own_purpose_only() {
        let key = SigningKey::generate();
        let signed = key.sign(Purpose::DeviceCertificate, b"body".to_vec());
        assert_eq!(
            key.public().verify(Purpose::DeviceCertificate, &signed),
            Ok(&b"body"[..])
        );
        assert_eq!(
            key.public().verify(Purpose::IdentityDocument, &signed),
            Err(KeyError::BadSignature)
        );
    }

    #[test]
    fn altered_body_or_other_key_fails() {
        let key = SigningKey::generate();
        let mut signed = key.sign(Purpose::Message, b"hello".to_vec());
        let other = SigningKey::generate();
        assert_eq!(
            other.public().verify(Purpose::Message, &signed),
            Err(KeyError::BadSignature)
        );
        signed.body[0] ^= 1;
        assert_eq!(
            key.public().verify(Purpose::Message, &signed),
            Err(KeyError::BadSignature)
        );
    }

    #[test]
    fn short_signature_and_bad_key_are_refused() {
        let key = SigningKey::generate();
        let mut signed = key.sign(Purpose::Message, b"x".to_vec());
        signed.signature.pop();
        assert_eq!(
            key.public().verify(Purpose::Message, &signed),
            Err(KeyError::BadSignatureLength)
        );
        assert_eq!(
            PublicKey::from_bytes(&[0u8; 31]),
            Err(KeyError::BadPublicKey)
        );
    }

    #[test]
    fn safety_number_is_twelve_groups_of_five_digits() {
        let number = SigningKey::from_seed(&[7; 32]).public().safety_number();
        let groups: Vec<_> = number.split(' ').collect();
        assert_eq!(groups.len(), 12);
        assert!(
            groups
                .iter()
                .all(|g| g.len() == 5 && g.chars().all(|c| c.is_ascii_digit()))
        );
    }
}
