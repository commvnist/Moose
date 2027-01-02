use super::*;
use crate::testing::Person;
use moose_crypto::keys::SigningKey;

fn invite() -> Invite {
    Invite {
        space: u64::MAX,
        root: [9; 32],
        code: vec![1; MAX_INVITE_CODE],
        names_key: Some([8; 32]),
        title: String::new(),
    }
}

fn sent(from: &Person, whom: &Person, name: &str, kind: &Kind) -> Vec<u8> {
    seal_item(from.signer(), &whom.state, 1_000, name, kind).unwrap()
}

fn open(whom: &Person, sealed: &[u8]) -> Option<Item> {
    open_item(&whom.secrets, &whom.id(), sealed)
}

/// What the server keeps of any two items differs in nothing it can read, and
/// names nobody.
#[test]
fn an_item_is_read_by_its_recipient_alone_and_its_bytes_say_nothing() {
    let (alice, mut bob, carol) = (Person::new(), Person::new(), Person::new());
    let long = Kind::Invite(Invite {
        title: "\u{1F98C}".repeat(MAX_TITLE),
        ..invite()
    });
    let name = "\u{1F98C}".repeat(MAX_NAME);
    let first = sent(&alice, &bob, "", &Kind::Friend);
    let second = sent(&alice, &bob, &name, &long);
    for (sealed, name, kind) in [(&first, "", Kind::Friend), (&second, name.as_str(), long)] {
        assert_eq!(sealed.len(), SEALED_BYTES);
        for key in [alice.id(), alice.device.public(), bob.id()] {
            assert!(!sealed.windows(32).any(|part| part == key.as_bytes()));
        }
        let item = Item {
            sender: alice.id(),
            device: alice.device.public(),
            sent_at: 1_000,
            name: name.into(),
            kind,
        };
        assert_eq!(open(&bob, sealed), Some(item));
        assert_eq!(open(&carol, sealed), None);
    }
    // Sealed before he renewed his secrets.
    bob.renew(&[]);
    assert!(open(&bob, &first).is_some());
    assert_eq!(open(&bob, &first[1..]), None);
    let bot = Person::bot(1);
    let to_a_bot = seal_item(alice.signer(), &bot.state, 1, "", &Kind::Friend);
    assert_eq!(to_a_bot, None);
}

/// Opened and sealed anew for somebody else it is no item of its sender's.
#[test]
fn nobody_sends_an_item_on() {
    let (alice, bob, mallory) = (Person::new(), Person::new(), Person::new());
    let sealed = sent(&alice, &mallory, "Alice", &Kind::Friend);
    let plain = (mallory.secrets)
        .open_sealed(&label(&mallory.id()), &sealed)
        .unwrap();
    let bobs = bob.state.secrets().unwrap().seal_key;
    let on = sealed_box::seal(&label(&bob.id()), &bobs, &plain);
    assert_eq!(open(&bob, &on), None);
}

#[test]
fn an_item_is_its_senders_only_by_a_device_their_account_lists() {
    let (mut alice, bob, mallory) = (Person::new(), Person::new(), Person::new());
    let by = |device: &SigningKey| {
        let signer = Signer {
            account: alice.id(),
            device,
        };
        let sealed = seal_item(signer, &bob.state, 1_000, "Alice", &Kind::Friend);
        open(&bob, &sealed.unwrap()).unwrap()
    };
    let (hers, forged) = (by(&alice.device), by(&mallory.device));
    assert!(hers.is_by(&alice.state));
    assert!(!hers.is_by(&mallory.state));
    assert!(!forged.is_by(&alice.state) && !forged.is_by(&mallory.state));
    let off = alice.device.public();
    alice.device = alice.add_device();
    alice.remove(&off);
    assert!(!hers.is_by(&alice.state));
}

#[test]
fn what_no_honest_app_says_isnt_taken() {
    let (alice, bob) = (Person::new(), Person::new());
    let asks = invite();
    let opens = |change: &dyn Fn(&mut pb::InboxItem)| {
        let mut item = pb::InboxItem {
            recipient: bob.id().to_vec(),
            sent_at: 1_000,
            device: alice.device.public().to_vec(),
            sender: alice.id().to_vec(),
            name: "Alice".into(),
            asks: Some(Asks::Invite(asks.to_proto())),
        };
        change(&mut item);
        let signed = (alice.device).sign(Purpose::InboxItem, item.encode_to_vec());
        read_item(&bob.id(), &signed.encode_length_delimited_to_vec()).is_some()
    };
    let asking = |change: &dyn Fn(&mut pb::SpaceInvite)| {
        opens(&|item| {
            let Some(Asks::Invite(invite)) = &mut item.asks else {
                unreachable!("made with one");
            };
            change(invite);
        })
    };
    assert!(opens(&|_| {}));
    assert!(opens(&|i| i.asks = Some(Asks::Friend(pb::FriendRequest {}))));
    assert!(asking(&|i| i.names_key.clear()));
    assert!(!opens(&|i| i.recipient = alice.id().to_vec()));
    assert!(!opens(
        &|i| i.device = SigningKey::generate().public().to_vec()
    ));
    assert!(!opens(&|i| i.sender.clear()));
    assert!(!opens(&|i| i.name = "a\nb".into()));
    assert!(!opens(&|i| i.name = "a".repeat(MAX_NAME + 1)));
    assert!(!opens(&|i| i.asks = None));
    assert!(!asking(&|i| i.space = 0));
    assert!(!asking(&|i| i.code.clear()));
    assert!(!asking(&|i| i.code = vec![1; MAX_INVITE_CODE + 1]));
    assert!(!asking(&|i| i.names_key.truncate(31)));
    assert!(!asking(&|i| i.root.truncate(31)));
    assert!(!asking(&|i| i.title = "a".repeat(MAX_TITLE + 1)));
}
