//! Member keys: an identity joins a community as a key made for that
//! community alone, so the community's server sees member keys and their
//! devices, never the identity behind them (decision record 0006).
//!
//! A member key is random and kept in the identity's vault. Each of the
//! identity's devices signs as a member device key derived from the member
//! key and its own device key, so every device that holds the member key can
//! make the same member document. The other members learn who is behind a
//! member key from its profile, which the identity key signs and every text they
//! send carries.

use hkdf::Hkdf;
use moose_proto::Message;
use moose_proto::v1::{MemberBinding, MemberProfile, RecoveryPublic, Signed};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::address::{Address, Host};
use crate::identity::{
    Document, DocumentContent, IdentityError, MAX_DOCUMENT_BYTES, Recovery, RecoveryKey,
    issue_device_certificate, sign_document, verify_document,
};
use moose_crypto::keys::{PublicKey, Purpose, SigningKey, random_bytes};
use moose_crypto::sealed_box;

/// The domain member addresses sit in: reserved, so nothing resolves it and
/// no server is home to a member key.
pub const MEMBER_DOMAIN: &str = "member.invalid";

/// The largest profile: a document of the largest size and its binding, as they
/// were before 0.18.
const MAX_PROFILE_BYTES: usize = MAX_DOCUMENT_BYTES + 1024;

/// The most characters of a display name in a profile, as a server takes them.
const MAX_NAME: usize = 64;

/// What every sealed message holds of who its sender is: the device
/// certificate, the key of a text's sender's profile, and the member profile in
/// room that makes up for what the others are shorter by. The longest of all
/// fit, so it is as much for everybody: a message's size doesn't tell which
/// kind of member wrote it.
pub const SENDER_BYTES: usize = 1132;

const DEVICE_LABEL: &[u8] = b"moose.v1 member-device";
const RECOVERY_LABEL: &[u8] = b"moose.v1 member-recovery";
const SALT_LABEL: &[u8] = b"moose.v1 member-salt";
const COMMITMENT_LABEL: &[u8] = b"moose.v1 identity-commitment";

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

/// The salt of `member`'s commitment, one way from its seed: every device that
/// holds the member key makes the same, and whoever is shown it learns nothing
/// of the seed.
pub fn salt(member: &SigningKey) -> [u8; 32] {
    let seed = Zeroizing::new(member.to_seed());
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(None, seed.as_ref())
        .expand(SALT_LABEL, &mut out)
        .expect("32 bytes is a valid HKDF length");
    out
}

/// What the log holds of the identity behind `member`: `SHA-256(label ‖ salt ‖
/// member key ‖ identity key)`. The member key stands for the community, as it
/// is made for that one alone, so a commitment is worth nothing in another.
/// The address, name and devices can change under it.
pub fn commitment(salt: &[u8; 32], member: &PublicKey, identity: &PublicKey) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(COMMITMENT_LABEL);
    hash.update(salt);
    hash.update(member.as_bytes());
    hash.update(identity.as_bytes());
    hash.finalize().into()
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

/// Who stands behind a member key: what the other members need of the
/// identity's document, signed by its identity key. Its devices stay out, so
/// it is short, however many there are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub identity_key: PublicKey,
    pub recovery: Recovery,
    pub address: Address,
    pub display_name: String,
    /// The version of the document it was made from.
    pub version: u64,
    /// Opens the member key's commitment, where it was given ([`salt`]).
    pub salt: Option<[u8; 32]>,
}

impl Profile {
    /// Whether this identity is the one that `bound`, of `member`, names.
    pub fn opens(&self, bound: &[u8; 32], member: &PublicKey) -> bool {
        let made = |salt| commitment(salt, member, &self.identity_key);
        self.salt.as_ref().map(made).as_ref() == Some(bound)
    }
}

impl From<&Document> for Profile {
    fn from(document: &Document) -> Self {
        Self {
            identity_key: document.identity_key,
            recovery: document.recovery,
            address: document.address.clone(),
            display_name: document.display_name.clone(),
            version: document.version,
            salt: None,
        }
    }
}

