//! The gateway: one WebSocket per device, carrying protobuf frames.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request, response::Result as Reply};
use tokio::sync::{broadcast, oneshot};

use crate::App;
use crate::community::{CommunityService, Failure, prefix, site};
use crate::error::{ApiError, ServerError};
use crate::hearing::Hearing;
use crate::identity::{self, LoginError, Session};
use crate::limits::{Bucket, Limiter, Place, Places};
use crate::presence::{Connected, InUse};
use crate::random_bytes;
use crate::spaces::Lookup;
use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;
use moose_log::community::{adds_bots, entry_hash, open_entry};
use moose_log::wait;

/// What each connection keeps for reading, for as long as it is open: most
/// frames fit, and a larger one gets room of its own. Unset it is 128 KiB,
/// more than all else a connection holds.
const READ_BUFFER_BYTES: usize = 8 * 1024;
/// A frame's largest size, in both directions: the 16 MiB that WebSocket
/// clients accept by default, which holds a commit with its welcome.
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// How long a socket may take to send its sign-in, after the challenge.
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// What a socket may read before it signs in: an `Auth` frame holds an
/// identity document (at most 8 KiB) and two signatures, well under this.
pub const SIGNING_IN_BYTES: usize = 64 * 1024;
/// Sockets not yet signed in, per client network, per site (an IPv6
/// /56, else the IPv4 address) and in all: each holds at most
/// `SIGNING_IN_BYTES` and a socket's buffers for `AUTH_TIMEOUT`. Clients
/// sign in at once and retry a refusal later. With all `SIGNING_IN` held,
/// the socket waiting longest is closed for a new one (`SigningIn`).
pub const SIGNING_IN_PER_NETWORK: usize = 16;
pub const SIGNING_IN_PER_SITE: usize = 32;
pub const SIGNING_IN: usize = 512;
/// Sign-ins per client network: as many at once as the network may hold
/// signed-in sockets (`SOCKETS_PER_NETWORK`), so every device behind one
/// NAT reconnects together after a restart or a network change, then one
/// a second. Per site (an IPv6 /56, else the IPv4 address) twice that, so
/// a range of many /64s gets no more than a few sites' worth. A sign-in
/// proves a device key, so these bound work, not guessing (passwords have
/// their own limits, `account`).
pub const SIGN_INS_PER_NETWORK: f64 = SOCKETS_PER_NETWORK as f64;
pub const SIGN_INS_PER_NETWORK_PER_SECOND: f64 = 1.0;
pub const SIGN_INS_PER_SITE: f64 = SOCKETS_PER_SITE as f64;
pub const SIGN_INS_PER_SITE_PER_SECOND: f64 = 2.0;
/// Gateway sign-ins per client network and per site, as
/// `SIGN_INS_PER_NETWORK` and `SIGN_INS_PER_SITE` say.
pub struct SignInLimits {
    by_network: Limiter<String>,
    by_site: Limiter<String>,
}

impl Default for SignInLimits {
    fn default() -> Self {
        Self {
            by_network: Limiter::new(SIGN_INS_PER_NETWORK_PER_SECOND, SIGN_INS_PER_NETWORK),
            by_site: Limiter::new(SIGN_INS_PER_SITE_PER_SECOND, SIGN_INS_PER_SITE),
        }
    }
}

impl SignInLimits {
    /// Spends one sign-in from `ip`'s network and its site at `now`, or
    /// from neither. On refusal, how long until the refusing limit allows
    /// one, in whole seconds.
    fn spend(&self, ip: IpAddr, now: Instant) -> Result<(), u64> {
        let site = self.by_site.charge(&site(ip), now)?;
        self.by_network.take(&prefix(ip), now)?;
        site.keep();
        Ok(())
    }
}

/// Signed-in sockets per identity: each of its devices, in a few tabs or
/// apps, with room to spare. Each may send frames of `MAX_FRAME_BYTES`,
/// and its connection buffers a frame until it has all of it.
pub const SOCKETS_PER_IDENTITY: usize = 32;
/// Signed-in sockets per client network (an IPv4 address or IPv6 /64)
/// and per site (`community::site`: an IPv6 /56), held for each socket's
/// life: room for an office, school or carrier NAT of a hundred people
/// with two devices each behind one address. Only members get these, and
/// a frame arriving on each holds at most 4 GiB per network.
pub const SOCKETS_PER_NETWORK: usize = 256;
pub const SOCKETS_PER_SITE: usize = 512;
/// Of those, sockets of identities that are neither a member of this
/// server's community nor an account here ([`SocketHeld::recount`]). Such
/// an identity costs nothing to make, so these get far fewer: a network's
/// hold at most 128 MiB in frames.
pub const NON_MEMBER_SOCKETS_PER_NETWORK: usize = 8;
pub const NON_MEMBER_SOCKETS_PER_SITE: usize = 16;

/// Places for sockets not yet signed in. A network or site that holds
/// its share is refused. Past `SIGNING_IN` in all, the socket that has
/// waited longest is closed to make room, so sockets opened only to hold
/// places (from many sites) shorten one another's wait instead of keeping
/// everyone else out: a client signs in within moments of connecting.
pub struct SigningIn {
    by_network: Arc<Places<String>>,
    by_site: Arc<Places<String>>,
    /// Each waiting socket's sender, by when it was opened; dropping one
    /// tells its socket to close.
    waiting: std::sync::Mutex<(u64, BTreeMap<u64, oneshot::Sender<()>>)>,
}

impl Default for SigningIn {
    fn default() -> Self {
        Self {
            by_network: Places::new(SIGNING_IN_PER_NETWORK, usize::MAX),
            by_site: Places::new(SIGNING_IN_PER_SITE, usize::MAX),
            waiting: std::sync::Mutex::new((0, BTreeMap::new())),
        }
    }
}

impl SigningIn {
    /// A place for a socket from `ip` to sign in, unless its network or
    /// site holds its share. Closes the socket waiting longest if every
    /// place is held.
    fn take(self: &Arc<Self>, ip: IpAddr) -> Option<WaitingPlace> {
        let network = self.by_network.take(prefix(ip))?;
        let site = self.by_site.take(site(ip))?;
        let (closed, evicted) = oneshot::channel();
        let mut waiting = self.waiting.lock().expect("signing-in lock");
        let (next, by_age) = &mut *waiting;
        let id = *next;
        *next += 1;
        // Dropped here: its socket closes as soon as it is next polled.
        let oldest = if by_age.len() >= SIGNING_IN {
            by_age.pop_first()
        } else {
            None
        };
        by_age.insert(id, closed);
        drop(waiting);
        drop(oldest);
        Some(WaitingPlace {
            _network: network,
            _site: site,
            id,
            places: self.clone(),
            evicted,
        })
    }
}

/// A socket's place among those signing in, given back when dropped.
struct WaitingPlace {
    _network: Place<String>,
    _site: Place<String>,
    id: u64,
    places: Arc<SigningIn>,
    /// Ready once the socket must close for a newer one.
    evicted: oneshot::Receiver<()>,
}

impl Drop for WaitingPlace {
    fn drop(&mut self) {
        let mut waiting = self.places.waiting.lock().expect("signing-in lock");
        let closed = waiting.1.remove(&self.id);
        drop(waiting);
        drop(closed);
    }
}

/// Places for signed-in sockets, each held for a socket's life.
pub struct SocketPlaces {
    by_identity: Arc<Places<PublicKey>>,
    by_network: Arc<Places<String>>,
    by_site: Arc<Places<String>>,
    non_members_by_network: Arc<Places<String>>,
    non_members_by_site: Arc<Places<String>>,
}

impl Default for SocketPlaces {
    fn default() -> Self {
        Self {
            by_identity: Places::new(SOCKETS_PER_IDENTITY, usize::MAX),
            by_network: Places::new(SOCKETS_PER_NETWORK, usize::MAX),
            by_site: Places::new(SOCKETS_PER_SITE, usize::MAX),
            non_members_by_network: Places::new(NON_MEMBER_SOCKETS_PER_NETWORK, usize::MAX),
            non_members_by_site: Places::new(NON_MEMBER_SOCKETS_PER_SITE, usize::MAX),
        }
    }
}

/// How long an answer to whether an identity is an account's here stands:
/// the account may change its key or be taken over by another.
const ACCOUNT_STANDS: Duration = Duration::from_secs(60);

/// How often a device may say whether it is in use: at once, and a second
/// after that.
const SET_IDLE_BURST: f64 = 10.0;
const SET_IDLE_PER_SECOND: f64 = 0.1;

/// Whether one connection's identity is that of a member, as last read
/// while the community's state was as it is, and of an account here, as
/// last asked of the database: a document names any home it likes.
#[derive(Default)]
struct AccountHere {
    member: Option<(u64, bool)>,
    account: Option<(bool, Instant)>,
}

impl AccountHere {
    /// Whether `identity` is one that cost something to get: a member of
    /// the server's community, or an account here that an invite, the setup
    /// link or a move made.
    async fn vouches(&mut self, app: &App, identity: &PublicKey) -> Result<bool, sqlx::Error> {
        // Asked before each frame: read again only once the state changed.
        let written = app.community.written();
        let member = match self.member {
            Some((at, member)) if at == written => member,
            _ => {
                let member = app.community.is_member(identity).await;
                self.member = Some((written, member));
                member
            }
        };
        if member {
            return Ok(true);
        }
        if let Some((here, asked)) = self.account
            && asked.elapsed() < ACCOUNT_STANDS
        {
            return Ok(here);
        }
        let here = crate::account::is_here(&app.pool, identity).await?;
        self.account = Some((here, Instant::now()));
        Ok(here)
    }
}

/// The places one signed-in socket holds, given back when dropped.
struct SocketHeld {
    _places: [Place<String>; 2],
    _identity: Place<PublicKey>,
    /// Its places among the non-members, while it is counted as one.
    non_member: Option<[Place<String>; 2]>,
}

