//! Identities: identity keys, device certificates, identity documents, the
//! recovery key, and the rules a client follows to track another user's
//! identity over time (pinning, rotation, disputes).

mod held;

use std::collections::BTreeSet;

use hkdf::Hkdf;
use moose_proto::Message;
use moose_proto::v1::{
    DeviceCertificate, DeviceStart, IdentityDocument, RecoveryChange, RecoveryPublic,
    RotationStatement, Signed,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::address::{Address, Host};
use crate::secrets::{Secret, Secrets};
use moose_crypto::keys::{KeyError, PublicKey, Purpose, SigningKey};

pub use held::{Compared, Held, compare};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum IdentityError {
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error("the identity document is over 8 KiB: remove old devices from it")]
    TooLarge,
    #[error("the data could not be decoded")]
    Malformed,
    #[error("the address in the document is not valid")]
    BadAddress,
    #[error("a device certificate was issued by another identity")]
    ForeignDevice,
    #[error("the device is not certified by this identity, or has been revoked")]
    UnknownDevice,
    #[error("the document is signed by a key other than this identity's current key")]
    NotCurrentIdentity,
    #[error("the document names a different recovery key than the one pinned")]
    RecoveryMismatch,
    #[error("the document's version is not newer than the one already held")]
    StaleVersion,
    #[error("two different documents claim the same version")]
    VersionConflict,
    #[error("the statement is not signed by this identity's recovery key")]
    NotRecoveryKey,
    #[error("the statement rotates a key this identity does not currently use")]
    UnknownOldKey,
    #[error("this identity is disputed: two rotations signed by its recovery key conflict")]
    Disputed,
    #[error("a recovery key is 55 characters from the recovery key alphabet with a valid checksum")]
    BadRecoveryKey,
}

fn decode<M: Message + Default>(bytes: &[u8]) -> Result<M, IdentityError> {
    M::decode(bytes).map_err(|_| IdentityError::Malformed)
}

// ---------------------------------------------------------------------------
// Recovery key

/// The recovery key: a 32-byte seed from which a signing key (for rotation
/// statements) and an X25519 key (to which the vault key is sealed) are
/// derived. It is shown to the user once and never stored in the vault.
pub struct RecoveryKey {
    seed: Zeroizing<[u8; 32]>,
}

/// The account a recovery key was made for, as whoever holds that key said:
/// the home keeps it beside the vault, so a sign-in with
/// the key alone can tell the account from another of that name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryAccount {
    pub home: Host,
    /// The account's name there.
    pub name: String,
    pub identity: PublicKey,
    /// Higher for each identity that follows another. Nothing is decided by
    /// it: a sign-in with the key alone has no earlier one to compare with.
    pub number: u64,
}

/// The recovery key's public half, the identity and the number.
const ACCOUNT_FIXED: usize = 32 + 32 + 8;

/// The X25519 secret derived from a recovery key.
pub type SealSecret = x25519_dalek::StaticSecret;

pub(crate) const RECOVERY_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

