//! Key links: for each channel, the key before a step of its group sealed
//! under the key after it, so that whoever has the newest reads on from there
//! to the first, and asks nobody (`moose_e2ee::links`).
//!
//! The server opens none of them, so it can't tell a good one from a bad one.
//! What it sees to is that one person alone can't fill a step: at most
//! [`PLACES`] stand for each, one from each account. Nor does it let a commit
//! fail for its links: those that lead nowhere are left out, and whoever holds
//! the keys puts others there.
//!
//! They are given to those who may read the channel's history and to nobody
//! else: in a community by a pass that names no one, so that it isn't seen who
//! goes back.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use moose_crypto::keys::PublicKey;
use moose_proto::v1 as pb;
use sha2::{Digest as _, Sha256};
use sqlx::Row as _;

use super::{Delivery, Reader, i, sp, u};
use crate::account::steps::Session;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};

/// The most links of one answer: a year of a busy channel takes four.
pub const PAGE: u32 = 10_000;
/// The most put at once, for one channel.
pub const PUT_AT_ONCE: usize = 64;
/// How many stand for one step.
pub const PLACES: i64 = 4;
/// A nonce, a key and its tag.
pub const SEALED_BYTES: usize = 24 + 32 + 16;
/// What one costs to send beside what it seals.
const FRAME_BYTES: usize = 16;
/// After so long a mark says of nobody any more that they gave a link.
const MARKS_LAST: Duration = Duration::from_secs(7 * 86_400);

/// Who gave which link, as far as one account mustn't take a step's places:
/// marked with a key that is in no database and lasts [`MARKS_LAST`].
pub(super) struct Givers(Mutex<([u8; 32], Instant)>);

impl Default for Givers {
    fn default() -> Self {
        Self(Mutex::new((crate::random_bytes(), Instant::now())))
    }
}

impl Givers {
    /// Of each step its own, so that two don't show to be by one person.
    fn mark(&self, space: i64, channel: u64, to: u64, who: &PublicKey) -> Vec<u8> {
        let mut key = self.0.lock().expect("givers lock");
        if key.1.elapsed() > MARKS_LAST {
            *key = (crate::random_bytes(), Instant::now());
        }
        let mark = Sha256::new()
            .chain_update(b"moose link giver")
            .chain_update(key.0)
            .chain_update(space.to_be_bytes())
            .chain_update(channel.to_be_bytes())
            .chain_update(to.to_be_bytes())
            .chain_update(who.as_bytes())
            .finalize();
        mark[..16].to_vec()
    }
}

/// What the links of a commit cost of its sender's allowance.
pub(super) fn bytes(links: &[pb::KeyLink]) -> usize {
    links.len() * (SEALED_BYTES + FRAME_BYTES)
}

fn fits(link: &pb::KeyLink) -> bool {
    link.sealed.len() == SEALED_BYTES
        && link.from_epoch < link.to_epoch
        && i64::try_from(link.to_epoch).is_ok()
}

/// A run of a channel in one group: the channel's epoch and the group's that
/// it starts at.
#[derive(Clone, Copy)]
struct Segment {
    channel_start: u64,
    group: u64,
    group_start: u64,
}

impl Delivery {
    /// Keeps the links that came with the commit that took `group` to epoch
    /// `epoch`, in its transaction, once the segments it starts are noted.
    pub(super) async fn keep_links(
        &self,
        community: &CommunityService,
        session: &Session,
        (group, epoch): (u64, u64),
        links: &[pb::KeyLink],
        tx: &mut sqlx::PgConnection,
    ) -> Result<(), ServerError> {
        if links.is_empty() {
            return Ok(());
        }
        let channels: Vec<i64> = community.group(group).map_or_else(Vec::new, |g| {
            g.channels.iter().map(|&channel| i(channel)).collect()
        });
        let space = sp(community);
        let current: Vec<(i64, i64, i64, i64)> = sqlx::query_as(
            "SELECT DISTINCT ON (channel) channel, channel_start, group_name, group_start
             FROM group_segments WHERE space = $1 AND channel = ANY($2)
             ORDER BY channel, channel_start DESC",
        )
        .bind(space)
        .bind(&channels)
        .fetch_all(&mut *tx)
        .await?;
        let current: BTreeMap<u64, Segment> = current
            .into_iter()
            .map(|(channel, channel_start, group, group_start)| {
                let segment = Segment {
                    channel_start: u(channel_start),
                    group: u(group),
                    group_start: u(group_start),
                };
                (u(channel), segment)
            })
            .collect();
        let mut of = BTreeSet::new();
        let leads = |link: &&pb::KeyLink| {
            let Some(s) = current.get(&link.channel).filter(|s| s.group == group) else {
                return false;
            };
            let Some(since) = epoch.checked_sub(s.group_start) else {
                return false;
            };
            fits(link)
                && link.to_epoch == s.channel_start + since
                && (since == 0 || link.from_epoch + 1 == link.to_epoch)
        };
        let kept: Vec<&pb::KeyLink> = links
            .iter()
            .filter(leads)
            .filter(|link| of.insert(link.channel))
            .collect();
        self.insert(space, session, &kept, tx).await
    }

