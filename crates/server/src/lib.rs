//! moosed: the Moose server.
//!
//! Every server runs the same binary. It hosts one community, whose signed
//! log it checks with the shared core before storing, the conversations
//! its home accounts start (each a signed log of its own, a space), and
//! serves the gateway every device connects to.

pub mod account;
pub mod android;
pub mod aside;
pub mod asks;
pub mod budget;
pub mod bus;
pub mod calls;
pub mod came_back;
pub mod collecting;
pub mod community;
pub mod config;
pub mod crashed_calls;
pub mod db;
pub mod delivery;
pub mod device_lock;
pub mod doors;
pub mod elsewhere;
pub mod error;
pub mod expiry;
pub mod failover;
pub mod front;
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing;
pub mod gateway;
pub mod health;
mod hearing;
pub mod helpers;
pub mod host;
pub mod identity;
pub mod inbox;
pub mod json;
pub mod limits;
pub mod link;
pub mod log_allowance;
pub mod media;
pub mod metered;
pub mod missed;
pub mod moves;
pub mod network;
pub mod open_files;
pub mod operator;
pub mod peer;
pub mod places;
pub mod presence;
pub mod profile;
pub mod push;
pub mod push_line;
pub mod relay;
pub mod renewal;
pub mod replicas;
pub mod reports;
pub mod requests;
pub mod sealed;
pub mod senders;
pub mod sent;
pub mod servers;
pub mod shares;
pub mod spaces;
pub mod status;
pub mod takeovers;
pub mod tickets;
mod told;
pub mod trouble;
mod turns;
pub mod upkeep;
pub mod uploaders;
pub mod web;
pub mod webhooks;

use account::signin;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::serve::ListenerExt as _;
use moose_proto::Message as _;
use moose_proto::v1 as pb;
use sqlx::PgPool;

use crate::account::Accounts;
use crate::community::CommunityService;
use crate::config::Config;
use crate::error::ServerError;
use crate::limits::{ClientLimiter, Limiter, Places};
use crate::upkeep::{keep_running, step};

/// Bytes from the operating system's random source.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::getrandom(&mut bytes).expect("the operating system's random source");
    bytes
}

/// An event and who receives it.
#[derive(Debug)]
pub struct Outgoing {
    /// The space the event is about; only connections that opened it get it.
    pub space: u64,
    pub event: pb::Event,
    pub audience: Audience,
    /// The event as one encoded server frame, shared by every connection
    /// that sends it.
    pub frame: axum::body::Bytes,
    /// Where each device of the audience is told something else, that
    /// ([`Outgoing::to_each`]); `event` and `frame` are nobody's then.
    each: std::collections::BTreeMap<moose_crypto::keys::PublicKey, axum::body::Bytes>,
    /// Its share of what waits here in all, once it does.
    pub(crate) weighed: hearing::Weighed,
}

/// Who receives an event: fixed when the event is ordered, so a member
/// removed a moment later still misses it, and one added later doesn't
/// receive what came before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    /// These members' signed-in devices.
    Members(Keys),
    /// These devices: a channel's readers.
    Devices(Keys),
}

/// Shared by the events that go to the same ones ([`bus::Events::send_here`]).
pub type Keys = Arc<std::collections::BTreeSet<moose_crypto::keys::PublicKey>>;

impl Audience {
    fn keys(&self) -> &Keys {
        match self {
            Audience::Members(keys) | Audience::Devices(keys) => keys,
        }
    }

    fn keys_mut(&mut self) -> &mut Keys {
        match self {
            Audience::Members(keys) | Audience::Devices(keys) => keys,
        }
    }
}

impl Outgoing {
    /// To each member of every community state given: an entry goes to
    /// the members before and after it, so a member it removes hears of it.
    pub fn to_members<'a>(
        space: u64,
        states: impl IntoIterator<Item = &'a moose_log::community::Community>,
        event: pb::event::Event,
    ) -> Arc<Self> {
        let members = states
            .into_iter()
            .flat_map(|c| c.members.keys().copied())
            .collect();
        Self::to_these(space, members, event)
    }

    /// To `members`' signed-in devices, about `space`.
    pub fn to_these(
        space: u64,
        members: std::collections::BTreeSet<moose_crypto::keys::PublicKey>,
        event: pb::event::Event,
    ) -> Arc<Self> {
        Self::new(space, event, Audience::Members(Arc::new(members)))
    }

    /// To the devices `readers` entitles.
    pub fn to_readers(
        space: u64,
        readers: &moose_log::encryption::Readers,
        event: pb::event::Event,
    ) -> Arc<Self> {
        Self::new(
            space,
            event,
            Audience::Devices(Arc::new(readers.devices.keys().copied().collect())),
        )
    }

    /// To one identity's signed-in devices, on space 0.
    pub fn to_identity(
        identity: moose_crypto::keys::PublicKey,
        event: pb::event::Event,
    ) -> Arc<Self> {
        Self::to_these(0, [identity].into(), event)
    }

    /// To each of these devices an event of its own. One in the queue of what
    /// goes out, however many they are, so that a full call takes no
    /// connection's place in it.
    pub fn to_each(
        space: u64,
        events: std::collections::BTreeMap<moose_crypto::keys::PublicKey, pb::event::Event>,
    ) -> Arc<Self> {
        let framed = events
            .into_iter()
            .map(|(device, event)| (device, framed(space, pb::Event { event: Some(event) })));
        Self::of_each(space, framed.collect())
    }

    fn of_each(
        space: u64,
        each: std::collections::BTreeMap<moose_crypto::keys::PublicKey, axum::body::Bytes>,
    ) -> Arc<Self> {
        Arc::new(Self {
            space,
            event: pb::Event::default(),
            audience: Audience::Devices(Arc::new(each.keys().copied().collect())),
            frame: axum::body::Bytes::new(),
            each,
            weighed: Default::default(),
        })
    }

    /// What `device`, which it reaches, is sent.
    pub fn frame_for(&self, device: &moose_crypto::keys::PublicKey) -> &axum::body::Bytes {
        self.each.get(device).unwrap_or(&self.frame)
    }

    fn new(space: u64, event: pb::event::Event, audience: Audience) -> Arc<Self> {
        let event = pb::Event { event: Some(event) };
        let frame = framed(space, event.clone());
        Arc::new(Self {
            space,
            event,
            audience,
            frame,
            each: Default::default(),
            weighed: Default::default(),
        })
    }

    pub fn reaches(
        &self,
        identity: &moose_crypto::keys::PublicKey,
        device: &moose_crypto::keys::PublicKey,
    ) -> bool {
        match &self.audience {
            Audience::Members(members) => members.contains(identity),
            Audience::Devices(devices) => devices.contains(device),
        }
    }
}

