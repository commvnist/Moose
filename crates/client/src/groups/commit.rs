//! Making the change a slot's group needs: who is to be added or taken out,
//! and claiming key packages for the devices to add.

use std::collections::BTreeSet;

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_core::names::NamesKey;
use moose_e2ee::encryption::{Device, Group, Readers, Renew};
use moose_proto::v1::{self as pb, client_frame::Request};

use super::{Around, Groups};
use crate::out::Out;
use crate::{
    CLAIMS_IN_ONE, CLOCK_UNHEARD_WAIT_MS, ClientError, Event, Keep, Pending, WRONG_CLOCK_WAIT_MS,
};

/// What follows from the log for a slot's group ([`Groups::follow`]).
#[must_use]
pub(crate) enum Follow {
    /// The group ended while an answer was out: nothing.
    Nothing,
    /// The group is in step, as far as it goes for now.
    InStep,
    /// A change waits: nothing for now, the slot is idle.
    Idle,
    /// The group is to be changed, adding `missing`.
    Change {
        missing: Vec<PublicKey>,
        /// Only in this device's turn; none for a group started here, whose
        /// turn was taken before it was made.
        turn: Option<Turning>,
    },
}

/// The turn asked for ([`Groups::my_turn`]).
pub(crate) struct Turning {
    /// The change moves the group to a newer head or takes a device out, so
    /// it can't wait.
    pub(crate) claim: bool,
    /// One of this member's devices is to be added.
    pub(crate) own: bool,
}

/// What a commit is made from, as the engine works it out.
pub(crate) struct CommitWith<'a> {
    pub(crate) readers: &'a Readers,
    /// The channel it is named by.
    pub(crate) channel: Id,
    /// The group it is named by, 0 for the channel's own.
    pub(crate) request_group: u64,
    /// Who of those held is added anew; none without a group.
    pub(crate) renew: Option<Renew>,
    /// The newest names key the change carries.
    pub(crate) names_key: Option<NamesKey>,
    /// How far this device's clock is off, as far as the server said, and the
    /// newest entry of the slot, where it is off.
    pub(crate) wrong_clock: Option<(Option<i64>, u64)>,
    pub(crate) server_now: u64,
    pub(crate) space: u64,
}

/// What came of making a commit ([`Groups::make_commit`]).
#[must_use]
pub(crate) enum Made {
    /// It is with the server, or there is no group to change.
    Done,
    /// Nothing changes: the group is in step.
    InStep,
    /// The group can't be changed: another takes its place, at this epoch.
    Replace(u64),
    /// A group started here couldn't be made: the slot is idle, and this is
    /// told.
    Failed(String),
    /// A group started by this device's clock would leave others out: the
    /// slot is idle, and what the clock lacks is told.
    Misdated { time_unheard: bool },
}

/// Whether the commit goes now or waits for key packages.
#[must_use]
pub(crate) enum Adds {
    Commit,
    Wait,
}

