//! Devices running the client engine against the real server, several at a
//! time and each over its own connection, for test files that take it with
//! `#[path = "common/app.rs"] mod app;`.
#![allow(dead_code)]

use std::time::Duration;

use moose_client::{Engine, Event, Intent, Keep, Keys, Notice};
use moose_core::secrets::Secrets;

use crate::common::*;

/// How long [`run`] waits for what a test expects.
const PATIENCE: Duration = Duration::from_secs(30);

/// How long a server may take to start, a connection to open and a request to
/// be answered: on a busy machine many times what they take alone.
const ANSWERS_IN: Duration = Duration::from_secs(300);

/// What `work` gives; fails where it takes longer than a test waits for it.
async fn in_time<T>(what: &str, work: impl Future<Output = T>) -> T {
    let over = tokio::time::timeout(ANSWERS_IN, work).await;
    over.unwrap_or_else(|_| panic!("no answer in time: {what}"))
}

/// What a test answers a request with, if anything.
pub type Answers = Box<dyn FnMut(&Request) -> Option<Reply> + Send>;

pub struct App {
    /// In a box, as the futures of tests would fill the stack with it.
    pub engine: Box<Engine>,
    socket: Socket,
    addr: SocketAddr,
    pub events: Vec<Event>,
    /// How far this device's clock runs ahead of the server's (ms).
    pub ahead_ms: i64,
    /// Every request it sent, in order.
    pub sent: Vec<Request>,
    /// Answers a request in the server's place, where it gives an answer.
    pub instead: Option<Answers>,
    /// The requests the server never gets to answer.
    pub unanswered: fn(&Request) -> bool,
    /// What the server sends that comes late: held until [`App::let_come`].
    pub late: fn(&Frame) -> bool,
    /// How many of its fetches of the log were answered.
    pub fetched: usize,
    held: Vec<tokio_tungstenite::tungstenite::Bytes>,
}

pub fn keys_of(person: &Person, device: &SigningKey, document: Signed) -> Keys {
    Keys {
        secrets: Secrets::first(person.identity.to_seed()),
        identity: SigningKey::from_seed(&person.identity.to_seed()),
        device: SigningKey::from_seed(&device.to_seed()),
        document,
        certificate: issue_device_certificate(&person.identity, device.public(), "Laptop", 1),
    }
}

impl App {
    pub async fn open(server: &TestServer, person: &Person, intent: Intent) -> Self {
        Self::open_at(server, person, intent, 0).await
    }

    /// As [`App::open`], with a clock that far ahead of the server's.
    pub async fn open_at(
        server: &TestServer,
        person: &Person,
        intent: Intent,
        ahead_ms: i64,
    ) -> Self {
        let keys = keys_of(person, &person.device, person.document(1, vec![]));
        let engine = Engine::new(keys, DOMAIN, intent).unwrap();
        Self::connect(server, engine, ahead_ms).await
    }

    pub async fn joining(server: &TestServer, person: &Person) -> Self {
        let invite_code = b"welcome".to_vec();
        Self::open(server, person, Intent::Join { invite_code }).await
    }

    pub async fn connect(server: &TestServer, engine: Engine, ahead_ms: i64) -> Self {
        account_for_engine(&server.pool, &engine).await;
        let url = format!("ws://{}/v1/gateway", server.addr);
        let socket = in_time("a connection", tokio_tungstenite::connect_async(url)).await;
        let (socket, _) = socket.unwrap();
        Self {
            engine: Box::new(engine),
            socket,
            addr: server.addr,
            events: Vec::new(),
            ahead_ms,
            sent: Vec::new(),
            instead: None,
            unanswered: |_| false,
            late: |_| false,
            fetched: 0,
            held: Vec::new(),
        }
    }

    /// Hands its engine what was held as late, and holds nothing more.
    pub fn let_come(&mut self) {
        self.late = |_| false;
        for bytes in std::mem::take(&mut self.held) {
            self.engine.receive(&bytes, self.clock()).unwrap();
        }
    }

