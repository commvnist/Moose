//! People's devices, each running the app's engines as the web app's worker
//! does (web/src/worker.ts): what an engine asks to have saved is saved
//! before what it sends goes out, a lost connection is tried again, and what
//! a server tells of moves, documents and keys is acted on.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use moose_client::{Engine, Event, Intent, Keep, Restored, rich};
use moose_core::keys::{PublicKey, SigningKey};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, client_frame::Request};
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::clock;

/// How long a change nothing waits for may stay unsaved (saver.ts).
const SOON_MS: u64 = 1_500;
/// How long a connection may say nothing before the app asks something
/// (worker.ts, `KEEP_OPEN_MS`).
const KEEP_OPEN_MS: u64 = 60_000;

pub type Reference = [u8; 16];

/// A message as a device shows it.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: u64,
    pub sender: PublicKey,
    pub device: PublicKey,
    /// When the server got it (Unix s).
    pub time: u64,
    /// The thread it is in, which is read once opened.
    pub thread: Option<moose_client::ThreadRef>,
    pub kind: rich::Kind,
    pub text: String,
    pub target_ref: Option<Reference>,
    pub hash: [u8; 32],
}

/// What a device keeps of one place on its disk.
#[derive(Clone)]
pub struct Disk {
    pub state: Vec<u8>,
    pub queued: Vec<Vec<u8>>,
    pub host: usize,
    pub space: u64,
}

/// LiveKit's keyring of a call: the slot and key this device sends by, and
/// others' keys by slot.
#[derive(Clone, Default)]
pub struct CallKeys {
    pub sends_by: Option<(u8, [u8; 16])>,
    pub opens: BTreeMap<(PublicKey, u8), [u8; 16]>,
}

/// One engine of a device: of the community, a conversation, or one that
/// only signs in at a server for the conversations there.
pub struct Seat {
    /// Its own number, which no other has: answers to an engine that is no
    /// more go nowhere.
    pub number: u64,
    /// Which of the world's places it is of; `None`: it only signs in.
    pub place: Option<usize>,
    pub host: usize,
    pub space: u64,
    pub engine: Box<Engine>,
    /// How this device gets in, until it is.
    pub intent: Option<Intent>,
    pub disk: Option<Disk>,
    unsaved_since: Option<u64>,
    /// What the engine said as it went to another server.
    events: Vec<Event>,
    /// Its hub and space there, while it is read from a copy, or reached
    /// through the home, instead.
    pub reading: Option<(usize, u64)>,
    pub relayed: bool,
    /// The space of the copy this person's home keeps.
    pub replica: Option<u64>,
    pub replica_asked: u64,
    pub rows: BTreeMap<(u64, Reference), Row>,
    /// What moderators deleted.
    pub gone: HashSet<(u64, u64)>,
    /// The references shown since this engine started.
    pub shown: BTreeMap<(u64, Reference), u64>,
    /// The channels it lacks keys of older messages in.
    pub lacks: BTreeSet<u64>,
    pub keys: BTreeMap<u64, CallKeys>,
    /// The calls this device is in.
    pub calls: BTreeSet<u64>,
    /// When it is opened again, not having been let in.
    pub again_at: Option<u64>,
    pub tries: u32,
    pub failed_over_at: u64,
    pub reported_at: u64,
    pub relay_failed_at: u64,
    pub taken_from_older: bool,
    /// What the app last said of its server having been put back.
    pub restored: Restored,
    /// What it held as that was last looked at (follow.rs), and what its
    /// person was shown as they went on with another log.
    pub knew: Option<super::follow::Knew>,
    pub agreed: Vec<String>,
    /// How many messages had been written when this session joined.
    pub joined_after: usize,
    /// How often in a row its engine asked for a moment gone by, just after
    /// it was given that moment.
    pub woken_in_vain: u32,
}

/// So often in a row is without end.
pub const IN_VAIN: u32 = 1_000;