impl RecoveryKey {
    pub fn generate() -> Self {
        let mut seed = Zeroizing::new([0u8; 32]);
        rand_core::RngCore::fill_bytes(&mut moose_crypto::chance::OsRng, seed.as_mut());
        Self { seed }
    }

    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self {
            seed: Zeroizing::new(seed),
        }
    }

    fn derive(&self, info: &[u8]) -> Zeroizing<[u8; 32]> {
        let hk = Hkdf::<Sha256>::new(None, self.seed.as_ref());
        let mut out = Zeroizing::new([0u8; 32]);
        hk.expand(info, out.as_mut())
            .expect("32 bytes is a valid HKDF length");
        out
    }

    /// The 32-byte seed, for sealing a member recovery key to its
    /// identity's recovery key.
    pub(crate) fn seed(&self) -> &Zeroizing<[u8; 32]> {
        &self.seed
    }

    pub fn signing_key(&self) -> SigningKey {
        SigningKey::from_seed(&self.derive(b"moose.v1 recovery sign"))
    }

    pub fn seal_secret(&self) -> SealSecret {
        SealSecret::from(*self.derive(b"moose.v1 recovery seal"))
    }

    /// Signs what this key's holder says of the account it is for, and
    /// nothing else. Never published: only the holder can check it.
    fn account_key(&self) -> SigningKey {
        SigningKey::from_seed(&self.derive(b"moose.v1 recovery account"))
    }

    /// Says that this recovery key is that account's: this key's public
    /// half, the identity, the number, the home and the name, all but the
    /// last two of fixed length and those apart by a NUL, which neither
    /// holds, then the signature.
    pub fn say_account(&self, account: &RecoveryAccount) -> Vec<u8> {
        let mut said = self.signing_key().public().to_vec();
        said.extend_from_slice(account.identity.as_bytes());
        said.extend_from_slice(&account.number.to_be_bytes());
        said.extend_from_slice(account.home.as_str().as_bytes());
        said.push(0);
        said.extend_from_slice(account.name.as_bytes());
        let signed = self.account_key().sign(Purpose::RecoveryAccount, said);
        [signed.body, signed.signature].concat()
    }

    /// The account `said` is about, or none where another recovery key says
    /// it, as this one took its place. Fails where this key's holder never
    /// said it.
    pub fn read_account(&self, said: &[u8]) -> Result<Option<RecoveryAccount>, IdentityError> {
        let end = (said.len().checked_sub(64)).ok_or(IdentityError::Malformed)?;
        let (body, signature) = said.split_at(end);
        if body.len() < ACCOUNT_FIXED {
            return Err(IdentityError::Malformed);
        }
        let (fixed, place) = body.split_at(ACCOUNT_FIXED);
        if fixed[..32] != self.signing_key().public().as_bytes()[..] {
            return Ok(None);
        }
        let signed = Signed {
            body: body.to_vec(),
            signature: signature.to_vec(),
            second: Vec::new(),
        };
        (self.account_key().public()).verify(Purpose::RecoveryAccount, &signed)?;
        let place = std::str::from_utf8(place).map_err(|_| IdentityError::Malformed)?;
        let (home, name) = place.split_once('\0').ok_or(IdentityError::Malformed)?;
        Ok(Some(RecoveryAccount {
            home: Host::parse(home).map_err(|_| IdentityError::Malformed)?,
            name: name.to_owned(),
            identity: PublicKey::from_bytes(&fixed[32..64])?,
            number: u64::from_be_bytes(fixed[64..].try_into().expect("8 bytes")),
        }))
    }

    pub fn public(&self) -> RecoveryPublic {
        RecoveryPublic {
            sign_key: self.signing_key().public().to_vec(),
            seal_key: x25519_dalek::PublicKey::from(&self.seal_secret())
                .as_bytes()
                .to_vec(),
        }
    }

    /// The form shown to and typed by people: 32 bytes plus a 2-byte
    /// checksum in Crockford base32 (55 characters), in groups of 4 separated
    /// by `-`.
    pub fn to_display(&self) -> String {
        let mut bytes = self.seed.to_vec();
        bytes.extend_from_slice(&Sha256::digest(self.seed.as_ref())[..2]);
        let mut chars = String::new();
        let (mut buffer, mut bits) = (0u32, 0u32);
        for byte in bytes {
            buffer = (buffer << 8) | u32::from(byte);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                chars.push(RECOVERY_ALPHABET[((buffer >> bits) & 31) as usize] as char);
            }
        }
        if bits > 0 {
            chars.push(RECOVERY_ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
        }
        chars
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join("-")
    }

    /// Parses the displayed form. Case, spaces and dashes are ignored, and
    /// the letters I, L and O are read as 1, 1 and 0, as Crockford base32
    /// defines.
    pub fn parse(input: &str) -> Result<Self, IdentityError> {
        let mut values = Vec::with_capacity(55);
        for c in input.chars() {
            let c = match c.to_ascii_uppercase() {
                '-' | ' ' => continue,
                'I' | 'L' => '1',
                'O' => '0',
                other => other,
            };
            let value = RECOVERY_ALPHABET
                .iter()
                .position(|&a| a as char == c)
                .ok_or(IdentityError::BadRecoveryKey)?;
            values.push(value as u32);
        }
        if values.len() != 55 {
            return Err(IdentityError::BadRecoveryKey);
        }
        let mut bytes = Vec::with_capacity(34);
        let (mut buffer, mut bits) = (0u32, 0u32);
        for value in values {
            buffer = (buffer << 5) | value;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                bytes.push((buffer >> bits) as u8);
                buffer &= (1 << bits) - 1;
            }
        }
        if bytes.len() != 34 || buffer != 0 {
            return Err(IdentityError::BadRecoveryKey);
        }
        let seed: [u8; 32] = bytes[..32].try_into().unwrap();
        if Sha256::digest(seed)[..2] != bytes[32..] {
            return Err(IdentityError::BadRecoveryKey);
        }
        Ok(Self::from_seed(seed))
    }
}

/// A parsed recovery public key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub sign_key: PublicKey,
    pub seal_key: [u8; 32],
}

impl Recovery {
    pub(crate) fn parse(public: Option<&RecoveryPublic>) -> Result<Self, IdentityError> {
        let public = public.ok_or(IdentityError::Malformed)?;
        let seal_key: [u8; 32] = public
            .seal_key
            .as_slice()
            .try_into()
            .map_err(|_| IdentityError::Malformed)?;
        Ok(Self {
            sign_key: PublicKey::from_bytes(&public.sign_key)?,
            seal_key,
        })
    }
}

// ---------------------------------------------------------------------------
// Device certificates and identity documents

/// A device certificate whose signature has been checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub identity_key: PublicKey,
    pub device_key: PublicKey,
    pub issued_at: u64,
    pub label: String,
}

pub fn issue_device_certificate(
    identity: &SigningKey,
    device_key: PublicKey,
    label: &str,
    now: u64,
) -> Signed {
    certify(identity, device_key, label, now, DeviceStart::default())
}

/// What a certificate says to the account's own devices alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Details {
    /// The device's name, such as "Firefox on Linux".
    pub label: String,
    /// Unix seconds.
    pub issued_at: u64,
}

/// How exactly a certificate says to anyone when it was issued.
const DAY: u64 = 24 * 60 * 60;
/// The longest name kept in a certificate, in bytes; "Firefox on Windows"
/// has 18.
const MAX_LABEL: usize = 24;
/// [`Details`] before sealing: a time, a length and the padded name.
const DETAILS: usize = 8 + 1 + MAX_LABEL;

/// The key that seals [`Details`], from the account secret.
fn details_key(secret: &Secret) -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, secret.as_bytes())
        .expand(b"moose.v1 device-details", key.as_mut())
        .expect("32 bytes is a valid HKDF length");
    key
}

/// Bound into the details, so they stand for no other device.
fn details_of(device: &PublicKey) -> Vec<u8> {
    [b"moose.v1 device-details".as_slice(), device.as_bytes()].concat()
}

