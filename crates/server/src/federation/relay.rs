//! Relaying a device's conversation traffic through its home, so a device
//! needs one connection, to its home, for every conversation its home
//! keeps a replica of.
//!
//! The device signs each request for the conversation's hub (a
//! `HubRequest`: the hub's domain, the conversation's id there, the
//! request, the time and a nonce) and sends it in a `ToHub` frame on the
//! replica's space here. This server, the device's home, passes it on
//! unchanged (`POST /v1/peer/spaces/{space}/submit`, signed as its own
//! peer request) with the identity document it holds, and gives the device
//! the hub's reply. The first request, an `OpenSpace`, opens a stream
//! instead (`.../listen`): the hub's Ready, then every event of the
//! conversation for that device, passed on as it comes. One request is in
//! flight per relayed conversation, in the order the device sent them, and
//! events that arrive meanwhile wait for its reply, so the device sees the
//! order its own connection to the hub would give.
//!
//! The hub checks each request as if the device had sent it over its own
//! connection, and more: the device's signature for this hub and space
//! (`RELAY_UNSIGNED`), its time within 5 minutes (`CLOCK`), a nonce never
//! taken before (`RELAY_UNSIGNED`), the device listed by its identity's
//! newest document (`DEVICE_REVOKED`), and the log naming the relaying
//! server as that member's home (`PEER_NOT_NAMED`). So a home can withhold
//! or delay what it relays, as any server can, but can't make a request
//! its user didn't, take one twice, or act for another server's user.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::ws::Message as WsMessage;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use moose_crypto::keys::{PublicKey, Purpose};
use moose_identity::address::Host;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request, server_frame::Frame};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

use crate::account::Failure;
use crate::community::CommunityService;
use crate::doors::Give;
use crate::error::ApiError;
use crate::gateway::{self, AssemblySlot, To, client_ip, now_seconds};
use crate::hearing::Hearing;
use crate::identity::{self, Session};
use crate::limits::{Episodes, Limiter, Places};
use crate::presence::Connected;
use crate::spaces::Lookup;
use crate::{App, community, peer};

/// Relayed requests one home's network may send each second, and at once,
/// before their signatures are checked: a home relays for all its users.
pub const NETWORK_PER_SECOND: f64 = 500.0;
pub const NETWORK_BURST: f64 = 1000.0;
/// Relayed requests one device may make each second, and at once: as on
/// its own connection.
pub const DEVICE_PER_SECOND: f64 = 20.0;
pub const DEVICE_BURST: f64 = 60.0;
/// How far a relayed request's time may be from the hub's clock.
pub const SIGNED_WITHIN: u64 = 300;
/// The largest relayed request: a whole commit, as a connection assembles
/// one from parts, with the signatures and document around it.
pub const MAX_RELAYED_BYTES: usize = crate::delivery::MAX_COMMIT_BYTES + 256 * 1024;
/// Bodies past this count apart from others while they are held
/// (`requests::Most::bytes_relayed`): whose they are shows only once all of
/// one is read.
pub(crate) const SMALL_BODY: usize = 1024 * 1024;
/// Relayed requests that may wait for others' large replies at once, from
/// one network (`community::site`) and in all.
pub const WAITING_OF_ONE: usize = 100;
pub const WAITING: usize = 1000;
/// Relayed requests to join a call that may wait for LiveKit at once, from
/// one home and in all.
pub const JOINS_OF_ONE: usize = 20;
pub const JOINS: usize = 200;
/// How long a home is known by the network it relayed a member from.
const HOME_KNOWN: Duration = Duration::from_secs(24 * 3600);
/// Homes known at once, and networks of each: those used last.
const HOMES: usize = 10_000;
const HOME_SITES: usize = 8;
/// How long a relayed body may take to arrive, beyond the time its length
/// needs on the slowest link.
const BODY_WITHIN: Duration = Duration::from_secs(10);
/// How often a stream with nothing to say says it is alive.
pub const KEEPALIVE: Duration = Duration::from_secs(20);
/// A stream silent this long is taken as gone: three keepalives missed.
const STREAM_IDLE: Duration = Duration::from_secs(60);
/// How long a stream's reader may leave a frame unread before the stream
/// ends: past it, the events it misses would be lost anyway.
const STREAM_STALLED: Duration = Duration::from_secs(30);
/// Frames waiting for a stream's reader.
const STREAM_QUEUE: usize = 64;
/// Frames waiting to reach a device's connection from its relays.
pub const QUEUE: usize = 256;
/// Requests waiting in one relay; past it the device is told to slow down.
const JOBS: usize = 64;
/// Conversations one connection may relay at once.
const MAX_RELAYS: usize = 1_000;
/// A request's answer from the hub, or the hub's answer to opening the
/// stream (design 0002: "Relay to hub, 5 s").
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// A stream ends after this long, at the hub and at the home, so none is
/// held forever.
const STREAM_LASTS: Duration = Duration::from_secs(24 * 3600);
/// Streams one relaying server may hold open at this process at once:
/// ten connections' worth of conversations relayed (`MAX_RELAYS` each),
/// one stream per device and conversation. Past it a home's devices
/// are refused and reach this server directly, as with relaying off.
const STREAMS_PER_SERVER: usize = 10 * MAX_RELAYS;
/// The stream's frames held while a request is in flight, at most.
const MAX_HELD_BYTES: usize = 16 * 1024 * 1024;
/// Bytes this home holds at once of what it relays, from a frame's first
/// byte until it is written to the device: for one person (two of the
/// largest frames), from one hub, and in all. More waits its turn, unread,
/// but for what is small.
const HELD_BY_ONE: usize = 2 * gateway::MAX_FRAME_BYTES;
const HELD_FROM_HUB: usize = 8 * gateway::MAX_FRAME_BYTES;
const HELD: usize = 16 * gateway::MAX_FRAME_BYTES;
const SMALL: usize = 16 * 1024;
/// How long a frame begun may take to arrive, beyond the time what came of
/// it needs on the slowest link.
const FRAME_WITHIN: Duration = Duration::from_secs(10);
/// A refusal's largest body.
const REFUSAL_BYTES: usize = 64 * 1024;

/// The bytes this home may still hold of what it relays.
pub struct Room {
    all: Arc<Semaphore>,
    people: Mutex<HashMap<PublicKey, Weak<Semaphore>>>,
    hubs: Mutex<HashMap<Host, Weak<Semaphore>>>,
    waits: Episodes<Host>,
}