impl Seat {
    pub fn new(
        place: Option<usize>,
        host: usize,
        space: u64,
        engine: Engine,
        intent: Option<Intent>,
    ) -> Self {
        static NUMBERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            number: NUMBERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            events: Vec::new(),
            place,
            host,
            space,
            engine: Box::new(engine),
            intent,
            disk: None,
            unsaved_since: None,
            reading: None,
            relayed: false,
            replica: None,
            replica_asked: 0,
            rows: BTreeMap::new(),
            gone: HashSet::new(),
            shown: BTreeMap::new(),
            lacks: BTreeSet::new(),
            keys: BTreeMap::new(),
            calls: BTreeSet::new(),
            knew: None,
            agreed: Vec::new(),
            again_at: None,
            tries: 0,
            failed_over_at: 0,
            reported_at: 0,
            relay_failed_at: 0,
            restored: Restored::Over,
            taken_from_older: false,
            joined_after: 0,
            woken_in_vain: 0,
        }
    }

    /// The server and space of its place, wherever it is reached.
    pub fn hub(&self) -> (usize, u64) {
        self.reading.unwrap_or((self.host, self.space))
    }

    pub fn is_read_only(&self) -> bool {
        self.reading.is_some() && !self.relayed
    }

    pub fn save(&mut self) {
        let (host, space) = self.hub();
        self.disk = Some(Disk {
            state: self.engine.snapshot(),
            queued: Vec::new(),
            host,
            space,
        });
        self.unsaved_since = None;
    }

    /// Saves what the engine asked to have saved, as far as anything waits
    /// for it.
    fn keep(&mut self, now: u64) {
        let texts = self.engine.take_queued();
        let moved = self.engine.take_log_moved();
        let keep = match self.engine.take_keep() {
            _ if moved => Keep::State,
            keep => keep,
        };
        match keep {
            Keep::Nothing => {}
            Keep::State | Keep::Now => return self.save(),
            Keep::Soon | Keep::Queued => {
                self.unsaved_since.get_or_insert(now);
            }
        }
        if !texts.is_empty() {
            match &mut self.disk {
                Some(disk) => disk.queued.extend(texts),
                None => return self.save(),
            }
        }
        if self.unsaved_since.is_some_and(|at| now >= at + SOON_MS) {
            self.save();
        }
    }

    /// Whether anything a person did here still waits for the server.
    pub fn waits(&self) -> Option<String> {
        let e = &self.engine;
        let texts: Vec<String> = e.queued().into_iter().map(|u| u.text.body).collect();
        let (edits, deletions) = (e.edits_queued().len(), e.deletions_queued().len());
        let changes = e.changes_waiting();
        (!texts.is_empty() || edits + deletions + changes > 0).then(|| {
            format!("texts {texts:?}, {edits} edits, {deletions} deletions, {changes} changes")
        })
    }

    /// Whether it still has to get in, or to set up what it started.
    pub fn is_on_its_way(&self) -> bool {
        self.intent
            .as_ref()
            .is_some_and(|intent| !self.is_member() || !self.has_done(intent))
    }

    /// Whether a member has done what `intent` asks for.
    pub fn has_done(&self, intent: &Intent) -> bool {
        !matches!(intent, Intent::Start { .. } | Intent::Found { .. })
            || self.engine.is_set_up(intent)
    }

    pub fn is_member(&self) -> bool {
        self.engine.is_member() && !self.engine.is_removed()
    }
}

/// How a connection ends in the middle of a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    /// Before the server got it.
    Before,
    /// After the server did it, and before its answer arrived.
    After,
}

struct Socket {
    sink: futures_util::stream::SplitSink<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        WsMessage,
    >,
    frames: mpsc::UnboundedReceiver<Vec<u8>>,
    reader: tokio::task::JoinHandle<()>,
}

/// A device's connection to one server.
pub struct Line {
    socket: Option<Socket>,
    pub signed_in: bool,
    pub retry_at: u64,
    backoff: u64,
    pub cut: Option<Cut>,
    /// What either side says until then arrives only then.
    pub slow_until: u64,
    outgoing: Vec<Vec<u8>>,
    said_at: u64,
    pub unanswered: BTreeMap<(u64, u64), &'static str>,
    pub lost_at: Option<u64>,
}

