//! One group and the work this device has under way on it.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::{Group, Head};

use super::place::{AloneWith, Anew, Looked, OutAt, Outside, Restarts, Rounds, Seek};

/// A group and the work on it: the group carries the channels
/// [`crate::Engine::slot_channels`] names.
#[derive(Default)]
pub(crate) struct Slot {
    pub(crate) group: Option<Group>,
    /// While `group` replaces it (unordered): the group it replaces, kept
    /// in case another commit is ordered first.
    pub(crate) previous: Option<Group>,
    /// The look through the commits that is under way, and the last one.
    pub(crate) seek: Option<Seek>,
    pub(crate) looked: Option<Looked>,
    /// Changes, by group and epoch, that the server said on this connection
    /// hold no welcome for this device: not asked about at each newer one.
    pub(crate) no_welcome: BTreeSet<(Vec<u8>, u64)>,
    /// Where the server said last that the group began, and stands.
    pub(crate) seen: (u64, u64),
    /// The first change of the group that stands that this device couldn't
    /// go on with by the doing of its sender: named to the server where this
    /// device starts another for it.
    pub(crate) unreadable_at: Option<u64>,
    /// It ordered too many of this member's: the next one goes from this time
    /// on, unless an entry after this one changes the readers.
    pub(crate) not_before: Option<(u64, u64)>,
    /// The group was created here and its first commit isn't ordered yet;
    /// losing that race drops it.
    pub(crate) unordered: bool,
    /// A step (fetching commits, claiming packages, committing, sending)
    /// is in flight; another sync waits for it.
    pub(crate) busy: bool,
    /// Something happened while busy that needs another sync.
    pub(crate) again: bool,
    /// This device's commit sent and not yet answered: after a lost
    /// answer, finding it among the group's commits merges it.
    pub(crate) sent_commit: Option<Vec<u8>>,
    /// Key packages claimed for the commit being prepared.
    pub(crate) claims: BTreeMap<PublicKey, Option<Vec<u8>>>,
    /// The group epoch at which the server was last asked where the
    /// segments of channels the group doesn't carry yet start.
    pub(crate) segments_asked: Option<u64>,
    /// The channels whose whole run the server was asked for on this
    /// connection, as this group lacks them where it stands, each with the
    /// entry that took it out of here ([`crate::Engine::lacks`]): asked for once,
    /// whatever came of it, so a group never waits on them again.
    pub(crate) traced: BTreeSet<(Id, Option<u64>)>,
    /// Questions about segments in a row that the server failed at.
    pub(crate) segments_failed: usize,
    /// With shared groups: the sequence of the entry that started (or
    /// formed again) the group under this name, as this device replayed
    /// it: until a commit names that entry or a later one, no device holds
    /// the group, and one that may send in it starts it.
    pub(crate) started_at: Option<u64>,
    /// With shared groups: the log head at which the server last refused
    /// this group's commits or segments. A refusal is taken as this device
    /// being behind once per head; a second at the same head is told.
    pub(crate) refused_at: Option<u64>,
    /// The devices the server ranked to commit the change at this head,
    /// in order, from its latest `GroupBehind` for the group.
    pub(crate) ranked: Option<(u64, Vec<PublicKey>)>,
    /// The change (by the head it must cover) this device found the group
    /// needs, and when: its turn to commit counts from then.
    pub(crate) waiting: Option<(u64, u64)>,
    /// When this device next looks whether it is its turn to commit.
    pub(crate) turn_at: Option<u64>,
    /// How often in a row the server refused a text because the
    /// conversation left it ([`crate::LEFT_TRIES`]).
    pub(crate) left: u8,
    /// How often in a row it said that the conversation is still on its way.
    pub(crate) moving: u8,
    /// How long no group has held this device, and what comes of that.
    pub(crate) outside: Outside,
    /// Whoever let it into the group that stands, while it may be nobody
    /// else's.
    pub(crate) alone_with: Option<AloneWith>,
    /// Where this device last came to be in no group here: a welcome from
    /// before leads only there again. A last-resort package opens such a one
    /// however often.
    pub(crate) out_at: Option<OutAt>,
    /// How often this device started the group again lately.
    pub(crate) restarts: Restarts,
    /// How often the group was replaced lately, by whomever.
    pub(crate) rounds: Rounds,
    /// How often it waited since for the server to say its time.
    pub(crate) time_unheard: usize,
    /// The devices that asked to be added anew.
    pub(crate) anew: BTreeMap<PublicKey, Anew>,
    /// Sends and commits refused in a row as behind, with nothing new from
    /// the server since the first ([`crate::REFUSED_WAITS_MS`]).
    pub(crate) refusals: usize,
    /// Nothing is tried again before then, unless something new comes.
    pub(crate) retry_at: Option<u64>,
    /// The log head whose change this device holds the server's claim on, or
    /// makes without one as newer entries overtook its claim.
    pub(crate) lease: Option<u64>,
    /// Another device holds the claim: not tried for again before then.
    pub(crate) lease_held_until: Option<u64>,
    /// The server was asked for the group, to start it again, and this
    /// device may do so from this time on.
    pub(crate) restart_from: Option<u64>,
    /// That is as the server let this device start it, not another.
    pub(crate) start_claimed: bool,
    /// A commit the server gave names this log head, past this device's;
    /// the log was fetched again this many times for it, and is fetched
    /// next (or the server taken for hiding) at this time.
    pub(crate) beyond: Option<(u64, u32, u64)>,
    /// The welcomes, by group and epoch, that name an entry the log here
    /// doesn't have.
    pub(crate) early: BTreeMap<(Vec<u8>, u64), Early>,
}

/// A welcome that came before the log entry it names: not asked for again
/// while the log is as it was, since the entry may never come.
pub(crate) struct Early {
    /// The log's end as it was tried.
    pub(crate) tried: Head,
    /// The entry the server knows its change by: once that is here, it is
    /// tried again.
    pub(crate) logged: u64,
}
