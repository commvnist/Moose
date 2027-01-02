//! Moving a conversation to a member's home server: copied server to
//! server as stored, served there once a member's signed move lands, and
//! written no more at the old hub; against real servers on real
//! PostgreSQL (MOOSE_TEST_DATABASE_URL).

mod common;

use std::time::{Duration, Instant};

use common::kept::{
    Recorder, at_home, bring, heard_long_ago, knows, mark_restored, servers_linking_with,
    stored_file, until_kept,
};
use common::*;
use moose_core::address::Host;
use moose_server::doors::Give;
use moose_server::media::{CopiedFile, Noted};
use moose_server::operator;
use moose_server::peer::{self, PullError};

const A: &str = "a.example";
const B: &str = "b.example";
const C: &str = "c.example";

/// A direct conversation on `a`, started by Alice (homed at a.example)
/// with Bob (homed at b.example), each connected to `a` with it open.
struct Conversation {
    space: u64,
    root: Vec<u8>,
    alice: Person,
    bob: Person,
    at_a_alice: Client,
    at_a_bob: Client,
}

async fn conversation(a: &TestServer) -> Conversation {
    conversation_with(a, Person::new()).await
}

/// As [`conversation`], with `bob` as Bob, hosted on `a` whatever its
/// domain.
async fn conversation_with(a: &TestServer, bob: Person) -> Conversation {
    let alice = Person::new();
    let (mut at_a_alice, _) =
        Client::login_with(a, &alice, alice.document_at("alice@a.example", 1)).await;
    make_home_account(a, &alice, "alice").await;
    let space = at_a_alice
        .create_space(pb::SpaceKind::Direct)
        .await
        .unwrap();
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
            kind: pb::SpaceKind::Direct.into(),
        }),
    );
    let root = entry_hash(&found).to_vec();
    at_a_alice.submit(found).await.unwrap();
    let entry = at_a_alice
        .entry(&alice.identity, invite_for(b"for-bob", &bob))
        .await;
    at_a_alice.submit(entry).await.unwrap();
    let (mut at_a_bob, _) = Client::login_with(a, &bob, bob.document_at("bob@b.example", 1)).await;
    at_a_bob.open_space(space).await.unwrap();
    let joined = Change::Join(pb::Join {
        invite_code: b"for-bob".to_vec(),
        identity_document: Some(bob.document_at("bob@b.example", 1)),
        ..Default::default()
    });
    let entry = at_a_bob.entry(&bob.identity, joined).await;
    at_a_bob.submit(entry).await.unwrap();
    Conversation {
        space,
        root,
        alice,
        bob,
        at_a_alice,
        at_a_bob,
    }
}

