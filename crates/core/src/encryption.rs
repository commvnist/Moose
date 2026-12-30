//! Shared MLS frame and package inspection, and readers and assignments derived from the log.

use std::collections::{BTreeMap, BTreeSet};

use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed};
use openmls::prelude::tls_codec::{Deserialize as _, Serialize as _};
use openmls::prelude::*;
use openmls::treesync::errors::LifetimeError;
use openmls_libcrux_crypto::Provider;
use openmls_traits::signatures::{Signer, SignerError};
use openmls_traits::types::SignatureScheme;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::community::{Community, Effect, Hash, Id, Subject};
use crate::identity::verify_device_certificate;
use crate::keys::{PublicKey, Purpose, SigningKey};
use crate::permissions::{Overwrite, Permissions};
use crate::sealed_box;

pub const CIPHERSUITE: Ciphersuite = Ciphersuite::MLS_256_XWING_CHACHA20POLY1305_SHA256_Ed25519;

/// The length of an HPKE public key in [`CIPHERSUITE`]: X-Wing's, an
/// ML-KEM-768 key (1184 bytes) and an X25519 key (32). libcrux-kem 0.0.9
/// panics encapsulating to a shorter one (RUSTSEC-2026-0331), so every key
/// this device may encapsulate to (a key package's init and leaf keys,
/// every node of a tree it takes from a welcome or a commit) must have
/// exactly this length where it enters.
pub const HPKE_PUBLIC_KEY_BYTES: usize = 1216;

/// The length an MLS variable-length size prefix (RFC 9420, section
/// 2.1.2) at the start of `bytes` gives: a leaf node's encoding starts
/// with its encryption key's.
#[doc(hidden)]
pub fn encoded_key_len(bytes: &[u8]) -> Option<usize> {
    let first = *bytes.first()?;
    let len = match first >> 6 {
        0 => u32::from(first & 0x3f),
        1 => u32::from(u16::from_be_bytes([first & 0x3f, *bytes.get(1)?])),
        2 => u32::from_be_bytes([first & 0x3f, *bytes.get(1)?, *bytes.get(2)?, *bytes.get(3)?]),
        _ => return None,
    };
    usize::try_from(len).ok()
}
/// The group context extension holding the log head (private-use range).
#[doc(hidden)]
pub const HEAD_EXTENSION: u16 = 0xF0C0;
const KEY_MARK_LABEL: &[u8] = b"moose.v1 key-mark";
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EncryptionError {
    #[error("malformed MLS or envelope data")]
    Malformed,
    #[error("the device certificate does not belong to this device key")]
    BadCredential,
    #[error("a device in the group is not entitled by the log at the commit's head")]
    NotEntitled,
    #[error("the commit names no log head, or one this device has not replayed")]
    UnknownHead,
    #[error("the message was sealed at epoch {0}, before the group's current one")]
    StaleEpoch(u64),
    #[error(
        "the group has not yet been committed at the newest log entry that changes who can view it"
    )]
    BehindLog,
    #[error("no key for epoch {0}")]
    NoEpochKey(u64),
    #[error("the group does not carry channel {0} now")]
    NotCarried(u64),
    #[error("the message does not open or its signature does not verify")]
    BadMessage,
    #[error("the message seals to more than 64 KiB")]
    TooLarge,
    #[error("this device holds no epoch key the keyring request asks for")]
    NothingToShare,
    #[error("this device's part of the welcome lacks keys that the group's tree gives it")]
    KeysWithheld,
    #[error("the welcome is for no key package this device holds")]
    NotWelcomed,
    #[error("a device's key package isn't valid before {0} (Unix seconds)")]
    NotValidYet(u64),
    #[error("a device's key package ran out at {0} (Unix seconds)")]
    RanOut(u64),
    #[error("MLS: {0}")]
    Mls(String),
}

#[doc(hidden)]
pub fn mls<E: std::fmt::Display>(e: E) -> EncryptionError {
    EncryptionError::Mls(e.to_string())
}

/// What is wrong with a key package's dates, by this device's clock.
#[doc(hidden)]
pub fn dated(e: &LifetimeError) -> EncryptionError {
    match e {
        LifetimeError::NotValidYet { not_before, .. } => EncryptionError::NotValidYet(*not_before),
        LifetimeError::Expired { not_after, .. } => EncryptionError::RanOut(*not_after),
        e => mls(e),
    }
}

/// A log position: the sequence and hash of an accepted entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub sequence: u64,
    pub hash: Hash,
}

impl Head {
    pub fn of(community: &Community) -> Self {
        Self {
            sequence: community.head_sequence,
            hash: community.head_hash,
        }
    }

    #[doc(hidden)]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.sequence.to_be_bytes().to_vec();
        out.extend_from_slice(&self.hash);
        out
    }

    #[doc(hidden)]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (sequence, hash) = bytes.split_at_checked(8)?;
        Some(Self {
            sequence: u64::from_be_bytes(sequence.try_into().ok()?),
            hash: hash.try_into().ok()?,
        })
    }
}

/// The devices entitled to a group at one log head, each with its
/// identity, and which identities may also read history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Readers {
    pub head: Head,
    pub devices: BTreeMap<PublicKey, PublicKey>,
    pub history: BTreeSet<PublicKey>,
}

/// How many devices of one person [`Readers::counted`] counts.
const COUNTED_OF_ONE: usize = 2;

impl Readers {
    /// How large the group counts as where a small one is treated otherwise:
    /// its devices, but no more than two of one person. Else a member could
    /// make any group count as large, by listing devices nobody has.
    pub fn counted(&self) -> usize {
        let mut of_each = BTreeMap::<&PublicKey, usize>::new();
        for who in self.devices.values() {
            *of_each.entry(who).or_default() += 1;
        }
        of_each.values().map(|n| (*n).min(COUNTED_OF_ONE)).sum()
    }

    /// Whether these readers differ from `earlier` in the devices entitled
    /// or the identities allowed history: whether the entries between the
    /// two heads change who can view the channel. A client replaying its
    /// log keeps, per channel, the sequence of the newest entry for which
    /// this holds; that is the `newest` that [`Group::open_live`] and
    /// [`Device::answer_keyring`] take.
    pub fn changed_since(&self, earlier: &Readers) -> bool {
        self.devices != earlier.devices || self.history != earlier.history
    }

