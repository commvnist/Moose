//! The client engine against a real server: setting up a community from
//! the setup link, joining it by invite, a person's second device, and
//! encrypted text in channels whose readers change.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

mod common;
#[path = "client/in_calls.rs"]
mod in_calls;

use std::collections::HashMap;
use std::time::Duration;

use common::*;
use futures_util::future::BoxFuture;
use moose_client::{
    Again, Awaits, Engine, Event, Intent, Keep, Keys, MAX_MEMBER_ENTRIES, Message as Text, Notice,
    Place, Restored, Signing, ThreadRef, Trust, rich,
};
use moose_core::permissions::Permissions;
use tokio::sync::mpsc;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// One device running the engine over its own connection.
struct Peer {
    /// In a box, as the futures of tests would fill the stack with it.
    engine: Box<Engine>,
    socket: Socket,
    /// Events not yet looked for, oldest first.
    events: Vec<Event>,
    /// Key package requests sent.
    claims: usize,
    /// The server as this device sees it, misbehaving on demand.
    double: Double,
    /// How far this device's clock runs ahead of the server's (ms).
    clock_ahead_ms: u64,
    /// Engines for conversations opened on the same connection.
    spaces: Vec<Engine>,
    /// The server's address, for sealed requests posted over HTTP.
    addr: SocketAddr,
    /// Their events not yet looked for, oldest first, by space.
    space_events: Vec<(u64, Event)>,
    /// What its engine asked to have saved, since a test last took it.
    asked: Keep,
    /// The state its app saved last, where a test keeps it, as an app closed
    /// at any moment has it: only what must be saved at once is.
    disk: Option<Vec<u8>>,
    /// Whether what it received last deleted or replaced secrets.
    deleted_keys: bool,
    /// The requests not answered yet, each with its space, of the connection
    /// from this address.
    unanswered: (Option<std::net::SocketAddr>, Asked),
    /// The keyrings of the calls it is in, by space.
    rings: std::collections::BTreeMap<u64, in_calls::Ring>,
}

/// Requests by space and number, each with when it was sent.
type Asked = HashMap<(u64, u64), std::time::Instant>;

/// How much longer than it was to a run may go on, for the answers.
const LATE: Duration = Duration::from_secs(20);

/// When a turn of a run ends that was to end at `deadline`.
fn turn_by(deadline: tokio::time::Instant) -> tokio::time::Instant {
    deadline.max(tokio::time::Instant::now() + Duration::from_millis(100))
}

/// What `engine` keeps for encryption that the server's answer `bytes` may
/// delete, if it may: the entries of its store.
fn secrets_before(engine: &Engine, bytes: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
    let frame = pb::ServerFrame::decode(bytes).ok()?;
    let Some(pb::server_frame::Frame::Response(r)) = frame.frame else {
        return None;
    };
    let welcome = match r.result? {
        Reply::Welcome(_) => true,
        Reply::CommitAccepted(_) | Reply::Commits(_) | Reply::Ready(_) => false,
        _ => return None,
    };
    let mut store = store_of(engine);
    // Unused key packages go for other reasons too, and may wait.
    store.retain(|(key, _)| welcome || !key.starts_with(b"KeyPackage"));
    Some(store)
}

fn store_of(engine: &Engine) -> Vec<(Vec<u8>, Vec<u8>)> {
    let state = pb::ClientState::decode(engine.snapshot().as_slice()).unwrap();
    state.store.into_iter().map(|e| (e.key, e.value)).collect()
}

/// Whether `engine` lacks any of `before`, or holds another value for it.
fn lacks(engine: &Engine, before: Option<Vec<(Vec<u8>, Vec<u8>)>>) -> bool {
    let Some(before) = before else {
        return false;
    };
    let now: std::collections::HashMap<_, _> = store_of(engine).into_iter().collect();
    before
        .iter()
        .any(|(key, value)| now.get(key) != Some(value))
}

/// A server that hides log entries from one device: it stands between
/// that device's engine and the real server.
#[derive(Default)]
struct Double {
    /// This device's clock stands still at this time (Unix ms), so that
    /// nothing it does for the time alone happens.
    clock_stands_at: Option<u64>,
    /// How long the server took over each request.
    answered: Vec<Duration>,
    /// How often the server refused a text or a change of this device because
    /// the group or the log had moved on.
    overtaken: usize,
    /// Asks to be added anew, which are answered as a server that doesn't
    /// know them does while `knows_no_anew`.
    anew_asked: usize,
    knows_no_anew: bool,
    /// Entries from this sequence on are kept from the device: never
    /// announced, never supplied, and the head it reports stops before.
    hide_from: Option<u64>,
    /// Entries the device gives back are refused rather than passed on,
    /// with this code (NOT_PERMITTED when none is set).
    refuse_relays: bool,
    relay_code: Option<ErrorCode>,
    /// Only this many relays are refused, when set; later ones pass.
    refuse_first: Option<usize>,
    /// Hiding stops once the device gives an entry back.
    reveal_on_relay: bool,
    /// Hiding stops once the device has submitted this many entries, at
    /// that submit, however fast it retries.
    reveal_after_submits: Option<usize>,
    /// Live messages arrive with their server time lowered by this much
    /// (seconds).
    backdate_s: u64,
    /// Requests for the stored attestations are never answered.
    ignore_attestations: bool,
    /// Those and the device's own attestations are held back until
    /// [`Peer::release_held`].
    hold_attestations: bool,
    /// Attestations the device makes are answered as kept without reaching
    /// the server, as by one whose clock moved on with the device's.
    keep_attestations: bool,
    /// This many requests for the stored attestations fail as the server
    /// failing.
    fail_attestations: usize,
    /// Requests for entries fail as the server failing.
    fail_entries: bool,
    /// Control messages the device sent.
    sent_control: usize,
    /// Control messages (keyring and entries traffic) never reach it.
    drop_control: bool,
    /// Those it sends are lost, though it hears they were stored.
    lose_control: bool,
    /// Entries the device gave back, with a vouch.
    relays: usize,
    /// This many log heads the device asks for are reported one entry
    /// short, so the server finds the entry signed on it out of place, as
    /// when another entry lands first.
    short_heads: std::cell::Cell<usize>,
    /// Log heads name this root instead of the server's own.
    head_root: Option<Vec<u8>>,
    /// Sign-in answers say the device is a member, whatever the log says.
    claim_member: bool,
    /// Requests for entries the device made.
    entries_asked: usize,
    /// Requests for the channels' groups as the server names them.
    groups_asked: usize,
    /// This many submits that make the device a reader (a join) are
    /// answered STALE_HEAD without reaching the server.
    stale_joins: usize,
    /// What the device tells others in a call about its keys is answered INTERNAL
    /// without reaching the server, as by one that keeps it back.
    withhold_call_keys: bool,
    /// How often it told them something, and in how many bytes.
    call_keys: (usize, usize),
    /// Entries the device submitted.
    submits: usize,
    /// Requests for this channel's commits never reach the server, so the
    /// device never joins its group.
    ignore_commits_of: Option<u64>,
    /// Welcomes to channel groups the device asked the server for.
    welcomes: usize,
    /// Commits to channel groups the device sent to the server.
    commits: usize,
    /// Requests for channel groups' commits are refused NOT_PERMITTED
    /// without reaching the server.
    refuse_commits: bool,
    /// Claims on a change the device asked for.
    leases_asked: usize,
    /// Messages are refused STALE_EPOCH without reaching the server, as by
    /// one that lost the group's last commits.
    refuse_sends: bool,
    /// Messages so refused.
    sends_refused: usize,
    /// Claims are answered ALREADY_DONE, as when another device holds
    /// the change, without reaching the server.
    refuse_leases: bool,
    /// Token fetches are refused MALFORMED without reaching the server,
    /// as a server from before sealed sending refuses them.
    refuse_tokens: bool,
    /// Token fetches the device made.
    token_fetches: usize,
    /// Sealed requests the device posted, and the tries of them that
    /// fail to post (no answer) before any reaches the server.
    sealed_posts: usize,
    unposted: usize,
    /// Sealed requests are answered not found without reaching the
    /// server, as by a server rolled back to before sealed sending.
    sealed_not_found: bool,
    /// Requests for entries are held back rather than sent, until the
    /// test sends them, as a slow server's answers would come late.
    hold_entries: bool,
    /// Commits to channel groups are held back rather than sent, until
    /// the test sends them.
    hold_commits: bool,
    /// The server says nothing of the key packages it holds, as one before
    /// that field.
    hide_packages: bool,
    /// Key package claims are held back rather than sent, until the test
    /// sends them.
    hold_claims: bool,
    /// Questions where the segments of channels start are held back rather
    /// than sent, until the test sends them.
    hold_segments: bool,
    /// Questions for the commits of this channel's group are held back too.
    hold_commits_of: Option<u64>,
    /// How many pages of messages were asked for.
    history_asked: usize,
    /// So many of those about segments fail without reaching the server.
    refuse_segments: usize,
    /// The requests held back.
    held: Vec<Vec<u8>>,
    /// Notices that a group is behind the log, or that a device can be
    /// added to one, never reach it.
    drop_group_behind: bool,
    /// New log entries are never announced.
    drop_entry_events: bool,
    /// The texts and log entries the home relays from the hub arrive
    /// altered, as a home that tampers with them would pass them on.
    alter_relayed: bool,
    /// Live messages in the first channel arrive labelled as the second's.
    relabel: Option<(u64, u64)>,
    /// Texts as the server sent them, live or in a page of history: one
    /// sent while a page is asked for comes by either first.
    captured: std::cell::RefCell<Vec<pb::StoredMessage>>,
    /// Stored messages added to every page of history.
    page_extra: Vec<pb::StoredMessage>,
    /// Stored messages left out of every page of history, as messages
    /// older than the pages read.
    page_omits: Vec<u64>,
    /// Texts the device sends are kept here rather than sent.
    swallow_sends: bool,
    /// Changes to the community the device makes are kept here rather than
    /// sent.
    swallow_entries: bool,
    swallowed_entries: Vec<Signed>,
    /// This many claims of keyring requests are answered as claimed by
    /// another device, without reaching the server.
    refuse_keyring_claims: usize,
    swallowed: Vec<pb::SendMessage>,
    /// Sends and history requests lose their thread, pin-list and id
    /// fields on the way, as a server from before them ignores them.
    no_thread_index: bool,
}

impl Double {
    /// The frame the device gets instead of `bytes`, if any.
    fn incoming(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let mut frame = pb::ServerFrame::decode(bytes).unwrap();
        if let Some(Frame::FromHub(inner)) = &mut frame.frame
            && self.alter_relayed
        {
            *inner = altered(inner);
        }
        let hidden = |e: &Signed| {
            let (entry, _) = moose_core::community::open_entry(e).unwrap();
            self.hide_from.is_some_and(|from| entry.sequence >= from)
        };
        if let Some(Frame::Response(pb::Response {
            result: Some(Reply::Messages(page)),
            ..
        })) = &frame.frame
        {
            let texts = page.messages.iter().filter(|m| !m.control).cloned();
            self.captured.borrow_mut().extend(texts);
        }
        match &mut frame.frame {
            Some(Frame::Event(pb::Event { event: Some(e) })) => match e {
                pb::event::Event::EntryAppended(entry) if hidden(entry) => return None,
                pb::event::Event::EntryAppended(_) if self.drop_entry_events => return None,
                pb::event::Event::GroupBehind(_) if self.drop_group_behind => return None,
                pb::event::Event::Message(m) if self.drop_control && m.control => return None,
                pb::event::Event::Message(m) => {
                    if !m.control {
                        self.captured.borrow_mut().push(m.clone());
                    }
                    m.server_time -= self.backdate_s;
                    if let Some((from, to)) = self.relabel
                        && m.channel == from
                    {
                        m.channel = to;
                    }
                }
                _ => {}
            },
            Some(Frame::Response(pb::Response {
                result: Some(reply),
                ..
            })) => match reply {
                Reply::Entries(e) => {
                    e.entries.retain(|x| !hidden(x));
                    if let (Some(from), Some(head)) = (self.hide_from, &mut e.head) {
                        head.sequence = head.sequence.min(from - 1);
                    }
                }
                Reply::Ready(r) if self.hide_packages => {
                    (r.last_resort_held, r.key_packages_held) = (vec![], 0);
                }
                Reply::Ready(r) if self.claim_member => r.member = true,
                Reply::Head(h) if self.head_root.is_some() => {
                    h.root_hash = self.head_root.clone().unwrap();
                }
                Reply::Head(h) if self.short_heads.get() > 0 => {
                    self.short_heads.set(self.short_heads.get() - 1);
                    h.sequence -= 1;
                }
                Reply::Messages(page) if self.drop_control => {
                    page.messages.retain(|m| !m.control);
                }
                Reply::Messages(page)
                    if !self.page_extra.is_empty() || !self.page_omits.is_empty() =>
                {
                    page.messages.retain(|m| !self.page_omits.contains(&m.id));
                    page.messages.extend(self.page_extra.iter().cloned());
                }
                _ => {}
            },
            _ => {}
        }
        Some(frame.encode_to_vec())
    }
}

/// A frame from the hub with each text's envelope and each log entry's
/// signature changed in their last byte.
fn altered(bytes: &[u8]) -> Vec<u8> {
    let flip = |bytes: &mut Vec<u8>| {
        if let Some(last) = bytes.last_mut() {
            *last ^= 1;
        }
    };
    let mut frame = pb::ServerFrame::decode(bytes).unwrap();
    match &mut frame.frame {
        Some(Frame::Event(pb::Event { event: Some(e) })) => match e {
            pb::event::Event::EntryAppended(entry) => flip(&mut entry.signature),
            pb::event::Event::Message(m) if !m.control => flip(&mut m.envelope),
            _ => {}
        },
        Some(Frame::Response(pb::Response {
            result: Some(reply),
            ..
        })) => match reply {
            Reply::Entries(e) => e.entries.iter_mut().for_each(|x| flip(&mut x.signature)),
            Reply::Messages(page) => page
                .messages
                .iter_mut()
                .filter(|m| !m.control)
                .for_each(|m| flip(&mut m.envelope)),
            _ => {}
        },
        _ => {}
    }
    frame.encode_to_vec()
}

fn keys_for(person: &Person, device: &SigningKey, document: Signed) -> Keys {
    Keys {
        identity: SigningKey::from_seed(&person.identity.to_seed()),
        device: SigningKey::from_seed(&device.to_seed()),
        document,
        certificate: issue_device_certificate(&person.identity, device.public(), "Laptop", 1),
    }
}

/// A document listing `devices`, each certified as `document_with` does.
fn document_listing(person: &Person, devices: &[&SigningKey], version: u64) -> Signed {
    sign_document(
        &person.identity,
        &DocumentContent {
            recovery: person.recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: devices
                .iter()
                .map(|d| issue_device_certificate(&person.identity, d.public(), "Laptop", 1))
                .collect(),
            revoked: vec![],
            version,
        },
    )
}

/// Takes what `engine` asks to have saved, as the app does before it sends
/// `frames`: a device that forgot a log entry, a commit or key packages it
/// sent could never read the channel again, so those wait for all of it.
fn saved_first(engine: &mut Engine, frames: &[Vec<u8>]) -> Keep {
    let keep = engine.take_keep();
    for frame in frames {
        let request = pb::ClientFrame::decode(frame.as_slice()).unwrap().request;
        if let Some(
            Request::SubmitCommit(_) | Request::SubmitEntry(_) | Request::PublishKeyPackages(_),
        ) = request
        {
            assert_eq!(keep, Keep::State, "sent before the whole state was saved");
        }
    }
    keep
}

impl Peer {
    async fn connect(server: &TestServer, keys: Keys, intent: Intent) -> Self {
        Self::connect_with(server, keys, intent, Double::default()).await
    }

    /// Connects with the double already set, so it acts from the first
    /// frame.
    async fn connect_with(server: &TestServer, keys: Keys, intent: Intent, double: Double) -> Self {
        let engine = Engine::new(keys, DOMAIN, intent).unwrap();
        Self::connect_engine(server, engine, double).await
    }

    /// Connects `engine`, made and prepared by the test. In a box, as every
    /// call would else take the whole engine and connection several times over
    /// of its test's stack, which is 2 MB.
    fn connect_engine(
        server: &TestServer,
        engine: impl Into<Box<Engine>>,
        double: Double,
    ) -> BoxFuture<'_, Self> {
        Box::pin(Self::connect_ahead(server, engine.into(), double, 0))
    }

    /// The same on a device whose clock runs ahead of the server's.
    async fn connect_ahead(
        server: &TestServer,
        engine: Box<Engine>,
        double: Double,
        clock_ahead_ms: u64,
    ) -> Self {
        let (socket, _) =
            tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
                .await
                .unwrap();
        let mut peer = Peer {
            engine,
            socket,
            events: Vec::new(),
            claims: 0,
            double,
            clock_ahead_ms,
            spaces: Vec::new(),
            space_events: Vec::new(),
            asked: Keep::Nothing,
            disk: None,
            deleted_keys: false,
            unanswered: Default::default(),
            rings: Default::default(),
            addr: server.addr,
        };
        peer.until(|e| matches!(e, Event::SignedIn { .. })).await;
        peer
    }

    async fn of(server: &TestServer, person: &Person, intent: Intent) -> Self {
        let keys = keys_for(person, &person.device, person.document(1, vec![]));
        Self::connect(server, keys, intent).await
    }

    /// Sends what the engine queued, and what it queues on hearing from
    /// the double.
    async fn flush(&mut self) {
        loop {
            let (mut frames, events) = self.engine.take();
            let deleted = std::mem::take(&mut self.deleted_keys);
            let keep = saved_first(&mut self.engine, &frames);
            assert!(
                !deleted || keep >= Keep::Now,
                "deleted keys stay on disk: {keep:?}"
            );
            self.asked = self.asked.max(keep);
            if self.disk.is_some() && keep >= Keep::Now {
                self.disk = Some(self.engine.snapshot());
            }
            in_calls::Ring::fill(&mut self.rings, &self.engine, &events);
            self.events.extend(events);
            for engine in &mut self.spaces {
                let (more, events) = engine.take();
                in_calls::Ring::fill(&mut self.rings, engine, &events);
                saved_first(engine, &more);
                frames.extend(more);
                let space = engine.space();
                self.space_events
                    .extend(events.into_iter().map(|e| (space, e)));
            }
            let sealed = self.engine.take_sealed();
            if frames.is_empty() && sealed.is_empty() {
                return;
            }
            self.send_frames(frames).await;
            self.post_sealed(sealed).await;
        }
    }

    /// Posts sealed requests to the server's `/v1/sealed`, with no session,
    /// and gives the engine each answer.
    async fn post_sealed(&mut self, sealed: Vec<(u64, Vec<u8>)>) {
        for (id, frame) in sealed {
            if self.double.unposted > 0 {
                self.double.unposted -= 1;
                self.engine.sealed_unposted(id, self.clock());
                continue;
            }
            self.double.sealed_posts += 1;
            if self.double.sealed_not_found {
                self.engine.sealed_not_served(id, self.clock());
                continue;
            }
            let answer = reqwest::Client::new()
                .post(format!("http://{}/v1/sealed", self.addr))
                .body(frame)
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            let now = self.clock();
            self.engine.receive(&answer, now).unwrap();
        }
    }

    async fn send_frames(&mut self, frames: Vec<Vec<u8>>) {
        for mut frame in frames {
            let mut decoded = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            if self.double.no_thread_index {
                match &mut decoded.request {
                    Some(Request::SendMessage(m)) => (m.thread, m.pins) = (0, false),
                    Some(Request::GetHistory(h)) => {
                        (h.thread, h.pins, h.ids) = (0, false, vec![]);
                    }
                    _ => {}
                }
                frame = decoded.encode_to_vec();
            }
            let refuse = |code: ErrorCode| pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: decoded.request_id,
                    result: Some(Reply::Error(pb::Error {
                        code: code.into(),
                        message: "refused".into(),
                        reference: String::new(),
                        ..Default::default()
                    })),
                })),
                space: decoded.space,
            };
            if matches!(decoded.request, Some(Request::SubmitEntry(_))) {
                self.double.submits += 1;
                if self.double.reveal_after_submits == Some(self.double.submits) {
                    self.double.hide_from = None;
                }
            }
            match &decoded.request {
                Some(Request::ClaimKeyPackage(_)) if self.double.hold_claims => {
                    self.claims += 1;
                    self.double.held.push(frame);
                    continue;
                }
                Some(Request::ClaimKeyPackage(_)) => self.claims += 1,
                Some(Request::AddAnew(_)) => {
                    self.double.anew_asked += 1;
                    if self.double.knows_no_anew {
                        // As it reads it.
                        decoded.request = None;
                        frame = decoded.encode_to_vec();
                    }
                }
                Some(Request::ClaimKeyringRequest(_)) if self.double.refuse_keyring_claims > 0 => {
                    self.double.refuse_keyring_claims -= 1;
                    self.engine
                        .receive(
                            &refuse(ErrorCode::AlreadyDone).encode_to_vec(),
                            self.clock(),
                        )
                        .unwrap();
                    continue;
                }
                Some(Request::ClaimCommit(_)) => {
                    self.double.leases_asked += 1;
                    if self.double.refuse_leases {
                        self.engine
                            .receive(
                                &refuse(ErrorCode::AlreadyDone).encode_to_vec(),
                                self.clock(),
                            )
                            .unwrap();
                        continue;
                    }
                }
                Some(Request::GetCommits(_)) if self.double.refuse_commits => {
                    self.engine
                        .receive(
                            &refuse(ErrorCode::NotPermitted).encode_to_vec(),
                            self.clock(),
                        )
                        .unwrap();
                    continue;
                }
                Some(Request::GetCommits(g))
                    if self.double.ignore_commits_of == Some(g.channel) =>
                {
                    continue;
                }
                Some(Request::GetCommits(g)) if self.double.hold_commits_of == Some(g.channel) => {
                    self.double.held.push(frame);
                    continue;
                }
                Some(Request::GetHistory(_)) => self.double.history_asked += 1,
                Some(Request::GetGroups(_)) => self.double.groups_asked += 1,
                Some(Request::GetSegments(_)) if self.double.hold_segments => {
                    self.double.held.push(frame);
                    continue;
                }
                Some(Request::GetSegments(_)) if self.double.refuse_segments > 0 => {
                    self.double.refuse_segments -= 1;
                    self.engine
                        .receive(&refuse(ErrorCode::Internal).encode_to_vec(), self.clock())
                        .unwrap();
                    continue;
                }
                Some(Request::GetEntries(_)) if self.double.hold_entries => {
                    self.double.entries_asked += 1;
                    self.double.held.push(frame);
                    continue;
                }
                Some(Request::GetEntries(_)) if !self.double.fail_entries => {
                    self.double.entries_asked += 1;
                }
                Some(Request::SendMessage(_)) if self.double.refuse_sends => {
                    self.double.sends_refused += 1;
                    self.engine
                        .receive(&refuse(ErrorCode::StaleEpoch).encode_to_vec(), self.clock())
                        .unwrap();
                    continue;
                }
                Some(Request::SendMessage(m)) if m.control && self.double.lose_control => {
                    let accepted = pb::MessageAccepted {
                        id: 1,
                        ..Default::default()
                    };
                    let frame = pb::ServerFrame {
                        frame: Some(Frame::Response(pb::Response {
                            request_id: decoded.request_id,
                            result: Some(Reply::MessageAccepted(accepted)),
                        })),
                        space: decoded.space,
                    };
                    self.engine
                        .receive(&frame.encode_to_vec(), self.clock())
                        .unwrap();
                    continue;
                }
                Some(Request::SendMessage(m)) if m.control => self.double.sent_control += 1,
                Some(Request::SubmitEntry(s)) if self.double.swallow_entries => {
                    self.double.swallowed_entries.extend(s.entry.clone());
                    continue;
                }
                Some(Request::SendMessage(m)) if self.double.swallow_sends => {
                    self.double.swallowed.push(m.clone());
                    continue;
                }
                Some(Request::GetSendTokens(_)) => {
                    self.double.token_fetches += 1;
                    if self.double.refuse_tokens {
                        self.engine
                            .receive(&refuse(ErrorCode::Malformed).encode_to_vec(), self.clock())
                            .unwrap();
                        continue;
                    }
                }
                Some(Request::GetAttestations(_)) if self.double.ignore_attestations => continue,
                Some(Request::GetAttestations(_)) if self.double.fail_attestations > 0 => {
                    self.double.fail_attestations -= 1;
                    self.engine
                        .receive(&refuse(ErrorCode::Internal).encode_to_vec(), self.clock())
                        .unwrap();
                    continue;
                }
                Some(Request::GetAttestations(_) | Request::Attest(_))
                    if self.double.hold_attestations =>
                {
                    self.double.held.push(frame);
                    continue;
                }
                Some(Request::Attest(_)) if self.double.keep_attestations => {
                    let kept = pb::ServerFrame {
                        frame: Some(Frame::Response(pb::Response {
                            request_id: decoded.request_id,
                            result: Some(Reply::Ok(pb::Empty {})),
                        })),
                        space: decoded.space,
                    };
                    self.engine
                        .receive(&kept.encode_to_vec(), self.clock())
                        .unwrap();
                    continue;
                }
                Some(Request::GetEntries(_)) if self.double.fail_entries => {
                    self.engine
                        .receive(&refuse(ErrorCode::Internal).encode_to_vec(), self.clock())
                        .unwrap();
                    continue;
                }
                Some(Request::SubmitEntry(s))
                    if s.key_packages.is_some() && self.double.stale_joins > 0 =>
                {
                    self.double.stale_joins -= 1;
                    self.engine
                        .receive(&refuse(ErrorCode::StaleHead).encode_to_vec(), self.clock())
                        .unwrap();
                    continue;
                }
                Some(Request::SendCallKeys(_)) if self.double.withhold_call_keys => {
                    self.engine
                        .receive(&refuse(ErrorCode::Internal).encode_to_vec(), self.clock())
                        .unwrap();
                    continue;
                }
                Some(Request::SendCallKeys(_)) => {
                    self.double.call_keys.0 += 1;
                    self.double.call_keys.1 += frame.len();
                }
                Some(Request::SubmitCommit(_)) if self.double.hold_commits => {
                    self.double.commits += 1;
                    self.double.held.push(frame);
                    continue;
                }
                Some(Request::SubmitCommit(_)) => self.double.commits += 1,
                Some(Request::GetWelcome(_)) => self.double.welcomes += 1,
                Some(Request::SubmitEntry(s)) if s.relay.is_some() => {
                    self.double.relays += 1;
                    if self.double.reveal_on_relay {
                        self.double.hide_from = None;
                    }
                    if self.double.refuse_relays
                        && self
                            .double
                            .refuse_first
                            .is_none_or(|n| self.double.relays <= n)
                    {
                        let code = self.double.relay_code.unwrap_or(ErrorCode::NotPermitted);
                        let now = self.clock();
                        let engine = match decoded.space {
                            0 => &mut *self.engine,
                            space => self.in_space(space),
                        };
                        engine.receive(&refuse(code).encode_to_vec(), now).unwrap();
                        continue;
                    }
                }
                _ => {}
            }
            // One that only ends a relay has no answer.
            let ends = |t: &pb::ToHub| t.request.is_none() && t.part.is_empty();
            if !matches!(&decoded.request, Some(Request::ToHub(t)) if ends(t)) {
                self.unanswered().insert(
                    (decoded.space, decoded.request_id),
                    std::time::Instant::now(),
                );
            }
            let sent = self.socket.send(WsMessage::Binary(frame.into())).await;
            use std::io::ErrorKind::{BrokenPipe, ConnectionReset};
            match sent {
                // The server closed the connection, as the next read tells.
                Err(tokio_tungstenite::tungstenite::Error::Io(e))
                    if matches!(e.kind(), BrokenPipe | ConnectionReset) =>
                {
                    return;
                }
                sent => sent.unwrap(),
            }
        }
    }

    /// Runs the connection until an event `pick` accepts, and returns it;
    /// fails after a minute.
    async fn until(&mut self, pick: impl Fn(&Event) -> bool) -> Event {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            self.flush().await;
            if let Some(i) = self.events.iter().position(&pick) {
                return self.events.remove(i);
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no matching event within a minute; seen {:?}",
                self.events
            );
            self.step(deadline).await;
        }
    }

    /// Runs the connection until the engine has replayed the log up to
    /// `sequence`; fails after a minute.
    async fn at_head(&mut self, sequence: u64) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            self.flush().await;
            if self
                .engine
                .community()
                .is_some_and(|c| c.head_sequence >= sequence)
            {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the log not replayed to {sequence} within a minute"
            );
            self.step(deadline).await;
        }
    }

    /// Sends the requests the double held back, and holds no more.
    async fn release_held(&mut self) {
        self.double.hold_entries = false;
        self.double.hold_attestations = false;
        self.double.hold_commits = false;
        self.double.hold_claims = false;
        self.double.hold_segments = false;
        self.double.hold_commits_of = None;
        for frame in std::mem::take(&mut self.double.held) {
            self.socket
                .send(WsMessage::Binary(frame.into()))
                .await
                .unwrap();
        }
    }

    /// Runs the connection until the double holds a request back; fails
    /// after 20 s.
    async fn until_held(&mut self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            self.flush().await;
            if !self.double.held.is_empty() {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "nothing held back within 20 s"
            );
            self.step(deadline).await;
        }
    }

    fn unanswered(&mut self) -> &mut Asked {
        let from = match self.socket.get_ref() {
            tokio_tungstenite::MaybeTlsStream::Plain(stream) => stream.local_addr().ok(),
            _ => None,
        };
        if self.unanswered.0 != from {
            self.unanswered = (from, Asked::new());
        }
        &mut self.unanswered.1
    }

    /// Notes which request `bytes`, as the server sent them, answer.
    fn answered(&mut self, bytes: &[u8]) {
        let mut frame = pb::ServerFrame::decode(bytes).unwrap();
        match frame.frame {
            // Another server's answer, passed on for the space here.
            Some(Frame::FromHub(theirs)) => {
                frame.frame = pb::ServerFrame::decode(theirs.as_slice()).unwrap().frame;
            }
            Some(Frame::RelayEnded(_)) => {
                let here = frame.space;
                return self.unanswered().retain(|(space, _), _| *space != here);
            }
            _ => {}
        }
        if let Some(Frame::Response(response)) = frame.frame {
            let asked = self
                .unanswered()
                .remove(&(frame.space, response.request_id));
            self.double.answered.extend(asked.map(|at| at.elapsed()));
            if let Some(Reply::Error(e)) = &response.result {
                use ErrorCode::{GroupBehind, StaleEpoch, StaleHead};
                let behind = [GroupBehind, StaleEpoch, StaleHead].contains(&e.code());
                self.double.overtaken += usize::from(behind);
            }
        }
    }

    /// Whether a run that was to end at `deadline` is over: where the machine
    /// is too busy for the server to have answered by then, once it has.
    fn is_over(&mut self, deadline: tokio::time::Instant) -> bool {
        let now = tokio::time::Instant::now();
        now >= deadline && (self.unanswered().is_empty() || now >= deadline + LATE)
    }

    /// Runs the connection for `wait`, and until all it asked is answered,
    /// collecting events.
    async fn run_for(&mut self, wait: Duration) {
        let deadline = tokio::time::Instant::now() + wait;
        while !self.is_over(deadline) {
            self.flush().await;
            self.step(turn_by(deadline)).await;
        }
    }

    /// Runs until the app read the log, however long that takes on a busy
    /// machine, and a second more: only by it does a device know that it is
    /// out of a channel.
    async fn read_log(&mut self) {
        let from = tokio::time::Instant::now();
        while self.engine.community().is_none() {
            assert!(from.elapsed() < Duration::from_secs(60), "no log");
            self.run_for(Duration::from_millis(100)).await;
        }
        self.run_for(Duration::from_secs(1)).await;
    }

    /// Runs until the app said how it stands in `channel`.
    async fn told_a_place(&mut self, channel: u64) {
        let from = tokio::time::Instant::now();
        while told_of_place(self, channel).0.is_empty() {
            assert!(from.elapsed() < Duration::from_secs(60), "no word of it");
            self.run_for(Duration::from_millis(100)).await;
        }
    }

    /// As [`Peer::run_for`], connecting again with the same engine when
    /// the server closes the connection, as the app does.
    async fn run_through_closes(&mut self, wait: Duration) {
        let deadline = tokio::time::Instant::now() + wait;
        while !self.is_over(deadline) {
            self.flush().await;
            let deadline = turn_by(deadline);
            let wakeup = self.engine.next_wakeup().map_or(deadline, |at| {
                let wait = Duration::from_millis(at.saturating_sub(self.clock()));
                deadline.min(tokio::time::Instant::now() + wait)
            });
            let message = tokio::time::timeout_at(wakeup, self.socket.next()).await;
            let now = self.clock();
            let Ok(message) = message else {
                self.engine.tick(now);
                continue;
            };
            match message {
                Some(Ok(WsMessage::Binary(bytes))) => {
                    self.answered(&bytes);
                    self.engine.receive(&bytes, now).unwrap();
                }
                Some(Ok(WsMessage::Close(_)) | Err(_)) | None => {
                    self.engine.disconnected();
                    let url = format!("ws://{}/v1/gateway", self.addr);
                    (self.socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
                }
                Some(Ok(_)) => {}
            }
        }
    }

    /// Takes one frame, or lets the engine's next wake-up pass, whichever
    /// comes first, by `deadline` at the latest.
    async fn step(&mut self, deadline: tokio::time::Instant) {
        let wakeup = self
            .spaces
            .iter()
            .filter_map(Engine::next_wakeup)
            .chain(self.engine.next_wakeup())
            .min();
        let until = match wakeup {
            Some(at) => deadline.min(
                tokio::time::Instant::now()
                    + Duration::from_millis(at.saturating_sub(self.clock())),
            ),
            None => deadline,
        };
        match tokio::time::timeout_at(until, self.socket.next()).await {
            Ok(message) => {
                let message = message.expect("the connection stays open").unwrap();
                if let WsMessage::Binary(bytes) = &message {
                    self.answered(bytes);
                }
                if let WsMessage::Binary(bytes) = message
                    && let Some(bytes) = self.double.incoming(&bytes)
                {
                    let now = self.clock();
                    let secrets = secrets_before(&self.engine, &bytes);
                    self.engine.receive(&bytes, now).unwrap();
                    self.deleted_keys |= lacks(&self.engine, secrets);
                    for engine in &mut self.spaces {
                        engine.receive(&bytes, now).unwrap();
                    }
                }
            }
            Err(_) => {
                let now = self.clock();
                self.engine.tick(now);
                for engine in &mut self.spaces {
                    engine.tick(now);
                }
            }
        }
    }

    /// This device's clock (Unix ms).
    fn clock(&self) -> u64 {
        let runs = now_ms().wrapping_add(self.clock_ahead_ms);
        self.double.clock_stands_at.unwrap_or(runs)
    }

    async fn ready(&mut self, channel: u64) {
        self.until(|e| *e == Event::ChannelReady { channel }).await;
    }

    async fn text(&mut self, channel: u64, body: &str) -> Text {
        let Event::Message(m) = self
            .until(|e| matches!(e, Event::Message(m) if m.channel == channel && m.text == body))
            .await
        else {
            unreachable!()
        };
        *m
    }

    /// Uploads `bytes` for a message in `channel`: the file, ready to send.
    async fn uploaded(
        &mut self,
        server: &TestServer,
        channel: u64,
        bytes: &[u8],
    ) -> pb::Attachment {
        use moose_core::attachment;
        let (key, secret) = ([3u8; 32], moose_server::random_bytes::<32>());
        let sealed = attachment::seal(&key, bytes);
        let handle = self.engine.create_upload(
            channel,
            sealed.len() as u64,
            attachment::read_hash(&secret).to_vec(),
            None,
            false,
            self.clock(),
        );
        let Event::UploadReady { blob, token, .. } = self
            .until(|e| matches!(e, Event::UploadReady { handle: h, .. } if *h == handle))
            .await
        else {
            unreachable!()
        };
        let id: String = blob.iter().map(|b| format!("{b:02x}")).collect();
        let put = reqwest::Client::new()
            .put(format!("http://{}/v1/media/{id}", server.addr))
            .bearer_auth(&token)
            .body(sealed)
            .send()
            .await
            .unwrap();
        assert_eq!(put.status().as_u16(), 204);
        pb::Attachment {
            blob,
            read_secret: secret.to_vec(),
            key: key.to_vec(),
            name: "minutes.txt".into(),
            r#type: "text/plain".into(),
            size: bytes.len() as u64,
            ..Default::default()
        }
    }

    async fn send(&mut self, channel: u64, body: &str) {
        self.engine.send_text(channel, body, self.clock());
        self.text(channel, body).await;
    }

    fn channel(&self, name: &str) -> u64 {
        self.engine
            .text_channels()
            .into_iter()
            .find(|(_, n)| n == name)
            .unwrap_or_else(|| panic!("no channel {name}"))
            .0
    }
}

/// A server set up by its owner's engine from the setup link, with the
/// invite code `welcome`, and its "#general" channel's id.
async fn set_up() -> (TestServer, Person, Peer, u64) {
    set_up_in(moose_core::encryption::GroupMode::Shared).await
}

/// A community whose server gives each text channel a group of its own:
/// for tests of the log's defences, whose withheld changes would otherwise
/// move the channel's shared group too (covered apart).
async fn set_up_per_channel() -> (TestServer, Person, Peer, u64) {
    set_up_in(moose_core::encryption::GroupMode::PerChannel).await
}

async fn set_up_in(mode: moose_core::encryption::GroupMode) -> (TestServer, Person, Peer, u64) {
    set_up_configured(|c| c.group_mode = mode).await
}

/// As `set_up`, with the server's configuration changed by `configure`.
async fn set_up_configured(
    configure: impl FnOnce(&mut moose_server::config::Config),
) -> (TestServer, Person, Peer, u64) {
    let server = TestServer::start_configured(fresh_database().await, configure).await;
    let owner = Person::new();
    let intent = Intent::Found {
        claim_token: server.claim_token.clone().unwrap(),
        name: "Friends".into(),
        invite_code: b"welcome".to_vec(),
    };
    let mut peer = Peer::of(&server, &owner, intent).await;
    peer.until(|e| matches!(e, Event::ChannelReady { .. }))
        .await;
    let general = peer.channel("general");
    (server, owner, peer, general)
}

fn joining() -> Intent {
    Intent::Join {
        invite_code: b"welcome".to_vec(),
    }
}

#[tokio::test]
async fn the_setup_link_founds_a_community_that_invited_people_chat_in() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    // From here on the server's name can't change, without waiting for its
    // next start.
    let name = moose_server::db::setting(&server.pool, moose_server::db::DOMAIN).await;
    assert_eq!(
        name.unwrap(),
        Some(server.app.config.domain.to_string().into_bytes())
    );
    // The log holds placeholders for channel names, which members see
    // sealed beside them; the community's own name stays plain for its
    // invite page.
    let held = owner_peer.engine.community().unwrap();
    assert_eq!(held.name, "Friends");
    assert!(
        held.channels
            .values()
            .all(|ch| ch.name == moose_core::names::PLACEHOLDER)
    );
    let c = &owner_peer.engine.shown_community().unwrap();
    assert_eq!(c.name, "Friends");
    assert!(c.acts_as_owner(&owner.id()));
    let kinds: Vec<_> = c
        .channels
        .values()
        .map(|ch| (ch.name.clone(), ch.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("general".into(), moose_core::community::ChannelKind::Text),
            ("General".into(), moose_core::community::ChannelKind::Voice),
        ]
    );
    owner_peer.send(general, "first").await;

    // Alice joins with the invite; the owner's device adds hers to the
    // channel's group, and they exchange messages both ways.
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    assert!(alice_peer.engine.is_member());
    alice_peer
        .engine
        .send_text(general, "hi from alice", now_ms());
    let sent = tokio::join!(
        alice_peer.text(general, "hi from alice"),
        owner_peer.text(general, "hi from alice")
    );
    assert_eq!(sent.1.sender, alice.id());
    assert!(!sent.1.history);
    owner_peer
        .engine
        .send_text(general, "hello alice", now_ms());
    // She joined by an invite carrying no names key, and was told it as the
    // owner's device let her in.
    assert!(alice_peer.engine.names_key().is_some());
    assert!(
        alice_peer.engine.take_names_moved(),
        "names shown as before"
    );
    let got = tokio::join!(
        owner_peer.text(general, "hello alice"),
        alice_peer.text(general, "hello alice")
    );
    assert_eq!(got.1.sender, owner.id());
    // A reply and a reaction travel sealed like a text, naming the message
    // by its server id.
    let replying = pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: "replying".into(),
            reply_to: got.1.id.to_be_bytes().to_vec(),
            reply_ref: got.1.reference.to_vec(),
            ..Default::default()
        })),
    };
    let queued = alice_peer
        .engine
        .send_content(general, replying, None, now_ms());
    let reply = tokio::join!(
        alice_peer.text(general, "replying"),
        owner_peer.text(general, "replying")
    );
    assert_eq!(reply.0.reference, queued);
    assert_eq!(reply.1.reply_to, Some(got.1.id));
    // Both name the message by the same reference, the sender's own echo
    // and the copy the server stored alike.
    assert_eq!(reply.1.target_ref, Some(got.0.reference));
    assert_eq!(got.0.reference, got.1.reference);
    let thumbs = pb::Content {
        kind: Some(pb::content::Kind::Reaction(pb::Reaction {
            target: got.1.id,
            emoji: "👍".into(),
            target_ref: got.1.reference.to_vec(),
            ..Default::default()
        })),
    };
    alice_peer
        .engine
        .send_content(general, thumbs, None, now_ms());
    let reacted = rich::Kind::Reaction {
        target: got.1.id,
        emoji: "👍".into(),
        remove: false,
    };
    let seen = alongside(
        &mut alice_peer,
        owner_peer.until(|e| matches!(e, Event::Message(m) if m.kind == reacted)),
    )
    .await;
    let Event::Message(seen) = seen else {
        unreachable!()
    };
    assert_eq!(seen.sender, alice.id());
    // Sent before she joined, "first" opens with the owner's keyring,
    // which her device asked for, and shows as history.
    let first = alongside(&mut owner_peer, alice_peer.text(general, "first")).await;
    assert!(first.history);
    assert_eq!(first.sender, owner.id());
    assert_eq!(alice_peer.engine.shown_community().unwrap().name, "Friends");
    assert_eq!(alice_peer.channel("general"), general);
}

/// The owner's page closes once the community's founding lands, before
/// "#general", the voice channel and the invite, which were queued in
/// memory only, are sent. Reopened from its snapshot and given the setup
/// again, as the app does until the log holds all of it, the engine adds
/// all three, and the invite admits Alice. Reopened once more after they
/// landed, it adds nothing twice.
#[tokio::test]
async fn a_community_reopened_right_after_its_founding_still_gets_its_channels_and_invite() {
    let server = TestServer::start().await;
    let owner = Person::new();
    let setup = Intent::Found {
        claim_token: server.claim_token.clone().unwrap(),
        name: "Friends".into(),
        invite_code: b"welcome".to_vec(),
    };
    let mut owner_peer = Peer::of(&server, &owner, setup.clone()).await;
    // Nothing is sent after the frame that lands the founding.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !owner_peer.engine.is_member() {
        owner_peer.flush().await;
        owner_peer.step(deadline).await;
    }

    let reopen = async |peer: Peer| {
        let state = peer.engine.snapshot();
        let mut socket = peer.socket;
        socket.close(None).await.unwrap();
        let mut engine = Engine::restore(&state, DOMAIN).unwrap();
        engine.resume_setup(setup.clone());
        Peer::connect_engine(&server, engine, Double::default()).await
    };
    let mut owner_peer = reopen(owner_peer).await;
    // The invite is the last of the setup to land.
    while owner_peer.engine.community().unwrap().invites.is_empty() {
        owner_peer.until(|e| *e == Event::CommunityChanged).await;
    }
    let general = owner_peer.channel("general");
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    assert!(owner_peer.engine.is_set_up(&setup));

    let mut owner_peer = reopen(owner_peer).await;
    owner_peer.run_for(Duration::from_millis(500)).await;
    let c = &owner_peer.engine.shown_community().unwrap();
    let kinds: Vec<_> = c
        .channels
        .values()
        .map(|ch| (ch.name.as_str(), ch.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("general", moose_core::community::ChannelKind::Text),
            ("General", moose_core::community::ChannelKind::Voice),
        ]
    );
    assert_eq!(c.invites.len(), 1);
    let failed = |e: &Event| matches!(e, Event::Failed { .. });
    assert!(
        !owner_peer.events.iter().any(failed),
        "{:?}",
        owner_peer.events
    );
}

#[tokio::test]
async fn history_reaches_a_later_member_through_a_member_who_got_it_by_keyring() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    owner_peer.send(general, "before anyone").await;

    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let got = alongside(&mut owner_peer, bob_peer.text(general, "before anyone")).await;
    assert!(got.history);

    // The owner leaves; only Bob, who holds the old keys by keyring, can
    // add Carol and answer her request.
    drop(owner_peer);
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut bob_peer, carol_peer.ready(general)).await;
    let got = alongside(&mut bob_peer, carol_peer.text(general, "before anyone")).await;
    assert!(got.history);
    assert_eq!(got.sender, owner.id());

    // Nothing the server stored says who asked or who answered.
    let (asked, named): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE sender_device <> '') FROM messages WHERE control",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert!(asked >= 4, "two requests and their answers: {asked}");
    assert_eq!(named, 0);
    let claims: Vec<Vec<u8>> = sqlx::query_scalar("SELECT device_key FROM keyring_answers")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert!(!claims.is_empty());
    for who in [&owner, &bob, &carol] {
        assert!(!claims.contains(&who.device.public().to_vec()));
    }
}

#[tokio::test]
async fn a_wrong_invite_is_refused_and_leaves_no_member() {
    let (server, _owner, _owner_peer, _) = set_up().await;
    let mallory = Person::new();
    let mut peer = Peer::of(
        &server,
        &mallory,
        Intent::Join {
            invite_code: b"guess".to_vec(),
        },
    )
    .await;
    peer.until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await;
    assert!(!peer.engine.is_member());
}

#[tokio::test]
async fn a_join_beaten_by_another_entry_is_signed_again_on_the_new_head() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut peer = Peer::of(&server, &alice, joining()).await;
    // As when ten others open the same link at once.
    peer.double.short_heads.set(10);
    alongside(&mut owner_peer, peer.ready(general)).await;
    assert!(peer.engine.is_member());
    // Sent each time with the same key packages, not with new ones.
    assert!(packages_saved(&peer) <= 11);
    assert!(
        !peer
            .events
            .iter()
            .any(|e| matches!(e, Event::AdmissionRefused { .. }))
    );
}

#[tokio::test]
async fn a_join_always_beaten_is_refused_rather_than_retried_forever() {
    let (server, _owner, _owner_peer, _) = set_up().await;
    let alice = Person::new();
    let mut peer = Peer::of(&server, &alice, joining()).await;
    peer.double.short_heads.set(usize::MAX);
    let Event::AdmissionRefused { message } = peer
        .until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await
    else {
        unreachable!()
    };
    assert!(message.contains("Try joining again"), "{message}");
    assert!(!peer.engine.is_member());
}

#[tokio::test]
async fn a_join_retry_cut_by_a_lost_connection_is_retried_on_the_next() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut peer = Peer::of(&server, &alice, joining()).await;
    peer.double.stale_joins = 1;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while peer.double.stale_joins > 0 {
        peer.step(deadline).await;
        peer.flush().await;
    }
    // The join was answered STALE_HEAD and the head asked for again; the
    // connection drops before the answer.
    peer.engine.disconnected();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    peer.socket = socket;
    peer.double.stale_joins = 1;
    alongside(&mut owner_peer, peer.ready(general)).await;
    assert!(peer.engine.is_member());
}

#[tokio::test]
async fn a_join_pinned_to_the_invites_community_goes_ahead() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let root = owner_peer.engine.community().unwrap().root_hash;
    let alice = Person::new();
    let mut peer = Peer::of(&server, &alice, joining()).await;
    peer.engine.pin_root(root);
    alongside(&mut owner_peer, peer.ready(general)).await;
    assert!(peer.engine.is_member());
}

#[tokio::test]
async fn an_invite_naming_another_community_joins_nothing() {
    let (server, _owner, mut owner_peer, _) = set_up().await;
    let alice = Person::new();
    let mut peer = Peer::of(&server, &alice, joining()).await;
    peer.engine.pin_root([7; 32]);
    let Event::AdmissionRefused { message } = peer
        .until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await
    else {
        unreachable!()
    };
    assert!(message.contains("isn't serving the community"), "{message}");
    // No join was sent: the owner's log never names her.
    owner_peer.run_for(Duration::from_millis(500)).await;
    assert!(
        !owner_peer
            .engine
            .community()
            .unwrap()
            .is_member(&alice.id())
    );
}

#[tokio::test]
async fn a_server_naming_the_invites_root_over_another_log_is_caught_at_its_first_entry() {
    let (server, _owner, _owner_peer, _) = set_up().await;
    let alice = Person::new();
    let mut peer = Peer::of(&server, &alice, joining()).await;
    peer.engine.pin_root([7; 32]);
    peer.double.head_root = Some(vec![7; 32]);
    peer.until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await;
    assert!(peer.engine.community().is_none());
    assert!(!peer.engine.is_member());
    // Nothing more is asked of that server's log.
    let asked = peer.double.entries_asked;
    peer.run_for(Duration::from_millis(500)).await;
    assert!(peer.engine.community().is_none());
    assert_eq!(peer.double.entries_asked, asked);
}

#[tokio::test]
async fn a_pin_outlasts_a_reload_before_the_log_arrives() {
    let (server, _owner, _owner_peer, _) = set_up().await;
    let alice = Person::new();
    let mut peer = Peer::of(&server, &alice, joining()).await;
    peer.engine.pin_root([7; 32]);
    // The server names the invite's root, takes the join, and holds the
    // log back until the app reloads.
    peer.double.head_root = Some(vec![7; 32]);
    peer.double.fail_entries = true;
    peer.run_for(Duration::from_millis(1500)).await;
    let snapshot = peer.engine.snapshot();

    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    peer.socket = socket;
    peer.double = Double::default();
    *peer.engine = Engine::restore(&snapshot, DOMAIN).unwrap();
    peer.events.clear();
    peer.until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await;
    assert!(peer.engine.community().is_none());
    assert!(!peer.engine.is_member());
}

#[tokio::test]
async fn a_server_claiming_membership_at_sign_in_is_not_believed_before_the_log() {
    let (server, _owner, _owner_peer, _) = set_up().await;
    let alice = Person::new();
    let mut peer = Peer::of(&server, &alice, joining()).await;
    peer.engine.pin_root([7; 32]);
    let snapshot = peer.engine.snapshot();
    // On the next connection the server says she is a member already, and
    // never gives the log that would show it.
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    peer.socket = socket;
    peer.double.claim_member = true;
    peer.double.fail_entries = true;
    *peer.engine = Engine::restore(&snapshot, DOMAIN).unwrap();
    peer.events.clear();
    peer.until(|e| matches!(e, Event::SignedIn { member: true }))
        .await;
    peer.run_for(Duration::from_millis(1500)).await;
    assert!(peer.engine.community().is_none());
    assert!(!peer.engine.is_member());
}

#[tokio::test]
async fn the_setup_link_cannot_found_a_community_twice() {
    let (server, _owner, _peer, _) = set_up().await;
    let other = Person::new();
    let intent = Intent::Found {
        claim_token: "anything".into(),
        name: "Mine".into(),
        invite_code: b"x".to_vec(),
    };
    let mut peer = Peer::of(&server, &other, intent).await;
    peer.until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await;
    assert!(!peer.engine.is_member());
}

#[tokio::test]
async fn a_second_device_lists_itself_and_reads_what_follows() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;

    // Her phone signs in with a newer document listing both devices; it
    // submits the UpdateIdentity entry that lists it, and is added.
    let phone_key = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let mut phone = Peer::connect(
        &server,
        keys_for(&alice, &phone_key, document),
        Intent::SignIn,
    )
    .await;
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, phone.ready(general)),
    )
    .await;
    let listed = &phone.engine.community().unwrap().members[&alice.id()];
    assert_eq!(listed.identity.document().devices.len(), 2);

    owner_peer.engine.send_text(general, "to both", now_ms());
    let (_, from_phone, from_laptop) = tokio::join!(
        owner_peer.text(general, "to both"),
        phone.text(general, "to both"),
        laptop.text(general, "to both")
    );
    assert_eq!(from_phone.id, from_laptop.id);
}

#[tokio::test]
async fn a_document_one_device_changes_reaches_the_log_and_the_other_devices() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let phone_key = SigningKey::generate();
    let both = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let mut laptop = Peer::connect(
        &server,
        keys_for(&alice, &alice.device, both.clone()),
        joining(),
    )
    .await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let mut phone =
        Peer::connect(&server, keys_for(&alice, &phone_key, both), Intent::SignIn).await;
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, phone.ready(general)),
    )
    .await;

    // The laptop learns of a third device, stored at the home: an older
    // document, or one leaving the laptop out, changes nothing.
    let tablet_key = SigningKey::generate();
    let older = document_listing(&alice, &[&alice.device], 1);
    laptop.engine.set_document(older, now_ms());
    let without_laptop = document_listing(&alice, &[&phone_key, &tablet_key], 3);
    laptop.engine.set_document(without_laptop, now_ms());
    let three = document_listing(&alice, &[&alice.device, &phone_key, &tablet_key], 3);
    laptop.engine.set_document(three.clone(), now_ms());

    // The phone, connected throughout, is told at once.
    let told = alongside(
        &mut owner_peer,
        alongside(&mut laptop, async {
            phone
                .until(|e| matches!(e, Event::OwnDocument { .. }))
                .await
        }),
    )
    .await;
    assert_eq!(told, Event::OwnDocument { document: three });
    // Every member's log takes it, so the tablet can read once it signs in.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let version = owner_peer.engine.community().unwrap().members[&alice.id()]
            .identity
            .document()
            .version;
        if version == 3 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the log still holds version {version}"
        );
        alongside(&mut laptop, owner_peer.run_for(Duration::from_millis(200))).await;
    }
    let _ = owner;
}

#[tokio::test]
async fn a_document_the_log_took_from_another_device_is_not_sent_again() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let alone = document_listing(&alice, &[&alice.device], 1);
    let mut laptop =
        Peer::connect(&server, keys_for(&alice, &alice.device, alone), joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;

    // The phone signs in and lists itself, while the laptop isn't
    // listening; the laptop then learns of the same document from the home
    // before it reads the phone's entry.
    let phone_key = SigningKey::generate();
    let both = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let mut phone = Peer::connect(
        &server,
        keys_for(&alice, &phone_key, both.clone()),
        Intent::SignIn,
    )
    .await;
    alongside(&mut owner_peer, phone.ready(general)).await;
    // A second later, so its entry differs from the phone's.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    laptop.engine.set_document(both, now_ms());
    alongside(
        &mut owner_peer,
        alongside(&mut phone, laptop.run_for(Duration::from_secs(3))),
    )
    .await;

    let failed: Vec<_> = laptop
        .events
        .iter()
        .filter(|e| matches!(e, Event::Failed { .. }))
        .collect();
    assert!(
        failed.is_empty(),
        "the laptop's own update is dropped, not refused: {failed:?}"
    );
    let logged = &laptop.engine.community().unwrap().members[&alice.id()];
    assert_eq!(logged.identity.document().version, 2);
    let _ = owner;
}

#[tokio::test]
async fn a_new_device_another_device_listed_first_still_publishes_its_keys() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let alone = document_listing(&alice, &[&alice.device], 1);
    let mut laptop =
        Peer::connect(&server, keys_for(&alice, &alice.device, alone), joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;

    // The laptop lists the phone first; the phone, not yet seeing that
    // entry, sends its own and is told STALE_HEAD each time.
    let phone_key = SigningKey::generate();
    let both = document_listing(&alice, &[&alice.device, &phone_key], 2);
    laptop.engine.set_document(both.clone(), now_ms());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while laptop.engine.community().unwrap().members[&alice.id()]
        .identity
        .document()
        .version
        < 2
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the laptop's entry never landed"
        );
        alongside(&mut owner_peer, laptop.run_for(Duration::from_millis(200))).await;
    }
    let listing = laptop.engine.community().unwrap().head_sequence;
    // A second later, so the phone's entry differs from the laptop's.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let mut phone = Peer::connect_with(
        &server,
        keys_for(&alice, &phone_key, both.clone()),
        Intent::SignIn,
        Double {
            hide_from: Some(listing),
            reveal_after_submits: Some(3),
            ..Double::default()
        },
    )
    .await;
    // Refused, caught up to what it can see, and refused again; the third
    // try is the last the server hides the laptop's entry from.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while phone.double.submits < 3 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the phone stopped sending its entry: {} {:?}",
            phone.double.submits,
            phone.events
        );
        alongside(
            &mut owner_peer,
            alongside(&mut laptop, phone.run_for(Duration::from_millis(50))),
        )
        .await;
    }
    assert_eq!(phone.double.hide_from, None);

    // The phone drops its own entry and publishes its key packages alone,
    // so members can add it: asked for until the server has stored them.
    let mut admin = Client::login(&server, &owner).await.0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let claimed = admin
            .request(Request::ClaimKeyPackage(pb::ClaimKeyPackage {
                device_key: phone_key.public().to_vec(),
            }))
            .await;
        if matches!(claimed, Ok(Reply::KeyPackage(_))) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the phone never published its key packages: {claimed:?}"
        );
        alongside(
            &mut owner_peer,
            alongside(&mut laptop, phone.run_for(Duration::from_millis(200))),
        )
        .await;
    }
    assert!(
        !phone
            .events
            .iter()
            .any(|e| matches!(e, Event::Failed { .. })),
        "nothing refused: {:?}",
        phone.events
    );
    let _ = owner;
}

#[tokio::test]
async fn a_server_that_keeps_an_entry_from_a_device_stops_its_retries() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let alone = document_listing(&alice, &[&alice.device], 1);
    let mut laptop =
        Peer::connect(&server, keys_for(&alice, &alice.device, alone), joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let phone_key = SigningKey::generate();
    let both = document_listing(&alice, &[&alice.device, &phone_key], 2);
    laptop.engine.set_document(both.clone(), now_ms());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while laptop.engine.community().unwrap().members[&alice.id()]
        .identity
        .document()
        .version
        < 2
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the laptop's entry never landed"
        );
        alongside(&mut owner_peer, laptop.run_for(Duration::from_millis(200))).await;
    }
    let listing = laptop.engine.community().unwrap().head_sequence;
    tokio::time::sleep(Duration::from_millis(1_100)).await;

    // The server says STALE_HEAD to the phone's entry but never shows it
    // the entry that landed first.
    let mut phone = Peer::connect_with(
        &server,
        keys_for(&alice, &phone_key, both),
        Intent::SignIn,
        Double {
            hide_from: Some(listing),
            ..Double::default()
        },
    )
    .await;
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, phone.run_for(Duration::from_secs(4))),
    )
    .await;
    let sent = phone.double.submits;
    assert!(
        (2..=12).contains(&sent),
        "sent again a bounded number of times, not {sent}"
    );
    assert!(
        phone
            .events
            .iter()
            .any(|e| matches!(e, Event::Failed { .. })),
        "and then says so: {:?}",
        phone.events
    );
    phone.run_for(Duration::from_secs(1)).await;
    assert_eq!(phone.double.submits, sent, "and stops");
    let _ = owner;
}

#[tokio::test]
async fn a_change_after_a_dropped_identity_update_is_still_caught_up_and_retried() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let alone = document_listing(&alice, &[&alice.device], 1);
    let mut laptop =
        Peer::connect(&server, keys_for(&alice, &alice.device, alone), joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let phone_key = SigningKey::generate();
    let both = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let mut phone = Peer::connect(
        &server,
        keys_for(&alice, &phone_key, both.clone()),
        Intent::SignIn,
    )
    .await;
    alongside(&mut owner_peer, phone.ready(general)).await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    laptop.engine.set_document(both, now_ms());
    alongside(
        &mut owner_peer,
        alongside(&mut phone, laptop.run_for(Duration::from_secs(3))),
    )
    .await;
    assert!(
        !laptop
            .events
            .iter()
            .any(|e| matches!(e, Event::Failed { .. })),
        "precondition: the update was dropped quietly: {:?}",
        laptop.events
    );

    // Another member's entry lands that the laptop hasn't read yet.
    let me = owner_peer.engine.identity().to_vec();
    let now = owner_peer.clock();
    assert!(owner_peer.engine.change(
        Change::SetNickname(pb::SetNickname {
            sealed_nickname: Default::default(),
            member: me,
            nickname: "host".into(),
        }),
        now,
    ));
    owner_peer.run_for(Duration::from_secs(1)).await;

    // The laptop's next change is signed on its stale head: it should be
    // caught up and sent again, as any change is the first time.
    let before = laptop.events.len();
    // Names here are sealed: the laptop needs their key to set one.
    laptop
        .engine
        .offer_names_key(owner_peer.engine.names_key().expect("the founder's key"));
    let mine = laptop.engine.identity().to_vec();
    let now = laptop.clock();
    assert!(laptop.engine.change(
        Change::SetNickname(pb::SetNickname {
            sealed_nickname: Default::default(),
            member: mine,
            nickname: "al".into(),
        }),
        now,
    ));
    alongside(
        &mut owner_peer,
        alongside(&mut phone, laptop.run_for(Duration::from_secs(3))),
    )
    .await;
    let failed: Vec<_> = laptop.events[before..]
        .iter()
        .filter(|e| matches!(e, Event::Failed { .. }))
        .collect();
    assert!(failed.is_empty(), "the next change was refused: {failed:?}");
    assert_eq!(
        laptop.engine.shown_community().unwrap().members[&alice.id()].nickname,
        "al"
    );
    let _ = owner;
}

#[tokio::test]
async fn a_device_learns_of_a_new_device_from_the_entry_that_lists_it() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let alone = document_listing(&alice, &[&alice.device], 1);
    let mut laptop =
        Peer::connect(&server, keys_for(&alice, &alice.device, alone), joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;

    // A new device signs in with the document it stored at the home and
    // publishes nothing: its entry in the log is all the laptop sees.
    let phone_key = SigningKey::generate();
    let both = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let mut phone = Peer::connect(
        &server,
        keys_for(&alice, &phone_key, both.clone()),
        Intent::SignIn,
    )
    .await;
    let told = alongside(
        &mut owner_peer,
        alongside(&mut phone, async {
            laptop
                .until(|e| matches!(e, Event::OwnDocument { .. }))
                .await
        }),
    )
    .await;
    assert_eq!(told, Event::OwnDocument { document: both });
    let _ = owner;
}

#[tokio::test]
async fn devices_racing_to_start_a_group_end_in_one() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;

    // A new channel reaches both devices at once; both try to start its
    // group, one wins, and the other joins from the winner's welcome.
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "random".into(),
                ..Default::default()
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    let random = owner_peer.channel_after("random").await;
    let (_, _) = tokio::join!(owner_peer.ready(random), alice_peer.ready(random));
    alice_peer.engine.send_text(random, "one group", now_ms());
    tokio::join!(
        alice_peer.text(random, "one group"),
        owner_peer.text(random, "one group")
    );
}

#[tokio::test]
async fn a_kicked_member_reads_nothing_sent_after() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::Kick(pb::Kick {
                member: alice.id().to_vec(),
                ..Default::default()
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    // The owner's next message waits for the group to drop her devices.
    owner_peer.send(general, "after the kick").await;
    alice_peer.run_for(Duration::from_secs(2)).await;
    assert!(
        !alice_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "after the kick"))
    );
}

/// Runs `peer`'s connection while `work` (another peer's wait) runs.
async fn alongside<T>(peer: &mut Peer, work: impl std::future::Future<Output = T>) -> T {
    tokio::pin!(work);
    loop {
        peer.flush().await;
        tokio::select! {
            biased;
            out = &mut work => return out,
            () = peer.step(tokio::time::Instant::now() + Duration::from_secs(1)) => {}
        }
    }
}

impl Peer {
    /// Runs the connection until the log has a text channel `name`.
    async fn channel_after(&mut self, name: &str) -> u64 {
        loop {
            if let Some((id, _)) = self
                .engine
                .text_channels()
                .into_iter()
                .find(|(_, n)| n == name)
            {
                return id;
            }
            self.until(|e| *e == Event::CommunityChanged).await;
        }
    }
}

#[tokio::test]
async fn a_commit_whose_answer_is_lost_is_found_after_reconnecting() {
    let (server, owner, mut owner_peer, _) = set_up().await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "random".into(),
                ..Default::default()
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();

    // Run until the engine sends the commit that starts the new group,
    // send it, and drop the connection before its answer.
    'sent: loop {
        let message = owner_peer.socket.next().await.unwrap().unwrap();
        if let WsMessage::Binary(bytes) = message {
            owner_peer.engine.receive(&bytes, now_ms()).unwrap();
        }
        let (frames, events) = owner_peer.engine.take();
        owner_peer.events.extend(events);
        for frame in frames {
            let commit = matches!(
                pb::ClientFrame::decode(frame.as_slice()).unwrap().request,
                Some(Request::SubmitCommit(_))
            );
            owner_peer
                .socket
                .send(WsMessage::Binary(frame.into()))
                .await
                .unwrap();
            if commit {
                break 'sent;
            }
        }
    }
    owner_peer.socket.close(None).await.unwrap();
    // The server orders it all the same.
    tokio::time::sleep(Duration::from_millis(300)).await;
    owner_peer.engine.disconnected();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    owner_peer.socket = socket;
    let random = owner_peer.channel("random");
    owner_peer.ready(random).await;
    owner_peer.send(random, "still mine").await;
}

#[tokio::test]
async fn an_add_sent_before_a_restart_and_ordered_meanwhile_needs_no_second_commit() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    // The owner's device adds Alice's by a commit without an update path,
    // which names its head outside the group context, and the page reloads
    // as the commit goes out: the server orders it all the same.
    owner_peer.double.hold_commits = true;
    alongside(&mut alice_peer, owner_peer.until_held()).await;
    let state = owner_peer.engine.snapshot();
    owner_peer.release_held().await;
    // The server's answer arrives, and the reloaded page never reads it.
    loop {
        let message = tokio::time::timeout(Duration::from_secs(20), owner_peer.socket.next())
            .await
            .expect("an answer within 20 s")
            .unwrap()
            .unwrap();
        if let WsMessage::Binary(bytes) = message
            && let Some(Frame::Response(pb::Response {
                result: Some(Reply::CommitAccepted(_)),
                ..
            })) = pb::ServerFrame::decode(&bytes[..]).unwrap().frame
        {
            break;
        }
    }
    owner_peer.socket.close(None).await.unwrap();
    drop(owner_peer);

    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let mut owner_peer = Peer::connect_engine(&server, engine, Double::default()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    owner_peer.send(general, "after the reload").await;
    alongside(
        &mut owner_peer,
        alice_peer.text(general, "after the reload"),
    )
    .await;
    // The restored group took the add's head with it: it is not behind.
    assert_eq!(owner_peer.double.commits, 0);
}

#[tokio::test]
async fn a_challenge_from_another_server_is_not_signed() {
    let server = TestServer::start_on(fresh_database().await).await;
    let person = Person::new();
    let keys = keys_for(&person, &person.device, person.document(1, vec![]));
    let mut engine = Engine::new(keys, "elsewhere.example", Intent::SignIn).unwrap();
    let (mut socket, _) =
        tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
            .await
            .unwrap();
    let Some(Ok(WsMessage::Binary(challenge))) = socket.next().await else {
        panic!("expected a challenge")
    };
    let err = engine.receive(&challenge, now_ms()).unwrap_err();
    assert!(
        matches!(err, moose_client::ClientError::WrongServer { .. }),
        "{err}"
    );
    assert!(engine.take().0.is_empty());
}

#[tokio::test]
async fn a_joiner_whose_document_lists_an_unconnected_device_still_reads() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let phone = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone], 1);
    let mut alice_peer = Peer::connect(
        &server,
        keys_for(&alice, &alice.device, document),
        joining(),
    )
    .await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    alice_peer
        .engine
        .send_text(general, "my phone is off", now_ms());
    alongside(&mut owner_peer, alice_peer.text(general, "my phone is off")).await;
}

#[tokio::test]
async fn devices_that_never_connected_are_not_asked_for_on_every_message() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let others: Vec<SigningKey> = (0..5).map(|_| SigningKey::generate()).collect();
    let mut devices = vec![&alice.device];
    devices.extend(&others);
    let document = document_listing(&alice, &devices, 1);
    let mut alice_peer = Peer::connect(
        &server,
        keys_for(&alice, &alice.device, document),
        joining(),
    )
    .await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    let before = (owner_peer.claims, alice_peer.claims);
    for i in 0..3 {
        let body = format!("message {i}");
        owner_peer.engine.send_text(general, &body, now_ms());
        alongside(&mut owner_peer, alice_peer.text(general, &body)).await;
        alice_peer.engine.send_text(general, &body, now_ms());
        alongside(&mut alice_peer, owner_peer.text(general, &body)).await;
    }
    // The owner asked when adding Alice; Alice, whom the owner added, asks
    // once for her other devices when she first commits (sending), and not
    // again on later messages.
    assert_eq!(owner_peer.claims, before.0);
    assert_eq!(alice_peer.claims - before.1, others.len());
}

#[tokio::test]
async fn text_for_a_voice_channel_is_refused() {
    let (_server, _owner, mut owner_peer, _) = set_up().await;
    let voice = *owner_peer
        .engine
        .community()
        .unwrap()
        .channels
        .iter()
        .find(|(_, c)| c.kind == moose_core::community::ChannelKind::Voice)
        .unwrap()
        .0;
    owner_peer.engine.send_text(voice, "hello?", now_ms());
    owner_peer
        .until(|e| matches!(e, Event::Failed { channel: Some(c), .. } if *c == voice))
        .await;
}

#[tokio::test]
async fn a_poll_of_11_options_is_refused_and_not_shown() {
    let (_server, _owner, mut owner_peer, general) = set_up().await;
    let poll = |question: &str, options: usize| pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: question.into(),
            poll: Some(pb::Poll {
                options: (1..=options).map(|n| n.to_string()).collect(),
                ..Default::default()
            }),
            ..Default::default()
        })),
    };
    owner_peer
        .engine
        .send_content(general, poll("too many", 11), None, now_ms());
    owner_peer
        .engine
        .send_content(general, poll("ten of them", 10), None, now_ms());
    owner_peer
        .until(|e| matches!(e, Event::Failed { channel: Some(c), .. } if *c == general))
        .await;
    // The one sent after it arrives with its poll; the refused one never does.
    let taken = owner_peer.text(general, "ten of them").await;
    assert_eq!(taken.poll.unwrap().options.len(), 10);
    let shown = |e: &Event| matches!(e, Event::Message(m) if m.text == "too many");
    assert!(!owner_peer.events.iter().any(shown));
    assert!(owner_peer.engine.queued().is_empty());
}

#[tokio::test]
async fn files_sent_with_a_message_reach_another_member_sealed() {
    use moose_core::attachment;
    use sha2::{Digest, Sha256};
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let plain: Vec<u8> = (0..70_000u32).map(|i| (i * 7) as u8).collect();
    let key = [9u8; 32];
    let secret = [5u8; 32];
    let sealed = attachment::seal(&key, &plain);
    let handle = owner_peer.engine.create_upload(
        general,
        sealed.len() as u64,
        Sha256::digest(secret).to_vec(),
        None,
        false,
        now_ms(),
    );
    let Event::UploadReady { blob, token, .. } = owner_peer
        .until(|e| matches!(e, Event::UploadReady { handle: h, .. } if *h == handle))
        .await
    else {
        unreachable!()
    };
    let url = format!(
        "http://{}/v1/media/{}",
        server.addr,
        blob.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let put = reqwest::Client::new()
        .put(&url)
        .bearer_auth(&token)
        .body(sealed.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(put.status().as_u16(), 204);
    let sent = pb::Attachment {
        blob: blob.clone(),
        read_secret: secret.to_vec(),
        key: key.to_vec(),
        name: "notes.bin".into(),
        r#type: "application/octet-stream".into(),
        size: plain.len() as u64,
        ..Default::default()
    };
    owner_peer
        .engine
        .send_message(general, "", vec![sent.clone()], now_ms());
    let Event::Message(m) = alongside(
        &mut owner_peer,
        bob_peer.until(|e| matches!(e, Event::Message(m) if !m.attachments.is_empty())),
    )
    .await
    else {
        unreachable!()
    };
    assert_eq!(m.text, "");
    assert_eq!(m.attachments, vec![sent]);
    let got = reqwest::Client::new()
        .get(&url)
        .header("moose-pass", read_pass(&server).await)
        .bearer_auth({
            use base64::Engine as _;
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret)
        })
        .send()
        .await
        .unwrap();
    assert_eq!(got.status().as_u16(), 200);
    let opened = attachment::open(&key, &got.bytes().await.unwrap()).unwrap();
    assert!(opened == plain, "the file came back changed");
    // The key travels only inside the sealed text: no stored envelope
    // holds it in the clear.
    let envelopes: Vec<Vec<u8>> = sqlx::query_scalar("SELECT envelope FROM messages")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert!(!envelopes.is_empty());
    assert!(
        envelopes.iter().all(|e| !e.windows(32).any(|w| w == key)),
        "a stored envelope holds the file key in the clear"
    );
}

#[tokio::test]
async fn an_upload_asked_for_as_the_connection_drops_is_refused_rather_than_left_waiting() {
    let (_server, _owner, mut owner_peer, general) = set_up().await;
    let handle = owner_peer
        .engine
        .create_upload(general, 100, vec![0; 32], None, false, now_ms());
    owner_peer.engine.disconnected();
    owner_peer
        .until(|e| matches!(e, Event::UploadRefused { handle: h, .. } if *h == handle))
        .await;
}

#[tokio::test]
async fn a_refused_send_keeps_its_files_until_its_writer_gives_them_up() {
    use moose_core::attachment;
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let key = [3u8; 32];
    let secret = [4u8; 32];
    let sealed = attachment::seal(&key, b"the second file");
    let mut ready = Vec::new();
    for _ in 0..2 {
        let handle = owner_peer.engine.create_upload(
            general,
            sealed.len() as u64,
            attachment::read_hash(&secret).to_vec(),
            None,
            false,
            now_ms(),
        );
        let Event::UploadReady { blob, token, .. } = owner_peer
            .until(|e| matches!(e, Event::UploadReady { handle: h, .. } if *h == handle))
            .await
        else {
            unreachable!()
        };
        ready.push((blob, token));
    }
    // Only the second file is uploaded, so the server refuses the first
    // message, which names the unfinished one.
    let url = |blob: &[u8]| {
        format!(
            "http://{}/v1/media/{}",
            server.addr,
            blob.iter().map(|b| format!("{b:02x}")).collect::<String>()
        )
    };
    let put = reqwest::Client::new()
        .put(url(&ready[1].0))
        .bearer_auth(&ready[1].1)
        .body(sealed.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(put.status().as_u16(), 204);
    let file = |blob: &[u8]| pb::Attachment {
        blob: blob.to_vec(),
        read_secret: secret.to_vec(),
        key: key.to_vec(),
        name: "f.txt".into(),
        r#type: "text/plain".into(),
        size: 15,
        ..Default::default()
    };
    let now = now_ms();
    owner_peer
        .engine
        .send_message(general, "first", vec![file(&ready[0].0)], now);
    owner_peer
        .engine
        .send_message(general, "second", vec![file(&ready[1].0)], now);
    let failed = owner_peer
        .until(|e| matches!(e, Event::Failed { channel: Some(c), .. } if *c == general))
        .await;
    // It says that its file isn't at the server.
    assert!(
        matches!(&failed, Event::Failed { unsent: Some(u), .. } if u.files_missing),
        "{failed:?}"
    );
    let m = alongside(&mut owner_peer, bob_peer.text(general, "second")).await;
    assert_eq!(m.attachments, vec![file(&ready[1].0)]);
    // It stays there for another try, until the person puts the message away.
    for given_up in [false, true] {
        if given_up {
            owner_peer
                .engine
                .remove_upload(ready[0].0.clone(), now_ms());
        }
        owner_peer.run_for(Duration::from_millis(300)).await;
        let blobs: Vec<(Vec<u8>, bool, bool)> =
            sqlx::query_as("SELECT id, removed, message IS NOT NULL FROM blobs")
                .fetch_all(&server.pool)
                .await
                .unwrap();
        let state = |blob: &[u8]| {
            blobs
                .iter()
                .find(|(id, _, _)| id == blob)
                .map(|(_, removed, attached)| (*removed, *attached))
        };
        let first = state(&ready[0].0);
        if given_up {
            // Marked, or a sweep took it away since.
            assert!(matches!(first, None | Some((true, false))), "{first:?}");
        } else {
            assert_eq!(first, Some((false, false)));
        }
        // The sent one's stays.
        assert_eq!(state(&ready[1].0), Some((false, true)));
    }
}

#[tokio::test]
async fn a_listed_device_that_connects_later_is_added_and_reads_what_follows() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let phone_key = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone_key], 1);
    let mut laptop = Peer::connect(
        &server,
        keys_for(&alice, &alice.device, document.clone()),
        joining(),
    )
    .await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    // A message while her phone has never connected: its claim finds no
    // key package.
    owner_peer.send(general, "phone off").await;
    alongside(&mut owner_peer, laptop.text(general, "phone off")).await;

    let mut phone = Peer::connect(
        &server,
        keys_for(&alice, &phone_key, document),
        Intent::SignIn,
    )
    .await;
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, phone.ready(general)),
    )
    .await;
    owner_peer.engine.send_text(general, "phone on", now_ms());
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, phone.text(general, "phone on")),
    )
    .await;
}

#[tokio::test]
async fn a_restored_engine_keeps_its_place_in_the_group() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    owner_peer.send(general, "before the reload").await;
    alongside(
        &mut owner_peer,
        alice_peer.text(general, "before the reload"),
    )
    .await;

    // The page reloads: the engine is rebuilt from its snapshot.
    let state = alice_peer.engine.snapshot();
    alice_peer.socket.close(None).await.unwrap();
    drop(alice_peer);
    owner_peer.send(general, "while away").await;

    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut alice_peer = Peer {
        rings: Default::default(),
        engine: Box::new(engine),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 0,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    assert!(alice_peer.engine.is_member());
    let missed = alongside(&mut owner_peer, alice_peer.text(general, "while away")).await;
    assert!(missed.history);
    owner_peer
        .engine
        .send_text(general, "welcome back", now_ms());
    alongside(&mut owner_peer, alice_peer.text(general, "welcome back")).await;
}

#[tokio::test]
async fn a_restored_engine_joins_a_channel_whose_welcome_is_older_than_its_groups() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;

    // A second channel whose welcome Alice never reads...
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "second".into(),
                ..Default::default()
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    let second = owner_peer.channel_after("second").await;
    alice_peer.double.ignore_commits_of = Some(second);
    owner_peer.run_for(Duration::from_secs(1)).await;
    // ...while #general's group moves on to a later head, adding Bob.
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(second)).await;
    owner_peer.send(general, "after bob").await;
    alongside(&mut owner_peer, alice_peer.text(general, "after bob")).await;

    // Restored, Alice still judges the welcome by the readers at its head.
    let state = alice_peer.engine.snapshot();
    alice_peer.socket.close(None).await.unwrap();
    drop(alice_peer);
    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut alice_peer = Peer {
        rings: Default::default(),
        engine: Box::new(engine),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 0,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    alongside(&mut owner_peer, alice_peer.ready(second)).await;
    owner_peer.send(second, "in second").await;
    alongside(&mut owner_peer, alice_peer.text(second, "in second")).await;
}

#[tokio::test]
async fn a_restored_engine_takes_a_commit_older_than_its_newest_group() {
    // Two channels with the same readers in two groups: per channel.
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "second".into(),
                ..Default::default()
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    let second = owner_peer.channel_after("second").await;
    alongside(&mut owner_peer, alice_peer.ready(second)).await;

    // Bob joins; Alice takes #second's commit adding him but not
    // #general's, and #second's group then moves on past it.
    alice_peer.double.ignore_commits_of = Some(general);
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(second)).await;
    owner_peer.send(second, "with bob").await;
    alongside(&mut owner_peer, alice_peer.text(second, "with bob")).await;
    let entry = admin
        .entry(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(second)),
                subject: Some(pb::set_overwrite::Subject::Member(bob.id().to_vec())),
                allow: 0,
                deny: moose_core::permissions::Permissions::VIEW_CHANNEL.0,
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    owner_peer.run_for(Duration::from_secs(1)).await;
    owner_peer.send(second, "without bob").await;
    alongside(&mut owner_peer, alice_peer.text(second, "without bob")).await;

    // Restored, Alice judges #general's waiting commit by the readers at
    // the head it names, older than #second's group.
    let state = alice_peer.engine.snapshot();
    alice_peer.socket.close(None).await.unwrap();
    drop(alice_peer);
    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut alice_peer = Peer {
        rings: Default::default(),
        engine: Box::new(engine),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 0,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    owner_peer.send(general, "in general").await;
    alongside(&mut owner_peer, alice_peer.text(general, "in general")).await;
    // It followed the owner's commit rather than starting a group anew.
    assert_eq!(alice_peer.double.commits, 0);
}

#[tokio::test]
async fn a_member_who_may_read_but_not_send_still_gets_the_history() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    owner_peer.send(general, "announcement").await;
    // #general becomes read-only for everyone but the owner.
    let (mut owner_client, _) = Client::login(&server, &owner).await;
    let read_only = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(general)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_core::community::EVERYONE,
        )),
        allow: 0,
        deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
    });
    let entry = owner_client.entry(&owner.identity, read_only).await;
    owner_client.submit(entry).await.unwrap();

    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;
    let got = alongside(&mut owner_peer, carol_peer.text(general, "announcement")).await;
    assert!(got.history);
}

#[tokio::test]
async fn a_keyring_request_made_while_no_reader_listens_is_answered_when_one_connects() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.send(general, "old").await;
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;

    // Carol asks for the keyring while the owner's device isn't reading;
    // then it closes without having seen the request.
    carol_peer.run_for(Duration::from_secs(2)).await;
    assert!(
        !carol_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "old"))
    );
    let state = owner_peer.engine.snapshot();
    owner_peer.socket.close(None).await.unwrap();
    drop(owner_peer);

    // Back later, the owner's device finds the request in the channel's
    // history and answers it while Carol is still waiting.
    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut owner_peer = Peer {
        rings: Default::default(),
        engine: Box::new(engine),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 0,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    let got = alongside(&mut owner_peer, carol_peer.text(general, "old")).await;
    assert!(got.history);
}

#[tokio::test]
async fn a_text_sent_as_a_control_message_is_not_shown() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;
    owner_peer.send(general, "said once").await;
    alongside(&mut owner_peer, carol_peer.text(general, "said once")).await;

    // The same sealed text again, marked as keyring traffic, which the
    // server takes from readers who may not send.
    let (mut raw, _) = Client::login(&server, &owner).await;
    let Reply::Messages(page) = raw
        .request(Request::GetHistory(pb::GetHistory {
            ids: vec![],
            pins: false,
            thread: 0,
            channel: general,
            before: 0,
            limit: 1,
            ..Default::default()
        }))
        .await
        .unwrap()
    else {
        panic!("no history")
    };
    let text = &page.messages[0];
    raw.request(Request::SendMessage(pb::SendMessage {
        payment: None,
        attach_secrets: vec![],
        pins: false,
        thread: 0,
        channel: general,
        epoch: text.epoch,
        envelope: text.envelope.clone(),
        control: true,
        send_id: vec![],
        attachments: vec![],
        wake: None,
        ..Default::default()
    }))
    .await
    .unwrap();
    owner_peer.send(general, "after").await;
    alongside(&mut owner_peer, carol_peer.text(general, "after")).await;
    assert!(
        !carol_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "said once"))
    );
    // Nor as history, to a member who joins later.
    let dave = Person::new();
    let mut dave_peer = Peer::of(&server, &dave, joining()).await;
    alongside(&mut owner_peer, dave_peer.text(general, "after")).await;
    let shown = dave_peer
        .events
        .iter()
        .filter(|e| matches!(e, Event::Message(m) if m.text == "said once"))
        .count();
    assert_eq!(shown, 1);
}

/// The owner adds a channel the server then hides from Bob; Bob is set up
/// in #general first.
async fn hidden_from_bob() -> (TestServer, Person, Peer, Peer, u64) {
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    bob_peer.double.hide_from = Some(bob_peer.engine.community().unwrap().head_sequence + 1);
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::CreateChannel(pb::CreateChannel {
                name: "plans".into(),
                ..Default::default()
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    owner_peer.channel_after("plans").await;
    (server, bob, owner_peer, bob_peer, general)
}

fn notices(peer: &Peer) -> Vec<&Notice> {
    peer.events
        .iter()
        .filter_map(|e| match e {
            Event::Notice(n) => Some(n),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_change_the_server_withholds_is_recovered_from_the_sender_and_given_back() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    // The owner's message carries the head that holds the new channel.
    owner_peer.send(general, "see the new channel").await;
    alongside(
        &mut owner_peer,
        bob_peer.text(general, "see the new channel"),
    )
    .await;
    alongside(&mut owner_peer, bob_peer.channel_after("plans")).await;
    assert!(bob_peer.double.relays >= 1);
    assert_eq!(notices(&bob_peer), Vec::<&Notice>::new());
}

#[tokio::test]
async fn a_server_that_refuses_a_withheld_change_back_stops_the_member_sending() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    bob_peer.double.refuse_relays = true;
    owner_peer.send(general, "see the new channel").await;
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::Notice(Notice::HidingChanges)),
    )
    .await;
    bob_peer
        .engine
        .send_text(general, "anyone there?", now_ms());
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| matches!(e, Event::Failed { channel: Some(c), .. } if *c == general)),
    )
    .await;
    assert!(
        bob_peer
            .engine
            .text_channels()
            .iter()
            .all(|(_, n)| n != "plans")
    );
}

#[tokio::test]
async fn a_message_whose_sender_cant_show_its_state_is_marked() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    // The owner's answer never reaches Bob.
    bob_peer.double.drop_control = true;
    owner_peer.send(general, "see the new channel").await;
    let text = alongside(
        &mut owner_peer,
        bob_peer.text(general, "see the new channel"),
    )
    .await;
    let marked = Event::Notice(Notice::InvalidState {
        channel: general,
        id: text.id,
    });
    alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)).await;
    assert_eq!(bob_peer.double.relays, 0);
}

/// Hands `peer`'s engine `entry` as if the server had announced it: a
/// member whose client gossips an entry the server never took.
fn announce(peer: &mut Peer, entry: &Signed) {
    let frame = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event {
            event: Some(pb::event::Event::EntryAppended(entry.clone())),
        })),
        space: 0,
    };
    peer.engine
        .receive(&frame.encode_to_vec(), now_ms())
        .unwrap();
}

fn create_channel(name: &str) -> Change {
    Change::CreateChannel(pb::CreateChannel {
        name: name.into(),
        ..Default::default()
    })
}

/// Bob, set up in #general beside the owner, against the honest server.
async fn with_bob() -> (TestServer, Person, Peer, Peer, u64) {
    let (server, owner, owner_peer, general) = set_up().await;
    bob_joins(server, owner, owner_peer, general).await
}

async fn with_bob_per_channel() -> (TestServer, Person, Peer, Peer, u64) {
    let (server, owner, owner_peer, general) = set_up_per_channel().await;
    bob_joins(server, owner, owner_peer, general).await
}

async fn bob_joins(
    server: TestServer,
    owner: Person,
    mut owner_peer: Peer,
    general: u64,
) -> (TestServer, Person, Peer, Peer, u64) {
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    (server, owner, owner_peer, bob_peer, general)
}

#[tokio::test]
async fn a_member_gossiping_a_change_dated_in_the_future_stops_no_one() {
    let (_server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let c = owner_peer.engine.community().unwrap().clone();
    let future = sign_entry(
        &owner.identity,
        c.head_sequence + 1,
        Some(c.head_hash),
        now_ms() / 1000 + 3_600,
        create_channel("later"),
    );
    announce(&mut owner_peer, &future);
    owner_peer.send(general, "hello").await;
    let text = alongside(&mut owner_peer, bob_peer.text(general, "hello")).await;
    let marked = Event::Notice(Notice::InvalidState {
        channel: general,
        id: text.id,
    });
    alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)).await;
    assert_eq!(bob_peer.double.relays, 0);
    bob_peer.send(general, "still here").await;
    alongside(&mut bob_peer, owner_peer.text(general, "still here")).await;
    assert!(!notices(&bob_peer).contains(&&Notice::HidingChanges));
}

#[tokio::test]
async fn a_sender_whose_chain_does_not_replay_is_asked_once_and_marked() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let c = owner_peer.engine.community().unwrap().clone();
    let now = now_ms() / 1000;
    let x1 = sign_entry(
        &owner.identity,
        c.head_sequence + 1,
        Some(c.head_hash),
        now,
        create_channel("x1"),
    );
    let x2 = sign_entry(
        &owner.identity,
        c.head_sequence + 2,
        Some(entry_hash(&x1)),
        now,
        create_channel("x2"),
    );
    announce(&mut owner_peer, &x1);
    announce(&mut owner_peer, &x2);
    // The server takes another entry at x1's place, and Bob follows it. The
    // owner, who would tell a server on another log no more, doesn't see it.
    owner_peer.double.hide_from = Some(c.head_sequence + 1);
    let mut admin = Client::login(&server, &owner).await.0;
    let y1 = admin.entry(&owner.identity, create_channel("y1")).await;
    admin.submit(y1).await.unwrap();
    alongside(&mut owner_peer, bob_peer.channel_after("y1")).await;
    owner_peer.engine.send_text(general, "hello", now_ms());
    let text = alongside(&mut owner_peer, bob_peer.text(general, "hello")).await;
    let marked = Event::Notice(Notice::InvalidState {
        channel: general,
        id: text.id,
    });
    alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
    assert_eq!(bob_peer.double.sent_control, 1);
}

/// A member names an entry of theirs that lists the owner's device, so that
/// Bob's app, hearing of it, gives it to the server, which must refuse it
/// without seeming to hide changes: Bob would stop sending.
#[tokio::test]
async fn a_members_app_giving_back_a_listing_the_server_refuses_goes_on_sending() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mallory = Person::new();
    let mut mallory_peer = Peer::of(&server, &mallory, joining()).await;
    alongside(&mut owner_peer, mallory_peer.ready(general)).await;
    bob_peer.run_for(Duration::from_secs(1)).await;
    let c = mallory_peer.engine.community().unwrap().clone();
    let document = document_listing(&mallory, &[&mallory.device, &owner.device], 2);
    let listing = sign_entry(
        &mallory.identity,
        c.head_sequence + 1,
        Some(c.head_hash),
        now_ms() / 1000,
        Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(document),
        }),
    );
    announce(&mut mallory_peer, &listing);
    let now = mallory_peer.clock();
    mallory_peer.engine.send_text(general, "hello", now);
    alongside(&mut mallory_peer, bob_peer.text(general, "hello")).await;
    alongside(&mut mallory_peer, bob_peer.run_for(Duration::from_secs(20))).await;
    assert!(bob_peer.double.relays >= 1, "never offered it");
    assert_eq!(notices(&bob_peer), Vec::<&Notice>::new());
    let mut admin = Client::login(&server, &owner).await.0;
    assert_eq!(admin.head().await.sequence, c.head_sequence);

    bob_peer.send(general, "still here").await;
    // The log goes on, and Bob's app with it.
    let entry = admin.entry(&owner.identity, create_channel("plans")).await;
    admin.submit(entry).await.unwrap();
    alongside(&mut owner_peer, bob_peer.channel_after("plans")).await;
    bob_peer.send(general, "and here").await;
}

/// A member names a key change of someone whose account here the operator
/// suspended, which only this server knows, so its refusal mustn't seem to
/// Bob's app, giving it back, to hide changes.
#[tokio::test]
async fn a_members_app_giving_back_a_suspended_persons_new_keys_goes_on_sending() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let ada = Person::new();
    let mut ada_peer = Peer::of(&server, &ada, joining()).await;
    alongside(&mut owner_peer, ada_peer.ready(general)).await;
    make_home_account(&server, &ada, "ada").await;
    moose_server::operator::suspend(&server.pool, "ada")
        .await
        .unwrap();
    let renewed = Person {
        recovery: RecoveryKey::parse(&ada.recovery.to_display()).unwrap(),
        ..Person::new()
    };
    let (from, to, at) = (ada.id(), renewed.id(), now_ms() / 1000);
    let statement = moose_core::identity::sign_rotation(&ada.recovery, from, to, at);
    let rotation = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(document_listing(&renewed, &[&renewed.device], 1)),
    });
    bob_peer.run_for(Duration::from_secs(1)).await;
    let c = bob_peer.engine.community().unwrap();
    let (next, before) = (c.head_sequence + 1, Some(c.head_hash));
    let entry = sign_entry(&renewed.identity, next, before, at, rotation);
    meddler.pass_on(&mut bob_peer, general, entry).await;
    bob_peer.run_for(Duration::from_secs(20)).await;
    assert_eq!(notices(&bob_peer), Vec::<&Notice>::new());

    bob_peer.send(general, "still here").await;
    // The log goes on without it, and Bob's app with the log.
    let mut admin = Client::login(&server, &owner).await.0;
    assert_eq!(admin.head().await.sequence, next - 1);
    let entry = admin.entry(&owner.identity, create_channel("plans")).await;
    admin.submit(entry).await.unwrap();
    alongside(&mut owner_peer, bob_peer.channel_after("plans")).await;
    bob_peer.send(general, "and here").await;
}

/// Nor does the refusal of what someone suspended signs since, whom the log
/// still lets make invites and roles and remove members.
#[tokio::test]
async fn a_members_app_giving_back_what_a_suspended_admin_signs_goes_on_sending() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let (ada, cy) = (Person::new(), Person::new());
    for person in [&ada, &cy] {
        let mut client = Client::login(&server, person).await.0;
        submitted(&mut client, person, join(person, b"welcome")).await;
    }
    let all = moose_core::permissions::Permissions::ADMINISTRATOR.0;
    let mut head = given_role(&mut admin, &owner, &ada, all).await;
    make_home_account(&server, &ada, "ada").await;
    moose_server::operator::suspend(&server.pool, "ada")
        .await
        .unwrap();
    let role = pb::CreateRole {
        name: "helpers".into(),
        ..Default::default()
    };
    let kick = pb::Kick {
        member: cy.id().to_vec(),
        ..Default::default()
    };
    for (case, change) in [
        ("invite", invite(b"more")),
        ("role", Change::CreateRole(role)),
        ("removal", Change::Kick(kick)),
    ] {
        println!("{case}");
        alongside(&mut owner_peer, bob_peer.at_head(head)).await;
        // Its commit takes in who can read the channel by now.
        alongside(&mut bob_peer, owner_peer.at_head(head)).await;
        owner_peer.send(general, "hello").await;
        bob_peer.double.relays = 0;
        // The owner's app may have a change of its own ordered in that place
        // meanwhile. An app signs its change again then, to come after it, or
        // says that it wasn't made; here nobody's app but this test signed it.
        loop {
            let c = bob_peer.engine.community().unwrap();
            let (next, before) = (c.head_sequence + 1, Some(c.head_hash));
            let entry = sign_entry(&ada.identity, next, before, now_ms() / 1000, change.clone());
            if meddler.passed_on(&mut bob_peer, general, entry).await {
                break;
            }
            // Bob's app goes on with what is there, and hears of nothing hidden.
            alongside(&mut owner_peer, bob_peer.at_head(next)).await;
            assert!(!notices(&bob_peer).contains(&&Notice::HidingChanges));
        }
        alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(5))).await;
        assert!(!notices(&bob_peer).contains(&&Notice::HidingChanges));
        // The owner's app may have ended what the suspended account could
        // still send meanwhile, which changes nothing else.
        let log = admin.entries().await.unwrap();
        let since = log.iter().skip(head as usize + 1);
        let mut changes = since.map(|e| pb::CommunityEntry::decode(&e.body[..]).unwrap().change);
        let renewed = Some(Change::SetCommunity(pb::SetCommunity::default()));
        assert!(changes.all(|change| change == renewed));
        bob_peer.send(general, case).await;
        // The log goes on without it, and Bob's app with the log.
        head = submitted(&mut admin, &owner, create_channel(case)).await;
        alongside(&mut owner_peer, bob_peer.channel_after(case)).await;
        bob_peer.send(general, "and on").await;
        assert!(!notices(&bob_peer).contains(&&Notice::HidingChanges));
    }
}

/// Entries that replay, but which an honest server refuses by rules of its
/// own, or as the member who passes them on can't vouch for them.
#[tokio::test]
async fn a_member_passing_on_what_only_the_server_refuses_stops_no_one() {
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    bob_peer.run_for(Duration::from_secs(1)).await;
    // Bob's word counts for nothing once his key is another, and the new key
    // is no member's yet.
    let renewed = Person {
        recovery: RecoveryKey::parse(&bob.recovery.to_display()).unwrap(),
        ..Person::new()
    };
    let (from, to, at) = (bob.id(), renewed.id(), now_ms() / 1000);
    let statement = moose_core::identity::sign_rotation(&bob.recovery, from, to, at);
    let new_keys = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(document_listing(&renewed, &[&renewed.device], 1)),
    });
    let hook = create_webhook(general, b"token");
    // An older server refuses the webhook for good, not for now.
    for (case, by, change, older) in [
        ("bots are off", &owner, hook.clone(), false),
        ("bots are off, on an older server", &owner, hook, true),
        ("new keys of who passes it on", &renewed, new_keys, false),
    ] {
        println!("{case}");
        bob_peer.double.refuse_relays = older;
        bob_peer.double.relays = 0;
        let c = bob_peer.engine.community().unwrap();
        let (at, before) = (c.head_sequence + 1, Some(c.head_hash));
        let entry = sign_entry(&by.identity, at, before, now_ms() / 1000, change);
        meddler.pass_on(&mut bob_peer, general, entry).await;
        assert!(bob_peer.double.relays >= 1, "never offered it");
        let settled = |e: &Event| {
            matches!(
                e,
                Event::Notice(Notice::InvalidState { .. } | Notice::HidingChanges)
            )
        };
        let told = bob_peer.until(settled).await;
        assert!(
            matches!(told, Event::Notice(Notice::InvalidState { .. })),
            "{told:?}"
        );
        bob_peer.send(general, case).await;
    }

    // A server that refuses someone else's removal is still caught.
    let kick = Change::Kick(pb::Kick {
        member: meddler.id.to_vec(),
        ..Default::default()
    });
    bob_peer.double.refuse_relays = true;
    bob_peer.double.relays = 0;
    let c = bob_peer.engine.community().unwrap();
    let (at, before) = (c.head_sequence + 1, Some(c.head_hash));
    let kick = sign_entry(&owner.identity, at, before, now_ms() / 1000, kick);
    meddler.pass_on(&mut bob_peer, general, kick).await;
    let hiding = |e: &Event| *e == Event::Notice(Notice::HidingChanges);
    bob_peer.until(hiding).await;
}

/// A server takes a member's removal from the hand of whoever it removes: one
/// that keeps it from them is caught by their own app.
#[tokio::test]
async fn a_server_that_refuses_a_members_own_removal_is_caught() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    bob_peer.run_for(Duration::from_secs(1)).await;
    let kick = Change::Kick(pb::Kick {
        member: bob_peer.engine.identity().to_vec(),
        ..Default::default()
    });
    bob_peer.double.refuse_relays = true;
    let c = bob_peer.engine.community().unwrap();
    let (at, before) = (c.head_sequence + 1, Some(c.head_hash));
    let kick = sign_entry(&owner.identity, at, before, now_ms() / 1000, kick);
    meddler.pass_on(&mut bob_peer, general, kick).await;
    let settled = |e: &Event| {
        matches!(
            e,
            Event::Notice(Notice::InvalidState { .. } | Notice::HidingChanges)
        )
    };
    let told = bob_peer.until(settled).await;
    assert_eq!(told, Event::Notice(Notice::HidingChanges));
}

/// Someone whose account here was deleted accepts the community they were
/// offered before, and a member passes that on: the server refuses it
/// without seeming to hide changes, or Bob would stop sending.
#[tokio::test]
async fn a_member_passing_on_a_handover_to_a_closed_account_stops_no_one() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut admin = Client::login(&server, &owner).await.0;
    let ada = Person::new();
    let mut ada_client = Client::login(&server, &ada).await.0;
    let entry = ada_client
        .entry(&ada.identity, join(&ada, b"welcome"))
        .await;
    ada_client.submit(entry).await.unwrap();
    let log = Community::replay(&admin.entries().await.unwrap()).unwrap();
    let offer = Change::SetCommunity(log.offer(&owner.recovery, &ada.id()).unwrap());
    let entry = admin.entry(&owner.identity, offer).await;
    admin.submit(entry).await.unwrap();
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let head = admin.head().await.sequence;
    alongside(&mut owner_peer, bob_peer.at_head(head)).await;
    sqlx::query("INSERT INTO closed_identities SELECT sha256($1)")
        .bind(ada.id().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();

    let from = owner.id().to_vec();
    let take_over = Change::TakeOver(pb::TakeOver { from });
    let entry = admin.entry(&ada.identity, take_over).await;
    bob_peer.double.relays = 0;
    meddler.pass_on(&mut bob_peer, general, entry).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(10))).await;
    assert!(!notices(&bob_peer).contains(&&Notice::HidingChanges));
    assert_eq!(admin.head().await.sequence, head);
    bob_peer.send(general, "still here").await;
    alongside(&mut bob_peer, owner_peer.text(general, "still here")).await;
}

#[tokio::test]
async fn a_failed_fetch_still_asks_the_sender() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    bob_peer.double.fail_entries = true;
    owner_peer.send(general, "see the new channel").await;
    alongside(&mut owner_peer, bob_peer.channel_after("plans")).await;
    assert!(bob_peer.double.relays >= 1);
}

#[tokio::test]
async fn a_server_failing_to_take_a_change_back_is_not_taken_for_hiding() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    bob_peer.double.refuse_relays = true;
    bob_peer.double.relay_code = Some(ErrorCode::Internal);
    bob_peer.double.refuse_first = Some(1);
    owner_peer.send(general, "see the new channel").await;
    // Tried again once the server recovers.
    alongside(&mut owner_peer, bob_peer.channel_after("plans")).await;
    assert_eq!(bob_peer.double.relays, 2);
    bob_peer.send(general, "still here").await;
    alongside(&mut bob_peer, owner_peer.text(general, "still here")).await;
    assert!(!notices(&bob_peer).contains(&&Notice::HidingChanges));
}

#[tokio::test]
async fn a_server_that_keeps_failing_to_take_a_change_back_is_taken_for_hiding() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    bob_peer.double.refuse_relays = true;
    bob_peer.double.relay_code = Some(ErrorCode::Internal);
    owner_peer.send(general, "see the new channel").await;
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::Notice(Notice::HidingChanges)),
    )
    .await;
    assert_eq!(bob_peer.double.relays, 4);
}

#[tokio::test]
async fn a_server_backdating_message_times_is_still_caught() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    bob_peer.double.refuse_relays = true;
    // The withheld entry looks dated ahead of the message's time.
    bob_peer.double.backdate_s = 400;
    owner_peer.send(general, "see the new channel").await;
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::Notice(Notice::HidingChanges)),
    )
    .await;
}

#[tokio::test]
async fn every_message_naming_a_head_no_one_shows_is_marked() {
    let (_server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    bob_peer.double.drop_control = true;
    let c = owner_peer.engine.community().unwrap().clone();
    let now = now_ms() / 1000;
    let x1 = sign_entry(
        &owner.identity,
        c.head_sequence + 1,
        Some(c.head_hash),
        now,
        create_channel("x1"),
    );
    let x2 = sign_entry(
        &owner.identity,
        c.head_sequence + 2,
        Some(entry_hash(&x1)),
        now,
        create_channel("x2"),
    );
    announce(&mut owner_peer, &x1);
    owner_peer.send(general, "first").await;
    announce(&mut owner_peer, &x2);
    owner_peer.send(general, "second").await;
    owner_peer.send(general, "third").await;
    for body in ["first", "second", "third"] {
        let text = alongside(&mut owner_peer, bob_peer.text(general, body)).await;
        let marked = Event::Notice(Notice::InvalidState {
            channel: general,
            id: text.id,
        });
        alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)).await;
    }
}

#[tokio::test]
async fn a_text_sent_while_a_server_failure_is_retried_goes_once_it_settles() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    bob_peer.double.refuse_relays = true;
    bob_peer.double.relay_code = Some(ErrorCode::Internal);
    bob_peer.double.refuse_first = Some(1);
    owner_peer.send(general, "see the new channel").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    alongside(&mut owner_peer, async {
        loop {
            assert!(tokio::time::Instant::now() < deadline, "never held");
            bob_peer.flush().await;
            if bob_peer.engine.sending_held() {
                break;
            }
            bob_peer.step(deadline).await;
        }
    })
    .await;
    bob_peer
        .engine
        .send_text(general, "sent while held", now_ms());
    alongside(&mut bob_peer, owner_peer.text(general, "sent while held")).await;
    assert!(
        bob_peer
            .engine
            .text_channels()
            .iter()
            .any(|(_, n)| n == "plans")
    );
}

#[tokio::test]
async fn a_change_the_server_took_at_that_place_first_is_followed_not_called_hiding() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let c = owner_peer.engine.community().unwrap().clone();
    bob_peer.double.hide_from = Some(c.head_sequence + 1);
    bob_peer.double.reveal_on_relay = true;
    let x1 = sign_entry(
        &owner.identity,
        c.head_sequence + 1,
        Some(c.head_hash),
        now_ms() / 1000,
        create_channel("x1"),
    );
    let x2 = sign_entry(
        &owner.identity,
        c.head_sequence + 2,
        Some(entry_hash(&x1)),
        now_ms() / 1000,
        create_channel("x2"),
    );
    announce(&mut owner_peer, &x1);
    announce(&mut owner_peer, &x2);
    // The server takes another change at x1's place; Bob sees it only
    // once he gives x1 back, and the owner, who would tell a server on
    // another log no more, not at all.
    owner_peer.double.hide_from = Some(c.head_sequence + 1);
    let mut admin = Client::login(&server, &owner).await.0;
    let y1 = admin.entry(&owner.identity, create_channel("y1")).await;
    admin.submit(y1).await.unwrap();
    owner_peer.engine.send_text(general, "hello", now_ms());
    let text = alongside(&mut owner_peer, bob_peer.text(general, "hello")).await;
    let marked = Event::Notice(Notice::InvalidState {
        channel: general,
        id: text.id,
    });
    alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)).await;
    assert_eq!(bob_peer.double.relays, 1);
    assert!(
        bob_peer
            .engine
            .text_channels()
            .iter()
            .any(|(_, n)| n == "y1")
    );
    assert!(!notices(&bob_peer).contains(&&Notice::HidingChanges));
}

#[tokio::test]
async fn a_sender_that_did_not_answer_is_not_waited_on_again() {
    let (_server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    bob_peer.double.drop_control = true;
    owner_peer.send(general, "first").await;
    let first = alongside(&mut owner_peer, bob_peer.text(general, "first")).await;
    let marked = Event::Notice(Notice::InvalidState {
        channel: general,
        id: first.id,
    });
    alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)).await;
    owner_peer.send(general, "second").await;
    let second = alongside(&mut owner_peer, bob_peer.text(general, "second")).await;
    let marked = Event::Notice(Notice::InvalidState {
        channel: general,
        id: second.id,
    });
    tokio::time::timeout(
        Duration::from_secs(5),
        alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)),
    )
    .await
    .expect("marked without waiting again");
}

#[tokio::test]
async fn a_sender_answers_the_same_request_again_on_a_new_connection() {
    let (server, _bob, mut owner_peer, mut bob_peer, general) = hidden_from_bob().await;
    let hidden = bob_peer.double.hide_from;
    bob_peer.double.drop_control = true;
    owner_peer.send(general, "first").await;
    let first = alongside(&mut owner_peer, bob_peer.text(general, "first")).await;
    let marked = Event::Notice(Notice::InvalidState {
        channel: general,
        id: first.id,
    });
    alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)).await;
    // Bob's next connection asks for the same entries.
    let state = bob_peer.engine.snapshot();
    bob_peer.socket.close(None).await.unwrap();
    drop(bob_peer);
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut bob_peer = Peer {
        rings: Default::default(),
        engine: Box::new(Engine::restore(&state, DOMAIN).unwrap()),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double {
            hide_from: hidden,
            ..Double::default()
        },
        clock_ahead_ms: 0,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    owner_peer.send(general, "second").await;
    alongside(&mut owner_peer, bob_peer.channel_after("plans")).await;
}

const HOUR_MS: u64 = 60 * 60 * 1000;

#[tokio::test]
async fn a_member_who_hears_from_no_moderator_for_a_day_is_warned() {
    let (server, _owner, mut owner_peer, mut bob_peer, _general) = with_bob().await;
    bob_peer.clock_ahead_ms = 25 * HOUR_MS;
    bob_peer.engine.tick(bob_peer.clock());
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::Notice(Notice::Trust(Trust::Warn))),
    )
    .await;
    assert!(
        !owner_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Notice(Notice::Trust(_))))
    );
    // A new connection shows it again at once.
    let state = bob_peer.engine.snapshot();
    bob_peer.socket.close(None).await.unwrap();
    drop(bob_peer);
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut bob_peer = Peer {
        rings: Default::default(),
        engine: Box::new(Engine::restore(&state, DOMAIN).unwrap()),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 25 * HOUR_MS,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::Notice(Notice::Trust(Trust::Warn))),
    )
    .await;
}

/// Stores on the server what `who` would attest `ahead_ms` from now of the
/// head `peer` holds, as it will have by then, and returns the event that
/// tells members of it.
async fn attested_later(server: &TestServer, who: &Person, peer: &Peer, ahead_ms: u64) -> Vec<u8> {
    let at = (now_ms() + ahead_ms) / 1000;
    let c = peer.engine.community().unwrap();
    let signed = moose_core::community::sign_attestation(&who.identity, c, at);
    let done = sqlx::query(
        "UPDATE attestations SET attestation = $2, created_at = $3 WHERE space = 0 AND signer = $1",
    )
    .bind(who.id().to_vec())
    .bind(signed.encode_to_vec())
    .bind(at as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    assert_eq!(done.rows_affected(), 1);
    let event = pb::event::Event::Attestation(pb::AttestationEvent {
        signer: who.id().to_vec(),
        attestation: Some(signed),
    });
    pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event { event: Some(event) })),
        space: 0,
    }
    .encode_to_vec()
}

#[tokio::test]
async fn a_moderators_later_attestation_keeps_a_member_trusted() {
    let (server, owner, mut owner_peer, mut bob_peer, _general) = with_bob().await;
    // The owner comes back most of a day later and attests.
    let attested = attested_later(&server, &owner, &owner_peer, 20 * HOUR_MS).await;
    let state = owner_peer.engine.snapshot();
    owner_peer.socket.close(None).await.unwrap();
    drop(owner_peer);
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut owner_peer = Peer {
        rings: Default::default(),
        engine: Box::new(Engine::restore(&state, DOMAIN).unwrap()),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 20 * HOUR_MS,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    // Bob, whose clock runs slow, hears it before his own reaches its time.
    bob_peer
        .engine
        .receive(&attested, bob_peer.clock())
        .unwrap();
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
    bob_peer.clock_ahead_ms = 26 * HOUR_MS;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
    assert!(
        !bob_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Notice(Notice::Trust(_))))
    );
    // Bob's next connection finds it among the stored attestations.
    let state = bob_peer.engine.snapshot();
    bob_peer.socket.close(None).await.unwrap();
    drop(bob_peer);
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut bob_peer = Peer {
        rings: Default::default(),
        engine: Box::new(Engine::restore(&state, DOMAIN).unwrap()),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 26 * HOUR_MS,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
    assert!(
        !bob_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Notice(Notice::Trust(_))))
    );
    // A day after that attestation, the warning comes.
    bob_peer.clock_ahead_ms = 45 * HOUR_MS;
    bob_peer.engine.tick(bob_peer.clock());
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::Notice(Notice::Trust(Trust::Warn))),
    )
    .await;
}

/// Closes `channel` to all but the owner and `who`.
async fn closed_to_all_but(admin: &mut Client, owner: &Person, channel: u64, who: &[&Person]) {
    use pb::set_overwrite::{Subject, Target};
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    let everyone = Subject::Role(moose_core::community::EVERYONE);
    let named = who.iter().map(|p| Subject::Member(p.id().to_vec()));
    let subjects = [(everyone, 0, view)].into_iter();
    for (subject, allow, deny) in subjects.chain(named.map(|s| (s, view, 0))) {
        let change = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(Target::Channel(channel)),
            subject: Some(subject),
            allow,
            deny,
        });
        submitted(admin, owner, change).await;
    }
}

const WEEK_AND_A_DAY_MS: u64 = 8 * 24 * HOUR_MS;

/// Ann and Bob in #general, closed to all but them and the owner, who was
/// last seen eight days before Bob's clock.
async fn left_for_a_week() -> (TestServer, Person, Peer, Peer, Peer, u64) {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let (ann, bob) = (Person::new(), Person::new());
    let mut ann_peer = Peer::of(&server, &ann, joining()).await;
    alongside(&mut owner_peer, ann_peer.ready(general)).await;
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let (mut admin, _) = Client::login(&server, &owner).await;
    closed_to_all_but(&mut admin, &owner, general, &[&ann, &bob]).await;
    owner_peer.send(general, "just us").await;
    alongside(&mut owner_peer, bob_peer.text(general, "just us")).await;
    alongside(&mut owner_peer, ann_peer.text(general, "just us")).await;
    bob_peer.clock_ahead_ms = WEEK_AND_A_DAY_MS;
    bob_peer.engine.tick(bob_peer.clock());
    let paused = |e: &Event| *e == Event::Notice(Notice::Trust(Trust::Paused));
    alongside(&mut owner_peer, bob_peer.until(paused)).await;
    (server, owner, owner_peer, ann_peer, bob_peer, general)
}

/// Runs both a second: `body` doesn't come.
async fn waits(owner_peer: &mut Peer, peer: &mut Peer, body: &str) {
    alongside(owner_peer, peer.run_for(Duration::from_secs(1))).await;
    let sent = |e: &Event| matches!(e, Event::Message(m) if m.text == body);
    let gone = |e: &Event| matches!(e, Event::Failed { .. });
    assert!(!peer.events.iter().any(|e| sent(e) || gone(e)), "{body}");
}

#[tokio::test]
async fn after_a_week_without_a_moderator_the_person_is_asked_once_in_private_channels() {
    let (server, _owner, mut owner_peer, _ann_peer, mut bob_peer, general) =
        left_for_a_week().await;
    let away = bob_peer.engine.owner_away(general).unwrap();
    assert!(away.asks && !away.waits && !away.holds, "{away:?}");
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "still there?", clock);
    waits(&mut owner_peer, &mut bob_peer, "still there?").await;
    let away = bob_peer.engine.owner_away(general).unwrap();
    assert!(away.holds);

    // An answer to a question asked before somebody was seen counts not.
    let engine = &mut bob_peer.engine;
    engine.answer_away(general, away.since - 1, true, clock);
    assert!(engine.owner_away(general).is_some());
    engine.answer_away(general, away.since, true, clock);
    assert_eq!(engine.owner_away(general), None);
    alongside(&mut owner_peer, bob_peer.text(general, "still there?")).await;
    // Nor is anything asked for the next, also once the app was closed.
    let state = bob_peer.engine.snapshot();
    let mut restored = Engine::restore(&state, DOMAIN).unwrap();
    restored.tick(bob_peer.clock());
    bob_peer.socket.close(None).await.unwrap();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    *bob_peer.engine = restored;
    bob_peer.socket = socket;
    bob_peer.events.clear();
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "anyone?", clock);
    alongside(&mut owner_peer, bob_peer.text(general, "anyone?")).await;

    // The answer holds for a week, and then it is asked once again.
    bob_peer.clock_ahead_ms += 6 * 24 * HOUR_MS;
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "day six", clock);
    alongside(&mut owner_peer, bob_peer.text(general, "day six")).await;
    bob_peer.clock_ahead_ms += 25 * HOUR_MS;
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "day eight", clock);
    waits(&mut owner_peer, &mut bob_peer, "day eight").await;
    let away = bob_peer.engine.owner_away(general).unwrap();
    assert!(away.holds && away.asks && !away.waits, "{away:?}");
    // The question stands while time passes, and its answer counts.
    let clock = clock + TEN_MINUTES_MS;
    (bob_peer.engine).answer_away(general, away.since, true, clock);
    alongside(&mut owner_peer, bob_peer.text(general, "day eight")).await;
}

#[tokio::test]
async fn what_waits_for_the_owner_goes_by_itself_once_they_were_there() {
    let (server, owner, mut owner_peer, _ann_peer, mut bob_peer, general) = left_for_a_week().await;
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "for later", clock);
    let away = bob_peer.engine.owner_away(general).unwrap();
    (bob_peer.engine).answer_away(general, away.since, false, clock);
    let away = bob_peer.engine.owner_away(general).unwrap();
    assert!(away.waits && away.holds, "{away:?}");
    waits(&mut owner_peer, &mut bob_peer, "for later").await;
    let there = attested_later(&server, &owner, &bob_peer, WEEK_AND_A_DAY_MS).await;
    bob_peer.engine.receive(&there, bob_peer.clock()).unwrap();
    alongside(&mut owner_peer, bob_peer.text(general, "for later")).await;
    assert_eq!(bob_peer.engine.owner_away(general), None);
}

#[tokio::test]
async fn nobody_is_asked_where_only_they_and_the_owner_read() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let bob = bob_peer.engine.identity();
    let (mut admin, _) = Client::login(&server, &owner).await;
    closed_to_all_but(&mut admin, &owner, general, &[]).await;
    let change = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(general)),
        subject: Some(pb::set_overwrite::Subject::Member(bob.to_vec())),
        allow: moose_core::permissions::Permissions::VIEW_CHANNEL.0,
        deny: 0,
    });
    submitted(&mut admin, &owner, change).await;
    owner_peer.send(general, "just us").await;
    alongside(&mut owner_peer, bob_peer.text(general, "just us")).await;
    bob_peer.clock_ahead_ms = WEEK_AND_A_DAY_MS;
    bob_peer.engine.tick(bob_peer.clock());
    let paused = |e: &Event| *e == Event::Notice(Notice::Trust(Trust::Paused));
    alongside(&mut owner_peer, bob_peer.until(paused)).await;
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "still there?", clock);
    alongside(&mut owner_peer, bob_peer.text(general, "still there?")).await;

    // Who chose never to send meanwhile is asked nothing, and sends nothing.
    bob_peer.engine.stop_while_away(true);
    bob_peer.engine.send_text(general, "never", clock);
    waits(&mut owner_peer, &mut bob_peer, "never").await;
    let away = bob_peer.engine.owner_away(general).unwrap();
    assert!(!away.asks);
    (bob_peer.engine).answer_away(general, away.since, true, clock);
    waits(&mut owner_peer, &mut bob_peer, "never").await;
    bob_peer.engine.stop_while_away(false);
    alongside(&mut owner_peer, bob_peer.text(general, "never")).await;
}

/// The owner lost their account, and one administrator is left: with nobody
/// else in charge what they write in private channels waits after a week,
/// and goes once two more they made moderators were there.
#[tokio::test]
async fn an_administrator_left_alone_makes_two_moderators_and_private_channels_go_on() {
    use moose_core::permissions::Permissions;
    let (server, owner, mut owner_peer, general) = set_up().await;
    let (ann, bob, cem) = (Person::new(), Person::new(), Person::new());
    let mut ann_peer = Peer::of(&server, &ann, joining()).await;
    alongside(&mut owner_peer, ann_peer.ready(general)).await;
    for person in [&bob, &cem] {
        let mut peer = Peer::of(&server, person, joining()).await;
        alongside(&mut owner_peer, peer.ready(general)).await;
    }
    let (mut admin, _) = Client::login(&server, &owner).await;
    given_role(&mut admin, &owner, &ann, Permissions::ADMINISTRATOR.0).await;
    closed_to_all_but(&mut admin, &owner, general, &[&bob]).await;
    let head = admin.head().await.sequence;
    alongside(&mut owner_peer, ann_peer.at_head(head)).await;
    drop(owner_peer);

    let week = WEEK_AND_A_DAY_MS;
    ann_peer.clock_ahead_ms = week;
    ann_peer.engine.tick(ann_peer.clock());
    ann_peer
        .until(|e| *e == Event::Notice(Notice::Trust(Trust::Paused)))
        .await;
    let (mut hers, _) = Client::login(&server, &ann).await;
    let fine = |e: &Event| *e == Event::Notice(Notice::Trust(Trust::Fine));
    for (person, enough) in [(&bob, false), (&cem, true)] {
        let kick = Permissions::KICK_MEMBERS.0;
        let head = given_role(&mut hers, &ann, person, kick).await;
        ann_peer.at_head(head).await;
        let there = attested_later(&server, person, &ann_peer, week).await;
        ann_peer.engine.receive(&there, ann_peer.clock()).unwrap();
        if enough {
            ann_peer.until(fine).await;
        } else {
            ann_peer.run_for(Duration::from_secs(1)).await;
            assert!(!ann_peer.events.iter().any(fine), "one was enough");
            ann_peer
                .engine
                .send_text(general, "still there?", ann_peer.clock());
            ann_peer.run_for(Duration::from_secs(1)).await;
            assert!(ann_peer.engine.owner_away(general).unwrap().holds);
        }
    }
    ann_peer.text(general, "still there?").await;
}

#[tokio::test]
async fn a_text_sent_again_from_a_state_saved_before_its_answer_is_stored_once() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    // The app saves the engine's state before sending what it queued; the
    // answer lands, and the page reloads from that save.
    bob_peer
        .engine
        .send_text(general, "only once", bob_peer.clock());
    let saved = bob_peer.engine.snapshot();
    let sent = alongside(&mut owner_peer, bob_peer.text(general, "only once")).await;
    alongside(&mut bob_peer, owner_peer.text(general, "only once")).await;
    bob_peer.socket.close(None).await.unwrap();
    drop(bob_peer);
    let restored = Engine::restore(&saved, DOMAIN).unwrap();
    let mut bob_peer = Peer::connect_engine(&server, restored, Double::default()).await;
    let again = alongside(&mut owner_peer, bob_peer.text(general, "only once")).await;
    assert_eq!(again.id, sent.id);

    // A text sent after it reaches the owner after any second copy would.
    bob_peer
        .engine
        .send_text(general, "after", bob_peer.clock());
    alongside(&mut bob_peer, owner_peer.text(general, "after")).await;
    let copies = owner_peer
        .events
        .iter()
        .filter(|e| matches!(e, Event::Message(m) if m.text == "only once"))
        .count();
    assert_eq!(copies, 0, "the owner was shown it again");
}

/// `peer` reconnects from its snapshot with its clock `ahead_ms` ahead and
/// the server double `double`.
async fn reconnect(server: &TestServer, peer: Peer, ahead_ms: u64, double: Double) -> Peer {
    let state = away(peer).await;
    opened_from(server, &state, ahead_ms, double).await
}

/// Closes `peer`'s connection, keeping what its device saved.
async fn away(mut peer: Peer) -> Vec<u8> {
    let state = peer.engine.snapshot();
    peer.socket.close(None).await.unwrap();
    state
}

/// The device that saved `state`, connected again.
async fn opened_from(server: &TestServer, state: &[u8], ahead_ms: u64, double: Double) -> Peer {
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    Peer {
        rings: Default::default(),
        engine: Box::new(Engine::restore(state, DOMAIN).unwrap()),
        socket,
        events: Vec::new(),
        claims: 0,
        double,
        clock_ahead_ms: ahead_ms,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    }
}

#[tokio::test]
async fn a_server_that_never_gives_the_stored_attestations_still_gets_the_warning() {
    let (server, _owner, mut owner_peer, bob_peer, _general) = with_bob().await;
    let mut bob_peer = reconnect(
        &server,
        bob_peer,
        25 * HOUR_MS,
        Double {
            ignore_attestations: true,
            ..Double::default()
        },
    )
    .await;
    let signed_in = |e: &Event| matches!(e, Event::SignedIn { .. });
    alongside(&mut owner_peer, bob_peer.until(signed_in)).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
    bob_peer.clock_ahead_ms += TEN_MINUTES_MS;
    bob_peer.engine.tick(bob_peer.clock());
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::Notice(Notice::Trust(Trust::Warn))),
    )
    .await;
}

#[tokio::test]
async fn a_moderator_back_after_a_day_is_not_warned_about_their_own_absence() {
    let (server, _owner, owner_peer, _bob_peer, _general) = with_bob().await;
    // The stored attestations hold only the owner's day-old one; the
    // owner's own new attestation answers it.
    let double = Double {
        keep_attestations: true,
        ..Double::default()
    };
    let mut owner_peer = reconnect(&server, owner_peer, 25 * HOUR_MS, double).await;
    owner_peer.run_for(Duration::from_secs(3)).await;
    assert!(
        !owner_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Notice(Notice::Trust(_)))),
        "{:?}",
        owner_peer.events
    );
}

/// Makes `channel` private to the owner and `member`.
async fn make_private(server: &TestServer, owner: &Person, channel: u64, member: PublicKey) {
    let (mut admin, _) = Client::login(server, owner).await;
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    for (subject, allow, deny) in [
        (
            pb::set_overwrite::Subject::Role(moose_core::community::EVERYONE),
            0,
            view,
        ),
        (pb::set_overwrite::Subject::Member(member.to_vec()), view, 0),
    ] {
        let change = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(subject),
            allow,
            deny,
        });
        let entry = admin.entry(&owner.identity, change).await;
        admin.submit(entry).await.unwrap();
    }
}

#[tokio::test]
async fn a_member_who_loses_view_while_online_says_nothing_and_reads_again_once_it_returns() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    owner_peer.send(general, "just us").await;
    alongside(&mut owner_peer, bob_peer.text(general, "just us")).await;
    // A second overwrite on Bob takes his view away.
    let (mut admin, _) = Client::login(&server, &owner).await;
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    let change = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(general)),
        subject: Some(pb::set_overwrite::Subject::Member(
            bob_peer.engine.identity().to_vec(),
        )),
        allow: 0,
        deny: view,
    });
    let entry = admin.entry(&owner.identity, change).await;
    let denied = admin.submit(entry).await.unwrap().sequence;
    // The owner sends once its log shows Bob gone, so its commit removes
    // him first.
    alongside(&mut bob_peer, owner_peer.at_head(denied)).await;
    alongside(&mut bob_peer, owner_peer.send(general, "without bob")).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
    let wrong: Vec<_> = bob_peer
        .events
        .iter()
        .filter(|e| match e {
            Event::Failed { .. } => true,
            Event::Message(m) => m.text == "without bob",
            _ => false,
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}");
    bob_peer.events.clear();
    // Given the view back, Bob reads again.
    let change = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(general)),
        subject: Some(pb::set_overwrite::Subject::Member(
            bob_peer.engine.identity().to_vec(),
        )),
        allow: view,
        deny: 0,
    });
    let entry = admin.entry(&owner.identity, change).await;
    admin.submit(entry).await.unwrap();
    alongside(&mut bob_peer, owner_peer.send(general, "welcome back")).await;
    alongside(&mut owner_peer, bob_peer.text(general, "welcome back")).await;
    // Re-added to the group, the channel is ready again and its history
    // loads afresh (a message can open just before, once the group is
    // joined).
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::ChannelReady { channel: general }),
    )
    .await;
}

#[tokio::test]
async fn a_text_sent_before_the_stored_attestations_load_waits_for_them() {
    let (server, owner, owner_peer, bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    // A week on, the owner is back and attests; Bob's app restarts and
    // sends at once.
    let week = 8 * 24 * HOUR_MS;
    attested_later(&server, &owner, &owner_peer, week).await;
    let mut owner_peer = reconnect(&server, owner_peer, week, Double::default()).await;
    owner_peer.run_for(Duration::from_secs(2)).await;
    let mut bob_peer = reconnect(&server, bob_peer, week, Double::default()).await;
    bob_peer
        .engine
        .send_text(general, "back again", bob_peer.clock());
    alongside(&mut bob_peer, owner_peer.text(general, "back again")).await;
    assert!(
        !bob_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Failed { .. }))
    );
}

#[tokio::test]
async fn a_text_sent_before_a_pause_is_known_waits_once_it_is() {
    let (server, owner, mut owner_peer, bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    // A week on with no moderator heard from, Bob's app restarts and
    // sends at once. The stored attestations take ten minutes, so the
    // channel is ready long before the pause is known.
    let mut bob_peer = reconnect(&server, bob_peer, WEEK_AND_A_DAY_MS, slow_to_say()).await;
    bob_peer.engine.stop_while_away(true);
    bob_peer
        .engine
        .send_text(general, "anyone?", bob_peer.clock());
    alongside(&mut owner_peer, bob_peer.until_held()).await;
    bob_peer.clock_ahead_ms += TEN_MINUTES_MS;
    bob_peer.engine.tick(bob_peer.clock());
    let paused = |e: &Event| *e == Event::Notice(Notice::Trust(Trust::Paused));
    alongside(&mut owner_peer, bob_peer.until(paused)).await;
    waits(&mut owner_peer, &mut bob_peer, "anyone?").await;
    // Not known yet isn't not seen: nobody is asked before it is known.
    assert_eq!(bob_peer.engine.owner_away(general), None);
    bob_peer.release_held().await;
    waits(&mut owner_peer, &mut bob_peer, "anyone?").await;
    assert!(bob_peer.engine.owner_away(general).unwrap().holds);
    assert!(
        !owner_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "anyone?"))
    );
}

const TEN_MINUTES_MS: u64 = 10 * 60 * 1000;

/// The app reads whether its person appears offline from their account, which
/// may take longer than writing something. With the clock standing still, a
/// text that waited for more than the server's answers would never go.
#[tokio::test]
async fn the_first_text_after_opening_goes_at_once_in_a_private_channel() {
    let (server, owner, mut owner_peer, bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    let mut bob_peer = reconnect(&server, bob_peer, 0, Double::default()).await;
    bob_peer.engine.use_statuses();
    let signed_in = |e: &Event| matches!(e, Event::SignedIn { .. });
    bob_peer.until(signed_in).await;
    let clock = bob_peer.clock();
    bob_peer.double.clock_stands_at = Some(clock);
    bob_peer.engine.send_text(general, "good morning", clock);
    alongside(&mut owner_peer, bob_peer.text(general, "good morning")).await;
}

#[tokio::test]
async fn the_first_text_after_opening_goes_at_once_in_a_group() {
    let (server, _owner, mut owner_peer, _, mut bob_peer, space, chat) = group_conversation().await;
    let group = bob_peer.in_space(space).snapshot();
    let mut bob_peer = reconnect(&server, bob_peer, 0, Double::default()).await;
    let signed_in = |e: &Event| matches!(e, Event::SignedIn { .. });
    bob_peer.until(signed_in).await;
    let mut group = Engine::restore(&group, DOMAIN).unwrap();
    group.use_statuses();
    let now = bob_peer.clock();
    bob_peer.double.clock_stands_at = Some(now);
    group.open_space(now);
    group.send_text(chat, "good morning", now);
    bob_peer.spaces.push(group);
    alongside(
        &mut owner_peer,
        bob_peer.text_in(space, chat, "good morning"),
    )
    .await;
}

/// A server that takes its time to say whom it saw.
fn slow_to_say() -> Double {
    Double {
        hold_attestations: true,
        ..Double::default()
    }
}

#[tokio::test]
async fn after_everybody_was_away_nobody_is_asked_while_a_slow_server_owes_who_was_seen() {
    let (server, owner, mut owner_peer, bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    // The owner is back before Bob, whose server is slow to say so.
    attested_later(&server, &owner, &owner_peer, WEEK_AND_A_DAY_MS).await;
    let mut bob_peer = reconnect(&server, bob_peer, WEEK_AND_A_DAY_MS, slow_to_say()).await;
    alongside(&mut owner_peer, bob_peer.until_held()).await;
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "back again", clock);
    bob_peer.clock_ahead_ms += TEN_MINUTES_MS;
    bob_peer.engine.tick(bob_peer.clock());
    waits(&mut owner_peer, &mut bob_peer, "back again").await;
    assert_eq!(bob_peer.engine.owner_away(general), None);
    // The person sees what it waits for.
    assert!(bob_peer.engine.awaits_server(general));
    bob_peer.release_held().await;
    alongside(&mut owner_peer, bob_peer.text(general, "back again")).await;
    assert_eq!(bob_peer.engine.owner_away(general), None);
    assert!(!bob_peer.engine.awaits_server(general));
}

#[tokio::test]
async fn a_text_a_slow_server_holds_up_says_so_after_a_while_and_can_be_taken_back() {
    let (server, owner, mut owner_peer, bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    let mut bob_peer = reconnect(&server, bob_peer, 0, slow_to_say()).await;
    alongside(&mut owner_peer, bob_peer.until_held()).await;
    let send = |peer: &mut Peer, text: &str| {
        let clock = peer.clock();
        peer.engine.send_text(general, text, clock);
        let queued = peer.engine.queued();
        queued.iter().find(|u| u.text.body == text).unwrap().send_id
    };
    let taken = send(&mut bob_peer, "never mind");
    send(&mut bob_peer, "this one");
    assert!(!bob_peer.engine.awaits_server(general));
    bob_peer.clock_ahead_ms += 11_000;
    bob_peer.engine.tick(bob_peer.clock());
    assert!(bob_peer.engine.awaits_server(general));
    assert!(bob_peer.engine.take_back(&taken).is_some());
    assert!(bob_peer.engine.take_back(&taken).is_none());
    bob_peer.release_held().await;
    alongside(&mut owner_peer, bob_peer.text(general, "this one")).await;
    let run = owner_peer.run_for(Duration::from_secs(2));
    alongside(&mut bob_peer, run).await;
    let came = |e: &Event| matches!(e, Event::Message(m) if m.text == "never mind");
    assert!(!owner_peer.events.iter().any(came));
    assert!(!bob_peer.engine.awaits_server(general));
}

/// An error isn't an answer: the server is asked again until it gives one.
#[tokio::test]
async fn a_server_that_fails_to_say_who_was_seen_is_asked_again_and_nobody_else_is() {
    let (server, owner, mut owner_peer, bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    attested_later(&server, &owner, &owner_peer, WEEK_AND_A_DAY_MS).await;
    let failing = Double {
        fail_attestations: 2,
        ..Double::default()
    };
    let mut bob_peer = reconnect(&server, bob_peer, WEEK_AND_A_DAY_MS, failing).await;
    let signed_in = |e: &Event| matches!(e, Event::SignedIn { .. });
    bob_peer.until(signed_in).await;
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "back again", clock);
    waits(&mut owner_peer, &mut bob_peer, "back again").await;
    assert_eq!(bob_peer.engine.owner_away(general), None);
    alongside(&mut owner_peer, bob_peer.text(general, "back again")).await;
    assert_eq!(bob_peer.double.fail_attestations, 0);
}

/// A laptop wakes after more than a week, and its connection seems alive.
#[tokio::test]
async fn after_a_long_sleep_nobody_is_asked_before_the_server_answered_anew() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(1))).await;
    attested_later(&server, &owner, &owner_peer, WEEK_AND_A_DAY_MS).await;
    bob_peer.double.hold_attestations = true;
    bob_peer.clock_ahead_ms = WEEK_AND_A_DAY_MS;
    let clock = bob_peer.clock();
    bob_peer.engine.send_text(general, "just woke", clock);
    assert_eq!(bob_peer.engine.owner_away(general), None);
    waits(&mut owner_peer, &mut bob_peer, "just woke").await;
    assert_eq!(bob_peer.engine.owner_away(general), None);
    let paused = |e: &Event| matches!(e, Event::Notice(Notice::Trust(_)));
    assert!(!bob_peer.events.iter().any(paused));
    bob_peer.release_held().await;
    alongside(&mut owner_peer, bob_peer.text(general, "just woke")).await;
}

#[tokio::test]
async fn the_owner_back_after_a_week_is_asked_nothing_and_sends_at_once() {
    let (server, owner, owner_peer, mut bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    let mut owner_peer = reconnect(&server, owner_peer, WEEK_AND_A_DAY_MS, slow_to_say()).await;
    alongside(&mut bob_peer, owner_peer.until_held()).await;
    let clock = owner_peer.clock();
    owner_peer.engine.send_text(general, "I'm back", clock);
    assert_eq!(owner_peer.engine.owner_away(general), None);
    alongside(&mut bob_peer, owner_peer.text(general, "I'm back")).await;
    owner_peer.clock_ahead_ms += TEN_MINUTES_MS;
    owner_peer.engine.tick(owner_peer.clock());
    let clock = owner_peer.clock();
    owner_peer.engine.send_text(general, "still here", clock);
    assert_eq!(owner_peer.engine.owner_away(general), None);
    alongside(&mut bob_peer, owner_peer.text(general, "still here")).await;
    let warned = |e: &Event| matches!(e, Event::Notice(Notice::Trust(_)));
    assert!(!owner_peer.events.iter().any(warned));
}

#[tokio::test]
async fn a_text_sent_in_a_group_before_a_pause_is_known_waits_too() {
    let (server, _owner, mut owner_peer, _, mut bob_peer, space, chat) = group_conversation().await;
    let group = bob_peer.in_space(space).snapshot();
    let mut bob_peer = reconnect(&server, bob_peer, WEEK_AND_A_DAY_MS, slow_to_say()).await;
    let signed_in = |e: &Event| matches!(e, Event::SignedIn { .. });
    bob_peer.until(signed_in).await;
    let mut group = Engine::restore(&group, DOMAIN).unwrap();
    group.stop_while_away(true);
    group.open_space(bob_peer.clock());
    let now = bob_peer.clock();
    group.send_text(chat, "anyone?", now);
    bob_peer.spaces.push(group);
    let run = bob_peer.run_for(Duration::from_secs(3));
    alongside(&mut owner_peer, run).await;
    bob_peer.clock_ahead_ms += TEN_MINUTES_MS;
    let now = bob_peer.clock();
    bob_peer.in_space(space).tick(now);
    let paused = |e: &Event| *e == Event::Notice(Notice::Trust(Trust::Paused));
    alongside(&mut owner_peer, bob_peer.until_in(space, paused)).await;
    assert_eq!(bob_peer.in_space(space).owner_away(chat), None);
    bob_peer.release_held().await;
    alongside(&mut bob_peer, owner_peer.run_for(Duration::from_secs(2))).await;
    let came = |(_, e): &(u64, Event)| matches!(e, Event::Message(m) if m.text == "anyone?");
    assert!(!owner_peer.space_events.iter().any(came));
    assert!(bob_peer.in_space(space).owner_away(chat).unwrap().holds);
}

/// The epoch of `channel`'s group on the server.
async fn group_epoch(client: &mut Client, channel: u64) -> u64 {
    let Ok(Reply::Commits(page)) = client
        .request(Request::GetCommits(pb::GetCommits {
            group: 0,
            channel,
            from_epoch: 0,
            limit: 0,
        }))
        .await
    else {
        panic!("no commits")
    };
    page.epoch
}

/// Orders a commit to `channel`'s group at its current epoch that no
/// member can process: made by the owner's device in a group of its own
/// that only shares the channel group's id. Returns that epoch.
async fn wedge(server: &TestServer, owner: &Person, channel: u64) -> u64 {
    wedge_group(server, owner, channel, 0).await
}

/// As [`wedge`], for the shared group named `group` that carries
/// `channel` (0: the channel's own group).
async fn wedge_group(server: &TestServer, owner: &Person, channel: u64, group: u64) -> u64 {
    use moose_e2ee::encryption::{Device, Readers};
    let (mut client, _) = Client::login(server, owner).await;
    let epoch = group_epoch(&mut client, channel).await;
    let entries = client.entries().await.unwrap();
    let community = Community::replay(&entries).unwrap();
    let readers = Readers::of_channel(&community, channel, &|_| None);
    let me = Device::new(
        SigningKey::from_seed(&owner.device.to_seed()),
        issue_device_certificate(&owner.identity, owner.device.public(), "Laptop", 1),
    )
    .unwrap();
    let mut fake = if group == 0 {
        me.create_group(channel, 0, readers.head).unwrap()
    } else {
        me.create_shared_group(group, 0, readers.head).unwrap()
    };
    let commit = loop {
        let commit = me
            .reconcile(&mut fake, &readers, &|_| None, true)
            .unwrap()
            .unwrap();
        if fake.epoch() == epoch {
            break commit.commit;
        }
        fake.merge_own_commit(&me).unwrap();
    };
    let reply = client
        .request(Request::SubmitCommit(pb::SubmitCommit {
            unreadable_at: None,
            group,
            channel,
            epoch,
            commit,
            welcome: vec![],
            tree: vec![],
            head_sequence: readers.head.sequence,
        }))
        .await;
    assert!(matches!(reply, Ok(Reply::CommitAccepted(_))), "{reply:?}");
    epoch
}

#[tokio::test]
async fn a_channel_wedged_by_a_commit_no_device_accepts_goes_on_in_a_new_group() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.send(general, "before").await;
    alongside(&mut owner_peer, bob_peer.text(general, "before")).await;
    let wedged = wedge(&server, &owner, general).await;
    // Both devices refuse it; one replaces the group and the other joins
    // that group rather than replacing it again.
    alongside(&mut bob_peer, owner_peer.send(general, "after")).await;
    alongside(&mut owner_peer, bob_peer.text(general, "after")).await;
    bob_peer.send(general, "and back").await;
    alongside(&mut bob_peer, owner_peer.text(general, "and back")).await;
    let (mut admin, _) = Client::login(&server, &owner).await;
    assert_eq!(group_epoch(&mut admin, general).await, wedged + 2);
    for peer in [&owner_peer, &bob_peer] {
        let failed: Vec<_> = peer
            .events
            .iter()
            .filter(|e| matches!(e, Event::Failed { .. }))
            .collect();
        assert!(failed.is_empty(), "{failed:?}");
    }
    // Restarted, each still reads what was said before, under the old
    // group's keys (no keyring reaches them): the device that replaced the
    // group and the one that joined the new one.
    let keyless = || Double {
        drop_control: true,
        ..Double::default()
    };
    let mut bob_peer = reconnect(&server, bob_peer, 0, keyless()).await;
    alongside(&mut owner_peer, bob_peer.text(general, "before")).await;
    let mut owner_peer = reconnect(&server, owner_peer, 0, keyless()).await;
    alongside(&mut bob_peer, owner_peer.text(general, "before")).await;
}

#[tokio::test]
async fn a_group_saved_while_its_replacement_is_unordered_is_restored_as_saved() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    // Bob's device was added by a commit without an update path, so the
    // group's head is past its context's.
    owner_peer.send(general, "before").await;
    alongside(&mut owner_peer, bob_peer.text(general, "before")).await;
    wedge(&server, &owner, general).await;
    owner_peer.double.hold_commits = true;
    owner_peer.until_held().await;
    let state = owner_peer.engine.snapshot();
    let saved = |state: &[u8]| pb::ClientState::decode(state).unwrap().saved_groups;
    assert!(saved(&state).iter().any(|g| g.has_previous));
    let restored = Engine::restore(&state, DOMAIN).unwrap();
    assert_eq!(saved(&restored.snapshot()), saved(&state));
}

#[tokio::test]
async fn a_replacing_group_that_admits_no_one_is_replaced_in_turn() {
    use moose_e2ee::encryption::{Device, Readers};
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.send(general, "before").await;
    alongside(&mut owner_peer, bob_peer.text(general, "before")).await;
    // The owner's device starts a group of its own at the channel's
    // epoch, adding no one.
    let (mut client, _) = Client::login(&server, &owner).await;
    let epoch = group_epoch(&mut client, general).await;
    let entries = client.entries().await.unwrap();
    let community = Community::replay(&entries).unwrap();
    let readers = Readers::of_channel(&community, general, &|_| None);
    let me = Device::new(
        SigningKey::from_seed(&owner.device.to_seed()),
        issue_device_certificate(&owner.identity, owner.device.public(), "Laptop", 1),
    )
    .unwrap();
    let mut alone = me.create_group(general, epoch, readers.head).unwrap();
    let commit = me
        .reconcile(&mut alone, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    assert!(commit.welcome.is_none());
    let reply = client
        .request(Request::SubmitCommit(pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel: general,
            epoch,
            commit: commit.commit,
            welcome: vec![],
            tree: vec![],
            head_sequence: readers.head.sequence,
        }))
        .await;
    assert!(matches!(reply, Ok(Reply::CommitAccepted(_))), "{reply:?}");
    alongside(&mut bob_peer, owner_peer.send(general, "after")).await;
    alongside(&mut owner_peer, bob_peer.text(general, "after")).await;
}

#[tokio::test]
async fn a_member_removed_and_added_back_while_away_catches_up_past_both() {
    let (server, owner, mut owner_peer, bob_peer, general) = with_bob().await;
    make_private(&server, &owner, general, bob_peer.engine.identity()).await;
    owner_peer.send(general, "just us").await;
    let bob = bob_peer.engine.identity();
    let state = bob_peer.engine.snapshot();
    drop(bob_peer);
    // While Bob is away, his view goes and comes back, each change
    // committed by the owner.
    let (mut admin, _) = Client::login(&server, &owner).await;
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    for (allow, deny, text) in [(0, view, "without bob"), (view, 0, "bob again")] {
        let change = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(general)),
            subject: Some(pb::set_overwrite::Subject::Member(bob.to_vec())),
            allow,
            deny,
        });
        let entry = admin.entry(&owner.identity, change).await;
        admin.submit(entry).await.unwrap();
        owner_peer.send(general, text).await;
    }
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut bob_peer = Peer {
        rings: Default::default(),
        engine: Box::new(Engine::restore(&state, DOMAIN).unwrap()),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 0,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    alongside(&mut owner_peer, bob_peer.text(general, "bob again")).await;
}

/// How a member goes before coming back.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gone {
    Kicked,
    Banned,
    Left,
}

/// Takes `member` out of `space`, and leaves an invite `again` to return
/// by. Returns the sequence of the entry that took them out.
async fn take_out(
    server: &TestServer,
    owner: &Person,
    member: &Person,
    space: u64,
    gone: Gone,
) -> u64 {
    let id = member.id().to_vec();
    let (by, change) = match gone {
        Gone::Kicked => (
            owner,
            Change::Kick(pb::Kick {
                member: id.clone(),
                ..Default::default()
            }),
        ),
        Gone::Banned => (
            owner,
            Change::Ban(pb::Ban {
                member: id.clone(),
                ..Default::default()
            }),
        ),
        Gone::Left => (member, Change::Leave(pb::Leave {})),
    };
    let mut sequence = 0;
    let unban = (gone == Gone::Banned).then_some((owner, Change::Unban(pb::Unban { member: id })));
    let invited = (owner, invite_for(b"again", member));
    for (by, change) in [(by, change)].into_iter().chain(unban).chain([invited]) {
        let (mut client, _) = Client::login(server, by).await;
        if space != 0 {
            client.open_space(space).await.unwrap();
        }
        let entry = client.entry(&by.identity, change).await;
        let accepted = client.submit(entry).await.unwrap();
        if sequence == 0 {
            sequence = accepted.sequence;
        }
    }
    sequence
}

/// The log head `channel`'s group was last committed under.
async fn committed_head(server: &TestServer, space: u64, channel: u64) -> u64 {
    let head: i64 =
        sqlx::query_scalar("SELECT head_sequence FROM groups WHERE space = $1 AND channel = $2")
            .bind(space as i64)
            .bind(channel as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    head as u64
}

impl Peer {
    /// Sends `body` in `channel` of `space` (0: the community), and waits
    /// until it is shown here.
    async fn say_in(&mut self, space: u64, channel: u64, body: &str) {
        let now = self.clock();
        if space == 0 {
            self.engine.send_text(channel, body, now);
        } else {
            self.in_space(space).send_text(channel, body, now);
        }
        self.hear_in(space, channel, body).await;
    }

    async fn hear_in(&mut self, space: u64, channel: u64, body: &str) {
        if space == 0 {
            self.text(channel, body).await;
        } else {
            self.text_in(space, channel, body).await;
        }
    }

    fn heard(&self, body: &str) -> bool {
        self.events
            .iter()
            .chain(self.space_events.iter().map(|(_, e)| e))
            .any(|e| matches!(e, Event::Message(m) if m.text == body))
    }
}

/// Bob is taken out of a community (`space` 0) or a group and joins again
/// on the same device with new app state, as the app does, once the
/// members' group has dropped him (`committed`) or before. He then reads
/// and writes, and reads nothing sent while he was out.
async fn bob_comes_back(
    bob: Person,
    (server, owner, mut owner_peer, mut bob_peer): (TestServer, Person, Peer, Peer),
    (space, channel): (u64, u64),
    gone: Gone,
    committed: bool,
) {
    // New members see no history, so what he reads he reads as a member
    // of the group, and what he missed stays unread after he is back.
    let (mut admin, _) = Client::login(&server, &owner).await;
    if space != 0 {
        admin.open_space(space).await.unwrap();
    }
    let no_history = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_core::community::EVERYONE,
        )),
        allow: 0,
        deny: moose_core::permissions::Permissions::READ_MESSAGE_HISTORY.0,
    });
    let entry = admin.entry(&owner.identity, no_history).await;
    admin.submit(entry).await.unwrap();
    owner_peer.say_in(space, channel, "before").await;
    alongside(&mut owner_peer, bob_peer.hear_in(space, channel, "before")).await;

    let out = take_out(&server, &owner, &bob, space, gone).await;
    if committed {
        owner_peer.say_in(space, channel, "while out").await;
        bob_peer.run_for(Duration::from_secs(1)).await;
        assert!(!bob_peer.heard("while out"), "{gone:?}: read while out");
    }
    drop(bob_peer);
    assert_eq!(
        committed_head(&server, space, channel).await >= out,
        committed
    );

    let join = Intent::Join {
        invite_code: b"again".to_vec(),
    };
    let mut bob_peer = if space == 0 {
        Peer::of(&server, &bob, join).await
    } else {
        let mut peer = Peer::of(&server, &bob, Intent::SignIn).await;
        peer.open(&bob, space, join);
        peer
    };
    bob_peer.run_for(Duration::from_secs(1)).await;
    let engine = if space == 0 {
        &*bob_peer.engine
    } else {
        bob_peer.in_space(space)
    };
    assert!(engine.is_member());

    owner_peer.say_in(space, channel, "bob again").await;
    alongside(
        &mut owner_peer,
        bob_peer.hear_in(space, channel, "bob again"),
    )
    .await;
    alongside(&mut owner_peer, bob_peer.say_in(space, channel, "hello")).await;
    owner_peer.hear_in(space, channel, "hello").await;
    assert!(
        !bob_peer.heard("while out"),
        "{gone:?}: read once back what was sent while out"
    );
}

/// Every way out of a community, in each group mode, and of a group.
async fn bob_comes_back_every_way(committed: bool) {
    // Boxed: a debug build's futures are more than a test's stack holds.
    use moose_core::encryption::GroupMode;
    for mode in [GroupMode::Shared, GroupMode::PerChannel] {
        for gone in [Gone::Kicked, Gone::Banned, Gone::Left] {
            println!("community, {mode:?}, {gone:?}, committed: {committed}");
            let (server, owner, mut owner_peer, general) = set_up_in(mode).await;
            let bob = Person::new();
            let mut bob_peer = Peer::of(&server, &bob, joining()).await;
            alongside(&mut owner_peer, bob_peer.ready(general)).await;
            let set_up = (server, owner, owner_peer, bob_peer);
            Box::pin(bob_comes_back(bob, set_up, (0, general), gone, committed)).await;
        }
    }
    for gone in [Gone::Banned, Gone::Left] {
        println!("group, {gone:?}, committed: {committed}");
        let bob = Person::new();
        let (server, owner, owner_peer, _, bob_peer, space, chat) =
            group_conversation_with(&bob).await;
        let set_up = (server, owner, owner_peer, bob_peer);
        Box::pin(bob_comes_back(bob, set_up, (space, chat), gone, committed)).await;
    }
}

#[tokio::test]
async fn a_member_back_with_new_app_state_reads_and_writes_again() {
    bob_comes_back_every_way(true).await;
}

#[tokio::test]
async fn a_member_back_with_new_app_state_before_the_group_dropped_them_reads_and_writes_again() {
    bob_comes_back_every_way(false).await;
}

/// Bob's laptop joins again for both his devices; his phone, opened after
/// it with new app state, or running throughout, reads on too.
async fn bobs_phone_comes_back(committed: bool, running: bool) {
    println!("committed: {committed}, running: {running}");
    let (server, owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let phone_key = SigningKey::generate();
    let document = document_listing(&bob, &[&bob.device, &phone_key], 1);
    let laptop_keys = || keys_for(&bob, &bob.device, document.clone());
    let phone_keys = || keys_for(&bob, &phone_key, document.clone());
    let mut laptop = Peer::connect(&server, laptop_keys(), joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let mut phone = Peer::connect(&server, phone_keys(), Intent::SignIn).await;
    alongside(&mut owner_peer, phone.ready(general)).await;
    drop(laptop);

    take_out(&server, &owner, &bob, 0, Gone::Kicked).await;
    if committed {
        owner_peer.send(general, "while out").await;
    }
    phone.run_for(Duration::from_millis(500)).await;
    assert!(phone.engine.is_removed());
    assert!(!phone.heard("while out"));
    let phone = running.then_some(phone);

    let again = Intent::Join {
        invite_code: b"again".to_vec(),
    };
    let mut laptop = Peer::connect(&server, laptop_keys(), again).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let mut phone = phone;
    if let Some(phone) = &mut phone {
        // Its packages gone, it is added once it publishes others, for
        // which the server has it connect again. The owner, who hasn't
        // heard that it can, says something first.
        owner_peer.send(general, "laptop back").await;
        owner_peer.double.drop_group_behind = true;
        phone.run_through_closes(Duration::from_secs(1)).await;
    }
    owner_peer.send(general, "bob again").await;
    alongside(&mut owner_peer, laptop.text(general, "bob again")).await;
    let mut phone = match phone {
        Some(phone) => phone,
        None => Peer::connect(&server, phone_keys(), Intent::SignIn).await,
    };
    let got = alongside(
        &mut owner_peer,
        alongside(&mut laptop, phone.text(general, "bob again")),
    )
    .await;
    assert!(got.history);
    owner_peer.send(general, "both").await;
    alongside(&mut owner_peer, laptop.text(general, "both")).await;
    alongside(&mut owner_peer, phone.text(general, "both")).await;
    alongside(&mut owner_peer, phone.send(general, "from the phone")).await;
    assert!(!phone.heard("bob again"), "shown twice");
    assert!(!told_unopened(&phone), "{:?}", phone.events);
}

/// Whether `peer` was told that a message couldn't be opened.
fn told_unopened(peer: &Peer) -> bool {
    let told = |e: &Event| matches!(e, Event::Failed { message, .. } if message.contains("couldn't be opened"));
    peer.events.iter().any(told)
}

/// The owner says "meanwhile", in a thread if `reply`, while Bob's phone is
/// connected and waits to be added, with Read Message History denied unless
/// `history`. Whether the phone, once added, shows it, and whether it says
/// that a message couldn't be opened.
async fn said_while_a_phone_waits(history: bool, reply: bool) -> (bool, bool) {
    let (server, owner, mut owner_peer, general) = set_up().await;
    if !history {
        let (mut admin, _) = Client::login(&server, &owner).await;
        let deny = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(general)),
            subject: Some(pb::set_overwrite::Subject::Role(
                moose_core::community::EVERYONE,
            )),
            allow: 0,
            deny: moose_core::permissions::Permissions::READ_MESSAGE_HISTORY.0,
        });
        let entry = admin.entry(&owner.identity, deny).await;
        admin.submit(entry).await.unwrap();
    }
    let bob = Person::new();
    let phone_key = SigningKey::generate();
    let document = document_listing(&bob, &[&bob.device, &phone_key], 1);
    let laptop_keys = keys_for(&bob, &bob.device, document.clone());
    let mut laptop = Peer::connect(&server, laptop_keys, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    // The owner speaks before hearing that the phone can be added; the
    // laptop then adds it.
    let now = owner_peer.clock();
    owner_peer.engine.send_text(general, "before", now);
    let root = root_of(&owner_peer.text(general, "before").await);
    owner_peer.double.drop_group_behind = true;
    let phone_keys = keys_for(&bob, &phone_key, document);
    let mut phone = Peer::connect(&server, phone_keys, Intent::SignIn).await;
    phone.run_for(Duration::from_secs(1)).await;
    let (now, thread) = (owner_peer.clock(), reply.then_some(root));
    owner_peer
        .engine
        .send_placed(general, thread, "", "meanwhile", vec![], now);
    owner_peer.text(general, "meanwhile").await;
    alongside(&mut laptop, phone.ready(general)).await;
    if history {
        alongside(&mut laptop, phone.text(general, "meanwhile")).await;
    }
    alongside(&mut laptop, phone.run_for(Duration::from_secs(2))).await;
    (history || phone.heard("meanwhile"), told_unopened(&phone))
}

#[tokio::test]
async fn what_is_said_while_a_new_device_waits_to_be_added_is_read_once_it_is() {
    for reply in [false, true] {
        let seen = said_while_a_phone_waits(true, reply).await;
        assert_eq!(seen, (true, false), "reply: {reply}");
    }
}

#[tokio::test]
async fn what_a_device_that_waited_may_not_read_is_told_as_missed() {
    for reply in [false, true] {
        let seen = said_while_a_phone_waits(false, reply).await;
        assert_eq!(seen, (false, true), "reply: {reply}");
    }
}

#[tokio::test]
async fn a_member_back_by_one_device_reads_again_on_the_other_opened_later() {
    for committed in [true, false] {
        bobs_phone_comes_back(committed, false).await;
    }
}

#[tokio::test]
async fn a_member_back_by_one_device_reads_again_on_the_other_running_throughout() {
    for committed in [true, false] {
        bobs_phone_comes_back(committed, true).await;
    }
}

#[tokio::test]
async fn a_device_whose_packages_the_sweep_deleted_reads_again_once_its_member_is_back() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let phone_key = SigningKey::generate();
    let document = document_listing(&bob, &[&bob.device, &phone_key], 1);
    let laptop_keys = || keys_for(&bob, &bob.device, document.clone());
    let mut laptop = Peer::connect(&server, laptop_keys(), joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let phone_keys = keys_for(&bob, &phone_key, document.clone());
    let mut phone = Peer::connect(&server, phone_keys, Intent::SignIn).await;
    alongside(&mut owner_peer, phone.ready(general)).await;
    drop(laptop);

    take_out(&server, &owner, &bob, 0, Gone::Kicked).await;
    phone.run_for(Duration::from_millis(500)).await;
    assert!(phone.engine.is_removed());
    let sweep = server.app.delivery.expire(&server.app.community);
    sweep.await.unwrap();
    phone.run_through_closes(Duration::from_secs(1)).await;

    let again = Intent::Join {
        invite_code: b"again".to_vec(),
    };
    let mut laptop = Peer::connect(&server, laptop_keys(), again).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    alongside(&mut owner_peer, phone.ready(general)).await;
    owner_peer.send(general, "both again").await;
    alongside(&mut owner_peer, phone.text(general, "both again")).await;
    alongside(&mut owner_peer, phone.send(general, "from the phone")).await;
}

// -- A device no group holds ---------------------------------------------------

/// A member whose app does with the groups as it likes: raw requests, and
/// the core's MLS.
struct Meddler {
    id: PublicKey,
    raw: Client,
    device: moose_e2ee::encryption::Device,
    group: Option<moose_e2ee::encryption::Group>,
    /// Whether the groups it starts name an entry that never comes.
    under_nothing: bool,
}

impl Meddler {
    /// Joins by the invite, and is added by `beside`.
    async fn join(server: &TestServer, beside: &mut Peer, channel: u64) -> Self {
        let who = Person::new();
        let (mut raw, _) = Client::login(server, &who).await;
        let device = device(&who);
        let entry = raw.entry(&who.identity, join(&who, b"welcome")).await;
        let packages = pb::PublishKeyPackages {
            packages: vec![device.key_package().unwrap()],
            last_resort: device.last_resort_key_package().unwrap(),
        };
        raw.request(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(entry),
            key_packages: Some(packages),
            ..Default::default()
        }))
        .await
        .unwrap();
        beside.at_head(raw.head().await.sequence).await;
        beside.send(channel, "hello").await;
        let mut this = Self {
            id: who.id(),
            raw,
            device,
            group: None,
            under_nothing: false,
        };
        this.follow(channel).await;
        this
    }

    /// Has the change ordered, as soon as the server takes one more.
    async fn submit(&mut self, change: pb::SubmitCommit) {
        loop {
            let asked = Request::SubmitCommit(change.clone());
            let Err(refused) = self.raw.request(asked).await else {
                return;
            };
            assert!(refused.wait_ms > 0, "{refused:?}");
            tokio::time::sleep(Duration::from_millis(refused.wait_ms.into())).await;
        }
    }

    async fn commits(&mut self, channel: u64, from_epoch: u64) -> pb::Commits {
        let ask = pb::GetCommits {
            channel,
            from_epoch,
            ..Default::default()
        };
        let Ok(Reply::Commits(page)) = self.raw.request(Request::GetCommits(ask)).await else {
            panic!("no commits");
        };
        page
    }

    /// Brings its group to the server's epoch, joining it first if it is in
    /// none.
    async fn follow(&mut self, channel: u64) {
        let page = self.commits(channel, 0).await;
        if self.group.as_ref().is_some_and(|g| g.start() != page.start) {
            // Somebody started it again.
            self.group = None;
        }
        let entries = self.raw.entries().await.unwrap();
        let readers =
            |h: moose_core::encryption::Head| Ok(readers_at(&entries, channel, h.sequence));
        for c in page.commits {
            if let Some(group) = &mut self.group {
                if c.epoch == group.epoch() {
                    self.device
                        .process_commit(group, &c.commit, readers)
                        .unwrap();
                }
                continue;
            }
            let ask = pb::GetWelcome {
                channel,
                epoch: c.epoch,
                ..Default::default()
            };
            let Ok(Reply::Welcome(w)) = self.raw.request(Request::GetWelcome(ask)).await else {
                continue;
            };
            let hint = moose_e2ee::encryption::commit_head_hint(&c.commit);
            let shared = self
                .device
                .join_shared_at(&w.welcome, &w.tree, hint, readers);
            self.group = shared.ok();
        }
        assert!(self.group.is_some(), "never added");
    }

    /// Names `entry` in a text, and hands it over until `to`'s app gives it
    /// to the server.
    async fn pass_on(&mut self, to: &mut Peer, channel: u64, entry: Signed) {
        assert!(
            self.passed_on(to, channel, entry).await,
            "another change took its place"
        );
    }

    /// As [`Self::pass_on`]; false where the server ordered another change in
    /// the place of `entry`, which nobody can give it any more.
    async fn passed_on(&mut self, to: &mut Peer, channel: u64, entry: Signed) -> bool {
        self.follow(channel).await;
        let group = self.group.as_mut().unwrap();
        group.carry(channel, group.start(), group.start(), vec![]);
        let text = pb::content::Kind::Text(pb::Text {
            body: "see this".into(),
            ..Default::default()
        });
        let delivery = pb::content::Kind::EntriesDelivery(pb::EntriesDelivery {
            entries: vec![entry.clone()],
        });
        let place = pb::CommunityEntry::decode(&entry.body[..])
            .unwrap()
            .sequence;
        self.say(channel, text, Some(entry.clone())).await;
        for _ in 0..40 {
            to.run_for(Duration::from_millis(500)).await;
            if to.double.relays > 0 {
                return true;
            }
            let log = self.raw.entries().await.unwrap();
            if log.get(place as usize).is_some_and(|there| *there != entry) {
                return false;
            }
            self.say(channel, delivery.clone(), None).await;
        }
        panic!("never given back: {:?}", notices(to));
    }

    /// Again where somebody's app changed the group meanwhile.
    async fn say(&mut self, channel: u64, kind: pb::content::Kind, head: Option<Signed>) {
        let control = !matches!(kind, pb::content::Kind::Text(_));
        let content = pb::Content { kind: Some(kind) };
        loop {
            let group = self.group.as_ref().unwrap();
            let (content, head) = (content.clone(), head.clone());
            let sealed = self
                .device
                .seal_in(group, channel, content, head, now_ms() / 1000);
            let send = pb::SendMessage {
                channel,
                epoch: group.epoch(),
                envelope: sealed.unwrap(),
                send_id: Person::new().id().to_vec()[..16].to_vec(),
                control,
                ..Default::default()
            };
            let Err(refused) = self.raw.request(Request::SendMessage(send)).await else {
                return;
            };
            assert_eq!(refused.code(), ErrorCode::StaleEpoch, "{refused:?}");
            self.follow(channel).await;
        }
    }

    async fn claim(&mut self, device: PublicKey) -> Vec<u8> {
        let ask = pb::ClaimKeyPackage {
            device_key: device.to_vec(),
        };
        let Ok(Reply::KeyPackage(p)) = self.raw.request(Request::ClaimKeyPackage(ask)).await else {
            panic!("no package");
        };
        p.package
    }

    /// Adds the device of somebody who isn't a member.
    async fn let_in_a_stranger(&mut self, channel: u64) {
        self.follow(channel).await;
        let entries = self.raw.entries().await.unwrap();
        let mut readers = readers_at(&entries, channel, entries.len() as u64 - 1);
        let stranger = Person::new();
        let package = device(&stranger).key_package().unwrap();
        let (_, key) = moose_core::encryption::key_package_owner(&package).unwrap();
        readers.devices.insert(key, stranger.id());
        let mut group = self.group.take().unwrap();
        let packages = |d: &PublicKey| (*d == key).then(|| package.clone());
        let commit = self
            .device
            .reconcile(&mut group, &readers, &packages, false)
            .unwrap()
            .unwrap();
        let submit = pb::SubmitCommit {
            channel,
            epoch: group.epoch(),
            commit: commit.commit,
            head_sequence: readers.head.sequence,
            ..Default::default()
        };
        self.submit(submit).await;
        group.delete(&self.device).unwrap();
    }

    /// Joins the newest group that has a welcome for it.
    async fn join_again(&mut self, channel: u64) {
        let entries = self.raw.entries().await.unwrap();
        let readers =
            |h: moose_core::encryption::Head| Ok(readers_at(&entries, channel, h.sequence));
        for c in self.commits(channel, 0).await.commits.iter().rev() {
            let ask = pb::GetWelcome {
                channel,
                epoch: c.epoch,
                ..Default::default()
            };
            let Ok(Reply::Welcome(w)) = self.raw.request(Request::GetWelcome(ask)).await else {
                continue;
            };
            let hint = moose_e2ee::encryption::commit_head_hint(&c.commit);
            let joined = self
                .device
                .join_shared_at(&w.welcome, &w.tree, hint, readers);
            self.group = Some(joined.unwrap());
            return;
        }
        panic!("never added");
    }

    /// Takes `victim` out of the group and adds it again by `package`, in
    /// one commit, leaving the welcome out unless `welcome`.
    async fn renew(&mut self, channel: u64, victim: PublicKey, package: &[u8], welcome: bool) {
        self.follow(channel).await;
        let entries = self.raw.entries().await.unwrap();
        let readers = readers_at(&entries, channel, entries.len() as u64 - 1);
        let group = self.group.as_mut().unwrap();
        let epoch = group.epoch();
        let packages = |d: &PublicKey| (*d == victim).then(|| package.to_vec());
        let renewed = moose_e2ee::encryption::Renew {
            regardless: [victim].into(),
            ..Default::default()
        };
        let commit = self
            .device
            .reconcile_renewing(group, &readers, &renewed, &packages, false)
            .unwrap()
            .unwrap();
        group.merge_own_commit(&self.device).unwrap();
        let (sealed, tree) = match welcome {
            true => (commit.welcome.unwrap(), commit.tree.unwrap()),
            false => (vec![], vec![]),
        };
        let submit = pb::SubmitCommit {
            channel,
            epoch,
            commit: commit.commit,
            welcome: sealed,
            tree,
            head_sequence: readers.head.sequence,
            ..Default::default()
        };
        self.submit(submit).await;
    }

    /// Answers each request for keys stored in the channel (whose group is
    /// its own) and not in `answered` with a key made up for `step`, or if
    /// not `opens` with something that can't be opened.
    async fn mislead(
        &mut self,
        channel: u64,
        step: u64,
        opens: bool,
        answered: &mut std::collections::BTreeSet<u64>,
    ) {
        self.follow(channel).await;
        let entries = self.raw.entries().await.unwrap();
        let readers = readers_at(&entries, channel, entries.len() as u64 - 1);
        let ask = pb::GetHistory {
            channel,
            limit: 100,
            ..Default::default()
        };
        let Ok(Reply::Messages(page)) = self.raw.request(Request::GetHistory(ask)).await else {
            panic!("no history");
        };
        for m in page.messages.iter().filter(|m| m.control) {
            let group = self.group.as_mut().unwrap();
            let start = group.start();
            group.uncarry(channel);
            let key = moose_core::keys::random_bytes();
            let made_up = moose_e2ee::encryption::HeldKey::confirmed(step, key);
            group.carry(channel, start, start, vec![made_up]);
            let Ok(mut request) = group.open(&m.envelope) else {
                continue;
            };
            let Some(pb::content::Kind::KeyringRequest(asked)) = &mut request.content.kind else {
                continue;
            };
            if !answered.insert(m.id) {
                continue;
            }
            // It answers with what wasn't asked for.
            asked.epochs = vec![step];
            // Named as one whose keys aren't wanted, it stays silent.
            let Ok(mut answer) = self.device.answer_keyring(group, &request, &readers, 0) else {
                continue;
            };
            if let Some(pb::content::Kind::KeyringDelivery(d)) = &mut answer.kind
                && !opens
            {
                d.sealed_keyring = vec![7; 100];
            }
            let envelope = self
                .device
                .seal(group, answer, None, now_ms() / 1000)
                .unwrap();
            let send = pb::SendMessage {
                channel,
                epoch: group.epoch(),
                envelope,
                control: true,
                ..Default::default()
            };
            self.raw.request(Request::SendMessage(send)).await.unwrap();
        }
    }

    /// The requests and answers for keys stored in the channel, whose
    /// group is its own.
    async fn about_keys(
        &mut self,
        channel: u64,
    ) -> Vec<(pb::StoredMessage, moose_e2ee::encryption::Opened)> {
        self.follow(channel).await;
        let ask = pb::GetHistory {
            channel,
            limit: 100,
            ..Default::default()
        };
        let Ok(Reply::Messages(page)) = self.raw.request(Request::GetHistory(ask)).await else {
            panic!("no history");
        };
        let group = self.group.as_mut().unwrap();
        let start = group.start();
        group.uncarry(channel);
        group.carry(channel, start, start, vec![]);
        let controls = page.messages.into_iter().filter(|m| m.control);
        controls
            .filter_map(|m| group.open(&m.envelope).ok().map(|o| (m, o)))
            .collect()
    }

    async fn store(&mut self, channel: u64, envelope: Vec<u8>) {
        let send = pb::SendMessage {
            channel,
            epoch: self.group.as_ref().unwrap().epoch(),
            envelope,
            control: true,
            ..Default::default()
        };
        self.raw.request(Request::SendMessage(send)).await.unwrap();
    }

    /// Claims the group as if to start it again.
    async fn claim_restart(&mut self, group: u64) {
        let claim = pb::ClaimCommit {
            group,
            head_sequence: self.raw.head().await.sequence,
            restart_at: self.commits(group, 0).await.epoch,
        };
        let _ = self.raw.request(Request::ClaimCommit(claim)).await;
    }

    /// Makes a change to the group that no device can read.
    async fn spoil(&mut self, channel: u64) {
        self.follow(channel).await;
        let group = self.group.take().unwrap();
        let mut commit = vec![0, 1, 0, 2, 16];
        commit.extend(group.group_id());
        commit.extend((group.epoch() - group.start()).to_be_bytes());
        commit.extend([3, 0, 0, 0]);
        let submit = pb::SubmitCommit {
            channel,
            epoch: group.epoch(),
            commit,
            head_sequence: self.raw.head().await.sequence,
            ..Default::default()
        };
        self.submit(submit).await;
    }

    /// Starts the group anew with everybody, whom it welcomes without the
    /// keys above them in its tree.
    async fn replace_without_keys(&mut self, channel: u64) {
        (self.device.renews, self.device.withholds) = (true, true);
        self.replace_with(channel, |_| true).await;
        (self.device.renews, self.device.withholds) = (false, false);
    }

    /// Starts the group anew with those devices.
    async fn replace_with(&mut self, channel: u64, with: impl Fn(&PublicKey) -> bool) {
        let entries = self.raw.entries().await.unwrap();
        let readers = readers_at(&entries, channel, entries.len() as u64 - 1);
        let me = self.device.device_key();
        let mut packages = std::collections::BTreeMap::new();
        for device in readers.devices.keys().filter(|d| **d != me && with(d)) {
            packages.insert(*device, self.claim(*device).await);
        }
        self.replace_by(channel, &packages).await;
    }

    /// Starts the group anew without the `victims`, and lets them in by the
    /// welcome of another change than the one it has ordered.
    async fn mislead_into_a_group(&mut self, channel: u64, victims: &[PublicKey]) {
        self.group = None;
        let entries = self.raw.entries().await.unwrap();
        let readers = readers_at(&entries, channel, entries.len() as u64 - 1);
        let me = self.device.device_key();
        let mut packages = std::collections::BTreeMap::new();
        for device in readers.devices.keys().filter(|d| **d != me) {
            packages.insert(*device, self.claim(*device).await);
        }
        let epoch = self.commits(channel, 0).await.epoch;
        let mut group = (self.device)
            .create_group(channel, epoch, readers.head)
            .unwrap();
        let others = |d: &PublicKey| packages.get(d).filter(|_| !victims.contains(d)).cloned();
        let all = |d: &PublicKey| packages.get(d).cloned();
        let started = (self.device).reconcile(&mut group, &readers, &others, true);
        let started = started.unwrap().unwrap();
        // With no new keys in them the two would be the same.
        self.device.renews = true;
        group.merge_own_commit(&self.device).unwrap();
        let [ordered, other] = [(), ()].map(|()| {
            let adds = self.device.reconcile(&mut group, &readers, &all, false);
            group.discard_own_commit(&self.device).unwrap();
            adds.unwrap().unwrap()
        });
        self.device.renews = false;
        group.delete(&self.device).unwrap();
        for (epoch, commit, welcome) in [(epoch, &started, &started), (epoch + 1, &ordered, &other)]
        {
            let submit = pb::SubmitCommit {
                channel,
                epoch,
                commit: commit.commit.clone(),
                welcome: welcome.welcome.clone().unwrap(),
                tree: welcome.tree.clone().unwrap(),
                head_sequence: readers.head.sequence,
                ..Default::default()
            };
            self.submit(submit).await;
        }
    }

    /// Takes `victim` out of the group that stands, and adds it again by the
    /// welcome of another change than the one it has ordered.
    async fn put_apart(&mut self, channel: u64, victim: PublicKey) {
        let package = self.claim(victim).await;
        self.follow(channel).await;
        let entries = self.raw.entries().await.unwrap();
        let readers = readers_at(&entries, channel, entries.len() as u64 - 1);
        let packages = |d: &PublicKey| (*d == victim).then(|| package.clone());
        let renewed = moose_e2ee::encryption::Renew {
            regardless: [victim].into(),
            ..Default::default()
        };
        let group = self.group.as_mut().unwrap();
        self.device.renews = true;
        let [other, ordered] = [true, false].map(|discard| {
            let change =
                (self.device).reconcile_renewing(group, &readers, &renewed, &packages, false);
            if discard {
                group.discard_own_commit(&self.device).unwrap();
            }
            change.unwrap().unwrap()
        });
        self.device.renews = false;
        let submit = pb::SubmitCommit {
            channel,
            epoch: group.epoch(),
            commit: ordered.commit,
            welcome: other.welcome.unwrap(),
            tree: other.tree.unwrap(),
            head_sequence: readers.head.sequence,
            ..Default::default()
        };
        group.merge_own_commit(&self.device).unwrap();
        self.submit(submit).await;
    }

    /// Stores a text that nobody can open.
    async fn say_what_nobody_can_open(&mut self, channel: u64) {
        self.follow(channel).await;
        let group = self.group.as_mut().unwrap();
        group.uncarry(channel);
        group.carry(channel, group.start(), group.start(), vec![]);
        let content = pb::Content {
            kind: Some(pb::content::Kind::Text(pb::Text::default())),
        };
        let sealed = self
            .device
            .seal_in(group, channel, content, None, now_ms() / 1000);
        let mut envelope = sealed.unwrap();
        *envelope.last_mut().unwrap() ^= 1;
        let send = pb::SendMessage {
            channel,
            epoch: group.epoch(),
            envelope,
            send_id: Person::new().id().to_vec()[..16].to_vec(),
            ..Default::default()
        };
        self.raw.request(Request::SendMessage(send)).await.unwrap();
    }

    /// Starts the group anew with the devices of these packages.
    async fn replace_by(
        &mut self,
        channel: u64,
        packages: &std::collections::BTreeMap<PublicKey, Vec<u8>>,
    ) {
        self.group = None;
        let entries = self.raw.entries().await.unwrap();
        let mut readers = readers_at(&entries, channel, entries.len() as u64 - 1);
        let newest = readers.head.sequence;
        if self.under_nothing {
            readers.head.hash = [7; 32];
            readers.head.sequence += 1;
        }
        let epoch = self.commits(channel, 0).await.epoch;
        let mut group = (self.device)
            .create_group(channel, epoch, readers.head)
            .unwrap();
        let commit = (self.device)
            .reconcile(&mut group, &readers, &|d| packages.get(d).cloned(), true)
            .unwrap()
            .unwrap();
        group.delete(&self.device).unwrap();
        let submit = pb::SubmitCommit {
            channel,
            epoch,
            commit: commit.commit,
            welcome: commit.welcome.unwrap_or_default(),
            tree: commit.tree.unwrap_or_default(),
            head_sequence: newest,
            ..Default::default()
        };
        self.submit(submit).await;
    }

    /// Starts the group anew with everybody, under an entry that never comes.
    async fn replace_under_nothing(&mut self, channel: u64) {
        self.under_nothing = true;
        self.replace_with(channel, |_| true).await;
        self.under_nothing = false;
    }

    /// Replaces the group by one that no device can join.
    async fn replace_by_nothing(&mut self, channel: u64) {
        let epoch = self.commits(channel, 0).await.epoch;
        // The frame of a group's first commit, up to its empty content.
        let mut commit = vec![0, 1, 0, 2, 16];
        commit.extend(moose_core::encryption::group_id(channel, epoch));
        commit.extend(0u64.to_be_bytes());
        commit.extend([3, 0, 0, 0]);
        let submit = pb::SubmitCommit {
            channel,
            epoch,
            commit,
            head_sequence: self.raw.head().await.sequence,
            ..Default::default()
        };
        self.submit(submit).await;
    }
}

/// What `peer` was told keeps it out of `channel`, in order, and who was
/// named for taking it out, and for how many times.
fn told_of_place(peer: &Peer, channel: u64) -> (Vec<Place>, Vec<(PublicKey, usize)>) {
    let places = peer.events.iter().filter_map(|e| match e {
        Event::Place { channel: c, place } if *c == channel => Some(place.clone()),
        _ => None,
    });
    let named = peer.events.iter().filter_map(|e| match e {
        Event::TakenOut { by, times, .. } => Some((*by, *times)),
        _ => None,
    });
    (places.collect(), named.collect())
}

/// How often `peer` was told that it couldn't go on with a group.
fn told_broken(peer: &Peer) -> Vec<usize> {
    let told = peer.events.iter().filter_map(|e| match e {
        Event::Broken { times, .. } => Some(*times),
        _ => None,
    });
    told.collect()
}

/// Has the packages that devices make from now on say they were made two days
/// ago, as those of most devices are older than a day.
fn packages_of_two_days_ago() {
    moose_e2ee::encryption::spoiling::PACKAGES_MADE_AGO.set(2 * 86_400);
}

/// Also in a large group, where nothing else ends it.
#[tokio::test]
async fn everybody_is_told_of_changes_nobody_can_read() {
    packages_of_two_days_ago();
    for large in [false, true] {
        println!("large: {large}");
        let (server, _owner, mut owner_peer, bob_peer, general) = with_bob().await;
        if large {
            many_absent(&server).await;
        }
        let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
        // Their packages are there from before they connected.
        let mut owner_peer = reconnect(&server, owner_peer, 0, Double::default()).await;
        let mut bob_peer = reconnect(&server, bob_peer, 0, Double::default()).await;
        owner_peer.ready(general).await;
        bob_peer.ready(general).await;
        for round in 0..2 {
            assert!(told_broken(&owner_peer).is_empty());
            // A group nobody can join, and a change nobody can read.
            if round == 0 {
                meddler.replace_by_nothing(general).await;
            } else {
                meddler.follow(general).await;
                meddler.spoil(general).await;
            }
            let text = format!("round {round}");
            let now = bob_peer.clock();
            bob_peer.engine.send_text(general, &text, now);
            let mut secs = 0;
            while !owner_peer.heard(&text) {
                assert!(secs < 1_200, "still waiting");
                let more = if large { 20 } else { 2 };
                pass(&mut owner_peer, &mut bob_peer, more).await;
                secs += more;
            }
        }
        for peer in [&owner_peer, &bob_peer] {
            assert_eq!(told_broken(peer), [2]);
        }
        assert_eq!(told_of_place(&owner_peer, general).1, []);
    }
}

/// Such a group would work until somebody changes it who does nothing wrong.
#[tokio::test]
async fn a_group_that_gives_its_members_too_few_keys_is_replaced_and_everybody_told() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    for round in 0..2 {
        assert!(told_broken(&owner_peer).is_empty());
        meddler.replace_without_keys(general).await;
        let began = meddler.commits(general, 0).await.start;
        for (n, from) in [&mut owner_peer, &mut bob_peer].into_iter().enumerate() {
            let now = from.clock();
            let text = format!("round {round}, {n}");
            from.engine.send_text(general, &text, now);
        }
        let mut secs = 0;
        while !(owner_peer.heard(&format!("round {round}, 1"))
            && bob_peer.heard(&format!("round {round}, 0")))
        {
            assert!(secs < 120, "still waiting");
            pass(&mut owner_peer, &mut bob_peer, 2).await;
            secs += 2;
        }
        assert!(meddler.commits(general, 0).await.start > began);
    }
    for peer in [&owner_peer, &bob_peer] {
        assert_eq!(told_broken(peer), [2]);
    }
}

/// Its welcomes stay for what comes, as an honest one may be a moment early:
/// neither they nor asking for them again keep anybody out.
#[tokio::test]
async fn groups_under_an_entry_that_never_comes_are_replaced_and_asked_about_once() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    for round in 0..2 {
        let asked = [&owner_peer, &bob_peer].map(|p| p.double.welcomes);
        meddler.replace_under_nothing(general).await;
        let began = meddler.commits(general, 0).await.start;
        for (n, from) in [&mut owner_peer, &mut bob_peer].into_iter().enumerate() {
            let now = from.clock();
            let text = format!("round {round}, {n}");
            from.engine.send_text(general, &text, now);
        }
        let mut secs = 0;
        while !(owner_peer.heard(&format!("round {round}, 1"))
            && bob_peer.heard(&format!("round {round}, 0")))
        {
            assert!(secs < 120, "still waiting");
            pass(&mut owner_peer, &mut bob_peer, 2).await;
            secs += 2;
        }
        let asked = [
            owner_peer.double.welcomes - asked[0],
            bob_peer.double.welcomes - asked[1],
        ];
        println!("round {round}: heard after {secs} s, welcomes asked for: {asked:?}");
        // This one, and the one that lets it into the next.
        assert!(asked.iter().all(|n| *n <= 2), "{asked:?}");
        assert!(meddler.commits(general, 0).await.start > began);
    }
}

/// Whether or not they may remove members.
#[tokio::test]
async fn whoever_is_left_out_of_new_groups_is_told() {
    packages_of_two_days_ago();
    for owner_too in [false, true] {
        println!("the owner too: {owner_too}");
        let (server, _owner, mut owner_peer, bob_peer, general) = with_bob().await;
        let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
        // Their packages are there from before they connected.
        let mut owner_peer = reconnect(&server, owner_peer, 0, Double::default()).await;
        let mut bob_peer = reconnect(&server, bob_peer, 0, Double::default()).await;
        owner_peer.ready(general).await;
        bob_peer.ready(general).await;
        let spared = (!owner_too).then(|| owner_peer.engine.device_key());
        for round in 0..2 {
            assert!(told_broken(&bob_peer).is_empty());
            meddler.replace_with(general, |d| Some(*d) == spared).await;
            let text = format!("round {round}");
            let now = bob_peer.clock();
            bob_peer.engine.send_text(general, &text, now);
            let mut secs = 0;
            while !owner_peer.heard(&text) {
                assert!(secs < 120, "still waiting");
                pass(&mut owner_peer, &mut bob_peer, 2).await;
                secs += 2;
            }
        }
        // The owner may hear the text before Bob's app has seen what was done.
        let mut secs = 0;
        while told_broken(&bob_peer).is_empty() {
            assert!(secs < 120, "Bob is never told");
            pass(&mut owner_peer, &mut bob_peer, 1).await;
            secs += 1;
        }
        assert_eq!(told_broken(&bob_peer), [2]);
        let owners = told_broken(&owner_peer);
        assert_eq!(owners, [2][..usize::from(owner_too)]);
    }
}

/// It is let into a group that stands elsewhere than everybody else's, and
/// then can't read what honest people write and change: also where somebody is
/// heard there who was let in the same way.
#[tokio::test]
async fn whoever_is_let_in_by_a_wrong_welcome_reads_the_rest_later() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let mut meddlers = vec![];
    for _ in 0..2 {
        meddlers.push(Meddler::join(&server, &mut owner_peer, general).await);
        pass(&mut owner_peer, &mut bob_peer, 1).await;
    }
    let bob = bob_peer.engine.device_key();
    // Whether it is the owner's app or Bob's that can't go on turns on whose
    // lets the next person in.
    for round in 0..4 {
        let accomplice = round / 2 == 1;
        meddlers.rotate_left(1);
        let [meddler, other] = &mut meddlers[..] else {
            unreachable!()
        };
        let mut victims = vec![bob];
        victims.extend(accomplice.then(|| other.device.device_key()));
        meddler.mislead_into_a_group(general, &victims).await;
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        if accomplice {
            other.join_again(general).await;
            let group = other.group.as_mut().unwrap();
            group.carry(general, group.start(), group.start(), vec![]);
            let body = format!("all is well {round}");
            let text = pb::content::Kind::Text(pb::Text {
                body: body.clone(),
                ..Default::default()
            });
            other.say(general, text, None).await;
            let mut secs = 0;
            while !bob_peer.heard(&body) {
                assert!(secs < 20, "round {round}: he doesn't hear them");
                pass(&mut owner_peer, &mut bob_peer, 1).await;
                secs += 1;
            }
        }
        // What Bob can't read there he reads once he is where the others are.
        let early = format!("early {round}");
        let now = owner_peer.clock();
        owner_peer.engine.send_text(general, &early, now);
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        // Somebody joins, whom somebody honest lets in.
        let who = Person::new();
        let (mut raw, _) = Client::login(&server, &who).await;
        let device = device(&who);
        let entry = raw.entry(&who.identity, join(&who, b"welcome")).await;
        let packages = pb::PublishKeyPackages {
            packages: vec![device.key_package().unwrap()],
            last_resort: device.last_resort_key_package().unwrap(),
        };
        raw.request(Request::SubmitEntry(pb::SubmitEntry {
            entry: Some(entry),
            key_packages: Some(packages),
            ..Default::default()
        }))
        .await
        .unwrap();
        let text = format!("round {round}");
        let mut secs = 0;
        let now = owner_peer.clock();
        owner_peer.engine.send_text(general, &text, now);
        while !(bob_peer.heard(&text) && bob_peer.heard(&early)) {
            assert!(secs < 600, "still waiting");
            pass(&mut owner_peer, &mut bob_peer, 5).await;
            secs += 5;
        }
    }
    let told = [&owner_peer, &bob_peer].map(told_broken).concat();
    assert!(!told.is_empty(), "nobody was told");
}

/// Also in a group from before an update, of which the older app saved less;
/// and whatever else was stored that nobody can open.
#[tokio::test]
async fn what_somebody_put_apart_wrote_is_read_once_they_are_back() {
    // Asking for what was made up takes the requests saved up: the next comes
    // back within a quarter of an hour.
    for (updated, made_up, most) in [(false, 0, 180), (true, 0, 180), (false, 10, 1_000)] {
        println!("updated: {updated}, made up: {made_up}");
        let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
        let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        let owner = owner_peer.engine.device_key();
        for _ in 0..made_up {
            meddler.say_what_nobody_can_open(general).await;
            pass(&mut owner_peer, &mut bob_peer, 1).await;
            let package = meddler.claim(owner).await;
            meddler.renew(general, owner, &package, true).await;
            pass(&mut owner_peer, &mut bob_peer, 16 * 60).await;
        }
        meddler.put_apart(general, owner).await;
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        if updated {
            let ahead = bob_peer.clock_ahead_ms;
            let state = away(bob_peer).await;
            let mut state = pb::ClientState::decode(state.as_slice()).unwrap();
            assert!(!state.channel_stays.is_empty());
            state.channel_stays.clear();
            let state = state.encode_to_vec();
            bob_peer = opened_from(&server, &state, ahead, Double::default()).await;
            bob_peer.ready(general).await;
        }
        let now = owner_peer.clock();
        owner_peer.engine.send_text(general, "apart", now);
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        assert!(!bob_peer.heard("apart"));
        let package = meddler.claim(owner).await;
        meddler.renew(general, owner, &package, true).await;
        let mut secs = 0;
        while !bob_peer.heard("apart") {
            assert!(secs < most, "still unread");
            pass(&mut owner_peer, &mut bob_peer, 30).await;
            secs += 30;
        }
        println!("read after {secs} s");
    }
}

/// Whoever adds it does so by a package whose secrets are gone.
#[tokio::test]
async fn a_device_put_back_to_an_older_copy_is_told_too() {
    let (server, _owner, mut owner_peer, bob_peer, general) = with_bob().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let older = away(bob_peer).await;
    // It publishes new packages, which the older copy knows nothing of.
    let double = Double {
        hide_packages: true,
        ..Default::default()
    };
    let mut bob_peer = opened_from(&server, &older, 0, double).await;
    bob_peer.ready(general).await;
    let devices = [&owner_peer, &bob_peer].map(|p| p.engine.device_key());
    let mut packages = std::collections::BTreeMap::new();
    for device in devices {
        packages.insert(device, meddler.claim(device).await);
    }
    away(bob_peer).await;
    let mut bob_peer = opened_from(&server, &older, 0, Double::default()).await;
    bob_peer.ready(general).await;
    for round in 0..3 {
        meddler.replace_by(general, &packages).await;
        let text = format!("round {round}");
        let now = bob_peer.clock();
        bob_peer.engine.send_text(general, &text, now);
        let mut secs = 0;
        while !owner_peer.heard(&text) {
            assert!(secs < 120, "still waiting");
            pass(&mut owner_peer, &mut bob_peer, 2).await;
            secs += 2;
        }
    }
    assert_eq!(told_broken(&bob_peer), [2]);
}

/// Lets `secs` pass on each peer's clock, as both run on.
async fn pass(a: &mut Peer, b: &mut Peer, secs: u64) {
    a.clock_ahead_ms += secs * 1000;
    b.clock_ahead_ms += secs * 1000;
    let on = Duration::from_millis(1500);
    futures_util::future::join(a.run_for(on), b.run_for(on)).await;
}

#[tokio::test]
async fn a_device_a_member_took_out_is_back_within_seconds_and_is_heard() {
    for (shared, welcome) in [(true, true), (true, false), (false, true), (false, false)] {
        println!("shared: {shared}, welcome: {welcome}");
        let (server, _owner, mut owner_peer, mut bob_peer, general) = match shared {
            true => with_bob().await,
            false => with_bob_per_channel().await,
        };
        owner_peer.send(general, "before").await;
        let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
        let device = owner_peer.engine.device_key();
        // A package opens one welcome: the first renewal spends it.
        let package = meddler.claim(device).await;
        let before = owner_peer.double.commits;
        meddler.renew(general, device, &package, true).await;
        pass(&mut owner_peer, &mut bob_peer, 0).await;
        assert_eq!(
            owner_peer.double.commits, before,
            "a renewal it can read by"
        );
        assert_eq!(told_of_place(&owner_peer, general), (vec![], vec![]));
        meddler.renew(general, device, &package, welcome).await;
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        bob_peer.send(general, "while out").await;

        pass(&mut owner_peer, &mut bob_peer, 6).await;
        bob_peer.send(general, "after").await;
        alongside(&mut bob_peer, owner_peer.text(general, "after")).await;
        let missed = alongside(&mut bob_peer, owner_peer.text(general, "while out")).await;
        assert!(missed.history);
        alongside(&mut bob_peer, owner_peer.send(general, "back")).await;
        alongside(&mut owner_peer, bob_peer.text(general, "back")).await;
        // Out too shortly to say so; the second time, by whom.
        assert_eq!(
            told_of_place(&owner_peer, general),
            (vec![], vec![(meddler.id, 2)])
        );
        for peer in [&owner_peer, &bob_peer] {
            assert!(!told_unopened(peer), "{:?}", peer.events);
        }
    }
}

#[tokio::test]
async fn a_member_who_keeps_letting_strangers_into_a_group_is_named_and_lets_none_in() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    for times in 1..=2 {
        meddler.let_in_a_stranger(general).await;
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        let body = format!("after {times}");
        alongside(&mut bob_peer, owner_peer.send(general, &body)).await;
        alongside(&mut owner_peer, bob_peer.text(general, &body)).await;
        for peer in [&mut owner_peer, &mut bob_peer] {
            // Told once in step, which may be after the first text is read.
            let named = |p: &Peer| told_of_place(p, general).1;
            for _ in 0..50 {
                if named(peer).len() == times - 1 {
                    break;
                }
                peer.run_for(Duration::from_millis(100)).await;
            }
            assert_eq!(named(peer), [(meddler.id, 2)][..times - 1]);
        }
        meddler.join_again(general).await;
    }
}

/// The first evening of a new community: whoever founded it is away, and one
/// member, who manages nothing, is online as thirty people join, one each
/// EVERY_MS (500). The server lets one member make only so many changes to a
/// group's encryption at once. Each stays, or closes the app once they said
/// hello, so that the one member lets everybody in.
///
/// Each who joins may overtake what others write or change once. How often that
/// happens to one is held on every machine; the wait only where the server
/// answers at once, and else as a wide guard.
#[tokio::test]
async fn a_crowd_that_joins_beside_one_member_reads_and_writes_within_seconds() {
    for stay in [true, false] {
        crowd_beside_one_member(stay).await;
    }
}

async fn crowd_beside_one_member(stay: bool) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const PEOPLE: usize = 30;
    let every = std::env::var("EVERY_MS").map_or(500, |v| v.parse().unwrap());
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let mut alice_peer = Peer::of(&server, &Person::new(), joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    away(owner_peer).await;

    let last = if stay { PEOPLE } else { 0 };
    let text = |n: usize| format!("from {n}");
    let (ready, done) = (AtomicUsize::new(1), AtomicUsize::new(0));
    let waits = std::sync::Mutex::new(vec![]);
    let answers = std::sync::Mutex::new(vec![]);
    let (ready, done, waits, answers) = (&ready, &done, &waits, &answers);
    // Each says something once everybody is in, and hears everybody.
    let talks = async move |n: usize, mut peer: Peer| {
        let hellos = |p: &Peer| (1..=PEOPLE).all(|n| p.heard(&format!("hello {n}")));
        while ready.load(Ordering::Relaxed) <= PEOPLE || (n == 0 && !hellos(&peer)) {
            peer.run_for(Duration::from_millis(100)).await;
        }
        peer.send(general, &text(n)).await;
        while !(0..=last).all(|other| other == n || peer.heard(&text(other))) {
            peer.run_for(Duration::from_millis(100)).await;
        }
        done.fetch_add(1, Ordering::Relaxed);
        while done.load(Ordering::Relaxed) <= last {
            peer.run_for(Duration::from_millis(100)).await;
        }
        peer.double.commits
    };
    let joins = async |n: usize| {
        tokio::time::sleep(Duration::from_millis(every * n as u64)).await;
        let began = std::time::Instant::now();
        let mut peer = Peer::of(&server, &Person::new(), joining()).await;
        peer.ready(general).await;
        peer.send(general, &format!("hello {n}")).await;
        let waited = (began.elapsed(), peer.double.overtaken);
        waits.lock().unwrap().push(waited);
        let answered = std::mem::take(&mut peer.double.answered);
        answers.lock().unwrap().extend(answered);
        ready.fetch_add(1, Ordering::Relaxed);
        if stay {
            return talks(n, peer).await;
        }
        away(peer).await;
        0
    };
    let crowd = futures_util::future::join_all((1..=PEOPLE).map(joins));
    let all = futures_util::future::join(talks(0, alice_peer), crowd);
    let within = Duration::from_millis(every * PEOPLE as u64) + Duration::from_secs(60);
    let (alices, others) = tokio::time::timeout(within, all).await.expect("all talk");
    let mut answers = answers.lock().unwrap().clone();
    answers.sort_unstable();
    let answered = answers[answers.len() / 2];
    let busy = answered > Duration::from_millis(100);
    let mut waits = waits.lock().unwrap().clone();
    waits.sort_unstable();
    let overtaken = waits.iter().map(|(_, times)| *times).max().unwrap();
    println!(
        "all stay: {stay}; written after {:?} in the middle, {:?} at most, overtaken {overtaken} times at most; {alices} changes by the one online, {others:?} by the others; the server answers in {answered:?}, busy: {busy}",
        waits[PEOPLE / 2].0,
        waits[PEOPLE - 1].0
    );
    assert!(overtaken <= 20, "{waits:?}");
    let most = Duration::from_secs(if busy { 60 } else { 15 });
    assert!(waits[PEOPLE - 1].0 < most, "{waits:?}");
}

/// Also where more devices may read than a group may have for a device that
/// waited in vain for someone online to start it again.
#[tokio::test]
async fn people_who_join_while_every_earlier_member_is_away_read_each_other_within_seconds() {
    for many in [false, true] {
        println!("many absent members: {many}");
        let (server, _owner, owner_peer, general) = set_up().await;
        if many {
            many_absent(&server).await;
        }
        drop(owner_peer);
        let (bob, carol) = (Person::new(), Person::new());
        let mut bob_peer = Peer::of(&server, &bob, joining()).await;
        let mut carol_peer = Peer::of(&server, &carol, joining()).await;
        // They wait 3 to 6 s, and `ready` for 20 s; waiting for the turns of
        // those away takes 45 s at least.
        futures_util::future::join(bob_peer.ready(general), carol_peer.ready(general)).await;
        bob_peer.send(general, "from bob").await;
        alongside(&mut bob_peer, carol_peer.text(general, "from bob")).await;
        carol_peer.send(general, "from carol").await;
        alongside(&mut carol_peer, bob_peer.text(general, "from carol")).await;
        let commits = bob_peer.double.commits + carol_peer.double.commits;
        assert_eq!(commits, 1, "one of them starts the group for both");
    }
}

/// The owner's app is connected but slow to act.
#[tokio::test]
async fn people_who_join_while_an_earlier_member_is_online_wait_for_them_to_add_them() {
    let (server, owner, owner_peer, general) = set_up().await;
    let (slow, _) = Client::login(&server, &owner).await;
    let state = owner_peer.engine.snapshot();
    drop(owner_peer);
    let (bob, carol) = (Person::new(), Person::new());
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    let wait = Duration::from_secs(8);
    futures_util::future::join(bob_peer.run_for(wait), carol_peer.run_for(wait)).await;
    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let mut owner_peer = Peer::connect_engine(&server, engine, Double::default()).await;
    let both = futures_util::future::join(bob_peer.ready(general), carol_peer.ready(general));
    alongside(&mut owner_peer, both).await;
    assert!(owner_peer.double.commits > 0);
    let commits = bob_peer.double.commits + carol_peer.double.commits;
    assert_eq!(commits, 0, "nobody starts the group again");
    drop(slow);
}

/// The owner's new device is let in by their other one, or after some ten
/// seconds, where that one is closed, starts the group itself.
#[tokio::test]
async fn a_device_waits_only_briefly_for_its_persons_other_one() {
    for open in [true, false] {
        println!("the other is open: {open}");
        let (server, owner, mut owner_peer, general) = set_up().await;
        let second = SigningKey::generate();
        let document = document_listing(&owner, &[&owner.device, &second], 2);
        let keys = keys_for(&owner, &second, document);
        let told = |p: &Peer| -> Vec<Option<Awaits>> {
            let of = |e: &Event| match e {
                Event::Awaits { what, .. } => Some(*what),
                _ => None,
            };
            p.events.iter().filter_map(of).collect()
        };
        if open {
            let began = std::time::Instant::now();
            let mut second_peer = Peer::connect(&server, keys, Intent::SignIn).await;
            alongside(&mut owner_peer, second_peer.ready(general)).await;
            assert_eq!(second_peer.double.commits, 0);
            // What takes longer, the person is told of.
            if began.elapsed() < Duration::from_secs(3) {
                assert_eq!(told(&second_peer), []);
            }
            continue;
        }
        let state = away(owner_peer).await;
        let mut second_peer = Peer::connect(&server, keys, Intent::SignIn).await;
        second_peer.run_for(Duration::from_secs(1)).await;
        second_peer.clock_ahead_ms = 5_000;
        // Its wait may begin only now, where the machine has much to do.
        let what = Some(Awaits::OwnDevice);
        second_peer
            .until(|e| matches!(e, Event::Awaits { what: w, .. } if *w == what))
            .await;
        assert_eq!(
            second_peer.double.commits, 0,
            "the other has its turn first"
        );
        assert_eq!(told(&second_peer), []);
        second_peer.clock_ahead_ms = 12_000;
        second_peer.send(general, "from the new one").await;
        assert_eq!(told(&second_peer), [None]);
        let mut owner_peer = opened_from(&server, &state, 0, Double::default()).await;
        alongside(
            &mut second_peer,
            owner_peer.text(general, "from the new one"),
        )
        .await;
    }
}

/// The server names no device of the owner, who appears offline: their open
/// one lets the new one in all the same, before that starts the group anew.
#[tokio::test]
async fn a_device_is_let_in_at_once_where_its_person_appears_offline() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let mut away_devices = Vec::new();
    for _ in 0..4 {
        let bob = Person::new();
        let mut peer = Peer::of(&server, &bob, joining()).await;
        alongside(&mut owner_peer, peer.ready(general)).await;
        away_devices.push(away(peer).await);
    }
    let asked = Request::SetStatus(pb::SetStatus {
        hidden: Some(true),
        ..Default::default()
    });
    let mut hiding = Client::login(&server, &owner).await.0;
    hiding.request(asked).await.unwrap();
    drop(hiding);
    let second = SigningKey::generate();
    let document = document_listing(&owner, &[&owner.device, &second], 2);
    let keys = keys_for(&owner, &second, document);
    let mut second_peer = Peer::connect(&server, keys, Intent::SignIn).await;
    let began = std::time::Instant::now();
    alongside(&mut owner_peer, second_peer.ready(general)).await;
    let took = began.elapsed();
    assert_eq!(second_peer.double.commits, 0, "let in, after {took:?}");
    assert!(took < Duration::from_secs(6), "{took:?}");
}

/// Nor does it start the group itself after so short a wait, as its person's
/// open device may be of a release that takes its turn late; or where more
/// devices may read than one may start a group for.
#[tokio::test]
async fn a_device_waits_its_turn_where_its_person_appears_offline() {
    for many in [false, true] {
        let (server, owner, owner_peer, _) = set_up().await;
        let _ = away(owner_peer).await;
        if many {
            many_absent(&server).await;
        } else {
            let asked = Request::SetStatus(pb::SetStatus {
                hidden: Some(true),
                ..Default::default()
            });
            let mut hiding = Client::login(&server, &owner).await.0;
            hiding.request(asked).await.unwrap();
            drop(hiding);
        }
        let second = SigningKey::generate();
        let document = document_listing(&owner, &[&owner.device, &second], 2);
        let keys = keys_for(&owner, &second, document);
        let mut second_peer = Peer::connect(&server, keys, Intent::SignIn).await;
        second_peer.run_for(Duration::from_secs(1)).await;
        second_peer.clock_ahead_ms = 14_000;
        second_peer
            .run_for(Duration::from_secs(if many { 6 } else { 1 }))
            .await;
        assert_eq!(second_peer.double.commits, 0, "many: {many}");
    }
}

#[tokio::test]
async fn a_package_that_begins_only_now_is_handed_out_later() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let (mut asks, _) = Client::login(&server, &owner).await;
    let now = now_ms() / 1000;
    let device = meddler.device.device_key();
    for (since, given) in [
        (now + 3, false),
        (now - 1, false),
        (now - 590, false),
        (now - 601, true),
    ] {
        let package = meddler
            .device
            .key_package_dated(since, now + 90 * 24 * 60 * 60);
        let publish = pb::PublishKeyPackages {
            packages: vec![],
            last_resort: package.clone(),
        };
        let asked = Request::PublishKeyPackages(publish);
        meddler.raw.request(asked).await.unwrap();
        let claim = Request::ClaimKeyPackage(pb::ClaimKeyPackage {
            device_key: device.to_vec(),
        });
        match asks.request(claim).await {
            Ok(Reply::KeyPackage(p)) => assert!(given && p.package == package, "{since}"),
            Err(e) => assert!(!given && e.code() == ErrorCode::NotFound, "{since}: {e:?}"),
            other => panic!("unexpected reply {other:?}"),
        }
    }
}

/// Whoever starts a group adds only one of two devices whose packages share a
/// key, and everybody may see a last-resort package.
#[tokio::test]
async fn a_package_with_another_devices_keys_isnt_kept() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    owner_peer.run_for(Duration::from_secs(1)).await;
    let theirs = meddler.device.last_resort_key_package().unwrap();
    let mut held = meddler.claim(owner.device.public()).await;
    // Those for one use go first.
    loop {
        let next = meddler.claim(owner.device.public()).await;
        if next == held {
            break;
        }
        held = next;
    }
    let me = meddler.device.device_key();
    let size = moose_core::encryption::HPKE_PUBLIC_KEY_BYTES;
    let [init, leaf] = moose_core::encryption::PACKAGE_KEYS_AT;
    for (at, from) in [(init, init), (leaf, leaf), (init, leaf), (leaf, init)] {
        let mut copy = theirs.clone();
        copy[at..at + size].copy_from_slice(&held[from..from + size]);
        for alone in [true, false] {
            let publish = pb::PublishKeyPackages {
                packages: vec![copy.clone()],
                last_resort: if alone { vec![] } else { copy.clone() },
            };
            let asked = Request::PublishKeyPackages(publish);
            meddler.raw.request(asked).await.unwrap();
            assert_ne!(meddler.claim(me).await, copy);
        }
    }
    // Its own it keeps, and the owner theirs.
    let own = meddler.device.key_package().unwrap();
    let publish = pb::PublishKeyPackages {
        packages: vec![own.clone()],
        last_resort: theirs.clone(),
    };
    let asked = Request::PublishKeyPackages(publish);
    meddler.raw.request(asked).await.unwrap();
    assert_eq!(meddler.claim(me).await, own);
    assert_eq!(meddler.claim(me).await, theirs);
    assert_eq!(meddler.claim(owner.device.public()).await, held);

    // One that a 0.17.1 stored before the update to this one.
    let mut copy = theirs.clone();
    copy[leaf..leaf + size].copy_from_slice(&held[leaf..leaf + size]);
    sqlx::query("UPDATE key_packages SET package = $1 WHERE device_key = $2 AND last_resort")
        .bind(&copy)
        .bind(me.to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    assert_eq!(meddler.claim(me).await, copy);
    sqlx::raw_sql(BEFORE_0410)
        .execute(&server.pool)
        .await
        .unwrap();
    moose_server::db::migrate(&server.pool).await.unwrap();
    for device in [me, owner.device.public()] {
        let claim = Request::ClaimKeyPackage(pb::ClaimKeyPackage {
            device_key: device.to_vec(),
        });
        let refused = meddler.raw.request(claim).await.unwrap_err();
        assert_eq!(refused.code(), ErrorCode::NotFound);
    }
    // An app that finds none of its own there makes new ones.
    let mut owner_peer = reconnect(&server, owner_peer, 0, Double::default()).await;
    owner_peer.ready(general).await;
    owner_peer.run_for(Duration::from_secs(1)).await;
    let anew = meddler.claim(owner.device.public()).await;
    assert_ne!(anew[init..init + size], held[init..init + size]);
}

/// The owner's app is connected but frozen: it has its turn first.
#[tokio::test]
async fn a_device_nobody_adds_starts_the_group_the_others_go_on_in() {
    for shared in [true, false] {
        println!("shared: {shared}");
        let (server, owner, mut owner_peer, general) = match shared {
            true => set_up().await,
            false => set_up_per_channel().await,
        };
        let bob = Person::new();
        let mut bob_peer = Peer::of(&server, &bob, joining()).await;
        alongside(&mut owner_peer, bob_peer.ready(general)).await;
        owner_peer.send(general, "before").await;
        owner_peer.socket.close(None).await.unwrap();
        owner_peer.engine.disconnected();
        drop(bob_peer);
        let (frozen, _) = Client::login(&server, &owner).await;

        // Bob's app state is gone; the group still lists his device.
        let mut bob_peer = Peer::of(&server, &bob, Intent::SignIn).await;
        bob_peer.read_log().await;
        bob_peer.clock_ahead_ms = 40_000;
        bob_peer.told_a_place(general).await;
        assert_eq!(bob_peer.double.commits, 0, "a member has its turn first");
        assert_eq!(told_of_place(&bob_peer, general).0, [Place::Out]);
        let others =
            |e: &Event| matches!(e, Event::Awaits { what: Some(w), .. } if *w == Awaits::Others);
        assert!(bob_peer.events.iter().any(others));
        bob_peer.clock_ahead_ms = 60_000;
        bob_peer.ready(general).await;
        bob_peer.send(general, "alone").await;
        assert_eq!(
            told_of_place(&bob_peer, general),
            (vec![Place::Out, Place::In], vec![])
        );
        drop(frozen);

        let engine = *owner_peer.engine;
        let mut owner_peer = Peer::connect_engine(&server, engine, Double::default()).await;
        alongside(&mut bob_peer, owner_peer.text(general, "alone")).await;
        owner_peer.send(general, "both").await;
        alongside(&mut owner_peer, bob_peer.text(general, "both")).await;
        assert_eq!(owner_peer.double.commits, 0, "the owner is in by Bob's");
    }
}

/// Bob opens the app for 20 s at a time, as on a phone, while the owner's is
/// connected but frozen.
#[tokio::test]
async fn a_device_nobody_adds_gets_back_in_though_its_app_is_never_open_for_long() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    drop((owner_peer, bob_peer));
    let _frozen = Client::login(&server, &owner).await;

    // His app state is gone.
    let mut bob_peer = Peer::of(&server, &bob, Intent::SignIn).await;
    bob_peer.run_for(Duration::from_secs(1)).await;
    let mut state = bob_peer.engine.snapshot();
    for opened in 1.. {
        for _ in 0..10 {
            bob_peer.clock_ahead_ms += 2_000;
            bob_peer.run_for(Duration::from_millis(50)).await;
            if std::mem::take(&mut bob_peer.asked) > Keep::Nothing {
                state = bob_peer.engine.snapshot();
            }
        }
        if bob_peer.double.commits > 0 {
            assert!(opened > 2, "a member has its turn first");
            break;
        }
        assert!(opened < 6, "still waiting");
        // Put away without a word, then opened again an hour later.
        let clock_ahead_ms = bob_peer.clock_ahead_ms + 3_600_000;
        let engine = Engine::restore(&state, DOMAIN).unwrap();
        bob_peer = Peer::connect_engine(&server, engine, Double::default()).await;
        bob_peer.clock_ahead_ms = clock_ahead_ms;
        bob_peer.run_for(Duration::from_secs(1)).await;
    }
    bob_peer.ready(general).await;
    bob_peer.send(general, "alone").await;
}

/// Bob's device, taken out, starts the group again; before the server has
/// its start, the others write in the group it is to replace.
#[tokio::test]
async fn a_text_sent_while_another_device_starts_the_group_again_is_read_there() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    let device = bob_peer.engine.device_key();
    let package = meddler.claim(device).await;
    meddler.renew(general, device, &package, false).await;
    bob_peer.double.hold_commits = true;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    bob_peer.clock_ahead_ms += 10_000;
    alongside(&mut owner_peer, bob_peer.until_held()).await;
    owner_peer.send(general, "meanwhile").await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    assert!(!bob_peer.heard("meanwhile"));
    bob_peer.release_held().await;
    for _ in 0..3 {
        pass(&mut owner_peer, &mut bob_peer, 0).await;
    }
    assert!(bob_peer.heard("meanwhile"), "{:?}", bob_peer.events);
    let unread = |e: &Event| matches!(e, Event::Failed { message, .. } if message.contains("couldn't be opened"));
    assert!(!bob_peer.events.iter().any(unread), "{:?}", bob_peer.events);
}

/// The meddler claims the start of the next group each time, too: nobody
/// waits for that.
#[tokio::test]
async fn a_member_replacing_the_group_by_nothing_silences_it_for_seconds_each_time() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let before = owner_peer.double.commits + bob_peer.double.commits;
    for round in 0..8 {
        meddler.replace_by_nothing(general).await;
        meddler.claim_restart(general).await;
        let text = format!("round {round}");
        let now = owner_peer.clock();
        owner_peer.engine.send_text(general, &text, now);
        let mut secs = 0;
        while !bob_peer.heard(&text) {
            assert!(secs < 15, "round {round}: silent after {secs} s");
            pass(&mut owner_peer, &mut bob_peer, 3).await;
            secs += 3;
        }
        println!("round {round}: {secs} s");
    }
    let starts = owner_peer.double.commits + bob_peer.double.commits - before;
    assert!(starts >= 8, "{starts} starts");
}

#[tokio::test]
async fn a_device_another_member_lists_starts_no_group_and_keeps_its_connection() {
    for shared in [true, false] {
        println!("shared: {shared}");
        let (server, owner, mut owner_peer, general) = match shared {
            true => set_up().await,
            false => set_up_per_channel().await,
        };
        // Someone lists Bob's device before he joins, so every app holds it
        // for them, whichever of the two keys is higher.
        let mut people = [Person::new(), Person::new()];
        people.sort_by_key(|p| p.id().to_vec());
        let [lister, bob] = people;
        let (lister, bob) = if shared { (lister, bob) } else { (bob, lister) };
        let (mut raw, _) = Client::login(&server, &lister).await;
        let entry = raw.entry(&lister.identity, join(&lister, b"welcome")).await;
        raw.submit(entry).await.unwrap();
        let document = document_listing(&lister, &[&lister.device, &bob.device], 2);
        let list = Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(document),
        });
        let entry = raw.entry(&lister.identity, list).await;
        raw.submit(entry).await.unwrap();
        let mut bob_peer = Peer::of(&server, &bob, joining()).await;
        for secs in [1, 5, 60, 60, 600, 3600] {
            pass(&mut owner_peer, &mut bob_peer, secs).await;
        }
        assert_eq!(bob_peer.double.commits, 0);
        let contested = |by| Place::Contested { by };
        let by_lister = contested(vec![lister.id()]);
        assert_eq!(
            told_of_place(&bob_peer, general).0,
            std::slice::from_ref(&by_lister)
        );

        // Its listing gone, he is let in without coming back.
        let entry = raw
            .entry(&lister.identity, Change::Leave(pb::Leave {}))
            .await;
        raw.submit(entry).await.unwrap();
        alongside(&mut owner_peer, bob_peer.ready(general)).await;
        assert_eq!(
            told_of_place(&bob_peer, general).0,
            [by_lister, Place::Waiting, Place::In]
        );
        owner_peer.send(general, "in").await;
        alongside(&mut owner_peer, bob_peer.text(general, "in")).await;
        take_out(&server, &owner, &bob, 0, Gone::Left).await;
        let again = Intent::Join {
            invite_code: b"again".to_vec(),
        };
        let mut bob_peer = Peer::of(&server, &bob, again).await;
        alongside(&mut owner_peer, bob_peer.ready(general)).await;
        owner_peer.send(general, "welcome").await;
        alongside(&mut owner_peer, bob_peer.text(general, "welcome")).await;
    }
}

/// A device that its own member listed first is let in as any other, and
/// nothing is said of who lists it too while that goes well.
#[tokio::test]
async fn a_device_listed_first_by_its_member_is_let_in() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let (lister, bob) = (Person::new(), Person::new());
    for who in [&bob, &lister] {
        let (mut raw, _) = Client::login(&server, who).await;
        let entry = raw.entry(&who.identity, join(who, b"welcome")).await;
        raw.submit(entry).await.unwrap();
    }
    let (mut raw, _) = Client::login(&server, &lister).await;
    let document = document_listing(&lister, &[&lister.device, &bob.device], 2);
    let list = Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document),
    });
    let entry = raw.entry(&lister.identity, list).await;
    raw.submit(entry).await.unwrap();

    let mut bob_peer = Peer::of(&server, &bob, Intent::SignIn).await;
    // Nobody is there to let him in yet.
    bob_peer.read_log().await;
    assert_eq!(told_of_place(&bob_peer, general).0, []);
    bob_peer.clock_ahead_ms += 11_000;
    bob_peer.told_a_place(general).await;
    let by = vec![lister.id()];
    assert_eq!(
        told_of_place(&bob_peer, general).0,
        [Place::Contested { by }]
    );
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    owner_peer.send(general, "welcome").await;
    alongside(&mut owner_peer, bob_peer.text(general, "welcome")).await;
}

/// `members` join with 16 devices each, about as many as a document has room
/// for, none of which connects again.
async fn absent_members(server: &TestServer, members: usize) {
    for _ in 0..members {
        let member = Person::new();
        let phones: Vec<SigningKey> = (0..15).map(|_| SigningKey::generate()).collect();
        let devices: Vec<&SigningKey> = [&member.device].into_iter().chain(&phones).collect();
        let (mut raw, _) = Client::login(server, &member).await;
        let entry = raw.entry(&member.identity, join(&member, b"welcome")).await;
        raw.submit(entry).await.unwrap();
        let document = document_listing(&member, &devices, 2);
        let list = Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(document),
        });
        let entry = raw.entry(&member.identity, list).await;
        raw.submit(entry).await.unwrap();
    }
}

/// So many join that the group counts as large, two devices each, and none of
/// them connects again.
async fn many_absent(server: &TestServer) {
    for _ in 0..33 {
        let member = Person::new();
        let phone = SigningKey::generate();
        let (mut raw, _) = Client::login(server, &member).await;
        let entry = raw.entry(&member.identity, join(&member, b"welcome")).await;
        raw.submit(entry).await.unwrap();
        let document = Some(document_listing(&member, &[&member.device, &phone], 2));
        let list = Change::UpdateIdentity(pb::UpdateIdentity { document });
        let entry = raw.entry(&member.identity, list).await;
        raw.submit(entry).await.unwrap();
    }
}

/// To the others it is in the group still: nobody would add it.
#[tokio::test]
async fn a_device_taken_out_of_a_large_group_is_added_anew_and_later_starts_it_itself() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    many_absent(&server).await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let device = owner_peer.engine.device_key();
    let package = meddler.claim(device).await;
    let before = owner_peer.double.commits;
    // Somebody adds a device anew once an hour.
    for (round, within) in [20, 75, 90].into_iter().enumerate() {
        meddler.renew(general, device, &package, false).await;
        pass(&mut owner_peer, &mut bob_peer, 0).await;
        let text = format!("while out, round {round}");
        bob_peer.send(general, &text).await;
        let mut secs = 0;
        while !owner_peer.heard(&text) {
            assert!(secs < within, "round {round}: out after {secs} s");
            pass(&mut owner_peer, &mut bob_peer, 5).await;
            secs += 5;
        }
        println!("round {round}: {secs} s");
        let text = format!("back {round}");
        alongside(&mut bob_peer, owner_peer.send(general, &text)).await;
        assert_eq!(owner_peer.double.commits, before + round, "round {round}");
    }
}

/// Each time somebody starts it again, and says for which change; so the
/// server takes no more of them there, and texts are read throughout.
#[tokio::test]
async fn whoever_spoils_a_large_group_makes_no_more_changes_there_after_three() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    many_absent(&server).await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    together(&mut [&mut owner_peer, &mut bob_peer], 2).await;
    let spoil = async |meddler: &mut Meddler| {
        let page = meddler.commits(general, 0).await;
        let mut commit = vec![0, 1, 0, 2, 16];
        commit.extend(moose_core::encryption::group_id(general, page.start));
        commit.extend((page.epoch - page.start).to_be_bytes());
        commit.extend([3, 0, 0, 0]);
        let submit = pb::SubmitCommit {
            channel: general,
            epoch: page.epoch,
            commit,
            head_sequence: meddler.raw.head().await.sequence,
            ..Default::default()
        };
        let asked = Request::SubmitCommit(submit);
        meddler.raw.request(asked).await.map(|_| page.epoch)
    };
    let at_once = moose_server::delivery::COMPLAINTS_AT_ONCE as usize;
    // Where the two take turns at starting it, one has heard only the other in
    // the group, and names nobody that time.
    let (mut round, mut spoils) = (0, spoil(&mut meddler).await);
    while let Ok(spoiled) = spoils {
        assert!(round < 2 * at_once, "still taken");
        let text = format!("round {round}");
        let mut secs = 0;
        let now = bob_peer.clock();
        bob_peer.engine.send_text(general, &text, now);
        while !owner_peer.heard(&text) {
            assert!(secs < 30, "round {round}: not read after {secs} s");
            together(&mut [&mut owner_peer, &mut bob_peer], 1).await;
            secs += 1;
        }
        println!("round {round}: {secs} s");
        let page = meddler.commits(general, spoiled).await;
        assert_eq!((page.start, page.epoch), (spoiled + 1, spoiled + 2));
        (round, spoils) = (round + 1, spoil(&mut meddler).await);
    }
    assert!(round >= at_once, "{round}");
    let refused = spoils.unwrap_err();
    assert!(refused.wait_ms > 3_000_000, "{refused:?}");
    let counted: Vec<(Vec<u8>, bool)> = sqlx::query_as(
        "SELECT identity, coalesce(faults_full_at > now(), false) FROM commit_pace
         WHERE greatest(faults_full_at, complaints_full_at) > now() ORDER BY 2 DESC",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(counted[0], (meddler.id.to_vec(), true));
    assert!(
        counted[1..].iter().all(|(_, faulty)| !faulty),
        "{counted:?}"
    );
}

/// Its app state is gone, and the group still lists it. The owner is asked
/// to add it anew, long before it would start a group this large.
#[tokio::test]
async fn a_device_that_lost_its_data_is_added_to_a_large_group_again() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    many_absent(&server).await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    drop(bob_peer);
    let mut bob_peer = Peer::of(&server, &bob, Intent::SignIn).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    pass(&mut owner_peer, &mut bob_peer, 11).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    assert_eq!(bob_peer.double.commits, 0, "the owner added it");
    owner_peer.send(general, "welcome back").await;
    alongside(&mut owner_peer, bob_peer.text(general, "welcome back")).await;
}

/// The owner's device, connected all along, is put out again and again.
#[tokio::test]
async fn texts_and_replies_missed_in_gaps_all_day_are_read() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    bob_peer.send(general, "root").await;
    let root = root_of(&alongside(&mut bob_peer, owner_peer.text(general, "root")).await);
    for round in 0..7 {
        let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
        let device = owner_peer.engine.device_key();
        let package = meddler.claim(device).await;
        meddler.renew(general, device, &package, false).await;
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        let (text, reply) = (format!("text {round}"), format!("reply {round}"));
        bob_peer.send(general, &text).await;
        let now = bob_peer.clock();
        bob_peer
            .engine
            .send_placed(general, Some(root), "", &reply, vec![], now);
        pass(&mut owner_peer, &mut bob_peer, 1).await;
        pass(&mut owner_peer, &mut bob_peer, 6).await;
        for missed in [&text, &reply] {
            let heard = tokio::time::timeout(
                Duration::from_secs(10),
                alongside(&mut bob_peer, owner_peer.text(general, missed)),
            );
            assert!(heard.await.expect(missed).history);
        }
        assert!(!told_unopened(&owner_peer), "{:?}", owner_peer.events);
        pass(&mut owner_peer, &mut bob_peer, 3600).await;
    }
}

/// A member answers each request first, with a key they made up for a step
/// in the gap at which nothing was said; the others find every request
/// taken.
#[tokio::test]
async fn made_up_keys_for_other_steps_do_not_keep_a_missed_text_from_being_read() {
    // With devices closed, those to answer at once are Bob's one time in 25.
    for (absent, opens) in [(0, true), (3, true), (3, false)] {
        println!("{absent} members whose devices are closed, answers that open: {opens}");
        misled_about_a_missed_text(absent, opens).await;
    }
}

async fn misled_about_a_missed_text(absent: usize, opens: bool) {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let device = owner_peer.engine.device_key();
    absent_members(&server, absent).await;
    let mut packages = vec![];
    for _ in 0..3 {
        packages.push(meddler.claim(device).await);
    }
    bob_peer.double.refuse_keyring_claims = usize::MAX;
    meddler.renew(general, device, &packages[0], false).await;
    let silent = meddler.group.as_ref().unwrap().epoch();
    meddler.renew(general, device, &packages[1], false).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    bob_peer.send(general, "while out").await;
    meddler.renew(general, device, &packages[2], true).await;
    let mut misled = std::collections::BTreeSet::new();
    for _ in 0..6 {
        pass(&mut owner_peer, &mut bob_peer, 0).await;
        meddler.mislead(general, silent, opens, &mut misled).await;
    }
    if absent > 0 {
        // The devices to answer at once are closed: Bob's does later.
        pass(&mut owner_peer, &mut bob_peer, 61).await;
        pass(&mut owner_peer, &mut bob_peer, 0).await;
    }
    assert!(!misled.is_empty(), "nothing was asked");
    assert!(owner_peer.heard("while out"), "{:?}", owner_peer.events);
    assert_eq!(told_of_missing_keys(&owner_peer), 0);
}

/// A member takes each request, and stores one of their own with the key
/// of it: the others answer that one, as they should.
#[tokio::test]
async fn a_request_with_anothers_key_does_not_get_those_who_answer_it_named() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let device = owner_peer.engine.device_key();
    let bob = bob_peer.engine.identity().to_vec();
    let mut packages = vec![];
    for _ in 0..3 {
        packages.push(meddler.claim(device).await);
    }
    bob_peer.double.refuse_keyring_claims = usize::MAX;
    meddler.renew(general, device, &packages[0], false).await;
    meddler.renew(general, device, &packages[1], false).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    bob_peer.send(general, "while out").await;
    meddler.renew(general, device, &packages[2], true).await;
    let mut copied = std::collections::BTreeSet::new();
    for _ in 0..15 {
        pass(&mut owner_peer, &mut bob_peer, 60).await;
        for (m, o) in meddler.about_keys(general).await {
            let Some(pb::content::Kind::KeyringRequest(mut asked)) = o.content.kind else {
                continue;
            };
            if o.identity == meddler.id || !copied.insert(m.id) {
                continue;
            }
            assert!(!asked.not_from.contains(&bob), "Bob named");
            asked.not_from = vec![meddler.id.to_vec()];
            let copy = pb::Content {
                kind: Some(pb::content::Kind::KeyringRequest(asked)),
            };
            let group = meddler.group.as_mut().unwrap();
            let sealed = meddler.device.seal(group, copy, None, now_ms() / 1000);
            meddler.store(general, sealed.unwrap()).await;
        }
        if owner_peer.heard("while out") {
            break;
        }
    }
    assert!(!copied.is_empty(), "nothing was asked");
    assert!(owner_peer.heard("while out"), "{:?}", owner_peer.events);
}

#[tokio::test]
async fn copies_of_a_request_are_answered_once_by_an_app_that_connects_later() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let device = owner_peer.engine.device_key();
    let bob = bob_peer.engine.identity();
    let mut packages = vec![];
    for _ in 0..3 {
        packages.push(meddler.claim(device).await);
    }
    meddler.renew(general, device, &packages[0], false).await;
    meddler.renew(general, device, &packages[1], false).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    bob_peer.send(general, "while out").await;
    meddler.renew(general, device, &packages[2], true).await;
    owner_peer.run_for(Duration::from_millis(1500)).await;
    let asked = meddler.about_keys(general).await;
    let of_owner = |(_, o): &&(pb::StoredMessage, moose_e2ee::encryption::Opened)| {
        o.device == device && matches!(o.content.kind, Some(pb::content::Kind::KeyringRequest(_)))
    };
    let (request, _) = asked.iter().find(of_owner).expect("asked");
    for _ in 0..3 {
        meddler.store(general, request.envelope.clone()).await;
    }
    let mut bob_peer = reconnect(&server, bob_peer, 0, Double::default()).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    let stored = meddler.about_keys(general).await;
    let answers = stored.iter().filter(|(_, o)| {
        o.identity == bob && matches!(o.content.kind, Some(pb::content::Kind::KeyringDelivery(_)))
    });
    assert_eq!(answers.count(), 1);
    assert!(owner_peer.heard("while out"), "{:?}", owner_peer.events);
}

/// How often `peer` was told that nobody has the keys to what it missed.
fn told_of_missing_keys(peer: &Peer) -> usize {
    let told = |e: &&Event| matches!(e, Event::Failed { message, .. } if message.contains("can't be read yet"));
    peer.events.iter().filter(told).count()
}

/// Nobody answers for hours, nor tells the key; then one does, but only
/// another device's claim, which goes unused, reaches the server.
#[tokio::test]
async fn an_unanswered_request_for_keys_is_made_again_now_and_then() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let device = owner_peer.engine.device_key();
    let package = meddler.claim(device).await;
    bob_peer.double.drop_control = true;
    bob_peer.double.lose_control = true;
    meddler.renew(general, device, &package, false).await;
    pass(&mut owner_peer, &mut bob_peer, 1).await;
    bob_peer.send(general, "while out").await;
    pass(&mut owner_peer, &mut bob_peer, 6).await;
    pass(&mut owner_peer, &mut bob_peer, 1).await;
    // It asks again after 10 s, and tells its own keys within 20.
    pass(&mut owner_peer, &mut bob_peer, 30).await;
    pass(&mut owner_peer, &mut bob_peer, 0).await;
    let asked = owner_peer.double.sent_control;
    let mut made = vec![];
    for _ in 0..24 {
        pass(&mut owner_peer, &mut bob_peer, 310).await;
        made.push(owner_peer.double.sent_control - asked);
    }
    // After 5 minutes, then an hour after that.
    assert_eq!((made[0], made[11]), (1, 1), "{made:?}");
    assert_eq!((made[12], made[23]), (2, 2), "{made:?}");
    assert!(!owner_peer.heard("while out"));
    assert_eq!(told_of_missing_keys(&owner_peer), 1);

    bob_peer.double.drop_control = false;
    bob_peer.double.lose_control = false;
    bob_peer.double.refuse_keyring_claims = usize::MAX;
    pass(&mut owner_peer, &mut bob_peer, 7200).await;
    let heard = alongside(&mut bob_peer, owner_peer.text(general, "while out"));
    let heard = tokio::time::timeout(Duration::from_secs(10), heard).await;
    assert!(heard.expect("not answered").history);
}

/// The owner's app takes Bob's running phone out and adds it again each
/// time he comes back by his laptop, as it must.
#[tokio::test]
async fn nobody_is_named_for_adding_a_returned_members_device_anew() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let phone_key = SigningKey::generate();
    let document = document_listing(&bob, &[&bob.device, &phone_key], 1);
    let laptop_keys = || keys_for(&bob, &bob.device, document.clone());
    let mut laptop = Peer::connect(&server, laptop_keys(), joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let phone_keys = keys_for(&bob, &phone_key, document.clone());
    let mut phone = Peer::connect(&server, phone_keys, Intent::SignIn).await;
    alongside(&mut owner_peer, phone.ready(general)).await;
    for round in 0..3 {
        drop(laptop);
        if round == 0 {
            take_out(&server, &owner, &bob, 0, Gone::Kicked).await;
        } else {
            let mut raw = Client::login(&server, &owner).await.0;
            let member = bob.id().to_vec();
            let kick = raw.entry(
                &owner.identity,
                Change::Kick(pb::Kick {
                    member,
                    ..Default::default()
                }),
            );
            let kick = kick.await;
            raw.submit(kick).await.unwrap();
        }
        phone.run_through_closes(Duration::from_secs(1)).await;
        let again = Intent::Join {
            invite_code: b"again".to_vec(),
        };
        laptop = Peer::connect(&server, laptop_keys(), again).await;
        alongside(&mut owner_peer, laptop.ready(general)).await;
        let closed = phone.run_through_closes(Duration::from_secs(1));
        alongside(&mut owner_peer, closed).await;
        let text = format!("round {round}");
        owner_peer.send(general, &text).await;
        alongside(&mut owner_peer, phone.text(general, &text)).await;
    }
    assert_eq!(told_of_place(&phone, general).1, []);
}

#[tokio::test]
async fn a_text_refused_again_and_again_is_tried_ever_later_until_something_new_comes() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    owner_peer.engine.set_sealed_sending(false);
    owner_peer.double.refuse_sends = true;
    let now = owner_peer.clock();
    owner_peer.engine.send_text(general, "held up", now);
    for _ in 0..30 {
        owner_peer.run_for(Duration::from_millis(100)).await;
        owner_peer.clock_ahead_ms += 900;
    }
    // At once, again at once, then after 1, 2, 5 and 15 s.
    let tries = owner_peer.double.sends_refused;
    assert!((4..=7).contains(&tries), "{tries} tries in 30 s");

    // The next would be 30 s later.
    owner_peer.double.refuse_sends = false;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("plans")).await;
    admin.submit(entry).await.unwrap();
    let sent = owner_peer.text(general, "held up");
    tokio::time::timeout(Duration::from_secs(10), sent)
        .await
        .expect("not tried again when the log moved");
}

#[tokio::test]
async fn a_welcome_to_a_group_other_than_the_ordered_commits_is_refused() {
    use moose_e2ee::encryption::{Device, Readers};
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.send(general, "before").await;
    alongside(&mut owner_peer, bob_peer.text(general, "before")).await;
    let (mut client, _) = Client::login(&server, &owner).await;
    let epoch = group_epoch(&mut client, general).await;
    let entries = client.entries().await.unwrap();
    let community = Community::replay(&entries).unwrap();
    let readers = Readers::of_channel(&community, general, &|_| None);
    let me = Device::new(
        SigningKey::from_seed(&owner.device.to_seed()),
        issue_device_certificate(&owner.identity, owner.device.public(), "Laptop", 1),
    )
    .unwrap();
    let mut packages = std::collections::BTreeMap::new();
    for device in readers
        .devices
        .keys()
        .filter(|d| **d != owner.device.public())
    {
        let Ok(Reply::KeyPackage(p)) = client
            .request(Request::ClaimKeyPackage(pb::ClaimKeyPackage {
                device_key: device.to_vec(),
            }))
            .await
        else {
            panic!("no package")
        };
        packages.insert(*device, p.package);
    }
    // A group starting one epoch earlier that stands, after two commits,
    // where the ordered commit leads.
    let mut forged = me.create_group(general, epoch - 1, readers.head).unwrap();
    me.reconcile(&mut forged, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    forged.merge_own_commit(&me).unwrap();
    let adding = me
        .reconcile(&mut forged, &readers, &|d| packages.get(d).cloned(), false)
        .unwrap()
        .unwrap();
    forged.merge_own_commit(&me).unwrap();
    assert_eq!(forged.epoch(), epoch + 1);
    let mut alone = me.create_group(general, epoch, readers.head).unwrap();
    let commit = me
        .reconcile(&mut alone, &readers, &|_| None, true)
        .unwrap()
        .unwrap();
    let reply = client
        .request(Request::SubmitCommit(pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel: general,
            epoch,
            commit: commit.commit,
            welcome: adding.welcome.unwrap(),
            tree: adding.tree.unwrap(),
            head_sequence: readers.head.sequence,
        }))
        .await;
    assert!(matches!(reply, Ok(Reply::CommitAccepted(_))), "{reply:?}");
    // The owner's device runs no honest engine from here on.
    drop(owner_peer);
    bob_peer.run_for(Duration::from_secs(3)).await;
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut bob_peer, carol_peer.ready(general)).await;
    bob_peer.send(general, "hello carol").await;
    alongside(&mut bob_peer, carol_peer.text(general, "hello carol")).await;
}

#[tokio::test]
async fn a_member_manages_the_community_as_far_as_their_permissions_reach() {
    let (_server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    // Names are sealed: Bob reads them once a message carries the key.
    owner_peer.send(general, "welcome").await;
    alongside(&mut owner_peer, bob_peer.text(general, "welcome")).await;
    let now = owner_peer.clock();
    owner_peer.engine.change(
        Change::CreateChannel(pb::CreateChannel {
            name: "plans".into(),
            ..Default::default()
        }),
        now,
    );
    alongside(&mut owner_peer, bob_peer.channel_after("plans")).await;

    // Bob may not: he is told at once, and nothing is sent.
    let now = bob_peer.clock();
    bob_peer.engine.change(
        Change::CreateChannel(pb::CreateChannel {
            name: "mine".into(),
            ..Default::default()
        }),
        now,
    );
    let (frames, events) = bob_peer.engine.take();
    assert!(frames.is_empty());
    assert!(matches!(&events[..], [Event::Failed { channel: None, .. }]));

    let now = owner_peer.clock();
    let bob = bob_peer.engine.identity();
    owner_peer.engine.change(
        Change::Kick(pb::Kick {
            member: bob.to_vec(),
            ..Default::default()
        }),
        now,
    );
    owner_peer.run_for(Duration::from_secs(1)).await;
    bob_peer.run_for(Duration::from_secs(1)).await;
    assert!(!bob_peer.engine.is_member());
    assert!(bob_peer.engine.is_removed());
    assert!(!owner_peer.engine.community().unwrap().is_member(&bob));
}

#[tokio::test]
async fn a_joiner_catching_up_on_a_long_log_is_never_taken_for_removed() {
    let (server, _owner, mut owner_peer, _general) = set_up().await;
    // More entries than one page of the log, so the join lands on a later
    // page than the first the joiner replays.
    let me = owner_peer.engine.identity().to_vec();
    for i in 0..520u32 {
        let now = owner_peer.clock();
        assert!(owner_peer.engine.change(
            Change::SetNickname(pb::SetNickname {
                sealed_nickname: Default::default(),
                member: me.clone(),
                nickname: format!("n{i}"),
            }),
            now,
        ));
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while owner_peer.engine.community().unwrap().head_sequence < 520 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the owner's changes stalled"
        );
        owner_peer.run_for(Duration::from_millis(200)).await;
    }
    let joiner = Person::new();
    let mut j = Peer::of(&server, &joiner, joining()).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut loaded_not_member = false;
    while !j.engine.is_member() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the join never landed"
        );
        j.flush().await;
        loaded_not_member |= j.engine.community().is_some() && !j.engine.is_member();
        assert!(!j.engine.is_removed());
        j.step(deadline).await;
    }
    // The state an app must not take for removal did occur.
    assert!(loaded_not_member);
    assert!(!j.engine.is_removed());
}

#[tokio::test]
async fn a_member_removed_while_away_learns_it_on_signing_in_again() {
    let (server, owner, owner_peer, bob_peer, _general) = with_bob().await;
    let state = bob_peer.engine.snapshot();
    let bob = bob_peer.engine.identity();
    drop(bob_peer);
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::Kick(pb::Kick {
                member: bob.to_vec(),
                ..Default::default()
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    drop(owner_peer);
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    let mut bob_peer = Peer {
        rings: Default::default(),
        engine: Box::new(Engine::restore(&state, DOMAIN).unwrap()),
        socket,
        events: Vec::new(),
        claims: 0,
        double: Double::default(),
        clock_ahead_ms: 0,
        spaces: Vec::new(),
        space_events: Vec::new(),
        asked: Keep::Nothing,
        disk: None,
        deleted_keys: false,
        unanswered: Default::default(),
        addr: server.addr,
    };
    bob_peer
        .until(|e| matches!(e, Event::SignedIn { member: false }))
        .await;
    assert!(bob_peer.engine.is_removed());
    // No join is tried with the invite that first brought this device.
    bob_peer.run_for(Duration::from_secs(1)).await;
    assert!(!bob_peer.engine.is_member());
}

#[tokio::test]
async fn members_see_who_is_online_and_who_leaves() {
    let (_server, _owner, mut owner_peer, mut bob_peer, _general) = with_bob().await;
    let owner = owner_peer.engine.identity();
    let bob = bob_peer.engine.identity();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !(bob_peer.engine.online().contains(&owner) && bob_peer.engine.online().contains(&bob)) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bob never saw who is online"
        );
        alongside(
            &mut owner_peer,
            bob_peer.run_for(Duration::from_millis(200)),
        )
        .await;
    }
    while !owner_peer.engine.online().contains(&bob) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the owner never saw bob online"
        );
        owner_peer.run_for(Duration::from_millis(200)).await;
    }
    bob_peer.socket.close(None).await.unwrap();
    drop(bob_peer);
    while owner_peer.engine.online().contains(&bob) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "bob still shown online"
        );
        owner_peer.run_for(Duration::from_millis(200)).await;
    }
    assert!(owner_peer.engine.online().contains(&owner));
}

#[tokio::test]
async fn a_moderator_deletes_a_message_for_everyone_and_a_member_may_not() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    bob_peer.send(general, "spam").await;
    let spam = alongside(&mut bob_peer, owner_peer.text(general, "spam")).await;
    owner_peer.send(general, "the rules").await;
    let rules = alongside(&mut owner_peer, bob_peer.text(general, "the rules")).await;

    // Bob holds no Manage Messages: refused at once, nothing sent.
    let now = bob_peer.clock();
    assert!(!bob_peer.engine.change(
        Change::DeleteMessage(pb::DeleteMessage {
            channel: general,
            message_id: rules.id.to_be_bytes().to_vec(),
        }),
        now,
    ));

    let now = owner_peer.clock();
    assert!(owner_peer.engine.change(
        Change::DeleteMessage(pb::DeleteMessage {
            channel: general,
            message_id: spam.id.to_be_bytes().to_vec(),
        }),
        now,
    ));
    let gone = Event::MessageDeleted {
        channel: general,
        id: spam.id,
    };
    alongside(&mut owner_peer, bob_peer.until(|e| *e == gone)).await;

    // A later member's history holds the rules but not the deleted one.
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    let rules_seen = alongside(&mut owner_peer, carol_peer.text(general, "the rules")).await;
    assert!(rules_seen.history);
    carol_peer.run_for(Duration::from_secs(1)).await;
    assert!(
        !carol_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "spam"))
    );
}

impl Peer {
    /// Opens `space` on this connection, with an engine for `person` set
    /// to `intent`.
    fn open(&mut self, person: &Person, space: u64, intent: Intent) {
        let keys = keys_for(person, &person.device, person.document(1, vec![]));
        let mut engine = Engine::in_space(keys, DOMAIN, space, intent).unwrap();
        engine.open_space(self.clock());
        self.spaces.push(engine);
    }

    fn in_space(&mut self, space: u64) -> &mut Engine {
        self.spaces
            .iter_mut()
            .find(|e| e.space() == space)
            .unwrap_or_else(|| panic!("space {space} not opened"))
    }

    /// As [`Peer::until`], for an event of `space`'s engine.
    async fn until_in(&mut self, space: u64, pick: impl Fn(&Event) -> bool) -> Event {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            self.flush().await;
            if let Some(i) = self
                .space_events
                .iter()
                .position(|(s, e)| *s == space && pick(e))
            {
                return self.space_events.remove(i).1;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no matching event in space {space} within 20 s; seen {:?}",
                self.space_events
            );
            self.step(deadline).await;
        }
    }

    async fn text_in(&mut self, space: u64, channel: u64, body: &str) -> Text {
        let Event::Message(m) = self
            .until_in(
                space,
                |e| matches!(e, Event::Message(m) if m.channel == channel && m.text == body),
            )
            .await
        else {
            unreachable!()
        };
        *m
    }
}

/// The owner of a set-up server, a home account there, starts a group
/// conversation inviting Bob, who is no member of the community; both
/// reach its channel. Returns the space and the channel.
async fn group_conversation() -> (TestServer, Person, Peer, u64, Peer, u64, u64) {
    group_conversation_with(&Person::new()).await
}

/// As [`group_conversation`], with `bob` as Bob.
async fn group_conversation_with(bob: &Person) -> (TestServer, Person, Peer, u64, Peer, u64, u64) {
    let (server, owner, mut owner_peer, general) = set_up().await;
    make_home_account(&server, &owner, "owner").await;
    let now = owner_peer.clock();
    owner_peer.engine.create_space(pb::SpaceKind::Group, now);
    let Event::SpaceCreated { space } = owner_peer
        .until(|e| matches!(e, Event::SpaceCreated { .. }))
        .await
    else {
        unreachable!()
    };
    let start = Intent::Start {
        kind: pb::SpaceKind::Group,
        name: "chat".into(),
        timer: 0,
        invitees: vec![(bob.id(), b"for-bob".to_vec())],
    };
    owner_peer.open(&owner, space, start);
    let Event::ChannelReady { channel: chat } = owner_peer
        .until_in(space, |e| matches!(e, Event::ChannelReady { .. }))
        .await
    else {
        unreachable!()
    };
    let mut bob_peer = Peer::of(&server, bob, Intent::SignIn).await;
    let join = Intent::Join {
        invite_code: b"for-bob".to_vec(),
    };
    bob_peer.open(bob, space, join);
    let ready = Event::ChannelReady { channel: chat };
    alongside(&mut owner_peer, bob_peer.until_in(space, |e| *e == ready)).await;
    (server, owner, owner_peer, general, bob_peer, space, chat)
}

/// One founded with a timer has it before there is a channel to write in.
#[tokio::test]
async fn a_direct_conversation_can_start_with_a_timer() {
    let (server, owner, mut peer, _general) = set_up().await;
    make_home_account(&server, &owner, "owner").await;
    assert_eq!(peer.engine.max_file(), 100_000_000);
    let now = peer.clock();
    peer.engine.create_space(pb::SpaceKind::Direct, now);
    let Event::SpaceCreated { space } = peer
        .until(|e| matches!(e, Event::SpaceCreated { .. }))
        .await
    else {
        unreachable!()
    };
    let start = Intent::Start {
        kind: pb::SpaceKind::Direct,
        name: "chat".into(),
        timer: 30 * 86_400,
        invitees: vec![(Person::new().id(), b"for-bob".to_vec())],
    };
    peer.open(&owner, space, start.clone());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(c) = peer.in_space(space).community()
            && !c.channels.is_empty()
        {
            assert_eq!(c.message_timer, 30 * 86_400);
            break;
        }
        peer.flush().await;
        peer.step(deadline).await;
    }
    peer.until_in(space, |e| matches!(e, Event::ChannelReady { .. }))
        .await;
    assert!(peer.in_space(space).is_set_up(&start));
    assert_eq!(peer.in_space(space).max_file(), 100_000_000);
}

#[tokio::test]
async fn a_group_conversation_carries_texts_apart_from_the_community() {
    let (_server, _owner, mut owner_peer, general, mut bob_peer, space, chat) =
        group_conversation().await;
    assert_eq!(
        chat, general,
        "one channel id in both: only the space tells them apart"
    );
    let c = owner_peer.in_space(space).community().unwrap();
    assert_eq!(c.kind, pb::SpaceKind::Group);

    let now = owner_peer.clock();
    owner_peer.engine.send_text(general, "community only", now);
    owner_peer.text(general, "community only").await;
    let now = owner_peer.clock();
    owner_peer.in_space(space).send_text(chat, "hello Bob", now);
    owner_peer.text_in(space, chat, "hello Bob").await;
    alongside(&mut owner_peer, bob_peer.text_in(space, chat, "hello Bob")).await;
    let now = bob_peer.clock();
    bob_peer.in_space(space).send_text(chat, "hi", now);
    alongside(&mut bob_peer, owner_peer.text_in(space, chat, "hi")).await;

    // Neither engine shows the other's texts, even under the same channel id.
    owner_peer.run_for(Duration::from_millis(500)).await;
    bob_peer.run_for(Duration::from_millis(500)).await;
    let shown = |events: &[Event], body: &str| {
        events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == body))
    };
    let space_events: Vec<Event> = owner_peer
        .space_events
        .iter()
        .chain(&bob_peer.space_events)
        .map(|(_, e)| e.clone())
        .collect();
    assert!(!shown(&space_events, "community only"));
    assert!(!shown(&owner_peer.events, "hi") && !shown(&owner_peer.events, "hello Bob"));
    assert!(!shown(&bob_peer.events, "community only"));
    assert!(!bob_peer.engine.is_member());
}

/// In a conversation nobody has written in, a new device reads the names from
/// whoever lets it in, also where that is the other person.
#[tokio::test]
async fn a_new_device_reads_a_conversation_s_names_before_anyone_writes() {
    let bob = Person::new();
    let (server, _, mut owner_peer, _, bob_peer, space, chat) = group_conversation_with(&bob).await;
    let named = |e: &Engine| {
        let shown = e.shown_community().unwrap();
        shown.name == "chat" && !shown.channels[&chat].name.starts_with('…')
    };
    let _ = away(bob_peer).await;
    let phone_key = SigningKey::generate();
    let document = document_listing(&bob, &[&bob.device, &phone_key], 2);
    let keys = || keys_for(&bob, &phone_key, document.clone());
    let mut phone = Peer::connect(&server, keys(), Intent::SignIn).await;
    let mut engine = Engine::in_space(keys(), DOMAIN, space, Intent::SignIn).unwrap();
    engine.open_space(phone.clock());
    phone.spaces.push(engine);
    let ready = Event::ChannelReady { channel: chat };
    alongside(&mut owner_peer, phone.until_in(space, |e| *e == ready)).await;
    assert!(named(phone.in_space(space)));
}

/// The server gives a conversation's messages out without their sender:
/// readers know it from inside each, live and in history, and each person
/// deletes their own, from any of their devices, and nobody else's.
#[tokio::test]
async fn a_conversation_s_readers_know_who_wrote_what_comes_with_no_sender() {
    let (server, owner, mut owner_peer, _general, mut bob_peer, space, chat) =
        group_conversation().await;
    let now = owner_peer.clock();
    owner_peer.in_space(space).send_text(chat, "from her", now);
    let hers = alongside(&mut owner_peer, bob_peer.text_in(space, chat, "from her")).await;
    assert_eq!(hers.sender, owner.id());
    let now = bob_peer.clock();
    bob_peer.in_space(space).send_text(chat, "from him", now);
    let his = alongside(&mut bob_peer, owner_peer.text_in(space, chat, "from him")).await;
    assert_ne!(his.sender, owner.id());
    let answers = [
        pb::content::Kind::Reaction(pb::Reaction {
            target: hers.id,
            emoji: "👍".into(),
            target_ref: hers.reference.to_vec(),
            ..Default::default()
        }),
        pb::content::Kind::Edit(pb::Edit {
            target: his.id,
            target_ref: his.reference.to_vec(),
            body: "from him, edited".into(),
            ..Default::default()
        }),
    ];
    for kind in answers {
        let content = pb::Content { kind: Some(kind) };
        let now = bob_peer.clock();
        bob_peer
            .in_space(space)
            .send_content(chat, content, None, now);
    }
    let edited = |e: &Event| matches!(e, Event::Message(m) if m.text == "from him, edited" && m.sender == his.sender);
    alongside(&mut bob_peer, owner_peer.until_in(space, edited)).await;

    // Her other device reads it all from what is stored.
    let phone_key = SigningKey::generate();
    let document = document_listing(&owner, &[&owner.device, &phone_key], 2);
    let keys = || keys_for(&owner, &phone_key, document.clone());
    let mut phone = Peer::connect(&server, keys(), Intent::SignIn).await;
    let mut engine = Engine::in_space(keys(), DOMAIN, space, Intent::SignIn).unwrap();
    engine.open_space(phone.clock());
    phone.spaces.push(engine);
    for (text, sender) in [("from her", hers.sender), ("from him", his.sender)] {
        let read = alongside(&mut owner_peer, phone.text_in(space, chat, text)).await;
        assert_eq!(read.sender, sender);
    }

    // It can't delete his, and deletes hers for everyone.
    for text in [&his, &hers] {
        let named = [(text.id, text.reference)];
        let now = phone.clock();
        phone
            .in_space(space)
            .delete_message(chat, &named, None, Signing::Known, now);
    }
    phone
        .until_in(
            space,
            |e| matches!(e, Event::DeletionRefused { id, .. } if *id == his.id),
        )
        .await;
    alongside(&mut phone, bob_peer.until_in(space, |e| deletes(e, &hers))).await;
    let left: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM messages WHERE space = $1 AND id = ANY($2)")
            .bind(space as i64)
            .bind([hers.id as i64, his.id as i64])
            .fetch_all(&server.pool)
            .await
            .unwrap();
    assert_eq!(left, [his.id as i64]);

    let named: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE space = $1 AND sender_device <> ''",
    )
    .bind(space as i64)
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(named, 0, "messages stored with their sender");
}

#[tokio::test]
async fn a_conversation_invite_admits_only_the_invitee() {
    let (server, _owner, mut owner_peer, _general, _bob_peer, space, _chat) =
        group_conversation().await;
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, Intent::SignIn).await;
    let join = Intent::Join {
        invite_code: b"for-bob".to_vec(),
    };
    carol_peer.open(&carol, space, join);
    alongside(
        &mut owner_peer,
        carol_peer.until_in(space, |e| matches!(e, Event::AdmissionRefused { .. })),
    )
    .await;
    assert!(!carol_peer.in_space(space).is_member());
}

/// The owner's page closes once a conversation's founding lands, before
/// its channel and invite, which were queued in memory only, are sent.
/// Reopened from its snapshots and given the start again, as the app does
/// while an invite is still to send, the engine adds both, and Bob joins.
/// Reopened once more after they landed, it adds nothing twice.
#[tokio::test]
async fn a_conversation_reopened_right_after_its_founding_still_invites_its_people() {
    let (server, owner, mut owner_peer, _general) = set_up().await;
    make_home_account(&server, &owner, "owner").await;
    let now = owner_peer.clock();
    owner_peer.engine.create_space(pb::SpaceKind::Group, now);
    let Event::SpaceCreated { space } = owner_peer
        .until(|e| matches!(e, Event::SpaceCreated { .. }))
        .await
    else {
        unreachable!()
    };
    let bob = Person::new();
    let start = Intent::Start {
        kind: pb::SpaceKind::Group,
        name: "chat".into(),
        timer: 0,
        invitees: vec![(bob.id(), b"for-bob".to_vec())],
    };
    owner_peer.open(&owner, space, start.clone());
    // Nothing is sent after the frame that lands the founding.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !owner_peer.in_space(space).is_member() {
        owner_peer.flush().await;
        owner_peer.step(deadline).await;
    }

    let reopen = async |peer: Peer| {
        let state = peer.engine.snapshot();
        let space_state = peer.spaces[0].snapshot();
        let mut socket = peer.socket;
        socket.close(None).await.unwrap();
        let engine = Engine::restore(&state, DOMAIN).unwrap();
        let mut peer = Peer::connect_engine(&server, engine, Double::default()).await;
        let mut restored = Engine::restore(&space_state, DOMAIN).unwrap();
        restored.open_space(peer.clock());
        peer.spaces.push(restored);
        peer.until_in(space, |e| *e == Event::SignedIn { member: true })
            .await;
        peer.in_space(space).resume_setup(start.clone());
        peer
    };
    let mut owner_peer = reopen(owner_peer).await;
    let Event::ChannelReady { channel: chat } = owner_peer
        .until_in(space, |e| matches!(e, Event::ChannelReady { .. }))
        .await
    else {
        unreachable!()
    };
    let mut bob_peer = Peer::of(&server, &bob, Intent::SignIn).await;
    let join = Intent::Join {
        invite_code: b"for-bob".to_vec(),
    };
    bob_peer.open(&bob, space, join);
    let ready = Event::ChannelReady { channel: chat };
    alongside(&mut owner_peer, bob_peer.until_in(space, |e| *e == ready)).await;

    let mut owner_peer = reopen(owner_peer).await;
    owner_peer.run_for(Duration::from_millis(500)).await;
    let c = owner_peer.in_space(space).community().unwrap();
    assert_eq!((c.channels.len(), c.invites.len()), (1, 1));
    let failed = |e: &(u64, Event)| matches!(e.1, Event::Failed { .. });
    assert!(
        !owner_peer.space_events.iter().any(failed),
        "{:?}",
        owner_peer.space_events
    );
}

/// The channel's keys alone show nobody's text: its sender was a member at
/// the time.
#[tokio::test]
async fn a_text_is_shown_only_from_someone_who_was_a_member_then() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let group = meddler.group.as_mut().unwrap();
    group.carry(general, group.start(), group.start(), vec![]);
    let group = &*group;
    let now = now_ms() / 1000;
    let seal = |device: &moose_e2ee::encryption::Device, body: &str| {
        let content = pb::Content {
            kind: Some(pb::content::Kind::Text(pb::Text {
                body: body.into(),
                ..Default::default()
            })),
        };
        device.seal(group, content, None, now).unwrap()
    };
    let mut raw = meddler.raw;
    let mut texts = Vec::new();
    let nobody = device(&Person::new());
    for (device, body) in [
        (&meddler.device, "from a member"),
        (&meddler.device, "dated after the kick"),
        (&nobody, "from nobody"),
    ] {
        let send = pb::SendMessage {
            channel: general,
            epoch: group.epoch(),
            envelope: seal(device, body),
            send_id: vec![texts.len() as u8; 16],
            ..Default::default()
        };
        let sent = raw.request(Request::SendMessage(send)).await.unwrap();
        let Reply::MessageAccepted(sent) = sent else {
            panic!("{sent:?}");
        };
        texts.push(sent.id);
    }
    let kick = Change::Kick(pb::Kick {
        member: meddler.id.to_vec(),
        ..Default::default()
    });
    let mut admin = Client::login(&server, &owner).await.0;
    let kick = admin.entry(&owner.identity, kick).await;
    admin.submit(kick).await.unwrap();
    sqlx::query("UPDATE messages SET server_time = server_time + 3600 WHERE id = $1")
        .bind(texts[1] as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    owner_peer.send(general, "kicked").await;
    alongside(&mut owner_peer, bob_peer.text(general, "kicked")).await;

    let late = pb::event::Event::Message(pb::StoredMessage {
        id: 900_000,
        channel: general,
        epoch: group.epoch() + 1,
        envelope: seal(&meddler.device, "written after the kick"),
        server_time: now,
        ..Default::default()
    });
    let frame = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event { event: Some(late) })),
        space: 0,
    };
    let clock = bob_peer.clock();
    bob_peer
        .engine
        .receive(&frame.encode_to_vec(), clock)
        .unwrap();
    bob_peer.run_for(Duration::from_millis(300)).await;
    assert!(!bob_peer.heard("written after the kick"));

    // Who joins later reads the history.
    let mut carol_peer = Peer::of(&server, &Person::new(), joining()).await;
    alongside(&mut owner_peer, carol_peer.text(general, "from a member")).await;
    alongside(&mut owner_peer, carol_peer.run_for(Duration::from_secs(1))).await;
    assert!(!carol_peer.heard("from nobody"));
    assert!(!carol_peer.heard("dated after the kick"));
}

/// Bob names `change`, which the server refuses, in the group: the owner
/// goes on sending. An `older` server answers for good where this one says
/// to wait.
async fn passed_on_in_a_group(older: bool, change: impl Fn(&Community, u64) -> Change) {
    let bob = Person::new();
    let (server, owner, mut owner_peer, _, mut bob_peer, space, chat) =
        group_conversation_with(&bob).await;
    owner_peer.double.refuse_relays = older;
    let (mut admin, _) = Client::login(&server, &owner).await;
    admin.open_space(space).await.unwrap();
    let everyone = moose_core::community::EVERYONE;
    let held = owner_peer.in_space(space).community().unwrap().roles[&everyone].permissions;
    let naming = Change::EditRole(pb::EditRole {
        role: everyone,
        permissions: Some((held | moose_core::permissions::Permissions::MANAGE_SERVER).0),
        ..Default::default()
    });
    let entry = admin.entry(&owner.identity, naming).await;
    admin.submit(entry).await.unwrap();
    owner_peer.run_for(Duration::from_secs(1)).await;
    bob_peer.run_for(Duration::from_secs(1)).await;

    let c = bob_peer.in_space(space).community().unwrap().clone();
    let odd = sign_entry(
        &bob.identity,
        c.head_sequence + 1,
        Some(c.head_hash),
        now_ms() / 1000,
        change(&c, space),
    );
    let event = pb::event::Event::EntryAppended(odd);
    let frame = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event { event: Some(event) })),
        space,
    };
    let now = bob_peer.clock();
    let bobs = bob_peer.in_space(space);
    bobs.receive(&frame.encode_to_vec(), now).unwrap();
    bobs.send_text(chat, "hello", now);
    let settled = |e: &Event| {
        matches!(
            e,
            Event::Notice(Notice::InvalidState { .. } | Notice::HidingChanges)
        )
    };
    let told = alongside(&mut bob_peer, owner_peer.until_in(space, settled)).await;
    assert!(
        matches!(told, Event::Notice(Notice::InvalidState { .. })),
        "{told:?}"
    );
    let now = owner_peer.clock();
    owner_peer
        .in_space(space)
        .send_text(chat, "still here", now);
    alongside(&mut owner_peer, bob_peer.text_in(space, chat, "still here")).await;
}

/// Everyone in a group may name it, by a permission that in a community
/// also covers how long messages are kept.
#[tokio::test]
async fn a_group_member_passing_on_a_setting_the_server_refuses_stops_no_one() {
    let setting = |_: &Community, _| {
        Change::SetCommunity(pb::SetCommunity {
            retention_days: Some(1),
            ..Default::default()
        })
    };
    passed_on_in_a_group(false, setting).await;
}

/// Everyone in a group may move it, and its server decides where to.
#[tokio::test]
async fn a_group_member_passing_on_a_move_the_server_refuses_stops_no_one() {
    let stay = |c: &Community, space| {
        Change::HubMove(pb::HubMove {
            space,
            to_domain: DOMAIN.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: c.head_sequence,
            reachability: vec![],
        })
    };
    for older in [false, true] {
        passed_on_in_a_group(older, stay).await;
    }
}

// -- Calls ----------------------------------------------------------------------

/// A server set up as [`set_up`] does, with LiveKit settings (no LiveKit
/// answers: a call's keys need only the settings), and its "General" voice
/// channel's id.
async fn set_up_with_calls() -> (TestServer, Person, Peer, u64) {
    let server = TestServer::start_configured(fresh_database().await, |config| {
        config.livekit = Some(moose_server::config::LiveKitConfig {
            public_url: "ws://127.0.0.1:9".into(),
            api_url: "http://127.0.0.1:9".into(),
            api_key: "moose".into(),
            api_secret: "a-test-secret-of-at-least-32-chars".into(),
        });
    })
    .await;
    let owner = Person::new();
    let intent = Intent::Found {
        claim_token: server.claim_token.clone().unwrap(),
        name: "Friends".into(),
        invite_code: b"welcome".to_vec(),
    };
    let mut peer = Peer::of(&server, &owner, intent).await;
    peer.until(|e| matches!(e, Event::ChannelReady { .. }))
        .await;
    let voice = peer.voice_channel();
    (server, owner, peer, voice)
}

impl Peer {
    fn voice_channel(&self) -> u64 {
        let c = self.engine.community().unwrap();
        *c.channels
            .iter()
            .find(|(_, ch)| ch.kind == moose_core::community::ChannelKind::Voice)
            .unwrap()
            .0
    }

    fn device_key(&self) -> PublicKey {
        self.engine.device_key()
    }

    /// Joins the call and waits for its token.
    async fn join_call(&mut self, channel: u64) {
        self.engine.join_call(channel, "", self.clock());
        self.until(|e| matches!(e, Event::CallToken { channel: c, .. } if *c == channel))
            .await;
    }

    fn room(&mut self, channel: u64, devices: &[PublicKey]) {
        let now = self.clock();
        self.engine.call_room(channel, devices, now);
    }
}

/// Alice's key change made on a new device: its keys, and the statement
/// her recovery key signed.
fn changed_keys(alice: &Person) -> (Keys, Signed) {
    let identity = SigningKey::generate();
    let device = SigningKey::generate();
    let certificate = issue_device_certificate(&identity, device.public(), "Laptop", 1);
    let (statement, document) = moose_core::identity::rotate_identity(
        &alice.recovery,
        &alice.document(1, vec![]),
        &identity,
        &certificate,
        now_ms() / 1000,
    )
    .unwrap();
    (
        Keys {
            identity,
            device,
            document,
            certificate,
        },
        statement,
    )
}

#[tokio::test]
async fn a_key_change_moves_a_member_to_new_keys_that_read_what_follows() {
    // Bans extend to networks, so the server keeps the member's network.
    let (server, owner, mut owner_peer, general) =
        set_up_configured(|c| c.network_bans = true).await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    owner_peer.send(general, "before the change").await;
    alongside(&mut owner_peer, laptop.text(general, "before the change")).await;

    let (keys, statement) = changed_keys(&alice);
    let new_key = keys.identity.public();
    // The browser making the change hands its new engine the keys it held,
    // as the app does.
    let mut engine = Engine::new(
        keys,
        DOMAIN,
        Intent::Rotate {
            statement: statement.clone(),
        },
    )
    .unwrap();
    engine.inherit_keys(laptop.engine.epoch_keys());
    let mut moved = Peer::connect_engine(&server, engine, Double::default()).await;
    // It takes the membership before any member hears of it.
    moved.run_for(Duration::from_secs(2)).await;
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, moved.ready(general)),
    )
    .await;
    // Members added it: the keys it inherited started no group of its own.
    let start: i64 = sqlx::query_scalar("SELECT start_epoch FROM groups WHERE channel = $1")
        .bind(general as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(start, 0);
    let c = moved.engine.community().unwrap();
    assert!(c.is_member(&new_key));
    assert!(!c.is_member(&alice.id()));
    // The old device hears that its keys were changed.
    // It carries the statement, for the app to check against the
    // recovery key its own document pins.
    laptop
        .until(|e| matches!(e, Event::KeysChanged { statement: s } if *s == statement))
        .await;
    assert!(
        !owner_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::KeysChanged { .. }))
    );

    // Members hear whose keys moved where, to follow a friend.
    let old_key = alice.id();
    owner_peer
        .until(|e| matches!(e, Event::MemberKeysChanged { old, new } if *old == old_key && *new == new_key))
        .await;
    assert!(
        !laptop
            .events
            .iter()
            .any(|e| matches!(e, Event::MemberKeysChanged { .. }))
    );

    // The new device reads what follows, and history by keyring.
    owner_peer
        .engine
        .send_text(general, "after the change", now_ms());
    let (_, got) = tokio::join!(
        owner_peer.text(general, "after the change"),
        moved.text(general, "after the change")
    );
    assert_eq!(got.sender, owner.id());
    let old = alongside(&mut owner_peer, moved.text(general, "before the change")).await;
    assert!(old.history);
    laptop.run_for(Duration::from_secs(2)).await;
    assert!(
        !laptop
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "after the change"))
    );

    // The server moved her network to the new key.
    let presence: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT identity_key FROM member_presence WHERE space = 0 AND identity_key = ANY($1)",
    )
    .bind(vec![alice.id().to_vec(), new_key.to_vec()])
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(presence, vec![new_key.to_vec()]);
}

#[tokio::test]
async fn an_only_member_changing_keys_goes_on_in_a_group_of_its_own_and_keeps_its_history() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    owner_peer.send(general, "before the change").await;
    let (keys, statement) = changed_keys(&owner);
    let mut engine = Engine::new(keys, DOMAIN, Intent::Rotate { statement }).unwrap();
    engine.inherit_keys(owner_peer.engine.epoch_keys());
    // The old device goes: no device but the new one may read here.
    drop(owner_peer);
    let mut moved = Peer::connect_engine(&server, engine, Double::default()).await;
    moved.ready(general).await;
    let old = moved.text(general, "before the change").await;
    assert!(old.history);
    moved.send(general, "after the change").await;

    // Its group is the channel's: a newcomer is added to it, and reads both
    // through its keyring.
    let mut bob = Peer::of(&server, &Person::new(), joining()).await;
    alongside(&mut moved, bob.ready(general)).await;
    alongside(&mut moved, bob.text(general, "after the change")).await;
    let old = alongside(&mut moved, bob.text(general, "before the change")).await;
    assert!(old.history);
}

#[tokio::test]
async fn a_key_change_always_beaten_says_to_change_keys_again() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let (keys, statement) = changed_keys(&alice);
    let mut moved = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
    moved.double.short_heads.set(usize::MAX);
    let Event::AdmissionRefused { message } = moved
        .until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await
    else {
        unreachable!()
    };
    assert!(message.contains("Try changing keys again"), "{message}");
}

#[tokio::test]
async fn a_key_change_beaten_by_another_entry_is_signed_again_on_the_new_head() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let (keys, statement) = changed_keys(&alice);
    let mut moved = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
    moved.double.short_heads.set(1);
    alongside(&mut owner_peer, moved.ready(general)).await;
    assert!(moved.engine.is_member());
    assert!(
        !moved
            .events
            .iter()
            .any(|e| matches!(e, Event::AdmissionRefused { .. }))
    );
}

#[tokio::test]
async fn a_key_change_where_the_old_identity_is_no_member_is_refused() {
    let (server, _owner, _owner_peer, _) = set_up().await;
    let alice = Person::new();
    // Alice was never a member here: nothing moves.
    let (keys, statement) = changed_keys(&alice);
    let mut moved = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
    moved
        .until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await;
    assert!(!moved.engine.is_member());
}

// -- Groups shared by readers -------------------------------------------------

/// As [`set_up`], on a server whose text channels share groups by readers,
/// with a second text channel "random" open to everyone.
async fn set_up_shared() -> (TestServer, Person, Peer, u64, u64) {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.group_mode = moose_core::encryption::GroupMode::Shared;
    })
    .await;
    let owner = Person::new();
    let intent = Intent::Found {
        claim_token: server.claim_token.clone().unwrap(),
        name: "Friends".into(),
        invite_code: b"welcome".to_vec(),
    };
    let mut peer = Peer::of(&server, &owner, intent).await;
    peer.until(|e| matches!(e, Event::ChannelReady { .. }))
        .await;
    let general = peer.channel("general");
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("random")).await;
    admin.submit(entry).await.unwrap();
    let random = peer.channel_after("random").await;
    peer.ready(random).await;
    (server, owner, peer, general, random)
}

#[tokio::test]
async fn channels_with_the_same_readers_share_one_group_that_a_join_commits_once() {
    let (server, _owner, mut owner_peer, general, random) = set_up_shared().await;
    owner_peer.send(general, "in general").await;
    owner_peer.send(random, "in random").await;
    let before = owner_peer.double.commits;

    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    // One group holds both channels, so adding Bob took one commit.
    assert_eq!(owner_peer.double.commits - before, 1);

    // Each channel keeps keys of its own, from the group's one epoch key.
    let keys = owner_peer.engine.epoch_keys();
    let (g, r) = (
        keys[&general].last().unwrap(),
        keys[&random].last().unwrap(),
    );
    assert_eq!(r.epoch, g.epoch);
    assert_ne!(r.key, g.key);

    // Both channels carry texts both ways, and history before the join.
    bob_peer.engine.send_text(random, "bob in random", now_ms());
    alongside(&mut bob_peer, owner_peer.text(random, "bob in random")).await;
    owner_peer
        .engine
        .send_text(general, "owner in general", now_ms());
    alongside(&mut owner_peer, bob_peer.text(general, "owner in general")).await;
    let old = alongside(&mut owner_peer, async {
        (
            bob_peer.text(general, "in general").await,
            bob_peer.text(random, "in random").await,
        )
    })
    .await;
    assert!(old.0.history && old.1.history);
}

#[tokio::test]
async fn a_channel_closed_to_a_member_splits_off_and_joins_again_when_opened() {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(random)).await;

    // Only the owner may view #random now: it moves to a group of its own.
    make_private(&server, &owner, random, owner.id()).await;
    owner_peer.engine.send_text(random, "owner only", now_ms());
    alongside(&mut bob_peer, owner_peer.text(random, "owner only")).await;
    owner_peer
        .engine
        .send_text(general, "still shared", now_ms());
    alongside(&mut owner_peer, bob_peer.text(general, "still shared")).await;
    assert!(
        !bob_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "owner only"))
    );

    // Opened to everyone again, it merges back, and Bob reads there again.
    let (mut admin, _) = Client::login(&server, &owner).await;
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(random)),
                subject: Some(pb::set_overwrite::Subject::Role(
                    moose_core::community::EVERYONE,
                )),
                allow: view,
                deny: 0,
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    alongside(&mut owner_peer, bob_peer.ready(random)).await;
    owner_peer.engine.send_text(random, "open again", now_ms());
    alongside(&mut owner_peer, bob_peer.text(random, "open again")).await;
    bob_peer.engine.send_text(random, "bob is back", now_ms());
    alongside(&mut bob_peer, owner_peer.text(random, "bob is back")).await;

    // Closed again to all but the owner and Bob (Carol joins, so that is
    // not everyone), it splits off under the name its first split took,
    // whose group the server keeps at the epoch it stopped at; neither
    // device was left out of a group, and neither reads alone.
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;
    drop(carol_peer);
    make_private(&server, &owner, random, bob.id()).await;
    owner_peer.engine.send_text(random, "split again", now_ms());
    alongside(&mut owner_peer, bob_peer.text(random, "split again")).await;
}

#[tokio::test]
async fn a_joiner_names_groups_as_the_server_does_where_its_own_start_would_differ() {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    // #general's group holds #random; once #general is deleted, it keeps
    // #general's id as its name, which a device starting from the state
    // after the deletion couldn't work out alone.
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::DeleteChannel(pb::DeleteChannel { channel: general }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    owner_peer.send(random, "after the deletion").await;

    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(random)).await;
    owner_peer.engine.send_text(random, "hello bob", now_ms());
    alongside(&mut owner_peer, bob_peer.text(random, "hello bob")).await;
    bob_peer.engine.send_text(random, "hello owner", now_ms());
    alongside(&mut bob_peer, owner_peer.text(random, "hello owner")).await;
}

/// The same for a new device of someone who is a member already, also where
/// its app is closed before anyone let it into a group and the groups change
/// until it is opened again: the names it learnt are kept, so that the server
/// is asked for them once.
#[tokio::test]
async fn a_members_new_device_names_groups_as_the_server_does_and_keeps_the_names() {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(random)).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let gone = Change::DeleteChannel(pb::DeleteChannel { channel: general });
    let entry = admin.entry(&owner.identity, gone).await;
    admin.submit(entry).await.unwrap();
    owner_peer.send(random, "after the deletion").await;
    alongside(&mut owner_peer, laptop.text(random, "after the deletion")).await;
    let owner_state = away(owner_peer).await;
    let laptop_state = away(laptop).await;

    let phone_key = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let keys = keys_for(&alice, &phone_key, document);
    let mut phone = Peer::connect(&server, keys, Intent::SignIn).await;
    phone.run_for(Duration::from_secs(1)).await;
    assert_eq!(phone.double.groups_asked, 1);
    let state = away(phone).await;
    let saved = pb::ClientState::decode(state.as_slice()).unwrap();
    assert!(saved.saved_groups.is_empty(), "nobody let it in");
    let names: Vec<_> = saved.names.iter().map(|g| (g.group, &g.channels)).collect();
    assert_eq!(names, [(general, &vec![random])]);

    // Two more channels, one of them closed to Alice: two groups now.
    let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
    let mut laptop = opened_from(&server, &laptop_state, 0, Double::default()).await;
    for name in ["third", "closed"] {
        let entry = admin.entry(&owner.identity, create_channel(name)).await;
        admin.submit(entry).await.unwrap();
    }
    let third = alongside(&mut laptop, owner_peer.channel_after("third")).await;
    let closed = alongside(&mut laptop, owner_peer.channel_after("closed")).await;
    make_private(&server, &owner, closed, owner.id()).await;

    let mut phone = opened_from(&server, &state, 0, Double::default()).await;
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, async {
            phone.ready(random).await;
            phone.ready(third).await;
        }),
    )
    .await;
    assert_eq!(phone.double.groups_asked, 0, "it kept the names");
    for channel in [random, third] {
        let (to, from) = (format!("to {channel}"), format!("from {channel}"));
        owner_peer.engine.send_text(channel, &to, now_ms());
        let both = async { tokio::join!(phone.text(channel, &to), laptop.text(channel, &to)) };
        alongside(&mut owner_peer, both).await;
        phone.engine.send_text(channel, &from, now_ms());
        let both =
            async { tokio::join!(owner_peer.text(channel, &from), laptop.text(channel, &from)) };
        alongside(&mut phone, both).await;
    }
}

#[tokio::test]
async fn a_restored_engine_keeps_its_place_in_a_shared_group() {
    let (server, _owner, mut owner_peer, general, random) = set_up_shared().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    owner_peer.send(random, "before the reload").await;
    alongside(&mut owner_peer, bob_peer.text(random, "before the reload")).await;

    let mut bob_peer = reconnect(&server, bob_peer, 0, Double::default()).await;
    owner_peer
        .engine
        .send_text(general, "after the reload", now_ms());
    alongside(&mut owner_peer, bob_peer.text(general, "after the reload")).await;
    bob_peer
        .engine
        .send_text(random, "bob after the reload", now_ms());
    alongside(
        &mut bob_peer,
        owner_peer.text(random, "bob after the reload"),
    )
    .await;
    // Nothing was rejoined: the restored group carried on.
    assert_eq!(bob_peer.claims, 0);
}

/// Where Bob's app is closed as the group lets him in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LetIn {
    /// Before the server said which channels the group carries.
    Joined,
    /// Once it did.
    Carried,
}

/// Bob's app is closed as he is let into the channels' group, and opened
/// again after the group changed. New members see no history, so nobody can
/// give him the keys he lacks.
#[tokio::test]
async fn a_device_closed_as_soon_as_it_is_in_a_group_reads_what_was_said_while_it_was() {
    for (closed, replaced) in [
        (LetIn::Joined, true),
        (LetIn::Joined, false),
        (LetIn::Carried, true),
        (LetIn::Carried, false),
    ] {
        println!("closed: {closed:?}, replaced: {replaced}");
        let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
        no_history(&server, &owner, &[general, random]).await;
        let bob = Person::new();
        let mut bob_peer = Peer::of(&server, &bob, joining()).await;
        bob_peer.disk = Some(bob_peer.engine.snapshot());
        bob_peer.double.hold_segments = true;
        alongside(&mut owner_peer, bob_peer.until_held()).await;
        if closed == LetIn::Carried {
            bob_peer.asked = Keep::Nothing;
            bob_peer.release_held().await;
            alongside(&mut owner_peer, bob_peer.ready(general)).await;
            assert_eq!(bob_peer.asked, Keep::State);
        }
        let state = bob_peer.disk.take().unwrap();
        drop(bob_peer);

        owner_peer.send(general, "while he was away").await;
        if replaced {
            wedge_group(&server, &owner, general, general).await;
        } else {
            let carol_peer = Peer::of(&server, &Person::new(), joining()).await;
            owner_peer.run_for(Duration::from_secs(2)).await;
            drop(carol_peer);
        }
        owner_peer.send(random, "since the change").await;
        drop(owner_peer);

        let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
        bob_peer.text(random, "since the change").await;
        bob_peer.text(general, "while he was away").await;
        assert_eq!(groups_stored(&bob_peer.engine), 1);
    }
}

/// The same server, started again with its groups formed under `mode`.
async fn restarted_in(
    mut server: TestServer,
    mode: moose_core::encryption::GroupMode,
) -> TestServer {
    let _ = server.stop.take().unwrap().send(());
    server.task.abort();
    TestServer::start_configured(server.pool.clone(), |c| c.group_mode = mode).await
}

/// As above, but meanwhile the server is started again with its groups formed
/// the other way.
#[tokio::test]
async fn a_device_closed_as_soon_as_it_is_in_a_group_reads_it_after_the_groups_are_formed_anew() {
    use moose_core::encryption::GroupMode;
    for (from, to) in [
        (GroupMode::Shared, GroupMode::PerChannel),
        (GroupMode::PerChannel, GroupMode::Shared),
    ] {
        for frames in [0, 4, 8, 14] {
            println!("{from:?} to {to:?}, closed after {frames}");
            let (server, owner, mut owner_peer, general) = set_up_in(from).await;
            let mut admin = Client::login(&server, &owner).await.0;
            let entry = admin.entry(&owner.identity, create_channel("random")).await;
            admin.submit(entry).await.unwrap();
            let random = owner_peer.channel_after("random").await;
            owner_peer.ready(random).await;
            no_history(&server, &owner, &[general, random]).await;
            let mut bob_peer = Peer::of(&server, &Person::new(), joining()).await;
            bob_peer.disk = Some(bob_peer.engine.snapshot());
            if from == GroupMode::Shared {
                bob_peer.double.hold_segments = true;
                alongside(&mut owner_peer, bob_peer.until_held()).await;
            } else {
                alongside(&mut owner_peer, bob_peer.ready(random)).await;
                alongside(&mut owner_peer, bob_peer.ready(general)).await;
            }
            let state = bob_peer.disk.take().unwrap();
            drop(bob_peer);
            owner_peer.send(general, "while he was away").await;
            owner_peer.send(random, "there too").await;

            let owner_state = away(owner_peer).await;
            let server = restarted_in(server, to).await;
            let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
            let state = closed_after(&server, &state, frames).await;
            let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
            alongside(&mut owner_peer, async {
                bob_peer.ready(general).await;
                bob_peer.ready(random).await;
            })
            .await;
            owner_peer
                .engine
                .send_text(random, "since the change", now_ms());
            alongside(&mut owner_peer, bob_peer.text(random, "since the change")).await;
            alongside(&mut owner_peer, bob_peer.text(random, "there too")).await;
            alongside(&mut owner_peer, bob_peer.text(general, "while he was away")).await;
        }
    }
}

/// Such a switch gives nobody keys of a channel they couldn't read for a
/// while since.
#[tokio::test]
async fn groups_formed_anew_give_no_keys_of_a_channel_that_was_closed_meanwhile() {
    use moose_core::encryption::GroupMode;
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    no_history(&server, &owner, &[general, random]).await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    bob_peer.disk = Some(bob_peer.engine.snapshot());
    bob_peer.double.hold_segments = true;
    alongside(&mut owner_peer, bob_peer.until_held()).await;
    let state = bob_peer.disk.take().unwrap();
    drop(bob_peer);
    owner_peer.send(general, "while he was away").await;
    owner_peer.send(random, "there too").await;
    let bobs = || pb::set_overwrite::Subject::Member(bob.id().to_vec());
    let (view, none) = (Permissions::VIEW_CHANNEL, Permissions(0));
    overwrite(&server, &owner, random, bobs(), none, view).await;
    owner_peer.send(random, "without him").await;
    overwrite(&server, &owner, random, bobs(), none, none).await;
    owner_peer.send(random, "with him again").await;

    let owner_state = away(owner_peer).await;
    let server = restarted_in(server, GroupMode::PerChannel).await;
    let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
    let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    owner_peer
        .engine
        .send_text(random, "since the change", now_ms());
    alongside(&mut owner_peer, bob_peer.text(random, "since the change")).await;
    alongside(&mut owner_peer, bob_peer.text(general, "while he was away")).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
    assert!(!bob_peer.heard("there too"));
    assert!(!bob_peer.heard("without him"));
}

/// A server that won't say where channels start keeps nobody in a group that
/// was replaced: what was said there stays unread, and what follows is read.
#[tokio::test]
async fn a_group_whose_channels_are_never_named_is_left_all_the_same() {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    no_history(&server, &owner, &[general, random]).await;
    let mut bob_peer = Peer::of(&server, &Person::new(), joining()).await;
    bob_peer.disk = Some(bob_peer.engine.snapshot());
    bob_peer.double.hold_segments = true;
    alongside(&mut owner_peer, bob_peer.until_held()).await;
    let state = bob_peer.disk.take().unwrap();
    drop(bob_peer);
    let old = group_start(&state);
    wedge_group(&server, &owner, general, general).await;
    owner_peer.send(random, "since the change").await;

    let mut bob_peer = opened_from(&server, &state, 0, no_segments(usize::MAX)).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(12))).await;
    let state = away(bob_peer).await;
    assert!(group_start(&state) > old, "still in the group replaced");
    let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
    alongside(&mut owner_peer, bob_peer.ready(random)).await;
    owner_peer.send(random, "once it answers").await;
    alongside(&mut owner_peer, bob_peer.text(random, "once it answers")).await;
    assert_eq!(groups_stored(&bob_peer.engine), 1);
}

/// A server that fails at the first `times` questions where channels start.
fn no_segments(times: usize) -> Double {
    Double {
        refuse_segments: times,
        ..Double::default()
    }
}

/// The epoch the only group in `state` started at.
fn group_start(state: &[u8]) -> u64 {
    let state = pb::ClientState::decode(state).unwrap();
    assert_eq!(state.saved_groups.len(), 1);
    state.saved_groups[0].start
}

/// How many encryption groups `engine` keeps secrets of.
fn groups_stored(engine: &Engine) -> usize {
    let secrets = store_of(engine).into_iter().map(|(key, _)| key);
    secrets
        .filter(|key| key.starts_with(b"EpochSecrets"))
        .count()
}

/// Read Message History is denied to everyone in `channels`: a member reads
/// there what was sent while it was one, and gets no keys from others.
async fn no_history(server: &TestServer, owner: &Person, channels: &[u64]) {
    let everyone = || pb::set_overwrite::Subject::Role(moose_core::community::EVERYONE);
    for &channel in channels {
        let deny = Permissions::READ_MESSAGE_HISTORY;
        overwrite(server, owner, channel, everyone(), Permissions(0), deny).await;
    }
}

async fn overwrite(
    server: &TestServer,
    owner: &Person,
    channel: u64,
    subject: pb::set_overwrite::Subject,
    allow: Permissions,
    deny: Permissions,
) {
    let (mut admin, _) = Client::login(server, owner).await;
    let change = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(subject),
        allow: allow.0,
        deny: deny.0,
    });
    let entry = admin.entry(&owner.identity, change).await;
    admin.submit(entry).await.unwrap();
}

/// Only the owner and `members` may view `channel` from now on, and nobody
/// who stays loses it for a moment.
async fn close_to_others(server: &TestServer, owner: &Person, channel: u64, members: &[PublicKey]) {
    for member in members {
        let subject = pb::set_overwrite::Subject::Member(member.to_vec());
        let view = Permissions::VIEW_CHANNEL;
        overwrite(server, owner, channel, subject, view, Permissions(0)).await;
    }
    let everyone = pb::set_overwrite::Subject::Role(moose_core::community::EVERYONE);
    let deny = Permissions::VIEW_CHANNEL.union(Permissions::READ_MESSAGE_HISTORY);
    overwrite(server, owner, channel, everyone, Permissions(0), deny).await;
}

/// Bob, let into both channels and gone again, with what his app saved. New
/// members see no history.
async fn bob_away() -> (TestServer, Person, Peer, (u64, u64), Person, Vec<u8>) {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    no_history(&server, &owner, &[general, random]).await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    owner_peer.send(random, "before").await;
    alongside(&mut owner_peer, bob_peer.text(random, "before")).await;
    let state = away(bob_peer).await;
    (server, owner, owner_peer, (general, random), bob, state)
}

/// Somebody joins, and the channels' group takes them in.
async fn somebody_joins(server: &TestServer, owner_peer: &mut Peer, channel: u64) -> Peer {
    let mut peer = Peer::of(server, &Person::new(), joining()).await;
    alongside(owner_peer, peer.ready(channel)).await;
    peer
}

/// What the app that kept `state` has saved when it is opened and closed
/// after `frames` frames.
async fn closed_after(server: &TestServer, state: &[u8], frames: usize) -> Vec<u8> {
    let mut peer = opened_from(server, state, 0, Double::default()).await;
    peer.disk = Some(state.to_vec());
    for _ in 0..frames {
        peer.flush().await;
        let soon = tokio::time::Instant::now() + Duration::from_millis(100);
        peer.step(soon).await;
    }
    peer.disk.unwrap()
}

/// While Bob is away somebody joins, something is said, and the channel
/// moves to a group of its own. He reads it all once back, with nobody else
/// there, wherever his app is closed again on the way.
#[tokio::test]
async fn a_device_away_while_a_channel_moves_reads_what_was_said_before_it_did() {
    let (server, owner, mut owner_peer, (general, random), bob, state) = bob_away().await;
    let carol_peer = somebody_joins(&server, &mut owner_peer, random).await;
    owner_peer.send(random, "with carol").await;
    close_to_others(&server, &owner, random, &[bob.id()]).await;
    owner_peer.send(random, "moved").await;
    owner_peer.send(general, "still here").await;
    drop((owner_peer, carol_peer));

    for frames in 0..24 {
        println!("closed after {frames}");
        let state = closed_after(&server, &state, frames).await;
        let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
        bob_peer.text(random, "moved").await;
        bob_peer.text(random, "with carol").await;
        bob_peer.text(random, "before").await;
        bob_peer.text(general, "still here").await;
    }
}

/// The server fails for a moment as Bob, back again, asks where a channel made
/// meanwhile starts: he asks again, and reads it from its start.
#[tokio::test]
async fn a_server_that_fails_for_a_moment_costs_no_keys() {
    let (server, owner, mut owner_peer, (general, _), _, state) = bob_away().await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("made")).await;
    admin.submit(entry).await.unwrap();
    let made = owner_peer.channel_after("made").await;
    no_history(&server, &owner, &[made]).await;
    owner_peer.ready(made).await;
    owner_peer.send(made, "the first").await;
    let carol_peer = somebody_joins(&server, &mut owner_peer, made).await;
    owner_peer.send(made, "with carol").await;
    owner_peer.send(general, "still here").await;
    drop((owner_peer, carol_peer));
    let mut bob_peer = opened_from(&server, &state, 0, no_segments(3)).await;
    bob_peer.text(made, "with carol").await;
    bob_peer.text(made, "the first").await;
}

/// The old group's commits come once the channel is in use in its new one:
/// what they bring is read, and asked for once, not for each commit.
#[tokio::test]
async fn keys_of_many_missed_changes_ask_for_older_messages_once() {
    let (server, owner, mut owner_peer, (general, random), bob, state) = bob_away().await;
    for n in 0..8 {
        drop(somebody_joins(&server, &mut owner_peer, random).await);
        owner_peer.send(random, &format!("after {n}")).await;
    }
    close_to_others(&server, &owner, random, &[bob.id()]).await;
    owner_peer.send(random, "moved").await;
    drop(owner_peer);
    let double = Double {
        hold_commits_of: Some(general),
        ..Double::default()
    };
    let mut bob_peer = opened_from(&server, &state, 0, double).await;
    bob_peer.text(random, "moved").await;
    bob_peer.run_for(Duration::from_secs(1)).await;
    assert!(!bob_peer.heard("after 0"));
    let before = bob_peer.double.history_asked;
    bob_peer.release_held().await;
    for n in 0..8 {
        bob_peer.text(random, &format!("after {n}")).await;
    }
    bob_peer.run_for(Duration::from_secs(1)).await;
    let asked = bob_peer.double.history_asked - before;
    println!("asked {asked} times");
    assert!(asked < 16, "{asked} pages asked for");
}

/// While Bob is away a channel is made, something is said there, and somebody
/// joins, before it moves to a group of its own (`moved`) or not. He reads it
/// all once back.
#[tokio::test]
async fn a_device_away_while_a_channel_is_made_reads_it_from_its_start() {
    for moved in [false, true] {
        println!("moved: {moved}");
        let (server, owner, mut owner_peer, _, bob, state) = bob_away().await;
        let mut admin = Client::login(&server, &owner).await.0;
        let entry = admin.entry(&owner.identity, create_channel("plans")).await;
        admin.submit(entry).await.unwrap();
        let plans = owner_peer.channel_after("plans").await;
        no_history(&server, &owner, &[plans]).await;
        owner_peer.ready(plans).await;
        owner_peer.send(plans, "the first").await;
        let carol_peer = somebody_joins(&server, &mut owner_peer, plans).await;
        owner_peer.send(plans, "with carol").await;
        if moved {
            close_to_others(&server, &owner, plans, &[bob.id()]).await;
        } else {
            drop(somebody_joins(&server, &mut owner_peer, plans).await);
        }
        owner_peer.send(plans, "the last").await;
        drop((owner_peer, carol_peer));

        for frames in [0, 4, 8, 12, 16] {
            println!("closed after {frames}");
            let state = closed_after(&server, &state, frames).await;
            let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
            bob_peer.text(plans, "the last").await;
            bob_peer.text(plans, "with carol").await;
            bob_peer.text(plans, "the first").await;
        }
    }
}

/// How Bob's right to read a channel ends while he is away.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lost {
    Channel,
    /// And comes back before he does.
    ChannelForAWhile,
    Community,
}

/// While Bob is away somebody joins and something is said; then he may no
/// longer read there. He gets no key he didn't hold before.
#[tokio::test]
async fn a_device_that_may_no_longer_read_a_channel_gets_no_key_it_missed() {
    for lost in [Lost::Channel, Lost::ChannelForAWhile, Lost::Community] {
        println!("{lost:?}");
        let (server, owner, mut owner_peer, (general, random), bob, state) = bob_away().await;
        let held = Engine::restore(&state, DOMAIN).unwrap().epoch_keys()[&random].len();
        let carol_peer = somebody_joins(&server, &mut owner_peer, random).await;
        owner_peer.send(random, "with carol").await;
        match lost {
            Lost::Channel => close_to_others(&server, &owner, random, &[]).await,
            Lost::ChannelForAWhile => {
                close_to_others(&server, &owner, random, &[]).await;
                owner_peer.send(random, "without bob").await;
                close_to_others(&server, &owner, random, &[bob.id()]).await;
            }
            Lost::Community => {
                take_out(&server, &owner, &bob, 0, Gone::Kicked).await;
            }
        }
        owner_peer.send(random, "after").await;
        if lost != Lost::Community {
            owner_peer.send(general, "still here").await;
        }

        let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
        match lost {
            Lost::Channel => {
                alongside(&mut owner_peer, bob_peer.text(general, "still here")).await;
            }
            Lost::ChannelForAWhile => {
                alongside(&mut owner_peer, bob_peer.text(random, "after")).await;
            }
            Lost::Community => {}
        }
        alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
        assert!(!bob_peer.heard("with carol"), "{lost:?}");
        assert!(!bob_peer.heard("without bob"), "{lost:?}");
        // "after" was sealed at the epoch that let him back in.
        let since = usize::from(lost == Lost::ChannelForAWhile);
        let keys = &bob_peer.engine.epoch_keys()[&random];
        assert_eq!(keys.len(), held + since, "{lost:?}: {keys:?}");
        drop(carol_peer);
    }
}

/// A member who joins where history is denied holds no key from before.
#[tokio::test]
async fn a_new_member_without_history_gets_the_keys_since_the_join_alone() {
    let (server, owner, mut owner_peer, (_, random), _, _) = bob_away().await;
    owner_peer.send(random, "before dave").await;
    let epoch = owner_peer.engine.epoch_keys()[&random]
        .last()
        .unwrap()
        .epoch;
    let mut dave_peer = somebody_joins(&server, &mut owner_peer, random).await;
    close_to_others(&server, &owner, random, &[dave_peer.engine.identity()]).await;
    owner_peer.send(random, "moved").await;
    alongside(&mut owner_peer, dave_peer.text(random, "moved")).await;
    alongside(&mut owner_peer, dave_peer.run_for(Duration::from_secs(1))).await;
    assert!(!dave_peer.heard("before dave"));
    let keys = &dave_peer.engine.epoch_keys()[&random];
    assert!(keys.iter().all(|k| k.epoch > epoch), "{keys:?}");
}

/// Bob reads old messages with the keys another member sent, and his app is
/// closed at once. Nobody would send them again: he may no longer read what
/// was sent before he joined.
#[tokio::test]
async fn keys_from_another_member_are_saved_as_soon_as_a_message_opens_with_them() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    owner_peer.send(general, "before bob").await;
    let mut bob_peer = Peer::of(&server, &Person::new(), joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    bob_peer.disk = Some(bob_peer.engine.snapshot());
    alongside(&mut owner_peer, bob_peer.text(general, "before bob")).await;
    let state = bob_peer.disk.take().unwrap();
    drop(bob_peer);
    no_history(&server, &owner, &[general]).await;

    let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
    alongside(&mut owner_peer, bob_peer.text(general, "before bob")).await;
}

#[tokio::test]
async fn devices_follow_a_server_that_starts_sharing_groups_and_keep_their_history() {
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("random")).await;
    admin.submit(entry).await.unwrap();
    let random = owner_peer.channel_after("random").await;
    owner_peer.ready(random).await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    owner_peer.send(random, "per channel").await;
    alongside(&mut owner_peer, bob_peer.text(random, "per channel")).await;

    // The server restarts sharing groups by readers.
    let (owner_state, bob_state) = (owner_peer.engine.snapshot(), bob_peer.engine.snapshot());
    drop((owner_peer, bob_peer));
    let mut server = server;
    let _ = server.stop.take().unwrap().send(());
    server.task.abort();
    let server = TestServer::start_configured(server.pool.clone(), |c| {
        c.group_mode = moose_core::encryption::GroupMode::Shared;
    })
    .await;
    let connect = |state: Vec<u8>| {
        let addr = server.addr;
        async move {
            let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/v1/gateway"))
                .await
                .unwrap();
            Peer {
                rings: Default::default(),
                engine: Box::new(Engine::restore(&state, DOMAIN).unwrap()),
                socket,
                events: Vec::new(),
                claims: 0,
                double: Double::default(),
                clock_ahead_ms: 0,
                spaces: Vec::new(),
                space_events: Vec::new(),
                asked: Keep::Nothing,
                disk: None,
                deleted_keys: false,
                unanswered: Default::default(),
                addr,
            }
        }
    };
    let mut owner_peer = connect(owner_state).await;
    let mut bob_peer = connect(bob_state).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    owner_peer.engine.send_text(random, "shared now", now_ms());
    alongside(&mut owner_peer, bob_peer.text(random, "shared now")).await;
    bob_peer.engine.send_text(general, "bob, shared", now_ms());
    alongside(&mut bob_peer, owner_peer.text(general, "bob, shared")).await;
    // What was sent before still opens, from the keys each device kept.
    let old = alongside(&mut owner_peer, bob_peer.text(random, "per channel")).await;
    assert!(old.history);
}

/// The app of someone let in while nobody was there says that earlier
/// messages wait for a device that has their keys, until one brought them.
#[tokio::test]
async fn a_device_says_that_messages_wait_for_keys_until_they_are_read() {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    owner_peer.send(general, "before he came").await;
    let owner_state = away(owner_peer).await;
    let mut bob_peer = Peer::of(&server, &Person::new(), joining()).await;
    let lacks = |channel, lacks| move |e: &Event| *e == Event::LacksKeys { channel, lacks };
    bob_peer.until(lacks(general, true)).await;
    let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
    alongside(&mut owner_peer, bob_peer.text(general, "before he came")).await;
    alongside(&mut owner_peer, bob_peer.until(lacks(general, false))).await;

    // Whom nobody may give them is told of none.
    no_history(&server, &owner, &[general, random]).await;
    owner_peer.send(general, "before she came").await;
    drop((owner_peer, bob_peer));
    let mut carol_peer = Peer::of(&server, &Person::new(), joining()).await;
    carol_peer.ready(general).await;
    carol_peer.run_for(Duration::from_secs(2)).await;
    let told = |e: &Event| matches!(e, Event::LacksKeys { .. });
    assert!(!carol_peer.events.iter().any(told));
}

#[tokio::test]
async fn only_the_owner_asks_how_the_servers_machine_is_doing() {
    let (_server, _owner, mut owner_peer, mut bob_peer, _general) = with_bob().await;
    let told = |e: &Event| matches!(e, Event::HostState(_));
    owner_peer.engine.fetch_host_state(now_ms());
    owner_peer.until(told).await;
    bob_peer.engine.fetch_host_state(now_ms());
    bob_peer.run_for(Duration::from_secs(1)).await;
    assert!(!bob_peer.events.iter().any(told));
}

/// Bob and the owner send in both channels, and read each other there.
async fn both_talk(owner_peer: &mut Peer, bob_peer: &mut Peer, channels: [u64; 2], said: &str) {
    for channel in channels {
        let (hers, his) = (format!("{said}, owner"), format!("{said}, bob"));
        owner_peer.engine.send_text(channel, &hers, now_ms());
        alongside(owner_peer, bob_peer.text(channel, &hers)).await;
        bob_peer.engine.send_text(channel, &his, now_ms());
        alongside(bob_peer, owner_peer.text(channel, &his)).await;
    }
}

#[tokio::test]
async fn devices_follow_a_server_that_stops_sharing_groups_and_keep_their_history() {
    let (server, _owner, mut owner_peer, general, random) = set_up_shared().await;
    let mut bob_peer = Peer::of(&server, &Person::new(), joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    both_talk(&mut owner_peer, &mut bob_peer, [general, random], "shared").await;
    let (owner_state, bob_state) = (away(owner_peer).await, away(bob_peer).await);
    let server = restarted_in(server, moose_core::encryption::GroupMode::PerChannel).await;
    let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
    let mut bob_peer = opened_from(&server, &bob_state, 0, Double::default()).await;
    both_talk(&mut owner_peer, &mut bob_peer, [general, random], "apart").await;
    alongside(&mut owner_peer, bob_peer.text(random, "shared, owner")).await;

    // And back again.
    let (owner_state, bob_state) = (away(owner_peer).await, away(bob_peer).await);
    let server = restarted_in(server, moose_core::encryption::GroupMode::Shared).await;
    let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
    let mut bob_peer = opened_from(&server, &bob_state, 0, Double::default()).await;
    both_talk(&mut owner_peer, &mut bob_peer, [general, random], "again").await;
    alongside(&mut owner_peer, bob_peer.text(random, "shared, owner")).await;
    alongside(&mut owner_peer, bob_peer.text(random, "apart, owner")).await;
}

/// Whoever was away while groups were formed the other way for a time finds
/// them formed as before, and needs nobody who was there meanwhile.
async fn sends_after_there_and_back(mode: moose_core::encryption::GroupMode) {
    use moose_core::encryption::GroupMode::{PerChannel, Shared};
    let other = if mode == Shared { PerChannel } else { Shared };
    let (server, owner, mut owner_peer, general) = set_up_in(mode).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("random")).await;
    admin.submit(entry).await.unwrap();
    let random = owner_peer.channel_after("random").await;
    owner_peer.ready(random).await;
    let mut bob_peer = Peer::of(&server, &Person::new(), joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    both_talk(&mut owner_peer, &mut bob_peer, [general, random], "before").await;
    let (owner_state, bob_state) = (away(owner_peer).await, away(bob_peer).await);

    let server = restarted_in(server, other).await;
    let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
    for channel in [general, random] {
        owner_peer.send(channel, "meanwhile").await;
    }
    let owner_state = away(owner_peer).await;

    let server = restarted_in(server, mode).await;
    let mut bob_peer = opened_from(&server, &bob_state, 0, Double::default()).await;
    for channel in [random, general] {
        bob_peer.send(channel, "alone").await;
    }
    let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
    for channel in [general, random] {
        alongside(&mut bob_peer, owner_peer.text(channel, "alone")).await;
    }
    both_talk(&mut owner_peer, &mut bob_peer, [general, random], "after").await;
    for channel in [general, random] {
        alongside(&mut owner_peer, bob_peer.text(channel, "meanwhile")).await;
    }
}

#[tokio::test]
async fn whoever_was_away_while_groups_were_shared_for_a_time_can_send() {
    sends_after_there_and_back(moose_core::encryption::GroupMode::PerChannel).await;
}

#[tokio::test]
async fn whoever_was_away_while_groups_were_not_shared_for_a_time_can_send() {
    sends_after_there_and_back(moose_core::encryption::GroupMode::Shared).await;
}

/// Nothing members do while groups are shared makes a server take one for
/// left behind and have it started again.
#[tokio::test]
async fn groups_in_use_are_never_taken_for_left_behind() {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    // Out of the group and back in, twice, with commits in between.
    for said in ["once", "twice"] {
        close_to_others(&server, &owner, random, &[]).await;
        owner_peer.send(random, said).await;
        let everyone = pb::set_overwrite::Subject::Role(moose_core::community::EVERYONE);
        overwrite(
            &server,
            &owner,
            random,
            everyone,
            Permissions(0),
            Permissions(0),
        )
        .await;
        both_talk(&mut owner_peer, &mut bob_peer, [general, random], said).await;
    }
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(random)).await;
    take_out(&server, &owner, &carol, 0, Gone::Kicked).await;
    let state = away(bob_peer).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("plans")).await;
    admin.submit(entry).await.unwrap();
    let plans = owner_peer.channel_after("plans").await;
    owner_peer.send(plans, "new").await;
    let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
    both_talk(&mut owner_peer, &mut bob_peer, [plans, random], "last").await;
    let highest: i64 = sqlx::query_scalar("SELECT max(epoch) FROM groups")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!(highest < 1 << 20, "a group was started again: {highest}");
}

/// Before 0.11 a server that stopped sharing groups went on counting a
/// channel's epochs from the shared group, while its devices counted those of
/// the channel's own: nothing could be sent there. It works again by itself.
#[tokio::test]
async fn a_channel_whose_epochs_were_counted_differently_works_again() {
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("random")).await;
    admin.submit(entry).await.unwrap();
    let random = owner_peer.channel_after("random").await;
    owner_peer.ready(random).await;
    let mut bob_peer = Peer::of(&server, &Person::new(), joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    let (owner_state, bob_state) = (away(owner_peer).await, away(bob_peer).await);
    sqlx::query("UPDATE group_segments SET channel_start = channel_start + 4 WHERE channel = $1")
        .bind(i64::try_from(random).unwrap())
        .execute(&server.pool)
        .await
        .unwrap();
    let mut owner_peer = opened_from(&server, &owner_state, 0, Double::default()).await;
    let mut bob_peer = opened_from(&server, &bob_state, 0, Double::default()).await;
    both_talk(&mut owner_peer, &mut bob_peer, [general, random], "again").await;
}

#[tokio::test]
async fn a_shared_group_wedged_by_a_commit_goes_on_in_a_new_group_with_every_channel() {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
    })
    .await;
    owner_peer.send(random, "before").await;
    alongside(&mut owner_peer, bob_peer.text(random, "before")).await;
    let held = bob_peer.engine.epoch_keys();
    // #general names the group both channels share.
    wedge_group(&server, &owner, general, general).await;
    alongside(&mut bob_peer, owner_peer.send(random, "after")).await;
    alongside(&mut owner_peer, bob_peer.text(random, "after")).await;
    bob_peer.send(general, "and back").await;
    alongside(&mut bob_peer, owner_peer.text(general, "and back")).await;
    for peer in [&owner_peer, &bob_peer] {
        let failed: Vec<_> = peer
            .events
            .iter()
            .filter(|e| matches!(e, Event::Failed { .. }))
            .collect();
        assert!(failed.is_empty(), "{failed:?}");
    }
    // The new group keeps every key the old one held, so history opens.
    let now = bob_peer.engine.epoch_keys();
    for (channel, keys) in held {
        for key in keys {
            assert!(now[&channel].contains(&key), "{channel} {key:?}");
        }
    }
}

#[tokio::test]
async fn a_channel_merging_into_a_group_a_member_is_not_in_waits_for_that_member_to_be_added() {
    let (server, owner, mut owner_peer, _general, _random) = set_up_shared().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(_general)).await;
    // Carol makes everyone's readers differ from the owner's and Bob's.
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(_general)).await;
    drop(carol_peer);
    let mut admin = Client::login(&server, &owner).await.0;
    for name in ["mods", "staff"] {
        let entry = admin.entry(&owner.identity, create_channel(name)).await;
        admin.submit(entry).await.unwrap();
    }
    let mods = owner_peer.channel_after("mods").await;
    let staff = owner_peer.channel_after("staff").await;
    // #mods is the owner's alone; #staff the owner's and Bob's: two groups.
    make_private(&server, &owner, mods, owner.id()).await;
    make_private(&server, &owner, staff, bob.id()).await;
    owner_peer.send(mods, "mods only").await;
    owner_peer.send(staff, "staff only").await;
    alongside(&mut owner_peer, bob_peer.text(staff, "staff only")).await;
    let before = bob_peer.double.commits;

    // Bob may view #mods too: #staff's group merges into #mods' group,
    // which stands, so a member adds Bob there and he starts nothing.
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(mods)),
                subject: Some(pb::set_overwrite::Subject::Member(bob.id().to_vec())),
                allow: view,
                deny: 0,
            }),
        )
        .await;
    admin.submit(entry).await.unwrap();
    alongside(&mut owner_peer, bob_peer.ready(mods)).await;
    owner_peer
        .engine
        .send_text(staff, "after the merge", now_ms());
    alongside(&mut owner_peer, bob_peer.text(staff, "after the merge")).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(4))).await;
    assert_eq!(bob_peer.double.commits, before);
    for peer in [&owner_peer, &bob_peer] {
        let failed: Vec<_> = peer
            .events
            .iter()
            .filter(|e| matches!(e, Event::Failed { .. }))
            .collect();
        assert!(failed.is_empty(), "{failed:?}");
    }
}

#[tokio::test]
async fn a_server_that_keeps_refusing_a_shared_groups_commits_is_told_not_asked_without_end() {
    let (server, owner, mut owner_peer, general, _random) = set_up_shared().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    bob_peer.double.refuse_commits = true;
    let entries_before = bob_peer.double.entries_asked;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("news")).await;
    admin.submit(entry).await.unwrap();
    owner_peer.channel_after("news").await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(2))).await;
    let failed = bob_peer
        .events
        .iter()
        .filter(|e| matches!(e, Event::Failed { .. }))
        .count();
    assert!(failed > 0, "the standing refusal is told");
    let fetched = bob_peer.double.entries_asked - entries_before;
    assert!(fetched <= 4, "entries fetched {fetched} times");
}

#[tokio::test]
async fn a_join_is_committed_by_the_device_ranked_first_alone_and_at_once() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(
        &mut owner_peer,
        alongside(&mut bob_peer, carol_peer.ready(general)),
    )
    .await;
    let commits =
        |a: &Peer, b: &Peer, c: &Peer| a.double.commits + b.double.commits + c.double.commits;
    let before = commits(&owner_peer, &bob_peer, &carol_peer);

    let dave = Person::new();
    let mut dave_peer = Peer::of(&server, &dave, joining()).await;
    let started = std::time::Instant::now();
    alongside(
        &mut owner_peer,
        alongside(
            &mut bob_peer,
            alongside(&mut carol_peer, dave_peer.ready(general)),
        ),
    )
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    alongside(
        &mut owner_peer,
        alongside(&mut bob_peer, carol_peer.run_for(Duration::from_secs(3))),
    )
    .await;
    assert_eq!(commits(&owner_peer, &bob_peer, &carol_peer) - before, 1);
}

#[tokio::test]
async fn a_silent_first_choice_hands_the_commit_to_the_next_device_after_its_wait() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    // Carol's join is the next entry: the server ranks its committers by
    // SHA-256 over the group, that head and each device key.
    let head = owner_peer.engine.community().unwrap().head_sequence + 1;
    let order =
        |p: &Peer| moose_core::encryption::committer_order(general, head, &p.engine.device_key());
    let owner_first = order(&owner_peer) < order(&bob_peer);
    let (_silent, next) = if owner_first {
        (&mut owner_peer, &mut bob_peer)
    } else {
        (&mut bob_peer, &mut owner_peer)
    };
    let next_before = next.double.commits;

    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    let started = std::time::Instant::now();
    // The first choice stays connected but does nothing, as a frozen page.
    alongside(next, carol_peer.ready(general)).await;
    let waited = started.elapsed();
    assert!(waited >= Duration::from_secs(10), "{waited:?}");
    assert_eq!(next.double.commits - next_before, 1);
}

#[tokio::test]
async fn a_device_told_another_holds_the_change_leaves_it_to_that_device() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let head = owner_peer.engine.community().unwrap().head_sequence + 1;
    let order =
        |p: &Peer| moose_core::encryption::committer_order(general, head, &p.engine.device_key());
    let (first, next) = if order(&owner_peer) < order(&bob_peer) {
        (&mut owner_peer, &mut bob_peer)
    } else {
        (&mut bob_peer, &mut owner_peer)
    };
    // The first choice hears that another device holds the change.
    first.double.refuse_leases = true;
    let (first_commits, next_commits) = (first.double.commits, next.double.commits);
    let first_leases = first.double.leases_asked;

    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(first, alongside(next, carol_peer.ready(general))).await;
    assert_eq!(
        first.double.leases_asked - first_leases,
        1,
        "asked once, then waits"
    );
    assert_eq!(first.double.commits, first_commits);
    assert_eq!(next.double.commits - next_commits, 1);
}

#[tokio::test]
async fn a_reader_who_may_not_send_never_takes_a_turn_to_commit() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin
        .entry(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(general)),
                subject: Some(pb::set_overwrite::Subject::Member(carol.id().to_vec())),
                allow: 0,
                deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
            }),
        )
        .await;
    let denied = admin.submit(entry).await.unwrap().sequence;
    alongside(&mut owner_peer, carol_peer.at_head(denied)).await;
    let leases = carol_peer.double.leases_asked;
    carol_peer.events.clear();

    // Dave joins while the owner, the only one who may add him, is silent:
    // Carol's turn would come within 16 s, but she has none.
    let dave = Person::new();
    let mut dave_peer = Peer::of(&server, &dave, joining()).await;
    alongside(&mut dave_peer, carol_peer.run_for(Duration::from_secs(17))).await;
    assert_eq!(carol_peer.double.leases_asked, leases);
    let failed: Vec<_> = carol_peer
        .events
        .iter()
        .filter(|e| matches!(e, Event::Failed { .. }))
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

/// `peer`'s app opened anew, with other private keys in its groups than its
/// own: what the next change to one holds for this device opens nothing, as
/// where a member's changed app spoiled that part, and the others read it.
async fn reopened_with_spoiled_keys(server: &TestServer, peer: Peer) -> Peer {
    let mut state = pb::ClientState::decode(peer.engine.snapshot().as_slice()).unwrap();
    let mut spoiled = 0;
    for entry in &mut state.store {
        // Those of its key packages, by which it is added anew, are fine.
        if entry.key.windows(10).any(|w| w == b"KeyPackage") {
            continue;
        }
        let text = String::from_utf8_lossy(&entry.value).into_owned();
        let mut parts = text.split("\"private_key\":");
        let mut out = parts.next().unwrap().to_owned();
        for part in parts {
            let from = part.find('[').unwrap() + 1;
            let to = from + part[from..].find([',', ']']).unwrap();
            let byte: u8 = part[from..to].trim().parse().unwrap();
            out += "\"private_key\":";
            out += &part[..from];
            out += &(byte ^ 1).to_string();
            out += &part[to..];
            spoiled += 1;
        }
        if out != text {
            entry.value = out.into_bytes();
        }
    }
    assert!(spoiled > 0);
    drop(peer);
    let engine = Engine::restore(&state.encode_to_vec(), DOMAIN).unwrap();
    Peer::connect_engine(server, engine, Double::default()).await
}

/// The owner, Carol, who may read but not send, and Dave, all in the group
/// of the channel given.
async fn with_a_reader() -> (TestServer, Person, Peer, Peer, Peer, u64) {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let (carol, dave) = (Person::new(), Person::new());
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;
    let mut dave_peer = Peer::of(&server, &dave, joining()).await;
    alongside(&mut owner_peer, dave_peer.ready(general)).await;
    let deny = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(general)),
        subject: Some(pb::set_overwrite::Subject::Member(carol.id().to_vec())),
        allow: 0,
        deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
    });
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, deny).await;
    let denied = admin.submit(entry).await.unwrap().sequence;
    alongside(&mut owner_peer, dave_peer.at_head(denied)).await;
    alongside(&mut owner_peer, carol_peer.at_head(denied)).await;
    (server, owner, owner_peer, carol_peer, dave_peer, general)
}

#[tokio::test]
async fn a_reader_who_cannot_read_a_change_nor_make_one_is_added_anew() {
    let (server, owner, mut owner_peer, carol_peer, mut dave_peer, general) = with_a_reader().await;
    let mut carol_peer = reopened_with_spoiled_keys(&server, carol_peer).await;
    let head = carol_peer.engine.community().unwrap().head_sequence;
    alongside(&mut owner_peer, carol_peer.at_head(head)).await;

    // Dave goes, which takes a change with a new secret for each who stays.
    let mut admin = Client::login(&server, &owner).await.0;
    let kick = Change::Kick(pb::Kick {
        member: dave_peer.engine.identity().to_vec(),
        ..Default::default()
    });
    let entry = admin.entry(&owner.identity, kick).await;
    admin.submit(entry).await.unwrap();
    alongside(&mut owner_peer, dave_peer.run_for(Duration::from_secs(2))).await;
    owner_peer.send(general, "without Dave").await;
    let refused =
        |e: &Event| matches!(e, Event::Failed { message, .. } if message.contains("was refused"));
    alongside(&mut owner_peer, carol_peer.until(refused)).await;

    // A server that doesn't know what she asks: she says nothing of it, and
    // asks again an hour later, or once somebody came online after a while.
    carol_peer.double.knows_no_anew = true;
    alongside(&mut owner_peer, carol_peer.run_for(Duration::from_secs(13))).await;
    assert_eq!(carol_peer.double.anew_asked, 1);
    let failed = |e: &Event| matches!(e, Event::Failed { .. });
    assert!(
        !carol_peer.events.iter().any(failed),
        "{:?}",
        carol_peer.events
    );
    carol_peer.double.knows_no_anew = false;
    carol_peer.clock_ahead_ms += 16 * 60 * 1000;
    let erin = Person::new();
    let mut erin_peer = Peer::of(&server, &erin, joining()).await;
    let ready = alongside(&mut erin_peer, carol_peer.ready(general));
    alongside(&mut owner_peer, ready).await;
    assert_eq!(carol_peer.double.anew_asked, 2);
    owner_peer.send(general, "Carol is back").await;
    alongside(&mut owner_peer, carol_peer.text(general, "Carol is back")).await;
}

/// The server hands out only `device`'s last-resort package from now on.
async fn only_the_last_resort(server: &TestServer, device: PublicKey) {
    sqlx::query("DELETE FROM key_packages WHERE device_key = $1 AND NOT last_resort")
        .bind(device.as_bytes().as_slice())
        .execute(&server.pool)
        .await
        .unwrap();
}

/// As [`with_a_reader`], without Dave, and Carol added anew by her
/// last-resort package, which `Meddler` did, whose the package is.
async fn with_a_reader_added_by_a_last_resort() -> (TestServer, Peer, Peer, Meddler, Vec<u8>, u64) {
    let (server, _owner, mut owner_peer, mut carol_peer, _, general) = with_a_reader().await;
    let mut meddler = Meddler::join(&server, &mut owner_peer, general).await;
    let carol = carol_peer.engine.device_key();
    alongside(&mut owner_peer, carol_peer.run_for(Duration::from_secs(1))).await;
    only_the_last_resort(&server, carol).await;
    let package = meddler.claim(carol).await;
    assert_eq!(package, meddler.claim(carol).await);
    meddler.renew(general, carol, &package, true).await;
    owner_peer.run_for(Duration::from_secs(1)).await;
    owner_peer.send(general, "added anew").await;
    alongside(&mut owner_peer, carol_peer.text(general, "added anew")).await;
    (server, owner_peer, carol_peer, meddler, package, general)
}

/// How often `peer` was told of a change it can't read.
fn refusals(peer: &Peer) -> usize {
    let refused =
        |e: &&Event| matches!(e, Event::Failed { message, .. } if message.contains("was refused"));
    peer.events.iter().filter(refused).count()
}

/// Lets the 3 to 10 s pass after which `peer` asks to be added anew.
async fn until_she_asks(peer: &mut Peer) {
    peer.run_for(Duration::from_secs(2)).await;
    peer.clock_ahead_ms += 10_000;
    peer.run_for(Duration::from_secs(2)).await;
}

/// Such a package opens the same welcome again and again, which leads only to
/// the change she can't read.
#[tokio::test]
async fn a_reader_added_by_a_last_resort_package_asks_to_be_added_anew() {
    let (server, mut owner_peer, mut carol_peer, mut meddler, _, general) =
        with_a_reader_added_by_a_last_resort().await;
    let carol = carol_peer.engine.device_key();
    let head = owner_peer.engine.community().unwrap().head_sequence;

    // The second time, she was already added anew by it.
    for round in 1..=2 {
        println!("round {round}");
        owner_peer.engine.disconnected();
        let owner_state = owner_peer.engine.snapshot();
        drop(owner_peer);
        carol_peer.events.clear();
        carol_peer.double.anew_asked = 0;
        meddler.spoil(general).await;
        until_she_asks(&mut carol_peer).await;
        assert_eq!(
            (refusals(&carol_peer), carol_peer.double.anew_asked),
            (1, 1)
        );

        // Nor does an app opened anew look at it again.
        let engine = Engine::restore(&carol_peer.engine.snapshot(), DOMAIN).unwrap();
        carol_peer = Peer::connect_engine(&server, engine, Double::default()).await;
        until_she_asks(&mut carol_peer).await;
        assert_eq!(
            (refusals(&carol_peer), carol_peer.double.anew_asked),
            (0, 1)
        );

        only_the_last_resort(&server, carol).await;
        let engine = Engine::restore(&owner_state, DOMAIN).unwrap();
        owner_peer = Peer::connect_engine(&server, engine, Double::default()).await;
        owner_peer.at_head(head).await;
        alongside(&mut owner_peer, carol_peer.run_for(Duration::from_secs(3))).await;
        let text = format!("back {round}");
        owner_peer.send(general, &text).await;
        alongside(&mut owner_peer, carol_peer.text(general, &text)).await;
    }
}

/// As above, where a change took her out.
#[tokio::test]
async fn a_reader_added_by_a_last_resort_package_and_taken_out_is_out_once() {
    let (_server, owner_peer, mut carol_peer, mut meddler, package, general) =
        with_a_reader_added_by_a_last_resort().await;
    let carol = carol_peer.engine.device_key();
    drop(owner_peer);
    carol_peer.events.clear();
    meddler.renew(general, carol, &package, false).await;
    until_she_asks(&mut carol_peer).await;
    assert_eq!(told_of_place(&carol_peer, general).1, vec![]);
    assert_eq!(carol_peer.double.anew_asked, 1);
}

#[tokio::test]
async fn a_reader_who_may_send_in_another_of_the_groups_channels_commits_there() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let mut admin = Client::login(&server, &owner).await.0;
    // #random has #general's readers, so it joins #general's group.
    let entry = admin.entry(&owner.identity, create_channel("random")).await;
    admin.submit(entry).await.unwrap();
    owner_peer.channel_after("random").await;
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;
    let entry = admin
        .entry(
            &owner.identity,
            Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(general)),
                subject: Some(pb::set_overwrite::Subject::Member(carol.id().to_vec())),
                allow: 0,
                deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
            }),
        )
        .await;
    let denied = admin.submit(entry).await.unwrap().sequence;
    alongside(&mut owner_peer, carol_peer.at_head(denied)).await;
    carol_peer.events.clear();

    // Dave joins while the owner is silent: Carol, who may send in
    // #random though not in #general, adds him in her turn.
    let dave = Person::new();
    let mut dave_peer = Peer::of(&server, &dave, joining()).await;
    alongside(&mut carol_peer, dave_peer.ready(general)).await;
    let failed: Vec<_> = carol_peer
        .events
        .iter()
        .filter(|e| matches!(e, Event::Failed { .. }))
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

#[tokio::test]
async fn a_shared_groups_commit_past_a_change_the_server_withholds_shows_it_hiding() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    bob_peer.double.hide_from = Some(bob_peer.engine.community().unwrap().head_sequence + 1);
    // A new channel with everyone's readers moves into #general's group:
    // the owner's commit names the entry the server keeps from Bob, so the
    // owner's next message opens only once he has it.
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("plans")).await;
    admin.submit(entry).await.unwrap();
    owner_peer.channel_after("plans").await;
    owner_peer.send(general, "see the new channel").await;
    let entries_before = bob_peer.double.entries_asked;
    let started = std::time::Instant::now();
    alongside(
        &mut owner_peer,
        bob_peer.until(|e| *e == Event::Notice(Notice::HidingChanges)),
    )
    .await;
    // Fetched again 1 s, 3 s and 9 s apart, not without end.
    assert!(
        started.elapsed() >= Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    let fetched = bob_peer.double.entries_asked - entries_before;
    assert!(fetched <= 6, "entries fetched {fetched} times");
}

#[tokio::test]
async fn a_slow_answer_for_the_log_is_waited_for_not_taken_for_hiding() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    // Bob hears of no new entries, and his request for them is answered
    // only after 15 s, longer than the refetches before hiding is called.
    bob_peer.double.drop_entry_events = true;
    bob_peer.double.hold_entries = true;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, create_channel("plans")).await;
    admin.submit(entry).await.unwrap();
    owner_peer.channel_after("plans").await;
    owner_peer.send(general, "see the new channel").await;
    let head = owner_peer.engine.community().unwrap().head_sequence;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(15))).await;
    assert!(
        bob_peer.double.entries_asked > 0,
        "no request for entries held"
    );
    bob_peer.release_held().await;
    alongside(&mut owner_peer, bob_peer.at_head(head)).await;
    alongside(
        &mut owner_peer,
        bob_peer.text(general, "see the new channel"),
    )
    .await;
    assert!(
        !bob_peer
            .events
            .contains(&Event::Notice(Notice::HidingChanges)),
        "{:?}",
        bob_peer.events
    );
}

// -- Moving a conversation to another server ----------------------------------

const HOME_A: &str = "a.example";
const HOME_B: &str = "b.example";

impl Peer {
    /// Signs `person` in at `server`, named `domain`, with a document
    /// giving `address`.
    async fn at(server: &TestServer, domain: &str, person: &Person, address: &str) -> Self {
        let keys = keys_for(person, &person.device, person.document_at(address, 1));
        let engine = Engine::new(keys, domain, Intent::SignIn).unwrap();
        Self::connect_engine(server, engine, Double::default()).await
    }

    /// Opens `space` on this connection, to `domain`, for `person` with
    /// the document giving `address`.
    fn open_at(
        &mut self,
        domain: &str,
        person: &Person,
        address: &str,
        space: u64,
        intent: Intent,
    ) {
        let keys = keys_for(person, &person.device, person.document_at(address, 1));
        let mut engine = Engine::in_space(keys, domain, space, intent).unwrap();
        engine.open_space(self.clock());
        self.spaces.push(engine);
    }

    /// Takes `space`'s engine off this connection.
    fn take_space(&mut self, space: u64) -> Engine {
        let i = self
            .spaces
            .iter()
            .position(|e| e.space() == space)
            .unwrap_or_else(|| panic!("space {space} not opened"));
        self.space_events.retain(|(s, _)| *s != space);
        self.spaces.remove(i)
    }

    /// Follows a conversation that moved to `domain` as `space`: its
    /// engine `engine`, moved there, opened on this connection.
    async fn follow(&mut self, mut engine: Engine, domain: &str, space: u64) {
        engine.move_to(domain, space).unwrap();
        engine.open_space(self.clock());
        self.spaces.push(engine);
        self.until_in(space, |e| *e == Event::SignedIn { member: true })
            .await;
    }

    /// Asks this server for a copy of `space` at `from` until it is
    /// complete; its space here.
    async fn copy_ready(&mut self, from: &str, space: u64, root: [u8; 32]) -> u64 {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let now = self.clock();
            self.engine.ask_move(from, space, root, now);
            let progress = self
                .until(|e| matches!(e, Event::MoveProgress { .. } | Event::MoveRefused { .. }))
                .await;
            match progress {
                Event::MoveProgress {
                    stage: moose_client::MoveStage::Ready,
                    to,
                    ..
                } => return to,
                Event::MoveProgress { .. } => {}
                other => panic!("the copy was refused: {other:?}"),
            }
            assert!(tokio::time::Instant::now() < deadline, "no copy in 30 s");
            self.run_for(Duration::from_millis(200)).await;
        }
    }

    /// Asks this server, the device's home, to keep a replica of `space`
    /// at `from` until it is complete; its space here.
    async fn replica_ready(&mut self, from: &str, space: u64, root: [u8; 32]) -> u64 {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let now = self.clock();
            self.engine.ask_replica(from, space, root, now);
            let progress = self
                .until(|e| {
                    matches!(
                        e,
                        Event::ReplicaProgress { .. } | Event::ReplicaRefused { .. }
                    )
                })
                .await;
            match progress {
                Event::ReplicaProgress {
                    stage: moose_client::MoveStage::Ready,
                    to,
                    ..
                } => return to,
                Event::ReplicaProgress { .. } => {}
                refused => panic!("{refused:?}"),
            }
            assert!(tokio::time::Instant::now() < deadline, "no replica in 30 s");
            self.run_for(Duration::from_millis(200)).await;
        }
    }
}

/// Alice, homed at a.example, starts a direct conversation there with
/// Bob, homed at b.example; both reach its channel through their engines
/// on a.example. Returns both servers, both people and peers, the space
/// and the channel.
async fn conversation_across_homes() -> (Vec<TestServer>, Person, Peer, Person, Peer, u64, u64) {
    conversation_across(servers(&[HOME_A, HOME_B]).await).await
}

async fn conversation_across(
    all: Vec<TestServer>,
) -> (Vec<TestServer>, Person, Peer, Person, Peer, u64, u64) {
    let a = &all[0];
    let alice = Person::new();
    let mut alice_a = Peer::at(a, HOME_A, &alice, "alice@a.example").await;
    make_home_account(a, &alice, "alice").await;
    let now = alice_a.clock();
    alice_a.engine.create_space(pb::SpaceKind::Direct, now);
    let Event::SpaceCreated { space } = alice_a
        .until(|e| matches!(e, Event::SpaceCreated { .. }))
        .await
    else {
        unreachable!()
    };
    let bob = Person::new();
    let start = Intent::Start {
        kind: pb::SpaceKind::Direct,
        name: "chat".into(),
        timer: 0,
        invitees: vec![(bob.id(), b"for-bob".to_vec())],
    };
    alice_a.open_at(HOME_A, &alice, "alice@a.example", space, start);
    let Event::ChannelReady { channel: chat } = alice_a
        .until_in(space, |e| matches!(e, Event::ChannelReady { .. }))
        .await
    else {
        unreachable!()
    };
    let mut bob_a = Peer::at(a, HOME_A, &bob, "bob@b.example").await;
    let join = Intent::Join {
        invite_code: b"for-bob".to_vec(),
    };
    bob_a.open_at(HOME_A, &bob, "bob@b.example", space, join);
    let ready = Event::ChannelReady { channel: chat };
    alongside(&mut alice_a, bob_a.until_in(space, |e| *e == ready)).await;
    (all, alice, alice_a, bob, bob_a, space, chat)
}

/// The call's devices stay in LiveKit's room where it was held, and share new
/// keys at the server their conversation is on now.
#[tokio::test]
async fn those_in_a_call_go_on_hearing_each_other_once_their_conversation_moved() {
    let all = servers_with(&[HOME_A, HOME_B], |config| {
        config.livekit = Some(moose_server::config::LiveKitConfig {
            public_url: "ws://127.0.0.1:9".into(),
            api_url: "http://127.0.0.1:9".into(),
            api_key: "moose".into(),
            api_secret: "a-test-secret-of-at-least-32-chars".into(),
        });
    })
    .await;
    let (all, alice, mut alice_a, bob, mut bob_a, space, chat) = conversation_across(all).await;
    let room = [&mut alice_a, &mut bob_a].map(|p| p.in_space(space).device_key());
    for peer in [&mut alice_a, &mut bob_a] {
        let now = peer.clock();
        peer.in_space(space).join_call(chat, "", now);
        peer.until_in(space, |e| matches!(e, Event::CallToken { .. }))
            .await;
        peer.in_space(space).call_room(chat, &room, now);
    }
    in_calls::all_hear(&mut [&mut alice_a, &mut bob_a]).await;

    let b = &all[1];
    let mut bob_b = Peer::at(b, HOME_B, &bob, "bob@b.example").await;
    make_home_account(b, &bob, "bob").await;
    let root = bob_a.in_space(space).root_hash().unwrap();
    let to = bob_b.copy_ready(HOME_A, space, root).await;
    let now = bob_a.clock();
    let manual = pb::MoveReason::Manual;
    assert!(bob_a.in_space(space).move_hub(HOME_B, to, manual, now));
    let moved = Event::Moved {
        domain: HOME_B.into(),
        space: to,
    };
    bob_a.until_in(space, |e| *e == moved).await;
    alongside(&mut bob_a, alice_a.until_in(space, |e| *e == moved)).await;
    let began = std::time::Instant::now();
    let engine = bob_a.take_space(space);
    // The keyring is LiveKit's, which goes on.
    bob_b.rings.insert(to, bob_a.rings.remove(&space).unwrap());
    bob_b.follow(engine, HOME_B, to).await;
    let mut alice_b = Peer::at(b, HOME_B, &alice, "alice@a.example").await;
    let engine = alice_a.take_space(space);
    alice_b
        .rings
        .insert(to, alice_a.rings.remove(&space).unwrap());
    alongside(&mut bob_b, alice_b.follow(engine, HOME_B, to)).await;
    // Neither missed anything, and each has the other's next key.
    assert!(alice_b.hears(&bob_b) && bob_b.hears(&alice_b));
    let first = [&alice_b, &bob_b].map(|p| p.sends_by());
    for peer in [&mut alice_b, &mut bob_b] {
        peer.clock_ahead_ms += moose_client::RENEW_MS + 60_000;
    }
    let mut both = [&mut alice_b, &mut bob_b];
    in_calls::until(&mut both, |both| {
        both.iter().zip(&first).all(|(p, was)| p.sends_by() != *was)
    })
    .await;
    in_calls::all_hear(&mut both).await;
    println!("under new keys after {:?}", began.elapsed());
}

/// Bob moves the conversation to his home: both members follow it there
/// and keep its history and membership, the next message goes through the
/// new hub, and a device that was away follows it from the old hub's log;
/// a copied message altered at the new hub is shown to no one.
#[tokio::test]
async fn a_conversation_moved_to_a_members_home_keeps_its_history_and_members() {
    let (all, alice, mut alice_a, bob, mut bob_a, space, chat) = conversation_across_homes().await;
    let b = &all[1];
    // Bob's state now, as a device of his that goes away would keep it.
    let away = bob_a.in_space(space).snapshot();
    for body in ["before one", "before two"] {
        let now = alice_a.clock();
        alice_a.in_space(space).send_text(chat, body, now);
        alongside(&mut alice_a, bob_a.text_in(space, chat, body)).await;
    }
    let before = bob_a.in_space(space).log().len();

    let mut bob_b = Peer::at(b, HOME_B, &bob, "bob@b.example").await;
    make_home_account(b, &bob, "bob").await;
    let root = bob_a.in_space(space).root_hash().unwrap();
    let to = bob_b.copy_ready(HOME_A, space, root).await;
    let now = bob_a.clock();
    assert!(
        bob_a
            .in_space(space)
            .move_hub(HOME_B, to, pb::MoveReason::Manual, now)
    );
    let moved = Event::Moved {
        domain: HOME_B.into(),
        space: to,
    };
    bob_a.until_in(space, |e| *e == moved).await;
    alongside(&mut bob_a, alice_a.until_in(space, |e| *e == moved)).await;

    // Both follow it to b.example, as members with the whole log.
    let engine = bob_a.take_space(space);
    bob_b.follow(engine, HOME_B, to).await;
    let mut alice_b = Peer::at(b, HOME_B, &alice, "alice@a.example").await;
    let engine = alice_a.take_space(space);
    alongside(&mut bob_b, alice_b.follow(engine, HOME_B, to)).await;
    let c = bob_b.in_space(to).community().unwrap();
    assert_eq!(c.members.len(), 2);
    assert_eq!(bob_b.in_space(to).log().len(), before + 1);

    // The next message goes through the new hub.
    let now = alice_b.clock();
    alice_b.in_space(to).send_text(chat, "after", now);
    alongside(&mut alice_b, bob_b.text_in(to, chat, "after")).await;

    // At the new hub, the first copied message is altered.
    let first: i64 =
        sqlx::query_scalar("SELECT min(id) FROM messages WHERE space = $1 AND NOT control")
            .bind(to as i64)
            .fetch_one(&b.pool)
            .await
            .unwrap();
    sqlx::query(
        "UPDATE messages SET envelope = set_byte(envelope, length(envelope) - 1,
           get_byte(envelope, length(envelope) - 1) # 1) WHERE space = $1 AND id = $2",
    )
    .bind(to as i64)
    .bind(first)
    .execute(&b.pool)
    .await
    .unwrap();

    // Bob's device that was away comes back to the old hub, whose log
    // sends it on; at the new hub it reads what it missed, but for the
    // altered copy.
    let a = &all[0];
    let mut back = Peer::at(a, HOME_A, &bob, "bob@b.example").await;
    let mut engine = Engine::restore(&away, HOME_A).unwrap();
    engine.open_space(back.clock());
    back.spaces.push(engine);
    back.until_in(space, |e| *e == moved).await;
    let engine = back.take_space(space);
    let mut back_b = Peer::at(b, HOME_B, &bob, "bob@b.example").await;
    back_b.follow(engine, HOME_B, to).await;
    back_b.text_in(to, chat, "before two").await;
    back_b.text_in(to, chat, "after").await;
    back_b.run_for(Duration::from_secs(1)).await;
    assert!(
        !back_b
            .space_events
            .iter()
            .any(|(_, e)| matches!(e, Event::Message(m) if m.text == "before one")),
        "an altered copy is shown to no one"
    );
}

/// A move entry signed by a server's key, or by a member already removed
/// naming the head from before their removal, is followed by no engine.
#[tokio::test]
async fn a_move_signed_by_anyone_but_a_member_is_followed_by_no_one() {
    let bob = Person::new();
    let (_server, _owner, mut owner_peer, _general, _bob_peer, space, _chat) =
        group_conversation_with(&bob).await;
    let before_kick = owner_peer
        .in_space(space)
        .community()
        .unwrap()
        .head_sequence;
    let now = owner_peer.clock();
    let kick = Change::Kick(pb::Kick {
        member: bob.id().to_vec(),
        ..Default::default()
    });
    assert!(owner_peer.in_space(space).change(kick, now));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while owner_peer
        .in_space(space)
        .community()
        .unwrap()
        .is_member(&bob.id())
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "Bob not removed in 20 s"
        );
        owner_peer.run_for(Duration::from_millis(100)).await;
    }
    let c = owner_peer.in_space(space).community().unwrap().clone();
    let forged = |author: &SigningKey, base: u64| {
        let entry = sign_entry(
            author,
            c.head_sequence + 1,
            Some(c.head_hash),
            now / 1000,
            Change::HubMove(pb::HubMove {
                space: 9,
                to_domain: "elsewhere.example".into(),
                reason: pb::MoveReason::Manual as i32,
                base_sequence: base,
                reachability: vec![],
            }),
        );
        pb::ServerFrame {
            space,
            frame: Some(Frame::Event(pb::Event {
                event: Some(pb::event::Event::EntryAppended(entry)),
            })),
        }
        .encode_to_vec()
    };
    let server_key = SigningKey::generate();
    for frame in [
        forged(&server_key, c.head_sequence),
        forged(&bob.identity, before_kick),
    ] {
        let now = owner_peer.clock();
        owner_peer.in_space(space).receive(&frame, now).unwrap();
    }
    owner_peer.run_for(Duration::from_millis(300)).await;
    assert!(
        !owner_peer
            .space_events
            .iter()
            .any(|(_, e)| matches!(e, Event::Moved { .. })),
        "no forged move is followed"
    );
    let after = owner_peer.in_space(space).community().unwrap();
    assert_eq!(after.hub, None);
    assert_eq!(after.head_sequence, c.head_sequence);
}

// -- Replicas ---------------------------------------------------------------------

/// Bob's app lost its place in a conversation, whose hub a.example then
/// stops: the replica he reads at b.example would take no group he starts.
#[tokio::test]
async fn a_device_with_no_place_starts_no_group_while_it_reads_a_replica() {
    let (mut all, _alice, _alice_a, bob, mut bob_a, space, _chat) =
        conversation_across_homes().await;
    let mut engine = bob_a.take_space(space);
    drop(bob_a);
    let mut bob_b = Peer::at(&all[1], HOME_B, &bob, "bob@b.example").await;
    make_home_account(&all[1], &bob, "bob").await;
    let root = engine.root_hash().unwrap();
    let replica = bob_b.replica_ready(HOME_A, space, root).await;
    let _ = all[0].stop.take().unwrap().send(());
    all[0].task.abort();

    let groups = |engine: &Engine| {
        let state = pb::ClientState::decode(&engine.snapshot()[..]).unwrap();
        (state.saved_groups.len(), state)
    };
    let (held, mut state) = groups(&engine);
    assert_eq!(held, 1);
    state.saved_groups.clear();
    engine = Engine::restore(&state.encode_to_vec(), HOME_A).unwrap();
    engine.read_at(HOME_B, replica).unwrap();
    engine.open_space(bob_b.clock());
    bob_b.spaces.push(engine);
    for _ in 0..8 {
        bob_b.run_for(Duration::from_millis(300)).await;
        bob_b.clock_ahead_ms += 20_000;
    }
    assert_eq!(groups(bob_b.in_space(replica)).0, 0);
}

/// Bob's device misses two texts of a conversation hosted at a.example;
/// his home, b.example, keeps a replica, altered there in one of them.
/// Once a.example stops, Bob reads through his home: the text left alone
/// shows, the altered one never does, and nothing can be sent.
#[tokio::test]
async fn history_read_from_a_replica_is_checked_and_nothing_is_sent_to_it() {
    let (mut all, _alice, mut alice_a, bob, mut bob_a, space, chat) =
        conversation_across_homes().await;
    let now = alice_a.clock();
    alice_a.in_space(space).send_text(chat, "one", now);
    alongside(&mut alice_a, bob_a.text_in(space, chat, "one")).await;

    // Bob's device goes away before the next two.
    let mut engine = bob_a.take_space(space);
    drop(bob_a);
    let mut sent = Vec::new();
    for body in ["two", "three"] {
        let now = alice_a.clock();
        alice_a.in_space(space).send_text(chat, body, now);
        sent.push(alice_a.text_in(space, chat, body).await.id);
    }

    let mut bob_b = Peer::at(&all[1], HOME_B, &bob, "bob@b.example").await;
    make_home_account(&all[1], &bob, "bob").await;
    let root = engine.root_hash().unwrap();
    let replica = bob_b.replica_ready(HOME_A, space, root).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)",
        )
        .bind(replica as i64)
        .bind(sent[1] as i64)
        .fetch_one(&all[1].pool)
        .await
        .unwrap();
        if held {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the replica didn't follow"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    sqlx::query(
        "UPDATE messages SET envelope = set_byte(envelope, length(envelope) - 1,
           get_byte(envelope, length(envelope) - 1) # 1) WHERE space = $1 AND id = $2",
    )
    .bind(replica as i64)
    .bind(sent[1] as i64)
    .execute(&all[1].pool)
    .await
    .unwrap();
    let _ = all[0].stop.take().unwrap().send(());
    all[0].task.abort();

    engine.read_at(HOME_B, replica).unwrap();
    engine.open_space(bob_b.clock());
    bob_b.spaces.push(engine);
    let two = bob_b.text_in(replica, chat, "two").await;
    assert!(two.history && two.id == sent[0], "{two:?}");
    bob_b.run_for(Duration::from_secs(1)).await;
    let texts: Vec<&str> = bob_b
        .space_events
        .iter()
        .filter_map(|(_, e)| match e {
            Event::Message(m) => Some(m.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        texts.is_empty(),
        "only what its group opens shows: {texts:?}"
    );

    let now = bob_b.clock();
    bob_b.in_space(replica).send_text(chat, "hello?", now);
    let failed = bob_b
        .until_in(replica, |e| matches!(e, Event::Failed { .. }))
        .await;
    assert!(
        matches!(&failed, Event::Failed { message, .. } if message.contains("can't be reached")),
        "{failed:?}"
    );
    // A change, too, fails at once rather than going unanswered.
    bob_b.space_events.clear();
    let now = bob_b.clock();
    let off = Change::ReplicaSet(pb::ReplicaSet {
        add: vec![],
        remove: vec![],
        homes: pb::ReplicaHomes::Off as i32,
    });
    assert!(!bob_b.in_space(replica).change(off, now));
    let failed = bob_b
        .until_in(replica, |e| matches!(e, Event::Failed { .. }))
        .await;
    assert!(
        matches!(&failed, Event::Failed { message, .. } if message.contains("can't be reached")),
        "{failed:?}"
    );
}

// -- Relaying through the home ----------------------------------------------------

/// Bob's device reaches a conversation hosted at a.example through his
/// home, b.example, alone: texts and changes go both ways. What the home
/// passes on is checked as if from the hub: texts and entries it alters
/// are shown and taken by no one, and the relay goes on.
#[tokio::test]
async fn a_conversation_reached_through_the_home_is_checked_as_from_the_hub() {
    let (all, _alice, mut alice_a, bob, mut bob_a, space, chat) = conversation_across_homes().await;
    let mut engine = bob_a.take_space(space);
    drop(bob_a);
    let mut bob_b = Peer::at(&all[1], HOME_B, &bob, "bob@b.example").await;
    make_home_account(&all[1], &bob, "bob").await;
    let root = engine.root_hash().unwrap();
    let replica = bob_b.replica_ready(HOME_A, space, root).await;
    engine.relay_through(HOME_B, replica).unwrap();
    engine.open_space(bob_b.clock());
    bob_b.spaces.push(engine);
    bob_b
        .until_in(replica, |e| *e == Event::SignedIn { member: true })
        .await;

    let now = alice_a.clock();
    alice_a.in_space(space).send_text(chat, "one", now);
    alongside(&mut alice_a, bob_b.text_in(replica, chat, "one")).await;
    let now = bob_b.clock();
    bob_b.in_space(replica).send_text(chat, "hi", now);
    bob_b.text_in(replica, chat, "hi").await;
    alongside(&mut bob_b, alice_a.text_in(space, chat, "hi")).await;

    // The home alters what it passes on.
    bob_b.double.alter_relayed = true;
    let held = bob_b.in_space(replica).log().len();
    let now = alice_a.clock();
    alice_a.in_space(space).send_text(chat, "two", now);
    alice_a.text_in(space, chat, "two").await;
    let now = alice_a.clock();
    assert!(alice_a.in_space(space).change(invite(b"later"), now));
    let grown = held + 1;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while alice_a.in_space(space).log().len() < grown {
        assert!(tokio::time::Instant::now() < deadline, "no invite in 20 s");
        alice_a.run_for(Duration::from_millis(100)).await;
    }
    bob_b.run_for(Duration::from_secs(2)).await;
    assert_eq!(bob_b.in_space(replica).log().len(), held);
    assert!(
        !bob_b
            .space_events
            .iter()
            .any(|(_, e)| matches!(e, Event::Message(m) if m.text == "two")),
        "an altered text is shown to no one"
    );

    // Passed on as the hub sent it, the next text and the entry are taken.
    bob_b.double.alter_relayed = false;
    let now = alice_a.clock();
    alice_a.in_space(space).send_text(chat, "three", now);
    alongside(&mut alice_a, bob_b.text_in(replica, chat, "three")).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while bob_b.in_space(replica).log().len() < grown {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the entry not taken in 20 s"
        );
        bob_b.run_for(Duration::from_millis(100)).await;
    }
    assert_eq!(bob_b.in_space(replica).log(), alice_a.in_space(space).log());
}

/// A device that reaches the conversation through its home weighs the
/// same contenders as on its own connection to the hub.
#[tokio::test]
async fn placement_weighs_the_hub_not_the_home_while_relayed() {
    let (_all, _alice, mut alice_a, _bob, mut bob_a, space, _chat) =
        conversation_across_homes().await;
    let candidates = vec![HOME_B.to_string()];
    let start = alice_a.clock();
    let hours = 25;
    for hours_ago in (0..=hours).rev() {
        let at = start - hours_ago * 3_600_000;
        alice_a
            .in_space(space)
            .measure(&[(HOME_A.into(), 150), (HOME_B.into(), 20)], at);
        bob_a
            .in_space(space)
            .measure(&[(HOME_A.into(), 160), (HOME_B.into(), 30)], at);
    }
    let both = 2 * (hours as usize + 1);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while measurements_kept(bob_a.in_space(space)) < both {
        assert!(
            tokio::time::Instant::now() < deadline,
            "measurements not shared within 20 s"
        );
        alice_a.run_for(Duration::from_millis(100)).await;
        bob_a.run_for(Duration::from_millis(100)).await;
    }
    let now = bob_a.clock();
    let mut engine = bob_a.take_space(space);
    engine.relay_through(HOME_B, 1).unwrap();
    assert_eq!(engine.hub_contenders(&candidates, now), candidates);
}

// -- Placing a conversation by its members' round trips -------------------------

/// A clock set back by hours, at once and again: what each device measures then
/// reaches the other, as its texts do.
#[tokio::test]
async fn what_is_measured_after_a_clock_was_set_back_is_shared() {
    let (_all, _alice, mut alice, _bob, mut bob, space, chat) = conversation_across_homes().await;
    let now = alice.clock();
    alice.in_space(space).send_text(chat, "before", now);
    let trips = [(HOME_A.to_owned(), 150), (HOME_B.to_owned(), 20)];
    let mut both = 0;
    for hours in [0u64, 30, 20, 10] {
        for peer in [&mut alice, &mut bob] {
            peer.clock_ahead_ms = (hours * 3_600_000).wrapping_neg();
            let at = peer.clock();
            peer.in_space(space).tick(at);
            assert!(peer.in_space(space).measure_due(at));
            peer.in_space(space).measure(&trips, at);
        }
        both += 2;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let kept = [&mut alice, &mut bob].map(|p| measurements_kept(p.in_space(space)));
            if kept == [both; 2] {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{hours} hours back: {kept:?} of {both} shared"
            );
            alice.run_for(Duration::from_millis(100)).await;
            bob.run_for(Duration::from_millis(100)).await;
        }
    }
}

/// The round trips `engine` keeps, its own and other devices' alike.
fn measurements_kept(engine: &Engine) -> usize {
    pb::ClientState::decode(engine.snapshot().as_slice())
        .unwrap()
        .measurements
        .len()
}

/// `server`'s load card, named `domain`, checked against its server key
/// and its clock.
async fn load_card(server: &TestServer, domain: &str) -> pb::LoadCard {
    let body = reqwest::get(format!("http://{}/.well-known/moose/load", server.addr))
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let signed = pb::Signed::decode(body).unwrap();
    let card = server
        .app
        .server
        .public()
        .verify(moose_core::keys::Purpose::LoadCard, &signed)
        .expect("signed by the server key");
    let card = pb::LoadCard::decode(card).unwrap();
    assert_eq!(card.domain, domain);
    assert!(
        card.at.abs_diff(now_ms() / 1000) <= moose_core::placement::CARD_FRESH,
        "{card:?}"
    );
    card
}

/// Alice's and Bob's devices share a day of round trips by which Bob's
/// home, b.example, is far nearer than a.example, which hosts their
/// conversation. Each takes the other's, both name b.example, and the one
/// whose turn it is moves the conversation there for placement, after
/// reading b.example's load card; both follow it.
#[tokio::test]
async fn round_trips_favouring_another_server_for_a_day_move_the_conversation_there() {
    let (all, alice, mut alice_a, bob, mut bob_a, space, _chat) = conversation_across_homes().await;
    let b = &all[1];
    let bob_b = Peer::at(b, HOME_B, &bob, "bob@b.example").await;
    make_home_account(b, &bob, "bob").await;
    let candidates = vec![HOME_B.to_string()];
    // Bob's state now, as a device of his that is away would keep it.
    let away = bob_a.in_space(space).snapshot();
    let start = alice_a.clock();
    let hours = 25;
    for hours_ago in (0..=hours).rev() {
        let at = start - hours_ago * 3_600_000;
        alice_a
            .in_space(space)
            .measure(&[(HOME_A.into(), 150), (HOME_B.into(), 20)], at);
        bob_a
            .in_space(space)
            .measure(&[(HOME_A.into(), 160), (HOME_B.into(), 30)], at);
    }
    let both = 2 * (hours as usize + 1);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while measurements_kept(alice_a.in_space(space)) < both
        || measurements_kept(bob_a.in_space(space)) < both
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "measurements not shared within 20 s"
        );
        alice_a.run_for(Duration::from_millis(100)).await;
        bob_a.run_for(Duration::from_millis(100)).await;
    }
    // The device that was away reads what it missed from the history.
    let mut back = Peer::at(&all[0], HOME_A, &bob, "bob@b.example").await;
    let mut engine = Engine::restore(&away, HOME_A).unwrap();
    engine.open_space(back.clock());
    back.spaces.push(engine);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while measurements_kept(back.in_space(space)) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no measurement read from the history within 20 s"
        );
        back.run_for(Duration::from_millis(100)).await;
    }
    drop(back);

    // The test process runs every test at once, so the CPU its card gives
    // says nothing of b.example's: the card counts as having room.
    let card = load_card(b, HOME_B).await;
    let loads = [(
        HOME_B.to_string(),
        moose_core::placement::Load {
            at: card.at,
            cpu_spare_pct: 100,
        },
    )];
    let now = alice_a.clock();
    for peer in [&mut alice_a, &mut bob_a] {
        assert_eq!(
            peer.in_space(space).hub_contenders(&candidates, now),
            candidates
        );
    }
    let alice_turn = alice_a.in_space(space).hub_choice(&candidates, &loads, now);
    let bob_turn = bob_a.in_space(space).hub_choice(&candidates, &loads, now);
    assert_eq!(
        [alice_turn.clone(), bob_turn.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        candidates,
        "one device's turn"
    );
    let (mover, follower, mut mover_b) = if alice_turn.is_some() {
        let alice_b = Peer::at(b, HOME_B, &alice, "alice@a.example").await;
        (&mut alice_a, &mut bob_a, alice_b)
    } else {
        (&mut bob_a, &mut alice_a, bob_b)
    };
    let root = mover.in_space(space).root_hash().unwrap();
    let to = mover_b.copy_ready(HOME_A, space, root).await;
    let now = mover.clock();
    assert!(
        mover
            .in_space(space)
            .move_hub(HOME_B, to, pb::MoveReason::Placement, now)
    );
    let moved = Event::Moved {
        domain: HOME_B.into(),
        space: to,
    };
    mover.until_in(space, |e| *e == moved).await;
    alongside(mover, follower.until_in(space, |e| *e == moved)).await;
    let entry = follower.in_space(space).log().last().unwrap().clone();
    let entry = pb::CommunityEntry::decode(entry.body.as_slice()).unwrap();
    let Some(Change::HubMove(m)) = entry.change else {
        panic!("the last entry is {entry:?}");
    };
    assert_eq!(m.reason, pb::MoveReason::Placement as i32);
}

#[tokio::test]
async fn a_text_the_server_moves_to_another_channel_or_sends_again_is_shown_once_where_sealed() {
    let (server, _owner, mut owner_peer, general, random) = set_up_shared().await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer.ready(random).await;
        // #random's history read before the text below is sent, which it
        // would otherwise hold, rightly shown there.
        bob_peer
            .until(|e| matches!(e, Event::HistoryRead { channel, .. } if *channel == random))
            .await;
    })
    .await;
    let shown = |peer: &Peer, body: &str| -> Vec<u64> {
        peer.events
            .iter()
            .filter_map(|e| match e {
                Event::Message(m) if m.text == body => Some(m.channel),
                _ => None,
            })
            .collect()
    };

    // Live, moved from #random to #general, which share a group.
    bob_peer.double.relabel = Some((random, general));
    owner_peer.send(random, "moved").await;
    bob_peer.run_for(Duration::from_secs(2)).await;
    assert_eq!(shown(&bob_peer, "moved"), Vec::<u64>::new());
    bob_peer.double.relabel = None;

    // Live, sent again under another id.
    owner_peer.send(random, "once").await;
    bob_peer.text(random, "once").await;
    let stored = bob_peer
        .double
        .captured
        .borrow()
        .iter()
        .filter(|m| m.channel == random)
        .min_by_key(|m| m.id)
        .cloned()
        .unwrap();
    // An unknown field added to the envelope's framing, outside its
    // encryption, makes it other bytes.
    let reframed = |envelope: &mut Vec<u8>| envelope.extend_from_slice(&[0x78, 0x01]);
    let newest = bob_peer
        .double
        .captured
        .borrow()
        .iter()
        .max_by_key(|m| m.id)
        .cloned();
    let mut again = newest.unwrap();
    again.id += 1_000_000;
    reframed(&mut again.envelope);
    let frame = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event {
            event: Some(pb::event::Event::Message(again.clone())),
        })),
        space: 0,
    };
    bob_peer
        .engine
        .receive(&frame.encode_to_vec(), now_ms())
        .unwrap();
    bob_peer.run_for(Duration::from_secs(1)).await;
    assert_eq!(shown(&bob_peer, "once"), Vec::<u64>::new());

    // In history, as a restored engine loads it again: every page
    // carries "moved" under another id, so #general's page holds it as
    // #general's, and #random's twice.
    let mut moved = stored;
    moved.id += 2_000_000;
    reframed(&mut moved.envelope);
    let double = Double {
        page_extra: vec![moved],
        ..Double::default()
    };
    let mut bob_peer = reconnect(&server, bob_peer, 0, double).await;
    alongside(&mut owner_peer, async {
        bob_peer.text(random, "moved").await;
        bob_peer.text(random, "once").await;
    })
    .await;
    bob_peer.run_for(Duration::from_secs(2)).await;
    assert_eq!(shown(&bob_peer, "moved"), Vec::<u64>::new());
    assert_eq!(shown(&bob_peer, "once"), Vec::<u64>::new());
}

#[tokio::test]
async fn a_shared_group_ended_while_its_key_package_claims_are_out_is_let_go() {
    let (server, owner, mut owner_peer, general, random) = set_up_shared().await;
    // #random is closed to Carol, so it has a group apart from #general's.
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;
    drop(carol_peer);
    let overwrite_on_carol = |deny: u64| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(random)),
            subject: Some(pb::set_overwrite::Subject::Member(carol.id().to_vec())),
            allow: 0,
            deny,
        })
    };
    let mut admin = Client::login(&server, &owner).await.0;
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    let entry = admin.entry(&owner.identity, overwrite_on_carol(view)).await;
    admin.submit(entry).await.unwrap();
    owner_peer.send(random, "apart").await;

    // Dave joins: the owner claims his key package for both groups, and
    // the claims wait while #random opens to Carol again, so its readers
    // are #general's and its group ends, merged into #general's.
    owner_peer.double.hold_claims = true;
    let dave = Person::new();
    let mut dave_peer = Peer::of(&server, &dave, joining()).await;
    alongside(&mut dave_peer, owner_peer.until_held()).await;
    let entry = admin.entry(&owner.identity, overwrite_on_carol(0)).await;
    let sequence = admin.submit(entry).await.unwrap().sequence;
    owner_peer.at_head(sequence).await;
    owner_peer.release_held().await;
    alongside(&mut owner_peer, async {
        dave_peer.ready(general).await;
        dave_peer.ready(random).await;
    })
    .await;
    owner_peer.send(random, "together").await;
    alongside(&mut owner_peer, dave_peer.text(random, "together")).await;
}

#[tokio::test]
async fn history_shows_nothing_sealed_by_a_device_its_owner_revoked() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let phone_key = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let mut phone = Peer::connect(
        &server,
        keys_for(&alice, &phone_key, document),
        Intent::SignIn,
    )
    .await;
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, phone.ready(general)),
    )
    .await;
    laptop
        .engine
        .send_text(general, "from the laptop", now_ms());
    alongside(&mut laptop, owner_peer.text(general, "from the laptop")).await;

    // The phone is lost: whoever holds it seals a text at the epoch it
    // still holds, and the server keeps it for history.
    phone.double.swallow_sends = true;
    phone
        .engine
        .send_text(general, "from the lost phone", now_ms());
    phone.run_for(Duration::from_secs(1)).await;
    let sealed = phone.double.swallowed.pop().unwrap();
    drop(phone);

    // Alice revokes it.
    let mut admin = Client::login(&server, &alice).await.0;
    let entry = admin
        .entry(
            &alice.identity,
            Change::UpdateIdentity(pb::UpdateIdentity {
                document: Some(alice.document(3, vec![phone_key.public()])),
            }),
        )
        .await;
    let sequence = admin.submit(entry).await.unwrap().sequence;
    owner_peer.at_head(sequence).await;

    let stored = pb::StoredMessage {
        id: 1_000_000,
        channel: general,
        sender_device: phone_key.public().to_vec(),
        epoch: sealed.epoch,
        envelope: sealed.envelope,
        server_time: now_ms() / 1000,
        control: false,
        ..Default::default()
    };
    let double = Double {
        page_extra: vec![stored],
        ..Double::default()
    };
    let mut owner_peer = reconnect(&server, owner_peer, 0, double).await;
    owner_peer.text(general, "from the laptop").await;
    owner_peer.run_for(Duration::from_secs(2)).await;
    assert!(
        !owner_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "from the lost phone"))
    );
}

/// The Joins and CreateInvites an app writes, from every entry in the log.
fn invites_and_joins(entries: &[Signed]) -> (Vec<pb::CreateInvite>, Vec<pb::Join>) {
    let (mut invites, mut joins) = (Vec::new(), Vec::new());
    for e in entries {
        match moose_core::community::open_entry(e).unwrap().0.change {
            Some(Change::CreateInvite(i)) => invites.push(i),
            Some(Change::Join(j)) => joins.push(j),
            _ => {}
        }
    }
    (invites, joins)
}

#[tokio::test]
async fn an_app_proves_an_invites_code_and_never_writes_it_into_the_log() {
    // Any member reads the log, and could hand on a code found there.
    let server = TestServer::start_configured(fresh_database().await, |_| {}).await;
    let owner = Person::new();
    let code = moose_core::community::new_invite_code();
    let intent = Intent::Found {
        claim_token: server.claim_token.clone().unwrap(),
        name: "Friends".into(),
        invite_code: code.clone(),
    };
    let mut owner_peer = Peer::of(&server, &owner, intent).await;
    owner_peer
        .until(|e| matches!(e, Event::ChannelReady { .. }))
        .await;
    let general = owner_peer.channel("general");

    let bob = Person::new();
    let mut bob_peer = Peer::of(
        &server,
        &bob,
        Intent::Join {
            invite_code: code.clone(),
        },
    )
    .await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;

    let entries = Client::login(&server, &owner)
        .await
        .0
        .entries()
        .await
        .unwrap();
    let (invites, joins) = invites_and_joins(&entries);
    assert_eq!((invites.len(), joins.len()), (1, 1));
    assert!(!invites[0].code_key.is_empty());
    assert!(joins[0].invite_code.is_empty() && !joins[0].code_proof.is_empty());
    let holds = |e: &pb::Signed| e.body.windows(code.len()).any(|w| w == code);
    assert!(!entries.iter().any(holds));
}

#[tokio::test]
async fn a_join_proving_its_invites_code_admits_the_joiner_and_leaves_no_code_in_the_log() {
    use moose_core::community::{invite_code_key, invite_proof, new_invite_code};
    let (server, owner, mut client) = founded().await;
    let code = new_invite_code();
    let keyed = Change::CreateInvite(pb::CreateInvite {
        code_key: invite_code_key(&code).public().to_vec(),
        ..match invite(&code) {
            Change::CreateInvite(i) => i,
            _ => unreachable!(),
        }
    });
    let entry = client.entry(&owner.identity, keyed).await;
    client.submit(entry).await.unwrap();

    let bob = Person::new();
    let (mut bobs, _) = Client::login(&server, &bob).await;
    let head = bobs.head().await;
    let proven = Change::Join(pb::Join {
        code_proof: invite_proof(
            &code,
            &head.root_hash.as_slice().try_into().unwrap(),
            &bob.id(),
            &head.hash.as_slice().try_into().unwrap(),
        ),
        code_hash: invite_code_hash(&code).to_vec(),
        identity_document: Some(bob.document(1, vec![])),
        ..Default::default()
    });
    let entry = bobs.entry(&bob.identity, proven).await;
    bobs.submit(entry).await.unwrap();

    let entries = client.entries().await.unwrap();
    let (_, joins) = invites_and_joins(&entries);
    assert_eq!(joins.len(), 1);
    assert!(joins[0].invite_code.is_empty() && !joins[0].code_proof.is_empty());
    assert!(
        !entries
            .iter()
            .any(|e| e.body.windows(code.len()).any(|w| w == code.as_slice()))
    );
}

// -- Threads, pins and forums -------------------------------------------------

fn root_of(m: &Text) -> ThreadRef {
    ThreadRef {
        id: m.id,
        hash: m.hash,
    }
}

impl Peer {
    async fn pins(&mut self, channel: u64, want: &[ThreadRef]) {
        self.until(
            |e| matches!(e, Event::Pins { channel: c, pins, .. } if *c == channel && pins == want),
        )
        .await;
    }
}

#[tokio::test]
async fn thread_replies_pins_and_forum_posts_reach_members_as_sealed() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    owner_peer.engine.send_text(general, "root", now_ms());
    let (_, root) = tokio::join!(
        owner_peer.text(general, "root"),
        alice_peer.text(general, "root")
    );
    let root = root_of(&root);

    // Alice replies in the thread; both see it placed there.
    alice_peer
        .engine
        .send_placed(general, Some(root), "", "in thread", vec![], now_ms());
    let (mine, theirs) = tokio::join!(
        alice_peer.text(general, "in thread"),
        owner_peer.text(general, "in thread")
    );
    assert_eq!((mine.thread, theirs.thread), (Some(root), Some(root)));
    assert_eq!(mine.hash, theirs.hash);
    // Her reaction to the reply goes in the thread too, so the thread's
    // pages carry it; the server, which can't tell, counts it as a reply.
    let thumbs = pb::Content {
        kind: Some(pb::content::Kind::Reaction(pb::Reaction {
            target: theirs.id,
            emoji: "👍".into(),
            target_ref: theirs.reference.to_vec(),
            ..Default::default()
        })),
    };
    alice_peer
        .engine
        .send_content(general, thumbs, Some(root), now_ms());
    let reaction =
        |e: &Event| matches!(e, Event::Message(m) if matches!(m.kind, rich::Kind::Reaction { .. }));
    alongside(&mut alice_peer, owner_peer.until(reaction)).await;

    // The owner pins the root; Alice, who may not manage messages, can't.
    owner_peer.engine.set_pins(general, vec![root], now_ms());
    let pinned = [root];
    tokio::join!(
        owner_peer.pins(general, &pinned),
        alice_peer.pins(general, &pinned)
    );
    alice_peer.engine.set_pins(general, vec![], now_ms());
    alice_peer
        .until(|e| matches!(e, Event::Failed { channel: Some(c), .. } if *c == general))
        .await;

    // Bob, joining later, finds the pins and the reply count, and the
    // reply in the thread once he opens it.
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let listed = alongside(&mut owner_peer, bob_peer.text(general, "root")).await;
    assert_eq!((listed.replies, listed.thread), (2, None));
    alongside(&mut owner_peer, bob_peer.pins(general, &[root])).await;
    assert!(
        !bob_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "in thread")),
        "a reply stays out of the channel's own history"
    );
    assert!(
        !bob_peer.events.iter().any(reaction),
        "a reaction in a thread stays out of the channel's own history"
    );
    bob_peer.engine.load_thread(general, root.id, 0);
    let reply = alongside(&mut owner_peer, bob_peer.text(general, "in thread")).await;
    assert_eq!(reply.thread, Some(root));
    alongside(&mut owner_peer, bob_peer.until(reaction)).await;

    // A forum: its top-level posts need a title, which nothing else may
    // carry.
    assert!(owner_peer.engine.change(
        Change::CreateChannel(pb::CreateChannel {
            name: "ideas".into(),
            forum: true,
            ..Default::default()
        }),
        now_ms(),
    ));
    let forum = owner_peer
        .until(|e| matches!(e, Event::ChannelReady { channel } if *channel != general))
        .await;
    let Event::ChannelReady { channel: forum } = forum else {
        unreachable!()
    };
    assert!(owner_peer.engine.is_forum(forum));
    alongside(&mut owner_peer, alice_peer.ready(forum)).await;
    for (channel, title, why) in [
        (forum, "", "a post without a title"),
        (general, "Title", "a title outside a forum"),
    ] {
        owner_peer
            .engine
            .send_placed(channel, None, title, "body", vec![], now_ms());
        owner_peer
            .until(|e| matches!(e, Event::Failed { channel: Some(c), .. } if *c == channel))
            .await;
        let _ = why;
    }
    owner_peer
        .engine
        .send_placed(forum, None, "Dark mode", "please", vec![], now_ms());
    let post = alongside(&mut owner_peer, alice_peer.text(forum, "please")).await;
    assert_eq!(post.title, "Dark mode");

    // Its posts come by when they were last answered, whatever lies between.
    owner_peer
        .engine
        .send_placed(forum, None, "Light mode", "or this", vec![], now_ms());
    let light = alongside(&mut owner_peer, alice_peer.text(forum, "or this")).await;
    let dark = root_of(&post);
    owner_peer
        .engine
        .send_placed(forum, Some(dark), "", "seconded", vec![], now_ms());
    let reply = alongside(&mut owner_peer, alice_peer.text(forum, "seconded")).await;
    alice_peer.engine.load_posts(forum, 0, false);
    let read = alongside(
        &mut owner_peer,
        alice_peer.until(|e| matches!(e, Event::PostsRead { .. })),
    )
    .await;
    let Event::PostsRead { next, posts, .. } = read else {
        unreachable!()
    };
    assert_eq!(next, Some(0));
    let posts: Vec<_> = posts
        .iter()
        .map(|p| (p.id, p.replies, p.last_reply))
        .collect();
    assert_eq!(posts, [(post.id, 1, reply.id), (light.id, 0, 0)]);

    // By when they were sent, the reply moves nothing.
    alice_peer.engine.load_posts(forum, 0, true);
    let read = alongside(
        &mut owner_peer,
        alice_peer.until(|e| matches!(e, Event::PostsRead { newest: true, .. })),
    )
    .await;
    let Event::PostsRead { posts, .. } = read else {
        unreachable!()
    };
    let posts: Vec<_> = posts.iter().map(|p| (p.id, p.replies)).collect();
    assert_eq!(posts, [(light.id, 0), (post.id, 1)]);

    // A thread longer than a page comes a page at a time, each going on where
    // the one before ended, and says what was shown before.
    let mut ids = vec![reply.id];
    for i in 0..110 {
        let words = format!("reply {i}");
        owner_peer
            .engine
            .send_placed(forum, Some(dark), "", &words, vec![], now_ms());
        let sent = alongside(&mut owner_peer, alice_peer.text(forum, &words)).await;
        ids.push(sent.id);
    }
    alongside(&mut owner_peer, bob_peer.text(forum, "reply 109")).await;
    let of_thread = |e: &Event| matches!(e, Event::ThreadRead { .. });
    bob_peer.events.retain(|e| !of_thread(e));
    let mut read = Vec::new();
    let mut before = 0;
    let mut pages = 0;
    loop {
        bob_peer.engine.load_thread(forum, dark.id, before);
        let page = alongside(
            &mut owner_peer,
            bob_peer.until(|e| matches!(e, Event::ThreadRead { before: b, .. } if *b == before)),
        )
        .await;
        let Event::ThreadRead {
            next,
            ids: its,
            had,
            ..
        } = page
        else {
            unreachable!()
        };
        // Those that came as they were written don't come again.
        assert_eq!(had, its);
        read.extend(its);
        pages += 1;
        before = next.expect("an answer");
        if before == 0 {
            break;
        }
    }
    read.reverse();
    assert_eq!((pages, read), (2, ids.clone()));
    // Unless the app lost them.
    let shown = |peer: &Peer| {
        let texts = peer
            .events
            .iter()
            .filter(|e| matches!(e, Event::Message(m) if m.id == ids[3]));
        texts.count()
    };
    let had = shown(&bob_peer);
    bob_peer.engine.load_again(forum, vec![ids[3]]);
    let again = |e: &Event| matches!(e, Event::Message(m) if m.id == ids[3]);
    alongside(&mut owner_peer, bob_peer.until(again)).await;
    assert!(shown(&bob_peer) <= had + 1);
}

/// A list loads posts, not their threads: what changed a post since is
/// fetched for all of them at once.
#[tokio::test]
async fn an_edited_post_is_known_from_the_list_alone() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.engine.set_sealed_sending(true);
    owner_peer.engine.send_text(general, "as posted", now_ms());
    let post = owner_peer.text(general, "as posted").await;
    let edit = pb::Content {
        kind: Some(pb::content::Kind::Edit(pb::Edit {
            target: post.id,
            body: "as edited".into(),
            target_ref: post.reference.to_vec(),
            ..Default::default()
        })),
    };
    owner_peer
        .engine
        .send_content(general, edit, Some(root_of(&post)), now_ms());
    let sent = owner_peer.text(general, "as edited").await;
    // It went sealed, marked all the same.
    let stored: (bool, bool) =
        sqlx::query_as("SELECT headline, sender_device = '' FROM messages WHERE id = $1")
            .bind(sent.id as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(stored, (true, true));

    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let listed = alongside(&mut owner_peer, bob_peer.text(general, "as posted")).await;
    assert_eq!((listed.replies, listed.last_reply), (0, 0));
    bob_peer.engine.load_headlines(general, vec![post.id]);
    let edited = alongside(&mut owner_peer, bob_peer.text(general, "as edited")).await;
    assert_eq!(edited.kind, rich::Kind::Edit { target: post.id });
    let read = alongside(
        &mut owner_peer,
        bob_peer.until(|e| matches!(e, Event::HeadlinesRead { .. })),
    )
    .await;
    let whole = Event::HeadlinesRead {
        channel: general,
        roots: vec![post.id],
        whole: true,
    };
    assert_eq!(read, whole);
}

#[tokio::test]
async fn an_edited_title_over_100_characters_is_refused_before_it_goes() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    assert!(owner_peer.engine.change(
        Change::CreateChannel(pb::CreateChannel {
            name: "ideas".into(),
            forum: true,
            ..Default::default()
        }),
        now_ms(),
    ));
    let forum = owner_peer
        .until(|e| matches!(e, Event::ChannelReady { channel } if *channel != general))
        .await;
    let Event::ChannelReady { channel: forum } = forum else {
        unreachable!()
    };
    owner_peer
        .engine
        .send_placed(forum, None, "Dark mode", "please", vec![], now_ms());
    let post = owner_peer.text(forum, "please").await;
    let retitled = |title: String, body: &str| pb::Content {
        kind: Some(pb::content::Kind::Edit(pb::Edit {
            target: post.id,
            title,
            body: body.into(),
            target_ref: post.reference.to_vec(),
            ..Default::default()
        })),
    };
    let thread = Some(root_of(&post));
    owner_peer.engine.send_content(
        forum,
        retitled("a".repeat(101), "too long"),
        thread,
        now_ms(),
    );
    owner_peer
        .until(|e| matches!(e, Event::EditRefused { edit, .. } if edit.edit.body == "too long"))
        .await;
    // A hundred, the spaces around them not counted, is taken.
    let longest = "b".repeat(100);
    owner_peer.engine.send_content(
        forum,
        retitled(format!("  {longest}  "), "as long as may be"),
        thread,
        now_ms(),
    );
    let edit = owner_peer.text(forum, "as long as may be").await;
    assert_eq!(edit.title, longest);
    // The refused one never reached the server.
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel = $1 AND headline")
            .bind(forum as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(stored, 1);
}

#[tokio::test]
async fn a_server_without_the_thread_index_still_shows_replies_in_their_thread_and_the_pins() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.double.no_thread_index = true;
    owner_peer.engine.send_text(general, "root", now_ms());
    let root = root_of(&owner_peer.text(general, "root").await);
    owner_peer
        .engine
        .send_placed(general, Some(root), "", "reply", vec![], now_ms());
    owner_peer.text(general, "reply").await;
    owner_peer.engine.set_pins(general, vec![root], now_ms());
    owner_peer.pins(general, &[root]).await;

    // Listed in the channel by such a server, the reply still names its
    // thread, and the pin list is found among the channel's messages.
    let bob = Person::new();
    let keys = keys_for(&bob, &bob.device, bob.document(1, vec![]));
    let mut bob_peer = Peer::connect_with(
        &server,
        keys,
        joining(),
        Double {
            no_thread_index: true,
            ..Default::default()
        },
    )
    .await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let reply = alongside(&mut owner_peer, bob_peer.text(general, "reply")).await;
    assert_eq!(reply.thread, Some(root));
    alongside(&mut owner_peer, bob_peer.pins(general, &[root])).await;
}

#[tokio::test]
async fn a_pin_list_counts_only_while_its_sender_may_manage_messages() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    owner_peer.engine.send_text(general, "pinned", now_ms());
    let root = root_of(&owner_peer.text(general, "pinned").await);
    owner_peer.engine.set_pins(general, vec![root], now_ms());
    owner_peer.pins(general, &[root]).await;

    // Alice, made a moderator of the channel, clears the pins.
    let overwrite = |allow: u64| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(general)),
            subject: Some(pb::set_overwrite::Subject::Member(alice.id().to_vec())),
            allow,
            deny: 0,
        })
    };
    let manage = moose_core::permissions::Permissions::MANAGE_MESSAGES.0;
    assert!(owner_peer.engine.change(overwrite(manage), now_ms()));
    owner_peer.run_for(Duration::from_secs(1)).await;
    alongside(&mut owner_peer, alice_peer.run_for(Duration::from_secs(1))).await;
    alice_peer.engine.set_pins(general, vec![], now_ms());
    alongside(&mut owner_peer, alice_peer.pins(general, &[])).await;

    // Once she may no longer, her list no longer counts: a member reading
    // the pins anew finds the owner's.
    assert!(owner_peer.engine.change(overwrite(0), now_ms()));
    owner_peer.run_for(Duration::from_secs(1)).await;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    alongside(&mut owner_peer, bob_peer.pins(general, &[root])).await;
    alongside(&mut owner_peer, bob_peer.run_for(Duration::from_secs(1))).await;
    assert!(
        !bob_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Pins { pins, .. } if pins.is_empty())),
        "no empty pins are shown: not the list of a sender who may no longer manage messages, nor none before the owner's list opens"
    );
}

#[tokio::test]
async fn a_pin_change_queued_when_the_connection_drops_is_sent_on_the_next() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.engine.send_text(general, "pinned", now_ms());
    let root = root_of(&owner_peer.text(general, "pinned").await);
    // The change is queued, and the connection drops before it goes.
    owner_peer.engine.set_pins(general, vec![root], now_ms());
    owner_peer.engine.disconnected();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    owner_peer.socket = socket;
    owner_peer.pins(general, &[root]).await;
}

// -- Moderation -------------------------------------------------------------

#[tokio::test]
async fn a_report_reaches_the_moderator_who_sees_the_message_as_its_author_sent_it() {
    let (_server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    bob_peer.send(general, "buy cheap watches").await;
    let text = alongside(&mut bob_peer, owner_peer.text(general, "buy cheap watches")).await;

    let now = owner_peer.clock();
    owner_peer.engine.report(
        general,
        text.id,
        pb::ReportReason::Spam,
        "posted everywhere",
        now,
    );
    let reported = alongside(
        &mut bob_peer,
        owner_peer.until(|e| matches!(e, Event::Reported { .. })),
    )
    .await;
    assert_eq!(
        reported,
        Event::Reported {
            channel: general,
            message: text.id,
            reached: 1,
            moderators: 1,
        }
    );
    let Event::Reports(reports) = owner_peer
        .until(|e| matches!(e, Event::Reports(r) if !r.is_empty()))
        .await
    else {
        unreachable!()
    };
    let [report] = reports.as_slice() else {
        panic!("one report expected, got {reports:?}")
    };
    assert_eq!((report.channel, report.message), (general, text.id));
    assert_eq!(report.reason, pb::ReportReason::Spam);
    assert_eq!(report.comment, "posted everywhere");
    assert_eq!(report.problem, None);
    let shown = report.reported.as_ref().unwrap();
    assert_eq!(
        (shown.sender, shown.text.as_str()),
        (bob_peer.engine.identity(), "buy cheap watches")
    );

    owner_peer
        .engine
        .close_report(report.id, owner_peer.clock());
    owner_peer
        .until(|e| matches!(e, Event::Reports(r) if r.iter().any(|r| r.closed.is_some())))
        .await;
}

#[tokio::test]
async fn automod_and_slow_mode_stop_a_text_before_it_is_sent_and_automod_hides_one_already_sent() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    // Said before the rule existed.
    bob_peer.send(general, "oh darn").await;
    alongside(&mut bob_peer, owner_peer.text(general, "oh darn")).await;
    let rules = pb::AutomodRules {
        rules: vec![pb::AutomodRule {
            name: "No swearing".into(),
            trigger: Some(pb::automod_rule::Trigger::Keywords(pb::Keywords {
                terms: vec!["darn".into()],
                allow: vec![],
            })),
            exempt_roles: vec![],
            exempt_channels: vec![],
        }],
    };
    let change = Change::SetCommunity(pb::SetCommunity {
        automod: Some(rules),
        ..Default::default()
    });
    assert!(owner_peer.engine.change(change, owner_peer.clock()));
    let slow = Change::EditChannel(pb::EditChannel {
        channel: general,
        slowmode_seconds: Some(60),
        ..Default::default()
    });
    assert!(owner_peer.engine.change(slow, owner_peer.clock()));
    let head = owner_peer.engine.community().unwrap().head_sequence + 2;
    alongside(&mut owner_peer, bob_peer.at_head(head)).await;

    // Each is given back with its words, to be sent again or kept.
    let failed = |e: &Event, what: &str, text: &str| {
        matches!(e, Event::Failed { channel: Some(c), message, unsent: Some(u) }
            if *c == general && message.contains(what) && u.text.body == text)
    };
    bob_peer
        .engine
        .send_text(general, "darn it", bob_peer.clock());
    bob_peer
        .until(|e| failed(e, "No swearing", "darn it"))
        .await;
    // His earlier text holds slow mode's interval from when it was stored.
    bob_peer.engine.send_text(general, "fine", bob_peer.clock());
    bob_peer.until(|e| failed(e, "Slow mode", "fine")).await;

    // A member reading the history sees Bob's earlier text hidden by the
    // rule now in force.
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(general)).await;
    let got = alongside(&mut owner_peer, carol_peer.text(general, "oh darn")).await;
    assert_eq!(got.held.as_deref(), Some("No swearing"));
}

/// What waited in an app that was closed goes out as it signs in again, before
/// it read what else was written there.
#[tokio::test]
async fn slow_mode_gives_a_text_back_with_its_time_and_files_and_a_restart_remembers_it() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let slow = Change::EditChannel(pb::EditChannel {
        channel: general,
        slowmode_seconds: Some(6),
        ..Default::default()
    });
    assert!(owner_peer.engine.change(slow, owner_peer.clock()));
    let head = owner_peer.engine.community().unwrap().head_sequence + 1;
    alongside(&mut owner_peer, bob_peer.at_head(head)).await;
    let file = bob_peer.uploaded(&server, general, b"minutes").await;
    let now = bob_peer.clock();
    // Before the server has it: it counts from then on, however late it is read.
    let sent = std::time::Instant::now();
    bob_peer.engine.send_text(general, "first", now);
    alongside(&mut owner_peer, bob_peer.text(general, "first")).await;

    let mut state = pb::ClientState::decode(bob_peer.engine.snapshot().as_slice()).unwrap();
    drop(bob_peer);
    let again = Engine::restore(&state.encode_to_vec(), DOMAIN).unwrap();
    let left = again.slowmode_wait(general, now_ms() / 1000);
    assert!((1..=6).contains(&left), "{left} s after a restart");

    // Closed before it had saved that, on a device whose clock is wrong.
    state.last_sent.clear();
    let mut engine = Engine::restore(&state.encode_to_vec(), DOMAIN).unwrap();
    let ahead = now_ms() + HOUR_MS;
    engine.send_message(general, "second", vec![file.clone()], ahead);
    let mut bob_peer =
        Peer::connect_ahead(&server, engine.into(), Double::default(), HOUR_MS).await;
    let Event::Failed {
        unsent: Some(unsent),
        ..
    } = bob_peer.until(|e| matches!(e, Event::Failed { .. })).await
    else {
        panic!("the words weren't given back");
    };
    assert!((1..=6).contains(&unsent.wait), "{} s", unsent.wait);
    assert_eq!(unsent.text.attachments, vec![file.clone()]);
    assert!(bob_peer.engine.queued().is_empty());
    let now = bob_peer.clock() / 1000;
    let left = bob_peer.engine.slowmode_wait(general, now);
    assert!(left.abs_diff(unsent.wait) <= 1, "{left} s");

    bob_peer.run_for(Duration::from_secs(unsent.wait)).await;
    let content = pb::Content {
        kind: Some(pb::content::Kind::Text(unsent.text)),
    };
    let now = bob_peer.clock();
    bob_peer
        .engine
        .send_again(general, content, None, unsent.send_id, now);
    let read = alongside(&mut bob_peer, owner_peer.text(general, "second")).await;
    assert!(sent.elapsed() >= Duration::from_secs(5), "too soon");
    assert_eq!(read.attachments, vec![file]);
    assert_eq!(stored_as(&server, unsent.send_id).await, 1);
}

#[tokio::test]
async fn a_forum_posts_title_is_judged_by_automod_and_reported_and_a_thread_reply_can_be_reported()
{
    let (server, _owner, mut owner_peer, mut bob_peer, _general) = with_bob().await;
    assert!(owner_peer.engine.change(
        Change::CreateChannel(pb::CreateChannel {
            name: "ideas".into(),
            forum: true,
            ..Default::default()
        }),
        owner_peer.clock(),
    ));
    let head = owner_peer.engine.community().unwrap().head_sequence + 1;
    alongside(&mut owner_peer, bob_peer.at_head(head)).await;
    let forum = bob_peer
        .engine
        .community()
        .unwrap()
        .channels
        .iter()
        .find(|(_, c)| c.forum)
        .map(|(id, _)| *id)
        .unwrap();
    alongside(&mut owner_peer, bob_peer.ready(forum)).await;

    // Before any rule: a post whose title alone will match one, and a reply
    // in its thread.
    bob_peer.engine.send_placed(
        forum,
        None,
        "oh darn",
        "nice weather",
        vec![],
        bob_peer.clock(),
    );
    let post = alongside(&mut owner_peer, bob_peer.text(forum, "nice weather")).await;
    let root = root_of(&post);
    bob_peer
        .engine
        .send_placed(forum, Some(root), "", "a reply", vec![], bob_peer.clock());
    let reply = alongside(&mut owner_peer, bob_peer.text(forum, "a reply")).await;

    let rules = pb::AutomodRules {
        rules: vec![pb::AutomodRule {
            name: "No swearing".into(),
            trigger: Some(pb::automod_rule::Trigger::Keywords(pb::Keywords {
                terms: vec!["darn".into()],
                allow: vec![],
            })),
            exempt_roles: vec![],
            exempt_channels: vec![],
        }],
    };
    let change = Change::SetCommunity(pb::SetCommunity {
        automod: Some(rules),
        ..Default::default()
    });
    assert!(owner_peer.engine.change(change, owner_peer.clock()));
    let head = owner_peer.engine.community().unwrap().head_sequence + 1;
    alongside(&mut owner_peer, bob_peer.at_head(head)).await;

    // A title that matches is refused at send, the body clean.
    bob_peer
        .engine
        .send_placed(forum, None, "darn again", "clean", vec![], bob_peer.clock());
    bob_peer
        .until(|e| matches!(e, Event::Failed { channel: Some(c), message, .. } if *c == forum && message.contains("No swearing")))
        .await;

    // A member reading the forum later sees the post held by its title.
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.ready(forum)).await;
    let got = alongside(&mut owner_peer, carol_peer.text(forum, "nice weather")).await;
    assert_eq!(got.held.as_deref(), Some("No swearing"));

    // Carol reports the post and the reply in its thread: the moderator
    // gets both, the post with its title.
    for id in [post.id, reply.id] {
        carol_peer.engine.report(
            forum,
            id,
            pb::ReportReason::Harassment,
            "",
            carol_peer.clock(),
        );
        alongside(
            &mut owner_peer,
            carol_peer.until(|e| matches!(e, Event::Reported { message, .. } if *message == id)),
        )
        .await;
    }
    let Event::Reports(reports) = owner_peer
        .until(|e| matches!(e, Event::Reports(r) if r.len() == 2))
        .await
    else {
        unreachable!()
    };
    let shown = |id: u64| {
        let r = reports.iter().find(|r| r.message == id).unwrap();
        assert_eq!(r.problem, None);
        let m = r.reported.as_ref().unwrap();
        (m.title.clone(), m.text.clone())
    };
    assert_eq!(shown(post.id), ("oh darn".into(), "nice weather".into()));
    assert_eq!(shown(reply.id), (String::new(), "a reply".into()));
}

// -- Bots ---------------------------------------------------------------------

/// A community whose server takes bots, set up as [`set_up`] does.
async fn set_up_with_bots() -> (TestServer, Person, Peer, u64) {
    let server = TestServer::start_configured(fresh_database().await, |c| c.bots = true).await;
    let owner = Person::new();
    let intent = Intent::Found {
        claim_token: server.claim_token.clone().unwrap(),
        name: "Friends".into(),
        invite_code: b"welcome".to_vec(),
    };
    let mut peer = Peer::of(&server, &owner, intent).await;
    peer.until(|e| matches!(e, Event::ChannelReady { .. }))
        .await;
    let general = peer.channel("general");
    (server, owner, peer, general)
}

/// The change adding `bot`, by its card, to `channel` with `permissions`.
fn add_bot(
    bot: &Person,
    channel: u64,
    permissions: moose_core::permissions::Permissions,
) -> Change {
    add_bot_with(bot, channel, permissions, [7; 32], &[])
}

/// As [`add_bot`], with the card's command key and commands.
fn add_bot_with(
    bot: &Person,
    channel: u64,
    permissions: moose_core::permissions::Permissions,
    command_key: [u8; 32],
    commands: &[(String, String)],
) -> Change {
    let card = moose_core::community::sign_card(
        &bot.identity,
        bot.document_at("weather@bot.invalid", 1),
        "Weather",
        command_key,
        commands,
    );
    Change::AddBot(pb::AddBot {
        card: Some(card),
        grants: vec![pb::ChannelGrant {
            channel,
            permissions: permissions.0,
        }],
    })
}

#[tokio::test]
async fn a_bot_added_to_one_channel_reads_and_answers_there_and_nowhere_else() {
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    assert!(
        owner_peer
            .engine
            .change(create_channel("ops"), owner_peer.clock())
    );
    let ops = loop {
        owner_peer.run_for(Duration::from_millis(100)).await;
        if let Some((id, _)) = owner_peer
            .engine
            .text_channels()
            .into_iter()
            .find(|(_, n)| n == "ops")
        {
            break id;
        }
    };
    owner_peer.ready(ops).await;
    let bot = Person::new();
    let keys = keys_for(&bot, &bot.device, bot.document_at("weather@bot.invalid", 1));
    let mut bot_peer = Peer::connect(&server, keys, Intent::SignIn).await;
    let grant = P::VIEW_CHANNEL
        .union(P::SEND_MESSAGES)
        .union(P::READ_MESSAGE_HISTORY);
    assert!(
        owner_peer
            .engine
            .change(add_bot(&bot, ops, grant), owner_peer.clock())
    );
    alongside(&mut owner_peer, bot_peer.ready(ops)).await;
    owner_peer.send(general, "not for bots").await;
    owner_peer.send(ops, "deploy?").await;
    alongside(&mut owner_peer, bot_peer.text(ops, "deploy?")).await;
    bot_peer.send(ops, "deployed").await;
    alongside(&mut bot_peer, owner_peer.text(ops, "deployed")).await;
    assert!(
        !bot_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.channel == general)),
        "the bot read #general"
    );
    assert!(
        !bot_peer
            .engine
            .text_channels()
            .iter()
            .any(|(id, _)| *id == general)
    );
}

#[tokio::test]
async fn a_bot_running_while_it_is_taken_out_and_added_again_reads_on() {
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let bot = Person::new();
    let keys = keys_for(&bot, &bot.device, bot.document_at("weather@bot.invalid", 1));
    let mut bot_peer = Peer::connect(&server, keys, Intent::SignIn).await;
    let add = || add_bot(&bot, general, P::VIEW_CHANNEL.union(P::SEND_MESSAGES));
    let now = owner_peer.clock();
    assert!(owner_peer.engine.change(add(), now));
    alongside(&mut owner_peer, bot_peer.ready(general)).await;

    let kick = Change::Kick(pb::Kick {
        member: bot.id().to_vec(),
        ..Default::default()
    });
    assert!(owner_peer.engine.change(kick, now));
    owner_peer.run_for(Duration::from_millis(500)).await;
    owner_peer.send(general, "while out").await;
    let now = owner_peer.clock();
    assert!(owner_peer.engine.change(add(), now));
    owner_peer.run_for(Duration::from_millis(500)).await;
    // Its packages were dropped as it was added, by an entry of the
    // owner's: the server has it connect again and publish.
    alongside(
        &mut owner_peer,
        bot_peer.run_through_closes(Duration::from_secs(2)),
    )
    .await;
    owner_peer.send(general, "back").await;
    alongside(&mut owner_peer, bot_peer.text(general, "back")).await;
    assert!(!bot_peer.heard("while out"));
}

#[tokio::test]
async fn a_server_with_bots_off_refuses_adding_one() {
    use moose_core::permissions::Permissions as P;
    let (_server, _owner, mut owner_peer, general) = set_up().await;
    let bot = Person::new();
    assert!(
        owner_peer
            .engine
            .change(add_bot(&bot, general, P::VIEW_CHANNEL), owner_peer.clock())
    );
    let failed = owner_peer
        .until(|e| matches!(e, Event::Failed { .. }))
        .await;
    assert!(
        format!("{failed:?}").contains("sudo moose set MOOSE_BOTS=yes"),
        "{failed:?}"
    );
    assert!(
        !owner_peer
            .engine
            .community()
            .unwrap()
            .is_member(&bot.identity.public())
    );
}

// -- Webhooks -----------------------------------------------------------------

fn create_webhook(channel: u64, token: &[u8]) -> Change {
    use sha2::Digest;
    Change::CreateWebhook(pb::CreateWebhook {
        channel,
        name: "CI".into(),
        token_hash: sha2::Sha256::digest(token).to_vec(),
        relay_bot: vec![],
    })
}

/// Posts `body` to webhook `id` with `token`; answers the status.
async fn post_hook(server: &TestServer, id: u64, token: &[u8], body: &str) -> u16 {
    use base64::Engine as _;
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token);
    reqwest::Client::new()
        .post(format!("http://{}/v1/hooks/{id}/{token}", server.addr))
        .header("content-type", "application/json")
        .body(body.to_owned())
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// Makes a webhook in `channel` by the owner's engine; returns its id.
async fn made_webhook(peer: &mut Peer, channel: u64, token: &[u8]) -> u64 {
    assert!(
        peer.engine
            .change(create_webhook(channel, token), peer.clock())
    );
    loop {
        peer.run_for(Duration::from_millis(50)).await;
        if let Some(id) = peer
            .engine
            .community()
            .and_then(|c| c.webhooks.keys().next_back().copied())
        {
            return id;
        }
    }
}

async fn waiting_posts(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM webhook_posts")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_webhook_takes_posts_only_with_its_current_token() {
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let id = made_webhook(&mut owner_peer, general, b"first token").await;
    assert_eq!(
        post_hook(&server, id, b"first token", r#"{"content":"deploy done"}"#).await,
        204
    );
    assert_eq!(
        post_hook(&server, id, b"first token", r#"{"text":"slack form"}"#).await,
        204
    );
    assert_eq!(waiting_posts(&server).await, 2);
    assert_eq!(
        post_hook(&server, id, b"wrong token", r#"{"content":"x"}"#).await,
        404
    );
    assert_eq!(
        post_hook(&server, id + 1000, b"first token", r#"{"content":"x"}"#).await,
        404
    );
    assert_eq!(
        post_hook(&server, id, b"first token", r#"{"content":"   "}"#).await,
        400
    );
    let long = format!(r#"{{"content":"{}"}}"#, "x".repeat(4001));
    assert_eq!(post_hook(&server, id, b"first token", &long).await, 400);
    let huge = format!(r#"{{"content":"{}"}}"#, "x".repeat(17 * 1024));
    assert_eq!(post_hook(&server, id, b"first token", &huge).await, 413);
    // A new token retires the old URL.
    use sha2::Digest;
    let rotate = Change::RotateWebhook(pb::RotateWebhook {
        webhook: id,
        token_hash: sha2::Sha256::digest(b"second token").to_vec(),
    });
    assert!(owner_peer.engine.change(rotate, owner_peer.clock()));
    let rotated = loop {
        owner_peer.run_for(Duration::from_millis(50)).await;
        if post_hook(&server, id, b"second token", r#"{"content":"after"}"#).await == 204 {
            break true;
        }
    };
    assert!(rotated);
    assert_eq!(
        post_hook(&server, id, b"first token", r#"{"content":"x"}"#).await,
        404
    );
    // Past the burst, posts are refused for a while.
    let mut statuses = Vec::new();
    for _ in 0..12 {
        statuses.push(post_hook(&server, id, b"second token", r#"{"content":"spam"}"#).await);
    }
    assert!(statuses.contains(&429), "{statuses:?}");
}

#[tokio::test]
async fn no_more_posts_wait_than_may_when_many_come_at_once() {
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let id = made_webhook(&mut owner_peer, general, b"token").await;
    sqlx::query(
        "INSERT INTO webhook_posts (webhook, channel, content, received_at)
         SELECT $1, $2, 'x', extract(epoch FROM now())::bigint FROM generate_series(1, 99)",
    )
    .bind(id as i64)
    .bind(general as i64)
    .execute(&server.pool)
    .await
    .unwrap();
    // Holds every post back until all of them are there.
    let mut held = server.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE webhook_posts IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let posts = futures_util::future::join_all(
        (0..8).map(|_| post_hook(&server, id, b"token", r#"{"content":"x"}"#)),
    );
    let let_go = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        held.commit().await.unwrap();
    };
    let (statuses, ()) = tokio::join!(posts, let_go);
    let taken = statuses.iter().filter(|s| **s == 204).count();
    assert_eq!(
        (taken, waiting_posts(&server).await),
        (1, 100),
        "{statuses:?}"
    );
}

/// Whoever made a webhook knows its address, so it is a way in for them.
#[tokio::test]
async fn a_webhook_takes_nothing_while_its_makers_account_is_suspended() {
    use moose_server::operator;
    let (server, owner, mut owner_peer, general) = set_up_with_bots().await;
    let id = made_webhook(&mut owner_peer, general, b"token").await;
    make_home_account(&server, &owner, "owner").await;
    let post = async || post_hook(&server, id, b"token", r#"{"content":"x"}"#).await;
    operator::suspend(&server.pool, "owner").await.unwrap();
    assert_eq!(post().await, 404);
    operator::resume(&server.pool, "owner").await.unwrap();
    assert_eq!(post().await, 204);
}

#[tokio::test]
async fn a_server_with_bots_off_takes_no_webhooks() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    assert!(
        owner_peer
            .engine
            .change(create_webhook(general, b"t"), owner_peer.clock())
    );
    let failed = owner_peer
        .until(|e| matches!(e, Event::Failed { .. }))
        .await;
    assert!(
        format!("{failed:?}").contains("sudo moose set MOOSE_BOTS=yes"),
        "{failed:?}"
    );
    // Every hook path is unknown, whatever it names.
    assert_eq!(post_hook(&server, 1, b"t", r#"{"content":"x"}"#).await, 404);
}

/// A bot signed in and added to `channel` with View, Send and Read History,
/// listing the command `weather`; its peer and command secret.
async fn bot_in(
    server: &TestServer,
    owner_peer: &mut Peer,
    channel: u64,
) -> (Person, Peer, moose_core::bot_commands::CommandSecret) {
    use moose_core::permissions::Permissions as P;
    let bot = Person::new();
    let secret = moose_core::bot_commands::CommandSecret::generate();
    let keys = keys_for(&bot, &bot.device, bot.document_at("weather@bot.invalid", 1));
    let mut bot_peer = Peer::connect(server, keys, Intent::SignIn).await;
    let grant = P::VIEW_CHANNEL
        .union(P::SEND_MESSAGES)
        .union(P::READ_MESSAGE_HISTORY);
    let commands = [("weather".to_owned(), "Today's forecast".to_owned())];
    let add = add_bot_with(&bot, channel, grant, secret.public(), &commands);
    assert!(owner_peer.engine.change(add, owner_peer.clock()));
    alongside(owner_peer, bot_peer.ready(channel)).await;
    (bot, bot_peer, secret)
}

async fn stored_messages(server: &TestServer, channel: u64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel = $1")
        .bind(channel as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_webhook_post_shows_once_when_two_member_apps_may_relay_it() {
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    let id = made_webhook(&mut owner_peer, general, b"token").await;
    alongside(&mut owner_peer, alice_peer.at_head(id)).await;
    let before = stored_messages(&server, general).await;
    for n in 0..3 {
        let body = format!(r#"{{"content":"post {n}"}}"#);
        assert_eq!(post_hook(&server, id, b"token", &body).await, 204);
    }
    for n in 0..3 {
        let body = format!("post {n}");
        let seen = alongside(&mut owner_peer, alice_peer.text(general, &body)).await;
        assert_eq!(seen.webhook, Some(id));
        let seen = alongside(&mut alice_peer, owner_peer.text(general, &body)).await;
        assert_eq!(seen.webhook, Some(id));
    }
    // Both apps keep running: neither sends a post the other sent.
    alongside(&mut owner_peer, alice_peer.run_for(Duration::from_secs(2))).await;
    assert_eq!(stored_messages(&server, general).await, before + 3);
    assert_eq!(waiting_posts(&server).await, 0);
    let again = |p: &Peer| {
        p.events
            .iter()
            .filter(|e| matches!(e, Event::Message(m) if m.text.starts_with("post ")))
            .count()
    };
    assert_eq!((again(&owner_peer), again(&alice_peer)), (0, 0));
}

/// Whoever made a webhook knows its URL: it stops with their ban, also
/// where the one banning may not delete webhooks, and starts again for
/// whoever gives it a new one.
#[tokio::test]
async fn a_webhook_takes_no_posts_while_its_maker_is_banned() {
    use sha2::Digest;
    let (server, owner, owner_peer, general) = set_up_with_bots().await;
    drop(owner_peer);
    let (mut admin, _) = Client::login(&server, &owner).await;
    let mallory = Person::new();
    let (mut theirs, _) = Client::login(&server, &mallory).await;
    submitted(&mut theirs, &mallory, join(&mallory, b"welcome")).await;
    let manage = moose_core::permissions::Permissions::MANAGE_CHANNELS.0;
    given_role(&mut admin, &owner, &mallory, manage).await;
    let hook = submitted(&mut theirs, &mallory, create_webhook(general, b"theirs")).await;
    let post = r#"{"content":"hi"}"#;
    assert_eq!(post_hook(&server, hook, b"theirs", post).await, 204);
    let ban = Change::Ban(pb::Ban {
        member: mallory.id().to_vec(),
        ..Default::default()
    });
    submitted(&mut admin, &owner, ban).await;
    assert_eq!(post_hook(&server, hook, b"theirs", post).await, 404);
    let rotate = Change::RotateWebhook(pb::RotateWebhook {
        webhook: hook,
        token_hash: sha2::Sha256::digest(b"new").to_vec(),
    });
    submitted(&mut admin, &owner, rotate).await;
    assert_eq!(post_hook(&server, hook, b"new", post).await, 204);
}

#[tokio::test]
async fn a_webhook_named_for_a_bot_is_relayed_by_the_bot_alone() {
    use sha2::Digest;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let (bot, mut bot_peer, _) = bot_in(&server, &mut owner_peer, general).await;
    let create = Change::CreateWebhook(pb::CreateWebhook {
        channel: general,
        name: "CI".into(),
        token_hash: sha2::Sha256::digest(b"token").to_vec(),
        relay_bot: bot.identity.public().to_vec(),
    });
    assert!(owner_peer.engine.change(create, owner_peer.clock()));
    let id = loop {
        owner_peer.run_for(Duration::from_millis(50)).await;
        if let Some(id) = owner_peer
            .engine
            .community()
            .and_then(|c| c.webhooks.keys().next_back().copied())
        {
            break id;
        }
    };
    assert_eq!(
        post_hook(&server, id, b"token", r#"{"content":"built"}"#).await,
        204
    );
    let seen = alongside(&mut bot_peer, owner_peer.text(general, "built")).await;
    assert_eq!(seen.sender, bot.identity.public());
    assert_eq!(seen.webhook, Some(id));

    // Bots don't go to a community that moved here: it is said, and nothing is
    // taken that nobody would pass on.
    drop((owner_peer, bot_peer));
    let server = server
        .restart_after(async |pool| {
            for sql in [
                "INSERT INTO spaces (id, creator, kind) SELECT 77, identity_key, 0 FROM identities LIMIT 1",
                "UPDATE governance_log SET space = 77",
            ] {
                sqlx::query(sql).execute(pool).await.unwrap();
            }
        })
        .await;
    let post = r#"{"content":"built"}"#;
    assert_eq!(post_hook(&server, id, b"token", post).await, 503);
}

#[tokio::test]
async fn a_post_in_a_community_that_moved_here_is_passed_on_by_a_members_app() {
    let (server, owner, mut owner_peer, general) = set_up_with_bots().await;
    let id = made_webhook(&mut owner_peer, general, b"token").await;
    drop(owner_peer);
    let server = server
        .restart_after(async |pool| {
            for sql in [
                "INSERT INTO spaces (id, creator, kind) SELECT 77, identity_key, 0 FROM identities LIMIT 1",
                "UPDATE governance_log SET space = 77",
            ] {
                sqlx::query(sql).execute(pool).await.unwrap();
            }
        })
        .await;
    let keys = || keys_for(&owner, &owner.device, owner.document(1, vec![]));
    let mut peer = Peer::connect(&server, keys(), Intent::SignIn).await;
    let mut moved = Engine::in_space(keys(), DOMAIN, 77, Intent::SignIn).unwrap();
    moved.open_space(peer.clock());
    peer.spaces.push(moved);
    peer.until_in(77, |e| matches!(e, Event::ChannelReady { .. }))
        .await;
    let post = r#"{"content":"built"}"#;
    assert_eq!(post_hook(&server, id, b"token", post).await, 204);
    let seen = peer.text_in(77, general, "built").await;
    assert_eq!(seen.webhook, Some(id));
    assert_eq!(waiting_posts(&server).await, 0);
}

#[tokio::test]
async fn a_command_opens_for_its_bot_with_its_channel_and_sender() {
    let (server, owner, mut owner_peer, general) = set_up_with_bots().await;
    let (bot, mut bot_peer, secret) = bot_in(&server, &mut owner_peer, general).await;
    let to = bot.identity.public();
    owner_peer
        .engine
        .send_command(general, &to, "weather", "paris", owner_peer.clock());
    let got = alongside(
        &mut owner_peer,
        bot_peer.until(|e| matches!(e, Event::Message(m) if m.command.is_some())),
    )
    .await;
    let Event::Message(m) = got else {
        unreachable!()
    };
    assert_eq!(m.sender, owner.identity.public());
    let opened =
        moose_core::bot_commands::open(&secret, m.command.as_ref().unwrap(), general, &m.sender);
    assert_eq!(opened, Some(("weather".to_owned(), "paris".to_owned())));
    // A command the bot doesn't list is refused before anything is sent.
    owner_peer
        .engine
        .send_command(general, &to, "news", "", owner_peer.clock());
    owner_peer
        .until(|e| matches!(e, Event::Failed { channel: Some(c), .. } if *c == general))
        .await;
}

/// Sent all the same, it would show as used while its bot never reads it.
#[tokio::test]
async fn a_command_for_a_bot_that_never_connected_is_refused_and_not_sent() {
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let bot = Person::new();
    let secret = moose_core::bot_commands::CommandSecret::generate();
    let commands = [("weather".to_owned(), "Today's forecast".to_owned())];
    let grant = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
    let add = add_bot_with(&bot, general, grant, secret.public(), &commands);
    assert!(owner_peer.engine.change(add, owner_peer.clock()));
    let to = bot.identity.public();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while (owner_peer.engine.community()).is_none_or(|c| c.bot(&to).is_none()) {
        assert!(tokio::time::Instant::now() < deadline, "never added");
        owner_peer.run_for(Duration::from_millis(50)).await;
    }
    let before = stored_messages(&server, general).await;
    owner_peer
        .engine
        .send_command(general, &to, "weather", "paris", owner_peer.clock());
    owner_peer
        .until(|e| matches!(e, Event::Failed { channel: Some(c), message, .. } if *c == general && message.contains("can't read this channel yet")))
        .await;
    owner_peer.run_for(Duration::from_millis(300)).await;
    assert_eq!(stored_messages(&server, general).await, before);
}

#[tokio::test]
async fn the_sweep_keeps_only_fresh_posts_of_live_webhooks() {
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    // The owner's app would relay the posts this test leaves waiting.
    owner_peer.engine.set_relaying(false, owner_peer.clock());
    let id = made_webhook(&mut owner_peer, general, b"token").await;
    let now = now_ms() as i64 / 1000;
    for (webhook, received_at, content) in [
        (id as i64, now, "fresh"),
        (id as i64, now - 25 * 3600, "a day old"),
        // An earlier entry, so a webhook since deleted.
        (id as i64 - 1, now, "of no webhook"),
        // Past the log the sweep reads: a webhook made while it runs.
        (id as i64 + 1000, now, "of a newer webhook"),
    ] {
        sqlx::query(
            "INSERT INTO webhook_posts (webhook, channel, content, received_at) VALUES ($1, $2, $3, $4)",
        )
        .bind(webhook)
        .bind(general as i64)
        .bind(content)
        .bind(received_at)
        .execute(&server.pool)
        .await
        .unwrap();
    }
    moose_server::webhooks::expire(&server.app).await.unwrap();
    moose_server::webhooks::forget_removed(&server.app)
        .await
        .unwrap();
    let left: Vec<String> =
        sqlx::query_scalar("SELECT content FROM webhook_posts ORDER BY content")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    assert_eq!(left, ["fresh", "of a newer webhook"]);
}

#[tokio::test]
async fn a_bot_sending_fast_is_slowed_and_loses_nothing() {
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let (_bot, mut bot_peer, _) = bot_in(&server, &mut owner_peer, general).await;
    // As a bot that tries to send sealed would: the server issues it no
    // tokens, so its texts go signed in under its own allowance.
    bot_peer.engine.set_sealed_sending(true);
    let before = stored_messages(&server, general).await;
    for n in 0..15 {
        bot_peer
            .engine
            .send_text(general, &format!("t{n}"), bot_peer.clock());
    }
    alongside(&mut owner_peer, bot_peer.run_for(Duration::from_secs(1))).await;
    // At most a burst of 10, then 1 a second.
    let sent = stored_messages(&server, general).await - before;
    assert!(sent <= 12, "{sent} stored in the first second");
    alongside(&mut bot_peer, owner_peer.text(general, "t14")).await;
    assert_eq!(sealed_texts(&server).await, 0);
}

// -- The bot runner ------------------------------------------------------------

/// A forward receiver: answers 204 to each POST and hands on its
/// signature header and body.
async fn forward_receiver() -> (String, mpsc::UnboundedReceiver<(String, String)>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut buf = [0u8; 4096];
            let (head, body) = loop {
                let n = stream.read(&mut buf).await.unwrap();
                seen.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&seen).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break (head.to_owned(), body.to_owned());
                    }
                }
            };
            let signature = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .starts_with("x-moose-signature:")
                        .then(|| l.split_once(':').unwrap().1.trim().to_owned())
                })
                .unwrap_or_default();
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n")
                .await
                .unwrap();
            let _ = tx.send((signature, body));
        }
    });
    (url, rx)
}

/// The next of `incoming` that `pick` accepts; fails after a minute.
async fn heard(
    incoming: &mut mpsc::UnboundedReceiver<moose_bot::Handing>,
    mut pick: impl FnMut(&moose_bot::Incoming) -> bool,
) -> moose_bot::Incoming {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let event = incoming.recv().await.expect("the bot runs").done();
            if pick(&event) {
                return event;
            }
        }
    })
    .await
    .expect("heard within a minute")
}

#[tokio::test]
async fn the_bot_runner_answers_a_command_and_forwards_it_signed() {
    use moose_bot::{Config, Incoming, Outgoing, State};
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let dir = std::env::temp_dir().join(format!(
        "moose-bot-{}",
        moose_server::random_bytes::<8>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ));
    let mut state = State::init(&dir, "Weather").unwrap();
    state
        .set_commands(vec![("weather".into(), "Today's forecast".into())])
        .unwrap();
    let card = {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(state.card())
            .unwrap();
        Signed::decode(bytes.as_slice()).unwrap()
    };
    let forward_key = state.forward_secret();
    let (forward, mut forwarded) = forward_receiver().await;
    let config = Config {
        server: DOMAIN.into(),
        gateway: Some(format!("ws://{}/v1/gateway", server.addr)),
        forward: Some(forward),
    };
    let (incoming_tx, mut incoming) = mpsc::unbounded_channel();
    let (outgoing, outgoing_rx) = mpsc::unbounded_channel();
    let runner = {
        let dir = dir.clone();
        tokio::spawn(async move { moose_bot::run(&dir, config, incoming_tx, outgoing_rx).await })
    };
    heard(&mut incoming, |e| matches!(e, Incoming::Ready { .. })).await;
    let may = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
    bot_reads(&mut owner_peer, &dir, card, general, may).await;
    owner_peer.engine.send_command(
        general,
        &state.identity(),
        "weather",
        "paris",
        owner_peer.clock(),
    );
    let command = alongside(
        &mut owner_peer,
        heard(&mut incoming, |e| matches!(e, Incoming::Command { .. })),
    )
    .await;
    let Incoming::Command {
        channel,
        name,
        args,
        channel_name,
        ..
    } = &command
    else {
        unreachable!()
    };
    assert_eq!(
        (
            *channel,
            name.as_str(),
            args.as_str(),
            channel_name.as_str()
        ),
        (general, "weather", "paris", "general")
    );
    outgoing
        .send(Outgoing::Send {
            channel: general,
            text: "Sunny in paris".into(),
        })
        .unwrap();
    owner_peer.text(general, "Sunny in paris").await;
    // The command was forwarded, signed with the forward secret.
    let (signature, body) = tokio::time::timeout(Duration::from_secs(10), forwarded.recv())
        .await
        .unwrap()
        .unwrap();
    use hmac::Mac;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(
        &(0..32)
            .map(|i| u8::from_str_radix(&forward_key[2 * i..2 * i + 2], 16).unwrap())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    mac.update(body.as_bytes());
    let expected: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(signature, format!("sha256={expected}"));
    // The published field names, as bots in other languages read them.
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        (
            &body["type"],
            &body["channel"],
            &body["channelName"],
            &body["name"],
            &body["args"]
        ),
        (
            &"command".into(),
            &general.into(),
            &"general".into(),
            &"weather".into(),
            &"paris".into()
        )
    );
    // Closing the sends ends the run, with the state saved.
    drop(outgoing);
    tokio::time::timeout(Duration::from_secs(10), runner)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(State::load(&dir).is_ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join(moose_bot::STATE_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "the state file is readable by others");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_bot_killed_at_any_moment_reads_on_after_a_restart() {
    use moose_bot::{Config, Incoming, State};
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let dir = std::env::temp_dir().join(format!(
        "moose-bot-{}",
        moose_server::random_bytes::<8>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ));
    let state = State::init(&dir, "Weather").unwrap();
    let card = {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(state.card())
            .unwrap();
        Signed::decode(bytes.as_slice()).unwrap()
    };
    let config = Config {
        server: DOMAIN.into(),
        gateway: Some(format!("ws://{}/v1/gateway", server.addr)),
        forward: None,
    };
    let start = |dir: std::path::PathBuf, config: Config| {
        let (incoming_tx, incoming) = mpsc::unbounded_channel();
        let (outgoing, outgoing_rx) = mpsc::unbounded_channel();
        let task =
            tokio::spawn(
                async move { moose_bot::run(&dir, config, incoming_tx, outgoing_rx).await },
            );
        (task, incoming, outgoing)
    };
    let (task, mut incoming, _outgoing) = start(dir.clone(), config.clone());
    heard(&mut incoming, |e| matches!(e, Incoming::Ready { .. })).await;
    let may = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
    bot_reads(&mut owner_peer, &dir, card, general, may).await;
    owner_peer
        .engine
        .send_text(general, "one", owner_peer.clock());
    let one = alongside(
        &mut owner_peer,
        heard(
            &mut incoming,
            |e| matches!(e, Incoming::Message { text, .. } if text == "one"),
        ),
    )
    .await;
    noted(&dir, &one).await;
    // Stopped with no chance to save, as a kill would.
    task.abort();
    let _ = task.await;
    // Said while the bot is stopped, so it reaches the bot only as history.
    let before = stored_messages(&server, general).await;
    owner_peer
        .engine
        .send_text(general, "two", owner_peer.clock());
    while stored_messages(&server, general).await == before {
        owner_peer.run_for(Duration::from_millis(100)).await;
    }
    let (task, mut incoming, outgoing) = start(dir.clone(), config);
    let mut texts = Vec::new();
    alongside(
        &mut owner_peer,
        heard(&mut incoming, |e| match e {
            Incoming::Message { text, .. } => {
                texts.push(text.clone());
                text == "two"
            }
            _ => false,
        }),
    )
    .await;
    // Handed on once: "one" went before the stop.
    assert_eq!(texts, ["two"]);
    drop(outgoing);
    let _ = task.await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// A bot set up in a folder of its own, with the card an admin adds it by.
fn fresh_bot() -> (std::path::PathBuf, moose_bot::State, Signed) {
    let dir = std::env::temp_dir().join(format!(
        "moose-bot-{}",
        moose_server::random_bytes::<8>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ));
    let state = moose_bot::State::init(&dir, "Weather").unwrap();
    let card = {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(state.card())
            .unwrap();
        Signed::decode(bytes.as_slice()).unwrap()
    };
    (dir, state, card)
}

/// Adds the bot whose state is in `dir` to `channel`, and returns once it
/// reads there: what is said before that isn't for it.
async fn bot_reads(
    owner: &mut Peer,
    dir: &std::path::Path,
    card: Signed,
    channel: u64,
    permissions: moose_core::permissions::Permissions,
) {
    let add = Change::AddBot(pb::AddBot {
        card: Some(card),
        grants: vec![pb::ChannelGrant {
            channel,
            permissions: permissions.0,
        }],
    });
    assert!(owner.engine.change(add, owner.clock()));
    let entry = format!("\"{channel}\":");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while !std::fs::read_to_string(dir.join(moose_bot::HANDED_FILE))
        .is_ok_and(|text| text.contains(&entry))
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the bot never read the channel"
        );
        owner.run_for(Duration::from_millis(50)).await;
    }
}

/// Returns once the bot in `dir` has on record that it handed `message`
/// on.
async fn noted(dir: &std::path::Path, message: &moose_bot::Incoming) {
    let moose_bot::Incoming::Message { channel, id, .. } = message else {
        panic!("not a message: {message:?}");
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        // Written a moment after the message is handed on, also the first
        // time.
        let record = std::fs::read_to_string(dir.join(moose_bot::HANDED_FILE));
        let record: serde_json::Value = record
            .ok()
            .and_then(|r| serde_json::from_str(&r).ok())
            .unwrap_or_default();
        let ids = record[channel.to_string()]["ids"].as_array();
        if ids.is_some_and(|ids| ids.contains(&(*id).into())) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "never noted: {record}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_bot_posts_one_text_and_says_why_one_cannot_go() {
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let (dir, _state, card) = fresh_bot();
    let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
    heard(&mut incoming, |e| {
        matches!(e, moose_bot::Incoming::Ready { .. })
    })
    .await;
    bot_reads(&mut owner_peer, &dir, card, general, P::VIEW_CHANNEL).await;
    let config = moose_bot::Config {
        server: DOMAIN.into(),
        gateway: Some(format!("ws://{}/v1/gateway", server.addr)),
        forward: None,
    };
    let post = |channel: &str, text: String| {
        let (dir, config, channel) = (dir.clone(), config.clone(), channel.to_owned());
        async move {
            let within = Duration::from_secs(60);
            let posted = moose_bot::post(&dir, config, &channel, &text, within).await;
            posted.map_err(|e| e.to_string())
        }
    };
    // While the bot runs from the same folder.
    let busy = moose_bot::post(
        &dir,
        config.clone(),
        "general",
        "hello",
        Duration::from_secs(1),
    )
    .await;
    assert!(matches!(busy, Err(moose_bot::BotError::Running(_))));
    drop(outgoing);
    task.await.unwrap().unwrap();

    let refused = alongside(&mut owner_peer, post("general", "hello".into())).await;
    assert!(refused.unwrap_err().contains("may not send"));
    let none = alongside(&mut owner_peer, post("nowhere", "hello".into())).await;
    assert!(none.unwrap_err().contains("no channel nowhere"));

    let may = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
    let grant = Change::EditBot(pb::EditBot {
        bot: moose_bot::State::load(&dir)
            .unwrap()
            .identity()
            .as_bytes()
            .to_vec(),
        grants: vec![pb::ChannelGrant {
            channel: general,
            permissions: may.0,
        }],
        card: None,
    });
    assert!(owner_peer.engine.change(grant, owner_peer.clock()));
    owner_peer.run_for(Duration::from_millis(500)).await;
    let before = stored_messages(&server, general).await;
    let long = alongside(&mut owner_peer, post("general", "x".repeat(200_000))).await;
    assert!(long.unwrap_err().contains("too long"));
    // By name and by id, one after the other though asked at once.
    let both = async {
        tokio::join!(
            post("#general", "disk full\n".into()),
            post(&general.to_string(), "disk fine".into())
        )
    };
    let (first, second) = alongside(&mut owner_peer, both).await;
    first.unwrap();
    second.unwrap();
    owner_peer.text(general, "disk full").await;
    owner_peer.text(general, "disk fine").await;
    assert_eq!(stored_messages(&server, general).await, before + 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A way to `server`'s gateway that keeps back each request for history,
/// as if the connection ended before it was answered.
async fn gateway_without_history(server: &TestServer) -> String {
    use futures_util::{SinkExt as _, StreamExt as _};
    use moose_proto::v1::client_frame::Request;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/v1/gateway", listener.local_addr().unwrap());
    let gateway = format!("ws://{}/v1/gateway", server.addr);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let client = tokio_tungstenite::accept_async(stream).await.unwrap();
            let (hub, _) = tokio_tungstenite::connect_async(gateway.as_str())
                .await
                .unwrap();
            let ((mut to_client, mut from_client), (mut to_hub, from_hub)) =
                (client.split(), hub.split());
            tokio::spawn(async move {
                while let Some(Ok(message)) = from_client.next().await {
                    let asks = matches!(&message, tokio_tungstenite::tungstenite::Message::Binary(b)
                        if pb::ClientFrame::decode(b.as_ref()).is_ok_and(|f| matches!(
                            f.request,
                            Some(Request::GetHistory(_)))));
                    if !asks && to_hub.send(message).await.is_err() {
                        return;
                    }
                }
            });
            tokio::spawn(async move {
                let _ = from_hub
                    .take_while(|m| std::future::ready(m.is_ok()))
                    .forward(&mut to_client)
                    .await;
            });
        }
    });
    url
}

/// Runs the bot in `dir` against `server`.
fn bot_runner(
    server: &TestServer,
    dir: &std::path::Path,
) -> (
    tokio::task::JoinHandle<Result<(), moose_bot::BotError>>,
    mpsc::UnboundedReceiver<moose_bot::Handing>,
    mpsc::UnboundedSender<moose_bot::Outgoing>,
) {
    let config = moose_bot::Config {
        server: DOMAIN.into(),
        gateway: Some(format!("ws://{}/v1/gateway", server.addr)),
        forward: None,
    };
    let (incoming_tx, incoming) = mpsc::unbounded_channel();
    let (outgoing, outgoing_rx) = mpsc::unbounded_channel();
    let dir = dir.to_owned();
    let task =
        tokio::spawn(async move { moose_bot::run(&dir, config, incoming_tx, outgoing_rx).await });
    (task, incoming, outgoing)
}

/// Sends `text` in `channel` and waits until the server has stored it.
async fn stored(server: &TestServer, peer: &mut Peer, channel: u64, text: &str) {
    let before = stored_messages(server, channel).await;
    peer.engine.send_text(channel, text, peer.clock());
    while stored_messages(server, channel).await == before {
        peer.run_for(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_bot_hands_on_nothing_said_before_it_could_read_a_channel() {
    use moose_bot::Incoming;
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    for text in ["a", "b", "c"] {
        stored(&server, &mut owner_peer, general, text).await;
    }
    let (dir, _state, card) = fresh_bot();
    let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
    heard(&mut incoming, |e| matches!(e, Incoming::Ready { .. })).await;
    let may = P::VIEW_CHANNEL
        .union(P::SEND_MESSAGES)
        .union(P::READ_MESSAGE_HISTORY);
    bot_reads(&mut owner_peer, &dir, card, general, may).await;
    owner_peer
        .engine
        .send_text(general, "d", owner_peer.clock());
    let mut texts = Vec::new();
    alongside(
        &mut owner_peer,
        heard(&mut incoming, |e| match e {
            Incoming::Message { text, .. } => {
                texts.push(text.clone());
                text == "d"
            }
            _ => false,
        }),
    )
    .await;
    drop(outgoing);
    let _ = task.await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(texts, ["d"]);
}

#[tokio::test]
async fn a_restarted_bot_hands_on_what_was_said_while_it_was_stopped_though_more_follows_at_once() {
    use moose_bot::Incoming;
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let (dir, _state, card) = fresh_bot();
    let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
    heard(&mut incoming, |e| matches!(e, Incoming::Ready { .. })).await;
    let may = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
    bot_reads(&mut owner_peer, &dir, card, general, may).await;
    owner_peer
        .engine
        .send_text(general, "one", owner_peer.clock());
    alongside(
        &mut owner_peer,
        heard(
            &mut incoming,
            |e| matches!(e, Incoming::Message { text, .. } if text == "one"),
        ),
    )
    .await;
    drop(outgoing);
    let _ = task.await;
    stored(&server, &mut owner_peer, general, "two").await;
    // Said as the bot starts, so it arrives live before the history page.
    let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
    owner_peer
        .engine
        .send_text(general, "three", owner_peer.clock());
    let mut texts = Vec::new();
    alongside(
        &mut owner_peer,
        heard(&mut incoming, |e| {
            if let Incoming::Message { text, .. } = e {
                texts.push(text.clone());
            }
            texts.contains(&"two".to_owned()) && texts.contains(&"three".to_owned())
        }),
    )
    .await;
    drop(outgoing);
    let _ = task.await;
    let _ = std::fs::remove_dir_all(&dir);
    texts.sort();
    assert_eq!(texts, ["three", "two"]);
}

#[tokio::test]
async fn a_bot_killed_before_it_read_what_it_missed_hands_it_on_at_the_next_start() {
    use moose_bot::{Config, Incoming};
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let (dir, _state, card) = fresh_bot();
    let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
    heard(&mut incoming, |e| matches!(e, Incoming::Ready { .. })).await;
    let may = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
    bot_reads(&mut owner_peer, &dir, card, general, may).await;
    drop(outgoing);
    let _ = task.await;
    stored(&server, &mut owner_peer, general, "two").await;
    // Started again, it hears "three" live and is killed before the page
    // of history that holds "two" arrives.
    let config = Config {
        server: DOMAIN.into(),
        gateway: Some(gateway_without_history(&server).await),
        forward: None,
    };
    let (incoming_tx, mut incoming) = mpsc::unbounded_channel();
    let (_outgoing, outgoing_rx) = mpsc::unbounded_channel();
    let task = {
        let dir = dir.clone();
        tokio::spawn(async move { moose_bot::run(&dir, config, incoming_tx, outgoing_rx).await })
    };
    heard(&mut incoming, |e| {
        matches!(e, Incoming::Ready { member: true })
    })
    .await;
    stored(&server, &mut owner_peer, general, "three").await;
    let three = alongside(
        &mut owner_peer,
        heard(
            &mut incoming,
            |e| matches!(e, Incoming::Message { text, .. } if text == "three"),
        ),
    )
    .await;
    noted(&dir, &three).await;
    task.abort();
    let _ = task.await;
    let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
    let mut texts = Vec::new();
    alongside(
        &mut owner_peer,
        heard(&mut incoming, |e| match e {
            Incoming::Message { text, .. } => {
                texts.push(text.clone());
                text == "two"
            }
            _ => false,
        }),
    )
    .await;
    drop(outgoing);
    let _ = task.await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(texts, ["two"]);
}

#[tokio::test]
async fn a_bot_killed_before_its_reader_is_done_with_a_message_hands_it_on_again() {
    use moose_bot::Incoming;
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let (dir, _state, card) = fresh_bot();
    let (task, mut incoming, _outgoing) = bot_runner(&server, &dir);
    heard(&mut incoming, |e| matches!(e, Incoming::Ready { .. })).await;
    let may = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
    bot_reads(&mut owner_peer, &dir, card, general, may).await;
    owner_peer
        .engine
        .send_text(general, "one", owner_peer.clock());
    let root = root_of(&owner_peer.text(general, "one").await);
    // Read, and not dealt with yet.
    let _held = alongside(&mut owner_peer, async {
        loop {
            let handing = incoming.recv().await.expect("the bot runs");
            if matches!(&handing.incoming, Incoming::Message { text, .. } if text == "one") {
                return handing;
            }
        }
    })
    .await;
    // More replies to it are dealt with than a page of history holds
    // messages.
    for n in 0..=moose_client::HISTORY_PAGE {
        let reply = format!("reply {n}");
        owner_peer
            .engine
            .send_placed(general, Some(root), "", &reply, vec![], owner_peer.clock());
        alongside(
            &mut owner_peer,
            heard(
                &mut incoming,
                |e| matches!(e, Incoming::Message { text, .. } if *text == reply),
            ),
        )
        .await;
    }
    // Time to write down whatever it counts as handed on.
    tokio::time::sleep(Duration::from_millis(500)).await;
    task.abort();
    let _ = task.await;
    let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
    alongside(
        &mut owner_peer,
        heard(
            &mut incoming,
            |e| matches!(e, Incoming::Message { text, .. } if text == "one"),
        ),
    )
    .await;
    drop(outgoing);
    let _ = task.await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_bot_killed_while_a_message_is_forwarded_forwards_it_at_the_next_start() {
    use moose_bot::{Config, Incoming};
    use moose_core::permissions::Permissions as P;
    let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
    let (dir, _state, card) = fresh_bot();
    let start = |forward: String| {
        let config = Config {
            server: DOMAIN.into(),
            gateway: Some(format!("ws://{}/v1/gateway", server.addr)),
            forward: Some(forward),
        };
        let (incoming_tx, incoming) = mpsc::unbounded_channel();
        let (outgoing, outgoing_rx) = mpsc::unbounded_channel();
        let dir = dir.clone();
        let task =
            tokio::spawn(
                async move { moose_bot::run(&dir, config, incoming_tx, outgoing_rx).await },
            );
        (task, incoming, outgoing)
    };
    // Takes the connection and never answers.
    let stuck = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (task, mut incoming, _outgoing) =
        start(format!("http://{}/hook", stuck.local_addr().unwrap()));
    heard(&mut incoming, |e| matches!(e, Incoming::Ready { .. })).await;
    let may = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
    bot_reads(&mut owner_peer, &dir, card, general, may).await;
    owner_peer
        .engine
        .send_text(general, "one", owner_peer.clock());
    let (_open, _) = alongside(&mut owner_peer, stuck.accept()).await.unwrap();
    // Time to write down whatever it counts as handed on.
    tokio::time::sleep(Duration::from_millis(500)).await;
    task.abort();
    let _ = task.await;
    let (forward, mut forwarded) = forward_receiver().await;
    let (task, _incoming, outgoing) = start(forward);
    let (_, body) = alongside(
        &mut owner_peer,
        tokio::time::timeout(Duration::from_secs(20), forwarded.recv()),
    )
    .await
    .expect("forwarded within 20 s")
    .unwrap();
    assert!(body.contains("\"one\""), "{body}");
    drop(outgoing);
    let _ = task.await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_bot_stopped_before_it_handed_on_anything_hands_on_what_was_said_meanwhile() {
    use moose_bot::Incoming;
    use moose_core::permissions::Permissions as P;
    // With history, its first read opens "a" to "c"; without, it opens
    // nothing. Either way that read only marks where the bot starts.
    for history in [true, false] {
        let (server, _owner, mut owner_peer, general) = set_up_with_bots().await;
        for text in ["a", "b", "c"] {
            stored(&server, &mut owner_peer, general, text).await;
        }
        let (dir, _state, card) = fresh_bot();
        let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
        heard(&mut incoming, |e| matches!(e, Incoming::Ready { .. })).await;
        let mut permissions = P::VIEW_CHANNEL.union(P::SEND_MESSAGES);
        if history {
            permissions = permissions.union(P::READ_MESSAGE_HISTORY);
        }
        bot_reads(&mut owner_peer, &dir, card, general, permissions).await;
        drop(outgoing);
        let _ = task.await;
        stored(&server, &mut owner_peer, general, "d").await;
        let (task, mut incoming, outgoing) = bot_runner(&server, &dir);
        let mut texts = Vec::new();
        alongside(
            &mut owner_peer,
            heard(&mut incoming, |e| match e {
                Incoming::Message { text, .. } => {
                    texts.push(text.clone());
                    text == "d"
                }
                _ => false,
            }),
        )
        .await;
        drop(outgoing);
        let _ = task.await;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(texts, ["d"], "history granted: {history}");
    }
}

#[tokio::test]
async fn a_log_founded_before_sealed_names_gets_a_key_from_its_owner_and_seals_after() {
    // Founded by hand, as an app from before sealed names did: no key.
    let (server, owner, _client) = founded().await;
    let mut owner_peer = Peer::of(&server, &owner, Intent::SignIn).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while owner_peer.engine.names_key().is_none() {
        assert!(tokio::time::Instant::now() < deadline, "no names key named");
        owner_peer.run_for(Duration::from_millis(100)).await;
    }
    let now = owner_peer.clock();
    owner_peer.engine.change(create_channel("plans"), now);
    owner_peer.until(|e| *e == Event::CommunityChanged).await;
    while owner_peer.engine.community().unwrap().channels.is_empty() {
        owner_peer.until(|e| *e == Event::CommunityChanged).await;
    }
    let held = owner_peer.engine.community().unwrap();
    let (id, channel) = held.channels.iter().next().unwrap();
    assert_eq!(channel.name, moose_core::names::PLACEHOLDER);
    assert_eq!(
        owner_peer.engine.shown_community().unwrap().channels[id].name,
        "plans"
    );
}

#[tokio::test]
async fn a_sealed_nickname_set_twice_never_repeats_its_plain_placeholder() {
    let (_server, _owner, mut owner_peer, _general) = set_up().await;
    let me = owner_peer.engine.identity().to_vec();
    for _ in 0..3 {
        let now = owner_peer.clock();
        assert!(owner_peer.engine.change(
            Change::SetNickname(pb::SetNickname {
                member: me.clone(),
                nickname: "Al".into(),
                ..Default::default()
            }),
            now,
        ));
    }
    let plain = |peer: &Peer| -> Vec<String> {
        peer.engine
            .log()
            .iter()
            .filter_map(
                |e| match moose_core::community::open_entry(e).ok()?.0.change {
                    Some(Change::SetNickname(n)) => Some(n.nickname),
                    _ => None,
                },
            )
            .collect()
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while plain(&owner_peer).len() < 3 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the nicknames stalled"
        );
        owner_peer.run_for(Duration::from_millis(100)).await;
    }
    // Apps from before sealed names compare the plain value alone: each
    // differs from the one before it, so none is refused as no change.
    let logged = plain(&owner_peer);
    assert!(logged.windows(2).all(|w| w[0] != w[1]), "{logged:?}");
    let shown = owner_peer.engine.shown_community().unwrap();
    assert_eq!(shown.members[&owner_peer.engine.identity()].nickname, "Al");
}

#[tokio::test]
async fn a_device_without_the_names_key_writes_no_name_in_the_clear() {
    let (server, _owner, mut owner_peer, _general) = set_up().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while (owner_peer.engine.community().unwrap().names_key_id).is_none() {
        assert!(tokio::time::Instant::now() < deadline, "no key was named");
        owner_peer.run_for(Duration::from_millis(100)).await;
    }
    drop(owner_peer);
    // Bob has joined with nobody there to tell him the key.
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    let me = bob_peer.engine.identity();
    while !(bob_peer.engine.community()).is_some_and(|c| c.is_member(&me)) {
        assert!(tokio::time::Instant::now() < deadline, "Bob never joined");
        bob_peer.run_for(Duration::from_millis(100)).await;
    }
    assert!(bob_peer.engine.names_key().is_none());
    let now = bob_peer.clock();
    let me = bob_peer.engine.identity().to_vec();
    assert!(!bob_peer.engine.change(
        Change::SetNickname(pb::SetNickname {
            member: me,
            nickname: "Bobby".into(),
            ..Default::default()
        }),
        now,
    ));
    let (frames, events) = bob_peer.engine.take();
    // What it asks for after a start may go out now; no change does.
    for frame in &frames {
        let request = pb::ClientFrame::decode(frame.as_slice()).unwrap().request;
        let changes = matches!(request, Some(pb::client_frame::Request::SubmitEntry(_)));
        assert!(!changes, "{request:?}");
        assert!(!frame.windows(5).any(|w| w == b"Bobby"), "{request:?}");
    }
    let refused = |e: &&Event| matches!(e, Event::Failed { channel: None, .. });
    assert_eq!(events.iter().filter(refused).count(), 1, "{events:?}");
}

#[tokio::test]
async fn a_names_key_outlives_the_device_that_made_it() {
    // The owner's device names a key and is lost before sending anything.
    let (server, owner, _client) = founded().await;
    let mut lost = Peer::of(&server, &owner, Intent::SignIn).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while lost.engine.names_key().is_none() {
        assert!(tokio::time::Instant::now() < deadline, "no names key named");
        lost.run_for(Duration::from_millis(100)).await;
    }
    let key = lost.engine.names_key();
    while lost.engine.community().unwrap().names_key_id.is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the naming never landed"
        );
        lost.run_for(Duration::from_millis(100)).await;
    }
    drop(lost);
    // Another device of the same identity derives it again.
    let mut other = Peer::of(&server, &owner, Intent::SignIn).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while other.engine.names_key().is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the key never came back"
        );
        other.run_for(Duration::from_millis(100)).await;
    }
    assert_eq!(other.engine.names_key(), key);
    let now = other.clock();
    assert!(other.engine.change(create_channel("plans"), now));
}

/// The keys `device` runs on in a community under the member key `member`
/// (with member recovery key `recovery`), for the identity's `document`.
fn member_keys_for(
    member: &SigningKey,
    recovery: moose_proto::v1::RecoveryPublic,
    document: &Signed,
    device: &SigningKey,
) -> Keys {
    use moose_core::member;
    let current = moose_core::identity::verify_document(document).unwrap();
    let member_device = member::device_key(member, &device.public());
    Keys {
        identity: SigningKey::from_seed(&member.to_seed()),
        device: SigningKey::from_seed(&member_device.to_seed()),
        document: member::document(member, recovery, &current),
        certificate: issue_device_certificate(member, member_device.public(), "", 0),
    }
}

/// Alice joins under a member key made for this community. The server
/// knows only the member key and its device; the owner learns who is
/// behind it from the profile her first text carries, sealed under the
/// names key, and keeps knowing it after a reload.
#[tokio::test]
async fn a_member_key_shows_members_who_is_behind_it_and_the_server_only_the_key() {
    use moose_core::member::{self, MemberKeys};
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.send(general, "first").await;

    let alice = Person::new();
    let identity_document = alice.document(1, vec![]);
    let member_keys = MemberKeys::generate();
    let member_key = member_keys.key.public();
    let keys = member_keys_for(
        &member_keys.key,
        member_keys.recovery.public(),
        &identity_document,
        &alice.device,
    );
    let mut engine = Engine::new(keys, DOMAIN, joining()).unwrap();
    engine.set_member_profile(member::bound_profile(
        &alice.identity,
        &verified(&identity_document),
        &member_keys.key,
    ));
    let mut alice_peer = Peer::connect_engine(&server, engine, Double::default()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    assert!(alice_peer.engine.is_member());
    alongside(&mut owner_peer, alice_peer.text(general, "first")).await;
    // Her join bound the key, by what tells the server nothing.
    let salt = member::salt(&member_keys.key);
    let bound = member::commitment(&salt, &member_key, &alice.id());
    let shown = owner_peer.engine.community().unwrap();
    assert_eq!(shown.bound.get(&member_key), Some(&bound));
    alice_peer
        .engine
        .send_text(general, "hi from alice", now_ms());
    let sent = tokio::join!(
        alice_peer.text(general, "hi from alice"),
        owner_peer.text(general, "hi from alice")
    );
    assert_eq!(sent.1.sender, member_key);
    let behind = owner_peer.engine.member_profile(&member_key).unwrap();
    assert_eq!(behind.identity_key, alice.id());
    assert_eq!(behind.display_name, "Someone");
    // The member document names no one.
    let shown = owner_peer.engine.community().unwrap();
    let document = shown.members[&member_key].identity.document();
    assert!(document.display_name.is_empty());
    assert!(member::is_member_address(&document.address));

    // The server holds the member key's document, never Alice's.
    let stored: Vec<Vec<u8>> = sqlx::query_scalar("SELECT identity_key FROM identities")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert!(stored.contains(&member_key.as_bytes().to_vec()));
    assert!(!stored.contains(&alice.id().as_bytes().to_vec()));

    // A reload keeps what the profile showed.
    let state = owner_peer.engine.snapshot();
    let restored = Engine::restore(&state, DOMAIN).unwrap();
    assert_eq!(
        restored.member_profile(&member_key).unwrap().identity_key,
        alice.id()
    );
}

/// Alice joined as an app from before 0.18 had her, with nothing that binds her
/// member key: her app binds it by an entry for that alone, which the server
/// takes and hands to everybody, once.
#[tokio::test]
async fn a_member_who_joined_unbound_is_bound_by_an_entry_of_their_own() {
    use moose_core::member::{self, MemberKeys};
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let document = alice.document(1, vec![]);
    let member = MemberKeys::generate();
    let key = member.key.public();
    let keys = member_keys_for(
        &member.key,
        member.recovery.public(),
        &document,
        &alice.device,
    );
    let mut alice_peer = Peer::connect(&server, keys, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    let bound = |peer: &Peer| peer.engine.community().unwrap().bound.get(&key).copied();
    assert_eq!((bound(&alice_peer), bound(&owner_peer)), (None, None));

    let profile = member::bound_profile(&alice.identity, &verified(&document), &member.key);
    let head = alice_peer.engine.community().unwrap().head_sequence;
    alice_peer.engine.set_member_profile(profile);
    // Its time comes within ten minutes, which this passes over; the entry is
    // made by the right clock, as the server takes no other.
    alice_peer.engine.keep_open(now_ms() + 600_000);
    alice_peer.engine.tick(now_ms());
    tokio::join!(alice_peer.at_head(head + 1), owner_peer.at_head(head + 1));
    let salt = member::salt(&member.key);
    let is = Some(member::commitment(&salt, &key, &alice.id()));
    assert_eq!((bound(&alice_peer), bound(&owner_peer)), (is, is));
    let last = alice_peer.engine.log().last().unwrap();
    let last = pb::CommunityEntry::decode(last.body.as_slice()).unwrap();
    assert!(matches!(last.change, Some(Change::BindIdentity(_))));

    // A text since that names somebody and doesn't show that the key is theirs
    // isn't her app's: nobody is called by it.
    let eve = Person::new();
    let theirs = verified(&eve.document(1, vec![]));
    let unproven = member::profile(&eve.identity, &theirs, &key);
    alice_peer.engine.set_member_profile(unproven);
    alice_peer.engine.send_text(general, "it's me", now_ms());
    tokio::join!(
        alice_peer.text(general, "it's me"),
        owner_peer.text(general, "it's me")
    );
    assert!(owner_peer.engine.doubted(&key));
    assert_eq!(owner_peer.engine.name_behind(&key), None);
    let profile = member::bound_profile(&alice.identity, &verified(&document), &member.key);
    alice_peer.engine.set_member_profile(profile);

    // Nothing more follows, and her first text shows who she is.
    alice_peer.engine.keep_open(now_ms() + 1_200_000);
    alice_peer.engine.tick(now_ms());
    alice_peer.engine.send_text(general, "hello", now_ms());
    tokio::join!(
        alice_peer.text(general, "hello"),
        owner_peer.text(general, "hello")
    );
    let community = owner_peer.engine.community().unwrap();
    assert_eq!(community.head_sequence, head + 1);
    let behind = owner_peer.engine.member_profile(&key).unwrap();
    assert_eq!(behind.identity_key, alice.id());
}

/// Alice's keys change where her member key stays, as the owner's app is
/// closed. The first text she writes since is a reply in a thread, the next is
/// deleted, and more follow than a page holds: the app that comes back knows
/// of the change by the newest page alone.
#[tokio::test]
async fn an_app_that_was_closed_learns_of_changed_keys_by_any_text() {
    use moose_core::member::{self, MemberKeys};
    let (server, owner, mut owner_peer, general) = set_up().await;
    let (alice, later) = (Person::new(), Person::new());
    let document = alice.document(1, vec![]);
    let member = MemberKeys::generate();
    let key = member.key.public();
    let recovery = member.recovery.public();
    let keys = member_keys_for(&member.key, recovery, &document, &alice.device);
    let mut alice_peer = Peer::connect(&server, keys, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    let profile = |who: &Person| {
        let document = verified(&who.document(1, vec![]));
        member::bound_profile(&who.identity, &document, &member.key)
    };
    let head = alice_peer.engine.community().unwrap().head_sequence;
    alice_peer.engine.set_member_profile(profile(&alice));
    // Her app binds her key, within ten minutes.
    alice_peer.engine.keep_open(now_ms() + 600_000);
    alice_peer.engine.tick(now_ms());
    tokio::join!(alice_peer.at_head(head + 1), owner_peer.at_head(head + 1));
    alice_peer.engine.send_text(general, "hello", now_ms());
    let root = tokio::join!(
        alice_peer.text(general, "hello"),
        owner_peer.text(general, "hello")
    );
    let behind = |peer: &Peer| peer.engine.member_profile(&key).map(|p| p.identity_key);
    assert_eq!(behind(&owner_peer), Some(alice.id()));
    let state = owner_peer.engine.snapshot();
    drop(owner_peer);

    alice_peer.engine.set_member_profile(profile(&later));
    let root = root_of(&root.0);
    let now = now_ms();
    let engine = &mut alice_peer.engine;
    engine.send_placed(general, Some(root), "", "in the thread", vec![], now);
    alice_peer.text(general, "in the thread").await;
    alice_peer.engine.send_text(general, "taken back", now_ms());
    let gone = alice_peer.text(general, "taken back").await;
    let named = [(gone.id, gone.reference)];
    let engine = &mut alice_peer.engine;
    engine.delete_message(general, &named, None, Signing::IfNeeded, now_ms());
    for n in 0..55 {
        alice_peer.send(general, &format!("more {n}")).await;
    }

    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let mut owner_peer = Peer::connect_engine(&server, engine, Double::default()).await;
    owner_peer.text(general, "more 54").await;
    owner_peer.run_for(Duration::from_millis(100)).await;
    let read = |e: &Event| matches!(e, Event::Message(m) if m.text == "in the thread");
    assert!(!owner_peer.events.iter().any(read));
    // Nothing in the texts says that the other is her too: her home does.
    assert_eq!(behind(&owner_peer), Some(alice.id()));
    assert!(owner_peer.engine.doubted(&key));
    let both = owner_peer.engine.both_behind(&key).unwrap();
    let both = [both.0.identity_key, both.1[0].identity_key];
    assert_eq!(both, [alice.id(), later.id()]);
    assert!(
        owner_peer
            .engine
            .settle_behind(&key, &alice.id(), &later.id(), true)
    );
    assert_eq!(behind(&owner_peer), Some(later.id()));
    assert!(!owner_peer.engine.doubted(&key));
    drop(owner);
}

/// Alice, a member under a member key, changes her identity's keys with her
/// recovery key: her new member key takes the membership over by the
/// statement her member recovery key signs, which only her recovery key
/// opened, so the old member key, which her old devices held, is out.
#[tokio::test]
async fn a_key_change_moves_a_member_key_membership_to_a_new_member_key() {
    use moose_core::identity::{rotate_identity, sign_rotation};
    use moose_core::member::{self, MemberKeys};
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let identity_document = alice.document(1, vec![]);
    let old = MemberKeys::generate();
    let sealed = old.seal_recovery(&alice.recovery.public().seal_key.try_into().unwrap());
    let keys = member_keys_for(
        &old.key,
        old.recovery.public(),
        &identity_document,
        &alice.device,
    );
    let mut laptop = Peer::connect(&server, keys, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    drop(laptop);

    // The key change: a new identity key and device, and a new member key
    // whose statement the member recovery key signs.
    let identity = SigningKey::generate();
    let device = SigningKey::generate();
    let certificate = issue_device_certificate(&identity, device.public(), "Laptop", 2);
    let (_, next) = rotate_identity(
        &alice.recovery,
        &identity_document,
        &identity,
        &certificate,
        2,
    )
    .unwrap();
    let member_recovery = member::open_recovery(&alice.recovery, &sealed).unwrap();
    let new = SigningKey::generate();
    let statement = sign_rotation(&member_recovery, old.key.public(), new.public(), 2);
    let keys = member_keys_for(&new, member_recovery.public(), &next, &device);
    let mut moved = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
    alongside(&mut owner_peer, moved.ready(general)).await;
    assert!(moved.engine.is_member());
    owner_peer.run_for(Duration::from_millis(300)).await;
    let members = &owner_peer.engine.community().unwrap().members;
    assert!(members.contains_key(&new.public()));
    assert!(!members.contains_key(&old.key.public()));

    // A statement the identity key alone could sign moves nothing.
    let thief = SigningKey::generate();
    let forged = sign_rotation(
        &moose_core::identity::RecoveryKey::generate(),
        new.public(),
        thief.public(),
        3,
    );
    let keys = member_keys_for(&thief, member_recovery.public(), &next, &device);
    let mut stolen = Peer::connect(&server, keys, Intent::Rotate { statement: forged }).await;
    stolen
        .until(|e| matches!(e, Event::AdmissionRefused { .. }))
        .await;
    assert!(!stolen.engine.is_member());
}

// -- Sealed sending (decision record 0006) -----------------------------------

/// Texts stored with no sender device: those sent sealed.
async fn sealed_texts(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE sender_device = '' AND NOT control")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

async fn signed_texts(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE sender_device <> '' AND NOT control")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn texts_go_sealed_paid_with_tokens_and_readers_still_see_who_sent_them() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    alice_peer.engine.set_sealed_sending(true);

    // Her first text waits for tokens, then goes sealed; the owner's
    // device shows it as hers.
    alice_peer
        .engine
        .send_text(general, "sealed hello", now_ms());
    let got = tokio::join!(
        alice_peer.text(general, "sealed hello"),
        owner_peer.text(general, "sealed hello")
    );
    assert_eq!(got.1.sender, alice.id());
    assert_eq!(got.1.device, alice.device.public());
    assert_eq!(sealed_texts(&server).await, 1);
    assert_eq!(alice_peer.double.sealed_posts, 1);
    // A second text spends a token held, with no fetch.
    let fetches = alice_peer.double.token_fetches;
    alice_peer.send(general, "and again").await;
    owner_peer.text(general, "and again").await;
    assert_eq!(alice_peer.double.token_fetches, fetches);
    assert_eq!(sealed_texts(&server).await, 2);

    // A post that fails goes again with the same send id: stored once.
    alice_peer.double.unposted = 2;
    alice_peer.send(general, "through a flaky network").await;
    owner_peer.text(general, "through a flaky network").await;
    assert_eq!(sealed_texts(&server).await, 3);

    // The owner's texts go signed in: the owner's engine didn't turn
    // sealed sending on.
    owner_peer.send(general, "signed").await;
    alice_peer.text(general, "signed").await;
    assert_eq!(sealed_texts(&server).await, 3);
}

#[tokio::test]
async fn a_text_whose_tokens_went_stale_is_paid_again_and_sent_once() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    alice_peer.engine.set_sealed_sending(true);
    alice_peer.send(general, "first").await;
    let fetches = alice_peer.double.token_fetches;

    // An entry that may narrow rights lands on the server before her
    // device hears of it: the tokens it holds are stale there. Refused
    // STALE_TOKEN, new tokens are fetched, but they carry rights her
    // replay hasn't reached, so the text goes signed in, stored once.
    let signed_before = signed_texts(&server).await;
    let next = alice_peer.engine.community().unwrap().head_sequence + 1;
    alice_peer.double.hide_from = Some(next);
    owner_peer.engine.change(
        Change::EditChannel(pb::EditChannel {
            channel: general,
            slowmode_seconds: Some(0),
            ..Default::default()
        }),
        now_ms(),
    );
    owner_peer.at_head(next).await;
    alice_peer
        .engine
        .send_text(general, "after the change", now_ms());
    alongside(
        &mut owner_peer,
        alice_peer.text(general, "after the change"),
    )
    .await;
    owner_peer.text(general, "after the change").await;
    assert_eq!(alice_peer.double.token_fetches, fetches + 1);
    assert_eq!(sealed_texts(&server).await, 1);
    assert_eq!(signed_texts(&server).await, signed_before + 1);
    // Her device hears of the entry: the tokens it was given since are
    // spent now, and no fetch follows.
    alice_peer.double.hide_from = None;
    owner_peer.send(general, "the head moved").await;
    alongside(&mut owner_peer, alice_peer.text(general, "the head moved")).await;
    alice_peer.at_head(next).await;
    alice_peer.send(general, "caught up").await;
    assert_eq!(alice_peer.double.token_fetches, fetches + 1);
    assert_eq!(sealed_texts(&server).await, 2);
}

#[tokio::test]
async fn a_server_that_refuses_token_fetches_gets_texts_signed_in() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let double = Double {
        refuse_tokens: true,
        ..Default::default()
    };
    let mut alice_peer = Peer::connect_with(
        &server,
        keys_for(&alice, &alice.device, alice.document(1, vec![])),
        joining(),
        double,
    )
    .await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    alice_peer.engine.set_sealed_sending(true);
    alice_peer.send(general, "older server").await;
    owner_peer.text(general, "older server").await;
    alice_peer.send(general, "still signed in").await;
    alice_peer.send(general, "and still").await;
    // The first text asks, and the app itself once at a random moment of the
    // hour, which may be now.
    let asked = alice_peer.double.token_fetches;
    assert!((1..=2).contains(&asked), "{asked}");
    assert_eq!(alice_peer.double.sealed_posts, 0);
    assert_eq!(sealed_texts(&server).await, 0);
}

#[tokio::test]
async fn texts_in_a_slow_mode_channel_go_signed_in() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.engine.change(
        Change::EditChannel(pb::EditChannel {
            channel: general,
            slowmode_seconds: Some(5),
            ..Default::default()
        }),
        now_ms(),
    );
    owner_peer
        .until(|e| matches!(e, Event::CommunityChanged))
        .await;
    owner_peer.engine.set_sealed_sending(true);
    owner_peer.send(general, "slow").await;
    assert_eq!(sealed_texts(&server).await, 0);
    assert_eq!(owner_peer.double.sealed_posts, 0);
}

#[tokio::test]
async fn a_member_sends_signed_in_and_sealed_again_after_it_ended() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    alice_peer.engine.set_sealed_sending(true);
    alice_peer.send(general, "before").await;
    owner_peer.text(general, "before").await;

    // Turned on for an hour, which she hasn't heard of as she writes. She
    // may read it before or after her text leaves: it asks either way.
    let next = owner_peer.engine.community().unwrap().head_sequence + 1;
    assert!(owner_peer.engine.signed_sending(general, 1, now_ms()));
    owner_peer.at_head(next).await;
    alice_peer.engine.send_text(general, "meanwhile", now_ms());
    let from = tokio::time::Instant::now();
    while alice_peer.engine.held_for_signed(general).is_empty() {
        assert!(from.elapsed() < Duration::from_secs(60), "it didn't ask");
        alice_peer.run_for(Duration::from_millis(50)).await;
    }
    assert_eq!(sealed_texts(&server).await, 1);
    assert_eq!(signed_texts(&server).await, 0);
    alice_peer.engine.send_signed(general, now_ms());
    alongside(&mut owner_peer, alice_peer.text(general, "meanwhile")).await;
    owner_peer.text(general, "meanwhile").await;
    assert_eq!(sealed_texts(&server).await, 1);
    assert_eq!(signed_texts(&server).await, 1);

    assert!(owner_peer.engine.signed_sending(general, 0, now_ms()));
    owner_peer.at_head(next + 1).await;
    alice_peer.at_head(next + 1).await;
    alice_peer.send(general, "after").await;
    owner_peer.text(general, "after").await;
    assert_eq!(sealed_texts(&server).await, 2);
    assert_eq!(signed_texts(&server).await, 1);
}

/// The texts a member may name people in: everyone, who is online, `member`
/// and a role anyone may mention, which this creates.
async fn naming_texts(owner_peer: &mut Peer, member: &Person) -> [String; 4] {
    let now = owner_peer.clock();
    let loud = Change::CreateRole(pb::CreateRole {
        name: "loud".into(),
        mentionable: true,
        ..Default::default()
    });
    assert!(owner_peer.engine.change(loud, now));
    owner_peer.run_for(Duration::from_secs(1)).await;
    let roles = &owner_peer.engine.community().unwrap().roles;
    let loud = roles.iter().find(|(_, r)| r.mentionable).unwrap().0;
    let member: String = member
        .id()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    [
        "@everyone the hall is open".into(),
        "@here the hall is open".into(),
        format!("<@{member}> the hall is open"),
        format!("<@&{loud}> the hall is open"),
    ]
}

#[tokio::test]
async fn a_text_that_mentions_people_goes_sealed_as_any_other() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let texts = naming_texts(&mut owner_peer, &owner).await;
    owner_peer.engine.set_sealed_sending(true);
    bob_peer.engine.set_sealed_sending(true);
    for text in &texts {
        owner_peer.send(general, text).await;
        let read = alongside(&mut owner_peer, bob_peer.text(general, text)).await;
        assert_eq!(read.sender, owner.id());
        // Bob may not mention everyone: his goes sealed all the same, and
        // wakes only whom he may.
        let text = format!("{text}, says Bob");
        alongside(&mut owner_peer, bob_peer.send(general, &text)).await;
    }
    assert_eq!(sealed_texts(&server).await, 8);
    assert_eq!(signed_texts(&server).await, 0);
}

/// Whether the server recorded `who` as the one that uploaded a file.
async fn uploads_of(server: &TestServer, who: &Person) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM blobs WHERE uploader = $1")
        .bind(who.id().to_vec())
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn files_go_with_no_word_of_who_sent_them_and_are_given_up_the_same_way() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.engine.set_sealed_sending(true);
    let file = owner_peer.uploaded(&server, general, b"minutes").await;
    owner_peer
        .engine
        .send_message(general, "the minutes", vec![file.clone()], now_ms());
    let read = alongside(&mut owner_peer, bob_peer.text(general, "the minutes")).await;
    assert_eq!(read.sender, owner.id());
    assert_eq!(read.attachments, vec![file.clone()]);
    assert_eq!(uploads_of(&server, &owner).await, 0);
    assert_eq!(sealed_texts(&server).await, 1);
    let blob_exists = async |blob: &[u8]| {
        sqlx::query_scalar::<_, bool>(
            "SELECT count(*) > 0 FROM blobs WHERE id = $1 AND NOT removed",
        )
        .bind(blob)
        .fetch_one(&server.pool)
        .await
        .unwrap()
    };
    assert!(blob_exists(&file.blob).await);

    // One chosen and taken out again before it was sent.
    let dropped = owner_peer.uploaded(&server, general, b"not this").await;
    assert!(blob_exists(&dropped.blob).await);
    owner_peer
        .engine
        .remove_upload(dropped.blob.clone(), now_ms());
    owner_peer.run_for(Duration::from_secs(1)).await;
    assert!(!blob_exists(&dropped.blob).await);
    assert_eq!(uploads_of(&server, &owner).await, 0);
}

/// Where the text itself must be signed in, as with slow mode, a file
/// uploaded before with no word of who did goes with it.
#[tokio::test]
async fn a_file_uploaded_sealed_goes_with_a_text_that_must_be_signed_in() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.engine.set_sealed_sending(true);
    let file = owner_peer.uploaded(&server, general, b"minutes").await;
    owner_peer.engine.change(
        Change::EditChannel(pb::EditChannel {
            channel: general,
            slowmode_seconds: Some(5),
            ..Default::default()
        }),
        now_ms(),
    );
    owner_peer
        .until(|e| matches!(e, Event::CommunityChanged))
        .await;
    owner_peer
        .engine
        .send_message(general, "slowly", vec![file.clone()], now_ms());
    let read = alongside(&mut owner_peer, bob_peer.text(general, "slowly")).await;
    assert_eq!(read.attachments, vec![file]);
    assert_eq!(signed_texts(&server).await, 1);
    assert_eq!(sealed_texts(&server).await, 0);
}

#[tokio::test]
async fn a_server_with_no_sealed_path_gets_texts_signed_in_at_once() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.engine.set_sealed_sending(true);
    owner_peer.double.sealed_not_found = true;
    // Within the send's own wait: no retry with the same tokens.
    owner_peer.send(general, "still here").await;
    owner_peer.send(general, "and again").await;
    assert_eq!(owner_peer.double.sealed_posts, 1);
    assert_eq!(sealed_texts(&server).await, 0);
}

#[tokio::test]
async fn a_server_without_sealed_sending_is_asked_again_on_the_next_connection() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.engine.set_sealed_sending(true);
    owner_peer.double.sealed_not_found = true;
    owner_peer.send(general, "still here").await;
    assert_eq!(sealed_texts(&server).await, 0);
    // The server comes back with sealed sending, on a new connection of
    // the same session.
    owner_peer.socket.close(None).await.unwrap();
    owner_peer.engine.disconnected();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    owner_peer.socket = socket;
    owner_peer.double = Double::default();
    owner_peer.ready(general).await;
    owner_peer.send(general, "sealed again").await;
    assert_eq!(sealed_texts(&server).await, 1);
}

#[tokio::test]
async fn a_sealed_text_that_failed_while_away_waits_no_longer_once_reconnected() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.engine.set_sealed_sending(true);
    owner_peer.send(general, "first").await;
    // Its posts fail three times, as while the network is down.
    owner_peer.double.unposted = 3;
    owner_peer
        .engine
        .send_text(general, "while away", owner_peer.clock());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    // Ends with every frame sent, as the app does: one left over would go
    // out before the sign-in on the next connection, which the server ends.
    loop {
        owner_peer.flush().await;
        if owner_peer.double.unposted == 0 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the posts weren't tried"
        );
        owner_peer.step(deadline).await;
    }
    owner_peer.socket.close(None).await.unwrap();
    owner_peer.engine.disconnected();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    owner_peer.socket = socket;
    // Back, its first post fails once more: it is tried again soon, as a
    // first failure is.
    owner_peer.double.unposted = 1;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while owner_peer.double.unposted > 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "it wasn't tried again"
        );
        owner_peer.step(deadline).await;
        owner_peer.flush().await;
    }
    let wait = owner_peer.engine.next_wakeup().unwrap() - owner_peer.clock();
    assert!(wait <= 4_000, "waits {wait} ms");
    owner_peer.text(general, "while away").await;
    assert_eq!(sealed_texts(&server).await, 2);
}

#[tokio::test]
async fn a_text_waiting_for_tokens_is_saved_before_anything_is_sent_for_it() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    owner_peer.engine.set_sealed_sending(true);
    owner_peer.engine.take_keep();
    // The token fetch answers later: nothing goes out for the text yet, so
    // only the state saved now keeps it across a reload.
    owner_peer
        .engine
        .send_text(general, "kept", owner_peer.clock());
    assert_eq!(owner_peer.engine.take_keep(), Keep::Queued);

    // The page reloads from that state: the text goes once it reconnects.
    let snapshot = owner_peer.engine.snapshot();
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/v1/gateway", server.addr))
        .await
        .unwrap();
    owner_peer.socket = socket;
    owner_peer.double = Double::default();
    *owner_peer.engine = Engine::restore(&snapshot, DOMAIN).unwrap();
    owner_peer.engine.set_sealed_sending(true);
    owner_peer.events.clear();
    for _ in 0..20 {
        if sealed_texts(&server).await == 1 {
            break;
        }
        owner_peer.run_for(Duration::from_millis(250)).await;
    }
    assert_eq!(sealed_texts(&server).await, 1);
}

#[tokio::test]
async fn a_report_of_a_message_sent_sealed_is_checked_against_the_stored_envelope() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    bob_peer.engine.set_sealed_sending(true);
    bob_peer.send(general, "sealed spam").await;
    assert_eq!(sealed_texts(&server).await, 1);
    let text = alongside(&mut bob_peer, owner_peer.text(general, "sealed spam")).await;

    let now = owner_peer.clock();
    owner_peer
        .engine
        .report(general, text.id, pb::ReportReason::Spam, "", now);
    alongside(
        &mut bob_peer,
        owner_peer.until(|e| matches!(e, Event::Reported { .. })),
    )
    .await;
    let Event::Reports(reports) = owner_peer
        .until(|e| matches!(e, Event::Reports(r) if !r.is_empty()))
        .await
    else {
        unreachable!()
    };
    let [report] = reports.as_slice() else {
        panic!("one report expected, got {reports:?}")
    };
    assert_eq!(report.problem, None);
    let shown = report.reported.as_ref().unwrap();
    assert_eq!(
        (shown.sender, shown.text.as_str()),
        (bob_peer.engine.identity(), "sealed spam")
    );
}

/// Submits `change` by `who` and returns its sequence.
async fn submitted(client: &mut Client, who: &Person, change: Change) -> u64 {
    let entry = client.entry(&who.identity, change).await;
    client.submit(entry).await.unwrap().sequence
}

/// Gives `member` a role with `permissions`; returns the entry's sequence.
async fn given_role(admin: &mut Client, owner: &Person, member: &Person, permissions: u64) -> u64 {
    let role = Change::CreateRole(pb::CreateRole {
        name: "Helpers".into(),
        permissions,
        ..Default::default()
    });
    let role = submitted(admin, owner, role).await;
    let give = Change::SetMemberRoles(pb::SetMemberRoles {
        member: member.id().to_vec(),
        roles: vec![role],
    });
    submitted(admin, owner, give).await
}

/// Of a message sent sealed only the apps know who wrote it. A moderator
/// who wrote one and changed keys since gets no copy of its report, and
/// doesn't see one an older app sealed to them all the same.
#[tokio::test]
async fn a_moderator_who_changed_keys_doesnt_see_the_report_of_their_own_message() {
    use moose_core::permissions::Permissions;
    use moose_core::report;
    let (server, owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    let (mut admin, _) = Client::login(&server, &owner).await;
    let manage = Permissions::MANAGE_MESSAGES.0;
    let given = given_role(&mut admin, &owner, &alice, manage).await;
    alongside(&mut owner_peer, alice_peer.at_head(given)).await;
    alice_peer.engine.set_sealed_sending(true);
    alice_peer.send(general, "sealed spam").await;
    let text = alongside(&mut alice_peer, owner_peer.text(general, "sealed spam")).await;
    assert_eq!(sealed_texts(&server).await, 1);

    let (keys, statement) = changed_keys(&alice);
    let (device, seal) = report::verify_report_key(&report::report_key(&keys.device)).unwrap();
    let new = keys.identity.public();
    let mut alice_peer = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
    // Until her new device has given the server its report key too.
    let settled = alice_peer.run_for(Duration::from_secs(4));
    alongside(&mut owner_peer, settled).await;
    assert!(owner_peer.engine.community().unwrap().is_member(&new));

    let now = owner_peer.clock();
    owner_peer
        .engine
        .report(general, text.id, pb::ReportReason::Spam, "", now);
    let reported = owner_peer.until(|e| matches!(e, Event::Reported { .. }));
    alongside(&mut alice_peer, reported).await;
    let copies: Vec<(i64, i64, Vec<u8>, Vec<u8>)> =
        sqlx::query_as("SELECT space, report, device, sealed FROM report_copies")
            .fetch_all(&server.pool)
            .await
            .unwrap();
    let [(space, id, to, sealed)] = copies.as_slice() else {
        panic!("one copy expected, got {}", copies.len())
    };
    assert_eq!(*to, owner.device.public().to_vec());

    let body = report::open(&owner.device, sealed).unwrap();
    sqlx::query(
        "INSERT INTO report_copies (space, report, device, sealed) VALUES ($1, $2, $3, $4)",
    )
    .bind(space)
    .bind(id)
    .bind(device.to_vec())
    .bind(report::seal(&seal, &body))
    .execute(&server.pool)
    .await
    .unwrap();
    alice_peer.events.clear();
    alice_peer.engine.fetch_reports(true);
    let listed = alice_peer.until(|e| matches!(e, Event::Reports(_)));
    let listed = alongside(&mut owner_peer, listed).await;
    assert_eq!(listed, Event::Reports(vec![]));
}

#[tokio::test]
async fn a_text_sent_again_under_another_id_after_a_reload_is_still_shown_once() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.send(general, "once").await;
    bob_peer.text(general, "once").await;
    let stored = bob_peer
        .double
        .captured
        .borrow()
        .iter()
        .rfind(|m| m.channel == general)
        .cloned()
        .unwrap();
    // A text still queued at the reload: the snapshot keeps the channel's
    // outbox beside its openings.
    bob_peer.double.swallow_sends = true;
    bob_peer.engine.send_text(general, "queued", now_ms());
    bob_peer.run_for(Duration::from_secs(1)).await;

    // Reloaded, Bob reads only history newer than the text.
    let double = Double {
        page_omits: vec![stored.id],
        ..Double::default()
    };
    let mut bob_peer = reconnect(&server, bob_peer, 0, double).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer
            .until(|e| matches!(e, Event::HistoryRead { channel, .. } if *channel == general))
            .await;
    })
    .await;

    // The server sends it again, live, under another id and framing.
    let mut again = stored;
    again.id += 1_000_000;
    again.envelope.extend_from_slice(&[0x78, 0x01]);
    let frame = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event {
            event: Some(pb::event::Event::Message(again)),
        })),
        space: 0,
    };
    bob_peer
        .engine
        .receive(&frame.encode_to_vec(), now_ms())
        .unwrap();
    bob_peer.run_for(Duration::from_secs(1)).await;
    let shown = bob_peer
        .events
        .iter()
        .filter(|e| matches!(e, Event::Message(m) if m.text == "once"))
        .count();
    assert_eq!(shown, 0);
}

/// Stored messages of `channel` in its history, oldest first, as the
/// server holds them.
async fn stored_texts(
    server: &TestServer,
    member: &Person,
    channel: u64,
) -> Vec<pb::StoredMessage> {
    let (mut raw, _) = Client::login(server, member).await;
    let Reply::Messages(page) = raw
        .request(Request::GetHistory(pb::GetHistory {
            ids: vec![],
            pins: false,
            thread: 0,
            channel,
            before: 0,
            limit: 100,
            ..Default::default()
        }))
        .await
        .unwrap()
    else {
        panic!("no history")
    };
    let mut texts: Vec<_> = page.messages.into_iter().filter(|m| !m.control).collect();
    texts.sort_by_key(|m| m.id);
    texts
}

#[tokio::test]
async fn an_unreadable_text_asks_for_no_keys_unless_stored_in_its_epoch_without_a_confirmed_key() {
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    owner_peer.send(general, "old").await;
    // Bob reads "old" by the owner's keyring: a key only the owner, who
    // sealed it, vouches for.
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    let old = alongside(&mut owner_peer, bob_peer.text(general, "old")).await;
    owner_peer.send(general, "bob in").await;
    let bob_in = alongside(&mut owner_peer, bob_peer.text(general, "bob in")).await;
    // Carol's join moves the channel on, past the epoch Bob derived.
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(
        &mut owner_peer,
        alongside(&mut bob_peer, carol_peer.ready(general)),
    )
    .await;
    owner_peer.send(general, "carol in").await;
    let carol_in = alongside(&mut owner_peer, bob_peer.text(general, "carol in")).await;
    let texts = stored_texts(&server, &owner, general).await;
    let epoch_of = |id: u64| texts.iter().find(|m| m.id == id).unwrap().epoch;
    let (keyring_epoch, derived_epoch, now) =
        (epoch_of(old.id), epoch_of(bob_in.id), epoch_of(carol_in.id));
    assert!(keyring_epoch < derived_epoch && derived_epoch < now);

    // Texts no key opens: one naming the keyring's epoch but stored now,
    // as a member can send any time; one stored at the epoch Bob derived.
    let unreadable = |id: u64, named: u64, stored: u64| pb::StoredMessage {
        id,
        channel: general,
        sender_device: vec![0; 32],
        epoch: stored,
        envelope: pb::Envelope {
            group_id: general.to_be_bytes().to_vec(),
            epoch: named,
            nonce: vec![0; 24],
            ciphertext: vec![1; 64],
            ..Default::default()
        }
        .encode_to_vec(),
        server_time: now_ms() / 1000,
        ..Default::default()
    };
    let double = Double {
        page_extra: vec![
            unreadable(1 << 40, keyring_epoch, now),
            unreadable((1 << 40) + 1, derived_epoch, derived_epoch),
        ],
        ..Double::default()
    };
    let mut bob_peer = reconnect(&server, bob_peer, 0, double).await;
    alongside(&mut owner_peer, async {
        bob_peer.ready(general).await;
        bob_peer
            .until(|e| matches!(e, Event::HistoryRead { channel, .. } if *channel == general))
            .await;
        bob_peer.run_for(Duration::from_secs(2)).await;
    })
    .await;
    // The keyring's key outlasted the reload, and no keys were asked for.
    assert!(
        bob_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "old"))
    );
    assert_eq!(bob_peer.double.sent_control, 0);
}

/// A member who joins on a fresh device holding `keys` for `general`, as
/// keys of its own.
async fn reader_holding(
    server: &TestServer,
    owner_peer: &mut Peer,
    general: u64,
    keys: Vec<moose_e2ee::encryption::HeldKey>,
) -> Peer {
    let member = Person::new();
    let mut engine = Engine::new(
        keys_for(&member, &member.device, member.document(1, vec![])),
        DOMAIN,
        joining(),
    )
    .unwrap();
    engine.inherit_keys(std::collections::BTreeMap::from([(general, keys)]));
    let mut peer = Peer::connect_engine(server, engine, Double::default()).await;
    alongside(owner_peer, peer.ready(general)).await;
    peer
}

#[tokio::test]
async fn a_reader_that_claims_a_request_and_sends_a_wrong_key_does_not_keep_out_the_right_one() {
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    owner_peer.send(general, "old").await;
    let old_epoch = stored_texts(&server, &owner, general).await[0].epoch;
    // Carol's device holds a wrong key for the epoch of "old", and passes
    // it on as any reader passes on the keys it holds.
    let wrong = vec![moose_e2ee::encryption::HeldKey::confirmed(
        old_epoch, [7; 32],
    )];
    let mut carol_peer = reader_holding(&server, &mut owner_peer, general, wrong).await;

    // Bob joins. Carol claims his request first and answers it with her
    // key; the owner's device finds the request claimed. Bob asks again,
    // naming Carol, and the owner answers.
    owner_peer.double.refuse_keyring_claims = 1;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(
        &mut owner_peer,
        alongside(&mut carol_peer, async {
            bob_peer.ready(general).await;
            bob_peer.text(general, "old").await;
        }),
    )
    .await;
}

#[tokio::test]
async fn a_reader_that_claims_every_request_first_does_not_keep_out_the_right_key() {
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    owner_peer.send(general, "old").await;
    let old_epoch = stored_texts(&server, &owner, general).await[0].epoch;
    let wrong = vec![moose_e2ee::encryption::HeldKey::confirmed(
        old_epoch, [7; 32],
    )];
    let mut carol_peer = reader_holding(&server, &mut owner_peer, general, wrong).await;

    // Carol's client claims every request first, also those that name
    // her, which only she can tell: the owner's device finds each one
    // claimed, and answers the one asked again anyway.
    owner_peer.double.refuse_keyring_claims = usize::MAX;
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(
        &mut owner_peer,
        alongside(&mut carol_peer, async {
            bob_peer.ready(general).await;
            bob_peer.text(general, "old").await;
        }),
    )
    .await;
}

#[tokio::test]
async fn a_request_asked_again_after_keys_fail_is_answered_by_two_other_readers_at_most() {
    let (server, owner, mut owner_peer, general) = set_up_per_channel().await;
    owner_peer.send(general, "old").await;
    let old_epoch = stored_texts(&server, &owner, general).await[0].epoch;
    let wrong = vec![moose_e2ee::encryption::HeldKey::confirmed(
        old_epoch, [7; 32],
    )];
    let mut carol_peer = reader_holding(&server, &mut owner_peer, general, wrong).await;
    let right = owner_peer.engine.epoch_keys().remove(&general).unwrap();
    let mut dave_peer = reader_holding(&server, &mut owner_peer, general, right.clone()).await;
    let mut eve_peer = reader_holding(&server, &mut owner_peer, general, right).await;
    // Carol sees that hers isn't the key of "old", and asks for that twice.
    carol_peer.double.lose_control = true;
    for secs in [10, 65] {
        carol_peer.clock_ahead_ms += secs * 1_000;
        alongside(&mut owner_peer, carol_peer.run_for(Duration::from_secs(1))).await;
    }
    carol_peer.double.lose_control = false;

    // Carol claims Bob's request and sends her key; Bob asks again, naming
    // her. Every other claim is refused, as when a member it names claims
    // it first: of the owner, Dave and Eve, who all hold the right key, two
    // answer it anyway, not all three.
    for peer in [&mut owner_peer, &mut dave_peer, &mut eve_peer] {
        peer.double.refuse_keyring_claims = usize::MAX;
    }
    let sent = |peers: [&Peer; 4]| peers.map(|p| p.double.sent_control);
    let before = sent([&owner_peer, &carol_peer, &dave_peer, &eve_peer]);
    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(
        &mut owner_peer,
        alongside(
            &mut carol_peer,
            alongside(
                &mut dave_peer,
                alongside(&mut eve_peer, async {
                    bob_peer.ready(general).await;
                    bob_peer.text(general, "old").await;
                    bob_peer.run_for(Duration::from_secs(3)).await;
                }),
            ),
        ),
    )
    .await;
    let after = sent([&owner_peer, &carol_peer, &dave_peer, &eve_peer]);
    let answers: Vec<usize> = (0..4).map(|i| after[i] - before[i]).collect();
    assert_eq!(answers[1], 1, "Carol answers only the first request");
    assert_eq!(
        answers[0] + answers[2] + answers[3],
        2,
        "two readers answer the request asked again"
    );
}

#[tokio::test]
async fn a_head_too_far_past_the_servers_is_marked_without_asking_the_sender() {
    let (_server, owner, mut owner_peer, mut bob_peer, general) = with_bob_per_channel().await;
    // The owner's client holds a chain of renames longer than a sender's
    // chain is followed for, which the server never took.
    let server_head = owner_peer.engine.community().unwrap().head_sequence;
    for i in 0..=MAX_MEMBER_ENTRIES {
        let c = owner_peer.engine.community().unwrap().clone();
        let rename = sign_entry(
            &owner.identity,
            c.head_sequence + 1,
            Some(c.head_hash),
            now_ms() / 1000,
            Change::SetCommunity(pb::SetCommunity {
                name: Some(format!("Friends {i}")),
                ..Default::default()
            }),
        );
        announce(&mut owner_peer, &rename);
    }
    let head = owner_peer.engine.community().unwrap().head_sequence;
    assert_eq!(head - server_head, MAX_MEMBER_ENTRIES + 1);

    owner_peer.send(general, "far ahead").await;
    let text = alongside(&mut owner_peer, bob_peer.text(general, "far ahead")).await;
    let marked = Event::Notice(Notice::InvalidState {
        channel: general,
        id: text.id,
    });
    alongside(&mut owner_peer, bob_peer.until(|e| *e == marked)).await;
    // Bob never asked the owner for the chain, nor replayed it.
    assert_eq!(bob_peer.double.sent_control, 0);
    assert_eq!(bob_peer.double.relays, 0);
    assert_eq!(
        bob_peer.engine.community().unwrap().head_sequence,
        server_head
    );
}

// -- A message sent again by its send id --------------------------------------

/// Sends `content` as `send_id` with the connection cut before the answer,
/// then connects an engine restored from before it was sent, as the app has
/// when another tab saved over the state that held it.
async fn send_and_forget(
    server: &TestServer,
    mut peer: Peer,
    channel: u64,
    content: pb::Content,
    thread: Option<ThreadRef>,
    send_id: [u8; 16],
) -> (Peer, [u8; 16]) {
    let state = peer.engine.snapshot();
    let now = peer.clock();
    let reference = peer.engine.send_as(channel, content, thread, send_id, now);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut gone = false;
    while !gone {
        let (frames, events) = peer.engine.take();
        let failed = |e: &Event| matches!(e, Event::Failed { .. });
        assert!(!events.iter().any(failed), "refused: {events:?}");
        for frame in frames {
            gone |= matches!(
                pb::ClientFrame::decode(frame.as_slice()).unwrap().request,
                Some(Request::SendMessage(_))
            );
            let message = WsMessage::Binary(frame.into());
            peer.socket.send(message).await.unwrap();
        }
        for (_, frame) in peer.engine.take_sealed() {
            gone = true;
            let url = format!("http://{}/v1/sealed", server.addr);
            let post = reqwest::Client::new().post(url).body(frame);
            post.send().await.unwrap();
        }
        if !gone {
            assert!(tokio::time::Instant::now() < deadline, "not sent in 20 s");
            peer.step(deadline).await;
        }
    }
    while stored_as(server, send_id).await == 0 {
        assert!(tokio::time::Instant::now() < deadline, "not stored in 20 s");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(peer);
    let engine = Engine::restore(&state, DOMAIN).unwrap();
    assert!(engine.queued().is_empty());
    let peer = Peer::connect_engine(server, engine, Double::default()).await;
    (peer, reference)
}

/// Runs `peer` until nothing is queued, and a little after.
async fn drained(peer: &mut Peer) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    peer.run_for(Duration::from_millis(500)).await;
    while !peer.engine.queued().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "still queued after 20 s"
        );
        peer.run_for(Duration::from_millis(200)).await;
    }
    peer.run_for(Duration::from_millis(700)).await;
}

/// How many texts are stored under `send_id`: the newest of a space stays
/// emptied when a moderator deletes it.
async fn stored_as(server: &TestServer, send_id: [u8; 16]) -> i64 {
    // A sealed one is stored under a hash of it and its deletion tag.
    let sealed = "sha256('moose.v1 sealed-send-id'::bytea || $1 || coalesce(delete_tag, ''))";
    let count = format!(
        "SELECT count(*) FROM messages WHERE envelope <> '' AND send_id IN ($1, substring({sealed} FOR 16))"
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(count))
        .bind(send_id.as_slice())
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// The one message `peer` shows by `reference`, once it has run a while
/// with nothing said to have failed.
async fn shown_once(peer: &mut Peer, reference: [u8; 16]) -> Text {
    let ours = |e: &Event| matches!(e, Event::Message(m) if m.reference == reference);
    let Event::Message(shown) = peer.until(ours).await else {
        unreachable!()
    };
    drained(peer).await;
    assert!(!peer.events.iter().any(ours), "shown twice");
    assert!(
        !peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Failed { .. })),
        "said to have failed: {:?}",
        peer.events
    );
    *shown
}

#[tokio::test]
async fn a_message_sent_again_after_its_answer_was_lost_is_stored_and_shown_once() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.send(general, "root").await;
    let heard = bob_peer.text(general, "root").await;
    let root = root_of(&heard);
    let mut admin = Client::login(&server, &owner).await.0;
    let forum = Change::CreateChannel(pb::CreateChannel {
        name: "ideas".into(),
        forum: true,
        ..Default::default()
    });
    let entry = admin.entry(&owner.identity, forum).await;
    admin.submit(entry).await.unwrap();
    let forum = owner_peer.channel_after("ideas").await;
    owner_peer.ready(forum).await;
    alongside(&mut owner_peer, bob_peer.ready(forum)).await;

    let text = |body: &str, title: &str, to: Option<&Text>| pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: body.into(),
            title: title.into(),
            reply_to: to.map_or_else(Vec::new, |to| to.id.to_be_bytes().to_vec()),
            reply_ref: to.map_or_else(Vec::new, |to| to.reference.to_vec()),
            ..Default::default()
        })),
    };
    let edit = pb::Content {
        kind: Some(pb::content::Kind::Edit(pb::Edit {
            target: root.id,
            target_ref: heard.reference.to_vec(),
            body: "root, edited".into(),
            ..Default::default()
        })),
    };
    for (n, (channel, thread, content)) in [
        (general, None, text("plain", "", None)),
        (general, None, text("an answer", "", Some(&heard))),
        (general, Some(root), text("in the thread", "", None)),
        (forum, None, text("please", "Dark mode", None)),
        (general, None, edit),
    ]
    .into_iter()
    .enumerate()
    {
        let id = [n as u8 + 1; 16];
        let reference;
        (owner_peer, reference) =
            send_and_forget(&server, owner_peer, channel, content.clone(), thread, id).await;
        let now = owner_peer.clock();
        let again = owner_peer
            .engine
            .send_again(channel, content, thread, id, now);
        assert_eq!(again, reference);
        let mine = alongside(&mut bob_peer, shown_once(&mut owner_peer, reference)).await;
        let theirs = shown_once(&mut bob_peer, reference).await;
        assert_eq!(stored_as(&server, id).await, 1);
        // Named alike by both, so that it can be answered and pinned.
        assert_eq!((mine.id, mine.hash), (theirs.id, theirs.hash));
        assert_eq!((mine.thread, &mine.title), (thread, &theirs.title));
    }
}

#[tokio::test]
async fn a_message_stored_with_its_files_keeps_them_when_sent_again_with_new_uploads() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let mut contents = Vec::new();
    for n in [1u8, 2] {
        let sent = uploaded(&server, &mut owner_peer, general, n).await;
        contents.push((
            sent.clone(),
            pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    body: "with a file".into(),
                    attachments: vec![sent],
                    ..Default::default()
                })),
            },
        ));
    }
    let (second, (first_file, first)) = (contents.pop().unwrap().1, contents.pop().unwrap());
    let id = [9; 16];
    let (mut owner_peer, reference) =
        send_and_forget(&server, owner_peer, general, first, None, id).await;
    let now = owner_peer.clock();
    owner_peer.engine.send_again(general, second, None, id, now);
    let mine = alongside(&mut bob_peer, shown_once(&mut owner_peer, reference)).await;
    let theirs = shown_once(&mut bob_peer, reference).await;
    assert_eq!(stored_as(&server, id).await, 1);
    assert_eq!(mine.attachments, [first_file]);
    assert_eq!(mine.attachments, theirs.attachments);
}

/// A small file sealed and uploaded for `channel`.
async fn uploaded(server: &TestServer, peer: &mut Peer, channel: u64, n: u8) -> pb::Attachment {
    use sha2::{Digest, Sha256};
    let (key, secret) = ([n; 32], [n + 100; 32]);
    let sealed = moose_core::attachment::seal(&key, b"contents");
    let hash = Sha256::digest(secret).to_vec();
    let now = peer.clock();
    let handle = peer
        .engine
        .create_upload(channel, sealed.len() as u64, hash, None, false, now);
    let Event::UploadReady { blob, token, .. } = peer
        .until(|e| matches!(e, Event::UploadReady { handle: h, .. } if *h == handle))
        .await
    else {
        unreachable!()
    };
    let name: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    let put = reqwest::Client::new()
        .put(format!("http://{}/v1/media/{name}", server.addr))
        .bearer_auth(&token)
        .body(sealed)
        .send()
        .await
        .unwrap();
    assert_eq!(put.status().as_u16(), 204);
    pb::Attachment {
        blob,
        read_secret: secret.to_vec(),
        key: key.to_vec(),
        name: "notes.bin".into(),
        r#type: "application/octet-stream".into(),
        size: 8,
        ..Default::default()
    }
}

#[tokio::test]
async fn a_message_stored_sealed_is_found_when_it_is_sent_again_signed_in() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    bob_peer.engine.set_sealed_sending(true);
    // Leaves tokens for the next.
    bob_peer.send(general, "first").await;
    let content = pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: "second".into(),
            ..Default::default()
        })),
    };
    let id = [5; 16];
    let (mut bob_peer, reference) =
        send_and_forget(&server, bob_peer, general, content.clone(), None, id).await;
    assert_eq!(sealed_texts(&server).await, 2);
    let now = bob_peer.clock();
    bob_peer.engine.send_again(general, content, None, id, now);
    alongside(&mut owner_peer, shown_once(&mut bob_peer, reference)).await;
    assert_eq!(stored_as(&server, id).await, 1);
}

#[tokio::test]
async fn a_refused_message_goes_out_when_sent_again_and_one_stored_is_never_refused() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let slow = |seconds| {
        Change::EditChannel(pb::EditChannel {
            channel: general,
            slowmode_seconds: Some(seconds),
            ..Default::default()
        })
    };
    let mut admin = Client::login(&server, &owner).await.0;
    for (seconds, body) in [(60, "first"), (60, "second"), (0, "second")] {
        let entry = admin.entry(&owner.identity, slow(seconds)).await;
        admin.submit(entry).await.unwrap();
        let head = admin.head().await.sequence;
        alongside(&mut owner_peer, bob_peer.at_head(head)).await;
        if seconds > 0 {
            bob_peer.engine.send_text(general, body, now_ms());
            if body == "first" {
                bob_peer.text(general, body).await;
            }
            continue;
        }
        // Refused, so stored nowhere: the same one goes once it may.
        let Event::Failed {
            unsent: Some(unsent),
            ..
        } = bob_peer.until(|e| matches!(e, Event::Failed { .. })).await
        else {
            panic!("the words weren't given back");
        };
        let id = unsent.send_id;
        assert_eq!(stored_as(&server, id).await, 0);
        let content = pb::Content {
            kind: Some(pb::content::Kind::Text(unsent.text)),
        };
        let now = bob_peer.clock();
        let again = bob_peer.engine.send_again(general, content, None, id, now);
        assert_eq!(again, unsent.reference);
        shown_once(&mut bob_peer, again).await;
        assert_eq!(stored_as(&server, id).await, 1);

        // Timed out since: the stored one is still answered, another isn't.
        let timeout = Change::Timeout(pb::Timeout {
            member: bob_peer.engine.identity().as_bytes().to_vec(),
            until: now_ms() / 1000 + 600,
            ..Default::default()
        });
        let entry = admin.entry(&owner.identity, timeout).await;
        admin.submit(entry).await.unwrap();
        let mut frames = Vec::new();
        for send_id in [id, [1; 16]] {
            frames.push(Request::SendMessage(pb::SendMessage {
                channel: general,
                epoch: 1,
                envelope: vec![1],
                send_id: send_id.to_vec(),
                ..Default::default()
            }));
        }
        let mut answers = Vec::new();
        for (n, request) in frames.into_iter().enumerate() {
            let request_id = 900_000 + n as u64;
            let frame = pb::ClientFrame {
                request_id,
                space: 0,
                request: Some(request),
            };
            let frame = WsMessage::Binary(frame.encode_to_vec().into());
            bob_peer.socket.send(frame).await.unwrap();
            answers.push(answer_to(&mut bob_peer, request_id).await);
        }
        assert!(matches!(&answers[0], Reply::MessageAccepted(_)));
        assert!(
            matches!(&answers[1], Reply::Error(e) if e.code == i32::from(ErrorCode::NotPermitted))
        );
    }
}

/// The server's answer to `request_id`, read past the engine.
async fn answer_to(peer: &mut Peer, request_id: u64) -> Reply {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let message = tokio::time::timeout_at(deadline, peer.socket.next())
            .await
            .expect("an answer within 20 s")
            .unwrap()
            .unwrap();
        let WsMessage::Binary(bytes) = message else {
            continue;
        };
        if let Some(Frame::Response(r)) = pb::ServerFrame::decode(bytes).unwrap().frame
            && r.request_id == request_id
        {
            return r.result.unwrap();
        }
    }
}

/// A member whose changes the server slows down: the app offers the next
/// one again until it is taken, saying nothing, and their messages go
/// meanwhile.
#[tokio::test]
async fn a_change_past_what_one_person_may_write_waits_and_holds_up_no_message() {
    let (server, owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    let code = b"bob";
    let mut admin = Client::login(&server, &owner).await.0;
    let invited = admin.entry(&owner.identity, invite(code)).await;
    admin.submit(invited).await.unwrap();
    let nickname = |n: usize| {
        Change::SetNickname(pb::SetNickname {
            member: bob.id().to_vec(),
            nickname: format!("n{n}"),
            ..Default::default()
        })
    };
    let log = &server.app.community;
    // Bob as his raw app writes: whether there is room for `change` at `then`.
    let writes = async |change, then| {
        let head = log.head().await.unwrap();
        let previous = Some(head.hash.try_into().unwrap());
        let entry = sign_entry(&bob.identity, head.sequence + 1, previous, now(), change);
        let (id, device) = (bob.id(), bob.device.public());
        let submitted = log.submit(&id, &device, &entry, "", None, None, None, then);
        match submitted.await {
            Ok(_) => true,
            Err(moose_server::community::Failure::Refused(e))
                if e.code == ErrorCode::RateLimited =>
            {
                false
            }
            Err(e) => panic!("{e:?}"),
        }
    };
    // Spent so long ago, by the server's clock, that room for one entry
    // more (216 s after the first) comes in half a minute.
    let then = now() - 186;
    assert!(writes(join(&bob, code), then).await);
    let mut bob_peer = Peer::of(&server, &bob, Intent::SignIn).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    owner_peer.send(general, "welcome").await;
    alongside(&mut owner_peer, bob_peer.text(general, "welcome")).await;
    let mut n = 0;
    while writes(nickname(n), then).await {
        n += 1;
        assert!(n < 300, "300 entries at once were taken");
    }
    let head = log.head().await.unwrap().sequence;
    bob_peer.at_head(head).await;
    assert!(bob_peer.engine.change(nickname(999), now_ms()));
    bob_peer.send(general, "still here").await;
    alongside(&mut bob_peer, owner_peer.text(general, "still here")).await;
    assert_eq!(
        log.head().await.unwrap().sequence,
        head,
        "precondition: the change had to wait"
    );
    bob_peer.at_head(head + 1).await;
    let failed = |e: &Event| matches!(e, Event::Failed { .. });
    assert!(!bob_peer.events.iter().any(failed));
}

// -- A server restored from an older backup -----------------------------------------

/// The server's tables as they are now, kept in a schema of their own.
async fn back_up(server: &TestServer) {
    let mut db = server.pool.acquire().await.unwrap();
    for sql in [
        "CREATE SCHEMA bak",
        "DO $$ DECLARE t text; BEGIN
           FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'public' LOOP
             EXECUTE format('CREATE TABLE bak.%I AS TABLE public.%I', t, t);
           END LOOP; END $$",
    ] {
        sqlx::query(sql).execute(&mut *db).await.unwrap();
    }
}

/// Puts those back as `moose restore` does, which tells the server that it
/// `went_back`, so that it moves the steps of groups on. A server older than
/// that doesn't, nor does one whose owner hasn't said so yet. Then the
/// server starts again.
async fn put_back(server: TestServer, went_back: bool) -> TestServer {
    let mut db = server.pool.acquire().await.unwrap();
    for sql in [
        "SET session_replication_role = replica",
        "DO $$ DECLARE t text; BEGIN
           FOR t IN SELECT tablename FROM pg_tables WHERE schemaname = 'bak' LOOP
             EXECUTE format('DELETE FROM public.%I', t);
             EXECUTE format('INSERT INTO public.%I SELECT * FROM bak.%I', t, t);
           END LOOP; END $$",
        "SET session_replication_role = DEFAULT",
        match went_back {
            true => "SET moose.went_back = 'yes'",
            false => "SET moose.went_back = ''",
        },
        include_str!("../../../deploy/after-restore.sql"),
        "RESET moose.went_back",
    ] {
        sqlx::raw_sql(sql).execute(&mut *db).await.unwrap();
    }
    drop(db);
    server.restart_with(|_| {}).await
}

/// Runs `peers` side by side for `secs`, connecting again when closed.
async fn together(peers: &mut [&mut Peer], secs: u64) {
    let wait = Duration::from_secs(secs);
    let all = peers.iter_mut().map(|p| p.run_through_closes(wait));
    futures_util::future::join_all(all).await;
}

/// Connects `peer`'s engine again, its events so far forgotten.
async fn back(server: &TestServer, mut peer: Peer) -> Peer {
    peer.engine.disconnected();
    Peer::connect_engine(server, peer.engine, Double::default()).await
}

fn told_of_restore(peer: &Peer) -> Vec<Restored> {
    let told = peer.events.iter().filter_map(|e| match e {
        Event::Restored(state) => Some(*state),
        _ => None,
    });
    told.collect()
}

async fn group_step(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT epoch FROM groups WHERE space = 0")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// Cleo joins and people talk after the backup, which a server that moves
/// the steps of its groups on puts back, and one that doesn't.
#[tokio::test]
async fn members_talk_again_once_the_server_went_back_to_before_one_joined() {
    for (shared, went_back) in [(true, true), (false, true), (true, false), (false, false)] {
        println!("shared: {shared}, steps moved on: {went_back}");
        let (server, _owner, mut a, mut b, general) = match shared {
            true => with_bob().await,
            false => with_bob_per_channel().await,
        };
        back_up(&server).await;
        let mut c = Peer::of(&server, &Person::new(), joining()).await;
        together(&mut [&mut a, &mut b, &mut c], 2).await;
        a.send(general, "lost").await;
        together(&mut [&mut a, &mut b, &mut c], 1).await;
        assert!(c.heard("lost"));
        a.engine.disconnected();
        a.engine.send_text(general, "queued", a.clock());
        // Saved as the app saves it: a join is over once it landed.
        let state = c.engine.snapshot();
        let mut c = Peer {
            engine: Box::new(Engine::restore(&state, DOMAIN).unwrap()),
            ..c
        };
        c.socket.close(None).await.unwrap();

        let server = put_back(server, went_back).await;
        let before = group_step(&server).await;
        let mut c = back(&server, c).await;
        assert!(!c.engine.is_removed());
        let (mut a, mut b) = (back(&server, a).await, back(&server, b).await);
        together(&mut [&mut a, &mut b, &mut c], 12).await;
        a.engine.send_text(general, "from a", a.clock());
        b.engine.send_text(general, "from b", b.clock());
        c.engine.send_text(general, "from c", c.clock());
        together(&mut [&mut a, &mut b, &mut c], 10).await;

        for (name, peer) in [("a", &a), ("b", &b), ("c", &c)] {
            for text in ["from a", "from b", "from c"] {
                assert!(peer.heard(text), "{name}, {text}: {:?}", peer.events);
            }
            assert!(!peer.engine.is_removed());
            assert_eq!(told_of_restore(peer).last(), Some(&Restored::Over));
        }
        assert_eq!(told_of_restore(&a)[0], Restored::SettingUp);
        assert_eq!(told_of_restore(&c)[0], Restored::JoinLost);
        let queued = |e: &&Event| matches!(e, Event::Message(m) if m.text == "queued");
        assert_eq!(b.events.iter().filter(queued).count(), 1);
        let made = group_step(&server).await - before;
        assert!((1..=3).contains(&made), "{made} new steps");
    }
}

/// A restore puts every device out at once. One holds the claim to start
/// the group again, and is never heard of. In a group small enough that the
/// server bounds each member's changes, nobody waits for it.
#[tokio::test]
async fn a_large_group_another_device_starts_again_is_left_to_it_for_a_minute() {
    for large in [false, true] {
        println!("large: {large}");
        another_starts_it_again(large).await;
    }
}

async fn another_starts_it_again(large: bool) {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    if large {
        many_absent(&server).await;
    }
    let mut other = Meddler::join(&server, &mut owner_peer, general).await;
    owner_peer.engine.disconnected();
    sqlx::query("UPDATE groups SET epoch = epoch + (1 << 20)")
        .execute(&server.pool)
        .await
        .unwrap();
    let claim = pb::ClaimCommit {
        group: general,
        head_sequence: other.raw.head().await.sequence,
        restart_at: group_epoch(&mut other.raw, general).await,
    };
    let Ok(Reply::CommitLease(lease)) = other.raw.request(Request::ClaimCommit(claim)).await else {
        panic!("no lease");
    };
    assert!(!lease.other);

    let mut owner_peer = back(&server, owner_peer).await;
    let left_alone: &[u64] = if large { &[0, 10_000, 50_000] } else { &[0] };
    for &ahead in left_alone {
        owner_peer.clock_ahead_ms = ahead;
        owner_peer.run_for(Duration::from_secs(1)).await;
        assert_eq!(owner_peer.double.commits, 0, "{ahead} ms on");
    }
    if large {
        // The app's clock went on above, and the server's didn't.
        sqlx::query("UPDATE commit_leases SET expires_at = expires_at - 60")
            .execute(&server.pool)
            .await
            .unwrap();
    }
    owner_peer.clock_ahead_ms = if large { 80_000 } else { 10_000 };
    owner_peer.ready(general).await;
    assert_eq!(owner_peer.double.commits, 1);
}

/// Another holds the claim to the change that takes somebody out, and never
/// makes it.
#[tokio::test]
async fn a_removed_member_is_taken_out_within_seconds_whoever_claims_the_change() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let mut other = Meddler::join(&server, &mut owner_peer, general).await;
    pass(&mut owner_peer, &mut bob_peer, 2).await;
    let before = group_epoch(&mut other.raw, general).await;
    let bob = bob_peer.engine.identity();
    bob_peer.engine.disconnected();
    let kick = pb::Kick {
        member: bob.to_vec(),
        ..Default::default()
    };
    let (mut admin, _) = Client::login(&server, &owner).await;
    let entry = admin.entry(&owner.identity, Change::Kick(kick)).await;
    admin.submit(entry).await.unwrap();
    let claim = pb::ClaimCommit {
        group: general,
        head_sequence: other.raw.head().await.sequence,
        restart_at: 0,
    };
    let Ok(Reply::CommitLease(_)) = other.raw.request(Request::ClaimCommit(claim)).await else {
        panic!("no lease");
    };
    let mut ms = 0;
    while group_epoch(&mut other.raw, general).await == before {
        assert!(ms < 30_000, "still reading");
        ms += 1_000;
        owner_peer.clock_ahead_ms += 800;
        owner_peer.run_for(Duration::from_millis(200)).await;
    }
}

/// The server takes the lost change from Bob's app, not from the owner's.
#[tokio::test]
async fn a_change_one_member_cannot_give_back_is_left_to_the_others() {
    let (server, _owner, mut a, mut b, general) = with_bob().await;
    back_up(&server).await;
    let mut c = Peer::of(&server, &Person::new(), joining()).await;
    together(&mut [&mut a, &mut b, &mut c], 2).await;
    drop(c);
    let server = put_back(server, true).await;
    a.engine.disconnected();
    let refused = Double {
        refuse_relays: true,
        relay_code: Some(ErrorCode::EntryRefused),
        ..Double::default()
    };
    let mut a = Peer::connect_engine(&server, a.engine, refused).await;
    together(&mut [&mut a], 8).await;
    assert_eq!(told_of_restore(&a), [Restored::SettingUp]);
    assert_eq!(a.double.commits, 0);

    // Bob manages nothing, and vouches for somebody the backup doesn't know:
    // that waits a minute from the first app on (src/collecting.rs).
    sqlx::query(
        "UPDATE server_settings SET value = convert_to(jsonb_set(j, '{first}',
             to_jsonb((j->>'first')::bigint - 60))::text, 'UTF8')
         FROM (SELECT convert_from(value, 'UTF8')::jsonb AS j
               FROM server_settings WHERE name = 'collecting/0') AS heard
         WHERE name = 'collecting/0' AND j->>'first' IS NOT NULL",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let mut b = back(&server, b).await;
    together(&mut [&mut a, &mut b], 5).await;
    a.clock_ahead_ms += 60_000;
    together(&mut [&mut a, &mut b], 12).await;
    a.send(general, "from a").await;
    together(&mut [&mut a, &mut b], 2).await;
    assert!(b.heard("from a"), "{:?}", b.events);
    assert_eq!(a.double.relays, 1, "asked for again in vain");
    assert_eq!(told_of_restore(&a).last(), Some(&Restored::Over));
}

/// A server that doesn't know it went back goes on from the backup's steps.
/// A reader away meanwhile, whom nobody adds anew, comes back by the welcome
/// that let her in before, though she had come to be out later than that.
#[tokio::test]
async fn a_reader_out_of_a_group_is_back_by_an_older_welcome_once_the_server_went_back() {
    for moved_on in [false, true] {
        println!("the group moved past where she was out: {moved_on}");
        let (server, mut owner_peer, mut carol_peer, mut meddler, _, general) =
            with_a_reader_added_by_a_last_resort().await;
        back_up(&server).await;
        owner_peer.engine.disconnected();
        let owner_state = owner_peer.engine.snapshot();
        drop(owner_peer);
        meddler.spoil(general).await;
        carol_peer.double.knows_no_anew = true;
        until_she_asks(&mut carol_peer).await;
        assert_eq!(
            (refusals(&carol_peer), carol_peer.double.anew_asked),
            (1, 1)
        );
        let left = group_step(&server).await - 1;
        // As the app saves it.
        let state = carol_peer.engine.snapshot();
        drop(carol_peer);

        let server = put_back(server, false).await;
        let engine = Engine::restore(&owner_state, DOMAIN).unwrap();
        let mut owner_peer = Peer::connect_engine(&server, engine, Double::default()).await;
        together(&mut [&mut owner_peer], 2).await;
        if moved_on {
            let mut erin_peer = Peer::of(&server, &Person::new(), joining()).await;
            alongside(&mut owner_peer, erin_peer.ready(general)).await;
        }
        assert_eq!(group_step(&server).await > left, moved_on);

        let engine = Engine::restore(&state, DOMAIN).unwrap();
        let alone = Double {
            knows_no_anew: true,
            ..Double::default()
        };
        let mut carol_peer = Peer::connect_engine(&server, engine, alone).await;
        together(&mut [&mut owner_peer, &mut carol_peer], 2).await;
        owner_peer.send(general, "still there").await;
        alongside(&mut owner_peer, carol_peer.text(general, "still there")).await;
        assert_eq!(refusals(&carol_peer), 0);
    }
}

/// As above, but she holds the group that the server lost, at a step that the
/// group in its place has passed.
#[tokio::test]
async fn a_reader_whose_group_another_took_the_steps_of_after_a_restore_joins_that_one() {
    let (server, _owner, mut owner_peer, mut carol_peer, mut dave_peer, general) =
        with_a_reader().await;
    back_up(&server).await;
    for _ in 0..2 {
        let mut guest = Peer::of(&server, &Person::new(), joining()).await;
        let ready = alongside(&mut dave_peer, guest.ready(general));
        let ready = alongside(&mut carol_peer, ready);
        alongside(&mut owner_peer, ready).await;
    }
    together(&mut [&mut owner_peer, &mut carol_peer], 1).await;
    let held = group_step(&server).await;
    carol_peer.engine.disconnected();
    let state = carol_peer.engine.snapshot();
    drop(carol_peer);

    let server = put_back(server, false).await;
    let mut owner_peer = back(&server, owner_peer).await;
    let mut dave_peer = back(&server, dave_peer).await;
    together(&mut [&mut owner_peer, &mut dave_peer], 10).await;
    for _ in 0..5 {
        if group_step(&server).await > held {
            break;
        }
        let mut guest = Peer::of(&server, &Person::new(), joining()).await;
        let ready = alongside(&mut dave_peer, guest.ready(general));
        alongside(&mut owner_peer, ready).await;
    }
    assert!(group_step(&server).await > held);

    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let alone = Double {
        knows_no_anew: true,
        ..Double::default()
    };
    let mut carol_peer = Peer::connect_engine(&server, engine, alone).await;
    until_she_asks(&mut carol_peer).await;
    owner_peer.send(general, "over here").await;
    alongside(&mut owner_peer, carol_peer.text(general, "over here")).await;
    assert_eq!(refusals(&carol_peer), 0);
    assert_eq!(told_of_restore(&carol_peer).last(), Some(&Restored::Over));
}

/// Only texts are lost: nobody has anything to give back.
#[tokio::test]
async fn members_talk_again_once_the_server_lost_texts_alone() {
    let (server, _owner, mut a, mut b, general) = with_bob().await;
    back_up(&server).await;
    a.send(general, "lost").await;
    together(&mut [&mut a, &mut b], 1).await;
    let server = put_back(server, true).await;
    let before = group_step(&server).await;
    let mut a = back(&server, a).await;
    together(&mut [&mut a], 8).await;
    a.send(general, "alone").await;
    let mut b = back(&server, b).await;
    together(&mut [&mut a, &mut b], 2).await;
    a.send(general, "both").await;
    together(&mut [&mut a, &mut b], 1).await;
    assert!(b.heard("both"), "{:?}", b.events);
    assert_eq!(group_step(&server).await - before, 1, "started once in all");
}

/// The owner kicked Cleo after the backup; nobody's app is back in the day
/// that the restored server waits for them, and someone new joins it.
#[tokio::test]
async fn an_app_whose_log_differs_from_a_restored_servers_starts_no_group() {
    let (server, owner, mut a, mut b, general) = with_bob().await;
    let cleo = Person::new();
    let mut c = Peer::of(&server, &cleo, joining()).await;
    together(&mut [&mut a, &mut b, &mut c], 2).await;
    back_up(&server).await;
    let mut raw = Client::login(&server, &owner).await.0;
    let member = cleo.id().to_vec();
    let kick = raw
        .entry(
            &owner.identity,
            Change::Kick(pb::Kick {
                member,
                ..Default::default()
            }),
        )
        .await;
    raw.submit(kick).await.unwrap();
    together(&mut [&mut a], 2).await;
    let server = put_back(server, true).await;
    sqlx::query(
        "UPDATE server_settings SET value = convert_to(jsonb_set(
             convert_from(value, 'UTF8')::jsonb, '{at}', to_jsonb($1::bigint))::text, 'UTF8')
         WHERE name = 'restored'",
    )
    .bind(now_ms() as i64 / 1000 - 2 * 24 * 60 * 60)
    .execute(&server.pool)
    .await
    .unwrap();
    let server = server.restart_with(|_| {}).await;
    let mut n = Peer::of(&server, &Person::new(), joining()).await;
    together(&mut [&mut n], 1).await;

    let mut a = back(&server, a).await;
    a.engine.send_text(general, "for nobody", a.clock());
    for _ in 0..20 {
        together(&mut [&mut a, &mut n], 1).await;
        a.clock_ahead_ms += 180_000;
    }
    assert_eq!(told_of_restore(&a), [Restored::Differs]);
    assert_eq!(a.double.commits, 0);
    assert!(!n.heard("for nobody"));
    let community = a.engine.community().unwrap();
    assert!(!community.is_member(&cleo.id()), "the kick stands here");
}

/// Has the wait after a restore be over: it was `days` ago, or, with none, an
/// app that knew no more than the backup came eleven minutes ago.
async fn waited_out(server: TestServer, days: i64) -> TestServer {
    let now = now_ms() as i64 / 1000;
    let at = now - (days * 24 * 60 * 60).max(700);
    sqlx::query(
        "UPDATE server_settings SET value = convert_to(jsonb_set(
             convert_from(value, 'UTF8')::jsonb, '{at}', to_jsonb($1::bigint))::text, 'UTF8')
         WHERE name = 'restored'",
    )
    .bind(at)
    .execute(&server.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE governance_log SET appended_at = to_timestamp($1::bigint - 60)")
        .bind(at)
        .execute(&server.pool)
        .await
        .unwrap();
    if days == 0 {
        let heard = serde_json::json!({
            "restored": at, "first": now - 660, "most": 0, "behind": [], "over": false,
        });
        sqlx::query("INSERT INTO server_settings (name, value) VALUES ('collecting/0', $1)")
            .bind(heard.to_string().into_bytes())
            .execute(&server.pool)
            .await
            .unwrap();
    }
    server.restart_with(|_| {}).await
}

/// As the app does once an engine says that it follows another log.
async fn follows(server: &TestServer, mut peer: Peer) -> Peer {
    let state = peer.engine.snapshot();
    peer.engine = Box::new(Engine::restore(&state, DOMAIN).unwrap());
    back(server, peer).await
}

/// The person goes on with what they are shown.
fn says_yes(peer: &mut Peer) -> bool {
    let shown = peer.engine.went_on().unwrap_or_default();
    peer.engine.go_on(&shown.id)
}

fn has_followed(peer: &Peer) -> bool {
    let to = |e: &Event| matches!(e, Event::Superseded { domain, space: 0 } if domain == DOMAIN);
    peer.events.iter().any(to)
}

/// The owner removed Cleo after the backup, and the server went on without
/// that before the owner's app came back: it says what is missing, gives
/// Cleo nothing, and does it again once the owner goes on. So each time the
/// server goes back.
async fn removes_again(days: i64) {
    let (mut server, _owner, mut a, mut b, general) = with_bob().await;
    let cleo = Person::new();
    let mut c = Peer::of(&server, &cleo, joining()).await;
    together(&mut [&mut a, &mut b, &mut c], 2).await;
    back_up(&server).await;
    let kick = Change::Kick(pb::Kick {
        member: cleo.id().to_vec(),
        ..Default::default()
    });
    assert!(a.engine.change(kick, a.clock()));
    together(&mut [&mut a, &mut b], 2).await;
    assert!(!b.engine.community().unwrap().is_member(&cleo.id()));
    let state = c.engine.snapshot();
    for round in 0..2 {
        println!("round: {round}");
        server = waited_out(put_back(server, true).await, days).await;
        let new = Person::new();
        let mut n = Peer::of(&server, &new, joining()).await;
        c.engine = Box::new(Engine::restore(&state, DOMAIN).unwrap());
        c = back(&server, c).await;
        together(&mut [&mut n, &mut c], 1).await;

        a = back(&server, a).await;
        a.double.commits = 0;
        let secret = format!("not for cleo {round}");
        a.engine.send_text(general, &secret, a.clock());
        // A while longer than it takes to ask: nothing goes out meanwhile.
        let mut asked = 0;
        for _ in 0..20 {
            together(&mut [&mut a, &mut n, &mut c], 1).await;
            a.clock_ahead_ms += 20_000;
            asked += usize::from(told_of_restore(&a) == [Restored::Differs]);
            if asked == 3 {
                break;
            }
        }
        assert_eq!(told_of_restore(&a), [Restored::Differs]);
        let lacks = a.engine.went_on().unwrap();
        let texts: Vec<_> = lacks.missing.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["You removed Someone"]);
        assert!(lacks.readable && lacks.missing[0].is_in);
        assert_eq!(lacks.missing[0].again, Again::Here);
        assert_eq!(a.double.commits, 0);
        assert!(!c.heard(&secret) && !n.heard(&secret));
        // Asked again by an app started again meanwhile, with the text kept.
        let mut again = follows(&server, a).await;
        together(&mut [&mut again, &mut n], 2).await;
        assert_eq!(again.engine.went_on().unwrap().missing, lacks.missing);

        assert!(says_yes(&mut again));
        let mut waited = 0;
        while !has_followed(&again) && waited < 10 {
            together(&mut [&mut again, &mut n], 1).await;
            waited += 1;
        }
        assert!(has_followed(&again), "{:?}", again.events);
        a = follows(&server, again).await;
        a.clock_ahead_ms = 0;
        let log = &server.app.community;
        for _ in 0..30 {
            together(&mut [&mut a, &mut n, &mut c], 1).await;
            if !log.is_member(&cleo.id()).await && n.heard(&secret) {
                break;
            }
        }
        assert_eq!(a.engine.went_on(), None);
        assert!(!log.is_member(&cleo.id()).await, "removed again");
        assert!(log.is_member(&new.id()).await);
        assert!(n.heard(&secret), "{:?}", n.events);
        assert!(!c.heard(&secret));

        // Bob's app knows of the removal too, and comes once that is
        // settled: he isn't asked.
        b = back(&server, b).await;
        let same = |p: &Peer| p.engine.community().unwrap().head_hash;
        for _ in 0..20 {
            together(&mut [&mut a, &mut b, &mut n], 1).await;
            // Whoever joined before the server went back again is still
            // to be let in: that alone he is told of.
            if let Some(lacks) = b.engine.went_on() {
                assert_eq!((round, lacks.missing.len(), lacks.others), (1, 0, 1));
                assert!(says_yes(&mut b));
            }
            if has_followed(&b) {
                b = follows(&server, b).await;
            }
            if b.engine.went_on().is_none() && same(&a) == same(&b) {
                break;
            }
        }
        assert_eq!(b.engine.went_on(), None);
        assert_eq!(same(&a), same(&b));
    }
}

#[tokio::test]
async fn a_removal_the_server_went_on_without_after_minutes_is_told_and_done_again() {
    removes_again(0).await;
}

#[tokio::test]
async fn a_removal_the_server_went_on_without_after_days_is_told_and_done_again() {
    removes_again(3).await;
}

/// The owner took rights in every way there is after the backup, and the
/// server went on without that: all of it is named, and done again.
#[tokio::test]
async fn rights_taken_that_the_server_went_on_without_are_told_and_taken_again() {
    use moose_core::permissions::Permissions;
    use pb::set_overwrite::{Subject, Target};
    let (server, _owner, mut a, b, general) = with_bob().await;
    let bob = b.engine.identity();
    async fn makes(server: &TestServer, a: &mut Peer, change: Change) -> u64 {
        assert!(a.engine.change(change, a.clock()), "{:?}", a.events);
        together(&mut [a], 1).await;
        server.app.community.head().await.unwrap().sequence
    }
    let role = |name: &str| {
        Change::CreateRole(pb::CreateRole {
            name: name.into(),
            permissions: Permissions::ATTACH_FILES.union(Permissions::EMBED_LINKS).0,
            ..Default::default()
        })
    };
    let edited = makes(&server, &mut a, role("edited")).await;
    let deleted = makes(&server, &mut a, role("deleted")).await;
    let of_bob = |roles: &[u64]| {
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: bob.to_vec(),
            roles: roles.to_vec(),
        })
    };
    makes(&server, &mut a, of_bob(&[edited])).await;
    back_up(&server).await;
    let edits = |may: Permissions| {
        Change::EditRole(pb::EditRole {
            role: edited,
            permissions: Some(may.0),
            ..Default::default()
        })
    };
    let denies = pb::SetOverwrite {
        target: Some(Target::Channel(general)),
        subject: Some(Subject::Member(bob.to_vec())),
        deny: Permissions::ATTACH_FILES.0,
        ..Default::default()
    };
    for change in [
        edits(Permissions::EMBED_LINKS),
        edits(Permissions::NONE),
        Change::DeleteRole(pb::DeleteRole { role: deleted }),
        of_bob(&[]),
        Change::SetOverwrite(denies),
    ] {
        makes(&server, &mut a, change).await;
    }

    let server = waited_out(put_back(server, true).await, 3).await;
    let mut n = Peer::of(&server, &Person::new(), joining()).await;
    together(&mut [&mut n], 1).await;
    let mut a = back(&server, a).await;
    together(&mut [&mut a, &mut n], 3).await;
    let lacks = a.engine.went_on().unwrap();
    assert_eq!(lacks.missing.len(), 4, "{lacks:?}");
    assert!(lacks.missing.iter().all(|m| m.again == Again::Here));
    assert!(says_yes(&mut a));
    for _ in 0..20 {
        together(&mut [&mut a, &mut n], 1).await;
        if has_followed(&a) {
            break;
        }
    }
    a = follows(&server, a).await;
    let mut told = Vec::new();
    for _ in 0..10 {
        together(&mut [&mut a, &mut n], 1).await;
        told.extend(a.events.iter().filter_map(|e| match e {
            Event::ChangeLost { message } | Event::Failed { message, .. } => Some(message.clone()),
            _ => None,
        }));
    }
    let c = n.engine.community().unwrap();
    assert_eq!(c.roles[&edited].permissions, Permissions::NONE, "{told:?}");
    assert!(!c.roles.contains_key(&deleted), "{told:?}");
    assert!(c.members[&bob].roles.is_empty(), "{told:?}");
    let whose = moose_core::community::Subject::Member(bob);
    let denied = c.channels[&general].overwrites[&whose].deny;
    assert_eq!(denied, Permissions::ATTACH_FILES, "{told:?}");
    assert!(told.is_empty(), "{told:?}");
}

/// Two apps know different changes that the server went on without: each is
/// told only of what it knows and what is still missing.
#[tokio::test]
async fn two_apps_with_different_changes_are_each_asked_about_their_own() {
    let (server, owner, mut a, mut b, _) = with_bob().await;
    let (cleo, dave) = (Person::new(), Person::new());
    let mut c = Peer::of(&server, &cleo, joining()).await;
    let mut d = Peer::of(&server, &dave, joining()).await;
    together(&mut [&mut a, &mut b, &mut c, &mut d], 3).await;
    back_up(&server).await;
    let removes = |who: &Person| {
        Change::Kick(pb::Kick {
            member: who.id().to_vec(),
            ..Default::default()
        })
    };
    let mut admin = Client::login(&server, &owner).await.0;
    submitted(&mut admin, &owner, create_channel("second")).await;
    submitted(&mut admin, &owner, removes(&cleo)).await;
    together(&mut [&mut a, &mut b], 2).await;
    b.engine.disconnected();
    submitted(&mut admin, &owner, removes(&dave)).await;
    together(&mut [&mut a], 2).await;
    a.engine.disconnected();

    let server = waited_out(put_back(server, true).await, 3).await;
    let mut n = Peer::of(&server, &Person::new(), joining()).await;
    together(&mut [&mut n], 1).await;
    let (mut a, mut b) = (back(&server, a).await, back(&server, b).await);
    together(&mut [&mut a, &mut b, &mut n], 3).await;
    let (of_a, of_b) = (a.engine.went_on().unwrap(), b.engine.went_on().unwrap());
    // Two of one kind by one person are one line.
    assert_eq!((of_a.missing.len(), of_a.others), (1, 1), "{of_a:?}");
    assert_eq!(of_a.missing[0].count, 2, "{of_a:?}");
    assert_eq!((of_b.missing.len(), of_b.others), (1, 1), "{of_b:?}");
    assert!(of_a.missing.iter().all(|m| m.again == Again::Here));
    // The owner may.
    assert_eq!(of_b.missing[0].again, Again::Ask(vec!["Someone".into()]));
    // The owner settles it for both, with Bob's app open.
    assert!(says_yes(&mut a));
    let mut asked = true;
    for _ in 0..15 {
        together(&mut [&mut a, &mut b, &mut n], 1).await;
        if has_followed(&a) {
            a = follows(&server, a).await;
        }
        if has_followed(&b) {
            asked = false;
            b = follows(&server, b).await;
        }
    }
    // Both removals stand again; the channel isn't made again by itself.
    assert!(asked);
    let lost = |e: &Event| matches!(e, Event::ChangeLost { .. });
    assert!(!b.events.iter().any(lost), "{:?}", b.events);
    let lacks = b.engine.went_on().unwrap();
    assert_eq!((lacks.missing.len(), lacks.others), (0, 1), "{lacks:?}");
    assert_eq!(lacks.also, ["Someone made the channel second"]);
    assert!(says_yes(&mut b));
    for _ in 0..5 {
        together(&mut [&mut a, &mut b, &mut n], 1).await;
    }
    assert!(has_followed(&b));
    let log = &server.app.community;
    assert!(!log.is_member(&cleo.id()).await && !log.is_member(&dave.id()).await);
}

/// Has `peer` go on with the server's state once it asks, and follow it.
async fn goes_on(server: &TestServer, mut peer: Peer, others: &mut [&mut Peer]) -> Peer {
    assert!(says_yes(&mut peer));
    for _ in 0..20 {
        let mut all: Vec<&mut Peer> = others.iter_mut().map(|p| &mut **p).collect();
        all.push(&mut peer);
        together(&mut all, 1).await;
        if has_followed(&peer) {
            return follows(server, peer).await;
        }
    }
    panic!("{:?} {:?}", peer.engine.went_on(), peer.events);
}

/// The owner removed or banned Cleo after the backup, and Cleo changed keys
/// at the server that lacks it: the owner's app says so, sends nothing that
/// Cleo could read, and removes them by the keys they have now.
#[tokio::test]
async fn who_was_removed_and_changed_keys_since_is_told_of_and_removed_again() {
    for bans in [false, true] {
        println!("bans: {bans}");
        let (server, _owner, mut a, mut b, general) = with_bob().await;
        let cleo = Person::new();
        let mut c = Peer::of(&server, &cleo, joining()).await;
        together(&mut [&mut a, &mut b, &mut c], 2).await;
        back_up(&server).await;
        drop(c);
        let member = cleo.id().to_vec();
        let out = match bans {
            true => Change::Ban(pb::Ban {
                member,
                ..Default::default()
            }),
            false => Change::Kick(pb::Kick {
                member,
                ..Default::default()
            }),
        };
        assert!(a.engine.change(out, a.clock()));
        together(&mut [&mut a], 2).await;

        let server = waited_out(put_back(server, true).await, 3).await;
        let (keys, statement) = changed_keys(&cleo);
        let new = keys.identity.public();
        let mut c = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
        together(&mut [&mut c], 2).await;
        assert!(server.app.community.is_member(&new).await);
        let mut a = back(&server, a).await;
        a.engine.send_text(general, "not for cleo", a.clock());
        for _ in 0..4 {
            together(&mut [&mut a, &mut c], 1).await;
        }
        let lacks = a.engine.went_on().expect("it is asked");
        let texts: Vec<_> = lacks.missing.iter().map(|m| m.text.as_str()).collect();
        let did = if bans { "banned" } else { "removed" };
        assert_eq!(texts, [format!("You {did} Someone")]);
        assert!(lacks.missing[0].is_in && !c.heard("not for cleo"));
        let mut a = goes_on(&server, a, &mut [&mut c]).await;
        for _ in 0..15 {
            together(&mut [&mut a, &mut c], 1).await;
        }
        assert!(
            !server.app.community.is_member(&new).await,
            "{:?} {:?} {:?}",
            a.engine.queued(),
            a.engine.went_on(),
            a.events,
        );
        assert!(!c.heard("not for cleo"));
        assert_eq!(a.engine.went_on(), None);
        assert!(a.engine.queued().is_empty(), "it goes to who is left");
    }
}

/// Cara changed keys after the backup, as somebody else had the recovery key.
/// At the server that lacks it they moved Cara's account to keys of theirs:
/// nobody's app follows that unasked, and the owner reads whom to remove.
#[tokio::test]
async fn keys_that_somebody_else_made_of_replaced_ones_are_not_followed_in_silence() {
    let (server, _owner, mut a, _b, general) = with_bob().await;
    let cara = Person::new();
    let mut c = Peer::of(&server, &cara, joining()).await;
    together(&mut [&mut a, &mut c], 2).await;
    back_up(&server).await;
    drop(c);
    let (keys, statement) = changed_keys(&cara);
    let theirs = keys.identity.public();
    let mut c = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
    together(&mut [&mut a, &mut c], 3).await;
    assert!(a.engine.community().unwrap().is_member(&theirs));

    let server = waited_out(put_back(server, true).await, 3).await;
    let (keys, statement) = changed_keys(&cara);
    let thiefs = keys.identity.public();
    let mut t = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
    together(&mut [&mut t], 2).await;
    assert!(server.app.community.is_member(&thiefs).await);
    let mut a = back(&server, a).await;
    a.engine.send_text(general, "for cara", a.clock());
    for _ in 0..4 {
        together(&mut [&mut a, &mut t], 1).await;
    }
    let lacks = a.engine.went_on().expect("it is asked");
    let [missing] = &lacks.missing[..] else {
        panic!("{lacks:?}");
    };
    assert_eq!(
        missing.text,
        "Someone changed their keys, and whoever has others is there in their place"
    );
    assert!(missing.is_in && missing.again == Again::You);
    assert!(!t.heard("for cara"));
    assert!(a.engine.community().unwrap().is_member(&theirs));
}

/// Cara replaced their recovery key after the backup. At the server that lacks
/// that, whoever has the old one moves the account to keys of theirs and then
/// signs the same change: Cara's own app says that others have their place,
/// and not that nobody saw them join, and the owner reads whom to remove.
#[tokio::test]
async fn whose_place_somebody_took_by_a_replaced_recovery_key_is_told_so() {
    let (server, owner, mut a, _b, _) = with_bob().await;
    let cara = Person::new();
    let mut c = Peer::of(&server, &cara, joining()).await;
    together(&mut [&mut a, &mut c], 2).await;
    back_up(&server).await;
    let own = moose_core::identity::RecoveryKey::generate();
    let replaced = |of: PublicKey| {
        let now = now_ms() / 1000;
        let change =
            moose_core::identity::sign_recovery_change(&cara.recovery, of, own.public(), now);
        Change::ChangeRecovery(pb::ChangeRecovery {
            statement: Some(change),
        })
    };
    let mut other = Client::login(&server, &owner).await.0;
    submitted(&mut other, &owner, replaced(cara.id())).await;
    together(&mut [&mut a, &mut c], 3).await;

    let server = waited_out(put_back(server, true).await, 3).await;
    let (keys, statement) = changed_keys(&cara);
    let thiefs = keys.identity.public();
    let mut t = Peer::connect(&server, keys, Intent::Rotate { statement }).await;
    together(&mut [&mut t], 2).await;
    let mut other = Client::login(&server, &owner).await.0;
    submitted(&mut other, &owner, replaced(thiefs)).await;
    // Opened anew, as an app that joined long ago is.
    let state = c.engine.snapshot();
    c.engine = Box::new(Engine::restore(&state, DOMAIN).unwrap());
    let mut c = back(&server, c).await;
    let mut a = back(&server, a).await;
    together(&mut [&mut a, &mut c, &mut t], 4).await;
    assert_eq!(c.engine.restored(), Restored::Replaced);
    let lacks = a.engine.went_on().expect("it is asked");
    let [missing] = &lacks.missing[..] else {
        panic!("{lacks:?}");
    };
    assert_eq!(
        missing.text,
        "Somebody made new keys for Someone by a recovery key that was replaced, and is there in their place"
    );
    assert!(missing.is_in && missing.undue && missing.again == Again::You);
}

/// Dave changed keys after the backup, and the server went on without that:
/// it knows them by the old ones, until their app hands in the change again.
#[tokio::test]
async fn whoever_changed_keys_gets_in_where_the_server_went_on() {
    let (server, _owner, mut a, _b, general) = with_bob().await;
    let dave = Person::new();
    let mut d = Peer::of(&server, &dave, joining()).await;
    together(&mut [&mut a, &mut d], 2).await;
    back_up(&server).await;
    drop(d);
    let (keys, statement) = changed_keys(&dave);
    let new = keys.identity.public();
    let engine = Engine::new(keys, DOMAIN, Intent::Rotate { statement }).unwrap();
    let mut d = Peer::connect_engine(&server, engine, Double::default()).await;
    together(&mut [&mut a, &mut d], 3).await;
    assert!(d.engine.is_member());
    let state = d.engine.snapshot();
    d.engine = Box::new(Engine::restore(&state, DOMAIN).unwrap());

    let server = waited_out(put_back(server, true).await, 3).await;
    let mut n = Peer::of(&server, &Person::new(), joining()).await;
    together(&mut [&mut n], 1).await;
    assert!(server.app.community.is_member(&dave.id()).await);
    let mut d = back(&server, d).await;
    let mut told = Vec::new();
    for _ in 0..40 {
        together(&mut [&mut d, &mut n], 1).await;
        d.clock_ahead_ms += 20_000;
        told.extend(told_of_restore(&d));
        if has_followed(&d) {
            d = follows(&server, d).await;
            d.clock_ahead_ms = 0;
            break;
        }
    }
    assert!(told.contains(&Restored::KeysLost), "{told:?}");
    assert!(!told.contains(&Restored::JoinLost), "{told:?}");
    let log = &server.app.community;
    assert!(log.is_member(&new).await && !log.is_member(&dave.id()).await);
    d.engine.send_text(general, "here again", d.clock());
    for _ in 0..15 {
        together(&mut [&mut d, &mut n], 1).await;
    }
    assert!(d.engine.is_member() && n.heard("here again"));
}

/// The owner changed their keys after the backup, and somebody joined: the
/// owner's new device alone holds that, and the server knows it by none of
/// its keys.
#[tokio::test]
async fn a_device_with_new_keys_gives_back_what_the_server_lost() {
    let (server, owner, mut a, general) = set_up().await;
    back_up(&server).await;
    let bob = Person::new();
    let mut b = Peer::of(&server, &bob, joining()).await;
    alongside(&mut a, b.ready(general)).await;
    let (keys, statement) = changed_keys(&owner);
    let new_key = keys.identity.public();
    let engine = Engine::new(keys, DOMAIN, Intent::Rotate { statement }).unwrap();
    let mut moved = Peer::connect_engine(&server, engine, Double::default()).await;
    together(&mut [&mut a, &mut b, &mut moved], 4).await;
    assert!(moved.engine.is_member());
    let known = moved.engine.community().unwrap().head_hash;
    drop((a, b));
    let state = moved.engine.snapshot();
    moved.engine = Box::new(Engine::restore(&state, DOMAIN).unwrap());

    let server = put_back(server, true).await;
    let mut moved = back(&server, moved).await;
    together(&mut [&mut moved], 12).await;
    let has = server.app.community.inspect(|c| c.head_sequence).await;
    assert!(
        moved.engine.is_member(),
        "{:?} {has:?} {:?}",
        told_of_restore(&moved),
        moved.events
    );
    let c = server.app.community.inspect(Clone::clone).await.unwrap();
    assert_eq!(c.head_hash, known);
    assert!(c.is_member(&new_key) && c.is_member(&bob.id()));
}

/// A channel made after the backup, and closed to Cleo, has a group of which
/// the backup holds nothing. Bob is away until it has begun again.
#[tokio::test]
async fn a_group_begun_since_the_backup_begins_again_past_its_lost_steps() {
    for shared in [true, false] {
        println!("shared: {shared}");
        let (server, owner, mut a, mut b, _) = match shared {
            true => with_bob().await,
            false => with_bob_per_channel().await,
        };
        let cleo = Person::new();
        let mut c = Peer::of(&server, &cleo, joining()).await;
        together(&mut [&mut a, &mut b, &mut c], 2).await;
        back_up(&server).await;
        let mut admin = Client::login(&server, &owner).await.0;
        submitted(&mut admin, &owner, create_channel("second")).await;
        let second = a.channel_after("second").await;
        let close = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(second)),
            subject: Some(pb::set_overwrite::Subject::Member(cleo.id().to_vec())),
            allow: 0,
            deny: moose_core::permissions::Permissions::VIEW_CHANNEL.0,
        });
        submitted(&mut admin, &owner, close).await;
        together(&mut [&mut a, &mut b, &mut c], 3).await;
        a.send(second, "lost").await;
        together(&mut [&mut a, &mut b], 1).await;
        assert!(b.heard("lost"));
        let step = async |server: &TestServer| -> Option<i64> {
            sqlx::query_scalar("SELECT epoch FROM groups WHERE space = 0 AND channel = $1")
                .bind(second as i64)
                .fetch_optional(&server.pool)
                .await
                .unwrap()
        };
        let lost = step(&server).await.expect("a group of its own");
        b.engine.disconnected();

        let server = put_back(server, true).await;
        assert_eq!(step(&server).await, None);
        let mut a = back(&server, a).await;
        together(&mut [&mut a], 10).await;
        assert!(step(&server).await.expect("begun again") > lost);
        let mut b = back(&server, b).await;
        together(&mut [&mut a, &mut b], 10).await;
        a.engine.send_text(second, "from a", a.clock());
        b.engine.send_text(second, "from b", b.clock());
        together(&mut [&mut a, &mut b], 5).await;
        for (name, peer) in [("a", &a), ("b", &b)] {
            for text in ["from a", "from b"] {
                assert!(peer.heard(text), "{name}, {text}: {:?}", peer.events);
            }
        }
    }
}

/// As [`history_read_from_a_replica_is_checked_and_nothing_is_sent_to_it`],
/// from a replica a step behind its hub's group.
#[tokio::test]
async fn texts_are_read_from_a_replica_that_lags_behind_the_group() {
    let (mut all, _alice, mut alice_a, bob, mut bob_a, space, chat) =
        conversation_across_homes().await;
    let now = alice_a.clock();
    alice_a.in_space(space).send_text(chat, "one", now);
    alongside(&mut alice_a, bob_a.text_in(space, chat, "one")).await;
    let mut engine = bob_a.take_space(space);
    drop(bob_a);
    let now = alice_a.clock();
    alice_a.in_space(space).send_text(chat, "two", now);
    let two = alice_a.text_in(space, chat, "two").await.id;

    let mut bob_b = Peer::at(&all[1], HOME_B, &bob, "bob@b.example").await;
    make_home_account(&all[1], &bob, "bob").await;
    let root = engine.root_hash().unwrap();
    let replica = bob_b.replica_ready(HOME_A, space, root).await;
    let held = "SELECT EXISTS (SELECT 1 FROM messages WHERE space = $1 AND id = $2)";
    for tries in 0.. {
        let held = sqlx::query_scalar(held)
            .bind(replica as i64)
            .bind(two as i64);
        if held.fetch_one(&all[1].pool).await.unwrap() {
            break;
        }
        assert!(tries < 200, "the replica didn't follow");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    for sql in [
        "DELETE FROM group_commits c USING groups g WHERE c.space = $1 AND g.space = $1
           AND c.channel = g.channel AND c.epoch = g.epoch - 1",
        "UPDATE groups SET epoch = epoch - 1 WHERE space = $1",
    ] {
        let done = sqlx::query(sql).bind(replica as i64).execute(&all[1].pool);
        assert_eq!(done.await.unwrap().rows_affected(), 1);
    }
    let _ = all[0].stop.take().unwrap().send(());
    all[0].task.abort();

    engine.read_at(HOME_B, replica).unwrap();
    engine.open_space(bob_b.clock());
    bob_b.spaces.push(engine);
    bob_b.text_in(replica, chat, "two").await;
}

/// `peer`'s app closed and opened again `times` times, with what it saves;
/// each time it runs until it reads `channel`, if `reads`.
async fn reopened(
    server: &TestServer,
    mut peer: Peer,
    (channel, reads): (u64, bool),
    times: usize,
    older_server: bool,
) -> Peer {
    for _ in 0..times {
        // Two sets made within a second count as one when old ones go.
        peer.run_for(Duration::from_millis(1100)).await;
        let engine = Engine::restore(&peer.engine.snapshot(), DOMAIN).unwrap();
        let double = Double {
            hide_packages: older_server,
            ..Default::default()
        };
        peer = Peer::connect_engine(server, engine, double).await;
        if reads {
            peer.ready(channel).await;
        }
    }
    peer.run_for(Duration::from_millis(500)).await;
    peer
}

/// How many key packages' secrets the app saves.
fn packages_saved(peer: &Peer) -> usize {
    pb::ClientState::decode(peer.engine.snapshot().as_slice())
        .unwrap()
        .store
        .iter()
        .filter(|e| e.key.starts_with(b"KeyPackage"))
        .count()
}

#[tokio::test]
async fn an_app_opened_many_times_saves_few_key_packages() {
    let (server, _owner, owner_peer, general) = set_up().await;
    // Each opening makes 11 where the server tells nothing of what it holds.
    let peer = reopened(&server, owner_peer, (general, true), 8, true).await;
    let saved = packages_saved(&peer);
    assert!(saved <= 44, "{saved} key packages saved after 8 openings");
    let peer = reopened(&server, peer, (general, true), 3, false).await;
    let after = packages_saved(&peer);
    assert!(after <= saved, "{after} key packages saved, {saved} before");
}

#[tokio::test]
async fn a_device_without_the_secrets_of_the_packages_held_publishes_others() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    // Bob joins while nobody is there to add him, and loses his app's state.
    owner_peer.run_for(Duration::from_millis(300)).await;
    owner_peer.socket.close(None).await.unwrap();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    bob_peer.run_for(Duration::from_millis(500)).await;
    drop(bob_peer);
    let mut bob_peer = Peer::of(&server, &bob, Intent::SignIn).await;
    bob_peer.run_for(Duration::from_millis(500)).await;

    let engine = Engine::restore(&owner_peer.engine.snapshot(), DOMAIN).unwrap();
    let mut owner_peer = Peer::connect_engine(&server, engine, Double::default()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    owner_peer.send(general, "welcome back").await;
    alongside(&mut owner_peer, bob_peer.text(general, "welcome back")).await;

    // A restored server holds a last-resort package and no others.
    let device = bob.device.public();
    sqlx::query("DELETE FROM key_packages WHERE device_key = $1 AND NOT last_resort")
        .bind(device.as_bytes().as_slice())
        .execute(&server.pool)
        .await
        .unwrap();
    let _bob_peer = reopened(&server, bob_peer, (general, true), 1, false).await;
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM key_packages WHERE device_key = $1 AND NOT last_resort",
    )
    .bind(device.as_bytes().as_slice())
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert_eq!(held, 10);
}

#[tokio::test]
async fn a_package_claimed_before_the_device_published_others_still_adds_it() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let bob = Person::new();
    owner_peer.double.hold_commits = true;
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut bob_peer, owner_peer.until_held()).await;
    // Bob's app opens four times, publishing each time, before the commit
    // that adds him by a package from before reaches the server.
    let opening = reopened(&server, bob_peer, (general, false), 4, true);
    let mut bob_peer = alongside(&mut owner_peer, opening).await;
    owner_peer.release_held().await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    owner_peer.send(general, "you are in").await;
    alongside(&mut owner_peer, bob_peer.text(general, "you are in")).await;
}

#[tokio::test]
async fn a_commit_received_is_saved_at_once_as_it_deleted_keys() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    // Only the owner may send, so every commit is the owner's.
    let (mut owner_client, _) = Client::login(&server, &owner).await;
    let read_only = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(general)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_core::community::EVERYONE,
        )),
        allow: 0,
        deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
    });
    let entry = owner_client.entry(&owner.identity, read_only).await;
    owner_client.submit(entry).await.unwrap();
    let settle = Duration::from_millis(500);
    alongside(&mut bob_peer, owner_peer.run_for(settle)).await;
    // How many epochs' keys Bob holds: one more with each commit.
    let epochs = |p: &Peer| -> usize {
        let state = pb::ClientState::decode(p.engine.snapshot().as_slice()).unwrap();
        let channels = state.saved_groups.iter().flat_map(|g| &g.channels);
        channels.map(|c| c.epoch_keys.len()).sum()
    };
    let before = epochs(&bob_peer);

    // The owner's second device is added by a commit of the owner's.
    let second = SigningKey::generate();
    let document = document_listing(&owner, &[&owner.device, &second], 2);
    let mut second_peer =
        Peer::connect(&server, keys_for(&owner, &second, document), Intent::SignIn).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let kept = alongside(&mut owner_peer, async {
        alongside(&mut second_peer, async {
            loop {
                assert!(tokio::time::Instant::now() < deadline, "no commit came");
                bob_peer.flush().await;
                bob_peer.step(deadline).await;
                if epochs(&bob_peer) > before {
                    return bob_peer.engine.take_keep();
                }
            }
        })
        .await
    })
    .await;
    assert!(kept >= Keep::Now, "{kept:?}");
}

/// How far a text got before the app closed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Closed {
    BeforeSending,
    BeforeTheAnswer,
    AfterTheAnswer,
}

#[tokio::test]
async fn a_text_goes_at_once_and_once_however_the_app_closes() {
    for closed in [
        Closed::BeforeSending,
        Closed::BeforeTheAnswer,
        Closed::AfterTheAnswer,
    ] {
        println!("{closed:?}");
        let (server, _owner, mut owner_peer, general) = set_up().await;
        owner_peer.send(general, "before").await;
        owner_peer.run_for(Duration::from_millis(300)).await;
        // The state was last saved here: nothing later is in it.
        let state = owner_peer.engine.snapshot();
        owner_peer.engine.take_keep();
        owner_peer.engine.take_queued();

        owner_peer
            .engine
            .send_text(general, "only once", owner_peer.clock());
        let (frames, _) = owner_peer.engine.take();
        assert_eq!(owner_peer.engine.take_keep(), Keep::Queued);
        let mut queued = owner_peer.engine.take_queued();
        assert_eq!(queued.len(), 1);
        // The server is asked nothing first.
        let requests: Vec<_> = frames
            .iter()
            .map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap().request)
            .collect();
        assert!(
            matches!(requests[..], [Some(Request::SendMessage(_))]),
            "{requests:?}"
        );
        let Some(Request::SendMessage(first)) = &requests[0] else {
            unreachable!()
        };
        let first = pb::Envelope::decode(first.envelope.as_slice()).unwrap();
        if closed != Closed::BeforeSending {
            owner_peer.send_frames(frames).await;
        }
        if closed == Closed::AfterTheAnswer {
            owner_peer.text(general, "only once").await;
            queued.extend(owner_peer.engine.take_queued());
        }
        owner_peer.socket.close(None).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;

        let mut engine = Engine::restore(&state, DOMAIN).unwrap();
        for text in &queued {
            engine.queue_again(text).unwrap();
            // A state saved since may hold it already.
            engine.queue_again(text).unwrap();
        }
        let mut owner_peer = Peer::connect_engine(&server, engine, Double::default()).await;
        owner_peer.ready(general).await;
        owner_peer.send(general, "after").await;
        owner_peer.run_for(Duration::from_millis(500)).await;
        let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE NOT control")
            .fetch_one(&server.pool)
            .await
            .unwrap();
        assert_eq!(stored, 3, "before, only once, after");
        // The app that forgot sending it shows it as any other message.
        let shown = owner_peer
            .events
            .iter()
            .filter(|e| matches!(e, Event::Message(m) if m.text == "only once"))
            .count();
        assert_eq!(shown, 1);
        // Sealed again under the same key, it takes another nonce.
        if closed == Closed::BeforeSending {
            let envelopes: Vec<Vec<u8>> =
                sqlx::query_scalar("SELECT envelope FROM messages WHERE NOT control")
                    .fetch_all(&server.pool)
                    .await
                    .unwrap();
            assert!(envelopes.iter().all(|e| {
                let e = pb::Envelope::decode(e.as_slice()).unwrap();
                e.epoch == first.epoch && e.nonce != first.nonce
            }));
        }
    }
}

#[tokio::test]
async fn a_text_deleted_after_the_app_closed_is_not_sent_again() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    bob_peer.send(general, "before").await;
    // Bob's state was last saved here; what he sends is kept beside it.
    bob_peer.run_for(Duration::from_millis(300)).await;
    let state = bob_peer.engine.snapshot();
    bob_peer.engine.take_queued();
    bob_peer.send(general, "spam").await;
    let beside = bob_peer.engine.take_queued();
    bob_peer.socket.close(None).await.unwrap();

    let spam = owner_peer.text(general, "spam").await;
    let now = owner_peer.clock();
    assert!(owner_peer.engine.change(
        Change::DeleteMessage(pb::DeleteMessage {
            channel: general,
            message_id: spam.id.to_be_bytes().to_vec(),
        }),
        now,
    ));
    let gone = Event::MessageDeleted {
        channel: general,
        id: spam.id,
    };
    owner_peer.until(|e| *e == gone).await;

    let mut engine = Engine::restore(&state, DOMAIN).unwrap();
    for text in &beside {
        engine.queue_again(text).unwrap();
    }
    let mut bob_peer = Peer::connect_engine(&server, engine, Double::default()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    alongside(&mut owner_peer, bob_peer.send(general, "after")).await;
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE NOT control AND envelope <> ''")
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(stored, 2, "before and after");
}

async fn rows(server: &TestServer) -> Vec<i64> {
    sqlx::query_scalar("SELECT id FROM messages WHERE NOT control ORDER BY id")
        .fetch_all(&server.pool)
        .await
        .unwrap()
}

fn deletes(event: &Event, target: &Text) -> bool {
    matches!(event, Event::Message(m)
        if m.kind == moose_client::rich::Kind::Deletion { target: target.id }
            && m.sender == target.sender
            && m.target_ref == Some(target.reference))
}

#[tokio::test]
async fn a_sealed_message_is_deleted_by_its_sender_for_everyone_and_by_nobody_else() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.engine.set_sealed_sending(true);
    bob_peer.engine.set_sealed_sending(true);
    owner_peer.send(general, "regretted").await;
    let text = alongside(&mut owner_peer, bob_peer.text(general, "regretted")).await;
    assert_eq!(sealed_texts(&server).await, 1);

    // Bob's app is made to delete it: refused, and nothing is stored.
    let named = [(text.id, text.reference)];
    bob_peer
        .engine
        .delete_message(general, &named, None, Signing::Never, bob_peer.clock());
    bob_peer
        .until(|e| matches!(e, Event::DeletionRefused { id, .. } if *id == text.id))
        .await;
    assert_eq!(rows(&server).await, [text.id as i64]);

    // Hers goes, deleted over the connection that names nobody too.
    owner_peer
        .engine
        .delete_message(general, &named, None, Signing::Never, owner_peer.clock());
    owner_peer.until(|e| deletes(e, &text)).await;
    alongside(&mut owner_peer, bob_peer.until(|e| deletes(e, &text))).await;
    assert!(!rows(&server).await.contains(&(text.id as i64)));
    assert_eq!(sealed_texts(&server).await, 1, "the deletion alone");
    assert!(
        !owner_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::DeletionKept { .. }))
    );

    // Someone who joins later never sees it.
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.until(|e| deletes(e, &text))).await;
    assert!(
        !carol_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "regretted"))
    );
}

/// Takes the right to send in `channel` from everyone but the owner.
async fn read_only(
    server: &TestServer,
    owner: &Person,
    owner_peer: &mut Peer,
    bob_peer: &mut Peer,
    channel: u64,
) {
    let (mut owner_client, _) = Client::login(server, owner).await;
    let read_only = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Role(
            moose_core::community::EVERYONE,
        )),
        allow: 0,
        deny: moose_core::permissions::Permissions::SEND_MESSAGES.0,
    });
    let entry = owner_client.entry(&owner.identity, read_only).await;
    let sequence = owner_client.submit(entry).await.unwrap().sequence;
    alongside(owner_peer, bob_peer.at_head(sequence)).await;
}

#[tokio::test]
async fn someone_who_may_no_longer_send_still_deletes_their_own_and_says_nothing_else_by_it() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.engine.set_sealed_sending(true);
    bob_peer.engine.set_sealed_sending(true);
    bob_peer.send(general, "hasty").await;
    let text = alongside(&mut bob_peer, owner_peer.text(general, "hasty")).await;
    read_only(&server, &owner, &mut owner_peer, &mut bob_peer, general).await;

    // Asked for while offline, and kept over a restart of the app.
    bob_peer.engine.disconnected();
    bob_peer.engine.delete_message(
        general,
        &[(text.id, text.reference)],
        None,
        Signing::Never,
        bob_peer.clock(),
    );
    assert_eq!(bob_peer.engine.deletions_queued(), [(general, text.id)]);
    let mut bob_peer = reconnect(&server, bob_peer, 0, Double::default()).await;
    bob_peer.engine.set_sealed_sending(true);
    assert_eq!(bob_peer.engine.deletions_queued(), [(general, text.id)]);
    alongside(&mut bob_peer, owner_peer.until(|e| deletes(e, &text))).await;
    let left = rows(&server).await;
    assert!(!left.contains(&(text.id as i64)));
    // Nor did the server learn from it whose the message was.
    assert_eq!(signed_texts(&server).await, 0);

    // A text marked as a deletion gets past the server, which can't read
    // it: no app shows it.
    let deletion = left[0];
    owner_peer.send(general, "smuggled").await;
    let smuggled = alongside(&mut owner_peer, bob_peer.text(general, "smuggled")).await;
    sqlx::query("UPDATE messages SET deletes = '' WHERE id = $1")
        .bind(smuggled.id as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    let carol = Person::new();
    let mut carol_peer = Peer::of(&server, &carol, joining()).await;
    alongside(&mut owner_peer, carol_peer.until(|e| deletes(e, &text))).await;
    carol_peer.run_for(Duration::from_secs(1)).await;
    assert!(
        !carol_peer
            .events
            .iter()
            .any(|e| matches!(e, Event::Message(m) if m.text == "smuggled")),
        "{deletion}"
    );
}

#[tokio::test]
async fn a_deletion_that_would_tell_who_wrote_a_message_asks_first_and_counts_for_slow_mode() {
    let (server, owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    bob_peer.engine.set_sealed_sending(true);
    bob_peer.send(general, "whistle").await;
    let text = alongside(&mut bob_peer, owner_peer.text(general, "whistle")).await;
    assert!(!text.server_knows);
    // One an app from before 0.7 sent, which the server can't tell to be
    // his: every app drops it, the server keeps it, and learns nothing.
    bob_peer.send(general, "old").await;
    let old = alongside(&mut bob_peer, owner_peer.text(general, "old")).await;
    sqlx::query("UPDATE messages SET delete_tag = NULL WHERE id = $1")
        .bind(old.id as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    let now = bob_peer.clock();
    bob_peer.engine.delete_message(
        general,
        &[(old.id, old.reference)],
        None,
        Signing::Never,
        now,
    );
    alongside(&mut bob_peer, owner_peer.until(|e| deletes(e, &old))).await;
    bob_peer
        .until(|e| matches!(e, Event::DeletionKept { id, .. } if *id == old.id))
        .await;
    assert_eq!(signed_texts(&server).await, 0);
    // His app stops sending sealed, so his deletion can only go signed in.
    bob_peer.engine.set_sealed_sending(false);
    assert!(!bob_peer.engine.seals_deletions(general));
    let named = [(text.id, text.reference)];
    let delete = |peer: &mut Peer, signing| {
        let now = peer.clock();
        peer.engine
            .delete_message(general, &named, None, signing, now);
    };
    delete(&mut bob_peer, Signing::Never);
    bob_peer
        .until(|e| matches!(e, Event::DeletionRefused { id, ask: true, .. } if *id == text.id))
        .await;
    assert_eq!(signed_texts(&server).await, 0);
    assert!(rows(&server).await.contains(&(text.id as i64)));
    // Slow mode starts; he agrees.
    let (mut owner_client, _) = Client::login(&server, &owner).await;
    let slow = Change::EditChannel(pb::EditChannel {
        channel: general,
        slowmode_seconds: Some(3600),
        ..Default::default()
    });
    let entry = owner_client.entry(&owner.identity, slow).await;
    let sequence = owner_client.submit(entry).await.unwrap().sequence;
    alongside(&mut owner_peer, bob_peer.at_head(sequence)).await;
    // His texts are two seconds old by now, so the wait is shorter than it
    // is once his deletion counts.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    bob_peer.engine.tick(bob_peer.clock());
    let before = bob_peer
        .engine
        .slowmode_wait(general, bob_peer.clock() / 1000);
    delete(&mut bob_peer, Signing::IfNeeded);
    alongside(&mut bob_peer, owner_peer.until(|e| deletes(e, &text))).await;
    bob_peer.until(|e| deletes(e, &text)).await;
    assert!(!rows(&server).await.contains(&(text.id as i64)));
    let after = bob_peer
        .engine
        .slowmode_wait(general, bob_peer.clock() / 1000);
    assert!(after > before, "{before} then {after}");
}

#[tokio::test]
async fn a_device_that_was_away_hears_of_every_deletion_however_far_back_or_deep_in_a_thread() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    owner_peer.send(general, "root").await;
    let root = alongside(&mut owner_peer, bob_peer.text(general, "root")).await;
    owner_peer.send(general, "regretted").await;
    let text = alongside(&mut owner_peer, bob_peer.text(general, "regretted")).await;
    let thread = moose_client::ThreadRef {
        id: root.id,
        hash: root.hash,
    };
    let reply = pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: "reply".into(),
            thread: root.id,
            thread_hash: root.hash.to_vec(),
            ..Default::default()
        })),
    };
    let now = owner_peer.clock();
    owner_peer
        .engine
        .send_content(general, reply, Some(thread), now);
    let reply = alongside(&mut owner_peer, bob_peer.text(general, "reply")).await;

    let state = away(bob_peer).await;
    for (message, thread) in [(&text, None), (&reply, Some(thread))] {
        let now = owner_peer.clock();
        let named = [(message.id, message.reference)];
        owner_peer
            .engine
            .delete_message(general, &named, thread, Signing::Known, now);
        owner_peer.until(|e| deletes(e, message)).await;
    }
    // More deletions than one page holds, as of many members.
    for n in 0..60 {
        owner_peer.send(general, &format!("busy {n}")).await;
    }
    sqlx::query(
        "INSERT INTO messages (space, channel, sender_device, epoch, envelope, server_time, control, thread, pins, deletes)
         SELECT space, channel, sender_device, epoch, '', server_time, false, 0, false, deletes
         FROM messages, generate_series(1, 120) WHERE deletes IS NOT NULL AND thread = 0",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let now = owner_peer.clock();
    owner_peer.engine.send_text(general, "last regret", now);
    let last = owner_peer.text(general, "last regret").await;
    let now = owner_peer.clock();
    let named = [(last.id, last.reference)];
    owner_peer
        .engine
        .delete_message(general, &named, None, Signing::Known, now);
    owner_peer.until(|e| deletes(e, &last)).await;
    for n in 0..60 {
        owner_peer.send(general, &format!("busier {n}")).await;
    }

    let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
    for message in [&text, &reply, &last] {
        alongside(&mut owner_peer, bob_peer.until(|e| deletes(e, message))).await;
    }
    // A state an earlier version saved, which may have missed any, asks for
    // all of them.
    let mut old = pb::ClientState::decode(state.as_slice()).unwrap();
    old.deletions.clear();
    old.deletions_kept = false;
    let mut bob_peer = opened_from(&server, &old.encode_to_vec(), 0, Double::default()).await;
    alongside(&mut owner_peer, bob_peer.until(|e| deletes(e, &text))).await;
}

#[tokio::test]
async fn a_server_that_claims_to_know_who_wrote_a_message_isnt_told_by_its_deletion() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    // Sent signed in: the device that did so knows that the server knows.
    laptop.engine.set_sealed_sending(false);
    let now = laptop.clock();
    laptop.engine.send_text(general, "signed", now);
    assert!(laptop.text(general, "signed").await.server_knows);
    laptop.engine.set_sealed_sending(true);
    let now = laptop.clock();
    laptop.engine.send_text(general, "whistle", now);
    assert!(!laptop.text(general, "whistle").await.server_knows);
    // It guesses the sender, and names the guess to Alice's other device.
    sqlx::query("UPDATE messages SET sender_device = $1 WHERE sender_device = '' AND NOT control")
        .bind(alice.device.public().to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let before = signed_texts(&server).await;
    let phone_key = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let keys = keys_for(&alice, &phone_key, document);
    let mut phone = Peer::connect(&server, keys, Intent::SignIn).await;
    phone.engine.set_sealed_sending(true);
    let others = alongside(&mut laptop, phone.text(general, "whistle"));
    let text = alongside(&mut owner_peer, others).await;
    assert!(!text.server_knows);
    let now = phone.clock();
    let named = [(text.id, text.reference)];
    phone
        .engine
        .delete_message(general, &named, None, Signing::Never, now);
    phone
        .until(|e| matches!(e, Event::DeletionRefused { id, ask: true, .. } if *id == text.id))
        .await;
    assert_eq!(signed_texts(&server).await, before);
}

#[tokio::test]
async fn a_new_device_hears_of_the_deletion_of_an_older_message_it_fetches() {
    let (server, _owner, mut owner_peer, bob_peer, general) = with_bob().await;
    drop(bob_peer);
    owner_peer.engine.set_sealed_sending(true);
    let now = owner_peer.clock();
    owner_peer.engine.send_text(general, "regretted", now);
    let text = owner_peer.text(general, "regretted").await;
    // As from an app before 0.7: the server keeps it, and gives it out.
    sqlx::query("UPDATE messages SET delete_tag = NULL WHERE id = $1")
        .bind(text.id as i64)
        .execute(&server.pool)
        .await
        .unwrap();
    let now = owner_peer.clock();
    let named = [(text.id, text.reference)];
    owner_peer
        .engine
        .delete_message(general, &named, None, Signing::Never, now);
    owner_peer
        .until(|e| matches!(e, Event::DeletionKept { id, .. } if *id == text.id))
        .await;
    owner_peer.engine.set_sealed_sending(false);
    for n in 0..60 {
        owner_peer.send(general, &format!("busy {n}")).await;
    }
    let mut carol = Peer::of(&server, &Person::new(), joining()).await;
    alongside(&mut owner_peer, carol.text(general, "busy 59")).await;
    assert!(!carol.events.iter().any(|e| deletes(e, &text)));
    // It is pinned, say.
    carol.engine.load_messages(general, vec![text.id]);
    alongside(&mut owner_peer, carol.until(|e| deletes(e, &text))).await;
    // Once is enough, over a restart too.
    carol.text(general, "regretted").await;
    let state = pb::ClientState::decode(carol.engine.snapshot().as_slice()).unwrap();
    let heard = state.deletions.iter().find(|h| h.channel == general);
    assert_eq!(heard.unwrap().from, text.id);
}

/// The app closes before it saves its whole state again: only what it keeps
/// beside the last save tells of the text and of its deletion.
#[tokio::test]
async fn a_deletion_survives_closing_before_the_next_whole_save_and_is_sent_once() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    alongside(&mut owner_peer, bob_peer.send(general, "before")).await;
    bob_peer.run_for(Duration::from_millis(300)).await;
    let state = bob_peer.engine.snapshot();
    bob_peer.engine.take_queued();
    alongside(&mut owner_peer, bob_peer.send(general, "regretted")).await;
    let text = owner_peer.text(general, "regretted").await;
    bob_peer.engine.disconnected();
    bob_peer.engine.delete_message(
        general,
        &[(text.id, text.reference)],
        None,
        Signing::IfNeeded,
        bob_peer.clock(),
    );
    let mut beside = bob_peer.engine.take_queued();
    drop(bob_peer);

    let reopened = |beside: &[Vec<u8>]| {
        let mut engine = Engine::restore(&state, DOMAIN).unwrap();
        for text in beside {
            engine.queue_again(text).unwrap();
        }
        engine
    };
    let engine = reopened(&beside);
    assert_eq!(engine.deletions_queued(), [(general, text.id)]);
    let mut bob_peer = Peer::connect_engine(&server, engine, Double::default()).await;
    alongside(&mut bob_peer, owner_peer.until(|e| deletes(e, &text))).await;
    bob_peer.run_for(Duration::from_millis(300)).await;
    beside.extend(bob_peer.engine.take_queued());
    drop(bob_peer);
    let left = rows(&server).await;
    assert!(!left.contains(&(text.id as i64)));

    let engine = reopened(&beside);
    assert_eq!(engine.deletions_queued(), []);
    let mut bob_peer = Peer::connect_engine(&server, engine, Double::default()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    alongside(&mut owner_peer, bob_peer.send(general, "after")).await;
    assert_eq!(rows(&server).await.len(), left.len() + 1);
}

/// What a text that waits says.
fn words(text: &pb::QueuedText) -> &str {
    match text.content.as_ref().and_then(|c| c.kind.as_ref()) {
        Some(pb::content::Kind::Text(text)) => &text.body,
        _ => "",
    }
}

#[tokio::test]
async fn a_text_deleted_after_its_app_closed_unanswered_is_not_stored_again() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let phone_key = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let keys = keys_for(&alice, &phone_key, document);
    let mut phone = Peer::connect(&server, keys, Intent::SignIn).await;
    let others = alongside(&mut laptop, phone.ready(general));
    alongside(&mut owner_peer, others).await;
    let texts = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE NOT control AND deletes IS NULL AND envelope <> ''")
            .fetch_one(&server.pool)
            .await
            .unwrap()
    };
    alongside(&mut phone, laptop.send(general, "before")).await;
    for by_moderator in [false, true] {
        let before = texts().await;
        let now = laptop.clock();
        laptop.engine.send_text(general, "spam", now);
        // What it keeps if it closes before it hears that the server has it.
        let state = laptop.engine.snapshot();
        let spam = alongside(&mut laptop, phone.text(general, "spam"));
        let spam = alongside(&mut owner_peer, spam).await;
        laptop.socket.close(None).await.unwrap();
        assert_eq!(texts().await, before + 1);
        let now = phone.clock();
        if by_moderator {
            let deletion = Change::DeleteMessage(pb::DeleteMessage {
                channel: general,
                message_id: spam.id.to_be_bytes().to_vec(),
            });
            assert!(owner_peer.engine.change(deletion, now));
            let gone = Event::MessageDeleted {
                channel: general,
                id: spam.id,
            };
            alongside(&mut phone, owner_peer.until(|e| *e == gone)).await;
        } else {
            let named = [(spam.id, spam.reference)];
            phone
                .engine
                .delete_message(general, &named, None, Signing::IfNeeded, now);
            alongside(&mut owner_peer, phone.until(|e| deletes(e, &spam))).await;
        }
        assert_eq!(texts().await, before);

        laptop = opened_from(&server, &state, 0, Double::default()).await;
        let after = async {
            laptop.ready(general).await;
            laptop
                .send(general, &format!("after, {by_moderator}"))
                .await;
        };
        alongside(&mut owner_peer, alongside(&mut phone, after)).await;
        assert_eq!(texts().await, before + 1, "by a moderator: {by_moderator}");
        // Nor is it kept to send after a failover.
        let state = pb::ClientState::decode(laptop.engine.snapshot().as_slice()).unwrap();
        let mut kept = state.sent.into_iter().filter_map(|s| s.text);
        assert!(!kept.any(|s| words(&s) == "spam"));
    }
}

/// How an edit stood when its app lost the connection: not sent yet, sent
/// and lost on the way, or stored with the answer lost.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    Queued,
    Lost,
    Stored,
}

/// `peer`'s device as it was saved once it edited `text` to say `words`,
/// the connection gone as `cut` says; `other` shows a stored edit.
async fn edited_and_cut(
    mut peer: Peer,
    other: &mut Peer,
    text: &Text,
    words: &str,
    cut: Cut,
) -> Vec<u8> {
    if cut == Cut::Queued {
        peer.engine.disconnected();
    }
    let edit = pb::Content {
        kind: Some(pb::content::Kind::Edit(pb::Edit {
            target: text.id,
            target_ref: text.reference.to_vec(),
            body: words.into(),
            ..Default::default()
        })),
    };
    let now = peer.clock();
    peer.engine.send_content(text.channel, edit, None, now);
    if cut == Cut::Queued {
        return away(peer).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let (frames, events) = peer.engine.take();
        peer.events.extend(events);
        let sealed = peer.engine.take_sealed();
        let mut gone = !sealed.is_empty();
        for frame in frames {
            let request = pb::ClientFrame::decode(frame.as_slice()).unwrap().request;
            let ours = matches!(request, Some(Request::SendMessage(_)));
            gone |= ours;
            if !ours || cut == Cut::Stored {
                let message = WsMessage::Binary(frame.into());
                peer.socket.send(message).await.unwrap();
            }
        }
        if gone {
            // The answer isn't heard.
            let state = peer.engine.snapshot();
            if cut == Cut::Stored {
                for (_, frame) in sealed {
                    let url = format!("http://{}/v1/sealed", peer.addr);
                    let post = reqwest::Client::new().post(url).body(frame);
                    post.send().await.unwrap();
                }
                other.text(text.channel, words).await;
            }
            peer.socket.close(None).await.unwrap();
            return state;
        }
        assert!(tokio::time::Instant::now() < deadline, "not sent in 20 s");
        peer.step(deadline).await;
    }
}

fn says(peer: &Peer, words: &str) -> bool {
    let said = |e: &Event| matches!(e, Event::Message(m) if m.text == words);
    peer.events.iter().any(said)
}

#[tokio::test]
async fn deleting_a_message_takes_its_edit_on_its_way_with_it() {
    for (sealed, cut) in [
        (false, Cut::Queued),
        (false, Cut::Lost),
        (false, Cut::Stored),
        (true, Cut::Queued),
        (true, Cut::Lost),
        (true, Cut::Stored),
    ] {
        let case = format!("{cut:?}, sealed: {sealed}");
        let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
        bob_peer.engine.set_sealed_sending(sealed);
        bob_peer.send(general, "before").await;
        let left = rows(&server).await.len();
        bob_peer
            .engine
            .send_text(general, "regretted", bob_peer.clock());
        let text = alongside(&mut bob_peer, owner_peer.text(general, "regretted")).await;
        bob_peer.text(general, "regretted").await;
        let state = edited_and_cut(bob_peer, &mut owner_peer, &text, "worse", cut).await;

        let mut bob_peer = opened_from(&server, &state, 0, Double::default()).await;
        bob_peer.engine.set_sealed_sending(sealed);
        let signing = if sealed {
            Signing::Never
        } else {
            Signing::Known
        };
        let now = bob_peer.clock();
        let named = [(text.id, text.reference)];
        bob_peer
            .engine
            .delete_message(general, &named, None, signing, now);
        assert!(bob_peer.engine.edits_queued().is_empty(), "{case}");
        alongside(&mut bob_peer, owner_peer.until(|e| deletes(e, &text))).await;
        alongside(&mut owner_peer, bob_peer.send(general, "after")).await;
        assert!(!says(&owner_peer, "worse"), "{case}");
        // The deletion and what was said after, but for the empty message
        // that asks after a lost edit, which the deletion takes too.
        assert_eq!(rows(&server).await.len(), left + 2, "{case}");
        let kept = |e: &Event| matches!(e, Event::DeletionKept { .. });
        assert!(!bob_peer.events.iter().any(kept), "{case}");
    }
}

#[tokio::test]
async fn an_edit_waiting_as_its_message_is_deleted_elsewhere_is_not_sent() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let phone_key = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let keys = keys_for(&alice, &phone_key, document);
    let mut phone = Peer::connect(&server, keys, Intent::SignIn).await;
    let others = alongside(&mut laptop, phone.ready(general));
    alongside(&mut owner_peer, others).await;
    for (n, (by_moderator, cut, older)) in [
        (false, Cut::Queued, false),
        (false, Cut::Lost, false),
        (true, Cut::Queued, false),
        (true, Cut::Lost, false),
        // An app before 0.9 forgot what it had heard as it was opened.
        (false, Cut::Queued, true),
    ]
    .into_iter()
    .enumerate()
    {
        let case = format!("{cut:?}, by a moderator: {by_moderator}, older: {older}");
        let (said, words) = (format!("regretted {n}"), format!("worse {n}"));
        laptop.engine.send_text(general, &said, laptop.clock());
        let text = alongside(&mut laptop, phone.text(general, &said));
        let text = alongside(&mut owner_peer, text).await;
        alongside(&mut phone, laptop.text(general, &said)).await;
        let mut state = edited_and_cut(laptop, &mut phone, &text, &words, cut).await;
        if older {
            let mut saved = pb::ClientState::decode(state.as_slice()).unwrap();
            saved.deletions.clear();
            saved.deletions_whole = false;
            state = saved.encode_to_vec();
        }
        let now = phone.clock();
        if by_moderator {
            let deletion = Change::DeleteMessage(pb::DeleteMessage {
                channel: general,
                message_id: text.id.to_be_bytes().to_vec(),
            });
            assert!(owner_peer.engine.change(deletion, now));
            let gone = Event::MessageDeleted {
                channel: general,
                id: text.id,
            };
            alongside(&mut phone, owner_peer.until(|e| *e == gone)).await;
        } else {
            let named = [(text.id, text.reference)];
            phone
                .engine
                .delete_message(general, &named, None, Signing::Known, now);
            alongside(&mut owner_peer, phone.until(|e| deletes(e, &text))).await;
        }
        laptop = opened_from(&server, &state, 0, Double::default()).await;
        let after = async {
            laptop.ready(general).await;
            laptop.send(general, &format!("after {n}")).await;
        };
        alongside(&mut owner_peer, alongside(&mut phone, after)).await;
        alongside(&mut laptop, phone.text(general, &format!("after {n}"))).await;
        assert!(!says(&phone, &words), "{case}");
        assert!(laptop.engine.edits_queued().is_empty(), "{case}");
    }
}

/// Another tab gives the text back to send after the one that sent it
/// closed unanswered.
#[tokio::test]
async fn a_text_deleted_after_its_answer_was_lost_stays_deleted_when_sent_again() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    bob_peer.engine.set_sealed_sending(true);
    // Leaves tokens for the next.
    bob_peer.send(general, "before").await;
    let content = pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: "regretted".into(),
            ..Default::default()
        })),
    };
    for (n, seals) in [(1, true), (2, false)] {
        bob_peer.engine.set_sealed_sending(seals);
        let id = [n; 16];
        let reference;
        (bob_peer, reference) =
            send_and_forget(&server, bob_peer, general, content.clone(), None, id).await;
        bob_peer.engine.set_sealed_sending(seals);
        let text = alongside(&mut bob_peer, owner_peer.text(general, "regretted")).await;
        assert_eq!(text.reference, reference);
        let deletion = Change::DeleteMessage(pb::DeleteMessage {
            channel: general,
            message_id: text.id.to_be_bytes().to_vec(),
        });
        assert!(owner_peer.engine.change(deletion, now_ms()));
        let gone = Event::MessageDeleted {
            channel: general,
            id: text.id,
        };
        alongside(&mut bob_peer, owner_peer.until(|e| *e == gone)).await;
        let now = bob_peer.clock();
        bob_peer.events.clear();
        bob_peer
            .engine
            .send_again(general, content.clone(), None, id, now);
        // Shown first, so the app drops its own copy with it.
        let ours = |e: &Event| matches!(e, Event::Message(m) if m.reference == reference);
        alongside(&mut owner_peer, bob_peer.until(ours)).await;
        alongside(&mut owner_peer, bob_peer.until(|e| *e == gone)).await;
        assert_eq!(stored_as(&server, id).await, 0, "sealed: {seals}");
        assert!(bob_peer.engine.queued().is_empty());
    }
}

#[tokio::test]
async fn a_text_deleted_on_one_device_is_not_kept_to_send_again_on_another() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let alice = Person::new();
    let mut laptop = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, laptop.ready(general)).await;
    let phone_key = SigningKey::generate();
    let document = document_listing(&alice, &[&alice.device, &phone_key], 2);
    let keys = keys_for(&alice, &phone_key, document);
    let mut phone = Peer::connect(&server, keys, Intent::SignIn).await;
    alongside(
        &mut owner_peer,
        alongside(&mut laptop, phone.ready(general)),
    )
    .await;

    let now = laptop.clock();
    laptop.engine.send_text(general, "regretted", now);
    let text = alongside(&mut laptop, phone.text(general, "regretted")).await;
    // What a failover that drops messages has the laptop send again.
    let kept = |peer: &Peer| {
        let state = pb::ClientState::decode(peer.engine.snapshot().as_slice()).unwrap();
        let texts = state.sent.into_iter().filter_map(|t| t.text);
        texts.filter(|t| words(t) == "regretted").count()
    };
    laptop.text(general, "regretted").await;
    assert_eq!(kept(&laptop), 1);
    let now = phone.clock();
    phone.engine.delete_message(
        general,
        &[(text.id, text.reference)],
        None,
        Signing::Known,
        now,
    );
    alongside(&mut phone, laptop.until(|e| deletes(e, &text))).await;
    assert_eq!(kept(&laptop), 0);
}

#[tokio::test]
async fn a_member_let_back_into_a_channel_reads_what_was_said_meanwhile() {
    let (server, owner, mut owner_peer, mut bob_peer, _) = with_bob().await;
    let (mut admin, _) = Client::login(&server, &owner).await;
    let create = Change::CreateChannel(pb::CreateChannel {
        name: "plans".into(),
        ..Default::default()
    });
    let entry = admin.entry(&owner.identity, create).await;
    let plans = admin.submit(entry).await.unwrap().sequence;
    tokio::join!(owner_peer.ready(plans), bob_peer.ready(plans));
    let view = moose_core::permissions::Permissions::VIEW_CHANNEL.0;
    let everyone = moose_core::community::EVERYONE;
    let bob = bob_peer.engine.identity().to_vec();
    let overwrite = |subject, allow, deny| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(plans)),
            subject: Some(subject),
            allow,
            deny,
        })
    };
    let hide = overwrite(pb::set_overwrite::Subject::Role(everyone), 0, view);
    let entry = admin.entry(&owner.identity, hide).await;
    let hidden = admin.submit(entry).await.unwrap().sequence;
    alongside(&mut bob_peer, owner_peer.at_head(hidden)).await;
    alongside(&mut bob_peer, owner_peer.send(plans, "without bob")).await;

    let show = overwrite(pb::set_overwrite::Subject::Member(bob), view, 0);
    let entry = admin.entry(&owner.identity, show).await;
    admin.submit(entry).await.unwrap();
    let got = alongside(&mut owner_peer, bob_peer.text(plans, "without bob")).await;
    assert!(got.history);
}

/// Has `peer` edit `text` to say `words` and its post fail, so that it waits
/// to be posted again; `stored`: the server had it all the same.
async fn edited_and_unposted(peer: &mut Peer, text: &Text, words: &str, stored: bool) {
    let edit = pb::Content {
        kind: Some(pb::content::Kind::Edit(pb::Edit {
            target: text.id,
            target_ref: text.reference.to_vec(),
            body: words.into(),
            ..Default::default()
        })),
    };
    let now = peer.clock();
    peer.engine.send_content(text.channel, edit, None, now);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let (frames, events) = peer.engine.take();
        peer.events.extend(events);
        peer.send_frames(frames).await;
        if let Some((id, frame)) = peer.engine.take_sealed().pop() {
            if stored {
                let url = format!("http://{}/v1/sealed", peer.addr);
                let post = reqwest::Client::new().post(url).body(frame);
                post.send().await.unwrap();
            }
            let now = peer.clock();
            return peer.engine.sealed_unposted(id, now);
        }
        assert!(tokio::time::Instant::now() < deadline, "not sent in 20 s");
        peer.step(deadline).await;
    }
}

#[tokio::test]
async fn an_edit_that_waits_to_be_posted_again_doesnt_go_once_its_message_is_deleted() {
    for (elsewhere, stored) in [(false, false), (false, true), (true, false)] {
        let case = format!("deleted elsewhere: {elsewhere}, stored: {stored}");
        let (server, _owner, mut owner_peer, general) = set_up().await;
        let alice = Person::new();
        let mut laptop = Peer::of(&server, &alice, joining()).await;
        alongside(&mut owner_peer, laptop.ready(general)).await;
        let phone_key = SigningKey::generate();
        let document = document_listing(&alice, &[&alice.device, &phone_key], 2);
        let keys = keys_for(&alice, &phone_key, document);
        let mut phone = Peer::connect(&server, keys, Intent::SignIn).await;
        let others = alongside(&mut laptop, phone.ready(general));
        alongside(&mut owner_peer, others).await;
        laptop.engine.set_sealed_sending(true);
        let now = laptop.clock();
        laptop.engine.send_text(general, "regretted", now);
        let text = alongside(&mut laptop, phone.text(general, "regretted"));
        let text = alongside(&mut owner_peer, text).await;
        alongside(&mut phone, laptop.text(general, "regretted")).await;
        let left = rows(&server).await.len();

        edited_and_unposted(&mut laptop, &text, "worse", stored).await;
        let named = [(text.id, text.reference)];
        let deleting = if elsewhere { &mut phone } else { &mut laptop };
        let now = deleting.clock();
        let signing = if elsewhere {
            Signing::Known
        } else {
            Signing::Never
        };
        deleting
            .engine
            .delete_message(general, &named, None, signing, now);
        let gone = alongside(&mut laptop, owner_peer.until(|e| deletes(e, &text)));
        alongside(&mut phone, gone).await;
        let after = alongside(&mut owner_peer, laptop.send(general, "after"));
        alongside(&mut phone, after).await;
        // Past the time at which it would have been posted again.
        tokio::time::sleep(Duration::from_secs(5)).await;
        let last = alongside(&mut owner_peer, laptop.send(general, "last"));
        alongside(&mut phone, last).await;
        if !stored {
            assert!(!says(&phone, "worse"), "{case}");
        }
        // The deletion, "after" and "last".
        assert_eq!(rows(&server).await.len(), left - 1 + 3, "{case}");
        let kept = |e: &Event| matches!(e, Event::DeletionKept { .. });
        assert_eq!(laptop.events.iter().any(kept), elsewhere, "{case}");
    }
}

#[tokio::test]
async fn a_deletion_that_asks_first_gives_back_the_edit_it_kept_from_going() {
    let (server, _owner, mut owner_peer, mut bob_peer, general) = with_bob().await;
    let now = bob_peer.clock();
    bob_peer.engine.send_text(general, "kept", now);
    let text = alongside(&mut bob_peer, owner_peer.text(general, "kept")).await;
    bob_peer.text(general, "kept").await;
    let state = edited_and_cut(bob_peer, &mut owner_peer, &text, "better", Cut::Queued).await;
    // Deleted offline, and the app closed before it could ask.
    let mut away = Engine::restore(&state, DOMAIN).unwrap();
    away.delete_message(
        general,
        &[(text.id, text.reference)],
        None,
        Signing::Never,
        now,
    );
    let mut bob_peer = opened_from(&server, &away.snapshot(), 0, Double::default()).await;
    bob_peer.engine.set_sealed_sending(false);
    let asks = |e: &Event| matches!(e, Event::DeletionRefused { ask: true, .. });
    alongside(&mut owner_peer, bob_peer.until(asks)).await;
    let back =
        |e: &Event| matches!(e, Event::EditRefused { edit, .. } if edit.edit.body == "better");
    assert!(bob_peer.events.iter().any(back));
}

/// What became of a change on its way as the connection dropped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Meanwhile {
    Nothing,
    /// The server had taken it.
    Landed,
    /// Somebody changed something else.
    Another,
    /// Somebody changed the same.
    TheSame,
}

/// It is made once, or the person is told that it wasn't; whether the app
/// went on or was closed.
#[tokio::test]
async fn a_change_on_its_way_as_the_connection_drops_is_made_once_or_said_to_be_lost() {
    use Meanwhile::*;
    let slow = |channel, seconds| {
        Change::EditChannel(pb::EditChannel {
            channel,
            slowmode_seconds: Some(seconds),
            ..Default::default()
        })
    };
    for closed in [false, true] {
        for meanwhile in [Nothing, Landed, Another, TheSame] {
            let what = format!("{meanwhile:?}, closed: {closed}");
            let (server, owner, mut peer, general) = set_up().await;
            peer.double.swallow_entries = true;
            assert!(peer.engine.change(slow(general, 5), now_ms()));
            peer.run_for(Duration::from_millis(100)).await;
            let entry = peer.double.swallowed_entries.pop().expect("it went out");
            let state = peer.engine.snapshot();
            peer.socket.close(None).await.unwrap();
            let mut admin = Client::login(&server, &owner).await.0;
            let before = admin.head().await.sequence;
            let theirs = match meanwhile {
                Nothing => None,
                Landed => Some(entry),
                Another => Some(admin.entry(&owner.identity, create_channel("plans")).await),
                TheSame => Some(admin.entry(&owner.identity, slow(general, 9)).await),
            };
            if let Some(entry) = theirs {
                admin.submit(entry).await.unwrap();
            }

            let mut again = opened_from(&server, &state, 0, Double::default()).await;
            if !closed {
                peer.engine.disconnected();
                peer.double.swallow_entries = false;
                peer.socket = again.socket;
                again = peer;
            }
            again.run_for(Duration::from_secs(1)).await;
            let entries = if meanwhile == Another { 2 } else { 1 };
            assert_eq!(admin.head().await.sequence, before + entries, "{what}");
            let log = again.engine.community().unwrap();
            assert_eq!(log.head_sequence, before + entries, "{what}");
            let seconds = if meanwhile == TheSame { 9 } else { 5 };
            assert_eq!(log.channels[&general].slowmode_seconds, seconds, "{what}");
            let told = |e: &Event| matches!(e, Event::ChangeLost { .. });
            assert_eq!(
                again.events.iter().any(told),
                meanwhile == TheSame,
                "{what}"
            );
            assert_eq!(again.engine.changes_waiting(), 0, "{what}");
        }
    }
}

/// A forum of `owner`'s, ready for them.
async fn forum_of(owner: &mut Peer, name: &str, known: &[u64]) -> u64 {
    assert!(owner.engine.change(
        Change::CreateChannel(pb::CreateChannel {
            name: name.into(),
            forum: true,
            ..Default::default()
        }),
        now_ms(),
    ));
    let ready = owner
        .until(|e| matches!(e, Event::ChannelReady { channel } if !known.contains(channel)))
        .await;
    let Event::ChannelReady { channel } = ready else {
        unreachable!()
    };
    channel
}

/// A state names a post of its own forum channel: one sealed elsewhere is
/// never taken for it.
#[tokio::test]
async fn a_state_of_another_channels_post_is_ignored() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let ideas = forum_of(&mut owner_peer, "ideas", &[general]).await;
    let other = forum_of(&mut owner_peer, "other", &[general, ideas]).await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(general)).await;
    alongside(&mut owner_peer, alice_peer.ready(ideas)).await;
    alongside(&mut owner_peer, alice_peer.ready(other)).await;
    owner_peer
        .engine
        .send_placed(ideas, None, "Dark mode", "please", vec![], now_ms());
    let post = alongside(&mut owner_peer, alice_peer.text(ideas, "please")).await;
    let state = |target: &Text| pb::Content {
        kind: Some(pb::content::Kind::PostState(pb::PostState {
            target: target.id,
            target_ref: target.reference.to_vec(),
            closed: true,
            solved: false,
        })),
    };
    let stated = |e: &Event| matches!(e, Event::Message(m) if matches!(m.kind, rich::Kind::PostState { .. }));

    // Outside a forum there is no post to close.
    owner_peer
        .engine
        .send_content(general, state(&post), None, now_ms());
    owner_peer.engine.send_text(general, "after", now_ms());
    alongside(&mut owner_peer, alice_peer.text(general, "after")).await;
    assert!(!alice_peer.events.iter().any(stated));

    // In another forum it arrives as that channel's, and so names no post
    // there.
    owner_peer
        .engine
        .send_content(other, state(&post), None, now_ms());
    let heard = alongside(&mut owner_peer, alice_peer.until(stated)).await;
    let Event::Message(heard) = heard else {
        unreachable!()
    };
    assert_eq!(heard.channel, other);

    // The real one goes in the post's thread, as what the list loads, and
    // says who moderates.
    owner_peer.engine.set_post_state(
        ideas,
        root_of(&post),
        post.reference,
        true,
        true,
        Default::default(),
        now_ms(),
    );
    let of_ideas = |e: &Event| matches!(e, Event::Message(m) if m.channel == ideas && matches!(m.kind, rich::Kind::PostState { .. }));
    let heard = alongside(&mut owner_peer, alice_peer.until(of_ideas)).await;
    let Event::Message(heard) = heard else {
        unreachable!()
    };
    assert_eq!(
        heard.kind,
        rich::Kind::PostState {
            target: post.id,
            closed: true,
            solved: true
        }
    );
    assert!(heard.by_moderator);
    let stored: bool = sqlx::query_scalar("SELECT headline FROM messages WHERE id = $1")
        .bind(heard.id as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert!(stored);
}

/// The names of a forum's tags are sealed: the server keeps their ids alone,
/// and members read them.
#[tokio::test]
async fn the_servers_log_holds_no_tag_name() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let ideas = forum_of(&mut owner_peer, "ideas", &[general]).await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(ideas)).await;
    let name = "tag-nobody-else-reads";
    assert!(owner_peer.engine.change(
        Change::EditChannel(pb::EditChannel {
            channel: ideas,
            tags: Some(pb::ForumTags {
                tags: vec![pb::ForumTag {
                    id: 7,
                    name: name.into(),
                    sealed_name: Default::default(),
                }],
            }),
            ..Default::default()
        }),
        now_ms(),
    ));
    let read = |peer: &Peer| {
        let community = peer.engine.shown_community()?;
        let tag = community.channels.get(&ideas)?.tags.first()?.clone();
        Some((tag.id, tag.name))
    };
    alongside(&mut owner_peer, async {
        while read(&alice_peer).is_none() {
            alice_peer.until(|e| *e == Event::CommunityChanged).await;
        }
    })
    .await;
    assert_eq!(read(&alice_peer), Some((7, name.to_owned())));
    let entries: Vec<Vec<u8>> = sqlx::query_scalar("SELECT entry FROM governance_log")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert!(!entries.is_empty());
    let holds = |entry: &Vec<u8>| entry.windows(name.len()).any(|w| w == name.as_bytes());
    assert!(!entries.iter().any(holds));
}

/// A post's tags travel sealed in it, and an edit says whether it changes
/// them.
#[tokio::test]
async fn an_edit_says_whether_it_changes_a_posts_tags() {
    let (server, _owner, mut owner_peer, general) = set_up().await;
    let ideas = forum_of(&mut owner_peer, "ideas", &[general]).await;
    let alice = Person::new();
    let mut alice_peer = Peer::of(&server, &alice, joining()).await;
    alongside(&mut owner_peer, alice_peer.ready(ideas)).await;
    owner_peer.engine.send_content(
        ideas,
        pb::Content {
            kind: Some(pb::content::Kind::Text(pb::Text {
                body: "please".into(),
                title: "Dark mode".into(),
                tags: vec![2, 7],
                ..Default::default()
            })),
        },
        None,
        now_ms(),
    );
    let post = alongside(&mut owner_peer, alice_peer.text(ideas, "please")).await;
    assert_eq!(post.tags, Some(vec![2, 7]));
    let edited =
        |e: &Event| matches!(e, Event::Message(m) if matches!(m.kind, rich::Kind::Edit { .. }));
    for tags in [None, Some(pb::PostTags { ids: Vec::new() })] {
        let named = tags.as_ref().map(|t| t.ids.clone());
        owner_peer.engine.send_content(
            ideas,
            pb::Content {
                kind: Some(pb::content::Kind::Edit(pb::Edit {
                    target: post.id,
                    target_ref: post.reference.to_vec(),
                    body: "please".into(),
                    tags,
                    ..Default::default()
                })),
            },
            Some(root_of(&post)),
            now_ms(),
        );
        let heard = alongside(&mut owner_peer, alice_peer.until(edited)).await;
        let Event::Message(heard) = heard else {
            unreachable!()
        };
        assert_eq!(heard.tags, named);
    }
}

// -- Libraries -----------------------------------------------------------------

/// The owner, in a library of their own making.
async fn with_library(most: u32) -> (TestServer, Person, Peer, u64, u64) {
    let (server, owner, mut owner_peer, general) =
        set_up_configured(|c| c.max_release_files = most).await;
    assert!(owner_peer.engine.change(
        Change::CreateChannel(pb::CreateChannel {
            name: "downloads".into(),
            library: true,
            ..Default::default()
        }),
        now_ms(),
    ));
    let ready = owner_peer
        .until(|e| matches!(e, Event::ChannelReady { channel } if *channel != general))
        .await;
    let Event::ChannelReady { channel: library } = ready else {
        unreachable!()
    };
    (server, owner, owner_peer, general, library)
}

fn text_of(text: pb::Text) -> pb::Content {
    pb::Content {
        kind: Some(pb::content::Kind::Text(text)),
    }
}

fn item_text(title: &str) -> pb::Content {
    text_of(pb::Text {
        title: title.into(),
        body: "what it is".into(),
        library_item: Some(pb::LibraryItem {
            kind: pb::LibraryKind::Releases.into(),
        }),
        ..Default::default()
    })
}

fn version_text(name: &str, files: pb::LibraryFiles) -> pb::Content {
    text_of(pb::Text {
        title: name.into(),
        body: format!("notes of {name}"),
        library_version: Some(pb::LibraryVersion {
            files: Some(files),
            ..Default::default()
        }),
        ..Default::default()
    })
}

fn inline(files: Vec<pb::LibraryFile>) -> pb::LibraryFiles {
    pb::LibraryFiles { files, list: None }
}

impl Peer {
    async fn library_item(&mut self, library: u64) -> Text {
        self.engine
            .send_content(library, item_text("Builds"), None, self.clock());
        self.text(library, "what it is").await
    }

    async fn opened_set(&mut self, library: u64, item: u64) -> Vec<u8> {
        let handle = self.engine.open_set(library, item, 0);
        let opened = self
            .until(|e| matches!(e, Event::SetOpened { handle: h, .. } if *h == handle))
            .await;
        let Event::SetOpened { set, .. } = opened else {
            unreachable!()
        };
        set
    }

    /// Uploads `bytes` into `set` under a key of its own, waiting out the
    /// server's rate of requests: the file as a list names it.
    async fn set_file(
        &mut self,
        server: &TestServer,
        library: u64,
        set: &[u8],
        list: bool,
        name: &str,
        bytes: &[u8],
    ) -> pb::LibraryFile {
        use moose_core::attachment;
        use sha2::{Digest as _, Sha256};
        let key = moose_server::random_bytes::<32>();
        let secret = moose_server::random_bytes::<32>();
        let sealed = attachment::seal(&key, bytes);
        let (blob, token) = loop {
            let handle = self.engine.create_upload(
                library,
                sealed.len() as u64,
                attachment::read_hash(&secret).to_vec(),
                Some(set.to_vec()),
                list,
                self.clock(),
            );
            let answer = self
                .until(|e| {
                    matches!(e,
                        Event::UploadReady { handle: h, .. }
                        | Event::UploadRefused { handle: h, .. } if *h == handle)
                })
                .await;
            match answer {
                Event::UploadReady { blob, token, .. } => break (blob, token),
                Event::UploadRefused { message, .. } if message.starts_with("Slow down") => {
                    self.run_for(Duration::from_millis(500)).await;
                }
                other => panic!("the upload was refused: {other:?}"),
            }
        };
        let put = reqwest::Client::new()
            .put(media_url(server, &blob))
            .bearer_auth(&token)
            .body(sealed)
            .send()
            .await
            .unwrap();
        assert_eq!(put.status().as_u16(), 204);
        pb::LibraryFile {
            file: Some(pb::Attachment {
                blob,
                read_secret: secret.to_vec(),
                key: key.to_vec(),
                name: name.into(),
                r#type: "application/octet-stream".into(),
                size: bytes.len() as u64,
                ..Default::default()
            }),
            sha256: Sha256::digest(bytes).to_vec(),
        }
    }

    fn publish(&mut self, library: u64, item: &Text, set: Vec<u8>, content: pb::Content) {
        let sending = moose_client::Sending {
            thread: Some(root_of(item)),
            set: Some(set),
            ..moose_client::Sending::new(content)
        };
        let now = self.clock();
        self.engine.send(library, sending, now);
    }

    /// Publishes a version of `item` with one file of each name in `names`.
    async fn release(
        &mut self,
        server: &TestServer,
        library: u64,
        item: &Text,
        version: &str,
        names: &[String],
    ) -> (Text, Vec<pb::LibraryFile>) {
        let set = self.opened_set(library, item.id).await;
        let mut files = Vec::new();
        for name in names {
            let bytes = format!("the bytes of {name}");
            let file = self
                .set_file(server, library, &set, false, name, bytes.as_bytes())
                .await;
            files.push(file);
        }
        self.publish(
            library,
            item,
            set,
            version_text(version, inline(files.clone())),
        );
        let sent = self.text(library, &format!("notes of {version}")).await;
        (sent, files)
    }

    async fn failed_in(&mut self, library: u64) {
        self.until(|e| matches!(e, Event::Failed { channel: Some(c), .. } if *c == library))
            .await;
    }
}

fn media_url(server: &TestServer, blob: &[u8]) -> String {
    let id: String = blob.iter().map(|b| format!("{b:02x}")).collect();
    format!("http://{}/v1/media/{id}", server.addr)
}

/// A file's sealed bytes as the server gives them to who has its read secret.
async fn fetched(server: &TestServer, file: &pb::Attachment) -> Vec<u8> {
    use base64::Engine as _;
    let secret = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&file.read_secret);
    let got = reqwest::Client::new()
        .get(media_url(server, &file.blob))
        .header("moose-pass", read_pass(server).await)
        .bearer_auth(secret)
        .send()
        .await
        .unwrap();
    assert_eq!(got.status().as_u16(), 200);
    got.bytes().await.unwrap().to_vec()
}

fn files_of(version: &Text) -> &moose_client::library::Files {
    match &version.library {
        Some(moose_client::library::Library::Version { files, .. }) => files,
        other => panic!("no version: {other:?}"),
    }
}

async fn messages_in(server: &TestServer, channel: u64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE channel = $1 AND NOT control")
        .bind(channel as i64)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_release_of_25_files_is_one_message_and_reaches_a_member_whole() {
    let (server, owner, owner_peer, general, library) = with_library(100).await;
    let (server, _owner, mut owner_peer, mut bob_peer, _) =
        bob_joins(server, owner, owner_peer, general).await;
    alongside(&mut owner_peer, bob_peer.ready(library)).await;
    let item = owner_peer.library_item(library).await;
    let names: Vec<String> = (1..=25).map(|i| format!("build-{i}.bin")).collect();
    let (_, files) = owner_peer
        .release(&server, library, &item, "1.0", &names)
        .await;
    assert_eq!(messages_in(&server, library).await, 2);
    let got = alongside(&mut owner_peer, bob_peer.text(library, "notes of 1.0")).await;
    assert_eq!(got.title, "1.0");
    assert_eq!(files_of(&got).files, files);
    let last = files_of(&got).files[24].file.clone().unwrap();
    let key: [u8; 32] = last.key.as_slice().try_into().unwrap();
    let opened = moose_core::attachment::open(&key, &fetched(&server, &last).await).unwrap();
    assert_eq!(opened, b"the bytes of build-25.bin");
}

#[tokio::test]
async fn a_release_of_400_long_names_goes_with_a_list_of_its_own() {
    let (server, owner, owner_peer, general, library) = with_library(500).await;
    let (server, _owner, mut owner_peer, mut bob_peer, _) =
        bob_joins(server, owner, owner_peer, general).await;
    alongside(&mut owner_peer, bob_peer.ready(library)).await;
    let item = owner_peer.library_item(library).await;
    let set = owner_peer.opened_set(library, item.id).await;
    let mut files = Vec::new();
    for i in 0..400 {
        let name = format!("{i:03}-{}.bin", "long".repeat(40));
        let file = owner_peer
            .set_file(&server, library, &set, false, &name, b"x")
            .await;
        files.push(file);
    }
    let bytes = moose_client::library::write_list(files.clone());
    assert!(bytes.len() > moose_client::library::MAX_INLINE_LIST);
    // Too long for the message, and refused as that.
    owner_peer.publish(
        library,
        &item,
        set.clone(),
        version_text("1.0", inline(files.clone())),
    );
    owner_peer.failed_in(library).await;
    let list = owner_peer
        .set_file(&server, library, &set, true, "list", &bytes)
        .await
        .file
        .unwrap();
    let listed = pb::LibraryFiles {
        files: Vec::new(),
        list: Some(list),
    };
    owner_peer.publish(library, &item, set, version_text("1.0", listed));
    owner_peer.text(library, "notes of 1.0").await;
    let got = alongside(&mut owner_peer, bob_peer.text(library, "notes of 1.0")).await;
    let said = files_of(&got);
    assert!(said.files.is_empty() && !said.unopened);
    let list = said.list.clone().expect("a list of its own");
    let key: [u8; 32] = list.key.as_slice().try_into().unwrap();
    let opened = moose_core::attachment::open(&key, &fetched(&server, &list).await).unwrap();
    assert_eq!(
        moose_client::library::read_list(&opened),
        Some(files),
        "the list came back changed"
    );
}

#[tokio::test]
async fn a_list_altered_or_too_long_is_not_shown() {
    let (server, owner, owner_peer, general, library) = with_library(100).await;
    let (server, _owner, mut owner_peer, mut bob_peer, _) =
        bob_joins(server, owner, owner_peer, general).await;
    alongside(&mut owner_peer, bob_peer.ready(library)).await;
    let item = owner_peer.library_item(library).await;

    // One that says it is longer than a list can be isn't sent at all, and
    // one that is would not be read.
    let set = owner_peer.opened_set(library, item.id).await;
    owner_peer
        .set_file(&server, library, &set, false, "a.bin", b"a file")
        .await;
    let long = vec![0u8; moose_client::library::MAX_LIST + 1];
    assert_eq!(moose_client::library::read_list(&long), None);
    let mut list = owner_peer
        .set_file(&server, library, &set, true, "list", b"not a list")
        .await
        .file
        .unwrap();
    list.size = long.len() as u64;
    let listed = |list: &pb::Attachment| pb::LibraryFiles {
        files: Vec::new(),
        list: Some(list.clone()),
    };
    owner_peer.publish(
        library,
        &item,
        set.clone(),
        version_text("long", listed(&list)),
    );
    owner_peer.failed_in(library).await;

    // One whose bytes are no list, or don't open under its key, gives no
    // files to who reads it.
    list.size = 10;
    list.key = vec![9; 32];
    owner_peer.publish(library, &item, set, version_text("1.0", listed(&list)));
    owner_peer.text(library, "notes of 1.0").await;
    let got = alongside(&mut owner_peer, bob_peer.text(library, "notes of 1.0")).await;
    let list = files_of(&got).list.clone().expect("a list of its own");
    let sealed = fetched(&server, &list).await;
    assert!(moose_core::attachment::open(&[9; 32], &sealed).is_err());
    assert!(files_of(&got).files.is_empty());
}

#[tokio::test]
async fn a_library_refuses_chat_and_chat_refuses_versions() {
    let (server, _owner, mut owner_peer, general, library) = with_library(100).await;
    let item = owner_peer.library_item(library).await;
    assert!(matches!(
        item.library,
        Some(moose_client::library::Library::Item(
            pb::LibraryKind::Releases
        ))
    ));
    assert_eq!(item.title, "Builds");

    // Chat, an item with no title, and chat in an item's thread.
    owner_peer.engine.send_text(library, "hello", now_ms());
    owner_peer.failed_in(library).await;
    owner_peer
        .engine
        .send_content(library, item_text(""), None, now_ms());
    owner_peer.failed_in(library).await;
    owner_peer.engine.send_placed(
        library,
        Some(root_of(&item)),
        "",
        "a comment",
        vec![],
        now_ms(),
    );
    owner_peer.failed_in(library).await;
    let react = pb::Content {
        kind: Some(pb::content::Kind::Reaction(pb::Reaction {
            target: item.id,
            emoji: "👍".into(),
            target_ref: item.reference.to_vec(),
            ..Default::default()
        })),
    };
    owner_peer
        .engine
        .send_content(library, react, None, now_ms());
    owner_peer.failed_in(library).await;

    // A library's messages outside one.
    owner_peer
        .engine
        .send_content(general, item_text("Builds"), None, now_ms());
    owner_peer.failed_in(general).await;
    owner_peer.send(general, "still chat").await;
    assert_eq!(messages_in(&server, library).await, 1);
}

#[tokio::test]
async fn a_moderator_deletes_a_release_of_100_files_with_one_entry() {
    let (server, owner, owner_peer, general, library) = with_library(100).await;
    let (server, _owner, mut owner_peer, mut bob_peer, _) =
        bob_joins(server, owner, owner_peer, general).await;
    alongside(&mut owner_peer, bob_peer.ready(library)).await;
    let item = owner_peer.library_item(library).await;
    let names: Vec<String> = (1..=100).map(|i| format!("build-{i}.bin")).collect();
    let (version, _) = owner_peer
        .release(&server, library, &item, "1.0", &names)
        .await;
    alongside(&mut owner_peer, bob_peer.text(library, "notes of 1.0")).await;
    let head = owner_peer.engine.community().unwrap().head_sequence;
    assert!(owner_peer.engine.delete_as_moderator(
        library,
        version.id,
        Some(version.reference),
        now_ms(),
    ));
    let gone = Event::MessageDeleted {
        channel: library,
        id: version.id,
    };
    owner_peer.until(|e| *e == gone).await;
    alongside(&mut owner_peer, bob_peer.until(|e| *e == gone)).await;
    assert_eq!(
        owner_peer.engine.community().unwrap().head_sequence,
        head + 1
    );
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM messages WHERE id = $1 AND deleted_hash IS NULL")
            .bind(version.id as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert_eq!(left, 0);
}

/// Without being asked whether the server may know: it knows who publishes.
#[tokio::test]
async fn a_publisher_deletes_their_own_version_and_its_file() {
    let (server, owner, owner_peer, general, library) = with_library(100).await;
    let (server, _owner, mut owner_peer, mut bob_peer, _) =
        bob_joins(server, owner, owner_peer, general).await;
    alongside(&mut owner_peer, bob_peer.ready(library)).await;
    let item = owner_peer.library_item(library).await;
    let (version, _) = owner_peer
        .release(&server, library, &item, "1.0", &["a.bin".to_owned()])
        .await;
    alongside(&mut owner_peer, bob_peer.text(library, "notes of 1.0")).await;
    let named = [(version.id, version.reference)];
    let (thread, now) = (Some(root_of(&item)), owner_peer.clock());
    owner_peer
        .engine
        .delete_message(library, &named, thread, Signing::Never, now);
    owner_peer.until(|e| deletes(e, &version)).await;
    alongside(&mut owner_peer, bob_peer.until(|e| deletes(e, &version))).await;
    let hangs: i64 = sqlx::query_scalar("SELECT count(*) FROM blobs WHERE message IS NOT NULL")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(hangs, 0);
}

/// A version as large as one message takes: sent signed in, its report fits
/// what the server takes, and the moderator is shown it without its keys.
#[tokio::test]
async fn a_version_with_the_longest_list_is_reported_and_goes_when_deleted() {
    use moose_client::library::{MAX_INLINE_LIST, ReportedFile, ReportedNote, write_list};
    let (server, owner, owner_peer, general, library) = with_library(1_000).await;
    let (server, _owner, mut owner_peer, mut bob_peer, _) =
        bob_joins(server, owner, owner_peer, general).await;
    alongside(&mut owner_peer, bob_peer.ready(library)).await;
    let item = alongside(&mut owner_peer, bob_peer.library_item(library)).await;
    let set = alongside(&mut owner_peer, bob_peer.opened_set(library, item.id)).await;
    let up = alongside(
        &mut owner_peer,
        bob_peer.set_file(&server, library, &set, false, "a", b"x"),
    )
    .await;
    // The server reads no list, so one file up stands for all it names.
    let mut files = vec![up.clone()];
    loop {
        let mut next = up.clone();
        next.file.as_mut().unwrap().name = format!("{:03}{}", files.len(), "n".repeat(240));
        files.push(next);
        if write_list(files.clone()).len() > MAX_INLINE_LIST {
            files.pop();
            break;
        }
    }
    let notes = "é".repeat(4_000);
    bob_peer.publish(
        library,
        &item,
        set,
        text_of(pb::Text {
            title: "1.0".into(),
            body: notes.clone(),
            library_version: Some(pb::LibraryVersion {
                files: Some(inline(files.clone())),
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    let version = alongside(&mut bob_peer, owner_peer.text(library, &notes)).await;
    let signed_in: i32 =
        sqlx::query_scalar("SELECT coalesce(length(sender_device), 0) FROM messages WHERE id = $1")
            .bind(version.id as i64)
            .fetch_one(&server.pool)
            .await
            .unwrap();
    assert!(signed_in > 0);

    let now = owner_peer.clock();
    owner_peer
        .engine
        .report(library, version.id, pb::ReportReason::Harmful, "look", now);
    alongside(
        &mut bob_peer,
        owner_peer.until(|e| matches!(e, Event::Reported { .. })),
    )
    .await;
    let Event::Reports(reports) = owner_peer
        .until(|e| matches!(e, Event::Reports(r) if !r.is_empty()))
        .await
    else {
        unreachable!()
    };
    let [report] = reports.as_slice() else {
        panic!("{reports:?}");
    };
    let shown = report.reported.as_ref().expect("a message that checks out");
    assert_eq!(
        (shown.title.as_str(), shown.text.as_str()),
        ("1.0", &*notes)
    );
    let named = files
        .iter()
        .map(|f| ReportedFile {
            name: f.file.as_ref().unwrap().name.clone(),
            size: 1,
            sha256: f.sha256.clone(),
        })
        .collect();
    assert_eq!(
        shown.library,
        Some(ReportedNote::Version {
            item: item.id,
            number: 0,
            files: named,
            listed: false,
            state: Default::default(),
        })
    );

    assert!(owner_peer.engine.delete_as_moderator(
        library,
        version.id,
        Some(version.reference),
        now_ms(),
    ));
    let gone = Event::MessageDeleted {
        channel: library,
        id: version.id,
    };
    alongside(&mut owner_peer, bob_peer.until(|e| *e == gone)).await;
    let open: i64 = sqlx::query_scalar("SELECT count(*) FROM reports")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(open, 0);
}

#[tokio::test]
async fn a_member_who_joined_later_sees_the_newest_version_from_the_list() {
    let (server, _owner, mut owner_peer, general, library) = with_library(100).await;
    let item = owner_peer.library_item(library).await;
    let name = ["app.bin".to_owned()];
    owner_peer
        .release(&server, library, &item, "1.0", &name)
        .await;
    let (newest, files) = owner_peer
        .release(&server, library, &item, "2.0", &name)
        .await;

    let bob = Person::new();
    let mut bob_peer = Peer::of(&server, &bob, joining()).await;
    alongside(&mut owner_peer, bob_peer.ready(general)).await;
    alongside(&mut owner_peer, bob_peer.ready(library)).await;
    bob_peer.engine.load_posts(library, 0, true);
    alongside(&mut owner_peer, bob_peer.text(library, "what it is")).await;
    bob_peer.engine.load_headlines(library, vec![item.id]);
    let got = alongside(&mut owner_peer, bob_peer.text(library, "notes of 2.0")).await;
    assert_eq!((got.id, got.title.as_str()), (newest.id, "2.0"));
    assert_eq!(files_of(&got).files, files);
}
