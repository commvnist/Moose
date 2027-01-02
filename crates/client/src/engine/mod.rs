//! The engine: the one place that holds every module of it and knows how
//! they work together. Each file below holds one part of that.

mod account;
mod accounts;
#[cfg(test)]
mod accounts_tests;
mod arriving;
mod calls;
mod changes;
mod clock;
mod commits;
mod deletions;
mod frames;
mod groups;
#[cfg(test)]
mod groups_tests;
mod history;
mod joining;
#[cfg(test)]
mod kept_back_tests;
mod line;
#[cfg(test)]
mod line_tests;
#[cfg(test)]
mod links_tests;
mod log;
mod messages;
mod names;
mod new_line;
mod outbox;
mod posting;
mod presence;
mod pump;
mod queue;
#[cfg(test)]
mod queue_tests;
mod reading;
mod restore;
mod sending;
mod session;
mod sign_in;
mod slots;
#[cfg(test)]
mod test_access;
#[cfg(test)]
pub(crate) mod tests;
mod wake;

use crate::*;

/// One device's part in one community, with no I/O of its own: it takes in what
/// it is given, and [`Engine::take`] gives what to send and show.
pub struct Engine {
    pub(crate) keys: Keys,
    /// Whose chain is known to go further than the log has it.
    accounts: Accounts,
    device: Device,
    /// The calls this device is in, of which nothing reaches saved state.
    calls: call::Calls,
    /// Sign-in, and the server and space followed.
    session: crate::session::Session,
    /// What to do where the server went back to an older state.
    pub(crate) restoring: restoring::Restoring,
    /// Names keys and what members are called.
    names: crate::names::Names,
    /// Who is online, and their statuses.
    presence: crate::presence::Presence,
    /// The outbox: sealed sending, and slow mode.
    outbox: crate::outbox::Outbox,
    /// The connection that says no account.
    line: crate::line::Line,
    /// Waking closed apps, and being woken.
    wake: crate::wake::Wake,
    /// Which group each channel is in.
    layout: Layout,
    /// Per-channel message state, and the openings a snapshot keeps.
    messages: crate::messages::Messages,
    /// The channel the person looks at ([`Engine::set_open_channel`]).
    open_channel: Option<Id>,
    /// The log held, its head, and trust in it: catch-up, attestations, away.
    history: crate::history::History,
    /// The log held and what replaying it gave.
    pub(crate) replay: crate::history::Replay,
    groups: crate::groups::Groups,
    /// The clock, the requests, and what goes out.
    pub(crate) out: Out,
}

impl Engine {
    /// An engine for this device on `server_name` (the domain it connects
    /// to), set to `intent`.
    pub fn new(keys: Keys, server_name: &str, intent: Intent) -> Result<Self, ClientError> {
        let (identity, device_key) = (keys.id(), keys.device.public());
        let device = Device::new(SigningKey::from_seed(&keys.device.to_seed()), identity)?;
        let mut accounts = Accounts::default();
        accounts.goes_to(keys.account.clone());
        Ok(Self {
            accounts,
            keys,
            device,
            calls: call::Calls::default(),
            session: crate::session::Session::new(server_name, intent),
            restoring: Default::default(),
            names: Default::default(),
            presence: Default::default(),
            outbox: Default::default(),
            line: Default::default(),
            wake: Default::default(),
            layout: Layout::new(GroupMode::PerChannel),
            messages: Default::default(),
            open_channel: None,
            history: Default::default(),
            replay: crate::history::Replay {
                log: Vec::new(),
                community: None,
                // Readers matter only once this device is one: a device
                // joining a long log skips the work before it is listed.
                tracker: ReaderTracker::with_history().waiting_for(identity, device_key, 0),
                log_moved: false,
            },
            groups: Default::default(),
            out: Default::default(),
        })
    }

    /// The founding entry's hash of this engine's log, once it has one.
    pub fn root_hash(&self) -> Option<moose_core::community::Hash> {
        self.replay.community.as_ref().map(|c| c.root_hash)
    }

    /// Frames to send, in order, and events to show, since the last call.
    pub fn take(&mut self) -> (Vec<Vec<u8>>, Vec<Event>) {
        self.names_checked_for_take();
        self.tell_lacking();
        for (channel, text) in self.groups.take_given_up() {
            self.out.tell(Event::Unopened {
                channel,
                message: text.id,
                server_time: text.server_time,
            });
        }
        self.out.take()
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
        self.replay.community.as_ref()
    }

    /// What the app must save, and whether before sending what
    /// [`Engine::take`] gave since the last call.
    pub fn take_keep(&mut self) -> Keep {
        self.out.take_keep()
    }

    pub(crate) fn keep(&mut self, what: Keep) {
        self.out.keep(what);
    }

    /// The community's log as replayed so far, oldest first.
    pub fn log(&self) -> &[Signed] {
        &self.replay.log
    }

    pub fn identity(&self) -> PublicKey {
        self.keys.id()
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
            && !self.history.wrong_community()
            && self
                .replay
                .community
                .as_ref()
                .is_some_and(|c| c.is_member(&me))
    }

    /// Whether this identity was a member here and has been removed (or
    /// left): unlike [`Engine::is_member`], false while a join catches up.
    pub fn is_removed(&self) -> bool {
        self.removed()
    }

    /// Who is in each channel's call now, as (identity, device) pairs, by
    /// the server's word. In a call, [`Event::CallPeople`] says who hears.
    pub fn voice(&self) -> &BTreeMap<Id, Vec<(PublicKey, PublicKey)>> {
        self.calls.voice()
    }

    /// When (Unix ms) each channel's call began, for calls seen starting
    /// while this engine was connected and already knew the calls under
    /// way. A call found on connecting has no entry.
    pub fn call_started(&self) -> &BTreeMap<Id, u64> {
        self.calls.call_started()
    }

    /// Members with a device connected now.
    pub fn online(&self) -> &BTreeSet<PublicKey> {
        self.presence.online()
    }

    /// The text channels this identity may view, by position then id, with
    /// their names.
    pub fn text_channels(&self) -> Vec<(Id, String)> {
        let Some(c) = &self.replay.community else {
            return Vec::new();
        };
        let named = self.text_channel_ids().into_iter().map(|id| {
            let ch = &c.channels[&id];
            let field = core_names::Field::ChannelName;
            let name = (self.names_keys()).show_at(field, &ch.name, id, ch.name_hash.as_ref());
            (id, name)
        });
        named.collect()
    }

    /// What is known here of the server's clock.
    pub fn server_clock(&self) -> ServerClock {
        *self.session.server_clock()
    }

    /// Whether `channel` is a forum channel, by the log as replayed so far.
    pub fn is_forum(&self, channel: Id) -> bool {
        self.replay
            .community
            .as_ref()
            .and_then(|c| c.channels.get(&channel))
            .is_some_and(|ch| ch.forum)
    }

    /// Whether `channel` is a library in the log as replayed so far.
    pub fn is_library(&self, channel: Id) -> bool {
        self.replay
            .community
            .as_ref()
            .and_then(|c| c.channels.get(&channel))
            .is_some_and(|ch| ch.library)
    }

    // -- Channel groups -------------------------------------------------------

    /// Whether text channels share groups by readers here.
    pub(crate) fn shared(&self) -> bool {
        self.layout.shared()
    }
}
