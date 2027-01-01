//! The engine's part in names: what it lends them, and what the app asks
//! about members.

use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::names::called::{Called, Last};
use crate::names::lost::Refused;
use crate::names::telling::text_channels;
use crate::names::{Around, Names, NamesView, Standing, ToSubmit};
use crate::out::{Clock, Out};
use crate::session::Session;
use crate::*;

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
        let (view, standing) = (NamesView::new(self), self.names_standing());
        self.names.names_key_for(&view, standing, c, change)
    }

    pub(crate) fn waits_for_names_key(&self, c: &Community, change: &Change) -> bool {
        let (view, standing) = (NamesView::new(self), self.names_standing());
        self.names.waits_for_names_key(&view, standing, c, change)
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
