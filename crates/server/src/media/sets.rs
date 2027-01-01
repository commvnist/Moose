//! Release sets: the files of one publication, which the server holds and
//! counts together and publishes all at once or not at all. It knows a set by
//! a random id, who opened it, where it is to be published and its files,
//! never what they are.
//!
//! An unpublished file names its set (`blobs.file_set`). A set left alone for
//! a day, or a week old, is forgotten, and the sweep frees every file that
//! names a set that is gone.
//!
//! Locks are taken in one order everywhere: the set's row, then the row of the
//! version added to, then `media_usage`, then blobs. Deleting a message takes
//! none of the first and third.

use moose_crypto::keys::PublicKey;
use moose_log::attachment::{padme, sealed_len};
use moose_log::permissions::Permissions;
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::{PgConnection, Row};

use crate::App;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::identity::Session;

/// Unfinished sets one person may have in a community.
const MOST_UNFINISHED: i64 = 3;
/// A set nothing was uploaded to for this long is forgotten.
pub(super) const IDLE_SECONDS: u64 = 24 * 3600;
/// And one opened this long ago.
pub(super) const MOST_SECONDS: u64 = 7 * 24 * 3600;
/// The largest file that lists a set's files, before padding and sealed.
const MOST_LIST_BYTES: u64 = 1024 * 1024;

const MISSING: &str = "Some files aren't there yet.";
const CLOSED: &str = "That release isn't open any more. Start it again.";
const NO_VERSION: &str = "That version was deleted, or isn't yours to add to.";

/// A set an upload goes into, as its blob keeps it.
pub(super) struct Into {
    pub release: Vec<u8>,
    /// Until when the upload's token works: as long as the set can live.
    pub token_expires: u64,
}

fn i(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn db(e: sqlx::Error) -> Failure {
    ServerError::from(e).into()
}

fn not_found(what: &str) -> Failure {
    ApiError::new(ErrorCode::NotFound, what).into()
}

/// How many files release `release` of `space` holds, published or not,
/// without those given up or deleted and without the lists.
async fn held(conn: &mut PgConnection, space: u64, release: &[u8]) -> Result<u64, sqlx::Error> {
    let files: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM blobs
         WHERE space = $1 AND release = $2 AND NOT is_list AND (NOT removed OR message > 0)
           AND NOT doomed
           AND NOT (attached_at IS NOT NULL AND message IS NULL)",
    )
    .bind(i(space))
    .bind(release)
    .fetch_one(conn)
    .await?;
    Ok(u(files))
}

/// A version of a release.
struct Version {
    release: Vec<u8>,
    sender_device: Vec<u8>,
}

/// The version that message `id` is, locked with `lock`, if it is one of
/// `thread` of `channel` that isn't deleted. A version is the first message of
/// its release; those after it add files to it.
async fn version(
    conn: &mut PgConnection,
    space: u64,
    (channel, thread, id): (u64, u64, u64),
    lock: &'static str,
) -> Result<Option<Version>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT release, sender_device FROM messages m
         WHERE space = $1 AND channel = $2 AND id = $3 AND thread = $4
           AND release IS NOT NULL AND deleted_hash IS NULL
           AND NOT EXISTS (SELECT 1 FROM messages o
                           WHERE o.space = m.space AND o.release = m.release
                             AND o.id > 0 AND o.id < m.id)
         {lock}"
    )))
    .bind(i(space))
    .bind(i(channel))
    .bind(i(id))
    .bind(i(thread))
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|row| Version {
        release: row.get(0),
        sender_device: row.get(1),
    }))
}

/// The messages that add files to message `id` of `channel`, if that is a
/// version: they go when it does.
pub(crate) async fn additions(
    conn: &mut PgConnection,
    space: i64,
    channel: i64,
    id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT m.id FROM messages v
         JOIN messages m ON m.space = v.space AND m.release = v.release
         WHERE v.space = $1 AND v.channel = $2 AND v.id = $3 AND v.release IS NOT NULL
           AND m.channel = $2 AND m.id > v.id
           AND NOT EXISTS (SELECT 1 FROM messages o
                           WHERE o.space = v.space AND o.release = v.release
                             AND o.id > 0 AND o.id < v.id)
         ORDER BY m.id",
    )
    .bind(space)
    .bind(channel)
    .bind(id)
    .fetch_all(conn)
    .await
}

