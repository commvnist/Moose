//! Content-free push: the home sends a Web Push (RFC 8030) to its
//! account's devices when something should notify them while the app is
//! closed. Record 0011 and design 0011 give the reasons.
//!
//! A device stores its subscription here (`PUT /v1/push/subscription`),
//! made with this server's VAPID key (`GET /v1/push/key`), and asks for a
//! wake token for each server it uses (`POST /v1/push/tokens`). A server
//! that stores a message for the device posts the token back here
//! (`POST /v1/push/wake`), and this server sends the push. The push is
//! encrypted to the device (RFC 8291) and always 64 bytes before
//! encryption: the token's id, which the device alone maps to a server,
//! and the kind of wake. It carries no content, sender or server name.
//!
//! The other half is here too: as any server, this one keeps, for each
//! device that asked (`SetWake`), its home and a token, and after storing
//! a message posts the token of each reader device it should wake, and
//! that isn't connected to this process, to that device's home: batched
//! per home, 100 to a request. One that is connected is woken later, if it
//! turns out to have vanished (missed.rs).
//!
//! A device is pushed at most once each 30 seconds for one place (a wake
//! token, or this server's own inbox) and 20 times a minute in all; a
//! mention or direct message after a wake for "all messages" still goes.
//! Pushes are sent
//! from a queue off the request path, accounts in turn and the slow ones
//! apart ([`crate::turns`]), as wakes are to homes; a full queue drops
//! them, logged, since a wake is only a hint: the device catches up when
//! opened.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::mpsc;

use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;
use moose_proto::v1::{self as pb, ErrorCode};

use crate::account::{Failure, bearer_hash, signed_in};
use crate::community::{CommunityService, Failure as Refusal, Mentioned, Mentioner};
use crate::config::Config;
use crate::error::ApiError;
use crate::error::ServerError;
use crate::gateway::client_ip;
use crate::identity::Session;
use crate::json::Json;
use crate::limits::{ClientLimiter, Limiter};
use crate::notify::places::{Places, stored_level};
use crate::public_only::{Names, PublicOnly};
use crate::{App, push_line, random_bytes};

/// The shortest time between two pushes to one device for one place: a
/// server it gave a wake token, or this one's own. By place, so that none
/// can keep the others' from going.
pub const PUSH_EVERY: Duration = Duration::from_secs(30);
/// The pushes one device gets a minute from all its places, and at once.
const PUSHES_PER_MINUTE: f64 = 20.0;
/// One push's whole request: connecting, the answer and its body.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Wake tokens one session keeps; past it the oldest go.
const TOKENS_PER_SESSION: i64 = 2000;
/// Wakes in one `POST /v1/push/wake`.
pub const WAKES_PER_REQUEST: usize = 100;
/// `POST /v1/push/wake` requests per sending network, each second and at
/// once: a server sends one per batch of up to 100 wakes.
const WAKE_PER_SECOND: f64 = 100.0;
const WAKE_BURST: f64 = 200.0;
/// The plaintext of every push, padded to this size.
const PAYLOAD_LEN: usize = 64;
/// How long a push service keeps an undelivered push: a day.
const TTL_SECONDS: u32 = 86_400;
/// A token's id, the part the device maps to a server.
const TOKEN_ID_LEN: usize = 8;
/// A whole token: its id, then 32 random bytes.
pub const TOKEN_LEN: usize = TOKEN_ID_LEN + 32;
/// How long a VAPID signature is valid (RFC 8292 allows up to 24 hours).
const VAPID_FOR: u64 = 12 * 3600;

/// How long a wake row lives unrenewed.
pub const WAKE_ROWS_KEPT_DAYS: i32 = 30;
/// Of this server's own devices, those woken by one query.
const OWN_AT_ONCE: usize = 1000;
/// One wake request to a home: connecting, the answer and its body.
const WAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// The most of a home's answer to wakes that is read: naming all 100 as
/// gone takes under 400 bytes. A member chooses their home, so it may be
/// any server.
const WAKES_ANSWER_BYTES: usize = 4096;
/// `SetWake` levels as stored. A row is at NONE only while some channel has
/// another level.
pub(crate) const LEVEL_NONE: i16 = 0;
pub(crate) const LEVEL_MENTIONS: i16 = 1;
pub(crate) const LEVEL_ALL: i16 = 2;

/// A wake's home, token, level and places.
type WakeRow = (String, Vec<u8>, i16, Vec<u8>);
/// The same after the device it is of.
type DeviceRow = (Vec<u8>, String, Vec<u8>, i16, Vec<u8>);

/// Why a device is woken. Serialized lowercase in requests and pushes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A conversation's message, or an inbox item.
    Message,
    /// A mention of the device's member (or @everyone, or a role it holds).
    Mention,
    /// Any message, where the device asked for every one.
    All,
    /// The account's password was changed. Only this server says so, of its
    /// own accounts: no request can ask for one.
    #[serde(skip_deserializing)]
    Account,
    /// A new sign-in to the account, as with `Account`.
    #[serde(skip_deserializing)]
    SignIn,
}

impl Kind {
    /// Mentions and direct messages go through a wait set by an "all" wake.
    fn urgent(self) -> bool {
        !matches!(self, Kind::All)
    }

    /// About the account's safety: these go whatever else holds pushes back.
    pub(crate) fn of_safety(self) -> bool {
        matches!(self, Kind::Account | Kind::SignIn)
    }

    pub(crate) const EVERY: [Kind; 5] = [
        Kind::Message,
        Kind::Mention,
        Kind::All,
        Kind::Account,
        Kind::SignIn,
    ];

    /// The kind `name` names.
    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::EVERY.into_iter().find(|kind| kind.name() == name)
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Message => "message",
            Kind::Mention => "mention",
            Kind::All => "all",
            Kind::Account => "account",
            Kind::SignIn => "sign-in",
        }
    }
}

/// What a message is to a device that may be woken for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// A conversation's.
    Direct,
    /// It mentions the device's member.
    Mention,
    /// A reply in a thread the device follows.
    Followed,
    /// Neither: only who asked for every message is woken.
    Other,
}

