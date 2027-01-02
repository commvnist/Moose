//! Conversations, and waiting for a server: shared by the tests.

use std::time::{Duration, Instant};

use super::*;

/// A conversation on `a` that Alice started with Bob, with a text channel;
/// each connected to `a`.
pub struct Conversation {
    pub space: u64,
    pub channel: u64,
    pub alice: Person,
    pub at_a_alice: Client,
}

pub async fn conversation(a: &TestServer, kind: pb::SpaceKind) -> Conversation {
    let alice = Person::new();
    let (mut at_a_alice, _) = Client::login(a, &alice).await;
    make_home_account(a, &alice, "alice").await;
    let space = at_a_alice.create_space(kind).await.unwrap();
    at_a_alice.open_space(space).await.unwrap();
    let found = found_conversation(&alice, kind);
    at_a_alice.submit(found).await.unwrap();
    let text = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = at_a_alice.entry(alice.signer(), text).await;
    let channel = at_a_alice.submit(entry).await.unwrap().sequence;
    let bob = Person::new();
    join_by_invite(a, &mut at_a_alice, &alice, &bob).await;
    Conversation {
        space,
        channel,
        alice,
        at_a_alice,
    }
}

/// `person` joins the conversation `inviter` has open on
/// `a` by an invite made for them.
pub async fn join_by_invite(
    a: &TestServer,
    inviter_client: &mut Client,
    inviter: &Person,
    person: &Person,
) {
    let code = person.id().as_bytes()[..8].to_vec();
    let entry = inviter_client
        .entry(inviter.signer(), invite_for(&code, person))
        .await;
    inviter_client.submit(entry).await.unwrap();
    let (mut client, _) = Client::login(a, person).await;
    client.open_space(inviter_client.space).await.unwrap();
    let entry = client.entry(person.signer(), join(person, &code)).await;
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
