//! Failing a conversation over to a replica kept here while its hub is out
//! of reach, and settling the split once the old hub is back.
//!
//! A member's app signs a `HubMove` with reason FAILOVER naming this
//! server's replica, carrying the member's reachability report, once
//! neither its devices nor this server (the replica's follower,
//! replicas.rs) have reached the hub for 15 minutes; it submits the move
//! here, not at the old hub. This server stores it as the next entry of
//! its copy of the log and serves the conversation as its hub from then
//! on ([`take`]). The move counts against the one-move-a-week limit unless
//! its reports come from more than half the members; within a week of the
//! last move it is still taken where every other member's home is out of
//! reach too (asked by `GET /v1/peer/reach`, [`reach`]), and the old hub
//! takes it once back only where no other member reached it meanwhile
//! (spans of contact it keeps, [`note_contact`]).
//!
//! The old hub may have been cut off rather than gone, and taken entries
//! meanwhile: the log split. This server tells the old hub, and every
//! server the log names as a member's home or among those keeping copies,
//! until each answers ([`tell`], `POST /v1/peer/failover`). Each settles
//! the split against its own copy by the shared core's rule
//! (`community::winning_side`): the failover's side wins unless its signer
//! was removed on the other side, or that side moved by its own entries or
//! handed the community over ([`told`]). A copy that loses gives way: an old hub whose log the move
//! extends takes it as an entry; one whose log split from it keeps the
//! winning side's entries (`spaces.superseded`), refuses writes, and its
//! members' apps follow that side. A hub gives way only to the failover's
//! own server, never to a side another server passes on, and refuses a
//! failover whose server asked it about the conversation since it says it
//! couldn't reach it. A replica acts only where the hub it follows tells
//! it, or where its own follower found that hub out of reach for as long
//! as a failover waits (else it stays, and follows the move in its hub's
//! log if the hub takes it): it follows the hub the side's own entries
//! name, or is deleted where its log split from it (members' apps ask for
//! it again).
//! Where the receiver's side wins, its answer carries its entries, and
//! this server gives way to them the same way. So does an old hub that
//! refuses the failover since it was reached meanwhile
//! ([`reached_meanwhile`]): it answers `refused` with its entries after the
//! split, and this server gives way to them.
//!
//! All that is for a week. From then on what this server holds stands: it
//! tells nobody any more, gives way to no failover from before its own
//! ([`stands`]), and takes nothing members' apps carry over from the old
//! hub (`CommunityService::refuses_lost`). It only looks whether the old hub
//! is back ([`look`]): both go on then, and the owner is told.
//!
//! A move by hand has no split to settle: the old hub took it. But put back
//! to a backup from before, that hub knows nothing of it, and whoever's app
//! hadn't followed yet would go on there alone. So the hub it moved to tells
//! it too, every few minutes for that week, and it takes the move where its
//! log ends just before it ([`take_move`]).
//!
//! Neither is taken while the old hub, put back to a backup, still collects
//! what changed since: whoever signed it may have been removed.
//!
//! A community fails over the same way, to a copy a server keeps for its
//! hub's network, by a member with "Manage server": where a conversation
//! names its members' homes, a community names only the servers keeping
//! its copies (its members' homes keep none), for telling, for gathering
//! reports, and for the weekly limit's reach checks. Its old hub may be
//! the founding server's space 0, which keeps a side that won against it
//! in `founding_superseded`, and its spans of contact in `founding_contact`,
//! having no `spaces` row.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use futures_util::StreamExt as _;
use moose_crypto::keys::{PublicKey, Purpose};
use moose_identity::address::Host;
use moose_log::community::{self, Community, Side};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode, Signed, community_entry::Change};
use tokio::sync::{OnceCell, Semaphore, SemaphorePermit};

use crate::App;
use crate::community::{CommunityService, Failure};
use crate::doors::Give;
use crate::error::{ApiError, ServerError};
use crate::peer;
use crate::told;

/// Pulls back the contact spans and failover notice times a clock that was
/// ahead set to times which are yet to come, now that it is right.
pub(crate) async fn pull_back(pool: &sqlx::PgPool) -> Result<(), ServerError> {
    let contact = |table: &str| {
        format!(
            "WITH ahead AS (
                 DELETE FROM {table} WHERE last_at > now() + interval '1 hour' AND now() > {}
                 RETURNING space, domain, least(started_at, now()) AS started_at)
             INSERT INTO {table} (space, domain, started_at, last_at)
             SELECT space, domain, min(started_at), now() FROM ahead GROUP BY space, domain
             ON CONFLICT DO NOTHING",
            crate::db::MADE_ON
        )
    };
    for table in ["peer_contact", "founding_contact"] {
        sqlx::query(sqlx::AssertSqlSafe(contact(table)))
            .execute(pool)
            .await?;
    }
    let sql = format!(
        "UPDATE failover_notices
         SET next_at = CASE WHEN next_at > now() THEN now() ELSE next_at END,
             created_at = CASE WHEN created_at > now() THEN now() ELSE created_at END
         WHERE greatest(next_at, created_at) > now() + interval '1 hour' AND now() > {}",
        crate::db::MADE_ON
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
    Ok(())
}

/// How often due notices are sent.
pub const TELL_EVERY: Duration = Duration::from_secs(5);
/// How long a server that doesn't answer is told of a failover, and how long
/// the failover may still be undone.
pub(crate) const TELL_FOR_DAYS: i32 = 7;
/// When that was up, as SQL, short of [`CLAIM_SECONDS`], so that nothing
/// begun before is over after it.
const WEEK_AGO: &str = "now() - interval '7 days' + interval '1 minute'";
/// How often old hubs gone for longer are looked for.
const LOOK_EVERY: Duration = Duration::from_secs(3600);
/// A load card's largest size; real ones are under 200 bytes.
const CARD_BYTES: usize = 1024;
/// The longest wait before a server that didn't answer is told again.
const MOST_BACKOFF_SECONDS: f64 = 300.0;
/// A sending process's hold on the notices it took, so no other sends
/// them at once.
const CLAIM_SECONDS: f64 = 60.0;
const TELL_TIMEOUT: Duration = Duration::from_secs(10);
/// Notices sent at once, and those one round takes: as many as are sent
/// within the hold on them where no server answers.
const TELL_AT_ONCE: usize = 8;
const TELL_ROUND: i64 = 32;
const _: () = assert!(
    TELL_ROUND as u64 / TELL_AT_ONCE as u64 * TELL_TIMEOUT.as_secs() < CLAIM_SECONDS as u64
);
/// From how long ago on a server that was back counts as gone again, as SQL.
const GONE: &str = "now() - interval '3 days'";
/// The largest answer: the receiver's side of the split.
const ANSWER_BYTES: usize = 4 << 20;

impl peer::Page for pb::PeerFailoverAnswer {
    /// Each entry has a signature of 64 bytes.
    const ROWS: usize = ANSWER_BYTES / 64;
}
impl peer::Page for pb::PeerReach {
    const BYTES: usize = REACH_REPORTS_BYTES;
    /// Each report has a signature of 64 bytes.
    const ROWS: usize = REACH_REPORTS_BYTES / 64;
}

fn refused(code: ErrorCode, message: &str) -> Failure {
    ApiError::new(code, message).into()
}

/// The move `entry` is, if it is one, by a failover or by hand.
fn hub_move(entry: &Signed) -> Option<(pb::CommunityEntry, pb::HubMove)> {
    let (decoded, _) = community::open_entry(entry).ok()?;
    match &decoded.change {
        Some(Change::HubMove(m)) => {
            let m = m.clone();
            Some((decoded, m))
        }
        _ => None,
    }
}

/// The failover move `entry` is, if it is one.
pub fn failover_move(entry: &Signed) -> Option<(pb::CommunityEntry, pb::HubMove)> {
    hub_move(entry).filter(|(_, m)| m.reason == pb::MoveReason::Failover as i32)
}

/// Answers a member's failover move submitted to `conversation`, a
/// replica kept here, on space `conversation.space()`: takes it as the
/// conversation's next entry and serves it as its hub from now on, once
/// its hub has been out of reach from here for 15 minutes, and tells the
/// servers its log names. Refused, changing nothing, otherwise.
pub async fn take(
    app: &App,
    conversation: &CommunityService,
    author: &PublicKey,
    entry: &Signed,
) -> Result<pb::EntryAccepted, Failure> {
    if !(app.config.failover && app.config.replicas && app.config.hub_moves) {
        return Err(refused(
            ErrorCode::NotPermitted,
            "Taking conversations over from servers that can't be reached is turned off on this server.",
        ));
    }
    let Some((decoded, m)) = failover_move(entry) else {
        return Err(ApiError::malformed().into());
    };
    if Host::parse(&m.to_domain).ok().as_ref() != Some(&app.config.domain)
        || m.space != conversation.space()
    {
        return Err(refused(
            ErrorCode::NotPermitted,
            "A conversation is taken over only by the server its move names, on its copy there.",
        ));
    }
    let now = crate::gateway::now_seconds();
    if decoded.created_at.abs_diff(now) > crate::community::MAX_CLOCK_SKEW_SECONDS {
        return Err(crate::community::clock_off(decoded.created_at, now).into());
    }
    let Some(old_hub) = conversation.moved_to().await else {
        return Err(refused(
            ErrorCode::NotPermitted,
            "This conversation is hosted here already.",
        ));
    };
    let Some(state) = conversation.state().await else {
        return Err(ApiError::not_a_member().into());
    };
    let mut next = state.clone();
    next.apply(entry).map_err(|e| {
        refused(
            ErrorCode::EntryRefused,
            &format!("The server refused this change: {e}."),
        )
    })?;
    // Where the log names no hub, the core takes a report naming any hub
    // but the target; this replica knows the hub it follows, and a
    // member's device that follows a losing failover goes to the hub its
    // signer's report names.
    for signed in &m.reachability {
        let named = community::verify_reachability(&state, signed).map(|r| r.hub);
        if named.as_ref().ok() != Some(&old_hub.domain) {
            return Err(refused(
                ErrorCode::EntryRefused,
                &format!(
                    "A reachability report names a server other than this conversation's hub, {}.",
                    old_hub.domain
                ),
            ));
        }
    }
    // Within a week of the last move, the owner's rule (design 0002, open
    // question 7): taken only where every other member's home is out of
    // reach too.
    let mut waived = false;
    if !next.hub_move_exempt
        && let Err(limited) = crate::moves::once_a_week(app, conversation, now).await
    {
        let (_, signer) = community::open_entry(entry).map_err(|_| ApiError::malformed())?;
        if !others_out_of_reach(app, &state, &signer, &old_hub).await {
            return Err(limited);
        }
        waived = true;
    }
    let notify = named_servers(app, &state, &old_hub.domain);
    let accepted = conversation
        .take_failover(entry, author, app.config.failover_after, &notify)
        .await?;
    // Taken, whatever comes next: the member who asked is told so.
    if let Err(e) = app.spaces.land(conversation.space()).await {
        tracing::warn!(error = %e, space = conversation.space(), "a conversation that failed over here couldn't be read again just after; read again shortly");
    }
    tracing::info!(
        space = conversation.space(),
        told = notify.len(),
        exempt = next.hub_move_exempt,
        waived,
        "a conversation whose hub was out of reach failed over to its replica here"
    );
    match app.media.lacking(conversation.space()).await {
        Ok((0, ..)) => {}
        Ok((files, bytes, _)) => {
            tracing::error!(
                space = conversation.space(),
                files,
                bytes,
                "the conversation that failed over here lacks files; they are fetched hourly once its old server is back, which keeps them for a week: make room for files now"
            );
        }
        Err(e) => {
            tracing::warn!(error = %e, space = conversation.space(), "which files a conversation that failed over here lacks couldn't be read");
        }
    }
    Ok(accepted)
}