impl Why {
    /// The wake it makes for a device that asked for `level`.
    fn kind(self, level: i16) -> Option<Kind> {
        match self {
            _ if level == LEVEL_NONE => None,
            // Not a mention, which the push would call it.
            Why::Direct | Why::Followed => Some(Kind::Message),
            Why::Mention => Some(Kind::Mention),
            Why::Other => (level == LEVEL_ALL).then_some(Kind::All),
        }
    }
}

/// One push to send.
struct Job {
    /// The account session (its token's hash) whose subscription is pushed.
    session: Vec<u8>,
    kind: Kind,
    /// The id of the token that asked, if a server asked.
    token_id: Option<Vec<u8>>,
}

/// A stored subscription: its endpoint, browser key and auth secret.
/// Then whether its account has pushes held back now.
type StoredSubscription = (String, Vec<u8>, Vec<u8>, bool);

/// A session, by its token's hash, and a place it is pushed for: a wake
/// token's id, or empty for this server.
type SessionPlace = (Vec<u8>, Vec<u8>);

/// The home's push sender.
pub struct Push {
    key: p256::ecdsa::SigningKey,
    /// The VAPID public key, an uncompressed P-256 point.
    public: [u8; 65],
    /// `https://{domain}`, the `sub` of every VAPID signature.
    subject: String,
    /// For push services: HTTPS to public addresses only, unless
    /// `Config::push_any_endpoint` (tests).
    client: reqwest::Client,
    any_endpoint: bool,
    /// The look-ups of push services' names as devices give them.
    names: Names,
    /// When each session was last pushed for each place, and whether that
    /// push was urgent.
    recent: Mutex<HashMap<SessionPlace, (Instant, bool)>>,
    /// Each session's pushes, `PUSHES_PER_MINUTE`.
    by_session: Limiter<Vec<u8>>,
    /// Pushes waiting, each with its account.
    queue: mpsc::Sender<(String, Job)>,
    jobs: Mutex<Option<mpsc::Receiver<(String, Job)>>>,
    /// `POST /v1/push/wake` per sending network.
    pub wake_limits: ClientLimiter,
    /// When each device was last woken from each space here, and whether
    /// that wake was urgent.
    woken: Mutex<HashMap<(u64, PublicKey), (Instant, bool)>>,
    /// The wakes other servers asked for that wait to be made ([`Held`]).
    held: Held,
    /// Wakes to post, each with its device's home.
    outbound: mpsc::Sender<(String, Outbound)>,
    outbound_jobs: Mutex<Option<mpsc::Receiver<(String, Outbound)>>>,
}

/// A wake to post to a device's home: its token and kind.
type Outbound = (Vec<u8>, Kind);

/// By token, when a wake was last held back as its account was quiet, and of
/// what kind: the first urgent one's. Each is waited for ([`rested`]) and
/// made then.
type Held = Mutex<HashMap<Vec<u8>, (tokio::time::Instant, Kind)>>;

/// Notes that a wake of `kind` was held back now; whether none waits yet.
fn note_held(held: &Held, token: &[u8], kind: Kind) -> bool {
    let mut held = held.lock().expect("held lock");
    let before = held.get(token).map(|(_, kind)| *kind);
    let kind = before.filter(|k| k.urgent()).unwrap_or(kind);
    held.insert(token.to_vec(), (tokio::time::Instant::now(), kind));
    before.is_none()
}

/// Waits until the server that asked for `token`'s last held wake may ask
/// for another, and takes it: until then its device's messages come to
/// nothing here.
async fn rested(held: &Held, token: &[u8]) -> Kind {
    loop {
        let until = {
            let mut held = held.lock().expect("held lock");
            let (at, kind) = held[token];
            if at.elapsed() >= PUSH_EVERY {
                held.remove(token);
                return kind;
            }
            at + PUSH_EVERY
        };
        tokio::time::sleep_until(until).await;
    }
}

/// Whether a wake of `kind` for `key` goes now: none went within 30
/// seconds, or the last was not urgent and this one is. Records it if so.
fn fresh<K: Eq + std::hash::Hash + Clone>(
    recent: &Mutex<HashMap<K, (Instant, bool)>>,
    key: &K,
    kind: Kind,
) -> bool {
    let now = Instant::now();
    let mut recent = recent.lock().expect("recent lock");
    if recent.len() > 100_000 {
        recent.retain(|_, (at, _)| now.duration_since(*at) < PUSH_EVERY);
    }
    if let Some((at, urgent)) = recent.get(key)
        && now.duration_since(*at) < PUSH_EVERY
        && (*urgent || !kind.urgent())
    {
        return false;
    }
    recent.insert(key.clone(), (now, kind.urgent()));
    true
}

impl Push {
    /// Reads this server's VAPID key, making it on the first start.
    pub async fn load(pool: &PgPool, config: &Config) -> Result<Self, ServerError> {
        let offered = loop {
            // A random 32 bytes is a valid P-256 scalar but for about 1 in
            // 2^32 values.
            if let Ok(key) = p256::SecretKey::from_slice(&random_bytes::<32>()) {
                break key;
            }
        };
        sqlx::query(
            "INSERT INTO push_vapid (id, secret) VALUES (1, $1) ON CONFLICT (id) DO NOTHING",
        )
        .bind(offered.to_bytes().as_slice())
        .execute(pool)
        .await?;
        let secret: Vec<u8> = sqlx::query_scalar("SELECT secret FROM push_vapid WHERE id = 1")
            .fetch_one(pool)
            .await?;
        let secret = p256::SecretKey::from_slice(&secret)
            .map_err(|_| ServerError::Corrupt("the stored VAPID key is no P-256 key".into()))?;
        let key = p256::ecdsa::SigningKey::from(secret);
        let public: [u8; 65] = key
            .verifying_key()
            .to_encoded_point(false)
            .as_bytes()
            .try_into()
            .expect("an uncompressed P-256 point is 65 bytes");
        let client = outward(config.push_any_endpoint);
        let (queue, jobs) = mpsc::channel(crate::turns::WAITING);
        let (outbound, outbound_jobs) = mpsc::channel(crate::turns::WAITING);
        Ok(Self {
            key,
            public,
            subject: format!("https://{}", config.domain),
            client,
            any_endpoint: config.push_any_endpoint,
            names: Names::answered_by(config.push_look_up),
            recent: Mutex::new(HashMap::new()),
            by_session: Limiter::new(PUSHES_PER_MINUTE / 60.0, PUSHES_PER_MINUTE),
            queue,
            jobs: Mutex::new(Some(jobs)),
            wake_limits: ClientLimiter::new(WAKE_PER_SECOND, WAKE_BURST),
            woken: Mutex::new(HashMap::new()),
            held: Mutex::new(HashMap::new()),
            outbound,
            outbound_jobs: Mutex::new(Some(outbound_jobs)),
        })
    }

