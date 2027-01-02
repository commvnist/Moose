use super::*;
use crate::testing::Person;
use moose_crypto::keys::SigningKey;

/// Signs `item` as given, with its sender filled in.
fn sign(alice: &Person, mut item: pb::InboxItem) -> Signed {
    item.sender = alice.id().to_vec();
    item.device = alice.device.public().to_vec();
    alice.device.sign(Purpose::InboxItem, item.encode_to_vec())
}

fn invite() -> pb::ConversationInvite {
    pb::ConversationInvite {
        space: 7,
        root: vec![9; 32],
        invite_code: vec![1; 16],
        kind: pb::SpaceKind::Group.into(),
        sealed: vec![0; SEALED_BYTES],
    }
}

/// A well-formed item of `kind` to a fresh recipient.
fn item(kind: inbox_item::Kind) -> pb::InboxItem {
    pb::InboxItem {
        id: vec![5; ID_BYTES],
        recipient: SigningKey::generate().public().to_vec(),
        sent_at: 1_000,
        kind: Some(kind),
        device: Vec::new(),
        sender: Vec::new(),
    }
}

#[test]
fn each_kind_of_item_opens_with_what_its_sender_signed() {
    let alice = Person::new();
    let bob = SigningKey::generate().public();
    let kinds = [
        Kind::FriendRequest,
        Kind::FriendAccept,
        Kind::ConversationInvite {
            space: 7,
            root: [9; 32],
            invite_code: vec![1; 16],
            kind: pb::SpaceKind::Direct,
        },
    ];
    for kind in kinds {
        let signed = sign_item(
            alice.signer(),
            [3; ID_BYTES],
            bob,
            1_000,
            kind.clone(),
            vec![4; SEALED_BYTES],
        );
        let opened = open_item(&signed).unwrap();
        assert_eq!(opened.id, [3; ID_BYTES]);
        assert_eq!(opened.sender, alice.id());
        assert_eq!(opened.device, alice.device.public());
        assert_eq!(opened.recipient, bob);
        assert_eq!(opened.sent_at, 1_000);
        assert_eq!(opened.kind, kind);
        assert_eq!(opened.sealed, [4; SEALED_BYTES]);
    }
}

#[test]
fn an_item_signed_by_anyone_but_the_device_it_names_is_refused() {
    let (alice, mallory) = (Person::new(), Person::new());
    let mut body = item(inbox_item::Kind::FriendRequest(pb::FriendRequest::default()));
    body.sender = alice.id().to_vec();
    body.device = alice.device.public().to_vec();
    let forged = mallory
        .device
        .sign(Purpose::InboxItem, body.encode_to_vec());
    assert!(matches!(open_item(&forged), Err(InboxError::Signature(_))));
    let other = (alice.device).sign(Purpose::CommunityEntry, body.encode_to_vec());
    assert!(matches!(open_item(&other), Err(InboxError::Signature(_))));
    body.device = Vec::new();
    let unnamed = alice.device.sign(Purpose::InboxItem, body.encode_to_vec());
    assert_eq!(open_item(&unnamed), Err(InboxError::Malformed));
}

#[test]
fn an_item_is_its_senders_only_by_a_device_their_chain_lists() {
    let (mut alice, mallory) = (Person::new(), Person::new());
    let lost = alice.add_device();
    let bob = SigningKey::generate().public();
    let send = |account: PublicKey, device: &SigningKey| {
        let signer = Signer { account, device };
        open_item(&sign_item(
            signer,
            [3; ID_BYTES],
            bob,
            1_000,
            Kind::FriendRequest,
            vec![0; SEALED_BYTES],
        ))
        .unwrap()
    };
    let by_lost = send(alice.id(), &lost);
    assert!(by_lost.is_by(&alice.state));
    alice.remove(&lost.public());
    assert!(!by_lost.is_by(&alice.state));
    // Made up by anybody at all, and sent on as somebody else's.
    assert!(!send(alice.id(), &mallory.device).is_by(&alice.state));
    assert!(!send(alice.id(), &mallory.device).is_by(&mallory.state));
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
    let alice = Person::new();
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
        ("nothing sealed", invite_with(|c| c.sealed.clear()), false),
        ("sealed longer", invite_with(|c| c.sealed.push(0)), false),
        (
            "root one short",
            invite_with(|c| c.root = vec![9; 31]),
            false,
        ),
    ];
    for (name, body, ok) in cases {
        let opened = open_item(&sign(&alice, body));
        if ok {
            assert!(opened.is_ok(), "{name}: {opened:?}");
        } else {
            assert_eq!(opened, Err(InboxError::Malformed), "{name}");
        }
    }
}

/// What the sender is called, and all about the conversation, is for the
/// recipient alone, and its length tells nothing.
#[test]
fn what_an_item_tells_is_read_by_its_recipient_alone() {
    let (alice, mut bob, carol) = (Person::new(), Person::new(), Person::new());
    let long = ForRecipient {
        name: "\u{1F98C}".repeat(MAX_NAME),
        names_key: Some([9; 32]),
        title: "\u{1F98C}".repeat(MAX_TITLE),
    };
    let item = |to: &Person, said: &ForRecipient| {
        let sealed = said.seal(&alice.id(), &to.state).unwrap();
        let signed = sign_item(
            alice.signer(),
            [3; ID_BYTES],
            to.id(),
            1_000,
            Kind::FriendRequest,
            sealed,
        );
        open_item(&signed).unwrap()
    };
    let short = ForRecipient {
        name: "Ada".into(),
        ..Default::default()
    };
    let mut sent = Vec::new();
    for said in [ForRecipient::default(), short.clone(), long] {
        let item = item(&bob, &said);
        assert_eq!(ForRecipient::open(&bob.secrets, &item), Some(said));
        assert_eq!(ForRecipient::open(&carol.secrets, &item), None);
        sent.push(item);
    }
    // Sent on as somebody else's.
    let forged = Item {
        sender: carol.id(),
        ..sent[1].clone()
    };
    assert_eq!(ForRecipient::open(&bob.secrets, &forged), None);
    bob.renew(&[]);
    assert_eq!(ForRecipient::open(&bob.secrets, &sent[1]), Some(short));
    assert_eq!(
        ForRecipient::default().seal(&alice.id(), &Person::bot(1).state),
        None
    );
}
