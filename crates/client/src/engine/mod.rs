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
mod sign_in;
mod slots;
#[cfg(test)]
mod test_access;
#[cfg(test)]
pub(crate) mod tests;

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

    /// The founding entry's hash of this engine's log, once it has one.
    pub fn root_hash(&self) -> Option<moose_core::community::Hash> {
        self.community.as_ref().map(|c| c.root_hash)
    }

    /// Frames to send, in order, and events to show, since the last call.
    pub fn take(&mut self) -> (Vec<Vec<u8>>, Vec<Event>) {
        self.names_checked_for_take();
        self.tell_lacking();
        (
            std::mem::take(&mut self.out),
            std::mem::take(&mut self.events),
        )
    }

    /// The channel the person looks at, if any: what it needs isn't kept
    /// waiting by what others ask for.
    pub fn set_open_channel(&mut self, channel: Option<Id>) {
        if channel.is_some() && channel != self.open_channel {
            self.news();
        }
        self.open_channel = channel;
    }

    /// The community as this device's log replays, once known.
    pub fn community(&self) -> Option<&Community> {
        self.community.as_ref()
    }

    /// What the app must save, and whether before sending what
    /// [`Engine::take`] gave since the last call.
    pub fn take_keep(&mut self) -> Keep {
        std::mem::take(&mut self.keep)
    }

    pub(crate) fn keep(&mut self, what: Keep) {
        self.keep = self.keep.max(what);
    }

    /// The community's log as replayed so far, oldest first.
    pub fn log(&self) -> &[Signed] {
        &self.log
    }

    pub fn identity(&self) -> PublicKey {
        self.keys.identity.public()
    }

    /// This device's key, as LiveKit's participant identity names it.
    pub fn device_key(&self) -> PublicKey {
        self.device.device_key()
    }

    pub fn is_member(&self) -> bool {
        // Membership is what the replayed log says, not the server's word
        // at sign-in; and a log that starts elsewhere may list this
        // identity, but its community isn't the one joined.
        let me = self.identity();
        self.member()
            && !self.wrong_community()
            && self.community.as_ref().is_some_and(|c| c.is_member(&me))
    }

    /// Whether this identity was a member here and has been removed (or
    /// left): unlike [`Engine::is_member`], false while a join catches up.
    pub fn is_removed(&self) -> bool {
        self.removed()
    }

    /// Who is in each channel's call now, as (identity, device) pairs, by
    /// the server's word. In a call, [`Event::CallPeople`] says who hears.
    pub fn voice(&self) -> &BTreeMap<Id, Vec<(PublicKey, PublicKey)>> {
        &self.calls.voice
    }

    /// When (Unix ms) each channel's call began, for calls seen starting
    /// while this engine was connected and already knew the calls under
    /// way. A call found on connecting has no entry.
    pub fn call_started(&self) -> &BTreeMap<Id, u64> {
        &self.calls.call_started
    }

    /// Members with a device connected now.
    pub fn online(&self) -> &BTreeSet<PublicKey> {
        &self.online.members
    }

    /// The text channels this identity may view, by position then id, with
    /// their names.
    pub fn text_channels(&self) -> Vec<(Id, String)> {
        let Some(c) = &self.community else {
            return Vec::new();
        };
        let named = self.text_channel_ids().into_iter().map(|id| {
            let ch = &c.channels[&id];
            let field = core_names::Field::ChannelName;
            let name = core_names::show(self.names_keys(), field, &ch.name, &ch.sealed_name);
            (id, name)
        });
        named.collect()
    }

    /// Those channels alone: opening every sealed name takes a while, which
    /// whatever only asks where this identity reads needn't wait for.
    pub(crate) fn text_channel_ids(&self) -> Vec<Id> {
        let Some(c) = &self.community else {
            return Vec::new();
        };
        let ids = c.channels.keys().copied();
        let mut ids: Vec<Id> = ids.filter(|&id| self.reads_texts(id)).collect();
        ids.sort_by_key(|id| (c.channels[id].position, *id));
        ids
    }

    /// Whether `channel` is a text channel this identity may view.
    pub(crate) fn reads_texts(&self, channel: Id) -> bool {
        self.community.as_ref().is_some_and(|c| {
            c.channels
                .get(&channel)
                .is_some_and(|ch| ch.kind == moose_core::community::ChannelKind::Text)
                && c.channel_permissions(&self.identity(), channel, self.now)
                    .contains(Permissions::VIEW_CHANNEL)
        })
    }

    /// What is known here of the server's clock.
    pub fn server_clock(&self) -> ServerClock {
        self.session.server_clock
    }

    /// Whether `channel` is a forum channel, by the log as replayed so far.
    pub fn is_forum(&self, channel: Id) -> bool {
        self.community
            .as_ref()
            .and_then(|c| c.channels.get(&channel))
            .is_some_and(|ch| ch.forum)
    }

    // -- Channel groups -------------------------------------------------------

    /// Whether text channels share groups by readers here.
    pub(crate) fn shared(&self) -> bool {
        self.assignment.mode() == GroupMode::Shared
    }
}
