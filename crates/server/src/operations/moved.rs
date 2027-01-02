//! A server that goes on at another address: what the closed one says, and how
//! the new one shows that it is the same.
//!
//! The closed one (`moosed closed`) has no database and answers nothing but
//! where to, with what shows that the owner said so (`moosed where-to`, asked
//! before the database was stopped). What an app makes of it is in
//! `moose_log::community::address`.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use moose_log::community::address::answer_held;
use moose_proto::Message as _;
use moose_proto::v1 as pb;

use crate::App;
use crate::account::{Failure, limit};
use crate::community::CommunityService;
use crate::config::Config;
use crate::error::ServerError;

/// More than any [`pb::HoldsAsked`] takes.
pub const MOST_ASKED: usize = 512;

/// What a page of any origin is answered with.
const HEADERS: [(header::HeaderName, &str); 3] = [
    (header::CONTENT_TYPE, "application/x-protobuf"),
    (header::CACHE_CONTROL, "no-store"),
    (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
];

/// What this server is to answer once it is closed, where its owner named
/// another address.
pub async fn where_to(config: &Config) -> Result<Option<pb::Moved>, ServerError> {
    let pool = crate::db::open(config).await?;
    where_to_in(config, pool).await
}

/// [`where_to`], in the database `pool` leads to.
pub async fn where_to_in(
    config: &Config,
    pool: sqlx::PgPool,
) -> Result<Option<pb::Moved>, ServerError> {
    let (events, here) = (crate::events::Events::new(1), Some(config.domain.clone()));
    let community = CommunityService::load_space(pool.clone(), events, 0, None, here).await?;
    let state = community.held_state().await;
    let Some(state) = state.as_ref() else {
        return Ok(None);
    };
    // One that moved here before and stays names itself.
    let elsewhere = state.new_address.as_ref();
    if elsewhere.is_none_or(|at| at.address == config.domain.as_str()) {
        return Ok(None);
    }
    let rows: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT entry FROM governance_log WHERE space = 0 ORDER BY sequence")
            .fetch_all(&pool)
            .await?;
    let entries = rows.iter().map(|row| pb::Signed::decode(row.as_slice()));
    let entries = entries
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ServerError::Corrupt(e.to_string()))?;
    Ok(state.moved(&entries))
}

/// `POST /v1/holds`: whether this server's log has an entry, signed with its
/// key. Apps ask it from their page at the old address.
pub async fn holds(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Failure> {
    limit(&app, peer, &headers)?;
    let asked = pb::HoldsAsked::decode(body).map_err(|_| Failure::malformed())?;
    if asked.nonce.len() != 32 || asked.root_hash.len() != 32 || asked.hash.len() != 32 {
        return Err(Failure::malformed());
    }
    let held: bool = match i64::try_from(asked.sequence) {
        Ok(sequence) => {
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT FROM governance_log WHERE space = 0 AND sequence = $1 AND hash = $2)
                    AND EXISTS (SELECT FROM governance_log WHERE space = 0 AND sequence = 0 AND hash = $3)",
            )
            .bind(sequence)
            .bind(&asked.hash)
            .bind(&asked.root_hash)
            .fetch_one(&app.pool)
            .await?
        }
        Err(_) => false,
    };
    let answer = app
        .server
        .signs(|key| answer_held(key, app.config.domain.as_str(), asked, held));
    Ok((HEADERS, answer.encode_to_vec()).into_response())
}

/// All that a closed server serves: the page, which people's links and apps
/// open, and `moved` to whatever else it is asked: as a server in trouble
/// would, which costs an app nothing it has. Any other refusal could be taken
/// for a word about the account or about what waits to be sent.
pub fn closed(moved: Vec<u8>, web_dir: &Path, https: bool) -> Router {
    let moved = Bytes::from(moved);
    let says = |status: StatusCode| {
        let moved = moved.clone();
        any(move || async move { (status, HEADERS, moved) })
    };
    let closed = says(StatusCode::SERVICE_UNAVAILABLE);
    let router = Router::new()
        .route("/healthz", get(|| async { StatusCode::OK }))
        .route("/v1/moved", says(StatusCode::OK))
        .route("/v1/{*rest}", closed.clone())
        .route("/.well-known/moose/{*rest}", closed);
    match crate::web::routes_in(web_dir, https) {
        Some(web) => router.merge(web),
        None => router,
    }
}
