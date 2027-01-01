//! Messages that disappear: how long the server keeps its copy of each, as
//! its sender says, against a real PostgreSQL (MOOSE_TEST_DATABASE_URL, as
//! for the gateway tests).

mod common;

use common::*;
use moose_core::community::entry_hash;
use moose_server::community::Failure;
use moose_server::expiry;
use moose_server::gateway::now_seconds;

const DAY: u32 = 86_400;

/// Alice's client in the community she founded, or in a conversation of
/// hers, with a channel of it and that channel's epoch.
async fn chat(conversation: bool) -> (TestServer, Person, Client, u64, u64) {
    let (server, alice, mut a) = founded().await;
    if conversation {
        found(&server, &alice, &mut a).await;
    }
    let create = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = a.entry(&alice.identity, create).await;
    let channel = a.submit(entry).await.unwrap().sequence;
    let epoch = start_group(&mut a, &alice, channel).await;
    (server, alice, a, channel, epoch)
}

async fn found(server: &TestServer, alice: &Person, a: &mut Client) {
    make_home_account(server, alice, "alice").await;
    let space = a.create_space(pb::SpaceKind::Group).await.unwrap();
    assert!(a.open_space(space).await.unwrap().message_timer);
    a.submit(found_conversation(alice, pb::SpaceKind::Group))
        .await
        .unwrap();
}

async fn sent(client: &mut Client, m: &pb::SendMessage) -> Result<pb::MessageAccepted, pb::Error> {
    match client.request(Request::SendMessage(m.clone())).await? {
        Reply::MessageAccepted(accepted) => Ok(accepted),
        other => panic!("unexpected reply {other:?}"),
    }
}

/// What is stored under `id`: its envelope, whether it is marked deleted,
/// and when it goes.
async fn stored(server: &TestServer, id: u64) -> Option<(Vec<u8>, bool, Option<i64>)> {
    sqlx::query_as(
        "SELECT envelope, deleted_hash IS NOT NULL, expires_at FROM messages WHERE id = $1",
    )
    .bind(id as i64)
    .fetch_optional(&server.pool)
    .await
    .unwrap()
}

/// The channel's messages as a device reads them, oldest first.
async fn read(client: &mut Client, channel: u64, deleted_roots: bool) -> Vec<(u64, Vec<u8>)> {
    let history = Request::GetHistory(pb::GetHistory {
        channel,
        deleted_roots,
        ..Default::default()
    });
    let Reply::Messages(page) = client.request(history).await.unwrap() else {
        panic!("no history")
    };
    let mut read: Vec<_> = page
        .messages
        .into_iter()
        .map(|m| (m.id, m.envelope))
        .collect();
    read.sort();
    read
}

