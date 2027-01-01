//! Following the log with the groups: welcomes, placing, and who is
//! claimed, handed on or returned.

use crate::messages::{Readied, pins};
use crate::*;

impl Engine {
    /// The devices that could not be claimed, for the Host of groups, which is
    /// handed the whole engine until Phase 3 of the modularization converts
    /// that module. Nothing else reads them this way, and it goes with it.
    pub(crate) fn hosts_unclaimable(&mut self) -> &mut BTreeMap<PublicKey, Unclaimable> {
        &mut self.unclaimable
    }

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
                self.takes_kept_keys(&mut group);
                let told = group.take_names_keys();
                let s = self.groups.slots.entry(slot).or_default();
                s.group = Some(group);
                s.alone_with = AloneWith::of(&candidate);
                s.early.clear();
                s.unordered = false;
                s.busy = false;
                s.traced.clear();
                self.outside_ended(slot);
                for channel in self.slot_carries(slot) {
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
    /// otherwise sends what is queued.
    pub(crate) fn follow_log(&mut self, slot: Id) -> Result<(), ClientError> {
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let newest = self.slot_newest(slot);
        // A group that ended while an answer was out follows nothing.
        let Some((s, group)) = self
            .groups
            .slots
            .get(&slot)
            .and_then(|s| s.group.as_ref().map(|g| (s, g)))
        else {
            return Ok(());
        };
        let members: BTreeSet<PublicKey> = group.members().into_iter().map(|(_, d)| d).collect();
        let mut returned = self.returned(group, &readers);
        returned.extend(self.asked_anew(slot, group));
        let missing: Vec<PublicKey> = readers
            .devices
            .keys()
            .filter(|d| !members.contains(d) || returned.contains(d))
            .filter(|d| match s.unordered {
                true => self.may_be_started_with(d),
                false => self.may_be_claimed(d),
            })
            .copied()
            .collect();
        let extra = members.iter().any(|d| !readers.devices.contains_key(d));
        let behind = group.head().is_none_or(|h| h.sequence < newest);
        let me = self.identity();
        let own = (missing.iter()).any(|d| readers.devices.get(d) == Some(&me));
        if s.unordered || extra || behind || !missing.is_empty() {
            let unordered = s.unordered;
            // Too many changes of this member's: one that follows a newer entry
            // has an allowance of its own.
            let held = s
                .not_before
                .filter(|(at, n)| self.out.clock.now_ms < *at && newest <= *n);
            if let Some((at, _)) = held.filter(|_| !unordered) {
                self.groups
                    .slots
                    .get_mut(&slot)
                    .expect("synced slot")
                    .turn_at = Some(at);
                if !behind && !extra {
                    return self.in_step(slot);
                }
                self.idle(slot);
                return Ok(());
            }
            // A group started here commits its first epoch at once: its
            // turn was taken before it was made.
            if !unordered {
                match self.my_turn(slot, behind || extra, own) {
                    Turn::Now => {}
                    // Meanwhile a group behind on no entry reads and sends
                    // as it is: only a device to add awaits the commit.
                    Turn::Later if !behind && !extra => return self.in_step(slot),
                    Turn::Later => {
                        self.idle(slot);
                        return Ok(());
                    }
                    Turn::Claiming => return Ok(()),
                }
            }
            let s = self.groups.slots.get_mut(&slot).expect("synced slot");
            if missing.is_empty() {
                return self.commit(slot, &readers);
            }
            s.claims.clear();
            for device in missing {
                s.claims.insert(device, None);
            }
            let devices: Vec<PublicKey> = s.claims.keys().copied().collect();
            if devices.len() == 1 || self.is_bounded(slot) {
                self.claim_each(slot, devices);
                return Ok(());
            }
            for devices in devices.chunks(CLAIMS_IN_ONE) {
                let devices = devices.to_vec();
                let device_keys = devices.iter().map(PublicKey::to_vec).collect();
                self.request(
                    Pending::Claims { slot, devices },
                    Request::ClaimKeyPackages(pb::ClaimKeyPackages { device_keys }),
                );
            }
            return Ok(());
        }
        // Nothing awaits a commit: the next change's turn counts afresh.
        let s = self.groups.slots.get_mut(&slot).expect("synced slot");
        s.waiting = None;
        s.turn_at = None;
        s.lease = None;
        s.lease_held_until = None;
        self.in_step(slot)
    }

    /// With shared groups: the channels the slot's group ran for where it
    /// stands, by the log, whose segment there isn't known: a group is joined
    /// without any, and a channel is placed in one, or moved out of it again,
    /// while this device is away. Each comes with the entry that took it out
    /// since, if one did. Only channels this device has read ever since that
    /// point: what it stopped reading in between, it gets no keys of.
    pub(super) fn lacks(&self, slot: Id) -> Vec<(Id, Option<u64>)> {
        let Some(s) = self.groups.slots.get(&slot).filter(|_| self.shared()) else {
            return Vec::new();
        };
        let ordered = s.group.as_ref().filter(|_| !s.unordered);
        let Some(group) = ordered.filter(|_| self.layout.pending().is_none()) else {
            return Vec::new();
        };
        let head = group.head().map_or(0, |h| h.sequence);
        let me = self.device.device_key();
        let mut stays = self.layout.stays_in(slot, head);
        stays.retain(|&(channel, until)| {
            let known = match until {
                None => group.channel_epoch(channel).is_some(),
                Some(until) => group
                    .leaving()
                    .any(|l| (l.channel, l.until) == (channel, until)),
            };
            !known && self.replay.tracker.read_since(channel, &me, head)
        });
        stays
    }

    /// What to ask the server for the channels the slot's group lacks
    /// ([`Engine::lacks`]), if it wasn't asked yet: where each channel the
    /// group carries starts, once per group epoch; then, for one that
    /// doesn't say of (the group was replaced since, or the channel moved
    /// out), that channel's whole run.
    pub(super) fn ask_segments(&mut self, slot: Id) -> Option<(Option<Id>, Request)> {
        let lacks = self.lacks(slot);
        let channel = self.lead(slot);
        let s = self.groups.slots.get_mut(&slot)?;
        let epoch = s.group.as_ref()?.epoch();
        let (of, request) =
            if lacks.iter().any(|(_, until)| until.is_none()) && s.segments_asked != Some(epoch) {
                s.segments_asked = Some(epoch);
                (
                    None,
                    pb::GetSegments {
                        channel,
                        group: slot,
                    },
                )
            } else {
                let next = lacks.into_iter().find(|l| s.traced.insert(*l))?;
                let (channel, _) = next;
                (Some(channel), pb::GetSegments { channel, group: 0 })
            };
        Some((of, Request::GetSegments(request)))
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

    /// The segments of the channels `slot`'s group carries now, or of one
    /// channel from its first: each channel the log places there that the
    /// group doesn't carry yet is carried from where its segment starts,
    /// with the keys it held, and one that moved out since gives its keys up
    /// to there. A segment is taken only for a channel the log places in
    /// the group: the server can delay a channel, never move it.
    pub(super) fn place(&mut self, slot: Id, segments: &[pb::Segment]) {
        let channels = self.slot_channels(slot);
        let lacks = self.lacks(slot);
        let Some(group) = self
            .groups
            .slots
            .get_mut(&slot)
            .and_then(|s| s.group.as_mut())
        else {
            return;
        };
        let carried = group.channels();
        let epoch = group.epoch();
        let current = segments.iter().filter(|s| {
            s.group == slot
                && s.ended_at_head == 0
                && channels.contains(&s.channel)
                && !carried.contains(&s.channel)
        });
        // The one that ran at the group's epoch, where that is over.
        let past = lacks.iter().filter_map(|&(channel, until)| {
            let at = |s: &pb::Segment| {
                let run = epoch.checked_sub(s.group_start)?;
                s.channel_start.checked_add(run)
            };
            let of = || segments.iter().filter(|s| s.channel == channel);
            let ran = of().find(|s| {
                let next = of().map(|n| n.channel_start);
                let next = next.filter(|n| *n > s.channel_start).min();
                // A channel's run in a group it left stands open until the
                // next one carries it.
                s.group == slot
                    && (s.ended_at_head != 0 || until.is_some())
                    && at(s).is_some_and(|e| next.is_none_or(|n| e < n))
            })?;
            Some((ran, until))
        });
        let mut taken = vec![];
        for (segment, until) in current.map(|s| (s, None)).chain(past) {
            if let Some(until) = until {
                group.follow_leaving(LeavingChannel {
                    channel: segment.channel,
                    channel_start: segment.channel_start,
                    group_start: segment.group_start,
                    until,
                });
                continue;
            }
            let ch = self.groups.channels.entry(segment.channel).or_default();
            group.carry(
                segment.channel,
                segment.channel_start,
                segment.group_start,
                std::mem::take(&mut ch.kept_keys),
            );
            ch.inherited = false;
            ch.left_out = false;
            taken.push(segment.channel);
        }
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

    /// Hands on the keys the slot's group reached for channels on their way
    /// out of it ([`Group::leave`]): to the group that carries the channel
    /// now, else kept for it, as those held when it left were. The channels
    /// in use that got some, for [`Engine::keys_came`].
    pub(super) fn hand_on_left(&mut self, slot: Id) -> Vec<Id> {
        let mut came = Vec::new();
        let group = self
            .groups
            .slots
            .get_mut(&slot)
            .and_then(|s| s.group.as_mut());
        let left = group.map(Group::take_left).unwrap_or_default();
        for (channel, mut keys) in left {
            let now = self
                .slot_of(channel)
                .and_then(|to| self.groups.slots.get_mut(&to));
            let carrying = now.into_iter().flat_map(|s| {
                let groups = [s.group.as_mut(), s.previous.as_mut()];
                groups.into_iter().flatten()
            });
            let mut handed = false;
            for group in carrying {
                let Some(start) = group.segment_start(channel) else {
                    continue;
                };
                // From there on the channel's epochs are that group's.
                keys.retain(|k| k.epoch < start);
                group.adopt_channel_keys(channel, keys.clone());
                handed = true;
            }
            let ready = self.messages.ready(channel);
            let ch = self.groups.channels.entry(channel).or_default();
            if handed {
                if ready {
                    came.push(channel);
                }
            } else {
                let held = |k: &HeldKey| (k.epoch, k.key);
                keys.retain(|k| !ch.kept_keys.iter().any(|h| held(h) == held(k)));
                ch.kept_keys.extend(keys);
            }
            self.keep(Keep::Now);
        }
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
            self.groups.channels.entry(channel).or_default();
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

    /// Whether `device` may be asked for: not where it had no key packages,
    /// or none of use, a while ago.
    pub(crate) fn may_be_claimed(&self, device: &PublicKey) -> bool {
        let wait = |times: usize| {
            let last = UNCLAIMABLE_WAITS_MS.len() - 1;
            UNCLAIMABLE_WAITS_MS[times.saturating_sub(1).min(last)]
        };
        let found = self.unclaimable.get(device);
        found.is_none_or(|u| self.out.clock.now_ms.saturating_sub(u.at) >= wait(u.times))
    }

    fn claim_each(&mut self, slot: Id, devices: Vec<PublicKey>) {
        for device in devices {
            self.request(
                Pending::Claim { slot, device },
                Request::ClaimKeyPackage(pb::ClaimKeyPackage {
                    device_key: device.to_vec(),
                }),
            );
        }
    }

    /// The same for whoever starts a group: it would be without the device,
    /// so what was wrong with its packages before doesn't count.
    fn may_be_started_with(&self, device: &PublicKey) -> bool {
        let found = self.unclaimable.get(device);
        found.is_none_or(|u| !u.none || self.out.clock.now_ms.saturating_sub(u.at) >= HAD_NONE_MS)
    }

    pub(crate) fn found_unclaimable(&mut self, device: PublicKey, none: bool) {
        let found = self.unclaimable.entry(device).or_default();
        (found.at, found.none) = (self.out.clock.now_ms, none);
        found.times += 1;
    }

    /// `package` is empty where there is none.
    pub(crate) fn claimed(
        &mut self,
        slot: Id,
        device: PublicKey,
        package: Vec<u8>,
    ) -> Result<(), ClientError> {
        // The group ended while the claim was out (its channels went on
        // in another group): nothing is left to add the device to.
        let Some(s) = self
            .groups
            .slots
            .get_mut(&slot)
            .filter(|s| s.group.is_some())
        else {
            return Ok(());
        };
        // Nor where the change it was for went without it.
        let Some(claim) = s.claims.get_mut(&device) else {
            return Ok(());
        };
        // A device with no package left is added later.
        *claim = Some(package);
        if s.claims.values().any(Option::is_none) {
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

    /// The devices `group` holds whose member left the community and
    /// joined again since the group's head, before any commit took them
    /// out. Such a device may have joined with new app state, which can't
    /// read by the place the group holds for it, and once a commit names a
    /// head past the join nothing tells it from a device that reads: the
    /// commit that moves the head takes it out and adds it anew.
    pub(super) fn returned(&self, group: &Group, readers: &Readers) -> BTreeSet<PublicKey> {
        let (Some(head), Some(c)) = (group.head(), &self.replay.community) else {
            return BTreeSet::new();
        };
        let me = self.device.device_key();
        group
            .members()
            .into_iter()
            .filter(|(identity, device)| {
                *device != me
                    && readers.devices.get(device) == Some(identity)
                    && c.members
                        .get(identity)
                        .is_some_and(|m| m.joined_sequence > head.sequence)
            })
            .map(|(_, device)| device)
            .collect()
    }
}
