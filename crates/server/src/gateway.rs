//! The gateway: one WebSocket per device, carrying protobuf frames.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::Response;
use comvoip_proto::Message;
use comvoip_proto::v1::{self as pb, ErrorCode, client_frame::Request, response::Result as Reply};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::broadcast;

use crate::App;
use crate::community::{Failure, prefix};
use crate::error::ApiError;
use crate::identity::{self, LoginError, Session};
use crate::limits::Bucket;
use crate::random_bytes;

pub const MAX_FRAME_BYTES: usize = 256 * 1024;
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);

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
    ws.max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            if let Err(reason) = run(app, socket, ip).await {
                tracing::debug!(%ip, reason, "gateway connection closed");
            }
        })
}

fn frame(f: pb::server_frame::Frame) -> WsMessage {
    WsMessage::Binary(pb::ServerFrame { frame: Some(f) }.encode_to_vec().into())
}

fn reply(request_id: u64, result: Reply) -> WsMessage {
    frame(pb::server_frame::Frame::Response(pb::Response {
        request_id,
        result: Some(result),
    }))
}

fn error_reply(request_id: u64, error: &ApiError, cause: &str) -> WsMessage {
    reply(request_id, Reply::Error(error.to_proto(cause)))
}

fn failure_reply(request_id: u64, failure: Failure) -> WsMessage {
    match failure {
        Failure::Refused(e) => error_reply(request_id, &e, "refused"),
        Failure::Server(e) => error_reply(request_id, &ApiError::internal(), &e.to_string()),
    }
}

async fn run(app: Arc<App>, socket: WebSocket, ip: IpAddr) -> Result<(), &'static str> {
    let (mut tx, mut rx) = socket.split();
    let nonce: [u8; 32] = random_bytes();
    let challenge = pb::Challenge {
        nonce: nonce.to_vec(),
        server_name: app.config.domain.to_string(),
    };
    tx.send(frame(pb::server_frame::Frame::Challenge(challenge)))
        .await
        .map_err(|_| "send failed")?;

    // Authentication.
    let first = tokio::time::timeout(AUTH_TIMEOUT, next_frame(&mut rx))
        .await
        .map_err(|_| "no auth in time")??;
    let request_id = first.request_id;
    let Some(Request::Auth(auth)) = first.request else {
        let e = ApiError::new(ErrorCode::NotAuthenticated, "Sign in first.");
        let _ = tx
            .send(error_reply(request_id, &e, "request before auth"))
            .await;
        return Err("request before auth");
    };
    if let Err(wait) = app.auth_limits.take(&prefix(ip), Instant::now()) {
        let e = ApiError::new(
            ErrorCode::RateLimited,
            format!("Slow down. Try again in {wait} seconds."),
        );
        let _ = tx.send(error_reply(request_id, &e, "auth rate")).await;
        return Err("auth rate limited");
    }
    let known = match auth
        .identity_document
        .as_ref()
        .and_then(|d| comvoip_core::identity::verify_document(d).ok())
    {
        Some(d) => app.community.member_identity(&d.identity_key).await,
        None => None,
    };
    let session = match identity::login(
        &app.pool,
        &app.config.domain.to_string(),
        &nonce,
        &auth,
        known,
    )
    .await
    {
        Ok(session) => session,
        Err(LoginError::Api(e)) => {
            let _ = tx.send(error_reply(request_id, &e, "login refused")).await;
            return Err("login refused");
        }
        Err(LoginError::Server(e)) => {
            let _ = tx
                .send(error_reply(
                    request_id,
                    &ApiError::internal(),
                    &e.to_string(),
                ))
                .await;
            return Err("login failed");
        }
    };
    if app.community.is_banned(&session.identity).await {
        let _ = tx
            .send(error_reply(request_id, &ApiError::banned(), "banned login"))
            .await;
        return Err("banned");
    }
    if let Err(e) = app.community.seen(&session.identity, ip).await {
        tracing::warn!(error = %e, "could not record presence");
    }
    let session_id: [u8; 16] = random_bytes();
    // Subscribed before the head is read, so no entry falls between them; an
    // entry seen both in the head and as an event is harmless.
    let mut events = app.events.subscribe();
    let ready = pb::Ready {
        session: session_id.to_vec(),
        member: app.community.is_member(&session.identity).await,
        head: app.community.head().await,
        needs_founding: !app.community.is_founded().await,
    };
    tx.send(reply(request_id, Reply::Ready(ready)))
        .await
        .map_err(|_| "send failed")?;

    // Requests and events. Any frame from the client, a ping included,
    // keeps the connection open for another idle timeout (120 seconds;
    // browsers, which cannot send pings, send GetHead every 60 seconds).
    let idle_timeout = app.config.idle_timeout;
    let mut limit = Bucket::new(20.0, 60.0);
    let idle = tokio::time::sleep(idle_timeout);
    tokio::pin!(idle);
    loop {
        tokio::select! {
            incoming = next_message(&mut rx) => {
                idle.as_mut().reset(tokio::time::Instant::now() + idle_timeout);
                let Some(request) = incoming? else { continue };
                let response = respond(&app, &session, ip, &mut limit, request).await;
                tx.send(response).await.map_err(|_| "send failed")?;
            }
            event = events.recv() => {
                match event {
                    Ok(event) => {
                        if app.community.is_member(&session.identity).await {
                            let event = frame(pb::server_frame::Frame::Event((*event).clone()));
                            tx.send(event).await.map_err(|_| "send failed")?;
                        }
                    }
                    // A client that fell behind reconnects and catches up from the log.
                    Err(broadcast::error::RecvError::Lagged(_)) => return Err("fell behind"),
                    Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
                }
            }
            () = &mut idle => {
                let _ = tx.send(WsMessage::Close(None)).await;
                return Err("idle");
            }
        }
    }
}

