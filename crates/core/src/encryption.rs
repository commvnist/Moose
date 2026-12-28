//! End-to-end encryption for channels and conversations.
//!
//! Each channel (and each conversation) is an MLS group (RFC 9420, OpenMLS)
//! of devices, using the hybrid post-quantum ciphersuite
//! `MLS_256_XWING_CHACHA20POLY1305_SHA256_Ed25519`. A device's MLS
//! signature key is its device key, and its MLS credential is its device
//! certificate, so every leaf chains to an identity key.
//!
//! Membership follows the community log: a commit carries the log head it
//! was made under, and a device accepts a commit or a welcome only if its
//! own replay at that head entitles every device in the resulting group
//! (see [`Readers`]); a commit naming a head older than the group's is
//! refused. A commit that removes a device, or changes nothing but the
//! head, sets the head in a group context extension; MLS gives such a
//! commit an update path, whose size grows with the tree's blank nodes
//! (about 3.5 MB at 3,000 devices in a group formed by one commit). A
//! commit that only adds proposes no context change and so carries no path
//! (about 3 KB at that size): its head travels in the commit's
//! authenticated data, inside the committer's signature, and each group
//! keeps its head beside the MLS state ([`Group::head`]).
//!
//! A device joining by such a commit's welcome cannot check that signature
//! (it holds no key of the epoch before), so it takes the head the commit's
//! framing names as an unverified hint ([`commit_head_hint`]), only when no
//! older than the group context's head, and judges every member at it by
//! its own replay. A false hint admits no device that replay doesn't
//! entitle: it fails the join, or names a later head at which every member
//! is entitled, after which the device may refuse honest commits naming an
//! earlier one. An add without a path leaves the committer's path keys as
//! they were, so that epoch heals nothing of their compromise; the next
//! commit with a path does.
//!
//! Messages are not MLS application messages. Each epoch yields a 32-byte
//! epoch key (the MLS exporter, label `moose.v1 epoch-key`); a message is
//! sealed with it (XChaCha20-Poly1305) and signed by the sending device.
//! Members keep every epoch key they held, and hand them to a new reader
//! entitled to history as a keyring sealed to that reader alone, so history
//! stays readable to whom the log allows and to no one else. The cost is
//! that a message has no forward secrecy within its epoch; every commit
//! starts a new epoch.

use std::collections::{BTreeMap, BTreeSet};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed};
use openmls::prelude::tls_codec::{Deserialize as _, Serialize as _};
use openmls::prelude::*;
use openmls::treesync::errors::{LeafNodeValidationError, LifetimeError};
use openmls_libcrux_crypto::Provider;
use openmls_traits::signatures::{Signer, SignerError};
use openmls_traits::storage::StorageProvider as _;
use openmls_traits::types::SignatureScheme;
use rand_core::RngCore;

use crate::chance::OsRng;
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

/// Whether every node of a tree carries an HPKE key of the suite's length.
/// Leaf and parent nodes alike encode their encryption key first, after
/// the node type, so it is read from each node's encoding.
fn tree_keys_fit<N: openmls::prelude::tls_codec::Serialize>(
    mut nodes: impl Iterator<Item = N>,
) -> bool {
    nodes.all(|node| {
        node.tls_serialize_detached()
            .ok()
            .and_then(|bytes| encoded_key_len(bytes.get(1..)?))
            == Some(HPKE_PUBLIC_KEY_BYTES)
    })
}

/// The length an MLS variable-length size prefix (RFC 9420, section
/// 2.1.2) at the start of `bytes` gives: a leaf node's encoding starts
/// with its encryption key's.
fn encoded_key_len(bytes: &[u8]) -> Option<usize> {
    let first = *bytes.first()?;
    let len = match first >> 6 {
        0 => u32::from(first & 0x3f),
        1 => u32::from(u16::from_be_bytes([first & 0x3f, *bytes.get(1)?])),
        2 => u32::from_be_bytes([first & 0x3f, *bytes.get(1)?, *bytes.get(2)?, *bytes.get(3)?]),
        _ => return None,
    };
    usize::try_from(len).ok()
}
/// How many bytes that size prefix takes before a key of the suite's length,
/// the only one the trees here hold.
const ENCODED_KEY_SIZE_BYTES: usize = 2;
/// The group context extension holding the log head (private-use range).
const HEAD_EXTENSION: u16 = 0xF0C0;
/// The group info extension holding the names keys in a welcome (private-use
/// range): sealed to the devices it adds, who may read where they are said
/// anyway, so that names show before anyone writes. Releases to 0.10.0 pass
/// over it. A byte each says which it is, before its 32.
const NAMES_KEYS_EXTENSION: u16 = 0xF0C1;
const FIRST_NAMES_KEY: u8 = 1;
const NEWEST_NAMES_KEY: u8 = 2;
const EPOCH_KEY_LABEL: &str = "moose.v1 epoch-key";
/// HKDF info prefix giving each channel its own key from a group's epoch
/// key: a reader of one channel's history learns nothing of another
/// channel that shared its group.
const CHANNEL_KEY_LABEL: &[u8] = b"moose.v1 channel-key";
const ENVELOPE_CONTEXT: &[u8] = b"moose.v1 envelope";
const KEY_COMMITMENT_LABEL: &[u8] = b"moose.v1 key-commitment";
const KEY_MARK_LABEL: &[u8] = b"moose.v1 key-mark";
const KEYRING_LABEL: &[u8] = b"moose.v1 keyring";
/// Largest envelope ciphertext: the server's message limit.
pub const MAX_CIPHERTEXT_BYTES: usize = 64 * 1024;
/// The AEAD tag added to every ciphertext.
const TAG_BYTES: usize = 16;
/// The smallest ciphertext a message seals to: short messages all look alike.
pub const MIN_CIPHERTEXT_BYTES: usize = 512;

/// The ciphertext length a message of `len` plaintext bytes is padded to:
/// the next power of two of at least [`MIN_CIPHERTEXT_BYTES`], at most
/// [`MAX_CIPHERTEXT_BYTES`]. `None` when it does not fit at all.
pub fn padded_len(len: usize) -> Option<usize> {
    let sealed = len.checked_add(TAG_BYTES)?;
    (sealed <= MAX_CIPHERTEXT_BYTES).then(|| {
        sealed
            .next_power_of_two()
            .clamp(MIN_CIPHERTEXT_BYTES, MAX_CIPHERTEXT_BYTES)
    })
}

/// The padding field's length for an encoded `Sealed` of `base` bytes
/// (without padding): one that lands its ciphertext on its bucket, else on
/// the next one up; in the largest bucket, where neither lands, one that
/// leaves it at most 2 bytes short. `None` when it is too large to seal.
fn padding(base: usize) -> Option<usize> {
    let target = padded_len(base)?;
    Some(
        padding_for(base, target - TAG_BYTES)
            .or_else(|| padding_for(base, (2 * target).min(MAX_CIPHERTEXT_BYTES) - TAG_BYTES))
            .or_else(|| (1..=2).find_map(|short| padding_for(base, target - TAG_BYTES - short)))
            .unwrap_or(0),
    )
}

/// The length of the `padding` field's bytes that brings an encoded
/// `Sealed` of `base` bytes (without padding) to exactly `target` bytes,
/// counting the field's tag and length prefix. `None` when no length lands
/// exactly (a gap of one or two bytes, or a length prefix that changes
/// size at the boundary).
fn padding_for(base: usize, target: usize) -> Option<usize> {
    let gap = target.checked_sub(base)?;
    if gap == 0 {
        return Some(0);
    }
    // One tag byte (field 3, length-delimited), then the varint length.
    (1..=3).find_map(|prefix| {
        // An empty field is not encoded at all, so padding is never empty.
        let len = gap.checked_sub(1 + prefix).filter(|&len| len > 0)?;
        let varint = match len {
            0..128 => 1,
            128..16_384 => 2,
            _ => 3,
        };
        (varint == prefix).then_some(len)
    })
}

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

fn mls<E: std::fmt::Display>(e: E) -> EncryptionError {
    EncryptionError::Mls(e.to_string())
}

/// What is wrong with a key package's dates, by this device's clock.
fn dated(e: &LifetimeError) -> EncryptionError {
    match e {
        LifetimeError::NotValidYet { not_before, .. } => EncryptionError::NotValidYet(*not_before),
        LifetimeError::Expired { not_after, .. } => EncryptionError::RanOut(*not_after),
        e => mls(e),
    }
}

