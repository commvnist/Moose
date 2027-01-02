//! Private mode's door: a secret first part of this server's addresses' path;
//! in private mode its Caddy lets nobody through who doesn't know it
//! (deploy/Caddyfile). This server never sees a stranger's request, so
//! nothing here decides who gets in: it tells its own people the door, before
//! it is needed, and says who wouldn't get in yet (`moosed private-check`).

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::IntoResponse;
use moose_crypto::keys::PublicKey;
use moose_log::community::Community;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::App;
use crate::account::Failure;
use crate::community::CommunityService;
use crate::config::Config;
pub use crate::config::Door;
use crate::error::ServerError;
use crate::gateway::now_seconds;

/// The header Caddy names the door in that a request came through; it takes
/// off any that came with a request.
pub const CAME_THROUGH: &str = "moose-way";

/// The door `headers` give under `name`.
pub fn door_in(headers: &HeaderMap, name: &str) -> Option<Door> {
    Door::parse(headers.get(name)?.to_str().ok()?)
}

/// The door a request came through, as Caddy says.
pub(crate) fn way(headers: &HeaderMap) -> Option<Door> {
    door_in(headers, CAME_THROUGH)
}

/// Whether `way` is this server's door as it is now.
pub(crate) fn newest(app: &App, way: Option<&Door>) -> bool {
    way.is_some() && way == app.config.door.as_ref()
}

/// What someone may be told: the door lets whoever holds it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tell {
    Door,
    Nothing,
}

/// What may be told to `person`, someone let in here, or for them: the
/// door, unless they are banned from this server's community.
pub(crate) async fn tell_for(app: &App, person: &PublicKey) -> Tell {
    let may = async || {
        let barred = barred(&app.pool, &app.community).await?;
        Ok(!barred.contains(person.as_bytes().as_slice()))
    };
    told_if(app, may).await
}

/// What may be told to `person`, a member of `space`, in it: as
/// [`tell_for`], where someone of this server's own is in it too: anyone may
/// be in one that none of them is in any more.
pub(crate) async fn tell_in(app: &App, space: &CommunityService, person: &PublicKey) -> Tell {
    let may = async || {
        let barred = barred(&app.pool, &app.community).await?;
        let person = person.as_bytes().as_slice();
        if barred.contains(person) {
            return Ok(false);
        }
        if space.space() == 0 || any_of_ours(app, &barred, vec![person.to_vec()]).await? {
            return Ok(true);
        }
        let members = |c: &Community| c.members.keys().map(PublicKey::to_vec).collect::<Vec<_>>();
        let members = space.inspect(members);
        any_of_ours(app, &barred, members.await.unwrap_or_default()).await
    };
    told_if(app, may).await
}

async fn told_if(app: &App, may: impl AsyncFnOnce() -> Result<bool, ServerError>) -> Tell {
    if app.config.door.is_none() {
        return Tell::Nothing;
    }
    match may().await {
        Ok(true) => Tell::Door,
        Ok(false) => Tell::Nothing,
        Err(e) => {
            tracing::warn!(error = %e, "whether someone may be told the door couldn't be read; they aren't told it now");
            Tell::Nothing
        }
    }
}

/// Whether one of `keys` is someone of this server's own: with an account
/// here that isn't suspended or in its community, and not banned from that.
async fn any_of_ours(
    app: &App,
    barred: &HashSet<Vec<u8>>,
    mut keys: Vec<Vec<u8>>,
) -> Result<bool, ServerError> {
    keys.retain(|key| !barred.contains(key));
    let account: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM home_accounts
                        WHERE identity_key = ANY($1) AND suspended_at IS NULL)",
    )
    .bind(&keys)
    .fetch_one(&app.pool)
    .await?;
    if account {
        return Ok(true);
    }
    let keys = keys
        .iter()
        .filter_map(|key| PublicKey::from_bytes(key).ok());
    let members = app.community.members_of(&keys.collect::<Vec<_>>()).await;
    Ok(!members.is_empty())
}

/// `address`, one of this server's own, for someone signed in here who may
/// be told what `tell` says and came through the door `way`; `None` where
/// they would need a door that they don't have.
pub(crate) fn address_for(
    config: &Config,
    address: &str,
    tell: Tell,
    way: Option<&Door>,
) -> Option<String> {
    if !config.private || tell == Tell::Door {
        return Some(config.reached(address));
    }
    // One of those Caddy lets in now.
    let way = way.filter(|way| {
        let doors = [&config.door, &config.door_before];
        doors.into_iter().flatten().any(|door| door == *way)
    });
    let unchanged = config.reached(address) == address;
    match way {
        Some(way) => Some(config.through(way, address)),
        None => unchanged.then(|| address.to_owned()),
    }
}

/// The keys of everyone banned from `community`, this server's own, those
/// of their accounts here among them.
async fn barred(
    pool: &PgPool,
    community: &CommunityService,
) -> Result<HashSet<Vec<u8>>, ServerError> {
    crate::operator::all_keys_of(pool, community.banned().await).await
}

/// This server's door, for someone signed in here.
#[derive(Serialize, Deserialize, Debug)]
pub struct AccountDoor {
    /// Null where this server has none, and for an account banned from its
    /// community: what that one has goes on working until its owner ends it.
    pub door: Option<String>,
    /// Whether nobody gets in without it, so that links must carry it.
    pub private: bool,
}

fn account_door(app: &App, tell: Tell) -> impl IntoResponse + use<> {
    let door = app.config.door.as_ref().filter(|_| tell == Tell::Door);
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(AccountDoor {
            door: door.map(|d| d.as_str().to_owned()),
            private: app.config.private,
        }),
    )
}