fn seal_details(secret: &Secret, device: &PublicKey, details: &Details) -> Vec<u8> {
    let mut end = details.label.len().min(MAX_LABEL);
    while !details.label.is_char_boundary(end) {
        end -= 1;
    }
    let mut plain = [0u8; DETAILS];
    plain[..8].copy_from_slice(&details.issued_at.to_le_bytes());
    plain[8] = end as u8;
    plain[9..9 + end].copy_from_slice(&details.label.as_bytes()[..end]);
    crate::account::seal(&details_key(secret), &details_of(device), &plain)
}

fn open_details(secrets: &Secrets, device: &PublicKey, sealed: &[u8]) -> Option<Details> {
    let plain = secrets.all().find_map(|secret| {
        crate::account::open(&details_key(secret), &details_of(device), sealed).ok()
    })?;
    let (time, rest) = plain.split_first_chunk::<8>()?;
    let (length, label) = rest.split_first()?;
    Some(Details {
        label: String::from_utf8(label.get(..usize::from(*length))?.to_vec()).ok()?,
        issued_at: u64::from_le_bytes(*time),
    })
}

/// A certificate for one of the account's own devices: `label` and the time
/// are only for the account's other devices ([`own_details`]), and anyone
/// else reads the day alone. With `saved_lists`, it says from which of the
/// account's saved lists the device started
/// ([`crate::account::VaultKey::seal_start`]).
pub fn issue_own_certificate(
    identity: &SigningKey,
    secrets: &Secrets,
    device_key: PublicKey,
    label: &str,
    now: u64,
    saved_lists: Option<Vec<u8>>,
) -> Signed {
    let details = Details {
        label: label.to_string(),
        issued_at: now,
    };
    let start = DeviceStart {
        saved_lists,
        details: Some(seal_details(secrets.newest(), &device_key, &details)),
    };
    certify(identity, device_key, "", now - now % DAY, start)
}

/// What the certificates of `document`'s devices say to the account's own
/// devices, which have `secrets`: nothing for one up to 0.13, which says it
/// to anyone, or one that can't be read.
pub fn own_details(
    secrets: &Secrets,
    document: &Signed,
) -> Result<Vec<(PublicKey, Details)>, IdentityError> {
    let verified = verify_document(document)?;
    let body: IdentityDocument = decode(&document.body)?;
    let devices = verified.devices.iter().zip(&body.devices);
    Ok(devices
        .filter_map(|(device, certificate)| {
            let sealed = DeviceStart::decode(certificate.body.as_slice())
                .ok()?
                .details?;
            let details = open_details(secrets, &device.device_key, &sealed)?;
            Some((device.device_key, details))
        })
        .collect())
}

/// `current`'s next version, where a certificate that names its device to
/// anyone, as those up to 0.13 do, is issued anew as
/// [`issue_own_certificate`] does; `None` where none does.
pub fn hide_details(
    identity: &SigningKey,
    secrets: &Secrets,
    current: &Signed,
) -> Result<Option<Signed>, IdentityError> {
    let verified = verify_document(current)?;
    if verified
        .devices
        .iter()
        .all(|device| device.label.is_empty())
    {
        return Ok(None);
    }
    next_document(identity, current, |content| {
        for certificate in &mut content.devices {
            let Ok(device) = verify_device_certificate(&identity.public(), certificate) else {
                continue;
            };
            if device.label.is_empty() {
                continue;
            }
            let start = DeviceStart::decode(certificate.body.as_slice()).unwrap_or_default();
            *certificate = issue_own_certificate(
                identity,
                secrets,
                device.device_key,
                &device.label,
                device.issued_at,
                start.saved_lists,
            );
        }
    })
    .map(Some)
}

fn certify(
    identity: &SigningKey,
    device_key: PublicKey,
    label: &str,
    now: u64,
    start: DeviceStart,
) -> Signed {
    let certificate = DeviceCertificate {
        identity_key: identity.public().to_vec(),
        device_key: device_key.to_vec(),
        issued_at: now,
        label: label.to_string(),
    };
    let mut body = certificate.encode_to_vec();
    body.extend(start.encode_to_vec());
    identity.sign(Purpose::DeviceCertificate, body)
}

/// What the certificates of `document`'s devices say, as sealed, of the
/// saved lists each started from; nothing for one that doesn't say, or in a
/// form that can't be read.
pub fn device_starts(document: &Signed) -> Result<Vec<(PublicKey, Vec<u8>)>, IdentityError> {
    let verified = verify_document(document)?;
    let body: IdentityDocument = decode(&document.body)?;
    let starts = verified.devices.iter().zip(&body.devices);
    Ok(starts
        .filter(|(device, _)| !verified.revoked.contains(&device.device_key))
        .filter_map(|(device, certificate)| {
            let start = DeviceStart::decode(certificate.body.as_slice()).ok()?;
            Some((device.device_key, start.saved_lists?))
        })
        .collect())
}

/// Verifies a device certificate against the identity key that must have
/// issued it.
pub fn verify_device_certificate(
    identity: &PublicKey,
    signed: &Signed,
) -> Result<Device, IdentityError> {
    let body = identity.verify(Purpose::DeviceCertificate, signed)?;
    let certificate: DeviceCertificate = decode(body)?;
    let identity_key = PublicKey::from_bytes(&certificate.identity_key)?;
    if identity_key != *identity {
        return Err(IdentityError::ForeignDevice);
    }
    Ok(Device {
        identity_key,
        device_key: PublicKey::from_bytes(&certificate.device_key)?,
        issued_at: certificate.issued_at,
        label: certificate.label,
    })
}

