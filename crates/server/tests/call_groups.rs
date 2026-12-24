//! Call groups end to end: real MLS call groups from the shared core,
//! ordered by the server from devices that may join the call, kept apart
//! from channel groups, and ended with the call.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says. LiveKit's room
//! service is a stand-in here; tests/calls.rs runs the real one.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::*;
use moose_core::encryption::{Commit, Device, Group, Readers};
use moose_core::permissions::Permissions;
use moose_server::config::LiveKitConfig;
use serde_json::json;

fn device(person: &Person) -> Device {
    Device::new(
        SigningKey::from_seed(&person.device.to_seed()),
        issue_device_certificate(&person.identity, person.device.public(), "Laptop", 1),
    )
    .unwrap()
}

async fn change(client: &mut Client, owner: &Person, change: Change) -> u64 {
    let entry = client.entry(&owner.identity, change).await;
    client.submit(entry).await.unwrap().sequence
}

async fn create_channel(
    client: &mut Client,
    owner: &Person,
    kind: pb::ChannelKind,
    name: &str,
) -> u64 {
    change(
        client,
        owner,
        Change::CreateChannel(pb::CreateChannel {
            kind: kind.into(),
            name: name.into(),
            ..Default::default()
        }),
    )
    .await
}

/// A member signed in, joined with `code`.
async fn member_joins(
    server: &TestServer,
    owner: &Person,
    owner_client: &mut Client,
    code: &[u8],
) -> (Person, Client) {
    change(owner_client, owner, invite(code)).await;
    let person = Person::new();
    let (mut client, _) = Client::login(server, &person).await;
    let entry = client.entry(&person.identity, join(&person, code)).await;
    client.submit(entry).await.unwrap();
    (person, client)
}

fn deny_member(channel: u64, member: &Person, bits: Permissions) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Member(member.id().to_vec())),
        allow: 0,
        deny: bits.0,
    })
}

/// Who may join `channel`'s call, replayed from the server's entries.
async fn call_readers(client: &mut Client, channel: u64) -> Readers {
    let entries = client.entries().await.unwrap();
    let state = Community::replay(&entries).unwrap();
    Readers::of_call(&state, channel, &|_| None, now())
}

/// The commit bringing `group` to `readers`, with each device's package.
fn reconcile(me: &Device, group: &mut Group, readers: &Readers, others: &[&Device]) -> Commit {
    let packages: BTreeMap<PublicKey, Vec<u8>> = others
        .iter()
        .map(|d| (d.device_key(), d.key_package().unwrap()))
        .collect();
    me.reconcile(group, readers, &|d| packages.get(d).cloned(), false)
        .unwrap()
        .expect("the group needs a commit")
}

fn submit(channel: u64, epoch: u64, commit: &Commit, head: u64, call: bool) -> Request {
    Request::SubmitCommit(pb::SubmitCommit {
        group: 0,
        channel,
        epoch,
        commit: commit.commit.clone(),
        welcome: commit.welcome.clone().unwrap_or_default(),
        head_sequence: head,
        call,
        tree: commit.tree.clone().unwrap_or_default(),
    })
}

async fn commits(client: &mut Client, channel: u64, call: bool) -> Result<pb::Commits, pb::Error> {
    client
        .request(Request::GetCommits(pb::GetCommits {
            group: 0,
            channel,
            from_epoch: 0,
            limit: 0,
            call,
        }))
        .await
        .map(|r| match r {
            Reply::Commits(c) => c,
            other => panic!("unexpected reply {other:?}"),
        })
}

async fn welcome(client: &mut Client, channel: u64, epoch: u64) -> Result<pb::Welcome, pb::Error> {
    client
        .request(Request::GetWelcome(pb::GetWelcome {
            group: 0,
            open: false,
            channel,
            epoch,
            call: true,
        }))
        .await
        .map(|r| match r {
            Reply::Welcome(w) => w,
            other => panic!("unexpected reply {other:?}"),
        })
}

