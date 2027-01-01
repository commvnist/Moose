//! Incoming webhooks: `POST /v1/hooks/{webhook}/{token}` queues a text for
//! the webhook's channel, in plaintext, until a relayer (the webhook's bot,
//! or an app of a member who may send there) encrypts it into the channel.
//! A post is deleted in the transaction that stores its message, or after
//! 24 hours, or once its webhook is gone (hourly). The log names each
//! webhook and the SHA-256 of its token (moose-core `community`), so the
//! server checks a token against its own replay of the log.

use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use moose_crypto::keys::PublicKey;
use moose_log::community::Community;
use moose_log::wait;
use moose_proto::v1 as pb;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};

use crate::community::CommunityService;
use crate::error::ServerError;
use crate::gateway::{client_ip, now_seconds};
use crate::limits::Limiter;
use crate::{App, Outgoing, told};

/// Pulls back the post claim times a clock that was ahead set to times which
/// are yet to come, now that it is right.
pub(crate) async fn pull_back(pool: &PgPool) -> Result<(), ServerError> {
    let sql = format!(
        "UPDATE webhook_posts SET claimed_until = 0 WHERE claimed_until > extract(epoch FROM now()) + 3600 AND now() > {}",
        crate::db::MADE_ON
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(pool).await?;
    Ok(())
}

/// The longest text a post may carry, in characters.
pub const MAX_CONTENT_CHARS: usize = 4000;
/// The largest body taken, in bytes.
pub const MAX_BODY_BYTES: usize = 16 * 1024;
/// Posts that may wait per webhook.
const MAX_WAITING: i64 = 100;
/// How long a post waits for a relayer.
const KEEP_SECONDS: u64 = 24 * 3600;
/// How long a device holds the posts it was given.
const CLAIM_SECONDS: u64 = 60;
/// Posts given at once.
const CLAIM_LIMIT: i64 = 20;

/// What is counted of posts to incoming webhooks (`App::webhooks`).
pub struct Limits {
    /// Posts to each incoming webhook, by its space.
    posts: Limiter<(u64, u64)>,
    /// Posts that name no webhook, by the network they come from.
    misses: Limiter<String>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            posts: post_limits(),
            misses: miss_limits(),
        }
    }
}

/// Posts per webhook: 30 a minute, 10 at once.
pub fn post_limits() -> Limiter<(u64, u64)> {
    Limiter::new(0.5, 10.0)
}

/// Posts that name no webhook: 60 a minute, 60 at once, from one network.
pub fn miss_limits() -> Limiter<String> {
    Limiter::new(1.0, 60.0)
}

/// A bot's sends: 1 a second, 10 at once.
pub fn bot_send_limits() -> Limiter<moose_crypto::keys::PublicKey> {
    Limiter::new(1.0, 10.0)
}

/// A post's body: `content` (Discord's form) or `text` (Slack's).
#[derive(Deserialize)]
pub struct Posted {
    content: Option<String>,
    text: Option<String>,
}

fn status(code: StatusCode, message: &str) -> Response {
    (code, Json(serde_json::json!({ "message": message }))).into_response()
}

/// Every refusal of a webhook or token that isn't right, alike, so a
/// caller learns nothing about which webhooks exist.
fn not_found() -> Response {
    status(StatusCode::NOT_FOUND, "No such webhook.")
}

