//! Server networks: a server keeps a copy of a conversation hosted on a
//! network peer once a member names it to (`ReplicaSet add`), within a
//! minute, and deletes it once a member removes it or it leaves the
//! network; a server outside the network (not on the keeper's list, or not
//! naming the network on its card) is told nothing and, named, reads
//! nothing; against real servers on real PostgreSQL
//! (COMVOIP_TEST_DATABASE_URL).

mod common;

use std::time::{Duration, Instant};

use common::*;
use comvoip_core::address::Host;
use comvoip_server::config::NetworkConfig;
use comvoip_server::network::Invite;
use comvoip_server::peer::{self, PullError};

const A: &str = "a.example";
const B: &str = "b.example";
const C: &str = "c.example";
const D: &str = "d.example";
const E: &str = "e.example";

fn host(domain: &str) -> Host {
    Host::parse(domain).unwrap()
}

/// `a` keeps a network listing `b` and `d`; `b` and `c` paste its invite,
/// so `b` is in it, `c` (not listed) and `d` (its card doesn't name it)
/// aren't.
async fn network() -> Vec<TestServer> {
    servers_each(&[A, B, C, D], |i, started, config| {
        config.network_every = Duration::from_millis(500);
        config.network = match i {
            0 => Some(NetworkConfig::Keep([host(B), host(D)].into())),
            1 | 2 => {
                let invite = Invite {
                    id: started[0].app.server.public(),
                    keeper: host(A),
                };
                Some(NetworkConfig::Join(
                    Invite::parse(&invite.to_string()).unwrap(),
                ))
            }
            _ => None,
        };
    })
    .await
}

