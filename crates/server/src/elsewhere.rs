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
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_identity::address::{self, Host};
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
const DOCUMENT_BYTES: usize = moose_identity::identity::MAX_DOCUMENT_BYTES + 1024;

/// A rotation statement and its signature.
const STATEMENT_BYTES: usize = 4096;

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

/// `GET /v1/account/elsewhere/{domain}/rotation/{key}` (session required):
/// the statement by which `domain` says the identity key `key` was replaced,
/// which the app checks; 204 where it has none.
pub async fn rotation(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path((domain, key)): Path<(String, String)>,
) -> Result<Response, Failure> {
    // Only a key goes into the path, spelled in the one way there is.
    let named = B64.decode(&key).is_ok_and(|k| k.len() == 32);
    if !named {
        return Err(Failure::bad_request("That isn't an identity key."));
    }
    let answer = read_path(&app, &headers, &domain, "rotation", &key, STATEMENT_BYTES).await?;
    Ok(answer.unwrap_or_else(|| StatusCode::NO_CONTENT.into_response()))
}

async fn read(
    app: &App,
    headers: &HeaderMap,
    domain: &str,
    what: &str,
    name: &str,
    most: usize,
) -> Result<Response, Failure> {
    // Only a name goes into the path.
    let name = address::parse_name(name).map_err(|_| not_there())?;
    let answer = read_path(app, headers, domain, what, &name, most).await?;
    Ok(answer.unwrap_or_else(no_such_thing))
}

fn not_there() -> Failure {
    Failure::bad_request("That isn't an address on another server.")
}

/// What `domain` publishes at `what/part`, for whoever is signed in; `None`
/// where it says there is nothing.
async fn read_path(
    app: &App,
    headers: &HeaderMap,
    domain: &str,
    what: &str,
    part: &str,
    most: usize,
) -> Result<Option<Response>, Failure> {
    let account = signed_in(&app.pool, headers).await?;
    let domain = Host::parse(domain).map_err(|_| not_there())?;
    if domain == app.config.domain {
        return Err(not_there());
    }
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
    let path = format!("/.well-known/moose/{what}/{part}");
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
        Some((StatusCode::OK, body)) => Ok(Some(
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "application/octet-stream"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                body,
            )
                .into_response(),
        )),
        Some((StatusCode::NOT_FOUND, _)) => Ok(None),
        _ => Err(away()),
    }
}
