//! What a copy sets aside because its conversation's new hub doesn't have it.
//!
//! That hub's word alone says so, and the copy may be the last place where a
//! message still is. So such messages stay in `messages`, with their id and
//! channel negated: whatever reads a channel, or goes on from the newest id,
//! passes over them, since their senders' apps send them again to the new hub
//! and they would stand twice, while deletions, times that are over, retention,
//! what a copy may hold and their files go by them as by any other. One sent
//! again is known by its send id, and takes the place of the one set aside as
//! it comes, so no two have the same. A week later, when the failover is final,
//! they are deleted (`delivery.rs`, `expire`), but those from before it that
//! nobody sends again (`aside_at` is null). Where this server becomes the
//! conversation's hub, they come back, but those that were deleted since. So
//! only a copy has any, and with the rest of it no more than a copy may hold.

use std::collections::HashMap;

use moose_proto::v1 as pb;
use sqlx::PgConnection;

use crate::community::Failure;
use crate::error::ServerError;

/// How long they are kept: until a failover is final (failover.rs).
pub(crate) const KEPT_DAYS: i32 = 7;

/// The mark in `deleted_sends` of a message its sender deleted by a number a
/// failover lost, in SQL, from its channel and deletion tag: the server that
/// takes such a deletion knows neither the message nor its send id.
macro_rules! lost_mark {
    ($channel:literal, $tag:literal) => {
        concat!(
            "sha256('moose.v1 lost-deletion'::bytea || int8send(",
            $channel,
            ") || ",
            $tag,
            ")"
        )
    };
}
pub(crate) use lost_mark;

/// Sets messages `ids` of copy `space` aside, to be deleted a week from now
/// where they are from `since` or later; before that, nobody's word deletes
/// them. Places of messages that are gone go.
pub(crate) async fn put(
    tx: &mut PgConnection,
    space: i64,
    ids: &[i64],
    since: i64,
) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }
    for sql in [
        "DELETE FROM reports WHERE space = $1 AND message = ANY($2)",
        "DELETE FROM keyring_answers WHERE space = $1 AND message_id = ANY($2)",
    ] {
        sqlx::query(sql)
            .bind(space)
            .bind(ids)
            .execute(&mut *tx)
            .await?;
    }
    // Two hubs may have given one id to two messages, and both be set aside:
    // the second takes a number of this server's own, which no message has.
    let taken: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, nextval('messages_id_seq') FROM messages m
         WHERE space = $1 AND id = ANY($2) AND id > 0 AND channel <> 0
           AND EXISTS (SELECT 1 FROM messages o WHERE o.space = $1 AND o.id = -m.id)",
    )
    .bind(space)
    .bind(ids)
    .fetch_all(&mut *tx)
    .await?;
    let (from, to): (Vec<i64>, Vec<i64>) = taken.into_iter().unzip();
    if !from.is_empty() {
        // The replies set aside already are to the first.
        sqlx::query(
            "UPDATE messages m SET thread = t.new
             FROM unnest($2::bigint[], $3::bigint[]) AS t (id, new)
             JOIN messages root ON root.space = $1 AND root.id = t.id
             WHERE m.space = $1 AND m.channel = root.channel AND m.thread = t.id AND m.thread <> 0
               AND m.id = ANY($4)",
        )
        .bind(space)
        .bind(&from)
        .bind(&to)
        .bind(ids)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "WITH goes AS MATERIALIZED (
             SELECT m.id, -coalesce(t.new, m.id) AS aside
             FROM messages m LEFT JOIN unnest($4::bigint[], $5::bigint[]) AS t (id, new) ON t.id = m.id
             WHERE m.space = $1 AND m.id = ANY($2) AND m.id > 0 AND m.channel <> 0),
         files AS (
             UPDATE blobs b SET message = g.aside FROM goes g WHERE b.space = $1 AND b.message = g.id)
         UPDATE messages m
         SET id = g.aside, channel = -m.channel, aside_at = CASE WHEN m.server_time >= $3 THEN now() END
         FROM goes g WHERE m.space = $1 AND m.id = g.id",
    )
    .bind(space)
    .bind(ids)
    .bind(since)
    .bind(from)
    .bind(to)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM messages WHERE space = $1 AND id = ANY($2) AND id > 0")
        .bind(space)
        .bind(ids)
        .execute(tx)
        .await?;
    Ok(())
}

/// Whether anything of `space` is set aside: a hub has none.
pub(crate) async fn any(tx: &mut PgConnection, space: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id < 0)")
        .bind(space)
        .fetch_one(tx)
        .await
}

/// A message its hub has, as this copy is about to store it.
pub(crate) struct Met<'a> {
    pub id: i64,
    pub channel: i64,
    pub thread: i64,
    pub sender: &'a [u8],
    pub send_id: Option<&'a [u8]>,
    pub envelope: &'a [u8],
    /// The hash of what it said, where it is deleted.
    pub deleted: Option<&'a [u8]>,
}

