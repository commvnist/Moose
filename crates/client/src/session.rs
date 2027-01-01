//! Session: this engine's sign-in, the server and space it follows, and
//! whether it reads a replica or reaches its hub through its home.
//!
//! The connection's server name, space, replica and relay state, what signing
//! in leads to and whether this device is signed in or a member, the server's
//! ready state and key packages, and the dates of relayed requests are private
//! here. The engine reaches them through its own methods, and the session
//! logic reads and changes engine state through [`host::SessionHost`] (which
//! gives the inputs it reads and the effects it asks for) and
//! [`host::SessionView`] where it only reads. The `impl Engine` wrappers in
//! this file still have full access to the engine's fields.

use std::collections::BTreeMap;

use moose_core::community::{Community, Hub, Id, sign_entry};
use moose_core::keys::{PublicKey, Purpose, SigningKey};
use moose_e2ee::encryption::ReaderTracker;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, client_frame::Request, community_entry::Change};

use crate::ServerClock;
use crate::{
    COPY_GRANT_SECONDS, ClientError, Engine, Event, FAILOVER_RETRY_MS, FAILOVER_SOON_SECONDS,
    Intent, Pending, change_refused,
};
use host::{SessionHost, SessionView};

mod dates;
mod host;
mod replies;

/// One engine's session: sign-in and the server and space it follows.
pub(crate) struct Session {
    server_name: String,
    /// The log this engine follows: 0 is the server's community, any
    /// other a conversation hosted beside it. Only space 0's engine signs
    /// in; the others open their space on the signed-in connection.
    space: u64,
    /// Reading a replica ([`Engine::read_at`]): the server and space this
    /// conversation was followed at before, which `server_name` and
    /// `space` return to. Nothing is written meanwhile.
    reading: Option<(String, u64)>,
    /// With `reading`: the replica's server is this device's home, which
    /// relays every request, signed for the hub, to the hub and its
    /// answers back ([`Engine::relay_through`]), so the conversation is
    /// written as well as read.
    relaying: bool,
    intent: Intent,
    /// Signs in for the other spaces on its connection, and follows no log
    /// of its own: the server's community moved away, and its engine
    /// follows it at its hub ([`Engine::sign_in_only`]).
    only_signs_in: bool,
    signed_in: bool,
    member: bool,
    /// Was a member and no longer is: kicked, banned or left.
    removed: bool,
    /// The founding entry's hash the invite named: a server whose log
    /// starts anywhere else is serving another community, and nothing of
    /// it is taken.
    pinned_root: Option<moose_core::community::Hash>,
    /// Whether this device relays webhook posts it may relay.
    relays: bool,
    /// The server forms its groups the other way since: signing in goes on
    /// once what the groups held still need is known.
    before_switch: Option<Box<BeforeSwitch>>,
    /// How often in a row the server said that the conversation is still on
    /// its way there.
    moving_tries: u8,
    /// Whether this server deletes messages by their timer, as it said when
    /// this device signed in.
    hub_clears: bool,
    max_file: u64,
    door: String,
    /// Whether this connection has published key packages, or found the
    /// server holding enough of them.
    published: bool,
    /// The key packages the server said it holds for this device: the
    /// last-resort one's reference, and how many others.
    packages_held: (Vec<u8>, u32),
    /// From when until when (Unix seconds) the key packages are valid that the
    /// server holds, on this connection, and this device the secrets of.
    packages_dated: Option<(u64, u64)>,
    /// The server holds the newest set of key packages, and older ones
    /// weren't deleted since ([`Engine::forget_old_packages`]).
    old_packages: bool,
    /// The highest version of this identity's document read from the log
    /// and raised as [`Event::OwnDocument`].
    offered_version: u64,
    /// The digest of the last document of this identity read from the log
    /// at this device's own version but differing from its own (a fork),
    /// raised as [`Event::OwnDocument`] for the app to merge.
    offered_fork: Option<[u8; 32]>,
    /// How each request under way through the home is dated.
    relay_dated: BTreeMap<u64, dates::Dated>,
    request_dates: dates::RequestDates,
    /// This account's profile key, sent with each text; empty for none.
    profile_key: Vec<u8>,
    /// When the person is told that what they wrote waits for the log to list
    /// this device; 0 once they were.
    unlisted_at: Option<u64>,
    server_clock: ServerClock,
}

/// What signing in waits for where the server forms its groups the other way
/// now ([`Engine::settle_before_switch`]).
pub(crate) struct BeforeSwitch {
    /// The server's answer, to go on with.
    ready: pb::Ready,
    /// The log and its readers with the entries this device missed.
    log: Community,
    tracker: moose_e2ee::encryption::ReaderTracker,
    /// Questions still unanswered.
    left: usize,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            server_name: String::new(),
            space: 0,
            reading: None,
            relaying: false,
            intent: Intent::SignIn,
            only_signs_in: false,
            signed_in: false,
            member: false,
            removed: false,
            pinned_root: None,
            relays: true,
            before_switch: None,
            moving_tries: 0,
            hub_clears: false,
            max_file: 0,
            door: String::new(),
            published: false,
            packages_held: (Vec::new(), 0),
            packages_dated: None,
            old_packages: false,
            offered_version: 0,
            offered_fork: None,
            relay_dated: BTreeMap::new(),
            request_dates: dates::RequestDates::default(),
            profile_key: Vec::new(),
            unlisted_at: None,
            server_clock: ServerClock::default(),
        }
    }
}

