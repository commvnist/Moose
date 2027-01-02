use super::*;
use crate::address::{Address, Host};

struct Fixture {
    identity: SigningKey,
    recovery: RecoveryKey,
    device: SigningKey,
    address: Address,
}

impl Fixture {
    fn new() -> Self {
        Self {
            identity: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
            device: SigningKey::generate(),
            address: Address::parse("alice@a.example").unwrap(),
        }
    }

    fn document(&self, identity: &SigningKey, version: u64, revoked: Vec<PublicKey>) -> Signed {
        let certificate = issue_device_certificate(identity, self.device.public(), "Laptop", 100);
        sign_document(
            identity,
            &DocumentContent {
                recovery: self.recovery.public(),
                address: self.address.clone(),
                display_name: "Alice".into(),
                devices: vec![certificate],
                revoked,
                version,
            },
        )
    }
}

#[test]
fn a_document_verifies_and_finds_its_device() {
    let f = Fixture::new();
    let document = verify_document(&f.document(&f.identity, 1, vec![])).unwrap();
    assert_eq!(document.identity_key, f.identity.public());
    assert_eq!(document.address.to_string(), "alice@a.example");
    assert_eq!(document.device(&f.device.public()).unwrap().label, "Laptop");
}

#[test]
fn a_revoked_device_is_not_found() {
    let f = Fixture::new();
    let document = verify_document(&f.document(&f.identity, 2, vec![f.device.public()])).unwrap();
    assert_eq!(
        document.device(&f.device.public()),
        Err(IdentityError::UnknownDevice)
    );
}

#[test]
fn a_device_certified_by_another_identity_is_refused() {
    let f = Fixture::new();
    let other = SigningKey::generate();
    let foreign = issue_device_certificate(&other, f.device.public(), "Phone", 1);
    let signed = sign_document(
        &f.identity,
        &DocumentContent {
            recovery: f.recovery.public(),
            address: f.address.clone(),
            display_name: "Alice".into(),
            devices: vec![foreign],
            revoked: vec![],
            version: 1,
        },
    );
    // The foreign certificate's signature fails under Alice's key.
    assert_eq!(
        verify_document(&signed),
        Err(IdentityError::Key(KeyError::BadSignature))
    );
}

#[test]
fn a_document_signed_by_a_key_other_than_the_one_it_names_is_refused() {
    let f = Fixture::new();
    let mut signed = f.document(&f.identity, 1, vec![]);
    let other = SigningKey::generate();
    signed.signature = other
        .sign(Purpose::IdentityDocument, signed.body.clone())
        .signature;
    assert_eq!(
        verify_document(&signed),
        Err(IdentityError::Key(KeyError::BadSignature))
    );
}

#[test]
fn newer_document_replaces_and_older_or_conflicting_is_refused() {
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 5, vec![])).unwrap();
    assert_eq!(
        known.offer_document(&f.document(&f.identity, 5, vec![])),
        Ok(Change::Unchanged)
    );
    assert_eq!(
        known.offer_document(&f.document(&f.identity, 4, vec![])),
        Err(IdentityError::StaleVersion)
    );
    assert_eq!(
        known.offer_document(&f.document(&f.identity, 5, vec![f.device.public()])),
        Err(IdentityError::VersionConflict)
    );
    assert_eq!(
        known.offer_document(&f.document(&f.identity, 6, vec![])),
        Ok(Change::Updated)
    );
    assert_eq!(known.document().version, 6);
}

#[test]
fn a_document_naming_another_recovery_key_is_refused() {
    // A thief with the identity key cannot swap in a recovery key of their own.
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    let thief_recovery = RecoveryKey::generate();
    let forged = sign_document(
        &f.identity,
        &DocumentContent {
            recovery: thief_recovery.public(),
            address: f.address.clone(),
            display_name: "Alice".into(),
            devices: vec![],
            revoked: vec![],
            version: 2,
        },
    );
    assert_eq!(
        known.offer_document(&forged),
        Err(IdentityError::RecoveryMismatch)
    );
}

#[test]
fn rotation_signed_by_recovery_moves_the_identity_and_refuses_the_old_key() {
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 3, vec![])).unwrap();
    let new_identity = SigningKey::generate();
    let statement = sign_rotation(&f.recovery, f.identity.public(), new_identity.public(), 200);
    let change = known.offer_rotation(&statement).unwrap();
    assert_eq!(
        change,
        Change::Rotated {
            old: f.identity.public(),
            new: new_identity.public()
        }
    );
    assert_eq!(known.current_key(), new_identity.public());
    assert!(!known.document_is_current());
    assert_eq!(
        known.offer_document(&f.document(&new_identity, 1, vec![])),
        Ok(Change::Updated)
    );
    assert!(known.document_is_current());
    // A document still signed by the stolen old key is refused.
    assert_eq!(
        known.offer_document(&f.document(&f.identity, 99, vec![])),
        Err(IdentityError::NotCurrentIdentity)
    );
    assert_eq!(
        known.key_history(),
        vec![f.identity.public(), new_identity.public()]
    );
}

#[test]
fn rotation_signed_by_the_identity_key_is_refused() {
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    let thief_key = SigningKey::generate();
    let statement = RotationStatement {
        old_identity_key: f.identity.public().to_vec(),
        new_identity_key: thief_key.public().to_vec(),
        issued_at: 1,
    };
    let signed = f
        .identity
        .sign(Purpose::RotationStatement, statement.encode_to_vec());
    assert_eq!(
        known.offer_rotation(&signed),
        Err(IdentityError::NotRecoveryKey)
    );
}

#[test]
fn rotation_from_a_key_not_in_use_is_refused() {
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    let (unrelated, new) = (SigningKey::generate(), SigningKey::generate());
    let statement = sign_rotation(&f.recovery, unrelated.public(), new.public(), 1);
    assert_eq!(
        known.offer_rotation(&statement),
        Err(IdentityError::UnknownOldKey)
    );
}

