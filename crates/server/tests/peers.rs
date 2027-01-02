//! Requests between servers: signed with each sender's server key and
//! answered only about spaces whose log names the sender, against real
//! servers on real PostgreSQL (MOOSE_TEST_DATABASE_URL).

mod common;

use std::time::Duration;

use common::*;
use moose_core::address::Host;
use moose_server::peer::{self, PullError};

const A: &str = "a.example";
const B: &str = "b.example";
const C: &str = "c.example";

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
        everyone: None,
        names_key_id: Default::default(),
        sealed_name: Default::default(),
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
        ..Default::default()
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
    let time = moose_server::gateway::now_seconds();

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
    let now = moose_server::gateway::now_seconds();
    let early = peer::sign(&b.app, &to_a, "GET", &path, &[], now + 310);
    assert_eq!(ask(a, &path, &early).await, (401, "PEER_CLOCK".into()));
    // A server whose card can't be read is unknown.
    let stranger = peer::sign(&b.app, &to_a, "GET", &path, &[], time).replacen(B, "d.example", 1);
    assert_eq!(ask(a, &path, &stranger).await, (401, "PEER_UNKNOWN".into()));
}

/// After a jump, another server's clock that says the same is enough: not one
/// on this machine, nor one nobody here has to do with.
#[tokio::test]
async fn a_clock_another_server_agrees_with_is_taken_as_right() {
    let mut all = servers_with(&[A, B, C], |c| c.behind_proxy = true).await;
    let a = all.remove(0);
    let (b, c) = (&all[0], &all[1]);
    let (space, _) = conversation_with_bob(&a).await;
    // It starts after the jump: while it runs, it notes that there was none.
    let again = a
        .restart_after(async |pool| {
            let now = moose_server::gateway::now_seconds();
            let kept = format!(r#"{{"at":{}}}"#, now - 8 * 86_400);
            moose_server::db::set_setting(pool, moose_server::expiry::CLOCK, kept.as_bytes())
                .await
                .unwrap();
        })
        .await;
    let path = log_path(space);
    let clock = async || -> String {
        sqlx::query_scalar(moose_server::expiry::STATUS)
            .fetch_one(&again.pool)
            .await
            .unwrap()
    };
    for (from, ip, waits) in [
        (b, "10.0.0.7", true),
        (c, "93.184.216.34", true),
        (b, "93.184.216.34", false),
    ] {
        let time = moose_server::gateway::now_seconds();
        let header = peer::sign(&from.app, &Host::parse(A).unwrap(), "GET", &path, &[], time);
        reqwest::Client::new()
            .get(format!("http://{}{path}", again.addr))
            .header(peer::HEADER, &header)
            .header("x-forwarded-for", ip)
            .send()
            .await
            .unwrap();
        let said = clock().await;
        assert_eq!(said != "ok", waits, "{ip}: {said}");
    }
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
async fn with_hub_moves_and_replicas_off_a_server_answers_no_peer() {
    let all = servers(&[A, B]).await;
    let b = &all[1];
    let off = TestServer::start_configured(fresh_database().await, |c| {
        c.domain = Host::parse(A).unwrap();
        c.hub_moves = false;
        c.replicas = false;
    })
    .await;
    let (space, _) = conversation_with_bob(&off).await;
    let time = moose_server::gateway::now_seconds();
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

async fn pull<T: peer::Page>(from: &TestServer, path: &str) -> T {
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
            epoch: 3,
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
        moose_server::gateway::now_seconds(),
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
        moose_server::gateway::now_seconds(),
    );
    let file = reqwest::Client::new()
        .get(format!("http://{}{path}", a.addr))
        .header(peer::HEADER, signature)
        .send()
        .await
        .unwrap();
    assert_eq!(file.status(), 404);
}

/// A sender kept only a while goes to no other server: the row is sent as
/// one with none, whose send id is what a sealed sender's would be.
#[tokio::test]
async fn a_copy_never_learns_the_sender() {
    use moose_proto::Message as _;
    use sha2::{Digest, Sha256};

    let all = servers(&[A, B]).await;
    let (a, b) = (&all[0], &all[1]);
    let (space, _) = conversation_with_bob(a).await;
    stored_traffic(a, space, 100, 7).await;
    // As a text sent signed in that keeps its sender for a week.
    let device = [0xD7u8; 32];
    sqlx::query(
        "UPDATE messages SET sender_device = $2, delete_tag = $3, sender_until = $4
         WHERE space = $1 AND id = 100",
    )
    .bind(space as i64)
    .bind(device.as_slice())
    .bind([9u8; 32].as_slice())
    .bind(i64::MAX)
    .execute(&a.pool)
    .await
    .unwrap();

    let page: pb::PeerMessages = pull(b, &format!("/v1/peer/spaces/{space}/messages")).await;
    let first = &page.messages[0];
    assert!(first.sender_device.is_empty());
    let mut hash = Sha256::new_with_prefix(b"moose.v1 sealed-send-id");
    hash.update([7u8; 16]);
    hash.update([9u8; 32]);
    assert_eq!(first.send_id, hash.finalize()[..16]);
    let bytes = page.encode_to_vec();
    assert!(!bytes.windows(32).any(|w| w == device));
    // A row whose sender stays for good goes as stored.
    assert_eq!(page.messages[2].sender_device, [7; 32]);
}
