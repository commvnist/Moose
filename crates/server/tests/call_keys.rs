//! What devices in a call tell each other about their frame keys
//! (docs/design/0014-call-keys.md), as the server passes it on: from and to whom,
//! how much of it, and between two processes of one server. Nobody sends a real
//! key here: to the server they are bytes. tests/client/in_calls.rs runs the apps.
//!
//! Set MOOSE_TEST_DATABASE_URL and MOOSE_TEST_VALKEY_URL as tests/fanout.rs says.

mod common;

use std::time::{Duration, Instant};

use common::*;
use moose_core::permissions::Permissions;

async fn change(client: &mut Client, by: &Person, change: Change) -> u64 {
    let entry = client.entry(&by.identity, change).await;
    client.submit(entry).await.unwrap().sequence
}

async fn channel(client: &mut Client, owner: &Person, kind: pb::ChannelKind) -> u64 {
    let made = pb::CreateChannel {
        kind: kind.into(),
        name: "lounge".into(),
        ..Default::default()
    };
    change(client, owner, Change::CreateChannel(made)).await
}

async fn member(server: &TestServer, owner: &Person, by: &mut Client) -> (Person, Client) {
    let person = Person::new();
    let code = person.id().to_vec();
    change(by, owner, invite(&code)).await;
    let mut client = Client::login(server, &person).await.0;
    change(&mut client, &person, join(&person, &code)).await;
    (person, client)
}

const SOON: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(500);

#[tokio::test]
async fn call_keys_go_only_between_those_who_may_be_in_the_call() {
    let (server, owner, mut a) = founded_with(with_calls).await;
    let lounge = channel(&mut a, &owner, pb::ChannelKind::Voice).await;
    let general = channel(&mut a, &owner, pb::ChannelKind::Text).await;
    let (bob, mut b) = member(&server, &owner, &mut a).await;
    let (carol, mut c) = member(&server, &owner, &mut a).await;
    let denied = pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(lounge)),
        subject: Some(pb::set_overwrite::Subject::Member(carol.id().to_vec())),
        allow: 0,
        deny: Permissions::CONNECT.0,
    };
    change(&mut a, &owner, Change::SetOverwrite(denied)).await;

    let stranger = Person::new();
    let to_all: [(&Person, &[u8]); 4] = [
        (&bob, b"for bob"),
        (&carol, b"for carol"),
        (&stranger, b"for nobody here"),
        (&owner, b"for oneself"),
    ];
    let sent = tell_call_keys(&mut a, lounge, &to_all).await.unwrap();
    assert_eq!(sent, pb::CallKeysSent::default());
    let from = hear_call_keys(&mut b, SOON)
        .await
        .expect("bob may be in the call");
    assert_eq!((from.channel, &from.message[..]), (lounge, &b"for bob"[..]));
    assert_eq!(from.identity, owner.id().to_vec());
    assert_eq!(from.device, owner.device.public().to_vec());
    assert_eq!(hear_call_keys(&mut b, QUIET).await, None);
    assert_eq!(hear_call_keys(&mut c, QUIET).await, None, "carol may not");
    assert_eq!(hear_call_keys(&mut a, QUIET).await, None);

    let to_bob: [(&Person, &[u8]); 1] = [(&bob, b"more")];
    let refused = Err(ErrorCode::NotPermitted);
    assert_eq!(tell_call_keys(&mut c, lounge, &to_bob).await, refused);
    assert_eq!(
        tell_call_keys(&mut a, general, &to_bob).await,
        refused,
        "no calls"
    );
    assert_eq!(tell_call_keys(&mut a, 987_654, &to_bob).await, refused);
    assert_eq!(hear_call_keys(&mut b, QUIET).await, None);
}

#[tokio::test]
async fn call_keys_the_server_can_not_read_or_that_are_too_large_go_to_nobody() {
    let (server, owner, mut a) = founded_with(with_calls).await;
    let lounge = channel(&mut a, &owner, pb::ChannelKind::Voice).await;
    let (bob, mut b) = member(&server, &owner, &mut a).await;
    let most = vec![7; moose_core::call_keys::MESSAGE_MOST];
    let over = [&most[..], b"."].concat();
    let malformed = Err(ErrorCode::Malformed);
    let twice: [(&Person, &[u8]); 2] = [(&bob, b"one"), (&bob, b"two")];
    assert_eq!(tell_call_keys(&mut a, lounge, &twice).await, malformed);
    for message in [&over[..], b""] {
        assert_eq!(
            tell_call_keys(&mut a, lounge, &[(&bob, message)]).await,
            malformed
        );
    }
    let many: Vec<Person> = (0..501).map(|_| Person::new()).collect();
    let many: Vec<(&Person, &[u8])> = many.iter().map(|p| (p, &b"x"[..])).collect();
    assert_eq!(tell_call_keys(&mut a, lounge, &many).await, malformed);
    assert!(tell_call_keys(&mut a, lounge, &many[1..]).await.is_ok());
    assert_eq!(hear_call_keys(&mut b, QUIET).await, None);
    tell_call_keys(&mut a, lounge, &[(&bob, &most)])
        .await
        .unwrap();
    assert_eq!(hear_call_keys(&mut b, SOON).await.unwrap().message, most);
}

