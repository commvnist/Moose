//! One transaction stores the governance log entry and all of its applicable
//! durable effects. Effect helpers borrow that transaction and leave commit
//! ownership with `commit_append`.
//!
//! The caller holds the state write lock through commit and publication or
//! reconciliation. A lost commit response is reconciled against PostgreSQL
//! before the tentative state can become visible.

use std::sync::atomic::Ordering;

use moose_crypto::keys::PublicKey;
use moose_log::community::{Community, Effect, EntryError};
use moose_proto::{Message as _, v1 as pb};
use sqlx::{PgConnection, Postgres, Transaction};

use super::{
    CommunityService, Failure, PendingAppend, ServerError, Stamp, gone_from, own_devices,
    record_presence, refused, store_key_packages, store_replica_servers,
};

const BAN_PREFIX_DAYS: i32 = 30;

impl CommunityService {
    pub(super) async fn sync_before_append(
        &self,
        state: &mut Option<Community>,
    ) -> Result<(), ServerError> {
        if self.events.is_shared() || self.append_may_have_landed.load(Ordering::Relaxed) {
            self.sync_locked(state).await?;
        }
        Ok(())
    }

    pub(super) async fn stored_entry_hash(
        &self,
        sequence: u64,
    ) -> Result<Option<Vec<u8>>, sqlx::Error> {
        sqlx::query_scalar("SELECT hash FROM governance_log WHERE space = $2 AND sequence = $1")
            .bind(sequence as i64)
            .bind(self.sql_space())
            .fetch_optional(&self.pool)
            .await
    }

    /// A missing commit response or a competing writer can leave memory
    /// behind PostgreSQL. Replay durable entries before reporting their outcome.
    pub(super) async fn reconcile_append(
        &self,
        state: &mut Option<Community>,
        accepted: pb::EntryAccepted,
        error: ServerError,
    ) -> Result<pb::EntryAccepted, Failure> {
        if self.sync_locked(state).await.is_err() {
            return Err(error.into());
        }
        let Ok(Some(hash)) = self.stored_entry_hash(accepted.sequence).await else {
            return Err(error.into());
        };
        // The row can become visible between the catch-up and the hash read.
        if state
            .as_ref()
            .is_none_or(|c| c.head_sequence < accepted.sequence)
            && self.sync_locked(state).await.is_err()
        {
            return Err(error.into());
        }
        if hash == accepted.hash {
            Ok(accepted)
        } else {
            Err(refused(&EntryError::WrongPrevious).into())
        }
    }

    /// Returns the other devices whose packages the append dropped on rejoin.
    /// The caller publishes the tentative state only after a confirmed commit.
    pub(super) async fn commit_append(
        &self,
        append: PendingAppend<'_>,
    ) -> Result<Vec<PublicKey>, Failure> {
        let applied = append.applied;
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        self.hold_space(&mut tx).await?;
        let stamp: String = sqlx::query_scalar(
            "INSERT INTO governance_log (space, sequence, hash, entry) VALUES ($4, $1, $2, $3)
             RETURNING pg_current_xact_id()::text",
        )
        .bind(applied.sequence as i64)
        .bind(applied.hash.as_slice())
        .bind(append.signed.encode_to_vec())
        .bind(self.sql_space())
        .fetch_one(&mut *tx)
        .await?;
        self.store_append_effects(&mut tx, &append).await?;
        let dropped = self.store_append_membership(&mut tx, &append).await?;
        self.append_may_have_landed.store(true, Ordering::Relaxed);
        if let Err(lost) = tx.commit().await {
            let joined = match &applied.effect {
                Effect::MemberJoined(member) => Some((*member, dropped)),
                _ => None,
            };
            self.sync_once_stored(Stamp::given(stamp), joined);
            return Err(lost.into());
        }
        self.append_may_have_landed.store(false, Ordering::Relaxed);
        Ok(dropped)
    }

