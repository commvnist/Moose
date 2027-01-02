//! Whose device signs what: nothing counts that is signed by a device the
//! member's own document doesn't list where the entry stands.

use super::*;

/// `device` signing as `account`.
fn by(account: PublicKey, device: &SigningKey) -> Signer<'_> {
    Signer { account, device }
}

fn update(document: Signed) -> PbChange {
    PbChange::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document),
    })
}

/// A log of an owner and Alice, with her second device, which no document
/// of hers in it lists.
fn two_devices() -> (Log, [Person; 2], SigningKey) {
    let (owner, alice) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    (log, [owner, alice], SigningKey::generate())
}

/// Alice's log once she took her first device off, by her second.
fn first_removed() -> (Log, [Person; 2], SigningKey) {
    let (mut log, [owner, alice], second) = two_devices();
    let (old, new) = (alice.device.public(), second.public());
    let both = alice.document_listing(&alice.key, 2, &[old, new], &[]);
    log.by(&alice, update(both));
    let removed = alice.document_listing(&alice.key, 3, &[new], &[old]);
    log.try_key(by(alice.id(), &second), update(removed))
        .unwrap();
    (log, [owner, alice], second)
}

/// `change` is refused to `who`, and nothing comes of it.
fn refused(log: &Log, who: Signer<'_>, change: PbChange) {
    let mut log = log.clone();
    let before = format!("{:?}", log.state);
    let refused = log.try_key(who, change).map(|_| ());
    assert_eq!(refused, Err(EntryError::UnlistedDevice));
    assert_eq!(format!("{:?}", log.state), before);
}

#[test]
fn entry_by_unlisted_device_is_refused_until_the_log_lists_it() {
    let (mut log, [owner, alice], second) = two_devices();
    let me = alice.id();
    let leave = || PbChange::Leave(pb::Leave {});
    refused(&log, by(me, &second), leave());
    // The account's own key is no device, and another member's is theirs.
    refused(&log, by(me, &alice.key), leave());
    refused(&log, by(me, &owner.device), leave());
    refused(&log, by(owner.id(), &alice.device), channel("mine", 0));
    // Nor does bringing somebody's document let a device in that it lists.
    let owners = owner.document_listing(&owner.key, 2, &[second.public()], &[]);
    refused(&log, by(me, &second), update(owners));
    // Alice's own, which lists it, does.
    let devices = [alice.device.public(), second.public()];
    let listing = alice.document_listing(&alice.key, 2, &devices, &[]);
    log.try_key(by(me, &second), update(listing)).unwrap();
    assert!(log.state.lists_device(&me, &second.public()));
    log.try_key(by(me, &second), leave()).unwrap();
    assert!(!log.state.lists_device(&me, &second.public()));
    Community::replay(&log.entries).unwrap();
}

#[test]
fn entry_by_revoked_device_is_refused_whatever_document_it_brings() {
    let (log, [_, alice], second) = first_removed();
    let lost = alice.signer();
    refused(&log, lost, PbChange::Leave(pb::Leave {}));
    // A newer document that takes it back doesn't help it.
    let devices = [alice.device.public(), second.public()];
    let again = alice.document_listing(&alice.key, 4, &devices, &[]);
    refused(&log, lost, update(again));
    let mut log = log;
    log.try_key(by(alice.id(), &second), PbChange::Leave(pb::Leave {}))
        .unwrap();
}

#[test]
fn entry_signed_before_its_device_was_revoked_is_judged_by_its_place() {
    let (mut log, [_, alice], second) = two_devices();
    let me = alice.id();
    let (old, new) = (alice.device.public(), second.public());
    let both = alice.document_listing(&alice.key, 2, &[old, new], &[]);
    log.by(&alice, update(both));
    let before = log.clone();
    let signed = log.next(alice.signer(), PbChange::Leave(pb::Leave {}));
    let removed = alice.document_listing(&alice.key, 3, &[new], &[old]);
    log.try_key(by(me, &second), update(removed)).unwrap();
    // The removal took its place, and after that it has none.
    let late = log.state.clone().apply(&signed).unwrap_err();
    assert!(matches!(late, EntryError::WrongSequence { .. }));
    let (head, time) = (log.state.head_hash, log.state.head_time);
    let next = log.state.head_sequence + 1;
    let leave = PbChange::Leave(pb::Leave {});
    let after = sign_entry(alice.signer(), next, Some(head), time, leave);
    let after = log.state.clone().apply(&after).unwrap_err();
    assert_eq!(after, EntryError::UnlistedDevice);
    // Where it came first it stands, and what was signed then stays.
    let mut before = before;
    before.state.apply(&signed).unwrap();
}

#[test]
fn entry_whose_device_was_changed_is_refused() {
    let (mut log, [_, alice], second) = two_devices();
    let (old, new) = (alice.device.public(), second.public());
    let both = alice.document_listing(&alice.key, 2, &[old, new], &[]);
    log.by(&alice, update(both));
    let signed = log.next(alice.signer(), PbChange::Leave(pb::Leave {}));
    let named = |device: Vec<u8>| {
        let mut entry = open_entry(&signed).unwrap().0;
        entry.device = device;
        let body = entry.encode_to_vec();
        log.state.clone().apply(&Signed {
            body,
            ..signed.clone()
        })
    };
    let bad = EntryError::BadSignature;
    assert_eq!(named(new.to_vec()).unwrap_err(), bad);
    assert_eq!(named(alice.id().to_vec()).unwrap_err(), bad);
    assert_eq!(named(Vec::new()).unwrap_err(), EntryError::Malformed);
    named(old.to_vec()).unwrap();
}