/// An identity document whose signature, devices and address have been
/// checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub identity_key: PublicKey,
    pub recovery: Recovery,
    pub address: Address,
    pub display_name: String,
    pub devices: Vec<Device>,
    pub revoked: BTreeSet<PublicKey>,
    pub version: u64,
    /// The address the version before named, where this version moves the
    /// account to `address`.
    pub moved_from: Option<Address>,
    /// SHA-256 of the signed body, to tell two documents of one version apart.
    pub digest: [u8; 32],
    /// The recovery-key changes the document carries, oldest first, as
    /// signed; unchecked until a [`KnownIdentity`] follows them.
    pub recovery_changes: Vec<Signed>,
}

impl Document {
    /// The certified, unrevoked device with this key.
    pub fn device(&self, device_key: &PublicKey) -> Result<&Device, IdentityError> {
        if self.revoked.contains(device_key) {
            return Err(IdentityError::UnknownDevice);
        }
        self.devices
            .iter()
            .find(|d| d.device_key == *device_key)
            .ok_or(IdentityError::UnknownDevice)
    }
}

/// Whether `document` says it is `identity`'s and lists `device` unrevoked.
/// No signature is looked at: for whoever refuses a document that doesn't
/// pass [`verify_document`] anyway.
pub fn says_it_lists(document: &Signed, identity: &PublicKey, device: &PublicKey) -> bool {
    let (identity, device) = (identity.as_bytes(), device.as_bytes());
    let Ok(said) = decode::<IdentityDocument>(&document.body) else {
        return false;
    };
    let certified = |d: &Signed| {
        decode::<DeviceCertificate>(&d.body)
            .is_ok_and(|c| c.device_key.as_slice() == device.as_slice())
    };
    said.identity_key.as_slice() == identity.as_slice()
        && said.devices.iter().any(certified)
        && !(said.revoked_devices.iter()).any(|d| d.as_slice() == device.as_slice())
}

/// What a document says, before it is signed.
#[derive(Clone, Debug)]
pub struct DocumentContent {
    pub recovery: RecoveryPublic,
    pub address: Address,
    pub display_name: String,
    pub devices: Vec<Signed>,
    pub revoked: Vec<PublicKey>,
    pub version: u64,
}

pub fn sign_document(identity: &SigningKey, content: &DocumentContent) -> Signed {
    sign_moved(identity, content, None)
}

/// [`sign_document`], marking the version as a move from `moved_from`.
fn sign_moved(
    identity: &SigningKey,
    content: &DocumentContent,
    moved_from: Option<&Address>,
) -> Signed {
    sign_full(identity, content, moved_from, Vec::new())
}

/// [`sign_moved`], carrying `recovery_changes`.
fn sign_full(
    identity: &SigningKey,
    content: &DocumentContent,
    moved_from: Option<&Address>,
    recovery_changes: Vec<Signed>,
) -> Signed {
    let document = IdentityDocument {
        identity_key: identity.public().to_vec(),
        recovery: Some(content.recovery.clone()),
        address: content.address.to_string(),
        devices: content.devices.clone(),
        revoked_devices: content.revoked.iter().map(PublicKey::to_vec).collect(),
        version: content.version,
        display_name: content.display_name.clone(),
        moved_from: moved_from.map(Address::to_string).unwrap_or_default(),
        recovery_changes,
    };
    identity.sign(Purpose::IdentityDocument, document.encode_to_vec())
}

/// The next version of `identity`'s document `current`, changed by
/// `change`: the same recovery key, address and certificates unless
/// `change` alters them; a change of address marks the version as a move
/// from the current one. Fails when `current` doesn't verify or isn't
/// `identity`'s, or when the result would be too large.
pub fn next_document(
    identity: &SigningKey,
    current: &Signed,
    change: impl FnOnce(&mut DocumentContent),
) -> Result<Signed, IdentityError> {
    next_carrying(identity, current, change, None)
}

/// The version after `newest` that takes back what it changed: the name of
/// the first of `documents`, the address `address`, and of the devices that
/// they or `newest` list, those in `stay`. The others are revoked, as is
/// every device that any of them revoked and `stay` doesn't name. The
/// recovery key stays as `newest` has it: only its holder changes it.
pub fn take_back(
    identity: &SigningKey,
    newest: &Signed,
    documents: &[Signed],
    stay: &[PublicKey],
    address: Address,
) -> Result<Signed, IdentityError> {
    let mut devices: Vec<(PublicKey, Signed)> = Vec::new();
    let mut revoked = Vec::new();
    let mut name = None;
    for signed in documents.iter().chain([newest]) {
        let document = verify_document(signed)?;
        if document.identity_key != identity.public() {
            return Err(IdentityError::NotCurrentIdentity);
        }
        name.get_or_insert(document.display_name);
        let body: IdentityDocument = decode(&signed.body)?;
        for (device, certificate) in document.devices.iter().zip(body.devices) {
            if !devices.iter().any(|(key, _)| *key == device.device_key) {
                devices.push((device.device_key, certificate));
            }
        }
        // The first document's last: past the most a document keeps, the
        // first of these are dropped.
        revoked.splice(0..0, document.revoked);
    }
    next_document(identity, newest, |content| {
        content.address = address;
        content.display_name = name.unwrap_or_default();
        content.devices.clear();
        content.revoked.clear();
        for (key, certificate) in devices {
            if stay.contains(&key) {
                content.devices.push(certificate);
            } else {
                revoked.push(key);
            }
        }
        for key in revoked.iter().filter(|k| !stay.contains(k)) {
            revoke_device(content, key);
        }
    })
}

