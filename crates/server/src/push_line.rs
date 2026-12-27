//! The Android app's own line: pushes over a connection the phone keeps
//! open to this server, its account's home, so that nobody else carries
//! them (design 0011).
//!
//! The phone makes a random token and stores it as its subscription's
//! endpoint, `moose-line:<token>`. This server keeps the token's SHA-256.
//! The token opens the line and says what arrived on it, and does nothing
//! else. A push is what a push service would get: encrypted to the phone
//! (RFC 8291), content-free, always of one length.
//!
//! Each waits in the database until the phone names its id, which is random
//! and new for each, so only what was sent can be named. One cut off before
//! that gets it again over its next line. A line whose subscription is gone
//! ends at its next empty line at the latest. Nothing is kept or logged of
//! when a phone had a line.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::mpsc;

use moose_proto::v1::ErrorCode;

use crate::account::Failure;
use crate::error::ServerError;
use crate::gateway::client_ip;
use crate::json::Json;
use crate::limits::{ClientLimiter, Limiter};
use crate::push::Kind;
use crate::{App, random_bytes, told};

/// What a line's endpoint begins with.
const SCHEME: &str = "moose-line:";
/// The time between two empty lines, unless the phone asks for less.
const EVERY: u64 = 240;
const EVERY_LEAST: u64 = 60;
/// Lines open to one process.
const MOST: usize = 10_000;
/// How often one token opens a line: a phone between two networks may do so
/// again and again.
const OPENS_PER_HOUR: f64 = 60.0;
/// Requests with a token nobody has, for each network.
const WRONG_PER_SECOND: f64 = 0.2;
const WRONG_BURST: f64 = 50.0;
/// Pushes the phone names at once.
const HEARD_AT_ONCE: usize = 100;
/// A phone that takes nothing for so long is gone.
const TAKES_WITHIN: Duration = Duration::from_secs(30);
/// Pushes read at once for a line, and how many it was sent before those the
/// phone has are forgotten here.
const READ_AT_ONCE: usize = 100;
const SENT_KEPT: usize = 1_000;
/// Pushes on their way to a phone that reads slowly.
const QUEUE: usize = 16;

/// A line, by its token's SHA-256.
pub type Line = [u8; 32];

/// The line `endpoint` names by its token, as a phone gives it.
pub(crate) fn given(endpoint: &str) -> Option<Line> {
    of_token(endpoint.strip_prefix(SCHEME)?)
}

fn of_token(token: &str) -> Option<Line> {
    let hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
    (token.len() == 64 && token.bytes().all(hex)).then(|| Sha256::digest(token).into())
}

/// The endpoint a line is stored under.
pub(crate) fn stored(line: &Line) -> String {
    let hash: String = line.iter().map(|b| format!("{b:02x}")).collect();
    format!("{SCHEME}{hash}")
}