/// How far the log read ahead has got against the server's head.
pub(crate) enum Ahead {
    /// Short of it: the entries after this one are still to read.
    Short(u64),
    /// Up to it; `same` where it is the server's log.
    There { same: bool },
}

impl BeforeSwitch {
    pub(crate) fn against(&self, head: &pb::Head) -> Ahead {
        let log = &self.log;
        if log.head_sequence < head.sequence {
            return Ahead::Short(log.head_sequence);
        }
        let same = log.head_sequence == head.sequence && log.head_hash[..] == head.hash[..];
        Ahead::There { same }
    }

    /// Reads `entries` on; false once they bring nothing more, or don't fit.
    pub(crate) fn read(&mut self, entries: &[Signed]) -> bool {
        let before = self.log.head_sequence;
        for entry in entries {
            let Ok(applied) = self.log.apply(entry) else {
                return false;
            };
            self.tracker.observe(&self.log, &applied.effect, &|_| None);
        }
        self.log.head_sequence != before
    }

    /// Which of the channels a slot lacks are to be asked about: those `me`
    /// read since the slot's group last did. Remembers how many answers to
    /// wait for.
    pub(crate) fn asks(
        &mut self,
        lacking: Vec<(Id, u64, Vec<Id>)>,
        me: &PublicKey,
    ) -> Vec<(Id, Id)> {
        let mut asks = Vec::new();
        for (slot, since, channels) in lacking {
            for channel in channels {
                if self.tracker.read_since(channel, me, since) {
                    asks.push((slot, channel));
                }
            }
        }
        self.left = asks.len();
        asks
    }
}

impl Session {
    pub(crate) fn new(server_name: &str, intent: Intent) -> Self {
        Self {
            server_name: server_name.to_owned(),
            intent,
            ..Default::default()
        }
    }

    pub(crate) fn set_space(&mut self, space: u64) {
        self.space = space;
    }

    pub(crate) fn space(&self) -> u64 {
        self.space
    }

    fn sign_in_only(&mut self) {
        self.only_signs_in = true;
    }

    pub(crate) fn opens_own_space(&self) -> bool {
        self.space != 0 && !self.relaying
    }

    /// This conversation's own server: the one left while reading a replica
    /// or relaying (`server_name` is then the replica's), else
    /// `server_name`.
    fn hub_name(&self) -> &str {
        self.reading
            .as_ref()
            .map_or(&self.server_name, |(hub, _)| hub)
    }

    /// This conversation's space at its own server ([`Session::hub_name`]).
    fn hub_space(&self) -> u64 {
        self.reading
            .as_ref()
            .map_or(self.space, |(_, space)| *space)
    }

    /// The hub this conversation's log names, if it isn't this engine's
    /// server and space (the ones left, while reading a replica).
    fn moved_away(&self, community: Option<&Community>) -> Option<Hub> {
        let hub = community?.hub.clone()?;
        let space = self
            .reading
            .as_ref()
            .map_or(self.space, |(_, space)| *space);
        let here = moose_core::address::Host::parse(self.hub_name()).ok();
        (here.as_ref() != Some(&hub.domain) || hub.space != space).then_some(hub)
    }

    fn open_space(&mut self, host: &mut SessionHost<'_>, now_ms: u64) {
        host.set_time(self, now_ms);
        if let Some(hub) = self.moved_away(host.community()) {
            host.event(Event::Moved {
                domain: hub.domain.to_string(),
                space: hub.space,
            });
            return;
        }
        if self.space != 0 {
            host.request(self, Pending::Auth, Request::OpenSpace(pb::OpenSpace {}));
            host.pump(self);
        }
    }

    fn read_at(
        &mut self,
        host: &mut SessionHost<'_>,
        server_name: &str,
        space: u64,
    ) -> Result<(), ClientError> {
        if self.reading.is_some()
            || host.community().is_none()
            || self.moved_away(host.community()).is_some()
            || moose_core::address::Host::parse(server_name).is_err()
        {
            return Err(ClientError::Malformed);
        }
        host.disconnected(self);
        let hub = std::mem::replace(&mut self.server_name, server_name.to_owned());
        let hub_space = std::mem::replace(&mut self.space, space);
        self.reading = Some((hub, hub_space));
        host.reads_only(self.is_reading());
        Ok(())
    }

    fn relay_through(
        &mut self,
        host: &mut SessionHost<'_>,
        server_name: &str,
        space: u64,
    ) -> Result<(), ClientError> {
        // A home relays conversations it keeps replicas of, never a
        // community.
        let community = |c: &Community| !c.is_conversation();
        if self.space == 0 || host.community().is_some_and(community) {
            return Err(ClientError::Malformed);
        }
        self.read_at(host, server_name, space)?;
        self.relaying = true;
        host.reads_only(self.is_reading());
        Ok(())
    }

    fn back_to_hub(&mut self, host: &mut SessionHost<'_>) -> bool {
        let Some((hub, space)) = self.reading.take() else {
            return false;
        };
        let relayed = std::mem::take(&mut self.relaying);
        host.reads_only(self.is_reading());
        if relayed {
            host.push_frame(
                pb::ClientFrame {
                    request_id: 0,
                    space: self.space,
                    request: Some(Request::ToHub(pb::ToHub::default())),
                }
                .encode_to_vec(),
            );
        }
        host.disconnected(self);
        self.server_name = hub;
        self.space = space;
        true
    }

    pub(crate) fn signed_in(&self) -> bool {
        self.signed_in
    }

