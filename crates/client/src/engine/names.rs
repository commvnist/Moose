//! The engine's part in names: what it lends them, and what the app asks
//! about members.

use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::names::behind::{Commitment, Written};
use crate::names::called::{Called, Last};
use crate::names::lost::Refused;
use crate::names::telling::{Left, Look, PAGES_COME_MS, Taker, Tells, text_channels};
use crate::names::{Around, Came, Names, Standing, ToSubmit};
use crate::out::{Clock, Out};
use crate::session::Session;
use crate::*;
use moose_core::names::NamesKeys;
use moose_e2ee::encryption::Head;

/// What names may see, of the parts of the engine that are lent to it.
fn around<'a>(
    keys: &'a Keys,
    session: &'a Session,
    layout: &'a Layout,
    replay: &'a Replay,
    device: PublicKey,
    clock: Clock,
) -> Around<'a> {
    Around {
        identity: &keys.identity,
        document: &keys.document,
        session,
        seen: Seen {
            layout,
            replay,
            me: keys.identity.public(),
            device,
            now: clock.now,
        },
        clock,
    }
}

impl Engine {
    /// What names are read by.
    pub(crate) fn names_around(&self) -> Around<'_> {
        around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        )
    }

    /// Names, to be changed, with what they may see and where what they ask
    /// and tell goes.
    fn names_parts(&mut self) -> (&mut Names, Around<'_>, &mut Out) {
        // As [`Engine::names_around`], field by field, which leaves names and
        // the way out free.
        let around = around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        );
        (&mut self.names, around, &mut self.out)
    }

    /// [`Standing`] as things are now: not to be kept past anything that
    /// changes them.
    pub(crate) fn names_standing(&self) -> Standing {
        let community = self.replay.community.as_ref();
        let wanted = self.names.wants_standing(community, self.identity());
        Standing {
            read_all: wanted.read_all && self.has_read_all(),
            alone: wanted.alone
                && self.log_is_settled()
                && community.is_some_and(|c| text_channels(c).all(|ch| self.reads_alone(ch))),
        }
    }

    /// Nothing says that this device's log is behind, or another than the
    /// one others follow.
    fn log_is_settled(&self) -> bool {
        self.signed_in()
            && self.member()
            && !self.is_reading()
            && !self.fetching_entries()
            && !self.giving_back()
            && !self.log_differs()
            && self.lost_branch_empty()
            && self.offered_branch_empty()
            && self.heads_settled()
    }

    /// Whether this device is in step and has read the newest messages.
    fn has_read_all(&self) -> bool {
        let channels = self.text_channel_ids();
        self.log_is_settled() && channels.iter().all(|&ch| self.has_read(ch))
    }

    /// Whether this device has read what was last written in `channel`.
    fn has_read(&self, channel: Id) -> bool {
        let slot = self
            .slot_of(channel)
            .and_then(|slot| self.groups.slots.get(&slot));
        let (Some(s), Some(ch)) = (slot, self.messages.channels.get(&channel)) else {
            return false;
        };
        s.group.as_ref().is_some_and(|g| g.is_active())
            && !s.unordered
            && s.beyond.is_none()
            && ch.ready
            && ch.newest_read
            && ch.early.is_empty()
            && !self.asked(|p| matches!(p, Pending::ControlRows { channel: of } if *of == channel))
    }

    /// Whether, besides, the group that carries `channel` holds this device
    /// alone.
    fn reads_alone(&self, channel: Id) -> bool {
        let Some(slot) = self.slot_of(channel) else {
            return false;
        };
        let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
        self.has_read(channel)
            && group.is_some_and(|g| {
                g.members() == [(self.identity(), self.device_key())]
                    && g.head()
                        .is_some_and(|h| h.sequence >= self.slot_newest(slot))
            })
            && !self.asked(|p| {
                // An answer about segments may have commits waiting for it.
                matches!(p, Pending::Commits { slot: of, .. } | Pending::Segments { slot: of, .. } if *of == slot)
            })
    }

    /// Whether the server still owes an answer to such a request.
    fn asked(&self, such: impl Fn(&Pending) -> bool) -> bool {
        self.pending_requests().any(such)
    }

    /// Whether another device in `channel`'s group could answer this one.
    fn may_answer(&self, channel: Id) -> bool {
        let group = self
            .slot_of(channel)
            .and_then(|slot| self.groups.slots.get(&slot));
        let others = (group.and_then(|s| s.group.as_ref()))
            .is_some_and(|g| g.members().len() > 1 && g.channel_epoch(channel).is_some());
        others && self.reads_history(channel) && self.may_send(channel)
    }

    /// What follows from what was read and answered, before the app takes
    /// what came of it.
    pub(crate) fn names_checked_for_take(&mut self) {
        let standing = self.names_standing();
        let (names, around, out) = self.names_parts();
        names.refresh_for_take(&around, out, standing);
    }

    /// Sets this member's own profile, which every text of theirs carries;
    /// empty sends none (a member under its identity key).
    pub fn set_member_profile(&mut self, profile: Vec<u8>) {
        let offline = self.appears_offline();
        let (names, around, out) = self.names_parts();
        names.set_member_profile(&around, out, offline, profile);
    }

    /// The identities this member had before, where their member key stayed as
    /// they changed their keys: one that the log binds it to is no one else's.
    pub fn set_own_former(&mut self, former: Vec<PublicKey>) {
        let me = self.identity();
        self.names.set_own_former(me, &mut self.out, former);
    }

    /// Whether somebody else may be using this member's own key: the log binds
    /// it to an identity that was never theirs, or a text under it named one.
    pub fn own_key_taken(&self) -> bool {
        self.names.own_key_taken(&self.names_around())
    }

    /// The one who counts as `member` and the others that texts named, whom
    /// signed changes of keys may show to be one person.
    pub fn both_behind(
        &self,
        member: &PublicKey,
    ) -> Option<(
        &moose_core::member::Profile,
        Vec<&moose_core::member::Profile>,
    )> {
        self.names.both_behind(&self.names_around(), member)
    }

    /// Whether the doubt about `member` arose since this app started.
    pub fn doubted_lately(&self, member: &PublicKey) -> bool {
        self.names.doubted_lately(member)
    }

    /// Those who stood behind `member` before the one who does.
    pub fn former_behind(&self, member: &PublicKey) -> &[PublicKey] {
        self.names.former_behind(member)
    }

    /// Signed changes of keys lead between `held` and another of `both_behind`.
    pub fn settle_behind(
        &mut self,
        member: &PublicKey,
        held: &PublicKey,
        other: &PublicKey,
        newer: bool,
    ) -> bool {
        let (names, around, out) = self.names_parts();
        names.settle_behind(&around, out, member, held, other, newer)
    }

    /// The profile a text from `member` carried, or, `sealed`, as one from
    /// before 0.18 has it.
    pub(crate) fn offer_profile(
        &mut self,
        member: &PublicKey,
        plain: &[u8],
        sealed: &[u8],
        written: &Written,
    ) {
        let (names, around, out) = self.names_parts();
        names.offer_profile(&around, out, member, plain, sealed, written);
    }

    /// The log binds `member` since: what was seen before counts by that.
    pub(crate) fn bound_now(&mut self, member: &PublicKey) {
        let (names, around, out) = self.names_parts();
        names.bound_now(&around, out, member);
    }

    /// The same for everybody, where another log took the place of the one that
    /// bound `before`.
    pub(crate) fn all_bound_now(&mut self, before: &BTreeMap<PublicKey, Commitment>) {
        let (names, around, out) = self.names_parts();
        names.all_bound_now(&around, out, before);
    }

    /// What binds this member's key to who they are, where nothing in the log
    /// does yet: for any entry they write.
    pub(crate) fn own_commitment(&self) -> Vec<u8> {
        self.names.own_commitment(&self.names_around())
    }

    /// The server has a text or a reaction of this member's in `channel`.
    pub(crate) fn wrote(&mut self, channel: Id, text: &Queued) {
        let offline = self.appears_offline();
        let (names, around, _) = self.names_parts();
        names.wrote(&around, offline, channel, text);
    }

    /// Draws when to bind this member's key.
    pub(crate) fn plan_binding(&mut self) {
        let offline = self.appears_offline();
        let (names, around, _) = self.names_parts();
        names.plan_binding(&around, offline);
    }

    pub(crate) fn may_bind(&self) -> bool {
        let (log_differs, offline) = (self.log_differs(), self.appears_offline());
        self.names
            .may_bind(&self.names_around(), log_differs, offline)
    }

    pub(crate) fn binding_wakeup(&self) -> Option<u64> {
        let undecided_until = self.statuses_undecided_until();
        self.names
            .binding_wakeup(&self.names_around(), &self.out, undecided_until)
    }

    pub(crate) fn binding_tick(&mut self) {
        let undecided_until = self.statuses_undecided_until();
        let (log_differs, offline) = (self.log_differs(), self.appears_offline());
        let (names, around, out) = self.names_parts();
        match names.binding_tick(&around, out, undecided_until, log_differs, offline) {
            ToSubmit::Nothing => {}
            ToSubmit::Change => self.submit_next(),
        }
    }

    /// Whether the log's newest names key is here, with since when it isn't.
    pub(crate) fn look_for_names_key(&mut self) {
        let (names, around, _) = self.names_parts();
        names.look_for_names_key(&around);
    }

    #[cfg(test)]
    pub(crate) fn newest_never_came(&self) -> bool {
        self.names.newest_never_came(&self.names_around())
    }

    #[cfg(test)]
    pub(crate) fn plan_names_ask(&mut self) {
        let (names, around, _) = self.names_parts();
        names.plan_names_ask(&around);
    }

    /// Asks for the newest names key once it is time. It asks as for older
    /// keys of a channel, as every message carries the names keys, so the
    /// answer does.
    pub(crate) fn ask_for_names(&mut self) {
        let (names, around, _) = self.names_parts();
        names.plan_names_ask(&around);
        let now = self.out.clock.now_ms;
        if !self.names.names_ask_due(now) {
            return;
        }
        let may =
            self.signed_in() && self.member() && !self.is_reading() && !self.fetching_entries();
        let mut channels = self.text_channel_ids().into_iter();
        let channel = channels.find(|&ch| may && self.may_answer(ch));
        let device = self.device_key();
        if let Some(ask) = self.names.asks_in(channel, device, now) {
            self.ask_for_keyring(ask.channel, None, &[], ask.not_from.as_slice(), true);
        }
    }

    pub(crate) fn leaves_names_ask(&mut self, held: &CarriedNamesKeys, just_now: bool) -> bool {
        let (names, around, _) = self.names_parts();
        names.leaves_names_ask(&around, held, just_now)
    }

    /// Whether names here can't be opened any more by anyone.
    pub fn names_lost(&self) -> bool {
        self.names
            .names_lost(&self.names_around(), self.names_standing())
    }

    /// Whether `change_anew` would name a new key.
    pub fn may_name_anew(&self) -> bool {
        self.names
            .may_name_anew(&self.names_around(), self.names_standing())
    }

    /// From when on this member may name the names anew though they manage
    /// nothing here.
    pub fn may_name_anew_at(&self) -> Option<u64> {
        self.names
            .may_name_anew_at(&self.names_around(), self.names_standing())
    }

    /// Names a new key for the names here.
    pub fn name_anew(&mut self, now_ms: u64) -> bool {
        self.set_time(now_ms);
        let standing = self.names_standing();
        let (names, around, out) = self.names_parts();
        match names.name_anew(&around, out, standing, now_ms) {
            ToSubmit::Nothing => false,
            ToSubmit::Change => {
                self.submit_next();
                self.pump();
                true
            }
        }
    }

    pub(crate) fn not_named_anew(&mut self, stale: bool) {
        let me = self.identity();
        match Names::not_named_anew(me, &mut self.out, stale) {
            Refused::Fetch => self.fetch_entries(),
            Refused::SubmitNext => self.submit_next(),
        }
    }

    /// Draws when to name a new key, if one is due that this app may name.
    pub(crate) fn plan_names_key(&mut self) {
        let offline = self.appears_offline();
        let (names, around, _) = self.names_parts();
        names.plan_names_key(&around, offline);
    }

    pub(crate) fn names_key_due_wakeup(&self) -> Option<u64> {
        self.names.names_key_due_wakeup(&self.names_around())
    }

    pub(crate) fn names_key_due_tick(&mut self) {
        let offline = self.appears_offline();
        let (names, around, out) = self.names_parts();
        match names.names_key_due_tick(&around, out, offline) {
            ToSubmit::Nothing => {}
            ToSubmit::Change => self.submit_next(),
        }
    }

    pub(crate) fn renews_names_key(&self, change: &Change) -> bool {
        self.names.renews_names_key(self.identity(), change)
    }

    pub(crate) fn nickname_again(&self, c: &Community) -> Option<Change> {
        self.names.nickname_again(&self.names_around(), c)
    }

    /// The change that names a key on top of `c` and shows nobody another name.
    pub(crate) fn nickname_anew(&self, c: &Community) -> Option<Change> {
        self.names
            .nickname_anew(&self.names_around(), self.names_standing(), c)
    }

    /// Who last named a names key that opens none of those before it.
    pub fn named_anew(&self) -> Option<(PublicKey, u64)> {
        self.names.named_anew(self.replay.community.as_ref())
    }

    /// As `change`, by someone who said that names are to be written anew:
    /// where this device holds no names key (`may_name_anew`), a change that
    /// writes a name names one. Where it holds one by the time the change
    /// goes out, that seals the name as ever.
    pub fn change_anew(&mut self, change: Change, now_ms: u64) -> bool {
        self.queue_change(change, None, now_ms, true)
    }

    pub(crate) fn no_names_key(&self) -> &'static str {
        self.names
            .no_names_key(&self.names_around(), self.names_standing())
    }

    pub(crate) fn names_key_for(
        &self,
        c: &Community,
        change: &Change,
    ) -> (Option<NamesKey>, Option<pb::NamesKeyStep>) {
        let (around, standing) = (self.names_around(), self.names_standing());
        self.names.names_key_for(&around, standing, c, change)
    }

    pub(crate) fn waits_for_names_key(&self, c: &Community, change: &Change) -> bool {
        let (around, standing) = (self.names_around(), self.names_standing());
        self.names.waits_for_names_key(&around, standing, c, change)
    }

    pub(crate) fn names_key_carried(&self, slot: Id, head: Option<Head>) -> Option<KeyId> {
        self.names
            .names_key_carried(&self.names_around(), slot, head)
    }

    /// The names key that seals what is written now, if this device was given it.
    pub fn names_key(&self) -> Option<NamesKey> {
        self.names.names_key(self.replay.community.as_ref())
    }

    /// The names key for a link to carry.
    pub fn names_key_for_links(&self) -> Option<NamesKey> {
        self.names
            .names_key_for_links(self.replay.community.as_ref())
    }

    /// The newest names key this device holds.
    pub fn newest_names_key_held(&self) -> Option<NamesKey> {
        self.names
            .newest_names_key_held(self.replay.community.as_ref())
    }

    /// Has the device carry the log's first names key, where it is held.
    fn carry_names_key(&mut self) {
        let community = self.replay.community.as_ref();
        if let Some(key) = self.names.first_names_key(community) {
            self.device.carry_names_key(key);
        }
    }

    pub(crate) fn names_keys_may_come(&mut self) {
        let now_ms = self.out.clock.now_ms;
        self.names.names_keys_may_come(now_ms);
    }

    /// Whether what names are shown by changed since the last call.
    pub fn take_names_moved(&mut self) -> bool {
        self.names.take_moved()
    }

    /// Whether what names are shown by, or an event not yet taken, may have
    /// changed what is shown since the last `take`.
    pub fn view_may_have_moved(&self) -> bool {
        self.names.moved() || self.out.has_events()
    }

    /// The community with its names as members see them: sealed names opened
    /// with the names keys held, placeholders where they don't open.
    pub fn shown_community(&self) -> Option<Community> {
        self.replay.community.as_ref().map(|c| self.names.shown(c))
    }

    /// The names keys this device holds, for `names::show`.
    pub fn names_keys(&self) -> &NamesKeys {
        self.names.names_keys()
    }

    /// The names keys to keep, in the order another engine takes them.
    pub fn kept_names_keys(&self) -> impl Iterator<Item = NamesKey> {
        let community = self.replay.community.as_ref();
        self.names.kept_keys(community).into_iter()
    }

    /// Forgets which changes may name a key but for those still to go.
    pub(crate) fn keep_queued_anew(&mut self) {
        let keep: Vec<_> = self
            .changes()
            .iter()
            .chain(self.submitted())
            .map(|a| a.change.clone())
            .collect();
        self.names.keep_anew(&keep);
    }

    /// What was saved of names, once the log is replayed.
    pub(crate) fn restore_names_saved(
        &mut self,
        lacked_since_ms: u64,
        telling: Option<&pb::NamesKeyTelling>,
        told: &[Vec<u8>],
    ) {
        self.names.restore_lacked(lacked_since_ms);
        self.learn_names_keys();
        self.names.restore_told(telling, told);
    }

    pub(crate) fn keep_app_set_names(&mut self, before: &mut Engine) {
        let bound = before.replay.community.as_ref().map(|c| c.bound.clone());
        self.names.take_app_set(&mut before.names);
        self.all_bound_now(&bound.unwrap_or_default());
    }

    /// Whether the group in `slot` has reached what the log asks of it, which
    /// a message with a newer names key needs.
    fn takes_names_key(&self, slot: Id) -> bool {
        let newest = self.slot_newest(slot);
        let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
        group
            .and_then(Group::head)
            .is_some_and(|head| head.sequence >= newest)
    }

    /// The group in `slot` as telling a key goes by it: as it is now, not to
    /// be kept past anything that changes it.
    fn names_taker(&self, slot: Id) -> Taker {
        let takes = self.takes_names_key(slot);
        let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
        Taker {
            slot,
            takes,
            may_move: !takes && self.may_commit(slot),
            inside: group.is_some(),
        }
    }

    /// Has `telling_tick` look in `after` ms, or sooner where it will
    /// already, where a key is still to be told.
    pub(crate) fn plan_telling(&mut self, after: u64) {
        let (names, around, _) = self.names_parts();
        names.plan_telling(&around, after);
    }

    /// The log took this device's `entry`, which makes the change `plain`
    /// before its names were sealed.
    pub(crate) fn named_names_key(&mut self, entry: &Signed, plain: Option<&Change>) {
        let (names, around, _) = self.names_parts();
        match names.named_names_key(&around, entry, plain) {
            Look::No => {}
            Look::Now => self.telling_tick(),
        }
    }

    pub(crate) fn telling_wakeup(&self) -> Option<u64> {
        self.names.telling_wakeup(&self.session)
    }

    /// Tells the key in the groups where this device's turn has come, and
    /// looks where else it is to be told, for one key after another.
    pub(crate) fn telling_tick(&mut self) {
        loop {
            let now = self.out.clock.now_ms;
            let Some(due) = self.names.telling_due(&self.session, now) else {
                return;
            };
            for slot in due.turns {
                self.tell_in(slot);
                self.sync_slot(slot);
            }
            if !(due.looks && self.tell_names_key()) {
                return;
            }
        }
    }

    /// Tells the key in the groups that reach whoever it hasn't. Returns
    /// whether it is done with it, so that another may be due.
    fn tell_names_key(&mut self) -> bool {
        let waits: BTreeSet<Id> = self.names.telling_waits().collect();
        let texts = self.text_channel_ids().into_iter();
        let mut slots: BTreeSet<Id> = texts.filter_map(|ch| self.slot_of(ch)).collect();
        slots.extend(waits);
        let takers: Vec<Taker> = slots.into_iter().map(|s| self.names_taker(s)).collect();
        let (names, around, out) = self.names_parts();
        match names.tell_names_key(&around, out, &takers) {
            Tells::Done => true,
            Tells::In(slots) => {
                // Each is looked at anew: a sync comes between them.
                for slot in slots {
                    self.names.row_goes(self.out.clock.now_ms);
                    self.tell_in(slot);
                    self.sync_slot(slot);
                }
                false
            }
        }
    }

    /// Before `entry`, just come: the members who see no text channel, where
    /// it may let them into one and there is a newer names key to have.
    pub(crate) fn members_in_no_channel(&self, entry: &pb::CommunityEntry) -> BTreeSet<PublicKey> {
        let fetching = self.fetching_entries();
        self.names
            .members_in_no_channel(&self.names_around(), fetching, entry)
    }

    /// After an entry, which may have let those of `blind` into a channel.
    pub(crate) fn telling_after(&mut self, blind: &BTreeSet<PublicKey>) {
        let stuck = (self.names.telling_waits()).any(|slot| !self.names_taker(slot).may_take());
        let (names, around, _) = self.names_parts();
        names.telling_after(&around, stuck, blind);
    }

    /// Queues the message that tells the key in the group in `slot`, if it
    /// is to be told there, none is waiting, and whoever went is out of it.
    pub(crate) fn tell_in(&mut self, slot: Id) {
        let now = self.out.clock.now_ms;
        if !(self.names.is_to_tell(slot)
            && self.takes_names_key(slot)
            && self.names.turn_has_come(slot, now))
        {
            return;
        }
        let Some(group) = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref()) else {
            return;
        };
        let channels = self.slot_channels(slot);
        let queued = |ch: &Id| {
            let outbox = self.outbox.queues.get(ch);
            outbox.is_some_and(|o| o.iter().any(|o| matches!(o, Outgoing::NamesKey)))
        };
        if channels.iter().any(queued) {
            return;
        }
        let carried = |ch: &&Id| group.channel_epoch(**ch).is_some() && self.reads_texts(**ch);
        if let Some(&channel) = channels.iter().find(carried) {
            let queue = self.outbox.queues.entry(channel).or_default();
            queue.push_back(Outgoing::NamesKey);
        }
    }

    /// The server took a message of the group in `slot` that carried the
    /// names key `id`.
    pub(crate) fn told_names_key(&mut self, slot: Id, id: KeyId) {
        let channels = self.slot_channels(slot);
        match self.names.told_names_key(&mut self.out, channels, slot, id) {
            Left::Waits => {}
            Left::Nothing => {
                if self.tell_names_key() {
                    self.telling_tick();
                }
            }
        }
    }

    /// The server refused the message for the key in the group in `slot`.
    pub(crate) fn names_key_untold(&mut self, slot: Id) {
        self.names.names_key_untold(slot);
    }

    /// A message in `channel` carried the names key `id`.
    pub(crate) fn heard_names_key(&mut self, channel: Id, id: KeyId) {
        let Some(slot) = self.slot_of(channel) else {
            return;
        };
        let (names, around, _) = self.names_parts();
        let carried = names.heard_names_key(&around, id);
        self.told_names_key(slot, carried.0);
    }

    /// Takes a names key from `from`. A new one is carried, may open
    /// statuses, and may make another due.
    fn take_names_key(&mut self, key: NamesKey, from: Option<PublicKey>) -> Came {
        let community = self.replay.community.as_ref();
        let came = self.names.take_names_key(community, key, from);
        if let Came::New = came {
            self.carry_names_key();
            self.reopen_statuses();
            self.plan_names_key();
        }
        came
    }

    /// Offers a names key (from an invite, a link or an engine before this one):
    /// kept, and used once the log names its id.
    pub fn offer_names_key(&mut self, key: NamesKey) {
        if let Came::New = self.take_names_key(key, None) {
            self.names.offered(&mut self.out);
        }
    }

    pub(crate) fn learn_names_keys(&mut self) {
        let Some(c) = &self.replay.community else {
            return;
        };
        match self.names.learn_names_keys(c, &self.keys.identity) {
            Came::Known => {}
            Came::New => {
                self.reopen_statuses();
                self.carry_names_key();
            }
        }
    }

    pub(crate) fn offer_carried_names_keys(&mut self, channel: Id, heard: &CarriedNamesKeys) {
        if let Some(id) = self.learn_carried_names_keys(heard) {
            self.heard_names_key(channel, id);
        }
    }

    pub(crate) fn learn_carried_names_keys(&mut self, heard: &CarriedNamesKeys) -> Option<KeyId> {
        if let Some(key) = heard
            .first
            .filter(|key| self.names_key_id_of(key).is_some())
        {
            self.offer_names_key(key);
        }
        let key = heard.newest?;
        let id = self.names_key_id_of(&key);
        if id.is_some() {
            self.offer_names_key(key);
        } else {
            // Kept until the log names it; nothing to save yet.
            let _ = self.take_names_key(key, Some(heard.from));
        }
        id
    }

    fn names_key_id_of(&self, key: &NamesKey) -> Option<KeyId> {
        self.names
            .names_key_id_of(self.replay.community.as_ref(), key)
    }

    /// The log is read to its end, and `unnamed` where it names no key though
    /// this member is to give it one.
    pub(crate) fn names_caught_up(&mut self, unnamed: bool) {
        // A log founded before names were sealed gets a key from its
        // owner's device, once a session.
        if self.names.starts_naming(unnamed) {
            let (key, id) = moose_core::names::new_key(&self.keys.identity);
            self.offer_names_key(key);
            self.changes_mut()
                .push_back(moose_core::names::naming(&id).into());
        }
        // One this device made may have landed as it closed, untold.
        if self.signed_in() && self.names.looks_at_telling() {
            self.plan_telling(PAGES_COME_MS);
        }
        self.names.forget_due();
        self.plan_names_key();
        self.plan_binding();
    }

    /// What `member` is called, wherever they are: here, gone, or under another
    /// key since.
    pub fn called(&self, member: &PublicKey) -> Called {
        self.names.called(&self.names_around(), member)
    }

    /// The same, by the record `c` of who is here.
    pub(crate) fn called_in(&self, c: Option<&Community>, member: &PublicKey) -> Called {
        self.names.called_in(&self.names_around(), c, member)
    }

    /// Whether `member` is a key made for this community, whose name is in what
    /// they wrote and not in the log. So is one that only what they wrote shows.
    pub fn is_member_key(&self, member: &PublicKey) -> bool {
        self.names.is_member_key(&self.names_around(), member)
    }

    /// What the log last said of `member`, also once they left, or one that lost
    /// to it where it never knew them.
    pub fn last_said(&self, member: &PublicKey) -> Option<Last> {
        self.names.last_said(&self.names_around(), member)
    }

    /// Entries that this log doesn't hold: whom only they know has a name all
    /// the same.
    pub(crate) fn names_in_lost<'a>(&self, entries: impl IntoIterator<Item = &'a Signed>) {
        self.names.names_in_lost(entries);
    }

    /// Who stands behind `member`, as the texts this device opened show it:
    /// nobody where that isn't known or not certain.
    pub fn member_profile(&self, member: &PublicKey) -> Option<&moose_core::member::Profile> {
        self.names.member_profile(&self.names_around(), member)
    }

    /// The name of whoever stands behind `member`, as far as one was seen who
    /// may be them.
    pub fn name_behind(&self, member: &PublicKey) -> Option<&str> {
        self.names.name_behind(&self.names_around(), member)
    }

    /// Whether anything named somebody else as `member`, who may be using their
    /// key.
    pub fn doubted(&self, member: &PublicKey) -> bool {
        self.names.doubted(&self.names_around(), member)
    }

    /// Whether nothing shows that the name of `member` is theirs, and nothing
    /// contradicts it.
    pub fn unconfirmed(&self, member: &PublicKey) -> bool {
        self.names.unconfirmed(&self.names_around(), member)
    }
}
