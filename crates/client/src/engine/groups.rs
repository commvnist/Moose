//! The engine's part in the channels' groups: what it lends them, the order of
//! what they do together with other modules, and what the app asks of them.

use moose_core::community::Effect;
use moose_e2ee::encryption::{EncryptionError, Group};

use crate::groups::apart::Now;
use crate::groups::missing_keys::Ask;
use crate::groups::opened::{Judged, Opening};
use crate::groups::place::{Start, Started, Then};
use crate::groups::{Around, Groups, Online};
use crate::layout::Seen;
use crate::out::{Clock, Out};
use crate::presence::Presence;
use crate::restoring::Restoring;
use crate::session::Session;
use crate::*;

/// What groups may see of the engine.
fn around<'a>(
    keys: &'a Keys,
    device: &'a Device,
    session: &'a Session,
    seen: Seen<'a>,
    presence: &'a Presence,
    restoring: &Restoring,
    clock: Clock,
) -> Around<'a> {
    let statuses = &presence.statuses;
    Around {
        keys,
        device,
        session,
        seen,
        clock,
        online: Online {
            who: presence.online(),
            known: presence.online_known(),
            appears_offline: statuses.appears_offline(clock.now_ms),
            undecided_until: statuses.statuses_undecided_until(clock.now_ms),
        },
        log_differs: restoring.log_differs(),
    }
}