#[test]
fn conflicting_rotations_dispute_the_identity() {
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    let (k1, k2) = (SigningKey::generate(), SigningKey::generate());
    let r1 = sign_rotation(&f.recovery, f.identity.public(), k1.public(), 10);
    let r2 = sign_rotation(&f.recovery, f.identity.public(), k2.public(), 11);
    known.offer_rotation(&r1).unwrap();
    assert_eq!(known.offer_rotation(&r1), Ok(Change::Unchanged));
    assert_eq!(known.offer_rotation(&r2), Ok(Change::Disputed));
    assert!(known.is_disputed());
    assert_eq!(
        known.offer_document(&f.document(&k1, 2, vec![])),
        Err(IdentityError::Disputed)
    );
}

#[test]
fn recovery_change_needs_the_current_recovery_key() {
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    let new_recovery = RecoveryKey::generate();
    let thief = RecoveryKey::generate();
    let forged = sign_recovery_change(&thief, f.identity.public(), new_recovery.public(), 1);
    assert_eq!(
        known.offer_recovery_change(&forged),
        Err(IdentityError::NotRecoveryKey)
    );
    let real = sign_recovery_change(&f.recovery, f.identity.public(), new_recovery.public(), 1);
    assert_eq!(
        known.offer_recovery_change(&real),
        Ok(Change::RecoveryChanged)
    );
    // Documents must now name the new recovery key.
    assert_eq!(
        known.offer_document(&f.document(&f.identity, 2, vec![])),
        Err(IdentityError::RecoveryMismatch)
    );
}

#[test]
fn recovery_key_round_trips_through_its_display_form() {
    let key = RecoveryKey::generate();
    let shown = key.to_display();
    // 34 bytes = 272 bits -> 55 base32 characters, in groups of 4.
    assert_eq!(shown.replace('-', "").len(), 55);
    let parsed = RecoveryKey::parse(&shown.to_lowercase().replace('-', " ")).unwrap();
    assert_eq!(parsed.public(), key.public());
}

#[test]
fn recovery_key_typo_is_caught_by_the_checksum() {
    let key = RecoveryKey::from_seed([9; 32]);
    let shown = key.to_display();
    let mut chars: Vec<char> = shown.chars().collect();
    chars[0] = if chars[0] == '0' { '1' } else { '0' };
    let typo: String = chars.into_iter().collect();
    assert_eq!(
        RecoveryKey::parse(&typo).err(),
        Some(IdentityError::BadRecoveryKey)
    );
    assert_eq!(
        RecoveryKey::parse("short").err(),
        Some(IdentityError::BadRecoveryKey)
    );
}

#[test]
fn recovery_key_derives_distinct_sign_and_seal_keys_deterministically() {
    let a = RecoveryKey::from_seed([1; 32]);
    let b = RecoveryKey::from_seed([1; 32]);
    assert_eq!(a.public(), b.public());
    assert_ne!(a.public().sign_key, a.public().seal_key);
}

#[test]
fn a_client_that_missed_two_rotations_follows_them_in_order() {
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    let (k1, k2) = (SigningKey::generate(), SigningKey::generate());
    let r1 = sign_rotation(&f.recovery, f.identity.public(), k1.public(), 1);
    let r2 = sign_rotation(&f.recovery, k1.public(), k2.public(), 2);
    assert!(matches!(
        known.offer_rotation(&r1),
        Ok(Change::Rotated { .. })
    ));
    assert!(matches!(
        known.offer_rotation(&r2),
        Ok(Change::Rotated { .. })
    ));
    assert_eq!(
        known.offer_document(&f.document(&k2, 1, vec![])),
        Ok(Change::Updated)
    );
    assert_eq!(
        known.key_history(),
        vec![f.identity.public(), k1.public(), k2.public()]
    );
}

#[test]
fn conflicting_recovery_changes_dispute_the_identity() {
    // A thief holding the recovery key moves it first; the owner's later
    // change, signed by the same replaced key, must dispute, not be ignored.
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    let (thief, owner) = (RecoveryKey::generate(), RecoveryKey::generate());
    let by_thief = sign_recovery_change(&f.recovery, f.identity.public(), thief.public(), 1);
    let by_owner = sign_recovery_change(&f.recovery, f.identity.public(), owner.public(), 2);
    assert_eq!(
        known.offer_recovery_change(&by_thief),
        Ok(Change::RecoveryChanged)
    );
    assert_eq!(
        known.offer_recovery_change(&by_thief),
        Ok(Change::Unchanged)
    );
    assert_eq!(known.offer_recovery_change(&by_owner), Ok(Change::Disputed));
    assert!(known.is_disputed());
}

#[test]
fn a_rotation_signed_by_a_replaced_recovery_key_disputes_the_identity() {
    let f = Fixture::new();
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    let thief_recovery = RecoveryKey::generate();
    let change = sign_recovery_change(&f.recovery, f.identity.public(), thief_recovery.public(), 1);
    known.offer_recovery_change(&change).unwrap();
    let thief_key = SigningKey::generate();
    let thief_rotation = sign_rotation(&thief_recovery, f.identity.public(), thief_key.public(), 2);
    assert!(matches!(
        known.offer_rotation(&thief_rotation),
        Ok(Change::Rotated { .. })
    ));
    let owner_key = SigningKey::generate();
    let owner_rotation = sign_rotation(&f.recovery, f.identity.public(), owner_key.public(), 3);
    assert_eq!(known.offer_rotation(&owner_rotation), Ok(Change::Disputed));
}

#[test]
fn a_certificate_naming_another_identity_in_its_body_is_refused() {
    let f = Fixture::new();
    let other = SigningKey::generate();
    let certificate = DeviceCertificate {
        identity_key: other.public().to_vec(),
        device_key: f.device.public().to_vec(),
        issued_at: 1,
        label: "Phone".into(),
    };
    let signed = f
        .identity
        .sign(Purpose::DeviceCertificate, certificate.encode_to_vec());
    assert_eq!(
        verify_device_certificate(&f.identity.public(), &signed),
        Err(IdentityError::ForeignDevice)
    );
}

