//! Events to connected devices, and their fan-out between `moosed`
//! processes that serve one community, through Valkey.
//!
//! Every process publishes the events it creates and delivers those that
//! other processes publish to its own connections. Events every process
//! derives from a log itself (entries, `GroupBehind`) are not carried:
//! a process told that a space's log advanced reads the new entries from
//! the database and announces them as if they were submitted to it. A
//! conversation another process made is loaded from the database when a
//! client here first opens it. So an event for every space an identity
//! belongs to (a new identity document) goes as a notice that each
//! process delivers to the spaces it has loaded.
//!
//! Each process numbers what it publishes. A process that sees a gap in a
//! publisher's numbers, or loses its subscription, closes its connections;
//! their clients reconnect and catch up from the database, as a client
//! that falls behind does.
//!
//! Every process also publishes a numbered beat every 5 seconds. Its own
//! beat coming back shows that both its subscription and its publishing
//! work, and the process records in the database when it last did. After
//! 15 seconds without it the process is cut off: it renews its connections
//! to Valkey, and its own connections reconnect at once and every 25
//! seconds after to catch up from the database. While the database shows
//! another process still reaching Valkey, the cut-off one also turns new
//! connections away (and fails its health check), so its clients reconnect
//! to that one; when Valkey fails for every process, all keep serving.
//! Another's beat shows within 5 seconds whether that process's last
//! events were dropped; a process silent for 20 seconds without saying it
//! is leaving makes the others' connections reconnect, since what it last
//! published may be lost.
//!
//! A process starts while Valkey is unreachable, as one cut off, and
//! subscribes once it can.
//!
//! Presence spans processes through one set per process in Valkey, changed
//! only by a script, so the check whether another process holds an
//! identity and the announcement that follows happen as one step. One task
//! makes the changes in order, and every 5 seconds makes the set match the
//! process's connections, announcing what changed, so a set lost or left
//! stale by a failed or dropped call is repaired and members hear of it.
//! A process that stops refreshing its set for 15 seconds is dropped, and
//! the identities only it held go offline.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use moose_core::keys::PublicKey;
use moose_proto::Message as _;
use moose_proto::v1 as pb;
use redis::aio::ConnectionManager;
use tokio::sync::{broadcast, mpsc, watch};

use crate::hearing::Waiting;
use crate::upkeep::keep_running;
use crate::{App, Audience, Outgoing};

/// Every call to Valkey gets this long to answer.
const CALL_TIMEOUT: Duration = Duration::from_millis(500);
/// How often a process refreshes its presence set and catches up with the
/// log, which also bounds how stale its view of the log is while Valkey is
/// unreachable.
const BEAT: Duration = Duration::from_secs(5);
/// A process silent this long is taken as gone.
const PROCESS_TTL: Duration = Duration::from_secs(15);
/// The keys of an audience, while an event names them.
type Audienced = std::sync::Weak<std::collections::BTreeSet<PublicKey>>;

/// How many of them are looked through for those no event waits for any more.
const AUDIENCES: usize = 1024;
/// Events waiting to be published; past this a burst is dropped, which
/// the other processes see as a gap.
const PUBLISH_QUEUE: usize = 4096;
/// While cut off, connections here reconnect this often to catch up, so
/// they catch up within the 30 seconds the design allows.
const CUT_OFF_RESET: Duration = Duration::from_secs(25);

const KIND_EVENT: u8 = 1;
const KIND_LOG: u8 = 2;
const KIND_PRESENCE: u8 = 3;
const KIND_BEAT: u8 = 4;
/// An event about an identity, for the members of every space it belongs
/// to: identity (32 bytes), then the encoded `Event`.
const KIND_WHERE_MEMBER: u8 = 6;
/// Devices an identity removed: identity (32 bytes), then each device key
/// (32 bytes each).
const KIND_REVOKED: u8 = 7;
/// Devices a space dropped the key packages of, as their member joined it
/// again or after it left: space (8 bytes), identity (32 bytes), then each
/// device key (32 bytes each). A process that doesn't know it keeps their
/// connections.
const KIND_REJOINED: u8 = 8;
/// What a space holds of whether a member appears offline was stored
/// (status.rs): space (8 bytes), then identity (32 bytes) and whether they
/// are connected and shown (1 byte), or nothing for all of the space's.
const KIND_STATUS: u8 = 9;
/// Something for a phone's own line (push_line.rs): its token's hash (32
/// bytes), then the number of a newer line (16 bytes), or nothing.
const KIND_LINE: u8 = 10;
/// Before an identity, in the sets and the messages of the presence script:
/// its account is in use, not only connected.
const IN_USE: u8 = b'a';
/// Removals a connection may fall behind on before it checks its own
/// device against the stored document instead; or returns it may fall
/// behind on before it closes to catch up.
const REVOKED_QUEUE: usize = 256;
const HEADER: usize = 1 + 16 + 8;

/// How many events all who ask for room ([`Events::room`]) may send together
/// after one waited, and how often that one waits a millisecond at most: a
/// client that reads nothing holds nobody up for longer. Counted, as on a busy
/// machine that time can pass without the connections having had a turn.
const SENT_AT_ONCE: usize = 64;
const TURNS_FOR_ROOM: usize = 20;

/// Where this process's events go: to its own connections and, when it
/// shares the community with other processes, to theirs.
pub struct Events {
    local: broadcast::Sender<Arc<Outgoing>>,
    /// Events a connection here may fall behind by before it closes.
    capacity: usize,
    /// How many may be sent before [`Events::room`] waits again.
    free: tokio::sync::Mutex<usize>,
    /// Whom the last event went to, by its space, whether devices were named
    /// and how many: for as long as one of them waits.
    audiences: Mutex<HashMap<(u64, bool, usize), Audienced>>,
    waiting: Waiting,
    /// How spaces loaded in this process give text channels groups.
    group_mode: std::sync::OnceLock<moose_core::encryption::GroupMode>,
    /// Devices with a connection to this process that opened each space,
    /// counted per connection: who a `GroupBehind` here may rank.
    connected: std::sync::Mutex<
        std::collections::HashMap<u64, std::collections::HashMap<PublicKey, usize>>,
    >,
    /// Identities connected to this process that members aren't told of yet
    /// (presence.rs).
    withheld: std::sync::RwLock<std::collections::HashSet<PublicKey>>,
    /// The webhooks of the spaces loaded in this process, by their tokens.
    pub(crate) webhooks: crate::webhooks::ByToken,
    /// Whether conversations here are about to be told how far message numbers
    /// have gone (`moves::note_soon`).
    pub(crate) noting: std::sync::atomic::AtomicBool,
    /// Bumped when connections must reconnect to catch up.
    resets: watch::Sender<u64>,
    /// Counts the entries taken in here that may change who is in a space,
    /// where they are at home, or which servers keep it, and the spaces that
    /// came to be served here or no longer are.
    memberships: std::sync::atomic::AtomicU64,
    /// Devices removed from their identities, whose connections close.
    revoked: broadcast::Sender<Arc<Revoked>>,
    /// Devices whose connections close so that they publish key packages.
    rejoined: broadcast::Sender<Arc<Rejoined>>,
    shared: Option<Shared>,
}

