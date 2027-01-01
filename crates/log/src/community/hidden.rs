//! Whether a change lets anyone into a channel or category its author can't
//! see. Judged for new entries alone (`check_standing`); a replay takes any.

use std::collections::{BTreeMap, BTreeSet};

use moose_proto::v1::community_entry::Change as PbChange;
use moose_proto::v1::{self as pb, set_overwrite};

use super::{Community, EVERYONE, EntryError, Id, Subject};
use crate::permissions::{Overwrite, Permissions};
use moose_crypto::keys::PublicKey;

const VIEW: Permissions = Permissions::VIEW_CHANNEL;

pub(super) type Overwrites = BTreeMap<Subject, Overwrite>;

/// A set of [`People`], one bit for each. The spare bits of the last word
/// stand for people who hold no role, whom a role of its own row does too.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Bits(Vec<u64>);

impl Bits {
    pub(super) fn all(of: usize, held: bool) -> Self {
        Self(vec![if held { u64::MAX } else { 0 }; of.div_ceil(64)])
    }

    pub(super) fn set(&mut self, at: usize, held: bool) {
        let bit = 1 << (at % 64);
        if held {
            self.0[at / 64] |= bit;
        } else {
            self.0[at / 64] &= !bit;
        }
    }

    pub(super) fn has(&self, at: usize) -> bool {
        self.0[at / 64] & (1 << (at % 64)) != 0
    }

    fn fill(&mut self, held: bool) {
        self.0.fill(if held { u64::MAX } else { 0 });
    }

    pub(super) fn add(&mut self, others: &Self) {
        for (word, other) in self.0.iter_mut().zip(&others.0) {
            *word |= other;
        }
    }

    pub(super) fn remove(&mut self, others: &Self) {
        for (word, other) in self.0.iter_mut().zip(&others.0) {
            *word &= !other;
        }
    }

    pub(super) fn meets(&self, others: &Self) -> bool {
        self.0.iter().zip(&others.0).any(|(a, b)| a & b != 0)
    }

    fn within(&self, others: &Self) -> bool {
        self.0.iter().zip(&others.0).all(|(a, b)| a & !b == 0)
    }
}

/// Whoever a change could let in: each member who isn't a bot or the owner;
/// for each role someone who holds it alone, since nobody may hold it yet;
/// and whoever an overwrite names who isn't a member, since they may come
/// back. These hold no role then.
pub(super) struct People<'a> {
    pub(super) members: Vec<&'a PublicKey>,
    pub(super) roles: Vec<Id>,
    pub(super) gone: Vec<&'a PublicKey>,
}

impl People<'_> {
    pub(super) fn count(&self) -> usize {
        self.members.len() + self.roles.len() + self.gone.len()
    }

    pub(super) fn row(&self, person: &PublicKey) -> Option<usize> {
        let member = self.members.binary_search(&person).ok();
        let first_gone = self.members.len() + self.roles.len();
        member.or_else(|| {
            let gone = self.gone.binary_search(&person).ok()?;
            Some(first_gone + gone)
        })
    }
}

/// What decides who sees the places of one state.
pub(super) struct Views<'a> {
    pub(super) people: &'a People<'a>,
    /// Who holds each role.
    pub(super) holders: BTreeMap<Id, Bits>,
    /// Who sees a place without overwrites.
    pub(super) base: Bits,
    /// Who sees every place whatever its overwrites say.
    pub(super) administrators: Bits,
}

impl<'a> Views<'a> {
    pub(super) fn of(state: &Community, people: &'a People) -> Self {
        Self::with(state, people, Self::holders(state, people))
    }

    fn holders(state: &Community, people: &People) -> BTreeMap<Id, Bits> {
        let mut holders: BTreeMap<Id, Bits> = BTreeMap::new();
        let none = Bits::all(people.count(), false);
        let mut hold = |role, at| {
            let held = holders.entry(role).or_insert_with(|| none.clone());
            held.set(at, true);
        };
        let mut rows = people.members.iter().enumerate().peekable();
        for (key, member) in &state.members {
            // Whoever isn't a member of this state holds nothing in it.
            while rows.next_if(|(_, person)| **person < key).is_some() {}
            if let Some((at, _)) = rows.next_if(|(_, person)| **person == key) {
                member.roles.iter().for_each(|&role| hold(role, at));
            }
        }
        for (n, &role) in people.roles.iter().enumerate() {
            if role != EVERYONE {
                hold(role, people.members.len() + n);
            }
        }
        holders
    }

