//! What one person, one network and one other server may take of this
//! server, so that nobody's use, meant or not, stops the others'.

mod common;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::kept::*;
use common::*;
use moose_core::account::Suite;
use moose_core::address::Host;
use moose_server::config::LiveKitConfig;
use moose_server::gateway::now_seconds;
use opaque_ke::ClientRegistration;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

fn url(server: &TestServer, path: &str) -> String {
    format!("http://{}{path}", server.addr)
}

/// A channel `person` may post in, in the space `client` has open.
async fn channel(person: &Person, client: &mut Client) -> u64 {
    let change = Change::CreateChannel(pb::CreateChannel {
        name: "general".into(),
        ..Default::default()
    });
    let entry = client.entry(&person.identity, change).await;
    client.submit(entry).await.unwrap().sequence
}

/// A conversation that `person`, with account `name` here, has here, open,
/// and its channel.
async fn own_conversation(server: &TestServer, person: &Person, name: &str) -> (Client, u64) {
    let (mut client, _) = Client::login(server, person).await;
    make_home_account(server, person, name).await;
    let space = client.create_space(pb::SpaceKind::Group).await.unwrap();
    client.open_space(space).await.unwrap();
    let founding = found_conversation(person, pb::SpaceKind::Group);
    client.submit(founding).await.unwrap();
    let channel = channel(person, &mut client).await;
    (client, channel)
}

fn upload(channel: u64, size: u64) -> pb::CreateUpload {
    pb::CreateUpload {
        channel,
        size,
        read_hash: vec![1; 32],
        payment: None,
        set: Vec::new(),
        list: false,
    }
}

async fn create_upload(client: &mut Client, c: pb::CreateUpload) -> Result<(), pb::Error> {
    client.request(Request::CreateUpload(c)).await.map(drop)
}

// -- File space -------------------------------------------------------------

#[tokio::test]
async fn an_account_takes_a_share_of_the_file_space_and_never_the_community_s() {
    let (server, owner, mut community) = founded_with(|c| c.media_max_gb = 1).await;
    let general = channel(&owner, &mut community).await;
    // 805 MB may be used outside the community, 604 MB of it by people who
    // aren't members. Such an account holds at most a quarter of what it
    // leaves free there.
    let mut held = 0_i64;
    for n in 0..8 {
        let person = Person::new();
        let (mut client, chat) = own_conversation(&server, &person, &format!("p{n}")).await;
        let mut own = 0_i64;
        for _ in 0..20 {
            match create_upload(&mut client, upload(chat, 20_000_000)).await {
                Ok(_) => own += 20_000_000,
                Err(e) => {
                    assert_eq!(code(&e), ErrorCode::Unavailable);
                    assert!(
                        e.message.starts_with("You've used your share"),
                        "{}",
                        e.message
                    );
                    break;
                }
            }
        }
        assert!(own > 0, "account {n} could keep no file at all");
        held += own;
        assert!(own <= (604_000_000 - held) / 4, "account {n} holds {own}");
    }
    // However many they are, a member of the community has room there,
    let grow = "UPDATE blobs SET size = size + $1 WHERE id = (SELECT id FROM blobs LIMIT 1)";
    sqlx::query(grow)
        .bind(604_000_000 - held)
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE media_usage SET bytes = 604000000")
        .execute(&server.pool)
        .await
        .unwrap();
    let shares = &server.app.media.shares;
    shares.read(Duration::ZERO).await.unwrap();
    let (mut late, theirs) = own_conversation(&server, &Person::new(), "late").await;
    let e = create_upload(&mut late, upload(theirs, 1_000)).await;
    assert_eq!(
        e.unwrap_err().message,
        "This server is out of space for files. Ask its owner for more room."
    );
    let (mut mine, chat) = own_conversation(&server, &owner, "owner").await;
    for _ in 0..4 {
        create_upload(&mut mine, upload(chat, 20_000_000))
            .await
            .unwrap();
    }
    // and whatever is kept outside it, the community has its quarter.
    sqlx::query(grow)
        .bind(200_000_000_i64)
        .execute(&server.pool)
        .await
        .unwrap();
    shares.read(Duration::ZERO).await.unwrap();
    let e = create_upload(&mut mine, upload(chat, 1_000))
        .await
        .unwrap_err();
    assert_eq!(
        e.message,
        "This server is out of space for files. Ask its owner for more room."
    );
    for _ in 0..2 {
        let file = upload(general, 99_000_000);
        create_upload(&mut community, file).await.unwrap();
    }
}

