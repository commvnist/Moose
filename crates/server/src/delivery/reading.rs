//! Reading what is stored: a channel's messages, its threads, pins and
//! deletions. Nothing here knows who reads, only what they may ([`Reader`]).

use moose_proto::v1 as pb;
use sqlx::Row as _;

use super::{Delivery, i, page_limit, sp, u};
use crate::account::steps::Session;
use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::sealed::RECENT_SECONDS;

/// What whoever asks may read: made from a pass, which names nobody
/// ([`CommunityService::read_by`]), or in a conversation from being in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reader {
    channel: u64,
    /// Everything that is stored, and not what was sent in the last
    /// [`RECENT_SECONDS`] alone.
    older: bool,
}

impl Reader {
    pub(crate) fn by_pass(channel: u64, older: bool) -> Self {
        Self { channel, older }
    }

    /// Whether they may read what was sent at `sent_at`.
    pub(crate) fn reaches(&self, sent_at: u64, now: u64) -> bool {
        self.older || sent_at >= now.saturating_sub(RECENT_SECONDS)
    }

    /// Somebody on their connection, in a conversation: the community is read
    /// by a pass alone, whoever asks.
    pub(crate) fn in_conversation(
        community: &CommunityService,
        session: &Session,
        channel: u64,
        pass: Option<&pb::TokenPayment>,
    ) -> Result<Self, ApiError> {
        if !community.is_conversation() || pass.is_some() {
            return Err(ApiError::malformed());
        }
        if !community.is_reader(channel, &session.device) {
            return Err(ApiError::not_permitted());
        }
        Ok(Self {
            channel,
            older: community.reads_older(channel, &session.device),
        })
    }

    /// Somebody on their connection who asks for links: in a conversation, or in
    /// the community to `look` whether they are good, as every app there does.
    /// Who goes back along them shows a pass.
    pub(crate) fn of_links(
        community: &CommunityService,
        session: &Session,
        g: &pb::GetKeyLinks,
    ) -> Result<Self, ApiError> {
        if g.pass.is_some() || !(g.look || community.is_conversation()) {
            return Err(ApiError::malformed());
        }
        Ok(Self {
            channel: g.channel,
            older: community.reads_older(g.channel, &session.device),
        })
    }

    /// Whether they may read all of `channel`'s past.
    pub(super) fn reads_all_of(&self, channel: u64) -> bool {
        self.older && self.channel == channel
    }
}

/// Messages one GetHistory may ask for by id (a channel's pins at most).
pub const MAX_HISTORY_IDS: usize = 50;
/// Messages looked through for one page of [`Delivery::last_answered`].
const LOOKED_THROUGH: i64 = 2_000;

/// The first message that may be read: by its number and by when it was stored,
/// as a clock may have been set back in between.
#[derive(Clone, Copy)]
struct Start {
    id: i64,
    time: i64,
}

