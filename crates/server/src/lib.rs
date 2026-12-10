//! comvoipd: the ComVOIP server.
//!
//! Every server runs the same binary. It hosts one community, whose signed
//! log it checks with the shared core before storing, and serves the
//! gateway every device connects to.

pub mod account;
pub mod bus;
pub mod community;
pub mod config;
pub mod db;
pub mod delivery;
pub mod error;
pub mod gateway;
pub mod identity;
pub mod limits;
pub mod web;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use comvoip_proto::Message as _;
use comvoip_proto::v1 as pb;
use sqlx::PgPool;

use crate::account::Accounts;
use crate::community::CommunityService;
use crate::config::Config;
use crate::error::ServerError;
use crate::limits::Limiter;

/// Bytes from the operating system's random source.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::getrandom(&mut bytes).expect("the operating system's random source");
    bytes
}

/// An event and who receives it.
#[derive(Debug)]
pub struct Outgoing {
    pub event: pb::Event,
    pub audience: Audience,
    /// The event as one encoded server frame, shared by every connection
    /// that sends it.
    pub frame: axum::body::Bytes,
}

/// Who receives an event: fixed when the event is ordered, so a member
/// removed a moment later still misses it, and one added later doesn't
/// receive what came before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    /// These members' signed-in devices.
    Members(std::collections::BTreeSet<comvoip_core::keys::PublicKey>),
    /// These devices: a channel's readers.
    Devices(std::collections::BTreeSet<comvoip_core::keys::PublicKey>),
}

impl Outgoing {
    /// To each member of every community state given: an entry goes to
    /// the members before and after it, so a member it removes hears of it.
    pub fn to_members<'a>(
        states: impl IntoIterator<Item = &'a comvoip_core::community::Community>,
        event: pb::event::Event,
    ) -> Arc<Self> {
        let members = states
            .into_iter()
            .flat_map(|c| c.members.keys().copied())
            .collect();
        Self::new(event, Audience::Members(members))
    }

    /// To the devices `readers` entitles.
    pub fn to_readers(
        readers: &comvoip_core::encryption::Readers,
        event: pb::event::Event,
    ) -> Arc<Self> {
        Self::new(
            event,
            Audience::Devices(readers.devices.keys().copied().collect()),
        )
    }

    fn new(event: pb::event::Event, audience: Audience) -> Arc<Self> {
        let event = pb::Event { event: Some(event) };
        let frame = pb::ServerFrame {
            frame: Some(pb::server_frame::Frame::Event(event.clone())),
        }
        .encode_to_vec()
        .into();
        Arc::new(Self {
            event,
            audience,
            frame,
        })
    }

    pub fn reaches(
        &self,
        identity: &comvoip_core::keys::PublicKey,
        device: &comvoip_core::keys::PublicKey,
    ) -> bool {
        match &self.audience {
            Audience::Members(members) => members.contains(identity),
            Audience::Devices(devices) => devices.contains(device),
        }
    }
}

/// Events a connection may fall behind by before it is closed to catch up.
const EVENTS: usize = 1024;

/// Large replies at once: 16 of up to 16 MiB each.
const LARGE_REPLIES: usize = 16;
/// Large replies one member may have waiting or in flight, so no member
/// holds the server's whole allowance.
pub const LARGE_REPLIES_PER_MEMBER: usize = 2;

/// Everything a request handler reaches.
pub struct App {
    pub config: Config,
    pub pool: PgPool,
    pub community: CommunityService,
    pub delivery: crate::delivery::Delivery,
    /// Replies that may each approach the 16 MiB frame limit (commits,
    /// welcomes) being built or sent at once, server-wide.
    pub large_replies: Arc<tokio::sync::Semaphore>,
    /// Large replies each identity has waiting or in flight.
    pub large_by_member:
        std::sync::Mutex<std::collections::HashMap<comvoip_core::keys::PublicKey, usize>>,
    pub events: Arc<bus::Events>,
    /// Valkey, when several processes serve the community.
    pub bus: Option<Arc<bus::Bus>>,
    /// Signed-in connections to this process per identity, for presence.
    pub presence: std::sync::Mutex<std::collections::HashMap<comvoip_core::keys::PublicKey, usize>>,
    /// Sign-in attempts per client network (an IPv4 address or IPv6 /64):
    /// 10 a minute, 20 at once.
    pub auth_limits: Limiter<String>,
    pub accounts: Accounts,
}

/// A started server and, if no community was founded yet, the one-time
/// token that founds it.
pub struct Started {
    pub app: Arc<App>,
    pub claim_token: Option<String>,
}

