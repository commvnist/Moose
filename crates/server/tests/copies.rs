//! What a space here holds, against copies of the same conversation or of
//! another from elsewhere: any member can show a conversation's log, and
//! list any file's id, from a server of their own, so a copy from there
//! takes, dooms and replaces no file of a space hosted or kept here, and
//! keeps out neither a copy from elsewhere nor its files; a conversation
//! that moved passes its files to a copy from where it moved; against real servers on real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL).

mod common;

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::kept::*;
use common::*;
use moose_core::address::Host;
use moose_server::doors::Give;
use moose_server::media::CopiedFile;
use moose_server::peer;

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

/// As if `server` had deleted `space`.
async fn no_longer_holds(server: &TestServer, space: u64) {
    sqlx::query("DELETE FROM spaces WHERE id = $1")
        .bind(space as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    server.app.spaces.forget(space).await;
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
    ask_move(&mut at_a_bob, B, chat.space, &chat.root)
        .await
        .unwrap();
    until_no_copy_from(a, B).await;
    assert_eq!(holds_file(a).await, Some((chat.space, Some(100))));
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

    until_kept(&mut at_b_bob, C, chat.space, &chat.root).await;
    assert_eq!(holds_file(b).await, Some((kept, Some(100))));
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
    until_kept(&mut at_a_alice, C, 9, &chat.root).await;
    assert_eq!(holds_file(a).await, Some((chat.space, Some(100))));

    let back = until_ready(&mut at_a_alice, B, 9, &chat.root).await;
    assert_eq!(holds_file(a).await, Some((back, Some(100))));
    // Given up, the copy from there takes it along: b holds it.
    no_longer_holds(b, 9).await;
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

/// A file an earlier version of this server let a copy take from another
/// space of the same conversation goes back to that space once the copy is
/// given up, whether it is hosted here or moved to another server than the
/// copy's hub; one the copy brought itself goes with it, though its message
/// has the id of one that space holds.
#[tokio::test]
async fn a_copy_given_up_leaves_another_space_only_the_files_it_took_from_there() {
    for (moved, took) in [(false, true), (true, true), (false, false)] {
        let all = servers(&[A, B]).await;
        let (a, b) = (&all[0], &all[1]);
        let mut chat = conversation(a, pb::SpaceKind::Group).await;
        stored_file(a, chat.space).await;
        let log = if moved {
            moves_away(a, &mut chat, C, 9).await
        } else {
            chat.at_a_alice.entries().await.unwrap()
        };
        shows_as_its_own(b, 9, pb::SpaceKind::Group, &log).await;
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
        store_log(a, 9, &log).await;
        if took {
            sqlx::query(
                "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
                 SELECT id, 9, channel, sender_device, epoch, envelope, server_time, control
                 FROM messages WHERE space = $1",
            )
            .bind(chat.space as i64)
            .execute(&a.pool)
            .await
            .unwrap();
            sqlx::query("UPDATE blobs SET space = 9")
                .execute(&a.pool)
                .await
                .unwrap();
        } else {
            // The conversation here never had the file.
            sqlx::query("DELETE FROM blobs")
                .execute(&a.pool)
                .await
                .unwrap();
            std::fs::remove_file(file_of(a)).unwrap();
        }
        moose_server::moves::sweep(&a.app).await.unwrap();
        until_complete(a, 9).await;
        assert_eq!(holds_file(a).await, Some((9, Some(100))));

        // Its hub answers no more for it, so it is given up.
        no_longer_holds(b, 9).await;
        until_no_copy_from(a, B).await;
        assert_eq!(
            holds_file(a).await,
            took.then_some((chat.space, Some(100))),
            "moved: {moved}, took: {took}"
        );
    }
}

/// A hub from before 0.10 says who sent each message of a conversation and
/// each file: a copy keeps neither, and every message, also where two from
/// different devices come to one send id.
#[tokio::test]
async fn a_copy_keeps_no_sender_its_hub_names() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let secret = pb::Deletions {
        deletions: vec![pb::Deletion {
            id: 1,
            secret: vec![1; 32],
        }],
    };
    let tag = Some(vec![4u8; 32]);
    // Id, device, whether it is a control message, tag, what it deletes.
    let rows = [
        (101i64, 1u8, false, tag.clone(), None),
        (102, 2, false, tag.clone(), None),
        (103, 1, true, None, None),
        (104, 1, false, None, Some(secret.encode_to_vec())),
        (105, 1, false, None, None),
    ];
    for (id, device, control, tag, deletes) in rows {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control,
                                   send_id, delete_tag, deletes)
             VALUES ($1, $2, $3, $4, 0, '\\x01', 1700000000, $5, $6, $7, $8)",
        )
        .bind(id)
        .bind(chat.space as i64)
        .bind(chat.channel as i64)
        .bind(vec![device; 32])
        .bind(control)
        .bind(vec![if id < 103 { 7u8 } else { id as u8 }; 16])
        .bind(tag)
        .bind(deletes)
        .execute(&a.pool)
        .await
        .unwrap();
    }
    stored_traffic(a, chat.space, 90, 8).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let copy = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let kept: Vec<(i64, Vec<u8>, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT id, sender_device, send_id FROM messages WHERE space = $1 AND id > 100 ORDER BY id",
    )
    .bind(copy as i64)
    .fetch_all(&b.pool)
    .await
    .unwrap();
    // As the hub makes them itself for a message it stores with no sender.
    let sealed = |id: u8, tag: &[u8]| {
        let all = [b"moose.v1 sealed-send-id", &[id; 16][..], tag].concat();
        Some(<sha2::Sha256 as sha2::Digest>::digest(all)[..16].to_vec())
    };
    assert_eq!(
        kept,
        [
            (101, vec![], sealed(7, &[4; 32])),
            (102, vec![], None),
            (103, vec![], sealed(103, &[])),
            (104, vec![], sealed(104, &[])),
            (105, vec![1; 32], Some(vec![105; 16])),
        ]
    );
    let uploader = "SELECT uploader FROM blobs WHERE space = $1";
    for (server, space, kept) in [(a, chat.space, vec![8; 32]), (b, copy, vec![])] {
        let uploader: Vec<u8> = sqlx::query_scalar(uploader)
            .bind(space as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
        assert_eq!(uploader, kept);
    }
}