/// Lets go of what is set aside of `space` and is `m`, which its hub has after
/// all: under the id it had, it comes back as it was, with its files. Sent
/// again, it stands there under its new id, to which the replies set aside
/// belong from now on. One a moderator deleted there is in no channel any
/// more: those go with it.
pub(crate) async fn met(tx: &mut PgConnection, space: i64, m: &Met<'_>) -> Result<(), sqlx::Error> {
    if m.deleted.is_none() {
        sqlx::query(
            "WITH same AS MATERIALIZED (
                 SELECT id FROM messages s
                 WHERE space = $1 AND id = -$2 AND channel = -$3 AND envelope = $4 AND deleted_hash IS NULL
                   AND NOT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)),
             files AS (
                 UPDATE blobs b SET message = $2 FROM same WHERE b.space = $1 AND b.message = same.id)
             UPDATE messages m SET id = $2, channel = $3, thread = $5, aside_at = NULL
             FROM same WHERE m.space = $1 AND m.id = same.id",
        )
        .bind(space)
        .bind(m.id)
        .bind(m.channel)
        .bind(m.envelope)
        .bind(m.thread)
        .execute(&mut *tx)
        .await?;
    }
    let again: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, channel FROM messages
         WHERE space = $1 AND sender_device = $2 AND send_id = $3 AND id < 0
         UNION
         SELECT id, channel FROM messages
         WHERE space = $1 AND id = -$4 AND coalesce(deleted_hash, sha256(envelope)) = $5",
    )
    .bind(space)
    .bind(m.sender)
    .bind(m.send_id)
    .bind(m.id)
    .bind(m.deleted)
    .fetch_all(&mut *tx)
    .await?;
    for (aside, channel) in again {
        if m.channel == 0 {
            delete_thread(tx, space, -channel, -aside).await?;
        } else {
            stands_as(tx, space, (aside, channel), m.id).await?;
        }
    }
    Ok(())
}

/// Lets go of message `aside`, set aside of `channel`, which the channel has
/// as `id`.
async fn stands_as(
    tx: &mut PgConnection,
    space: i64,
    (aside, channel): (i64, i64),
    id: i64,
) -> Result<(), sqlx::Error> {
    for sql in [
        // `thread <> 0`, here and below, for the index on threads.
        "UPDATE messages SET thread = $3
         WHERE space = $1 AND channel = $4 AND thread = -$2 AND thread <> 0 AND id < 0",
        "DELETE FROM messages WHERE space = $1 AND id = $2 AND $3 > 0 AND $4 < 0",
    ] {
        sqlx::query(sql)
            .bind(space)
            .bind(aside)
            .bind(id)
            .bind(channel)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// Deletes message `id` of `channel` where it is set aside, and what is set
/// aside of the thread it roots, as a moderator's entry does.
pub(crate) async fn delete_thread(
    tx: &mut PgConnection,
    space: i64,
    channel: i64,
    id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "WITH gone AS (
             DELETE FROM messages WHERE space = $1 AND id < 0 AND channel = -$2
               AND id = ANY (ARRAY(
                   SELECT -$3::bigint UNION ALL
                   SELECT id FROM messages WHERE space = $1 AND channel = -$2
                     AND thread = $3 AND thread <> 0
                   -- What adds files to it, where it is a version.
                   UNION ALL
                   SELECT a.id FROM messages v
                   JOIN messages a ON a.space = v.space AND a.release = v.release
                   WHERE v.space = $1 AND v.id IN ($3::bigint, -$3::bigint) AND v.release IS NOT NULL
                     AND abs(a.id) > $3
                     AND NOT EXISTS (SELECT 1 FROM messages o
                                     WHERE o.space = v.space AND o.release = v.release
                                       AND abs(o.id) < $3)))
             RETURNING id, send_id, delete_tag, server_time)
         INSERT INTO deleted_sends (space, mark, message, server_time)
         SELECT $1, sha256(int8send($2) || send_id || coalesce(delete_tag, '')), -id, server_time
         FROM gone WHERE send_id IS NOT NULL
         ON CONFLICT DO NOTHING",
    )
    .bind(space)
    .bind(channel)
    .bind(id)
    .execute(tx)
    .await?;
    Ok(())
}

/// Deletes what is set aside of `space` with one of the deletion tags `tags`,
/// which show it to be the sender's who deletes it, whatever number they know
/// it by: it may have been sent again since.
pub(crate) async fn delete_own(
    tx: &mut PgConnection,
    space: i64,
    tags: &[Vec<u8>],
) -> Result<(), sqlx::Error> {
    // Looked for by itself, as a tag may be on very many messages.
    if tags.is_empty() || !any(tx, space).await? {
        return Ok(());
    }
    let gone: Vec<i64> = sqlx::query_scalar(
        "UPDATE messages SET deleted_hash = sha256(envelope)
         WHERE space = $1 AND id < 0 AND delete_tag = ANY($2) AND deleted_hash IS NULL
         RETURNING id",
    )
    .bind(space)
    .bind(tags)
    .fetch_all(&mut *tx)
    .await?;
    crate::delivery::mark_deleted(&mut *tx, space, &gone).await?;
    for id in gone {
        crate::delivery::clear_deleted(&mut *tx, space, id).await?;
    }
    Ok(())
}

