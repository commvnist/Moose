//! What a failover leaves behind in a conversation's message ids.
//!
//! The hub that is gone may have given ids to messages the copy never got.
//! Given out again, a deletion or a reply still waiting in an app would name
//! another message. So the new hub starts past them, after a gap, and keeps
//! for each failover where the copy ended and where its own ids begin; apps
//! hear it as they open the conversation, and copies take it along.

use moose_proto::v1::{self as pb, ErrorCode, Signed};
use sqlx::PgPool;

use crate::error::{ApiError, ServerError};

/// Of one conversation, so many are told: the newest.
const MOST: usize = 64;

fn i(n: u64) -> i64 {
    n as i64
}

/// Those known of conversation `space`, oldest first.
pub async fn known(pool: &PgPool, space: u64) -> Result<Vec<pb::Takeover>, sqlx::Error> {
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT entry, copied, first FROM takeovers WHERE space = $1 ORDER BY entry DESC LIMIT $2",
    )
    .bind(i(space))
    .bind(MOST as i64)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .rev()
        .map(|(entry, copied, first)| pb::Takeover {
            entry: entry as u64,
            copied: copied as u64,
            first: first as u64,
        })
        .collect())
}

/// Keeps the failover of `space` this server took by log entry `entry`.
pub(crate) async fn keep(
    tx: &mut sqlx::PgConnection,
    space: u64,
    taken: &pb::Takeover,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO takeovers (space, entry, copied, first) VALUES ($1, $2, $3, $4)
         ON CONFLICT (space, entry) DO NOTHING",
    )
    .bind(i(space))
    .bind(i(taken.entry))
    .bind(i(taken.copied))
    .bind(i(taken.first))
    .execute(tx)
    .await?;
    Ok(())
}

/// Keeps what the hub of copy `space` told of failovers before: only of
/// entries that are failovers in the log copied, and numbers it could hold.
pub(crate) async fn keep_told(
    tx: &mut sqlx::PgConnection,
    space: u64,
    told: &[pb::Takeover],
) -> Result<(), ServerError> {
    for t in told.iter().rev().take(MOST) {
        if t.copied >= t.first || i64::try_from(t.first).is_err() {
            continue;
        }
        let entry: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT entry FROM governance_log g WHERE space = $1 AND sequence = $2
               AND NOT EXISTS (SELECT 1 FROM takeovers t WHERE t.space = $1 AND t.entry = $2)",
        )
        .bind(i(space))
        .bind(i(t.entry))
        .fetch_optional(&mut *tx)
        .await?;
        let failover = entry
            .and_then(|e| <Signed as moose_proto::Message>::decode(e.as_slice()).ok())
            .is_some_and(|e| crate::failover::failover_move(&e).is_some());
        if failover {
            keep(tx, space, t).await?;
        }
    }
    Ok(())
}

/// Refuses message id `id` of `space` where it isn't stored here and a
/// failover lost it: the hub before may have given it, no later one will.
pub(crate) async fn refuse_lost(
    conn: &mut sqlx::PgConnection,
    space: i64,
    id: i64,
) -> Result<Result<(), ApiError>, sqlx::Error> {
    let lost: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM takeovers WHERE space = $1 AND copied < $2 AND first > $2)
           AND NOT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)",
    )
    .bind(space)
    .bind(id)
    .fetch_one(conn)
    .await?;
    Ok(if lost {
        Err(ApiError::new(
            ErrorCode::NotFound,
            "This message was lost when the conversation moved to another server.",
        ))
    } else {
        Ok(())
    })
}