    /// The devices of the members who may view `channel`, as `community`
    /// replays at its head. `documents` gives each identity's current
    /// unrevoked device keys (from the newest identity document this
    /// device holds); identities it does not know contribute the devices
    /// of the document they joined with.
    pub fn of_channel(
        community: &Community,
        channel: Id,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Self {
        Self::of_channel_noting(
            community,
            channel,
            documents,
            &mut OpenPermissions::default(),
            |_, _| {},
        )
    }

    /// [`Readers::of_channel`], telling `note` each member's access, with
    /// members' permissions in channels no overwrite touches kept in `open`
    /// across calls on the same state.
    fn of_channel_noting(
        community: &Community,
        channel: Id,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
        open: &mut OpenPermissions,
        mut note: impl FnMut(PublicKey, Access),
    ) -> Self {
        let untouched = community
            .channels
            .get(&channel)
            .is_some_and(|c| community.overwrites_of(c).is_empty());
        let mut devices = Vec::new();
        let mut history = Vec::new();
        for &identity in community.members.keys() {
            let permissions = if untouched && community.same_in_untouched_channels(&identity) {
                *open
                    .0
                    .entry(identity)
                    .or_insert_with(|| community.channel_permissions(&identity, channel, 0))
            } else {
                community.channel_permissions(&identity, channel, 0)
            };
            let access = match member_devices(community, identity, documents) {
                Some(keys) if permissions.contains(Permissions::VIEW_CHANNEL) => {
                    devices.extend(keys.into_iter().map(|device| (device, identity)));
                    let history_too = permissions.contains(Permissions::READ_MESSAGE_HISTORY);
                    if history_too {
                        history.push(identity);
                    }
                    Access {
                        views: true,
                        history: history_too,
                    }
                }
                _ => Access::default(),
            };
            note(identity, access);
        }
        // Built in bulk, unless two members list one device.
        let listed = devices.len();
        let mut owners: BTreeMap<_, _> = devices.iter().copied().collect();
        if owners.len() < listed {
            owners.clear();
            for (device, identity) in devices {
                place(&mut owners, community, device, identity);
            }
        }
        Self {
            head: Head::of(community),
            devices: owners,
            history: history.into_iter().collect(),
        }
    }

    /// The devices of the members who may join `channel`'s call at `now`
    /// (View Channel and Connect), as `community` replays at its head:
    /// who may have a frame key in it. `documents` is as for
    /// [`Readers::of_channel`]; history is never shared in a call.
    pub fn of_call(
        community: &Community,
        channel: Id,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
        now: u64,
    ) -> Self {
        let mut readers = Self {
            head: Head::of(community),
            devices: BTreeMap::new(),
            history: BTreeSet::new(),
        };
        let needed = Permissions::VIEW_CHANNEL | Permissions::CONNECT;
        for identity in community.members.keys() {
            if community
                .channel_permissions(identity, channel, now)
                .contains(needed)
            {
                readers.add_member(community, channel, *identity, documents);
            }
        }
        readers.history.clear();
        readers
    }

    /// Adds one identity's devices, and its history right, if it may view
    /// the channel.
    /// Returns whether it may view the channel and read its history.
    fn add_member(
        &mut self,
        community: &Community,
        channel: Id,
        identity: PublicKey,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Access {
        match member_part(community, channel, identity, documents) {
            Some((keys, history)) => {
                for device in keys {
                    place(&mut self.devices, community, device, identity);
                }
                if history {
                    self.history.insert(identity);
                }
                Access {
                    views: true,
                    history,
                }
            }
            None => Access::default(),
        }
    }
}

/// Puts `device` among a channel's readers as `identity`'s, unless it is
/// there as that of someone who listed it before.
fn place(
    devices: &mut BTreeMap<PublicKey, PublicKey>,
    community: &Community,
    device: PublicKey,
    identity: PublicKey,
) {
    let owner = devices.entry(device).or_insert(identity);
    if community.lists_before(device, identity, *owner) {
        *owner = identity;
    }
}

/// Members' permissions in a channel no overwrite touches, which are the
/// same in every such channel of one state.
#[derive(Default)]
struct OpenPermissions(BTreeMap<PublicKey, Permissions>);

/// One identity's devices in `channel`'s readers and whether it may read
/// history, or None if it may not view the channel.
fn member_part(
    community: &Community,
    channel: Id,
    identity: PublicKey,
    documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
) -> Option<(Vec<PublicKey>, bool)> {
    let permissions = community.channel_permissions(&identity, channel, 0);
    if !permissions.contains(Permissions::VIEW_CHANNEL) {
        return None;
    }
    let keys = member_devices(community, identity, documents)?;
    Some((
        keys,
        permissions.contains(Permissions::READ_MESSAGE_HISTORY),
    ))
}

/// A member's devices: `documents`' keys for it, else those of the
/// document the log holds; None for an identity that isn't a member.
fn member_devices(
    community: &Community,
    identity: PublicKey,
    documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
) -> Option<Vec<PublicKey>> {
    let member = community.members.get(&identity)?;
    Some(documents(&identity).unwrap_or_else(|| {
        let document = member.identity.document();
        document
            .devices
            .iter()
            .filter(|d| !document.revoked.contains(&d.device_key))
            .map(|d| d.device_key)
            .collect()
    }))
}

/// The device key as OpenMLS's signer. It signs nothing but what MLS does, so
/// that no other crate gets a key to sign arbitrary bytes by way of it.
#[doc(hidden)]
pub struct DeviceSigner<'a>(pub &'a SigningKey);

impl Signer for DeviceSigner<'_> {
    fn sign(&self, payload: &[u8]) -> Result<Vec<u8>, SignerError> {
        // MLS signs a SignContent: first the label, its length in one byte
        // below 64, itself beginning "MLS 1.0 " ([`SigningKey::sign_raw`]).
        let labelled = matches!(payload.split_first(),
            Some((&length, rest)) if length < 64 && rest.starts_with(b"MLS 1.0 "));
        if !labelled {
            return Err(SignerError::SigningError);
        }
        Ok(self.0.sign_raw(payload).to_vec())
    }

    fn signature_scheme(&self) -> SignatureScheme {
        SignatureScheme::ED25519
    }
}

/// Device certificates already verified, by the SHA-256 of their bytes,
/// so checking a group of thousands of leaves verifies each certificate
/// once per device rather than once per commit.
#[derive(Default)]
#[doc(hidden)]
pub struct Verified(
    std::cell::RefCell<std::collections::HashMap<[u8; 32], (PublicKey, PublicKey)>>,
);

/// The most certificates a group's [`Verified`] keeps; past this, one a
/// message brings has it start again. A member can sign any number of
/// device certificates for its own identity.
const MAX_VERIFIED: usize = 4096;

impl Verified {
    #[cfg(feature = "spoiling")]
    pub fn cached_certificates(&self) -> usize {
        self.0.borrow().len()
    }

    /// Who a message's device certificate belongs to, verified once per
    /// distinct certificate: [`certificate_owner`] depends on nothing but
    /// the certificate's fields, so the same encoding always gives the same
    /// answer. Only certificates that verify are kept.
    fn sender(&self, certificate: &Signed) -> Result<(PublicKey, PublicKey), EncryptionError> {
        let digest: [u8; 32] = Sha256::digest(certificate.encode_to_vec()).into();
        if let Some(owner) = self.0.borrow().get(&digest).copied() {
            return Ok(owner);
        }
        let owner = certificate_owner(certificate)?;
        let mut known = self.0.borrow_mut();
        if known.len() >= MAX_VERIFIED {
            known.clear();
        }
        known.insert(digest, owner);
        Ok(owner)
    }