    /// Keeps the links a device puts where none that stands is good.
    pub async fn put_links(
        &self,
        community: &CommunityService,
        session: &Session,
        put: &pb::PutKeyLinks,
    ) -> Result<(), Failure> {
        let Some(channel) = put.links.first().map(|link| link.channel) else {
            return Err(ApiError::malformed().into());
        };
        let one = |link: &pb::KeyLink| link.channel == channel && fits(link);
        if put.links.len() > PUT_AT_ONCE || !put.links.iter().all(one) {
            return Err(ApiError::malformed().into());
        }
        if !community.reads_older(channel, &session.device) {
            return Err(ApiError::not_permitted().into());
        }
        let space = sp(community);
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let segments: Vec<(i64, i64, i64)> = sqlx::query_as(
            "SELECT channel_start, group_name, group_start FROM group_segments
             WHERE space = $1 AND channel = $2 ORDER BY channel_start",
        )
        .bind(space)
        .bind(i(channel))
        .fetch_all(&mut *tx)
        .await
        .map_err(ServerError::from)?;
        let (Some(&first), Some(&(start, group, group_start))) =
            (segments.first(), segments.last())
        else {
            return Ok(());
        };
        let epoch: Option<i64> =
            sqlx::query_scalar("SELECT epoch FROM groups WHERE space = $1 AND channel = $2")
                .bind(space)
                .bind(group)
                .fetch_optional(&mut *tx)
                .await
                .map_err(ServerError::from)?;
        let now = u(start) + u(epoch.unwrap_or(0)).saturating_sub(u(group_start));
        let starts: BTreeSet<u64> = segments.iter().map(|(start, ..)| u(*start)).collect();
        let leads = |link: &&pb::KeyLink| {
            (u(first.0)..=now).contains(&link.to_epoch)
                && (link.from_epoch + 1 == link.to_epoch || starts.contains(&link.to_epoch))
        };
        let kept: Vec<&pb::KeyLink> = put.links.iter().filter(leads).collect();
        self.charge(&mut tx, session, bytes(&put.links)).await?;
        self.insert(space, session, &kept, &mut tx).await?;
        tx.commit().await.map_err(ServerError::from)?;
        Ok(())
    }

    /// Two that come at the same moment may both find the last place free:
    /// one more then stands there, and readers try that too.
    async fn insert(
        &self,
        space: i64,
        session: &Session,
        links: &[&pb::KeyLink],
        tx: &mut sqlx::PgConnection,
    ) -> Result<(), ServerError> {
        let of = |f: fn(&pb::KeyLink) -> i64| links.iter().map(|link| f(link)).collect::<Vec<_>>();
        let marks: Vec<Vec<u8>> = links
            .iter()
            .map(|l| {
                let (to, who) = (l.to_epoch, &session.identity);
                self.givers.mark(space, l.channel, to, who)
            })
            .collect();
        let sealed: Vec<&[u8]> = links.iter().map(|link| link.sealed.as_slice()).collect();
        sqlx::query(
            "INSERT INTO key_links (space, channel, to_epoch, from_epoch, giver, sealed)
             SELECT $1, n.channel, n.to_epoch, n.from_epoch, n.giver, n.sealed
             FROM unnest($2::bigint[], $3::bigint[], $4::bigint[], $5::bytea[], $6::bytea[])
                 AS n (channel, to_epoch, from_epoch, giver, sealed)
             WHERE (SELECT count(*) FROM key_links k WHERE k.space = $1
                    AND k.channel = n.channel AND k.to_epoch = n.to_epoch) < $7
             ON CONFLICT DO NOTHING",
        )
        .bind(space)
        .bind(of(|l| i(l.channel)))
        .bind(of(|l| i(l.to_epoch)))
        .bind(of(|l| i(l.from_epoch)))
        .bind(&marks)
        .bind(&sealed)
        .bind(PLACES)
        .execute(tx)
        .await?;
        Ok(())
    }

