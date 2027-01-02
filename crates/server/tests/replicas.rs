//! Replicas: a member's home keeps a copy of a conversation hosted
//! elsewhere, follows its hub within seconds, serves its history to
//! members read-only, also once the hub has stopped, answers no other
//! server about it, and deletes it once its log turns copies off; against
//! real servers on real PostgreSQL (MOOSE_TEST_DATABASE_URL).

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::kept::*;
use common::sets::{change, item, library, open_set, per_channel, publishing, send};
use common::*;
use moose_core::address::Host;
use moose_server::config::NetworkConfig;
use moose_server::network::Invite;
use moose_server::peer::{self, PullError};
use sha2::{Digest as _, Sha256};
use tokio::net::{TcpListener, TcpStream};

const A: &str = "a.example";
const B: &str = "b.example";
const C: &str = "c.example";

/// Stores a message in `channel` of `space` on `server`, as delivery
/// would; its id.
async fn store_message(server: &TestServer, space: u64, channel: u64, envelope: &[u8]) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES ($1, $2, '\\x01', 1, $3, 1700000000, false) RETURNING id",
    )
    .bind(space as i64)
    .bind(channel as i64)
    .bind(envelope)
    .fetch_one(&server.pool)
    .await
    .unwrap()
}

type Stored = (i64, i64, Vec<u8>);

async fn stored(server: &TestServer, space: u64) -> Vec<Stored> {
    sqlx::query_as("SELECT id, channel, envelope FROM messages WHERE space = $1 ORDER BY id")
        .bind(space as i64)
        .fetch_all(&server.pool)
        .await
        .unwrap()
}

/// Nothing else reads the card of a server that only gives a copy, so the
/// owner hears of its new key by this server reading it unasked.
#[tokio::test]
async fn an_owner_is_told_that_the_server_a_copy_comes_from_changed_its_key() {
    let mut all = servers(&[A, B]).await;
    let chat = conversation(&all[0], pb::SpaceKind::Direct).await;
    let mut at_b_bob = at_home(&all[1], &chat.bob, "bob@b.example").await;
    until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let b = all.pop().unwrap().restart_with(|_| {}).await;
    until("b keeping a's key", || async {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM peers WHERE domain = $1)")
            .bind(A)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    // `a` is set up anew, with a key of its own.
    let a = all.pop().unwrap();
    sqlx::query("DELETE FROM server_key")
        .execute(&a.pool)
        .await
        .unwrap();
    let _a = a.restart_with(|_| {}).await;
    let b = b.restart_with(|_| {}).await;
    until("b's owner being told", || async {
        let changed: Vec<String> = sqlx::query_scalar(moose_server::servers::CHANGED_KEYS)
            .fetch_one(&b.pool)
            .await
            .unwrap();
        changed == [A]
    })
    .await;
}

/// The design's load is about 100,000 messages a day (about 1.2 a second)
/// per conversation; here twenty a second for ten seconds, and every
/// message must reach the replica, most within 5 seconds of being stored.
#[tokio::test]
async fn a_replica_follows_its_hub_within_seconds_under_load() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    store_message(a, chat.space, chat.channel, b"before").await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    assert_eq!(stored(b, id).await, stored(a, chat.space).await);

    let sent: std::sync::Arc<std::sync::Mutex<HashMap<i64, Instant>>> = Default::default();
    let writing = {
        let (pool, sent) = (a.pool.clone(), sent.clone());
        let (space, channel) = (chat.space as i64, chat.channel as i64);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(50));
            for n in 0..200u32 {
                tick.tick().await;
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
                     VALUES ($1, $2, '\\x01', 1, $3, 1700000000, false) RETURNING id",
                )
                .bind(space)
                .bind(channel)
                .bind(n.to_be_bytes().as_slice())
                .fetch_one(&pool)
                .await
                .unwrap();
                sent.lock().unwrap().insert(id, Instant::now());
            }
        })
    };
    // Midway, an entry joins the log.
    let mut entered: Option<(Instant, u64)> = None;
    let mut seen: HashMap<i64, Instant> = HashMap::new();
    let mut entry_lag = None;
    let started = Instant::now();
    loop {
        if entered.is_none() && started.elapsed() >= Duration::from_secs(5) {
            let entry = chat
                .at_a_alice
                .entry(&chat.alice.identity, invite(b"midway"))
                .await;
            let at = Instant::now();
            let sequence = chat.at_a_alice.submit(entry).await.unwrap().sequence;
            entered = Some((at, sequence));
        }
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM messages WHERE space = $1")
            .bind(id as i64)
            .fetch_all(&b.pool)
            .await
            .unwrap();
        let now = Instant::now();
        for i in ids {
            seen.entry(i).or_insert(now);
        }
        if let (None, Some((at, sequence))) = (entry_lag, entered) {
            let head: Option<i64> =
                sqlx::query_scalar("SELECT max(sequence) FROM governance_log WHERE space = $1")
                    .bind(id as i64)
                    .fetch_one(&b.pool)
                    .await
                    .unwrap();
            if head == Some(sequence as i64) {
                entry_lag = Some(now - at);
            }
        }
        let done = writing.is_finished()
            && entry_lag.is_some()
            && sent.lock().unwrap().keys().all(|i| seen.contains_key(i));
        if done {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(180),
            "the replica didn't catch up within 3 minutes"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let sent = sent.lock().unwrap().clone();
    let mut lags: Vec<Duration> = sent.iter().map(|(i, at)| seen[i] - *at).collect();
    lags.sort();
    let (p95, most) = (lags[lags.len() * 95 / 100], *lags.last().unwrap());
    println!(
        "replication lag over {} messages: median {:?}, 95th percentile {p95:?}, most {most:?}; an entry {:?}",
        lags.len(),
        lags[lags.len() / 2],
        entry_lag.unwrap()
    );
    // A busy machine holds up a few messages for longer, and perhaps the
    // only entry; a replica that follows too slowly is late with many.
    let p90 = lags[lags.len() * 90 / 100];
    assert!(p90 < Duration::from_secs(5), "a tenth took {p90:?} or more");
    let entry = entry_lag.unwrap();
    assert!(entry < Duration::from_secs(30), "the entry took {entry:?}");
    assert_eq!(stored(b, id).await, stored(a, chat.space).await);
}

/// `GET /v1/peer/spaces/{path}` from `from` to `at`.
async fn pull_log(from: &TestServer, at: &str, path: &str) -> Result<pb::PeerLog, PullError> {
    peer::pull(
        &from.app,
        &Host::parse(at).unwrap(),
        &format!("/v1/peer/spaces/{path}"),
        Duration::from_secs(10),
        1 << 20,
    )
    .await
}

/// A replica serves its copy to a member's home, as its hub does, and to
/// no other server; a server no member calls home keeps none.
#[tokio::test]
async fn a_replica_answers_a_member_home_and_no_other_server() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;

    // Stored as complete, but not served by this process yet.
    b.app.spaces.forget(id).await;
    // Alice's home is named: it gets the copy's log as stored.
    let log = pull_log(a, B, &format!("{id}/log")).await.unwrap();
    assert_eq!(log.entries, chat.at_a_alice.entries().await.unwrap());
    // c.example is named in no role, here or at the hub, at any entry.
    for (at, space) in [(B, id), (A, chat.space)] {
        for after in ["", "?after=0", "?after=3"] {
            match pull_log(c, at, &format!("{space}/log{after}")).await {
                Err(PullError::Refused { code, .. }) => assert_eq!(code, "PEER_NOT_NAMED"),
                other => panic!("expected PEER_NOT_NAMED from {at}, got {other:?}"),
            }
        }
    }
    let heads: pb::PeerHeads = peer::pull(
        &c.app,
        &Host::parse(B).unwrap(),
        &format!("/v1/peer/heads?spaces={id}"),
        Duration::from_secs(10),
        1 << 20,
    )
    .await
    .unwrap();
    assert!(heads.heads.is_empty(), "{heads:?}");

    // Bob signed in at c.example, where no member has an account.
    let (mut at_c_bob, _) =
        Client::login_with(c, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    let refused = keep(&mut at_c_bob, A, chat.space, &chat.root)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    let copies: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(copies, 0);
}

/// Once the hub is gone, a member reads the conversation's log and
/// history at their home, as the hub last held them, and writes nothing
/// there.
#[tokio::test]
async fn a_replica_serves_history_after_its_hub_stops() {
    let mut all = servers(&[A, B]).await;
    let mut chat = conversation(&all[0], pb::SpaceKind::Direct).await;
    for text in [b"one".as_slice(), b"two"] {
        store_message(&all[0], chat.space, chat.channel, text).await;
    }
    let mut at_b_bob = at_home(&all[1], &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;

    // Written after the copy was complete: followed.
    store_message(&all[0], chat.space, chat.channel, b"three").await;
    let entry = chat
        .at_a_alice
        .entry(&chat.alice.identity, invite(b"later"))
        .await;
    chat.at_a_alice.submit(entry).await.unwrap();
    let log = chat.at_a_alice.entries().await.unwrap();
    let history = stored(&all[0], chat.space).await;
    let b = &all[1];
    until("the replica taking the last message and entry", || async {
        stored(b, id).await == history
            && sqlx::query_scalar::<_, i64>("SELECT count(*) FROM governance_log WHERE space = $1")
                .bind(id as i64)
                .fetch_one(&b.pool)
                .await
                .unwrap()
                == log.len() as i64
    })
    .await;
    stop(&mut all[0]);

    let b = &all[1];
    let ready = at_b_bob.open_space(id).await.unwrap();
    assert!(ready.member);
    assert_eq!(at_b_bob.entries().await.unwrap(), log);
    let reply = at_b_bob
        .request(Request::GetHistory(pb::GetHistory {
            ids: vec![],
            pins: false,
            thread: 0,
            channel: chat.channel,
            before: 0,
            limit: 0,
            ..Default::default()
        }))
        .await
        .unwrap();
    let Reply::Messages(m) = reply else {
        panic!("unexpected reply {reply:?}")
    };
    let mut read: Vec<Stored> = m
        .messages
        .into_iter()
        .map(|m| (m.id as i64, m.channel as i64, m.envelope))
        .collect();
    read.sort();
    assert_eq!(read, history);

    // Read-only: a change or a message is refused, naming the hub.
    let entry = at_b_bob.entry(&chat.bob.identity, invite(b"here")).await;
    assert_eq!(
        code(&at_b_bob.submit(entry).await.unwrap_err()),
        ErrorCode::SpaceMoved
    );
    let refused = at_b_bob
        .request(Request::SendMessage(pb::SendMessage {
            channel: chat.channel,
            epoch: 1,
            envelope: vec![1],
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved);
    assert_eq!(stored(b, id).await, history);
}

/// A member turns copies on homes off: the home deletes its copy, and
/// keeps none again while the log says so.
#[tokio::test]
async fn turning_copies_on_homes_off_deletes_the_replica() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    stored_traffic(a, chat.space, 100, 7).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    assert_eq!(stored(b, id).await.len(), 3);

    let off = Change::ReplicaSet(pb::ReplicaSet {
        add: vec![],
        remove: vec![],
        homes: pb::ReplicaHomes::Off as i32,
    });
    let entry = chat.at_a_alice.entry(&chat.alice.identity, off).await;
    chat.at_a_alice.submit(entry).await.unwrap();
    until("the replica being deleted", || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT (SELECT count(*) FROM spaces) + (SELECT count(*) FROM messages)
                  + (SELECT count(*) FROM governance_log WHERE space <> 0)
                  + (SELECT count(*) FROM group_commits)",
        )
        .fetch_one(&b.pool)
        .await
        .unwrap()
            == 0
    })
    .await;
    assert!(at_b_bob.open_space(id).await.is_err());
    let refused = keep(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    assert!(refused.message.contains("keeps no copies"), "{refused:?}");
}

/// A new replica's history comes from the hub alone: another member's
/// home that keeps an altered copy can't pass it on.
#[tokio::test]
async fn another_members_home_cannot_alter_a_new_replica() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let carol = Person::new();
    join_by_invite(
        a,
        &mut chat.at_a_alice,
        &chat.alice,
        &carol,
        "carol@c.example",
    )
    .await;
    for n in 0..50u8 {
        store_message(a, chat.space, chat.channel, &[n]).await;
    }
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let at_b = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    assert_ne!(at_b, chat.space, "kept under a number of its own");
    // Bob's home alters its copy of one message.
    let marked = stored(b, at_b).await[10].0;
    sqlx::query("UPDATE messages SET envelope = '\\xbb' WHERE space = $1 AND id = $2")
        .bind(at_b as i64)
        .bind(marked)
        .execute(&b.pool)
        .await
        .unwrap();

    let mut at_c_carol = at_home(c, &carol, "carol@c.example").await;
    let at_c = until_kept(&mut at_c_carol, A, chat.space, &chat.root).await;
    assert_eq!(stored(c, at_c).await, stored(a, chat.space).await);
}

/// A member's leaving, the entry that stops the log naming their home,
/// reaches that home's replica, which is deleted.
#[tokio::test]
async fn the_last_member_at_home_leaving_deletes_the_replica() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    store_message(a, chat.space, chat.channel, b"before").await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;

    let (mut at_a_bob, _) =
        Client::login_with(a, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    at_a_bob.open_space(chat.space).await.unwrap();
    let leave = at_a_bob
        .entry(&chat.bob.identity, Change::Leave(pb::Leave {}))
        .await;
    let left = at_a_bob.submit(leave).await.unwrap().sequence;
    // Bob's home reads the log through his leaving, and no further.
    let log = pull_log(b, A, &format!("{}/log?after={}", chat.space, left - 1))
        .await
        .unwrap();
    assert_eq!(log.entries.len(), 1);
    match pull_log(b, A, &format!("{}/log?after={left}", chat.space)).await {
        Err(PullError::Refused { code, .. }) => assert_eq!(code, "PEER_NOT_NAMED"),
        other => panic!("expected PEER_NOT_NAMED, got {other:?}"),
    }
    until("the replica being deleted", || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT (SELECT count(*) FROM spaces WHERE id = $1)
                  + (SELECT count(*) FROM governance_log WHERE space = $1)",
        )
        .bind(id as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap()
            == 0
    })
    .await;
}