/// Whether the asker's device, or another of theirs, sent from `sender`. Any
/// member can list another's device in their own document, so one that two
/// members list is taken only from itself.
async fn sent_by(community: &CommunityService, session: &Session, sender: &[u8]) -> bool {
    if sender == session.device.as_bytes() {
        return true;
    }
    let Ok(device) = PublicKey::from_bytes(sender) else {
        return false;
    };
    if !community
        .member_devices(&session.identity)
        .await
        .contains(&device)
    {
        return false;
    }
    let shared = community
        .inspect(|c| {
            c.members.iter().any(|(member, m)| {
                let document = m.identity.document();
                *member != session.identity
                    && (document.devices.iter().any(|d| d.device_key == device)
                        || document.revoked.contains(&device))
            })
        })
        .await;
    shared == Some(false)
}

/// Opens a set for a version of the item `thread` of a library, or for files
/// to add to one of the asker's own versions.
pub async fn open(
    app: &App,
    community: &CommunityService,
    session: &Session,
    o: &pb::OpenSet,
    now: u64,
) -> Result<pb::SetOpened, Failure> {
    if community.is_conversation() || o.thread == 0 || !community.is_library(o.channel).await {
        return Err(ApiError::malformed().into());
    }
    let may = app
        .delivery
        .may_send(community, session, o.channel, now)
        .await
        && community
            .channel_permissions(&session.identity, o.channel, now)
            .await
            .contains(Permissions::ATTACH_FILES);
    if !may {
        return Err(ApiError::not_permitted().into());
    }
    let space = community.space();
    let mut tx = app.pool.begin().await.map_err(db)?;
    // Two openings at once would both find room for a third.
    let key = format!(
        "sets {space} {}",
        crate::media::hex(session.identity.as_bytes())
    );
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(key)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    let unfinished: i64 =
        sqlx::query_scalar("SELECT count(*) FROM file_sets WHERE space = $1 AND opener = $2")
            .bind(i(space))
            .bind(session.identity.as_bytes().as_slice())
            .fetch_one(&mut *tx)
            .await
            .map_err(db)?;
    if unfinished >= MOST_UNFINISHED {
        return Err(ApiError::new(
            ErrorCode::RateLimited,
            "Finish or delete one of your unfinished releases first.",
        )
        .into());
    }
    let root: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM messages
         WHERE space = $1 AND channel = $2 AND id = $3 AND thread = 0
           AND NOT control AND NOT pins AND deleted_hash IS NULL",
    )
    .bind(i(space))
    .bind(i(o.channel))
    .bind(i(o.thread))
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    if root.is_none() {
        return Err(not_found("That thread is gone."));
    }
    let set: [u8; 16] = crate::random_bytes();
    let mut release = set.to_vec();
    if o.adds_to != 0 {
        let place = (o.channel, o.thread, o.adds_to);
        let Some(found) = version(&mut tx, space, place, "").await.map_err(db)? else {
            return Err(not_found(NO_VERSION));
        };
        if !sent_by(community, session, &found.sender_device).await {
            return Err(not_found(NO_VERSION));
        }
        release = found.release;
    }
    sqlx::query(
        "INSERT INTO file_sets (id, space, channel, thread, release, adds_to, opener, opened_at, touched_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8)",
    )
    .bind(set.as_slice())
    .bind(i(space))
    .bind(i(o.channel))
    .bind(i(o.thread))
    .bind(&release)
    .bind(i(o.adds_to))
    .bind(session.identity.as_bytes().as_slice())
    .bind(i(now))
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    let files = held(&mut tx, space, &release).await.map_err(db)?;
    tx.commit().await.map_err(db)?;
    let room = u64::from(app.config.max_release_files).saturating_sub(files);
    Ok(pb::SetOpened {
        set: set.to_vec(),
        room: u32::try_from(room).unwrap_or(u32::MAX),
    })
}

