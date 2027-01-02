//! The log of a conversation whose members go by masks, and the proofs of whose
//! each is.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use moose_crypto::keys::{PublicKey, Purpose, Signer, SigningKey};
use moose_identity::chain::AccountState;
use moose_identity::proof::{DAY, Met, ProofError, Seat, Told, check_proof, whose};
use moose_log::community::masks::MAX_MASK_KEYS;
use moose_log::community::parted::Lacked;
use moose_log::community::{
    Community, Mask, invite_code_hash, invite_code_key, invite_proof, mask_consent, sign_approved,
    sign_founding,
};
use moose_proto::Message;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed};

use crate::people;
use crate::reach::{reached, read, variant};
use crate::records::Records;

/// What a mask does, by the number of who it is: a [`pb::CommunityEntry`], of
/// which what is left empty is filled in.
pub const ENTRY: u8 = 0;
/// A [`pb::MaskProof`] for the founder's key, its claim signed by whichever
/// device it names.
pub const PROOF: u8 = 1;
pub const KINDS: u8 = 2;
/// How many masks there are: the founder's, a member's and a joiner's.
pub const MASKS: u8 = 3;
/// How many keys: the root and the key of each mask, then others.
pub const KEYS: usize = 12;

const NOW: u64 = 200_000;
/// As long as the shortest sealed proof.
const SEALED: usize = 8 + 24 + 1024 + 16;

pub fn keys() -> &'static [SigningKey; KEYS] {
    static ALL: OnceLock<[SigningKey; KEYS]> = OnceLock::new();
    ALL.get_or_init(|| std::array::from_fn(|n| SigningKey::from_seed(&[160 + n as u8; 32])))
}

fn root(who: u8) -> &'static SigningKey {
    &keys()[usize::from(who % MASKS) * 2]
}

fn device(who: u8) -> &'static SigningKey {
    &keys()[usize::from(who % MASKS) * 2 + 1]
}

fn holder(public: &[u8]) -> Option<&'static SigningKey> {
    keys()
        .iter()
        .find(|key| key.public().as_bytes()[..] == *public)
}

/// The code of the invite for the mask `who`.
fn code(who: u8) -> [u8; 17] {
    [3 + who % MASKS; 17]
}

fn space() -> PublicKey {
    root(0).public()
}

fn mask<'a>(state: &'a Community, who: &PublicKey) -> Option<&'a Arc<Mask>> {
    state.behind(who)?.mask()
}

fn complete(listed: &mut [pb::MaskDevice], mask: &PublicKey) {
    for listed in listed {
        if let (true, Some(key)) = (listed.consent.is_empty(), holder(&listed.key)) {
            listed.consent = mask_consent(&space(), mask, key);
        }
        if listed.sealed_proof.is_empty() {
            listed.sealed_proof = vec![0; SEALED];
        }
    }
}

/// `entry` by the mask `who`, next after `state`.
fn next(
    state: Option<&Community>,
    who: u8,
    entry: pb::CommunityEntry,
    time: u64,
) -> Option<Signed> {
    let author = root(who).public();
    let mut change = entry.change?;
    let held = state.and_then(|state| mask(state, &author));
    let mut approver = None;
    match &mut change {
        Change::Found(c) => {
            complete(&mut c.devices, &author);
            approver = Some(root(who));
        }
        Change::Join(c) => {
            complete(&mut c.devices, &author);
            approver = Some(root(who));
            if let (Some(state), true) = (state, c.code_proof.len() == 1) {
                let (root, head) = (&state.root_hash, &state.head_hash);
                c.code_proof = invite_proof(&code(who), root, &author, head);
                c.code_hash = invite_code_hash(&code(who)).to_vec();
            }
        }
        Change::MaskDevices(c) => {
            complete(&mut c.add, &author);
            approver = held.and_then(|mask| holder(mask.root().as_bytes()));
        }
        _ => {}
    }
    // One that is named approves in its place, and nobody where none has it.
    if !entry.approver.is_empty() {
        approver = holder(&entry.approver);
    }
    let signer = Signer {
        account: author,
        device: holder(&entry.device).unwrap_or(device(who)),
    };
    if let (None, Change::Found(found)) = (state, &change) {
        return Some(sign_founding(signer, approver?, time, found.clone()));
    }
    Some(sign_approved(
        signer,
        approver.zip(state.map(|state| &state.root_hash)),
        state.map_or(0, |state| state.head_sequence + 1),
        state.map(|state| state.head_hash),
        state.map_or(time, |state| state.dated(time)),
        change,
        entry.names_key,
    ))
}

