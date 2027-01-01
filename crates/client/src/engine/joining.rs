//! Following the log with the groups: welcomes, placing, and who is
//! claimed, handed on or returned.

use crate::groups::commit::{Adds, Follow, Turning};
use crate::messages::{Readied, pins};
use crate::*;

impl Engine {
    pub(crate) fn try_welcomes(&mut self, slot: Id, mut candidates: Vec<Candidate>) {
        let out_at = self.groups.slots.get(&slot).and_then(|s| s.out_at);
        candidates.retain(|c| out_at.is_none_or(|at| c.epoch >= at.epoch));
        if let Some(s) = self.groups.slots.get(&slot) {
            let head = self.replay.community.as_ref().map(Head::of);
            candidates.retain(|c| {
                let welcome = (c.group.clone(), c.epoch);
                let early = s.early.get(&welcome).map(|e| e.tried);
                !s.no_welcome.contains(&welcome) && (early.is_none() || early != head)
            });
        }
        let Some(candidate) = candidates.pop() else {
            return self.outside(slot);
        };
        let epoch = candidate.epoch;
        let (channel, group) = (self.lead(slot), self.request_group(slot));
        self.request(
            Pending::Welcome {
                slot,
                candidate,
                rest: candidates,
            },
            Request::GetWelcome(pb::GetWelcome {
                group,
                open: false,
                channel,
                epoch,
            }),
        );
    }

    pub(crate) fn welcome(
        &mut self,
        slot: Id,
        candidate: Candidate,
        rest: Vec<Candidate>,
        welcome: &[u8],
        tree: &[u8],
    ) -> Result<(), ClientError> {
        let joined = {
            let this = &*self;
            let readers = |head: Head| {
                this.slot_readers_at(slot, head.sequence)
                    .filter(|r| r.head == head)
                    .ok_or(EncryptionError::UnknownHead)
            };
            if this.shared() {
                this.device
                    .join_shared_at(welcome, tree, candidate.head, readers)
            } else {
                this.device.join_at(welcome, tree, candidate.head, readers)
            }
        };
        // Opening a welcome uses up the key package it was made with.
        self.keep(Keep::Now);
        if self.is_no_way_in(slot, &candidate, &joined) {
            // One that opens with no package of this device's may be made with
            // one it lost.
            let lost = matches!(joined, Err(EncryptionError::NotWelcomed));
            let sure = !lost || self.could_be_added();
            let (by, before) = (candidate.sent_by, candidate.logged);
            self.note_broken(slot, by, before, candidate.epoch, sure);
        }
        match joined {
            // The group must be the one the ordered commit names, standing
            // where the server ordered it, or its epochs would name others'
            // and its commits would never be ordered.
            Ok(group)
                if group.epoch() != candidate.epoch + 1 || group.group_id() != candidate.group =>
            {
                group.delete(&self.device)?;
                self.try_welcomes(slot, rest);
            }
            Ok(mut group) => {
                self.groups.takes_kept_keys(&mut group);
                let told = group.take_names_keys();
                let s = self.groups.slots.entry(slot).or_default();
                s.group = Some(group);
                s.alone_with = AloneWith::of(&candidate);
                s.early.clear();
                s.unordered = false;
                s.busy = false;
                s.traced.clear();
                self.outside_ended(slot);
                for channel in self.groups.slot_carries(slot) {
                    self.stands_in_another(slot, channel);
                }
                if let Some(told) = told {
                    self.learn_carried_names_keys(&CarriedNamesKeys::told(&told));
                }
                // Catch up with the commits after the one that added it.
                self.sync_slot(slot);
            }
            Err(e) => {
                let head = self.replay.community.as_ref().map(Head::of);
                if let Some(tried) = head.filter(|_| e == EncryptionError::UnknownHead) {
                    let early = &mut self.groups.slots.entry(slot).or_default().early;
                    early.retain(|_, e| e.tried == tried || e.logged > tried.sequence);
                    let logged = candidate.logged;
                    let welcome = (candidate.group, candidate.epoch);
                    early.insert(welcome, Early { tried, logged });
                }
                self.try_welcomes(slot, rest);
            }
        }
        Ok(())
    }

    /// Whether this device couldn't join by this welcome for what somebody did,
    /// and not only because it is for others.
    fn is_no_way_in(
        &self,
        slot: Id,
        candidate: &Candidate,
        joined: &Result<Group, EncryptionError>,
    ) -> bool {
        // A group as it was handed on says nothing of who spoiled it.
        let started =
            candidate.starts() && self.log_head() >= candidate.logged && !self.log_differs();
        match joined {
            Ok(group) => {
                started
                    && (group.epoch() != candidate.epoch + 1 || group.group_id() != candidate.group)
            }
            Err(EncryptionError::KeysWithheld) => true,
            // It leaves this device out, or no package of its opens it.
            Err(EncryptionError::NotWelcomed) => {
                started
                    && self
                        .left_out_by(slot)
                        .iter()
                        .any(|s| s.epoch == candidate.epoch)
            }
            Err(_) => started,
        }
    }

