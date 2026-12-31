//! The engine: the one place that holds every module of it and knows how
//! they work together. Each file below holds one part of that.

mod account;
mod arriving;
mod clock;
mod commits;
mod frames;
mod joining;
mod log;
mod reading;
mod restore;
mod sending;
mod slots;
use crate::*;

/// What signing in waits for where the server forms its groups the other way
/// now ([`Engine::settle_before_switch`]).
pub struct Engine {
    pub(crate) keys: Keys,
    pub(crate) device: Device,
    /// The calls this device is in, of which nothing reaches saved state.
    pub(crate) calls: call::Calls,
    /// Sign-in, the server and space followed, and replica/relay state.
    pub(crate) session: session::Session,
    /// What to do when two records of the log disagree.
    pub(crate) divergence: divergence::Divergence,
    /// Names keys and what members are called.
    pub(crate) names: names::Names,
    /// What changed and what went out since [`Engine::take_keep`].
    pub(crate) keep: Keep,
    /// The texts queued, and those done with, since [`Engine::take_queued`].
    pub(crate) queued: Vec<pb::QueuedSince>,
    pub(crate) online: presence::Online,
    pub(crate) moderation: moderation::Moderation,
    /// The outbox: sealed sending, token renewal, and slow mode.
    pub(crate) outbox: outbox::Outbox,
    /// The log, entry `i` at sequence `i`, and its replay.
    pub(crate) log: Vec<Signed>,
    pub(crate) community: Option<Community>,
    /// Each channel's readers, and what each entry changed in them, so a
    /// commit's readers can be found for the head it names.
    pub(crate) tracker: ReaderTracker,
    /// Each text channel's group, as the log replays.
    pub(crate) assignment: Assignment,
    pub(crate) group_names: GroupNames,
    /// Per-channel message state, and the openings a snapshot keeps.
    pub(crate) messages: messages::Messages,
    /// Requests: ids, queue and rate, retries, and changes awaiting answers.
    pub(crate) requests: requests::Requests,
    pub(crate) uploads: u64,
    /// Devices whose key package request found none, or none that can be
    /// used, with when (ms).
    pub(crate) unclaimable: BTreeMap<PublicKey, Unclaimable>,
    /// The channel the person looks at ([`Engine::set_open_channel`]).
    pub(crate) open_channel: Option<Id>,
    /// The log held, its head, and trust in it: catch-up, attestations, away.
    pub(crate) history: history::History,
    /// The round trips the member devices shared, to place the hub by.
    pub(crate) measured: presence::Measured,
    pub(crate) groups: groups::Groups,
    pub(crate) statuses: Box<Statuses>,
    /// Unix seconds, as last given: what is signed is dated by it, and what
    /// others dated held against it.
    pub(crate) now: u64,
    /// What waits count in, ms: it runs with the clock given and never goes
    /// back, as whatever waits would wait for as long as that did.
    pub(crate) now_ms: u64,
    /// How far that is ahead of the clock given, once that was set back.
    pub(crate) set_back_ms: u64,
    pub(crate) out: Vec<Vec<u8>>,
    pub(crate) events: Vec<Event>,
    /// An entry joined the log since [`Engine::take_log_moved`] last
    /// answered: the app saves the engine then, so a reload while the
    /// community's servers can't be reached finds the log it showed.
    pub(crate) log_moved: bool,
}

impl Engine {
    /// An engine for this device on `server_name` (the domain it connects
    /// to), set to `intent`.
    pub fn new(mut keys: Keys, server_name: &str, intent: Intent) -> Result<Self, ClientError> {
        keys.renew_certificate();
        let device = Device::new(
            SigningKey::from_seed(&keys.device.to_seed()),
            keys.certificate.clone(),
        )?;
        let (identity, device_key) = (keys.identity.public(), keys.device.public());
        Ok(Self {
            keys,
            device,
            calls: call::Calls::default(),
            session: session::Session::new(server_name, intent),
            divergence: Default::default(),
            names: Default::default(),
            keep: Keep::default(),
            queued: Vec::new(),
            online: Default::default(),
            moderation: Default::default(),
            outbox: Default::default(),
            log: Vec::new(),
            community: None,
            // Readers matter only once this device is one: a device
            // joining a long log skips the work before it is listed.
            tracker: ReaderTracker::with_history().waiting_for(identity, device_key, 0),
            assignment: Assignment::new(GroupMode::PerChannel),
            group_names: GroupNames::default(),
            messages: Default::default(),
            requests: Default::default(),
            uploads: 0,
            unclaimable: BTreeMap::new(),
            open_channel: None,
            history: Default::default(),
            measured: presence::Measured::default(),
            groups: Default::default(),
            statuses: Box::default(),
            now: 0,
            now_ms: 0,
            set_back_ms: 0,
            out: Vec::new(),
            events: Vec::new(),
            log_moved: false,
        })
    }
}
