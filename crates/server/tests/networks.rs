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
    network_with(|_| {}).await
}

/// As [`network`], each server further set by `more`.
async fn network_with(more: impl Fn(&mut Config)) -> Vec<TestServer> {
    servers_each(&[A, B, C, D], |i, started, config| {
        more(config);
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

/// Asks `server`'s hub-side connection `client` for `channel`'s call,
/// naming `via` as the server it would rather use.
async fn join_call(client: &mut Client, channel: u64, via: &str) -> Reply {
    client
        .request(Request::JoinVoice(pb::JoinVoice {
            channel,
            via: via.into(),
        }))
        .await
        .unwrap()
}

/// Presents `ticket` at `via` as `person`'s device would: the status and
/// the JSON answer.
async fn redeem(
    via: &TestServer,
    person: &Person,
    document: Signed,
    ticket: Signed,
) -> (u16, serde_json::Value) {
    let presentation = person.device.sign(
        Purpose::TicketPresentation,
        pb::TicketPresentation {
            ticket: Some(ticket),
            via: via.app.config.domain.to_string(),
            time: now(),
            nonce: comvoip_server::random_bytes::<16>().to_vec(),
        }
        .encode_to_vec(),
    );
    let body = pb::RedeemTicket {
        presentation: Some(presentation),
        identity_document: Some(document),
    }
    .encode_to_vec();
    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/calls/ticket", via.addr))
        .header("content-type", "application/x-protobuf")
        .body(body)
        .send()
        .await
        .unwrap();
    (response.status().as_u16(), response.json().await.unwrap())
}

/// Federated calls on, with a LiveKit whose tokens are only signed: no
/// LiveKit need run.
fn holds_calls(c: &mut Config) {
    c.federated_calls = true;
    c.livekit = Some(comvoip_server::config::LiveKitConfig {
        public_url: format!("ws://{}.livekit.invalid", c.domain),
        api_url: "http://127.0.0.1:9".into(),
        api_key: "comvoip".into(),
        api_secret: "a-test-secret-of-at-least-32-chars".into(),
    });
}

/// R5's network branch: a conversation's call runs on a network peer its
/// members named to keep copies, which redeems the hub's ticket for a
/// caller it has no account or membership for; a server outside the
/// hub's network is never named, and refuses a ticket the hub signed for
/// it.
#[tokio::test]
async fn a_call_runs_on_a_network_peer_named_to_keep_copies_and_nowhere_outside_the_network() {
    let all = network_with(holds_calls).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let (space, alice, mut client) = conversation(a).await;
    let document = alice.document_at("alice@a.example", 1);
    let call = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "call".into(),
        ..Default::default()
    });
    let entry = client.entry(&alice.identity, call).await;
    let channel = client.submit(entry).await.unwrap().sequence;

    // Named by no one, b isn't taken, whatever network it shares.
    let Reply::VoiceToken(_) = join_call(&mut client, channel, B).await else {
        panic!("a server no member named held the call");
    };
    name_servers(&mut client, &alice, &[B, C], &[]).await;

    // c, named but outside a's network, isn't taken either.
    let Reply::VoiceToken(_) = join_call(&mut client, channel, C).await else {
        panic!("a server outside the hub's network held the call");
    };
    // A ticket the hub signs for c anyway is refused there.
    let for_c = a.app.server.sign(
        Purpose::CallTicket,
        pb::CallTicket {
            issuer: A.into(),
            via: C.into(),
            space,
            channel,
            identity: alice.id().to_vec(),
            device: alice.device.public().to_vec(),
            publish: vec!["microphone".into()],
            expires: now() + 60,
        }
        .encode_to_vec(),
    );
    let (status, answer) = redeem(c, &alice, document.clone(), for_c).await;
    assert_eq!(
        (status, answer["code"].as_str()),
        (403, Some("TICKET_NOT_SERVED")),
        "{answer}"
    );

    // b, a network peer named to keep copies, holds it.
    let Reply::CallTicket(issued) = join_call(&mut client, channel, B).await else {
        panic!("the network peer wasn't named to hold the call");
    };
    assert_eq!(issued.via, B);
    let (status, token) = redeem(b, &alice, document, issued.ticket.unwrap()).await;
    assert_eq!(status, 200, "{token}");
    assert_eq!(token["room"], format!("{A}/{space}/{channel}").as_str());
}

/// A ticket naming a network peer as its issuer but signed by someone
/// else is refused before anything it carries is kept: the identity
/// document of a stranger it presents is never stored.
#[tokio::test]
async fn a_ticket_its_issuer_did_not_sign_stores_nothing() {
    let all = network_with(holds_calls).await;
    let b = &all[1];
    let stranger = Person::new();
    let forged = stranger.identity.sign(
        Purpose::CallTicket,
        pb::CallTicket {
            issuer: A.into(),
            via: B.into(),
            space: 1,
            channel: 1,
            identity: stranger.id().to_vec(),
            device: stranger.device.public().to_vec(),
            publish: vec!["microphone".into()],
            expires: now() + 60,
        }
        .encode_to_vec(),
    );
    let document = stranger.document_at("stranger@e.example", 1);
    let (status, answer) = redeem(b, &stranger, document, forged).await;
    let stored: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM identities WHERE identity_key = $1)")
            .bind(stranger.id().as_bytes().as_slice())
            .fetch_one(&b.app.pool)
            .await
            .unwrap();
    assert_eq!(
        (status, answer["code"].as_str(), stored),
        (403, Some("TICKET_FORGED"), false),
        "{answer}"
    );
}