/// The servers told of a failover of the conversation whose state is
/// `state`: its old hub, its members' homes and those keeping copies,
/// this one left out. A community's members' homes keep no copies of it
/// (its log never turns them on), so of a community only the old hub
/// and those keeping copies.
fn named_servers(app: &App, state: &Community, old_hub: &Host) -> Vec<Host> {
    let mut named: Vec<Host> = std::iter::once(old_hub.clone())
        .chain(member_homes(state))
        .chain(state.replica_servers.iter().cloned())
        .filter(|d| *d != app.config.domain)
        .collect();
    named.sort();
    named.dedup();
    named
}

/// The homes of `state`'s members where they may keep copies: none for
/// a community.
fn member_homes(state: &Community) -> impl Iterator<Item = Host> + '_ {
    state
        .members
        .values()
        .filter(|_| state.is_conversation())
        .map(|m| m.identity.document().address.host().clone())
}

/// Whether `state`'s log names `host` as a member's home or among the
/// servers keeping copies.
fn names(state: &Community, host: &Host) -> bool {
    crate::community::names_member_home(state, host) || state.replica_servers.contains(host)
}

fn not_named_in_log() -> Failure {
    ApiError::new(
        ErrorCode::PeerNotNamed,
        "a copy whose log doesn't name the peer",
    )
    .into()
}

/// How long each other member's home is given to answer whether it
/// reaches the hub.
const ASK_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether every member of `state` other than `signer` is out of reach of
/// `old_hub` by their home's account: a home that is this server or the
/// hub itself is; another is once it doesn't answer (no connection, a
/// timeout, or a gateway in front of it answering 502, 503 or 504) or
/// answers that its own replica finds the hub out of reach. Any other
/// answer, a refusal included, counts as reaching it. The homes are asked
/// at once, each for at most `ASK_TIMEOUT`. A community's members' homes
/// keep no copies of it, so in their place each other server its log
/// names to keep copies is asked (design 0002, "Failover" under
/// communities).
async fn others_out_of_reach(
    app: &App,
    state: &Community,
    signer: &PublicKey,
    old_hub: &community::Hub,
) -> bool {
    let asked: Vec<Host> = if state.is_conversation() {
        state
            .members
            .iter()
            .filter(|(key, _)| *key != signer)
            .map(|(_, m)| m.identity.document().address.host().clone())
            .collect()
    } else {
        state.replica_servers.iter().cloned().collect()
    };
    let mut homes: Vec<Host> = asked
        .into_iter()
        .filter(|h| *h != app.config.domain && *h != old_hub.domain)
        .collect();
    homes.sort();
    homes.dedup();
    let path = format!(
        "/v1/peer/reach?hub={}&space={}",
        old_hub.domain, old_hub.space
    );
    let path = &path;
    let asked = homes.iter().map(|home| async move {
        let signature = peer::sign(app, home, "GET", path, &[], crate::gateway::now_seconds());
        let answer = app
            .peers
            .get(home, path, (&signature, Give::IfTold), None, ASK_TIMEOUT, 1024)
            .await;
        let out_of_reach = match &answer {
            Err(_) => true,
            Ok(answer)
                if matches!(answer.status.as_u16(), 502..=504) =>
            {
                true
            }
            Ok(answer) if answer.status == reqwest::StatusCode::OK => {
                pb::PeerReach::decode(answer.body.as_slice()).is_ok_and(|r| r.out_of_reach)
            }
            Ok(_) => false,
        };
        if !out_of_reach {
            tracing::info!(
                answer = ?answer.as_ref().map(|a| a.status.as_u16()),
                "another member's home didn't show the hub out of reach; a failover within the weekly limit isn't taken"
            );
        }
        out_of_reach
    });
    futures_util::future::join_all(asked)
        .await
        .into_iter()
        .all(|out| out)
}

#[derive(serde::Deserialize)]
pub struct ReachOf {
    hub: String,
    space: u64,
    /// Whether to carry the reports members left here too.
    #[serde(default)]
    reports: bool,
}

/// `GET /v1/peer/reach?hub={domain}&space={id}[&reports=true]`: whether
/// the follower of the replica kept here of the conversation hosted at
/// `hub` as `space` finds that hub out of reach now
/// (`spaces.hub_unreachable_since`), with the reports members left here
/// for it ([`left_reports`]) where asked, answered only to a server its
/// log names as a member's home or among those keeping copies.
pub async fn reach(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    axum::extract::Query(q): axum::extract::Query<ReachOf>,
    uri: axum::http::Uri,
) -> Result<Response, crate::account::Failure> {
    let ip = crate::gateway::client_ip(app.config.behind_proxy, addr, &headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let peer = peer::authenticate(&app, ip, "GET", path, &headers, &[]).await?;
    let replica: Option<(i64, bool)> = sqlx::query_as(
        "SELECT id, hub_unreachable_since IS NOT NULL FROM spaces
         WHERE replica AND moved_from = $1 AND moved_space = $2 LIMIT 1",
    )
    .bind(&q.hub)
    .bind(q.space as i64)
    .fetch_optional(&app.pool)
    .await
    .map_err(ServerError::from)?;
    let Some((id, out_of_reach)) = replica else {
        return Err(peer::not_named("no replica of that conversation"));
    };
    let named = match app.spaces.get(id as u64).await? {
        Some(service) => service.is_member_home(&peer).await || service.names_keeper(&peer).await,
        None => false,
    };
    if !named {
        return Err(peer::not_named(
            "a replica whose log doesn't name the peer as a member's home or keeper",
        ));
    }
    let reports = if q.reports {
        left_reports(&app.pool, id).await?
    } else {
        Vec::new()
    };
    Ok(peer::answer(pb::PeerReach {
        out_of_reach,
        reports,
    }))
}

/// How long a report a member left at a replica here is kept.
const REPORT_KEPT_SECONDS: f64 = 3600.0;
/// The largest answer to `GET /v1/peer/reach` with reports: one per
/// member, each under 300 bytes, for a conversation of up to a few
/// thousand members.
const REACH_REPORTS_BYTES: usize = 1 << 20;

/// The reports members left at replica `id` within the hour.
async fn left_reports(pool: &sqlx::PgPool, id: i64) -> Result<Vec<Signed>, ServerError> {
    let rows: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT report FROM reach_reports WHERE space = $1 AND until > now()")
            .bind(id)
            .fetch_all(pool)
            .await?;
    Ok(rows
        .iter()
        .filter_map(|r| Signed::decode(r.as_slice()).ok())
        .collect())
}

/// Answers `LeaveReport` on `conversation`, a replica kept here: keeps
/// `author`'s own report that the hub the replica follows was out of
/// their reach, made within 5 minutes of now, for an hour, in place of
/// any they left before.
pub async fn leave_report(
    app: &App,
    conversation: &CommunityService,
    author: &PublicKey,
    signed: &Signed,
) -> Result<(), Failure> {
    let (Some(old_hub), Some(state)) = (conversation.moved_to().await, conversation.state().await)
    else {
        return Err(refused(
            ErrorCode::NotPermitted,
            "Reports are left only at a copy of a conversation hosted elsewhere.",
        ));
    };
    if !conversation.is_member(author).await {
        return Err(ApiError::not_a_member().into());
    }
    let report = community::verify_reachability(&state, signed).map_err(|e| {
        refused(
            ErrorCode::EntryRefused,
            &format!("The server refused this report: {e}."),
        )
    })?;
    if report.member != *author {
        return Err(refused(
            ErrorCode::NotPermitted,
            "Only a member's own report is left here.",
        ));
    }
    if report.hub != old_hub.domain {
        return Err(refused(
            ErrorCode::EntryRefused,
            &format!(
                "The report names a server other than this conversation's hub, {}.",
                old_hub.domain
            ),
        ));
    }
    let now = crate::gateway::now_seconds();
    if report.at.abs_diff(now) > crate::community::MAX_CLOCK_SKEW_SECONDS {
        return Err(crate::community::clock_off(report.at, now).into());
    }
    sqlx::query(
        "INSERT INTO reach_reports (space, member, report, made_at, until)
         VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))
         ON CONFLICT (space, member) DO UPDATE SET report = $3, made_at = $4, until = EXCLUDED.until
         WHERE reach_reports.made_at <= $4",
    )
    .bind(conversation.space() as i64)
    .bind(author.as_bytes().as_slice())
    .bind(signed.encode_to_vec())
    .bind(report.at as i64)
    .bind(REPORT_KEPT_SECONDS)
    .execute(&app.pool)
    .await
    .map_err(ServerError::from)?;
    Ok(())
}

/// How long the reports other servers gave for a replica here are used
/// before they are asked again.
const GATHERED_FOR: Duration = Duration::from_secs(30);

/// The reports other servers gave for each replica here, by its space,
/// with when they were first asked for: each `GatherReports` reads these
/// within [`GATHERED_FOR`], so however many members gather at a replica,
/// each server its log names is asked at most once in that time (those
/// gathering together share the one request in flight).
#[derive(Default)]
pub struct Gathered(std::sync::Mutex<HashMap<u64, (Instant, Answers)>>);