/// A conversation Alice started on `a`, her home, with a text channel and
/// three messages; her connection to it.
async fn conversation(a: &TestServer) -> (u64, Person, Client) {
    let alice = Person::new();
    let (mut client, _) =
        Client::login_with(a, &alice, alice.document_at("alice@a.example", 1)).await;
    make_home_account(a, &alice, "alice").await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    let found = sign_entry(
        &alice.identity,
        0,
        None,
        now(),
        Change::Found(pb::Found {
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(alice.document_at("alice@a.example", 1)),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    client.submit(found).await.unwrap();
    let text = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = client.entry(&alice.identity, text).await;
    client.submit(entry).await.unwrap();
    stored_traffic(a, space, 100, 7).await;
    (space, alice, client)
}

async fn name_servers(client: &mut Client, member: &Person, add: &[&str], remove: &[&str]) {
    let change = Change::ReplicaSet(pb::ReplicaSet {
        add: add.iter().map(|d| d.to_string()).collect(),
        remove: remove.iter().map(|d| d.to_string()).collect(),
        homes: pb::ReplicaHomes::On as i32,
    });
    let entry = client.entry(&member.identity, change).await;
    client.submit(entry).await.unwrap();
}

/// The messages of the complete replicas `server` keeps of conversations
/// hosted at `a`, by replica.
async fn replicas_of_a(server: &TestServer) -> Vec<i64> {
    sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM messages m WHERE m.space = s.id) FROM spaces s
         WHERE s.replica AND s.copied_at IS NOT NULL AND s.moved_from = $1",
    )
    .bind(A)
    .fetch_all(&server.pool)
    .await
    .unwrap()
}

/// Waits until `check` holds, for at most `within`.
async fn until<F: std::future::Future<Output = bool>>(
    what: &str,
    within: Duration,
    mut check: impl FnMut() -> F,
) {
    let started = Instant::now();
    while !check().await {
        assert!(
            started.elapsed() < within,
            "{what} didn't happen within {within:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// R6: two servers list each other; a conversation on one names the other
/// to keep copies, and it holds a replica within a minute; removed, the
/// replica goes.
#[tokio::test]
async fn a_network_peer_keeps_a_copy_once_named_and_deletes_it_once_removed() {
    let all = network().await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let (_, alice, mut client) = conversation(a).await;

    name_servers(&mut client, &alice, &[B, C], &[]).await;
    until(
        "b keeping a complete replica",
        Duration::from_secs(60),
        || async { replicas_of_a(b).await == [3] },
    )
    .await;
    assert!(replicas_of_a(c).await.is_empty());

    name_servers(&mut client, &alice, &[], &[B]).await;
    until(
        "b deleting its replica",
        Duration::from_secs(30),
        || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM spaces")
                .fetch_one(&b.pool)
                .await
                .unwrap()
                == 0
        },
    )
    .await;
}

/// A network peer that couldn't replay a conversation's log (as one whose
/// entries are newer than its version) asks again within the hour, not a
/// week later; here the hub's log is mended in place of an upgrade.
#[tokio::test]
async fn a_log_that_did_not_replay_is_copied_again_after_an_hour() {
    let all = network().await;
    let (a, b) = (&all[0], &all[1]);
    let (space, alice, mut client) = conversation(a).await;
    let space_at_a = i64::try_from(space).unwrap();
    let (sequence, stored): (i64, Vec<u8>) = sqlx::query_as(
        "SELECT sequence, entry FROM governance_log WHERE space = $1 AND sequence > 0
         ORDER BY sequence LIMIT 1",
    )
    .bind(space_at_a)
    .fetch_one(&a.pool)
    .await
    .unwrap();
    let mut broken = pb::Signed::decode(stored.as_slice()).unwrap();
    broken.signature[0] ^= 1;
    let set_entry = |entry: Vec<u8>| {
        sqlx::query("UPDATE governance_log SET entry = $1 WHERE space = $2 AND sequence = $3")
            .bind(entry)
            .bind(space_at_a)
            .bind(sequence)
            .execute(&a.pool)
    };
    set_entry(broken.encode_to_vec()).await.unwrap();

    name_servers(&mut client, &alice, &[B], &[]).await;
    until("b refusing the copy", Duration::from_secs(60), || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM move_refusals")
            .fetch_one(&b.pool)
            .await
            .unwrap()
            == 1
    })
    .await;
    assert!(replicas_of_a(b).await.is_empty());

    set_entry(stored).await.unwrap();
    sqlx::query("UPDATE move_refusals SET refused_at = now() - interval '61 minutes'")
        .execute(&b.pool)
        .await
        .unwrap();
    until(
        "b keeping a complete replica",
        Duration::from_secs(60),
        || async { replicas_of_a(b).await == [3] },
    )
    .await;
}

/// A server that leaves the network deletes the copies it kept for it at
/// its next recount, though the hub, which still takes it for a peer,
/// goes on serving it and the log doesn't move.
#[tokio::test]
async fn a_server_that_leaves_the_network_deletes_its_copies_at_its_next_recount() {
    let mut all = network().await;
    let (_, alice, mut client) = conversation(&all[0]).await;
    name_servers(&mut client, &alice, &[B], &[]).await;
    until(
        "b keeping a complete replica",
        Duration::from_secs(60),
        || async { replicas_of_a(&all[1]).await == [3] },
    )
    .await;

    let b = all.remove(1).restart_with(|config| {
        config.network = None;
        config.recount_every = Duration::from_secs(2);
    });
    let b = b.await;
    until(
        "b deleting its replica",
        Duration::from_secs(30),
        || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM spaces")
                .fetch_one(&b.pool)
                .await
                .unwrap()
                == 0
        },
    )
    .await;
}

/// What `a` tells `server` to copy.
async fn asked_by(server: &TestServer) -> Result<pb::PeerReplicas, PullError> {
    peer::pull::<pb::PeerReplicas>(
        &server.app,
        &host(A),
        "/v1/peer/replicas",
        Duration::from_secs(10),
        1 << 20,
    )
    .await
}

/// Only a server both on the keeper's list and naming the network on its
/// card is told which conversations to copy.
#[tokio::test]
async fn only_a_network_peer_is_told_which_conversations_to_copy() {
    let all = network().await;
    let (a, b, c, d) = (&all[0], &all[1], &all[2], &all[3]);
    let (space, alice, mut client) = conversation(a).await;
    name_servers(&mut client, &alice, &[B, C, D], &[]).await;

    let told = asked_by(b).await.unwrap();
    assert_eq!(
        told.replicas.iter().map(|r| r.space).collect::<Vec<_>>(),
        [space]
    );
    for (outside, why) in [(c, "not on the list"), (d, "its card names no network")] {
        match asked_by(outside).await {
            Err(PullError::Refused { code, .. }) => assert_eq!(code, "PEER_NOT_NAMED", "{why}"),
            other => panic!("{why}: {other:?}"),
        }
    }
}

/// A server a member named to keep copies stays named after that member
/// leaves; outside the hub's network it reads nothing of the log.
#[tokio::test]
async fn a_server_named_by_a_member_who_left_reads_nothing_outside_the_hubs_network() {
    // No server is in any network.
    let all = servers(&[A, B, E]).await;
    let (a, e) = (&all[0], &all[2]);
    let (space, alice, mut at_a_alice) = conversation(a).await;
    let bob = Person::new();
    let code = bob.id().as_bytes()[..8].to_vec();
    let entry = at_a_alice
        .entry(&alice.identity, invite_for(&code, &bob))
        .await;
    at_a_alice.submit(entry).await.unwrap();
    let (mut at_a_bob, _) = Client::login_with(a, &bob, bob.document_at("bob@b.example", 1)).await;
    at_a_bob.open_space(space).await.unwrap();
    let joined = Change::Join(pb::Join {
        invite_code: code,
        identity_document: Some(bob.document_at("bob@b.example", 1)),
        ..Default::default()
    });
    let entry = at_a_bob.entry(&bob.identity, joined).await;
    at_a_bob.submit(entry).await.unwrap();
    // Bob names e.example, then leaves.
    name_servers(&mut at_a_bob, &bob, &[E], &[]).await;
    let leave = at_a_bob
        .entry(&bob.identity, Change::Leave(pb::Leave {}))
        .await;
    let left = at_a_bob.submit(leave).await.unwrap().sequence;
    // Alice goes on.
    let text = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "after-bob-left".into(),
        ..Default::default()
    });
    let entry = at_a_alice.entry(&alice.identity, text).await;
    at_a_alice.submit(entry).await.unwrap();

    let read = peer::pull::<pb::PeerLog>(
        &e.app,
        &host(A),
        &format!("/v1/peer/spaces/{space}/log?after={left}"),
        Duration::from_secs(10),
        1 << 20,
    )
    .await;
    match read {
        Err(PullError::Refused { code, .. }) => assert_eq!(code, "PEER_NOT_NAMED"),
        Ok(log) => panic!("e read {} entries after Bob left", log.entries.len()),
        Err(other) => panic!("{other:?}"),
    }
}