impl Engine {
    /// What the groups are read by.
    pub(crate) fn groups_around(&self) -> Around<'_> {
        around(
            &self.keys,
            &self.device,
            &self.session,
            self.seen(),
            &self.presence,
            &self.restoring,
            self.out.clock,
        )
    }

    /// The groups, to be changed, with what they may see and where what they
    /// ask and tell goes.
    pub(crate) fn groups_parts(&mut self) -> (&mut Groups, Around<'_>, &mut Out) {
        let seen = Seen {
            layout: &self.layout,
            replay: &self.replay,
            me: self.keys.id(),
            device: self.device.device_key(),
            now: self.out.clock.now,
        };
        let around = around(
            &self.keys,
            &self.device,
            &self.session,
            seen,
            &self.presence,
            &self.restoring,
            self.out.clock,
        );
        (&mut self.groups, around, &mut self.out)
    }

    pub(crate) fn now_in(&self, channel: Id) -> Now {
        self.groups.now_in(&self.groups_around(), channel)
    }

    /// Whether something this person wrote waits for the slot's group. What
    /// the app itself asks others for can wait a little longer.
    pub(crate) fn writes(&self, slot: Id) -> bool {
        self.outbox.any_written(&self.slot_channels(slot))
    }

    /// [`Around::new_group`].
    pub(crate) fn new_group(
        &self,
        slot: Id,
        at: u64,
        head: Head,
    ) -> Result<Group, EncryptionError> {
        self.groups_around().new_group(slot, at, head)
    }

    /// [`Groups::found_unclaimable`].
    pub(crate) fn found_unclaimable(&mut self, device: PublicKey, none: bool) {
        let now = self.out.clock.now_ms;
        self.groups.found_unclaimable(device, none, now);
    }

    /// [`Groups::ask_segments`].
    pub(crate) fn ask_segments(&mut self, slot: Id) -> Option<(Option<Id>, Request)> {
        let (groups, around, _) = self.groups_parts();
        groups.ask_segments(&around, slot)
    }

    pub(crate) fn replace_in_turn(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        let writes = self.writes(slot);
        let (groups, around, out) = self.groups_parts();
        match groups.replace_in_turn(&around, out, slot, at, writes) {
            Start::Now => return self.replace_group(slot, at),
            Start::Later => self.idle(slot),
            Start::Claiming => {}
        }
        Ok(())
    }

    pub(crate) fn start_again(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        let writes = self.writes(slot);
        let (groups, around, out) = self.groups_parts();
        match groups.start_again(&around, out, slot, at, writes) {
            Start::Now => return self.restart_group(slot, at),
            Start::Later => self.idle(slot),
            Start::Claiming => {}
        }
        Ok(())
    }

    pub(crate) fn outside(&mut self, slot: Id) {
        let writes = self.writes(slot);
        let (groups, around, out) = self.groups_parts();
        match groups.outside(&around, out, slot, writes) {
            Then::Idle => self.idle(slot),
            Then::Look { starts } => self.look_through(slot, starts),
        }
    }

    pub(crate) fn inside(&mut self, slot: Id) {
        let channels = self.slot_channels(slot);
        let (groups, around, out) = self.groups_parts();
        groups.inside(&around, out, slot, &channels);
        self.lost_no_more(slot);
        self.groups.say_taken_out(&mut self.out, slot, channels);
    }

    pub(crate) fn let_go(&mut self, slot: Id) -> Result<(), ClientError> {
        let (groups, around, out) = self.groups_parts();
        groups.let_go(&around, out, slot)?;
        self.unready(slot);
        Ok(())
    }

    /// The server ordered a change of this device's, which `started` the
    /// group or not.
    pub(crate) fn own_change_ordered(&mut self, slot: Id, started: bool) {
        if started {
            self.groups.no_longer_alone(slot);
            for channel in self.groups.slot_carries(slot) {
                self.stands_in_another(slot, channel);
            }
        } else {
            self.stepped(slot);
        }
    }

    pub(crate) fn restart_claimed(&mut self, slot: Id, lease: &pb::CommitLease) {
        let (groups, around, _) = self.groups_parts();
        groups.restart_claimed(&around, slot, lease);
        self.idle(slot);
    }

    pub(crate) fn may_restart(&mut self, slot: Id) -> bool {
        let writes = self.writes(slot);
        let (groups, around, _) = self.groups_parts();
        groups.may_restart(&around, slot, writes)
    }

    pub(crate) fn asked_to_add_anew(&mut self, ask: &pb::ToAddAnew) {
        let (groups, around, _) = self.groups_parts();
        if let Some(device) = groups.asked_to_add_anew(&around, ask) {
            self.groups.may_be_claimed_again(&device);
            self.sync_slot(ask.group);
        }
    }

    pub(crate) fn is_bounded(&self, slot: Id) -> bool {
        self.groups.is_bounded(&self.groups_around(), slot)
    }

    pub(crate) fn heard_beside(&mut self, slot: Id, who: PublicKey) {
        let (groups, around, _) = self.groups_parts();
        groups.heard_beside(&around, slot, who);
    }

    pub(crate) fn somebody_may_add_anew(&mut self) {
        let (groups, around, _) = self.groups_parts();
        groups.somebody_may_add_anew(&around);
    }

    pub(crate) fn asked_anew(&self, slot: Id, group: &Group) -> BTreeSet<PublicKey> {
        self.groups.asked_anew(&self.groups_around(), slot, group)
    }

    pub(crate) fn added_anew(&mut self, slot: Id) {
        self.groups.added_anew(slot);
    }

    pub(crate) fn holds_me(&self, readers: &Readers) -> bool {
        self.groups.holds_me(&self.groups_around(), readers)
    }

    pub(crate) fn outside_paused(&mut self) {
        let (groups, around, out) = self.groups_parts();
        groups.outside_paused(&around, out);
    }

    pub(crate) fn outside_ended(&mut self, slot: Id) {
        let (groups, around, out) = self.groups_parts();
        groups.outside_ended(&around, out, slot);
    }

    pub(crate) fn all_outside_ended(&mut self) {
        let (groups, around, out) = self.groups_parts();
        groups.all_outside_ended(&around, out);
    }

    pub(crate) fn waited_ms(&self, channel: Id) -> u64 {
        self.groups.waited_ms(&self.groups_around(), channel)
    }

    pub(crate) fn taken_out(&mut self, slot: Id, group: &Group, readers: &Readers) {
        self.groups.taken_out(slot, group, readers);
    }

    pub(crate) fn note_meddling(&mut self, slot: Id, by: PublicKey, before: u64, epoch: u64) {
        let (groups, around, _) = self.groups_parts();
        groups.note_meddling(&around, slot, by, before, epoch);
    }

    pub(crate) fn note_broken(
        &mut self,
        slot: Id,
        by: Option<PublicKey>,
        before: u64,
        epoch: u64,
        sure: bool,
    ) {
        let (groups, around, out) = self.groups_parts();
        groups.note_broken(&around, out, slot, by, before, epoch, sure);
    }

    pub(crate) fn noted_saved(&self) -> Vec<pb::GroupNoted> {
        self.groups.noted_saved()
    }

    pub(crate) fn restore_noted(&mut self, groups: &[pb::GroupNoted]) {
        self.groups.restore_noted(groups);
    }

    pub(crate) fn server_ahead(&self) -> Option<i64> {
        self.groups.server_ahead(&self.groups_around())
    }

    pub(crate) fn clocks_agree(&self) -> bool {
        self.groups.clocks_agree(&self.groups_around())
    }

    pub(crate) fn is_their_doing(&self, e: &EncryptionError) -> bool {
        self.groups.is_their_doing(&self.groups_around(), e)
    }

    pub(crate) fn left_out_by(&self, slot: Id) -> Vec<Started> {
        self.groups.left_out_by(&self.groups_around(), slot)
    }

    pub(crate) fn could_be_added(&self) -> bool {
        self.groups.could_be_added(&self.groups_around())
    }

    pub(crate) fn look_outside(&mut self) {
        let (groups, around, out) = self.groups_parts();
        groups.look_outside(&around, out);
    }

    pub(crate) fn online_changed(&mut self) {
        let (groups, around, _) = self.groups_parts();
        groups.online_changed(&around);
    }

    pub(crate) fn judge_opening(&self, signed: &Signed, entry: &pb::CommunityEntry) -> Judged {
        self.groups
            .judge_opening(&self.groups_around(), signed, entry)
    }

    pub(crate) fn openings_after(
        &mut self,
        entry: &pb::CommunityEntry,
        effect: &Effect,
        judged: Judged,
    ) -> Vec<Id> {
        let (groups, around, _) = self.groups_parts();
        groups.openings_after(&around, entry, effect, judged)
    }

    /// Whether `next`, queued in `channel`, waits for the person, or for
    /// somebody in charge ([`crate::Engine::waits_for_owner`]): words they
    /// wrote. A deletion takes words away, an edit of a message deleted
    /// since says none, and the rest carries none.
    pub(crate) fn waits_for_person(&self, channel: Id, next: &Outgoing) -> bool {
        crate::history::text_waits_for_person(
            next,
            self.groups.opening(channel).is_some(),
            self.waits_for_owner(channel),
            matches!(next, Outgoing::Text(text) if self.says_nothing(channel, text)),
        )
    }

    /// Whether `next` waits for the person, or for the member's allowance. Asking for keys doesn't: they tell that. Nor does what
    /// costs nothing wait for the allowance.
    pub(crate) fn waits(&self, channel: Id, next: &Outgoing) -> bool {
        // An edit that says nothing any more stays before the deletion that
        // names it ([`Engine::send_next`] holds it back).
        let over = self.outbox.over_limit(channel, next, self.out.clock.now_ms)
            && !matches!(next, Outgoing::Text(text) if self.says_nothing(channel, text));
        let asks = self.waits_before_signing(channel, next)
            && !matches!(next, Outgoing::Text(text) if self.says_nothing(channel, text));
        self.waits_for_person(channel, next) || asks || over
    }

    /// Whether `next` could only go in a way that tells the server who wrote it,
    /// and so waits for [`Engine::send_signed`], for tokens, or for the log
    /// to explain that. Not what has left already: its answer decides.
    pub(super) fn waits_before_signing(&self, channel: Id, next: &Outgoing) -> bool {
        let Outgoing::Text(text) = next else {
            return false;
        };
        let left = || {
            let front = self.outbox.front(channel);
            front.is_some_and(|front| std::ptr::eq(front, next))
                && self.outbox.with_server(&self.out, channel)
        };
        let around = self.outbox_around();
        self.outbox.asks_before_signing(&around, channel, text) && !left()
    }

    /// The `send_id`s of the texts in `channel` that wait for the person to
    /// send them signed in, or to keep them: once the log is fetched, which
    /// may have slow mode there.
    pub fn held_for_signed(&self, channel: Id) -> Vec<[u8; 16]> {
        if self.fetching_entries() {
            return Vec::new();
        }
        let held = self
            .outbox
            .in_channel(channel)
            .filter_map(|next| match next {
                Outgoing::Text(text) if self.waits_before_signing(channel, next) => {
                    Some(text.send_id)
                }
                _ => None,
            });
        held.collect()
    }

    /// What is asked about what waits in `channel`, if anything does: texts
    /// ([`Engine::held_for_signed`]) and files, for which
    /// [`Engine::send_signed`], [`Engine::wait_unsigned`] and
    /// [`Engine::keep_for_signed`] take the answers.
    pub fn asks_to_sign(&self, channel: Id) -> Option<Question> {
        let held = self.held_for_signed(channel);
        let mut texts = self.outbox.in_channel(channel).filter_map(|o| match o {
            Outgoing::Text(text) if held.contains(&text.send_id) => Some(text.held_back),
            _ => None,
        });
        let files = self.outbox.asks_for_files(channel);
        if files == Some(Question::Asks) || texts.any(|waits| !waits) {
            return Some(Question::Asks);
        }
        (files.is_some() || !held.is_empty()).then_some(Question::Waits)
    }

    /// An answer to [`Engine::asks_to_sign`]: what waits in `channel` goes on
    /// waiting, and goes by itself once it can go without the person's name.
    pub fn wait_unsigned(&mut self, channel: Id, now_ms: u64) {
        self.set_time(now_ms);
        let held = self.held_for_signed(channel);
        self.outbox.hold_back(channel, &held);
        self.outbox.files_told(channel, Word::Waits);
        self.out.tell(Event::CommunityChanged);
    }

    /// Another answer: no text that waits in `channel` goes. The `send_id`s
    /// of the new messages among it are given, for the app to take back into
    /// a field; the rest, edits and reactions, is given up and said so.
    pub fn keep_for_signed(&mut self, channel: Id, now_ms: u64) -> Vec<[u8; 16]> {
        self.set_time(now_ms);
        self.news();
        let held = self.held_for_signed(channel);
        let mut messages = Vec::new();
        let mut rest = Vec::new();
        for next in self.outbox.in_channel(channel) {
            if let Outgoing::Text(text) = next
                && held.contains(&text.send_id)
            {
                match &text.content.kind {
                    Some(pb::content::Kind::Text(_)) => messages.push(text.send_id),
                    _ => rest.push(text.clone()),
                }
            }
        }
        let gone: BTreeSet<[u8; 16]> = rest.iter().map(|text| text.send_id).collect();
        self.drop_queued(channel, |text| gone.contains(&text.send_id));
        for text in rest {
            self.unsent(
                channel,
                &text,
                "Not sent: this server takes it only with your name now.",
            );
        }
        if messages.is_empty() {
            self.outbox.answered_who(channel);
        }
        self.out.tell(Event::CommunityChanged);
        messages
    }

    /// The log was fetched: the person is asked about what waits still.
    pub(crate) fn asks_who_waits(&mut self) {
        let mut waiting = self.outbox.waiting_channels();
        let asks = waiting.any(|channel| !self.held_for_signed(channel).is_empty());
        drop(waiting);
        if asks {
            self.out.tell(Event::CommunityChanged);
        }
    }

    /// The person's answer to [`Engine::asks_to_sign`]: what waits in
    /// `channel` goes, signed in. To keep one instead,
    /// [`Engine::forget_queued`].
    pub fn send_signed(&mut self, channel: Id, now_ms: u64) {
        self.set_time(now_ms);
        self.news();
        let held = self.held_for_signed(channel);
        if held.is_empty() && self.outbox.asks_for_files(channel).is_none() {
            return;
        }
        self.outbox.files_told(channel, Word::Agreed);
        (self.outbox).agreed_to_sign(&mut self.out, channel, &held);
        self.out.tell(Event::CommunityChanged);
        self.sync_channel(channel);
        self.pump();
    }

    /// Puts what doesn't wait before what does in `channel`'s queue, each in
    /// its order.
    pub(crate) fn pass_waiting(&mut self, channel: Id) {
        let queued = self.outbox.in_channel(channel);
        let waits: Vec<bool> = queued.map(|o| self.waits(channel, o)).collect();
        if waits.is_sorted() {
            return;
        }
        self.outbox.pass(channel, &waits);
    }

    /// The channels where a text waits as they are open against the rules,
    /// with what each's [`Opening::mark`] is: for a program, which has nobody
    /// to ask, to say so.
    pub fn texts_waiting(&self) -> Vec<(Id, u64)> {
        let open = self.groups.openings();
        let waits = open.filter(|&(&channel, _)| {
            let mut queued = self.outbox.in_channel(channel);
            queued.any(|next| self.waits_for_person(channel, next))
        });
        waits.map(|(channel, o)| (*channel, o.mark())).collect()
    }

    pub fn opening(&self, channel: Id) -> Option<&Opening> {
        self.groups.opening(channel)
    }

    pub(crate) fn gets_no_keys(&self, channel: Id, member: &PublicKey) -> bool {
        self.groups
            .gets_no_keys(&self.groups_around(), channel, member)
    }

    pub fn send_anyway(&mut self, channel: Id, mark: u64, now_ms: u64) {
        self.set_time(now_ms);
        self.news();
        let (groups, around, _) = self.groups_parts();
        if !groups.accept_opening(&around, channel, mark) {
            return;
        }
        self.keep(Keep::State);
        self.out.tell(Event::CommunityChanged);
        self.sync_channel(channel);
        self.pump();
    }

    pub(crate) fn ask_keyring(
        &mut self,
        channel: Id,
        missing_older: bool,
        wrong_key: Option<u64>,
        failed_from: BTreeSet<PublicKey>,
    ) {
        let (groups, around, out) = self.groups_parts();
        let ask = groups.ask_keyring(&around, out, channel, missing_older, wrong_key, failed_from);
        self.send_ask(channel, ask);
    }

    /// Sends what [`Groups::ask_keyring`] chose to ask for in `channel`.
    fn send_ask(&mut self, channel: Id, ask: Option<Ask>) {
        let Some(ask) = ask else {
            return;
        };
        let not_from: Vec<_> = ask.not_from.into_iter().collect();
        self.ask_for_keyring(channel, ask.below, &ask.epochs, &not_from, false);
    }

    /// Asks `channel`'s readers but `not_from` for its keys of `epochs` and
    /// those below `below`, or for the newest; or (`for_names`) for the names
    /// keys that come with them.
    pub(crate) fn ask_for_keyring(
        &mut self,
        channel: Id,
        below: Option<u64>,
        epochs: &[u64],
        not_from: &[PublicKey],
        for_names: bool,
    ) {
        let (groups, around, _) = self.groups_parts();
        let request = groups.ask_for_keyring(&around, channel, below, epochs, not_from, for_names);
        self.outbox.push(channel, Outgoing::Control(request));
        self.sync_channel(channel);
    }

    pub(crate) fn no_longer_there(&mut self, channel: Id, ids: &[u64], came: &pb::Messages) {
        self.groups.no_longer_there(channel, ids, came);
    }

    pub(crate) fn tell_lacking(&mut self) {
        let (groups, around, out) = self.groups_parts();
        groups.tell_lacking(&around, out);
    }

    pub(crate) fn missing_keys_wakeup(&self) -> Option<u64> {
        let ready = |channel| self.messages.ready(channel);
        self.groups.missing_keys_wakeup(ready)
    }

    pub(crate) fn missing_keys_tick(&mut self) {
        self.answer_late();
        let now = self.out.clock.now_ms;
        let ready = |channel| self.messages.ready(channel);
        for channel in self.groups.due_to_ask(now, ready) {
            let (groups, around, out) = self.groups_parts();
            let ask = groups.ask_again(&around, out, channel);
            self.send_ask(channel, ask);
        }
        self.look_for_messages();
    }

    /// Answers the requests nobody else answered in time, if this device
    /// still may.
    fn answer_late(&mut self) {
        let now = self.out.clock.now_ms;
        let ready = |channel| self.messages.ready(channel);
        for (channel, late) in self.groups.take_late(now, ready) {
            let (groups, around, _) = self.groups_parts();
            if let Some(answer) = groups.answer_late(&around, channel, late) {
                self.outbox.push(channel, Outgoing::Control(answer));
                self.sync_channel(channel);
            }
        }
    }

    /// Looks whether the server still has the messages that wait for a key.
    fn look_for_messages(&mut self) {
        let messages = &self.messages;
        let seen = Seen {
            layout: &self.layout,
            replay: &self.replay,
            me: self.keys.id(),
            device: self.device.device_key(),
            now: self.out.clock.now,
        };
        let around = around(
            &self.keys,
            &self.device,
            &self.session,
            seen,
            &self.presence,
            &self.restoring,
            self.out.clock,
        );
        let ready = |channel| messages.ready(channel);
        for (channel, all) in self.groups.look_for_messages(&around, ready) {
            for ids in all.chunks(MAX_PINS) {
                self.load_messages(channel, ids.to_vec());
            }
        }
    }

    pub(crate) fn stands_in_another(&mut self, slot: Id, channel: Id) {
        let (groups, around, _) = self.groups_parts();
        let Some((now, ids)) = groups.stands_in_another(&around, slot, channel) else {
            return;
        };
        self.load_told(channel, ids);
        self.groups.ask_soon(channel, now);
    }

    /// The slot's group took a step.
    pub(crate) fn stepped(&mut self, slot: Id) {
        let channels = self.groups.slot_carries(slot);
        for channel in channels {
            let (groups, around, _) = self.groups_parts();
            let ids = groups.stepped_in(&around, slot, channel);
            self.load_told(channel, ids);
        }
    }

    pub(crate) fn stays_saved(&self) -> Vec<pb::ChannelStay> {
        self.groups.stays_saved()
    }

    pub(crate) fn restore_stays(&mut self, stays: &[pb::ChannelStay]) {
        self.groups.restore_stays(stays);
    }

    pub(crate) fn told_keys_wakeup(&self) -> Option<u64> {
        let ready = |channel| self.messages.ready(channel);
        self.groups.told_keys_wakeup(&self.groups_around(), ready)
    }

    /// Tells and asks for what is due.
    pub(crate) fn told_keys_tick(&mut self) {
        if self
            .told_keys_wakeup()
            .is_none_or(|at| self.out.clock.now_ms < at)
        {
            return;
        }
        let channels = self.groups.known();
        let ready: Vec<Id> = channels.filter(|&c| self.messages.ready(c)).collect();
        for channel in ready {
            let (groups, around, _) = self.groups_parts();
            let (now, ask) = groups.ask_if_due(&around, channel);
            if let Some(content) = ask {
                self.outbox.push(channel, Outgoing::Control(content));
                self.sync_channel(channel);
            }
            if self.groups.tell_begins(channel, now) {
                self.sync_channel(channel);
            }
        }
    }

    pub(crate) fn tells_next(&mut self, channel: Id) -> Option<pb::Content> {
        let (groups, around, _) = self.groups_parts();
        groups.tells_next(&around, channel)
    }

    pub(crate) fn said(&mut self, channel: Id, content: &pb::Content, (id, at): (u64, u64)) {
        let (groups, around, out) = self.groups_parts();
        groups.said(&around, out, channel, content, (id, at));
    }

    pub(crate) fn unsaid(&mut self, channel: Id, content: &pb::Content, behind: bool) {
        let (groups, around, _) = self.groups_parts();
        groups.unsaid(&around, channel, content, behind);
    }

    pub(crate) fn keys_said(
        &mut self,
        channel: Id,
        (id, at): (u64, u64),
        (device, by, epoch): (PublicKey, PublicKey, u64),
        kind: &pb::content::Kind,
    ) {
        let (groups, around, _) = self.groups_parts();
        let ids = groups.keys_said(&around, channel, (id, at), (device, by, epoch), kind);
        self.load_told(channel, ids);
    }

    pub(crate) fn open_with_told(&mut self, channel: Id) {
        let (groups, around, _) = self.groups_parts();
        let ids = groups.open_with_told(&around, channel);
        self.load_told(channel, ids);
    }

    /// Reads again the texts `ids` of `channel`, which a key another member
    /// told may open.
    pub(crate) fn load_told(&mut self, channel: Id, ids: Vec<u64>) {
        if ids.is_empty() {
            return;
        }
        for ids in ids.chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec());
        }
        self.ask_deletions(channel);
    }
}

