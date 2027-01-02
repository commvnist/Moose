use super::*;
use crate::identity::{RecoveryKey, issue_device_certificate, sign_document};

fn identity_with(
    devices: &[&SigningKey],
    revoked: &[&SigningKey],
) -> (SigningKey, Signed, Document) {
    let identity = SigningKey::generate();
    let content = DocumentContent {
        recovery: RecoveryKey::generate().public(),
        address: Address::parse("ana@example.com").unwrap(),
        display_name: "Ana".into(),
        devices: devices
            .iter()
            .map(|d| issue_device_certificate(&identity, d.public(), "Firefox on Linux", 7))
            .collect(),
        revoked: revoked.iter().map(|d| d.public()).collect(),
        version: 3,
    };
    let signed = sign_document(&identity, &content);
    let document = verify_document(&signed).unwrap();
    (identity, signed, document)
}

#[test]
fn every_device_derives_the_same_member_document_naming_nothing_of_the_identity() {
    let (laptop, phone, lost) = (
        SigningKey::generate(),
        SigningKey::generate(),
        SigningKey::generate(),
    );
    let (_, _, ana) = identity_with(&[&laptop, &phone, &lost], &[&lost]);
    let member = MemberKeys::generate();
    let signed = member.document(&ana);
    let document = verify_document(&signed).unwrap();
    assert_eq!(document.identity_key, member.key.public());
    assert!(is_member_address(&document.address));
    assert_eq!(document.address, address(&member.key.public()));
    assert_eq!(document.display_name, "");
    assert_eq!(document.version, ana.version);
    // Each live device signs as its own member device key, unlabelled.
    for device in [&laptop, &phone] {
        let mine = device_key(&member.key, &device.public());
        let listed = document.device(&mine.public()).unwrap();
        assert_eq!((listed.label.as_str(), listed.issued_at), ("", 0));
        assert_ne!(mine.public(), device.public());
    }
    assert!(
        document
            .device(&device_key(&member.key, &lost.public()).public())
            .is_err()
    );
    // Made again (another device), it is the same document.
    assert_eq!(
        verify_document(&member.document(&ana)).unwrap().digest,
        document.digest
    );
    // Another member key gives other device keys.
    let other = MemberKeys::generate();
    assert_ne!(
        device_key(&other.key, &laptop.public()).public(),
        device_key(&member.key, &laptop.public()).public()
    );
}

#[test]
fn a_profile_shows_its_identity_only_for_the_member_key_it_names() {
    let laptop = SigningKey::generate();
    let (identity, _, ana) = identity_with(&[&laptop], &[]);
    let member = MemberKeys::generate();
    let key = member.key.public();
    let profile = profile(&identity, &ana, &key);
    assert_eq!(open_profile(&profile, &key).unwrap(), Profile::from(&ana));
    // Copied beside another member key, it names a key no one else holds.
    let other = MemberKeys::generate();
    assert!(open_profile(&profile, &other.key.public()).is_err());
    // One signed by another identity, or altered, is refused.
    let mallory = SigningKey::generate();
    let forged = |sign: &dyn Fn(MemberBinding) -> Signed| {
        let mut made = MemberProfile::decode(profile.as_slice()).unwrap();
        let signed = made.binding.take().unwrap();
        made.binding = Some(sign(MemberBinding::decode(signed.body.as_slice()).unwrap()));
        open_profile(&made.encode_to_vec(), &key).is_ok()
    };
    let by =
        |who: &SigningKey, b: MemberBinding| who.sign(Purpose::MemberBinding, b.encode_to_vec());
    assert!(forged(&|b| by(&identity, b)));
    assert!(!forged(&|b| by(&mallory, b)));
    let signature = by(&identity, MemberBinding::default()).signature;
    assert!(!forged(&|b| Signed {
        body: b.encode_to_vec(),
        signature: signature.clone(),
        second: Vec::new(),
    }));
    assert!(open_profile(b"not a profile", &member.key.public()).is_err());
}

/// Texts from before 0.18 stay in the history of a community, and what an
/// app of then saved is read once.
#[test]
fn a_profile_that_holds_the_whole_document_is_still_read() {
    let (identity, document, ana) = identity_with(&[&SigningKey::generate()], &[]);
    let key = MemberKeys::generate().key.public();
    let old = |by: &SigningKey| {
        let binding = MemberBinding {
            identity_key: by.public().to_vec(),
            member_key: key.to_vec(),
            ..Default::default()
        };
        MemberProfile {
            identity_document: Some(document.clone()),
            binding: Some(by.sign(Purpose::MemberBinding, binding.encode_to_vec())),
        }
        .encode_to_vec()
    };
    let read = open_profile(&old(&identity), &key).unwrap();
    assert_eq!(read, Profile::from(&ana));
    assert!(open_profile(&old(&SigningKey::generate()), &key).is_err());
}

/// It goes with every text, so it must not grow with an account.
#[test]
fn a_profile_is_as_short_for_many_devices_as_for_one() {
    let size = |devices: usize| {
        let devices: Vec<_> = (0..devices).map(|_| SigningKey::generate()).collect();
        let devices: Vec<_> = devices.iter().collect();
        let (identity, _, ana) = identity_with(&devices, &devices[1..]);
        profile(&identity, &ana, &MemberKeys::generate().key.public()).len()
    };
    assert_eq!(size(1), size(20));
    assert!(size(1) < 300, "{}", size(1));
}

