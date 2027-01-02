use super::*;
use crate::testing::Person;

const NOW: u64 = 1_000;

fn random() -> PublicKey {
    SigningKey::generate().public()
}

fn seat() -> Seat {
    Seat {
        space: random(),
        mask: random(),
        key: random(),
        root: random(),
    }
}

/// A proof by the person's device, with their whole chain.
fn proof(person: &Person, seat: &Seat) -> MaskProof {
    make_proof(seat, &person.state, &person.device, "Alice", 0, NOW)
}

fn nobody(_: &PublicKey) -> Option<Arc<AccountState>> {
    None
}

fn knows(state: &AccountState) -> impl Fn(&PublicKey) -> Option<Arc<AccountState>> + use<> {
    let state = Arc::new(state.clone());
    move |who| (who == state.account()).then(|| state.clone())
}

fn told(seat: &Seat, in_log: MaskProof) -> Told {
    Told {
        key: seat.key,
        root: seat.root,
        added_at: 0,
        listed: true,
        in_log: Some(in_log),
        later: None,
    }
}

fn judged(seat: &Seat, told: &[Told]) -> Result<Whose, ProofError> {
    whose(&seat.space, &seat.mask, told, &nobody, Met::Before, NOW)
}

#[test]
fn a_mask_proof_tells_the_account_the_device_and_the_name() {
    let alice = Person::new();
    let seat = seat();
    let proven = check_proof(&proof(&alice, &seat), &seat, &nobody, NOW).unwrap();
    assert_eq!(*proven.account, alice.state);
    assert_eq!(proven.device, alice.device.public());
    assert_eq!(proven.name, "Alice");
    assert!(!proven.is_old());
    // Who knows the chain needs no steps, and who doesn't asks for them.
    let short = make_proof(&seat, &alice.state, &alice.device, "Alice", 1, NOW);
    assert!(short.steps.is_empty());
    check_proof(&short, &seat, &knows(&alice.state), NOW).unwrap();
    let lacks = Err(ProofError::Lacks(alice.id()));
    assert_eq!(check_proof(&short, &seat, &nobody, NOW), lacks);
}

#[test]
fn proof_for_another_space_fails() {
    let alice = Person::new();
    let here = seat();
    let proof = proof(&alice, &here);
    let with = |change: fn(&mut Seat)| {
        let mut there = here;
        change(&mut there);
        there
    };
    let elsewhere = [
        with(|s| s.space = random()),
        with(|s| s.mask = random()),
        with(|s| s.key = random()),
        with(|s| s.root = random()),
    ];
    for there in elsewhere {
        let refused = check_proof(&proof, &there, &nobody, NOW);
        assert_eq!(refused, Err(ProofError::Elsewhere));
    }
}

#[test]
fn mask_proof_signed_by_another_key_or_changed_fails() {
    let (alice, mallory) = (Person::new(), Person::new());
    let seat = seat();
    // Mallory's device for Alice's account.
    let forged = make_proof(&seat, &alice.state, &mallory.device, "Alice", 0, NOW);
    let refused = check_proof(&forged, &seat, &nobody, NOW);
    assert_eq!(refused, Err(ProofError::Unlisted(alice.id())));
    let mut named = proof(&mallory, &seat);
    let claim = named.claim.as_mut().unwrap();
    let mut body = MaskClaim::decode(claim.body.as_slice()).unwrap();
    body.account = alice.id().to_vec();
    claim.body = body.encode_to_vec();
    let refused = check_proof(&named, &seat, &nobody, NOW);
    assert_eq!(refused, Err(ProofError::Signature));
    // The same body signed for another purpose.
    let mut other = proof(&alice, &seat);
    let body = other.claim.take().unwrap().body;
    other.claim = Some(alice.device.sign(Purpose::MemberStatus, body));
    let refused = check_proof(&other, &seat, &nobody, NOW);
    assert_eq!(refused, Err(ProofError::Signature));
    let empty = MaskProof::default();
    let refused = check_proof(&empty, &seat, &nobody, NOW);
    assert_eq!(refused, Err(ProofError::Malformed));
}

