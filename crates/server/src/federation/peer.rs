//! Requests between servers: signing the ones this server makes, and
//! checking the ones it answers.
//!
//! A request carries `Moose-Peer: {from} {time} {signature}`, the
//! signature by `from`'s server key over a `PeerRequest` that names both
//! servers, the method, the path with its query, the body's SHA-256 and
//! the time. The receiver rebuilds that from the request it got, so a
//! signature fits only the request it came with, and only at the server
//! it names. It answers, cheapest check first, so nothing is fetched for a
//! request that fails a local one:
//!
//! 1. within the sending network's rate limit;
//! 2. signed within 5 minutes of now (`PEER_CLOCK`);
//! 3. by the key the card at `from`'s own domain gives (`PEER_UNKNOWN`),
//!    read as call tickets read it (servers.rs);
//! 4. within `from`'s own rate limit: 50 requests a second;
//! 5. about a space whose log names `from` in a role here (a member's
//!    home, or a server keeping copies that shares a network with this
//!    one), or that one of its members granted `from` a copy of
//!    (`PEER_NOT_NAMED`, also for a space that isn't here, so a peer
//!    learns nothing of spaces it has no part in). This server's own
//!    community, space 0, names servers keeping copies alone.

use std::net::{IpAddr, SocketAddr};
use std::path::Path as FilePath;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_crypto::keys::{PublicKey, Purpose};
use moose_identity::address::Host;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt as _;

use crate::account::Failure;
use crate::community::CommunityService;
use crate::doors::{self, Door, Give};
use crate::error::ServerError;
use crate::gateway::{client_ip, now_seconds};
use crate::servers::NoKey;
use crate::{App, community};

/// The header a server's request is signed in.
pub const HEADER: &str = "moose-peer";
/// The header a member's `CopyGrant` travels in, for a server that is no
/// member's home.
pub const GRANT_HEADER: &str = "moose-grant";
/// The longest a `CopyGrant` may run: a copy may take 6 hours, and one
/// whose move is unsettled is read again for a week.
pub const GRANT_FOR: u64 = 8 * 24 * 3600;
/// How far a request's time may be from this server's clock.
pub const SIGNED_WITHIN: u64 = 300;
/// Requests one peer may make each second, and at once.
pub const PEER_PER_SECOND: f64 = 50.0;
pub const PEER_BURST: f64 = 100.0;
/// Entries in one answer to a log pull.
pub const LOG_PAGE: i64 = 500;

/// The bytes a server signs for one request.
fn request_body(
    from: &Host,
    to: &Host,
    method: &str,
    path: &str,
    body: &[u8],
    time: u64,
) -> Vec<u8> {
    pb::PeerRequest {
        from: from.to_string(),
        to: to.to_string(),
        method: method.to_string(),
        path: path.to_string(),
        body_sha256: Sha256::digest(body).to_vec(),
        time,
    }
    .encode_to_vec()
}

/// The `Moose-Peer` header value for this server's request to `to`.
pub fn sign(app: &App, to: &Host, method: &str, path: &str, body: &[u8], time: u64) -> String {
    let from = &app.config.domain;
    let signed = app.server.sign(
        Purpose::PeerRequest,
        request_body(from, to, method, path, body, time),
    );
    format!("{from} {time} {}", B64.encode(&signed.signature))
}

pub(crate) fn refused(status: StatusCode, code: ErrorCode, message: &str, cause: &str) -> Failure {
    Failure::new(status, code, message).because(cause)
}

fn unknown(cause: &str) -> Failure {
    refused(
        StatusCode::UNAUTHORIZED,
        ErrorCode::PeerUnknown,
        "This server couldn't verify the requesting server by its card.",
        cause,
    )
}

fn clock(cause: &str) -> Failure {
    refused(
        StatusCode::UNAUTHORIZED,
        ErrorCode::PeerClock,
        "The requesting server's clock is more than 5 minutes off.",
        cause,
    )
}

/// A space this server doesn't hold, or whose log names the requesting
/// server in no role: told apart by no one but this server's log.
pub fn not_named(cause: &str) -> Failure {
    refused(
        StatusCode::NOT_FOUND,
        ErrorCode::PeerNotNamed,
        "This server serves nothing of that to the requesting server.",
        cause,
    )
}

