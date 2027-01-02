use super::*;
use crate::address::Address;
use crate::identity::{
    DocumentContent, RecoveryKey, issue_device_certificate, says_it_lists, sign_document,
};

struct Sender {
    key: SigningKey,
    device: SigningKey,
    recovery: RecoveryKey,
}

impl Sender {
    fn new() -> Self {
        Self {
            key: SigningKey::generate(),
            device: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
        }
    }

    fn signer(&self) -> Signer<'_> {
        self.by(&self.device)
    }

    fn by<'a>(&self, device: &'a SigningKey) -> Signer<'a> {
        Signer {
            account: self.key.public(),
            device,
        }
    }

    fn document(&self) -> Signed {
        self.document_with(&[&self.device], vec![])
    }

    fn document_with(&self, devices: &[&SigningKey], revoked: Vec<PublicKey>) -> Signed {
        let certificate = |d: &&SigningKey| issue_device_certificate(&self.key, d.public(), "", 1);
        sign_document(
            &self.key,
            &DocumentContent {
                recovery: self.recovery.public(),
                address: Address::parse("alice@a.example").unwrap(),
                display_name: "Alice".into(),
                devices: devices.iter().map(certificate).collect(),
                revoked,
                version: 1,
            },
        )
    }

    /// Signs a request to `bob` that holds `door`.
    fn ask(&self, bob: PublicKey, door: Option<&str>) -> Signed {
        let kind = Kind::FriendRequest { dms_at_home: true };
        sign_item_with_door(
            self.signer(),
            self.document(),
            [3; ID_BYTES],
            bob,
            1_000,
            kind,
            door,
        )
    }

    /// Signs `item` as given, with this sender's document filled in.
    fn sign(&self, mut item: pb::InboxItem) -> Signed {
        item.sender_document = Some(self.document());
        item.device = self.device.public().to_vec();
        self.device.sign(Purpose::InboxItem, item.encode_to_vec())
    }
}

fn invite() -> pb::ConversationInvite {
    pb::ConversationInvite {
        host: "a.example:8443".into(),
        space: 7,
        root: vec![9; 32],
        invite_code: vec![1; 16],
        kind: pb::SpaceKind::Group.into(),
        name: "Weekend".into(),
    }
}

/// A well-formed item of `kind` to a fresh recipient.
fn item(kind: inbox_item::Kind) -> pb::InboxItem {
    pb::InboxItem {
        id: vec![5; ID_BYTES],
        sender_document: None,
        recipient: SigningKey::generate().public().to_vec(),
        sent_at: 1_000,
        kind: Some(kind),
        sealed_door: Vec::new(),
        device: Vec::new(),
    }
}

#[test]
fn each_kind_of_item_opens_with_what_its_sender_signed() {
    let alice = Sender::new();
    let bob = SigningKey::generate().public();
    let kinds = [
        Kind::FriendRequest { dms_at_home: true },
        Kind::FriendAccept { dms_at_home: false },
        Kind::ConversationInvite {
            host: Host::parse("a.example:8443").unwrap(),
            space: 7,
            root: [9; 32],
            invite_code: vec![1; 16],
            kind: pb::SpaceKind::Direct,
            name: "Alice".into(),
        },
    ];
    for kind in kinds {
        let signed = sign_item(
            alice.signer(),
            alice.document(),
            [3; ID_BYTES],
            bob,
            1_000,
            kind.clone(),
        );
        let opened = open_item(&signed).unwrap();
        assert_eq!(opened.id, [3; ID_BYTES]);
        assert_eq!(opened.sender_key(), alice.key.public());
        assert_eq!(opened.device, alice.device.public());
        assert_eq!(opened.recipient, bob);
        assert_eq!(opened.sent_at, 1_000);
        assert_eq!(opened.kind, kind);
    }
}