/// Why a message of a group was refused, with the dates of a package that a
/// commit adds told apart: those turn on the reader's clock.
fn refused<S: std::fmt::Display>(e: ProcessMessageError<S>) -> EncryptionError {
    match &e {
        ProcessMessageError::ValidationError(ValidationError::KeyPackageVerifyError(
            KeyPackageVerifyError::LifetimeError(e),
        ))
        | ProcessMessageError::InvalidCommit(StageCommitError::ProposalValidationError(
            ProposalValidationError::LeafNodeValidation(LeafNodeValidationError::Lifetime(e)),
        )) => dated(e),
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

    fn encode(&self) -> Vec<u8> {
        let mut out = self.sequence.to_be_bytes().to_vec();
        out.extend_from_slice(&self.hash);
        out
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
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

/// What a page of another member's keys brought
/// ([`Device::accept_keyring_page`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyringTaken {
    /// How many keys were new.
    pub added: usize,
    /// The epochs they are offered for.
    pub epochs: BTreeSet<u64>,
    /// The lowest epoch the page reached: the sender may hold keys below
    /// it. 0 when nothing was left out.
    pub reached: u64,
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

/// The device key as OpenMLS's signer.
struct DeviceSigner<'a>(&'a SigningKey);

impl Signer for DeviceSigner<'_> {
    fn sign(&self, payload: &[u8]) -> Result<Vec<u8>, SignerError> {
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
struct Verified(std::cell::RefCell<std::collections::HashMap<[u8; 32], (PublicKey, PublicKey)>>);

/// The most certificates a group's [`Verified`] keeps; past this, one a
/// message brings has it start again. A member can sign any number of
/// device certificates for its own identity.
const MAX_VERIFIED: usize = 4096;

impl Verified {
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
    fn leaf_owner(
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
fn certificate_owner(certificate: &Signed) -> Result<(PublicKey, PublicKey), EncryptionError> {
    let body = pb::DeviceCertificate::decode(certificate.body.as_slice())
        .map_err(|_| EncryptionError::BadCredential)?;
    let identity =
        PublicKey::from_bytes(&body.identity_key).map_err(|_| EncryptionError::BadCredential)?;
    let device = verify_device_certificate(&identity, certificate)
        .map_err(|_| EncryptionError::BadCredential)?;
    Ok((identity, device.device_key))
}

fn capabilities() -> Capabilities {
    Capabilities::builder()
        .ciphersuites(vec![CIPHERSUITE])
        .extensions(vec![
            ExtensionType::Unknown(HEAD_EXTENSION),
            ExtensionType::LastResort,
        ])
        .build()
}

/// The group context extensions: the head, and the requirement that every
/// member's leaf supports it, so no device that ignores heads can join.
fn head_extensions(head: Head) -> Result<Extensions<GroupContext>, EncryptionError> {
    Extensions::from_vec(vec![
        Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(
            &[ExtensionType::Unknown(HEAD_EXTENSION)],
            &[],
            &[],
        )),
        Extension::Unknown(HEAD_EXTENSION, UnknownExtension(head.encode())),
    ])
    .map_err(mls)
}

fn group_head(extensions: &Extensions<GroupContext>) -> Option<Head> {
    Head::decode(&extensions.unknown(HEAD_EXTENSION)?.0)
}

/// Prefix of a commit's authenticated data naming the head an add-only
/// commit was judged at. An add-only commit proposes no group context
/// extensions, so it needs no update path: its size does not grow with
/// the blank nodes of the tree. The authenticated data is inside the
/// committer's signature (RFC 9420, FramedContentTBS).
const HEAD_AAD: &[u8] = b"moose.v1 head";

fn head_aad(head: Head) -> Vec<u8> {
    let mut aad = HEAD_AAD.to_vec();
    aad.extend_from_slice(&head.encode());
    aad
}

fn aad_head(aad: &[u8]) -> Option<Head> {
    Head::decode(aad.strip_prefix(HEAD_AAD)?)
}

/// The head an add-only commit names in its authenticated data, read from
/// its framing without any key, so unverified: a hint for a device joining
/// by the commit's welcome, which checks every member against its own
/// replay at that head (see [`Device::join_at`]). `None` for a commit
/// naming its head in a group context extension instead.
pub fn commit_head_hint(bytes: &[u8]) -> Option<Head> {
    let message = MlsMessageIn::tls_deserialize_exact(bytes).ok()?;
    // Commits are private messages (the default wire format policy).
    match message.try_into_protocol_message().ok()? {
        ProtocolMessage::PrivateMessage(m) => aad_head(m.aad()),
        ProtocolMessage::PublicMessage(_) => None,
    }
}

/// Checks every leaf (credential, signature key) of a group state against
/// `readers`.
fn check_members(
    verified: &Verified,
    members: impl Iterator<Item = (Credential, Vec<u8>)>,
    readers: &Readers,
) -> Result<(), EncryptionError> {
    for (credential, signature_key) in members {
        let (identity, device) = verified.leaf_owner(&credential, &signature_key)?;
        if readers.devices.get(&device) != Some(&identity) {
            return Err(EncryptionError::NotEntitled);
        }
    }
    Ok(())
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

/// One device's MLS state: its keys and every group it is in.
pub struct Device {
    /// A changed app: what only adds devices renews the keys above it as well.
    #[cfg(any(test, feature = "spoiling"))]
    pub renews: bool,
    /// Then its welcomes lack the keys above whoever they add.
    #[cfg(any(test, feature = "spoiling"))]
    pub withholds: bool,
    /// But not from whoever these packages are of.
    #[cfg(any(test, feature = "spoiling"))]
    pub spares: Vec<Vec<u8>>,
    /// It adds packages whatever their dates.
    #[cfg(any(test, feature = "spoiling"))]
    pub adds_any: bool,
    /// And one of them opens by the second of these keys, not the first.
    #[cfg(any(test, feature = "spoiling"))]
    pub misdirects: Option<(Vec<u8>, Vec<u8>)>,
    provider: Provider,
    key: SigningKey,
    certificate: Signed,
    identity: PublicKey,
    verified: Verified,
    /// The names key every sealed body carries, once set.
    names_key: Option<crate::names::NamesKey>,
    newest_names_key: Option<crate::names::NamesKey>,
    /// Seconds the message of the next sealed body stays.
    disappears_after: u32,
    /// The member profile the next sealed body carries, once set.
    profile: Vec<u8>,
    /// The token key the server gave for sealed sending, carried in every
    /// body once set, so readers can see a server giving out different
    /// keys (decision record 0006).
    token_key: Option<[u8; 32]>,
}

impl Device {
    /// A device with its key and the certificate its identity issued it.
    pub fn new(key: SigningKey, certificate: Signed) -> Result<Self, EncryptionError> {
        let (identity, device) = certificate_owner(&certificate)?;
        if device != key.public() {
            return Err(EncryptionError::BadCredential);
        }
        Ok(Self {
            #[cfg(any(test, feature = "spoiling"))]
            renews: false,
            #[cfg(any(test, feature = "spoiling"))]
            withholds: false,
            #[cfg(any(test, feature = "spoiling"))]
            spares: vec![],
            #[cfg(any(test, feature = "spoiling"))]
            adds_any: false,
            #[cfg(any(test, feature = "spoiling"))]
            misdirects: None,
            provider: Provider::new().map_err(mls)?,
            key,
            certificate,
            identity,
            verified: Verified::default(),
            names_key: None,
            newest_names_key: None,
            disappears_after: 0,
            profile: Vec::new(),
            token_key: None,
        })
    }

    /// Shows `certificate`, which its identity issued this same device anew,
    /// in what it makes from now on. Another's is refused.
    pub fn set_certificate(&mut self, certificate: Signed) -> Result<(), EncryptionError> {
        if certificate_owner(&certificate)? != (self.identity, self.key.public()) {
            return Err(EncryptionError::BadCredential);
        }
        self.certificate = certificate;
        Ok(())
    }

    /// Carries `key`, the log's first names key, in every body sealed from
    /// now on.
    pub fn carry_names_key(&mut self, key: crate::names::NamesKey) {
        self.names_key = Some(key);
    }

    /// Carries `key`, the log's newest names key where that isn't its first,
    /// in bodies sealed and welcomes made from now on; `None` carries none.
    /// Whoever can open the group's messages learns it, so only a group that
    /// has left out everyone gone since may, and only a welcome judged at a
    /// head no older than that.
    pub fn carry_newest_names_key(&mut self, key: Option<crate::names::NamesKey>) {
        self.newest_names_key = key;
    }

    /// Has bodies sealed from now on say that their message stays for
    /// `seconds`; 0: for good.
    pub fn disappear_after(&mut self, seconds: u32) {
        self.disappears_after = seconds;
    }

    /// Carries `profile`, a member profile, in
    /// bodies sealed from now on; empty carries none.
    pub fn carry_profile(&mut self, profile: Vec<u8>) {
        self.profile = profile;
    }

    /// Carries `key`, the server's token key, in every body sealed from
    /// now on.
    pub fn carry_token_key(&mut self, key: [u8; 32]) {
        self.token_key = Some(key);
    }

    /// Carries none until the next is known.
    pub fn carry_no_token_key(&mut self) {
        self.token_key = None;
    }

    pub fn identity(&self) -> PublicKey {
        self.identity
    }

    pub fn device_key(&self) -> PublicKey {
        self.key.public()
    }

    fn credential(&self) -> CredentialWithKey {
        CredentialWithKey {
            credential: BasicCredential::new(self.certificate.encode_to_vec()).into(),
            signature_key: self.key.public().to_vec().into(),
        }
    }

    /// A fresh key package, for others to add this device to a group.
    pub fn key_package(&self) -> Result<Vec<u8>, EncryptionError> {
        self.build_key_package(false)
    }

    /// A key package marked last resort: its keys stay after a welcome
    /// uses them, so it can add this device to any number of groups. The
    /// server hands it out once the device's other packages are claimed.
    pub fn last_resort_key_package(&self) -> Result<Vec<u8>, EncryptionError> {
        self.build_key_package(true)
    }

    fn build_key_package(&self, last_resort: bool) -> Result<Vec<u8>, EncryptionError> {
        let mut builder = KeyPackage::builder().leaf_node_capabilities(capabilities());
        if last_resort {
            builder = builder.mark_as_last_resort();
        }
        #[cfg(any(test, feature = "spoiling"))]
        if let Some(dates) = spoiling::earlier() {
            builder = builder.key_package_lifetime(dates);
        }
        let bundle = builder
            .build(
                CIPHERSUITE,
                &self.provider,
                &DeviceSigner(&self.key),
                self.credential(),
            )
            .map_err(mls)?;
        MlsMessageOut::from(bundle.key_package().clone())
            .to_bytes()
            .map_err(mls)
    }

    /// The key packages whose secrets this device holds.
    fn packages(&self) -> Result<Vec<KeyPackage>, EncryptionError> {
        let values = self.provider.storage().values.read().expect("store lock");
        values
            .iter()
            .filter(|(key, _)| key.starts_with(b"KeyPackage"))
            .map(|(_, value)| {
                serde_json::from_slice::<KeyPackageBundle>(value)
                    .map(KeyPackageBundle::into_key_package)
                    .map_err(mls)
            })
            .collect()
    }

    /// Whether `reference` names the last-resort package of the newest set
    /// this device made, with its present certificate and after `since`
    /// (seconds): the set a server holds is then one this device can be
    /// added by. One dated after `now` isn't the newest, but from while
    /// this device's clock ran ahead.
    pub fn newest_set_is(
        &self,
        reference: &[u8],
        since: u64,
        now: u64,
    ) -> Result<bool, EncryptionError> {
        let Some(package) = self.newest_last_resort(now)? else {
            return Ok(false);
        };
        Ok(package.life_time().not_before() >= since
            && package.leaf_node().credential() == &self.credential().credential
            && package
                .hash_ref(self.provider.crypto())
                .map_err(mls)?
                .as_slice()
                == reference)
    }

    fn newest_last_resort(&self, now: u64) -> Result<Option<KeyPackage>, EncryptionError> {
        let made = |p: &KeyPackage| p.life_time().not_before();
        let packages = self.packages()?.into_iter();
        let made_by_now = packages.filter(|p| p.last_resort() && made(p) <= now);
        Ok(made_by_now.max_by_key(made))
    }

    /// From when until when (Unix seconds) the newest set of
    /// [`Device::newest_set_is`] is valid.
    pub fn newest_set_dates(&self, now: u64) -> Option<(u64, u64)> {
        let package = self.newest_last_resort(now).ok()??;
        let dates = package.life_time();
        Some((dates.not_before(), dates.not_after()))
    }

    /// Deletes the key packages older than the newest `sets` sets and the
    /// one before them (a set is what was made with one last-resort
    /// package), and those replaced by a newer set before `since`
    /// (seconds). Returns how many went. The newest set and the one before
    /// it always stay.
    pub fn forget_packages(
        &self,
        sets: usize,
        since: u64,
        now: u64,
    ) -> Result<usize, EncryptionError> {
        let packages = self.packages()?;
        let made = |p: &KeyPackage| p.life_time().not_before();
        let started = packages
            .iter()
            .filter(|p| p.last_resort())
            .map(made)
            .collect();
        let Some(oldest) = oldest_kept(started, sets, since, now) else {
            return Ok(0);
        };
        let gone_by = |p: &&KeyPackage| made(p) < oldest || made(p) > now;
        let mut gone = 0;
        for package in packages.iter().filter(gone_by) {
            let reference = package.hash_ref(self.provider.crypto()).map_err(mls)?;
            self.provider
                .storage()
                .delete_key_package(&reference)
                .map_err(mls)?;
            gone += 1;
        }
        Ok(gone)
    }

    /// Starts `channel`'s own group (one channel per group) with this
    /// device alone, at epoch `start` and log head `head`: the group carries
    /// the channel, whose epochs are the group's.
    pub fn create_group(
        &self,
        channel: Id,
        start: u64,
        head: Head,
    ) -> Result<Group, EncryptionError> {
        let mut group = self.build_group(&group_id(channel, start), head)?;
        group.carry(channel, start, start, Vec::new());
        Ok(group)
    }

    /// Starts the group named `name` with this device alone, at group epoch
    /// `start` and log head `head`, carrying no channel yet (see
    /// [`Group::carry`]).
    pub fn create_shared_group(
        &self,
        name: Id,
        start: u64,
        head: Head,
    ) -> Result<Group, EncryptionError> {
        self.build_group(&group_id(name, start), head)
    }

    fn build_group(&self, id: &[u8], head: Head) -> Result<Group, EncryptionError> {
        let mls = MlsGroup::builder()
            .with_group_id(GroupId::from_slice(id))
            .ciphersuite(CIPHERSUITE)
            .with_capabilities(capabilities())
            .with_group_context_extensions(head_extensions(head)?)
            // The tree travels beside the welcome, once (see `Commit::tree`):
            // inside it, every new member's seal would hash the whole tree,
            // so creating a group would grow with the square of its size.
            .use_ratchet_tree_extension(false)
            .build(&self.provider, &DeviceSigner(&self.key), self.credential())
            .map_err(mls)?;
        let mut group = Group::new(mls)?;
        group.keep_epoch_key(&self.provider)?;
        Ok(group)
    }

    /// Joins a channel's own group (one channel per group) from a welcome
    /// and the group's tree: as [`Device::join_shared`], carrying the
    /// channel the group is named by, whose epochs are the group's.
    pub fn join(
        &self,
        welcome: &[u8],
        tree: &[u8],
        readers: impl FnOnce(Head) -> Result<Readers, EncryptionError>,
    ) -> Result<Group, EncryptionError> {
        self.join_at(welcome, tree, None, readers)
    }

    /// As [`Device::join`], with the head the welcome's commit names in its
    /// authenticated data ([`commit_head_hint`]).
    pub fn join_at(
        &self,
        welcome: &[u8],
        tree: &[u8],
        hint: Option<Head>,
        readers: impl FnOnce(Head) -> Result<Readers, EncryptionError>,
    ) -> Result<Group, EncryptionError> {
        let mut group = self.join_shared_at(welcome, tree, hint, readers)?;
        let (name, start) = (group.name, group.start);
        group.carry(name, start, start, Vec::new());
        Ok(group)
    }

    /// Joins a group from a welcome and the group's tree (`Commit::tree`;
    /// empty for a welcome that carries its tree inside), if every member
    /// it lists is entitled at the head the group names, carrying no
    /// channel yet (see [`Group::carry`]). `readers` is asked for that
    /// head. A tree whose hash isn't the one the welcome's group info
    /// commits to is refused, so whoever passes it on can't swap it.
    pub fn join_shared(
        &self,
        welcome: &[u8],
        tree: &[u8],
        readers: impl FnOnce(Head) -> Result<Readers, EncryptionError>,
    ) -> Result<Group, EncryptionError> {
        self.join_shared_at(welcome, tree, None, readers)
    }

    /// As [`Device::join_shared`]. An add-only commit leaves the group
    /// context's head at the last commit that set it, older than the head
    /// the add was judged at; `hint`, the head the commit's authenticated
    /// data names, is taken in its place when newer. The hint is unverified
    /// (a joiner cannot check the signature of a commit from the epoch
    /// before it joined), so it only picks the head this device's own
    /// replay judges every member at: a wrong hint is refused, or names a
    /// head at which every member is entitled.
    ///
    /// Opening a welcome uses up the key package it was made with. Where this
    /// device's replay doesn't know the head, the package stays for as long as
    /// one nobody used: the entry may be on its way, or on the side of a split
    /// log that this device has yet to change to, and the same welcome lets it
    /// in then.
    pub fn join_shared_at(
        &self,
        welcome: &[u8],
        tree: &[u8],
        hint: Option<Head>,
        readers: impl FnOnce(Head) -> Result<Readers, EncryptionError>,
    ) -> Result<Group, EncryptionError> {
        let message =
            MlsMessageIn::tls_deserialize_exact(welcome).map_err(|_| EncryptionError::Malformed)?;
        let MlsMessageBodyIn::Welcome(welcome) = message.extract() else {
            return Err(EncryptionError::Malformed);
        };
        let tree = if tree.is_empty() {
            None
        } else {
            let tree = RatchetTreeIn::tls_deserialize_exact(tree)
                .map_err(|_| EncryptionError::Malformed)?;
            if !tree_keys_fit(tree.nodes()) {
                return Err(EncryptionError::Malformed);
            }
            Some(tree)
        };
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(false)
            .build();
        let used = self.package_opening(&welcome)?;
        // A leaf keeps the lifetime of the key package that added it until its
        // device first commits, which in a quiet channel may be never. It says
        // when a package may be used, not who is a member: that says the log.
        let mut join = StagedWelcome::build_from_welcome(&self.provider, &config, welcome)
            .map_err(|e| match e {
                WelcomeError::NoMatchingKeyPackage => EncryptionError::NotWelcomed,
                e => mls(e),
            })?
            .skip_lifetime_validation();
        // Its signature is checked with the tree.
        let opened = join.processed_welcome();
        let names_keys = opened.unverified_group_info().extensions();
        let names_keys = names_keys.unknown(NAMES_KEYS_EXTENSION).cloned();
        if let Some(tree) = tree {
            join = join.with_ratchet_tree(tree);
        }
        let staged = join.build().map_err(|e| match e {
            WelcomeError::GroupAlreadyExists => EncryptionError::NotWelcomed,
            e => mls(e),
        })?;
        let by = staged.welcome_sender().map_err(mls)?;
        let by = self
            .verified
            .leaf_owner(by.credential(), by.signature_key().as_slice());
        let context_head =
            group_head(staged.group_context().extensions()).ok_or(EncryptionError::UnknownHead)?;
        let head = match hint {
            Some(hint) if hint.sequence >= context_head.sequence => hint,
            _ => context_head,
        };
        let readers = match readers(head) {
            Ok(readers) if readers.head == head => readers,
            Ok(_) | Err(EncryptionError::UnknownHead) => {
                if let Some((reference, package)) = used {
                    (self.provider.storage())
                        .write_key_package(&reference, &package)
                        .map_err(mls)?;
                }
                return Err(EncryptionError::UnknownHead);
            }
            Err(e) => return Err(e),
        };
        check_members(
            &self.verified,
            staged.members().map(|m| (m.credential, m.signature_key)),
            &readers,
        )?;
        let mls = staged.into_group(&self.provider).map_err(mls)?;
        let mut group = Group::new(mls)?;
        // A tree the welcome carried inside is seen only once joined.
        if !tree_keys_fit(group.mls.export_ratchet_tree().nodes()) {
            group.delete(self)?;
            return Err(EncryptionError::Malformed);
        }
        // Else the first commit that renews the keys above can't be read here,
        // though whoever makes it does nothing wrong.
        if !self.holds_its_keys(&group) {
            group.delete(self)?;
            return Err(EncryptionError::KeysWithheld);
        }
        group.head = Some(head);
        group.names_keys = by.ok().zip(names_keys).map(|((by, _), keys)| {
            let one = |which| {
                let mut all = keys.0.chunks_exact(33);
                all.find_map(|k| (k[0] == which).then(|| k[1..].try_into().ok())?)
            };
            WelcomedNamesKeys {
                by,
                first: one(FIRST_NAMES_KEY),
                newest: one(NEWEST_NAMES_KEY),
            }
        });
        group.keep_epoch_key(&self.provider)?;
        Ok(group)
    }

    /// The key package `welcome` opens with, by its reference: the first of
    /// this device's, as OpenMLS takes it.
    fn package_opening(
        &self,
        welcome: &Welcome,
    ) -> Result<Option<(KeyPackageRef, KeyPackageBundle)>, EncryptionError> {
        for secrets in welcome.secrets() {
            let reference = secrets.new_member();
            let package = self.provider.storage().key_package(&reference);
            if let Some(package) = package.map_err(mls)? {
                return Ok(Some((reference, package)));
            }
        }
        Ok(None)
    }

    /// Whether this device holds the key of its own leaf in `group`, and of
    /// every node above it that doesn't say it lacks it: what others seal the
    /// group's next secrets to. MLS leaves it to whoever welcomes a device to
    /// give it those, and OpenMLS takes a welcome that doesn't. A device that
    /// holds them once goes on doing so with every commit it takes.
    pub fn holds_its_keys(&self, group: &Group) -> bool {
        let Some(due) = keys_due(&group.mls) else {
            return false;
        };
        let held: Vec<HeldPair> = (self.provider.storage())
            .encryption_epoch_key_pairs(
                group.mls.group_id(),
                &group.mls.epoch(),
                group.mls.own_leaf_index().u32(),
            )
            .unwrap_or_default();
        let held = held
            .iter()
            .filter_map(|p| p.public_key.tls_serialize_detached().ok());
        let held: BTreeSet<_> = held.collect();
        due.iter().all(|key| held.contains(key))
    }

    /// The names keys this device carries, as a welcome tells them.
    fn names_keys_told(&self) -> Option<Extension> {
        let first = self.names_key.map(|k| (FIRST_NAMES_KEY, k));
        let newest = self.newest_names_key.map(|k| (NEWEST_NAMES_KEY, k));
        let keys = first.into_iter().chain(newest);
        let keys: Vec<u8> = keys.flat_map(|(n, k)| [n].into_iter().chain(k)).collect();
        (!keys.is_empty()).then_some(Extension::Unknown(
            NAMES_KEYS_EXTENSION,
            UnknownExtension(keys),
        ))
    }

    /// Brings a group's membership to `readers`: removes every device no
    /// longer entitled and adds each entitled device whose key package
    /// `key_package` supplies (devices it has none for are left for later).
    /// Returns the commit and, if devices were added, their welcome; or
    /// nothing when the group already matches, unless `always` (a new
    /// group's first commit, which the server must order even when this
    /// device reads alone). The caller sends the commit and, once the
    /// server orders it, calls [`Group::merge_own_commit`].
    pub fn reconcile(
        &self,
        group: &mut Group,
        readers: &Readers,
        key_package: &dyn Fn(&PublicKey) -> Option<Vec<u8>>,
        always: bool,
    ) -> Result<Option<Commit>, EncryptionError> {
        self.reconcile_renewing(group, readers, &Renew::default(), key_package, always)
    }

    /// [`Device::reconcile`], which also takes the devices of `renew` out of
    /// their places in the group and, where `key_package` supplies a package
    /// for one, adds it again in the same commit: an entitled device that may
    /// no longer hold the group's state, so can't read by the place it has.
    /// Never this device, which can't remove itself.
    ///
    /// A member's own commit may put a key into the tree that every member
    /// must take, though it stops others: one nothing can be sealed to fails
    /// their commits, and one that stands there twice keeps out whoever would
    /// join. Whoever commits next takes such a device out, for a later commit
    /// to add by its key package. Where no device's leaf holds the key, this
    /// fails, and only another group helps.
    pub fn reconcile_renewing(
        &self,
        group: &mut Group,
        readers: &Readers,
        renew: &Renew,
        key_package: &dyn Fn(&PublicKey) -> Option<Vec<u8>>,
        always: bool,
    ) -> Result<Option<Commit>, EncryptionError> {
        let mut present = BTreeSet::new();
        let mut removals = Vec::new();
        let mut used = BTreeSet::new();
        let above = parent_keys(&group.mls);
        let parents: BTreeSet<_> = above.iter().cloned().collect();
        let repeated = parents.len() < above.len();
        let mut kept = Vec::new();
        for member in group.mls.members() {
            match self
                .verified
                .leaf_owner(&member.credential, &member.signature_key)
            {
                Ok((identity, device))
                    if readers.devices.get(&device) == Some(&identity)
                        && (device == self.device_key()
                            || !(renew.regardless.contains(&device)
                                || parents.contains(&member.encryption_key))) =>
                {
                    present.insert(device);
                    if device != self.device_key() && renew.if_added.contains(&device) {
                        kept.push((member.index, device, member.encryption_key.clone()));
                    }
                    used.insert(member.encryption_key);
                }
                _ => removals.push(member.index),
            }
        }
        used.extend(parents);
        let usable = |device: &PublicKey, used: &mut BTreeSet<Vec<u8>>| {
            let package = verify_key_package(&self.provider, &key_package(device)?).ok()?;
            let leaf = package.leaf_node();
            let (owner, key) = self
                .verified
                .leaf_owner(leaf.credential(), leaf.signature_key().as_slice())
                .ok()?;
            let theirs = key == *device && readers.devices.get(device) == Some(&owner);
            #[cfg(any(test, feature = "spoiling"))]
            if theirs && self.adds_any {
                return Some(package);
            }
            (theirs && fits_beside(&self.provider, &package, used)).then_some(package)
        };
        let mut adds = Vec::new();
        for (index, device, leaf_key) in kept {
            // Its package may hold the key its leaf does: a last-resort one
            // adds it any number of times.
            used.remove(&leaf_key);
            match usable(&device, &mut used) {
                Some(package) => {
                    removals.push(index);
                    adds.push(package);
                }
                None => _ = used.insert(leaf_key),
            }
        }
        let missing = readers.devices.keys().filter(|d| !present.contains(*d));
        adds.extend(missing.filter_map(|device| usable(device, &mut used)));
        if repeated && !adds.is_empty() {
            return Err(mls("two nodes of the group's tree have the same key"));
        }
        let head_changes = group.head != Some(readers.head);
        if removals.is_empty() && adds.is_empty() && !head_changes && !always {
            return Ok(None);
        }
        let mut built = self.build_commit(group, readers.head, &removals, &adds);
        if built.is_err() {
            let own = group.mls.own_leaf_index();
            let kept = group.mls.members();
            let kept = kept.filter(|m| m.index != own && !removals.contains(&m.index));
            let unusable: Vec<_> = kept
                .filter(|m| !seals_to(&self.provider, &m.encryption_key))
                .map(|m| m.index)
                .collect();
            if !unusable.is_empty() {
                removals.extend(unusable);
                built = self.build_commit(group, readers.head, &removals, &adds);
            }
        }
        let bundle = built?;
        group.pending_head = Some(readers.head);
        let (commit, welcome, _) = bundle.into_messages();
        // The tree the added devices join, as it stands after this commit.
        let tree = match group.mls.pending_commit() {
            Some(staged) if welcome.is_some() => {
                let tree = staged
                    .export_ratchet_tree(self.provider.crypto(), group.mls.export_ratchet_tree())
                    .map_err(mls)?
                    .ok_or(EncryptionError::Malformed)?;
                Some(
                    openmls::prelude::tls_codec::Serialize::tls_serialize_detached(&tree)
                        .map_err(mls)?,
                )
            }
            _ => None,
        };
        Ok(Some(Commit {
            commit: commit.to_bytes().map_err(mls)?,
            welcome: welcome.map(|w| w.to_bytes()).transpose().map_err(mls)?,
            tree,
        }))
    }

    /// Makes the commit that takes `removals` out of `group` and adds `adds`,
    /// and keeps it with the group until the server has ordered it.
    fn build_commit(
        &self,
        group: &mut Group,
        head: Head,
        removals: &[LeafNodeIndex],
        adds: &[KeyPackage],
    ) -> Result<CommitMessageBundle, EncryptionError> {
        // A commit that only adds names its head in its authenticated data
        // and needs no update path; one that removes (which needs a path
        // anyway) or only moves the head sets it in the group context.
        let add_only = removals.is_empty() && !adds.is_empty();
        #[cfg(any(test, feature = "spoiling"))]
        let add_only = add_only && !self.renews;
        let aad = if add_only { head_aad(head) } else { vec![] };
        group.mls.set_aad(aad);
        let builder = (group.mls.commit_builder())
            .consume_proposal_store(false)
            .propose_adds(adds.iter().cloned());
        let builder = if add_only {
            builder
        } else {
            builder
                .propose_removals(removals.iter().copied())
                .propose_group_context_extensions(head_extensions(head)?)
                .map_err(mls)?
        };
        let names_keys = self.names_keys_told();
        let builder = builder.load_psks(self.provider.storage()).map_err(mls)?;
        let builder = builder.create_group_info(false);
        let builder = match names_keys {
            Some(keys) => builder
                .create_group_info_with_extensions([keys])
                .map_err(mls)?,
            None => builder,
        };
        #[cfg(any(test, feature = "spoiling"))]
        let crypto = &spoiling::Spoiling {
            withholds: self.withholds,
            spares: self
                .spares
                .iter()
                .filter_map(|p| spoiling::init_key(p))
                .collect(),
            misdirects: self.misdirects.clone(),
            ..spoiling::Spoiling::of(self)
        };
        #[cfg(not(any(test, feature = "spoiling")))]
        let crypto = self.provider.crypto();
        builder
            .build(
                self.provider.rand(),
                crypto,
                &DeviceSigner(&self.key),
                |_| true,
            )
            .map_err(mls)?
            .stage_commit(&self.provider)
            .map_err(mls)
    }

    /// Applies another member's commit, if the head it names is no older
    /// than the group's, replays in this device's log, and entitles every
    /// device of the resulting group. `readers` must answer only for the
    /// head it is given, never for an older one. Returns the identity whose
    /// device made the commit.
    pub fn process_commit(
        &self,
        group: &mut Group,
        commit: &[u8],
        readers: impl FnOnce(Head) -> Result<Readers, EncryptionError>,
    ) -> Result<PublicKey, EncryptionError> {
        self.judge_commit(group, commit, readers, &mut None)
    }

    /// As [`Self::process_commit`]. `wrong_by` becomes the identity whose
    /// device made a commit refused for the group it leads to, which is wrong
    /// for everybody; it stays `None` where this device may be behind, and
    /// where the commit doesn't show who made it.
    pub fn judge_commit(
        &self,
        group: &mut Group,
        commit: &[u8],
        readers: impl FnOnce(Head) -> Result<Readers, EncryptionError>,
        wrong_by: &mut Option<PublicKey>,
    ) -> Result<PublicKey, EncryptionError> {
        let message =
            MlsMessageIn::tls_deserialize_exact(commit).map_err(|_| EncryptionError::Malformed)?;
        let protocol = message
            .try_into_protocol_message()
            .map_err(|_| EncryptionError::Malformed)?;
        let processed = group
            .mls
            .process_message(&self.provider, protocol)
            .map_err(refused)?;
        // Verified: inside the committer's signature, which OpenMLS checked.
        let aad = processed.aad().to_vec();
        let sender = processed.sender().clone();
        let ProcessedMessageContent::StagedCommitMessage(staged) = processed.into_content() else {
            return Err(EncryptionError::Malformed);
        };
        let Sender::Member(leaf) = sender else {
            return Err(EncryptionError::Malformed);
        };
        let committer = group
            .mls
            .member_at(leaf)
            .ok_or(EncryptionError::Malformed)?;
        let (by, _) = self
            .verified
            .leaf_owner(&committer.credential, &committer.signature_key)?;
        let verdict = (|| {
            let sets_context = staged
                .queued_proposals()
                .any(|p| matches!(p.proposal(), Proposal::GroupContextExtensions(_)));
            // The head is the context's for a commit setting it, else the
            // one an add-only commit names in its authenticated data, else
            // the group's own.
            let head = if sets_context {
                group_head(staged.group_context().extensions())
            } else {
                aad_head(&aad).or(group.head)
            }
            .ok_or(EncryptionError::UnknownHead)?;
            // A commit may not wind the group back to an older head, which
            // would re-admit devices a later entry removed.
            if group
                .head
                .is_some_and(|current| current.sequence > head.sequence)
            {
                return Err(EncryptionError::UnknownHead);
            }
            let readers = readers(head)?;
            if readers.head != head {
                return Err(EncryptionError::UnknownHead);
            }
            check_members(
                &self.verified,
                staged_members(&group.mls, &staged)?.into_iter(),
                &readers,
            )
            .inspect_err(|e| {
                if *e == EncryptionError::NotEntitled {
                    *wrong_by = Some(by);
                }
            })?;
            // None for a commit removing this device, which then never
            // encapsulates in this group again.
            let tree = staged
                .export_ratchet_tree(self.provider.crypto(), group.mls.export_ratchet_tree())
                .map_err(mls)?;
            if tree.is_some_and(|tree| !tree_keys_fit(tree.nodes())) {
                *wrong_by = Some(by);
                return Err(EncryptionError::Malformed);
            }
            Ok(head)
        })();
        // A refused commit leaves the group at its current epoch.
        let head = verdict?;
        let added = group.adds_of(&staged);
        group
            .mls
            .merge_staged_commit(&self.provider, *staged)
            .map_err(mls)?;
        group.head = Some(head);
        group.added = added;
        if group.mls.is_active() {
            group.keep_epoch_key(&self.provider)?;
        }
        Ok(by)
    }

    /// Seals `content` in the channel the group is named by, at its
    /// current epoch: for a channel's own group (one channel per group).
    pub fn seal(
        &self,
        group: &Group,
        content: pb::Content,
        gossip: Option<Signed>,
        now: u64,
    ) -> Result<Vec<u8>, EncryptionError> {
        self.seal_in(group, group.name, content, gossip, now)
    }

    /// Seals `content` in `channel`, which the group carries, at the
    /// channel's current epoch.
    pub fn seal_in(
        &self,
        group: &Group,
        channel: Id,
        content: pb::Content,
        gossip: Option<Signed>,
        now: u64,
    ) -> Result<Vec<u8>, EncryptionError> {
        let mut nonce = [0u8; 16];
        OsRng.fill_bytes(&mut nonce);
        self.seal_once(group, channel, content, gossip, now, nonce)
    }

    /// As [`Device::seal_in`], with the body's nonce given: every try of
    /// one message seals the same nonce, so the message's
    /// [`message_ref`] is the same whichever try the server stored.
    pub fn seal_once(
        &self,
        group: &Group,
        channel: Id,
        content: pb::Content,
        gossip: Option<Signed>,
        now: u64,
        nonce: [u8; 16],
    ) -> Result<Vec<u8>, EncryptionError> {
        let carried = group
            .channels
            .get(&channel)
            .ok_or(EncryptionError::NotCarried(channel))?;
        let epoch = carried
            .epoch_at(group.epoch())
            .ok_or(EncryptionError::NotCarried(channel))?;
        // Its only key here would be one kept from the group it replaces,
        // which devices this group leaves out may hold.
        if group.unformed() {
            return Err(EncryptionError::NoEpochKey(epoch));
        }
        let key = carried
            .first_key(epoch)
            .ok_or(EncryptionError::NoEpochKey(epoch))?;
        // Messages name the channel, not the group, so they open with the
        // keys of whichever group carried the channel when they were sealed.
        let group_id = channel.to_be_bytes().to_vec();
        // What else it says of its sender: their certificate and, in a text of
        // someone who has one, the key of their picture and description.
        let length = |content: pb::Content| {
            pb::SealedBody {
                content: Some(content),
                ..Default::default()
            }
            .encoded_len()
        };
        let mut without = content.clone();
        if let Some(pb::content::Kind::Text(text)) = &mut without.kind {
            text.profile_key = Default::default();
        }
        // With the lengths before them, which can take a byte more too.
        let beside = pb::Sealed {
            device_certificate: Some(self.certificate.clone()),
            ..Default::default()
        }
        .encoded_len()
            + length(content.clone())
            - length(without);
        let body = pb::SealedBody {
            group_id: group_id.clone(),
            epoch,
            sent_at: now,
            content: Some(content),
            gossip,
            nonce: nonce.to_vec(),
            names_key: self.names_key.map(|k| k.to_vec()).unwrap_or_default(),
            profile: crate::member::in_room(&self.profile, beside),
            sealed_profile: Vec::new(),
            token_key: self.token_key.map(|k| k.to_vec()).unwrap_or_default(),
            key_commitment: key_commitment(key).to_vec(),
            newest_names_key: self
                .newest_names_key
                .map(|k| k.to_vec())
                .unwrap_or_default(),
            disappears_after: self.disappears_after,
        };
        let mut sealed = pb::Sealed {
            body: Some(self.key.sign(Purpose::Message, body.encode_to_vec())),
            device_certificate: Some(self.certificate.clone()),
            padding: Vec::new(),
        };
        let padding = padding(sealed.encoded_len()).ok_or(EncryptionError::TooLarge)?;
        sealed.padding = vec![0; padding];
        let mut nonce = [0u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let mark = key_mark(key, &nonce);
        let ciphertext = XChaCha20Poly1305::new(key.as_ref().into())
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &sealed.encode_to_vec(),
                    aad: &envelope_aad(&group_id, epoch),
                },
            )
            .map_err(|_| EncryptionError::BadMessage)?;
        Ok(pb::Envelope {
            group_id,
            epoch,
            nonce: nonce.to_vec(),
            ciphertext,
            key_mark: mark.to_vec(),
        }
        .encode_to_vec())
    }

    /// Asks for history: returns the request to seal and send, and the
    /// secret that opens the answer.
    pub fn keyring_request(&self) -> (KeyringSecret, pb::Content) {
        self.keyring_request_page(None, &[], &[])
    }

    /// Asks for the epoch keys below `before_epoch`: the next page after a
    /// keyring whose oldest epoch was `before_epoch`. A keyring reaching
    /// epoch 0 is the last.
    pub fn keyring_request_before(&self, before_epoch: u64) -> (KeyringSecret, pb::Content) {
        self.keyring_request_page(Some(before_epoch), &[], &[])
    }

    /// Asks for the keys of `epochs` (at most [`MAX_EPOCHS_ASKED`]), and for
    /// those below `before_epoch`; without either, for the newest. From any
    /// reader but the members in `not_from`, whose keyrings offered keys that
    /// failed to open history ([`Group::vouchers`]).
    pub fn keyring_request_for(
        &self,
        before_epoch: Option<u64>,
        epochs: &[u64],
        not_from: &[PublicKey],
    ) -> (KeyringSecret, pb::Content) {
        self.keyring_request_page(before_epoch, epochs, not_from)
    }

    fn keyring_request_page(
        &self,
        before_epoch: Option<u64>,
        epochs: &[u64],
        not_from: &[PublicKey],
    ) -> (KeyringSecret, pb::Content) {
        let secret = x25519_dalek::StaticSecret::random_from_rng(OsRng);
        let public = x25519_dalek::PublicKey::from(&secret);
        let content = pb::Content {
            kind: Some(pb::content::Kind::KeyringRequest(pb::KeyringRequest {
                seal_key: public.as_bytes().to_vec(),
                before_epoch,
                not_from: not_from.iter().map(|m| m.as_bytes().to_vec()).collect(),
                for_names: false,
                epochs: epochs.to_vec(),
            })),
        };
        (KeyringSecret(secret), content)
    }

    /// Answers an opened keyring request with the keys this device holds of
    /// the epochs it names and, where it names none or a `before_epoch` too,
    /// with the newest below that, [`MAX_KEYRING_KEYS`] in all, if `readers` (this device's own replay) lets
    /// the requester's identity read history and lists its device, and lets
    /// this device's own identity read history (the requester refuses keys
    /// from anyone else). A device holding none of those, or whose identity
    /// the request names in `not_from`, answers nothing
    /// ([`EncryptionError::NothingToShare`]), so another reader answers
    /// instead. As with
    /// [`Group::open_live`], nothing is answered while the group's head is
    /// older than `newest`, the newest replayed entry that changes who can
    /// view the channel.
    pub fn answer_keyring(
        &self,
        group: &Group,
        request: &Opened,
        readers: &Readers,
        newest: u64,
    ) -> Result<pb::Content, EncryptionError> {
        if group.head().is_none_or(|head| head.sequence < newest) {
            return Err(EncryptionError::BehindLog);
        }
        let Some(pb::content::Kind::KeyringRequest(ask)) = &request.content.kind else {
            return Err(EncryptionError::Malformed);
        };
        if readers.devices.get(&request.device) != Some(&request.identity)
            || !readers.history.contains(&request.identity)
            || !readers.history.contains(&self.identity())
        {
            return Err(EncryptionError::NotEntitled);
        }
        if ask
            .not_from
            .iter()
            .any(|m| m.as_slice() == self.identity().as_bytes())
        {
            return Err(EncryptionError::NothingToShare);
        }
        let seal_key: [u8; 32] = ask
            .seal_key
            .as_slice()
            .try_into()
            .map_err(|_| EncryptionError::Malformed)?;
        let keys = group
            .channels
            .get(&request.channel)
            .map(|c| &c.keys)
            .ok_or(EncryptionError::NotCarried(request.channel))?;
        let keyring = keyring_page(keys, &ask.epochs, ask.before_epoch);
        if keyring.keys.is_empty() {
            return Err(EncryptionError::NothingToShare);
        }
        Ok(pb::Content {
            kind: Some(pb::content::Kind::KeyringDelivery(pb::KeyringDelivery {
                device_key: request.device.to_vec(),
                request_seal_key: seal_key.to_vec(),
                sealed_keyring: sealed_box::seal(
                    KEYRING_LABEL,
                    &seal_key,
                    &keyring.encode_to_vec(),
                ),
            })),
        })
    }

    /// Whether this device answers `request`, opened and answerable by
    /// [`Device::answer_keyring`], though another device holds its claim.
    /// Only a request asked again after keys failed, naming members in
    /// `not_from`, is: the server can't see the names inside the sealed
    /// request, so a member named there whose client ignores them can
    /// claim it first. Then the [`UNCLAIMED_ANSWERS`] devices ranked first
    /// by SHA-256(seal key ‖ device key), among the devices `readers` lets
    /// read history other than the requester's and those of the members
    /// named, answer it anyway, at once. They may be offline: the client
    /// has every other reader answer later if none did.
    pub fn answers_claimed_request(&self, request: &Opened, readers: &Readers) -> bool {
        let Some(pb::content::Kind::KeyringRequest(ask)) = &request.content.kind else {
            return false;
        };
        if ask.not_from.is_empty() {
            return false;
        }
        let rank = |device: &PublicKey| -> [u8; 32] {
            Sha256::new()
                .chain_update(&ask.seal_key)
                .chain_update(device.as_bytes())
                .finalize()
                .into()
        };
        let mine = self.key.public();
        let my_rank = rank(&mine);
        let ahead = readers
            .devices
            .iter()
            .filter(|(device, identity)| {
                **device != request.device
                    && **device != mine
                    && readers.history.contains(*identity)
                    && !ask
                        .not_from
                        .iter()
                        .any(|m| m.as_slice() == identity.as_bytes())
            })
            .filter(|(device, _)| rank(device) < my_rank)
            .count();
        ahead < UNCLAIMED_ANSWERS
    }

    /// Takes the epoch keys from a delivery answering this device's
    /// request, sent by a device whose identity `readers` (this device's
    /// replay) lets read history, as candidates: each is tried when a
    /// message of its epoch is opened, and held for good only once
    /// [`Group::open_history`] opens one with it, since any reader can
    /// send a wrong key. A delivery never replaces a key the group holds.
    /// Answers how many keys were new.
    pub fn accept_keyring(
        &self,
        group: &mut Group,
        secret: &KeyringSecret,
        delivery: &Opened,
        readers: &Readers,
    ) -> Result<usize, EncryptionError> {
        let taken = self.accept_keyring_page(group, secret, delivery, readers)?;
        Ok(taken.added)
    }

    /// [`Device::accept_keyring`], answering what the page brought.
    pub fn accept_keyring_page(
        &self,
        group: &mut Group,
        secret: &KeyringSecret,
        delivery: &Opened,
        readers: &Readers,
    ) -> Result<KeyringTaken, EncryptionError> {
        let Some(pb::content::Kind::KeyringDelivery(d)) = &delivery.content.kind else {
            return Err(EncryptionError::Malformed);
        };
        if readers.devices.get(&delivery.device) != Some(&delivery.identity)
            || !readers.history.contains(&delivery.identity)
        {
            return Err(EncryptionError::NotEntitled);
        }
        let public = x25519_dalek::PublicKey::from(&secret.0);
        if d.device_key != self.key.public().to_vec() || d.request_seal_key != public.as_bytes() {
            return Err(EncryptionError::Malformed);
        }
        let keyring =
            sealed_box::open(KEYRING_LABEL, &secret.0, &d.sealed_keyring).map_err(|e| match e {
                sealed_box::Unopened::Short => EncryptionError::Malformed,
                sealed_box::Unopened::Failed => EncryptionError::BadMessage,
            })?;
        let keyring =
            pb::Keyring::decode(keyring.as_slice()).map_err(|_| EncryptionError::Malformed)?;
        // Only history: a key for the channel's current epoch or a later
        // one is this device's own to derive. Before the channel's segment
        // starts, keys are taken, and each gives way as its epoch is
        // derived.
        let now = group.channel_epoch(delivery.channel);
        let carried = group
            .channels
            .get_mut(&delivery.channel)
            .ok_or(EncryptionError::NotCarried(delivery.channel))?;
        // A page ends early only where the next epoch's keys didn't fit.
        let full = keyring.keys.len() + MAX_HELD > MAX_KEYRING_KEYS;
        let mut taken = KeyringTaken::default();
        if full {
            // Those asked for by epoch come before the page, which goes down.
            taken.reached = keyring.keys.last().map_or(0, |k| k.epoch);
        }
        for k in keyring.keys {
            let key: [u8; 32] = k
                .key
                .as_slice()
                .try_into()
                .map_err(|_| EncryptionError::Malformed)?;
            if now.is_some_and(|now| k.epoch >= now) {
                continue;
            }
            if carried.offer(k.epoch, delivery.identity, key) {
                taken.added += 1;
                taken.epochs.insert(k.epoch);
            }
        }
        Ok(taken)
    }

    /// The whole MLS store, for the caller to keep encrypted at rest.
    pub fn export_store(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        let values = self.provider.storage().values.read().expect("store lock");
        values.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// Restores a store exported by [`Device::export_store`].
    pub fn import_store(&self, entries: Vec<(Vec<u8>, Vec<u8>)>) {
        let mut values = self.provider.storage().values.write().expect("store lock");
        values.extend(entries);
    }

    /// Drops all the store holds of a group that doesn't load, so that a
    /// welcome to one of its id can be joined.
    pub fn forget_group(&self, group_id: &[u8]) {
        let Ok(named) = serde_json::to_vec(&GroupId::from_slice(group_id)) else {
            return;
        };
        let mut values = self.provider.storage().values.write().expect("store lock");
        values.retain(|key, _| !key.windows(named.len()).any(|part| part == named));
    }

    /// Whether what the store holds of `group_id` reads as what it is. The
    /// store panics on some of it instead of saying so (as of
    /// openmls_memory_storage 0.6), so those are read here first.
    fn store_reads(&self, group_id: &GroupId) -> bool {
        const VERSION: [u8; 2] = 1u16.to_be_bytes();
        type Reads = fn(&[u8]) -> bool;
        let once: [(&[u8], Reads); 5] = [
            (b"Tree", |v| {
                serde_json::from_slice::<openmls::treesync::TreeSync>(v).is_ok()
            }),
            (b"GroupContext", |v| {
                serde_json::from_slice::<GroupContext>(v).is_ok()
            }),
            (b"InterimTranscriptHash", |v| {
                serde_json::from_slice::<openmls::group::InterimTranscriptHash>(v).is_ok()
            }),
            (b"ConfirmationTag", |v| {
                serde_json::from_slice::<ConfirmationTag>(v).is_ok()
            }),
            (b"OwnLeafNodes", |v| {
                serde_json::from_slice::<Vec<Vec<u8>>>(v).is_ok()
            }),
        ];
        let Ok(named) = serde_json::to_vec(group_id) else {
            return false;
        };
        let values = self.provider.storage().values.read().expect("store lock");
        let at = |label: &[u8], key: &[u8]| values.get(&[label, key, &VERSION].concat());
        // One that isn't there makes no group, or stands for none.
        let whole = once
            .iter()
            .all(|(label, reads)| at(label, &named).is_none_or(|value| reads(value)));
        let queued = match at(b"ProposalQueueRefs", &named) {
            Some(refs) => serde_json::from_slice::<Vec<Vec<u8>>>(refs).is_ok_and(|refs| {
                refs.iter().all(|r| {
                    let key = [b"[", named.as_slice(), b",", r, b"]"].concat();
                    at(b"QueuedProposal", &key).is_some()
                })
            }),
            None => true,
        };
        let keys_of = [b"EpochKeyPairs", named.as_slice()].concat();
        let mut keys = values.iter().filter(|(key, _)| key.starts_with(&keys_of));
        whole && queued && keys.all(|(_, value)| key_pairs_read(value))
    }

    /// Loads a group from the store, with the channels it carried and
    /// their keys, kept beside it ([`Group::carried`]), and its head
    /// ([`Group::head`]). With no head kept (`None`) the group takes its
    /// context's, which is older than its own when its last commit only
    /// added devices.
    pub fn load_group(
        &self,
        group_id: &[u8],
        carried: Vec<CarriedChannel>,
        head: Option<Head>,
    ) -> Result<Group, EncryptionError> {
        let group_id = GroupId::from_slice(group_id);
        if !self.store_reads(&group_id) {
            return Err(EncryptionError::Malformed);
        }
        let mls = MlsGroup::load(self.provider.storage(), &group_id)
            .map_err(mls)?
            .ok_or(EncryptionError::Malformed)?;
        // OpenMLS takes the place it saved as this device's for granted.
        let own = |leaf: &LeafNode| leaf.signature_key().as_slice() == self.key.public().to_vec();
        if mls.is_active() && !mls.own_leaf_node().is_some_and(own) {
            return Err(EncryptionError::Malformed);
        }
        let mut group = Group::new(mls)?;
        if head.is_some() {
            group.head = head;
        }
        group.refresh_epoch_key(&self.provider)?;
        for c in carried {
            group.carry(c.channel, c.channel_start, c.group_start, c.keys);
        }
        Ok(group)
    }
}

/// Whether `value` holds the keys a group's store has for an epoch, a list
/// of openmls's `EncryptionKeyPair`, which it keeps to itself.
fn key_pairs_read(value: &[u8]) -> bool {
    let Ok(pairs) = serde_json::from_slice::<Vec<serde_json::Value>>(value) else {
        return false;
    };
    pairs.into_iter().all(|mut pair| {
        let mut key = |of: &str| pair.get_mut(of)?.get_mut("key").map(|k| k.take());
        let public = key("public_key").map(serde_json::from_value::<HpkePublicKey>);
        let private = key("private_key").map(serde_json::from_value::<HpkePrivateKey>);
        matches!((public, private), (Some(Ok(_)), Some(Ok(_))))
    })
}

/// Every leaf (credential, signature key) a staged commit leaves in the
/// group, and every leaf it installs.
fn staged_members(
    group: &MlsGroup,
    staged: &StagedCommit,
) -> Result<Vec<(Credential, Vec<u8>)>, EncryptionError> {
    let removed: BTreeSet<LeafNodeIndex> = staged
        .remove_proposals()
        .map(|p| p.remove_proposal().removed())
        .collect();
    let mut members: Vec<_> = group
        .members()
        .filter(|m| !removed.contains(&m.index))
        .map(|m| (m.credential, m.signature_key))
        .collect();
    let leaves = staged
        .add_proposals()
        .map(|add| add.add_proposal().key_package().leaf_node().clone())
        .chain(
            staged
                .update_proposals()
                .map(|u| u.update_proposal().leaf_node().clone()),
        )
        .chain(staged.update_path_leaf_node().cloned());
    // A leaf replaced by an update or the committer's path appears in both
    // its old and new form; both must be entitled.
    for leaf in leaves {
        members.push((
            leaf.credential().clone(),
            leaf.signature_key().as_slice().to_vec(),
        ));
    }
    Ok(members)
}

fn verify_key_package(provider: &Provider, bytes: &[u8]) -> Result<KeyPackage, EncryptionError> {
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
fn leaf_key(leaf: &LeafNode) -> Option<Vec<u8>> {
    let encoded = leaf.encryption_key().tls_serialize_detached().ok()?;
    let key = HpkePublicKey::tls_deserialize_exact(encoded).ok()?;
    Some(key.as_slice().to_vec())
}

/// A key pair that OpenMLS keeps for a group's epoch: the public half.
#[derive(serde::Serialize, serde::Deserialize)]
struct HeldPair {
    public_key: openmls::treesync::EncryptionKey,
}

impl openmls_traits::storage::Entity<{ openmls_traits::storage::CURRENT_VERSION }> for HeldPair {}
impl openmls_traits::storage::traits::HpkeKeyPair<{ openmls_traits::storage::CURRENT_VERSION }>
    for HeldPair
{
}

/// The encoded public keys whose private halves this device should hold in
/// `group`: its leaf's, and those above it that don't list it as unmerged
/// (RFC 9420, 7.5 and 7.9). `None` for a tree that can't be read.
fn keys_due(group: &MlsGroup) -> Option<Vec<Vec<u8>>> {
    let own = group.own_leaf_index().u32();
    let tree = group.export_ratchet_tree();
    // OpenMLS lists only the filled nodes: which places those are, only the
    // encoded tree tells. Leaves stand at even ones, each parent between its
    // children.
    let encoded = tree.tls_serialize_detached().ok()?;
    let encoded = VLBytes::tls_deserialize_exact(&encoded).ok()?;
    let mut rest = encoded.as_slice();
    let mut nodes = tree.nodes();
    let mut there = BTreeMap::new();
    let mut place = 0u32;
    while let Some((filled, after)) = rest.split_first() {
        rest = after;
        if *filled == 1 {
            let node = nodes.next()?;
            rest = rest.get(node.tls_serialized_len()..)?;
            there.insert(place, node);
        }
        place += 1;
    }
    let mut at = own * 2;
    let Some(Node::LeafNode(leaf)) = there.get(&at) else {
        return None;
    };
    let mut due = vec![leaf.encryption_key().tls_serialize_detached().ok()?];
    let mut level = 0;
    while (1 << level) < place {
        at = (at | (1 << level)) & !(1 << (level + 1));
        level += 1;
        let Some(Node::ParentNode(parent)) = there.get(&at) else {
            continue;
        };
        let encoded = parent.tls_serialize_detached().ok()?;
        let (key, mut rest) =
            encoded.split_at_checked(ENCODED_KEY_SIZE_BYTES + HPKE_PUBLIC_KEY_BYTES)?;
        VLBytes::tls_deserialize(&mut rest).ok()?;
        let unmerged = Vec::<u32>::tls_deserialize(&mut rest).ok()?;
        if !unmerged.contains(&own) {
            due.push(key.to_vec());
        }
    }
    Some(due)
}

/// The keys of a group's nodes above its leaves.
fn parent_keys(group: &MlsGroup) -> Vec<Vec<u8>> {
    let tree = group.export_ratchet_tree();
    let encoded = tree.parents().map(|p| p.tls_serialize_detached().ok());
    let keys = encoded.filter_map(|bytes| {
        let mut bytes = bytes?.into_iter().skip(ENCODED_KEY_SIZE_BYTES);
        Some(bytes.by_ref().take(HPKE_PUBLIC_KEY_BYTES).collect())
    });
    keys.collect()
}

/// Whether something can be sealed to `key`: one of the right length may
/// still be none.
fn seals_to(provider: &Provider, key: &[u8]) -> bool {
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
fn fits_beside(provider: &Provider, package: &KeyPackage, used: &mut BTreeSet<Vec<u8>>) -> bool {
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

/// The devices [`Device::reconcile_renewing`] adds anew.
#[derive(Clone, Debug, Default)]
pub struct Renew {
    /// Taken out also where they can't be added again yet.
    pub regardless: BTreeSet<PublicKey>,
    /// Left where they are unless this commit adds them again.
    pub if_added: BTreeSet<PublicKey>,
}

/// A commit to send, and the welcome for the devices it adds with the
/// tree they join (sent once beside the welcome, not inside it).
#[derive(Debug)]
pub struct Commit {
    pub commit: Vec<u8>,
    pub welcome: Option<Vec<u8>>,
    pub tree: Option<Vec<u8>>,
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

/// The secret half of a keyring request; used once.
pub struct KeyringSecret(x25519_dalek::StaticSecret);

impl KeyringSecret {
    /// Whether `delivery` says it answers this secret's request, whether or
    /// not it holds anything that can be used.
    pub fn asked_for(&self, delivery: &pb::KeyringDelivery) -> bool {
        x25519_dalek::PublicKey::from(&self.0).as_bytes() == delivery.request_seal_key.as_slice()
    }
}

/// One device's view of a group: the text channels it carries, each with
/// the keys this device holds for it by channel epoch (those of earlier
/// groups of the channel included).
pub struct Group {
    mls: MlsGroup,
    /// The group's name: in a group of one channel, the channel.
    name: Id,
    start: u64,
    /// The current epoch's key, from which each carried channel's key is
    /// derived; none in a replacing group's first
    /// epoch, which seals nothing.
    epoch_key: Option<Zeroizing<[u8; 32]>>,
    channels: BTreeMap<Id, Carried>,
    /// Channels that moved to another group, while commits made before they
    /// did may still come ([`Group::leave`]), each by the entry that moved
    /// it too: one may leave, come back and leave again.
    leaving: BTreeMap<(Id, u64), Leaving>,
    /// A key a keyring offered became one held ([`Group::took_offered`]).
    took_offered: bool,
    /// Device certificates of its members and of the messages opened so far.
    verified: Verified,
    /// The log head the group was last committed under: set by the last
    /// commit, from its group context or, for an add-only commit, its
    /// authenticated data. Kept beside the MLS state.
    head: Option<Head>,
    /// The head this device's own commit, not yet merged, names.
    pending_head: Option<Head>,
    /// What the welcome it was joined by told, until taken.
    names_keys: Option<WelcomedNamesKeys>,
    /// The devices its last commit added, if it was applied here.
    added: BTreeSet<PublicKey>,
}

/// The names keys a welcome told ([`Group::take_names_keys`]).
pub struct WelcomedNamesKeys {
    /// The member whose device made it.
    pub by: PublicKey,
    /// The log's first, as far as its maker says.
    pub first: Option<crate::names::NamesKey>,
    /// Its newest, where that is another.
    pub newest: Option<crate::names::NamesKey>,
}

/// A channel a group carries: its current segment, where channel epoch
/// `channel_start` is group epoch `group_start`, and its keys.
struct Carried {
    channel_start: u64,
    group_start: u64,
    /// The keys held for each epoch, never an empty list, confirmed ones
    /// first: the one this device derived, or keys that opened a message
    /// of their epoch. The first is the one sealed under and kept when
    /// the channel moves. A member answering a keyring may send a wrong
    /// key and seal a message of its own under it while the epoch is
    /// current, so a key it vouches for stands beside the right one
    /// rather than in its place.
    keys: BTreeMap<u64, Vec<Held>>,
    /// Keys other members' keyrings offered for epochs, not yet shown to
    /// open a message of their epoch, each with the identity that offered
    /// it: tried after the held keys, never kept across a restart or
    /// passed on.
    candidates: BTreeMap<u64, Vec<Candidate>>,
}

/// A channel on its way out of the group, and its keys at the epochs reached
/// since it is, until they are taken.
struct Leaving {
    place: LeavingChannel,
    keys: Vec<HeldKey>,
}

/// A channel that left a group at log entry `until`: the epochs the group
/// reached under an older head were still the channel's, counted from its
/// segment. Holds no secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeavingChannel {
    pub channel: Id,
    pub channel_start: u64,
    pub group_start: u64,
    pub until: u64,
}

/// A key held for an epoch.
struct Held {
    key: Zeroizing<[u8; 32]>,
    /// The members whose keyring offered the key, while only messages they
    /// signed have opened with it; empty (confirmed) once a message signed
    /// by anyone else has, and for a key this device derived.
    vouched_by: Vec<PublicKey>,
    /// Kept from a version that didn't record who vouched for a key
    /// ([`HeldKey::unchecked`]), or in doubt since ([`Group::doubt_keys`]):
    /// the member whose message first opens with it then vouches for it, and
    /// it stays so until another's does.
    unchecked: bool,
}

impl Held {
    /// Whether no keyring is known to have offered it: this device derived it,
    /// or a message showed it to be right.
    fn is_own(&self) -> bool {
        self.vouched_by.is_empty() || self.unchecked
    }

    fn confirmed(key: [u8; 32]) -> Self {
        Self {
            key: Zeroizing::new(key),
            vouched_by: Vec::new(),
            unchecked: false,
        }
    }

    fn is_confirmed(&self) -> bool {
        self.vouched_by.is_empty() && !self.unchecked
    }
}

/// A key a keyring offered for an epoch, and who offered it.
struct Candidate {
    from: PublicKey,
    key: Zeroizing<[u8; 32]>,
}

/// Which of an epoch's keys opened a message.
#[derive(Clone, Copy)]
enum KeyUsed {
    Held(usize),
    Candidate(usize),
}

/// The most keys held for one epoch, and offered by one sender for one
/// epoch: the right key, and a few that members vouched for, at most one
/// unconfirmed key per member.
const MAX_HELD: usize = 4;

/// The most keys held as candidates for one epoch: a newcomer's request
/// is answered by a few readers, each sending up to [`MAX_HELD`] keys.
const MAX_CANDIDATES: usize = 8;

impl Carried {
    /// The key sealed under at `epoch`, and kept when the channel moves.
    fn first_key(&self, epoch: u64) -> Option<&Zeroizing<[u8; 32]>> {
        self.keys
            .get(&epoch)
            .and_then(|held| held.first())
            .map(|h| &h.key)
    }

    /// Holds `k` as kept elsewhere: a key held already is confirmed if `k`
    /// is. An unconfirmed key is held only while fewer than [`MAX_HELD`]
    /// are and no other unconfirmed key the same member vouches for is; a
    /// confirmed one, when [`MAX_HELD`] are, takes an unconfirmed key's
    /// place.
    fn keep(&mut self, k: HeldKey) {
        let confirmed = k.is_confirmed();
        let held = self.keys.entry(k.epoch).or_default();
        let new = Held {
            key: Zeroizing::new(k.key),
            vouched_by: k.vouched_by,
            unchecked: k.unchecked,
        };
        if let Some(h) = held.iter_mut().find(|h| h.key == new.key) {
            if confirmed {
                *h = new;
            }
        } else if !confirmed {
            let by_same = |h: &Held| !h.is_own() && h.vouched_by == new.vouched_by;
            let crowded = !new.is_own() && held.iter().any(by_same);
            if held.len() < MAX_HELD && !crowded {
                held.push(new);
            }
        } else if held.len() < MAX_HELD {
            held.push(new);
        } else if let Some(last) = held.iter().rposition(|h| !h.is_confirmed()) {
            held[last] = new;
        }
        held.sort_by_key(|h| !h.is_confirmed());
        if held.is_empty() {
            self.keys.remove(&k.epoch);
        }
    }

    /// Holds each of `keys` as [`Carried::keep`] does.
    fn keep_all(&mut self, keys: Vec<HeldKey>) {
        for k in keys {
            self.keep(k);
        }
    }

    /// Every key held, confirmed ones first within each epoch.
    fn held_keys(&self) -> Vec<HeldKey> {
        self.keys
            .iter()
            .flat_map(|(&epoch, held)| {
                held.iter().map(move |h| HeldKey {
                    epoch,
                    key: *h.key,
                    vouched_by: h.vouched_by.clone(),
                    unchecked: h.unchecked,
                })
            })
            .collect()
    }

    /// Holds `key`, offered by `from`, as a candidate for `epoch`, beside
    /// others' up to [`MAX_CANDIDATES`] in all and [`MAX_HELD`] from one
    /// sender. Room is made from the sender's own oldest offer, else from
    /// the oldest offer of whoever offered most, never by taking a
    /// sender's only one. True if the key is new here.
    fn offer(&mut self, epoch: u64, from: PublicKey, key: [u8; 32]) -> bool {
        if self
            .keys
            .get(&epoch)
            .is_some_and(|held| held.iter().any(|h| *h.key == key))
        {
            return false;
        }
        let candidates = self.candidates.entry(epoch).or_default();
        if candidates.iter().any(|c| *c.key == key) {
            return false;
        }
        let count = |of: &PublicKey| candidates.iter().filter(|c| c.from == *of).count();
        let evict = if count(&from) >= MAX_HELD {
            Some(from)
        } else if candidates.len() >= MAX_CANDIDATES {
            candidates
                .iter()
                .map(|c| (count(&c.from), c.from))
                .max_by_key(|(n, _)| *n)
                .filter(|(n, _)| *n > 1)
                .map(|(_, sender)| sender)
        } else {
            None
        };
        if let Some(sender) = evict {
            let oldest = candidates
                .iter()
                .position(|c| c.from == sender)
                .expect("a sender counted holds an offer");
            candidates.remove(oldest);
        } else if candidates.len() >= MAX_CANDIDATES {
            return false;
        }
        candidates.push(Candidate {
            from,
            key: Zeroizing::new(key),
        });
        true
    }

    /// A message of `epoch` signed by `signer` opened with key `used`. A
    /// candidate is held from then on (unconfirmed, only while the member
    /// who offered it holds no other unconfirmed key for the epoch; when
    /// [`MAX_HELD`] are held, only if this message confirms it, in an
    /// unconfirmed key's place), and a held key is confirmed once a
    /// message signed by anyone but who vouched for it opens (an unchecked
    /// key is vouched for by the signer of the first that opens), but only by
    /// a message stored at the epoch its envelope names
    /// (`in_its_epoch`): one a member sends later naming an old epoch
    /// proves nothing. Only a message whose signed body commits to the key
    /// (`committed`) confirms it: without that a member holding the right
    /// key could seal another member's signed body again under a wrong
    /// one. Others vouch as the signer's own would. True if a candidate is
    /// held now.
    fn opened_with(
        &mut self,
        epoch: u64,
        used: KeyUsed,
        signer: &PublicKey,
        in_its_epoch: bool,
        committed: bool,
    ) -> bool {
        if !in_its_epoch {
            return false;
        }
        let offered = matches!(used, KeyUsed::Candidate(_));
        let index = match used {
            KeyUsed::Held(index) => index,
            KeyUsed::Candidate(index) => {
                let Some(from) = self
                    .candidates
                    .get(&epoch)
                    .and_then(|c| c.get(index))
                    .map(|c| c.from)
                else {
                    return false;
                };
                let held = self.keys.get(&epoch).map(Vec::as_slice).unwrap_or_default();
                let full = held.len() >= MAX_HELD;
                if from == *signer || !committed {
                    // Held unconfirmed: at most one such key per member, so
                    // keys one member vouches for never crowd out another's.
                    if full || held.iter().any(|h| h.vouched_by == [from]) {
                        // Still tried, as a candidate.
                        return false;
                    }
                } else if full {
                    // Confirmed at once: takes an unconfirmed key's place.
                    let Some(last) = held.iter().rposition(|h| !h.is_confirmed()) else {
                        return false;
                    };
                    self.keys.get_mut(&epoch).expect("full").remove(last);
                }
                let candidates = self.candidates.get_mut(&epoch).expect("looked up above");
                let candidate = candidates.remove(index);
                if candidates.is_empty() {
                    self.candidates.remove(&epoch);
                }
                let held = self.keys.entry(epoch).or_default();
                held.push(Held {
                    key: candidate.key,
                    vouched_by: vec![candidate.from],
                    unchecked: false,
                });
                held.len() - 1
            }
        };
        let Some(held) = self.keys.get_mut(&epoch) else {
            return false;
        };
        if let Some(h) = held.get_mut(index) {
            if h.unchecked && h.vouched_by.is_empty() {
                h.vouched_by = vec![*signer];
            } else if committed && !h.vouched_by.contains(signer) {
                h.vouched_by.clear();
                h.unchecked = false;
            }
        }
        held.sort_by_key(|h| !h.is_confirmed());
        offered
    }

    /// The channel's epoch at group epoch `epoch`; `None` before the
    /// segment starts.
    fn epoch_at(&self, epoch: u64) -> Option<u64> {
        epoch
            .checked_sub(self.group_start)
            .and_then(|n| self.channel_start.checked_add(n))
    }
}

/// A channel a group carries, as kept beside the stored group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CarriedChannel {
    pub channel: Id,
    pub channel_start: u64,
    pub group_start: u64,
    /// Every key held, confirmed ones first within each epoch.
    pub keys: Vec<HeldKey>,
}

/// A key held for a channel epoch, and the members who vouched for it:
/// none once confirmed. Keys move between groups, devices and restarts in
/// this form, so a key only its sender vouched for is never taken as
/// confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldKey {
    pub epoch: u64,
    pub key: [u8; 32],
    pub vouched_by: Vec<PublicKey>,
    /// Kept by a version that didn't record who vouched for a key, which
    /// may have taken a member's wrong key as its own: not confirmed until
    /// messages signed by two members open with it.
    pub unchecked: bool,
}

impl HeldKey {
    /// `key` for `epoch`, confirmed: one this device derived, or that
    /// opened a message of its epoch signed by someone who didn't vouch
    /// for it.
    pub fn confirmed(epoch: u64, key: [u8; 32]) -> Self {
        Self {
            epoch,
            key,
            vouched_by: Vec::new(),
            unchecked: false,
        }
    }

    /// `key` for `epoch`, kept by a version that didn't record who vouched
    /// for it.
    pub fn unchecked(epoch: u64, key: [u8; 32]) -> Self {
        Self {
            unchecked: true,
            ..Self::confirmed(epoch, key)
        }
    }

    pub fn is_confirmed(&self) -> bool {
        self.vouched_by.is_empty() && !self.unchecked
    }
}

/// A message that opened and whose signature verified.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    /// The channel it was sealed in.
    pub channel: Id,
    pub identity: PublicKey,
    pub device: PublicKey,
    pub epoch: u64,
    pub sent_at: u64,
    pub content: pb::Content,
    pub gossip: Option<Signed>,
    /// SHA-256 of the envelope as stored ([`envelope_hash`]): what a
    /// thread's replies and a pin list name the message by.
    pub id: [u8; 32],
    /// SHA-256 of the signed body. Only the sender can make another (the
    /// body holds a random nonce), so a copy relayed again in a new
    /// envelope, or with the envelope's framing changed, keeps it: what
    /// shows a message once.
    pub body_id: [u8; 32],
    /// The body's nonce, which every try of one send shares.
    pub nonce: Vec<u8>,
    /// The names key the sender's body carried, if 32 bytes.
    pub names_key: Option<crate::names::NamesKey>,
    /// The log's newest names key where that isn't the first, likewise.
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

impl Group {
    fn new(mls: MlsGroup) -> Result<Self, EncryptionError> {
        let id = mls.group_id().as_slice();
        let (name, start) = parse_group_id(id).ok_or(EncryptionError::Malformed)?;
        Ok(Self {
            name,
            start,
            epoch_key: None,
            channels: BTreeMap::new(),
            leaving: BTreeMap::new(),
            took_offered: false,
            verified: Verified::default(),
            head: group_head(mls.extensions()),
            pending_head: None,
            names_keys: None,
            added: BTreeSet::new(),
            mls,
        })
    }

    /// The group's name: in a group of one channel, the channel.
    pub fn name(&self) -> Id {
        self.name
    }

    /// Carries `channel` from group epoch `group_start` on, where its
    /// epoch is `channel_start`, with `keys` it held before (a key already
    /// held is kept). Its key at the current epoch is derived at once if
    /// the segment has started. Carrying a channel again replaces its
    /// segment and keeps its keys.
    pub fn carry(&mut self, channel: Id, channel_start: u64, group_start: u64, keys: Vec<HeldKey>) {
        let carried = self.channels.entry(channel).or_insert(Carried {
            channel_start,
            group_start,
            keys: BTreeMap::new(),
            candidates: BTreeMap::new(),
        });
        carried.channel_start = channel_start;
        carried.group_start = group_start;
        carried.keep_all(keys);
        self.derive_channel_keys();
    }

    /// Stops carrying `channel` (it moved to another group): returns
    /// every key held for it, for the group that carries it next.
    pub fn uncarry(&mut self, channel: Id) -> Option<Vec<HeldKey>> {
        self.leaving.retain(|&(c, _), _| c != channel);
        self.channels.remove(&channel).map(|c| c.held_keys())
    }

    /// As [`Group::uncarry`], for a channel this device still reads, which
    /// moved at log entry `until`: its keys at epochs reached from now on by
    /// commits made under an older head come with [`Group::take_left`].
    pub fn leave(&mut self, channel: Id, until: u64) -> Option<Vec<HeldKey>> {
        let c = self.channels.remove(&channel)?;
        let place = LeavingChannel {
            channel,
            channel_start: c.channel_start,
            group_start: c.group_start,
            until,
        };
        let keys = Vec::new();
        self.leaving
            .insert((channel, until), Leaving { place, keys });
        Some(c.held_keys())
    }

    /// Gives the keys of a channel on its way out from the current epoch on,
    /// this one's included, as [`Group::leave`] does.
    pub fn follow_leaving(&mut self, place: LeavingChannel) {
        let keys = Vec::new();
        self.leaving
            .insert((place.channel, place.until), Leaving { place, keys });
        self.derive_channel_keys();
    }

    /// The channels on their way out. The group's first commit under the head
    /// that moved one, or a later head, ends it. Not stored with the group:
    /// one loaded again is told of them anew.
    pub fn leaving(&self) -> impl Iterator<Item = LeavingChannel> {
        self.leaving.values().map(|l| l.place)
    }

    /// Takes the keys of the channels on their way out, at the epochs
    /// reached since they were last taken. Unchecked: a commit under an
    /// older head may be ordered once the channel's next group runs, and
    /// its epoch is then none of the channel's.
    pub fn take_left(&mut self) -> Vec<(Id, Vec<HeldKey>)> {
        let head = self.head.map_or(0, |h| h.sequence);
        let mut taken = Vec::new();
        self.leaving.retain(|&(channel, _), l| {
            if !l.keys.is_empty() {
                taken.push((channel, std::mem::take(&mut l.keys)));
            }
            l.place.until > head
        });
        taken
    }

    /// The channel epoch `channel`'s segment here starts at.
    pub fn segment_start(&self, channel: Id) -> Option<u64> {
        self.channels.get(&channel).map(|c| c.channel_start)
    }

    /// Whether a key another member's keyring offered became one this group
    /// holds since this was last asked: only then is it kept across a
    /// restart.
    pub fn took_offered(&mut self) -> bool {
        std::mem::take(&mut self.took_offered)
    }

    /// The channels the group carries.
    pub fn channels(&self) -> Vec<Id> {
        self.channels.keys().copied().collect()
    }

    /// `channel`'s epoch now; `None` unless the group carries it and its
    /// segment has started.
    pub fn channel_epoch(&self, channel: Id) -> Option<u64> {
        self.channels.get(&channel)?.epoch_at(self.epoch())
    }

    /// Every carried channel with its segment and keys, for the caller to
    /// keep beside the stored group ([`Device::load_group`]).
    pub fn carried(&self) -> Vec<CarriedChannel> {
        self.channels
            .iter()
            .map(|(&channel, c)| CarriedChannel {
                channel,
                channel_start: c.channel_start,
                group_start: c.group_start,
                keys: c.held_keys(),
            })
            .collect()
    }

    /// Derives each carried channel's key at the current epoch from the
    /// epoch key, before any key held for that epoch: a key this device seals
    /// under is never one another device chose. Of those only this device's own
    /// stay, of an earlier group, and what a message showed to be right: a server
    /// put back to a backup counts on from before.
    fn derive_channel_keys(&mut self) {
        let Some(epoch_key) = &self.epoch_key else {
            return;
        };
        let epoch = self.start + self.mls.epoch().as_u64();
        for (&channel, carried) in &mut self.channels {
            let Some(channel_epoch) = carried.epoch_at(epoch) else {
                continue;
            };
            let own = Held::confirmed(channel_key(epoch_key, channel));
            let held = carried.keys.entry(channel_epoch).or_default();
            held.retain(|h| h.is_own() && h.key != own.key);
            held.insert(0, own);
            held.truncate(MAX_HELD);
            carried.candidates.remove(&channel_epoch);
        }
        let head = self.head.map_or(0, |h| h.sequence);
        for (&(channel, _), l) in &mut self.leaving {
            let Some(since) = epoch.checked_sub(l.place.group_start) else {
                continue;
            };
            let Some(channel_epoch) = l.place.channel_start.checked_add(since) else {
                continue;
            };
            if head < l.place.until && l.keys.iter().all(|k| k.epoch != channel_epoch) {
                let key = channel_key(epoch_key, channel);
                l.keys.push(HeldKey::unchecked(channel_epoch, key));
            }
        }
    }

    /// This device's leaf index in the group.
    pub fn own_leaf(&self) -> u32 {
        self.mls.own_leaf_index().u32()
    }

    /// The names keys told by the welcome this device joined by, once.
    pub fn take_names_keys(&mut self) -> Option<WelcomedNamesKeys> {
        self.names_keys.take()
    }

    pub fn group_id(&self) -> &[u8] {
        self.mls.group_id().as_slice()
    }

    /// The epoch this group started at: in a group of one channel, the
    /// channel's.
    pub fn start(&self) -> u64 {
        self.start
    }

    /// The group's epoch: its start plus its MLS epoch; in a group of one
    /// channel, the channel's epoch.
    pub fn epoch(&self) -> u64 {
        self.start + self.mls.epoch().as_u64()
    }

    /// Takes the keys of an earlier group of the channel the group is
    /// named by, keeping any this group holds already: for a group of one
    /// channel.
    pub fn adopt_keys(&mut self, keys: Vec<HeldKey>) {
        self.adopt_channel_keys(self.name, keys);
    }

    /// Takes keys of `channel` held elsewhere (an earlier group, a key
    /// change), keeping any this group holds already. Nothing, unless the
    /// group carries the channel.
    pub fn adopt_channel_keys(&mut self, channel: Id, keys: Vec<HeldKey>) {
        let Some(carried) = self.channels.get_mut(&channel) else {
            return;
        };
        carried.keep_all(keys);
    }

    /// The group went on where it shouldn't have, so others may hold other
    /// keys for the same epochs: until messages open with those held, they
    /// stand for no epoch ([`HeldKey::unchecked`]).
    pub fn doubt_keys(&mut self) {
        let carried = self.channels.values_mut();
        for held in carried.flat_map(|c| c.keys.values_mut()).flatten() {
            held.unchecked |= held.is_confirmed();
        }
    }

    /// The log head the group was last committed under.
    pub fn head(&self) -> Option<Head> {
        self.head
    }

    /// Takes the head of this device's own commit, sent before a restart
    /// and not yet merged, from its bytes.
    pub fn expect_own_commit(&mut self, commit: &[u8]) {
        self.pending_head = commit_head_hint(commit);
    }

    /// Whether this device is still in the group.
    pub fn is_active(&self) -> bool {
        self.mls.is_active()
    }

    /// The (identity, device) of every member.
    pub fn members(&self) -> Vec<(PublicKey, PublicKey)> {
        let verified = &self.verified;
        self.mls
            .members()
            .filter_map(|m| verified.leaf_owner(&m.credential, &m.signature_key).ok())
            .collect()
    }

    /// The devices the last commit applied here added, also those it took out
    /// first. Nothing else tells that: added by its last-resort package, a
    /// device has the leaf it had.
    pub fn added(&self) -> &BTreeSet<PublicKey> {
        &self.added
    }

    fn adds_of(&self, staged: &StagedCommit) -> BTreeSet<PublicKey> {
        let leaves = staged.add_proposals().filter_map(|add| {
            let leaf = add.add_proposal().key_package().leaf_node();
            let key = leaf.signature_key().as_slice();
            self.verified.leaf_owner(leaf.credential(), key).ok()
        });
        leaves.map(|(_, device)| device).collect()
    }

    /// The keys of the channel the group is named by: for a group of one
    /// channel.
    pub fn epoch_keys(&self) -> Vec<HeldKey> {
        self.channel_keys(self.name)
    }

    /// Every key held for `channel`, confirmed ones first within each
    /// epoch, each with who vouched for it.
    pub fn channel_keys(&self, channel: Id) -> Vec<HeldKey> {
        self.channels
            .get(&channel)
            .map(Carried::held_keys)
            .unwrap_or_default()
    }

    /// Whether a key of `channel` is held, or was offered, for `epoch`: one
    /// to try on a message of that epoch.
    pub fn has_key_for(&self, channel: Id, epoch: u64) -> bool {
        self.channels
            .get(&channel)
            .is_some_and(|c| c.keys.contains_key(&epoch) || c.candidates.contains_key(&epoch))
    }

    /// Whether a confirmed key of `channel` is held for `epoch`
    /// ([`HeldKey::vouched_by`]): a message of that epoch that fails to
    /// open with it is no sign of a wrong key.
    pub fn holds_confirmed_key(&self, channel: Id, epoch: u64) -> bool {
        self.channels
            .get(&channel)
            .and_then(|c| c.keys.get(&epoch))
            .is_some_and(|held| held.iter().any(Held::is_confirmed))
    }

    /// The members whose keyrings offered the keys of `channel` held or
    /// offered for `epoch` that no message signed by anyone else has
    /// confirmed: who a request asked again after they fail names, so
    /// that another reader answers it.
    pub fn vouchers(&self, channel: Id, epoch: u64) -> BTreeSet<PublicKey> {
        let Some(c) = self.channels.get(&channel) else {
            return BTreeSet::new();
        };
        let held = c.keys.get(&epoch).into_iter().flatten();
        let offered = c.candidates.get(&epoch).into_iter().flatten();
        held.flat_map(|h| h.vouched_by.iter().copied())
            .chain(offered.map(|c| c.from))
            .collect()
    }

    /// The epoch of `channel` since which this device holds every key, or
    /// was offered one: where a request for older keys starts. It may hold
    /// older ones still, from before a time the group went on without it.
    pub fn keys_unbroken_since(&self, channel: Id) -> Option<u64> {
        let c = self.channels.get(&channel)?;
        let held = |e: &u64| c.keys.contains_key(e) || c.candidates.contains_key(e);
        let newest = c.epoch_at(self.epoch()).filter(held).or_else(|| {
            let newest = [c.keys.keys().next_back(), c.candidates.keys().next_back()];
            newest.into_iter().flatten().max().copied()
        })?;
        (0..=newest).rev().take_while(held).last()
    }

    /// Applies this device's own commit once the server has ordered it.
    pub fn merge_own_commit(&mut self, device: &Device) -> Result<(), EncryptionError> {
        let pending = self.mls.pending_commit();
        self.added = pending.map(|c| self.adds_of(c)).unwrap_or_default();
        self.mls
            .merge_pending_commit(&device.provider)
            .map_err(mls)?;
        // A commit setting the context names its head there.
        self.head = self
            .pending_head
            .take()
            .into_iter()
            .chain(group_head(self.mls.extensions()))
            .max_by_key(|h| h.sequence);
        self.keep_epoch_key(&device.provider)
    }

    /// Removes a group this device started whose first commit lost the
    /// race to another device's, so the winner's welcome to the same group
    /// id can be joined.
    pub fn delete(mut self, device: &Device) -> Result<(), EncryptionError> {
        self.mls.delete(device.provider.storage()).map_err(mls)
    }

    /// Drops this device's own commit that the server refused.
    pub fn discard_own_commit(&mut self, device: &Device) -> Result<(), EncryptionError> {
        self.pending_head = None;
        self.mls
            .clear_pending_commit(device.provider.storage())
            .map_err(mls)
    }

    /// Whether the group replaces another and has made no commit yet.
    fn unformed(&self) -> bool {
        self.start > 0 && self.mls.epoch().as_u64() == 0
    }

    /// Takes the new epoch's key and each carried channel's key from it.
    fn keep_epoch_key(&mut self, provider: &Provider) -> Result<(), EncryptionError> {
        self.refresh_epoch_key(provider)?;
        self.derive_channel_keys();
        Ok(())
    }

    fn refresh_epoch_key(&mut self, provider: &Provider) -> Result<(), EncryptionError> {
        self.epoch_key = None;
        // A replacing group's first epoch holds only
        // its creator and shares its epoch with the group it replaces: it
        // gets no key, so nothing is sealed there.
        if !self.mls.is_active() || self.unformed() {
            return Ok(());
        }
        let key = self
            .mls
            .export_secret(provider.crypto(), EPOCH_KEY_LABEL, &[], 32)
            .map_err(mls)?;
        let key: [u8; 32] = key.try_into().map_err(|_| EncryptionError::Malformed)?;
        self.epoch_key = Some(Zeroizing::new(key));
        Ok(())
    }

    /// Opens a message as it arrives: only while the group's head is no
    /// older than `newest`, the sequence of the newest entry in this
    /// device's replay that changes who can view the channel; only at the
    /// group's current epoch; and only from a device in the group now. A
    /// device removed from the group, still sealing at its last epoch, is
    /// refused here, and so is every message while the removal's commit has
    /// not landed. The server accepts a message only at the group's stored
    /// epoch, but a commit ordered right after one may be applied here before
    /// it arrives: such an honest message is refused too, with
    /// [`EncryptionError::StaleEpoch`], and the caller looks whether its
    /// sender is still a member with that device. And only one that says which
    /// key it is sealed with ([`is_marked`]).
    pub fn open_live(&self, envelope: &[u8], newest: u64) -> Result<Opened, EncryptionError> {
        if self.head().is_none_or(|head| head.sequence < newest) {
            return Err(EncryptionError::BehindLog);
        }
        if !is_marked(envelope) {
            return Err(EncryptionError::Malformed);
        }
        let opened = self.open(envelope)?;
        if Some(opened.epoch) != self.channel_epoch(opened.channel) {
            return Err(EncryptionError::StaleEpoch(opened.epoch));
        }
        // Only the sender's own leaf is checked, so the cost does not grow
        // with the group.
        let owner = self
            .mls
            .members()
            .find(|m| m.signature_key == opened.device.as_bytes().as_slice())
            .and_then(|m| {
                self.verified
                    .leaf_owner(&m.credential, &m.signature_key)
                    .ok()
            });
        if owner != Some((opened.identity, opened.device)) {
            return Err(EncryptionError::NotEntitled);
        }
        Ok(opened)
    }

    /// Opens a stored message sealed at any epoch this device holds a key
    /// of, as history. A key a keyring offered is tried too, but is held
    /// only by [`Group::open_history`].
    pub fn open(&self, envelope: &[u8]) -> Result<Opened, EncryptionError> {
        self.open_with(envelope).map(|(opened, _, _)| opened)
    }

    /// As [`Group::open`], for a message the server stored at channel
    /// epoch `stored_epoch`, which it stamps itself: a key a keyring
    /// offered that opens a message stored at the epoch its envelope
    /// names, the signature verifying, is held from then on (kept across
    /// a restart and passed on), and a held key is confirmed by such a
    /// message signed by someone other than who vouched for it
    /// ([`HeldKey::vouched_by`]) whose signed body commits to that key
    /// ([`key_commitment`]).
    pub fn open_history(
        &mut self,
        envelope: &[u8],
        stored_epoch: u64,
    ) -> Result<Opened, EncryptionError> {
        let (opened, used, committed) = self.open_with(envelope)?;
        if let Some(carried) = self.channels.get_mut(&opened.channel) {
            self.took_offered |= carried.opened_with(
                opened.epoch,
                used,
                &opened.identity,
                stored_epoch == opened.epoch,
                committed,
            );
        }
        Ok(opened)
    }

    /// Opens a message stored at `stored_epoch` with `key`, which member
    /// `from` told ([`pb::KeysTold`]), if the envelope is marked as that key's.
    /// It is held from then on as an offered one would be
    /// ([`Group::open_history`]), or, where those that vouch for it have no
    /// room, not at all. Whose message it is only its own signature says.
    pub fn open_told(
        &mut self,
        envelope: &[u8],
        stored_epoch: u64,
        key: &[u8; 32],
        from: PublicKey,
    ) -> Result<Opened, EncryptionError> {
        let id = envelope_hash(envelope);
        let (envelope, channel) = envelope_read(envelope)?;
        if envelope.key_mark.is_empty() || envelope.epoch != stored_epoch {
            return Err(EncryptionError::BadMessage);
        }
        let (plaintext, _) = opened_by(&envelope, key).ok_or(EncryptionError::BadMessage)?;
        let opened = self.checked(id, &envelope, channel, &plaintext)?;
        let carried = self
            .channels
            .get_mut(&channel)
            .ok_or(EncryptionError::NotCarried(channel))?;
        let held = carried
            .keys
            .get(&stored_epoch)
            .map_or(&[][..], Vec::as_slice);
        let used = match held.iter().position(|h| *h.key == *key) {
            Some(index) => KeyUsed::Held(index),
            // Each of those opened a message already.
            None if held.len() >= MAX_HELD => return Ok(opened),
            None => {
                let offered = carried.candidates.entry(stored_epoch).or_default();
                offered.retain(|c| *c.key != *key);
                offered.push(Candidate {
                    from,
                    key: Zeroizing::new(*key),
                });
                KeyUsed::Candidate(offered.len() - 1)
            }
        };
        let took = carried.opened_with(stored_epoch, used, &opened.identity, true, true);
        self.took_offered |= took;
        if !took && let Some(offered) = carried.candidates.get_mut(&stored_epoch) {
            offered.retain(|c| *c.key != *key);
            if offered.is_empty() {
                carried.candidates.remove(&stored_epoch);
            }
        }
        Ok(opened)
    }

    /// The keys of `channel` at `epoch` that no keyring is known to have
    /// offered: this device's own, and those a message showed to be right.
    pub fn own_keys(&self, channel: Id, epoch: u64) -> Vec<EpochKey> {
        let carried = self.channels.get(&channel);
        let held = carried.and_then(|c| c.keys.get(&epoch));
        held.into_iter()
            .flatten()
            .filter(|h| h.is_own())
            .map(|h| *h.key)
            .collect()
    }

    /// All keys held of `channel` at `epoch`, whoever vouches for them.
    pub fn keys_at(&self, channel: Id, epoch: u64) -> Vec<EpochKey> {
        let held = self.channels.get(&channel).and_then(|c| c.keys.get(&epoch));
        held.into_iter().flatten().map(|h| *h.key).collect()
    }

    /// The key this group itself gives `channel` now, and its epoch.
    pub fn key_now(&self, channel: Id) -> Option<(u64, EpochKey)> {
        let epoch = self.channel_epoch(channel)?;
        let key = channel_key(self.epoch_key.as_deref()?, channel);
        Some((epoch, key))
    }

    /// Whether `key` is held of `channel` at `epoch`, whoever vouches for it.
    pub fn holds_key(&self, channel: Id, epoch: u64, key: &EpochKey) -> bool {
        let carried = self.channels.get(&channel);
        let held = carried.and_then(|c| c.keys.get(&epoch));
        held.is_some_and(|held| held.iter().any(|h| *h.key == *key))
    }

    /// The key held of `channel` at `epoch` that a told one, or a text asked for,
    /// is by its `nonce` and `mark` ([`crate::told::MARK`]).
    pub fn key_told(&self, channel: Id, epoch: u64, nonce: &[u8], mark: &[u8]) -> Option<EpochKey> {
        let held = self.channels.get(&channel)?.keys.get(&epoch)?;
        let marked = |h: &&Held| crate::told::is_mark_of(mark, &h.key, nonce);
        held.iter().find(marked).map(|h| *h.key)
    }

    /// The key held of `channel` at `epoch` that sealed an envelope with this
    /// `nonce` and `mark`.
    pub fn key_marked(
        &self,
        channel: Id,
        epoch: u64,
        nonce: &[u8],
        mark: &[u8],
    ) -> Option<EpochKey> {
        let held = self.channels.get(&channel)?.keys.get(&epoch)?;
        let sealed = |h: &&Held| key_mark(&h.key, nonce) == *mark;
        held.iter().find(sealed).map(|h| *h.key)
    }

    /// The opened message, which of its epoch's keys opened it, and
    /// whether its signed body commits to that key ([`key_commitment`]).
    fn open_with(&self, envelope: &[u8]) -> Result<(Opened, KeyUsed, bool), EncryptionError> {
        let id = envelope_hash(envelope);
        let (envelope, channel, plaintext, used, committed) = self.decrypt(envelope)?;
        let opened = self.checked(id, &envelope, channel, &plaintext)?;
        Ok((opened, used, committed))
    }

    /// The message in `plaintext`, once its signatures say that it is of this
    /// envelope's channel and epoch.
    fn checked(
        &self,
        id: [u8; 32],
        envelope: &pb::Envelope,
        channel: Id,
        plaintext: &[u8],
    ) -> Result<Opened, EncryptionError> {
        let checked = verify_sealed_by(plaintext, &self.verified)?;
        // The signature covers the group and epoch, so a member cannot
        // replay another's message into another group or epoch.
        if checked.channel != channel || checked.epoch != envelope.epoch {
            return Err(EncryptionError::BadMessage);
        }
        Ok(Opened {
            channel,
            identity: checked.identity,
            device: checked.device,
            epoch: checked.epoch,
            sent_at: checked.sent_at,
            content: checked.content,
            gossip: checked.gossip,
            id,
            body_id: checked.body_id,
            nonce: checked.nonce,
            names_key: checked.names_key,
            newest_names_key: checked.newest_names_key,
            profile: checked.profile,
            sealed_profile: checked.sealed_profile,
            token_key: checked.token_key,
            disappears_after: checked.disappears_after,
        })
    }

    /// A stored message's plaintext, its `Sealed` exactly as sealed, for a
    /// report: a moderator checks its signature with [`verify_sealed`].
    pub fn sealed_plaintext(&self, envelope: &[u8]) -> Result<Vec<u8>, EncryptionError> {
        Ok(self.decrypt(envelope)?.2)
    }

    /// The envelope, its channel and plaintext, opened with each key held
    /// for its epoch in turn, then each candidate; which key opened it; and
    /// whether the body inside commits to that key ([`opened_by`]). With neither held nor candidate key for the epoch,
    /// [`EncryptionError::NoEpochKey`]; with keys that all fail,
    /// [`EncryptionError::BadMessage`].
    fn decrypt(
        &self,
        envelope: &[u8],
    ) -> Result<(pb::Envelope, Id, Vec<u8>, KeyUsed, bool), EncryptionError> {
        let (envelope, channel) = envelope_read(envelope)?;
        let carried = self
            .channels
            .get(&channel)
            .ok_or(EncryptionError::BadMessage)?;
        let held = carried
            .keys
            .get(&envelope.epoch)
            .map_or(&[][..], Vec::as_slice);
        let candidates = carried
            .candidates
            .get(&envelope.epoch)
            .map_or(&[][..], Vec::as_slice);
        if held.is_empty() && candidates.is_empty() {
            return Err(EncryptionError::NoEpochKey(envelope.epoch));
        }
        if envelope.nonce.len() != 24 {
            return Err(EncryptionError::Malformed);
        }
        let open = |key: &[u8; 32]| opened_by(&envelope, key);
        let opened = held
            .iter()
            .enumerate()
            .find_map(|(i, h)| open(&h.key).map(|(p, c)| (p, KeyUsed::Held(i), c)))
            .or_else(|| {
                candidates
                    .iter()
                    .enumerate()
                    .find_map(|(i, c)| open(&c.key).map(|(p, m)| (p, KeyUsed::Candidate(i), m)))
            });
        let (plaintext, used, committed) = opened.ok_or(EncryptionError::BadMessage)?;
        Ok((envelope, channel, plaintext, used, committed))
    }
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
fn verify_sealed_by(sealed: &[u8], senders: &Verified) -> Result<VerifiedSealed, EncryptionError> {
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

/// The most epoch keys one keyring carries: with the largest gossiped
/// entry and the sealing around it, a keyring always fits a sealed message.
pub const MAX_KEYRING_KEYS: usize = 800;

/// The most devices that answer at once a keyring request asked again whose
/// claim another device holds ([`Device::answers_claimed_request`]), and
/// never every reader.
pub const UNCLAIMED_ANSWERS: usize = 2;

/// The most epochs one keyring request names.
pub const MAX_EPOCHS_ASKED: usize = 64;

/// The keys of `epochs`, then, where there are none or `before` is set, those
/// of the newest epochs below that (none: no bound), at most
/// [`MAX_KEYRING_KEYS`] in all, no epoch split across pages. For each epoch, its
/// confirmed keys, else every key held: a requester tries each, so a
/// wrong one a member vouched for is passed on only beside the right one,
/// until the right one is confirmed. The first for each epoch is the one
/// a requester that takes one key per epoch keeps.
fn keyring_page(
    keys: &BTreeMap<u64, Vec<Held>>,
    epochs: &[u64],
    before: Option<u64>,
) -> pb::Keyring {
    let named: BTreeSet<u64> = epochs.iter().take(MAX_EPOCHS_ASKED).copied().collect();
    let below = match before {
        Some(below) => below,
        None if epochs.is_empty() => u64::MAX,
        None => 0,
    };
    let of = |epoch: &u64| keys.get_key_value(epoch);
    let rest = keys
        .range(..below)
        .rev()
        .filter(|(e, _)| !named.contains(e));
    let mut page = Vec::new();
    for (&epoch, held) in named.iter().rev().filter_map(of).chain(rest) {
        let confirmed = held.iter().any(Held::is_confirmed);
        let served: Vec<_> = held
            .iter()
            .filter(|h| !confirmed || h.is_confirmed())
            .map(|h| pb::EpochKey {
                epoch,
                key: h.key.to_vec(),
            })
            .collect();
        if page.len() + served.len() > MAX_KEYRING_KEYS {
            break;
        }
        page.extend(served);
    }
    pb::Keyring { keys: page }
}

/// A channel's key at a group epoch: HKDF-Expand(epoch key,
/// "moose.v1 channel-key" || channel id, 32).
fn channel_key(epoch_key: &[u8; 32], channel: Id) -> [u8; 32] {
    let hk = hkdf::Hkdf::<Sha256>::from_prk(epoch_key).expect("a 32-byte key is a SHA-256 PRK");
    let mut info = CHANNEL_KEY_LABEL.to_vec();
    info.extend_from_slice(&channel.to_be_bytes());
    let mut key = [0u8; 32];
    hk.expand(&info, &mut key)
        .expect("32 bytes is within HKDF-SHA-256's output");
    key
}

/// What a message's signed body carries to name the channel key it was
/// sealed under: HKDF-Expand(key, "moose.v1 key-commitment", 32). It
/// gives nothing of the key away.
pub fn key_commitment(key: &[u8; 32]) -> [u8; 32] {
    let hk = hkdf::Hkdf::<Sha256>::from_prk(key).expect("a 32-byte key is a SHA-256 PRK");
    let mut commitment = [0u8; 32];
    hk.expand(KEY_COMMITMENT_LABEL, &mut commitment)
        .expect("32 bytes is within HKDF-SHA-256's output");
    commitment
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

/// An envelope and the channel it names.
fn envelope_read(envelope: &[u8]) -> Result<(pb::Envelope, Id), EncryptionError> {
    let envelope = pb::Envelope::decode(envelope).map_err(|_| EncryptionError::Malformed)?;
    let channel = <[u8; 8]>::try_from(envelope.group_id.as_slice())
        .map(u64::from_be_bytes)
        .map_err(|_| EncryptionError::BadMessage)?;
    Ok((envelope, channel))
}

/// Whether an envelope is marked with its key, as all are but what apps up to
/// 0.17.2 sealed ([`pb::Envelope::key_mark`]).
pub fn is_marked(envelope: &[u8]) -> bool {
    pb::Envelope::decode(envelope).is_ok_and(|e| !e.key_mark.is_empty())
}

/// What `key` opens the envelope to, and whether the body inside commits to
/// that key. One the envelope isn't marked as sealed with opens nothing, nor
/// one while the body commits to another, or to none in a marked one: the
/// cipher does not bind its key, so one ciphertext can be made to open under
/// two keys.
fn opened_by(envelope: &pb::Envelope, key: &[u8; 32]) -> Option<(Vec<u8>, bool)> {
    let marked =
        envelope.key_mark.is_empty() || envelope.key_mark == key_mark(key, &envelope.nonce);
    if !marked || envelope.nonce.len() != 24 {
        return None;
    }
    let plaintext = XChaCha20Poly1305::new(key.into())
        .decrypt(
            XNonce::from_slice(&envelope.nonce),
            Payload {
                msg: &envelope.ciphertext,
                aad: &envelope_aad(&envelope.group_id, envelope.epoch),
            },
        )
        .ok()?;
    match committed_key(&plaintext) {
        None => (envelope.key_mark.is_empty()).then_some((plaintext, false)),
        Some(c) if c == key_commitment(key) => Some((plaintext, true)),
        Some(_) => None,
    }
}

/// The key commitment a `Sealed`'s body carries, read before its
/// signature is checked (the caller checks it after): `None` for a body
/// that carries none (sealed by 0.4.0 or earlier) or that doesn't
/// decode, which the signature check then refuses; any value not 32
/// bytes long commits to no key.
fn committed_key(sealed: &[u8]) -> Option<[u8; 32]> {
    let signed = pb::Sealed::decode(sealed).ok()?.body?;
    let body = pb::SealedBody::decode(signed.body.as_slice()).ok()?;
    if body.key_commitment.is_empty() {
        return None;
    }
    Some(body.key_commitment.as_slice().try_into().unwrap_or([0; 32]))
}

/// The SHA-256 of an envelope's bytes as stored: what a thread's
/// replies and a pin list name a message by, beside its server id, so a
/// server answering the id with another envelope is caught.
pub fn envelope_hash(envelope: &[u8]) -> [u8; 32] {
    Sha256::digest(envelope).into()
}

fn envelope_aad(group_id: &[u8], epoch: u64) -> Vec<u8> {
    let mut aad = ENVELOPE_CONTEXT.to_vec();
    aad.extend_from_slice(group_id);
    aad.extend_from_slice(&epoch.to_be_bytes());
    aad
}

mod assignment;
pub use assignment::{
    Assignment, AssignmentChange, GroupMode, NamesMismatch, Placement, SharedGroup, committer_order,
};

#[cfg(any(test, feature = "spoiling"))]
pub mod spoiling;
#[cfg(test)]
mod tests;

/// Of sets of key packages made at `started`, the oldest to keep: the one
/// before the newest `sets`, or the first replaced before `since` if that
/// is newer; None to keep all. A set counts from when it was replaced, not
/// made: until then the server handed it out, and what was sealed to it
/// while this device was away for longer is still to be opened. One dated
/// after `now` was made while this device's clock ran ahead: older than
/// all others, or it would push out the set the server holds.
fn oldest_kept(mut started: Vec<u64>, sets: usize, since: u64, now: u64) -> Option<u64> {
    started.retain(|made| *made <= now);
    started.sort_unstable_by(|a, b| b.cmp(a));
    let replaced = started.iter().position(|made| *made < since);
    let kept = replaced.map_or(sets, |newest_too_old| sets.min(newest_too_old + 1));
    started.get(kept).copied()
}

/// Measures the operations whose cost grows with group size, in a group
/// of `size` devices: committing a removal, applying it as another member,
/// and committing an add (its welcome carries the whole ratchet tree);
/// then another member applying `later_adds` more adds in a row, as a
/// device back after others joined does. `now_ms` reads a clock in
/// milliseconds (the platform's own, so this runs in WebAssembly too).
#[doc(hidden)]
pub fn benchmark(
    size: usize,
    later_adds: usize,
    now_ms: &dyn Fn() -> f64,
) -> Result<Benchmark, EncryptionError> {
    let started = now_ms();
    let devices: Vec<Device> = (0..size + 1 + later_adds)
        .map(|_| {
            let (identity, device) = (SigningKey::generate(), SigningKey::generate());
            let certificate =
                crate::identity::issue_device_certificate(&identity, device.public(), "bench", 0);
            Device::new(device, certificate)
        })
        .collect::<Result<_, _>>()?;
    let mut readers = Readers {
        head: Head {
            sequence: 1,
            hash: [1; 32],
        },
        devices: devices[..size]
            .iter()
            .map(|d| (d.device_key(), d.identity()))
            .collect(),
        history: BTreeSet::new(),
    };
    let packages: BTreeMap<PublicKey, Vec<u8>> = devices
        .iter()
        .map(|d| Ok((d.device_key(), d.key_package()?)))
        .collect::<Result<_, EncryptionError>>()?;
    let lookup = |d: &PublicKey| packages.get(d).cloned();
    let (first, second) = (&devices[0], &devices[1]);
    let created = now_ms();
    let mut group = first.create_group(1, 0, readers.head)?;
    let commit = first
        .reconcile(&mut group, &readers, &lookup, false)?
        .ok_or(EncryptionError::Malformed)?;
    group.merge_own_commit(first)?;
    let welcome = commit.welcome.ok_or(EncryptionError::Malformed)?;
    let tree = commit.tree.ok_or(EncryptionError::Malformed)?;
    let create_ms = now_ms() - created;
    let create_bytes = [commit.commit.len(), welcome.len(), tree.len()];
    let setup_ms = now_ms() - started;
    let started = now_ms();
    let mut joined = second.join(&welcome, &tree, |_| Ok(readers.clone()))?;
    let join_ms = now_ms() - started;

    let mut step = |readers: &Readers| -> Result<(f64, f64), EncryptionError> {
        let started = now_ms();
        let commit = first
            .reconcile(&mut group, readers, &lookup, false)?
            .ok_or(EncryptionError::Malformed)?;
        group.merge_own_commit(first)?;
        let commit_ms = now_ms() - started;
        let started = now_ms();
        second.process_commit(&mut joined, &commit.commit, |_| Ok(readers.clone()))?;
        Ok((commit_ms, now_ms() - started))
    };
    readers.devices.remove(&devices[size - 1].device_key());
    readers.head = Head {
        sequence: 2,
        hash: [2; 32],
    };
    let (remove_ms, process_ms) = step(&readers)?;
    readers
        .devices
        .insert(devices[size].device_key(), devices[size].identity());
    readers.head = Head {
        sequence: 3,
        hash: [3; 32],
    };
    // The add, kept apart so its welcome can be joined by.
    let started = now_ms();
    let commit = first
        .reconcile(&mut group, &readers, &lookup, false)?
        .ok_or(EncryptionError::Malformed)?;
    group.merge_own_commit(first)?;
    let add_ms = now_ms() - started;
    let started = now_ms();
    second.process_commit(&mut joined, &commit.commit, |_| Ok(readers.clone()))?;
    let add_process_ms = now_ms() - started;
    let add_welcome = commit.welcome.ok_or(EncryptionError::Malformed)?;
    let add_tree = commit.tree.ok_or(EncryptionError::Malformed)?;
    let add_bytes = [commit.commit.len(), add_welcome.len(), add_tree.len()];
    let started = now_ms();
    devices[size].join_at(
        &add_welcome,
        &add_tree,
        commit_head_hint(&commit.commit),
        |_| Ok(readers.clone()),
    )?;
    let added_join_ms = now_ms() - started;
    let mut later_adds_ms = 0.0;
    for (n, device) in devices[size + 1..].iter().enumerate() {
        readers
            .devices
            .insert(device.device_key(), device.identity());
        let sequence = 4 + n as u64;
        readers.head = Head {
            sequence,
            hash: [(sequence % 256) as u8; 32],
        };
        let commit = first
            .reconcile(&mut group, &readers, &lookup, false)?
            .ok_or(EncryptionError::Malformed)?;
        group.merge_own_commit(first)?;
        let started = now_ms();
        second.process_commit(&mut joined, &commit.commit, |_| Ok(readers.clone()))?;
        later_adds_ms += now_ms() - started;
    }
    let message = first.seal(&group, text_content("benchmark"), None, 0)?;
    let started = now_ms();
    joined.open_live(&message, readers.head.sequence)?;
    let open_ms = now_ms() - started;
    Ok(Benchmark {
        size,
        setup_ms,
        create_ms,
        create_bytes,
        join_ms,
        remove_ms,
        add_ms,
        add_bytes,
        added_join_ms,
        add_process_ms,
        later_adds_ms,
        process_ms,
        open_ms,
    })
}

fn text_content(body: &str) -> pb::Content {
    pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            thread: 0,
            thread_hash: vec![],
            title: String::new(),
            body: body.into(),
            ..Default::default()
        })),
    }
}

#[doc(hidden)]
#[derive(Debug)]
pub struct Benchmark {
    pub size: usize,
    pub setup_ms: f64,
    /// Creating the group with every device in one commit, as a new
    /// channel's or a replacing group's first commit does.
    pub create_ms: f64,
    /// That commit's size, its welcome's and the tree's beside it.
    pub create_bytes: [usize; 3],
    /// Joining by a welcome, as a new device does in each channel.
    pub join_ms: f64,
    /// Committing a removal.
    pub remove_ms: f64,
    /// Committing an add, welcome included.
    pub add_ms: f64,
    /// The add's commit, its welcome (for the one device added) and the
    /// tree uploaded beside it.
    pub add_bytes: [usize; 3],
    /// The added device joining by that welcome and tree.
    pub added_join_ms: f64,
    /// Another member applying the removal.
    pub process_ms: f64,
    /// Another member applying the add.
    pub add_process_ms: f64,
    /// Another member applying the later adds, one after another.
    pub later_adds_ms: f64,
    /// Opening one arriving message as another member.
    pub open_ms: f64,
}