/// Bytes held of what is relayed, given back when dropped.
pub struct Held {
    _bytes: [OwnedSemaphorePermit; 3],
}

impl Default for Room {
    fn default() -> Self {
        Self {
            all: Arc::new(Semaphore::new(HELD)),
            people: Mutex::default(),
            hubs: Mutex::default(),
            waits: Episodes::default(),
        }
    }
}

impl Room {
    fn of<K: Eq + std::hash::Hash + Clone>(
        kept: &Mutex<HashMap<K, Weak<Semaphore>>>,
        key: &K,
        bytes: usize,
    ) -> Arc<Semaphore> {
        let mut kept = kept.lock().expect("room lock");
        if let Some(room) = kept.get(key).and_then(Weak::upgrade) {
            return room;
        }
        kept.retain(|_, room| room.strong_count() > 0);
        let room = Arc::new(Semaphore::new(bytes));
        kept.insert(key.clone(), Arc::downgrade(&room));
        room
    }

    /// Who `bytes` from or for `hub` count for, the narrowest first, so
    /// what waits for one person or hub holds none of the rest's.
    fn shares(&self, person: &PublicKey, hub: &Host) -> [Arc<Semaphore>; 3] {
        [
            Self::of(&self.people, person, HELD_BY_ONE),
            Self::of(&self.hubs, hub, HELD_FROM_HUB),
            self.all.clone(),
        ]
    }

    /// Holds `bytes` now, if there is room; what is small always fits.
    fn now(&self, person: &PublicKey, hub: &Host, bytes: usize) -> Option<Option<Held>> {
        if bytes <= SMALL {
            return Some(None);
        }
        let count = u32::try_from(bytes).ok()?;
        let [person, hub, all] = self
            .shares(person, hub)
            .map(|share| share.try_acquire_many_owned(count).ok());
        Some(Some(Held {
            _bytes: [person?, hub?, all?],
        }))
    }

    /// Holds `bytes` (at most a frame's) once there is room.
    async fn hold(&self, person: &PublicKey, hub: &Host, bytes: usize) -> Option<Held> {
        if let Some(held) = self.now(person, hub, bytes) {
            return held;
        }
        if self.waits.first(hub.clone(), Instant::now()) {
            tracing::warn!(
                "relayed conversations fill the memory kept for one person, one server or all; more of them wait"
            );
        }
        let count = u32::try_from(bytes).ok()?;
        let [person, hub, all] = self.shares(person, hub);
        Some(Held {
            _bytes: [
                person.acquire_many_owned(count).await.ok()?,
                hub.acquire_many_owned(count).await.ok()?,
                all.acquire_many_owned(count).await.ok()?,
            ],
        })
    }
}

/// A frame for the device, and what is held of it until it is written.
pub struct ToDevice {
    pub frame: WsMessage,
    pub held: Option<Held>,
}

/// Homes that relayed a request of a member here, and the networks they did
/// so from: what a request says of its sender is taken from there, until
/// its signature is checked.
#[derive(Default)]
pub struct Homes(Mutex<HashMap<Host, Vec<(String, Instant)>>>);

impl Homes {
    /// Whether `home` relayed a member from `site` in the last day.
    pub fn know(&self, home: &Host, site: &str) -> bool {
        let homes = self.0.lock().expect("homes lock");
        let sites = homes.get(home).into_iter().flatten();
        let mut theirs = sites.filter(|(known, _)| known == site);
        theirs.any(|(_, at)| at.elapsed() < HOME_KNOWN)
    }

    fn note(&self, home: &Host, site: String, now: Instant) {
        let mut homes = self.0.lock().expect("homes lock");
        if homes.len() >= HOMES && !homes.contains_key(home) {
            let last = |sites: &[(String, Instant)]| sites.iter().map(|(_, at)| *at).max();
            let oldest = homes.iter().min_by_key(|(_, sites)| last(sites));
            if let Some(oldest) = oldest.map(|(home, _)| home.clone()) {
                homes.remove(&oldest);
            }
        }
        let sites = homes.entry(home.clone()).or_default();
        sites.retain(|(known, _)| *known != site);
        if sites.len() >= HOME_SITES {
            sites.remove(0);
        }
        sites.push((site, now));
    }
}

/// What this server counts and holds of relayed requests, as the hub they
/// are relayed to and as the home that relays them (`App::relay`).
pub struct Relaying {
    /// The homes whose members were relayed here lately, and from where.
    homes: Arc<Homes>,
    /// Relayed requests waiting for others' large replies to be sent, per
    /// network they come from (`community::site`): each holds a place of
    /// those under way (`requests::MOST`) meanwhile.
    waits: Arc<Places<String>>,
    /// Relayed requests to join a call, by the home that relays them: each
    /// waits for LiveKit, which may be down.
    joins: Arc<Places<Host>>,
    /// Requests members' homes relay here, per sending network, before
    /// their signature is checked: a home relays for all its users.
    ip_limits: Limiter<String>,
    /// Relayed requests per device, once verified: as one connection's.
    limits: Limiter<PublicKey>,
    /// The bytes held of what this server relays for its own people.
    room: Room,
    /// Streams of conversations hosted here that members' homes hold open.
    streams: Mutex<Streams>,
}

impl Default for Relaying {
    fn default() -> Self {
        Self {
            homes: Arc::default(),
            waits: Places::new(WAITING_OF_ONE, WAITING),
            joins: Places::new(JOINS_OF_ONE, JOINS),
            ip_limits: Limiter::new(NETWORK_PER_SECOND, NETWORK_BURST),
            limits: Limiter::new(DEVICE_PER_SECOND, DEVICE_BURST),
            room: Room::default(),
            streams: Mutex::new(Streams::default()),
        }
    }
}

impl Relaying {
    /// The homes known by the networks they relayed from, to look one up.
    pub(crate) fn homes(&self) -> Arc<Homes> {
        self.homes.clone()
    }

    /// Counts a request relayed from `network`, before it is checked; on
    /// refusal, in how many seconds it may be sent.
    #[doc(hidden)]
    pub fn may_send_from(&self, network: String, now: Instant) -> Result<(), u64> {
        self.ip_limits.take(&network, now)
    }

    /// Counts a relayed request `device` signed; on refusal, in how many
    /// seconds it may make one.
    #[doc(hidden)]
    pub fn may_ask(&self, device: &PublicKey, now: Instant) -> Result<(), u64> {
        self.limits.take(device, now)
    }

