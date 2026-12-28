//! Two server processes serving one community through Valkey, against a
//! real PostgreSQL and Valkey.
//!
//! Set MOOSE_TEST_DATABASE_URL as for the other tests, and
//! MOOSE_TEST_VALKEY_URL to a Valkey (or Redis) the tests may publish
//! on, such as `redis://127.0.0.1:6379`. Every key a test writes starts
//! with its own database's name.

mod common;

use common::*;

fn valkey_url() -> String {
    std::env::var("MOOSE_TEST_VALKEY_URL")
        .expect("set MOOSE_TEST_VALKEY_URL to a Valkey URL, such as redis://127.0.0.1:6379")
}

async fn shared(pool: PgPool) -> TestServer {
    TestServer::start_configured(pool, |config| config.valkey_url = Some(valkey_url())).await
}

/// Two processes on one database, the community founded through the first,
/// with its owner signed in there.
async fn two_processes() -> (TestServer, TestServer, Person, Client) {
    let a = shared(fresh_database().await).await;
    let owner = Person::new();
    let (mut owner_client, _) = Client::login(&a, &owner).await;
    let token = a.claim_token.clone().unwrap();
    owner_client
        .submit_with_token(found(&owner), &token)
        .await
        .unwrap();
    let b = shared(a.pool.clone()).await;
    (a, b, owner, owner_client)
}

/// A member signed in to `server`, joined by an invite the owner made.
async fn member(
    server: &TestServer,
    owner: &Person,
    owner_client: &mut Client,
) -> (Person, Client) {
    let person = Person::new();
    let code = person.id().as_bytes().to_vec();
    let entry = owner_client.entry(&owner.identity, invite(&code)).await;
    owner_client.submit(entry).await.unwrap();
    let (mut client, _) = Client::login(server, &person).await;
    // The invite may reach this process a moment after it was stored.
    let stored = owner_client.head().await.sequence;
    while client.head().await.sequence < stored {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let entry = client.entry(&person.identity, join(&person, &code)).await;
    client.submit(entry.clone()).await.unwrap();
    // Once the owner hears of the join, both processes hold it.
    owner_client
        .event_where(|e| appended(e).filter(|s| *s == entry))
        .await;
    // A member who joins on a connection is shown online from then.
    let id = person.id().to_vec();
    owner_client
        .event_where(|e| presence(e).filter(|(p, online)| *p == id && *online))
        .await;
    (person, client)
}

async fn database_name(pool: &PgPool) -> String {
    sqlx::query_scalar("SELECT current_database()")
        .fetch_one(pool)
        .await
        .unwrap()
}

fn appended(event: pb::event::Event) -> Option<Signed> {
    match event {
        pb::event::Event::EntryAppended(s) => Some(s),
        _ => None,
    }
}

fn presence(event: pb::event::Event) -> Option<(Vec<u8>, bool)> {
    match event {
        pb::event::Event::Presence(p) => Some((p.identity, p.online)),
        _ => None,
    }
}

// -- Tests ----------------------------------------------------------------

#[tokio::test]
async fn an_entry_stored_through_one_process_reaches_members_on_the_other_which_builds_on_it() {
    let (_a, b, owner, mut owner_on_a) = two_processes().await;
    let (mut owner_on_b, _) = Client::login(&b, &owner).await;

    let entry = owner_on_a.entry(&owner.identity, invite(b"one")).await;
    owner_on_a.submit(entry.clone()).await.unwrap();
    // Told at once, not at the next 5-second catch-up.
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        owner_on_b.event_where(|e| appended(e).filter(|s| *s == entry)),
    )
    .await
    .expect("the entry within 2 s");

    // The second process appends on top of the entry the first stored.
    let next = owner_on_b.entry(&owner.identity, invite(b"two")).await;
    assert_eq!(owner_on_b.submit(next.clone()).await.unwrap().sequence, 2);
    owner_on_a
        .event_where(|e| appended(e).filter(|s| *s == next))
        .await;
}

#[tokio::test]
async fn an_entry_built_on_a_stale_head_is_refused_as_stale_by_either_process() {
    let (_a, b, owner, mut owner_on_a) = two_processes().await;
    let (mut owner_on_b, _) = Client::login(&b, &owner).await;
    let first = owner_on_a.entry(&owner.identity, invite(b"one")).await;
    let rival = owner_on_b.entry(&owner.identity, invite(b"two")).await;
    owner_on_a.submit(first).await.unwrap();
    let err = owner_on_b.submit(rival).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::StaleHead);
}

