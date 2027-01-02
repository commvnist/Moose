//! Ed25519 keys and the signed-bytes envelope.
//!
//! Every signature binds a fixed context string for its kind, so a signature
//! made for one kind of message can never be replayed as another.

use ed25519_dalek::{Signature, Signer};
use moose_proto::v1::Signed;
use rand_core::RngCore;

use crate::chance::OsRng;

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
    CallAsk,
    CallSetup,
    TicketPresentation,
    PeerRequest,
    CopyGrant,
    HubRequest,
    NetworkList,
    Reachability,
    InviteProof,
    ReportKey,
    BotCard,
    MemberBinding,
    SessionProof,
    NoticeAnswer,
    HandOver,
    RecoveryOrder,
    MemberStatus,
    DeviceOrder,
    RecoveryAccount,
    AccountStep,
    AccountStepSecond,
    EntrySecond,
    DeviceConsent,
    WayProof,
    WayOrder,
}

impl Purpose {
    /// Part of every signature made so far: the protocol's own words, which
    /// never follow the product's name (web/scripts/kept.mjs pins them).
    fn context(self) -> &'static [u8] {
        match self {
            Purpose::DeviceCertificate => b"moose.v1 device-certificate",
            Purpose::IdentityDocument => b"moose.v1 identity-document",
            Purpose::RotationStatement => b"moose.v1 rotation-statement",
            Purpose::RecoveryChange => b"moose.v1 recovery-change",
            Purpose::LoginChallenge => b"moose.v1 login-challenge",
            Purpose::CommunityEntry => b"moose.v1 community-entry",
            Purpose::Attestation => b"moose.v1 attestation",
            Purpose::Vouch => b"moose.v1 vouch",
            Purpose::Message => b"moose.v1 message",
            Purpose::InboxItem => b"moose.v1 inbox-item",
            Purpose::MoveProof => b"moose.v1 move-proof",
            Purpose::ServerCard => b"moose.v1 server-card",
            Purpose::LoadCard => b"moose.v1 load-card",
            Purpose::CallTicket => b"moose.v1 call-ticket",
            Purpose::CallAsk => b"moose.v1 call-ask",
            Purpose::CallSetup => b"moose.v1 call-setup",
            Purpose::TicketPresentation => b"moose.v1 ticket-presentation",
            Purpose::PeerRequest => b"moose.v1 peer-request",
            Purpose::CopyGrant => b"moose.v1 copy-grant",
            Purpose::HubRequest => b"moose.v1 hub-request",
            Purpose::NetworkList => b"moose.v1 network-list",
            Purpose::Reachability => b"moose.v1 reachability",
            Purpose::InviteProof => b"moose.v1 invite-proof",
            Purpose::MemberBinding => b"moose.v1 member-binding",
            Purpose::ReportKey => b"moose.v1 report-key",
            Purpose::BotCard => b"moose.v1 bot-card",
            Purpose::SessionProof => b"moose.v1 session-proof",
            Purpose::NoticeAnswer => b"moose.v1 notice-answer",
            Purpose::HandOver => b"moose.v1 hand-over",
            Purpose::RecoveryOrder => b"moose.v1 recovery-order",
            Purpose::MemberStatus => b"moose.v1 member-status",
            Purpose::DeviceOrder => b"moose.v1 device-order",
            Purpose::RecoveryAccount => b"moose.v1 recovery-account",
            Purpose::AccountStep => b"moose.v1 account-step",
            Purpose::AccountStepSecond => b"moose.v1 account-step second",
            Purpose::EntrySecond => b"moose.v1 entry second",
            Purpose::DeviceConsent => b"moose.v1 device-consent",
            Purpose::WayProof => b"moose.v1 way-proof",
            Purpose::WayOrder => b"moose.v1 way-order",
        }
    }

    /// What the second signature is for, of the two kinds that may have one.
    fn second(self) -> Option<Self> {
        match self {
            Purpose::AccountStep => Some(Purpose::AccountStepSecond),
            Purpose::CommunityEntry => Some(Purpose::EntrySecond),
            _ => None,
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
    #[error("a second signature stands where none may be, or is missing")]
    Second,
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

    /// The X25519 key that seals to whoever holds this key: the same point,
    /// as X25519 writes it. None for the few points of small order, whose
    /// boxes anybody opens.
    pub(crate) fn agreement_key(&self) -> Option<[u8; 32]> {
        let key = ed25519_dalek::VerifyingKey::from_bytes(&self.0)
            .expect("PublicKey holds only valid points");
        (!key.is_weak()).then(|| key.to_montgomery().to_bytes())
    }

    /// Verifies `signed` for this key and purpose and returns its body. One
    /// with a second signature is refused: who expects that one asks
    /// [`Self::verify_both`].
    pub fn verify<'a>(&self, purpose: Purpose, signed: &'a Signed) -> Result<&'a [u8], KeyError> {
        if !signed.second.is_empty() {
            return Err(KeyError::Second);
        }
        self.verify_bytes(purpose, &signed.body, &signed.signature)?;
        Ok(&signed.body)
    }

    /// Verifies `signed` where two keys have signed it: this one for
    /// `purpose`, and `second` for approving it. Both must be good.
    pub fn verify_both<'a>(
        &self,
        purpose: Purpose,
        second: &PublicKey,
        signed: &'a Signed,
    ) -> Result<&'a [u8], KeyError> {
        let approval = purpose.second().ok_or(KeyError::Second)?;
        if signed.second.is_empty() {
            return Err(KeyError::Second);
        }
        self.verify_bytes(purpose, &signed.body, &signed.signature)?;
        second.verify_bytes(approval, &signed.body, &signed.second)?;
        Ok(&signed.body)
    }

    fn verify_bytes(
        &self,
        purpose: Purpose,
        body: &[u8],
        signature: &[u8],
    ) -> Result<(), KeyError> {
        let signature: [u8; 64] = signature
            .try_into()
            .map_err(|_| KeyError::BadSignatureLength)?;
        let key = ed25519_dalek::VerifyingKey::from_bytes(&self.0)
            .expect("PublicKey holds only valid points");
        key.verify_strict(
            &purpose.signed_bytes(body),
            &Signature::from_bytes(&signature),
        )
        .map_err(|_| KeyError::BadSignature)
    }
}

