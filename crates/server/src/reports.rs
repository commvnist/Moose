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

use moose_crypto::keys::PublicKey;
use moose_log::report::{MAX_COPIES, MAX_COPY_BYTES, verify_report_key};
use moose_log::wait;
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::{PgPool, Row};

use crate::Outgoing;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::events::Events;
use crate::identity::Session;
use crate::limits::Limiter;
use crate::told;

/// Reports a member may file in one space an hour, all at once.
const REPORTS_PER_HOUR: f64 = 10.0;
/// The most open reports one listing holds.
const MAX_LISTED: i64 = 200;
/// The most closed reports one listing holds.
const MAX_LISTED_CLOSED: i64 = 50;
/// The most bytes of sealed copies one listing carries; with the envelopes it
/// fits in a frame with room to spare.
const MAX_LISTED_COPIES: i64 = 10 << 20;
/// The most envelope bytes of sealed messages one listing carries.
const MAX_LISTED_ENVELOPES: i64 = 4 << 20;
/// Days a report is kept after it was filed, closed or not.
const KEPT_DAYS: i64 = 30;

/// In SQL: the message row `m` is held for an open report, whose evidence
/// it is, though its sender deleted it ([`crate::delivery::clear_deleted`]).
pub(crate) const HELD: &str = "EXISTS (SELECT 1 FROM reports r
     WHERE r.space = m.space AND r.message = m.id AND r.closed_at IS NULL)";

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
        .bind(moose_proto::Message::encode_to_vec(signed))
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
            .filter_map(|b| <pb::Signed as moose_proto::Message>::decode(b.as_slice()).ok())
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
        let stored: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT sender_device FROM messages WHERE space = $1 AND channel = $2 AND id = $3 AND NOT control AND NOT pins
               AND deleted_hash IS NULL",
        )
        .bind(i(community.space()))
        .bind(i(r.channel))
        .bind(i(r.message))
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let Some(sender) = stored else {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                "This message is no longer here, so it can't be reported.",
            )
            .into());
        };
        // A report never reaches who wrote the message. Of a message sent
        // sealed this server doesn't know who did: the reporter's app
        // leaves them out, and an app from before it did may not. Of one
        // sent signed in, whoever lists the device may be its author, so
        // none of them gets it.
        let holders = community.holders_of(&sender).await;
        let authors: HashSet<&[u8]> = holders
            .iter()
            .filter_map(|a| moderators.get(a))
            .flatten()
            .map(|d| d.as_bytes().as_slice())
            .collect();
        let copies: Vec<_> = r
            .copies
            .iter()
            .filter(|c| !authors.contains(c.device.as_slice()))
            .collect();
        if copies.is_empty() {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "The only moderator here wrote this message, so nobody else can take a report of it.",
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
        for copy in copies {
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
        let told = moderators.into_keys().filter(|m| !holders.contains(m));
        let tell = self.changed(community, told.collect());
        told::commit_and_tell(&self.pool, tx, tell)
            .await
            .map_err(ServerError::from)?;
        Ok(())
    }

    /// Open reports holding a copy for this device, in channels where its
    /// member holds Manage Messages now, newest first, then if asked for
    /// those closed: never one of a message this member's device sent.
    pub async fn list(
        &self,
        community: &CommunityService,
        session: &Session,
        g: &pb::GetReports,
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
        let own = community.devices_ever(&session.identity).await;
        // A listing fits in a frame: it ends where the copies pass their
        // cap, and the rest come as these are closed. A sealed message's
        // envelope rides along; past its cap a report is still listed,
        // without it: its moderators see it, unconfirmed.
        let rows = sqlx::query(
            "SELECT id, channel, message, created_at, sealed, sender_device, epoch,
                    CASE WHEN envelopes <= $9 THEN envelope END, closed_at, closed_by
             FROM (SELECT r.id, r.channel, r.message, r.created_at, c.sealed, m.sender_device,
                          m.epoch, CASE WHEN m.sender_device = '' THEN m.envelope END AS envelope,
                          r.closed_at, r.closed_by,
                          sum(octet_length(c.sealed)) OVER listing AS copies,
                          sum(CASE WHEN m.sender_device = '' THEN octet_length(m.envelope) END)
                              OVER listing AS envelopes
                   FROM (SELECT *, row_number() OVER (PARTITION BY closed_at IS NULL ORDER BY id DESC) AS n
                         FROM reports r
                         WHERE space = $1 AND channel = ANY($3) AND ($6 OR closed_at IS NULL)
                           AND EXISTS (SELECT 1 FROM report_copies c
                                       WHERE c.space = r.space AND c.report = r.id AND c.device = $2)) r
                   JOIN report_copies c ON c.space = r.space AND c.report = r.id AND c.device = $2
                   JOIN messages m ON m.space = r.space AND m.id = r.message
                   WHERE r.n <= CASE WHEN r.closed_at IS NULL THEN $4 ELSE $5 END
                     AND NOT (m.sender_device = ANY($7))
                   WINDOW listing AS (ORDER BY r.closed_at IS NOT NULL, r.id DESC)) l
             WHERE copies <= $8
             ORDER BY closed_at IS NOT NULL, id DESC",
        )
        .bind(i(community.space()))
        .bind(session.device.as_bytes().as_slice())
        .bind(&channels)
        .bind(MAX_LISTED)
        .bind(MAX_LISTED_CLOSED)
        .bind(g.closed)
        .bind(&own)
        .bind(MAX_LISTED_COPIES)
        .bind(MAX_LISTED_ENVELOPES)
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let reports = rows
            .iter()
            .map(|r| pb::Report {
                id: u(r.get(0)),
                channel: u(r.get(1)),
                message: u(r.get(2)),
                created_at: u(r.get(3)),
                sealed: r.get(4),
                sender_device: r.get(5),
                epoch: u(r.get(6)),
                envelope: r.get::<Option<Vec<u8>>, _>(7).unwrap_or_default(),
                closed_at: r.get::<Option<i64>, _>(8).map_or(0, u),
                closed_by: r.get::<Option<Vec<u8>>, _>(9).unwrap_or_default(),
            })
            .collect();
        Ok(pb::Reports { reports })
    }

    /// Closes a report for every moderator: by one who was given a copy,
    /// and whose own message it isn't about.
    pub async fn close(
        &self,
        community: &CommunityService,
        session: &Session,
        c: &pb::CloseReport,
        now: u64,
    ) -> Result<(), Failure> {
        let own = community.devices_ever(&session.identity).await;
        let row = sqlx::query(
            "SELECT r.channel, m.sender_device = ANY($3),
                    EXISTS (SELECT 1 FROM report_copies c
                            WHERE c.space = r.space AND c.report = r.id AND c.device = ANY($3))
             FROM reports r JOIN messages m ON m.space = r.space AND m.id = r.message
             WHERE r.space = $1 AND r.id = $2 AND r.closed_at IS NULL",
        )
        .bind(i(community.space()))
        .bind(i(c.id))
        .bind(&own)
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?
        .ok_or_else(closed)?;
        let moderators = community.moderators(u(row.get(0)), now).await;
        let (wrote, given): (bool, bool) = (row.get(1), row.get(2));
        if wrote || !given || !moderators.contains_key(&session.identity) {
            return Err(ApiError::not_permitted().into());
        }
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let done = sqlx::query(
            "UPDATE reports SET closed_at = $3, closed_by = $4
             WHERE space = $1 AND id = $2 AND closed_at IS NULL",
        )
        .bind(i(community.space()))
        .bind(i(c.id))
        .bind(i(now))
        .bind(session.identity.as_bytes().as_slice())
        .execute(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        if done.rows_affected() == 0 {
            return Err(closed().into());
        }
        let tell = self.changed(community, moderators.into_keys().collect());
        told::commit_and_tell(&self.pool, tx, tell)
            .await
            .map_err(ServerError::from)?;
        // What was kept for it of a message its sender deleted goes now, or
        // with the hourly upkeep.
        let mut conn = self.pool.acquire().await.map_err(ServerError::from)?;
        crate::delivery::clear_deleted(&mut conn, i(community.space()), 0)
            .await
            .map_err(ServerError::from)?;
        Ok(())
    }

    /// Tells `moderators` that the open reports changed.
    fn changed(
        &self,
        community: &CommunityService,
        moderators: BTreeSet<PublicKey>,
    ) -> impl Future<Output = ()> + Send + 'static {
        let event = pb::event::Event::ReportsChanged(pb::ReportsChanged {});
        let told = Outgoing::to_these(community.space(), moderators, event);
        let events = self.events.clone();
        async move { events.send(told) }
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

/// Removes reports filed more than 30 days ago, in every space.
pub async fn expire(pool: &PgPool, now: u64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM reports WHERE created_at < $1")
        .bind(i(now).saturating_sub(KEPT_DAYS * 86_400))
        .execute(pool)
        .await
        .map(|_| ())
}