#[tokio::test]
async fn uploads_that_are_refused_count_against_no_share() {
    let (server, _, _community) = founded_with(|c| c.media_max_gb = 1).await;
    // With files from elsewhere, so that shares are judged by who holds what.
    sqlx::raw_sql(
        "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                            read_hash, complete, created_at)
         VALUES (decode(repeat('07', 16), 'hex'), 7, 1, '\\x02', 100000000, '\\x00', 0,
                 decode(repeat('00', 32), 'hex'), true, extract(epoch FROM now())::bigint);
         UPDATE media_usage SET bytes = 100000000",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let person = Person::new();
    let (mut client, chat) = own_conversation(&server, &person, "person").await;
    for _ in 0..moose_server::media::MAX_UNATTACHED {
        create_upload(&mut client, upload(chat, 1_000))
            .await
            .unwrap();
    }
    // Of the 462 MB left, with one such upload they would hold their share.
    server.app.media.shares.read(Duration::ZERO).await.unwrap();
    for _ in 0..3 {
        let e = create_upload(&mut client, upload(chat, 60_000_000)).await;
        assert_eq!(code(&e.unwrap_err()), ErrorCode::RateLimited);
    }
}

/// A conversation some send files in: its space, channel and epoch.
#[derive(Clone, Copy)]
struct Chat {
    space: u64,
    channel: u64,
    epoch: u64,
}

/// A founded server with a cap of 1 GB, whose processes share a Valkey.
async fn with_valkey() -> (TestServer, Person, Client) {
    founded_with(|c| {
        c.media_max_gb = 1;
        c.valkey_url = Some(valkey());
    })
    .await
}

fn valkey() -> String {
    std::env::var("MOOSE_TEST_VALKEY_URL")
        .expect("set MOOSE_TEST_VALKEY_URL to a Valkey URL, such as redis://127.0.0.1:6379")
}

/// A conversation of `host`'s that `guest`, whose client is `guests`, joined.
async fn chat(
    server: &TestServer,
    host: &Person,
    name: &str,
    guest: &Person,
    guests: &mut Client,
) -> (Client, Chat) {
    let (mut hosts, channel) = own_conversation(server, host, name).await;
    let space = hosts.space;
    let entry = hosts
        .entry(&host.identity, invite_for(name.as_bytes(), guest))
        .await;
    hosts.submit(entry).await.unwrap();
    guests.open_space(space).await.unwrap();
    let entry = guests
        .entry(&guest.identity, join(guest, name.as_bytes()))
        .await;
    guests.submit(entry).await.unwrap();
    let epoch = start_group(&mut hosts, host, channel).await;
    let chat = Chat {
        space,
        channel,
        epoch,
    };
    (hosts, chat)
}

/// A new person in the server's community, which `owner` founded.
async fn member(server: &TestServer, owner: &Person, community: &mut Client) -> (Person, Client) {
    let person = Person::new();
    let entry = community
        .entry(&owner.identity, invite_for(b"member", &person))
        .await;
    community.submit(entry).await.unwrap();
    let (mut client, _) = Client::login(server, &person).await;
    let entry = client
        .entry(&person.identity, join(&person, b"member"))
        .await;
    client.submit(entry).await.unwrap();
    (person, client)
}

const FILE: u64 = 20_000_000;

/// Asks again once a client that is too fast may.
async fn patient(client: &mut Client, request: Request) -> Result<Reply, pb::Error> {
    loop {
        match client.request(request.clone()).await {
            Err(e) if e.message.starts_with("Slow down") => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            answer => return answer,
        }
    }
}

/// Uploads a file of 20 MB in `chat`, and doesn't send it.
async fn uploaded(
    server: &TestServer,
    client: &mut Client,
    chat: Chat,
) -> Result<Vec<u8>, pb::Error> {
    let file = Request::CreateUpload(upload(chat.channel, FILE));
    let Reply::UploadReady(ready) = patient(client, file).await? else {
        panic!("no upload")
    };
    sqlx::query("UPDATE blobs SET complete = true WHERE id = $1")
        .bind(&ready.blob)
        .execute(&server.pool)
        .await
        .unwrap();
    Ok(ready.blob)
}

async fn post(client: &mut Client, m: pb::SendMessage) -> u64 {
    match patient(client, Request::SendMessage(m)).await.unwrap() {
        Reply::MessageAccepted(accepted) => accepted.id,
        other => panic!("unexpected reply {other:?}"),
    }
}

/// A message that whoever knows `secret` may delete.
fn text(chat: Chat, secret: [u8; 32], files: Vec<Vec<u8>>) -> pb::SendMessage {
    pb::SendMessage {
        channel: chat.channel,
        epoch: chat.epoch,
        envelope: vec![2; 64],
        send_id: moose_server::random_bytes::<16>().to_vec(),
        delete_tag: moose_core::deletion::tag(&secret).to_vec(),
        attachments: files,
        ..Default::default()
    }
}

/// Sends a file of 20 MB in `chat`, in a message whose id it returns.
async fn send_file(server: &TestServer, client: &mut Client, chat: Chat) -> Result<u64, pb::Error> {
    let file = uploaded(server, client, chat).await?;
    Ok(post(client, text(chat, [7; 32], vec![file])).await)
}

/// How many files of 20 MB `client` can send in `chat`, one after another,
/// before it has used its share.
async fn sends(server: &TestServer, client: &mut Client, chat: Chat) -> usize {
    client.open_space(chat.space).await.unwrap();
    for sent in 0.. {
        if let Err(e) = send_file(server, client, chat).await {
            assert_eq!(
                e.message,
                "You've used your share of this server's space for files. Files you sent in conversations count for up to 60 days, even if someone else deletes them. Delete some of them yourself, or ask its owner for more room."
            );
            return sent;
        }
        assert!(sent < 40, "sent files count against nobody");
    }
    unreachable!()
}

/// Has the Valkey hold nothing of `server`'s, as after a restart, and
/// returns what it held.
async fn valkey_restarted(server: &TestServer) -> Vec<(String, String)> {
    let mut valkey = redis::Client::open(valkey())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let database: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let keys: Vec<String> = redis::cmd("KEYS")
        .arg(format!("moose:*:{database}:sent:*"))
        .query_async(&mut valkey)
        .await
        .unwrap();
    let _: () = redis::cmd("EVAL")
        .arg("for _, k in ipairs(redis.call('KEYS', ARGV[1])) do redis.call('DEL', k) end")
        .arg(0)
        .arg(format!("moose:*:{database}:upload-key"))
        .query_async(&mut valkey)
        .await
        .unwrap();
    let mut held = Vec::new();
    for key in keys {
        let sum = redis::cmd("GETDEL")
            .arg(&key)
            .query_async(&mut valkey)
            .await;
        held.push((key, sum.unwrap()));
    }
    held
}

/// Waits until what was sent has reached the Valkey, and counts nowhere else.
async fn settled(server: &TestServer, who: &Person, megabytes: u64) {
    let shares = &server.app.media.shares;
    until("what was sent to be counted", || async {
        shares.on_the_way(&who.id()) == 0
            && shares.sent.by(&who.id(), now_seconds()).await == megabytes * 1_000_000
    })
    .await;
}

/// Of the 562 MB there for files of people who aren't members, one holds at
/// most a quarter of what is left free, wherever they send them, and
/// leaves the host's share alone. What the numbers were before files
/// stopped naming their senders, they still are.
#[tokio::test]
async fn sent_files_count_against_who_sent_them_and_not_the_host() {
    for (held, sent) in [(0, 5), (6, 4), (23, 1)] {
        let (server, owner, _community) = with_valkey().await;
        let guest = Person::new();
        let (mut guests, _) = Client::login(&server, &guest).await;
        let (mut hosts, chat) = chat(&server, &owner, "owner", &guest, &mut guests).await;
        for _ in 0..held {
            send_file(&server, &mut hosts, chat).await.unwrap();
        }
        let guest_sent = sends(&server, &mut guests, chat).await;
        assert_eq!(guest_sent, sent, "to a member who holds {held}");
        uploaded(&server, &mut hosts, chat).await.unwrap();
    }
}

#[tokio::test]
async fn a_share_is_one_however_many_hosts_someone_sends_files_through() {
    let (server, _, _community) = with_valkey().await;
    let guest = Person::new();
    let (mut guests, _) = Client::login(&server, &guest).await;
    let mut sent = 0;
    for n in 0..5 {
        let name = format!("host{n}");
        let host = Person::new();
        let (mut hosts, chat) = chat(&server, &host, &name, &guest, &mut guests).await;
        sent += sends(&server, &mut guests, chat).await;
        // The host's own share is as large as what is free allows.
        uploaded(&server, &mut hosts, chat).await.unwrap();
    }
    assert_eq!(sent, 5);
}

/// A member's share is theirs too, whoever hosts the conversation.
#[tokio::test]
async fn a_member_sends_as_many_files_to_an_outsider_as_to_a_member() {
    for to_member in [true, false] {
        let (server, owner, mut community) = with_valkey().await;
        let (person, mut client) = member(&server, &owner, &mut community).await;
        let host = if to_member { owner } else { Person::new() };
        let (_hosts, chat) = chat(&server, &host, "host", &person, &mut client).await;
        let sent = sends(&server, &mut client, chat).await;
        assert_eq!(sent, 30, "to a member: {to_member}");
    }
}

/// What others sent in a conversation leaves its host the share they have.
#[tokio::test]
async fn a_host_uploads_after_others_filled_their_conversation() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (mut hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    assert_eq!(sends(&server, &mut guests, chat).await, 5);
    // A quarter of what is free beside the guest's 100 MB.
    assert_eq!(sends(&server, &mut hosts, chat).await, 4);
}

/// With no sums, a restart of the Valkey or none at all, files are taken as
/// long as those of people outside the community leave the others theirs.
#[tokio::test]
async fn files_go_on_without_the_sums_of_what_was_sent_within_the_parts() {
    for restarts in [true, false] {
        let (server, _, _community) = if restarts {
            with_valkey().await
        } else {
            founded_with(|c| {
                c.media_max_gb = 1;
                // Nothing answers there.
                c.valkey_url = Some("redis://127.0.0.1:1".into());
            })
            .await
        };
        let (host, guest) = (Person::new(), Person::new());
        let (mut guests, _) = Client::login(&server, &guest).await;
        let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
        let mut sent = 0;
        if restarts {
            sent = sends(&server, &mut guests, chat).await as u64;
            assert_eq!(sent, 5);
            settled(&server, &guest, 100).await;
            assert_eq!(valkey_restarted(&server).await.len(), 1);
            // A quarter of the 462 MB left, counted from nothing.
            assert_eq!(sends(&server, &mut guests, chat).await, 4);
            sent += 4;
            settled(&server, &guest, 80).await;
            valkey_restarted(&server).await;
        }
        guests.open_space(chat.space).await.unwrap();
        while send_file(&server, &mut guests, chat).await.is_ok() {
            sent += 1;
            if restarts {
                settled(&server, &guest, 20).await;
                valkey_restarted(&server).await;
            }
        }
        // Not the 28 that would fit: the last is a quarter of what is free
        // beside it, by itself.
        assert_eq!(sent, 24, "restarts: {restarts}");
    }
}

/// The log says that one person has used their share, and not who.
#[tokio::test]
async fn the_log_names_nobody_who_used_their_share() {
    let log = Log::of_all_threads();
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    sends(&server, &mut guests, chat).await;
    log.line("one person").await;
    let id = guest.id();
    let key: String = id.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    assert!(!log.text().contains(&key), "the log names them");
}

/// Where Valkey can't count what was sent, files go on being sent, and the
/// log says so once, and not whose.
#[tokio::test]
async fn sums_that_fail_are_logged_once_and_name_nobody() {
    let log = Log::of_all_threads();
    let (server, _, _community) = with_valkey().await;
    let sent = &server.app.media.shares.sent;
    let who = Person::new().id();
    sent.add(&who, 5, None, now_seconds()).await;
    let mut valkey = redis::Client::open(valkey())
        .unwrap()
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let id: String = who.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let keys: Vec<String> = redis::cmd("KEYS")
        .arg(format!("*sent:*:{id}"))
        .query_async(&mut valkey)
        .await
        .unwrap();
    // Not a number.
    let _: () = redis::cmd("SET")
        .arg(&keys[0])
        .arg("x")
        .query_async(&mut valkey)
        .await
        .unwrap();
    for _ in 0..3 {
        assert_eq!(sent.by(&who, now_seconds()).await, 0);
    }
    let told = log.line("can't be counted in Valkey").await;
    assert!(!told.contains(&id), "{told}");
    let text = log.text();
    assert_eq!(text.matches("can't be counted in Valkey").count(), 1);
}

/// A file leaves what its sender hasn't sent before it is in the sum of what
/// they did, and counts in between.
#[tokio::test]
async fn many_files_sent_at_once_stay_within_the_share() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    let server = Arc::new(server);
    server.app.media.shares.read(Duration::ZERO).await.unwrap();
    let started = Instant::now();
    let mut all = Vec::new();
    for _ in 0..4 {
        let (mut client, _) = Client::login(&server, &guest).await;
        let server = server.clone();
        all.push(tokio::spawn(async move {
            client.open_space(chat.space).await.unwrap();
            let mut sent = 0;
            for _ in 0..20 {
                sent += u32::from(send_file(&server, &mut client, chat).await.is_ok());
            }
            sent
        }));
    }
    let mut sent = 0;
    for one in all {
        sent += one.await.unwrap();
    }
    // What is held is read again 3 seconds later, and then without the
    // uploads being stored at that moment: at most one of each other device.
    let missed = if started.elapsed() < Duration::from_secs(3) {
        0
    } else {
        3
    };
    assert!((5..=5 + missed).contains(&sent), "{sent}");
    settled(&server, &guest, u64::from(sent) * 20).await;
}

/// The files of a message count as their sender's while it is being stored:
/// no longer as unsent, and not yet in the sum of what they sent.
#[tokio::test]
async fn files_on_their_way_count_against_who_sends_them() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    guests.open_space(chat.space).await.unwrap();
    for _ in 0..5 {
        uploaded(&server, &mut guests, chat).await.unwrap();
    }
    let shares = &server.app.media.shares;
    let sending = shares.sending(&guest.id(), 5 * FILE);
    sqlx::query("UPDATE blobs SET uploader = '', attached_at = 1")
        .execute(&server.pool)
        .await
        .unwrap();
    shares.read(Duration::ZERO).await.unwrap();
    uploaded(&server, &mut guests, chat).await.unwrap_err();
    // Stored by nobody after all, they count for no one.
    drop(sending);
    uploaded(&server, &mut guests, chat).await.unwrap();
}

/// Another process reads what is held every 10 seconds, and until then may
/// take a file more by what it last read; of what someone sent it hears at
/// once.
#[tokio::test]
async fn processes_share_what_was_sent() {
    let pool = fresh_database().await;
    let configure = |c: &mut moose_server::config::Config| {
        c.media_max_gb = 1;
        c.valkey_url = Some(valkey());
    };
    let a = TestServer::start_configured(pool.clone(), configure).await;
    let owner = Person::new();
    let (mut community, _) = Client::login(&a, &owner).await;
    let token = a.claim_token.clone().unwrap();
    community
        .submit_with_token(found(&owner), &token)
        .await
        .unwrap();
    let b = TestServer::start_configured(pool, configure).await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut on_a, _) = Client::login(&a, &guest).await;
    let (_hosts, chat) = chat(&a, &host, "host", &guest, &mut on_a).await;
    // Both have read the sums before anything was sent.
    for server in [&a, &b] {
        server.app.media.shares.read(Duration::ZERO).await.unwrap();
    }
    assert_eq!(sends(&a, &mut on_a, chat).await, 5);
    settled(&a, &guest, 100).await;
    let (mut on_b, _) = Client::login(&b, &guest).await;
    assert!(sends(&b, &mut on_b, chat).await <= 1);
}

/// Deleting a message of one's own gives back the room its files took, and
/// not to anyone else who deletes it, nor while a report keeps them.
#[tokio::test]
async fn deleting_a_message_of_one_s_own_gives_the_room_of_its_files_back() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    let (mut hosts, _) = Client::login(&server, &host).await;
    hosts.open_space(chat.space).await.unwrap();
    let first = send_file(&server, &mut guests, chat).await.unwrap();
    let second = send_file(&server, &mut guests, chat).await.unwrap();
    let third = send_file(&server, &mut guests, chat).await.unwrap();
    settled(&server, &guest, 60).await;
    let deletes = |id| pb::SendMessage {
        deletes: vec![pb::Deletion {
            id,
            secret: vec![7; 32],
        }],
        ..text(chat, [8; 32], vec![])
    };
    post(&mut guests, deletes(first)).await;
    settled(&server, &guest, 40).await;
    // Again, there is nothing more to give back.
    post(&mut guests, deletes(first)).await;
    sqlx::query(
        "INSERT INTO reports (space, channel, message, created_at)
         SELECT space, channel, id, 0 FROM messages WHERE id = $1",
    )
    .bind(second as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    post(&mut guests, deletes(second)).await;
    // By a moderator's entry.
    let entry = hosts
        .entry(
            &host.identity,
            Change::DeleteMessage(pb::DeleteMessage {
                channel: chat.channel,
                message_id: third.to_be_bytes().to_vec(),
            }),
        )
        .await;
    hosts.submit(entry).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    settled(&server, &guest, 40).await;
}

