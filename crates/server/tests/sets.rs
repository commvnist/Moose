//! Release sets: the files of one publication, held, counted, published and
//! deleted together.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::sets::*;
use common::tokens::*;
use common::*;
use moose_core::permissions::Permissions;
use sha2::{Digest, Sha256};

/// A file of a set: what is sent, which the server can't tell from a sealed
/// one, and its read secret.
struct File {
    bytes: Vec<u8>,
    secret: [u8; 32],
}

impl File {
    fn new(n: u8) -> Self {
        Self {
            bytes: vec![n; 64],
            secret: moose_server::random_bytes(),
        }
    }

    fn upload(&self, channel: u64, set: &[u8]) -> pb::CreateUpload {
        pb::CreateUpload {
            channel,
            size: self.bytes.len() as u64,
            read_hash: Sha256::digest(self.secret).to_vec(),
            set: set.to_vec(),
            ..Default::default()
        }
    }
}

fn url(server: &TestServer, blob: &[u8]) -> String {
    let id: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    format!("http://{}/v1/media/{id}", server.addr)
}

/// PUTs `body`, as the piece `range` of the upload if that is given.
async fn put(
    server: &TestServer,
    ready: &pb::UploadReady,
    range: Option<&str>,
    body: Vec<u8>,
) -> u16 {
    let mut request = reqwest::Client::new()
        .put(url(server, &ready.blob))
        .bearer_auth(&ready.token)
        .body(body);
    if let Some(range) = range {
        request = request.header("content-range", range);
    }
    request.send().await.unwrap().status().as_u16()
}

/// The status of reading `file`, uploaded as `blob`.
async fn read(server: &TestServer, blob: &[u8], file: &File) -> u16 {
    use base64::Engine as _;
    let secret = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(file.secret);
    let request = reqwest::Client::new()
        .get(url(server, blob))
        .header("moose-pass", read_pass(server).await)
        .bearer_auth(secret);
    request.send().await.unwrap().status().as_u16()
}

/// Uploads `file` into `set`, and answers its blob.
async fn added(
    server: &TestServer,
    client: &mut Client,
    channel: u64,
    set: &[u8],
    file: &File,
) -> Vec<u8> {
    let ready = upload(client, file.upload(channel, set)).await.unwrap();
    assert_eq!(put(server, &ready, None, file.bytes.clone()).await, 204);
    ready.blob
}

/// Publishes a version of a new item with `files` files, and answers its
/// item, its message and the files' blobs.
async fn published(
    server: &TestServer,
    client: &mut Client,
    (channel, epoch): (u64, u64),
    files: u8,
) -> (u64, u64, Vec<Vec<u8>>) {
    let root = item(client, channel, epoch).await;
    let set = open_set(client, channel, root, 0).await.unwrap().set;
    let mut blobs = Vec::new();
    for n in 0..files {
        blobs.push(added(server, client, channel, &set, &File::new(n)).await);
    }
    let version = send(client, publishing(channel, epoch, root, &set))
        .await
        .unwrap();
    (root, version, blobs)
}