fn by(change: Change) -> pb::CommunityEntry {
    pb::CommunityEntry {
        change: Some(change),
        ..Default::default()
    }
}

/// How the key `n` is listed; what it signs is filled in.
pub fn listing(n: usize) -> pb::MaskDevice {
    pb::MaskDevice {
        key: keys()[n].public().to_vec(),
        ..Default::default()
    }
}

/// The join of the mask `who`, by the fixed invite.
pub fn join(who: u8) -> Change {
    Change::Join(pb::Join {
        root: root(who).public().to_vec(),
        devices: vec![listing(usize::from(who) * 2 + 1)],
        code_proof: vec![0],
        ..Default::default()
    })
}

/// A group of the first two masks, with an invite for the third.
fn start() -> &'static Community {
    static START: OnceLock<Community> = OnceLock::new();
    START.get_or_init(|| {
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            kind: pb::SpaceKind::Group as i32,
            names_key_id: vec![7; 16],
            root: space().to_vec(),
            devices: vec![listing(1)],
            ..Default::default()
        });
        let first = next(None, 0, by(found), 100_000).expect("it is whole");
        let (mut state, _) = Community::found(&first).expect("the fixed log stands");
        let invite = |who| {
            Change::CreateInvite(pb::CreateInvite {
                code_hash: invite_code_hash(&code(who)).to_vec(),
                code_key: invite_code_key(&code(who)).public().to_vec(),
                expires_at: 3 * DAY,
                max_uses: 1,
                ..Default::default()
            })
        };
        for (who, change) in [(0, invite(1)), (1, join(1)), (0, invite(2))] {
            let signed = next(Some(&state), who, by(change), 100_010).expect("it is whole");
            state.apply(&signed).expect("the fixed log stands");
        }
        state
    })
}

pub fn entry(data: &[u8]) {
    let (mut state, mut time) = (start().clone(), 100_010);
    let mut taken = Vec::new();
    for (tag, bytes) in Records(data).take(24) {
        let who = tag / KINDS % MASKS;
        if tag % KINDS == PROOF {
            proof(bytes);
            continue;
        }
        let Ok(said) = pb::CommunityEntry::decode(bytes) else {
            continue;
        };
        time += 10;
        let Some(signed) = next(Some(&state), who, said, time) else {
            continue;
        };
        let before = state.clone();
        let _ = state.check_new(&signed);
        if state.apply(&signed).is_err() {
            assert_eq!(format!("{before:?}"), format!("{state:?}"));
            continue;
        }
        let said = pb::CommunityEntry::decode(signed.body.as_slice()).expect("it was read");
        reached(said.change.as_ref().map(variant).unwrap_or_default());
        follows(&before, &state, &said);
        taken.push(signed);
    }
    let mut again = start().clone();
    for signed in &taken {
        again.apply(signed).expect("it stood before");
    }
    assert_eq!(format!("{again:?}"), format!("{state:?}"));
}

