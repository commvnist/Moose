//! Requests between servers: signed with each sender's server key and
//! answered only about spaces whose log names the sender, against real
//! servers on real PostgreSQL (COMVOIP_TEST_DATABASE_URL).

mod common;

use std::time::Duration;

use common::*;
use comvoip_core::address::Host;
use comvoip_server::peer::{self, PullError};

const A: &str = "a.example";
const B: &str = "b.example";
const C: &str = "c.example";

/// Servers named `domains`, with hub moves on, each reaching the others
/// at their test addresses.
async fn servers(domains: &[&str]) -> Vec<TestServer> {
    let mut listeners = Vec::new();
    for _ in domains {
        listeners.push(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap());
    }
    let origins: Vec<(Host, webauthn_rs::prelude::Url)> = domains
        .iter()
        .zip(&listeners)
        .map(|(d, l)| {
            let origin = format!("http://{}", l.local_addr().unwrap());
            (Host::parse(d).unwrap(), origin.parse().unwrap())
        })
        .collect();
    let mut started = Vec::new();
    for (domain, listener) in domains.iter().zip(listeners) {
        let origins = origins.clone();
        started.push(
            TestServer::start_listening(listener, fresh_database().await, |c| {
                c.domain = Host::parse(domain).unwrap();
                c.hub_moves = true;
                c.peer_origins = origins.into_iter().collect();
            })
            .await,
        );
    }
    started
}

/// On `server`, a direct conversation Alice (homed there) started with
/// Bob, homed at b.example, who joined it.
async fn conversation_with_bob(server: &TestServer) -> (u64, Vec<Signed>) {
    let alice = Person::new();
    let (mut a, _) =
        Client::login_with(server, &alice, alice.document_at("alice@a.example", 1)).await;
    let name: String = alice.id().as_bytes()[..6]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    make_home_account(server, &alice, &name).await;
    let space = a.create_space(pb::SpaceKind::Direct).await.unwrap();
    a.open_space(space).await.unwrap();
    let found = Change::Found(pb::Found {
        name: "Chat".into(),
        owner_document: Some(alice.document_at("alice@a.example", 1)),
        kind: pb::SpaceKind::Direct.into(),
    });
    a.submit(sign_entry(&alice.identity, 0, None, now(), found))
        .await
        .unwrap();
    let bob = Person::new();
    let entry = a.entry(&alice.identity, invite_for(b"for-bob", &bob)).await;
    a.submit(entry).await.unwrap();
    let (mut b, _) = Client::login_with(server, &bob, bob.document_at("bob@b.example", 1)).await;
    b.open_space(space).await.unwrap();
    let joined = Change::Join(pb::Join {
        invite_code: b"for-bob".to_vec(),
        identity_document: Some(bob.document_at("bob@b.example", 1)),
    });
    let entry = b.entry(&bob.identity, joined).await;
    b.submit(entry).await.unwrap();
    (space, a.entries().await.unwrap())
}

fn log_path(space: u64) -> String {
    format!("/v1/peer/spaces/{space}/log")
}

async fn pull_log(from: &TestServer, space: u64) -> Result<pb::PeerLog, PullError> {
    peer::pull(
        &from.app,
        &Host::parse(A).unwrap(),
        &log_path(space),
        Duration::from_secs(10),
        1 << 20,
    )
    .await
}