/// Other servers' reports for one replica, asked for once.
type Answers = Arc<OnceCell<Vec<Signed>>>;

impl Gathered {
    /// The reports for replica `space`, asked for by the first caller in
    /// each [`GATHERED_FOR`]; those past it are dropped.
    fn at(&self, space: u64) -> Answers {
        let now = Instant::now();
        let mut kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|_, (at, _)| now.duration_since(*at) < GATHERED_FOR);
        kept.entry(space)
            .or_insert_with(|| (now, Arc::default()))
            .1
            .clone()
    }
}

/// The reports each server `state`'s log names as a member's home or
/// keeping copies, past this one and `old_hub`, gives for the conversation
/// `old_hub` hosts (asked at once, each for at most `ASK_TIMEOUT`; one
/// that doesn't answer adds none), unverified.
async fn ask_reports(app: &App, state: &Community, old_hub: &community::Hub) -> Vec<Signed> {
    let others: Vec<Host> = named_servers(app, state, &old_hub.domain)
        .into_iter()
        .filter(|h| *h != old_hub.domain)
        .collect();
    let path = format!(
        "/v1/peer/reach?hub={}&space={}&reports=true",
        old_hub.domain, old_hub.space
    );
    let path = &path;
    let asked = others.iter().map(|other| async move {
        let signature = peer::sign(app, other, "GET", path, &[], crate::gateway::now_seconds());
        match app
            .peers
            .get(
                other,
                path,
                (&signature, Give::IfTold),
                None,
                ASK_TIMEOUT,
                REACH_REPORTS_BYTES,
            )
            .await
        {
            Ok(answer) if answer.status == reqwest::StatusCode::OK => {
                peer::read_page::<pb::PeerReach>(&answer.body)
                    .map_or_else(|_| Vec::new(), |r| r.reports)
            }
            answer => {
                tracing::info!(
                    answer = ?answer.as_ref().map(|a| a.status.as_u16()),
                    "a server the log names gave no reachability reports for a failover"
                );
                Vec::new()
            }
        }
    });
    futures_util::future::join_all(asked)
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// Answers `GatherReports` on `conversation`, a replica kept here, for
/// member `asker`: the reports left within the hour here and at each
/// other server its log names as a member's home or keeping copies (their
/// answers shared by every member gathering here within 30 seconds,
/// [`Gathered`]), that verify against this copy's log and name the hub it
/// follows, the newest of each member.
pub async fn gather(
    app: &App,
    conversation: &CommunityService,
    asker: &PublicKey,
) -> Result<Vec<Signed>, Failure> {
    let (Some(old_hub), Some(state)) = (conversation.moved_to().await, conversation.state().await)
    else {
        return Err(refused(
            ErrorCode::NotPermitted,
            "Reports are gathered only at a copy of a conversation hosted elsewhere.",
        ));
    };
    if !conversation.is_member(asker).await {
        return Err(ApiError::not_a_member().into());
    }
    let mut found = left_reports(&app.pool, conversation.space() as i64).await?;
    let theirs = app.gathered.at(conversation.space());
    let theirs = theirs
        .get_or_init(|| ask_reports(app, &state, &old_hub))
        .await;
    found.extend(theirs.iter().cloned());
    let mut newest: std::collections::BTreeMap<PublicKey, (u64, Signed)> = Default::default();
    for signed in found {
        let Ok(report) = community::verify_reachability(&state, &signed) else {
            continue;
        };
        if report.hub != old_hub.domain {
            continue;
        }
        if newest
            .get(&report.member)
            .is_none_or(|(at, _)| *at < report.at)
        {
            newest.insert(report.member, (report.at, signed));
        }
    }
    Ok(newest.into_values().map(|(_, signed)| signed).collect())
}

/// Notes, at a conversation's hub, that `peer` asked about each of
/// `spaces`, or relayed a member's request for it, now (one statement for a new span, one to extend a span last
/// extended over 10 seconds ago), space 0 among them. Not noted, a
/// failure is logged and the request served: a missing span only lets an
/// old hub take a failover that it would otherwise refuse.
pub async fn note_contact(app: &App, spaces: &[i64], peer: &Host) {
    let (founding, numbered): (Vec<i64>, Vec<i64>) = spaces.iter().partition(|&&s| s == 0);
    for spaces in [founding, numbered] {
        let Some(&first) = spaces.first() else {
            continue;
        };
        if let Err(e) = note_spans(app, contact_table(first), &spaces, peer).await {
            tracing::warn!(error = %e, "a server's contact with conversations hosted here couldn't be noted; noted at its next request");
        }
    }
}

/// Where spans of contact with `space` are kept: space 0 has no `spaces`
/// row for `peer_contact` to name (migration 0162).
fn contact_table(space: i64) -> &'static str {
    if space == 0 {
        "founding_contact"
    } else {
        "peer_contact"
    }
}

async fn note_spans(
    app: &App,
    table: &'static str,
    spaces: &[i64],
    peer: &Host,
) -> Result<(), sqlx::Error> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO {table} (space, domain, started_at, last_at)
         SELECT s, $2, now(), now() FROM unnest($1::bigint[]) s
         WHERE NOT EXISTS (SELECT 1 FROM {table} p
                           WHERE p.space = s AND p.domain = $2
                             AND p.last_at >= now() - make_interval(secs => $3))
         ON CONFLICT DO NOTHING"
    )))
    .bind(spaces)
    .bind(peer.to_string())
    .bind(CONTACT_GAP_SECONDS)
    .execute(&app.pool)
    .await?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {table} SET last_at = now()
         WHERE space = ANY($1) AND domain = $2
           AND last_at >= now() - make_interval(secs => $3)
           AND last_at < now() - make_interval(secs => $4)"
    )))
    .bind(spaces)
    .bind(peer.to_string())
    .bind(CONTACT_GAP_SECONDS)
    .bind(CONTACT_NOTED_WITHIN_SECONDS)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// The silence after which a server's next request starts a new span of
/// contact.
const CONTACT_GAP_SECONDS: f64 = 60.0;
/// How stale a span's end may be: it is extended at most this often.
const CONTACT_NOTED_WITHIN_SECONDS: f64 = 10.0;
/// How long spans of contact are kept: past a failover's week, and the 7
/// days its new hub tells of it.
const CONTACT_KEPT_DAYS: i32 = 15;

/// Deletes spans of contact older than `CONTACT_KEPT_DAYS`.
pub async fn expire(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    for table in ["peer_contact", "founding_contact"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE last_at < now() - make_interval(days => $1)"
        )))
        .bind(CONTACT_KEPT_DAYS)
        .execute(pool)
        .await?;
    }
    sqlx::query("DELETE FROM reach_reports WHERE until < now()")
        .execute(pool)
        .await?;
    Ok(())
}

/// Records whether the `hub` of these replicas answered their follower, whose
/// `token` they must still have: the
/// first failure since it last answered starts the time a failover waits for,
/// and an answer ends it. Each comes with the highest message id the hub named
/// when it last answered.
pub async fn note_reachable(
    app: &App,
    token: [u8; 16],
    hub: &Host,
    replicas: &[(u64, Option<u64>)],
    reached: bool,
) {
    let ids: Vec<i64> = replicas.iter().map(|(id, _)| *id as i64).collect();
    let noted = if reached {
        sqlx::query(
            "UPDATE spaces SET hub_unreachable_since = NULL
             WHERE id = ANY($1) AND replica AND moved_from = $2 AND copier = $3",
        )
        .bind(ids)
        .bind(hub.as_str())
        .bind(token.as_slice())
    } else {
        let through = replicas.iter().map(|(_, through)| *through);
        let through: Vec<Option<i64>> = through
            .map(|id| id.and_then(|id| i64::try_from(id).ok()))
            .collect();
        sqlx::query(
            "UPDATE spaces SET hub_unreachable_since = coalesce(hub_unreachable_since, now()),
                    hub_through = coalesce(n.through, hub_through)
             FROM unnest($1::bigint[], $4::bigint[]) n (space, through)
             WHERE id = n.space AND replica AND moved_from = $2 AND copier = $3",
        )
        .bind(ids)
        .bind(hub.as_str())
        .bind(token.as_slice())
        .bind(through)
    }
    .execute(&app.pool)
    .await;
    if let Err(e) = noted {
        tracing::warn!(error = %e, reached, "whether a hub of copies here answered couldn't be noted; noted at its next answer");
    }
}

/// This server's copy of a log split from a failover move: the state at
/// the entry the move built on, the copy's entries after it, and whether
/// the move is among them already.
struct Split {
    at_fork: Community,
    ours: Vec<Signed>,
    _place: SemaphorePermit<'static>,
}

/// Splits looked at at once: each may hold a whole log, and any server a log
/// names can have it looked at.
static SPLITS: Semaphore = Semaphore::const_new(2);

/// Where `entry`, a failover move, meets this server's copy `service`:
/// `Ok(None)` when the copy doesn't reach the entry it built on yet.
async fn split_of(
    app: &App,
    service: &CommunityService,
    entry: &Signed,
) -> Result<Option<Split>, Failure> {
    let (decoded, _) = community::open_entry(entry).map_err(|_| ApiError::malformed())?;
    let base = decoded
        .sequence
        .checked_sub(1)
        .ok_or_else(ApiError::malformed)?;
    let (at, _) = service.stored_entries(base, 1).await?;
    let Some(at) = at.first() else {
        return Ok(None);
    };
    if community::entry_hash(at).as_slice() != decoded.previous_hash.as_slice() {
        return Err(ApiError::new(
            ErrorCode::EntryRefused,
            "The move builds on an entry this server's copy doesn't hold.",
        )
        .into());
    }
    let place = SPLITS.acquire().await.expect("never closed");
    let through = i64::try_from(base).map_err(|_| ApiError::malformed())?;
    let Some(at_fork) = crate::moves::replay(app, service.space(), through).await? else {
        return Ok(None);
    };
    let mut ours = Vec::new();
    loop {
        let next = base + 1 + ours.len() as u64;
        let (page, _) = service
            .stored_entries(next, crate::moves::REPLAY_PAGE)
            .await?;
        let last = (page.len() as i64) < crate::moves::REPLAY_PAGE;
        ours.extend(page);
        if last {
            break;
        }
    }
    Ok(Some(Split {
        at_fork,
        ours,
        _place: place,
    }))
}

