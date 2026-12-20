//! Reports of messages to a community's moderators.
//!
//! A reporter seals a copy of the report to each moderator device's report
//! key; this server stores the copies, which message each report names,
//! and when it was filed, never who filed it. It hands each moderator
//! device its copies, with its own record of the reported message's
//! sending device and epoch, against which the moderator's app checks the
//! message the copy carries.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use comvoip_core::keys::PublicKey;
use comvoip_core::report::{MAX_COPIES, MAX_COPY_BYTES, verify_report_key};
use comvoip_core::wait;
use comvoip_proto::v1::{self as pb, ErrorCode};
use sqlx::{PgPool, Row};

use crate::Outgoing;
use crate::bus::Events;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::identity::Session;
use crate::limits::Limiter;

/// Reports a member may file in one space an hour, all at once.
const REPORTS_PER_HOUR: f64 = 10.0;
/// The most open reports one listing holds.
const MAX_LISTED: i64 = 200;
/// The most envelope bytes of sealed messages one listing carries.
const MAX_LISTED_ENVELOPES: usize = 4 << 20;
/// Days an open report is kept before it is removed unclosed.
const KEPT_DAYS: i64 = 30;

/// In SQL: the message row `m` is held for a report, whose evidence it is,
/// though its sender deleted it ([`crate::delivery::clear_deleted`]).
pub(crate) const HELD: &str =
    "EXISTS (SELECT 1 FROM reports r WHERE r.space = m.space AND r.message = m.id)";

pub struct Reports {
    pool: PgPool,
    events: Arc<Events>,
    /// Reports filed per member and space. Kept in memory, so it starts
    /// full again when the process restarts, and each process of several
    /// counts apart: it bounds what one member stores, not exactly.
    filed: Limiter<(u64, PublicKey)>,
}

fn i(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

fn closed() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "This report is already closed. Refresh the list of reports.",
    )
}

impl Reports {
    pub fn new(pool: PgPool, events: Arc<Events>) -> Self {
        Self {
            pool,
            events,
            filed: Limiter::new(REPORTS_PER_HOUR / 3600.0, REPORTS_PER_HOUR),
        }
    }

    /// Stores this device's report key, which it signed, replacing any
    /// earlier one.
    pub async fn set_key(&self, session: &Session, s: &pb::SetReportKey) -> Result<(), Failure> {
        let signed = s.key.as_ref().ok_or_else(ApiError::malformed)?;
        let refused = || {
            ApiError::new(
                ErrorCode::BadSignature,
                "This device's report key doesn't verify. Sign in again on this device.",
            )
        };
        let (device, _) = verify_report_key(signed).map_err(|_| refused())?;
        if device != session.device {
            return Err(refused().into());
        }
        sqlx::query(
            "INSERT INTO report_keys (device, signed) VALUES ($1, $2)
             ON CONFLICT (device) DO UPDATE SET signed = EXCLUDED.signed, updated_at = now()",
        )
        .bind(device.as_bytes().as_slice())
        .bind(comvoip_proto::Message::encode_to_vec(signed))
        .execute(&self.pool)
        .await
        .map_err(ServerError::from)?;
        Ok(())
    }

    /// The report keys of the moderator devices of `channel`, for a device
    /// that reads it.
    pub async fn keys(
        &self,
        community: &CommunityService,
        session: &Session,
        g: &pb::GetReportKeys,
        now: u64,
    ) -> Result<pb::ReportKeys, Failure> {
        if !community.is_reader(g.channel, &session.device) {
            return Err(ApiError::not_permitted().into());
        }
        let devices: Vec<Vec<u8>> = community
            .moderators(g.channel, now)
            .await
            .into_values()
            .flatten()
            .map(|d| d.as_bytes().to_vec())
            .collect();
        let rows: Vec<Vec<u8>> =
            sqlx::query_scalar("SELECT signed FROM report_keys WHERE device = ANY($1)")
                .bind(&devices)
                .fetch_all(&self.pool)
                .await
                .map_err(ServerError::from)?;
        let keys = rows
            .iter()
            .filter_map(|b| <pb::Signed as comvoip_proto::Message>::decode(b.as_slice()).ok())
            .collect();
        Ok(pb::ReportKeys { keys })
    }

