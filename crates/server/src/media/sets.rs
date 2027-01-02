//! Release sets: the files of one publication, which the server holds and
//! counts together and publishes all at once or not at all. It knows a set by
//! a random id, where it is to be published and its files, never what they
//! are, and not whose: whoever asks about a set shows its secret, of which a
//! hash is kept, and a pass of the channel, so that somebody who was removed
//! can do nothing with a secret they still know. All of it comes in by
//! `POST /v1/sealed`; a token pays for opening one and others for its bytes.
//!
//! An open set holds two places ([`moose_crypto::tokens::place_info`]), one of
//! the week it was opened in and one of the week before. A set is at most a
//! week old, so all the sets somebody has open hold a place of one same week,
//! and of those they were given three.
//!
//! An unpublished file names its set (`blobs.file_set`). A set left alone for
//! a day, or a week old, is forgotten, and the sweep frees every file that
//! names a set that is gone. Its places go with it.
//!
//! Locks are taken in one order everywhere: the set's row, then the row of the
//! version added to, then `media_usage`, then blobs. Deleting a message takes
//! none of the first and third.

use moose_crypto::tokens::{self as token, Class, LARGE_TOKEN_BYTES, Token};
use moose_log::attachment::{padme, sealed_len};
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::{PgConnection, Row};

use super::{Libraries, Media, OUT_OF_SPACE, library, sha256};
use crate::App;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};

/// Sets of a channel that are told of.
const MOST_TOLD: i64 = 1000;
/// Sets one request may show secrets of.
const MOST_OWN: usize = 16;
/// Files one request may give up.
const MOST_GIVEN_UP: usize = 1000;
/// A set nothing was uploaded to for this long is forgotten.
pub(super) const IDLE_SECONDS: u64 = 24 * 3600;
/// And one opened this long ago.
pub(super) const MOST_SECONDS: u64 = 7 * 24 * 3600;
/// The largest file that lists a set's files, before padding and sealed.
const MOST_LIST_BYTES: u64 = 1024 * 1024;

const MISSING: &str = "Some files aren't there yet.";
const CLOSED: &str = "That release isn't open any more. Start it again.";
const NO_VERSION: &str = "That version was deleted, or isn't yours to add to.";

/// A set an upload goes into, its row locked.
struct Open {
    release: Vec<u8>,
    adds_to: u64,
    thread: u64,
    /// Until when its uploads' tokens work: as long as the set can live.
    token_expires: u64,
    /// Bytes paid for that no file took.
    credit: u64,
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
         WHERE space = $1 AND release = $2 AND NOT is_list AND NOT removed AND NOT doomed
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
    delete_tag: Option<Vec<u8>>,
}

/// The version that message `id` is, locked with `lock`, if it is one of
/// `thread` of `channel` that isn't deleted. A version is the message of its
/// release that adds no files to another (`adds_files`).
async fn version(
    conn: &mut PgConnection,
    space: u64,
    (channel, thread, id): (u64, u64, u64),
    lock: &'static str,
) -> Result<Option<Version>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT release, delete_tag FROM messages
         WHERE space = $1 AND channel = $2 AND id = $3 AND thread = $4
           AND release IS NOT NULL AND NOT adds_files AND deleted_hash IS NULL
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
        delete_tag: row.get(1),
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
           AND NOT v.adds_files AND m.channel = $2 AND m.adds_files
         ORDER BY m.id",
    )
    .bind(space)
    .bind(channel)
    .bind(id)
    .fetch_all(conn)
    .await
}

/// Checks the pass beside a set's secret: whoever asks reads `channel` now.
async fn reads(
    app: &App,
    community: &CommunityService,
    pass: Option<&pb::TokenPayment>,
    channel: u64,
    now: u64,
) -> Result<crate::sealed::Paid, Failure> {
    let (_, pass) = crate::sealed::pass::reader(&app.tokens, community, pass, channel, now).await?;
    Ok(pass)
}