impl SocketHeld {
    /// Counts the socket, from `ip`, as a member's or not from now on. One
    /// that becomes a member's gives its place among the others back, so
    /// the next person behind its address gets in; one that stops being
    /// takes a place again, or it would have kept one for nothing.
    fn recount(&mut self, sockets: &SocketPlaces, ip: IpAddr, member: bool) -> Result<(), NoPlace> {
        if member {
            self.non_member = None;
        } else if self.non_member.is_none() {
            self.non_member = Some(sockets.non_member(ip).ok_or(NoPlace::Network)?);
        }
        Ok(())
    }
}

/// Why a socket got no place.
enum NoPlace {
    Identity,
    Network,
}

impl SocketPlaces {
    /// Places for a socket of `identity` from `ip`, a member or not.
    fn take(&self, identity: PublicKey, ip: IpAddr, member: bool) -> Result<SocketHeld, NoPlace> {
        let mut held = SocketHeld {
            _identity: self.by_identity.take(identity).ok_or(NoPlace::Identity)?,
            _places: [
                self.by_network.take(prefix(ip)).ok_or(NoPlace::Network)?,
                self.by_site.take(site(ip)).ok_or(NoPlace::Network)?,
            ],
            non_member: None,
        };
        held.recount(self, ip, member)?;
        Ok(held)
    }

    fn non_member(&self, ip: IpAddr) -> Option<[Place<String>; 2]> {
        Some([
            self.non_members_by_network.take(prefix(ip))?,
            self.non_members_by_site.take(site(ip))?,
        ])
    }
}
/// Spaces one connection may have open.
const MAX_OPEN_SPACES: usize = 1_000;
/// Large replies at once: 16 of up to 16 MiB each.
const LARGE_REPLIES: usize = 16;
/// Large replies kept for welcomes of channels shown now.
const OPEN_REPLIES: usize = 4;
/// Commits a process assembles from parts at once.
const ASSEMBLING: usize = 4;

/// What a process holds at once of large replies and of commits sent in
/// parts (`App::replies`).
pub struct Replies {
    /// Replies that may each approach the 16 MiB frame limit (commits,
    /// welcomes) being built or sent at once, server-wide.
    large_replies: Arc<tokio::sync::Semaphore>,
    /// Kept for welcomes of channels the app shows now (`GetWelcome.open`),
    /// beside `large_replies`.
    open_replies: Arc<tokio::sync::Semaphore>,
    /// Places for assembling a commit sent in parts: each holds up to
    /// `delivery::MAX_COMMIT_BYTES`, so parts never make a process buffer
    /// more than 128 MiB.
    assembling: Arc<tokio::sync::Semaphore>,
    /// The identities assembling a commit now: one each.
    assembling_by: std::sync::Mutex<std::collections::HashSet<PublicKey>>,
    /// Large replies each identity has waiting or in flight.
    large_by_member: std::sync::Mutex<std::collections::HashMap<PublicKey, usize>>,
}

impl Default for Replies {
    fn default() -> Self {
        Self {
            large_replies: Arc::new(tokio::sync::Semaphore::new(LARGE_REPLIES)),
            open_replies: Arc::new(tokio::sync::Semaphore::new(OPEN_REPLIES)),
            assembling: Arc::new(tokio::sync::Semaphore::new(ASSEMBLING)),
            assembling_by: std::sync::Mutex::new(std::collections::HashSet::new()),
            large_by_member: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }
}

impl Replies {
    /// Takes `count` places for large replies, once they are free.
    #[doc(hidden)]
    pub async fn hold_large_replies(&self, count: u32) -> tokio::sync::OwnedSemaphorePermit {
        let places = self.large_replies.clone().acquire_many_owned(count).await;
        places.expect("never closed")
    }

    /// How many places for large replies are free.
    #[doc(hidden)]
    pub fn free_large_replies(&self) -> usize {
        self.large_replies.available_permits()
    }

    /// Whether no member has a large reply waiting or in flight.
    #[doc(hidden)]
    pub fn no_member_awaits_a_large_reply(&self) -> bool {
        let counts = self.large_by_member.lock().expect("large replies lock");
        counts.is_empty()
    }

    /// How many places to assemble a commit in are free.
    #[doc(hidden)]
    pub fn free_assembly_places(&self) -> usize {
        self.assembling.available_permits()
    }
}

/// A place for assembling a commit from parts, held by one identity
/// (one each), given back when dropped.
pub(crate) struct AssemblySlot {
    app: Arc<App>,
    member: PublicKey,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl AssemblySlot {
    pub(crate) fn take(app: &Arc<App>, member: PublicKey) -> Option<Self> {
        let mut by = app.replies.assembling_by.lock().expect("assembling lock");
        if by.contains(&member) {
            return None;
        }
        let permit = app.replies.assembling.clone().try_acquire_owned().ok()?;
        by.insert(member);
        Some(Self {
            app: app.clone(),
            member,
            _permit: permit,
        })
    }
}

impl Drop for AssemblySlot {
    fn drop(&mut self) {
        self.app
            .replies
            .assembling_by
            .lock()
            .expect("assembling lock")
            .remove(&self.member);
    }
}

/// The spaces a connection opened (the community from the start), each
/// counted as connected for its device while the connection lasts.
pub(crate) struct Opened {
    events: Arc<crate::bus::Events>,
    device: PublicKey,
    spaces: std::collections::HashSet<u64>,
}

impl Opened {
    fn new(events: Arc<crate::bus::Events>, device: PublicKey) -> Self {
        Self::only(events, device, 0)
    }

    /// `space` alone open, for `device`: a relay's (relay.rs).
    pub(crate) fn only(events: Arc<crate::bus::Events>, device: PublicKey, space: u64) -> Self {
        let mut opened = Opened {
            events,
            device,
            spaces: std::collections::HashSet::new(),
        };
        opened.open(space);
        opened
    }

    fn open(&mut self, space: u64) {
        if self.spaces.insert(space) {
            self.events.device_opened(space, self.device);
        }
    }

    fn contains(&self, space: &u64) -> bool {
        self.spaces.contains(space)
    }

    fn len(&self) -> usize {
        self.spaces.len()
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        for &space in &self.spaces {
            self.events.device_closed(space, self.device);
        }
    }
}

/// A commit arriving in parts on one connection (`SubmitCommitPart`).
struct Assembly {
    space: u64,
    next: u32,
    bytes: Vec<u8>,
    /// When the whole upload is due, set by its first part and never
    /// moved: past it the assembly lapses and its place goes back, so a
    /// sender that stops or trickles can't hold it.
    due: tokio::time::Instant,
    /// No place was free when it began: every later part, the last
    /// included, is refused the same way.
    slot: Option<AssemblySlot>,
}

enum Part {
    /// Answer this and wait for the next part.
    Answer(WsMessage),
    /// The commit the parts make, to handle as if sent whole.
    Whole(pb::SubmitCommit),
}

/// How long a whole upload in parts of at most `bytes` may take: as for a
/// large reply, the allowance plus that much on the slowest link.
pub(crate) fn upload_bound(app: &App, bytes: usize) -> Duration {
    app.config.large_reply_timeout
        + Duration::from_secs((bytes as u64) / app.config.slowest_link_bytes_per_second.max(1))
}

pub(crate) fn assembling_too_many() -> ApiError {
    ApiError::new(
        ErrorCode::RateLimited,
        "The server is taking in other large changes. The app will try again in a moment.",
    )
}

/// The most an upload in parts may hold: a little over the commit limit,
/// for the encoding around the commit's fields.
const MAX_PARTS_BYTES: usize = crate::delivery::MAX_COMMIT_BYTES + 64 * 1024;

/// Whether `part` is as large as one in its place is, where each but the last
/// holds `each` bytes.
pub(crate) fn sized(part: &pb::SubmitCommitPart, each: usize) -> bool {
    if part.last {
        part.bytes.len() <= each
    } else {
        part.bytes.len() == each
    }
}

/// Takes one part into the connection's assembly.
fn take_part(
    app: &Arc<App>,
    member: PublicKey,
    assembly: &mut Option<Assembly>,
    to: To,
    id: u64,
    part: pb::SubmitCommitPart,
) -> Part {
    if part.index == 0 {
        // A new start gives back any place the last one held first.
        *assembly = None;
        *assembly = Some(Assembly {
            space: to.0,
            next: 0,
            bytes: Vec::new(),
            due: tokio::time::Instant::now() + upload_bound(app, MAX_PARTS_BYTES),
            slot: AssemblySlot::take(app, member),
        });
    }
    // Every part but the last is full size, so an upload can't be
    // stretched out a few bytes at a time.
    let sized = sized(&part, app.config.commit_part_bytes);
    let Some(a) = assembly
        .as_mut()
        .filter(|a| sized && a.space == to.0 && a.next == part.index)
    else {
        *assembly = None;
        return Part::Answer(to.error(id, &ApiError::malformed(), "commit part out of order"));
    };
    a.next += 1;
    if a.slot.is_none() {
        if part.last {
            *assembly = None;
        }
        return Part::Answer(to.error(id, &assembling_too_many(), "assembling too many commits"));
    }
    if a.bytes.len() + part.bytes.len() > MAX_PARTS_BYTES {
        *assembly = None;
        let e = ApiError::new(ErrorCode::TooLarge, "That's too large to send.");
        return Part::Answer(to.error(id, &e, "commit parts too large"));
    }
    a.bytes.extend_from_slice(&part.bytes);
    if !part.last {
        return Part::Answer(to.reply(id, Reply::Ok(pb::Empty {})));
    }
    let bytes = std::mem::take(&mut a.bytes);
    *assembly = None;
    match pb::SubmitCommit::decode(bytes.as_slice()) {
        Ok(commit) => Part::Whole(commit),
        Err(_) => Part::Answer(to.error(id, &ApiError::malformed(), "commit parts undecodable")),
    }
}

pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The client's address: the TCP peer, or the proxy's last
/// `X-Forwarded-For` entry when the server runs behind one.
pub fn client_ip(behind_proxy: bool, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    if behind_proxy {
        let forwarded = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .last()
            .and_then(|v| v.trim().parse().ok());
        if let Some(ip) = forwarded {
            return ip;
        }
    }
    peer.ip()
}

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    // Cut off from Valkey while another process reaches it, this one would
    // hide its clients' events from theirs: they reconnect, through a proxy
    // that checks /healthz, to another process.
    if app.bus.as_ref().is_some_and(|bus| bus.refusing()) {
        return (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "This server process is reconnecting. Try again in a moment.",
        )
            .into_response();
    }
    let way = crate::doors::way(&headers);
    let Some(signing_in) = app.signing_in.take(ip) else {
        return (
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            "Too many connections are signing in. Try again in a moment.",
        )
            .into_response();
    };
    let Some(allowance) = app.allowances.of(&peer) else {
        tracing::error!(
            "gateway connection has no read allowance: serve the router with moose_server::serve"
        );
        return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    // From here, before the socket is handed over, so bytes sent right
    // after the upgrade count too.
    allowance.limit(SIGNING_IN_BYTES);
    let unsigned = Unsigned {
        place: signing_in,
        allowance,
    };
    ws.read_buffer_size(READ_BUFFER_BYTES)
        .max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            if let Err(reason) = run(app, socket, ip, unsigned, way).await {
                tracing::debug!(reason, "gateway connection closed");
            }
        })
}