#[tokio::test]
async fn messages_go_from_the_server_when_their_time_is_over_and_no_others() {
    let (server, _, mut a, channel, epoch) = chat(false).await;
    let of = |n: u8, disappears_after| pb::SendMessage {
        channel,
        epoch,
        envelope: vec![n; 32],
        send_id: vec![n; 16],
        delete_tag: moose_core::deletion::tag(&[n; 32]).to_vec(),
        disappears_after,
        ..Default::default()
    };
    let upload = pb::CreateUpload {
        channel,
        size: 4,
        read_hash: vec![1; 32],
        payment: None,
        set: Vec::new(),
        list: false,
    };
    let Reply::UploadReady(ready) = a.request(Request::CreateUpload(upload)).await.unwrap() else {
        panic!("no upload")
    };
    sqlx::query("UPDATE blobs SET complete = true")
        .execute(&server.pool)
        .await
        .unwrap();

    let with_file = pb::SendMessage {
        attachments: vec![ready.blob],
        ..of(1, Some(DAY))
    };
    let timed = sent(&mut a, &with_file).await.unwrap();
    let root = sent(&mut a, &of(2, Some(DAY))).await.unwrap().id;
    let plain = sent(&mut a, &of(3, Some(0))).await.unwrap().id;
    // An app from before 0.10 states nothing.
    let older = sent(&mut a, &of(4, None)).await.unwrap().id;
    // What is left of a message, for an edit of it.
    let edit = sent(&mut a, &of(5, Some(1))).await.unwrap();
    let keys = pb::SendMessage {
        control: true,
        ..of(6, Some(DAY))
    };
    let keys = sent(&mut a, &keys).await.unwrap().id;
    let reply = pb::SendMessage {
        thread: root,
        ..of(7, Some(0))
    };
    let reply = sent(&mut a, &reply).await.unwrap().id;
    let too_long = of(8, Some(expiry::LONGEST_SECONDS + 1));
    let refused = sent(&mut a, &too_long).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Malformed);

    // At the first full hour that isn't too early.
    for (m, after) in [(&timed, DAY), (&edit, 1)] {
        let at = stored(&server, m.id).await.unwrap().2.unwrap() as u64;
        let exact = m.server_time + u64::from(after);
        assert!(at.is_multiple_of(3600) && (exact..exact + 3600).contains(&at));
    }
    for id in [plain, older, keys, reply] {
        assert_eq!(stored(&server, id).await.unwrap().2, None);
    }

    // Not a second before.
    let before = read(&mut a, channel, false).await;
    expiry::sweep(&server.app, now_seconds()).await.unwrap();
    assert_eq!(read(&mut a, channel, false).await, before);

    sqlx::query("UPDATE messages SET expires_at = $1 WHERE expires_at IS NOT NULL")
        .bind(now_seconds() as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    // The server's own first sweep, 5 s after its start, may have them in hand:
    // this one then leaves them to it.
    let from = std::time::Instant::now();
    loop {
        expiry::sweep(&server.app, now_seconds()).await.unwrap();
        if stored(&server, timed.id).await.is_none()
            && stored(&server, edit.id).await.is_none()
            && stored(&server, root).await.unwrap().0.is_empty()
        {
            break;
        }
        assert!(from.elapsed().as_secs() < 60, "they are still there");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let left = [plain, older, keys].map(|id| {
        before
            .iter()
            .find(|(b, _)| *b == id)
            .expect("read before")
            .clone()
    });
    assert_eq!(read(&mut a, channel, false).await, left);
    // The root's place stays for the reply, with nothing it said.
    assert!(
        read(&mut a, channel, true)
            .await
            .contains(&(root, Vec::new()))
    );
    assert_eq!(stored(&server, root).await.unwrap().0, Vec::<u8>::new());
    // Its file goes with it.
    server.app.media.sweep(now_seconds()).await.unwrap();
    let files: i64 = sqlx::query_scalar("SELECT count(*) FROM blobs")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(files, 0);

    // An app that missed the answer sends it again: it isn't stored again.
    let again = sent(&mut a, &of(1, Some(DAY))).await.unwrap();
    assert_eq!((again.id, again.deleted), (timed.id, vec![timed.id]));
    assert_eq!(read(&mut a, channel, false).await, left);
}

/// Set ahead by mistake, the clock deletes nothing for an hour, in which its
/// owner can put it right.
#[tokio::test]
async fn a_clock_that_jumps_ahead_deletes_nothing_at_first() {
    let (server, _, mut a, channel, epoch) = chat(true).await;
    let text = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 32],
        disappears_after: Some(DAY),
        ..Default::default()
    };
    let id = sent(&mut a, &text).await.unwrap().id;
    sent(&mut a, &text).await.unwrap();
    // One that sweeps by this test's clock alone, never by its own.
    let (config, pool) = (server.app.config.clone(), server.pool.clone());
    let started = moose_server::start_with_pool(config, pool).await.unwrap();
    let ahead = now_seconds() + 2 * u64::from(DAY);
    for later in [0, 60, 3_599] {
        expiry::sweep(&started.app, ahead + later).await.unwrap();
        assert!(!stored(&server, id).await.unwrap().1, "deleted by it");
    }
    expiry::sweep(&started.app, ahead + 3_600).await.unwrap();
    assert_eq!(stored(&server, id).await, None);
}

/// Nor does the hourly upkeep then delete what else goes by its age: posts
/// nobody relayed yet, and what was used and must not be again.
#[tokio::test]
async fn a_clock_that_is_ahead_forgets_no_post_and_nothing_that_was_used() {
    for (off_for, stays) in [(7 * 86_400, 1), (60, 0)] {
        let pool = fresh_database().await;
        let (then, old) = (now_seconds() - off_for, now_seconds() - 5 * 86_400);
        let clock = format!(r#"{{"at":{then}}}"#).into_bytes();
        moose_server::db::set_setting(&pool, expiry::CLOCK, &clock)
            .await
            .unwrap();
        for stored in [
            "INSERT INTO webhook_posts (webhook, channel, content, received_at)
             VALUES (9, 1, 'waits', $1)",
            "INSERT INTO spent_tokens (hash, period) SELECT sha256('spent'), 1 WHERE $1::bigint > 0",
            "INSERT INTO relay_nonces (nonce, until)
             SELECT substr(sha256('nonce'), 1, 16), to_timestamp($1::bigint)",
        ] {
            sqlx::query(stored)
                .bind(old as i64)
                .execute(&pool)
                .await
                .unwrap();
        }
        let server = TestServer::start_on(pool).await;
        for table in ["webhook_posts", "spent_tokens", "relay_nonces"] {
            let count = format!("SELECT count(*) FROM {table}");
            let left: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count))
                .fetch_one(&server.pool)
                .await
                .unwrap();
            assert_eq!(left, stays, "{table}, off for {off_for} s");
        }
    }
}

