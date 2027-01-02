//! Key links: for each channel, the key before a step of its group sealed
//! under the key after it, so that whoever has the newest reads on from there
//! to the first, and asks nobody (`moose_e2ee::links`).
//!
//! The server opens none of them, so it can't tell a good one from a bad one.
//! What it sees to is that one person alone can't fill a step: [`PLACES`] are
//! there for each, one for each account, and [`KEPT_PLACES`] more for who may
//! manage the channel, whose links are given out first. Nor are there any but of
//! steps that were ([`Runs`]), or one could fill thousands below where the
//! server counts on after a backup. Nor does it let a commit
//! fail for its links: those that lead nowhere are left out, and whoever holds
//! the keys puts others there.
//!
//! They are given to those who may read the channel's history and to nobody
//! else: in a community by a pass that names no one, so that it isn't seen who
//! goes back. Signed in an app only looks whether they are good.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use moose_crypto::keys::PublicKey;
use moose_log::permissions::Permissions;
use moose_proto::v1 as pb;
use sha2::{Digest as _, Sha256};
use sqlx::Row as _;

use super::{Delivery, MAX_COMMITS_PAGE_BYTES, Reader, i, sp, u};
use crate::account::steps::Session;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};

/// The most links of one answer: a year of a busy channel takes four.
pub const PAGE: u32 = 10_000;
/// The most put at once, for one channel.
pub const PUT_AT_ONCE: usize = 64;
/// How many stand for one step from whoever may read the history.
pub const PLACES: i64 = 4;
/// How many more from who may manage the channel, or owns the conversation.
pub const KEPT_PLACES: i64 = 2;
/// How many stand for one step at most.
const ALL_PLACES: usize = (PLACES + KEPT_PLACES) as usize;
/// A nonce, a key and its tag.
pub const SEALED_BYTES: usize = 24 + 32 + 16;
/// What one costs to send beside what it seals.
const FRAME_BYTES: usize = 16;
/// What one takes of a page.
const ONE_BYTES: usize = SEALED_BYTES + FRAME_BYTES;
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
    links.len() * ONE_BYTES
}

fn fits(link: &pb::KeyLink) -> bool {
    link.sealed.len() == SEALED_BYTES
        && link.from_epoch < link.to_epoch
        && i64::try_from(link.to_epoch).is_ok()
}

/// A run of a channel in one group: the channel's epoch and the group's that
/// it starts at, and the channel's last one there.
#[derive(Clone, Copy)]
struct Run {
    start: u64,
    group: u64,
    group_start: u64,
    last: u64,
}

/// A channel's runs, the first first.
#[derive(Default)]
struct Runs(Vec<Run>);

impl Runs {
    /// The run that holds step `to`, if that was one: between two runs there may
    /// be some that never were, as a server put back to a backup counts on from
    /// further up.
    fn at(&self, to: u64) -> Option<&Run> {
        let after = self.0.partition_point(|run| run.start <= to);
        let run = self.0.get(after.checked_sub(1)?)?;
        (to <= run.last).then_some(run)
    }

    /// Whether `link` leads where one may: from a step that was, and to the one
    /// right before, of which who began a run has a key of their own; or from the
    /// first of a run to any before it: who began that may have been in none of
    /// the last ones.
    fn lead(&self, link: &pb::KeyLink) -> bool {
        let may = |to: &Run| {
            link.from_epoch + 1 == link.to_epoch
                || to.start == link.to_epoch && self.at(link.from_epoch).is_some()
        };
        fits(link) && self.at(link.to_epoch).is_some_and(may)
    }
}

/// The runs of each of `channels`.
async fn runs(
    tx: &mut sqlx::PgConnection,
    space: i64,
    channels: &[i64],
) -> Result<BTreeMap<u64, Runs>, sqlx::Error> {
    // One that wasn't noted ended right before the next, and the one that goes
    // on is where its group is.
    let rows: Vec<(i64, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT s.channel, s.channel_start, s.group_name, s.group_start,
                coalesce(s.last_epoch,
                    lead(s.channel_start) OVER (PARTITION BY s.channel ORDER BY s.channel_start) - 1,
                    s.channel_start + greatest(coalesce(g.epoch, 0) - s.group_start, 0))
         FROM group_segments s
         LEFT JOIN groups g ON g.space = s.space AND g.channel = s.group_name
         WHERE s.space = $1 AND s.channel = ANY($2)
         ORDER BY s.channel, s.channel_start",
    )
    .bind(space)
    .bind(channels)
    .fetch_all(tx)
    .await?;
    let mut of = BTreeMap::<u64, Runs>::new();
    for (channel, start, group, group_start, last) in rows {
        of.entry(u(channel)).or_default().0.push(Run {
            start: u(start),
            group: u(group),
            group_start: u(group_start),
            last: u(last),
        });
    }
    Ok(of)
}