#[test]
fn proof_of_a_removed_device_fails() {
    let mut alice = Person::new();
    let phone = alice.add_device();
    let seat = seat();
    let before = alice.state.clone();
    let proof = make_proof(&seat, &before, &phone, "Alice", 0, NOW);
    check_proof(&proof, &seat, &nobody, NOW).unwrap();
    alice.remove(&phone.public());
    // Whoever knows the newest chain isn't led back by the older one.
    let refused = check_proof(&proof, &seat, &knows(&alice.state), NOW);
    assert_eq!(refused, Err(ProofError::Removed(alice.id())));
    let again = make_proof(&seat, &alice.state, &phone, "Alice", 0, NOW);
    let refused = check_proof(&again, &seat, &nobody, NOW);
    assert_eq!(refused, Err(ProofError::Removed(alice.id())));
}

#[test]
fn mask_proof_against_an_older_chain_counts_and_is_told_as_old() {
    let mut alice = Person::new();
    let seat = seat();
    let proof = proof(&alice, &seat);
    alice.add_device();
    let proven = check_proof(&proof, &seat, &knows(&alice.state), NOW).unwrap();
    assert!(proven.is_old());
    assert_eq!(*proven.account, alice.state);
}

#[test]
fn mask_proof_against_a_chain_that_lost_fails() {
    let mut alice = Person::new();
    let phone = alice.add_device();
    let (mut stays, mut thief) = (alice.clone(), alice);
    stays.remove(&phone.public());
    // The stolen phone goes on by itself.
    thief.device = phone;
    let tablet = thief.add_device();
    let seat = seat();
    let proof = make_proof(&seat, &thief.state, &tablet, "Alice", 0, NOW);
    let refused = check_proof(&proof, &seat, &knows(&stays.state), NOW);
    assert_eq!(refused, Err(ProofError::Parted(stays.id())));
    // The other way round the renewed chain takes the place of the one known.
    let good = make_proof(&seat, &stays.state, &stays.device, "Alice", 0, NOW);
    let proven = check_proof(&good, &seat, &knows(&thief.state), NOW).unwrap();
    assert_eq!(*proven.account, stays.state);
}

#[test]
fn mask_proof_dated_ahead_or_of_a_bot_fails() {
    let seat = seat();
    let late = Person::at(NOW + CLOCK_SLACK + 1);
    let refused = check_proof(&proof(&late, &seat), &seat, &nobody, NOW);
    assert_eq!(refused, Err(ProofError::Ahead));
    let alice = Person::new();
    let proof_late = make_proof(
        &seat,
        &alice.state,
        &alice.device,
        "Alice",
        0,
        NOW + CLOCK_SLACK + 1,
    );
    let refused = check_proof(&proof_late, &seat, &nobody, NOW);
    assert_eq!(refused, Err(ProofError::Ahead));
    let bot = Person::bot(1);
    let refused = check_proof(&proof(&bot, &seat), &seat, &nobody, NOW);
    assert_eq!(refused, Err(ProofError::Bot));
}

#[test]
fn two_accounts_in_one_mask_are_shown() {
    let (alice, mallory) = (Person::new(), Person::new());
    let first = seat();
    let second = Seat {
        key: random(),
        ..first
    };
    let all = [
        told(&first, proof(&alice, &first)),
        told(&second, proof(&mallory, &second)),
    ];
    let whose = judged(&first, &all).unwrap();
    assert_eq!(*whose.account.account(), alice.id());
    assert!(whose.keys.keys().eq([&first.key]));
    let other = ProofError::OtherAccount(mallory.id());
    assert_eq!(whose.others, [(second.key, other)].into());
    // Nor does it become Mallory's by what comes later for its first key, or
    // once that one is off.
    let mut all = all;
    all[0].later = Some(proof(&mallory, &first));
    assert_eq!(*judged(&first, &all).unwrap().account.account(), alice.id());
    all[0].listed = false;
    let whose = judged(&first, &all).unwrap();
    assert_eq!(*whose.account.account(), alice.id());
    assert!(whose.keys.is_empty());
}

