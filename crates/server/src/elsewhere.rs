//! What another server publishes of its people, read for an account here.
//!
//! Who sends a request, or shares a community with somebody, names a home of
//! their choosing. An app that asked that home itself would show it the
//! person's network address, though the person never chose to deal with it.
//! So the app asks its own home, and that server is asked from here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use moose_core::address::{self, Host};
use moose_proto::v1::ErrorCode;

use crate::App;
use crate::account::{Failure, no_such_thing, signed_in};
use crate::doors::Door;
use crate::limits::{Limiter, Places};

/// The whole read: less than the time an app gives its home.
const TIMEOUT: Duration = Duration::from_secs(8);
/// The header an app gives a private server's door in, where it has one.
const DOOR: &str = "moose-door-there";
/// An identity document and its signature.
const DOCUMENT_BYTES: usize = moose_core::identity::MAX_DOCUMENT_BYTES + 1024;

/// What accounts here may have read elsewhere, kept in memory per process.
pub struct Limits {
    /// By account: a large community's people at once, then two a second.
    by_account: Limiter<String>,
    waiting: Arc<Places<String>>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            by_account: Limiter::new(2.0, 600.0),
            waiting: Places::new(16, 256),
        }
    }
}

/// `GET /v1/account/elsewhere/{domain}/id/{name}` (session required): the
/// identity document `domain` publishes for `name`, unchecked, as the app
/// checks it.
pub async fn identity(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((domain, name)): Path<(String, String)>,
) -> Result<Response, Failure> {
    read(&app, &headers, &domain, "id", &name, DOCUMENT_BYTES).await
}

/// `GET /v1/account/elsewhere/{domain}/profile/{name}` (session required):
/// the sealed profile `domain` publishes for `name`.
pub async fn profile(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((domain, name)): Path<(String, String)>,
) -> Result<Response, Failure> {
    let most = crate::profile::MAX_PROFILE_BYTES;
    read(&app, &headers, &domain, "profile", &name, most).await
}

async fn read(
    app: &App,
    headers: &HeaderMap,
    domain: &str,
    what: &str,
    name: &str,
    most: usize,
) -> Result<Response, Failure> {
    let account = signed_in(&app.pool, headers).await?;
    let wrong = || Failure::bad_request("That isn't an address on another server.");
    let domain = Host::parse(domain).map_err(|_| wrong())?;
    if domain == app.config.domain {
        return Err(wrong());
    }
    // Only a name goes into the path.
    let name = address::parse_name(name).map_err(|_| wrong())?;
    app.elsewhere
        .by_account
        .take(&account, Instant::now())
        .map_err(Failure::limited)?;
    let _waits = app
        .elsewhere
        .waiting
        .take(account)
        .ok_or_else(|| Failure::limited(1))?;
    let away = || {
        Failure::new(
            StatusCode::BAD_GATEWAY,
            ErrorCode::Unavailable,
            &format!("{domain} can't be reached right now."),
        )
    };
    let path = format!("/.well-known/moose/{what}/{name}");
    let door = headers
        .get(DOOR)
        .and_then(|door| Door::parse(door.to_str().ok()?));
    let answer = app
        .peers
        .get_published(&domain, &path, door.as_ref(), TIMEOUT, most)
        .await
        // The cause names neither the server nor whom an account here looked
        // for, nor may the log.
        .map_err(|cause| away().because(&cause))?;
    match answer.map(|answer| (answer.status, answer.body)) {
        Some((StatusCode::OK, body)) => Ok((
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            body,
        )
            .into_response()),
        Some((StatusCode::NOT_FOUND, _)) => Ok(no_such_thing()),
        _ => Err(away()),
    }
}
