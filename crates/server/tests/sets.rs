//! Release sets: the files of one publication, held, counted, published and
//! deleted together.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use common::sets::*;
use common::*;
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

async fn begin(client: &mut Client, c: pb::CreateUpload) -> Result<pb::UploadReady, pb::Error> {
    match client.request(Request::CreateUpload(c)).await? {
        Reply::UploadReady(ready) => Ok(ready),
        other => panic!("unexpected reply {other:?}"),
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
    let ready = begin(client, file.upload(channel, set)).await.unwrap();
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
    let last = begin(&mut client, files[25].upload(downloads, &set))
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
    let upload = || File::new(1).upload(downloads, &opened.set);
    let mut last = Vec::new();
    for _ in 0..3 {
        last = begin(&mut client, upload()).await.unwrap().blob;
    }
    let err = begin(&mut client, upload()).await.unwrap_err();
    refused(
        &err,
        ErrorCode::TooLarge,
        "A release can have up to 3 files here.",
    );
    // The list of the files isn't one of them, and there is one alone.
    let list = pb::CreateUpload {
        list: true,
        ..upload()
    };
    begin(&mut client, list.clone()).await.unwrap();
    let err = begin(&mut client, list.clone()).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let large = pb::CreateUpload {
        size: 2_000_000,
        ..list
    };
    let err = begin(&mut client, large).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);

    let remove = pb::RemoveUpload {
        blob: last,
        ..Default::default()
    };
    client.request(Request::RemoveUpload(remove)).await.unwrap();
    begin(&mut client, upload()).await.unwrap();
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
    let (first, second, ()) = tokio::join!(begin(a, first), begin(b, second), release);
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
    let upload = || File::new(1).upload(downloads, &set);
    begin(&mut client, upload()).await.unwrap();
    let outcomes = at_once(&server, (&mut client, upload()), (&mut other, upload())).await;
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
    let upload = |set: &[u8]| File::new(9).upload(downloads, set);
    begin(&mut client, upload(&opened.set)).await.unwrap();
    let err = begin(&mut client, upload(&opened.set)).await.unwrap_err();
    assert_eq!(code(&err), ErrorCode::TooLarge);
    drop_set(&mut client, &opened.set).await.unwrap();

    let first = open_set(&mut client, downloads, root, version)
        .await
        .unwrap();
    let second = open_set(&mut client, downloads, root, version)
        .await
        .unwrap();
    let outcomes = at_once(
        &server,
        (&mut client, upload(&first.set)),
        (&mut other, upload(&second.set)),
    )
    .await;
    one_of(outcomes);
}

#[tokio::test]
async fn only_who_opened_a_set_fills_lists_drops_or_publishes_it() {
    let (server, owner, mut client) = founded_with(per_channel).await;
    // Before the library's group starts, which then counts them in.
    let (_, mut them) = member(&server, &owner, &mut client, b"other").await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let root = item(&mut client, downloads, epoch).await;
    let set = open_set(&mut client, downloads, root, 0).await.unwrap().set;
    let file = File::new(1);
    let blob = added(&server, &mut client, downloads, &set, &file).await;

    let err = begin(&mut them, File::new(2).upload(downloads, &set))
        .await
        .unwrap_err();
    refused(&err, ErrorCode::NotFound, CLOSED);
    assert!(sets_in(&mut them, downloads).await.is_empty());
    let err = drop_set(&mut them, &set).await.unwrap_err();
    refused(&err, ErrorCode::NotFound, CLOSED);
    let err = send(&mut them, publishing(downloads, epoch, root, &set))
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

#[tokio::test]
async fn only_a_versions_sender_adds_to_it() {
    let (server, owner, mut client) = founded_with(per_channel).await;
    let (_, mut them) = member(&server, &owner, &mut client, b"other").await;
    let (downloads, epoch) = library(&owner, &mut client).await;
    let (root, version, _) = published(&server, &mut client, (downloads, epoch), 1).await;

    let err = open_set(&mut them, downloads, root, version)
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
    change(&mut client, &owner.identity, delete).await;
    let err = begin(&mut client, File::new(4).upload(downloads, &late.set))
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
        ErrorCode::RateLimited,
        "Finish or delete one of your unfinished releases first.",
    );
    added(&server, &mut client, downloads, &set, &File::new(1)).await;
    assert_eq!(media_bytes(&server).await, 64);
    drop_set(&mut client, &set).await.unwrap();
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
    let two = begin(&mut client, two).await.unwrap();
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
    let ways = [Gone::BySender, Gone::ByEntry, Gone::WithItsItem];
    // Also where a failover numbered the additions below their version.
    for (how, renumbered) in ways.into_iter().flat_map(|w| [(w, false), (w, true)]) {
        let (server, owner, mut client, downloads, epoch) = with_library(100).await;
        let root = item(&mut client, downloads, epoch).await;
        let secret = [7; 32];
        let set = open_set(&mut client, downloads, root, 0).await.unwrap().set;
        added(&server, &mut client, downloads, &set, &File::new(1)).await;
        let version = pb::SendMessage {
            delete_tag: moose_core::deletion::tag(&secret).to_vec(),
            ..publishing(downloads, epoch, root, &set)
        };
        let mut version = send(&mut client, version).await.unwrap();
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

        if renumbered {
            sqlx::query(
                "WITH files AS (UPDATE blobs SET message = 1000 WHERE message = $1)
                 UPDATE messages SET id = 1000 WHERE id = $1",
            )
            .bind(version as i64)
            .execute(&server.pool)
            .await
            .unwrap();
            version = 1000;
        }

        // An addition goes alone.
        let delete = |id: u64| {
            Change::DeleteMessage(pb::DeleteMessage {
                channel: downloads,
                message_id: id.to_be_bytes().to_vec(),
            })
        };
        change(&mut client, &owner.identity, delete(additions[0])).await;
        swept_to(&server, 2 * 64).await;
        let kept: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM messages WHERE id = ANY($1) AND deleted_hash IS NULL",
        )
        .bind(vec![version as i64, additions[1] as i64])
        .fetch_one(&server.pool)
        .await
        .unwrap();
        assert_eq!(kept, 2, "{how:?} {renumbered}");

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
                change(&mut client, &owner.identity, delete(version)).await;
            }
            Gone::WithItsItem => {
                change(&mut client, &owner.identity, delete(root)).await;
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
        assert_eq!(left, 0, "{how:?} {renumbered}");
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

    let err = begin(&mut client, file.upload(downloads, &[]))
        .await
        .unwrap_err();
    assert_eq!(code(&err), ErrorCode::Malformed);
    let err = begin(&mut client, file.upload(chat, &set))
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