/// The places that `o` shows, hashed, if they are of this week and the last.
async fn places_shown(
    app: &App,
    community: &CommunityService,
    o: &pb::OpenSet,
    now: u64,
) -> Result<Vec<Vec<u8>>, Failure> {
    if o.week != token::week(now) {
        return Err(crate::sealed::stale().into());
    }
    let shown = |p: &pb::SendToken| {
        Some(Token {
            input: p.input.as_slice().try_into().ok()?,
            output: p.output.clone(),
        })
    };
    let shown: Option<Vec<Token>> = o.places.iter().map(shown).collect();
    let (Some(shown), 2) = (shown, o.places.len()) else {
        return Err(ApiError::malformed().into());
    };
    let of = |week| token::place_info(community.space(), week);
    let weeks = [of(o.week), of(o.week.saturating_sub(1))];
    if !app
        .tokens
        .issued(weeks.into_iter().zip(shown).collect())
        .await?
    {
        return Err(crate::sealed::not_paid().into());
    }
    // In one order, so that two sets wait for each other and don't lock up.
    let mut places: Vec<_> = o.places.iter().map(|p| sha256(&p.input)).collect();
    places.sort();
    Ok(places)
}

/// Opens a set for a version of the item `thread` of a library, or for files
/// to add to a version whose delete secret is shown.
pub async fn open(
    app: &App,
    community: &CommunityService,
    o: &pb::OpenSet,
    now: u64,
) -> Result<pb::SetOpened, Failure> {
    if o.thread == 0
        || o.set.len() != 16
        || o.secret.len() != 32
        || o.adds_secret.len() != if o.adds_to == 0 { 0 } else { 32 }
    {
        return Err(ApiError::malformed().into());
    }
    let _gate = community.write_gate().await?;
    let space = community.space();
    let most = u64::from(app.config.max_release_files);
    let holder = moose_log::sets::holder(&o.secret);
    let opened = |files: u64| pb::SetOpened {
        set: o.set.clone(),
        room: u32::try_from(most.saturating_sub(files)).unwrap_or(u32::MAX),
    };
    // The answer to an earlier try was lost.
    let before: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT release FROM file_sets
         WHERE id = $1 AND space = $2 AND channel = $3 AND opener_hash = $4",
    )
    .bind(&o.set)
    .bind(i(space))
    .bind(i(o.channel))
    .bind(holder.as_slice())
    .fetch_optional(&app.pool)
    .await
    .map_err(db)?;
    if let Some(release) = before {
        let mut conn = app.pool.acquire().await.map_err(db)?;
        return Ok(opened(held(&mut conn, space, &release).await.map_err(db)?));
    }
    let paid = crate::sealed::check(
        &app.tokens,
        community,
        o.payment.as_ref(),
        Class::Publish,
        o.channel,
        1,
        now,
    )
    .await?;
    let places = places_shown(app, community, o, now).await?;
    if !community.is_library(o.channel).await {
        return Err(ApiError::malformed().into());
    }
    let mut tx = app.pool.begin().await.map_err(db)?;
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
    // One of its own: an app could choose another release's for its set.
    let mut release = crate::random_bytes::<16>().to_vec();
    if o.adds_to != 0 {
        let place = (o.channel, o.thread, o.adds_to);
        let shown = moose_log::deletion::tag(&o.adds_secret);
        let found = version(&mut tx, space, place, "").await.map_err(db)?;
        let Some(found) = found.filter(|v| v.delete_tag.as_deref() == Some(&shown[..])) else {
            return Err(not_found(NO_VERSION));
        };
        release = found.release;
    }
    let new = sqlx::query(
        "INSERT INTO file_sets (id, space, channel, thread, release, adds_to, opener_hash, opened_at, touched_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8) ON CONFLICT DO NOTHING",
    )
    .bind(&o.set)
    .bind(i(space))
    .bind(i(o.channel))
    .bind(i(o.thread))
    .bind(&release)
    .bind(i(o.adds_to))
    .bind(holder.as_slice())
    .bind(i(now))
    .execute(&mut *tx)
    .await
    .map_err(db)?
    .rows_affected();
    if new == 0 {
        return Err(ApiError::malformed().into());
    }
    let taken = sqlx::query(
        "INSERT INTO set_places (place, file_set)
         SELECT place, $2 FROM unnest($1::bytea[]) AS p(place) ON CONFLICT DO NOTHING",
    )
    .bind(&places)
    .bind(&o.set)
    .execute(&mut *tx)
    .await
    .map_err(db)?
    .rows_affected();
    if taken != 2 {
        return Err(ApiError::new(
            ErrorCode::AlreadyDone,
            "Finish or delete one of your unfinished releases first.",
        )
        .into());
    }
    let files = held(&mut tx, space, &release).await.map_err(db)?;
    paid.spend(&mut tx).await?;
    tx.commit().await.map_err(db)?;
    Ok(opened(files))
}

