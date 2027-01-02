//! A line: a connection that says no account (`/v1/line`). It is paid for by a
//! pass that an account here was given while signed in and that names nobody
//! ([`Class::Line`]), and opens conversations by what the keys it has in each
//! signed. So what is done in a conversation comes from somebody it lists, whose
//! account here is in good standing, and nothing here says whose.
//!
//! Nothing about the request but its network address is looked at, and that for
//! the limits alone. What one line has open is known in this process's memory
//! while it lasts: it is never stored, and never written to a log, which would
//! say that its conversations are one person's.
//!
//! A pass is good for its hour and until passes are ended
//! ([`Of::Lines`](crate::delivery::ended::Of)). From then on the line is old: it
//! is told nothing and answered nothing until it shows a new one.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::Response;
use futures_util::StreamExt;
use moose_crypto::keys::{PublicKey, Purpose};
use moose_crypto::tokens::{self, Class};
use moose_log::wait;
use moose_proto::Message;
use moose_proto::v1::{
    self as pb, ErrorCode, client_frame::Request, response::Result as Reply, server_frame::Frame,
    space_closed::Why, space_opened::Result as Opening,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;

use super::answers::handle;
use super::frames::*;
use super::signed::{Unsigned, not_known, not_open, numbers_lost, waiting};
use super::{
    AUTH_TIMEOUT, MAX_FRAME_BYTES, MAX_OPEN_SPACES, OPEN_FROM_NETWORK, READ_BUFFER_BYTES,
    SIGN_INS_FROM_NETWORK, SIGNING_IN_EVERYWHERE, SignInLimits, SigningIn, SocketPlaces, client_ip,
    now_seconds,
};
use crate::App;
use crate::account::steps::Session;
use crate::community::{CommunityService, Failure};
use crate::delivery::ended::Ended;
use crate::error::ApiError;
use crate::events::Events;
use crate::hearing::Hearing;
use crate::limits::Bucket;
use crate::{random_bytes, requests_table, sealed};

/// How long after its hour a pass is good on a line: everybody's ends at once,
/// and who shows the next one at a moment of their own isn't cut off.
const AFTER_ITS_HOUR: u64 = 10 * 60;
/// How long an old line stays open without a new pass.
const OLD_FOR: Duration = Duration::from_secs(60);
/// Spaces one request may open.
const MOST_AT_ONCE: usize = 200;
/// Spaces a line opens: as many as it may have at once, then so many a second.
/// Each takes a signature to check and some of the database.
const OPENED_PER_SECOND: f64 = 20.0;
/// Passes a line shows after its first: so many at once, and a second. One an
/// hour and one each time passes end is all it needs.
const PASSES_BURST: f64 = 10.0;
const PASSES_PER_SECOND: f64 = 0.1;

/// The number of a pass that was shown, and what tells its line of a newer one.
type ByPass = (u64, oneshot::Sender<()>);
/// The number of a seat, and what tells its line that it is another's.
type BySeat = (u64, mpsc::UnboundedSender<Taken>);

/// The lines open at this process, and the limits on them: each network has as
/// many as it has of signed-in connections, counted by themselves.
pub struct Lines {
    opening: Arc<SigningIn>,
    opens: SignInLimits,
    sockets: SocketPlaces,
    /// The number that ends passes, as it was last read.
    ended: watch::Sender<Option<Ended>>,
    /// The line each pass is on, by its hash; dropping one tells that line to
    /// close.
    passes: Mutex<HashMap<Vec<u8>, ByPass>>,
    /// The line on which each key has each space open.
    seats: Mutex<HashMap<(u64, PublicKey), BySeat>>,
    /// Numbers the passes shown and the seats taken.
    next: AtomicU64,
}

/// The seat of this number in `space` is another line's now.
struct Taken {
    space: u64,
    seat: u64,
}

impl Default for Lines {
    fn default() -> Self {
        Self {
            opening: Arc::default(),
            opens: SignInLimits::default(),
            sockets: SocketPlaces::default(),
            ended: watch::channel(None).0,
            passes: Mutex::default(),
            seats: Mutex::default(),
            next: AtomicU64::new(0),
        }
    }
}

impl Lines {
    /// Passes are ended by what `ended` says now.
    pub(crate) fn ended(&self, ended: Ended) {
        self.ended.send_if_modified(|before| {
            let changed = *before != Some(ended);
            *before = Some(ended);
            changed
        });
    }

    /// How many spaces all lines here have open together.
    #[doc(hidden)]
    pub fn seats_taken(&self) -> usize {
        self.seats.lock().expect("seats lock").len()
    }

    /// How many passes lines here are open with.
    #[doc(hidden)]
    pub fn passes_shown(&self) -> usize {
        self.passes.lock().expect("passes lock").len()
    }
}

/// How long from `now` a pass given out in `period` is good on a line: to the
/// end of its hour and a while, but for that while where passes are to end and
/// can't yet (`owed`). `None` where it isn't any more.
fn good_for(period: u64, owed: bool, now: u64) -> Option<Duration> {
    let while_after = if owed { 0 } else { AFTER_ITS_HOUR };
    let ends = (period + 1) * tokens::PERIOD_SECONDS + while_after;
    (ends > now).then(|| Duration::from_secs(ends - now))
}

/// The pass a line is open with.
struct Pass {
    period: u64,
    /// The number that ended the passes before it.
    number: u64,
    until: Instant,
    lines: Arc<Lines>,
    hash: Vec<u8>,
    id: u64,
    /// Ready once a newer line showed the same.
    newer: oneshot::Receiver<()>,
}

impl Pass {
    /// The one `open` shows, if it is good now. It is this line's from then on.
    async fn shown(app: &App, open: &pb::OpenLine) -> Result<Self, Failure> {
        let now = now_seconds();
        let shown = open.pass.as_ref();
        let paid = sealed::check_by_line(&app.tokens, shown, Class::Line, 1, now).await?;
        let (period, number) = shown.map_or((0, 0), |pass| (pass.period, pass.ended));
        let good_for = good_for(period, false, now).ok_or_else(sealed::stale)?;
        let lines = app.line.clone();
        let hash = paid.only().0.to_vec();
        let id = lines.next.fetch_add(1, Relaxed);
        let (tell, newer) = oneshot::channel();
        let before = lines
            .passes
            .lock()
            .expect("passes lock")
            .insert(hash.clone(), (id, tell));
        drop(before);
        Ok(Self {
            period,
            number,
            until: Instant::now() + good_for,
            lines,
            hash,
            id,
            newer,
        })
    }

    /// Whether it is good still as passes are `ended` now; ends it sooner where
    /// that is so.
    fn lasts(&mut self, ended: Option<Ended>) -> bool {
        let Some(ended) = ended else { return true };
        if ended.owed {
            let left = good_for(self.period, true, now_seconds()).unwrap_or_default();
            self.until = self.until.min(Instant::now() + left);
        }
        // A pass just shown may be newer than what was last read.
        ended.number <= self.number
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        let mut passes = self.lines.passes.lock().expect("passes lock");
        if passes.get(&self.hash).is_some_and(|(id, _)| *id == self.id) {
            passes.remove(&self.hash);
        }
    }
}

/// A space that a line has open, and as whom. While it lasts, and the line
/// isn't old, the key's device counts as connected there.
struct Seat {
    id: u64,
    member: PublicKey,
    key: PublicKey,
    community: Arc<CommunityService>,
    /// [`CommunityService::written`] when it was last seen to list the key.
    written: u64,
    connected: bool,
    lines: Arc<Lines>,
    events: Arc<Events>,
}

impl Seat {
    /// Takes the space for the line that `tell` reaches, from any older line
    /// that has it open by the same key.
    fn take(
        app: &App,
        community: Arc<CommunityService>,
        (member, key): (PublicKey, PublicKey),
        written: u64,
        tell: &mpsc::UnboundedSender<Taken>,
    ) -> Self {
        let space = community.space();
        let lines = app.line.clone();
        let id = lines.next.fetch_add(1, Relaxed);
        let before = lines
            .seats
            .lock()
            .expect("seats lock")
            .insert((space, key), (id, tell.clone()));
        if let Some((seat, line)) = before {
            // One that closed needs no word.
            let _ = line.send(Taken { space, seat });
        }
        let mut seat = Self {
            id,
            member,
            key,
            community,
            written,
            connected: false,
            lines,
            events: app.events.clone(),
        };
        seat.connect(true);
        seat
    }

    /// Whether its device is told what happens there from now on: one that
    /// isn't is woken, and nothing is asked of it.
    fn connect(&mut self, connected: bool) {
        let space = self.community.space();
        match (self.connected, connected) {
            (false, true) => self.events.device_opened(space, self.key),
            (true, false) => self.events.device_closed(space, self.key),
            _ => {}
        }
        self.connected = connected;
    }

    /// Whether the space is there and lists the key still. Asked before all that
    /// is done or told there, and read again only once its state changed.
    async fn stands(&mut self) -> bool {
        let written = self.community.written();
        if self.community.is_deleted() {
            return false;
        }
        if written == self.written {
            return true;
        }
        self.written = written;
        lists(&self.community, &self.member, &self.key).await
    }

    /// As whom requests are made here.
    fn session(&self) -> Session {
        Session {
            identity: self.member,
            device: self.key,
            way: None,
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.connect(false);
        let space = self.community.space();
        let mut seats = self.lines.seats.lock().expect("seats lock");
        let of = (space, self.key);
        if seats.get(&of).is_some_and(|(id, _)| *id == self.id) {
            seats.remove(&of);
        }
    }
}

/// Whether `community` lists `key` as one of `member`'s devices: what a line's
/// right in a space rests on.
async fn lists(community: &CommunityService, member: &PublicKey, key: &PublicKey) -> bool {
    community.is_member_device_of(member, key).await
}

pub async fn upgrade(
    ws: WebSocketUpgrade,
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let ip = client_ip(app.config.behind_proxy, peer, &headers);
    let unsigned = match waiting(&app, &app.line.opening, &peer, ip) {
        Ok(unsigned) => unsigned,
        Err(refused) => return *refused,
    };
    ws.read_buffer_size(READ_BUFFER_BYTES)
        .max_message_size(MAX_FRAME_BYTES)
        .max_frame_size(MAX_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            if let Err(reason) = run(app, socket, ip, unsigned).await {
                tracing::debug!(reason, "line closed");
            }
        })
}

fn rate_limited(wait: u64) -> ApiError {
    let why = format!("Slow down. Try again {}.", wait::after(wait));
    ApiError::new(ErrorCode::RateLimited, why)
}

fn closed(space: u64, why: Why) -> WsMessage {
    frame(
        space,
        Frame::SpaceClosed(pb::SpaceClosed { why: why as i32 }),
    )
}

/// The spaces of one line, and what each needs of it.
struct Spaces {
    seats: HashMap<u64, Seat>,
    /// Those that closed while the line was old, to be told once it isn't.
    untold: Vec<(u64, Why)>,
    /// Reached by newer lines that take a space over.
    tell: mpsc::UnboundedSender<Taken>,
    challenge: [u8; 32],
}

impl Spaces {
    /// Whether their devices are told what happens ([`Seat::connect`]).
    fn connect(&mut self, connected: bool) {
        for seat in self.seats.values_mut() {
            seat.connect(connected);
        }
    }

    /// Closes `space`, if it is open.
    fn close(&mut self, events: &mut Hearing, space: u64, why: Why) {
        if self.seats.remove(&space).is_some() {
            events.stop(space);
            self.untold.push((space, why));
        }
    }

    /// Closes `space` where it doesn't list its key any more. Whether it is open
    /// still.
    async fn look_at(&mut self, events: &mut Hearing, space: u64) -> bool {
        let Some(seat) = self.seats.get_mut(&space) else {
            return false;
        };
        let stands = events.during(seat.stands()).await;
        if !stands {
            self.close(events, space, Why::Gone);
        }
        stands
    }

    /// Opens the space that `asked` names, on this line alone.
    async fn open(
        &mut self,
        app: &App,
        events: &mut Hearing,
        asked: pb::OpenedBy,
    ) -> Result<pb::Ready, ApiError> {
        let space = asked.space;
        let malformed = |_| ApiError::malformed();
        let member = PublicKey::from_bytes(&asked.member).map_err(malformed)?;
        let key = PublicKey::from_bytes(&asked.device_key).map_err(malformed)?;
        let signed = asked.signature.ok_or_else(ApiError::malformed)?;
        let says = pb::LineSpace {
            challenge: self.challenge.to_vec(),
            server_name: app.config.domain.to_string(),
            space,
            member: member.to_vec(),
        };
        // Before anything is looked up: nobody asks for a space by a key they
        // haven't.
        let signs = key
            .verify(Purpose::LineSpace, &signed)
            .ok()
            .and_then(|body| pb::LineSpace::decode(body).ok());
        if signs != Some(says) {
            return Err(ApiError::new(
                ErrorCode::BadSignature,
                "This device couldn't show that it belongs in this conversation. The app will try again.",
            ));
        }
        if self.seats.len() >= MAX_OPEN_SPACES && !self.seats.contains_key(&space) {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "Too many conversations open at once on this connection.",
            ));
        }
        let community = match events.during(app.spaces.get(space)).await {
            Ok(community) => community.filter(|_| space != 0),
            Err(crate::error::ServerError::SetAside(_)) => return Err(ApiError::set_aside()),
            Err(e) => return Err(ApiError::failed(&e)),
        };
        // The same words where it isn't there as where it doesn't list the key.
        let community = community.ok_or_else(not_known)?;
        let written = community.written();
        if !events.during(lists(&community, &member, &key)).await {
            return Err(not_known());
        }
        let seat = Seat::take(app, community.clone(), (member, key), written, &self.tell);
        self.seats.insert(space, seat);
        // From before its head is read, so that no entry falls between.
        events.hear(space, member, key);
        Ok(events.during(ready(app, &community, (&member, &key))).await)
    }
}