/// Takes the upload `c` into its set, in the transaction that starts it: the
/// set must be the asker's and have room. Its row stays locked until then, so
/// uploads at once count each other, and so does the version's, for the sets
/// that add to one.
pub(super) async fn admit(
    tx: &mut PgConnection,
    community: &CommunityService,
    session: &Session,
    c: &pb::CreateUpload,
    most: u32,
    now: u64,
) -> Result<Into, Failure> {
    let space = community.space();
    let row = sqlx::query(
        "SELECT release, adds_to, thread, opened_at FROM file_sets
         WHERE id = $1 AND space = $2 AND channel = $3 AND opener = $4 FOR UPDATE",
    )
    .bind(&c.set)
    .bind(i(space))
    .bind(i(c.channel))
    .bind(session.identity.as_bytes().as_slice())
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    let Some(row) = row else {
        return Err(not_found(CLOSED));
    };
    let release: Vec<u8> = row.get(0);
    let (adds_to, thread, opened_at) = (u(row.get(1)), u(row.get(2)), u(row.get(3)));
    if c.list {
        if c.size > sealed_len(padme(MOST_LIST_BYTES)) {
            return Err(
                ApiError::new(ErrorCode::TooLarge, "That list of files is too long.").into(),
            );
        }
        let listed: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM blobs
             WHERE file_set = $1 AND is_list AND NOT removed AND NOT doomed)",
        )
        .bind(&c.set)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        if listed {
            return Err(ApiError::malformed().into());
        }
    } else {
        if adds_to != 0 {
            let place = (c.channel, thread, adds_to);
            let found = version(tx, space, place, "FOR NO KEY UPDATE")
                .await
                .map_err(db)?;
            if found.is_none_or(|v| v.release != release) {
                return Err(not_found(NO_VERSION));
            }
        }
        if held(tx, space, &release).await.map_err(db)? >= u64::from(most) {
            return Err(ApiError::new(
                ErrorCode::TooLarge,
                format!("A release can have up to {most} files here."),
            )
            .into());
        }
    }
    sqlx::query("UPDATE file_sets SET touched_at = $2 WHERE id = $1")
        .bind(&c.set)
        .bind(i(now))
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    Ok(Into {
        release,
        token_expires: opened_at.saturating_add(MOST_SECONDS),
    })
}

/// Notes that more of upload `blob` arrived, so its set, if it is in one,
/// isn't left alone.
pub(super) async fn touch(pool: &sqlx::PgPool, blob: &[u8], now: u64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE file_sets SET touched_at = $2
         WHERE id = (SELECT file_set FROM blobs WHERE id = $1)",
    )
    .bind(blob)
    .bind(i(now))
    .execute(pool)
    .await?;
    Ok(())
}

/// The asker's own unfinished sets in a channel.
pub async fn unfinished(
    app: &App,
    community: &CommunityService,
    session: &Session,
    channel: u64,
) -> Result<pb::Sets, Failure> {
    type Found = (
        Vec<u8>,
        i64,
        i64,
        i64,
        Option<Vec<u8>>,
        Option<i64>,
        Option<bool>,
    );
    // One statement, so no set is listed without files it had meanwhile.
    let rows: Vec<Found> = sqlx::query_as(
        "SELECT s.id, s.thread, s.adds_to, s.opened_at, b.id, b.size, b.complete
         FROM file_sets s
         LEFT JOIN blobs b ON b.file_set = s.id AND NOT b.removed AND NOT b.doomed
         WHERE s.space = $1 AND s.opener = $2 AND s.channel = $3
         ORDER BY s.opened_at, s.id, b.created_at, b.id",
    )
    .bind(i(community.space()))
    .bind(session.identity.as_bytes().as_slice())
    .bind(i(channel))
    .fetch_all(&app.pool)
    .await
    .map_err(db)?;
    let mut sets: Vec<pb::UnfinishedSet> = Vec::new();
    for (set, thread, adds_to, opened_at, blob, size, complete) in rows {
        if sets.last().is_none_or(|last| last.set != set) {
            sets.push(pb::UnfinishedSet {
                set,
                thread: u(thread),
                adds_to: u(adds_to),
                opened_at: u(opened_at),
                files: Vec::new(),
            });
        }
        if let (Some(blob), Some(size), Some(complete), Some(last)) =
            (blob, size, complete, sets.last_mut())
        {
            last.files.push(pb::SetFile {
                blob,
                size: u(size),
                complete,
            });
        }
    }
    Ok(pb::Sets { sets })
}

