//! Private mode's door: who is told it, and who still wouldn't get in, against
//! a real server on real PostgreSQL (MOOSE_TEST_DATABASE_URL).

mod common;

use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use moose_core::address::Host;
use moose_server::doors::{self, Door};
use sha2::{Digest, Sha256};

const FIRST: &str = "00112233445566778899aabbccddeeff";
const SECOND: &str = "ffeeddccbbaa99887766554433221100";

/// Waits until `true`, for at most two minutes.
async fn until<F: Future<Output = bool>>(what: &str, holds: impl Fn() -> F) {
    let started = Instant::now();
    while !holds().await {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "never: {what}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `private-check`'s lines at `server`.
async fn checked(server: &TestServer) -> Vec<String> {
    doors::check_in(&server.app.config, server.pool.clone())
        .await
        .unwrap()
}

/// Alice's conversation on `server`, her home, with Bob, whose home is
/// another's.
async fn conversation(server: &TestServer, alice: (&Person, &str), bob: (&Person, &str)) -> u64 {
    let (mut a, _) = Client::login_with(server, alice.0, alice.0.document_at(alice.1, 1)).await;
    let space = a.create_space(pb::SpaceKind::Direct).await.unwrap();
    a.open_space(space).await.unwrap();
    let found = Change::Found(pb::Found {
        name: "Chat".into(),
        owner_document: Some(alice.0.document_at(alice.1, 1)),
        kind: pb::SpaceKind::Direct.into(),
        ..Default::default()
    });
    a.submit(sign_entry(&alice.0.identity, 0, None, now(), found))
        .await
        .unwrap();
    let entry = a.entry(&alice.0.identity, invite_for(b"code", bob.0)).await;
    a.submit(entry).await.unwrap();
    let (mut b, _) = Client::login_with(server, bob.0, bob.0.document_at(bob.1, 1)).await;
    b.open_space(space).await.unwrap();
    let joined = Change::Join(pb::Join {
        invite_code: b"code".to_vec(),
        identity_document: Some(bob.0.document_at(bob.1, 1)),
        ..Default::default()
    });
    let entry = b.entry(&bob.0.identity, joined).await;
    b.submit(entry).await.unwrap();
    space
}

/// `person`'s account at `server`, signed in: its session's token.
async fn account(server: &TestServer, person: &Person, address: &str) -> String {
    Client::login_with(server, person, person.document_at(address, 1))
        .await
        .1
        .unwrap();
    let name = address.split('@').next().unwrap();
    make_home_account(server, person, name).await;
    session(server, name).await
}

async fn session(server: &TestServer, name: &str) -> String {
    let token: [u8; 32] = moose_server::random_bytes();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at) VALUES ($1, $2, now() + interval '1 day')",
    )
    .bind(Sha256::digest(token).as_slice())
    .bind(name)
    .execute(&server.pool)
    .await
    .unwrap();
    B64.encode(token)
}

async fn post(
    server: &TestServer,
    path: &str,
    token: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    let answer = reqwest::Client::new()
        .post(format!("http://{}{path}", server.addr))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status().as_u16(), 200);
    answer.json().await.unwrap()
}

fn private(door: &str) -> impl FnOnce(&mut moose_server::config::Config) {
    let door = Door::parse(door);
    move |c| {
        c.door = door;
        c.private = true;
    }
}