    /// Queues a push to `account`'s `session`'s subscription, unless one for
    /// the same place went within the last 30 seconds (an urgent one after a
    /// non-urgent one still goes) or the session had its pushes for now.
    /// Never waits.
    fn wake(&self, account: &str, session: Vec<u8>, kind: Kind, token_id: Option<Vec<u8>>) {
        // One about the account always goes: a message sent just before
        // must not be able to hold it back.
        if !kind.of_safety() {
            // Charged first, so that one it refuses isn't kept as sent.
            let Ok(charge) = self.by_session.charge(&session, Instant::now()) else {
                return;
            };
            let place = token_id.clone().unwrap_or_default();
            if !fresh(&self.recent, &(session.clone(), place), kind) {
                return;
            }
            charge.keep();
        }
        let job = Job {
            session,
            kind,
            token_id,
        };
        if let Err(e) = self.queue.try_send((account.to_owned(), job)) {
            tracing::warn!(error = %e, "push queue full; push dropped (the device catches up when opened)");
        }
    }

    /// Wakes every device of the account `name` that has a subscription.
    pub async fn wake_account(&self, pool: &PgPool, name: &str, kind: Kind) {
        self.wake_account_but(pool, name, kind, &[]).await;
    }

    /// As `wake_account`, leaving out the session whose token hashes to
    /// `but`.
    pub async fn wake_account_but(&self, pool: &PgPool, name: &str, kind: Kind, but: &[u8]) {
        let sessions: Result<Vec<Vec<u8>>, _> = sqlx::query_scalar(
            "SELECT p.session FROM push_subscriptions p
             JOIN account_sessions s ON s.token_hash = p.session
             JOIN home_accounts a ON a.name = s.name
             WHERE s.name = $1 AND s.expires_at > now() AND p.session <> $2
               AND ($3 OR NOT coalesce(a.quiet_until > now(), false))",
        )
        .bind(name)
        .bind(but)
        .bind(kind.of_safety())
        .fetch_all(pool)
        .await;
        match sessions {
            Ok(sessions) => {
                for session in sessions {
                    self.wake(name, session, kind, None);
                }
            }
            Err(e) => tracing::warn!(error = %e, "reading subscriptions to wake failed"),
        }
    }

    /// The push's plaintext: the token's id and the kind, as JSON padded
    /// with spaces to 64 bytes.
    fn payload(kind: Kind, token_id: Option<&[u8]>) -> Vec<u8> {
        let id = token_id.map(|t| B64.encode(t)).unwrap_or_default();
        let mut text = format!(r#"{{"t":"{id}","k":"{}"}}"#, kind.name()).into_bytes();
        debug_assert!(text.len() <= PAYLOAD_LEN);
        text.resize(PAYLOAD_LEN, b' ');
        text
    }

    /// A VAPID `Authorization` value for a push to `endpoint`.
    fn vapid(&self, endpoint: &reqwest::Url, now: u64) -> String {
        use p256::ecdsa::signature::Signer;
        let audience = endpoint.origin().ascii_serialization();
        let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = B64.encode(
            serde_json::json!({ "aud": audience, "exp": now + VAPID_FOR, "sub": self.subject })
                .to_string(),
        );
        let signed = format!("{header}.{claims}");
        let signature: p256::ecdsa::Signature = self.key.sign(signed.as_bytes());
        format!(
            "vapid t={signed}.{}, k={}",
            B64.encode(signature.to_bytes()),
            B64.encode(self.public)
        )
    }

    /// Sends one queued push, deleting the subscription when its push
    /// service says it is gone.
    async fn send(&self, app: &App, job: Job) {
        let pool = &app.pool;
        let row: Result<Option<StoredSubscription>, _> = sqlx::query_as(
            "SELECT p.endpoint, p.p256dh, p.auth, coalesce(a.quiet_until > now(), false)
             FROM push_subscriptions p
             JOIN account_sessions s ON s.token_hash = p.session
             JOIN home_accounts a ON a.name = s.name
             WHERE p.session = $1 AND s.expires_at > now()",
        )
        .bind(&job.session)
        .fetch_optional(pool)
        .await;
        let (endpoint, p256dh, auth) = match row {
            // Asked for before the quiet time began: it isn't sent, nor
            // counts as sent, so the first one after it goes.
            Ok(Some((.., true))) if !job.kind.of_safety() => {
                let place = (job.session, job.token_id.unwrap_or_default());
                self.recent.lock().expect("recent lock").remove(&place);
                return;
            }
            Ok(Some((endpoint, p256dh, auth, _))) => (endpoint, p256dh, auth),
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(error = %e, "reading a subscription to push failed; push dropped");
                return;
            }
        };
        if let Some(line) = push_line::of_stored(&endpoint) {
            let place = job.token_id.unwrap_or_default();
            if let Err(e) = push_line::keep(app, &job.session, &line, job.kind, &place).await {
                tracing::warn!(error = %e, "keeping a push for a phone's line failed; push dropped");
            }
            return;
        }
        let Ok(url) = reqwest::Url::parse(&endpoint) else {
            tracing::warn!("a stored push endpoint doesn't parse; push dropped");
            return;
        };
        let Some(body) = sealed(&p256dh, &auth, job.kind, job.token_id.as_deref()) else {
            return;
        };
        let urgency = if job.kind.urgent() { "high" } else { "normal" };
        let answer = self
            .client
            .post(url.clone())
            .header("TTL", TTL_SECONDS.to_string())
            .header("Urgency", urgency)
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header(
                "Authorization",
                self.vapid(&url, crate::gateway::now_seconds()),
            )
            .body(body)
            .send()
            .await;
        let status = match answer {
            Ok(answer) => answer.status(),
            Err(e) => {
                let service = service(&url);
                // Not the address itself: it is the device's alone.
                let e = e.without_url();
                tracing::warn!(service, error = %e, "push service unreachable; push dropped");
                return;
            }
        };
        if status.is_success() {
            return;
        }
        if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
            if let Err(e) =
                sqlx::query("DELETE FROM push_subscriptions WHERE session = $1 AND endpoint = $2")
                    .bind(&job.session)
                    .bind(&endpoint)
                    .execute(pool)
                    .await
            {
                tracing::warn!(error = %e, "deleting a gone push subscription failed");
            }
        } else {
            tracing::warn!(service = service(&url), %status, "push service refused a push; dropped");
        }
    }
}

