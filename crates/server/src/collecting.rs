//! After a backup was put back, a conversation's record here may lack
//! changes that its members' apps still hold. They give them back
//! (`Community` log entries with a `Relay`), each on top of the one before.
//! A new change taken first would have the place of a lost one, and none of
//! those could come back any more: so new ones wait until the record is
//! whole. Messages don't, nor does what is given back.
//!
//! An app says where its record ends by the first entries it asks for on a
//! connection (`GetEntries`), as every version does when it connects.
//!
//! - One that knows more keeps the wait on until the server has it all.
//! - One that knows as much starts [`OTHERS_FOLLOW`], in which the others
//!   come back too. It may itself have been away since the backup, which
//!   nothing shows, so its word alone doesn't end the wait at once.
//! - One that knows less proves nothing, also once it caught up here: its
//!   device is remembered.
//!
//! That is a member's word, and may be a lie. Naming a record that nobody
//! has holds others up for [`LONGEST`] at most, counted from the first app
//! that knew enough, whatever is said later. Saying that nothing is missing
//! ends the wait only if no other app says otherwise within
//! [`OTHERS_FOLLOW`], and without the wait any member could have made that
//! change at once.
//!
//! Where nobody comes back who knew the conversation, the wait ends
//! [`NOBODY_CAME`] after the restore: people in touch open an app within a
//! day, and longer would keep a server closed whose members are gone.

use std::collections::{BTreeSet, HashSet};

use moose_core::keys::PublicKey;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::db;

/// How long after the first app that knew the record others may still say
/// that they know more, in seconds. An app that lost its server tries again
/// at least every 45.
pub const OTHERS_FOLLOW: u64 = 60;
/// How long new changes wait at most from then on.
pub const LONGEST: u64 = 10 * 60;
/// How long they wait where no such app connects, from the restore on.
pub const NOBODY_CAME: u64 = 24 * 60 * 60;
/// When an invite page may ask again.
pub const ASK_AGAIN: u64 = 30;

/// The devices noted as knowing less, at most.
const MOST_BEHIND: usize = 1_000;

/// What the apps said since the restore, as stored (`server_settings`), so
/// that a restart or another process goes on from there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Heard {
    /// The restore it belongs to (`restored.at`).
    restored: u64,
    /// When the first app that knew the record connected.
    first: Option<u64>,
    /// How far the longest record goes that an app said it has.
    most: u64,
    /// The devices that knew less, in hex.
    behind: BTreeSet<String>,
    /// The wait is over.
    over: bool,
}

impl Heard {
    fn add(&mut self, other: Heard) {
        self.first = match (self.first, other.first) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        self.most = self.most.max(other.most);
        self.behind.extend(other.behind);
        self.over |= other.over;
    }

    fn is_whole(&self, head: u64, now: u64) -> bool {
        let known = self.first.is_some_and(|first| {
            let passed = now.saturating_sub(first);
            passed >= LONGEST || (passed >= OTHERS_FOLLOW && head >= self.most)
        });
        self.over || known || now >= self.restored + NOBODY_CAME
    }
}

/// Why a new change waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waits {
    /// The record is on its way: minutes at most.
    Minutes,
    /// Nobody came back yet who knew it.
    ForAMember,
}

impl Waits {
    pub fn says(self) -> &'static str {
        match self {
            Waits::Minutes => {
                "This server was put back to a backup and is still collecting what changed since. Try again in a few minutes."
            }
            Waits::ForAMember => {
                "This server was put back to a backup and is still collecting what changed since from members' apps. Try again once another member has opened the app."
            }
        }
    }
}

/// The wait of one conversation, from the start of the server on.
pub struct Collecting {
    space: i64,
    now: std::sync::Mutex<Now>,
}

struct Now {
    heard: Heard,
    /// The devices heard: only the first word of each counts.
    devices: HashSet<PublicKey>,
}

fn name(space: i64) -> String {
    format!("collecting/{space}")
}

