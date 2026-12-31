//! The link relay: carries the three messages that let a signed-in device
//! give a new device its account (`POST /v1/link`, then
//! `PUT`/`GET /v1/link/{id}/{1,2,3}`). The relay reads nothing it
//! carries: the first message is a public key, the others are sealed to
//! keys it never sees, and the person compares a code made from both
//! public keys, so a relay that swaps keys is caught (core `link`).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_proto::v1::ErrorCode;
use serde::{Deserialize, Serialize};

use crate::account::{Failure, decode_b64};
use crate::error::ServerError;
use crate::gateway::client_ip;
use crate::json::Json;
use crate::limits::{ClientLimiter, Places};
use crate::{App, community, random_bytes};

/// How long a relay lives from its making.
pub const LIFETIME: Duration = Duration::from_secs(5 * 60);
/// The largest message, decoded.
pub const MAX_MESSAGE: usize = 4096;
/// How long a GET waits for its message before answering 204.
pub const WAIT: Duration = Duration::from_secs(30);
/// How often a waiting GET looks again, for a message another process
/// stored: one stored here wakes it at once.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// Waiting GETs per client network, per client site, and per process: a
/// link has at most two devices waiting, each on its own message, and
/// linking is rare. A waiting GET looks once a second, in one short
/// transaction, so a full process runs about a thousand of those a
/// second; filling it takes 128 sites.
const WAITING_PER_NETWORK: usize = 4;
const WAITING_PER_SITE: usize = 8;
const WAITING: usize = 1024;

pub struct Relay {
    /// Relays made per client network: 30 an hour.
    by_client: ClientLimiter,
    /// Waiting GETs per client network, and in all.
    waiting: Arc<Places<String>>,
    /// Waiting GETs per client site (`community::site`).
    waiting_by_site: Arc<Places<String>>,
    /// Messages waited on: one GET each.
    waited: Arc<Places<(Vec<u8>, i16)>>,
    /// Woken as a message is stored here.
    stored: tokio::sync::Notify,
}

