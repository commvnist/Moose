use super::*;
use moose_identity::chain::AccountState;
use moose_identity::proof::make_proof;
use moose_log::names::{CHECK, NONCE, TAG, key_id};
use moose_log::testing::{Log, Masked, Person};
use moose_proto::v1 as pb;

const KEY: NamesKey = [3; 32];
const NOW: u64 = 1_000;

fn proof(person: &Person, seat: &Seat) -> MaskProof {
    make_proof(seat, &person.state, &person.device, "Alice", 0, NOW)
}

#[test]
fn a_sealed_mask_proof_opens_for_the_members_and_tells_its_size_class_alone() {
    let (alice, owner) = (Person::new(), Masked::new());
    let seat = Seat {
        space: owner.mask,
        mask: owner.mask,
        key: owner.key.public(),
        root: owner.mask,
    };
    let sealed = seal_proof(&KEY, &proof(&alice, &seat)).unwrap();
    let id = key_id([1; 8], &KEY);
    let log = Log::found_proven(&owner, pb::SpaceKind::Group, id, sealed.clone());
    let state = &log.state;
    let nobody = |_: &PublicKey| None;
    let who = |keys: &NamesKeys| {
        let found = Proofs::default().whose(state, keys, &owner.mask, &nobody, NOW);
        found.unwrap()
    };
    let whose = who(&NamesKeys::of(state, [KEY]));
    let whose = whose.as_ref().as_ref().unwrap();
    assert_eq!(*whose.account, alice.state);
    assert!(whose.keys.keys().eq([&owner.key.public()]));
    assert_eq!(*who(&NamesKeys::default()), Err(ProofError::Missing));
    let mut changed = sealed;
    *changed.last_mut().unwrap() ^= 1;
    assert_eq!(open_proof(&NamesKeys::of(state, [KEY]), &changed), None);

    let long = |bytes: usize| {
        let mut proof = MaskProof::default();
        proof.steps.push(pb::Signed {
            body: vec![1; bytes],
            ..Default::default()
        });
        seal_proof(&KEY, &proof).map(|sealed| sealed.len() - CHECK - NONCE - TAG)
    };
    let sizes = [1, 900, 1_100, 5_000, 20_000, 70_000, 120_000, 130_000].map(long);
    let kib = |n: usize| Some(n * 1024);
    let expected = [
        kib(1),
        kib(1),
        kib(4),
        kib(16),
        kib(64),
        kib(120),
        kib(120),
        None,
    ];
    assert_eq!(sizes, expected);
}

#[test]
fn a_mask_proof_later_told_counts_beside_the_one_in_the_log() {
    let (mut alice, owner) = (Person::new(), Masked::new());
    let seat = Seat {
        space: owner.mask,
        mask: owner.mask,
        key: owner.key.public(),
        root: owner.mask,
    };
    let sealed = seal_proof(&KEY, &proof(&alice, &seat)).unwrap();
    let id = key_id([1; 8], &KEY);
    let log = Log::found_proven(&owner, pb::SpaceKind::Direct, id, sealed);
    let (before, nobody) = (alice.state.clone(), |_: &PublicKey| None);
    alice.add_device();
    let proof =
        |state: &AccountState, name: &str, at| make_proof(&seat, state, &alice.device, name, 0, at);
    let (key, state) = (&seat.key, &log.state);
    let keys = NamesKeys::of(state, [KEY]);
    let mut proofs = Proofs::default();
    let mut take = |proof| proofs.take(state, &owner.mask, key, proof, &nobody, NOW);
    let newer = proof(&alice.state, "Ally", NOW);
    take(newer.clone()).unwrap();
    // One stays for each key: the newest, whatever comes after it.
    take(proof(&before, "Older", NOW)).unwrap();
    take(proof(&alice.state, "Earlier", NOW - 1)).unwrap();
    take(make_proof(&seat, &alice.state, &owner.key, "Bad", 0, NOW)).unwrap_err();
    assert!(proofs.later().iter().eq([(key, &newer)]));
    let mut whose = || {
        let whose = proofs.whose(state, &keys, &owner.mask, &nobody, NOW);
        whose.unwrap()
    };
    let first = whose();
    let found = first.as_ref().as_ref().unwrap();
    assert_eq!(
        (found.name.as_str(), &*found.account),
        ("Ally", &alice.state)
    );
    // Asked again it isn't worked out again.
    assert!(Arc::ptr_eq(&first, &whose()));
}

/// The day a mask was first known as somebody's is this device's to say, not the
/// log's or the caller's.
#[test]
fn a_mask_seen_after_its_device_was_taken_off_is_nobodys() {
    const DAYS: u64 = 24 * 60 * 60;
    let (mut alice, owner) = (Person::at(0), Masked::new());
    let phone = alice.add_device();
    let seat = Seat {
        space: owner.mask,
        mask: owner.mask,
        key: owner.key.public(),
        root: owner.mask,
    };
    let proof = make_proof(&seat, &alice.state, &phone, "Alice", 0, 0);
    let sealed = seal_proof(&KEY, &proof).unwrap();
    let id = key_id([1; 8], &KEY);
    // The log says day 0, whenever it was founded.
    let log = Log::found_proven(&owner, pb::SpaceKind::Direct, id, sealed);
    let (state, keys) = (&log.state, NamesKeys::of(&log.state, [KEY]));
    let before = Arc::new(alice.state.clone());
    alice.at = 10 * DAYS;
    alice.remove(&phone.public());
    let after = Arc::new(alice.state.clone());
    let ask = |proofs: &mut Proofs, known: &Arc<AccountState>, day| {
        let known = |_: &PublicKey| Some(known.clone());
        let whose = proofs.whose(state, &keys, &owner.mask, &known, day * DAYS + 7);
        whose.unwrap()
    };
    let removed = Err(ProofError::Removed(alice.id()));

    // Known well before: it stays hers, with nobody there, also once saved.
    let mut proofs = Proofs::default();
    assert!(has_good_key(&ask(&mut proofs, &before, 5)));
    assert!(proofs.good_since().iter().eq([(&owner.mask, &(5 * DAYS))]));
    let (later, since) = (proofs.later().clone(), proofs.good_since().clone());
    for mut proofs in [proofs, Proofs::holding(later, since)] {
        let whose = ask(&mut proofs, &after, 12);
        assert!(whose.as_ref().as_ref().unwrap().keys.is_empty());
    }
    // First seen later, before or after this device heard of the removal; and
    // asked twice, which makes it no better known.
    for first in [&before, &after] {
        let mut proofs = Proofs::default();
        ask(&mut proofs, first, 11);
        assert_eq!(*ask(&mut proofs, &after, 12), removed);
        assert_eq!(*ask(&mut proofs, &after, 30), removed);
        assert_eq!(proofs.named(state, &keys, &owner.mask), Some(alice.id()));
    }
}