/// A server whose clock was last looked at `then`, on from `from` until
/// `until`, by the clock it had.
async fn runs(pool: &sqlx::PgPool, then: u64, from: u64, until: u64) {
    let kept = format!(r#"{{"at":{then}}}"#);
    moose_server::db::set_setting(pool, expiry::CLOCK, kept.as_bytes())
        .await
        .unwrap();
    for now in (from..until).step_by(3_000).chain([until]) {
        expiry::Clock::start(pool, now).await.unwrap();
    }
}

/// What nobody could bring back waits for three days after a jump: a clock
/// that is wrong for a night deletes no more than what disappears anyway.
#[tokio::test]
async fn a_clock_ahead_for_hours_deletes_only_what_people_count_on_going() {
    const HOURS: u64 = 3_600;
    const DAYS: u64 = 86_400;
    let now = now_seconds();
    // When it was last right, when the server went on, and for how long by
    // that clock; then what is left once it starts now.
    for (what, then, from, until, left) in [
        (
            "eight days ahead for five hours",
            now - 5 * HOURS - 8 * DAYS,
            now - 5 * HOURS,
            now,
            1,
        ),
        (
            "set right again",
            now - 6 * HOURS,
            now - 6 * HOURS + 8 * DAYS,
            now - 600 + 8 * DAYS,
            0,
        ),
        (
            "off for a month, and on for two days",
            now - 32 * DAYS,
            now - 2 * DAYS,
            now,
            1,
        ),
        (
            "off for a month, and on for three days",
            now - 33 * DAYS,
            now - 3 * DAYS - 60,
            now,
            0,
        ),
    ] {
        let (server, _, mut a, channel, epoch) = chat(true).await;
        let text = pb::SendMessage {
            channel,
            epoch,
            envelope: vec![1; 32],
            disappears_after: Some(DAY),
            ..Default::default()
        };
        let id = sent(&mut a, &text).await.unwrap().id;
        sent(&mut a, &text).await.unwrap();
        let pool = server.pool.clone();
        server.stop().await;
        for old in [
            "UPDATE messages SET expires_at = 1 WHERE expires_at IS NOT NULL",
            "INSERT INTO spent_tokens (hash, period) VALUES (sha256('spent'), 1)",
            "INSERT INTO relay_nonces (nonce, until)
             VALUES (substr(sha256('nonce'), 1, 16), to_timestamp(1))",
            "INSERT INTO link_relays (id, created_at)
             VALUES (substr(sha256('link'), 1, 16), to_timestamp(1))",
        ] {
            sqlx::query(old).execute(&pool).await.unwrap();
        }
        runs(&pool, then, from, until).await;
        let server = TestServer::start_on(pool).await;
        expiry::sweep(&server.app, now_seconds()).await.unwrap();
        assert_eq!(stored(&server, id).await, None, "{what}");
        // What the upkeep at the start left, or once more after it knew.
        let server = server.restart().await;
        for table in ["spent_tokens", "relay_nonces", "link_relays"] {
            let count = format!("SELECT count(*) FROM {table}");
            let there: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count))
                .fetch_one(&server.pool)
                .await
                .unwrap();
            assert_eq!(there, left, "{table}: {what}");
        }
        let said: String = sqlx::query_scalar(expiry::STATUS)
            .fetch_one(&server.pool)
            .await
            .unwrap();
        match left {
            0 => assert_eq!(said, "ok", "{what}"),
            _ => assert!(
                said.starts_with("jumped by ")
                    && said.contains(" days on ")
                    && said.ends_with(" h"),
                "{what}: {said}"
            ),
        }
    }
}