impl Line {
    pub fn new() -> Self {
        Self {
            socket: None,
            signed_in: false,
            retry_at: 0,
            backoff: 1_000,
            cut: None,
            slow_until: 0,
            outgoing: Vec::new(),
            said_at: 0,
            unanswered: BTreeMap::new(),
            lost_at: None,
        }
    }

    pub fn is_up(&self) -> bool {
        self.socket.is_some()
    }

    pub fn close(&mut self) {
        if let Some(socket) = self.socket.take() {
            socket.reader.abort();
        }
    }
}

/// The answer to a sealed request posted beside the connection.
pub struct Posted {
    pub device: u64,
    pub run: u64,
    pub engine: u64,
    pub id: u64,
    pub answer: Result<Option<Vec<u8>>, ()>,
}

pub struct Device {
    /// Its own number, which none before it had.
    pub number: u64,
    pub person: usize,
    pub name: String,
    pub key: SigningKey,
    pub certificate: pb::Signed,
    pub document: pb::Signed,
    pub seats: Vec<Seat>,
    pub lines: Vec<Line>,
    /// Its app is closed or it has no network.
    pub away: bool,
    /// Counts the times its app started: an answer for an earlier one goes
    /// nowhere.
    pub run: u64,
    pub posts: usize,
    pub requests: BTreeMap<&'static str, u64>,
    /// What was refused, and why.
    pub refused: BTreeMap<(u64, String), u64>,
    pub largest: usize,
    /// The last it asked and was answered.
    pub lately: std::collections::VecDeque<String>,
}

pub struct Net {
    pub hosts: Vec<std::net::SocketAddr>,
    pub wake: Arc<Notify>,
    pub posted: mpsc::UnboundedSender<Posted>,
    pub http: reqwest::Client,
}

pub fn name_of(request: &Request) -> &'static str {
    // The variant's name, up to its content.
    let whole = format!("{request:?}");
    let name = whole.split('(').next().unwrap_or_default().to_owned();
    static NAMES: std::sync::Mutex<BTreeSet<&'static str>> = std::sync::Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap();
    if let Some(known) = names.get(name.as_str()) {
        return known;
    }
    let kept: &'static str = Box::leak(name.into_boxed_str());
    names.insert(kept);
    kept
}

impl Device {
    /// The engine that signs in at `host`.
    pub fn base(&self, host: usize) -> Option<usize> {
        let at = |s: &Seat| s.space == 0 && s.host == host && s.reading.is_none();
        self.seats.iter().position(at)
    }

    /// The engine for `place`, while its server can be reached: only then
    /// does the app let a person change anything (worker.ts, `unreachable`).
    pub fn online_at(&mut self, place: usize) -> Option<&mut Seat> {
        let seat = self.seat_of(place)?;
        self.lines[self.seats[seat].host]
            .signed_in
            .then(|| &mut self.seats[seat])
    }

    pub fn seat_of(&self, place: usize) -> Option<usize> {
        self.seats.iter().position(|s| s.place == Some(place))
    }

    fn note(&mut self, said: String) {
        if std::env::var_os("MOOSE_CHAOS_TRACE").is_some() {
            eprintln!("@{} {} {said}", clock::now_ms(), self.name);
        }
        self.lately.push_back(said);
        if self.lately.len() > 60 {
            self.lately.pop_front();
        }
    }

    fn address(&self) -> String {
        let n = self.number + 1;
        format!("10.{}.{}.7", n / 250, n % 250)
    }