/// What every entry that counts has to keep.
fn follows(before: &Community, after: &Community, entry: &pb::CommunityEntry) {
    let changes = matches!(entry.change, Some(Change::Join(_) | Change::MaskDevices(_)));
    assert_eq!(!entry.approver.is_empty(), changes, "approved or not");
    let mut listed = BTreeSet::new();
    for (who, member) in &after.members {
        let mask = member.account.mask().expect("everybody goes by a mask");
        assert!(member.account.known().is_none());
        assert_eq!(mask.id(), who);
        assert!(mask.keys().len() <= MAX_MASK_KEYS);
        for key in mask.keys().keys() {
            assert!(listed.insert(*key), "a key under two masks");
        }
        let Some(was) = before.behind(who) else {
            continue;
        };
        for key in was.devices_ever().filter(|key| !was.lists(key)) {
            assert!(!member.account.lists(key), "a key taken off is back");
        }
        let held = was.mask().expect("it was one");
        assert_eq!(held.first(), mask.first(), "another first key");
        if was == &member.account {
            continue;
        }
        assert!(changes && entry.author == who.to_vec(), "another's mask");
        assert_eq!(entry.approver, held.root().to_vec(), "not by the root");
        let off = was.devices().any(|key| !member.account.lists(key));
        let renewed = held.root() != mask.root();
        let signer = PublicKey::from_bytes(&entry.device).expect("it signed");
        let alone = was.lists(&signer) && member.account.was_device(&signer);
        assert!(!off || renewed || alone, "taken off without a new root");
        // Who was put back to before is told.
        let lacks = after.lacked_by(before, before, after.head_time);
        let told = lacks.iter().any(|l| l.what == Lacked::Devices(*who));
        assert_eq!(told, off || renewed);
    }
}

/// The founder's key, which every proof here is for.
fn seat() -> Seat {
    Seat {
        space: space(),
        mask: space(),
        key: device(0).public(),
        root: space(),
    }
}

fn proof(bytes: &[u8]) {
    let Ok(mut proof) = pb::MaskProof::decode(bytes) else {
        return;
    };
    let seat = seat();
    people::steps(&mut proof.steps, None);
    if let Some(signed) = &mut proof.claim
        && signed.signature.is_empty()
        && let Ok(mut claim) = pb::MaskClaim::decode(signed.body.as_slice())
    {
        for (field, key) in [
            (&mut claim.space, &seat.space),
            (&mut claim.mask, &seat.mask),
            (&mut claim.key, &seat.key),
            (&mut claim.root, &seat.root),
        ] {
            if field.is_empty() {
                *field = key.to_vec();
            }
        }
        if claim.head.is_empty()
            && let Ok(state) = AccountState::replay(&proof.steps)
        {
            claim.head = state.head().to_vec();
            claim.number = state.number();
        }
        if let Some(device) = people::holder(&claim.device) {
            *signed = device.sign(Purpose::ConversationProof, claim.encode_to_vec());
        }
    }
    let known = |who: &PublicKey| Some(people::person(who.as_bytes())?.chain().clone());
    let nobody = |_: &PublicKey| None;
    let _ = check_proof(&proof, &seat, &known, NOW);
    let proven = read("proven", check_proof(&proof, &seat, &nobody, NOW));
    let told = Told {
        key: seat.key,
        root: seat.root,
        added_at: DAY,
        listed: true,
        in_log: Some(proof.clone()),
        later: Some(proof.clone()),
    };
    let whose = whose(&seat.space, &seat.mask, &[told], &nobody, Met::Before, NOW);
    let Ok(proven) = proven else {
        // A device that is gone still tells whose the mask is.
        assert!(whose.is_err() || whose.is_ok_and(|whose| whose.keys.is_empty()));
        return;
    };
    let claim = proof.claim.as_ref().expect("it was read");
    let claim = pb::MaskClaim::decode(claim.body.as_slice()).expect("it was read");
    assert_eq!(claim.account, proven.account.account().to_vec());
    assert!(proven.account.device(&proven.device).is_some());
    assert!(!proven.account.is_bot());
    let whose = whose.expect("a good proof tells whose it is");
    assert_eq!(whose.keys.get(&seat.key), Some(&proven));
    for n in [2, 3, 4] {
        let other = keys()[n].public();
        for there in [
            Seat {
                space: other,
                ..seat
            },
            Seat {
                mask: other,
                ..seat
            },
            Seat { key: other, ..seat },
            Seat {
                root: other,
                ..seat
            },
        ] {
            let refused = check_proof(&proof, &there, &nobody, NOW);
            assert_eq!(refused, Err(ProofError::Elsewhere));
        }
    }
}