/// What waited goes as soon as the wait is over, not up to an hour later: a
/// machine that is on for less at a time would never come to it.
#[tokio::test]
async fn what_waited_for_the_clock_goes_once_the_wait_is_over() {
    let pool = fresh_database().await;
    moose_server::db::migrate(&pool).await.unwrap();
    sqlx::query("INSERT INTO spent_tokens (hash, period) VALUES (sha256('spent'), 1)")
        .execute(&pool)
        .await
        .unwrap();
    let now = now_seconds();
    let kept = format!(
        r#"{{"at":{now},"rest":{{"by":7200,"on":{now},"ran":{}}}}}"#,
        3 * 86_400 - 6
    );
    moose_server::db::set_setting(&pool, expiry::CLOCK, kept.as_bytes())
        .await
        .unwrap();
    let server = TestServer::start_on(pool).await;
    let there = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM spent_tokens")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    assert_eq!(there().await, 1);
    for _ in 0..200 {
        if there().await == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("it waits for the next hour");
}

/// Also where the upkeep is under way as the wait ends: here it is held up
/// for longer than was left.
#[tokio::test]
async fn what_waited_goes_once_the_upkeep_under_way_is_done() {
    let pool = fresh_database().await;
    moose_server::db::migrate(&pool).await.unwrap();
    sqlx::query("INSERT INTO spent_tokens (hash, period) VALUES (sha256('spent'), 1)")
        .execute(&pool)
        .await
        .unwrap();
    let now = now_seconds();
    let kept = format!(
        r#"{{"at":{now},"rest":{{"by":7200,"on":{now},"ran":{}}}}}"#,
        3 * 86_400 - 6
    );
    moose_server::db::set_setting(&pool, expiry::CLOCK, kept.as_bytes())
        .await
        .unwrap();
    let mut held = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE webhook_posts IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    // The start waits for the first upkeep.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        held.rollback().await.unwrap();
    });
    let server = TestServer::start_on(pool).await;
    let there = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM spent_tokens")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    for _ in 0..200 {
        if there().await == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("it waits for the next hour");
}

/// Nor does one that is ahead when the server starts, whether it was off for
/// a week or its clock is wrong: an hour after it does, also where it starts
/// again meanwhile.
#[tokio::test]
async fn a_clock_that_is_ahead_at_start_deletes_nothing_at_first() {
    let looked = |ago: u64| format!(r#"{{"at":{}}}"#, now_seconds() - ago);
    // Never looked at, off for a week, and an hour ahead.
    for kept in [String::new(), looked(7 * 86_400), looked(3_610)] {
        let (server, _, mut a, channel, epoch) = chat(true).await;
        let text = pb::SendMessage {
            channel,
            epoch,
            envelope: vec![1; 32],
            disappears_after: Some(DAY),
            ..Default::default()
        };
        let id = sent(&mut a, &text).await.unwrap().id;
        sent(&mut a, &text).await.unwrap();
        // While it runs, it deletes what is due and keeps its own look.
        let pool = server.pool.clone();
        server.stop().await;
        sqlx::query("UPDATE messages SET expires_at = 1")
            .execute(&pool)
            .await
            .unwrap();
        moose_server::db::set_setting(&pool, expiry::CLOCK, kept.as_bytes())
            .await
            .unwrap();
        let mut server = TestServer::start_on(pool).await;
        let mut now = 0;
        // The second is a start within the hour.
        for start in 1..=2 {
            if start == 2 {
                server = server.restart().await;
            }
            now = now_seconds();
            expiry::sweep(&server.app, now).await.unwrap();
            assert!(!stored(&server, id).await.unwrap().1, "{kept} {start}");
        }
        let within = server.app.delivery.clock.next_sweep(now);
        assert!(within.as_secs() <= 3_600, "{within:?}");
        // By the same clock: a second more would be a jump.
        expiry::sweep(&server.app, now + 3_600).await.unwrap();
        assert_eq!(stored(&server, id).await, None, "{kept}");
    }
}

/// Restarted within minutes, across a full hour too, the server deletes what
/// was due meanwhile soon after its start.
#[tokio::test]
async fn a_short_restart_holds_nothing_off() {
    let (server, _, mut a, channel, epoch) = chat(true).await;
    let text = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 32],
        disappears_after: Some(DAY),
        ..Default::default()
    };
    let id = sent(&mut a, &text).await.unwrap().id;
    sent(&mut a, &text).await.unwrap();
    // Its last sweep an hour and three minutes ago.
    let kept = format!(r#"{{"at":{}}}"#, now_seconds() - 3_780);
    moose_server::db::set_setting(&server.pool, expiry::CLOCK, kept.as_bytes())
        .await
        .unwrap();
    sqlx::query("UPDATE messages SET expires_at = 1 WHERE id = $1")
        .bind(id as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    // The stop is a look at the clock.
    let server = server.restart_with(|_| ()).await;
    for _ in 0..100 {
        if stored(&server, id).await.is_none() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    panic!("held off");
}

/// Noted between sweeps, the clock's last look doesn't hide a jump, nor end
/// a hold.
#[tokio::test]
async fn noting_the_clock_changes_no_hold() {
    let (server, ..) = chat(true).await;
    let clock = &server.app.delivery.clock;
    let kept = async || -> String {
        let kept = moose_server::db::setting(&server.pool, expiry::CLOCK).await;
        String::from_utf8(kept.unwrap().unwrap()).unwrap()
    };
    let now = now_seconds();
    let hold = serde_json::json!({ "by": 9, "on": now, "ran": 0 });
    let held = serde_json::json!({ "at": now, "disappearing": hold, "rest": hold }).to_string();
    moose_server::db::set_setting(&server.pool, expiry::CLOCK, held.as_bytes())
        .await
        .unwrap();
    clock.note(&server.pool, now + 300).await.unwrap();
    let noted = kept().await;
    let read: serde_json::Value = serde_json::from_str(&noted).unwrap();
    assert_eq!(read["at"], now + 300);
    assert_eq!(
        (&read["disappearing"]["ran"], &read["rest"]["ran"]),
        (&300.into(), &300.into())
    );
    clock.note(&server.pool, now + 7 * 86_400).await.unwrap();
    assert_eq!(kept().await, noted, "a jump is kept as a look");
}

/// The last text of a member stays for as long as slow mode can go by it.
#[tokio::test]
async fn a_short_lifetime_doesn_t_end_slow_mode_s_wait() {
    let (server, alice, mut a, channel, epoch) = chat(true).await;
    let text = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 32],
        disappears_after: Some(1),
        ..Default::default()
    };
    let before = sent(&mut a, &text).await.unwrap();
    let slow = Change::EditChannel(pb::EditChannel {
        channel,
        slowmode_seconds: Some(6 * 3600),
        ..Default::default()
    });
    let entry = a.entry(&alice.identity, slow).await;
    a.submit(entry).await.unwrap();
    let during = sent(&mut a, &text).await.unwrap();
    let stays = |id, server_time| {
        let server = &server;
        async move { stored(server, id).await.unwrap().2.unwrap() as u64 - server_time }
    };
    assert!(stays(before.id, before.server_time).await <= 3_600);
    assert!(stays(during.id, during.server_time).await >= 6 * 3600);
}

