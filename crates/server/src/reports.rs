//! Reports of messages to a community's moderators.
//!
//! A report comes with no session, paid for with a token that names nobody
//! ([`crate::sealed`]): this server never learns who filed it, and bounds
//! their number by the tokens it gives out. The reporter seals the report
//! once, and the key to it to each moderator device's report key; this server
//! stores those, which message each report names, and when it was filed. It
//! hands each moderator device its copy, with its own record of the reported
//! message's sending device and epoch, against which the moderator's app
//! checks the message the report carries.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use moose_crypto::keys::PublicKey;
use moose_crypto::tokens::Class;
use moose_log::community::Community;
use moose_log::report::{MAX_BODY_BYTES, MAX_COPIES, MAX_COPY_BYTES, verify_report_key};
use moose_proto::v1::{self as pb, ErrorCode};
use sqlx::{PgPool, Row};

use crate::Outgoing;
use crate::account::steps::Session;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::events::Events;
use crate::sealed::{Paid, Tokens, check, pass};
use crate::told;

/// The most open reports one listing holds.
const MAX_LISTED: i64 = 200;
/// The most closed reports one listing holds.
const MAX_LISTED_CLOSED: i64 = 50;
/// The most bytes of reports' bodies one listing carries; with the envelopes it
/// fits in a frame with room to spare.
const MAX_LISTED_BODIES: i64 = 10 << 20;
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

/// Whether `r` has a body and at most so many copies of the key to it, each for
/// another device and no larger than they come.
fn well_formed(r: &pb::SubmitReport) -> bool {
    let devices: HashSet<&[u8]> = r.copies.iter().map(|c| c.device.as_slice()).collect();
    (1..=MAX_COPIES).contains(&r.copies.len())
        && devices.len() == r.copies.len()
        && (1..=MAX_BODY_BYTES).contains(&r.body.len())
        && r.copies
            .iter()
            .all(|c| (1..=MAX_COPY_BYTES).contains(&c.sealed.len()))
}

/// Those of `copies` to keep: none for `author`, who wrote what is reported,
/// where that is known. `None` where one is for a device that is none of
/// `moderators`'.
fn for_moderators<'a>(
    copies: &'a [pb::ReportCopy],
    moderators: &BTreeMap<PublicKey, Vec<PublicKey>>,
    author: Option<&PublicKey>,
) -> Option<Vec<&'a pb::ReportCopy>> {
    let of: BTreeMap<&[u8], &PublicKey> = moderators
        .iter()
        .flat_map(|(who, devices)| devices.iter().map(move |d| (&d.as_bytes()[..], who)))
        .collect();
    let owned = copies.iter().map(|c| Some((c, *of.get(&c.device[..])?)));
    let owned: Vec<_> = owned.collect::<Option<_>>()?;
    let kept = owned.into_iter().filter(|(_, who)| Some(*who) != author);
    Some(kept.map(|(copy, _)| copy).collect())
}