/// The `Ready` of a space opened on a line for its `member`'s `key`. What is an
/// account's isn't in it.
async fn ready(
    app: &App,
    community: &CommunityService,
    (member, key): (&PublicKey, &PublicKey),
) -> pb::Ready {
    let (last_resort_held, key_packages_held) =
        crate::delivery::key_packages_held(&app.pool, community.space(), key).await;
    pb::Ready {
        member: true,
        head: community.head().await,
        shared_groups: app.events.group_mode() == moose_log::encryption::GroupMode::Shared,
        last_resort_held,
        key_packages_held,
        message_timer: true,
        server_time: now_seconds(),
        max_file: app.media.max_file(),
        numbers_lost: numbers_lost(app, true),
        lost_given: community.holds_lost().await,
        names_lacked: community.names_lacked(member).await,
        ..Default::default()
    }
}

/// What the line answers once its pass is shown.
fn line_open(app: &App, pass: &Pass, challenge: &[u8; 32]) -> Reply {
    let left = pass.until.saturating_duration_since(Instant::now());
    Reply::LineOpen(pb::LineOpen {
        challenge: challenge.to_vec(),
        server_name: app.config.domain.to_string(),
        good_for: u32::try_from(left.as_secs()).unwrap_or(u32::MAX),
    })
}