    pub(crate) fn server_name(&self) -> &str {
        &self.server_name
    }

    /// For tests of a module that only looks at whether it is signed in.
    #[cfg(test)]
    pub(crate) fn seem_signed_in(&mut self) {
        self.signed_in = true;
    }

    pub(crate) fn member(&self) -> bool {
        self.member
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.reading.is_some() && !self.relaying
    }

    fn ask_replica(
        &mut self,
        host: &mut SessionHost<'_>,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
        now_ms: u64,
    ) {
        host.set_time(self, now_ms);
        host.request(
            self,
            Pending::KeepReplica {
                from: from.to_owned(),
                space,
            },
            Request::KeepReplica(pb::KeepReplica {
                from: from.to_owned(),
                space,
                root_hash: root.to_vec(),
            }),
        );
        host.pump(self);
    }

    fn set_replicas_on_homes(&mut self, host: &mut SessionHost<'_>, on: bool, now_ms: u64) -> bool {
        let homes = if on {
            pb::ReplicaHomes::On
        } else {
            pb::ReplicaHomes::Off
        };
        host.change(
            self,
            Change::ReplicaSet(pb::ReplicaSet {
                homes: homes.into(),
                ..Default::default()
            }),
            now_ms,
        )
    }

    fn set_replica_servers(
        &mut self,
        host: &mut SessionHost<'_>,
        add: &[String],
        remove: &[String],
        now_ms: u64,
    ) -> bool {
        let homes = match host.community().map(|c| c.replicas_on_homes) {
            Some(false) => pb::ReplicaHomes::Off,
            _ => pb::ReplicaHomes::On,
        };
        host.change(
            self,
            Change::ReplicaSet(pb::ReplicaSet {
                add: add.to_vec(),
                remove: remove.to_vec(),
                homes: homes.into(),
            }),
            now_ms,
        )
    }

    fn move_to(
        &mut self,
        host: &mut SessionHost<'_>,
        server_name: &str,
        space: u64,
    ) -> Result<(), ClientError> {
        let hub = self
            .moved_away(host.community())
            .ok_or(ClientError::Malformed)?;
        let named = moose_core::address::Host::parse(server_name).ok();
        if named.as_ref() != Some(&hub.domain) || space != hub.space {
            return Err(ClientError::Malformed);
        }
        host.disconnected(self);
        let from = host.here(self);
        self.reading = None;
        self.relaying = false;
        host.reads_only(self.is_reading());
        self.server_name = hub.domain.to_string();
        self.space = space;
        host.moved_from(self, &from);
        Ok(())
    }

    fn ask_move(
        &mut self,
        host: &mut SessionHost<'_>,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
        now_ms: u64,
    ) {
        host.set_time(self, now_ms);
        let grant = pb::CopyGrant {
            hub: from.to_owned(),
            space,
            to: self.server_name.clone(),
            expires: host.now() + COPY_GRANT_SECONDS,
            member: host.identity().to_vec(),
        };
        let grant = host
            .signing_key()
            .sign(Purpose::CopyGrant, grant.encode_to_vec());
        host.request(
            self,
            Pending::MoveSpace {
                from: from.to_owned(),
                space,
            },
            Request::MoveSpace(pb::MoveSpace {
                from: from.to_owned(),
                space,
                root_hash: root.to_vec(),
                grant: Some(grant),
            }),
        );
        host.pump(self);
    }

    fn move_hub(
        &mut self,
        host: &mut SessionHost<'_>,
        domain: &str,
        space: u64,
        reason: pb::MoveReason,
        now_ms: u64,
    ) -> bool {
        let base = host.community().map_or(0, |c| c.head_sequence);
        host.change(
            self,
            Change::HubMove(pb::HubMove {
                space,
                to_domain: domain.to_owned(),
                reason: reason as i32,
                base_sequence: base,
                reachability: vec![],
            }),
            now_ms,
        )
    }

    fn fail_over(&mut self, host: &mut SessionHost<'_>, since_ms: u64, now_ms: u64) -> bool {
        host.set_time(self, now_ms);
        let since = since_ms / 1000;
        if !self.may_report(&host.view(), since) || host.fetching_entries() {
            return false;
        }
        host.request(
            self,
            Pending::GatherReports { since },
            Request::GatherReports(pb::GatherReports {}),
        );
        host.pump(self);
        true
    }

    fn leave_report(&mut self, host: &mut SessionHost<'_>, since_ms: u64, now_ms: u64) -> bool {
        host.set_time(self, now_ms);
        let since = since_ms / 1000;
        let Some(report) = self.own_report(&host.view(), since) else {
            return false;
        };
        host.request(
            self,
            Pending::LeaveReport,
            Request::LeaveReport(pb::LeaveReport {
                report: Some(report),
            }),
        );
        host.pump(self);
        true
    }

    fn keep_open(&mut self, host: &mut SessionHost<'_>, now_ms: u64) {
        host.set_time(self, now_ms);
        host.request(
            self,
            Pending::KeepOpen,
            Request::GetHead(pb::GetHead::default()),
        );
        host.pump(self);
    }

    fn may_report(&self, view: &SessionView<'_>, since: u64) -> bool {
        view.community().is_some()
            && self.signed_in
            && self.member
            && self.is_reading()
            && moose_core::address::Host::parse(self.hub_name()).is_ok()
            && view.now().saturating_sub(since) >= moose_core::community::FAILOVER_AFTER_SECONDS
    }