#[tokio::test]
async fn an_event_made_on_one_process_reaches_only_its_audience_on_the_other() {
    let (_a, b, owner, mut owner_on_a) = two_processes().await;
    let (_alice, mut alice_on_b) = member(&b, &owner, &mut owner_on_a).await;
    let (mut outsider_on_b, _) = Client::login(&b, &Person::new()).await;

    let entries = owner_on_a.entries().await.unwrap();
    let state = Community::replay(&entries).unwrap();
    let attestation = sign_attestation(&owner.identity, &state, now());
    owner_on_a
        .request(Request::Attest(pb::Attest {
            attestation: Some(attestation.clone()),
        }))
        .await
        .unwrap();
    let heard = alice_on_b
        .event_where(|e| match e {
            pb::event::Event::Attestation(a) => Some(a),
            _ => None,
        })
        .await;
    assert_eq!(heard.attestation, Some(attestation));
    assert_eq!(heard.signer, owner.id().to_vec());

    // Someone who is not a member hears nothing, from either process.
    outsider_on_b.head().await;
    assert!(
        outsider_on_b.events.is_empty(),
        "{:?}",
        outsider_on_b.events
    );
}

#[tokio::test]
async fn presence_spans_processes() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    let (alice, alice_on_b) = member(&b, &owner, &mut owner_on_a).await;
    let alice_id = alice.id().to_vec();
    let of_alice = |e| presence(e).filter(|(id, _)| *id == alice_id);

    let online = |reply| match reply {
        Reply::Online(online) => online.identities,
        other => panic!("unexpected reply {other:?}"),
    };
    let listed = online(
        owner_on_a
            .request(Request::GetPresence(pb::GetPresence {}))
            .await
            .unwrap(),
    );
    assert!(listed.contains(&alice_id) && listed.contains(&owner.id().to_vec()));

    // Connected to both processes, the identity goes offline once, when
    // its last connection closes.
    let (alice_on_a, _) = Client::login(&a, &alice).await;
    drop(alice_on_b);
    drop(alice_on_a);
    assert_eq!(
        owner_on_a.event_where(of_alice).await,
        (alice_id.clone(), false)
    );
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    owner_on_a.head().await;
    let more: Vec<_> = std::mem::take(&mut owner_on_a.events)
        .into_iter()
        .filter_map(|e| of_alice(e.event?))
        .collect();
    assert!(more.is_empty(), "{more:?}");

    // Back on the other process, the owner hears of it.
    let (_alice_on_b, _) = Client::login(&b, &alice).await;
    assert_eq!(owner_on_a.event_where(of_alice).await, (alice_id, true));
}

async fn hide(client: &mut Client, hidden: bool) {
    let request = Request::SetStatus(pb::SetStatus {
        hidden: Some(hidden),
        ..Default::default()
    });
    client.request(request).await.unwrap();
}

/// Whoever appears offline does on every process, whichever took it and
/// whichever they come back on, also once Valkey's sets are made again.
#[tokio::test]
async fn someone_who_appears_offline_does_on_every_process() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    let (alice, mut alice_on_b) = member(&b, &owner, &mut owner_on_a).await;
    let (_bob, mut bob_on_b) = member(&b, &owner, &mut owner_on_a).await;
    let id = alice.id().to_vec();
    let listed = async |client: &mut Client| {
        let ask = Request::GetPresence(pb::GetPresence {});
        match client.request(ask).await.unwrap() {
            Reply::Online(online) => online.identities.contains(&id),
            other => panic!("unexpected reply {other:?}"),
        }
    };
    let told = async |client: &mut Client, wait: u64| {
        tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
        client.head().await;
        let events = std::mem::take(&mut client.events).into_iter();
        let of_her = events.filter_map(|e| presence(e.event?));
        let of_her = of_her.filter(|(who, _)| *who == id);
        of_her.map(|(_, online)| online).collect::<Vec<_>>()
    };
    told(&mut owner_on_a, 500).await;
    told(&mut bob_on_b, 0).await;

    hide(&mut alice_on_b, true).await;
    assert_eq!(told(&mut owner_on_a, 500).await, [false]);
    assert_eq!(told(&mut bob_on_b, 0).await, [false]);
    let (mut alice_on_a, ready) = Client::login_saying(&a, &alice, pb::Hidden::NotKnown).await;
    assert!(ready.hidden);
    // Through a beat of each process.
    assert_eq!(told(&mut owner_on_a, 6000).await, Vec::<bool>::new());
    assert_eq!(told(&mut bob_on_b, 0).await, Vec::<bool>::new());
    assert!(!listed(&mut owner_on_a).await && !listed(&mut bob_on_b).await);

    hide(&mut alice_on_a, false).await;
    assert_eq!(told(&mut owner_on_a, 500).await, [true]);
    assert_eq!(told(&mut bob_on_b, 0).await, [true]);
    assert!(listed(&mut owner_on_a).await && listed(&mut bob_on_b).await);

    // Hidden while on the other, then gone from both, and back.
    hide(&mut alice_on_a, true).await;
    assert_eq!(told(&mut owner_on_a, 500).await, [false]);
    drop((alice_on_a, alice_on_b));
    let _back = Client::login_saying(&b, &alice, pb::Hidden::NotKnown).await;
    assert_eq!(told(&mut owner_on_a, 1000).await, Vec::<bool>::new());
    assert!(!listed(&mut owner_on_a).await);
}