/// [`next_document`], also carrying `recovery_change` after the changes
/// `current` carries, keeping the newest [`MAX_RECOVERY_CHANGES`].
fn next_carrying(
    identity: &SigningKey,
    current: &Signed,
    change: impl FnOnce(&mut DocumentContent),
    recovery_change: Option<Signed>,
) -> Result<Signed, IdentityError> {
    let document = verify_document(current)?;
    if document.identity_key != identity.public() {
        return Err(IdentityError::NotCurrentIdentity);
    }
    let body: IdentityDocument = decode(&current.body)?;
    let mut content = DocumentContent {
        recovery: body.recovery.unwrap_or_default(),
        address: document.address.clone(),
        display_name: document.display_name,
        devices: body.devices,
        // In the document's own order, oldest first.
        revoked: body
            .revoked_devices
            .iter()
            .map(|k| PublicKey::from_bytes(k))
            .collect::<Result<Vec<_>, _>>()?,
        version: version_after(document.version)?,
    };
    change(&mut content);
    make_room(&document.revoked, &mut content);
    let moved_from = (content.address != document.address).then_some(&document.address);
    let mut carried = document.recovery_changes;
    carried.extend(recovery_change);
    let excess = carried.len().saturating_sub(MAX_RECOVERY_CHANGES);
    carried.drain(..excess);
    let next = sign_full(identity, &content, moved_from, carried);
    verify_document(&next)?;
    Ok(next)
}

/// Whether a document's `version` is higher than changes made one after the
/// other lead: above the Unix time in milliseconds at `now` (Unix seconds),
/// 10 minutes allowed for clocks that differ. The bound is the same wherever
/// the identity is known, and since it rises there is always a next version.
/// Judged where a document is taken now: by a device, a server, or a log
/// for a new entry. A replay takes any.
pub fn version_leaps(version: u64, now: u64) -> bool {
    version > now.saturating_add(10 * 60).saturating_mul(1_000)
}

fn version_after(version: u64) -> Result<u64, IdentityError> {
    version.checked_add(1).ok_or(IdentityError::Malformed)
}

/// The most recovery-key changes a document carries; past it, the oldest
/// are dropped. Someone who pinned a recovery key more changes back than
/// this no longer follows the identity's documents.
pub const MAX_RECOVERY_CHANGES: usize = 8;

/// A new recovery key: the next version of `identity`'s document
/// `current`, naming `new_recovery`'s public key and carrying the
/// `RecoveryChange` that `recovery`, the key `current` names, signs for it.
/// Fails with [`IdentityError::NotRecoveryKey`] when `recovery` isn't the
/// one `current` names.
pub fn change_recovery(
    identity: &SigningKey,
    current: &Signed,
    recovery: &RecoveryKey,
    new_recovery: &RecoveryKey,
    now: u64,
) -> Result<Signed, IdentityError> {
    let document = verify_document(current)?;
    if document.recovery.sign_key != recovery.signing_key().public() {
        return Err(IdentityError::NotRecoveryKey);
    }
    let statement =
        sign_recovery_change(recovery, document.identity_key, new_recovery.public(), now);
    next_carrying(
        identity,
        current,
        |content| content.recovery = new_recovery.public(),
        Some(statement),
    )
}

/// Of two documents of one identity at one version, the one every device
/// keeps, whichever servers it reached: one that moves the account wins
/// over one that doesn't, and otherwise the one whose signed body has the
/// lower SHA-256. The other's device applies its
/// change again on top of it ([`merge_fork`]), so a fork at one version is
/// merged by the next and a move is never undone by it.
pub fn fork_winner<'a>(a: &'a Signed, b: &'a Signed) -> Result<&'a Signed, IdentityError> {
    let (da, db) = (verify_document(a)?, verify_document(b)?);
    if da.identity_key != db.identity_key || da.version != db.version {
        return Err(IdentityError::Malformed);
    }
    Ok(match (da.moved_from.is_some(), db.moved_from.is_some()) {
        (true, false) => a,
        (false, true) => b,
        _ if db.digest < da.digest => b,
        _ => a,
    })
}

/// The next version of `winner` carrying `loser`'s change: the keys
/// either revokes are revoked, and the devices `loser` lists that the
/// result doesn't revoke are listed; the address, name and recovery key
/// are `winner`'s.
pub fn merge_fork(
    identity: &SigningKey,
    winner: &Signed,
    loser: &Signed,
) -> Result<Signed, IdentityError> {
    let lost = verify_document(loser)?;
    // Before the list is shortened.
    let gone = &verify_document(winner)?.revoked | &lost.revoked;
    let body: IdentityDocument = decode(&loser.body)?;
    next_document(identity, winner, |content| {
        for key in &lost.revoked {
            revoke_device(content, key);
        }
        let key_of = |certificate: &Signed| {
            DeviceCertificate::decode(certificate.body.as_slice())
                .ok()
                .and_then(|d| PublicKey::from_bytes(&d.device_key).ok())
        };
        for certificate in &body.devices {
            let Some(key) = key_of(certificate) else {
                continue;
            };
            let listed = content.devices.iter().any(|c| key_of(c) == Some(key));
            if !listed && !gone.contains(&key) {
                add_device(content, certificate);
            }
        }
    })
}

/// Lists the device `certificate` certifies, unless the document already
/// does.
pub fn add_device(content: &mut DocumentContent, certificate: &Signed) {
    if !content.devices.contains(certificate) {
        content.devices.push(certificate.clone());
    }
}

