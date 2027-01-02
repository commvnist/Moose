//! Private mode's door: who is told it, and who still wouldn't get in, against
//! a real server on real PostgreSQL (MOOSE_TEST_DATABASE_URL).

mod common;

use std::time::{Duration, Instant};

use common::*;
use moose_server::doors::{self, Door};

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

/// A conversation of Alice's with Bob, each with their address.
async fn conversation(server: &TestServer, alice: (&Person, &str), bob: (&Person, &str)) -> u64 {
    let (mut a, _) = Client::try_login(server, alice.0).await;
    let space = a.create_space(pb::SpaceKind::Direct).await.unwrap();
    a.open_space(space).await.unwrap();
    let found = Change::Found(pb::Found {
        sealed_own_name: sealed_name(),
        name: "Chat".into(),
        steps: alice.0.state.signed(),
        kind: pb::SpaceKind::Direct.into(),
        ..Default::default()
    });
    a.submit(sign_entry(alice.0.signer(), 0, None, now(), found))
        .await
        .unwrap();
    let entry = a.entry(alice.0.signer(), invite_for(b"code", bob.0)).await;
    a.submit(entry).await.unwrap();
    let (mut b, _) = Client::try_login(server, bob.0).await;
    b.open_space(space).await.unwrap();
    let joined = Change::Join(pb::Join {
        sealed_name: sealed_name(),
        invite_code: b"code".to_vec(),
        steps: bob.0.state.signed(),
        ..Default::default()
    });
    let entry = b.entry(bob.0.signer(), joined).await;
    b.submit(entry).await.unwrap();
    space
}

/// `person`'s account at `server`, signed in: its session's token.
async fn account(server: &TestServer, person: &Person, address: &str) -> String {
    Client::try_login(server, person).await.1.unwrap();
    let name = address.split('@').next().unwrap();
    make_home_account(server, person, name).await;
    session_of_some_device(server, name).await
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
    Client::try_login(&server, &owner).await.1.unwrap();
    make_home_account(&server, &owner, "owner").await;
    let laptop = session_of_some_device(&server, "owner").await;
    session_of_some_device(&server, "owner").await;
    let entry = client.entry(owner.signer(), invite(b"open")).await;
    client.submit(entry).await.unwrap();
    let (_visiting, ready) = Client::login(&server, &Person::new()).await;
    assert_eq!(
        ready.door, "",
        "someone who isn't a member was given the door"
    );
    // A bot has no account.
    let bot = Person::bot();
    let card =
        moose_core::community::sign_card(&bot.device, bot.state.signed(), "Weather", [7; 32], &[]);
    let add = Change::AddBot(pb::AddBot {
        card: Some(card),
        ..Default::default()
    });
    let entry = client.entry(owner.signer(), add).await;
    client.submit(entry).await.unwrap();
    let counts = async |server: &TestServer| checked(server).await[..3].join(", ");
    let outside = "devices: 2, bots: 1, invites: 1";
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

    // The bot's program connects, and then through the door.
    let (_, ready) = Client::login_without_account(&server, &bot).await;
    ready.unwrap();
    let one = "devices: 1, bots: 1, invites: 1";
    assert_eq!(counts(&server).await, one);
    let (mut came, challenge) = Client::open_through(&server, FIRST).await;
    let ready = came.sign_in(&bot, challenge).await.unwrap();
    assert_eq!(ready.door, FIRST);
    until("the bot's program is counted in", async || {
        counts(&server).await == "devices: 1, bots: 0, invites: 1"
    })
    .await;

    // Private: what is made from now on carries the door, and what was made
    // before counts on. Under another door everything counts again.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let server = server.restart_with(private(FIRST)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (mut client, _) = Client::try_login(&server, &owner).await;
    let entry = client.entry(owner.signer(), invite(b"with the door")).await;
    client.submit(entry).await.unwrap();
    let one = "devices: 1, bots: 0, invites: 1";
    assert_eq!(counts(&server).await, one);
    let server = server.restart_with(private(SECOND)).await;
    let all = "devices: 2, bots: 1, invites: 2";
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
    // Bob is a member, and has a conversation with Mallory, who is none.
    let entry = client.entry(owner.signer(), invite(b"open")).await;
    client.submit(entry).await.unwrap();
    let (bob, mallory) = (Person::new(), Person::new());
    let (home, away) = (format!("bob@{DOMAIN}"), format!("mallory@{DOMAIN}"));
    let token = account(&server, &bob, &home).await;
    let (mut at, _) = Client::try_login(&server, &bob).await;
    let joined = Change::Join(pb::Join {
        sealed_name: sealed_name(),
        invite_code: b"open".to_vec(),
        steps: bob.state.signed(),
        ..Default::default()
    });
    let entry = at.entry(bob.signer(), joined).await;
    at.submit(entry).await.unwrap();
    let space = conversation(&server, (&bob, &home), (&mallory, &away)).await;
    let door = async |server: &TestServer| -> serde_json::Value {
        let answer = reqwest::Client::new()
            .get(format!("http://{}/v1/account/door", server.addr))
            .bearer_auth(&token)
            .send();
        answer.await.unwrap().json().await.unwrap()
    };
    let in_conversation = async |server: &TestServer| {
        let (mut at, _) = Client::try_login(server, &bob).await;
        at.open_space(space).await.unwrap().door
    };
    assert_eq!(door(&server).await["door"], FIRST);
    assert_eq!(in_conversation(&server).await, FIRST);
    assert!(checked(&server).await.contains(&"banned: 0".into()));

    let ban = Change::Ban(pb::Ban {
        member: bob.id().to_vec(),
        ..Default::default()
    });
    let entry = client.entry(owner.signer(), ban).await;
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
    let entry = client.entry(owner.signer(), unban).await;
    client.submit(entry).await.unwrap();
    assert_eq!(door(&server).await["door"], SECOND);
    assert_eq!(in_conversation(&server).await, SECOND);
}