/// A conversation's log may come from another server, which can hold a
/// retention no app sets there: its messages stay.
#[tokio::test]
async fn a_conversation_s_messages_stay_whatever_retention_its_log_names() {
    let (server, alice, mut a, channel, epoch) = chat(true).await;
    let text = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 32],
        ..Default::default()
    };
    let id = sent(&mut a, &text).await.unwrap().id;
    sent(&mut a, &text).await.unwrap();
    sqlx::query("UPDATE messages SET server_time = 1")
        .execute(&server.pool)
        .await
        .unwrap();
    let retention = Change::SetCommunity(pb::SetCommunity {
        retention_days: Some(1),
        ..Default::default()
    });
    let entry = a.entry(&alice.identity, retention).await;
    sqlx::query(
        "INSERT INTO governance_log (space, sequence, hash, entry)
         SELECT $1, max(sequence) + 1, $2, $3 FROM governance_log WHERE space = $1",
    )
    .bind(a.space as i64)
    .bind(entry_hash(&entry).to_vec())
    .bind(entry.encode_to_vec())
    .execute(&server.pool)
    .await
    .unwrap();
    let entry_sequence = a.entries().await.unwrap().len() as u64 - 1;
    let server = server.restart().await;
    let service = server.app.spaces.get(a.space).await.unwrap().unwrap();
    assert_eq!(
        service.head().await.unwrap().sequence,
        entry_sequence,
        "the entry is read"
    );
    server.app.delivery.expire(&service).await.unwrap();
    assert!(stored(&server, id).await.is_some());
}

/// The root of a thread stays for a reply that is being stored as the root
/// is cleared.
#[tokio::test]
async fn a_root_cleared_as_a_reply_is_stored_keeps_its_place() {
    let (server, _, mut a, channel, epoch) = chat(true).await;
    let text = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 32],
        ..Default::default()
    };
    let root = sent(&mut a, &text).await.unwrap().id;
    sent(&mut a, &text).await.unwrap();
    sqlx::query("UPDATE messages SET deleted_hash = sha256(envelope) WHERE id = $1")
        .bind(root as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    // As a reply is stored: its root held first.
    let mut storing = server.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM messages WHERE id = $1 FOR SHARE")
        .bind(root as i64)
        .execute(&mut *storing)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control, thread)
         VALUES ($1, $2, '', 1, '\\x02', 1700000000, false, $3)",
    )
    .bind(a.space as i64)
    .bind(channel as i64)
    .bind(root as i64)
    .execute(&mut *storing)
    .await
    .unwrap();
    let app = server.app.clone();
    let clearing = tokio::spawn(async move { expiry::sweep(&app, now_seconds()).await });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    storing.commit().await.unwrap();
    clearing.await.unwrap().unwrap();
    let (envelope, deleted, _) = stored(&server, root).await.expect("its place");
    assert!(envelope.is_empty() && deleted);
}

