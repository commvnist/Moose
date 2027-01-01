//! What counts here of the losing side of the latest failover's split.
//!
//! Members carry that side's entries over (`LostBranch`), and one rule, which
//! every replay follows, says what comes of them: what the side had taken away
//! at its end is taken away here, by whom may do it here. Step by step:
//!
//! - Each entry counts once, by its hash, whichever way it comes. Whoever
//!   carries a side made up from the split on holds up nothing of the real one,
//!   which starts from the split again, and nobody makes an old removal count
//!   a second time.
//! - What a later entry there gives back is given back here, as far as an entry
//!   before it on the same side had taken it and nothing here has decided it
//!   since. So a side carried in part takes no more than its end does once the
//!   rest is here. Nothing else is given: a side widens nobody's access, and one
//!   made up gives back nothing that another took. Whom two sides removed is
//!   back once both let them in. Whom this log itself bans since, nothing there
//!   unbans.
//! - All of it is about people, not keys: each is who any key they had on
//!   either side names, whoever acts and whoever it is done to, and a ban is
//!   one of every key. Who is here by several keys is taken by each,
//!   where who removes them may remove that one; a ban made here is one of the
//!   key it names. Only a ban of a key given up there before takes nobody, as it
//!   took nobody there.
//! - What that side had itself carried of the split before, and what counted
//!   there, counts entry by entry as well, by who made each and what it did on
//!   the side it was made on. What didn't count there is no more used up than if
//!   it had never been carried. Of a split before that nothing is known: it
//!   counts no more, and holds up nothing that came after it.
//! - What was undone before the split before, and so never counted at the server
//!   between, may count here all the same where another side carried the removal
//!   alone. Nothing undoes it by itself: it is listed for whoever may
//!   ([`Community::given_before`]).
//! - An entry whose author may not do that here is passed over. So is one that
//!   would remove somebody who was removed here since and let in again; a ban
//!   only where they were unbanned here since. Apps list those for whoever may
//!   decide ([`Community::passed_over`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use moose_proto::v1::{Signed, community_entry::Change as PbChange};

use super::*;

/// How many ends of sides are kept, to go on from: parts of several sides may
/// come in turn. A side whose end is no longer kept starts from the split.
const ENDS_KEPT: usize = 8;
/// Of how many entries passed over it is known what rights they would take.
const PASSED_KEPT: usize = 100;

/// What was carried here so far.
#[derive(Clone, Debug, Default)]
pub struct Carried {
    /// How far the sides were carried, the newest last.
    ends: Vec<End>,
    /// The entries that count no more.
    counted: BTreeSet<Hash>,
    /// Those of them that changed something here.
    changed: BTreeSet<Hash>,
    /// The removals and time-outs passed over: of whom.
    open: BTreeMap<Hash, (Way, PublicKey)>,
    /// Those of them that a later entry of their own side undid.
    undone: BTreeSet<Hash>,
    /// The removals by others that count here, for keys learned of later.
    removals: BTreeMap<Hash, Arc<Signed>>,
    /// Entries left out, as they didn't fit in on their own side.
    left_out: BTreeSet<Hash>,
    taken: Taken,
}

#[derive(Clone, Debug)]
struct End {
    /// Who carried it there.
    by: PublicKey,
    state: Arc<Community>,
    /// Its entries, and those they carried themselves that changed something
    /// there: what it may give back again.
    side: Arc<BTreeSet<Hash>>,
}

impl Carried {
    /// The state that the side carried last came to.
    pub fn end(&self) -> Option<&Community> {
        self.ends.last().map(|end| &*end.state)
    }

    #[cfg(test)]
    pub(super) fn states(&self) -> impl Iterator<Item = &Community> {
        self.ends.iter().map(|end| &*end.state)
    }

    /// What of it counts on after another failover, for what its losing side
    /// carried of this split.
    pub(super) fn at_next_split(&self) -> Self {
        Self {
            ends: Vec::new(),
            ..self.clone()
        }
    }

    /// What counts on after a planned move: nothing of the sides is
    /// left to carry, but the roles kept are still to be taken. None where there
    /// are none.
    pub(super) fn at_planned_move(&self) -> Option<Self> {
        if self.taken.kept.is_empty() {
            return None;
        }
        let mut carried = Self::default();
        carried.taken.kept = self.taken.kept.clone();
        Some(carried)
    }

    /// Without the states of splits before this one, which would else pile up.
    pub(super) fn forget_splits(&mut self) {
        for end in &mut self.ends {
            Arc::make_mut(&mut end.state).forget_split();
        }
    }

    /// `of` is passed over, or some of it.
    fn passes(&mut self, of: &Counted) {
        if matches!(
            of.change,
            PbChange::Kick(_) | PbChange::Ban(_) | PbChange::Timeout(_)
        ) && let Some(open) = way(&of.change, &of.author)
        {
            self.open.insert(of.hash, open);
        }
    }

    /// `of` gave something back on its side, `side`: what was passed over
    /// before it there is undone.
    fn undoes(&mut self, here: &Community, of: &Counted, side: &BTreeSet<Hash>) {
        let Some((way, who)) = way(&of.change, &of.author) else {
            return;
        };
        let keys = here.keys_of(&who, &of.after);
        // Nobody timed out comes in: none lasted by then, unless a side made up
        // says so.
        let lasts = |gone: &Gone| gone.timeout_until > of.after.head_time;
        let comes_in = way == Way::Out && !of.before.gone.get(&who).is_some_and(lasts);
        let undone = &mut self.undone;
        self.open.retain(|hash, (took, whom)| {
            let same = *took == way || *took == Way::TimedOut && comes_in;
            let ends = same && side.contains(hash) && keys.contains(whom);
            if ends {
                undone.insert(*hash);
            }
            !ends
        });
    }

    fn end_at(&self, hash: &Hash) -> Option<&End> {
        self.ends.iter().find(|end| end.state.head_hash == *hash)
    }

    fn has_end(&self, hash: &Hash) -> bool {
        self.end_at(hash).is_some()
    }

    /// Keeps `end`: of too many, those of who carried it go first, else those
    /// of whoever has most, so that nobody pushes out others' alone.
    fn keep_end(&mut self, end: End) {
        if self.ends.len() >= ENDS_KEPT {
            let of = |who: &PublicKey| self.ends.iter().filter(|end| end.by == *who).count();
            let most = self.ends.iter().map(|end| end.by).max_by_key(|who| of(who));
            let whose = if of(&end.by) > 0 { Some(end.by) } else { most };
            let oldest = self.ends.iter().position(|end| Some(end.by) == whose);
            self.ends.remove(oldest.unwrap_or(0));
        }
        self.ends.push(end);
    }

    /// Of the side carried last, what changed something here.
    fn changed_last(&self) -> impl Iterator<Item = &Hash> {
        let last = self.ends.last().into_iter();
        last.flat_map(|end| end.side.intersection(&self.changed))
    }
}

/// Which keys were changed to which.
#[derive(Clone, Debug, Default)]
pub(super) struct Renamed {
    to: BTreeMap<PublicKey, PublicKey>,
    /// Both ways, and all where one was changed to several, on several sides.
    links: BTreeMap<PublicKey, BTreeSet<PublicKey>>,
}

impl Renamed {
    pub(super) fn note(&mut self, old: PublicKey, new: PublicKey) {
        self.to.insert(old, new);
        self.links.entry(old).or_default().insert(new);
        self.links.entry(new).or_default().insert(old);
    }

    /// The key whoever had `key` has now.
    fn newest(&self, key: PublicKey) -> PublicKey {
        let (mut newest, mut left) = (key, self.to.len());
        while let Some(next) = self.to.get(&newest).filter(|_| left > 0) {
            (newest, left) = (*next, left - 1);
        }
        newest
    }
}

/// Every key of whoever has `key` that `all` know of, that one first.
fn keys_in(key: PublicKey, all: &[&Renamed]) -> Vec<PublicKey> {
    let mut keys = vec![key];
    let mut at = 0;
    while let Some(key) = keys.get(at).copied() {
        for next in all
            .iter()
            .filter_map(|names| names.links.get(&key))
            .flatten()
        {
            if !keys.contains(next) {
                keys.push(*next);
            }
        }
        at += 1;
    }
    keys
}

/// Somebody whom the sides carried removed here.
#[derive(Clone, Debug)]
struct Out {
    /// The entries that did.
    by: Takers,
    member: Member,
}

/// By the entry's hash, each with who made it.
pub(super) type Passed = Arc<BTreeMap<Hash, (PublicKey, Rights)>>;

/// Rights that an entry would take.
#[derive(Clone, Debug, Default)]
pub(super) struct Rights {
    pub(super) roles: BTreeMap<Id, Permissions>,
    pub(super) members: BTreeMap<PublicKey, BTreeSet<Id>>,
    pub(super) overwrites: BTreeMap<(Place, Subject), Overwrite>,
}

impl Rights {
    /// What `here` has and `then` lacks.
    pub(super) fn between(here: &Community, then: &Community) -> Self {
        let mut rights = Self::default();
        for (id, role) in &here.roles {
            let now = then.roles.get(id);
            let now = now.map_or(Permissions::NONE, |r| r.permissions);
            let less = role.permissions.minus(now);
            if !less.is_empty() {
                rights.roles.insert(*id, less);
            }
        }
        for (who, member) in &here.members {
            let Some(now) = then.members.get(who) else {
                continue;
            };
            let less: BTreeSet<Id> = member.roles.difference(&now.roles).copied().collect();
            if !less.is_empty() {
                rights.members.insert(*who, less);
            }
        }
        let places = { here.channels.keys().copied().map(Place::Channel) }
            .chain(here.categories.keys().copied().map(Place::Category));
        for place in places {
            let (Some(was), Some(now)) = (here.in_force_at(place), then.in_force_at(place)) else {
                continue;
            };
            for subject in was.keys().chain(now.keys()) {
                let of = |all: &BTreeMap<Subject, Overwrite>| {
                    all.get(subject).copied().unwrap_or_default()
                };
                let (was, now) = (of(was), of(now));
                let less = Overwrite {
                    allow: was.allow.minus(now.allow),
                    deny: now.deny.minus(was.deny),
                };
                if less != Overwrite::default() {
                    rights.overwrites.insert((place, *subject), less);
                }
            }
        }
        rights
    }

