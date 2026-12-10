//! Home inboxes: friend requests, their answers and invitations to
//! conversations, posted by anyone's app and fetched by the recipient's
//! devices; the identities each user lets send more than requests; and
//! each user's settings.
//!
//! JSON over HTTPS. Binary fields are unpadded base64url. The server
//! checks who sent an item, that it is for the named account and recent;
//! the recipient's app checks the sender's address against the sender's
//! home before showing it.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use comvoip_core::address;
use comvoip_core::inbox::{Kind, open_item};
use comvoip_core::keys::PublicKey;
use comvoip_proto::Message;
use comvoip_proto::v1::{self as pb, ErrorCode, Signed};
use serde::{Deserialize, Serialize};

use crate::account::{Failure, decode_b64, signed_in};
use crate::error::ServerError;
use crate::gateway::{client_ip, now_seconds};
use crate::limits::Limiter;
use crate::{App, Outgoing, community};

/// How far an item's time may stand from the server's clock.
const CLOCK_SKEW_SECONDS: u64 = 300;
/// Items waiting for one recipient from one sender.
pub const WAITING_PER_SENDER: i64 = 5;
/// Items waiting for one recipient.
pub const WAITING_PER_RECIPIENT: i64 = 500;
/// How long an item is kept, read or not, so a retry is stored once.
const KEEP_DAYS: i32 = 30;
/// How long an identity asked by a request may answer it: the request's
/// 7 days of retries, the item's 30 days in the inbox, the answer's 7.
pub const ASKED_DAYS: i32 = 44;
/// The largest post: an item in base64 inside JSON.
pub const MAX_POST_BYTES: usize = comvoip_core::inbox::MAX_ITEM_BYTES * 3 / 2;
/// Contacts one account may keep.
const MAX_CONTACTS: i64 = 10_000;