fn limited(wait: u64) -> Response {
    let mut response = status(
        StatusCode::TOO_MANY_REQUESTS,
        &format!("Slow down. Try again {}.", wait::after(wait)),
    );
    if let Ok(value) = HeaderValue::from_str(&wait.max(1).to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

/// The webhooks of communities under other numbers than 0 by the SHA-256 of
/// their tokens, so that a post is looked up at once however many live here.
/// Only where to look: what a webhook is now, its community says.
#[derive(Default)]
pub(crate) struct ByToken(Mutex<Tokens>);

#[derive(Default)]
struct Tokens {
    spaces: HashMap<[u8; 32], BTreeSet<u64>>,
    of: HashMap<u64, BTreeSet<[u8; 32]>>,
}

impl ByToken {
    /// Takes in the webhooks `space` has now.
    pub(crate) fn learn(&self, space: u64, c: &Community) {
        if space == 0 || c.is_conversation() {
            return;
        }
        let now: BTreeSet<[u8; 32]> = c.webhooks.values().map(|w| w.token_hash).collect();
        let mut tokens = self.0.lock().expect("webhook tokens lock");
        let Tokens { spaces, of } = &mut *tokens;
        let before = of.remove(&space).unwrap_or_default();
        for gone in before.difference(&now) {
            if let Some(at) = spaces.get_mut(gone) {
                at.remove(&space);
                if at.is_empty() {
                    spaces.remove(gone);
                }
            }
        }
        for new in now.difference(&before) {
            spaces.entry(*new).or_default().insert(space);
        }
        if !now.is_empty() {
            of.insert(space, now);
        }
    }

    fn spaces(&self, hash: &[u8; 32]) -> Vec<u64> {
        let tokens = self.0.lock().expect("webhook tokens lock");
        let at = tokens.spaces.get(hash);
        at.map(|at| at.iter().copied().collect())
            .unwrap_or_default()
    }
}

/// Whether two hashes are equal, in time that doesn't depend on where they
/// differ.
fn same_hash(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// That a post can't be taken now, and may be in a minute.
fn not_now(why: &str) -> Response {
    let mut response = status(StatusCode::SERVICE_UNAVAILABLE, why);
    let minute = HeaderValue::from_static("60");
    response.headers_mut().insert(header::RETRY_AFTER, minute);
    response
}

/// `POST /v1/hooks/{webhook}/{token}`.
pub async fn post(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((webhook, token)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !app.config.bots {
        return not_found();
    }
    let Ok(webhook) = webhook.parse::<u64>() else {
        return not_found();
    };
    let Ok(token) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(token.as_bytes())
    else {
        return not_found();
    };
    let hash: [u8; 32] = Sha256::digest(&token).into();
    let now = now_seconds();
    let named = |c: &Community| {
        let w = c.webhooks.get(&webhook)?;
        // One whose maker is banned takes nothing, like their invites.
        (same_hash(&w.token_hash, &hash) && !c.bans.contains_key(&w.maker))
            .then(|| (w.channel, c.relayers(webhook, now), w.maker, w.relay_bot))
    };
    let mut community = app.community.clone();
    let mut found = community.inspect(named).await.flatten();
    let network = crate::community::site(client_ip(app.config.behind_proxy, peer, &headers));
    let mut miss = None;
    // Whether a community here couldn't be read, which may have it.
    let mut unread = false;
    if found.is_none() {
        // One of another community living here, which its token tells.
        let mut there = app.events.webhooks.spaces(&hash);
        if there.is_empty() {
            // Before it is looked for in the database, which is given back
            // where it is there.
            match app.webhooks.misses.charge(&network, Instant::now()) {
                Ok(charge) => miss = Some(charge),
                Err(wait) => return limited(wait),
            }
            match app.spaces.load_communities().await {
                Ok(all) => unread = !all,
                Err(e) => {
                    tracing::error!(error = %e, "the communities living here couldn't be read");
                    return status(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "The server had a problem.",
                    );
                }
            }
            there = app.events.webhooks.spaces(&hash);
        }
        for space in there {
            let other = match app.spaces.get(space).await {
                Ok(Some(other)) => other,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(error = %e, space, "a webhook's community couldn't be read");
                    unread = true;
                    continue;
                }
            };
            if other.is_deleted() || !other.is_hosted_community().await {
                continue;
            }
            found = other.inspect(named).await.flatten();
            if found.is_some() {
                community = other;
                break;
            }
        }
    }
    let Some((channel, relayers, maker, bot)) = found else {
        // Charged only here: others on the same network keep posting to
        // webhooks that are there.
        match miss.map_or_else(|| app.webhooks.misses.charge(&network, Instant::now()), Ok) {
            Ok(charge) => charge.keep(),
            Err(wait) => return limited(wait),
        }
        // It may be there: some services delete a webhook on a 404.
        return if unread {
            not_now("This server can't read all its communities at the moment. Try again later.")
        } else {
            not_found()
        };
    };
    drop(miss);
    let space = community.space();
    // Once the community moved, its members' apps write at its new hub,
    // so a post kept here would wait unrelayed until it expired.
    if let Some(hub) = community.moved_to().await {
        return status(
            StatusCode::GONE,
            &format!(
                "This community moved to {}, and its webhooks don't follow it.",
                hub.domain
            ),
        );
    }
    if body.len() > MAX_BODY_BYTES {
        return status(StatusCode::PAYLOAD_TOO_LARGE, "Posts are at most 16 KiB.");
    }
    let Ok(posted) = serde_json::from_slice::<Posted>(&body) else {
        return status(
            StatusCode::BAD_REQUEST,
            "Send JSON with the text as \"content\" (or \"text\").",
        );
    };
    let content = posted.content.or(posted.text).unwrap_or_default();
    let content = content.trim();
    if content.is_empty() || content.chars().count() > MAX_CONTENT_CHARS {
        return status(
            StatusCode::BAD_REQUEST,
            "A post's text is 1 to 4,000 characters.",
        );
    }
    // Bots open this server's own community alone, so the post would wait for
    // one until it is deleted.
    if space != 0 && bot.is_some_and(|bot| relayers.contains(&bot)) {
        return not_now(
            "This webhook's posts go through a bot, and bots can't pass posts on in a community that moved here. Make a new webhook that names no bot: members' apps pass its posts on.",
        );
    }
    if let Err(wait) = app.webhooks.posts.take(&(space, webhook), Instant::now()) {
        return limited(wait);
    }
    // One whose maker's account here is suspended takes nothing either, until
    // it is resumed.
    let known = community.member_identity(&maker).await;
    let keys = crate::operator::keys_of(&maker, known.as_ref());
    match crate::operator::shut_out(&app.pool, &keys).await {
        Ok(Some(why)) if why.code == pb::ErrorCode::NotPermitted => return not_found(),
        Ok(_) => {}
        Err(e) => {
            tracing::error!(error = %e, webhook, "looking up a webhook's maker failed");
            return status(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The server couldn't take that post. Try again later.",
            );
        }
    }
    let tell = {
        let events = app.events.clone();
        async move { events.send(waiting(space, relayers)) }
    };
    match queue(&app.pool, (space, webhook), channel, content, now, tell).await {
        Ok(true) => {}
        Ok(false) => return limited(60),
        Err(e) => {
            tracing::error!(error = %e, webhook, "queueing a webhook post failed");
            return status(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The server couldn't take that post. Try again later.",
            );
        }
    }
    if crate::doors::newest(&app, crate::doors::way(&headers).as_ref())
        && let Err(e) = record_door(&app, space, webhook).await
    {
        tracing::warn!(error = %e, webhook, "that a webhook's posts come through the door couldn't be stored");
    }
    StatusCode::NO_CONTENT.into_response()
}

/// A post for `webhook` of `space` came through this server's door.
async fn record_door(app: &App, space: u64, webhook: u64) -> Result<(), sqlx::Error> {
    let door = app.config.door.as_ref().map(crate::config::Door::hash);
    sqlx::query(
        "INSERT INTO webhook_doors (webhook, door_known) VALUES ($1, $2)
         ON CONFLICT (webhook) DO UPDATE SET door_known = $2 WHERE webhook_doors.door_known <> $2",
    )
    .bind(crate::doors::webhook_key(space, webhook))
    .bind(door)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Tells `relayers` that posts wait.
pub(crate) fn waiting(space: u64, relayers: BTreeSet<PublicKey>) -> Arc<Outgoing> {
    let event = pb::event::Event::WebhookPostsWaiting(pb::WebhookPostsWaiting {});
    Outgoing::to_these(space, relayers, event)
}

/// Stores a post unless its webhook already has [`MAX_WAITING`] waiting;
/// returns whether it was stored. `tell` runs once it is.
async fn queue(
    pool: &PgPool,
    (space, webhook): (u64, u64),
    channel: u64,
    content: &str,
    now: u64,
    tell: impl Future<Output = ()> + Send + 'static,
) -> Result<bool, ServerError> {
    let mut tx = pool.begin().await?;
    // One at a time for each webhook, or those that come together would each
    // count without the others.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(match space {
            0 => format!("webhook posts {webhook}"),
            _ => format!("webhook posts {space} {webhook}"),
        })
        .execute(&mut *tx)
        .await?;
    let stored = sqlx::query(
        "INSERT INTO webhook_posts (webhook, channel, content, received_at, space)
         SELECT $1, $2, $3, $4, $6
         WHERE (SELECT count(*) FROM webhook_posts
                WHERE space = $6 AND webhook = $1 AND received_at > $7) < $5",
    )
    .bind(webhook as i64)
    .bind(channel as i64)
    .bind(content)
    .bind(now as i64)
    .bind(MAX_WAITING)
    .bind(space as i64)
    // Those past their day wait for nobody any more.
    .bind(now.saturating_sub(KEEP_SECONDS) as i64)
    .execute(&mut *tx)
    .await?;
    if stored.rows_affected() == 0 {
        return Ok(false);
    }
    told::commit_and_tell(pool, tx, tell).await?;
    Ok(true)
}

/// Posts not given to a device again for as long as a claim lasts, since it
/// tried and can't post them: one from before messages could disappear
/// would ask for them again at once, without end. In each process apart, as
/// a device asks where it posts.
#[derive(Default)]
pub struct KeptBack(Mutex<Vec<(u64, moose_crypto::keys::PublicKey, u64)>>);

impl KeptBack {
    pub(crate) fn add(&self, post: u64, device: &moose_crypto::keys::PublicKey, now: u64) {
        let mut kept = self.0.lock().expect("posts kept back lock");
        kept.retain(|(_, _, until)| *until > now);
        kept.push((post, *device, now + CLAIM_SECONDS));
    }

    fn of(&self, device: &moose_crypto::keys::PublicKey, now: u64) -> Vec<i64> {
        let kept = self.0.lock().expect("posts kept back lock");
        kept.iter()
            .filter(|(_, d, until)| d == device && *until > now)
            .map(|(post, _, _)| *post as i64)
            .collect()
    }
}

/// Ends `device`'s hold of post `id` of `space`; the post's webhook, or none where it
/// doesn't hold it.
pub async fn give_up(
    tx: &mut sqlx::PgConnection,
    space: u64,
    device: &moose_crypto::keys::PublicKey,
    id: u64,
) -> Result<Option<u64>, ServerError> {
    let webhook: Option<i64> = sqlx::query_scalar(
        "UPDATE webhook_posts SET claimed_until = 0
         WHERE space = $3 AND id = $1 AND claimed_by = $2 AND claimed_until > 0 RETURNING webhook",
    )
    .bind(id as i64)
    .bind(device.as_bytes().as_slice())
    .bind(space as i64)
    .fetch_optional(tx)
    .await?;
    Ok(webhook.map(|w| w as u64))
}

/// The posts `member`'s device `device` may relay in `community` now, oldest first, each
/// then held for it for a minute.
pub async fn claim(
    app: &App,
    community: &CommunityService,
    member: &moose_crypto::keys::PublicKey,
    device: &moose_crypto::keys::PublicKey,
) -> Result<pb::WebhookPosts, ServerError> {
    let now = now_seconds();
    let webhooks: Vec<i64> = community
        .inspect(|c| {
            c.webhooks
                .keys()
                .filter(|w| c.may_relay(member, **w, now))
                .map(|w| *w as i64)
                .collect()
        })
        .await
        .unwrap_or_default();
    if webhooks.is_empty() {
        return Ok(pb::WebhookPosts::default());
    }
    let rows = sqlx::query(
        "UPDATE webhook_posts SET claimed_by = $1, claimed_until = $2
         WHERE id IN (
             SELECT id FROM webhook_posts
             WHERE space = $8 AND webhook = ANY($3) AND received_at > $4
               AND (claimed_until < $5 OR claimed_by = $1) AND id <> ALL($7)
             ORDER BY id LIMIT $6 FOR UPDATE SKIP LOCKED)
         RETURNING id, webhook, channel, content, received_at",
    )
    .bind(device.as_bytes().as_slice())
    .bind((now + CLAIM_SECONDS) as i64)
    .bind(&webhooks)
    .bind(now.saturating_sub(KEEP_SECONDS) as i64)
    .bind(now as i64)
    .bind(CLAIM_LIMIT)
    .bind(app.delivery.posts_kept_back.of(device, now))
    .bind(community.space() as i64)
    .fetch_all(&app.pool)
    .await?;
    let mut posts: Vec<pb::WebhookPost> = rows
        .iter()
        .map(|r| pb::WebhookPost {
            id: r.get::<i64, _>(0) as u64,
            webhook: r.get::<i64, _>(1) as u64,
            channel: r.get::<i64, _>(2) as u64,
            content: r.get(3),
            received_at: r.get::<i64, _>(4) as u64,
        })
        .collect();
    posts.sort_by_key(|p| p.id);
    Ok(pb::WebhookPosts { posts })
}

/// What a message relaying a post may do with it.
pub enum Relay {
    /// The post is gone: relayed already, expired or its webhook deleted.
    Gone,
    /// The sender may not relay it, or names another channel.
    Refused,
    Ok,
}

/// Locks post `id` in `tx` and checks that `member` may relay it into
/// `channel`; the caller deletes it with [`take`] once the message is
/// stored in the same transaction.
pub async fn check(
    tx: &mut sqlx::PgConnection,
    community: &CommunityService,
    member: &moose_crypto::keys::PublicKey,
    id: u64,
    channel: u64,
    now: u64,
) -> Result<Relay, ServerError> {
    let row = sqlx::query(
        "SELECT webhook, channel, received_at FROM webhook_posts WHERE space = $2 AND id = $1 FOR UPDATE",
    )
    .bind(id as i64)
    .bind(community.space() as i64)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok(Relay::Gone);
    };
    let (webhook, posted_in, received_at) = (
        row.get::<i64, _>(0) as u64,
        row.get::<i64, _>(1) as u64,
        row.get::<i64, _>(2) as u64,
    );
    if received_at + KEEP_SECONDS < now {
        return Ok(Relay::Gone);
    }
    let live = community
        .inspect(|c| {
            c.webhooks
                .get(&webhook)
                .map(|w| (w.channel, c.may_relay(member, webhook, now)))
        })
        .await
        .flatten();
    Ok(match live {
        None => Relay::Gone,
        Some((w_channel, allowed)) if allowed && w_channel == channel && posted_in == channel => {
            Relay::Ok
        }
        Some(_) => Relay::Refused,
    })
}

/// Deletes post `id` in `tx`.
pub async fn take(tx: &mut sqlx::PgConnection, id: u64) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM webhook_posts WHERE id = $1")
        .bind(id as i64)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Deletes posts older than a day.
pub async fn expire(app: &App) -> Result<(), ServerError> {
    let now = now_seconds();
    let cutoff = now.saturating_sub(KEEP_SECONDS) as i64;
    let old = sqlx::query("DELETE FROM webhook_posts WHERE received_at < $1")
        .bind(cutoff)
        .execute(&app.pool)
        .await?;
    if old.rows_affected() > 0 {
        tracing::info!(
            count = old.rows_affected(),
            "webhook posts expired unrelayed"
        );
    }
    Ok(())
}

/// Deletes posts of webhooks no longer in their community's log.
pub async fn forget_removed(app: &App) -> Result<(), ServerError> {
    // Webhooks are numbered by the entry that created them, so one created
    // while this runs has an id above `head`, and its posts stay.
    let mut known = Vec::new();
    let mut own_head = 0;
    let communities = app.spaces.communities().await;
    for community in std::iter::once(&app.community).chain(&communities) {
        let space = community.space();
        let (live, head, keys): (Vec<i64>, i64, Vec<i64>) = community
            .inspect(|c| {
                let live = c.webhooks.keys().map(|w| *w as i64).collect();
                let keys = crate::doors::webhook_keys(space, c).collect();
                (live, c.head_sequence as i64, keys)
            })
            .await
            .unwrap_or_default();
        sqlx::query(
            "DELETE FROM webhook_posts
             WHERE space = $3 AND NOT (webhook = ANY($1)) AND webhook <= $2",
        )
        .bind(&live)
        .bind(head)
        .bind(space as i64)
        .execute(&app.pool)
        .await?;
        known.extend(keys);
        if space == 0 {
            own_head = head;
        }
    }
    sqlx::query("DELETE FROM webhook_doors WHERE NOT (webhook = ANY($1)) AND webhook <= $2")
        .bind(&known)
        .bind(own_head)
        .execute(&app.pool)
        .await?;
    Ok(())
}