/// The server that signed this request, once it passes checks 1 to 4.
pub async fn authenticate(
    app: &App,
    ip: IpAddr,
    method: &str,
    path: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Host, Failure> {
    app.peer_ip_limits
        .take(&community::prefix(ip), Instant::now())
        .map_err(Failure::limited)?;
    let from = PeerHeader::read(headers, ip)?
        .verify(app, method, path, body)
        .await?;
    app.peer_limits
        .take(&from, Instant::now())
        .map_err(Failure::limited)?;
    // A hello is the answer to one, or brings one with its hour.
    if path != doors::HELLO {
        doors::heard(app, &from).await;
    }
    Ok(from)
}

/// A request's `Moose-Peer` header, read, and signed within
/// `SIGNED_WITHIN` of now: who says they sent the request, which only
/// [`PeerHeader::verify`] confirms, over its body.
pub struct PeerHeader {
    from: Host,
    time: u64,
    signature: Vec<u8>,
    /// Where the request came from.
    ip: IpAddr,
    /// The door the sender says is its own.
    door: Option<Door>,
}

/// The server a request says it is from, which nothing shows yet.
pub fn named(headers: &HeaderMap) -> Option<Host> {
    let value = headers.get(HEADER)?.to_str().ok()?;
    Host::parse(value.split(' ').next()?).ok()
}

/// The key of `server`, which a request from `ip` names, by its card, read
/// again with `again`. Only a server of this one's network, or one a space
/// here has dealings with, is no stranger: others' names never keep it
/// waiting, not after a restart either.
pub async fn key_of(
    app: &App,
    server: &Host,
    again: bool,
    ip: IpAddr,
) -> Result<Result<PublicKey, NoKey>, ServerError> {
    if app.network.lists(server) {
        return Ok(app.peers.key_known(server, again).await);
    }
    match app.peers.key_for(server, again, ip).await {
        Err(NoKey::Limited(_)) if app.spaces.deal_with(server).await? => {
            Ok(app.peers.key_known(server, again).await)
        }
        read => Ok(read),
    }
}

impl PeerHeader {
    pub fn read(headers: &HeaderMap, ip: IpAddr) -> Result<PeerHeader, Failure> {
        let malformed =
            || Failure::bad_request("A server's request carried no valid Moose-Peer header.");
        let value = headers
            .get(HEADER)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(malformed)?;
        let mut parts = value.split(' ');
        let (Some(from), Some(time), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(malformed());
        };
        let from = Host::parse(from).map_err(|_| malformed())?;
        let time: u64 = time.parse().map_err(|_| malformed())?;
        let signature = B64.decode(signature).map_err(|_| malformed())?;
        if time.abs_diff(now_seconds()) > SIGNED_WITHIN {
            return Err(clock("a peer request more than 5 minutes from now"));
        }
        Ok(PeerHeader {
            from,
            time,
            signature,
            ip,
            door: doors::door_in(headers, doors::HEADER),
        })
    }

    /// The server the header names, not yet verified.
    pub fn from(&self) -> &Host {
        &self.from
    }

    /// Refuses a header naming a server whose card can't be read, before
    /// its body is: the card is read, or found cached, for the signature
    /// anyway.
    pub async fn sender_known(&self, app: &App) -> Result<(), Failure> {
        self.key(app, false).await.map(|_| ())
    }

    /// The door the request gives, if it isn't the one known already.
    fn new_door(&self, app: &App) -> Option<&Door> {
        let door = self.door.as_ref()?;
        (app.peers.door_of(&self.from).as_ref() != Some(door)).then_some(door)
    }

    /// The sender's key as its card gives it, read again with `again`;
    /// through the door the request gives first, since there may be no
    /// other way to it.
    async fn key(&self, app: &App, again: bool) -> Result<PublicKey, Failure> {
        if let Some(door) = self.new_door(app)
            && let Some(key) = app.peers.behind(&self.from, door, self.ip).await
        {
            return Ok(key);
        }
        let read = key_of(app, &self.from, again, self.ip).await?;
        read.map_err(|e| match e {
            NoKey::Unread(e) => unknown(&e.to_string()),
            NoKey::Limited(wait) => Failure::limited(wait),
        })
    }

    /// While this server's clock may be ahead (expiry.rs), the time a server
    /// known here just signed says that it isn't: only one from an address
    /// on the internet, as one on the same machine has the same clock. A
    /// member's home that means harm can end the wait so too, but only while
    /// this server's clock is wrong and by setting its own to match.
    async fn tell_the_time(&self, app: &App) {
        let clock = &app.delivery.clock;
        let now = now_seconds();
        if !clock.waits(now) || !crate::public_only::public_address(self.ip) {
            return;
        }
        let known = app.network.lists(&self.from)
            || app.spaces.deal_with(&self.from).await.unwrap_or(false);
        if known && let Err(e) = clock.agreed(&app.pool, now).await {
            tracing::warn!(error = %e, "noting that another server's clock says the same failed; trying again with its next request");
        }
    }

    /// The server that signed `method`, `path` and `body` with this
    /// header (check 3).
    pub async fn verify(
        &self,
        app: &App,
        method: &str,
        path: &str,
        body: &[u8],
    ) -> Result<Host, Failure> {
        let signed = pb::Signed {
            body: request_body(
                &self.from,
                &app.config.domain,
                method,
                path,
                body,
                self.time,
            ),
            signature: self.signature.clone(),
            second: Vec::new(),
        };
        let verifies = |key: PublicKey| key.verify(Purpose::PeerRequest, &signed).is_ok();
        let key = self.key(app, false).await?;
        if !verifies(key) {
            // Its key may have changed since its card was read.
            let again = self.key(app, true).await?;
            if !verifies(again) {
                return Err(unknown("a peer request its sender's key didn't sign"));
            }
        }
        // Its card was read through the door it gave, with the key that
        // signed this.
        if let Some(door) = self.new_door(app)
            && app.peers.keep(&self.from, door)
        {
            doors::store(app, &self.from, door).await;
        }
        app.copies.heard_of(&self.from);
        self.tell_the_time(app).await;
        Ok(self.from.clone())
    }
}

/// A space served here: a numbered one, or this server's own community
/// (space 0), which [`App::community`] keeps.
pub enum Served<'a> {
    Space(Arc<CommunityService>),
    Community(&'a CommunityService),
}

impl std::ops::Deref for Served<'_> {
    type Target = CommunityService;

    fn deref(&self) -> &CommunityService {
        match self {
            Served::Space(s) => s,
            Served::Community(c) => c,
        }
    }
}

/// Space `space` as peers read it: this server's community for 0, which
/// peers read like any space once its log names them to keep copies.
async fn served(app: &App, space: u64) -> Result<Option<Served<'_>>, Failure> {
    if space == 0 {
        return Ok(Some(Served::Community(&app.community)));
    }
    Ok(app
        .spaces
        .get(space)
        .await
        .map_err(Failure::from)?
        .map(Served::Space))
}

/// The space `space` if it is here and its log names `peer` in a role
/// (the home of one of a conversation's members, or a server keeping
/// copies that shares a network with this one), or `grant` (the
/// `Moose-Grant` header's) lets `peer` copy it. A server named to keep
/// copies stays named after the member who named it leaves: outside this
/// server's network it is served nothing.
pub async fn space_naming<'a>(
    app: &'a App,
    space: u64,
    peer: &Host,
    grant: Option<&pb::Signed>,
) -> Result<Served<'a>, Failure> {
    let service = served(app, space)
        .await?
        .ok_or_else(|| not_named("no such space"))?;
    let named = service.is_member_home(peer).await
        || (service.names_keeper(peer).await
            && app.network.shares(app, peer).await == crate::network::Shared::Yes);
    if !named {
        let granted = match (grant, &service) {
            (Some(g), Served::Space(_)) => granted(app, &service, peer, g).await,
            _ => false,
        };
        if !granted {
            return Err(not_named("a space whose log doesn't name the peer"));
        }
    }
    Ok(service)
}