// -- For the Host of restoring, and what a lost part of the log leaves ------

impl Engine {
    /// For the Host of restoring, which is handed the whole engine
    /// (docs/adr/0021); so is the one below.
    pub(crate) fn hosts_ordered_group(&self, slot: Id) -> Option<&Group> {
        self.groups.ordered_group(slot)
    }

    pub(crate) fn hosts_forget_out_at(&mut self, slot: Id) {
        self.groups.forget_out_at(slot);
    }

    /// Lets go of every group that stood at a head past `base`, in a part of
    /// the log that is lost: it can't follow the server's.
    pub(crate) fn let_go_of_groups_past(&mut self, base: u64) {
        for slot in self.groups.headed_past(base) {
            self.groups.doubt_keys(slot);
            let _ = self.let_go(slot);
        }
    }
}

// -- The server's answers to the requests of groups, and its refusals ------

impl Engine {
    pub(crate) fn groups_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Commits { slot, searching }, Reply::Commits(commits)) => {
                let moved = false;
                self.commits(slot, searching, CommitsPage { commits, moved })?;
            }
            (
                Pending::Welcome {
                    slot,
                    candidate,
                    rest,
                },
                Reply::Welcome(w),
            ) => {
                self.welcome(slot, candidate, rest, &w.welcome, &w.tree)?;
            }
            (Pending::Claim { slot, device }, Reply::KeyPackage(p)) => {
                self.claimed(slot, device, p.package)?;
            }
            (Pending::Claims { slot, devices }, Reply::KeyPackages(p)) => {
                let mut packages = p.packages.into_iter();
                for device in devices {
                    let package = packages.next().unwrap_or_default();
                    if package.is_empty() {
                        self.found_unclaimable(device, true);
                    }
                    self.claimed(slot, device, package)?;
                }
            }
            (Pending::Commit { slot }, Reply::CommitAccepted(_)) => {
                let started = self.groups.commit_accepted(&self.device, slot)?;
                self.own_change_ordered(slot, started);
                self.added_anew(slot);
                self.change_taken(slot);
                self.groups.moved_on(slot, self.out.clock.now_ms);
                self.keep(Keep::Now);
                if started && self.is_bounded(slot) && self.sending(slot) {
                    // What waits goes at once: a member who ends each new
                    // group has heard of this one by now.
                    self.groups.sync_covered(slot);
                    self.follow_log(slot)?;
                    self.sync_slot(slot);
                } else {
                    self.groups.step_over(slot);
                    self.sync_slot(slot);
                }
            }
            (Pending::Segments { slot, page, .. }, Reply::Segments(list)) => {
                self.groups.segments_came(slot);
                self.segments(slot, &list.segments, page)?;
            }
            (Pending::Lease { slot, head }, Reply::CommitLease(_)) => {
                // Synced again from the start: the group and log may have
                // moved while the claim was under way.
                self.groups.claim_granted(slot, head);
                self.idle(slot);
            }
            (Pending::RestartLease { slot }, Reply::CommitLease(lease)) => {
                self.restart_claimed(slot, &lease);
            }
            (Pending::Groups, Reply::Groups(groups)) => self.named(groups),
            (Pending::AddAnew, Reply::Ok(_)) => {}
            (
                Pending::KeyringClaim {
                    channel,
                    message,
                    answer,
                    ..
                },
                Reply::Ok(_),
            ) => {
                self.groups.late_answer_dropped(channel, message);
                self.outbox.push(channel, Outgoing::Control(*answer));
                self.sync_channel(channel);
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn groups_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            Pending::CommitPart { .. } => {}
            // Asked again later, also of an older server, which may be a
            // newer one by then.
            Pending::AddAnew => {}
            Pending::Commits { slot, .. } => {
                self.idle(slot);
                self.group_refused(slot, code, e.message);
            }
            Pending::Welcome {
                slot,
                candidate,
                rest,
            } => {
                if code == ErrorCode::NotFound {
                    self.groups
                        .no_welcome(slot, candidate.group, candidate.epoch);
                }
                self.try_welcomes(slot, rest);
            }
            // Another reader answers it (ALREADY_DONE), or the request is
            // gone: nothing for this device to do, unless the request was
            // asked again and the claim may be held by a member it names.
            Pending::KeyringClaim {
                channel,
                message,
                asker,
                answer,
                unclaimed,
            } => {
                let taken = code == ErrorCode::AlreadyDone;
                if taken && unclaimed {
                    self.groups.late_answer_dropped(channel, message);
                    self.outbox.push(channel, Outgoing::Control(*answer));
                    self.sync_channel(channel);
                } else {
                    let now = self.out.clock.now_ms;
                    self.groups
                        .claim_refused(channel, message, &asker, taken, now);
                }
            }
            Pending::Claim { slot, device } => {
                self.found_unclaimable(device, code == ErrorCode::NotFound);
                self.claimed(slot, device, Vec::new())?;
            }
            // Refused for what it asks, so one by one they would be too: all
            // are asked for together again.
            Pending::Claims { slot, .. } => {
                let again = self.out.clock.now_ms + CLAIMS_AGAIN_MS;
                self.groups.claims_refused(&self.device, slot, again)?;
                self.idle(slot);
            }
            // It may have been ordered all the same: the group's commits say,
            // as after a lost connection.
            Pending::Commit { slot }
                if matches!(code, ErrorCode::Internal | ErrorCode::Unavailable) =>
            {
                self.groups.step_over(slot);
                self.refused_as_behind(slot);
            }
            Pending::Commit { slot } => {
                let follows = self
                    .groups
                    .commit_refused(&self.device, &mut self.out, slot)?;
                match code {
                    ErrorCode::StaleEpoch | ErrorCode::StaleHead => {
                        if code == ErrorCode::StaleHead {
                            self.fetch_entries();
                        }
                        self.refused_as_behind(slot);
                    }
                    ErrorCode::RateLimited => {
                        let at =
                            self.out.clock.now_ms + u64::from(e.wait_ms).min(NOT_BEFORE_MOST_MS);
                        // One that followed an entry is told to wait once that
                        // allowance is used up as well.
                        let newest = self.slot_newest(slot);
                        let until = if follows.is_some_and(|head| head < newest) {
                            u64::MAX
                        } else {
                            newest
                        };
                        self.groups.held_back(slot, at, until);
                        self.idle(slot);
                    }
                    _ => {
                        self.idle(slot);
                        self.fail(Some(self.lead(slot)), e.message);
                    }
                }
            }
            // The server failed at it: asked again a few times, as following
            // the group without an answer loses the keys it would bring.
            Pending::Segments { slot, of, page }
                if matches!(code, ErrorCode::Internal | ErrorCode::Unavailable)
                    && self.groups.asks_segments_again(slot) =>
            {
                let (channel, group) = of.map_or_else(|| (self.lead(slot), slot), |c| (c, 0));
                let at = self.groups.segments_failed(slot, self.out.clock.now_ms);
                self.queue_request_at(
                    at,
                    Pending::Segments { slot, of, page },
                    Request::GetSegments(pb::GetSegments { channel, group }),
                );
            }
            // The group is followed all the same, without the keys the answer
            // would have brought.
            Pending::Segments { slot, of, page } => {
                let waiting = of.is_some() || page.is_some();
                if of.is_none() {
                    self.group_refused(slot, code, e.message);
                }
                if waiting {
                    self.after_segments(slot, page)?;
                } else {
                    self.idle(slot);
                }
            }
            Pending::Lease { slot, head } => match code {
                // Another device holds the change, or made it: the sync
                // fetches a commit made, and the claim is tried for again.
                ErrorCode::AlreadyDone => {
                    let until = self.out.clock.now_ms + LEASE_AGAIN_MS;
                    self.groups.claim_held_elsewhere(slot, until);
                    self.idle(slot);
                }
                // Newer entries came while the claim was under way. The server
                // takes the change this device had its turn for all the same:
                // it is made without the claim, or whoever joins would wait
                // for as long as others keep joining.
                ErrorCode::StaleHead => {
                    self.groups.claim_granted(slot, head);
                    self.idle(slot);
                    self.fetch_entries();
                }
                _ => {
                    self.idle(slot);
                    self.group_refused(slot, code, e.message);
                }
            },
            // A server from before such claims, or nothing to claim any
            // more: the group is looked at again, and the server orders
            // one start of it whoever claims.
            Pending::RestartLease { slot } => {
                self.restart_claimed(slot, &pb::CommitLease::default())
            }
            // Removed since it signed in, by an entry that was set aside until
            // this was answered: no server gives it that one any more.
            Pending::Groups
                if code == ErrorCode::NotAMember
                    && self.member()
                    && self.replay.community.is_some()
                    && !self.join_lost() =>
            {
                self.no_longer_member();
            }
            // Entries wait meanwhile: asked again after a pause that
            // doubles with each refusal (a process behind another's head
            // refuses a sequence past its own).
            Pending::Groups => {
                if self.group_names_refused() {
                    self.fail(
                                    None,
                                    format!("This server hasn't said how this community's encryption is grouped, so nothing new shows yet ({}). Trying again.", e.message),
                                );
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
