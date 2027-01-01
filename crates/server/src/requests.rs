//! Requests under way: how many one network and all together may have, how
//! much of their bodies is held in memory, and how long a body may take.
//!
//! Nobody new is refused while one under way is slower. Whoever wants to
//! fill the places has to keep requests unfinished, and those that get
//! nowhere are the first to end. So neither a crowd behind one address nor
//! a slow phone loses to them.

use std::collections::HashMap;
use std::future::Future as _;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes, HttpBody as _};
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use futures_util::task::AtomicWaker;
use http_body::{Frame, SizeHint};
use moose_identity::address::Host;
use moose_proto::v1::ErrorCode;

use crate::account::Failure;
use crate::community::site;
use crate::gateway::client_ip;
use crate::limits::Episodes;
use crate::metered::{Allowance, Allowances};
use crate::{peer, relay};

/// What may be under way at once, in one process.
#[derive(Clone, Copy)]
pub struct Most {
    /// Requests of one network (`community::site`), and of all. One held
    /// open costs this server and the proxy before it about 95 KB.
    pub of_one: usize,
    pub of_all: usize,
    /// Bytes of bodies held in memory, for one network and for all.
    pub bytes_of_one: usize,
    pub bytes_of_all: usize,
    /// And of the largest relayed bodies (`relay::SMALL_BODY`), apart from
    /// those.
    pub bytes_relayed: usize,
    /// How long a body may take, beyond the time its length needs at
    /// `SLOWEST`. Files are left out: they are stored as they arrive.
    pub body_within: Duration,
    /// How long a request may take before it counts as slow, and over
    /// which its speed is measured.
    pub settled: Duration,
}

pub const MOST: Most = Most {
    of_one: 2000,
    of_all: 5000,
    bytes_of_one: 64 * 1024 * 1024,
    bytes_of_all: 128 * 1024 * 1024,
    // Two of the largest there are.
    bytes_relayed: 2 * relay::MAX_RELAYED_BYTES,
    body_within: Duration::from_secs(60),
    settled: Duration::from_secs(10),
};

/// Bytes a second of the slowest link a body's time is measured by.
const SLOWEST: u64 = 32 * 1024;
/// The most of an answer handed over at once.
const PIECE: usize = 64 * 1024;

/// Where a request is: only those that wait for the client can end early.
/// One being worked on ends by itself soon, and where it may wait for long,
/// how many do at once has a limit of its own, all of them together below
/// `Most::of_all`: for another server's card (`servers`), for large replies
/// (`relay::Relaying::place_to_wait`), for a move's new server
/// (`App::move_checks`) and for a device being linked (`link`).
const ARRIVING: u8 = 0;
const WORKED_ON: u8 = 1;
const ANSWERED: u8 = 2;

/// Whose a large relayed body is: of a home whose members here were relayed
/// from this very network before, by its name, or else of the network it
/// comes from, whichever server it names.
#[derive(Clone, PartialEq, Eq, Hash)]
enum RelayedBy {
    Home(Host),
    Stranger(String),
}

struct One {
    site: String,
    /// For a large relayed body, counted apart.
    relayed: Option<RelayedBy>,
    since: Instant,
    stage: AtomicU8,
    /// Bytes of its body and its answer that went through lately.
    moved: Mutex<Moved>,
    /// Bytes of its body held in memory; changed under the table's lock.
    held: AtomicU64,
    /// Whether it gave way to others.
    gave_way: AtomicBool,
    reader: AtomicWaker,
    connection: Option<Arc<Allowance>>,
}

/// Bytes moved, those of long ago counting less and less, as of `at`: a
/// request that moved much at once and then nothing is soon a slow one.
struct Moved {
    bytes: f64,
    at: Instant,
}

impl Moved {
    fn lately(&self, now: Instant, settled: Duration) -> f64 {
        let ago = now.saturating_duration_since(self.at).as_secs_f64();
        self.bytes * (-ago / settled.as_secs_f64()).exp()
    }
}