/// Whether `grant` lets `to` copy `conversation`, hosted here: a
/// `CopyGrant` naming this server, the conversation's id here and `to`,
/// unexpired and running at most 8 days, signed by a member now, whose
/// account here is neither suspended nor deleted. Once the conversation
/// moved to `to`, its other members need the copy too, and the grant counts
/// whoever gave it.
pub async fn granted(
    app: &App,
    conversation: &CommunityService,
    to: &Host,
    grant: &pb::Signed,
) -> bool {
    let Ok(g) = pb::CopyGrant::decode(grant.body.as_slice()) else {
        return false;
    };
    let Ok(member) = PublicKey::from_bytes(&g.member) else {
        return false;
    };
    let now = now_seconds();
    let valid = g.hub == app.config.domain.to_string()
        && g.space == conversation.space()
        && Host::parse(&g.to).ok().as_ref() == Some(to)
        && g.expires > now
        && g.expires <= now.saturating_add(GRANT_FOR)
        && member.verify(Purpose::CopyGrant, grant).is_ok()
        && conversation.is_member(&member).await;
    if !valid {
        return false;
    }
    if conversation
        .moved_to()
        .await
        .is_some_and(|hub| hub.domain == *to)
    {
        return true;
    }
    let keys = crate::operator::keys_anywhere(app, &member).await;
    let ended = crate::operator::shut_out(&app.pool, &keys).await;
    ended.is_ok_and(|why| why.is_none())
}

/// The `Moose-Grant` header's grant, if it carries one; a header that
/// isn't one counts as none.
pub(crate) fn grant_of(headers: &HeaderMap) -> Option<pb::Signed> {
    let value = headers.get(GRANT_HEADER)?.to_str().ok()?;
    pb::Signed::decode(B64.decode(value).ok()?.as_slice()).ok()
}

/// A protobuf answer, which a repeat of the request gets again unchanged.
pub(crate) fn answer(message: impl moose_proto::Message) -> Response {
    answer_bytes(message.encode_to_vec())
}

/// An answer of encoded protobuf bytes.
pub(crate) fn answer_bytes(bytes: impl Into<axum::body::Body>) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/x-protobuf"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes.into(),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct After {
    after: Option<u64>,
    copy: Option<u64>,
}

/// `GET /v1/peer/spaces/{space}/log?after={sequence}`: up to 500 entries
/// after `sequence` (from the founding entry without it), the head, and
/// each signer's latest attestation. To the server that a failover this copy
/// gave way to moved the conversation to, for its space `copy`, the entries
/// are those of that side: put back to a backup, it may be a copy of this one
/// again, and each would send the members to the other. What this copy took in
/// their place comes along, as in the answer to a failover. A server the log no
/// longer names in
/// a role, but did at `sequence`, gets the entries through the one that
/// stopped naming it, and neither head nor attestations, so its replica
/// sees that it is to go: as a member's home always, as a server keeping
/// copies only while it shares a network with this one, as `space_naming`
/// serves it while named.
pub async fn log(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    Query(after): Query<After>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let ip = client_ip(app.config.behind_proxy, addr, &headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let peer = authenticate(&app, ip, "GET", path, &headers, &[]).await?;
    let first = after.after.map_or(0, |a| a.saturating_add(1));
    let service = match space_naming(&app, space, &peer, grant_of(&headers).as_ref()).await {
        Ok(service) => {
            crate::failover::note_contact(&app, &[i(space)], &peer).await;
            service
        }
        Err(refused) => {
            let Some(after) = after.after else {
                return Err(refused);
            };
            let Some(service) = served(&app, space).await? else {
                return Err(refused);
            };
            let home = service.stopped_naming_home(&peer, after);
            let keeper = match service.stopped_naming_keeper(&peer, after) {
                Some(through)
                    if app.network.shares(&app, &peer).await == crate::network::Shared::Yes =>
                {
                    Some(through)
                }
                _ => None,
            };
            let Some(through) = home.max(keeper) else {
                return Err(refused);
            };
            let limit = LOG_PAGE.min(i64::try_from(through - after).unwrap_or(LOG_PAGE));
            let (entries, _) = service.stored_entries(first, limit).await?;
            return Ok(answer(pb::PeerLog {
                entries,
                head: None,
                attestations: Vec::new(),
                takeovers: Vec::new(),
                undone: Vec::new(),
            }));
        }
    };
    if let Some(copy) = after.copy
        && let Some((from, side)) = service.gave_way_to(&peer, copy)
    {
        let own = i64::try_from(from.saturating_sub(first)).unwrap_or(LOG_PAGE);
        let (mut entries, mut undone) = (Vec::new(), Vec::new());
        if own > 0 {
            (entries, _) = service.stored_entries(first, own.min(LOG_PAGE)).await?;
        }
        if own <= LOG_PAGE {
            let taken = usize::try_from(first.saturating_sub(from)).unwrap_or(usize::MAX);
            entries.extend(side.into_iter().skip(taken));
            undone = undone_since(&service, from).await?;
        }
        return Ok(answer(pb::PeerLog {
            entries,
            undone,
            head: None,
            attestations: Vec::new(),
            takeovers: Vec::new(),
        }));
    }
    let (entries, head) = service.stored_entries(first, LOG_PAGE).await?;
    let attestations = service.stored_attestations().await?;
    let takeovers = crate::takeovers::known(&app.pool, service.space()).await?;
    Ok(answer(pb::PeerLog {
        entries,
        head,
        attestations,
        takeovers,
        undone: Vec::new(),
    }))
}

/// All that `service` took from entry `from` on: the server it is handed to
/// holds its members to no more than comes along.
async fn undone_since(
    service: &CommunityService,
    from: u64,
) -> Result<Vec<pb::Signed>, ServerError> {
    let (mut undone, head) = service.stored_entries(from, UNDONE_MOST).await?;
    let mut bytes = 0;
    let fit = undone.iter().take_while(|entry| {
        bytes += moose_proto::Message::encoded_len(*entry);
        bytes <= PAGE_BYTES
    });
    undone.truncate(fit.count());
    let through = from + undone.len() as u64;
    if let Some(head) = head.filter(|head| head.sequence >= through) {
        tracing::warn!(
            space = service.space(),
            handed = undone.len(),
            left_out = head.sequence + 1 - through,
            "a takeover is handed back to a server that was put back to before it, and what this one took meanwhile is too much for one answer: who was removed or restricted in the entries left out has to be again"
        );
    }
    Ok(undone)
}

/// The most entries undone that one page of a log has.
const UNDONE_MOST: i64 = 50_000;
/// Bytes past which a page of commits or messages ends early.
pub const PAGE_BYTES: usize = 8 * 1024 * 1024;
/// Commits in one page.
pub const COMMITS_PAGE: i64 = 100;
/// Messages in one page, at most and by default.
pub const MESSAGES_PAGE: u32 = 1000;

/// The peer a request came from, and the space it names if that space's
/// log names the peer.
async fn peer_and_space<'a>(
    app: &'a App,
    addr: SocketAddr,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    space: u64,
) -> Result<(Host, Served<'a>), Failure> {
    let ip = client_ip(app.config.behind_proxy, addr, headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let peer = authenticate(app, ip, "GET", path, headers, &[]).await?;
    let service = space_naming(app, space, &peer, grant_of(headers).as_ref()).await?;
    Ok((peer, service))
}

/// As [`peer_and_space`], noting the peer's contact
/// (`failover::note_contact`). Not for groups and files: a server that took
/// a failover still asks for those, for the files its copy lacks, and its
/// contact since would have the failover refused.
async fn noted_space<'a>(
    app: &'a App,
    addr: SocketAddr,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    space: u64,
) -> Result<Served<'a>, Failure> {
    let (peer, service) = peer_and_space(app, addr, headers, uri, space).await?;
    crate::failover::note_contact(app, &[i(space)], &peer).await;
    Ok(service)
}