/// Whoever members were shown goes offline on every process on hiding, also
/// where the process that took it doesn't find them connected yet; of
/// someone they weren't shown they are told nothing.
#[tokio::test]
async fn hiding_shows_only_to_those_who_were_shown_someone() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    let (alice, mut alice_on_b) = member(&b, &owner, &mut owner_on_a).await;
    let (bob, bob_on_b) = member(&b, &owner, &mut owner_on_a).await;
    drop(bob_on_b);
    owner_on_a
        .event_where(|e| presence(e).filter(|(id, online)| *id == bob.id().to_vec() && !online))
        .await;
    let (mut bob_on_b, _) = Client::login_saying(&b, &bob, pb::Hidden::Yes).await;
    hide(&mut bob_on_b, true).await;
    assert_eq!(told_of(&mut owner_on_a, &bob).await, Vec::<bool>::new());

    told_of(&mut owner_on_a, &alice).await;
    // As before Valkey took in that she came.
    let prefix = format!("moose:{DOMAIN}:{}:", database_name(&a.pool).await);
    let valkey = redis::Client::open(valkey_url()).unwrap();
    let mut conn = valkey.get_multiplexed_async_connection().await.unwrap();
    let find = redis::cmd("KEYS")
        .arg(format!("{prefix}presence:*"))
        .to_owned();
    let sets: Vec<String> = find.query_async(&mut conn).await.unwrap();
    let mut forget = redis::cmd("DEL");
    let _: () = forget.arg(sets).query_async(&mut conn).await.unwrap();
    hide(&mut alice_on_b, true).await;
    assert_eq!(told_of(&mut owner_on_a, &alice).await, [false]);
}

/// Presence of `person` that `client` was told of since the last time.
async fn told_of(client: &mut Client, person: &Person) -> Vec<bool> {
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    client.head().await;
    let events = std::mem::take(&mut client.events).into_iter();
    let events = events.filter_map(|e| presence(e.event?));
    let of_them = events.filter(|(who, _)| *who == person.id().to_vec());
    of_them.map(|(_, online)| online).collect()
}

/// Whoever hides in the community and closes before saying so in a
/// conversation goes offline there on both processes, as they were shown.
#[tokio::test]
async fn whoever_goes_before_hiding_in_a_conversation_goes_offline_there() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    let (alice, mut alice_on_a) = member(&a, &owner, &mut owner_on_a).await;
    make_home_account(&a, &owner, "owner").await;
    let space = owner_on_a.create_space(pb::SpaceKind::Group).await.unwrap();
    owner_on_a.open_space(space).await.unwrap();
    let found = found_conversation(&owner, pb::SpaceKind::Group);
    owner_on_a.submit(found).await.unwrap();
    let (mut owner_on_b, _) = Client::login(&b, &owner).await;
    owner_on_b.open_space(space).await.unwrap();
    let invited = invite_for(b"alice", &alice);
    let entry = owner_on_a.entry(&owner.identity, invited).await;
    owner_on_a.submit(entry).await.unwrap();
    alice_on_a.open_space(space).await.unwrap();
    let joined = join(&alice, b"alice");
    let entry = alice_on_a.entry(&alice.identity, joined).await;
    alice_on_a.submit(entry).await.unwrap();
    assert_eq!(told_of(&mut owner_on_b, &alice).await.last(), Some(&true));

    alice_on_a.space = 0;
    hide(&mut alice_on_a, true).await;
    for owner in [&mut owner_on_a, &mut owner_on_b] {
        told_of(owner, &alice).await;
    }
    drop(alice_on_a);
    for owner in [&mut owner_on_a, &mut owner_on_b] {
        assert_eq!(told_of(owner, &alice).await, [false]);
    }
}

/// After a gap nobody counts as shown, also where who appears offline can't
/// be read: whoever goes then is told of to nobody who came since.
#[tokio::test]
async fn after_a_gap_nobody_counts_as_shown_though_the_database_fails() {
    let (a, _b, owner, mut owner_on_a) = two_processes().await;
    let channel = format!("moose:{DOMAIN}:{}:events", database_name(&a.pool).await);
    let valkey = redis::Client::open(valkey_url()).unwrap();
    let conn = valkey.get_multiplexed_async_connection().await.unwrap();
    // A notice of one more process, about no space here.
    let notice = async |number: u64| {
        let mut notice = vec![2u8];
        notice.extend_from_slice(&[7; 16]);
        notice.extend_from_slice(&number.to_be_bytes());
        notice.extend_from_slice(&77u64.to_be_bytes());
        let mut publish = redis::cmd("PUBLISH");
        publish.arg(&channel).arg(notice);
        let _: i64 = publish.query_async(&mut conn.clone()).await.unwrap();
    };
    notice(1).await;
    // Alice's process hears that one's third alone, and so of no gap.
    let c = shared(a.pool.clone()).await;
    let (alice, alice_on_c) = member(&c, &owner, &mut owner_on_a).await;
    sqlx::query("ALTER TABLE member_statuses RENAME TO gone_statuses")
        .execute(&a.pool)
        .await
        .unwrap();
    notice(3).await;
    while let Some(Ok(frame)) = owner_on_a.socket.next().await {
        if matches!(frame, WsMessage::Close(_)) {
            break;
        }
    }
    let (mut owner_on_a, _) = Client::login(&a, &owner).await;
    drop(alice_on_c);
    assert_eq!(told_of(&mut owner_on_a, &alice).await, [] as [bool; 0]);
}

