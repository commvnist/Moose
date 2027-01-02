//! Content-free push: the server sends a Web Push (RFC 8030) to its
//! accounts' devices when something should notify them while the app is
//! closed. Record 0011 and design 0011 give the reasons.
//!
//! A device stores its subscription here (`PUT /v1/push/subscription`),
//! made with this server's VAPID key (`GET /v1/push/key`), and leaves tags for
//! what it wants to hear of (tags.rs), by which whoever writes has it woken.
//! One that is connected is woken later, if it turns out to have vanished
//! (missed.rs). The push is encrypted to the device (RFC 8291) and always
//! 64 bytes before encryption: the tag it was found by, which the device alone
//! maps to a place, and the kind of wake. It carries no content, sender or
//! name.
//!
//! A device is pushed at most once each 30 seconds for "all messages", of
//! whatever places. What is urgent, a mention or a direct message, goes
//! through that wait and counts apart: once each 30 seconds for one tag, and
//! 20 times a minute in all. Pushes are sent from a queue off the request
//! path, accounts in turn and the slow ones apart ([`crate::turns`]); a full
//! queue drops them, logged, since a wake is only a hint: the device catches
//! up when opened.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tokio::sync::mpsc;

use moose_crypto::wake::Tag;
use moose_proto::v1::ErrorCode;

use crate::account::{Failure, bearer_hash, signed_in};
use crate::config::Config;
use crate::error::ServerError;
use crate::json::Json;
use crate::limits::Limiter;
use crate::public_only::{Names, PublicOnly};
use crate::{App, push_line, random_bytes};

/// The shortest time between two pushes to one device for texts of which none
/// is urgent, and for one tag.
pub const PUSH_EVERY: Duration = Duration::from_secs(30);
/// The urgent pushes one device gets a minute, and at once.
const PUSHES_PER_MINUTE: f64 = 20.0;
/// One push's whole request: connecting, the answer and its body.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// The tags one device adds and drops at once, and in an hour.
const TAGS_AT_ONCE: f64 = 8192.0;
const TAGS_PER_HOUR: f64 = 4096.0;
/// The plaintext of every push, padded to this size.
const PAYLOAD_LEN: usize = 64;
/// How long a push service keeps an undelivered push: a day.
const TTL_SECONDS: u32 = 86_400;
/// How long a VAPID signature is valid (RFC 8292 allows up to 24 hours).
const VAPID_FOR: u64 = 12 * 3600;

/// Why a device is woken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A conversation's message, or an inbox item.
    Message,
    /// A mention of the device's member (or @everyone, or a role it holds).
    Mention,
    /// Any message, where the device asked for every one.
    All,
    /// The account's password was changed.
    Account,
    /// A new sign-in to the account.
    SignIn,
    /// The device's tags end soon, unless it is opened.
    Ending,
}

impl Kind {
    /// Goes through the wait that other texts share.
    pub(crate) fn urgent(self) -> bool {
        !matches!(self, Kind::All | Kind::Ending)
    }

    /// About the account's safety: these go whatever else holds pushes back.
    pub(crate) fn of_safety(self) -> bool {
        matches!(self, Kind::Account | Kind::SignIn)
    }

    pub(crate) const EVERY: [Kind; 6] = [
        Kind::Message,
        Kind::Mention,
        Kind::All,
        Kind::Account,
        Kind::SignIn,
        Kind::Ending,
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
            Kind::Ending => "ending",
        }
    }
}

/// Where a device's pushes go: its endpoint, browser key and auth secret.
#[derive(Clone, sqlx::FromRow)]
pub(crate) struct Address {
    pub endpoint: String,
    pub p256dh: Vec<u8>,
    pub auth: Vec<u8>,
}

/// One push to send.
pub(crate) struct Due {
    pub account: String,
    /// The account session (its token's hash) that is pushed.
    pub session: Vec<u8>,
    pub to: Address,
    pub kind: Kind,
    /// The tag it was found by; none for the account itself.
    pub tag: Option<Tag>,
}

