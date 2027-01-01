//! Delivery for channel groups: the server orders each channel group's
//! commits (one per epoch), stores and forwards sealed messages, keeps key
//! packages, and lets one device claim each keyring request. It reads none
//! of them; every device checks commits and messages itself.
//!
//! Who may take part follows the signed log: only devices that may read a
//! channel (as the shared core derives it) fetch or send there, and a
//! message is refused while an entry that changed who may read the channel
//! has no commit after it, so it never reaches a device the log removed.
//!
//! Writes that order a group (a commit, a message) take their space's lock
//! and send their event under it, so every device connected to one process
//! receives a space's commits and messages in the order they were stored,
//! and a space's message ids are stored in order, which the copies that
//! read them by id go by. Spaces don't wait for each other. Across
//! processes the group's row lock keeps them stored in order, while their
//! events may arrive out of it: a device waits for a commit before opening
//! a message sealed past its epoch, and opens one sealed before a commit
//! it has already taken in.

pub mod expiry;
pub mod fair_use;
pub mod sealed;
pub mod senders;
pub mod webhooks;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moose_crypto::keys::PublicKey;
use moose_log::permissions::Permissions;
use moose_log::wait;
use moose_proto::v1::{self as pb, ErrorCode};
use sha2::{Digest as _, Sha256};
use sqlx::{PgPool, Row as _};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{MutexGuard, Semaphore, SemaphorePermit};

use crate::Outgoing;
use crate::bus::Events;
use crate::community::{CommunityService, Failure, MayMention};
use crate::error::{ApiError, ServerError};
use crate::identity::Session;
use crate::limits::{Episodes, Limiter};
use crate::told::{self, Stamp};

/// An envelope's largest encoded size: 64 KiB of ciphertext and its header.
pub const MAX_ENVELOPE_BYTES: usize = 66 * 1024;
/// A commit with its welcome and the tree beside it: creating a group
/// takes about 5.6 KB a device with X-Wing keys (16.6 MB at 3,000), so this
/// holds about 5,500. Larger than a frame, it comes in parts
/// (`SubmitCommitPart`). Every reply stays within a frame: the commit
/// alone, and the welcome with the tree, are each at most
/// `MAX_REPLY_PART_BYTES` (8.4 MB and 8.2 MB at 3,000 devices).
pub const MAX_COMMIT_BYTES: usize = 32 * 1024 * 1024;
/// The most of a commit one reply carries: below the 16 MiB frame that
/// WebSocket clients accept by default.
pub const MAX_REPLY_PART_BYTES: usize = 15 * 1024 * 1024;
pub const MAX_KEY_PACKAGE_BYTES: usize = 16 * 1024;
/// Key packages kept per device; publishing more drops the oldest.
pub const MAX_KEY_PACKAGES: i64 = 100;
pub const MAX_PAGE: u32 = 100;
/// Messages one GetHistory may ask for by id (a channel's pins at most).
pub const MAX_HISTORY_IDS: usize = 50;
/// A page of commits stops once past this size (it always holds one).
pub const MAX_COMMITS_PAGE_BYTES: usize = 4 * 1024 * 1024;
/// Commits are kept this long; a device offline longer is added again.
const COMMIT_DAYS: i32 = moose_mls_wire::encryption::COMMITS_KEPT_DAYS as i32;
/// How long a deleted message's mark stands (`deleted_sends`). An app keeps
/// a text it got no answer for, and sends it again whenever it next opens; a
/// device that stayed away longer signs in anew.
const DELETED_SENDS_DAYS: i32 = crate::account::signin::RETURN_DAYS;
/// How long a device holds the change a group needs (`ClaimCommit`).
pub const COMMIT_LEASE_SECONDS: u64 = 60;
/// The same to start a group of so many devices again, where that counts
/// ([`Delivery::complain`]): nobody else changes it meanwhile, so no longer
/// than an app needs for each device's keys and the upload.
fn start_lease_seconds(devices: usize) -> u64 {
    (15 + devices as u64 / 100).min(COMMIT_LEASE_SECONDS)
}
/// Bytes a member may submit for storing (commits and messages) at once,
/// refilled at this much an hour.
pub const STORE_BUDGET_BYTES: f64 = 64.0 * 1024.0 * 1024.0;
/// Bytes of control messages a member may store while timed out, at once
/// and each hour: thirty of the largest, for the keys their devices still
/// ask for and answer with, each message counting as at least
/// `LEAST_COUNTED`.
const TIMED_OUT_BYTES: f64 = 2.0 * 1024.0 * 1024.0;
const LEAST_COUNTED: usize = 4096;
/// How long a device's claim to answer a keyring request stands.
pub const KEYRING_CLAIM_MINUTES: i32 = 5;
/// How long the server waits at least between looks for claims that ended.
const CLAIMS_FORGOTTEN_EVERY: Duration = Duration::from_secs(5);
/// One-time key packages of one device that one identity may claim at
/// once, refilled at this many an hour; and of one device by everyone
/// (a client publishes 10). Past either, a claim gets the device's
/// last-resort package, so no one member can empty a device's one-time
/// packages, and adding it never stops. Three or more members acting
/// together can still take all 10 an hour. Counted in each process apart.
pub const ONE_TIME_CLAIMS_PER_CLAIMER: f64 = 4.0;
pub const ONE_TIME_CLAIMS_PER_DEVICE: f64 = 10.0;
/// How often readers are told at once that a device whose packages were of no
/// use has some again, refilled at this many an hour.
const USABLE_AGAIN: f64 = 4.0;
/// How often a device may ask at once to be added anew to a group, refilled at
/// this many an hour, and all of a member's devices together: each time,
/// somebody's app makes a commit that every reader fetches. One change can keep
/// all of them out at once. Counted in each process apart.
pub const ADD_ANEW_ASKS: f64 = 4.0;
pub const ADD_ANEW_ASKS_PER_MEMBER: f64 = 20.0;
/// How many changes to one group's encryption one member may have ordered at
/// once, and how many seconds until one more ([`Delivery::pace_commit`]); and
/// the same for whoever may remove members, whose app has more to follow.
/// A change that follows somebody else's entry first takes from an allowance of
/// its own ([`FOLLOWING_AT_ONCE`]).
/// Only in a group of at most [`PACED_DEVICES`], as
/// [`Readers::counted`](moose_log::encryption::Readers::counted) counts: there apps replace a broken
/// group at once, so this is what bounds how often a changed app has them do
/// it. In a larger one they wait longer each time instead.
pub const COMMITS_AT_ONCE: f64 = 10.0;
pub const COMMIT_EVERY: f64 = 10.0;
pub const COMMITS_AT_ONCE_MANAGING: f64 = 30.0;
pub const COMMIT_EVERY_MANAGING: f64 = 5.0;
pub const PACED_DEVICES: usize = 40;
/// The same for changes that follow somebody else's entry, whoever makes them:
/// one member alone online lets a crowd in as it comes, and past that several
/// at a time. It is bounded as well, as a second member could make entries for
/// a changed app to follow.
pub const FOLLOWING_AT_ONCE: f64 = 20.0;
pub const FOLLOWING_EVERY: f64 = 5.0;
/// How long a new group stands against changes of whoever used as much of
/// their allowance as the member who started it, or more: enough for everybody
/// to join it and send what waited; and against changes that follow an entry, of
/// whoever else. Else a changed app that ends each one as
/// it hears of it could be faster than all of them.
pub const NEW_GROUP_STANDS: f64 = 3.0;

/// In a larger group what counts is each change that others couldn't read
/// ([`Delivery::complain`]): against its sender, as a fault, and against
/// whoever complains of it by starting another group, or asking to be added
/// anew. So many of each at once, and how many seconds until one more. One of
/// the two did wrong, and nobody can tell here which; so what it costs the
/// one who did is bounded whoever's word is false.
pub const COMPLAINTS_AT_ONCE: f64 = 3.0;
pub const COMPLAINT_EVERY: f64 = 3600.0;
/// So many more faults may stand against a member whose changes follow an
/// entry: false complaints of others mustn't keep who was removed in a group.
/// No more than that is counted.
pub const FAULTS_FOLLOWING: f64 = 1.0;
/// How long nobody else may have followed an entry before one past that does.
pub const LEFT_UNFOLLOWED: f64 = 60.0;
/// The same where the entry takes a device away, which reads on until then.
/// Longer than the last of those named takes to have its turn (31 s): before
/// that it would be a change free of cost for whoever doesn't wait for theirs.
pub const LEFT_UNREMOVED: f64 = 40.0;
/// Key packages one member may claim at once in requests for many
/// ([`Delivery::claim_key_packages`]), and each second: as many as one by one.
pub const CLAIMS_AT_ONCE: f64 = 6000.0;
pub const CLAIMS_A_SECOND: f64 = 15.0;
/// And in one such request.
pub const CLAIMS_IN_ONE: usize = 500;

/// Whether changes to the group are counted ([`Delivery::pace_commit`]).
fn is_paced(community: &CommunityService, group: u64) -> bool {
    let readers = community.group(group).map(|g| g.readers.counted());
    readers.is_some_and(|devices| devices <= PACED_DEVICES)
}

/// Whose allowance one is, how many seconds until it is full, and the one for
/// changes that follow an entry; how long ago it was counted, and how long the
/// group they started has stood, if it stands.
type Paced = (Vec<u8>, f64, f64, f64, Option<f64>);

/// Whether what `commit` makes of a group at `head` follows the log: the
/// readers changed since, by an entry of somebody else's too. Such a change
/// has an allowance of its own ([`FOLLOWING_AT_ONCE`]). Each entry is followed
/// once.
async fn follows_log(
    community: &CommunityService,
    session: &Session,
    group: u64,
    head: u64,
    commit: &pb::SubmitCommit,
    tx: &mut sqlx::PgConnection,
) -> Result<bool, ServerError> {
    if community.group(group).is_none_or(|g| g.newest <= head) {
        return Ok(false);
    }
    let changed = community.changed_since(group, head, commit.head_sequence);
    let changed: Vec<i64> = changed.iter().map(|(at, _)| i(*at)).collect();
    let since: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT entry FROM governance_log WHERE space = $1 AND sequence = ANY($2)",
    )
    .bind(sp(community))
    .bind(changed)
    .fetch_all(tx)
    .await?;
    use moose_proto::Message as _;
    let author = |entry: &Vec<u8>| {
        let signed = pb::Signed::decode(entry.as_slice()).ok()?;
        let entry = pb::CommunityEntry::decode(signed.body.as_slice()).ok()?;
        Some(entry.author)
    };
    Ok((since.iter().filter_map(author)).any(|who| who != session.identity.as_bytes()))
}

/// The entries `commit` follows that changed who reads the group since `head`.
async fn unfollowed(
    community: &CommunityService,
    group: u64,
    head: u64,
    commit: &pb::SubmitCommit,
    tx: &mut sqlx::PgConnection,
) -> Result<Option<Unfollowed>, ServerError> {
    let newest = community.group(group).map_or(0, |g| g.newest);
    if newest <= head || commit.head_sequence < newest {
        return Ok(None);
    }
    let changed = community.changed_since(group, head, commit.head_sequence);
    let taking = changed.iter().find(|(_, takes)| *takes);
    let Some(&(first, takes)) = taking.or(changed.first()) else {
        return Ok(None);
    };
    let since: Option<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM now() - appended_at)::float8 FROM governance_log
         WHERE space = $1 AND sequence = $2",
    )
    .bind(sp(community))
    .bind(i(first))
    .fetch_optional(tx)
    .await?;
    Ok(since.map(|since| Unfollowed { takes, since }))
}

/// Spaces whose commits and messages are stored at once. Each holds one of
/// the pool's 20 connections and may ask for a second meanwhile, so this
/// leaves some for everything else; the rest wait here, as long as it takes.
const STORED_AT_ONCE: usize = 8;

/// What a commit to the database was to store.
enum Row {
    Message {
        space: i64,
        id: i64,
    },
    Commit {
        space: i64,
        group: i64,
        epoch: i64,
        hash: [u8; 32],
    },
}

impl Row {
    /// Whether it was stored; None while its transaction, `stamp`, is under
    /// way. Looked for, since a crash may have the number given out again.
    async fn stored(&self, stamp: &Stamp, pool: &PgPool) -> Result<Option<bool>, sqlx::Error> {
        match stamp.stored(pool).await? {
            None => Ok(None),
            Some(_) => self.is_there(pool).await.map(Some),
        }
    }

    async fn is_there(&self, pool: &PgPool) -> Result<bool, sqlx::Error> {
        match self {
            Self::Message { space, id } => {
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)",
                )
                .bind(space)
                .bind(id)
                .fetch_one(pool)
                .await
            }
            Self::Commit {
                space,
                group,
                epoch,
                hash,
            } => {
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM group_commits WHERE space = $1 AND channel = $2
                         AND epoch = $3 AND sha256(commit) = $4)",
                )
                .bind(space)
                .bind(group)
                .bind(epoch)
                .bind(hash.as_slice())
                .fetch_one(pool)
                .await
            }
        }
    }
}

/// What follows a message once it is stored.
struct After {
    events: Arc<Events>,
    community: Option<Arc<CommunityService>>,
    message: pb::StoredMessage,
    now: u64,
    /// What it adds to its sender's files, and when it goes.
    sending: Option<(crate::shares::Sending, Option<i64>)>,
    /// The files its sender took back.
    freed: Option<(
        Arc<crate::shares::Shares>,
        PublicKey,
        Vec<crate::shares::Freed>,
    )>,
    deleted: Option<Arc<tokio::sync::Notify>>,
}

impl After {
    async fn told(self) {
        if let Some((sending, expires_at)) = self.sending {
            sending.stored(expires_at, self.now);
        }
        if let Some((shares, identity, freed)) = self.freed {
            shares.deleted(&identity, freed, self.now);
        }
        if let Some(deleted) = self.deleted {
            deleted.notify_one();
        }
        let Some(community) = self.community else {
            return;
        };
        // A removal stored through another process meanwhile leaves the
        // removed device out of the audience. The message is stored, so a
        // failure here is logged rather than refused, which would make the
        // client send it again.
        if let Err(e) = community.catch_up().await {
            tracing::warn!(error = %e, "catching up before announcing a message failed");
        }
        if let Some(readers) = community.readers(self.message.channel) {
            let event = pb::event::Event::Message(self.message);
            self.events
                .send(Outgoing::to_readers(community.space(), &readers, event));
        }
    }
}

/// Who sends a message: a signed-in device, or (decision record 0006) an
/// unnamed member paying with tokens over `POST /v1/sealed`.
#[derive(Clone, Copy)]
pub enum Sender<'a> {
    Signed(&'a Session),
    Sealed(&'a crate::sealed::Tokens),
}

pub struct Delivery {
    pool: PgPool,
    events: Arc<Events>,
    /// What each account holds of the space for files.
    shares: Arc<crate::shares::Shares>,
    /// Places for spaces storing now ([`Delivery::turn`]).
    storing: Semaphore,
    /// Bytes (commits and messages) each member may still store.
    stored_bytes: Limiter<PublicKey>,
    /// Texts and mentions each member may still send.
    pub fair_use: fair_use::FairUse,
    /// What members' devices tell others about their keys in a call
    /// ([`Delivery::pass_call_keys`]): each to one device, all to one, and in all.
    call_keys_of: Limiter<(PublicKey, PublicKey)>,
    call_keys_to: Limiter<(PublicKey, PublicKey)>,
    call_keys: Limiter<PublicKey>,
    /// One-time key packages claimed per claiming identity and device, and
    /// per device.
    one_time_by_claimer: Limiter<(PublicKey, PublicKey)>,
    one_time_by_device: Limiter<PublicKey>,
    /// How often it was news that a device has packages of use again, by
    /// space.
    usable_again: Limiter<(u64, PublicKey)>,
    /// Asks of each device, and of each member, to be added anew, by space
    /// and group.
    add_anew_asks: Limiter<(u64, u64, PublicKey)>,
    add_anew_asks_by_member: Limiter<(u64, u64, PublicKey)>,
    /// Key packages claimed many at once.
    claims_of_many: Limiter<PublicKey>,
    /// Messages each bot may still send.
    bot_sends: Limiter<PublicKey>,
    /// Bytes of control messages members stored while timed out.
    timed_out_bytes: Limiter<PublicKey>,
    timed_out_refused: Episodes<PublicKey>,
    /// Told when a message its sender deleted may have left files to
    /// delete.
    pub deleted: Arc<tokio::sync::Notify>,
    /// Told when a device claimed a keyring request ([`forget_claims`]).
    claimed: tokio::sync::Notify,
    pub clock: crate::expiry::Clock,
    /// Webhook posts some devices may not relay for a while.
    pub(crate) posts_kept_back: crate::webhooks::KeptBack,
}

fn stale_epoch(epoch: u64) -> ApiError {
    ApiError::new(
        ErrorCode::StaleEpoch,
        format!("This channel moved on to epoch {epoch}. The app will catch up and try again."),
    )
}

/// A change that isn't ordered now, but may be in `seconds`.
fn not_yet(seconds: f64) -> Failure {
    let mut refused = ApiError::new(
        ErrorCode::RateLimited,
        "This channel's encryption was changed a lot just now. The app will try again.",
    );
    refused.wait_ms = (seconds.max(0.0) * 1000.0).ceil() as u32;
    refused.into()
}

/// The entries that changed who reads a group since the change it stands at.
struct Unfollowed {
    /// One of them took a device away.
    takes: bool,
    /// How long ago the first of those was stored, in seconds; or of all, if
    /// none does.
    since: f64,
}

/// The claim to start a large group again that is in force, or was.
struct Claim {
    device: Vec<u8>,
    /// Taking it was counted as a complaint.
    complains: bool,
    /// How much longer it holds, in seconds.
    left: f64,
}

/// What pays for a complaint ([`Delivery::complain`]).
#[derive(Clone, Copy)]
enum Paid {
    Nothing,
    /// The claim to start the group, where that was counted as one itself.
    ByClaim {
        complains: bool,
    },
    /// Nothing: whoever asks to be added anew.
    Asks,
}

fn group_behind() -> ApiError {
    ApiError::new(
        ErrorCode::GroupBehind,
        "Who can read this channel just changed. The app will update the channel's encryption and send again.",
    )
}

fn too_large() -> ApiError {
    ApiError::new(ErrorCode::TooLarge, "That's too large to send.")
}

fn not_found(what: &str) -> ApiError {
    ApiError::new(ErrorCode::NotFound, format!("No {what} is available."))
}

/// Whether message `m`, deleted here, may be one sent again after a failover of
/// the last half year, which a copy that hasn't read it yet has, or has set
/// aside, under the id the hub before gave it (aside.rs): its place stays that
/// long, as [`DELETED_SENDS_DAYS`] has it, for its send id tells such a copy
/// that it is gone.
macro_rules! may_be_aside {
    () => {
        "(m.send_id IS NOT NULL AND EXISTS (
             SELECT 1 FROM takeovers k
             WHERE k.space = m.space AND k.first <= m.id AND k.at > now() - interval '180 days'))"
    };
}
const _: () = assert!(DELETED_SENDS_DAYS == 180);

