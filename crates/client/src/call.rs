//! A call's MLS group, kept in step with who is in the call.
//!
//! Each call has its own group of the devices in it (see the design's
//! "Calls"): its epochs give every sender's frame key, so only the
//! devices the group holds can hear or be heard. The app tells the
//! engine who LiveKit lists in the room ([`Engine::call_room`]); the
//! engine adds each of them that the log entitles (View Channel and
//! Connect), removes at once any device the log no longer entitles, and
//! after 10 seconds any device that left the room; one that comes back
//! before that is added again in its place. The device at the
//! lowest leaf commits; another commits only once a needed change has
//! waited 3 seconds. A device in the room but not added within 10 seconds
//! of finding a live group, or that refuses a commit, or whose removal of a device the
//! log no longer entitles isn't ordered within 3 seconds, starts a group
//! replacing it. The lowest leaf also commits an empty update every 5
//! minutes.
//!
//! Call secrets never reach saved state: call groups live in a device
//! state of their own ([`Engine`]'s `call_device`) that is never exported,
//! with key packages of its own that each publish replaces.
//!
//! A call may be held on another server's LiveKit (the one the first
//! device to join named): the server then answers with a ticket, which the
//! engine signs over to present there ([`Event::CallTicket`]), and since
//! that LiveKit tells this server nothing, the device says itself that it
//! is in the call, every [`PRESENCE_EVERY_MS`] while LiveKit lists it.

use super::*;

/// How long a device that found a live call group waits to be added
/// before it starts a group replacing it.
pub const ADD_WAIT_MS: u64 = 10_000;
/// How long a device that left the room keeps its place.
pub const LEFT_GRACE_MS: u64 = 10_000;
/// How long a device that isn't at the lowest leaf lets a needed change
/// wait before committing it itself, and how long a removal of a device
/// the log no longer entitles may stay unordered before the group is
/// replaced.
pub const COMMIT_WAIT_MS: u64 = 3_000;
/// How long the app goes on with the keys it has while the welcome of a
/// device added again in its place is still to come.
const WELCOME_WAIT_MS: u64 = 4_000;
/// How long a device waits for each one below it in the group that may no
/// longer hold it, where everybody else came back to the call: LiveKit may
/// have started anew, and each of them sees the same.
const TURN_MS: u64 = 1_000;
/// How often the lowest leaf moves the group to a new epoch with nothing
/// else changed, so recorded frames can't be replayed into the call for
/// longer.
pub const UPDATE_EVERY_MS: u64 = 300_000;
/// Call key packages published at a time.
const CALL_KEY_PACKAGES: usize = 5;
/// How often a device in a call held on another server says it is there
/// (the server forgets one silent for 150 seconds).
pub const PRESENCE_EVERY_MS: u64 = 60_000;
/// How long a device whose call package couldn't be claimed or used waits
/// before it is tried again, a refused commit before the next, and a failed
/// reading of the commits before another.
const CALL_RETRY_MS: u64 = COMMIT_WAIT_MS;
/// How long somebody added to a call again waits for the next time, the
/// longer the more often: each time costs whoever does it a commit with the
/// whole group in it, and everyone else a new epoch. The last is less than
/// `ADD_WAIT_MS`, after which who waits would replace the group.
const AGAIN_WAITS_MS: [u64; 4] = [1_000, 2_000, 4_000, 8_000];
/// How long nobody must have been added again for the first wait to count
/// once more.
const AGAIN_AFRESH_MS: u64 = 60_000;
/// How many commits a call makes at once for those who come back, and as many
/// for those who left, before they wait too, whoever they are for: what waits
/// goes into one.
const CALL_AT_ONCE: u32 = 8;
/// Why this device left a call with someone let in against the rules. In the
/// community the app says more in its place, and offers to join anyway; it
/// knows this by how it begins (web/src/calls/CallBar.tsx).
const LET_IN: &str = "You left the call: someone in it was let into this channel against the community's rules. Open the community to see who.";

/// One member's frame key in a call's current epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameKey {
    pub identity: PublicKey,
    pub device: PublicKey,
    /// LiveKit's key slot for it: the epoch's low 4 bits.
    pub key_index: u8,
    pub key: [u8; moose_core::call_keys::KEY_BYTES],
}

/// Whether `commit` starts a group of `channel`'s call that replaces another.
fn replaces_call(channel: Id, commit: &pb::GroupCommit) -> bool {
    commit_frame(&commit.commit)
        .and_then(|(group, epoch)| Some((parse_call_group_id(&group)?, epoch)))
        .is_some_and(|((c, start), epoch)| c == channel && start == commit.epoch && epoch == 0)
}

/// How often something was done lately, for doing it later each time.
#[derive(Clone, Copy, Default)]
struct Pace {
    times: u32,
    /// The last time (ms).
    last: u64,
}

impl Pace {
    /// When (ms) it may be done again, where the first `at_once` times wait
    /// for nothing.
    fn next(&self, at_once: u32) -> u64 {
        let Some(n) = self.times.checked_sub(at_once) else {
            return 0;
        };
        let longest = AGAIN_WAITS_MS.len() - 1;
        self.last + AGAIN_WAITS_MS[longest.min(n as usize)]
    }

    fn is_over(&self, now: u64) -> bool {
        now >= self.last + AGAIN_AFRESH_MS
    }

    fn count(&mut self, now: u64) {
        if self.is_over(now) {
            self.times = 0;
        }
        self.times = self.times.saturating_add(1);
        self.last = now;
    }
}

/// What commits did to a call's group for those who come and go.
#[derive(Default)]
struct Moves {
    /// Members with a device added that the group had held before.
    again: BTreeSet<PublicKey>,
    /// Somebody was taken out.
    left: bool,
}

impl Moves {
    /// Notes the commit that brought `group` to its epoch, from `before`.
    fn note(
        &mut self,
        before: &[(PublicKey, PublicKey)],
        group: &Group,
        known: &BTreeSet<PublicKey>,
    ) {
        let after = group.members();
        let again = |d: &PublicKey| group.added().contains(d) && known.contains(d);
        let them = after.iter().filter(|(_, d)| again(d));
        self.again.extend(them.map(|(who, _)| *who));
        self.left |= before.iter().any(|m| !after.contains(m));
    }
}

/// One call this device is in.
#[derive(Default)]
pub(crate) struct Call {
    group: Option<Group>,
    /// The group was started here and its first commit isn't ordered:
    /// another device's commit at its epoch means it lost.
    unordered: bool,
    /// The group starts a replacement: its first commit is sent even with
    /// nothing to add, so the server orders it.
    replacing: bool,
    /// The server takes no commit to the group any more, since it read the
    /// call as ended: LiveKit started anew, say. Its keys still serve, and
    /// the next change starts another group in its place.
    ended: bool,
    /// Devices LiveKit lists in the room, as the app last said, this one
    /// left out.
    room: BTreeSet<PublicKey>,
    /// LiveKit lists this device in the room: only then does its wait to
    /// be added count, since members add only devices in the room.
    in_room: bool,
    /// Devices that left the room, with when (ms).
    left: BTreeMap<PublicKey, u64>,
    /// Devices that left the room and came back within their grace: an app
    /// opened or joined anew has nothing of the group its place is in, so each
    /// is added again.
    returned: BTreeSet<PublicKey>,
    /// Every device the call's group has held while this one was in it.
    known: BTreeSet<PublicKey>,
    /// How often each member was added again lately, with whichever device:
    /// one that leaves and comes back all the time must not use up what the
    /// server allows the member who sees to it.
    again_by: BTreeMap<PublicKey, Pace>,
    /// How often anybody was, and how often somebody who left was taken out.
    again_all: Pace,
    left_all: Pace,
    /// When (ms) those who wait for that are due.
    paced_until: Option<u64>,
    /// Since when (ms) this device has had no group while the call has a
    /// live one: waiting for a welcome.
    waiting_since: Option<u64>,
    /// Without a group: where the look for a welcome goes on, as a page ended
    /// before the newest commit, and the commits with one it found so far.
    look_from: Option<u64>,
    found: Vec<pb::GroupCommit>,
    /// Since when (ms) a commit has been needed and not sent here.
    need_since: Option<u64>,
    /// When (ms) it is this device's turn to send that commit, where the
    /// devices below it may send it first ([`TURN_MS`]).
    turn_at: Option<u64>,
    /// Since when (ms) the group has held a device the log no longer
    /// entitles.
    removal_since: Option<u64>,
    /// When (ms) the group's epoch last changed.
    epoch_ms: u64,
    /// Call key packages are published on this connection.
    published: bool,
    busy: bool,
    again: bool,
    sent_commit: Option<Vec<u8>>,
    /// The commit that brought the group to its epoch, unless it was
    /// started there: a server put back to an older backup may order
    /// another group's to the same epoch, whose id is the same too.
    led_here: Option<Vec<u8>>,
    /// `led_here` was held against the server's on this connection.
    checked: bool,
    claims: BTreeMap<PublicKey, Option<Vec<u8>>>,
    /// Devices whose call package couldn't be claimed or used, with when (ms).
    unclaimable: BTreeMap<PublicKey, u64>,
    /// No commit is sent before this time (ms): the server refused the
    /// last one.
    retry_at: Option<u64>,
    /// How often the group was replaced lately, by whomever.
    rounds: Rounds,
    /// Where this device last came to be in no group of this call, or
    /// couldn't go on with one: as `Slot::out_at`.
    out_at: Option<OutAt>,
    /// When (ms) the group's commits are read again: the last reading
    /// failed, or the group was given up with its first commit.
    read_again_at: Option<u64>,
    /// The members whose keys were last given out, for telling who left.
    keyed: BTreeSet<PublicKey>,
    /// A commit added this device again and took nobody else out: until its
    /// welcome is read, but no longer than until then (ms), the app goes on
    /// with the keys it has, so that nobody goes unheard meanwhile.
    welcome_due: Option<u64>,
    /// Devices the log no longer entitles were reported held.
    told_unentitled: BTreeSet<PublicKey>,
    /// The server the call is held on, when not this one.
    held_on: Option<String>,
    /// When (ms) this device last said it is in the call held elsewhere;
    /// None while it isn't in LiveKit's room there.
    present_at: Option<u64>,
}