/// What a line does next.
enum Next {
    Said(Said),
    Event(Arc<crate::Outgoing>),
    Returned(Result<Arc<crate::events::Rejoined>, broadcast::error::RecvError>),
    Taken(Taken),
    /// Passes may have been ended.
    Ended,
    /// The hour of its pass is over, or it was old for too long.
    Over,
    /// The commit in parts wasn't whole in time.
    Lapsed,
}

async fn run(
    app: Arc<App>,
    socket: WebSocket,
    ip: IpAddr,
    unsigned: Unsigned,
) -> Result<(), &'static str> {
    let Unsigned {
        mut place,
        allowance,
    } = unsigned;
    let lines = app.line.clone();
    let (tx, mut rx) = socket.split();
    let mut tx = ToClient::new(tx, &app.config);
    let first = tokio::select! {
        first = tokio::time::timeout(AUTH_TIMEOUT, next_frame(&mut rx)) => {
            first.map_err(|_| "no pass in time")??
        }
        _ = &mut place.evicted => {
            let _ = tx.send(try_again(1, SIGNING_IN_EVERYWHERE)).await;
            return Err("closed for a newer line opening");
        }
    };
    let id = first.request_id;
    let Some(Request::OpenLine(open)) = first.request.filter(|_| first.space == 0) else {
        let e = ApiError::new(ErrorCode::NotAuthenticated, "Show a pass first.");
        let _ = tx
            .send(COMMUNITY.error(id, &e, "request before a pass"))
            .await;
        return Err("request before a pass");
    };
    // Before the pass is checked, which costs more than to ask.
    if let Err(wait) = lines.opens.spend(ip, std::time::Instant::now()) {
        let refused = COMMUNITY.error(id, &rate_limited(wait), "line rate");
        let _ = tx.send(refused).await;
        let _ = tx.send(try_again(wait, SIGN_INS_FROM_NETWORK)).await;
        return Err("lines rate limited");
    }
    let Some(_places) = lines.sockets.of_network(ip) else {
        let e = ApiError::new(ErrorCode::RateLimited, OPEN_FROM_NETWORK);
        let _ = tx.send(COMMUNITY.error(id, &e, "lines per network")).await;
        return Err("too many lines for the network");
    };
    // From before the pass is checked, so that no rise falls between.
    let mut ended = lines.ended.subscribe();
    let mut pass = match Pass::shown(&app, &open).await {
        Ok(pass) => pass,
        Err(refused) => {
            let _ = tx.send(COMMUNITY.failure(id, refused)).await;
            return Err("pass refused");
        }
    };
    drop(place);
    allowance.lift();

    let (tell, mut taken) = mpsc::unbounded_channel();
    let mut spaces = Spaces {
        seats: HashMap::new(),
        untold: Vec::new(),
        tell,
        challenge: random_bytes(),
    };
    let mut events = Hearing::of_spaces(app.events.subscribe());
    let mut returns = app.events.returns();
    tx.send(COMMUNITY.reply(id, line_open(&app, &pass, &spaces.challenge)))
        .await?;

    let idle_timeout = app.config.idle_timeout;
    let idle = tokio::time::sleep(idle_timeout);
    tokio::pin!(idle);
    let mut limit = Bucket::new(20.0, 60.0);
    let mut opening = Bucket::new(OPENED_PER_SECOND, MAX_OPEN_SPACES as f64);
    let mut renewing = Bucket::new(PASSES_PER_SECOND, PASSES_BURST);
    let mut assembly: Option<Assembly> = None;
    // Since when nothing is told and answered here.
    let mut old = !pass.lasts(*ended.borrow_and_update());
    if old {
        pass.until = Instant::now() + OLD_FOR;
        tx.send(frame(0, Frame::LineOld(pb::LineOld {}))).await?;
    }
    loop {
        if !old {
            for (space, why) in std::mem::take(&mut spaces.untold) {
                tx.send(closed(space, why)).await?;
            }
        }
        let due = assembly.as_ref().map(|a| a.due);
        let next = tokio::select! {
            incoming = next_message(&mut rx) => Next::Said(incoming?),
            event = events.next() => match event {
                Ok(out) => Next::Event(out),
                // It opens another and asks from the last it has.
                Err(broadcast::error::RecvError::Lagged(_)) => return Err("fell behind"),
                Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
            },
            returned = returns.recv() => Next::Returned(returned),
            Some(seat) = taken.recv() => Next::Taken(seat),
            changed = ended.changed(), if !old => {
                changed.map_err(|_| "server stopping")?;
                Next::Ended
            }
            _ = &mut pass.newer => {
                let _ = tx.send(WsMessage::Close(None)).await;
                return Err("its pass was shown on a newer line");
            }
            () = tokio::time::sleep_until(pass.until) => Next::Over,
            () = async {
                match due {
                    Some(due) => tokio::time::sleep_until(due).await,
                    None => std::future::pending().await,
                }
            } => Next::Lapsed,
            () = &mut idle => {
                let _ = tx.send(WsMessage::Close(None)).await;
                return Err("idle");
            }
        };
        let request = match next {
            Next::Said(said) => {
                idle.as_mut().reset(Instant::now() + idle_timeout);
                match said {
                    Said::Frame(request) => *request,
                    Said::Ping | Said::Pong(_) => continue,
                }
            }
            Next::Event(out) => {
                let space = out.space;
                if !old && let Some(seat) = spaces.seats.get(&space) {
                    // Also the entry that took its key off, and nothing after.
                    let told = out.frame_for(&seat.key).clone();
                    tx.send(WsMessage::Binary(told)).await?;
                    spaces.look_at(&mut events, space).await;
                }
                continue;
            }
            Next::Returned(returned) => {
                match returned {
                    Ok(r) => {
                        let seat = spaces.seats.get(&r.space);
                        if seat.is_some_and(|s| r.names(|_| true, &s.member, &s.key)) {
                            spaces.close(&mut events, r.space, Why::Anew);
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let all: Vec<u64> = spaces.seats.keys().copied().collect();
                        for space in all {
                            spaces.close(&mut events, space, Why::Anew);
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => return Err("server stopping"),
                }
                continue;
            }
            Next::Taken(Taken { space, seat }) => {
                // It may have opened the space again itself since.
                if spaces.seats.get(&space).is_some_and(|s| s.id == seat) {
                    spaces.close(&mut events, space, Why::Taken);
                }
                continue;
            }
            Next::Ended | Next::Over => {
                let over = matches!(next, Next::Over);
                if over && old {
                    let _ = tx.send(WsMessage::Close(None)).await;
                    return Err("no new pass in time");
                }
                if over || !pass.lasts(*ended.borrow_and_update()) {
                    old = true;
                    pass.until = Instant::now() + OLD_FOR;
                    assembly = None;
                    spaces.connect(false);
                    tx.send(frame(0, Frame::LineOld(pb::LineOld {}))).await?;
                }
                continue;
            }
            Next::Lapsed => {
                assembly = None;
                continue;
            }
        };

        let (id, to) = (request.request_id, To(request.space));
        let now = std::time::Instant::now();
        if let Err(wait) = limit.take(now) {
            tx.send(to.error(id, &rate_limited(wait), "request rate"))
                .await?;
            continue;
        }
        if request.space == 0
            && let Some(Request::OpenLine(open)) = &request.request
        {
            if let Err(wait) = renewing.take(now) {
                tx.send(to.error(id, &rate_limited(wait), "pass rate"))
                    .await?;
                continue;
            }
            match events.during(Pass::shown(&app, open)).await {
                Ok(new) => pass = new,
                Err(refused) => {
                    tx.send(to.failure(id, refused)).await?;
                    continue;
                }
            }
            // A rise since it was checked ends it too.
            if !pass.lasts(*ended.borrow_and_update()) {
                old = true;
                pass.until = Instant::now() + OLD_FOR;
                spaces.connect(false);
                tx.send(to.error(id, &sealed::stale(), "pass ended"))
                    .await?;
                continue;
            }
            tx.send(to.reply(id, line_open(&app, &pass, &spaces.challenge)))
                .await?;
            old = false;
            spaces.connect(true);
            // What happened while it was old was told to nobody here.
            let all: Vec<u64> = spaces.seats.keys().copied().collect();
            for space in all {
                spaces.look_at(&mut events, space).await;
            }
            continue;
        }
        if old {
            tx.send(to.error(id, &sealed::stale(), "line without a pass"))
                .await?;
            continue;
        }
        if request.space == 0 {
            let reply = match request.request {
                // Only so that the line stays open: a browser sends no pings.
                Some(Request::GetHead(_)) => Reply::Head(pb::Head::default()),
                Some(Request::OpenSpaces(asked)) => {
                    let n = asked.spaces.len();
                    if n == 0 || n > MOST_AT_ONCE {
                        tx.send(to.error(id, &ApiError::malformed(), "spaces at once"))
                            .await?;
                        continue;
                    }
                    if let Err(wait) = opening.take_amount(now, n as f64) {
                        tx.send(to.error(id, &rate_limited(wait), "spaces opened"))
                            .await?;
                        continue;
                    }
                    let mut all = Vec::with_capacity(n);
                    for one in asked.spaces {
                        let space = one.space;
                        let result = match spaces.open(&app, &mut events, one).await {
                            Ok(ready) => Opening::Ready(ready),
                            Err(e) => Opening::Error(e.to_proto("space on a line")),
                        };
                        all.push(pb::SpaceOpened {
                            space,
                            result: Some(result),
                        });
                        // Each is a signature to check: others go between.
                        tokio::task::yield_now().await;
                    }
                    Reply::SpacesOpened(pb::SpacesOpened { spaces: all })
                }
                _ => {
                    let e = ApiError::malformed();
                    tx.send(to.error(id, &e, "not for a line")).await?;
                    continue;
                }
            };
            tx.send(to.reply(id, reply)).await?;
            continue;
        }
        if !spaces.look_at(&mut events, request.space).await {
            tx.send(to.error(id, &not_open(), "space not opened"))
                .await?;
            continue;
        }
        let Some(seat) = spaces.seats.get(&request.space) else {
            continue;
        };
        let (community, session) = (seat.community.clone(), seat.session());
        let asked = match request.request {
            Some(asked) if requests_table::of(&asked).on_line => asked,
            _ => {
                tx.send(to.error(id, &ApiError::malformed(), "not for a line"))
                    .await?;
                continue;
            }
        };
        let asked = match asked {
            Request::SubmitCommitPart(part) => {
                match take_part(&app, session.identity, &mut assembly, to, id, part) {
                    Part::Answer(reply) => {
                        tx.send(reply).await?;
                        continue;
                    }
                    Part::Whole(commit) => Request::SubmitCommit(commit),
                }
            }
            asked => asked,
        };
        let large = match asked {
            Request::GetCommits(_) | Request::GetWelcome(_) => {
                match LargeReply::reserve(&app, session.identity) {
                    Some(slot) => Some(events.during(slot.acquire()).await?),
                    None => {
                        let busy = ApiError::new(ErrorCode::RateLimited, TOO_MANY_DOWNLOADS);
                        tx.send(to.error(id, &busy, "large replies per member"))
                            .await?;
                        continue;
                    }
                }
            }
            _ => None,
        };
        let answer = handle(&app, &community, to, &session, None, id, Some(asked));
        let answer = events.during(answer).await;
        tx.send(answer).await?;
        drop(large);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_is_good_for_its_hour_and_ten_minutes_but_not_where_it_is_to_end() {
        let hour = 500_000;
        let at = |seconds| hour * tokens::PERIOD_SECONDS + seconds;
        let seconds = |owed, now| good_for(hour, owed, now).map(|left| left.as_secs());
        assert_eq!(seconds(false, at(0)), Some(4200));
        assert_eq!(seconds(false, at(4199)), Some(1));
        assert_eq!(seconds(false, at(4200)), None);
        assert_eq!(seconds(true, at(3599)), Some(1));
        assert_eq!(seconds(true, at(3600)), None);
    }
}
