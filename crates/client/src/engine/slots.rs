//! Which group each channel is in, who reads it, and keeping it in step.

use crate::*;

impl Engine {
    /// Syncs the text channels' `group` an event names, or the group of
    /// `channel` where it names none (per-channel mode).
    pub(super) fn sync_group(&mut self, group: Id, channel: Id) {
        if let Some(slot) = self.named_slot(group, channel) {
            self.sync_slot(slot);
        }
    }

    /// The slot of the group an event names, as [`Engine::sync_group`].
    pub(super) fn named_slot(&self, group: Id, channel: Id) -> Option<Id> {
        if self.shared() && group != 0 {
            Some(group)
        } else {
            self.slot_of(channel)
        }
    }

    /// The readers of `channel` at log sequence `sequence`.
    pub(crate) fn readers_at(&self, channel: Id, sequence: u64) -> Option<Readers> {
        let entry = self.replay.log.get(usize::try_from(sequence).ok()?)?;
        let mut readers = self.replay.tracker.readers_at(channel, sequence)?;
        readers.head = Head {
            sequence,
            hash: entry_hash(entry),
        };
        Some(readers)
    }

    pub(crate) fn current_readers(&self, channel: Id) -> Option<Readers> {
        self.readers_at(channel, self.replay.community.as_ref()?.head_sequence)
    }

    /// The readers of `channel` at the log's head, if this device is one.
    /// A device that may no longer read commits nothing: MLS can't commit
    /// one's own removal, so it leaves that to other members.
    pub(crate) fn readers_with_me(&self, channel: Id) -> Option<Readers> {
        self.current_readers(channel)
            .filter(|r| r.devices.contains_key(&self.device.device_key()))
    }

    pub(crate) fn can_read(&self, channel: Id) -> bool {
        let newest = self.replay.community.as_ref().map(|c| c.head_sequence);
        newest.is_some_and(|newest| {
            let me = self.device.device_key();
            self.replay.tracker.read_since(channel, &me, newest)
        })
    }

    /// The group slot that carries `channel`: in per-channel mode the
    /// channel's own, named by it; with shared groups the one the log
    /// assigns, if any (none while the groups' names are being asked for).
    pub(crate) fn slot_of(&self, channel: Id) -> Option<Id> {
        if !self.shared() {
            return Some(channel);
        }
        if self.group_names.pending().is_some() {
            return None;
        }
        self.assignment.group_of(channel)
    }

    /// The channels the group in `slot` carries now, by the log, in id
    /// order.
    pub(crate) fn slot_channels(&self, slot: Id) -> Vec<Id> {
        if !self.shared() {
            return vec![slot];
        }
        if self.group_names.pending().is_some() {
            return Vec::new();
        }
        self.assignment
            .group(slot)
            .map(|g| g.channels.iter().copied().collect())
            .unwrap_or_default()
    }

    /// The channel whose readers stand for the slot's: every channel a
    /// group carries has the same readers.
    pub(crate) fn lead(&self, slot: Id) -> Id {
        self.slot_channels(slot).first().copied().unwrap_or(slot)
    }

    /// The readers of the group in `slot` at log sequence `sequence`, as
    /// those of a channel it carried then.
    pub(crate) fn slot_readers_at(&self, slot: Id, sequence: u64) -> Option<Readers> {
        if !self.shared() {
            return self.readers_at(slot, sequence);
        }
        let names = self.assignment.names_at(sequence);
        let channel = *names.get(&slot)?.first()?;
        self.readers_at(channel, sequence)
    }

    /// The sequence the slot's group must be committed at, at least,
    /// before its channels open: the newest entry that changed the readers
    /// of a channel it carries, moved one into it or started it.
    pub(crate) fn slot_newest(&self, slot: Id) -> u64 {
        let readers = self
            .slot_channels(slot)
            .into_iter()
            .filter_map(|c| self.replay.tracker.newest(c))
            .max()
            .unwrap_or(0);
        let group = if self.shared() {
            self.assignment.group(slot).map_or(0, |g| g.newest)
        } else {
            0
        };
        readers.max(group)
    }

    /// Whether this device may send in a channel the slot carries, and so
    /// move its group; a replica's it never moves, nor one whose followers
    /// go by another log.
    pub(crate) fn may_commit(&self, slot: Id) -> bool {
        let channels = self.slot_channels(slot);
        !self.is_reading() && !self.log_differs() && channels.into_iter().any(|c| self.may_send(c))
    }

    /// The `group` a request about the slot names: 0 (the channel's own)
    /// in per-channel mode.
    pub(super) fn request_group(&self, slot: Id) -> u64 {
        if self.shared() { slot } else { 0 }
    }

    /// Brings the group carrying `channel` in step with the server and the
    /// log, then sends what is queued.
    pub(crate) fn sync_channel(&mut self, channel: Id) {
        if let Some(slot) = self.slot_of(channel) {
            self.sync_slot(slot);
        }
    }