    /// Who a leaf belongs to: its credential is a device certificate for
    /// the leaf's signature key.
    #[doc(hidden)]
    pub fn leaf_owner(
        &self,
        credential: &Credential,
        signature_key: &[u8],
    ) -> Result<(PublicKey, PublicKey), EncryptionError> {
        let basic = BasicCredential::try_from(credential.clone())
            .map_err(|_| EncryptionError::BadCredential)?;
        let digest: [u8; 32] = Sha256::digest(basic.identity()).into();
        let known = self.0.borrow().get(&digest).copied();
        let (identity, device) = match known {
            Some(owner) => owner,
            None => {
                let certificate =
                    Signed::decode(basic.identity()).map_err(|_| EncryptionError::BadCredential)?;
                let owner = certificate_owner(&certificate)?;
                let mut known = self.0.borrow_mut();
                // Not begun again here: a group with more leaves than fit
                // would find none of them the next time.
                if known.len() < MAX_VERIFIED {
                    known.insert(digest, owner);
                }
                owner
            }
        };
        if device.as_bytes().as_slice() != signature_key {
            return Err(EncryptionError::BadCredential);
        }
        Ok((identity, device))
    }
}

/// The identity and device a device certificate names, once its signature
/// verifies against the identity key inside it.
#[doc(hidden)]
pub fn certificate_owner(certificate: &Signed) -> Result<(PublicKey, PublicKey), EncryptionError> {
    let body = pb::DeviceCertificate::decode(certificate.body.as_slice())
        .map_err(|_| EncryptionError::BadCredential)?;
    let identity =
        PublicKey::from_bytes(&body.identity_key).map_err(|_| EncryptionError::BadCredential)?;
    let device = verify_device_certificate(&identity, certificate)
        .map_err(|_| EncryptionError::BadCredential)?;
    Ok((identity, device.device_key))
}

/// The group id and epoch a commit's framing names, read without any key:
/// what a server ordering commits can check. `None` unless the bytes are
/// one MLS commit message.
pub fn commit_frame(bytes: &[u8]) -> Option<(Vec<u8>, u64)> {
    let message = MlsMessageIn::tls_deserialize_exact(bytes).ok()?;
    let protocol = message.try_into_protocol_message().ok()?;
    if protocol.content_type() != ContentType::Commit {
        return None;
    }
    Some((
        protocol.group_id().as_slice().to_vec(),
        protocol.epoch().as_u64(),
    ))
}

/// The MLS group id of the channel's group that starts at channel epoch
/// `start`: the channel id and `start`, 8 bytes each, big-endian. A
/// channel's epochs count on from one group to the next that replaces
/// it, so a group starting at `start` is at channel epoch `start + n` at
/// its MLS epoch `n`.
pub fn group_id(channel: Id, start: u64) -> [u8; 16] {
    let mut id = [0u8; 16];
    id[..8].copy_from_slice(&channel.to_be_bytes());
    id[8..].copy_from_slice(&start.to_be_bytes());
    id
}

/// The channel and start epoch a group id names; `None` unless it is one
/// [`group_id`] makes.
pub fn parse_group_id(id: &[u8]) -> Option<(Id, u64)> {
    let id: [u8; 16] = id.try_into().ok()?;
    let (channel, start) = id.split_at(8);
    Some((
        u64::from_be_bytes(channel.try_into().ok()?),
        u64::from_be_bytes(start.try_into().ok()?),
    ))
}

#[doc(hidden)]
pub fn verify_key_package(
    provider: &Provider,
    bytes: &[u8],
) -> Result<KeyPackage, EncryptionError> {
    let message =
        MlsMessageIn::tls_deserialize_exact(bytes).map_err(|_| EncryptionError::Malformed)?;
    let MlsMessageBodyIn::KeyPackage(package) = message.extract() else {
        return Err(EncryptionError::Malformed);
    };
    let package = package
        .validate(provider.crypto(), ProtocolVersion::Mls10)
        .map_err(|e| match e {
            KeyPackageVerifyError::LifetimeError(e) => dated(&e),
            _ => EncryptionError::Malformed,
        })?;
    if package.hpke_init_key().as_slice().len() != HPKE_PUBLIC_KEY_BYTES
        || !package
            .leaf_node()
            .tls_serialize_detached()
            .is_ok_and(|leaf| encoded_key_len(&leaf) == Some(HPKE_PUBLIC_KEY_BYTES))
    {
        return Err(EncryptionError::Malformed);
    }
    Ok(package)
}

/// A leaf's encryption key, which OpenMLS gives only encoded.
#[doc(hidden)]
pub fn leaf_key(leaf: &LeafNode) -> Option<Vec<u8>> {
    let encoded = leaf.encryption_key().tls_serialize_detached().ok()?;
    let key = HpkePublicKey::tls_deserialize_exact(encoded).ok()?;
    Some(key.as_slice().to_vec())
}

/// Whether something can be sealed to `key`: one of the right length may
/// still be none.
#[doc(hidden)]
pub fn seals_to(provider: &Provider, key: &[u8]) -> bool {
    let config = CIPHERSUITE.hpke_config();
    let sealed = provider.crypto().hpke_seal(config, key, &[], &[], &[]);
    sealed.is_ok()
}

/// For how many days a server keeps a group's commits: a device that was away
/// for longer is added again.
pub const COMMITS_KEPT_DAYS: u64 = 30;

/// For how many seconds a package added now has to be valid still. A member
/// who takes the commit later refuses one that has run out by then, and with
/// it the group, so it lasts for as long as the commit can be taken, and a day
/// for clocks that are off. A device renews its packages every two weeks, with
/// 84 days each: one away for more than 53 days, or for more than 39 where
/// they were about to be renewed, is added to no group until it is back and
/// has published new ones. The groups that hold it go on holding it.
pub const PACKAGE_VALID_FOR: u64 = (COMMITS_KEPT_DAYS + 1) * 24 * 60 * 60;

/// For how many seconds a package has to be valid already, for the same
/// reason: a member whose clock is behind refuses the commit that adds one
/// from the future. Apps make theirs valid from an hour before.
pub const CLOCKS_OFF: u64 = 10 * 60;

/// From when on (Unix seconds) `package` can be added, if this device's clock
/// says that is still to come.
pub fn addable_from(package: &[u8]) -> Option<u64> {
    let from = match verify_key_package(&Provider::new().ok()?, package) {
        Ok(package) => package.life_time().not_before(),
        Err(EncryptionError::NotValidYet(from)) => from,
        Err(_) => return None,
    };
    let from = from.saturating_add(CLOCKS_OFF);
    (from > Lifetime::new(0).not_after()).then_some(from)
}