#[test]
fn the_next_document_adds_a_device_and_keeps_everything_else() {
    let f = Fixture::new();
    let gone = SigningKey::generate().public();
    let current = f.document(&f.identity, 4, vec![gone]);
    let phone = SigningKey::generate();
    let certificate = issue_device_certificate(&f.identity, phone.public(), "Phone", 200);
    let next = next_document(&f.identity, &current, |c| {
        add_device(c, &certificate);
        // Adding it twice lists it once.
        add_device(c, &certificate);
    })
    .unwrap();
    let before = verify_document(&current).unwrap();
    let after = verify_document(&next).unwrap();
    assert_eq!(after.version, 5);
    assert_eq!(after.recovery, before.recovery);
    assert_eq!(after.address, before.address);
    assert_eq!(after.display_name, before.display_name);
    assert_eq!(after.revoked, before.revoked);
    assert_eq!(after.devices.len(), 2);
    assert_eq!(after.device(&phone.public()).unwrap().label, "Phone");
    assert!(after.device(&f.device.public()).is_ok());
    // A holder of the old document accepts it as the newer one.
    let mut known = KnownIdentity::first_seen(&current).unwrap();
    assert_eq!(known.offer_document(&next).unwrap(), Change::Updated);
}

#[test]
fn revoking_a_device_drops_its_certificate_and_lists_its_key_once() {
    let f = Fixture::new();
    let phone = SigningKey::generate();
    let certificate = issue_device_certificate(&f.identity, phone.public(), "Phone", 200);
    let current = f.document(&f.identity, 4, vec![]);
    let with_phone = next_document(&f.identity, &current, |c| add_device(c, &certificate)).unwrap();
    let next = next_document(&f.identity, &with_phone, |c| {
        revoke_device(c, &phone.public());
        // Revoking it twice lists it once.
        revoke_device(c, &phone.public());
    })
    .unwrap();
    let after = verify_document(&next).unwrap();
    assert_eq!(after.version, 6);
    assert_eq!(after.devices.len(), 1);
    assert!(after.device(&f.device.public()).is_ok());
    assert_eq!(
        after.device(&phone.public()),
        Err(IdentityError::UnknownDevice)
    );
    assert_eq!(after.revoked, BTreeSet::from([phone.public()]));
    // A holder of the document that listed it takes the revoking one.
    let mut known = KnownIdentity::first_seen(&with_phone).unwrap();
    assert_eq!(known.offer_document(&next).unwrap(), Change::Updated);
}

#[test]
fn past_the_most_revoked_keys_the_oldest_are_dropped() {
    let f = Fixture::new();
    let old: Vec<PublicKey> = (0..MAX_REVOKED)
        .map(|_| SigningKey::generate().public())
        .collect();
    let current = f.document(&f.identity, 1, old.clone());
    let newest = SigningKey::generate().public();
    let next = next_document(&f.identity, &current, |c| revoke_device(c, &newest)).unwrap();
    let body: IdentityDocument = decode(&next.body).unwrap();
    let kept: Vec<Vec<u8>> = old[1..]
        .iter()
        .chain([&newest])
        .map(PublicKey::to_vec)
        .collect();
    assert_eq!(
        body.revoked_devices, kept,
        "the first-listed key went, order kept"
    );
}

#[test]
fn a_version_that_removes_no_device_keeps_the_newest_75_revoked_keys() {
    let f = Fixture::new();
    let key = || SigningKey::generate().public();
    let old: Vec<PublicKey> = (0..MAX_REVOKED).map(|_| key()).collect();
    let list = |device: PublicKey| {
        let certificate = issue_device_certificate(&f.identity, device, "", 200);
        move |c: &mut DocumentContent| add_device(c, &certificate)
    };
    let next = |document: &Signed, change: &dyn Fn(&mut DocumentContent)| {
        next_document(&f.identity, document, |c| change(c)).unwrap()
    };
    let revoked = |document: &Signed| {
        let body: IdentityDocument = decode(&document.body).unwrap();
        body.revoked_devices
    };
    let bytes = |keys: &[PublicKey]| keys.iter().map(PublicKey::to_vec).collect::<Vec<_>>();
    let base = f.document(&f.identity, 1, old.clone());
    let renamed = next(&base, &|c| c.display_name = "Al".into());
    assert_eq!(revoked(&renamed), bytes(&old[25..]));

    // As many devices as a document has room for, then each removed: every
    // removal makes the list longer, and none is dropped from it.
    let devices: Vec<PublicKey> = (0..18).map(|_| key()).collect();
    let mut document = base;
    for device in &devices {
        document = next(&document, &list(*device));
        assert_eq!(revoked(&document), bytes(&old[25..]));
    }
    for (n, device) in devices.iter().enumerate() {
        document = next(&document, &|c| revoke_device(c, device));
        assert_eq!(revoked(&document).len(), 76 + n);
    }
    let last = key();
    document = next(&document, &list(last));
    let kept: Vec<PublicKey> = [&old[43..], &devices[..]].concat();
    assert_eq!(revoked(&document), bytes(&kept));
}

