//! Session: this engine's sign-in, the server and space it follows, and
//! whether it reads a replica or reaches its hub through its home.
//!
//! The connection's server name, space, replica and relay state, what signing
//! in leads to and whether this device is signed in or a member, the server's
//! ready state and key packages, the documents offered to the app and the dates
//! of relayed requests are private here. What the session logic decides by is lent to it ([`Around`]), and what
//! it asks and tells goes to [`Out`]. Where the connection is dropped or what
//! was asked is sent in the middle, a method stops there. The engine's part is
//! in `engine/session.rs`.

use std::collections::BTreeMap;

use moose_core::community::{Community, Hub, Id, sign_entry};
use moose_core::keys::{PublicKey, Purpose, SigningKey};
use moose_e2ee::encryption::ReaderTracker;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, client_frame::Request, community_entry::Change};

use crate::ServerClock;
use crate::out::{Clock, Out};
use crate::{
    COPY_GRANT_SECONDS, ClientError, Event, FAILOVER_RETRY_MS, FAILOVER_SOON_SECONDS, Intent,
    LATEST_SECONDS, Pending, change_refused,
};

mod dates;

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
    /// The largest file of a library channel, and the most in one release.
    max_library_file: u64,
    max_release_files: u32,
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
            max_library_file: 0,
            max_release_files: 0,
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

/// What the session goes by, and may not change.
pub(crate) struct Around<'a> {
    pub(crate) community: Option<&'a Community>,
    /// This identity's key: a report and a grant are signed with it.
    pub(crate) identity: &'a SigningKey,
    /// Entries were asked for and haven't come: the log held may be short.
    pub(crate) fetching: bool,
    /// The time as last given.
    pub(crate) clock: Clock,
}

impl Around<'_> {
    /// The change that adds `add` to the servers keeping copies of this
    /// conversation and removes `remove`, leaving the copies on homes as the
    /// log has them.
    pub(crate) fn replica_servers(&self, add: &[String], remove: &[String]) -> Change {
        let homes = match self.community.map(|c| c.replicas_on_homes) {
            Some(false) => pb::ReplicaHomes::Off,
            _ => pb::ReplicaHomes::On,
        };
        Change::ReplicaSet(pb::ReplicaSet {
            add: add.to_vec(),
            remove: remove.to_vec(),
            homes: homes.into(),
        })
    }

    /// The change that moves this conversation to `domain`, as `space` there,
    /// from the log's head.
    pub(crate) fn hub_move(&self, domain: &str, space: u64, reason: pb::MoveReason) -> Change {
        let base = self.community.map_or(0, |c| c.head_sequence);
        Change::HubMove(pb::HubMove {
            space,
            to_domain: domain.to_owned(),
            reason: reason as i32,
            base_sequence: base,
            reachability: vec![],
        })
    }
}

/// The change that turns the replicas on members' homes on or off.
pub(crate) fn replicas_on_homes(on: bool) -> Change {
    let homes = if on {
        pb::ReplicaHomes::On
    } else {
        pb::ReplicaHomes::Off
    };
    Change::ReplicaSet(pb::ReplicaSet {
        homes: homes.into(),
        ..Default::default()
    })
}

/// Something was asked, and is to be sent now.
#[must_use = "what was asked is still to be sent"]
pub(crate) struct Asked;

/// The server and space to go back to from a copy, once the connection to it
/// is dropped ([`Session::back_at`]).
#[must_use = "the session is still to go back"]
pub(crate) struct Left {
    hub: String,
    space: u64,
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

    pub(crate) fn sign_in_only(&mut self) {
        self.only_signs_in = true;
    }

    pub(crate) fn opens_own_space(&self) -> bool {
        self.space != 0 && !self.relaying
    }

    /// This conversation's own server: the one left while reading a replica
    /// or relaying (`server_name` is then the replica's), else
    /// `server_name`.
    pub(crate) fn hub_name(&self) -> &str {
        self.reading
            .as_ref()
            .map_or(&self.server_name, |(hub, _)| hub)
    }

    /// This conversation's space at its own server ([`Session::hub_name`]).
    pub(crate) fn hub_space(&self) -> u64 {
        self.reading
            .as_ref()
            .map_or(self.space, |(_, space)| *space)
    }

    /// The hub this conversation's log names, if it isn't this engine's
    /// server and space (the ones left, while reading a replica).
    pub(crate) fn moved_away(&self, community: Option<&Community>) -> Option<Hub> {
        let hub = community?.hub.clone()?;
        let space = self
            .reading
            .as_ref()
            .map_or(self.space, |(_, space)| *space);
        let here = moose_core::address::Host::parse(self.hub_name()).ok();
        (here.as_ref() != Some(&hub.domain) || hub.space != space).then_some(hub)
    }