/// An account's devices on two processes hear of each other's use.
#[tokio::test]
async fn whether_an_account_is_in_use_spans_processes() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    let (alice, joined) = member(&b, &owner, &mut owner_on_a).await;
    drop(joined);
    make_home_account(&a, &alice, "alice").await;
    let (mut on_a, _) = Client::login(&a, &alice).await;
    let (mut on_b, _) = Client::login(&b, &alice).await;
    async fn idle(client: &mut Client, idle: bool) {
        let ask = Request::SetIdle(pb::SetIdle { idle });
        client.request(ask).await.unwrap();
    }
    async fn until_active(client: &mut Client, active: bool) {
        let said = client.event_where(|e| match e {
            pb::event::Event::AccountActivity(a) => (a.active == active).then_some(()),
            _ => None,
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), said)
            .await
            .expect("told within 5 s");
    }
    idle(&mut on_a, true).await;
    idle(&mut on_b, false).await;
    until_active(&mut on_a, true).await;
    idle(&mut on_b, true).await;
    until_active(&mut on_a, false).await;
}

#[tokio::test]
async fn identities_only_a_stopped_process_held_go_offline() {
    let (a, _b, owner, mut owner_on_a) = two_processes().await;
    // Presence goes only to fellow members: one who signed off here.
    let (gone, gone_client) = member(&a, &owner, &mut owner_on_a).await;
    let gone_id = gone.id().to_vec();
    drop(gone_client);
    assert_eq!(
        owner_on_a
            .event_where(|e| presence(e).filter(|(id, online)| *id == gone_id && !online))
            .await,
        (gone_id.clone(), false)
    );
    // A process that stopped without closing its connections.
    let prefix = format!("moose:{DOMAIN}:{}:", database_name(&a.pool).await);
    let valkey = redis::Client::open(valkey_url()).unwrap();
    let mut conn = valkey.get_multiplexed_async_connection().await.unwrap();
    let _: () = redis::pipe()
        .cmd("ZADD")
        .arg(format!("{prefix}processes"))
        .arg(0)
        .arg("stopped")
        .ignore()
        .cmd("SADD")
        .arg(format!("{prefix}presence:stopped"))
        .arg(gone_id.as_slice())
        .ignore()
        .query_async(&mut conn)
        .await
        .unwrap();

    // Within one refresh (5 seconds).
    let offline = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        owner_on_a.event_where(|e| presence(e).filter(|(id, _)| *id == gone_id)),
    )
    .await
    .expect("offline within 8 s");
    assert_eq!(offline, (gone_id, false));
}

#[tokio::test]
async fn each_beat_repairs_presence_sets_and_members_hear_what_changed() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    let (alice, _alice_on_b) = member(&b, &owner, &mut owner_on_a).await;
    let alice_id = alice.id().to_vec();
    // Presence goes only to fellow members: one who signed off.
    let (bob, bob_client) = member(&a, &owner, &mut owner_on_a).await;
    let ghost = bob.id().to_vec();
    drop(bob_client);
    owner_on_a
        .event_where(|e| presence(e).filter(|(id, online)| *id == ghost && !online))
        .await;
    let prefix = format!("moose:{DOMAIN}:{}:", database_name(&a.pool).await);
    let valkey = redis::Client::open(valkey_url()).unwrap();
    let mut conn = valkey.get_multiplexed_async_connection().await.unwrap();
    let processes: Vec<String> = redis::cmd("ZRANGE")
        .arg(format!("{prefix}processes"))
        .arg(0)
        .arg(-1)
        .query_async(&mut conn)
        .await
        .unwrap();
    assert_eq!(processes.len(), 2);
    // Valkey loses alice from every set, and gains someone never connected.
    for process in &processes {
        let set = format!("{prefix}presence:{process}");
        let _: () = redis::pipe()
            .cmd("SREM")
            .arg(&set)
            .arg(alice_id.as_slice())
            .ignore()
            .cmd("SADD")
            .arg(&set)
            .arg(ghost.as_slice())
            .ignore()
            .query_async(&mut conn)
            .await
            .unwrap();
    }
    let mut heard = std::collections::BTreeSet::new();
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        while heard.len() < 2 {
            let p = owner_on_a.event_where(presence).await;
            if p.0 == alice_id || p.0 == ghost {
                heard.insert(p);
            }
        }
    })
    .await
    .expect("both repairs within 8 s");
    assert_eq!(
        heard,
        [(alice_id, true), (ghost, false)].into_iter().collect()
    );
}