/// One device's messages to another are counted apart from those to a third, and
/// from another member's.
#[tokio::test]
async fn one_member_is_passed_on_only_so_much_and_told_when_more_is() {
    let (server, owner, mut a) = founded_with(with_calls).await;
    let lounge = channel(&mut a, &owner, pb::ChannelKind::Voice).await;
    let (bob, mut b) = member(&server, &owner, &mut a).await;
    let (carol, mut c) = member(&server, &owner, &mut a).await;
    let began = Instant::now();
    let to_bob: [(&Person, &[u8]); 1] = [(&bob, b"again")];
    let mut passed = 0;
    let sent = loop {
        let sent = tell_call_keys(&mut a, lounge, &to_bob).await.unwrap();
        if !sent.later.is_empty() {
            break sent;
        }
        passed += 1;
        assert!(passed < 200, "without an end");
    };
    // Twenty at once, and two more each second.
    let most = 20 + 2 * (began.elapsed().as_secs() + 1);
    assert!((20..=most).contains(&passed), "{passed}, at most {most}");
    assert_eq!(sent.later, [bob.device.public().to_vec()]);
    assert!((1..=2_000).contains(&sent.wait_ms), "{}", sent.wait_ms);
    for _ in 0..passed {
        assert!(hear_call_keys(&mut b, SOON).await.is_some());
    }
    assert_eq!(hear_call_keys(&mut b, QUIET).await, None);

    let both: [(&Person, &[u8]); 2] = [(&bob, b"both"), (&carol, b"both")];
    let sent = tell_call_keys(&mut a, lounge, &both).await.unwrap();
    assert!(!sent.later.contains(&carol.device.public().to_vec()));
    assert!(hear_call_keys(&mut c, SOON).await.is_some());
    let sent = tell_call_keys(&mut c, lounge, &to_bob).await.unwrap();
    assert!(sent.later.is_empty());
    let from = b.event_where(|e| match e {
        pb::event::Event::CallKeys(f) if f.identity == carol.id().to_vec() => Some(()),
        _ => None,
    });
    tokio::time::timeout(SOON, from).await.unwrap();

    tokio::time::sleep(Duration::from_millis(sent.wait_ms.max(1_100).into())).await;
    let sent = tell_call_keys(&mut a, lounge, &to_bob).await.unwrap();
    assert!(sent.later.is_empty(), "and then again");
}

/// What one device of a member sends takes nothing from their others, and all of
/// them together are passed on only so much.
#[tokio::test]
async fn a_members_devices_are_counted_each_for_itself_and_all_together() {
    let (server, owner, mut a) = founded_with(with_calls).await;
    let lounge = channel(&mut a, &owner, pb::ChannelKind::Voice).await;
    let (bob, mut b) = member(&server, &owner, &mut a).await;
    let others: Vec<SigningKey> = (0..6).map(|_| SigningKey::generate()).collect();
    let devices = [&owner.device].into_iter().chain(&others);
    let devices =
        devices.map(|d| issue_device_certificate(&owner.identity, d.public(), "Laptop", 1));
    let listed = sign_document(
        &owner.identity,
        &DocumentContent {
            recovery: owner.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: devices.collect(),
            revoked: vec![],
            version: 2,
        },
    );
    let document = Some(listed.clone());
    let update = Change::UpdateIdentity(pb::UpdateIdentity { document });
    change(&mut a, &owner, update).await;
    let mut clients = vec![a];
    for device in others {
        let other = Person {
            identity: SigningKey::from_seed(&owner.identity.to_seed()),
            device,
            recovery: RecoveryKey::generate(),
        };
        clients.push(Client::login_with(&server, &other, listed.clone()).await.0);
    }
    let began = Instant::now();
    let to_bob: [(&Person, &[u8]); 1] = [(&bob, b"again")];
    let mut each = vec![];
    for client in &mut clients {
        let mut passed = 0;
        while tell_call_keys(client, lounge, &to_bob)
            .await
            .unwrap()
            .later
            .is_empty()
        {
            passed += 1;
            assert!(passed < 200, "without an end");
        }
        each.push(passed);
    }
    let more = 4 * (began.elapsed().as_secs() + 1);
    println!("passed on of each: {each:?}");
    assert!(each[..3].iter().all(|n| *n >= 20), "{each:?}");
    let all: u64 = each.iter().sum();
    assert!((80..=80 + more).contains(&all), "{each:?}");
    for _ in 0..all {
        assert!(hear_call_keys(&mut b, SOON).await.is_some());
    }
}

#[tokio::test]
async fn call_keys_reach_a_device_that_another_process_serves() {
    let shared = |config: &mut Config| {
        with_calls(config);
        config.valkey_url = Some(std::env::var("MOOSE_TEST_VALKEY_URL").unwrap());
    };
    let (one, owner, mut a) = founded_with(shared).await;
    let lounge = channel(&mut a, &owner, pb::ChannelKind::Voice).await;
    let two = TestServer::start_configured(one.pool.clone(), shared).await;
    let (bob, _on_one) = member(&one, &owner, &mut a).await;
    let mut b = Client::login(&two, &bob).await.0;
    let head = a.head().await.sequence;
    while b.head().await.sequence < head {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tell_call_keys(&mut a, lounge, &[(&bob, b"\0any bytes\xff")])
        .await
        .unwrap();
    let from = hear_call_keys(&mut b, SOON).await.unwrap();
    assert_eq!(from.message, b"\0any bytes\xff");
    assert_eq!(from.device, owner.device.public().to_vec());
    tell_call_keys(&mut b, lounge, &[(&owner, b"and back")])
        .await
        .unwrap();
    let from = hear_call_keys(&mut a, SOON).await.unwrap();
    assert_eq!(
        (&from.message[..], from.channel),
        (&b"and back"[..], lounge)
    );
}