impl Call {
    /// Whether the server no longer orders this device's group: `page`, its
    /// commits from the group's step on, names an earlier step, or a later
    /// one that no commit leads to, or came to the group's step by another
    /// commit. So does a server put back to an older backup.
    fn server_lost(&self, page: &pb::Commits) -> bool {
        let Some(at) = self.group.as_ref().map(Group::epoch) else {
            return false;
        };
        let follows = page.commits.iter().any(|c| c.epoch == at);
        let mut before = page.commits.iter().filter(|c| c.epoch + 1 == at);
        let another = |led: &Vec<u8>| before.any(|c| c.commit != *led);
        page.epoch < at
            || (page.epoch > at && !follows && !self.ends_before(page))
            || self.led_here.as_ref().is_some_and(another)
    }

    /// Whether `page`, begun one commit back, ends before the group's step.
    fn ends_before(&self, page: &pb::Commits) -> bool {
        let at = self.group.as_ref().map(Group::epoch);
        let last = page.commits.last().map(|c| c.epoch);
        last.is_some_and(|last| last + 1 < page.epoch && at.is_some_and(|at| last < at))
    }

    /// When this call's group next has something to do (Unix ms): no
    /// sooner than a refused commit's retry time. Without a group only the
    /// wait to be added counts: the other deadlines belong to a group and
    /// are cleared only once there is one again. After a failed reading,
    /// the next one comes before all of it.
    fn group_wakeup(&self) -> Option<u64> {
        if self.read_again_at.is_some() {
            return self.read_again_at;
        }
        if self.group.is_none() {
            return self.waiting_since.map(|t| t + ADD_WAIT_MS);
        }
        let due = [
            self.waiting_since.map(|t| t + ADD_WAIT_MS),
            self.turn_at.or(self.need_since.map(|t| t + COMMIT_WAIT_MS)),
            self.removal_since.map(|t| t + COMMIT_WAIT_MS),
            self.paced_until,
            // A group not yet ordered is updated by its first commit.
            (!self.unordered).then_some(self.epoch_ms + UPDATE_EVERY_MS),
        ]
        .into_iter()
        .flatten()
        .chain(self.left.values().map(|t| t + LEFT_GRACE_MS))
        .chain(self.unclaimable.values().map(|t| t + CALL_RETRY_MS))
        .min()?;
        Some(self.retry_at.map_or(due, |r| due.max(r)))
    }

    /// When (ms) `device` of `who` may be added: at once, but for one the
    /// group held before. In a group just started everybody is new.
    fn may_add_at(&self, who: &PublicKey, device: &PublicKey) -> u64 {
        if self.unordered || !self.known.contains(device) {
            return 0;
        }
        let theirs = self.again_by.get(who).map_or(0, |pace| pace.next(1));
        theirs.max(self.again_all.next(CALL_AT_ONCE))
    }

    /// Counts what the commits just taken did.
    fn count(&mut self, moves: Moves, now: u64) {
        self.again_by.retain(|_, pace| !pace.is_over(now));
        if !moves.again.is_empty() {
            self.again_all.count(now);
        }
        for who in moves.again {
            self.again_by.entry(who).or_default().count(now);
        }
        if moves.left {
            self.left_all.count(now);
        }
    }
}

impl Engine {
    /// Joins `channel`'s call: publishes this run's call key packages,
    /// asks the server for a LiveKit token ([`Event::CallToken`]), or for
    /// a ticket when the call is held elsewhere ([`Event::CallTicket`]),
    /// and from then on keeps the call's group in step, giving its keys as
    /// [`Event::CallKeys`]. `via` is the server whose LiveKit this device
    /// would rather use, as the app measured (this server's own name for
    /// none other); the server keeps it only for the first device to join.
    /// Report LiveKit's participants with [`Engine::call_room`].
    pub fn join_call(&mut self, channel: Id, via: &str, now_ms: u64) {
        self.set_time(now_ms);
        if !self.member || !self.is_call_channel(channel) {
            return self.fail(Some(channel), "There's no call here.");
        }
        if self.call_readers_with_me(channel).is_none() {
            return self.fail(Some(channel), "You can't join this call.");
        }
        let call = self.calls.entry(channel).or_default();
        call.waiting_since = None;
        self.publish_call_packages(channel);
        self.request(
            Pending::CallToken { channel },
            Request::JoinVoice(pb::JoinVoice {
                channel,
                via: via.into(),
                sealed: true,
            }),
        );
        self.pump();
    }

    /// The devices LiveKit lists in `channel`'s room now (this device's
    /// own included or not), as the app reads them from LiveKit.
    pub fn call_room(&mut self, channel: Id, devices: &[PublicKey], now_ms: u64) {
        self.set_time(now_ms);
        let now = self.now_ms;
        let me = self.device.device_key();
        let Some(call) = self.calls.get_mut(&channel) else {
            return;
        };
        let room: BTreeSet<PublicKey> = devices.iter().copied().filter(|d| *d != me).collect();
        for gone in call.room.difference(&room) {
            call.left.insert(*gone, now);
            call.returned.remove(gone);
        }
        for back in &room {
            if call.left.remove(back).is_some() {
                call.returned.insert(*back);
            }
        }
        call.room = room;
        call.in_room = devices.contains(&me);
        if !call.in_room {
            call.waiting_since = None;
        }
        // Held elsewhere: this server hears of the room only from its
        // devices.
        if call.held_on.is_some() && call.in_room != call.present_at.is_some() {
            let here = call.in_room;
            self.tell_presence(channel, here);
        }
        self.sync_call(channel);
        self.pump();
    }

    /// Tells the server this device is (`here`) or isn't in `channel`'s
    /// call held elsewhere.
    fn tell_presence(&mut self, channel: Id, here: bool) {
        let now = self.now_ms;
        if let Some(call) = self.calls.get_mut(&channel) {
            call.present_at = here.then_some(now);
        }
        if self.signed_in {
            self.request(
                Pending::CallPresence,
                Request::CallPresence(pb::CallPresence { channel, here }),
            );
        }
    }

    /// Leaves `channel`'s call: forgets its group and withdraws this
    /// run's call key packages. The app leaves LiveKit's room itself.
    pub fn leave_call(&mut self, channel: Id, now_ms: u64) {
        self.set_time(now_ms);
        self.forget_call(channel);
        if self.calls.is_empty() {
            self.request(
                Pending::CallPublish { channel },
                Request::PublishKeyPackages(pb::PublishKeyPackages {
                    packages: vec![],
                    last_resort: vec![],
                    call: true,
                }),
            );
        }
        self.pump();
    }

    /// Whether `channel` has calls: a voice channel, or in a conversation
    /// any channel.
    pub(crate) fn is_call_channel(&self, channel: Id) -> bool {
        self.community
            .as_ref()
            .and_then(|c| c.channels.get(&channel))
            .is_some_and(|ch| {
                self.space != 0 || ch.kind == moose_core::community::ChannelKind::Voice
            })
    }

    /// Who may be in `channel`'s call at the log's head, if this device
    /// may, but for those let in against the rules: this device adds none of
    /// them.
    fn call_readers_with_me(&self, channel: Id) -> Option<Readers> {
        let c = self.community.as_ref()?;
        let mut readers = Readers::of_call(c, channel, &|_| None, self.now);
        let me = self.identity();
        let devices = &mut readers.devices;
        devices.retain(|_, who| *who == me || !self.let_in(channel, who));
        readers
            .devices
            .contains_key(&self.device.device_key())
            .then_some(readers)
    }

    /// The call's readers for a commit or welcome made at `head`: who
    /// this device's own replay entitles now, if `head` is in its log. A
    /// head it hasn't replayed yet is unknown until the log catches up.
    fn call_readers_at(&self, channel: Id, head: Head) -> Result<Readers, EncryptionError> {
        let entry = usize::try_from(head.sequence)
            .ok()
            .and_then(|i| self.log.get(i))
            .ok_or(EncryptionError::UnknownHead)?;
        if entry_hash(entry) != head.hash {
            return Err(EncryptionError::UnknownHead);
        }
        let c = self
            .community
            .as_ref()
            .ok_or(EncryptionError::UnknownHead)?;
        let mut readers = Readers::of_call(c, channel, &|_| None, self.now);
        readers.head = head;
        Ok(readers)
    }

    fn publish_call_packages(&mut self, channel: Id) {
        let packages: Result<Vec<_>, _> = (0..CALL_KEY_PACKAGES)
            .map(|_| self.call_device.key_package())
            .collect();
        match (packages, self.call_device.last_resort_key_package()) {
            (Ok(packages), Ok(last_resort)) => self.request(
                Pending::CallPublish { channel },
                Request::PublishKeyPackages(pb::PublishKeyPackages {
                    packages,
                    last_resort,
                    call: true,
                }),
            ),
            _ => self.leave_with(channel, "Couldn't make this device's call keys."),
        }
    }