#[test]
fn entry_that_brings_a_document_is_signed_by_a_device_it_lists() {
    let (owner, bob, other) = (Person::new(), Person::new(), SigningKey::generate());
    let found = PbChange::Found(pb::Found {
        name: "Friends".into(),
        owner_document: Some(owner.document()),
        ..Default::default()
    });
    for device in [&other, &owner.key] {
        let first = sign_entry(by(owner.id(), device), 0, None, 1000, found.clone());
        let refused = Community::found(&first).unwrap_err();
        assert_eq!(refused, EntryError::UnlistedDevice);
    }
    let mut log = Log::found(&owner);
    log.by(&owner, invite(b"open", 0, 0));
    refused(&log, by(bob.id(), &other), join(&bob, b"open"));
    let (device, id) = (bob.device.public(), bob.id());
    let joins = |document: Signed| {
        PbChange::Join(pb::Join {
            invite_code: b"open".to_vec(),
            identity_document: Some(document),
            ..Default::default()
        })
    };
    let revoked = bob.document_listing(&bob.key, 1, &[device], &[device]);
    refused(&log, bob.signer(), joins(revoked));
    // One that says so without the account's signature is refused for that.
    let mut forged = bob.document_listing(&bob.key, 1, &[device, other.public()], &[]);
    forged.signature[0] ^= 1;
    let forged = log.clone().try_key(by(id, &other), joins(forged));
    assert!(matches!(forged, Err(EntryError::Identity(_))));
    log.by(&bob, joins(bob.document()));
    // A new key comes with its own devices, and the old ones aren't its.
    let new = SigningKey::generate();
    let statement = sign_rotation(&bob.recovery, id, new.public(), log.time);
    let document = bob.document_listing(&new, 1, &[other.public()], &[device]);
    let change = rotate(statement, document);
    let old = by(new.public(), &bob.device);
    let refused_old = log.clone().try_key(old, change.clone()).unwrap_err();
    assert_eq!(refused_old, EntryError::NotAMember);
    log.try_key(by(new.public(), &other), change).unwrap();
    refused(&log, old, PbChange::Leave(pb::Leave {}));
    log.try_key(by(new.public(), &other), PbChange::Leave(pb::Leave {}))
        .unwrap();
}

#[test]
fn attestation_names_its_device_and_counts_as_the_log_lists_it() {
    let (log, [owner, alice], second) = first_removed();
    let state = &log.state;
    let hash = state.head_hash;
    let signs = |who: Signer<'_>| {
        let vouch = sign_vouch(who, state, state.head_sequence, hash, 5000);
        [sign_attestation(who, state, 5000), vouch]
    };
    let opens = |account: &PublicKey, [attestation, vouch]: &[Signed; 2]| {
        let attested = verify_attestation(state, account, attestation)?;
        assert_eq!(verify_vouch(state, account, vouch)?, attested);
        Ok::<_, EntryError>(attested)
    };
    let listed = |who: Signer<'_>| {
        let attested = opens(&who.account, &signs(who)).unwrap();
        assert_eq!(attested.device, who.device.public());
        state.lists_device(&who.account, &attested.device)
    };
    assert!(listed(by(alice.id(), &second)));
    // By the device that left, by the account's own key, by another's.
    assert!(!listed(alice.signer()));
    assert!(!listed(by(alice.id(), &alice.key)));
    assert!(!listed(by(alice.id(), &owner.device)));
    // One member's is never another's.
    let owners = signs(owner.signer());
    assert!(matches!(
        opens(&alice.id(), &owners),
        Err(EntryError::Invalid(_))
    ));
    // Nor is the device it names changed.
    let [mut changed, _] = signs(alice.signer());
    let mut said = pb::Attestation::decode(changed.body.as_slice()).unwrap();
    said.device = second.public().to_vec();
    changed.body = said.encode_to_vec();
    assert_eq!(
        verify_attestation(state, &alice.id(), &changed),
        Err(EntryError::BadSignature)
    );
}

#[test]
fn bots_key_signs_for_no_person_and_no_persons_for_the_bot() {
    let owner = Person::new();
    let bot = BotKeys::new();
    let mut log = Log::found(&owner);
    log.by(&owner, add_bot(&bot, vec![]));
    let leave = || PbChange::Leave(pb::Leave {});
    refused(&log, by(owner.id(), &bot.person.device), channel("mine", 0));
    refused(&log, by(bot.person.id(), &owner.device), leave());
    log.by(&bot.person, leave());
}

#[test]
fn bot_card_is_signed_by_a_device_its_document_lists() {
    let bot = BotKeys::new();
    let opened = |document: Signed, device: &SigningKey| {
        open_card(&sign_card(device, document, "Weather", [7; 32], &[])).map(|_| ())
    };
    let person = &bot.person;
    assert_eq!(opened(person.document(), &person.device), Ok(()));
    let unlisted = Err(EntryError::UnlistedDevice);
    assert_eq!(opened(person.document(), &person.key), unlisted);
    let device = person.device.public();
    let revoked = person.document_listing(&person.key, 2, &[device], &[device]);
    assert_eq!(opened(revoked, &person.device), unlisted);
    let mut card = bot.card();
    card.signature[0] ^= 1;
    assert_eq!(open_card(&card).err(), Some(EntryError::BadSignature));
}
