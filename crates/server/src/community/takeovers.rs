//! What a failover leaves behind in a conversation's message ids.
//!
//! The hub that is gone may have given ids to messages the copy never got.
//! Given out again, a deletion or a reply still waiting in an app would name
//! another message. So the new hub starts past them, after a gap, and keeps
//! for each failover where the copy ended and where its own ids begin; apps
//! hear it as they open the conversation, and copies take it along.

use std::collections::HashSet;

use moose_proto::v1::{self as pb, ErrorCode, Signed};
use sqlx::PgPool;

use crate::error::{ApiError, ServerError};

/// Of one conversation, so many are told: the newest.
const MOST: usize = 64;

fn i(n: u64) -> i64 {
    n as i64
}

/// Those known of conversation `space`, oldest first, but none that begins
/// above a later one: what was heard of the hubs before may be wrong, and
/// where numbers go on from is the newest one's to say.
pub async fn known(pool: &PgPool, space: u64) -> Result<Vec<pb::Takeover>, sqlx::Error> {
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT entry, copied, first FROM takeovers WHERE space = $1
         ORDER BY entry DESC LIMIT $2",
    )
    .bind(i(space))
    .bind(MOST as i64)
    .fetch_all(pool)
    .await?;
    let rows: Vec<pb::Takeover> = rows
        .into_iter()
        .rev()
        .map(|(entry, copied, first)| pb::Takeover {
            entry: entry as u64,
            copied: copied as u64,
            first: first as u64,
        })
        .collect();
    Ok(believable(&rows, u64::MAX))
}

/// Keeps the failover of `space` this server took: its own word on it, over
/// what others said.
pub(crate) async fn keep(
    tx: &mut sqlx::PgConnection,
    space: u64,
    taken: &pb::Takeover,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO takeovers (space, entry, copied, first, compared, trust)
         VALUES ($1, $2, $3, $4, true, 2)
         ON CONFLICT (space, entry) DO UPDATE
         SET copied = EXCLUDED.copied, first = EXCLUDED.first, compared = true, trust = 2",
    )
    .bind(i(space))
    .bind(i(taken.entry))
    .bind(i(taken.copied))
    .bind(i(taken.first))
    .execute(tx)
    .await?;
    Ok(())
}

/// Notes that a copy compared failover `entry` of `space` with what the
/// previous hub had, keeping how far the copy showed that may still be trusted.
pub(crate) async fn note_compared(
    tx: &mut sqlx::PgConnection,
    space: u64,
    entry: i64,
    copied: Option<i64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE takeovers SET compared = true, copied = greatest(copied, $3),
                trust = CASE WHEN $3 IS NULL THEN trust ELSE greatest(trust, 1) END
         WHERE space = $1 AND entry = $2",
    )
    .bind(i(space))
    .bind(entry)
    .bind(copied)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Lets go of what this server only heard of failovers of `space`, as it takes
/// the conversation over: from then on it is this server's own word. What its
/// copy showed stays ([`crate::moves`] compares it). Where the hub before
/// `handed_over` the conversation, all that said stays, being the last word of
/// the server its members left it to. Nothing stays that the rows contradict:
/// the newest message is always there, if only its place, so the newest here
/// is no older than the last id a failover left free. That is what the copy
/// had, so before what is set aside comes back. The numbers that were named
/// still count as heard of (`given_there` in moves.rs).
pub(crate) async fn vouch(
    tx: &mut sqlx::PgConnection,
    space: u64,
    handed_over: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE spaces SET hub_through = greatest(hub_through,
             (SELECT max(first) - 1 FROM takeovers WHERE space = $1))
         WHERE id = $1",
    )
    .bind(i(space))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM takeovers WHERE space = $1 AND trust < 2
           AND (trust < $2
             OR first - 1 > coalesce((SELECT max(id) FROM messages WHERE space = $1), 0))",
    )
    .bind(i(space))
    .bind(i16::from(!handed_over))
    .execute(tx)
    .await?;
    Ok(())
}

/// Those of `told`, failovers in the order of the log, that can be so: each
/// one's first id is below the later ones', and none is above `ceiling`, the
/// highest taken from another server. The others are left out rather than the
/// conversation refused for them: a hub may only have heard of them, wrongly.
pub(crate) fn believable(told: &[pb::Takeover], ceiling: u64) -> Vec<pb::Takeover> {
    let mut kept: Vec<pb::Takeover> = Vec::new();
    for t in told.iter().rev() {
        let before = kept
            .last()
            .is_none_or(|later| t.entry < later.entry && t.first < later.first);
        if before && t.copied < t.first && t.first - 1 <= ceiling {
            kept.push(*t);
        }
    }
    kept.reverse();
    kept
}