    /// With the group at the server's epoch: commits it to the log's
    /// readers if they changed, claiming key packages for devices to add;
    /// otherwise sends what is queued ([`Groups::follow`](crate::groups::Groups::follow)).
    pub(crate) fn follow_log(&mut self, slot: Id) -> Result<(), ClientError> {
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let (groups, around, _) = self.groups_parts();
        let (missing, turn) = match groups.follow(&around, slot, &readers) {
            Follow::Nothing => return Ok(()),
            Follow::InStep => return self.in_step(slot),
            Follow::Idle => {
                self.idle(slot);
                return Ok(());
            }
            Follow::Change { missing, turn } => (missing, turn),
        };
        if let Some(Turning { claim, own }) = turn {
            match self.my_turn(slot, claim, own) {
                Turn::Now => {}
                // Meanwhile a group behind on no entry reads and sends
                // as it is: only a device to add awaits the commit.
                Turn::Later if !claim => return self.in_step(slot),
                Turn::Later => {
                    self.idle(slot);
                    return Ok(());
                }
                Turn::Claiming => return Ok(()),
            }
        }
        let (groups, around, out) = self.groups_parts();
        match groups.claim_missing(&around, out, slot, missing) {
            Adds::Commit => self.commit(slot, &readers),
            Adds::Wait => Ok(()),
        }
    }

    /// Whether the slot's group carries every channel the log places there,
    /// or the server was asked all there is to ask; else asks it.
    fn carries_all(&mut self, slot: Id) -> bool {
        let Some((of, request)) = self.ask_segments(slot) else {
            return true;
        };
        let page = None;
        self.request(Pending::Segments { slot, of, page }, request);
        false
    }

    /// Takes in the segments the server named
    /// ([`Groups::place`](crate::groups::Groups::place)).
    pub(super) fn place(&mut self, slot: Id, segments: &[pb::Segment]) {
        let (groups, around, _) = self.groups_parts();
        let taken = groups.place(&around, slot, segments);
        for channel in &taken {
            self.stands_in_another(slot, *channel);
        }
        if !taken.is_empty() {
            // The group was saved without the channel, whose keys no reload
            // finds again once another group has replaced this one: they are
            // saved before anything here is read or sent.
            self.keep(Keep::State);
        }
    }

    /// Takes the answer about segments ([`Engine::place`]) and goes on with
    /// what waited for it.
    pub(crate) fn segments(
        &mut self,
        slot: Id,
        segments: &[pb::Segment],
        page: Option<Box<CommitsPage>>,
    ) -> Result<(), ClientError> {
        self.place(slot, segments);
        for channel in self.hand_on_left(slot) {
            self.keys_came(channel);
        }
        self.after_segments(slot, page)
    }

    /// Goes on with what waited for an answer about segments.
    pub(crate) fn after_segments(
        &mut self,
        slot: Id,
        page: Option<Box<CommitsPage>>,
    ) -> Result<(), ClientError> {
        let held = self
            .groups
            .slots
            .get(&slot)
            .is_some_and(|s| s.group.is_some());
        match page {
            // A group that ended meanwhile reads nothing more.
            _ if !held => {
                self.idle(slot);
                Ok(())
            }
            Some(page) => self.commits(slot, false, *page),
            None => self.follow_log(slot),
        }
    }

    /// Hands on the keys of channels on their way out of the slot's group
    /// ([`Groups::hand_on_left`](crate::groups::Groups::hand_on_left)). The
    /// channels in use whose carrying group got some, for
    /// [`Engine::keys_came`].
    pub(super) fn hand_on_left(&mut self, slot: Id) -> Vec<Id> {
        let (groups, around, out) = self.groups_parts();
        let mut came = groups.hand_on_left(&around, out, slot);
        came.retain(|&channel| self.messages.ready(channel));
        came
    }

    /// The group follows the log (as far as devices with packages go):
    /// each channel it carries is ready, its history loads, messages that
    /// waited open, and queued texts go out.
    pub(crate) fn in_step(&mut self, slot: Id) -> Result<(), ClientError> {
        if !self.carries_all(slot) {
            return Ok(());
        }
        self.inside(slot);
        let open: Vec<Id> = {
            let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
            self.slot_channels(slot)
                .into_iter()
                .filter(|&c| group.is_some_and(|g| g.channel_epoch(c).is_some()))
                .collect()
        };
        for channel in open {
            self.groups.know(channel);
            if let Readied::Now = self.messages.make_ready(channel, &mut self.out) {
                self.ask_newest(channel);
                pins::ask_pins(&mut self.out, channel, 0, 1);
                self.forget_old_packages();
                self.ask_deletions(channel);
            }
            let early = self.messages.take_early(channel);
            for m in early {
                self.arrived(m, false);
            }
            self.messages.ask_late(channel, &mut self.out);
        }
        self.tell_in(slot);
        self.send_next(slot)
    }

    /// `package` is empty where there is none.
    pub(crate) fn claimed(
        &mut self,
        slot: Id,
        device: PublicKey,
        package: Vec<u8>,
    ) -> Result<(), ClientError> {
        if let Adds::Wait = self.groups.claimed(slot, device, package) {
            return Ok(());
        }
        match self.readers_with_me(self.lead(slot)) {
            Some(readers) => self.commit(slot, &readers),
            None => {
                self.idle(slot);
                Ok(())
            }
        }
    }
}
