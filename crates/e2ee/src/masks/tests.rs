use super::*;
use moose_identity::proof::{Seat, make_proof};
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
        whose_mask(state, keys, &owner.mask, &BTreeMap::new(), &nobody, NOW).unwrap()
    };
    let whose = who(&NamesKeys::of(state, [KEY])).unwrap();
    assert_eq!(*whose.account, alice.state);
    assert!(whose.keys.keys().eq([&owner.key.public()]));
    assert_eq!(who(&NamesKeys::default()), Err(ProofError::Missing));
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
    alice.add_device();
    let newer = make_proof(&seat, &alice.state, &alice.device, "Ally", 1, NOW);
    let later = [(seat.key, vec![newer])].into();
    let keys = NamesKeys::of(&log.state, [KEY]);
    let nobody = |_: &PublicKey| None;
    let whose = whose_mask(&log.state, &keys, &owner.mask, &later, &nobody, NOW);
    let whose = whose.unwrap().unwrap();
    assert_eq!(
        (whose.name.as_str(), &*whose.account),
        ("Ally", &alice.state)
    );
}