/// One member's claim on the server's allowance of large replies: counted
/// against the member at once, holding a server-wide permit once acquired.
struct LargeReply {
    app: Arc<App>,
    member: PublicKey,
    _permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl LargeReply {
    /// Counts one more large reply for `member`, unless it has its share.
    fn reserve(app: &Arc<App>, member: PublicKey) -> Option<Self> {
        let mut counts = app
            .replies
            .large_by_member
            .lock()
            .expect("large replies lock");
        let count = counts.entry(member).or_insert(0);
        if *count >= crate::LARGE_REPLIES_PER_MEMBER {
            return None;
        }
        *count += 1;
        Some(Self {
            app: app.clone(),
            member,
            _permit: None,
        })
    }

    /// Waits for a server-wide permit. A welcome for a channel the app
    /// shows now (`open`) may also take one of the few kept for those, so
    /// it isn't queued behind every other device's welcomes.
    async fn acquire(mut self, open: bool) -> Result<Self, &'static str> {
        let large = self.app.replies.large_replies.clone();
        let permit = if open {
            let reserved = self.app.replies.open_replies.clone();
            tokio::select! {
                p = large.acquire_owned() => p,
                p = reserved.acquire_owned() => p,
            }
        } else {
            large.acquire_owned().await
        };
        self._permit = Some(permit.map_err(|_| "server stopping")?);
        Ok(self)
    }
}

impl Drop for LargeReply {
    fn drop(&mut self) {
        let mut counts = self
            .app
            .replies
            .large_by_member
            .lock()
            .expect("large replies lock");
        if let Some(count) = counts.get_mut(&self.member) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.member);
            }
        }
    }
}

/// Sends `event` about `identity` to the members of each space it belongs
/// to: the community and every conversation, on every process. Each
/// process works out the audience from the spaces it has loaded, since it
/// loads a conversation another made only once a client there opens it.
async fn announce_where_member(app: &App, identity: PublicKey, event: pb::event::Event) {
    app.events.send_where_member(identity, &event);
    announce_here_where_member(app, identity, event).await;
}

/// As [`announce_where_member`], to connections to this process only.
pub(crate) async fn announce_here_where_member(
    app: &App,
    identity: PublicKey,
    event: pb::event::Event,
) {
    if app.community.is_member(&identity).await {
        app.community.announce_here(event.clone()).await;
    }
    for space in app.spaces.all().await {
        if space.is_member(&identity).await {
            app.events.room().await;
            space.announce_here(event.clone()).await;
        }
    }
}

fn reply_len(message: &WsMessage) -> usize {
    match message {
        WsMessage::Binary(bytes) => bytes.len(),
        _ => 0,
    }
}

pub(crate) fn frame(space: u64, f: pb::server_frame::Frame) -> WsMessage {
    WsMessage::Binary(
        pb::ServerFrame {
            frame: Some(f),
            space,
        }
        .encode_to_vec()
        .into(),
    )
}

/// Replies to requests in one space.
#[derive(Clone, Copy)]
pub(crate) struct To(pub(crate) u64);

impl To {
    pub(crate) fn reply(self, request_id: u64, result: Reply) -> WsMessage {
        frame(
            self.0,
            pb::server_frame::Frame::Response(pb::Response {
                request_id,
                result: Some(result),
            }),
        )
    }

    pub(crate) fn error(self, request_id: u64, error: &ApiError, cause: &str) -> WsMessage {
        self.reply(request_id, Reply::Error(error.to_proto(cause)))
    }

    /// As [`Self::error`], of what another server answered.
    pub(crate) fn passed_on(self, request_id: u64, error: &ApiError, cause: &str) -> WsMessage {
        self.reply(request_id, Reply::Error(error.passed_on(cause)))
    }

    pub(crate) fn failure(self, request_id: u64, failure: Failure) -> WsMessage {
        match failure {
            Failure::Refused(e) => self.error(request_id, &e, "refused"),
            Failure::Server(e) => self.error(request_id, &ApiError::failed(&e), &e.to_string()),
        }
    }
}

const COMMUNITY: To = To(0);

/// Whether `response` to request `id` says that a copy waits for a place
/// to start in.
fn waits_for_place(id: u64, response: &WsMessage) -> bool {
    let moving = pb::MoveState {
        state: pb::move_state::State::Copying as i32,
        space: 0,
    };
    let kept = pb::ReplicaState {
        state: pb::replica_state::State::Copying as i32,
        space: 0,
    };
    [Reply::MoveState(moving), Reply::ReplicaState(kept)]
        .into_iter()
        .any(|reply| To(0).reply(id, reply) == *response)
}

/// Answers that a copy waits, held back: apps ask again 2 seconds after
/// each, for every conversation, so a person with hundreds would be asking
/// all the time. Each waits `HELD_FOR`, and they go out `HELD_APART`.
#[derive(Default)]
struct HeldAnswers(std::collections::VecDeque<(tokio::time::Instant, WsMessage)>);

const HELD_FOR: Duration = Duration::from_secs(4);
const HELD_APART: Duration = Duration::from_millis(100);
/// As many conversations as an account may have kept.
const MAX_HELD: usize = 500;

impl HeldAnswers {
    /// Holds `answer` back, or returns it if too many are held.
    fn hold(&mut self, answer: WsMessage) -> Option<WsMessage> {
        if self.0.len() >= MAX_HELD {
            return Some(answer);
        }
        let soonest = tokio::time::Instant::now() + HELD_FOR;
        let due = self
            .0
            .back()
            .map_or(soonest, |(last, _)| soonest.max(*last + HELD_APART));
        self.0.push_back((due, answer));
        None
    }

    /// The next answer, once it is due.
    async fn due(&mut self) -> WsMessage {
        let Some((due, _)) = self.0.front() else {
            return std::future::pending().await;
        };
        tokio::time::sleep_until(*due).await;
        self.0.pop_front().expect("just seen").1
    }
}

/// The `Ready` answering `session`'s opening of the conversation
/// `community`, on a connection or through a relay. A failover's split
/// (the side that superseded this copy, or the losing side to carry)
/// holds member keys, names and roles, so only a member is told of it.
pub(crate) async fn opened_ready(
    app: &App,
    community: &CommunityService,
    session: &Session,
    id: Vec<u8>,
) -> pb::Ready {
    let member = community.is_member(&session.identity).await;
    crate::doors::opened(app, community, &session.identity).await;
    let (last_resort_held, key_packages_held) =
        crate::delivery::key_packages_held(&app.pool, community.space(), &session.device).await;
    pb::Ready {
        session: id,
        member,
        takeovers: takeovers(app, community, member).await,
        head: community.head().await,
        needs_founding: !community.is_founded().await,
        shared_groups: app.events.group_mode() == moose_log::encryption::GroupMode::Shared,
        superseded: community.superseded().filter(|_| member),
        lost_branch: community.lost_side_to_carry().filter(|_| member),
        last_resort_held,
        key_packages_held,
        message_timer: true,
        server_time: now_seconds(),
        door: door_for(app, community, member, &session.identity).await,
        statuses: true,
        hidden: crate::status::opened(app, community, &session.identity).await,
        max_file: app.media.max_file(),
        keys_replaced: !member && community.is_replaced(&session.identity).await,
        max_library_file: match community.is_conversation() {
            true => 0,
            false => app.media.max_library_file(),
        },
        max_release_files: match community.is_conversation() {
            true => 0,
            false => app.config.max_release_files,
        },
    }
}

/// The failovers of a conversation, for a member. None that can't be read
/// now: an app then takes its numbers for unknown and reads it anew.
async fn takeovers(app: &App, community: &CommunityService, member: bool) -> Vec<pb::Takeover> {
    let moved = community.inspect(|c| c.hub_moved_at.is_some()).await;
    if !member || moved != Some(true) {
        return Vec::new();
    }
    match crate::takeovers::known(&app.pool, community.space()).await {
        Ok(known) => known,
        Err(e) => {
            tracing::warn!(error = %e, space = community.space(), "a conversation's failovers couldn't be read; its members' apps read it anew");
            Vec::new()
        }
    }
}

/// This server's door, for a member: also where it isn't private, so that
/// apps have it before they need it. None for someone banned from this
/// server's community, in any conversation, and for nobody in one that no
/// one of this server's own is in.
async fn door_for(
    app: &App,
    space: &CommunityService,
    member: bool,
    identity: &PublicKey,
) -> String {
    let Some(door) = app.config.door.as_ref().filter(|_| member) else {
        return String::new();
    };
    match crate::doors::tell_in(app, space, identity).await {
        crate::doors::Tell::Door => door.as_str().to_owned(),
        crate::doors::Tell::Nothing => String::new(),
    }
}