    /// A place to wait for others' large replies in, unless `site` or all
    /// relayed requests hold theirs.
    #[doc(hidden)]
    pub fn place_to_wait(&self, site: String) -> Option<crate::limits::Place<String>> {
        self.waits.take(site)
    }

    /// A place to wait for LiveKit in, unless `home` or all homes hold
    /// theirs.
    #[doc(hidden)]
    pub fn place_to_join(&self, home: Host) -> Option<crate::limits::Place<Host>> {
        self.joins.take(home)
    }

    /// Runs `then` unless `device`'s home holds a stream of `space` open
    /// here; none opens or ends meanwhile.
    pub(crate) fn if_not_streamed(&self, device: PublicKey, space: u64, then: impl FnOnce()) {
        let streams = self.streams.lock().expect("relay streams lock");
        if !streams.has(&(device, space)) {
            then();
        }
    }
}

fn unsigned(cause: &str) -> Failure {
    peer::refused(
        StatusCode::UNAUTHORIZED,
        ErrorCode::RelayUnsigned,
        "This server couldn't verify that your device made this request.",
        cause,
    )
}

/// A request relayed here, checked: the conversation it is for, the
/// member's device that signed it, and the request.
struct Relayed {
    service: Arc<CommunityService>,
    /// The member's home, which relayed it.
    server: Host,
    session: Session,
    frame: pb::ClientFrame,
    ip: IpAddr,
}

/// What a member's device asked this hub through its home, as it signed it.
pub(crate) struct Asked {
    pub device: PublicKey,
    pub frame: pb::ClientFrame,
    time: u64,
    nonce: Vec<u8>,
    /// The identity it says it belongs to, not looked at.
    document: Option<pb::Signed>,
}

/// The request in `body`, if a device signed it for `space` at `here` within
/// `SIGNED_WITHIN` of `now`.
pub(crate) fn asked(body: &[u8], here: &Host, space: u64, now: u64) -> Result<Asked, Failure> {
    let relay = pb::PeerRelay::decode(body)
        .map_err(|_| Failure::bad_request("A relayed request couldn't be read."))?;
    let signed = relay
        .request
        .ok_or_else(|| unsigned("a relayed request with no signed request"))?;
    let request = pb::HubRequest::decode(signed.body.as_slice())
        .map_err(|_| unsigned("a relayed request that isn't a hub request"))?;
    let device = PublicKey::from_bytes(&request.device_key)
        .map_err(|_| unsigned("a relayed request naming no device"))?;
    device
        .verify(Purpose::HubRequest, &signed)
        .map_err(|_| unsigned("a relayed request its device didn't sign"))?;
    let frame = request
        .frame
        .ok_or_else(|| Failure::bad_request("A relayed request carried no request."))?;
    if Host::parse(&request.hub).ok().as_ref() != Some(here)
        || request.space != space
        || frame.space != space
    {
        return Err(unsigned(
            "a relayed request signed for another hub or space",
        ));
    }
    if request.time.abs_diff(now) > SIGNED_WITHIN {
        return Err(Failure::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::Clock,
            "Your device's clock is more than 5 minutes off. Set it right and try again.",
        )
        .because("a relayed request more than 5 minutes from now"));
    }
    if request.nonce.len() != 16 {
        return Err(Failure::bad_request(
            "A relayed request's nonce is 16 bytes.",
        ));
    }
    Ok(Asked {
        device,
        frame,
        time: request.time,
        nonce: request.nonce,
        document: relay.identity_document,
    })
}

/// Reads and checks a relayed request for `space`, cheapest check first.
async fn relayed(
    app: &Arc<App>,
    addr: SocketAddr,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    space: u64,
    body: Body,
) -> Result<Relayed, Failure> {
    let ip = client_ip(app.config.behind_proxy, addr, headers);
    app.relay
        .may_send_from(community::prefix(ip), Instant::now())
        .map_err(Failure::limited)?;
    // The sender is checked as far as it can be without the body, which
    // its signature covers, before any of the body is read: the header's
    // form and time, and that the server it names has a card. That it
    // sent the request is known only once the body is read.
    let header = peer::PeerHeader::read(headers, ip)?;
    header.sender_known(app).await?;
    let length: usize = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Failure::bad_request("A relayed request must give its length."))?;
    if length > MAX_RELAYED_BYTES {
        return Err(Failure::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::TooLarge,
            "That's too large to send.",
        ));
    }
    let within = BODY_WITHIN
        + Duration::from_secs(length as u64 / app.config.slowest_link_bytes_per_second.max(1));
    let body = tokio::time::timeout(within, axum::body::to_bytes(body, length))
        .await
        .map_err(|_| Failure::bad_request("A relayed request's body didn't arrive in time."))?
        .map_err(|_| Failure::bad_request("A relayed request's body didn't match its length."))?;
    let path = uri.path_and_query().map_or(uri.path(), |p| p.as_str());
    let peer = header.verify(app, "POST", path, &body).await?;

    let asked = asked(&body, &app.config.domain, space, now_seconds())?;
    let device = asked.device;
    app.relay
        .may_ask(&device, Instant::now())
        .map_err(Failure::limited)?;
    crate::doors::heard(app, &peer).await;

    // Only for a member at home at the relaying server, of a conversation
    // here: told apart from one that isn't here by no one but this server.
    let service = match space {
        0 => None,
        _ => app.spaces.get(space).await.map_err(Failure::from)?,
    }
    .ok_or_else(|| peer::not_named("no such conversation"))?;
    let presented = asked
        .document
        .ok_or_else(|| Failure::bad_request("A relayed request carried no identity."))?;
    let claimed = moose_identity::identity::verify_document(&presented)
        .map_err(|_| unsigned("a relayed request with an identity that doesn't verify"))?;
    if service.home_of(&claimed.identity_key).await.as_ref() != Some(&peer) {
        return Err(peer::not_named(
            "a relayed request for a member not at home at the relaying server",
        ));
    }
    let known = service.member_identity(&claimed.identity_key).await;
    crate::account::not_shut_out(app, &claimed.identity_key, known.as_ref()).await?;
    let (newest, _) =
        identity::accept_document(&app.pool, &app.events, &presented, known, None).await?;
    if newest.device(&device).is_err() {
        return Err(Failure::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::DeviceRevoked,
            "This device was removed from your account. Sign in again to add it back.",
        ));
    }
    // Each request once: its nonce kept past the last time it could be
    // taken, a second more for the clock's whole seconds.
    let fresh = sqlx::query(
        "INSERT INTO relay_nonces (nonce, until)
         VALUES ($1, to_timestamp($2) + make_interval(secs => $3))
         ON CONFLICT (nonce) DO NOTHING",
    )
    .bind(asked.nonce.as_slice())
    .bind(asked.time as f64)
    .bind((SIGNED_WITHIN + 1) as f64)
    .execute(&app.pool)
    .await?
    .rows_affected()
        == 1;
    if !fresh {
        return Err(unsigned("a relayed request taken before"));
    }
    app.relay
        .homes
        .note(&peer, community::site(ip), Instant::now());
    crate::failover::note_contact(app, &[space as i64], &peer).await;
    Ok(Relayed {
        service,
        server: peer,
        session: Session {
            identity: newest.identity_key,
            device,
            // Its home's request came through that one's.
            way: None,
        },
        frame: asked.frame,
        ip,
    })
}