impl One {
    fn waits_for_client(&self) -> bool {
        self.stage.load(Ordering::Relaxed) != WORKED_ON
    }

    fn moves(&self, bytes: usize, settled: Duration) {
        let now = Instant::now();
        let mut moved = self.moved.lock().expect("moved lock");
        moved.bytes = moved.lately(now, settled) + bytes as f64;
        moved.at = now;
    }

    /// How fast it is, for who gives way first: by the bytes moved lately,
    /// and after all those one that has only just begun, by its age.
    fn speed(&self, now: Instant, settled: Duration) -> f64 {
        let age = now.saturating_duration_since(self.since);
        if age < settled {
            return 1e18 * (2.0 - age.as_secs_f64() / settled.as_secs_f64());
        }
        self.moved.lock().expect("moved lock").lately(now, settled)
    }

    /// How much memory it took for how long.
    fn weight(&self, now: Instant) -> f64 {
        let age = now.saturating_duration_since(self.since).as_secs_f64();
        self.held.load(Ordering::Relaxed) as f64 * (1.0 + age)
    }

    fn give_way(&self) {
        self.gave_way.store(true, Ordering::Release);
        // A body's reader gets an error, and its handler answers; an
        // answer nobody reads ends only with its connection.
        if self.stage.load(Ordering::Relaxed) == ANSWERED
            && let Some(connection) = &self.connection
        {
            connection.cut();
        }
        self.reader.wake();
    }
}

#[derive(Default)]
struct Table {
    all: HashMap<u64, Arc<One>>,
    /// Requests and bytes held of each network.
    sites: HashMap<String, (usize, u64)>,
    held: u64,
    /// Bytes held of large relayed bodies.
    relayed: HashMap<RelayedBy, u64>,
    next: u64,
}

impl Table {
    fn of(&self, site: &str) -> (usize, u64) {
        self.sites.get(site).copied().unwrap_or_default()
    }

    fn remove(&mut self, id: u64) -> Option<Arc<One>> {
        let one = self.all.remove(&id)?;
        let mut held = one.held.load(Ordering::Relaxed);
        if let Some(by) = &one.relayed {
            if let Some(theirs) = self.relayed.get_mut(by) {
                *theirs -= held;
                if *theirs == 0 {
                    self.relayed.remove(by);
                }
            }
            held = 0;
        }
        self.held -= held;
        if let Some(of) = self.sites.get_mut(&one.site) {
            of.0 -= 1;
            of.1 -= held;
            if of.0 == 0 {
                self.sites.remove(&one.site);
            }
        }
        Some(one)
    }

    /// Ends the request with the lowest `rank` among `site`'s, or among
    /// all; false if none waits for its client.
    fn end_lowest<const N: usize>(
        &mut self,
        site: Option<&str>,
        rank: impl Fn(&One) -> Option<[f64; N]>,
    ) -> bool {
        let lowest = self
            .all
            .iter()
            .filter(|(_, one)| site.is_none_or(|s| s == one.site) && one.waits_for_client())
            .filter_map(|(id, one)| Some((*id, rank(one)?)))
            .min_by(|a, b| {
                let each = a.1.iter().zip(&b.1).map(|(a, b)| a.total_cmp(b));
                each.fold(std::cmp::Ordering::Equal, std::cmp::Ordering::then)
            });
        let Some((id, _)) = lowest else {
            return false;
        };
        if let Some(one) = self.remove(id) {
            one.give_way();
        }
        true
    }
}

/// The requests under way in this process.
pub struct Underway {
    table: Mutex<Table>,
    most: Most,
    behind_proxy: bool,
    allowances: Arc<Allowances>,
    homes: Arc<relay::Homes>,
    told: Episodes<&'static str>,
}

