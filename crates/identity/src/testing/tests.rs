use super::*;
use crate::chain::WayKind;
use moose_crypto::keys::Purpose;

/// The ways and secrets that `person` holds are those their chain names.
fn holds_what_counts(person: &Person) {
    let (state, at) = (&person.state, person.at);
    assert!(state.device(&person.device.public()).is_some());
    let password = person.password.public();
    assert_eq!(state.way(WayKind::Password, at), Some(password));
    let recovery = person.recovery.signing_key().public();
    assert_eq!(state.way(WayKind::Recovery, at), Some(recovery));
    let named = state.secrets().unwrap();
    assert_eq!(*named, traces(&person.secrets, &person.vault));
    for (device, listed) in state.devices() {
        assert!(Details::open(&person.secrets, device, &listed.sealed).is_some());
    }
}

#[test]
fn a_person_begins_with_a_device_and_both_ways() {
    let ada = Person::at(7);
    holds_what_counts(&ada);
    assert_eq!((ada.state.made_at(), ada.state.devices().len()), (7, 1));
    assert!(!ada.state.is_bot());
    assert_eq!(ada.id(), *ada.state.account());
    assert_eq!(Person::new().state.made_at(), 1);
    assert_eq!(Person::at(9).state.made_at(), 9);
    assert_ne!(Person::new().id(), Person::new().id());

    let copy = ada.clone();
    holds_what_counts(&copy);
    assert_eq!(copy.state, ada.state);
}

#[test]
fn a_bot_has_a_device_and_no_way() {
    let bot = Person::bot(5);
    assert!(bot.state.is_bot());
    assert!(bot.state.device(&bot.device.public()).is_some());
    for kind in [WayKind::Password, WayKind::Recovery] {
        assert_eq!(bot.state.way(kind, 5), None);
    }
    assert_eq!(bot.state.made_at(), 5);
}

#[test]
fn a_person_signs_by_their_device_or_by_the_one_named() {
    let (ada, other) = (Person::new(), SigningKey::generate());
    for (signer, device) in [(ada.signer(), &ada.device), (ada.by(&other), &other)] {
        assert_eq!(signer.account, ada.id());
        let signed = signer.device.sign(Purpose::Message, vec![1]);
        assert!(device.public().verify(Purpose::Message, &signed).is_ok());
    }
}

#[test]
fn a_persons_steps_do_what_they_are_named_for() {
    let mut ada = Person::new();
    let laptop = ada.device.public();
    let brief = SigningKey::generate();
    let draft = ada.draft(&ada.device, None, |draft| {
        adding(draft, &brief, "brief", &ada.secrets)
    });
    assert_eq!(ada.state.number(), 0, "one drafted isn't taken");
    assert_eq!(ada.take(draft.clone()), draft);
    assert!(ada.state.device(&brief.public()).is_some());
    ada.remove(&brief.public());
    ada.at = 20;
    for (number, devices) in [(3, 2), (4, 1)] {
        ada.step();
        let state = &ada.state;
        assert_eq!((state.number(), state.devices().len()), (number, devices));
        assert_eq!(state.made_at(), 20);
    }

    let (phone, tablet) = (ada.add_device().public(), SigningKey::generate());
    ada.let_in(&tablet);
    let tablet = tablet.public();
    let listed = |ada: &Person| ada.state.devices().keys().copied().collect::<Vec<_>>();
    let sorted = |mut all: Vec<PublicKey>| {
        all.sort();
        all
    };
    assert_eq!(listed(&ada), sorted(vec![laptop, phone, tablet]));
    holds_what_counts(&ada);

    let before = ada.clone();
    ada.renew(&[]);
    holds_what_counts(&ada);
    assert_ne!(before.password.public(), ada.password.public());
    assert_eq!(listed(&ada).len(), 3);
    ada.remove(&phone);
    holds_what_counts(&ada);
    assert_eq!(listed(&ada), sorted(vec![laptop, tablet]));

    ada.come_back();
    holds_what_counts(&ada);
    assert_eq!(listed(&ada), [ada.device.public()]);
    assert_ne!(ada.device.public(), laptop);
}

#[test]
fn a_renewal_by_a_way_brings_what_is_added_to_it() {
    let mut ada = Person::new();
    let (way, new) = (ada.recovery.signing_key(), RecoveryKey::generate());
    ada.renew_by(&way, |draft| draft.recovery(&new.signing_key()));
    ada.recovery = new;
    holds_what_counts(&ada);
}