    fn own_report(&self, view: &SessionView<'_>, since: u64) -> Option<Signed> {
        if !self.may_report(view, since) {
            return None;
        }
        let c = view.community()?;
        let hub = moose_core::address::Host::parse(self.hub_name()).ok()?;
        Some(moose_core::community::sign_reachability(
            view.signing_key(),
            c,
            &hub,
            since,
            view.now(),
        ))
    }

    fn fail_over_again(&mut self, host: &mut SessionHost<'_>, refused: &Signed) {
        let me = host.identity().to_vec();
        let Some(Change::HubMove(m)) = crate::decode_entry(refused).and_then(|e| e.change) else {
            return;
        };
        let reports = m.reachability.iter();
        let mut reports = reports.filter_map(|r| pb::Reachability::decode(r.body.as_slice()).ok());
        let Some(own) = reports.find(|r| r.member == me) else {
            return;
        };
        if host.now() >= own.since + FAILOVER_SOON_SECONDS || host.queued_gathers() {
            return;
        }
        host.queue_request_at(
            host.now_ms() + FAILOVER_RETRY_MS,
            Pending::GatherReports { since: own.since },
            Request::GatherReports(pb::GatherReports {}),
        );
    }

    fn ask_copy_head(&mut self, host: &mut SessionHost<'_>, since: u64, reports: Vec<Signed>) {
        host.request(
            self,
            Pending::CopyHead { since, reports },
            Request::GetHead(pb::GetHead::default()),
        );
    }

    fn sign_failover(
        &mut self,
        host: &mut SessionHost<'_>,
        since: u64,
        gathered: Vec<Signed>,
        head: Option<&pb::Head>,
    ) {
        if host.fetching_entries() {
            return;
        }
        let Some(own) = self.own_report(&host.view(), since) else {
            return;
        };
        let c = match host.as_copied(self, head) {
            Ok(c) => c,
            Err(why) => return host.fail(self, None, why),
        };
        let hub = self.hub_name().to_owned();
        let me = host.identity();
        let mut others: BTreeMap<PublicKey, (u64, Signed)> = BTreeMap::new();
        for signed in gathered {
            let Ok(report) = moose_core::community::verify_reachability(&c, &signed) else {
                continue;
            };
            if report.member == me || report.hub.to_string() != hub {
                continue;
            }
            if others
                .get(&report.member)
                .is_none_or(|(at, _)| *at < report.at)
            {
                others.insert(report.member, (report.at, signed));
            }
        }
        let now = host.now();
        let move_with = |key: &SigningKey, reports: Vec<Signed>| {
            sign_entry(
                key,
                c.head_sequence + 1,
                Some(c.head_hash),
                now.max(c.head_time),
                Change::HubMove(pb::HubMove {
                    space: self.space,
                    to_domain: self.server_name.clone(),
                    reason: pb::MoveReason::Failover as i32,
                    base_sequence: c.head_sequence,
                    reachability: reports,
                }),
            )
        };
        let others: Vec<Signed> = others.into_values().map(|(_, s)| s).collect();
        let with_own = |reports: &[Signed]| -> Vec<Signed> {
            std::iter::once(own.clone())
                .chain(reports.iter().cloned())
                .collect()
        };
        let key = host.signing_key();
        let mut entry = move_with(key, with_own(&others));
        if c.clone().apply(&entry).is_err() {
            // A gathered report the move refuses (out of date by now, say)
            // costs only itself: each is tried alone beside the signer's,
            // and those the move takes are kept.
            let takes = |report: &Signed| {
                c.clone()
                    .apply(&move_with(key, with_own(std::slice::from_ref(report))))
                    .is_ok()
            };
            let kept: Vec<Signed> = others.into_iter().filter(|r| takes(r)).collect();
            entry = move_with(key, with_own(&kept));
            if !kept.is_empty() && c.clone().apply(&entry).is_err() {
                entry = move_with(key, vec![own]);
            }
        }
        if let Err(e) = c.clone().apply(&entry) {
            host.fail(self, None, change_refused(&e));
            return;
        }
        if let Err(why) = host.failover_wins(self, &c, &entry) {
            return host.fail(self, None, why);
        }
        // Nothing else is submitted while reading, so nothing is in flight.
        host.submit(self, entry, String::new());
        host.pump(self);
    }

    /// The server answered the sign-in.
    pub(crate) fn answered(&mut self) {
        self.moving_tries = 0;
    }

    /// Whether this engine only signs in for others. Where it does, that
    /// answer completes it, so this also marks the session signed in.
    pub(crate) fn signed_in_only(&mut self) -> bool {
        self.signed_in |= self.only_signs_in;
        self.only_signs_in
    }

    /// Takes what the answer says of the server.
    pub(crate) fn takes(&mut self, ready: &mut pb::Ready, now: u64) {
        self.hub_clears = ready.message_timer;
        self.max_file = ready.max_file;
        self.door = std::mem::take(&mut ready.door);
        self.server_clock.heard(ready.server_time, now);
    }

    /// The key packages the server says it holds for this device.
    pub(crate) fn holds_packages(&mut self, ready: &mut pb::Ready) {
        let last_resort = std::mem::take(&mut ready.last_resort_held);
        self.packages_held = (last_resort, ready.key_packages_held);
    }

    /// Holds the answer until what the groups held still need is known.
    pub(crate) fn wait_to_switch(
        &mut self,
        ready: pb::Ready,
        log: Community,
        tracker: ReaderTracker,
    ) {
        self.before_switch = Some(Box::new(BeforeSwitch {
            ready,
            log,
            tracker,
            left: 0,
        }));
    }