/// Deletes message `id` of `channel` in `space`, and the replies in the
/// thread it roots: what a DeleteMessage entry deletes, live or replayed.
/// Those whose places stay, as [`clear_deleted`] has it, are in no channel any
/// more: nobody replies to them, and a copy knows that a moderator deleted them.
/// An entry that names no message deletes nothing: messages in no thread have
/// thread 0, and what is in no channel, channel 0.
pub(crate) async fn delete_message(
    conn: &mut sqlx::PgConnection,
    space: i64,
    channel: u64,
    message_id: &[u8],
) -> Result<(), sqlx::Error> {
    let channel = i64::try_from(channel).unwrap_or(0);
    let Some(id) = moose_log::community::message_number(message_id).filter(|_| channel > 0) else {
        return Ok(());
    };
    crate::aside::delete_thread(&mut *conn, space, channel, id).await?;
    // Locking the root first makes a reply being stored under it (which
    // holds it FOR SHARE) commit before the DELETE, whose statement then
    // sees it; a reply after that finds no root.
    sqlx::query("SELECT 1 FROM messages WHERE space = $1 AND channel = $2 AND id = $3 FOR UPDATE")
        .bind(space)
        .bind(channel)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    // A version goes with the files added to it later. Read after it is
    // locked, which one being added waits for.
    let additions = crate::media::sets::additions(&mut *conn, space, channel, id).await?;
    sqlx::query(concat!(
        "WITH stays AS MATERIALIZED (
             SELECT id FROM messages m
             WHERE space = $1 AND channel = $2 AND (id = $3 OR thread = $3 OR id = ANY($4))
               AND (id = (SELECT max(id) FROM messages WHERE space = $1) OR ",
        may_be_aside!(),
        ")),
         kept AS (
             UPDATE messages SET deleted_hash = coalesce(deleted_hash, sha256(envelope)), envelope = '',
                    channel = 0
             WHERE space = $1 AND id IN (SELECT id FROM stays)
             RETURNING id, send_id, delete_tag, server_time),
         files AS (
             UPDATE blobs SET message = NULL WHERE space = $1 AND message IN (SELECT id FROM kept)),
         reported AS (
             DELETE FROM reports WHERE space = $1 AND message IN (SELECT id FROM kept)),
         gone AS (
             DELETE FROM messages
             WHERE space = $1 AND channel = $2 AND (id = $3 OR thread = $3 OR id = ANY($4))
               AND id NOT IN (SELECT id FROM stays)
             RETURNING id, send_id, delete_tag, server_time)
         INSERT INTO deleted_sends (space, mark, message, server_time)
         SELECT $1, sha256(int8send($2) || send_id || coalesce(delete_tag, '')), id, server_time
         FROM (SELECT * FROM gone UNION ALL SELECT * FROM kept) WHERE send_id IS NOT NULL
         ON CONFLICT DO NOTHING"
    ))
    .bind(space)
    .bind(channel)
    .bind(id)
    .bind(&additions)
    .execute(conn)
    .await?;
    Ok(())
}

/// Deletes what the deletion message `deletions` names of `channel` in
/// `space`, as a sender does: each message its secret shows to be the
/// sender's, or, stored without a tag, one sent by a device of `own` (the
/// asker's, signed in). Only that message goes: the replies in a thread it
/// roots are others'. A message the server knows the sending device of is
/// deleted by that device's member alone, secret or not. Refused, in words
/// for them, when one isn't shown to be the sender's. One a failover lost
/// ([`crate::takeovers::lost`]) goes where it was sent again or a copy set it
/// aside, which its tag shows, and doesn't come if it is sent again yet.
pub(crate) async fn delete_own(
    conn: &mut sqlx::PgConnection,
    space: i64,
    channel: i64,
    deletions: &[pb::Deletion],
    own: Own<'_>,
) -> Result<Gone, Failure> {
    let mut gone = Gone::default();
    let (named, mut lost) = (deletions.len(), 0);
    let db = |e: sqlx::Error| Failure::from(ServerError::from(e));
    // In one order, so two at once wait for each other rather than lock up.
    // No message is 0, which `clear_deleted` takes for all of them: another
    // server may pass it on.
    let mut deletions: Vec<&pb::Deletion> = deletions.iter().filter(|d| d.id != 0).collect();
    deletions.sort_by_key(|d| d.id);
    let deletions: Vec<(&pb::Deletion, [u8; 32])> = (deletions.into_iter())
        .map(|d| (d, moose_log::deletion::tag(&d.secret)))
        .collect();
    let ids: Vec<i64> = deletions.iter().map(|(d, _)| i(d.id)).collect();
    let not_here = crate::takeovers::lost(&mut *conn, space, &ids).await?;
    let (ids, tags): (Vec<i64>, Vec<Vec<u8>>) = (deletions.iter())
        .filter(|(d, _)| not_here.contains(&i(d.id)))
        .map(|(d, tag)| (i(d.id), tag.to_vec()))
        .unzip();
    // Where each was sent again, by its number. A tag is its sender's to
    // choose, so one on very many messages is looked for no further.
    let again: HashMap<i64, i64> = match ids.is_empty() {
        true => HashMap::new(),
        false => sqlx::query_as(
            "SELECT n.id, min(m.id)
             FROM (SELECT id, tag, coalesce((SELECT min(first) FROM takeovers
                       WHERE space = $1 AND copied < l.id AND first > l.id), 0) AS since
                   FROM unnest($3::bigint[], $4::bytea[]) AS l (id, tag)) n
             CROSS JOIN LATERAL (
                 SELECT id, space, channel, control OR pins OR deletes IS NOT NULL AS other
                 FROM messages WHERE delete_tag = n.tag LIMIT 1000) m
             WHERE m.space = $1 AND m.channel = $2 AND m.id >= n.since AND NOT m.other
             GROUP BY n.id",
        )
        .bind(space)
        .bind(channel)
        .bind(&ids)
        .bind(&tags)
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?
        .into_iter()
        .collect(),
    };
    // Those nobody sent again don't come if they are yet.
    let (gone_ids, gone_tags): (Vec<i64>, Vec<Vec<u8>>) = (ids.into_iter().zip(tags))
        .filter(|(id, _)| !again.contains_key(id))
        .unzip();
    let aside = match own {
        Own::Copy => deletions.iter().map(|(_, tag)| tag.to_vec()).collect(),
        _ => gone_tags.clone(),
    };
    crate::aside::delete_own(&mut *conn, space, &aside)
        .await
        .map_err(db)?;
    if !gone_ids.is_empty() {
        sqlx::query(concat!(
            "INSERT INTO deleted_sends (space, mark, message, server_time)
             SELECT $1, ",
            crate::aside::lost_mark!("$2::bigint", "n.tag"),
            ", n.id, $5 FROM unnest($3::bigint[], $4::bytea[]) AS n (id, tag)
             ON CONFLICT DO NOTHING"
        ))
        .bind(space)
        .bind(channel)
        .bind(&gone_ids)
        .bind(&gone_tags)
        .bind(i(crate::gateway::now_seconds()))
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    }
    for (d, tag) in deletions {
        let mut id = i(d.id);
        if not_here.contains(&id) {
            gone.ids.push(d.id);
            let Some(again) = again.get(&id) else {
                lost += 1;
                continue;
            };
            id = *again;
        }
        // Locked first, as in `delete_message`: a reply being stored under
        // it is then seen below.
        type Found = (Vec<u8>, Option<Vec<u8>>, bool, i64, Option<i64>);
        let found: Option<Found> = sqlx::query_as(
            "SELECT sender_device, delete_tag, deleted_hash IS NOT NULL, server_time, expires_at
             FROM messages
             WHERE space = $1 AND channel = $2 AND id = $3 AND NOT control AND NOT pins AND deletes IS NULL
             FOR UPDATE",
        )
        .bind(space)
        .bind(channel)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(ServerError::from)?;
        let times = found.as_ref().map(|(.., stored, goes)| (*stored, *goes));
        match found {
            None | Some((_, _, true, ..)) => {}
            Some((device, Some(stored), ..)) => {
                let shown = stored == tag;
                match own {
                    Own::Copy if !shown => continue,
                    _ if !shown => return Err(not_yours().into()),
                    Own::Sealed if !device.is_empty() => {
                        return Err(crate::sealed::signed_in_only().into());
                    }
                    Own::Devices { listed, .. }
                        if !device.is_empty() && !listed.contains(&device) =>
                    {
                        return Err(not_yours().into());
                    }
                    _ => {}
                }
            }
            Some((device, None, ..)) => match own {
                Own::Devices { this, .. } if device == this => {}
                // Sent sealed by an app that gave no tag: nobody can show
                // it to be theirs.
                _ if device.is_empty() => continue,
                Own::Copy => continue,
                Own::Sealed => return Err(crate::sealed::signed_in_only().into()),
                Own::Devices { .. } => return Err(not_yours().into()),
            },
        }
        gone.ids.push(u(id));
        // A version goes with the files added to it later, which only its
        // sender could add. Looked for before its row goes.
        let additions = crate::media::sets::additions(&mut *conn, space, channel, id)
            .await
            .map_err(ServerError::from)?;
        gone.now += sqlx::query(
            "UPDATE messages SET deleted_hash = sha256(envelope)
             WHERE space = $1 AND channel = $2 AND id = $3 AND deleted_hash IS NULL AND deletes IS NULL",
        )
        .bind(space)
        .bind(channel)
        .bind(id)
        .execute(&mut *conn)
        .await
        .map_err(ServerError::from)?
        .rows_affected();
        mark_deleted(&mut *conn, space, &[id])
            .await
            .map_err(ServerError::from)?;
        let files: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT id FROM blobs
             WHERE space = $1 AND message = $2 AND uploader = '' AND token_expires <> 0
               AND space IN (SELECT id FROM spaces WHERE kind <> 0)",
        )
        .bind(space)
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(ServerError::from)?;
        clear_deleted(&mut *conn, space, id)
            .await
            .map_err(ServerError::from)?;
        if !additions.is_empty() {
            sqlx::query(
                "UPDATE messages SET deleted_hash = sha256(envelope)
                 WHERE space = $1 AND id = ANY($2) AND deleted_hash IS NULL",
            )
            .bind(space)
            .bind(&additions)
            .execute(&mut *conn)
            .await
            .map_err(ServerError::from)?;
            mark_deleted(&mut *conn, space, &additions)
                .await
                .map_err(ServerError::from)?;
            for addition in additions {
                clear_deleted(&mut *conn, space, addition)
                    .await
                    .map_err(ServerError::from)?;
            }
        }
        // All but those an open report keeps.
        if let Some((stored_at, expires_at)) = times.filter(|_| !files.is_empty()) {
            let gone_with_it: i64 = sqlx::query_scalar(
                "SELECT coalesce(sum(size), 0)::bigint FROM blobs
                 WHERE id = ANY($1) AND message IS NULL",
            )
            .bind(&files)
            .fetch_one(&mut *conn)
            .await
            .map_err(ServerError::from)?;
            gone.files.push(crate::shares::Freed {
                bytes: gone_with_it as u64,
                stored_at: u(stored_at),
                expires_at,
            });
        }
    }
    gone.lost = lost > 0 && lost == named;
    Ok(gone)
}

/// Notes the send ids of messages `ids` of `space`, where they were deleted,
/// so that one its sender's app sends again isn't stored again.
pub(crate) async fn mark_deleted(
    conn: &mut sqlx::PgConnection,
    space: i64,
    ids: &[i64],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO deleted_sends (space, mark, message, server_time)
         SELECT space, sha256(int8send(abs(channel)) || send_id || coalesce(delete_tag, '')), abs(id), server_time
         FROM messages
         WHERE space = $1 AND id = ANY($2) AND deleted_hash IS NOT NULL AND send_id IS NOT NULL
         ON CONFLICT DO NOTHING",
    )
    .bind(space)
    .bind(ids)
    .execute(conn)
    .await?;
    Ok(())
}

/// Deletes claims of keyring requests that no longer stand; how long the
/// oldest of the others still does, if there are any.
pub async fn expire_claims(pool: &PgPool) -> Result<Option<Duration>, ServerError> {
    sqlx::query("DELETE FROM keyring_answers WHERE claimed_at < now() - make_interval(mins => $1)")
        .bind(KEYRING_CLAIM_MINUTES)
        .execute(pool)
        .await?;
    let left: Option<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM min(claimed_at) + make_interval(mins => $1) - now())::float8
         FROM keyring_answers",
    )
    .bind(KEYRING_CLAIM_MINUTES)
    .fetch_one(pool)
    .await?;
    Ok(left.map(|s| Duration::try_from_secs_f64(s).unwrap_or_default()))
}

/// Deletes claims within seconds of their end, until the server stops:
/// those of before its start too. While there are none it looks once an
/// hour, for those a process that is gone since took.
pub(crate) async fn forget_claims(app: Arc<crate::App>) {
    // Twice, as the first time a long read may still hold on to old rows.
    let mut clearings = 2;
    loop {
        let wait = match expire_claims(&app.pool).await {
            Ok(Some(left)) => left,
            Ok(None) => {
                if clearings > 0 {
                    clearings -= 1;
                    if let Err(e) = clear_old_claims(&app.pool).await {
                        tracing::warn!(error = %e, "clearing who answered requests for keys from the table's file failed; the next start tries again");
                    }
                }
                let hour = Duration::from_secs(3600);
                let _ = tokio::time::timeout(hour, app.delivery.claimed.notified()).await;
                continue;
            }
            Err(e) => {
                tracing::warn!(error = %e, "forgetting who answered requests for keys failed; retrying in a minute");
                Duration::from_secs(60)
            }
        };
        // Those that end about together go together. None takes longer than a
        // whole claim, also where the database's clock was set back.
        let whole = Duration::from_secs(KEYRING_CLAIM_MINUTES as u64 * 60);
        tokio::time::sleep(wait.clamp(CLAIMS_FORGOTTEN_EVERY, whole)).await;
    }
}

/// Clears what deleted claims leave behind. Versions before 0.15 wrote the
/// device itself, which stays in the table's file until its rows are cleared
/// from it, and as a sample in PostgreSQL's statistics, which an empty table
/// never replaces. From then on no query and no backup shows it; its bytes in
/// the statistics' own file go once PostgreSQL uses that room again.
pub async fn clear_old_claims(pool: &PgPool) -> Result<(), ServerError> {
    sqlx::raw_sql("VACUUM keyring_answers")
        .execute(pool)
        .await?;
    sqlx::query(
        "SELECT pg_clear_attribute_stats(current_schema()::text, 'keyring_answers', 'device_key', false)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// What the row of `m` holds as its send id, which a unique index keeps to
/// one row for each sender device; none if `m` has no send id. Sealed
/// senders all share the empty device and every reader knows the send id, so
/// theirs is hashed with the deletion tag, which only the sender can make:
/// nobody's message is taken for a try of another's. 0.6 and older stored
/// the send id as it was, so a sealed row that holds one is from there.
fn stored_send_id(sender_device: &[u8], m: &pb::SendMessage) -> Option<Vec<u8>> {
    if m.send_id.is_empty() {
        None
    } else if sender_device.is_empty() {
        Some(sealed_send_id(&m.send_id, &m.delete_tag))
    } else {
        Some(m.send_id.clone())
    }
}

/// What `m`, a community's control message from `sender_device`, is stored
/// with as its send id ([`control_send_id`]); none for any other message.
fn control_id(
    community: &CommunityService,
    sender_device: &[u8],
    m: &pb::SendMessage,
) -> Option<Vec<u8>> {
    let named = m.control && !community.is_conversation() && !sender_device.is_empty();
    (named && !m.send_id.is_empty()).then(|| control_send_id(&m.send_id, sender_device))
}

/// What a row with no sender device holds as its send id
/// ([`stored_send_id`]).
pub(crate) fn sealed_send_id(send_id: &[u8], delete_tag: &[u8]) -> Vec<u8> {
    let mut hash = Sha256::new_with_prefix(b"moose.v1 sealed-send-id");
    hash.update(send_id);
    hash.update(delete_tag);
    hash.finalize()[..16].to_vec()
}

/// What the row of a community's control message holds as its send id, as it
/// is stored without the device that sent it: a hash with that device, so
/// that no other's message is taken for a try of it. Nothing else of the row
/// tells the send id, 128 random bits, so the hash can't be tried for each
/// member's devices.
pub(crate) fn control_send_id(send_id: &[u8], device: &[u8]) -> Vec<u8> {
    let mut hash = Sha256::new_with_prefix(b"moose.v1 control-send-id");
    hash.update(send_id);
    hash.update(device);
    hash.finalize()[..16].to_vec()
}

/// Whether a message of a conversation keeps its sending device where it is
/// stored. The sender is judged and charged by it as the message arrives;
/// after that only slow mode (`slow`: on in its channel) still asks who
/// sent it, and a deletion of a text with no `delete_tag`, which nothing
/// else shows to be its sender's. `showing`: a text, not a control message,
/// a pin list or a deletion, which nobody deletes by a tag.
pub(crate) fn keeps_sender(slow: bool, showing: bool, delete_tag: &[u8]) -> bool {
    slow || (showing && delete_tag.len() != 32)
}

/// The acceptance of a message stored with `m`'s send id and deletion tag in
/// its channel and deleted since, naming it as deleted. The tag, which only
/// the sender can make, keeps another reader, who knows the send id, from
/// having the sender's text taken for one they stored and deleted. The first
/// try may have come sealed and this one signed in, so both forms of the
/// send id are looked for.
async fn deleted_before(
    conn: &mut sqlx::PgConnection,
    space: i64,
    m: &pb::SendMessage,
) -> Result<Option<pb::MessageAccepted>, ServerError> {
    let Some(sealed) = stored_send_id(&[], m) else {
        return Ok(None);
    };
    let found: Option<(i64, i64)> = sqlx::query_as(concat!(
        "SELECT message, server_time FROM deleted_sends
         WHERE space = $1
           AND mark IN (sha256(int8send($2) || $3 || $4), sha256(int8send($2) || $5 || $4), ",
        crate::aside::lost_mark!("$2", "nullif($4, '')"),
        ")
         LIMIT 1"
    ))
    .bind(space)
    .bind(i(m.channel))
    .bind(m.send_id.as_slice())
    .bind(m.delete_tag.as_slice())
    .bind(sealed)
    .fetch_optional(conn)
    .await?;
    Ok(found.map(|(id, server_time)| pb::MessageAccepted {
        id: u(id),
        server_time: u(server_time),
        deleted: vec![u(id)],
    }))
}

/// Whether messages disappear in `community`, where an app that doesn't know
/// of it would write one that stays among them: while there is a timer, and
/// once it is off for as long as one sent under it can be and one that
/// disappears is here. Asked of the log first: what others say of their own
/// messages keeps nobody from writing, and costs no other place a question.
async fn disappear_here(
    tx: &mut sqlx::PgConnection,
    community: &CommunityService,
    now: u64,
) -> Result<bool, ServerError> {
    let (timed, may_be) = community
        .inspect(|c| (c.message_timer != 0, c.has_timed_messages(now)))
        .await
        .unwrap_or_default();
    if timed || !may_be {
        return Ok(timed);
    }
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages
         WHERE space = $1 AND expires_at IS NOT NULL AND deleted_hash IS NULL)",
    )
    .bind(sp(community))
    .fetch_one(tx)
    .await?)
}

/// What [`delete_own`] left.
#[derive(Debug, Default)]
pub(crate) struct Gone {
    /// The messages named that are no longer stored, gone before or now.
    pub ids: Vec<u64>,
    /// How many this very deletion took away.
    pub now: u64,
    /// Whether a failover lost all of them: nothing is here to take away, but
    /// copies may hold some, so the deletion is kept for them.
    pub lost: bool,
    /// The files of the asker's own that went with them, where the file no
    /// longer named them.
    pub files: Vec<crate::shares::Freed>,
}

/// Whose messages a deletion may name beside those its secrets show.
#[derive(Clone, Copy)]
pub(crate) enum Own<'a> {
    /// Signed in: messages these devices sent, where a tag shows them to
    /// be the sender's; one sent with no tag only from `this`, the device
    /// signed in. Any member can list another's device in their own
    /// document, so a listing proves nothing a tag doesn't.
    Devices {
        listed: &'a [Vec<u8>],
        this: &'a [u8],
    },
    /// Sent sealed, by nobody the server knows.
    Sealed,
    /// Read from the hub a copy is made of, whose word deletes nothing:
    /// what its secrets don't show stays.
    Copy,
}

/// A sealed deletion found nothing to take back.
fn nothing_deleted() -> ApiError {
    ApiError::new(
        ErrorCode::AlreadyDone,
        "The server holds nothing there that it can tell is yours.",
    )
}

fn not_yours() -> ApiError {
    ApiError::new(
        ErrorCode::NotPermitted,
        "The server couldn't tell that it is yours.",
    )
}