/// Whether the dates of `package` keep this device from adding it.
pub fn is_misdated(package: &[u8]) -> bool {
    let own = Lifetime::new(0).not_after();
    match Provider::new().map(|p| verify_key_package(&p, package)) {
        Ok(Ok(package)) => {
            let dates = package.life_time();
            dates.not_before().saturating_add(CLOCKS_OFF) > own
                || dates.not_after() < own.saturating_add(PACKAGE_VALID_FOR)
        }
        Ok(Err(e)) => matches!(
            e,
            EncryptionError::NotValidYet(_) | EncryptionError::RanOut(_)
        ),
        Err(_) => false,
    }
}

/// Whether nothing but this device's clock keeps it from adding `package`: by
/// one that says `now` (Unix seconds) the package's dates are fine.
pub fn addable_by(package: &[u8], now: u64) -> bool {
    let begun = |from: u64| from.saturating_add(CLOCKS_OFF) <= now;
    let lasts = |until: u64| until >= now.saturating_add(PACKAGE_VALID_FOR);
    let fits = match Provider::new().map(|p| verify_key_package(&p, package)) {
        Ok(Ok(package)) => {
            let dates = package.life_time();
            begun(dates.not_before()) && lasts(dates.not_after())
        }
        Ok(Err(EncryptionError::NotValidYet(from))) => begun(from),
        Ok(Err(EncryptionError::RanOut(until))) => lasts(until),
        _ => false,
    };
    fits && is_misdated(package)
}

/// Whether a commit can add `package` beside leaves and packages with the
/// keys in `used`, which gets its own if so. MLS refuses a whole commit for
/// one package that can't be added, so such a package is left out.
#[doc(hidden)]
pub fn fits_beside(
    provider: &Provider,
    package: &KeyPackage,
    used: &mut BTreeSet<Vec<u8>>,
) -> bool {
    let leaf = package.leaf_node();
    let able = leaf.capabilities();
    let knows = |e: ExtensionType| able.extensions().contains(&e);
    let Some(leaf_key) = leaf_key(leaf) else {
        return false;
    };
    let own = [leaf_key, package.hpke_init_key().as_slice().to_vec()];
    let until = Lifetime::new(PACKAGE_VALID_FOR).not_after();
    let since = Lifetime::new(0).not_after().saturating_sub(CLOCKS_OFF);
    let fits = package.ciphersuite() == CIPHERSUITE
        && package.life_time().not_after() >= until
        && package.life_time().not_before() <= since
        && able.versions().contains(&ProtocolVersion::Mls10)
        && able.ciphersuites().contains(&CIPHERSUITE.into())
        && able.credentials().contains(&CredentialType::Basic)
        && knows(ExtensionType::Unknown(HEAD_EXTENSION))
        && leaf
            .extensions()
            .iter()
            .all(|e| matches!(e, Extension::Unknown(..)) && knows(e.extension_type()))
        && own
            .iter()
            .all(|key| !used.contains(key) && seals_to(provider, key));
    if fits {
        used.extend(own);
    }
    fits
}

/// The reference that names a key package in a welcome's entries, or
/// `None` for bytes that are no valid key package.
pub fn key_package_ref(package: &[u8]) -> Option<Vec<u8>> {
    let provider = Provider::new().ok()?;
    let package = verify_key_package(&provider, package).ok()?;
    let reference = package.hash_ref(provider.crypto()).ok()?;
    Some(reference.as_slice().to_vec())
}

/// Where [`key_package_keys`] finds them in a package made by an app: each
/// after the two bytes of its length. The server's indexes of them name the
/// same places (migration 0410).
pub const PACKAGE_KEYS_AT: [usize; 2] = [10, 12 + HPKE_PUBLIC_KEY_BYTES];

/// The init key and the leaf's key of a key package, read by where they stand
/// alone, or `None` where they can't be.
pub fn key_package_keys(package: &[u8]) -> Option<[&[u8]; 2]> {
    // A length of 1, 2, 4 or 8 bytes, by its first two bits.
    fn vector<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
        let size = 1usize << (bytes.first()? >> 6);
        let (length, rest) = bytes.split_at_checked(size)?;
        let first = usize::from(length[0] & 0x3f);
        let more = length[1..].iter();
        let length = more.fold(first, |n, b| n << 8 | usize::from(*b));
        let (value, rest) = rest.split_at_checked(length)?;
        *bytes = rest;
        Some(value)
    }
    // The message's version and kind, the package's version and suite.
    let mut rest = package.get(8..)?;
    Some([vector(&mut rest)?, vector(&mut rest)?])
}

/// Whether apps can add a device to a group by `package` now: not by bytes
/// that are no key package, nor by one that ran out or soon will.
pub fn key_package_adds(package: &[u8]) -> bool {
    let Ok(provider) = Provider::new() else {
        return false;
    };
    verify_key_package(&provider, package)
        .is_ok_and(|p| fits_beside(&provider, &p, &mut BTreeSet::new()))
}

/// The identity and the device a key package names, each having signed for
/// the other: the identity the device's certificate, the device the
/// package that holds it. `None` for bytes that are no valid key package.
pub fn key_package_owner(package: &[u8]) -> Option<(PublicKey, PublicKey)> {
    let provider = Provider::new().ok()?;
    let package = verify_key_package(&provider, package).ok()?;
    let leaf = package.leaf_node();
    Verified::default()
        .leaf_owner(leaf.credential(), leaf.signature_key().as_slice())
        .ok()
}

/// The welcome cut down to the entries sealed to the key packages
/// `references` names, each sealed to one device: a device then fetches
/// its own few bytes, not every new member's. `None` when the bytes are no
/// welcome or no entry is named. A welcome is not signed as a whole, and
/// an entry is decrypted with only the group info beside it, so the
/// trimmed welcome joins as the whole one does.
pub fn trim_welcome(welcome: &[u8], references: &[Vec<u8>]) -> Option<Vec<u8>> {
    use openmls::prelude::tls_codec::{Serialize as _, Size as _};
    let message = MlsMessageIn::tls_deserialize_exact(welcome).ok()?;
    let MlsMessageBodyIn::Welcome(body) = message.extract() else {
        return None;
    };
    let secrets = body.secrets();
    let kept: Vec<EncryptedGroupSecrets> = secrets
        .iter()
        .filter(|s| {
            references
                .iter()
                .any(|r| r.as_slice() == s.new_member().as_slice())
        })
        .cloned()
        .collect();
    if kept.is_empty() {
        return None;
    }
    // Framing (version, wire format), the cipher suite, the entries, then
    // the encrypted group info to the end.
    let head = 2 + 2 + 2;
    let entries = secrets.to_vec().tls_serialized_len();
    let tail = welcome.get(head + entries..)?;
    let mut trimmed = welcome.get(..head)?.to_vec();
    trimmed.extend(kept.tls_serialize_detached().ok()?);
    trimmed.extend_from_slice(tail);
    // Read back: the same welcome with fewer entries, or nothing.
    let MlsMessageBodyIn::Welcome(check) = MlsMessageIn::tls_deserialize_exact(&trimmed)
        .ok()?
        .extract()
    else {
        return None;
    };
    (check.secrets() == kept.as_slice() && check.ciphersuite() == body.ciphersuite())
        .then_some(trimmed)
}

