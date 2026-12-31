//! People a crashed LiveKit still lists in calls.
//!
//! LiveKit keeps its rooms in Valkey, which outlives it. One that dies
//! never takes out the people it carried: once it is back it lists them as
//! before, and they would stay shown in the call until each joined and
//! left it again.
//!
//! Each round looks at the stored calls held here and asks LiveKit about
//! their people one by one, with a request that changes nothing and that
//! only the process carrying that person's media answers. It answers
//! whether or not they speak, are muted, only listen, or have lost their
//! connection to this server. Someone is taken for gone only when both
//! hold, in [`ROUNDS`] rounds running:
//!
//! - their device has no connection to this server (where processes share
//!   a Valkey, none of their devices has: that is all the others tell);
//! - nobody answers for them. A failure to ask is no answer either way,
//!   and starts the count again.
//!
//! Whoever is gone is left out of the call shown, and is still asked about:
//! an answer brings them back. This server deletes no room: once everyone
//! in one is gone, it asks LiveKit to take the room up again, and LiveKit
//! closes a room it finds empty by itself. One that somebody is in, or
//! joins meanwhile, goes on.
//!
//! Someone whose app stays open after such a crash, and neither joins again
//! nor closes it, stays shown: only their app could say they left.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use moose_crypto::keys::PublicKey;
use serde_json::{Value, json};

use crate::App;
use crate::calls::{parse_room, sign};
use crate::config::LiveKitConfig;

/// How often the people of calls are asked about.
pub const ROUND_INTERVAL: Duration = Duration::from_secs(30);
/// Rounds running without an answer before someone is taken for gone:
/// 3 minutes or more.
pub const ROUNDS: u32 = 7;
/// How long LiveKit keeps such a room open for someone to join.
const EMPTY_SECONDS: u32 = 10;
/// LiveKit itself waits 3 seconds for whoever carries a person.
const ASK_TIMEOUT: Duration = Duration::from_secs(10);

/// Unanswered rounds by room and LiveKit's own id for one stay in it: who
/// joins again gets a new one, so is never taken for who left before.
#[derive(Default)]
pub struct Crashed(Mutex<BTreeMap<String, BTreeMap<String, u32>>>);

/// What asking LiveKit about one person came to.
enum Asked {
    /// Their media is carried.
    Carried,
    /// Nobody carries them.
    Nobody,
    /// Neither can be told.
    Unclear,
}

struct Person {
    /// LiveKit's name for them (their device key) and for this stay.
    name: String,
    stay: String,
    /// None for someone this server never admitted.
    keys: Option<(PublicKey, PublicKey)>,
}

impl Crashed {
    /// Whether `participant`, as LiveKit lists them in `room`, is gone.
    pub fn gone(&self, room: &str, participant: &Value) -> bool {
        let stay = participant["sid"].as_str().unwrap_or_default();
        let rooms = self.0.lock().expect("crashed lock");
        rooms
            .get(room)
            .and_then(|people| people.get(stay))
            .is_some_and(|rounds| *rounds >= ROUNDS)
    }

    fn rounds(&self, room: &str) -> BTreeMap<String, u32> {
        let rooms = self.0.lock().expect("crashed lock");
        rooms.get(room).cloned().unwrap_or_default()
    }

    fn keep(&self, room: &str, people: BTreeMap<String, u32>) {
        let mut rooms = self.0.lock().expect("crashed lock");
        if people.is_empty() {
            rooms.remove(room);
        } else {
            rooms.insert(room.to_string(), people);
        }
    }

    /// Asks about everyone in the stored calls held here, once.
    pub async fn round(&self, app: &App) -> Result<(), String> {
        let Some(livekit) = app.calls.livekit_config() else {
            return Ok(());
        };
        let stored: Vec<String> =
            sqlx::query_scalar("SELECT room FROM call_rooms WHERE via IS NULL")
                .fetch_all(&app.pool)
                .await
                .map_err(|e| format!("reading the stored calls: {e}"))?;
        // And those no longer stored, since everyone in them is gone.
        let mut rooms: BTreeSet<String> = stored.into_iter().collect();
        rooms.extend(self.0.lock().expect("crashed lock").keys().cloned());
        let mut failed = Ok(());
        for room in rooms {
            if let Err(e) = self.look_at(app, livekit, &room).await {
                // Who was gone stays so; the others' count starts again.
                let mut people = self.rounds(&room);
                people.retain(|_, rounds| *rounds >= ROUNDS);
                self.keep(&room, people);
                failed = Err(format!("asking about a call: {e}"));
            }
        }
        failed
    }