    fn with(state: &Community, people: &'a People, holders: BTreeMap<Id, Bits>) -> Self {
        let with = |permission| {
            let everyone = state.roles[&EVERYONE].permissions.contains(permission);
            let mut with = Bits::all(people.count(), everyone);
            for (id, role) in &state.roles {
                if let Some(held) = holders.get(id)
                    && role.permissions.contains(permission)
                {
                    with.add(held);
                }
            }
            with
        };
        Self {
            people,
            base: with(VIEW),
            administrators: with(Permissions::ADMINISTRATOR),
            holders,
        }
    }

    /// The member in row `at` holds `roles` now, and nothing else.
    pub(super) fn hold(&mut self, state: &Community, at: usize, roles: &BTreeSet<Id>) {
        for held in self.holders.values_mut() {
            held.set(at, false);
        }
        let none = Bits::all(self.people.count(), false);
        for &role in roles {
            let held = self.holders.entry(role).or_insert_with(|| none.clone());
            held.set(at, true);
        }
        let with = |permission| {
            let mut roles = roles.iter().chain([&EVERYONE]);
            roles.any(|r| {
                let role = state.roles.get(r);
                role.is_some_and(|r| r.permissions.contains(permission))
            })
        };
        self.base.set(at, with(VIEW));
        self.administrators
            .set(at, with(Permissions::ADMINISTRATOR));
    }

    /// Who sees a place with these overwrites, as
    /// [`crate::permissions::in_channel`] says it of one.
    pub(super) fn viewers(&self, overwrites: &Overwrites) -> Bits {
        let mut viewers = self.base.clone();
        let everyone = overwrites.get(&Subject::Role(EVERYONE));
        if let Some(allowed) = everyone.and_then(|o| decides(*o)) {
            viewers.fill(allowed);
        }
        let decided = || {
            overwrites
                .iter()
                .filter_map(|(s, o)| Some((s, decides(*o)?)))
        };
        let roles = || {
            decided().filter_map(|(subject, allowed)| match subject {
                Subject::Role(EVERYONE) | Subject::Member(_) => None,
                Subject::Role(role) => Some((self.holders.get(role)?, allowed)),
            })
        };
        // What any role allows outweighs what another denies.
        for (held, _) in roles().filter(|(_, allowed)| !allowed) {
            viewers.remove(held);
        }
        for (held, _) in roles().filter(|(_, allowed)| *allowed) {
            viewers.add(held);
        }
        for (subject, allowed) in decided() {
            if let Subject::Member(member) = subject
                && let Some(at) = self.people.row(member)
            {
                viewers.set(at, allowed);
            }
        }
        viewers.add(&self.administrators);
        viewers
    }
}

/// Whether an overwrite lets its subject see the place (true), keeps them
/// from it (false) or leaves that open.
fn decides(o: Overwrite) -> Option<bool> {
    if o.allow.contains(VIEW) {
        Some(true)
    } else {
        o.deny.contains(VIEW).then_some(false)
    }
}

/// Channels and categories someone doesn't see.
pub(super) struct Hidden {
    channels: Vec<Id>,
    categories: Vec<Id>,
}

impl Hidden {
    /// Every place of `state`, as whoever may let nobody in anywhere sees
    /// them.
    pub(super) fn all(state: &Community) -> Self {
        Self {
            channels: state.channels.keys().copied().collect(),
            categories: state.categories.keys().copied().collect(),
        }
    }

    pub(super) fn hides(&self, channel: Id) -> bool {
        self.channels.contains(&channel)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.channels.is_empty() && self.categories.is_empty()
    }
}

impl Community {
    /// Refuses `author`'s `change` where it lets into a channel or category
    /// that `who` can't see a member who can't see it now, someone gone who
    /// would see it on coming back, or a role that by itself couldn't:
    /// nobody may hold it yet. A category counts by its own overwrites,
    /// since channels made in it later take them. A change the replay
    /// refuses anyway is left to it.
    pub(super) fn check_hidden(
        &self,
        who: &PublicKey,
        author: &PublicKey,
        change: &PbChange,
    ) -> Result<(), EntryError> {
        if self.leaves_views(change) {
            return Ok(());
        }
        let hidden = self.hidden_from(who);
        if hidden.is_empty() {
            return Ok(());
        }
        // As at the log's last time: neither what these changes do nor who
        // sees a place depends on it, whichever time-out or wait for new
        // members has ended since.
        let Ok(after) = self.with_change(author, change, self.head_time) else {
            return Ok(());
        };
        if self.opens(&hidden, &after) {
            Err(EntryError::OpensHiddenChannel)
        } else {
            Ok(())
        }
    }