/// Removes what is left of the messages their senders deleted in `space`,
/// or whose time is over: message `id`, or every one for 0. The envelope and
/// files go, except while a report of the message is open, whose evidence
/// they are; the row goes too, unless it roots a thread with replies, or is
/// the space's newest: wherever the space moves, ids go on from there, and
/// none is given twice. Closed reports of such a message go first: they
/// would list it with nothing left to show. A reply being stored holds its
/// root, so they are held first: what is deleted next sees that reply. For
/// long after a failover the place of one sent since stays too
/// (`may_be_aside`).
pub(crate) async fn clear_deleted(
    conn: &mut sqlx::PgConnection,
    space: i64,
    id: i64,
) -> Result<(), sqlx::Error> {
    use sqlx::Connection as _;
    let mut tx = conn.begin().await?;
    // `OFFSET 0` has the replies of each looked up by their index, whatever
    // the planner takes the table to hold: just after a restore it would
    // compare every message with every reply.
    for sql in [
        "SELECT count(*) FROM (
             SELECT FROM messages WHERE space = $1 AND ($2 = 0 OR id = $2) AND deleted_hash IS NOT NULL
             ORDER BY id FOR UPDATE) AS held",
        "DELETE FROM reports r USING messages m
         WHERE r.space = $1 AND m.space = r.space AND m.id = r.message AND ($2 = 0 OR m.id = $2)
           AND m.deleted_hash IS NOT NULL AND r.closed_at IS NOT NULL",
        "DELETE FROM messages m
         WHERE m.space = $1 AND ($2 = 0 OR m.id = $2) AND m.deleted_hash IS NOT NULL
           AND NOT HELD
           AND m.id <> (SELECT max(id) FROM messages WHERE space = $1)
           AND NOT ASIDE
           AND NOT EXISTS (SELECT 1 FROM messages t
                           WHERE t.space = m.space AND t.channel IN (m.channel, -m.channel)
                           AND t.thread = abs(m.id) AND t.thread <> 0
                           AND t.deletes IS NULL AND t.deleted_hash IS NULL
                           OFFSET 0)",
        "WITH cleared AS (
             UPDATE messages m SET envelope = ''
             WHERE m.space = $1 AND ($2 = 0 OR m.id = $2) AND m.deleted_hash IS NOT NULL AND m.envelope <> ''
               AND NOT HELD
             RETURNING m.id)
         UPDATE blobs SET message = NULL WHERE space = $1 AND message IN (SELECT id FROM cleared)",
    ] {
        let sql = sql.replace("HELD", crate::reports::HELD);
        let sql = sql.replace("ASIDE", may_be_aside!());
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(space)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Marks the newest message of `space` deleted where `goes`, with `by`, says
/// that it goes: its place stays, as [`clear_deleted`] leaves it. None of
/// the channels `spared` goes.
async fn keep_newest<'a, T>(
    conn: &mut sqlx::PgConnection,
    space: i64,
    goes: &str,
    by: T,
    spared: &[i64],
) -> Result<(), sqlx::Error>
where
    T: sqlx::Encode<'a, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + 'a,
{
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE messages m SET deleted_hash = sha256(m.envelope)
         WHERE m.space = $1 AND m.id = (SELECT max(id) FROM messages WHERE space = $1)
           AND m.deleted_hash IS NULL AND abs(m.channel) <> ALL($3) AND {goes}"
    )))
    .bind(space)
    .bind(by)
    .bind(spared)
    .execute(conn)
    .await?;
    Ok(())
}

/// Messages looked through for one page of [`Delivery::last_answered`].
const LOOKED_THROUGH: i64 = 2_000;

/// A page size asked for: 0 asks for the most, 100.
fn page_limit(asked: u32) -> u32 {
    if asked == 0 {
        MAX_PAGE
    } else {
        asked.min(MAX_PAGE)
    }
}

/// The space a service keeps, as stored.
fn sp(community: &CommunityService) -> i64 {
    i(community.space())
}

fn i(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

/// A stored commit's welcome and the tree beside it.
type WelcomeRow = (Option<Vec<u8>>, Option<Vec<u8>>);

/// The group of text channels a request names: `group` when set (it must
/// stand now), else `channel`'s group; None when there is none.
fn named_group(community: &CommunityService, channel: u64, group: u64) -> Option<u64> {
    match group {
        0 => community.group_of(channel),
        g => community.group(g).map(|_| g),
    }
}

/// A channel's current segment: (channel_start, group, group_start).
async fn current_segment(
    tx: &mut sqlx::PgConnection,
    space: i64,
    channel: u64,
) -> Result<Option<(u64, u64, u64)>, ServerError> {
    let row: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT channel_start, group_name, group_start FROM group_segments
         WHERE space = $1 AND channel = $2 ORDER BY channel_start DESC LIMIT 1",
    )
    .bind(space)
    .bind(i(channel))
    .fetch_optional(&mut *tx)
    .await?;
    Ok(row.map(|(c, g, s)| (u(c), u(g), u(s))))
}

/// How far a group's epoch is put past the one its devices hold where its
/// channels went on in other groups while groups were formed the other way,
/// or were counted differently, so that they see it was lost and start it
/// again: as far as a restored server's.
pub(crate) const EPOCHS_APART: u64 = 1 << 20;

/// Where `group` stands: its epoch, the head it was committed under and the
/// epoch it started at. With one group per channel, a device counts a
/// channel's epochs as its group's. A channel that shared a group before
/// went on counting from there, so its own group goes on past the last of
/// those epochs: it stands there, committed under no head, until a device
/// starts it. So does a group whose channels the other way of forming groups
/// took on: a device away all that time holds it still, and would wait for
/// one that wasn't.
async fn group_state(
    community: &CommunityService,
    conn: &mut sqlx::PgConnection,
    group: u64,
    lock: &'static str,
) -> Result<Option<(u64, u64, u64)>, ServerError> {
    let row = |group: u64, lock: &'static str| {
        sqlx::query_as::<_, (i64, i64, i64)>(sqlx::AssertSqlSafe(format!(
            "SELECT epoch, head_sequence, start_epoch FROM groups
             WHERE space = $1 AND channel = $2 {lock}"
        )))
        .bind(sp(community))
        .bind(i(group))
    };
    let held = row(group, lock).fetch_optional(&mut *conn).await?;
    let held = held.map(|(e, h, s)| (u(e), u(h), u(s)));
    if community.shares_groups() {
        if let Some((epoch, head, start)) = held
            && left_behind(community, conn, group, head, start).await?
        {
            return Ok(Some((epoch + EPOCHS_APART, 0, start)));
        }
        return begun_since(community, conn, held).await;
    }
    let Some((channel_start, of, group_start)) =
        current_segment(conn, sp(community), group).await?
    else {
        return begun_since(community, conn, held).await;
    };
    let (epoch, _, start) = held.unwrap_or_default();
    let apart = held.map_or(0, |(epoch, ..)| epoch + EPOCHS_APART);
    let last = if of != group {
        // Where the shared group was when it was left: another channel's
        // own group may have started under its name since.
        let shared = row(of, "").fetch_optional(&mut *conn).await?;
        let (at, _, since) = shared.unwrap_or_default();
        let at = if u(since) >= group_start { since } else { at };
        channel_start + u(at).saturating_sub(group_start)
    } else if group_start < start {
        // Replaced without the channel, which had just left it: its last
        // epoch there was the one the replacing group started at.
        channel_start + (start - group_start)
    } else if channel_start != group_start {
        channel_start + epoch.saturating_sub(group_start)
    } else {
        return Ok(held);
    };
    Ok(Some((last.max(apart), 0, start)))
}

/// The state of a group: the one `held`, or where one begins that has none.
/// After a backup was put back it may be one that began since the backup: it
/// begins again past the steps it had then, which devices still hold.
async fn begun_since(
    community: &CommunityService,
    conn: &mut sqlx::PgConnection,
    held: Option<(u64, u64, u64)>,
) -> Result<Option<(u64, u64, u64)>, ServerError> {
    if held.is_some() {
        return Ok(held);
    }
    let further = crate::db::steps_lost(conn, sp(community)).await?;
    Ok(further.map(|further| (further, 0, 0)))
}

/// Whether a channel that `group`, committed at `head`, must have carried by
/// then goes on elsewhere: in another group, or in this one before it was
/// replaced at `start`. While groups are shared every commit carries all of
/// them ([`Delivery::record_segments`]), so only groups formed the other way
/// since leave one behind.
async fn left_behind(
    community: &CommunityService,
    conn: &mut sqlx::PgConnection,
    group: u64,
    head: u64,
    start: u64,
) -> Result<bool, ServerError> {
    let carried: Vec<i64> = community
        .channels_placed_by(group, head)
        .into_iter()
        .map(i)
        .collect();
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM unnest($2::bigint[]) AS c (channel)
             CROSS JOIN LATERAL (
                 SELECT group_name, group_start FROM group_segments
                 WHERE space = $1 AND channel = c.channel
                 ORDER BY channel_start DESC LIMIT 1) AS s
             WHERE s.group_name <> $3 OR s.group_start < $4)",
    )
    .bind(sp(community))
    .bind(carried)
    .bind(i(group))
    .bind(i(start))
    .fetch_one(&mut *conn)
    .await?)
}

/// How much one device may tell another about its keys in a call, and all of a
/// member's devices one other and all others: at once, and then each second. An
/// honest app needs less (docs/design/0014-call-keys.md, "Limits").
const CALL_KEYS_OF_ONE: (f64, f64) = (20.0, 2.0);
const CALL_KEYS_TO_ONE: (f64, f64) = (80.0, 4.0);
const CALL_KEYS_TO_ALL: (f64, f64) = (2_000.0, 200.0);

impl Delivery {
    pub fn new(
        pool: PgPool,
        events: Arc<Events>,
        shares: Arc<crate::shares::Shares>,
        clock: crate::expiry::Clock,
    ) -> Self {
        Self {
            pool,
            events,
            shares,
            storing: Semaphore::new(STORED_AT_ONCE),
            stored_bytes: Limiter::new(STORE_BUDGET_BYTES / 3600.0, STORE_BUDGET_BYTES),
            fair_use: fair_use::FairUse::new(),
            call_keys_of: Limiter::new(CALL_KEYS_OF_ONE.1, CALL_KEYS_OF_ONE.0),
            call_keys_to: Limiter::new(CALL_KEYS_TO_ONE.1, CALL_KEYS_TO_ONE.0),
            call_keys: Limiter::new(CALL_KEYS_TO_ALL.1, CALL_KEYS_TO_ALL.0),
            one_time_by_claimer: Limiter::new(
                ONE_TIME_CLAIMS_PER_CLAIMER / 3600.0,
                ONE_TIME_CLAIMS_PER_CLAIMER,
            ),
            one_time_by_device: Limiter::new(
                ONE_TIME_CLAIMS_PER_DEVICE / 3600.0,
                ONE_TIME_CLAIMS_PER_DEVICE,
            ),
            claims_of_many: Limiter::new(CLAIMS_A_SECOND, CLAIMS_AT_ONCE),
            usable_again: Limiter::new(USABLE_AGAIN / 3600.0, USABLE_AGAIN),
            add_anew_asks: Limiter::new(ADD_ANEW_ASKS / 3600.0, ADD_ANEW_ASKS),
            add_anew_asks_by_member: Limiter::new(
                ADD_ANEW_ASKS_PER_MEMBER / 3600.0,
                ADD_ANEW_ASKS_PER_MEMBER,
            ),
            bot_sends: crate::webhooks::bot_send_limits(),
            timed_out_bytes: Limiter::new(TIMED_OUT_BYTES / 3600.0, TIMED_OUT_BYTES),
            timed_out_refused: Episodes::default(),
            deleted: Arc::default(),
            claimed: tokio::sync::Notify::new(),
            clock,
            posts_kept_back: Default::default(),
        }
    }

