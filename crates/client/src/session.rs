//! Session: this engine's sign-in, and the server and space it follows.
//!
//! The connection's server name and space, what signing in leads to
//! and whether this device is signed in or a member, the server's ready state
//! and key packages, and the documents offered to the app are private here.
//! What the session asks and tells goes to [`Out`]. Where what was asked is
//! sent in the middle, a method stops there. The engine's part is in
//! `engine/session.rs`.

use moose_core::community::{Community, Id};
use moose_core::keys::{PublicKey, SigningKey};
use moose_e2ee::encryption::ReaderTracker;
use moose_proto::v1::{self as pb, Signed, client_frame::Request};

use crate::ServerClock;
use crate::out::{Clock, Out};
use crate::{Event, Intent, LATEST_SECONDS, Pending};

/// One engine's session: sign-in and the server and space it follows.
pub(crate) struct Session {
    server_name: String,
    /// The log this engine follows: 0 is the server's community, any
    /// other a conversation hosted beside it. Only space 0's engine signs
    /// in; the others open their space on the signed-in connection.
    space: u64,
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
    /// The server forms its groups the other way since: signing in goes on
    /// once what the groups held still need is known.
    before_switch: Option<Box<BeforeSwitch>>,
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
            intent: Intent::SignIn,
            only_signs_in: false,
            signed_in: false,
            member: false,
            removed: false,
            pinned_root: None,
            before_switch: None,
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
            profile_key: Vec::new(),
            unlisted_at: None,
            server_clock: ServerClock::default(),
        }
    }
}

/// Something was asked, and is to be sent now.
#[must_use = "what was asked is still to be sent"]
pub(crate) struct Asked;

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

    /// Asks to open this space. Space 0 is signed in to, not opened.
    #[must_use]
    pub(crate) fn open_space(&self, out: &mut Out) -> Option<Asked> {
        (self.space != 0).then(|| {
            out.ask(Pending::Auth, Request::OpenSpace(pb::OpenSpace {}));
            Asked
        })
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

    pub(crate) fn keep_open(&self, out: &mut Out) {
        out.ask(Pending::KeepOpen, Request::GetHead(pb::GetHead::default()));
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

    pub(crate) fn set_published(&mut self, published: bool) {
        self.published = published;
    }

    pub(crate) fn set_packages_dated(&mut self, dated: Option<(u64, u64)>) {
        self.packages_dated = dated;
    }

    /// What the clock nobody sets says now.
    pub(crate) fn clocks_run(&mut self, now_ms: u64, steady_ms: u64) {
        self.server_clock.runs(now_ms, steady_ms);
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

    use moose_core::community::sign_entry;
    use moose_proto::v1::community_entry::Change;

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