fn framed(space: u64, event: pb::Event) -> axum::body::Bytes {
    pb::ServerFrame {
        frame: Some(pb::server_frame::Frame::Event(event)),
        space,
    }
    .encode_to_vec()
    .into()
}

/// Events a connection may fall behind by before it is closed to catch up.
const EVENTS: usize = 1024;
/// The server setting holding the secret that files kept beside another
/// conversation's get their ids from ([`media::Media`]).
const FILES_BESIDE: &str = "files_beside";

/// Large replies at once: 16 of up to 16 MiB each.
const LARGE_REPLIES: usize = 16;
/// Large replies kept for welcomes of channels shown now.
const OPEN_REPLIES: usize = 4;
/// Commits a process assembles from parts at once.
const ASSEMBLING: usize = 4;
/// Large replies one member may have waiting or in flight, so no member
/// holds the server's whole allowance.
pub const LARGE_REPLIES_PER_MEMBER: usize = 2;

/// Everything a request handler reaches.
pub struct App {
    pub config: Config,
    pub pool: PgPool,
    pub community: Arc<CommunityService>,
    /// Conversations hosted here, each a space beside the community.
    pub spaces: crate::spaces::Spaces,
    pub delivery: crate::delivery::Delivery,
    /// Replies that may each approach the 16 MiB frame limit (commits,
    /// welcomes) being built or sent at once, server-wide.
    pub large_replies: Arc<tokio::sync::Semaphore>,
    /// Kept for welcomes of channels the app shows now (`GetWelcome.open`),
    /// beside `large_replies`.
    pub open_replies: Arc<tokio::sync::Semaphore>,
    /// Places for assembling a commit sent in parts: each holds up to
    /// `delivery::MAX_COMMIT_BYTES`, so parts never make a process buffer
    /// more than 128 MiB.
    pub assembling: Arc<tokio::sync::Semaphore>,
    /// The homes whose members were relayed here lately, and from where.
    pub homes: Arc<relay::Homes>,
    /// Relayed requests waiting for others' large replies to be sent, per
    /// network they come from (`community::site`): each holds a place of
    /// those under way (`requests::MOST`) meanwhile.
    pub relay_waits: Arc<Places<String>>,
    /// Moves whose new server is being asked whether its copy is ready, by
    /// that server: it may take half a minute to answer.
    pub move_checks: Arc<Places<moose_identity::address::Host>>,
    /// Relayed requests to join a call, by the home that relays them: each
    /// waits for LiveKit, which may be down.
    pub relay_joins: Arc<Places<moose_identity::address::Host>>,
    /// The identities assembling a commit now: one each.
    pub assembling_by: std::sync::Mutex<std::collections::HashSet<moose_crypto::keys::PublicKey>>,
    /// Large replies each identity has waiting or in flight.
    pub large_by_member:
        std::sync::Mutex<std::collections::HashMap<moose_crypto::keys::PublicKey, usize>>,
    pub events: Arc<bus::Events>,
    /// Valkey, when several processes serve the community.
    pub bus: Option<Arc<bus::Bus>>,
    /// Signed-in connections to this process per identity, for presence.
    pub presence:
        std::sync::Mutex<std::collections::HashMap<moose_crypto::keys::PublicKey, presence::Here>>,
    /// Devices of each account at home here that are in use, on this
    /// process.
    pub(crate) in_use:
        std::sync::Mutex<std::collections::HashMap<moose_crypto::keys::PublicKey, usize>>,
    /// What each member sets of their status in a space.
    pub(crate) statuses: Limiter<(u64, moose_crypto::keys::PublicKey)>,
    /// Gateway sign-ins per client network (an IPv4 address or IPv6 /64)
    /// and per site (`community::site`).
    pub sign_ins: gateway::SignInLimits,
    /// Each open connection's allowance of bytes to read: a gateway socket
    /// reads little until its client signs in.
    pub allowances: Arc<metered::Allowances>,
    /// Gateway sockets not yet signed in, per client network, site and
    /// in all.
    pub signing_in: Arc<gateway::SigningIn>,
    /// Signed-in gateway sockets per identity, client network and site.
    pub sockets: gateway::SocketPlaces,
    /// Call tickets presented here per client network: 30 a minute, 30
    /// at once. Each costs reads, and may cost reading the issuer's card.
    pub ticket_limits: ClientLimiter,
    /// Remote-wipe unlock attempts per client network: 60 an hour. The
    /// per-share count of wrong proofs is what bounds guessing.
    pub device_lock_limits: ClientLimiter,
    /// What friends' apps and new devices ask of `helpers`, per client
    /// network: 4 a minute, 60 at once. A new device that waits asks once a
    /// minute.
    pub helper_limits: ClientLimiter,
    /// Requests for accounts, before anything is looked up for them.
    pub helper_inbox: helpers::Inbox,
    /// Probes per client network: 2 a second, 60 at once (an app times 5
    /// per server it weighs for a call).
    pub probe_limits: Limiter<String>,
    /// Files asked for that aren't here, per client network: 2 a second,
    /// 60 at once. Each is looked for in every copied conversation.
    pub missing_files: Limiter<String>,
    /// Other servers' requests per sending network, before their
    /// signature is checked (which may read the sender's card).
    pub peer_ip_limits: Limiter<String>,
    /// Other servers' requests per sending server, once verified.
    pub peer_limits: Limiter<moose_identity::address::Host>,
    /// Requests members' homes relay here, per sending network, before
    /// their signature is checked: a home relays for all its users.
    pub relay_ip_limits: Limiter<String>,
    /// Relayed requests per device, once verified: as one connection's.
    pub relay_limits: Limiter<moose_crypto::keys::PublicKey>,
    /// Posts to each incoming webhook, by its space.
    pub webhook_posts: Limiter<(u64, u64)>,
    /// Posts that name no webhook, by the network they come from.
    pub webhook_misses: Limiter<String>,