async fn respond(
    app: &App,
    session: &Session,
    ip: IpAddr,
    limit: &mut Bucket,
    request: pb::ClientFrame,
) -> WsMessage {
    let id = request.request_id;
    match limit.take(Instant::now()) {
        Err(wait) => {
            let message = format!("Slow down. Try again in {wait} seconds.");
            error_reply(
                id,
                &ApiError::new(ErrorCode::RateLimited, message),
                "request rate",
            )
        }
        Ok(()) => handle(app, session, ip, id, request.request).await,
    }
}

/// The next client message: a frame, or `None` for a ping or pong (axum
/// answers pings itself).
async fn next_message(
    rx: &mut futures_util::stream::SplitStream<WebSocket>,
) -> Result<Option<pb::ClientFrame>, &'static str> {
    match rx.next().await {
        None => Err("closed"),
        Some(Err(_)) => Err("read failed"),
        Some(Ok(WsMessage::Binary(bytes))) => pb::ClientFrame::decode(bytes.as_ref())
            .map(Some)
            .map_err(|_| "undecodable frame"),
        Some(Ok(WsMessage::Close(_))) => Err("closed"),
        Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => Ok(None),
        Some(Ok(WsMessage::Text(_))) => Err("text frame"),
    }
}

/// The next client frame, skipping pings and pongs.
async fn next_frame(
    rx: &mut futures_util::stream::SplitStream<WebSocket>,
) -> Result<pb::ClientFrame, &'static str> {
    loop {
        if let Some(frame) = next_message(rx).await? {
            return Ok(frame);
        }
    }
}

async fn handle(
    app: &App,
    session: &Session,
    ip: IpAddr,
    id: u64,
    request: Option<Request>,
) -> WsMessage {
    let Some(request) = request else {
        return error_reply(id, &ApiError::malformed(), "empty request");
    };
    match request {
        Request::Auth(_) => error_reply(
            id,
            &ApiError::new(
                ErrorCode::Malformed,
                "This connection is already signed in.",
            ),
            "second auth",
        ),
        Request::GetHead(_) => match app.community.head().await {
            Some(head) => reply(id, Reply::Head(head)),
            None => reply(id, Reply::Head(pb::Head::default())),
        },
        Request::PreviewInvite(p) => match app
            .community
            .preview_invite(&p.code_hash, now_seconds())
            .await
        {
            Ok(preview) => reply(id, Reply::InvitePreview(preview)),
            Err(e) => error_reply(id, &e, "preview"),
        },
        Request::GetEntries(g) => {
            match app
                .community
                .entries(&session.identity, g.after, g.from_start, g.limit)
                .await
            {
                Ok(entries) => reply(id, Reply::Entries(entries)),
                Err(f) => failure_reply(id, f),
            }
        }
        Request::SubmitEntry(s) => {
            let Some(entry) = s.entry else {
                return error_reply(id, &ApiError::malformed(), "no entry");
            };
            match app
                .community
                .submit(
                    &session.identity,
                    &entry,
                    &s.claim_token,
                    s.relay.as_ref(),
                    ip,
                    now_seconds(),
                )
                .await
            {
                Ok(accepted) => reply(id, Reply::EntryAccepted(accepted)),
                Err(f) => failure_reply(id, f),
            }
        }
        Request::Attest(a) => {
            let Some(attestation) = a.attestation else {
                return error_reply(id, &ApiError::malformed(), "no attestation");
            };
            match app.community.attest(&session.identity, &attestation).await {
                Ok(()) => reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => failure_reply(id, f),
            }
        }
        Request::PublishIdentity(u) => {
            let Some(document) = u.identity_document else {
                return error_reply(id, &ApiError::malformed(), "no document");
            };
            // Only a member's document reaches other members.
            let Some(known) = app.community.member_identity(&session.identity).await else {
                return error_reply(id, &ApiError::not_a_member(), "publish by non-member");
            };
            match identity::publish(&app.pool, &session.identity, &document, known).await {
                Ok(Some(newest)) => {
                    let event = pb::Event {
                        event: Some(pb::event::Event::IdentityUpdated(newest)),
                    };
                    let _ = app.events.send(Arc::new(event));
                    reply(id, Reply::Ok(pb::Empty {}))
                }
                Ok(None) => reply(id, Reply::Ok(pb::Empty {})),
                Err(LoginError::Api(e)) => error_reply(id, &e, "document refused"),
                Err(LoginError::Server(e)) => {
                    error_reply(id, &ApiError::internal(), &e.to_string())
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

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
}