/// The line a stored endpoint names, if it isn't a push service's.
pub(crate) fn of_stored(endpoint: &str) -> Option<Line> {
    let hash = endpoint.strip_prefix(SCHEME)?.as_bytes();
    let mut line = [0; 32];
    if hash.len() != 64 {
        return None;
    }
    for (byte, pair) in line.iter_mut().zip(hash.chunks_exact(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(line)
}

/// What a line hears of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum News {
    /// Something waits, or its subscription changed.
    Look,
    /// The phone opened another, of this number.
    Newer([u8; 16]),
}

impl News {
    pub(crate) fn encode(self, line: &Line) -> Vec<u8> {
        let mut body = line.to_vec();
        if let News::Newer(number) = self {
            body.extend_from_slice(&number);
        }
        body
    }

    pub(crate) fn decode(body: &[u8]) -> Option<(Line, Self)> {
        let (line, number) = body.split_at_checked(32)?;
        let news = match number.len() {
            0 => News::Look,
            _ => News::Newer(number.try_into().ok()?),
        };
        Some((line.try_into().ok()?, news))
    }
}

/// A line's own number, and the way to it.
type Open = ([u8; 16], mpsc::Sender<News>);

/// The lines open to this process.
pub struct Lines {
    open: Mutex<HashMap<Line, Open>>,
    opens: Limiter<Line>,
    wrong: ClientLimiter,
}

impl Default for Lines {
    fn default() -> Self {
        Self {
            open: Mutex::default(),
            opens: Limiter::new(OPENS_PER_HOUR / 3600.0, OPENS_PER_HOUR),
            wrong: ClientLimiter::new(WRONG_PER_SECOND, WRONG_BURST),
        }
    }
}

impl Lines {
    /// Passes `news` to `line`, if it is open here.
    pub(crate) fn hear(&self, line: &Line, news: News) {
        let mut open = self.open.lock().expect("lines lock");
        let Some((number, to)) = open.get(line) else {
            return;
        };
        match news {
            // One that is full has a look to come.
            News::Look => drop(to.try_send(news)),
            News::Newer(newer) if newer == *number => {}
            // Dropping its sender ends it.
            News::Newer(_) => drop(open.remove(line)),
        }
    }

    /// Opens `line` under `number`, ending an older one; None where this
    /// process holds as many as it takes.
    fn open(&self, line: Line, number: [u8; 16]) -> Option<mpsc::Receiver<News>> {
        let mut open = self.open.lock().expect("lines lock");
        if open.len() >= MOST && !open.contains_key(&line) {
            return None;
        }
        let (to, news) = mpsc::channel(1);
        open.insert(line, (number, to));
        Some(news)
    }

    fn close(&self, line: &Line, number: [u8; 16]) {
        let mut open = self.open.lock().expect("lines lock");
        if open.get(line).is_some_and(|(n, _)| *n == number) {
            open.remove(line);
        }
    }
}

/// Keeps a push for the phone of `line` until it has it, and tells the line,
/// whichever process holds it.
pub(crate) async fn keep(
    app: &App,
    session: &[u8],
    line: &Line,
    kind: Kind,
    place: &[u8],
) -> Result<(), sqlx::Error> {
    let mut tx = app.pool.begin().await?;
    sqlx::query(
        "INSERT INTO push_waiting (session, place, kind, id, at) VALUES ($1, $2, $3, $4, now())
         ON CONFLICT (session, place, kind) DO UPDATE SET id = $4, at = now()",
    )
    .bind(session)
    .bind(place)
    .bind(kind.name())
    .bind(random_bytes::<16>().as_slice())
    .execute(&mut *tx)
    .await?;
    let (owner, line) = (app.peers.owner(), *line);
    told::commit_and_tell(&app.pool, tx, async move {
        if let Some(app) = owner {
            tell(&app, &line, News::Look);
        }
    })
    .await
}

pub(crate) fn tell(app: &App, line: &Line, news: News) {
    app.events.line(line, news);
    app.lines.hear(line, news);
}

/// Forgets what a phone didn't fetch within a day.
pub(crate) async fn expire(pool: &PgPool) -> Result<(), ServerError> {
    sqlx::query("DELETE FROM push_waiting WHERE at < now() - interval '1 day'")
        .execute(pool)
        .await?;
    Ok(())
}

/// The subscription of a line: its session, the phone's keys, and whether
/// its account has pushes held back now.
type Subscribed = (Vec<u8>, Vec<u8>, Vec<u8>, bool);

/// The subscription `line` belongs to, while its sign-in stands.
async fn subscribed(pool: &PgPool, line: &Line) -> Result<Option<Subscribed>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.session, p.p256dh, p.auth, coalesce(a.quiet_until > now(), false)
         FROM push_subscriptions p
         JOIN account_sessions s ON s.token_hash = p.session
         JOIN home_accounts a ON a.name = s.name
         WHERE p.endpoint = $1 AND p.endpoint LIKE 'moose-line:%'
           AND s.expires_at > now() AND a.suspended_at IS NULL",
    )
    .bind(stored(line))
    .fetch_optional(pool)
    .await
}