/// What a sweep cut short had only marked goes with the next, though nobody
/// opens the conversation.
#[tokio::test]
async fn what_a_sweep_left_marked_is_cleared_by_the_next() {
    let (server, _, mut a, channel, epoch) = chat(true).await;
    let text = pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 32],
        ..Default::default()
    };
    let marked = sent(&mut a, &text).await.unwrap().id;
    let kept = sent(&mut a, &text).await.unwrap().id;
    sqlx::query("UPDATE messages SET deleted_hash = sha256(envelope) WHERE id = $1")
        .bind(marked as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    expiry::sweep(&server.app, now_seconds()).await.unwrap();
    assert_eq!(stored(&server, marked).await, None);
    assert!(!stored(&server, kept).await.unwrap().1);
}

/// The newest message's row stays, emptied, until there is a newer one, also
/// where a moderator deletes it, so that its id is never given again.
#[tokio::test]
async fn the_newest_message_keeps_its_place_when_it_is_deleted() {
    for by_moderator in [true, false] {
        let (server, alice, mut a, channel, epoch) = chat(true).await;
        let text = |n: u8| pb::SendMessage {
            channel,
            epoch,
            envelope: vec![n; 32],
            send_id: vec![n; 16],
            delete_tag: moose_core::deletion::tag(&[n; 32]).to_vec(),
            disappears_after: Some(DAY),
            ..Default::default()
        };
        let first = sent(&mut a, &text(1)).await.unwrap().id;
        let newest = sent(&mut a, &text(2)).await.unwrap().id;
        if by_moderator {
            for id in [first, newest] {
                let delete = Change::DeleteMessage(pb::DeleteMessage {
                    channel,
                    message_id: id.to_be_bytes().to_vec(),
                });
                let entry = a.entry(&alice.identity, delete).await;
                a.submit(entry).await.unwrap();
            }
        } else {
            sqlx::query("UPDATE messages SET expires_at = 1")
                .execute(&server.pool)
                .await
                .unwrap();
            expiry::sweep(&server.app, now_seconds()).await.unwrap();
        }
        assert_eq!(stored(&server, first).await, None);
        let (envelope, deleted, _) = stored(&server, newest).await.unwrap();
        assert!(envelope.is_empty() && deleted, "{by_moderator}");
        assert_eq!(read(&mut a, channel, true).await, []);
        let again = sent(&mut a, &text(2)).await.unwrap();
        assert_eq!(again.deleted, [newest]);

        // One its sender deletes goes at once: the deletion is newer.
        let own = sent(&mut a, &text(3)).await.unwrap().id;
        let deletion = pb::SendMessage {
            deletes: vec![pb::Deletion {
                id: own,
                secret: vec![3; 32],
            }],
            ..text(4)
        };
        sent(&mut a, &deletion).await.unwrap();
        assert_eq!(stored(&server, own).await, None);
        let service = server.app.spaces.get(a.space).await.unwrap().unwrap();
        server.app.delivery.expire(&service).await.unwrap();
        assert_eq!(stored(&server, newest).await, None);
    }
}

/// Sets the community's or conversation's timer.
async fn set_timer(client: &mut Client, by: &Person, seconds: u32) {
    let set = Change::SetCommunity(pb::SetCommunity {
        message_timer_seconds: Some(seconds),
        ..Default::default()
    });
    let entry = client.entry(&by.identity, set).await;
    client.submit(entry).await.unwrap();
}

