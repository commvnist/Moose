//! Calls: LiveKit tokens, who is in each call, and taking devices out of a
//! call when the log takes away their right to it.
//!
//! A call is a LiveKit room named `{space}.{channel}`. LiveKit is the record
//! of who is in a room; `call_rooms` keeps the last answer per room so
//! members connecting read it without asking LiveKit, and every change is
//! sent as `VoiceChanged` to the devices that may view the channel. Media
//! keys never reach the server: clients derive them from the call's own MLS
//! group.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use moose_crypto::keys::PublicKey;
use moose_log::community::Id;
use moose_log::permissions::Permissions;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::community::CommunityService;
use crate::config::LiveKitConfig;
use crate::error::{ApiError, ServerError};
use crate::identity::Session;
use crate::upkeep::keep_running;
use crate::{App, Outgoing, told};

/// How long a call token admits its holder to the room.
pub const TOKEN_SECONDS: u64 = 600;
/// How long one call to LiveKit's room service may take.
const API_TIMEOUT: Duration = Duration::from_secs(5);
/// How often every room is read again, so a lost webhook leaves a list
/// stale for no longer than this.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(300);
/// Spaces whose log moved, waiting to have their rooms checked.
const RECHECKS_WAITING: usize = 1024;
/// Permissions a device needs to be in a call at all.
const ENTITLED: Permissions = Permissions(Permissions::VIEW_CHANNEL.0 | Permissions::CONNECT.0);

/// Deletes what calls stored for `space`, in the caller's transaction.
pub(crate) async fn purge_space(
    tx: &mut sqlx::PgConnection,
    space: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM call_rooms WHERE space = $1")
        .bind(space)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// A call's room name.
pub fn room_name(space: u64, channel: Id) -> String {
    format!("{space}.{channel}")
}

/// The space and channel a room name gives, if it is one this server
/// makes (canonical decimal numbers only).
pub fn parse_room(name: &str) -> Option<(u64, Id)> {
    let (space, channel) = name.split_once('.')?;
    let space: u64 = space.parse().ok()?;
    let channel: Id = channel.parse().ok()?;
    (room_name(space, channel) == name).then_some((space, channel))
}

/// What a member may publish in a call, as LiveKit names track sources.
pub fn sources(permissions: Permissions) -> Vec<&'static str> {
    let mut sources = Vec::new();
    if permissions.contains(Permissions::SPEAK) {
        sources.push("microphone");
    }
    if permissions.contains(Permissions::VIDEO) {
        sources.push("camera");
    }
    if permissions.contains(Permissions::SHARE_SCREEN) {
        sources.push("screen_share");
        sources.push("screen_share_audio");
    }
    sources
}

/// Whether a member with `permissions` may be in the call at all.
pub fn entitled(permissions: Permissions) -> bool {
    permissions.contains(ENTITLED)
}