/// A push of `kind` for the place `token_id` names, encrypted to a
/// subscription's keys; None, logged, where that can't be.
pub(crate) fn sealed(
    p256dh: &[u8],
    auth: &[u8],
    kind: Kind,
    token_id: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let (Ok(ua_public), Ok(auth)) = (<[u8; 65]>::try_from(p256dh), <[u8; 16]>::try_from(auth))
    else {
        tracing::warn!("stored push keys are the wrong size; push dropped");
        return None;
    };
    let plaintext = Push::payload(kind, token_id);
    loop {
        let Ok(ephemeral) = p256::SecretKey::from_slice(&random_bytes::<32>()) else {
            continue;
        };
        match crypto::encrypt(&ua_public, &auth, &plaintext, &ephemeral, random_bytes()) {
            Ok(body) => return Some(body),
            Err(e) => {
                tracing::warn!(error = e, "encrypting a push failed; push dropped");
                return None;
            }
        }
    }
}

/// The push service at `url` as the log names it: one that very many use, by
/// its name. Any other may be one person's own, so its name would say whose
/// device it was.
fn service(url: &reqwest::Url) -> &'static str {
    const KNOWN: [&str; 5] = [
        "fcm.googleapis.com",
        "push.services.mozilla.com",
        "push.apple.com",
        "notify.windows.com",
        "ntfy.sh",
    ];
    let host = url.host_str().unwrap_or_default();
    let known = KNOWN.into_iter().find(|known| {
        let before = host.strip_suffix(known);
        before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
    });
    known.unwrap_or("another")
}

/// Sends queued pushes until the server stops.
pub async fn run(app: Arc<App>) {
    let Some(jobs) = app.push.jobs.lock().expect("jobs lock").take() else {
        return;
    };
    crate::turns::run(jobs, 1, "pushes", |_, batch| {
        let app = app.clone();
        async move {
            for job in batch {
                app.push.send(&app, job).await;
            }
        }
    })
    .await;
}

// -- HTTP: the device's subscription and tokens --------------------------------

/// The session a request's bearer token names, once it is signed in.
async fn session_of(app: &App, headers: &HeaderMap) -> Result<Vec<u8>, Failure> {
    signed_in(&app.pool, headers).await?;
    bearer_hash(headers)
}

#[derive(Serialize, Deserialize, Debug)]
pub struct VapidKey {
    pub key: String,
}