/// A device one side removed stays out, though the other side still lists it
/// and either side's list was shortened since.
#[test]
fn merging_brings_no_removed_device_back_where_a_list_was_shortened() {
    let f = Fixture::new();
    let key = || SigningKey::generate().public();
    let old: Vec<PublicKey> = (0..MAX_REVOKED).map(|_| key()).collect();
    let (phone, tablet) = (key(), key());
    let list = |c: &mut DocumentContent, device: PublicKey| {
        add_device(c, &issue_device_certificate(&f.identity, device, "", 200));
    };
    let next = |document: &Signed, change: &dyn Fn(&mut DocumentContent)| {
        next_document(&f.identity, document, |c| change(c)).unwrap()
    };
    let base = next(&f.document(&f.identity, 1, vec![]), &|c| list(c, phone));
    // One side removes the phone, then lists others and removes them; the
    // other only changes names meanwhile.
    let mut removing = next(&base, &|c| {
        c.revoked = old.clone();
        revoke_device(c, &phone);
    });
    let mut renaming = next(&base, &|c| c.display_name = "0".into());
    for n in 0..20 {
        let other = key();
        removing = next(&removing, &|c| list(c, other));
        removing = next(&removing, &|c| revoke_device(c, &other));
        renaming = next(&renaming, &|c| c.display_name = format!("a{n}"));
        renaming = next(&renaming, &|c| c.display_name = format!("b{n}"));
    }
    renaming = next(&renaming, &|c| list(c, tablet));
    removing = next(&removing, &|c| c.display_name = "Al".into());
    assert!(verify_document(&renaming).unwrap().device(&phone).is_ok());
    for (winner, loser) in [(&removing, &renaming), (&renaming, &removing)] {
        let merged = merge_fork(&f.identity, winner, loser).unwrap();
        let merged = verify_document(&merged).unwrap();
        assert!(merged.device(&phone).is_err());
        assert!(!merged.devices.iter().any(|d| d.device_key == phone));
        assert!(merged.device(&tablet).is_ok());
        assert!(merged.revoked.contains(&phone));
    }

    // The very oldest of a full list, dropped by the merge itself.
    let mut content = DocumentContent {
        recovery: f.recovery.public(),
        address: f.address.clone(),
        display_name: "Alice".into(),
        devices: vec![],
        revoked: [&[phone], &old[..74]].concat(),
        version: 9,
    };
    let winner = sign_document(&f.identity, &content);
    content.revoked = old[74..].to_vec();
    list(&mut content, phone);
    let loser = sign_document(&f.identity, &content);
    let merged = verify_document(&merge_fork(&f.identity, &winner, &loser).unwrap()).unwrap();
    assert!(!merged.devices.iter().any(|d| d.device_key == phone));
}

#[test]
fn a_key_change_moves_the_identity_to_a_document_listing_only_the_new_device() {
    let f = Fixture::new();
    let current = f.document(&f.identity, 3, vec![]);
    let new_identity = SigningKey::generate();
    let new_device = SigningKey::generate();
    let certificate = issue_device_certificate(&new_identity, new_device.public(), "Phone", 200);
    let (statement, document) =
        rotate_identity(&f.recovery, &current, &new_identity, &certificate, 200).unwrap();

    let mut known = KnownIdentity::first_seen(&current).unwrap();
    assert_eq!(
        known.offer_rotation(&statement).unwrap(),
        Change::Rotated {
            old: f.identity.public(),
            new: new_identity.public()
        }
    );
    known.offer_document(&document).unwrap();
    let moved = known.document();
    assert_eq!(moved.identity_key, new_identity.public());
    assert_eq!(
        (moved.address.clone(), moved.version),
        (f.address.clone(), 4)
    );
    assert_eq!(moved.display_name, "Alice");
    let devices: Vec<_> = moved.devices.iter().map(|d| d.device_key).collect();
    assert_eq!(devices, vec![new_device.public()]);
    assert!(moved.revoked.contains(&f.device.public()));
}

#[test]
fn a_key_change_needs_the_recovery_key_the_document_names() {
    let f = Fixture::new();
    let current = f.document(&f.identity, 1, vec![]);
    let new_identity = SigningKey::generate();
    let certificate =
        issue_device_certificate(&new_identity, SigningKey::generate().public(), "Phone", 200);
    let refused = rotate_identity(
        &RecoveryKey::generate(),
        &current,
        &new_identity,
        &certificate,
        200,
    );
    assert!(matches!(refused, Err(IdentityError::NotRecoveryKey)));
}

#[test]
fn only_a_statement_by_the_pinned_recovery_key_moving_this_key_shows_it_rotated_away() {
    let f = Fixture::new();
    let current = f.document(&f.identity, 1, vec![]);
    let new = SigningKey::generate().public();
    let moved = sign_rotation(&f.recovery, f.identity.public(), new, 1);
    assert!(rotated_away(&current, &moved, None));
    let by_another = sign_rotation(&RecoveryKey::generate(), f.identity.public(), new, 1);
    assert!(!rotated_away(&current, &by_another, None));
    let of_another = sign_rotation(&f.recovery, SigningKey::generate().public(), new, 1);
    assert!(!rotated_away(&current, &of_another, None));
}

/// Two documents at version 3 made from one at version 2: a move to
/// another address, and a removal of `removed` made where the move wasn't
/// known yet.
fn fork(f: &Fixture) -> (Signed, Signed, Signed, SigningKey, SigningKey) {
    let (phone, moved_in) = (SigningKey::generate(), SigningKey::generate());
    let base = next_document(&f.identity, &f.document(&f.identity, 1, vec![]), |c| {
        add_device(
            c,
            &issue_device_certificate(&f.identity, phone.public(), "Phone", 1),
        )
    })
    .unwrap();
    let moved = next_document(&f.identity, &base, |c| {
        c.address = Address::parse("alice@c.example").unwrap();
        add_device(
            c,
            &issue_device_certificate(&f.identity, moved_in.public(), "Browser", 1),
        );
    })
    .unwrap();
    let removal = next_document(&f.identity, &base, |c| revoke_device(c, &phone.public())).unwrap();
    (base, moved, removal, phone, moved_in)
}