    pub(crate) fn before_switch(&mut self) -> Option<&mut BeforeSwitch> {
        self.before_switch.as_deref_mut()
    }

    /// One question asked before switching is done with: the answer to go on
    /// with, once all are.
    pub(crate) fn one_answered(&mut self) -> Option<pb::Ready> {
        let mut ahead = self.before_switch.take()?;
        if ahead.left > 1 {
            ahead.left -= 1;
            self.before_switch = Some(ahead);
            None
        } else {
            Some(ahead.ready)
        }
    }

    fn resume_setup(&mut self, intent: Intent) {
        if self.member && matches!(intent, Intent::Found { .. } | Intent::Start { .. }) {
            self.intent = intent;
        }
    }

    fn pin_root(&mut self, root: moose_core::community::Hash) {
        self.pinned_root = Some(root);
    }

    pub(crate) fn wrong_root(&self, root: &[u8]) -> bool {
        self.pinned_root
            .is_some_and(|pinned| pinned.as_slice() != root)
    }

    fn head_request(&self) -> pb::GetHead {
        match &self.intent {
            Intent::Join { invite_code } if !invite_code.is_empty() => pb::GetHead {
                invite_code_hash: moose_core::community::invite_code_hash(invite_code).to_vec(),
            },
            _ => pb::GetHead::default(),
        }
    }

    pub(crate) fn clear_before_switch(&mut self) {
        self.before_switch = None;
    }

    pub(crate) fn clear_published(&mut self) {
        self.published = false;
        self.packages_dated = None;
    }

    pub(crate) fn intent(&self) -> &Intent {
        &self.intent
    }

    pub(crate) fn replace_intent(&mut self, intent: Intent) -> Intent {
        std::mem::replace(&mut self.intent, intent)
    }

    /// Was a member and no longer is.
    pub(crate) fn removed(&self) -> bool {
        self.removed
    }

    pub(crate) fn only_signs_in(&self) -> bool {
        self.only_signs_in
    }

    /// Whether the hub is reached through this device's home.
    pub(crate) fn relaying(&self) -> bool {
        self.relaying
    }

    /// While reading a replica or relaying: the server and space this
    /// conversation was followed at before.
    pub(crate) fn reading(&self) -> Option<&(String, u64)> {
        self.reading.as_ref()
    }

    pub(crate) fn relays_posts(&self) -> bool {
        self.relays
    }

    pub(crate) fn published(&self) -> bool {
        self.published
    }

    pub(crate) fn packages_dated(&self) -> Option<(u64, u64)> {
        self.packages_dated
    }

    pub(crate) fn packages_held(&self) -> &(Vec<u8>, u32) {
        &self.packages_held
    }

    pub(crate) fn old_packages(&self) -> bool {
        self.old_packages
    }

    pub(crate) fn offered_version(&self) -> u64 {
        self.offered_version
    }

    pub(crate) fn offered_fork(&self) -> Option<[u8; 32]> {
        self.offered_fork
    }

    pub(crate) fn pinned_root(&self) -> Option<moose_core::community::Hash> {
        self.pinned_root
    }

    /// One more refusal of a conversation still on its way: how many came in a
    /// row.
    pub(crate) fn count_moving_try(&mut self) -> u8 {
        self.moving_tries = self.moving_tries.saturating_add(1);
        self.moving_tries
    }

    pub(crate) fn hub_clears(&self) -> bool {
        self.hub_clears
    }

    pub(crate) fn max_file(&self) -> u64 {
        self.max_file
    }

    pub(crate) fn door(&self) -> Option<&str> {
        Some(self.door.as_str()).filter(|door| !door.is_empty())
    }

    pub(crate) fn clear_door(&mut self) {
        self.door.clear();
    }

    pub(crate) fn set_old_packages(&mut self, old: bool) {
        self.old_packages = old;
    }

    pub(crate) fn set_offered_version(&mut self, version: u64) {
        self.offered_version = version;
    }

    pub(crate) fn set_offered_fork(&mut self, fork: Option<[u8; 32]>) {
        self.offered_fork = fork;
    }

    pub(crate) fn set_signed_in(&mut self, signed_in: bool) {
        self.signed_in = signed_in;
    }

    pub(crate) fn set_member(&mut self, member: bool) {
        self.member = member;
    }

    pub(crate) fn set_removed(&mut self, removed: bool) {
        self.removed = removed;
    }

    pub(crate) fn set_relays(&mut self, relays: bool) {
        self.relays = relays;
    }

    pub(crate) fn set_published(&mut self, published: bool) {
        self.published = published;
    }

    pub(crate) fn set_packages_dated(&mut self, dated: Option<(u64, u64)>) {
        self.packages_dated = dated;
    }

    /// The date of the relayed request `id`, signed at `clock_ms`, which is
    /// remembered until its answer.
    pub(crate) fn dated_relayed_request(
        &mut self,
        id: u64,
        clock_ms: u64,
        tries: u8,
    ) -> dates::Dated {
        let dated = self.request_dates.next(clock_ms, tries);
        self.relay_dated.insert(id, dated);
        dated
    }

    pub(crate) fn take_relay_date(&mut self, id: u64) -> Option<dates::Dated> {
        self.relay_dated.remove(&id)
    }

    pub(crate) fn relay_date_taken(&mut self, dated: dates::Dated) {
        self.request_dates.was_taken(dated);
    }