/// While messages disappear, an app that doesn't know of it is told to
/// update, and by nothing but the log.
#[tokio::test]
async fn an_app_from_before_timers_writes_only_where_messages_stay() {
    for conversation in [false, true] {
        let (server, alice, mut a, channel, epoch) = chat(conversation).await;
        let of = |n: u8, disappears_after| pb::SendMessage {
            channel,
            epoch,
            envelope: vec![n; 32],
            send_id: vec![n; 16],
            delete_tag: moose_core::deletion::tag(&[n; 32]).to_vec(),
            disappears_after,
            ..Default::default()
        };
        // One message for a year, where no timer was ever set.
        sent(&mut a, &of(1, Some(31_536_000))).await.unwrap();
        let before = sent(&mut a, &of(2, None)).await.unwrap();

        set_timer(&mut a, &alice, DAY).await;
        let refused = sent(&mut a, &of(3, None)).await.unwrap_err();
        assert_eq!(
            (code(&refused), refused.message.as_str()),
            (
                ErrorCode::Unavailable,
                "Messages here disappear. Update Moose to write here."
            )
        );
        // One stored before is still answered, and what isn't a text of
        // theirs still taken.
        assert_eq!(sent(&mut a, &of(2, None)).await.unwrap(), before);
        let keys = pb::SendMessage {
            control: true,
            ..of(4, None)
        };
        sent(&mut a, &keys).await.unwrap();
        let deletion = pb::SendMessage {
            deletes: vec![pb::Deletion {
                id: before.id,
                secret: vec![2; 32],
            }],
            ..of(5, None)
        };
        sent(&mut a, &deletion).await.unwrap();
        for (n, stated) in [(6, 0), (7, DAY)] {
            sent(&mut a, &of(n, Some(stated))).await.unwrap();
        }

        // Turned off, it holds for as long as the last message sent under
        // it is there.
        set_timer(&mut a, &alice, 0).await;
        let space = server.app.spaces.get(a.space).await.unwrap();
        let community = space.as_deref().unwrap_or(&server.app.community);
        let session = moose_server::identity::Session {
            identity: alice.identity.public(),
            device: alice.device.public(),
            way: None,
        };
        let off = now_seconds();
        let later = async |after| {
            let sender = moose_server::delivery::Sender::Signed(&session);
            let delivery = &server.app.delivery;
            delivery
                .send(community, sender, &of(3, None), off + after)
                .await
        };
        let refused = later(u64::from(DAY) - 60).await.unwrap_err();
        assert!(
            matches!(refused, Failure::Refused(e) if e.code == ErrorCode::Unavailable),
            "still there"
        );
        later(u64::from(DAY) + 60).await.unwrap();
    }
}

/// Once a timer set by mistake is off, an app that knows of none writes again
/// while no message that disappears is there, and not while one that came
/// late is.
#[tokio::test]
async fn an_app_from_before_timers_writes_again_once_nothing_disappears() {
    for conversation in [false, true] {
        let (server, alice, mut a, channel, epoch) = chat(conversation).await;
        let of = |n: u8, disappears_after| pb::SendMessage {
            channel,
            epoch,
            envelope: vec![n; 32],
            send_id: vec![n; 16],
            disappears_after,
            ..Default::default()
        };
        set_timer(&mut a, &alice, 31_536_000).await;
        sent(&mut a, &of(1, None)).await.unwrap_err();
        set_timer(&mut a, &alice, 0).await;
        sent(&mut a, &of(1, None)).await.unwrap();

        let late = sent(&mut a, &of(2, Some(31_536_000))).await.unwrap().id;
        let refused = sent(&mut a, &of(3, None)).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::Unavailable);
        sqlx::query("UPDATE messages SET expires_at = 1 WHERE id = $1")
            .bind(late as i64)
            .execute(&server.pool)
            .await
            .unwrap();
        expiry::sweep(&server.app, now_seconds()).await.unwrap();
        sent(&mut a, &of(3, None)).await.unwrap();
    }
}

/// A post an app from before timers can't pass on goes to one that can, and
/// the first isn't given it again at once, or it would ask without end.
#[tokio::test]
async fn a_webhook_post_an_older_app_cant_relay_goes_to_a_newer_one() {
    use base64::Engine as _;
    use sha2::Digest as _;
    let (server, owner, mut old) = founded_with(|c| {
        c.bots = true;
        c.group_mode = moose_core::encryption::GroupMode::PerChannel;
    })
    .await;
    let entry = old.entry(&owner.identity, invite(b"welcome")).await;
    old.submit(entry).await.unwrap();
    let alice = Person::new();
    let (mut new, _) = Client::login(&server, &alice).await;
    let entry = new.entry(&alice.identity, join(&alice, b"welcome")).await;
    new.submit(entry).await.unwrap();
    let create = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let entry = old.entry(&owner.identity, create).await;
    let channel = old.submit(entry).await.unwrap().sequence;
    let epoch = start_group(&mut old, &owner, channel).await;
    let hook = Change::CreateWebhook(pb::CreateWebhook {
        channel,
        name: "CI".into(),
        token_hash: sha2::Sha256::digest(b"token").to_vec(),
        relay_bot: vec![],
    });
    let entry = old.entry(&owner.identity, hook).await;
    let hook = old.submit(entry).await.unwrap().sequence;
    set_timer(&mut old, &owner, DAY).await;

    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b"token");
    let answer = reqwest::Client::new()
        .post(format!("http://{}/v1/hooks/{hook}/{token}", server.addr))
        .body(r#"{"content":"built"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status().as_u16(), 204);
    waiting(&mut new).await;
    let [post] = posts(&mut old).await[..] else {
        panic!("not given the post")
    };
    assert_eq!(posts(&mut new).await, [0u64; 0], "it is the first one's");

    let relay = |disappears_after| pb::SendMessage {
        channel,
        epoch,
        envelope: vec![1; 32],
        webhook_post: post,
        disappears_after,
        ..Default::default()
    };
    // One that doesn't hold the post ends nothing.
    let refused = sent(&mut new, &relay(None)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Unavailable);
    assert_eq!(posts(&mut new).await, [0u64; 0]);
    let refused = sent(&mut old, &relay(None)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Unavailable);
    assert_eq!(posts(&mut old).await, [0u64; 0], "it would ask without end");
    waiting(&mut new).await;
    assert_eq!(posts(&mut new).await, [post]);
    sent(&mut new, &relay(Some(DAY))).await.unwrap();
}