/// The most revoked keys a document keeps; past it, the oldest are
/// dropped. A dropped key's device is still refused, since no certificate
/// lists it: the list only keeps an older document's certificate from
/// bringing it back where that document is merged.
pub const MAX_REVOKED: usize = 100;
/// The most of them a version that removes no device keeps, the newest:
/// room for each of the devices a document can list (about 20).
pub const REVOKED_KEPT: usize = 75;

/// Moves the device `device_key` from the document's devices to its
/// revoked keys, dropping the oldest revoked keys past [`MAX_REVOKED`].
pub fn revoke_device(content: &mut DocumentContent, device_key: &PublicKey) {
    content.devices.retain(|c| {
        DeviceCertificate::decode(c.body.as_slice())
            .map_or(true, |d| d.device_key != device_key.to_vec())
    });
    if !content.revoked.contains(device_key) {
        content.revoked.push(*device_key);
    }
    let excess = content.revoked.len().saturating_sub(MAX_REVOKED);
    content.revoked.drain(..excess);
}

/// Shortens the list of revoked keys in `content` unless it names one that
/// the version before, which had `revoked`, didn't.
fn make_room(revoked: &BTreeSet<PublicKey>, content: &mut DocumentContent) {
    if content.revoked.iter().all(|key| revoked.contains(key)) {
        let excess = content.revoked.len().saturating_sub(REVOKED_KEPT);
        content.revoked.drain(..excess);
    }
}

/// The largest identity document body: about 20 devices, 100 revoked keys
/// and 8 recovery-key changes (with short device labels). Small enough
/// that a community entry carrying one (a Join, an UpdateIdentity) stays
/// under the 16 KiB entry limit.
pub const MAX_DOCUMENT_BYTES: usize = 8 * 1024;

/// Verifies a document is self-consistent: signed by the identity key it
/// names, with every device certified by that key. It does not decide
/// whether the document may replace one already held; see [`KnownIdentity`].
pub fn verify_document(signed: &Signed) -> Result<Document, IdentityError> {
    if signed.body.len() > MAX_DOCUMENT_BYTES {
        return Err(IdentityError::TooLarge);
    }
    // The key is inside the body; parse it, then check the signature with it.
    let unverified: IdentityDocument = decode(&signed.body)?;
    let identity_key = PublicKey::from_bytes(&unverified.identity_key)?;
    identity_key.verify(Purpose::IdentityDocument, signed)?;
    let address = Address::parse(&unverified.address).map_err(|_| IdentityError::BadAddress)?;
    let moved_from = match unverified.moved_from.as_str() {
        "" => None,
        from => match Address::parse(from) {
            Ok(from) if from != address => Some(from),
            _ => return Err(IdentityError::BadAddress),
        },
    };
    let devices = unverified
        .devices
        .iter()
        .map(|d| verify_device_certificate(&identity_key, d))
        .collect::<Result<Vec<_>, _>>()?;
    let revoked = unverified
        .revoked_devices
        .iter()
        .map(|k| PublicKey::from_bytes(k))
        .collect::<Result<BTreeSet<_>, _>>()?;
    Ok(Document {
        identity_key,
        recovery: Recovery::parse(unverified.recovery.as_ref())?,
        address,
        display_name: unverified.display_name,
        devices,
        revoked,
        version: unverified.version,
        moved_from,
        digest: Sha256::digest(&signed.body).into(),
        recovery_changes: unverified.recovery_changes,
    })
}

// ---------------------------------------------------------------------------
// Recovery statements

/// A key change: `recovery` moves the identity whose document is
/// `current` to `new_identity`, whose first document keeps the address,
/// display name and recovery key, lists only the device `certificate`
/// (issued by `new_identity`) and revokes every device `current` listed.
/// Returns the signed `RotationStatement` and that document. Fails with
/// [`IdentityError::NotRecoveryKey`] when `recovery` isn't the one
/// `current` names.
pub fn rotate_identity(
    recovery: &RecoveryKey,
    current: &Signed,
    new_identity: &SigningKey,
    certificate: &Signed,
    now: u64,
) -> Result<(Signed, Signed), IdentityError> {
    let document = verify_document(current)?;
    if document.recovery.sign_key != recovery.signing_key().public() {
        return Err(IdentityError::NotRecoveryKey);
    }
    let body: IdentityDocument = decode(&current.body)?;
    let mut content = DocumentContent {
        recovery: recovery.public(),
        address: document.address,
        display_name: document.display_name,
        devices: Vec::new(),
        revoked: body
            .revoked_devices
            .iter()
            .map(|k| PublicKey::from_bytes(k))
            .collect::<Result<Vec<_>, _>>()?,
        // The new key has no earlier document it must stand above.
        version: match document.version.saturating_add(1) {
            next if version_leaps(next, now) => 1,
            next => next,
        },
    };
    for device in &document.devices {
        revoke_device(&mut content, &device.device_key);
    }
    add_device(&mut content, certificate);
    // Carried on, so whoever still pins an earlier recovery key follows
    // them before checking the rotation, which the current one signs.
    let next = sign_full(new_identity, &content, None, document.recovery_changes);
    verify_document(&next)?;
    let statement = sign_rotation(recovery, document.identity_key, new_identity.public(), now);
    Ok((statement, next))
}