    pub(crate) fn relay_date_refused(&mut self, dated: dates::Dated, clock_ms: u64) -> bool {
        self.request_dates.was_refused(dated, clock_ms)
    }

    pub(crate) fn clear_relay_dates(&mut self) {
        self.relay_dated.clear();
    }

    /// What the clock nobody sets says now.
    pub(crate) fn clocks_run(&mut self, now_ms: u64, steady_ms: u64) {
        self.server_clock.runs(now_ms, steady_ms);
        self.request_dates.runs(now_ms, steady_ms);
    }

    pub(crate) fn server_clock(&self) -> &ServerClock {
        &self.server_clock
    }

    pub(crate) fn server_clock_mut(&mut self) -> &mut ServerClock {
        &mut self.server_clock
    }

    pub(crate) fn profile_key(&self) -> &Vec<u8> {
        &self.profile_key
    }

    pub(crate) fn set_profile_key(&mut self, key: Vec<u8>) {
        self.profile_key = key;
    }

    /// The profile key, which the session then no longer holds.
    pub(crate) fn take_profile_key(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.profile_key)
    }

    /// When the person is to be told that what they wrote waits for the log to
    /// list this device.
    pub(crate) fn unlisted_due_at(&self) -> Option<u64> {
        self.unlisted_at.filter(|&at| at != 0)
    }

    /// Nothing waits for the log to list this device, as far as is known.
    pub(crate) fn forget_unlisted(&mut self) {
        self.unlisted_at = None;
    }

    /// Something waits: the person is told at `at`, unless a time is set
    /// already.
    pub(crate) fn unlisted_told_at(&mut self, at: u64) {
        self.unlisted_at.get_or_insert(at);
    }

    /// Where something still waits, notes that the person is told now.
    #[must_use]
    pub(crate) fn tell_unlisted(&mut self) -> Option<ToTell> {
        self.unlisted_at.as_mut().map(|at| {
            *at = 0;
            ToTell
        })
    }

    #[cfg(test)]
    pub(crate) fn unlisted_at(&self) -> Option<u64> {
        self.unlisted_at
    }

    /// For tests of what reading a replica changes.
    #[cfg(test)]
    pub(crate) fn seem_reading(&mut self, reading: Option<(String, u64)>) {
        self.reading = reading;
    }

    #[cfg(test)]
    pub(crate) fn seem_relaying(&mut self, relaying: bool) {
        self.relaying = relaying;
    }

    #[cfg(test)]
    pub(crate) fn seem_holding_packages(&mut self, held: (Vec<u8>, u32)) {
        self.packages_held = held;
    }
}

/// The person is to be told that what they wrote waits.
#[must_use = "the person is to be told"]
pub(crate) struct ToTell;