    pub fn clock(&self) -> u64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        (now.as_millis() as u64).saturating_add_signed(self.ahead_ms)
    }

    /// Sends what the engine queued, takes what comes within a moment, and
    /// lets a wake-up that is due pass.
    async fn turn(&mut self) {
        loop {
            let (frames, events) = self.engine.take();
            let _: Keep = self.engine.take_keep();
            self.events.extend(events);
            let sealed = self.engine.take_sealed();
            if frames.is_empty() && sealed.is_empty() {
                break;
            }
            for frame in frames {
                let decoded = pb::ClientFrame::decode(frame.as_slice()).unwrap();
                let lost = decoded.request.as_ref().is_some_and(self.unanswered);
                let answer = match (&mut self.instead, &decoded.request) {
                    (Some(answer), Some(request)) => answer(request),
                    _ => None,
                };
                self.sent.extend(decoded.request);
                if lost {
                    continue;
                }
                if let Some(answer) = answer {
                    let response = pb::Response {
                        request_id: decoded.request_id,
                        result: Some(answer),
                    };
                    let frame = pb::ServerFrame {
                        frame: Some(Frame::Response(response)),
                        space: decoded.space,
                    };
                    let now = self.clock();
                    self.engine.receive(&frame.encode_to_vec(), now).unwrap();
                    continue;
                }
                let message = WsMessage::Binary(frame.into());
                self.socket.send(message).await.unwrap();
            }
            for (_, frame) in sealed {
                self.post(frame).await;
            }
        }
        let wait = Duration::from_millis(5);
        if let Ok(message) = tokio::time::timeout(wait, self.socket.next()).await {
            let message = message.expect("the connection stays open").unwrap();
            if let WsMessage::Binary(bytes) = message {
                let decoded = pb::ServerFrame::decode(bytes.as_ref()).unwrap();
                if let Some(Frame::Response(r)) = &decoded.frame {
                    self.fetched += usize::from(matches!(r.result, Some(Reply::Entries(_))));
                }
                if decoded.frame.as_ref().is_some_and(self.late) {
                    self.held.push(bytes);
                } else {
                    self.engine.receive(&bytes, self.clock()).unwrap();
                }
            }
        }
        let now = self.clock();
        if self.engine.next_wakeup().is_some_and(|at| at <= now) {
            self.engine.tick(now);
        }
    }

    async fn post(&mut self, frame: Vec<u8>) {
        let decoded = pb::ClientFrame::decode(frame.as_slice()).unwrap();
        self.sent.extend(decoded.request);
        let answer = reqwest::Client::new()
            .post(format!("http://{}/v1/sealed", self.addr))
            .body(frame)
            .send()
            .await
            .unwrap();
        let answer = answer.bytes().await.unwrap();
        self.engine.receive(&answer, self.clock()).unwrap();
    }

    /// Hands its engine `entry` as if the server had announced it: a member
    /// whose app names an entry the server never took.
    pub fn announce(&mut self, entry: &Signed) {
        let event = pb::event::Event::EntryAppended(entry.clone());
        let frame = pb::ServerFrame {
            frame: Some(Frame::Event(pb::Event { event: Some(event) })),
            space: 0,
        };
        let now = self.clock();
        self.engine.receive(&frame.encode_to_vec(), now).unwrap();
    }

    pub fn say(&mut self, channel: u64, body: &str) {
        self.engine.send_text(channel, body, self.clock());
    }

    /// The text `body`, if it was shown here.
    pub fn heard(&self, body: &str) -> bool {
        let texts = |e: &Event| matches!(e, Event::Message(m) if m.text == body);
        self.events.iter().any(texts)
    }

    pub fn told(&self, notice: &Notice) -> bool {
        let told = |e: &Event| matches!(e, Event::Notice(n) if n == notice);
        self.events.iter().any(told)
    }

    pub fn head(&self) -> u64 {
        self.engine.community().map_or(0, |c| c.head_sequence)
    }

    /// The entries of others it gave back to the server.
    pub fn given_back(&self) -> usize {
        let back = |r: &&Request| matches!(r, Request::SubmitEntry(s) if s.relay.is_some());
        self.sent.iter().filter(back).count()
    }
}

/// Runs `apps` side by side until `done` says so; fails after 30 s.
pub async fn run<const N: usize>(
    what: &str,
    mut apps: [&mut App; N],
    done: impl Fn(&[&mut App; N]) -> bool,
) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !done(&apps) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "not in time: {what}"
        );
        for app in &mut apps {
            in_time(what, app.turn()).await;
        }
    }
}

/// Runs `apps` side by side for `wait`.
pub async fn run_for<const N: usize>(wait: Duration, mut apps: [&mut App; N]) {
    let until = tokio::time::Instant::now() + wait;
    while tokio::time::Instant::now() < until {
        for app in &mut apps {
            app.turn().await;
        }
    }
}

/// `from` says `body` in `channel`, and all of `to` show it.
pub async fn say<const N: usize>(from: &mut App, channel: u64, body: &str, to: [&mut App; N]) {
    from.say(channel, body);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    let mut to = to;
    while !(from.heard(body) && to.iter().all(|app| app.heard(body))) {
        assert!(tokio::time::Instant::now() < deadline, "not heard: {body}");
        for app in std::iter::once(&mut *from).chain(to.iter_mut().map(|app| &mut **app)) {
            in_time(body, app.turn()).await;
        }
    }
}

/// A server whose owner's device founded its community from the setup link,
/// with the invite code `welcome`, and its "#general" channel's id.
pub async fn set_up(configure: impl FnOnce(&mut Config)) -> (TestServer, Person, App, u64) {
    set_up_at(0, configure).await
}

/// As [`set_up`], where the owner's clock is that far ahead of the server's.
pub async fn set_up_at(
    ahead_ms: i64,
    configure: impl FnOnce(&mut Config),
) -> (TestServer, Person, App, u64) {
    let start = async { TestServer::start_configured(fresh_database().await, configure).await };
    let server = in_time("the server", start).await;
    let owner = Person::new();
    let intent = Intent::Found {
        claim_token: server.claim_token.clone().unwrap(),
        name: "Friends".into(),
        invite_code: b"welcome".to_vec(),
    };
    let mut app = App::open_at(&server, &owner, intent, ahead_ms).await;
    let ready = |e: &Event| matches!(e, Event::ChannelReady { .. });
    run("the community", [&mut app], |[a]| {
        a.events.iter().any(ready)
    })
    .await;
    let channels = app.engine.text_channels();
    let general = channels.iter().find(|(_, name)| name == "general");
    let general = general.expect("a first channel").0;
    (server, owner, app, general)
}