#[test]
fn a_version_that_changes_the_address_says_where_it_moved_from_and_the_next_one_doesnt() {
    let f = Fixture::new();
    let (base, moved, removal, _, _) = fork(&f);
    assert_eq!(verify_document(&base).unwrap().moved_from, None);
    assert_eq!(verify_document(&removal).unwrap().moved_from, None);
    assert_eq!(
        verify_document(&moved).unwrap().moved_from,
        Some(f.address.clone())
    );
    let after = next_document(&f.identity, &moved, |c| c.display_name = "Al".into()).unwrap();
    assert_eq!(verify_document(&after).unwrap().moved_from, None);

    // A document claiming to move from where it already is is malformed.
    let body = IdentityDocument {
        moved_from: "alice@c.example".into(),
        ..decode::<IdentityDocument>(&moved.body).unwrap()
    };
    let forged = f
        .identity
        .sign(Purpose::IdentityDocument, body.encode_to_vec());
    assert_eq!(verify_document(&forged), Err(IdentityError::BadAddress));
}

/// A copy of the identity key signed versions that move the account, leave
/// the phone and the tablet out, the one without revoking it, and list a
/// device of its own.
#[test]
fn taking_a_version_back_lists_the_devices_that_stay_from_any_version() {
    let f = Fixture::new();
    let (base, _, _, phone, _) = fork(&f);
    let (old, gone) = (
        SigningKey::generate().public(),
        SigningKey::generate().public(),
    );
    let base = next_document(&f.identity, &base, |c| c.revoked.push(old)).unwrap();
    let (tablet, theirs) = (SigningKey::generate(), SigningKey::generate());
    let with_tablet = next_document(&f.identity, &base, |c| {
        c.revoked.push(gone);
        add_device(
            c,
            &issue_device_certificate(&f.identity, tablet.public(), "Tablet", 1),
        );
    })
    .unwrap();
    let forged = next_document(&f.identity, &with_tablet, |c| {
        c.address = Address::parse("alice@c.example").unwrap();
        c.display_name = "Mallory".into();
        c.devices.pop();
        revoke_device(c, &phone.public());
        add_device(
            c,
            &issue_device_certificate(&f.identity, theirs.public(), "Theirs", 1),
        );
    })
    .unwrap();
    let before = verify_document(&base).unwrap();
    let listed = |d: &Document| d.devices.iter().map(|d| d.device_key).collect::<Vec<_>>();
    let mut stay = listed(&before);
    stay.push(tablet.public());
    let back = take_back(
        &f.identity,
        &forged,
        &[base, with_tablet],
        &stay,
        f.address.clone(),
    )
    .unwrap();
    let back = verify_document(&back).unwrap();
    assert_eq!(back.version, verify_document(&forged).unwrap().version + 1);
    assert_eq!(back.address, f.address);
    assert_eq!(back.display_name, before.display_name);
    assert_eq!(listed(&back), stay);
    assert_eq!(back.revoked, BTreeSet::from([old, gone, theirs.public()]));
}

#[test]
fn of_two_documents_at_one_version_a_move_wins_else_the_lower_digest() {
    let f = Fixture::new();
    let (base, moved, removal, _, _) = fork(&f);
    // Whichever order a device meets them in.
    assert_eq!(fork_winner(&moved, &removal).unwrap(), &moved);
    assert_eq!(fork_winner(&removal, &moved).unwrap(), &moved);

    // With no move among them, or both moving, the lower digest.
    let digest = |s: &Signed| verify_document(s).unwrap().digest;
    let lower = |a: &'static str, x: &Signed, y: &Signed| {
        let w = if digest(x) < digest(y) {
            x.clone()
        } else {
            y.clone()
        };
        assert_eq!(fork_winner(x, y).unwrap(), &w, "{a}");
        assert_eq!(fork_winner(y, x).unwrap(), &w, "{a}");
    };
    let renamed = next_document(&f.identity, &base, |c| c.display_name = "Al".into()).unwrap();
    lower("no move", &renamed, &removal);
    let elsewhere = next_document(&f.identity, &base, |c| {
        c.address = Address::parse("alice@d.example").unwrap()
    })
    .unwrap();
    lower("both move", &moved, &elsewhere);

    // Documents of other versions or identities are no fork.
    assert!(fork_winner(&moved, &f.document(&f.identity, 3, vec![])).is_ok());
    assert_eq!(
        fork_winner(&moved, &f.document(&f.identity, 4, vec![])),
        Err(IdentityError::Malformed)
    );
    let stranger = Fixture::new();
    assert_eq!(
        fork_winner(&moved, &stranger.document(&stranger.identity, 3, vec![])),
        Err(IdentityError::Malformed)
    );
}

#[test]
fn the_losing_change_is_applied_again_on_top_of_the_winner() {
    let f = Fixture::new();
    let (_, moved, removal, phone, moved_in) = fork(&f);
    let merged = verify_document(&merge_fork(&f.identity, &moved, &removal).unwrap()).unwrap();
    assert_eq!(merged.version, 4);
    assert_eq!(merged.address.to_string(), "alice@c.example");
    assert!(merged.device(&moved_in.public()).is_ok());
    assert!(merged.device(&f.device.public()).is_ok());
    assert_eq!(
        merged.device(&phone.public()),
        Err(IdentityError::UnknownDevice)
    );
    assert!(merged.revoked.contains(&phone.public()));

    // A device the loser lists and the winner doesn't is listed; one the
    // winner revoked stays out, whatever the loser lists.
    let tablet = SigningKey::generate();
    let added = next_document(&f.identity, &moved, |c| {
        add_device(
            c,
            &issue_device_certificate(&f.identity, tablet.public(), "Tablet", 1),
        )
    })
    .unwrap();
    let revoking = next_document(&f.identity, &moved, |c| {
        revoke_device(c, &moved_in.public())
    })
    .unwrap();
    let merged = verify_document(&merge_fork(&f.identity, &revoking, &added).unwrap()).unwrap();
    assert!(merged.device(&tablet.public()).is_ok());
    assert!(
        !merged
            .devices
            .iter()
            .any(|d| d.device_key == moved_in.public())
    );
    // Each device listed once.
    let keys: BTreeSet<PublicKey> = merged.devices.iter().map(|d| d.device_key).collect();
    assert_eq!(keys.len(), merged.devices.len());
}