/// `POST /v1/peer/spaces/{space}/submit`: one request a member's device
/// signed for this hub, relayed by its home; its reply as the device's own
/// connection would give it.
pub async fn submit(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    uri: axum::http::Uri,
    body: Body,
) -> Result<Response, Failure> {
    let r = relayed(&app, addr, &headers, &uri, space, body).await?;
    if matches!(r.frame.request, Some(Request::OpenSpace(_))) {
        return Err(Failure::bad_request(
            "A conversation is opened through its stream.",
        ));
    }
    // To its end though the home hangs up (requests.rs): once stored that
    // someone appears offline, everyone here is to hear it.
    let from = (&r.server, r.ip);
    let reply = gateway::answer_relayed(&app, &r.service, &r.session, from, r.frame).await;
    Ok(peer::answer_bytes(reply))
}

/// `POST /v1/peer/spaces/{space}/listen`: a member's device, through its
/// home, opens the conversation: a stream of the frames its own
/// connection would get, its Ready first, each after its length.
pub async fn listen(
    State(app): State<Arc<App>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(space): Path<u64>,
    uri: axum::http::Uri,
    body: Body,
) -> Result<Response, Failure> {
    // Before the device is checked, so a removal stored from then on ends
    // the stream.
    let revocations = app.events.revocations();
    let r = relayed(&app, addr, &headers, &uri, space, body).await?;
    if !matches!(r.frame.request, Some(Request::OpenSpace(_))) {
        return Err(Failure::bad_request(
            "A conversation's stream opens with OpenSpace.",
        ));
    }
    let place = Place::take(&app, r.server, r.session.device, space)?;
    app.missed.back(space, &r.session.device);
    // Subscribed before the head is read, as a connection is, so no
    // event falls between them.
    let mut events = Hearing::new(app.events.subscribe(), r.session.identity, r.session.device);
    let resets = app.events.resets();
    let returns = app.events.returns();
    let connected = events
        .during(Connected::new(
            &app,
            r.session.identity,
            pb::Hidden::NotKnown,
        ))
        .await;
    let opened = gateway::Opened::only(app.events.clone(), r.session.device, space);
    let community = &r.service;
    let ready = events
        .during(gateway::opened_ready(
            &app,
            community,
            &r.session,
            crate::random_bytes::<16>().to_vec(),
        ))
        .await;
    let first = To(space)
        .reply(r.frame.request_id, pb::response::Result::Ready(ready))
        .into_data();
    let (tx, rx) = mpsc::channel::<Bytes>(STREAM_QUEUE);
    let stream = Stream {
        app: app.clone(),
        session: r.session,
        space,
        place,
        _connected: connected,
        _opened: opened,
    };
    tokio::spawn(stream.run(first, events, resets, returns, revocations, tx));
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|bytes| (Ok::<_, std::convert::Infallible>(bytes), rx))
    }));
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/x-protobuf"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response())
}

/// `bytes` after its length, as a stream carries a frame.
fn framed(bytes: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(4 + bytes.len());
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
    out.into()
}

/// The relay streams one process serves: one per device and
/// conversation, a newer ending the older (as a home keeps one relay per
/// conversation and connection), and at most `STREAMS_PER_SERVER` per
/// relaying server.
#[derive(Default)]
pub struct Streams {
    taken: u64,
    open: HashMap<(PublicKey, u64), OpenStream>,
    per_server: HashMap<Host, usize>,
}

/// Refused: the relaying server holds its limit of streams.
#[derive(Debug, PartialEq, Eq)]
struct Full;

impl Streams {
    /// A place for `key`'s stream (a device and conversation), relayed by
    /// `server`, ending any it had: its number, to give back by
    /// [`Streams::release`], and what resolves once a newer stream for
    /// `key` replaces it. Refused while `server` holds `limit` streams,
    /// unless this one replaces one of them.
    fn take(
        &mut self,
        key: (PublicKey, u64),
        server: Host,
        limit: usize,
    ) -> Result<(u64, tokio::sync::oneshot::Receiver<()>), Full> {
        let replacing = self.open.get(&key).is_some_and(|o| o.server == server);
        if !replacing && self.per_server.get(&server).copied().unwrap_or(0) >= limit {
            return Err(Full);
        }
        let (end, replaced) = tokio::sync::oneshot::channel();
        self.taken += 1;
        let place = self.taken;
        let old = self.open.insert(
            key,
            OpenStream {
                place,
                server: server.clone(),
                _end: end,
            },
        );
        if let Some(old) = old {
            self.forget(&old.server);
        }
        *self.per_server.entry(server).or_insert(0) += 1;
        Ok((place, replaced))
    }

    /// Whether `key`'s stream is open.
    pub(crate) fn has(&self, key: &(PublicKey, u64)) -> bool {
        self.open.contains_key(key)
    }

    /// Gives back `key`'s place numbered `place`, unless a newer stream
    /// took it since.
    fn release(&mut self, key: &(PublicKey, u64), place: u64) {
        if self.open.get(key).is_some_and(|o| o.place == place) {
            let old = self.open.remove(key).expect("found above");
            self.forget(&old.server);
        }
    }

    fn forget(&mut self, server: &Host) {
        if let Some(count) = self.per_server.get_mut(server) {
            *count -= 1;
            if *count == 0 {
                self.per_server.remove(server);
            }
        }
    }
}

struct OpenStream {
    place: u64,
    server: Host,
    /// Dropped when a newer stream replaces this one, which ends it.
    _end: tokio::sync::oneshot::Sender<()>,
}