    /// The documents kept of people new here.
    pub newcomers: identity::Newcomers,
    /// The bytes held of what this server relays for its own people.
    pub relay_room: relay::Room,
    /// Streams of conversations hosted here that members' homes hold open
    /// (relay.rs).
    pub relay_streams: std::sync::Mutex<relay::Streams>,
    /// Set once the server stops, so streams it serves (relay.rs) end.
    pub stopping: tokio::sync::watch::Sender<bool>,
    /// Set once the hourly upkeep, which starts with the process, has run:
    /// it deletes what nobody lists, also what a test is about to use.
    pub swept: tokio::sync::watch::Sender<bool>,
    pub accounts: Accounts,
    pub inbox: inbox::Limits,
    /// What accounts here may have read at other servers.
    pub elsewhere: elsewhere::Limits,
    /// The link relay's limits and wake-ups.
    pub link: link::Relay,
    /// Calls, when LiveKit is set up.
    pub calls: calls::Calls,
    /// Attachments' sealed files.
    pub media: media::Media,
    /// The key over where accounts signed in from.
    pub places: places::Places,
    /// Reports of messages to moderators.
    pub reports: reports::Reports,
    /// This server's key and card.
    pub server: servers::ServerIdentity,
    /// Other servers' keys, from their cards.
    pub peers: servers::Peers,
    /// Places for copying conversations moving here (moves.rs).
    pub copies: Arc<tokio::sync::Semaphore>,
    /// Who holds those places.
    pub copying: moves::CopyPlaces,
    /// Places for what replicas here read from their hubs.
    pub pulls: moves::Pulls,
    /// The hubs replicas here wait for.
    pub waited: replicas::Waited,
    /// The server network this server is in, if any.
    pub network: network::Network,
    /// Who was told this server's door, and who may ask for others'.
    pub doors: doors::Doors,
    /// Content-free pushes to this server's account's devices.
    pub push: push::Push,
    /// Phones' own lines for them.
    pub lines: push_line::Lines,
    /// Devices that may have vanished, and what they would have been woken
    /// for.
    pub missed: missed::Missed,
    /// The token key and free batches for sealed sending.
    pub tokens: sealed::Tokens,
    /// Reports other servers gave for each replica here, shared by the
    /// members gathering there (failover.rs).
    pub gathered: failover::Gathered,
    /// Whether the last health check found that this process can't serve.
    unable: health::Outage,
}

/// A started server and, if no community was founded yet and none was made
/// before, the one-time token that founds it.
pub struct Started {
    pub app: Arc<App>,
    pub claim_token: Option<String>,
}

impl Started {
    /// The link that finishes setting up a new server.
    pub fn claim_link(&self) -> Option<String> {
        self.claim_token
            .as_ref()
            .map(|t| claim_link(&self.app.config, t))
    }
}

fn claim_link(config: &Config, token: &str) -> String {
    config.reached(&format!("https://{}/claim#{token}", config.domain))
}

/// A fresh link that finishes setting up the server, replacing any
/// earlier one; `None` once the server is set up.
pub async fn new_claim_link(config: &Config) -> Result<Option<String>, ServerError> {
    let pool = db::open(config).await?;
    let community =
        CommunityService::load(pool, bus::Events::local(1), config.domain.clone()).await?;
    let token = community.new_claim_token().await?;
    Ok(token.map(|token| claim_link(config, &token)))
}

pub async fn start(config: Config) -> Result<Started, ServerError> {
    let pool = db::open(&config).await?;
    start_with_pool(config, pool).await
}