    pub async fn connect(&mut self, host: usize, net: &Net) -> bool {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let from = self.address();
        let line = &mut self.lines[host];
        let now = clock::now_ms();
        let mut request = format!("ws://{}/v1/gateway", net.hosts[host])
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("x-forwarded-for", from.parse().unwrap());
        let Ok((socket, _)) = tokio_tungstenite::connect_async(request).await else {
            line.retry_at = now + line.backoff;
            line.backoff = (line.backoff * 2).min(30_000);
            line.lost_at.get_or_insert(now);
            return false;
        };
        let (sink, mut stream) = socket.split();
        let (to, frames) = mpsc::unbounded_channel();
        let wake = net.wake.clone();
        let reader = tokio::spawn(async move {
            while let Some(Ok(message)) = stream.next().await {
                match message {
                    WsMessage::Binary(bytes) => {
                        if to.send(bytes.to_vec()).is_err() {
                            break;
                        }
                        wake.notify_one();
                    }
                    WsMessage::Close(_) => break,
                    _ => {}
                }
            }
            drop(to);
            wake.notify_one();
        });
        line.socket = Some(Socket {
            sink,
            frames,
            reader,
        });
        line.said_at = now;
        line.unanswered.clear();
        line.outgoing.clear();
        true
    }

    /// Ends the connection to `host`, to be made again at once.
    pub fn hang_up(&mut self, host: usize) {
        self.drop_line(host);
        let line = &mut self.lines[host];
        line.retry_at = 0;
        line.backoff = 1_000;
    }

    /// The connection to `host` is gone, and what was on its way with it.
    pub fn drop_line(&mut self, host: usize) {
        let now = clock::now_ms();
        let line = &mut self.lines[host];
        let Some(socket) = line.socket.take() else {
            return;
        };
        socket.reader.abort();
        line.retry_at = now + line.backoff;
        line.backoff = (line.backoff * 2).min(30_000);
        line.signed_in = false;
        line.outgoing.clear();
        line.unanswered.clear();
        line.cut = None;
        line.lost_at.get_or_insert(now);
        for seat in self.seats.iter_mut().filter(|s| s.host == host) {
            seat.engine.disconnected();
        }
    }

    pub fn signed_in(&mut self, host: usize) {
        let line = &mut self.lines[host];
        line.signed_in = true;
        line.backoff = 1_000;
        line.lost_at = None;
    }