/// What a message that disappears carried counts until it goes, and no
/// longer; what was deleted before by its sender not at all, and what a
/// report keeps, or its closing frees, no longer either.
#[tokio::test]
async fn files_that_disappear_count_only_while_they_stay() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    guests.open_space(chat.space).await.unwrap();
    let sent = &server.app.media.shares.sent;
    let day = 24 * 3600;
    let mut ids = Vec::new();
    for stays in [day, day, 7 * day, 0] {
        let file = uploaded(&server, &mut guests, chat).await.unwrap();
        let m = pb::SendMessage {
            disappears_after: Some(stays as u32),
            ..text(chat, [7; 32], vec![file])
        };
        ids.push(post(&mut guests, m).await);
    }
    settled(&server, &guest, 80).await;
    // One is deleted by the guest, one is under a report.
    let deletes = pb::SendMessage {
        deletes: vec![pb::Deletion {
            id: ids[0],
            secret: vec![7; 32],
        }],
        ..text(chat, [8; 32], vec![])
    };
    post(&mut guests, deletes).await;
    settled(&server, &guest, 60).await;
    sqlx::query(
        "INSERT INTO reports (space, channel, message, created_at)
         SELECT space, channel, id, 0 FROM messages WHERE id = $1",
    )
    .bind(ids[1] as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    let files = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM blobs WHERE message IS NOT NULL")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    let start = now_seconds();
    // The file that stays counts for less once the next period has begun.
    let kept = |at: u64| {
        let period = moose_server::sent::PERIOD_SECONDS;
        if at / period == start / period {
            20_000_000
        } else {
            20_000_000 * (period - at % period) / period
        }
    };
    let soon = start + 20 * 3600;
    assert_eq!(sent.by(&guest.id(), soon).await, 40_000_000 + kept(soon));
    let later = start + day + 3600;
    sqlx::query("UPDATE messages SET expires_at = 1 WHERE id = $1")
        .bind(ids[1] as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    moose_server::expiry::sweep(&server.app, start)
        .await
        .unwrap();
    assert_eq!(files().await, 3, "the report keeps its file");
    assert_eq!(sent.by(&guest.id(), later).await, 20_000_000 + kept(later));
    sqlx::query("DELETE FROM reports")
        .execute(&server.pool)
        .await
        .unwrap();
    moose_server::expiry::sweep(&server.app, start)
        .await
        .unwrap();
    assert_eq!(files().await, 2);
    assert_eq!(sent.by(&guest.id(), later).await, 20_000_000 + kept(later));
    let week = start + 7 * day + 3600;
    assert_eq!(sent.by(&guest.id(), week).await, kept(week));
}

/// Files others deleted go on counting, but never for more than there is.
#[tokio::test]
async fn files_that_are_gone_count_for_no_more_than_conversations_hold() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (mut hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    guests.open_space(chat.space).await.unwrap();
    let mut ids = Vec::new();
    while let Ok(id) = send_file(&server, &mut guests, chat).await {
        ids.push(id);
    }
    assert_eq!(ids.len(), 5);
    settled(&server, &guest, 100).await;
    for id in ids {
        let gone = Change::DeleteMessage(pb::DeleteMessage {
            channel: chat.channel,
            message_id: id.to_be_bytes().to_vec(),
        });
        let entry = hosts.entry(&host.identity, gone).await;
        hosts.submit(entry).await.unwrap();
    }
    server.app.media.sweep(now_seconds()).await.unwrap();
    // Three more before those, gone as well.
    let sent = &server.app.media.shares.sent;
    sent.add(&guest.id(), 60, None, now_seconds()).await;
    settled(&server, &guest, 160).await;
    // The community's own files are nobody's share.
    sqlx::query("UPDATE media_usage SET bytes = bytes + 200000000")
        .execute(&server.pool)
        .await
        .unwrap();
    uploaded(&server, &mut guests, chat).await.unwrap();
}

/// Whether `who`, not a member, may upload 20 MB more at `now`.
async fn room_at(server: &TestServer, who: &Person, now: u64) -> bool {
    let holder = moose_server::shares::Holder::Person(&who.id(), false);
    let fits = server.app.media.shares.fit(&holder, FILE, now).await;
    fits.unwrap()
}

/// A server that ran 0.9.2 until now: what was sent before counts against
/// nobody, what waits to be sent then can be, and what is sent from now on
/// counts, in the first month and after it.
#[tokio::test]
async fn an_upgraded_server_counts_what_is_sent_from_then_on() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    guests.open_space(chat.space).await.unwrap();
    for _ in 0..3 {
        send_file(&server, &mut guests, chat).await.unwrap();
    }
    let waiting = uploaded(&server, &mut guests, chat).await.unwrap();
    settled(&server, &guest, 60).await;
    // As 0.9.2 stored them, which kept no sums.
    sqlx::query("UPDATE blobs SET uploader = $1, created_at = created_at - 3600")
        .bind(guest.id().as_bytes().as_slice())
        .execute(&server.pool)
        .await
        .unwrap();
    valkey_restarted(&server).await;
    let server = server.restart_with(|_| ()).await;
    let (mut guests, _) = Client::login(&server, &guest).await;
    guests.open_space(chat.space).await.unwrap();
    post(&mut guests, text(chat, [7; 32], vec![waiting])).await;
    settled(&server, &guest, 20).await;
    // Of 562 MB, with 80 there.
    assert_eq!(sends(&server, &mut guests, chat).await, 4);
    settled(&server, &guest, 100).await;
    let now = now_seconds();
    let shares = &server.app.media.shares;
    shares.read(Duration::ZERO).await.unwrap();
    assert!(!room_at(&server, &guest, now).await);
    // The month over, what was there before still has no name to count for.
    assert!(room_at(&server, &guest, now + 61 * 24 * 3600).await);
}

/// A period that ends while the server runs doesn't free a share at once.
#[tokio::test]
async fn a_share_stays_used_as_one_period_follows_another() {
    use moose_server::sent::PERIOD_SECONDS;
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    assert_eq!(sends(&server, &mut guests, chat).await, 5);
    settled(&server, &guest, 100).await;
    let next = (now_seconds() / PERIOD_SECONDS + 1) * PERIOD_SECONDS;
    assert!(!room_at(&server, &guest, next - 1).await);
    assert!(!room_at(&server, &guest, next).await);
    assert!(room_at(&server, &guest, next + PERIOD_SECONDS / 2).await);
    // Sent in the next one, they count until the one after it is under way.
    let sent = &server.app.media.shares.sent;
    sent.add(&guest.id(), 100, None, next + 1).await;
    let after = next + PERIOD_SECONDS;
    assert!(!room_at(&server, &guest, after - 1).await);
    assert!(!room_at(&server, &guest, after).await);
    assert!(room_at(&server, &guest, after + PERIOD_SECONDS / 2).await);
}

/// The rows of every table that name `person` or their device.
async fn rows_naming(server: &TestServer, person: &Person) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' ORDER BY 1",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    let hex = |key: &[u8]| -> String { key.iter().map(|b| format!("{b:02x}")).collect() };
    let device = person.device.public();
    let mut rows = Vec::new();
    for table in tables {
        let sql = format!(
            "SELECT '{table} ' || t::text FROM \"{table}\" t
             WHERE t::text LIKE '%' || $1 || '%' OR t::text LIKE '%' || $2 || '%' ORDER BY 1"
        );
        let named: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(hex(person.id().as_bytes()))
            .bind(hex(device.as_bytes()))
            .fetch_all(&server.pool)
            .await
            .unwrap();
        rows.extend(named);
    }
    rows
}

/// Nothing stored tells who sent a file in a conversation. Of that there is
/// one number an account in the Valkey, which compose.yaml has save nothing.
#[tokio::test]
async fn nothing_stored_tells_who_sent_a_file() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    let before = rows_naming(&server, &guest).await;
    assert!(!before.is_empty());
    let file = uploaded(&server, &mut guests, chat).await.unwrap();
    // Nor does one that isn't sent, whose row PostgreSQL's old copies and
    // log keep for a while.
    assert_eq!(rows_naming(&server, &guest).await, before);
    post(&mut guests, text(chat, [7; 32], vec![file])).await;
    assert_eq!(rows_naming(&server, &guest).await, before);

    settled(&server, &guest, 20).await;
    let held = valkey_restarted(&server).await;
    let [(key, sum)] = held.as_slice() else {
        panic!("{held:?}")
    };
    let id: String = guest
        .id()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(key.ends_with(&format!(":{id}")), "{key}");
    assert_eq!(sum, "20");
    let compose = include_str!("../../../deploy/compose.yaml");
    let command = r#"["valkey-server", "--save", "", "--appendonly", "no", "--slowlog-log-slower-than", "-1"]"#;
    assert!(compose.contains(command));
}

/// An upload is its uploader's alone in every process, and is still sent when
/// the Valkey, with the key that marked it, restarts, and the server too.
#[tokio::test]
async fn an_upload_is_sent_though_the_key_that_marks_it_is_lost() {
    let (server, _, _community) = with_valkey().await;
    let (host, guest) = (Person::new(), Person::new());
    let (mut guests, _) = Client::login(&server, &guest).await;
    let (_hosts, chat) = chat(&server, &host, "host", &guest, &mut guests).await;
    guests.open_space(chat.space).await.unwrap();
    let mut files = Vec::new();
    for _ in 0..3 {
        files.push(uploaded(&server, &mut guests, chat).await.unwrap());
    }
    // A process that knows the key sees whose they are.
    let server = server.restart_with(|_| ()).await;
    let (mut hosts, _) = Client::login(&server, &host).await;
    hosts.open_space(chat.space).await.unwrap();
    let hers = |file: &Vec<u8>| text(chat, [7; 32], vec![file.clone()]);
    let send = Request::SendMessage(hers(&files[0]));
    let refused = patient(&mut hosts, send).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotFound);
    let (mut guests, _) = Client::login(&server, &guest).await;
    guests.open_space(chat.space).await.unwrap();
    post(&mut guests, hers(&files[0])).await;

    valkey_restarted(&server).await;
    post(&mut guests, hers(&files[1])).await;
    let server = server.restart_with(|_| ()).await;
    let (mut guests, _) = Client::login(&server, &guest).await;
    guests.open_space(chat.space).await.unwrap();
    post(&mut guests, hers(&files[2])).await;
    settled(&server, &guest, 40).await;
}