impl Reports {
    pub fn new(pool: PgPool, events: Arc<Events>) -> Self {
        Self { pool, events }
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

    /// The report keys of the devices of everybody who moderates some channel,
    /// for a member. Every app asks for them alike and never for one report
    /// ([`pb::GetReportKeys`]), so asking says nothing.
    pub async fn keys(
        &self,
        community: &CommunityService,
        now: u64,
    ) -> Result<pb::ReportKeys, Failure> {
        let of = |c: &Community| {
            let members = c.moderators(now).into_iter();
            let devices = members.filter_map(|who| c.members.get(&who));
            let devices = devices.flat_map(|m| m.account.devices().keys());
            devices.map(PublicKey::to_vec).collect::<Vec<_>>()
        };
        let devices = community.inspect(of).await.unwrap_or_default();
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

    /// Files a report about a stored message, sealed to moderator devices, by
    /// somebody who shows a token for it and a pass that reads the channel:
    /// that they are a member, and not which. One sent again after its answer
    /// was lost is stored once.
    pub async fn submit(
        &self,
        tokens: &Tokens,
        community: &CommunityService,
        r: &pb::SubmitReport,
        now: u64,
    ) -> Result<(), Failure> {
        let payment = r.payment.as_ref().ok_or_else(ApiError::malformed)?;
        if !well_formed(r) {
            return Err(ApiError::malformed().into());
        }
        // Before anything is judged: the message may be gone since, and the
        // token out of date.
        if Paid::done(&self.pool, payment)
            .await
            .map_err(ServerError::from)?
        {
            return Ok(());
        }
        let paid = check(tokens, community, Some(payment), Class::Report, 0, 1, now).await?;
        let (reader, _) = pass::reader(tokens, community, r.pass.as_ref(), r.channel, now).await?;
        let moderators = community.moderators(r.channel, now).await;
        let stored: Option<(Vec<u8>, i64)> = sqlx::query_as(
            "SELECT sender_device, server_time FROM messages WHERE space = $1 AND channel = $2 AND id = $3 AND NOT control AND NOT pins
               AND deleted_hash IS NULL",
        )
        .bind(i(community.space()))
        .bind(i(r.channel))
        .bind(i(r.message))
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let gone = || {
            ApiError::new(
                ErrorCode::NotFound,
                "This message is no longer here, so it can't be reported.",
            )
        };
        let (sender, _) = stored
            .filter(|(_, sent_at)| reader.reaches(u(*sent_at), now))
            .ok_or_else(gone)?;
        // A report never reaches who wrote the message. Of a message sent
        // sealed this server doesn't know who did: the reporter's app leaves
        // them out. Of one sent signed in it knows whose the device is.
        let author = community.holder_of(&sender).await;
        let copies = for_moderators(&r.copies, &moderators, author.as_ref())
            .ok_or_else(ApiError::not_permitted)?;
        if copies.is_empty() {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "The only moderator here wrote this message, so nobody else can take a report of it.",
            )
            .into());
        }
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        paid.spend(&mut tx).await?;
        // The message may be deleted meanwhile: the reference then fails,
        // and the report is refused as above.
        let id: Result<i64, sqlx::Error> = sqlx::query_scalar(
            "INSERT INTO reports (space, channel, message, created_at, body)
             VALUES ($1, $2, $3, $4, $5) RETURNING id",
        )
        .bind(i(community.space()))
        .bind(i(r.channel))
        .bind(i(r.message))
        .bind(i(now))
        .bind(&r.body)
        .fetch_one(&mut *tx)
        .await;
        let id = match id {
            Ok(id) => id,
            Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => {
                return Err(gone().into());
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
        let told = moderators
            .into_keys()
            .filter(|m| author.as_ref() != Some(m));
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
        // A listing fits in a frame: it ends where the bodies pass their
        // cap, and the rest come as these are closed. A sealed message's
        // envelope rides along; past its cap a report is still listed,
        // without it: its moderators see it, unconfirmed.
        let rows = sqlx::query(
            "SELECT id, channel, message, created_at, sealed, sender_device, epoch,
                    CASE WHEN envelopes <= $9 THEN envelope END, closed_at, closed_by, body
             FROM (SELECT r.id, r.channel, r.message, r.created_at, r.body, c.sealed, m.sender_device,
                          m.epoch, CASE WHEN m.sender_device = '' THEN m.envelope END AS envelope,
                          r.closed_at, r.closed_by,
                          sum(octet_length(r.body)) OVER listing AS bodies,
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
             WHERE bodies <= $8
             ORDER BY closed_at IS NOT NULL, id DESC",
        )
        .bind(i(community.space()))
        .bind(session.device.as_bytes().as_slice())
        .bind(&channels)
        .bind(MAX_LISTED)
        .bind(MAX_LISTED_CLOSED)
        .bind(g.closed)
        .bind(&own)
        .bind(MAX_LISTED_BODIES)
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
                body: r.get(10),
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

#[cfg(test)]
mod tests {
    use moose_crypto::keys::SigningKey;

    use super::*;

    fn copy(device: &PublicKey) -> pb::ReportCopy {
        pb::ReportCopy {
            device: device.to_vec(),
            sealed: vec![1; 104],
        }
    }

    #[test]
    fn a_copy_is_kept_for_each_moderator_but_who_wrote_the_message() {
        let key = || SigningKey::generate().public();
        let (ada, bo, adas, bos, other) = (key(), key(), [key(), key()], key(), key());
        let moderators = BTreeMap::from([(ada, adas.to_vec()), (bo, vec![bos])]);
        let copies = [copy(&adas[0]), copy(&bos), copy(&adas[1])];
        let kept = |author| {
            let kept = for_moderators(&copies, &moderators, author)?;
            Some(kept.iter().map(|c| c.device.clone()).collect::<Vec<_>>())
        };
        // Sent sealed, nobody knows who wrote it.
        assert_eq!(kept(None).unwrap().len(), 3);
        assert_eq!(kept(Some(&ada)).unwrap(), [bos.to_vec()]);
        assert_eq!(kept(Some(&other)).unwrap().len(), 3);
        // One for somebody who is no moderator spoils it.
        let stray = [copy(&bos), copy(&other)];
        assert_eq!(for_moderators(&stray, &moderators, None), None);
        let alone = [copy(&bos)];
        assert_eq!(for_moderators(&alone, &moderators, Some(&bo)), Some(vec![]));
    }

    #[test]
    fn a_report_is_no_larger_than_one_can_be() {
        let good = pb::SubmitReport {
            channel: 1,
            message: 2,
            copies: vec![copy(&SigningKey::generate().public())],
            body: vec![1; MAX_BODY_BYTES],
            ..Default::default()
        };
        assert!(well_formed(&good));
        let with = |change: fn(&mut pb::SubmitReport)| {
            let mut r = good.clone();
            change(&mut r);
            well_formed(&r)
        };
        assert!(!with(|r| r.body.push(1)));
        assert!(!with(|r| r.body.clear()));
        assert!(!with(|r| r.copies.clear()));
        assert!(!with(|r| r.copies.push(r.copies[0].clone())));
        assert!(!with(|r| r.copies[0].sealed = vec![1; MAX_COPY_BYTES + 1]));
        assert!(!with(|r| r.copies[0].sealed.clear()));
    }
}
