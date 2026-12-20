//! Replicas: copies of conversations hosted on other servers, kept here
//! for this server's home accounts among their members, so they read
//! its history here when its hub can't be reached, and for the hub's
//! server network (network.rs) when its log names this server among those
//! keeping copies.
//!
//! A member's app asks its home to keep one (`KeepReplica`, space 0); a
//! network peer lists those its log names this server for. This server
//! copies the conversation as a move does (moves.rs), under the same
//! rules (only for a member, only where a member has an account, or only
//! for a network peer hosting it; within the same bounds), from the hub
//! alone: another member's home could alter what it passed on. Once
//! complete it is served read-only (writes are refused `SPACE_MOVED`), and
//! every process follows the replicas whose lease lapsed: each second it
//! asks each hub how far its spaces got (`/v1/peer/heads`) and pulls what
//! moved, from the hub. It follows the conversation to a hub its log names
//! next, lands it if that hub is this server, and deletes the copy once
//! neither reason holds: kept for members, until the log turns copies on
//! homes off (`ReplicaSet`) or no member is at home here any more; kept
//! for the network, until the log stops naming this server or the hub is
//! no longer a network peer (asked hourly, and whenever the log moves).
//! Either way it goes once this server stops keeping replicas
//! (`COMVOIP_REPLICAS`).
//!
//! A hub that refuses or doesn't answer is tried again with a growing
//! wait, up to 5 minutes; the copy is kept, since keeping it through its
//! hub's loss is what it is for.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use comvoip_core::address::Host;
use comvoip_core::community::Community;
use comvoip_proto::v1::{self as pb, ErrorCode};
use futures_util::StreamExt;

use crate::community::Failure;
use crate::error::{ApiError, ServerError};
use crate::identity::Session;
use crate::moves::{self, Copied, Copying, Source, Stage};
use crate::peer;
use crate::{App, failover};

/// How often each process asks the hubs it follows how far they got.
pub const FOLLOW_EVERY: Duration = Duration::from_secs(1);
/// Messages stored at a hub this long ago are in its list of ids for
/// good: a write let past its checks commits within it.
const SETTLE: Duration = Duration::from_secs(10);
/// Replicas one process pulls at once.
const AT_ONCE: usize = 16;
/// Spaces in one question to a hub.
const HEADS_PAGE: usize = 100;
/// The longest wait before a hub that failed is asked again.
const MOST_BACKOFF: Duration = Duration::from_secs(300);
const PULL_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the files a replica lacks are tried again, at most: without
/// room for one, its hub isn't asked.
const FETCH_EVERY: Duration = Duration::from_secs(60);

/// Answers `KeepReplica`: starts the copy on first asking, and says how
/// far it got.
pub async fn ask(
    app: &Arc<App>,
    session: &Session,
    m: &pb::KeepReplica,
) -> Result<pb::ReplicaState, Failure> {
    if !app.config.replicas {
        return Err(ApiError::new(
            ErrorCode::NotPermitted,
            "This server doesn't keep copies of conversations hosted on other servers.",
        )
        .into());
    }
    let asked = moves::start(app, session, &m.from, m.space, &m.root_hash, true, None).await?;
    let state = match asked.stage {
        Stage::Copying => pb::replica_state::State::Copying,
        Stage::Ready => pb::replica_state::State::Ready,
        Stage::Landed => pb::replica_state::State::Hub,
    };
    Ok(pb::ReplicaState {
        state: state as i32,
        space: asked.id,
    })
}

/// Replicas a move named, landing here, which the follower leaves alone.
type Landing = Arc<std::sync::Mutex<std::collections::HashSet<u64>>>;

/// A replica this process follows.
struct Followed {
    source: Source,
    copied: Copied,
    /// When a pass took messages up to an id: ids up to the newest one
    /// older than `SETTLE` are checked against the hub's list.
    marks: VecDeque<(Instant, u64)>,
    /// Every message the hub listed up to this id is held here.
    checked: u64,
    counted_at: Instant,
    /// When the files it lacks were last tried.
    fetched_at: Instant,
    failures: u32,
    retry_at: Option<Instant>,
    /// How far the hub said it got this round, if it said.
    head: Option<pb::PeerHead>,
    /// Whether the hub answered when last asked, as noted for failover
    /// (`spaces.hub_unreachable_since`); unknown until first asked.
    reached: Option<bool>,
}