fn i(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

/// A transaction whose queries all see one moment.
async fn snapshot(
    pool: &sqlx::PgPool,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

fn u(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

/// `GET /v1/peer/spaces/{space}/groups`: the space's text channel groups
/// and every channel's segments, as stored.
pub async fn groups(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let (_, service) = peer_and_space(&app, addr, &headers, &uri, space).await?;
    let space = i(service.space());
    // One snapshot: a step stored in between begins a segment no group is at.
    let mut tx = snapshot(&app.pool).await?;
    let groups: Vec<(i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT channel, epoch, head_sequence, start_epoch FROM groups WHERE space = $1 ORDER BY channel",
    )
    .bind(space)
    .fetch_all(&mut *tx)
    .await?;
    let segments: Vec<(i64, i64, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT channel, channel_start, group_name, group_start, ended_at_head FROM group_segments
         WHERE space = $1 ORDER BY channel, channel_start",
    )
    .bind(space)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(answer(pb::PeerGroups {
        groups: groups
            .into_iter()
            .map(|(name, epoch, head, start)| pb::PeerGroup {
                name: u(name),
                epoch: u(epoch),
                head_sequence: u(head),
                start_epoch: u(start),
            })
            .collect(),
        segments: segments
            .into_iter()
            .map(
                |(channel, start, group, group_start, ended)| pb::PeerSegment {
                    channel: u(channel),
                    channel_start: u(start),
                    group_name: u(group),
                    group_start: u(group_start),
                    ended: ended.is_some(),
                    ended_at_head: ended.map_or(0, u),
                },
            )
            .collect(),
    }))
}

#[derive(Deserialize)]
pub struct GroupAfter {
    group: u64,
    after: Option<u64>,
}

/// `GET /v1/peer/spaces/{space}/events?group={name}&after={epoch}`: the
/// group's commits after `epoch` (from its first without it), oldest
/// first, as stored: up to 100, ending early past 8 MiB.
pub async fn events(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    Query(q): Query<GroupAfter>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let service = noted_space(&app, addr, &headers, &uri, space).await?;
    let first = q.after.map_or(0, |a| a.saturating_add(1));
    type Row = (i64, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, i64, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT epoch, commit, welcome, tree, head_sequence, extract(epoch FROM created_at)::bigint
         FROM group_commits WHERE space = $1 AND channel = $2 AND epoch >= $3
         ORDER BY epoch LIMIT $4",
    )
    .bind(i(service.space()))
    .bind(i(q.group))
    .bind(i(first))
    .bind(COMMITS_PAGE)
    .fetch_all(&app.pool)
    .await?;
    let mut commits = Vec::new();
    let mut bytes = 0;
    for (epoch, commit, welcome, tree, head, created) in rows {
        let size =
            commit.len() + welcome.as_ref().map_or(0, Vec::len) + tree.as_ref().map_or(0, Vec::len);
        if !commits.is_empty() && bytes + size > PAGE_BYTES {
            break;
        }
        bytes += size;
        commits.push(pb::PeerCommit {
            epoch: u(epoch),
            commit,
            has_welcome: welcome.is_some(),
            welcome: welcome.unwrap_or_default(),
            has_tree: tree.is_some(),
            tree: tree.unwrap_or_default(),
            head_sequence: u(head),
            created_at: u(created),
        });
    }
    Ok(answer(pb::PeerCommits { commits }))
}

#[derive(Deserialize)]
pub struct StatusesAfter {
    after: Option<String>,
}

/// `GET /v1/peer/spaces/{space}/statuses?after={member key as hex}`: the
/// statuses stored for the space's members, sealed as they are, and who
/// appears offline, in the order of their keys: up to 500.
pub async fn statuses(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    Query(q): Query<StatusesAfter>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let service = noted_space(&app, addr, &headers, &uri, space).await?;
    let after = match q.after.as_deref() {
        None | Some("") => Vec::new(),
        Some(key) => crate::media::unhex::<32>(key)
            .ok_or_else(|| Failure::bad_request("A member's key must be hex."))?
            .to_vec(),
    };
    let page = crate::status::peer_page(&app.pool, service.space(), &after).await?;
    Ok(answer(page))
}

#[derive(Deserialize)]
pub struct MessagesAfter {
    after: Option<u64>,
    limit: Option<u32>,
}

/// `GET /v1/peer/spaces/{space}/messages?after={id}&limit={n}`: the
/// space's messages after `after` by id, as stored, with the files they
/// carry (of a release, how many; [`release_files`] lists them): up to `limit` (at most 1,000), ending early past 8 MiB. Every
/// message in (after, through] is in the page.
pub async fn messages(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    Query(q): Query<MessagesAfter>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let service = noted_space(&app, addr, &headers, &uri, space).await?;
    let space = i(service.space());
    let after = q.after.unwrap_or(0);
    let limit = match q.limit {
        None | Some(0) => MESSAGES_PAGE,
        Some(n) => n.min(MESSAGES_PAGE),
    };
    // One snapshot, so the files listed are those of the messages read.
    let mut tx = snapshot(&app.pool).await?;
    type Row = (
        i64,
        i64,
        Vec<u8>,
        i64,
        Vec<u8>,
        i64,
        bool,
        Option<Vec<u8>>,
        i64,
        bool,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
        Option<i64>,
        // `headline` and `adds_files`: a row holds no more columns.
        Vec<bool>,
        Option<Vec<u8>>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        // A sender kept only a while goes to no other server: such a row is
        // sent as one with none (delivery::sealed_send_id).
        "SELECT id, channel, CASE WHEN sender_until IS NULL THEN sender_device ELSE '' END, epoch,
                CASE WHEN deleted_hash IS NULL THEN envelope ELSE '' END, server_time, control,
                CASE WHEN sender_until IS NULL THEN send_id
                     ELSE substring(sha256('moose.v1 sealed-send-id'::bytea || send_id || coalesce(delete_tag, '')) FOR 16) END,
                thread, pins, delete_tag, deletes, deleted_hash, expires_at,
                ARRAY[headline, adds_files], release
         FROM messages WHERE space = $1 AND id > $2 ORDER BY id LIMIT $3",
    )
    .bind(space)
    .bind(i(after))
    .bind(i64::from(limit))
    .fetch_all(&mut *tx)
    .await?;
    let mut messages = Vec::new();
    let mut bytes = 0;
    for (
        id,
        channel,
        sender_device,
        epoch,
        envelope,
        server_time,
        control,
        send_id,
        thread,
        pins,
        delete_tag,
        deletes,
        deleted_hash,
        expires_at,
        marks,
        release,
    ) in rows
    {
        if !messages.is_empty() && bytes + envelope.len() > PAGE_BYTES {
            break;
        }
        bytes += envelope.len();
        messages.push(pb::PeerMessage {
            id: u(id),
            channel: u(channel),
            sender_device,
            epoch: u(epoch),
            envelope,
            server_time: u(server_time),
            control,
            send_id: send_id.unwrap_or_default(),
            thread: u(thread),
            pins,
            delete_tag: delete_tag.unwrap_or_default(),
            deletes: deletes
                .and_then(|d| <pb::Deletions as moose_proto::Message>::decode(d.as_slice()).ok())
                .map(|d| d.deletions)
                .unwrap_or_default(),
            deleted_hash: deleted_hash.unwrap_or_default(),
            disappears_after: crate::expiry::lifetime(server_time, expires_at),
            headline: marks[0],
            release: release.unwrap_or_default(),
            files: 0,
            adds_files: marks[1],
        });
    }
    // Rows are read in id order, so every message in (after, through] is
    // in the page, whether it ended at the limit, at 8 MiB or at the last.
    let through = messages.last().map_or(after, |m| m.id);
    let ids: Vec<i64> = messages.iter().map(|m| i(m.id)).collect();
    type BlobRow = (Vec<u8>, i64, Vec<u8>, i64, Vec<u8>, i64, i64, i64);
    let blobs: Vec<BlobRow> = sqlx::query_as(
        "SELECT CASE WHEN substr(token_hash, 17) = $3 THEN substr(token_hash, 1, 16) ELSE id END,
           channel, uploader, size, read_hash, message, attached_at, created_at FROM blobs
         WHERE space = $1 AND message = ANY($2) AND complete AND NOT doomed
           AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.space = blobs.space AND m.id = blobs.message
                           AND (m.deleted_hash IS NOT NULL OR m.release IS NOT NULL))
         ORDER BY message, id",
    )
    .bind(space)
    .bind(&ids)
    .bind(crate::media::BROUGHT.as_slice())
    .fetch_all(&mut *tx)
    .await?;
    let counts: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT m.id, count(*) FROM messages m
         JOIN blobs b ON b.space = m.space AND b.message = m.id
         WHERE m.space = $1 AND m.id = ANY($2) AND m.release IS NOT NULL AND m.deleted_hash IS NULL
           AND b.complete AND NOT b.doomed
         GROUP BY m.id",
    )
    .bind(space)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    for (id, files) in counts {
        if let Ok(at) = messages.binary_search_by_key(&u(id), |m| m.id) {
            messages[at].files = u32::try_from(files).unwrap_or(u32::MAX);
        }
    }
    Ok(answer(pb::PeerMessages {
        messages,
        through,
        blobs: blobs
            .into_iter()
            .map(
                |(id, channel, uploader, size, read_hash, message, attached_at, created_at)| {
                    pb::PeerBlob {
                        id,
                        channel: u(channel),
                        uploader,
                        size: u(size),
                        read_hash,
                        message: u(message),
                        attached_at: u(attached_at),
                        created_at: u(created_at),
                        release: Vec::new(),
                        list: false,
                    }
                },
            )
            .collect(),
    }))
}

/// Files in one page of a release's.
pub const RELEASE_PAGE: usize = 500;

#[derive(Deserialize)]
pub struct AfterFile {
    after: Option<String>,
}

/// `GET /v1/peer/spaces/{space}/releases/{message}?after={id as hex}`: the
/// files of a message that publishes a release, by id after `after`, 500 at a
/// time, and where to go on.
pub async fn release_files(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((space, message)): Path<(u64, u64)>,
    Query(q): Query<AfterFile>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let service = noted_space(&app, addr, &headers, &uri, space).await?;
    let space = i(service.space());
    let after = match q.after {
        None => Vec::new(),
        Some(hex) => crate::media::blob_id(&hex)
            .ok_or_else(|| not_named("no such file"))?
            .to_vec(),
    };
    let release: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages
         WHERE space = $1 AND id = $2 AND release IS NOT NULL AND deleted_hash IS NULL)",
    )
    .bind(space)
    .bind(i(message))
    .fetch_one(&app.pool)
    .await?;
    if !release {
        return Err(refused(
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            "That release isn't available.",
            "no such release",
        ));
    }
    type Row = (
        Vec<u8>,
        i64,
        Vec<u8>,
        i64,
        Vec<u8>,
        i64,
        i64,
        Option<Vec<u8>>,
        bool,
    );
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT * FROM (
           SELECT CASE WHEN substr(token_hash, 17) = $3 THEN substr(token_hash, 1, 16) ELSE id END AS listed,
             channel, uploader, size, read_hash, attached_at, created_at, release, is_list FROM blobs
           WHERE space = $1 AND message = $2 AND complete AND NOT doomed) files
         WHERE listed > $4 ORDER BY listed LIMIT $5",
    )
    .bind(space)
    .bind(i(message))
    .bind(crate::media::BROUGHT.as_slice())
    .bind(after)
    .bind(RELEASE_PAGE as i64 + 1)
    .fetch_all(&app.pool)
    .await?;
    let more = rows.len() > RELEASE_PAGE;
    rows.truncate(RELEASE_PAGE);
    let next = match rows.last() {
        Some(last) if more => last.0.clone(),
        _ => Vec::new(),
    };
    let blobs = rows
        .into_iter()
        .map(
            |(id, channel, uploader, size, read_hash, attached_at, created_at, release, list)| {
                pb::PeerBlob {
                    id,
                    channel: u(channel),
                    uploader,
                    size: u(size),
                    read_hash,
                    message,
                    attached_at: u(attached_at),
                    created_at: u(created_at),
                    release: release.unwrap_or_default(),
                    list,
                }
            },
        )
        .collect();
    Ok(answer(pb::PeerReleaseFiles { blobs, next }))
}