#[test]
fn a_document_carrying_its_recovery_change_is_followed_from_the_old_key() {
    let f = Fixture::new();
    let first = f.document(&f.identity, 1, vec![]);
    let mut known = KnownIdentity::first_seen(&first).unwrap();
    let second = RecoveryKey::generate();
    let third = RecoveryKey::generate();
    let changed = change_recovery(&f.identity, &first, &f.recovery, &second, 10).unwrap();
    let again = change_recovery(&f.identity, &changed, &second, &third, 20).unwrap();
    // Two changes behind: both are followed, in order.
    assert_eq!(known.offer_document(&again), Ok(Change::Updated));
    assert_eq!(known.recovery().sign_key, third.signing_key().public());
    assert_eq!(known.document().version, 3);
    // A later plain update carries them on.
    let later = next_document(&f.identity, &again, |_| {}).unwrap();
    let mut from_first = KnownIdentity::first_seen(&first).unwrap();
    assert_eq!(from_first.offer_document(&later), Ok(Change::Updated));
}

#[test]
fn a_recovery_change_needs_the_key_the_document_names() {
    let f = Fixture::new();
    let first = f.document(&f.identity, 1, vec![]);
    let thief = RecoveryKey::generate();
    assert!(matches!(
        change_recovery(&f.identity, &first, &thief, &RecoveryKey::generate(), 1),
        Err(IdentityError::NotRecoveryKey)
    ));
    // A carried change signed by another key is not followed: the identity
    // key alone cannot replace the recovery key.
    let forged = sign_recovery_change(&thief, f.identity.public(), thief.public(), 1);
    let content = |recovery: RecoveryPublic| DocumentContent {
        recovery,
        address: f.address.clone(),
        display_name: "Alice".into(),
        devices: vec![],
        revoked: vec![],
        version: 2,
    };
    let carrying = sign_full(&f.identity, &content(thief.public()), None, vec![forged]);
    let mut known = KnownIdentity::first_seen(&first).unwrap();
    assert_eq!(
        known.offer_document(&carrying),
        Err(IdentityError::RecoveryMismatch)
    );
    assert_eq!(known.recovery().sign_key, f.recovery.signing_key().public());
}

#[test]
fn two_recovery_changes_from_one_key_dispute_the_identity() {
    let f = Fixture::new();
    let first = f.document(&f.identity, 1, vec![]);
    let mut known = KnownIdentity::first_seen(&first).unwrap();
    let owner = change_recovery(
        &f.identity,
        &first,
        &f.recovery,
        &RecoveryKey::generate(),
        1,
    )
    .unwrap();
    assert_eq!(known.offer_document(&owner), Ok(Change::Updated));
    // Someone else holding the old recovery key changes it too.
    let thief = change_recovery(
        &f.identity,
        &first,
        &f.recovery,
        &RecoveryKey::generate(),
        2,
    )
    .unwrap();
    assert_eq!(known.offer_document(&thief), Err(IdentityError::Disputed));
    assert!(known.is_disputed());
}

#[test]
fn a_rotation_after_a_recovery_change_is_followed_from_the_old_key() {
    let f = Fixture::new();
    let first = f.document(&f.identity, 1, vec![]);
    let mut known = KnownIdentity::first_seen(&first).unwrap();
    let second = RecoveryKey::generate();
    let changed = change_recovery(&f.identity, &first, &f.recovery, &second, 10).unwrap();
    let new_identity = SigningKey::generate();
    let certificate = issue_device_certificate(&new_identity, f.device.public(), "Laptop", 11);
    let (statement, next) =
        rotate_identity(&second, &changed, &new_identity, &certificate, 11).unwrap();
    known.follow_recovery_changes(&verify_document(&next).unwrap());
    assert!(matches!(
        known.offer_rotation(&statement),
        Ok(Change::Rotated { .. })
    ));
    assert_eq!(known.offer_document(&next), Ok(Change::Updated));
}

#[test]
fn what_is_known_follows_only_from_a_document_whose_recovery_key_signed_it() {
    let f = Fixture::new();
    let first = f.document(&f.identity, 1, vec![]);
    let second = RecoveryKey::generate();
    let changed = change_recovery(&f.identity, &first, &f.recovery, &second, 10).unwrap();
    let new_identity = SigningKey::generate();
    let certificate = issue_device_certificate(&new_identity, f.device.public(), "Laptop", 11);
    let (statement, next) =
        rotate_identity(&second, &changed, &new_identity, &certificate, 11).unwrap();
    let mut known = KnownIdentity::first_seen(&first).unwrap();
    known.follow_recovery_changes(&verify_document(&next).unwrap());
    known.offer_rotation(&statement).unwrap();
    // Held from before the recovery key changed, and from after.
    for held in [&first, &changed] {
        assert!(known.follows_from(&verify_document(held).unwrap()));
    }

    // The same change, pinned by someone who had the identity key alone.
    let theirs = RecoveryKey::generate();
    let pinned = sign_document(
        &f.identity,
        &DocumentContent {
            recovery: theirs.public(),
            address: verify_document(&first).unwrap().address,
            display_name: "Alice".into(),
            devices: vec![],
            revoked: vec![],
            version: 1,
        },
    );
    let mut known = KnownIdentity::first_seen(&pinned).unwrap();
    assert!(!known.follows_from(&verify_document(&first).unwrap()));
    let statement = sign_rotation(&theirs, f.identity.public(), new_identity.public(), 12);
    known.offer_rotation(&statement).unwrap();
    assert!(!known.follows_from(&verify_document(&first).unwrap()));

    // Nor does it once that key has named the first one: what counts is
    // the key that signed the rotation, not the one in use since.
    let back = sign_recovery_change(&theirs, new_identity.public(), f.recovery.public(), 13);
    assert_eq!(
        known.offer_recovery_change(&back),
        Ok(Change::RecoveryChanged)
    );
    assert!(!known.follows_from(&verify_document(&first).unwrap()));
}