/// A copy keeps what its hub keeps for as long, and nothing of a message
/// whose time is over, though a hub that doesn't delete it still gives it.
#[tokio::test]
async fn a_copy_keeps_each_message_as_long_as_its_sender_said() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    // Message 90 carries a file.
    stored_traffic(a, chat.space, 90, 8).await;
    // The hub's own sweep, 5 seconds after its start, would delete them there.
    let now = moose_server::gateway::now_seconds();
    let hold = serde_json::json!({ "by": 9, "on": now, "ran": 0 });
    let held = serde_json::json!({ "at": now, "disappearing": hold, "rest": hold });
    moose_server::db::set_setting(
        &a.pool,
        moose_server::expiry::CLOCK,
        &serde_json::to_vec(&held).unwrap(),
    )
    .await
    .unwrap();
    let hour = i64::try_from(now / 3600 * 3600).unwrap();
    sqlx::query("UPDATE messages SET expires_at = $1 WHERE id = 90")
        .bind(hour)
        .execute(&a.pool)
        .await
        .unwrap();
    // Id, the thread it is in, when it goes: a root with a reply, an edit
    // made in its message's last hour, a message for a year.
    let year = hour + 31_536_000 + 3600;
    let rows = [
        (101i64, 0i64, Some(hour)),
        (102, 101, None),
        (103, 0, Some(hour + 3600)),
        (104, 0, Some(year)),
    ];
    for (id, thread, expires_at) in rows {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control,
                                   send_id, thread, expires_at)
             VALUES ($1, $2, $3, '', 0, '\\x01', $4, false, decode(repeat('07', 15), 'hex') || $7, $5, $6)",
        )
        .bind(id)
        .bind(chat.space as i64)
        .bind(chat.channel as i64)
        .bind(hour - 60)
        .bind(thread)
        .bind(expires_at)
        .bind(vec![id as u8])
        .execute(&a.pool)
        .await
        .unwrap();
    }
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let copy = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    let held = async || -> Vec<(i64, bool, bool, Option<i64>)> {
        sqlx::query_as(
            "SELECT id, envelope = '', deleted_hash = sha256('\\x01'), expires_at FROM messages
             WHERE space = $1 AND id > 100 ORDER BY id",
        )
        .bind(copy as i64)
        .fetch_all(&b.pool)
        .await
        .unwrap()
        .into_iter()
        .map(
            |(id, empty, marked, at): (i64, bool, Option<bool>, Option<i64>)| {
                (id, empty, marked.unwrap_or(false), at)
            },
        )
        .collect()
    };
    let kept = [
        (101, true, true, Some(hour)),
        (102, false, false, None),
        (103, false, false, Some(hour + 3600)),
        (104, false, false, Some(year)),
    ];
    assert_eq!(held().await, kept);
    let of = |sql: &'static str| {
        sqlx::query_scalar::<_, i64>(sql)
            .bind(copy as i64)
            .fetch_one(&b.pool)
    };
    let files = of("SELECT count(*) FROM blobs WHERE space = $1").await;
    assert_eq!(files.unwrap(), 0, "a file nobody can open");
    let marks = of("SELECT count(*) FROM deleted_sends WHERE space = $1").await;
    assert_eq!(marks.unwrap(), 2, "sent again, they would be stored again");

    // The copy's own sweep clears them, but for the root of a thread.
    sqlx::query("UPDATE messages SET expires_at = $1 WHERE space = $2 AND id = 103")
        .bind(hour)
        .bind(copy as i64)
        .execute(&b.pool)
        .await
        .unwrap();
    let now = moose_server::gateway::now_seconds();
    moose_server::expiry::sweep(&b.app, now).await.unwrap();
    assert_eq!(held().await, [kept[0], kept[1], kept[3]]);
    let first = of("SELECT min(id) FROM messages WHERE space = $1").await;
    assert_eq!(first.unwrap(), 91);
}