fn bots_off() -> ApiError {
    ApiError::new(
        ErrorCode::NotPermitted,
        "This server doesn't take bots or webhooks. Its owner can turn them on with: sudo moose set MOOSE_BOTS=yes",
    )
}

fn not_open() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "That conversation isn't open on this connection, or no longer exists.",
    )
}

/// It may have been deleted long ago, or have begun after the backup that
/// this server was put back to. Nothing here tells which.
fn not_known() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "This server doesn't know this conversation: it was deleted, or the server was put back to a backup from before it began. What this device has of it stays here. If others go on with it on another server, ask one of them for a new invite.",
    )
}

/// Why a socket is closed to sign in again later. The app says its own
/// network's crowd keeps it out only where a reason says "from your
/// network" (web/src/worker.ts, `OWN_NETWORK`), as the test below holds.
const SIGN_INS_FROM_NETWORK: &str = "Too many sign-ins from your network.";
const OPEN_FROM_NETWORK: &str = "Too many connections are open from your network.";
const SIGNING_IN_EVERYWHERE: &str = "Too many connections are signing in.";

/// Closes a socket whose client should sign in again in `seconds`: code
/// 1013 (try again later), its reason the whole seconds to wait first,
/// then a space and `message`, which clients wait for at least.
fn try_again(seconds: u64, message: &str) -> WsMessage {
    WsMessage::Close(Some(axum::extract::ws::CloseFrame {
        code: axum::extract::ws::close_code::AGAIN,
        reason: format!("{seconds} {message}").into(),
    }))
}

/// A socket not yet signed in: it holds a place among those signing in,
/// and reads no more than a sign-in needs.
struct Unsigned {
    place: WaitingPlace,
    allowance: Arc<crate::metered::Allowance>,
}

/// A connection's way to its client. One that stops reading, as an app its
/// phone put to sleep, is closed, and gives back what is held for it: each
/// frame has an allowance and the time its size takes on the slowest link.
struct ToClient {
    socket: SplitSink<WebSocket, WsMessage>,
    allowance: Duration,
    slowest_link: u64,
}

impl ToClient {
    async fn send(&mut self, message: WsMessage) -> Result<(), &'static str> {
        let size = reply_len(&message) as u64;
        let bound = self.allowance + Duration::from_secs(size / self.slowest_link);
        match tokio::time::timeout(bound, self.socket.send(message)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err("send failed"),
            Err(_) => Err("not taken in time"),
        }
    }
}