/// Stores `side` as superseding the copy `service`, and tells its members
/// connected here. Servers in `retell` are told of `side` from now on in
/// place of what they were yet to be told.
async fn supersede(
    app: &App,
    service: &CommunityService,
    side: pb::Superseded,
    retell: &[Host],
) -> Result<(), ServerError> {
    let mut tx = app.pool.begin().await?;
    if service.space() == 0 {
        // This server's own community, which has no row in `spaces`.
        sqlx::query(
            "INSERT INTO founding_superseded (space, superseded) VALUES (0, $1)
             ON CONFLICT (space) DO UPDATE SET superseded = $1",
        )
        .bind(side.encode_to_vec())
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("UPDATE spaces SET superseded = $2, superseded_at = now() WHERE id = $1")
            .bind(service.space() as i64)
            .bind(side.encode_to_vec())
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM failover_notices WHERE space = $1")
        .bind(service.space() as i64)
        .execute(&mut *tx)
        .await?;
    for domain in retell {
        sqlx::query("INSERT INTO failover_notices (space, domain) VALUES ($1, $2)")
            .bind(service.space() as i64)
            .bind(domain.to_string())
            .execute(&mut *tx)
            .await?;
    }
    let gives_way = service.handle();
    told::commit_and_tell(&app.pool, tx, async move {
        if let Some(service) = gives_way {
            tracing::info!(
                space = service.space(),
                "a split of a conversation's log went the other way; this copy gave way"
            );
            service.supersede(side).await;
        }
    })
    .await?;
    Ok(())
}

/// Whether entry `sequence` of `space`'s log was stored here a week ago.
pub(crate) async fn week_old(
    pool: &sqlx::PgPool,
    space: u64,
    sequence: u64,
) -> Result<bool, ServerError> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM governance_log
                        WHERE space = $1 AND sequence = $2 AND appended_at < {WEEK_AGO})"
    )))
    .bind(space as i64)
    .bind(sequence as i64)
    .fetch_one(pool)
    .await?)
}

/// Whether this copy's side of `split` stands whatever the rule picks: a
/// failover is on it, to here or away, and a week old. The server it went to
/// may have removed since who tells of another, which this one can't know.
async fn stands(app: &App, id: u64, split: &Split) -> Result<bool, ServerError> {
    match split.ours.iter().find_map(failover_move) {
        Some((entry, _)) => week_old(&app.pool, id, entry.sequence).await,
        None => Ok(false),
    }
}

/// Whether `side` wins against the side already superseding `service`,
/// if any: both split from the copy at the same entry and the rule picks
/// `side`, or none superseded it yet.
fn wins_against_held(service: &CommunityService, at_fork: &Community, side: &[Signed]) -> bool {
    let Some(held) = service.superseded() else {
        return true;
    };
    let base = |entries: &[Signed]| {
        entries
            .first()
            .and_then(|e| community::open_entry(e).ok())
            .map(|(e, _)| e.sequence)
    };
    base(&held.entries) == base(side)
        && community::winning_side(at_fork, &held.entries, side) == Some(Side::Theirs)
}

/// The notice `peer` sent, its move's entry and the server that moved from.
pub(crate) fn read_told(
    body: &[u8],
    peer: &Host,
) -> Result<(pb::PeerFailover, Signed, Host), crate::account::Failure> {
    let told = pb::PeerFailover::decode(body)
        .map_err(|_| crate::account::Failure::bad_request("A failover notice couldn't be read."))?;
    let entry = told.entry.clone().unwrap_or_default();
    let named_peer = hub_move(&entry).is_some_and(|(_, m)| {
        Host::parse(&m.to_domain).ok().as_ref() == Some(peer) && m.space == told.space
    });
    let from = Host::parse(&told.from_domain).ok();
    let (true, Some(from)) = (named_peer, from) else {
        return Err(crate::account::Failure::bad_request(
            "A failover notice comes from the server its move names.",
        ));
    };
    Ok((told, entry, from))
}

