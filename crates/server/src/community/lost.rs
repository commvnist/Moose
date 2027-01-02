//! Changes that a log lost as the server was put back to an older state.
//!
//! Members' apps give such changes back while the log hasn't gone on
//! ([`super::collecting`]). Once it has, they no longer fit into it. Then the
//! apps hand them in here, so that whoever owns the community learns of all
//! that is missing before they start over from the log as it is, and so that
//! an app that was away can tell who owned the community by then.
//!
//! They are kept as what they are: entries somebody signed, which follow one
//! another from an entry of the log. Nothing here follows from them, and apps
//! replay them before they believe any. What a member can fill the store with
//! is limited, and it is emptied after [`KEPT_DAYS`].

use std::collections::BTreeSet;

use moose_crypto::keys::PublicKey;
use moose_log::community::hashed::placed;
use moose_log::community::{Hash, entry_hash, open_entry};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode, Signed};
use sqlx::PgPool;

use super::names::{names_of, place_of};
use super::{CommunityService, Failure, not_founded};
use crate::Outgoing;
use crate::error::{ApiError, ServerError};

/// The most taken or given in one request.
const AT_ONCE: usize = 500;
/// The most kept of one member, and for one space.
const OF_ONE: i64 = 2_000;
const OF_ALL: i64 = 20_000;
/// The longest entry kept, so that as many as go at once fit in a frame: a
/// new beginning is the longest there is.
const LONGEST: usize = 24 * 1024;
const KEPT_DAYS: i32 = 30;

fn full() -> ApiError {
    ApiError::new(
        ErrorCode::TooLarge,
        "This server keeps no more of the changes it lost.",
    )
}

impl CommunityService {
    /// Keeps `entries`, which this log lacks, as handed in by `giver`, and of
    /// `names` those they hold the hashes of.
    pub async fn give_lost(
        &self,
        giver: &PublicKey,
        entries: &[Signed],
        names: &[pb::SealedName],
    ) -> Result<(), Failure> {
        if entries.len() > AT_ONCE || entries.iter().any(|e| e.encoded_len() > LONGEST) {
            return Err(ApiError::new(ErrorCode::TooLarge, "That is too much at once.").into());
        }
        let space = self.sql_space();
        let mut follow: BTreeSet<Hash> = BTreeSet::new();
        let mut given = Vec::new();
        for signed in entries {
            let (entry, _) = open_entry(signed).map_err(|_| ApiError::malformed())?;
            let previous = Hash::try_from(entry.previous_hash.as_slice())
                .map_err(|_| ApiError::malformed())?;
            let hash = entry_hash(signed);
            let before = entry.sequence.checked_sub(1);
            let before = before.and_then(|at| i64::try_from(at).ok());
            let before = before.ok_or_else(ApiError::malformed)?;
            let known = follow.contains(&previous)
                || sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM governance_log
                         WHERE space = $1 AND sequence = $2 AND hash = $3)
                     OR EXISTS (SELECT 1 FROM lost_entries
                         WHERE space = $1 AND hash = $3 AND sequence = $2)",
                )
                .bind(space)
                .bind(before)
                .bind(&previous[..])
                .fetch_one(&self.pool)
                .await
                .map_err(ServerError::from)?;
            if !known {
                return Err(ApiError::malformed().into());
            }
            follow.insert(hash);
            given.push((before + 1, hash, signed, names_of(signed, names)));
        }
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        // One after another, so that the limits hold, and not beside the
        // space's end.
        let there: Option<i64> =
            sqlx::query_scalar("SELECT id FROM spaces WHERE id = $1 FOR UPDATE")
                .bind(space)
                .fetch_optional(&mut *tx)
                .await
                .map_err(ServerError::from)?;
        if there.is_none() && self.is_conversation() {
            return Err(not_founded().into());
        }
        let mut new = false;
        for (sequence, hash, entry, names) in given {
            let kept = sqlx::query(
                "INSERT INTO lost_entries (space, hash, sequence, entry, giver, names)
                 SELECT $1, $2, $3, $4, $5, $6
                 WHERE NOT EXISTS (SELECT 1 FROM governance_log
                         WHERE space = $1 AND sequence = $3 AND hash = $2)
                 ON CONFLICT (space, hash) DO UPDATE SET names = EXCLUDED.names
                     WHERE cardinality(lost_entries.names) < cardinality(EXCLUDED.names)",
            )
            .bind(space)
            .bind(&hash[..])
            .bind(sequence)
            .bind(entry.encode_to_vec())
            .bind(giver.as_bytes().as_slice())
            .bind(names)
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
            new |= kept.rows_affected() > 0;
        }
        let (of_all, of_one): (i64, i64) = sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE giver = $2)
             FROM lost_entries WHERE space = $1",
        )
        .bind(space)
        .bind(giver.as_bytes().as_slice())
        .fetch_one(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        if new && (of_all > OF_ALL || of_one > OF_ONE) {
            return Err(full().into());
        }
        tx.commit().await.map_err(ServerError::from)?;
        if new && let Some(c) = &*self.state.read().await {
            let event = pb::event::Event::LostGiven(pb::LostGiven {});
            self.events
                .send(Outgoing::to_members(self.space, [c], event));
        }
        Ok(())
    }

    /// What members handed in, after the first `skip`. Who sees everything here
    /// is given the names too.
    pub async fn lost(&self, reader: &PublicKey, skip: u32) -> Result<pb::Entries, Failure> {
        let all = self.inspect(|c| c.may_read_all_names(reader)).await;
        let rows: Vec<(Vec<u8>, i64, Vec<Vec<u8>>)> = sqlx::query_as(
            "SELECT entry, sequence, names FROM lost_entries WHERE space = $1
             ORDER BY sequence, hash LIMIT $2 OFFSET $3",
        )
        .bind(self.sql_space())
        .bind(AT_ONCE as i64)
        .bind(i64::from(skip))
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let entries = rows.iter().map(|(entry, ..)| {
            Signed::decode(entry.as_slice()).map_err(|e| ServerError::Corrupt(e.to_string()))
        });
        let entries: Vec<Signed> = entries.collect::<Result<_, _>>()?;
        let mut names = Vec::new();
        for (entry, (.., sealed)) in entries.iter().zip(rows) {
            if all == Some(true)
                && let Some(place) = place_of(entry)
            {
                names.extend(sealed.into_iter().map(|sealed| (place, sealed)));
            }
        }
        Ok(pb::Entries {
            entries,
            head: None,
            names: placed(names),
        })
    }

    /// Whether members handed in any. Where that can't be read, the next
    /// connection hears it.
    pub async fn holds_lost(&self) -> bool {
        let any = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM lost_entries WHERE space = $1)")
            .bind(self.sql_space())
            .fetch_one(&self.pool)
            .await;
        any.unwrap_or_else(|e: sqlx::Error| {
            tracing::warn!(error = %e, "reading whether the log lost changes failed");
            false
        })
    }
}

/// Deletes what was handed in more than [`KEPT_DAYS`] ago.
pub async fn forget_old(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM lost_entries WHERE given_at < now() - make_interval(days => $1)")
        .bind(KEPT_DAYS)
        .execute(pool)
        .await?;
    Ok(())
}