/// The line whose token a request brings, and its subscription.
async fn line_of(
    app: &App,
    peer: SocketAddr,
    headers: &HeaderMap,
) -> Result<(Line, Subscribed), Failure> {
    let line = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "))
        .and_then(of_token);
    let found = match line {
        Some(line) => subscribed(&app.pool, &line).await?.map(|s| (line, s)),
        None => None,
    };
    if let Some(found) = found {
        return Ok(found);
    }
    let ip = client_ip(app.config.behind_proxy, peer, headers);
    let guess = app.lines.wrong.take(ip, Instant::now());
    guess.map_err(Failure::limited)?;
    Err(Failure::new(
        StatusCode::UNAUTHORIZED,
        ErrorCode::NotAuthenticated,
        "This phone gets no notifications here any more. Open the app.",
    ))
}

#[derive(Deserialize)]
pub struct Listen {
    every: Option<u64>,
}

/// `GET /v1/push/listen`: the phone's line.
pub async fn listen(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(asked): Query<Listen>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    let (line, _) = line_of(&app, peer, &headers).await?;
    app.lines
        .opens
        .take(&line, Instant::now())
        .map_err(Failure::limited)?;
    let number = random_bytes();
    let news = app.lines.open(line, number).ok_or_else(|| {
        Failure::new(
            StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::RateLimited,
            "The server is busy. Try again in a moment.",
        )
    })?;
    app.events.line(&line, News::Newer(number));
    let every = Duration::from_secs(asked.every.unwrap_or(EVERY).clamp(EVERY_LEAST, EVERY));
    let (tx, rx) = mpsc::channel::<Bytes>(QUEUE);
    tokio::spawn(run(app, line, number, every, news, tx));
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|bytes| (Ok::<_, std::convert::Infallible>(bytes), rx))
    }));
    // The type keeps proxies from holding back what is written.
    let kind = [
        (header::CONTENT_TYPE, "text/event-stream"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    Ok((StatusCode::OK, kind, body).into_response())
}

async fn run(
    app: Arc<App>,
    line: Line,
    number: [u8; 16],
    every: Duration,
    mut news: mpsc::Receiver<News>,
    tx: mpsc::Sender<Bytes>,
) {
    let mut stopping = app.stopping.subscribe();
    let mut sent = HashSet::new();
    // At once, so the phone knows that it has its line.
    let mut open = send(&tx, ":\n\n").await;
    while open {
        match fresh(&app, &line, &mut sent).await {
            Ok(Some(events)) => {
                let more = events.len() == READ_AT_ONCE;
                // Together, so that the phone wakes once for them and says so once.
                let events = events.concat();
                if !events.is_empty() {
                    open = send(&tx, &events).await;
                }
                if open && more {
                    continue;
                }
            }
            Ok(None) => break,
            // The next look finds them.
            Err(e) => tracing::warn!(error = %e, "reading pushes for a phone's line failed"),
        }
        if !open {
            break;
        }
        tokio::select! {
            heard = news.recv() => if heard.is_none() {
                send(&tx, "event: replaced\n\n").await;
                break;
            },
            () = tokio::time::sleep(every) => open = send(&tx, ":\n\n").await,
            () = tx.closed() => break,
            () = async { drop(stopping.wait_for(|stopping| *stopping).await) } => break,
        }
    }
    app.lines.close(&line, number);
}

async fn send(tx: &mpsc::Sender<Bytes>, text: &str) -> bool {
    let sending = tx.send(Bytes::copy_from_slice(text.as_bytes()));
    matches!(
        tokio::time::timeout(TAKES_WITHIN, sending).await,
        Ok(Ok(()))
    )
}

/// What waits for `line` and wasn't sent on it yet, the oldest and no more
/// than are read at once; None once its subscription is gone.
async fn fresh(
    app: &App,
    line: &Line,
    sent: &mut HashSet<Vec<u8>>,
) -> Result<Option<Vec<String>>, sqlx::Error> {
    let Some((session, p256dh, auth, quiet)) = subscribed(&app.pool, line).await? else {
        return Ok(None);
    };
    if sent.len() > SENT_KEPT {
        *sent =
            sqlx::query_scalar("SELECT id FROM push_waiting WHERE session = $1 AND id = ANY($2)")
                .bind(&session)
                .bind(sent.iter().collect::<Vec<_>>())
                .fetch_all(&app.pool)
                .await?
                .into_iter()
                .collect();
    }
    let kinds: Vec<&str> = Kind::EVERY
        .into_iter()
        .filter(|kind| !quiet || kind.of_safety())
        .map(Kind::name)
        .collect();
    let waiting: Vec<(Vec<u8>, Vec<u8>, String)> = sqlx::query_as(
        "SELECT id, place, kind FROM push_waiting
         WHERE session = $1 AND at > now() - interval '1 day'
           AND id <> ALL($2) AND kind = ANY($3) ORDER BY at, id LIMIT $4",
    )
    .bind(&session)
    .bind(sent.iter().collect::<Vec<_>>())
    .bind(kinds)
    .bind(READ_AT_ONCE as i64)
    .fetch_all(&app.pool)
    .await?;
    let mut events = Vec::new();
    for (id, place, kind) in waiting {
        let place = (!place.is_empty()).then_some(place.as_slice());
        let body =
            Kind::named(&kind).and_then(|kind| crate::push::sealed(&p256dh, &auth, kind, place));
        events.push(body.map_or_else(String::new, |body| {
            format!("id: {}\ndata: {}\n\n", B64.encode(&id), B64.encode(body))
        }));
        sent.insert(id);
    }
    Ok(Some(events))
}

#[derive(Deserialize)]
pub struct Heard {
    ids: Vec<String>,
}

/// `POST /v1/push/heard`: the phone has these.
pub async fn heard(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(heard): Json<Heard>,
) -> Result<StatusCode, Failure> {
    let (_, (session, ..)) = line_of(&app, peer, &headers).await?;
    if heard.ids.len() > HEARD_AT_ONCE {
        return Err(Failure::bad_request("Name at most 100 pushes at once."));
    }
    let ids: Option<Vec<Vec<u8>>> = heard.ids.iter().map(|id| B64.decode(id).ok()).collect();
    let ids = ids.ok_or_else(|| Failure::bad_request("A push's id isn't valid."))?;
    sqlx::query("DELETE FROM push_waiting WHERE session = $1 AND id = ANY($2)")
        .bind(&session)
        .bind(&ids)
        .execute(&app.pool)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_token_names_a_line() {
        let token = "0a".repeat(32);
        let line = given(&format!("moose-line:{token}")).unwrap();
        assert_eq!(of_stored(&stored(&line)), Some(line));
        assert_ne!(stored(&line), format!("moose-line:{token}"));
        for wrong in ["", "moose-line:", &token, "https://push.example/a"] {
            assert_eq!(given(wrong), None);
        }
        let upper = token.to_uppercase();
        for wrong in [&token[1..], &format!("{token}0"), &upper] {
            assert_eq!(given(&format!("moose-line:{wrong}")), None);
        }
    }

    #[test]
    fn news_between_processes_is_read_as_it_was_written() {
        let line = [7; 32];
        for news in [News::Look, News::Newer([9; 16])] {
            assert_eq!(News::decode(&news.encode(&line)), Some((line, news)));
        }
        for wrong in [0, 31, 33, 47, 49] {
            assert_eq!(News::decode(&vec![0; wrong]), None);
        }
    }

    #[tokio::test]
    async fn a_newer_line_ends_the_older_and_not_itself() {
        let lines = Lines::default();
        let mut old = lines.open([1; 32], [1; 16]).unwrap();
        let mut new = lines.open([1; 32], [2; 16]).unwrap();
        assert_eq!(old.recv().await, None);
        // The older one's own end doesn't take the newer one's place.
        lines.close(&[1; 32], [1; 16]);
        lines.hear(&[1; 32], News::Newer([2; 16]));
        lines.hear(&[1; 32], News::Look);
        assert_eq!(new.recv().await, Some(News::Look));
        lines.hear(&[1; 32], News::Newer([3; 16]));
        assert_eq!(new.recv().await, None);
    }
}