    /// Whether this space's calls may be held at `via`: this server, or
    /// in a conversation the home of one of its members or a server its
    /// members named to keep copies, as this device's copy of the log
    /// says.
    fn may_hold_call(&self, via: &str) -> bool {
        if via == self.server_name {
            return true;
        }
        let Ok(via) = moose_core::address::Host::parse(via) else {
            return false;
        };
        self.community.as_ref().is_some_and(|c| {
            c.is_conversation()
                && (c.replica_servers.contains(&via)
                    || c.members
                        .values()
                        .any(|m| m.identity.document().address.host() == &via))
        })
    }

    /// Leaves the call on this device's own account and says why.
    fn leave_with(&mut self, channel: Id, message: &str) {
        self.forget_call(channel);
        self.events.push(Event::CallLeft {
            channel,
            message: message.into(),
        });
    }

    /// Drops `channel`'s call here, telling the server of a call held
    /// elsewhere that this device has left it.
    fn forget_call(&mut self, channel: Id) {
        let Some(call) = self.calls.remove(&channel) else {
            return;
        };
        if call.held_on.is_some() && self.signed_in {
            self.request(
                Pending::CallPresence,
                Request::CallPresence(pb::CallPresence {
                    channel,
                    here: false,
                }),
            );
        }
        drop_group(&self.call_device, call.group);
    }

    /// After reconnecting, or after the log moved: every call goes on.
    pub(crate) fn sync_calls(&mut self) {
        let channels: Vec<Id> = self.calls.keys().copied().collect();
        for channel in channels {
            if self.leaves_let_in(channel) {
                continue;
            }
            let call = self.calls.get_mut(&channel).expect("listed above");
            // A server reached again may have taken the silence as leaving.
            let present = call.present_at.is_some();
            if call.welcome_due.is_some() && !self.keyed_may_hear(channel) {
                // Without a group there is nothing to fail.
                let _ = self.give_keys(channel);
            }
            let call = self.calls.get_mut(&channel).expect("listed above");
            if !call.published && self.signed_in {
                call.published = true;
                self.publish_call_packages(channel);
            }
            if present {
                self.tell_presence(channel, true);
            }
            self.sync_call(channel);
        }
    }

    /// The connection dropped: nothing in flight will be answered.
    pub(crate) fn calls_disconnected(&mut self) {
        for call in self.calls.values_mut() {
            call.busy = false;
            call.claims.clear();
            call.published = false;
            call.checked = false;
            call.look_from = None;
        }
        self.welcomes_overdue(u64::MAX);
    }

    /// Whether everybody who has the keys last given out for `channel` may
    /// still be in its call.
    fn keyed_may_hear(&self, channel: Id) -> bool {
        let (call, readers) = (&self.calls[&channel], self.call_readers_with_me(channel));
        readers.is_some_and(|r| call.keyed.iter().all(|d| r.devices.contains_key(d)))
    }

    /// Says of each call whose welcome was due by `by` that this device has
    /// no keys of it any more.
    fn welcomes_overdue(&mut self, by: u64) {
        let overdue: Vec<Id> = self
            .calls
            .iter()
            .filter(|(_, call)| call.welcome_due.is_some_and(|t| t <= by))
            .map(|(id, _)| *id)
            .collect();
        for channel in overdue {
            // Without a group there is nothing to fail.
            let _ = self.give_keys(channel);
        }
    }

    /// When a call next has something to do on its own (Unix ms). Its
    /// group's deadlines stand while nothing can be done about them, and
    /// count only while [`Engine::sync_call`] would act on them: signing
    /// in, the packages' answer and the end of a round each go on by
    /// themselves.
    pub(crate) fn calls_wakeup(&self) -> Option<u64> {
        let wakeup = |call: &Call| {
            let presence = call.present_at.map(|t| t + PRESENCE_EVERY_MS);
            let acts = self.signed_in && call.published && !call.busy;
            let group = acts.then(|| call.group_wakeup()).flatten();
            let welcome = call.welcome_due;
            presence.into_iter().chain(group).chain(welcome).min()
        };
        self.calls.values().filter_map(wakeup).min()
    }

    /// Lets time pass for calls: those with something due go on.
    pub(crate) fn calls_tick(&mut self) {
        let now = self.now_ms;
        self.welcomes_overdue(now);
        let due: Vec<Id> = self
            .calls
            .iter()
            .filter(|(_, call)| call.group_wakeup().is_some_and(|t| t <= now))
            .map(|(id, _)| *id)
            .collect();
        for channel in due {
            self.sync_call(channel);
        }
        let present: Vec<Id> = self
            .calls
            .iter()
            .filter(|(_, call)| {
                call.present_at
                    .is_some_and(|t| t + PRESENCE_EVERY_MS <= now)
            })
            .map(|(id, _)| *id)
            .collect();
        for channel in present {
            self.tell_presence(channel, true);
        }
    }

    /// Reads the call group's commits from the server, then brings the
    /// group in step. One step runs at a time per call.
    pub(crate) fn sync_call(&mut self, channel: Id) {
        let Some(call) = self.calls.get_mut(&channel) else {
            return;
        };
        if !self.signed_in || !call.published {
            return;
        }
        if call.busy {
            call.again = true;
            return;
        }
        call.busy = true;
        call.again = false;
        call.read_again_at = None;
        // Once on each connection with the commit that led there.
        let back = u64::from(!call.checked && call.led_here.is_some());
        let look_from = call.look_from.take();
        if look_from.is_none() {
            call.found.clear();
        }
        let from_epoch = (call.group.as_ref())
            .map_or(look_from.unwrap_or(0), |g| g.epoch().saturating_sub(back));
        self.request(
            Pending::CallCommits { channel },
            Request::GetCommits(pb::GetCommits {
                group: 0,
                channel,
                from_epoch,
                limit: 0,
                call: true,
            }),
        );
    }

    fn call_idle(&mut self, channel: Id) {
        if let Some(call) = self.calls.get_mut(&channel) {
            call.busy = false;
            if call.again {
                self.sync_call(channel);
            }
        }
    }