    async fn look_at(&self, app: &App, livekit: &LiveKitConfig, room: &str) -> Result<(), String> {
        let Some((space, channel)) = parse_room(room) else {
            return Ok(());
        };
        let before = self.rounds(room);
        let people = listed(livekit, room).await?;
        let mut rounds = BTreeMap::new();
        let mut nobody = 0;
        for person in &people {
            let running = before.get(&person.stay).copied().unwrap_or(0);
            // Opening the app again later brings nobody back into a call.
            if running < ROUNDS && connected(app, space, person).await {
                continue;
            }
            match ask(livekit, room, &person.name).await {
                Asked::Nobody => {
                    nobody += 1;
                    rounds.insert(person.stay.clone(), running.saturating_add(1));
                }
                Asked::Unclear if running >= ROUNDS => {
                    rounds.insert(person.stay.clone(), running);
                }
                Asked::Unclear | Asked::Carried => {}
            }
        }
        let gone = |rounds: &BTreeMap<String, u32>| -> BTreeSet<String> {
            rounds
                .iter()
                .filter(|(_, n)| **n >= ROUNDS)
                .map(|(stay, _)| stay.clone())
                .collect()
        };
        let (was, now) = (gone(&before), gone(&rounds));
        self.keep(room, rounds);
        if was != now {
            tracing::info!(
                gone = now.len(),
                listed = people.len(),
                "people LiveKit lists in a call and no longer carries"
            );
            app.calls.recheck(space, Some(channel));
        }
        // Gone before this round, and nobody answered in it for any of them.
        let all = !people.is_empty()
            && nobody == people.len()
            && people.iter().all(|p| was.contains(&p.stay));
        if !all {
            return Ok(());
        }
        tracing::info!("nobody is left in a crashed LiveKit's room; having it closed");
        let body = json!({ "name": room, "empty_timeout": EMPTY_SECONDS });
        match call(livekit, "CreateRoom", room, body).await? {
            (status, _) if status.is_success() => Ok(()),
            (status, text) => Err(format!("CreateRoom answered {status}: {text}")),
        }
    }
}

/// Runs a round every [`ROUND_INTERVAL`] until the server stops.
pub fn spawn(app: Arc<App>) -> tokio::task::JoinHandle<()> {
    crate::upkeep::keep_running("looking for a crashed call server", move || {
        let app = app.clone();
        async move {
            let mut tick = tokio::time::interval(ROUND_INTERVAL);
            // A round that took long is never made up for by quick ones.
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                if let Err(error) = app.calls.crashed.round(&app).await {
                    tracing::warn!(%error, "looking for people a crashed LiveKit left in calls failed; retrying in 30 seconds");
                }
            }
        }
    })
}

/// Whether the person's device is connected to this server, or may be.
async fn connected(app: &App, space: u64, person: &Person) -> bool {
    let Some((identity, device)) = &person.keys else {
        return true;
    };
    // An app opens space 0 as it signs in, one of another server the
    // space it asks for.
    app.events.is_connected(0, device)
        || app.events.is_connected(space, device)
        // Other processes tell only whether an identity is connected.
        || (app.events.is_shared() && crate::bus::connected(app).await.contains(identity))
}

/// Who LiveKit lists in `room`.
async fn listed(livekit: &LiveKitConfig, room: &str) -> Result<Vec<Person>, String> {
    let (status, text) = call(livekit, "ListParticipants", room, json!({ "room": room })).await?;
    if !status.is_success() {
        return Err(format!("ListParticipants answered {status}: {text}"));
    }
    let answer: Value =
        serde_json::from_str(&text).map_err(|e| format!("ListParticipants: {e}"))?;
    let key = |text: Option<&str>| PublicKey::from_bytes(&URL_SAFE_NO_PAD.decode(text?).ok()?).ok();
    Ok(answer["participants"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| Person {
            name: p["identity"].as_str().unwrap_or_default().to_string(),
            stay: p["sid"].as_str().unwrap_or_default().to_string(),
            keys: key(p["name"].as_str()).zip(key(p["identity"].as_str())),
        })
        .collect())
}

/// Asks whoever carries `name` in `room` to change its subscriptions to
/// no tracks at all.
async fn ask(livekit: &LiveKitConfig, room: &str, name: &str) -> Asked {
    let nothing = json!({ "room": room, "identity": name, "track_sids": [], "subscribe": false });
    match call(livekit, "UpdateSubscriptions", room, nothing).await {
        Ok((status, _)) if status.is_success() => Asked::Carried,
        // How LiveKit says that no process took the request.
        Ok((status, text))
            if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
                && serde_json::from_str::<Value>(&text)
                    .is_ok_and(|v| v["code"] == "unavailable") =>
        {
            Asked::Nobody
        }
        Ok(_) | Err(_) => Asked::Unclear,
    }
}

async fn call(
    livekit: &LiveKitConfig,
    method: &str,
    room: &str,
    body: Value,
) -> Result<(reqwest::StatusCode, String), String> {
    let now = crate::gateway::now_seconds();
    let token = sign(
        &livekit.api_secret,
        &json!({
            "iss": livekit.api_key,
            "nbf": now.saturating_sub(60),
            "exp": now + 60,
            "video": { "roomAdmin": true, "roomCreate": method == "CreateRoom", "room": room },
        }),
    );
    let failed = |e: reqwest::Error| format!("{method}: {e}");
    let answer = reqwest::Client::builder()
        .timeout(ASK_TIMEOUT)
        .build()
        .map_err(failed)?
        .post(format!(
            "{}/twirp/livekit.RoomService/{method}",
            livekit.api_url
        ))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .map_err(failed)?;
    let status = answer.status();
    Ok((status, answer.text().await.map_err(failed)?))
}