impl Delivery {
    /// Messages before `before`, newest first: of the channel itself, one
    /// thread, its pin lists, the ids asked for, or the headlines of several
    /// threads, as `h` says; or its deletions, in any thread, after `after`,
    /// oldest first. Each carries the count and newest time of the replies in
    /// the thread it roots. By activity, a page is found first
    /// ([`Self::last_answered`]).
    pub async fn history(
        &self,
        community: &CommunityService,
        reader: &Reader,
        h: &pb::GetHistory,
        now: u64,
    ) -> Result<pb::Messages, Failure> {
        if h.ids.len() > MAX_HISTORY_IDS || h.headlines_of.len() > MAX_HISTORY_IDS {
            return Err(ApiError::malformed().into());
        }
        if h.channel != reader.channel {
            return Err(ApiError::not_permitted().into());
        }
        let recent_only = !reader.older;
        let Some(from) = self.reads_from(reader, now).await? else {
            return Ok(pb::Messages {
                control_apart: h.control() != pb::ControlRows::With,
                recent_only,
                ..Default::default()
            });
        };
        let before = if h.before == 0 { i64::MAX } else { i(h.before) };
        // The roots of the threads whose headlines are asked for stand where
        // the ids would: every other filter is then ignored.
        let headlines = !h.headlines_of.is_empty();
        let named = if headlines { &h.headlines_of } else { &h.ids };
        let mut ids: Vec<i64> = named.iter().map(|&id| i(id)).collect();
        let mut next = 0;
        if h.by_activity && !headlines {
            (ids, next) = self
                .last_answered(community, i(h.channel), before, from, page_limit(h.limit))
                .await?;
            if ids.is_empty() {
                return Ok(pb::Messages {
                    next,
                    recent_only,
                    ..Default::default()
                });
            }
        }
        // One plain filter per mode, so each reads its own index: the ids
        // asked for (`before` ignored), the deletions, the pin lists, one thread (`thread
        // <> 0` lets the planner read the partial index), the headlines of
        // several (their own partial index), or the channel.
        // The rows with keys have an index of their own.
        // Replies are counted from the partial index of messages in
        // threads, which stays small however many top-level messages
        // there are.
        macro_rules! history_sql {
            ($($filter:tt)+) => {
                concat!(
                    "SELECT m.id, m.sender_device, m.epoch,
                            CASE WHEN m.deleted_hash IS NULL THEN m.envelope ELSE '' END,
                            m.server_time, m.control, m.thread, m.pins, r.replies, r.last_reply_at,
                            m.deletes IS NOT NULL, m.deleted_hash, r.last_reply, m.headline
                     FROM messages m
                     LEFT JOIN LATERAL (
                         SELECT count(*) AS replies, max(t.server_time) AS last_reply_at,
                                max(t.id) AS last_reply
                         FROM messages t
                         WHERE t.space = m.space AND t.channel = m.channel
                           AND t.thread = m.id AND t.thread <> 0
                           AND t.deletes IS NULL AND t.deleted_hash IS NULL AND NOT t.headline
                     ) r ON m.thread = 0
                     WHERE m.space = $4 AND m.channel = $1
                       AND m.id >= $8 AND m.server_time >= $9
                       AND (m.deleted_hash IS NULL OR ($7 AND r.replies > 0)) AND ",
                    $($filter)+,
                    " LIMIT $3"
                )
            };
        }
        // Asked for without the rows that carry keys, or for those alone.
        let apart = h.control() != pb::ControlRows::With;
        macro_rules! page_sql {
            ($filter:literal) => {
                match h.control() {
                    pb::ControlRows::With => history_sql!($filter, " ORDER BY m.id DESC"),
                    pb::ControlRows::Without => {
                        history_sql!($filter, " AND NOT m.control ORDER BY m.id DESC")
                    }
                    pb::ControlRows::Only => {
                        history_sql!($filter, " AND m.control ORDER BY m.id DESC")
                    }
                }
            };
        }
        let mut control_apart = false;
        let before = if h.deletions && !headlines {
            i(h.after)
        } else {
            before
        };
        let query = if headlines {
            history_sql!(
                "m.headline AND m.thread = ANY($5) AND m.thread <> 0 AND m.id < $2
                 ORDER BY m.id DESC"
            )
        } else if h.by_activity {
            history_sql!(
                "m.id = ANY($5) AND m.thread = 0
                 ORDER BY greatest(m.id, r.last_reply) DESC"
            )
        } else if h.deletions {
            // Ascending, so a device reads on from where it left off.
            history_sql!("m.deletes IS NOT NULL AND m.id > $2 ORDER BY m.id")
        } else if !ids.is_empty() {
            history_sql!("m.id = ANY($5) ORDER BY m.id DESC")
        } else if h.pins {
            history_sql!("m.pins AND m.id < $2 ORDER BY m.id DESC")
        } else if h.thread != 0 {
            control_apart = apart;
            page_sql!("m.thread = $6 AND m.thread <> 0 AND m.id < $2")
        } else {
            control_apart = apart;
            page_sql!("m.thread = 0 AND NOT m.pins AND m.id < $2")
        };
        let rows = sqlx::query(query)
            .bind(i(h.channel))
            .bind(before)
            .bind(i64::from(page_limit(h.limit)))
            .bind(sp(community))
            .bind(&ids)
            .bind(i(h.thread))
            .bind(h.deleted_roots)
            .bind(from.id)
            .bind(from.time)
            .fetch_all(&self.pool)
            .await
            .map_err(ServerError::from)?;
        Ok(pb::Messages {
            messages: rows
                .iter()
                .map(|r| pb::StoredMessage {
                    id: u(r.get(0)),
                    channel: h.channel,
                    sender_device: r.get(1),
                    epoch: u(r.get(2)),
                    envelope: r.get(3),
                    server_time: u(r.get(4)),
                    control: r.get(5),
                    thread: u(r.get(6)),
                    pins: r.get(7),
                    replies: r
                        .get::<Option<i64>, _>(8)
                        .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
                    last_reply_at: r.get::<Option<i64>, _>(9).map_or(0, u),
                    deletion: r.get(10),
                    deleted_hash: r.get::<Option<Vec<u8>>, _>(11).unwrap_or_default(),
                    last_reply: r.get::<Option<i64>, _>(12).map_or(0, u),
                    headline: r.get(13),
                })
                .collect(),
            control_apart,
            next,
            recent_only,
        })
    }