async fn number(server: &TestServer, query: &'static str) -> i64 {
    sqlx::query_scalar(query)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

async fn media_bytes(server: &TestServer) -> i64 {
    number(server, "SELECT bytes FROM media_usage").await
}

/// Sweeps until the files left count `bytes`.
async fn swept_to(server: &TestServer, bytes: i64) {
    let started = std::time::Instant::now();
    loop {
        server.app.media.sweep(now()).await.unwrap();
        if media_bytes(server).await == bytes {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{} bytes still counted, not {bytes}",
            media_bytes(server).await
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn refused(err: &pb::Error, as_code: ErrorCode, as_message: &str) {
    assert_eq!((code(err), err.message.as_str()), (as_code, as_message));
}

const MISSING: &str = "Some files aren't there yet.";
const CLOSED: &str = "That release isn't open any more. Start it again.";
const NO_VERSION: &str = "That version was deleted, or isn't yours to add to.";

/// A founded server with a library, each release of up to `most` files.
async fn with_library(most: u32) -> (TestServer, Person, Client, u64, u64) {
    let (server, owner, mut client) = founded_with(|c| {
        per_channel(c);
        c.max_release_files = most;
    })
    .await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    (server, owner, client, downloads, epoch)
}

#[tokio::test]
async fn a_set_is_published_whole_or_not_at_all() {
    let (server, _, mut client, downloads, epoch) = with_library(100).await;
    let root = item(&mut client, downloads, epoch).await;
    let set = open_set(&mut client, downloads, root, 0).await.unwrap().set;
    let files: Vec<File> = (0..26).map(File::new).collect();
    let mut blobs = Vec::new();
    for file in &files[..25] {
        blobs.push(added(&server, &mut client, downloads, &set, file).await);
    }
    let last = upload(&mut client, files[25].upload(downloads, &set))
        .await
        .unwrap();
    blobs.push(last.blob.clone());

    let messages = "SELECT count(*) FROM messages";
    let attached = "SELECT count(*) FROM blobs WHERE message IS NOT NULL";
    let before = number(&server, messages).await;
    let publish = publishing(downloads, epoch, root, &set);
    let err = send(&mut client, publish.clone()).await.unwrap_err();
    refused(&err, ErrorCode::NotFound, MISSING);
    assert_eq!(number(&server, messages).await, before);
    assert_eq!(number(&server, attached).await, 0);
    assert_eq!(read(&server, &blobs[0], &files[0]).await, 404);

    assert_eq!(
        put(&server, &last, None, files[25].bytes.clone()).await,
        204
    );
    assert_eq!(read(&server, &blobs[25], &files[25]).await, 404);
    send(&mut client, publish).await.unwrap();
    assert_eq!(number(&server, attached).await, 26);
    for (blob, file) in blobs.iter().zip(&files) {
        assert_eq!(read(&server, blob, file).await, 200);
    }
    assert!(sets_in(&mut client, downloads).await.is_empty());
}

#[tokio::test]
async fn the_server_refuses_one_file_over_the_limit() {
    let (_server, _, mut client, downloads, epoch) = with_library(3).await;
    let root = item(&mut client, downloads, epoch).await;
    let opened = open_set(&mut client, downloads, root, 0).await.unwrap();
    assert_eq!(opened.room, 3);
    let file = || File::new(1).upload(downloads, &opened.set);
    let mut last = Vec::new();
    for _ in 0..3 {
        last = upload(&mut client, file()).await.unwrap().blob;
    }
    let err = upload(&mut client, file()).await.unwrap_err();
    refused(
        &err,
        ErrorCode::TooLarge,
        "A release can have up to 3 files here.",
    );
    // The list of the files isn't one of them, and there is one alone.
    let list = pb::CreateUpload {
        list: true,
        ..file()
    };
    upload(&mut client, list.clone()).await.unwrap();
    let err = upload(&mut client, list.clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let large = pb::CreateUpload {
        size: 2_000_000,
        ..list
    };
    let err = upload(&mut client, large).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);

    give_up(&mut client, downloads, &opened.set, &[last])
        .await
        .unwrap();
    upload(&mut client, file()).await.unwrap();
}

/// Starts both uploads while the total is held, so that each has counted, or
/// waits to, before either is stored. Answers what each was told.
async fn at_once(
    server: &TestServer,
    (a, first): (&mut Client, pb::CreateUpload),
    (b, second): (&mut Client, pb::CreateUpload),
) -> [Result<pb::UploadReady, pb::Error>; 2] {
    let mut held = server.pool.begin().await.unwrap();
    sqlx::query("SELECT bytes FROM media_usage FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let release = async {
        let waiting = "SELECT count(*) FROM pg_stat_activity
             WHERE datname = current_database() AND wait_event_type = 'Lock'";
        let started = std::time::Instant::now();
        while number(server, waiting).await < 2 {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the uploads never waited"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        held.commit().await.unwrap();
    };
    let (first, second, ()) = tokio::join!(upload(a, first), upload(b, second), release);
    [first, second]
}

/// That one upload was taken, and the other was one too many.
fn one_of(outcomes: [Result<pb::UploadReady, pb::Error>; 2]) {
    let errors: Vec<pb::Error> = outcomes.into_iter().filter_map(Result::err).collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(code(&errors[0]), ErrorCode::TooLarge);
}

#[tokio::test]
async fn two_uploads_at_once_cant_pass_the_limit() {
    let (server, owner, mut client, downloads, epoch) = with_library(2).await;
    let (mut other, _) = Client::login(&server, &owner).await;
    let set = new_set(&mut client, downloads, epoch).await;
    let file = || File::new(1).upload(downloads, &set);
    upload(&mut client, file()).await.unwrap();
    let outcomes = at_once(&server, (&mut client, file()), (&mut other, file())).await;
    one_of(outcomes);
}

#[tokio::test]
async fn additions_count_with_their_version() {
    let (server, owner, mut client, downloads, epoch) = with_library(3).await;
    let (mut other, _) = Client::login(&server, &owner).await;
    let (root, version, _) = published(&server, &mut client, (downloads, epoch), 2).await;

    let opened = open_set(&mut client, downloads, root, version)
        .await
        .unwrap();
    assert_eq!(opened.room, 1);
    let file = |set: &[u8]| File::new(9).upload(downloads, set);
    upload(&mut client, file(&opened.set)).await.unwrap();
    let err = upload(&mut client, file(&opened.set)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);
    drop_set(&mut client, downloads, &opened.set).await.unwrap();

    let first = open_set(&mut client, downloads, root, version)
        .await
        .unwrap();
    let second = open_set(&mut client, downloads, root, version)
        .await
        .unwrap();
    let outcomes = at_once(
        &server,
        (&mut client, file(&first.set)),
        (&mut other, file(&second.set)),
    )
    .await;
    one_of(outcomes);
}

#[tokio::test]
async fn set_opens_for_its_secret_only() {
    let (server, owner, mut client) = founded_with(per_channel).await;
    // Before the library's group starts, which then counts them in.
    let (_, mut them) = member(&server, &owner, &mut client, b"other").await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let root = item(&mut client, downloads, epoch).await;
    let set = open_set(&mut client, downloads, root, 0).await.unwrap().set;
    let file = File::new(1);
    let blob = added(&server, &mut client, downloads, &set, &file).await;

    // Everybody who reads there may learn its id, and nothing more of it.
    let seen = all_sets(&mut them, downloads, &[]).await.unwrap();
    assert_eq!((seen.len(), &seen[0].set[..]), (1, &set[..16]));
    assert_eq!((seen[0].thread, seen[0].opened_at), (0, 0));
    assert!(seen[0].files.is_empty());
    assert!(sets_in(&mut them, downloads).await.is_empty());
    let guessed = [&set[..16], &[9; 32]].concat();
    let own = pb::OwnSet {
        set: set[..16].to_vec(),
        secret: vec![9; 32],
    };
    let seen = all_sets(&mut them, downloads, &[own]).await.unwrap();
    assert!(seen[0].files.is_empty());
    let err = upload(&mut them, File::new(2).upload(downloads, &guessed))
        .await
        .unwrap_err();
    refused(&err, ErrorCode::NotFound, CLOSED);
    let err = drop_set(&mut them, downloads, &guessed).await.unwrap_err();
    refused(&err, ErrorCode::NotFound, CLOSED);
    let err = send(&mut them, publishing(downloads, epoch, root, &guessed))
        .await
        .unwrap_err();
    refused(&err, ErrorCode::NotFound, MISSING);

    let sets = sets_in(&mut client, downloads).await;
    assert_eq!(sets.len(), 1);
    assert_eq!((&sets[0].set, sets[0].thread), (&set, root));
    assert_eq!(
        sets[0].files,
        vec![pb::SetFile {
            blob,
            size: 64,
            complete: true
        }]
    );
    send(&mut client, publishing(downloads, epoch, root, &set))
        .await
        .unwrap();
}

/// A device taken from someone still knows their sets' secrets and what
/// deletes their versions. It gets no pass and no token to use them with.
#[tokio::test]
async fn who_was_removed_does_nothing_with_a_secret_they_know() {
    let (server, owner, mut client) = founded_with(per_channel).await;
    let (them, mut their_client) = member(&server, &owner, &mut client, b"other").await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let root = item(&mut client, downloads, epoch).await;
    let set = open_set(&mut their_client, downloads, root, 0)
        .await
        .unwrap()
        .set;
    added(&server, &mut their_client, downloads, &set, &File::new(1)).await;
    let remove = Change::Kick(pb::Kick {
        member: them.id().to_vec(),
        ..Default::default()
    });
    change(&mut client, owner.signer(), remove).await;

    let file = File::new(2).upload(downloads, &set);
    assert!(upload(&mut their_client, file).await.is_err());
    assert!(drop_set(&mut their_client, downloads, &set).await.is_err());
    assert!(all_sets(&mut their_client, downloads, &[]).await.is_err());
    // To another member the set is not their own; its secret opens it to them.
    let files = sets_in(&mut client, downloads).await;
    assert!(files.is_empty());
    drop_set(&mut client, downloads, &set).await.unwrap();
}

/// However many devices someone has, and whatever they choose as the secret:
/// three sets at once, over the turn of a week as well.
#[tokio::test]
async fn three_sets_are_all_over_devices_weeks_and_renewed_secrets() {
    let (server, owner, mut client, downloads, epoch) = with_library(100).await;
    let (mut other, _) = Client::login(&server, &owner).await;
    let root = item(&mut client, downloads, epoch).await;
    let first = open_set(&mut client, downloads, root, 0).await.unwrap().set;
    open_set(&mut other, downloads, root, 0).await.unwrap();
    open_set(&mut client, downloads, root, 0).await.unwrap();
    let full = |err: pb::Error| assert_eq!(code(&err), ErrorCode::AlreadyDone);
    full(open_set(&mut other, downloads, root, 0).await.unwrap_err());

    // A device with newer secrets names the older ones too, and is given the
    // places that those ask for; with the newest alone it is given none.
    let renewed = client.secrets.as_ref().unwrap().renewed();
    other.secrets = Some(renewed.clone());
    full(open_set(&mut other, downloads, root, 0).await.unwrap_err());
    let found = sets_in(&mut other, downloads).await;
    assert_eq!(found.len(), 3, "an older secret finds its sets");
    let fresh = moose_core::secrets::Secrets::generate();
    other.secrets = Some(fresh);
    let (_, none) = places(&mut other).await.unwrap();
    assert!(none.iter().all(Vec::is_empty));

    // As in the week after: what holds last week's places then is this week's.
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM set_places p JOIN set_places q ON p.file_set = q.file_set
         WHERE p.place < q.place",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(held, 3, "each set holds a place of both weeks");

    other.secrets = Some(renewed);
    drop_set(&mut other, downloads, &first).await.unwrap();
    open_set(&mut other, downloads, root, 0).await.unwrap();
}

/// What is asked again because its answer was lost does nothing twice.
#[tokio::test]
async fn lost_answers_cost_nothing_and_open_nothing_twice() {
    let (server, _, mut client, downloads, epoch) = with_library(100).await;
    let set = new_set(&mut client, downloads, epoch).await;
    let secret = set[16..].to_vec();
    let again = pb::OpenSet {
        channel: downloads,
        thread: 1,
        set: set[..16].to_vec(),
        secret: secret.clone(),
        ..Default::default()
    };
    let reply = client.post(Request::OpenSet(again.clone())).await.unwrap();
    assert!(matches!(reply, Reply::SetOpened(s) if s.set == set[..16] && s.room == 100));
    let stolen = pb::OpenSet {
        secret: vec![9; 32],
        ..again
    };
    assert!(client.post(Request::OpenSet(stolen)).await.is_err());

    let file = File::new(1);
    let first = upload(&mut client, file.upload(downloads, &set))
        .await
        .unwrap();
    let second = upload(&mut client, file.upload(downloads, &set))
        .await
        .unwrap();
    assert_eq!(first.blob, second.blob);
    assert_eq!(put(&server, &first, None, file.bytes.clone()).await, 401);
    assert_eq!(put(&server, &second, None, file.bytes.clone()).await, 204);
    assert_eq!(media_bytes(&server).await, 64);
}

/// The server finds no name beside a release, however it is asked for.
#[tokio::test]
async fn publisher_is_not_stored() {
    let (server, owner, mut client) = founded_with(per_channel).await;
    let (them, mut client_of_them) = member(&server, &owner, &mut client, b"other").await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let root = item(&mut client, downloads, epoch).await;
    let set = open_set(&mut client_of_them, downloads, root, 0)
        .await
        .unwrap()
        .set;
    added(&server, &mut client_of_them, downloads, &set, &File::new(1)).await;
    let keys = [
        them.id().to_vec(),
        them.device.public().to_vec(),
        moose_server::counted_as(them.id().as_bytes()),
    ];
    let named = async |when: &str| {
        for table in [
            "file_sets",
            "set_places",
            "blobs",
            "messages",
            "spent_tokens",
        ] {
            let query = format!(
                "SELECT count(*) FROM {table} t
                 WHERE EXISTS (SELECT 1 FROM unnest($1::text[]) k WHERE position(k IN t::text) > 0)"
            );
            let hex = |k: &Vec<u8>| k.iter().map(|b| format!("{b:02x}")).collect::<String>();
            let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
                .bind(keys.iter().map(hex).collect::<Vec<_>>())
                .fetch_one(&server.pool)
                .await
                .unwrap();
            assert_eq!(rows, 0, "{table} {when}");
        }
    };
    named("while it is open").await;
    let publish = publishing(downloads, epoch, root, &set);
    let version = publish_sealed(&mut client_of_them, publish).await.unwrap();
    named("once it is published").await;
    let more = open_set(&mut client_of_them, downloads, root, version)
        .await
        .unwrap()
        .set;
    added(
        &server,
        &mut client_of_them,
        downloads,
        &more,
        &File::new(2),
    )
    .await;
    // Signed in, as slow mode has it, it is stored no other way.
    let publish = publishing(downloads, epoch, root, &more);
    send(&mut client_of_them, publish).await.unwrap();
    named("with files added").await;
}

/// On the connection nobody opens, fills, lists or drops a set.
#[tokio::test]
async fn sets_are_asked_for_by_nobody_signed_in() {
    let (_server, _, mut client, downloads, epoch) = with_library(100).await;
    let set = new_set(&mut client, downloads, epoch).await;
    let (id, secret) = (set[..16].to_vec(), set[16..].to_vec());
    let upload = pb::CreateUpload {
        set: id.clone(),
        set_secret: secret.clone(),
        ..File::new(1).upload(downloads, &[])
    };
    for request in [
        Request::OpenSet(pb::OpenSet::default()),
        Request::GetSets(pb::GetSets {
            channel: downloads,
            ..Default::default()
        }),
        Request::DropSet(pb::DropSet {
            set: id,
            secret,
            channel: downloads,
            ..Default::default()
        }),
        Request::CreateUpload(upload),
    ] {
        let err = client.ask(request).await.unwrap_err();
        assert_eq!(code(&err), ErrorCode::Malformed);
    }
}

/// A modified app that says less than it uploads, or asks for more tokens than
/// an hour gives, gets no more megabytes for it.
#[tokio::test]
async fn library_megabytes_hold_without_names() {
    let (server, owner, mut client) = founded_with(|c| {
        per_channel(c);
        c.max_library_file_mb = 60;
    })
    .await;
    let (mut other, _) = Client::login(&server, &owner).await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let set = new_set(&mut client, downloads, epoch).await;
    let (id, secret) = (set[..16].to_vec(), set[16..].to_vec());
    let sized = |size: u64| pb::CreateUpload {
        size,
        ..File::new(1).upload(downloads, &set)
    };
    // The largest file is one token's, so an hour gives four, and a few
    // more trickle in no sooner than they refill.
    let batch = |n| [(Class::UploadLarge, downloads, n)];
    let (_, five) = fetch_tokens(&mut client, &batch(5)).await;
    assert!(five[0].is_empty());
    let (answer, three) = fetch_tokens(&mut client, &batch(3)).await;
    let (_, two) = fetch_tokens(&mut other, &batch(2)).await;
    assert!(two[0].is_empty(), "another device is the same person's");

    let pass = pass_for(&mut client, downloads).await.unwrap();
    let ask = |c: pb::CreateUpload, tokens: &[moose_core::tokens::Token]| {
        Request::CreateUpload(pb::CreateUpload {
            set: id.clone(),
            set_secret: secret.clone(),
            payment: (!tokens.is_empty()).then(|| payment(&answer, tokens)),
            pass: Some(pass.clone()),
            ..c
        })
    };
    let unpaid = client.post(ask(sized(1), &[])).await.unwrap_err();
    assert_eq!(code(&unpaid), ErrorCode::NotPermitted);
    let fifty = 50_000_000;
    client
        .post(ask(sized(fifty), &three[0][..1]))
        .await
        .unwrap();
    // A token pays once, and what it paid for is used up.
    let again = client.post(ask(sized(fifty), &three[0][..1])).await;
    assert!(again.is_err());
    let over = client.post(ask(sized(fifty), &[])).await.unwrap_err();
    assert_eq!(code(&over), ErrorCode::NotPermitted);
    // Of the first there are 17 MB left, which the next file shares.
    client.post(ask(sized(17_000_000), &[])).await.unwrap();
    client
        .post(ask(sized(fifty), &three[0][1..2]))
        .await
        .unwrap();
}

/// A bot is known by what it writes, and opens and fills sets as people do.
#[tokio::test]
async fn a_bot_gets_what_opens_and_fills_a_set() {
    let (server, owner, mut client) = founded_with(|c| {
        per_channel(c);
        c.bots = true;
    })
    .await;
    let create = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "downloads".into(),
        library: true,
        ..Default::default()
    });
    let downloads = change(&mut client, owner.signer(), create).await;
    let bot = Person::bot();
    let steps = bot.state.signed();
    let card = moose_core::community::sign_card(&bot.device, steps, "Builds", [7; 32], &[]);
    let grant = Permissions::VIEW_CHANNEL
        .union(Permissions::SEND_MESSAGES)
        .union(Permissions::ATTACH_FILES);
    let add = Change::AddBot(pb::AddBot {
        card: Some(card),
        grants: vec![pb::ChannelGrant {
            channel: downloads,
            permissions: grant.0,
        }],
    });
    change(&mut client, owner.signer(), add).await;
    let (mut at_bot, _) = Client::login(&server, &bot).await;
    let asked = [
        (Class::Publish, downloads, 1),
        (Class::UploadLarge, downloads, 1),
        (Class::SendFiles, downloads, 1),
    ];
    let (_, tokens) = fetch_tokens(&mut at_bot, &asked).await;
    let given: Vec<usize> = tokens.iter().map(Vec::len).collect();
    assert_eq!(given, [1, 1, 0]);
    let (_, places) = places(&mut at_bot).await.unwrap();
    assert!(places.iter().all(|week| week.len() == 3));
}

#[tokio::test]
async fn version_is_added_to_by_delete_secret() {
    let (server, owner, mut client) = founded_with(per_channel).await;
    let (_, mut them) = member(&server, &owner, &mut client, b"other").await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let (root, version, _) = published(&server, &mut client, (downloads, epoch), 1).await;

    let guess = (version, [9; 32]);
    let err = open_with(&mut them, downloads, root, guess)
        .await
        .unwrap_err();
    refused(&err, ErrorCode::NotFound, NO_VERSION);

    let opened = open_set(&mut client, downloads, root, version)
        .await
        .unwrap();
    added(&server, &mut client, downloads, &opened.set, &File::new(2)).await;
    let addition = send(&mut client, publishing(downloads, epoch, root, &opened.set))
        .await
        .unwrap();
    // An addition is no version.
    let err = open_set(&mut client, downloads, root, addition)
        .await
        .unwrap_err();
    refused(&err, ErrorCode::NotFound, NO_VERSION);

    // A set whose version was deleted meanwhile can't be filled or published.
    let late = open_set(&mut client, downloads, root, version)
        .await
        .unwrap();
    added(&server, &mut client, downloads, &late.set, &File::new(3)).await;
    let delete = Change::DeleteMessage(pb::DeleteMessage {
        channel: downloads,
        message_id: version.to_be_bytes().to_vec(),
    });
    change(&mut client, owner.signer(), delete).await;
    let err = upload(&mut client, File::new(4).upload(downloads, &late.set))
        .await
        .unwrap_err();
    refused(&err, ErrorCode::NotFound, NO_VERSION);
    let err = send(&mut client, publishing(downloads, epoch, root, &late.set))
        .await
        .unwrap_err();
    refused(&err, ErrorCode::NotFound, NO_VERSION);
}

#[tokio::test]
async fn a_fourth_unfinished_set_is_refused() {
    let (server, _, mut client, downloads, epoch) = with_library(100).await;
    let root = item(&mut client, downloads, epoch).await;
    let mut set = Vec::new();
    for _ in 0..3 {
        set = open_set(&mut client, downloads, root, 0).await.unwrap().set;
    }
    let err = open_set(&mut client, downloads, root, 0).await.unwrap_err();
    refused(
        &err,
        ErrorCode::AlreadyDone,
        "Finish or delete one of your unfinished releases first.",
    );
    added(&server, &mut client, downloads, &set, &File::new(1)).await;
    assert_eq!(media_bytes(&server).await, 64);
    drop_set(&mut client, downloads, &set).await.unwrap();
    // Its room is free at once.
    assert_eq!(media_bytes(&server).await, 0);
    open_set(&mut client, downloads, root, 0).await.unwrap();
}

#[tokio::test]
async fn a_set_left_alone_is_cleared_and_gives_its_room_back() {
    let (server, _, mut client, downloads, epoch) = with_library(100).await;
    let idle = new_set(&mut client, downloads, epoch).await;
    added(&server, &mut client, downloads, &idle, &File::new(1)).await;
    let busy = new_set(&mut client, downloads, epoch).await;
    let two = pb::CreateUpload {
        size: 2,
        ..File::new(2).upload(downloads, &busy)
    };
    let two = upload(&mut client, two).await.unwrap();
    assert_eq!(media_bytes(&server).await, 66);

    // As if both were opened, and their files begun, 30 hours ago.
    for query in [
        "UPDATE file_sets SET opened_at = opened_at - 108000, touched_at = touched_at - 108000",
        "UPDATE blobs SET created_at = created_at - 108000",
    ] {
        sqlx::query(query).execute(&server.pool).await.unwrap();
    }
    // A piece keeps its set, and neither the set's files nor its token go by
    // the times of a chat's.
    assert_eq!(put(&server, &two, Some("bytes 0-0/2"), vec![1]).await, 202);
    swept_to(&server, 2).await;
    let left = sets_in(&mut client, downloads).await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].set, busy);
    assert_eq!(put(&server, &two, Some("bytes 1-1/2"), vec![1]).await, 204);

    // A week after it was opened it goes, however recently it was used.
    sqlx::query("UPDATE file_sets SET opened_at = opened_at - 7 * 86400")
        .execute(&server.pool)
        .await
        .unwrap();
    swept_to(&server, 0).await;
    assert!(sets_in(&mut client, downloads).await.is_empty());
    assert_eq!(number(&server, "SELECT count(*) FROM blobs").await, 0);
}

/// How a test takes a version away.
#[derive(Clone, Copy, Debug)]
enum Gone {
    BySender,
    ByEntry,
    WithItsItem,
}

#[tokio::test]
async fn deleting_a_version_takes_its_additions_and_all_files() {
    for how in [Gone::BySender, Gone::ByEntry, Gone::WithItsItem] {
        let (server, owner, mut client, downloads, epoch) = with_library(100).await;
        let root = item(&mut client, downloads, epoch).await;
        let secret = [7; 32];
        let set = open_set(&mut client, downloads, root, 0).await.unwrap().set;
        added(&server, &mut client, downloads, &set, &File::new(1)).await;
        let version = pb::SendMessage {
            delete_tag: moose_core::deletion::tag(&secret).to_vec(),
            ..publishing(downloads, epoch, root, &set)
        };
        let version = send(&mut client, version).await.unwrap();
        let mut additions = Vec::new();
        for n in [2, 3] {
            let opened = open_set(&mut client, downloads, root, version)
                .await
                .unwrap();
            added(&server, &mut client, downloads, &opened.set, &File::new(n)).await;
            let publish = publishing(downloads, epoch, root, &opened.set);
            additions.push(send(&mut client, publish).await.unwrap());
        }
        assert_eq!(media_bytes(&server).await, 3 * 64);

        // An addition goes alone.
        let delete = |id: u64| {
            Change::DeleteMessage(pb::DeleteMessage {
                channel: downloads,
                message_id: id.to_be_bytes().to_vec(),
            })
        };
        change(&mut client, owner.signer(), delete(additions[0])).await;
        swept_to(&server, 2 * 64).await;
        let kept: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM messages WHERE id = ANY($1) AND deleted_hash IS NULL",
        )
        .bind(vec![version as i64, additions[1] as i64])
        .fetch_one(&server.pool)
        .await
        .unwrap();
        assert_eq!(kept, 2, "{how:?}");

        match how {
            Gone::BySender => {
                let take_back = pb::SendMessage {
                    deletes: vec![pb::Deletion {
                        id: version,
                        secret: secret.to_vec(),
                    }],
                    ..message(downloads, epoch)
                };
                send(&mut client, take_back).await.unwrap();
            }
            Gone::ByEntry => {
                change(&mut client, owner.signer(), delete(version)).await;
            }
            Gone::WithItsItem => {
                change(&mut client, owner.signer(), delete(root)).await;
            }
        }
        swept_to(&server, 0).await;
        let left: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM messages WHERE id = ANY($1) AND deleted_hash IS NULL",
        )
        .bind(vec![version as i64, additions[1] as i64])
        .fetch_one(&server.pool)
        .await
        .unwrap();
        assert_eq!(left, 0, "{how:?}");
    }
}