impl Followed {
    /// Whether the hub holds what this copy doesn't, by its heads.
    fn behind(&self, head: &pb::PeerHead) -> bool {
        self.log_behind(head) || self.groups_behind(head) || self.messages_behind(head)
    }

    fn log_behind(&self, head: &pb::PeerHead) -> bool {
        head.log_head > self.copied.state.head_sequence
    }

    fn messages_behind(&self, head: &pb::PeerHead) -> bool {
        head.messages_through > self.copied.messages_after
    }

    fn groups_behind(&self, head: &pb::PeerHead) -> bool {
        let after = &self.copied.commits_after;
        head.groups
            .iter()
            .any(|g| after.get(&g.name).copied().unwrap_or(0) < g.epoch)
            || after
                .keys()
                .any(|name| !head.groups.iter().any(|g| g.name == *name))
    }

    /// The highest id copied by a pass at least `SETTLE` ago, if past the
    /// ids already checked.
    fn settled(&mut self, now: Instant) -> Option<u64> {
        while self.marks.len() > 1 && now.duration_since(self.marks[1].0) >= SETTLE {
            self.marks.pop_front();
        }
        let (at, id) = *self.marks.front()?;
        (now.duration_since(at) >= SETTLE && id > self.checked).then_some(id)
    }

    /// Whether it lacks files that are due another try.
    fn lacks_due(&self, app: &App) -> bool {
        self.copied.lacks && self.fetched_at.elapsed() >= FETCH_EVERY.min(app.config.recount_every)
    }

    fn failed(&mut self, now: Instant) {
        self.failures = self.failures.saturating_add(1);
        let wait = Duration::from_secs(1 << self.failures.min(9)).min(MOST_BACKOFF);
        self.retry_at = Some(now + wait);
    }
}

/// Follows every complete replica whose lease lapsed or is this process's,
/// every second, for as long as the server runs.
pub async fn follow(app: Arc<App>) {
    let token: [u8; 16] = crate::random_bytes();
    let landing = Landing::default();
    let mut followed: HashMap<u64, Followed> = HashMap::new();
    let mut tick = tokio::time::interval(FOLLOW_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if let Err(e) = round(&app, &token, &landing, &mut followed).await {
            tracing::warn!(error = %e, "following replicas failed; retrying in a second");
        }
    }
}