/// What a scanned verification code says about a pair of keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeCheck {
    /// The code names exactly these two keys.
    Matches,
    /// A verification code, for another pair of keys.
    Differs,
    /// Not a verification code (or another version's).
    Unreadable,
}

/// Bound into the safety number's hash, so its digits never equal a hash
/// of the same keys made for another use.
const SAFETY_NUMBER_CONTEXT: &[u8] = b"moose.v1 safety-number";
/// What a verification code begins with; the digit after it is its
/// version.
const CODE_PREFIX: &str = "moose-verify:1:";

/// The two keys in byte order, so both people get the same pair.
fn sorted<'a>(a: &'a PublicKey, b: &'a PublicKey) -> [&'a PublicKey; 2] {
    if a <= b { [a, b] } else { [b, a] }
}

/// The safety number two people compare to check that each holds the
/// other's real identity key: the same for (a, b) and (b, a), and
/// different once either key changes. 60 decimal digits in 12 groups of
/// five; each group is a 5-byte chunk of SHA-512 over a context string
/// and both keys in byte order, taken modulo 100000, so every digit is
/// close to uniform.
pub fn safety_number(a: &PublicKey, b: &PublicKey) -> String {
    use sha2::{Digest, Sha512};
    let [first, second] = sorted(a, b);
    let mut hash = Sha512::new();
    hash.update(SAFETY_NUMBER_CONTEXT);
    hash.update([0]);
    hash.update(first.as_bytes());
    hash.update(second.as_bytes());
    hash.finalize()
        .chunks(5)
        .take(12)
        .map(|chunk| {
            let value = chunk.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)) % 100_000;
            format!("{value:05}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text a verification QR code carries for the pair (a, b): a prefix
/// naming its version, then both keys in byte order as 128 lowercase hex
/// digits. Text, not raw bytes, since a scanner hands back what it reads
/// as a string. The same for (a, b) and (b, a), so either person's code
/// checks against the other's pair.
pub fn verification_code(a: &PublicKey, b: &PublicKey) -> String {
    let mut code = String::with_capacity(CODE_PREFIX.len() + 128);
    code.push_str(CODE_PREFIX);
    for key in sorted(a, b) {
        for byte in key.as_bytes() {
            code.push_str(&format!("{byte:02x}"));
        }
    }
    code
}

/// Checks a scanned code against the pair (mine, theirs). Surrounding
/// whitespace and the hex digits' letter case are ignored; anything else
/// that isn't exactly a version-1 code is `Unreadable`.
pub fn check_verification_code(code: &str, mine: &PublicKey, theirs: &PublicKey) -> CodeCheck {
    let Some(digits) = code.trim().strip_prefix(CODE_PREFIX) else {
        return CodeCheck::Unreadable;
    };
    if digits.len() != 128 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return CodeCheck::Unreadable;
    }
    if digits.eq_ignore_ascii_case(&verification_code(mine, theirs)[CODE_PREFIX.len()..]) {
        CodeCheck::Matches
    } else {
        CodeCheck::Differs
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

    /// The secret half of [`PublicKey::agreement_key`]. Kept private to
    /// moose-crypto; identity and e2ee use `sealed_box`'s narrow agreement
    /// helpers instead, and `sealed_box` is not re-exported by moose-core.
    pub(crate) fn agreement_secret(&self) -> x25519_dalek::StaticSecret {
        x25519_dalek::StaticSecret::from(self.0.to_scalar_bytes())
    }

    /// Signs an MLS `SignContent`, whose first byte is the short length
    /// prefix of `"MLS 1.0 " || label` and so never the 'm' (0x6d) every
    /// context string here begins with. Public only for `moose-mls-wire`'s
    /// OpenMLS signer; anything not labelled as MLS is refused, so this
    /// cannot sign arbitrary bytes through the shared `moose_core::keys`
    /// re-export.
    pub fn sign_mls(&self, payload: &[u8]) -> Option<[u8; 64]> {
        let labelled = matches!(payload.split_first(),
            Some((&length, rest)) if length < 64 && rest.starts_with(b"MLS 1.0 "));
        labelled.then(|| self.0.sign(payload).to_bytes())
    }

    pub fn sign(&self, purpose: Purpose, body: Vec<u8>) -> Signed {
        let signature = self.0.sign(&purpose.signed_bytes(&body));
        Signed {
            body,
            signature: signature.to_bytes().to_vec(),
            second: Vec::new(),
        }
    }

    /// Adds this key's approval to what another signed for `purpose`. None
    /// where nothing of that kind has a second signature.
    pub fn sign_second(&self, purpose: Purpose, mut signed: Signed) -> Option<Signed> {
        let bytes = purpose.second()?.signed_bytes(&signed.body);
        signed.second = self.0.sign(&bytes).to_bytes().to_vec();
        Some(signed)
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
    fn a_second_signature_counts_only_where_it_is_asked_for() {
        let (device, way, other) = (
            SigningKey::generate(),
            SigningKey::generate(),
            SigningKey::generate(),
        );
        let step = Purpose::AccountStep;
        let alone = device.sign(step, b"step".to_vec());
        let both = way.sign_second(step, alone.clone()).unwrap();
        let (by, second) = (device.public(), way.public());
        assert_eq!(by.verify_both(step, &second, &both), Ok(&b"step"[..]));
        assert_eq!(by.verify(step, &alone), Ok(&b"step"[..]));
        // Nobody who reads one signature overlooks the other, nor takes one
        // for two.
        assert_eq!(by.verify(step, &both), Err(KeyError::Second));
        assert_eq!(by.verify_both(step, &second, &alone), Err(KeyError::Second));
        assert_eq!(
            by.verify_both(step, &other.public(), &both),
            Err(KeyError::BadSignature)
        );
        assert_eq!(
            other.public().verify_both(step, &second, &both),
            Err(KeyError::BadSignature)
        );
        // Neither signature stands for the other, nor for another kind's.
        let swapped = Signed {
            signature: both.second.clone(),
            second: both.signature.clone(),
            ..both.clone()
        };
        assert_eq!(
            second.verify_both(step, &by, &swapped),
            Err(KeyError::BadSignature)
        );
        let entry = device.sign(Purpose::CommunityEntry, b"step".to_vec());
        let entry = Signed {
            second: both.second.clone(),
            ..entry
        };
        assert_eq!(
            by.verify_both(Purpose::CommunityEntry, &second, &entry),
            Err(KeyError::BadSignature)
        );
        let short = Signed {
            second: vec![0; 63],
            ..both.clone()
        };
        assert_eq!(
            by.verify_both(step, &second, &short),
            Err(KeyError::BadSignatureLength)
        );
        // Nothing else has one.
        let message = device.sign(Purpose::Message, b"step".to_vec());
        assert_eq!(way.sign_second(Purpose::Message, message.clone()), None);
        let message = Signed {
            second: both.second,
            ..message
        };
        assert_eq!(by.verify(Purpose::Message, &message), Err(KeyError::Second));
        assert_eq!(
            by.verify_both(Purpose::Message, &second, &message),
            Err(KeyError::Second)
        );
    }

    fn key(seed: u8) -> PublicKey {
        SigningKey::from_seed(&[seed; 32]).public()
    }

    #[test]
    fn safety_number_is_the_same_for_both_people_and_changes_with_either_key() {
        let (alice, bob, carol) = (key(1), key(2), key(3));
        let number = safety_number(&alice, &bob);
        assert_eq!(number, safety_number(&bob, &alice));
        assert_ne!(number, safety_number(&alice, &carol));
        assert_ne!(number, safety_number(&carol, &bob));
    }

    #[test]
    fn safety_number_matches_its_fixed_vector() {
        // SHA-512("moose.v1 safety-number" || 0 || both keys in byte
        // order), each 5-byte chunk modulo 100000, worked with Python's
        // hashlib and the keys of seeds 0x01.. and 0x02.. from the
        // `cryptography` package.
        assert_eq!(
            safety_number(&key(2), &key(1)),
            "80817 88901 14510 57835 74890 69282 13196 71927 24508 66183 66805 11055"
        );
    }

    #[test]
    fn a_code_checks_against_its_pair_in_either_order_only() {
        let (alice, bob, carol) = (key(1), key(2), key(3));
        let code = verification_code(&alice, &bob);
        assert_eq!(
            check_verification_code(&code, &bob, &alice),
            CodeCheck::Matches
        );
        assert_eq!(
            check_verification_code(
                &code.to_uppercase().replace("MOOSE-VERIFY", "moose-verify"),
                &alice,
                &bob
            ),
            CodeCheck::Matches
        );
        assert_eq!(
            check_verification_code(&code, &alice, &carol),
            CodeCheck::Differs
        );
        for bad in [
            &code[..code.len() - 1],
            &code.replace(":1:", ":2:"),
            "https://example.com",
            "",
        ] {
            assert_eq!(
                check_verification_code(bad, &alice, &bob),
                CodeCheck::Unreadable,
                "{bad}"
            );
        }
    }
}