impl Underway {
    pub fn new(
        most: Most,
        behind_proxy: bool,
        allowances: Arc<Allowances>,
        homes: Arc<relay::Homes>,
    ) -> Arc<Self> {
        Arc::new(Self {
            table: Mutex::default(),
            most,
            behind_proxy,
            allowances,
            homes,
            told: Episodes::default(),
        })
    }

    fn warn(&self, what: &'static str) {
        if self.told.first(what, Instant::now()) {
            tracing::warn!(
                "{what} at once; the slowest end early, and their apps try again. If nobody is flooding this server, run more server processes (MOOSE_PROCESSES)"
            );
        }
    }

    /// A place for a request of `site`; None if everything under way is
    /// being worked on.
    fn begin(
        self: &Arc<Self>,
        site: String,
        relayed: Option<RelayedBy>,
        connection: Option<Arc<Allowance>>,
    ) -> Option<Arc<Place>> {
        let now = Instant::now();
        let speed = |one: &One| Some([one.speed(now, self.most.settled)]);
        let mut table = self.table.lock().expect("requests lock");
        let full = |table: &Table| {
            if table.of(&site).0 >= self.most.of_one {
                Some("one network has as many requests under way as it may")
            } else if table.all.len() >= self.most.of_all {
                Some("as many requests are under way as this process takes")
            } else {
                None
            }
        };
        while let Some(what) = full(&table) {
            self.warn(what);
            let of = (table.of(&site).0 >= self.most.of_one).then_some(site.as_str());
            if !table.end_lowest(of, speed) {
                return None;
            }
        }
        let one = Arc::new(One {
            site: site.clone(),
            relayed,
            since: now,
            stage: AtomicU8::new(ARRIVING),
            moved: Mutex::new(Moved {
                bytes: 0.0,
                at: now,
            }),
            held: AtomicU64::new(0),
            gave_way: AtomicBool::new(false),
            reader: AtomicWaker::new(),
            connection,
        });
        table.next += 1;
        let id = table.next;
        table.all.insert(id, one.clone());
        table.sites.entry(site).or_default().0 += 1;
        Some(Arc::new(Place {
            underway: self.clone(),
            id,
            one,
        }))
    }
}

/// One request's place, given back when dropped.
struct Place {
    underway: Arc<Underway>,
    id: u64,
    one: Arc<One>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut table = self.underway.table.lock().expect("requests lock");
        table.remove(self.id);
    }
}

impl Place {
    fn gave_way(&self) -> bool {
        self.one.gave_way.load(Ordering::Acquire)
    }

    fn moves(&self, bytes: usize) {
        self.one.moves(bytes, self.underway.most.settled);
    }

    fn stage(&self, stage: u8) {
        self.one.stage.store(stage, Ordering::Relaxed);
    }

    /// Counts `bytes` more of the body as held. Past what one network or
    /// all may hold, those that held the most for longest give way.
    fn hold(&self, bytes: u64) {
        let underway = &self.underway;
        let now = Instant::now();
        let weight = |one: &One| {
            let weight = one.weight(now);
            (weight > 0.0 && one.relayed.is_none()).then_some([-weight])
        };
        let mut table = underway.table.lock().expect("requests lock");
        if !table.all.contains_key(&self.id) {
            return;
        }
        self.one.held.fetch_add(bytes, Ordering::Relaxed);
        if let Some(by) = &self.one.relayed {
            *table.relayed.entry(by.clone()).or_default() += bytes;
            while table.relayed.values().sum::<u64>() > underway.most.bytes_relayed as u64 {
                underway
                    .warn("large changes relayed by other servers hold as much memory as they may");
                // Strangers before homes known here, then whoever holds the
                // most of it, and of theirs what held the most for longest.
                let theirs = table.relayed.clone();
                let rank = |one: &One| {
                    let by = one.relayed.as_ref()?;
                    let known = matches!(by, RelayedBy::Home(_));
                    let held = theirs.get(by).copied().unwrap_or(0) as f64;
                    let weight = one.weight(now);
                    (weight > 0.0).then_some([f64::from(u8::from(known)), -held, -weight])
                };
                if !table.end_lowest(None, rank) {
                    break;
                }
            }
            return;
        }
        table.held += bytes;
        if let Some(of) = table.sites.get_mut(&self.one.site) {
            of.1 += bytes;
        }
        while table.of(&self.one.site).1 > underway.most.bytes_of_one as u64 {
            underway.warn("the requests of one network hold as much memory as they may");
            if !table.end_lowest(Some(&self.one.site), weight) {
                break;
            }
        }
        while table.held > underway.most.bytes_of_all as u64 {
            underway.warn("requests hold as much memory as this process gives them");
            if !table.end_lowest(None, weight) {
                break;
            }
        }
    }
}