/// The sum of the last 30 days, and that of the 30 before, count for what
/// they are until the next one, then less each day.
#[tokio::test]
async fn what_someone_sent_counts_for_30_to_60_days() {
    use moose_server::sent::PERIOD_SECONDS;
    let (server, _, _community) = with_valkey().await;
    let sent = &server.app.media.shares.sent;
    let who = Person::new().id();
    let day = PERIOD_SECONDS / 30;
    let start = now_seconds() / PERIOD_SECONDS * PERIOD_SECONDS;
    sent.add(&who, 60, None, start + 29 * day).await;
    assert_eq!(sent.by(&who, start + 29 * day).await, 60_000_000);
    let next = start + PERIOD_SECONDS;
    assert_eq!(sent.by(&who, next).await, 60_000_000);
    assert_eq!(sent.by(&who, next + 15 * day).await, 30_000_000);
    // Still sending doesn't make the older ones last.
    sent.add(&who, 10, None, next + 15 * day).await;
    assert_eq!(sent.by(&who, next + 15 * day).await, 40_000_000);
    assert_eq!(sent.by(&who, next + PERIOD_SECONDS).await, 10_000_000);
    // Taken off this period's first, then the last one's, never past none.
    sent.add(&who, -30, None, next).await;
    assert_eq!(sent.by(&who, next).await, 40_000_000);
    sent.add(&who, -70, None, next).await;
    assert_eq!(sent.by(&who, next).await, 0);
    assert!(valkey_restarted(&server).await.is_empty());
}

#[tokio::test]
async fn copies_from_one_server_leave_room_for_another_s() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.media_max_gb = 1;
        // Nothing follows the copy below, whose server doesn't exist.
        c.hub_moves = false;
        c.replicas = false;
    })
    .await;
    // A conversation copied from b.test, with 340 MB of files: more than
    // is left free of the 562 MB outside the community for copies.
    sqlx::raw_sql(
        "INSERT INTO spaces (id, creator, kind, landed, replica, moved_from, moved_space)
         VALUES (7, decode(repeat('01', 32), 'hex'), 2, false, true, 'b.test', 7);
         INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                            read_hash, complete, created_at)
         VALUES (decode(repeat('07', 16), 'hex'), 7, 1, '\\x02', 340000000, '\\x00', 0,
                 decode(repeat('00', 32), 'hex'), true, extract(epoch FROM now())::bigint);
         UPDATE media_usage SET bytes = 340000000",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let media = &server.app.media;
    media.shares.read(Duration::ZERO).await.unwrap();
    assert!(!media.takes_copies("b.test", None, 0).await.unwrap());
    assert!(media.takes_copies("c.test", None, 0).await.unwrap());
    // For a member of the community, they may use what is kept for members.
    let member = Person::new().id();
    let for_member = media.takes_copies("b.test", Some(&member), 0);
    assert!(for_member.await.unwrap());
}

/// A server whose conversations held more than their part of the cap when
/// the parts came goes on taking files for a month, then no more.
#[tokio::test]
async fn files_over_their_part_before_there_was_one_are_refused_a_month_later() {
    let (mut server, _, _community) = founded_with(|c| c.media_max_gb = 1).await;
    let db = server.pool.clone();
    let someone = Person::new();
    let (mut client, chat) = own_conversation(&server, &someone, "someone").await;
    sqlx::query(
        "WITH sent AS (
             INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
             VALUES ($1, $2, '\\x01', 1, '\\x02', 1700000000, false) RETURNING id)
         INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires,
                            read_hash, complete, created_at, attached_at, message)
         SELECT decode(repeat('07', 16), 'hex'), $1, $2, $3, 900000000, '\\x00', 1,
                decode(repeat('00', 32), 'hex'), true, 0, 1, id FROM sent",
    )
    .bind(client.space as i64)
    .bind(chat as i64)
    .bind(someone.id().as_bytes().as_slice())
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE media_usage SET bytes = 900000000")
        .execute(&server.pool)
        .await
        .unwrap();
    server.app.media.shares.read(Duration::ZERO).await.unwrap();
    create_upload(&mut client, upload(chat, 10_000_000))
        .await
        .unwrap();
    // Of what is left now, nobody takes more than a share.
    let e = create_upload(&mut client, upload(chat, 40_000_000)).await;
    assert!(e.unwrap_err().message.starts_with("You've used your share"));

    let space = client.space;
    let month_ago = moose_server::gateway::now_seconds() - 31 * 24 * 3600;
    let since = server.app.config.media_dir.join(".parts-since");
    assert!(since.exists());
    stop(&mut server);
    let server = TestServer::start_configured(db, |c| {
        c.media_max_gb = 1;
        std::fs::write(c.media_dir.join(".parts-since"), month_ago.to_string()).unwrap();
    })
    .await;
    let (mut client, _) = Client::login(&server, &someone).await;
    client.open_space(space).await.unwrap();
    let e = create_upload(&mut client, upload(chat, 1_000)).await;
    assert_eq!(
        e.unwrap_err().message,
        "This server is out of space for files. Ask its owner for more room."
    );
}

#[tokio::test]
async fn an_upload_takes_more_of_the_hour_s_allowance_as_space_runs_out() {
    let (server, owner, mut community) = founded_with(|c| c.media_max_gb = 20).await;
    let general = channel(&owner, &mut community).await;
    let file = || upload(general, 20_000_000);
    for used in [0, 19_900_000_000_i64] {
        sqlx::query("UPDATE media_usage SET bytes = $1")
            .bind(used)
            .execute(&server.pool)
            .await
            .unwrap();
        create_upload(&mut community, file()).await.unwrap();
    }
    let e = create_upload(&mut community, file()).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::RateLimited);
}

// -- Pushes -----------------------------------------------------------------