/// Whether `statement`, signed by the recovery key `document` pins (or
/// the one its recovery-key changes lead to), moves `document`'s identity
/// key away: the key change a device of that key
/// missed, read from its home.
///
/// `newer`, a later document of the identity (the one its home serves),
/// carries any recovery-key changes made since `document`: the statement
/// is checked against the key they lead to, so a device that missed a
/// recovery-key change still sees a key change signed by the new one.
pub fn rotated_away(document: &Signed, statement: &Signed, newer: Option<&Signed>) -> bool {
    let Ok(mut known) = KnownIdentity::first_seen(document) else {
        return false;
    };
    if let Some(newer) = newer.and_then(|n| verify_document(n).ok()) {
        known.follow_recovery_changes(&newer);
    }
    let own = known.current_key();
    // A statement by a replaced recovery key disputes the identity here.
    matches!(known.offer_rotation(statement), Ok(Change::Rotated { old, .. }) if old == own)
}

pub fn sign_rotation(recovery: &RecoveryKey, old: PublicKey, new: PublicKey, now: u64) -> Signed {
    let statement = RotationStatement {
        old_identity_key: old.to_vec(),
        new_identity_key: new.to_vec(),
        issued_at: now,
    };
    recovery
        .signing_key()
        .sign(Purpose::RotationStatement, statement.encode_to_vec())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rotation {
    pub old_identity_key: PublicKey,
    pub new_identity_key: PublicKey,
    pub issued_at: u64,
}

pub fn verify_rotation(recovery: &Recovery, signed: &Signed) -> Result<Rotation, IdentityError> {
    let body = recovery
        .sign_key
        .verify(Purpose::RotationStatement, signed)
        .map_err(|_| IdentityError::NotRecoveryKey)?;
    let statement: RotationStatement = decode(body)?;
    Ok(Rotation {
        old_identity_key: PublicKey::from_bytes(&statement.old_identity_key)?,
        new_identity_key: PublicKey::from_bytes(&statement.new_identity_key)?,
        issued_at: statement.issued_at,
    })
}

pub fn sign_recovery_change(
    current: &RecoveryKey,
    identity_key: PublicKey,
    new_recovery: RecoveryPublic,
    now: u64,
) -> Signed {
    let change = RecoveryChange {
        identity_key: identity_key.to_vec(),
        new_recovery: Some(new_recovery),
        issued_at: now,
    };
    current
        .signing_key()
        .sign(Purpose::RecoveryChange, change.encode_to_vec())
}

// ---------------------------------------------------------------------------
// Tracking another user's identity

/// What a client knows about one user's identity, and the rules for
/// changing it.
///
/// * The recovery key is pinned on first sight.
/// * A document may replace the held one only if it is signed by the
///   current identity key, names the pinned recovery key and has a higher
///   version.
/// * Only the pinned recovery key can rotate the identity key or replace
///   itself. A rotation applies on its own, so a client that missed several
///   rotations can follow them in order; the held document stays the last
///   one known until one signed by the new key arrives.
/// * Anything signed by a recovery key that has already been replaced, and
///   that does not repeat what that key already signed, disputes the
///   identity, as does a second, different rotation away from one key.
///   Both can only happen when two parties hold one recovery key.
#[derive(Clone, Debug)]
pub struct KnownIdentity {
    document: Document,
    current_key: PublicKey,
    recovery: Recovery,
    /// Every rotation applied, oldest first, with the recovery key that
    /// signed it.
    rotated: Vec<(Rotation, Recovery)>,
    /// Every replaced recovery key, with the key that replaced it.
    replaced_recoveries: Vec<(Recovery, Recovery)>,
    disputed: bool,
}

/// The outcome of offering new information to a [`KnownIdentity`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Nothing new.
    Unchanged,
    /// A newer document replaced the held one.
    Updated,
    /// The identity key moved. Documents are accepted again once one signed
    /// by the new key arrives.
    Rotated {
        old: PublicKey,
        new: PublicKey,
    },
    RecoveryChanged,
    /// Two statements signed by one recovery key conflict; the identity is
    /// now disputed.
    Disputed,
}

impl KnownIdentity {
    /// Starts tracking from a first-seen document, pinning its recovery key.
    pub fn first_seen(signed: &Signed) -> Result<Self, IdentityError> {
        let document = verify_document(signed)?;
        Ok(Self {
            current_key: document.identity_key,
            recovery: document.recovery,
            document,
            rotated: Vec::new(),
            replaced_recoveries: Vec::new(),
            disputed: false,
        })
    }

    pub fn current_key(&self) -> PublicKey {
        self.current_key
    }

    /// The newest document known. After a rotation it may still be signed
    /// by an earlier key until a document from the new key arrives; see
    /// [`KnownIdentity::document_is_current`].
    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn document_is_current(&self) -> bool {
        self.document.identity_key == self.current_key
    }

    pub fn recovery(&self) -> Recovery {
        self.recovery
    }

    pub fn is_disputed(&self) -> bool {
        self.disputed
    }

    /// Every key this identity has ever used, oldest first.
    pub fn key_history(&self) -> Vec<PublicKey> {
        let mut keys: Vec<_> = self
            .rotated
            .iter()
            .map(|(r, _)| r.old_identity_key)
            .collect();
        keys.push(self.current_key);
        keys
    }

    /// Whether what is known here follows from `document`, a verified
    /// document of one of this identity's keys held apart from it: the
    /// recovery key it names, or one the changes known here lead to from
    /// it, signed the rotation away from its key, or is the one pinned now
    /// if its key is still in use. What was pinned on first sight may be a
    /// recovery key that only the identity key vouched for.
    pub fn follows_from(&self, document: &Document) -> bool {
        let named = self
            .rotated
            .iter()
            .find(|(r, _)| r.old_identity_key == document.identity_key)
            .map_or(self.recovery, |(_, signer)| *signer);
        let mut recovery = document.recovery;
        for (old, new) in &self.replaced_recoveries {
            if recovery == named {
                break;
            }
            if recovery == *old {
                recovery = *new;
            }
        }
        recovery == named
    }