#[test]
fn a_mask_without_a_good_first_proof_is_nobodys() {
    let alice = Person::new();
    let first = seat();
    let second = Seat {
        key: random(),
        ..first
    };
    let mut all = [
        told(&first, proof(&alice, &first)),
        told(&second, proof(&alice, &second)),
    ];
    assert_eq!(judged(&first, &all).unwrap().keys.len(), 2);
    // Each beside the other's key.
    let (a, b) = all.split_at_mut(1);
    std::mem::swap(&mut a[0].in_log, &mut b[0].in_log);
    assert_eq!(judged(&first, &all), Err(ProofError::Elsewhere));
    all[0].in_log = None;
    all[0].later = Some(proof(&alice, &first));
    assert_eq!(judged(&first, &all), Err(ProofError::Missing));
    assert_eq!(judged(&first, &[]), Err(ProofError::Missing));
}

#[test]
fn a_mask_stays_its_persons_when_the_first_device_is_taken_off() {
    let mut alice = Person::new();
    let first = seat();
    let second = Seat {
        key: random(),
        root: random(),
        ..first
    };
    let phone = alice.add_device();
    let old = make_proof(&first, &alice.state, &phone, "Alice", 0, NOW);
    alice.remove(&phone.public());
    // The steps that took it off come with the other key's proof.
    let new = make_proof(&second, &alice.state, &alice.device, "Ally", 1, NOW);
    let all = [told(&first, old), told(&second, new)];
    let whose = judged(&first, &all).unwrap();
    assert_eq!(*whose.account, alice.state);
    assert_eq!(whose.name, "Ally");
    assert!(whose.keys.keys().eq([&second.key]));
    let removed = ProofError::Removed(alice.id());
    assert_eq!(whose.others, [(first.key, removed)].into());
}

#[test]
fn the_newest_proof_of_a_mask_names_the_person() {
    let mut alice = Person::new();
    let seat = seat();
    let mut all = [told(&seat, proof(&alice, &seat))];
    alice.add_device();
    let renamed = make_proof(&seat, &alice.state, &alice.device, "Ally", 1, NOW);
    all[0].later = Some(renamed);
    let whose = judged(&seat, &all).unwrap();
    assert_eq!(
        (whose.name.as_str(), *whose.account == alice.state),
        ("Ally", true)
    );
    assert!(!whose.keys[&seat.key].is_old());
    // An older one that comes after it changes nothing.
    let (in_log, later) = (all[0].in_log.take(), all[0].later.take());
    (all[0].in_log, all[0].later) = (later, in_log);
    assert_eq!(judged(&seat, &all).unwrap().name, "Ally");
}

#[test]
fn one_account_behind_two_masks_is_found() {
    let (alice, bob) = (Person::new(), Person::new());
    let seats = [seat(), seat(), seat()];
    let all: Vec<_> = (seats.iter().zip([&alice, &bob, &alice]))
        .map(|(seat, who)| {
            (
                seat.mask,
                judged(seat, &[told(seat, proof(who, seat))]).unwrap(),
            )
        })
        .collect();
    let found = behind_several(all.iter().map(|(mask, whose)| (*mask, whose)));
    let masks = vec![seats[0].mask, seats[2].mask];
    assert_eq!(found, [(alice.id(), masks)].into());
}

/// Whose a mask is that came in on `day`, by a phone that its person took off
/// at `left`, with what another device of theirs proves beside it if `backed`.
fn by_a_phone_gone(day: u64, left: u64, backed: bool, met: Met) -> Result<Whose, ProofError> {
    let mut alice = Person::at(0);
    let phone = alice.add_device();
    let (first, second) = (seat(), random());
    let second = Seat {
        key: second,
        ..first
    };
    let old = make_proof(&first, &alice.state, &phone, "Alice", 0, day);
    alice.at = left;
    alice.remove(&phone.public());
    let mut all = vec![told(&first, old)];
    all[0].added_at = day;
    if backed {
        let good = make_proof(&second, &alice.state, &alice.device, "Alice", 0, left);
        all.push(told(&second, good));
    }
    let known = knows(&alice.state);
    whose(&first.space, &first.mask, &all, &known, met, 60 * DAY)
}

