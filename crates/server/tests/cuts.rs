//! Members of one community whose connections drop, whose apps close at any
//! moment and come back with what they saved, now and then an older state, and
//! whose server fails a request here and there: whatever they were at, in the
//! end everyone is in step, and each message is there once. They also come
//! back on a new device, and join and leave a call, in which each then hears all others.
//!
//! What happens follows from a seed: `MOOSE_CUTS=17` runs that one alone, and
//! `MOOSE_CUTS=100..200` those. Keys and the server's timing are chance, so a
//! seed that failed may take a few runs to fail again.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::time::Duration;

use common::*;
use moose_client::{Engine, Event, Intent, Keep, Keys, Signing, rich};
use moose_core::community::ChannelKind;
use moose_core::permissions::Permissions;
use moose_e2ee::encryption::HeldKey;

const CODE: &[u8] = b"welcome";
const NAMES: [&str; 5] = ["ann", "bob", "cat", "dan", "eve"];

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// The person agrees that what can only go with their name does.
fn agree_to_sign(engine: &mut Engine, now: u64) {
    for (channel, _) in engine.text_channels() {
        if engine.asks_to_sign(channel).is_some() {
            engine.send_signed(channel, now);
        }
    }
}

/// The same numbers for the same seed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn of<T: Clone>(&mut self, from: &[T]) -> Option<T> {
        let n = from.len() as u64;
        (n > 0).then(|| from[self.below(n) as usize].clone())
    }
}

/// What an app has on disk: a state, and the texts queued or done with since.
#[derive(Clone)]
struct Disk {
    state: Vec<u8>,
    texts: Vec<Vec<u8>>,
}

#[derive(Clone)]
struct Seen {
    channel: u64,
    text: String,
    reference: [u8; 16],
    mine: bool,
    plain: bool,
}

/// A call's frame key and its slot.
type Key = (u8, [u8; 16]);

struct App {
    name: &'static str,
    person: Person,
    /// On a new device of a member, until the app is in on it.
    returning: bool,
    /// The keys of the device before it, which every engine made until then
    /// is given.
    held: BTreeMap<u64, Vec<HeldKey>>,
    /// In the call's room, and LiveKit's keyring there: the key it sends by, and
    /// others' by slot.
    in_call: bool,
    sends_by: Option<Key>,
    opens: BTreeMap<PublicKey, BTreeMap<u8, [u8; 16]>>,
    engine: Engine,
    disk: Disk,
    /// States saved before that one, oldest first.
    older: Vec<Vec<u8>>,
    /// Something changed that nothing waits for.
    unsaved: bool,
    socket: Option<Socket>,
    /// Frames that came and the engine hasn't seen, and those it gave that
    /// aren't sent.
    came: VecDeque<Vec<u8>>,
    going: VecDeque<Vec<u8>>,
    sealed: VecDeque<(u64, Vec<u8>)>,
    /// Requests done, though the server is about to say it failed at them.
    spoiled: BTreeSet<u64>,
    /// Requests the server hasn't answered yet.
    asked: BTreeSet<u64>,
    signed_in: bool,
    /// Every message it was shown, by id.
    seen: BTreeMap<u64, Seen>,
    /// Its join was refused.
    refused: bool,
    /// The step it last came into the community.
    since: usize,
    out: bool,
}

struct Said {
    by: usize,
    channel: u64,
    step: usize,
    /// Why it wasn't sent.
    given_up: Option<String>,
    /// Its app went back to a state that may not know it.
    forgotten: bool,
}

struct World {
    server: TestServer,
    dice: Dice,
    apps: Vec<App>,
    step: usize,
    /// How far the apps' clocks went on by waits passed over.
    ahead: u64,
    /// The server's clock knows nothing of those waits, and refused a change
    /// for its date: it is given time.
    server_behind: bool,
    said: BTreeMap<String, Said>,
    /// Texts whose message somebody deleted.
    deleted: BTreeSet<String>,
    /// Requests fail one time in so many; 0 for never.
    fails: u64,
    requests: BTreeMap<&'static str, usize>,
    /// What happened, told where it goes wrong.
    story: String,
}

fn keys(person: &Person) -> Keys {
    Keys {
        secrets: person.secrets.clone(),
        device: same_key(&person.device),
        account: std::sync::Arc::new(person.state.clone()),
    }
}

fn joining() -> Intent {
    Intent::Join {
        invite_code: CODE.to_vec(),
    }
}

fn kind_of(request: &Request) -> &'static str {
    match request {
        Request::Auth(_) => "Auth",
        Request::GetHead(_) => "GetHead",
        Request::GetEntries(_) => "GetEntries",
        Request::SubmitEntry(_) => "SubmitEntry",
        Request::PublishKeyPackages(_) => "PublishKeyPackages",
        Request::ClaimKeyPackage(_) => "ClaimKeyPackage",
        Request::SubmitCommit(_) => "SubmitCommit",
        Request::GetCommits(_) => "GetCommits",
        Request::GetWelcome(_) => "GetWelcome",
        Request::ClaimCommit(_) => "ClaimCommit",
        Request::GetSegments(_) => "GetSegments",
        Request::GetGroups(_) => "GetGroups",
        Request::SendMessage(_) => "SendMessage",
        Request::GetHistory(_) => "GetHistory",
        Request::GetAttestations(_) => "GetAttestations",
        Request::Attest(_) => "Attest",
        Request::GetSendTokens(_) => "GetSendTokens",
        Request::AddAnew(_) => "AddAnew",
        Request::ClaimKeyPackages(_) => "ClaimKeyPackages",
        Request::ClaimKeyringRequest(_) => "ClaimKeyringRequest",
        _ => "other",
    }
}

