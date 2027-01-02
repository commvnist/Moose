use moose_proto::v1::community_entry::Change;

use super::*;
use moose_crypto::keys::Signer;
use moose_identity::address::Address;
use moose_identity::identity::{
    DocumentContent, RecoveryKey, add_device, issue_device_certificate, next_document,
    revoke_device, sign_document,
};
use moose_identity::secrets::Secrets;
use moose_log::community::sign_entry;

const T0: u64 = 1_750_000_000;

fn signer<'a>(identity: &SigningKey, device: &'a SigningKey) -> Signer<'a> {
    Signer {
        account: identity.public(),
        device,
    }
}

/// A community of one, with its names key.
struct Place {
    identity: SigningKey,
    device: SigningKey,
    log: Community,
    key: NamesKey,
    document: Signed,
}

impl Place {
    fn new() -> Self {
        let (identity, device) = (SigningKey::generate(), SigningKey::generate());
        Self::of(identity, device)
    }

    fn of(identity: SigningKey, device: SigningKey) -> Self {
        let certificate = issue_device_certificate(&identity, device.public(), "Laptop", 1);
        let document = sign_document(
            &identity,
            &DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("ada@home.example").unwrap(),
                display_name: "Ada".into(),
                devices: vec![certificate],
                revoked: vec![],
                version: 1,
            },
        );
        let (key, id) = names::new_key(Secrets::first(identity.to_seed()).newest());
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            owner_document: Some(document.clone()),
            names_key_id: id.to_vec(),
            ..Default::default()
        });
        let entry = sign_entry(signer(&identity, &device), 0, None, T0, found);
        let (log, _) = Community::found(&entry).unwrap();
        Self {
            identity,
            device,
            log,
            key,
            document,
        }
    }

    fn keys(&self) -> NamesKeys {
        NamesKeys::of(&self.log, [self.key])
    }

    fn seal(&self, status: &Status) -> Option<Vec<u8>> {
        seal(&self.log, &self.key, &self.device, status)
    }

    fn open(&self, sealed: &[u8]) -> Option<Status> {
        open(&self.log, &self.keys(), &self.identity.public(), sealed)
    }
}

fn holiday() -> Status {
    Status {
        changed_at: 1_766_000_000_000,
        state: State::Away,
        emoji: "🌴".into(),
        text: "On holiday".into(),
        own_text: true,
        ..Status::default()
    }
}

#[test]
fn every_status_is_of_one_size_and_reads_as_it_was_set() {
    let place = Place::new();
    let longest = Status {
        changed_at: u64::MAX,
        state: State::DoNotDisturb,
        state_until: u64::MAX,
        emoji: "e".repeat(MAX_EMOJI_BYTES),
        text: "t".repeat(MAX_TEXT_BYTES),
        text_until: u64::MAX,
        own_text: true,
        raised: 0,
    };
    for status in [Status::default(), holiday(), longest.clone()] {
        let sealed = place.seal(&status).unwrap();
        assert_eq!(sealed.len(), SEALED_BYTES);
        assert_eq!(place.open(&sealed), Some(status));
    }
    // The longest there is in the years to come, with a choice of long ago.
    let raised = Status {
        changed_at: 4_000_000_000_000,
        raised: 3_000_000_000_000,
        state_until: 4_000_000_000,
        text_until: 4_000_000_000,
        ..longest
    };
    let sealed = place.seal(&raised).unwrap();
    assert_eq!(sealed.len(), SEALED_BYTES);
    assert_eq!(place.open(&sealed).unwrap().chosen_at(), 1_000_000_000_000);
    let long = |text: usize, emoji: usize| Status {
        text: "t".repeat(text),
        emoji: "e".repeat(emoji),
        ..Status::default()
    };
    for refused in [
        long(MAX_TEXT_BYTES + 1, 0),
        long(0, MAX_EMOJI_BYTES + 1),
        Status {
            text: "two\nlines".into(),
            ..Status::default()
        },
    ] {
        assert_eq!(place.seal(&refused), None);
    }
}

/// `status` sealed as a changed app might, saying `change` instead.
fn sealed_by(
    place: &Place,
    signer: &SigningKey,
    purpose: Purpose,
    field: Field,
    change: impl FnOnce(&mut pb::MemberStatus),
) -> Vec<u8> {
    let mut body = pb::MemberStatus {
        place: place.log.root_hash[..16].to_vec(),
        device: signer.public().to_vec(),
        text: "words".into(),
        ..Default::default()
    };
    change(&mut body);
    let signed = signer.sign(purpose, body.encode_to_vec());
    let mut sealed = names::seal(&place.key, field, &signed.encode_to_vec());
    // Only the check under test is to refuse it.
    if field != Field::Status {
        sealed.resize(SEALED_BYTES, 0);
    }
    sealed
}