#[tokio::test]
async fn who_wouldnt_get_in_is_counted_until_they_come_through_the_door() {
    let (server, owner, mut client) = founded_with(|c| {
        c.bots = true;
        c.door = Door::parse(FIRST);
    })
    .await;
    // At home here, on two devices.
    let home = format!("owner@{DOMAIN}");
    Client::login_with(&server, &owner, owner.document_at(&home, 2))
        .await
        .1
        .unwrap();
    make_home_account(&server, &owner, "owner").await;
    let laptop = session(&server, "owner").await;
    session(&server, "owner").await;
    // From elsewhere.
    let entry = client.entry(&owner.identity, invite(b"open")).await;
    client.submit(entry).await.unwrap();
    let guest = Person::new();
    let (mut joining, ready) = Client::login(&server, &guest).await;
    assert_eq!(ready.door, "", "a stranger was given the door");
    let entry = joining.entry(&guest.identity, join(&guest, b"open")).await;
    joining.submit(entry).await.unwrap();
    let counts = async |server: &TestServer| checked(server).await[..3].join(", ");
    let outside = "devices: 2, elsewhere: 1, invites: 1";
    assert_eq!(counts(&server).await, outside);

    // The app's word counts for this device alone, and for this door.
    let door = |door: &str| serde_json::json!({ "door": door });
    let answer = post(&server, "/v1/account/door", &laptop, door(SECOND)).await;
    let known = serde_json::json!({ "door": FIRST, "private": false });
    assert_eq!(answer, known);
    assert_eq!(counts(&server).await, outside);
    post(&server, "/v1/account/door", &laptop, door(FIRST)).await;
    let refused = reqwest::Client::new()
        .get(format!("http://{}/v1/account/door", server.addr))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status().as_u16(), 401);

    // A member's app that connects, and then through the door.
    Client::login(&server, &guest).await;
    let one = "devices: 1, elsewhere: 1, invites: 1";
    assert_eq!(counts(&server).await, one);
    let (mut came, challenge) = Client::open_through(&server, FIRST).await;
    let ready = came
        .sign_in(&guest, guest.document(1, vec![]), challenge)
        .await
        .unwrap();
    assert_eq!(ready.door, FIRST);
    until("the member's app is counted in", async || {
        counts(&server).await == "devices: 1, elsewhere: 0, invites: 1"
    })
    .await;

    // Private: what is made from now on carries the door, and what was made
    // before counts on. Under another door everything counts again.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let server = server.restart_with(private(FIRST)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (mut client, _) = Client::login_with(&server, &owner, owner.document_at(&home, 2)).await;
    let entry = client
        .entry(&owner.identity, invite(b"with the door"))
        .await;
    client.submit(entry).await.unwrap();
    let one = "devices: 1, elsewhere: 0, invites: 1";
    assert_eq!(counts(&server).await, one);
    let server = server.restart_with(private(SECOND)).await;
    let all = "devices: 2, elsewhere: 1, invites: 2";
    assert_eq!(counts(&server).await, all);
}

#[tokio::test]
async fn the_setup_link_carries_the_door_while_private() {
    // Its own folder and settings, on a database `new_claim_link` can open.
    let mut config = TestServer::start().await.app.config.clone();
    config.database_url = empty_database().await;
    std::fs::create_dir_all(&config.media_dir).unwrap();
    private(FIRST)(&mut config);
    let begins = format!("https://{DOMAIN}/{FIRST}/claim#");
    let started = moose_server::start(config.clone()).await.unwrap();
    assert!(started.claim_link().unwrap().starts_with(&begins));
    let made = moose_server::new_claim_link(&config).await.unwrap();
    assert!(made.unwrap().starts_with(&begins));
    std::fs::remove_dir_all(&config.media_dir).unwrap();
}

/// A new link is meant to shut a banned person out.
#[tokio::test]
async fn someone_banned_gets_no_new_door() {
    let (server, owner, mut client) = founded_with(|c| c.door = Door::parse(FIRST)).await;
    // Bob is a member with an account here, and has a conversation here with
    // Mallory, whose home is elsewhere.
    let entry = client.entry(&owner.identity, invite(b"open")).await;
    client.submit(entry).await.unwrap();
    let (bob, mallory) = (Person::new(), Person::new());
    let (home, away) = (format!("bob@{DOMAIN}"), "mallory@far.example");
    let token = account(&server, &bob, &home).await;
    let (mut at, _) = Client::login_with(&server, &bob, bob.document_at(&home, 1)).await;
    let joined = Change::Join(pb::Join {
        invite_code: b"open".to_vec(),
        identity_document: Some(bob.document_at(&home, 1)),
        ..Default::default()
    });
    let entry = at.entry(&bob.identity, joined).await;
    at.submit(entry).await.unwrap();
    let space = conversation(&server, (&bob, &home), (&mallory, away)).await;
    let door = async |server: &TestServer| -> serde_json::Value {
        let answer = reqwest::Client::new()
            .get(format!("http://{}/v1/account/door", server.addr))
            .bearer_auth(&token)
            .send();
        answer.await.unwrap().json().await.unwrap()
    };
    let in_conversation = async |server: &TestServer| {
        let (mut at, _) = Client::login_with(server, &bob, bob.document_at(&home, 1)).await;
        at.open_space(space).await.unwrap().door
    };
    assert_eq!(door(&server).await["door"], FIRST);
    assert_eq!(in_conversation(&server).await, FIRST);
    assert!(checked(&server).await.contains(&"banned: 0".into()));

    let ban = Change::Ban(pb::Ban {
        member: bob.id().to_vec(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, ban).await;
    client.submit(entry).await.unwrap();
    let server = server.restart_with(|c| c.door = Door::parse(SECOND)).await;
    assert_eq!(door(&server).await["door"], serde_json::Value::Null);
    assert_eq!(in_conversation(&server).await, "");
    let lines = checked(&server).await;
    assert!(lines.contains(&"devices: 0".into()), "{lines:?}");
    assert!(lines.contains(&"banned: 1".into()), "{lines:?}");
    // Who has the door goes on using it.
    let known = post(
        &server,
        "/v1/account/door",
        &token,
        serde_json::json!({ "door": SECOND }),
    );
    assert_eq!(known.await["door"], SECOND);

    // Once the ban is lifted they get it as anyone does, removed from the
    // community though they still are.
    let (mut client, _) = Client::login(&server, &owner).await;
    let unban = Change::Unban(pb::Unban {
        member: bob.id().to_vec(),
    });
    let entry = client.entry(&owner.identity, unban).await;
    client.submit(entry).await.unwrap();
    assert_eq!(door(&server).await["door"], SECOND);
    assert_eq!(in_conversation(&server).await, SECOND);
}

/// People of other servers may be in no community here, only in a
/// conversation.
#[tokio::test]
async fn someone_who_only_shares_a_conversation_is_counted_until_they_come_through() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.domain = Host::parse("a.example").unwrap();
        c.door = Door::parse(FIRST);
    })
    .await;
    let (alice, bob) = (Person::new(), Person::new());
    account(&server, &alice, "alice@a.example").await;
    let space = conversation(
        &server,
        (&alice, "alice@a.example"),
        (&bob, "bob@b.example"),
    )
    .await;
    assert!(checked(&server).await.contains(&"elsewhere: 1".into()));
    let (mut came, challenge) = Client::open_through(&server, FIRST).await;
    let document = bob.document_at("bob@b.example", 1);
    came.sign_in(&bob, document, challenge).await.unwrap();
    assert!(checked(&server).await.contains(&"elsewhere: 1".into()));
    assert!(came.open_space(space).await.unwrap().member);
    assert!(checked(&server).await.contains(&"elsewhere: 0".into()));
}