/// `MoveSpace` until the copy is complete; its id.
async fn until_ready(client: &mut Client, from: &str, space: u64, root: &[u8]) -> u64 {
    let started = std::time::Instant::now();
    loop {
        match ask_move(client, from, space, root).await.unwrap() {
            Reply::MoveState(s) if s.state == pb::move_state::State::Ready as i32 => {
                return s.space;
            }
            other => assert!(
                started.elapsed() < Duration::from_secs(30),
                "the copy wasn't complete within 30 seconds: {other:?}"
            ),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Two conversations' hubs, or two that each claim to be one
/// conversation's, can list one file id: whichever this server copied
/// first, each keeps its own file. The one moved here serves its own to
/// its members and to other servers, and still does once the other is gone.
#[tokio::test]
async fn a_conversation_moves_with_its_file_where_another_copy_holds_the_id() {
    for same in [true, false] {
        let all = servers(&[A, B, C]).await;
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        let mut chat = conversation(a, pb::SpaceKind::Group).await;
        stored_file(a, chat.space).await;
        let (space, root) = if same {
            let log = chat.at_a_alice.entries().await.unwrap();
            shows_as_its_own(c, 9, pb::SpaceKind::Group, &log).await;
            (9, chat.root.clone())
        } else {
            let mut other = conversation(c, pb::SpaceKind::Group).await;
            let client = &mut other.at_a_alice;
            // The stored file's channel, 5, is in the log: each server's
            // sweep at start deletes the messages of one that isn't, once
            // the log is past it.
            for name in ["more", "files"] {
                let text = Change::CreateChannel(pb::CreateChannel {
                    kind: pb::ChannelKind::Text.into(),
                    name: name.into(),
                    ..Default::default()
                });
                let entry = client.entry(&other.alice.identity, text).await;
                assert!(client.submit(entry).await.unwrap().sequence <= 5);
            }
            join_by_invite(c, client, &other.alice, &chat.bob, "bob@b.example").await;
            stored_file(c, other.space).await;
            (other.space, other.root)
        };
        let secret = b"secret";
        for (server, bytes) in [(a, b"true"), (c, b"fake")] {
            std::fs::write(file_of(server), bytes).unwrap();
            sqlx::query("UPDATE blobs SET read_hash = $1")
                .bind(moose_core::attachment::read_hash(secret).as_slice())
                .execute(&server.pool)
                .await
                .unwrap();
        }
        let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
        let first = until_kept(&mut at_b_bob, C, space, &root).await;

        let id = until_ready(&mut at_b_bob, A, chat.space, &chat.root).await;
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
        until("the move landing", || async {
            sqlx::query_scalar::<_, bool>("SELECT landed FROM spaces WHERE id = $1")
                .bind(id as i64)
                .fetch_one(&b.pool)
                .await
                .unwrap()
        })
        .await;
        assert_eq!(holds_file(b).await, Some((first, Some(100))));
        for gone in [false, true] {
            if gone {
                sqlx::query("DELETE FROM messages WHERE space = $1")
                    .bind(first as i64)
                    .execute(&b.pool)
                    .await
                    .unwrap();
                assert_eq!(holds_file(b).await, None);
            }
            let read = reqwest::Client::new()
                .get(format!("http://{}/v1/media/{}", b.addr, "07".repeat(16)))
                .bearer_auth(URL_SAFE_NO_PAD.encode(secret))
                .send()
                .await
                .unwrap();
            assert_eq!(read.bytes().await.unwrap(), b"true"[..], "gone: {gone}");
            let host = Host::parse(B).unwrap();
            let wait = Duration::from_secs(10);
            let path = format!("/v1/peer/spaces/{id}/messages?after=0");
            let page: pb::PeerMessages = peer::pull(&a.app, &host, &path, wait, 1 << 20)
                .await
                .unwrap();
            assert_eq!(page.blobs.len(), 1);
            assert_eq!(page.blobs[0].id, [7; 16]);
            let path = format!("/v1/peer/spaces/{id}/blobs/{}", "07".repeat(16));
            let copied = peer::pull_bytes(&a.app, &host, &path, Give::Nothing, None, wait, 4).await;
            assert_eq!(copied.unwrap(), b"true", "gone: {gone}");
        }
    }
}

/// A space founded here with a conversation's own founding entry, as its
/// founder can submit it again, keeps out no copy from its hub.
#[tokio::test]
async fn the_same_founding_entry_submitted_here_keeps_out_no_copy() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let mut at_b_alice = at_home(b, &chat.alice, "alice@a.example").await;
    let founding = chat.at_a_alice.entries().await.unwrap().remove(0);
    let again = at_b_alice.create_space(pb::SpaceKind::Group).await.unwrap();
    at_b_alice.open_space(again).await.unwrap();
    at_b_alice.submit(founding).await.unwrap();

    until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
}

/// The id a file is kept under beside another's is this server's alone: a
/// hub that learnt the one a server of its own gives the same space and
/// file, and lists that too, leaves the file its place.
#[tokio::test]
async fn no_hub_can_tell_the_id_a_file_is_kept_under_beside_anothers() {
    let all = servers(&[A, C]).await;
    let mut listed = pb::PeerBlob {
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
    let mut learnt = Vec::new();
    for server in [&all[1], &all[0]] {
        for space in [21i64, 22] {
            sqlx::query("INSERT INTO spaces (id, creator, kind) VALUES ($1, $2, 1)")
                .bind(space)
                .bind([1u8; 32].as_slice())
                .execute(&server.pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
                 VALUES (100, $1, 5, '\\x01', 2, '\\x01', 1700000000, false)",
            )
            .bind(space)
            .execute(&server.pool)
            .await
            .unwrap();
        }
        for id in [vec![7; 16]].into_iter().chain(learnt.clone()) {
            listed.id = id;
            bring(server, 21, &listed, &[21; 4]).await;
        }
        listed.id = vec![7; 16];
        bring(server, 22, &listed, &[22; 4]).await;
        learnt = sqlx::query_scalar("SELECT id FROM blobs WHERE space = 22")
            .fetch_all(&server.pool)
            .await
            .unwrap();
        assert_eq!(learnt.len(), 1, "the file has no place of its own");
    }
}

/// Two conversations' copies given the same file id at once: each file
/// holds the bytes its own copy was sent.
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
        release: Vec::new(),
        list: false,
    };
    for space in [21, 22] {
        note(a, space, &listed).await;
    }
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
        let part = app.media.copy_part(&listed.id, space.into());
        std::fs::write(&part, [space; 4]).unwrap();
        copies.push(tokio::spawn(async move {
            app.media
                .store_copy(space.into(), &listed, &part, None)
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
        assert_eq!(copy.await.unwrap(), CopiedFile::Stored);
    }
    let (space, _) = holds_file(a).await.unwrap();
    assert_eq!(std::fs::read(file_of(a)).unwrap(), [space as u8; 4]);
    for space in [21, 22] {
        let served = a
            .app
            .media
            .serve_copy(space, [7; 16], &Default::default())
            .await
            .into_body();
        let bytes = axum::body::to_bytes(served, 4).await.unwrap();
        assert_eq!(bytes, [space as u8; 4][..]);
    }
}

/// Reads from `server`'s database how many files its spaces' messages hold.
async fn files_held(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM blobs WHERE complete AND message IS NOT NULL")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// A copy stopped between a message and its file (a restart, an error)
/// goes on with the file, though what it stored says it has the message.
#[tokio::test]
async fn a_copy_stopped_at_a_file_goes_on_with_it() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    stored_file(a, chat.space).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    for stop in [
        "CREATE FUNCTION stop() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN RAISE EXCEPTION 'stopped'; END $$",
        "CREATE TRIGGER stop BEFORE INSERT OR UPDATE ON blobs FOR EACH ROW
         WHEN (NEW.complete) EXECUTE FUNCTION stop()",
    ] {
        sqlx::query(stop).execute(&b.pool).await.unwrap();
    }
    ask_move(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap();
    until("the copier stopping", || async {
        b.app.copies.free_places() == moose_server::moves::COPIES_AT_ONCE
    })
    .await;

    for resumed in [
        "DROP TRIGGER stop ON blobs",
        "UPDATE spaces SET progress_at = NULL",
    ] {
        sqlx::query(resumed).execute(&b.pool).await.unwrap();
    }
    moose_server::moves::sweep(&b.app).await.unwrap();
    let copy: i64 = sqlx::query_scalar("SELECT id FROM spaces")
        .fetch_one(&b.pool)
        .await
        .unwrap();
    until_complete(b, copy as u64).await;
    assert_eq!(holds_file(b).await, Some((copy as u64, Some(100))));
}

/// A replica goes on past a file its server has no room for, and
/// the conversation moves there only once it has the file too: the old hub
/// deletes its own a week later.
#[tokio::test]
async fn a_replica_that_lacks_a_file_takes_no_move_before_it_has_it() {
    let all = servers_with(&[A, B], |c| c.recount_every = Duration::from_secs(1)).await;
    let (a, b) = (&all[0], &all[1]);
    let mut chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let at_b = until_kept(&mut at_b_bob, A, chat.space, &chat.root).await;
    // Its 4 bytes fit in the cap, but not in what one server's copies may
    // take of the 6 bytes left.
    sqlx::query("UPDATE media_usage SET bytes = 19999999994")
        .execute(&b.pool)
        .await
        .unwrap();
    stored_file(a, chat.space).await;
    until("the replica's later messages", || async {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM messages WHERE id > 100)")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;

    let asked = ask_move(&mut at_b_bob, A, chat.space, &chat.root).await;
    assert_eq!(code(&asked.unwrap_err()), ErrorCode::Unavailable);
    let base_sequence = chat.at_a_alice.head().await.sequence;
    let moved = Change::HubMove(pb::HubMove {
        space: at_b,
        to_domain: B.into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence,
        reachability: vec![],
    });
    let moved = chat.at_a_alice.entry(&chat.alice.identity, moved).await;
    let early = chat.at_a_alice.submit(moved.clone()).await;
    early.expect_err("the old hub took a move to a copy that lacks a file");
    assert_eq!(files_held(b).await, 0);

    sqlx::query("UPDATE media_usage SET bytes = 0")
        .execute(&b.pool)
        .await
        .unwrap();
    until("the file being fetched", || async {
        files_held(b).await == 1
    })
    .await;
    chat.at_a_alice.submit(moved).await.unwrap();
    assert_eq!(holds_file(b).await, Some((at_b, Some(100))));
}

/// A copy is its asker's, never charged to another member who has an
/// account here; and since anyone can sign in with a new identity, all
/// those without an account share one bound, which holds no one else back.
#[tokio::test]
async fn copies_asked_for_without_an_account_are_bounded_together_and_charged_to_no_one_else() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    at_home(b, &chat.bob, "bob@b.example").await;
    let document = chat.alice.document_at("alice@a.example", 1);
    let (mut at_b_alice, _) = Client::login_with(b, &chat.alice, document).await;
    ask_move(&mut at_b_alice, A, chat.space, &chat.root)
        .await
        .unwrap();
    let charged: Vec<Vec<u8>> = sqlx::query_scalar("SELECT creator FROM spaces")
        .fetch_all(&b.pool)
        .await
        .unwrap();
    assert_eq!(charged, [chat.alice.id().as_bytes().to_vec()]);

    let other = conversation(c, pb::SpaceKind::Group).await;
    let document = other.alice.document_at("alice@a.example", 1);
    let (mut at_b_other, _) = Client::login_with(b, &other.alice, document).await;

    // 100 others' copies on their way from servers of their own.
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root, progress_at)
         SELECT n, sha256(int8send(n)), 1, false, n || '.example', n, sha256(int8send(n)), now()
         FROM generate_series(1, 100) n",
    )
    .execute(&b.pool)
    .await
    .unwrap();
    let refused = ask_move(&mut at_b_other, C, other.space, &other.root).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::RateLimited);
    sqlx::query("DELETE FROM spaces WHERE moved_from <> $1")
        .bind(A)
        .execute(&b.pool)
        .await
        .unwrap();

    // 500 others' copies from one server, each of another identity whose
    // document isn't kept here, as past the first new people of a site.
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         SELECT n, sha256(int8send(n)), 1, true, 'c.example', n, sha256(int8send(n))
         FROM generate_series(1, 500) n",
    )
    .execute(&b.pool)
    .await
    .unwrap();
    let document = other.bob.document_at("bob@b.example", 1);
    let (mut at_b_bob, _) = Client::login_with(b, &other.bob, document).await;
    make_home_account(b, &other.bob, "other").await;
    let refused = ask_move(&mut at_b_other, C, other.space, &other.root).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::RateLimited);
    ask_move(&mut at_b_bob, C, other.space, &other.root)
        .await
        .unwrap();
}