/// Devices an identity's newest document removed, or an identity whose
/// account here ended.
#[derive(Debug)]
pub struct Revoked {
    pub identity: PublicKey,
    pub devices: Vec<PublicKey>,
    /// Every device of `identity`: its account here was suspended or
    /// deleted. Never sent between processes, as each hears it from the
    /// database (operator.rs).
    pub shut_out: bool,
}

impl Revoked {
    /// Whether this names `device` of `identity`. Only the identity's own
    /// documents revoke its devices, so another's naming a key ends nothing.
    pub fn names(&self, identity: &PublicKey, device: &PublicKey) -> bool {
        self.identity == *identity && self.devices.contains(device)
    }

    fn encode(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(32 * (1 + self.devices.len()));
        body.extend_from_slice(self.identity.as_bytes());
        for device in &self.devices {
            body.extend_from_slice(device.as_bytes());
        }
        body
    }

    fn decode(body: &[u8]) -> Option<Self> {
        let (identity, devices) = body.split_at_checked(32)?;
        if devices.len() % 32 != 0 {
            return None;
        }
        Some(Self {
            identity: PublicKey::from_bytes(identity).ok()?,
            devices: devices
                .chunks_exact(32)
                .map(PublicKey::from_bytes)
                .collect::<Result<_, _>>()
                .ok()?,
            shut_out: false,
        })
    }
}

/// Devices whose key packages a space dropped, as their member joined it
/// again from another device, or in the hourly sweep after it left. An app
/// publishes its packages as it connects, so each connects again to be
/// added to the space's groups.
#[derive(Debug)]
pub struct Rejoined {
    pub space: u64,
    pub identity: PublicKey,
    pub devices: Vec<PublicKey>,
}

impl Rejoined {
    /// Whether this names `device` of `identity`, in any space `opened`
    /// takes.
    pub fn names(
        &self,
        opened: impl Fn(&u64) -> bool,
        identity: &PublicKey,
        device: &PublicKey,
    ) -> bool {
        opened(&self.space) && self.identity == *identity && self.devices.contains(device)
    }

    fn encode(&self) -> Vec<u8> {
        let mut body = self.space.to_be_bytes().to_vec();
        body.extend_from_slice(self.identity.as_bytes());
        for device in &self.devices {
            body.extend_from_slice(device.as_bytes());
        }
        body
    }

    fn decode(body: &[u8]) -> Option<Self> {
        let (space, keys) = body.split_at_checked(8)?;
        let Revoked {
            identity, devices, ..
        } = Revoked::decode(keys)?;
        Some(Self {
            space: u64::from_be_bytes(space.try_into().ok()?),
            identity,
            devices,
        })
    }
}

struct Shared {
    process: [u8; 16],
    /// The next number, and the queue it is sent on: numbered and queued
    /// under one lock, so the queue holds numbers in order.
    queue: Mutex<(u64, mpsc::Sender<Vec<u8>>)>,
}

impl Events {
    /// Events that stay in this process.
    pub fn local(capacity: usize) -> Arc<Self> {
        Arc::new(Self::new(capacity, None))
    }

    fn new(capacity: usize, shared: Option<Shared>) -> Self {
        let (local, _) = broadcast::channel(capacity);
        let (resets, _) = watch::channel(0);
        let (revoked, _) = broadcast::channel(REVOKED_QUEUE);
        let (rejoined, _) = broadcast::channel(REVOKED_QUEUE);
        Self {
            local,
            capacity,
            free: Default::default(),
            audiences: Mutex::default(),
            waiting: Arc::default(),
            group_mode: std::sync::OnceLock::new(),
            connected: std::sync::Mutex::new(std::collections::HashMap::new()),
            withheld: std::sync::RwLock::default(),
            webhooks: crate::webhooks::ByToken::default(),
            noting: Default::default(),
            resets,
            memberships: std::sync::atomic::AtomicU64::new(0),
            revoked,
            rejoined,
            shared,
        }
    }