/// The set that `secret` shows to be the asker's, its row locked.
async fn locked(
    tx: &mut PgConnection,
    space: u64,
    channel: u64,
    set: &[u8],
    secret: &[u8],
) -> Result<Option<Open>, Failure> {
    let row = sqlx::query(
        "SELECT release, adds_to, thread, opened_at, credit FROM file_sets
         WHERE id = $1 AND space = $2 AND channel = $3 AND opener_hash = $4 FOR UPDATE",
    )
    .bind(set)
    .bind(i(space))
    .bind(i(channel))
    .bind(moose_log::sets::holder(secret).as_slice())
    .fetch_optional(tx)
    .await
    .map_err(db)?;
    Ok(row.map(|row| Open {
        release: row.get(0),
        adds_to: u(row.get(1)),
        thread: u(row.get(2)),
        token_expires: u(row.get(3)).saturating_add(MOST_SECONDS),
        credit: u(row.get(4)),
    }))
}

/// Whether the upload `c` fits into `set`, whose row stays locked until it is
/// stored, so uploads at once count each other, and so does the version's, for
/// the sets that add to one.
async fn fits(
    tx: &mut PgConnection,
    space: u64,
    set: &Open,
    c: &pb::CreateUpload,
    most: u32,
) -> Result<(), Failure> {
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
        return Ok(());
    }
    if set.adds_to != 0 {
        let place = (c.channel, set.thread, set.adds_to);
        let found = version(tx, space, place, "FOR NO KEY UPDATE")
            .await
            .map_err(db)?;
        if found.is_none_or(|v| v.release != set.release) {
            return Err(not_found(NO_VERSION));
        }
    }
    if held(tx, space, &set.release).await.map_err(db)? >= u64::from(most) {
        return Err(ApiError::new(
            ErrorCode::TooLarge,
            format!("A release can have up to {most} files here."),
        )
        .into());
    }
    Ok(())
}