/// A server named to keep copies from outside the hub's network reads
/// nothing of the log, neither while named nor, once removed, the entries
/// it was named across.
#[tokio::test]
async fn a_server_named_outside_the_network_reads_nothing_once_removed() {
    let all = servers(&[A, E]).await;
    let (a, e) = (&all[0], &all[1]);
    let (space, alice, mut client) = conversation(a).await;
    let change = Change::ReplicaSet(pb::ReplicaSet {
        add: vec![E.to_string()],
        remove: vec![],
        homes: pb::ReplicaHomes::On as i32,
    });
    let entry = client.entry(&alice.identity, change).await;
    let named = client.submit(entry).await.unwrap().sequence;
    let text = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "while-named".into(),
        ..Default::default()
    });
    let entry = client.entry(&alice.identity, text).await;
    client.submit(entry).await.unwrap();
    let path = format!("/v1/peer/spaces/{space}/log?after={named}");
    let a = host(A);
    let read = |when: &'static str| {
        let (app, a, path) = (&e.app, &a, &path);
        async move {
            match peer::pull::<pb::PeerLog>(app, a, path, Duration::from_secs(10), 1 << 20).await {
                Err(PullError::Refused { code, .. }) => {
                    assert_eq!(code, "PEER_NOT_NAMED", "{when}")
                }
                Ok(log) => panic!("e read {} entries {when}", log.entries.len()),
                Err(other) => panic!("{when}: {other:?}"),
            }
        }
    };
    read("while named").await;
    name_servers(&mut client, &alice, &[], &[E]).await;
    read("once removed").await;
}