impl Collecting {
    /// The wait of `space`, if its record may lack anything: it was here at
    /// the restore, didn't come from another server since (`moved` is the
    /// entry that last named its hub), and its wait isn't over.
    pub async fn load(
        pool: &PgPool,
        space: i64,
        moved: Option<u64>,
    ) -> Result<Option<Self>, sqlx::Error> {
        let restored: Option<i64> = sqlx::query_scalar(
            "WITH s AS (SELECT convert_from(value, 'UTF8')::jsonb AS r
                        FROM server_settings WHERE name = 'restored'),
                  back AS (SELECT floor((r->>'at')::float8)::bigint AS at FROM s
                           WHERE (r->>'went_back')::boolean)
             SELECT at FROM back
             WHERE to_timestamp(at) > now() - make_interval(secs => $3)
               AND EXISTS (SELECT 1 FROM governance_log WHERE space = $1 AND sequence = 0
                           AND appended_at < to_timestamp(at + 1))
               AND NOT EXISTS (SELECT 1 FROM governance_log WHERE space = $1 AND sequence = $2
                               AND appended_at >= to_timestamp(at + 1))",
        )
        .bind(space)
        .bind(moved.map(|m| m as i64))
        .bind(NOBODY_CAME as f64)
        .fetch_optional(pool)
        .await?;
        let Some(restored) = restored.and_then(|at| u64::try_from(at).ok()) else {
            return Ok(None);
        };
        let heard = stored(pool, space, restored).await?;
        Ok((!heard.over).then(|| Self {
            space,
            now: std::sync::Mutex::new(Now {
                heard,
                devices: HashSet::new(),
            }),
        }))
    }

    /// `device` of a member said that its record ends at `known` (`None`: it
    /// has none), where this server's ends at `head`.
    pub async fn hear(
        &self,
        pool: &PgPool,
        device: &PublicKey,
        known: Option<u64>,
        head: u64,
        now: u64,
    ) -> Result<(), sqlx::Error> {
        let heard = {
            let mut held = self.now.lock().expect("collecting lock");
            let device_hex = crate::media::hex(device.as_bytes());
            if held.heard.over
                || held.heard.behind.contains(&device_hex)
                || !held.devices.insert(*device)
            {
                return Ok(());
            }
            let before = held.heard.clone();
            match known {
                Some(known) if known >= head => {
                    held.heard.first.get_or_insert(now);
                    held.heard.most = before.most.max(known);
                }
                _ if before.behind.len() < MOST_BEHIND => {
                    held.heard.behind.insert(device_hex);
                }
                _ => {}
            }
            if held.heard == before {
                return Ok(());
            }
            held.heard.clone()
        };
        self.keep(pool, heard).await
    }

    /// Why a new change on top of `head` waits, if it does. `shared`: other
    /// processes may have heard apps too.
    pub async fn waits(
        &self,
        pool: &PgPool,
        shared: bool,
        head: u64,
        now: u64,
    ) -> Result<Option<Waits>, sqlx::Error> {
        let mut heard = self.now.lock().expect("collecting lock").heard.clone();
        if heard.over {
            return Ok(None);
        }
        if shared {
            heard.add(stored(pool, self.space, heard.restored).await?);
        }
        if heard.is_whole(head, now) {
            tracing::info!(
                space = self.space,
                "new changes are taken again after the restore"
            );
            heard.over = true;
            self.keep(pool, heard).await?;
            return Ok(None);
        }
        let soon = heard.first.is_some() || now < heard.restored + LONGEST;
        Ok(Some(match soon {
            true => Waits::Minutes,
            false => Waits::ForAMember,
        }))
    }

    /// Stores `heard` beside what other processes heard.
    async fn keep(&self, pool: &PgPool, mut heard: Heard) -> Result<(), sqlx::Error> {
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(name(self.space))
            .execute(&mut *tx)
            .await?;
        heard.add(stored(&mut *tx, self.space, heard.restored).await?);
        let value = serde_json::to_vec(&heard).expect("plain values");
        db::set_setting(&mut *tx, &name(self.space), &value).await?;
        tx.commit().await?;
        self.now.lock().expect("collecting lock").heard.add(heard);
        Ok(())
    }
}

/// What was heard since the restore at `restored`; of an earlier one, as a
/// backup may hold it, nothing.
async fn stored(
    from: impl sqlx::PgExecutor<'_>,
    space: i64,
    restored: u64,
) -> Result<Heard, sqlx::Error> {
    let value: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT value FROM server_settings WHERE name = $1")
            .bind(name(space))
            .fetch_optional(from)
            .await?;
    let heard: Option<Heard> = value.and_then(|v| serde_json::from_slice(&v).ok());
    Ok(heard.filter(|h| h.restored == restored).unwrap_or(Heard {
        restored,
        ..Heard::default()
    }))
}

/// Deletes what was heard after restores more than [`NOBODY_CAME`] ago.
pub async fn forget_old(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM server_settings WHERE name LIKE 'collecting/%'
         AND to_timestamp((convert_from(value, 'UTF8')::jsonb->>'restored')::float8)
             < now() - make_interval(secs => $1)",
    )
    .bind(NOBODY_CAME as f64)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(first: Option<u64>, most: u64) -> Heard {
        Heard {
            restored: 1_000,
            first,
            most,
            ..Heard::default()
        }
    }

    #[test]
    fn a_record_is_whole_once_nobody_who_knew_it_says_otherwise() {
        let first = 5_000;
        let known = heard(Some(first), 7);
        assert!(!known.is_whole(7, first + OTHERS_FOLLOW - 1));
        assert!(known.is_whole(7, first + OTHERS_FOLLOW));
        assert!(!known.is_whole(6, first + OTHERS_FOLLOW));
        assert!(!heard(Some(first), u64::MAX).is_whole(6, first + LONGEST - 1));
        assert!(heard(Some(first), u64::MAX).is_whole(6, first + LONGEST));
        assert!(!heard(None, 0).is_whole(6, 1_000 + NOBODY_CAME - 1));
        assert!(heard(None, 0).is_whole(6, 1_000 + NOBODY_CAME));
    }

    #[test]
    fn the_longest_wait_counts_from_the_first_app_whoever_heard_it() {
        let mut here = heard(Some(50), 3);
        here.add(heard(Some(40), 9));
        here.add(heard(None, 0));
        assert_eq!((here.first, here.most), (Some(40), 9));
    }
}