/// A stream's place in `Relaying::streams`, given back when dropped.
struct Place {
    app: Arc<App>,
    key: (PublicKey, u64),
    place: u64,
    /// Resolves once a newer stream for the same device and conversation
    /// replaced this one.
    replaced: tokio::sync::oneshot::Receiver<()>,
}

impl Place {
    /// A place for `device`'s stream of `space`, relayed by `server`,
    /// ending any it had; refused once `server` holds its limit.
    fn take(app: &Arc<App>, server: Host, device: PublicKey, space: u64) -> Result<Self, Failure> {
        let key = (device, space);
        let (place, replaced) = app
            .relay
            .streams
            .lock()
            .expect("relay streams lock")
            .take(key, server, STREAMS_PER_SERVER)
            .map_err(|Full| {
                Failure::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    ErrorCode::RateLimited,
                    "This conversation's server takes no more relayed conversations from your server now. The app reaches it directly.",
                )
                .because("a relaying server holds its limit of streams")
            })?;
        Ok(Self {
            app: app.clone(),
            key,
            place,
            replaced,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.app
            .relay
            .streams
            .lock()
            .expect("relay streams lock")
            .release(&self.key, self.place);
    }
}

/// One device's stream of a conversation, counted as its connection with
/// the conversation open while it lasts.
struct Stream {
    app: Arc<App>,
    session: Session,
    space: u64,
    place: Place,
    _connected: Connected,
    _opened: gateway::Opened,
}

impl Stream {
    /// Sends `first`, then the conversation's events for this device, until
    /// the reader goes, falls behind, a newer stream replaces it, its
    /// member joins again from another device, the device is removed from
    /// its member's identity, its member's account here is suspended or
    /// deleted, `STREAM_LASTS` passes, or the server stops;
    /// the relay ends with it (`RelayEnded`), and its device catches up as after a dropped
    /// connection.
    async fn run(
        mut self,
        first: Bytes,
        mut events: Hearing,
        mut resets: tokio::sync::watch::Receiver<u64>,
        mut returns: tokio::sync::broadcast::Receiver<Arc<crate::bus::Rejoined>>,
        mut revocations: tokio::sync::broadcast::Receiver<Arc<crate::bus::Revoked>>,
        tx: mpsc::Sender<Bytes>,
    ) {
        let send = |bytes: Bytes| {
            let tx = tx.clone();
            async move {
                matches!(
                    tokio::time::timeout(STREAM_STALLED, tx.send(bytes)).await,
                    Ok(Ok(()))
                )
            }
        };
        let ends = tokio::time::sleep(STREAM_LASTS);
        tokio::pin!(ends);
        if !send(framed(&first)).await {
            return;
        }
        let mut stopping = self.app.stopping.subscribe();
        let mut alive =
            tokio::time::interval_at(tokio::time::Instant::now() + KEEPALIVE, KEEPALIVE);
        loop {
            tokio::select! {
                event = events.next() => match event {
                    Ok(out) => {
                        if out.space == self.space
                            && !send(framed(out.frame_for(&self.session.device))).await
                        {
                            return;
                        }
                    }
                    // Fell behind, or the server is stopping.
                    Err(_) => return,
                },
                _ = resets.changed() => return,
                returned = returns.recv() => match returned {
                    Ok(r) if !r.names(
                        |space| *space == self.space,
                        &self.session.identity,
                        &self.session.device,
                    ) => {}
                    _ => return,
                },
                // Missed removals end it too: one still listed opens it again.
                revoked = revocations.recv() => match revoked {
                    Ok(r) if !r.names(&self.session.identity, &self.session.device)
                        && !(r.shut_out && r.identity == self.session.identity) => {}
                    _ => return,
                },
                _ = &mut self.place.replaced => return,
                () = &mut ends => return,
                _ = alive.tick() => {
                    if !send(Bytes::from_static(&[0, 0, 0, 0])).await {
                        return;
                    }
                }
                () = async { drop(stopping.wait_for(|stopping| *stopping).await) } => return,
                () = tx.closed() => return,
            }
        }
    }
}

/// Forgets nonces whose requests could no longer be taken.
pub async fn expire(pool: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM relay_nonces WHERE until < now()")
        .execute(pool)
        .await
        .map(|_| ())
}

// -- At the device's home ------------------------------------------------------

fn not_relaying() -> ApiError {
    ApiError::new(
        ErrorCode::NotPermitted,
        "This server doesn't relay conversations hosted elsewhere. The app reaches them directly.",
    )
}

fn not_kept() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "This server keeps no copy of that conversation to relay it through.",
    )
}

fn not_relayed() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "That conversation isn't relayed on this connection. Open it again.",
    )
}

fn relay_ended(space: u64, reason: &str) -> WsMessage {
    gateway::frame(
        space,
        Frame::RelayEnded(pb::RelayEnded {
            reason: reason.into(),
        }),
    )
}

/// One request for the hub, its body as the hub takes it.
struct Job {
    id: u64,
    body: Vec<u8>,
    /// Its answer may be as large as a frame, or it carries a commit.
    large: bool,
    held: Option<Held>,
}

/// A conversation this connection relays: its requests' queue, and the
/// task that relays them and its stream; ended when dropped.
struct Relay {
    jobs: mpsc::Sender<Job>,
    task: tokio::task::JoinHandle<()>,
    /// The device's identity document as this server held it when the
    /// relay opened, sent with each request.
    document: pb::Signed,
    hub: Host,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A request arriving in parts (`ToHub.part`).
struct Parts {
    space: u64,
    /// The request's id, the same on each of its parts.
    id: u64,
    bytes: Vec<u8>,
    /// When the whole request is due, set by its first part and never moved.
    due: tokio::time::Instant,
    /// Its place among those assembled; without one, as none was free or its
    /// time passed, every further part is refused.
    slot: Option<AssemblySlot>,
}

/// The conversations one device's connection relays to their hubs.
pub struct Relays {
    app: Arc<App>,
    session: Session,
    out: mpsc::Sender<ToDevice>,
    open: HashMap<u64, Relay>,
    parts: Option<Parts>,
}

impl Relays {
    pub fn new(app: Arc<App>, session: Session, out: mpsc::Sender<ToDevice>) -> Self {
        Self {
            app,
            session,
            out,
            open: HashMap::new(),
            parts: None,
        }
    }