    /// Held while a commit or message of `community` is stored and its event
    /// sent. The space's own turn comes first, so those waiting for a busy
    /// space take no place from the others.
    async fn turn<'a>(
        &'a self,
        community: &'a CommunityService,
    ) -> (MutexGuard<'a, ()>, SemaphorePermit<'a>) {
        let order = community.order.lock().await;
        let place = self.storing.acquire().await.expect("never closed");
        (order, place)
    }

    /// Stores this device's key packages ([`store_key_packages`]).
    pub async fn publish_key_packages(
        &self,
        community: &CommunityService,
        session: &Session,
        packages: &[Vec<u8>],
        last_resort: &[u8],
    ) -> Result<(), Failure> {
        let _gate = community.write_gate().await?;
        if !community.is_member(&session.identity).await {
            return Err(ApiError::not_a_member().into());
        }
        check_key_packages(packages, last_resort)?;
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let had: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT package FROM key_packages WHERE space = $2 AND device_key = $1 AND last_resort",
        )
        .bind(session.device.as_bytes().as_slice())
        .bind(sp(community))
        .fetch_optional(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        store_key_packages(
            &mut tx,
            community.space(),
            &session.device,
            packages,
            last_resort,
        )
        .await
        .map_err(ServerError::from)?;
        // News is only a last-resort package where the device had none, as
        // claims never remove it, or where nobody could add it by that one,
        // which ran out while it was away: announcing every publish, or one
        // after its other packages were claimed, would let any member make
        // every reader ask again at will.
        let news = !last_resort.is_empty()
            && had.is_none_or(|had| {
                use moose_mls_wire::encryption::key_package_adds;
                let key = (community.space(), session.device);
                !key_package_adds(&had)
                    && key_package_adds(last_resort)
                    && self
                        .usable_again
                        .take(&key, std::time::Instant::now())
                        .is_ok()
            });
        if !news {
            tx.commit().await.map_err(ServerError::from)?;
            return Ok(());
        }
        let (service, device) = (community.handle(), session.device);
        let tell = async move {
            if let Some(service) = service {
                service.announce_device(&device).await;
            }
        };
        told::commit_and_tell(&self.pool, tx, tell)
            .await
            .map_err(ServerError::from)?;
        Ok(())
    }

    /// Takes the oldest key package of a member's device, removing it, or
    /// else its last-resort package, which is kept: claiming every package never stops a
    /// device from being added. Past the claimer's or the device's share
    /// of one-time packages, the last-resort package.
    pub async fn claim_key_package(
        &self,
        community: &CommunityService,
        session: &Session,
        device: &PublicKey,
    ) -> Result<pb::KeyPackage, Failure> {
        if !community.is_member(&session.identity).await {
            return Err(ApiError::not_a_member().into());
        }
        if !community.is_member_device(device).await {
            return Err(not_found("key package for that device").into());
        }
        let key = device.as_bytes().as_slice();
        let by_claimer = (session.identity, *device);
        let now = std::time::Instant::now();
        // Both shares are spent before looking, so claims made together
        // can't all pass one check; they come back unless a one-time
        // package is handed out.
        let shares = self
            .one_time_by_claimer
            .charge(&by_claimer, now)
            .ok()
            .and_then(|claimer| {
                let device = self.one_time_by_device.charge(device, now).ok()?;
                Some((claimer, device))
            });
        // Handing a package out and keeping its reference land together,
        // so no package is spent unrecorded.
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let mut package: Option<Vec<u8>> = None;
        let mut one_time = false;
        if shares.is_some() {
            package = sqlx::query_scalar(
                "DELETE FROM key_packages WHERE id =
                   (SELECT id FROM key_packages WHERE space = $2 AND device_key = $1 AND NOT last_resort
                    ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED)
                 RETURNING package",
            )
            .bind(key)
            .bind(sp(community))
            .fetch_optional(&mut *tx)
            .await
            .map_err(ServerError::from)?;
            one_time = package.is_some();
        }
        if package.is_none() {
            package = sqlx::query_scalar(
                "SELECT package FROM key_packages WHERE space = $2 AND device_key = $1 AND last_resort",
            )
            .bind(key)
            .bind(sp(community))
            .fetch_optional(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        }
        let package =
            package.ok_or_else(|| Failure::from(not_found("key package for that device")))?;
        // One that begins only now is refused by those whose clocks are
        // behind. It stays here until then.
        if moose_mls_wire::encryption::addable_from(&package).is_some() {
            return Err(not_found("key package for that device").into());
        }
        // Kept so this device is later given only its own welcome entries.
        // A package that names no reference (bytes no member could add)
        // keeps none, and the device finds no welcome for it. Only the day
        // is noted, which is all that forgetting it goes by.
        if let Some(reference) = moose_mls_wire::encryption::key_package_ref(&package) {
            sqlx::query(
                "INSERT INTO claimed_key_packages (space, device_key, reference, claimed_at)
                 VALUES ($1, $2, $3, date_trunc('day', now(), 'UTC'))
                 ON CONFLICT (space, device_key, reference) DO UPDATE
                 SET claimed_at = EXCLUDED.claimed_at",
            )
            .bind(sp(community))
            .bind(key)
            .bind(reference)
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        }
        tx.commit().await.map_err(ServerError::from)?;
        if let (true, Some((claimer, device))) = (one_time, shares) {
            claimer.keep();
            device.keep();
        }
        Ok(pb::KeyPackage { package })
    }

    /// [`Delivery::claim_key_package`] for many devices at once, for a
    /// channel's group: an empty package where a device has none to give.
    pub async fn claim_key_packages(
        &self,
        community: &CommunityService,
        session: &Session,
        devices: &[Vec<u8>],
    ) -> Result<pb::KeyPackages, Failure> {
        let read = |d: &Vec<u8>| PublicKey::from_bytes(d).ok();
        let keys: Option<Vec<PublicKey>> = devices.iter().map(read).collect();
        let Some(keys) = keys.filter(|k| (1..=CLAIMS_IN_ONE).contains(&k.len())) else {
            return Err(ApiError::malformed().into());
        };
        if !community.is_member(&session.identity).await {
            return Err(ApiError::not_a_member().into());
        }
        let now = std::time::Instant::now();
        self.claims_of_many
            .take_amount(&session.identity, now, keys.len() as f64)
            .map_err(|wait| {
                ApiError::new(
                    ErrorCode::RateLimited,
                    format!("Slow down. Try again {}.", wait::after(wait)),
                )
            })?;
        // In one order for all, so that no two wait for each other.
        let asked: std::collections::BTreeSet<PublicKey> = keys.iter().copied().collect();
        let mut of_members = Vec::new();
        for device in asked {
            if community.is_member_device(&device).await {
                of_members.push(device);
            }
        }
        // As for one: spent before looking, and given back unless used.
        let mut shares: std::collections::BTreeMap<PublicKey, _> = Default::default();
        for device in &of_members {
            let by_claimer = (session.identity, *device);
            let claimer = self.one_time_by_claimer.charge(&by_claimer, now).ok();
            let share = claimer.and_then(|claimer| {
                let all = self.one_time_by_device.charge(device, now);
                Some((claimer, all.ok()?))
            });
            if let Some(share) = share {
                shares.insert(*device, share);
            }
        }
        let bytes = |d: &PublicKey| d.as_bytes().to_vec();
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let once: Vec<(Vec<u8>, i64, Vec<u8>)> = sqlx::query_as(
            "SELECT d, k.id, k.package FROM unnest($1::bytea[]) AS d,
                 LATERAL (SELECT id, package FROM key_packages
                          WHERE space = $2 AND device_key = d AND NOT last_resort
                          ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED) AS k",
        )
        .bind(shares.keys().map(bytes).collect::<Vec<_>>())
        .bind(sp(community))
        .fetch_all(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        let taken: std::collections::BTreeSet<Vec<u8>> =
            once.iter().map(|(d, ..)| d.clone()).collect();
        let others: Vec<Vec<u8>> = of_members.iter().map(bytes).collect();
        let last: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
            "SELECT device_key, package FROM key_packages
             WHERE space = $2 AND device_key = ANY($1) AND last_resort",
        )
        .bind(
            others
                .iter()
                .filter(|d| !taken.contains(*d))
                .collect::<Vec<_>>(),
        )
        .bind(sp(community))
        .fetch_all(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        // One that begins only now stays here until then, as for one.
        let good = |package: &[u8]| moose_mls_wire::encryption::addable_from(package).is_none();
        let used: Vec<i64> = (once.iter())
            .filter(|(.., package)| good(package))
            .map(|(_, id, _)| *id)
            .collect();
        sqlx::query("DELETE FROM key_packages WHERE id = ANY($1)")
            .bind(&used)
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        let given: std::collections::BTreeMap<Vec<u8>, Vec<u8>> = (once.into_iter())
            .map(|(device, _, package)| (device, package))
            .chain(last)
            .filter(|(_, package)| good(package))
            .collect();
        let named = given.iter().filter_map(|(device, package)| {
            Some((
                device,
                moose_mls_wire::encryption::key_package_ref(package)?,
            ))
        });
        let (of, references): (Vec<_>, Vec<_>) = named.unzip();
        sqlx::query(
            "INSERT INTO claimed_key_packages (space, device_key, reference, claimed_at)
             SELECT $1, d, r, date_trunc('day', now(), 'UTC')
             FROM unnest($2::bytea[], $3::bytea[]) AS n (d, r)
             ON CONFLICT (space, device_key, reference) DO UPDATE
             SET claimed_at = EXCLUDED.claimed_at",
        )
        .bind(sp(community))
        .bind(of)
        .bind(references)
        .execute(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        tx.commit().await.map_err(ServerError::from)?;
        for (device, (claimer, all)) in shares {
            let device = bytes(&device);
            if taken.contains(&device) && given.contains_key(&device) {
                claimer.keep();
                all.keep();
            }
        }
        let package = |d: &Vec<u8>| given.get(d).cloned().unwrap_or_default();
        Ok(pb::KeyPackages {
            packages: devices.iter().map(package).collect(),
        })
    }

    /// Orders a commit: accepted only at the group's current epoch, made
    /// under a log head no older than the group's and no newer than the
    /// log's, by a device that may read the channel and send there.
    pub async fn submit_commit(
        &self,
        community: &CommunityService,
        session: &Session,
        c: &pb::SubmitCommit,
        now: u64,
    ) -> Result<pb::CommitAccepted, Failure> {
        let result = self.order_commit(community, session, c, now).await;
        if result.is_err() {
            // A refused commit ends its sender's lease on the change now, so
            // the next device need not wait the lease out. It has had its
            // turn: it waits as one whose lease lapsed does (`claim_commit`).
            if let Some(group) = named_group(community, c.channel, c.group)
                && let Err(e) = sqlx::query(
                    "UPDATE commit_leases SET expires_at = least(expires_at, $4)
                     WHERE space = $1 AND group_name = $2 AND device_key = $3",
                )
                .bind(sp(community))
                .bind(i(group))
                .bind(session.device.as_bytes().as_slice())
                .bind(i(now))
                .execute(&self.pool)
                .await
            {
                tracing::warn!(error = %e, group, "ending the lease of a refused commit failed");
            }
        }
        result
    }

    /// Counts a change to `group` that its member is about to have ordered.
    /// Nobody can read one, so a member with a changed app could end the group
    /// for everybody by each. So how many of one member are ordered in a group
    /// is bounded ([`COMMITS_AT_ONCE`]); one past that is told when to come
    /// back. Kept in the database, so that every process counts alike. What
    /// was counted later than now is from before the clock was set back, and
    /// over.
    async fn pace_commit(
        &self,
        community: &CommunityService,
        session: &Session,
        group: u64,
        // Where the group that stands began, and where this change starts
        // another.
        (start, starts): (u64, Option<u64>),
        follows: bool,
        tx: &mut sqlx::PgConnection,
    ) -> Result<(), Failure> {
        // The group's row is locked, so nobody counts beside this.
        let rows: Vec<Paced> = sqlx::query_as(
            "SELECT identity, extract(epoch FROM full_at - now)::float8,
                    extract(epoch FROM following_full_at - now)::float8,
                    extract(epoch FROM now - counted_at)::float8,
                    CASE WHEN started = $4 THEN extract(epoch FROM now - started_at)::float8 END
             FROM commit_pace, clock_timestamp() AS now
             WHERE space = $1 AND group_name = $2 AND (identity = $3 OR started = $4)",
        )
        .bind(sp(community))
        .bind(i(group))
        .bind(session.identity.as_bytes().as_slice())
        .bind(i(start))
        .fetch_all(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        let removes = Permissions::KICK_MEMBERS.union(Permissions::BAN_MEMBERS);
        let me = session.identity.as_bytes().as_slice();
        let pace = |c: &moose_log::community::Community, who: &[u8]| {
            let who = PublicKey::from_bytes(who).ok();
            match who.is_some_and(|who| c.base_permissions(&who).intersects(removes)) {
                true => (COMMITS_AT_ONCE_MANAGING, COMMIT_EVERY_MANAGING),
                false => (COMMITS_AT_ONCE, COMMIT_EVERY),
            }
        };
        let paces = community
            .inspect(|c| {
                let others: Vec<_> = rows.iter().map(|r| pace(c, &r.0)).collect();
                (pace(c, me), others)
            })
            .await;
        let ((most, every), paces) = paces.unwrap_or(((COMMITS_AT_ONCE, COMMIT_EVERY), vec![]));
        let left = |left: f64, age: f64| if age < 0.0 { 0.0 } else { left.max(0.0) };
        let own = rows.iter().find(|r| r.0 == me);
        let (mine, following) = own.map_or((0.0, 0.0), |r| (left(r.1, r.3), left(r.2, r.3)));
        for ((who, full, _, age, stood), (most_of, every_of)) in rows.iter().zip(paces) {
            let stood = stood.filter(|s| *s >= 0.0);
            let stands = stood.map_or(0.0, |s| NEW_GROUP_STANDS - s);
            if who == me || stands <= 0.0 {
                continue;
            }
            // Its start itself is counted by now.
            let used = (left(*full, *age) - every_of).max(0.0) / (most_of * every_of);
            if follows || used <= mine / (most * every) {
                return Err(not_yet(stands));
            }
        }
        let all = most * every;
        // Where both are used up, the sooner of the two.
        let over = following + FOLLOWING_EVERY - FOLLOWING_AT_ONCE * FOLLOWING_EVERY;
        let (mine, following) = match follows && over <= 0.0 {
            true => (mine, following + FOLLOWING_EVERY),
            false => (mine + every, following),
        };
        if mine > all {
            let sooner = if follows { over } else { f64::MAX };
            return Err(not_yet(sooner.min(mine - all)));
        }
        sqlx::query(
            "INSERT INTO commit_pace AS p
                 (space, group_name, identity, full_at, following_full_at, counted_at, started, started_at)
             SELECT $1, $2, $3, now + make_interval(secs => $4), now + make_interval(secs => $5), now,
                    $6, CASE WHEN $6::bigint IS NOT NULL THEN now END
             FROM clock_timestamp() AS now
             ON CONFLICT (space, group_name, identity) DO UPDATE SET full_at = EXCLUDED.full_at,
                 following_full_at = EXCLUDED.following_full_at, counted_at = EXCLUDED.counted_at,
                 started = coalesce(EXCLUDED.started, p.started),
                 started_at = coalesce(EXCLUDED.started_at, p.started_at),
                 faults_full_at = CASE WHEN p.counted_at <= EXCLUDED.counted_at THEN p.faults_full_at END,
                 complaints_full_at = CASE WHEN p.counted_at <= EXCLUDED.counted_at THEN p.complaints_full_at END",
        )
        .bind(sp(community))
        .bind(i(group))
        .bind(me)
        .bind(mine)
        .bind(following)
        .bind(starts.map(i))
        .execute(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        Ok(())
    }

    /// The faults and the complaints that stand against `who` in a large
    /// group, each in seconds until none do. What was counted later than now
    /// is from before the clock was set back, and over.
    async fn standing(
        &self,
        community: &CommunityService,
        group: u64,
        who: &[u8],
        tx: &mut sqlx::PgConnection,
    ) -> Result<(f64, f64), ServerError> {
        let held: Option<(f64, f64)> = sqlx::query_as(
            "SELECT coalesce(greatest(extract(epoch FROM faults_full_at - now), 0), 0)::float8,
                    coalesce(greatest(extract(epoch FROM complaints_full_at - now), 0), 0)::float8
             FROM commit_pace, clock_timestamp() AS now
             WHERE space = $1 AND group_name = $2 AND identity = $3 AND counted_at <= now",
        )
        .bind(sp(community))
        .bind(i(group))
        .bind(who)
        .fetch_optional(tx)
        .await?;
        Ok(held.unwrap_or_default())
    }

    /// Counts so many seconds more (or less) of each.
    async fn count_against(
        &self,
        community: &CommunityService,
        group: u64,
        who: &[u8],
        (faults, complaints): (f64, f64),
        tx: &mut sqlx::PgConnection,
    ) -> Result<(), ServerError> {
        let (had_faults, had_complaints) = self.standing(community, group, who, tx).await?;
        let most = (COMPLAINTS_AT_ONCE + FAULTS_FOLLOWING) * COMPLAINT_EVERY;
        sqlx::query(
            "INSERT INTO commit_pace AS p (space, group_name, identity, full_at, following_full_at,
                 counted_at, faults_full_at, complaints_full_at)
             SELECT $1, $2, $3, now, now, now, now + make_interval(secs => $4),
                    now + make_interval(secs => $5)
             FROM clock_timestamp() AS now
             ON CONFLICT (space, group_name, identity) DO UPDATE SET counted_at = EXCLUDED.counted_at,
                 full_at = CASE WHEN p.counted_at <= EXCLUDED.counted_at THEN p.full_at ELSE EXCLUDED.full_at END,
                 following_full_at = CASE WHEN p.counted_at <= EXCLUDED.counted_at
                     THEN p.following_full_at ELSE EXCLUDED.following_full_at END,
                 faults_full_at = EXCLUDED.faults_full_at,
                 complaints_full_at = EXCLUDED.complaints_full_at",
        )
        .bind(sp(community))
        .bind(i(group))
        .bind(who)
        .bind((had_faults + faults).clamp(0.0, most))
        .bind((had_complaints + complaints).max(0.0))
        .execute(tx)
        .await?;
        Ok(())
    }

    /// `who` starts a large group in another's place, or asks to be added
    /// anew to it, for the change at `unreadable_at`. Naming one that nobody
    /// named yet counts against whoever sent it and always against `who` too:
    /// that they may start a group for an earlier one pays for no other.
    /// Whoever `asks` may start a group for the one they named, should nobody
    /// add them. Says how many seconds are missing where they complained too
    /// often.
    async fn complain(
        &self,
        community: &CommunityService,
        group: u64,
        who: &PublicKey,
        paid: Paid,
        unreadable_at: Option<u64>,
        tx: &mut sqlx::PgConnection,
    ) -> Result<Result<(), f64>, ServerError> {
        let me = who.as_bytes().as_slice();
        let named: Option<Vec<u8>> = match unreadable_at {
            None => None,
            Some(at) => {
                sqlx::query_scalar(
                    "SELECT identity FROM commit_senders
                     WHERE space = $1 AND group_name = $2 AND epoch = $3 AND NOT complained_of
                         AND identity <> $4",
                )
                .bind(sp(community))
                .bind(i(group))
                .bind(i(at))
                .bind(me)
                .fetch_optional(&mut *tx)
                .await?
            }
        };
        let costs = match paid {
            Paid::Asks => named.is_some(),
            Paid::ByClaim { .. } => false,
            Paid::Nothing => !self.start_paid(community, group, me, true, tx).await?,
        };
        if costs {
            let (_, complaints) = self.standing(community, group, me, tx).await?;
            let over = complaints - (COMPLAINTS_AT_ONCE - 1.0) * COMPLAINT_EVERY;
            if over > 0.0 {
                return Ok(Err(over));
            }
            self.count_against(community, group, me, (0.0, COMPLAINT_EVERY), tx)
                .await?;
        }
        let counts = costs || matches!(paid, Paid::ByClaim { complains: true });
        if let (Some(at), Some(sender)) = (unreadable_at, named.filter(|_| counts)) {
            sqlx::query(
                "UPDATE commit_senders SET complained_of = true, start_by = $4
                 WHERE space = $1 AND group_name = $2 AND epoch = $3",
            )
            .bind(sp(community))
            .bind(i(group))
            .bind(i(at))
            .bind(matches!(paid, Paid::Asks).then_some(me))
            .execute(&mut *tx)
            .await?;
            self.count_against(community, group, &sender, (COMPLAINT_EVERY, 0.0), tx)
                .await?;
        }
        Ok(Ok(()))
    }

    /// Whether `who` may start another group in the place of the one that
    /// stands for what they asked to be added anew for; if they do so now
    /// (`uses`), not a second time.
    async fn start_paid(
        &self,
        community: &CommunityService,
        group: u64,
        who: &[u8],
        uses: bool,
        tx: &mut sqlx::PgConnection,
    ) -> Result<bool, ServerError> {
        let found: Vec<bool> = sqlx::query_scalar(
            "UPDATE commit_senders SET start_by = CASE WHEN $4 THEN NULL ELSE start_by END
             WHERE space = $1 AND group_name = $2 AND start_by = $3
                 AND epoch >= (SELECT start_epoch FROM groups WHERE space = $1 AND channel = $2)
             RETURNING true",
        )
        .bind(sp(community))
        .bind(i(group))
        .bind(who)
        .bind(uses)
        .fetch_all(tx)
        .await?;
        Ok(!found.is_empty())
    }

    /// The counted claim to start `group` again that was taken last.
    async fn start_claimed(
        &self,
        community: &CommunityService,
        group: u64,
        tx: &mut sqlx::PgConnection,
    ) -> Result<Option<Claim>, ServerError> {
        let claimed: Option<(Vec<u8>, i64, bool)> = sqlx::query_as(
            "SELECT device_key, expires_at, complains FROM commit_leases
             WHERE space = $1 AND group_name = $2 AND counted",
        )
        .bind(sp(community))
        .bind(i(group))
        .fetch_optional(tx)
        .await?;
        let now = crate::gateway::now_seconds() as f64;
        Ok(claimed.map(|(device, until, complains)| Claim {
            device,
            complains,
            left: until as f64 - now,
        }))
    }

    /// Whether a change to a large group may be ordered: one that
    /// `starts` another counts as a complaint; any other only where others
    /// said they couldn't read those before.
    async fn weigh_commit(
        &self,
        community: &CommunityService,
        session: &Session,
        (group, head): (u64, u64),
        starts: bool,
        c: &pb::SubmitCommit,
        tx: &mut sqlx::PgConnection,
    ) -> Result<(), Failure> {
        let claim = self.start_claimed(community, group, tx).await?;
        let mine = |c: &Claim| c.device == session.device.as_bytes();
        let another = claim.as_ref().filter(|c| c.left > 0.0 && !mine(c));
        if starts {
            let paid = match claim.as_ref().filter(|c| mine(c)) {
                Some(claim) => Paid::ByClaim {
                    complains: claim.complains,
                },
                None => Paid::Nothing,
            };
            let who = &session.identity;
            self.complain(community, group, who, paid, c.unreadable_at, tx)
                .await?
                .map_err(not_yet)?;
            // Whoever was about to start one has no use for the claim now.
            let holder = another.and_then(|c| PublicKey::from_bytes(&c.device).ok());
            let holder = holder.and_then(|device| {
                let readers = community.group(group)?.readers;
                readers.devices.get(&device).copied()
            });
            if let Some(holder) = holder {
                let less = (0.0, -COMPLAINT_EVERY);
                self.count_against(community, group, holder.as_bytes(), less, tx)
                    .await?;
            }
            return Ok(());
        }
        let me = session.identity.as_bytes().as_slice();
        let since = unfollowed(community, group, head, c, tx).await?;
        let (faults, _) = self.standing(community, group, me, tx).await?;
        let most = |n: f64| (COMPLAINTS_AT_ONCE - 1.0 + n) * COMPLAINT_EVERY;
        let left = since.as_ref().map(|s| match s.takes {
            true => LEFT_UNREMOVED - s.since,
            false => LEFT_UNFOLLOWED - s.since,
        });
        if let Some(claim) = another {
            let removes = since.as_ref().is_some_and(|s| s.takes);
            // It ends what somebody is making for everybody, which counts.
            if removes && faults <= most(FAULTS_FOLLOWING) {
                self.count_against(community, group, me, (COMPLAINT_EVERY, 0.0), tx)
                    .await?;
                return Ok(());
            }
            return Err(not_yet(claim.left));
        }
        let over = match left {
            None => faults - most(0.0),
            Some(left) => (faults - most(FAULTS_FOLLOWING)).min(left),
        };
        if over > 0.0 {
            return Err(not_yet(over));
        }
        Ok(())
    }

    /// Notes whose device sends the change to `group` at `epoch`, and says in
    /// the server's log, of a group that another replaces (`replaced`: the
    /// epoch it began at), who had started it and whose its last change was.
    /// Either may have broken it, or neither; nobody can tell here.
    async fn note_sender(
        &self,
        community: &CommunityService,
        session: &Session,
        (group, epoch): (u64, u64),
        replaced: Option<u64>,
        tx: &mut sqlx::PgConnection,
    ) -> Result<(), ServerError> {
        let me = session.identity.as_bytes().as_slice();
        // Instead of one noted before the server went back to an older backup.
        sqlx::query(
            "INSERT INTO commit_senders (space, group_name, epoch, identity) VALUES ($1, $2, $3, $4)
             ON CONFLICT (space, group_name, epoch) DO UPDATE SET identity = EXCLUDED.identity,
                 sent_at = EXCLUDED.sent_at, complained_of = false, start_by = NULL",
        )
        .bind(sp(community))
        .bind(i(group))
        .bind(i(epoch))
        .bind(me)
        .execute(&mut *tx)
        .await?;
        let Some(start) = replaced.filter(|_| epoch > 0) else {
            return Ok(());
        };
        let before: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT epoch, identity FROM commit_senders
             WHERE space = $1 AND group_name = $2 AND epoch IN ($3, $4)",
        )
        .bind(sp(community))
        .bind(i(group))
        .bind(i(epoch - 1))
        .bind(i(start))
        .fetch_all(&mut *tx)
        .await?;
        let of = |epoch: u64| {
            let (_, by) = before.iter().find(|(e, _)| *e == i(epoch))?;
            PublicKey::from_bytes(by).ok()
        };
        let (started_by, last) = (of(start), of(epoch - 1));
        let others = [started_by, last].into_iter().flatten();
        if others.filter(|by| *by != session.identity).count() == 0 {
            return Ok(());
        }
        // Names nobody: a wrong welcome can make somebody else's change the one
        // that can't be read. `commit_senders` has who sent each.
        tracing::warn!(
            space = community.space(),
            group,
            "a group's encryption was started anew; if that happens again and again, somebody \
             there may have a faulty or a changed app"
        );
        Ok(())
    }

    async fn order_commit(
        &self,
        community: &CommunityService,
        session: &Session,
        c: &pb::SubmitCommit,
        now: u64,
    ) -> Result<pb::CommitAccepted, Failure> {
        let _gate = community.write_gate().await?;
        if c.commit.is_empty()
            || c.commit.len() + c.welcome.len() + c.tree.len() > MAX_COMMIT_BYTES
            || c.commit.len() > MAX_REPLY_PART_BYTES
            || c.welcome.len() + c.tree.len() > MAX_REPLY_PART_BYTES
        {
            return Err(if c.commit.is_empty() {
                ApiError::malformed()
            } else {
                too_large()
            }
            .into());
        }
        // The framing is the one part of a commit the server can read: it
        // must name this channel's group and the epoch it claims to start
        // (checked once the group's state is read), so bytes no member
        // could process are never ordered.
        let wrong_frame = || {
            Failure::from(ApiError::new(
                ErrorCode::Malformed,
                "That isn't a change to this channel's encryption at that point.",
            ))
        };
        let (frame_group, frame_epoch) =
            moose_mls_wire::encryption::commit_frame(&c.commit).ok_or_else(wrong_frame)?;
        let (frame_name, frame_start) =
            moose_log::encryption::parse_group_id(&frame_group).ok_or_else(wrong_frame)?;
        if frame_start.checked_add(frame_epoch) != Some(c.epoch) {
            return Err(wrong_frame());
        }
        community.catch_up().await?;
        // It names the group, which must hold the channel its sender sends in now.
        let Some(group) = named_group(community, c.channel, c.group) else {
            return Err(wrong_frame());
        };
        if community.group_of(c.channel) != Some(group) {
            return Err(ApiError::new(
                ErrorCode::StaleHead,
                "That channel's encryption moved to another group. The app will catch up and try again.",
            )
            .into());
        }
        if frame_name != group {
            return Err(wrong_frame());
        }
        // A member who may not send (timed out, or read-only) can't move
        // the channel's group either.
        if !self.may_send(community, session, c.channel, now).await {
            return Err(ApiError::not_permitted().into());
        }
        let log_head = community.head().await.map_or(0, |h| h.sequence);
        if c.head_sequence > log_head {
            return Err(ApiError::new(
                ErrorCode::StaleHead,
                "This server doesn't hold the changes your app has. The app will send them.",
            )
            .into());
        }
        let _turn = self.turn(community).await;
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let row = group_state(community, &mut tx, group, "FOR UPDATE").await?;
        let (epoch, head, start) = row.unwrap_or_default();
        if c.epoch != epoch {
            return Err(stale_epoch(epoch).into());
        }
        // A commit to the current group, or the first commit of a group
        // that replaces it, starting at this epoch. A commit to an earlier
        // group comes from a device that hasn't seen it replaced: it
        // catches up as after any lost race.
        let replaces = frame_start != start;
        if replaces && (frame_start != epoch || frame_epoch != 0) {
            return Err(stale_epoch(epoch).into());
        }
        if c.head_sequence < head {
            return Err(ApiError::new(
                ErrorCode::StaleHead,
                "This change to the channel's encryption is older than the channel's. The app will catch up and try again.",
            )
            .into());
        }
        if is_paced(community, group) {
            let follows =
                !replaces && follows_log(community, session, group, head, c, &mut tx).await?;
            let starts = (start, replaces.then_some(frame_start));
            self.pace_commit(community, session, group, starts, follows, &mut tx)
                .await?;
        } else if head > 0 {
            // At 0 no group stands that this would take the place of.
            self.weigh_commit(community, session, (group, head), replaces, c, &mut tx)
                .await?;
        }
        // Charged only once the commit will be stored, so commits that lose
        // a race, or come too soon, cost nothing.
        self.charge(session, c.commit.len() + c.welcome.len() + c.tree.len())?;
        let stamp: String = sqlx::query_scalar(
            "INSERT INTO groups (space, channel, epoch, head_sequence, start_epoch) VALUES ($5, $1, $2, $3, $4)
             ON CONFLICT (space, channel) DO UPDATE SET epoch = EXCLUDED.epoch,
                 head_sequence = EXCLUDED.head_sequence, start_epoch = EXCLUDED.start_epoch
             RETURNING pg_current_xact_id()::text",
        )
        .bind(i(group))
        .bind(i(epoch + 1))
        .bind(i(c.head_sequence))
        .bind(i(frame_start))
        .bind(sp(community))
        .fetch_one(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        let welcome = (!c.welcome.is_empty()).then_some(c.welcome.as_slice());
        let tree = welcome.and((!c.tree.is_empty()).then_some(c.tree.as_slice()));
        sqlx::query(
            "INSERT INTO group_commits (space, channel, epoch, commit, welcome, head_sequence, tree) VALUES ($6, $1, $2, $3, $4, $5, $7)",
        )
        .bind(i(group))
        .bind(i(epoch))
        .bind(&c.commit)
        .bind(welcome)
        .bind(i(c.head_sequence))
        .bind(sp(community))
        .bind(tree)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            // Two processes ordering a group's first commit at once both
            // find no row to lock; the second meets the first's commit
            // here, and has lost the race as at any other epoch.
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation())
            {
                Failure::from(stale_epoch(epoch + 1))
            } else {
                ServerError::from(e).into()
            }
        })?;
        self.note_sender(
            community,
            session,
            (group, epoch),
            replaces.then_some(start),
            &mut tx,
        )
        .await?;
        self.record_segments(
            community,
            &mut tx,
            group,
            epoch,
            start,
            frame_start,
            c.head_sequence,
        )
        .await?;
        // The change it carried is done: whoever held it, holds it no more.
        sqlx::query("DELETE FROM commit_leases WHERE space = $1 AND group_name = $2")
            .bind(sp(community))
            .bind(i(group))
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        let committed = tx.commit().await;
        let event = pb::CommitOrdered {
            channel: c.channel,
            epoch,
            head_sequence: c.head_sequence,
            has_welcome: welcome.is_some(),
            group,
        };
        let readers = community.group(group).map(|g| g.readers);
        let mut told = None;
        if let Some(readers) = readers {
            told = Some(Outgoing::to_readers(
                community.space(),
                &readers,
                pb::event::Event::Commit(event),
            ));
        }
        let there = Row::Commit {
            space: sp(community),
            group: i(group),
            epoch: i(epoch),
            hash: Sha256::digest(&c.commit).into(),
        };
        let (events, service) = (self.events.clone(), community.handle());
        let head = c.head_sequence;
        let tell = async move {
            if let Some(service) = service {
                service.committed(group, head);
            }
            if let Some(told) = told {
                events.send(told);
            }
        };
        self.once_stored(committed, Stamp::given(stamp), there, tell)
            .await?;
        Ok(pb::CommitAccepted { epoch: epoch + 1 })
    }

    /// Starts a segment in `group` for each of its channels that the commit
    /// starting group epoch `epoch` (made under `head`) is the first to
    /// carry: a channel placed in the group at or before `head` whose
    /// current segment is in another group, or in this group before a
    /// replacement (`frame_start` past `start`), or that has none. The
    /// segment before it ends at the entry that placed the channel, or for
    /// a replacement at the head the replacing commit names.
    #[allow(clippy::too_many_arguments)]
    async fn record_segments(
        &self,
        community: &CommunityService,
        tx: &mut sqlx::PgConnection,
        group: u64,
        epoch: u64,
        start: u64,
        frame_start: u64,
        head: u64,
    ) -> Result<(), Failure> {
        let Some(view) = community.group(group) else {
            return Ok(());
        };
        let space = sp(community);
        let replaced = frame_start != start || epoch == 0;
        for &channel in &view.channels {
            let placed = community.placed_at(channel).unwrap_or(0);
            if placed > head {
                continue;
            }
            let current = current_segment(tx, space, channel).await?;
            let channel_start = match current {
                Some((_, g, _)) if g == group && !replaced => continue,
                None => epoch + 1,
                Some((channel_start, old_group, old_start)) => {
                    // Its last epoch in the group it leaves: that group's
                    // epoch now (this group's, before this commit).
                    let old_epoch: Option<i64> = if old_group == group {
                        Some(i(epoch))
                    } else {
                        sqlx::query_scalar(
                            "SELECT epoch FROM groups WHERE space = $1 AND channel = $2",
                        )
                        .bind(space)
                        .bind(i(old_group))
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(ServerError::from)?
                    };
                    let last = channel_start + u(old_epoch.unwrap_or(0)).saturating_sub(old_start);
                    // A channel that moved left at the entry that moved it;
                    // one whose group is replaced was used in the old group
                    // until the replacing commit's head.
                    let ended = if old_group == group { head } else { placed };
                    sqlx::query(
                        "UPDATE group_segments SET ended_at_head = $4
                         WHERE space = $1 AND channel = $2 AND channel_start = $3",
                    )
                    .bind(space)
                    .bind(i(channel))
                    .bind(i(channel_start))
                    .bind(i(ended))
                    .execute(&mut *tx)
                    .await
                    .map_err(ServerError::from)?;
                    if community.shares_groups() {
                        last + 1
                    } else {
                        // Past that already ([`group_state`]).
                        epoch + 1
                    }
                }
            };
            sqlx::query(
                "INSERT INTO group_segments (space, channel, channel_start, group_name, group_start)
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
            )
            .bind(space)
            .bind(i(channel))
            .bind(i(channel_start))
            .bind(i(group))
            .bind(i(epoch + 1))
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        }
        Ok(())
    }

    /// Passes on that the asking device, which reads in the group, can't read
    /// a commit of it and has to be added anew.
    pub async fn add_anew(
        &self,
        community: &CommunityService,
        session: &Session,
        a: &pb::AddAnew,
    ) -> Result<(), Failure> {
        community.catch_up().await?;
        let Some(view) = community.group(a.group) else {
            return Err(not_found("group").into());
        };
        if view.readers.devices.get(&session.device) != Some(&session.identity) {
            return Err(ApiError::not_permitted().into());
        }
        let (space, now) = (community.space(), std::time::Instant::now());
        self.add_anew_asks
            .take(&(space, a.group, session.device), now)
            .and_then(|()| {
                let member = (space, a.group, session.identity);
                self.add_anew_asks_by_member.take(&member, now)
            })
            .map_err(|wait| {
                ApiError::new(
                    ErrorCode::RateLimited,
                    format!("Slow down. Try again {}.", wait::after(wait)),
                )
            })?;
        if let Some(at) = a.unreadable_at
            && !is_paced(community, a.group)
        {
            let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
            group_state(community, &mut tx, a.group, "FOR UPDATE").await?;
            // Past their own complaints they ask all the same, of nobody.
            let who = &session.identity;
            let _ = self
                .complain(community, a.group, who, Paid::Asks, Some(at), &mut tx)
                .await?;
            tx.commit().await.map_err(ServerError::from)?;
        }
        community
            .announce_to_add_anew(a.group, &session.device)
            .await;
        Ok(())
    }

    /// Takes the change `group` needs at `head` for the asking device for
    /// [`COMMIT_LEASE_SECONDS`], unless another device holds it; or the
    /// group itself, to start it again at `restart_at`.
    pub async fn claim_commit(
        &self,
        community: &CommunityService,
        session: &Session,
        c: &pb::ClaimCommit,
        now: u64,
    ) -> Result<pb::CommitLease, Failure> {
        // A head another process stored is known here before it is judged.
        community.catch_up().await?;
        let Some(view) = community.group(c.group) else {
            return Err(not_found("group").into());
        };
        let mut may = false;
        for &channel in &view.channels {
            if self.may_send(community, session, channel, now).await {
                may = true;
                break;
            }
        }
        if !may || !view.readers.devices.contains_key(&session.device) {
            return Err(ApiError::not_permitted().into());
        }
        let log_head = community.head().await.map_or(0, |h| h.sequence);
        if c.head_sequence < view.newest || c.head_sequence > log_head {
            return Err(ApiError::new(
                ErrorCode::StaleHead,
                "That isn't the change this group needs now. The app will catch up and try again.",
            )
            .into());
        }
        let restarts = c.restart_at != 0;
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        // In a large group it counts as what it is for ([`Delivery::complain`]).
        let counts = restarts && !is_paced(community, c.group);
        let lock = if counts { "FOR UPDATE" } else { "" };
        let committed = group_state(community, &mut tx, c.group, lock).await?;
        if restarts {
            let epoch = committed.map_or(0, |(epoch, _, _)| epoch);
            if epoch != c.restart_at {
                return Err(stale_epoch(epoch).into());
            }
        } else if committed.is_some_and(|(_, head, _)| head >= c.head_sequence) {
            // A change the group already carries needs no one.
            return Err(ApiError::new(
                ErrorCode::AlreadyDone,
                "This change has already been made. The app will fetch it.",
            )
            .into());
        }
        let counts = counts && committed.is_some_and(|(_, head, _)| head > 0);
        let lasts = match counts {
            true => start_lease_seconds(view.readers.devices.len()),
            false => COMMIT_LEASE_SECONDS,
        };
        let expires_at = now + lasts;
        let me = session.identity.as_bytes().as_slice();
        // They may start one for a change they named before.
        let paid = counts
            && self
                .start_paid(community, c.group, me, false, &mut tx)
                .await?;
        if counts {
            let (_, complaints) = self.standing(community, c.group, me, &mut tx).await?;
            let held = self.start_claimed(community, c.group, &mut tx).await?;
            let mine = |c: Claim| c.left > 0.0 && c.device == session.device.as_bytes();
            if complaints > (COMPLAINTS_AT_ONCE - 1.0) * COMPLAINT_EVERY
                && !held.is_some_and(mine)
                && !paid
            {
                // Somebody else's to start.
                return Ok(pb::CommitLease {
                    expires_at: now + COMMIT_LEASE_SECONDS,
                    other: true,
                });
            }
        }
        // Taken when none is held or the holder's lapsed. The holder asking
        // again keeps its lease as it is, and one whose lease lapsed waits
        // out one more lease while other devices take their turn: so no
        // device can hold a change for good. A counted one takes the place of
        // one that costs nothing.
        let taken: Option<i64> = sqlx::query_scalar(
            "INSERT INTO commit_leases (space, group_name, head_sequence, device_key, expires_at,
                 counted, complains)
             VALUES ($1, $2, $3, $4, $5, $8, $9)
             ON CONFLICT (space, group_name) DO UPDATE SET head_sequence = EXCLUDED.head_sequence,
                 device_key = EXCLUDED.device_key, expires_at = EXCLUDED.expires_at,
                 counted = EXCLUDED.counted, complains = EXCLUDED.complains
             WHERE (EXCLUDED.counted AND NOT commit_leases.counted)
                 OR (commit_leases.expires_at <= $6
                     AND (commit_leases.device_key <> EXCLUDED.device_key
                          OR commit_leases.expires_at <= $6 - $7))
             RETURNING expires_at",
        )
        .bind(sp(community))
        .bind(i(c.group))
        .bind(i(c.head_sequence))
        .bind(session.device.as_bytes().as_slice())
        .bind(i(expires_at))
        .bind(i(now))
        .bind(i(COMMIT_LEASE_SECONDS))
        .bind(counts)
        .bind(counts && !paid)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        if taken.is_some()
            && counts
            && !(self.start_paid(community, c.group, me, true, &mut tx)).await?
        {
            self.count_against(community, c.group, me, (0.0, COMPLAINT_EVERY), &mut tx)
                .await?;
        }
        tx.commit().await.map_err(ServerError::from)?;
        if taken.is_some() {
            return Ok(pb::CommitLease {
                expires_at,
                other: false,
            });
        }
        let held: Option<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT expires_at, device_key FROM commit_leases WHERE space = $1 AND group_name = $2",
        )
        .bind(sp(community))
        .bind(i(c.group))
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let (lapses, holder) = held.unwrap_or_default();
        let lapses = u(lapses);
        if holder == session.device.as_bytes() {
            if lapses > now {
                return Ok(pb::CommitLease {
                    expires_at: lapses,
                    other: false,
                });
            }
            let turn = lapses + COMMIT_LEASE_SECONDS;
            return Err(ApiError::new(
                ErrorCode::AlreadyDone,
                format!("Your claim lapsed; other devices may make this change until {turn}."),
            )
            .into());
        }
        if restarts {
            return Ok(pb::CommitLease {
                expires_at: lapses,
                other: true,
            });
        }
        Err(ApiError::new(
            ErrorCode::AlreadyDone,
            format!("Another device is making this change; its claim lapses at {lapses}."),
        )
        .into())
    }

    /// A text channel's segments, oldest first, for a device that reads it.
    pub async fn segments(
        &self,
        community: &CommunityService,
        session: &Session,
        g: &pb::GetSegments,
    ) -> Result<pb::Segments, Failure> {
        if g.group != 0 {
            let Some(view) = community
                .group(g.group)
                .filter(|v| v.readers.devices.contains_key(&session.device))
            else {
                return Err(ApiError::not_permitted().into());
            };
            // Only the channels it carries now: one that moved out keeps an
            // open segment here until its new group commits, and its
            // readers may no longer include the asker.
            let channels: Vec<i64> = view.channels.iter().map(|&c| i(c)).collect();
            let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
                "SELECT channel, channel_start, group_start FROM group_segments
                 WHERE space = $1 AND group_name = $2 AND ended_at_head IS NULL
                 AND channel = ANY($3) ORDER BY channel",
            )
            .bind(sp(community))
            .bind(i(g.group))
            .bind(&channels)
            .fetch_all(&self.pool)
            .await
            .map_err(ServerError::from)?;
            return Ok(pb::Segments {
                segments: rows
                    .into_iter()
                    .map(|(channel, c, s)| pb::Segment {
                        channel: u(channel),
                        channel_start: u(c),
                        group: g.group,
                        group_start: u(s),
                        ended_at_head: 0,
                    })
                    .collect(),
            });
        }
        if !community.is_reader(g.channel, &session.device) {
            return Err(ApiError::not_permitted().into());
        }
        let rows: Vec<(i64, i64, i64, Option<i64>)> = sqlx::query_as(
            "SELECT channel_start, group_name, group_start, ended_at_head FROM group_segments
             WHERE space = $1 AND channel = $2 ORDER BY channel_start",
        )
        .bind(sp(community))
        .bind(i(g.channel))
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        Ok(pb::Segments {
            segments: rows
                .into_iter()
                .map(|(c, group, s, e)| pb::Segment {
                    channel: g.channel,
                    channel_start: u(c),
                    group: u(group),
                    group_start: u(s),
                    ended_at_head: e.map_or(0, u),
                })
                .collect(),
        })
    }

    /// The channel's commits after `after_epoch`, with the group's state.
    pub async fn commits(
        &self,
        community: &CommunityService,
        session: &Session,
        g: &pb::GetCommits,
    ) -> Result<pb::Commits, Failure> {
        let (group, channel) = fetch_target(community, session, g.channel, g.group)?;
        let limit = page_limit(g.limit);
        // Read before the commits, and none taken from after it: a commit
        // ordered in between would else be missing from a page that names the
        // step behind it, as if the group had been given up.
        let mut conn = self.pool.acquire().await.map_err(ServerError::from)?;
        let mut state = group_state(community, &mut conn, group, "").await?;
        drop(conn);
        // Left behind, unless another process stored the entry that moved a
        // channel on and this one hasn't heard yet.
        if matches!(state, Some((_, 0, _))) && community.shares_groups() {
            community.hear_others().await?;
            let mut conn = self.pool.acquire().await.map_err(ServerError::from)?;
            state = group_state(community, &mut conn, group, "").await?;
        }
        // The page is chosen by size before any commit is read, so a reply
        // never holds more than its 4 MiB (or its one commit) in memory.
        let sizes: Vec<(i64, i32)> = sqlx::query_as(
            "SELECT epoch, octet_length(commit) FROM group_commits
             WHERE space = $4 AND channel = $1 AND epoch >= $2 AND epoch < $5
             ORDER BY epoch LIMIT $3",
        )
        .bind(i(group))
        .bind(i(g.from_epoch))
        .bind(i64::from(limit))
        .bind(sp(community))
        .bind(state.map_or(i64::MAX, |(epoch, ..)| i(epoch)))
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let mut last = None;
        let mut bytes = 0usize;
        for (epoch, size) in &sizes {
            bytes += usize::try_from(*size).unwrap_or(usize::MAX);
            if bytes > MAX_COMMITS_PAGE_BYTES && last.is_some() {
                break;
            }
            last = Some(*epoch);
        }
        let rows = match (sizes.first(), last) {
            (Some(&(first, _)), Some(last)) => sqlx::query(
                "SELECT epoch, commit, welcome IS NOT NULL, head_sequence FROM group_commits
                 WHERE space = $4 AND channel = $1 AND epoch BETWEEN $2 AND $3 ORDER BY epoch",
            )
            .bind(i(group))
            .bind(first)
            .bind(last)
            .bind(sp(community))
            .fetch_all(&self.pool)
            .await
            .map_err(ServerError::from)?,
            _ => Vec::new(),
        };
        let (epoch, head_sequence, start) = state.unwrap_or_default();
        let mut senders = match (rows.first(), rows.last()) {
            // Told to all who may read there, as only those a change breaks
            // the group for know that it did.
            (Some(first), Some(last)) => sqlx::query_as::<_, (i64, Vec<u8>)>(
                "SELECT epoch, identity FROM commit_senders
                     WHERE space = $1 AND group_name = $2 AND epoch BETWEEN $3 AND $4",
            )
            .bind(sp(community))
            .bind(i(group))
            .bind(first.get::<i64, _>(0))
            .bind(last.get::<i64, _>(0))
            .fetch_all(&self.pool)
            .await
            .map_err(ServerError::from)?
            .into_iter()
            .collect(),
            _ => std::collections::BTreeMap::new(),
        };
        let commits = rows
            .iter()
            .map(|r| pb::GroupCommit {
                channel,
                epoch: u(r.get(0)),
                commit: r.get(1),
                head_sequence: u(r.get(3)),
                has_welcome: r.get(2),
                group,
                sent_by: senders.remove(&r.get(0)).unwrap_or_default(),
            })
            .collect();
        Ok(pb::Commits {
            commits,
            epoch,
            head_sequence,
            newest_change: community.group(group).map_or(0, |v| v.newest),
            start,
        })
    }

    /// The welcome of the commit that started at `epoch`, for the devices
    /// it added.
    pub async fn welcome(
        &self,
        community: &CommunityService,
        session: &Session,
        w: &pb::GetWelcome,
    ) -> Result<pb::Welcome, Failure> {
        let (group, _) = fetch_target(community, session, w.channel, w.group)?;
        let row: Option<WelcomeRow> = sqlx::query_as(
            "SELECT welcome, tree FROM group_commits WHERE space = $3 AND channel = $1 AND epoch = $2",
        )
        .bind(i(group))
        .bind(i(w.epoch))
        .bind(sp(community))
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let missing = || Failure::from(not_found("welcome for that change"));
        let Some((Some(welcome), tree)) = row else {
            return Err(missing());
        };
        let references: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT reference FROM claimed_key_packages WHERE space = $1 AND device_key = $2",
        )
        .bind(sp(community))
        .bind(session.device.as_bytes().as_slice())
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        // A welcome stored before trees travelled beside it carries its
        // tree inside, and its devices' packages were never recorded: it
        // goes whole, as it always did.
        let Some(tree) = tree else {
            return Ok(pb::Welcome {
                welcome,
                tree: vec![],
            });
        };
        // Reading a welcome of thousands of entries takes a while: off the
        // threads that serve connections.
        let welcome = tokio::task::spawn_blocking(move || {
            moose_mls_wire::encryption::trim_welcome(&welcome, &references)
        })
        .await
        .map_err(|e| ServerError::Corrupt(format!("reading a welcome: {e}")))?
        .ok_or_else(missing)?;
        Ok(pb::Welcome { welcome, tree })
    }

    /// Charges `bytes` about to be stored to the member's budget: 64 MiB at
    /// once, refilled at 64 MiB an hour, for commits and messages together.
    /// Charges `bytes` to `member`'s store allowance, if it holds them.
    pub(crate) fn charge_bytes(&self, member: &PublicKey, bytes: usize) -> bool {
        self.stored_bytes
            .take_amount(member, std::time::Instant::now(), bytes as f64)
            .is_ok()
    }

    /// Charges what `units` of sending tokens for texts stand for to both of
    /// `member`'s allowances in `space`, the bytes and the number; neither
    /// where one of them lacks it.
    pub(crate) fn charge_texts(
        &self,
        space: u64,
        member: &PublicKey,
        new: bool,
        units: u32,
    ) -> bool {
        let bytes = units as usize * moose_crypto::tokens::TOKEN_BYTES;
        let stored = self.charge_bytes(member, bytes);
        let counted = self.fair_use.take_texts(space, member, new, units).is_ok();
        if stored && !counted {
            self.give_back_bytes(member, bytes);
        }
        if counted && !stored {
            self.fair_use.give_back_texts(space, member, new, units);
        }
        stored && counted
    }

    fn give_back_bytes(&self, member: &PublicKey, bytes: usize) {
        self.stored_bytes
            .give_back_amount(member, std::time::Instant::now(), bytes as f64);
    }

    /// Charges a text of `session`'s sent signed in, stored as `m`: its bytes,
    /// and its number of units where `counted`. Neither where one of them is
    /// refused.
    async fn charge_text(
        &self,
        community: &CommunityService,
        session: &Session,
        m: &pb::SendMessage,
        counted: bool,
        now: u64,
    ) -> Result<(), Failure> {
        if !counted {
            return self.charge(session, m.envelope.len());
        }
        let (space, member) = (community.space(), &session.identity);
        let new = community.is_new(member, now).await;
        let units = moose_crypto::tokens::tokens_for_message(m.envelope.len(), m.headline);
        let units = u32::try_from(units).unwrap_or(u32::MAX);
        let numbered = self.fair_use.take_texts(space, member, new, units);
        let stored = self.charge(session, m.envelope.len());
        let Err(wait) = numbered else {
            if stored.is_err() {
                self.fair_use.give_back_texts(space, member, new, units);
            }
            return stored;
        };
        if stored.is_ok() {
            self.give_back_bytes(member, m.envelope.len());
        }
        let mut refused = ApiError::new(
            ErrorCode::RateLimited,
            format!(
                "You're sending a lot. Your message goes {}.",
                wait::after(wait)
            ),
        );
        refused.wait_ms = u32::try_from(wait.saturating_mul(1000)).unwrap_or(u32::MAX);
        Err(refused.into())
    }

    /// Charges a control message of `bytes` to what a member may store
    /// while timed out. Nobody sees one, so without this they could go on
    /// filling a channel.
    fn charge_timed_out(&self, session: &Session, bytes: usize) -> Result<(), Failure> {
        let now = std::time::Instant::now();
        let bytes = bytes.max(LEAST_COUNTED) as f64;
        self.timed_out_bytes
            .take_amount(&session.identity, now, bytes)
            .map_err(|wait| {
                if self.timed_out_refused.first(session.identity, now) {
                    tracing::warn!(
                        "a member who is timed out keeps storing messages nobody sees; more are refused for now"
                    );
                }
                ApiError::new(
                    ErrorCode::RateLimited,
                    format!("Slow down. Try again {}.", wait::after(wait)),
                )
                .into()
            })
    }

    fn charge(&self, session: &Session, bytes: usize) -> Result<(), Failure> {
        self.stored_bytes
            .take_amount(&session.identity, std::time::Instant::now(), bytes as f64)
            .map_err(|wait| {
                let mut refused = ApiError::new(
                    ErrorCode::RateLimited,
                    format!(
                        "That's a lot to store at once. Try again {}.",
                        wait::after(wait)
                    ),
                );
                refused.wait_ms = u32::try_from(wait.saturating_mul(1000)).unwrap_or(u32::MAX);
                refused.into()
            })
    }

    /// Whether this device reads `channel` and its member may send there.
    pub(crate) async fn may_send(
        &self,
        community: &CommunityService,
        session: &Session,
        channel: u64,
        now: u64,
    ) -> bool {
        community.is_reader(channel, &session.device)
            && community
                .channel_permissions(&session.identity, channel, now)
                .await
                .contains(Permissions::SEND_MESSAGES)
    }

    /// Passes what `session`'s device tells others in a call about its keys on to
    /// each it names that may be in the call. Names those that it didn't, as the
    /// member sent them, or all, as much as one member may for now.
    pub async fn pass_call_keys(
        &self,
        community: &CommunityService,
        session: &Session,
        sent: &pb::SendCallKeys,
        now: u64,
    ) -> Result<pb::CallKeysSent, Failure> {
        let mut messages = std::collections::BTreeMap::new();
        for one in &sent.to {
            let device = PublicKey::from_bytes(&one.device).map_err(|_| ApiError::malformed())?;
            let fits = (1..=moose_log::call_keys::MESSAGE_MOST).contains(&one.message.len());
            if !fits || messages.insert(device, &one.message).is_some() {
                return Err(ApiError::malformed().into());
            }
        }
        if messages.len() > moose_log::call_keys::REQUEST_MOST {
            return Err(ApiError::malformed().into());
        }
        if !may_join_call(community, session, sent.channel, now).await {
            return Err(ApiError::not_permitted().into());
        }
        let readers = community.readers(sent.channel);
        let readers = readers.map_or_else(Default::default, |r| r.devices);
        messages.retain(|device, _| *device != session.device && readers.contains_key(device));
        let members = messages.keys().map(|device| readers[device]);
        let members: std::collections::BTreeSet<PublicKey> = members.collect();
        let mut allowed = std::collections::BTreeSet::new();
        for member in members {
            let may = community.channel_permissions(&member, sent.channel, now);
            if crate::calls::entitled(may.await) {
                allowed.insert(member);
            }
        }
        messages.retain(|device, _| allowed.contains(&readers[device]));
        let (at, member) = (std::time::Instant::now(), session.identity);
        let (mut later, mut wait) = (vec![], 0);
        let mut each = std::collections::BTreeMap::new();
        for (device, message) in messages {
            // By device first: what one sends too much takes nothing from the others.
            let taken = (self.call_keys_of.take(&(session.device, device), at))
                .and_then(|()| self.call_keys_to.take(&(member, device), at))
                .and_then(|()| self.call_keys.take(&member, at));
            if let Err(seconds) = taken {
                later.push(device.to_vec());
                wait = wait.max(seconds);
                continue;
            }
            let event = pb::event::Event::CallKeys(pb::CallKeysFrom {
                channel: sent.channel,
                identity: session.identity.to_vec(),
                device: session.device.to_vec(),
                message: message.clone(),
            });
            each.insert(device, event);
        }
        if !each.is_empty() {
            self.events.send(Outgoing::to_each(community.space(), each));
        }
        Ok(pb::CallKeysSent {
            later,
            wait_ms: u32::try_from(wait.saturating_mul(1000)).unwrap_or(u32::MAX),
        })
    }

    /// Stores and forwards a sealed message at the group's current epoch.
    /// A message whose `send_id` this device already stored here is not
    /// stored again: the first one's acceptance answers it. Also answers
    /// whom a sealed message wakes by naming them: nobody, for one that was
    /// stored before, whose tokens aren't looked at.
    pub async fn send(
        &self,
        community: &CommunityService,
        sender: Sender<'_>,
        m: &pb::SendMessage,
        now: u64,
    ) -> Result<(pb::MessageAccepted, MayMention), Failure> {
        if !(m.send_id.is_empty() || m.send_id.len() == 16) {
            return Err(ApiError::malformed().into());
        }
        // A sealed message comes with no sender device, attaches only
        // uploads whose secrets it shows, and pays in tokens; pins and
        // slow mode are judged by who sends, so those go signed in.
        let (sender_device, uploaders) = match sender {
            Sender::Signed(session) => {
                // A file uploaded sealed can go with a message that has to
                // be signed in after all: its secret shows whose it is.
                let secrets = &m.attach_secrets;
                if m.payment.is_some()
                    || m.mention_payment.is_some()
                    || !(secrets.is_empty()
                        || !community.is_conversation() && secrets.len() == m.attachments.len())
                {
                    return Err(ApiError::malformed().into());
                }
                let mine = *session.identity.as_bytes();
                let uploaders = if secrets.is_empty() {
                    vec![mine; m.attachments.len()]
                } else {
                    let of = |s: &Vec<u8>| match s.is_empty() {
                        true => Ok(mine),
                        false => crate::sealed::uploader_of(s),
                    };
                    secrets.iter().map(of).collect::<Result<_, _>>()?
                };
                (session.device.to_vec(), uploaders)
            }
            Sender::Sealed(_) => {
                if community.is_conversation() || m.attach_secrets.len() != m.attachments.len() {
                    return Err(ApiError::malformed().into());
                }
                let uploaders = m
                    .attach_secrets
                    .iter()
                    .map(|secret| crate::sealed::uploader_of(secret))
                    .collect::<Result<Vec<_>, _>>()?;
                (Vec::new(), uploaders)
            }
        };
        if m.envelope.is_empty() || m.envelope.len() > MAX_ENVELOPE_BYTES {
            return Err(if m.envelope.is_empty() {
                ApiError::malformed()
            } else {
                too_large()
            }
            .into());
        }
        let files = &m.attachments;
        let distinct: std::collections::BTreeSet<&Vec<u8>> = files.iter().collect();
        if files.len() > crate::media::MAX_ATTACHMENTS
            || distinct.len() != files.len()
            || files.iter().any(|b| b.len() != 16)
            || (m.control && !files.is_empty())
            || ((m.thread != 0 || m.pins)
                && (community.is_conversation() || m.control || (m.pins && m.thread != 0)))
            || (m.pins && !files.is_empty())
            // Only a person's text or edit changes what a list shows: as
            // anything else a headline would cost nothing.
            || (m.headline
                && (m.thread == 0 || m.control || !m.deletes.is_empty() || m.webhook_post != 0))
            // A release set is published by an ordinary message of a thread.
            || (!m.set.is_empty()
                && (m.set.len() != 16
                    || m.thread == 0
                    || m.control
                    || m.pins
                    || !m.deletes.is_empty()
                    || m.webhook_post != 0
                    || !files.is_empty()))
            || !(m.delete_tag.is_empty() || m.delete_tag.len() == 32)
            || m.deletes.len() > moose_log::deletion::MAX_DELETIONS
            || m.deletes.iter().any(|d| d.id == 0 || d.secret.len() != 32)
            || (!m.deletes.is_empty()
                && (m.control || m.pins || m.webhook_post != 0 || !files.is_empty()))
        {
            return Err(ApiError::malformed().into());
        }
        let ordinary = !m.control && !m.pins && m.deletes.is_empty();
        if ordinary && m.disappears_after.unwrap_or(0) > crate::expiry::LONGEST_SECONDS {
            return Err(ApiError::malformed().into());
        }
        let _gate = community.write_gate().await?;
        community.catch_up().await?;
        // A retry of a message stored before is answered before its tokens
        // and its sender's rights are looked at, which may have changed
        // since: it is stored once, and not called refused. Not a sealed one
        // deleted since: its row stays only under a report or a thread,
        // which whoever hasn't paid isn't told.
        if let Some(accepted) = self.sent_before(community, &sender_device, m).await?
            && (matches!(sender, Sender::Signed(_)) || !accepted.deleted.contains(&accepted.id))
        {
            return Ok((accepted, MayMention::NoOne));
        }
        // Looked for after the row, which a deletion takes away as it leaves
        // the mark. A sealed sender is told once their tokens are checked.
        if matches!(sender, Sender::Signed(_)) {
            let mut conn = self.pool.acquire().await.map_err(ServerError::from)?;
            if let Some(accepted) = deleted_before(&mut conn, sp(community), m).await? {
                return Ok((accepted, MayMention::NoOne));
            }
        }
        let paid = match sender {
            Sender::Signed(_) => None,
            // Any reader may take back their own, also while timed out or in
            // slow mode: CONTROL tokens say no more than that.
            Sender::Sealed(tokens) if !m.deletes.is_empty() => {
                Some(self.paid_deletion(tokens, community, m, now).await?)
            }
            Sender::Sealed(tokens) => {
                // Signed sending takes sealed only deletions of one's own.
                if m.pins
                    || m.webhook_post != 0
                    || (!m.control
                        && (community.slowmode_on(m.channel).await
                            || community.is_library(m.channel).await))
                    || community.signed_on(m.channel, now).await
                {
                    return Err(crate::sealed::signed_in_only().into());
                }
                let class = if m.control {
                    moose_crypto::tokens::Class::Control
                } else if files.is_empty() {
                    moose_crypto::tokens::Class::Send
                } else {
                    moose_crypto::tokens::Class::SendFiles
                };
                let paid = crate::sealed::check(
                    tokens,
                    community,
                    m.payment.as_ref(),
                    class,
                    m.channel,
                    moose_crypto::tokens::tokens_for_message(m.envelope.len(), m.headline),
                    now,
                )
                .await?;
                Some(crate::sealed::check_mentions(tokens, community, m, paid, now).await?)
            }
        };
        // A sealed sender's tokens stand for its right to send: issued for
        // this class and channel, under the rights in force now.
        if let Sender::Signed(session) = sender {
            if !self
                .may_send_signed(community, session, m, files, now)
                .await
                || (m.webhook_post != 0 && m.control)
            {
                return Err(ApiError::not_permitted().into());
            }
            // A bot's texts count against its own allowance; its keyring
            // traffic doesn't, so it never falls behind for having talked.
            if !m.control
                && community.is_bot(&session.identity).await
                && let Err(wait) = self
                    .bot_sends
                    .take(&session.identity, std::time::Instant::now())
            {
                return Err(ApiError::new(
                    ErrorCode::RateLimited,
                    format!(
                        "This bot is sending too fast. Try again {}.",
                        wait::after(wait)
                    ),
                )
                .into());
            }
        }
        self.store(community, sender, &sender_device, &uploaders, paid, m, now)
            .await
    }

    /// Checks what pays for the sealed deletion `m`: CONTROL tokens, or the
    /// SEND tokens of one who may send a text there, which is all it is
    /// when it takes nothing back.
    async fn paid_deletion(
        &self,
        tokens: &crate::sealed::Tokens,
        community: &CommunityService,
        m: &pb::SendMessage,
        now: u64,
    ) -> Result<crate::sealed::Paid, Failure> {
        use moose_crypto::tokens::Class;
        let check = |class| {
            crate::sealed::check(
                tokens,
                community,
                m.payment.as_ref(),
                class,
                m.channel,
                moose_crypto::tokens::tokens_for_message(m.envelope.len(), false),
                now,
            )
        };
        match check(Class::Control).await {
            Err(Failure::Refused(e)) if e.code == ErrorCode::NotPermitted => {
                if community.signed_only(m.channel, now).await
                    || community.is_library(m.channel).await
                {
                    return Err(e.into());
                }
                check(Class::Send).await
            }
            paid => paid,
        }
    }

    /// Lets another relay webhook post `id`, which `device` holds and can't
    /// post: it isn't given it again for a while, and the others are told.
    async fn give_up_post(
        &self,
        community: &CommunityService,
        device: &PublicKey,
        id: u64,
        now: u64,
    ) -> Result<(), ServerError> {
        let mut tx = self.pool.begin().await?;
        let Some(webhook) =
            crate::webhooks::give_up(&mut tx, community.space(), device, id).await?
        else {
            return Ok(());
        };
        self.posts_kept_back.add(id, device, now);
        let relayers = community
            .inspect(|c| c.relayers(webhook, now))
            .await
            .unwrap_or_default();
        let (events, space) = (self.events.clone(), community.space());
        told::commit_and_tell(&self.pool, tx, async move {
            events.send(crate::webhooks::waiting(space, relayers));
        })
        .await?;
        Ok(())
    }

    /// Whether `session` may send `m`, with `files`, in its channel now.
    async fn may_send_signed(
        &self,
        community: &CommunityService,
        session: &Session,
        m: &pb::SendMessage,
        files: &[Vec<u8>],
        now: u64,
    ) -> bool {
        // Control messages carry keys, never text, so reading is enough; so
        // it is to take back what one said before losing the right to send
        // (`store` refuses a deletion that takes nothing back).
        if m.control || !m.deletes.is_empty() {
            community.is_reader(m.channel, &session.device)
        } else {
            let needs = Permissions::NONE
                .union(if files.is_empty() && m.set.is_empty() {
                    Permissions::NONE
                } else {
                    Permissions::ATTACH_FILES
                })
                .union(if m.pins {
                    Permissions::MANAGE_MESSAGES
                } else {
                    Permissions::NONE
                });
            self.may_send(community, session, m.channel, now).await
                && (needs.is_empty()
                    || community
                        .channel_permissions(&session.identity, m.channel, now)
                        .await
                        .contains(needs))
        }
    }

    /// Stores `m` from `sender`, spending `paid` with it, and announces
    /// it to its channel's readers.
    #[allow(clippy::too_many_arguments)]
    async fn store(
        &self,
        community: &CommunityService,
        sender: Sender<'_>,
        sender_device: &[u8],
        uploaders: &[[u8; 32]],
        paid: Option<crate::sealed::Paid>,
        m: &pb::SendMessage,
        now: u64,
    ) -> Result<(pb::MessageAccepted, MayMention), Failure> {
        let files = &m.attachments;
        let marks = match sender {
            Sender::Signed(session) if community.is_conversation() && !files.is_empty() => {
                Some(self.shares.uploaders.marks(&session.identity).await)
            }
            _ => None,
        };
        let _turn = self.turn(community).await;
        // Shared with other senders, exclusive of a commit to the group in
        // any process, until the message is stored.
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let Some(group) = community.group_of(m.channel) else {
            return Err(group_behind().into());
        };
        let row = sqlx::query(
            "SELECT epoch, head_sequence, start_epoch FROM groups WHERE space = $2 AND channel = $1 FOR SHARE",
        )
        .bind(i(group))
        .bind(sp(community))
        .fetch_optional(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        let Some(row) = row else {
            return Err(group_behind().into());
        };
        let (group_epoch, head, start) = (u(row.get(0)), u(row.get(1)), u(row.get(2)));
        if community.group(group).is_some_and(|g| head < g.newest) {
            return Err(group_behind().into());
        }
        // The channel's epoch, in the segment the group's commits started
        // for it; none yet in this group (a move not committed) is behind.
        let epoch = match current_segment(&mut tx, sp(community), m.channel).await? {
            Some((channel_start, g, group_start))
                if g == group
                    && group_start >= start
                    && (community.shares_groups() || channel_start == group_start) =>
            {
                channel_start + group_epoch.saturating_sub(group_start)
            }
            _ => return Err(group_behind().into()),
        };
        if m.epoch != epoch {
            return Err(stale_epoch(epoch).into());
        }
        // A repeat is answered from the stored message and costs nothing;
        // anything else is charged once stored with its files, and a refused
        // charge rolls the row back.
        if let Some(accepted) = self.sent_before(community, sender_device, m).await? {
            return Ok((accepted, MayMention::NoOne));
        }
        // After a sealed sender's tokens, so only a reader is told.
        if matches!(sender, Sender::Sealed(_))
            && let Some(accepted) = deleted_before(&mut tx, sp(community), m).await?
        {
            return Ok((accepted, MayMention::NoOne));
        }
        // A relayed webhook post isn't the relaying member's own words.
        if let Sender::Signed(session) = sender
            && !m.control
            && !m.pins
            && m.webhook_post == 0
            && m.deletes.is_empty()
        {
            slow_mode(&mut tx, community, session, m.channel, now).await?;
        }
        if m.thread != 0 {
            // A root: a top-level text of this channel, held while this
            // message is stored; a deletion locks it first (delete_message),
            // so it waits for this reply and deletes it too.
            let root: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM messages
                 WHERE space = $1 AND channel = $2 AND id = $3
                   AND thread = 0 AND NOT control AND NOT pins
                 FOR SHARE",
            )
            .bind(sp(community))
            .bind(i(m.channel))
            .bind(i(m.thread))
            .fetch_optional(&mut *tx)
            .await
            .map_err(ServerError::from)?;
            if root.is_none() {
                return Err(ApiError::new(ErrorCode::NotFound, "That thread is gone.").into());
            }
        }
        if m.webhook_post != 0 {
            use crate::webhooks::Relay;
            let Sender::Signed(session) = sender else {
                return Err(crate::sealed::signed_in_only().into());
            };
            match crate::webhooks::check(
                &mut tx,
                community,
                &session.identity,
                m.webhook_post,
                m.channel,
                now,
            )
            .await?
            {
                Relay::Ok => crate::webhooks::take(&mut tx, m.webhook_post).await?,
                Relay::Gone => {
                    return Err(ApiError::new(
                        ErrorCode::AlreadyDone,
                        "That webhook post was already posted, or it expired.",
                    )
                    .into());
                }
                Relay::Refused => return Err(ApiError::not_permitted().into()),
            }
        }
        let (mut freed, mut lost, mut takes_back) = (Vec::new(), false, false);
        let deleted = if m.deletes.is_empty() {
            Vec::new()
        } else {
            // A sender held back from sending gets a message through only
            // for one it takes back, counted by this transaction: two at
            // once for the same message wait for each other, and the second
            // takes nothing back.
            let devices: Vec<Vec<u8>> = match sender {
                Sender::Signed(session) => community
                    .member_devices(&session.identity)
                    .await
                    .iter()
                    .map(|d| d.as_bytes().to_vec())
                    .collect(),
                Sender::Sealed(_) => Vec::new(),
            };
            let own = match sender {
                Sender::Signed(session) => Own::Devices {
                    listed: &devices,
                    this: session.device.as_bytes(),
                },
                Sender::Sealed(_) => Own::Sealed,
            };
            let gone = delete_own(&mut tx, sp(community), i(m.channel), &m.deletes, own).await?;
            lost = gone.lost;
            takes_back = gone.now > 0 || lost;
            // One of what a failover lost shows as little as a control
            // message, for which reading is enough too.
            if gone.now == 0 && !lost {
                match (sender, &paid) {
                    (Sender::Signed(session), _) => {
                        if !self.may_send(community, session, m.channel, now).await {
                            return Err(ApiError::not_permitted().into());
                        }
                        slow_mode(&mut tx, community, session, m.channel, now).await?;
                    }
                    (Sender::Sealed(_), Some(p))
                        if p.class == moose_crypto::tokens::Class::Send => {}
                    (Sender::Sealed(_), _) => return Err(nothing_deleted().into()),
                }
            }
            freed = gone.files;
            gone.ids
        };
        let ordinary = !m.control && !m.pins && m.deletes.is_empty();
        // A library keeps what is published: no timer there.
        let library = community.is_library(m.channel).await;
        // A library's files come a release set at a time, and only there.
        if (library && !files.is_empty()) || (!library && !m.set.is_empty()) {
            return Err(ApiError::malformed().into());
        }
        if ordinary
            && !library
            && m.disappears_after.is_none()
            && disappear_here(&mut tx, community, now).await?
        {
            drop(tx);
            if m.webhook_post != 0
                && let Sender::Signed(session) = sender
            {
                self.give_up_post(community, &session.device, m.webhook_post, now)
                    .await?;
            }
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "Messages here disappear. Update Moose to write here.",
            )
            .into());
        }
        let slow = community.slowmode_on(m.channel).await;
        // Slow mode goes by the last text's row, which stays as long as it
        // can count.
        let least = if slow {
            moose_log::community::MAX_SLOWMODE_SECONDS
        } else {
            0
        };
        let expires_at = m
            .disappears_after
            .filter(|after| ordinary && !library && *after > 0)
            .and_then(|after| crate::expiry::expires_at(now, after.max(least)));
        // From here on a conversation's message, and a community's control
        // message, is stored and passed on without its sender.
        let nameless = if community.is_conversation() {
            !keeps_sender(slow, ordinary, &m.delete_tag)
        } else {
            m.control
        };
        let stored_device = if nameless { &[] } else { sender_device };
        // A community's text sent signed in, where nothing asks to see who
        // sent it for longer, keeps its sender for a week. A deletion is
        // stored as a text is. One with no tag keeps it: nothing else would
        // show whose it is.
        let sender_until = match sender {
            Sender::Signed(session)
                if !community.is_conversation()
                    && !(m.control || m.pins || m.webhook_post != 0)
                    && (m.delete_tag.len() == 32 || !m.deletes.is_empty())
                    && !community.is_bot(&session.identity).await
                    && !community.keeps_senders(m.channel).await =>
            {
                Some(i(now + senders::SENDER_SECONDS))
            }
            _ => None,
        };
        let send_id =
            control_id(community, sender_device, m).or_else(|| stored_send_id(stored_device, m));
        let row: Option<(i64, String)> = sqlx::query_as(
            "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control, send_id, thread, pins, delete_tag, deletes, expires_at, headline, sender_until)
             VALUES ($7, $1, $2, $3, $4, $5, $6, $8, $9, $10, $11, $12, $13, $14, $15)
             ON CONFLICT (space, sender_device, send_id) WHERE send_id IS NOT NULL DO NOTHING
             RETURNING id, pg_current_xact_id()::text",
        )
        .bind(i(m.channel))
        .bind(stored_device)
        .bind(i(epoch))
        .bind(&m.envelope)
        .bind(i(now))
        .bind(m.control)
        .bind(sp(community))
        .bind(send_id)
        .bind(i(m.thread))
        .bind(m.pins)
        .bind((!m.delete_tag.is_empty()).then_some(m.delete_tag.as_slice()))
        .bind(stored_deletes(&m.deletes))
        .bind(expires_at)
        .bind(m.headline)
        .bind(sender_until)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        let Some((id, stamp)) = row else {
            // An earlier try of it was stored meanwhile, by another process.
            drop(tx);
            let before = self.sent_before(community, sender_device, m).await?;
            let vanished = || ServerError::Corrupt("a repeated message vanished".into());
            return Ok((before.ok_or_else(vanished)?, MayMention::NoOne));
        };
        // Was it the newest until now, it stayed.
        if let Some(newest) = deleted.iter().max() {
            clear_deleted(&mut tx, sp(community), i(*newest))
                .await
                .map_err(ServerError::from)?;
        }
        let mut sending = None;
        if !files.is_empty() {
            let bytes = crate::media::Media::attach(
                &mut tx,
                community.space(),
                m.channel,
                uploaders,
                files,
                id,
                now,
                marks.as_ref(),
                sender_until.is_some(),
            )
            .await?;
            if let Sender::Signed(session) = sender
                && community.is_conversation()
            {
                sending = Some(self.shares.sending(&session.identity, bytes));
            }
        }
        if !m.set.is_empty() {
            let Sender::Signed(session) = sender else {
                return Err(crate::sealed::signed_in_only().into());
            };
            let published =
                crate::media::sets::publish(&mut tx, community, session, m, id, now).await?;
            sqlx::query(
                "UPDATE messages SET release = $3, adds_files = $4 WHERE space = $1 AND id = $2",
            )
            .bind(sp(community))
            .bind(id)
            .bind(published.release)
            .bind(published.adds_files)
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        }
        match (sender, &paid) {
            (Sender::Signed(session), _) => {
                if (m.control || lost) && community.timed_out(&session.identity, now).await {
                    self.charge_timed_out(session, m.envelope.len())?;
                }
                // A deletion that takes nothing back is stored as a text is.
                let counted = !(m.control || m.pins || takes_back || m.webhook_post != 0)
                    && !community.is_conversation()
                    && !community.is_bot(&session.identity).await;
                self.charge_text(community, session, m, counted, now)
                    .await?;
            }
            (Sender::Sealed(_), Some(paid)) => paid.spend(&mut tx).await?,
            (Sender::Sealed(_), None) => {
                return Err(
                    ServerError::Corrupt("a sealed message without its tokens".into()).into(),
                );
            }
        }
        let stored = pb::StoredMessage {
            id: u(id),
            channel: m.channel,
            sender_device: stored_device.to_vec(),
            epoch,
            envelope: m.envelope.clone(),
            server_time: now,
            control: m.control,
            thread: m.thread,
            pins: m.pins,
            replies: 0,
            last_reply_at: 0,
            last_reply: 0,
            deletion: !m.deletes.is_empty(),
            deleted_hash: Vec::new(),
            headline: m.headline,
        };
        let after = After {
            events: self.events.clone(),
            deleted: (!deleted.is_empty()).then(|| self.deleted.clone()),
            community: community.handle(),
            sending: sending.map(|s| (s, expires_at)),
            freed: match sender {
                Sender::Signed(session) if !freed.is_empty() => {
                    Some((self.shares.clone(), session.identity, freed))
                }
                _ => None,
            },
            message: stored,
            now,
        };
        let there = Row::Message {
            space: sp(community),
            id,
        };
        let committed = tx.commit().await;
        self.once_stored(committed, Stamp::given(stamp), there, after.told())
            .await?;
        if lost {
            return Err(crate::takeovers::was_lost().into());
        }
        let accepted = pb::MessageAccepted {
            id: u(id),
            server_time: now,
            deleted,
        };
        Ok((accepted, paid.map(|p| p.mentions).unwrap_or_default()))
    }

    /// Runs `tell` once `there`, which `stamp`'s transaction stores, is
    /// stored: that `committed` failed doesn't say that it isn't, as the
    /// database's answer may have been lost, or the commit be yet to be read.
    /// Where it can't say at once, it is asked on, and the sender is told of
    /// the failure: their next try is answered as a repeat, which nobody else
    /// would hear of.
    async fn once_stored(
        &self,
        committed: Result<(), sqlx::Error>,
        stamp: Stamp,
        there: Row,
        tell: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), ServerError> {
        let Err(lost) = committed else {
            tell.await;
            return Ok(());
        };
        match there.stored(&stamp, &self.pool).await {
            Ok(Some(true)) => {
                tell.await;
                return Ok(());
            }
            Ok(Some(false)) => {}
            Ok(None) | Err(_) => {
                let pool = self.pool.clone();
                tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(told::ASKED_EVERY).await;
                        match there.stored(&stamp, &pool).await {
                            Ok(Some(true)) => return tell.await,
                            Ok(Some(false)) => return,
                            Ok(None) | Err(_) => {}
                        }
                    }
                });
            }
        }
        Err(lost.into())
    }

    /// The acceptance of the message already stored here with `m`'s send id
    /// by this device (empty where `m` is sealed) or with no sender, if any:
    /// a message sent sealed, its answer lost, may come again signed, and a
    /// conversation's is stored without its sender ([`keeps_sender`]).
    /// A sealed one is by the same sender, which the deletion tag shows
    /// ([`stored_send_id`]), or was stored before there were tags: an app
    /// updated between two tries sends the second with one. One a 0.6 app
    /// posted here has no tag, and an app that took it over from 0.6 sends
    /// it again with none, which finds that form and only that one: a
    /// tagless row says nothing of who sent it, so a text with a tag never
    /// takes one for its own. The sender's own signed row comes first. A
    /// community's control message is found by its device's own form
    /// ([`control_send_id`]) too.
    async fn sent_before(
        &self,
        community: &CommunityService,
        sender_device: &[u8],
        m: &pb::SendMessage,
    ) -> Result<Option<pb::MessageAccepted>, Failure> {
        let Some(sealed) = stored_send_id(&[], m) else {
            return Ok(None);
        };
        let row = sqlx::query(
            "SELECT id, server_time, deleted_hash IS NOT NULL FROM messages
             WHERE space = $1 AND ((sender_device = $2 AND send_id = $3)
                 OR (sender_device = '' AND send_id IN ($3, $4, $5)))
             ORDER BY CASE WHEN sender_device <> '' THEN 0 WHEN send_id = $3 THEN 2 ELSE 1 END
             LIMIT 1",
        )
        .bind(sp(community))
        .bind(sender_device)
        .bind(m.send_id.as_slice())
        .bind(sealed)
        .bind(control_id(community, sender_device, m))
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let Some(row) = row else {
            return Ok(None);
        };
        // A deletion answered again tells what is gone now.
        let mut deleted = Vec::new();
        if row.get::<bool, _>(2) {
            deleted.push(u(row.get(0)));
        }
        if !m.deletes.is_empty() {
            let ids: Vec<i64> = m.deletes.iter().map(|d| i(d.id)).collect();
            let left: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM messages WHERE space = $1 AND id = ANY($2) AND deleted_hash IS NULL",
            )
            .bind(sp(community))
            .bind(&ids)
            .fetch_all(&self.pool)
            .await
            .map_err(ServerError::from)?;
            deleted = ids
                .into_iter()
                .filter(|id| !left.contains(id))
                .map(u)
                .collect();
            // Refused the first time too, though it was stored.
            let tags = m.deletes.iter();
            let tags: Vec<Vec<u8>> = tags
                .map(|d| moose_log::deletion::tag(&d.secret).to_vec())
                .collect();
            let lost: i64 = sqlx::query_scalar(concat!(
                "SELECT count(*) FROM unnest($3::bytea[]) AS t(tag)
                 WHERE EXISTS (SELECT 1 FROM deleted_sends WHERE space = $1 AND mark = ",
                crate::aside::lost_mark!("$2::bigint", "t.tag"),
                ")"
            ))
            .bind(sp(community))
            .bind(i(m.channel))
            .bind(&tags)
            .fetch_one(&self.pool)
            .await
            .map_err(ServerError::from)?;
            if lost == tags.len() as i64 {
                return Err(crate::takeovers::was_lost().into());
            }
        }
        Ok(Some(pb::MessageAccepted {
            id: u(row.get(0)),
            server_time: u(row.get(1)),
            deleted,
        }))
    }

    /// Messages before `before`, newest first: of the channel itself, one
    /// thread, its pin lists, the ids asked for, or the headlines of several
    /// threads, as `h` says; or its deletions, in any thread, after `after`,
    /// oldest first. Each carries the count and newest time of the replies in
    /// the thread it roots. By activity, a page is found first
    /// ([`Self::last_answered`]).
    pub async fn history(
        &self,
        community: &CommunityService,
        session: &Session,
        h: &pb::GetHistory,
    ) -> Result<pb::Messages, Failure> {
        if h.ids.len() > MAX_HISTORY_IDS || h.headlines_of.len() > MAX_HISTORY_IDS {
            return Err(ApiError::malformed().into());
        }
        if !community.is_reader(h.channel, &session.device) {
            return Err(ApiError::not_permitted().into());
        }
        let before = if h.before == 0 { i64::MAX } else { i(h.before) };
        // The roots of the threads whose headlines are asked for stand where
        // the ids would: every other filter is then ignored.
        let headlines = !h.headlines_of.is_empty();
        let named = if headlines { &h.headlines_of } else { &h.ids };
        let mut ids: Vec<i64> = named.iter().map(|&id| i(id)).collect();
        let mut next = 0;
        if h.by_activity && !headlines {
            (ids, next) = self
                .last_answered(community, i(h.channel), before, page_limit(h.limit))
                .await?;
            if ids.is_empty() {
                return Ok(pb::Messages {
                    next,
                    ..Default::default()
                });
            }
        }
        // One plain filter per mode, so each reads its own index: the ids
        // asked for (`before` ignored), the deletions, the pin lists, one thread (`thread
        // <> 0` lets the planner read the partial index), the headlines of
        // several (their own partial index), or the channel.
        // The rows with keys have an index of their own.
        // Replies are counted from the partial index of messages in
        // threads, which stays small however many top-level messages
        // there are.
        macro_rules! history_sql {
            ($($filter:tt)+) => {
                concat!(
                    "SELECT m.id, m.sender_device, m.epoch,
                            CASE WHEN m.deleted_hash IS NULL THEN m.envelope ELSE '' END,
                            m.server_time, m.control, m.thread, m.pins, r.replies, r.last_reply_at,
                            m.deletes IS NOT NULL, m.deleted_hash, r.last_reply, m.headline
                     FROM messages m
                     LEFT JOIN LATERAL (
                         SELECT count(*) AS replies, max(t.server_time) AS last_reply_at,
                                max(t.id) AS last_reply
                         FROM messages t
                         WHERE t.space = m.space AND t.channel = m.channel
                           AND t.thread = m.id AND t.thread <> 0
                           AND t.deletes IS NULL AND t.deleted_hash IS NULL AND NOT t.headline
                     ) r ON m.thread = 0
                     WHERE m.space = $4 AND m.channel = $1
                       AND (m.deleted_hash IS NULL OR ($7 AND r.replies > 0)) AND ",
                    $($filter)+,
                    " LIMIT $3"
                )
            };
        }
        // Asked for without the rows that carry keys, or for those alone.
        let apart = h.control() != pb::ControlRows::With;
        macro_rules! page_sql {
            ($filter:literal) => {
                match h.control() {
                    pb::ControlRows::With => history_sql!($filter, " ORDER BY m.id DESC"),
                    pb::ControlRows::Without => {
                        history_sql!($filter, " AND NOT m.control ORDER BY m.id DESC")
                    }
                    pb::ControlRows::Only => {
                        history_sql!($filter, " AND m.control ORDER BY m.id DESC")
                    }
                }
            };
        }
        let mut control_apart = false;
        let before = if h.deletions && !headlines {
            i(h.after)
        } else {
            before
        };
        let query = if headlines {
            history_sql!(
                "m.headline AND m.thread = ANY($5) AND m.thread <> 0 AND m.id < $2
                 ORDER BY m.id DESC"
            )
        } else if h.by_activity {
            history_sql!(
                "m.id = ANY($5) AND m.thread = 0
                 ORDER BY greatest(m.id, r.last_reply) DESC"
            )
        } else if h.deletions {
            // Ascending, so a device reads on from where it left off.
            history_sql!("m.deletes IS NOT NULL AND m.id > $2 ORDER BY m.id")
        } else if !ids.is_empty() {
            history_sql!("m.id = ANY($5) ORDER BY m.id DESC")
        } else if h.pins {
            history_sql!("m.pins AND m.id < $2 ORDER BY m.id DESC")
        } else if h.thread != 0 {
            control_apart = apart;
            page_sql!("m.thread = $6 AND m.thread <> 0 AND m.id < $2")
        } else {
            control_apart = apart;
            page_sql!("m.thread = 0 AND NOT m.pins AND m.id < $2")
        };
        let rows = sqlx::query(query)
            .bind(i(h.channel))
            .bind(before)
            .bind(i64::from(page_limit(h.limit)))
            .bind(sp(community))
            .bind(&ids)
            .bind(i(h.thread))
            .bind(h.deleted_roots)
            .fetch_all(&self.pool)
            .await
            .map_err(ServerError::from)?;
        Ok(pb::Messages {
            messages: rows
                .iter()
                .map(|r| pb::StoredMessage {
                    id: u(r.get(0)),
                    channel: h.channel,
                    sender_device: r.get(1),
                    epoch: u(r.get(2)),
                    envelope: r.get(3),
                    server_time: u(r.get(4)),
                    control: r.get(5),
                    thread: u(r.get(6)),
                    pins: r.get(7),
                    replies: r
                        .get::<Option<i64>, _>(8)
                        .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
                    last_reply_at: r.get::<Option<i64>, _>(9).map_or(0, u),
                    deletion: r.get(10),
                    deleted_hash: r.get::<Option<Vec<u8>>, _>(11).unwrap_or_default(),
                    last_reply: r.get::<Option<i64>, _>(12).map_or(0, u),
                    headline: r.get(13),
                })
                .collect(),
            control_apart,
            next,
        })
    }

    /// The messages outside threads that were last answered, or sent where
    /// they weren't, before message `before`: up to `count`, the latest
    /// first, and where to go on (0: nowhere). Headlines answer nothing. It
    /// looks through [`LOOKED_THROUGH`] messages at most: a long thread lies
    /// between the posts, whose later replies stand for all before them.
    async fn last_answered(
        &self,
        community: &CommunityService,
        channel: i64,
        before: i64,
        count: u32,
    ) -> Result<(Vec<i64>, u64), Failure> {
        let rows = sqlx::query(
            "WITH seen AS (
                 SELECT id, CASE WHEN thread <> 0 THEN thread ELSE id END AS root,
                        NOT control AND NOT pins AND NOT headline
                            AND deletes IS NULL AND deleted_hash IS NULL AS counts
                 FROM messages
                 WHERE space = $1 AND channel = $2 AND id < $3
                 ORDER BY id DESC LIMIT $4
             )
             SELECT s.id, s.root FROM seen s
             WHERE s.counts AND NOT EXISTS (
                 SELECT 1 FROM messages n
                 WHERE n.space = $1 AND n.channel = $2 AND n.thread = s.root AND n.thread <> 0
                   AND n.id > s.id AND NOT n.headline
                   AND n.deletes IS NULL AND n.deleted_hash IS NULL)
             UNION ALL
             SELECT min(id), NULL FROM seen HAVING count(*) = $4
             ORDER BY 1 DESC LIMIT $5",
        )
        .bind(sp(community))
        .bind(channel)
        .bind(before)
        .bind(LOOKED_THROUGH)
        .bind(i64::from(count) + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let found: Vec<(i64, i64)> = rows
            .iter()
            .filter_map(|r| Some((r.get(0), r.get::<Option<i64>, _>(1)?)))
            .collect();
        let page = found.len().min(count as usize);
        let next = if found.len() > page {
            found[page - 1].0
        } else {
            // The end of what was looked through, where there may be more.
            rows.iter()
                .find(|r| r.get::<Option<i64>, _>(1).is_none())
                .map_or(0, |r| r.get(0))
        };
        Ok((
            found[..page].iter().map(|(_, root)| *root).collect(),
            u(next),
        ))
    }

    /// Lets one reader claim the answer to a keyring request.
    pub async fn claim_keyring_request(
        &self,
        community: &CommunityService,
        session: &Session,
        k: &pb::ClaimKeyringRequest,
    ) -> Result<(), Failure> {
        if !community.is_reader(k.channel, &session.device) {
            return Err(ApiError::not_permitted().into());
        }
        let in_channel: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM messages WHERE id = $1 AND space = $3 AND channel = $2 AND control",
        )
        .bind(i(k.message_id))
        .bind(i(k.channel))
        .bind(sp(community))
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        if in_channel.is_none() {
            return Err(not_found("such message").into());
        }
        // A claim stands for 5 minutes, so a device that goes away after
        // claiming doesn't leave the request unanswered. It holds a mark made
        // with a key in Valkey's memory alone, so that no copy of the
        // database says who answers; once that key is gone, a claim is
        // nobody's until it ends.
        let device = self.shares.uploaders.marks(&session.device).await;
        let claimed: Option<Vec<u8>> = sqlx::query_scalar(
            "INSERT INTO keyring_answers (space, message_id, device_key) VALUES ($4, $1, $2)
             ON CONFLICT (space, message_id) DO UPDATE SET device_key = EXCLUDED.device_key, claimed_at = now()
             WHERE keyring_answers.device_key = ANY($5)
                OR keyring_answers.claimed_at < now() - make_interval(mins => $3)
             RETURNING device_key",
        )
        .bind(i(k.message_id))
        .bind(device.newest())
        .bind(KEYRING_CLAIM_MINUTES)
        .bind(sp(community))
        .bind(&device.theirs)
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        if claimed.is_none() {
            return Err(ApiError::new(
                ErrorCode::AlreadyDone,
                "Another device is already answering this.",
            )
            .into());
        }
        self.claimed.notify_one();
        Ok(())
    }

    /// Drops what goes by its age alone, whichever space it is of.
    async fn expire_by_age(&self) -> Result<(), ServerError> {
        sqlx::query(
            "DELETE FROM group_commits WHERE created_at < now() - make_interval(days => $1)",
        )
        .bind(COMMIT_DAYS)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            // By the day they were claimed on, so one more than the commits.
            "DELETE FROM claimed_key_packages
             WHERE claimed_at < now() - make_interval(days => $1 + 1)",
        )
        .bind(COMMIT_DAYS)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "DELETE FROM deleted_sends WHERE deleted_at < now() - make_interval(days => $1)",
        )
        .bind(DELETED_SENDS_DAYS)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Drops commits older than 30 days, of every space, messages older than
    /// the community's retention, what belonged to deleted channels, and the
    /// key packages of devices no member lists.
    pub async fn expire(&self, community: &CommunityService) -> Result<(), ServerError> {
        let now = crate::gateway::now_seconds();
        // Set ahead by mistake, the clock would have all of them gone. A
        // community's own limit is counted on as disappearing messages are.
        let (likely, sure) = (self.clock.is_likely(now), self.clock.is_sure(now));
        // Once an hour, not once for each conversation too.
        if sure && !community.is_conversation() {
            self.expire_by_age().await?;
        }
        let days = community.retention_days().await;
        // What is in a library is kept, however old.
        let libraries = community.library_ids().await;
        let libraries: Vec<i64> = libraries.into_iter().map(i).collect();
        // Channels are numbered by the entry that created them, so one
        // created while this runs has an id above `head` and is never taken
        // for deleted. No group started after the names are read is taken
        // for gone either: it was committed under a later head.
        let (channels, head) = community.channel_ids().await;
        let channels: Vec<i64> = channels.into_iter().map(i).collect();
        let (groups, groups_head) = community.groups().await;
        let names: Vec<i64> = groups.into_iter().map(|(name, _)| i(name)).collect();
        // One connection for all of it: the pool asks each whether it still
        // works before it is used and after, and thousands of conversations
        // take their turn here.
        let mut conn = self.pool.acquire().await?;
        if likely && days > 0 {
            let cutoff = now.saturating_sub(u64::from(days) * 86_400);
            let goes = "m.server_time < $2 AND NOT m.headline";
            keep_newest(&mut conn, sp(community), goes, i(cutoff), &libraries).await?;
            // A thread's root stays while a reply in it is within
            // retention, so the thread still shows. Headlines are no replies.
            sqlx::query(
                "DELETE FROM messages m WHERE m.space = $2 AND m.server_time < $1
                 AND m.id <> (SELECT max(id) FROM messages WHERE space = $2)
                 AND abs(m.channel) <> ALL($3)
                 AND NOT m.headline
                 AND NOT (m.thread = 0 AND EXISTS (
                     SELECT 1 FROM messages r
                     WHERE r.space = m.space AND r.channel = m.channel
                       AND r.thread = abs(m.id) AND r.thread <> 0 AND NOT r.headline
                       AND r.server_time >= $1))",
            )
            .bind(i(cutoff))
            .bind(sp(community))
            .bind(&libraries)
            .execute(&mut *conn)
            .await?;
            // A headline stays as long as its root, so it goes after it. A
            // copy may hold either of the two set aside, under the negated
            // channel (aside.rs).
            macro_rules! root_gone {
                () => {
                    "m.headline AND NOT EXISTS (
                         SELECT 1 FROM messages r
                         WHERE r.space = m.space AND r.id IN (m.thread, -m.thread)
                           AND r.channel IN (m.channel, -m.channel))"
                };
            }
            let goes = concat!("m.server_time < $2 AND ", root_gone!());
            keep_newest(&mut conn, sp(community), goes, i(cutoff), &libraries).await?;
            sqlx::query(concat!(
                "DELETE FROM messages m WHERE m.space = $2 AND m.server_time < $1
                 AND m.id <> (SELECT max(id) FROM messages WHERE space = $2)
                 AND abs(m.channel) <> ALL($3) AND ",
                root_gone!()
            ))
            .bind(i(cutoff))
            .bind(sp(community))
            .bind(&libraries)
            .execute(&mut *conn)
            .await?;
        }
        if sure {
            sqlx::query(
                "DELETE FROM messages WHERE space = $1 AND id < 0
                   AND aside_at < now() - make_interval(days => $2)",
            )
            .bind(sp(community))
            .bind(crate::aside::KEPT_DAYS)
            .execute(&mut *conn)
            .await?;
        }
        // Every text channel that ever held a message has segments, so the
        // deleted ones are found there rather than by scanning messages.
        let gone: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT channel FROM group_segments
             WHERE space = $3 AND channel <> ALL($1) AND channel <= $2",
        )
        .bind(&channels)
        .bind(i(head))
        .bind(sp(community))
        .fetch_all(&mut *conn)
        .await?;
        if !gone.is_empty() {
            keep_newest(&mut conn, sp(community), "m.channel = ANY($2)", &gone, &[]).await?;
            for delete in [
                "DELETE FROM messages
                 WHERE space = $2 AND (channel = ANY($1) OR (id < 0 AND -channel = ANY($1)))
                   AND id <> (SELECT max(id) FROM messages WHERE space = $2)",
                "DELETE FROM group_segments WHERE space = $2 AND channel = ANY($1)",
                "DELETE FROM file_sets WHERE space = $2 AND channel = ANY($1)",
            ] {
                sqlx::query(delete)
                    .bind(&gone)
                    .bind(sp(community))
                    .execute(&mut *conn)
                    .await?;
            }
        }
        let any_deleted: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND deleted_hash IS NOT NULL)",
        )
        .bind(sp(community))
        .fetch_one(&mut *conn)
        .await?;
        if any_deleted {
            clear_deleted(&mut conn, sp(community), 0).await?;
        }
        // A group's commits go once no channel belongs to it (deleting the
        // channel it is named by alone keeps them) and no channel's current
        // segment is still in it. Its row stays, so a group given the same
        // name later starts at the epoch this one reached and never reuses
        // an MLS group id.
        sqlx::query(
            "DELETE FROM group_commits c USING groups g
             WHERE c.space = g.space AND c.channel = g.channel
             AND g.space = $3 AND g.channel <> ALL($1) AND g.head_sequence <= $2
             AND NOT EXISTS (SELECT 1 FROM group_segments s WHERE s.space = g.space
                             AND s.group_name = g.channel AND s.ended_at_head IS NULL)",
        )
        .bind(&names)
        .bind(i(groups_head))
        .bind(sp(community))
        .execute(&mut *conn)
        .await?;
        // Once its holder may take it again too.
        let lapsed = crate::gateway::now_seconds().saturating_sub(COMMIT_LEASE_SECONDS);
        sqlx::query("DELETE FROM commit_leases WHERE space = $1 AND expires_at < $2")
            .bind(sp(community))
            .bind(i(lapsed))
            .execute(&mut *conn)
            .await?;
        for delete in [
            "DELETE FROM commit_pace
             WHERE space = $1
                 AND greatest(full_at, following_full_at, faults_full_at, complaints_full_at) < now()",
            "DELETE FROM commit_senders WHERE space = $1 AND sent_at < now() - interval '7 days'",
        ] {
            sqlx::query(delete)
                .bind(sp(community))
                .execute(&mut *conn)
                .await?;
        }
        // Under the community's read lock, so a device whose member joins
        // meanwhile keeps the packages it publishes. A device publishes once
        // a connection: one still connected connects again, so that it does
        // if its member comes back by another device. As no member, it
        // publishes none here, and the next sweep leaves it alone.
        let its = &mut conn;
        let swept = community
            .with_member_devices(|devices| async move {
                // One package a device comes back: a device may hold a hundred
                // more, 16 KiB each.
                sqlx::query_scalar::<_, Vec<u8>>(
                    "WITH swept AS
                       (DELETE FROM key_packages WHERE space = $2
                          AND device_key NOT IN (SELECT unnest($1))
                        RETURNING package, last_resort)
                     SELECT package FROM swept WHERE last_resort",
                )
                .bind(devices)
                .bind(sp(community))
                .fetch_all(&mut **its)
                .await
            })
            .await?;
        drop(conn);
        for (n, package) in swept.iter().enumerate() {
            // A connection that falls behind on these closes too: after many
            // left at once, they are told in turns.
            if n > 0 && n % SWEPT_AT_ONCE == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            if let Some((identity, device)) = moose_mls_wire::encryption::key_package_owner(package)
            {
                self.events
                    .devices_rejoined(community.space(), identity, vec![device]);
            }
        }
        Ok(())
    }
}