/// A request's body on its way in.
struct Arriving {
    body: Body,
    place: Arc<Place>,
    /// Whether what arrives is held in memory until it is answered.
    holds: bool,
    /// When a body that isn't a file must have arrived.
    by: Option<Pin<Box<tokio::time::Sleep>>>,
    late: Arc<AtomicBool>,
}

impl http_body::Body for Arriving {
    type Data = Bytes;
    type Error = axum::BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::BoxError>>> {
        let this = self.get_mut();
        this.place.one.reader.register(cx.waker());
        if this.place.gave_way() {
            return Poll::Ready(Some(Err("gave way to other requests".into())));
        }
        if let Some(by) = &mut this.by
            && by.as_mut().poll(cx).is_ready()
        {
            this.late.store(true, Ordering::Release);
            return Poll::Ready(Some(Err("the body took too long".into())));
        }
        let polled = Pin::new(&mut this.body).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                let bytes = frame.data_ref().map_or(0, Bytes::len);
                this.place.moves(bytes);
                if this.holds {
                    this.place.hold(bytes as u64);
                }
            }
            Poll::Ready(None) => this.place.stage(WORKED_ON),
            _ => {}
        }
        polled.map(|read| read.map(|frame| frame.map_err(Into::into)))
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl Drop for Arriving {
    fn drop(&mut self) {
        self.place.stage(WORKED_ON);
    }
}

/// An answer on its way out: it keeps its place until it is sent, and goes
/// in pieces, so what was taken of it is what its client reads.
struct Leaving {
    body: Body,
    /// What is left of the last of its frames.
    rest: Bytes,
    place: Arc<Place>,
}

impl Leaving {
    fn body(body: Body, place: Arc<Place>) -> Body {
        Body::new(Self {
            body,
            rest: Bytes::new(),
            place,
        })
    }
}

impl http_body::Body for Leaving {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = self.get_mut();
        if this.rest.is_empty() {
            match ready!(Pin::new(&mut this.body).poll_frame(cx)) {
                Some(Ok(frame)) => match frame.into_data() {
                    Ok(data) => this.rest = data,
                    Err(trailers) => return Poll::Ready(Some(Ok(trailers))),
                },
                ended => return Poll::Ready(ended),
            }
        }
        let piece = this.rest.split_to(this.rest.len().min(PIECE));
        this.place.moves(piece.len());
        Poll::Ready(Some(Ok(Frame::data(piece))))
    }

    fn is_end_stream(&self) -> bool {
        self.rest.is_empty() && self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let (body, rest) = (self.body.size_hint(), self.rest.len() as u64);
        let mut hint = SizeHint::new();
        hint.set_lower(body.lower() + rest);
        if let Some(upper) = body.upper() {
            hint.set_upper(upper + rest);
        }
        hint
    }
}

/// Whether `path` takes a file, which is stored as it arrives.
fn is_file(path: &str) -> bool {
    path.starts_with("/v1/media/")
}

/// A conversation's stream to a member's home, which is open for as long as
/// the member is here and has limits of its own (`relay::Streams`), or a
/// phone's line, likewise (`push_line::Lines`).
fn is_stream(path: &str) -> bool {
    path == "/v1/push/listen" || (path.starts_with("/v1/peer/spaces/") && path.ends_with("/listen"))
}