/// One round: takes each replica's lease, asks each hub how far it got,
/// and pulls those behind.
async fn round(
    app: &Arc<App>,
    token: &[u8; 16],
    landing: &Landing,
    followed: &mut HashMap<u64, Followed>,
) -> Result<(), ServerError> {
    // Takes those whose lease lapsed, renews its own once a third of the
    // lease has passed, and reads the rest of its own as they are.
    let claimed: Vec<(i64, String, i64, i64)> = sqlx::query_as(
        "WITH taken AS (
             UPDATE spaces SET copier = $1, progress_at = now()
             WHERE replica AND NOT landed AND copied_at IS NOT NULL
               AND (progress_at IS NULL
                    OR progress_at < now() - make_interval(
                           secs => CASE WHEN copier = $1 THEN $2 / 3 ELSE $2 END))
             RETURNING id, moved_from, moved_space, replica_checked)
         SELECT id, moved_from, moved_space, replica_checked FROM taken
         UNION
         SELECT id, moved_from, moved_space, replica_checked FROM spaces
         WHERE replica AND NOT landed AND copied_at IS NOT NULL AND copier = $1",
    )
    .bind(token.as_slice())
    .bind(f64::from(moves::LEASE_SECONDS))
    .fetch_all(&app.pool)
    .await?;
    // One landing here is no longer followed.
    let claimed: Vec<_> = {
        let landing = landing.lock().expect("landing lock");
        claimed
            .into_iter()
            .filter(|c| !landing.contains(&(c.0 as u64)))
            .collect()
    };
    let ids: BTreeSet<u64> = claimed.iter().map(|c| c.0 as u64).collect();
    // Another process took over one whose lease lapsed here.
    followed.retain(|id, _| ids.contains(id));
    for (id, from, space, checked) in claimed {
        let id = id as u64;
        let Ok(from) = Host::parse(&from) else {
            tracing::error!(space = id, "a replica follows a bad domain; left alone");
            continue;
        };
        if let Some(f) = followed.get_mut(&id) {
            // A failover elsewhere pointed the copy at its new hub
            // (failover.rs).
            if f.source.from != from || f.source.space != space as u64 {
                f.source = f.source.at(from, space as u64);
                f.reached = None;
                f.retry_at = None;
            }
            continue;
        }
        let source = Source {
            id,
            from,
            space: space as u64,
            copier: *token,
            replica: true,
            grant: None,
        };
        let copied = match moves::load(app, id).await {
            Ok(copied) => copied,
            Err(e) => {
                tracing::error!(error = %e, space = id, "a replica couldn't be read back; trying again in a second");
                continue;
            }
        };
        let now = Instant::now();
        followed.insert(
            id,
            Followed {
                marks: VecDeque::from([(now, copied.messages_after)]),
                source,
                copied,
                checked: checked as u64,
                counted_at: now,
                fetched_at: now,
                failures: 0,
                retry_at: None,
                head: None,
                reached: None,
            },
        );
    }
    if !app.config.replicas {
        for (_, f) in followed.drain() {
            tracing::info!(
                space = f.source.id,
                "replicas are off here; a replica is deleted"
            );
            moves::drop_copy(app, &f.source).await;
        }
        return Ok(());
    }

    // What each hub holds now, asked once for up to 100 of its spaces.
    let now = Instant::now();
    let mut by_hub: HashMap<Host, Vec<u64>> = HashMap::new();
    for (id, f) in followed.iter() {
        if f.retry_at.is_none_or(|at| at <= now) {
            by_hub.entry(f.source.from.clone()).or_default().push(*id);
        }
    }
    let mut due = Vec::new();
    for (hub, ids) in by_hub {
        for page in ids.chunks(HEADS_PAGE) {
            let spaces: Vec<String> = page
                .iter()
                .map(|id| followed[id].source.space.to_string())
                .collect();
            let path = format!("/v1/peer/heads?spaces={}", spaces.join(","));
            let heads = peer::pull::<pb::PeerHeads>(app, &hub, &path, PULL_TIMEOUT, 1 << 20).await;
            for id in page {
                let f = followed.get_mut(id).expect("listed above");
                let reached = !matches!(heads, Err(peer::PullError::Unreachable(_)));
                if f.reached != Some(reached) {
                    failover::note_reachable(app, *id, reached).await;
                    f.reached = Some(reached);
                }
                let behind = match &heads {
                    Ok(h) => {
                        // Left out: its hub doesn't name this server for
                        // it now; a whole pass says why.
                        f.head = h.heads.iter().find(|h| h.space == f.source.space).cloned();
                        f.head.as_ref().is_none_or(|h| f.behind(h))
                    }
                    Err(e) => {
                        if f.failures == 0 {
                            tracing::info!(error = %e, hub = %hub, space = id, "a replica's hub didn't answer; trying again later");
                        }
                        f.failed(now);
                        continue;
                    }
                };
                if behind
                    || f.settled(now).is_some()
                    || f.counted_at.elapsed() >= app.config.recount_every
                    || f.lacks_due(app)
                {
                    due.push(*id);
                }
            }
        }
    }
    let taken: Vec<Followed> = due.iter().filter_map(|id| followed.remove(id)).collect();
    let kept: Vec<Option<Followed>> = futures_util::stream::iter(taken)
        .map(|f| step(app, landing, f))
        .buffer_unordered(AT_ONCE)
        .collect()
        .await;
    for f in kept.into_iter().flatten() {
        followed.insert(f.source.id, f);
    }
    Ok(())
}