/// What a session's pushes wait for each other by.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Turn {
    /// Texts of which none is urgent, of all places together.
    Texts,
    /// What is urgent, by the tag, or of the account itself.
    Of(Option<Tag>),
}

/// The push sender.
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
    /// When each session was last pushed in each turn.
    recent: Mutex<HashMap<(Vec<u8>, Turn), Instant>>,
    /// Each session's urgent pushes, `PUSHES_PER_MINUTE`.
    by_session: Limiter<Vec<u8>>,
    /// The tags each device adds and drops.
    pub(crate) rows: Limiter<Vec<u8>>,
    /// Pushes waiting, each with its account.
    queue: mpsc::Sender<(String, Due)>,
    jobs: Mutex<Option<mpsc::Receiver<(String, Due)>>>,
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
        Ok(Self {
            key,
            public,
            subject: format!("https://{}", config.domain),
            client,
            any_endpoint: config.push_any_endpoint,
            names: Names::answered_by(config.push_look_up),
            recent: Mutex::new(HashMap::new()),
            by_session: Limiter::new(PUSHES_PER_MINUTE / 60.0, PUSHES_PER_MINUTE),
            rows: Limiter::new(TAGS_PER_HOUR / 3600.0, TAGS_AT_ONCE),
            queue,
            jobs: Mutex::new(Some(jobs)),
        })
    }

    /// Whether a push of `kind` to `session` goes now, which then counts as
    /// sent. If not, when the one went that it has to wait for, where it is
    /// that and not that the session had its urgent ones for now.
    fn may_go(&self, session: &[u8], kind: Kind, tag: Option<Tag>) -> Result<(), Option<Instant>> {
        // One about the account always goes: a message sent just before must
        // not be able to hold it back. And one that is sent once has no turn.
        if kind.of_safety() || kind == Kind::Ending {
            return Ok(());
        }
        let now = Instant::now();
        let key = |turn| (session.to_vec(), turn);
        let turn = match kind.urgent() {
            true => Turn::Of(tag),
            false => Turn::Texts,
        };
        let mut recent = self.recent.lock().expect("recent lock");
        let last = recent.get(&key(turn.clone())).copied();
        if let Some(last) = last.filter(|last| now.duration_since(*last) < PUSH_EVERY) {
            return Err(Some(last));
        }
        if kind.urgent() && self.by_session.take(&session.to_vec(), now).is_err() {
            return Err(None);
        }
        if recent.len() > 100_000 {
            recent.retain(|_, at| now.duration_since(*at) < PUSH_EVERY);
        }
        recent.insert(key(turn), now);
        // Who was just told of something urgent needs no second push for what
        // is not.
        recent.insert(key(Turn::Texts), now);
        Ok(())
    }

    /// Sends the pushes of `all` whose turn it is, without waiting for a push
    /// service: to phones with a line here in one statement, the others from
    /// the queue. When the one went that another had to wait for, if one had.
    pub(crate) async fn go(&self, app: &App, all: Vec<Due>) -> Option<Instant> {
        let mut waited_for = None;
        let mut lines = Vec::new();
        for due in all {
            if let Err(last) = self.may_go(&due.session, due.kind, due.tag) {
                waited_for = waited_for.max(last);
                continue;
            }
            match push_line::of_stored(&due.to.endpoint) {
                Some(line) => lines.push((line, due)),
                None => self.queue(due),
            }
        }
        if !lines.is_empty()
            && let Err(e) = push_line::keep(app, &lines).await
        {
            tracing::warn!(error = %e, "keeping pushes for phones' lines failed; pushes dropped");
        }
        waited_for
    }

    fn queue(&self, due: Due) {
        if let Err(e) = self.queue.try_send((due.account.clone(), due)) {
            tracing::warn!(error = %e, "push queue full; push dropped (the device catches up when opened)");
        }
    }

    /// Wakes every device of the account `name` that has a subscription.
    pub async fn wake_account(&self, app: &App, name: &str, kind: Kind) {
        self.wake_account_but(app, name, kind, &[]).await;
    }

    /// As `wake_account`, leaving out the device `but`.
    pub async fn wake_account_but(&self, app: &App, name: &str, kind: Kind, but: &[u8]) {
        type Row = (Vec<u8>, String, Vec<u8>, Vec<u8>);
        let rows: Result<Vec<Row>, _> = sqlx::query_as(
            "SELECT p.session, p.endpoint, p.p256dh, p.auth FROM push_subscriptions p
             JOIN account_sessions s ON s.token_hash = p.session
             JOIN home_accounts a ON a.name = s.name
             WHERE s.name = $1 AND s.expires_at > now() AND s.device_key <> $2
               AND ($3 OR NOT coalesce(a.quiet_until > now(), false))",
        )
        .bind(name)
        .bind(but)
        .bind(kind.of_safety())
        .fetch_all(&app.pool)
        .await;
        let rows = match rows {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(error = %e, "reading subscriptions to wake failed");
                return;
            }
        };
        let all = rows
            .into_iter()
            .map(|(session, endpoint, p256dh, auth)| Due {
                account: name.to_owned(),
                session,
                to: Address {
                    endpoint,
                    p256dh,
                    auth,
                },
                kind,
                tag: None,
            });
        self.go(app, all.collect()).await;
    }

    /// The push's plaintext: the tag and the kind, as JSON padded with spaces
    /// to 64 bytes.
    fn payload(kind: Kind, tag: Option<&[u8]>) -> Vec<u8> {
        let id = tag.map(|t| B64.encode(t)).unwrap_or_default();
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
    async fn send(&self, app: &App, due: Due) {
        let Address {
            endpoint,
            p256dh,
            auth,
        } = due.to;
        let Ok(url) = reqwest::Url::parse(&endpoint) else {
            tracing::warn!("a stored push endpoint doesn't parse; push dropped");
            return;
        };
        let Some(body) = sealed(
            &p256dh,
            &auth,
            due.kind,
            due.tag.as_ref().map(Tag::as_slice),
        ) else {
            return;
        };
        let urgency = if due.kind.urgent() { "high" } else { "normal" };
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
                    .bind(&due.session)
                    .bind(&endpoint)
                    .execute(&app.pool)
                    .await
            {
                tracing::warn!(error = %e, "deleting a gone push subscription failed");
            }
        } else {
            tracing::warn!(service = service(&url), %status, "push service refused a push; dropped");
        }
    }
}

