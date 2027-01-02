//! Conversations, and waiting for a server: shared by the tests.

use std::time::{Duration, Instant};

use super::*;

/// A conversation on `a` that Alice (homed at a.example) started with
/// Bob (homed at b.example), with a text channel; each connected to `a`.
pub struct Conversation {
    pub space: u64,
    pub channel: u64,
    pub alice: Person,
    pub at_a_alice: Client,
}

pub async fn conversation(a: &TestServer, kind: pb::SpaceKind) -> Conversation {
    let alice = Person::new();
    let (mut at_a_alice, _) =
        Client::login_with(a, &alice, alice.document_at("alice@a.example", 1)).await;
    make_home_account(a, &alice, "alice").await;
    let space = at_a_alice.create_space(kind).await.unwrap();
    at_a_alice.open_space(space).await.unwrap();
    let found = sign_entry(
        &alice.identity,
        0,
        None,
        now(),
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(alice.document_at("alice@a.example", 1)),
            kind: kind.into(),
        }),
    );
    at_a_alice.submit(found).await.unwrap();
    let text = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = at_a_alice.entry(&alice.identity, text).await;
    let channel = at_a_alice.submit(entry).await.unwrap().sequence;
    let bob = Person::new();
    join_by_invite(a, &mut at_a_alice, &alice, &bob, "bob@b.example").await;
    Conversation {
        space,
        channel,
        alice,
        at_a_alice,
    }
}

/// `person`, at `address`, joins the conversation `inviter` has open on
/// `a` by an invite made for them.
pub async fn join_by_invite(
    a: &TestServer,
    inviter_client: &mut Client,
    inviter: &Person,
    person: &Person,
    address: &str,
) {
    let code = person.id().as_bytes()[..8].to_vec();
    let entry = inviter_client
        .entry(&inviter.identity, invite_for(&code, person))
        .await;
    inviter_client.submit(entry).await.unwrap();
    let (mut client, _) = Client::login_with(a, person, person.document_at(address, 1)).await;
    client.open_space(inviter_client.space).await.unwrap();
    let joined = Change::Join(pb::Join {
        invite_code: code,
        identity_document: Some(person.document_at(address, 1)),
        ..Default::default()
    });
    let entry = client.entry(&person.identity, joined).await;
    client.submit(entry).await.unwrap();
}

/// How long to wait for what a server does by itself, on a busy machine.
const UNTIL: Duration = Duration::from_secs(60);

/// Waits until `check` holds, for at most [`UNTIL`].
pub async fn until<F: std::future::Future<Output = bool>>(
    what: &str,
    mut check: impl FnMut() -> F,
) {
    let started = Instant::now();
    while !check().await {
        assert!(
            started.elapsed() < UNTIL,
            "{what} didn't happen within {UNTIL:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub fn stop(server: &mut TestServer) {
    let _ = server.stop.take().unwrap().send(());
    server.task.abort();
}