impl Engine {
    // Session methods can enqueue requests, events and changes, switch
    // connections and submit. Host calls swap the state back before entering
    // the engine, and app-facing calls pump after the state is put back.
    fn with_session<T>(&mut self, f: impl FnOnce(&mut Session, &mut SessionHost<'_>) -> T) -> T {
        let mut session = std::mem::take(&mut self.session);
        let result = f(&mut session, &mut SessionHost::new(self));
        self.session = session;
        result
    }

    /// An engine for a space other than the community (a conversation),
    /// which [`Engine::open_space`] opens once space 0's engine has
    /// signed in on the same connection.
    pub fn in_space(
        keys: crate::Keys,
        server_name: &str,
        space: u64,
        intent: Intent,
    ) -> Result<Self, ClientError> {
        let mut engine = Self::new(keys, server_name, intent)?;
        engine.session.set_space(space);
        Ok(engine)
    }

    pub fn space(&self) -> u64 {
        self.session.space()
    }

    /// Makes this space 0 engine sign in only, for the other spaces on its
    /// connection: it reads and writes nothing of the server's community,
    /// whose log moved it to another hub, where another engine follows it.
    pub fn sign_in_only(&mut self) {
        self.session.sign_in_only();
    }

    /// Opens this engine's space on a connection space 0's engine has
    /// signed in on; its answer signs this engine in. A conversation whose
    /// log names another hub raises [`Event::Moved`] instead.
    pub fn open_space(&mut self, now_ms: u64) {
        self.with_session(|session, host| session.open_space(host, now_ms));
    }

    pub(crate) fn hub_name(&self) -> &str {
        self.session.hub_name()
    }

    pub(crate) fn hub_space(&self) -> u64 {
        self.session.hub_space()
    }

    /// The hub this conversation's log names, if it isn't this engine's
    /// server and space (the ones left, while reading a replica).
    pub(crate) fn moved_away(&self) -> Option<Hub> {
        self.session.moved_away(self.community.as_ref())
    }

    /// Reads this conversation or community from a replica, `space` on
    /// `server_name` (a member's home or a server its log names that
    /// keeps one, [`Engine::ask_replica`]), while its hub can't be
    /// reached: call [`Engine::open_space`] on that server's connection
    /// next. Everything read is checked as it is from the hub (entries
    /// against the log held, messages by their groups); nothing is
    /// written, and a text sent meanwhile fails at once.
    /// [`Engine::back_to_hub`] returns, to space 0 for a community at its
    /// founding server, signed in on its connection again. Refused for a
    /// log not yet held, and while reading.
    pub fn read_at(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        self.with_session(|session, host| session.read_at(host, server_name, space))
    }

    /// Reaches this conversation's hub through this device's home,
    /// `server_name`, which keeps its replica `space`: every request goes
    /// signed for the hub in a `ToHub` frame on the replica's space there,
    /// and the hub's answers and events come back, so the device needs no
    /// connection of its own to the hub. Call [`Engine::open_space`] on the
    /// home's connection next; [`Event::RelayEnded`] says when the relay
    /// ends, and [`Engine::back_to_hub`] returns. Refused as
    /// [`Engine::read_at`] is.
    pub fn relay_through(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        self.with_session(|session, host| session.relay_through(host, server_name, space))
    }

    /// Whether this engine reaches its hub through its home
    /// ([`Engine::relay_through`]).
    pub fn is_relayed(&self) -> bool {
        self.session.relaying()
    }

    /// Stops reading a replica ([`Engine::read_at`]) or relaying through
    /// the home ([`Engine::relay_through`]) and returns to the
    /// conversation's hub: call [`Engine::open_space`] on its connection
    /// next. A relay's end goes out first: send this engine's frames on
    /// the home's connection before opening it at the hub. False when
    /// neither.
    pub fn back_to_hub(&mut self) -> bool {
        self.with_session(|session, host| session.back_to_hub(host))
    }

    /// Whether this engine reads a replica ([`Engine::read_at`]), and
    /// sends nothing.
    pub fn is_reading(&self) -> bool {
        self.session.is_reading()
    }

    /// Asks this server (space 0's engine) to keep a replica of the
    /// conversation hosted at `from` as `space`, whose founding entry is
    /// `root`, for its members at home here to read when the hub can't be
    /// reached; [`Event::ReplicaProgress`] says how far it got, or
    /// [`Event::ReplicaRefused`] why it keeps none.
    pub fn ask_replica(
        &mut self,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
        now_ms: u64,
    ) {
        self.with_session(|session, host| session.ask_replica(host, from, space, root, now_ms));
    }

    /// Signs the change that turns this conversation's replicas on its
    /// members' homes on or off (any member may); off, its history is on
    /// its hub alone, and the homes delete theirs.
    pub fn set_replicas_on_homes(&mut self, on: bool, now_ms: u64) -> bool {
        self.with_session(|session, host| session.set_replicas_on_homes(host, on, now_ms))
    }

    /// Signs the change that adds `add` to the servers keeping copies of
    /// this conversation besides its members' homes, and removes `remove`
    /// (any member may); copies on homes stay as they are. A server added
    /// copies it only if it shares a network with the hub.
    pub fn set_replica_servers(&mut self, add: &[String], remove: &[String], now_ms: u64) -> bool {
        self.with_session(|session, host| session.set_replica_servers(host, add, remove, now_ms))
    }

    /// Follows this conversation to the hub its log names, `server_name`
    /// and `space` there, keeping its log, groups and keys: call
    /// [`Engine::open_space`] on that server's connection next. Refused
    /// for any other server or space, since only the log says where it is.
    pub fn move_to(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        self.with_session(|session, host| session.move_to(host, server_name, space))
    }

    /// Asks this server (space 0's engine) to copy the conversation
    /// hosted at `from` as `space`, whose founding entry is `root`, for a
    /// move here; [`Event::MoveProgress`] says how far it got. Ask again
    /// until it is ready. It carries this member's grant to copy it here,
    /// for a week, which a server that is no member's home needs.
    pub fn ask_move(
        &mut self,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
        now_ms: u64,
    ) {
        self.with_session(|session, host| session.ask_move(host, from, space, root, now_ms));
    }

    /// Signs and submits the move of this conversation to `domain`, where
    /// a copy is ready as `space` ([`Engine::ask_move`]). Once it lands,
    /// [`Event::Moved`] follows; a refusal raises [`Event::MoveRefused`].
    /// `reason` is `Manual` for a person's choice, `Placement` for
    /// [`Engine::hub_choice`]'s.
    pub fn move_hub(
        &mut self,
        domain: &str,
        space: u64,
        reason: pb::MoveReason,
        now_ms: u64,
    ) -> bool {
        self.with_session(|session, host| session.move_hub(host, domain, space, reason, now_ms))
    }

    /// While reading a copy of this conversation ([`Engine::read_at`]: the
    /// replica at this device's home, or one a server keeps for the hub's
    /// network) because its hub can't be reached: asks the copy's server
    /// for the reports other members left there and at the other servers
    /// the log names (`GatherReports`), then signs this member's report
    /// that the hub has been out of reach since `since_ms`, and the
    /// failover move to the copy carrying it and the gathered reports that
    /// verify and the move takes (its own alone where the server gathers
    /// none, or the move takes none of them), and submits it to the copy's server, which
    /// takes it once it too has found the hub out of reach for 15 minutes.
    /// Once it lands, [`Event::Moved`] follows to the copy, now the hub; a
    /// refusal raises [`Event::Failed`]. False, sending nothing, unless
    /// reading a copy as a member with the whole log, or with the report
    /// under 15 minutes.
    pub fn fail_over(&mut self, since_ms: u64, now_ms: u64) -> bool {
        self.with_session(|session, host| session.fail_over(host, since_ms, now_ms))
    }

    /// While reading a copy of this conversation because its hub has been
    /// out of reach since `since_ms`, 15 minutes or more: signs this
    /// member's report of it and leaves it with the copy's server
    /// (`LeaveReport`), which keeps it an hour, so a member failing over
    /// elsewhere can carry it. False, sending nothing, unless reading a
    /// copy as a member, or with the report under 15 minutes.
    pub fn leave_report(&mut self, since_ms: u64, now_ms: u64) -> bool {
        self.with_session(|session, host| session.leave_report(host, since_ms, now_ms))
    }

    /// Asks the server for its head, answer unread, so a connection that has
    /// sent nothing else in a while isn't closed as idle: the server closes
    /// one silent for 120 seconds, and a browser can't send a WebSocket
    /// ping.
    pub fn keep_open(&mut self, now_ms: u64) {
        self.with_session(|session, host| session.keep_open(host, now_ms));
    }

    pub(crate) fn fail_over_again(&mut self, refused: &Signed) {
        self.with_session(|session, host| session.fail_over_again(host, refused));
    }

    pub(crate) fn ask_copy_head(&mut self, since: u64, reports: Vec<Signed>) {
        self.with_session(|session, host| session.ask_copy_head(host, since, reports));
    }

    pub(crate) fn sign_failover(
        &mut self,
        since: u64,
        gathered: Vec<Signed>,
        head: Option<&pb::Head>,
    ) {
        self.with_session(|session, host| session.sign_failover(host, since, gathered, head));
    }

    /// Gives an engine restored as a member the [`Intent::Found`] or
    /// [`Intent::Start`] that founded its community or conversation, while
    /// the app has not yet seen the setup done ([`Engine::is_set_up`]):
    /// once caught up, it submits the channels and invites the log lacks.
    /// The engine keeps those only in memory until they land, so restored
    /// it would sign in only, and what a restart cut off after the
    /// founding would never be sent. Ignored for any other intent, or by a
    /// non-member, whose founding the app starts again.
    pub fn resume_setup(&mut self, intent: Intent) {
        self.session.resume_setup(intent);
    }

    /// Takes only a community whose founding entry hashes to `root`, as
    /// the invite link (or the saved server list) named it.
    pub fn pin_root(&mut self, root: moose_core::community::Hash) {
        self.session.pin_root(root);
    }

    pub(crate) fn head_request(&self) -> pb::GetHead {
        self.session.head_request()
    }

    /// Whether this server deletes messages by their timer, as it said when
    /// this device signed in.
    pub fn hub_clears(&self) -> bool {
        self.session.hub_clears()
    }

    /// The largest file this server takes, in bytes before padding, as it said
    /// when this device signed in; 0 where it hasn't said.
    pub fn max_file(&self) -> u64 {
        self.session.max_file()
    }

    /// The secret path a private server's addresses start with, as it said
    /// when this device signed in; none anywhere else. Kept out of logs and
    /// of this engine's saved state.
    pub fn door(&self) -> Option<&str> {
        self.session.door()
    }

    /// Before a frame or a tick at `now_ms`: what a clock nobody sets, from
    /// whatever start, says then (ms). By it the engine notices that this
    /// device's was set anew, and doesn't go by what it knew of the server's.
    pub fn steady(&mut self, now_ms: u64, steady_ms: u64) {
        self.session.clocks_run(now_ms, steady_ms);
    }

    // -- Crate-internal access to the session state ---------------------------

    pub(crate) fn signed_in(&self) -> bool {
        self.session.signed_in()
    }

    pub(crate) fn member(&self) -> bool {
        self.session.member()
    }

    pub(crate) fn removed(&self) -> bool {
        self.session.removed()
    }

    pub(crate) fn relaying(&self) -> bool {
        self.session.relaying()
    }

    pub(crate) fn relays_posts(&self) -> bool {
        self.session.relays_posts()
    }

    pub(crate) fn packages_dated(&self) -> Option<(u64, u64)> {
        self.session.packages_dated()
    }

    pub(crate) fn set_member(&mut self, member: bool) {
        self.session.set_member(member);
    }

    pub(crate) fn set_relays(&mut self, relays: bool) {
        self.session.set_relays(relays);
    }

    pub(crate) fn clear_published(&mut self) {
        self.session.clear_published();
    }
}

#[cfg(test)]
mod tests {
    use moose_core::address::Address;
    use moose_core::identity::{DocumentContent, RecoveryKey, sign_document};