/// Bob signed in at `b`, his home, where he has an account.
async fn bob_at_home(b: &TestServer, chat: &Conversation) -> Client {
    let (client, _) =
        Client::login_with(b, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    make_home_account(b, &chat.bob, "bob").await;
    client
}

/// `MoveSpace` on space 0 of `client`'s server.
async fn ask_move(
    client: &mut Client,
    from: &str,
    space: u64,
    root: &[u8],
) -> Result<pb::MoveState, pb::Error> {
    ask_move_granted(client, from, space, root, None).await
}

/// As [`ask_move`], carrying `grant`.
async fn ask_move_granted(
    client: &mut Client,
    from: &str,
    space: u64,
    root: &[u8],
    grant: Option<Signed>,
) -> Result<pb::MoveState, pb::Error> {
    client.space = 0;
    let request = Request::MoveSpace(pb::MoveSpace {
        from: from.into(),
        space,
        root_hash: root.to_vec(),
        grant,
    });
    client.request(request).await.map(|r| match r {
        Reply::MoveState(s) => s,
        other => panic!("unexpected reply {other:?}"),
    })
}

/// Asks until the copy is complete; its id at the new server.
async fn until_ready(client: &mut Client, from: &str, space: u64, root: &[u8]) -> u64 {
    let started = Instant::now();
    loop {
        let state = ask_move(client, from, space, root).await.unwrap();
        if state.state == pb::move_state::State::Ready as i32 {
            return state.space;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copy wasn't ready within 30 seconds: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Waits until copy `id` landed at `b`, without opening it, which resumes a
/// copy too.
async fn landed(b: &TestServer, id: u64) {
    let started = Instant::now();
    while !sqlx::query_scalar::<_, bool>("SELECT landed FROM spaces WHERE id = $1")
        .bind(id as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap()
    {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copy didn't land within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Opens `space` on `client`'s server once its move landed there.
async fn open_once_landed(client: &mut Client, space: u64) -> pb::Ready {
    let started = Instant::now();
    loop {
        match client.open_space(space).await {
            Ok(ready) => return ready,
            Err(e) if code(&e) == ErrorCode::SpaceMoving => {}
            Err(e) => panic!("opening the moved conversation failed: {e:?}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the move didn't land within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn hub_move(to: &str, space: u64) -> Change {
    Change::HubMove(pb::HubMove {
        space,
        to_domain: to.into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: 0,
        reachability: vec![],
    })
}

/// A move signed by `author` on the head `client` reads.
async fn move_entry(client: &mut Client, author: &SigningKey, to: &str, space: u64) -> Signed {
    let head = client.head().await;
    let Change::HubMove(mut m) = hub_move(to, space) else {
        unreachable!()
    };
    m.base_sequence = head.sequence;
    sign_entry(
        author,
        head.sequence + 1,
        Some(head.hash.try_into().unwrap()),
        now(),
        Change::HubMove(m),
    )
}

type MessageRow = (i64, i64, Vec<u8>, i64, Vec<u8>, i64, bool, Option<Vec<u8>>);

async fn messages(server: &TestServer, space: u64) -> Vec<MessageRow> {
    sqlx::query_as(
        "SELECT id, channel, sender_device, epoch, envelope, server_time, control, send_id
         FROM messages WHERE space = $1 ORDER BY id",
    )
    .bind(space as i64)
    .fetch_all(&server.pool)
    .await
    .unwrap()
}

/// What a copy of `space`'s messages at `server` holds: all of them, but
/// not who sent those whose sender nothing needs, here the control message.
async fn copied(server: &TestServer, space: u64) -> Vec<MessageRow> {
    let mut rows = messages(server, space).await;
    for row in rows.iter_mut().filter(|row| row.6) {
        row.2.clear();
    }
    rows
}

type CommitRow = (i64, i64, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, i64);

async fn commits(server: &TestServer, space: u64) -> Vec<CommitRow> {
    sqlx::query_as(
        "SELECT channel, epoch, commit, welcome, tree, head_sequence
         FROM group_commits WHERE space = $1 ORDER BY channel, epoch",
    )
    .bind(space as i64)
    .fetch_all(&server.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_conversation_moves_to_a_members_home_with_its_history_and_members() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a).await;
    stored_traffic(a, chat.space, 100, 7).await;

    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;

    // The old hub takes no move to a server without a complete copy.
    let early = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id + 1).await;
    let refused = chat.at_a_bob.submit(early).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoving);

    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    chat.at_a_bob.submit(moved).await.unwrap();

    // The old hub is written no more, in the log or beside it.
    let entry = chat
        .at_a_alice
        .entry(&chat.alice.identity, invite(b"late"))
        .await;
    let refused = chat.at_a_alice.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved);
    let refused = chat
        .at_a_alice
        .request(Request::PublishKeyPackages(
            pb::PublishKeyPackages::default(),
        ))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved);

    // The new hub serves it once the move lands, with the log, members,
    // groups, commits, messages and files as the old hub stored them.
    let ready = open_once_landed(&mut at_b_bob, id).await;
    assert!(ready.member);
    let old_log = chat.at_a_alice.entries().await.unwrap();
    assert_eq!(at_b_bob.entries().await.unwrap(), old_log);
    assert_eq!(messages(b, id).await, copied(a, chat.space).await);
    assert_eq!(messages(b, id).await.len(), 3);
    assert_eq!(commits(b, id).await, commits(a, chat.space).await);
    let file: Vec<u8> =
        sqlx::query_scalar("SELECT id FROM blobs WHERE space = $1 AND message = 100")
            .bind(id as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap();
    let hex: String = file.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        std::fs::read(b.app.config.media_dir.join(hex)).unwrap(),
        [7, 1, 2, 3]
    );
    let next: i64 = sqlx::query_scalar("SELECT nextval('messages_id_seq')")
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert!(next > 102, "new messages come after the moved ones: {next}");

    // The next change goes through the new hub, to its members there.
    let (mut at_b_alice, _) =
        Client::login_with(b, &chat.alice, chat.alice.document_at("alice@a.example", 1)).await;
    assert!(open_once_landed(&mut at_b_alice, id).await.member);
    let entry = at_b_alice
        .entry(&chat.alice.identity, invite(b"next"))
        .await;
    let accepted = at_b_alice.submit(entry).await.unwrap();
    assert_eq!(accepted.sequence, old_log.len() as u64);
    let seen = at_b_bob
        .event_where(|e| match e {
            pb::event::Event::EntryAppended(s) => Some(s),
            _ => None,
        })
        .await;
    assert_eq!(entry_hash(&seen).to_vec(), accepted.hash);
    // Asked again, the copy says it moved.
    let state = ask_move(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap();
    assert_eq!(state.state, pb::move_state::State::Moved as i32);
}

#[tokio::test]
async fn a_moved_conversation_keeps_its_headlines() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a).await;
    stored_traffic(a, chat.space, 100, 7).await;
    // A conversation takes no thread from its members, but a copy is made of
    // what is stored.
    sqlx::query("UPDATE messages SET thread = 100, headline = true WHERE space = $1 AND id = 102")
        .bind(chat.space as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    chat.at_a_bob.submit(moved).await.unwrap();
    open_once_landed(&mut at_b_bob, id).await;
    let kept: Vec<(i64, i64, bool)> =
        sqlx::query_as("SELECT id, thread, headline FROM messages WHERE space = $1 ORDER BY id")
            .bind(id as i64)
            .fetch_all(&b.pool)
            .await
            .unwrap();
    assert_eq!(kept, [(100, 0, false), (101, 0, false), (102, 100, true)]);
}

/// A move marks its copy landed before the process serves it: a member
/// opening it in between finds it, never "not found".
#[tokio::test]
async fn a_copy_marked_landed_opens_before_its_process_serves_it() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    sqlx::query("UPDATE spaces SET landed = true WHERE id = $1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    at_b_bob.open_space(id).await.unwrap();
}

/// Moved away and back again: the server it left keeps the copy that moved
/// away for its log, and takes the conversation again beside it, files
/// included, which then belong to the copy that is served.
#[tokio::test]
async fn a_conversation_moves_back_to_the_server_it_left() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a).await;
    stored_traffic(a, chat.space, 100, 7).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    chat.at_a_bob.submit(moved).await.unwrap();
    open_once_landed(&mut at_b_bob, id).await;

    // Alice takes it back to her home, which it may move to only a week
    // after it moved.
    let (mut at_a_alice, _) =
        Client::login_with(a, &chat.alice, chat.alice.document_at("alice@a.example", 1)).await;
    let back = until_ready(&mut at_a_alice, B, id, &chat.root).await;
    let moved = move_entry(&mut at_b_bob, &chat.bob.identity, A, back).await;
    let refused = at_b_bob.submit(moved).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    assert!(
        refused.message.contains("It can move again in 7 days."),
        "{refused:?}"
    );
    sqlx::query(
        "UPDATE governance_log SET appended_at = appended_at - interval '7 days' WHERE space = $1",
    )
    .bind(id as i64)
    .execute(&b.pool)
    .await
    .unwrap();
    let moved = move_entry(&mut at_b_bob, &chat.bob.identity, A, back).await;
    at_b_bob.submit(moved).await.unwrap();
    assert!(open_once_landed(&mut at_a_alice, back).await.member);
    let log = at_b_bob.entries().await.unwrap();
    assert_eq!(at_a_alice.entries().await.unwrap(), log);
    assert_eq!(messages(a, back).await, messages(b, id).await);
    let files: Vec<i64> = sqlx::query_scalar("SELECT space FROM blobs WHERE NOT doomed")
        .fetch_all(&a.pool)
        .await
        .unwrap();
    assert_eq!(files, [back as i64]);

    let entry = at_a_alice
        .entry(&chat.alice.identity, invite(b"back"))
        .await;
    let accepted = at_a_alice.submit(entry).await.unwrap();
    assert_eq!(accepted.sequence, log.len() as u64);
}

/// `a` as a backup from before entry `from` of `space`'s log has it, put back
/// as `moose restore` does.
async fn put_back(a: TestServer, space: u64, from: u64) -> TestServer {
    sqlx::query("DELETE FROM governance_log WHERE space = $1 AND sequence >= $2")
        .bind(space as i64)
        .bind(from as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    mark_restored(&a.pool).await;
    a.restart_with(|_| {}).await
}

async fn log_head(server: &TestServer, space: u64) -> i64 {
    sqlx::query_scalar("SELECT max(sequence) FROM governance_log WHERE space = $1")
        .bind(space as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// Has `server` tell the servers that conversations left now, and waits until
/// each was asked and answered twice since, so once wholly after this call.
async fn told_twice(server: &TestServer) {
    sqlx::query("UPDATE failover_notices SET tries = 0")
        .execute(&server.pool)
        .await
        .unwrap();
    let started = Instant::now();
    loop {
        sqlx::query("UPDATE failover_notices SET next_at = now() WHERE next_at > now()")
            .execute(&server.pool)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let least: Option<i32> = sqlx::query_scalar("SELECT min(tries) FROM failover_notices")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        if least.expect("a notice is held") >= 2 {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "nobody is told"
        );
    }
}

/// The answer of `to` to `b`, naming `entry` as the move of `space` there.
async fn tell_of(b: &TestServer, to: &str, space: u64, entry: Signed) -> u16 {
    let m = match moose_core::community::open_entry(&entry).unwrap().0.change {
        Some(Change::HubMove(m)) => m,
        other => panic!("{other:?}"),
    };
    let notice = pb::PeerFailover {
        entries: vec![],
        from_domain: to.into(),
        from_space: space,
        space: m.space,
        entry: Some(entry),
        messages_through: 0,
        superseded: None,
    };
    let (to, path) = (Host::parse(to).unwrap(), "/v1/peer/failover");
    let body = notice.encode_to_vec();
    let signature = peer::sign(&b.app, &to, "POST", path, &body, now());
    let give = (&*signature, Give::Nothing);
    let wait = Duration::from_secs(10);
    let sent = b.app.peers.post(&to, path, give, body, wait, 1 << 20).await;
    sent.unwrap().0.as_u16()
}

/// Whoever's app hadn't followed the move goes on there alone otherwise.
#[tokio::test]
async fn a_server_put_back_to_before_a_move_lets_the_conversation_go_again() {
    let mut all = servers(&[A, B]).await;
    let b = all.pop().unwrap();
    let a = all.pop().unwrap();
    let mut chat = conversation(&a).await;
    let mut at_b_bob = bob_at_home(&b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    let at = chat.at_a_bob.submit(moved).await.unwrap().sequence;
    open_once_landed(&mut at_b_bob, id).await;
    // It answers that it knows, which a restore undoes later.
    told_twice(&b).await;

    drop((chat.at_a_alice, chat.at_a_bob));
    let a = put_back(a, chat.space, at).await;
    let (mut alice, _) = Client::login_with(
        &a,
        &chat.alice,
        chat.alice.document_at("alice@a.example", 1),
    )
    .await;
    assert!(alice.open_space(chat.space).await.unwrap().member);
    // Not before it knows whether Bob was removed since the backup.
    told_twice(&b).await;
    assert_eq!(log_head(&a, chat.space).await, at as i64 - 1);
    knows(&mut alice, at - 1).await;
    told_twice(&b).await;
    assert_eq!(log_head(&a, chat.space).await, at as i64 - 1);
    heard_long_ago(&a.pool, chat.space).await;
    told_twice(&b).await;
    assert_eq!(log_head(&a, chat.space).await, at as i64);
    let entry = alice.entry(&chat.alice.identity, invite(b"late")).await;
    let refused = alice.submit(entry).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::SpaceMoved, "{refused:?}");
    assert_eq!(refused.moved_domain, B);

    // Nor is that a takeover, of which anybody would hear after the week.
    sqlx::query("UPDATE failover_notices SET created_at = created_at - interval '8 days'")
        .execute(&b.pool)
        .await
        .unwrap();
    moose_server::failover::look(&b.app).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM failover_notices")
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// The server told of a move takes no more than it would from the member who
/// signed it.
#[tokio::test]
async fn a_server_is_told_of_no_move_that_its_own_log_and_rules_do_not_allow() {
    let mut all = servers(&[A, B, C]).await;
    let c = all.pop().unwrap();
    let b = all.pop().unwrap();
    let a = all.pop().unwrap();
    let mut chat = conversation(&a).await;
    let head = log_head(&a, chat.space).await;
    let good = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, 9).await;

    // By nobody there, to a server that isn't the one telling, to one that is
    // no member's home, and past an entry this log lacks.
    let stranger = move_entry(&mut chat.at_a_bob, &Person::new().identity, B, 9).await;
    assert_eq!(tell_of(&b, A, chat.space, stranger).await, 409);
    assert_eq!(tell_of(&c, A, chat.space, good.clone()).await, 400);
    let to_c = move_entry(&mut chat.at_a_bob, &chat.bob.identity, C, 9).await;
    assert_ne!(tell_of(&c, A, chat.space, to_c).await, 200);
    let further = sign_entry(
        &chat.bob.identity,
        head as u64 + 2,
        Some([7; 32]),
        now(),
        hub_move(B, 9),
    );
    assert_eq!(tell_of(&b, A, chat.space, further).await, 409);
    assert_eq!(log_head(&a, chat.space).await, head);

    // Where moving is turned off.
    drop((chat.at_a_alice, chat.at_a_bob));
    let a = a.restart_with(|c| c.hub_moves = false).await;
    assert_eq!(tell_of(&b, A, chat.space, good.clone()).await, 404);
    assert_eq!(log_head(&a, chat.space).await, head);
    let a = a.restart_with(|c| c.hub_moves = true).await;

    // Where the log went on another way.
    let (mut alice, _) = Client::login_with(
        &a,
        &chat.alice,
        chat.alice.document_at("alice@a.example", 1),
    )
    .await;
    alice.open_space(chat.space).await.unwrap();
    let entry = alice.entry(&chat.alice.identity, invite(b"went on")).await;
    alice.submit(entry).await.unwrap();
    assert_eq!(tell_of(&b, A, chat.space, good).await, 409);
    assert_eq!(log_head(&a, chat.space).await, head + 1);

    // What that member could give it themselves, it takes, once.
    let next = move_entry(&mut alice, &chat.bob.identity, B, 9).await;
    for _ in 0..2 {
        assert_eq!(tell_of(&b, A, chat.space, next.clone()).await, 200);
        assert_eq!(log_head(&a, chat.space).await, head + 2);
    }
}

/// A file already here passes to a copy only from the copy of the same
/// conversation, never from another conversation, whatever the hub copied
/// from lists.
#[tokio::test]
async fn a_copy_takes_no_file_of_another_conversation() {
    let all = servers(&[A]).await;
    let a = &all[0];
    let chat = conversation(a).await;
    stored_traffic(a, chat.space, 100, 7).await;
    // A copy here of another conversation, with a message 100 of its own.
    let other = chat.space + 1;
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         VALUES ($1, $2, 1, false, 'b.example', 5, $3)",
    )
    .bind(other as i64)
    .bind(chat.bob.id().as_bytes().as_slice())
    .bind([1u8; 32].as_slice())
    .execute(&a.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES (100, $1, 5, $2, 2, '\\x01', 1700000000, false)",
    )
    .bind(other as i64)
    .bind([1u8; 32].as_slice())
    .execute(&a.pool)
    .await
    .unwrap();

    // Its hub lists the first conversation's file, read secret and all.
    let listed = pb::PeerBlob {
        id: vec![7; 16],
        channel: 5,
        uploader: vec![7; 32],
        size: 4,
        read_hash: vec![7; 32],
        message: 100,
        attached_at: 1_700_000_001,
        created_at: 1_700_000_000,
        release: Vec::new(),
        list: false,
    };
    bring(a, other, &listed, &[1; 4]).await;
    let holder: i64 =
        sqlx::query_scalar("SELECT space FROM blobs WHERE id = decode(repeat('07', 16), 'hex')")
            .fetch_one(&a.pool)
            .await
            .unwrap();
    assert_eq!(holder, chat.space as i64);
    let hex = "07".repeat(16);
    assert_eq!(
        std::fs::read(a.app.config.media_dir.join(hex)).unwrap(),
        [7, 1, 2, 3]
    );
}

#[tokio::test]
async fn a_server_copies_only_for_a_member_and_only_where_a_member_is_at_home() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let chat = conversation(a).await;

    // No member calls c.example home: its hub hands it no copy.
    let (mut at_c_bob, _) =
        Client::login_with(c, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    let refused = ask_move(&mut at_c_bob, A, chat.space, &chat.root)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);

    // Someone outside the conversation can't have it copied.
    let stranger = Person::new();
    let (mut at_b_stranger, _) =
        Client::login_with(b, &stranger, stranger.document_at("eve@b.example", 1)).await;
    let refused = ask_move(&mut at_b_stranger, A, chat.space, &chat.root)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotAMember);

    // An identity document naming b.example is only its holder's claim:
    // without an account there, b.example copies nothing.
    let (mut at_b_bob, _) =
        Client::login_with(b, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    let refused = ask_move(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    let copies: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces")
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert_eq!(copies, 0);

    // With one, a copy for the account is refused while another is under
    // way.
    make_home_account(b, &chat.bob, "bob").await;
    let other = sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         VALUES (99, $1, 1, false, 'c.example', 5, $2)",
    )
    .bind(chat.bob.id().as_bytes().as_slice())
    .bind([1u8; 32].as_slice());
    other.execute(&b.pool).await.unwrap();
    let refused = ask_move(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited);
    sqlx::query("DELETE FROM spaces WHERE id = 99")
        .execute(&b.pool)
        .await
        .unwrap();

    // Whether a copy is complete is told only to the server it came from.
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;

    // The old hub takes a move only to a member's home, even one that
    // says it holds a complete copy.
    let mut chat = chat;
    let elsewhere = move_entry(&mut chat.at_a_bob, &chat.bob.identity, C, id).await;
    let refused = chat.at_a_bob.submit(elsewhere).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);

    let path = format!("/v1/peer/moves/{id}?from={}", chat.space);
    let host = Host::parse(B).unwrap();
    let ready: pb::PeerMoveReady = peer::pull(&a.app, &host, &path, Duration::from_secs(10), 1024)
        .await
        .unwrap();
    assert_eq!(ready.head_sequence, 2);
    match peer::pull::<pb::PeerMoveReady>(&c.app, &host, &path, Duration::from_secs(10), 1024).await
    {
        Err(PullError::Refused { code, .. }) => assert_eq!(code, "PEER_NOT_NAMED"),
        other => panic!("expected PEER_NOT_NAMED, got {other:?}"),
    }
}

/// Message ids come from one sequence, and writes commit in any order: a
/// message stored at the old hub under a lower id after the copy read a
/// higher one is copied too.
#[tokio::test]
async fn a_message_stored_out_of_id_order_is_copied() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;

    let insert = "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
                  VALUES ($1, 5, '\\x01', 2, '\\x02', 1700000000, false) RETURNING id";
    let mut slow = a.pool.begin().await.unwrap();
    let low: i64 = sqlx::query_scalar(insert)
        .bind(chat.space as i64)
        .fetch_one(&mut *slow)
        .await
        .unwrap();
    let high: i64 = sqlx::query_scalar(insert)
        .bind(chat.space as i64)
        .fetch_one(&a.pool)
        .await
        .unwrap();
    // The copy reads the higher one (it reads every 2 seconds) before the
    // lower one is stored.
    tokio::time::sleep(Duration::from_secs(5)).await;
    slow.commit().await.unwrap();

    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    chat.at_a_bob.submit(moved).await.unwrap();
    open_once_landed(&mut at_b_bob, id).await;
    let ids = |rows: Vec<MessageRow>| rows.into_iter().map(|m| m.0).collect::<Vec<_>>();
    assert_eq!(ids(messages(a, chat.space).await), [low, high]);
    assert_eq!(ids(messages(b, id).await), [low, high]);
}

/// Where every message of a conversation is gone, a server that gave out
/// fewer ids than the old hub goes on from there all the same: a device
/// takes a message with a lower id for one it read.
#[tokio::test]
async fn ids_go_on_where_a_conversation_moves_with_no_message_left() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a).await;
    stored_traffic(a, chat.space, 5_000, 7).await;
    sqlx::query("UPDATE messages SET expires_at = 1 WHERE space = $1")
        .bind(chat.space as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    let now = moose_server::gateway::now_seconds();
    moose_server::expiry::sweep(&a.app, now).await.unwrap();
    let left = messages(a, chat.space).await;
    assert_eq!(left.len(), 1);
    assert_eq!((left[0].0, left[0].4.len()), (5_002, 0));

    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    chat.at_a_bob.submit(moved).await.unwrap();
    open_once_landed(&mut at_b_bob, id).await;
    let next: i64 = sqlx::query_scalar("SELECT nextval('messages_id_seq')")
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert!(next > 5_002, "{next}");
}

/// A copy stops at this server's bounds, and asking again is answered
/// with why rather than copied again.
#[tokio::test]
async fn a_copy_past_the_servers_bounds_is_refused() {
    let all = servers_with(&[A, B], |c| c.move_max_bytes = 100_000).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    sqlx::query(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
         SELECT $1, 5, '\\x01', 2, convert_to(repeat('x', 1000), 'UTF8'), 1700000000, false
         FROM generate_series(1, 2000)",
    )
    .bind(chat.space as i64)
    .execute(&a.pool)
    .await
    .unwrap();
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let started = Instant::now();
    let refused = loop {
        match ask_move(&mut at_b_bob, A, chat.space, &chat.root).await {
            Ok(state) => assert_ne!(state.state, pb::move_state::State::Ready as i32),
            Err(e) => break e,
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copy wasn't refused within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    assert!(
        refused.message.contains("larger than this server takes"),
        "{refused:?}"
    );
    let (copies, kept): (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM spaces), (SELECT count(*) FROM messages)")
            .fetch_one(&b.pool)
            .await
            .unwrap();
    assert_eq!((copies, kept), (0, 0));
}

/// A copy whose old hub lists more groups than a conversation may have is
/// given up for that, however little else it holds.
#[tokio::test]
async fn a_copy_of_too_many_groups_is_given_up() {
    let (log, _logged) = Log::kept();
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    sqlx::query(
        "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
         SELECT $1, 1, n, 1, n FROM generate_series(1, 200001) n",
    )
    .bind(chat.space as i64)
    .execute(&a.pool)
    .await
    .unwrap();
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let state = ask_move(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap();
    let started = Instant::now();
    loop {
        let complete: Option<bool> =
            sqlx::query_scalar("SELECT copied_at IS NOT NULL FROM spaces WHERE id = $1")
                .bind(state.space as i64)
                .fetch_optional(&b.pool)
                .await
                .unwrap();
        match complete {
            None => break,
            Some(complete) => assert!(!complete, "the copy was completed"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the copy wasn't given up within 60 seconds"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    log.line("groups and segments").await;
}

/// Servers a and b, where what a answers b goes through `change`.
async fn servers_changing(
    change: impl FnMut(&str, Vec<u8>) -> Vec<u8> + Send + 'static,
) -> Vec<TestServer> {
    let to_a = Recorder::start().await;
    to_a.change(change);
    let way = to_a.clone();
    servers_each(&[A, B], move |i, _, c| {
        if i == 1 {
            way.between(c, A);
        }
    })
    .await
}

/// Stores a group of two steps in `space`, under a name its log is long
/// enough for.
async fn stored_steps(server: &TestServer, space: u64) {
    for step in [
        "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch) VALUES ($1, 2, 3, 1, 0)",
        "INSERT INTO group_commits (space, channel, epoch, commit, head_sequence)
         VALUES ($1, 2, 1, '\\x0701', 1), ($1, 2, 2, '\\x0702', 1)",
    ] {
        sqlx::query(step)
            .bind(space as i64)
            .execute(&server.pool)
            .await
            .unwrap();
    }
}

/// A group's steps are read on from the last one taken: a copy whose old hub
/// gives steps that don't go on from there, or past what can be stored, is
/// given up.
#[tokio::test]
async fn a_copy_whose_groups_steps_dont_go_on_is_given_up() {
    for past in [false, true] {
        let mut first: Option<Vec<u8>> = None;
        let mut next = 1u64 << 63;
        let all = servers_changing(move |path, body| {
            if !path.contains("/events?") {
                return body;
            }
            let body = first.get_or_insert(body).clone();
            if !past {
                return body;
            }
            let mut page = pb::PeerCommits::decode(body.as_slice()).unwrap();
            for commit in &mut page.commits {
                commit.epoch = next;
                next += 1;
            }
            page.encode_to_vec()
        })
        .await;
        let (a, b) = (&all[0], &all[1]);
        let chat = conversation(a).await;
        stored_steps(a, chat.space).await;
        // Further than the steps on the first page.
        sqlx::query("UPDATE groups SET epoch = 9 WHERE space = $1")
            .bind(chat.space as i64)
            .execute(&a.pool)
            .await
            .unwrap();
        let mut at_b_bob = bob_at_home(b, &chat).await;
        let asked = ask_move(&mut at_b_bob, A, chat.space, &chat.root)
            .await
            .unwrap();
        let started = Instant::now();
        while sqlx::query_scalar::<_, i32>("SELECT 1 FROM spaces WHERE id = $1")
            .bind(asked.space as i64)
            .fetch_optional(&b.pool)
            .await
            .unwrap()
            .is_some()
        {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the copy wasn't given up within 30 seconds (past: {past})"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// When a group's step was stored at the old hub is no reason to lose the
/// conversation: a time that can't be is taken as now.
#[tokio::test]
async fn a_copy_takes_steps_stored_at_a_time_that_cant_be() {
    let all = servers_changing(|path, body| {
        if !path.contains("/events?") {
            return body;
        }
        let mut page = pb::PeerCommits::decode(body.as_slice()).unwrap();
        for commit in &mut page.commits {
            commit.created_at = u64::MAX;
        }
        page.encode_to_vec()
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    stored_steps(a, chat.space).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    let taken: (i64, bool) = sqlx::query_as(
        "SELECT count(*), bool_and(created_at <= now()) FROM group_commits WHERE space = $1",
    )
    .bind(id as i64)
    .fetch_one(&b.pool)
    .await
    .unwrap();
    assert_eq!(taken, (2, true));
}

/// A copy whose log, within the entries a copy may have, is larger than
/// a copier holds in memory: refused, with why, before any of it is kept.
#[tokio::test]
async fn a_copy_whose_log_is_too_many_bytes_is_refused() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    // About 70 MB of entries, each near the largest an entry may be:
    // invites padded with a field no reader knows.
    let (head, hash): (i64, Vec<u8>) = sqlx::query_as(
        "SELECT sequence, hash FROM governance_log WHERE space = $1 ORDER BY sequence DESC LIMIT 1",
    )
    .bind(chat.space as i64)
    .fetch_one(&a.pool)
    .await
    .unwrap();
    let mut previous: [u8; 32] = hash.try_into().unwrap();
    let padding = 16_000usize;
    let mut unknown_field = vec![0xc2, 0x3e]; // field 1000, length-delimited
    unknown_field.extend([0x80 | (padding & 0x7f) as u8, (padding >> 7) as u8]);
    unknown_field.resize(unknown_field.len() + padding, 7);
    let mut sequence = head;
    for _ in 0..9 {
        let (mut sequences, mut hashes, mut entries) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..500 {
            sequence += 1;
            let entry = pb::CommunityEntry {
                sequence: sequence as u64,
                previous_hash: previous.to_vec(),
                author: chat.alice.identity.public().to_vec(),
                created_at: now(),
                change: Some(invite(&sequence.to_be_bytes())),
                ..Default::default()
            };
            let mut body = entry.encode_to_vec();
            body.extend_from_slice(&unknown_field);
            assert!(body.len() <= moose_core::community::MAX_ENTRY_BYTES);
            let signed = chat.alice.identity.sign(Purpose::CommunityEntry, body);
            previous = entry_hash(&signed);
            sequences.push(sequence);
            hashes.push(previous.to_vec());
            entries.push(signed.encode_to_vec());
        }
        sqlx::query(
            "INSERT INTO governance_log (space, sequence, hash, entry)
             SELECT $1, * FROM unnest($2::bigint[], $3::bytea[], $4::bytea[])",
        )
        .bind(chat.space as i64)
        .bind(sequences)
        .bind(hashes)
        .bind(entries)
        .execute(&a.pool)
        .await
        .unwrap();
    }
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let started = Instant::now();
    let refused = loop {
        match ask_move(&mut at_b_bob, A, chat.space, &chat.root).await {
            Ok(state) => assert_ne!(state.state, pb::move_state::State::Ready as i32),
            Err(e) => break e,
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the copy wasn't refused within 60 seconds"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert!(
        refused.message.contains("larger than this server takes"),
        "{refused:?}"
    );
    let copies: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces")
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert_eq!(copies, 0);
}

/// An old hub that answers everything but one file doesn't hold its copy
/// open here, and with it a copy place, for longer than one that is silent.
#[tokio::test]
async fn a_copy_whose_old_hub_never_gives_a_file_is_given_up() {
    let all = servers_with(&[A, B], |c| c.move_wait = Duration::from_secs(3)).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    stored_traffic(a, chat.space, 100, 7).await;
    let file = a.app.config.media_dir.join("07".repeat(16));
    std::fs::write(file, [7]).unwrap();
    let mut at_b_bob = bob_at_home(b, &chat).await;
    ask_move(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap();
    let started = Instant::now();
    while sqlx::query_scalar::<_, i64>("SELECT count(*) FROM spaces WHERE moved_from IS NOT NULL")
        .fetch_one(&b.pool)
        .await
        .unwrap()
        > 0
    {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copy wasn't given up within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A conversation whose old server goes away for good just after it moved
/// is opened by the new one with what it holds: the old one's log, which
/// takes no more writes, isn't needed for that.
#[tokio::test]
async fn a_conversation_opens_where_it_moved_though_its_old_server_is_gone() {
    let (all, cut) = servers_linking_with(&[A, B], &[(B, A)], |_, _, c| {
        c.move_wait = Duration::from_secs(3);
        c.move_answer_window = Duration::from_secs(1);
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a).await;
    stored_traffic(a, chat.space, 100, 7).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    chat.at_a_bob.submit(moved.clone()).await.unwrap();
    let started = Instant::now();
    while !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM governance_log WHERE space = $1 AND hash = $2)",
    )
    .bind(id as i64)
    .bind(entry_hash(&moved).as_slice())
    .fetch_one(&b.pool)
    .await
    .unwrap()
    {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the move didn't reach the new server within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cut.send_replace(true);
    landed(b, id).await;
    // Past what the old hub may have given since, one place is kept.
    let mut here = messages(b, id).await;
    let kept = here.pop().unwrap();
    assert_eq!((kept.1, kept.2.len()), (0, 0), "in no channel: {kept:?}");
    assert_eq!(here, copied(a, chat.space).await);
    open_once_landed(&mut at_b_bob, id).await;
    let entry = at_b_bob
        .entry(&chat.bob.identity, invite(b"after the move"))
        .await;
    at_b_bob.submit(entry).await.unwrap();
}

/// A copy answered for as complete whose old hub then stops answering is
/// kept for months, in case the move it let through names it: it may be the
/// only whole copy left. Its account can move other conversations here
/// meanwhile, but not while a few such copies are kept for it, so it can't
/// park one after another against the media cap.
#[tokio::test]
async fn a_copy_whose_old_hub_went_silent_is_kept_beside_its_accounts_others() {
    let mut all = servers_with(&[A, B, C], |c| {
        c.move_wait = Duration::from_secs(5);
        c.move_answer_window = Duration::from_secs(3);
    })
    .await;
    let c = all.pop().unwrap();
    let b = all.pop().unwrap();
    let a = all.pop().unwrap();
    let chat = conversation(&a).await;
    let mut at_b_bob = bob_at_home(&b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    // The old hub asks whether the copy is complete, then is gone from
    // the address b.example reaches it at.
    let path = format!("/v1/peer/moves/{id}?from={}", chat.space);
    let host = Host::parse(B).unwrap();
    peer::pull::<pb::PeerMoveReady>(&a.app, &host, &path, Duration::from_secs(10), 1024)
        .await
        .unwrap();
    let _a = a.restart().await;
    let kept = "SELECT count(*) FROM spaces WHERE id = $1 AND NOT landed AND copied_at IS NULL";
    let started = Instant::now();
    while sqlx::query_scalar::<_, i64>(kept)
        .bind(id as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap()
        == 0
    {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copy wasn't given up within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // 8 days after it was last answered for it is tried again, and kept;
    // another conversation moves here for the same account.
    let days_on = async |days: i32| {
        sqlx::query(
            "UPDATE spaces SET ready_at = ready_at - make_interval(days => $2),
               progress_at = now() - interval '2 hours' WHERE id = $1",
        )
        .bind(id as i64)
        .bind(days)
        .execute(&b.pool)
        .await
        .unwrap();
        moose_server::moves::sweep(&b.app).await.unwrap();
    };
    days_on(8).await;
    let tried =
        "SELECT count(*) FROM spaces WHERE id = $1 AND progress_at > now() + interval '10 minutes'";
    let started = Instant::now();
    while sqlx::query_scalar::<_, i64>(tried)
        .bind(id as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap()
        == 0
    {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copy wasn't tried again and kept within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // Two more kept so are as many as one account may have.
    let other = conversation_with(&c, chat.bob).await;
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, ready_at, progress_at)
         SELECT n, creator, kind, false, 'gone.example', n, now(), now() + interval '1 day'
         FROM spaces, generate_series(1, 2) n WHERE id = $1",
    )
    .bind(id as i64)
    .execute(&b.pool)
    .await
    .unwrap();
    let refused = ask_move(&mut at_b_bob, C, other.space, &other.root)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited, "{refused:?}");
    sqlx::query("DELETE FROM spaces WHERE moved_from = 'gone.example'")
        .execute(&b.pool)
        .await
        .unwrap();
    until_ready(&mut at_b_bob, C, other.space, &other.root).await;

    // Three months on, the next try drops it.
    days_on(83).await;
    let started = Instant::now();
    let left = "SELECT count(*) FROM spaces WHERE id = $1";
    while sqlx::query_scalar::<_, i64>(left)
        .bind(id as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap()
        > 0
    {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copy wasn't dropped within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A copy whose copier stopped (its process ended, or another copier took
/// it over and then ended) is resumed by the sweep once its lease lapses,
/// and lands when its move does, rather than leaving the conversation
/// nowhere to be written.
#[tokio::test]
async fn the_sweep_resumes_a_copy_whose_copier_stopped() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a).await;
    stored_traffic(a, chat.space, 100, 7).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;

    // Another copier takes the copy over, which stops the one copying it.
    sqlx::query("UPDATE spaces SET copier = '\\x00' WHERE id = $1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    let started = Instant::now();
    while b.app.copies.free_places() < moose_server::moves::COPIES_AT_ONCE {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copier didn't stop within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    chat.at_a_bob.submit(moved).await.unwrap();

    // That copier ended too, and its lease lapsed. The copy was complete,
    // so it waits for none of the others under way.
    let _places = b
        .app
        .copies
        .try_hold_places(moose_server::moves::COPIES_AT_ONCE as u32)
        .unwrap();
    sqlx::query("UPDATE spaces SET progress_at = now() - interval '2 hours' WHERE id = $1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    moose_server::moves::sweep(&b.app).await.unwrap();
    landed(b, id).await;
    assert!(at_b_bob.open_space(id).await.unwrap().member);
    assert_eq!(messages(b, id).await, copied(a, chat.space).await);
}

/// A copier whose copy another copier took over while it waited on the
/// old hub (stalled past its lease, say) writes nothing of what it then
/// receives, which would roll back what the other copier stored since.
#[tokio::test]
async fn a_copier_whose_copy_was_taken_over_mid_request_writes_nothing() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    sqlx::query(
        "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
         VALUES ($1, 1, 2, 1, 0)",
    )
    .bind(chat.space as i64)
    .execute(&a.pool)
    .await
    .unwrap();
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;

    // The old hub's groups are held, so the copier's next pass waits in
    // its request for them, its lease just renewed.
    let mut stall = a.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE groups IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *stall)
        .await
        .unwrap();
    let waiting = "SELECT count(*) FROM pg_stat_activity
                   WHERE datname = current_database() AND wait_event_type = 'Lock'
                     AND query LIKE '%FROM groups WHERE space%'";
    let started = Instant::now();
    while sqlx::query_scalar::<_, i64>(waiting)
        .fetch_one(&a.pool)
        .await
        .unwrap()
        == 0
    {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copier didn't ask for the groups within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Meanwhile another copier takes the copy over and stores the groups
    // as they are by then.
    sqlx::query("UPDATE spaces SET copier = '\\x00' WHERE id = $1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE groups SET epoch = 9 WHERE space = $1")
        .bind(id as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    stall.commit().await.unwrap();

    let started = Instant::now();
    while b.app.copies.free_places() < moose_server::moves::COPIES_AT_ONCE {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the copier didn't stop within 30 seconds"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let epochs: Vec<i64> = sqlx::query_scalar("SELECT epoch FROM groups WHERE space = $1")
        .bind(id as i64)
        .fetch_all(&b.pool)
        .await
        .unwrap();
    assert_eq!(epochs, [9]);
}

/// `member`'s grant to copy the conversation `space` at `hub` to `to`,
/// for an hour.
fn copy_grant(member: &Person, hub: &str, space: u64, to: &str) -> Signed {
    let grant = pb::CopyGrant {
        hub: hub.into(),
        space,
        to: to.into(),
        expires: now() + 3600,
        member: member.id().to_vec(),
    };
    member
        .identity
        .sign(Purpose::CopyGrant, grant.encode_to_vec())
}

/// `person`, signed in at `server` as `address`, joins the community
/// there by invite `code`.
async fn join_community(server: &TestServer, person: &Person, address: &str, code: &[u8]) {
    let (mut client, _) = Client::login_with(server, person, person.document_at(address, 1)).await;
    let joined = Change::Join(pb::Join {
        invite_code: code.to_vec(),
        identity_document: Some(person.document_at(address, 1)),
        ..Default::default()
    });
    let entry = client.entry(&person.identity, joined).await;
    client.submit(entry).await.unwrap();
}

/// A server whose operator hosts conversations for its community's
/// members, c.example, takes Alice and Bob's conversation from a.example,
/// though neither has an account there, once both belong to its community
/// and Bob grants the copy; a.example serves it only by that grant, and
/// takes the move while both still belong. d.example, whose operator
/// doesn't, takes none.
#[tokio::test]
async fn a_server_all_members_belong_to_hosts_their_conversation_if_its_operator_allows() {
    const D: &str = "d.example";
    let all = servers_with(&[A, C, D], |config| {
        config.host_for_members = config.domain.to_string() == C;
    })
    .await;
    let (a, c, d) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a).await;
    // Carol founds the communities at c.example and d.example, and Alice
    // joins both.
    for server in [c, d] {
        let carol = Person::new();
        let (mut owner, _) = Client::login(server, &carol).await;
        let token = server.claim_token.clone().unwrap();
        owner
            .submit_with_token(found(&carol), &token)
            .await
            .unwrap();
        let entry = owner.entry(&carol.identity, invite(b"club")).await;
        owner.submit(entry).await.unwrap();
        join_community(server, &chat.alice, "alice@a.example", b"club").await;
    }
    let grant_to = |to: &str| Some(copy_grant(&chat.bob, A, chat.space, to));
    let (mut at_c_bob, _) =
        Client::login_with(c, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;

    // Bob doesn't belong to c.example's community yet.
    let refused = ask_move_granted(&mut at_c_bob, A, chat.space, &chat.root, grant_to(C))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    join_community(c, &chat.bob, "bob@b.example", b"club").await;
    join_community(d, &chat.bob, "bob@b.example", b"club").await;
    // Without his grant, a.example would serve c.example nothing.
    let refused = ask_move(&mut at_c_bob, A, chat.space, &chat.root)
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    // d.example's operator hosts no one's conversation but its accounts'.
    let (mut at_d_bob, _) =
        Client::login_with(d, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    let refused = ask_move_granted(&mut at_d_bob, A, chat.space, &chat.root, grant_to(D))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);

    // a.example serves c.example the conversation by a member's grant
    // only.
    let log = format!("/v1/peer/spaces/{}/log", chat.space);
    let host_a = Host::parse(A).unwrap();
    let stranger = Person::new();
    let strangers = copy_grant(&stranger, A, chat.space, C);
    let pulled = |grant: Signed| {
        let log = log.clone();
        let host_a = host_a.clone();
        async move {
            peer::pull_granted::<pb::PeerLog>(
                &c.app,
                &host_a,
                &log,
                Give::Nothing,
                Some(&grant),
                Duration::from_secs(10),
                1 << 20,
            )
            .await
        }
    };
    match pulled(strangers).await {
        Err(PullError::Refused { code, .. }) => assert_eq!(code, "PEER_NOT_NAMED"),
        other => panic!("expected PEER_NOT_NAMED, got {other:?}"),
    }
    let elsewhere = copy_grant(&chat.bob, A, chat.space, D);
    assert!(
        pulled(elsewhere).await.is_err(),
        "a grant to another server"
    );
    assert!(pulled(grant_to(C).unwrap()).await.is_ok());
    // Nor by one of a member whose account at a.example is suspended.
    let of_alice = || copy_grant(&chat.alice, A, chat.space, C);
    assert!(pulled(of_alice()).await.is_ok());
    operator::suspend(&a.pool, "alice").await.unwrap();
    match pulled(of_alice()).await {
        Err(PullError::Refused { code, .. }) => assert_eq!(code, "PEER_NOT_NAMED"),
        other => panic!("expected PEER_NOT_NAMED, got {other:?}"),
    }
    operator::resume(&a.pool, "alice").await.unwrap();

    // With it, c.example copies the conversation for Bob, and a.example
    // takes the move there.
    let started = Instant::now();
    let id = loop {
        let state = ask_move_granted(&mut at_c_bob, A, chat.space, &chat.root, grant_to(C))
            .await
            .unwrap();
        if state.state == pb::move_state::State::Ready as i32 {
            break state.space;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "no copy: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let creator: Vec<u8> = sqlx::query_scalar("SELECT creator FROM spaces WHERE id = $1")
        .bind(id as i64)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(
        creator,
        chat.bob.id().as_bytes(),
        "the copy is Bob's to account for"
    );
    // While Alice is outside c.example's community, c.example doesn't
    // answer that its copy is ready, so a.example takes no move there.
    let (mut at_c_alice, _) =
        Client::login_with(c, &chat.alice, chat.alice.document_at("alice@a.example", 1)).await;
    let leave = at_c_alice
        .entry(&chat.alice.identity, Change::Leave(pb::Leave {}))
        .await;
    at_c_alice.submit(leave).await.unwrap();
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, C, id).await;
    let refused = chat.at_a_bob.submit(moved).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    join_community(c, &chat.alice, "alice@a.example", b"club").await;
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, C, id).await;
    chat.at_a_bob.submit(moved).await.unwrap();
    assert!(open_once_landed(&mut at_c_bob, id).await.member);
    // What c.example may still lack is everyone's, whoever granted the copy.
    operator::suspend(&a.pool, "alice").await.unwrap();
    assert!(pulled(of_alice()).await.is_ok());
}

/// A file whose message went in one conversation is never attached
/// again by another conversation's copy listing the same file.
#[tokio::test]
async fn a_copy_takes_no_orphaned_file_of_another_conversation() {
    let all = servers(&[A]).await;
    let a = &all[0];
    let chat = conversation(a).await;
    stored_traffic(a, chat.space, 100, 7).await;
    // The conversation's message carrying the file is deleted (expired or
    // removed): the row stays, message null, until the hourly sweep, held
    // off here, since the one at start may still be to come.
    for statement in [
        "CREATE FUNCTION keep() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NULL; END'",
        "CREATE TRIGGER keep BEFORE UPDATE ON blobs FOR EACH ROW WHEN (NEW.doomed)
         EXECUTE FUNCTION keep()",
    ] {
        sqlx::query(statement).execute(&a.pool).await.unwrap();
    }
    sqlx::query("DELETE FROM messages WHERE space = $1 AND id = 100")
        .bind(chat.space as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    let other = chat.space + 1;
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         VALUES ($1, $2, 1, false, 'b.example', 5, $3)",
    )
    .bind(other as i64)
    .bind(chat.bob.id().as_bytes().as_slice())
    .bind([1u8; 32].as_slice())
    .execute(&a.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES (100, $1, 5, $2, 2, '\\x01', 1700000000, false)",
    )
    .bind(other as i64)
    .bind([1u8; 32].as_slice())
    .execute(&a.pool)
    .await
    .unwrap();
    let listed = pb::PeerBlob {
        id: vec![7; 16],
        channel: 5,
        uploader: vec![7; 32],
        size: 4,
        read_hash: vec![7; 32],
        message: 100,
        attached_at: 1_700_000_001,
        created_at: 1_700_000_000,
        release: Vec::new(),
        list: false,
    };
    bring(a, other, &listed, &[1; 4]).await;
    let file: (i64, Option<i64>) = sqlx::query_as(
        "SELECT space, message FROM blobs WHERE id = decode(repeat('07', 16), 'hex')",
    )
    .fetch_one(&a.pool)
    .await
    .unwrap();
    assert_eq!(file, (chat.space as i64, None));
    // Nor one of this server's own community, which has no row in `spaces`.
    sqlx::query("DELETE FROM blobs WHERE space = $1")
        .bind(other as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE blobs SET space = 0")
        .execute(&a.pool)
        .await
        .unwrap();
    bring(a, other, &listed, &[1; 4]).await;
    let file: (i64, Option<i64>) = sqlx::query_as(
        "SELECT space, message FROM blobs WHERE id = decode(repeat('07', 16), 'hex')",
    )
    .fetch_one(&a.pool)
    .await
    .unwrap();
    assert_eq!(file, (0, None));
}

/// A copy made again under another id, before the media sweep, keeps
/// the files of the deleted copy whose space is gone.
#[tokio::test]
async fn a_copy_under_another_id_takes_its_deleted_copys_file() {
    let all = servers(&[A]).await;
    let a = &all[0];
    let chat = conversation(a).await;
    stored_file(a, chat.space).await;
    // The earlier copy is deleted as drop_copy deletes it: row, then messages;
    // all in one, so the sweep at the server's start can't come between.
    let mut tx = a.pool.begin().await.unwrap();
    sqlx::query("DELETE FROM spaces WHERE id = $1")
        .bind(chat.space as i64)
        .execute(&mut *tx)
        .await
        .unwrap();
    for t in [
        "DELETE FROM messages WHERE space = $1",
        "DELETE FROM groups WHERE space = $1",
        "DELETE FROM group_segments WHERE space = $1",
        "DELETE FROM attestations WHERE space = $1",
        "DELETE FROM governance_log WHERE space = $1",
    ] {
        sqlx::query(t)
            .bind(chat.space as i64)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let other = chat.space + 1;
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         VALUES ($1, $2, 1, false, 'b.example', 5, $3)",
    )
    .bind(other as i64)
    .bind(chat.bob.id().as_bytes().as_slice())
    .bind([1u8; 32].as_slice())
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES (100, $1, 5, $2, 2, '\\x01', 1700000000, false)",
    )
    .bind(other as i64)
    .bind([1u8; 32].as_slice())
    .execute(&mut *tx).await.unwrap();
    let listed = pb::PeerBlob {
        id: vec![7; 16],
        channel: 5,
        uploader: vec![7; 32],
        size: 4,
        read_hash: vec![7; 32],
        message: 100,
        attached_at: 1_700_000_001,
        created_at: 1_700_000_000,
        release: Vec::new(),
        list: false,
    };
    let media = &a.app.media;
    let noted = media.note_missing(&mut tx, other, &listed).await;
    assert_eq!(noted.unwrap(), Noted::Missing);
    tx.commit().await.unwrap();
    let part = media.copy_part(&listed.id, other as i64);
    std::fs::write(&part, [1; 4]).unwrap();
    let stored = media.store_copy(other, &listed, &part, None).await;
    assert_eq!(stored.unwrap(), CopiedFile::Stored);
    let files: Vec<(i64, Option<i64>)> = sqlx::query_as("SELECT space, message FROM blobs")
        .fetch_all(&a.pool)
        .await
        .unwrap();
    assert_eq!(files, [(other as i64, Some(100))]);
    // The deleted copy's hub may have been any: the bytes are this one's.
    let hex = "07".repeat(16);
    assert_eq!(
        std::fs::read(a.app.config.media_dir.join(hex)).unwrap(),
        [1; 4]
    );
}

/// A hub serving message ids past what this server gives out: the copy
/// is refused, so the new server's shared message id sequence stays
/// usable for every conversation it serves and exact as a number in
/// browsers. Past it are ids near the top of the bigint range, ids the
/// ceiling reaches only in decades, and ids past 2^52 however near the
/// server's last.
#[tokio::test]
async fn a_copy_whose_message_ids_are_past_what_the_server_gives_out_is_refused() {
    let since_2026 = moose_server::gateway::now_seconds() as i64 - 1_767_225_600;
    let by_clock = since_2026 << 20;
    for (sequence_at, first_id) in [
        (None, i64::MAX - 2),
        (None, 1 << 50),
        (Some((1i64 << 52) - 1000), 1 << 52),
        // However far the server's own numbers went.
        (Some(by_clock + (5 << 30) - 1000), by_clock + (5 << 30)),
    ] {
        let all = servers(&[A, B]).await;
        let (a, b) = (&all[0], &all[1]);
        if let Some(last) = sequence_at {
            sqlx::query("SELECT setval('messages_id_seq', $1)")
                .bind(last)
                .execute(&b.pool)
                .await
                .unwrap();
        }
        let chat = conversation(a).await;
        stored_traffic(a, chat.space, first_id, 7).await;
        let mut at_b_bob = bob_at_home(b, &chat).await;
        let asked = ask_move(&mut at_b_bob, A, chat.space, &chat.root)
            .await
            .unwrap();
        assert_ne!(asked.state, pb::move_state::State::Ready as i32);
        // Given up: the copy is dropped rather than kept complete.
        let started = Instant::now();
        loop {
            let kept: Option<bool> =
                sqlx::query_scalar("SELECT copied_at IS NOT NULL FROM spaces WHERE id = $1")
                    .bind(asked.space as i64)
                    .fetch_optional(&b.pool)
                    .await
                    .unwrap();
            match kept {
                None => break,
                Some(complete) => assert!(
                    !complete,
                    "a copy with ids from {first_id} was taken as complete"
                ),
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "a copy with ids from {first_id} wasn't dropped within 30 seconds"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let next: i64 = sqlx::query_scalar("SELECT nextval('messages_id_seq')")
            .fetch_one(&b.pool)
            .await
            .unwrap();
        assert!(next < first_id, "b's message ids jumped to {next}");
    }
}

/// While every copy place is taken, a member asking for a copy is told to
/// ask again before the hub's log is read: here a hub that can't be
/// reached, which a read would report instead.
#[tokio::test]
async fn a_copy_asked_for_while_every_copy_place_is_taken_reads_no_log() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let _places = b
        .app
        .copies
        .try_hold_places(moose_server::moves::COPIES_AT_ONCE as u32)
        .unwrap();
    let waits = ask_move(&mut at_b_bob, "gone.example", chat.space, &chat.root)
        .await
        .unwrap();
    let copying = pb::move_state::State::Copying as i32;
    assert_eq!((waits.state, waits.space), (copying, 0));
}

/// A stopped copy of someone with no account here goes on only while
/// nobody else waits for a copy place: it takes no turn of its own, before
/// a member who asks after it.
#[tokio::test]
async fn a_stopped_copy_of_someone_without_an_account_takes_no_members_turn() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let mut places = b
        .app
        .copies
        .try_hold_places(moose_server::moves::COPIES_AT_ONCE as u32)
        .unwrap();
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         VALUES (70, $1, 1, false, 'other.example', 1, $2)",
    )
    .bind(Person::new().id().as_bytes().as_slice())
    .bind([7u8; 32].as_slice())
    .execute(&b.pool)
    .await
    .unwrap();
    moose_server::moves::resume(&b.app, 70).await.unwrap();
    ask_move(&mut at_b_bob, "gone.example", chat.space, &chat.root)
        .await
        .unwrap();
    drop(places.split(1));
    // With the place, the hub is asked, which can't be reached; without it,
    // the answer would be to wait.
    let refused = ask_move(&mut at_b_bob, "gone.example", chat.space, &chat.root).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::Unavailable);
}

/// A complete copy leaves its copy place to others who wait for one. Once
/// its move names it, nobody can write in the conversation until it lands,
/// so it lands without getting a place again.
#[tokio::test]
async fn a_conversation_lands_while_other_copies_take_every_place() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let mut places = vec![b.app.copies.try_hold_places(3).unwrap()];
    let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    let other = Person::new();
    let (mut at_b_other, _) = Client::login(b, &other).await;
    make_home_account(b, &other, "other").await;
    ask_move(&mut at_b_other, "other.example", 5, &chat.root)
        .await
        .unwrap();
    let place = tokio::time::timeout(Duration::from_secs(30), b.app.copies.hold_place());
    places.push(place.await.expect("the copy left its place"));
    // With a message and its file sent since.
    stored_traffic(a, chat.space, 100, 7).await;

    // Few moves wait at once for one server to say that it has the copy.
    let mut asking = Vec::new();
    while let Some(one) = a.app.move_checks.take(Host::parse(B).unwrap()) {
        asking.push(one);
    }
    let moved = move_entry(&mut chat.at_a_bob, &chat.bob.identity, B, id).await;
    let e = chat.at_a_bob.submit(moved.clone()).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::SpaceMoving);
    assert!(
        e.message.starts_with("Other conversations"),
        "{}",
        e.message
    );
    drop(asking);
    chat.at_a_bob.submit(moved).await.unwrap();

    landed(b, id).await;
    assert_eq!(messages(b, id).await, copied(a, chat.space).await);
    assert_eq!(b.app.media.lacking(id).await.unwrap().0, 0);
}

/// No message id is given twice while conversations land beside messages
/// being stored, and those stored after one landed come after its own.
#[tokio::test]
async fn message_ids_are_given_once_while_conversations_land() {
    let server = TestServer::start().await;
    let pool = server.pool.clone();
    let landing = tokio::spawn(async move {
        for n in 0..500 {
            let mut tx = pool.begin().await.unwrap();
            // Every tenth one holds newer ids than were given here.
            let held: i64 = sqlx::query_scalar(
                "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
                 SELECT CASE WHEN $1 % 10 = 0 THEN last_value + 100 ELSE -$1 END,
                        1, 1, '\\x01', 1, '\\x', 0
                 FROM messages_id_seq RETURNING id",
            )
            .bind(n + 1)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            moose_server::moves::advance_message_ids(&mut tx, 1)
                .await
                .unwrap();
            sqlx::query("DELETE FROM messages")
                .execute(&mut *tx)
                .await
                .unwrap();
            tx.commit().await.unwrap();
            let next: i64 = sqlx::query_scalar("SELECT nextval('messages_id_seq')")
                .fetch_one(&pool)
                .await
                .unwrap();
            assert!(next > held, "{next} was given after {held} landed");
        }
    });
    let mut storing = Vec::new();
    for _ in 0..4 {
        let pool = server.pool.clone();
        storing.push(tokio::spawn(async move {
            let mut given = Vec::new();
            for _ in 0..5000 {
                let id: i64 = sqlx::query_scalar("SELECT nextval('messages_id_seq')")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
                given.push(id);
            }
            given
        }));
    }
    let mut given = std::collections::HashSet::new();
    let mut twice = 0;
    for ids in storing {
        for id in ids.await.unwrap() {
            twice += usize::from(!given.insert(id));
        }
    }
    landing.await.unwrap();
    assert_eq!(twice, 0, "ids given twice, of {}", given.len());
}

/// Several conversations that land at the same time, as after a server was
/// away for a while, all land: none waits for another that waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conversations_that_land_at_once_all_do() {
    let server = TestServer::start().await;
    let together = std::sync::Arc::new(tokio::sync::Barrier::new(4));
    let mut landing = Vec::new();
    for space in 1..=4u64 {
        let (pool, together) = (server.pool.clone(), together.clone());
        landing.push(tokio::spawn(async move {
            let mut failed = Vec::new();
            for _ in 0..50 {
                let mut tx = pool.begin().await.unwrap();
                sqlx::query(
                    "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
                     SELECT last_value + 100 + $1, $1, 1, '\\x01', 1, '\\x', 0 FROM messages_id_seq",
                )
                .bind(space as i64)
                .execute(&mut *tx)
                .await
                .unwrap();
                together.wait().await;
                let landed = moose_server::moves::advance_message_ids(&mut tx, space).await;
                match landed {
                    Ok(()) => tx.commit().await.unwrap(),
                    Err(e) => {
                        tx.rollback().await.unwrap();
                        failed.push(e.to_string());
                    }
                }
                together.wait().await;
                sqlx::query("DELETE FROM messages WHERE space = $1")
                    .bind(space as i64)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            failed
        }));
    }
    for space in landing {
        assert_eq!(space.await.unwrap(), Vec::<String>::new());
    }
}

/// Where a landing reads how far ids were given, it never reads further than
/// they were: it would leave ids to be given that the conversation holds.
#[tokio::test]
async fn the_last_id_given_never_goes_back_while_ids_are_given() {
    let server = TestServer::start().await;
    let last = sqlx::query_scalar::<_, Option<i64>>(moose_server::moves::LAST_ID_GIVEN);
    assert_eq!(last.fetch_one(&server.pool).await.unwrap(), None);
    // Read in the database, as often as it can: PostgreSQL shows a value
    // ahead for less than a microsecond.
    sqlx::raw_sql(
        "CREATE FUNCTION went_back(read text, times int) RETURNS bigint LANGUAGE plpgsql AS $$
         DECLARE last bigint := 0; now bigint; back bigint := 0;
         BEGIN
             FOR n IN 1..times LOOP
                 EXECUTE read INTO now;
                 IF now < last THEN back := back + 1; END IF;
                 last := now;
             END LOOP;
             RETURN back;
         END $$",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let mut giving = Vec::new();
    for _ in 0..4 {
        let pool = server.pool.clone();
        giving.push(tokio::spawn(async move {
            sqlx::raw_sql(
                "DO $$ BEGIN
                     FOR n IN 1..1500000 LOOP PERFORM nextval('messages_id_seq'); END LOOP;
                 END $$",
            )
            .execute(&pool)
            .await
            .unwrap();
        }));
    }
    let back: i64 = sqlx::query_scalar("SELECT went_back($1, 500000)")
        .bind(moose_server::moves::LAST_ID_GIVEN)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(back, 0);
    for given in giving {
        given.await.unwrap();
    }
}

/// While a landing moves the id sequence, a message waits for its id.
#[tokio::test]
async fn an_id_waits_for_a_landing_that_moves_the_sequence() {
    let server = TestServer::start().await;
    let mut tx = server.pool.begin().await.unwrap();
    let held: i64 = sqlx::query_scalar(
        "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time)
         SELECT last_value + 100, 1, 1, '\\x01', 1, '\\x', 0 FROM messages_id_seq RETURNING id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    moose_server::moves::advance_message_ids(&mut tx, 1)
        .await
        .unwrap();
    let pool = server.pool.clone();
    let mut next = tokio::spawn(async move {
        sqlx::query_scalar::<_, i64>("SELECT nextval('messages_id_seq')")
            .fetch_one(&pool)
            .await
            .unwrap()
    });
    let early = tokio::time::timeout(Duration::from_millis(500), &mut next).await;
    assert!(
        early.is_err(),
        "an id was given while a landing moves the sequence"
    );
    tx.commit().await.unwrap();
    assert!(next.await.unwrap() > held);
}

/// The old hub may ask whether a copy is complete as often as it likes: the
/// copy's log is read at most once for it. Logs that can't be read any more
/// show that none is.
#[tokio::test]
async fn asking_again_whether_a_copy_is_complete_reads_no_log() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let chat = conversation(a).await;
    let mut at_b_bob = bob_at_home(b, &chat).await;
    let copy = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    let kept = conversation(c).await;
    let mut other = at_home(b, &kept.bob, "other@b.example").await;
    let replica = until_kept(&mut other, C, kept.space, &kept.root).await;
    // Complete a moment before it is served, for which its log is read.
    while b.app.spaces.loaded(replica).await.is_none() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let ask = async |from: &TestServer, id: u64, space: u64| {
        let path = format!("/v1/peer/moves/{id}?from={space}");
        let host = Host::parse(B).unwrap();
        peer::pull::<pb::PeerMoveReady>(&from.app, &host, &path, Duration::from_secs(10), 1 << 20)
            .await
    };
    ask(a, copy, chat.space).await.unwrap();
    sqlx::query("UPDATE governance_log SET entry = '\\x00' WHERE sequence = 1")
        .execute(&b.pool)
        .await
        .unwrap();
    ask(a, copy, chat.space).await.unwrap();
    ask(c, replica, kept.space).await.unwrap();
}

/// Who a deleted copy's log named says nothing of the next conversation
/// copied under its id.
#[tokio::test]
async fn a_deleted_copys_members_do_not_answer_for_the_next_under_its_id() {
    let mut all = servers(&[A, B, C]).await;
    let c = all.pop().unwrap();
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a).await;
    let other = conversation(&c).await;
    let number_again = async |server: &TestServer, from: u64, to: u64| {
        for sql in [
            "UPDATE spaces SET id = $1 WHERE id = $2",
            "UPDATE governance_log SET space = $1 WHERE space = $2",
        ] {
            sqlx::query(sql)
                .bind(to as i64)
                .bind(from as i64)
                .execute(&server.pool)
                .await
                .unwrap();
        }
    };
    number_again(&c, other.space, chat.space).await;
    let c = c.restart_with(|_| {}).await;
    let ask = async |from: &TestServer, copy: u64| {
        let path = format!("/v1/peer/moves/{copy}?from={}", chat.space);
        let host = Host::parse(B).unwrap();
        peer::pull::<pb::PeerMoveReady>(&from.app, &host, &path, Duration::from_secs(10), 1 << 20)
            .await
    };

    // Nobody in c's conversation has an account at b by the time c asks.
    let mut at_b_other = bob_at_home(b, &other).await;
    let copy = until_ready(&mut at_b_other, C, chat.space, &other.root).await;
    sqlx::query("DELETE FROM home_accounts")
        .execute(&b.pool)
        .await
        .unwrap();
    ask(&c, copy).await.unwrap_err();
    for sql in [
        "DELETE FROM spaces WHERE id = $1",
        "DELETE FROM governance_log WHERE space = $1",
    ] {
        sqlx::query(sql)
            .bind(copy as i64)
            .execute(&b.pool)
            .await
            .unwrap();
    }

    let mut at_b_bob = bob_at_home(b, &chat).await;
    let next = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
    // As by chance, or as an earlier version gave them.
    number_again(b, next, copy).await;
    ask(a, copy).await.unwrap();
}