/// Keeps what the hub of copy `space` told of failovers before that is
/// [`believable`]: only of entries that are failovers in the log
/// copied. Of one that this server took itself, it believes no ids it never
/// gave. Whether any was news.
pub(crate) async fn keep_told(
    tx: &mut sqlx::PgConnection,
    space: u64,
    told: &[pb::Takeover],
    here: &str,
) -> Result<bool, ServerError> {
    let mut news = false;
    for t in told.iter().rev().take(MOST) {
        let entry: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT entry FROM governance_log g WHERE space = $1 AND sequence = $2
               AND NOT EXISTS (SELECT 1 FROM takeovers t
                               WHERE t.space = $1 AND t.entry = $2)",
        )
        .bind(i(space))
        .bind(i(t.entry))
        .fetch_optional(&mut *tx)
        .await?;
        let failover = entry
            .and_then(|e| <Signed as moose_proto::Message>::decode(e.as_slice()).ok())
            .and_then(|e| crate::failover::failover_move(&e));
        let Some((_, taken)) = failover else {
            continue;
        };
        if taken.to_domain == here {
            let given: Option<i64> = sqlx::query_scalar(crate::moves::LAST_ID_GIVEN)
                .fetch_one(&mut *tx)
                .await?;
            if t.first - 1 > given.unwrap_or(0) as u64 {
                continue;
            }
        }
        sqlx::query(
            "INSERT INTO takeovers (space, entry, copied, first) VALUES ($1, $2, $3, $4)
             ON CONFLICT (space, entry) DO UPDATE
             SET copied = EXCLUDED.copied, first = EXCLUDED.first, compared = false, trust = 0",
        )
        .bind(i(space))
        .bind(i(t.entry))
        .bind(i(t.copied))
        .bind(i(t.first))
        .execute(&mut *tx)
        .await?;
        news = true;
    }
    Ok(news)
}

pub(crate) fn was_lost() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "This message was lost when the conversation moved to another server.",
    )
}

/// Which of the message ids `ids` of `space` aren't stored here because a
/// failover lost them: the hub before may have given them, no later one will.
/// So is one past all that this server gave: a hub that left a gap no copy
/// heard of, and was lost then, gave ids past where the next one goes on, and
/// whoever deletes one is told the truth: sent again, it may stand here under
/// another id. But not one past all that any server gives by now
/// ([`crate::moves::copy_ceiling`]).
pub(crate) async fn lost(
    conn: &mut sqlx::PgConnection,
    space: i64,
    ids: &[i64],
) -> Result<HashSet<i64>, ServerError> {
    let failed_over: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM takeovers WHERE space = $1)")
            .bind(space)
            .fetch_one(&mut *conn)
            .await?;
    if !failed_over {
        return Ok(HashSet::new());
    }
    let ceiling = crate::moves::copy_ceiling(conn).await?;
    let lost: Vec<i64> = sqlx::query_scalar(
        "SELECT n.id FROM unnest($2::bigint[]) AS n (id)
         WHERE (n.id > pg_sequence_last_value('messages_id_seq') AND n.id <= $3
             OR EXISTS (SELECT 1 FROM takeovers WHERE space = $1 AND copied < n.id AND first > n.id))
           -- `OFFSET 0`: each by its number, rather than all the space's joined.
           AND NOT EXISTS (SELECT 1 FROM messages
                           WHERE space = $1 AND id = n.id AND channel <> 0 OFFSET 0)",
    )
    .bind(space)
    .bind(ids)
    .bind(i(ceiling))
    .fetch_all(conn)
    .await?;
    Ok(lost.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failovers_told_are_in_order_and_within_what_is_taken() {
        let of = |rows: &[(u64, u64, u64)]| -> Vec<pb::Takeover> {
            let row = |&(entry, copied, first)| pb::Takeover {
                entry,
                copied,
                first,
            };
            rows.iter().map(row).collect()
        };
        for good in [
            &[][..],
            &[(3, 0, 1)],
            &[(3, 5, 100), (4, 5, 200), (9, 230, 1001)],
        ] {
            assert_eq!(believable(&of(good), 1000), of(good), "{good:?}");
        }
        for (told, kept) in [
            (&[(3, 5, 100), (4, 5, 100)][..], &[(4, 5, 100)][..]),
            (&[(3, 5, 200), (4, 5, 100)], &[(4, 5, 100)]),
            (
                &[(2, 1, 50), (3, 5, 200), (4, 5, 100)],
                &[(2, 1, 50), (4, 5, 100)],
            ),
            (&[(4, 5, 100), (3, 5, 200)], &[(3, 5, 200)]),
            (&[(3, 5, 100), (3, 5, 200)], &[(3, 5, 200)]),
            (&[(2, 1, 4), (3, 5, 5)], &[(2, 1, 4)]),
            (&[(3, 0, 0)], &[]),
            (&[(2, 1, 4), (3, 5, 1002)], &[(2, 1, 4)]),
            (&[(3, 5, u64::MAX)], &[]),
        ] {
            assert_eq!(believable(&of(told), 1000), of(kept), "{told:?}");
        }
    }
}