/// How a later message names message `nonce` of `identity`, so that a
/// server that answers a message's id with another message can't move a
/// reply, reaction or edit onto it: it can't seal another message of
/// that identity with that nonce.
pub fn message_ref(identity: &PublicKey, nonce: &[u8]) -> [u8; 16] {
    let digest = Sha256::new()
        .chain_update(b"moose.v1 message ref")
        .chain_update(identity.as_bytes())
        .chain_update(nonce)
        .finalize();
    digest[..16].try_into().expect("16 of 32 bytes")
}

/// A `Sealed` whose signature verifies under the device certificate it
/// carries, which its identity signed.
#[derive(Clone, Debug)]
pub struct VerifiedSealed {
    /// The channel its signed body names.
    pub channel: Id,
    pub identity: PublicKey,
    pub device: PublicKey,
    pub epoch: u64,
    pub sent_at: u64,
    pub content: pb::Content,
    pub gossip: Option<Signed>,
    /// The SHA-256 of the signed body, which names the message however it
    /// is enveloped.
    pub body_id: [u8; 32],
    /// The body's nonce, which every try of one send shares.
    pub nonce: Vec<u8>,
    /// The log's names key, where the sender's device carried it.
    pub names_key: Option<crate::names::NamesKey>,
    /// Its newest one, where that isn't the first.
    pub newest_names_key: Option<crate::names::NamesKey>,
    /// The sender's member profile; empty for none.
    pub profile: Vec<u8>,
    /// The same as texts before 0.18 have it, sealed under the names key.
    pub sealed_profile: Vec<u8>,
    /// The token key the sender's server gave it, if 32 bytes.
    pub token_key: Option<[u8; 32]>,
    /// How long the message stays, as its sender signed it, in seconds.
    pub disappears_after: u32,
}

/// Checks a message's `Sealed` (its plaintext) on its own: the device
/// certificate's signature by the identity inside it, and the body's
/// signature by that device. Says nothing of whether the identity is a
/// member; the caller judges that by its replay.
pub fn verify_sealed(sealed: &[u8]) -> Result<VerifiedSealed, EncryptionError> {
    verify_sealed_by(sealed, &Verified::default())
}

/// [`verify_sealed`], with the certificates `senders` verified already.
#[doc(hidden)]
pub fn verify_sealed_by(
    sealed: &[u8],
    senders: &Verified,
) -> Result<VerifiedSealed, EncryptionError> {
    let sealed = pb::Sealed::decode(sealed).map_err(|_| EncryptionError::Malformed)?;
    let certificate = sealed
        .device_certificate
        .ok_or(EncryptionError::Malformed)?;
    let (identity, device) = senders.sender(&certificate)?;
    let signed = sealed.body.ok_or(EncryptionError::Malformed)?;
    let body_id: [u8; 32] = Sha256::digest(&signed.body).into();
    let body = device
        .verify(Purpose::Message, &signed)
        .map_err(|_| EncryptionError::BadMessage)?;
    let body = pb::SealedBody::decode(body).map_err(|_| EncryptionError::Malformed)?;
    let channel = <[u8; 8]>::try_from(body.group_id.as_slice())
        .map(u64::from_be_bytes)
        .map_err(|_| EncryptionError::BadMessage)?;
    Ok(VerifiedSealed {
        channel,
        identity,
        device,
        epoch: body.epoch,
        sent_at: body.sent_at,
        content: body.content.ok_or(EncryptionError::Malformed)?,
        gossip: body.gossip,
        body_id,
        nonce: body.nonce,
        names_key: body.names_key.as_slice().try_into().ok(),
        newest_names_key: body.newest_names_key.as_slice().try_into().ok(),
        profile: crate::member::out_of_room(&body.profile).to_vec(),
        sealed_profile: body.sealed_profile,
        token_key: body.token_key.as_slice().try_into().ok(),
        disappears_after: body.disappears_after,
    })
}

/// Who may read each channel as a log replays, and the sequence of the
/// newest entry that changed it: the `newest` a channel's group must have
/// been committed at before its messages open live. The server keeps one
/// to refuse messages in a group behind the log; a client keeps one per
/// community it replays.
#[derive(Clone, Debug, Default)]
pub struct ReaderTracker {
    pub readers: BTreeMap<Id, Readers>,
    pub newest_change: BTreeMap<Id, u64>,
    /// Per identity, what its part in each channel's readers was last
    /// worked out from, so a change to one member touches only the
    /// channels where its part changes.
    seen: BTreeMap<PublicKey, Seen>,
    /// The devices each member lists, sorted, and who lists each device.
    /// Nothing in the log keeps two members from listing one.
    lists: BTreeMap<PublicKey, Vec<PublicKey>>,
    listed_by: BTreeMap<PublicKey, Vec<PublicKey>>,
    /// What each entry that changed a channel's readers changed, oldest
    /// first, so its readers at an earlier head (which a commit or a
    /// welcome names) can be found by undoing the later ones.
    changes: BTreeMap<Id, Vec<ReadersChange>>,
    /// Whether `changes` is kept: only a tracker asked for readers at an
    /// earlier head needs it (a client); the server reads only the newest.
    history: bool,
    /// What the newest entry changed: see [`ReaderTracker::alike`].
    alike: Alike,
    /// While set, entries are taken in without reader work: see
    /// [`ReaderTracker::waiting_for`].
    wait: Option<Wait>,
}

/// The channels whose readers one entry changed by what it changed there: only
/// of an entry that changed a single person. Numbering them by their change is
/// a guard besides; no such entry is known to change two that had the same
/// readers differently.
#[derive(Clone, Debug, Default)]
struct Alike {
    sequence: u64,
    /// Channels with the same number had the same devices added and removed.
    changes: BTreeMap<Id, usize>,
}

/// When a tracker that skips reader work starts it.
#[derive(Clone, Debug)]
struct Wait {
    identity: PublicKey,
    device: PublicKey,
    from: u64,
}

/// Whether a member may view a channel, and read its history there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Access {
    views: bool,
    history: bool,
}

/// One identity's part in the readers, as last worked out.
#[derive(Clone, Debug, Default)]
struct Seen {
    /// Every device key any channel's readers ever gave it: a superset of
    /// its devices in any one channel.
    placed: BTreeSet<PublicKey>,
    /// Its access in each channel where it views (others: none).
    access: BTreeMap<Id, Access>,
}

/// What one entry changed in one channel's readers.
#[derive(Clone, Debug, Default)]
struct ReadersChange {
    sequence: u64,
    /// (device, identity) pairs.
    added: Vec<(PublicKey, PublicKey)>,
    removed: Vec<(PublicKey, PublicKey)>,
    history_added: Vec<PublicKey>,
    history_removed: Vec<PublicKey>,
}

