//! Clears who sent what in direct and group conversations where an earlier
//! version stored it. This one stores it only where something still needs it
//! ([`crate::delivery::keeps_sender`]).

use std::time::{Duration, Instant};

use sqlx::PgPool;

use crate::App;
use crate::error::ServerError;

/// The rows changed in one transaction, so that nobody waits for long.
const BATCH: i64 = 5_000;

/// A conversation's (`$1`) messages with a sender that nothing needs, as
/// [`crate::delivery::keeps_sender`] has it; `$2`: its channels in slow mode.
macro_rules! named {
    () => {
        "space = $1 AND sender_device > '' AND channel <> ALL($2)
         AND (control OR pins OR deletes IS NOT NULL OR delete_tag IS NOT NULL)"
    };
}

/// The files of conversations that say who uploaded them, once sent.
macro_rules! named_files {
    () => {
        "uploader <> '' AND attached_at IS NOT NULL
         AND space IN (SELECT id FROM spaces WHERE kind <> 0)"
    };
}

/// When to look for senders to clear: at each start, as an earlier version
/// run meanwhile, or a backup put back, stores them again; hourly until none
/// is left; and daily, for channels that left slow mode since.
#[derive(Default)]
pub struct Looks {
    last: Option<Instant>,
    done: bool,
}

impl Looks {
    /// Whether to look at `now`; if so, [`Looks::found`] is told after.
    pub fn due(&mut self, now: Instant) -> bool {
        let day = Duration::from_secs(24 * 3600);
        let due = !self.done || self.last.is_none_or(|last| now.duration_since(last) >= day);
        if due {
            self.last = Some(now);
        }
        due
    }

    /// Whether the look found all cleared.
    pub fn found(&mut self, done: bool) {
        self.done = done;
    }
}

/// Clears them all, unless some are in use now: whether none is left.
pub async fn forget(app: &App) -> Result<bool, ServerError> {
    let pool = &app.pool;
    let mut done = true;
    let conversations: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM spaces WHERE kind <> 0 ORDER BY id")
            .fetch_all(pool)
            .await?;
    for space in conversations {
        // Most have none, and needn't be loaded to know their channels.
        if !any_named(pool, space, &[]).await? {
            continue;
        }
        let slow = match app.spaces.get(space as u64).await {
            Ok(Some(service)) => service.slow_channels().await,
            // Being copied here still.
            Ok(None) => Vec::new(),
            Err(e) => {
                tracing::warn!(error = %e, space, "a conversation couldn't be read, so its messages still say who sent them; retrying in an hour");
                done = false;
                continue;
            }
        };
        // By id, so that no batch reads again what those before it cleared.
        // PostgreSQL's idea of the table is brought up to date after the
        // 1st, 2nd, 4th, 8th batch and so on: while it takes empty senders
        // for rare, it looks a message sent again up by reading them all.
        let (mut after, mut batches) = (0, 0u32);
        while let Some(last) = forget_messages(pool, space, &slow, after).await? {
            after = last;
            batches += 1;
            if batches.is_power_of_two() {
                sqlx::raw_sql("ANALYZE messages").execute(pool).await?;
            }
        }
        // Some may have been in use, and been passed over.
        done &= !any_named(pool, space, &slow).await?;
    }
    while forget_uploaders(pool).await? {}
    let files: bool = sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM blobs WHERE ",
        named_files!(),
        ")"
    ))
    .fetch_one(pool)
    .await?;
    done &= !files;
    let due: bool = sqlx::query_scalar("SELECT vacuum_due FROM senders_forgotten")
        .fetch_one(pool)
        .await?;
    // Also where a conversation couldn't be read: the rest is let go of.
    if due {
        for table in ["VACUUM (ANALYZE) messages", "VACUUM (ANALYZE) blobs"] {
            sqlx::raw_sql(table).execute(pool).await?;
        }
        sqlx::query("UPDATE senders_forgotten SET vacuum_due = false")
            .execute(pool)
            .await?;
        if done {
            tracing::info!("messages in conversations no longer say who sent them");
        }
    }
    Ok(done)
}