fn failure(id: u64, code: ErrorCode) -> Vec<u8> {
    pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id: id,
            result: Some(Reply::Error(pb::Error {
                code: code as i32,
                message: "Something went wrong on the server. Try again.".into(),
                ..Default::default()
            })),
        })),
        ..Default::default()
    }
    .encode_to_vec()
}

impl App {
    fn new(name: &'static str, person: Person, intent: Intent) -> Self {
        let engine = Engine::new(keys(&person), DOMAIN, intent).unwrap();
        let state = engine.snapshot();
        App {
            name,
            person,
            returning: false,
            held: BTreeMap::new(),
            in_call: false,
            sends_by: None,
            opens: BTreeMap::new(),
            engine,
            disk: Disk {
                state,
                texts: vec![],
            },
            older: vec![],
            unsaved: false,
            socket: None,
            came: VecDeque::new(),
            going: VecDeque::new(),
            sealed: VecDeque::new(),
            spoiled: BTreeSet::new(),
            asked: BTreeSet::new(),
            signed_in: false,
            seen: BTreeMap::new(),
            refused: false,
            since: 0,
            out: false,
        }
    }

    /// An engine with nothing of the community yet.
    fn anew(&self) -> Engine {
        let intent = match self.returning {
            true => Intent::SignIn,
            false => joining(),
        };
        let mut engine = Engine::new(keys(&self.person), DOMAIN, intent).unwrap();
        engine.inherit_keys(self.held.clone());
        engine
    }

    /// Nothing of the connection or of what went on before stays.
    fn starts_over(&mut self) {
        self.spoiled.clear();
        self.asked.clear();
        self.socket = None;
        self.signed_in = false;
        self.unsaved = false;
        self.came.clear();
        self.going.clear();
        self.sealed.clear();
        (self.in_call, self.sends_by) = (false, None);
        self.opens.clear();
    }

    fn save(&mut self) {
        let state = self.engine.snapshot();
        let before = std::mem::replace(
            &mut self.disk,
            Disk {
                state,
                texts: vec![],
            },
        );
        self.older.push(before.state);
        if self.older.len() > 12 {
            self.older.remove(0);
        }
        // Those are in the snapshot.
        self.engine.take_queued();
        self.unsaved = false;
    }

    fn channels(&self, kinds: &[ChannelKind]) -> Vec<u64> {
        let Some(c) = self.engine.community() else {
            return vec![];
        };
        let me = self.engine.identity();
        let mut channels: Vec<u64> = c
            .channels
            .iter()
            .map(|(id, ch)| (*id, ch.kind))
            .filter(|(id, kind)| {
                let may = c.channel_permissions(&me, *id, now());
                kinds.contains(kind) && may.contains(Permissions::VIEW_CHANNEL)
            })
            .map(|(id, _)| id)
            .collect();
        channels.sort_unstable();
        channels
    }

    fn texts(&self) -> Vec<u64> {
        self.channels(&[ChannelKind::Text])
    }
}

impl World {
    async fn new(seed: u64) -> Self {
        let mut dice = Dice(seed);
        let shared = !dice.one_in(4);
        let mode = if shared {
            moose_core::encryption::GroupMode::Shared
        } else {
            moose_core::encryption::GroupMode::PerChannel
        };
        let server = TestServer::start_configured(fresh_database().await, |c| {
            c.group_mode = mode;
            // None answers: a call's keys need only that there is one.
            c.livekit = Some(moose_server::config::LiveKitConfig {
                public_url: "ws://127.0.0.1:9".into(),
                api_url: "http://127.0.0.1:9".into(),
                api_key: "moose".into(),
                api_secret: "a-test-secret-of-at-least-32-chars".into(),
            });
        })
        .await;
        let owner = App::new(
            NAMES[0],
            Person::new(),
            Intent::Found {
                claim_token: server.claim_token.clone().unwrap(),
                name: "Friends".into(),
                invite_code: CODE.to_vec(),
            },
        );
        let mut world = World {
            server,
            dice,
            apps: vec![owner],
            step: 0,
            ahead: 0,
            server_behind: false,
            said: BTreeMap::new(),
            deleted: BTreeSet::new(),
            fails: 0,
            requests: BTreeMap::new(),
            story: format!("seed {seed}, shared groups: {shared}\n"),
        };
        world.connect(0).await;
        world.settle("the community is founded").await;
        for name in &NAMES[1..] {
            world.apps.push(App::new(name, Person::new(), joining()));
            let app = world.apps.len() - 1;
            world.connect(app).await;
        }
        world.settle("everyone is in").await;
        world
    }

    fn clock(&self) -> u64 {
        now_ms() + self.ahead
    }

    fn tell(&mut self, app: usize, what: &str) {
        let (step, name) = (self.step, self.apps[app].name);
        writeln!(self.story, "{step:4} {name}: {what}").unwrap();
    }

    async fn connect(&mut self, app: usize) {
        account_for_engine(&self.server.pool, &self.apps[app].engine).await;
        let url = format!("ws://{}/v1/gateway", self.server.addr);
        let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        self.apps[app].socket = Some(socket);
    }

    fn drop_connection(&mut self, app: usize) {
        let now = self.clock();
        let a = &mut self.apps[app];
        a.spoiled.clear();
        a.asked.clear();
        a.socket = None;
        a.signed_in = false;
        a.came.clear();
        a.going.clear();
        a.sealed.clear();
        a.engine.tick(now);
        self.after(app);
        let a = &mut self.apps[app];
        a.engine.disconnected();
        a.going.clear();
        self.after(app);
        self.apps[app].going.clear();
        self.apps[app].sealed.clear();
    }