/// The last member at home moving their home elsewhere deletes the
/// replica: the hub no longer names this server, though the member's
/// account here remains.
#[tokio::test]
async fn the_last_member_at_home_moving_home_deletes_the_replica() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;

    let (mut at_a_bob, _) =
        Client::login_with(a, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    at_a_bob.open_space(chat.space).await.unwrap();
    let moved = at_a_bob
        .entry(
            &chat.bob.identity,
            Change::UpdateIdentity(pb::UpdateIdentity {
                document: Some(chat.bob.document_at("bob@c.example", 2)),
            }),
        )
        .await;
    at_a_bob.submit(moved).await.unwrap();
    until("the replica being deleted", || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT (SELECT count(*) FROM spaces WHERE id = $1)
                  + (SELECT count(*) FROM governance_log WHERE space = $1)",
        )
        .bind(id as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap()
            == 0
    })
    .await;
}

/// Moving a conversation to a home that keeps a replica of it lands that
/// replica: it is the copy the move names, served as the hub from then on.
#[tokio::test]
async fn a_move_to_a_home_keeping_a_replica_lands_the_replica() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Direct).await;
    store_message(a, chat.space, chat.channel, b"before").await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;

    at_b_bob.space = 0;
    let state = match at_b_bob
        .request(Request::MoveSpace(pb::MoveSpace {
            from: A.into(),
            space: chat.space,
            root_hash: chat.root.clone(),
            grant: None,
        }))
        .await
        .unwrap()
    {
        Reply::MoveState(s) => s,
        other => panic!("unexpected reply {other:?}"),
    };
    assert_eq!(
        (state.state, state.space),
        (pb::move_state::State::Ready as i32, id)
    );
    let (mut at_a_bob, _) =
        Client::login_with(a, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    at_a_bob.open_space(chat.space).await.unwrap();
    let head = at_a_bob.head().await;
    let moved = sign_entry(
        &chat.bob.identity,
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now(),
        Change::HubMove(pb::HubMove {
            space: id,
            to_domain: B.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: head.sequence,
            reachability: vec![],
        }),
    );
    at_a_bob.submit(moved).await.unwrap();
    until("the replica landing", || async {
        sqlx::query_scalar::<_, bool>("SELECT landed AND NOT replica FROM spaces WHERE id = $1")
            .bind(id as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    at_b_bob.open_space(id).await.unwrap();
    let entry = at_b_bob.entry(&chat.bob.identity, invite(b"at b")).await;
    // The process hears of the landing just after the database has it.
    while let Err(e) = at_b_bob.submit(entry.clone()).await {
        assert_eq!(code(&e), ErrorCode::SpaceMoving);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(stored(b, id).await, stored(a, chat.space).await);
}

/// A conversation that landed opens for writing though the database failed
/// just after it had that stored: nothing else would tell the process.
#[tokio::test]
async fn a_landed_conversation_opens_though_the_database_failed_just_after() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    let ready = until_ready_to_move(&mut bob, A, chat.space, &chat.root).await;
    assert_eq!(ready, id);
    fail_after_landing(b).await;
    move_there(&mut chat.at_a_alice, &chat.alice, B, id).await;
    until("the replica landing", || async {
        sqlx::query_scalar("SELECT to_regclass('away') IS NOT NULL")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    sqlx::query("ALTER TABLE away RENAME TO governance_log")
        .execute(&b.pool)
        .await
        .unwrap();
    bob.open_space(id).await.unwrap();
    let started = Instant::now();
    loop {
        let entry = bob.entry(&chat.bob.identity, invite(b"at b")).await;
        match bob.submit(entry).await {
            Err(e) if started.elapsed() < Duration::from_secs(10) => {
                assert_eq!(code(&e), ErrorCode::SpaceMoving, "{e:?}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            taken => break drop(taken.unwrap()),
        }
    }
}

/// A replica follows its conversation to its new hub also where the move
/// was in the log its first copy took, or its process stopped after taking
/// it: no later entry of the old hub's says so again.
#[tokio::test]
async fn a_replica_whose_copy_took_the_move_follows_the_new_hub() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let carol = Person::new();
    let inviter = &mut chat.at_a_alice;
    join_by_invite(a, inviter, &chat.alice, &carol, "carol@c.example").await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let at_b = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let mut at_c_carol = at_home(c, &carol, "carol@c.example").await;
    let at_c = until_kept(&mut at_c_carol, A, chat.space, &chat.root).await;

    at_b_bob.space = 0;
    let asked = at_b_bob.request(Request::MoveSpace(pb::MoveSpace {
        from: A.into(),
        space: chat.space,
        root_hash: chat.root.clone(),
        grant: None,
    }));
    asked.await.unwrap();
    let (mut at_a_bob, _) =
        Client::login_with(a, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    at_a_bob.open_space(chat.space).await.unwrap();
    let head = at_a_bob.head().await.sequence;
    let to_b = Change::HubMove(pb::HubMove {
        space: at_b,
        to_domain: B.into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: head,
        reachability: vec![],
    });
    let moved = at_a_bob.entry(&chat.bob.identity, to_b).await;
    at_a_bob.submit(moved).await.unwrap();
    let follows = async || -> Option<String> {
        sqlx::query_scalar("SELECT moved_from FROM spaces WHERE id = $1 AND copied_at IS NOT NULL")
            .bind(at_c as i64)
            .fetch_optional(&c.pool)
            .await
            .unwrap()
    };
    let following = async || follows().await.as_deref() == Some(B);
    until("following the new hub", &following).await;

    // As where its process stopped before the copy was complete.
    let back = async |complete: bool| {
        sqlx::query(
            "UPDATE spaces SET moved_from = $2, moved_space = $3, progress_at = NULL, copier = NULL,
               copied_at = CASE WHEN $4 THEN copied_at END
             WHERE id = $1",
        )
        .bind(at_c as i64)
        .bind(A)
        .bind(chat.space as i64)
        .bind(complete)
        .execute(&c.pool)
        .await
        .unwrap();
    };
    back(false).await;
    moose_server::moves::sweep(&c.app).await.unwrap();
    until("the copy to be complete", || async {
        follows().await.is_some()
    })
    .await;
    assert_eq!(follows().await.as_deref(), Some(B));
    // And after it.
    back(true).await;
    until("following the new hub again", &following).await;
}

/// A copy deleted and copied again before the media sweep keeps its
/// files: the new copy's messages own them again.
#[tokio::test]
async fn a_replica_copied_again_keeps_its_files() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    stored_traffic(a, chat.space, 100, 7).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    for homes in [pb::ReplicaHomes::Off, pb::ReplicaHomes::On] {
        let change = Change::ReplicaSet(pb::ReplicaSet {
            add: vec![],
            remove: vec![],
            homes: homes as i32,
        });
        let entry = chat.at_a_alice.entry(&chat.alice.identity, change).await;
        chat.at_a_alice.submit(entry).await.unwrap();
        if homes == pb::ReplicaHomes::Off {
            until("the replica being deleted", || async {
                sqlx::query_scalar::<_, i64>("SELECT count(*) FROM spaces")
                    .fetch_one(&b.pool)
                    .await
                    .unwrap()
                    == 0
            })
            .await;
        }
    }
    let again = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    b.app
        .media
        .sweep(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        )
        .await
        .unwrap();
    let files: Vec<(i64, Option<i64>, String)> =
        sqlx::query_as("SELECT space, message, encode(id, 'hex') FROM blobs")
            .fetch_all(&b.pool)
            .await
            .unwrap();
    // Under another name where b was just deleting the first copy's.
    let [(space, message, name)] = files.as_slice() else {
        panic!("one file: {files:?}");
    };
    assert_eq!((*space, *message), (again as i64, Some(100)));
    assert!(b.app.config.media_dir.join(name).exists());
}

/// b's way to a, which the test cuts; counts what b asked meanwhile, and
/// when.
#[derive(Clone, Default)]
struct Way {
    down: Arc<AtomicBool>,
    missed: Arc<AtomicUsize>,
    asked_at: Arc<std::sync::Mutex<Vec<Instant>>>,
}

/// a.example, b.example, and Bob's replica at b of their conversation on a,
/// which b couldn't reach until it waits at least 16 seconds before it asks
/// again.
async fn down_for_long() -> (Vec<TestServer>, Conversation, Client, u64, Way) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let all = servers_each(&[A, B], |n, _, c| {
        if n == 1 {
            let origin = format!("http://{at}").parse().unwrap();
            c.peer_origins.insert(Host::parse(A).unwrap(), origin);
        }
    })
    .await;
    let way = Way::default();
    let (
        Way {
            down,
            missed,
            asked_at,
        },
        to,
    ) = (way.clone(), all[0].addr);
    tokio::spawn(async move {
        while let Ok((mut inbound, _)) = listener.accept().await {
            if down.load(Ordering::SeqCst) {
                missed.fetch_add(1, Ordering::SeqCst);
                asked_at.lock().unwrap().push(Instant::now());
                continue;
            }
            let down = down.clone();
            tokio::spawn(async move {
                let mut outbound = TcpStream::connect(to).await.unwrap();
                let passed = tokio::io::copy_bidirectional(&mut inbound, &mut outbound);
                let until_cut = async {
                    while !down.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                };
                tokio::select! {
                    _ = passed => {}
                    () = until_cut => {}
                }
            });
        }
    });
    let chat = conversation(&all[0], pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(&all[1], &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    way.down.store(true, Ordering::SeqCst);
    // Asked after 2, 4 and 8 seconds, and not again for 16; one question
    // cut on its way failed too, uncounted, where it was under way.
    let began = Instant::now();
    loop {
        let asked = way.asked_at.lock().unwrap().clone();
        if asked
            .windows(2)
            .any(|w| w[1] - w[0] >= Duration::from_secs(7))
        {
            break;
        }
        let waited = began.elapsed();
        assert!(
            waited < Duration::from_secs(45),
            "not waiting 8 seconds after {waited:?}: {asked:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    (all, chat, at_b_bob, id, way)
}

/// Waits until `check` holds, for less than the wait that was left: 16 seconds.
async fn soon<F: std::future::Future<Output = bool>>(what: &str, mut check: impl FnMut() -> F) {
    let back = Instant::now();
    while !check().await {
        let waited = back.elapsed();
        assert!(
            waited < Duration::from_secs(14),
            "{what}: not within {waited:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Nobody can write from a move until it lands, so it lands at once,
/// however long its new hub would have waited for its old one.
#[tokio::test]
async fn a_move_lands_at_once_after_its_old_hub_was_down_for_long() {
    let (all, mut chat, _, id, way) = down_for_long().await;
    way.down.store(false, Ordering::SeqCst);
    let moved = Change::HubMove(pb::HubMove {
        space: id,
        to_domain: B.into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: chat.at_a_alice.entries().await.unwrap().len() as u64 - 1,
        reachability: vec![],
    });
    let moved = chat.at_a_alice.entry(&chat.alice.identity, moved).await;
    chat.at_a_alice.submit(moved).await.unwrap();
    soon("landing", || async {
        sqlx::query_scalar("SELECT landed FROM spaces WHERE id = $1")
            .bind(id as i64)
            .fetch_one(&all[1].pool)
            .await
            .unwrap()
    })
    .await;
}

/// What says that a replica's hub is back.
#[derive(Debug, Clone, Copy)]
enum Sign {
    /// The hub asks this server something.
    Request,
    /// A member's app asks for the copy.
    App,
    /// The hub asked another process here whether the copy is complete.
    OtherProcess,
}

/// Whatever says that its hub is back, a replica goes on soon after.
#[tokio::test]
async fn a_replica_goes_on_once_something_says_its_hub_is_back() {
    let signs = [Sign::Request, Sign::App, Sign::OtherProcess];
    futures_util::future::join_all(signs.map(goes_on_after)).await;
}

async fn goes_on_after(sign: Sign) {
    let (all, chat, mut at_b_bob, id, way) = down_for_long().await;
    way.down.store(false, Ordering::SeqCst);
    let (a, b) = (&all[0], &all[1]);
    store_message(a, chat.space, chat.channel, b"since").await;
    match sign {
        Sign::Request => {
            let path = "/v1/peer/heads?spaces=1";
            let to = Host::parse(B).unwrap();
            let wait = Duration::from_secs(10);
            let _ = peer::pull::<pb::PeerHeads>(&a.app, &to, path, wait, 4096).await;
        }
        Sign::App => {
            let kept = keep(&mut at_b_bob, A, chat.space, &chat.root).await;
            kept.unwrap();
        }
        Sign::OtherProcess => {
            sqlx::query("UPDATE spaces SET ready_at = now()")
                .execute(&b.pool)
                .await
                .unwrap();
        }
    }
    soon(&format!("{sign:?}"), || async {
        stored(b, id).await.len() == 1
    })
    .await;
}

/// Nobody's word that a hub is back has a server ask it more than every two
/// seconds while it isn't.
#[tokio::test]
async fn a_hub_that_stays_down_is_asked_no_more_often_for_all_that_is_said() {
    let (_all, chat, mut at_b_bob, _, way) = down_for_long().await;
    let before = way.missed.load(Ordering::SeqCst);
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(8) {
        let kept = keep(&mut at_b_bob, A, chat.space, &chat.root).await;
        kept.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let asked = way.missed.load(Ordering::SeqCst) - before;
    assert!((1..=5).contains(&asked), "asked {asked} times in 8 seconds");
}

/// A copy takes no hub's word that a message was deleted: it checks the
/// sender's secret against the tag it took the message with.
#[tokio::test]
async fn a_copy_deletes_what_the_senders_secret_shows_and_nothing_on_its_hubs_word() {
    use moose_core::deletion::tag;
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Direct).await;
    let wanted = store_message(a, chat.space, chat.channel, b"deleted").await;
    let kept = store_message(a, chat.space, chat.channel, b"kept").await;
    for (id, secret) in [(wanted, [1u8; 32]), (kept, [2; 32])] {
        sqlx::query("UPDATE messages SET delete_tag = $1 WHERE id = $2")
            .bind(tag(&secret).as_slice())
            .bind(id)
            .execute(&a.pool)
            .await
            .unwrap();
    }
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;

    // The hub claims both deleted, knowing the secret of one.
    let deletions = [wanted, kept].map(|id| pb::Deletion {
        id: id as u64,
        secret: vec![1; 32],
    });
    let deletion: i64 = sqlx::query_scalar(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control, deletes)
         VALUES ($1, $2, '\\x01', 1, 'deletion', 1700000000, false, $3) RETURNING id",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .bind(
        pb::Deletions {
            deletions: deletions.to_vec(),
        }
        .encode_to_vec(),
    )
    .fetch_one(&a.pool)
    .await
    .unwrap();
    until("the copy taking the deletion", || async {
        stored(b, id).await.iter().any(|(m, ..)| *m == deletion)
    })
    .await;
    let left: Vec<i64> = stored(b, id).await.iter().map(|(m, ..)| *m).collect();
    assert_eq!(left, [kept, deletion]);
}

/// A hub may hold what this server takes no more.
#[tokio::test]
async fn a_log_whose_deletions_name_no_message_deletes_nothing_in_a_copy() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    for text in [b"one", b"two"] {
        store_message(a, chat.space, chat.channel, text).await;
    }
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;

    let head = chat.at_a_alice.head().await;
    let (mut sequence, mut before) = (head.sequence, head.hash);
    for named in [0, 1 << 63, u64::MAX] {
        sequence += 1;
        let deletion = Change::DeleteMessage(pb::DeleteMessage {
            channel: chat.channel,
            message_id: named.to_be_bytes().to_vec(),
        });
        let previous = Some(before.try_into().unwrap());
        let entry = sign_entry(&chat.alice.identity, sequence, previous, now(), deletion);
        before = entry_hash(&entry).to_vec();
        sqlx::query(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($1, $2, $3, $4)",
        )
        .bind(chat.space as i64)
        .bind(sequence as i64)
        .bind(&before)
        .bind(entry.encode_to_vec())
        .execute(&a.pool)
        .await
        .unwrap();
    }
    let hub = a.app.spaces.get(chat.space).await.unwrap().unwrap();
    assert!(hub.catch_up().await.is_ok());
    until_stored_through(b, id, sequence).await;
    let left: Vec<Vec<u8>> = (stored(b, id).await.into_iter()).map(|(.., m)| m).collect();
    assert_eq!(left, [b"one", b"two"]);
}

/// A hub that answers again after a long outage and then fails once is
/// asked again after the short wait, not the one built up while it was
/// away.
#[tokio::test]
async fn a_hub_back_from_long_away_that_fails_once_is_asked_again_soon() {
    let (all, chat, _, id, way) = down_for_long().await;
    let (a, b) = (&all[0], &all[1]);
    way.down.store(false, Ordering::SeqCst);
    // b noted that the hub answered.
    until("the hub answering", || async {
        sqlx::query_scalar("SELECT hub_unreachable_since IS NULL FROM spaces WHERE id = $1")
            .bind(id as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    let missed = way.missed.load(Ordering::SeqCst);
    way.down.store(true, Ordering::SeqCst);
    until("a question failing", || async {
        way.missed.load(Ordering::SeqCst) > missed
    })
    .await;
    way.down.store(false, Ordering::SeqCst);
    store_message(a, chat.space, chat.channel, b"since").await;
    soon("the next question", || async {
        stored(b, id).await.len() == 1
    })
    .await;
}

/// The sequences of `space`'s log as `server` stored it.
async fn sequences(server: &TestServer, space: u64) -> Vec<i64> {
    sqlx::query_scalar("SELECT sequence FROM governance_log WHERE space = $1 ORDER BY sequence")
        .bind(space as i64)
        .fetch_all(&server.pool)
        .await
        .unwrap()
}

/// Waits until `server` stored `space`'s log through entry `head`.
async fn until_stored_through(server: &TestServer, space: u64, head: u64) {
    until("storing the hub's newest entry", || async {
        sequences(server, space).await.last() == Some(&(head as i64))
    })
    .await;
    assert_eq!(
        sequences(server, space).await,
        Vec::from_iter(0..=head as i64),
        "every entry before it is stored too"
    );
}

fn nickname(person: &Person, nickname: &str) -> Change {
    Change::SetNickname(pb::SetNickname {
        member: person.id().to_vec(),
        nickname: nickname.into(),
        ..Default::default()
    })
}

/// A log is read back in pages, at its hub and at a copy: one that ends with a
/// page, and one that goes on after it.
#[tokio::test]
async fn a_long_log_is_read_back_whole() {
    let mut all = servers(&[A, B]).await;
    let (mut b, mut a) = (all.pop().unwrap(), all.pop().unwrap());
    let mut chat = conversation(&a, pb::SpaceKind::Group).await;
    let mut bob = at_home(&b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    let mut entry = chat
        .at_a_alice
        .entry(&chat.alice.identity, nickname(&chat.alice, "Al"))
        .await;
    let mut from = chat.at_a_alice.head().await.sequence + 1;
    until_stored_through(&b, id, from - 1).await;
    for (messages, head) in [(1, 499), (2, 1_000)] {
        let mut more = Vec::new();
        for sequence in from..=head {
            let name = nickname(&chat.alice, &format!("Al {sequence}"));
            let next = sign_entry(
                &chat.alice.identity,
                sequence + 1,
                Some(entry_hash(&entry)),
                now(),
                name,
            );
            more.push((sequence, std::mem::replace(&mut entry, next)));
        }
        from = head + 1;
        let store = async |pool: &sqlx::PgPool, space: u64| {
            for (sequence, entry) in &more {
                sqlx::query(
                    "INSERT INTO governance_log (space, sequence, hash, entry)
                     VALUES ($1, $2, $3, $4)",
                )
                .bind(space as i64)
                .bind(*sequence as i64)
                .bind(entry_hash(entry).as_slice())
                .bind(entry.encode_to_vec())
                .execute(pool)
                .await
                .unwrap();
            }
            // The process before may have held the replica.
            sqlx::query("UPDATE spaces SET progress_at = NULL")
                .execute(pool)
                .await
                .unwrap();
        };
        // b is down until its hub is back, or it would pull what is stored here.
        let mut hub = None;
        b = b
            .restart_after(async |pool| {
                store(pool, id).await;
                let a = a
                    .restart_after(async |pool| store(pool, chat.space).await)
                    .await;
                a.app.spaces.get(chat.space).await.unwrap().unwrap();
                // b has all of it: what its hub lacks would show if it asked.
                sqlx::query(
                    "DELETE FROM governance_log
                     WHERE space = $1 AND sequence > 500 AND sequence < 1000",
                )
                .bind(chat.space as i64)
                .execute(&a.pool)
                .await
                .unwrap();
                hub = Some(a);
            })
            .await;
        a = hub.unwrap();
        let began = Instant::now();
        store_message(&a, chat.space, chat.channel, b"since").await;
        until("the message", || async {
            stored(&b, id).await.len() == messages
        })
        .await;
        println!("the message after {:?}", began.elapsed());
        let document = chat.alice.document_at("alice@a.example", 1);
        let (mut alice, _) = Client::login_with(&a, &chat.alice, document).await;
        alice.open_space(chat.space).await.unwrap();
        let document = chat.bob.document_at("bob@b.example", 1);
        let (mut bob, _) = Client::login_with(&b, &chat.bob, document).await;
        bob.open_space(id).await.unwrap();
        assert_eq!(alice.head().await.sequence, head);
        assert_eq!(bob.head().await.sequence, head);
    }
}

/// A process takes in more than a page of entries another one stored.
#[tokio::test]
async fn a_long_log_another_process_stored_is_taken_in_whole() {
    let all = servers(&[A]).await;
    let a = &all[0];
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let service = a.app.spaces.get(chat.space).await.unwrap().unwrap();
    let mut head = chat.at_a_alice.head().await;
    for _ in 0..1_201 {
        let next = sign_entry(
            &chat.alice.identity,
            head.sequence + 1,
            Some(head.hash.try_into().unwrap()),
            now(),
            nickname(&chat.alice, &format!("Al {}", head.sequence)),
        );
        head = pb::Head {
            sequence: head.sequence + 1,
            hash: entry_hash(&next).to_vec(),
            ..head
        };
        sqlx::query(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($1, $2, $3, $4)",
        )
        .bind(chat.space as i64)
        .bind(head.sequence as i64)
        .bind(head.hash.as_slice())
        .bind(next.encode_to_vec())
        .execute(&a.pool)
        .await
        .unwrap();
    }
    service.sync().await.unwrap();
    // Not asked of Alice's app: it reads nothing, and is closed for that.
    let taken = service.head().await.unwrap();
    assert_eq!(taken.sequence, head.sequence);
}

/// Whether its hub answers is stored as this process knows it, whatever
/// another that had the copy before writes late.
#[tokio::test]
async fn a_late_word_that_a_hub_is_gone_or_back_is_put_right() {
    let mut all = servers(&[A, B]).await;
    let chat = conversation(&all[0], pb::SpaceKind::Group).await;
    let mut bob = at_home(&all[1], &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    let pool = all[1].pool.clone();
    let gone = async || {
        sqlx::query_scalar::<_, bool>(
            "SELECT hub_unreachable_since IS NOT NULL FROM spaces WHERE id = $1",
        )
        .bind(id as i64)
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let write = async |sql: &'static str| {
        sqlx::query(sql).execute(&pool).await.unwrap();
    };
    // The first answer is in.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!gone().await);
    write("UPDATE spaces SET hub_unreachable_since = now()").await;
    until("the hub counting as there", || async { !gone().await }).await;
    stop(&mut all[0]);
    until("the hub counting as gone", || async { gone().await }).await;
    write("UPDATE spaces SET hub_unreachable_since = NULL").await;
    until("the hub counting as gone again", || async { gone().await }).await;
    // Nor does one write at all that no longer has the copy.
    let hub = Host::parse(A).unwrap();
    let other = [7; 16];
    moose_server::failover::note_reachable(&all[1].app, other, &hub, &[(id, None)], true).await;
    assert!(gone().await);
}

/// A write of the log that failed leaves the replica where it was: it takes
/// the same entries again, without a restart.
#[tokio::test]
async fn a_replica_catches_up_after_a_write_of_its_log_failed() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    // A sequence goes on when its transaction is rolled back: it counts the
    // writes that failed.
    for sql in [
        "CREATE SEQUENCE refused",
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN PERFORM nextval('refused'); RAISE EXCEPTION 'refused'; END $$",
        "CREATE TRIGGER refuse BEFORE INSERT ON governance_log
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(sql).execute(&b.pool).await.unwrap();
    }
    let change = nickname(&chat.alice, "one");
    let entry = chat.at_a_alice.entry(&chat.alice.identity, change).await;
    chat.at_a_alice.submit(entry).await.unwrap();
    until("a write of the replica's log failing", || async {
        sqlx::query_scalar("SELECT is_called FROM refused")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    sqlx::query("DROP TRIGGER refuse ON governance_log")
        .execute(&b.pool)
        .await
        .unwrap();
    let change = nickname(&chat.alice, "two");
    let entry = chat.at_a_alice.entry(&chat.alice.identity, change).await;
    let head = chat.at_a_alice.submit(entry).await.unwrap().sequence;
    until_stored_through(b, id, head).await;
}

/// A page of the log with an entry that doesn't follow on leaves the replica
/// where it was: once its hub gives the right one, none is missing.
#[tokio::test]
async fn a_page_refused_half_way_leaves_no_gap_in_a_replica() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    let head = chat.at_a_alice.head().await;
    let signed = |sequence, previous, name: &str| {
        let change = nickname(&chat.alice, name);
        sign_entry(
            &chat.alice.identity,
            sequence,
            Some(previous),
            now(),
            change,
        )
    };
    let one = signed(head.sequence + 1, head.hash.try_into().unwrap(), "one");
    let wrong = signed(head.sequence + 2, [9; 32], "wrong");
    let right = signed(head.sequence + 2, entry_hash(&one), "right");
    // Counts the entries b began to store: a sequence goes on when its
    // transaction is rolled back.
    for sql in [
        "CREATE SEQUENCE tried",
        "CREATE FUNCTION tried() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN PERFORM nextval('tried'); RETURN NEW; END $$",
        "CREATE TRIGGER tried BEFORE INSERT ON governance_log
         FOR EACH ROW EXECUTE FUNCTION tried()",
    ] {
        sqlx::query(sql).execute(&b.pool).await.unwrap();
    }
    let mut tx = a.pool.begin().await.unwrap();
    for (sequence, entry) in [(head.sequence + 1, &one), (head.sequence + 2, &wrong)] {
        sqlx::query(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($1, $2, $3, $4)",
        )
        .bind(chat.space as i64)
        .bind(sequence as i64)
        .bind(entry_hash(entry).as_slice())
        .bind(entry.encode_to_vec())
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    // Storing the page's first entry, b has read the wrong one after it.
    until("b reading the page", || async {
        sqlx::query_scalar("SELECT is_called FROM tried")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    sqlx::query(
        "UPDATE governance_log SET hash = $3, entry = $4 WHERE space = $1 AND sequence = $2",
    )
    .bind(chat.space as i64)
    .bind(head.sequence as i64 + 2)
    .bind(entry_hash(&right).as_slice())
    .bind(right.encode_to_vec())
    .execute(&a.pool)
    .await
    .unwrap();
    until_stored_through(b, id, head.sequence + 2).await;
}

/// A server starts with conversations whose stored logs miss an entry: the
/// copy of one hosted elsewhere is read from its hub again, and one hosted
/// here is answered as unavailable, with nothing of it deleted.
#[tokio::test]
async fn a_server_starts_with_logs_that_miss_an_entry() {
    let mut all = servers(&[A, B]).await;
    let b = all.pop().unwrap();
    let a = &all[0];
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    let mut bob = at_home(&b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    let head = chat.at_a_alice.head().await.sequence;
    let hosted = conversation(&b, pb::SpaceKind::Direct).await;
    for space in [id, hosted.space] {
        sqlx::query("DELETE FROM governance_log WHERE space = $1 AND sequence = 1")
            .bind(space as i64)
            .execute(&b.pool)
            .await
            .unwrap();
    }
    let left = sequences(&b, hosted.space).await;
    let b = b.restart_with(|_| {}).await;
    // The process before may have held the replica, for 90 seconds yet.
    sqlx::query("UPDATE spaces SET progress_at = NULL WHERE id = $1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    let document = chat.bob.document_at("bob@b.example", 1);
    let (mut bob, _) = Client::login_with(&b, &chat.bob, document).await;
    // The newest entry was there all along: wait for the one missing.
    until("reading the log again", || async {
        sequences(&b, id).await == Vec::from_iter(0..=head as i64)
    })
    .await;
    let started = Instant::now();
    while let Err(e) = bob.open_space(id).await {
        assert!(started.elapsed() < Duration::from_secs(30), "{e:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let document = hosted.alice.document_at("alice@a.example", 1);
    let (mut alice, _) = Client::login_with(&b, &hosted.alice, document).await;
    let refused = alice.open_space(hosted.space).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Unavailable, "{refused:?}");
    assert_eq!(sequences(&b, hosted.space).await, left);
}

/// A replica whose stored log is damaged before its member at home joined
/// is kept, with its messages, while its hub answers but can't give the log.
#[tokio::test]
async fn a_damaged_replica_is_kept_while_its_hub_gives_no_log() {
    let mut all = servers(&[A, B]).await;
    let b = all.pop().unwrap();
    let a = &all[0];
    let chat = conversation(a, pb::SpaceKind::Direct).await;
    store_message(a, chat.space, chat.channel, b"kept").await;
    let mut bob = at_home(&b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    sqlx::query("DELETE FROM governance_log WHERE space = $1 AND sequence = 1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    let left = sequences(&b, id).await;
    // Counts how often a reads the entry it can't give. Its connections are
    // replaced, since their prepared statements read the table renamed.
    let mut own = a.pool.acquire().await.unwrap().detach();
    for sql in [
        "CREATE SEQUENCE asked",
        "CREATE FUNCTION unreadable() RETURNS bytea LANGUAGE plpgsql STABLE
         AS $$ BEGIN PERFORM nextval('asked'); RETURN '\\x00'; END $$",
        "ALTER TABLE governance_log RENAME TO whole_log",
        "CREATE VIEW governance_log AS SELECT space, sequence, hash, appended_at,
             CASE sequence WHEN 1 THEN unreadable() ELSE entry END AS entry FROM whole_log",
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
         WHERE datname = current_database() AND pid <> pg_backend_pid()",
    ] {
        sqlx::query(sql).execute(&mut own).await.unwrap();
    }
    let b = b.restart_with(|_| {}).await;
    // The process before may have held the replica, for 90 seconds yet.
    sqlx::query("UPDATE spaces SET progress_at = NULL WHERE id = $1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    // Asked again, b has done with the first answer.
    until("the hub asked twice, or the replica deleted", || async {
        let asked: i64 = sqlx::query_scalar("SELECT last_value FROM asked")
            .fetch_one(&a.pool)
            .await
            .unwrap();
        asked >= 2 || sequences(&b, id).await.is_empty()
    })
    .await;
    assert_eq!(sequences(&b, id).await, left);
    assert_eq!(stored(&b, id).await.len(), 1);
}

/// A copy whose stored log is damaged while this server runs is still read by
/// its members, so no day of its hub's silence counts towards deleting it, nor
/// one that another process counted. Once nobody serves it, days count.
#[tokio::test]
async fn a_damaged_replica_still_served_is_kept_however_long_its_hub_is_silent() {
    let mut all = servers(&[A, B]).await;
    let b = all.pop().unwrap();
    let a = all.pop().unwrap();
    let chat = conversation(&a, pb::SpaceKind::Direct).await;
    let mut bob = at_home(&b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    drop(bob);
    let b = b
        .restart_with(|c| c.recount_every = Duration::from_secs(1))
        .await;
    let document = chat.bob.document_at("bob@b.example", 1);
    let (mut bob, _) = Client::login_with(&b, &chat.bob, document.clone()).await;
    bob.open_space(id).await.unwrap();
    a.stop().await;
    sqlx::query("DELETE FROM governance_log WHERE space = $1 AND sequence = 1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    // As if silent for 90 days by yesterday, and asked of again now.
    let silent = |pool: sqlx::PgPool| async move {
        sqlx::query(
            "UPDATE spaces SET progress_at = NULL, hub_unreachable_since = now() - interval '1 year',
                 hub_silent_days = 90, hub_silent_on = (now() AT TIME ZONE 'UTC')::date - 1,
                 hub_silent_from = now() - interval '1 year'",
        )
        .execute(&pool)
        .await
        .unwrap();
    };
    let days = |pool: sqlx::PgPool| async move {
        sqlx::query_scalar::<_, Option<i32>>("SELECT hub_silent_days FROM spaces WHERE id = $1")
            .bind(id as i64)
            .fetch_optional(&pool)
            .await
            .unwrap()
            .flatten()
    };
    silent(b.pool.clone()).await;
    // Several recounts, each of which reads the damaged log.
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_eq!(days(b.pool.clone()).await, Some(90));
    assert!(!sequences(&b, id).await.is_empty());
    let (mut again, _) = Client::login_with(&b, &chat.bob, document).await;
    again.open_space(id).await.unwrap();

    // Of days another process counted, this one's hourly look leaves none.
    b.app.spaces.sweep(true).await.unwrap();
    assert_eq!(days(b.pool.clone()).await, None);

    let b = b
        .restart_with(|c| c.recount_every = Duration::from_secs(1))
        .await;
    silent(b.pool.clone()).await;
    b.app.spaces.sweep(true).await.unwrap();
    until("the copy nobody serves deleted", || async {
        sequences(&b, id).await.is_empty()
    })
    .await;
}

/// A damaged copy, which only its hub could mend, is deleted once the hub
/// gave no answer on 90 days, said in the log before; not for days counted
/// before the hub last answered, nor while something else answers in its
/// place. A whole copy stays however long it takes.
#[tokio::test]
async fn a_damaged_replica_is_deleted_once_its_hub_was_silent_for_90_days() {
    let (log, _logged) = Log::kept();
    let mut all = servers(&[A, B]).await;
    let mut b = all.pop().unwrap();
    let a = all.pop().unwrap();
    let mut ids = Vec::new();
    for name in ["bob@b.example", "bobby@b.example"] {
        let chat = conversation(&a, pb::SpaceKind::Direct).await;
        let mut bob = at_home(&b, &chat.bob, name).await;
        ids.push(until_kept(&mut bob, A, chat.space, &chat.root).await);
        // Each conversation is by an Alice of its own.
        sqlx::query(
            "UPDATE home_accounts SET name = name || 's', user_handle = user_handle || 's'",
        )
        .execute(&a.pool)
        .await
        .unwrap();
    }
    let [damaged, whole] = ids[..] else { panic!() };
    a.stop().await;
    sqlx::query("DELETE FROM governance_log WHERE space = $1 AND sequence = 1")
        .bind(damaged as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    // As if the hub had been silent for `days` by yesterday; `counted` for
    // this silence or an earlier one.
    let silent_for = |pool: sqlx::PgPool, days: i32, counted: bool| async move {
        sqlx::query(
            "UPDATE spaces SET progress_at = NULL, hub_unreachable_since = now() - interval '1 year',
                 hub_silent_days = $1, hub_silent_on = (now() AT TIME ZONE 'UTC')::date - 1,
                 hub_silent_from = now() - CASE WHEN $2 THEN interval '1 year' ELSE interval '2 years' END",
        )
        .bind(days)
        .bind(counted)
        .execute(&pool)
        .await
        .unwrap();
    };
    let days = |pool: sqlx::PgPool| async move {
        sqlx::query_scalar::<_, Option<i32>>("SELECT hub_silent_days FROM spaces WHERE id = $1")
            .bind(damaged as i64)
            .fetch_optional(&pool)
            .await
            .unwrap()
            .flatten()
    };
    let again = |b: TestServer| b.restart_with(|c| c.recount_every = Duration::from_secs(1));

    // A page that isn't Moose's, as of a proxy whose server is down.
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", proxy.local_addr().unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    let page = {
        let asked = asked.clone();
        axum::Router::new().fallback(move || async move {
            asked.fetch_add(1, Ordering::Relaxed);
            (axum::http::StatusCode::BAD_GATEWAY, "no server")
        })
    };
    let proxy = tokio::spawn(async move { axum::serve(proxy, page).await.unwrap() });
    let silent = b.app.config.peer_origins.clone();
    silent_for(b.pool.clone(), 90, true).await;
    b = b
        .restart_with(|c| {
            c.recount_every = Duration::from_secs(1);
            let a = Host::parse(A).unwrap();
            c.peer_origins.insert(a, origin.parse().unwrap());
        })
        .await;
    silent_for(b.pool.clone(), 90, true).await;
    until("the page asked four times", || async {
        asked.load(Ordering::Relaxed) >= 4
    })
    .await;
    assert_eq!(days(b.pool.clone()).await, Some(90));
    proxy.abort();

    // Days of an earlier silence.
    b = b
        .restart_with(|c| {
            c.recount_every = Duration::from_secs(1);
            c.peer_origins = silent;
        })
        .await;
    silent_for(b.pool.clone(), 90, false).await;
    until("a first day", || async {
        days(b.pool.clone()).await == Some(1)
    })
    .await;

    b = again(b).await;
    silent_for(b.pool.clone(), 89, true).await;
    until("the last day", || async {
        days(b.pool.clone()).await == Some(90)
    })
    .await;
    let said = log.line("and its server doesn't answer").await;
    assert!(said.contains("days_left=1"), "{said}");
    assert!(said.contains("A backup of this server from before the damage"));
    assert!(!sequences(&b, damaged).await.is_empty());

    b = again(b).await;
    silent_for(b.pool.clone(), 90, true).await;
    until("the damaged copy deleted", || async {
        sequences(&b, damaged).await.is_empty()
    })
    .await;
    assert!(!sequences(&b, whole).await.is_empty());
    assert!(stored(&b, damaged).await.is_empty());
}

/// A conversation that moved to a home keeping a replica of it is opened
/// there with what the replica holds when its old server goes away for good
/// just after, and new messages come after those it holds.
#[tokio::test]
async fn a_replica_lands_where_its_conversation_moved_though_the_old_hub_is_gone() {
    let (mut all, cut) = servers_linking_with(&[A, B], &[(B, A)], |_, _, c| {
        c.move_wait = Duration::from_secs(3);
    })
    .await;
    let b = all.pop().unwrap();
    let a = &all[0];
    let mut chat = conversation(a, pb::SpaceKind::Direct).await;
    stored_traffic(a, chat.space, 100, 7).await;
    let mut bob = at_home(&b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut bob, A, chat.space, &chat.root).await;
    let head = chat.at_a_alice.head().await;
    let moved = sign_entry(
        &chat.alice.identity,
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now(),
        Change::HubMove(pb::HubMove {
            space: id,
            to_domain: B.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: head.sequence,
            reachability: vec![],
        }),
    );
    chat.at_a_alice.submit(moved).await.unwrap();
    let started = Instant::now();
    while sequences(&b, id).await.last() != Some(&(head.sequence as i64 + 1)) {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the replica didn't take the move within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cut.send_replace(true);
    // Nor is it written before it landed, by a process started meanwhile:
    // the one landing it stopped, and its lease holds until it lapses.
    drop(bob);
    let stopped = Arc::downgrade(&b.app);
    let b = b.restart_with(|_| {}).await;
    let ended = async {
        while stopped.strong_count() > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(3), ended).await;
    ended.expect("the landing ends with its process");
    let document = chat.bob.document_at("bob@b.example", 1);
    let (mut bob, _) = Client::login_with(&b, &chat.bob, document).await;
    bob.open_space(id).await.unwrap();
    let entry = bob.entry(&chat.bob.identity, invite(b"too soon")).await;
    let refused = bob.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoving, "{refused:?}");
    sqlx::query("UPDATE spaces SET progress_at = NULL WHERE id = $1 AND NOT landed")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    until("the replica landing", || async {
        sqlx::query_scalar("SELECT landed AND NOT replica FROM spaces WHERE id = $1")
            .bind(id as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    // The process may hear of the landing a moment after the database has it.
    loop {
        let entry = bob.entry(&chat.bob.identity, invite(b"at b")).await;
        match bob.submit(entry).await {
            Err(e) if code(&e) == ErrorCode::SpaceMoving => {
                assert!(started.elapsed() < Duration::from_secs(60), "{e:?}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            taken => {
                taken.unwrap();
                break;
            }
        }
    }
    // Past what the old hub may have given since, one place is kept.
    let mut here = stored(&b, id).await;
    let highest = here.pop().unwrap().0;
    assert_eq!(here, stored(a, chat.space).await);
    assert!(store_message(&b, id, chat.channel, b"new").await > highest);
}

/// A hub may be gone at any moment, and its copy goes on from what it has
/// then: a group at a step nobody can read would stand still for good.
#[tokio::test]
async fn a_copy_s_groups_are_at_the_last_step_it_holds_at_any_moment() {
    let to_a = Recorder::start().await;
    let (all, _cut) = servers_linking_with(&[A, B], &[], |i, _, c| {
        if i == 1 {
            to_a.between(c, A);
        }
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Direct).await;
    store_step(a, &chat, 0).await;
    store_step(a, &chat, 1).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    until("the steps to be copied", || async {
        steps(b, id).await == (2, 1)
    })
    .await;

    // Nobody writes: its hub is asked only whether anything is new.
    tokio::time::sleep(Duration::from_secs(2)).await;
    to_a.forget();
    tokio::time::sleep(Duration::from_secs(4)).await;
    let asked = to_a.paths();
    assert!(asked.iter().any(|p| p.ends_with("/heads")), "{asked:?}");
    let groups = |p: &&String| p.ends_with("/groups") || p.ends_with("/events");
    let more: Vec<_> = asked.iter().filter(groups).collect();
    assert!(more.is_empty(), "{more:?}");

    // The hub is gone once it named the next step.
    to_a.change(|path, body| match path.contains("/events") {
        true => vec![0xff; 8],
        false => body,
    });
    to_a.forget();
    store_step(a, &chat, 2).await;
    until("the step to be asked for", || async {
        to_a.paths().iter().any(|p| p.ends_with("/events"))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(steps(b, id).await, (2, 1));

    // Or a step is ordered once its groups were listed.
    let listed = Arc::new(AtomicUsize::new(0));
    let listing = listed.clone();
    to_a.change(move |path, body| {
        if !path.ends_with("/groups") {
            return body;
        }
        let mut groups = <pb::PeerGroups as moose_proto::Message>::decode(&body[..]).unwrap();
        groups.groups[0].epoch -= 1;
        listing.fetch_add(1, Ordering::Relaxed);
        moose_proto::Message::encode_to_vec(&groups)
    });
    until("the groups to be listed", || async {
        listed.load(Ordering::Relaxed) > 1
    })
    .await;
    assert_eq!(steps(b, id).await, (2, 1));
    to_a.change(|_, body| body);
    until("the last step to be copied", || async {
        steps(b, id).await == (3, 2)
    })
    .await;
}

/// a.example and b.example, b reaching a through `way`.
async fn through(way: &Recorder, configure: impl Fn(&mut Config)) -> Vec<TestServer> {
    servers_each(&[A, B], |i, _, c| {
        c.recount_every = Duration::from_secs(1);
        configure(c);
        if i == 1 {
            way.between(c, A);
        }
    })
    .await
}

/// The file [`stored_file`]'s messages carry, made `len` bytes that tell
/// where each came from.
async fn large_file(server: &TestServer, space: u64, len: usize) -> Vec<u8> {
    stored_file(server, space).await;
    let bytes: Vec<u8> = (0..len).map(|n| (n % 251) as u8).collect();
    std::fs::write(file_of(server), &bytes).unwrap();
    sqlx::query("UPDATE blobs SET size = $2 WHERE id = $1")
        .bind([7u8; 16].as_slice())
        .bind(len as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE media_usage SET bytes = bytes + $1 - 4")
        .bind(len as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    bytes
}

/// How many whole files `server` holds that a message carries.
async fn whole_files(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM blobs WHERE complete AND message IS NOT NULL")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// Has b keep Bob's copy of a conversation on a with a file of `len` bytes,
/// and answers the servers, the copy's id and the file.
async fn copying_a_file(
    way: &Recorder,
    len: usize,
    configure: impl Fn(&mut Config),
) -> (Vec<TestServer>, u64, Vec<u8>) {
    let all = through(way, configure).await;
    let chat = conversation(&all[0], pb::SpaceKind::Direct).await;
    let bytes = large_file(&all[0], chat.space, len).await;
    let mut at_b_bob = at_home(&all[1], &chat.bob, "bob@b.example").await;
    let id = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    (all, id, bytes)
}

/// Whether `range` asks for a file from past its start.
fn goes_on(range: &Option<String>) -> bool {
    let from = range.as_deref().and_then(|r| r.strip_prefix("bytes="));
    let from = from.and_then(|r| r.strip_suffix('-'));
    from.is_some_and(|from| from.parse::<u64>().is_ok_and(|from| from > 0))
}

/// Makes the first request for a file go as `meant`.
fn first_file(way: &Recorder, meant: Meant) {
    let mut meant = Some(meant);
    way.meddle(move |path| path.contains("/blobs/").then(|| meant.take()).flatten());
}

#[tokio::test]
async fn a_copy_cut_off_goes_on_where_it_stood() {
    let way = Recorder::start().await;
    first_file(&way, Meant::CutAfter(100_000));
    let (all, _, bytes) = copying_a_file(&way, 300_000, |_| {}).await;
    let b = &all[1];
    until("the file", || async { whole_files(b).await == 1 }).await;
    assert_eq!(std::fs::read(file_of(b)).unwrap(), bytes);
    let ranges = way.ranges("/blobs/");
    assert_eq!(ranges[0], None);
    assert!(ranges[1..].iter().any(goes_on), "{ranges:?}");
}

#[tokio::test]
async fn a_slow_hub_isnt_given_up_while_bytes_come() {
    let way = Recorder::start().await;
    // Three seconds in all, and never two without a byte.
    first_file(&way, Meant::Slowly(6, Duration::from_millis(500)));
    let (all, _, bytes) = copying_a_file(&way, 60_000, |c| {
        c.copy_file_idle = Duration::from_secs(2);
    })
    .await;
    let b = &all[1];
    until("the file", || async { whole_files(b).await == 1 }).await;
    assert_eq!(std::fs::read(file_of(b)).unwrap(), bytes);
    assert_eq!(way.ranges("/blobs/"), [None]);
}

#[tokio::test]
async fn a_silent_hub_is_given_up() {
    let way = Recorder::start().await;
    first_file(&way, Meant::Silent(20_000));
    let (all, _, bytes) = copying_a_file(&way, 60_000, |c| {
        c.copy_file_idle = Duration::from_secs(1);
    })
    .await;
    let b = &all[1];
    // Asked again, which the silent answer never ends by itself to allow.
    until("the file", || async { whole_files(b).await == 1 }).await;
    assert_eq!(std::fs::read(file_of(b)).unwrap(), bytes);
    let ranges = way.ranges("/blobs/");
    assert!(ranges[1..].iter().any(goes_on), "{ranges:?}");
}

/// A message carrying a file of `len` bytes, its id all `tag`, appears in
/// `channel` of `space` on `server`; the file's bytes.
async fn post_file(
    server: &TestServer,
    (space, channel): (u64, u64),
    tag: u8,
    len: usize,
) -> Vec<u8> {
    let bytes: Vec<u8> = (0..len).map(|n| (n % 251) as u8).collect();
    let name = format!("{tag:02x}").repeat(16);
    std::fs::write(server.app.config.media_dir.join(name), &bytes).unwrap();
    // At once, so that no follower reads the message without its file.
    let mut tx = server.pool.begin().await.unwrap();
    let message: i64 = sqlx::query_scalar(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES ($1, $2, '\\x01', 1, '\\x02', 1700000000, false) RETURNING id",
    )
    .bind(space as i64)
    .bind(channel as i64)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                            read_hash, complete, message, attached_at, created_at)
         VALUES ($1, $2, $3, '\\x01', $4, '\\x00', 0, $5, true, $6, 1700000001, 1700000000)",
    )
    .bind([tag; 16].as_slice())
    .bind(space as i64)
    .bind(channel as i64)
    .bind(len as i64)
    .bind([tag; 32].as_slice())
    .bind(message)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE media_usage SET bytes = bytes + $1")
        .bind(len as i64)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    bytes
}

/// Whether `server` holds the whole file whose id is all `tag`.
async fn holds(server: &TestServer, tag: u8) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM blobs WHERE id = $1 AND complete)")
        .bind([tag; 16].as_slice())
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// Bob's copies of conversations on a and c are charged to him, and a file of
/// one of them is fetched at a time: a's trickles, and c's doesn't wait for
/// the whole of it.
#[tokio::test]
async fn a_hub_that_trickles_gives_its_place_to_others() {
    let way = Recorder::start().await;
    let all = servers_each(&[A, B, C], |i, _, c| {
        c.recount_every = Duration::from_secs(1);
        c.copy_file_turn = Duration::from_secs(2);
        if i == 1 {
            way.between(c, A);
        }
    })
    .await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let on_a = conversation(a, pb::SpaceKind::Group).await;
    let mut on_c = conversation(c, pb::SpaceKind::Group).await;
    join_by_invite(
        c,
        &mut on_c.at_a_alice,
        &on_c.alice,
        &on_a.bob,
        "bob@b.example",
    )
    .await;
    let mut at_b_bob = at_home(b, &on_a.bob, "bob@b.example").await;
    until_kept(&mut at_b_bob, A, on_a.space, &on_a.root).await;
    until_kept(&mut at_b_bob, C, on_c.space, &on_c.root).await;

    let slow = Arc::new(AtomicBool::new(true));
    let still = slow.clone();
    // Five seconds for whatever is left, however little that is.
    way.meddle(move |path| {
        (path.contains("/blobs/") && still.load(Ordering::SeqCst))
            .then_some(Meant::Slowly(10, Duration::from_millis(500)))
    });
    let trickled = post_file(a, (on_a.space, on_a.channel), 7, 60_000).await;
    until("a's file asked for", || async {
        !way.ranges("/blobs/").is_empty()
    })
    .await;
    post_file(c, (on_c.space, on_c.channel), 9, 1_000).await;
    until("c's file", || holds(b, 9)).await;
    assert!(!holds(b, 7).await, "c's file waited for the whole of a's");

    slow.store(false, Ordering::SeqCst);
    until("a's file", || holds(b, 7)).await;
    assert_eq!(std::fs::read(file_of(b)).unwrap(), trickled);
    // Each turn went on from the one before.
    let ranges = way.ranges("/blobs/");
    assert!(ranges.len() >= 2, "{ranges:?}");
    assert!(ranges[1..].iter().all(goes_on), "{ranges:?}");
}

#[tokio::test]
async fn a_hub_that_sends_more_than_it_listed_leaves_no_file() {
    let way = Recorder::start().await;
    way.meddle(|path| path.contains("/blobs/").then_some(Meant::Endless));
    let (all, id, _) = copying_a_file(&way, 60_000, |_| {}).await;
    let b = &all[1];
    // A second request: the first was given up, though it never ended.
    until("the file asked for again", || async {
        way.ranges("/blobs/").len() >= 2
    })
    .await;
    assert_eq!(whole_files(b).await, 0);
    assert!(!file_of(b).exists());
    // Nothing of what came is gone on with.
    assert!(way.ranges("/blobs/").iter().all(Option::is_none));
    way.meddle(|path| path.contains("/blobs/").then_some(Meant::Fails));
    let part = b.app.media.copy_part(&[7; 16], id as i64);
    until("no part of it left", || async { !part.exists() }).await;
}

#[tokio::test]
async fn a_part_file_nobody_goes_on_with_is_swept() {
    let all = servers(&[A]).await;
    let media = &all[0].app.media;
    let copied = media.copy_part(&[7; 16], 3);
    let uploaded = all[0]
        .app
        .config
        .media_dir
        .join(format!("{}.part", "07".repeat(16)));
    for part in [&copied, &uploaded] {
        std::fs::write(part, b"half").unwrap();
    }
    media.sweep(now()).await.unwrap();
    assert!(copied.exists());
    media.sweep(now() + 25 * 3600).await.unwrap();
    assert!(!copied.exists());
    // An upload's goes with its row, not by its age.
    assert!(uploaded.exists());
}

/// A file of a release: what is sent, which no server can tell from a sealed
/// one, and its read secret.
struct Sent {
    blob: Vec<u8>,
    bytes: Vec<u8>,
    secret: [u8; 32],
}

/// Uploads `bytes` into `set`, as its list of files where `list` says so.
async fn upload(
    server: &TestServer,
    client: &mut Client,
    channel: u64,
    set: &[u8],
    (bytes, list): (Vec<u8>, bool),
) -> Sent {
    let secret: [u8; 32] = moose_server::random_bytes();
    let create = pb::CreateUpload {
        channel,
        size: bytes.len() as u64,
        read_hash: Sha256::digest(secret).to_vec(),
        set: set.to_vec(),
        list,
        ..Default::default()
    };
    let ready = match client.request(Request::CreateUpload(create)).await.unwrap() {
        Reply::UploadReady(ready) => ready,
        other => panic!("unexpected reply {other:?}"),
    };
    let put = reqwest::Client::new()
        .put(media_url(server, &ready.blob))
        .bearer_auth(&ready.token)
        .body(bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(put.status(), 204);
    Sent {
        blob: ready.blob,
        bytes,
        secret,
    }
}

fn media_url(server: &TestServer, blob: &[u8]) -> String {
    let id: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    format!("http://{}/v1/media/{id}", server.addr)
}

/// Reads `file` at `server` as a member does.
async fn read(server: &TestServer, file: &Sent) -> (u16, Vec<u8>) {
    use base64::Engine as _;
    let secret = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(file.secret);
    let answer = reqwest::Client::new()
        .get(media_url(server, &file.blob))
        .header("moose-pass", read_pass(server).await)
        .bearer_auth(secret)
        .send()
        .await
        .unwrap();
    let status = answer.status().as_u16();
    (status, answer.bytes().await.unwrap().to_vec())
}

/// a's community with a library, and b its network peer, which keeps a copy
/// once [`Shelf::kept_at_b`] names it.
struct Shelf {
    all: Vec<TestServer>,
    owner: Person,
    client: Client,
    channel: u64,
    epoch: u64,
}

async fn shelf(way: &Recorder, configure: impl Fn(&mut Config)) -> Shelf {
    let all = servers_each(&[A, B], |i, started, c| {
        per_channel(c);
        c.network_every = Duration::from_millis(500);
        c.recount_every = Duration::from_secs(1);
        configure(c);
        c.network = Some(if i == 0 {
            NetworkConfig::Keep([Host::parse(B).unwrap()].into())
        } else {
            way.between(c, A);
            NetworkConfig::Join(Invite {
                id: started[0].app.server.public(),
                keeper: Host::parse(A).unwrap(),
            })
        });
    })
    .await;
    until_networks_held(&all).await;
    let owner = Person::new();
    let (mut client, _) = Client::login(&all[0], &owner).await;
    client
        .submit_with_token(found(&owner), all[0].claim_token.as_ref().unwrap())
        .await
        .unwrap();
    let (channel, epoch) = library(&owner, &mut client).await;
    Shelf {
        all,
        owner,
        client,
        channel,
        epoch,
    }
}

impl Shelf {
    /// Publishes, in the item `thread`, a set of `files`, each saying whether
    /// it is the list of them; adding to version `adds_to` if that isn't 0.
    async fn publish(
        &mut self,
        thread: u64,
        adds_to: u64,
        files: Vec<(Vec<u8>, bool)>,
    ) -> (u64, Vec<Sent>) {
        let set = open_set(&mut self.client, self.channel, thread, adds_to)
            .await
            .unwrap()
            .set;
        let mut sent = Vec::new();
        for file in files {
            let (server, channel) = (&self.all[0], self.channel);
            sent.push(upload(server, &mut self.client, channel, &set, file).await);
        }
        let publishing = publishing(self.channel, self.epoch, thread, &set);
        let message = send(&mut self.client, publishing).await.unwrap();
        (message, sent)
    }

    /// A version of a new item, of `files` files of 64 bytes: its item, its
    /// message and the files.
    async fn version(&mut self, files: u8) -> (u64, u64, Vec<Sent>) {
        let root = item(&mut self.client, self.channel, self.epoch).await;
        let files = (0..files).map(|n| (vec![n; 64], false)).collect();
        let (message, sent) = self.publish(root, 0, files).await;
        (root, message, sent)
    }

    /// Makes release message `message` of a one of `files` files, as if
    /// they had been uploaded with its first.
    async fn grow(&self, message: u64, files: usize) {
        let a = &self.all[0];
        let added: Vec<Vec<u8>> = sqlx::query_scalar(
            "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                                read_hash, complete, message, attached_at, created_at, release)
             SELECT decode(md5(n::text), 'hex'), space, channel, uploader, size, token_hash,
                    token_expires, read_hash, complete, message, attached_at, created_at, release
             FROM (SELECT * FROM blobs WHERE message = $1 LIMIT 1) first, generate_series(2, $2) n
             RETURNING id",
        )
        .bind(message as i64)
        .bind(files as i32)
        .fetch_all(&a.pool)
        .await
        .unwrap();
        for id in &added {
            let name: String = id.iter().map(|b| format!("{b:02x}")).collect();
            std::fs::write(a.app.config.media_dir.join(name), [0; 64]).unwrap();
        }
        sqlx::query("UPDATE media_usage SET bytes = bytes + $1")
            .bind(64 * added.len() as i64)
            .execute(&a.pool)
            .await
            .unwrap();
    }

    /// Names b to keep a copy.
    async fn name_b(&mut self) {
        let copies = Change::ReplicaSet(pb::ReplicaSet {
            add: vec![B.into()],
            remove: vec![],
            homes: pb::ReplicaHomes::Off as i32,
        });
        change(&mut self.client, &self.owner.identity, copies).await;
    }

    /// Names b, and waits until its copy is complete with `files` whole
    /// files; the copy's id there.
    async fn kept_at_b(&mut self, files: i64) -> u64 {
        self.name_b().await;
        let b = &self.all[1];
        until("b's copy", || async { complete_copy(b).await.is_some() }).await;
        until("its files", || async { whole_files(b).await == files }).await;
        complete_copy(b).await.unwrap()
    }
}

/// The id of `server`'s complete copy of a conversation of a's.
async fn complete_copy(server: &TestServer) -> Option<u64> {
    let id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM spaces WHERE moved_from = $1 AND copied_at IS NOT NULL")
            .bind(A)
            .fetch_optional(&server.pool)
            .await
            .unwrap();
    id.map(|id| id as u64)
}

/// The messages of `space` that publish a release, and how many files of
/// theirs the copy still has to list.
async fn released(server: &TestServer, space: u64) -> Vec<(i64, Vec<u8>, Option<i32>)> {
    sqlx::query_as(
        "SELECT id, release, unlisted FROM messages
         WHERE space = $1 AND release IS NOT NULL ORDER BY id",
    )
    .bind(space as i64)
    .fetch_all(&server.pool)
    .await
    .unwrap()
}

/// The releases of the files of `space`, and which are lists.
async fn released_files(server: &TestServer, space: u64) -> Vec<(i64, Option<Vec<u8>>, bool)> {
    sqlx::query_as(
        "SELECT message, release, is_list FROM blobs
         WHERE space = $1 AND message IS NOT NULL ORDER BY message, is_list, size",
    )
    .bind(space as i64)
    .fetch_all(&server.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_copied_library_file_is_served_to_members() {
    let way = Recorder::start().await;
    // Larger than a chat takes here.
    let mut shelf = shelf(&way, |c| c.max_file_mb = 1).await;
    let root = item(&mut shelf.client, shelf.channel, shelf.epoch).await;
    let bytes: Vec<u8> = (0..3_000_000u32).map(|n| (n % 251) as u8).collect();
    let (_, sent) = shelf.publish(root, 0, vec![(bytes, false)]).await;
    shelf.kept_at_b(1).await;
    let (status, read) = read(&shelf.all[1], &sent[0]).await;
    assert_eq!(status, 200);
    assert!(read == sent[0].bytes, "{} bytes read", read.len());
}

#[tokio::test]
async fn a_release_of_120_files_is_copied_whole() {
    let way = Recorder::start().await;
    let mut shelf = shelf(&way, |c| c.max_release_files = 200).await;
    let (_, version, sent) = shelf.version(1).await;
    shelf.grow(version, 120).await;
    // The way to a goes for a while once its list of files was read.
    let mut asked = 0;
    way.meddle(move |path| {
        if !path.contains("/blobs/") {
            return None;
        }
        asked += 1;
        (10..=14).contains(&asked).then_some(Meant::Fails)
    });
    let copy = shelf.kept_at_b(120).await;
    let (a, b) = (&shelf.all[0], &shelf.all[1]);
    assert_eq!(released(b, copy).await, released(a, 0).await);
    assert_eq!(released_files(b, copy).await, released_files(a, 0).await);
    assert_eq!(read(b, &sent[0]).await.0, 200);
}

#[tokio::test]
async fn a_release_longer_than_a_page_is_listed_again_after_a_cut() {
    let way = Recorder::start().await;
    let mut shelf = shelf(&way, |c| c.max_release_files = 1000).await;
    let (_, version, _) = shelf.version(1).await;
    shelf.grow(version, 620).await;
    let mut cut = false;
    way.meddle(move |path| {
        let second = path.contains("/releases/") && path.contains("after=");
        (second && !std::mem::replace(&mut cut, true)).then_some(Meant::Fails)
    });
    let copy = shelf.kept_at_b(620).await;
    let b = &shelf.all[1];
    assert_eq!(released(b, copy).await[0].2, None);
    let second = way
        .paths()
        .iter()
        .filter(|p| p.contains("/releases/"))
        .count();
    assert!(second >= 4, "{second}");
}

#[tokio::test]
async fn a_hub_that_lists_more_files_than_it_said_is_refused() {
    let way = Recorder::start().await;
    way.change(|path, body| {
        if !path.contains("/messages?") {
            return body;
        }
        let Ok(mut page) = pb::PeerMessages::decode(body.as_slice()) else {
            return body;
        };
        for m in &mut page.messages {
            m.files = m.files.min(1);
        }
        page.encode_to_vec()
    });
    let mut shelf = shelf(&way, |_| {}).await;
    shelf.kept_at_b(0).await;
    shelf.version(2).await;
    // Asked again: the first answer was read to its end, and not taken.
    let lists = || {
        way.paths()
            .iter()
            .filter(|p| p.contains("/releases/"))
            .count()
    };
    until("the list asked for again", || async { lists() >= 2 }).await;
    let b = &shelf.all[1];
    let noted: i64 = sqlx::query_scalar("SELECT count(*) FROM blobs")
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert_eq!(noted, 0);
}

#[tokio::test]
async fn a_copy_that_took_over_still_counts_and_deletes_a_release_as_one() {
    let way = Recorder::start().await;
    let mut shelf = shelf(&way, |_| {}).await;
    let (root, version, _) = shelf.version(2).await;
    let list = vec![(vec![9; 32], true), (vec![8; 64], false)];
    let (addition, _) = shelf.publish(root, version, list).await;
    let copy = shelf.kept_at_b(4).await;
    let head = shelf.client.head().await.sequence;
    let hub_move = Change::HubMove(pb::HubMove {
        space: copy,
        to_domain: B.into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: head,
        reachability: vec![],
    });
    change(&mut shelf.client, &shelf.owner.identity, hub_move).await;
    let (a, b) = (&shelf.all[0], &shelf.all[1]);
    until("the copy landing as the hub", || async {
        sqlx::query_scalar::<_, bool>("SELECT landed AND NOT replica FROM spaces WHERE id = $1")
            .bind(copy as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    assert_eq!(released(b, copy).await, released(a, 0).await);
    assert_eq!(released_files(b, copy).await, released_files(a, 0).await);

    let (mut at_b, _) = Client::login(b, &shelf.owner).await;
    at_b.open_space(copy).await.unwrap();
    let opened = open_set(&mut at_b, shelf.channel, root, version)
        .await
        .unwrap();
    // Three files, and the list, which isn't counted.
    assert_eq!(opened.room, 100 - 3);
    let delete = Change::DeleteMessage(pb::DeleteMessage {
        channel: shelf.channel,
        message_id: version.to_be_bytes().to_vec(),
    });
    change(&mut at_b, &shelf.owner.identity, delete).await;
    // The newest of a space keeps its emptied row.
    let left: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM messages WHERE space = $1 AND deleted_hash IS NULL AND id = ANY($2)",
    )
    .bind(copy as i64)
    .bind([version as i64, addition as i64])
    .fetch_all(&b.pool)
    .await
    .unwrap();
    assert!(left.is_empty(), "{left:?}");
    b.app.media.sweep(now()).await.unwrap();
    let (files, bytes): (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM blobs), (SELECT bytes FROM media_usage)")
            .fetch_one(&b.pool)
            .await
            .unwrap();
    assert_eq!((files, bytes), (0, 0));
}