#[test]
fn a_document_keeps_only_the_newest_recovery_changes() {
    let f = Fixture::new();
    let mut document = f.document(&f.identity, 1, vec![]);
    let mut recovery = RecoveryKey::from_seed([1; 32]);
    document = change_recovery(&f.identity, &document, &f.recovery, &recovery, 0).unwrap();
    for n in 2..=(MAX_RECOVERY_CHANGES as u8 + 2) {
        let next = RecoveryKey::from_seed([n; 32]);
        document = change_recovery(&f.identity, &document, &recovery, &next, 0).unwrap();
        recovery = next;
    }
    let carried = verify_document(&document).unwrap().recovery_changes;
    assert_eq!(carried.len(), MAX_RECOVERY_CHANGES);
    // Someone who pinned a key from before the kept changes no longer follows.
    let mut known = KnownIdentity::first_seen(&f.document(&f.identity, 1, vec![])).unwrap();
    assert_eq!(
        known.offer_document(&document),
        Err(IdentityError::RecoveryMismatch)
    );
}

#[test]
fn a_device_that_missed_a_recovery_change_sees_a_key_change_signed_by_the_new_recovery_key() {
    let f = Fixture::new();
    let first = f.document(&f.identity, 1, vec![]);
    let second_recovery = RecoveryKey::generate();
    let changed = change_recovery(&f.identity, &first, &f.recovery, &second_recovery, 1).unwrap();
    let new_identity = SigningKey::generate();
    let certificate = issue_device_certificate(&new_identity, f.device.public(), "Laptop", 2);
    let (statement, rotated) =
        rotate_identity(&second_recovery, &changed, &new_identity, &certificate, 2).unwrap();
    // Through the home's newer document, which carries the change.
    assert!(rotated_away(&first, &statement, Some(&rotated)));
    // A newer document whose changes don't lead to the signing key shows
    // nothing.
    assert!(!rotated_away(&first, &statement, Some(&first)));
    // The replaced recovery key signing a key change is not taken.
    let by_old = sign_rotation(&f.recovery, f.identity.public(), new_identity.public(), 3);
    assert!(!rotated_away(&first, &by_old, Some(&rotated)));
    // A document the home made up, naming a recovery key of its own,
    // leads nowhere: a key change that key signs is not taken.
    let forger = Fixture::new();
    let forged = forger.document(&forger.identity, 9, vec![]);
    let by_forger = sign_rotation(
        &forger.recovery,
        f.identity.public(),
        forger.identity.public(),
        3,
    );
    assert!(!rotated_away(&first, &by_forger, Some(&forged)));
}

#[test]
fn a_document_at_the_largest_version_has_no_next_one_but_a_new_key_does() {
    let f = Fixture::new();
    let last = f.document(&f.identity, u64::MAX, vec![]);
    let next = next_document(&f.identity, &last, |_| {});
    assert_eq!(next.unwrap_err(), IdentityError::Malformed);
    let new = SigningKey::generate();
    let certificate = issue_device_certificate(&new, f.device.public(), "Laptop", 200);
    let (statement, first) = rotate_identity(&f.recovery, &last, &new, &certificate, 200).unwrap();
    assert_eq!(verify_document(&first).unwrap().version, 1);
    let mut known = KnownIdentity::first_seen(&last).unwrap();
    known.offer_rotation(&statement).unwrap();
    assert_eq!(known.offer_document(&first), Ok(Change::Updated));
}

#[test]
fn a_version_leaps_above_the_time_in_milliseconds() {
    let now = 1_800_000_000;
    let most = (now + 600) * 1_000;
    assert!(!version_leaps(most, now));
    assert!(version_leaps(most + 1, now));
    assert!(!version_leaps(most + 1, now + 1));
    assert!(!version_leaps(u64::MAX, u64::MAX));
}

/// Every release reads a certificate as those before the field do.
#[test]
fn a_certificate_says_which_saved_lists_its_device_started_from() {
    use crate::account::VaultKey;
    let (identity, vault) = (SigningKey::generate(), VaultKey::generate());
    let secrets = Secrets::generate();
    let devices: Vec<PublicKey> = (0..5).map(|_| SigningKey::generate().public()).collect();
    let started = |device: &PublicKey, start| {
        issue_own_certificate(&identity, &secrets, *device, "Laptop", 7, Some(start))
    };
    // One whose field is of another type.
    let mut odd = decode::<DeviceCertificate>(&started(&devices[3], vec![]).body)
        .unwrap()
        .encode_to_vec();
    moose_proto::encoding::uint64::encode(90, &5, &mut odd);
    let certificates = vec![
        started(&devices[0], vault.seal_start(&devices[0], 41)),
        issue_device_certificate(&identity, devices[1], "Phone", 7),
        // Taken from another device's.
        started(&devices[2], vault.seal_start(&devices[0], 41)),
        identity.sign(Purpose::DeviceCertificate, odd),
        started(&devices[4], vault.seal_start(&devices[4], u64::MAX)),
    ];
    let content = DocumentContent {
        recovery: RecoveryKey::generate().public(),
        address: Address::parse("ana@home.example").unwrap(),
        display_name: "Ana".into(),
        devices: certificates.clone(),
        revoked: vec![],
        version: 1,
    };
    let document = sign_document(&identity, &content);
    let read = |document: &Signed, vault: &VaultKey| {
        let starts = device_starts(document).unwrap().into_iter();
        let open = |(device, sealed): (PublicKey, Vec<u8>)| {
            assert_eq!(sealed.len(), 48);
            Some((device, vault.open_start(&device, &sealed)?))
        };
        starts.filter_map(open).collect::<Vec<_>>()
    };
    let said = vec![(devices[0], 41), (devices[4], u64::MAX)];
    assert_eq!(read(&document, &vault), said);
    assert_eq!(read(&document, &VaultKey::generate()), []);
    let verified = verify_document(&document).unwrap();
    assert_eq!(verified.devices.len(), 5);
    // Later versions, whoever makes them, carry the certificates as signed.
    let next = next_document(&identity, &document, |c| {
        revoke_device(c, &devices[4]);
    })
    .unwrap();
    assert_eq!(read(&next, &vault), said[..1]);
    let body: IdentityDocument = decode(&next.body).unwrap();
    assert_eq!(body.devices, certificates[..4]);
    // A member key's document says nothing of it.
    let member = SigningKey::generate();
    let as_member = crate::member::document(
        &member,
        RecoveryKey::generate().public(),
        &verify_document(&next).unwrap(),
    );
    assert_eq!(device_starts(&as_member).unwrap(), []);
}

