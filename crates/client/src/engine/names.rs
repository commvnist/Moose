//! The engine's part in names: what it lends them, and what the app asks
//! about members.

use crate::history::Replay;
use crate::layout::{Layout, Seen};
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
        secrets: &keys.secrets,
        account: &keys.account,
        session,
        seen: Seen {
            layout,
            replay,
            me: keys.id(),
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
            && !self.fetching_entries()
            && !self.giving_back()
            && !self.log_differs()
            && self.history.heads_settled()
    }

    /// Whether this device is in step and has read the newest messages.
    fn has_read_all(&self) -> bool {
        let channels = self.text_channel_ids();
        self.log_is_settled() && channels.iter().all(|&ch| self.has_read(ch))
    }

    /// Whether this device has read what was last written in `channel`.
    fn has_read(&self, channel: Id) -> bool {
        let slot = self.slot_of(channel);
        slot.is_some_and(|slot| self.groups.is_settled(slot))
            && self.messages.read_to_the_end(channel)
            && !self.asked(|p| matches!(p, Pending::ControlRows { channel: of } if *of == channel))
    }

    /// Whether, besides, the group that carries `channel` holds this device
    /// alone.
    fn reads_alone(&self, channel: Id) -> bool {
        let Some(slot) = self.slot_of(channel) else {
            return false;
        };
        let group = self.groups.group_of(slot);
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
        self.out.requests.pending_requests().any(such)
    }

    /// Whether another device in `channel`'s group could answer this one.
    fn may_answer(&self, channel: Id) -> bool {
        let group = self
            .slot_of(channel)
            .and_then(|slot| self.groups.group_of(slot));
        let others =
            group.is_some_and(|g| g.members().len() > 1 && g.channel_epoch(channel).is_some());
        others && self.may_send(channel)
    }

    /// What follows from what was read and answered, before the app takes
    /// what came of it.
    pub(crate) fn names_checked_for_take(&mut self) {
        let standing = self.names_standing();
        let (names, around, out) = self.names_parts();
        names.refresh_for_take(&around, out, standing);
        self.name_closed_again();
        self.ask_beside();
    }

    /// Asks for the names of what this member sees and this device lacks.
    fn ask_beside(&mut self) {
        let me = self.identity();
        if !self.signed_in() || !self.member() || self.fetching_entries() || self.log_differs() {
            return;
        }
        let Some(c) = &self.replay.community else {
            return;
        };
        for ask in self.names.asks_beside(c, &me) {
            self.request(Pending::Names, Request::GetNames(ask));
        }
    }

    /// The names module, for those that send entries of their own.
    pub(crate) fn names(&self) -> &Names {
        &self.names
    }

    pub(crate) fn names_mut(&mut self) -> &mut Names {
        &mut self.names
    }

    /// Sealed names came, by themselves or with entries of the log.
    pub(crate) fn names_came(&mut self, names: Vec<pb::SealedName>) {
        let Some(c) = self.replay.community.as_ref().filter(|_| !names.is_empty()) else {
            return;
        };
        if self.names.take_beside(c, names) {
            self.keep(Keep::State);
            self.out.tell(Event::CommunityChanged);
        }
    }

    /// The server lacks names, since it was put back to an older state.
    pub(crate) fn names_lacked(&mut self, hashes: &[Vec<u8>]) {
        self.names.server_lacks(hashes, self.out.clock.now_ms);
    }

    pub(crate) fn give_names_tick(&mut self) {
        for names in self.names.gives_beside(self.out.clock.now_ms) {
            self.request(Pending::GiveNames, Request::GiveNames(names));
        }
    }

    pub(crate) fn names_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Names, Reply::Names(names)) => self.names_came(names.names),
            (Pending::GiveNames, Reply::Ok(_)) => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    /// Writes this person's own name again where nobody who came with the
    /// newest names key can read it ([`Names::own_name_is_closed`]), once a
    /// connection.
    fn name_closed_again(&mut self) {
        let me = self.identity();
        let name = self.session.own_name().filter(|name| !name.is_empty());
        let (Some(name), Some(c)) = (name, &self.replay.community) else {
            return;
        };
        let closed = self.log_is_settled()
            && self.names.own_name_is_closed(c, &me)
            && self.appears_offline() != Some(true)
            && c.base_permissions(&me)
                .contains(Permissions::CHANGE_NICKNAME);
        if !closed || self.out.requests.submitting() || !self.changes().is_empty() {
            return;
        }
        let change = Change::SetNickname(pb::SetNickname {
            member: me.to_vec(),
            nickname: name.to_owned(),
            ..Default::default()
        });
        if self.names.writes_own_name() {
            self.changes_mut().push_back(change.into());
            self.submit_next();
            self.pump();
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

    /// Asks for the newest names key once it is time, and gives others those
    /// held here where they asked and nobody else did: every message carries
    /// them, so one that says nothing else does.
    pub(crate) fn ask_for_names(&mut self) {
        self.answer_for_names();
        let (names, around, _) = self.names_parts();
        names.plan_names_ask(&around);
        let now = self.out.clock.now_ms;
        if !self.names.names_ask_due(now) {
            return;
        }
        let may = self.signed_in() && self.member() && !self.fetching_entries();
        let mut channels = self.text_channel_ids().into_iter();
        let channel = channels.find(|&ch| may && self.may_answer(ch));
        if let Some(channel) = self.names.asks_in(channel, now) {
            let wanted = pb::content::Kind::NamesKeyWanted(pb::NamesKeyWanted {});
            self.say(channel, Some(wanted));
        }
    }

    fn answer_for_names(&mut self) {
        let now = self.out.clock.now_ms;
        for channel in self.names.answers_due(now) {
            self.say(channel, None);
        }
    }

    fn say(&mut self, channel: Id, kind: Option<pb::content::Kind>) {
        let content = pb::Content { kind };
        self.outbox.push(channel, Outgoing::Control(content));
        self.sync_channel(channel);
    }

    /// Another device asks for the newest names key by a message that carried
    /// `held`, `just_now` or while this one was away. Any that can give more
    /// answers a little later, unless another has by then.
    pub(crate) fn names_key_wanted(
        &mut self,
        channel: Id,
        held: &CarriedNamesKeys,
        just_now: bool,
    ) {
        if self.leaves_names_ask(held, just_now) || !self.may_send(channel) {
            return;
        }
        let slot = self.slot_of(channel);
        let group = slot.and_then(|slot| self.groups.group_of(slot));
        // But for this one and who asks.
        let others = group.map_or(0, |g| g.members().len().saturating_sub(2));
        let now = self.out.clock.now_ms;
        self.names.plan_answer(channel, others as u64, now);
    }

    /// A message of `channel` carried the keys `heard`.
    pub(crate) fn heard_names_keys(&mut self, channel: Id, heard: &CarriedNamesKeys) {
        let (names, around, _) = self.names_parts();
        names.answered_by(&around, channel, heard);
        self.offer_carried_names_keys(channel, heard);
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

    /// Whether the group in `slot` has reached what the log asks of it, which
    /// a message with a newer names key needs.
    fn takes_names_key(&self, slot: Id) -> bool {
        let newest = self.slot_newest(slot);
        let group = self.groups.group_of(slot);
        group
            .and_then(Group::head)
            .is_some_and(|head| head.sequence >= newest)
    }

    /// The group in `slot` as telling a key goes by it: as it is now, not to
    /// be kept past anything that changes it.
    fn names_taker(&self, slot: Id) -> Taker {
        let takes = self.takes_names_key(slot);
        let group = self.groups.group_of(slot);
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
        let Some(group) = self.groups.group_of(slot) else {
            return;
        };
        let channels = self.slot_channels(slot);
        let queued = |ch: &Id| {
            let mut queue = self.outbox.in_channel(*ch);
            queue.any(|o| matches!(o, Outgoing::NamesKey))
        };
        if channels.iter().any(queued) {
            return;
        }
        let carried = |ch: &&Id| group.channel_epoch(**ch).is_some() && self.reads_texts(**ch);
        if let Some(&channel) = channels.iter().find(carried) {
            self.outbox.push(channel, Outgoing::NamesKey);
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
        match self.names.learn_names_keys(c, &self.keys.secrets) {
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
            let (key, id) = moose_core::names::new_key(self.keys.secrets.newest());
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
    }

    /// What `member` is called, here or gone. None where nothing here gives
    /// them a name, or none that this device reads.
    pub fn called(&self, member: &PublicKey) -> Option<String> {
        self.names.called(&self.names_around(), member)
    }

    /// The same, by the record `c` of who is here.
    pub(crate) fn called_in(&self, c: Option<&Community>, member: &PublicKey) -> Option<String> {
        self.names.called_in(&self.names_around(), c, member)
    }

    /// Entries that this log doesn't hold: whom only they know has a name all
    /// the same.
    pub(crate) fn names_in_lost<'a>(&self, entries: impl IntoIterator<Item = &'a Signed>) {
        self.names.names_in_lost(&self.names_around(), entries);
    }
}
