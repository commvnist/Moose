//! What a space here holds, against another copy of the same conversation:
//! any member can show a conversation's log from a server of their own, so
//! a copy from there takes, dooms and replaces no file of the space
//! hosted or kept here; a conversation that moved passes its files to a
//! copy from where it moved; against real servers on real PostgreSQL
//! (COMVOIP_TEST_DATABASE_URL).

mod common;

use std::time::Duration;

use common::kept::*;
use common::*;

const A: &str = "a.example";
const B: &str = "b.example";
const C: &str = "c.example";

/// `MoveSpace` on space 0 of `client`'s server.
async fn ask_move(
    client: &mut Client,
    from: &str,
    space: u64,
    root: &[u8],
) -> Result<Reply, pb::Error> {
    client.space = 0;
    let request = Request::MoveSpace(pb::MoveSpace {
        from: from.into(),
        space,
        root_hash: root.to_vec(),
        grant: None,
    });
    client.request(request).await
}

async fn until_complete(server: &TestServer, copy: u64) {
    until("the copy being complete", || async {
        sqlx::query_scalar::<_, bool>("SELECT copied_at IS NOT NULL FROM spaces WHERE id = $1")
            .bind(copy as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap()
    })
    .await;
}

/// Waits until no copy from `from` is under way on `server`, each complete
/// or given up.
async fn until_no_copy_from(server: &TestServer, from: &str) {
    until("the copy ending", || async {
        sqlx::query_scalar::<_, bool>(
            "SELECT NOT EXISTS (SELECT 1 FROM spaces WHERE moved_from = $1 AND NOT landed
               AND NOT (replica AND copied_at IS NOT NULL))",
        )
        .bind(from)
        .fetch_one(&server.pool)
        .await
        .unwrap()
    })
    .await;
}

/// `chat`, hosted on `a` with a file, whose log now moves it to `to`'s
/// `space`, as Alice signed; the log before the move.
async fn moves_away(a: &TestServer, chat: &mut Conversation, to: &str, space: u64) -> Vec<Signed> {
    let log = chat.at_a_alice.entries().await.unwrap();
    let last = log.len() as u64 - 1;
    let moved = sign_entry(
        &chat.alice.identity,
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
    let service = a.app.spaces.get(chat.space).await.unwrap().unwrap();
    assert!(service.take_moved_away(&moved).await.unwrap());
    log
}

#[tokio::test]
async fn a_copy_from_a_members_own_server_takes_no_file_of_a_conversation_hosted_here() {
    let all = servers_with(&[A, B], |c| c.move_wait = Duration::from_secs(1)).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    stored_file(a, chat.space).await;
    let log = chat.at_a_alice.entries().await.unwrap();
    shows_as_its_own(b, chat.space, pb::SpaceKind::Group, &log).await;

    let (mut at_a_bob, _) =
        Client::login_with(a, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;
    let asked = ask_move(&mut at_a_bob, B, chat.space, &chat.root).await;
    until_no_copy_from(a, B).await;
    assert_eq!(holds_file(a).await, Some((chat.space, Some(100))));
    assert_eq!(code(&asked.unwrap_err()), ErrorCode::NotPermitted);
}

#[tokio::test]
async fn a_copy_from_a_members_own_server_takes_no_file_of_a_replica_kept_here() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    stored_file(a, chat.space).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let kept = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let log = chat.at_a_alice.entries().await.unwrap();
    shows_as_its_own(c, chat.space, pb::SpaceKind::Group, &log).await;

    let asked = keep(&mut at_b_bob, C, chat.space, &chat.root).await;
    until_no_copy_from(b, C).await;
    assert_eq!(holds_file(b).await, Some((kept, Some(100))));
    assert_eq!(code(&asked.unwrap_err()), ErrorCode::Unavailable);
}

/// The server a conversation moved to may still be pulling its files from
/// the one it left: only a copy from there, which just sent the file
/// itself, takes one over.
#[tokio::test]
async fn a_conversation_that_moved_passes_its_files_only_to_a_copy_from_where_it_moved() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    stored_file(a, chat.space).await;
    let log = moves_away(a, &mut chat, B, 9).await;
    let moved = chat.at_a_alice.entries().await.unwrap();
    shows_as_its_own(b, 9, pb::SpaceKind::Group, &moved).await;
    shows_as_its_own(c, 9, pb::SpaceKind::Group, &log).await;

    let (mut at_a_alice, _) =
        Client::login_with(a, &chat.alice, chat.alice.document_at("alice@a.example", 1)).await;
    let asked = keep(&mut at_a_alice, C, 9, &chat.root).await;
    until_no_copy_from(a, C).await;
    assert_eq!(holds_file(a).await, Some((chat.space, Some(100))));
    assert_eq!(code(&asked.unwrap_err()), ErrorCode::Unavailable);

    ask_move(&mut at_a_alice, B, 9, &chat.root).await.unwrap();
    until_complete(a, 9).await;
    assert_eq!(holds_file(a).await, Some((9, Some(100))));
    // Given up, the copy from there takes it along: b holds it.
    b.app.spaces.forget(9).await;
    until_no_copy_from(a, B).await;
    assert_eq!(holds_file(a).await, None);
}