    /// Brings the group in `slot` in step with the server and the log,
    /// then sends what is queued. One step runs at a time per slot.
    pub(crate) fn sync_slot(&mut self, slot: Id) {
        if !self.member() || !self.signed_in() || self.giving_back() || self.log_differs() {
            return;
        }
        // Voice channels carry no messages; their call keys come later.
        let text = |channel: &Id| {
            self.replay
                .community
                .as_ref()
                .and_then(|c| c.channels.get(channel))
                .is_some_and(|ch| ch.kind == moose_core::community::ChannelKind::Text)
        };
        let channels = self.slot_channels(slot);
        if !channels.iter().any(text) {
            return;
        }
        if !channels.iter().any(|&c| self.can_read(c)) {
            // Its group is kept: a later entry may give the view back
            // before any member's commit removes this device.
            self.outside_ended(slot);
            self.tell_unlisted(&channels);
            return;
        }
        let s = self.groups.slots.entry(slot).or_default();
        if s.busy {
            s.again = true;
            return;
        }
        if s.retry_at.is_some_and(|at| self.out.clock.now_ms < at) {
            s.turn_at = s.retry_at;
            return;
        }
        s.retry_at = None;
        s.busy = true;
        s.again = false;
        self.get_next_commits(slot);
    }

    /// Fetches the commits this device goes on by. In no group it looks for a
    /// welcome, from where it came to be out.
    pub(super) fn get_next_commits(&mut self, slot: Id) {
        let s = self.groups.slots.entry(slot).or_default();
        s.seek = None;
        if let Some(group) = &s.group {
            let from = group.epoch();
            self.get_commits(slot, from, 0, false);
        } else if s.out_at.is_some() {
            self.look_through(slot, false);
        } else {
            // Once it was looked through before, from the group that stands.
            let (start, epoch) = s.seen;
            let from = if epoch.saturating_sub(start) <= WELCOME_SEARCH {
                start
            } else {
                0
            };
            self.get_commits(slot, from, WELCOME_SEARCH as u32, false);
        }
    }

    pub(crate) fn get_commits(&mut self, slot: Id, from_epoch: u64, limit: u32, searching: bool) {
        let (channel, group) = (self.lead(slot), self.request_group(slot));
        self.request(
            Pending::Commits { slot, searching },
            Request::GetCommits(pb::GetCommits {
                group,
                channel,
                from_epoch,
                limit,
            }),
        );
    }

    /// The server refused the slot's send or commit as behind its group or
    /// the log: brings both in step and tries again, ever later while that
    /// brings nothing new.
    pub(crate) fn refused_as_behind(&mut self, slot: Id) {
        let now = self.out.clock.now_ms;
        let s = self.groups.slots.entry(slot).or_default();
        let wait = REFUSED_WAITS_MS[s.refusals.min(REFUSED_WAITS_MS.len() - 1)];
        s.refusals += 1;
        s.retry_at = (wait > 0).then_some(now + wait);
        self.sync_slot(slot);
    }

    /// Something new came that the slot's group may follow: a send or
    /// commit refused as behind is tried again now.
    pub(crate) fn moved_on(&mut self, slot: Id) {
        let now = self.out.clock.now_ms;
        if let Some(s) = self.groups.slots.get_mut(&slot) {
            (s.refusals, s.moving) = (0, 0);
            if s.retry_at.take().is_some() {
                s.turn_at = Some(now);
            }
        }
    }

    /// The step ended: runs another sync if one was asked for meanwhile.
    pub(crate) fn idle(&mut self, slot: Id) {
        let s = self.groups.slots.entry(slot).or_default();
        s.busy = false;
        if s.again {
            self.sync_slot(slot);
        }
    }

    /// What waits for the slot is offered again in a moment: the server is
    /// still being given the conversation. Where that goes on, the person is
    /// told what it waits for.
    pub(crate) fn offer_later(&mut self, slot: Id) {
        let s = self.groups.slots.entry(slot).or_default();
        s.turn_at = Some(self.out.clock.now_ms + MOVING_RETRY_MS);
        s.moving = s.moving.saturating_add(1);
        if s.moving == LEFT_TRIES {
            self.fail(Some(self.lead(slot)), STILL_MOVING);
        }
        self.idle(slot);
    }

    /// Marks each channel of the slot not ready: its group is gone.
    pub(crate) fn unready(&mut self, slot: Id) {
        for channel in self.slot_channels(slot) {
            self.messages.channels.entry(channel).or_default().ready = false;
        }
    }

    /// Keeps the keys `group` holds for each channel it carries, for the
    /// group that carries the channel next, which went on without this
    /// device ([`Channel::left_out`]).
    pub(crate) fn keep_keys(channels: &mut BTreeMap<Id, ChannelKeys>, group: &Group) {
        for channel in group.channels() {
            let ch = channels.entry(channel).or_default();
            ch.kept_keys.extend(group.channel_keys(channel));
            ch.left_out = true;
        }
    }

    /// Whether this device may send in `channel`.
    pub(crate) fn may_send(&self, channel: Id) -> bool {
        let me = self.identity();
        self.can_read(channel)
            && self.replay.community.as_ref().is_some_and(|c| {
                c.channel_permissions(&me, channel, self.out.clock.now)
                    .contains(Permissions::SEND_MESSAGES)
            })
    }

    pub(crate) fn log_head(&self) -> u64 {
        self.replay
            .community
            .as_ref()
            .map_or(0, |c| c.head_sequence)
    }

    /// The channels the slot's group carries, by what this device knows.
    pub(crate) fn slot_carries(&self, slot: Id) -> Vec<Id> {
        let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
        group.map(Group::channels).unwrap_or_default()
    }
}