    fn is_empty(&self) -> bool {
        self.roles.is_empty() && self.members.is_empty() && self.overwrites.is_empty()
    }

    /// Leaves out what a later entry of the same side gave back, as `given`
    /// says by the keys known in `there`.
    fn undo(&mut self, given: &Rights, here: &Community, there: &Community) {
        for (id, more) in &given.roles {
            if let Some(less) = self.roles.get_mut(id) {
                *less = less.minus(*more);
            }
        }
        for (who, more) in &given.members {
            for who in here.keys_of(who, there) {
                if let Some(less) = self.members.get_mut(&who) {
                    less.retain(|role| !more.contains(role));
                }
            }
        }
        for ((place, subject), more) in &given.overwrites {
            let subjects = match subject {
                Subject::Member(who) => here.keys_of(who, there).into_iter(),
                Subject::Role(_) => Vec::new().into_iter(),
            };
            let subjects = subjects.map(Subject::Member).chain([*subject]);
            for subject in subjects.collect::<BTreeSet<_>>() {
                if let Some(less) = self.overwrites.get_mut(&(*place, subject)) {
                    less.allow = less.allow.minus(more.allow);
                    less.deny = less.deny.minus(more.deny);
                }
            }
        }
        self.roles.retain(|_, less| !less.is_empty());
        self.members.retain(|_, less| !less.is_empty());
        self.overwrites
            .retain(|_, less| *less != Overwrite::default());
    }

    /// Leaves out what `here` took since: given again, it is new.
    pub(super) fn settle(&mut self, here: &Community) {
        self.roles.retain(|id, less| {
            let now = here.roles.get(id).map(|r| r.permissions);
            *less = both(*less, now.unwrap_or(Permissions::NONE));
            !less.is_empty()
        });
        let members = std::mem::take(&mut self.members).into_iter();
        self.members = members
            .filter_map(|(who, mut roles)| {
                let who = here.renamed.newest(who);
                let now = &here.members.get(&who)?.roles;
                roles.retain(|role| now.contains(role));
                (!roles.is_empty()).then_some((who, roles))
            })
            .collect();
        let overwrites = std::mem::take(&mut self.overwrites).into_iter();
        self.overwrites = overwrites
            .filter_map(|((place, subject), mut less)| {
                let subject = newest_subject(here, subject);
                let now = here.in_force_at(place)?.get(&subject).copied();
                let now = now.unwrap_or_default();
                // Of what was to be denied, what was allowed since.
                let allowed = now.allow.minus(less.allow);
                less.allow = both(less.allow, now.allow);
                less.deny = less.deny.minus(now.deny).minus(allowed);
                (less != Overwrite::default()).then_some(((place, subject), less))
            })
            .collect();
    }
}

pub(super) fn newest_subject(here: &Community, subject: Subject) -> Subject {
    match subject {
        Subject::Member(who) => Subject::Member(here.renamed.newest(who)),
        role => role,
    }
}

/// Entries of the sides carried that took the same.
type Takers = BTreeSet<Hash>;

/// What entries carried here took away, and nothing here has given again; each
/// with all that took it, or would have, had it not been gone. It comes back
/// once every one of them is undone.
#[derive(Clone, Debug, Default)]
struct Taken {
    members: BTreeMap<PublicKey, Out>,
    bans: BTreeMap<PublicKey, Takers>,
    timeouts: BTreeMap<PublicKey, TimedOut>,
    roles: BTreeMap<(PublicKey, Id), Takers>,
    /// Roles taken there and kept here, as some overwrite denies them
    /// something, also one of a synced channel's own that counts only once it no
    /// longer follows its category: taken here once none is left.
    kept: BTreeMap<(PublicKey, Id), Takers>,
    permissions: BTreeMap<(Id, Hash), Permissions>,
    overwrites: BTreeMap<(Place, Subject, Hash), Overwrite>,
}

/// Until when somebody was timed out before any side did, and by each entry
/// that did.
#[derive(Clone, Debug)]
struct TimedOut {
    before: u64,
    by: BTreeMap<Hash, u64>,
}

impl TimedOut {
    fn until(&self) -> u64 {
        self.by.values().copied().fold(self.before, u64::max)
    }
}

/// Takes those of `side` off `takers`: whether that undoes it.
fn undone(takers: &mut Takers, side: &BTreeSet<Hash>) -> bool {
    let before = takers.len();
    takers.retain(|by| !side.contains(by));
    takers.len() < before && takers.is_empty()
}

/// The entry `by` of a lost side whose step is taken here, and what it may give
/// back: what those before it on that side took.
pub(super) struct Step<'a> {
    taken: &'a mut Taken,
    by: Hash,
    side: &'a BTreeSet<Hash>,
    /// Somebody else removes whom it takes out: a kick or a ban. Any other way
    /// out is of their own making, whoever enters it.
    by_others: bool,
    /// It adds to, or takes from, what keeps something taken that stays so.
    notes: bool,
}

/// The key in `change` of whom it is about, if of one.
fn whom_mut(change: &mut PbChange) -> Option<&mut Vec<u8>> {
    match change {
        PbChange::Kick(c) => Some(&mut c.member),
        PbChange::Ban(c) => Some(&mut c.member),
        PbChange::Unban(c) => Some(&mut c.member),
        PbChange::Timeout(c) => Some(&mut c.member),
        PbChange::SetMemberRoles(c) => Some(&mut c.member),
        PbChange::SetNickname(c) => Some(&mut c.member),
        PbChange::SetOverwrite(c) => match &mut c.subject {
            Some(pb::set_overwrite::Subject::Member(member)) => Some(member),
            _ => None,
        },
        _ => None,
    }
}

fn whom(change: &PbChange) -> Option<PublicKey> {
    PublicKey::from_bytes(whom_mut(&mut change.clone())?).ok()
}

/// `change` with whom it is about by the key that `now` says.
fn about(change: &PbChange, now: impl Fn(&PublicKey) -> PublicKey) -> PbChange {
    let mut change = change.clone();
    if let Some(member) = whom_mut(&mut change)
        && let Ok(who) = PublicKey::from_bytes(member)
    {
        *member = now(&who).to_vec();
    }
    change
}

/// A step of a side that counts, and the states it led from and to.
#[derive(Clone, Debug)]
struct Counted {
    signed: Signed,
    hash: Hash,
    author: PublicKey,
    change: PbChange,
    before: Community,
    after: Community,
    /// What the side it was made on held by then, which it may give back
    /// again; none for the side being carried.
    side: Option<Arc<BTreeSet<Hash>>>,
}

/// What an entry does to somebody.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Out,
    Banned,
    TimedOut,
}

/// What of the kind `change`, by `author`, does to whom, or undoes: a removal
/// or a time-out.
fn way(change: &PbChange, author: &PublicKey) -> Option<(Way, PublicKey)> {
    let way = match change {
        PbChange::Kick(_) => Way::Out,
        PbChange::Join(_) => return Some((Way::Out, *author)),
        PbChange::Ban(_) | PbChange::Unban(_) => Way::Banned,
        PbChange::Timeout(_) => Way::TimedOut,
        _ => return None,
    };
    Some((way, whom(change)?))
}