    /// The app closes with nothing more saved, and opens again.
    fn cut(&mut self, app: usize, back: bool) {
        let a = &mut self.apps[app];
        if back && !a.older.is_empty() {
            let at = a.older.len() - 1 - self.dice.below(a.older.len() as u64) as usize;
            let state = a.older[at].clone();
            a.older.truncate(at);
            a.disk = Disk {
                state,
                texts: vec![],
            };
            for said in self.said.values_mut().filter(|s| s.by == app) {
                said.forgotten = true;
            }
        }
        let mut engine = Engine::restore(&a.disk.state, DOMAIN).expect("what it saved loads");
        for text in &a.disk.texts {
            engine.queue_again(text).expect("what it saved loads");
        }
        if !engine.is_member() && !engine.is_removed() {
            // The app keeps what it was opened for until it is in, and starts
            // anew with it.
            engine = a.anew();
        }
        a.engine = engine;
        a.starts_over();
        self.after(app);
        self.tell_room();
    }

    /// Takes what the engine gives, as the app does: saved first what must be.
    fn after(&mut self, app: usize) {
        let a = &mut self.apps[app];
        let (frames, events) = a.engine.take();
        let keep = a.engine.take_keep();
        if keep >= Keep::State {
            a.save();
        } else {
            a.disk.texts.extend(a.engine.take_queued());
            a.unsaved |= keep > Keep::Nothing;
        }
        a.going.extend(frames);
        a.sealed.extend(a.engine.take_sealed());
        let me = a.engine.identity();
        let mut room = false;
        for event in events {
            match event {
                Event::SignedIn { member } => {
                    a.signed_in = true;
                    // Taken out meanwhile, which a new device has no log to
                    // tell from: the app says so, and they use an invite.
                    a.refused |= a.returning && !member;
                }
                Event::CallToken { .. } => (a.in_call, room) = (true, true),
                Event::CallLeft { message, .. } => {
                    let step = self.step;
                    writeln!(self.story, "{step:4} {}: LEFT THE CALL {message}", a.name).unwrap();
                    (a.in_call, a.sends_by, room) = (false, None, true);
                    a.opens.clear();
                }
                Event::CallKeys { puts, .. } => {
                    let mine = a.engine.device_key();
                    for put in puts {
                        if put.device == mine {
                            a.sends_by = Some((put.slot, put.key));
                        } else {
                            let slots = a.opens.entry(put.device).or_default();
                            slots.insert(put.slot, put.key);
                        }
                    }
                }
                Event::Message(m) => {
                    if let rich::Kind::Deletion { .. } = m.kind {
                        continue;
                    }
                    let seen = Seen {
                        channel: m.channel,
                        text: m.text.clone(),
                        reference: m.reference,
                        mine: m.sender == me,
                        plain: matches!(m.kind, rich::Kind::Text),
                    };
                    a.seen.insert(m.id, seen);
                }
                Event::Failed {
                    message, unsent, ..
                } => {
                    let body = unsent.map(|u| u.text.body);
                    let step = self.step;
                    writeln!(self.story, "{step:4} {}: FAILED {message} {body:?}", a.name).unwrap();
                    if let Some(said) = body.and_then(|b| self.said.get_mut(&b)) {
                        said.given_up = Some(message);
                    }
                }
                Event::EditRefused { edit, message } => {
                    let step = self.step;
                    writeln!(self.story, "{step:4} {}: EDIT REFUSED {message}", a.name).unwrap();
                    if let Some(said) = self.said.get_mut(&edit.edit.body) {
                        said.given_up = Some(message);
                    }
                }
                Event::AdmissionRefused { message } => {
                    self.server_behind = true;
                    let step = self.step;
                    writeln!(self.story, "{step:4} {}: NOT LET IN {message}", a.name).unwrap();
                    // The person tries again, with the clock set right.
                    self.ahead = 0;
                    a.refused = true;
                }
                Event::ChangeLost { message } | Event::DeletionRefused { message, .. } => {
                    let step = self.step;
                    writeln!(self.story, "{step:4} {}: REFUSED {message}", a.name).unwrap();
                }
                Event::Notice(notice) => {
                    let step = self.step;
                    writeln!(self.story, "{step:4} {}: NOTICE {notice:?}", a.name).unwrap();
                }
                _ => {}
            }
        }
        if room {
            self.tell_room();
        }
    }

    /// Sends up to `most` of what the app has to send.
    async fn send(&mut self, app: usize, most: usize) -> bool {
        let mut did = false;
        for _ in 0..most {
            let a = &mut self.apps[app];
            if a.socket.is_none() {
                return did;
            }
            let Some(frame) = a.going.pop_front() else {
                break;
            };
            did = true;
            let decoded = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            let request = decoded.request.as_ref().unwrap();
            *self.requests.entry(kind_of(request)).or_default() += 1;
            let auth = matches!(request, Request::Auth(_));
            if self.fails > 0 && !auth && self.dice.one_in(self.fails) {
                let code = self.dice.of(&[
                    ErrorCode::Internal,
                    ErrorCode::Internal,
                    ErrorCode::Unavailable,
                    ErrorCode::RateLimited,
                ]);
                let code = code.unwrap();
                self.tell(app, &format!("{} fails: {code:?}", kind_of(request)));
                if code == ErrorCode::Internal && self.dice.one_in(2) {
                    self.tell(app, "... having done it");
                    self.apps[app].spoiled.insert(decoded.request_id);
                } else {
                    let answer = failure(decoded.request_id, code);
                    self.apps[app].came.push_back(answer);
                    continue;
                }
            }
            self.apps[app].asked.insert(decoded.request_id);
            let socket = self.apps[app].socket.as_mut().unwrap();
            if socket.send(WsMessage::Binary(frame.into())).await.is_err() {
                self.tell(app, "the server hung up");
                self.drop_connection(app);
                return true;
            }
        }
        while let Some((id, frame)) = self.apps[app].sealed.pop_front() {
            did = true;
            *self.requests.entry("sealed").or_default() += 1;
            let now = self.clock();
            let lost = self.fails > 0 && self.dice.one_in(self.fails);
            let answer = reqwest::Client::new()
                .post(format!("http://{}/v1/sealed", self.server.addr))
                .body(frame)
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            if lost {
                self.tell(app, "the answer to a sealed post is lost");
                self.apps[app].engine.sealed_unposted(id, now);
                self.after(app);
            } else {
                let engine = &mut self.apps[app].engine;
                engine.receive_sealed(id, &answer, now).unwrap();
                self.after(app);
            }
        }
        did
    }