/// The profile showing `identity`, by its current document, behind `member`,
/// encoded: for a server, which is told who that is.
pub fn profile(identity: &SigningKey, document: &Document, member: &PublicKey) -> Vec<u8> {
    signed_profile(identity, document, member, Vec::new())
}

/// The same for the other members, which opens the member key's commitment.
pub fn bound_profile(identity: &SigningKey, document: &Document, member: &SigningKey) -> Vec<u8> {
    let salt = salt(member).to_vec();
    signed_profile(identity, document, &member.public(), salt)
}

fn signed_profile(
    identity: &SigningKey,
    document: &Document,
    member: &PublicKey,
    salt: Vec<u8>,
) -> Vec<u8> {
    let binding = MemberBinding {
        identity_key: identity.public().to_vec(),
        member_key: member.to_vec(),
        recovery: Some(RecoveryPublic {
            sign_key: document.recovery.sign_key.to_vec(),
            seal_key: document.recovery.seal_key.to_vec(),
        }),
        address: document.address.to_string(),
        display_name: document.display_name.chars().take(MAX_NAME).collect(),
        version: document.version,
        salt,
    };
    MemberProfile {
        identity_document: None,
        binding: Some(identity.sign(Purpose::MemberBinding, binding.encode_to_vec())),
    }
    .encode_to_vec()
}

/// `profile` (empty for none) in the room a message has for it, where the rest
/// it says of its sender takes `beside` bytes.
#[doc(hidden)]
pub fn in_room(profile: &[u8], beside: usize) -> Vec<u8> {
    let room = SENDER_BYTES.saturating_sub(beside).max(2);
    // One that doesn't fit isn't one made here, and says nothing.
    let profile = if profile.len() + 2 <= room {
        profile
    } else {
        &[]
    };
    let mut out = (profile.len() as u16).to_be_bytes().to_vec();
    out.extend_from_slice(profile);
    out.resize(room, 0);
    out
}

/// The profile in `room`; empty for none.
pub fn out_of_room(room: &[u8]) -> &[u8] {
    let Some((length, rest)) = room.split_first_chunk::<2>() else {
        return &[];
    };
    rest.get(..usize::from(u16::from_be_bytes(*length)))
        .unwrap_or_default()
}

/// Who stands behind `member`, from a profile their identity key signed for
/// that member key.
pub fn open_profile(profile: &[u8], member: &PublicKey) -> Result<Profile, IdentityError> {
    let (named, behind) = read_profile(profile)?;
    if named != *member {
        return Err(IdentityError::ForeignDevice);
    }
    Ok(behind)
}

/// The member key a profile names and who stands behind it, checked as
/// [`open_profile`] checks them.
pub fn read_profile(profile: &[u8]) -> Result<(PublicKey, Profile), IdentityError> {
    if profile.len() > MAX_PROFILE_BYTES {
        return Err(IdentityError::TooLarge);
    }
    let profile = MemberProfile::decode(profile).map_err(|_| IdentityError::Malformed)?;
    let signed = profile.binding.ok_or(IdentityError::Malformed)?;
    // The key is inside; what it signed is checked with it.
    let binding =
        MemberBinding::decode(signed.body.as_slice()).map_err(|_| IdentityError::Malformed)?;
    let identity_key = PublicKey::from_bytes(&binding.identity_key)?;
    identity_key.verify(Purpose::MemberBinding, &signed)?;
    let member = PublicKey::from_bytes(&binding.member_key)?;
    if let Some(document) = &profile.identity_document {
        let document = verify_document(document)?;
        if document.identity_key != identity_key {
            return Err(IdentityError::ForeignDevice);
        }
        return Ok((member, Profile::from(&document)));
    }
    let behind = Profile {
        identity_key,
        recovery: Recovery::parse(binding.recovery.as_ref())?,
        address: Address::parse(&binding.address).map_err(|_| IdentityError::BadAddress)?,
        display_name: binding.display_name,
        version: binding.version,
        salt: binding.salt.as_slice().try_into().ok(),
    };
    Ok((member, behind))
}

#[cfg(test)]
mod tests;