#[tokio::test]
async fn publishing_twice_stores_one_message() {
    let (server, _, mut client, downloads, epoch) = with_library(100).await;
    let root = item(&mut client, downloads, epoch).await;
    let set = open_set(&mut client, downloads, root, 0).await.unwrap().set;
    added(&server, &mut client, downloads, &set, &File::new(1)).await;
    let publish = publishing(downloads, epoch, root, &set);
    let first = send(&mut client, publish.clone()).await.unwrap();
    let count = number(&server, "SELECT count(*) FROM messages").await;
    assert_eq!(send(&mut client, publish).await.unwrap(), first);
    assert_eq!(
        number(&server, "SELECT count(*) FROM messages").await,
        count
    );
}

#[tokio::test]
async fn a_library_takes_no_file_outside_a_set_and_chat_takes_no_set() {
    let (_server, owner, mut client) = founded_with(per_channel).await;
    let (chat, chat_epoch) = channel(&owner, &mut client, false).await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let set = new_set(&mut client, downloads, epoch).await;
    let file = File::new(1);

    let err = upload(&mut client, file.upload(downloads, &[]))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let err = upload(&mut client, file.upload(chat, &set))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let attaching = pb::SendMessage {
        attachments: vec![vec![1; 16]],
        ..message(downloads, epoch)
    };
    let err = send(&mut client, attaching).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let root = item(&mut client, chat, chat_epoch).await;
    let err = send(&mut client, publishing(chat, chat_epoch, root, &set))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let err = open_set(&mut client, chat, root, 0).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
}