    /// Asks to open this space, or tells that it moved. Space 0 is signed in
    /// to, not opened.
    #[must_use]
    pub(crate) fn open_space(&self, around: &Around<'_>, out: &mut Out) -> Option<Asked> {
        if let Some(hub) = self.moved_away(around.community) {
            out.tell(Event::Moved {
                domain: hub.domain.to_string(),
                space: hub.space,
            });
            return None;
        }
        (self.space != 0).then(|| {
            out.ask(Pending::Auth, Request::OpenSpace(pb::OpenSpace {}));
            Asked
        })
    }

    /// Whether a replica at `server_name` may be read.
    pub(crate) fn may_read_at(
        &self,
        around: &Around<'_>,
        server_name: &str,
    ) -> Result<(), ClientError> {
        if self.reading.is_some()
            || around.community.is_none()
            || self.moved_away(around.community).is_some()
            || moose_core::address::Host::parse(server_name).is_err()
        {
            return Err(ClientError::Malformed);
        }
        Ok(())
    }

    /// Follows the replica, `space` on `server_name`, from now on, once the
    /// connection to the hub is dropped.
    pub(crate) fn reads_at(&mut self, out: &mut Out, server_name: &str, space: u64) {
        let hub = std::mem::replace(&mut self.server_name, server_name.to_owned());
        let hub_space = std::mem::replace(&mut self.space, space);
        self.reading = Some((hub, hub_space));
        out.requests.set_reads_only(self.is_reading());
    }

    /// Whether the hub may be reached through the home. A home relays
    /// conversations it keeps replicas of, never a community.
    pub(crate) fn may_relay(&self, around: &Around<'_>) -> Result<(), ClientError> {
        let community = |c: &Community| !c.is_conversation();
        if self.space == 0 || around.community.is_some_and(community) {
            return Err(ClientError::Malformed);
        }
        Ok(())
    }

    /// The replica read is at the home, which passes every request on.
    pub(crate) fn starts_relaying(&mut self, out: &mut Out) {
        self.relaying = true;
        out.requests.set_reads_only(self.is_reading());
    }

    /// Starts back from a replica or a relay, whose end goes out. The server
    /// and space stay until the connection there is dropped.
    #[must_use]
    pub(crate) fn leaves_copy(&mut self, out: &mut Out) -> Option<Left> {
        let (hub, space) = self.reading.take()?;
        let relayed = std::mem::take(&mut self.relaying);
        out.requests.set_reads_only(self.is_reading());
        if relayed {
            out.frame(
                pb::ClientFrame {
                    request_id: 0,
                    space: self.space,
                    request: Some(Request::ToHub(pb::ToHub::default())),
                }
                .encode_to_vec(),
            );
        }
        Some(Left { hub, space })
    }