/// `deletes` as a deletion message keeps it, for the copies made of it;
/// None for any other message.
pub(crate) fn stored_deletes(deletes: &[pb::Deletion]) -> Option<Vec<u8>> {
    use moose_proto::Message as _;
    (!deletes.is_empty()).then(|| {
        pb::Deletions {
            deletions: deletes.to_vec(),
        }
        .encode_to_vec()
    })
}

/// Refuses a text message while the channel's slow mode holds its member
/// back: until the channel's interval has passed since the last text, or
/// deletion of one, any of their devices stored there (a text deleted is no
/// longer there to count, so its deletion does). Serialised per member and channel until
/// `tx` ends, so two sends at once can't both pass.
async fn slow_mode(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    community: &CommunityService,
    session: &Session,
    channel: u64,
    now: u64,
) -> Result<(), Failure> {
    let member = &session.identity;
    // Asked as if they had just sent: the channel's whole interval, or zero
    // where slow mode is off for them, which spares the query.
    let interval = community.slowmode_wait(member, channel, now, now).await;
    if interval == 0 {
        return Ok(());
    }
    let key = format!(
        "slowmode {} {channel} {}",
        community.space(),
        URL_SAFE_NO_PAD.encode(member.as_bytes())
    );
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(key)
        .execute(&mut **tx)
        .await
        .map_err(ServerError::from)?;
    let devices: Vec<Vec<u8>> = community
        .member_devices(member)
        .await
        .iter()
        .map(|d| d.as_bytes().to_vec())
        .collect();
    let last: Option<i64> = sqlx::query_scalar(
        // A text older than the interval holds nobody back. Without that
        // bound, PostgreSQL may read every message of the channel to find
        // the last text of a member who wrote long ago or never. One stored
        // later than now, before a clock was set back, would hide a later one.
        "SELECT max(server_time) FROM messages
         WHERE space = $1 AND channel = $2 AND sender_device = ANY($3)
           AND NOT control AND NOT pins AND server_time > $4 AND server_time <= $5",
    )
    .bind(sp(community))
    .bind(i(channel))
    .bind(&devices)
    .bind(i(now.saturating_sub(interval)))
    .bind(i(now))
    .fetch_one(&mut **tx)
    .await
    .map_err(ServerError::from)?;
    let Some(last) = last else {
        return Ok(());
    };
    let wait = community.slowmode_wait(member, channel, u(last), now).await;
    if wait > 0 {
        let mut refused = ApiError::new(
            ErrorCode::RateLimited,
            format!(
                "Slow mode is on here. You can send again {}.",
                wait::after(wait)
            ),
        );
        refused.slow_mode_seconds = u32::try_from(wait).unwrap_or(u32::MAX);
        return Err(refused.into());
    }
    Ok(())
}