/// A push service that answers after `delay` and tells when it was asked.
async fn push_service(delay: Duration) -> (String, tokio::sync::mpsc::UnboundedReceiver<Instant>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let app = axum::Router::new().fallback(move || {
        let tx = tx.clone();
        async move {
            let _ = tx.send(Instant::now());
            tokio::time::sleep(delay).await;
            axum::http::StatusCode::CREATED
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/push"), rx)
}

/// A session of `name`'s on the server, for `device` if given.
async fn session(server: &TestServer, name: &str, device: Option<&Person>) -> String {
    let token: [u8; 32] = moose_server::random_bytes();
    sqlx::query(
        "INSERT INTO account_sessions (token_hash, name, expires_at, device_key, proved_device)
         VALUES ($1, $2, now() + interval '30 days', $3, $3)",
    )
    .bind(Sha256::digest(token).as_slice())
    .bind(name)
    .bind(device.map(|p| p.device.public().to_vec()))
    .execute(&server.pool)
    .await
    .unwrap();
    B64.encode(token)
}

/// Has `session`'s device pushed at `endpoint`.
async fn subscribe(server: &TestServer, session: &str, endpoint: &str) {
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    let key = p256::SecretKey::random(&mut rand_core::OsRng).public_key();
    let body = json!({
        "endpoint": endpoint,
        "p256dh": B64.encode(key.to_encoded_point(false).as_bytes()),
        "auth": B64.encode([1u8; 16]),
    });
    let answer = reqwest::Client::new()
        .put(url(server, "/v1/push/subscription"))
        .bearer_auth(session)
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 204);
}

#[tokio::test]
async fn one_account_s_devices_never_hold_up_another_s_pushes() {
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.push_any_endpoint = true).await;
    let http = reqwest::Client::new();
    let (many, one) = (Person::new(), Person::new());
    for (person, name) in [(&many, "many"), (&one, "one")] {
        Client::login(&server, person).await;
        make_home_account(&server, person, name).await;
    }
    // An account links 64 devices, each pushed through a service that
    // never answers in time.
    let first = session(&server, "many", Some(&many)).await;
    let (slow, mut slow_asked) = push_service(Duration::from_secs(60)).await;
    let mut wakes = Vec::new();
    for _ in 0..64 {
        let ordered = link_ordered(&server, &many.device, &Person::new().device.public()).await;
        let made: Value = http
            .post(url(&server, "/v1/account/sessions"))
            .bearer_auth(&first)
            .json(&ordered)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let made = made["token"].as_str().unwrap();
        subscribe(&server, made, &slow).await;
        let wake: Value = http
            .post(url(&server, "/v1/push/tokens"))
            .bearer_auth(made)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        wakes.push(json!({ "token": wake["token"], "kind": "message" }));
    }
    let (kept, asks_still): (i64, bool) = sqlx::query_as(
        "SELECT count(*), bool_or(token_hash = $1) FROM account_sessions WHERE name = 'many'",
    )
    .bind(Sha256::digest(B64.decode(&first).unwrap()).as_slice())
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!((kept, asks_still), (50, true), "the one in use is kept");

    let (fast, mut asked) = push_service(Duration::ZERO).await;
    subscribe(&server, &session(&server, "one", None).await, &fast).await;
    let answer = http
        .post(url(&server, "/v1/push/wake"))
        .json(&json!({ "wakes": wakes }))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    tokio::time::timeout(Duration::from_secs(5), slow_asked.recv())
        .await
        .expect("the slow service is asked too");
    let pushed = Instant::now();
    server
        .app
        .push
        .wake_account(&server.pool, "one", moose_server::push::Kind::Message)
        .await;
    let at = tokio::time::timeout(Duration::from_secs(30), asked.recv())
        .await
        .unwrap()
        .unwrap();
    let waited = at.duration_since(pushed);
    assert!(waited < Duration::from_secs(3), "it waited {waited:?}");
}

// -- Other servers ----------------------------------------------------------

/// How another server misbehaves towards the one asking it.
#[derive(Clone, Copy)]
enum Bad {
    /// Says how far its conversations got only after 8 seconds.
    Slow,
    /// Lists one more message id for ever.
    Endless,
    /// Nothing: how often it is asked for message ids is counted.
    Counted(&'static AtomicUsize),
    /// Sends a relay stream all but the end of the largest frame.
    HalfFrame(&'static AtomicUsize),
    /// Refuses the first five requests for files for now, naming a second to
    /// wait.
    Busy(&'static AtomicUsize),
    /// Never answers a request for a file.
    NoFile,
    /// Refuses some requests for now, naming `WAIT_NAMED`.
    Later(&'static Refusing),
}

/// Which requests a server refuses, whether it does now, and when it did.
struct Refusing {
    path: &'static str,
    now: AtomicBool,
    refused: Mutex<Vec<Instant>>,
}

impl Refusing {
    const fn new(path: &'static str, now: bool) -> Self {
        Refusing {
            path,
            now: AtomicBool::new(now),
            refused: Mutex::new(Vec::new()),
        }
    }
}

/// Longer than a server waits before it asks again one that names no time:
/// 2 seconds after its first failure to follow it, 5 while it copies.
const WAIT_NAMED: Duration = Duration::from_secs(8);

fn refused_for_now(wait: Duration) -> String {
    let body = r#"{"code":"RATE_LIMITED","message":"Slow down.","reference":""}"#;
    let (wait, length) = (wait.as_secs(), body.len());
    format!(
        "HTTP/1.1 429 Too Many Requests\r\nretry-after: {wait}\r\ncontent-length: {length}\r\n\r\n{body}"
    )
}

/// Passes requests from `listener` on to `target`, but for what is `bad`.
fn front(listener: TcpListener, target: SocketAddr, bad: Bad) {
    tokio::spawn(async move {
        while let Ok((inbound, _)) = listener.accept().await {
            tokio::spawn(passed_on(inbound, target, bad));
        }
    });
}

async fn passed_on(inbound: TcpStream, target: SocketAddr, bad: Bad) -> std::io::Result<()> {
    let outbound = TcpStream::connect(target).await?;
    let (mut from_client, to_client) = inbound.into_split();
    let (mut from_server, mut to_server) = outbound.into_split();
    let to_client = Arc::new(tokio::sync::Mutex::new(to_client));
    let back = to_client.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65536];
        while let Ok(n @ 1..) = from_server.read(&mut buf).await {
            if back.lock().await.write_all(&buf[..n]).await.is_err() {
                return;
            }
        }
    });
    let mut buf = vec![0u8; 65536];
    loop {
        let n = from_client.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
        let line = text.lines().next().unwrap_or_default();
        match bad {
            Bad::Slow if line.starts_with("GET /v1/peer/heads") => {
                tokio::time::sleep(Duration::from_secs(8)).await;
            }
            Bad::Endless if line.contains("/message-ids?after=") => {
                let after = line.split("after=").nth(1).unwrap();
                let next: u64 = after.split(' ').next().unwrap().parse::<u64>().unwrap() + 1;
                let body = pb::PeerMessageIds {
                    through: next,
                    ids: vec![next],
                }
                .encode_to_vec();
                let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len());
                let answer = [head.into_bytes(), body].concat();
                tokio::time::sleep(Duration::from_millis(50)).await;
                to_client.lock().await.write_all(&answer).await?;
                continue;
            }
            Bad::Counted(asked) if line.contains("/message-ids?after=") => {
                asked.fetch_add(1, Ordering::SeqCst);
            }
            Bad::NoFile if line.contains("/blobs/") => continue,
            Bad::Busy(asked)
                if line.contains("/blobs/") && asked.fetch_add(1, Ordering::SeqCst) < 5 =>
            {
                let answer = refused_for_now(Duration::from_secs(1));
                to_client.lock().await.write_all(answer.as_bytes()).await?;
                continue;
            }
            Bad::Later(some) if line.contains(some.path) && some.now.load(Ordering::SeqCst) => {
                some.refused.lock().unwrap().push(Instant::now());
                let answer = refused_for_now(WAIT_NAMED);
                to_client.lock().await.write_all(answer.as_bytes()).await?;
                continue;
            }
            Bad::HalfFrame(written) if line.contains("/listen") => {
                let mut out = to_client.lock().await;
                out.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2000000000\r\n\r\n")
                    .await?;
                out.write_all(&(16u32 * 1024 * 1024).to_be_bytes()).await?;
                for _ in 0..15 {
                    out.write_all(&vec![7u8; 1024 * 1024]).await?;
                }
                drop(out);
                written.fetch_add(1, Ordering::SeqCst);
                while from_client.read(&mut buf).await? > 0 {}
                return Ok(());
            }
            _ => {}
        }
        to_server.write_all(&buf[..n]).await?;
    }
}

/// a.example, one server for each `bad` (m0.example and so on), and
/// b.example, which reaches each of those through its front.
async fn with_bad(bad: &[Bad]) -> Vec<TestServer> {
    with_bad_and(bad, |_| {}).await
}

/// As [`with_bad`], with b.example configured by `configure`.
async fn with_bad_and(
    bad: &[Bad],
    configure: impl Fn(&mut moose_server::config::Config),
) -> Vec<TestServer> {
    let names: Vec<String> = (0..bad.len()).map(|n| format!("m{n}.example")).collect();
    let mut domains = vec!["a.example"];
    domains.extend(names.iter().map(String::as_str));
    domains.push("b.example");
    let mut fronts = Vec::new();
    for _ in bad {
        fronts.push(TcpListener::bind("127.0.0.1:0").await.unwrap());
    }
    let at: Vec<SocketAddr> = fronts.iter().map(|l| l.local_addr().unwrap()).collect();
    let last = domains.len() - 1;
    let all = servers_each(&domains, |n, _, c| {
        if n == last {
            configure(c);
            for (name, addr) in names.iter().zip(&at) {
                let url = format!("http://{addr}").parse().unwrap();
                c.peer_origins.insert(Host::parse(name).unwrap(), url);
            }
        }
    })
    .await;
    for ((listener, bad), server) in fronts.into_iter().zip(bad).zip(&all[1..]) {
        front(listener, server.addr, *bad);
    }
    all
}

/// A copy asks again for a file soon after its hub, asked for too much for
/// now, says when.
#[tokio::test]
async fn a_file_its_hub_refuses_for_now_is_asked_for_again_when_it_says() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let all = with_bad(&[Bad::Busy(&ASKED)]).await;
    let (m, b) = (&all[1], &all[2]);
    let chat = conversation(m, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    until_kept(&mut bob, "m0.example", chat.space, &chat.root).await;
    message_with_file(m, &chat).await;
    until("the copy having the file", || async {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM blobs WHERE complete)")
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
}

/// A server asked for too much for now isn't asked again before the time it
/// names, whatever it refused and whoever says that it is back.
#[tokio::test]
async fn a_busy_hub_is_left_alone_for_as_long_as_it_says() {
    static HEADS: Refusing = Refusing::new("/v1/peer/heads", false);
    static FOLLOWED: Refusing = Refusing::new("/messages?after=", false);
    static COPIED: Refusing = Refusing::new("/messages?after=", true);
    let busy = [&HEADS, &FOLLOWED, &COPIED];
    let all = with_bad(&busy.map(Bad::Later)).await;
    let b = &all[4];
    let mut members = Vec::new();
    for (n, refusing) in busy.into_iter().enumerate() {
        let chat = conversation(&all[n + 1], pb::SpaceKind::Group).await;
        let mut bob = at_home(b, &chat.bob, &format!("bob{n}@b.example")).await;
        let from = format!("m{n}.example");
        if !refusing.now.load(Ordering::SeqCst) {
            until_kept(&mut bob, &from, chat.space, &chat.root).await;
            refusing.now.store(true, Ordering::SeqCst);
            message(&all[n + 1], &chat).await;
        }
        members.push((chat, bob, from));
    }
    let twice = |r: &Refusing| r.refused.lock().unwrap().len() >= 2;
    let began = Instant::now();
    while !busy.iter().all(|r| twice(r)) {
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "a busy server wasn't asked again"
        );
        for (chat, bob, from) in &mut members {
            let _ = keep(bob, from, chat.space, &chat.root).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for refusing in busy {
        let refused = refusing.refused.lock().unwrap();
        let waited = refused[1] - refused[0];
        assert!(waited >= WAIT_NAMED, "{}: {waited:?}", refusing.path);
    }
}

/// A conversation lands where its move says though the old server never
/// sends a file that came just before it.
#[tokio::test]
async fn a_moved_conversation_lands_without_a_file_its_old_server_never_sends() {
    let all = with_bad(&[Bad::NoFile]).await;
    let (m, b) = (&all[1], &all[2]);
    let mut chat = conversation(m, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    let began = Instant::now();
    let at_b = loop {
        bob.space = 0;
        let ask = Request::MoveSpace(pb::MoveSpace {
            from: "m0.example".into(),
            space: chat.space,
            root_hash: chat.root.clone(),
            grant: None,
        });
        match bob.request(ask).await.unwrap() {
            Reply::MoveState(s) if s.state == pb::move_state::State::Ready as i32 => break s.space,
            other => assert!(began.elapsed() < Duration::from_secs(30), "{other:?}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let change = Change::HubMove(pb::HubMove {
        space: at_b,
        to_domain: "b.example".into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: chat.at_a_alice.entries().await.unwrap().len() as u64 - 1,
        reachability: vec![],
    });
    let moved = chat.at_a_alice.entry(&chat.alice.identity, change).await;
    chat.at_a_alice.submit(moved).await.unwrap();
    message_with_file(m, &chat).await;

    let moved = Instant::now();
    while !sqlx::query_scalar::<_, bool>("SELECT landed FROM spaces WHERE id = $1")
        .bind(at_b as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap()
    {
        let waited = moved.elapsed();
        assert!(
            waited < Duration::from_secs(110),
            "still closed after {waited:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE space = $1")
        .bind(at_b as i64)
        .fetch_one(&b.pool)
        .await
        .unwrap();
    assert_eq!(messages, 1);
}

/// Stores a message that carries a file in `chat`, hosted on `server`, both
/// at once.
async fn message_with_file(server: &TestServer, chat: &Conversation) {
    std::fs::write(
        server.app.config.media_dir.join("07".repeat(16)),
        [7, 1, 2, 3],
    )
    .unwrap();
    sqlx::query(
        "WITH m AS (
             INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
             VALUES ($1, $2, '\\x01', 1, '\\x02', 1700000000, false) RETURNING id)
         INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash,
                            complete, message, attached_at, created_at)
         SELECT $3, $1, $2, '\\x01', 4, '\\x00', 0, sha256('\\x03'), true, id, 1700000001, 1700000000 FROM m",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .bind([7u8; 16].as_slice())
    .execute(&server.pool)
    .await
    .unwrap();
}

/// Stores a message in `chat`, hosted on `server`; its id.
async fn message(server: &TestServer, chat: &Conversation) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control)
         VALUES ($1, $2, '\\x01', 1, '\\x02', 1700000000, false) RETURNING id",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .fetch_one(&server.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn slow_and_endless_servers_never_hold_up_copies_from_another() {
    let all = with_bad(&[Bad::Slow, Bad::Slow, Bad::Endless]).await;
    let (a, b) = (&all[0], &all[4]);
    let good = conversation(a, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &good.bob, "bob@b.example").await;
    let copy = until_kept(&mut bob, "a.example", good.space, &good.root).await;
    for (n, m) in all[1..4].iter().enumerate() {
        let bad = conversation(m, pb::SpaceKind::Group).await;
        message(m, &bad).await;
        let mut member = at_home(b, &bad.bob, &format!("m{n}@b.example")).await;
        until_kept(&mut member, &format!("m{n}.example"), bad.space, &bad.root).await;
    }
    // Through the 10 seconds after which a list of ids is asked for.
    for _ in 0..6 {
        let id = message(a, &good).await;
        let stored = Instant::now();
        until("the message reaching its copy", || async {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)",
            )
            .bind(copy as i64)
            .bind(id)
            .fetch_one(&b.pool)
            .await
            .unwrap()
        })
        .await;
        let took = stored.elapsed();
        assert!(took < Duration::from_secs(4), "a message took {took:?}");
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

/// A machine that answers for any name: how far its conversations got at
/// once, and nothing else in time. Its address.
async fn silent() -> SocketAddr {
    silent_after(Duration::ZERO, Arc::default()).await
}

/// As [`silent`], saying so after `wait`, and noting the spaces it was asked
/// about.
async fn silent_after(wait: Duration, asked: Arc<Mutex<HashSet<String>>>) -> SocketAddr {
    use axum::extract::Query;
    use moose_proto::Message as _;
    let heads = move |Query(q): Query<HashMap<String, String>>| async move {
        let spaces = q["spaces"].split(',').map(str::to_owned);
        asked.lock().unwrap().extend(spaces);
        tokio::time::sleep(wait).await;
        let head = |s: &str| pb::PeerHead {
            space: s.parse().unwrap(),
            log_head: 1_000,
            messages_through: 1_000,
            ..Default::default()
        };
        let heads = q["spaces"].split(',').map(head).collect();
        pb::PeerHeads { heads }.encode_to_vec()
    };
    let app = axum::Router::new()
        .route("/v1/peer/heads", axum::routing::get(heads))
        .fallback(|| tokio::time::sleep(Duration::from_secs(120)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    at
}

/// a.example, c.example, and b.example, which finds `names` names (w0.example and so
/// on) at [`silent`]; and a conversation on a.example, which b.example keeps
/// a copy of, with its id there.
async fn with_silent(names: usize) -> (Vec<TestServer>, Conversation, u64) {
    with_names(names, silent().await).await
}

/// As [`with_silent`], what answers for those names being at `at`.
async fn with_names(names: usize, at: SocketAddr) -> (Vec<TestServer>, Conversation, u64) {
    let all = servers_each(&["a.example", "b.example", "c.example"], |n, _, c| {
        for k in (0..names).filter(|_| n == 1) {
            let name = Host::parse(&format!("w{k}.example")).unwrap();
            let url = format!("http://{at}").parse().unwrap();
            c.peer_origins.insert(name, url);
        }
    })
    .await;
    let good = conversation(&all[0], pb::SpaceKind::Group).await;
    let mut bob = at_home(&all[1], &good.bob, "bob@b.example").await;
    let copy = until_kept(&mut bob, "a.example", good.space, &good.root).await;
    (all, good, copy)
}

/// Has `server` keep conversation `id` from w`name`.example as it keeps
/// `like`, charged to `creator` if given, its copy complete or not.
async fn copied_from(
    server: &TestServer,
    name: usize,
    id: i64,
    like: u64,
    creator: Option<&Person>,
    complete: bool,
) {
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, replica, moved_from, moved_space,
                             moved_root, copied_at)
         SELECT $1, coalesce($4, creator), kind, false, true, $2, $1, moved_root,
                CASE WHEN $5 THEN now() END
         FROM spaces WHERE id = $3",
    )
    .bind(id)
    .bind(format!("w{name}.example"))
    .bind(like as i64)
    .bind(creator.map(|c| c.id().as_bytes().to_vec()))
    .bind(complete)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO governance_log (space, sequence, hash, entry)
         SELECT $1, sequence, hash, entry FROM governance_log WHERE space = $2",
    )
    .bind(id)
    .bind(like as i64)
    .execute(&server.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn many_names_of_one_machine_never_hold_up_copies_from_another() {
    let (all, good, copy) = with_silent(40).await;
    let (a, b) = (&all[0], &all[1]);
    for name in 0..40 {
        for n in 0..4 {
            copied_from(b, name, (1_000 + name * 10 + n) as i64, copy, None, true).await;
        }
    }
    // As they are found, and as they prove slow.
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let id = message(a, &good).await;
        let stored = Instant::now();
        until("the message reaching its copy", || async {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)",
            )
            .bind(copy as i64)
            .bind(id)
            .fetch_one(&b.pool)
            .await
            .unwrap()
        })
        .await;
        let took = stored.elapsed();
        // Held up, it took over 100 s; a busy machine alone takes up to 8.
        assert!(took < Duration::from_secs(20), "a message took {took:?}");
    }
}

/// How many connections are open, and the most there were.
#[derive(Default)]
struct Open {
    now: AtomicUsize,
    most: AtomicUsize,
}

/// A server that takes connections and says nothing on them.
async fn never_answers() -> (SocketAddr, Arc<Open>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let open = Arc::new(Open::default());
    let counted = open.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let open = counted.clone();
            let now = open.now.fetch_add(1, Ordering::SeqCst) + 1;
            open.most.fetch_max(now, Ordering::SeqCst);
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stream, &mut tokio::io::sink()).await;
                open.now.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (at, open)
}

/// Has `server` keep 4,000 conversations, 1001 and on, from as many `names` as
/// it keeps `like`, all charged to one person.
async fn thousands_of_one_person(server: &TestServer, like: u64, names: usize) {
    let mut tx = server.pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO spaces (id, creator, kind, landed, replica, moved_from, moved_space,
                             moved_root, copied_at)
         SELECT 1000 + n, $3, kind, false, true, 'w' || n % $2 || '.example', 1000 + n,
                moved_root, now()
         FROM spaces, generate_series(1, 4000) n WHERE id = $1",
    )
    .bind(like as i64)
    .bind(names as i32)
    .bind(Person::new().id().to_vec())
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO governance_log (space, sequence, hash, entry)
         SELECT 1000 + n, sequence, hash, entry
         FROM governance_log, generate_series(1, 4000) n WHERE space = $1",
    )
    .bind(like as i64)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// How far [`fails_one_question`] got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Got {
    Nowhere,
    /// The first copy is being pulled.
    Pulling,
    /// The other was asked about, which isn't answered yet.
    Asked,
    /// It is being pulled itself.
    PullingOther,
    /// The question failed.
    Failed,
}