/// Posting limits, kept in memory per process.
pub struct Limits {
    /// Items per sender identity: 30 an hour.
    by_sender: Limiter<PublicKey>,
    /// Items per client network: 60 an hour.
    by_network: Limiter<String>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            by_sender: Limiter::new(30.0 / 3600.0, 30.0),
            by_network: Limiter::new(60.0 / 3600.0, 60.0),
        }
    }
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Posted {
    /// An encoded `Signed` whose body is an `InboxItem`.
    pub item: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Waiting {
    /// The server's number for the item, to delete it by.
    pub id: i64,
    pub item: String,
    /// Unix seconds.
    pub received_at: i64,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Inbox {
    pub items: Vec<Waiting>,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Contact {
    /// True for a friend, kept until removed; false for someone asked,
    /// kept 44 days from the first ask.
    pub friend: bool,
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FriendRequests {
    Everyone,
    Nobody,
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
pub struct Settings {
    pub friend_requests: FriendRequests,
    pub dms_at_home: bool,
}

fn refused(code: ErrorCode, message: &str) -> Failure {
    let status = match code {
        ErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        ErrorCode::NotPermitted => StatusCode::FORBIDDEN,
        _ => StatusCode::BAD_REQUEST,
    };
    Failure::new(status, code, message)
}

/// `POST /v1/inbox/{name}`, from any origin: stores a signed item for
/// the account `name`, once per (sender, item id).
pub async fn post(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(body): Json<Posted>,
) -> Result<StatusCode, Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    app.inbox
        .by_network
        .take(&community::prefix(ip), Instant::now())
        .map_err(Failure::limited)?;
    let signed = Signed::decode(decode_b64(&body.item)?.as_slice())
        .map_err(|_| Failure::bad_request("That isn't an inbox item."))?;
    let item = open_item(&signed).map_err(|e| match e {
        comvoip_core::inbox::InboxError::TooLarge => {
            refused(ErrorCode::TooLarge, "That item is too large.")
        }
        comvoip_core::inbox::InboxError::Signature(_)
        | comvoip_core::inbox::InboxError::Document(_) => refused(
            ErrorCode::BadSignature,
            "That item isn't signed by the identity it names.",
        ),
        comvoip_core::inbox::InboxError::Malformed => {
            Failure::bad_request("That isn't an inbox item.")
        }
    })?;
    if now_seconds().abs_diff(item.sent_at) > CLOCK_SKEW_SECONDS {
        return Err(refused(
            ErrorCode::Clock,
            "Your device's clock is off. Set it to the right time, then try again.",
        ));
    }
    let not_here = || {
        refused(
            ErrorCode::NotFound,
            "No one by that name has an account here.",
        )
    };
    let name = address::parse_name(&name).map_err(|_| not_here())?;
    let sender = item.sender_key();
    app.inbox
        .by_sender
        .take(&sender, Instant::now())
        .map_err(Failure::limited)?;

    let mut tx = app.pool.begin().await?;
    // One post per recipient at a time, so the counts below hold.
    let recipient: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1 FOR UPDATE")
            .bind(&name)
            .fetch_optional(&mut *tx)
            .await?;
    let recipient = recipient.ok_or_else(not_here)?;
    if sender == item.recipient {
        return Err(Failure::bad_request("You can't send this to yourself."));
    }
    if recipient.as_slice() != item.recipient.as_bytes() {
        return Err(refused(
            ErrorCode::NotPermitted,
            "That item is for someone else.",
        ));
    }
    let repeat: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM inbox_items WHERE recipient = $1 AND sender = $2 AND item_id = $3)",
    )
    .bind(&name)
    .bind(sender.as_bytes().as_slice())
    .bind(item.id.as_slice())
    .fetch_one(&mut *tx)
    .await?;
    if repeat {
        return Ok(StatusCode::NO_CONTENT);
    }
    let contact: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM inbox_contacts
         WHERE name = $1 AND identity = $2 AND (until IS NULL OR until > now()))",
    )
    .bind(&name)
    .bind(sender.as_bytes().as_slice())
    .fetch_one(&mut *tx)
    .await?;
    match item.kind {
        Kind::FriendRequest { .. } if !contact => {
            let nobody: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM account_settings WHERE name = $1 AND friend_requests = 'nobody')",
            )
            .bind(&name)
            .fetch_one(&mut *tx)
            .await?;
            if nobody {
                return Err(refused(
                    ErrorCode::NotPermitted,
                    "They aren't accepting friend requests.",
                ));
            }
        }
        Kind::FriendAccept { .. } | Kind::ConversationInvite { .. } if !contact => {
            return Err(refused(
                ErrorCode::NotPermitted,
                "They haven't asked to hear from you. Send a friend request instead.",
            ));
        }
        _ => {}
    }
    let (from_sender, all): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE sender = $2), count(*)
         FROM inbox_items WHERE recipient = $1 AND NOT deleted",
    )
    .bind(&name)
    .bind(sender.as_bytes().as_slice())
    .fetch_one(&mut *tx)
    .await?;
    if from_sender >= WAITING_PER_SENDER {
        return Err(refused(
            ErrorCode::RateLimited,
            "They have several of your messages waiting already. Try again once they've seen them.",
        ));
    }
    if all >= WAITING_PER_RECIPIENT {
        return Err(refused(
            ErrorCode::RateLimited,
            "Their inbox is full. Try again later.",
        ));
    }
    sqlx::query(
        "INSERT INTO inbox_items (recipient, sender, item_id, item) VALUES ($1, $2, $3, $4)",
    )
    .bind(&name)
    .bind(sender.as_bytes().as_slice())
    .bind(item.id.as_slice())
    .bind(signed.encode_to_vec())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let _ = app.events.send(Outgoing::to_identity(
        item.recipient,
        pb::event::Event::InboxChanged(pb::InboxChanged {}),
    ));
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/inbox`: the signed-in account's waiting items, oldest first.
pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Inbox>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let rows: Vec<(i64, Vec<u8>, i64)> = sqlx::query_as(
        "SELECT id, item, extract(epoch FROM received_at)::bigint FROM inbox_items
         WHERE recipient = $1 AND NOT deleted ORDER BY id LIMIT $2",
    )
    .bind(&name)
    .bind(WAITING_PER_RECIPIENT)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(Inbox {
        items: rows
            .into_iter()
            .map(|(id, item, received_at)| Waiting {
                id,
                item: B64.encode(item),
                received_at,
            })
            .collect(),
    }))
}

/// `DELETE /v1/inbox/{id}`: the item is handled. Its record stays 30 days
/// from arrival, without the item, so a retry isn't stored again.
pub async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    sqlx::query(
        "UPDATE inbox_items SET deleted = true, item = NULL WHERE id = $1 AND recipient = $2",
    )
    .bind(id)
    .bind(&name)
    .execute(&app.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn contact_key(identity: &str) -> Result<Vec<u8>, Failure> {
    let key = decode_b64(identity)?;
    PublicKey::from_bytes(&key).map_err(|_| Failure::bad_request("That isn't an identity key."))?;
    Ok(key)
}

/// `PUT /v1/inbox/contacts/{identity}`: lets `identity` send this account
/// accepts and invites: for good as a friend, else for 44 days from the
/// first ask. A friend stays a friend when asked again.
pub async fn put_contact(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(identity): Path<String>,
    Json(body): Json<Contact>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let key = contact_key(&identity)?;
    let mut tx = app.pool.begin().await?;
    sqlx::query("SELECT 1 FROM home_accounts WHERE name = $1 FOR UPDATE")
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM inbox_contacts WHERE name = $1")
        .bind(&name)
        .fetch_one(&mut *tx)
        .await?;
    if kept >= MAX_CONTACTS {
        return Err(refused(
            ErrorCode::RateLimited,
            "You've reached the most friends and requests an account keeps. Remove some, then try again.",
        ));
    }
    let query = if body.friend {
        "INSERT INTO inbox_contacts (name, identity, until) VALUES ($1, $2, NULL)
         ON CONFLICT (name, identity) DO UPDATE SET until = NULL"
    } else {
        // A lapsed ask starts again; a live one or a friend is kept.
        "INSERT INTO inbox_contacts (name, identity, until)
         VALUES ($1, $2, now() + make_interval(days => $3))
         ON CONFLICT (name, identity) DO UPDATE SET until = EXCLUDED.until
         WHERE inbox_contacts.until IS NOT NULL AND inbox_contacts.until <= now()"
    };
    sqlx::query(query)
        .bind(&name)
        .bind(&key)
        .bind(ASKED_DAYS)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/inbox/contacts/{identity}`: unfriended, or the ask withdrawn.