/// Said to whoever would need this server's newest door for a call and
/// isn't told it.
const NO_WAY: &str = "This server's link changed, and calls need the new one, which this account wasn't given. Ask the server's owner.";

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// An HS256 JWT over `claims`.
pub fn sign(secret: &str, claims: &Value) -> String {
    let header = b64(br#"{"alg":"HS256","typ":"JWT"}"#);
    let body = b64(claims.to_string().as_bytes());
    let signing = format!("{header}.{body}");
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(signing.as_bytes());
    format!("{signing}.{}", b64(&mac.finalize().into_bytes()))
}

/// The claims of an HS256 JWT signed with `secret` and issued by `key`,
/// current at `now`; `None` for anything else.
pub fn verify(secret: &str, key: &str, token: &str, now: u64) -> Option<Value> {
    let mut parts = token.split('.');
    let (header, body, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(header.as_bytes());
    mac.update(b".");
    mac.update(body.as_bytes());
    mac.verify_slice(&URL_SAFE_NO_PAD.decode(signature).ok()?)
        .ok()?;
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
    if header["alg"] != "HS256" {
        return None;
    }
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()?;
    let expires = claims["exp"].as_u64()?;
    let not_before = claims["nbf"].as_u64().unwrap_or(0);
    // A minute's grace either way for clocks that differ.
    if claims["iss"] != key || expires + 60 < now || not_before > now + 60 {
        return None;
    }
    Some(claims)
}

/// Calls to be read again and checked.
enum Recheck {
    /// Of a space, or only one channel's.
    Space(u64, Option<Id>),
    /// Every call.
    All,
}

/// The call service: present only when LiveKit is set up.
pub struct Calls {
    livekit: Option<LiveKit>,
    rechecks: tokio::sync::mpsc::Sender<Recheck>,
    waiting: std::sync::Mutex<Option<tokio::sync::mpsc::Receiver<Recheck>>>,
    /// Whether LiveKit was out of reach when last checked (health.rs).
    pub(crate) outage: crate::health::Outage,
}

struct LiveKit {
    config: LiveKitConfig,
    http: reqwest::Client,
}

/// A failure reaching LiveKit's room service.
#[derive(Debug, thiserror::Error)]
#[error("LiveKit's room service: {0}")]
pub struct CallError(String);

/// One participant as LiveKit lists it, read for what the server needs.
pub(crate) struct Participant {
    identity: PublicKey,
    device: PublicKey,
    /// The device key as LiveKit names the participant.
    name: String,
    sources: Vec<String>,
}

impl Calls {
    pub fn new(config: Option<LiveKitConfig>) -> Self {
        let (rechecks, waiting) = tokio::sync::mpsc::channel(RECHECKS_WAITING);
        Self {
            livekit: config.map(|config| LiveKit {
                config,
                http: reqwest::Client::builder()
                    .timeout(API_TIMEOUT)
                    .build()
                    .expect("an HTTP client"),
            }),
            rechecks,
            waiting: std::sync::Mutex::new(Some(waiting)),
            outage: crate::health::Outage::default(),
        }
    }

    pub fn available(&self) -> bool {
        self.livekit.is_some()
    }

    /// Whether LiveKit answers, with the key and secret set here.
    pub(crate) async fn check(&self) -> Result<(), CallError> {
        self.api("ListRooms", None, json!({})).await.map(|_| ())
    }

    pub fn unavailable() -> ApiError {
        ApiError::new(
            ErrorCode::Unavailable,
            "Voice isn't available on this server right now. Text keeps working.",
        )
    }

    /// Refuses a channel without calls, and a member not entitled to it.
    async fn entitlement(
        &self,
        community: &CommunityService,
        (identity, device): (&PublicKey, &PublicKey),
        channel: Id,
        now: u64,
    ) -> Result<Permissions, ApiError> {
        if !community.is_call_channel(channel).await {
            return Err(ApiError::new(
                ErrorCode::NotFound,
                "That channel has no calls. Pick a voice channel.",
            ));
        }
        let permissions = community.channel_permissions(identity, channel, now).await;
        // Also by the device, as for what is said there otherwise: one that
        // doesn't read the channel has no place in its call.
        if !entitled(permissions) || !community.is_reader(channel, device) {
            return Err(ApiError::new(
                ErrorCode::NotPermitted,
                "You don't have permission to join this call. Ask a server admin.",
            ));
        }
        Ok(permissions)
    }

    /// What `session`'s device joins `asked.channel`'s call in `community`'s
    /// space with, publishing what its permissions allow.
    pub async fn join(
        &self,
        app: &App,
        community: &CommunityService,
        session: &Session,
        asked: &pb::JoinVoice,
        now: u64,
    ) -> Result<pb::VoiceToken, ApiError> {
        let (identity, device, channel) = (&session.identity, &session.device, asked.channel);
        let Some(livekit) = &self.livekit else {
            return Err(Self::unavailable());
        };
        let permissions = self
            .entitlement(community, (identity, device), channel, now)
            .await?;
        let tell = crate::doors::tell_in(app, community, &session.identity).await;
        let livekit_url = crate::doors::address_for(
            &app.config,
            &livekit.config.public_url,
            tell,
            session.way.as_ref(),
        )
        .ok_or_else(|| ApiError::new(ErrorCode::NotPermitted, NO_WAY))?;
        let room = room_name(community.space(), channel);
        let sources = sources(permissions);
        let token = sign(
            &livekit.config.api_secret,
            &json!({
                "iss": livekit.config.api_key,
                "sub": b64(device.as_bytes()),
                "name": b64(identity.as_bytes()),
                "nbf": now.saturating_sub(60),
                "exp": now + TOKEN_SECONDS,
                "video": {
                    "room": room,
                    "roomJoin": true,
                    "canSubscribe": true,
                    "canPublish": !sources.is_empty(),
                    "canPublishData": false,
                    "canPublishSources": sources,
                },
            }),
        );
        // The room's list may have gone stale; read it again alongside.
        self.recheck(community.space(), Some(channel));
        Ok(pb::VoiceToken {
            livekit_url,
            token,
            room,
        })
    }

    /// Who is in each call of `community`'s space whose channel `device`
    /// may view, as last read from LiveKit.
    pub async fn voice(
        &self,
        app: &App,
        community: &CommunityService,
        device: &PublicKey,
    ) -> Result<pb::Voice, ServerError> {
        let rows: Vec<(i64, serde_json::Value)> = sqlx::query_as(
            "SELECT channel, participants FROM call_rooms WHERE space = $1 ORDER BY channel",
        )
        .bind(community.space() as i64)
        .fetch_all(&app.pool)
        .await?;
        let rooms = rows
            .into_iter()
            .filter(|(channel, _)| community.is_reader(*channel as u64, device))
            .map(|(channel, participants)| pb::VoiceChanged {
                channel: channel as u64,
                participants: stored_participants(&participants),
            })
            .collect();
        Ok(pb::Voice { rooms })
    }

    /// Whether somebody is in a call this server's LiveKit holds.
    pub async fn somebody_in_a_call(&self) -> Result<bool, CallError> {
        let listed = self.api("ListRooms", None, json!({})).await?;
        let mut rooms = listed["rooms"].as_array().into_iter().flatten();
        // Twirp's names; a room is empty for a while after its last one left.
        Ok(rooms.any(|room| room["num_participants"].as_u64().is_some_and(|n| n > 0)))
    }

    /// Asks for `space`'s rooms (or only `channel`'s) to be read again and
    /// checked against its log: asked after an entry is ordered there, and
    /// on joining a call, and on LiveKit's webhook. Never waits; a full queue
    /// drops the ask with a warning, and the next sweep covers it.
    pub fn recheck(&self, space: u64, channel: Option<Id>) {
        self.ask(Recheck::Space(space, channel));
    }

    /// Asks for every call to be checked, as [`Self::recheck`] does.
    pub(crate) fn recheck_all(&self) {
        self.ask(Recheck::All);
    }

    fn ask(&self, what: Recheck) {
        if self.livekit.is_some()
            && let Err(tokio::sync::mpsc::error::TrySendError::Full(_)) =
                self.rechecks.try_send(what)
        {
            tracing::warn!("call rechecks are backed up; this one waits for the next sweep");
        }
    }

    async fn api(&self, method: &str, room: Option<&str>, body: Value) -> Result<Value, CallError> {
        let livekit = self
            .livekit
            .as_ref()
            .ok_or(CallError("not set up".into()))?;
        let now = crate::gateway::now_seconds();
        let mut video = json!({ "roomList": true });
        if let Some(room) = room {
            video = json!({ "roomAdmin": true, "room": room });
        }
        let token = sign(
            &livekit.config.api_secret,
            &json!({
                "iss": livekit.config.api_key,
                "nbf": now.saturating_sub(60),
                "exp": now + 60,
                "video": video,
            }),
        );
        let url = format!(
            "{}/twirp/livekit.RoomService/{method}",
            livekit.config.api_url
        );
        let mut last = String::new();
        // One retry: the room service answers within the timeout or is down.
        for _ in 0..2 {
            let sent = livekit
                .http
                .post(&url)
                .bearer_auth(&token)
                .json(&body)
                .send()
                .await;
            match sent {
                Ok(response) if response.status().is_success() => {
                    return response
                        .json()
                        .await
                        .map_err(|e| CallError(format!("{method} answered unreadably: {e}")));
                }
                Ok(response) => {
                    let status = response.status();
                    let text = response.text().await.unwrap_or_default();
                    // A participant already gone needs nothing done. Any
                    // other 404 (a wrong address or method) is a failure.
                    if status == reqwest::StatusCode::NOT_FOUND
                        && serde_json::from_str::<Value>(&text)
                            .is_ok_and(|v| v["code"] == "not_found")
                    {
                        return Ok(json!({}));
                    }
                    last = format!("{method} answered {status}: {text}");
                    if status.is_client_error() {
                        break;
                    }
                }
                Err(e) => last = format!("{method}: {e}"),
            }
        }
        Err(CallError(last))
    }

    /// Reads `room` from LiveKit, takes out each participant the log no
    /// longer entitles, narrows what each may publish to what it may now,
    /// stores the result and tells the channel's viewers.
    pub async fn refresh_room(
        &self,
        app: &App,
        community: &CommunityService,
        channel: Id,
    ) -> Result<(), CallError> {
        let room = room_name(community.space(), channel);
        let db = |e: sqlx::Error| CallError(format!("storing a call: {e}"));
        // One reading of a room at a time, across processes: a reading
        // stored after a newer one would bring back who has left.
        let mut tx = app.pool.begin().await.map_err(db)?;
        lock_room(&mut tx, &room).await.map_err(db)?;
        let listed = self
            .api("ListParticipants", Some(&room), json!({ "room": room }))
            .await?;
        let now = crate::gateway::now_seconds();
        let mut kept = Vec::new();
        for value in listed["participants"].as_array().into_iter().flatten() {
            let participant = read_participant(value);
            let ended = match &participant {
                Some(p) => shut_out(&mut tx, community, &p.identity)
                    .await
                    .map_err(db)?,
                None => false,
            };
            let permissions = match &participant {
                Some(p) if community.is_member_device_of(&p.identity, &p.device).await => {
                    community
                        .channel_permissions(&p.identity, channel, now)
                        .await
                }
                _ => Permissions::NONE,
            };
            let name = value["identity"].as_str().unwrap_or_default();
            if ended || !entitled(permissions) || !community.is_call_channel(channel).await {
                tracing::info!("removing a participant the log no longer admits to a call");
                self.api(
                    "RemoveParticipant",
                    Some(&room),
                    json!({ "room": room, "identity": name }),
                )
                .await?;
                continue;
            }
            let Some(participant) = participant else {
                continue;
            };
            let allowed: Vec<String> = sources(permissions)
                .into_iter()
                .map(|s| s.to_ascii_uppercase())
                .collect();
            if !allowed.iter().all(|s| participant.sources.contains(s))
                || !participant.sources.iter().all(|s| allowed.contains(s))
            {
                self.api(
                    "UpdateParticipant",
                    Some(&room),
                    json!({
                        "room": room,
                        "identity": participant.name,
                        "permission": {
                            "canSubscribe": true,
                            "canPublish": !allowed.is_empty(),
                            "canPublishData": false,
                            "canPublishSources": allowed,
                        },
                    }),
                )
                .await?;
            }
            kept.push(participant);
        }
        let changed = store(&mut tx, community.space(), channel, &kept)
            .await
            .map_err(db)?;
        commit(app, tx, community, channel, changed.then_some(&*kept))
            .await
            .map_err(db)?;
        Ok(())
    }

    /// Checks every call of `space` (or only `channel`'s) against its log.
    async fn recheck_space(
        &self,
        app: &App,
        space: u64,
        only: Option<Id>,
    ) -> Result<(), CallError> {
        let service = match space {
            0 => None,
            s => match app.spaces.get(s).await {
                Ok(Some(service)) => Some(service),
                Ok(None) => return Ok(()),
                Err(e) => return Err(CallError(format!("loading space {s}: {e}"))),
            },
        };
        let community: &CommunityService = service.as_deref().unwrap_or(&app.community);
        if let Some(channel) = only {
            return self.refresh_room(app, community, channel).await;
        }
        // The rooms LiveKit has now, and those stored: a room joined a
        // moment ago may not be stored yet.
        let stored: Vec<i64> =
            sqlx::query_scalar("SELECT channel FROM call_rooms WHERE space = $1")
                .bind(space as i64)
                .fetch_all(&app.pool)
                .await
                .map_err(|e| CallError(e.to_string()))?;
        let mut channels: std::collections::BTreeSet<Id> =
            stored.into_iter().map(|c| c as u64).collect();
        let listed = self.api("ListRooms", None, json!({})).await?;
        channels.extend(
            listed["rooms"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|room| room["name"].as_str().and_then(parse_room))
                .filter(|&(s, _)| s == space)
                .map(|(_, channel)| channel),
        );
        let mut done = Ok(());
        for channel in channels {
            done = done.and(self.refresh_room(app, community, channel).await);
        }
        done
    }

    /// Reads every room LiveKit has, and forgets stored rooms it no longer
    /// has. One that fails holds up none of the others; the first failure is
    /// returned.
    pub async fn sweep(&self, app: &App) -> Result<(), CallError> {
        if self.livekit.is_none() {
            return Ok(());
        }
        let listed = self.api("ListRooms", None, json!({})).await?;
        let mut live = std::collections::BTreeSet::new();
        let mut done = Ok(());
        for room in listed["rooms"].as_array().into_iter().flatten() {
            let name = room["name"].as_str().unwrap_or_default();
            let Some((space, channel)) = parse_room(name) else {
                continue;
            };
            live.insert(room_name(space, channel));
            let service = match space {
                0 => None,
                s => match app.spaces.get(s).await {
                    Ok(Some(service)) => Some(service),
                    Ok(None) => continue,
                    Err(e) => {
                        tracing::warn!(error = %e, space = s, "loading a space to read its call failed; the next sweep retries");
                        continue;
                    }
                },
            };
            let community: &CommunityService = service.as_deref().unwrap_or(&app.community);
            done = done.and(self.refresh_room(app, community, channel).await);
        }
        let stored: Vec<(String, i64, i64)> =
            sqlx::query_as("SELECT room, space, channel FROM call_rooms")
                .fetch_all(&app.pool)
                .await
                .map_err(|e| CallError(e.to_string()))?;
        for (room, space, channel) in stored {
            if live.contains(&room) {
                continue;
            }
            let service = match space {
                0 => None,
                // A space that doesn't load has no one to tell; its row
                // goes once it does, or with the space.
                s => match app.spaces.get(s as u64).await {
                    Ok(Some(service)) => Some(service),
                    Ok(None) => continue,
                    Err(e) => {
                        tracing::warn!(error = %e, space = s, "loading a space to forget its call failed; the next sweep retries");
                        continue;
                    }
                },
            };
            let community: &CommunityService = service.as_deref().unwrap_or(&app.community);
            let forgotten = async {
                let mut tx = app.pool.begin().await?;
                lock_room(&mut tx, &room).await?;
                let changed = store(&mut tx, space as u64, channel as u64, &[]).await?;
                let told = changed.then_some(&[][..]);
                commit(app, tx, community, channel as u64, told).await
            };
            if let Err(e) = forgotten.await {
                done = done.and(Err(CallError(format!("forgetting a call: {e}"))));
            }
        }
        done
    }

    /// Checks the rooms of each space whose log moved, and every room each
    /// sweep interval, until the server stops.
    pub fn spawn(app: Arc<App>) -> Vec<tokio::task::JoinHandle<()>> {
        let Some(waiting) = app.calls.waiting.lock().expect("calls lock").take() else {
            return vec![];
        };
        if app.calls.livekit.is_none() {
            return vec![];
        }
        let rechecking = app.clone();
        let waiting = Arc::new(tokio::sync::Mutex::new(waiting));
        let recheck = keep_running("checking calls", move || {
            let (rechecking, waiting) = (rechecking.clone(), waiting.clone());
            async move {
                let calls = &rechecking.calls;
                let mut waiting = waiting.lock().await;
                while let Some(what) = waiting.recv().await {
                    let checked = match &what {
                        Recheck::Space(space, channel) => {
                            calls.recheck_space(&rechecking, *space, *channel).await
                        }
                        Recheck::All => calls.sweep(&rechecking).await,
                    };
                    if let Err(e) = checked {
                        tracing::warn!(error = %e, "checking calls failed; the next sweep retries");
                    }
                }
            }
        });
        let sweep = keep_running("reading calls", move || {
            let app = app.clone();
            async move {
                let mut tick = tokio::time::interval(SWEEP_INTERVAL);
                loop {
                    tick.tick().await;
                    // Where LiveKit doesn't answer, health.rs says so, once.
                    if let Err(e) = app.calls.sweep(&app).await
                        && app.calls.check().await.is_ok()
                    {
                        tracing::warn!(error = %e, "reading calls from LiveKit failed; retrying in 5 minutes");
                    }
                }
            }
        });
        vec![recheck, sweep]
    }
}

/// Holds `room` until `tx` ends.
async fn lock_room(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    room: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(room)
        .execute(&mut **tx)
        .await
        .map(|_| ())
}

/// Keeps `participants`, as LiveKit was read, as `channel`'s call, and says
/// whether that changed what was kept. An empty call is forgotten.
async fn store(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    space: u64,
    channel: Id,
    participants: &[Participant],
) -> Result<bool, sqlx::Error> {
    let room = room_name(space, channel);
    let stored: Vec<Value> = participants
        .iter()
        .map(|p| json!({ "identity": b64(p.identity.as_bytes()), "device": b64(p.device.as_bytes()) }))
        .collect();
    let previous: Option<Value> =
        sqlx::query_scalar("SELECT participants FROM call_rooms WHERE room = $1")
            .bind(&room)
            .fetch_optional(&mut **tx)
            .await?;
    if participants.is_empty() {
        sqlx::query("DELETE FROM call_rooms WHERE room = $1")
            .bind(&room)
            .execute(&mut **tx)
            .await?;
    } else {
        sqlx::query(
            "INSERT INTO call_rooms (room, space, channel, participants, updated_at)
             VALUES ($1, $2, $3, $4, now())
             ON CONFLICT (room) DO UPDATE SET participants = $4, updated_at = now()",
        )
        .bind(&room)
        .bind(space as i64)
        .bind(channel as i64)
        .bind(Value::Array(stored.clone()))
        .execute(&mut **tx)
        .await?;
    }
    Ok(previous.unwrap_or(Value::Array(vec![])) != Value::Array(stored))
}

/// Whether `identity`'s account here is suspended or was deleted, by any key
/// `community` knows it had.
async fn shut_out(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    community: &CommunityService,
    identity: &PublicKey,
) -> Result<bool, sqlx::Error> {
    let known = community.member_identity(identity).await;
    let keys = crate::operator::keys_of(identity, known.as_ref());
    let why = crate::operator::shut_out(&mut **tx, &keys).await?;
    Ok(why.is_some())
}

/// Commits `tx`, and tells the readers of `channel` who is in its call, where
/// that changed. The next look at the call finds nothing changed: where the
/// database's answer is lost, they are told of what is kept by then.
async fn commit(
    app: &App,
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    community: &CommunityService,
    channel: Id,
    changed: Option<&[Participant]>,
) -> Result<(), sqlx::Error> {
    let Some(kept) = changed else {
        return tx.commit().await;
    };
    let late = {
        let (pool, events, service) = (app.pool.clone(), app.events.clone(), community.handle());
        async move {
            let Some(service) = service else { return };
            while let Err(e) = tell_kept(&pool, &events, &service, channel).await {
                tracing::warn!(error = %e, "reading who is in a call failed; trying again");
                tokio::time::sleep(told::ASKED_EVERY).await;
            }
        }
    };
    told::commit(&app.pool, tx, late).await?;
    let participants = kept
        .iter()
        .map(|p| pb::VoiceParticipant {
            identity: p.identity.as_bytes().to_vec(),
            device: p.device.as_bytes().to_vec(),
        })
        .collect();
    tell(&app.events, community, channel, participants);
    Ok(())
}

async fn tell_kept(
    pool: &sqlx::PgPool,
    events: &crate::events::Events,
    community: &CommunityService,
    channel: Id,
) -> Result<(), sqlx::Error> {
    let room = room_name(community.space(), channel);
    let mut tx = pool.begin().await?;
    // Nobody stores, and tells, another reading meanwhile.
    lock_room(&mut tx, &room).await?;
    let kept: Option<Value> =
        sqlx::query_scalar("SELECT participants FROM call_rooms WHERE room = $1")
            .bind(&room)
            .fetch_optional(&mut *tx)
            .await?;
    let kept = kept.map(|kept| stored_participants(&kept));
    tell(events, community, channel, kept.unwrap_or_default());
    tx.commit().await
}

fn tell(
    events: &crate::events::Events,
    community: &CommunityService,
    channel: Id,
    participants: Vec<pb::VoiceParticipant>,
) {
    let Some(readers) = community.readers(channel) else {
        return;
    };
    events.send(Outgoing::to_readers(
        community.space(),
        &readers,
        pb::event::Event::VoiceChanged(pb::VoiceChanged {
            channel,
            participants,
        }),
    ));
}

pub(crate) fn read_participant(value: &Value) -> Option<Participant> {
    let name = value["identity"].as_str()?;
    let device = PublicKey::from_bytes(&URL_SAFE_NO_PAD.decode(name).ok()?).ok()?;
    let identity =
        PublicKey::from_bytes(&URL_SAFE_NO_PAD.decode(value["name"].as_str()?).ok()?).ok()?;
    let sources = value["permission"]["can_publish_sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect();
    Some(Participant {
        identity,
        device,
        name: name.to_string(),
        sources,
    })
}

fn stored_participants(value: &Value) -> Vec<pb::VoiceParticipant> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some(pb::VoiceParticipant {
                identity: URL_SAFE_NO_PAD.decode(p["identity"].as_str()?).ok()?,
                device: URL_SAFE_NO_PAD.decode(p["device"].as_str()?).ok()?,
            })
        })
        .collect()
}