    pub(crate) fn call_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::CallPublish { channel }, Reply::Ok(_)) => {
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.published = true;
                    self.sync_call(channel);
                }
            }
            (Pending::CallToken { channel }, Reply::VoiceToken(t)) => {
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.held_on = None;
                    self.events.push(Event::CallToken {
                        channel,
                        url: t.livekit_url,
                        token: t.token,
                        room: t.room,
                    });
                }
            }
            (Pending::CallToken { channel }, Reply::CallTicket(issued)) => {
                let Some(ticket) = issued.ticket else {
                    return Err(ClientError::Malformed);
                };
                if !self.calls.contains_key(&channel) {
                    return Ok(());
                }
                if !self.may_hold_call(&issued.via) {
                    // A server that would get this device's address,
                    // identity and keys, named by no one here.
                    self.leave_with(
                        channel,
                        &format!(
                            "This call was sent to {}, which no one here calls home or keeps copies on, so this device didn't go.",
                            issued.via
                        ),
                    );
                    return Ok(());
                }
                let presentation = pb::TicketPresentation {
                    ticket: Some(ticket),
                    via: issued.via.clone(),
                    time: self.now,
                    nonce: moose_core::keys::random_bytes::<16>().to_vec(),
                };
                let redeem = pb::RedeemTicket {
                    presentation: Some(
                        self.keys
                            .device
                            .sign(Purpose::TicketPresentation, presentation.encode_to_vec()),
                    ),
                    identity_document: Some(self.keys.document.clone()),
                    sealed: true,
                };
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.held_on = Some(issued.via.clone());
                }
                self.events.push(Event::CallTicket {
                    channel,
                    via: issued.via,
                    redeem: redeem.encode_to_vec(),
                });
            }
            (Pending::CallPresence, Reply::Ok(_)) => {}
            (Pending::CallCommits { channel }, Reply::Commits(page)) => {
                self.call_commits(channel, page)?;
            }
            (Pending::CallWelcome { channel, by, rest }, Reply::Welcome(w)) => {
                self.call_welcome(channel, by, rest, &w.welcome, &w.tree)?;
            }
            (Pending::CallClaim { channel, device }, Reply::KeyPackage(p)) => {
                self.call_claimed(channel, device, Some(p.package))?;
            }
            (Pending::CallCommit { channel }, Reply::CommitAccepted(_)) => {
                let now = self.now_ms;
                let Some(call) = self.calls.get_mut(&channel) else {
                    return Ok(());
                };
                let mut moves = Moves::default();
                if let Some(group) = &mut call.group {
                    let before = group.members();
                    group.merge_own_commit(&self.call_device)?;
                    call.returned.retain(|d| !group.added().contains(d));
                    if !call.unordered {
                        moves.note(&before, group, &call.known);
                    }
                }
                call.count(moves, now);
                call.led_here = call.sent_commit.take();
                call.unordered = false;
                call.replacing = false;
                call.need_since = None;
                call.retry_at = None;
                call.epoch_ms = now;
                call.busy = false;
                self.give_keys(channel)?;
                self.sync_call(channel);
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn call_failed(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            // The next report, or the server's own expiry, settles it.
            Pending::CallPresence => {}
            Pending::CallPublish { channel } | Pending::CallToken { channel } => {
                if self.calls.contains_key(&channel) {
                    self.leave_with(channel, &e.message);
                }
            }
            Pending::CallCommits { channel } => {
                // Nothing else may be due that would ask again.
                let now = self.now_ms;
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.read_again_at = Some(now + CALL_RETRY_MS);
                }
                self.call_idle(channel);
                if shut_out(code) && self.calls.contains_key(&channel) {
                    self.leave_with(channel, &e.message);
                }
            }
            Pending::CallWelcome { channel, rest, .. } => self.try_call_welcomes(channel, rest)?,
            Pending::CallClaim { channel, device } => self.call_claimed(channel, device, None)?,
            Pending::CallCommit { channel } => {
                let Some(call) = self.calls.get_mut(&channel) else {
                    return Ok(());
                };
                call.sent_commit = None;
                call.busy = false;
                if let Some(group) = &mut call.group {
                    group.discard_own_commit(&self.call_device)?;
                }
                if call.unordered {
                    // Another device's commit was ordered first: its
                    // welcome brings this device in.
                    let group = call.group.take();
                    call.unordered = false;
                    call.replacing = false;
                    drop_group(&self.call_device, group);
                }
                match code {
                    ErrorCode::StaleEpoch => self.sync_call(channel),
                    ErrorCode::StaleHead => {
                        self.fetch_entries();
                        self.sync_call(channel);
                    }
                    code if shut_out(code) => self.leave_with(channel, &e.message),
                    _ => {
                        // Tried again after a pause, not at once.
                        let now = self.now_ms;
                        if let Some(call) = self.calls.get_mut(&channel) {
                            call.retry_at = Some(now + CALL_RETRY_MS);
                            if call.group.is_none() {
                                call.read_again_at = call.retry_at;
                            }
                        }
                        self.fail(Some(channel), e.message)
                    }
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    fn call_commits(&mut self, channel: Id, page: pb::Commits) -> Result<(), ClientError> {
        if !self.calls.contains_key(&channel) {
            // Asked before the call was left: nothing to sync now.
            return Ok(());
        }
        let Some(readers) = self.call_readers_with_me(channel) else {
            self.leave_with(channel, "You can no longer be in this call.");
            return Ok(());
        };
        let call = self.calls.get_mut(&channel).expect("syncing a call");
        let mut lost = call.server_lost(&page);
        if !lost && call.ends_before(&page) {
            (call.checked, call.again) = (true, true);
            self.call_idle(channel);
            return Ok(());
        }
        call.out_at = call.out_at.filter(|at| !lost && at.stands(&page));
        let mut out_at = None;
        let mut replaced = false;
        let mut group = call.group.take();
        let sent = call.sent_commit.clone();
        let mut led = None;
        call.checked = true;
        let unordered = call.unordered;
        let mut moved = false;
        let mut refused = false;
        let mut behind = false;
        let mut merged_own = false;
        let mut readded = false;
        let keyed = call.keyed.clone();
        let me = self.device.device_key();
        let mut returned = std::mem::take(&mut call.returned);
        let known = call.known.clone();
        let mut moves = Moves::default();
        let ended = !lost
            && !unordered
            && page.start == page.epoch
            && group
                .as_ref()
                .is_some_and(|g| g.epoch() == page.epoch && g.start() != page.start);
        // Another in its place is nobody's doing then.
        let was_ended = std::mem::replace(&mut call.ended, ended);
        let commits: &[_] = if lost { &[] } else { &page.commits };
        for commit in commits {
            let Some(g) = group.as_mut() else { break };
            if commit.epoch < g.epoch() {
                continue;
            }
            if commit.epoch > g.epoch() {
                break;
            }
            if sent.as_deref() == Some(commit.commit.as_slice()) {
                // This device's own commit, whose answer was lost.
                let before = g.members();
                g.merge_own_commit(&self.call_device)?;
                returned.retain(|d| !g.added().contains(d));
                if !unordered {
                    moves.note(&before, g, &known);
                }
                led = Some(commit);
                moved = true;
                merged_own = true;
                continue;
            }
            let same_group = commit_frame(&commit.commit).is_some_and(|(id, _)| id == g.group_id());
            if !same_group || (unordered && !merged_own) {
                // Another device's group (or its own start of one at the
                // same id) was ordered first: this one is over.
                lost = true;
                if !unordered {
                    replaced = true;
                    out_at = Some(OutAt::of(commit));
                }
                break;
            }
            let before = g.members();
            let result = self.call_device.process_commit(g, &commit.commit, |head| {
                self.call_readers_at(channel, head)
            });
            match result {
                Ok(_) => {
                    returned.retain(|d| !g.added().contains(d));
                    moves.note(&before, g, &known);
                    led = Some(commit);
                    moved = true;
                    if !g.is_active() {
                        let members: BTreeSet<_> =
                            g.members().into_iter().map(|(_, d)| d).collect();
                        readded = g.added().contains(&me) && keyed.is_subset(&members);
                        out_at = Some(OutAt::of(commit));
                        break;
                    }
                }
                Err(EncryptionError::UnknownHead) => {
                    behind = true;
                    break;
                }
                Err(_) => {
                    out_at = Some(OutAt::of(commit));
                    // A group that replaced this one later on is joined, also
                    // where this page ends before it.
                    let later =
                        |c: &&pb::GroupCommit| c.epoch > commit.epoch && replaces_call(channel, c);
                    let later = commits.iter().rfind(later);
                    if later.is_some() || page.start > commit.epoch {
                        lost = true;
                        replaced = true;
                        out_at = Some(OutAt::of(later.unwrap_or(commit)));
                    } else {
                        refused = true;
                    }
                    break;
                }
            }
        }
        if lost {
            drop_group(&self.call_device, group.take());
        }
        let now = self.now_ms;
        let call = self.calls.get_mut(&channel).expect("syncing a call");
        call.returned = returned;
        call.count(moves, now);
        call.out_at = out_at.or(call.out_at);
        if replaced && (!was_ended || call.rounds.waits()) {
            call.rounds.over(now);
        }
        if lost || merged_own {
            call.unordered = false;
            call.replacing = false;
            call.sent_commit = None;
        }
        if let Some(led) = led {
            call.led_here = Some(led.commit.clone());
        }
        if merged_own {
            call.need_since = None;
            call.retry_at = None;
        }
        // Removed from the group: wait for the next welcome, or start
        // again if none comes.
        if group.as_ref().is_some_and(|g| !g.is_active()) {
            let gone = group.take();
            drop_group(&self.call_device, gone);
        }
        call.group = group;
        if moved {
            call.epoch_ms = now;
        }
        if lost || call.group.is_some() {
            call.welcome_due = None;
        } else if readded {
            call.welcome_due = Some(now + WELCOME_WAIT_MS);
        }
        if (moved || lost) && call.welcome_due.is_none() {
            self.give_keys(channel)?;
            if !self.calls.contains_key(&channel) {
                return Ok(());
            }
        }
        if behind {
            self.fetch_entries();
            self.call_idle(channel);
            return Ok(());
        }
        let call = self.calls.get_mut(&channel).expect("syncing a call");
        if refused {
            // A commit this device's replay refuses: the group goes on
            // without it, under a group it starts in its place.
            return self.replace_call_in_turn(channel, page.epoch, &readers);
        }
        if call.group.is_none() {
            if page.start == page.epoch {
                // No live group: start one, committed once there is
                // someone to add.
                return self.start_call_group(channel, page.epoch, &readers, false);
            }
            if lost {
                // The page began at the lost group's step: a welcome to the
                // one in its place may be older.
                call.again = true;
                self.call_idle(channel);
                return Ok(());
            }
            let last = page.commits.last().map(|c| c.epoch + 1);
            let welcoming = page.commits.into_iter().filter(|c| c.has_welcome);
            call.found.extend(welcoming);
            if let Some(last) = last.filter(|last| *last < page.epoch) {
                // On with those of the group that stands.
                call.look_from = Some(last.max(page.start));
                call.again = true;
                self.call_idle(channel);
                return Ok(());
            }
            if !call.in_room {
                call.waiting_since = None;
            }
            let waited = call.in_room.then(|| *call.waiting_since.get_or_insert(now));
            if waited.is_some_and(|t| now >= t + ADD_WAIT_MS) {
                return self.replace_call_group(channel, page.epoch, &readers);
            }
            let candidates = std::mem::take(&mut call.found);
            return self.try_call_welcomes(channel, candidates);
        }
        call.waiting_since = None;
        self.plan_call_commit(channel, &readers)
    }

    /// Starts a group at `start`, alone. With `replacing`, its first
    /// commit is sent at once, so the server orders it in place of the
    /// current group.
    fn start_call_group(
        &mut self,
        channel: Id,
        start: u64,
        readers: &Readers,
        replacing: bool,
    ) -> Result<(), ClientError> {
        let group = self
            .call_device
            .create_call_group(channel, start, readers.head)?;
        let now = self.now_ms;
        let call = self.calls.get_mut(&channel).expect("syncing a call");
        drop_group(&self.call_device, call.group.replace(group));
        call.unordered = true;
        call.led_here = None;
        call.ended = false;
        call.returned.clear();
        call.replacing = replacing;
        call.waiting_since = None;
        call.removal_since = None;
        call.need_since = None;
        call.epoch_ms = now;
        self.give_keys(channel)?;
        self.plan_call_commit(channel, readers)
    }

    /// Replaces a group that this device can't go on with, each time later
    /// where that happens again and again.
    fn replace_call_in_turn(
        &mut self,
        channel: Id,
        at: u64,
        readers: &Readers,
    ) -> Result<(), ClientError> {
        let now = self.now_ms;
        let call = self.calls.get_mut(&channel).expect("syncing a call");
        let from = call.rounds.begin(now, &place::ROUND_WAITS_MS, 0);
        if now < from {
            call.read_again_at = Some(from);
            self.call_idle(channel);
            return Ok(());
        }
        call.rounds.over(now);
        self.replace_call_group(channel, at, readers)
    }

    /// A member was taken out, who may have been the one that spoiled groups:
    /// one that waits to be replaced is now.
    pub(crate) fn rounds_forgotten(&mut self) {
        let now = self.now_ms;
        for s in self.slots.values_mut() {
            if std::mem::take(&mut s.rounds).waits() {
                s.turn_at = Some(now);
            }
        }
        for call in self.calls.values_mut() {
            if std::mem::take(&mut call.rounds).waits() {
                call.read_again_at = Some(now);
            }
        }
    }

    fn replace_call_group(
        &mut self,
        channel: Id,
        at: u64,
        readers: &Readers,
    ) -> Result<(), ClientError> {
        self.start_call_group(channel, at, readers, true)
    }

    fn try_call_welcomes(
        &mut self,
        channel: Id,
        mut candidates: Vec<pb::GroupCommit>,
    ) -> Result<(), ClientError> {
        let out_at = self.calls.get(&channel).and_then(|c| c.out_at);
        candidates.retain(|c| out_at.is_none_or(|at| c.epoch >= at.epoch));
        let Some(by) = candidates.pop() else {
            if self
                .calls
                .get(&channel)
                .is_some_and(|c| c.welcome_due.is_some())
            {
                self.give_keys(channel)?;
            }
            // Not added yet: a member adds this device once it is in the
            // room, or it starts a group of its own after the wait.
            self.call_idle(channel);
            return Ok(());
        };
        let epoch = by.epoch;
        self.request(
            Pending::CallWelcome {
                channel,
                by,
                rest: candidates,
            },
            Request::GetWelcome(pb::GetWelcome {
                group: 0,
                open: false,
                channel,
                epoch,
                call: true,
            }),
        );
        Ok(())
    }

    fn call_welcome(
        &mut self,
        channel: Id,
        by: pb::GroupCommit,
        rest: Vec<pb::GroupCommit>,
        welcome: &[u8],
        tree: &[u8],
    ) -> Result<(), ClientError> {
        if !self.calls.contains_key(&channel) {
            return Ok(());
        }
        // A welcome holding a device this device's replay doesn't entitle
        // is refused; after the wait this device starts its own group.
        let joined = self
            .call_device
            .join(welcome, tree, |head| self.call_readers_at(channel, head));
        match joined {
            Ok(group) if group.is_call() => {
                let now = self.now_ms;
                let call = self.calls.get_mut(&channel).expect("checked above");
                drop_group(&self.call_device, call.group.replace(group));
                call.unordered = false;
                call.led_here = Some(by.commit);
                call.ended = false;
                call.returned.clear();
                call.replacing = false;
                call.waiting_since = None;
                call.epoch_ms = now;
                call.busy = false;
                self.give_keys(channel)?;
                // Commits after the welcome follow.
                self.sync_call(channel);
                Ok(())
            }
            Ok(group) => {
                drop_group(&self.call_device, Some(group));
                self.try_call_welcomes(channel, rest)
            }
            Err(EncryptionError::UnknownHead) => {
                self.fetch_entries();
                self.call_idle(channel);
                Ok(())
            }
            Err(_) => self.try_call_welcomes(channel, rest),
        }
    }

    /// The devices the group should hold: those the log entitles that are
    /// this one, in the room, or left it less than 10 seconds ago.
    fn call_target(&self, channel: Id, readers: &Readers) -> Readers {
        let call = &self.calls[&channel];
        let me = self.device.device_key();
        let now = self.now_ms;
        let present = |d: &PublicKey| {
            *d == me
                || call.room.contains(d)
                || call.left.get(d).is_some_and(|t| now < t + LEFT_GRACE_MS)
        };
        Readers {
            head: readers.head,
            devices: readers
                .devices
                .iter()
                .filter(|(d, _)| present(d))
                .map(|(d, i)| (*d, *i))
                .collect(),
            history: BTreeSet::new(),
        }
    }

    /// Decides whether this device commits now: when the group differs
    /// from who should be in it, or its update is due; at once at the
    /// lowest leaf, after 3 seconds elsewhere. Where nobody else was in the
    /// room all along, each waits its turn. Who comes back or leaves again and
    /// again waits longer each time ([`Pace`]). A device the log no longer
    /// entitles that stays in the group past 3 seconds makes this device
    /// replace the group.
    fn plan_call_commit(&mut self, channel: Id, readers: &Readers) -> Result<(), ClientError> {
        let target = self.call_target(channel, readers);
        let me = self.device.device_key();
        let now = self.now_ms;
        let call = self.calls.get_mut(&channel).expect("syncing a call");
        call.turn_at = None;
        call.paced_until = None;
        call.left.retain(|_, t| now < *t + LEFT_GRACE_MS);
        call.unclaimable.retain(|_, t| now < *t + CALL_RETRY_MS);
        let Some(group) = call.group.as_ref() else {
            {
                self.call_idle(channel);
                return Ok(());
            }
        };
        let leaves = group.member_leaves();
        let unentitled: BTreeSet<PublicKey> = leaves
            .iter()
            .filter(|(_, identity, device)| readers.devices.get(device) != Some(identity))
            .map(|(_, _, device)| *device)
            .collect();
        let mut gone = leaves
            .iter()
            .any(|(_, _, device)| !target.devices.contains_key(device));
        let members: BTreeSet<PublicKey> = leaves.iter().map(|(_, _, d)| *d).collect();
        let to_add: Vec<PublicKey> = target
            .devices
            .keys()
            .filter(|d| !members.contains(*d) || call.returned.contains(*d))
            .filter(|d| !call.unclaimable.contains_key(*d))
            .copied()
            .collect();
        // What waits goes along where the group is changed all the same.
        let mut paced = vec![];
        if gone && unentitled.is_empty() && !call.unordered {
            let at = call.left_all.next(CALL_AT_ONCE);
            gone = at <= now;
            paced.push(at);
        }
        let may_add = to_add
            .iter()
            .map(|d| call.may_add_at(&target.devices[d], d));
        paced.extend(may_add.clone());
        let adds = may_add.into_iter().any(|at| at <= now);
        call.paced_until = paced.into_iter().filter(|at| *at > now).min();
        let update_due = !call.unordered && now >= call.epoch_ms + UPDATE_EVERY_MS;
        let needed = gone || adds || update_due || call.replacing;
        let lowest = leaves
            .iter()
            .filter(|(_, _, d)| target.devices.contains_key(d) && !call.returned.contains(d))
            .map(|(leaf, _, _)| *leaf)
            .min();
        let mine = group.own_leaf();
        let epoch = group.epoch();
        // Who has been in the room all along holds the group.
        let others: Vec<_> = leaves
            .iter()
            .filter(|(_, _, d)| *d != me && target.devices.contains_key(d))
            .collect();
        let stayed = |d| call.room.contains(d) && !call.returned.contains(d);
        let below = if others.len() < 2 || others.iter().any(|(_, _, d)| stayed(d)) {
            0
        } else {
            let below = others.iter().filter(|(leaf, _, _)| *leaf < mine);
            (below.count() as u64).min(COMMIT_WAIT_MS / TURN_MS)
        };
        if unentitled.is_empty() {
            call.removal_since = None;
            call.told_unentitled.clear();
        } else {
            let since = *call.removal_since.get_or_insert(now);
            if !unentitled.is_subset(&call.told_unentitled) {
                call.told_unentitled = unentitled.clone();
                self.events.push(Event::CallUnentitled {
                    channel,
                    devices: unentitled.iter().copied().collect(),
                });
            }
            if now >= since + COMMIT_WAIT_MS
                && !call.unordered
                && call.retry_at.is_none_or(|t| now >= t)
            {
                return self.replace_call_group(channel, epoch, readers);
            }
        }
        let call = self.calls.get_mut(&channel).expect("syncing a call");
        if !needed {
            call.need_since = None;
            {
                self.call_idle(channel);
                return Ok(());
            }
        }
        let since = *call.need_since.get_or_insert(now);
        let paused = call.retry_at.is_some_and(|t| now < t);
        // Each commit since shows that one of them is at it.
        let turn = (since.max(call.epoch_ms) + below * TURN_MS).min(since + LEFT_GRACE_MS);
        if lowest == Some(mine) && now < turn {
            call.turn_at = Some(turn);
            self.call_idle(channel);
            return Ok(());
        }
        if paused || (lowest != Some(mine) && now < since + COMMIT_WAIT_MS) {
            {
                self.call_idle(channel);
                return Ok(());
            }
        }
        if call.ended {
            return self.replace_call_group(channel, epoch, readers);
        }
        call.claims = to_add.iter().map(|d| (*d, None)).collect();
        if to_add.is_empty() {
            return self.call_commit(channel);
        }
        for device in to_add {
            self.request(
                Pending::CallClaim { channel, device },
                Request::ClaimKeyPackage(pb::ClaimKeyPackage {
                    device_key: device.to_vec(),
                    call: true,
                }),
            );
        }
        Ok(())
    }

    fn call_claimed(
        &mut self,
        channel: Id,
        device: PublicKey,
        package: Option<Vec<u8>>,
    ) -> Result<(), ClientError> {
        let Some(call) = self.calls.get_mut(&channel) else {
            return Ok(());
        };
        if let Some(slot) = call.claims.get_mut(&device) {
            // A device with no call package yet is tried again after a
            // pause, and added once it has one.
            if package.is_none() {
                call.unclaimable.insert(device, self.now_ms);
            }
            *slot = Some(package.unwrap_or_default());
        }
        if call.claims.values().any(Option::is_none) {
            return Ok(());
        }
        self.call_commit(channel)
    }

    fn call_commit(&mut self, channel: Id) -> Result<(), ClientError> {
        let Some(readers) = self.call_readers_with_me(channel) else {
            self.leave_with(channel, "You can no longer be in this call.");
            return Ok(());
        };
        let target = self.call_target(channel, &readers);
        let call = self.calls.get_mut(&channel).expect("syncing a call");
        let claims = std::mem::take(&mut call.claims);
        let Some(group) = call.group.as_mut() else {
            {
                self.call_idle(channel);
                return Ok(());
            }
        };
        let epoch = group.epoch();
        let packages = |d: &PublicKey| claims.get(d).cloned().flatten().filter(|p| !p.is_empty());
        let update_due = !call.unordered && self.now_ms >= call.epoch_ms + UPDATE_EVERY_MS;
        let always = call.replacing || update_due;
        let renew = moose_core::encryption::Renew {
            if_added: call.returned.clone(),
            ..Default::default()
        };
        let made = (self.call_device).reconcile_renewing(group, &target, &renew, &packages, always);
        let made = match made {
            Ok(made) => made,
            // What a member's own commit put into the group keeps anyone from
            // changing it: another takes its place.
            Err(_) if !call.unordered => {
                return self.replace_call_in_turn(channel, epoch, &readers);
            }
            Err(e) => {
                call.retry_at = Some(self.now_ms + CALL_RETRY_MS);
                self.call_idle(channel);
                self.fail(
                    Some(channel),
                    format!("This call's encryption couldn't be changed ({e})."),
                );
                return Ok(());
            }
        };
        match made {
            Some(commit) => {
                call.sent_commit = Some(commit.commit.clone());
                self.request(
                    Pending::CallCommit { channel },
                    Request::SubmitCommit(pb::SubmitCommit {
                        group: 0,
                        channel,
                        epoch,
                        commit: commit.commit,
                        welcome: commit.welcome.unwrap_or_default(),
                        tree: commit.tree.unwrap_or_default(),
                        head_sequence: target.head.sequence,
                        call: true,
                    }),
                );
                Ok(())
            }
            None => {
                // Nothing to change yet: those to add have no packages, or
                // none that can be used, and are tried again after a pause.
                let now = self.now_ms;
                let asked = claims.into_keys().map(|device| (device, now));
                call.unclaimable.extend(asked);
                call.need_since = None;
                {
                    self.call_idle(channel);
                    Ok(())
                }
            }
        }
    }

    /// Leaves `channel`'s call where its group holds someone let in there
    /// against the rules, whom another app added: they would hear this
    /// person. Whether it did.
    fn leaves_let_in(&mut self, channel: Id) -> bool {
        let group = self.calls.get(&channel).and_then(|c| c.group.as_ref());
        let me = self.identity();
        let let_in = group.is_some_and(|g| {
            let members = g.members().into_iter();
            members
                .map(|(who, _)| who)
                .any(|who| who != me && self.let_in(channel, &who))
        });
        if let_in {
            self.leave_with(channel, LET_IN);
        }
        let_in
    }

    /// Gives the app the current epoch's frame keys and who left.
    fn give_keys(&mut self, channel: Id) -> Result<(), ClientError> {
        if self.leaves_let_in(channel) {
            return Ok(());
        }
        let call = self.calls.get_mut(&channel).expect("a call");
        call.welcome_due = None;
        let (keys, epoch) = match &call.group {
            Some(group) => (
                group
                    .call_keys(&self.call_device)?
                    .into_iter()
                    .map(|k| FrameKey {
                        identity: k.identity,
                        device: k.device,
                        key_index: k.key_index,
                        key: *k.key,
                    })
                    .collect::<Vec<_>>(),
                group.epoch(),
            ),
            None => (vec![], 0),
        };
        let now: BTreeSet<PublicKey> = keys.iter().map(|k| k.device).collect();
        let removed = call.keyed.difference(&now).copied().collect();
        call.known.extend(&now);
        call.keyed = now;
        self.events.push(Event::CallKeys {
            channel,
            epoch,
            keys,
            removed,
        });
        Ok(())
    }
}

/// Removes a call group from the call device's state.
fn drop_group(device: &Device, group: Option<Group>) {
    if let Some(group) = group {
        // Its state lives only in memory; failing to delete it leaves
        // nothing behind that outlives the app.
        let _ = group.delete(device);
    }
}

/// Whether a refusal says that this device has no place in the call, which
/// asking again never changes.
fn shut_out(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::NotPermitted
            | ErrorCode::Banned
            | ErrorCode::NotAMember
            | ErrorCode::DeviceRevoked
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opened::tests::{member, private, sight};
    use crate::tests::{T0, engine};
    use moose_core::community::invite_code_hash;
    use moose_core::encryption::Renew;
    use moose_core::keys::SigningKey;

    #[test]
    fn a_call_holds_nobody_let_in_against_the_rules() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        let them = engine();
        let eve = SigningKey::from_seed(&them.keys.identity.to_seed());
        let invite = pb::CreateInvite {
            code_hash: invite_code_hash(b"eve").to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::CreateInvite(invite), None);
        let join = pb::Join {
            invite_code: b"eve".to_vec(),
            identity_document: Some(them.keys.document.clone()),
            ..Default::default()
        };
        r.write(&eve, Change::Join(join), None);
        r.write(&mallory, sight(channel, member(&eve), true), None);
        let device = them.call_device.device_key();
        let all = Readers::of_call(r.log(), channel, &|_| None, r.e.now);
        assert!(all.devices.contains_key(&device));
        let mine = r.e.call_readers_with_me(channel).unwrap();
        assert!(!mine.devices.contains_key(&device));

        // Another app added her all the same.
        let mut group =
            r.e.call_device
                .create_call_group(channel, 0, all.head)
                .unwrap();
        let package = them.call_device.key_package().unwrap();
        let packages = |d: &PublicKey| (*d == device).then(|| package.clone());
        let device = &r.e.call_device;
        device
            .reconcile(&mut group, &all, &packages, false)
            .unwrap()
            .unwrap();
        group.merge_own_commit(device).unwrap();
        let call = Call {
            group: Some(group),
            ..Call::default()
        };
        r.e.calls.insert(channel, call);
        let _ = r.e.take();
        r.e.give_keys(channel).unwrap();
        let (_, told) = r.e.take();
        assert!(matches!(&told[..], [Event::CallLeft { channel: c, .. }] if *c == channel));
        assert!(r.e.calls.is_empty());
    }

    #[test]
    fn a_device_whose_call_package_is_of_no_use_is_tried_again_after_a_pause() {
        let mut r = crate::names_keys::Read::owned();
        let (by, channel, them) = (r.owner_key(), r.channel, engine());
        let eve = SigningKey::from_seed(&them.keys.identity.to_seed());
        let invite = pb::CreateInvite {
            code_hash: invite_code_hash(b"eve").to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::CreateInvite(invite), None);
        let join = pb::Join {
            invite_code: b"eve".to_vec(),
            identity_document: Some(them.keys.document.clone()),
            ..Default::default()
        };
        r.write(&eve, Change::Join(join), None);
        let device = them.call_device.device_key();
        let head = r.e.call_readers_with_me(channel).unwrap().head;
        let now = r.e.now_ms;
        let group = r.e.call_device.create_call_group(channel, 0, head);
        let call = Call {
            group: Some(group.unwrap()),
            room: [device].into(),
            claims: [(device, None)].into(),
            epoch_ms: now,
            ..Call::default()
        };
        r.e.calls.insert(channel, call);
        r.e.call_claimed(channel, device, Some(vec![1, 2, 3]))
            .unwrap();
        let due = r.e.calls[&channel].group_wakeup();
        assert_eq!(due, Some(now + CALL_RETRY_MS));
    }

    #[test]
    fn a_call_is_due_only_while_something_can_be_done_for_it() {
        let mut e = engine();
        e.signed_in = true;
        e.calls.insert(
            7,
            Call {
                published: true,
                waiting_since: Some(T0),
                ..Call::default()
            },
        );
        assert_eq!(e.calls_wakeup(), Some(T0 + ADD_WAIT_MS));

        // The commits are asked for, once, until the answer.
        let late = T0 + ADD_WAIT_MS + 1;
        e.tick(late);
        assert!(e.calls[&7].busy);
        let next = e.next_wakeup();
        assert!(next.is_none_or(|at| at > late), "{next:?}");

        e.disconnected();
        e.tick(late);
        let next = e.next_wakeup();
        assert!(next.is_none_or(|at| at > late), "{next:?}");
    }

    #[test]
    fn a_call_whose_commits_cannot_be_read_asks_again_after_a_pause() {
        let mut e = engine();
        e.signed_in = true;
        let head = moose_core::encryption::Head {
            sequence: 0,
            hash: [0; 32],
        };
        let group = e.call_device.create_call_group(8, 0, head).unwrap();
        let waits = |since, group| Call {
            published: true,
            waiting_since: since,
            epoch_ms: T0 + ADD_WAIT_MS,
            group,
            ..Call::default()
        };
        // With something due already, and with nothing due for long.
        e.calls.insert(6, waits(Some(T0), None));
        e.calls.insert(7, waits(None, None));
        e.calls.insert(8, waits(None, Some(group)));
        let late = T0 + ADD_WAIT_MS + 1;
        e.tick(late);
        let broken = || pb::Error {
            code: ErrorCode::Internal as i32,
            ..Default::default()
        };
        for channel in [6, 7, 8] {
            e.sync_call(channel);
            e.calls.get_mut(&channel).unwrap().again = false;
            e.call_failed(Pending::CallCommits { channel }, broken())
                .unwrap();
            let call = &e.calls[&channel];
            assert_eq!(call.group_wakeup(), Some(late + CALL_RETRY_MS));
            // Commits wait for nothing.
            assert_eq!(call.retry_at, None);
        }
        e.tick(late + 1);
        assert!(e.calls.values().all(|call| !call.busy));
        e.tick(late + CALL_RETRY_MS);
        assert!(e.calls.values().all(|call| call.busy));

        // A group given up with its first commit.
        let group = e.call_device.create_call_group(9, 0, head).unwrap();
        let mut call = waits(None, Some(group));
        call.unordered = true;
        e.calls.insert(9, call);
        e.call_failed(Pending::CallCommit { channel: 9 }, broken())
            .unwrap();
        assert!(e.calls[&9].group.is_none());
        let again = e.calls[&9].group_wakeup();
        assert_eq!(again, Some(late + 2 * CALL_RETRY_MS));
    }

    #[test]
    fn a_device_shut_out_of_a_call_leaves_it_and_asks_no_more() {
        let refusals = [
            ErrorCode::NotPermitted,
            ErrorCode::Banned,
            ErrorCode::NotAMember,
            ErrorCode::DeviceRevoked,
        ];
        let asked = |code| {
            [
                (code, Pending::CallCommits { channel: 7 }),
                (code, Pending::CallCommit { channel: 7 }),
            ]
        };
        for (code, pending) in refusals.into_iter().flat_map(asked) {
            let mut e = engine();
            e.signed_in = true;
            let call = Call {
                published: true,
                waiting_since: Some(T0),
                ..Call::default()
            };
            e.calls.insert(7, call);
            let refusal = pb::Error {
                code: code as i32,
                message: "No.".into(),
                ..Default::default()
            };
            e.call_failed(pending, refusal).unwrap();
            assert!(e.calls.is_empty(), "{code:?}");
            assert_eq!(e.calls_wakeup(), None);
            let left = |event: &Event| matches!(event, Event::CallLeft { channel: 7, .. });
            assert!(e.events.iter().any(left));
        }
    }

    #[test]
    fn a_group_nobody_joined_yet_has_no_update_due() {
        let e = engine();
        let head = moose_core::encryption::Head {
            sequence: 0,
            hash: [0; 32],
        };
        let mut call = Call {
            group: Some(e.call_device.create_call_group(7, 0, head).unwrap()),
            unordered: true,
            epoch_ms: T0,
            ..Call::default()
        };
        assert_eq!(call.group_wakeup(), None);
        call.unordered = false;
        assert_eq!(call.group_wakeup(), Some(T0 + UPDATE_EVERY_MS));
        // Nor does it ask the server over and over until its turn comes.
        call.need_since = Some(T0);
        assert_eq!(call.group_wakeup(), Some(T0 + COMMIT_WAIT_MS));
        call.turn_at = Some(T0 + 2 * COMMIT_WAIT_MS);
        assert_eq!(call.group_wakeup(), call.turn_at);
    }

    /// A call as the server has it: what was committed there, by whom this
    /// device was added by its last-resort package.
    struct Held {
        r: crate::names_keys::Read,
        other: Engine,
        readers: Readers,
        /// This device's, which opens every welcome made with it.
        package: Vec<u8>,
        commits: Vec<pb::GroupCommit>,
        welcomes: BTreeMap<u64, pb::Welcome>,
        /// How many commits the server puts in a page.
        page: usize,
    }

    impl Held {
        /// The other's group, in which it added this device.
        fn new() -> (Self, Group) {
            let (mut r, [other, ..]) = crate::place::tests::four();
            let channel = r.channel;
            let mut readers = r.e.call_readers_with_me(channel).unwrap();
            let both = [r.e.device.device_key(), other.device.device_key()];
            readers.devices.retain(|d, _| both.contains(d));
            let call = Call {
                room: both.into(),
                in_room: true,
                published: true,
                ..Call::default()
            };
            r.e.calls.insert(channel, call);
            let package = r.e.call_device.last_resort_key_package().unwrap();
            let mut held = Self {
                r,
                other,
                readers,
                package,
                commits: vec![],
                welcomes: BTreeMap::new(),
                page: 100,
            };
            let group = held.start(0, true);
            held.r.e.sync_call(channel);
            held.read();
            assert_eq!(held.call().group.as_ref().unwrap().epoch(), 1);
            (held, group)
        }

        fn call(&mut self) -> &mut Call {
            self.r.e.calls.get_mut(&self.r.channel).unwrap()
        }

        /// The other starts a group at `at`, where this device gets a welcome
        /// if `welcome`.
        fn start(&mut self, at: u64, welcome: bool) -> Group {
            let device = &self.other.call_device;
            let head = self.readers.head;
            let mut group = device.create_call_group(self.r.channel, at, head).unwrap();
            let readers = self.readers.clone();
            self.change(&mut group, &readers, welcome);
            group
        }

        fn change(&mut self, group: &mut Group, readers: &Readers, welcome: bool) {
            self.renew(group, readers, &Renew::default(), welcome);
        }

        fn renew(&mut self, group: &mut Group, readers: &Readers, renew: &Renew, welcome: bool) {
            let epoch = group.epoch();
            let device = &self.other.call_device;
            let package = |_: &PublicKey| Some(self.package.clone());
            let made = device
                .reconcile_renewing(group, readers, renew, &package, true)
                .unwrap()
                .unwrap();
            group.merge_own_commit(device).unwrap();
            if let Some(sealed) = made.welcome.filter(|_| welcome) {
                let tree = made.tree.unwrap();
                let welcome = pb::Welcome {
                    welcome: sealed,
                    tree,
                };
                self.welcomes.insert(epoch, welcome);
            }
            self.ordered(epoch, made.commit);
        }

        /// A change to `group` that nobody can read.
        fn spoil(&mut self, group: &Group) {
            let id = group.group_id();
            let mut commit = vec![0, 1, 0, 2, u8::try_from(id.len()).unwrap()];
            commit.extend(id);
            commit.extend((group.epoch() - group.start()).to_be_bytes());
            commit.extend([3, 0, 0, 0]);
            self.ordered(group.epoch(), commit);
        }

        fn ordered(&mut self, epoch: u64, commit: Vec<u8>) {
            self.commits.push(pb::GroupCommit {
                channel: self.r.channel,
                epoch,
                commit,
                has_welcome: self.welcomes.contains_key(&epoch),
                call: true,
                ..Default::default()
            });
        }

        fn page_from(&self, from: u64) -> pb::Commits {
            let commits = self.commits.iter().filter(|c| c.epoch >= from);
            let mut starts = self.commits.iter().rev();
            let start = starts.find(|c| replaces_call(self.r.channel, c));
            pb::Commits {
                commits: commits.take(self.page).cloned().collect(),
                epoch: self.commits.last().unwrap().epoch + 1,
                start: start.unwrap().epoch,
                ..Default::default()
            }
        }

        /// This device reads the call's commits, and no welcome yet.
        fn commits_read(&mut self) {
            let from = self.call().group.as_ref().map_or(0, Group::epoch);
            let page = self.page_from(from);
            let channel = self.r.channel;
            self.r.e.call_commits(channel, page).unwrap();
        }

        /// Answers this device's readings of the call until it asks for
        /// nothing more; the epochs of the welcomes it asked for.
        fn read(&mut self) -> Vec<u64> {
            let mut asked = vec![];
            self.r.e.pump();
            for _ in 0..20 {
                let request = self.r.requests().into_iter().find_map(|(_, r)| match r {
                    Request::GetCommits(g) if g.call => Some((Some(g.from_epoch), 0)),
                    Request::GetWelcome(w) if w.call => Some((None, w.epoch)),
                    _ => None,
                });
                match request {
                    Some((Some(from), _)) => {
                        let page = self.page_from(from);
                        let of = |p: &Pending| matches!(p, Pending::CallCommits { .. });
                        self.r.answer(of, Reply::Commits(page));
                    }
                    Some((None, epoch)) => {
                        asked.push(epoch);
                        let of = |p: &Pending| matches!(p, Pending::CallWelcome { .. });
                        let welcome = self.welcomes[&epoch].clone();
                        self.r.answer(of, Reply::Welcome(welcome));
                    }
                    None => return asked,
                }
            }
            panic!("it asks on and on: {asked:?}");
        }
    }

    #[test]
    fn a_call_group_that_another_device_replaced_is_joined_and_counted() {
        for spoiled in [true, false] {
            println!("spoiled by what cannot be read: {spoiled}");
            let (mut held, group) = Held::new();
            let (channel, now) = (held.r.channel, held.r.e.now_ms);
            // The first round was at once; this one waits.
            held.call().rounds.over(now);
            if spoiled {
                held.spoil(&group);
                held.r.e.sync_call(channel);
                assert!(held.read().is_empty());
            } else {
                let from = held.call().rounds.begin(now, &place::ROUND_WAITS_MS, 0);
                assert_eq!(from, now + 5_000);
                // Nor does it go on waiting where the server ended the group.
                held.call().ended = true;
            }
            assert!(held.call().rounds.waits());
            let at = group.epoch() + u64::from(spoiled);
            held.start(at, true);
            held.r.e.sync_call(channel);
            assert_eq!(held.read(), [at]);
            let call = held.call();
            assert_eq!(call.group.as_ref().unwrap().start(), at);
            assert!(!call.unordered && !call.rounds.waits());
            // Spoiled once more, it waits longer.
            let waits = &place::ROUND_WAITS_MS;
            assert_eq!(call.rounds.begin(now, waits, 0), now + 15_000);
        }
    }

    #[test]
    fn a_calls_later_group_is_found_where_a_page_ends_before_it() {
        for held_before in [true, false] {
            println!("in the group before: {held_before}");
            let (mut held, group) = Held::new();
            let channel = held.r.channel;
            held.page = 1;
            held.spoil(&group);
            let mut other = held.start(2, false);
            let both = held.readers.clone();
            held.change(&mut other, &both, false);
            let me = held.r.e.device.device_key();
            let again = Renew {
                regardless: [me].into(),
                ..Default::default()
            };
            held.renew(&mut other, &both, &again, true);
            if !held_before {
                let gone = held.call().group.take();
                drop_group(&held.r.e.call_device, gone);
                held.call().led_here = None;
            }
            let at = other.epoch() - 1;
            held.r.e.sync_call(channel);
            assert_eq!(held.read().last(), Some(&at));
            let call = held.call();
            assert_eq!(call.group.as_ref().unwrap().start(), 2);
            assert!(!call.unordered && call.found.is_empty());
        }
    }

    #[test]
    fn a_device_left_out_of_a_calls_new_group_goes_by_no_older_welcome() {
        let (mut held, group) = Held::new();
        let channel = held.r.channel;
        held.start(group.epoch(), false);
        held.r.e.sync_call(channel);
        assert!(held.read().is_empty());
        // It waits to be added, then starts one.
        assert!(held.call().waiting_since.is_some());
        held.r.e.now_ms += ADD_WAIT_MS;
        held.r.e.sync_call(channel);
        held.read();
        assert!(held.call().unordered && held.call().replacing);
    }

    #[test]
    fn a_device_taken_out_of_a_call_is_in_again_by_the_welcome_since() {
        let (mut held, mut group) = Held::new();
        let (channel, both) = (held.r.channel, held.readers.clone());
        let mut one = both.clone();
        let me = held.r.e.device.device_key();
        one.devices.retain(|d, _| *d != me);
        held.change(&mut group, &one, false);
        held.r.e.sync_call(channel);
        assert!(held.read().is_empty());
        assert!(held.call().group.is_none() && held.call().waiting_since.is_some());
        held.change(&mut group, &both, true);
        held.r.e.sync_call(channel);
        assert_eq!(held.read(), [2]);
        // Both at once.
        held.change(&mut group, &one, false);
        held.change(&mut group, &both, true);
        held.r.e.sync_call(channel);
        assert_eq!(held.read(), [4]);
        let call = held.call();
        assert!(!call.unordered);
        assert_eq!(call.group.as_ref().unwrap().epoch(), group.epoch());
    }

    #[test]
    fn a_device_whose_welcome_does_not_come_says_that_it_has_no_keys() {
        let told = |held: &mut Held| {
            let keys = |e: Event| match e {
                Event::CallKeys { keys, .. } => Some(keys.len()),
                _ => None,
            };
            let (_, events) = held.r.e.take();
            events.into_iter().filter_map(keys).collect::<Vec<_>>()
        };
        for how in ["late", "disconnected", "gone from the log"] {
            println!("{how}");
            let (mut held, mut group) = Held::new();
            let now = held.r.e.now_ms;
            // Added again in its place, by one commit.
            let (both, me) = (held.readers.clone(), held.r.e.device.device_key());
            let again = Renew {
                if_added: [me].into(),
                ..Default::default()
            };
            held.renew(&mut group, &both, &again, true);
            told(&mut held);
            held.commits_read();
            assert!(held.call().group.is_none());
            // The app goes on with the keys it has.
            assert_eq!(told(&mut held), [0; 0]);
            assert_eq!(held.call().welcome_due, Some(now + WELCOME_WAIT_MS));
            match how {
                "late" => {
                    assert_eq!(held.r.e.calls_wakeup(), Some(now + WELCOME_WAIT_MS));
                    held.r.e.tick(now + WELCOME_WAIT_MS - 1);
                    assert_eq!(told(&mut held), [0; 0]);
                    held.r.e.tick(now + WELCOME_WAIT_MS);
                }
                "disconnected" => held.r.e.disconnected(),
                _ => {
                    // The log moves on meanwhile, and the commits are read
                    // again, with no welcome among them any more.
                    for commit in &mut held.commits {
                        commit.has_welcome = false;
                    }
                    held.commits_read();
                }
            }
            assert_eq!(told(&mut held), [0]);
            assert_eq!(held.call().welcome_due, None);
        }
    }

    /// Whoever has the keys an app goes on with meanwhile hears it.
    #[test]
    fn a_device_that_waits_for_its_welcome_stops_once_somebody_was_taken_out() {
        for before in [true, false] {
            println!("taken out before the commit is read: {before}");
            let (mut held, mut group) = Held::new();
            let (both, me) = (held.readers.clone(), held.r.e.device.device_key());
            let again = Renew {
                if_added: [me].into(),
                ..Default::default()
            };
            held.renew(&mut group, &both, &again, true);
            let by = held.r.owner_key();
            let kick = Change::Kick(pb::Kick {
                member: held.other.identity().to_vec(),
                ..Default::default()
            });
            if before {
                held.r.write(&by, kick, None);
                held.commits_read();
            } else {
                held.commits_read();
                assert!(held.call().welcome_due.is_some());
                held.r.e.take();
                held.r.write(&by, kick, None);
                held.r.e.sync_calls();
            }
            assert_eq!(held.call().welcome_due, None);
            let (_, events) = held.r.e.take();
            let other = held.other.device.device_key();
            let told = events.iter().rev().find_map(|e| match e {
                Event::CallKeys { keys, .. } => Some(keys.iter().any(|k| k.device == other)),
                _ => None,
            });
            assert_eq!(told, Some(false));
        }
    }

    /// Each as often as the call lets them, for an hour.
    #[test]
    fn those_who_come_back_all_the_time_cost_a_call_little_however_many_they_are() {
        for people in [1, 3, 30] {
            let who: Vec<_> = (0..people)
                .map(|_| {
                    (
                        SigningKey::generate().public(),
                        SigningKey::generate().public(),
                    )
                })
                .collect();
            let mut call = Call {
                known: who.iter().map(|(_, device)| *device).collect(),
                ..Call::default()
            };
            let mut commits = vec![];
            for now in (T0..T0 + 3_600_000).step_by(100) {
                // They take turns.
                let (one, device) = who[(now / 100) as usize % people];
                if call.may_add_at(&one, &device) <= now {
                    let moves = Moves {
                        again: [one].into(),
                        left: false,
                    };
                    call.count(moves, now);
                    commits.push(now);
                }
            }
            let within = |ms| commits.iter().filter(|t| **t < T0 + ms).count();
            println!(
                "{people}: {} in 5 s, {} in all",
                within(5_000),
                commits.len()
            );
            assert!(within(5_000) <= CALL_AT_ONCE as usize + 2);
            assert!(commits.len() <= 3_600 / 8 + 2 * CALL_AT_ONCE as usize);
            // Somebody else never waits longer than for the last of them, and
            // after a quiet minute nobody does.
            let other = SigningKey::generate().public();
            call.known.insert(other);
            let last = *commits.last().unwrap();
            assert!(call.may_add_at(&other, &other) <= last + AGAIN_WAITS_MS[3]);
            let later = last + AGAIN_AFRESH_MS;
            for (one, device) in who.iter().take(CALL_AT_ONCE as usize) {
                assert!(call.may_add_at(one, device) <= later);
                let moves = Moves {
                    again: [*one].into(),
                    left: false,
                };
                call.count(moves, later);
            }
            assert_eq!(call.again_by[&who[0].0].next(1), later + AGAIN_WAITS_MS[0]);
        }
    }

    #[test]
    fn a_call_whose_group_nobody_can_change_any_more_goes_on_in_another() {
        let (mut r, them) = crate::place::tests::four();
        let channel = r.channel;
        let all = r.e.call_readers_with_me(channel).unwrap();
        let device = &r.e.call_device;
        let start = device.create_call_group(channel, 0, all.head).unwrap();
        let others = them.each_ref().map(|o| &o.call_device);
        let group = crate::place::tests::nobody_can_change(device, start, others, &all);
        let epoch = group.epoch();
        let call = Call {
            group: Some(group),
            room: all.devices.keys().copied().collect(),
            busy: true,
            ..Call::default()
        };
        r.e.calls.insert(channel, call);
        // The group's keys are due to be renewed.
        r.e.now_ms += UPDATE_EVERY_MS;
        r.e.call_commit(channel).unwrap();
        let call = &r.e.calls[&channel];
        assert!(call.unordered && call.replacing);
        assert_eq!(call.group.as_ref().unwrap().start(), epoch);
        assert_eq!(call.claims.len(), 3);

        // Spoiled again and again, it waits, but not once somebody was removed.
        let now = r.e.now_ms;
        let device = &r.e.call_device;
        let start = device.create_call_group(channel, 9, all.head).unwrap();
        let others = them.each_ref().map(|o| &o.call_device);
        let group = crate::place::tests::nobody_can_change(device, start, others, &all);
        let call = r.e.calls.get_mut(&channel).unwrap();
        (call.group, call.unordered, call.replacing) = (Some(group), false, false);
        call.epoch_ms -= UPDATE_EVERY_MS;
        (0..4).for_each(|_| call.rounds.over(now));
        r.e.call_commit(channel).unwrap();
        let call = &r.e.calls[&channel];
        assert!(!call.unordered);
        assert!(call.group_wakeup() > Some(now));
        r.e.rounds_forgotten();
        assert_eq!(r.e.calls[&channel].group_wakeup(), Some(r.e.now_ms));
        r.e.call_commit(channel).unwrap();
        assert!(r.e.calls[&channel].unordered);
    }
}