/// An old hub that gave way to a failover holds it beside its log, which
/// names no move.
#[tokio::test]
async fn a_hub_that_gave_way_to_a_failover_passes_its_files_to_a_copy_from_the_new_hub() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    stored_file(a, chat.space).await;
    let log = chat.at_a_alice.entries().await.unwrap();
    shows_as_its_own(b, 9, pb::SpaceKind::Group, &log).await;
    let side = pb::Superseded {
        domain: B.into(),
        space: 9,
        ..Default::default()
    };
    sqlx::query("UPDATE spaces SET superseded = $2, superseded_at = now() WHERE id = $1")
        .bind(chat.space as i64)
        .bind(side.encode_to_vec())
        .execute(&a.pool)
        .await
        .unwrap();

    let (mut at_a_alice, _) =
        Client::login_with(a, &chat.alice, chat.alice.document_at("alice@a.example", 1)).await;
    let back = until_kept(&mut at_a_alice, B, 9, &chat.root).await;
    assert_eq!(holds_file(a).await, Some((back, Some(100))));
}

/// Two copies of one conversation asked for at once, from two servers:
/// one starts. Both are held at the row they would store, past whatever
/// they check before it without holding the other off.
#[tokio::test]
async fn two_copies_of_a_conversation_never_start_at_once() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    stored_file(a, chat.space).await;
    let log = chat.at_a_alice.entries().await.unwrap();
    shows_as_its_own(c, 9, pb::SpaceKind::Group, &log).await;
    let mut one = at_home(b, &chat.bob, "bob@b.example").await;
    let (mut other, _) =
        Client::login_with(b, &chat.bob, chat.bob.document_at("bob@b.example", 1)).await;

    let mut held = b.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE spaces IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let release = async {
        until("both copies waiting", || async {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock'
                   AND (query LIKE 'INSERT INTO spaces%' OR query LIKE '%advisory_xact_lock%')",
            )
            .fetch_one(&b.pool)
            .await
            .unwrap()
                == 2
        })
        .await;
        held.commit().await.unwrap();
    };
    let (from_a, from_c, ()) = tokio::join!(
        keep(&mut one, A, chat.space, &chat.root),
        keep(&mut other, C, 9, &chat.root),
        release
    );
    let copies: i64 = sqlx::query_scalar("SELECT count(*) FROM spaces")
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert_eq!(copies, 1, "{from_a:?} {from_c:?}");
    assert!(from_a.is_ok() != from_c.is_ok(), "{from_a:?} {from_c:?}");
}