    /// The links `g` asks for, for whom `reader` stands.
    pub async fn links(
        &self,
        community: &CommunityService,
        reader: &Reader,
        g: &pb::GetKeyLinks,
    ) -> Result<pb::KeyLinks, Failure> {
        if !reader.reads_all_of(g.channel) {
            return Err(ApiError::not_permitted().into());
        }
        let limit = match g.limit {
            0 => PAGE,
            limit => limit.min(PAGE),
        };
        let bound = |epoch| i64::try_from(epoch).unwrap_or(i64::MAX);
        // So many more as the last step may have beside the one at the end.
        let asked = i64::from(limit) + PLACES * 2;
        let rows: Vec<(i64, i64, Vec<u8>)> = sqlx::query_as(
            "SELECT to_epoch, from_epoch, sealed FROM key_links
             WHERE space = $1 AND channel = $2 AND to_epoch <= $3 AND to_epoch > $4
             ORDER BY to_epoch DESC LIMIT $5",
        )
        .bind(sp(community))
        .bind(i(g.channel))
        .bind(bound(g.through))
        .bind(bound(g.above))
        .bind(asked)
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        // A step is given whole.
        let end = match rows.get(limit as usize - 1) {
            Some((last, ..)) => rows.partition_point(|(to, ..)| to >= last),
            None => rows.len(),
        };
        let links = rows[..end].iter().map(|(to, from, sealed)| pb::KeyLink {
            channel: g.channel,
            from_epoch: u(*from),
            to_epoch: u(*to),
            sealed: sealed.clone(),
        });
        Ok(pb::KeyLinks {
            links: links.collect(),
            more: end < rows.len(),
        })
    }

    /// The links that stand for the epochs that `group`'s commits from
    /// `first` to `last` start, by the commit's own epoch: of the channels it
    /// carries whose history the asking device may read.
    pub(super) async fn links_of_commits(
        &self,
        community: &CommunityService,
        session: &Session,
        group: u64,
        (first, last): (u64, u64),
    ) -> Result<BTreeMap<u64, Vec<pb::KeyLink>>, ServerError> {
        let reads = |channel: &&u64| community.reads_older(**channel, &session.device);
        let channels: Vec<i64> = community.group(group).map_or_else(Vec::new, |g| {
            g.channels.iter().filter(reads).map(|&c| i(c)).collect()
        });
        if channels.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows = sqlx::query(
            "SELECT s.group_start + k.to_epoch - s.channel_start - 1,
                    k.channel, k.from_epoch, k.to_epoch, k.sealed
             FROM (SELECT DISTINCT ON (channel) channel, channel_start, group_name, group_start
                   FROM group_segments WHERE space = $1 AND channel = ANY($2)
                   ORDER BY channel, channel_start DESC) s
             JOIN key_links k ON k.space = $1 AND k.channel = s.channel
                 AND k.to_epoch >= s.channel_start
                 AND k.to_epoch BETWEEN s.channel_start + $4 + 1 - s.group_start
                                    AND s.channel_start + $5 + 1 - s.group_start
             WHERE s.group_name = $3",
        )
        .bind(sp(community))
        .bind(&channels)
        .bind(i(group))
        .bind(i(first))
        .bind(i(last))
        .fetch_all(&self.pool)
        .await?;
        let mut of = BTreeMap::<u64, Vec<pb::KeyLink>>::new();
        for row in rows {
            of.entry(u(row.get(0))).or_default().push(pb::KeyLink {
                channel: u(row.get(1)),
                from_epoch: u(row.get(2)),
                to_epoch: u(row.get(3)),
                sealed: row.get(4),
            });
        }
        Ok(of)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_of_one_step_and_one_person() {
        let who = |n| moose_crypto::keys::SigningKey::from_seed(&[n; 32]).public();
        let givers = Givers::default();
        let mark = givers.mark(0, 7, 3, &who(1));
        assert_eq!(mark, givers.mark(0, 7, 3, &who(1)));
        for other in [
            givers.mark(0, 7, 3, &who(2)),
            givers.mark(0, 7, 4, &who(1)),
            givers.mark(0, 8, 3, &who(1)),
            givers.mark(1, 7, 3, &who(1)),
            Givers::default().mark(0, 7, 3, &who(1)),
        ] {
            assert_ne!(mark, other);
        }
    }
}