#[test]
fn a_devices_name_and_time_are_only_for_the_accounts_own_devices() {
    let (f, secrets) = (Fixture::new(), Secrets::generate());
    let device = SigningKey::generate().public();
    let time = 20_000 * 86_400 + 12_345;
    let own = issue_own_certificate(
        &f.identity,
        &secrets,
        device,
        "Firefox on Linux",
        time,
        None,
    );
    let seen = verify_device_certificate(&f.identity.public(), &own).unwrap();
    assert_eq!((seen.label.as_str(), seen.issued_at), ("", 20_000 * 86_400));
    assert!(!own.body.windows(7).any(|w| w == b"Firefox"));

    let base = f.document(&f.identity, 1, vec![]);
    let next = next_document(&f.identity, &base, |c| add_device(c, &own)).unwrap();
    let details = Details {
        label: "Firefox on Linux".into(),
        issued_at: time,
    };
    assert_eq!(
        own_details(&secrets, &next).unwrap(),
        vec![(device, details.clone())]
    );
    // The account still reads it once it has a newer secret.
    let renewed = secrets.renewed();
    assert_eq!(
        own_details(&renewed, &next).unwrap(),
        vec![(device, details)]
    );
    // Nobody else's secret opens it, nor an earlier one what came later.
    assert_eq!(own_details(&Secrets::generate(), &next).unwrap(), vec![]);
    let later = issue_own_certificate(&f.identity, &renewed, device, "Tablet", time, None);
    let later = next_document(&f.identity, &base, |c| add_device(c, &later)).unwrap();
    assert_eq!(own_details(&secrets, &later).unwrap(), vec![]);
    // Every name makes it as long.
    let long = issue_own_certificate(&f.identity, &secrets, device, &"é".repeat(40), time, None);
    let short = issue_own_certificate(&f.identity, &secrets, device, "", time, None);
    assert_eq!(long.body.len(), short.body.len());
    let with_long = next_document(&f.identity, &base, |c| add_device(c, &long)).unwrap();
    assert_eq!(
        own_details(&secrets, &with_long).unwrap()[0].1.label,
        "é".repeat(12)
    );
}

#[test]
fn names_a_document_gave_to_anyone_are_hidden_by_its_next_version() {
    let (f, secrets) = (Fixture::new(), Secrets::generate());
    let phone = SigningKey::generate().public();
    let started = certify(
        &f.identity,
        phone,
        "Phone",
        90_000,
        DeviceStart {
            saved_lists: Some(vec![7; 48]),
            details: None,
        },
    );
    let base = next_document(&f.identity, &f.document(&f.identity, 1, vec![]), |c| {
        add_device(c, &started)
    })
    .unwrap();
    let hidden = hide_details(&f.identity, &secrets, &base).unwrap().unwrap();
    let (before, after) = (
        verify_document(&base).unwrap(),
        verify_document(&hidden).unwrap(),
    );
    assert_eq!(after.version, before.version + 1);
    let keys = |d: &Document| d.devices.iter().map(|d| d.device_key).collect::<Vec<_>>();
    assert_eq!(keys(&after), keys(&before));
    assert!(
        after
            .devices
            .iter()
            .all(|d| d.label.is_empty() && d.issued_at % 86_400 == 0)
    );
    let own = own_details(&secrets, &hidden).unwrap();
    assert!(own.contains(&(
        phone,
        Details {
            label: "Phone".into(),
            issued_at: 90_000
        }
    )));
    assert_eq!(device_starts(&hidden).unwrap(), vec![(phone, vec![7; 48])]);
    // A second time there is nothing to hide.
    assert_eq!(hide_details(&f.identity, &secrets, &hidden), Ok(None));
}

#[test]
fn a_recovery_key_tells_its_own_account_from_any_other() {
    let recovery = RecoveryKey::generate();
    let account = RecoveryAccount {
        home: Host::parse("chat.example").unwrap(),
        name: "ana".into(),
        identity: SigningKey::generate().public(),
        number: 7,
    };
    let said = recovery.say_account(&account);
    assert_eq!(recovery.read_account(&said), Ok(Some(account.clone())));
    // Said by the key before this one, or the one after.
    assert_eq!(RecoveryKey::generate().read_account(&said), Ok(None));
    // Any byte changed: another key's word, or nobody's.
    for at in 0..said.len() {
        let mut other = said.clone();
        other[at] ^= 1;
        match recovery.read_account(&other) {
            Ok(None) => assert!(at < 32, "{at}"),
            read => assert!(at >= 32 && read.is_err(), "{at}: {read:?}"),
        }
    }
    for len in 0..said.len() {
        assert!(!matches!(recovery.read_account(&said[..len]), Ok(Some(_))));
    }
    // The key's other signatures say nothing of an account, even over the
    // same bytes, and its public half doesn't check this one.
    let body = said[..said.len() - 64].to_vec();
    for purpose in [Purpose::RecoveryAccount, Purpose::RecoveryOrder] {
        let signed = recovery.signing_key().sign(purpose, body.clone());
        let other = [signed.body, signed.signature].concat();
        assert!(recovery.read_account(&other).is_err());
    }
}