/// A copy started before copies beside a space of the same conversation
/// were refused, as an earlier version of this server left one: it takes no
/// file, and given up, leaves the space those it took then; whether that
/// space is hosted here or moved to another server than the copy's hub.
#[tokio::test]
async fn a_copy_left_beside_another_space_takes_and_dooms_none_of_its_files() {
    for moved in [false, true] {
        let all = servers(&[A, B]).await;
        let (a, b) = (&all[0], &all[1]);
        let mut chat = conversation(a, pb::SpaceKind::Group).await;
        stored_file(a, chat.space).await;
        let log = if moved {
            moves_away(a, &mut chat, C, 9).await
        } else {
            chat.at_a_alice.entries().await.unwrap()
        };
        let copy = resumed_copy(a, b, &chat, &log).await;
        assert_eq!(
            holds_file(a).await,
            Some((chat.space, Some(100))),
            "beside one that moved: {moved}"
        );

        sqlx::query("UPDATE blobs SET space = $1")
            .bind(copy as i64)
            .execute(&a.pool)
            .await
            .unwrap();
        // Its hub answers no more for it, so it is given up.
        b.app.spaces.forget(9).await;
        until_no_copy_from(a, B).await;
        assert_eq!(
            holds_file(a).await,
            Some((chat.space, Some(100))),
            "beside one that moved: {moved}"
        );
    }
}

/// A copy on `a` of `chat`, whose `log` `b` shows as its space 9, its
/// copier stopped once it had stored the log; resumed, and complete.
async fn resumed_copy(a: &TestServer, b: &TestServer, chat: &Conversation, log: &[Signed]) -> u64 {
    shows_as_its_own(b, 9, pb::SpaceKind::Group, log).await;
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         VALUES (9, $1, 1, false, $2, 9, $3)",
    )
    .bind(chat.alice.id().as_bytes().as_slice())
    .bind(B)
    .bind(&chat.root)
    .execute(&a.pool)
    .await
    .unwrap();
    store_log(a, 9, log).await;
    comvoip_server::moves::sweep(&a.app).await.unwrap();
    until_complete(a, 9).await;
    9
}

/// Two conversations' copies given the same file id at once, as a hostile
/// hub can list any: the file holds the bytes of the one that has it.
#[tokio::test]
async fn copies_given_one_file_id_at_once_never_mix_their_bytes() {
    let all = servers(&[A]).await;
    let a = &all[0];
    for space in [21i64, 22] {
        sqlx::query("INSERT INTO spaces (id, creator, kind) VALUES ($1, $2, 1)")
            .bind(space)
            .bind([1u8; 32].as_slice())
            .execute(&a.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
             VALUES (100, $1, 5, '\\x01', 2, '\\x01', 1700000000, false)",
        )
        .bind(space)
        .execute(&a.pool)
        .await
        .unwrap();
    }
    let listed = pb::PeerBlob {
        id: vec![7; 16],
        channel: 5,
        uploader: vec![7; 32],
        size: 4,
        read_hash: vec![7; 32],
        message: 100,
        attached_at: 1_700_000_001,
        created_at: 1_700_000_000,
    };
    // Each in turn has written the bytes it was sent, and waits for the
    // total, the first ahead of the second.
    let mut held = a.pool.begin().await.unwrap();
    sqlx::query("SELECT bytes FROM media_usage FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let mut copies = Vec::new();
    for (waiting, space) in [(1i64, 21u8), (2, 22)] {
        let (app, listed) = (a.app.clone(), listed.clone());
        copies.push(tokio::spawn(async move {
            app.media
                .store_copy(space.into(), &listed, &[space; 4], None)
                .await
                .unwrap()
        }));
        until("the copy waiting", || async {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock'
                   AND query LIKE 'SELECT bytes FROM media_usage%'",
            )
            .fetch_one(&a.pool)
            .await
            .unwrap()
                >= waiting
        })
        .await;
    }
    held.commit().await.unwrap();
    for copy in copies {
        assert!(copy.await.unwrap());
    }
    let (space, _) = holds_file(a).await.unwrap();
    assert_eq!(std::fs::read(file_of(a)).unwrap(), [space as u8; 4]);
}
