//! The door that requests without a session come in by.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use moose_log::wait;
use moose_proto::Message;
use moose_proto::v1::response::Result as Reply;
use moose_proto::v1::{self as pb, ErrorCode};

use super::uploader_of;
use crate::App;
use crate::error::ApiError;
use crate::gateway::{To, client_ip, now_seconds};
use crate::media::sets;

/// The largest sealed request body: a message at its limit with its
/// tokens and secrets.
pub const MAX_BODY_BYTES: usize = crate::delivery::MAX_ENVELOPE_BYTES + 16 * 1024;
/// `POST /v1/sealed`: one encoded `ClientFrame` in the community (`SendMessage`,
/// `CreateUpload`, `RemoveUpload`, `GetHistory`, `GetKeyLinks`, `OpenSet`,
/// `GetSets`, `DropSet`, `SubmitReport`, `GetProfiles` or `WakeTags`) paid with
/// tokens or a pass,
/// answered with an encoded `ServerFrame` holding its `Response`, from the app
/// at any origin. Of its headers only the network it came from is looked at,
/// for the limits: no cookie and no session, should an app send one.
pub async fn post(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    let mut to = To(0);
    let frame = pb::ClientFrame::decode(body);
    use pb::client_frame::Request;
    // What shows a pass, which has a limit of its own.
    let reads = frame.as_ref().is_ok_and(|f| match &f.request {
        Some(
            Request::GetHistory(_)
            | Request::GetKeyLinks(_)
            | Request::GetSets(_)
            | Request::DropSet(_)
            | Request::GetProfiles(_),
        ) => true,
        Some(Request::CreateUpload(c)) => !c.set.is_empty(),
        _ => false,
    });
    let limits = if reads {
        &app.tokens.reading
    } else {
        &app.tokens.limits
    };
    if let Err(wait) = limits.take(ip, Instant::now()) {
        return answer(to.error(
            0,
            &ApiError::new(
                ErrorCode::RateLimited,
                format!("Slow down. Try again {}.", wait::after(wait)),
            ),
            "sealed requests",
        ));
    }
    let Ok(frame) = frame else {
        return answer(to.error(0, &ApiError::malformed(), "sealed frame"));
    };
    // A count would tell which requests come from one device.
    if frame.request_id != 0 {
        return answer(to.error(0, &ApiError::malformed(), "a sealed frame with a number"));
    }
    let id = 0;
    to = To(frame.space);
    // Nobody signed in asks: whether a conversation is here isn't told.
    if frame.space != 0 {
        return answer(to.error(id, &ApiError::malformed(), "sealed outside the community"));
    }
    let community = &*app.community;
    let now = now_seconds();
    let reply = match frame.request {
        Some(Request::SendMessage(m)) => {
            match app
                .delivery
                .send(
                    community,
                    crate::delivery::Sender::Sealed(&app.tokens),
                    &m,
                    now,
                )
                .await
            {
                Ok(accepted) => {
                    app.missed.stored(accepted.server_time);
                    to.reply(id, Reply::MessageAccepted(accepted))
                }
                Err(f) => to.failure(id, f),
            }
        }
        Some(Request::OpenSet(o)) => match sets::open(&app, community, &o, now).await {
            Ok(opened) => to.reply(id, Reply::SetOpened(opened)),
            Err(f) => to.failure(id, f),
        },
        Some(Request::GetSets(g)) => match sets::unfinished(&app, community, &g, now).await {
            Ok(found) => to.reply(id, Reply::Sets(found)),
            Err(f) => to.failure(id, f),
        },
        Some(Request::DropSet(d)) => match sets::drop_set(&app, community, &d, now).await {
            Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
            Err(f) => to.failure(id, f),
        },
        Some(Request::CreateUpload(c)) if !c.set.is_empty() => {
            match sets::upload(&app, community, &c, now).await {
                Ok(ready) => to.reply(id, Reply::UploadReady(ready)),
                Err(f) => to.failure(id, f),
            }
        }
        Some(Request::CreateUpload(c)) => {
            match app
                .media
                .create(
                    &app,
                    community,
                    crate::media::Uploader::Sealed(&app.tokens),
                    true,
                    &c,
                    now,
                )
                .await
            {
                Ok(ready) => to.reply(id, Reply::UploadReady(ready)),
                Err(f) => to.failure(id, f),
            }
        }
        Some(Request::RemoveUpload(r)) => match uploader_of(&r.attach_secret) {
            Err(e) => to.error(id, &e, "attach secret"),
            Ok(uploader) => match app
                .media
                .remove(&crate::uploaders::Marks::sealed(uploader), &r)
                .await
            {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            },
        },
        Some(Request::GetHistory(h)) => {
            match super::pass::history(&app, community, &h, now).await {
                Ok(messages) => to.reply(id, Reply::Messages(messages)),
                Err(f) => to.failure(id, f),
            }
        }
        Some(Request::GetKeyLinks(g)) => match super::pass::links(&app, community, &g, now).await {
            Ok(links) => to.reply(id, Reply::KeyLinks(links)),
            Err(f) => to.failure(id, f),
        },
        Some(Request::WakeTags(w)) => {
            let asker = crate::tags::Asker::Sealed(&app.tokens);
            match crate::tags::wake(&app, community, asker, &w, now).await {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        Some(Request::GetProfiles(g)) => {
            match super::pass::profiles(&app, community, &g, now).await {
                Ok(profiles) => to.reply(id, Reply::Profiles(profiles)),
                Err(f) => to.failure(id, f),
            }
        }
        Some(Request::SubmitReport(r)) => {
            match app.reports.submit(&app.tokens, community, &r, now).await {
                Ok(()) => to.reply(id, Reply::Ok(pb::Empty {})),
                Err(f) => to.failure(id, f),
            }
        }
        _ => to.error(id, &ApiError::malformed(), "not a sealed request"),
    };
    answer(reply)
}

fn answer(message: axum::extract::ws::Message) -> Response {
    let axum::extract::ws::Message::Binary(bytes) = message else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/x-protobuf"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response()
}
