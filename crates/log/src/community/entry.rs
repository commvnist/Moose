//! One entry: how it is signed and read, and what goes with it.

use moose_identity::proof::day_of;

use super::*;

pub fn entry_hash(signed: &Signed) -> Hash {
    Sha256::digest(&signed.body).into()
}

pub fn invite_code_hash(code: &[u8]) -> Hash {
    Sha256::digest(code).into()
}

/// The first byte of an invite code made for an invite with a code key:
/// this byte and 16 random ones. Every app makes such codes now; apps
/// before 0.3.0 can't follow a log that holds one. A joiner proves a code
/// only where the server's head says its invite has a key, and shows any
/// other, whatever its form, since apps before 0.3.0 replay no proof.
pub const PROVEN_CODE_TAG: u8 = 1;

/// A new invite code for an invite with a code key.
pub fn new_invite_code() -> Vec<u8> {
    let mut code = vec![0u8; 17];
    rand_core::RngCore::fill_bytes(&mut moose_crypto::chance::OsRng, &mut code[1..]);
    code[0] = PROVEN_CODE_TAG;
    code
}

/// Whether `code` is one [`new_invite_code`] makes, so its Join proves it.
pub fn is_proven_code(code: &[u8]) -> bool {
    code.len() == 17 && code[0] == PROVEN_CODE_TAG
}

/// The signing key an invite code stands for: HKDF-SHA256 of the code. Its
/// public half is the invite's `code_key`.
pub fn invite_code_key(code: &[u8]) -> SigningKey {
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<Sha256>::new(None, code)
        .expand(b"moose.v1 invite code key", seed.as_mut())
        .expect("32 bytes is a valid HKDF length");
    SigningKey::from_seed(&seed)
}

/// What a Join's `code_proof` signs: the community, the joiner and the
/// place in the log, so a proof read from one Join serves no one else, in
/// no other community and at no other place.
pub(super) fn invite_proof_body(root: &Hash, joiner: &PublicKey, previous: &Hash) -> Vec<u8> {
    [root.as_slice(), joiner.as_bytes(), previous.as_slice()].concat()
}

/// The `code_proof` of a Join by `joiner` with `code`, in the community
/// whose root hash is `root`, signed on the entry whose hash is `previous`.
pub fn invite_proof(code: &[u8], root: &Hash, joiner: &PublicKey, previous: &Hash) -> Vec<u8> {
    invite_code_key(code)
        .sign(
            Purpose::InviteProof,
            invite_proof_body(root, joiner, previous),
        )
        .signature
}

/// The invite a Join names, if it names one: by the code it shows, or by
/// the hash beside the proof it carries.
pub fn invite_named(join: &pb::Join) -> Result<Option<Hash>, EntryError> {
    match (join.invite_code.is_empty(), join.code_proof.is_empty()) {
        (true, true) => Ok(None),
        (false, true) => Ok(Some(invite_code_hash(&join.invite_code))),
        (true, false) => join
            .code_hash
            .as_slice()
            .try_into()
            .map(Some)
            .map_err(|_| EntryError::Malformed),
        (false, false) => Err(EntryError::Malformed),
    }
}

/// The number of the message that a `DeleteMessage` names: 8 bytes, big-endian.
/// None where no message has it: servers count from 1 and store 63 bits.
pub fn message_number(message_id: &[u8]) -> Option<i64> {
    let number = i64::from_be_bytes(message_id.try_into().ok()?);
    (number > 0).then_some(number)
}

/// Decodes an entry and verifies the signature of the device it names, and the
/// second one where it names who approves it, without judging it against any
/// state: that both keys are the author's, as the entry
/// says, only a community tells ([`Community::apply`],
/// [`Community::lists_device`]).
pub fn open_entry(signed: &Signed) -> Result<(CommunityEntry, PublicKey), EntryError> {
    if signed.body.len() > MAX_STEPS_ENTRY_BYTES {
        return Err(EntryError::TooLarge);
    }
    let entry = decode_entry(&signed.body).ok_or(EntryError::Malformed)?;
    if signed.body.len() > most_bytes(entry.change.as_ref()) {
        return Err(EntryError::TooLarge);
    }
    let author = key(&entry.author)?;
    let device = key(&entry.device)?;
    let verified = match entry.approver.is_empty() {
        true => device.verify(Purpose::CommunityEntry, signed),
        false => device.verify_both(Purpose::CommunityEntry, &key(&entry.approver)?, signed),
    };
    verified.map_err(|e| match e {
        KeyError::BadPublicKey => EntryError::Malformed,
        _ => EntryError::BadSignature,
    })?;
    Ok((entry, author))
}

