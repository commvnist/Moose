//! What [`gives_power`] compares: the state before an entry and after it, as far
//! as that touched it.

use super::undo::Was;
use super::*;
use crate::permissions::{RoleStands, Stands};

/// A state as it is now, or as it was before the entry that is being applied.
#[derive(Clone, Copy)]
struct View<'a> {
    now: &'a Community,
    was: Option<&'a Was>,
}

/// A channel (false) or a category (true).
type Room = (bool, Id);

impl<'a> View<'a> {
    fn at<K: Ord + Clone, V: Clone>(self, map: &'a Tracked<K, V>, key: &K) -> Option<&'a V> {
        match self.was {
            Some(_) => map.before(key),
            None => map.get(key),
        }
    }

    fn owner(self) -> PublicKey {
        self.was.map_or(self.now.owner, |was| was.owner)
    }

    fn order(self) -> &'a [Id] {
        self.was.map_or(&self.now.role_order, |was| &was.role_order)
    }

    /// Those of the three rights that a role has.
    fn rights(self, role: &Id) -> Option<Permissions> {
        Some(self.at(&self.now.roles, role)?.permissions.power())
    }

    fn overwrites(self, (category, id): Room) -> Option<&'a BTreeMap<Subject, Overwrite>> {
        let shared = |id| Some(&self.at(&self.now.categories, &id)?.overwrites);
        if category {
            return shared(id);
        }
        let channel = self.at(&self.now.channels, &id)?;
        let synced = channel.category.filter(|_| channel.synced);
        Some(synced.and_then(shared).unwrap_or(&channel.overwrites))
    }

    /// `who`, where they have a role and aren't the owner.
    fn stands(self, who: &PublicKey) -> Option<Stands> {
        let member = self.at(&self.now.members, who)?;
        if member.roles.is_empty() || member.bot.is_some() || *who == self.owner() {
            return None;
        }
        let all = [EVERYONE].iter().chain(&member.roles);
        let rights = all.filter_map(|role| self.rights(role));
        let rank = self
            .order()
            .iter()
            .rposition(|id| member.roles.contains(id));
        Some(Stands {
            rights: rights.fold(Permissions::NONE, Permissions::union),
            rank: rank.unwrap_or(0),
        })
    }

    fn standing(self, touched: &Touched) -> Standing {
        let named = |who: Option<PublicKey>, at| who.map(|who| (who, at));
        let Community {
            kind,
            owner,
            offered_to,
            offer_changed,
            deputy,
            deputy_changed,
            address_changed,
            ..
        } = self.now;
        let now = (*kind, *owner, *offered_to, *offer_changed);
        let (kind, owner, offered_to, offer_changed) = self.was.map_or(now, |was| {
            (was.kind, was.owner, was.offered_to, was.offer_changed)
        });
        let now = (*deputy, *deputy_changed, self.now.begun.len());
        let (deputy, deputy_changed, begun) = self
            .was
            .map_or(now, |was| (was.deputy, was.deputy_changed, was.begun));
        let addressed = self.was.map_or(*address_changed, |was| was.address_changed);
        let roles = self.order().iter().map(|id| RoleStands {
            id: *id,
            rights: self.rights(id).unwrap_or_default(),
            held: touched.held.contains(id),
        });
        let people = touched.people.iter();
        let sets = touched.rooms.iter().flat_map(|room| {
            let set = self.overwrites(*room).into_iter().flatten();
            set.map(|(whose, set)| ((room.0, room.1, *whose), set.allow.power()))
        });
        Standing {
            conversation: kind != pb::SpaceKind::Community,
            owner,
            offered: named(offered_to, offer_changed),
            deputy: named(deputy, deputy_changed),
            addressed,
            begun,
            roles: roles.collect(),
            people: { people.filter_map(|who| Some((*who, self.stands(who)?))) }.collect(),
            overwrites: sets.filter(|(_, may)| !may.is_empty()).collect(),
            stayed: touched.stayed.clone(),
        }
    }
}

/// Who and what may have come to more power by an entry.
struct Touched {
    /// Whose rights or place among the roles may be others now, and who has one
    /// of the three rights.
    people: Vec<PublicKey>,
    /// Where others may be allowed something now.
    rooms: Vec<Room>,
    /// The roles somebody has.
    held: BTreeSet<Id>,
    /// Of the owner and the deputy before, who is still a member.
    stayed: BTreeSet<PublicKey>,
}

impl Community {
    /// What was touched since `was`, or with `all`, whatever there is.
    fn touched(&self, was: &Was, all: bool) -> Touched {
        let [before, after] = [Some(was), None].map(|was| View { now: self, was });
        let differs = |role: &Id| before.rights(role) != after.rights(role);
        let everybody = all
            || was.role_order != self.role_order
            || was.owner != self.owner
            || self.roles.touched().any(differs);
        let has_power = |who: &&PublicKey| after.stands(who).is_some_and(|s| !s.rights.is_empty());
        let (people, held) = match everybody {
            true => (
                self.members.keys().filter(has_power).copied().collect(),
                self.members
                    .values()
                    .flat_map(|m| &m.roles)
                    .copied()
                    .collect(),
            ),
            // No role moved, so nobody's does by who has it.
            false => (
                self.members.touched().filter(has_power).copied().collect(),
                BTreeSet::new(),
            ),
        };
        let set = |id: &Id| before.overwrites((true, *id)) != after.overwrites((true, *id));
        let rooms = match all || self.categories.touched().any(set) {
            true => {
                let channels = self.channels.keys().map(|id| (false, *id));
                channels
                    .chain(self.categories.keys().map(|id| (true, *id)))
                    .collect()
            }
            false => self.channels.touched().map(|id| (false, *id)).collect(),
        };
        let asked = [Some(was.owner), was.deputy].into_iter().flatten();
        Touched {
            people,
            rooms,
            held,
            stayed: asked.filter(|who| self.is_member(who)).collect(),
        }
    }

    /// Whether what was done since `was` takes a second signature. What nobody
    /// touched gives nobody anything, and isn't looked at: in a large community
    /// that would take longer than all else.
    pub(super) fn gave_power(&self, was: &Was) -> bool {
        let gave = self.compared(was, false);
        #[cfg(all(test, debug_assertions))]
        assert_eq!(gave, self.compared(was, true), "something else gives power");
        gave
    }

    fn compared(&self, was: &Was, all: bool) -> bool {
        let touched = self.touched(was, all);
        let [before, after] = [Some(was), None].map(|was| View { now: self, was });
        gives_power(&before.standing(&touched), &after.standing(&touched))
    }

    /// Whether `change` by `author`, made next at `time`, counts only with their
    /// second signature. False too where it doesn't count at all, or where members go by
    /// masks.
    pub fn needs_second(&self, author: &PublicKey, change: &PbChange, time: u64) -> bool {
        self.clone().would_need_second(author, change, time)
    }

    /// As [`Self::needs_second`], without a copy of the state, which is dear in a
    /// large community: the change is made here and undone.
    pub fn would_need_second(&mut self, author: &PublicKey, change: &PbChange, time: u64) -> bool {
        if self.masks.is_some() {
            return false;
        }
        let was = self.begin();
        let needs = self.make(author, change, time).is_ok() && self.gave_power(&was);
        self.undo(was);
        needs
    }

    /// Whether `way` is the password's or the recovery key's of `who`, a member
    /// here, for what they sign at `at`.
    pub fn is_way(&self, who: &PublicKey, way: &PublicKey, at: u64) -> bool {
        let member = self.members.get(who);
        member.is_some_and(|m| m.account.is_way(way, at))
    }
}