async fn run(
    app: Arc<App>,
    socket: WebSocket,
    ip: IpAddr,
    unsigned: Unsigned,
    way: Option<crate::doors::Door>,
) -> Result<(), &'static str> {
    // The frame limit is the socket's, set at upgrade: until it signs in,
    // the connection under it reads only what an `Auth` frame needs (its
    // allowance, also set at upgrade).
    let Unsigned {
        mut place,
        allowance,
    } = unsigned;
    let (tx, mut rx) = socket.split();
    let mut tx = ToClient {
        socket: tx,
        allowance: app.config.large_reply_timeout,
        slowest_link: app.config.slowest_link_bytes_per_second.max(1),
    };
    let nonce: [u8; 32] = random_bytes();
    let challenge = pb::Challenge {
        nonce: nonce.to_vec(),
        server_name: app.config.domain.to_string(),
    };
    tx.send(frame(0, pb::server_frame::Frame::Challenge(challenge)))
        .await?;

    // Authentication.
    let first = tokio::select! {
        first = tokio::time::timeout(AUTH_TIMEOUT, next_frame(&mut rx)) => {
            first.map_err(|_| "no auth in time")??
        }
        _ = &mut place.evicted => {
            let _ = tx.send(try_again(1, SIGNING_IN_EVERYWHERE)).await;
            return Err("closed for a newer socket signing in");
        }
    };
    let request_id = first.request_id;
    let Some(Request::Auth(auth)) = first.request else {
        let e = ApiError::new(ErrorCode::NotAuthenticated, "Sign in first.");
        let _ = tx
            .send(COMMUNITY.error(request_id, &e, "request before auth"))
            .await;
        return Err("request before auth");
    };
    let says_got = auth.says_got;
    let now = Instant::now();
    if let Err(wait) = app.sign_ins.spend(ip, now) {
        let e = ApiError::new(
            ErrorCode::RateLimited,
            format!("Slow down. Try again {}.", wait::after(wait)),
        );
        let _ = tx.send(COMMUNITY.error(request_id, &e, "auth rate")).await;
        let _ = tx.send(try_again(wait, SIGN_INS_FROM_NETWORK)).await;
        return Err("auth rate limited");
    }
    let known = match auth
        .identity_document
        .as_ref()
        .and_then(|d| moose_identity::identity::verify_document(d).ok())
    {
        Some(d) => app.community.member_identity(&d.identity_key).await,
        None => None,
    };
    // Before the device is checked, so a removal stored from then on
    // closes this connection.
    let mut revocations = app.events.revocations();
    let said = auth.hidden();
    let mut session = match identity::login(
        &app.pool,
        &app.events,
        &app.config.domain.to_string(),
        &nonce,
        &auth,
        known,
        || app.newcomers.keeps(ip),
    )
    .await
    {
        Ok(session) => session,
        Err(LoginError::Api(e)) => {
            let _ = tx
                .send(COMMUNITY.error(request_id, &e, "login refused"))
                .await;
            return Err("login refused");
        }
        Err(LoginError::Server(e)) => {
            let _ = tx
                .send(COMMUNITY.error(request_id, &ApiError::failed(&e), &e.to_string()))
                .await;
            return Err("login failed");
        }
    };
    session.way = way;
    let through_door = crate::doors::newest(&app, session.way.as_ref());
    let mut account = AccountHere::default();
    let vouched = match account.vouches(&app, &session.identity).await {
        Ok(vouched) => vouched,
        Err(e) => {
            let _ = tx
                .send(COMMUNITY.error(request_id, &ApiError::internal(), &e.to_string()))
                .await;
            return Err("login failed");
        }
    };
    let mut socket = match app.sockets.take(session.identity, ip, vouched) {
        Ok(held) => held,
        Err(NoPlace::Identity) => {
            let e = ApiError::new(
                ErrorCode::RateLimited,
                "This account has too many connections open. Close some tabs or apps and try again.",
            );
            let _ = tx
                .send(COMMUNITY.error(request_id, &e, "sockets per identity"))
                .await;
            return Err("too many sockets for the identity");
        }
        Err(NoPlace::Network) => {
            let e = ApiError::new(
                ErrorCode::RateLimited,
                "Too many connections are open from your network. Try again in a moment.",
            );
            let _ = tx
                .send(COMMUNITY.error(request_id, &e, "sockets per network"))
                .await;
            return Err("too many sockets for the network");
        }
    };
    drop(place);
    allowance.lift();
    if app.config.network_bans
        && let Err(e) = app.community.seen(&session.identity, ip).await
    {
        tracing::warn!(error = %e, "could not record presence");
    }
    let session_id: [u8; 16] = random_bytes();
    // Subscribed before the head is read, so no entry falls between them; an
    // entry seen both in the head and as an event is harmless.
    let mut events = Hearing::new(app.events.subscribe(), session.identity, session.device);
    let mut resets = app.events.resets();
    let mut returns = app.events.returns();
    let greeted = async {
        let connected = Connected::new(&app, session.identity, said).await;
        let in_use = match crate::account::at_home(&app.pool, &session.identity).await {
            Ok(at_home) => at_home.then(|| InUse::new(&app, session.identity)),
            Err(e) => {
                tracing::warn!(error = %e, "whether a connection's account is at home here couldn't be read; it doesn't count as in use");
                None
            }
        };
        let member = app.community.is_member(&session.identity).await;
        let (last_resort_held, key_packages_held) =
            crate::delivery::key_packages_held(&app.pool, 0, &session.device).await;
        let ready = pb::Ready {
            session: session_id.to_vec(),
            member,
            // It has a number wherever a failover brings it.
            takeovers: Vec::new(),
            head: app.community.head().await,
            needs_founding: !app.community.is_founded().await,
            shared_groups: app.events.group_mode() == moose_log::encryption::GroupMode::Shared,
            // A failover of this server's own community that won against it,
            // told only to members, as for a conversation (`opened_ready`).
            superseded: app.community.superseded().filter(|_| member),
            lost_branch: None,
            last_resort_held,
            key_packages_held,
            message_timer: true,
            server_time: now_seconds(),
            door: door_for(&app, &app.community, member, &session.identity).await,
            statuses: true,
            hidden: crate::status::opened(&app, &app.community, &session.identity).await,
            max_file: app.media.max_file(),
            keys_replaced: !member && app.community.is_replaced(&session.identity).await,
            max_library_file: app.media.max_library_file(),
            max_release_files: app.config.max_release_files,
        };
        if through_door
            && member
            && let Err(e) = crate::doors::let_in(&app, &session.identity).await
        {
            tracing::warn!(error = %e, "that a member's app came through the door couldn't be stored");
        }
        (connected, in_use, ready)
    };
    let (_connected, mut in_use, ready) = events.during(greeted).await;
    tx.send(COMMUNITY.reply(request_id, Reply::Ready(ready)))
        .await?;

    // Requests and events. Any frame from the client, a ping included,
    // keeps the connection open for another idle timeout (120 seconds;
    // browsers, which cannot send pings, send GetHead every 60 seconds).
    let idle_timeout = app.config.idle_timeout;
    let mut limit = Bucket::new(20.0, 60.0);
    let mut idle_limit = Bucket::new(SET_IDLE_PER_SECOND, SET_IDLE_BURST);
    let idle = tokio::time::sleep(idle_timeout);
    tokio::pin!(idle);
    let mut line = crate::missed::Held::new(&app, session.device, says_got);
    // The spaces whose events this connection gets: the community, and
    // each conversation opened since.
    let mut opened = Opened::new(app.events.clone(), session.device);
    let mut assembly: Option<Assembly> = None;
    // Conversations relayed to their hubs (relay.rs), whose frames come
    // back here.
    let (relayed, mut from_relays) = tokio::sync::mpsc::channel(crate::relay::QUEUE);
    let mut relays = crate::relay::Relays::new(app.clone(), session.clone(), relayed);
    let mut held = HeldAnswers::default();
    loop {
        let due = assembly.as_ref().map(|a| a.due);
        let relayed_due = relays.parts_due();
        tokio::select! {
            incoming = next_message(&mut rx) => {
                let incoming = match incoming {
                    // The browser's answer, which it gives for a page asleep.
                    Ok(Said::Pong(answer)) if line.answered(&answer) => continue,
                    Ok(incoming) => incoming,
                    Err(why) => {
                        if why == CLOSED {
                            line.end = crate::missed::End::Closed;
                        }
                        return Err(why);
                    }
                };
                idle.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
                line.heard();
                // Before each frame, a ping too, so nobody keeps a member's
                // place long after leaving or being removed.
                match events.during(account.vouches(&app, &session.identity)).await {
                    Ok(vouched) if socket.recount(&app.sockets, ip, vouched).is_err() => {
                        // First what is on its way, as that it was removed.
                        let told = async {
                            while let Ok(out) = events.next().await {
                                if opened.contains(&out.space) {
                                    let frame = out.frame_for(&session.device).clone();
                                    tx.send(WsMessage::Binary(frame)).await?;
                                }
                            }
                            Ok::<_, &str>(())
                        };
                        let _ = tokio::time::timeout(Duration::from_secs(1), told).await;
                        let _ = tx.send(try_again(5, OPEN_FROM_NETWORK)).await;
                        return Err("too many sockets for the network");
                    }
                    Ok(_) => {}
                    // Counted as before until the database answers again.
                    Err(e) => tracing::warn!(error = %e, "asking whether a connection's account is here failed"),
                }
                let Said::Frame(request) = incoming else { continue };
                let request = *request;
                let to = To(request.space);
                // Every frame counts against the allowance, whatever space
                // it names or whether that space exists.
                if let Err(wait) = limit.take(tokio::time::Instant::now().into_std()) {
                    let e = ApiError::new(ErrorCode::RateLimited, format!("Slow down. Try again {}.", wait::after(wait)));
                    tx.send(to.error(request.request_id, &e, "request rate")).await?;
                    continue;
                }
                // For a conversation's hub, through the replica kept here.
                if let Some(Request::ToHub(t)) = request.request {
                    if let Some(reply) = relays.take(request.space, request.request_id, t).await {
                        tx.send(reply).await?;
                    }
                    continue;
                }
                // Whether the person is at this device: nothing of any
                // community's, and kept nowhere.
                if request.space == 0 && let Some(Request::SetIdle(set)) = request.request {
                    let now = tokio::time::Instant::now().into_std();
                    if let Err(wait) = idle_limit.take(now) {
                        let e = ApiError::new(ErrorCode::RateLimited, format!("Slow down. Try again {}.", wait::after(wait)));
                        tx.send(to.error(request.request_id, &e, "set idle rate")).await?;
                        continue;
                    }
                    tx.send(to.reply(request.request_id, Reply::Ok(pb::Empty {}))).await?;
                    if let Some(in_use) = &mut in_use {
                        in_use.set(!set.idle);
                        // One that just came hears how it is, not only of
                        // changes.
                        let used = crate::bus::is_used(&app, &session.identity).await;
                        let out = crate::presence::use_event(session.identity, used);
                        tx.send(WsMessage::Binary(out.frame.clone())).await?;
                    }
                    continue;
                }
                let opening = matches!(request.request, Some(Request::OpenSpace(_)));
                let space = if request.space == 0 {
                    None
                } else if opening || opened.contains(&request.space) {
                    match events.during(app.spaces.lookup(request.space)).await {
                        Ok(Lookup::Served(space)) => Some(space),
                        // One being moved here is served once its move lands.
                        Ok(Lookup::Landing) => {
                            if let Err(e) = crate::moves::resume(&app, request.space).await {
                                tracing::warn!(error = %e, space = request.space, "resuming a conversation's copy failed");
                            }
                            let e = ApiError::landing();
                            tx.send(to.error(request.request_id, &e, "space landing")).await?;
                            continue;
                        }
                        Ok(Lookup::Missing) => {
                            tx.send(to.error(request.request_id, &not_known(), "no such space")).await?;
                            continue;
                        }
                        Err(e @ crate::error::ServerError::SetAside(_)) => {
                            tx.send(to.error(request.request_id, &ApiError::set_aside(), &e.to_string())).await?;
                            continue;
                        }
                        Err(e) => {
                            tx.send(to.error(request.request_id, &ApiError::failed(&e), &e.to_string())).await?;
                            continue;
                        }
                    }
                } else {
                    tx.send(to.error(request.request_id, &not_open(), "space not opened")).await?;
                    continue;
                };
                let community: &CommunityService = space.as_deref().unwrap_or(&app.community);
                // A community ban shuts its identity out of the community
                // alone: the server's conversations depend on no community.
                // Starting one is the account's, not the community's, and
                // once the community moved away its hub keeps its bans.
                if !opening
                    && !matches!(request.request, Some(Request::CreateSpace(_)))
                    && community.is_banned(&session.identity).await
                    && community.community_moved().await.is_none()
                {
                    tx.send(to.error(request.request_id, &ApiError::banned(), "banned")).await?;
                    continue;
                }
                let request = match request.request {
                    // Only members send commits; anyone else is refused
                    // before holding any of the process's places.
                    Some(Request::SubmitCommitPart(_))
                        if !community.is_member(&session.identity).await =>
                    {
                        assembly = None;
                        let reply = to.error(request.request_id, &ApiError::not_a_member(), "commit part");
                        tx.send(reply).await?;
                        continue;
                    }
                    Some(Request::SubmitCommitPart(part)) => {
                        match take_part(&app, session.identity, &mut assembly, to, request.request_id, part) {
                            Part::Answer(reply) => {
                                tx.send(reply).await?;
                                continue;
                            }
                            Part::Whole(commit) => pb::ClientFrame {
                                request: Some(Request::SubmitCommit(commit)),
                                ..request
                            },
                        }
                    }
                    _ => request,
                };
                if opening {
                    let response = if request.space == 0 {
                        to.error(request.request_id, &ApiError::malformed(), "open space 0")
                    } else if opened.len() >= MAX_OPEN_SPACES {
                        let e = ApiError::new(ErrorCode::Unavailable, "Too many conversations open at once on this connection.");
                        to.error(request.request_id, &e, "open spaces")
                    } else if let Err(e) = not_shut_out_of(&app, community, &session.identity).await {
                        to.error(request.request_id, &e, "account ended")
                    } else {
                        opened.open(request.space);
                        if app.config.network_bans
                            && !community.is_conversation()
                            && let Err(e) = community.seen(&session.identity, ip).await
                        {
                            tracing::warn!(error = %e, "could not record presence");
                        }
                        if through_door
                            && community.is_member(&session.identity).await
                            && let Err(e) = crate::doors::let_in(&app, &session.identity).await
                        {
                            tracing::warn!(error = %e, "that a member's app came through the door couldn't be stored");
                        }
                        let ready =
                            events.during(opened_ready(&app, community, &session, session_id.to_vec()))
                                .await;
                        to.reply(request.request_id, Reply::Ready(ready))
                    };
                    tx.send(response).await?;
                    continue;
                }
                // Replies that can reach the frame limit wait their turn, so
                // the server holds at most a bounded number at once however
                // many readers ask together.
                let large = match request.request {
                    // Only members reach the large-reply path; anyone else
                    // is refused below without holding any of it.
                    Some(Request::GetCommits(_) | Request::GetWelcome(_))
                        if community.is_member(&session.identity).await =>
                    {
                        let open = matches!(&request.request, Some(Request::GetWelcome(w)) if w.open);
                        match LargeReply::reserve(&app, session.identity) {
                            Some(slot) => Some(events.during(slot.acquire(open)).await?),
                            None => {
                                let busy = ApiError::new(
                                    ErrorCode::RateLimited,
                                    "Too many downloads at once. The app will try again in a moment.",
                                );
                                let reply = to.error(request.request_id, &busy, "large replies per member");
                                tx.send(reply).await?;
                                continue;
                            }
                        }
                    }
                    _ => None,
                };
                let asks_for_copy = matches!(
                    request.request,
                    Some(Request::MoveSpace(_) | Request::KeepReplica(_))
                );
                let request_id = request.request_id;
                let joins = request.space == 0 && matches!(request.request, Some(Request::SubmitEntry(_)));
                let response = events.during(respond(&app, community, &session, ip, request)).await;
                // A join this connection made is stored: others behind its
                // address may be waiting for the place.
                if joins && app.community.is_member(&session.identity).await {
                    let _ = socket.recount(&app.sockets, ip, true);
                }
                let response = if asks_for_copy && waits_for_place(request_id, &response) {
                    match held.hold(response) {
                        Some(response) => response,
                        None => continue,
                    }
                } else {
                    response
                };
                tx.send(response).await?;
                drop(large);
            }
            Some(relayed) = from_relays.recv() => {
                let crate::relay::ToDevice { frame, held } = relayed;
                tx.send(frame).await?;
                drop(held);
            }
            event = events.next() => {
                match event {
                    Ok(out) => {
                        if opened.contains(&out.space) {
                            let frame = out.frame_for(&session.device).clone();
                            tx.send(WsMessage::Binary(frame)).await?;
                        }
                    }
                    // A client that fell behind reconnects and catches up from the log.
                    Err(broadcast::error::RecvError::Lagged(_)) => return Err("fell behind"),
                    Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
                }
            }
            // This device was removed from its identity: it signs in no
            // more, so it acts no more on the connection it has open.
            revoked = revocations.recv() => {
                let removed = match revoked {
                    // It reconnects, and hears at sign-in why it may not.
                    Ok(r) if r.shut_out && r.identity == session.identity => {
                        let _ = tx.send(WsMessage::Close(None)).await;
                        return Err("its account here ended");
                    }
                    Ok(revoked) => revoked.names(&session.identity, &session.device),
                    Err(broadcast::error::RecvError::Lagged(_)) => !still_listed(&app, &session).await,
                    Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
                };
                if removed {
                    let close = axum::extract::ws::CloseFrame {
                        code: axum::extract::ws::close_code::POLICY,
                        reason: "This device was removed from your account.".into(),
                    };
                    let _ = tx.send(WsMessage::Close(Some(close))).await;
                    return Err("device removed");
                }
            }
            // A space this device has open dropped its key packages, as its
            // member joined again from another device or after it left: it
            // reconnects and, as a member, publishes new ones.
            returned = returns.recv() => {
                let named = match returned {
                    Ok(r) => r.names(|space| opened.contains(space), &session.identity, &session.device),
                    Err(broadcast::error::RecvError::Lagged(_)) => true,
                    Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
                };
                if named {
                    let _ = tx.send(WsMessage::Close(None)).await;
                    return Err("its key packages here were dropped");
                }
            }
            // Events from other processes were lost: the client reconnects
            // and catches up, as when it falls behind.
            _ = resets.changed() => {
                let _ = tx.send(WsMessage::Close(None)).await;
                return Err("fan-out interrupted");
            }
            response = held.due() => {
                tx.send(response).await?;
            }
            () = async {
                match &in_use {
                    Some(in_use) => in_use.settled().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(in_use) = &mut in_use {
                    in_use.set(true);
                }
            }
            // An upload in parts not finished in time lapses.
            () = async {
                match due {
                    Some(due) => tokio::time::sleep_until(due).await,
                    None => std::future::pending().await,
                }
            } => {
                assembly = None;
            }
            () = async {
                match relayed_due {
                    Some(due) => tokio::time::sleep_until(due).await,
                    None => std::future::pending().await,
                }
            } => {
                relays.parts_lapse();
            }
            // Behind the event it is to follow.
            () = line.due(), if events.is_empty() => {
                tx.send(WsMessage::Ping(line.ask())).await?;
            }
            () = &mut idle => {
                line.end = crate::missed::End::Idle;
                let _ = tx.send(WsMessage::Close(None)).await;
                return Err("idle");
            }
        }
    }
}