/// `POST /v1/peer/failover`: a failover that landed at the sending server,
/// settled against this server's copy, or a move by hand it may have lost.
pub async fn told(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Result<Response, crate::account::Failure> {
    let ip = crate::gateway::client_ip(app.config.behind_proxy, addr, &headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let peer = peer::authenticate(&app, ip, "POST", path, &headers, &body).await?;
    let (told, entry, from) = read_told(&body, &peer)?;
    if from == app.config.domain && told.from_space == 0 {
        // This server's own community, which has no row in `spaces`.
        return settle_told(&app, &app.community, 0, false, &peer, told, entry).await;
    }
    let local: Option<(i64, bool)> = if from == app.config.domain {
        sqlx::query_as("SELECT id, replica FROM spaces WHERE id = $1 AND (landed OR replica)")
            .bind(told.from_space as i64)
            .fetch_optional(&app.pool)
            .await
    } else {
        // A replica that followed the failover follows its sender now.
        sqlx::query_as(
            "SELECT id, replica FROM spaces
             WHERE ((moved_from = $1 AND moved_space = $2) OR (replica AND moved_from = $3 AND moved_space = $4))
               AND (landed OR replica)
             LIMIT 1",
        )
        .bind(from.to_string())
        .bind(told.from_space as i64)
        .bind(peer.to_string())
        .bind(told.space as i64)
        .fetch_optional(&app.pool)
        .await
    }
    .map_err(ServerError::from)?;
    let Some((id, replica)) = local else {
        return Err(peer::not_named("no copy of that conversation"));
    };
    let id = id as u64;
    let Some(service) = app.spaces.get(id).await? else {
        return Err(peer::not_named("no copy of that conversation"));
    };
    settle_told(&app, &service, id, replica, &peer, told, entry).await
}

/// Settles `told`, whose move is `entry`, from `peer` against the copy
/// `service` (`id` here), answering as [`told`] does.
async fn settle_told(
    app: &App,
    service: &CommunityService,
    id: u64,
    replica: bool,
    peer: &Host,
    told: pb::PeerFailover,
    entry: Signed,
) -> Result<Response, crate::account::Failure> {
    let answered = |f| match f {
        Failure::Refused(e) if e.code == ErrorCode::PeerNotNamed => peer::not_named(&e.message),
        Failure::Refused(e) => {
            crate::account::Failure::new(StatusCode::CONFLICT, e.code, &e.message)
        }
        Failure::Server(e) => e.into(),
    };
    // Before anything else is answered: which servers keep a copy is no
    // other's business.
    if !service.ever_named(peer) {
        return Err(answered(not_named_in_log()));
    }
    if failover_move(&entry).is_none() {
        // Only the hub it left lets it go; a copy follows that hub's log.
        if !replica {
            take_move(app, service, peer, &entry)
                .await
                .map_err(answered)?;
        } else if !service
            .inspect(|state| names(state, peer))
            .await
            .unwrap_or(false)
        {
            return Err(answered(not_named_in_log()));
        }
        return Ok(peer::answer(pb::PeerFailoverAnswer::default()));
    }
    if told
        .superseded
        .as_ref()
        .and_then(|s| s.refused.as_ref())
        .is_some_and(|refused| community::entry_hash(refused) != community::entry_hash(&entry))
    {
        return Err(crate::account::Failure::bad_request(
            "A refused failover is told of by its own move.",
        ));
    }
    // The failover's own side, with what its server did since.
    let since = told.entries.iter().cloned();
    let side = told.superseded.clone().unwrap_or_else(|| pb::Superseded {
        domain: peer.to_string(),
        space: told.space,
        entries: std::iter::once(entry.clone()).chain(since).collect(),
        messages_after: told.messages_through,
        refused: None,
    });
    let answer = settle(
        app,
        service,
        id,
        replica,
        peer,
        side,
        &entry,
        told.superseded.is_none(),
    )
    .await
    .map_err(answered)?;
    Ok(peer::answer(answer))
}

/// Takes `entry`, by which a member moved this hub's `service` to `peer`,
/// where a restore lost it here. It has to be what this hub would take from
/// that member itself: the next entry of its own log, by somebody who may
/// move it as that log stands, no sooner than a week after the last move, to
/// a server the log names, and not while this hub still collects what changed
/// since its backup (`CommunityService::take_moved_away`). Whether that server
/// has all of it isn't asked again: this hub, or the one it was before the
/// restore, saw to that, and keeps what it has for a week.
async fn take_move(
    app: &App,
    service: &CommunityService,
    peer: &Host,
    entry: &Signed,
) -> Result<(), Failure> {
    let Some((decoded, _)) = hub_move(entry) else {
        return Err(ApiError::malformed().into());
    };
    let Some(state) = service.state().await else {
        return Err(not_named_in_log());
    };
    if !names(&state, peer) {
        return Err(not_named_in_log());
    }
    if decoded.sequence <= state.head_sequence {
        let (held, _) = service.stored_entries(decoded.sequence, 1).await?;
        if held.first().map(community::entry_hash) == Some(community::entry_hash(entry)) {
            return Ok(());
        }
        return Err(refused(
            ErrorCode::EntryRefused,
            "This server's log went on another way.",
        ));
    }
    state.clone().apply(entry).map_err(|e| {
        refused(
            ErrorCode::EntryRefused,
            &format!("The server refused this change: {e}."),
        )
    })?;
    let latest = crate::gateway::now_seconds() + crate::community::MAX_CLOCK_SKEW_SECONDS;
    if decoded.created_at > latest {
        return Err(refused(
            ErrorCode::Clock,
            "The move was signed later than this server's time allows.",
        ));
    }
    crate::moves::once_a_week(app, service, decoded.created_at).await?;
    if !service.take_moved_away(entry).await? {
        return Err(refused(
            ErrorCode::StaleHead,
            "This server's copy moved on meanwhile. Tell it again.",
        ));
    }
    tracing::info!(
        space = service.space(),
        "a conversation had moved from here before this server was put back to a backup; it is let go again"
    );
    Ok(())
}

/// Settles `side`, the failover `failover` that landed at `peer` (`answers`
/// true), or the side that won against it (`answers` false), against the
/// copy `id` here: answered `lost` with this copy's side where that side
/// wins against a failover.
///
/// Nothing here rests on the teller's word alone. A hub copy gives way
/// only to the failover of the server telling, once the premises it can
/// check hold ([`reached_meanwhile`]); a replica acts only where its own
/// hub tells it or it finds that hub out of reach itself
/// ([`replica_may_act`]); and the hub followed is the one the side's own
/// entries name, never the notice's `domain` unchecked.
#[allow(clippy::too_many_arguments)]
async fn settle(
    app: &App,
    service: &CommunityService,
    id: u64,
    replica: bool,
    peer: &Host,
    side: pb::Superseded,
    failover: &Signed,
    answers: bool,
) -> Result<pb::PeerFailoverAnswer, Failure> {
    let settled = pb::PeerFailoverAnswer::default();
    if let Some(refused_failover) = &side.refused {
        return settle_refused(app, service, id, replica, peer, refused_failover).await;
    }
    let (Some(first), Ok(hub)) = (side.entries.first(), Host::parse(&side.domain)) else {
        return Err(ApiError::malformed().into());
    };
    // The server whose failover this copy follows saying it gave way to
    // another side: only its word moves this copy on from it.
    let gave_way = !replica && !answers && follows(service, failover, peer).await?;
    if !replica && !answers && !gave_way {
        // The side's own server tells the hub of it; a side passed on by
        // any other server is no failover the teller took.
        return Err(refused(
            ErrorCode::NotPermitted,
            "A conversation's hub gives way only to the server its failover moved it to.",
        ));
    }
    // Before the log is read whole, which anyone with a server could ask for
    // again and again: a server it never named there is refused by what is
    // held of it.
    let base = community::open_entry(first).map_err(|_| ApiError::malformed())?;
    let base = base.0.sequence.saturating_sub(1);
    if !service
        .inspect(|state| names(state, peer))
        .await
        .unwrap_or(false)
        && service.stopped_naming_home(peer, base).is_none()
        && service.stopped_naming_keeper(peer, base).is_none()
    {
        return Err(not_named_in_log());
    }
    let split = split_of(app, service, first).await?;
    // Only a server the log names as a member's home or among those
    // keeping copies, where the failover split from this copy (its side
    // may have removed the member since), tells of a failover.
    let named = match (&split, service.state().await) {
        (Some(split), _) => names(&split.at_fork, peer),
        (None, Some(state)) => names(&state, peer),
        (None, None) => false,
    };
    if !named {
        return Err(not_named_in_log());
    }
    let Some(split) = split else {
        // The copy hasn't reached the entry the side built on: a replica
        // takes the rest from the server telling, once the side is that
        // server's own failover (its signed move names the server), signed
        // by a member here (its server can't sign one).
        let signer = community::open_entry(first).ok();
        let by_member = match (signer, service.state().await) {
            (Some((_, author)), Some(state)) => state.members.contains_key(&author),
            _ => false,
        };
        let own_failover = community::entry_hash(first) == community::entry_hash(failover);
        if replica && by_member && own_failover {
            replica_may_act(app, id, peer).await?;
            follow_new_hub(app, id, peer, side.space).await?;
            return Ok(settled);
        }
        return Err(ApiError::new(
            ErrorCode::EntryRefused,
            "The change builds on entries this server never held.",
        )
        .into());
    };
    if split.ours.first().map(community::entry_hash) == Some(community::entry_hash(first)) {
        // Told before, or already followed.
        return Ok(settled);
    }
    if split.ours.is_empty() {
        let mut next = split.at_fork.clone();
        if let Some((i, e)) = side
            .entries
            .iter()
            .enumerate()
            .find_map(|(i, entry)| next.apply(entry).err().map(|e| (i, e)))
        {
            return Err(refused(
                ErrorCode::EntryRefused,
                &format!("Entry {i} of the change doesn't follow on from this server's copy: {e}."),
            ));
        }
        // Only a side that moves the conversation is given way to: one
        // that merely extends this copy names no other hub.
        let moved = next.hub_moved_at != split.at_fork.hub_moved_at;
        if replica {
            replica_may_act(app, id, peer).await?;
            // The hub the side's entries name; a side that won by moving
            // nothing (the old hub's, against a failover this replica
            // followed but hadn't copied) keeps the hub before the split.
            match (moved, &next.hub) {
                (true, Some(to)) => follow_new_hub(app, id, &to.domain, to.space).await?,
                _ => {
                    if hub_before(&split.at_fork, failover).as_ref() != Some(&hub) {
                        return Err(refused(
                            ErrorCode::EntryRefused,
                            "The side names a server other than the hub its entries leave the conversation on.",
                        ));
                    }
                    follow_new_hub(app, id, &hub, side.space).await?;
                }
            }
        } else if !moved {
            return Err(refused(
                ErrorCode::EntryRefused,
                "The change doesn't move this conversation.",
            ));
        } else {
            if reached_meanwhile(app, service, &split, first)
                .await?
                .is_some()
            {
                return Ok(refused_by_hub(app, service, id, split.ours).await);
            }
            if !service.take_moved_away(first).await? {
                // An entry landed here since: told again, it splits.
                return Err(refused(
                    ErrorCode::StaleHead,
                    "This server's copy moved on meanwhile. Tell it again.",
                ));
            }
        }
        return Ok(settled);
    }
    let followed = service
        .superseded()
        .and_then(|s| s.entries.into_iter().next());
    if followed.as_ref().map(community::entry_hash) == Some(community::entry_hash(first)) {
        // Already given way to: its server is still answered this side.
        return Ok(pb::PeerFailoverAnswer {
            entries: split.ours,
            ..settled
        });
    }
    // Whether this copy, once the hub, follows another server's failover.
    let elsewhere = !replica
        && followed
            .as_ref()
            .or_else(|| split.ours.iter().find(|e| failover_move(e).is_some()))
            .and_then(failover_move)
            .is_some_and(|(_, m)| {
                Host::parse(&m.to_domain).ok() != Some(app.config.domain.clone())
            });
    let wins = if !replica && stands(app, id, &split).await? {
        Some(Side::Ours)
    } else {
        community::winning_side(&split.at_fork, &split.ours, &side.entries)
    };
    match wins {
        Some(Side::Theirs) if replica => {
            replica_may_act(app, id, peer).await?;
            tracing::info!(
                space = id,
                "a replica split from its conversation's log; deleted, to be copied again from the side that won"
            );
            crate::moves::delete_replica(app, id).await;
            Ok(settled)
        }
        Some(Side::Theirs) => {
            // Whether the followed failover's server has seen what would
            // void this one is for that server to say.
            if elsewhere && !gave_way {
                return Err(refused(
                    ErrorCode::StaleHead,
                    "This conversation followed another failover, whose server hasn't given way to this one. Tell it again.",
                ));
            }
            if reached_meanwhile(app, service, &split, first)
                .await?
                .is_some()
            {
                return Ok(refused_by_hub(app, service, id, split.ours).await);
            }
            let (_, author) = community::open_entry(first).map_err(|_| ApiError::malformed())?;
            if let Some(wait) = service.stays_for_now(&author).await? {
                return Err(wait.into());
            }
            if wins_against_held(service, &split.at_fork, &side.entries) {
                // The hub left is told by the server that gives way to it.
                let left = match split.ours.iter().find_map(failover_move) {
                    Some((_, m))
                        if Host::parse(&m.to_domain).ok() == Some(app.config.domain.clone()) =>
                    {
                        old_hub(app, id).await?
                    }
                    _ => None,
                };
                supersede(app, service, side, left.as_slice()).await?;
            }
            // The side this copy took meanwhile, which the failover's
            // server holds its members to until a member carries it.
            Ok(pb::PeerFailoverAnswer {
                entries: split.ours,
                ..settled
            })
        }
        _ if !answers => Ok(settled),
        _ => {
            let hub = hub_of(app, service, id).await;
            Ok(pb::PeerFailoverAnswer {
                lost: true,
                domain: hub.domain.to_string(),
                space: hub.space,
                entries: split.ours,
                refused: false,
            })
        }
    }
}

/// Whether the copy `service` follows `failover`, which `peer`'s server took:
/// by its log, or, having given way since, as the side it gave way to.
async fn follows(
    service: &CommunityService,
    failover: &Signed,
    peer: &Host,
) -> Result<bool, Failure> {
    let to = failover_move(failover).and_then(|(_, m)| Host::parse(&m.to_domain).ok());
    if to.as_ref() != Some(peer) {
        return Ok(false);
    }
    let held = match service.superseded() {
        Some(side) => side.entries.into_iter().next(),
        None => {
            let (decoded, _) =
                community::open_entry(failover).map_err(|_| ApiError::malformed())?;
            let (entries, _) = service.stored_entries(decoded.sequence, 1).await?;
            entries.into_iter().next()
        }
    };
    Ok(held.as_ref().map(community::entry_hash) == Some(community::entry_hash(failover)))
}

/// The hub the copy `id` here was taken over from.
async fn old_hub(app: &App, id: u64) -> Result<Option<Host>, ServerError> {
    let from: Option<String> = sqlx::query_scalar("SELECT moved_from FROM spaces WHERE id = $1")
        .bind(id as i64)
        .fetch_optional(&app.pool)
        .await?
        .flatten();
    Ok(from.and_then(|h| Host::parse(&h).ok()))
}

/// The hub of the copy `service` (`id` here): the one it moved or gave way
/// to, else this server.
async fn hub_of(app: &App, service: &CommunityService, id: u64) -> community::Hub {
    service.moved_to().await.unwrap_or(community::Hub {
        domain: app.config.domain.clone(),
        space: id,
    })
}

/// The old hub's answer to a failover it refuses since it was reached
/// meanwhile: `ours`, its entries after the split, which the failover's
/// server gives way to.
async fn refused_by_hub(
    app: &App,
    service: &CommunityService,
    id: u64,
    ours: Vec<Signed>,
) -> pb::PeerFailoverAnswer {
    let hub = hub_of(app, service, id).await;
    pb::PeerFailoverAnswer {
        lost: false,
        domain: hub.domain.to_string(),
        space: hub.space,
        entries: ours,
        refused: true,
    }
}

/// Settles `failover`, which the old hub it left refused, as its own
/// server `peer` tells of once it gave way to that hub: a replica here
/// that took the failover, or follows `peer`, is deleted, to be copied
/// again (members' apps ask for it); any other copy stays as it is, on
/// the old hub's side already.
async fn settle_refused(
    app: &App,
    service: &CommunityService,
    id: u64,
    replica: bool,
    peer: &Host,
    failover: &Signed,
) -> Result<pb::PeerFailoverAnswer, Failure> {
    let settled = pb::PeerFailoverAnswer::default();
    let Some(state) = service.state().await else {
        return Ok(settled);
    };
    if !names(&state, peer) {
        return Err(not_named_in_log());
    }
    if !replica {
        return Ok(settled);
    }
    let (decoded, _) = community::open_entry(failover).map_err(|_| ApiError::malformed())?;
    let (entries, _) = service.stored_entries(decoded.sequence, 1).await?;
    let took = entries.first().map(community::entry_hash) == Some(community::entry_hash(failover));
    let follows: Option<String> =
        sqlx::query_scalar("SELECT moved_from FROM spaces WHERE id = $1 AND replica")
            .bind(id as i64)
            .fetch_optional(&app.pool)
            .await
            .map_err(ServerError::from)?
            .flatten();
    if took || follows.and_then(|h| Host::parse(&h).ok()).as_ref() == Some(peer) {
        tracing::info!(
            space = id,
            "a replica took or followed a failover its old hub refused; deleted, to be copied again from that hub"
        );
        crate::moves::delete_replica(app, id).await;
    }
    Ok(settled)
}

/// Refuses, for the teller to try again, a side replica `id` is told of
/// by a server other than the hub it follows unless its follower has
/// found that hub out of reach for as long as a failover waits
/// (`failover_after`), the premise of any failover, checked here: the hub
/// settles the failover, and the replica follows it in the hub's log if
/// the hub takes it. Told again once its hub is out of reach that long,
/// it acts. A side its own hub tells of (one that gave way to the other
/// side) passes.
async fn replica_may_act(app: &App, id: u64, peer: &Host) -> Result<(), Failure> {
    let row: Option<(bool, Option<String>)> = sqlx::query_as(
        "SELECT coalesce(hub_unreachable_since <= now() - make_interval(secs => $2), false), moved_from
         FROM spaces WHERE id = $1 AND replica",
    )
    .bind(id as i64)
    .bind(app.config.failover_after.as_secs_f64())
    .fetch_optional(&app.pool)
    .await
    .map_err(ServerError::from)?;
    let Some((out_of_reach, hub)) = row else {
        return Err(
            ApiError::new(ErrorCode::PeerNotNamed, "no replica of that conversation").into(),
        );
    };
    if out_of_reach || hub.and_then(|h| Host::parse(&h).ok()).as_ref() == Some(peer) {
        return Ok(());
    }
    Err(refused(
        ErrorCode::NotPermitted,
        "This server's copy follows its hub, which it still reaches; it follows the failover once the hub takes it, or once the hub is out of reach. Tell it again.",
    ))
}

/// How far a member's write here may come after the time their report
/// says the hub was out of reach from: the 5 minutes a device's clock may
/// be off from a server's (`MAX_CLOCK_SKEW_SECONDS`), within which a
/// write sent just before the cut may land too.
const WROTE_AFTER_MARGIN_SECONDS: u64 = crate::community::MAX_CLOCK_SKEW_SECONDS;

/// At the hub a failover (`first`, the side's first entry) leaves: the
/// refusal of one it wouldn't take while it can be reached, which only
/// the server that took it checked before, if it is one. A failover not
/// exempt from the weekly limit is refused within a week of this copy's
/// last move, judged at the failover's own time, unless no member but its
/// signer reached this hub while the signer's report says it was out of
/// reach ([`others_reached`]); and any failover is refused once a member
/// whose report it carries wrote here (an entry or a message) more than
/// `WROTE_AFTER_MARGIN_SECONDS` after their report's `since`: they did
/// reach this hub then. Any failover is refused too where it was signed
/// more than the clock skew a device may have in this server's future,
/// or where the server it moved to asked this hub about the conversation
/// ([`note_contact`]) when that server says it couldn't reach it: from
/// `failover_after` before the failover was taken (its time, give or take
/// that skew) until now; that server's follower stops asking once it
/// takes the failover. A side that starts with no failover passes.
/// Err where the failover doesn't verify against the split.
async fn reached_meanwhile(
    app: &App,
    service: &CommunityService,
    split: &Split,
    first: &Signed,
) -> Result<Option<Failure>, Failure> {
    let Some((decoded, m)) = failover_move(first) else {
        return Ok(None);
    };
    let (_, signer) = community::open_entry(first).map_err(|_| ApiError::malformed())?;
    let mut next = split.at_fork.clone();
    next.apply(first).map_err(|e| {
        refused(
            ErrorCode::EntryRefused,
            &format!("The server refused this change: {e}."),
        )
    })?;
    let to = Host::parse(&m.to_domain).map_err(|_| ApiError::malformed())?;
    let now = crate::gateway::now_seconds();
    if decoded.created_at > now.saturating_add(crate::community::MAX_CLOCK_SKEW_SECONDS) {
        return Ok(Some(refused(
            ErrorCode::Clock,
            "The failover was signed later than this server's time allows.",
        )));
    }
    let taken_after = decoded
        .created_at
        .saturating_add(crate::community::MAX_CLOCK_SKEW_SECONDS)
        .saturating_sub(app.config.failover_after.as_secs());
    if server_reached(app, service, &to, taken_after).await? {
        tracing::info!(
            space = service.space(),
            "a failover was refused: the server it moved to reached this server while it says it couldn't"
        );
        return Ok(Some(refused(
            ErrorCode::NotPermitted,
            "The server this conversation failed over to reached this server meanwhile. It isn't taken over.",
        )));
    }
    let mut reports = Vec::new();
    for signed in &m.reachability {
        reports.push(
            community::verify_reachability(&split.at_fork, signed).map_err(|e| {
                refused(
                    ErrorCode::EntryRefused,
                    &format!("The server refused this change: {e}."),
                )
            })?,
        );
    }
    // Of two failovers from one point only one lands, so the other isn't a
    // move after it: both are a move after the last one before them.
    let rival = split.ours.iter().any(|e| failover_move(e).is_some());
    let last = match rival {
        true => split.at_fork.hub_moved_at,
        false => service.last_moved_at().await,
    };
    if !next.hub_move_exempt
        && let Err(limited) =
            crate::moves::once_a_week_after(app, service, last, decoded.created_at).await
    {
        // The core takes no failover without its signer's own report.
        let Some(own) = reports.iter().find(|r| r.member == signer) else {
            return Ok(Some(limited));
        };
        let window = (
            own.since.saturating_add(WROTE_AFTER_MARGIN_SECONDS),
            decoded
                .created_at
                .saturating_add(WROTE_AFTER_MARGIN_SECONDS),
        );
        if others_reached(app, service, &split.at_fork, &signer, &to, window).await? {
            tracing::info!(
                space = service.space(),
                since = own.since,
                "a failover within a week of the last move was refused: another member reached this server while its signer's report says it was out of reach"
            );
            return Ok(Some(limited));
        }
        tracing::info!(
            space = service.space(),
            since = own.since,
            "a failover within a week of the last move passes: no other member reached this server while its signer's report says it was out of reach"
        );
    }
    for report in reports {
        let after = report.since.saturating_add(WROTE_AFTER_MARGIN_SECONDS);
        let signed_by = decoded
            .created_at
            .saturating_add(WROTE_AFTER_MARGIN_SECONDS);
        if wrote_after(
            app,
            service,
            &split.at_fork,
            &report.member,
            (after, signed_by),
        )
        .await?
        {
            tracing::info!(
                space = service.space(),
                since = report.since,
                "a failover was refused: a member whose report says this server was out of reach wrote here since"
            );
            return Ok(Some(refused(
                ErrorCode::NotPermitted,
                "A member who reported this server out of reach wrote to it since. It isn't taken over.",
            )));
        }
    }
    Ok(None)
}

/// Whether a member of `at_fork`, the state at the split, other than
/// `signer` reached the copy `service` within `window` (Unix seconds,
/// exclusive start, inclusive end): an entry after the split signed by
/// anyone else, a message not from a device on record as the signer's
/// (a conversation's, and a community's sealed texts and control messages,
/// are stored without their sender, and of one deleted
/// since only its time is left), or a span of
/// contact from the home of a member other than the signer (not
/// `signer_home`, the server that took the failover, nor this one); for a
/// community, from another server its log names to keep copies, which
/// the failover's server asked in place of members' homes.
async fn others_reached(
    app: &App,
    service: &CommunityService,
    at_fork: &Community,
    signer: &PublicKey,
    signer_home: &Host,
    (after, until): (u64, u64),
) -> Result<bool, ServerError> {
    let space = service.space() as i64;
    let entries: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT entry FROM governance_log
         WHERE space = $1 AND sequence > $2
           AND appended_at > to_timestamp($3) AND appended_at <= to_timestamp($4)",
    )
    .bind(space)
    .bind(at_fork.head_sequence as i64)
    .bind(after as f64)
    .bind(until as f64)
    .fetch_all(&app.pool)
    .await?;
    let signed_by_another = entries.iter().any(|row| {
        Signed::decode(row.as_slice())
            .ok()
            .and_then(|e| community::open_entry(&e).ok())
            .is_some_and(|(_, author)| author != *signer)
    });
    if signed_by_another {
        return Ok(true);
    }
    let signers_devices: Vec<Vec<u8>> = at_fork
        .members
        .get(signer)
        .map(|m| {
            m.identity
                .document()
                .devices
                .iter()
                .map(|d| d.device_key.to_vec())
                .collect()
        })
        .unwrap_or_default();
    let others: Vec<Host> = if at_fork.is_conversation() {
        at_fork
            .members
            .iter()
            .filter(|(key, _)| *key != signer)
            .map(|(_, m)| m.identity.document().address.host().clone())
            .collect()
    } else {
        at_fork.replica_servers.iter().cloned().collect()
    };
    let others_homes: Vec<String> = others
        .into_iter()
        .filter(|h| h != signer_home && *h != app.config.domain)
        .map(|h| h.to_string())
        .collect();
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM messages
                        WHERE space = $1 AND id > 0 AND sender_device <> ALL($2)
                          AND server_time > $3 AND server_time <= $4)
             OR EXISTS (SELECT 1 FROM deleted_sends
                        WHERE space = $1 AND server_time > $3 AND server_time <= $4)
             OR EXISTS (SELECT 1 FROM {}
                        WHERE space = $1 AND domain = ANY($5)
                          AND last_at > to_timestamp($3) AND started_at <= to_timestamp($4))",
        contact_table(space)
    )))
    .bind(space)
    .bind(&signers_devices)
    .bind(after as i64)
    .bind(until as i64)
    .bind(&others_homes)
    .fetch_one(&app.pool)
    .await?)
}

