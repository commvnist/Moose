//! Home inboxes: friend requests, their answers and invitations to
//! conversations, posted by anyone's app and fetched by the recipient's
//! devices; the identities each user lets send more than requests; and
//! each user's settings.
//!
//! JSON over HTTPS. Binary fields are unpadded base64url. The server
//! checks who sent an item, that it is for the named account and recent;
//! the recipient's app checks the sender's address and device against the
//! sender's home before showing it.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_crypto::keys::PublicKey;
use moose_identity::address;
use moose_identity::inbox::{Item, Kind, open_item};
use moose_proto::Message;
use moose_proto::v1::{self as pb, ErrorCode, Signed};
use serde::{Deserialize, Serialize};

use crate::account::{Failure, decode_b64, signed_in};
use crate::error::ServerError;
use crate::gateway::{client_ip, now_seconds};
use crate::json::Json;
use crate::limits::Limiter;
use crate::{App, Outgoing, community, told};

/// How far an item's time may stand from the server's clock.
const CLOCK_SKEW_SECONDS: u64 = 300;
/// Items waiting for one recipient from one sender.
pub const WAITING_PER_SENDER: i64 = 5;
/// Items waiting for one recipient, all of which its listing shows.
pub const WAITING_PER_RECIPIENT: i64 = 1000;
/// Of those, items from senders outside the recipient's contacts, so
/// strangers can't fill an inbox against friends' answers and invites.
pub const WAITING_FROM_STRANGERS: i64 = 500;
/// How long an item is kept, read or not, so a retry is stored once.
const KEEP_DAYS: i32 = 30;
/// How long an identity asked by a request may answer it: the request's
/// 7 days of retries, the item's 30 days in the inbox, the answer's 7.
pub const ASKED_DAYS: i32 = 44;
/// The largest post: an item in base64 inside JSON.
pub const MAX_POST_BYTES: usize = moose_identity::inbox::MAX_ITEM_BYTES * 3 / 2;
/// Contacts one account may keep.
const MAX_CONTACTS: i64 = 10_000;
/// New items from strangers at one client site that one recipient takes
/// an hour (and at once): a sixth of what a site may post, so one site
/// can't keep every stranger out, and filling the stranger quota takes
/// fifty sites an hour, or one site two days.
pub const STRANGER_ITEMS_PER_SITE_PER_HOUR: f64 = 10.0;