/// The community founded on `a` by its owner, with five text channels
/// (the fifth holding three messages) and no invite; the owner's
/// connection.
async fn community(a: &TestServer) -> (Person, Client) {
    let owner = Person::new();
    let (mut client, _) = Client::login(a, &owner).await;
    client
        .submit_with_token(found(&owner), a.claim_token.as_ref().unwrap())
        .await
        .unwrap();
    for n in 1..=5 {
        let text = Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Text.into(),
            name: format!("channel-{n}"),
            ..Default::default()
        });
        let entry = client.entry(&owner.identity, text).await;
        client.submit(entry).await.unwrap();
    }
    stored_traffic(a, 0, 100, 7).await;
    (owner, client)
}

fn community_copies(add: &[&str]) -> Change {
    Change::ReplicaSet(pb::ReplicaSet {
        add: add.iter().map(|d| d.to_string()).collect(),
        remove: vec![],
        homes: pb::ReplicaHomes::Off as i32,
    })
}

/// R6 for communities: the owner names a network peer to keep copies of
/// the community, which it holds within a minute and serves read-only to
/// members once the community's server is gone; a server outside the
/// network is told nothing and reads nothing.
#[tokio::test]
async fn a_network_peer_keeps_a_copy_of_a_community_and_serves_it_once_its_server_is_gone() {
    let mut all = network().await;
    let (owner, mut client) = community(&all[0]).await;
    // A member without "Manage server" can't name one.
    let alice = Person::new();
    let entry = client
        .entry(&owner.identity, invite_for(b"alice's", &alice))
        .await;
    client.submit(entry).await.unwrap();
    let (mut at_a_alice, _) = Client::login(&all[0], &alice).await;
    let entry = at_a_alice
        .entry(&alice.identity, join(&alice, b"alice's"))
        .await;
    at_a_alice.submit(entry).await.unwrap();
    let entry = at_a_alice
        .entry(&alice.identity, community_copies(&[B]))
        .await;
    let refused = at_a_alice.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted, "{refused:?}");

    let entry = client
        .entry(&owner.identity, community_copies(&[B, C]))
        .await;
    client.submit(entry).await.unwrap();
    let (b, c) = (&all[1], &all[2]);
    until(
        "b keeping a complete copy of the community",
        Duration::from_secs(60),
        || async { replicas_of_a(b).await == [3] },
    )
    .await;
    let told = asked_by(b).await.unwrap();
    assert_eq!(
        told.replicas.iter().map(|r| r.space).collect::<Vec<_>>(),
        [0]
    );
    // c, named but outside the network, is told and reads nothing.
    for path in ["/v1/peer/replicas", "/v1/peer/spaces/0/log"] {
        let read =
            peer::pull::<pb::PeerLog>(&c.app, &host(A), path, Duration::from_secs(10), 1 << 20)
                .await;
        match read {
            Err(PullError::Refused { code, .. }) => assert_eq!(code, "PEER_NOT_NAMED", "{path}"),
            other => panic!("{path}: {other:?}"),
        }
    }
    assert!(replicas_of_a(c).await.is_empty());
    let head = client.head().await.sequence;

    // The community's server stops for good.
    let mut a = all.remove(0);
    let _ = a.stop.take().unwrap().send(());
    a.task.abort();
    let b = &all[0];
    let copy: i64 = sqlx::query_scalar("SELECT id FROM spaces WHERE moved_from = $1")
        .bind(A)
        .fetch_one(&b.pool)
        .await
        .unwrap();
    // A member asking b for a copy of a's community learns where it is.
    let (mut at_b, _) = Client::login(b, &owner).await;
    let found = common::kept::keep(&mut at_b, A, 0, &told.replicas[0].root_hash)
        .await
        .unwrap();
    assert_eq!(
        (found.state, found.space),
        (pb::replica_state::State::Ready as i32, copy as u64)
    );
    let ready = at_b.open_space(copy as u64).await.unwrap();
    assert!(ready.member);
    let entries = at_b.entries().await.unwrap();
    assert_eq!(entries.len() as u64, head + 1);
    assert_eq!(
        Community::replay(&entries).unwrap().kind,
        pb::SpaceKind::Community
    );
    let history = at_b
        .request(Request::GetHistory(pb::GetHistory {
            channel: 5,
            before: 0,
            limit: 50,
            ..Default::default()
        }))
        .await
        .unwrap();
    match history {
        Reply::Messages(m) => assert_eq!(m.messages.len(), 3),
        other => panic!("unexpected reply {other:?}"),
    }
    // Read-only: a's community has no hub here.
    let entry = at_b.entry(&owner.identity, community_copies(&[D])).await;
    let refused = at_b.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved, "{refused:?}");
}