    /// Takes a `ToHub` frame on `space`, the replica here it names: the
    /// answer to send now, if any; the hub's answers come through `out`.
    pub async fn take(&mut self, space: u64, id: u64, t: pb::ToHub) -> Option<WsMessage> {
        let to = To(space);
        if !self.app.config.relay || !self.app.config.replicas {
            return Some(to.error(id, &not_relaying(), "relaying is off"));
        }
        let signed = if !t.part.is_empty() {
            match self.part(space, id, &t.part, t.more) {
                Ok(None) => return None,
                Ok(Some(bytes)) => match pb::Signed::decode(bytes.as_slice()) {
                    Ok(signed) => signed,
                    Err(_) => {
                        return Some(to.error(id, &ApiError::malformed(), "parts undecodable"));
                    }
                },
                Err(e) => return Some(to.error(id, &e, "relayed parts refused")),
            }
        } else {
            match t.request {
                Some(signed) => signed,
                None => {
                    // The device reaches the hub another way now.
                    self.open.remove(&space);
                    return None;
                }
            }
        };
        let Ok(request) = pb::HubRequest::decode(signed.body.as_slice()) else {
            return Some(to.error(id, &ApiError::malformed(), "not a hub request"));
        };
        if request.device_key != self.session.device.as_bytes() {
            let e = ApiError::new(
                ErrorCode::NotPermitted,
                "Only this device's own requests are relayed for it.",
            );
            return Some(to.error(id, &e, "another device's request"));
        }
        let kind = request.frame.as_ref().and_then(|f| f.request.as_ref());
        let opening = matches!(kind, Some(Request::OpenSpace(_)));
        let large = matches!(
            kind,
            Some(Request::SubmitCommit(_) | Request::GetCommits(_) | Request::GetWelcome(_))
        );
        if opening {
            return self.open(space, id, request, signed).await;
        }
        let Some(relay) = self.open.get(&space) else {
            return Some(to.error(id, &not_relayed(), "relay not open"));
        };
        let body = pb::PeerRelay {
            request: Some(signed),
            identity_document: Some(relay.document.clone()),
        }
        .encode_to_vec();
        let slow_down = |cause: &str| {
            let e = ApiError::new(ErrorCode::RateLimited, "Slow down. Try again in a moment.");
            Some(to.error(id, &e, cause))
        };
        let room = &self.app.relay.room;
        let Some(held) = room.now(&self.session.identity, &relay.hub, body.len()) else {
            return slow_down("relayed bytes held");
        };
        let job = Job {
            id,
            body,
            large,
            held,
        };
        match relay.jobs.try_send(job) {
            Ok(()) => None,
            Err(mpsc::error::TrySendError::Full(_)) => slow_down("relay queue full"),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                self.open.remove(&space);
                Some(to.error(id, &not_relayed(), "relay ended"))
            }
        }
    }

    /// Adds a part of request `id`, which arrives in parts; the whole once
    /// its last part came. Only for a relay that is open, and every part but
    /// the last full size, so what is taken in is for a hub and comes on.
    fn part(
        &mut self,
        space: u64,
        id: u64,
        part: &[u8],
        more: bool,
    ) -> Result<Option<Vec<u8>>, ApiError> {
        if !self.open.contains_key(&space) {
            self.parts = None;
            return Err(not_relayed());
        }
        if !self
            .parts
            .as_ref()
            .is_some_and(|p| p.space == space && p.id == id)
        {
            // A new one gives back any place the last one held first.
            self.parts = None;
            self.parts = Some(Parts {
                space,
                id,
                bytes: Vec::new(),
                due: tokio::time::Instant::now()
                    + gateway::upload_bound(&self.app, MAX_RELAYED_BYTES),
                slot: AssemblySlot::take(&self.app, self.session.identity),
            });
        }
        let parts = self.parts.as_mut().expect("set above");
        if parts.slot.is_none() {
            if !more {
                self.parts = None;
            }
            return Err(gateway::assembling_too_many());
        }
        let full = self.app.config.commit_part_bytes;
        if part.len() > full || (more && part.len() < full) {
            self.parts = None;
            return Err(ApiError::malformed());
        }
        if parts.bytes.len() + part.len() > MAX_RELAYED_BYTES {
            self.parts = None;
            return Err(ApiError::new(
                ErrorCode::TooLarge,
                "That's too large to send.",
            ));
        }
        parts.bytes.extend_from_slice(part);
        if more {
            return Ok(None);
        }
        Ok(self.parts.take().map(|p| p.bytes))
    }

    /// When the request arriving in parts is due, if one holds a place.
    pub fn parts_due(&self) -> Option<tokio::time::Instant> {
        self.parts
            .as_ref()
            .filter(|p| p.slot.is_some())
            .map(|p| p.due)
    }

    /// Gives back the place of the request arriving in parts, whose time
    /// passed.
    pub fn parts_lapse(&mut self) {
        if let Some(parts) = &mut self.parts {
            parts.slot = None;
            parts.bytes = Vec::new();
        }
    }