/// A copy someone without an account here asked for becomes a member's once
/// they ask for it too: one who is in the conversation, and has no other
/// under way.
#[tokio::test]
async fn a_visitors_copy_becomes_the_members_who_asks_for_it_too() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut at_b_bob = at_home(b, &chat.bob, "bob@b.example").await;
    let eve = Person::new();
    let mut at_b_eve = at_home(b, &eve, "eve@b.example").await;
    let document = chat.alice.document_at("alice@a.example", 1);
    let (mut at_b_alice, _) = Client::login_with(b, &chat.alice, document).await;
    ask_move(&mut at_b_alice, A, chat.space, &chat.root)
        .await
        .unwrap();
    let charged = async || {
        sqlx::query_scalar::<_, Vec<u8>>("SELECT creator FROM spaces WHERE moved_from = $1")
            .bind(A)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    };
    let (alice, bob) = (chat.alice.id(), chat.bob.id());

    ask_move(&mut at_b_eve, A, chat.space, &chat.root)
        .await
        .unwrap();
    assert_eq!(charged().await, alice.as_bytes());

    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
         VALUES (70, $1, 1, false, 'other.example', 1, $2)",
    )
    .bind(bob.as_bytes().as_slice())
    .bind([7u8; 32].as_slice())
    .execute(&b.pool)
    .await
    .unwrap();
    ask_move(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap();
    assert_eq!(charged().await, alice.as_bytes());

    sqlx::query("DELETE FROM spaces WHERE id = 70")
        .execute(&b.pool)
        .await
        .unwrap();
    ask_move(&mut at_b_bob, A, chat.space, &chat.root)
        .await
        .unwrap();
    assert_eq!(charged().await, bob.as_bytes());
}