    use super::*;

    /// A log of its founding entry alone.
    fn founded() -> Community {
        let owner = SigningKey::generate();
        let document = sign_document(
            &owner,
            &DocumentContent {
                recovery: RecoveryKey::generate().public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![],
                revoked: vec![],
                version: 1,
            },
        );
        let found = pb::Found {
            name: "Friends".into(),
            owner_document: Some(document),
            ..Default::default()
        };
        let first = sign_entry(&owner, 0, None, 1000, Change::Found(found));
        Community::replay(&[first]).unwrap()
    }

    #[test]
    fn a_log_read_ahead_is_told_apart_from_the_servers() {
        let log = founded();
        let (sequence, hash) = (log.head_sequence, log.head_hash.to_vec());
        let ahead = BeforeSwitch {
            ready: pb::Ready::default(),
            log,
            tracker: ReaderTracker::default(),
            left: 0,
        };
        let at = |sequence, hash| {
            ahead.against(&pb::Head {
                sequence,
                hash,
                ..Default::default()
            })
        };
        assert!(matches!(
            at(sequence + 1, hash.clone()),
            Ahead::Short(after) if after == sequence
        ));
        assert!(matches!(at(sequence, hash), Ahead::There { same: true }));
        assert!(matches!(
            at(sequence, vec![0; 32]),
            Ahead::There { same: false }
        ));
    }
}