#[test]
fn a_status_counts_only_where_and_for_whom_it_was_set() {
    let place = Place::new();
    let status = |signer, change: fn(&mut pb::MemberStatus)| {
        sealed_by(&place, signer, Purpose::MemberStatus, Field::Status, change)
    };
    assert!(place.open(&status(&place.device, |_| {})).is_some());
    for (what, change) in [
        (
            "another place",
            (|s| s.place = vec![7; 16]) as fn(&mut pb::MemberStatus),
        ),
        ("no place", |s| s.place.clear()),
        ("a state not known", |s| s.state = 9),
        ("a text too long", |s| s.text = "t".repeat(301)),
        ("a text of two lines", |s| s.text = "a\nb".into()),
        ("another device's name", |s| {
            s.device = SigningKey::generate().public().to_vec();
        }),
    ] {
        assert_eq!(place.open(&status(&place.device, change)), None, "{what}");
    }
    let stranger = SigningKey::generate();
    assert_eq!(place.open(&status(&stranger, |_| {})), None);
    // Signed by a stranger in the name of the member's device.
    let mut body = pb::MemberStatus {
        place: place.log.root_hash[..16].to_vec(),
        device: place.device.public().to_vec(),
        ..Default::default()
    };
    body.text = "forged".into();
    let forged = stranger.sign(Purpose::MemberStatus, body.encode_to_vec());
    let forged = names::seal(&place.key, Field::Status, &forged.encode_to_vec());
    assert_eq!(place.open(&forged), None);

    let sealed = sealed_by(
        &place,
        &place.device,
        Purpose::Message,
        Field::Status,
        |_| {},
    );
    assert_eq!(place.open(&sealed), None);
    // A row of the same person's in another community.
    let elsewhere = Place::of(
        SigningKey::from_seed(&place.identity.to_seed()),
        SigningKey::from_seed(&place.device.to_seed()),
    );
    let theirs = elsewhere.seal(&holiday()).unwrap();
    assert_eq!(place.open(&theirs), None);
    // Given for another member.
    let sealed = place.seal(&holiday()).unwrap();
    let other = SigningKey::generate().public();
    assert_eq!(open(&place.log, &place.keys(), &other, &sealed), None);
    assert_eq!(place.open(&sealed[..SEALED_BYTES - 1]), None);
    assert_eq!(place.open(&[]), None);
    // More than a status takes, whatever fills it.
    let mut body = pb::MemberStatus {
        place: place.log.root_hash[..16].to_vec(),
        device: place.device.public().to_vec(),
        ..Default::default()
    }
    .encode_to_vec();
    // A field no app knows, of 600 bytes.
    body.extend([0xfa, 0x7f, 0xd8, 0x04]);
    body.extend([0; 600]);
    let signed = place.device.sign(Purpose::MemberStatus, body);
    let large = names::seal(&place.key, Field::Status, &signed.encode_to_vec());
    assert!(place.keys().open(Field::Status, &large).is_some());
    assert_eq!(place.open(&large), None);
}

#[test]
fn what_a_removed_device_set_goes_with_it() {
    let mut place = Place::new();
    let sealed = place.seal(&holiday()).unwrap();
    assert_eq!(place.open(&sealed), Some(holiday()));
    let phone = SigningKey::generate();
    let next = next_document(&place.identity, &place.document, |content| {
        let certificate = issue_device_certificate(&place.identity, phone.public(), "Phone", 2);
        add_device(content, &certificate);
        revoke_device(content, &place.device.public());
    })
    .unwrap();
    let update = Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(next),
    });
    let head = Some(place.log.head_hash);
    let entry = sign_entry(
        signer(&place.identity, &place.device),
        1,
        head,
        T0 + 1,
        update,
    );
    place.log.apply(&entry).unwrap();
    assert_eq!(place.open(&sealed), None);
}

#[test]
fn a_status_ends_at_its_times_by_each_of_its_parts() {
    let status = Status {
        state_until: T0 + 10,
        text_until: T0 + 20,
        ..holiday()
    };
    let at = |now| (status.state_at(now), status.words_at(now));
    assert_eq!(at(T0 + 9), (State::Away, Some(("🌴", "On holiday"))));
    assert_eq!(at(T0 + 10), (State::Online, Some(("🌴", "On holiday"))));
    assert_eq!(at(T0 + 20), (State::Online, Some(("", ""))));
    assert_eq!(holiday().state_at(u64::MAX), State::Away);
    // The profile's words go on showing.
    assert_eq!(Status::default().words_at(T0), None);
    let later = Status {
        changed_at: 7,
        ..holiday()
    };
    assert!(later.says(&holiday()) && !later.says(&status));
}

#[test]
#[ignore = "a measurement: run it with --release --nocapture"]
fn measure_opening_10_000() {
    let place = Place::new();
    let (keys, me) = (place.keys(), place.identity.public());
    let sealed: Vec<Vec<u8>> = (0..10_000)
        .map(|n| {
            let status = Status {
                changed_at: n,
                text: format!("in meeting {n}"),
                own_text: true,
                ..Status::default()
            };
            seal(&place.log, &place.key, &place.device, &status).unwrap()
        })
        .collect();
    let start = std::time::Instant::now();
    let opened = sealed
        .iter()
        .filter(|sealed| open(&place.log, &keys, &me, sealed).is_some())
        .count();
    println!("{opened} opened in {:?}", start.elapsed());
    assert_eq!(opened, sealed.len());
}