/// Two conversations here hold a file of one id: each is read by the
/// conversation the app names, also after the server's own key changed, and
/// looking for files that aren't here is limited per network, reading those
/// that are isn't.
#[tokio::test]
async fn a_file_is_read_from_the_conversation_the_app_names() {
    let mut all = servers(&[A]).await;
    let a = &all[0];
    let listed = pb::PeerBlob {
        id: vec![7; 16],
        channel: 5,
        uploader: vec![7; 32],
        size: 4,
        read_hash: moose_core::attachment::read_hash(b"secret").to_vec(),
        message: 100,
        attached_at: 1_700_000_001,
        created_at: 1_700_000_000,
        release: Vec::new(),
        list: false,
    };
    for space in [21u8, 22] {
        sqlx::query(
            "INSERT INTO spaces (id, creator, kind, landed, moved_from, moved_space, moved_root)
             VALUES ($1, $2, 1, true, 'b.example', $1, $3)",
        )
        .bind(i64::from(space))
        .bind(Person::new().id().as_bytes().as_slice())
        .bind([space; 32].as_slice())
        .execute(&a.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
             VALUES (100, $1, 5, '\\x01', 2, '\\x01', 1700000000, false)",
        )
        .bind(i64::from(space))
        .execute(&a.pool)
        .await
        .unwrap();
        bring(a, space.into(), &listed, &[space; 4]).await;
    }
    let read = async |at: SocketAddr, path: String| {
        reqwest::Client::new()
            .get(format!("http://{at}/v1/media/{path}"))
            .bearer_auth(URL_SAFE_NO_PAD.encode(b"secret"))
            .send()
            .await
            .unwrap()
    };
    let file = "07".repeat(16);
    for rekeyed in [false, true] {
        if rekeyed {
            let server = all.remove(0);
            sqlx::query("DELETE FROM server_key")
                .execute(&server.pool)
                .await
                .unwrap();
            let files = server.app.config.media_dir.clone();
            let server = server
                .restart_with(|c| {
                    for file in std::fs::read_dir(&files).unwrap() {
                        let file = file.unwrap();
                        std::fs::copy(file.path(), c.media_dir.join(file.file_name())).unwrap();
                    }
                })
                .await;
            all.push(server);
        }
        for space in [21u8, 22] {
            let named = read(all[0].addr, format!("{file}?space={space}")).await;
            assert_eq!(named.bytes().await.unwrap(), [space; 4][..], "{rekeyed}");
        }
    }

    // One after another: many at once would use the allowance up for as
    // long as they take, even if none were charged for.
    let mut asked = 1;
    while read(all[0].addr, "08".repeat(16)).await.status() != 429 {
        asked += 1;
        assert!(asked <= 200, "200 files that aren't here were looked for");
    }
    let named = read(all[0].addr, format!("{file}?space=22")).await;
    assert_eq!(named.status(), 200);
}