    async fn store_append_effects(
        &self,
        tx: &mut PgConnection,
        append: &PendingAppend<'_>,
    ) -> Result<(), Failure> {
        let (applied, next, author, ip) = (append.applied, append.next, append.author, append.ip);
        match &applied.effect {
            Effect::MemberRemoved { member, banned } => {
                let key = member.as_bytes().as_slice();
                if *banned {
                    sqlx::query(
                        "INSERT INTO ban_prefixes (space, prefix, ban_sequence, expires_at)
                         SELECT $4, prefix, $2, now() + make_interval(days => $3)
                         FROM member_presence
                         WHERE space = $4 AND identity_key = $1 AND prefix IS NOT NULL",
                    )
                    .bind(key)
                    .bind(applied.sequence as i64)
                    .bind(BAN_PREFIX_DAYS)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query("DELETE FROM attestations WHERE space = $2 AND signer = $1")
                    .bind(key)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
            }
            Effect::MemberJoined(member) if member == author => {
                if let Some(ip) = ip {
                    record_presence(tx, self.space, member, ip).await?;
                }
            }
            Effect::IdentityRotated { old, new } => {
                // The member's network and attestations go with the key:
                // the network to the new key (taken afresh when the new
                // key submitted the change), the old key's attestations
                // dropped, since it attests nothing now.
                let (old, new) = (old.as_bytes().as_slice(), new.as_bytes().as_slice());
                sqlx::query("DELETE FROM member_presence WHERE space = $2 AND identity_key = $1")
                    .bind(new)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    "UPDATE member_presence SET identity_key = $2 WHERE space = $3 AND identity_key = $1",
                )
                .bind(old)
                .bind(new)
                .bind(self.sql_space())
                .execute(&mut *tx)
                .await?;
                sqlx::query("DELETE FROM attestations WHERE space = $2 AND signer = $1")
                    .bind(old)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                // Who appeared offline still does. What they said of
                // themselves was signed by a device of the old key.
                sqlx::query("DELETE FROM member_statuses WHERE space = $2 AND member = $1")
                    .bind(new)
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    "UPDATE member_statuses SET member = $2, sealed = NULL, tag = NULL
                     WHERE space = $3 AND member = $1",
                )
                .bind(old)
                .bind(new)
                .bind(self.sql_space())
                .execute(&mut *tx)
                .await?;
                // Nor does a new key bring anybody a new allowance.
                for change in [
                    "DELETE FROM commit_pace WHERE space = $3 AND identity = $2 AND $1 <> $2",
                    "UPDATE commit_pace SET identity = $2 WHERE space = $3 AND identity = $1",
                    "UPDATE commit_senders SET identity = $2 WHERE space = $3 AND identity = $1",
                    "UPDATE commit_senders SET start_by = $2 WHERE space = $3 AND start_by = $1",
                ] {
                    sqlx::query(change)
                        .bind(old)
                        .bind(new)
                        .bind(self.sql_space())
                        .execute(&mut *tx)
                        .await?;
                }
                if let (true, Some(ip)) = (new == author.as_bytes().as_slice(), ip) {
                    record_presence(tx, self.space, author, ip).await?;
                }
            }
            // The servers named to keep copies, as an index for network
            // peers asking which to copy: none once it moved away. This
            // server's community (space 0) has no row to index; peers are
            // answered from its state (network.rs).
            Effect::ReplicasChanged | Effect::HubMoved(_) if self.space != 0 => {
                sqlx::query("DELETE FROM space_replicas WHERE space = $1")
                    .bind(self.sql_space())
                    .execute(&mut *tx)
                    .await?;
                if matches!(applied.effect, Effect::ReplicasChanged) {
                    store_replica_servers(tx, self.space, &next.replica_servers).await?;
                }
            }
            Effect::MessageDeleted {
                channel,
                message_id,
            } => {
                let space = self.sql_space();
                crate::delivery::delete_message(tx, space, *channel, message_id).await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn store_append_membership(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        append: &PendingAppend<'_>,
    ) -> Result<Vec<PublicKey>, Failure> {
        let PendingAppend {
            before,
            next,
            applied,
            submitted,
            ..
        } = *append;
        // What is kept of the status of whoever the entry takes out; and of
        // a joiner's, from an earlier membership that ended while a version
        // ran that keeps none.
        let mut without: Vec<Vec<u8>> = gone_from(before, next)
            .iter()
            .map(PublicKey::to_vec)
            .collect();
        if let Effect::MemberJoined(member) = &applied.effect {
            without.push(member.to_vec());
        }
        if !without.is_empty() {
            sqlx::query("DELETE FROM member_statuses WHERE space = $1 AND member = ANY($2)")
                .bind(self.sql_space())
                .bind(&without)
                .execute(&mut **tx)
                .await?;
        }
        // Only a member publishes packages, so any a joiner's devices have
        // here are from an earlier membership, whose app state may be gone
        // ([`store_key_packages`]). A joining device's come with the entry;
        // the others publish theirs when they connect again, so the caller
        // closes the connections of those that had any here. One whose
        // packages the hourly sweep deleted while its member was out was
        // closed then. A relayed entry (a restored log given back) is old:
        // it drops none published since.
        let mut dropped = std::collections::BTreeSet::new();
        if let (Some((device, _)), Effect::MemberJoined(member)) = (submitted, &applied.effect) {
            let rows: Vec<Vec<u8>> = sqlx::query_scalar(
                "DELETE FROM key_packages WHERE space = $2 AND device_key = ANY($1) \
                 RETURNING device_key",
            )
            .bind(
                own_devices(next, member)
                    .iter()
                    .map(|d| d.to_vec())
                    .collect::<Vec<_>>(),
            )
            .bind(self.sql_space())
            .fetch_all(&mut **tx)
            .await?;
            dropped.extend(rows.iter().filter_map(|k| PublicKey::from_bytes(k).ok()));
            dropped.remove(device);
        }
        if let Some((device, Some(p))) = submitted {
            store_key_packages(tx, self.space, device, &p.packages, &p.last_resort).await?;
        }
        Ok(dropped.into_iter().collect())
    }
}
