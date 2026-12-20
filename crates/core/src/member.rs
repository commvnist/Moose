//! Member keys: an identity joins a community as a key made for that
//! community alone, so the community's server sees member keys and their
//! devices, never the identity behind them (decision record 0006).
//!
//! A member key is random and kept in the identity's vault. Each of the
//! identity's devices signs as a member device key derived from the member
//! key and its own device key, so every device that holds the member key can
//! make the same member document. The other members learn who is behind a
//! member key from its profile: the identity's document and a binding the
//! identity key signs, sealed under the community's names key.

use comvoip_proto::Message;
use comvoip_proto::v1::{MemberBinding, MemberProfile, RecoveryPublic, Signed};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::address::{Address, Host};
use crate::identity::{
    Document, DocumentContent, IdentityError, RecoveryKey, issue_device_certificate, sign_document,
    verify_document,
};
use crate::keys::{PublicKey, Purpose, SigningKey, random_bytes};
use crate::sealed_box;

/// The domain member addresses sit in: reserved, so nothing resolves it and
/// no server is home to a member key.
pub const MEMBER_DOMAIN: &str = "member.invalid";

const DEVICE_LABEL: &[u8] = b"comvoip.v1 member-device";
const RECOVERY_LABEL: &[u8] = b"comvoip.v1 member-recovery";

/// A member key and its member recovery key, both random.
pub struct MemberKeys {
    pub key: SigningKey,
    pub recovery: RecoveryKey,
}

impl MemberKeys {
    pub fn generate() -> Self {
        Self {
            key: SigningKey::from_seed(&random_bytes()),
            recovery: RecoveryKey::generate(),
        }
    }

    /// The member document for `identity`'s current document: see
    /// [`document`].
    pub fn document(&self, identity: &Document) -> Signed {
        document(&self.key, self.recovery.public(), identity)
    }

    /// The member recovery key's seed, sealed to the identity's recovery
    /// key (its X25519 half): only the recovery key's holder opens it.
    pub fn seal_recovery(&self, identity_recovery_seal_key: &[u8; 32]) -> Vec<u8> {
        seal_recovery(&self.recovery, identity_recovery_seal_key)
    }
}

/// [`MemberKeys::seal_recovery`] for a member recovery key at hand, as when
/// the identity's recovery key is replaced.
pub fn seal_recovery(
    member_recovery: &RecoveryKey,
    identity_recovery_seal_key: &[u8; 32],
) -> Vec<u8> {
    sealed_box::seal(
        RECOVERY_LABEL,
        identity_recovery_seal_key,
        member_recovery.seed().as_ref(),
    )
}

/// The member document of `member` for `identity`'s current document: the
/// same devices (each as its member device key, with no label and issued at
/// 0), the same version, no display name, the member address and the member
/// recovery key `recovery`. Every device holding the member key and the
/// recovery key's public half makes the same one.
pub fn document(member: &SigningKey, recovery: RecoveryPublic, identity: &Document) -> Signed {
    let device = |d: &PublicKey| device_key(member, d).public();
    let content = DocumentContent {
        recovery,
        address: address(&member.public()),
        display_name: String::new(),
        devices: identity
            .devices
            .iter()
            .filter(|d| !identity.revoked.contains(&d.device_key))
            .map(|d| issue_device_certificate(member, device(&d.device_key), "", 0))
            .collect(),
        revoked: identity.revoked.iter().map(device).collect(),
        version: identity.version,
    };
    sign_document(member, &content)
}

/// Opens a member recovery key [`MemberKeys::seal_recovery`] sealed.
pub fn open_recovery(identity_recovery: &RecoveryKey, sealed: &[u8]) -> Option<RecoveryKey> {
    let seed = sealed_box::open(RECOVERY_LABEL, &identity_recovery.seal_secret(), sealed).ok()?;
    let seed: [u8; 32] = seed.as_slice().try_into().ok()?;
    Some(RecoveryKey::from_seed(seed))
}

/// The member device key the device `device` signs with as `member`.
pub fn device_key(member: &SigningKey, device: &PublicKey) -> SigningKey {
    let seed = Zeroizing::new(member.to_seed());
    let mut out = Zeroizing::new([0u8; 32]);
    let mut info = DEVICE_LABEL.to_vec();
    info.extend_from_slice(device.as_bytes());
    Hkdf::<Sha256>::new(None, seed.as_ref())
        .expand(&info, out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    SigningKey::from_seed(&out)
}

/// A member key's address: `m-` and its first 10 bytes in lowercase base32,
/// at [`MEMBER_DOMAIN`].
pub fn address(member: &PublicKey) -> Address {
    let name = format!("m-{}", base32(&member.as_bytes()[..10]));
    Address::new(&name, Host::parse(MEMBER_DOMAIN).expect("a valid host"))
        .expect("m- and 16 base32 characters is a valid name")
}

/// Whether `address` is a member key's, which no server is home to.
pub fn is_member_address(address: &Address) -> bool {
    address.host().as_str() == MEMBER_DOMAIN
}

fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// The profile showing `identity` (its key and current document) behind
/// `member`: encoded, for sealing under a names key
/// ([`crate::names::Field::Profile`]).
pub fn profile(identity: &SigningKey, document: &Signed, member: &PublicKey) -> Vec<u8> {
    let binding = MemberBinding {
        identity_key: identity.public().to_vec(),
        member_key: member.to_vec(),
    };
    MemberProfile {
        identity_document: Some(document.clone()),
        binding: Some(identity.sign(Purpose::MemberBinding, binding.encode_to_vec())),
    }
    .encode_to_vec()
}

/// The identity document behind `member`, from a profile: its document
/// verifies, and its identity key signed a binding naming `member`.
pub fn open_profile(profile: &[u8], member: &PublicKey) -> Result<Document, IdentityError> {
    let (named, document) = read_profile(profile)?;
    if named != *member {
        return Err(IdentityError::ForeignDevice);
    }
    Ok(document)
}

/// The member key a profile binds and the identity document behind it, both
/// checked as [`open_profile`] checks them.
pub fn read_profile(profile: &[u8]) -> Result<(PublicKey, Document), IdentityError> {
    let profile = MemberProfile::decode(profile).map_err(|_| IdentityError::Malformed)?;
    let document = verify_document(
        profile
            .identity_document
            .as_ref()
            .ok_or(IdentityError::Malformed)?,
    )?;
    let binding = profile.binding.ok_or(IdentityError::Malformed)?;
    let body = document
        .identity_key
        .verify(Purpose::MemberBinding, &binding)?;
    let binding = MemberBinding::decode(body).map_err(|_| IdentityError::Malformed)?;
    if binding.identity_key != document.identity_key.as_bytes() {
        return Err(IdentityError::ForeignDevice);
    }
    let member = PublicKey::from_bytes(&binding.member_key)?;
    Ok((member, document))
}

#[cfg(test)]
mod tests;