    /// Files a report about a stored message, sealed to moderator devices.
    pub async fn submit(
        &self,
        community: &CommunityService,
        session: &Session,
        r: &pb::SubmitReport,
        now: u64,
    ) -> Result<(), Failure> {
        let devices: HashSet<&[u8]> = r.copies.iter().map(|c| c.device.as_slice()).collect();
        if r.copies.is_empty()
            || r.copies.len() > MAX_COPIES
            || devices.len() != r.copies.len()
            || r.copies
                .iter()
                .any(|c| c.sealed.is_empty() || c.sealed.len() > MAX_COPY_BYTES)
        {
            return Err(ApiError::malformed().into());
        }
        if !community.is_reader(r.channel, &session.device) {
            return Err(ApiError::not_permitted().into());
        }
        let moderators = community.moderators(r.channel, now).await;
        let allowed: HashSet<&[u8]> = moderators
            .values()
            .flatten()
            .map(|d| d.as_bytes().as_slice())
            .collect();
        if !devices.is_subset(&allowed) {
            return Err(ApiError::not_permitted().into());
        }
        let stored: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM messages WHERE space = $1 AND channel = $2 AND id = $3 AND NOT control AND NOT pins
               AND deleted_hash IS NULL",
        )
        .bind(i(community.space()))
        .bind(i(r.channel))
        .bind(i(r.message))
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        if stored.is_none() {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                "This message is no longer here, so it can't be reported.",
            )
            .into());
        }
        self.filed
            .take(
                &(community.space(), session.identity),
                std::time::Instant::now(),
            )
            .map_err(|wait| {
                ApiError::new(
                    ErrorCode::RateLimited,
                    format!(
                        "You've sent a lot of reports. You can send another {}.",
                        wait::after(wait)
                    ),
                )
            })?;
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        // The message may be deleted meanwhile: the reference then fails,
        // and the report is refused as above.
        let id: Result<i64, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO reports (space, channel, message, created_at)
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(i(community.space()))
        .bind(i(r.channel))
        .bind(i(r.message))
        .bind(i(now))
        .fetch_one(&mut *tx)
        .await;
        let id = match id {
            Ok(id) => id,
            Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => {
                return Err(ApiError::new(
                    ErrorCode::NotFound,
                    "This message is no longer here, so it can't be reported.",
                )
                .into());
            }
            Err(e) => return Err(ServerError::from(e).into()),
        };
        for copy in &r.copies {
            sqlx::query(
                "INSERT INTO report_copies (space, report, device, sealed) VALUES ($1, $2, $3, $4)",
            )
            .bind(i(community.space()))
            .bind(id)
            .bind(&copy.device)
            .bind(&copy.sealed)
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        }
        tx.commit().await.map_err(ServerError::from)?;
        self.changed(community, moderators.into_keys().collect());
        Ok(())
    }

    /// Open reports holding a copy for this device, in channels where its
    /// member holds Manage Messages now, newest first.
    pub async fn list(
        &self,
        community: &CommunityService,
        session: &Session,
        now: u64,
    ) -> Result<pb::Reports, Failure> {
        let channels: Vec<i64> = community
            .moderated_channels(&session.identity, now)
            .await
            .into_iter()
            .map(i)
            .collect();
        if channels.is_empty() {
            return Ok(pb::Reports::default());
        }
        let rows = sqlx::query(
            "SELECT r.id, r.channel, r.message, r.created_at, c.sealed, m.sender_device, m.epoch,
                    CASE WHEN m.sender_device = '' THEN m.envelope END
             FROM report_copies c
             JOIN reports r ON r.space = c.space AND r.id = c.report
             JOIN messages m ON m.space = r.space AND m.id = r.message
             WHERE c.space = $1 AND c.device = $2 AND r.channel = ANY($3)
             ORDER BY r.id DESC LIMIT $4",
        )
        .bind(i(community.space()))
        .bind(session.device.as_bytes().as_slice())
        .bind(&channels)
        .bind(MAX_LISTED)
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        // A sealed message's envelope rides along, up to a cap that keeps
        // the answer within a frame.
        let mut envelopes = 0;
        let reports = rows
            .iter()
            .map(|r| {
                let mut envelope: Option<Vec<u8>> = r.get(7);
                // Past the cap a report is still listed, without the
                // envelope: its moderators see it, unconfirmed.
                envelopes += envelope.as_ref().map_or(0, Vec::len);
                if envelopes > MAX_LISTED_ENVELOPES {
                    envelope = None;
                }
                pb::Report {
                    id: u(r.get(0)),
                    channel: u(r.get(1)),
                    message: u(r.get(2)),
                    created_at: u(r.get(3)),
                    sealed: r.get(4),
                    sender_device: r.get(5),
                    epoch: u(r.get(6)),
                    envelope: envelope.unwrap_or_default(),
                }
            })
            .collect();
        Ok(pb::Reports { reports })
    }

    /// Closes a report for every moderator.
    pub async fn close(
        &self,
        community: &CommunityService,
        session: &Session,
        c: &pb::CloseReport,
        now: u64,
    ) -> Result<(), Failure> {
        let channel: Option<i64> =
            sqlx::query_scalar("SELECT channel FROM reports WHERE space = $1 AND id = $2")
                .bind(i(community.space()))
                .bind(i(c.id))
                .fetch_optional(&self.pool)
                .await
                .map_err(ServerError::from)?;
        let channel = u(channel.ok_or_else(closed)?);
        let moderators = community.moderators(channel, now).await;
        if !moderators.contains_key(&session.identity) {
            return Err(ApiError::not_permitted().into());
        }
        let removed = sqlx::query("DELETE FROM reports WHERE space = $1 AND id = $2")
            .bind(i(community.space()))
            .bind(i(c.id))
            .execute(&self.pool)
            .await
            .map_err(ServerError::from)?;
        if removed.rows_affected() == 0 {
            return Err(closed().into());
        }
        // What was kept for it of a message its sender deleted goes now.
        let mut conn = self.pool.acquire().await.map_err(ServerError::from)?;
        crate::delivery::clear_deleted(&mut conn, i(community.space()), 0)
            .await
            .map_err(ServerError::from)?;
        self.changed(community, moderators.into_keys().collect());
        Ok(())
    }

    /// Tells `moderators` that the open reports changed.
    fn changed(&self, community: &CommunityService, moderators: BTreeSet<PublicKey>) {
        self.events.send(Outgoing::to_these(
            community.space(),
            moderators,
            pb::event::Event::ReportsChanged(pb::ReportsChanged {}),
        ));
    }
}

/// Deletes the report keys of devices in none of `spaces`, a day after the
/// device gave its key: one that joins gives it again when it next connects.
pub async fn expire_keys(pool: &PgPool, spaces: &[&CommunityService]) -> Result<(), sqlx::Error> {
    const OLD: &str = "updated_at < now() - interval '1 day'";
    let old: Vec<Vec<u8>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT device FROM report_keys WHERE {OLD}"
    )))
    .fetch_all(pool)
    .await?;
    let mut old: HashSet<Vec<u8>> = old.into_iter().collect();
    for space in spaces {
        if old.is_empty() {
            return Ok(());
        }
        let old = &mut old;
        space
            .with_member_devices(|devices| async move {
                for device in devices {
                    old.remove(&device);
                }
            })
            .await;
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM report_keys WHERE {OLD} AND device = ANY($1)"
    )))
    .bind(old.into_iter().collect::<Vec<_>>())
    .execute(pool)
    .await
    .map(|_| ())
}

/// Removes open reports filed more than 30 days ago, in every space.
pub async fn expire(pool: &PgPool, now: u64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM reports WHERE created_at < $1")
        .bind(i(now).saturating_sub(KEPT_DAYS * 86_400))
        .execute(pool)
        .await
        .map(|_| ())
}