impl Started {
    /// The link that finishes setting up a new server.
    pub fn claim_link(&self) -> Option<String> {
        self.claim_token
            .as_ref()
            .map(|t| format!("https://{}/claim#{}", self.app.config.domain, t))
    }
}

/// A fresh link that finishes setting up the server, replacing any
/// earlier one; `None` once the server is set up.
pub async fn new_claim_link(config: &Config) -> Result<Option<String>, ServerError> {
    let pool = db::connect(&config.database_url).await?;
    let community = CommunityService::load(pool, bus::Events::local(1)).await?;
    let token = community.new_claim_token().await?;
    Ok(token.map(|token| format!("https://{}/claim#{token}", config.domain)))
}

pub async fn start(config: Config) -> Result<Started, ServerError> {
    let pool = db::connect(&config.database_url).await?;
    start_with_pool(config, pool).await
}

pub async fn start_with_pool(config: Config, pool: PgPool) -> Result<Started, ServerError> {
    let (bus, events) = match &config.valkey_url {
        Some(url) => {
            // Processes that serve one community share its database, and
            // its name keeps communities sharing one Valkey apart.
            let database: String = sqlx::query_scalar("SELECT current_database()")
                .fetch_one(&pool)
                .await?;
            let prefix = format!("comvoip:{}:{database}:", config.domain);
            let (bus, events) = bus::Bus::connect(url, prefix, EVENTS)
                .await
                .map_err(|e| ServerError::Valkey(e.to_string()))?;
            (Some(bus), events)
        }
        None => (None, bus::Events::local(EVENTS)),
    };
    let community = CommunityService::load(pool.clone(), events.clone()).await?;
    let claim_token = if community.is_founded().await {
        None
    } else {
        community.new_claim_token().await?
    };
    let accounts = Accounts::load(&pool, &config.web_origin).await?;
    let delivery = crate::delivery::Delivery::new(pool.clone(), events.clone());
    let app = Arc::new(App {
        config,
        pool,
        community,
        delivery,
        large_replies: Arc::new(tokio::sync::Semaphore::new(LARGE_REPLIES)),
        large_by_member: std::sync::Mutex::new(std::collections::HashMap::new()),
        presence: std::sync::Mutex::new(std::collections::HashMap::new()),
        events,
        bus,
        auth_limits: Limiter::new(10.0 / 60.0, 20.0),
        accounts,
    });
    Ok(Started { app, claim_token })
}

pub fn router(app: Arc<App>) -> Router {
    let web = web::routes(&app.config);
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
        .route("/v1/account/me", get(account::me))
        .route("/v1/account/sign-out", post(account::sign_out))
        .route("/v1/account/vault", get(account::vault_list))
        .route("/v1/account/vault/{*item}", put(account::vault_put))
        .route(
            "/.well-known/comvoip/id/{name}",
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
        // Any other API path is a JSON 404, never the web app's page.
        .route("/v1/{*rest}", axum::routing::any(account::unknown_path))
        .with_state(app);
    match web {
        Some(web) => api.merge(web),
        None => api,
    }
}

async fn health(State(app): State<Arc<App>>) -> StatusCode {
    if app.bus.as_ref().is_some_and(|bus| bus.refusing()) {
        tracing::warn!("health check: cut off from the other processes through Valkey");
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    match sqlx::query("SELECT 1").execute(&app.pool).await {
        Ok(_) => StatusCode::OK,
        Err(e) => {
            tracing::warn!(error = %e, "health check: database unreachable");
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

/// Serves until the listener fails or `shutdown` completes, and runs the
/// hourly expiry of old network prefixes, sessions and ceremonies meanwhile.
pub async fn serve(
    listener: tokio::net::TcpListener,
    app: Arc<App>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let bus = bus::spawn(app.clone());
    let app_for_leave = app.clone();
    let expiring = app.clone();
    let expiry = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        loop {
            tick.tick().await;
            if let Err(e) = expiring.community.expire().await {
                tracing::warn!(error = %e, "expiring network prefixes failed; retrying in an hour");
            }
            if let Err(e) = account::expire(&expiring.pool).await {
                tracing::warn!(error = %e, "expiring account sessions failed; retrying in an hour");
            }
            if let Err(e) = expiring.delivery.expire(&expiring.community).await {
                tracing::warn!(error = %e, "expiring commits and messages failed; retrying in an hour");
            }
        }
    });
    let result = axum::serve(
        listener,
        router(app).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await;
    bus::leave(&app_for_leave).await;
    expiry.abort();
    for task in bus {
        task.abort();
    }
    result
}