/// The room every message has for who its sender is holds the longest name,
/// address and certificate there can be.
#[test]
fn the_longest_profile_and_certificate_fit_the_room_of_a_message() {
    let (identity, recovery) = (SigningKey::generate(), RecoveryKey::generate());
    let host = [vec!["a".repeat(63); 3], vec!["b".repeat(61)]].concat();
    let host = format!("{}:65535", host.join("."));
    let content = DocumentContent {
        recovery: recovery.public(),
        address: Address::parse(&format!("{}@{host}", "n".repeat(32))).unwrap(),
        display_name: "😀".repeat(MAX_NAME + 1),
        devices: vec![],
        revoked: vec![],
        version: u64::MAX,
    };
    let document = verify_document(&sign_document(&identity, &content)).unwrap();
    let member = MemberKeys::generate().key;
    let key = member.public();
    let profile = bound_profile(&identity, &document, &member);
    let device = SigningKey::generate().public();
    let lists = Some(vec![1; 48]);
    let certificate = crate::identity::issue_own_certificate(
        &identity,
        &crate::secrets::Secrets::generate(),
        device,
        "Firefox on Windows",
        u64::from(u32::MAX),
        lists,
    );
    // And a text's profile key, each with the lengths before it, and the number
    // of the account secret.
    let beside = certificate.encoded_len() + 3 + 34 + 2 + 4;
    let room = in_room(&profile, beside);
    assert_eq!(room.len() + beside, SENDER_BYTES);
    // No more room than that takes.
    let spare = SENDER_BYTES - beside - profile.len() - 2;
    assert!(spare <= 8, "{spare}");
    assert_eq!(out_of_room(&room), profile);
    let shown = open_profile(out_of_room(&room), &key).unwrap();
    assert_eq!(shown.display_name.chars().count(), MAX_NAME);
    // Nobody's, and one that breaks off.
    assert_eq!(in_room(&[], beside).len() + beside, SENDER_BYTES);
    assert!(out_of_room(&in_room(&[], beside)).is_empty());
    assert!(out_of_room(&[]).is_empty() && out_of_room(&room[..60]).is_empty());
}

#[test]
fn only_the_identity_recovery_key_opens_the_member_recovery_key() {
    let identity_recovery = RecoveryKey::generate();
    let member = MemberKeys::generate();
    let seal_key: [u8; 32] = identity_recovery.public().seal_key.try_into().unwrap();
    let sealed = member.seal_recovery(&seal_key);
    let opened = open_recovery(&identity_recovery, &sealed).unwrap();
    assert_eq!(opened.public(), member.recovery.public());
    assert!(open_recovery(&RecoveryKey::generate(), &sealed).is_none());
}

#[test]
fn member_addresses_are_m_and_sixteen_base32_characters_at_member_invalid() {
    let key = SigningKey::from_seed(&[9; 32]);
    let a = address(&key.public());
    assert_eq!(a.host().as_str(), "member.invalid");
    assert_eq!(a.name().len(), 18);
    assert!(a.name().starts_with("m-"));
    assert_eq!(
        Address::parse(&format!("{}@{}", a.name(), a.host())).unwrap(),
        a
    );
    assert_eq!(base32(&[0xff; 5]), "77777777");
    assert_eq!(base32(b"f"), "my");
}

/// What a member key's log entry holds, by hand: HKDF-SHA-256 and SHA-256 over
/// the same bytes made these.
#[test]
fn a_member_keys_salt_and_commitment_are_these() {
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    let (member, identity) = (
        SigningKey::from_seed(&[7; 32]),
        SigningKey::from_seed(&[9; 32]),
    );
    let salt = salt(&member);
    assert_eq!(
        hex(&salt),
        "faeb8da3476ea8fae1ea3b09f8f8b0bec53a793672b2634e9d3ed97ca0a1674a"
    );
    assert_eq!(
        hex(&commitment(&salt, &member.public(), &identity.public())),
        "56503250c26a2e45a44c06e1d63bcd1fed6c9522291e3405f3d58109a6c40806"
    );
}

#[test]
fn a_commitment_opens_to_one_identity_behind_one_member_key_whatever_else_of_them_changes() {
    let laptop = SigningKey::generate();
    let (identity, _, ana) = identity_with(&[&laptop], &[]);
    let member = MemberKeys::generate().key;
    let key = member.public();
    let bound = commitment(&salt(&member), &key, &identity.public());
    let shown = |who: &SigningKey, document: &Document, member: &SigningKey| {
        open_profile(&bound_profile(who, document, member), &member.public()).unwrap()
    };
    assert_eq!(shown(&identity, &ana, &member).salt, Some(salt(&member)));
    assert!(shown(&identity, &ana, &member).opens(&bound, &key));
    // At another home, by another name, with other devices and recovery key.
    let elsewhere = DocumentContent {
        recovery: RecoveryKey::generate().public(),
        address: Address::parse("anna@there.example").unwrap(),
        display_name: "Anna".into(),
        devices: vec![],
        revoked: vec![],
        version: 9,
    };
    let moved = verify_document(&sign_document(&identity, &elsewhere)).unwrap();
    assert!(shown(&identity, &moved, &member).opens(&bound, &key));
    // Somebody else, or the same person in another community.
    let (other, _, eve) = identity_with(&[&laptop], &[]);
    assert!(!shown(&other, &eve, &member).opens(&bound, &key));
    let there = MemberKeys::generate().key;
    assert!(!shown(&identity, &ana, &there).opens(&bound, &there.public()));
    // One that brings no salt, as before 0.18.
    let before = open_profile(&profile(&identity, &ana, &key), &key).unwrap();
    assert!(before.salt.is_none() && !before.opens(&bound, &key));
}