pub async fn start_with_pool(config: Config, pool: PgPool) -> Result<Started, ServerError> {
    db::keep_domain(&pool, &config.domain).await?;
    db::after_restore(&pool).await?;
    came_back::settle(&pool).await?;
    let (bus, events) = match &config.valkey_url {
        Some(url) => {
            // Processes that serve one community share its database, and
            // its name keeps communities sharing one Valkey apart.
            let database: String = sqlx::query_scalar("SELECT current_database()")
                .fetch_one(&pool)
                .await?;
            let prefix = format!("moose:{}:{database}:", config.domain);
            let (bus, events) = bus::Bus::connect(url, prefix, EVENTS)
                .await
                .map_err(|e| ServerError::Valkey(e.to_string()))?;
            (Some(bus), events)
        }
        None => (None, bus::Events::local(EVENTS)),
    };
    events.set_group_mode(config.group_mode);
    if !config.network_bans {
        CommunityService::forget_networks(&pool).await?;
    }
    collecting::forget_old(&pool).await?;
    let community =
        CommunityService::load(pool.clone(), events.clone(), config.domain.clone()).await?;
    doors::note_links(&pool, &config).await?;
    let claim_token = if community.is_founded().await {
        None
    } else {
        community.first_claim_token().await?
    };
    let accounts = Accounts::load(&pool, &config.web_origin).await?;
    let spaces =
        crate::spaces::Spaces::load(pool.clone(), events.clone(), config.domain.clone()).await?;
    let reports = reports::Reports::new(pool.clone(), events.clone());
    let calls = calls::Calls::new(config.livekit.clone(), config.federated_calls);
    let server = servers::ServerIdentity::load(&pool, &config).await?;
    let peers = servers::Peers::new(config.peer_origins.clone(), config.door.clone());
    let network = network::Network::load(&pool, &config, &server).await?;
    let push = push::Push::load(&pool, &config).await?;
    let tokens = sealed::Tokens::load(&pool).await?;
    // Kept from its first use on, so files stay found after the server's
    // key changes; 0.6.1 made their ids from this same value.
    let beside = db::settled(&pool, FILES_BESIDE, &server.secret(b"files beside")).await?;
    let beside = beside
        .try_into()
        .map_err(|_| ServerError::Corrupt(format!("the setting {FILES_BESIDE} isn't 32 bytes")))?;
    let media = media::Media::open(
        pool.clone(),
        config.media_dir.clone(),
        config.max_file_mb,
        config.media_max_gb,
        beside,
        bus.clone(),
    )
    .await?;
    let places = places::Places::load(&config.media_dir)?;
    let shares = media.shares.clone();
    let clock = expiry::Clock::start(&pool, gateway::now_seconds()).await?;
    let delivery = delivery::Delivery::new(pool.clone(), events.clone(), shares, clock);
    let app = Arc::new(App {
        config,
        pool,
        community,
        spaces,
        delivery,
        large_replies: Arc::new(tokio::sync::Semaphore::new(LARGE_REPLIES)),
        open_replies: Arc::new(tokio::sync::Semaphore::new(OPEN_REPLIES)),
        assembling: Arc::new(tokio::sync::Semaphore::new(ASSEMBLING)),
        homes: Arc::default(),
        relay_waits: Places::new(relay::WAITING_OF_ONE, relay::WAITING),
        move_checks: Places::new(moves::CHECKS_AT_ONE, moves::CHECKS),
        relay_joins: Places::new(relay::JOINS_OF_ONE, relay::JOINS),
        assembling_by: std::sync::Mutex::new(std::collections::HashSet::new()),
        large_by_member: std::sync::Mutex::new(std::collections::HashMap::new()),
        presence: std::sync::Mutex::new(std::collections::HashMap::new()),
        in_use: std::sync::Mutex::new(std::collections::HashMap::new()),
        statuses: Limiter::new(status::SET_PER_SECOND, status::SET_BURST),
        events,
        bus,
        sign_ins: gateway::SignInLimits::default(),
        allowances: Arc::default(),
        signing_in: Arc::default(),
        sockets: gateway::SocketPlaces::default(),
        ticket_limits: ClientLimiter::new(30.0 / 60.0, 30.0),
        device_lock_limits: ClientLimiter::new(60.0 / 3600.0, 60.0),
        helper_limits: ClientLimiter::new(4.0 / 60.0, 60.0),
        helper_inbox: helpers::Inbox::default(),
        probe_limits: Limiter::new(2.0, 60.0),
        missing_files: Limiter::new(2.0, 60.0),
        peer_ip_limits: Limiter::new(peer::PEER_PER_SECOND, peer::PEER_BURST),
        peer_limits: Limiter::new(peer::PEER_PER_SECOND, peer::PEER_BURST),
        relay_ip_limits: Limiter::new(relay::NETWORK_PER_SECOND, relay::NETWORK_BURST),
        relay_limits: Limiter::new(relay::DEVICE_PER_SECOND, relay::DEVICE_BURST),
        webhook_posts: webhooks::post_limits(),
        webhook_misses: webhooks::miss_limits(),

        newcomers: identity::Newcomers::default(),
        relay_room: relay::Room::default(),
        relay_streams: std::sync::Mutex::new(relay::Streams::default()),
        stopping: tokio::sync::watch::channel(false).0,
        swept: tokio::sync::watch::channel(false).0,
        accounts,
        inbox: inbox::Limits::default(),
        elsewhere: elsewhere::Limits::default(),
        link: link::Relay::default(),
        calls,
        media,
        places,
        reports,
        server,
        peers,
        copies: Arc::new(tokio::sync::Semaphore::new(moves::COPIES_AT_ONCE)),
        copying: moves::CopyPlaces::default(),
        pulls: moves::Pulls::default(),
        waited: replicas::Waited::default(),
        network,
        doors: doors::Doors::default(),
        push,
        lines: push_line::Lines::default(),
        missed: missed::Missed::default(),
        tokens,
        gathered: failover::Gathered::default(),
        unable: health::Outage::default(),
    });
    app.peers.belong_to(&app);
    Ok(Started { app, claim_token })
}