/// How long the body of an entry may be that makes `change`.
pub fn most_bytes(change: Option<&PbChange>) -> usize {
    match change {
        Some(
            PbChange::Found(_)
            | PbChange::Join(_)
            | PbChange::Account(_)
            | PbChange::MaskDevices(_),
        ) => MAX_STEPS_ENTRY_BYTES,
        _ => MAX_ENTRY_BYTES,
    }
}

/// The entry `body` holds. A field that releases before it skip and that
/// doesn't decode counts as absent, as it does for them, so that every
/// release replays the log alike.
pub fn decode_entry(body: &[u8]) -> Option<CommunityEntry> {
    later_fields::decode(body)
}

/// Builds and signs an entry.
pub fn sign_entry(
    author: Signer<'_>,
    sequence: u64,
    previous_hash: Option<Hash>,
    created_at: u64,
    change: PbChange,
) -> Signed {
    sign_entry_with(author, sequence, previous_hash, created_at, change, None)
}

/// As [`sign_entry`], naming a new names key where there is one.
pub fn sign_entry_with(
    author: Signer<'_>,
    sequence: u64,
    previous_hash: Option<Hash>,
    created_at: u64,
    change: PbChange,
    names_key: Option<pb::NamesKeyStep>,
) -> Signed {
    sign_approved(
        author,
        None,
        sequence,
        previous_hash,
        created_at,
        change,
        names_key,
    )
}

/// As [`sign_entry_with`], approved by `way`, the author's password or recovery
/// key, or where members go by masks the root of theirs, if there is one, for the
/// community whose founding entry has the hash beside it.
pub fn sign_approved(
    author: Signer<'_>,
    way: Option<(&SigningKey, &Hash)>,
    sequence: u64,
    previous_hash: Option<Hash>,
    created_at: u64,
    change: PbChange,
    names_key: Option<pb::NamesKeyStep>,
) -> Signed {
    let entry = CommunityEntry {
        sequence,
        previous_hash: previous_hash.map(|h| h.to_vec()).unwrap_or_default(),
        author: author.account.to_vec(),
        device: author.device.public().to_vec(),
        created_at,
        approver: way.map_or_else(Vec::new, |(way, _)| way.public().to_vec()),
        root_hash: way.map_or_else(Vec::new, |(_, root)| root.to_vec()),
        change: Some(change),
        names_key,
    };
    approve(author, way.map(|(way, _)| way), &entry)
}

/// The entry that founds a conversation of masks, approved by the founder's
/// root and dated to the day of `created_at`. It has no hash to name yet, and is
/// the only one that lacks it.
pub fn sign_founding(
    author: Signer<'_>,
    root: &SigningKey,
    created_at: u64,
    found: pb::Found,
) -> Signed {
    let entry = CommunityEntry {
        author: author.account.to_vec(),
        device: author.device.public().to_vec(),
        created_at: day_of(created_at),
        approver: root.public().to_vec(),
        change: Some(PbChange::Found(found)),
        ..Default::default()
    };
    approve(author, Some(root), &entry)
}

fn approve(author: Signer<'_>, way: Option<&SigningKey>, entry: &CommunityEntry) -> Signed {
    let body = entry.encode_to_vec();
    let signed = author.device.sign(Purpose::CommunityEntry, body);
    match way {
        Some(way) => { way.sign_second(Purpose::CommunityEntry, signed) }
            .expect("an entry may have a second signature"),
        None => signed,
    }
}

/// What the owner says to offer the community to `to`.
pub fn offer_to(to: &PublicKey) -> PbChange {
    PbChange::SetCommunity(pb::SetCommunity {
        offer_to: Some(to.to_vec()),
        ..Default::default()
    })
}