    /// The channels and categories `who` doesn't see.
    pub(super) fn hidden_from(&self, who: &PublicKey) -> Hidden {
        let hidden = |overwrites: &Overwrites| {
            let permissions = self.member_permissions(who, overwrites, self.head_time);
            !permissions.contains(VIEW)
        };
        let channels = self.channels.iter();
        let channels = channels.filter(|(_, c)| hidden(self.overwrites_of(c)));
        let categories = self.categories.iter();
        let categories = categories.filter(|(_, c)| hidden(&c.overwrites));
        Hidden {
            channels: channels.map(|(id, _)| *id).collect(),
            categories: categories.map(|(id, _)| *id).collect(),
        }
    }

    /// Whether someone who doesn't see one of the `hidden` places does in
    /// `after`, one change on.
    pub(super) fn opens(&self, hidden: &Hidden, after: &Self) -> bool {
        // The overwrites of each place now and then.
        let channels = hidden.channels.iter().filter_map(|id| {
            let (now, then) = (self.channels.get(id)?, after.channels.get(id)?);
            Some((self.overwrites_of(now), after.overwrites_of(then)))
        });
        let categories = hidden.categories.iter().filter_map(|id| {
            let (now, then) = (self.categories.get(id)?, after.categories.get(id)?);
            Some((&now.overwrites, &then.overwrites))
        });
        let places: Vec<(&Overwrites, &Overwrites)> = channels.chain(categories).collect();

        let named = places
            .iter()
            .flat_map(|(now, then)| now.iter().chain(*then));
        let gone: BTreeSet<&PublicKey> = named
            .filter(|(_, overwrite)| decides(**overwrite).is_some())
            .filter_map(|(subject, _)| match subject {
                Subject::Member(m) => (!self.members.contains_key(m)).then_some(m),
                Subject::Role(_) => None,
            })
            .collect();
        let members = self.members.iter().filter(|(_, m)| m.bot.is_none());
        let people = People {
            members: members
                .map(|(key, _)| key)
                .filter(|key| !self.acts_as_owner(key))
                .collect(),
            roles: after.roles.keys().copied().collect(),
            gone: gone.into_iter().collect(),
        };
        let now = Views::of(self, &people);
        let roles = self.members.values().map(|m| &m.roles);
        let moved = !roles.eq(after.members.values().map(|m| &m.roles));
        let then = if moved {
            Views::of(after, &people)
        } else {
            Views::with(after, &people, now.holders.clone())
        };
        let same = !moved && now.base == then.base && now.administrators == then.administrators;
        places.into_iter().any(|(before, after)| {
            let same = same && before == after;
            !same && !then.viewers(after).within(&now.viewers(before))
        })
    }

    /// Whether `change` plainly moves nobody's sight of anything: one that
    /// sets neither View Channels nor Administrator.
    fn leaves_views(&self, change: &PbChange) -> bool {
        let sees = VIEW.union(Permissions::ADMINISTRATOR).0;
        match change {
            PbChange::EditRole(pb::EditRole {
                role, permissions, ..
            }) => match (self.roles.get(role), permissions) {
                (Some(role), Some(set)) => (role.permissions.0 ^ set) & sees == 0,
                (_, set) => set.is_none(),
            },
            PbChange::SetOverwrite(c) => {
                let overwrites = match c.target {
                    Some(set_overwrite::Target::Channel(id)) => self
                        .channels
                        .get(&id)
                        // One that follows no category loses its own.
                        .filter(|c| {
                            !c.synced
                                || c.category.is_some_and(|c| self.categories.contains_key(&c))
                        })
                        .map(|c| self.overwrites_of(c)),
                    Some(set_overwrite::Target::Category(id)) => {
                        self.categories.get(&id).map(|c| &c.overwrites)
                    }
                    None => None,
                };
                let subject = match &c.subject {
                    Some(set_overwrite::Subject::Role(role)) => Some(Subject::Role(*role)),
                    Some(set_overwrite::Subject::Member(m)) => {
                        super::key(m).ok().map(Subject::Member)
                    }
                    None => None,
                };
                let (Some(overwrites), Some(subject)) = (overwrites, subject) else {
                    return false;
                };
                let was = overwrites.get(&subject).copied().unwrap_or_default();
                ((was.allow.0 ^ c.allow) | (was.deny.0 ^ c.deny)) & VIEW.0 == 0
            }
            _ => false,
        }
    }
}