/// The posts `client` is given to relay.
async fn posts(client: &mut Client) -> Vec<u64> {
    let ask = Request::GetWebhookPosts(pb::GetWebhookPosts {});
    match client.request(ask).await.unwrap() {
        Reply::WebhookPosts(p) => p.posts.into_iter().map(|p| p.id).collect(),
        other => panic!("unexpected reply {other:?}"),
    }
}

/// Waits until `client` is told of posts to relay.
async fn waiting(client: &mut Client) {
    let told =
        client.event_where(|e| matches!(e, pb::event::Event::WebhookPostsWaiting(_)).then_some(()));
    tokio::time::timeout(std::time::Duration::from_secs(10), told)
        .await
        .expect("told of a post");
}

/// A library keeps what is published: no timer is asked for or applied there,
/// and the community's retention passes it by.
#[tokio::test]
async fn a_library_outlives_retention_and_the_timer() {
    let (server, alice, mut a) =
        founded_with(|c| c.group_mode = moose_core::encryption::GroupMode::PerChannel).await;
    let mut made = Vec::new();
    for library in [false, true] {
        let create = Change::CreateChannel(pb::CreateChannel {
            kind: pb::ChannelKind::Text.into(),
            name: if library { "downloads" } else { "chat" }.into(),
            library,
            ..Default::default()
        });
        let entry = a.entry(&alice.identity, create).await;
        let channel = a.submit(entry).await.unwrap().sequence;
        made.push((channel, start_group(&mut a, &alice, channel).await));
    }
    let [(chat, chat_epoch), (downloads, epoch)] = made[..] else {
        unreachable!()
    };
    let set = Change::SetCommunity(pb::SetCommunity {
        retention_days: Some(1),
        message_timer_seconds: Some(DAY),
        ..Default::default()
    });
    let entry = a.entry(&alice.identity, set).await;
    a.submit(entry).await.unwrap();

    let text = |channel, epoch, n: u8, thread, disappears_after| pb::SendMessage {
        channel,
        epoch,
        envelope: vec![n; 32],
        send_id: vec![n; 16],
        thread,
        disappears_after,
        ..Default::default()
    };
    let old = text(chat, chat_epoch, 1, 0, Some(DAY));
    let old = sent(&mut a, &old).await.unwrap().id;
    let item = text(downloads, epoch, 2, 0, None);
    let item = sent(&mut a, &item).await.unwrap().id;
    let version = text(downloads, epoch, 3, item, None);
    let version = sent(&mut a, &version).await.unwrap().id;
    // One that asks for a time all the same is kept.
    let asked = text(downloads, epoch, 4, item, Some(DAY));
    let asked = sent(&mut a, &asked).await.unwrap().id;
    // The newest message's place stays in any case.
    let last = text(chat, chat_epoch, 5, 0, Some(DAY));
    sent(&mut a, &last).await.unwrap();

    sqlx::query("UPDATE messages SET server_time = server_time - 3 * 86400")
        .execute(&server.pool)
        .await
        .unwrap();
    server
        .app
        .delivery
        .expire(&server.app.community)
        .await
        .unwrap();
    assert!(stored(&server, old).await.is_none());
    for id in [item, version, asked] {
        let (envelope, deleted, expires) = stored(&server, id).await.unwrap();
        assert!(!envelope.is_empty() && !deleted, "{id}");
        assert_eq!(expires, None, "{id}");
    }
}