#[tokio::test]
async fn a_gap_in_another_process_s_events_makes_clients_here_reconnect() {
    let (a, b, owner, _owner_on_a) = two_processes().await;
    let (mut owner_on_b, _) = Client::login(&b, &owner).await;
    let channel = format!("moose:{DOMAIN}:{}:events", database_name(&a.pool).await);
    let valkey = redis::Client::open(valkey_url()).unwrap();
    let mut conn = valkey.get_multiplexed_async_connection().await.unwrap();
    // Log notices from a third process, numbered 1, 2, then 4.
    let notice = |number: u64| {
        let mut m = vec![2u8];
        m.extend_from_slice(&[7; 16]);
        m.extend_from_slice(&number.to_be_bytes());
        // About the community's log.
        m.extend_from_slice(&0u64.to_be_bytes());
        m
    };
    for number in [1, 2] {
        let _: i64 = redis::cmd("PUBLISH")
            .arg(&channel)
            .arg(notice(number))
            .query_async(&mut conn)
            .await
            .unwrap();
    }
    // In order: the connection stays open.
    owner_on_b.head().await;
    let _: i64 = redis::cmd("PUBLISH")
        .arg(&channel)
        .arg(notice(4))
        .query_async(&mut conn)
        .await
        .unwrap();
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match owner_on_b.socket.next().await {
                None | Some(Err(_)) | Some(Ok(WsMessage::Close(_))) => break,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the connection was not closed");
}

/// A TCP proxy to Valkey that can be frozen: then every connection, open
/// or new, stays open but carries nothing, as in a network partition.
struct Proxy {
    url: String,
    frozen: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Proxy {
    async fn start() -> Self {
        use std::sync::atomic::Ordering;
        let target = valkey_url()
            .trim_start_matches("redis://")
            .trim_end_matches('/')
            .to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("redis://{}", listener.local_addr().unwrap());
        let frozen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = frozen.clone();
        tokio::spawn(async move {
            loop {
                let (client, _) = listener.accept().await.unwrap();
                let (target, flag) = (target.clone(), flag.clone());
                tokio::spawn(async move {
                    let server = tokio::net::TcpStream::connect(target).await.unwrap();
                    let (cr, cw) = client.into_split();
                    let (sr, sw) = server.into_split();
                    let pump = |mut r: tokio::net::tcp::OwnedReadHalf,
                                mut w: tokio::net::tcp::OwnedWriteHalf,
                                flag: std::sync::Arc<std::sync::atomic::AtomicBool>| async move {
                        use tokio::io::{AsyncReadExt, AsyncWriteExt};
                        let mut buf = vec![0; 65536];
                        loop {
                            let n = match r.read(&mut buf).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => n,
                            };
                            if flag.load(Ordering::SeqCst) {
                                std::future::pending::<()>().await;
                            }
                            if w.write_all(&buf[..n]).await.is_err() {
                                return;
                            }
                        }
                    };
                    tokio::join!(pump(cr, sw, flag.clone()), pump(sr, cw, flag));
                });
            }
        });
        Proxy { url, frozen }
    }

    fn freeze(&self) {
        self.frozen.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn thaw(&self) {
        self.frozen
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn closes_within(client: &mut Client, secs: u64) -> bool {
    tokio::time::timeout(std::time::Duration::from_secs(secs), async {
        loop {
            match client.socket.next().await {
                None | Some(Err(_)) | Some(Ok(WsMessage::Close(_))) => break,
                Some(Ok(_)) => continue,
            }
        }
    })
    .await
    .is_ok()
}

#[tokio::test]
async fn a_process_cut_off_from_valkey_sends_its_clients_away_and_the_others_catch_up() {
    let proxy = Proxy::start().await;
    let pool = fresh_database().await;
    let a = TestServer::start_configured(pool.clone(), |config| {
        config.valkey_url = Some(proxy.url.clone())
    })
    .await;
    let owner = Person::new();
    let (mut owner_on_a, _) = Client::login(&a, &owner).await;
    let token = a.claim_token.clone().unwrap();
    owner_on_a
        .submit_with_token(found(&owner), &token)
        .await
        .unwrap();
    let b = shared(pool).await;
    let (_alice, mut alice_on_b) = member(&b, &owner, &mut owner_on_a).await;
    // Both processes have heard each other's beats.
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;

    proxy.freeze();
    // Events made on the process that can't publish never reach the other
    // process's users, so they reconnect to catch up from the database.
    assert!(
        closes_within(&mut alice_on_b, 25).await,
        "alice was not told"
    );
    // The cut-off process turns new connections away, so they go to
    // another process.
    let refused = reqwest::get(format!("http://{}/healthz", a.addr))
        .await
        .unwrap()
        .status();
    assert_eq!(refused, reqwest::StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        closes_within(&mut owner_on_a, 15).await,
        "the owner was not moved"
    );
}

/// A process that hasn't heard yet that a channel moved to another group
/// doesn't take the group it left for one left behind, which its devices
/// would start again.
#[tokio::test]
async fn a_process_behind_the_log_calls_no_group_in_use_left_behind() {
    let proxy = Proxy::start().await;
    let a = shared(fresh_database().await).await;
    let owner = Person::new();
    let (mut on_a, _) = Client::login(&a, &owner).await;
    let token = a.claim_token.clone().unwrap();
    on_a.submit_with_token(found(&owner), &token).await.unwrap();
    let bob = Person::new();
    let entry = on_a.entry(&owner.identity, invite(b"welcome")).await;
    on_a.submit(entry).await.unwrap();
    let (mut bob_on_a, _) = Client::login(&a, &bob).await;
    let entry = bob_on_a.entry(&bob.identity, join(&bob, b"welcome")).await;
    bob_on_a.submit(entry).await.unwrap();
    let mut channels = [0i64; 2];
    for (id, name) in channels.iter_mut().zip(["general", "random"]) {
        let channel = Change::CreateChannel(pb::CreateChannel {
            name: name.into(),
            kind: pb::ChannelKind::Text as i32,
            ..Default::default()
        });
        let entry = on_a.entry(&owner.identity, channel).await;
        *id = on_a.submit(entry).await.unwrap().sequence as i64;
    }
    let [general, random] = channels;
    // Both in one group, at its fifth epoch.
    sqlx::query(
        "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch)
         VALUES (0, $1, 5, $2, 0)",
    )
    .bind(general)
    .bind(random)
    .execute(&a.pool)
    .await
    .unwrap();
    let placed = |channel: i64, start: i64, group: i64| {
        sqlx::query(
            "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
             VALUES (0, $1, $2, $3, 0)",
        )
        .bind(channel)
        .bind(start)
        .bind(group)
        .execute(&a.pool)
    };
    placed(general, 0, general).await.unwrap();
    placed(random, 0, general).await.unwrap();
    let b = TestServer::start_configured(a.pool.clone(), |config| {
        config.valkey_url = Some(proxy.url.clone())
    })
    .await;
    let (mut on_b, _) = Client::login(&b, &owner).await;
    let commits = async |on_b: &mut Client| {
        let request = Request::GetCommits(pb::GetCommits {
            channel: general as u64,
            ..Default::default()
        });
        match on_b.request(request).await.unwrap() {
            Reply::Commits(c) => c.epoch,
            other => panic!("unexpected reply {other:?}"),
        }
    };
    assert_eq!(commits(&mut on_b).await, 5);

    // Nothing tells it of the next entry but its own look at the log, every
    // few seconds.
    proxy.freeze();
    let hidden = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(random as u64)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_core::community::EVERYONE,
        )),
        allow: 0,
        deny: moose_core::permissions::Permissions::VIEW_CHANNEL.0,
    });
    let entry = on_a.entry(&owner.identity, hidden).await;
    on_a.submit(entry).await.unwrap();
    placed(random, 6, random).await.unwrap();
    assert_eq!(commits(&mut on_b).await, 5);
}