/// Pulls what replica `f` lacks and acts on what its log now says; the
/// replica if it is still followed.
async fn step(app: &Arc<App>, landing: &Landing, mut f: Followed) -> Option<Followed> {
    let id = f.source.id;
    let now = Instant::now();
    // What the hub said moved, unless the copy is counted again first.
    let mut moved = f.head.take();
    let recount = f.counted_at.elapsed() >= app.config.recount_every;
    if recount {
        moved = None;
        match moves::load(app, id).await {
            Ok(copied) => {
                f.copied = copied;
                f.counted_at = now;
            }
            Err(e) => {
                tracing::warn!(error = %e, space = id, "a replica couldn't be counted again; trying again in a second");
                return Some(f);
            }
        }
    }
    let head = f.copied.state.head_sequence;
    let messages = f.copied.messages_after;
    let pulled = async {
        // Only what the hub said moved, so following a quiet conversation
        // costs the hub one question shared with its others.
        match moved {
            Some(h) => {
                if f.log_behind(&h) {
                    moves::pass_log(app, &f.source, &mut f.copied).await?;
                }
                if f.groups_behind(&h) {
                    moves::pass_groups(app, &f.source, &mut f.copied).await?;
                }
                if f.messages_behind(&h) {
                    moves::pass_messages(app, &f.source, &mut f.copied).await?;
                }
            }
            _ => moves::pass(app, &f.source, &mut f.copied).await?,
        }
        if let Some(settled) = f.settled(now) {
            moves::fill_gaps(app, &f.source, &mut f.copied, f.checked).await?;
            sqlx::query(
                "UPDATE spaces SET replica_checked = $2 WHERE id = $1 AND NOT landed AND copier = $3",
            )
            .bind(id as i64)
            .bind(settled as i64)
            .bind(f.source.copier.as_slice())
            .execute(&app.pool)
            .await?;
            f.checked = settled;
        }
        if f.lacks_due(app) {
            moves::fetch_lacked(app, &f.source, &mut f.copied).await?;
            f.fetched_at = Instant::now();
        }
        Ok::<_, Copying>(())
    };
    match pulled.await {
        Ok(()) => {
            f.failures = 0;
            f.retry_at = None;
        }
        Err(Copying::Stopped) => return None,
        Err(Copying::TooLarge(reason)) => {
            tracing::warn!(
                reason,
                space = id,
                "a replica grew past this server's bounds; deleted"
            );
            moves::keep_refusal(app, &f.source, reason, moves::NETWORK_REFUSAL_KEPT_SECONDS).await;
            moves::drop_copy(app, &f.source).await;
            return None;
        }
        Err(
            e @ (Copying::Unreachable(_)
            | Copying::Refused(_)
            | Copying::Invalid(_)
            | Copying::Unreplayable(_)
            | Copying::Stuck),
        ) => {
            if f.failures == 0 {
                tracing::warn!(error = %e, hub = %f.source.from, space = id, "a replica couldn't be brought up to date; kept, and tried again later");
            }
            f.failed(now);
        }
        Err(Copying::Server(e)) => {
            tracing::error!(error = %e, space = id, "a replica couldn't be stored; trying again in a second");
        }
    }
    if f.copied.messages_after != messages {
        f.marks.push_back((now, f.copied.messages_after));
    }
    // Entries taken before a later pull failed count too: the one that
    // stopped the log naming this server is the last its hub sends here.
    // At each recount, whether it is still kept is asked again as well:
    // this server, or its hub, may have left the network.
    if f.copied.state.head_sequence != head || recount {
        return settle(app, landing, f).await;
    }
    Some(f)
}