/// A ban names one key: the person's others count as banned too, those they
/// changed to and the one they take part under with their account.
#[tokio::test]
async fn a_banned_persons_other_keys_get_no_new_door_either() {
    let (server, owner, mut client) = founded_with(|c| c.door = Door::parse(FIRST)).await;
    let (carol, changed, dave, member) =
        (Person::new(), Person::new(), Person::new(), Person::new());
    let with_changed = account(&server, &changed, &format!("carol@{DOMAIN}")).await;
    let with_member = account(&server, &dave, &format!("dave@{DOMAIN}")).await;
    let (from, to) = (carol.id(), changed.id());
    let statement = moose_core::identity::sign_rotation(&carol.recovery, from, to, now());
    sqlx::query("INSERT INTO identity_rotations (old_identity_key, statement) VALUES ($1, $2)")
        .bind(carol.id().to_vec())
        .bind(statement.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO account_member_keys (name, member_key) VALUES ('dave', $1)")
        .bind(member.id().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let doors = async || {
        let mut doors = Vec::new();
        for token in [&with_changed, &with_member] {
            let answer = reqwest::Client::new()
                .get(format!("http://{}/v1/account/door", server.addr))
                .bearer_auth(token)
                .send();
            let answer: serde_json::Value = answer.await.unwrap().json().await.unwrap();
            doors.push(answer["door"].as_str().map(str::to_owned));
        }
        doors
    };
    assert_eq!(doors().await, [Some(FIRST.into()), Some(FIRST.into())]);
    for person in [&carol, &member] {
        let ban = Change::Ban(pb::Ban {
            member: person.id().to_vec(),
            ..Default::default()
        });
        let entry = client.entry(&owner.identity, ban).await;
        client.submit(entry).await.unwrap();
    }
    assert_eq!(doors().await, [None, None]);
}

/// Someone banned can found a conversation, and be in it as somebody else
/// too, whom nobody here knows.
#[tokio::test]
async fn a_conversation_nobody_of_this_servers_own_is_in_tells_no_door() {
    let (server, owner, mut client) = founded_with(|c| c.door = Door::parse(FIRST)).await;
    let (mallory, other) = (Person::new(), Person::new());
    let home = format!("mallory@{DOMAIN}");
    account(&server, &mallory, &home).await;
    let who = ((&mallory, home.as_str()), (&other, "other@far.example"));
    let space = conversation(&server, who.0, who.1).await;
    let door = async || {
        let document = other.document_at("other@far.example", 1);
        let (mut at, _) = Client::login_with(&server, &other, document).await;
        at.open_space(space).await.unwrap().door
    };
    assert_eq!(door().await, FIRST);
    let ban = Change::Ban(pb::Ban {
        member: mallory.id().to_vec(),
        ..Default::default()
    });
    let entry = client.entry(&owner.identity, ban).await;
    client.submit(entry).await.unwrap();
    assert_eq!(door().await, "");
    let unban = Change::Unban(pb::Unban {
        member: mallory.id().to_vec(),
    });
    let entry = client.entry(&owner.identity, unban).await;
    client.submit(entry).await.unwrap();
    assert_eq!(door().await, FIRST);
    moose_server::operator::suspend(&server.pool, "mallory")
        .await
        .unwrap();
    assert_eq!(door().await, "");
}