    /// Opens the relay of replica `space` to its hub: refused unless this
    /// server keeps it, for one of its own accounts that its log names a
    /// member, and `request` names its hub. The hub's Ready, or its refusal, comes through `out`.
    async fn open(
        &mut self,
        space: u64,
        id: u64,
        request: pb::HubRequest,
        signed: pb::Signed,
    ) -> Option<WsMessage> {
        let to = To(space);
        let kept: Result<Option<(String, i64)>, sqlx::Error> = sqlx::query_as(
            "SELECT moved_from, moved_space FROM spaces
             WHERE id = $1 AND replica AND NOT landed AND copied_at IS NOT NULL
               AND EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = $2)",
        )
        .bind(space as i64)
        .bind(self.session.identity.as_bytes().as_slice())
        .fetch_optional(&self.app.pool)
        .await;
        let hub = match kept {
            Ok(Some((hub, hub_space)))
                if hub == request.hub && hub_space as u64 == request.space =>
            {
                match Host::parse(&hub) {
                    Ok(hub) => hub,
                    Err(_) => return Some(to.error(id, &not_kept(), "replica of a bad domain")),
                }
            }
            Ok(_) => return Some(to.error(id, &not_kept(), "no such replica here")),
            Err(e) => return Some(to.error(id, &ApiError::internal(), &e.to_string())),
        };
        // Only for a member, and refused as one not kept otherwise, so no
        // account learns which conversations others here are in. A copy is
        // said to be complete a moment before this process serves it.
        match self.app.spaces.lookup(space).await {
            // It counts for them from now on: its hub is told the door.
            Ok(Lookup::Served(replica)) if replica.is_member(&self.session.identity).await => {
                crate::doors::opened(&self.app, &replica, &self.session.identity).await;
            }
            Ok(_) => return Some(to.error(id, &not_kept(), "not a member of the replica")),
            Err(e) => return Some(to.error(id, &ApiError::failed(&e), &e.to_string())),
        }
        let document = match identity::stored_document(&self.app.pool, &self.session.identity).await
        {
            Ok(Some(document)) => document,
            Ok(None) => return Some(to.error(id, &ApiError::internal(), "no stored document")),
            Err(e) => return Some(to.error(id, &ApiError::failed(&e), &e.to_string())),
        };
        // A conversation opened again replaces its relay.
        self.open.remove(&space);
        if self.open.len() >= MAX_RELAYS {
            let e = ApiError::new(
                ErrorCode::RateLimited,
                "Too many conversations open at once on this connection.",
            );
            return Some(to.error(id, &e, "relays"));
        }
        let body = pb::PeerRelay {
            request: Some(signed),
            identity_document: Some(document.clone()),
        }
        .encode_to_vec();
        let (jobs, queue) = mpsc::channel(JOBS);
        let link = Link {
            app: self.app.clone(),
            person: self.session.identity,
            space,
            hub: hub.clone(),
            hub_space: request.space,
            out: self.out.clone(),
        };
        let task = tokio::spawn(link.run(id, body, queue));
        self.open.insert(
            space,
            Relay {
                jobs,
                task,
                document,
                hub,
            },
        );
        None
    }
}

/// Why a request to the hub failed.
enum Failed {
    /// It answered with a refusal, passed on to the device.
    Refused(ApiError),
    /// It didn't answer: the outcome is unknown, as on a dropped
    /// connection.
    Unreachable(String),
}

/// One relayed conversation: replica `space` here, `hub_space` at `hub`.
struct Link {
    app: Arc<App>,
    person: PublicKey,
    space: u64,
    hub: Host,
    hub_space: u64,
    out: mpsc::Sender<ToDevice>,
}

impl Link {
    /// Opens the stream with `open` (the device's OpenSpace, request `id`),
    /// then relays the device's requests in order and the stream's frames
    /// between them, until either side ends.
    async fn run(self, id: u64, open: Vec<u8>, mut jobs: mpsc::Receiver<Job>) {
        let to = To(self.space);
        let path = format!("/v1/peer/spaces/{}/listen", self.hub_space);
        let signature = peer::sign(&self.app, &self.hub, "POST", &path, &open, now_seconds());
        let opened = self
            .app
            .peers
            .post_streaming(
                &self.hub,
                &path,
                (&signature, Give::IfTold),
                open,
                ANSWER_TIMEOUT,
                STREAM_LASTS,
            )
            .await;
        let response = match opened {
            Ok(response) if response.status() == reqwest::StatusCode::OK => response,
            Ok(mut response) => {
                let mut body = Vec::new();
                while let Ok(Some(chunk)) = response.chunk().await {
                    if body.len() + chunk.len() > REFUSAL_BYTES {
                        break;
                    }
                    body.extend_from_slice(&chunk);
                }
                let message = match refusal(&body) {
                    Some(e) => to.passed_on(id, &e, "the hub refused the relay"),
                    None => relay_ended(self.space, "The conversation's server didn't answer."),
                };
                self.send(message, None).await;
                return;
            }
            Err(e) => {
                tracing::info!(error = %e, "a conversation's hub couldn't be reached to relay it");
                let ended = "The conversation's server can't be reached.";
                self.send(relay_ended(self.space, ended), None).await;
                return;
            }
        };
        let mut stream = Frames::new(&self, response);
        let ended = loop {
            tokio::select! {
                frame = stream.next() => match frame {
                    Ok(frame) => {
                        let at = Instant::now();
                        if !self.pass(frame).await {
                            return;
                        }
                        stream.paused_since(at);
                    }
                    Err(why) => break why,
                },
                job = jobs.recv() => {
                    // The relay was closed or replaced.
                    let Some(job) = job else { return };
                    // The stream's frames that come while the request is
                    // in flight wait for its answer, as on a connection.
                    let answer = self.request(job.body, job.large);
                    tokio::pin!(answer);
                    let mut held = Vec::new();
                    let mut held_bytes = 0;
                    let answer = loop {
                        tokio::select! {
                            answer = &mut answer => break Ok(answer),
                            frame = stream.next() => match frame {
                                Ok(frame) => {
                                    held_bytes += frame.0.len();
                                    if held_bytes > MAX_HELD_BYTES {
                                        break Err("held too many events for a request");
                                    }
                                    held.push(frame);
                                }
                                Err(why) => break Err(why),
                            },
                        }
                    };
                    let reply = match answer {
                        Ok(Ok((reply, held))) => (gateway::frame(self.space, Frame::FromHub(reply)), held),
                        Ok(Err(Failed::Refused(e))) => (to.passed_on(job.id, &e, "the hub refused a relayed request"), None),
                        Ok(Err(Failed::Unreachable(e))) => {
                            tracing::info!(error = %e, "a relayed request's answer didn't come");
                            break "the conversation's server didn't answer";
                        }
                        Err(why) => break why,
                    };
                    drop(job.held);
                    let at = Instant::now();
                    if !self.send(reply.0, reply.1).await {
                        return;
                    }
                    for frame in held {
                        if !self.pass(frame).await {
                            return;
                        }
                    }
                    stream.paused_since(at);
                }
            }
        };
        tracing::debug!(why = ended, hub = %self.hub, "a relay ended");
        let ended = "The conversation's server stopped answering.";
        self.send(relay_ended(self.space, ended), None).await;
    }

    /// Passes a frame of the stream on to the device; false once its
    /// connection is gone.
    async fn pass(&self, (frame, held): (Vec<u8>, Option<Held>)) -> bool {
        self.send(gateway::frame(self.space, Frame::FromHub(frame)), held)
            .await
    }

    async fn send(&self, frame: WsMessage, held: Option<Held>) -> bool {
        self.out.send(ToDevice { frame, held }).await.is_ok()
    }