pub fn router(app: Arc<App>) -> Router {
    let web = web::routes(&app.config);
    let underway = requests::Underway::new(
        requests::MOST,
        app.config.behind_proxy,
        app.allowances.clone(),
        app.homes.clone(),
    );
    let api = Router::new()
        .route("/v1/gateway", get(gateway::upgrade))
        .route("/healthz", get(health))
        .route(
            "/v1/account/passkey/register/start",
            post(account::passkey_register_start),
        )
        .route(
            "/v1/account/passkey/register/finish",
            post(account::passkey_register_finish),
        )
        .route(
            "/v1/account/passkey/login/start",
            post(account::passkey_login_start),
        )
        .route(
            "/v1/account/passkey/login/finish",
            post(account::passkey_login_finish),
        )
        .route(
            "/v1/account/password/register/start",
            post(account::password_register_start),
        )
        .route(
            "/v1/account/password/register/finish",
            post(account::password_register_finish),
        )
        .route(
            "/v1/account/password/login/start",
            post(account::password_login_start),
        )
        .route(
            "/v1/account/password/login/finish",
            post(account::password_login_finish),
        )
        .route(
            "/v1/account/password/change/start",
            post(account::password_change_start),
        )
        .route(
            "/v1/account/password/change/finish",
            post(account::password_change_finish),
        )
        .route("/v1/account/notices", get(account::notices))
        .route("/v1/account/notices/seen", post(account::notices_seen))
        .route("/v1/signup", get(account::signup))
        .route("/v1/account/me", get(account::me))
        .route(
            "/v1/account/quiet",
            put(account::quiet).delete(account::quiet_over),
        )
        .route("/v1/account/door", get(doors::own).post(doors::entered))
        .route("/v1/account/doors", post(doors::others))
        .route("/v1/account/sign-out", post(account::sign_out))
        .route("/v1/account/identity", put(account::identity_put))
        .route("/v1/account/session", put(account::session_put))
        .route("/v1/account/session/proof", put(account::session_prove))
        .route("/v1/account/move", put(account::move_put))
        .route("/v1/account/move/allow", post(signin::move_allow))
        .route("/v1/account/challenge", post(signin::challenge))
        .route("/v1/account/session/renew", post(signin::renew))
        .route(
            "/v1/account/password/request",
            post(signin::password_request).delete(signin::password_request_cancel),
        )
        .route(
            "/v1/account/password/waiting",
            post(signin::password_waiting),
        )
        .route("/v1/account/passkeys", get(signin::passkeys))
        .route(
            "/v1/account/passkeys/start",
            post(signin::passkey_add_start),
        )
        .route(
            "/v1/account/passkeys/finish",
            post(signin::passkey_add_finish),
        )
        .route("/v1/account/passkeys/remove", post(signin::passkey_remove))
        .route("/v1/account/devices", get(account::devices))
        .route("/v1/account/remove-device", post(account::remove_device))
        .route("/v1/account/rotate/start", post(account::rotate_start))
        .route(
            "/v1/account/rotate/finish",
            post(account::rotate_finish).layer(axum::extract::DefaultBodyLimit::max(
                account::MAX_ROTATE_BYTES,
            )),
        )
        .route(
            "/v1/account/sessions",
            get(account::sessions).post(account::session_for_device),
        )
        .route(
            "/v1/account/recovery/login/start",
            post(account::recovery_login_start),
        )
        .route(
            "/v1/account/recovery/login/finish",
            post(account::recovery_login_finish),
        )
        .route("/v1/account/delete", post(account::delete))
        .route("/v1/account/sessions/{id}", delete(account::session_end))
        .route("/v1/account/helpers", get(helpers::get).put(helpers::put))
        .route("/v1/account/helpers/drop", post(helpers::drop))
        .route("/v1/account/helpers/undo", post(helpers::undo))
        .route("/v1/account/helpers/stop", post(helpers::stop))
        // Friends' apps come from their own servers.
        .merge(
            Router::new()
                .route(
                    "/v1/helpers/ask",
                    post(helpers::ask).options(account::invite_preflight),
                )
                .route(
                    "/v1/helpers/look",
                    post(helpers::look).options(account::invite_preflight),
                )
                .route(
                    "/v1/helpers/yes",
                    post(helpers::yes).options(account::invite_preflight),
                )
                .route(
                    "/v1/helpers/no",
                    post(helpers::no).options(account::invite_preflight),
                )
                .route(
                    "/v1/helpers/share",
                    post(helpers::share).options(account::invite_preflight),
                )
                .route(
                    "/v1/helpers/pass",
                    post(helpers::pass).options(account::invite_preflight),
                )
                .layer(axum::middleware::from_fn_with_state(
                    app.clone(),
                    helpers::evened,
                ))
                .layer(axum::middleware::map_response(account::any_origin)),
        )
        .route("/v1/account/device-lock", put(device_lock::put))
        .route("/v1/account/device-lock/{id}", delete(device_lock::delete))
        .route("/v1/device-lock/open", post(device_lock::open))
        .route("/v1/account/vault", get(account::vault_list))
        .route("/v1/link", post(link::make))
        .route("/v1/link/{id}/{slot}", put(link::put).get(link::get))
        .route("/v1/account/vault/{*item}", put(account::vault_put))
        .route(
            "/v1/account/settings",
            get(inbox::settings).put(inbox::put_settings),
        )
        .route("/v1/inbox", get(inbox::list))
        // Anyone's app posts to an inbox; only its owner deletes from it.
        .route(
            "/v1/inbox/{key}",
            delete(inbox::delete).merge(
                post(inbox::post)
                    .layer(axum::extract::DefaultBodyLimit::max(inbox::MAX_POST_BYTES))
                    .options(account::invite_preflight)
                    .layer(axum::middleware::map_response(account::any_origin)),
            ),
        )
        .route(
            "/v1/inbox/contacts/{identity}",
            put(inbox::put_contact).delete(inbox::delete_contact),
        )
        .route(
            "/.well-known/moose/rotation/{key}",
            get(account::rotation_statement)
                .layer(axum::middleware::map_response(account::any_origin)),
        )
        .route(
            "/.well-known/moose/word/{identity}/{device}",
            get(account::account_word).layer(axum::middleware::map_response(account::any_origin)),
        )
        .route(
            "/v1/account/profile",
            put(profile::put).layer(axum::extract::DefaultBodyLimit::max(
                profile::MAX_PROFILE_BYTES,
            )),
        )
        .route(
            "/.well-known/moose/profile/{name}",
            get(profile::get).layer(axum::middleware::map_response(account::any_origin)),
        )
        .route(
            "/v1/account/elsewhere/{domain}/id/{name}",
            get(elsewhere::identity),
        )
        .route(
            "/v1/account/elsewhere/{domain}/profile/{name}",
            get(elsewhere::profile),
        )
        .route(
            "/v1/account/elsewhere/{domain}/rotation/{key}",
            get(elsewhere::rotation),
        )
        .route(
            "/.well-known/moose/id/{name}",
            get(account::identity_document)
                .layer(axum::middleware::map_response(account::any_origin)),
        )
        // Apps served by other servers preview invites to this one.
        .route(
            "/v1/invite",
            post(account::invite_preview)
                .options(account::invite_preflight)
                .layer(axum::middleware::map_response(account::any_origin)),
        )
        // Sealed files: uploads by a one-time token, fetches by the file's
        // read secret, from the app at any origin.
        .route(
            "/v1/media/{blob}",
            put(media::put)
                .get(media::get)
                .options(media::preflight)
                .layer(axum::extract::DefaultBodyLimit::disable())
                .layer(axum::middleware::map_response(media::any_origin)),
        )
        .route("/.well-known/assetlinks.json", get(android::links))
        .route(
            "/.well-known/moose/server",
            get(servers::card).layer(axum::middleware::map_response(account::any_origin)),
        )
        .route(
            "/.well-known/moose/load",
            get(servers::load_card).layer(axum::middleware::map_response(account::any_origin)),
        )
        .route(
            "/.well-known/moose/network",
            get(network::list).layer(axum::middleware::map_response(account::any_origin)),
        )
        .route(
            "/v1/network",
            get(network::servers).layer(axum::middleware::map_response(account::any_origin)),
        )
        .route(
            "/v1/probe",
            get(servers::probe).layer(axum::middleware::map_response(account::any_origin)),
        )
        // Sealed sending: community requests paid with tokens, no session,
        // from the app at any origin.
        .route(
            "/v1/sealed",
            post(sealed::post)
                .options(account::invite_preflight)
                .layer(axum::extract::DefaultBodyLimit::max(sealed::MAX_BODY_BYTES))
                .layer(axum::middleware::map_response(account::any_origin)),
        )
        // Apps redeem call tickets from whichever server's page they run.
        .route(
            "/v1/calls/ticket",
            post(tickets::redeem)
                .options(account::invite_preflight)
                .layer(axum::extract::DefaultBodyLimit::max(
                    tickets::MAX_REDEEM_BYTES,
                ))
                .layer(axum::middleware::map_response(account::any_origin)),
        )
        // Other servers, each request signed with its server key.
        .merge(peer_routes(&app.config))
        // Push: devices' subscriptions and tokens (account session), and
        // wakes from other servers (the token is the capability).
        .route("/v1/push/key", get(push::key))
        .route(
            "/v1/push/subscription",
            put(push::subscribe).delete(push::unsubscribe),
        )
        .route("/v1/push/tokens", post(push::token))
        .route("/v1/push/wake", post(push::wake))
        .route("/v1/push/listen", get(push_line::listen))
        .route("/v1/push/heard", post(push_line::heard))
        // From LiveKit inside the deployment only; the proxy answers 404
        // for it from outside, and only LiveKit's signature admits it.
        .route("/v1/livekit/webhook", post(calls::webhook))
        // Incoming webhooks, from anywhere: the token in the path admits.
        .route(
            "/v1/hooks/{webhook}/{token}",
            post(webhooks::post).layer(axum::extract::DefaultBodyLimit::max(
                webhooks::MAX_BODY_BYTES + 1,
            )),
        )
        // Any other API path is a JSON 404, never the web app's page.
        .route("/v1/{*rest}", axum::routing::any(account::unknown_path))
        .with_state(app);
    let all = match web {
        Some(web) => api.merge(web),
        None => api,
    };
    // A request whose body stops arriving ends, whoever sent it: a
    // handler reading it holds nothing for longer.
    all.layer(tower_http::timeout::RequestBodyTimeoutLayer::new(BODY_IDLE))
        .layer(axum::middleware::from_fn(move |request, next| {
            requests::limited(underway.clone(), request, next)
        }))
}