/// Ids in one page of `message-ids`.
pub const MESSAGE_IDS_PAGE: i64 = 10_000;

/// `GET /v1/peer/spaces/{space}/message-ids?after={id}`: the ids of the
/// space's messages after `after`, in order, up to 10,000; every id in
/// (after, through] is listed.
pub async fn message_ids(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    Query(after): Query<After>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let service = noted_space(&app, addr, &headers, &uri, space).await?;
    let after = after.after.unwrap_or(0);
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM messages WHERE space = $1 AND id > $2 ORDER BY id LIMIT $3",
    )
    .bind(i(service.space()))
    .bind(i(after))
    .bind(MESSAGE_IDS_PAGE)
    .fetch_all(&app.pool)
    .await?;
    let ids: Vec<u64> = ids.into_iter().map(u).collect();
    Ok(answer(pb::PeerMessageIds {
        through: ids.last().copied().unwrap_or(after),
        ids,
    }))
}

/// `GET /v1/peer/spaces/{space}/blobs/{id as hex}`: a file one of the
/// space's stored messages carries, its sealed bytes, whole or from the byte
/// a `Range` header names.
pub async fn blob(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((space, id)): Path<(u64, String)>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let (_, service) = peer_and_space(&app, addr, &headers, &uri, space).await?;
    let Some(id) = crate::media::blob_id(&id) else {
        return Err(not_named("no such file"));
    };
    Ok(app.media.serve_copy(service.space(), id, &headers).await)
}