/// Puts what is set aside of `space` back in its place, as this server becomes
/// the conversation's hub: under the ids they had, or, where the hub before
/// gave one to another message, a new one past all known there. The deletions
/// among them are carried out: what they name may have been sent again
/// meanwhile. The members' apps read on from before the first of them: how far
/// the copy went counts from there.
///
/// It may be very many, so before the caller moves this server's numbers past
/// them, for which every message sent here waits.
pub(crate) async fn bring_back(tx: &mut PgConnection, space: i64) -> Result<(), ServerError> {
    if !any(tx, space).await? {
        return Ok(());
    }
    delete_told(tx, space).await?;
    let taken: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM messages m WHERE space = $1 AND id < 0
           AND EXISTS (SELECT 1 FROM messages o WHERE o.space = $1 AND o.id = -m.id)
         ORDER BY id DESC",
    )
    .bind(space)
    .fetch_all(&mut *tx)
    .await?;
    if !taken.is_empty() {
        let free = crate::moves::unused_there(tx, space as u64).await? as i64;
        let new: Vec<i64> = (free..).take(taken.len()).collect();
        for sql in [
            "UPDATE messages m SET thread = t.new
             FROM unnest($2::bigint[], $3::bigint[]) AS t (id, new)
             JOIN messages root ON root.space = $1 AND root.id = t.id
             WHERE m.space = $1 AND m.channel = root.channel AND m.thread = -t.id AND m.thread <> 0
               AND m.id < 0",
            "WITH t AS MATERIALIZED (SELECT * FROM unnest($2::bigint[], $3::bigint[]) AS t (id, new)),
             files AS (UPDATE blobs b SET message = t.new FROM t WHERE b.space = $1 AND b.message = t.id)
             UPDATE messages m SET id = t.new, channel = -m.channel, aside_at = NULL
             FROM t WHERE m.space = $1 AND m.id = t.id",
        ] {
            sqlx::query(sql)
                .bind(space)
                .bind(&taken)
                .bind(&new)
                .execute(&mut *tx)
                .await?;
        }
    }
    let (back, first): (i64, Option<i64>) = sqlx::query_as(
        "WITH files AS (UPDATE blobs SET message = -message WHERE space = $1 AND message < 0),
         back AS (
             UPDATE messages SET id = -id, channel = -channel, aside_at = NULL
             WHERE space = $1 AND id < 0
             RETURNING id)
         SELECT count(*), min(id) FROM back",
    )
    .bind(space)
    .fetch_one(&mut *tx)
    .await?;
    crate::delivery::clear_deleted(&mut *tx, space, 0).await?;
    if let Some(first) = first {
        // What was checked was given, also where it counts no more.
        sqlx::query(
            "UPDATE spaces SET given_through = greatest(given_through, replica_checked),
                    replica_checked = least(replica_checked, $2 - 1),
                    failed_over_through = least(failed_over_through, $2 - 1)
             WHERE id = $1",
        )
        .bind(space)
        .bind(first)
        .execute(&mut *tx)
        .await?;
    }
    tracing::info!(
        space,
        messages = back + taken.len() as i64,
        "messages the hub before didn't have were put back"
    );
    Ok(())
}

/// Carries out the deletions set aside of `space`. Their secrets show what they
/// delete, under whatever number it stands by now.
async fn delete_told(tx: &mut PgConnection, space: i64) -> Result<(), ServerError> {
    let told: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT -channel, deletes FROM messages WHERE space = $1 AND id < 0 AND deletes IS NOT NULL
         ORDER BY id DESC",
    )
    .bind(space)
    .fetch_all(&mut *tx)
    .await?;
    for (channel, deletes) in told {
        let deletes = <pb::Deletions as moose_proto::Message>::decode(deletes.as_slice())
            .map_err(|e| ServerError::Corrupt(format!("space {space}: a deletion: {e}")))?;
        let named: HashMap<Vec<u8>, pb::Deletion> = (deletes.deletions.into_iter())
            .map(|d| (moose_log::deletion::tag(&d.secret).to_vec(), d))
            .collect();
        let tags: Vec<Vec<u8>> = named.keys().cloned().collect();
        delete_own(tx, space, &tags).await?;
        let stands: Vec<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT id, delete_tag FROM messages
             WHERE space = $1 AND channel = $2 AND id > 0 AND delete_tag = ANY($3) AND deleted_hash IS NULL
             ORDER BY id",
        )
        .bind(space)
        .bind(channel)
        .bind(&tags)
        .fetch_all(&mut *tx)
        .await?;
        for (id, tag) in stands {
            let named = pb::Deletion {
                id: id as u64,
                ..named[&tag].clone()
            };
            let (own, named) = (crate::delivery::Own::Copy, std::slice::from_ref(&named));
            match crate::delivery::delete_own(tx, space, channel, named, own).await {
                Ok(_) | Err(Failure::Refused(_)) => {}
                Err(Failure::Server(e)) => return Err(e),
            }
        }
    }
    Ok(())
}