    fn give(&mut self, app: usize, frame: &[u8]) {
        let of = pb::ServerFrame::decode(frame)
            .ok()
            .and_then(|f| match f.frame {
                Some(Frame::Response(r)) => Some(r.request_id),
                _ => None,
            });
        if let Some(id) = &of {
            self.apps[app].asked.remove(id);
        }
        let failed = of.filter(|id| self.apps[app].spoiled.remove(id));
        let failed = failed.map(|id| failure(id, ErrorCode::Internal));
        let frame = failed.as_deref().unwrap_or(frame);
        let now = self.clock();
        if let Err(e) = self.apps[app].engine.receive(frame, now) {
            self.tell(app, &format!("BREAKS OFF {e}"));
            self.drop_connection(app);
            return;
        }
        self.after(app);
    }

    /// Reads what the server sent, without waiting for it.
    async fn read(&mut self, app: usize) -> bool {
        let mut closed = false;
        let mut did = false;
        let a = &mut self.apps[app];
        let Some(socket) = &mut a.socket else {
            return false;
        };
        loop {
            match tokio::time::timeout(Duration::from_micros(200), socket.next()).await {
                Err(_) => break,
                Ok(Some(Ok(WsMessage::Binary(bytes)))) => {
                    did = true;
                    a.came.push_back(bytes.to_vec());
                }
                Ok(Some(Ok(WsMessage::Close(_)) | Err(_)) | None) => {
                    closed = true;
                    break;
                }
                Ok(Some(Ok(_))) => {}
            }
        }
        if closed {
            while let Some(frame) = self.apps[app].came.pop_front() {
                self.give(app, &frame);
            }
            self.tell(app, "the server hung up");
            self.drop_connection(app);
        }
        did
    }

    /// The engine sees up to `most` of what came.
    fn hear(&mut self, app: usize, most: usize) -> bool {
        let mut did = false;
        for _ in 0..most {
            let Some(frame) = self.apps[app].came.pop_front() else {
                break;
            };
            did = true;
            self.give(app, &frame);
        }
        did
    }

    fn tick(&mut self, app: usize) {
        let now = self.clock();
        let engine = &mut self.apps[app].engine;
        engine.tick(now);
        agree_to_sign(engine, now);
        self.after(app);
    }