/// Spaces in one question about heads.
pub const HEADS_PAGE: usize = 100;

#[derive(Deserialize)]
pub struct SpacesNamed {
    spaces: String,
}

/// `GET /v1/peer/heads?spaces={id},{id},...`: for each space named (up to
/// 100) whose log names the asker, its last entry's sequence, its highest
/// message id and its groups' epochs, so a replica that follows it pulls
/// only what moved; the others are left out. Each named space notes the
/// asker's contact (`failover::note_contact`).
pub async fn heads(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<SpacesNamed>,
    uri: axum::http::Uri,
) -> Result<Response, Failure> {
    let ip = client_ip(app.config.behind_proxy, addr, &headers);
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let peer = authenticate(&app, ip, "GET", path, &headers, &[]).await?;
    let asked: Vec<u64> = q
        .spaces
        .split(',')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(|_| Failure::bad_request("A list of spaces must be numbers, comma-separated."))?;
    if asked.len() > HEADS_PAGE {
        return Err(Failure::bad_request(
            "Ask about at most 100 spaces at once.",
        ));
    }
    let mut named = Vec::new();
    let mut statuses = std::collections::HashMap::new();
    for space in asked {
        if let Ok(service) = space_naming(&app, space, &peer, None).await {
            let digest = service.statuses.digest(&app.pool, space).await?;
            statuses.insert(i(space), digest);
            named.push(i(space));
        }
    }
    crate::failover::note_contact(&app, &named, &peer).await;
    let rows: Vec<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT s, (SELECT max(sequence) FROM governance_log WHERE space = s),
                (SELECT max(id) FROM messages WHERE space = s)
         FROM unnest($1::bigint[]) s",
    )
    .bind(&named)
    .fetch_all(&app.pool)
    .await?;
    let groups: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT space, channel, epoch FROM groups WHERE space = ANY($1) ORDER BY space, channel",
    )
    .bind(&named)
    .fetch_all(&app.pool)
    .await?;
    Ok(answer(pb::PeerHeads {
        heads: rows
            .into_iter()
            .map(|(space, log, messages)| pb::PeerHead {
                space: u(space),
                log_head: log.map_or(0, u),
                messages_through: messages.map_or(0, u),
                groups: groups
                    .iter()
                    .filter(|g| g.0 == space)
                    .map(|&(_, name, epoch)| pb::PeerGroup {
                        name: u(name),
                        epoch: u(epoch),
                        head_sequence: 0,
                        start_epoch: 0,
                    })
                    .collect(),
                statuses: statuses.remove(&space).unwrap_or_default(),
            })
            .collect(),
    }))
}

/// Why a pull from another server failed.
#[derive(Debug, thiserror::Error)]
pub enum PullError {
    /// It didn't answer: tried again.
    #[error("{0}")]
    Unreachable(String),
    /// Something answered, but nothing Moose says, as a proxy whose server
    /// is down does: tried again as well.
    #[error("{0}")]
    Unreadable(String),
    /// It answered with a refusal.
    #[error("it refused: {code} {message}")]
    Refused {
        code: String,
        message: String,
        /// In how many seconds to ask again, if it named a time.
        retry_after: Option<u64>,
    },
}

/// What a server said to a pull that it didn't grant.
pub(crate) fn refusal(
    status: reqwest::StatusCode,
    body: &[u8],
    retry_after: Option<u64>,
) -> PullError {
    let refusal: Option<crate::account::ErrorBody> = serde_json::from_slice(body).ok();
    match refusal {
        Some(r) => PullError::Refused {
            code: r.code,
            message: r.message,
            retry_after,
        },
        // As a proxy before it answers.
        None if status == reqwest::StatusCode::TOO_MANY_REQUESTS => PullError::Refused {
            code: "RATE_LIMITED".into(),
            message: format!("it answered {status}"),
            retry_after,
        },
        None => PullError::Unreadable(format!("it answered {status}")),
    }
}