/// Devices the sweep has connect again before it pauses: below the returns
/// a connection may fall behind on (`REVOKED_QUEUE` in bus.rs).
const SWEPT_AT_ONCE: usize = 100;

/// Deletes what delivery stored for `space`, in the caller's transaction.
pub(crate) async fn purge_space(
    tx: &mut sqlx::PgConnection,
    space: i64,
) -> Result<(), sqlx::Error> {
    for delete in [
        // First, as a set's row is taken before a message's.
        "DELETE FROM file_sets WHERE space = $1",
        "DELETE FROM messages WHERE space = $1",
        "DELETE FROM deleted_sends WHERE space = $1",
        "DELETE FROM groups WHERE space = $1",
        "DELETE FROM group_segments WHERE space = $1",
        "DELETE FROM commit_leases WHERE space = $1",
        "DELETE FROM commit_pace WHERE space = $1",
        "DELETE FROM commit_senders WHERE space = $1",
        "DELETE FROM key_packages WHERE space = $1",
    ] {
        sqlx::query(delete).bind(space).execute(&mut *tx).await?;
    }
    Ok(())
}

/// Refuses more packages than a device keeps, or any empty or oversized.
pub fn check_key_packages(packages: &[Vec<u8>], last_resort: &[u8]) -> Result<(), ApiError> {
    if packages.len() > MAX_KEY_PACKAGES as usize {
        return Err(too_large());
    }
    if packages
        .iter()
        .any(|p| p.is_empty() || p.len() > MAX_KEY_PACKAGE_BYTES)
        || last_resort.len() > MAX_KEY_PACKAGE_BYTES
    {
        return Err(ApiError::malformed());
    }
    Ok(())
}