async fn any_named(pool: &PgPool, space: i64, slow: &[i64]) -> Result<bool, ServerError> {
    Ok(sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE ",
        named!(),
        ")"
    ))
    .bind(space)
    .bind(slow)
    .fetch_one(pool)
    .await?)
}

/// Clears a batch of `space`'s messages after id `after`; the last one's
/// id, if there may be more. Their send ids become those of messages stored with no sender
/// ([`crate::delivery::sealed_send_id`]), so that one sent again is still
/// known. Where two come to one, the second goes without.
async fn forget_messages(
    pool: &PgPool,
    space: i64,
    slow: &[i64],
    after: i64,
) -> Result<Option<i64>, ServerError> {
    let mut tx = pool.begin().await?;
    let (cleared, clashed, last): (i64, i64, Option<i64>) = sqlx::query_as(concat!(
        "WITH named AS MATERIALIZED (
             SELECT id, substring(sha256('moose.v1 sealed-send-id'::bytea || send_id
                                         || coalesce(delete_tag, '')) FOR 16) AS key
             FROM messages WHERE ",
        named!(),
        " AND id > $4 ORDER BY id LIMIT $3 FOR NO KEY UPDATE SKIP LOCKED),
         keyed AS (
             SELECT id, key, key IS NOT NULL
                    AND (row_number() OVER (PARTITION BY key ORDER BY id) > 1
                         OR EXISTS (SELECT 1 FROM messages h
                                    WHERE h.space = $1 AND h.sender_device = '' AND h.send_id = key))
                    AS clashes
             FROM named),
         cleared AS (
             UPDATE messages m SET sender_device = '', send_id = CASE WHEN NOT clashes THEN key END
             FROM keyed k WHERE m.space = $1 AND m.id = k.id
             RETURNING m.id, clashes)
         SELECT count(*), count(*) FILTER (WHERE clashes), max(id) FROM cleared"
    ))
    .bind(space)
    .bind(slow)
    .bind(BATCH)
    .bind(after)
    .fetch_one(&mut *tx)
    .await?;
    if cleared > 0 {
        note_vacuum_due(&mut tx).await?;
    }
    tx.commit().await?;
    if clashed > 0 {
        tracing::info!(
            clashed,
            "messages whose send id another has were kept without theirs"
        );
    }
    Ok(last.filter(|_| cleared == BATCH))
}

/// Clears a batch of conversations' files; whether there may be more.
async fn forget_uploaders(pool: &PgPool) -> Result<bool, ServerError> {
    let mut tx = pool.begin().await?;
    let cleared = sqlx::query(concat!(
        "WITH named AS MATERIALIZED (SELECT id FROM blobs WHERE ",
        named_files!(),
        " LIMIT $1 FOR NO KEY UPDATE SKIP LOCKED)
         UPDATE blobs b SET uploader = '' FROM named WHERE b.id = named.id"
    ))
    .bind(BATCH)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if cleared > 0 {
        note_vacuum_due(&mut tx).await?;
    }
    tx.commit().await?;
    Ok(cleared == BATCH as u64)
}

async fn note_vacuum_due(conn: &mut sqlx::PgConnection) -> Result<(), ServerError> {
    sqlx::query("UPDATE senders_forgotten SET vacuum_due = true WHERE NOT vacuum_due")
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn senders_are_looked_for_hourly_until_none_is_left_and_then_daily() {
        let hour = Duration::from_secs(3600);
        let mut now = Instant::now();
        let mut looks = Looks::default();
        for done in [false, true] {
            assert!(looks.due(now));
            looks.found(done);
            now += hour;
        }
        for _ in 1..24 {
            assert!(!looks.due(now));
            now += hour;
        }
        assert!(looks.due(now), "a channel may have left slow mode");
    }
}