/// `POST /v1/livekit/webhook`: LiveKit telling of a change in a room. Only
/// a request LiveKit signed over this body is read; the room it names is
/// then read again from LiveKit itself, so the body is trusted for nothing
/// but which room to look at.
pub async fn webhook(
    axum::extract::State(app): axum::extract::State<Arc<App>>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::http::StatusCode {
    use axum::http::StatusCode;
    let Some(livekit) = &app.calls.livekit else {
        return StatusCode::NOT_FOUND;
    };
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.strip_prefix("Bearer ").unwrap_or(v));
    let claims = token.and_then(|t| {
        verify(
            &livekit.config.api_secret,
            &livekit.config.api_key,
            t,
            crate::gateway::now_seconds(),
        )
    });
    let digest = STANDARD.encode(Sha256::digest(&body));
    if claims.is_none_or(|c| c["sha256"] != digest) {
        tracing::info!("refused a call webhook without LiveKit's signature over its body");
        return StatusCode::UNAUTHORIZED;
    }
    let Ok(event) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    // Read by the one worker that reads rooms, so a burst of webhooks
    // holds no more database connections than one.
    if let Some((space, channel)) = event["room"]["name"].as_str().and_then(parse_room) {
        app.calls.recheck(space, Some(channel));
    }
    StatusCode::OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_names_round_trip_and_refuse_other_spellings() {
        assert_eq!(room_name(3, 17), "3.17");
        assert_eq!(parse_room("3.17"), Some((3, 17)));
        for other in [
            "03.17", "3.017", "3.17.1", "3", "+3.17", "3.", ".17", "a.b", "3.-1",
        ] {
            assert_eq!(parse_room(other), None, "{other}");
        }
    }

    #[test]
    fn publishing_follows_speak_video_and_share_screen() {
        let p = |bits: &[Permissions]| Permissions(bits.iter().fold(0, |a, b| a | b.0));
        assert!(sources(p(&[Permissions::CONNECT])).is_empty());
        assert_eq!(sources(p(&[Permissions::SPEAK])), ["microphone"]);
        assert_eq!(sources(p(&[Permissions::VIDEO])), ["camera"]);
        assert_eq!(
            sources(p(&[Permissions::SHARE_SCREEN])),
            ["screen_share", "screen_share_audio"]
        );
        assert!(entitled(p(&[
            Permissions::VIEW_CHANNEL,
            Permissions::CONNECT
        ])));
        assert!(!entitled(p(&[
            Permissions::VIEW_CHANNEL,
            Permissions::SPEAK
        ])));
        assert!(!entitled(p(&[Permissions::CONNECT])));
    }

    #[test]
    fn a_token_verifies_only_with_its_secret_key_and_time() {
        let claims = json!({ "iss": "k", "exp": 1_000, "nbf": 900, "sha256": "x" });
        let token = sign("secret-one", &claims);
        assert_eq!(verify("secret-one", "k", &token, 950), Some(claims.clone()));
        assert_eq!(verify("secret-two", "k", &token, 950), None);
        assert_eq!(verify("secret-one", "other", &token, 950), None);
        assert_eq!(verify("secret-one", "k", &token, 1_061), None);
        assert_eq!(verify("secret-one", "k", &token, 839), None);
        let (head, rest) = token.split_once('.').unwrap();
        let none = format!("{}.{rest}", b64(br#"{"alg":"none"}"#));
        assert_eq!(verify("secret-one", "k", &none, 950), None);
        assert_ne!(head, b64(br#"{"alg":"none"}"#));
    }
}