/// Posting limits, kept in memory per process.
pub struct Limits {
    /// Items per sender identity and recipient name: 30 an hour. Keyed on
    /// both, so someone replaying a sender's signed item elsewhere spends
    /// only that sender's allowance for a name it never posts to.
    by_sender: Limiter<(PublicKey, String)>,
    /// Items per client site (`community::site`: an IPv6 /56): 60 an
    /// hour.
    by_network: Limiter<String>,
    /// New items from strangers per recipient name and client site.
    from_strangers: Limiter<(String, String)>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            by_sender: Limiter::new(30.0 / 3600.0, 30.0),
            by_network: Limiter::new(60.0 / 3600.0, 60.0),
            from_strangers: Limiter::new(
                STRANGER_ITEMS_PER_SITE_PER_HOUR / 3600.0,
                STRANGER_ITEMS_PER_SITE_PER_HOUR,
            ),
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

/// The item a post holds, if its sender signed it about `now`.
pub(crate) fn read_posted(body: &Posted, now: u64) -> Result<(Signed, Item), Failure> {
    let signed = Signed::decode(decode_b64(&body.item)?.as_slice())
        .map_err(|_| Failure::bad_request("That isn't an inbox item."))?;
    let item = open_item(&signed).map_err(|e| match e {
        moose_identity::inbox::InboxError::TooLarge => {
            refused(ErrorCode::TooLarge, "That item is too large.")
        }
        moose_identity::inbox::InboxError::Signature(_)
        | moose_identity::inbox::InboxError::Document(_) => refused(
            ErrorCode::BadSignature,
            "That item isn't signed by a device of the account it names.",
        ),
        moose_identity::inbox::InboxError::Malformed => {
            Failure::bad_request("That isn't an inbox item.")
        }
    })?;
    if now.abs_diff(item.sent_at) > CLOCK_SKEW_SECONDS {
        return Err(refused(
            ErrorCode::Clock,
            "Your device's clock is off. Set it to the right time, then try again.",
        ));
    }
    Ok((signed, item))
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
        .take(&community::site(ip), Instant::now())
        .map_err(Failure::limited)?;
    let (signed, item) = read_posted(&body, now_seconds())?;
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
        .take(&(sender, name.clone()), Instant::now())
        .map_err(Failure::limited)?;
    let known = app.community.member_identity(&sender).await;
    crate::account::not_shut_out(&app, &sender, known.as_ref()).await?;
    // The item brings a document that lists its device, maybe an old one.
    let documents = (known.iter().map(|k| k.document())).chain([&item.sender]);
    if !crate::identity::lists_device(&app.pool, &sender, &item.device, documents).await? {
        return Err(refused(
            ErrorCode::NotPermitted,
            "The device that sent this is no longer one of its account's.",
        ));
    }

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
    // Whether an earlier try of it was stored, and still waits.
    let waits: Option<bool> = sqlx::query_scalar(
        // A deleted item keeps only its id: a retry of it is known by the id.
        "SELECT NOT deleted FROM inbox_items
         WHERE recipient = $1 AND item_id = $3 AND (sender = $2 OR deleted)
         ORDER BY deleted LIMIT 1",
    )
    .bind(&name)
    .bind(sender.as_bytes().as_slice())
    .bind(item.id.as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    if waits == Some(false) {
        return Ok(StatusCode::NO_CONTENT);
    }
    // Whether they are friends already, for someone this one may hear from.
    let friend: Option<bool> = sqlx::query_scalar(
        "SELECT until IS NULL FROM inbox_contacts
         WHERE name = $1 AND identity = $2 AND (until IS NULL OR until > now())",
    )
    .bind(&name)
    .bind(sender.as_bytes().as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    let contact = friend.is_some();
    // Says something to the app, as the sender's new door, and nothing to
    // the person.
    let quiet = friend == Some(true) && matches!(item.kind, Kind::FriendAccept { .. });
    let tell = {
        let (app, name, recipient) = (app.clone(), name.clone(), item.recipient);
        async move {
            app.events.send(changed(recipient));
            if !quiet {
                app.push
                    .wake_account(&app.pool, &name, crate::push::Kind::Message)
                    .await;
            }
        }
    };
    if waits.is_some() {
        // Whoever sends it again never heard that it was stored, so nor may
        // the recipient's open apps have: this server may have stopped in
        // between. Their phone isn't woken, or anyone could ring it so.
        drop(tx);
        app.events.send(changed(item.recipient));
        return Ok(StatusCode::NO_CONTENT);
    }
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
    let (from_sender, from_strangers, all): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE i.sender = $2),
                count(*) FILTER (WHERE NOT EXISTS (
                    SELECT 1 FROM inbox_contacts c WHERE c.name = $1 AND c.identity = i.sender
                    AND (c.until IS NULL OR c.until > now()))),
                count(*)
         FROM inbox_items i WHERE i.recipient = $1 AND NOT i.deleted
           AND i.received_at >= now() - make_interval(days => $3)",
    )
    .bind(&name)
    .bind(sender.as_bytes().as_slice())
    .bind(KEEP_DAYS)
    .fetch_one(&mut *tx)
    .await?;
    if from_sender >= WAITING_PER_SENDER {
        return Err(refused(
            ErrorCode::RateLimited,
            "They have several of your messages waiting already. Try again once they've seen them.",
        ));
    }
    let full = || {
        refused(
            ErrorCode::RateLimited,
            "Their inbox is full. Try again later.",
        )
    };
    if all >= WAITING_PER_RECIPIENT || (!contact && from_strangers >= WAITING_FROM_STRANGERS) {
        return Err(full());
    }
    let stranger = if contact {
        None
    } else {
        let key = (name.clone(), community::site(ip));
        Some(
            app.inbox
                .from_strangers
                .charge(&key, Instant::now())
                .map_err(Failure::limited)?,
        )
    };
    sqlx::query(
        "INSERT INTO inbox_items (recipient, sender, item_id, item) VALUES ($1, $2, $3, $4)",
    )
    .bind(&name)
    .bind(sender.as_bytes().as_slice())
    .bind(item.id.as_slice())
    .bind(signed.encode_to_vec())
    .execute(&mut *tx)
    .await?;
    told::commit_and_tell(&app.pool, tx, tell).await?;
    if let Some(charge) = stranger {
        charge.keep();
    }
    Ok(StatusCode::NO_CONTENT)
}

fn changed(of: PublicKey) -> Arc<Outgoing> {
    Outgoing::to_identity(of, pb::event::Event::InboxChanged(pb::InboxChanged {}))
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
    // The account's identity, if an item was taken away: its other
    // devices are told, so none shows or answers it again.
    let mut tx = app.pool.begin().await?;
    let of: Option<Vec<u8>> = sqlx::query_scalar(
        // The sender is forgotten: random bytes keep the row's unique key
        // apart from any other.
        "UPDATE inbox_items i SET deleted = true, item = NULL, sender = $3
         FROM home_accounts a
         WHERE i.id = $1 AND i.recipient = $2 AND NOT i.deleted AND a.name = i.recipient
         RETURNING a.identity_key",
    )
    .bind(id)
    .bind(&name)
    .bind(moose_crypto::keys::random_bytes::<32>().as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(of) = of {
        let owner = app.clone();
        told::commit_and_tell(&app.pool, tx, async move {
            if let Ok(of) = PublicKey::from_bytes(&of) {
                owner.events.send(changed(of));
            }
        })
        .await?;
    }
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
    crate::account::lock_account(&mut tx, &name, &headers).await?;
    // Live contacts, and whether this one is among them: changing a
    // contact already kept adds none.
    let (kept, present): (i64, bool) = sqlx::query_as(
        "SELECT count(*), coalesce(bool_or(identity = $2), false) FROM inbox_contacts
         WHERE name = $1 AND (until IS NULL OR until > now())",
    )
    .bind(&name)
    .bind(&key)
    .fetch_one(&mut *tx)
    .await?;
    if !present && kept >= MAX_CONTACTS {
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