fn refusal(result: Result<pb::PeerLog, PullError>) -> String {
    match result {
        Err(PullError::Refused { code, .. }) => code,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// A request to `server` at `path` with `header`, answered with its status
/// and error code.
async fn ask(server: &TestServer, path: &str, header: &str) -> (u16, String) {
    let response = reqwest::Client::new()
        .get(format!("http://{}{path}", server.addr))
        .header(peer::HEADER, header)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    // An answer rather than a refusal carries no code.
    let body: serde_json::Value = response.json().await.unwrap_or_default();
    (
        status,
        body["code"].as_str().unwrap_or_default().to_string(),
    )
}

#[tokio::test]
async fn a_server_answers_a_member_home_and_no_other_server_about_a_conversation() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let (space, entries) = conversation_with_bob(a).await;

    // Bob's home gets the log as stored, byte for byte.
    let log = pull_log(b, space).await.unwrap();
    assert_eq!(log.entries, entries);
    assert_eq!(log.head.unwrap().sequence, entries.len() as u64 - 1);
    // Later pages start after the sequence given.
    let rest = peer::pull::<pb::PeerLog>(
        &b.app,
        &Host::parse(A).unwrap(),
        &format!("{}?after=1", log_path(space)),
        Duration::from_secs(10),
        1 << 20,
    )
    .await
    .unwrap();
    assert_eq!(rest.entries, entries[2..]);

    // A server no member calls home is told the same as for a space that
    // doesn't exist.
    assert_eq!(refusal(pull_log(c, space).await), "PEER_NOT_NAMED");
    assert_eq!(refusal(pull_log(b, space + 1).await), "PEER_NOT_NAMED");
    // The community is no space a peer is answered about.
    assert_eq!(refusal(pull_log(b, 0).await), "PEER_NOT_NAMED");
}

#[tokio::test]
async fn a_request_signed_by_another_key_late_or_for_another_server_is_refused() {
    let all = servers(&[A, B, C]).await;
    let (a, b, c) = (&all[0], &all[1], &all[2]);
    let (space, _) = conversation_with_bob(a).await;
    let path = log_path(space);
    let to_a = Host::parse(A).unwrap();
    let time = comvoip_server::gateway::now_seconds();

    // Signed by Bob's home, as it is: answered.
    let header = peer::sign(&b.app, &to_a, "GET", &path, &[], time);
    let response = reqwest::Client::new()
        .get(format!("http://{}{path}", a.addr))
        .header(peer::HEADER, &header)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);

    // c.example signs a request claiming to be b.example.
    let forged = peer::sign(&c.app, &to_a, "GET", &path, &[], time).replacen(C, B, 1);
    assert_eq!(ask(a, &path, &forged).await, (401, "PEER_UNKNOWN".into()));
    // Bob's home's signature, for another path, or for another server.
    let other_path = peer::sign(&b.app, &to_a, "GET", &log_path(space + 1), &[], time);
    assert_eq!(
        ask(a, &path, &other_path).await,
        (401, "PEER_UNKNOWN".into())
    );
    let other_server = peer::sign(&b.app, &Host::parse(C).unwrap(), "GET", &path, &[], time);
    assert_eq!(
        ask(a, &path, &other_server).await,
        (401, "PEER_UNKNOWN".into())
    );
    // Signed more than 5 minutes ago, or ahead.
    let late = peer::sign(&b.app, &to_a, "GET", &path, &[], time - 301);
    assert_eq!(ask(a, &path, &late).await, (401, "PEER_CLOCK".into()));
    let early = peer::sign(&b.app, &to_a, "GET", &path, &[], time + 301);
    assert_eq!(ask(a, &path, &early).await, (401, "PEER_CLOCK".into()));
    // A server whose card can't be read is unknown.
    let stranger = peer::sign(&b.app, &to_a, "GET", &path, &[], time).replacen(B, "d.example", 1);
    assert_eq!(ask(a, &path, &stranger).await, (401, "PEER_UNKNOWN".into()));
}

#[tokio::test]
async fn a_server_answers_one_peer_at_most_its_rate() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let (space, _) = conversation_with_bob(a).await;
    // Four times its burst at once: far more than a second's refill can
    // admit however slowly they are answered.
    let pulls = (0..4 * peer::PEER_BURST as usize).map(|_| pull_log(b, space));
    let results = futures_util::future::join_all(pulls).await;
    let limited = results
        .iter()
        .filter(|r| matches!(r, Err(PullError::Refused { code, .. }) if code == "RATE_LIMITED"))
        .count();
    let answered = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(limited + answered, results.len(), "{results:?}");
    assert!(limited > 0 && answered >= peer::PEER_BURST as usize);
}

#[tokio::test]
async fn with_hub_moves_off_a_server_answers_no_peer() {
    let all = servers(&[A, B]).await;
    let b = &all[1];
    let off = TestServer::start_configured(fresh_database().await, |c| {
        c.domain = Host::parse(A).unwrap();
    })
    .await;
    let (space, _) = conversation_with_bob(&off).await;
    let time = comvoip_server::gateway::now_seconds();
    let header = peer::sign(
        &b.app,
        &Host::parse(A).unwrap(),
        "GET",
        &log_path(space),
        &[],
        time,
    );
    assert_eq!(
        ask(&off, &log_path(space), &header).await,
        (404, "NOT_FOUND".into())
    );
}

/// Stores, for `space` on `server`, a group with two commits (one with a
/// welcome and a tree), a segment, three messages from `first_id` on (one
/// carrying a file) and the file itself, as delivery would have.
async fn stored_traffic(server: &TestServer, space: u64, first_id: i64, tag: u8) {
    let pool = &server.pool;
    let space = space as i64;
    sqlx::query("INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch) VALUES ($1, 5, 2, 3, 0)")
        .bind(space)
        .execute(pool)
        .await
        .unwrap();
    for (epoch, welcome, tree) in [
        (1i64, None, None),
        (2, Some(vec![tag, 2]), Some(vec![tag, 3])),
    ] {
        sqlx::query(
            "INSERT INTO group_commits (space, channel, epoch, commit, welcome, tree, head_sequence)
             VALUES ($1, 5, $2, $3, $4, $5, 3)",
        )
        .bind(space)
        .bind(epoch)
        .bind(vec![tag, epoch as u8])
        .bind(welcome)
        .bind(tree)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
         VALUES ($1, 5, 0, 5, 0)",
    )
    .bind(space)
    .execute(pool)
    .await
    .unwrap();
    for n in 0..3 {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control, send_id)
             VALUES ($1, $2, 5, $3, 2, $4, $5, $6, $7)",
        )
        .bind(first_id + n)
        .bind(space)
        .bind(vec![tag; 32])
        .bind(vec![tag, n as u8, 9])
        .bind(1_700_000_000 + n)
        .bind(n == 1)
        .bind((n == 0).then(|| vec![tag; 16]))
        .execute(pool)
        .await
        .unwrap();
    }
    let blob = [tag; 16];
    sqlx::query(
        "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash,
                            complete, message, attached_at, created_at)
         VALUES ($1, $2, 5, $3, 4, '\\x00', 0, $4, true, $5, 1700000001, 1700000000)",
    )
    .bind(blob.as_slice())
    .bind(space)
    .bind(vec![tag; 32])
    .bind(vec![tag; 32])
    .bind(first_id)
    .execute(pool)
    .await
    .unwrap();
    let hex: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(server.app.config.media_dir.join(hex), [tag, 1, 2, 3]).unwrap();
}

