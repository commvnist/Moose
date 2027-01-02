//! What may be done where, and what one state allows that another doesn't.

use std::collections::{BTreeMap, BTreeSet};

use moose_crypto::keys::PublicKey;

use super::{Community, Id, Subject};
use crate::permissions::{Overwrite, Permissions};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Place {
    Channel(Id),
    Category(Id),
}

/// What of `a` is in `b` as well.
pub(super) fn both(a: Permissions, b: Permissions) -> Permissions {
    a.minus(a.minus(b))
}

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

    pub(super) fn is_empty(&self) -> bool {
        self.roles.is_empty() && self.members.is_empty() && self.overwrites.is_empty()
    }

    /// Leaves out what a later entry of the same side gave back, as `given`
    /// says by the keys known in `there`.
    pub(super) fn undo(&mut self, given: &Rights, here: &Community, there: &Community) {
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

impl Community {
    /// The overwrites that count at `place`: its category's, where a channel
    /// takes those.
    pub(super) fn in_force_at(&self, place: Place) -> Option<&BTreeMap<Subject, Overwrite>> {
        match place {
            Place::Channel(id) => self.channels.get(&id).map(|c| self.overwrites_of(c)),
            Place::Category(id) => self.categories.get(&id).map(|c| &c.overwrites),
        }
    }
}