/// What may be told to the account `name` ([`tell_for`]).
async fn tell_account(app: &App, name: &str) -> Result<Tell, ServerError> {
    let key: Vec<u8> = sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
        .bind(name)
        .fetch_one(&app.pool)
        .await?;
    let key = PublicKey::from_bytes(&key).map_err(|e| ServerError::Corrupt(e.to_string()))?;
    Ok(tell_for(app, &key).await)
}

/// `GET /v1/account/door`.
pub async fn own(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Failure> {
    let name = crate::account::signed_in(&app.pool, &headers).await?;
    Ok(account_door(&app, tell_account(&app, &name).await?))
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
    let name = crate::account::signed_in(&app.pool, &headers).await?;
    let mut tell = tell_account(&app, &name).await?;
    if let Some(door) = &app.config.door
        && Door::parse(&body.door).as_ref() == Some(door)
    {
        sqlx::query("UPDATE account_sessions SET door_known = $2 WHERE token_hash = $1")
            .bind(crate::account::bearer_hash(&headers)?)
            .bind(door.hash())
            .execute(&app.pool)
            .await?;
        // It has it.
        tell = Tell::Door;
    }
    Ok(account_door(&app, tell))
}

/// `member`'s app connected through this server's door.
pub(crate) async fn let_in(app: &App, member: &PublicKey) -> Result<(), sqlx::Error> {
    let door = app.config.door.as_ref().map(Door::hash);
    crate::identity::set_door_known(&app.pool, member.as_bytes().as_slice(), door).await?;
    Ok(())
}

async fn members_of(community: &CommunityService) -> HashSet<Vec<u8>> {
    community
        .inspect(|c| c.members.keys().map(PublicKey::to_vec).collect())
        .await
        .unwrap_or_default()
}

/// The invites `community` made that still work, by their entries.
async fn invites_of(community: &CommunityService, now: u64) -> Vec<i64> {
    let works = |c: &Community| {
        let invites = c.invites.values().filter(|i| {
            !i.revoked
                && (i.expires_at == 0 || i.expires_at >= now)
                && (i.max_uses == 0 || i.uses < i.max_uses)
                && !c.maker_out(i)
        });
        invites
            .map(|i| i64::try_from(i.created).unwrap_or(i64::MAX))
            .collect()
    };
    community.inspect(works).await.unwrap_or_default()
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
    let pool = crate::db::open(config).await?;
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
    let load = |space| {
        let (pool, here) = (pool.clone(), Some(config.domain.clone()));
        CommunityService::load_space(pool, crate::events::Events::new(1), space, None, here)
    };
    let community = load(0).await?;
    let barred = barred(&pool, &community).await?;
    let barred: Vec<Vec<u8>> = barred.into_iter().collect();
    // A device is one, however many sessions it left behind.
    let devices: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
             SELECT FROM account_sessions s JOIN home_accounts a USING (name)
             LEFT JOIN identities i USING (identity_key)
             WHERE s.expires_at > now() AND a.suspended_at IS NULL
               AND split_part(coalesce(i.address, '@' || $2), '@', 2) = $2
               AND a.identity_key <> ALL($3)
             GROUP BY s.name, coalesce(s.device_key, s.token_hash)
             HAVING NOT bool_or(s.door_known IS NOT DISTINCT FROM $1)) AS outside",
    )
    .bind(&door)
    .bind(&domain)
    .bind(&barred)
    .fetch_one(&pool)
    .await?;
    // Accounts signed in here that aren't told a new door.
    let banned: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM home_accounts a LEFT JOIN identities i USING (identity_key)
         WHERE a.identity_key = ANY($2) AND a.suspended_at IS NULL
           AND split_part(coalesce(i.address, '@' || $1), '@', 2) = $1
           AND EXISTS (SELECT 1 FROM account_sessions s
                       WHERE s.name = a.name AND s.expires_at > now())",
    )
    .bind(&domain)
    .bind(&barred)
    .fetch_one(&pool)
    .await?;
    let mut members = members_of(&community).await;
    let invites = invites_of(&community, now_seconds()).await;
    // Nor would the people of other servers who only share a conversation
    // hosted here.
    let hosted: Vec<i64> = sqlx::query_scalar("SELECT id FROM spaces ORDER BY id")
        .fetch_all(&pool)
        .await?;
    for space in hosted {
        let service = match load(space as u64).await {
            Ok(service) => service,
            // Nobody gets into one that can't be read.
            Err(ServerError::Corrupt(_)) => continue,
            Err(e) => return Err(e),
        };
        members.extend(members_of(&service).await);
    }
    for key in &barred {
        members.remove(key);
    }
    let members: Vec<Vec<u8>> = members.into_iter().collect();
    // Members whose app hasn't come through the door yet. At home here are
    // the accounts that haven't moved away, known also by the member keys
    // they showed; one who joined under a member key they never showed
    // counts here, and their devices above.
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
    let kept = crate::db::setting(&pool, LINKS).await?;
    let kept: Option<Links> = kept.and_then(|kept| serde_json::from_slice(&kept).ok());
    // Made while links carried this door; none, if they don't yet.
    let since = kept
        .filter(|links| links.door.as_ref() == Some(&door))
        .map(|links| links.since as f64);
    let invites: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM unnest($1::bigint[]) AS made (at)
         JOIN governance_log l ON l.space = 0 AND l.sequence = made.at
         WHERE $2::float8 IS NULL OR l.appended_at < to_timestamp($2)",
    )
    .bind(invites)
    .bind(since)
    .fetch_one(&pool)
    .await?;
    Ok(vec![
        format!("devices: {devices}"),
        format!("elsewhere: {elsewhere}"),
        format!("invites: {invites}"),
        format!("banned: {banned}"),
    ])
}
