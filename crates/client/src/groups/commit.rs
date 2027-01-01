//! Making the change a slot's group needs: who is to be added or taken out,
//! and claiming key packages for the devices to add.

use std::collections::BTreeSet;

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::{Group, Readers};
use moose_proto::v1::{self as pb, client_frame::Request};

use super::{Around, Groups};
use crate::out::Out;
use crate::{CLAIMS_IN_ONE, Pending};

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
}