    /// Takes what arrived, and lets what is due happen. Whether anything did.
    pub async fn receive(&mut self) -> bool {
        let now = clock::now_ms();
        let mut moved = false;
        for host in 0..self.lines.len() {
            let line = &mut self.lines[host];
            if line.slow_until > now {
                continue;
            }
            let Some(socket) = &mut line.socket else {
                continue;
            };
            let mut ended = false;
            let mut taken = Vec::new();
            while taken.len() < 32 {
                match socket.frames.try_recv() {
                    Ok(frame) => taken.push(frame),
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        ended = true;
                        break;
                    }
                }
            }
            for frame in taken {
                moved = true;
                let decoded = pb::ServerFrame::decode(frame.as_slice()).unwrap();
                if let Some(pb::server_frame::Frame::Response(r)) = &decoded.frame {
                    let asked = (decoded.space, r.request_id);
                    let name = self.lines[host].unanswered.remove(&asked);
                    if let Some(pb::response::Result::Error(e)) = &r.result {
                        let what = format!("{} {:?}", name.unwrap_or("?"), e.code());
                        *self.refused.entry((decoded.space, what)).or_default() += 1;
                    }
                    let said = match &r.result {
                        Some(pb::response::Result::Error(e)) => format!("{e:?}"),
                        other => format!("{other:?}").chars().take(60).collect(),
                    };
                    if name != Some("GetHead") {
                        self.note(format!("  {}: {said}", r.request_id));
                    }
                }
                if let Some(pb::server_frame::Frame::FromHub(f)) = &decoded.frame {
                    let said = match pb::ServerFrame::decode(f.as_ref()) {
                        Ok(inner) => format!("{:?}", inner.frame),
                        Err(_) => format!("{f:?}"),
                    };
                    let said: String = said.chars().take(200).collect();
                    self.note(format!("  from the hub in {}: {said}", decoded.space));
                }
                for seat in self.seats.iter_mut().filter(|s| s.host == host) {
                    if let Err(e) = seat.engine.receive(&frame, now) {
                        eprintln!("{}: a frame refused: {e:?}", self.name);
                        ended = true;
                    }
                }
            }
            if ended {
                moved = true;
                self.drop_line(host);
            }
        }
        for seat in &mut self.seats {
            if seat.engine.next_wakeup().is_some_and(|at| at <= now) {
                seat.engine.tick(now);
            }
        }
        moved
    }

    /// Saves and sends what the engines gave. Their events, by engine, are
    /// the caller's to act on.
    pub async fn give(&mut self, net: &Net) -> Vec<(u64, Vec<Event>)> {
        let now = clock::now_ms();
        let mut told = Vec::new();
        for i in 0..self.seats.len() {
            let seat = &mut self.seats[i];
            let (frames, mut events) = seat.engine.take();
            events.splice(0..0, std::mem::take(&mut seat.events));
            let sealed = seat.engine.take_sealed();
            seat.keep(now);
            let (host, engine) = (seat.host, seat.number);
            if !events.is_empty() {
                let said: String = format!("{events:?}").chars().take(300).collect();
                told.push((engine, events));
                self.note(format!("  engine {engine} says {said}"));
            }
            for frame in &frames {
                let decoded = pb::ClientFrame::decode(frame.as_slice()).unwrap();
                let Some(request) = &decoded.request else {
                    continue;
                };
                let name = name_of(request);
                *self.requests.entry(name).or_default() += 1;
                let said: String = format!("{request:?}")
                    .chars()
                    .take(if name == "ToHub" { 900 } else { 160 })
                    .collect();
                if name != "GetHead" {
                    self.note(format!(
                        "{} in {} at {host}: {said}",
                        decoded.request_id, decoded.space
                    ));
                }
                self.largest = self.largest.max(frame.len());
                let line = &mut self.lines[host];
                // What goes on to the hub is answered in frames of its own.
                if line.is_up() && name != "ToHub" {
                    line.unanswered
                        .insert((decoded.space, decoded.request_id), name);
                }
            }
            let line = &mut self.lines[host];
            if line.is_up() {
                line.outgoing.extend(frames);
            }
            for (id, frame) in sealed {
                *self.requests.entry("Sealed").or_default() += 1;
                self.post(host, engine, id, frame, net);
            }
        }
        for host in 0..self.lines.len() {
            self.send(host, now).await;
        }
        told
    }

    /// Takes `seat` to `space` at `host`; what it has to say where it was
    /// goes out first.
    pub fn move_seat(&mut self, seat: usize, host: usize, space: u64) {
        let seat = &mut self.seats[seat];
        let (frames, events) = seat.engine.take();
        seat.events.extend(events);
        let line = &mut self.lines[seat.host];
        if line.is_up() {
            line.outgoing.extend(frames);
        }
        (seat.host, seat.space) = (host, space);
        if self.lines[host].signed_in {
            seat.engine.open_space(clock::now_ms());
        }
    }

    /// Reaches `seat`'s hub itself again rather than through the home.
    pub fn unrelay(&mut self, seat: usize, failed: bool) {
        let s = &mut self.seats[seat];
        if !s.relayed || !s.engine.back_to_hub() {
            return;
        }
        let (host, space) = s.reading.take().unwrap();
        s.relayed = false;
        if failed {
            s.relay_failed_at = clock::now_ms();
        }
        self.move_seat(seat, host, space);
    }

    fn post(&mut self, host: usize, engine: u64, id: u64, frame: Vec<u8>, net: &Net) {
        self.posts += 1;
        let cut = match self.lines[host].cut {
            Some(cut) => {
                self.lines[host].cut = None;
                Some(cut)
            }
            None if !self.lines[host].is_up() => Some(Cut::Before),
            None => None,
        };
        let (posted, wake) = (net.posted.clone(), net.wake.clone());
        let (device, run) = (self.number, self.run);
        let ask = net
            .http
            .post(format!("http://{}/v1/sealed", net.hosts[host]))
            .header("x-forwarded-for", self.address())
            .body(frame);
        tokio::spawn(async move {
            let answer = if cut == Some(Cut::Before) {
                Err(())
            } else {
                match ask.send().await {
                    Ok(a) if a.status().is_success() => {
                        a.bytes().await.map(|b| Some(b.to_vec())).map_err(|_| ())
                    }
                    Ok(a) if a.status().as_u16() == 404 => Ok(None),
                    _ => Err(()),
                }
            };
            let answer = if cut.is_some() { Err(()) } else { answer };
            let _ = posted.send(Posted {
                device,
                run,
                engine,
                id,
                answer,
            });
            wake.notify_one();
        });
    }

    /// Takes the answer to a sealed request, unless its app started again
    /// since.
    pub fn answered(&mut self, posted: Posted) {
        self.posts = self.posts.saturating_sub(1);
        let now = clock::now_ms();
        let asked = |s: &&mut Seat| s.number == posted.engine;
        let Some(seat) = self.seats.iter_mut().find(asked) else {
            return;
        };
        match posted.answer {
            Ok(Some(answer)) => {
                if seat.engine.receive(&answer, now).is_err() {
                    seat.engine.sealed_unposted(posted.id, now);
                }
            }
            Ok(None) => seat.engine.sealed_not_served(posted.id, now),
            Err(()) => seat.engine.sealed_unposted(posted.id, now),
        }
    }

    async fn send(&mut self, host: usize, now: u64) {
        let line = &mut self.lines[host];
        if line.slow_until > now || line.outgoing.is_empty() {
            return;
        }
        let Some(socket) = &mut line.socket else {
            line.outgoing.clear();
            return;
        };
        let frames = std::mem::take(&mut line.outgoing);
        line.said_at = now;
        let cut = if line.signed_in {
            line.cut.take()
        } else {
            None
        };
        if cut == Some(Cut::Before) {
            return self.drop_line(host);
        }
        let mut ended = false;
        for frame in frames {
            if socket
                .sink
                .send(WsMessage::Binary(frame.into()))
                .await
                .is_err()
            {
                ended = true;
                break;
            }
        }
        if cut == Some(Cut::After) {
            // The answers come, and nobody is there any more.
            let since = clock::real();
            while !line.unanswered.is_empty()
                && clock::real() - since < std::time::Duration::from_millis(300)
            {
                let wait = std::time::Duration::from_millis(20);
                let Ok(Some(frame)) = tokio::time::timeout(wait, socket.frames.recv()).await else {
                    continue;
                };
                let frame = pb::ServerFrame::decode(frame.as_slice()).unwrap();
                if let Some(pb::server_frame::Frame::Response(r)) = frame.frame {
                    line.unanswered.remove(&(frame.space, r.request_id));
                }
            }
            ended = true;
        }
        if ended {
            self.drop_line(host);
        }
    }

    /// Asks something of each server it said nothing to in a while.
    pub fn keep_open(&mut self) {
        let now = clock::now_ms();
        for host in 0..self.lines.len() {
            let line = &mut self.lines[host];
            if line.signed_in && now >= line.said_at + KEEP_OPEN_MS {
                line.said_at = now;
                if let Some(base) = self.base(host) {
                    self.seats[base].engine.keep_open(now);
                }
            }
        }
    }

    pub fn next_wakeup(&self) -> u64 {
        if self.away {
            return u64::MAX;
        }
        // One that would be woken without end is reported (`World::pass`), and
        // holds up the story no longer.
        let engines = self
            .seats
            .iter()
            .filter(|s| s.woken_in_vain < IN_VAIN)
            .filter_map(|s| s.engine.next_wakeup());
        let saves = self
            .seats
            .iter()
            .filter_map(|s| s.unsaved_since.map(|at| at + SOON_MS));
        let again = self.seats.iter().filter_map(|s| s.again_at);
        let lines = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(host, line)| match line {
                _ if self.base(host).is_none() => None,
                line if line.slow_until > clock::now_ms() => Some(line.slow_until),
                line if !line.is_up() => Some(line.retry_at),
                line => Some(line.said_at + KEEP_OPEN_MS),
            });
        engines
            .chain(saves)
            .chain(again)
            .chain(lines)
            .min()
            .unwrap_or(u64::MAX)
    }

    pub fn is_waiting(&self) -> bool {
        let now = clock::now_ms();
        self.posts > 0
            || self
                .lines
                .iter()
                .any(|l| l.slow_until <= now && !l.unanswered.is_empty())
    }
}