/// The keys of other devices' last-resort packages ($1 is this one, $2 the
/// space) that are among $3, by their hashes. Written out as in the indexes of
/// migration 0410, which it goes by.
pub const PACKAGES_WITH_KEYS: &str =
    "SELECT sha256(substring(package from 11 for 1216)), sha256(substring(package from 1229 for 1216))
    FROM key_packages
    WHERE space = $2 AND last_resort AND device_key <> $1
      AND (sha256(substring(package from 11 for 1216)) = ANY($3)
           OR sha256(substring(package from 1229 for 1216)) = ANY($3))";

/// Stores `device`'s key packages, checked by [`check_key_packages`], in
/// `tx`, keeping its newest 100. A last-resort package starts a new set: it
/// replaces the one before, and the packages kept beside that one go. An
/// app sends one with each set it publishes, and may be running without
/// the state that holds the earlier sets' secrets. A device added by one of those can't open its welcome, and since the
/// group then holds it, no member adds it again.
pub async fn store_key_packages(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    space: u64,
    device: &PublicKey,
    packages: &[Vec<u8>],
    last_resort: &[u8],
) -> Result<(), sqlx::Error> {
    let device = device.as_bytes().as_slice();
    let space = i(space);
    // Whoever changes a group adds no two devices with the same key. Everybody
    // may see a last-resort package, so one with its keys, under another
    // device's name, would keep its device out of groups: it isn't kept.
    let keys = |package: &[u8]| {
        let keys = moose_mls_wire::encryption::key_package_keys(package);
        keys.map(|keys| keys.map(|key| Sha256::digest(key).to_vec()))
    };
    let all = packages.iter().map(Vec::as_slice).chain([last_resort]);
    let hashes: Vec<Vec<u8>> = all.filter_map(keys).flatten().collect();
    let taken: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(PACKAGES_WITH_KEYS)
        .bind(device)
        .bind(space)
        .bind(&hashes)
        .fetch_all(&mut **tx)
        .await?;
    let copied = |package: &[u8]| {
        !taken.is_empty()
            && keys(package).is_some_and(|keys| {
                let held = |key| taken.iter().any(|(init, leaf)| init == key || leaf == key);
                keys.iter().any(held)
            })
    };
    if !taken.is_empty() {
        tracing::warn!(
            space,
            "kept no key packages of a device that have another device's keys"
        );
    }
    let packages = packages.iter().filter(|p| !copied(p));
    let last_resort = if copied(last_resort) {
        &[]
    } else {
        last_resort
    };
    if !last_resort.is_empty() {
        sqlx::query(
            "DELETE FROM key_packages WHERE space = $2 AND device_key = $1 AND NOT last_resort",
        )
        .bind(device)
        .bind(space)
        .execute(&mut **tx)
        .await?;
    }
    for package in packages {
        sqlx::query("INSERT INTO key_packages (space, device_key, package) VALUES ($3, $1, $2)")
            .bind(device)
            .bind(package)
            .bind(space)
            .execute(&mut **tx)
            .await?;
    }
    if !last_resort.is_empty() {
        sqlx::query(
            "INSERT INTO key_packages (space, device_key, package, last_resort) VALUES ($3, $1, $2, true)
             ON CONFLICT (space, device_key, call) WHERE last_resort DO UPDATE SET package = EXCLUDED.package",
        )
        .bind(device)
        .bind(last_resort)
        .bind(space)
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query(
        "DELETE FROM key_packages WHERE space = $3 AND device_key = $1 AND NOT last_resort
           AND id NOT IN
           (SELECT id FROM key_packages WHERE space = $3 AND device_key = $1 AND NOT last_resort
            ORDER BY id DESC LIMIT $2)",
    )
    .bind(device)
    .bind(MAX_KEY_PACKAGES)
    .bind(space)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// What `space` holds of `device`'s packages for channel groups, as `Ready`
/// tells it: the last-resort one's reference and how many others. Nothing
/// when that can't be read, so the device publishes.
pub async fn key_packages_held(
    pool: &sqlx::PgPool,
    space: u64,
    device: &PublicKey,
) -> (Vec<u8>, u32) {
    let held: Result<(Option<Vec<u8>>, i64), _> = sqlx::query_as(
        "SELECT (array_agg(package) FILTER (WHERE last_resort))[1], count(*) FILTER (WHERE NOT last_resort)
         FROM key_packages WHERE space = $1 AND device_key = $2",
    )
    .bind(i(space))
    .bind(device.as_bytes().as_slice())
    .fetch_one(pool)
    .await;
    match held {
        Ok((last_resort, others)) => (
            last_resort
                .and_then(|p| moose_mls_wire::encryption::key_package_ref(&p))
                .unwrap_or_default(),
            u32::try_from(others).unwrap_or(u32::MAX),
        ),
        Err(e) => {
            tracing::warn!(error = %e, space, "could not count a device's key packages");
            (Vec::new(), 0)
        }
    }
}

/// Whether the asker's device may be in `channel`'s call now: a reader of a
/// channel with calls whose member has View Channel and Connect there.
async fn may_join_call(
    community: &CommunityService,
    session: &Session,
    channel: u64,
    now: u64,
) -> bool {
    community.is_reader(channel, &session.device)
        && community.is_call_channel(channel).await
        && crate::calls::entitled(
            community
                .channel_permissions(&session.identity, channel, now)
                .await,
        )
}

/// The group a fetch names, and a channel of it, if the asker reads its
/// channels.
fn fetch_target(
    community: &CommunityService,
    session: &Session,
    channel: u64,
    group: u64,
) -> Result<(u64, u64), Failure> {
    let refused = || Failure::from(ApiError::not_permitted());
    let group = named_group(community, channel, group).ok_or_else(refused)?;
    let view = community.group(group).ok_or_else(refused)?;
    if !view.readers.devices.contains_key(&session.device) {
        return Err(refused());
    }
    let channel = match view.channels.contains(&channel) {
        true => channel,
        false => *view.channels.first().ok_or_else(refused)?,
    };
    Ok((group, channel))
}
