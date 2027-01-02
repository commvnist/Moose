//! Server networks: a server keeps a copy of a conversation hosted on a
//! network peer once a member names it to (`ReplicaSet add`), within a
//! minute, and deletes it once a member removes it or it leaves the
//! network; a server outside the network (not on the keeper's list, or not
//! naming the network on its card) is told nothing and, named, reads
//! nothing; against real servers on real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL).

mod common;

use std::time::{Duration, Instant};

use common::*;
use moose_core::address::Host;
use moose_server::config::NetworkConfig;
use moose_server::network::Invite;
use moose_server::peer::{self, PullError};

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
    let all = servers_each(&[A, B, C, D], |i, started, config| {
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
    .await;
    until_networks_held(&all).await;
    all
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
            everyone: None,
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

/// The operator put the hub in this network, not whoever is in the
/// conversations it keeps copies of for it.
#[tokio::test]
async fn a_copy_kept_for_the_network_tells_its_members_homes_no_door() {
    let door = moose_server::doors::Door::parse("00112233445566778899aabbccddeeff");
    let to_a = kept::Recorder::start().await;
    let all = network_with(|c| {
        if c.domain == host(B) {
            c.door = door.clone();
            to_a.between(c, A);
        }
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let (_, alice, mut client) = conversation(a).await;
    let (bob, carol) = (Person::new(), Person::new());
    kept::join_by_invite(a, &mut client, &alice, &bob, "bob@far.example").await;
    // Carol is at home on b, and hasn't opened the copy there.
    kept::join_by_invite(a, &mut client, &alice, &carol, "carol@b.example").await;
    kept::at_home(b, &carol, "carol@b.example").await;
    name_servers(&mut client, &alice, &[B], &[]).await;
    let within = Duration::from_secs(180);
    until("b keeping a complete replica", within, || async {
        replicas_of_a(b).await == [3]
    })
    .await;
    until("b's dealing with both", within, || {
        let check = moose_server::doors::check_in(&b.app.config, b.pool.clone());
        async {
            check
                .await
                .unwrap()
                .iter()
                .any(|l| l.contains("far.example"))
        }
    })
    .await;
    let lines = moose_server::doors::check_in(&b.app.config, b.pool.clone());
    let lines = lines.await.unwrap();
    assert!(
        lines.contains(&"server: far.example untold".into()),
        "{lines:?}"
    );
    for path in ["/v1/peer/replicas", "/v1/peer/spaces/"] {
        let told = to_a.doors(path);
        assert!(
            !told.is_empty() && told.iter().all(Option::is_some),
            "{path}"
        );
    }
    // Told, though no such door leads to b.
    assert!(
        lines.contains(&"server: a.example waiting".into()),
        "{lines:?}"
    );
}

/// The network's word is for its own servers, not for one outside it that a
/// member moves the conversation to.
#[tokio::test]
async fn a_copy_kept_for_the_network_hands_no_door_to_a_server_outside_it() {
    let door = moose_server::doors::Door::parse("00112233445566778899aabbccddeeff");
    let (to_a, to_c) = (kept::Recorder::start().await, kept::Recorder::start().await);
    let all = network_with(|c| {
        if c.domain == host(B) {
            c.door = door.clone();
            to_a.between(c, A);
            to_c.between(c, C);
        }
    })
    .await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = kept::conversation(a, pb::SpaceKind::Group).await;
    // At home on b, which goes on keeping the copy, and never opens it there.
    kept::at_home(b, &chat.bob, "bob@b.example").await;
    let mallory = Person::new();
    let theirs = "mallory@c.example";
    let alice = &chat.alice;
    kept::join_by_invite(a, &mut chat.at_a_alice, alice, &mallory, theirs).await;
    name_servers(&mut chat.at_a_alice, alice, &[B], &[]).await;
    let within = Duration::from_secs(60);
    until("b asking a for its head", within, || async {
        !to_a.doors("/v1/peer/heads").is_empty()
    })
    .await;
    assert!(to_a.doors("/v1/peer/").iter().all(Option::is_some));

    let mut at_c = kept::at_home(c, &mallory, theirs).await;
    let to = kept::until_ready_to_move(&mut at_c, A, chat.space, &chat.root).await;
    let (mut at_a, _) = Client::login_with(a, &mallory, mallory.document_at(theirs, 1)).await;
    at_a.open_space(chat.space).await.unwrap();
    kept::move_there(&mut at_a, &mallory, C, to).await;
    until("b asking c", within, || async {
        !to_c.doors("/v1/peer/").is_empty()
    })
    .await;
    let told = to_c.doors("/");
    assert!(told.iter().all(Option::is_none), "the door went out");
}

/// What a network peer had kept here takes none of the room for copies that
/// people without an account here ask for.
#[tokio::test]
async fn a_network_peers_copies_leave_visitors_their_room() {
    let all = network().await;
    let (a, b) = (&all[0], &all[1]);
    let chat = kept::conversation(a, pb::SpaceKind::Group).await;
    kept::at_home(b, &chat.bob, "bob@b.example").await;
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         SELECT n, $1, 1, true, $2, 1000 + n, sha256(int8send(n)) FROM generate_series(1, 500) n",
    )
    .bind(a.app.server.public().as_bytes().as_slice())
    .bind(A)
    .execute(&b.pool)
    .await
    .unwrap();
    let document = chat.alice.document_at("alice@a.example", 1);
    let (mut at_b_alice, _) = Client::login_with(b, &chat.alice, document).await;
    at_b_alice.space = 0;
    let asked = Request::MoveSpace(pb::MoveSpace {
        from: A.into(),
        space: chat.space,
        root_hash: chat.root.clone(),
        grant: None,
    });
    at_b_alice.request(asked).await.unwrap();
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
    take_over(&b).await;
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

/// Has `server`, started again, follow its replicas at once: the process
/// before may have held them, for 90 seconds yet.
async fn take_over(server: &TestServer) {
    sqlx::query("UPDATE spaces SET progress_at = NULL WHERE replica")
        .execute(&server.pool)
        .await
        .unwrap();
}

/// A hub out of reach, perhaps for good, is no reason to delete a copy kept
/// for the network, not even once the network's list is without it; but a
/// server that leaves the network itself deletes its copies all the same.
#[tokio::test]
async fn a_server_that_leaves_the_network_deletes_its_copies_though_their_hub_is_gone() {
    let mut all = network().await;
    let (_, alice, mut client) = conversation(&all[0]).await;
    name_servers(&mut client, &alice, &[B], &[]).await;
    until(
        "b keeping a complete replica",
        Duration::from_secs(60),
        || async { replicas_of_a(&all[1]).await == [3] },
    )
    .await;
    let b = all.remove(1);
    all.remove(0).stop().await;

    // As a list without the hub: b keeps a network of its own.
    let recount_every = Duration::from_secs(1);
    let b = b.restart_with(|config| {
        config.network = Some(NetworkConfig::Keep([host(C)].into()));
        config.recount_every = recount_every;
    });
    let b = b.await;
    take_over(&b).await;
    let unreachable = || async {
        sqlx::query_scalar::<_, bool>("SELECT hub_unreachable_since IS NOT NULL FROM spaces")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    };
    until("b missing the hub", Duration::from_secs(30), unreachable).await;
    // Asked again after 2 seconds, then 4.
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_eq!(replicas_of_a(&b).await, [3]);

    let b = b.restart_with(|config| config.network = None).await;
    take_over(&b).await;
    until(
        "b deleting its replica",
        Duration::from_secs(30),
        || async { replicas_of_a(&b).await.is_empty() },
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
            nonce: moose_server::random_bytes::<16>().to_vec(),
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
    c.livekit = Some(moose_server::config::LiveKitConfig {
        public_url: format!("ws://{}.livekit.invalid", c.domain),
        api_url: "http://127.0.0.1:9".into(),
        api_key: "moose".into(),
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

/// A network peer that shows this server's own community as a space of its
/// own, its log naming this server to keep copies, has it copied here, but
/// the copy takes none of the community's files; hosted here still, or
/// moved twice since, to the peer in the end.
#[tokio::test]
async fn a_network_peers_copy_takes_no_file_of_this_servers_own_community() {
    use common::kept::*;
    for moved in [false, true] {
        let all = network().await;
        let (a, b) = (&all[0], &all[1]);
        let (owner, mut client) = community(a).await;
        sqlx::query("UPDATE media_usage SET bytes = bytes + 4")
            .execute(&a.pool)
            .await
            .unwrap();
        let entry = client
            .entry(&owner.identity, community_copies(&[A, B, C]))
            .await;
        client.submit(entry).await.unwrap();
        let mut log = client.entries().await.unwrap();
        for (to, space) in [(C, 9), (B, 5)].into_iter().filter(|_| moved) {
            let last = log.len() as u64 - 1;
            let next = sign_entry(
                &owner.identity,
                last + 1,
                Some(entry_hash(&log[last as usize])),
                now(),
                Change::HubMove(pb::HubMove {
                    space,
                    to_domain: to.into(),
                    reason: pb::MoveReason::Manual as i32,
                    base_sequence: last,
                    reachability: vec![],
                }),
            );
            if to == C {
                assert!(a.app.community.take_moved_away(&next).await.unwrap());
            }
            log.push(next);
        }
        shows_as_its_own(b, 5, pb::SpaceKind::Community, &log).await;
        sqlx::query("INSERT INTO space_replicas (space, domain) VALUES (5, $1)")
            .bind(A)
            .execute(&b.pool)
            .await
            .unwrap();
        common::kept::until("the copy", || async {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM spaces WHERE moved_space = 5 AND copied_at IS NOT NULL)",
            )
            .fetch_one(&a.pool)
            .await
            .unwrap()
        })
        .await;
        assert_eq!(holds_file(a).await, Some((0, Some(100))), "moved: {moved}");
    }
}

fn keyed_invite(code: &[u8]) -> Change {
    Change::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        code_key: moose_core::community::invite_code_key(code)
            .public()
            .to_vec(),
        ..Default::default()
    })
}

fn hub_move(to: &str, space: u64, base_sequence: u64) -> Change {
    Change::HubMove(pb::HubMove {
        space,
        to_domain: to.into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence,
        reachability: vec![],
    })
}

/// `change` by `author`, on the log `client` reads: signed without asking
/// for the head, which a community that moved answers only with where.
async fn entry_on_log(client: &mut Client, author: &SigningKey, change: Change) -> Signed {
    let log = client.entries().await.unwrap();
    sign_entry(
        author,
        log.len() as u64,
        Some(entry_hash(log.last().unwrap())),
        now(),
        change,
    )
}

/// Starts making a password account named `name` on `server` with
/// `admission`, as the app's sign-up page does: the status and body.
async fn start_account(
    server: &TestServer,
    name: &str,
    admission: serde_json::Value,
) -> (u16, serde_json::Value) {
    use base64::Engine;
    let registration = opaque_ke::ClientRegistration::<moose_core::account::Suite>::start(
        &mut rand_core::OsRng,
        b"pw",
    )
    .unwrap();
    let mut body = serde_json::json!({
        "name": name,
        "request": base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(registration.message.serialize()),
    });
    body.as_object_mut()
        .unwrap()
        .extend(admission.as_object().unwrap().clone());
    let response = reqwest::Client::new()
        .post(format!(
            "http://{}/v1/account/password/register/start",
            server.addr
        ))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or_default())
}

fn invite_admission(code: &[u8]) -> serde_json::Value {
    use base64::Engine;
    serde_json::json!({
        "invite_code": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(code),
    })
}

/// A home move's admission to `domain`: `member`'s proof, for `name`.
fn member_admission(member: &Person, domain: &str, name: &str) -> serde_json::Value {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let time = now();
    let signature =
        moose_core::account::sign_move_proof(&member.identity, &host(domain), name, time);
    serde_json::json!({ "member_proof": {
        "document": b64.encode(member.document(1, vec![]).encode_to_vec()),
        "signature": b64.encode(signature),
        "time": time,
    }})
}

/// A home move's admission to `domain` for `person`, a member there only
/// by the member key `key`: the move proof with the profile binding the
/// key to `person`, and the key's signature on the same proof.
fn member_key_admission(
    person: &Person,
    key: &Person,
    domain: &str,
    name: &str,
) -> serde_json::Value {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let current = person.document(1, vec![]);
    let profile = moose_core::member::profile(&person.identity, &verified(&current), &key.id());
    let mut admission = member_admission(person, domain, name);
    let signature = moose_core::account::sign_move_proof(
        &key.identity,
        &host(domain),
        name,
        admission["member_proof"]["time"].as_u64().unwrap(),
    );
    let proof = admission["member_proof"].as_object_mut().unwrap();
    proof.insert(
        "member_profile".into(),
        serde_json::json!(b64.encode(profile)),
    );
    proof.insert(
        "member_signature".into(),
        serde_json::json!(b64.encode(signature)),
    );
    admission
}

fn create_webhook(channel: u64, token: &[u8]) -> Change {
    use sha2::Digest;
    Change::CreateWebhook(pb::CreateWebhook {
        channel,
        name: "CI".into(),
        token_hash: sha2::Sha256::digest(token).to_vec(),
        relay_bot: vec![],
    })
}

/// Posts a text to webhook `id` with `token`; answers the status.
async fn post_hook(server: &TestServer, id: u64, token: &[u8]) -> u16 {
    use base64::Engine as _;
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token);
    reqwest::Client::new()
        .post(format!("http://{}/v1/hooks/{id}/{token}", server.addr))
        .header("content-type", "application/json")
        .body(r#"{"content":"build passed"}"#)
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// R3 for communities: an admin moves the community to the network peer
/// keeping its copy, which serves it as its hub with its history and
/// takes the next change; the founding server refuses its writes and
/// sends a joiner by an old invite on to the hub, which admits accounts
/// and home moves by the community (unless its operator turned that off)
/// while the founding server no longer does; a member without "Manage
/// server" can't move it.
#[tokio::test]
async fn a_community_moves_to_the_network_peer_keeping_its_copy_and_newcomers_follow_it() {
    let mut all = network_with(|c| c.bots = true).await;
    let (owner, mut client) = community(&all[0]).await;
    let entry = client
        .entry(&owner.identity, create_webhook(5, b"hook"))
        .await;
    let webhook = client.submit(entry).await.unwrap().sequence;
    assert_eq!(post_hook(&all[0], webhook, b"hook").await, 204);
    let entry = client.entry(&owner.identity, keyed_invite(b"old")).await;
    client.submit(entry).await.unwrap();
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
    // A home move to the founding server by membership, before the move.
    let (status, body) =
        start_account(&all[0], "alice", member_admission(&alice, A, "alice")).await;
    assert_eq!(status, 200, "{body}");
    // Bob is a member under a member key only.
    let bob = Person::new();
    let bob_key = Person::new();
    let entry = client
        .entry(&owner.identity, invite_for(b"bob's", &bob_key))
        .await;
    client.submit(entry).await.unwrap();
    let (mut at_a_bob, _) = Client::login(&all[0], &bob_key).await;
    let entry = at_a_bob
        .entry(&bob_key.identity, join(&bob_key, b"bob's"))
        .await;
    at_a_bob.submit(entry).await.unwrap();

    let entry = client.entry(&owner.identity, community_copies(&[B])).await;
    client.submit(entry).await.unwrap();
    let b = &all[1];
    until(
        "b keeping a complete copy of the community",
        Duration::from_secs(60),
        || async { replicas_of_a(b).await == [3] },
    )
    .await;
    let copy: i64 = sqlx::query_scalar("SELECT id FROM spaces WHERE moved_from = $1")
        .bind(A)
        .fetch_one(&b.pool)
        .await
        .unwrap();
    let copy = copy as u64;

    // A member without "Manage server" can't move it.
    let head = at_a_alice.head().await.sequence;
    let entry = at_a_alice
        .entry(&alice.identity, hub_move(B, copy, head))
        .await;
    let refused = at_a_alice.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted, "{refused:?}");

    let head = client.head().await.sequence;
    let entry = client.entry(&owner.identity, hub_move(B, copy, head)).await;
    client.submit(entry).await.unwrap();
    let old_log = client.entries().await.unwrap();
    until(
        "the copy landing as the hub",
        Duration::from_secs(30),
        || async {
            sqlx::query_scalar::<_, bool>("SELECT landed AND NOT replica FROM spaces WHERE id = $1")
                .bind(copy as i64)
                .fetch_one(&b.pool)
                .await
                .unwrap()
        },
    )
    .await;

    // The founding server is written no more, and says where it went.
    let a = &all[0];
    let entry = entry_on_log(&mut client, &owner.identity, invite(b"late")).await;
    let refused = client.submit(entry).await.unwrap_err();
    assert_eq!(
        (
            code(&refused),
            refused.moved_domain.as_str(),
            refused.moved_space
        ),
        (ErrorCode::SpaceMoved, B, copy),
        "{refused:?}"
    );
    // A number a browser reads exactly, as refusals name it in JSON.
    assert!(copy < 1 << 53, "{copy}");
    // Its webhooks stop there rather than keep posts no one relays.
    assert_eq!(post_hook(a, webhook, b"hook").await, 410);
    let carol = Person::new();
    let (mut at_a_carol, _) = Client::login(a, &carol).await;
    // A joiner signs on the head it is given, and its Join is sent on.
    let head = at_a_carol.head().await;
    let joining = sign_entry(
        &carol.identity,
        head.sequence + 1,
        Some(head.hash.as_slice().try_into().unwrap()),
        now(),
        join(&carol, b"old"),
    );
    let refused = at_a_carol.submit(joining).await.unwrap_err();
    assert_eq!(
        (
            code(&refused),
            refused.moved_domain.as_str(),
            refused.moved_space
        ),
        (ErrorCode::SpaceMoved, B, copy),
        "{refused:?}"
    );
    // It admits no account by the community's invites, nor a home move by
    // its membership, and says where the community went.
    for (name, admission) in [
        ("carol", invite_admission(b"old")),
        ("alice", member_admission(&alice, A, "alice")),
        ("bob", member_key_admission(&bob, &bob_key, A, "bob")),
    ] {
        let (status, body) = start_account(a, name, admission).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (403, Some("SPACE_MOVED")),
            "{body}"
        );
        assert_eq!(
            body["moved_to"],
            serde_json::json!({ "domain": B, "space": copy })
        );
    }
    // Its accounts and conversations go on: a home account starts one.
    make_home_account(a, &owner, "owner").await;
    client.create_space(pb::SpaceKind::Group).await.unwrap();

    // The hub serves the community with its history, and takes the next
    // change, signed by a member who has no account there.
    let (mut at_b, _) = Client::login(b, &owner).await;
    assert!(at_b.open_space(copy).await.unwrap().member);
    assert_eq!(at_b.entries().await.unwrap(), old_log);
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
    let entry = at_b.entry(&owner.identity, keyed_invite(b"new")).await;
    let accepted = at_b.submit(entry).await.unwrap();
    assert_eq!(accepted.sequence, old_log.len() as u64);

    // A person with no account follows the old invite to the hub: it
    // admits an account by it, and joins there.
    let (status, body) = start_account(b, "carol", invite_admission(b"old")).await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = start_account(b, "alice", member_admission(&alice, B, "alice")).await;
    assert_eq!(status, 200, "{body}");
    let (status, body) =
        start_account(b, "bob", member_key_admission(&bob, &bob_key, B, "bob")).await;
    assert_eq!(status, 200, "{body}");
    let (mut at_b_carol, _) = Client::login(b, &carol).await;
    at_b_carol.open_space(copy).await.unwrap();
    let head = at_b_carol.head().await;
    let proof = moose_core::community::invite_proof(
        b"old",
        &head.root_hash.clone().try_into().unwrap(),
        &carol.id(),
        &head.hash.clone().try_into().unwrap(),
    );
    let joined = Change::Join(pb::Join {
        code_proof: proof,
        code_hash: invite_code_hash(b"old").to_vec(),
        identity_document: Some(carol.document(1, vec![])),
        ..Default::default()
    });
    let entry = at_b_carol.entry(&carol.identity, joined).await;
    at_b_carol.submit(entry).await.unwrap();
    assert!(
        Community::replay(&at_b_carol.entries().await.unwrap())
            .unwrap()
            .is_member(&carol.id())
    );

    // With its operator's setting off, the hub admits no one by it.
    let b = all
        .remove(1)
        .restart_with(|c| c.accounts_for_hosted = false)
        .await;
    for (name, admission) in [
        ("dave", invite_admission(b"new")),
        ("alice", member_admission(&alice, B, "alice")),
        ("bob", member_key_admission(&bob, &bob_key, B, "bob")),
    ] {
        let (status, body) = start_account(&b, name, admission).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (403, Some("NOT_PERMITTED")),
            "{body}"
        );
        // A member, by identity or member key, is told why.
        if name != "dave" {
            assert!(
                body["message"]
                    .as_str()
                    .unwrap()
                    .contains("makes no accounts for communities that moved to it"),
                "{body}"
            );
        }
    }

    // A founding server whose community moved hosts no conversation for
    // the members it still lists, though its operator hosts for members.
    let a = all
        .remove(0)
        .restart_with(|c| c.host_for_members = true)
        .await;
    let document = alice.document_at("alice@b.example", 1);
    let (mut at_b_alice, _) = Client::login_with(&b, &alice, document.clone()).await;
    make_home_account(&b, &alice, "alice").await;
    let space = at_b_alice.create_space(pb::SpaceKind::Group).await.unwrap();
    at_b_alice.open_space(space).await.unwrap();
    let found = sign_entry(
        &alice.identity,
        0,
        None,
        now(),
        Change::Found(pb::Found {
            everyone: None,
            name: "Chat".into(),
            owner_document: Some(document.clone()),
            kind: pb::SpaceKind::Group.into(),
            names_key_id: Default::default(),
            sealed_name: Default::default(),
        }),
    );
    let root = entry_hash(&found).to_vec();
    at_b_alice.submit(found).await.unwrap();
    let grant = pb::CopyGrant {
        hub: B.into(),
        space,
        to: A.into(),
        expires: now() + 3600,
        member: alice.id().to_vec(),
    };
    let grant = alice
        .identity
        .sign(Purpose::CopyGrant, grant.encode_to_vec());
    let (mut at_a_alice, _) = Client::login_with(&a, &alice, document).await;
    let refused = at_a_alice
        .request(Request::MoveSpace(pb::MoveSpace {
            from: B.into(),
            space,
            root_hash: root,
            grant: Some(grant),
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted, "{refused:?}");
}

/// The keys kept outlast a restart, as the owner's server is updated and a
/// name taken over in between; a server only somebody named isn't told of.
#[tokio::test]
async fn an_owner_is_told_which_server_they_deal_with_changed_its_key() {
    async fn told(a: &TestServer) -> Vec<String> {
        for domain in [B, C] {
            a.app.peers.key(&host(domain), false).await.unwrap();
        }
        moose_server::servers::note_keys(&a.app).await.unwrap();
        sqlx::query_scalar(moose_server::servers::CHANGED_KEYS)
            .fetch_one(&a.pool)
            .await
            .unwrap()
    }
    let mut all = network().await;
    assert!(told(&all[0]).await.is_empty(), "the first key known");
    // `b` is out of reach for long, as is one not dealt with.
    for long_ago in [
        "INSERT INTO peers (domain, server_key, read_at) VALUES ('gone.example', '', now())",
        "UPDATE peers SET read_at = now() - interval '91 days'",
    ] {
        sqlx::query(long_ago).execute(&all[0].pool).await.unwrap();
    }
    moose_server::servers::expire(&all[0].app).await.unwrap();
    let kept: Vec<String> = sqlx::query_scalar("SELECT domain FROM peers ORDER BY domain")
        .fetch_all(&all[0].pool)
        .await
        .unwrap();
    let is_kept = |domain: &str| kept.iter().any(|k| k == domain);
    assert!(is_kept(B) && !is_kept("gone.example"), "{kept:?}");
    // `b` and `c` are set up anew, each with a key of its own.
    for i in [1, 2] {
        sqlx::query("DELETE FROM server_key")
            .execute(&all[i].pool)
            .await
            .unwrap();
        let anew = all.remove(i).restart_with(|_| {}).await;
        all.insert(i, anew);
    }
    let a = all.remove(0).restart_with(|_| {}).await;
    assert_eq!(told(&a).await, [B]);
    // Told once more only for another change.
    sqlx::query("UPDATE peers SET changed_at = now() - interval '15 days'")
        .execute(&a.pool)
        .await
        .unwrap();
    let a = a.restart_with(|_| {}).await;
    assert!(told(&a).await.is_empty(), "the same key as before");
    // `c` comes to keep a copy after its card was read and passed over.
    let (space, ..) = conversation(&a).await;
    sqlx::query("INSERT INTO space_replicas (space, domain) VALUES ($1, $2)")
        .bind(space as i64)
        .bind(C)
        .execute(&a.pool)
        .await
        .unwrap();
    moose_server::servers::note_keys(&a.app).await.unwrap();
    let known: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM peers WHERE domain = $1)")
        .bind(C)
        .fetch_one(&a.pool)
        .await
        .unwrap();
    assert!(known, "the key in a card read before");
}