/// Where a hub is that fails one question, about a copy whose pull began
/// after the question was put, and answers every other.
async fn fails_one_question(
    got: Arc<tokio::sync::watch::Sender<Got>>,
    answered: Arc<AtomicUsize>,
) -> SocketAddr {
    use axum::extract::Query;
    use axum::http::StatusCode;
    use moose_proto::Message as _;
    let on = |got: &tokio::sync::watch::Sender<Got>, from: Got, to: Got| {
        got.send_if_modified(|now| {
            let is = *now == from;
            if is {
                *now = to;
            }
            is
        })
    };
    let to_heads = got.clone();
    let told = Arc::<Mutex<HashSet<String>>>::default();
    let heads = move |Query(q): Query<HashMap<String, String>>| async move {
        let spaces: Vec<&str> = q["spaces"].split(',').collect();
        // One it wasn't told of yet isn't due to be pulled.
        let due = {
            let mut told = told.lock().unwrap();
            spaces.iter().all(|s| !told.insert((*s).to_owned()))
        };
        if due && spaces.len() == 1 && on(&to_heads, Got::Pulling, Got::Asked) {
            let mut got = to_heads.subscribe();
            got.wait_for(|got| *got >= Got::PullingOther).await.unwrap();
            to_heads.send_replace(Got::Failed);
            return Err(StatusCode::BAD_GATEWAY);
        }
        if *to_heads.borrow() == Got::Failed {
            answered.fetch_add(spaces.len(), Ordering::SeqCst);
        }
        let head = |s: &&str| pb::PeerHead {
            space: s.parse().unwrap(),
            log_head: 1_000,
            messages_through: 1_000,
            ..Default::default()
        };
        let heads = spaces.iter().map(head).collect();
        Ok(pb::PeerHeads { heads }.encode_to_vec())
    };
    let pull = move || async move {
        let until = if on(&got, Got::Nowhere, Got::Pulling) {
            Got::Asked
        } else {
            on(&got, Got::Asked, Got::PullingOther);
            Got::Failed
        };
        got.subscribe().wait_for(|got| *got >= until).await.unwrap();
        if until == Got::Failed {
            // The failure is taken in before this pull ends.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        StatusCode::BAD_GATEWAY
    };
    let app = axum::Router::new()
        .route("/v1/peer/heads", axum::routing::get(heads))
        .fallback(pull);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    at
}

/// A copy counts its hub as gone only while the hub is: not for good after a
/// question that failed while the copy was being pulled.
#[tokio::test]
async fn a_question_failing_while_a_copy_is_pulled_leaves_no_hub_counted_as_gone() {
    let got = Arc::new(tokio::sync::watch::channel(Got::Nowhere).0);
    let answered = Arc::<AtomicUsize>::default();
    let at = fails_one_question(got.clone(), answered.clone()).await;
    let (all, _good, copy) = with_names(1, at).await;
    let b = &all[1];
    for id in [1_001, 1_002] {
        copied_from(b, 0, id, copy, None, true).await;
    }
    let mut reached = got.subscribe();
    tokio::time::timeout(
        Duration::from_secs(60),
        reached.wait_for(|got| *got == Got::Failed),
    )
    .await
    .unwrap_or_else(|_| panic!("got no further than {:?}", *got.borrow()))
    .unwrap();
    // Each is asked about again, more than once.
    until("the hub answering", || async {
        answered.load(Ordering::SeqCst) >= 6
    })
    .await;
    until("no copy counting its hub as gone", || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM spaces WHERE hub_unreachable_since IS NOT NULL",
        )
        .fetch_one(&b.pool)
        .await
        .unwrap()
            == 0
    })
    .await;
}

/// They are more questions than one account has places for, and each takes
/// longer than a round.
#[tokio::test]
async fn a_server_is_asked_about_each_of_thousands_of_copies() {
    let asked = Arc::<Mutex<HashSet<String>>>::default();
    let at = silent_after(Duration::from_millis(1_200), asked.clone()).await;
    let (all, _good, copy) = with_names(1, at).await;
    thousands_of_one_person(&all[1], copy, 1).await;
    let began = Instant::now();
    until("the last of them being asked about", || async {
        asked.lock().unwrap().len() == 4_000
    })
    .await;
    println!("after {:?}", began.elapsed());
}