/// What another server answers in rows. They are counted before it is
/// decoded: a row that says nothing is two bytes on the way, and up to a
/// hundred times that in memory.
pub trait Page: moose_proto::Message + Default {
    /// The most bytes one is: 8 MiB of what it carries, with framing.
    const BYTES: usize = 24 * 1024 * 1024;
    /// The most rows one has.
    const ROWS: usize;
    /// The most fields all its rows have together, where a row has rows.
    const IN_ROWS: usize = usize::MAX;
}

/// Fields besides its rows that a page may have, also of a later version.
const BESIDE_ROWS: usize = 100;

/// Decodes a page, unless it has more in it than one may.
pub(crate) fn read_page<T: Page>(body: &[u8]) -> Result<T, String> {
    let mut in_rows = 0;
    let rows = fields(body, T::ROWS + BESIDE_ROWS, |row| {
        if T::IN_ROWS < usize::MAX {
            in_rows += fields(row, T::IN_ROWS.saturating_sub(in_rows), |_| {});
        }
    });
    if rows > T::ROWS + BESIDE_ROWS || in_rows > T::IN_ROWS {
        return Err("it has more rows than an answer may".into());
    }
    T::decode(body).map_err(|e| e.to_string())
}

/// How many fields `message` has, counted to one past `most` and up to
/// where it can't be read; `each` is shown those that may hold fields.
fn fields(mut message: &[u8], most: usize, mut each: impl FnMut(&[u8])) -> usize {
    use moose_proto::encoding::{DecodeContext, WireType, decode_key, decode_varint, skip_field};
    let mut seen = 0;
    while seen <= most
        && let Ok((tag, wire)) = decode_key(&mut message)
    {
        seen += 1;
        if wire == WireType::LengthDelimited {
            let held = decode_varint(&mut message).ok();
            let held = held.and_then(|len| message.split_at_checked(usize::try_from(len).ok()?));
            let Some((held, rest)) = held else { break };
            each(held);
            message = rest;
        } else if skip_field(wire, tag, &mut message, DecodeContext::default()).is_err() {
            break;
        }
    }
    seen
}