impl ReadersChange {
    /// The change from `before` (None: the channel is new) to `after`.
    fn between(sequence: u64, before: Option<&Readers>, after: &Readers) -> Self {
        let empty = Readers {
            head: after.head,
            devices: BTreeMap::new(),
            history: BTreeSet::new(),
        };
        let before = before.unwrap_or(&empty);
        // Both lists are sorted by device: one walk through each.
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        let mut old = before.devices.iter().peekable();
        let mut new = after.devices.iter().peekable();
        loop {
            match (old.peek(), new.peek()) {
                (None, None) => break,
                (Some(&(d, o)), None) => {
                    removed.push((*d, *o));
                    old.next();
                }
                (None, Some(&(d, o))) => {
                    added.push((*d, *o));
                    new.next();
                }
                (Some(&(a, ao)), Some(&(b, bo))) => match a.cmp(b) {
                    std::cmp::Ordering::Less => {
                        removed.push((*a, *ao));
                        old.next();
                    }
                    std::cmp::Ordering::Greater => {
                        added.push((*b, *bo));
                        new.next();
                    }
                    std::cmp::Ordering::Equal => {
                        if ao != bo {
                            removed.push((*a, *ao));
                            added.push((*b, *bo));
                        }
                        old.next();
                        new.next();
                    }
                },
            }
        }
        ReadersChange {
            sequence,
            added,
            removed,
            history_added: after.history.difference(&before.history).copied().collect(),
            history_removed: before.history.difference(&after.history).copied().collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.history_added.is_empty()
            && self.history_removed.is_empty()
    }

    /// Turns `readers` back to how they were before this change.
    fn undo(&self, readers: &mut Readers) {
        for (device, _) in &self.added {
            readers.devices.remove(device);
        }
        for (device, owner) in &self.removed {
            readers.devices.insert(*device, *owner);
        }
        for identity in &self.history_added {
            readers.history.remove(identity);
        }
        readers.history.extend(self.history_removed.iter().copied());
    }
}

impl ReaderTracker {
    /// A tracker that also keeps each channel's reader changes, so
    /// [`ReaderTracker::readers_at`] can answer for earlier heads. Without
    /// it (`default()`), `readers_at` answers None.
    pub fn with_history() -> Self {
        ReaderTracker {
            history: true,
            ..Default::default()
        }
    }

    /// This tracker, skipping all reader work until the log lists `device`
    /// among `identity`'s devices, as a member, at sequence `from` or later;
    /// it then works out every channel's readers whole at that entry.
    ///
    /// Readers before that entry are not known ([`ReaderTracker::readers_at`]
    /// answers None), and every channel's newest change is that entry. Both
    /// hold for what `device` reads, given `from` is at most the head of
    /// every group it holds: a commit or welcome that `device` judges names
    /// a head no older than the one its group stands at, or than the entry
    /// that made `device` a reader; and the entry that lists `device` changes
    /// the readers of every channel `identity` views, so a channel `device`
    /// reads changed there.
    pub fn waiting_for(mut self, identity: PublicKey, device: PublicKey, from: u64) -> Self {
        self.wait = Some(Wait {
            identity,
            device,
            from,
        });
        self
    }

    /// `channel`'s readers as they stood at log sequence `sequence`, or
    /// None if the channel didn't exist then (or no longer does). The head
    /// is left at the newest entry this tracker took in: the caller, who
    /// holds the log, names the head it asked for.
    pub fn readers_at(&self, channel: Id, sequence: u64) -> Option<Readers> {
        let changes = self.changes.get(&channel)?;
        if changes.first().is_none_or(|c| c.sequence > sequence) {
            return None;
        }
        let mut readers = self.readers.get(&channel)?.clone();
        for change in changes.iter().rev().take_while(|c| c.sequence > sequence) {
            change.undo(&mut readers);
        }
        Some(readers)
    }

    /// The first entry this tracker knows of after which `device` read a
    /// channel; 0 if none.
    pub fn reads_from(&self, device: &PublicKey) -> u64 {
        let first = |(channel, changes): (&Id, &Vec<ReadersChange>)| {
            let added = |c: &&ReadersChange| c.added.iter().any(|(d, _)| d == device);
            let from = changes.iter().find(added).or_else(|| {
                // There from the start, as far as is known.
                let now = self.readers.get(channel)?;
                now.devices
                    .contains_key(device)
                    .then(|| changes.first())
                    .flatten()
            });
            from.map(|c| c.sequence)
        };
        self.changes.iter().filter_map(first).min().unwrap_or(0)
    }

    /// Whether `device` has read `channel` without a break since the entry
    /// at `sequence`, that one and the newest included.
    pub fn read_since(&self, channel: Id, device: &PublicKey, sequence: u64) -> bool {
        let Some(changes) = self.changes.get(&channel) else {
            return false;
        };
        let reads = self.readers.get(&channel);
        let mut later = changes.iter().rev().take_while(|c| c.sequence > sequence);
        changes.first().is_some_and(|c| c.sequence <= sequence)
            && reads.is_some_and(|r| r.devices.contains_key(device))
            && later.all(|c| {
                let mut moved = c.added.iter().chain(&c.removed);
                moved.all(|(d, _)| d != device)
            })
    }