/// Signs an attestation of the head a member's device holds.
pub fn sign_attestation(member: Signer<'_>, community: &Community, now: u64) -> Signed {
    let attestation = pb::Attestation {
        root_hash: community.root_hash.to_vec(),
        head_sequence: community.head_sequence,
        head_hash: community.head_hash.to_vec(),
        created_at: now,
        account: member.account.to_vec(),
        device: member.device.public().to_vec(),
    };
    member
        .device
        .sign(Purpose::Attestation, attestation.encode_to_vec())
}

/// A verified attestation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attested {
    pub head_sequence: u64,
    pub head_hash: Hash,
    pub created_at: u64,
    /// The device that signed it. Whether it is the member's is a matter of
    /// when it is asked ([`Community::lists_device`]).
    pub device: PublicKey,
}

/// Verifies an attestation by a member of `community`, signed by the device
/// it names.
pub fn verify_attestation(
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    verify_head(Purpose::Attestation, community, signer, signed)
}

/// Signs a vouch: that the entry at `sequence` with `hash` belongs to the
/// community's log, for a server that lacks it. Signed for its own
/// purpose, so a vouch for an old entry never passes as an attestation of
/// the head the member holds.
pub fn sign_vouch(
    member: Signer<'_>,
    community: &Community,
    sequence: u64,
    hash: Hash,
    now: u64,
) -> Signed {
    let vouch = pb::Attestation {
        root_hash: community.root_hash.to_vec(),
        head_sequence: sequence,
        head_hash: hash.to_vec(),
        created_at: now,
        account: member.account.to_vec(),
        device: member.device.public().to_vec(),
    };
    member.device.sign(Purpose::Vouch, vouch.encode_to_vec())
}

/// Verifies a vouch by a member of `community`, signed by the device it
/// names.
pub fn verify_vouch(
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    verify_head(Purpose::Vouch, community, signer, signed)
}

pub(super) fn verify_head(
    purpose: Purpose,
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    community.require_member(signer)?;
    open_head(purpose, community, signer, signed)
}

/// As [`verify_vouch`], by anybody: whether they are a member is the
/// caller's to look at.
pub fn open_vouch(
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    open_head(Purpose::Vouch, community, signer, signed)
}

pub(super) fn open_head(
    purpose: Purpose,
    community: &Community,
    signer: &PublicKey,
    signed: &Signed,
) -> Result<Attested, EntryError> {
    let a = pb::Attestation::decode(signed.body.as_slice()).map_err(|_| EntryError::Malformed)?;
    let device = key(&a.device)?;
    device
        .verify(purpose, signed)
        .map_err(|_| EntryError::BadSignature)?;
    if a.account != signer.as_bytes() {
        return Err(EntryError::Invalid("attestation by another member"));
    }
    if a.root_hash != community.root_hash {
        return Err(EntryError::Invalid("attestation for another community"));
    }
    Ok(Attested {
        head_sequence: a.head_sequence,
        head_hash: a
            .head_hash
            .as_slice()
            .try_into()
            .map_err(|_| EntryError::Malformed)?,
        created_at: a.created_at,
        device,
    })
}

/// Whether an entry adds or widens a bot, which a server takes only with
/// `MOOSE_BOTS` on; removing one is always taken.
pub fn adds_bots(entry: &pb::CommunityEntry) -> bool {
    matches!(
        entry.change,
        Some(PbChange::AddBot(_) | PbChange::EditBot(_))
    )
}

/// Two entries signed by one device over the same predecessor prove that it
/// equivocated, and its author with it. Returns the author if so. One of them
/// is from the log, which took it as that author's device's: so the other is
/// theirs too. Two devices of one person may race each other.
pub fn equivocation(a: &Signed, b: &Signed) -> Option<PublicKey> {
    let (ea, author_a) = open_entry(a).ok()?;
    let (eb, author_b) = open_entry(b).ok()?;
    (author_a == author_b
        && ea.device == eb.device
        && ea.previous_hash == eb.previous_hash
        && ea.sequence == eb.sequence
        && a.body != b.body)
        .then_some(author_a)
}