    fn dispute(&mut self) -> Result<Change, IdentityError> {
        self.disputed = true;
        Ok(Change::Disputed)
    }

    pub fn offer_document(&mut self, signed: &Signed) -> Result<Change, IdentityError> {
        if self.disputed {
            return Err(IdentityError::Disputed);
        }
        let document = verify_document(signed)?;
        if document.identity_key != self.current_key {
            return Err(IdentityError::NotCurrentIdentity);
        }
        if document.recovery != self.recovery {
            let mut followed = self.clone();
            followed.follow_recovery_changes(&document);
            if followed.disputed {
                *self = followed;
                return Err(IdentityError::Disputed);
            }
            if followed.recovery != document.recovery {
                return Err(IdentityError::RecoveryMismatch);
            }
            *self = followed;
        }
        if !self.document_is_current() {
            self.document = document;
            return Ok(Change::Updated);
        }
        match document.version.cmp(&self.document.version) {
            std::cmp::Ordering::Less => Err(IdentityError::StaleVersion),
            std::cmp::Ordering::Equal if document.digest == self.document.digest => {
                Ok(Change::Unchanged)
            }
            std::cmp::Ordering::Equal => Err(IdentityError::VersionConflict),
            std::cmp::Ordering::Greater => {
                self.document = document;
                Ok(Change::Updated)
            }
        }
    }

    /// Applies, in order, the recovery-key changes `document` carries that
    /// the pinned recovery key (and then each key it changed to) signed;
    /// the others, already applied or from before the pinned key, change
    /// nothing. One that conflicts with a change already applied disputes
    /// the identity.
    pub fn follow_recovery_changes(&mut self, document: &Document) {
        for change in &document.recovery_changes {
            if self.disputed {
                return;
            }
            // Each is checked against the key pinned at that point; one
            // that isn't the next change is skipped, not an error.
            let _ = self.offer_recovery_change(change);
        }
    }

    /// Applies a rotation statement signed by the pinned recovery key.
    pub fn offer_rotation(&mut self, statement: &Signed) -> Result<Change, IdentityError> {
        let rotation = match verify_rotation(&self.recovery, statement) {
            Ok(rotation) => rotation,
            Err(IdentityError::NotRecoveryKey) => {
                // Signed by a recovery key this identity has moved away
                // from: two parties hold that key.
                if self
                    .replaced_recoveries
                    .iter()
                    .any(|(old, _)| verify_rotation(old, statement).is_ok())
                {
                    let rotation = self
                        .replaced_recoveries
                        .iter()
                        .find_map(|(old, _)| verify_rotation(old, statement).ok())
                        .expect("checked above");
                    if self.rotated.iter().any(|(r, _)| *r == rotation) {
                        return Ok(Change::Unchanged);
                    }
                    return self.dispute();
                }
                return Err(IdentityError::NotRecoveryKey);
            }
            Err(other) => return Err(other),
        };
        if let Some((earlier, _)) = self
            .rotated
            .iter()
            .find(|(r, _)| r.old_identity_key == rotation.old_identity_key)
        {
            if earlier.new_identity_key == rotation.new_identity_key {
                return Ok(Change::Unchanged);
            }
            return self.dispute();
        }
        if self.disputed {
            return Err(IdentityError::Disputed);
        }
        if rotation.old_identity_key != self.current_key {
            return Err(IdentityError::UnknownOldKey);
        }
        self.rotated.push((rotation, self.recovery));
        self.current_key = rotation.new_identity_key;
        Ok(Change::Rotated {
            old: rotation.old_identity_key,
            new: rotation.new_identity_key,
        })
    }

    /// Applies a recovery-key change signed by the pinned recovery key.
    /// Documents after it must name the new recovery key.
    pub fn offer_recovery_change(&mut self, signed: &Signed) -> Result<Change, IdentityError> {
        let parse = |recovery: &Recovery| -> Result<(PublicKey, Recovery), IdentityError> {
            let body = recovery
                .sign_key
                .verify(Purpose::RecoveryChange, signed)
                .map_err(|_| IdentityError::NotRecoveryKey)?;
            let change: RecoveryChange = decode(body)?;
            Ok((
                PublicKey::from_bytes(&change.identity_key)?,
                Recovery::parse(change.new_recovery.as_ref())?,
            ))
        };
        let (identity_key, new_recovery) = match parse(&self.recovery) {
            Ok(parsed) => parsed,
            Err(IdentityError::NotRecoveryKey) => {
                for (old, successor) in self.replaced_recoveries.clone() {
                    if let Ok((_, named)) = parse(&old) {
                        return if named == successor {
                            Ok(Change::Unchanged)
                        } else {
                            self.dispute()
                        };
                    }
                }
                return Err(IdentityError::NotRecoveryKey);
            }
            Err(other) => return Err(other),
        };
        if self.disputed {
            return Err(IdentityError::Disputed);
        }
        if identity_key != self.current_key {
            return Err(IdentityError::UnknownOldKey);
        }
        if new_recovery == self.recovery {
            return Ok(Change::Unchanged);
        }
        self.replaced_recoveries.push((self.recovery, new_recovery));
        self.recovery = new_recovery;
        Ok(Change::RecoveryChanged)
    }
}

#[cfg(test)]
mod tests;