    /// Notes the devices each of `members` lists now, and returns those of
    /// them who listed others before; None where one of these devices, now
    /// or before, is listed by a member beside them.
    fn note_lists(
        &mut self,
        after: &Community,
        members: &[PublicKey],
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Option<BTreeSet<PublicKey>> {
        let (mut devices, mut relisted) = (BTreeSet::new(), BTreeSet::new());
        for &m in members {
            let mut now = member_devices(after, m, documents).unwrap_or_default();
            now.sort_unstable();
            now.dedup();
            let was = self.lists.remove(&m).unwrap_or_default();
            devices.extend(was.iter().chain(&now).copied());
            if was != now {
                relisted.insert(m);
                for device in was {
                    if let Some(by) = self.listed_by.get_mut(&device) {
                        by.retain(|other| *other != m);
                        if by.is_empty() {
                            self.listed_by.remove(&device);
                        }
                    }
                }
                for &device in &now {
                    self.listed_by.entry(device).or_default().push(m);
                }
            }
            if !now.is_empty() {
                self.lists.insert(m, now);
            }
        }
        let by = devices.iter().filter_map(|d| self.listed_by.get(d));
        let shared = by.flatten().any(|m| !members.contains(m));
        (!shared).then_some(relisted)
    }

    /// Works every channel's readers out whole.
    fn recompute_all(
        &mut self,
        after: &Community,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Vec<Id> {
        self.lists.clear();
        self.listed_by.clear();
        let members: Vec<PublicKey> = after.members.keys().copied().collect();
        self.note_lists(after, &members, documents);
        self.recompute(after, documents, |_, _| true)
    }

    /// Takes in the state after one more entry and what it did (for the
    /// founding entry, [`Effect::AccessChanged`]), and returns the channels
    /// whose readers it changed. A change to one member's membership
    /// recomputes only that member's part; a deleted channel is forgotten.
    pub fn observe(
        &mut self,
        after: &Community,
        effect: &Effect,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
    ) -> Vec<Id> {
        self.readers.retain(|id, _| after.channels.contains_key(id));
        self.newest_change
            .retain(|id, _| after.channels.contains_key(id));
        self.changes.retain(|id, _| after.channels.contains_key(id));
        self.alike = Alike::default();
        if let Some(wait) = &self.wait {
            let listed = after.head_sequence >= wait.from
                && member_devices(after, wait.identity, documents)
                    .is_some_and(|keys| keys.contains(&wait.device));
            if !listed {
                return Vec::new();
            }
            self.wait = None;
            return self.recompute_all(after, documents);
        }
        let members: Vec<PublicKey> = match effect {
            Effect::None
            | Effect::MessageDeleted { .. }
            | Effect::HubMoved(_)
            | Effect::ReplicasChanged => vec![],
            Effect::MemberJoined(m) | Effect::IdentityDisputed(m) | Effect::MemberChanged(m) => {
                vec![*m]
            }
            Effect::MemberRemoved { member, .. } => vec![*member],
            Effect::IdentityRotated { old, new } => vec![*old, *new],
            Effect::AccessChanged => return self.recompute_all(after, documents),
            Effect::ChannelsChanged(channels) => {
                let changed = self.recompute(after, documents, |id, tracked| {
                    !tracked || channels.contains(&id)
                });
                for readers in self.readers.values_mut() {
                    readers.head = Head::of(after);
                }
                return changed;
            }
        };
        // Whose a device is that others list too depends on them all: a
        // tracker begun later must come out the same.
        let Some(relisted) = self.note_lists(after, &members, documents) else {
            for m in members.iter().filter(|m| !after.is_member(m)) {
                self.seen.entry(*m).or_default().access.clear();
            }
            return self.recompute(after, documents, |_, _| true);
        };
        let mut changed = self.recompute(after, documents, |_, tracked| !tracked);
        for readers in self.readers.values_mut() {
            readers.head = Head::of(after);
        }
        let mut changes: BTreeMap<Id, ReadersChange> = BTreeMap::new();
        for &m in &members {
            let keys = self.lists.get(&m).map(Vec::as_slice).unwrap_or_default();
            let seen = self.seen.entry(m).or_default();
            let keys_changed = relisted.contains(&m);
            seen.placed.extend(keys.iter().copied());
            // Its permissions in a channel no overwrite touches, the same
            // in all of them, except for a bot, whose grants differ per
            // channel.
            let uniform = after.same_in_untouched_channels(&m);
            let mut open_permissions = None;
            let mut before: Vec<PublicKey> = Vec::new();
            for (&channel, c) in &after.channels {
                let open = uniform && after.overwrites_of(c).is_empty();
                let permissions = match (open, open_permissions) {
                    (true, Some(p)) => p,
                    _ => {
                        let p = after.channel_permissions(&m, channel, 0);
                        if open {
                            open_permissions = Some(p);
                        }
                        p
                    }
                };
                let views = permissions.contains(Permissions::VIEW_CHANNEL);
                let access = Access {
                    views,
                    history: views && permissions.contains(Permissions::READ_MESSAGE_HISTORY),
                };
                let was = seen.access.get(&channel).copied().unwrap_or_default();
                if !keys_changed && was == access {
                    continue;
                }
                if access.views {
                    seen.access.insert(channel, access);
                } else {
                    seen.access.remove(&channel);
                }
                let readers = self.readers.get_mut(&channel).expect("recomputed above");
                let change = changes.entry(channel).or_insert_with(|| ReadersChange {
                    sequence: after.head_sequence,
                    ..ReadersChange::default()
                });
                let now: &[PublicKey] = if views { keys } else { &[] };
                before.clear();
                before.extend(
                    seen.placed
                        .iter()
                        .filter(|d| readers.devices.get(d) == Some(&m))
                        .copied(),
                );
                for &device in before.iter().filter(|d| now.binary_search(d).is_err()) {
                    readers.devices.remove(&device);
                    change.removed.push((device, m));
                }
                for &device in now.iter().filter(|d| !before.contains(d)) {
                    // One another member lists too was worked out above.
                    if let std::collections::btree_map::Entry::Vacant(v) =
                        readers.devices.entry(device)
                    {
                        v.insert(m);
                        change.added.push((device, m));
                    }
                }
                match (readers.history.contains(&m), access.history) {
                    (false, true) => {
                        readers.history.insert(m);
                        change.history_added.push(m);
                    }
                    (true, false) => {
                        readers.history.remove(&m);
                        change.history_removed.push(m);
                    }
                    _ => {}
                }
            }
        }
        // Said only here, where the entry changed one person's sight or
        // devices: channels that had the same readers then have the same ones
        // still, if each changed. Where one entry takes different people out
        // of two such channels, they were found whole above, and nothing is
        // said of them.
        let mut kinds = BTreeMap::new();
        self.alike.sequence = after.head_sequence;
        for (channel, change) in changes {
            if change.is_empty() {
                continue;
            }
            let next = kinds.len();
            let devices = (change.added.clone(), change.removed.clone());
            let kind = *kinds.entry(devices).or_insert(next);
            self.alike.changes.insert(channel, kind);
            self.newest_change.insert(channel, after.head_sequence);
            if self.history {
                self.changes.entry(channel).or_default().push(change);
            }
            if !changed.contains(&channel) {
                changed.push(channel);
            }
        }
        changed
    }

    /// Recomputes whole every channel `whole` picks (given the channel and
    /// whether it is already tracked: new channels are always computed), and
    /// returns those whose readers changed.
    fn recompute(
        &mut self,
        after: &Community,
        documents: &dyn Fn(&PublicKey) -> Option<Vec<PublicKey>>,
        whole: impl Fn(Id, bool) -> bool,
    ) -> Vec<Id> {
        let mut changed = Vec::new();
        let mut open = OpenPermissions::default();
        // Channels with the same overwrites, as those of one category have,
        // all have the readers worked out for the first of them, unless a
        // bot's grants differ between them.
        let alike = after.members.values().all(|m| m.bot.is_none());
        let mut shared: Vec<(&BTreeMap<Subject, Overwrite>, Id)> = Vec::new();
        for (&channel, c) in &after.channels {
            let tracked = self.readers.contains_key(&channel);
            if tracked && !whole(channel, tracked) {
                continue;
            }
            let overwrites = after.overwrites_of(c);
            let like = shared.iter().find(|(o, _)| *o == overwrites);
            let like = like.map(|&(_, like)| like).filter(|_| alike);
            if let Some(like) = like {
                for seen in self.seen.values_mut() {
                    match seen.access.get(&like) {
                        Some(&access) => seen.access.insert(channel, access),
                        None => seen.access.remove(&channel),
                    };
                }
            }
            if let Some(like) = like.filter(|_| !tracked) {
                let readers = self.readers[&like].clone();
                self.newest_change.insert(channel, after.head_sequence);
                if self.history {
                    self.changes
                        .entry(channel)
                        .or_default()
                        .push(ReadersChange {
                            sequence: after.head_sequence,
                            ..Default::default()
                        });
                }
                changed.push(channel);
                self.readers.insert(channel, readers);
                continue;
            }
            let now = if let Some(like) = like {
                self.readers[&like].clone()
            } else {
                shared.push((overwrites, channel));
                let seen = &mut self.seen;
                Readers::of_channel_noting(after, channel, documents, &mut open, |m, access| {
                    let entry = seen.entry(m).or_default();
                    if access.views {
                        entry.access.insert(channel, access);
                    } else {
                        entry.access.remove(&channel);
                    }
                })
            };
            // A new channel's first change is never undone (before it the
            // channel had no readers to find), so it records only when.
            let change = match self.readers.get(&channel) {
                Some(before) => ReadersChange::between(after.head_sequence, Some(before), &now),
                None => ReadersChange {
                    sequence: after.head_sequence,
                    ..Default::default()
                },
            };
            // A device already among the readers was placed when it came.
            let added = if tracked {
                Box::new(change.added.iter().map(|(d, o)| (d, o)))
                    as Box<dyn Iterator<Item = (&PublicKey, &PublicKey)>>
            } else {
                Box::new(now.devices.iter())
            };
            for (&device, &owner) in added {
                self.seen.entry(owner).or_default().placed.insert(device);
            }
            if !tracked || !change.is_empty() {
                self.newest_change.insert(channel, after.head_sequence);
                if self.history {
                    self.changes.entry(channel).or_default().push(change);
                }
                changed.push(channel);
            }
            self.readers.insert(channel, now);
        }
        changed
    }

    /// Of the channels whose readers the entry at `sequence`, the newest,
    /// changed, those known to have had the same devices added and removed:
    /// they have the same number.
    fn alike(&self, sequence: u64) -> Option<&BTreeMap<Id, usize>> {
        (self.alike.sequence == sequence).then_some(&self.alike.changes)
    }

    #[cfg(feature = "spoiling")]
    pub fn observed_alike(&self, sequence: u64) -> Option<&BTreeMap<Id, usize>> {
        self.alike(sequence)
    }

    #[cfg(feature = "spoiling")]
    pub fn observed_access(&self, channel: Id) -> BTreeMap<PublicKey, (bool, bool)> {
        self.seen
            .iter()
            .filter_map(|(&member, seen)| {
                let access = seen.access.get(&channel)?;
                Some((member, (access.views, access.history)))
            })
            .collect()
    }

    /// Whether this tracker still skips reader work
    /// ([`ReaderTracker::waiting_for`]).
    pub fn waiting(&self) -> bool {
        self.wait.is_some()
    }

    /// The sequence a channel's group must be committed at, at least.
    pub fn newest(&self, channel: Id) -> Option<u64> {
        self.newest_change.get(&channel).copied()
    }
}

/// The key a channel's messages are sealed with at one epoch.
pub type EpochKey = [u8; 32];

/// What an envelope sealed with `nonce` says of its key: HKDF-Expand(key,
/// "moose.v1 key-mark" || nonce, 32). No two keys give the same, and without
/// the key it can't be told from random, so it links no two messages.
pub fn key_mark(key: &[u8; 32], nonce: &[u8]) -> [u8; 32] {
    let hk = hkdf::Hkdf::<Sha256>::from_prk(key).expect("a 32-byte key is a SHA-256 PRK");
    let mut mark = [0u8; 32];
    hk.expand_multi_info(&[KEY_MARK_LABEL, nonce], &mut mark)
        .expect("32 bytes is within HKDF-SHA-256's output");
    mark
}

/// The SHA-256 of an envelope's bytes as stored: what a thread's
/// replies and a pin list name a message by, beside its server id, so a
/// server answering the id with another envelope is caught.
pub fn envelope_hash(envelope: &[u8]) -> [u8; 32] {
    Sha256::digest(envelope).into()
}

mod assignment;
pub use assignment::{
    Assignment, AssignmentChange, GroupMode, NamesMismatch, Placement, SharedGroup, committer_order,
};

const KEYRING_LABEL: &[u8] = b"moose.v1 keyring";

#[doc(hidden)]
pub fn seal_keyring(recipient: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    sealed_box::seal(KEYRING_LABEL, recipient, plaintext)
}

#[doc(hidden)]
pub fn open_keyring(
    secret: &x25519_dalek::StaticSecret,
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, EncryptionError> {
    sealed_box::open(KEYRING_LABEL, secret, ciphertext).map_err(|e| match e {
        sealed_box::Unopened::Short => EncryptionError::Malformed,
        sealed_box::Unopened::Failed => EncryptionError::BadMessage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mls_signer_signs_nothing_else() {
        let key = SigningKey::generate();
        let signer = DeviceSigner(&key);
        assert!(signer.sign(b"\x13MLS 1.0 LeafNodeTBS\x00").is_ok());
        for other in [
            &b""[..],
            b"arbitrary bytes",
            b"chat context string",
            b"\x40MLS 1.0 LeafNodeTBS",
            b"\x05MLS 2.0 ",
        ] {
            assert!(signer.sign(other).is_err(), "{other:?}");
        }
    }

    #[test]
    fn a_certificate_verified_once_still_needs_its_own_leaf_key() {
        use crate::identity::issue_device_certificate;

        let identity = SigningKey::generate();
        let device = SigningKey::generate().public();
        let signed = issue_device_certificate(&identity, device, "", 0);
        let credential = Credential::from(BasicCredential::new(signed.encode_to_vec()));
        let verified = Verified::default();
        let owner = (identity.public(), device);
        assert_eq!(
            verified.leaf_owner(&credential, device.as_bytes()).unwrap(),
            owner
        );
        let other = SigningKey::generate().public();
        assert!(verified.leaf_owner(&credential, other.as_bytes()).is_err());

        for n in 0..MAX_VERIFIED {
            verified
                .0
                .borrow_mut()
                .insert(Sha256::digest(n.to_be_bytes()).into(), owner);
        }
        let full = verified.0.borrow().len();
        let late = SigningKey::generate();
        let signed = issue_device_certificate(&late, other, "", 0);
        let credential = Credential::from(BasicCredential::new(signed.encode_to_vec()));
        assert_eq!(
            verified.leaf_owner(&credential, other.as_bytes()).unwrap(),
            (late.public(), other)
        );
        assert_eq!(verified.0.borrow().len(), full);
    }
}
