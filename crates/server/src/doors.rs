//! Private mode's doors. A server's door is a secret first part of its
//! addresses' path; in private mode its Caddy lets nobody through who
//! doesn't know it (deploy/Caddyfile). This server never sees a stranger's
//! request, so nothing here decides who gets in: it tells its own people
//! and the servers it deals with the door, before it is needed, and says
//! who wouldn't get in yet (`moosed private-check`).

use std::fmt;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::IntoResponse;
use moose_core::keys::PublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::App;
use crate::account::Failure;
use crate::community::CommunityService;
use crate::config::Config;
use crate::error::ServerError;
use crate::gateway::now_seconds;

/// The header Caddy names the door in that a request came through; it takes
/// off any that came with a request.
pub const CAME_THROUGH: &str = "moose-way";

/// A door: 32 characters of `0-9a-f`. Never logged.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Door(String);

impl Door {
    pub fn parse(text: &str) -> Option<Self> {
        let fits = text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        fits.then(|| Self(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What is stored of this server's own.
    fn hash(&self) -> Vec<u8> {
        Sha256::digest(self.0.as_bytes()).to_vec()
    }
}

impl fmt::Debug for Door {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Door(..)")
    }
}

/// The door `headers` give under `name`.
pub fn door_in(headers: &HeaderMap, name: &str) -> Option<Door> {
    Door::parse(headers.get(name)?.to_str().ok()?)
}

/// Whether a request came through this server's door.
pub(crate) fn came_through(app: &App, headers: &HeaderMap) -> bool {
    app.config.door.is_some() && door_in(headers, CAME_THROUGH) == app.config.door
}

/// This server's door, for someone signed in here.
#[derive(Serialize, Deserialize, Debug)]
pub struct AccountDoor {
    /// Null where this server has none.
    pub door: Option<String>,
    /// Whether nobody gets in without it, so that links must carry it.
    pub private: bool,
}

fn account_door(app: &App) -> impl IntoResponse + use<> {
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(AccountDoor {
            door: app.config.door.as_ref().map(|d| d.as_str().to_owned()),
            private: app.config.private,
        }),
    )
}

/// `GET /v1/account/door`.
pub async fn own(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Failure> {
    crate::account::signed_in(&app.pool, &headers).await?;
    Ok(account_door(&app))
}

#[derive(Deserialize)]
pub struct Entered {
    door: String,
}

/// `POST /v1/account/door`: the app got in through `door`. Answers as the
/// `GET` does, so an app that came through an earlier one learns the newest.
pub async fn entered(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<Entered>,
) -> Result<impl IntoResponse, Failure> {
    crate::account::signed_in(&app.pool, &headers).await?;
    if let Some(door) = &app.config.door
        && Door::parse(&body.door).as_ref() == Some(door)
    {
        sqlx::query("UPDATE account_sessions SET door_known = $2 WHERE token_hash = $1")
            .bind(crate::account::bearer_hash(&headers)?)
            .bind(door.hash())
            .execute(&app.pool)
            .await?;
    }
    Ok(account_door(&app))
}

/// `member`'s app connected through this server's door.
pub(crate) async fn let_in(app: &App, member: &PublicKey) -> Result<(), sqlx::Error> {
    let door = app.config.door.as_ref().map(Door::hash);
    sqlx::query(
        "UPDATE identities SET door_known = $2 WHERE identity_key = $1 AND door_known IS DISTINCT FROM $2",
    )
    .bind(member.as_bytes().as_slice())
    .bind(door)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// A post for `webhook` came through this server's door.
pub(crate) async fn posted(app: &App, webhook: u64) -> Result<(), sqlx::Error> {
    let door = app.config.door.as_ref().map(Door::hash);
    sqlx::query(
        "INSERT INTO webhook_doors (webhook, door_known) VALUES ($1, $2)
         ON CONFLICT (webhook) DO UPDATE SET door_known = $2 WHERE webhook_doors.door_known <> $2",
    )
    .bind(i64::try_from(webhook).unwrap_or(i64::MAX))
    .bind(door)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// The setting that keeps since when links are made with the door they are
/// made with now.
const LINKS: &str = "links_door";

#[derive(Serialize, Deserialize)]
struct Links {
    /// The door's SHA-256 while private; none otherwise.
    door: Option<Vec<u8>>,
    /// Unix seconds.
    since: u64,
}

/// Notes at start since when links carry the door they carry now.
pub(crate) async fn note_links(pool: &PgPool, config: &Config) -> Result<(), ServerError> {
    let door = config.door.as_ref().filter(|_| config.private);
    let door = door.map(Door::hash);
    let kept = crate::db::setting(pool, LINKS).await?;
    let kept: Option<Links> = kept.and_then(|kept| serde_json::from_slice(&kept).ok());
    if kept.is_some_and(|kept| kept.door == door) {
        return Ok(());
    }
    // The next second: nothing of the one the server stopped in counts as
    // made with this door.
    let since = now_seconds() + 1;
    let links = serde_json::to_vec(&Links { door, since }).expect("plain JSON");
    crate::db::set_setting(pool, LINKS, &links).await?;
    Ok(())
}

/// Who and what wouldn't get in, were this server's door the only way:
/// `moosed private-check`'s lines, without the door or anyone's address.
pub async fn check(config: &Config) -> Result<Vec<String>, ServerError> {
    let pool = crate::db::connect(&config.database_url).await?;
    check_in(config, pool).await
}

/// [`check`], in the database `pool` leads to.
pub async fn check_in(config: &Config, pool: PgPool) -> Result<Vec<String>, ServerError> {
    let door = config
        .door
        .as_ref()
        .ok_or_else(|| ServerError::Corrupt("MOOSE_DOOR is not set".into()))?
        .hash();
    let domain = config.domain.to_string();
    // A device is one, however many sessions it left behind.
    let devices: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
             SELECT FROM account_sessions s JOIN home_accounts a USING (name)
             LEFT JOIN identities i USING (identity_key)
             WHERE s.expires_at > now() AND a.suspended_at IS NULL
               AND split_part(coalesce(i.address, '@' || $2), '@', 2) = $2
             GROUP BY s.name, coalesce(s.device_key, s.token_hash)
             HAVING NOT bool_or(s.door_known IS NOT DISTINCT FROM $1)) AS outside",
    )
    .bind(&door)
    .bind(&domain)
    .fetch_one(&pool)
    .await?;
    let community = CommunityService::load(
        pool.clone(),
        crate::bus::Events::local(1),
        config.domain.clone(),
    )
    .await?;
    let now = now_seconds();
    let (members, webhooks, invites) = community
        .inspect(|c| {
            let open = |i: &&moose_core::community::Invite| {
                !i.revoked
                    && (i.expires_at == 0 || i.expires_at >= now)
                    && (i.max_uses == 0 || i.uses < i.max_uses)
                    && !c.maker_banned(i)
            };
            let signed = |id: &u64| i64::try_from(*id).unwrap_or(i64::MAX);
            (
                c.members
                    .keys()
                    .map(|k| k.as_bytes().to_vec())
                    .collect::<Vec<_>>(),
                c.webhooks.keys().map(signed).collect::<Vec<_>>(),
                c.invites
                    .values()
                    .filter(open)
                    .map(|i| signed(&i.created))
                    .collect::<Vec<_>>(),
            )
        })
        .await
        .unwrap_or_default();
    // At home here are the accounts that haven't moved away, known also by
    // the member keys they showed.
    let elsewhere: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM unnest($3::bytea[]) AS member (key)
         LEFT JOIN identities i ON i.identity_key = member.key
         WHERE i.door_known IS DISTINCT FROM $1
           AND NOT EXISTS (SELECT 1 FROM home_accounts a
                           WHERE a.identity_key = member.key
                             AND split_part(coalesce(i.address, '@' || $2), '@', 2) = $2)
           AND NOT EXISTS (SELECT 1 FROM account_member_keys k WHERE k.member_key = member.key)",
    )
    .bind(&door)
    .bind(&domain)
    .bind(members)
    .fetch_one(&pool)
    .await?;
    let links = crate::db::setting(&pool, LINKS).await?;
    let links: Option<Links> = links.and_then(|kept| serde_json::from_slice(&kept).ok());
    // Made while links carried this door; none, if they don't yet.
    let since = links
        .filter(|links| links.door.as_ref() == Some(&door))
        .map(|links| links.since as f64);
    let webhooks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_log l LEFT JOIN webhook_doors d ON d.webhook = l.sequence
         WHERE l.space = 0 AND l.sequence = ANY($1) AND d.door_known IS DISTINCT FROM $2
           AND ($3::float8 IS NULL OR l.appended_at < to_timestamp($3))",
    )
    // With bots off none is served as it is.
    .bind(if config.bots { webhooks } else { Vec::new() })
    .bind(&door)
    .bind(since)
    .fetch_one(&pool)
    .await?;
    let invites: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM unnest($1::bigint[]) AS made (at)
         JOIN governance_log l ON l.space = 0 AND l.sequence = made.at
         WHERE $2::float8 IS NULL OR l.appended_at < to_timestamp($2)",
    )
    .bind(invites)
    .bind(since)
    .fetch_one(&pool)
    .await?;
    let servers: Vec<(String, Option<Vec<u8>>, bool)> =
        sqlx::query_as("SELECT domain, told, old FROM doors ORDER BY domain")
            .fetch_all(&pool)
            .await?;
    let mut lines = vec![
        format!("devices: {devices}"),
        format!("elsewhere: {elsewhere}"),
        format!("webhooks: {webhooks}"),
        format!("invites: {invites}"),
    ];
    lines.extend(servers.into_iter().map(|(domain, told, old)| {
        let state = match told {
            Some(told) if told == door && old => "old",
            Some(told) if told == door => "ok",
            _ => "waiting",
        };
        format!("server: {domain} {state}")
    }));
    Ok(lines)
}
