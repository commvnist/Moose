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
    let (identity, signed, ana) = identity_with(&[&laptop], &[]);
    let member = MemberKeys::generate();
    let profile = profile(&identity, &signed, &member.key.public());
    assert_eq!(open_profile(&profile, &member.key.public()).unwrap(), ana);
    // Copied beside another member key, it names a key no one else holds.
    let other = MemberKeys::generate();
    assert!(open_profile(&profile, &other.key.public()).is_err());
    // A binding signed by another identity is refused.
    let mallory = SigningKey::generate();
    let forged = super::profile(&mallory, &signed, &member.key.public());
    assert!(open_profile(&forged, &member.key.public()).is_err());
    assert!(open_profile(b"not a profile", &member.key.public()).is_err());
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