fn accepted(reply: Result<Reply, pb::Error>) -> u64 {
    match reply {
        Ok(Reply::CommitAccepted(a)) => a.epoch,
        other => panic!("expected the commit ordered, got {other:?}"),
    }
}

fn refused(reply: Result<Reply, pb::Error>) -> ErrorCode {
    match reply {
        Err(e) => code(&e),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Whether a CommitOrdered for a call group reaches `client` within
/// `wait`.
async fn hears_call_commit(client: &mut Client, wait: Duration) -> Option<pb::CommitOrdered> {
    tokio::time::timeout(wait, async {
        loop {
            if let pb::event::Event::Commit(c) = client.event().await
                && c.call
            {
                return c;
            }
        }
    })
    .await
    .ok()
}

#[tokio::test]
async fn a_call_groups_commits_are_ordered_from_and_told_to_only_members_who_may_connect() {
    let rooms = empty_room_service().await;
    let (server, owner, mut owner_client) = founded_with_rooms(&rooms).await;
    let lounge = create_channel(&mut owner_client, &owner, pb::ChannelKind::Voice, "Lounge").await;
    let (bob, mut bob_client) = member_joins(&server, &owner, &mut owner_client, b"bob").await;
    let (carol, mut carol_client) =
        member_joins(&server, &owner, &mut owner_client, b"carol").await;
    // Carol may view the lounge and read its text, but not join its call.
    change(
        &mut owner_client,
        &owner,
        deny_member(lounge, &carol, Permissions::CONNECT),
    )
    .await;
    let readers = call_readers(&mut owner_client, lounge).await;
    assert_eq!(readers.devices.len(), 2, "the owner and bob may connect");

    let me = device(&owner);
    let bob_device = device(&bob);
    // Bob's call package reaches the owner through the server, which
    // keeps which package it handed out for Bob's device.
    let bob_package = bob_device.key_package().unwrap();
    let bob_last = bob_device.last_resort_key_package().unwrap();
    publish(&mut bob_client, &[&bob_package], &bob_last, true).await;
    let claimed = claim(&mut owner_client, &bob.device.public(), true)
        .await
        .unwrap();
    let mut group = me.create_call_group(lounge, 0, readers.head).unwrap();
    let add_bob = me
        .reconcile(
            &mut group,
            &readers,
            &|d| (*d == bob.device.public()).then(|| claimed.clone()),
            false,
        )
        .unwrap()
        .expect("the group needs a commit");

    // The framing must say which kind of group the commit is for.
    let as_channel = owner_client
        .request(submit(lounge, 0, &add_bob, readers.head.sequence, false))
        .await;
    assert_eq!(refused(as_channel), ErrorCode::Malformed);

    let epoch = accepted(
        owner_client
            .request(submit(lounge, 0, &add_bob, readers.head.sequence, true))
            .await,
    );
    assert_eq!(epoch, 1);
    group.merge_own_commit(&me).unwrap();

    let told = hears_call_commit(&mut bob_client, Duration::from_secs(5))
        .await
        .expect("bob, who may connect, hears of the commit");
    assert_eq!(
        (told.channel, told.epoch, told.has_welcome),
        (lounge, 0, true)
    );
    assert!(
        hears_call_commit(&mut carol_client, Duration::from_millis(700))
            .await
            .is_none(),
        "carol, who may not connect, hears nothing of the call's group"
    );

    // Bob fetches the welcome and joins; carol fetches nothing.
    let w = welcome(&mut bob_client, lounge, 0).await.unwrap();
    let bob_group = bob_device
        .join(&w.welcome, &w.tree, |_| Ok(readers.clone()))
        .unwrap();
    assert!(bob_group.is_call());
    let page = commits(&mut bob_client, lounge, true).await.unwrap();
    assert_eq!((page.commits.len(), page.epoch, page.start), (1, 1, 0));
    assert!(page.commits[0].call);
    assert_eq!(
        code(&commits(&mut carol_client, lounge, true).await.unwrap_err()),
        ErrorCode::NotPermitted
    );
    assert_eq!(
        code(&welcome(&mut carol_client, lounge, 0).await.unwrap_err()),
        ErrorCode::NotPermitted
    );

    // Carol can't move the call's group either, though she may send in
    // the channel.
    let carol_device = device(&carol);
    let mut hers = carol_device
        .create_call_group(lounge, 1, readers.head)
        .unwrap();
    let mut forged = readers.clone();
    forged.devices.insert(carol.device.public(), carol.id());
    let start_hers = reconcile(&carol_device, &mut hers, &forged, &[&bob_device]);
    assert_eq!(
        refused(
            carol_client
                .request(submit(lounge, 1, &start_hers, readers.head.sequence, true))
                .await
        ),
        ErrorCode::NotPermitted
    );

    // A voice channel has no group of its own for messages: its call's
    // commits never pass for one.
    let err = commits(&mut owner_client, lounge, false).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::NotPermitted as i32);
}

#[tokio::test]
async fn a_channel_without_calls_has_no_call_group() {
    let rooms = empty_room_service().await;
    let (_server, owner, mut owner_client) = founded_with_rooms(&rooms).await;
    let general = create_channel(&mut owner_client, &owner, pb::ChannelKind::Text, "general").await;
    let entries = owner_client.entries().await.unwrap();
    let state = Community::replay(&entries).unwrap();
    let readers = Readers::of_call(&state, general, &|_| None, now());
    let me = device(&owner);
    let mut group = me.create_call_group(general, 0, readers.head).unwrap();
    let mut moved = readers.clone();
    moved.head.sequence = 0;
    let commit = me
        .reconcile(&mut group, &moved, &|_| None, true)
        .unwrap()
        .unwrap();
    assert_eq!(
        refused(
            owner_client
                .request(submit(general, 0, &commit, 0, true))
                .await
        ),
        ErrorCode::NotPermitted
    );
    assert_eq!(
        code(&commits(&mut owner_client, general, true).await.unwrap_err()),
        ErrorCode::NotPermitted
    );
}

/// A stand-in for LiveKit's room service with no rooms, whose
/// ListParticipants answers an empty room, while `holding` is set only
/// once `release` is notified. Counts the ListParticipants asked.
struct RoomService {
    port: u16,
    asked: Arc<AtomicUsize>,
    release: Arc<tokio::sync::Notify>,
    holding: Arc<std::sync::atomic::AtomicBool>,
}

async fn empty_room_service() -> RoomService {
    use axum::routing::post;
    let asked = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(tokio::sync::Notify::new());
    let holding = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (counter, released, held) = (asked.clone(), release.clone(), holding.clone());
    let app = axum::Router::new().route(
        "/twirp/livekit.RoomService/{method}",
        post(
            move |axum::extract::Path(method): axum::extract::Path<String>| {
                let (counter, released, held) = (counter.clone(), released.clone(), held.clone());
                async move {
                    match method.as_str() {
                        "ListRooms" => axum::Json(json!({ "rooms": [] })),
                        "ListParticipants" => {
                            counter.fetch_add(1, Ordering::SeqCst);
                            if held.load(Ordering::SeqCst) {
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(10),
                                    released.notified(),
                                )
                                .await;
                            }
                            axum::Json(json!({ "participants": [] }))
                        }
                        _ => axum::Json(json!({})),
                    }
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    RoomService {
        port,
        asked,
        release,
        holding,
    }
}

/// A community whose server reaches `rooms` as its LiveKit.
async fn founded_with_rooms(rooms: &RoomService) -> (TestServer, Person, Client) {
    let port = rooms.port;
    founded_with(|config| config.livekit = Some(stand_in(port))).await
}

fn stand_in(port: u16) -> LiveKitConfig {
    LiveKitConfig {
        public_url: format!("ws://127.0.0.1:{port}"),
        api_url: format!("http://127.0.0.1:{port}"),
        api_key: "moose".into(),
        api_secret: "a-test-secret-of-at-least-32-chars".into(),
    }
}

/// The owner's call group in `lounge` with bob added, ordered.
async fn call_with_bob(
    server: &TestServer,
    owner: &Person,
    owner_client: &mut Client,
    lounge: u64,
) -> (Device, Group, Readers) {
    let (bob, _bob_client) = member_joins(server, owner, owner_client, b"bob").await;
    let readers = call_readers(owner_client, lounge).await;
    let me = device(owner);
    let mut group = me.create_call_group(lounge, 0, readers.head).unwrap();
    let add = reconcile(&me, &mut group, &readers, &[&device(&bob)]);
    accepted(
        owner_client
            .request(submit(lounge, 0, &add, readers.head.sequence, true))
            .await,
    );
    group.merge_own_commit(&me).unwrap();
    (me, group, readers)
}

#[tokio::test]
async fn an_ended_call_takes_only_a_new_group_never_more_of_the_old() {
    let rooms = empty_room_service().await;
    let (server, owner, mut owner_client) = founded_with_rooms(&rooms).await;
    let lounge = create_channel(&mut owner_client, &owner, pb::ChannelKind::Voice, "Lounge").await;
    let (me, mut old, readers) = call_with_bob(&server, &owner, &mut owner_client, lounge).await;

    // LiveKit reads the room empty: the call is over.
    server
        .app
        .calls
        .refresh_room(&server.app, &server.app.community, lounge)
        .await
        .unwrap();
    let page = commits(&mut owner_client, lounge, true).await.unwrap();
    assert_eq!(
        (page.commits.len(), page.epoch, page.start),
        (0, 1, 1),
        "its commits are gone and the next group starts at its epoch"
    );

    // A device still holding the old group can't carry it on.
    let mut moved = readers.clone();
    moved.head.sequence = readers.head.sequence;
    let more = me
        .reconcile(&mut old, &moved, &|_| None, true)
        .unwrap()
        .unwrap();
    assert_eq!(
        refused(
            owner_client
                .request(submit(lounge, 1, &more, readers.head.sequence, true))
                .await
        ),
        ErrorCode::StaleEpoch
    );
    old.discard_own_commit(&me).unwrap();

    // A new group at the call's epoch is taken.
    let mut fresh = me.create_call_group(lounge, 1, readers.head).unwrap();
    let first = me
        .reconcile(&mut fresh, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    assert_eq!(
        accepted(
            owner_client
                .request(submit(lounge, 1, &first, readers.head.sequence, true))
                .await
        ),
        2
    );
}

/// Reads `lounge`'s call from the stand-in now.
async fn read_room(server: &TestServer, lounge: u64) {
    server
        .app
        .calls
        .refresh_room(&server.app, &server.app.community, lounge)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_call_read_as_empty_before_its_group_moved_keeps_the_group() {
    let rooms = empty_room_service().await;
    let (server, owner, mut owner_client) = founded_with_rooms(&rooms).await;
    let lounge = create_channel(&mut owner_client, &owner, pb::ChannelKind::Voice, "Lounge").await;
    let (me, _first_call, readers) =
        call_with_bob(&server, &owner, &mut owner_client, lounge).await;
    // That call ends, so the channel's row stays for the next one.
    read_room(&server, lounge).await;

    // LiveKit is read (an empty room) before the next call's first
    // commit, but the reading is stored only after it.
    rooms.holding.store(true, Ordering::SeqCst);
    rooms.asked.store(0, Ordering::SeqCst);
    let reading = {
        let app = server.app.clone();
        tokio::spawn(async move { app.calls.refresh_room(&app, &app.community, lounge).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while rooms.asked.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the room is being read");
    let mut second = me.create_call_group(lounge, 1, readers.head).unwrap();
    let first = me
        .reconcile(&mut second, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    accepted(
        owner_client
            .request(submit(lounge, 1, &first, readers.head.sequence, true))
            .await,
    );
    rooms.release.notify_one();
    reading.await.unwrap().unwrap();

    let page = commits(&mut owner_client, lounge, true).await.unwrap();
    assert_eq!(
        (page.commits.len(), page.epoch, page.start),
        (1, 2, 1),
        "a call that began again after the reading keeps its group"
    );
}

#[tokio::test]
async fn a_first_commit_that_loses_a_race_between_processes_is_told_it_is_stale() {
    let rooms = empty_room_service().await;
    let (server, owner, mut owner_client) = founded_with_rooms(&rooms).await;
    let lounge = create_channel(&mut owner_client, &owner, pb::ChannelKind::Voice, "Lounge").await;
    let readers = call_readers(&mut owner_client, lounge).await;
    // What another process leaves when both read no row before either
    // wrote: its commit at epoch 0 stored, while this one still takes the
    // group to be at epoch 0.
    sqlx::query(
        "INSERT INTO call_groups (space, channel, epoch, head_sequence, start_epoch) VALUES (0, $1, 0, 0, 0)",
    )
    .bind(lounge as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO call_commits (space, channel, epoch, commit, head_sequence) VALUES (0, $1, 0, $2, 0)",
    )
    .bind(lounge as i64)
    .bind(vec![0u8])
    .execute(&server.pool)
    .await
    .unwrap();
    let me = device(&owner);
    let mut group = me.create_call_group(lounge, 0, readers.head).unwrap();
    let first = me
        .reconcile(&mut group, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    assert_eq!(
        refused(
            owner_client
                .request(submit(lounge, 0, &first, readers.head.sequence, true))
                .await
        ),
        ErrorCode::StaleEpoch
    );
}

#[tokio::test]
async fn a_server_without_livekit_orders_no_call_group() {
    let (_server, owner, mut owner_client) = founded().await;
    let lounge = create_channel(&mut owner_client, &owner, pb::ChannelKind::Voice, "Lounge").await;
    let readers = call_readers(&mut owner_client, lounge).await;
    let me = device(&owner);
    let mut group = me.create_call_group(lounge, 0, readers.head).unwrap();
    let first = me
        .reconcile(&mut group, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    assert_eq!(
        refused(
            owner_client
                .request(submit(lounge, 0, &first, readers.head.sequence, true))
                .await
        ),
        ErrorCode::Unavailable
    );
}

async fn publish(client: &mut Client, packages: &[&[u8]], last_resort: &[u8], call: bool) {
    let reply = client
        .request(Request::PublishKeyPackages(pb::PublishKeyPackages {
            packages: packages.iter().map(|p| p.to_vec()).collect(),
            last_resort: last_resort.to_vec(),
            call,
        }))
        .await;
    assert!(matches!(reply, Ok(Reply::Ok(_))), "{reply:?}");
}

async fn claim(client: &mut Client, device: &PublicKey, call: bool) -> Option<Vec<u8>> {
    match client
        .request(Request::ClaimKeyPackage(pb::ClaimKeyPackage {
            device_key: device.to_vec(),
            call,
        }))
        .await
    {
        Ok(Reply::KeyPackage(p)) => Some(p.package),
        Err(e) if code(&e) == ErrorCode::NotFound => None,
        other => panic!("unexpected reply {other:?}"),
    }
}

#[tokio::test]
async fn call_packages_are_kept_apart_and_each_publish_replaces_the_last() {
    let (server, owner, mut owner_client) = founded().await;
    let (bob, mut bob_client) = member_joins(&server, &owner, &mut owner_client, b"bob").await;
    let bob_device = bob.device.public();
    publish(&mut bob_client, &[b"channel-1"], b"channel-last", false).await;
    publish(&mut bob_client, &[b"call-1", b"call-2"], b"call-last", true).await;
    // An app that restarted publishes afresh: the call packages it made
    // before are gone, and channel packages are untouched.
    publish(&mut bob_client, &[b"call-3"], b"call-last-2", true).await;

    let calls = [
        claim(&mut owner_client, &bob_device, true).await,
        claim(&mut owner_client, &bob_device, true).await,
        claim(&mut owner_client, &bob_device, true).await,
    ];
    assert_eq!(
        calls,
        [
            Some(b"call-3".to_vec()),
            Some(b"call-last-2".to_vec()),
            Some(b"call-last-2".to_vec()),
        ],
        "only this run's call packages, then its call last-resort package"
    );
    let channels = [
        claim(&mut owner_client, &bob_device, false).await,
        claim(&mut owner_client, &bob_device, false).await,
    ];
    assert_eq!(
        channels,
        [Some(b"channel-1".to_vec()), Some(b"channel-last".to_vec())],
        "a channel claim never takes a call package"
    );
}

/// Who was handed out for calls in this space, and for channels, and whether
/// a row says more of when than the day.
async fn claims(server: &TestServer) -> (i64, i64) {
    let (calls, channels, exact): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE call), count(*) FILTER (WHERE NOT call),
                count(*) FILTER (WHERE claimed_at <> date_trunc('day', now(), 'UTC'))
         FROM claimed_key_packages",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(exact, 0, "a claim's time is kept");
    (calls, channels)
}

#[tokio::test]
async fn whom_key_packages_were_claimed_for_goes_with_the_last_call() {
    let rooms = empty_room_service().await;
    let (server, owner, mut owner_client) = founded_with_rooms(&rooms).await;
    let lounge = create_channel(&mut owner_client, &owner, pb::ChannelKind::Voice, "Lounge").await;
    let (bob, mut bob_client) = member_joins(&server, &owner, &mut owner_client, b"bob").await;
    let (his, hers) = (device(&bob), device(&owner));
    let packages = [(); 2].map(|()| his.key_package().unwrap());
    publish(&mut bob_client, &[&packages[0]], &packages[0], false).await;
    publish(&mut bob_client, &[&packages[1]], &packages[1], true).await;
    let bob_device = bob.device.public();
    claim(&mut owner_client, &bob_device, false).await.unwrap();
    let package = claim(&mut owner_client, &bob_device, true).await.unwrap();

    let readers = call_readers(&mut owner_client, lounge).await;
    let mut group = hers.create_call_group(lounge, 0, readers.head).unwrap();
    let add = hers
        .reconcile(&mut group, &readers, &|_| Some(package.clone()), false)
        .unwrap()
        .unwrap();
    let head = readers.head.sequence;
    let sent = owner_client.request(submit(lounge, 0, &add, head, true));
    accepted(sent.await);
    // While the call runs, he finds his welcome, also when asked again.
    for _ in 0..2 {
        welcome(&mut bob_client, lounge, 0).await.unwrap();
    }
    assert_eq!(claims(&server).await, (1, 1));

    // The call ends while another runs, which a claim may be for as well.
    sqlx::query(
        "INSERT INTO call_rooms (room, space, channel, participants) VALUES ('other', $1, 1, '[]')",
    )
    .bind(server.app.community.space() as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    read_room(&server, lounge).await;
    assert_eq!(claims(&server).await, (1, 1));
    sqlx::query("DELETE FROM call_rooms")
        .execute(&server.pool)
        .await
        .unwrap();
    read_room(&server, lounge).await;
    assert_eq!(
        claims(&server).await,
        (0, 1),
        "a channel's welcome may wait"
    );
}

#[tokio::test]
async fn a_claim_is_forgotten_no_sooner_than_the_commit_that_names_it() {
    let (server, ..) = founded().await;
    // On which day, and what of it is left by the hourly expiry.
    for (call, days, left) in [(true, 1, 1), (true, 3, 0), (false, 30, 1), (false, 32, 0)] {
        sqlx::query("DELETE FROM claimed_key_packages")
            .execute(&server.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO claimed_key_packages (space, device_key, reference, call, claimed_at)
             VALUES (0, '', '', $1, date_trunc('day', now(), 'UTC') - make_interval(days => $2))",
        )
        .bind(call)
        .bind(days)
        .execute(&server.pool)
        .await
        .unwrap();
        let app = &server.app;
        app.delivery.expire(&app.community).await.unwrap();
        let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM claimed_key_packages")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        assert_eq!(kept, left, "for a call: {call}, {days} days ago");
    }
}
