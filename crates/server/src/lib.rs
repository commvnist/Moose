//! comvoipd: the ComVOIP server.
//!
//! Every server runs the same binary. It hosts one community, whose signed
//! log it checks with the shared core before storing, and serves the
//! gateway every device connects to.

pub mod account;
pub mod community;
pub mod config;
pub mod db;
pub mod error;
pub mod gateway;
pub mod identity;
pub mod limits;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use comvoip_proto::v1 as pb;
use sqlx::PgPool;
use tokio::sync::broadcast;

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

/// Everything a request handler reaches.
pub struct App {
    pub config: Config,
    pub pool: PgPool,
    pub community: CommunityService,
    pub events: broadcast::Sender<Arc<pb::Event>>,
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

pub async fn start(config: Config) -> Result<Started, ServerError> {
    let pool = db::connect(&config.database_url).await?;
    start_with_pool(config, pool).await
}

pub async fn start_with_pool(config: Config, pool: PgPool) -> Result<Started, ServerError> {
    let (events, _) = broadcast::channel(1024);
    let community = CommunityService::load(pool.clone(), events.clone()).await?;
    let claim_token = if community.is_founded().await {
        None
    } else {
        Some(community.new_claim_token().await?)
    };
    let accounts = Accounts::load(&pool, &config.web_origin).await?;
    let app = Arc::new(App {
        config,
        pool,
        community,
        events,
        auth_limits: Limiter::new(10.0 / 60.0, 20.0),
        accounts,
    });
    Ok(Started { app, claim_token })
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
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
            get(account::identity_document),
        )
        .with_state(app)
}

async fn health(State(app): State<Arc<App>>) -> StatusCode {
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
        }
    });
    let result = axum::serve(
        listener,
        router(app).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await;
    expiry.abort();
    result
}