/// How long a request's body may go without a byte arriving.
const BODY_IDLE: Duration = Duration::from_secs(30);

/// What other servers may ask of this one: only relayed requests while
/// both hub moves and replicas are off (`MOOSE_HUB_MOVES`,
/// `MOOSE_REPLICAS`), and those only while relaying is on
/// (`MOOSE_RELAY`), so the other paths are unknown here; whether a copy
/// is ready for a move only while moves are on. A hello always, by which a
/// server tells its door.
fn peer_routes(config: &Config) -> Router<Arc<App>> {
    let relayed = Router::new().route(doors::HELLO, get(doors::hello));
    let relayed = if config.relay {
        relayed
            .route("/v1/peer/spaces/{space}/submit", post(relay::submit))
            .route("/v1/peer/spaces/{space}/listen", post(relay::listen))
    } else {
        relayed
    };
    if !config.hub_moves && !config.replicas {
        return relayed;
    }
    let routes = Router::new()
        .route("/v1/peer/spaces/{space}/log", get(peer::log))
        .route("/v1/peer/spaces/{space}/groups", get(peer::groups))
        .route("/v1/peer/spaces/{space}/events", get(peer::events))
        .route("/v1/peer/spaces/{space}/messages", get(peer::messages))
        .route("/v1/peer/spaces/{space}/statuses", get(peer::statuses))
        .route(
            "/v1/peer/spaces/{space}/message-ids",
            get(peer::message_ids),
        )
        .route("/v1/peer/spaces/{space}/blobs/{id}", get(peer::blob))
        .route("/v1/peer/heads", get(peer::heads))
        .route("/v1/peer/replicas", get(network::replicas))
        .merge(relayed);
    let routes = if config.hub_moves && config.replicas {
        // Told by every server that held a copy, whether this server's
        // own failover setting is on or not: the split settles either way.
        // Asked by a member's home taking a failover whether the replica
        // here reaches its hub.
        routes
            .route("/v1/peer/failover", post(failover::told))
            .route("/v1/peer/reach", get(failover::reach))
    } else {
        routes
    };
    if config.hub_moves {
        routes.route("/v1/peer/moves/{space}", get(moves::ready))
    } else {
        routes
    }
}