    /// A space's state here took in an entry that may change who is in it, or
    /// the space came or went.
    pub(crate) fn membership_changed(&self) {
        self.memberships
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn memberships(&self) -> u64 {
        self.memberships.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Sets how spaces loaded from now on give text channels groups; once,
    /// before any is loaded. Per channel when never set.
    pub fn set_group_mode(&self, mode: moose_core::encryption::GroupMode) {
        let _ = self.group_mode.set(mode);
    }

    pub fn group_mode(&self) -> moose_core::encryption::GroupMode {
        self.group_mode
            .get()
            .copied()
            .unwrap_or(moose_core::encryption::GroupMode::PerChannel)
    }

    /// A connection to this process opened `space` as `device`.
    pub fn device_opened(&self, space: u64, device: PublicKey) {
        let mut connected = self.connected.lock().expect("connected lock");
        *connected
            .entry(space)
            .or_default()
            .entry(device)
            .or_default() += 1;
    }

    /// A connection that opened `space` as `device` closed.
    pub fn device_closed(&self, space: u64, device: PublicKey) {
        let mut connected = self.connected.lock().expect("connected lock");
        if let Some(devices) = connected.get_mut(&space) {
            if let Some(count) = devices.get_mut(&device) {
                *count -= 1;
                if *count == 0 {
                    devices.remove(&device);
                }
            }
            if devices.is_empty() {
                connected.remove(&space);
            }
        }
    }

    /// Whether a connection to this process has `space` open as `device`.
    pub fn is_connected(&self, space: u64, device: &PublicKey) -> bool {
        self.connected
            .lock()
            .expect("connected lock")
            .get(&space)
            .is_some_and(|d| d.contains_key(device))
    }

    /// Notes whether members aren't told yet that `identity` is connected.
    pub(crate) fn withhold(&self, identity: PublicKey, withheld: bool) {
        let mut all = self.withheld.write().expect("withheld lock");
        if withheld {
            all.insert(identity);
        } else {
            all.remove(&identity);
        }
    }

    pub(crate) fn withheld(&self, identity: &PublicKey) -> bool {
        let all = self.withheld.read().expect("withheld lock");
        all.contains(identity)
    }

    /// Tells the other processes that `identity`'s was stored in `space`,
    /// and whether members there are shown them `here`.
    pub(crate) fn status_stored(&self, space: u64, identity: &PublicKey, here: bool) {
        if let Some(shared) = &self.shared {
            shared.publish(KIND_STATUS, &status_notice(space, Some((identity, here))));
        }
    }

    /// As [`Self::status_stored`], for everyone in `space`.
    pub(crate) fn statuses_stored(&self, space: u64) {
        if let Some(shared) = &self.shared {
            shared.publish(KIND_STATUS, &status_notice(space, None));
        }
    }

    /// Tells the other processes `news` for a phone's line.
    pub(crate) fn line(&self, line: &crate::push_line::Line, news: crate::push_line::News) {
        if let Some(shared) = &self.shared {
            shared.publish(KIND_LINE, &news.encode(line));
        }
    }

    /// The number the next message to other processes gets; 0 without any.
    fn next_number(&self) -> u64 {
        let shared = self.shared.as_ref();
        shared.map_or(0, |s| s.queue.lock().expect("publish queue lock").0)
    }

    /// Whether other processes serve this community too.
    pub fn is_shared(&self) -> bool {
        self.shared.is_some()
    }

    /// To the event's audience wherever they are connected.
    pub fn send(&self, out: Arc<Outgoing>) {
        if let Some(shared) = &self.shared {
            shared.publish(KIND_EVENT, &encode_event(&out));
        }
        self.send_here(out);
    }

    /// To the event's audience connected to this process: for events every
    /// process derives itself, from the log.
    pub fn send_here(&self, mut out: Arc<Outgoing>) {
        if let Some(out) = Arc::get_mut(&mut out) {
            self.share_audience(out);
        }
        // No receiver is no one to tell.
        let _ = self.local.send(out);
    }

    /// For whoever sends one event for each of many spaces, before each: waits
    /// while so many are on their way that connections here would fall behind
    /// and close. All who send so wait in one line and share what is free, as
    /// after a restart, when many people in many spaces come at once.
    pub(crate) async fn room(&self) {
        let mut free = self.free.lock().await;
        if self.local.len() < self.capacity / 2 {
            return;
        }
        if *free > 0 {
            *free -= 1;
            return;
        }
        for _ in 0..TURNS_FOR_ROOM {
            if self.local.len() <= self.capacity / 4 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        *free = SENT_AT_ONCE;
    }

    /// Has `out` name its audience in the memory an earlier event does that
    /// still waits: each of thousands who sign in at once is told of to
    /// thousands.
    fn share_audience(&self, out: &mut Outgoing) {
        let of_devices = matches!(out.audience, Audience::Devices(_));
        let keys = out.audience.keys_mut();
        let mut audiences = self.audiences.lock().expect("audiences lock");
        if audiences.len() >= AUDIENCES {
            audiences.retain(|_, waiting| waiting.strong_count() > 0);
        }
        if audiences.len() >= AUDIENCES {
            audiences.clear();
        }
        let last = audiences
            .entry((out.space, of_devices, keys.len()))
            .or_default();
        match last.upgrade() {
            Some(same) if same == *keys => *keys = same,
            _ => *last = Arc::downgrade(keys),
        }
    }

    /// Asks the other processes to send `event` to the members, connected
    /// to them, of each space `identity` belongs to.
    pub fn send_where_member(&self, identity: PublicKey, event: &pb::event::Event) {
        if let Some(shared) = &self.shared {
            let mut body = identity.as_bytes().to_vec();
            pb::Event {
                event: Some(event.clone()),
            }
            .encode(&mut body)
            .expect("a Vec grows to fit");
            shared.publish(KIND_WHERE_MEMBER, &body);
        }
    }

    /// Tells the other processes that this one stored entries in a
    /// space's log, or deleted the space.
    pub fn log_advanced(&self, space: u64) {
        if let Some(shared) = &self.shared {
            shared.publish(KIND_LOG, &space.to_be_bytes());
        }
    }

    /// Shows the other processes that this one is alive and what it last
    /// published.
    fn beat(&self) {
        if let Some(shared) = &self.shared {
            shared.publish(KIND_BEAT, &[]);
        }
    }

    /// Closes the connections of `devices`, removed from `identity`, in
    /// every process.
    pub fn devices_revoked(&self, identity: PublicKey, devices: Vec<PublicKey>) {
        if devices.is_empty() {
            return;
        }
        let revoked = Arc::new(Revoked {
            identity,
            devices,
            shut_out: false,
        });
        if let Some(shared) = &self.shared {
            shared.publish(KIND_REVOKED, &revoked.encode());
        }
        self.revoked_here(revoked);
    }

    /// Closes every connection of `identity` to this process.
    pub fn shut_out(&self, identity: PublicKey) {
        self.revoked_here(Arc::new(Revoked {
            identity,
            devices: Vec::new(),
            shut_out: true,
        }));
    }

    fn revoked_here(&self, revoked: Arc<Revoked>) {
        // No receiver is no connection to close.
        let _ = self.revoked.send(revoked);
    }

    /// Removals from now on, for a connection to close itself on.
    pub fn revocations(&self) -> broadcast::Receiver<Arc<Revoked>> {
        self.revoked.subscribe()
    }

    /// Closes the connections that have `space` open of `devices`, whose
    /// key packages there were dropped as `identity` joined it again or after
    /// it left, in every process.
    pub fn devices_rejoined(&self, space: u64, identity: PublicKey, devices: Vec<PublicKey>) {
        if devices.is_empty() {
            return;
        }
        let rejoined = Arc::new(Rejoined {
            space,
            identity,
            devices,
        });
        if let Some(shared) = &self.shared {
            shared.publish(KIND_REJOINED, &rejoined.encode());
        }
        self.rejoined_here(rejoined);
    }

    fn rejoined_here(&self, rejoined: Arc<Rejoined>) {
        // No receiver is no connection to close.
        let _ = self.rejoined.send(rejoined);
    }

    /// Returns from now on, for a connection to close itself on.
    pub fn returns(&self) -> broadcast::Receiver<Arc<Rejoined>> {
        self.rejoined.subscribe()
    }

    pub(crate) fn subscribe(&self) -> (broadcast::Receiver<Arc<Outgoing>>, Waiting) {
        (self.local.subscribe(), self.waiting.clone())
    }

    /// Changes when every connection here must reconnect and catch up.
    pub fn resets(&self) -> watch::Receiver<u64> {
        self.resets.subscribe()
    }

    /// Closes every connection to this process, whose clients then sign in
    /// again.
    pub(crate) fn reset(&self) {
        self.resets.send_modify(|n| *n += 1);
    }
}

impl Shared {
    fn publish(&self, kind: u8, body: &[u8]) {
        let mut queue = self.queue.lock().expect("publish queue lock");
        let number = queue.0;
        queue.0 += 1;
        let mut message = Vec::with_capacity(HEADER + body.len());
        message.push(kind);
        message.extend_from_slice(&self.process);
        message.extend_from_slice(&number.to_be_bytes());
        message.extend_from_slice(body);
        if queue.1.try_send(message).is_err() {
            // The number is spent, so other processes see the gap and their
            // clients catch up from the database.
            tracing::error!(
                number,
                "fan-out queue full or closed: an event was dropped; Valkey is slow or unreachable"
            );
        }
    }
}

fn encode_event(out: &Outgoing) -> Vec<u8> {
    if !out.each.is_empty() {
        let mut body = vec![2];
        body.extend_from_slice(&out.space.to_be_bytes());
        for (device, frame) in &out.each {
            body.extend_from_slice(device.as_bytes());
            body.extend_from_slice(&(frame.len() as u32).to_be_bytes());
            body.extend_from_slice(frame);
        }
        return body;
    }
    let (kind, keys) = match &out.audience {
        Audience::Members(keys) => (0u8, keys),
        Audience::Devices(keys) => (1u8, keys),
    };
    let mut body = Vec::with_capacity(5 + keys.len() * 32 + out.frame.len());
    body.push(kind);
    body.extend_from_slice(&(keys.len() as u32).to_be_bytes());
    for key in keys.iter() {
        body.extend_from_slice(key.as_bytes());
    }
    body.extend_from_slice(&out.frame);
    body
}

fn decode_event(body: &[u8]) -> Option<Arc<Outgoing>> {
    let (&kind, rest) = body.split_first()?;
    if kind == 2 {
        let (space, mut rest) = rest.split_first_chunk::<8>()?;
        let mut each = std::collections::BTreeMap::new();
        while !rest.is_empty() {
            let (device, after) = rest.split_first_chunk::<32>()?;
            let (length, after) = after.split_first_chunk::<4>()?;
            let (frame, after) = after.split_at_checked(u32::from_be_bytes(*length) as usize)?;
            let frame = axum::body::Bytes::copy_from_slice(frame);
            each.insert(PublicKey::from_bytes(device).ok()?, frame);
            rest = after;
        }
        return Some(Outgoing::of_each(u64::from_be_bytes(*space), each));
    }
    let count = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let rest = &rest[4..];
    let keys_len = count.checked_mul(32)?;
    let (keys, frame) = (rest.get(..keys_len)?, rest.get(keys_len..)?);
    let keys = keys
        .chunks_exact(32)
        .map(PublicKey::from_bytes)
        .collect::<Result<_, _>>()
        .ok()?;
    let audience = match kind {
        0 => Audience::Members(Arc::new(keys)),
        1 => Audience::Devices(Arc::new(keys)),
        _ => return None,
    };
    let decoded = pb::ServerFrame::decode(frame).ok()?;
    let event = match decoded.frame? {
        pb::server_frame::Frame::Event(event) => event,
        _ => return None,
    };
    Some(Arc::new(Outgoing {
        space: decoded.space,
        event,
        audience,
        frame: axum::body::Bytes::copy_from_slice(frame),
        each: Default::default(),
        weighed: Default::default(),
    }))
}

/// One bus message, as read.
#[derive(Debug, PartialEq, Eq)]
struct Received<'a> {
    kind: u8,
    publisher: [u8; 16],
    /// 0 for messages no process numbers (presence, from the script).
    number: u64,
    body: &'a [u8],
}

fn parse(message: &[u8]) -> Option<Received<'_>> {
    let header = message.get(..HEADER)?;
    Some(Received {
        kind: header[0],
        publisher: header[1..17].try_into().ok()?,
        number: u64::from_be_bytes(header[17..25].try_into().ok()?),
        body: &message[HEADER..],
    })
}

/// The connection to Valkey, for processes that share a community.
pub struct Bus {
    client: redis::Client,
    /// Replaced when this process's own beat stops coming back, since a
    /// connection that stops answering is never replaced otherwise.
    calls: Mutex<ConnectionManager>,
    /// Key and channel names start with this, so communities may share one
    /// Valkey: `moose:{domain}:{database}:`.
    prefix: String,
    process: [u8; 16],
    process_name: String,
    health: Mutex<Health>,
    /// Presence changes in the order they happened, made by one task.
    presence_queue: mpsc::Sender<PresenceChange>,
    presence_changes: Mutex<Option<mpsc::Receiver<PresenceChange>>>,
    /// The number of the last message published, or given up.
    published: watch::Sender<u64>,
    outbox: Mutex<Option<mpsc::Receiver<Vec<u8>>>>,
    /// Made before the process serves anyone, so no event published after
    /// its connections open is missed.
    subscription: Mutex<Option<redis::aio::PubSub>>,
}

/// What this process last heard through Valkey.
struct Health {
    /// Its own beat last came back: until it does again, nothing it
    /// publishes reaches other processes either.
    own_beat: tokio::time::Instant,
    /// Whether, by the database, another process's own beat came back
    /// within the last 15 seconds: read while this one is cut off.
    others_live: bool,
    /// Connections here were last told to reconnect and catch up.
    reset: tokio::time::Instant,
    /// Stopping: no more beats, nor records of them.
    leaving: bool,
}

/// Each process records in `server_settings`, under this name and its own,
/// when its own beat last came back (Unix milliseconds, big-endian, by the
/// database's clock): evidence outside Valkey of which processes reach it.
const BEAT_SETTING: &str = "bus_beat:";

/// Presence changes waiting for Valkey; past this they are dropped and the
/// next beat repairs the set.
const PRESENCE_QUEUE: usize = 256;
const KIND_LEAVE: u8 = 5;
/// How much longer than a process's lifetime others wait before taking its
/// silence as lost events: past the 1-second check by which a cut-off
/// process sends its clients away, and their reconnecting.
const SILENT_GRACE: Duration = Duration::from_secs(5);

const PRESENCE_SCRIPT: &str = r#"
-- ARGV: operation, key prefix, this process, process lifetime in ms, then
-- the operation's arguments.
local op, prefix, me, ttl = ARGV[1], ARGV[2], ARGV[3], tonumber(ARGV[4])
local t = redis.call('TIME')
local now = tonumber(t[1]) * 1000 + math.floor(tonumber(t[2]) / 1000)
local processes = prefix .. 'processes'
local function set(p) return prefix .. 'presence:' .. p end
local function live() return redis.call('ZRANGEBYSCORE', processes, now - ttl, '+inf') end
local function held(id, except)
  for _, p in ipairs(live()) do
    if p ~= except and redis.call('SISMEMBER', set(p), id) == 1 then return true end
  end
  return false
end
local function announce(id, online)
  redis.call('PUBLISH', prefix .. 'events',
    string.char(3) .. string.rep('\0', 24) .. id .. (online and '\1' or '\0'))
end
if op == 'list' then
  local keys = {}
  for _, p in ipairs(live()) do keys[#keys + 1] = set(p) end
  if #keys == 0 then return {} end
  return redis.call('SUNION', unpack(keys))
end
if op == 'held' then return held(ARGV[5], nil) and 1 or 0 end
redis.call('ZADD', processes, now, me)
if op == 'open' then
  local id = ARGV[5]
  local elsewhere = held(id, me)
  if redis.call('SADD', set(me), id) == 1 and not elsewhere then announce(id, true) end
elseif op == 'close' then
  local id = ARGV[5]
  if redis.call('SREM', set(me), id) == 1 and not held(id, nil) then announce(id, false) end
elseif op == 'beat' then
  local here = {}
  for i = 5, #ARGV do here[ARGV[i]] = true end
  for _, id in ipairs(redis.call('SMEMBERS', set(me))) do
    if not here[id] then
      redis.call('SREM', set(me), id)
      if not held(id, nil) then announce(id, false) end
    end
  end
  for i = 5, #ARGV do
    local id = ARGV[i]
    local elsewhere = held(id, me)
    if redis.call('SADD', set(me), id) == 1 and not elsewhere then announce(id, true) end
  end
  for _, p in ipairs(redis.call('ZRANGEBYSCORE', processes, '-inf', '(' .. (now - ttl))) do
    local ids = redis.call('SMEMBERS', set(p))
    redis.call('DEL', set(p))
    redis.call('ZREM', processes, p)
    for _, id in ipairs(ids) do
      if not held(id, nil) then announce(id, false) end
    end
  end
end
return {}
"#;

#[derive(Clone, Copy, Debug)]
enum PresenceOp {
    Open,
    Close,
}

struct PresenceChange {
    op: PresenceOp,
    /// An identity, after [`IN_USE`] where it is about that.
    of: Vec<u8>,
    /// Made once every message numbered below this is published: others
    /// know by then who appears offline.
    after: u64,
}

fn in_use(identity: &PublicKey) -> Vec<u8> {
    [&[IN_USE], identity.as_bytes().as_slice()].concat()
}

fn manager_config() -> redis::aio::ConnectionManagerConfig {
    redis::aio::ConnectionManagerConfig::new()
        .set_connection_timeout(Some(CALL_TIMEOUT))
        .set_response_timeout(Some(CALL_TIMEOUT))
}

impl Bus {
    /// Connects to Valkey at `url`, naming every key and channel with
    /// `prefix`, and makes the events that go through it.
    pub async fn connect(
        url: &str,
        prefix: String,
        capacity: usize,
    ) -> Result<(Arc<Self>, Arc<Events>), redis::RedisError> {
        let client = redis::Client::open(url)?;
        // Connects on first use, so the process starts while Valkey is
        // unreachable.
        let calls = ConnectionManager::new_lazy_with_config(client.clone(), manager_config())?;
        let channel = format!("{prefix}events");
        let subscription = match subscribe(&client, &channel).await {
            Ok(subscription) => Some(subscription),
            Err(e) => {
                tracing::error!(error = %e, "Valkey unreachable at start; serving, and subscribing once it answers");
                None
            }
        };
        let process: [u8; 16] = crate::random_bytes();
        let (tx, rx) = mpsc::channel(PUBLISH_QUEUE);
        let (presence_queue, presence_changes) = mpsc::channel(PRESENCE_QUEUE);
        let events = Events::new(
            capacity,
            Some(Shared {
                process,
                queue: Mutex::new((1, tx)),
            }),
        );
        let now = tokio::time::Instant::now();
        // Unsubscribed, the process starts cut off, refusing until the
        // database shows no other process reaches Valkey.
        let started_cut_off = subscription.is_none();
        let bus = Self {
            client,
            calls: Mutex::new(calls),
            prefix,
            process,
            process_name: process.iter().map(|b| format!("{b:02x}")).collect(),
            health: Mutex::new(Health {
                own_beat: if started_cut_off {
                    now.checked_sub(PROCESS_TTL + BEAT).unwrap_or(now)
                } else {
                    now
                },
                others_live: started_cut_off,
                reset: now,
                leaving: false,
            }),
            presence_queue,
            presence_changes: Mutex::new(Some(presence_changes)),
            published: watch::channel(0).0,
            outbox: Mutex::new(Some(rx)),
            subscription: Mutex::new(subscription),
        };
        Ok((Arc::new(bus), Arc::new(events)))
    }

    /// The key `name` has in Valkey for this community.
    pub(crate) fn key(&self, name: &str) -> String {
        format!("{}{name}", self.prefix)
    }

    fn channel(&self) -> String {
        format!("{}events", self.prefix)
    }

    fn calls(&self) -> ConnectionManager {
        self.calls.lock().expect("calls lock").clone()
    }

    /// A fresh connection for calls, replacing one that may have stopped
    /// answering without failing.
    async fn renew_calls(&self) {
        let made = ConnectionManager::new_with_config(self.client.clone(), manager_config());
        match tokio::time::timeout(CALL_TIMEOUT * 4, made).await {
            Ok(Ok(calls)) => *self.calls.lock().expect("calls lock") = calls,
            Ok(Err(e)) => tracing::warn!(error = %e, "reconnecting to Valkey failed; retrying"),
            Err(_) => tracing::warn!("reconnecting to Valkey timed out; retrying"),
        }
    }

    /// Whether this process's own beat has stopped coming back, so what it
    /// publishes may reach no one.
    pub fn cut_off(&self) -> bool {
        self.health.lock().expect("health lock").own_beat.elapsed() > PROCESS_TTL
    }

    /// Whether this process should turn new connections away: it is cut
    /// off while, by the database, another process still reaches Valkey,
    /// so its clients can be served there instead. When Valkey fails for
    /// every process, or this one is alone, it keeps serving and its
    /// clients catch up every 25 seconds.
    pub fn refusing(&self) -> bool {
        let health = self.health.lock().expect("health lock");
        health.own_beat.elapsed() > PROCESS_TTL && health.others_live
    }

    fn setting_name(&self) -> String {
        format!("{BEAT_SETTING}{}", self.process_name)
    }

    fn script(&self, op: &str) -> redis::ScriptInvocation<'static> {
        static SCRIPT: std::sync::LazyLock<redis::Script> =
            std::sync::LazyLock::new(|| redis::Script::new(PRESENCE_SCRIPT));
        let mut call = SCRIPT.prepare_invoke();
        call.arg(op)
            .arg(&self.prefix)
            .arg(&self.process_name)
            .arg(PROCESS_TTL.as_millis() as u64);
        call
    }

    pub(crate) async fn run_script<T: redis::FromRedisValue>(
        &self,
        call: redis::ScriptInvocation<'_>,
    ) -> Result<T, String> {
        let mut calls = self.calls();
        match tokio::time::timeout(CALL_TIMEOUT, call.invoke_async(&mut calls)).await {
            Ok(result) => result.map_err(|e| e.to_string()),
            Err(_) => Err("no answer in time".into()),
        }
    }

    /// Queues the record that this process holds `of` from now (`Open`) or
    /// no longer (`Close`).
    fn presence(&self, app: &App, op: PresenceOp, of: Vec<u8>) {
        let after = app.events.next_number();
        let change = PresenceChange { op, of, after };
        if let Err(e) = self.presence_queue.try_send(change) {
            tracing::warn!(error = %e, "presence change not queued; the next beat repairs it within 5 seconds");
        }
    }

    /// Waits until every message numbered below `number` is published, for
    /// as long as publishing one may take.
    async fn published_before(&self, number: u64) {
        let mut published = self.published.subscribe();
        let all = published.wait_for(|last| last + 1 >= number);
        let _ = tokio::time::timeout(CALL_TIMEOUT * 2, all).await;
    }

    /// Makes one presence change: members hear of it if no other process
    /// holds the identity.
    async fn change_presence(&self, change: PresenceChange) {
        self.published_before(change.after).await;
        let mut call = self.script(match change.op {
            PresenceOp::Open => "open",
            PresenceOp::Close => "close",
        });
        call.arg(change.of);
        if let Err(error) = self.run_script::<()>(call).await {
            tracing::warn!(%error, "presence change not shared; the next beat repairs it within 5 seconds");
        }
    }

    /// Identities connected to any live process.
    async fn online(&self) -> Result<Vec<PublicKey>, String> {
        let ids: Vec<Vec<u8>> = self.run_script(self.script("list")).await?;
        Ok(ids
            .iter()
            .filter_map(|id| PublicKey::from_bytes(id).ok())
            .collect())
    }

    /// Whether any live process holds `of`.
    async fn holds(&self, of: &[u8]) -> Result<bool, String> {
        let mut call = self.script("held");
        call.arg(of);
        self.run_script(call).await
    }

    /// Refreshes this process's liveness, makes its set match its
    /// connections, and drops processes that stopped refreshing theirs.
    async fn refresh_presence(&self, app: &App) {
        let mut call = self.script("beat");
        for identity in shown_here(app) {
            call.arg(identity.as_bytes().as_slice());
        }
        for identity in crate::presence::in_use(app) {
            call.arg(in_use(&identity));
        }
        self.published_before(app.events.next_number()).await;
        if let Err(error) = self.run_script::<()>(call).await {
            tracing::warn!(%error, "presence refresh failed; retrying in 5 seconds");
        }
    }

    /// Tells connections here to reconnect and catch up.
    async fn reset(&self, app: &App) {
        self.health.lock().expect("health lock").reset = tokio::time::Instant::now();
        // Before anyone reconnects, and is told who is here.
        crate::status::read_all_again(app).await;
        app.events.reset();
        catch_up(app).await;
    }
}

/// Records a first connection to this process: across processes when they
/// share the community, without holding up the connection, else at once.
pub async fn connection_opened(app: &Arc<App>, identity: PublicKey) {
    match &app.bus {
        Some(bus) => bus.presence(app, PresenceOp::Open, identity.to_vec()),
        None => crate::presence::announce(app, identity, true).await,
    }
}

/// Records that `identity`'s account came into use on this process, or is
/// no longer: its devices hear of it where no other process says otherwise.
pub(crate) fn use_changed(app: &App, identity: PublicKey, used: bool) {
    let op = if used {
        PresenceOp::Open
    } else {
        PresenceOp::Close
    };
    match &app.bus {
        Some(bus) => bus.presence(app, op, in_use(&identity)),
        None => crate::presence::tell_use(app, identity, used),
    }
}

/// Whether the Valkey at `url` answers, for `moosed status`.
pub async fn ping(url: &str) -> Result<(), String> {
    let answer = async {
        let mut connection = redis::Client::open(url)?
            .get_multiplexed_async_connection()
            .await?;
        redis::cmd("PING").exec_async(&mut connection).await
    };
    match tokio::time::timeout(Duration::from_secs(5), answer).await {
        Ok(answer) => answer.map_err(|e| e.to_string()),
        Err(_) => Err("no answer within 5 seconds".into()),
    }
}

/// Records the last connection to this process closing.
pub async fn connection_closed(app: &Arc<App>, identity: PublicKey) {
    match &app.bus {
        Some(bus) => bus.presence(app, PresenceOp::Close, identity.to_vec()),
        None => crate::presence::announce(app, identity, false).await,
    }
}

/// Identities connected to this process, but those members aren't told of
/// yet.
fn shown_here(app: &App) -> Vec<PublicKey> {
    let all = app.presence.lock().expect("presence lock");
    let shown = all.iter().filter(|(_, here)| here.shown());
    shown.map(|(identity, _)| *identity).collect()
}

/// Identities with a connection open, but those members aren't told of
/// yet: to any process when they share the community. Falls back to this
/// process's own when Valkey can't answer.
pub async fn connected(app: &App) -> Vec<PublicKey> {
    let here = || shown_here(app);
    match &app.bus {
        Some(bus) => match bus.online().await {
            Ok(online) => online,
            Err(error) => {
                tracing::warn!(%error, "presence list from Valkey failed; answering with this process's connections only");
                here()
            }
        },
        None => here(),
    }
}

/// Whether [`connected`] names `identity`, without reading all it names.
pub(crate) async fn is_connected(app: &App, identity: &PublicKey) -> bool {
    if let Some(bus) = &app.bus {
        match bus.holds(identity.as_bytes()).await {
            Ok(held) => return held,
            Err(error) => {
                tracing::warn!(%error, "whether someone is connected couldn't be read from Valkey; answering for this process only");
            }
        }
    }
    let all = app.presence.lock().expect("presence lock");
    all.get(identity).is_some_and(|here| here.shown())
}

/// Whether `identity`'s account is in use on any process; on this one where
/// Valkey can't answer.
pub(crate) async fn is_used(app: &App, identity: &PublicKey) -> bool {
    if let Some(bus) = &app.bus {
        match bus.holds(&in_use(identity)).await {
            Ok(held) => return held,
            Err(error) => {
                tracing::warn!(%error, "whether an account is in use couldn't be read from Valkey; answering for this process only");
            }
        }
    }
    crate::presence::in_use(app).contains(identity)
}

/// Runs the bus until aborted: publishes this process's events, delivers
/// other processes' events here, watches that both still flow, and keeps
/// presence.
pub fn spawn(app: Arc<App>) -> Vec<tokio::task::JoinHandle<()>> {
    let Some(bus) = app.bus.clone() else {
        return Vec::new();
    };
    let outbox = bus
        .outbox
        .lock()
        .expect("outbox lock")
        .take()
        .expect("the bus runs once");
    let changes = bus
        .presence_changes
        .lock()
        .expect("presence queue lock")
        .take()
        .expect("the bus runs once");
    let outbox = Arc::new(tokio::sync::Mutex::new(outbox));
    let changes = Arc::new(tokio::sync::Mutex::new(changes));
    let kept = |what, run: fn(Arc<App>, Arc<Bus>) -> crate::Running| {
        let (app, bus) = (app.clone(), bus.clone());
        keep_running(what, move || run(app.clone(), bus.clone()))
    };
    let mut tasks = vec![
        kept("receiving other processes' events", |app, bus| {
            Box::pin(receive(app, bus))
        }),
        kept("telling other processes this one runs", |app, bus| {
            Box::pin(beat(app, bus))
        }),
        kept("watching events between processes", |app, bus| {
            Box::pin(watch_health(app, bus))
        }),
    ];
    let publishing = bus.clone();
    tasks.push(keep_running("publishing events", move || {
        let (bus, outbox) = (publishing.clone(), outbox.clone());
        async move { publish(bus, &mut *outbox.lock().await).await }
    }));
    tasks.push(keep_running("keeping presence", move || {
        let (app, bus, changes) = (app.clone(), bus.clone(), changes.clone());
        async move { keep_presence(app, bus, &mut *changes.lock().await).await }
    }));
    tasks
}

/// Tells the other processes this one is stopping, once what it queued is
/// published, so they don't take its silence for lost events.
pub async fn leave(app: &App) {
    let (Some(shared), Some(bus)) = (&app.events.shared, &app.bus) else {
        return;
    };
    // No connection may make an event after the leaving message, which is
    // the last this process numbers.
    bus.health.lock().expect("health lock").leaving = true;
    app.events.reset();
    let closed = async {
        while !app.presence.lock().expect("presence lock").is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    if tokio::time::timeout(Duration::from_secs(2), closed)
        .await
        .is_err()
    {
        tracing::warn!("connections still open while leaving");
    }
    if let Err(e) = sqlx::query("DELETE FROM server_settings WHERE name = $1")
        .bind(bus.setting_name())
        .execute(&app.pool)
        .await
    {
        tracing::warn!(error = %e, "removing this process's beat record failed");
    }
    shared.publish(KIND_LEAVE, &[]);
    let drained = async {
        let queue = shared.queue.lock().expect("publish queue lock").1.clone();
        while queue.capacity() < queue.max_capacity() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    if tokio::time::timeout(Duration::from_secs(1), drained)
        .await
        .is_err()
    {
        tracing::warn!("stopping before every event was published");
    }
    // The last message leaves the queue before it is published.
    tokio::time::sleep(CALL_TIMEOUT.min(Duration::from_millis(100))).await;
}

async fn publish(bus: Arc<Bus>, outbox: &mut mpsc::Receiver<Vec<u8>>) {
    let channel = bus.channel();
    while let Some(message) = outbox.recv().await {
        // One retry rides out a reconnect; beyond that the message is
        // dropped and other processes see the gap.
        for attempt in 0..2 {
            let mut calls = bus.calls();
            let sent = tokio::time::timeout(
                CALL_TIMEOUT,
                redis::cmd("PUBLISH")
                    .arg(&channel)
                    .arg(&message)
                    .query_async::<i64>(&mut calls),
            )
            .await;
            match sent {
                Ok(Ok(_)) => break,
                Ok(Err(e)) if attempt == 1 => {
                    tracing::error!(error = %e, "publishing an event failed; other processes will see a gap");
                }
                Err(_) if attempt == 1 => {
                    tracing::error!(
                        "publishing an event timed out; other processes will see a gap"
                    );
                }
                _ => {}
            }
        }
        if let Some(sent) = parse(&message) {
            bus.published.send_replace(sent.number);
        }
    }
}

async fn subscribe(
    client: &redis::Client,
    channel: &str,
) -> Result<redis::aio::PubSub, redis::RedisError> {
    let subscribed = async {
        let mut pubsub = client.get_async_pubsub().await?;
        pubsub.subscribe(channel).await?;
        Ok(pubsub)
    };
    match tokio::time::timeout(CALL_TIMEOUT * 4, subscribed).await {
        Ok(result) => result,
        Err(_) => Err(redis::RedisError::from(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "subscribing took over 2 seconds",
        ))),
    }
}

/// What a receiver knows of each other process: the last number it
/// published and when it was last heard.
type Publishers = HashMap<[u8; 16], (u64, tokio::time::Instant)>;

async fn receive(app: Arc<App>, bus: Arc<Bus>) {
    let channel = bus.channel();
    let mut backoff = Duration::from_millis(250);
    let mut first = bus.subscription.lock().expect("subscription lock").take();
    loop {
        let pubsub = match first.take() {
            Some(pubsub) => pubsub,
            None => match subscribe(&bus.client, &channel).await {
                Ok(pubsub) => {
                    // Anything published while unsubscribed is lost: clients
                    // connected here catch up from the database, and so
                    // does the log.
                    bus.reset(&app).await;
                    pubsub
                }
                Err(error) => {
                    tracing::error!(%error, retry_in = ?backoff, "subscribing to other processes' events failed");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(10));
                    continue;
                }
            },
        };
        backoff = Duration::from_millis(250);
        let mut publishers = Publishers::new();
        let subscribed = tokio::time::Instant::now();
        let mut cut_off = false;
        let mut messages = pubsub.into_on_message();
        loop {
            match tokio::time::timeout(Duration::from_secs(1), messages.next()).await {
                Ok(Some(message)) => {
                    let payload: &[u8] = message.get_payload_bytes();
                    deliver(&app, &bus, &mut publishers, payload).await;
                }
                Ok(None) => break,
                Err(_) => {}
            }
            // Only this process's own beat shows that both its subscription
            // and its publishing work. A new subscription gets a lifetime to
            // show it.
            if bus.cut_off() && subscribed.elapsed() > PROCESS_TTL {
                cut_off = true;
                break;
            }
            // A process silent past its lifetime stopped without saying so,
            // or can't publish: what it last published may be lost.
            let before = publishers.len();
            // Later than a cut-off process sends its own clients away, so
            // events they made before moving are covered too.
            publishers.retain(|_, (_, heard)| heard.elapsed() <= PROCESS_TTL + SILENT_GRACE);
            if publishers.len() < before {
                tracing::warn!(
                    "another process fell silent; connections here reconnect to catch up"
                );
                bus.reset(&app).await;
            }
        }
        if !cut_off {
            // The subscription ended: what was published since is lost.
            tracing::error!("lost the subscription to other processes' events; resubscribing");
            bus.reset(&app).await;
        }
        bus.renew_calls().await;
    }
}

/// The body of a `KIND_STATUS` message: whose status was stored in `space`
/// and whether they are shown here, or none for everyone's.
pub(crate) fn status_notice(space: u64, of: Option<(&PublicKey, bool)>) -> Vec<u8> {
    let mut body = space.to_be_bytes().to_vec();
    if let Some((identity, here)) = of {
        body.extend_from_slice(identity.as_bytes());
        body.push(u8::from(here));
    }
    body
}

/// Reads [`status_notice`].
pub(crate) fn read_status_notice(body: &[u8]) -> Option<(u64, Option<(PublicKey, bool)>)> {
    let (space, of) = body.split_first_chunk()?;
    let of = match of {
        [] => None,
        [identity @ .., here] => Some((PublicKey::from_bytes(identity).ok()?, *here == 1)),
    };
    Some((u64::from_be_bytes(*space), of))
}

/// Acts on one bus message.
async fn deliver(app: &App, bus: &Bus, publishers: &mut Publishers, payload: &[u8]) {
    let Some(received) = parse(payload) else {
        tracing::warn!(bytes = payload.len(), "unreadable fan-out message ignored");
        return;
    };
    let now = tokio::time::Instant::now();
    if received.publisher == bus.process {
        if received.kind == KIND_BEAT {
            bus.health.lock().expect("health lock").own_beat = now;
        }
        return;
    }
    if received.number != 0 {
        let last = publishers.insert(received.publisher, (received.number, now));
        if last.is_some_and(|(last, _)| received.number != last + 1) {
            tracing::warn!(
                expected = last.map(|(n, _)| n + 1),
                got = received.number,
                "events from another process were lost; connections here reconnect to catch up"
            );
            bus.reset(app).await;
        }
    }
    match received.kind {
        KIND_EVENT => match decode_event(received.body) {
            Some(out) => crate::status::pass_on(app, out).await,
            None => tracing::warn!("undecodable event from another process ignored"),
        },
        KIND_LOG => match received.body.try_into().map(u64::from_be_bytes) {
            Ok(space) => sync_space(app, space).await,
            Err(_) => tracing::warn!("unreadable log notice from another process ignored"),
        },
        KIND_BEAT => {}
        KIND_WHERE_MEMBER => {
            let decoded = received
                .body
                .split_at_checked(32)
                .and_then(|(identity, event)| {
                    Some((
                        PublicKey::from_bytes(identity).ok()?,
                        pb::Event::decode(event).ok()?.event?,
                    ))
                });
            match decoded {
                Some((identity, event)) => {
                    crate::gateway::announce_here_where_member(app, identity, event).await;
                }
                None => tracing::warn!("undecodable member event from another process ignored"),
            }
        }
        KIND_REVOKED => match Revoked::decode(received.body) {
            Some(revoked) => app.events.revoked_here(Arc::new(revoked)),
            None => tracing::warn!("unreadable device removal from another process ignored"),
        },
        KIND_REJOINED => match Rejoined::decode(received.body) {
            Some(rejoined) => app.events.rejoined_here(Arc::new(rejoined)),
            None => tracing::warn!("unreadable return from another process ignored"),
        },
        KIND_STATUS => match read_status_notice(received.body) {
            Some((space, None)) => crate::status::heard_all(app, space).await,
            Some((space, Some((identity, here)))) => {
                crate::status::heard(app, space, identity, here).await;
            }
            None => tracing::warn!("unreadable status notice from another process ignored"),
        },
        KIND_LINE => match crate::push_line::News::decode(received.body) {
            Some((line, news)) => app.lines.hear(&line, news),
            None => {
                tracing::warn!("unreadable news of a phone's line from another process ignored")
            }
        },
        KIND_LEAVE => {
            publishers.remove(&received.publisher);
        }
        KIND_PRESENCE => match received.body {
            [identity @ .., online] if identity.len() == 32 => {
                if let Ok(identity) = PublicKey::from_bytes(identity) {
                    crate::presence::announce(app, identity, *online == 1).await;
                }
            }
            [IN_USE, identity @ .., used] if identity.len() == 32 => {
                if let Ok(identity) = PublicKey::from_bytes(identity) {
                    crate::presence::tell_use(app, identity, *used == 1);
                }
            }
            _ => tracing::warn!("unreadable presence from Valkey ignored"),
        },
        kind => tracing::warn!(kind, "unknown fan-out message ignored"),
    }
}

/// Catches up with every log loaded here. While the database is out of
/// reach, the health check has said so, once.
async fn catch_up(app: &App) {
    if let Err(e) = app.community.sync().await
        && !app.unable.is_on()
    {
        tracing::warn!(error = %e, "catching up with the log failed; retrying within 5 seconds");
    }
    if let Err(e) = app.spaces.sync_all().await
        && !app.unable.is_on()
    {
        tracing::warn!(error = %e, "catching up with conversations failed; retrying within 5 seconds");
    }
}

/// Catches up with one space's log, if loaded here: one not loaded is
/// read whole when a client here opens it.
async fn sync_space(app: &App, space: u64) {
    let service = if space == 0 {
        None
    } else {
        match app.spaces.loaded(space).await {
            Some(service) => Some(service),
            None => return,
        }
    };
    let community = service.as_deref().unwrap_or(&app.community);
    if let Err(e) = community.sync().await {
        tracing::warn!(error = %e, space, "catching up with a log failed; retrying within 5 seconds");
    }
    if let Err(e) = community.purge_if_deleted_elsewhere().await {
        tracing::warn!(error = %e, space, "clearing a conversation deleted elsewhere failed; retrying within 5 seconds");
    }
}

/// Publishes this process's beat and catches up with the log.
async fn beat(app: Arc<App>, bus: Arc<Bus>) {
    let mut tick = tokio::time::interval(BEAT);
    loop {
        tick.tick().await;
        if bus.health.lock().expect("health lock").leaving {
            return;
        }
        app.events.beat();
        catch_up(&app).await;
    }
}

/// While this process is cut off, its connections reconnect every 25
/// seconds to catch up from the database (and, when other processes serve
/// the community, are turned away so their clients move there).
async fn watch_health(app: Arc<App>, bus: Arc<Bus>) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut was_cut_off = false;
    // Only beats that came back are recorded, never the start.
    let mut recorded = Some(bus.health.lock().expect("health lock").own_beat);
    let unrecorded = crate::health::Outage::default();
    loop {
        tick.tick().await;
        let (own_beat, leaving) = {
            let health = bus.health.lock().expect("health lock");
            (health.own_beat, health.leaving)
        };
        if leaving {
            return;
        }
        if recorded != Some(own_beat) {
            recorded = Some(own_beat);
            let done = record_beat(&app, &bus, own_beat.elapsed()).await;
            if unrecorded.now(done.is_err())
                && let Err(e) = done
            {
                tracing::warn!(error = %e, "recording this process's beat in the database failed; retrying at each beat");
            }
        }
        if !bus.cut_off() {
            was_cut_off = false;
            // Read afresh at the next cut-off, never carried over from this one.
            bus.health.lock().expect("health lock").others_live = false;
            continue;
        }
        // Cut off: turn new connections away only while another process
        // still reaches Valkey, then send this one's clients over at once
        // (other processes reset theirs a few seconds later, once these
        // are gone), and again every 25 seconds.
        let others_live = match others_live(&app, &bus).await {
            Ok(live) => live,
            Err(e) => {
                tracing::warn!(error = %e, "reading other processes' beats failed; serving on");
                false
            }
        };
        bus.health.lock().expect("health lock").others_live = others_live;
        let due = !was_cut_off
            || bus.health.lock().expect("health lock").reset.elapsed() >= CUT_OFF_RESET;
        if due {
            tracing::error!(
                others_live,
                "this process's events stopped coming back through Valkey; its connections reconnect"
            );
            bus.reset(&app).await;
        }
        was_cut_off = true;
    }
}