impl Around<'_> {
    /// The devices `group` holds whose member left the community and
    /// joined again since the group's head, before any commit took them
    /// out. Such a device may have joined with new app state, which can't
    /// read by the place the group holds for it, and once a commit names a
    /// head past the join nothing tells it from a device that reads: the
    /// commit that moves the head takes it out and adds it anew.
    pub(crate) fn returned(&self, group: &Group, readers: &Readers) -> BTreeSet<PublicKey> {
        let (Some(head), Some(c)) = (group.head(), &self.seen.replay.community) else {
            return BTreeSet::new();
        };
        let me = self.seen.device;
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

impl Groups {
    /// What the slot's group, at the server's epoch, needs to follow the
    /// log's `readers`.
    pub(crate) fn follow(&mut self, around: &Around<'_>, slot: Id, readers: &Readers) -> Follow {
        let newest = around.seen.slot_newest(slot);
        // A group that ended while an answer was out follows nothing.
        let Some((s, group)) = self
            .slots
            .get(&slot)
            .and_then(|s| s.group.as_ref().map(|g| (s, g)))
        else {
            return Follow::Nothing;
        };
        let members: BTreeSet<PublicKey> = group.members().into_iter().map(|(_, d)| d).collect();
        let mut returned = around.returned(group, readers);
        returned.extend(self.asked_anew(around, slot, group));
        let now = around.clock.now_ms;
        let missing: Vec<PublicKey> = readers
            .devices
            .keys()
            .filter(|d| !members.contains(d) || returned.contains(d))
            .filter(|d| match s.unordered {
                true => self.may_be_started_with(d, now),
                false => self.may_be_claimed(d, now),
            })
            .copied()
            .collect();
        let extra = members.iter().any(|d| !readers.devices.contains_key(d));
        let behind = group.head().is_none_or(|h| h.sequence < newest);
        let me = around.seen.me;
        let own = (missing.iter()).any(|d| readers.devices.get(d) == Some(&me));
        if s.unordered || extra || behind || !missing.is_empty() {
            let unordered = s.unordered;
            // Too many changes of this member's: one that follows a newer entry
            // has an allowance of its own.
            let held = s.not_before.filter(|(at, n)| now < *at && newest <= *n);
            if let Some((at, _)) = held.filter(|_| !unordered) {
                self.slots.get_mut(&slot).expect("synced slot").turn_at = Some(at);
                if !behind && !extra {
                    return Follow::InStep;
                }
                return Follow::Idle;
            }
            // A group started here commits its first epoch at once: its
            // turn was taken before it was made.
            let claim = behind || extra;
            let turn = (!unordered).then_some(Turning { claim, own });
            return Follow::Change { missing, turn };
        }
        // Nothing awaits a commit: the next change's turn counts afresh.
        let s = self.slots.get_mut(&slot).expect("synced slot");
        s.waiting = None;
        s.turn_at = None;
        s.lease = None;
        s.lease_held_until = None;
        Follow::InStep
    }

    /// Claims a key package of each of `missing`, the devices the slot's
    /// change adds; with none it is committed at once.
    pub(crate) fn claim_missing(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        slot: Id,
        missing: Vec<PublicKey>,
    ) -> Adds {
        let s = self.slots.get_mut(&slot).expect("synced slot");
        if missing.is_empty() {
            return Adds::Commit;
        }
        s.claims.clear();
        for device in missing {
            s.claims.insert(device, None);
        }
        let devices: Vec<PublicKey> = s.claims.keys().copied().collect();
        if devices.len() == 1 || self.is_bounded(around, slot) {
            for device in devices {
                out.ask(
                    Pending::Claim { slot, device },
                    Request::ClaimKeyPackage(pb::ClaimKeyPackage {
                        device_key: device.to_vec(),
                    }),
                );
            }
            return Adds::Wait;
        }
        for devices in devices.chunks(CLAIMS_IN_ONE) {
            let devices = devices.to_vec();
            let device_keys = devices.iter().map(PublicKey::to_vec).collect();
            out.ask(
                Pending::Claims { slot, devices },
                Request::ClaimKeyPackages(pb::ClaimKeyPackages { device_keys }),
            );
        }
        Adds::Wait
    }

    /// Takes in the package claimed of `device`, empty where there is none:
    /// the commit goes once every claim is answered.
    pub(crate) fn claimed(&mut self, slot: Id, device: PublicKey, package: Vec<u8>) -> Adds {
        // The group ended while the claim was out (its channels went on
        // in another group): nothing is left to add the device to.
        let Some(s) = self.slots.get_mut(&slot).filter(|s| s.group.is_some()) else {
            return Adds::Wait;
        };
        // Nor where the change it was for went without it.
        let Some(claim) = s.claims.get_mut(&device) else {
            return Adds::Wait;
        };
        // A device with no package left is added later.
        *claim = Some(package);
        if s.claims.values().any(Option::is_none) {
            return Adds::Wait;
        }
        Adds::Commit
    }

    /// Commits the change the slot's group needs to follow `with.readers`,
    /// with the packages claimed for it.
    pub(crate) fn make_commit(
        &mut self,
        device: &mut Device,
        out: &mut Out,
        slot: Id,
        with: CommitWith<'_>,
    ) -> Result<Made, ClientError> {
        // A group that ended while an answer was out commits nothing.
        let Some(s) = self.slots.get_mut(&slot).filter(|s| s.group.is_some()) else {
            return Ok(Made::Done);
        };
        let claims = std::mem::take(&mut s.claims);
        let group = s.group.as_mut().expect("checked above");
        let epoch = group.epoch();
        // By a wrong clock others' packages aren't valid yet, or no more: a
        // group started so would leave them out, and is left to others. So
        // while the server is yet to say its time again.
        if let Some((ahead, newest)) = with.wrong_clock
            && s.unordered
            && group.start() > 0
            && (claims.values().flatten()).any(|p| match ahead {
                Some(_) => moose_e2ee::encryption::addable_by(p, with.server_now),
                None => moose_e2ee::encryption::is_misdated(p),
            })
        {
            let wait = match (ahead, s.time_unheard) {
                (None, 0 | 1) => CLOCK_UNHEARD_WAIT_MS,
                _ => WRONG_CLOCK_WAIT_MS,
            };
            let at = out.clock.now_ms + wait;
            (s.not_before, s.turn_at) = (Some((at, newest)), Some(at));
            self.drop_unordered(device, slot)?;
            return Ok(Made::Misdated {
                time_unheard: ahead.is_none(),
            });
        }
        let packages = |d: &PublicKey| claims.get(d).cloned().flatten().filter(|p| !p.is_empty());
        // A group started here is committed even alone, so the server
        // orders it.
        device.carry_newest_names_key(with.names_key);
        let made = device.reconcile_renewing(
            group,
            with.readers,
            &with.renew.unwrap_or_default(),
            &packages,
            s.unordered,
        );
        device.carry_newest_names_key(None);
        let made = match made {
            Ok(made) => made,
            // What a member's own commit put into the group keeps anyone from
            // changing it: another takes its place.
            Err(_) if !s.unordered => return Ok(Made::Replace(epoch)),
            Err(e) => {
                self.drop_unordered(device, slot)?;
                return Ok(Made::Failed(format!(
                    "This channel's encryption couldn't be changed ({e})."
                )));
            }
        };
        s.time_unheard = 0;
        match made {
            Some(commit) => {
                s.sent_commit = Some(commit.commit.clone());
                let head = with.readers.head.sequence;
                let withheld = |channel| self.openings.was_open(channel, head);
                let links = group.links_ahead(device, with.space, withheld);
                let unreadable_at = s.unreadable_at.filter(|_| s.unordered);
                let had = |d: &PublicKey| {
                    claims
                        .get(d)
                        .is_some_and(|c| c.as_ref().is_some_and(|p| !p.is_empty()))
                };
                self.had_packages(had);
                // Sealing it used a secret up, and it may wait its turn.
                out.keep(Keep::Now);
                out.ask(
                    Pending::Commit { slot },
                    Request::SubmitCommit(pb::SubmitCommit {
                        group: with.request_group,
                        channel: with.channel,
                        epoch,
                        commit: commit.commit,
                        welcome: commit.welcome.unwrap_or_default(),
                        tree: commit.tree.unwrap_or_default(),
                        head_sequence: head,
                        unreadable_at,
                        links,
                    }),
                );
                Ok(Made::Done)
            }
            // Nothing changes: the devices to add have no packages (a
            // listed device that never connected here), or none that can be
            // used; they are asked for again later, not with every message.
            None => {
                for device in claims.into_keys() {
                    // Counted already where the server had none.
                    let now = out.clock.now_ms;
                    if self.may_be_claimed(&device, now) {
                        self.found_unclaimable(device, false, now);
                    }
                }
                Ok(Made::InStep)
            }
        }
    }

    /// Counts a wait for the server to say its time, and tells the person.
    pub(crate) fn time_unheard(&mut self, out: &mut Out, slot: Id, channel: Id) {
        let waits = &mut self.slots.get_mut(&slot).expect("present").time_unheard;
        *waits += 1;
        match *waits {
            1 => out.tell(Event::TimeUnheard),
            2 => {
                let message = "Your device's clock was changed, and this server hasn't said what time it is since. This channel's encryption can't be repaired until it does. Check your clock, then close Moose and open it again.";
                out.fail(Some(channel), message.to_owned());
            }
            _ => {}
        }
    }

    /// The server took this device's change of the slot's group. Returns
    /// whether it started the group.
    pub(crate) fn commit_accepted(
        &mut self,
        device: &Device,
        slot: Id,
    ) -> Result<bool, ClientError> {
        let s = self.slots.entry(slot).or_default();
        if let Some(group) = &mut s.group {
            group.merge_own_commit(device)?;
        }
        if let Some(previous) = s.previous.take() {
            previous.delete(device)?;
        }
        s.sent_commit = None;
        s.begun_here |= s.unordered;
        Ok(std::mem::take(&mut s.unordered))
    }

    /// The server refused this device's change of the slot's group: it is
    /// discarded, and with it a group it would have started. Returns the
    /// head of the group it would have changed, where that stood.
    pub(crate) fn commit_refused(
        &mut self,
        device: &Device,
        out: &mut Out,
        slot: Id,
    ) -> Result<Option<u64>, ClientError> {
        let s = self.slots.entry(slot).or_default();
        s.sent_commit = None;
        let head = s.group.as_ref().and_then(Group::head);
        let follows = head.filter(|_| !s.unordered).map(|h| h.sequence);
        if let Some(group) = &mut s.group {
            group.discard_own_commit(device)?;
            out.keep(Keep::Now);
        }
        let s = self.slots.entry(slot).or_default();
        if s.unordered {
            // Another commit was ordered first.
            self.drop_unordered(device, slot)?;
        }
        self.slots.entry(slot).or_default().busy = false;
        Ok(follows)
    }

    /// The server takes no change of this member's for the slot's group
    /// before `at`, unless an entry after `until` changes the readers.
    pub(crate) fn held_back(&mut self, slot: Id, at: u64, until: u64) {
        let s = self.slots.entry(slot).or_default();
        s.not_before = Some((at, until));
        s.turn_at = Some(at);
    }

    /// The claims of the slot's change were refused together: they are asked
    /// for again at `again`.
    pub(crate) fn claims_refused(
        &mut self,
        device: &Device,
        slot: Id,
        again: u64,
    ) -> Result<(), ClientError> {
        if let Some(s) = self.slots.get_mut(&slot) {
            s.claims.clear();
        }
        if self.slots.get(&slot).is_some_and(|s| s.unordered) {
            self.drop_unordered(device, slot)?;
        }
        let s = self.slots.entry(slot).or_default();
        s.turn_at = Some(again);
        Ok(())
    }

    /// The server's claim on the change under `head` is this device's: the
    /// sync after this step makes it.
    pub(crate) fn claim_granted(&mut self, slot: Id, head: u64) {
        let s = self.slots.entry(slot).or_default();
        s.lease = Some(head);
        s.again = true;
    }

    /// Another device holds the claim: it isn't tried for again before
    /// `until`.
    pub(crate) fn claim_held_elsewhere(&mut self, slot: Id, until: u64) {
        let s = self.slots.entry(slot).or_default();
        s.lease_held_until = Some(until);
        s.again = true;
    }
}