impl Default for Relay {
    fn default() -> Self {
        Self {
            by_client: ClientLimiter::new(30.0 / 3600.0, 10.0),
            waiting: Places::new(WAITING_PER_NETWORK, WAITING),
            waiting_by_site: Places::new(WAITING_PER_SITE, WAITING),
            waited: Places::new(1, WAITING),
            stored: tokio::sync::Notify::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Made {
    /// 16 random bytes, base64url: whoever holds it may use the relay.
    pub id: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Message {
    /// Up to 4 KiB, base64url. (`data`, as an error's body already has a
    /// `message`.)
    pub data: String,
}

fn gone() -> Failure {
    Failure::new(
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "This link has expired or was used. Start again on the new device.",
    )
}

fn slot_of(slot: &str) -> Result<i16, Failure> {
    match slot {
        "1" | "2" | "3" => Ok(slot.parse().expect("a digit")),
        _ => Err(Failure::new(
            StatusCode::NOT_FOUND,
            ErrorCode::NotFound,
            "No such message.",
        )),
    }
}

fn id_of(id: &str) -> Result<Vec<u8>, Failure> {
    let id = decode_b64(id)?;
    if id.len() == 16 { Ok(id) } else { Err(gone()) }
}

/// `POST /v1/link`: makes a relay, open to whoever holds its id.
pub async fn make(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Made>, Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    app.accounts
        .link
        .by_client
        .take(ip, Instant::now())
        .map_err(Failure::limited)?;
    let id: [u8; 16] = random_bytes();
    sqlx::query("INSERT INTO link_relays (id) VALUES ($1)")
        .bind(id.as_slice())
        .execute(&app.pool)
        .await?;
    Ok(Json(Made { id: B64.encode(id) }))
}

pub(crate) fn read_message(body: &Message) -> Result<Vec<u8>, Failure> {
    let message = decode_b64(&body.data)?;
    if message.len() > MAX_MESSAGE {
        return Err(Failure::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::TooLarge,
            "That message is too large.",
        ));
    }
    Ok(message)
}

/// `PUT /v1/link/{id}/{slot}`: stores message `slot`, once, after the one
/// before it.
pub async fn put(
    State(app): State<Arc<App>>,
    Path((id, slot)): Path<(String, String)>,
    Json(body): Json<Message>,
) -> Result<StatusCode, Failure> {
    let id = id_of(&id)?;
    let slot = slot_of(&slot)?;
    let message = read_message(&body)?;
    let mut tx = app.pool.begin().await?;
    // The relay's row orders writers to it.
    let live: Option<bool> = sqlx::query_scalar(
        "SELECT created_at > now() - make_interval(secs => $2)
         FROM link_relays WHERE id = $1 FOR UPDATE",
    )
    .bind(&id)
    .bind(LIFETIME.as_secs_f64())
    .fetch_optional(&mut *tx)
    .await?;
    if live != Some(true) {
        return Err(gone());
    }
    let held: Vec<i16> = sqlx::query_scalar("SELECT slot FROM link_messages WHERE id = $1")
        .bind(&id)
        .fetch_all(&mut *tx)
        .await?;
    if held.contains(&slot) || (slot > 1 && !held.contains(&(slot - 1))) {
        return Err(Failure::new(
            StatusCode::CONFLICT,
            ErrorCode::AlreadyDone,
            "That message was already sent, or comes out of turn. Start again on the new device.",
        ));
    }
    sqlx::query("INSERT INTO link_messages (id, slot, message) VALUES ($1, $2, $3)")
        .bind(&id)
        .bind(slot)
        .bind(&message)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    app.accounts.link.stored.notify_waiters();
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/link/{id}/{slot}`: message `slot`, given once; 204 when it
/// hasn't come within 30 seconds, so the device asks again.
pub async fn get(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((id, slot)): Path<(String, String)>,
) -> Result<Response, Failure> {
    let id = id_of(&id)?;
    let slot = slot_of(&slot)?;
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    let busy = || {
        Failure::new(
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::RateLimited,
            "Too many devices are waiting to link. Try again in a moment.",
        )
    };
    let _waiting = app
        .accounts
        .link
        .waiting
        .take(community::prefix(ip))
        .ok_or_else(busy)?;
    let _waiting_by_site = app
        .accounts
        .link
        .waiting_by_site
        .take(community::site(ip))
        .ok_or_else(busy)?;
    let _waited = app
        .accounts
        .link
        .waited
        .take((id.clone(), slot))
        .ok_or_else(busy)?;
    let until = tokio::time::Instant::now() + WAIT;
    loop {
        // Listening before looking, so a message stored between the two
        // still wakes it.
        let stored = app.accounts.link.stored.notified();
        tokio::pin!(stored);
        stored.as_mut().enable();
        match take(&app, &id, slot).await? {
            Taken::Message(message) => {
                return Ok(Json(Message {
                    data: B64.encode(message),
                })
                .into_response());
            }
            Taken::Gone => return Err(gone()),
            Taken::NotYet => {}
        }
        let now = tokio::time::Instant::now();
        if now >= until {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        tokio::select! {
            _ = stored => {}
            _ = tokio::time::sleep((until - now).min(LOOK_EVERY)) => {}
        }
    }
}

enum Taken {
    Message(Vec<u8>),
    NotYet,
    Gone,
}

async fn take(app: &App, id: &[u8], slot: i16) -> Result<Taken, ServerError> {
    let mut tx = app.pool.begin().await?;
    let live: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM link_relays WHERE id = $1
                        AND created_at > now() - make_interval(secs => $2))",
    )
    .bind(id)
    .bind(LIFETIME.as_secs_f64())
    .fetch_one(&mut *tx)
    .await?;
    if !live {
        return Ok(Taken::Gone);
    }
    let row: Option<(Option<Vec<u8>>,)> =
        sqlx::query_as("SELECT message FROM link_messages WHERE id = $1 AND slot = $2 FOR UPDATE")
            .bind(id)
            .bind(slot)
            .fetch_optional(&mut *tx)
            .await?;
    let taken = match row {
        None => Taken::NotYet,
        // Given once: a second reader finds it gone.
        Some((None,)) => Taken::Gone,
        Some((Some(message),)) => {
            sqlx::query("UPDATE link_messages SET message = NULL WHERE id = $1 AND slot = $2")
                .bind(id)
                .bind(slot)
                .execute(&mut *tx)
                .await?;
            Taken::Message(message)
        }
    };
    tx.commit().await?;
    Ok(taken)
}

/// Deletes relays past their lifetime, with their messages.
pub async fn expire(pool: &sqlx::PgPool) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM link_relays WHERE created_at <= now() - make_interval(secs => $1)")
        .bind(LIFETIME.as_secs_f64())
        .execute(pool)
        .await?;
    Ok(())
}