/// Gives up the asker's own unfinished set and its files.
pub async fn drop_set(
    app: &App,
    community: &CommunityService,
    session: &Session,
    set: &[u8],
) -> Result<(), Failure> {
    let mut tx = app.pool.begin().await.map_err(db)?;
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT channel FROM file_sets WHERE id = $1 AND space = $2 AND opener = $3 FOR UPDATE",
    )
    .bind(set)
    .bind(i(community.space()))
    .bind(session.identity.as_bytes().as_slice())
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    if found.is_none() {
        return Err(not_found(CLOSED));
    }
    sqlx::query("SELECT bytes FROM media_usage FOR UPDATE")
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    sqlx::query(
        "WITH gone AS (
             UPDATE blobs SET removed = true
             WHERE file_set = $1 AND NOT removed AND NOT doomed
             RETURNING size)
         UPDATE media_usage SET bytes = bytes - (SELECT coalesce(sum(size), 0)::bigint FROM gone)",
    )
    .bind(set)
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    sqlx::query("DELETE FROM file_sets WHERE id = $1")
        .bind(set)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    tx.commit().await.map_err(db)?;
    Ok(())
}

/// Hangs every file of `m`'s set on message `message`, in the transaction that
/// stores it, and answers the release it publishes. All or none: the set must
/// be the sender's, for this thread, and every file in it whole.
pub async fn publish(
    tx: &mut PgConnection,
    community: &CommunityService,
    session: &Session,
    m: &pb::SendMessage,
    message: i64,
    now: u64,
) -> Result<Vec<u8>, Failure> {
    let space = community.space();
    let row = sqlx::query(
        "SELECT release, adds_to FROM file_sets
         WHERE id = $1 AND space = $2 AND channel = $3 AND thread = $4 AND opener = $5
         FOR UPDATE",
    )
    .bind(&m.set)
    .bind(i(space))
    .bind(i(m.channel))
    .bind(i(m.thread))
    .bind(session.identity.as_bytes().as_slice())
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    let Some(row) = row else {
        return Err(not_found(MISSING));
    };
    let (release, adds_to): (Vec<u8>, u64) = (row.get(0), u(row.get(1)));
    // Held while this is stored: a deletion of the version waits, and then
    // takes this addition with it.
    if adds_to != 0 {
        let place = (m.channel, m.thread, adds_to);
        let found = version(tx, space, place, "FOR SHARE").await.map_err(db)?;
        if found.is_none_or(|v| v.release != release) {
            return Err(not_found(NO_VERSION));
        }
    }
    let files: Vec<(bool, bool)> = sqlx::query_as(
        "UPDATE blobs SET message = $2, attached_at = $3, file_set = NULL
         WHERE file_set = $1 AND NOT removed AND NOT doomed
         RETURNING complete, is_list",
    )
    .bind(&m.set)
    .bind(message)
    .bind(i(now))
    .fetch_all(&mut *tx)
    .await
    .map_err(db)?;
    if !files.iter().any(|(_, list)| !list) || files.iter().any(|(complete, _)| !complete) {
        return Err(not_found(MISSING));
    }
    sqlx::query("DELETE FROM file_sets WHERE id = $1")
        .bind(&m.set)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    Ok(release)
}