/// As after a start with thousands of copies of one person's, all from one
/// server or each under a name of its own whose server is gone: they hold up
/// none followed already, nor another's that aren't read back yet.
#[tokio::test]
async fn thousands_of_copies_to_read_back_hold_up_no_message() {
    for names in [1, 4_000] {
        println!("servers: {names}");
        let (gone, asked) = never_answers().await;
        let (all, good, copy) = with_names(names, gone).await;
        let (a, b, c) = (&all[0], &all[1], &all[2]);
        let reaches = async |copy: u64, id: i64| {
            let stored = Instant::now();
            until("the message reaching its copy", || async {
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)",
                )
                .bind(copy as i64)
                .bind(id)
                .fetch_one(&b.pool)
                .await
                .unwrap()
            })
            .await;
            stored.elapsed()
        };
        // Followed, and not one of those to be read back.
        reaches(copy, message(a, &good).await).await;
        thousands_of_one_person(b, copy, names).await;

        // Several kept only now, from a server nothing here is from yet: one
        // alone may come first by chance.
        let mut late = Vec::new();
        for n in 0..5 {
            let other = conversation(c, pb::SpaceKind::Group).await;
            // The next one's founder has the same name.
            sqlx::query(
                "UPDATE home_accounts SET name = $1, user_handle = $2 WHERE name = 'alice'",
            )
            .bind(format!("alice{n}"))
            .bind([n as u8].as_slice())
            .execute(&c.pool)
            .await
            .unwrap();
            let mut carol = at_home(b, &other.bob, &format!("carol{n}@b.example")).await;
            let copy = until_kept(&mut carol, "c.example", other.space, &other.root).await;
            late.push((other, carol, copy));
        }
        for round in 0..5 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let took = reaches(copy, message(a, &good).await).await;
            println!("round {round}, followed before: {took:?}");
            assert!(took < Duration::from_secs(10), "a message took {took:?}");
            for (other, _, copy) in &late {
                let took = reaches(*copy, message(c, other).await).await;
                println!("round {round}, kept only now: {took:?}");
                // After the thousands, it took 40 s to two minutes.
                assert!(took < Duration::from_secs(20), "a message took {took:?}");
            }
        }
        // All at once they would take every thread names are looked up on,
        // where theirs can't be.
        let most = asked.most.load(Ordering::SeqCst);
        println!("asked at once: {most}");
        // 16, and some given up on that this side hasn't seen end.
        assert!((1..=32).contains(&most), "{most} questions at once");
    }
}

#[tokio::test]
async fn first_copies_from_silent_servers_leave_their_places_to_others() {
    let (all, _, copy) = with_silent(4).await;
    let (b, c) = (&all[1], &all[2]);
    let people: Vec<Person> = (0..4).map(|_| Person::new()).collect();
    for (name, person) in people.iter().enumerate() {
        copied_from(b, name, 1_000 + name as i64, copy, Some(person), false).await;
    }
    moose_server::moves::sweep(&b.app).await.unwrap();
    assert_eq!(b.app.copies.free_places(), 0);
    let other = conversation(c, pb::SpaceKind::Group).await;
    let mut carol = at_home(b, &other.bob, "carol@b.example").await;
    let waits = Request::KeepReplica(pb::KeepReplica {
        from: "c.example".into(),
        space: other.space,
        root_hash: other.root.clone(),
    });
    let asked = Instant::now();
    loop {
        carol.space = 0;
        let sent = Instant::now();
        let Reply::ReplicaState(s) = carol.request(waits.clone()).await.unwrap() else {
            panic!("not how far the copy got");
        };
        if s.state == pb::replica_state::State::Ready as i32 {
            break;
        }
        // While it waits for a place, its app asks every few seconds only.
        if s.space == 0 {
            assert!(sent.elapsed() > Duration::from_secs(3));
        }
        assert!(asked.elapsed() < Duration::from_secs(60), "still waiting");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn strangers_never_hold_the_copy_places_of_people_here() {
    use axum::extract::{Query, State};
    use std::collections::HashMap;
    // A log that comes one entry a second, for minutes.
    let stranger = Person::new();
    let mut log = vec![found_conversation(&stranger, pb::SpaceKind::Group)];
    let root = entry_hash(&log[0]).to_vec();
    for n in 1..200u64 {
        let previous = entry_hash(log.last().unwrap());
        let change = invite(format!("code-{n}").as_bytes());
        log.push(sign_entry(
            &stranger.identity,
            n,
            Some(previous),
            now(),
            change,
        ));
    }
    let slowly = |State(log): State<Arc<Vec<Signed>>>, Query(q): Query<HashMap<String, usize>>| async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let at = q.get("after").map_or(0, |after| after + 1);
        pb::PeerLog {
            entries: log.iter().skip(at).take(2).cloned().collect(),
            head: None,
            attestations: vec![],
            takeovers: vec![],
            undone: vec![],
        }
        .encode_to_vec()
    };
    let fake = axum::Router::new()
        .route("/v1/peer/spaces/{space}/log", axum::routing::get(slowly))
        .with_state(Arc::new(log));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    let all = servers_with(&["a.example", "b.example"], move |c| {
        for n in 0..4 {
            let name = Host::parse(&format!("evil{n}.example")).unwrap();
            let url = format!("http://{addr}").parse().unwrap();
            c.peer_origins.insert(name, url);
        }
    })
    .await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    for n in 0..4 {
        let person = Person::new();
        let (mut client, _) = Client::login(b, &person).await;
        let ask = pb::ClientFrame {
            request_id: 99,
            space: 0,
            request: Some(Request::MoveSpace(pb::MoveSpace {
                from: format!("evil{n}.example"),
                space: 10,
                root_hash: root.clone(),
                grant: None,
            })),
        };
        let ask = WsMessage::Binary(ask.encode_to_vec().into());
        client.socket.send(ask).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    until_kept(&mut bob, "a.example", chat.space, &chat.root).await;
}

#[tokio::test]
async fn a_copy_takes_only_the_groups_its_log_knows() {
    let all = servers(&["a.example", "b.example"]).await;
    let (a, b) = (&all[0], &all[1]);
    let chat = conversation(a, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    sqlx::query(
        "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
         SELECT $1, c, 0, c, 0 FROM generate_series($2, $2 + 1000) AS c",
    )
    .bind(chat.space as i64)
    .bind(chat.channel as i64)
    .execute(&a.pool)
    .await
    .unwrap();
    let copy = until_kept(&mut bob, "a.example", chat.space, &chat.root).await;
    let held: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT channel FROM group_segments WHERE space = $1 AND channel > $2",
    )
    .bind(copy as i64)
    // Bob's invite and joining follow the channel in the log.
    .bind(chat.channel as i64 + 2)
    .fetch_all(&b.pool)
    .await
    .unwrap();
    assert!(held.is_empty(), "{} of them are held", held.len());
}

// -- Relayed conversations ----------------------------------------------------

#[tokio::test]
async fn one_person_s_relays_hold_little_memory_and_no_unfinished_frame() {
    static WRITTEN: AtomicUsize = AtomicUsize::new(0);
    let all = with_bad_and(&[Bad::HalfFrame(&WRITTEN)], |c| {
        // The frames, which never end, are given ten seconds.
        c.slowest_link_bytes_per_second = 1 << 30;
    })
    .await;
    let (m, b) = (&all[1], &all[2]);
    let bad = conversation(m, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &bad.bob, "bob@b.example").await;
    let copy = until_kept(&mut bob, "m0.example", bad.space, &bad.root).await;
    let mut relays = Vec::new();
    for _ in 0..8 {
        let document = bad.bob.document_at("bob@b.example", 1);
        let (mut client, _) = Client::login_with(b, &bad.bob, document).await;
        let request = pb::HubRequest {
            hub: "m0.example".into(),
            space: bad.space,
            frame: Some(pb::ClientFrame {
                request_id: 5,
                space: bad.space,
                request: Some(Request::OpenSpace(pb::OpenSpace::default())),
            }),
            time: now(),
            nonce: moose_server::random_bytes::<16>().to_vec(),
            device_key: bad.bob.device.public().to_vec(),
        };
        let signed = bad
            .bob
            .device
            .sign(Purpose::HubRequest, request.encode_to_vec());
        let frame = pb::ClientFrame {
            request_id: 5,
            space: copy,
            request: Some(Request::ToHub(pb::ToHub {
                request: Some(signed),
                ..Default::default()
            })),
        };
        let frame = WsMessage::Binary(frame.encode_to_vec().into());
        client.socket.send(frame).await.unwrap();
        relays.push(client);
    }
    until("two frames being taken in", || async {
        WRITTEN.load(Ordering::SeqCst) >= 2
    })
    .await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(WRITTEN.load(Ordering::SeqCst), 2, "frames taken in at once");
    // Those two end for the others' turn.
    until("more of them having their turn", || async {
        WRITTEN.load(Ordering::SeqCst) >= 4
    })
    .await;
}

/// A copy checks a hub's list of message ids once for what it holds, also
/// where the newest of them was deleted there since.
#[tokio::test]
async fn a_message_deleted_at_its_hub_is_not_asked_about_again_and_again() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let all = with_bad(&[Bad::Counted(&ASKED)]).await;
    let (m, b) = (&all[1], &all[2]);
    let chat = conversation(m, pb::SpaceKind::Group).await;
    let mut bob = at_home(b, &chat.bob, "bob@b.example").await;
    let copy = until_kept(&mut bob, "m0.example", chat.space, &chat.root).await;
    message(m, &chat).await;
    let newest = message(m, &chat).await;
    until("copying the messages", || async {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)")
            .bind(copy as i64)
            .bind(newest)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    sqlx::query("DELETE FROM messages WHERE space = $1 AND id = $2")
        .bind(chat.space as i64)
        .bind(newest)
        .execute(&m.pool)
        .await
        .unwrap();
    until("checking the list of ids", || async {
        sqlx::query_scalar("SELECT coalesce(replica_checked, 0) >= $2 FROM spaces WHERE id = $1")
            .bind(copy as i64)
            .bind(newest)
            .fetch_one(&b.pool)
            .await
            .unwrap()
    })
    .await;
    let asked = ASKED.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(ASKED.load(Ordering::SeqCst), asked);
}

// -- Servers not known yet ----------------------------------------------------

/// Requests that only say which server they are from wait for its card in
/// limited number, so they never fill what may be under way.
#[tokio::test]
async fn one_network_has_few_requests_waiting_for_an_unknown_server() {
    // Takes connections, and answers nothing.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            open.push(socket);
        }
    });
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.behind_proxy = true;
        let name = Host::parse("slow.example").unwrap();
        c.peer_origins
            .insert(name, format!("http://{silent}").parse().unwrap());
    })
    .await;
    let http = reqwest::Client::new();
    let ask = async |n: usize| {
        http.post(url(&server, "/v1/peer/spaces/1/submit"))
            .header("x-forwarded-for", format!("2a00:1450:4001:ab0{}::1", n % 8))
            .header("moose-peer", format!("slow.example {} AAAA", now()))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let answers = futures_util::future::join_all((0..120).map(ask)).await;
    let refused = answers.iter().filter(|s| **s == 429).count();
    assert_eq!(refused, 20, "{answers:?}");
}