    /// Time passes without anything else happening.
    async fn pass(&mut self, ms: u64) {
        self.ahead += ms;
        // The server takes no change dated five minutes ahead.
        if self.ahead > 200_000 {
            self.ahead = 0;
            writeln!(self.story, "{:4} the clocks are set right", self.step).unwrap();
        }
        for at in ["commit_leases SET expires_at = expires_at"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {at} - {}",
                ms.div_ceil(1000)
            )))
            .execute(&self.server.pool)
            .await
            .unwrap();
        }
        sqlx::query(
            "UPDATE keyring_answers SET claimed_at = claimed_at - make_interval(secs => $1)",
        )
        .bind(ms as f64 / 1000.0)
        .execute(&self.server.pool)
        .await
        .unwrap();
        for app in 0..self.apps.len() {
            if self.apps[app].socket.is_some() {
                self.tick(app);
            }
        }
    }

    /// Runs everyone until all is as it should be, or says what isn't.
    async fn settle(&mut self, what: &str) {
        let mut passed = 0;
        let mut why = String::new();
        let mut idle = 0;
        let mut since = std::time::Instant::now();
        while passed < 20 * 60_000 {
            let mut did = false;
            for app in 0..self.apps.len() {
                if self.apps[app].socket.is_none() && !self.apps[app].out {
                    self.connect(app).await;
                    did = true;
                }
                did |= self.send(app, usize::MAX).await;
                did |= self.read(app).await;
                did |= self.hear(app, usize::MAX);
                self.come_back(app);
            }
            if std::mem::take(&mut self.server_behind) {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            if did {
                (idle, since) = (0, std::time::Instant::now());
                continue;
            }
            idle += 1;
            if idle < 6 {
                tokio::time::sleep(Duration::from_millis(2)).await;
                continue;
            }
            // A busy machine's server takes its time, and no wait is passed
            // over meanwhile.
            let asked = |a: &App| a.socket.is_some() && !a.asked.is_empty();
            if since.elapsed().as_secs() < 30 && self.apps.iter().any(asked) {
                tokio::time::sleep(Duration::from_millis(2)).await;
                continue;
            }
            idle = 0;
            match self.unsettled() {
                None => return,
                Some(w) => why = w,
            }
            let now = self.clock();
            let next = self.apps.iter().filter(|a| a.socket.is_some());
            let next = next.filter_map(|a| a.engine.next_wakeup()).min();
            let wait = next
                .map_or(60_000, |at| at.saturating_sub(now))
                .clamp(20, 60_000);
            passed += wait;
            self.pass(wait).await;
        }
        let mut state = String::new();
        for a in &self.apps {
            writeln!(
                state,
                "{} channels {:?} queued {:?}",
                a.name,
                a.texts(),
                a.engine
                    .queued()
                    .iter()
                    .map(|u| (u.channel, &u.text.body))
                    .collect::<Vec<_>>()
            )
            .unwrap();
            for channel in a.texts() {
                writeln!(
                    state,
                    "    {channel}: newest {}",
                    a.engine.has_newest(channel)
                )
                .unwrap();
            }
            writeln!(
                state,
                "{}: out {} member {} signed in {} head {:?} wakeup in {:?}",
                a.name,
                a.out,
                a.engine.is_member(),
                a.signed_in,
                a.engine.community().map(|c| c.head_sequence),
                a.engine
                    .next_wakeup()
                    .map(|at| at as i64 - self.clock() as i64)
            )
            .unwrap();
        }
        panic!(
            "not settled ({what}): {why}\n{state}\nrequests {:?}\n{}",
            self.requests, self.story
        );
    }

    /// What keeps the members from being in step, if anything does.
    fn unsettled(&self) -> Option<String> {
        let heads: BTreeSet<_> = self
            .apps
            .iter()
            .filter(|a| !a.out)
            .map(|a| a.engine.community().map(|c| c.head_sequence))
            .collect();
        if heads.len() > 1 {
            return Some(format!("heads differ: {heads:?}"));
        }
        for a in self.apps.iter().filter(|a| !a.out) {
            let name = a.name;
            if !a.signed_in || !a.engine.is_member() {
                return Some(format!("{name} isn't in"));
            }
            for channel in a.texts() {
                if !a.engine.has_newest(channel) {
                    return Some(format!("{name} has not read the newest of {channel}"));
                }
            }
            if let Some(waits) = a.engine.queued().first() {
                return Some(format!("{name} has a text waiting: {waits:?}"));
            }
            if a.engine.changes_waiting() > 0 {
                return Some(format!("{name} has a change waiting"));
            }
        }
        let there = || self.apps.iter().filter(|a| a.in_call);
        for from in there() {
            let Some((slot, key)) = from.sends_by else {
                return Some(format!("{} has no key of the call", from.name));
            };
            let who = from.engine.device_key();
            for to in there().filter(|to| to.engine.device_key() != who) {
                let held = to.opens.get(&who).and_then(|slots| slots.get(&slot));
                if held != Some(&key) {
                    return Some(format!("{} can't hear {} in the call", to.name, from.name));
                }
            }
        }
        // Each message is there once, for all who were there.
        for (text, said) in &self.said {
            if said.given_up.is_some() || self.deleted.contains(text) {
                continue;
            }
            let ids: BTreeSet<u64> = self
                .apps
                .iter()
                .flat_map(|a| &a.seen)
                .filter(|(_, m)| m.text == *text)
                .map(|(id, _)| *id)
                .collect();
            if ids.len() > 1 {
                panic!("{text} is there {} times\n{}", ids.len(), self.story);
            }
            if ids.is_empty() {
                if !said.forgotten
                    && !self.apps[said.by].out
                    && self.apps[said.by].since <= said.step
                {
                    return Some(format!("{text} was never sent"));
                }
                continue;
            }
            for a in self.apps.iter().filter(|a| !a.out && a.since < said.step) {
                if a.texts().contains(&said.channel) && !a.seen.values().any(|m| m.text == *text) {
                    return Some(format!("{} doesn't see {text}", a.name));
                }
            }
        }
        None
    }

    fn say(&mut self, app: usize, channel: u64) {
        let text = format!("{}-{}", self.apps[app].name, self.said.len());
        self.tell(app, &format!("says {text} in {channel}"));
        let said = Said {
            by: app,
            channel,
            step: self.step,
            given_up: None,
            forgotten: false,
        };
        self.said.insert(text.clone(), said);
        let now = self.clock();
        self.apps[app].engine.send_text(channel, &text, now);
        self.after(app);
    }

    fn change(&mut self, app: usize, what: &str, change: Change) {
        // The app makes none without a connection.
        if !self.apps[app].signed_in {
            return;
        }
        self.tell(app, what);
        let now = self.clock();
        self.apps[app].engine.change(change, now);
        self.after(app);
    }

    async fn act(&mut self, app: usize) {
        let now = self.clock();
        match self.dice.below(24) {
            0..=2 => return self.call(app),
            3 if app != 0 && self.apps[app].signed_in && self.apps[app].engine.is_member() => {
                return self.change_device(app).await;
            }
            _ => {}
        }
        let texts = self.apps[app].texts();
        let Some(channel) = self.dice.of(&texts) else {
            return;
        };
        let mine: Vec<(u64, Seen)> = self.apps[app]
            .seen
            .iter()
            .filter(|(_, m)| m.mine && m.plain && !self.deleted.contains(&m.text))
            .map(|(id, m)| (*id, m.clone()))
            .collect();
        match self.dice.below(20) {
            0..=8 => self.say(app, channel),
            9 | 10 => {
                let Some((id, m)) = self.dice.of(&mine) else {
                    return;
                };
                let text = format!("{}-{}", self.apps[app].name, self.said.len());
                self.tell(app, &format!("edits {} to {text}", m.text));
                self.said.insert(
                    text.clone(),
                    Said {
                        by: app,
                        channel: m.channel,
                        step: self.step,
                        given_up: None,
                        forgotten: false,
                    },
                );
                let edit = pb::Content {
                    kind: Some(pb::content::Kind::Edit(pb::Edit {
                        target: id,
                        target_ref: m.reference.to_vec(),
                        body: text,
                        ..Default::default()
                    })),
                };
                self.apps[app]
                    .engine
                    .send_content(m.channel, edit, None, now);
                self.after(app);
            }
            11 => {
                let all: Vec<_> = self.apps[app]
                    .seen
                    .iter()
                    .filter(|(_, m)| m.plain)
                    .map(|(id, m)| (*id, m.clone()))
                    .collect();
                let Some((id, m)) = self.dice.of(&all) else {
                    return;
                };
                self.tell(app, &format!("reacts to {}", m.text));
                let content = pb::Content {
                    kind: Some(pb::content::Kind::Reaction(pb::Reaction {
                        target: id,
                        target_ref: m.reference.to_vec(),
                        emoji: "👍".into(),
                        ..Default::default()
                    })),
                };
                self.apps[app]
                    .engine
                    .send_content(m.channel, content, None, now);
                self.after(app);
            }
            12 => {
                let Some((id, m)) = self.dice.of(&mine) else {
                    return;
                };
                self.tell(app, &format!("deletes {}", m.text));
                // Its edits go with it, whoever sees them.
                self.deleted.insert(m.text.clone());
                for (text, said) in &self.said {
                    if said.by == app {
                        self.deleted.insert(text.clone());
                    }
                }
                self.apps[app].engine.delete_message(
                    m.channel,
                    &[(id, m.reference)],
                    None,
                    Signing::Never,
                    now,
                );
                self.after(app);
            }
            13 | 14 => {
                let name = format!("room{}", self.step);
                self.change(
                    0,
                    "makes a channel",
                    Change::CreateChannel(pb::CreateChannel {
                        name,
                        ..Default::default()
                    }),
                );
            }
            15 if texts.len() > 2 => {
                self.change(
                    0,
                    &format!("deletes channel {channel}"),
                    Change::DeleteChannel(pb::DeleteChannel { channel }),
                );
            }
            16 | 17 => {
                // Hidden from someone, or shown to them again.
                let view = Permissions::VIEW_CHANNEL.0;
                let who = 1 + self.dice.below(4) as usize;
                let hide = self.dice.one_in(2);
                let member = self.apps[who].engine.identity().to_vec();
                if !self.apps[0].signed_in {
                    return;
                }
                self.change(
                    0,
                    &format!("hides {channel} from {}: {hide}", NAMES[who]),
                    Change::SetOverwrite(pb::SetOverwrite {
                        target: Some(pb::set_overwrite::Target::Channel(channel)),
                        subject: Some(pb::set_overwrite::Subject::Member(member)),
                        allow: 0,
                        deny: if hide { view } else { 0 },
                    }),
                );
                // What they see of it from here on is as they came in anew.
                self.apps[who].since = self.step;
            }
            _ if app != 0 && !self.apps[app].signed_in || !self.apps[0].signed_in => {}
            18 if app != 0 => {
                self.change(app, "leaves", Change::Leave(pb::Leave {}));
                self.apps[app].since = usize::MAX;
            }
            _ if app != 0 => {
                let member = self.apps[app].engine.identity().to_vec();
                self.change(
                    0,
                    &format!("removes {}", NAMES[app]),
                    Change::Kick(pb::Kick {
                        member,
                        ..Default::default()
                    }),
                );
                self.apps[app].since = usize::MAX;
            }
            _ => {}
        }
    }

    /// Those who are out come in again, as the app has them do: with a new
    /// engine.
    fn come_back(&mut self, app: usize) {
        let refused = std::mem::take(&mut self.apps[app].refused);
        if !self.apps[app].engine.is_removed() && !refused {
            return;
        }
        self.tell(app, "joins again");
        let a = &mut self.apps[app];
        a.returning = false;
        a.held.clear();
        a.engine = a.anew();
        self.comes_anew(app);
    }

    fn comes_anew(&mut self, app: usize) {
        let a = &mut self.apps[app];
        a.starts_over();
        a.save();
        a.older.clear();
        a.since = self.step;
        for said in self.said.values_mut().filter(|s| s.by == app) {
            said.forgotten = true;
        }
        self.tell_room();
    }

    /// The person comes back by the recovery key on a new device, which takes
    /// the one they had off.
    async fn change_device(&mut self, app: usize) {
        self.tell(app, "comes back on a new device");
        let a = &mut self.apps[app];
        // The server and the log may know of steps that this one doesn't.
        a.person.state = AccountState::clone(a.engine.account());
        a.person.come_back();
        let (_, ready) = Client::try_login(&self.server, &a.person).await;
        ready.unwrap();
        a.returning = true;
        a.held = a.engine.epoch_keys();
        a.engine = a.anew();
        self.comes_anew(app);
    }

    fn voice(&self, app: usize) -> Option<u64> {
        self.apps[app]
            .channels(&[ChannelKind::Voice])
            .first()
            .copied()
    }

    fn in_room(&self) -> Vec<PublicKey> {
        let there = self.apps.iter().filter(|a| a.in_call);
        there.map(|a| a.engine.device_key()).collect()
    }

    /// Those in the room hear from LiveKit who is there.
    fn tell_room(&mut self) {
        let (room, now) = (self.in_room(), self.clock());
        for app in 0..self.apps.len() {
            let voice = self.voice(app).filter(|_| self.apps[app].in_call);
            if let Some(voice) = voice {
                self.apps[app].engine.call_room(voice, &room, now);
                self.after(app);
            }
        }
    }

    fn call(&mut self, app: usize) {
        let now = self.clock();
        let Some(voice) = self.voice(app).filter(|_| self.apps[app].signed_in) else {
            return;
        };
        if self.apps[app].in_call {
            self.tell(app, "leaves the call");
            let a = &mut self.apps[app];
            (a.in_call, a.sends_by) = (false, None);
            a.opens.clear();
            a.engine.leave_call(voice, now);
        } else {
            self.tell(app, "joins the call");
            self.apps[app].engine.join_call(voice, now);
        }
        self.after(app);
        self.tell_room();
    }

    async fn run(&mut self, steps: usize) {
        self.fails = [0, 0, 60, 20][self.dice.below(4) as usize];
        let backs = self.dice.one_in(3);
        writeln!(self.story, "fails {} backs {backs}", self.fails).unwrap();
        for _ in 0..steps {
            self.step += 1;
            let app = self.dice.below(self.apps.len() as u64) as usize;
            match self.dice.below(100) {
                0..=39 => {
                    let some = 1 + self.dice.below(4) as usize;
                    self.send(app, some).await;
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    self.read(app).await;
                    let some = 1 + self.dice.below(6) as usize;
                    self.hear(app, some);
                }
                40..=54 => {
                    for app in 0..self.apps.len() {
                        self.send(app, usize::MAX).await;
                    }
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    for app in 0..self.apps.len() {
                        self.read(app).await;
                        self.hear(app, usize::MAX);
                    }
                }
                55..=66 => {
                    let ms = [30, 400, 3_000, 15_000][self.dice.below(4) as usize];
                    self.pass(ms).await;
                }
                67..=80 => self.act(app).await,
                81..=86 => {
                    if self.apps[app].unsaved {
                        self.apps[app].save();
                    }
                }
                87..=89 => {
                    self.tell(app, "connection drops");
                    self.drop_connection(app);
                }
                90..=93 => {
                    let back = backs && self.dice.one_in(6);
                    self.tell(
                        app,
                        if back {
                            "goes back to an older state"
                        } else {
                            "closes and opens"
                        },
                    );
                    self.cut(app, back);
                }
                _ => {
                    for app in 0..self.apps.len() {
                        self.come_back(app);
                        if self.apps[app].socket.is_none() && self.dice.one_in(2) {
                            self.connect(app).await;
                        }
                    }
                }
            }
        }
        self.fails = 0;
        self.step += 1;
        // Whoever was removed meanwhile learns it, and comes in again.
        for _ in 0..200 {
            for app in 0..self.apps.len() {
                if self.apps[app].socket.is_none() {
                    self.connect(app).await;
                }
                self.send(app, usize::MAX).await;
                self.read(app).await;
                self.hear(app, usize::MAX);
                self.come_back(app);
            }
        }
        self.settle("after it all").await;
        self.step += 1;
        for app in 0..self.apps.len() {
            for channel in self.apps[app].texts() {
                self.say(app, channel);
            }
        }
        self.step += 1;
        self.settle("the last words").await;
        // Many seeds would fill the test server.
        sqlx::query("DROP SCHEMA public CASCADE")
            .execute(&self.server.pool)
            .await
            .unwrap();
    }
}