/// What a replica's log, just advanced, asks of it.
enum Next {
    Keep,
    Drop(&'static str),
    /// A move named this copy: it becomes the hub.
    Land,
    /// The conversation moved to another hub, followed from now on.
    Follow(comvoip_core::community::Hub),
}

/// Acts on what a replica's log now says: copies turned off, no member at
/// home here, or the conversation moved, here or elsewhere. The replica if
/// it is still followed here.
async fn settle(app: &Arc<App>, landing: &Landing, mut f: Followed) -> Option<Followed> {
    let id = f.source.id;
    let next = match next(app, &f).await {
        Ok(next) => next,
        Err(e) => {
            tracing::warn!(error = %e, space = id, "whether a replica is still kept here couldn't be read; asked again next pass");
            Next::Keep
        }
    };
    match next {
        Next::Keep => {}
        Next::Drop(why) => {
            tracing::info!(space = id, why, "a replica is deleted");
            moves::drop_copy(app, &f.source).await;
            return None;
        }
        Next::Land => {
            landing.lock().expect("landing lock").insert(id);
            let app = app.clone();
            let landing = landing.clone();
            tokio::spawn(async move {
                let checked = f.checked;
                if let Err(e) = moves::finish(&app, &f.source, &mut f.copied, checked).await {
                    tracing::warn!(error = %e, space = id, "a replica a move named couldn't land yet; the sweep resumes it");
                }
                landing.lock().expect("landing lock").remove(&id);
            });
            return None;
        }
        Next::Follow(hub) => {
            let moved = sqlx::query(
                "UPDATE spaces SET moved_from = $2, moved_space = $3
                 WHERE id = $1 AND NOT landed AND copier = $4",
            )
            .bind(id as i64)
            .bind(hub.domain.to_string())
            .bind(hub.space as i64)
            .bind(f.source.copier.as_slice())
            .execute(&app.pool)
            .await;
            match moved {
                Ok(r) if r.rows_affected() == 0 => return None,
                Ok(_) => {
                    tracing::info!(space = id, to = %hub.domain, "a replica follows its conversation to its new hub");
                    f.source = f.source.at(hub.domain, hub.space);
                }
                Err(e) => {
                    // Another copy here already follows that hub.
                    tracing::warn!(error = %e, space = id, "a replica couldn't follow its conversation's move; deleted");
                    moves::drop_copy(app, &f.source).await;
                    return None;
                }
            }
        }
    }
    // Members reading it here see the entries it took.
    match app.spaces.get(id).await {
        Ok(Some(service)) => {
            if let Err(e) = service.sync().await {
                tracing::warn!(error = %e, space = id, "a replica's readers here couldn't be told of new entries");
            }
        }
        Ok(None) => {}
        Err(e) => {
            tracing::warn!(error = %e, space = id, "a replica couldn't be loaded to serve it");
        }
    }
    Some(f)
}

async fn next(app: &App, f: &Followed) -> Result<Next, sqlx::Error> {
    let state = &f.copied.state;
    // Kept for the hub's network while its log names this server among
    // those keeping copies; a hub whose card can't be read now (down,
    // perhaps for good) is no reason to delete it.
    let hub = state.hub.as_ref().map_or(&f.source.from, |h| &h.domain);
    let named = state.replica_servers.contains(&app.config.domain);
    let for_network = named && app.network.shares(app, hub).await != crate::network::Shared::No;
    if !for_network && let Some(why) = not_kept_at_home(app, state).await? {
        return Ok(Next::Drop(if named {
            "its hub is no longer in this server's network"
        } else {
            why
        }));
    }
    Ok(match &state.hub {
        Some(hub) if *hub == f.copied.here => Next::Land,
        Some(hub) if hub.domain == app.config.domain => {
            Next::Drop("the conversation is hosted here under another id")
        }
        Some(hub) if hub.domain != f.source.from || hub.space != f.source.space => {
            Next::Follow(hub.clone())
        }
        _ => Next::Keep,
    })
}

/// Why this server keeps no copy of `state` for its members at home here,
/// if it doesn't.
async fn not_kept_at_home(
    app: &App,
    state: &Community,
) -> Result<Option<&'static str>, sqlx::Error> {
    if !state.replicas_on_homes {
        return Ok(Some("its log turned copies on members' homes off"));
    }
    let members: Vec<&[u8]> = state
        .members
        .keys()
        .map(|k| k.as_bytes().as_slice())
        .collect();
    let at_home: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = ANY($1))",
    )
    .bind(&members)
    .fetch_one(&app.pool)
    .await?;
    if !at_home {
        return Ok(Some("none of its members has an account here any more"));
    }
    // An account outlives its owner's moving home elsewhere: the log, as
    // the hub reads it, decides whether a member is still at home here.
    if !crate::community::names_member_home(state, &app.config.domain) {
        return Ok(Some("its log names no member at home here any more"));
    }
    Ok(None)
}