    /// Where what `reader` may read begins at `now`; `None` where nothing was
    /// sent since.
    async fn reads_from(&self, reader: &Reader, now: u64) -> Result<Option<Start>, Failure> {
        if reader.older {
            return Ok(Some(Start { id: 0, time: 0 }));
        }
        let time = i(now.saturating_sub(RECENT_SECONDS));
        // Its number too, so that what lies before isn't gone through.
        let id = sqlx::query_scalar(
            "SELECT id FROM messages WHERE server_time >= $1 ORDER BY server_time, id LIMIT 1",
        )
        .bind(time)
        .fetch_optional(&self.pool)
        .await
        .map_err(ServerError::from)?;
        Ok(id.map(|id| Start { id, time }))
    }

    /// The messages outside threads that were last answered, or sent where
    /// they weren't, before message `before`: up to `count`, the latest
    /// first, and where to go on (0: nowhere). Headlines answer nothing. It
    /// looks through [`LOOKED_THROUGH`] messages at most: a long thread lies
    /// between the posts, whose later replies stand for all before them.
    async fn last_answered(
        &self,
        community: &CommunityService,
        channel: i64,
        before: i64,
        from: Start,
        count: u32,
    ) -> Result<(Vec<i64>, u64), Failure> {
        let rows = sqlx::query(
            "WITH seen AS (
                 SELECT id, CASE WHEN thread <> 0 THEN thread ELSE id END AS root,
                        NOT control AND NOT pins AND NOT headline
                            AND deletes IS NULL AND deleted_hash IS NULL AS counts
                 FROM messages
                 WHERE space = $1 AND channel = $2 AND id < $3
                   AND id >= $6 AND server_time >= $7
                 ORDER BY id DESC LIMIT $4
             )
             SELECT s.id, s.root FROM seen s
             WHERE s.counts AND NOT EXISTS (
                 SELECT 1 FROM messages n
                 WHERE n.space = $1 AND n.channel = $2 AND n.thread = s.root AND n.thread <> 0
                   AND n.id > s.id AND NOT n.headline
                   AND n.deletes IS NULL AND n.deleted_hash IS NULL)
             UNION ALL
             SELECT min(id), NULL FROM seen HAVING count(*) = $4
             ORDER BY 1 DESC LIMIT $5",
        )
        .bind(sp(community))
        .bind(channel)
        .bind(before)
        .bind(LOOKED_THROUGH)
        .bind(i64::from(count) + 1)
        .bind(from.id)
        .bind(from.time)
        .fetch_all(&self.pool)
        .await
        .map_err(ServerError::from)?;
        let found: Vec<(i64, i64)> = rows
            .iter()
            .filter_map(|r| Some((r.get(0), r.get::<Option<i64>, _>(1)?)))
            .collect();
        let page = found.len().min(count as usize);
        let next = if found.len() > page {
            found[page - 1].0
        } else {
            // The end of what was looked through, where there may be more.
            rows.iter()
                .find(|r| r.get::<Option<i64>, _>(1).is_none())
                .map_or(0, |r| r.get(0))
        };
        Ok((
            found[..page].iter().map(|(_, root)| *root).collect(),
            u(next),
        ))
    }
}