/// Everything its groups were kept in is gone from what an app saved; the
/// rest of it loads, and the others let it in again.
#[tokio::test]
async fn an_app_whose_saved_groups_are_damaged_reads_and_writes_again() {
    for app in [0, 2] {
        let mut world = World::new(1).await;
        world.step += 1;
        for by in 0..world.apps.len() {
            for channel in world.apps[by].texts() {
                world.say(by, channel);
            }
        }
        world.settle("before the damage").await;
        world.apps[app].save();
        let state = &mut world.apps[app].disk.state;
        let mut saved = pb::ClientState::decode(state.as_slice()).unwrap();
        assert!(!saved.saved_groups.is_empty());
        saved.store.clear();
        *state = saved.encode_to_vec();
        world.step += 1;
        world.cut(app, false);
        world.connect(app).await;
        for by in 0..world.apps.len() {
            for channel in world.apps[by].texts() {
                world.say(by, channel);
            }
        }
        world.settle("after the damage").await;
    }
}

/// An app changes the group, the server takes that, and the disk loses the last
/// `saves` of what the app saved; `writes`: with texts it sent since. Everyone
/// reads those, its own app too, and what is written after.
async fn loses_its_last_saves(saves: usize, writes: bool) {
    let mut world = World::new(1).await;
    world.step += 1;
    for by in 0..world.apps.len() {
        for channel in world.apps[by].texts() {
            world.say(by, channel);
        }
    }
    world.settle("before the change").await;
    world.step += 1;
    // The others are away, so that it is this one that changes the groups.
    for app in 1..world.apps.len() {
        world.drop_connection(app);
        world.apps[app].out = true;
    }
    let commits = |world: &World| world.requests.get("SubmitCommit").copied().unwrap_or(0);
    let (before, channels) = (commits(&world), world.apps[0].texts());
    world.apps[0].save();
    let first = world.apps[0].disk.state.clone();
    let gone = world.apps.len() - 1;
    let member = world.apps[gone].engine.identity().to_vec();
    let kick = pb::Kick {
        member,
        ..Default::default()
    };
    world.change(0, "removes the last", Change::Kick(kick));
    world.apps[gone].since = usize::MAX;
    // The server may be slow to answer, with nothing else under way.
    let asked = std::time::Instant::now();
    loop {
        world.settle("the change").await;
        if commits(&world) > before {
            break;
        }
        assert!(asked.elapsed().as_secs() < 60, "it changed no group");
        tokio::time::sleep(Duration::from_millis(20)).await;
        world.pass(1_000).await;
    }
    let mut texts = BTreeSet::new();
    if writes {
        world.step += 1;
        world.apps[0].save();
        let known: BTreeSet<String> = world.said.keys().cloned().collect();
        for channel in channels {
            world.say(0, channel);
        }
        world.settle("its texts after the change").await;
        texts.extend(world.said.keys().filter(|t| !known.contains(*t)).cloned());
        assert!(!texts.is_empty());
    }
    let a = &mut world.apps[0];
    a.older.push(a.disk.state.clone());
    let at = a
        .older
        .iter()
        .rposition(|state| *state == first)
        .unwrap_or(0);
    let state = match saves {
        // All since the change.
        usize::MAX => first,
        _ => a.older[at.max(a.older.len().saturating_sub(1 + saves))].clone(),
    };
    a.disk = Disk {
        state,
        texts: vec![],
    };
    a.seen.retain(|_, m| !texts.contains(&m.text));
    world.step += 1;
    let taken = commits(&world);
    world.cut(0, false);
    for app in 1..world.apps.len() {
        world.apps[app].out = app == gone;
    }
    for round in 0..2 {
        world.settle("after the loss").await;
        world.step += 1;
        for by in 0..gone {
            for channel in world.apps[by].texts() {
                world.say(by, channel);
            }
        }
        world
            .settle(&format!("written after the loss, {round}"))
            .await;
    }
    if saves == usize::MAX {
        // It can't follow its own change, so it comes in anew.
        assert!(commits(&world) > taken, "it had forgotten nothing");
    }
    let own = |t: &&String| world.apps[0].seen.values().any(|m| m.text == **t);
    assert_eq!(texts.iter().filter(own).count(), texts.len());
}