    pub(crate) fn back_at(&mut self, left: Left) {
        self.server_name = left.hub;
        self.space = left.space;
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

    pub(crate) fn ask_replica(
        &self,
        out: &mut Out,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
    ) {
        out.ask(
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
    }

    /// The hub this conversation's log names, if it is `server_name` and
    /// `space`, where it may then be followed to.
    pub(crate) fn may_move_to(
        &self,
        around: &Around<'_>,
        server_name: &str,
        space: u64,
    ) -> Result<Hub, ClientError> {
        let hub = self
            .moved_away(around.community)
            .ok_or(ClientError::Malformed)?;
        let named = moose_core::address::Host::parse(server_name).ok();
        if named.as_ref() != Some(&hub.domain) || space != hub.space {
            return Err(ClientError::Malformed);
        }
        Ok(hub)
    }

    /// Follows `hub` from now on, once the connection left is dropped.
    pub(crate) fn moves_to(&mut self, out: &mut Out, hub: &Hub) {
        self.reading = None;
        self.relaying = false;
        out.requests.set_reads_only(self.is_reading());
        self.server_name = hub.domain.to_string();
        self.space = hub.space;
    }

    pub(crate) fn ask_move(
        &self,
        around: &Around<'_>,
        out: &mut Out,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
    ) {
        let grant = pb::CopyGrant {
            hub: from.to_owned(),
            space,
            to: self.server_name.clone(),
            expires: around.clock.now + COPY_GRANT_SECONDS,
            member: around.identity.public().to_vec(),
        };
        let grant = around
            .identity
            .sign(Purpose::CopyGrant, grant.encode_to_vec());
        out.ask(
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
    }

    /// Asks for the reports other members left, where a failover may be due.
    #[must_use]
    pub(crate) fn fail_over(
        &self,
        around: &Around<'_>,
        out: &mut Out,
        since_ms: u64,
    ) -> Option<Asked> {
        let since = since_ms / 1000;
        if !self.may_report(around, since) || around.fetching {
            return None;
        }
        out.ask(
            Pending::GatherReports { since },
            Request::GatherReports(pb::GatherReports {}),
        );
        Some(Asked)
    }

    #[must_use]
    pub(crate) fn leave_report(
        &self,
        around: &Around<'_>,
        out: &mut Out,
        since_ms: u64,
    ) -> Option<Asked> {
        let since = since_ms / 1000;
        let report = self.own_report(around, since)?;
        out.ask(
            Pending::LeaveReport,
            Request::LeaveReport(pb::LeaveReport {
                report: Some(report),
            }),
        );
        Some(Asked)
    }

    pub(crate) fn keep_open(&self, out: &mut Out) {
        out.ask(Pending::KeepOpen, Request::GetHead(pb::GetHead::default()));
    }

    fn may_report(&self, around: &Around<'_>, since: u64) -> bool {
        around.community.is_some()
            && self.signed_in
            && self.member
            && self.is_reading()
            && moose_core::address::Host::parse(self.hub_name()).is_ok()
            && around.clock.now.saturating_sub(since)
                >= moose_core::community::FAILOVER_AFTER_SECONDS
    }

    fn own_report(&self, around: &Around<'_>, since: u64) -> Option<Signed> {
        if !self.may_report(around, since) {
            return None;
        }
        let c = around.community?;
        let hub = moose_core::address::Host::parse(self.hub_name()).ok()?;
        Some(moose_core::community::sign_reachability(
            around.identity,
            c,
            &hub,
            since,
            around.clock.now,
        ))
    }

    pub(crate) fn fail_over_again(&self, around: &Around<'_>, out: &mut Out, refused: &Signed) {
        let me = around.identity.public().to_vec();
        let Some(Change::HubMove(m)) = crate::decode_entry(refused).and_then(|e| e.change) else {
            return;
        };
        let reports = m.reachability.iter();
        let mut reports = reports.filter_map(|r| pb::Reachability::decode(r.body.as_slice()).ok());
        let Some(own) = reports.find(|r| r.member == me) else {
            return;
        };
        let gathers =
            |(_, p, _): &(u64, Pending, Request)| matches!(p, Pending::GatherReports { .. });
        if around.clock.now >= own.since + FAILOVER_SOON_SECONDS
            || out.requests.queued_requests().iter().any(gathers)
        {
            return;
        }
        out.ask_at(
            around.clock.now_ms + FAILOVER_RETRY_MS,
            Pending::GatherReports { since: own.since },
            Request::GatherReports(pb::GatherReports {}),
        );
    }

    pub(crate) fn ask_copy_head(&self, out: &mut Out, since: u64, reports: Vec<Signed>) {
        out.ask(
            Pending::CopyHead { since, reports },
            Request::GetHead(pb::GetHead::default()),
        );
    }

    /// This member's report that the hub has been out of reach, where a
    /// failover may be signed with it: never from a log that may be short.
    pub(crate) fn failover_report(&self, around: &Around<'_>, since: u64) -> Option<Signed> {
        if around.fetching {
            return None;
        }
        self.own_report(around, since)
    }

    /// The failover move from `c`, the log as the copy holds it, carrying
    /// `own` and the `gathered` reports that verify and that the move takes;
    /// an error says what to tell the person.
    pub(crate) fn failover_entry(
        &self,
        around: &Around<'_>,
        c: &Community,
        own: Signed,
        gathered: Vec<Signed>,
    ) -> Result<Signed, String> {
        let hub = self.hub_name().to_owned();
        let me = around.identity.public();
        let mut others: BTreeMap<PublicKey, (u64, Signed)> = BTreeMap::new();
        for signed in gathered {
            let Ok(report) = moose_core::community::verify_reachability(c, &signed) else {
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
        let now = around.clock.now;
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
        let key = around.identity;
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
            return Err(change_refused(&e));
        }
        Ok(entry)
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
        self.max_library_file = ready.max_library_file;
        self.max_release_files = ready.max_release_files;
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

    pub(crate) fn resume_setup(&mut self, intent: Intent) {
        if self.member && matches!(intent, Intent::Found { .. } | Intent::Start { .. }) {
            self.intent = intent;
        }
    }

    pub(crate) fn pin_root(&mut self, root: moose_core::community::Hash) {
        self.pinned_root = Some(root);
    }

    pub(crate) fn wrong_root(&self, root: &[u8]) -> bool {
        self.pinned_root
            .is_some_and(|pinned| pinned.as_slice() != root)
    }

    pub(crate) fn head_request(&self) -> pb::GetHead {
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

    /// When a join is dated: once refused, as late as the server takes it,
    /// which is no earlier than any change it holds; by this device's own
    /// clock no later than one some minutes behind the server's would say.
    pub(crate) fn joins_at(&self, clock: Clock, late: bool) -> u64 {
        if late {
            let latest = self
                .server_clock
                .at(clock.now)
                .saturating_add(LATEST_SECONDS);
            latest.clamp(clock.now, clock.now + 2 * LATEST_SECONDS)
        } else {
            clock.now
        }
    }

    /// Raises [`Event::OwnDocument`] for `document` where it is this
    /// identity's and newer than `own`, this device's, once per version; or at
    /// `own`'s version and different from it, once per such document.
    pub(crate) fn offer_document(
        &mut self,
        identity: &SigningKey,
        own: &Signed,
        document: Signed,
        out: &mut Out,
    ) {
        let Ok(d) = moose_core::identity::verify_document(&document) else {
            return;
        };
        if d.identity_key != identity.public() {
            return;
        }
        let own_version = moose_core::identity::verify_document(own).map_or(0, |held| held.version);
        if d.version > own_version && d.version > self.offered_version {
            self.offered_version = d.version;
            out.tell(Event::OwnDocument { document });
        } else if d.version == own_version
            && document != *own
            && self.offered_fork != Some(d.digest)
        {
            self.offered_fork = Some(d.digest);
            out.tell(Event::OwnDocument { document });
        }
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

    pub(crate) fn max_library_file(&self) -> u64 {
        self.max_library_file
    }

    pub(crate) fn max_release_files(&self) -> u32 {
        self.max_release_files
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

    /// A copy is read and left by the session alone: what it may do follows
    /// from where it reads.
    #[test]
    fn a_copy_is_read_relayed_to_and_left_by_what_the_session_is_lent_alone() {
        const SINCE_MS: u64 = 1_000_000;
        let (log, identity) = (founded(), SigningKey::generate());
        let now = SINCE_MS / 1000 + moose_core::community::FAILOVER_AFTER_SECONDS;
        let around = |community, fetching| Around {
            community,
            identity: &identity,
            fetching,
            clock: Clock {
                now,
                now_ms: now * 1000,
                set_back_ms: 0,
            },
        };
        let (held, unheld) = (around(Some(&log), false), around(None, false));
        let mut session = Session::new("hub.example", Intent::SignIn);
        session.set_space(3);
        session.seem_signed_in();
        session.set_member(true);
        let mut out = Out::default();
        let at = |s: &Session| (s.server_name().to_owned(), s.space());

        // Only with the log, and once.
        assert!(session.may_read_at(&unheld, "home.example").is_err());
        assert!(session.may_read_at(&held, "home.example").is_ok());
        assert!(session.fail_over(&held, &mut out, SINCE_MS).is_none());
        session.reads_at(&mut out, "home.example", 9);
        assert_eq!(at(&session), ("home.example".into(), 9));
        assert!(session.may_read_at(&held, "home.example").is_err());
        assert!(out.requests.reads_only());

        // A failover takes the whole log and a hub long out of reach.
        let fetching = around(Some(&log), true);
        assert!(session.fail_over(&fetching, &mut out, SINCE_MS).is_none());
        let later = SINCE_MS + 1000;
        assert!(session.fail_over(&held, &mut out, later).is_none());
        assert!(out.requests.queued_requests().is_empty());
        assert!(session.fail_over(&held, &mut out, SINCE_MS).is_some());
        assert_eq!(out.requests.queued_requests().len(), 1);

        // Through the home it is written to, and none is due.
        session.starts_relaying(&mut out);
        assert!(!out.requests.reads_only());
        assert!(session.fail_over(&held, &mut out, SINCE_MS).is_none());

        // The relay's end goes out on the replica's space, which is left only
        // once the caller has dropped the connection.
        let left = session.leaves_copy(&mut out).unwrap();
        let (frames, events) = out.take();
        let end = pb::ClientFrame {
            request_id: 0,
            space: 9,
            request: Some(Request::ToHub(pb::ToHub::default())),
        };
        assert_eq!((frames, events), (vec![end.encode_to_vec()], Vec::new()));
        assert_eq!(at(&session), ("home.example".into(), 9));
        session.back_at(left);
        assert_eq!(at(&session), ("hub.example".into(), 3));
        assert!(session.leaves_copy(&mut out).is_none());
    }
}