/// Refuses to open `space` for `identity` whose account here ended under a
/// key that only this space's log says it had.
async fn not_shut_out_of(
    app: &App,
    space: &CommunityService,
    identity: &PublicKey,
) -> Result<(), ApiError> {
    let known = space.member_identity(identity).await;
    let keys = crate::operator::keys_of(identity, known.as_ref());
    if keys.len() == 1 {
        // As it signed in.
        return Ok(());
    }
    match crate::operator::shut_out(&app.pool, &keys).await {
        Ok(None) => Ok(()),
        Ok(Some(why)) => Err(ApiError::new(ErrorCode::NotPermitted, why.message)),
        Err(e) => {
            tracing::warn!(error = %e, "checking an account before opening a space failed");
            Err(ApiError::internal())
        }
    }
}

/// Whether `session` may stay connected, for a connection that missed
/// removals: its account here isn't suspended or deleted, and the stored
/// document of its identity still lists its device. Unknown (the database
/// failing) counts as removed: the client reconnects and signs in again.
async fn still_listed(app: &App, session: &Session) -> bool {
    let keys = crate::operator::keys_anywhere(app, &session.identity).await;
    let ended = crate::operator::shut_out(&app.pool, &keys).await;
    if !ended.is_ok_and(|why| why.is_none()) {
        return false;
    }
    match identity::stored_document(&app.pool, &session.identity).await {
        Ok(Some(signed)) => match moose_identity::identity::verify_document(&signed) {
            Ok(document) => document.device(&session.device).is_ok(),
            Err(_) => false,
        },
        Ok(None) => true,
        Err(e) => {
            tracing::warn!(error = %e, "checking a device after missed removals failed; closing its connection");
            false
        }
    }
}

async fn respond(
    app: &Arc<App>,
    community: &CommunityService,
    session: &Session,
    ip: IpAddr,
    request: pb::ClientFrame,
) -> WsMessage {
    let id = request.request_id;
    let to = To(request.space);
    handle(app, community, to, session, ip, id, request.request).await
}

/// Answers a request a member's home relayed from one of its devices
/// (relay.rs) as that device's own connection, with `community`'s space
/// open, would: the encoded `ServerFrame`. Commits come whole, and
/// nothing of space 0 or of opening spaces is relayed.
pub(crate) async fn answer_relayed(
    app: &Arc<App>,
    community: &CommunityService,
    session: &Session,
    (home, ip): (&Host, IpAddr),
    frame: pb::ClientFrame,
) -> axum::body::Bytes {
    let to = To(frame.space);
    let id = frame.request_id;
    let relayed = matches!(
        frame.request,
        Some(
            Request::GetHead(_)
                | Request::GetEntries(_)
                | Request::SubmitEntry(_)
                | Request::Attest(_)
                | Request::PublishIdentity(_)
                | Request::PublishKeyPackages(_)
                | Request::ClaimKeyPackage(_)
                | Request::ClaimKeyPackages(_)
                | Request::SendCallKeys(_)
                | Request::SubmitCommit(_)
                | Request::GetCommits(_)
                | Request::SendMessage(_)
                | Request::GetHistory(_)
                | Request::ClaimKeyringRequest(_)
                | Request::GetWelcome(_)
                | Request::GetAttestations(_)
                | Request::GetPresence(_)
                | Request::SetStatus(_)
                | Request::GetStatuses(_)
                | Request::JoinVoice(_)
                | Request::GetVoice(_)
                | Request::CreateUpload(_)
                | Request::RemoveUpload(_)
                | Request::OpenSet(_)
                | Request::GetSets(_)
                | Request::DropSet(_)
                | Request::ClaimCommit(_)
                | Request::GetSegments(_)
                | Request::GetGroups(_)
                | Request::CallPresence(_)
                | Request::SetWake(_)
        )
    );
    let reply = if !relayed {
        to.error(id, &ApiError::malformed(), "not a request a home relays")
    } else {
        // Held to the same allowance of large replies as on a connection.
        let large = match frame.request {
            Some(Request::GetCommits(_) | Request::GetWelcome(_))
                if community.is_member(&session.identity).await =>
            {
                let open = matches!(&frame.request, Some(Request::GetWelcome(w)) if w.open);
                let waits = app.relay.place_to_wait(crate::community::site(ip));
                match LargeReply::reserve(app, session.identity) {
                    Some(slot) if waits.is_some() => slot.acquire(open).await.ok(),
                    _ => None,
                }
                .ok_or(())
                .map(Some)
            }
            _ => Ok(None),
        };
        let joins = matches!(frame.request, Some(Request::JoinVoice(_)));
        let join = joins.then(|| app.relay.place_to_join(home.clone()));
        match large {
            _ if matches!(join, Some(None)) => {
                let busy = ApiError::new(
                    ErrorCode::RateLimited,
                    "Too many people are joining calls at once. Try again in a moment.",
                );
                to.error(id, &busy, "relayed joins per home")
            }
            Ok(large) => {
                let reply = handle(app, community, to, session, ip, id, frame.request).await;
                drop(large);
                reply
            }
            Err(()) => {
                let busy = ApiError::new(
                    ErrorCode::RateLimited,
                    "Too many downloads at once. The app will try again in a moment.",
                );
                to.error(id, &busy, "large replies per member")
            }
        }
    };
    reply.into_data()
}

/// What a client sent.
enum Said {
    Frame(Box<pb::ClientFrame>),
    /// Which axum answers itself.
    Ping,
    Pong(axum::body::Bytes),
}

/// Why a connection ended that its client closed.
const CLOSED: &str = "closed by the client";

/// The next client message.
async fn next_message(
    rx: &mut futures_util::stream::SplitStream<WebSocket>,
) -> Result<Said, &'static str> {
    match rx.next().await {
        None => Err("closed"),
        Some(Err(_)) => Err("read failed"),
        Some(Ok(WsMessage::Binary(bytes))) => pb::ClientFrame::decode(bytes.as_ref())
            .map(|frame| Said::Frame(Box::new(frame)))
            .map_err(|_| "undecodable frame"),
        Some(Ok(WsMessage::Close(_))) => Err(CLOSED),
        Some(Ok(WsMessage::Ping(_))) => Ok(Said::Ping),
        Some(Ok(WsMessage::Pong(answer))) => Ok(Said::Pong(answer)),
        Some(Ok(WsMessage::Text(_))) => Err("text frame"),
    }
}

/// The next client frame, skipping pings and pongs.
async fn next_frame(
    rx: &mut futures_util::stream::SplitStream<WebSocket>,
) -> Result<pb::ClientFrame, &'static str> {
    loop {
        if let Said::Frame(frame) = next_message(rx).await? {
            return Ok(*frame);
        }
    }
}