/// Whether this process can serve, and nothing more: Docker and Caddy act on
/// it, and anyone can ask. What the owner should know is in health.rs.
async fn health(State(app): State<Arc<App>>) -> StatusCode {
    let trouble = if app.bus.as_ref().is_some_and(|bus| bus.refusing()) {
        Some("cut off from the other processes through Valkey".to_string())
    } else {
        let asked = sqlx::query("SELECT 1").execute(&app.pool).await;
        asked.err().map(|e| format!("database unreachable: {e}"))
    };
    // Asked every few seconds, so each outage is logged once.
    if app.unable.now(trouble.is_some()) {
        match &trouble {
            Some(why) => tracing::error!(why, "health check: can't serve"),
            None => tracing::info!("health check: can serve again"),
        }
    }
    match trouble {
        None => StatusCode::OK,
        Some(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// Deletes the identity documents and report keys kept for people and
/// devices no space here lists: none while a space stored here can't be
/// read, since those it lists would go too.
pub async fn forget_unlisted(app: &App) -> Result<(), ServerError> {
    let spaces = app.spaces.all_stored().await?;
    // With the members other processes took in since.
    app.community.sync().await?;
    for space in &spaces {
        space.sync().await?;
    }
    let listing: Vec<&community::CommunityService> = spaces
        .iter()
        .map(|space| &**space)
        .chain([&*app.community])
        .collect();
    identity::expire(&app.pool, &listing).await?;
    reports::expire_keys(&app.pool, &listing).await?;
    Ok(())
}

/// How long requests under way are waited for as the server stops: a slow
/// phone's download could take it past the 10 seconds Docker gives it, which
/// then ends it before it told the other processes and noted the time.
const STOP_WITHIN: Duration = Duration::from_secs(5);

type Running = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

/// Serves until the listener fails or `shutdown` completes, and runs the
/// hourly expiry of old network prefixes, sessions and ceremonies meanwhile.
pub async fn serve(
    listener: tokio::net::TcpListener,
    app: Arc<App>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let bus = bus::spawn(app.clone());
    let calls = calls::Calls::spawn(app.clone());
    let kept = |what, run: fn(Arc<App>) -> Running| {
        let app = app.clone();
        keep_running(what, move || run(app.clone()))
    };
    let ended = kept("closing suspended accounts' connections", |app| {
        Box::pin(async move { operator::watch(&app).await })
    });
    let renewing = kept("asking for new rights", |app| {
        Box::pin(async move { renewal::watch(&app).await })
    });
    let app_for_leave = app.clone();
    let expiring = app.clone();
    let expiry = keep_running("the hourly upkeep", move || {
        let expiring = expiring.clone();
        async move {
            let mut tick = tokio::time::interval(Duration::from_secs(3600));
            let mut told: Option<std::time::Instant> = None;
            let mut senders = senders::Looks::default();
            let hold_ends = || {
                let left = expiring.delivery.clock.hold_ends(gateway::now_seconds());
                left.map(|left| tokio::time::Instant::now() + left)
            };
            // Asked before each round too, as a hold may end during it.
            let mut ends = None;
            loop {
                let next = ends.into_iter().chain(hold_ends()).min();
                let over = tokio::time::sleep_until(next.unwrap_or_else(tokio::time::Instant::now));
                tokio::select! {
                    _ = tick.tick() => {}
                    () = over, if next.is_some() => {}
                }
                ends = hold_ends();
                // By a clock set ahead by mistake, what goes by its age would
                // all go, and nobody could bring it back; and what stops
                // something from being used twice would be forgotten while,
                // by the right time, it still could.
                let sure = expiring.delivery.clock.is_sure(gateway::now_seconds());
                // An hour is enough for what people count on going, or what
                // takes up their room meanwhile.
                let likely = expiring.delivery.clock.is_likely(gateway::now_seconds());
                step(
                    "ending waits set by a clock that was ahead",
                    expiry::pull_back(&expiring.pool),
                )
                .await;
                if sure {
                    step("expiring network prefixes", expiring.community.expire()).await;
                    // Nobody has had their time to object yet.
                    step("putting the new passwords that waited in place", async {
                        let due = signin::passwords_due(&expiring, None).await;
                        due.map_err(|e| format!("{e:?}"))
                    })
                    .await;
                    step(
                        "expiring account sessions",
                        account::expire_sessions(&expiring.pool),
                    )
                    .await;
                    step(
                        "expiring what accounts asked for",
                        account::expire_others(&expiring.pool),
                    )
                    .await;
                    step(
                        "expiring what friends were asked for",
                        helpers::expire(&expiring.pool),
                    )
                    .await;
                    step(
                        "forgetting servers not met any more",
                        servers::expire(&expiring),
                    )
                    .await;
                    step("expiring link relays", link::expire(&expiring.pool)).await;
                }
                step(
                    "hashing anew where accounts signed in from",
                    expiring.places.seal_earlier(&expiring.pool),
                )
                .await;
                if likely {
                    step("expiring webhook posts", webhooks::expire(&expiring)).await;
                }
                if sure {
                    step("expiring inbox items", inbox::expire(&expiring.pool)).await;
                }
                if sure {
                    step(
                        "expiring call ticket nonces",
                        tickets::expire(&expiring.pool),
                    )
                    .await;
                    step(
                        "expiring servers' spans of contact and members' reachability reports",
                        failover::expire(&expiring.pool),
                    )
                    .await;
                    step("expiring unrenewed wakes", push::expire(&expiring.pool)).await;
                    step(
                        "forgetting pushes no phone fetched",
                        push_line::expire(&expiring.pool),
                    )
                    .await;
                    step(
                        "expiring relayed requests' nonces",
                        relay::expire(&expiring.pool),
                    )
                    .await;
                    step(
                        "forgetting spent send tokens",
                        sealed::expire(&expiring.pool, gateway::now_seconds()),
                    )
                    .await;
                    step(
                        "expiring old reports",
                        reports::expire(&expiring.pool, gateway::now_seconds()),
                    )
                    .await;
                }
                step(
                    "noting how far message numbers have gone",
                    moves::note_given(&expiring.pool),
                )
                .await;
                step(
                    "deleting posts of webhooks that are gone",
                    webhooks::forget_removed(&expiring),
                )
                .await;
                step(
                    "expiring commits and messages",
                    expiring.delivery.expire(&expiring.community),
                )
                .await;
                step(
                    "deleting emptied conversations",
                    expiring.spaces.sweep(sure),
                )
                .await;
                for space in expiring.spaces.all().await {
                    step(
                        &format!("expiring the messages of conversation {}", space.space()),
                        expiring.delivery.expire(&space),
                    )
                    .await;
                }
                // After those, so files of messages expired above go this hour.
                // At time 0 none has waited too long for its message.
                let now = if likely { gateway::now_seconds() } else { 0 };
                step("deleting unused files", expiring.media.sweep(now)).await;
                // They are kept while a conversation here can't be read.
                if sure {
                    step(
                        "forgetting identity documents and report keys nobody here lists",
                        forget_unlisted(&expiring),
                    )
                    .await;
                }
                if told.is_none_or(|at| at.elapsed() >= Duration::from_secs(24 * 3600)) {
                    told = Some(std::time::Instant::now());
                    if let Err(e) = expiring.media.shares.tell().await {
                        tracing::warn!(error = %e, "reading what files outside the community hold failed; retrying tomorrow");
                    }
                }
                if senders.due(std::time::Instant::now()) {
                    match senders::forget(&expiring).await {
                        Ok(done) => senders.found(done),
                        Err(e) => {
                            senders.found(false);
                            tracing::warn!(error = %e, "forgetting who sent what failed; retrying in an hour");
                        }
                    }
                }
                expiring.swept.send_replace(true);
            }
        }
    });
    let disappearing = app.clone();
    let disappear = keep_running("deleting messages that disappear", move || {
        let disappearing = disappearing.clone();
        async move {
            let clock = &disappearing.delivery.clock;
            let mut wait = clock.first_sweep(gateway::now_seconds());
            loop {
                tokio::time::sleep(wait).await;
                // From before the sweep: the full hour, or a hold's end, may
                // come during it.
                let began = std::time::Instant::now();
                wait = clock.next_sweep(gateway::now_seconds());
                match expiry::sweep(&disappearing, gateway::now_seconds()).await {
                    // Their files go with them.
                    Ok(()) => disappearing.delivery.deleted.notify_one(),
                    Err(e) => {
                        tracing::warn!(error = %e, "deleting messages that disappear failed; retrying within the hour");
                    }
                }
                wait = wait.saturating_sub(began.elapsed());
            }
        }
    });
    let looking = app.clone();
    let looked = keep_running("noting the time for messages that disappear", move || {
        let looking = looking.clone();
        async move {
            loop {
                tokio::time::sleep(expiry::NOTED_EVERY).await;
                expiry::note(&looking).await;
            }
        }
    });
    let running = app.clone();
    let runs = keep_running("noting that the server runs", move || {
        let running = running.clone();
        async move {
            signin::keep_alive(&running.pool, signin::ALIVE_EVERY).await;
        }
    });
    // The files of messages people delete go at once, not within the hour.
    // Where another process took the deletion, its own loop does this.
    let emptying = app.clone();
    let emptied = keep_running("deleting deleted messages' files", move || {
        let emptying = emptying.clone();
        async move {
            loop {
                emptying.delivery.deleted.notified().await;
                if let Err(e) = emptying.media.sweep(gateway::now_seconds()).await {
                    tracing::warn!(error = %e, "deleting deleted messages' files failed; retrying within the hour");
                }
            }
        }
    });
    // Copies of moving conversations whose copier stopped, resumed here
    // at start and then as soon as their lease lapses.
    let copying = app.clone();
    let copies = keep_running("resuming copies of moving conversations", move || {
        let copying = copying.clone();
        async move {
            let mut tick = tokio::time::interval(Duration::from_secs(moves::LEASE_SECONDS as u64));
            loop {
                tick.tick().await;
                if let Err(e) = moves::sweep(&copying).await {
                    tracing::warn!(error = %e, "resuming copies of moving conversations failed; retrying in 90 seconds");
                }
            }
        }
    });
    // Apart from the hourly upkeep, which no slow old hub may hold up.
    let fetching = app.clone();
    let lacking = keep_running("fetching files conversations here lack", move || {
        let fetching = fetching.clone();
        async move {
            let mut tick = tokio::time::interval(Duration::from_secs(3600));
            loop {
                tick.tick().await;
                if let Err(e) = moves::fetch_lacking(&fetching).await {
                    tracing::warn!(error = %e, "fetching files conversations hosted here lack failed; retrying in an hour");
                }
            }
        }
    });
    // Replicas kept here, followed by every process.
    let replicas = kept("following replicas", |app| Box::pin(replicas::follow(app)));
    // The servers each failover that landed here names, told until each
    // answers.
    let telling = kept("telling servers of failovers", |app| {
        Box::pin(failover::tell(app))
    });
    // The network's list, and the conversations network peers ask to copy.
    let networking = kept("following the network's list", |app| {
        Box::pin(network::follow(app))
    });
    // Pushes to this server's accounts' devices.
    let pushing = tokio::spawn(push::run(app.clone()));
    let waking = tokio::spawn(push::run_wakes(app.clone()));
    let missing = kept("waking devices that missed something", |app| {
        Box::pin(missed::run(app))
    });
    let claims = kept("forgetting claims", |app| {
        Box::pin(delivery::forget_claims(app))
    });
    // The load card, measured a second after start, then each minute.
    let measuring = app.clone();
    let load = keep_running("measuring the load", move || {
        let measuring = measuring.clone();
        async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let mut tick = tokio::time::interval(servers::LOAD_EVERY);
            loop {
                tick.tick().await;
                measuring.server.measure_load();
            }
        }
    });
    let files = keep_running("watching open files", open_files::watch);
    let watching = kept("watching what the server needs", |app| {
        Box::pin(health::watch(app))
    });
    let troubled = kept("watching for trouble", |app| Box::pin(trouble::watch(app)));
    let reading = kept("reading other servers' keys", |app| {
        Box::pin(servers::read_keys(app))
    });
    let greeting = kept("greeting other servers", |app| Box::pin(doors::follow(app)));
    let asked = kept("taking requests for accounts' friends", |app| {
        Box::pin(helpers::take_requests(app))
    });
    // Streams never finish by themselves: they end as the server stops,
    // so its graceful shutdown doesn't wait on them.
    let stopping = app.clone();
    let shutdown = async move {
        shutdown.await;
        stopping.stopping.send_replace(true);
    };
    // Each connection's reads metered (metered.rs). `tap_io` with nothing
    // to do keeps `SocketAddr` as the connection's info, which axum gives
    // only its own and tapped listeners.
    let listener = metered::Listener::new(listener, app.allowances.clone())
        .tap_io(|_: &mut metered::Metered| {});
    let mut stopped = app.stopping.subscribe();
    let overdue = async move {
        let _ = stopped.wait_for(|stopped| *stopped).await;
        tokio::time::sleep(STOP_WITHIN).await;
    };
    let serving = axum::serve(
        listener,
        router(app).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .into_future();
    let result = tokio::select! {
        result = serving => result,
        () = overdue => {
            tracing::info!("stopping though some requests are still under way");
            Ok(())
        }
    };
    bus::leave(&app_for_leave).await;
    expiry::note(&app_for_leave).await;
    expiry.abort();
    disappear.abort();
    looked.abort();
    runs.abort();
    ended.abort();
    renewing.abort();
    emptied.abort();
    copies.abort();
    lacking.abort();
    replicas.abort();
    telling.abort();
    networking.abort();
    load.abort();
    watching.abort();
    troubled.abort();
    reading.abort();
    greeting.abort();
    asked.abort();
    pushing.abort();
    waking.abort();
    missing.abort();
    claims.abort();
    files.abort();
    for task in bus.into_iter().chain(calls) {
        task.abort();
    }
    result
}