/// Whether `server` asked the copy `service` about the conversation
/// (a span of contact, [`note_contact`]) after `after` (Unix seconds).
async fn server_reached(
    app: &App,
    service: &CommunityService,
    server: &Host,
    after: u64,
) -> Result<bool, ServerError> {
    let space = service.space() as i64;
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM {}
                        WHERE space = $1 AND domain = $2 AND last_at > to_timestamp($3))",
        contact_table(space)
    )))
    .bind(space)
    .bind(server.to_string())
    .bind(after as f64)
    .fetch_one(&app.pool)
    .await?)
}

/// Whether `member` of `at_fork`, the state at the split, wrote to the copy
/// `service` after `after` (Unix seconds): an entry after the split they
/// signed, a message from one of their devices, or one stored with no
/// device on record, as a conversation's are and a community's sealed
/// texts and control messages, or one deleted since, which may be theirs, until `signed_by` (the failover's time and
/// the margin): such writes after it are other members' while the old hub
/// hasn't heard of the failover yet.
async fn wrote_after(
    app: &App,
    service: &CommunityService,
    at_fork: &Community,
    member: &PublicKey,
    (after, signed_by): (u64, u64),
) -> Result<bool, ServerError> {
    let space = service.space() as i64;
    let entries: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT entry FROM governance_log
         WHERE space = $1 AND sequence > $2 AND appended_at > to_timestamp($3)",
    )
    .bind(space)
    .bind(at_fork.head_sequence as i64)
    .bind(after as f64)
    .fetch_all(&app.pool)
    .await?;
    let signed_by_member = entries.iter().any(|row| {
        Signed::decode(row.as_slice())
            .ok()
            .and_then(|e| community::open_entry(&e).ok())
            .is_some_and(|(_, author)| author == *member)
    });
    if signed_by_member {
        return Ok(true);
    }
    let devices: Vec<Vec<u8>> = at_fork
        .members
        .get(member)
        .map(|m| {
            m.identity
                .document()
                .devices
                .iter()
                .map(|d| d.device_key.to_vec())
                .collect()
        })
        .unwrap_or_default();
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages
         WHERE space = $1 AND id > 0 AND server_time > $3
           AND (sender_device = ANY($2) OR (sender_device = '' AND server_time <= $4)))
         OR EXISTS (SELECT 1 FROM deleted_sends
                    WHERE space = $1 AND server_time > $3 AND server_time <= $4)",
    )
    .bind(space)
    .bind(&devices)
    .bind(after as i64)
    .bind(signed_by as i64)
    .fetch_one(&app.pool)
    .await?)
}