pub async fn delete_contact(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(identity): Path<String>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let key = contact_key(&identity)?;
    sqlx::query("DELETE FROM inbox_contacts WHERE name = $1 AND identity = $2")
        .bind(&name)
        .bind(&key)
        .execute(&app.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/account/settings`.
pub async fn settings(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Settings>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let row: Option<(String, bool)> =
        sqlx::query_as("SELECT friend_requests, dms_at_home FROM account_settings WHERE name = $1")
            .bind(&name)
            .fetch_optional(&app.pool)
            .await?;
    let (friend_requests, dms_at_home) = row.unwrap_or(("everyone".into(), false));
    Ok(Json(Settings {
        friend_requests: if friend_requests == "nobody" {
            FriendRequests::Nobody
        } else {
            FriendRequests::Everyone
        },
        dms_at_home,
    }))
}

/// `PUT /v1/account/settings`.
pub async fn put_settings(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Settings>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let friend_requests = match body.friend_requests {
        FriendRequests::Everyone => "everyone",
        FriendRequests::Nobody => "nobody",
    };
    sqlx::query(
        "INSERT INTO account_settings (name, friend_requests, dms_at_home) VALUES ($1, $2, $3)
         ON CONFLICT (name) DO UPDATE SET friend_requests = EXCLUDED.friend_requests,
                                          dms_at_home = EXCLUDED.dms_at_home",
    )
    .bind(&name)
    .bind(friend_requests)
    .bind(body.dms_at_home)
    .execute(&app.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes items 30 days after arrival and asks that lapsed.
pub async fn expire(pool: &sqlx::PgPool) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM inbox_items WHERE received_at < now() - make_interval(days => $1)")
        .bind(KEEP_DAYS)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM inbox_contacts WHERE until <= now()")
        .execute(pool)
        .await?;
    Ok(())
}