const DOOR: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn a_door_opens_for_the_recipient_alone_and_no_carrier_reads_it() {
    let alice = Sender::new();
    let bob = SigningKey::generate();
    let signed = alice.ask(bob.public(), Some(DOOR));
    let holds = |bytes: &[u8]| bytes.windows(8).any(|w| w == &DOOR.as_bytes()[..8]);
    assert!(!holds(&signed.encode_to_vec()));
    let item = open_item(&signed).unwrap();
    assert_eq!(item.kind, Kind::FriendRequest { dms_at_home: true });
    assert_eq!(item.door(&bob).as_deref(), Some(DOOR));
    assert_eq!(item.door(&SigningKey::generate()), None);
    assert_eq!(item.door(&alice.key), None);
    for none in [
        None,
        Some(""),
        Some("../../etc"),
        Some(&DOOR.to_uppercase()[..]),
    ] {
        let item = open_item(&alice.ask(bob.public(), none)).unwrap();
        assert!(item.sealed_door.is_empty());
        assert_eq!(item.door(&bob), None);
    }
}

#[test]
fn a_door_taken_from_another_item_does_not_open() {
    let (alice, mallory) = (Sender::new(), Sender::new());
    let bob = SigningKey::generate();
    let theirs = open_item(&alice.ask(bob.public(), Some(DOOR))).unwrap();
    let with = |id: u8, sender: &Sender| {
        let mut body = item(inbox_item::Kind::FriendRequest(pb::FriendRequest::default()));
        body.id = vec![id; ID_BYTES];
        body.sealed_door = theirs.sealed_door.clone();
        open_item(&sender.sign(body)).unwrap().door(&bob)
    };
    // Its own sender, in the item it was sealed for.
    assert_eq!(with(3, &alice).as_deref(), Some(DOOR));
    assert_eq!(with(4, &alice), None);
    assert_eq!(with(3, &mallory), None);
}

#[test]
fn an_item_signed_by_anyone_but_the_device_it_names_is_refused() {
    let alice = Sender::new();
    let mallory = Sender::new();
    // Mallory's signature over an item carrying Alice's document.
    let mut body = item(inbox_item::Kind::FriendRequest(pb::FriendRequest::default()));
    body.sender_document = Some(alice.document());
    body.device = alice.device.public().to_vec();
    for other in [&mallory.device, &alice.key] {
        let forged = other.sign(Purpose::InboxItem, body.encode_to_vec());
        assert!(matches!(open_item(&forged), Err(InboxError::Signature(_))));
    }
    // Nor does one that names no device count as the account's own key's.
    body.device = Vec::new();
    let unnamed = alice.key.sign(Purpose::InboxItem, body.encode_to_vec());
    assert_eq!(open_item(&unnamed), Err(InboxError::Malformed));
}

#[test]
fn inbox_item_by_a_device_its_document_does_not_list_is_refused() {
    let (alice, mallory) = (Sender::new(), Sender::new());
    let lost = SigningKey::generate();
    let bob = SigningKey::generate().public();
    let refused = Err(InboxError::Document(IdentityError::UnknownDevice));
    let send = |document: Signed, by: Signer<'_>| {
        let kind = Kind::FriendRequest { dms_at_home: true };
        open_item(&sign_item(by, document, [3; ID_BYTES], bob, 1_000, kind))
    };
    let both = [&alice.device, &lost];
    assert!(send(alice.document_with(&both, vec![]), alice.by(&lost)).is_ok());
    // Taken off the account: revoked, or listed no more.
    let revoked = alice.document_with(&both, vec![lost.public()]);
    assert_eq!(send(revoked, alice.by(&lost)), refused);
    assert_eq!(send(alice.document(), alice.by(&lost)), refused);
    // A device of somebody else, and the account's own key.
    assert_eq!(send(alice.document(), alice.by(&mallory.device)), refused);
    assert_eq!(send(alice.document(), alice.by(&alice.key)), refused);
}

#[test]
fn what_a_document_says_it_lists_is_what_it_lists_once_verified() {
    let (alice, lost) = (Sender::new(), SigningKey::generate());
    let document = alice.document_with(&[&alice.device, &lost], vec![lost.public()]);
    let id = alice.key.public();
    let verified = verify_document(&document).unwrap();
    for device in [&alice.device, &lost, &alice.key] {
        let said = says_it_lists(&document, &id, &device.public());
        assert_eq!(said, verified.device(&device.public()).is_ok());
    }
    assert!(says_it_lists(&document, &id, &alice.device.public()));
    let another = lost.public();
    assert!(!says_it_lists(&document, &another, &alice.device.public()));
}

