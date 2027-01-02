//! Inboxes: what somebody asks of a person they share no conversation with yet,
//! as to be friends.
//!
//! JSON over HTTPS. Binary fields are unpadded base64url. An item is sealed to
//! its recipient. The server sees who sends it, and keeps of that a mark of the
//! two and the day ([`between`]). Nobody tells it who are friends or whom
//! somebody blocked: their app drops what it doesn't want, and the sender hears
//! nothing of that.
//!
//! An item stays for 30 days, without its content once the recipient has dealt
//! with it, and while it does its sender sends them no other. So nobody rings
//! somebody who drops all that comes from them. Whoever somebody wrote to may
//! answer them, once: by a closed inbox too, and though they wrote before.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_crypto::keys::PublicKey;
use moose_identity::inbox::SEALED_BYTES;
use moose_proto::v1::{self as pb, ErrorCode};
use serde::{Deserialize, Serialize};

use crate::account::{Failure, decode_b64, key, not_shut_out, sessions, signed_in};
use crate::allowances::{self, Allowance, Wait, What};
use crate::error::ServerError;
use crate::gateway::client_ip;
use crate::json::Json;
use crate::limits::Limiter;
use crate::{App, Outgoing, community, told};

/// Items waiting for one recipient, all of which its listing shows.
pub const WAITING: i64 = 200;
/// Items one sender puts into inboxes in a day, answers aside.
pub const A_DAY: u32 = 20;
/// How long an item stays.
const KEEP_DAYS: i32 = 30;
const ID_BYTES: usize = 16;
/// The largest post: an item in base64 inside JSON.
pub const MAX_POST_BYTES: usize = SEALED_BYTES * 2;
/// Items that nobody waits for from one client site, that one recipient takes an
/// hour (and at once): a sixth of what a site may post, so that one site can't
/// keep everybody else out.
pub const PER_SITE_PER_HOUR: f64 = 10.0;

