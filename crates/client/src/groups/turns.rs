//! Whose turn it is to commit the change a slot's group needs.

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::Group;
use moose_proto::v1::{self as pb, client_frame::Request};

use super::{Around, Groups};
use crate::out::Out;
use crate::{OWN_TURN_MS, Pending, TURN_STEP_MS, TURN_WAIT_MS, Turn};

impl Groups {
    /// Whether this device commits the change the slot's group needs now.
    /// One about to send does, at once; else the device the server ranked
    /// first does at once, the one ranked r after 10 s + 3 s × r, and one
    /// given no rank after 10 s + 3 s × its place among the group's readers
    /// by the same order, so a silent first choice hands over to one device
    /// at a time. A change that moves the group to a newer head (`claim`)
    /// is made only under the server's claim on it, so no two devices
    /// compute it; adding a device that has since published packages moves
    /// no head and needs none. A group's replacement after a commit every
    /// device refuses doesn't come here ([`crate::Engine::replace_in_turn`]): the
    /// claim is keyed by log head, which the refused commit already covers.
    /// It and an orphaned group's start have turns of their own
    /// ([`Groups::start_turn`], [`Groups::claim_restart`]).
    ///
    /// The only device that reads there waits for nobody and claims nothing:
    /// a claim still held is one of a device that reads there no more, such
    /// as this person's from before a change of keys.
    /// Nor does a change that takes a device out: whoever was removed reads on
    /// until it is made, and a claim may be one of somebody who never makes
    /// it. Two who compute it cost less than that.
    /// `own`: one of this member's devices is to be added. `sending`: something
    /// waits here to be sent in the slot's group.
    pub(crate) fn my_turn(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        slot: Id,
        claim: bool,
        own: bool,
        sending: bool,
    ) -> Turn {
        // A replica takes no commit, whatever is queued for the hub, and a
        // hub with another log none built on this one.
        if sending && !around.session.is_reading() && !around.log_differs {
            return Turn::Now;
        }
        // A reader who may send in none of the group's channels never
        // commits there: the server would refuse its claim and commit.
        if !around.may_commit(slot) {
            return Turn::Later;
        }
        let Some(readers) = around.seen.readers_with_me(around.seen.lead(slot)) else {
            return Turn::Later;
        };
        let head = readers.head.sequence;
        let newest = around.seen.slot_newest(slot);
        let (me, identity) = (around.seen.device, around.seen.me);
        if readers.devices.keys().eq([&me]) {
            return Turn::Now;
        }
        let now = around.clock.now_ms;
        let s = self.slots.entry(slot).or_default();
        let group = s.group.as_ref();
        let present: Vec<PublicKey> = group.map_or_else(Vec::new, |g| {
            g.members().into_iter().map(|(_, d)| d).collect()
        });
        // The claim is on the group until a commit is made: entries that came
        // since are carried by it as well.
        let made = group.and_then(Group::head).map_or(0, |h| h.sequence);
        if s.lease == Some(head) || s.lease.is_some_and(|h| h > made) {
            return Turn::Now;
        }
        let removes = present.iter().any(|d| !readers.devices.contains_key(d));
        let since = match s.waiting {
            Some((h, since)) if h == newest => since,
            _ => {
                s.waiting = Some((newest, now));
                now
            }
        };
        let ranked = s.ranked.as_ref().filter(|(h, _)| *h == newest);
        let ranked = ranked.map(|(_, ranked)| ranked);
        let rank = ranked.and_then(|r| r.iter().position(|d| *d == me));
        let own = own && ranked.is_none();
        let wait = match rank {
            Some(0) => 0,
            Some(r) => TURN_WAIT_MS + TURN_STEP_MS * r as u64,
            None => {
                let order =
                    |d: &PublicKey| moose_e2ee::encryption::committer_order(slot, newest, d);
                let mine = order(&me);
                let before = |d: &&PublicKey| order(d) < mine;
                if own {
                    let mine = |d: &&PublicKey| readers.devices.get(d) == Some(&identity);
                    let place = present.iter().filter(before).filter(mine).count();
                    OWN_TURN_MS * (1 + place as u64)
                } else {
                    let place = readers.devices.keys().filter(before).count();
                    TURN_WAIT_MS + TURN_STEP_MS * place as u64
                }
            }
        };
        let held = s.lease_held_until.filter(|_| !removes);
        let at = (since + wait).max(held.unwrap_or(0));
        if now < at {
            s.turn_at = Some(at);
            return Turn::Later;
        }
        if !claim || removes {
            return Turn::Now;
        }
        out.ask(
            Pending::Lease { slot, head },
            Request::ClaimCommit(pb::ClaimCommit {
                group: slot,
                head_sequence: head,
                restart_at: 0,
            }),
        );
        Turn::Claiming
    }
}