#[test]
fn an_item_signed_for_another_purpose_is_refused() {
    let alice = Sender::new();
    let mut body = item(inbox_item::Kind::FriendRequest(pb::FriendRequest::default()));
    body.sender_document = Some(alice.document());
    body.device = alice.device.public().to_vec();
    let other = alice
        .device
        .sign(Purpose::CommunityEntry, body.encode_to_vec());
    assert!(matches!(open_item(&other), Err(InboxError::Signature(_))));
}

#[test]
fn an_item_whose_document_does_not_verify_is_refused() {
    let alice = Sender::new();
    let mut document = alice.document();
    document.signature[0] ^= 1;
    let mut body = item(inbox_item::Kind::FriendRequest(pb::FriendRequest::default()));
    body.sender_document = Some(document);
    body.device = alice.device.public().to_vec();
    let signed = alice.device.sign(Purpose::InboxItem, body.encode_to_vec());
    assert!(matches!(open_item(&signed), Err(InboxError::Document(_))));
}

#[test]
fn an_item_over_the_size_limit_is_refused_before_anything_else() {
    let at_limit = Signed {
        body: vec![0xff; MAX_ITEM_BYTES],
        signature: vec![],
        second: Vec::new(),
    };
    assert_eq!(open_item(&at_limit), Err(InboxError::Malformed));
    let over = Signed {
        body: vec![0xff; MAX_ITEM_BYTES + 1],
        signature: vec![],
        second: Vec::new(),
    };
    assert_eq!(open_item(&over), Err(InboxError::TooLarge));
}

#[test]
fn malformed_fields_are_refused_and_their_limits_taken() {
    let alice = Sender::new();
    let invite_with = |change: fn(&mut pb::ConversationInvite)| {
        let mut c = invite();
        change(&mut c);
        item(inbox_item::Kind::ConversationInvite(c))
    };
    let cases: Vec<(&str, pb::InboxItem, bool)> = vec![
        ("well formed", invite_with(|_| {}), true),
        (
            "id one short",
            pb::InboxItem {
                id: vec![5; ID_BYTES - 1],
                ..invite_with(|_| {})
            },
            false,
        ),
        (
            "id one long",
            pb::InboxItem {
                id: vec![5; ID_BYTES + 1],
                ..invite_with(|_| {})
            },
            false,
        ),
        (
            "recipient not a key",
            pb::InboxItem {
                recipient: vec![1; 31],
                ..invite_with(|_| {})
            },
            false,
        ),
        (
            "no kind",
            pb::InboxItem {
                kind: None,
                ..invite_with(|_| {})
            },
            false,
        ),
        ("space 0", invite_with(|c| c.space = 0), false),
        (
            "community kind",
            invite_with(|c| c.kind = pb::SpaceKind::Community.into()),
            false,
        ),
        ("unknown kind", invite_with(|c| c.kind = 9), false),
        ("no code", invite_with(|c| c.invite_code = vec![]), false),
        (
            "longest code",
            invite_with(|c| c.invite_code = vec![1; 64]),
            true,
        ),
        (
            "code one too long",
            invite_with(|c| c.invite_code = vec![1; 65]),
            false,
        ),
        ("no name", invite_with(|c| c.name = String::new()), false),
        (
            "longest name",
            invite_with(|c| c.name = "é".repeat(100)),
            true,
        ),
        (
            "name one too long",
            invite_with(|c| c.name = "é".repeat(101)),
            false,
        ),
        (
            "root one short",
            invite_with(|c| c.root = vec![9; 31]),
            false,
        ),
        (
            "host in capitals",
            invite_with(|c| c.host = "A.example".into()),
            false,
        ),
        (
            "host an IP address",
            invite_with(|c| c.host = "10.0.0.1".into()),
            false,
        ),
        ("no host", invite_with(|c| c.host = String::new()), false),
    ];
    for (name, body, ok) in cases {
        let opened = open_item(&alice.sign(body));
        if ok {
            assert!(opened.is_ok(), "{name}: {opened:?}");
        } else {
            assert_eq!(opened, Err(InboxError::Malformed), "{name}");
        }
    }
}