#[tokio::test]
async fn when_valkey_fails_for_every_process_all_keep_serving() {
    let proxy = Proxy::start().await;
    let pool = fresh_database().await;
    let through_proxy = |config: &mut Config| config.valkey_url = Some(proxy.url.clone());
    let a = TestServer::start_configured(pool.clone(), through_proxy).await;
    // Beats out of step, as processes started apart have them.
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    let b = TestServer::start_configured(pool, through_proxy).await;
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    proxy.freeze();
    // Through the moments each finds itself cut off.
    tokio::time::sleep(std::time::Duration::from_secs(14)).await;
    for _ in 0..8 {
        for server in [&a, &b] {
            let health = reqwest::get(format!("http://{}/healthz", server.addr))
                .await
                .unwrap()
                .status();
            assert_eq!(health, reqwest::StatusCode::OK);
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    for server in [&a, &b] {
        // Signing in still works.
        Client::login(server, &Person::new()).await;
    }
}

async fn healthz(server: &TestServer) -> reqwest::StatusCode {
    reqwest::get(format!("http://{}/healthz", server.addr))
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn a_process_once_cut_off_alone_keeps_serving_when_valkey_later_fails_for_every_process() {
    use std::time::Duration;
    let (pa, pb) = (Proxy::start().await, Proxy::start().await);
    let pool = fresh_database().await;
    let (ua, ub) = (pa.url.clone(), pb.url.clone());
    let a = TestServer::start_configured(pool.clone(), move |c: &mut Config| {
        c.valkey_url = Some(ua.clone())
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let b =
        TestServer::start_configured(pool, move |c: &mut Config| c.valkey_url = Some(ub.clone()))
            .await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    // Only a is cut off, so it sends its clients to b.
    pa.freeze();
    let t = std::time::Instant::now();
    while healthz(&a).await != reqwest::StatusCode::SERVICE_UNAVAILABLE {
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "a never refused while cut off alone"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    pa.thaw();
    let t = std::time::Instant::now();
    while healthz(&a).await != reqwest::StatusCode::OK {
        assert!(t.elapsed() < Duration::from_secs(40), "a never recovered");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    tokio::time::sleep(Duration::from_secs(8)).await;
    // Now Valkey fails for both: neither may turn anyone away.
    pa.freeze();
    pb.freeze();
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_secs(25) {
        for server in [&a, &b] {
            assert_eq!(healthz(server).await, reqwest::StatusCode::OK);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_process_starts_and_serves_while_valkey_is_unreachable() {
    // Nothing listens there.
    let unused = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("redis://{}", unused.local_addr().unwrap());
    drop(unused);
    let server = TestServer::start_configured(fresh_database().await, move |c: &mut Config| {
        c.valkey_url = Some(url.clone())
    })
    .await;
    // Alone, it serves once it has read the database.
    let t = std::time::Instant::now();
    while healthz(&server).await != reqwest::StatusCode::OK {
        assert!(
            t.elapsed() < std::time::Duration::from_secs(5),
            "never served"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let owner = Person::new();
    let (mut client, _) = Client::login(&server, &owner).await;
    let token = server.claim_token.clone().unwrap();
    client
        .submit_with_token(found(&owner), &token)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_process_starting_cut_off_while_another_reaches_valkey_turns_connections_away() {
    let a = shared(fresh_database().await).await;
    // a's own beat has come back and is recorded.
    tokio::time::sleep(std::time::Duration::from_secs(6)).await;
    let unused = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("redis://{}", unused.local_addr().unwrap());
    drop(unused);
    let b = TestServer::start_configured(a.pool.clone(), move |c: &mut Config| {
        c.valkey_url = Some(url.clone())
    })
    .await;
    // Events made on b would reach no one on a, and a would never know.
    assert_eq!(healthz(&b).await, reqwest::StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_conversation_made_through_one_process_is_used_through_the_other() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    make_home_account(&a, &owner, "owner").await;
    let space = owner_on_a.create_space(pb::SpaceKind::Group).await.unwrap();
    owner_on_a.open_space(space).await.unwrap();
    owner_on_a
        .submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    let bob = Person::new();
    let entry = owner_on_a
        .entry(&owner.identity, invite_for(b"for-bob", &bob))
        .await;
    owner_on_a.submit(entry).await.unwrap();

    // Process b never loaded the conversation: it does when Bob opens it.
    let (mut bob_on_b, _) = Client::login(&b, &bob).await;
    let ready = bob_on_b.open_space(space).await.unwrap();
    assert!(!ready.member && !ready.needs_founding);
    let joined = bob_on_b.entry(&bob.identity, join(&bob, b"for-bob")).await;
    bob_on_b.submit(joined.clone()).await.unwrap();
    // The join reaches the owner on a, in the conversation.
    let heard = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        owner_on_a.event_where(|e| appended(e).filter(|s| *s == joined)),
    )
    .await
    .expect("the join within 2 s");
    assert_eq!(heard, joined);

    // An entry stored through a reaches Bob on b, in the conversation.
    let left = owner_on_a
        .entry(&owner.identity, Change::Leave(pb::Leave {}))
        .await;
    owner_on_a.submit(left.clone()).await.unwrap();
    let heard = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        bob_on_b.event_where(|e| appended(e).filter(|s| *s == left)),
    )
    .await
    .expect("the owner's leave within 2 s");
    assert_eq!(heard, left);
}

#[tokio::test]
async fn a_conversation_deleted_through_one_process_is_gone_through_the_other() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    make_home_account(&a, &owner, "owner").await;
    let space = owner_on_a
        .create_space(pb::SpaceKind::Direct)
        .await
        .unwrap();
    // Loaded on b too, by the owner opening it there.
    let (mut owner_on_b, _) = Client::login(&b, &owner).await;
    owner_on_b.open_space(space).await.unwrap();
    sqlx::query("UPDATE spaces SET created_at = now() - interval '25 hours' WHERE id = $1")
        .bind(space as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    a.app.spaces.sweep(true).await.unwrap();

    // Founding through b, which still holds it, is refused as gone.
    let refused = owner_on_b
        .submit(found_conversation(&owner, pb::SpaceKind::Direct))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotFound);
    let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_log WHERE space = $1")
        .bind(space as i64)
        .fetch_one(&a.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
    assert_eq!(
        code(&owner_on_b.open_space(space).await.unwrap_err()),
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn what_a_write_stored_just_as_another_process_deleted_its_conversation_is_cleared() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    make_home_account(&a, &owner, "owner").await;
    let space = owner_on_a
        .create_space(pb::SpaceKind::Direct)
        .await
        .unwrap();
    let (mut owner_on_b, _) = Client::login(&b, &owner).await;
    owner_on_b.open_space(space).await.unwrap();
    sqlx::query("UPDATE spaces SET created_at = now() - interval '25 hours' WHERE id = $1")
        .bind(space as i64)
        .execute(&a.pool)
        .await
        .unwrap();
    // A write on b that passed its checks before b learned of the delete
    // holds b's write gate until it is stored, however soon b learns.
    let on_b = b.app.spaces.loaded(space).await.unwrap();
    let gate = on_b.write_gate().await.unwrap();
    a.app.spaces.sweep(true).await.unwrap();
    sqlx::query("INSERT INTO key_packages (space, device_key, package) VALUES ($1, $2, $3)")
        .bind(space as i64)
        .bind([7u8; 32].as_slice())
        .bind([1u8].as_slice())
        .execute(&a.pool)
        .await
        .unwrap();
    drop(gate);
    // b hears of the delete and clears it.
    let cleared = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            let left: i64 =
                sqlx::query_scalar("SELECT count(*) FROM key_packages WHERE space = $1")
                    .bind(space as i64)
                    .fetch_one(&a.pool)
                    .await
                    .unwrap();
            if left == 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(
        cleared.is_ok(),
        "the stray write is still there after a minute"
    );
}

#[tokio::test]
async fn a_new_identity_document_reaches_conversations_the_publishing_process_never_loaded() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    make_home_account(&a, &owner, "owner").await;
    let space = owner_on_a.create_space(pb::SpaceKind::Group).await.unwrap();
    owner_on_a.open_space(space).await.unwrap();
    owner_on_a
        .submit(found_conversation(&owner, pb::SpaceKind::Group))
        .await
        .unwrap();
    let bob = Person::new();
    let entry = owner_on_a
        .entry(&owner.identity, invite_for(b"for-bob", &bob))
        .await;
    owner_on_a.submit(entry).await.unwrap();
    let (mut bob_on_a, _) = Client::login(&a, &bob).await;
    bob_on_a.open_space(space).await.unwrap();
    let joined = bob_on_a.entry(&bob.identity, join(&bob, b"for-bob")).await;
    bob_on_a.submit(joined).await.unwrap();
    let (mut owner_on_b, _) = Client::login(&b, &owner).await;
    assert!(
        b.app.spaces.loaded(space).await.is_none(),
        "b loaded the conversation, so this test shows nothing"
    );
    bob_on_a.events.clear();
    owner_on_b
        .request(Request::PublishIdentity(pb::PublishIdentity {
            identity_document: Some(owner.document(2, vec![])),
        }))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if let Frame::Event(e) = bob_on_a.frame().await
                && matches!(e.event, Some(pb::event::Event::IdentityUpdated(_)))
            {
                return;
            }
        }
    })
    .await
    .expect("Bob, on a, hears of the owner's new document within 3 s");
}

#[tokio::test]
async fn a_member_joining_again_on_one_process_has_their_other_device_on_the_other_connect_again() {
    let (a, b, owner, mut owner_on_a) = two_processes().await;
    let bob = Person::new();
    let phone = Person {
        identity: SigningKey::from_seed(&bob.identity.to_seed()),
        device: SigningKey::generate(),
        recovery: RecoveryKey::generate(),
    };
    let document = sign_document(
        &bob.identity,
        &DocumentContent {
            recovery: bob.recovery.public(),
            address: Address::parse("bob@home.example").unwrap(),
            display_name: "Bob".into(),
            devices: [bob.device.public(), phone.device.public()]
                .map(|d| issue_device_certificate(&bob.identity, d, "Device", 1))
                .to_vec(),
            revoked: vec![],
            version: 1,
        },
    );
    let joining = |code: &[u8]| {
        Change::Join(pb::Join {
            invite_code: code.to_vec(),
            identity_document: Some(document.clone()),
            ..Default::default()
        })
    };
    let (mut laptop_on_a, ready) = Client::login_with(&a, &bob, document.clone()).await;
    ready.unwrap();
    for code in [b"first", b"again"] {
        let entry = owner_on_a.entry(&owner.identity, invite(code)).await;
        owner_on_a.submit(entry).await.unwrap();
    }
    let entry = laptop_on_a.entry(&bob.identity, joining(b"first")).await;
    laptop_on_a.submit(entry).await.unwrap();
    let (mut phone_on_b, ready) = Client::login_with(&b, &phone, document.clone()).await;
    ready.unwrap();
    // The join may reach this process a moment after it was stored.
    // Asked seldom enough that the server's limit on requests isn't met.
    let stored = laptop_on_a.head().await.sequence;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while phone_on_b.head().await.sequence < stored {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("the join reaches the other process within 10 s");
    // A real one, since it names its device: the hourly upkeep deletes one
    // whose member is out, and then closes that device's connection.
    phone_on_b
        .request(Request::PublishKeyPackages(pb::PublishKeyPackages {
            last_resort: device(&phone).last_resort_key_package().unwrap(),
            ..Default::default()
        }))
        .await
        .unwrap();

    let leave = laptop_on_a
        .entry(&bob.identity, Change::Leave(pb::Leave {}))
        .await;
    laptop_on_a.submit(leave).await.unwrap();
    let entry = laptop_on_a.entry(&bob.identity, joining(b"again")).await;
    laptop_on_a.submit(entry).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !matches!(
            phone_on_b.socket.next().await,
            None | Some(Err(_)) | Some(Ok(WsMessage::Close(_)))
        ) {}
    })
    .await
    .expect("the phone's connection closes within 2 s");
    // The device that joined stays connected.
    laptop_on_a.head().await;
}