#[test]
fn a_device_taken_off_makes_no_new_mask_in_its_persons_name() {
    let day = 20 * DAY;
    let whose = |left, backed, met| by_a_phone_gone(day, left, backed, met);
    // From before the removal it stays its person's, who has no device there.
    let mask = whose(day + 2 * DAY, false, Met::Before).unwrap();
    assert!(mask.keys.is_empty() && mask.name == "Alice");
    // From after it, or from the same day, when nobody can say which was first.
    for left in [1, day - DAY, day, day + DAY / 2, day + DAY + CLOCK_SLACK] {
        let refused = whose(left, false, Met::Before);
        assert!(
            matches!(refused, Err(ProofError::Removed(_))),
            "left {left}: {refused:?}"
        );
        // A good key beside it decides.
        for met in [Met::Before, Met::Now] {
            assert_eq!(whose(left, true, met).unwrap().keys.len(), 1);
        }
    }
    // A date alone never brings in a mask that nobody knew.
    let refused = whose(day + 2 * DAY, false, Met::Now);
    assert!(matches!(refused, Err(ProofError::Removed(_))));
}

/// The chain that the first proof was made on lost against another.
#[test]
fn a_mask_stays_its_persons_when_their_chain_is_replaced() {
    let mut alice = Person::at(0);
    let phone = alice.add_device();
    let mut lost = alice.clone();
    lost.add_device();
    let first = seat();
    let old = make_proof(&first, &lost.state, &phone, "Alice", 0, 0);
    alice.at = 30 * DAY;
    alice.remove(&phone.public());
    let second = Seat {
        key: random(),
        ..first
    };
    let new = make_proof(&second, &alice.state, &alice.device, "Ally", 0, 30 * DAY);
    let (old, new) = (told(&first, old), told(&second, new));
    for all in [vec![old.clone(), new], vec![old]] {
        let known = knows(&alice.state);
        let now = 40 * DAY;
        let whose = whose(&first.space, &first.mask, &all, &known, Met::Before, now).unwrap();
        assert_eq!(*whose.account, alice.state);
        assert_eq!(whose.keys.len(), all.len() - 1);
        assert_eq!(whose.others[&first.key], ProofError::Parted(alice.id()));
    }
}

#[test]
fn mask_proof_with_a_name_that_nobody_may_have_is_malformed() {
    let (alice, seat) = (Person::new(), seat());
    let named = |name: &str| {
        let proof = make_proof(&seat, &alice.state, &alice.device, name, 0, NOW);
        check_proof(&proof, &seat, &nobody, NOW).map(|proven| proven.name)
    };
    let longest = "\u{1f98c}".repeat(MAX_NAME);
    assert_eq!(named(&longest), Ok(longest));
    for name in ["", "two\nlines", "\u{7}", &"a".repeat(MAX_NAME + 1)] {
        assert_eq!(named(name), Err(ProofError::Malformed), "{name:?}");
    }
}

#[test]
fn whose_a_mask_is_stays_found_until_something_changes() {
    let mut alice = Person::new();
    let seat = seat();
    let mut all = [told(&seat, proof(&alice, &seat))];
    let mut found = Found::default();
    let mut ask = |all: &[Told], known: &Known<'_>, met, now| {
        found.whose(&seat.space, &seat.mask, all, known, met, now)
    };
    let first = ask(&all, &nobody, Met::Before, NOW);
    assert!(Arc::ptr_eq(
        &first,
        &ask(&all, &nobody, Met::Before, NOW + 9)
    ));
    assert!(!Arc::ptr_eq(&first, &ask(&all, &nobody, Met::Now, NOW)));
    // More is known of the account.
    alice.add_device();
    let newer = knows(&alice.state);
    let more = ask(&all, &newer, Met::Before, NOW);
    assert_eq!(*more.as_ref().as_ref().unwrap().account, alice.state);
    assert!(Arc::ptr_eq(&more, &ask(&all, &newer, Met::Before, NOW)));
    // And the log tells another thing.
    all[0].listed = false;
    let off = ask(&all, &newer, Met::Before, NOW);
    assert!(off.as_ref().as_ref().unwrap().keys.is_empty());
    // What is dated ahead is asked again.
    let late = make_proof(&seat, &alice.state, &alice.device, "Alice", 0, 9_000);
    let late = [told(&seat, late)];
    let whose = ask(&late, &nobody, Met::Now, NOW);
    assert_eq!(*whose, Err(ProofError::Ahead));
    assert!(ask(&late, &nobody, Met::Now, 9_000).is_ok());
}