/// The server took a change of the group, and the save after it is gone.
#[tokio::test]
async fn an_app_that_forgot_its_own_change_of_a_group_reads_and_writes_again() {
    for saves in [1, 2, 3, usize::MAX] {
        loses_its_last_saves(saves, false).await;
    }
}

/// It went on in the group as it changed it, before that was gone.
#[tokio::test]
async fn an_app_that_forgot_a_group_it_wrote_in_reads_and_writes_again() {
    for saves in [1, 2, 4, usize::MAX] {
        loses_its_last_saves(saves, true).await;
    }
}

/// What came before a commit that this app fetches later is opened after it,
/// and its author may be gone by then.
#[tokio::test]
async fn what_somebody_wrote_before_their_removal_is_read_after_it_too() {
    let mut world = World::new(1).await;
    world.step += 1;
    let gone = world.apps.len() - 1;
    let channel = world.apps[0].texts()[0];
    world.say(gone, channel);
    let is_text = |frame: &Vec<u8>| {
        let frame = pb::ServerFrame::decode(frame.as_slice()).unwrap().frame;
        matches!(frame, Some(Frame::Event(e)) if matches!(&e.event,
            Some(pb::event::Event::Message(m)) if !m.control))
    };
    let asked = std::time::Instant::now();
    let late = loop {
        world.send(gone, usize::MAX).await;
        world.read(gone).await;
        world.hear(gone, usize::MAX);
        world.read(0).await;
        if let Some(at) = world.apps[0].came.iter().position(is_text) {
            break world.apps[0].came.remove(at).unwrap();
        }
        assert!(asked.elapsed().as_secs() < 60, "it wasn't sent");
    };
    let kick = pb::Kick {
        member: world.apps[gone].engine.identity().to_vec(),
        ..Default::default()
    };
    world.change(0, "removes the author", Change::Kick(kick));
    world.apps[gone].out = true;
    // All but that one text, which `settle` would miss.
    let by = std::mem::replace(&mut world.apps[0].since, usize::MAX);
    world.settle("the removal").await;
    world.apps[0].since = by;
    assert!(world.unsettled().is_some(), "it has read it already");
    world.give(0, &late);
    world.settle("the text that came late").await;
}