/// `GET /v1/push/key`: the VAPID public key subscriptions are made with.
pub async fn key(State(app): State<Arc<App>>) -> Json<VapidKey> {
    Json(VapidKey {
        key: B64.encode(app.push.public),
    })
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Subscription {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

/// What sends to such addresses: to public ones only, without following
/// where an answer points, unless `any_endpoint` (tests).
pub(crate) fn outward(any_endpoint: bool) -> reqwest::Client {
    let builder = reqwest::Client::builder()
        .timeout(SEND_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        // A proxy would choose the address itself.
        .no_proxy();
    if any_endpoint {
        builder.build()
    } else {
        builder
            .https_only(true)
            .dns_resolver(Arc::new(PublicOnly))
            .build()
    }
    .expect("an HTTP client")
}

/// `s` as it is stored, its endpoint, key and secret, if pushes may go there:
/// over HTTPS to a host given by name, unless `any_endpoint`.
pub(crate) fn checked(
    s: &Subscription,
    any_endpoint: bool,
) -> Option<(reqwest::Url, Vec<u8>, Vec<u8>)> {
    let url = crate::config::address(&s.endpoint, any_endpoint)?;
    let (p256dh, auth) = keys(s)?;
    Some((url, p256dh, auth))
}

/// The key and secret of `s`, if they are such.
fn keys(s: &Subscription) -> Option<(Vec<u8>, Vec<u8>)> {
    let p256dh = B64.decode(&s.p256dh).ok()?;
    let auth = B64.decode(&s.auth).ok()?;
    let whole =
        auth.len() == 16 && p256dh.len() == 65 && p256::PublicKey::from_sec1_bytes(&p256dh).is_ok();
    whole.then_some((p256dh, auth))
}

/// `PUT /v1/push/subscription`: replaces the session's subscription.
pub async fn subscribe(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(s): Json<Subscription>,
) -> Result<StatusCode, Failure> {
    let person = signed_in(&app.pool, &headers).await?;
    let session = bearer_hash(&headers)?;
    let invalid = || Failure::bad_request("That push subscription isn't valid.");
    if let Some(line) = push_line::given(&s.endpoint) {
        let (p256dh, auth) = keys(&s).ok_or_else(invalid)?;
        store(&app, &session, &push_line::stored(&line), &p256dh, &auth).await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    let (url, p256dh, auth) = checked(&s, app.push.any_endpoint).ok_or_else(invalid)?;
    // Nothing would ever arrive there, and the person would never learn why.
    let host = url.host_str().unwrap_or_default();
    if !app.push.any_endpoint && app.push.names.only_private(&person, host).await {
        return Err(Failure::new(
            StatusCode::FORBIDDEN,
            ErrorCode::NotPermitted,
            "This server finds no public address for that push service, and sends pushes to no other.",
        ));
    }
    store(&app, &session, url.as_str(), &p256dh, &auth).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stores a session's subscription, and ends the line of the one before.
async fn store(
    app: &App,
    session: &[u8],
    endpoint: &str,
    p256dh: &[u8],
    auth: &[u8],
) -> Result<(), Failure> {
    let mut tx = app.pool.begin().await?;
    let before: Option<String> =
        sqlx::query_scalar("SELECT endpoint FROM push_subscriptions WHERE session = $1")
            .bind(session)
            .fetch_optional(&mut *tx)
            .await?;
    if push_line::of_stored(endpoint).is_some() {
        // The phone's earlier sign-in, to the same account or over.
        sqlx::query(
            "DELETE FROM push_subscriptions p USING account_sessions old, account_sessions new
             WHERE p.endpoint = $1 AND p.session <> $2 AND old.token_hash = p.session
               AND new.token_hash = $2 AND (old.name = new.name OR old.expires_at <= now())",
        )
        .bind(endpoint)
        .bind(session)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO push_subscriptions (session, endpoint, p256dh, auth, updated_at)
         VALUES ($1, $2, $3, $4, now())
         ON CONFLICT (session) DO UPDATE SET endpoint = $2, p256dh = $3, auth = $4, updated_at = now()",
    )
    .bind(session)
    .bind(endpoint)
    .bind(p256dh)
    .bind(auth)
    .execute(&mut *tx)
    .await
    .map_err(|e| match e.as_database_error() {
        // Someone else's line. That it is one, its token told them already.
        Some(why) if why.is_unique_violation() => Failure::new(
            StatusCode::CONFLICT,
            ErrorCode::AlreadyDone,
            "That line belongs to another account. Turn notifications off and on again.",
        ),
        _ => e.into(),
    })?;
    tx.commit().await?;
    look_again(app, before);
    Ok(())
}

async fn endpoint_of(app: &App, session: &[u8]) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT endpoint FROM push_subscriptions WHERE session = $1")
        .bind(session)
        .fetch_optional(&app.pool)
        .await
}

/// Has the line of a subscription that changed or went look at it.
fn look_again(app: &App, endpoint: Option<String>) {
    if let Some(line) = endpoint.as_deref().and_then(push_line::of_stored) {
        app.lines.look(&line);
    }
}

/// `DELETE /v1/push/subscription`: removes it, if any.
pub async fn unsubscribe(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<StatusCode, Failure> {
    let session = session_of(&app, &headers).await?;
    let before = endpoint_of(&app, &session).await?;
    sqlx::query("DELETE FROM push_subscriptions WHERE session = $1")
        .bind(&session)
        .execute(&app.pool)
        .await?;
    look_again(&app, before);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Token {
    /// The token's id, as pushes name it.
    pub id: String,
    /// The whole token, to give one server.
    pub token: String,
}

/// `POST /v1/push/tokens`: a new wake token for the session's device.
pub async fn token(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Token>, Failure> {
    let session = session_of(&app, &headers).await?;
    let token: [u8; TOKEN_LEN] = random_bytes();
    let id = &token[..TOKEN_ID_LEN];
    let mut tx = app.pool.begin().await?;
    sqlx::query(
        "INSERT INTO push_tokens (id, hash, session, created_at) VALUES ($1, $2, $3, now())",
    )
    .bind(id)
    .bind(Sha256::digest(token).as_slice())
    .bind(&session)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM push_tokens WHERE id IN (
             SELECT id FROM push_tokens WHERE session = $1
             ORDER BY created_at DESC, id OFFSET $2)",
    )
    .bind(&session)
    .bind(TOKENS_PER_SESSION)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(Token {
        id: B64.encode(id),
        token: B64.encode(token),
    }))
}

// -- HTTP: wakes from servers ---------------------------------------------------

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Wake {
    pub token: String,
    pub kind: Kind,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Wakes {
    pub wakes: Vec<Wake>,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct WakesAnswer {
    /// The places in `wakes` of tokens this server doesn't know.
    pub gone: Vec<usize>,
}

/// `POST /v1/push/wake`: wakes each token's device. The token is the
/// capability: no session, no signature.
pub async fn wake(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(w): Json<Wakes>,
) -> Result<Json<WakesAnswer>, Failure> {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    app.push
        .wake_limits
        .take(ip, Instant::now())
        .map_err(Failure::limited)?;
    if w.wakes.len() > WAKES_PER_REQUEST {
        return Err(Failure::bad_request("Send at most 100 wakes at once."));
    }
    let mut tokens = Vec::with_capacity(w.wakes.len());
    for wake in &w.wakes {
        let token = B64
            .decode(&wake.token)
            .ok()
            .filter(|t| t.len() == TOKEN_LEN)
            .ok_or_else(|| Failure::bad_request("A wake token isn't valid."))?;
        tokens.push((token, wake.kind));
    }
    Ok(Json(WakesAnswer {
        gone: {
            let woken = wake_tokens(&app, &tokens).await?;
            for index in woken.held {
                wake_later(&app, tokens[index].clone());
            }
            woken.gone
        },
    }))
}

/// Wakes the device of `token`, held back now as its account is quiet, once
/// the server that asked may ask for it again, if it isn't quiet by then:
/// what it had to say meanwhile it kept to itself, as it isn't told.
fn wake_later(app: &Arc<App>, (token, kind): (Vec<u8>, Kind)) {
    if !note_held(&app.push.held, &token, kind) {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let kind = rested(&app.push.held, &token).await;
        if let Err(e) = wake_tokens(&app, &[(token, kind)]).await {
            tracing::warn!(error = %e, "waking a device after its quiet time failed");
        }
    });
}

/// The places of tokens that weren't woken.
#[derive(Default)]
struct Unwoken {
    /// This server doesn't know them (never made, or their session ended).
    gone: Vec<usize>,
    /// Their account is quiet.
    held: Vec<usize>,
}

/// Wakes each token's device.
async fn wake_tokens(app: &App, tokens: &[(Vec<u8>, Kind)]) -> Result<Unwoken, ServerError> {
    let ids: Vec<Vec<u8>> = tokens
        .iter()
        .map(|(t, _)| t[..TOKEN_ID_LEN].to_vec())
        .collect();
    type Row = (Vec<u8>, Vec<u8>, Vec<u8>, String, bool);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT t.id, t.hash, t.session, s.name, coalesce(a.quiet_until > now(), false)
         FROM push_tokens t
         JOIN account_sessions s ON s.token_hash = t.session
         JOIN home_accounts a ON a.name = s.name
         WHERE t.id = ANY($1) AND s.expires_at > now()",
    )
    .bind(&ids)
    .fetch_all(&app.pool)
    .await?;
    let known: HashMap<Vec<u8>, Row> = rows.into_iter().map(|row| (row.0.clone(), row)).collect();
    let mut unwoken = Unwoken::default();
    for (index, (token, kind)) in tokens.iter().enumerate() {
        let id = &token[..TOKEN_ID_LEN];
        match known.get(id) {
            Some((_, hash, session, account, quiet))
                if hash.as_slice() == Sha256::digest(token).as_slice() =>
            {
                // Held back, and answered as any other: who asks isn't told.
                if *quiet {
                    unwoken.held.push(index);
                } else {
                    app.push
                        .wake(account, session.clone(), *kind, Some(id.to_vec()));
                }
            }
            _ => unwoken.gone.push(index),
        }
    }
    Ok(unwoken)
}

// -- Gateway: devices' wakes here -----------------------------------------------

/// Answers `SetWake`: keeps (or, with an empty token, or level NONE and no
/// channel that notifies, drops) this device's wake in this space, naming
/// the member's home as the log does.
pub async fn set_wake(
    app: &App,
    community: &CommunityService,
    session: &Session,
    w: &pb::SetWake,
) -> Result<(), Refusal> {
    let level = stored_level(w.level)?;
    let places = Places::parse(w)?;
    let keep = !w.token.is_empty() && (level != LEVEL_NONE || places.any_loud());
    if keep && w.token.len() != TOKEN_LEN {
        return Err(ApiError::malformed().into());
    }
    if !community
        .is_member_device_of(&session.identity, &session.device)
        .await
    {
        return Err(ApiError::not_permitted().into());
    }
    let space = community.space() as i64;
    let device = session.device.as_bytes().as_slice();
    match keep {
        true => {
            let Some(home) = community.home_of(&session.identity).await else {
                return Err(ApiError::not_permitted().into());
            };
            sqlx::query(
                "INSERT INTO push_wakes (space, device, home, token, level, places, updated_at)
                 VALUES ($1, $2, $3, $4, $5, $6, now())
                 ON CONFLICT (space, device) DO UPDATE
                 SET home = $3, token = $4, level = $5, places = $6, updated_at = now()",
            )
            .bind(space)
            .bind(device)
            .bind(home.to_string())
            .bind(&w.token)
            .bind(level)
            .bind(Places::kept(w))
            .execute(&app.pool)
            .await
            .map_err(ServerError::from)?;
        }
        false => {
            sqlx::query("DELETE FROM push_wakes WHERE space = $1 AND device = $2")
                .bind(space)
                .bind(device)
                .execute(&app.pool)
                .await
                .map_err(ServerError::from)?;
        }
    }
    Ok(())
}

/// After a message `sender` sent in `community` was stored (`None` when
/// sent sealed): queues a wake for each reader device with a wake here
/// that isn't the sender's own nor connected to this process, as design
/// 0011 says. Never fails:
/// a wake is a hint, so a failure is logged.
pub async fn after_message(
    app: &Arc<App>,
    community: &CommunityService,
    sender: Mentioner<'_>,
    m: &pb::SendMessage,
    now: u64,
) {
    if m.control || m.quiet || !m.deletes.is_empty() {
        return;
    }
    let space = community.space();
    let rows: Vec<DeviceRow> = match sqlx::query_as(
        "SELECT device, home, token, level, places FROM push_wakes WHERE space = $1",
    )
    .bind(space as i64)
    .fetch_all(&app.pool)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, space, "reading devices to wake failed; no wakes for this message");
            return;
        }
    };
    if rows.is_empty() {
        return;
    }
    let Some(readers) = community.readers(m.channel) else {
        return;
    };
    let here = app.config.domain.to_string();
    // This server's own devices are woken without a place in the queue to
    // other homes: it may be the home of most of a community.
    let (mut own, mut places) = (Vec::new(), Vec::new());
    let hints = m.wake.clone().unwrap_or_default();
    let mentioned = community.mentioned(sender, m.channel, &hints, now).await;
    for (device, home, token, level, chosen) in rows {
        let Ok(device) = PublicKey::from_bytes(&device) else {
            continue;
        };
        let Some(identity) = readers.devices.get(&device) else {
            continue;
        };
        if matches!(sender, Mentioner::Known(sender) if sender == identity) {
            continue;
        }
        let why = match &mentioned {
            None => Why::Direct,
            Some(Mentioned::Everyone) => Why::Mention,
            Some(Mentioned::These(named)) if named.contains(identity) => Why::Mention,
            Some(_) => Why::Other,
        };
        let chosen = Places::of_row(&chosen);
        let heard = chosen.why(m.channel, m.thread, why);
        let Some(kind) = heard.and_then(|why| why.kind(chosen.level(m.channel, level))) else {
            continue;
        };
        if app.events.is_connected(space, &device) {
            app.missed.waits(space, &device, m.channel, m.thread, why);
            continue;
        }
        if !fresh(&app.push.woken, &(space, device), kind) {
            continue;
        }
        if home == here {
            own.push((token, kind));
            places.push((space, device));
            continue;
        }
        if let Err(e) = app.push.outbound.try_send((home, (token, kind))) {
            tracing::warn!(error = %e, "wake queue full; wake dropped (the device catches up when opened)");
        }
    }
    if !own.is_empty() {
        let app = app.clone();
        tokio::spawn(async move {
            for (batch, places) in own.chunks(OWN_AT_ONCE).zip(places.chunks(OWN_AT_ONCE)) {
                wake_own(&app, batch, places).await;
            }
        });
    }
}

/// Wakes `device`, which seemed connected, for the messages of `missed` it
/// missed in `space`, having had everything until `since`: as it asks to be
/// woken now, and only for channels it may still read. Until when to wait,
/// where it was woken for something it has just before that.
pub(crate) async fn wake_missed(
    app: &App,
    space: u64,
    device: &PublicKey,
    missed: &[(tokio::time::Instant, u64, u64, Why)],
    since: Instant,
) -> Option<Instant> {
    let row: Result<Option<WakeRow>, _> = sqlx::query_as(
        "SELECT home, token, level, places FROM push_wakes WHERE space = $1 AND device = $2",
    )
    .bind(space as i64)
    .bind(device.as_bytes().as_slice())
    .fetch_optional(&app.pool)
    .await;
    let (home, token, level, places) = match row {
        Ok(row) => row?,
        Err(e) => {
            tracing::warn!(error = %e, space, "reading a device to wake late failed; no wake for it");
            return None;
        }
    };
    let conversation = match space {
        0 => None,
        _ => Some(app.spaces.get(space).await.ok()??),
    };
    let community: &CommunityService = conversation.as_deref().unwrap_or(&app.community);
    let places = Places::of_row(&places);
    let kinds = missed.iter().filter_map(|(_, channel, thread, why)| {
        let readers = community.readers(*channel)?;
        let why = places.why(*channel, *thread, *why)?;
        let kind = why.kind(places.level(*channel, level))?;
        readers.devices.contains_key(device).then_some(kind)
    });
    let kind = kinds.max_by_key(|kind| kind.urgent())?;
    let key = (space, *device);
    if !fresh(&app.push.woken, &key, kind) {
        let woken = app.push.woken.lock().expect("recent lock");
        // Woken since it vanished, it was told that there is something.
        return woken
            .get(&key)
            .filter(|(at, _)| *at < since)
            .map(|(at, _)| *at + PUSH_EVERY);
    }
    if home == app.config.domain.to_string() {
        wake_own(app, &[(token, kind)], &[key]).await;
    } else if let Err(e) = app.push.outbound.try_send((home, (token, kind))) {
        tracing::warn!(error = %e, "wake queue full; wake dropped (the device catches up when opened)");
    }
    None
}

/// Wakes devices whose home is this server, each in its space of `places`,
/// and forgets the rows of tokens it doesn't know. One held back doesn't
/// count as woken, so the first message after the quiet time wakes it.
async fn wake_own(app: &App, batch: &[(Vec<u8>, Kind)], places: &[(u64, PublicKey)]) {
    match wake_tokens(app, batch).await {
        Ok(unwoken) => {
            {
                let mut woken = app.push.woken.lock().expect("recent lock");
                for index in unwoken.held {
                    woken.remove(&places[index]);
                }
            }
            forget_gone(app, batch, &unwoken.gone).await;
        }
        Err(e) => tracing::warn!(error = %e, "waking this server's own devices failed"),
    }
}

/// Posts queued wakes to homes, batched per home, until the server stops.
pub async fn run_wakes(app: Arc<App>) {
    let Some(jobs) = app.push.outbound_jobs.lock().expect("jobs lock").take() else {
        return;
    };
    crate::turns::run(jobs, WAKES_PER_REQUEST, "wakes", |home, batch| {
        let app = app.clone();
        async move { post_wakes(&app, &home, &batch).await }
    })
    .await;
}

/// Posts `batch`'s tokens to `home`, and forgets the rows of those it calls
/// gone.
async fn post_wakes(app: &App, home: &str, batch: &[(Vec<u8>, Kind)]) {
    let Ok(host) = Host::parse(home) else {
        tracing::warn!("a stored wake names no valid home; skipped");
        return;
    };
    let path = "/v1/push/wake";
    let body = Wakes {
        wakes: batch
            .iter()
            .map(|(token, kind)| Wake {
                token: B64.encode(token),
                kind: *kind,
            })
            .collect(),
    };
    let request =
        |client: &reqwest::Client, url| client.post(url).timeout(WAKE_TIMEOUT).json(&body);
    let answer = app.peers.ask(&host, path, request).await;
    let answer = match body_within(answer, WAKES_ANSWER_BYTES).await {
        Ok(a) if a.status.is_success() => a.body,
        Ok(a) => {
            tracing::warn!(status = %a.status, "a home refused wakes; dropped");
            return;
        }
        Err(e) => {
            tracing::warn!(error = %e, "a home gave no answer to wakes that can be read; dropped");
            return;
        }
    };
    match serde_json::from_slice::<WakesAnswer>(&answer) {
        Ok(a) => forget_gone(app, batch, &a.gone).await,
        Err(e) => {
            tracing::warn!(error = %e, "a home's answer to wakes didn't parse");
        }
    }
}

/// The most another server's refusal may take.
const REFUSAL_BYTES: usize = 4096;

/// What another server answered.
pub struct Answer {
    pub status: reqwest::StatusCode,
    /// `Retry-After`, in seconds, if it named one.
    pub retry_after: Option<u64>,
    pub body: Vec<u8>,
    /// Whether the request carried this server's door.
    pub door: bool,
}

/// What went wrong with a request to another server, without the address it
/// was sent to: a private server's has its secret in it, a path may name a
/// person, and where people are at home isn't for the log.
pub(crate) fn said(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

/// What `answer`, to a request to another server, says, failing past
/// `max_bytes` of body.
pub(crate) async fn body_within(
    answer: reqwest::Result<reqwest::Response>,
    max_bytes: usize,
) -> Result<Answer, String> {
    let mut response = answer.map_err(said)?;
    let retry_after = response
        .headers()
        .get(axum::http::header::RETRY_AFTER)
        .and_then(|wait| wait.to_str().ok()?.parse().ok());
    // Why it refuses may take more than the small file asked for.
    let max_bytes = if response.status().is_success() {
        max_bytes
    } else {
        max_bytes.max(REFUSAL_BYTES)
    };
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(said)? {
        if body.len() + chunk.len() > max_bytes {
            return Err(format!("it answered more than {max_bytes} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Answer {
        status: response.status(),
        retry_after,
        body,
        door: false,
    })
}

/// Forgets the wakes at the places `gone` of `batch`.
async fn forget_gone(app: &App, batch: &[(Vec<u8>, Kind)], gone: &[usize]) {
    let gone: Vec<Vec<u8>> = gone
        .iter()
        .filter_map(|i| batch.get(*i).map(|(t, _)| t.clone()))
        .collect();
    if gone.is_empty() {
        return;
    }
    if let Err(e) = sqlx::query("DELETE FROM push_wakes WHERE token = ANY($1)")
        .bind(&gone)
        .execute(&app.pool)
        .await
    {
        tracing::warn!(error = %e, "forgetting gone wake tokens failed");
    }
}

/// Deletes wake rows unrenewed for 30 days.
pub async fn expire(pool: &PgPool) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM push_wakes WHERE updated_at < now() - make_interval(days => $1)")
        .bind(WAKE_ROWS_KEPT_DAYS)
        .execute(pool)
        .await?;
    Ok(())
}

// -- Encryption (RFC 8291, aes128gcm of RFC 8188) -------------------------------

pub mod crypto {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::{Aes128Gcm, Nonce};
    use hkdf::Hkdf;
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    use sha2::Sha256;

    /// The record size written in the header: one record holds a push.
    const RECORD_SIZE: u32 = 4096;

    /// Encrypts `plaintext` for the browser key `ua_public` and auth
    /// secret `auth`, with the sender's one-use key `ephemeral` and a
    /// random `salt`, as one aes128gcm record (RFC 8291 section 3.4).
    pub fn encrypt(
        ua_public: &[u8; 65],
        auth: &[u8; 16],
        plaintext: &[u8],
        ephemeral: &p256::SecretKey,
        salt: [u8; 16],
    ) -> Result<Vec<u8>, &'static str> {
        let ua = p256::PublicKey::from_sec1_bytes(ua_public)
            .map_err(|_| "the browser key is no P-256 point")?;
        let as_public = ephemeral.public_key().to_encoded_point(false);
        let shared = p256::ecdh::diffie_hellman(ephemeral.to_nonzero_scalar(), ua.as_affine());
        // IKM = HKDF(auth, ecdh, "WebPush: info" || 0 || ua_public || as_public, 32)
        let mut key_info = b"WebPush: info\0".to_vec();
        key_info.extend_from_slice(ua_public);
        key_info.extend_from_slice(as_public.as_bytes());
        let mut ikm = [0u8; 32];
        Hkdf::<Sha256>::new(Some(auth), shared.raw_secret_bytes())
            .expand(&key_info, &mut ikm)
            .map_err(|_| "HKDF refused the key length")?;
        let prk = Hkdf::<Sha256>::new(Some(&salt), &ikm);
        let mut cek = [0u8; 16];
        let mut nonce = [0u8; 12];
        prk.expand(b"Content-Encoding: aes128gcm\0", &mut cek)
            .map_err(|_| "HKDF refused the key length")?;
        prk.expand(b"Content-Encoding: nonce\0", &mut nonce)
            .map_err(|_| "HKDF refused the nonce length")?;
        // The last (and only) record's padding delimiter is 2.
        let mut padded = plaintext.to_vec();
        padded.push(2);
        let sealed = Aes128Gcm::new(&cek.into())
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &padded,
                    aad: b"",
                },
            )
            .map_err(|_| "AES-GCM refused the record")?;
        let mut out = Vec::with_capacity(16 + 4 + 1 + 65 + sealed.len());
        out.extend_from_slice(&salt);
        out.extend_from_slice(&RECORD_SIZE.to_be_bytes());
        out.push(65);
        out.extend_from_slice(as_public.as_bytes());
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;

        /// RFC 8291 Appendix A: the example's keys, salt and message give
        /// its exact ciphertext.
        #[test]
        fn encrypts_rfc_8291_appendix_a() {
            let d = |s: &str| B64.decode(s).unwrap();
            let plaintext = d("V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24");
            let as_private =
                p256::SecretKey::from_slice(&d("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"))
                    .unwrap();
            let ua_public: [u8; 65] = d("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4").try_into().unwrap();
            let auth: [u8; 16] = d("BTBZMqHH6r4Tts7J_aSIgg").try_into().unwrap();
            let salt: [u8; 16] = d("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
            let body = encrypt(&ua_public, &auth, &plaintext, &as_private, salt).unwrap();
            assert_eq!(
                B64.encode(body),
                "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_is_always_64_bytes() {
        for kind in [Kind::Message, Kind::Mention, Kind::All] {
            assert_eq!(
                Push::payload(kind, Some(&[0xff; TOKEN_ID_LEN])).len(),
                PAYLOAD_LEN
            );
            assert_eq!(Push::payload(kind, None).len(), PAYLOAD_LEN);
        }
    }

    /// A server that asks again just before the first wake is due waits its
    /// 30 seconds from then on, and so does its device.
    #[tokio::test(start_paused = true)]
    async fn a_wake_held_back_again_is_made_30_seconds_after_the_last() {
        let held = Held::default();
        assert!(note_held(&held, b"token", Kind::All));
        let first = tokio::time::Instant::now();
        let again = async {
            tokio::time::sleep(Duration::from_millis(29_900)).await;
            assert!(!note_held(&held, b"token", Kind::Mention));
        };
        let (kind, ()) = tokio::join!(rested(&held, b"token"), again);
        assert_eq!(kind, Kind::Mention);
        assert!(first.elapsed() >= Duration::from_millis(59_900));
        assert!(note_held(&held, b"token", Kind::All));
    }
}