/// Starts an upload into a set, paid for by what the set still holds of
/// earlier tokens and by those that come with it.
pub async fn upload(
    app: &App,
    community: &CommunityService,
    c: &pb::CreateUpload,
    now: u64,
) -> Result<pb::UploadReady, Failure> {
    let media: &Media = &app.media;
    if c.read_hash.len() != 32 || c.size == 0 || c.set.len() != 16 || c.set_secret.len() != 32 {
        return Err(ApiError::malformed().into());
    }
    let _gate = community.write_gate().await?;
    reads(app, community, c.pass.as_ref(), c.channel, now).await?;
    if c.size > media.max_library_sealed {
        return Err(media.too_large(true).into());
    }
    let shown = c.payment.as_ref().map_or(0, |p| p.tokens.len());
    // Of an upload asked for again they are spent already, which is all right.
    let paid = match &c.payment {
        None => Ok(None),
        Some(_) if shown == 0 => return Err(ApiError::malformed().into()),
        Some(payment) => crate::sealed::check(
            &app.tokens,
            community,
            Some(payment),
            Class::UploadLarge,
            c.channel,
            shown,
            now,
        )
        .await
        .map(Some),
    };
    let libraries = library::channels(app).await;
    let space = community.space();
    let bearer = super::new_token(&[]);
    let token_hash = sha256(bearer.as_bytes());
    let mut tx = app.pool.begin().await.map_err(db)?;
    let Some(set) = locked(&mut tx, space, c.channel, &c.set, &c.set_secret).await? else {
        return Err(not_found(CLOSED));
    };
    let again: Option<Vec<u8>> = sqlx::query_scalar(
        "UPDATE blobs SET token_hash = $5
         WHERE file_set = $1 AND read_hash = $2 AND size = $3 AND is_list = $4
           AND NOT complete AND NOT removed AND NOT doomed
         RETURNING id",
    )
    .bind(&c.set)
    .bind(&c.read_hash)
    .bind(i(c.size))
    .bind(c.list)
    .bind(&token_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db)?;
    if let Some(blob) = again {
        tx.commit().await.map_err(db)?;
        return Ok(pb::UploadReady {
            blob,
            token: bearer,
            ..Default::default()
        });
    }
    let paid = paid?;
    fits(&mut tx, space, &set, c, app.config.max_release_files).await?;
    let credit = set.credit.saturating_add(shown as u64 * LARGE_TOKEN_BYTES);
    // Another of the person's devices used what this one counted on.
    let Some(credit) = credit.checked_sub(c.size) else {
        return Err(crate::sealed::not_paid().into());
    };
    let used: i64 = sqlx::query_scalar("SELECT bytes FROM media_usage FOR UPDATE")
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    let (used, filled) = (u(used), u(used).saturating_add(c.size));
    let held = Libraries::used(&mut tx, &libraries).await?;
    // Never past three quarters of the cap, so that chat goes on.
    if held.saturating_add(c.size) > Libraries::most(media.cap) || filled > media.cap / 4 * 3 {
        tracing::warn!(
            held,
            used,
            cap = media.cap,
            "a library upload was refused: libraries have their share of the media cap"
        );
        let why = if filled > media.cap {
            OUT_OF_SPACE
        } else {
            library::FULL
        };
        return Err(ApiError::new(ErrorCode::Unavailable, why).into());
    }
    let blob: [u8; 16] = crate::random_bytes();
    sqlx::query(
        "INSERT INTO blobs (id, space, channel, uploader, size, token_hash, token_expires, read_hash, created_at, file_set, release, is_list)
         VALUES ($1, $2, $3, '', $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(blob.as_slice())
    .bind(i(space))
    .bind(i(c.channel))
    .bind(i(c.size))
    .bind(&token_hash)
    .bind(i(set.token_expires))
    .bind(&c.read_hash)
    .bind(i(now))
    .bind(&c.set)
    .bind(&set.release)
    .bind(c.list)
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    sqlx::query("UPDATE media_usage SET bytes = bytes + $1")
        .bind(i(c.size))
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    sqlx::query("UPDATE file_sets SET touched_at = $2, credit = $3 WHERE id = $1")
        .bind(&c.set)
        .bind(i(now))
        .bind(i(credit))
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    if let Some(paid) = paid {
        paid.spend(&mut tx).await?;
    }
    tx.commit().await.map_err(db)?;
    media.note_filled(filled);
    Ok(pb::UploadReady {
        blob: blob.to_vec(),
        token: bearer,
        ..Default::default()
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

/// The unfinished sets in a channel: all there is of those whose secret is
/// shown, and of others what tells whether they are one's own.
pub async fn unfinished(
    app: &App,
    community: &CommunityService,
    g: &pb::GetSets,
    now: u64,
) -> Result<pb::Sets, Failure> {
    type Found = (Vec<u8>, Vec<u8>, i64, i64, i64, i64);
    if g.own.len() > MOST_OWN || g.own.iter().any(|o| o.secret.len() != 32) {
        return Err(ApiError::malformed().into());
    }
    let pass = reads(app, community, g.pass.as_ref(), g.channel, now).await?;
    // One view of both, so no set is listed without files it had meanwhile.
    let mut tx = app.pool.begin().await.map_err(db)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    let rows: Vec<Found> = sqlx::query_as(
        "SELECT id, opener_hash, thread, adds_to, opened_at, credit FROM file_sets
         WHERE space = $1 AND channel = $2 ORDER BY opened_at, id LIMIT $3",
    )
    .bind(i(community.space()))
    .bind(i(g.channel))
    .bind(MOST_TOLD)
    .fetch_all(&mut *tx)
    .await
    .map_err(db)?;
    let mut sets = Vec::with_capacity(rows.len());
    for (set, holder, thread, adds_to, opened_at, credit) in rows {
        let own = |o: &pb::OwnSet| o.set == set && moose_log::sets::holder(&o.secret)[..] == holder;
        if !g.own.iter().any(own) {
            sets.push(pb::UnfinishedSet {
                set,
                holder,
                ..Default::default()
            });
            continue;
        }
        let files: Vec<(Vec<u8>, i64, bool)> = sqlx::query_as(
            "SELECT id, size, complete FROM blobs
             WHERE file_set = $1 AND NOT removed AND NOT doomed ORDER BY created_at, id",
        )
        .bind(&set)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        let file = |(blob, size, complete)| pb::SetFile {
            blob,
            size: u(size),
            complete,
        };
        sets.push(pb::UnfinishedSet {
            set,
            holder,
            thread: u(thread),
            adds_to: u(adds_to),
            opened_at: u(opened_at),
            files: files.into_iter().map(file).collect(),
            credit: u(credit),
        });
    }
    tx.commit().await.map_err(db)?;
    let sets = pb::Sets { sets };
    let bytes = moose_proto::Message::encoded_len(&sets) as u64;
    if !crate::sealed::pass::charge(&app.pool, &pass, bytes)
        .await
        .map_err(db)?
    {
        return Err(crate::sealed::stale().into());
    }
    Ok(sets)
}

/// Gives up the asker's own unfinished set and its files, or some of these.
pub async fn drop_set(
    app: &App,
    community: &CommunityService,
    d: &pb::DropSet,
    now: u64,
) -> Result<(), Failure> {
    if d.set.len() != 16 || d.secret.len() != 32 || d.blobs.len() > MOST_GIVEN_UP {
        return Err(ApiError::malformed().into());
    }
    let _gate = community.write_gate().await?;
    reads(app, community, d.pass.as_ref(), d.channel, now).await?;
    let mut tx = app.pool.begin().await.map_err(db)?;
    let space = community.space();
    if locked(&mut tx, space, d.channel, &d.set, &d.secret)
        .await?
        .is_none()
    {
        return Err(not_found(CLOSED));
    }
    sqlx::query("SELECT bytes FROM media_usage FOR UPDATE")
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    sqlx::query(
        "WITH gone AS (
             UPDATE blobs SET removed = true
             WHERE file_set = $1 AND NOT removed AND NOT doomed AND ($2 OR id = ANY($3))
             RETURNING size)
         UPDATE media_usage SET bytes = bytes - (SELECT coalesce(sum(size), 0)::bigint FROM gone)",
    )
    .bind(&d.set)
    .bind(d.blobs.is_empty())
    .bind(&d.blobs)
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    if d.blobs.is_empty() {
        sqlx::query("DELETE FROM file_sets WHERE id = $1")
            .bind(&d.set)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
    }
    tx.commit().await.map_err(db)?;
    Ok(())
}

/// What the message that published a set is noted with.
pub struct Published {
    pub release: Vec<u8>,
    pub adds_files: bool,
}

/// Hangs every file of `m`'s set on message `message`, in the transaction that
/// stores it, and answers the release it publishes. All or none: the set must
/// be the sender's, as its secret shows, for this thread, and every file in it
/// whole.
pub async fn publish(
    tx: &mut PgConnection,
    community: &CommunityService,
    m: &pb::SendMessage,
    message: i64,
    now: u64,
) -> Result<Published, Failure> {
    let space = community.space();
    let set = locked(tx, space, m.channel, &m.set, &m.set_secret).await?;
    let Some(set) = set.filter(|set| set.thread == m.thread) else {
        return Err(not_found(MISSING));
    };
    let (release, adds_to) = (set.release, set.adds_to);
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
    Ok(Published {
        release,
        adds_files: adds_to != 0,
    })
}
