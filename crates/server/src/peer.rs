//! Requests between servers: signing the ones this server makes, and
//! checking the ones it answers.
//!
//! A request carries `ComVOIP-Peer: {from} {time} {signature}`, the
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
//! 5. about a space whose log names `from` in a role here
//!    (`PEER_NOT_NAMED`, also for a space that isn't here, so a peer
//!    learns nothing of spaces it has no part in).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use comvoip_core::address::Host;
use comvoip_core::keys::{PublicKey, Purpose};
use comvoip_proto::Message as _;
use comvoip_proto::v1::{self as pb, ErrorCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::account::Failure;
use crate::community::CommunityService;
use crate::gateway::{client_ip, now_seconds};
use crate::{App, community};

/// The header a server's request is signed in.
pub const HEADER: &str = "comvoip-peer";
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

/// The `ComVOIP-Peer` header value for this server's request to `to`.
pub fn sign(app: &App, to: &Host, method: &str, path: &str, body: &[u8], time: u64) -> String {
    let from = &app.config.domain;
    let signed = app.server.sign(
        Purpose::PeerRequest,
        request_body(from, to, method, path, body, time),
    );
    format!("{from} {time} {}", B64.encode(&signed.signature))
}

fn refused(status: StatusCode, code: ErrorCode, message: &str, cause: &str) -> Failure {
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
    let malformed =
        || Failure::bad_request("A server's request carried no valid ComVOIP-Peer header.");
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
    let signed = pb::Signed {
        body: request_body(&from, &app.config.domain, method, path, body, time),
        signature,
    };
    let verifies = |key: PublicKey| key.verify(Purpose::PeerRequest, &signed).is_ok();
    let key = app
        .peers
        .key(&from, false)
        .await
        .map_err(|e| unknown(&e.to_string()))?;
    if !verifies(key) {
        // Its key may have changed since its card was read.
        let again = app
            .peers
            .key(&from, true)
            .await
            .map_err(|e| unknown(&e.to_string()))?;
        if !verifies(again) {
            return Err(unknown("a peer request its sender's key didn't sign"));
        }
    }
    app.peer_limits
        .take(&from, Instant::now())
        .map_err(Failure::limited)?;
    Ok(from)
}

/// The space `space` if it is here and its log names `peer` in a role:
/// the home of one of its members.
pub async fn space_naming(
    app: &App,
    space: u64,
    peer: &Host,
) -> Result<Arc<CommunityService>, Failure> {
    let service = app
        .spaces
        .get(space)
        .await
        .map_err(Failure::from)?
        .ok_or_else(|| not_named("no such space"))?;
    if !service.is_member_home(peer).await {
        return Err(not_named("a space whose log doesn't name the peer"));
    }
    Ok(service)
}

/// A protobuf answer, which a repeat of the request gets again unchanged.
fn answer(message: impl comvoip_proto::Message) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/x-protobuf"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        message.encode_to_vec(),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct After {
    after: Option<u64>,
}

/// `GET /v1/peer/spaces/{space}/log?after={sequence}`: up to 500 entries
/// after `sequence` (from the founding entry without it), the head, and
/// each signer's latest attestation.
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
    let service = space_naming(&app, space, &peer).await?;
    let first = after.after.map_or(0, |a| a.saturating_add(1));
    let (entries, head) = service.stored_entries(first, LOG_PAGE).await?;
    let attestations = service.stored_attestations().await?;
    Ok(answer(pb::PeerLog {
        entries,
        head,
        attestations,
    }))
}

/// Why a pull from another server failed.
#[derive(Debug, thiserror::Error)]
pub enum PullError {
    /// It didn't answer, or answered something unreadable: tried again.
    #[error("{0}")]
    Unreachable(String),
    /// It answered with a refusal.
    #[error("{domain} refused: {code} {message}")]
    Refused {
        domain: String,
        code: String,
        message: String,
    },
}

/// `GET path` at `domain`, signed by this server, decoded as `T`; within
/// `timeout`, and refused past `max_bytes`.
pub async fn pull<T: comvoip_proto::Message + Default>(
    app: &App,
    domain: &Host,
    path: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<T, PullError> {
    let signature = sign(app, domain, "GET", path, &[], now_seconds());
    let (status, body) = app
        .peers
        .get(domain, path, &signature, timeout, max_bytes)
        .await
        .map_err(PullError::Unreachable)?;
    if status != reqwest::StatusCode::OK {
        let refusal: Option<crate::account::ErrorBody> = serde_json::from_slice(&body).ok();
        return Err(match refusal {
            Some(r) => PullError::Refused {
                domain: domain.to_string(),
                code: r.code,
                message: r.message,
            },
            None => PullError::Unreachable(format!("{domain}{path} answered {status}")),
        });
    }
    T::decode(body.as_slice()).map_err(|e| PullError::Unreachable(format!("{domain}{path}: {e}")))
}