    /// Relays one request: the hub's encoded reply, and what is held of it.
    async fn request(&self, body: Vec<u8>, large: bool) -> Result<(Vec<u8>, Option<Held>), Failed> {
        let path = format!("/v1/peer/spaces/{}/submit", self.hub_space);
        let signature = peer::sign(&self.app, &self.hub, "POST", &path, &body, now_seconds());
        // A commit, or an answer that may fill a frame, gets the time it
        // takes on the slowest link the server allows for.
        let timeout = if large {
            let bytes = body.len() + gateway::MAX_FRAME_BYTES;
            ANSWER_TIMEOUT
                + Duration::from_secs(
                    bytes as u64 / self.app.config.slowest_link_bytes_per_second.max(1),
                )
        } else {
            ANSWER_TIMEOUT
        };
        let mut response = self
            .app
            .peers
            .post_streaming(
                &self.hub,
                &path,
                (&signature, Give::IfTold),
                body,
                timeout,
                timeout,
            )
            .await
            .map_err(Failed::Unreachable)?;
        let status = response.status();
        // Held whole before it is read: an answer that doesn't say its size
        // may be as large as a frame.
        let most = gateway::MAX_FRAME_BYTES;
        let length = response
            .content_length()
            .map_or(most, |n| usize::try_from(n).unwrap_or(usize::MAX));
        if length > most {
            return Err(Failed::Unreachable(format!(
                "it answered more than {most} bytes"
            )));
        }
        let room = &self.app.relay.room;
        let held = tokio::time::timeout(timeout, room.hold(&self.person, &self.hub, length))
            .await
            .map_err(|_| Failed::Unreachable("no room to hold the answer".into()))?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| Failed::Unreachable(crate::servers::said(e)))?
        {
            if bytes.len() + chunk.len() > length {
                return Err(Failed::Unreachable(format!(
                    "it answered more than {length} bytes"
                )));
            }
            bytes.extend_from_slice(&chunk);
        }
        if status == reqwest::StatusCode::OK {
            return Ok((bytes, held));
        }
        Err(match refusal(&bytes) {
            Some(e) => Failed::Refused(e),
            None => Failed::Unreachable(format!("it answered {status}")),
        })
    }
}

/// A hub's refusal, as its JSON error body gives it.
pub(crate) fn refusal(body: &[u8]) -> Option<ApiError> {
    let r: crate::account::ErrorBody = serde_json::from_slice(body).ok()?;
    let code = ErrorCode::from_str_name(&format!("ERROR_CODE_{}", r.code))?;
    Some(ApiError::new(code, r.message))
}

/// The frames of a hub's stream, each after its length.
struct Frames<'a> {
    link: &'a Link,
    response: reqwest::Response,
    buffer: Vec<u8>,
    /// Since when the frame begun is read, and what is held of it once its
    /// length is known.
    begun: Option<Instant>,
    held: Option<Option<Held>>,
}

impl<'a> Frames<'a> {
    fn new(link: &'a Link, response: reqwest::Response) -> Self {
        Self {
            link,
            response,
            buffer: Vec::new(),
            begun: None,
            held: None,
        }
    }

    /// Leaves the time since `at`, when nothing was read, out of what a
    /// frame may take.
    fn paused_since(&mut self, at: Instant) {
        if let Some(begun) = &mut self.begun {
            *begun += at.elapsed();
        }
    }

    /// The next frame, keepalives skipped, and what is held of it; why the
    /// stream ended otherwise. Safe to cancel: a chunk read is kept whole.
    async fn next(&mut self) -> Result<(Vec<u8>, Option<Held>), &'static str> {
        loop {
            if self.buffer.len() >= 4 {
                let length =
                    u32::from_be_bytes(self.buffer[..4].try_into().expect("4 bytes")) as usize;
                if length > gateway::MAX_FRAME_BYTES {
                    return Err("the stream sent a frame past the limit");
                }
                if self.held.is_none() {
                    let app = &self.link.app;
                    let room = &app.relay.room;
                    let held = room.hold(&self.link.person, &self.link.hub, length).await;
                    self.held = Some(held);
                    self.begun = Some(Instant::now());
                }
                if self.buffer.len() >= 4 + length {
                    let frame = self.buffer[4..4 + length].to_vec();
                    self.buffer.drain(..4 + length);
                    self.begun = None;
                    let held = self.held.take().flatten();
                    if length == 0 {
                        continue;
                    }
                    return Ok((frame, held));
                }
            }
            let within = if self.buffer.is_empty() {
                STREAM_IDLE
            } else {
                let link = &self.link.app.config;
                let slowest = link.slowest_link_bytes_per_second.max(1);
                let needs = Duration::from_secs(self.buffer.len() as u64 / slowest);
                let begun = *self.begun.get_or_insert_with(Instant::now);
                (FRAME_WITHIN + needs).saturating_sub(begun.elapsed())
            };
            match tokio::time::timeout(within, self.response.chunk()).await {
                Ok(Ok(Some(chunk))) => self.buffer.extend_from_slice(&chunk),
                Ok(Ok(None)) => return Err("the stream ended"),
                Ok(Err(_)) => return Err("the stream broke"),
                Err(_) if self.buffer.is_empty() => return Err("the stream fell silent"),
                Err(_) => return Err("the stream's frame didn't come whole in time"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_holds_at_most_its_limit_of_streams() {
        let device = |seed| moose_crypto::keys::SigningKey::from_seed(&[seed; 32]).public();
        let home = Host::parse("home.example").unwrap();
        let other = Host::parse("other.example").unwrap();
        let mut streams = Streams::default();

        let (first, _) = streams.take((device(1), 7), home.clone(), 1).unwrap();
        assert_eq!(
            streams.take((device(2), 7), home.clone(), 1).err(),
            Some(Full),
            "a second device from a server at its limit"
        );
        let (reopened, _) = streams
            .take((device(1), 7), home.clone(), 1)
            .expect("the same device reopening its stream");
        let (_, _) = streams
            .take((device(3), 7), other.clone(), 1)
            .expect("a device of another server");
        assert_eq!(
            streams.take((device(2), 7), home.clone(), 1).err(),
            Some(Full),
            "a second device after a reopen"
        );

        streams.release(&(device(1), 7), first);
        assert_eq!(
            streams.take((device(2), 7), home.clone(), 1).err(),
            Some(Full),
            "a second device after the replaced place is given back"
        );
        streams.release(&(device(1), 7), reopened);
        streams
            .take((device(2), 7), home, 1)
            .expect("a second device once the first is released");
    }
}
