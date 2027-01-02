//! Events to connected devices.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use moose_crypto::keys::PublicKey;
use tokio::sync::broadcast;

use crate::hearing::Waiting;
use crate::{Audience, Outgoing};

/// The keys of an audience, while an event names them.
type Audienced = std::sync::Weak<std::collections::BTreeSet<PublicKey>>;

/// How many of them are looked through for those no event waits for any more.
const AUDIENCES: usize = 1024;
/// Removals a connection may fall behind on before it checks its own
/// device against the stored document instead; or returns it may fall
/// behind on before it closes to catch up.
const REVOKED_QUEUE: usize = 256;

/// How many events all who ask for room ([`Events::room`]) may send together
/// after one waited, and how often that one waits a millisecond at most: a
/// client that reads nothing holds nobody up for longer. Counted, as on a busy
/// machine that time can pass without the connections having had a turn.
const SENT_AT_ONCE: usize = 64;
const TURNS_FOR_ROOM: usize = 20;

/// Where the server's events go: to its connections.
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
    /// How spaces loaded give text channels groups.
    group_mode: std::sync::OnceLock<moose_log::encryption::GroupMode>,
    /// Devices with a connection that opened each space,
    /// counted per connection: who a `GroupBehind` here may rank.
    connected: std::sync::Mutex<
        std::collections::HashMap<u64, std::collections::HashMap<PublicKey, usize>>,
    >,
    /// Identities connected that members aren't told of yet
    /// (presence.rs).
    withheld: std::sync::RwLock<std::collections::HashSet<PublicKey>>,
    /// The webhooks of the spaces loaded, by their tokens.
    pub(crate) webhooks: crate::webhooks::ByToken,
    /// Whether conversations here are about to be told how far message numbers
    /// have gone (`moves::note_soon`).
    pub(crate) noting: std::sync::atomic::AtomicBool,
    /// Counts the entries taken in here that may change who is in a space,
    /// where they are at home, or which servers keep it, and the spaces that
    /// came to be served here or no longer are.
    memberships: std::sync::atomic::AtomicU64,
    /// Devices removed from their identities, whose connections close.
    revoked: broadcast::Sender<Arc<Revoked>>,
    /// Devices whose connections close so that they publish key packages.
    rejoined: broadcast::Sender<Arc<Rejoined>>,
}

/// Devices an identity's newest document removed, or an identity whose
/// account here ended.
#[derive(Debug)]
pub struct Revoked {
    pub identity: PublicKey,
    pub devices: Vec<PublicKey>,
    /// Every device of `identity`: its account here was suspended or
    /// deleted.
    pub shut_out: bool,
}

impl Revoked {
    /// Whether this names `device` of `identity`. Only the identity's own
    /// documents revoke its devices, so another's naming a key ends nothing.
    pub fn names(&self, identity: &PublicKey, device: &PublicKey) -> bool {
        self.identity == *identity && self.devices.contains(device)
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
}

impl Events {
    /// Events a connection may fall behind by before it closes: `capacity`.
    pub fn new(capacity: usize) -> Arc<Self> {
        let (local, _) = broadcast::channel(capacity);
        let (revoked, _) = broadcast::channel(REVOKED_QUEUE);
        let (rejoined, _) = broadcast::channel(REVOKED_QUEUE);
        Arc::new(Self {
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
            memberships: std::sync::atomic::AtomicU64::new(0),
            revoked,
            rejoined,
        })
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
    pub fn set_group_mode(&self, mode: moose_log::encryption::GroupMode) {
        let _ = self.group_mode.set(mode);
    }

    pub fn group_mode(&self) -> moose_log::encryption::GroupMode {
        self.group_mode
            .get()
            .copied()
            .unwrap_or(moose_log::encryption::GroupMode::PerChannel)
    }

    /// A connection opened `space` as `device`.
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

    /// Whether a connection has `space` open as `device`.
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

    /// To the event's audience.
    pub fn send(&self, mut out: Arc<Outgoing>) {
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

    /// Closes the connections of `devices`, removed from `identity`.
    pub fn devices_revoked(&self, identity: PublicKey, devices: Vec<PublicKey>) {
        if devices.is_empty() {
            return;
        }
        self.close(Revoked {
            identity,
            devices,
            shut_out: false,
        });
    }

    /// Closes every connection of `identity`.
    pub fn shut_out(&self, identity: PublicKey) {
        self.close(Revoked {
            identity,
            devices: Vec::new(),
            shut_out: true,
        });
    }

    fn close(&self, revoked: Revoked) {
        // No receiver is no connection to close.
        let _ = self.revoked.send(Arc::new(revoked));
    }

    /// Removals from now on, for a connection to close itself on.
    pub fn revocations(&self) -> broadcast::Receiver<Arc<Revoked>> {
        self.revoked.subscribe()
    }

    /// Closes the connections that have `space` open of `devices`, whose
    /// key packages there were dropped as `identity` joined it again or after
    /// it left.
    pub fn devices_rejoined(&self, space: u64, identity: PublicKey, devices: Vec<PublicKey>) {
        if devices.is_empty() {
            return;
        }
        // No receiver is no connection to close.
        let _ = self.rejoined.send(Arc::new(Rejoined {
            space,
            identity,
            devices,
        }));
    }

    /// Returns from now on, for a connection to close itself on.
    pub fn returns(&self) -> broadcast::Receiver<Arc<Rejoined>> {
        self.rejoined.subscribe()
    }

    pub(crate) fn subscribe(&self) -> (broadcast::Receiver<Arc<Outgoing>>, Waiting) {
        (self.local.subscribe(), self.waiting.clone())
    }
}