/// The links that stand for the steps of a group's commits.
macro_rules! of_commits {
    () => {
        " FROM (SELECT DISTINCT ON (channel) channel, channel_start, group_name, group_start
                FROM group_segments WHERE space = $1 AND channel = ANY($2)
                ORDER BY channel, channel_start DESC) s
          JOIN key_links k ON k.space = $1 AND k.channel = s.channel
              AND k.to_epoch >= s.channel_start
              AND k.to_epoch BETWEEN s.channel_start + $4 + 1 - s.group_start
                                 AND s.channel_start + $5 + 1 - s.group_start
          WHERE s.group_name = $3"
    };
}
impl Delivery {
    /// Keeps the links that came with the commit that took `group` to epoch
    /// `epoch`, in its transaction, once the segments it starts are noted.
    pub(super) async fn keep_links(
        &self,
        community: &CommunityService,
        session: &Session,
        (group, epoch): (u64, u64),
        (links, manages): (&[pb::KeyLink], &BTreeSet<u64>),
        tx: &mut sqlx::PgConnection,
    ) -> Result<(), ServerError> {
        if links.is_empty() {
            return Ok(());
        }
        let Some(view) = community.group(group) else {
            return Ok(());
        };
        let carried = links.iter().map(|link| link.channel);
        let channels: BTreeSet<i64> = carried
            .filter(|channel| view.channels.contains(channel))
            .map(i)
            .collect();
        let channels: Vec<i64> = channels.into_iter().collect();
        let space = sp(community);
        let runs = runs(&mut *tx, space, &channels).await?;
        let mut of = BTreeSet::new();
        let of_it = |link: &&pb::KeyLink| {
            let Some(runs) = runs.get(&link.channel) else {
                return false;
            };
            let now = runs.0.last().filter(|run| run.group == group);
            let now = now.and_then(|run| Some(run.start + epoch.checked_sub(run.group_start)?));
            now == Some(link.to_epoch) && runs.lead(link)
        };
        let kept: Vec<&pb::KeyLink> = links
            .iter()
            .filter(of_it)
            .filter(|link| of.insert(link.channel))
            .collect();
        // The step is new: nobody else puts one there at the same time.
        self.insert(space, session, &kept, manages, tx).await
    }

    /// Keeps the links a device puts where none that stands is good, and says
    /// which lead where none may.
    pub async fn put_links(
        &self,
        community: &CommunityService,
        session: &Session,
        put: &pb::PutKeyLinks,
    ) -> Result<pb::KeyLinksPut, Failure> {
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
        let manages = managed(community, session, &put.links).await;
        let mut tx = self.pool.begin().await.map_err(ServerError::from)?;
        let runs = runs(&mut tx, space, &[i(channel)])
            .await
            .map_err(ServerError::from)?;
        let runs = runs.into_values().next().unwrap_or_default();
        let (kept, misled): (Vec<&pb::KeyLink>, Vec<_>) =
            put.links.iter().partition(|link| runs.lead(link));
        self.charge(&mut tx, session, bytes(&put.links)).await?;
        // Or several at once would each find the last place free.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("key links {space} {channel}"))
            .execute(&mut *tx)
            .await
            .map_err(ServerError::from)?;
        self.insert(space, session, &kept, &manages, &mut tx)
            .await?;
        tx.commit().await.map_err(ServerError::from)?;
        Ok(pb::KeyLinksPut {
            misled: misled.into_iter().map(|link| link.to_epoch).collect(),
        })
    }