/// `GET path` at `domain`, signed by this server, decoded as `T`; within
/// `timeout`, and refused past `max_bytes`. It tells this server's door to
/// nobody.
pub async fn pull<T: Page>(
    app: &App,
    domain: &Host,
    path: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<T, PullError> {
    pull_granted(app, domain, path, Give::Nothing, None, timeout, max_bytes).await
}

/// As [`pull`], with what `give` allows of this server's door, and
/// carrying `grant` (a signed `CopyGrant`) when given.
pub async fn pull_granted<T: Page>(
    app: &App,
    domain: &Host,
    path: &str,
    give: Give<'_>,
    grant: Option<&pb::Signed>,
    timeout: Duration,
    max_bytes: usize,
) -> Result<T, PullError> {
    let body = pull_bytes(app, domain, path, give, grant, timeout, max_bytes).await?;
    read_page(&body).map_err(|e| PullError::Unreadable(e.to_string()))
}

/// As [`pull_granted`], the answer's bytes as they came.
pub async fn pull_bytes(
    app: &App,
    domain: &Host,
    path: &str,
    give: Give<'_>,
    grant: Option<&pb::Signed>,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, PullError> {
    let signature = sign(app, domain, "GET", path, &[], now_seconds());
    let grant = grant.map(|g| B64.encode(g.encode_to_vec()));
    let answer = app
        .peers
        .get(
            domain,
            path,
            (&signature, give),
            grant.as_deref(),
            timeout,
            max_bytes,
        )
        .await
        .map_err(PullError::Unreachable)?;
    let status = answer.status;
    if status != reqwest::StatusCode::OK {
        return Err(refusal(status, &answer.body, answer.retry_after));
    }
    Ok(answer.body)
}

/// What one turn of [`pull_to_file`] brought.
pub struct Turned {
    pub brought: u64,
    /// Whether the file is all here.
    pub whole: bool,
}

/// Brings the file at `path` of `domain`, `size` bytes, to `to`, writing it
/// as it comes, for at most `turn`: whoever holds a place while it runs holds
/// it no longer, however slowly the file comes. What is there already is gone
/// on with, and stays where the answer is cut off. A turn that ended with more
/// of the file here than it began with is no failure, and the next goes on
/// from there; a server that sends nothing for `Config::copy_file_idle`, or
/// nothing more in a whole turn, is given up.
#[allow(clippy::too_many_arguments)]
pub async fn pull_to_file(
    app: &App,
    domain: &Host,
    path: &str,
    give: Give<'_>,
    grant: Option<&pb::Signed>,
    to: &FilePath,
    size: u64,
    turn: Duration,
) -> Result<Turned, PullError> {
    let idle = app.config.copy_file_idle;
    let ends = tokio::time::Instant::now() + turn;
    let here = |e: std::io::Error| {
        tracing::warn!(error = %e, "a file being copied couldn't be written");
        PullError::Unreachable("a file couldn't be written here".into())
    };
    let mut at = match tokio::fs::metadata(to).await {
        Ok(file) => file.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(here(e)),
    };
    if at == size {
        return Ok(Turned {
            brought: 0,
            whole: true,
        });
    }
    if at > size {
        at = 0;
    }
    let before = at;
    let signature = sign(app, domain, "GET", path, &[], now_seconds());
    let grant = grant.map(|g| B64.encode(g.encode_to_vec()));
    let mut response = app
        .peers
        .get_from(
            domain,
            path,
            (&signature, give),
            grant.as_deref(),
            at,
            idle.min(turn),
            // Past the turn, which ends it first.
            turn + idle,
        )
        .await
        .map_err(PullError::Unreachable)?;
    let goes_on = |range: &header::HeaderValue| {
        range
            .to_str()
            .is_ok_and(|range| range.starts_with(&format!("bytes {at}-")))
    };
    match response.status() {
        // It sends the file from its start.
        reqwest::StatusCode::OK => at = 0,
        reqwest::StatusCode::PARTIAL_CONTENT
            if response
                .headers()
                .get(header::CONTENT_RANGE)
                .is_some_and(goes_on) => {}
        reqwest::StatusCode::PARTIAL_CONTENT | reqwest::StatusCode::RANGE_NOT_SATISFIABLE => {
            let _ = tokio::fs::remove_file(to).await;
            return Err(PullError::Unreachable(
                "what it sent doesn't go on from what was here".into(),
            ));
        }
        status => {
            let answer = crate::servers::body_within(Ok(response), 0);
            let answer = tokio::time::timeout(idle, answer)
                .await
                .map_err(|_| PullError::Unreachable("it answered too slowly".into()))?
                .map_err(PullError::Unreachable)?;
            return Err(refusal(status, &answer.body, answer.retry_after));
        }
    }
    let wrong_size = || PullError::Unreadable("a file isn't the size listed".into());
    if response.content_length().is_some_and(|n| n != size - at) {
        let _ = tokio::fs::remove_file(to).await;
        return Err(wrong_size());
    }
    let mut options = tokio::fs::OpenOptions::new();
    options.create(true).write(true);
    if at == 0 {
        options.truncate(true);
    } else {
        options.append(true);
    }
    let mut file = options.open(to).await.map_err(here)?;
    // Whether the turn's time ended what was still coming.
    let ended = loop {
        let now = tokio::time::Instant::now();
        if now >= ends && at < size {
            break Ok(true);
        }
        let silent = now + idle;
        let chunk = match tokio::time::timeout_at(silent.min(ends), response.chunk()).await {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => break Ok(false),
            Ok(Err(e)) => break Err(PullError::Unreachable(crate::servers::said(e))),
            Err(_) if ends <= silent => break Ok(true),
            Err(_) => {
                break Err(PullError::Unreachable(format!(
                    "it sent nothing for {idle:?}"
                )));
            }
        };
        at += chunk.len() as u64;
        if at > size {
            drop(file);
            let _ = tokio::fs::remove_file(to).await;
            return Err(wrong_size());
        }
        if let Err(e) = file.write_all(&chunk).await {
            break Err(here(e));
        }
    };
    // What came is there for the next try.
    file.flush().await.map_err(here)?;
    let cut = ended?;
    let brought = at.saturating_sub(before);
    let whole = at == size;
    if !whole && !cut {
        return Err(PullError::Unreachable("it sent only part of a file".into()));
    }
    // One that starts over each time never gets further.
    if !whole && at <= before {
        return Err(PullError::Unreachable(
            "it brought no more of a file in a turn".into(),
        ));
    }
    Ok(Turned { brought, whole })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The most a hub gives at once is taken; the same bytes of rows that
    /// say nothing aren't, nor in a row that has rows.
    #[test]
    fn a_page_has_no_more_rows_than_a_hub_gives_at_once() {
        fn page<T: Page + PartialEq>(full: &T) {
            let body = full.encode_to_vec();
            assert!(body.len() <= T::BYTES);
            assert!(read_page::<T>(&body).is_ok_and(|read| read == *full));
            let empty = [0x0a, 0].repeat(T::BYTES / 2);
            assert!(read_page::<T>(&empty).is_err());
        }
        let deletion = pb::Deletion {
            id: u64::MAX,
            secret: vec![1; 32],
        };
        let message = pb::PeerMessage {
            id: u64::MAX,
            channel: u64::MAX,
            sender_device: vec![1; 32],
            epoch: u64::MAX,
            envelope: vec![1; 8 * 1024],
            server_time: u64::MAX,
            control: true,
            send_id: vec![1; 16],
            thread: u64::MAX,
            pins: true,
            delete_tag: vec![1; 32],
            deletes: vec![deletion; moose_log::deletion::MAX_DELETIONS],
            deleted_hash: vec![1; 32],
            disappears_after: u32::MAX,
            headline: true,
            release: vec![1; 16],
            files: u32::MAX,
            adds_files: true,
        };
        let blob = pb::PeerBlob {
            id: vec![1; 16],
            channel: u64::MAX,
            uploader: vec![1; 32],
            size: u64::MAX,
            read_hash: vec![1; 32],
            message: u64::MAX,
            attached_at: u64::MAX,
            created_at: u64::MAX,
            release: vec![1; 16],
            list: true,
        };
        let messages = MESSAGES_PAGE as usize;
        page(&pb::PeerMessages {
            messages: vec![message; messages],
            through: u64::MAX,
            blobs: vec![blob; messages * crate::media::MAX_ATTACHMENTS],
        });
        // The rows of its rows.
        let deletes = [0xea, 0x03, 0].repeat(<pb::PeerMessages as Page>::IN_ROWS + 1);
        let message = pb::PeerMessage::decode(deletes.as_slice()).unwrap();
        assert_eq!(
            message.deletes.len(),
            <pb::PeerMessages as Page>::IN_ROWS + 1
        );
        let hostile = pb::PeerMessages {
            messages: vec![message],
            ..Default::default()
        };
        assert!(read_page::<pb::PeerMessages>(&hostile.encode_to_vec()).is_err());

        let status = pb::PeerStatus {
            row: Some(pb::StatusRow {
                member: vec![1; 32],
                tag: vec![1; 8],
                sealed: vec![1; moose_log::status::SEALED_BYTES],
            }),
            hidden: true,
        };
        page(&pb::PeerStatuses {
            statuses: vec![status; crate::status::PAGE],
            more: true,
        });
        page(&pb::PeerMessageIds {
            ids: vec![u64::MAX; MESSAGE_IDS_PAGE as usize],
            through: u64::MAX,
        });
        let report = pb::Signed {
            body: vec![1; 200],
            signature: vec![1; 64],
            second: Vec::new(),
        };
        page(&pb::PeerReach {
            out_of_reach: true,
            reports: vec![report; 3000],
        });
        let segment = pb::PeerSegment {
            channel: u64::MAX,
            channel_start: u64::MAX,
            group_name: u64::MAX,
            group_start: u64::MAX,
            ended: true,
            ended_at_head: u64::MAX,
        };
        page(&pb::PeerGroups {
            groups: vec![],
            segments: vec![segment; <pb::PeerGroups as Page>::ROWS],
        });
    }
}