/// Records when this process's own beat last came back, `ago`, and forgets
/// records of processes gone an hour.
async fn record_beat(app: &App, bus: &Bus, ago: Duration) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO server_settings (name, value)
         VALUES ($1, int8send((extract(epoch FROM now()) * 1000)::bigint - $2))
         ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value",
    )
    .bind(bus.setting_name())
    .bind(ago.as_millis() as i64)
    .execute(&app.pool)
    .await?;
    sqlx::query(
        "DELETE FROM server_settings WHERE name LIKE $1 || '%'
         AND value < int8send((extract(epoch FROM now()) * 1000)::bigint - 3600000)",
    )
    .bind(BEAT_SETTING)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Whether another process's own beat came back within 15 seconds and
/// more than one beat (plus a second) after this one's last: it still
/// reaches Valkey when this one doesn't. When Valkey fails for every
/// process at once and beats were on schedule, no process's last beat is
/// that much later than another's; one whose beats ran late may refuse
/// until the later record is 15 seconds old, while that process serves.
async fn others_live(app: &App, bus: &Bus) -> Result<bool, sqlx::Error> {
    let own_ago = bus
        .health
        .lock()
        .expect("health lock")
        .own_beat
        .elapsed()
        .as_millis() as i64;
    let after_own = own_ago - (BEAT + Duration::from_secs(1)).as_millis() as i64;
    let since = after_own.min(PROCESS_TTL.as_millis() as i64);
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM server_settings WHERE name LIKE $1 || '%' AND name <> $2
         AND value >= int8send((extract(epoch FROM now()) * 1000)::bigint - $3))",
    )
    .bind(BEAT_SETTING)
    .bind(bus.setting_name())
    .bind(since)
    .fetch_one(&app.pool)
    .await
}

/// Makes presence changes one at a time, in order, and refreshes this
/// process's set every 5 seconds between them, so a refresh never undoes a
/// later change.
async fn keep_presence(app: Arc<App>, bus: Arc<Bus>, changes: &mut mpsc::Receiver<PresenceChange>) {
    let mut tick = tokio::time::interval(BEAT);
    loop {
        tokio::select! {
            change = changes.recv() => match change {
                Some(change) => bus.change_presence(change).await,
                None => return,
            },
            _ = tick.tick() => bus.refresh_presence(&app).await,
        }
    }
}