/// Posting limits, kept in memory per process.
pub struct Limits {
    /// Items per client site (`community::site`: an IPv6 /56): 60 an
    /// hour.
    by_site: Limiter<String>,
    /// Items per recipient name and client site, answers aside.
    of_strangers: Limiter<(String, String)>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            by_site: Limiter::new(60.0 / 3600.0, 60.0),
            of_strangers: Limiter::new(PER_SITE_PER_HOUR / 3600.0, PER_SITE_PER_HOUR),
        }
    }
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Posted {
    /// 16 random bytes, the same at each try.
    pub id: String,
    pub sealed: String,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Inbox {
    pub items: Vec<Posted>,
}

/// Whether an inbox takes what isn't an answer.
#[derive(Deserialize, Serialize, Debug)]
pub struct Opening {
    pub open: bool,
}

/// What an item from `sender` to `recipient` is known by.
fn between(sender: &PublicKey, recipient: &PublicKey) -> Vec<u8> {
    allowances::mark(&[b"inbox", &sender.as_bytes()[..], recipient.as_bytes()].concat())
}

fn refused(code: ErrorCode, message: &str) -> Failure {
    let status = match code {
        ErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        _ => StatusCode::FORBIDDEN,
    };
    Failure::new(status, code, message)
}

/// The id and the item a post holds.
fn read_posted(body: &Posted) -> Result<(Vec<u8>, Vec<u8>), Failure> {
    let (id, sealed) = (decode_b64(&body.id)?, decode_b64(&body.sealed)?);
    match (id.len(), sealed.len()) {
        (ID_BYTES, SEALED_BYTES) => Ok((id, sealed)),
        _ => Err(Failure::bad_request("That isn't an inbox item.")),
    }
}

/// The signed-in account.
async fn who(app: &App, headers: &HeaderMap) -> Result<PublicKey, Failure> {
    let name = signed_in(&app.pool, headers).await?;
    let id: Vec<u8> = sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
        .bind(&name)
        .fetch_one(&app.pool)
        .await?;
    PublicKey::from_bytes(&id).map_err(|e| ServerError::Corrupt(e.to_string()).into())
}

/// `POST /v1/inbox/{account}`: puts an item of the signed-in account into the
/// inbox of the account with this id.
pub async fn post(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(to): Path<String>,
    Json(body): Json<Posted>,
) -> Result<StatusCode, Failure> {
    let ip: IpAddr = client_ip(app.config.behind_proxy, peer, &headers);
    (app.inbox.by_site)
        .take(&community::site(ip), Instant::now())
        .map_err(Failure::limited)?;
    let from = who(&app, &headers).await?;
    let (id, sealed) = read_posted(&body)?;
    let not_here = || refused(ErrorCode::NotFound, "They have no account here.");
    let to = key(&to).map_err(|_| not_here())?;
    if from == to {
        return Err(Failure::bad_request("You can't send this to yourself."));
    }
    not_shut_out(&app, &from).await?;
    let (mark, answered) = (between(&from, &to), between(&to, &from));

    let mut tx = app.pool.begin().await?;
    // One for a recipient at a time, so that the count holds.
    let found: Option<(String, bool)> = sqlx::query_as(
        "SELECT name, inbox_open FROM home_accounts WHERE identity_key = $1 FOR UPDATE",
    )
    .bind(to.as_bytes().as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    let (name, open) = found.ok_or_else(not_here)?;
    // The id of what this sender sent them before; whether what they sent this
    // sender waits still, if they did; and how many wait in all.
    type Before = (Option<Vec<u8>>, Option<bool>, i64);
    let (before, theirs, all): Before = sqlx::query_as(
        "SELECT (SELECT id FROM inbox_items WHERE mark = $1),
                (SELECT sealed IS NOT NULL FROM inbox_items WHERE mark = $2),
                (SELECT count(*) FROM inbox_items WHERE recipient = $3 AND sealed IS NOT NULL)",
    )
    .bind(&mark)
    .bind(&answered)
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    if before.as_ref() == Some(&id) {
        drop(tx);
        // Whoever sends it again may never have heard that it was stored, so nor
        // may the recipient's open apps have. Their phone isn't woken, or anyone
        // could keep it ringing.
        app.events.send(changed(to));
        return Ok(StatusCode::NO_CONTENT);
    }
    // One that is dealt with is answered, and a second time by nothing.
    if before.is_some() && theirs != Some(false) {
        return Err(refused(
            ErrorCode::NotPermitted,
            "You asked them in the last 30 days. Wait for their answer, or have them ask you.",
        ));
    }
    let answers = theirs.is_some();
    if !answers && !open {
        return Err(refused(
            ErrorCode::NotPermitted,
            "They take no friend requests.",
        ));
    }
    if all >= WAITING {
        return Err(refused(
            ErrorCode::RateLimited,
            "Their inbox is full. Try again later.",
        ));
    }
    let stranger = match answers {
        true => None,
        false => {
            let asking = Allowance::everywhere(What::InboxItems, f64::from(A_DAY));
            if let Err(Wait(wait)) = asking.take(&mut tx, &from, 1.0).await? {
                return Err(Failure::limited(wait));
            }
            let site = (name.clone(), community::site(ip));
            let charged = app.inbox.of_strangers.charge(&site, Instant::now());
            Some(charged.map_err(Failure::limited)?)
        }
    };
    sqlx::query(
        "INSERT INTO inbox_items (mark, recipient, id, sealed) VALUES ($1, $2, $3, $4)
         ON CONFLICT (mark) DO UPDATE SET id = EXCLUDED.id, sealed = EXCLUDED.sealed,
             received_on = EXCLUDED.received_on",
    )
    .bind(&mark)
    .bind(&name)
    .bind(&id)
    .bind(&sealed)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM inbox_items WHERE mark = $1 AND sealed IS NULL")
        .bind(&answered)
        .execute(&mut *tx)
        .await?;
    let tell = {
        let app = app.clone();
        async move {
            app.events.send(changed(to));
            app.push
                .wake_account(&app, &name, crate::push::Kind::Message)
                .await;
        }
    };
    told::commit_and_tell(&app.pool, tx, tell).await?;
    if let Some(charge) = stranger {
        charge.keep();
    }
    Ok(StatusCode::NO_CONTENT)
}

fn changed(of: PublicKey) -> Arc<Outgoing> {
    Outgoing::to_identity(of, pb::event::Event::InboxChanged(pb::InboxChanged {}))
}

/// `GET /v1/inbox`: the signed-in account's waiting items, in no order.
pub async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Inbox>, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    let rows: Vec<(Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT id, sealed FROM inbox_items
         WHERE recipient = $1 AND sealed IS NOT NULL ORDER BY id",
    )
    .bind(&name)
    .fetch_all(&app.pool)
    .await?;
    let items = rows.into_iter().map(|(id, sealed)| Posted {
        id: B64.encode(id),
        sealed: B64.encode(sealed),
    });
    Ok(Json(Inbox {
        items: items.collect(),
    }))
}

/// `DELETE /v1/inbox/{id}`: the signed-in account has dealt with the item. Its
/// content goes at once. The account's other devices are told, so that none
/// shows or answers it again.
pub async fn delete(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, Failure> {
    let own = who(&app, &headers).await?;
    let waiting = "UPDATE inbox_items i SET sealed = NULL FROM home_accounts a
         WHERE a.identity_key = $1 AND i.recipient = a.name AND i.id = $2
           AND i.sealed IS NOT NULL";
    let id = decode_b64(&id)?;
    empty(&app, own, sqlx::query(waiting).bind(own.to_vec()).bind(id)).await
}

/// `DELETE /v1/inbox/to/{account}`: what the signed-in account sent to the one
/// with this id is withdrawn, if it waits still.
pub async fn withdraw(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(to): Path<String>,
) -> Result<StatusCode, Failure> {
    let (own, to) = (who(&app, &headers).await?, key(&to)?);
    let sent = "UPDATE inbox_items SET sealed = NULL WHERE mark = $1 AND sealed IS NOT NULL";
    empty(&app, to, sqlx::query(sent).bind(between(&own, &to))).await
}

/// Empties the item that `query` finds, and tells its recipient.
async fn empty(
    app: &Arc<App>,
    recipient: PublicKey,
    query: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
) -> Result<StatusCode, Failure> {
    let mut tx = app.pool.begin().await?;
    if query.execute(&mut *tx).await?.rows_affected() > 0 {
        let owner = app.clone();
        let tell = async move { owner.events.send(changed(recipient)) };
        told::commit_and_tell(&app.pool, tx, tell).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /v1/inbox/open`: opens the signed-in account's inbox or closes it. What
/// waits there stays.
pub async fn put_open(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Opening>,
) -> Result<StatusCode, Failure> {
    let name = signed_in(&app.pool, &headers).await?;
    sessions::open_inbox(&app.pool, &name, body.open).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes the items that stayed as long as one does.
pub async fn expire(pool: &sqlx::PgPool) -> Result<(), ServerError> {
    sqlx::query(
        "DELETE FROM inbox_items WHERE received_on < (now() AT TIME ZONE 'UTC')::date - $1",
    )
    .bind(KEEP_DAYS)
    .execute(pool)
    .await?;
    Ok(())
}