/// Whether `path` is answered at once whatever else is under way: whether
/// this server runs, and a device's connection, which has limits of its own
/// and holds no place once open (`gateway::upgrade`).
fn is_brief(path: &str) -> bool {
    matches!(path, "/healthz" | "/v1/gateway")
}

/// Runs a request within what may be under way.
pub async fn limited(underway: Arc<Underway>, request: Request, next: Next) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(peer)| *peer);
    // Only a request made without a connection, in a test, has no peer.
    let Some(peer) = peer else {
        return next.run(request).await;
    };
    let site = site(client_ip(underway.behind_proxy, peer, request.headers()));
    let path = request.uri().path();
    let length: Option<u64> = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse().ok());
    let relayed =
        (path.starts_with("/v1/peer/") && length > Some(relay::SMALL_BODY as u64)).then(|| {
            match peer::named(request.headers()) {
                Some(home) if underway.homes.know(&home, &site) => RelayedBy::Home(home),
                _ => RelayedBy::Stranger(site.clone()),
            }
        });
    let Some(place) = underway.begin(site, relayed, underway.allowances.of(&peer)) else {
        if is_brief(request.uri().path()) {
            return next.run(request).await;
        }
        return busy().into_response();
    };
    let (parts, body) = request.into_parts();
    let path = parts.uri.path();
    let (file, stream) = (is_file(path), is_stream(path));
    let late = Arc::new(AtomicBool::new(false));
    let body = if body.is_end_stream() {
        place.stage(WORKED_ON);
        body
    } else {
        let needs = Duration::from_secs(length.unwrap_or(0) / SLOWEST);
        Body::new(Arriving {
            body,
            place: place.clone(),
            holds: !file,
            by: (!file).then(|| Box::pin(tokio::time::sleep(underway.most.body_within + needs))),
            late: late.clone(),
        })
    };
    let writes = !(parts.method.is_safe() || file || stream);
    let answered = next.run(Request::from_parts(parts, body));
    let mut response = if writes {
        to_the_end(answered, place.clone()).await
    } else {
        answered.await
    };
    if late.load(Ordering::Acquire) {
        return instead(response, &place, too_slow());
    }
    if place.gave_way() && !response.status().is_success() {
        return instead(response, &place, busy());
    }
    place.stage(ANSWERED);
    if stream && response.status().is_success() {
        return response;
    }
    let body = std::mem::take(response.body_mut());
    *response.body_mut() = Leaving::body(body, place);
    response
}

/// The answer of a request that may store something, worked on to its end
/// though its client hangs up: else a phone that loses its network could end
/// it between storing a message and telling anyone of it, and once it sends
/// that again it is taken for told. It keeps its place meanwhile.
async fn to_the_end(
    answered: impl Future<Output = Response> + Send + 'static,
    place: Arc<Place>,
) -> Response {
    let worked_on = tokio::spawn(async move {
        let response = answered.await;
        drop(place);
        response
    });
    match worked_on.await {
        Ok(response) => response,
        // As without a task of its own: the connection ends.
        Err(e) => match e.try_into_panic() {
            Ok(fault) => std::panic::resume_unwind(fault),
            Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        },
    }
}

/// `refusal` in place of what the handler said of a body that didn't
/// arrive, with the headers that let an app at another origin read it.
fn instead(answer: Response, place: &Arc<Place>, refusal: Failure) -> Response {
    let mut refusal = refusal.into_response();
    for (name, value) in answer.headers() {
        if name.as_str().starts_with("access-control-") {
            refusal.headers_mut().insert(name, value.clone());
        }
    }
    place.stage(ANSWERED);
    let body = std::mem::take(refusal.body_mut());
    *refusal.body_mut() = Leaving::body(body, place.clone());
    refusal
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    refusal
}

fn busy() -> Failure {
    Failure::new(
        StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::RateLimited,
        "The server is busy. Try again in a moment.",
    )
}