/// The hub a side that moves nothing leaves the conversation on: the one
/// the log at the split names, else, where it names none (the founding
/// entry names no server), the one the failover `failover`'s signer
/// reported out of reach, as a member's device following that side does.
fn hub_before(at_fork: &Community, failover: &Signed) -> Option<Host> {
    if let Some(hub) = &at_fork.hub {
        return Some(hub.domain.clone());
    }
    let (_, m) = failover_move(failover)?;
    let (_, signer) = community::open_entry(failover).ok()?;
    m.reachability
        .iter()
        .filter_map(|r| community::verify_reachability(at_fork, r).ok())
        .find(|r| r.member == signer)
        .map(|r| r.hub)
}

/// Points replica `id` at the conversation's new hub, which its follower
/// pulls from next.
async fn follow_new_hub(app: &App, id: u64, hub: &Host, space: u64) -> Result<(), ServerError> {
    sqlx::query(
        "UPDATE spaces SET moved_from = $2, moved_space = $3, hub_unreachable_since = NULL
         WHERE id = $1 AND replica",
    )
    .bind(id as i64)
    .bind(hub.to_string())
    .bind(space as i64)
    .execute(&app.pool)
    .await?;
    app.doors.changed();
    tracing::info!(
        space = id,
        "a replica follows its conversation's failover to its new hub"
    );
    Ok(())
}

/// Tells the servers each failover that landed here names, and looks for the
/// old hubs of earlier ones, for as long as the server runs.
pub async fn tell(app: Arc<App>) {
    tokio::join!(tell_rounds(&app), async {
        let mut tick = tokio::time::interval(LOOK_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if let Err(e) = look(&app).await {
                tracing::warn!(error = %e, "looking for servers whose conversations were taken over here failed; looking again in an hour");
            }
        }
    });
}

/// Looks which old hubs of failovers more than a week ago are back, by the
/// key each had then. Nothing is told them: whatever they hold, nothing here
/// would change.
pub async fn look(app: &App) -> Result<(), ServerError> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM failover_notices n USING spaces s
         WHERE s.id = n.space AND n.created_at < {WEEK_AGO}
           AND (n.domain IS DISTINCT FROM s.moved_from OR n.server_key IS NULL)"
    )))
    .execute(&app.pool)
    .await?;
    let old: Vec<(i64, String, Vec<u8>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT space, domain, server_key FROM failover_notices
         WHERE created_at < {WEEK_AGO} AND server_key IS NOT NULL"
    )))
    .fetch_all(&app.pool)
    .await?;
    let mut servers = HashSet::new();
    for (space, domain, key) in old {
        let id = space as u64;
        let here = community::Hub {
            domain: app.config.domain.clone(),
            space: id,
        };
        let hub = match app.spaces.get(id).await {
            Ok(Some(service)) if service.superseded().is_none() => {
                service.state().await.and_then(|state| state.hub.clone())
            }
            Ok(_) => None,
            // One that can't be read holds up none of the others.
            Err(ServerError::SetAside(_)) => continue,
            Err(e) => return Err(e),
        };
        if hub == Some(here) {
            servers.insert((domain, key));
        } else {
            // It moved on from here.
            sqlx::query("DELETE FROM failover_notices WHERE space = $1")
                .bind(space)
                .execute(&app.pool)
                .await?;
        }
    }
    futures_util::stream::iter(servers)
        .for_each_concurrent(TELL_AT_ONCE, async |(domain, key)| {
            match holds_key(app, &domain, &key).await {
                Ok(true) => {
                    if let Err(e) = note_back(app, &domain, &key).await {
                        tracing::warn!(error = %e, "that a server is back couldn't be noted; looking again in an hour");
                    }
                }
                Ok(false) => {}
                Err(e) => tracing::debug!(error = %e, server = domain, "a server whose conversations were taken over here is still gone"),
            }
        })
        .await;
    Ok(())
}

/// Notes that the old hub `domain`, with `key`, is back.
async fn note_back(app: &App, domain: &str, key: &[u8]) -> Result<(), sqlx::Error> {
    let news: Vec<i64> = sqlx::query_scalar::<_, Option<i64>>(sqlx::AssertSqlSafe(format!(
        "WITH was AS (SELECT space, back_at FROM failover_notices
                      WHERE domain = $1 AND server_key = $2 AND created_at < {WEEK_AGO})
         UPDATE failover_notices n SET back_at = now() FROM was
         WHERE n.space = was.space AND n.domain = $1
         RETURNING CASE WHEN was.back_at > {GONE} THEN NULL ELSE n.space END"
    )))
    .bind(domain)
    .bind(key)
    .fetch_all(&app.pool)
    .await?
    .into_iter()
    .flatten()
    .collect();
    if !news.is_empty() {
        tracing::warn!(server = domain, spaces = ?news, "a server is back whose conversations were taken over here more than a week ago: they may go on in both places. Agree with its owner on one");
    }
    Ok(())
}

/// The old hubs back beside a community taken over here, for its owner.
pub async fn goes_on_at(app: &App) -> Result<Vec<pb::GoesOn>, sqlx::Error> {
    let rows: Vec<(String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT domain, space FROM failover_notices JOIN spaces ON spaces.id = space
         WHERE back_at > {GONE} AND kind = 0 ORDER BY space LIMIT 20"
    )))
    .fetch_all(&app.pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(domain, space)| pb::GoesOn {
            domain,
            space: space as u64,
        })
        .collect())
}

/// Whether the server at `domain` now holds `key`: by its load card, which
/// it signs anew each minute, so whoever has the domain after it can't show
/// an old one.
async fn holds_key(app: &App, domain: &str, key: &[u8]) -> Result<bool, String> {
    let host = Host::parse(domain).map_err(|e| e.to_string())?;
    let path = "/.well-known/moose/load";
    let answer = app
        .peers
        .get_public(&host, path, TELL_TIMEOUT, CARD_BYTES)
        .await?;
    let signed = Signed::decode(answer.body.as_slice()).map_err(|e| e.to_string())?;
    let key = PublicKey::from_bytes(key).map_err(|e| e.to_string())?;
    if key.verify(Purpose::LoadCard, &signed).is_err() {
        return Ok(false);
    }
    let card = pb::LoadCard::decode(signed.body.as_slice()).map_err(|e| e.to_string())?;
    let now = crate::gateway::now_seconds();
    Ok(Host::parse(&card.domain).ok() == Some(host)
        && card.at.abs_diff(now) <= crate::community::MAX_CLOCK_SKEW_SECONDS)
}

async fn tell_rounds(app: &App) {
    let mut tick = tokio::time::interval(TELL_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let failing = crate::health::Outage::default();
    loop {
        tick.tick().await;
        let done = tell_due(app).await;
        if failing.now(done.is_err())
            && let Err(e) = done
        {
            tracing::warn!(error = %e, "telling servers of failovers failed; retrying every 5 seconds");
        }
    }
}

/// Sends the notices due now, each taken for a minute so no other process
/// sends it meanwhile. One that fails holds up none of the others.
/// After a week none is sent any more.
async fn tell_due(app: &App) -> Result<(), ServerError> {
    let due: Vec<(i64, String, i32)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE failover_notices SET next_at = now() + make_interval(secs => $1)
         WHERE (space, domain) IN (
             SELECT space, domain FROM failover_notices
             WHERE next_at <= now() AND created_at >= {WEEK_AGO}
             ORDER BY by_move, next_at LIMIT $2 FOR UPDATE SKIP LOCKED)
         RETURNING space, domain, tries"
    )))
    .bind(CLAIM_SECONDS)
    .bind(TELL_ROUND)
    .fetch_all(&app.pool)
    .await?;
    futures_util::stream::iter(due)
        .for_each_concurrent(TELL_AT_ONCE, async |(space, domain, tries)| {
            if let Err(e) = tell_noted(app, space, &domain, tries).await {
                tracing::warn!(error = %e, space, "noting whether a server was told of a failover failed; telling it again in a minute");
            }
        })
        .await;
    Ok(())
}