async fn pull<T: Message + Default>(from: &TestServer, path: &str) -> T {
    peer::pull(
        &from.app,
        &Host::parse(A).unwrap(),
        path,
        Duration::from_secs(10),
        1 << 24,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_member_home_pulls_a_conversations_groups_commits_messages_and_files_as_stored() {
    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let (space, _) = conversation_with_bob(a).await;
    let (other, _) = conversation_with_bob(a).await;
    // Another conversation's traffic, under the same message ids: none of
    // it is this one's.
    stored_traffic(a, space, 100, 7).await;
    stored_traffic(a, other, 100, 8).await;
    let base = format!("/v1/peer/spaces/{space}");

    let groups: pb::PeerGroups = pull(b, &format!("{base}/groups")).await;
    assert_eq!(
        groups.groups,
        [pb::PeerGroup {
            name: 5,
            epoch: 2,
            head_sequence: 3,
            start_epoch: 0
        }]
    );
    assert_eq!(
        groups.segments,
        [pb::PeerSegment {
            channel: 5,
            channel_start: 0,
            group_name: 5,
            group_start: 0,
            ended: false,
            ended_at_head: 0
        }]
    );
    let commits: pb::PeerCommits = pull(b, &format!("{base}/events?group=5")).await;
    let shape: Vec<_> = commits
        .commits
        .iter()
        .map(|c| {
            (
                c.epoch,
                c.commit.clone(),
                c.has_welcome,
                c.welcome.clone(),
                c.has_tree,
                c.tree.clone(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            (1, vec![7, 1], false, vec![], false, vec![]),
            (2, vec![7, 2], true, vec![7, 2], true, vec![7, 3])
        ]
    );
    let later: pb::PeerCommits = pull(b, &format!("{base}/events?group=5&after=1")).await;
    assert_eq!(later.commits, commits.commits[1..]);

    let page: pb::PeerMessages = pull(b, &format!("{base}/messages?limit=2")).await;
    let ids: Vec<u64> = page.messages.iter().map(|m| m.id).collect();
    assert_eq!((ids, page.through), (vec![100, 101], 101));
    assert_eq!(page.messages[0].envelope, [7, 0, 9]);
    assert_eq!(page.messages[0].send_id, [7; 16]);
    assert!(page.messages[1].control && page.messages[1].send_id.is_empty());
    assert_eq!(page.blobs.len(), 1);
    assert_eq!(
        (page.blobs[0].id.clone(), page.blobs[0].message),
        (vec![7; 16], 100)
    );
    let rest: pb::PeerMessages = pull(b, &format!("{base}/messages?after=101")).await;
    let ids: Vec<u64> = rest.messages.iter().map(|m| m.id).collect();
    assert_eq!((ids, rest.through, rest.blobs.len()), (vec![102], 102, 0));
    let end: pb::PeerMessages = pull(b, &format!("{base}/messages?after=102")).await;
    assert_eq!((end.messages.len(), end.through), (0, 102));
    // Asked again, the same bytes.
    let again: pb::PeerMessages = pull(b, &format!("{base}/messages?limit=2")).await;
    assert_eq!(again, page);

    let path = format!("{base}/blobs/{}", "07".repeat(16));
    let signature = peer::sign(
        &b.app,
        &Host::parse(A).unwrap(),
        "GET",
        &path,
        &[],
        comvoip_server::gateway::now_seconds(),
    );
    let file = reqwest::Client::new()
        .get(format!("http://{}{path}", a.addr))
        .header(peer::HEADER, signature)
        .send()
        .await
        .unwrap();
    assert_eq!(file.status(), 200);
    assert_eq!(file.bytes().await.unwrap().as_ref(), [7, 1, 2, 3]);
    // The other conversation's file, asked for under this one, isn't there.
    let path = format!("{base}/blobs/{}", "08".repeat(16));
    let signature = peer::sign(
        &b.app,
        &Host::parse(A).unwrap(),
        "GET",
        &path,
        &[],
        comvoip_server::gateway::now_seconds(),
    );
    let file = reqwest::Client::new()
        .get(format!("http://{}{path}", a.addr))
        .header(peer::HEADER, signature)
        .send()
        .await
        .unwrap();
    assert_eq!(file.status(), 404);
}