impl Step<'_> {
    fn gives_role(&mut self, who: PublicKey, role: Id) -> bool {
        let mut gives = |all: &mut BTreeMap<(PublicKey, Id), Takers>| {
            let Some(takers) = all.get_mut(&(who, role)) else {
                return false;
            };
            let some = takers.len();
            let gives = undone(takers, self.side);
            self.notes |= takers.len() < some;
            if gives {
                all.remove(&(who, role));
            }
            gives
        };
        gives(&mut self.taken.kept);
        gives(&mut self.taken.roles)
    }

    /// Of `more`, what it gives back to `role`.
    fn gives(&mut self, role: Id, more: Permissions) -> Permissions {
        let (mut given, mut still) = (Permissions::NONE, Permissions::NONE);
        let took = (role, [0; 32])..=(role, [255; 32]);
        for ((_, by), all) in self.taken.permissions.range_mut(took) {
            if self.side.contains(by) {
                given = given.union(both(more, *all));
                *all = all.minus(more);
            } else {
                still = still.union(*all);
            }
        }
        self.notes |= !both(given, still).is_empty();
        given.minus(still)
    }

    fn gives_overwrite(&mut self, at: (Place, Subject), more: Overwrite) -> Overwrite {
        let (mut given, mut still) = (Overwrite::default(), Overwrite::default());
        let took = (at.0, at.1, [0; 32])..=(at.0, at.1, [255; 32]);
        for ((.., by), all) in self.taken.overwrites.range_mut(took) {
            if self.side.contains(by) {
                given.allow = given.allow.union(both(more.allow, all.allow));
                given.deny = given.deny.union(both(more.deny, all.deny));
                all.allow = all.allow.minus(more.allow);
                all.deny = all.deny.minus(more.deny);
            } else {
                still.allow = still.allow.union(all.allow);
                still.deny = still.deny.union(all.deny);
            }
        }
        let more = Overwrite {
            allow: given.allow.minus(still.allow),
            deny: given.deny.minus(still.deny),
        };
        self.notes |= more != given;
        more
    }

    /// `role` was taken from `who` there, and is gone here already.
    fn takes_role_too(&mut self, who: PublicKey, role: Id) {
        if let Some(takers) = self.taken.roles.get_mut(&(who, role)) {
            self.notes |= takers.insert(self.by);
        }
    }

    /// Of `less`, what others took from `role`, and this one now as well.
    fn takes_too(&mut self, role: Id, less: Permissions) -> Permissions {
        let took = (role, [0; 32])..=(role, [255; 32]);
        let all = self.taken.permissions.range(took).map(|(_, all)| *all);
        let all = all.fold(Permissions::NONE, Permissions::union);
        let too = both(less, all);
        self.notes |= !too.is_empty();
        too
    }

    fn takes_overwrite_too(&mut self, at: (Place, Subject), less: Overwrite) -> Overwrite {
        let took = (at.0, at.1, [0; 32])..=(at.0, at.1, [255; 32]);
        let mut too = Overwrite::default();
        for (_, all) in self.taken.overwrites.range(took) {
            too.allow = too.allow.union(both(less.allow, all.allow));
            too.deny = too.deny.union(both(less.deny, all.deny));
        }
        self.notes |= too != Overwrite::default();
        too
    }

    /// Times `who` out until `until`: until when they are then.
    fn times_out(&mut self, who: PublicKey, here: u64, until: u64) -> u64 {
        let by = BTreeMap::new();
        let timed = { self.taken.timeouts.entry(who) }.or_insert(TimedOut { before: here, by });
        if until > timed.before {
            self.notes |= until <= here;
            timed.by.insert(self.by, until);
        } else if timed.by.is_empty() {
            self.taken.timeouts.remove(&who);
            return here;
        }
        timed.until()
    }

    /// Ends what its side had `who` timed out for, but for `until`: until when
    /// they are then, if that changes.
    fn ends_timeout(&mut self, who: PublicKey, until: u64) -> Option<u64> {
        let timed = self.taken.timeouts.get_mut(&who)?;
        let some = timed.by.len();
        timed.by.retain(|by, _| !self.side.contains(by));
        if timed.by.len() == some {
            return None;
        }
        self.notes |= !timed.by.is_empty();
        if until > timed.before {
            timed.by.insert(self.by, until);
        }
        let until = timed.until();
        if timed.by.is_empty() {
            self.taken.timeouts.remove(&who);
        }
        Some(until)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Place {
    Channel(Id),
    Category(Id),
}

/// What of `a` is in `b` as well.
fn both(a: Permissions, b: Permissions) -> Permissions {
    a.minus(a.minus(b))
}

impl Counted {
    /// Whether it may give back something that was taken before it.
    fn gives_back(&self) -> bool {
        match &self.change {
            PbChange::Unban(_) => true,
            PbChange::Join(_) => self.before.gone.contains_key(&self.author),
            PbChange::Timeout(_) => self.before.members.iter().any(|(who, was)| {
                let now = self.after.members.get(who);
                now.is_some_and(|now| now.timeout_until < was.timeout_until)
            }),
            PbChange::SetMemberRoles(_) | PbChange::EditRole(_) | PbChange::SetOverwrite(_) => {
                !self.given().is_empty()
            }
            _ => false,
        }
    }

    /// The rights it gave there.
    fn given(&self) -> Rights {
        Rights::between(&self.after, &self.before)
    }
}

/// What somebody had been given back on a side of an earlier split, by the key
/// they have here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Given {
    Unban(PublicKey),
    Join(PublicKey),
    Roles(PublicKey, BTreeSet<Id>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Lack {
    Here,
    Unbanned,
    Role(Id),
}

type Lacks = (PublicKey, Lack);

impl Taken {
    /// Nobody lacks anything that [`Community::given_before`] lists.
    fn nobody(&self) -> bool {
        self.members.is_empty() && self.bans.is_empty() && self.roles.is_empty()
    }

    /// Forgets what `here` decided since.
    fn settle(&mut self, here: &Community) {
        if !here.renamed.to.is_empty() {
            // Who changed keys here goes on under the new one.
            let newest = |who: PublicKey| here.renamed.newest(who);
            let all = std::mem::take(&mut self.timeouts).into_iter();
            self.timeouts = all.map(|(who, took)| (newest(who), took)).collect();
            for of in [&mut self.roles, &mut self.kept] {
                let all = std::mem::take(of).into_iter();
                *of = all
                    .map(|((who, role), took)| ((newest(who), role), took))
                    .collect();
            }
            let all = std::mem::take(&mut self.overwrites).into_iter();
            self.overwrites = all
                .map(|((at, who, by), took)| ((at, newest_subject(here, who), by), took))
                .collect();
        }
        let members = &here.members;
        let Taken { bans, .. } = self;
        bans.retain(|who, _| here.bans.contains_key(who));
        self.members.retain(|who, _| {
            !members.contains_key(who) && (!here.bans.contains_key(who) || bans.contains_key(who))
        });
        self.timeouts
            .retain(|who, timed| here.timeout_of(who) == Some(timed.until()));
        self.roles.retain(|(who, role), _| {
            here.roles.contains_key(role)
                && members.get(who).is_none_or(|m| !m.roles.contains(role))
        });
        self.kept
            .retain(|(who, role), _| members.get(who).is_some_and(|m| m.roles.contains(role)));
        self.permissions.retain(|(role, _), taken| {
            let now = here.roles.get(role).map(|r| r.permissions);
            *taken = now.map_or(Permissions::NONE, |now| taken.minus(now));
            !taken.is_empty()
        });
        self.overwrites.retain(|(place, subject, _), taken| {
            let now = here.overwrites_at(*place).and_then(|all| all.get(subject));
            let now = now.copied().unwrap_or_default();
            taken.allow = taken.allow.minus(now.allow);
            taken.deny = both(taken.deny, now.deny);
            !(taken.allow.is_empty() && taken.deny.is_empty())
        });
    }
}

impl Community {
    /// Takes a part of the losing side of the latest failover's split
    /// (`LostBranch`), by the module's rule: the entries must replay on from
    /// the split, or from where an earlier part left off, and hold no move. The
    /// entries passed over. On error nothing changes. `carrier` signed it.
    pub(super) fn carry_lost(
        &mut self,
        entries: &[Signed],
        time: u64,
        carrier: &PublicKey,
    ) -> Result<Vec<Signed>, EntryError> {
        self.carry_each(entries, time, carrier, None)
    }

    /// [`Community::carry_lost`], adding to `each` the steps that change
    /// something here, as they were on the side they were made on.
    fn carry_each(
        &mut self,
        entries: &[Signed],
        time: u64,
        carrier: &PublicKey,
        mut each: Option<&mut Vec<Counted>>,
    ) -> Result<Vec<Signed>, EntryError> {
        let base = self.failover_base.as_deref().ok_or(EntryError::Invalid(
            "only a log a failover split carries a lost branch",
        ))?;
        let first = entries
            .first()
            .ok_or(EntryError::Invalid("a lost branch carries entries"))?;
        let follows: Option<Hash> = open_entry(first)?.0.previous_hash.try_into().ok();
        let mut here = self.clone();
        // Copied at each step below.
        let split = here.failover_base.take();
        let mut carried = here.carried.take().map_or_else(Carried::default, |c| {
            Arc::try_unwrap(c).unwrap_or_else(|c| (*c).clone())
        });
        let (mut lost, mut side) = match follows.and_then(|hash| carried.end_at(&hash)) {
            Some(end) => ((*end.state).clone(), (*end.side).clone()),
            None => (base.clone(), BTreeSet::new()),
        };
        let mut passed_over = Vec::new();
        for signed in entries {
            let (entry, author) = open_entry(signed)?;
            let change = entry.change.ok_or(EntryError::Malformed)?;
            if matches!(change, PbChange::HubMove(_)) {
                return Err(EntryError::Invalid(
                    "a lost branch holding a move would have won",
                ));
            }
            let before = lost.clone();
            let hash = match lost.apply(signed) {
                Ok(applied) => applied.hash,
                // It may have followed on what is no longer known here.
                Err(_) if before.inexact => {
                    lost = before;
                    let hash = lost.moves_past(signed)?;
                    side.insert(hash);
                    carried.counted.insert(hash);
                    carried.left_out.insert(hash);
                    continue;
                }
                Err(error) => return Err(error),
            };
            side.insert(hash);
            if let (PbChange::LostBranch(_), Some(there)) = (&change, &lost.carried) {
                side.extend(there.changed_last());
                lost.inexact |= there.end().is_some_and(|end| end.inexact);
            }
            if carried.counted.contains(&hash) {
                continue;
            }
            here.names_keys_of(&before, &lost);
            if matches!(
                change,
                PbChange::RotateIdentity(_) | PbChange::LostBranch(_)
            ) {
                passed_over.extend(here.learn_keys_of(&lost, &mut carried, time));
            }
            let mut nested = Vec::new();
            let mut steps = Vec::new();
            if let PbChange::LostBranch(part) = &change {
                // Of the split before: by who made each of them.
                let mut there = before.clone();
                if !there.forgot_split {
                    there.carry_each(
                        &part.entries,
                        entry.created_at,
                        &author,
                        Some(&mut nested),
                    )?;
                }
                // Which goes on from what was carried before this split.
                nested.retain(|step: &Counted| !carried.counted.contains(&step.hash));
                steps = nested;
            } else {
                steps.push(Counted {
                    signed: signed.clone(),
                    hash,
                    author,
                    change,
                    before: before.clone(),
                    after: lost.clone(),
                    side: None,
                });
            }
            carried.counted.insert(hash);
            for of in steps {
                carried.counted.insert(of.hash);
                let may =
                    |here: &Community| here.may_here(&of.before, &of.author, &of.change, time);
                let from = of.side.as_deref().unwrap_or(&side);
                let gives = of.gives_back().then(|| may(&here));
                if gives == Some(true) {
                    carried.undoes(&here, &of, from);
                    here.passed_undone(&of, from);
                }
                let (mut then, mut taken) = (here.clone(), carried.taken.clone());
                let mut step = Step {
                    taken: &mut taken,
                    by: of.hash,
                    side: from,
                    by_others: here.removes_another(&of),
                    notes: false,
                };
                let removal = step.by_others.then(|| Arc::new(of.signed.clone()));
                let whole = then.go_along(&of.before, &of.after, time, Some(&mut step));
                let changes = step.notes || here.access_differs(&then, time);
                let may = !changes || gives.unwrap_or_else(|| may(&here));
                if !may || !whole {
                    passed_over.push(of.signed.clone());
                    carried.passes(&of);
                }
                if !may {
                    let rights = Rights::between(&here, &then);
                    here.note_passed(of.hash, of.author, rights);
                    continue;
                }
                if changes {
                    carried.changed.insert(of.hash);
                    if let Some(removal) = removal {
                        carried.removals.insert(of.hash, removal);
                    }
                    then.uses_invite(&of.change);
                    if let Some(each) = &mut each {
                        let mut of = of;
                        of.side.get_or_insert_with(|| Arc::new(side.clone()));
                        each.push(of);
                    }
                }
                (here, carried.taken) = (then, taken);
            }
        }
        if carried.has_end(&lost.head_hash) {
            return Err(EntryError::Invalid("a lost branch carries what is new"));
        }
        carried.keep_end(End {
            by: *carrier,
            state: Arc::new(lost),
            side: Arc::new(side),
        });
        here.carried = Some(Arc::new(carried));
        here.failover_base = split;
        here.names_key_due = true;
        *self = here;
        Ok(passed_over)
    }

    /// After an entry of this log other than a part of a lost side: what it
    /// decided, no such part undoes; and a role kept until now may be taken.
    /// Whether somebody lost one.
    #[must_use]
    pub(super) fn settle_carried(&mut self) -> bool {
        let Some(mut carried) = self.carried.take() else {
            return false;
        };
        let taken = &mut Arc::make_mut(&mut carried).taken;
        taken.settle(self);
        let lost = self.take_kept(taken);
        self.carried = Some(carried);
        lost
    }

    /// This log itself bans whoever has `who`: nothing a lost side does lifts
    /// that, by any key known for them.
    pub(super) fn banned_anew(&mut self, who: &PublicKey) {
        let keys = self.keys_known(who);
        if let Some(carried) = &mut self.carried {
            let bans = &mut Arc::make_mut(carried).taken.bans;
            bans.retain(|banned, _| !keys.contains(banned));
        }
    }

    /// The same for what entries passed over would take.
    pub(super) fn settle_passed(&mut self) {
        if self.passed.is_empty() {
            return;
        }
        let mut passed = std::mem::take(&mut self.passed);
        Arc::make_mut(&mut passed).retain(|_, (_, rights)| {
            rights.settle(self);
            !rights.is_empty()
        });
        self.passed = passed;
    }

    /// `of` gave back on its side, `side`, what entries before it had taken:
    /// of those passed over here, that is no longer left to take.
    fn passed_undone(&mut self, of: &Counted, side: &BTreeSet<Hash>) {
        let mut passed = std::mem::take(&mut self.passed);
        if passed.keys().any(|hash| side.contains(hash)) {
            let given = of.given();
            Arc::make_mut(&mut passed).retain(|hash, (_, rights)| {
                if side.contains(hash) {
                    rights.undo(&given, self, &of.after);
                }
                !rights.is_empty()
            });
        }
        self.passed = passed;
    }

    /// Whether `of` is somebody's removal by somebody else.
    fn removes_another(&self, of: &Counted) -> bool {
        let whom = match &of.change {
            PbChange::Kick(c) => &c.member,
            PbChange::Ban(c) => &c.member,
            _ => return false,
        };
        let own = self.keys_of(&of.author, &of.after);
        !own.iter()
            .any(|key| key.as_bytes().as_slice() == whom.as_slice())
    }

    /// Whether the entry with `hash`, a removal or a time-out passed over here,
    /// was undone on its own side later.
    pub fn undone_there(&self, hash: &Hash) -> bool {
        let carried = self.carried.as_ref();
        carried.is_some_and(|c| c.undone.contains(hash))
    }

    /// Whom an entry of a side of an earlier split had unbanned, let in again or
    /// given a role back, though they are without it here, as only what had
    /// taken it counts: another side carried that alone. By each such entry of
    /// all that `log`, this one's own entries, carries of those.
    pub fn given_before(&self, log: &[Signed]) -> Vec<(Signed, Given)> {
        let taken = self.carried.as_ref().map(|carried| &carried.taken);
        let split = self.failed_over_at.unwrap_or(0);
        if taken.is_none_or(Taken::nobody) {
            return Vec::new();
        }
        let open = |signed: &Signed| {
            let entry = pb::CommunityEntry::decode(signed.body.as_slice()).ok()?;
            Some((entry.sequence, entry))
        };
        // The latest split's own side goes by its order.
        let mut left: Vec<(Signed, bool)> = Vec::new();
        for (sequence, entry) in log.iter().filter_map(open) {
            if let Some(PbChange::LostBranch(part)) = entry.change {
                let parts = part.entries.into_iter();
                left.extend(parts.map(|one| (one, sequence < split)));
            }
        }
        let (mut before, mut gives) = (HashMap::new(), Vec::new());
        while let Some((signed, earlier)) = left.pop() {
            let Some((_, entry)) = open(&signed) else {
                continue;
            };
            let Some(change) = entry.change else { continue };
            if let PbChange::LostBranch(part) = change {
                left.extend(part.entries.into_iter().map(|one| (one, true)));
                continue;
            }
            let previous: Option<Hash> = entry.previous_hash.try_into().ok();
            let author = PublicKey::from_bytes(&entry.author).ok();
            let (Some(previous), Some(author), true) = (previous, author, earlier) else {
                continue;
            };
            let hash = entry_hash(&signed);
            if before.insert(hash, previous).is_none()
                && let Some(given) = self.lacks_given(&change, &author)
            {
                gives.push((hash, given, signed));
            }
        }
        // Of each, what of those that took it was undone there.
        let mut undone = BTreeMap::<Lacks, Takers>::new();
        let each = |given: &Given| -> Vec<Lacks> {
            match given {
                Given::Unban(who) => vec![(*who, Lack::Unbanned)],
                Given::Join(who) => vec![(*who, Lack::Here)],
                Given::Roles(who, roles) => {
                    let roles = roles.iter();
                    roles.map(|role| (*who, Lack::Role(*role))).collect()
                }
            }
        };
        for (hash, given, _) in &gives {
            let mut at = *hash;
            while let Some(previous) = before.get(&at) {
                at = *previous;
                for lacks in each(given) {
                    if self.took(&lacks).is_some_and(|by| by.contains(&at)) {
                        undone.entry(lacks).or_default().insert(at);
                    }
                }
            }
        }
        let all = |lacks: &Lacks| undone.get(lacks) == self.took(lacks);
        let gives = gives.into_iter().filter_map(|(_, given, signed)| {
            let given = match given {
                Given::Roles(who, mut roles) => {
                    roles.retain(|role| all(&(who, Lack::Role(*role))));
                    (!roles.is_empty()).then_some(Given::Roles(who, roles))
                }
                given => each(&given).iter().all(all).then_some(given),
            };
            Some((signed, given?))
        });
        gives.collect()
    }

    /// The entries carried here that took it from them.
    fn took(&self, (who, what): &Lacks) -> Option<&Takers> {
        let taken = &self.carried.as_ref()?.taken;
        match what {
            Lack::Here => taken.members.get(who).map(|out| &out.by),
            Lack::Unbanned => taken.bans.get(who),
            Lack::Role(role) => taken.roles.get(&(*who, *role)),
        }
    }

    /// What of what `change`, by `author` on a side of an earlier split, gave to
    /// somebody they lack here only as another entry of such a side took it.
    pub fn lacks_given(&self, change: &PbChange, author: &PublicKey) -> Option<Given> {
        let who = if matches!(change, PbChange::Join(_)) {
            *author
        } else {
            whom(change)?
        };
        let keys = self.keys_known(&who);
        let banned = keys.iter().find(|key| self.bans.contains_key(*key));
        let here = keys.iter().find(|key| self.members.contains_key(*key));
        match change {
            PbChange::Unban(_) => {
                let mut keys = keys.iter();
                let key = keys.find(|key| self.took(&(**key, Lack::Unbanned)).is_some())?;
                Some(Given::Unban(*key))
            }
            // Whom nobody unbanned doesn't come in.
            PbChange::Join(_) if banned.is_none() && here.is_none() => {
                let mut keys = keys.iter();
                let key = keys.find(|key| self.took(&(**key, Lack::Here)).is_some())?;
                Some(Given::Join(*key))
            }
            PbChange::SetMemberRoles(c) => {
                let who = here?;
                let gone = |role: &Id| self.took(&(*who, Lack::Role(*role))).is_some();
                let roles: BTreeSet<Id> = c.roles.iter().copied().filter(gone).collect();
                (!roles.is_empty()).then_some(Given::Roles(*who, roles))
            }
            _ => None,
        }
    }

    /// Whether `lost`, an entry of a side carried here, was left out of it: it
    /// didn't fit in on that side itself.
    pub fn left_out(&self, lost: &Signed) -> bool {
        let carried = self.carried.as_ref();
        carried.is_some_and(|c| c.left_out.contains(&entry_hash(lost)))
    }

    fn note_passed(&mut self, hash: Hash, by: PublicKey, rights: Rights) {
        if rights.is_empty() {
            return;
        }
        let passed = Arc::make_mut(&mut self.passed);
        passed.insert(hash, (by, rights));
        if passed.len() > PASSED_KEPT {
            // Nobody has others' forgotten by much of their own.
            let mut times = BTreeMap::<PublicKey, usize>::new();
            for (by, _) in passed.values() {
                *times.entry(*by).or_default() += 1;
            }
            let most = times.into_iter().max_by_key(|(_, n)| *n);
            let of = |(_, (by, _)): &(&Hash, &(PublicKey, Rights))| {
                most.is_some_and(|(most, _)| *by == most)
            };
            let one = passed.iter().find(of).map(|(hash, _)| *hash);
            one.map(|hash| passed.remove(&hash));
        }
    }

    /// What of `lost_side`, the losing side of the latest failover's split or
    /// its end, is yet to be carried here; empty where nothing is, or no
    /// failover split this log.
    pub fn left_to_carry<'a>(&self, lost_side: &'a [Signed]) -> &'a [Signed] {
        if self.failover_base.is_none() {
            return &[];
        }
        let Some(carried) = &self.carried else {
            return lost_side;
        };
        let hashes: Vec<Hash> = lost_side.iter().map(entry_hash).collect();
        if hashes.iter().all(|hash| carried.counted.contains(hash)) {
            return &[];
        }
        let end = hashes.iter().rposition(|hash| carried.has_end(hash));
        let from = end.map_or(0, |at| at + 1);
        &lost_side[from..]
    }

    /// This state with what `lost_side`, the losing side of the latest
    /// failover's split (its entries after the split, as its old hub stored
    /// them), takes away beyond what was carried already: the access a hub
    /// holds members to until a member carries the rest. `None` when nothing
    /// is left to carry. Refused as a `LostBranch` carrying the rest would be.
    pub fn narrowed_by_lost(&self, lost_side: &[Signed]) -> Result<Option<Community>, EntryError> {
        let rest = self.left_to_carry(lost_side);
        if rest.is_empty() {
            return Ok(None);
        }
        let mut held = self.clone();
        held.carry_lost(rest, self.head_time, &self.owner)?;
        Ok(Some(held))
    }

    /// Which of `entries`, a part of the losing side carried here at `time`,
    /// don't count though they would change something: whoever made them may
    /// not do that here, or they would remove somebody let in again since.
    /// With those that such an entry had carried itself; none where the log
    /// doesn't take it.
    pub fn passed_over(&self, entries: &[Signed], time: u64) -> Vec<Signed> {
        let carried = self.clone().carry_lost(entries, time, &self.owner);
        carried.unwrap_or_default()
    }

    /// Who has `key`, or had it on either side of the latest splits, by the key
    /// they have here if they are a member.
    pub fn now_known_as(&self, key: &PublicKey) -> PublicKey {
        let mut keys = self.keys_known(key).into_iter();
        keys.find(|key| self.members.contains_key(key))
            .unwrap_or(*key)
    }

    /// Whether `lost`, which removes somebody, doesn't count as they were let
    /// in again here since.
    pub fn outweighed(&self, lost: &PbChange) -> bool {
        let (member, ban) = match lost {
            PbChange::Kick(k) => (&k.member, false),
            PbChange::Ban(b) => (&b.member, true),
            _ => return false,
        };
        PublicKey::from_bytes(member).is_ok_and(|who| {
            let keys = self.keys_known(&who);
            if ban {
                self.unbanned_since(&keys)
            } else {
                let mut here = keys.iter().filter(|key| self.is_member(key)).peekable();
                here.peek().is_some() && here.all(|key| self.let_in_since(key, &keys))
            }
        })
    }

    /// Whether the one who has `keys` is here and was unbanned since the latest
    /// failover.
    fn unbanned_since(&self, keys: &[PublicKey]) -> bool {
        keys.iter().any(|key| self.is_member(key))
            && keys.iter().any(|key| self.unbanned.contains(key))
    }

    /// Whether the one who has `keys` is here by `key`, and was let in by it
    /// since the latest failover after others had removed them here, by
    /// whichever key.
    fn let_in_since(&self, key: &PublicKey, keys: &[PublicKey]) -> bool {
        let Some(joined) = self.members.get(key).map(|m| m.joined_sequence) else {
            return false;
        };
        let split = self.failed_over_at.unwrap_or(u64::MAX);
        let removed = keys.iter().filter_map(|key| self.gone.get(key));
        let mut removed = removed.map(|gone| gone.removed_at).filter(|at| *at > split);
        self.let_in_again.contains(&joined) || removed.any(|at| joined > at)
    }

    /// What the entry with `hash`, whose `change` was passed over, would have
    /// taken of rights and is still there: the change that takes that and
    /// nothing else.
    pub fn still_takes(&self, hash: &Hash, change: &PbChange) -> Option<PbChange> {
        let (_, rights) = self.passed.get(hash)?;
        let edits = |role: Id| {
            let now = self.roles.get(&role)?.permissions;
            let less = rights.roles.get(&role)?;
            Some(PbChange::EditRole(pb::EditRole {
                role,
                permissions: Some(now.minus(*less).0),
                ..Default::default()
            }))
        };
        match change {
            PbChange::EditRole(r) => edits(r.role),
            PbChange::DeleteRole(r) => {
                let now = self.roles.get(&r.role)?.permissions;
                let less = rights.roles.get(&r.role).copied();
                let less = less.unwrap_or(Permissions::NONE);
                let had = |who: &PublicKey| {
                    let roles = rights.members.get(who);
                    roles.is_some_and(|roles| roles.contains(&r.role))
                };
                let mut holders = { self.members.iter() }
                    .filter(|(_, m)| m.roles.contains(&r.role))
                    .map(|(who, _)| who);
                // Nobody was given it since, nor it anything.
                if now.minus(less).is_empty() && holders.all(had) {
                    Some(change.clone())
                } else {
                    edits(r.role)
                }
            }
            PbChange::SetMemberRoles(_) => {
                let (who, less) = rights.members.first_key_value()?;
                let now = &self.members.get(who)?.roles;
                Some(PbChange::SetMemberRoles(pb::SetMemberRoles {
                    member: who.to_vec(),
                    roles: now.difference(less).copied().collect(),
                }))
            }
            PbChange::SetOverwrite(o) => {
                use pb::set_overwrite::{Subject as Whose, Target};
                let of = match o.target.as_ref()? {
                    Target::Channel(id) => Place::Channel(*id),
                    Target::Category(id) => Place::Category(*id),
                };
                // Channels that take their category's lose it as well.
                let mut all = rights.overwrites.iter();
                let ((place, subject), less) = { all.clone() }
                    .find(|((place, _), _)| *place == of)
                    .or_else(|| all.next())?;
                let now = self.in_force_at(*place)?.get(subject).copied();
                let now = now.unwrap_or_default();
                let deny = now.deny.union(less.deny);
                Some(PbChange::SetOverwrite(pb::SetOverwrite {
                    target: Some(match place {
                        Place::Channel(id) => Target::Channel(*id),
                        Place::Category(id) => Target::Category(*id),
                    }),
                    subject: Some(match subject {
                        Subject::Role(id) => Whose::Role(*id),
                        Subject::Member(who) => Whose::Member(who.to_vec()),
                    }),
                    allow: now.allow.minus(less.allow).minus(deny).0,
                    deny: deny.0,
                }))
            }
            _ => None,
        }
    }

    /// Until when `who`, here or gone, is timed out: somebody gone doesn't
    /// join again before.
    fn timeout_of(&self, who: &PublicKey) -> Option<u64> {
        let here = self.members.get(who).map(|m| m.timeout_until);
        here.or_else(|| self.gone.get(who).map(|g| g.timeout_until))
    }

    fn set_timeout(&mut self, who: &PublicKey, until: u64) {
        if let Some(member) = self.members.get_mut(who) {
            member.timeout_until = until;
        } else if let Some(gone) = self.gone.get_mut(who) {
            gone.timeout_until = until;
        }
    }

    /// Somebody came back by the invite that `change` names, if by one.
    fn uses_invite(&mut self, change: &PbChange) {
        if let PbChange::Join(join) = change
            && let Ok(Some(hash)) = invite_named(join)
            && let Some(invite) = self.invites.get_mut(&hash)
        {
            invite.uses += 1;
        }
    }

    /// Whether `author` may make here the `change` they made on another
    /// branch, whose state was `before`. What members take of themselves,
    /// leaving or removing a device, is theirs always.
    fn may_here(
        &self,
        before: &Community,
        author: &PublicKey,
        change: &PbChange,
        time: u64,
    ) -> bool {
        match change {
            PbChange::Leave(_) | PbChange::UpdateIdentity(_) | PbChange::RotateIdentity(_) => true,
            // By whoever let them in there.
            PbChange::Join(join) => match invite_named(join) {
                Ok(Some(hash)) => {
                    let ended = self.invites.get(&hash).is_some_and(|i| {
                        i.revoked
                            || (i.expires_at != 0 && time > i.expires_at)
                            || (i.max_uses != 0 && i.uses >= i.max_uses)
                    });
                    let lets_in = |by: &PublicKey| {
                        let may = self.base_permissions(by);
                        may.contains(Permissions::CREATE_INVITE) && !self.held_back(by, time)
                    };
                    let invite = before.invites.get(&hash).filter(|_| !ended);
                    invite.is_some_and(|i| self.all_here(&i.creator, before).iter().any(lets_in))
                }
                _ => self.join_policy == JoinPolicy::Open,
            },
            _ => {
                // By any key they are here by, and as to each key of whom it is
                // about.
                let of = whom(change).map(|who| self.all_here(&who, before));
                self.all_here(author, before).iter().any(|author| {
                    let knows = self.knowing(before, author);
                    let Some(keys) = &of else {
                        return knows.takes_from(author, change, time);
                    };
                    keys.iter().all(|key| {
                        let (state, change) = knows.lacking(before, change, *key);
                        state.takes_from(author, &change, time)
                    })
                })
            }
        }
    }

    /// `change`, made where the state was `before`, as it would be made here of
    /// whoever has `key`, and the state to judge it by: where it would change
    /// nothing, with what it took there, and without what it gave.
    fn lacking(
        &self,
        before: &Community,
        change: &PbChange,
        key: PublicKey,
    ) -> (Cow<'_, Community>, PbChange) {
        let mut state = Cow::Borrowed(self);
        let was = whom(change).and_then(|who| before.members.get(&who));
        let mut change = about(change, |_| key);
        if matches!(change, PbChange::Unban(_)) && !self.bans.contains_key(&key) {
            state.to_mut().bans.insert(key, String::new());
            return (state, change);
        }
        let (Some(was), Some(here)) = (was, self.members.get(&key)) else {
            return (state, change);
        };
        let mut had = here.clone();
        match &mut change {
            PbChange::SetMemberRoles(c) => {
                // Not what they have no more.
                (c.roles).retain(|role| here.roles.contains(role) || !was.roles.contains(role));
                let now: BTreeSet<Id> = c.roles.iter().copied().collect();
                if here.roles == now {
                    had.roles.retain(|role| was.roles.contains(role));
                    let known = was
                        .roles
                        .iter()
                        .filter(|role| self.roles.contains_key(*role));
                    had.roles.extend(known);
                }
            }
            PbChange::Timeout(c) if c.until == here.timeout_until => {
                had.timeout_until = was.timeout_until;
            }
            _ => return (state, change),
        }
        state.to_mut().members.insert(key, had);
        (state, change)
    }

    /// Every key of whoever has `key`, here or on a side carried here, that one
    /// first.
    pub(super) fn keys_known(&self, key: &PublicKey) -> Vec<PublicKey> {
        keys_in(*key, &[&self.renamed, &self.elsewhere])
    }

    /// The same, or in `other`.
    pub(super) fn keys_of(&self, key: &PublicKey, other: &Community) -> Vec<PublicKey> {
        let names = [
            &self.renamed,
            &self.elsewhere,
            &other.renamed,
            &other.elsewhere,
        ];
        keys_in(*key, &names)
    }

    /// Who changed keys in `other`; whoever is banned is so by each, and whom
    /// a side took something by one key it takes by the others now known too. By
    /// one they are here by, only where whoever removed them may remove that
    /// one: the removals passed over for it.
    fn learn_keys_of(
        &mut self,
        other: &Community,
        carried: &mut Carried,
        time: u64,
    ) -> Vec<Signed> {
        let mut passed_over = Vec::new();
        let Carried {
            taken,
            open,
            removals,
            ..
        } = carried;
        for names in [&other.renamed, &other.elsewhere] {
            for (key, more) in &names.links {
                let links = self.elsewhere.links.entry(*key).or_default();
                links.extend(more);
            }
        }
        for key in self.bans.keys().copied().collect::<Vec<_>>() {
            for more in self.keys_known(&key) {
                if self.bans_key_too(&key, more)
                    && let Some(by) = taken.bans.get(&key).cloned()
                {
                    taken.bans.insert(more, by);
                }
            }
        }
        for (who, out) in taken.members.clone() {
            let keys = self.keys_known(&who);
            let banned = taken.bans.get(&who).cloned();
            for key in keys.clone() {
                let stays = match banned {
                    Some(_) => self.unbanned_since(&keys),
                    None => self.let_in_since(&key, &keys),
                };
                if stays || !self.is_member(&key) || (key == self.owner && !self.is_conversation())
                {
                    continue;
                }
                let (mut by, mut passed) = (out.by.clone(), Vec::new());
                by.retain(|hash| {
                    let removal = removals.get(hash);
                    let may = removal.is_none_or(|of| self.may_remove(of, &key, other, time));
                    passed.extend(removal.filter(|_| !may).map(|of| (*hash, of)));
                    may
                });
                for (hash, of) in passed {
                    let way = open_entry(of).ok().and_then(|(entry, author)| {
                        let change = entry.change?;
                        way(&change, &author)
                    });
                    // Said once.
                    if way.is_some_and(|way| open.insert(hash, way).is_none()) {
                        passed_over.push((**of).clone());
                    }
                }
                if by.is_empty() {
                    continue;
                }
                let mut step = Step {
                    taken: &mut *taken,
                    by: Hash::default(),
                    side: &BTreeSet::new(),
                    by_others: { self.gone.get(&who) }.is_some_and(|gone| gone.removed_at != 0),
                    notes: false,
                };
                self.take_out(&key, time, &mut Some(&mut step));
                if let Some(also) = taken.members.get_mut(&key) {
                    also.by = by.clone();
                }
                let bans = banned.iter().flatten().filter(|hash| by.contains(*hash));
                let bans: Takers = bans.copied().collect();
                if !bans.is_empty() && self.bans_key_too(&who, key) {
                    taken.bans.insert(key, bans);
                }
            }
        }
        for (who, timed) in taken.timeouts.clone() {
            let until = timed.until();
            for key in self.keys_known(&who) {
                if let Some(here) = self.timeout_of(&key).filter(|here| *here < until)
                    && !taken.timeouts.contains_key(&key)
                    && !self.retired.contains(&key)
                {
                    self.set_timeout(&key, until);
                    let by = timed.by.clone();
                    taken.timeouts.insert(key, TimedOut { before: here, by });
                }
            }
        }
        passed_over
    }

    /// Whether whoever made `removal` on the side that came to `other` may
    /// remove the member with `key` here.
    fn may_remove(&self, removal: &Signed, key: &PublicKey, other: &Community, time: u64) -> bool {
        let Ok((entry, author)) = open_entry(removal) else {
            return false;
        };
        let Some(change) = entry.change.map(|change| about(&change, |_| *key)) else {
            return false;
        };
        let mut authors = self.all_here(&author, other).into_iter();
        authors.any(|author| {
            self.knowing(other, &author)
                .takes_from(&author, &change, time)
        })
    }

    /// Bans the holder of `key`, who is banned, by `more` as well. False where
    /// they are so already, or somebody is here by it.
    pub(super) fn bans_key_too(&mut self, key: &PublicKey, more: PublicKey) -> bool {
        let here = self.members.contains_key(&more) || more == self.owner;
        let Some(reason) = self.bans.get(key).filter(|_| !here) else {
            return false;
        };
        if self.bans.contains_key(&more) {
            return false;
        }
        self.bans.insert(more, reason.clone());
        if let Some(sealed) = self.sealed_ban_reasons.get(key) {
            self.sealed_ban_reasons.insert(more, sealed.clone());
        }
        true
    }

    /// The key by which this state knows the member of `other` with `key`:
    /// they may have changed it on either side alone.
    fn known_as(&self, key: &PublicKey, other: &Community) -> PublicKey {
        if self.members.contains_key(key) {
            return *key;
        }
        let mut keys = self.keys_of(key, other).into_iter();
        keys.find(|key| self.members.contains_key(key))
            .unwrap_or(*key)
    }

    /// Every key by which they are a member here, or else that one.
    fn all_here(&self, key: &PublicKey, other: &Community) -> Vec<PublicKey> {
        let mut keys = self.keys_of(key, other);
        keys.retain(|key| self.members.contains_key(key));
        if keys.is_empty() {
            keys.push(*key);
        }
        keys
    }

    /// The same with those by which they are out here.
    fn all_here_or_out(&self, key: &PublicKey, other: &Community, taken: &Taken) -> Vec<PublicKey> {
        let mut keys = self.keys_of(key, other);
        keys.retain(|key| {
            self.members.contains_key(key)
                || taken.members.contains_key(key)
                || self.gone.contains_key(key) && !self.retired.contains(key)
        });
        if keys.is_empty() {
            keys.push(*key);
        }
        keys
    }

    /// `change`, made on a side carried here, about whom it is by now.
    pub fn as_now(&self, change: &PbChange) -> PbChange {
        about(change, |who| self.now_known_as(who))
    }

    /// This state with the roles and members of `other` that it lacks, for a
    /// change by `author` that names one to be judged by its author's rights
    /// here: none of these roles is anybody's here, and those members hold
    /// none, but for one known here by another key. Never `author`, who may do
    /// nothing here once they are gone.
    fn knowing(&self, other: &Community, author: &PublicKey) -> Cow<'_, Community> {
        let role = |id: &Id| self.roles.contains_key(id);
        let member = |key: &PublicKey| key == author || self.members.contains_key(key);
        if other.roles.keys().all(role) && other.members.keys().all(member) {
            return Cow::Borrowed(self);
        }
        let mut knows = self.clone();
        let mut below = EVERYONE;
        for id in &other.role_order {
            if let Some(lacking) = other.roles.get(id).filter(|_| !role(id)) {
                let at = knows.role_rank(below).map_or(1, |at| at + 1);
                knows.role_order.insert(at, *id);
                knows.roles.insert(*id, lacking.clone());
            }
            below = *id;
        }
        for (key, lacking) in other.members.iter().filter(|&(key, _)| !member(key)) {
            let mut lacking = lacking.clone();
            let known = self.members.get(&self.known_as(key, other));
            lacking.roles = known.map_or_else(BTreeSet::new, |m| m.roles.clone());
            knows.members.insert(*key, lacking);
        }
        Cow::Owned(knows)
    }

    /// Drops the state of the split before, for one of a split that is itself
    /// behind another: nothing tells any more what came of what a side there
    /// carried, so entries that don't fit in after that are left out alone.
    pub(super) fn forget_split(&mut self) {
        self.forgot_split |= self.failover_base.take().is_some();
        self.carried = None;
    }

    /// Leaves the entry of `signed` out: only the head moves on.
    fn moves_past(&mut self, signed: &Signed) -> Result<Hash, EntryError> {
        let (entry, _) = open_entry(signed)?;
        let expected = self.head_sequence + 1;
        if entry.sequence != expected {
            return Err(EntryError::WrongSequence { expected });
        }
        if entry.previous_hash != self.head_hash {
            return Err(EntryError::WrongPrevious);
        }
        if entry.created_at < self.head_time {
            return Err(EntryError::TimeWentBackwards);
        }
        self.head_sequence = entry.sequence;
        self.head_hash = entry_hash(signed);
        self.head_time = entry.created_at;
        Ok(self.head_hash)
    }

    /// Whether anyone may do more or less in `then`, this state after a step of
    /// another branch at `time`, than here.
    fn access_differs(&self, then: &Community, time: u64) -> bool {
        let members = self.members.iter().any(|(key, was)| {
            then.members.get(key).is_none_or(|now| {
                now.roles != was.roles
                    || now.timeout_until.max(time) != was.timeout_until.max(time)
                    || now.identity.document().version != was.identity.document().version
            })
        });
        members
            || self.members.len() != then.members.len()
            || self.gone.iter().any(|(who, was)| {
                let now = then.gone.get(who).map(|now| now.timeout_until);
                now.is_some_and(|now| now.max(time) != was.timeout_until.max(time))
            })
            || !self.bans.keys().eq(then.bans.keys())
            || self.offered_to != then.offered_to
            || self.roles.iter().any(|(id, was)| {
                let now = then.roles.get(id);
                now.is_none_or(|now| now.permissions != was.permissions)
            })
            || self.channels.iter().any(|(id, was)| {
                let now = then.channels.get(id);
                now.is_none_or(|now| now.overwrites != was.overwrites || now.synced != was.synced)
            })
            || self.categories.iter().any(|(id, was)| {
                let now = then.categories.get(id);
                now.is_none_or(|now| now.overwrites != was.overwrites)
            })
    }

    /// Takes the names keys that a step of another branch named, which seal
    /// the ban reasons taken from there. An order used there serves for no
    /// offer here.
    fn names_keys_of(&mut self, before: &Community, after: &Community) {
        for (check, step) in &after.names_steps {
            if !before.names_steps.contains_key(check) && self.names_key(check).is_none() {
                self.keep_step(step.id, step.by, step.older.clone(), step.at);
            }
        }
        self.offer_changed = self.offer_changed.max(after.offer_changed);
    }

    /// Takes here what one step of another branch, from `before` to `after`,
    /// took away: members gone (and bans), timeouts, permissions taken from
    /// roles, overwrites and members, removed devices. What it gave is given
    /// here only as far as `step` gives it back, which keeps account of both;
    /// without one, all of it is. A member or role this branch no longer has is
    /// left alone. False where it left out somebody let in again here.
    pub(super) fn go_along(
        &mut self,
        before: &Community,
        after: &Community,
        time: u64,
        mut step: Option<&mut Step>,
    ) -> bool {
        let mut whole = true;
        // An offer taken back there, or that ended there, ends here too; one
        // made there isn't taken, nor is its being accepted.
        if self.offered_to == before.offered_to
            && after.offered_to != before.offered_to
            && after.taken_over_at == before.taken_over_at
        {
            self.offered_to = None;
        }
        let carries = step.is_some();
        // Those banned there: whom that puts out here, and whom not.
        let (mut banned, mut spared) = (BTreeSet::new(), BTreeSet::new());
        for (key, reason) in &after.bans {
            if before.bans.contains_key(key) || (!carries && self.bans.contains_key(key)) {
                continue;
            }
            if carries && after.retired.contains(key) {
                // Of nobody there. Who has it here goes by their own ban, if
                // any, which names this one too.
                continue;
            }
            let known = self.known_as(key, after);
            if carries && self.unbanned_since(&self.keys_of(key, after)) {
                whole = false;
                spared.insert(known);
                continue;
            }
            let keys = if carries {
                self.keys_of(key, after)
            } else {
                vec![*key]
            };
            if keys.contains(&self.owner) && !self.is_conversation() {
                continue;
            }
            for of in keys {
                if self.bans.contains_key(&of) {
                    if let Some(step) = &mut step
                        && let Some(takers) = step.taken.bans.get_mut(&of)
                    {
                        step.notes |= takers.insert(step.by);
                    }
                    continue;
                }
                self.bans.insert(of, reason.clone());
                if let Some(sealed) = after.sealed_ban_reasons.get(key) {
                    self.sealed_ban_reasons.insert(of, sealed.clone());
                }
                if let Some(step) = &mut step {
                    step.taken.bans.insert(of, [step.by].into());
                }
            }
            banned.insert(known);
            // Out there already, and a member here.
            if carries && !before.members.contains_key(key) {
                for key in self.all_here(key, after) {
                    self.take_out(&key, time, &mut step);
                }
            }
        }
        for key in before.bans.keys().filter(|k| !after.bans.contains_key(*k)) {
            let Some(step) = &mut step else {
                self.lift_ban(key);
                continue;
            };
            let keys = self.keys_of(key, after);
            if keys.iter().any(|key| after.bans.contains_key(key)) {
                continue;
            }
            for key in keys {
                let Some(takers) = step.taken.bans.get_mut(&key) else {
                    continue;
                };
                let some = takers.len();
                if undone(takers, step.side) {
                    step.taken.bans.remove(&key);
                    self.lift_ban(&key);
                } else if takers.len() < some {
                    (step.notes, whole) = (true, false);
                }
            }
        }
        let denying: BTreeSet<Id> = self.denying_roles();
        for (key, was) in &before.members {
            let all = match &step {
                Some(step) => self.all_here_or_out(key, after, &*step.taken),
                None => vec![self.known_as(key, before)],
            };
            let person = self.known_as(key, after);
            let keys = self.keys_of(key, after);
            for known in all {
                let let_in = carries && self.let_in_since(&known, &keys);
                let Some(now) = after.members.get(key) else {
                    if after.retired.contains(key) {
                        // Rotated to another key there: the member stays here
                        // under the old one until their devices rotate again.
                        continue;
                    }
                    if known == self.owner && !self.is_conversation() {
                        // Owner here but not there, as only one side holds a
                        // handover. That gave someone more, so it isn't taken
                        // here, and a community keeps its owner, who couldn't
                        // leave or be removed here.
                        continue;
                    }
                    if carries && !banned.contains(&person) && (let_in || spared.contains(&person))
                    {
                        whole = false;
                        continue;
                    }
                    self.take_out(&known, time, &mut step);
                    if let Some(step) = &mut step {
                        // With all they held there: what was given back before
                        // that isn't theirs again.
                        for role in &was.roles {
                            step.takes_role_too(known, *role);
                        }
                    }
                    continue;
                };
                if !carries && !self.is_member(&known) {
                    continue;
                }
                let here = self.timeout_of(&known).unwrap_or_default();
                if now.timeout_until != was.timeout_until {
                    let longer = now.timeout_until > was.timeout_until;
                    let until = match &mut step {
                        Some(step) if longer => {
                            Some(step.times_out(known, here, now.timeout_until))
                        }
                        Some(step) => step.ends_timeout(known, now.timeout_until),
                        None if longer => Some(here.max(now.timeout_until)),
                        None => Some(now.timeout_until),
                    };
                    if let Some(until) = until {
                        self.set_timeout(&known, until);
                    }
                }
                let Some(here) = self.members.get_mut(&known) else {
                    if let Some(step) = &mut step {
                        // Out here: without it, should they come back.
                        for role in was.roles.difference(&now.roles) {
                            let out = step.taken.members.get_mut(&known);
                            if !denying.contains(role)
                                && out.is_some_and(|out| out.member.roles.remove(role))
                            {
                                step.taken.roles.entry((known, *role)).or_default();
                            }
                            step.takes_role_too(known, *role);
                        }
                    }
                    continue;
                };
                for role in was.roles.difference(&now.roles) {
                    if !here.roles.contains(role) {
                        if let Some(step) = &mut step {
                            step.takes_role_too(known, *role);
                        }
                        continue;
                    }
                    // A role that denies is kept, since losing it would widen.
                    let keeps = denying.contains(role);
                    if !keeps {
                        here.roles.remove(role);
                    }
                    if let Some(step) = &mut step {
                        let taken = &mut *step.taken;
                        let all = if keeps {
                            &mut taken.kept
                        } else {
                            &mut taken.roles
                        };
                        all.entry((known, *role)).or_default().insert(step.by);
                        step.notes |= keeps;
                    }
                }
                for role in now.roles.difference(&was.roles) {
                    let given = (step.as_mut()).is_none_or(|step| step.gives_role(known, *role));
                    if given && self.roles.contains_key(role) {
                        here.roles.insert(*role);
                    }
                }
                if now.identity.current_key() == here.identity.current_key()
                    && now.identity.document().version > here.identity.document().version
                {
                    here.identity = now.identity.clone();
                }
            }
        }
        for (key, now) in &after.members {
            if before.members.contains_key(key) {
                continue;
            }
            let Some(step) = &mut step else {
                if !self.members.contains_key(key)
                    && !self.bans.contains_key(key)
                    && !self.retired.contains(key)
                    && !self.disputed.contains_key(key)
                {
                    self.members.insert(*key, now.clone());
                    self.gone.remove(key);
                    self.names_key_due = true;
                }
                continue;
            };
            let keys = self.keys_of(key, after);
            let stays_as_is = |key: &PublicKey| {
                // Who only changed keys there didn't come back.
                before.members.contains_key(key)
                    || self.members.contains_key(key)
                    || self.bans.contains_key(key)
                    || self.disputed.contains_key(key)
            };
            let there = before.gone.get(key).map_or(0, |gone| gone.timeout_until);
            let changed = keys.iter().any(|key| before.members.contains_key(key));
            if keys.iter().any(stays_as_is) {
                // Nobody timed out comes in: none before it lasts.
                for who in keys.iter().filter(|_| !changed && there <= time) {
                    if let Some(until) = step.ends_timeout(*who, now.timeout_until) {
                        self.set_timeout(who, until);
                    }
                }
                continue;
            }
            let limit = self.member_limit();
            let all_out: Vec<_> = { keys.iter().copied() }
                .filter(|key| step.taken.members.contains_key(key))
                .collect();
            for who in all_out {
                let Some(out) = step.taken.members.get_mut(&who) else {
                    continue;
                };
                if out.by.is_disjoint(step.side) {
                    continue;
                }
                let full = self.members.len() >= limit;
                if full && out.by.is_subset(step.side) {
                    whole = false;
                    continue;
                }
                let took = out.by.clone();
                if !undone(&mut out.by, step.side) {
                    // Also out by what this side doesn't hold.
                    (step.notes, whole) = (true, false);
                    continue;
                }
                let mut back = out.member.clone();
                step.taken.members.remove(&who);
                // As they were let in there: with none of what they held, which
                // whatever put them out took.
                back.roles.retain(|role| {
                    let denies = denying.contains(role);
                    let lost = !now.roles.contains(role);
                    if lost {
                        let all = if denies {
                            &mut step.taken.kept
                        } else {
                            &mut step.taken.roles
                        };
                        all.entry((who, *role)).or_default().extend(&took);
                    }
                    denies || !lost
                });
                // A time-out there was over, or lifted, before they came in. One
                // that goes on whatever a side made up says stays.
                let mut until = self.timeout_of(&who).unwrap_or(back.timeout_until);
                if there <= time
                    && let Some(ended) = step.ends_timeout(who, 0)
                {
                    until = ended;
                }
                if now.timeout_until > until {
                    until = step.times_out(who, until, now.timeout_until);
                }
                back.timeout_until = until;
                if now.identity.current_key() == back.identity.current_key()
                    && now.identity.document().version > back.identity.document().version
                {
                    back.identity = now.identity.clone();
                }
                self.members.insert(who, back);
                self.gone.remove(&who);
                self.names_key_due = true;
            }
        }
        for id in before.roles.keys().chain(after.roles.keys()) {
            let of = |c: &Community| c.roles.get(id).map_or(Permissions::NONE, |r| r.permissions);
            let (was, now) = (of(before), of(after));
            let Some(here) = self.roles.get_mut(id).filter(|_| was != now) else {
                continue;
            };
            let less = both(was.minus(now), here.permissions);
            let mut more = now.minus(was);
            if let Some(step) = &mut step {
                more = step.gives(*id, more);
                let all = less.union(step.takes_too(*id, was.minus(now)));
                if !all.is_empty() {
                    step.taken.permissions.insert((*id, step.by), all);
                }
            }
            here.permissions = here.permissions.minus(less).union(more);
        }
        let none = BTreeMap::new();
        for (id, now) in &after.channels {
            // One that takes its category's goes with that.
            let Some(was) = before.channels.get(id).filter(|_| !now.synced) else {
                continue;
            };
            let was = before.overwrites_of(was);
            let was = self.subjects_here(was, before, carries);
            let now = self.subjects_here(&now.overwrites, after, carries);
            self.overwritten(Place::Channel(*id), &was, &now, &mut step);
        }
        for (id, now) in &after.categories {
            let was = before.categories.get(id).map_or(&none, |c| &c.overwrites);
            if before.categories.contains_key(id) {
                let was = self.subjects_here(was, before, carries);
                let now = self.subjects_here(&now.overwrites, after, carries);
                self.overwritten(Place::Category(*id), &was, &now, &mut step);
            }
        }
        if let Some(Step { taken, .. }) = step {
            self.take_kept(taken);
        }
        whole
    }

    /// Takes from their members the roles that `taken` kept as they denied
    /// something, where they no longer do. Whether anybody lost one.
    fn take_kept(&mut self, taken: &mut Taken) -> bool {
        // Asked after every entry of a log that carries a side.
        if taken.kept.is_empty() {
            return false;
        }
        let denying = self.denying_roles();
        let mut lost = false;
        taken.kept.retain(|(who, role), takers| {
            let kept = denying.contains(role);
            if !kept && let Some(member) = self.members.get_mut(who) {
                lost |= member.roles.remove(role);
                taken.roles.insert((*who, *role), takers.clone());
            }
            kept
        });
        lost
    }

    /// The overwrites `all` in `other`, each by all whom it is about here.
    fn subjects_here(
        &self,
        all: &BTreeMap<Subject, Overwrite>,
        other: &Community,
        carries: bool,
    ) -> BTreeMap<Subject, Overwrite> {
        let mut here = all.clone();
        for (subject, o) in all {
            if let Subject::Member(who) = subject
                && carries
            {
                let keys = self.all_here(who, other);
                if !keys.contains(who) {
                    here.remove(subject);
                }
                for key in keys {
                    // One named itself goes by that.
                    let own = all.contains_key(&Subject::Member(key));
                    if !own {
                        here.insert(Subject::Member(key), *o);
                    }
                }
            }
        }
        here
    }

    fn lift_ban(&mut self, key: &PublicKey) {
        self.bans.remove(key);
        self.sealed_ban_reasons.remove(key);
        if let Some(gone) = self.gone.get_mut(key) {
            gone.timeout_until = 0;
        }
    }

    /// Puts `who` out at `time`, as `step` did there.
    fn take_out(&mut self, who: &PublicKey, time: u64, step: &mut Option<&mut Step>) {
        let removed = self.remove_member(who, time);
        let by_others = step.as_ref().is_none_or(|step| step.by_others);
        if by_others && self.gone.get(who).is_some_and(|gone| gone.removed_at == 0) {
            self.removed_by_others(who, self.head_sequence + 1);
        }
        if removed.is_some() && *who == self.owner {
            self.pass_ownership();
        }
        let Some(step) = step else { return };
        if let Some(member) = removed {
            let by = [step.by].into();
            step.taken.members.insert(*who, Out { by, member });
        } else if let Some(out) = step.taken.members.get_mut(who) {
            step.notes |= out.by.insert(step.by);
        }
    }

    /// The overwrites that count at `place`: its category's, where a channel
    /// takes those.
    pub(super) fn in_force_at(&self, place: Place) -> Option<&BTreeMap<Subject, Overwrite>> {
        match place {
            Place::Channel(id) => self.channels.get(&id).map(|c| self.overwrites_of(c)),
            Place::Category(id) => self.categories.get(&id).map(|c| &c.overwrites),
        }
    }

    fn overwrites_at(&self, place: Place) -> Option<&BTreeMap<Subject, Overwrite>> {
        match place {
            Place::Channel(id) => self.channels.get(&id).map(|c| &c.overwrites),
            Place::Category(id) => self.categories.get(&id).map(|c| &c.overwrites),
        }
    }

    /// [`Community::go_along`] for the overwrites of `place`, `was` before the
    /// step and `now` after it.
    fn overwritten(
        &mut self,
        place: Place,
        was: &BTreeMap<Subject, Overwrite>,
        now: &BTreeMap<Subject, Overwrite>,
        step: &mut Option<&mut Step>,
    ) {
        let subjects: BTreeSet<Subject> = was.keys().chain(now.keys()).copied().collect();
        for subject in subjects {
            let of =
                |all: &BTreeMap<Subject, Overwrite>| all.get(&subject).copied().unwrap_or_default();
            let (w, n) = (of(was), of(now));
            if w == n {
                continue;
            }
            let here = match place {
                Place::Channel(id) => self.channels.get(&id).map(|c| self.overwrites_of(c)),
                Place::Category(id) => self.categories.get(&id).map(|c| &c.overwrites),
            };
            let Some(here) = here.map(of) else {
                return;
            };
            let taking = Overwrite {
                allow: w.allow.minus(n.allow),
                deny: n.deny.minus(w.deny),
            };
            let less = Overwrite {
                allow: both(taking.allow, here.allow),
                deny: taking.deny.minus(here.deny),
            };
            let mut more = Overwrite {
                allow: n.allow.minus(w.allow),
                deny: both(w.deny.minus(n.deny), here.deny),
            };
            if let Some(step) = step {
                more = step.gives_overwrite((place, subject), more);
                let too = step.takes_overwrite_too((place, subject), taking);
                let all = Overwrite {
                    allow: less.allow.union(too.allow),
                    deny: less.deny.union(too.deny),
                };
                if all != Overwrite::default() {
                    let took = (place, subject, step.by);
                    step.taken.overwrites.insert(took, all);
                }
            }
            let deny = here.deny.minus(more.deny).union(less.deny);
            let then = Overwrite {
                allow: here.allow.minus(less.allow).union(more.allow).minus(deny),
                deny,
            };
            if then == here {
                continue;
            }
            let all = match place {
                Place::Channel(id) => {
                    let inherited = self
                        .channels
                        .get(&id)
                        .map(|c| self.overwrites_of(c).clone());
                    let channel = self.channels.get_mut(&id).expect("looked up above");
                    if channel.synced {
                        channel.overwrites = inherited.unwrap_or_default();
                        channel.synced = false;
                    }
                    &mut channel.overwrites
                }
                Place::Category(id) => {
                    &mut self
                        .categories
                        .get_mut(&id)
                        .expect("looked up above")
                        .overwrites
                }
            };
            if then == Overwrite::default() {
                all.remove(&subject);
            } else {
                all.insert(subject, then);
            }
        }
    }
}