/// Sends the notice of the failover of conversation `space` to `domain`,
/// told `tries` times before, and notes how that went.
async fn tell_noted(app: &App, space: i64, domain: &str, tries: i32) -> Result<(), sqlx::Error> {
    let done = match Host::parse(domain) {
        Ok(to) => tell_one(app, space as u64, &to).await,
        Err(_) => Ok(true),
    };
    let done = done.unwrap_or_else(|e| {
        if tries == 0 {
            tracing::info!(error = %e, space, "a server wasn't told of a failover yet; telling it again later");
        }
        false
    });
    if done {
        sqlx::query("DELETE FROM failover_notices WHERE space = $1 AND domain = $2")
            .bind(space)
            .bind(domain)
            .execute(&app.pool)
            .await?;
    } else {
        let wait = 2f64.powi(tries.clamp(0, 9) + 1).min(MOST_BACKOFF_SECONDS);
        sqlx::query(
            "UPDATE failover_notices SET tries = tries + 1, next_at = now() + make_interval(secs => $3)
             WHERE space = $1 AND domain = $2",
        )
        .bind(space)
        .bind(domain)
        .bind(wait)
        .execute(&app.pool)
        .await?;
    }
    Ok(())
}

/// Tells `to` of the failover that landed conversation `id` here: true
/// once nothing is left to tell it. Of a move by hand that is only once the
/// conversation moved on: the server it left may be put back to a backup
/// after it answered.
async fn tell_one(app: &App, id: u64, to: &Host) -> Result<bool, String> {
    let Some(service) = app.spaces.get(id).await.map_err(|e| e.to_string())? else {
        return Ok(true);
    };
    let Some(state) = service.state().await else {
        return Ok(true);
    };
    // What the other side stored past `through`, its apps send again: a
    // message this copy lacks may lie below the highest it has.
    let row: Option<(Option<String>, Option<i64>, i64)> =
        sqlx::query_as("SELECT moved_from, moved_space, replica_checked FROM spaces WHERE id = $1")
            .bind(id as i64)
            .fetch_optional(&app.pool)
            .await
            .map_err(|e| e.to_string())?;
    let Some((Some(from_domain), Some(from_space), through)) = row else {
        return Ok(true);
    };
    let through = through as u64;
    // The failover is the latest move, and this copy still the hub.
    let here = community::Hub {
        domain: app.config.domain.clone(),
        space: id,
    };
    let (Some(sequence), true) = (state.hub_moved_at, state.hub.as_ref() == Some(&here)) else {
        return Ok(true);
    };
    // Once another side won, every server but the winner is told of it.
    let superseded = service.superseded();
    if superseded
        .as_ref()
        .is_some_and(|s| s.domain == to.to_string())
    {
        return Ok(true);
    }
    let (entries, _) = service
        .stored_entries(sequence, 1)
        .await
        .map_err(|e| e.to_string())?;
    let Some(entry) = entries.into_iter().next().filter(|e| hub_move(e).is_some()) else {
        return Ok(true);
    };
    let by_hand = failover_move(&entry).is_none();
    if by_hand && superseded.is_some() {
        return Ok(true);
    }
    let from = Host::parse(&from_domain).map_err(|e| e.to_string())?;
    // Whoever is told judges the failover by what was done here since too.
    let since = match !by_hand && superseded.is_none() {
        true => entries_after(&service, sequence).await?,
        false => Vec::new(),
    };
    let notice = pb::PeerFailover {
        from_domain: from_domain.clone(),
        from_space: from_space as u64,
        space: id,
        entry: Some(entry.clone()),
        messages_through: through,
        superseded: superseded.clone(),
        entries: since,
    };
    let path = "/v1/peer/failover";
    let body = notice.encode_to_vec();
    let signature = peer::sign(app, to, "POST", path, &body, crate::gateway::now_seconds());
    let (status, answer) = app
        .peers
        .post(
            to,
            path,
            (&signature, Give::IfTold),
            body,
            TELL_TIMEOUT,
            ANSWER_BYTES,
        )
        .await?;
    if by_hand {
        return Ok(false);
    }
    // A private server whose door this one doesn't know yet answers 404 too.
    if crate::doors::no_such(status, &answer) {
        // It holds no copy the log names it for. A keeper then has nothing
        // to be told; the old hub may be back from a backup older than this
        // server's part in the log, until members' apps give back the rest.
        return Ok(*to != from);
    }
    if status != reqwest::StatusCode::OK {
        return Err(format!("it answered {status}"));
    }
    let answer: pb::PeerFailoverAnswer = peer::read_page(&answer)?;
    if answer.refused && superseded.is_none() && *to == from {
        let retell = named_servers(app, &state, &from);
        let hub = community::Hub {
            domain: from,
            space: from_space as u64,
        };
        let side = RefusedBy {
            hub,
            failover: &entry,
            entries: answer.entries,
            messages_after: through,
        };
        give_way_to_refusal(app, &service, side, &retell)
            .await
            .map_err(|e| format!("{e:?}"))?;
        return Ok(true);
    }
    if !answer.lost && !answer.entries.is_empty() && superseded.is_none() && *to == from {
        // The old hub gave way, answering the side it took meanwhile.
        let kept = service
            .keep_lost_side(answer.entries)
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!(
            space = id,
            kept,
            "the old hub gave way to a failover here, answering its side of the split"
        );
        return Ok(true);
    }
    if answer.lost && superseded.is_none() {
        let retell = named_servers(app, &state, &from);
        let before = community::Hub {
            domain: from,
            space: from_space as u64,
        };
        give_way(app, &service, answer, before, through, &retell)
            .await
            .map_err(|e| format!("{e:?}"))?;
    }
    Ok(true)
}

/// The most bytes of entries after a failover that its notice carries.
const NOTICE_BYTES: usize = 1 << 20;

/// The entries of the copy `service` after entry `sequence`, in order, as many
/// as a notice takes: a first part of them replays, and only says less.
async fn entries_after(service: &CommunityService, sequence: u64) -> Result<Vec<Signed>, String> {
    let (mut all, mut left) = (Vec::new(), NOTICE_BYTES);
    loop {
        let next = sequence + 1 + all.len() as u64;
        let (page, _) = service
            .stored_entries(next, crate::moves::REPLAY_PAGE)
            .await
            .map_err(|e| e.to_string())?;
        let last = (page.len() as i64) < crate::moves::REPLAY_PAGE;
        for entry in page {
            let Some(rest) = left.checked_sub(entry.encoded_len()) else {
                return Ok(all);
            };
            left = rest;
            all.push(entry);
        }
        if last {
            return Ok(all);
        }
    }
}

/// The old hub's refusal of the failover that landed a conversation here.
struct RefusedBy<'a> {
    /// The old hub, as this copy followed it before the failover.
    hub: community::Hub,
    failover: &'a Signed,
    /// Its entries after the split, as it answered.
    entries: Vec<Signed>,
    /// The message id up to which this copy held all its hub listed when the
    /// failover landed.
    messages_after: u64,
}

/// Gives way to the old hub that refused the failover here since it was
/// reached meanwhile, once its entries follow on from the split here
/// (whatever the rule would pick: the failover's premise, that no one
/// reached that hub, was false). The old hub is trusted for this as the
/// hub this copy followed before: it can only return the conversation to
/// itself, as the log named it before the failover, while this server
/// reaches it.
async fn give_way_to_refusal(
    app: &App,
    service: &CommunityService,
    refused: RefusedBy<'_>,
    retell: &[Host],
) -> Result<(), Failure> {
    let Some(split) = split_of(app, service, refused.failover).await? else {
        return Ok(());
    };
    let mut next = split.at_fork.clone();
    if let Some((i, e)) = refused
        .entries
        .iter()
        .enumerate()
        .find_map(|(i, entry)| next.apply(entry).err().map(|e| (i, e)))
    {
        tracing::warn!(space = service.space(), entry = i, error = %e, "the old hub refused a failover here, answering entries that don't follow on from the split; kept");
        return Ok(());
    }
    let side = pb::Superseded {
        domain: refused.hub.domain.to_string(),
        space: refused.hub.space,
        entries: refused.entries,
        messages_after: refused.messages_after,
        refused: Some(refused.failover.clone()),
    };
    let retell: Vec<Host> = retell
        .iter()
        .filter(|d| **d != refused.hub.domain)
        .cloned()
        .collect();
    tracing::info!(
        space = service.space(),
        "the old hub refused the failover here, since it was reached meanwhile; giving way to it"
    );
    supersede(app, service, side, &retell).await?;
    Ok(())
}

/// The hub that `side`, entries that follow on from `at_fork`, leaves the
/// conversation on: the one they move it to, else the one it had there, which
/// is `before` where the log names none.
fn hub_after(
    at_fork: &Community,
    side: &[Signed],
    before: community::Hub,
) -> Option<community::Hub> {
    let mut next = at_fork.clone();
    for entry in side {
        next.apply(entry).ok()?;
    }
    match next.hub_moved_at != at_fork.hub_moved_at {
        true => next.hub,
        false => Some(at_fork.hub.clone().unwrap_or(before)),
    }
}

/// Gives way to the side another server answered wins against the
/// failover here, once the same rule picks it here. The hub followed then is
/// the one that side's entries leave the conversation on, `before` being the
/// one it had before the failover here, whatever the answer names.
async fn give_way(
    app: &App,
    service: &CommunityService,
    answer: pb::PeerFailoverAnswer,
    before: community::Hub,
    messages_after: u64,
    retell: &[Host],
) -> Result<(), Failure> {
    let Some(first) = answer.entries.first() else {
        return Ok(());
    };
    let Some(split) = split_of(app, service, first).await? else {
        return Ok(());
    };
    let theirs = &answer.entries;
    let hub = hub_after(&split.at_fork, theirs, before).filter(|hub| {
        hub.domain != app.config.domain
            && community::winning_side(&split.at_fork, &split.ours, theirs) == Some(Side::Theirs)
            && wins_against_held(service, &split.at_fork, theirs)
    });
    let Some(hub) = hub else {
        tracing::warn!(
            space = service.space(),
            "a server answered that its side of a split wins, which it doesn't by the rule here; kept"
        );
        return Ok(());
    };
    let side = pb::Superseded {
        domain: hub.domain.to_string(),
        space: hub.space,
        entries: answer.entries,
        messages_after,
        refused: None,
    };
    let retell: Vec<Host> = retell
        .iter()
        .filter(|d| **d != hub.domain)
        .cloned()
        .collect();
    supersede(app, service, side, &retell).await?;
    Ok(())
}