    /// Gives each of `links` a place, if there is one: in a channel that the
    /// sender `manages` first of those kept for who does.
    async fn insert(
        &self,
        space: i64,
        session: &Session,
        links: &[&pb::KeyLink],
        manages: &BTreeSet<u64>,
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
        let manages: Vec<bool> = links.iter().map(|l| manages.contains(&l.channel)).collect();
        sqlx::query(
            "INSERT INTO key_links (space, channel, to_epoch, from_epoch, giver, sealed, kept_place)
             SELECT $1, n.channel, n.to_epoch, n.from_epoch, n.giver, n.sealed,
                    n.manages AND k.kept < $8
             FROM unnest($2::bigint[], $3::bigint[], $4::bigint[], $5::bytea[], $6::bytea[],
                         $9::bool[])
                 AS n (channel, to_epoch, from_epoch, giver, sealed, manages)
             CROSS JOIN LATERAL
                 (SELECT count(*) FILTER (WHERE kept_place) AS kept,
                         count(*) FILTER (WHERE NOT kept_place) AS others
                  FROM key_links WHERE space = $1 AND channel = n.channel
                      AND to_epoch = n.to_epoch) k
             WHERE k.others < $7 OR n.manages AND k.kept < $8
             ON CONFLICT DO NOTHING",
        )
        .bind(space)
        .bind(of(|l| i(l.channel)))
        .bind(of(|l| i(l.to_epoch)))
        .bind(of(|l| i(l.from_epoch)))
        .bind(&marks)
        .bind(&sealed)
        .bind(PLACES)
        .bind(KEPT_PLACES)
        .bind(&manages)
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
        let asked = i64::from(limit) + 2 * (PLACES + KEPT_PLACES);
        let rows: Vec<(i64, i64, Vec<u8>)> = sqlx::query_as(
            "SELECT to_epoch, from_epoch, sealed FROM key_links
             WHERE space = $1 AND channel = $2 AND to_epoch <= $3 AND to_epoch > $4
             ORDER BY to_epoch DESC, kept_place DESC, giver LIMIT $5",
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
    /// carries whose history the asking device may read. With the last commit
    /// whose links were read.
    pub(super) async fn links_of_commits(
        &self,
        community: &CommunityService,
        session: &Session,
        group: u64,
        (first, last): (u64, u64),
    ) -> Result<(BTreeMap<u64, Vec<pb::KeyLink>>, u64), ServerError> {
        let reads = |channel: &&u64| community.reads_older(**channel, &session.device);
        let channels: Vec<i64> = community.group(group).map_or_else(Vec::new, |g| {
            g.channels.iter().filter(reads).map(|&c| i(c)).collect()
        });
        if channels.is_empty() {
            return Ok((BTreeMap::new(), last));
        }
        // No more than fit on a page are read, and those of one commit at least.
        let most = MAX_COMMITS_PAGE_BYTES / (channels.len() * ALL_PLACES * ONE_BYTES);
        let mut last = last;
        if last - first >= most as u64 {
            let counts: Vec<(i64, i64)> = sqlx::query_as(concat!(
                "SELECT s.group_start + k.to_epoch - s.channel_start - 1, count(*)",
                of_commits!(),
                " GROUP BY 1 ORDER BY 1"
            ))
            .bind(sp(community))
            .bind(&channels)
            .bind(i(group))
            .bind(i(first))
            .bind(i(last))
            .fetch_all(&self.pool)
            .await?;
            last = fits_on_a_page(&counts, (first, last));
        }
        let rows = sqlx::query(concat!(
            "SELECT s.group_start + k.to_epoch - s.channel_start - 1,
                    k.channel, k.from_epoch, k.to_epoch, k.sealed",
            of_commits!(),
            " ORDER BY k.kept_place DESC, k.giver"
        ))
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
        Ok((of, last))
    }
}

/// Of the commits from `first` to `last`, each with how many links it has in
/// `counts`, the last whose links still fit on a page with all before; the first
/// does always.
fn fits_on_a_page(counts: &[(i64, i64)], (first, last): (u64, u64)) -> u64 {
    let mut bytes = 0;
    let over = counts.iter().find(|(_, links)| {
        bytes += usize::try_from(*links).unwrap_or(usize::MAX / ONE_BYTES) * ONE_BYTES;
        bytes > MAX_COMMITS_PAGE_BYTES
    });
    over.map_or(last, |(epoch, _)| u(*epoch).saturating_sub(1).max(first))
}

/// The channels of `links` that the sender may manage; in a conversation its
/// owner all.
pub(super) async fn managed(
    community: &CommunityService,
    session: &Session,
    links: &[pb::KeyLink],
) -> BTreeSet<u64> {
    if links.is_empty() {
        return BTreeSet::new();
    }
    let channels: BTreeSet<u64> = links.iter().map(|link| link.channel).collect();
    let (who, now) = (&session.identity, crate::gateway::now_seconds());
    let manages = community.inspect(|c| {
        let may = |channel: &&u64| {
            c.acts_as_owner(who)
                || !community.is_conversation()
                    && (c.channel_permissions(who, **channel, now))
                        .contains(Permissions::MANAGE_CHANNELS)
        };
        channels.iter().filter(may).copied().collect()
    });
    manages.await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_leads_from_and_to_steps_that_were() {
        let link = |from_epoch, to_epoch| pb::KeyLink {
            channel: 1,
            from_epoch,
            to_epoch,
            sealed: vec![0; SEALED_BYTES],
        };
        let run = |start, last| Run {
            start,
            group: 1,
            group_start: 0,
            last,
        };
        // The second is one that nobody could follow, and after the third the
        // server counted on from further up.
        let runs = Runs(vec![run(3, 9), run(10, 10), run(11, 14), run(1_000, 1_002)]);
        for (from, to, may) in [
            (3, 4, true),
            (2, 3, true),
            (1, 3, false),
            (9, 10, true),
            (10, 11, true),
            (9, 11, true),
            (3, 11, true),
            (1, 11, false),
            (11, 13, false),
            (14, 15, false),
            (998, 999, false),
            (999, 1_000, true),
            (15, 1_000, false),
            (14, 1_000, true),
            (8, 1_000, true),
            (14, 1_001, false),
            (1_000, 1_001, true),
            (1_002, 1_003, false),
            (1_000, 1_000, false),
        ] {
            assert_eq!(runs.lead(&link(from, to)), may, "{from} to {to}");
        }
        assert!(!Runs::default().lead(&link(3, 4)));
    }

    #[test]
    fn links_are_read_for_as_many_commits_as_fit_and_one_at_least() {
        let all = (MAX_COMMITS_PAGE_BYTES / ONE_BYTES) as i64;
        assert_eq!(fits_on_a_page(&[(3, 5), (4, 5)], (3, 9)), 9);
        assert_eq!(fits_on_a_page(&[(3, all), (5, 1)], (3, 9)), 4);
        assert_eq!(fits_on_a_page(&[(3, all + 1), (4, 1)], (3, 9)), 3);
    }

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