/// A member whose clock is ahead made the log's last change, dated as late as
/// the server takes it.
#[tokio::test]
async fn who_joins_right_after_a_change_dated_ahead_gets_in_untold() {
    let mut world = World::new(1).await;
    world.ahead = 298_000;
    world.tick(0);
    let rename = Change::SetCommunity(pb::SetCommunity {
        name: Some("Good friends".into()),
        ..Default::default()
    });
    world.change(0, "renames it", rename);
    let head = |world: &World| world.apps[0].engine.community().unwrap().head_time;
    let asked = std::time::Instant::now();
    while head(&world) < now_ms() / 1000 + 291 {
        world.send(0, usize::MAX).await;
        world.read(0).await;
        world.hear(0, usize::MAX);
        assert!(asked.elapsed().as_secs() < 5, "it wasn't changed");
    }
    world.ahead = 0;
    world.apps.push(App::new("fay", Person::new(), joining()));
    let fay = world.apps.len() - 1;
    world.connect(fay).await;
    while !world.apps[fay].engine.is_member() {
        world.send(fay, usize::MAX).await;
        world.read(fay).await;
        world.hear(fay, usize::MAX);
        tokio::time::sleep(Duration::from_millis(20)).await;
        world.tick(fay);
        assert!(!world.apps[fay].refused, "{}", world.story);
        assert!(asked.elapsed().as_secs() < 60, "{}", world.story);
    }
}

fn seeds() -> Vec<u64> {
    let Ok(asked) = std::env::var("MOOSE_CUTS") else {
        return (1..=6).collect();
    };
    match asked.split_once("..") {
        Some((from, to)) => (from.parse().unwrap()..to.parse().unwrap()).collect(),
        None => vec![asked.parse().unwrap()],
    }
}

#[test]
fn whatever_is_cut_short_everyone_ends_in_step_with_each_message_once() {
    let seeds = std::sync::Mutex::new(VecDeque::from(seeds()));
    let failed = std::sync::Mutex::new(Vec::new());
    let next = || seeds.lock().unwrap().pop_front();
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| {
                while let Some(seed) = next() {
                    let run = std::panic::catch_unwind(|| {
                        tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .unwrap()
                            .block_on(async {
                                let mut world = World::new(seed).await;
                                world.run(300).await;
                            });
                    });
                    if run.is_err() {
                        failed.lock().unwrap().push(seed);
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "seeds {failed:?}");
}