/// Answers one request about `community`'s space (the community, or a
/// conversation the connection opened).
async fn handle(
    app: &Arc<App>,
    community: &CommunityService,
    to: To,
    session: &Session,
    ip: IpAddr,
    id: u64,
    request: Option<Request>,
) -> WsMessage {
    let Some(request) = request else {
        return to.error(id, &ApiError::malformed(), "empty request");
    };
    // A space that moved to another server is read here, never written:
    // its members follow it to the hub its log names. A failover is the
    // one write a replica takes, once its hub is out of reach. Space 0
    // also carries the requests of a signed-in account, which go on once
    // its community moved, as on a server whose community one isn't in.
    let failover = matches!(&request, Request::SubmitEntry(s)
        if s.entry.as_ref().is_some_and(|e| crate::failover::failover_move(e).is_some()));
    let account = to.0 == 0
        && matches!(
            request,
            Request::MoveSpace(_)
                | Request::KeepReplica(_)
                | Request::CreateSpace(_)
                | Request::PreviewInvite(_)
                | Request::PublishIdentity(_)
                | Request::GetHostState(_)
                | Request::AskHost(_)
        );
    if !failover
        && !account
        && !matches!(
            request,
            Request::GetHead(_)
                | Request::GetEntries(_)
                | Request::GetAttestations(_)
                | Request::GetCommits(_)
                | Request::GetWelcome(_)
                | Request::GetSegments(_)
                | Request::GetGroups(_)
                | Request::GetHistory(_)
                | Request::GetPresence(_)
                | Request::GetStatuses(_)
                | Request::GetVoice(_)
                | Request::LeaveReport(_)
                | Request::GatherReports(_)
        )
        && let Some(refusal) = community.moved_refusal().await
    {
        return to.error(id, &refusal, "moved away");
    }
    match request {
        Request::OpenSpace(_) => to.error(id, &ApiError::malformed(), "open space handled above"),
        Request::SubmitCommitPart(_) => {
            to.error(id, &ApiError::malformed(), "commit part handled above")
        }
        Request::ToHub(_) => to.error(id, &ApiError::malformed(), "to hub handled above"),
        Request::OpenSet(o) => {
            match crate::media::sets::open(app, community, session, &o, now_seconds()).await {
                Ok(opened) => to.reply(id, Reply::SetOpened(opened)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetSets(g) => {
            match crate::media::sets::unfinished(app, community, session, g.channel).await {
                Ok(sets) => to.reply(id, Reply::Sets(sets)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::DropSet(d) => {
            match crate::media::sets::drop_set(app, community, session, &d.set).await {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SetStatus(s) => {
            let shown = s.hidden == Some(false);
            match crate::status::set(app, community, &session.identity, s).await {
                Ok(kept) => {
                    if shown {
                        crate::presence::said_shown(app, session.identity).await;
                    }
                    to.reply(id, Reply::StatusKept(kept))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetStatuses(g) => {
            match crate::status::page(app, community, &session.identity, g).await {
                Ok(statuses) => to.reply(id, Reply::Statuses(statuses)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SetIdle(_) => to.error(
            id,
            &ApiError::malformed(),
            "set idle outside a connection's space 0",
        ),
        Request::GetHostState(_) => {
            if to.0 != 0 {
                return to.error(id, &ApiError::malformed(), "host state outside space 0");
            }
            if community.is_owner(&session.identity).await {
                return to.reply(
                    id,
                    Reply::HostState(Box::new(crate::host::state(app).await)),
                );
            }
            if community.administers(&session.identity).await {
                let needs = crate::trouble::needs_owner(app).await;
                return to.reply(id, Reply::HostState(Box::new(needs)));
            }
            let e = ApiError::new(
                ErrorCode::NotPermitted,
                "Only the owner of this server's community is told how its machine is doing.",
            );
            to.error(id, &e, "host state asked by another")
        }
        Request::AskHost(a) => {
            if to.0 != 0 {
                return to.error(id, &ApiError::malformed(), "ask host outside space 0");
            }
            if !community.is_owner(&session.identity).await {
                let e = ApiError::new(
                    ErrorCode::NotPermitted,
                    "Only the owner of this server's community can ask that of its machine.",
                );
                return to.error(id, &e, "host asked by another");
            }
            match crate::asks::ask(app, a.wish).await {
                Ok(()) => to.reply(
                    id,
                    Reply::HostState(Box::new(crate::host::state(app).await)),
                ),
                Err(f) => to.failure(id, f),
            }
        }
        Request::MoveSpace(m) => {
            if to.0 != 0 {
                return to.error(id, &ApiError::malformed(), "move space outside space 0");
            }
            match crate::moves::ask(app, session, &m).await {
                Ok(state) => to.reply(id, Reply::MoveState(state)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::LeaveReport(l) => {
            let Some(report) = l.report else {
                return to.error(id, &ApiError::malformed(), "no report");
            };
            match crate::failover::leave_report(app, community, &session.identity, &report).await {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GatherReports(_) => {
            match crate::failover::gather(app, community, &session.identity).await {
                Ok(reports) => {
                    to.reply(id, Reply::GatheredReports(pb::GatheredReports { reports }))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Request::KeepReplica(k) => {
            if to.0 != 0 {
                return to.error(id, &ApiError::malformed(), "keep replica outside space 0");
            }
            match crate::replicas::ask(app, session, &k).await {
                Ok(state) => to.reply(id, Reply::ReplicaState(state)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::CreateSpace(c) => {
            if to.0 != 0 {
                return to.error(id, &ApiError::malformed(), "create space outside space 0");
            }
            let Ok(kind) = pb::SpaceKind::try_from(c.kind) else {
                return to.error(id, &ApiError::malformed(), "unknown space kind");
            };
            match app.spaces.create(&session.identity, kind).await {
                Ok(space) => to.reply(id, Reply::SpaceCreated(pb::SpaceCreated { space })),
                Err(f) => to.failure(id, f),
            }
        }
        Request::Auth(_) => to.error(
            id,
            &ApiError::new(
                ErrorCode::Malformed,
                "This connection is already signed in.",
            ),
            "second auth",
        ),
        Request::GetHead(g) => match community.head_for_invite(&g.invite_code_hash).await {
            Some(head) => to.reply(id, Reply::Head(head)),
            None => to.reply(id, Reply::Head(pb::Head::default())),
        },
        Request::PreviewInvite(p) => {
            let now = now_seconds();
            let preview = if to.0 == 0 {
                crate::account::preview_admitting(app, &p.code_hash, now).await
            } else {
                Ok(community.preview_invite(&p.code_hash, now).await)
            };
            match preview {
                Ok(Ok(preview)) => to.reply(id, Reply::InvitePreview(preview)),
                Ok(Err(e)) => to.error(id, &e, "preview"),
                Err(e) => to.error(id, &ApiError::failed(&e), &e.to_string()),
            }
        }
        Request::GetEntries(g) => match community
            .entries(&session.identity, &session.device, &g)
            .await
        {
            Ok(entries) => to.reply(id, Reply::Entries(entries)),
            Err(f) => to.failure(id, f),
        },
        Request::SubmitEntry(s) => {
            let Some(entry) = s.entry else {
                return to.error(id, &ApiError::malformed(), "no entry");
            };
            // A change given back that this server's own rules refuse waits
            // (CommunityService::put_off).
            let given_back = s.relay.is_some();
            let refuse = async |f: Failure| match f {
                Failure::Refused(why) if given_back => {
                    let waits = community.put_off(&entry, now_seconds()).await;
                    to.error(id, &waits, &why.message)
                }
                f => to.failure(id, f),
            };
            if given_back && community.refused_lately(&entry_hash(&entry), now_seconds()) {
                let waits = community.put_off(&entry, now_seconds()).await;
                return to.error(id, &waits, "refused lately");
            }
            // Nobody passes on what someone signed since their account here
            // was suspended or deleted. What they signed before goes back.
            if given_back && let Ok((change, signer)) = open_entry(&entry) {
                let keys = crate::operator::keys_anywhere(app, &signer).await;
                match crate::operator::shut_out_since(&app.pool, &keys).await {
                    Ok(Some((why, since))) if change.created_at >= since => {
                        return refuse(why.into()).await;
                    }
                    Ok(_) => {}
                    Err(e) => return to.failure(id, ServerError::from(e).into()),
                }
            }
            if community.space() != 0 && crate::failover::failover_move(&entry).is_some() {
                // Taken at a replica of a conversation whose hub is out
                // of reach, not at its hub.
                return match crate::failover::take(app, community, &session.identity, &entry).await
                {
                    Ok(accepted) => to.reply(id, Reply::EntryAccepted(accepted)),
                    Err(f) => refuse(f).await,
                };
            }
            if !app.config.bots && open_entry(&entry).is_ok_and(|(e, _)| adds_bots(&e)) {
                return refuse(bots_off().into()).await;
            }
            if let Err(f) = crate::moves::check_ready(app, community, &entry).await {
                return refuse(f).await;
            }
            let was_member = community.is_member(&session.identity).await;
            let result = community
                .submit(
                    &session.identity,
                    &session.device,
                    &entry,
                    &s.claim_token,
                    s.relay.as_ref(),
                    s.key_packages.as_ref(),
                    app.config.network_bans.then_some(ip),
                    now_seconds(),
                )
                .await;
            match result {
                Ok(accepted) => {
                    // Presence goes only to a space's members, so one who
                    // joins on this connection is shown online from now.
                    if !was_member && community.is_member(&session.identity).await {
                        crate::presence::joined(app, community, session.identity).await;
                    }
                    // The entry may take away someone's right to a call.
                    app.calls.recheck(community.space(), None);
                    to.reply(id, Reply::EntryAccepted(accepted))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Request::PublishKeyPackages(p) => {
            match app
                .delivery
                .publish_key_packages(community, session, &p.packages, &p.last_resort)
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::ClaimKeyPackage(c) => {
            let Ok(device) = PublicKey::from_bytes(&c.device_key) else {
                return to.error(id, &ApiError::malformed(), "bad device key");
            };
            match app
                .delivery
                .claim_key_package(community, session, &device)
                .await
            {
                Ok(package) => to.reply(id, Reply::KeyPackage(package)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::ClaimKeyPackages(c) => {
            match app
                .delivery
                .claim_key_packages(community, session, &c.device_keys)
                .await
            {
                Ok(packages) => to.reply(id, Reply::KeyPackages(packages)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SendCallKeys(sent) => {
            match app
                .delivery
                .pass_call_keys(community, session, &sent, now_seconds())
                .await
            {
                Ok(sent) => to.reply(id, Reply::CallKeysSent(sent)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SubmitCommit(c) => {
            match app
                .delivery
                .submit_commit(community, session, &c, now_seconds())
                .await
            {
                Ok(accepted) => to.reply(id, Reply::CommitAccepted(accepted)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetCommits(g) => match app.delivery.commits(community, session, &g).await {
            Ok(commits) => to.reply(id, Reply::Commits(commits)),
            Err(f) => to.failure(id, f),
        },
        Request::GetWebhookPosts(_) => {
            if community.is_conversation() || !app.config.bots {
                return to.reply(id, Reply::WebhookPosts(pb::WebhookPosts::default()));
            }
            match crate::webhooks::claim(app, community, &session.identity, &session.device).await {
                Ok(posts) => to.reply(id, Reply::WebhookPosts(posts)),
                Err(e) => to.error(id, &ApiError::failed(&e), &e.to_string()),
            }
        }
        Request::SendMessage(m) => {
            match app
                .delivery
                .send(
                    community,
                    crate::delivery::Sender::Signed(session),
                    &m,
                    now_seconds(),
                )
                .await
            {
                Ok((accepted, _)) => {
                    crate::push::after_message(
                        app,
                        community,
                        crate::community::Mentioner::Known(&session.identity),
                        &m,
                        now_seconds(),
                    )
                    .await;
                    to.reply(id, Reply::MessageAccepted(accepted))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Request::SetWake(w) => match crate::push::set_wake(app, community, session, &w).await {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::CreateUpload(c) => {
            match app
                .media
                .create(
                    app,
                    community,
                    crate::media::Uploader::Signed(session),
                    app.community.is_member(&session.identity).await,
                    &c,
                    now_seconds(),
                )
                .await
            {
                Ok(ready) => to.reply(id, Reply::UploadReady(ready)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::RemoveUpload(r) => match app
            .media
            .remove(
                &app.media.shares.uploaders.marks(&session.identity).await,
                &r,
            )
            .await
        {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::GetWelcome(w) => match app.delivery.welcome(community, session, &w).await {
            Ok(welcome) => to.reply(id, Reply::Welcome(welcome)),
            Err(f) => to.failure(id, f),
        },
        Request::ClaimCommit(c) => match app
            .delivery
            .claim_commit(community, session, &c, now_seconds())
            .await
        {
            Ok(lease) => to.reply(id, Reply::CommitLease(lease)),
            Err(f) => to.failure(id, f),
        },
        Request::AddAnew(a) => match app.delivery.add_anew(community, session, &a).await {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::GetSegments(g) => match app.delivery.segments(community, session, &g).await {
            Ok(segments) => to.reply(id, Reply::Segments(segments)),
            Err(f) => to.failure(id, f),
        },
        Request::GetGroups(g) => {
            if !community.is_member(&session.identity).await {
                return to.error(id, &ApiError::not_a_member(), "groups by non-member");
            }
            let groups = if g.at == 0 {
                community.groups().await.0
            } else {
                match community.groups_at(g.at).await {
                    Some(groups) => groups,
                    None => return to.error(id, &ApiError::malformed(), "groups past the head"),
                }
            };
            let groups = groups
                .into_iter()
                .map(|(group, channels)| pb::GroupChannels { group, channels })
                .collect();
            to.reply(id, Reply::Groups(pb::Groups { groups }))
        }
        Request::SetReportKey(k) => match app.reports.set_key(session, &k).await {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Request::GetReportKeys(g) => {
            match app
                .reports
                .keys(community, session, &g, now_seconds())
                .await
            {
                Ok(keys) => to.reply(id, Reply::ReportKeys(keys)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetSendTokens(g) => {
            match crate::sealed::issue(app, community, session, &g, now_seconds()).await {
                Ok(tokens) => to.reply(id, Reply::SendTokens(tokens)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::SubmitReport(r) => {
            match app
                .reports
                .submit(community, session, &r, now_seconds())
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetReports(g) => match app
            .reports
            .list(community, session, &g, now_seconds())
            .await
        {
            Ok(reports) => to.reply(id, Reply::Reports(reports)),
            Err(f) => to.failure(id, f),
        },
        Request::CloseReport(c) => {
            match app
                .reports
                .close(community, session, &c, now_seconds())
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetHistory(h) => match app.delivery.history(community, session, &h).await {
            Ok(messages) => to.reply(id, Reply::Messages(messages)),
            Err(f) => to.failure(id, f),
        },
        Request::ClaimKeyringRequest(k) => {
            match app
                .delivery
                .claim_keyring_request(community, session, &k)
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::GetAttestations(_) => {
            if !community.is_member(&session.identity).await {
                return to.error(id, &ApiError::not_a_member(), "attestations by non-member");
            }
            match community.attestations().await {
                Ok(a) => to.reply(id, Reply::Attestations(a)),
                Err(f) => to.failure(id, f),
            }
        }
        Request::JoinVoice(j) => {
            match app
                .calls
                .join(app, community, session, &j, now_seconds())
                .await
            {
                Ok(crate::calls::Admission::Token(token)) => to.reply(id, Reply::VoiceToken(token)),
                Ok(crate::calls::Admission::Ticket(ticket)) => {
                    to.reply(id, Reply::CallTicket(ticket))
                }
                Err(e) => to.error(id, &e, "join voice refused"),
            }
        }
        Request::CallPresence(p) => {
            match app
                .calls
                .presence(
                    app,
                    community,
                    &session.identity,
                    &session.device,
                    p.channel,
                    p.here,
                    now_seconds(),
                )
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(e) => to.error(id, &e, "call presence refused"),
            }
        }
        Request::GetVoice(_) => {
            if !community.is_member(&session.identity).await {
                return to.error(id, &ApiError::not_a_member(), "voice by non-member");
            }
            match app.calls.voice(app, community, &session.device).await {
                Ok(voice) => to.reply(id, Reply::Voice(voice)),
                Err(e) => to.error(id, &ApiError::failed(&e), &e.to_string()),
            }
        }
        Request::GetPresence(_) => {
            if !community.is_member(&session.identity).await {
                return to.error(id, &ApiError::not_a_member(), "presence by non-member");
            }
            let identities = crate::presence::online(app, community)
                .await
                .into_iter()
                .map(|k| k.as_bytes().to_vec())
                .collect();
            to.reply(id, Reply::Online(pb::Online { identities }))
        }
        Request::Attest(a) => {
            let Some(attestation) = a.attestation else {
                return to.error(id, &ApiError::malformed(), "no attestation");
            };
            match community
                .attest(&session.identity, &attestation, now_seconds())
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Request::PublishIdentity(u) => {
            let Some(document) = u.identity_document else {
                return to.error(id, &ApiError::malformed(), "no document");
            };
            // Only a member's document reaches other members.
            let Some(known) = community.member_identity(&session.identity).await else {
                return to.error(id, &ApiError::not_a_member(), "publish by non-member");
            };
            let (owner, identity, newest) = (app.clone(), session.identity, document.clone());
            let late = async move {
                let event = pb::event::Event::IdentityUpdated(newest);
                announce_where_member(&owner, identity, event).await;
            };
            match identity::publish(
                &app.pool,
                &app.events,
                &app.config.domain.to_string(),
                session,
                &document,
                known,
                Box::pin(late),
            )
            .await
            {
                Ok(Some(newest)) => {
                    let event = pb::event::Event::IdentityUpdated(newest);
                    announce_where_member(app, session.identity, event).await;
                    to.reply(id, Reply::Ok(pb::Empty {}))
                }
                Ok(None) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(LoginError::Api(e)) => to.error(id, &e, "document refused"),
                Err(LoginError::Server(e)) => to.error(id, &ApiError::failed(&e), &e.to_string()),
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_network_s_own_crowd_is_said_to_come_from_it() {
        for reason in [SIGN_INS_FROM_NETWORK, OPEN_FROM_NETWORK] {
            assert!(reason.contains("from your network"), "{reason}");
        }
        assert!(!SIGNING_IN_EVERYWHERE.contains("from your network"));
    }

    #[test]
    fn the_client_address_comes_from_the_proxy_only_when_configured() {
        let peer: SocketAddr = "10.0.0.2:5000".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "198.51.100.1, 203.0.113.9".parse().unwrap(),
        );
        assert_eq!(client_ip(false, peer, &headers), peer.ip());
        // The proxy appends the address it saw; earlier entries are the client's own claims.
        assert_eq!(
            client_ip(true, peer, &headers),
            "203.0.113.9".parse::<IpAddr>().unwrap()
        );
        assert_eq!(client_ip(true, peer, &HeaderMap::new()), peer.ip());
    }

    #[test]
    fn sign_ins_from_many_networks_of_one_site_are_limited_by_the_site() {
        let limits = SignInLimits::default();
        let now = Instant::now();
        let per_network = SIGN_INS_PER_NETWORK as usize;
        // Each /64 of 2001:db8:0:100::/56 signs in as often as its own
        // limit allows at once, until the site's limit refuses.
        let mut spent = 0;
        let refused = (0..=0xffu16).find_map(|network| {
            let ip: IpAddr = format!("2001:db8:0:1{network:02x}::1").parse().unwrap();
            for _ in 0..per_network {
                match limits.spend(ip, now) {
                    Ok(()) => spent += 1,
                    Err(wait) => return Some(wait),
                }
            }
            None
        });
        assert_eq!(
            spent, SIGN_INS_PER_SITE as usize,
            "sign-ins before the site's refusal"
        );
        let wait = refused.expect("no sign-in refused by the site");
        assert!(wait >= 1, "a refusal without a wait");
        // Another site is not held back.
        limits
            .spend("2001:db8:0:200::1".parse().unwrap(), now)
            .unwrap();
    }
}