/// A server without a card, where `victim0.example` to `victim59.example`
/// are: its address, how often it was asked, and the milliseconds it takes
/// to answer.
async fn victims() -> (SocketAddr, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (asked, slowly) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (counted, delay) = (asked.clone(), slowly.clone());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let delay = delay.load(Ordering::SeqCst) as u64;
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let answer =
                b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            let _ = socket.write_all(answer).await;
        }
    });
    (addr, asked, slowly)
}

fn know_victims(c: &mut Config, addr: SocketAddr) {
    for n in 0..60 {
        let name = Host::parse(&format!("victim{n}.example")).unwrap();
        let at = format!("http://{addr}").parse().unwrap();
        c.peer_origins.insert(name, at);
    }
}

#[tokio::test]
async fn one_network_has_few_unknown_servers_looked_up() {
    let (addr, asked, slowly) = victims().await;
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.behind_proxy = true;
        know_victims(c, addr);
    })
    .await;
    let http = reqwest::Client::new();
    let ask = async |from: &str, n: usize| {
        http.post(url(&server, "/v1/peer/spaces/1/listen"))
            .header("x-forwarded-for", from)
            .header("moose-peer", format!("victim{n}.example {} AAAA", now()))
            .body("x")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let mut refused = 0;
    for n in 0..50 {
        // Four /64s of one site.
        let from = format!("2a00:1450:4001:ab0{}::1", n % 4);
        refused += usize::from(ask(&from, n).await == 429);
    }
    let fetched = asked.load(Ordering::SeqCst);
    assert!((30..=32).contains(&fetched), "{fetched} were looked up");
    assert_eq!(refused, 50 - fetched);
    // Another network's servers are looked up all the same, once for all
    // the requests that come meanwhile.
    slowly.store(1000, Ordering::SeqCst);
    let together = (0..40).map(|_| ask("2a00:1450:4002::1", 55));
    let answers = futures_util::future::join_all(together).await;
    assert!(!answers.contains(&429), "{answers:?}");
    slowly.store(0, Ordering::SeqCst);
    assert_eq!(asked.load(Ordering::SeqCst), fetched + 1);
    // And so is, from where the first came, one a space here deals with.
    sqlx::raw_sql(
        "INSERT INTO spaces (id, creator, kind) VALUES (7, decode(repeat('01', 32), 'hex'), 2);
         INSERT INTO space_replicas (space, domain) VALUES (7, 'victim56.example')",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let from = "2a00:1450:4001:ab00::1";
    assert_eq!(ask(from, 57).await, 429);
    assert_ne!(ask(from, 56).await, 429);
    assert_eq!(asked.load(Ordering::SeqCst), fetched + 2);
}

// -- Sessions ---------------------------------------------------------------

#[tokio::test]
async fn sign_ins_never_end_the_sessions_of_the_account_s_own_devices() {
    let server = TestServer::start_on(fresh_database().await).await;
    let alice = Person::new();
    Client::login(&server, &alice).await;
    make_home_account(&server, &alice, "alice").await;
    let own = session(&server, "alice", Some(&alice)).await;
    let idle = session(&server, "alice", Some(&alice)).await;
    for _ in 0..50 {
        session(&server, "alice", None).await;
    }
    sqlx::query("UPDATE account_sessions SET expires_at = now() + interval '1 day' WHERE device_key IS NOT NULL")
        .execute(&server.pool)
        .await
        .unwrap();
    let http = reqwest::Client::new();
    let sign_in = async || -> String {
        let ordered = link_ordered(&server, &alice.device, &Person::new().device.public()).await;
        let made: Value = http
            .post(url(&server, "/v1/account/sessions"))
            .bearer_auth(&own)
            .json(&ordered)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        made["token"].as_str().unwrap().to_owned()
    };
    let kept = async |token: &str| -> bool {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account_sessions WHERE token_hash = $1)")
            .bind(Sha256::digest(B64.decode(token).unwrap()).as_slice())
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    sign_in().await;
    assert!(kept(&idle).await);
    // A device is listed only after it signed in: however many of the
    // account's own devices there are, its session isn't the one to end.
    sqlx::query("UPDATE account_sessions SET device_key = $1")
        .bind(alice.device.public().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let new = sign_in().await;
    assert!(kept(&new).await);
}

// -- People and devices nobody lists ------------------------------------------

async fn held(server: &TestServer, person: &Person) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM identities WHERE identity_key = $1)")
        .bind(person.id().as_bytes().as_slice())
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn documents_and_report_keys_go_only_of_those_nobody_lists() {
    // Another process on the same database sweeps, which hasn't served the
    // conversation below.
    let (server, owner, _community) = founded().await;
    let sweeps = TestServer::start_on(server.pool.clone()).await;
    let (homed, alice, bob) = (Person::new(), Person::new(), Person::new());
    let (stranger, returning, recent) = (Person::new(), Person::new(), Person::new());
    let people = [&homed, &alice, &bob, &stranger, &returning, &recent];
    for person in people {
        Client::login(&server, person).await;
    }
    make_home_account(&server, &homed, "homed").await;
    // Bob, at home elsewhere, is in a conversation of Alice's here.
    let (mut alices, _) = own_conversation(&server, &alice, "alice").await;
    join_by_invite(&server, &mut alices, &alice, &bob, "bob@elsewhere.example").await;
    for person in people.into_iter().chain([&owner]) {
        sqlx::query(
            "INSERT INTO report_keys (device, signed, updated_at)
             VALUES ($1, '\\x01', now() - interval '2 days')",
        )
        .bind(person.device.public().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    }
    let age = async |person: &Person, days: i32| {
        sqlx::query(
            "UPDATE identities SET updated_at = now() - make_interval(days => $2)
             WHERE identity_key = $1",
        )
        .bind(person.id().as_bytes().as_slice())
        .bind(days)
        .execute(&server.pool)
        .await
        .unwrap();
    };
    for person in people.into_iter().chain([&owner]) {
        age(person, 100).await;
    }
    age(&recent, 80).await;
    Client::login(&server, &returning).await;

    moose_server::forget_unlisted(&sweeps.app).await.unwrap();
    for person in [&owner, &homed, &alice, &bob, &returning, &recent] {
        assert!(held(&server, person).await);
    }
    assert!(!held(&server, &stranger).await);
    let keys: Vec<Vec<u8>> = sqlx::query_scalar("SELECT device FROM report_keys")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    let keys: std::collections::BTreeSet<_> = keys.into_iter().collect();
    let listed = [&owner, &alice, &bob].map(|p| p.device.public().to_vec());
    assert_eq!(keys, listed.into_iter().collect());
}

#[tokio::test]
async fn invented_people_sign_in_but_few_of_their_documents_are_kept() {
    let server = TestServer::start_on(fresh_database().await).await;
    for _ in 0..120 {
        Client::login(&server, &Person::new()).await;
    }
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM identities")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!((100..=102).contains(&kept), "{kept} are kept");
}

// -- Open sign-up -------------------------------------------------------------

#[tokio::test]
async fn one_site_makes_three_accounts_an_hour_however_many_networks_it_has() {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.open_signup = true;
        c.behind_proxy = true;
    })
    .await;
    let owner = Person::new();
    Client::login(&server, &owner).await;
    make_home_account(&server, &owner, "owner").await;
    let http = reqwest::Client::new();
    let sign_up = async |from: String, name: String| {
        let start = ClientRegistration::<Suite>::start(&mut rand_core::OsRng, b"password").unwrap();
        http.post(url(&server, "/v1/account/password/register/start"))
            .header("x-forwarded-for", from)
            .json(&json!({
                "name": name,
                "request": B64.encode(start.message.serialize()),
                "open": true,
            }))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let mut made = 0;
    for network in 0..4 {
        for n in 0..2 {
            let from = format!("2a00:1450:4001:ab0{network}::1");
            made += usize::from(sign_up(from, format!("u{network}x{n}")).await == 200);
        }
    }
    assert_eq!(made, 3);
    // Nor does one hoster's whole network use up what the server takes.
    let mut made = 0;
    for site in 0..120 {
        let from = format!("2a01:4f8:{site:x}::1");
        made += usize::from(sign_up(from, format!("h{site}")).await == 200);
    }
    assert!((100..=101).contains(&made), "{made} from one hoster");
    assert_eq!(sign_up("2a02::1".into(), "someone".into()).await, 200);
}

#[tokio::test]
async fn a_call_ticket_has_another_server_asked_only_for_who_showed_who_they_are() {
    let (addr, asked, _) = victims().await;
    let server = TestServer::start_configured(fresh_database().await, |c| {
        know_victims(c, addr);
        c.federated_calls = true;
        c.livekit = Some(LiveKitConfig {
            public_url: "ws://livekit.invalid".into(),
            api_url: "http://127.0.0.1:9".into(),
            api_key: "moose".into(),
            api_secret: "a-test-secret-of-at-least-32-chars".into(),
        });
    })
    .await;
    let (alice, bob, mallory) = (Person::new(), Person::new(), Person::new());
    for (person, name) in [(&alice, "alice"), (&bob, "bob")] {
        Client::login(&server, person).await;
        make_home_account(&server, person, name).await;
    }
    let here = server.app.config.domain.to_string();
    // A ticket for `person` and `device` that names server `n`, whose key
    // nobody here has yet.
    let redeem = async |person: &Person, device: &SigningKey, n: usize| {
        let ticket = pb::CallTicket {
            issuer: format!("victim{n}.example"),
            via: here.clone(),
            space: 1,
            channel: 1,
            identity: person.id().to_vec(),
            device: device.public().to_vec(),
            publish: vec![],
            expires: now() + 60,
        };
        let presentation = pb::TicketPresentation {
            ticket: Some(
                mallory
                    .identity
                    .sign(Purpose::CallTicket, ticket.encode_to_vec()),
            ),
            via: here.clone(),
            time: now(),
            nonce: moose_server::random_bytes::<16>().to_vec(),
        };
        let body = pb::RedeemTicket {
            presentation: Some(
                device.sign(Purpose::TicketPresentation, presentation.encode_to_vec()),
            ),
            identity_document: Some(person.document(1, vec![])),
        };
        reqwest::Client::new()
            .post(url(&server, "/v1/calls/ticket"))
            .body(body.encode_to_vec())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    // Mallory names Alice, whose document anyone may have.
    assert_eq!(redeem(&alice, &mallory.device, 0).await, 403);
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    // Alice has ten servers asked, and then waits; Bob doesn't.
    for n in 0..10 {
        assert_eq!(redeem(&alice, &alice.device, n).await, 503);
    }
    assert_eq!(redeem(&alice, &alice.device, 10).await, 429);
    assert_eq!(asked.load(Ordering::SeqCst), 10);
    assert_eq!(redeem(&bob, &bob.device, 10).await, 503);
    assert_eq!(asked.load(Ordering::SeqCst), 11);
}