fn too_slow() -> Failure {
    Failure::new(
        StatusCode::REQUEST_TIMEOUT,
        ErrorCode::RateLimited,
        "This took too long to arrive. Check the connection and try again.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::routing::{get, post};
    use axum::serve::ListenerExt as _;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::{TcpListener, TcpStream};

    const FEW: Most = Most {
        of_one: 3,
        of_all: 5,
        bytes_of_one: 100_000,
        bytes_of_all: 200_000,
        bytes_relayed: 0,
        body_within: Duration::from_secs(600),
        settled: Duration::from_millis(300),
    };

    /// A server with these limits: it answers a body's length, and a GET
    /// with more than a connection holds.
    async fn server(most: Most) -> SocketAddr {
        let inner = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = inner.local_addr().unwrap();
        let allowances = Arc::<Allowances>::default();
        let underway = Underway::new(most, true, allowances.clone(), Arc::default());
        let app = Router::new()
            .route(
                "/",
                post(|body: Bytes| async move { body.len().to_string() })
                    .get(|| async { vec![b'x'; 64 << 20] }),
            )
            .route("/healthz", get(|| async {}))
            .route("/waits", get(std::future::pending::<()>))
            .layer(axum::middleware::from_fn(move |request, next| {
                limited(underway.clone(), request, next)
            }));
        let listener = crate::metered::Listener::new(inner, allowances)
            .tap_io(|_: &mut crate::metered::Metered| {});
        tokio::spawn(async move {
            let app = app.into_make_service_with_connect_info::<SocketAddr>();
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    /// A request from `network` with `sent` of its `length` bytes.
    async fn begun(at: SocketAddr, network: u8, length: usize, sent: usize) -> TcpStream {
        let mut c = TcpStream::connect(at).await.unwrap();
        let method = if length == 0 { "GET" } else { "POST" };
        let head = format!(
            "{method} / HTTP/1.1\r\nhost: x\r\nconnection: close\r\nx-forwarded-for: 192.0.2.{network}\r\ncontent-length: {length}\r\n\r\n"
        );
        c.write_all(head.as_bytes()).await.unwrap();
        c.write_all(&vec![b'x'; sent]).await.unwrap();
        // Until the server has it, so requests begin in this order.
        tokio::time::sleep(Duration::from_millis(50)).await;
        c
    }

    /// The status answered, or None if nothing was within a moment.
    async fn status(c: &mut TcpStream) -> Option<String> {
        let mut head = [0; 12];
        let read = c.read_exact(&mut head);
        let read = tokio::time::timeout(Duration::from_millis(300), read).await;
        read.ok()?.ok()?;
        Some(String::from_utf8_lossy(&head[9..]).into_owned())
    }

    async fn finish(c: &mut TcpStream, left: usize) -> Option<String> {
        let _ = c.write_all(&vec![b'x'; left]).await;
        status(c).await
    }

    /// Sends `left` times 100 bytes of a body slowly and steadily, as a
    /// phone on a poor connection; the status answered.
    fn steadily(mut c: TcpStream, left: usize) -> tokio::task::JoinHandle<Option<String>> {
        tokio::spawn(async move {
            for _ in 0..left {
                c.write_all(&[b'x'; 100]).await.ok()?;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            status(&mut c).await
        })
    }

    #[tokio::test]
    async fn of_one_network_the_slowest_request_gives_way_to_a_new_one() {
        let at = server(FEW).await;
        let phone = steadily(begun(at, 1, 10_000, 6000).await, 40);
        let mut held = [begun(at, 1, 100, 1).await, begun(at, 1, 100, 1).await];
        tokio::time::sleep(FEW.settled).await;
        let mut new = begun(at, 1, 100, 1).await;
        assert_eq!(status(&mut held[0]).await.as_deref(), Some("429"));
        // Another network's places are its own.
        let mut other = begun(at, 2, 100, 1).await;
        for c in [&mut held[1], &mut new, &mut other] {
            assert_eq!(finish(c, 99).await.as_deref(), Some("200"));
        }
        assert_eq!(phone.await.unwrap().as_deref(), Some("200"));
        // What has ended gave its place back.
        let mut more = Vec::new();
        for _ in 0..3 {
            more.push(begun(at, 1, 100, 1).await);
        }
        for c in &mut more {
            assert_eq!(finish(c, 99).await.as_deref(), Some("200"));
        }
    }

    #[tokio::test]
    async fn whether_the_server_runs_is_answered_whatever_is_under_way() {
        let at = server(FEW).await;
        let get = async |path: &str, network: u8| {
            let mut c = TcpStream::connect(at).await.unwrap();
            let head = format!(
                "GET {path} HTTP/1.1\r\nhost: x\r\nx-forwarded-for: 192.0.2.{network}\r\n\r\n"
            );
            c.write_all(head.as_bytes()).await.unwrap();
            let status = status(&mut c).await;
            (status, c)
        };
        let mut waiting = Vec::new();
        for network in [1, 1, 1, 2, 2] {
            let (answer, c) = get("/waits", network).await;
            assert_eq!(answer, None);
            waiting.push(c);
        }
        // All being worked on, none of them gives way.
        assert_eq!(get("/", 3).await.0.as_deref(), Some("429"));
        for network in [1, 3] {
            let (answer, _) = get("/healthz", network).await;
            assert_eq!(answer.as_deref(), Some("200"));
        }
    }

    #[tokio::test]
    async fn an_answer_nobody_reads_gives_way_to_a_request_from_elsewhere() {
        let at = server(Most { of_all: 2, ..FEW }).await;
        // Much of it fits the sockets between, at once.
        let mut unread = begun(at, 1, 0, 0).await;
        let phone = steadily(begun(at, 2, 20_000, 100).await, 199);
        tokio::time::sleep(12 * FEW.settled).await;
        let mut new = begun(at, 3, 100, 1).await;
        assert_eq!(finish(&mut new, 99).await.as_deref(), Some("200"));
        assert_eq!(phone.await.unwrap().as_deref(), Some("200"));
        let mut read = Vec::new();
        let _ = unread.read_to_end(&mut read).await;
        assert!(read.len() < 64 << 20, "all of it came");
    }

    #[tokio::test]
    async fn what_held_the_most_memory_for_longest_gives_way() {
        let at = server(FEW).await;
        let mut small = begun(at, 1, 10_000, 9_999).await;
        let mut large = begun(at, 1, 80_000, 79_999).await;
        let mut next = begun(at, 1, 60_000, 59_999).await;
        assert_eq!(status(&mut large).await.as_deref(), Some("429"));
        assert_eq!(finish(&mut small, 1).await.as_deref(), Some("200"));
        // Nor may all networks hold more than this process gives them.
        let mut held = vec![next];
        for network in [2, 3, 4] {
            held.push(begun(at, network, 60_000, 59_999).await);
        }
        assert_eq!(status(&mut held[0]).await.as_deref(), Some("429"));
        for c in &mut held[1..] {
            assert_eq!(finish(c, 1).await.as_deref(), Some("200"));
        }
        // What was answered holds nothing.
        next = begun(at, 1, 90_000, 89_999).await;
        assert_eq!(finish(&mut next, 1).await.as_deref(), Some("200"));
    }

    #[tokio::test]
    async fn a_body_that_trickles_ends_in_time() {
        let most = Most {
            body_within: Duration::from_millis(400),
            ..FEW
        };
        let mut c = begun(server(most).await, 1, 100, 1).await;
        let mut answer = None;
        for _ in 0..20 {
            let _ = c.write_all(b"x").await;
            answer = status(&mut c).await;
            if answer.is_some() {
                break;
            }
        }
        assert_eq!(answer.as_deref(), Some("408"));
    }
}