/// A push of `kind` for the place `tag` is of, encrypted to a
/// subscription's keys; None, logged, where that can't be.
pub(crate) fn sealed(
    p256dh: &[u8],
    auth: &[u8],
    kind: Kind,
    tag: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let (Ok(ua_public), Ok(auth)) = (<[u8; 65]>::try_from(p256dh), <[u8; 16]>::try_from(auth))
    else {
        tracing::warn!("stored push keys are the wrong size; push dropped");
        return None;
    };
    let plaintext = Push::payload(kind, tag);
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
    crate::turns::run(jobs, "pushes", |_, due| {
        let app = app.clone();
        async move { app.push.send(&app, due).await }
    })
    .await;
}

// -- HTTP: the device's subscription ---------------------------------------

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

/// `DELETE /v1/push/subscription`: removes it, if any, and the device's tags.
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
    sqlx::query(
        "DELETE FROM wake_tags WHERE session = (SELECT id FROM account_sessions WHERE token_hash = $1)",
    )
    .bind(&session)
    .execute(&app.pool)
    .await?;
    look_again(&app, before);
    Ok(StatusCode::NO_CONTENT)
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
                Push::payload(kind, Some(&[0xff; moose_crypto::wake::TAG_LEN])).len(),
                PAYLOAD_LEN
            );
            assert_eq!(Push::payload(kind, None).len(), PAYLOAD_LEN);
        }
    }
}
