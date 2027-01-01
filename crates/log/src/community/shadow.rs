//! What a log's state would be without the entries that let people into a
//! channel against the rules for new entries (`check_standing`).
//!
//! One principle decides every case: the shadow is what the log would be on
//! a server that kept those rules. Such a server refuses an entry that breaks
//! them; a replay takes it, or members would part. The first one starts a
//! shadow, the state before it. Each entry from then on is judged by the
//! same rules against the shadow, which takes what it changes unless that
//! breaks them: an entry that does so as a whole is taken but for the parts
//! that do. Whoever sees a channel in the log's state and not in the
//! shadow is let in. What a server that keeps the rules takes is by right,
//! whatever comes of it later; and until an entry breaks them there is no
//! shadow, so nobody is let in.
//!
//! What is left out as a whole (a move, a role taken from someone) may leave
//! the shadow more open than the log in places. So whoever comes to see a
//! channel in the log by someone who isn't entitled to let them in, and whom
//! the shadow shows it anyway, is held by name ([`Shadow::follow`]).

use std::collections::{BTreeMap, BTreeSet};

use moose_proto::Message as _;
use moose_proto::v1::community_entry::Change as PbChange;
use moose_proto::v1::{self as pb, Signed, set_overwrite};

use super::hidden::{Bits, Hidden, Overwrites, People, Views};
use super::{Community, EVERYONE, Effect, Hash, Id, Subject, key, open_entry};
use crate::permissions::{Overwrite, Permissions};
use moose_crypto::keys::PublicKey;

const VIEW: Permissions = Permissions::VIEW_CHANNEL;
/// What a role may do for its holders to see channels.
const SEES: Permissions = VIEW.union(Permissions::ADMINISTRATOR);

/// Whom a channel is open to and shouldn't be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LetIn {
    pub people: BTreeSet<PublicKey>,
    /// Whoever holds one of these alone, or joins ([`EVERYONE`]), sees it.
    pub roles: BTreeSet<Id>,
}

/// Someone, or whoever holds a role alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Who {
    Person(PublicKey),
    Holder(Id),
}

impl LetIn {
    fn all(&self) -> impl Iterator<Item = Who> + '_ {
        let people = self.people.iter().map(|who| Who::Person(*who));
        people.chain(self.roles.iter().map(|role| Who::Holder(*role)))
    }

    fn has(&self, who: &Who) -> bool {
        match who {
            Who::Person(who) => self.people.contains(who),
            Who::Holder(role) => self.roles.contains(role),
        }
    }

    fn add(&mut self, who: Who) {
        match who {
            Who::Person(who) => self.people.insert(who),
            Who::Holder(role) => self.roles.insert(role),
        };
    }

    pub fn is_empty(&self) -> bool {
        self.people.is_empty() && self.roles.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Channel(Id),
    Category(Id),
}

/// One thing that decides who sees what.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fact {
    /// Someone is a member, who came in against the rules.
    Member(PublicKey),
    /// What a role may do for its holders to see channels, and that it is.
    Role(Id),
    Holds(PublicKey, Id),
    /// What is set somewhere for someone about seeing it.
    Set(Place, Subject),
    /// A channel's category, and whether it follows that.
    Follows(Id),
    /// Whether a bot was granted to see a channel.
    Granted(PublicKey, Id),
}

/// Why whoever joined against the rules shouldn't have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joined {
    /// Whoever made their invite is banned.
    ByBanned,
    /// Whoever made their invite was timed out then.
    ByTimedOut,
    /// They went while timed out, and that hasn't ended.
    TimedOut,
}

/// Who opened a channel against the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenedBy {
    pub by: PublicKey,
    /// Where it was no change to the channel: whoever it is open to all
    /// joined against the rules, the first of them so. `by` made their
    /// invite, or is they themselves.
    pub joined: Option<Joined>,
}

/// The state without what broke the rules, and what that was.
#[derive(Clone, Debug)]
pub struct Shadow {
    pub(super) state: Community,
    /// Where the log's state differs, with the entry that made it so and
    /// that entry's author.
    left_out: BTreeMap<Fact, (u64, PublicKey)>,
    /// Who sees a channel only as someone not entitled to let them in did,
    /// though the state shows it to them.
    held: BTreeMap<(Id, Who), (u64, PublicKey)>,
    /// Invites that still let people in, made by someone timed out then.
    invites: BTreeSet<Hash>,
    /// Who joined against the rules, and why they shouldn't have.
    joined: BTreeMap<PublicKey, Joined>,
}

/// Whether `change` may change who sees a channel or category there is, but
/// for who is a member: [`Shadow::follow`] needs the state before it.
pub fn moves_sight(change: &PbChange) -> bool {
    matches!(
        change,
        PbChange::SetOverwrite(_)
            | PbChange::EditChannel(_)
            | PbChange::SetMemberRoles(_)
            | PbChange::EditRole(_)
            | PbChange::DeleteRole(_)
            | PbChange::DeleteCategory(_)
            | PbChange::AddBot(_)
            | PbChange::EditBot(_)
            | PbChange::LostBranch(_)
    )
}

impl Community {
    /// Whether `signed`, the next entry, lets someone into a channel or
    /// category against the rules for new entries. A server that keeps them
    /// never gives an app such an entry; one that doesn't, or an older one,
    /// may. Any refusal of an edit that moves who sees its channel counts.
    pub fn breaks_sight(&self, signed: &Signed) -> bool {
        // Most entries can't, which costs no look at the signature.
        let lets = |change: &PbChange| {
            moves_sight(change) || matches!(change, PbChange::Join(_) | PbChange::CreateInvite(_))
        };
        let entry = pb::CommunityEntry::decode(signed.body.as_slice());
        if !entry.is_ok_and(|e| e.change.as_ref().is_some_and(lets)) {
            return false;
        }
        let Ok((entry, author)) = open_entry(signed) else {
            return false;
        };
        let Some(change) = &entry.change else {
            return false;
        };
        let time = entry.created_at.max(self.head_time);
        match change {
            PbChange::Join(_) => {
                self.check_standing(&author, &author, Some(change)).is_err()
                    || self.check_timeout(&author, time, Some(change)).is_err()
            }
            PbChange::EditChannel(_)
            | PbChange::SetOverwrite(_)
            | PbChange::SetMemberRoles(_)
            | PbChange::EditRole(_)
            | PbChange::DeleteRole(_) => {
                self.check_standing(&author, &author, Some(change)).is_err()
                    // Whoever is timed out lets nobody in anywhere.
                    || self.held_back(&author, time)
                        && self
                            .with_change(&author, change, self.head_time)
                            .is_ok_and(|after| self.opens(&Hidden::all(self), &after))
            }
            PbChange::AddBot(_) | PbChange::EditBot(_) | PbChange::CreateInvite(_) => {
                self.held_back(&author, time)
            }
            _ => false,
        }
    }

    fn set_in(&self, place: Place) -> Option<&Overwrites> {
        match place {
            Place::Channel(id) => self.channels.get(&id).map(|c| &c.overwrites),
            Place::Category(id) => self.categories.get(&id).map(|c| &c.overwrites),
        }
    }

    fn set_in_mut(&mut self, place: Place) -> Option<&mut Overwrites> {
        match place {
            Place::Channel(id) => self.channels.get_mut(&id).map(|c| &mut c.overwrites),
            Place::Category(id) => self.categories.get_mut(&id).map(|c| &mut c.overwrites),
        }
    }

    fn sees(&self, who: &PublicKey, overwrites: &Overwrites) -> bool {
        let permissions = self.member_permissions(who, overwrites, self.head_time);
        permissions.contains(VIEW)
    }

    /// Takes `fact` as it is in `other`.
    fn adopt(&mut self, other: &Self, fact: Fact) {
        match fact {
            Fact::Member(who) => match other.members.get(&who) {
                Some(there) => {
                    self.members.insert(who, there.clone());
                }
                None => {
                    self.members.remove(&who);
                }
            },
            Fact::Role(id) => match (self.roles.get_mut(&id), other.roles.get(&id)) {
                (Some(here), Some(there)) => {
                    let sees = Permissions(there.permissions.0 & SEES.0);
                    here.permissions = here.permissions.minus(SEES).union(sees);
                }
                (None, Some(there)) => {
                    self.roles.insert(id, there.clone());
                }
                (_, None) => {
                    self.roles.remove(&id);
                }
            },
            Fact::Holds(who, role) => {
                let holds = other
                    .members
                    .get(&who)
                    .is_some_and(|m| m.roles.contains(&role));
                if let Some(member) = self.members.get_mut(&who) {
                    if holds {
                        member.roles.insert(role);
                    } else {
                        member.roles.remove(&role);
                    }
                }
            }
            Fact::Set(place, subject) => {
                let there = other.set_in(place).and_then(|set| set.get(&subject));
                let there = there.copied().unwrap_or_default();
                if let Some(set) = self.set_in_mut(place) {
                    write_bits(set, subject, there, VIEW);
                }
            }
            Fact::Follows(id) => {
                if let (Some(here), Some(there)) =
                    (self.channels.get_mut(&id), other.channels.get(&id))
                {
                    (here.category, here.synced) = (there.category, there.synced);
                }
            }
            Fact::Granted(bot, channel) => {
                let there = grant(other, &bot, channel);
                if let Some(bot) = self.members.get_mut(&bot).and_then(|m| m.bot.as_mut()) {
                    if there.is_empty() {
                        bot.grants.remove(&channel);
                    } else {
                        bot.grants.insert(channel, there);
                    }
                }
            }
        }
    }

    /// Whatever decides otherwise in `other` who sees what.
    fn differs(&self, other: &Self) -> BTreeSet<Fact> {
        let mut facts = BTreeSet::new();
        let role = |c: &Self, id| c.roles.get(id).map(|r| r.permissions.0 & SEES.0);
        for id in self.roles.keys().chain(other.roles.keys()) {
            if role(self, id) != role(other, id) {
                facts.insert(Fact::Role(*id));
            }
        }
        for (who, there) in &other.members {
            let Some(here) = self.members.get(who) else {
                facts.insert(Fact::Member(*who));
                continue;
            };
            let roles = here.roles.symmetric_difference(&there.roles);
            facts.extend(roles.map(|&role| Fact::Holds(*who, role)));
            if let (Some(a), Some(b)) = (&here.bot, &there.bot) {
                let channels = a.grants.keys().chain(b.grants.keys());
                let sees = |c, id| grant(c, who, id).contains(VIEW);
                let differ = channels.filter(|&&id| sees(self, id) != sees(other, id));
                facts.extend(differ.map(|&id| Fact::Granted(*who, id)));
            }
        }
        for (&id, there) in &other.channels {
            if let Some(here) = self.channels.get(&id) {
                if (here.category, here.synced) != (there.category, there.synced) {
                    facts.insert(Fact::Follows(id));
                }
                let place = Place::Channel(id);
                set_otherwise(place, &here.overwrites, &there.overwrites, &mut facts);
            }
        }
        for (&id, there) in &other.categories {
            if let Some(here) = self.categories.get(&id) {
                let place = Place::Category(id);
                set_otherwise(place, &here.overwrites, &there.overwrites, &mut facts);
            }
        }
        facts
    }
}

fn grant(c: &Community, bot: &PublicKey, channel: Id) -> Permissions {
    let bot = c.members.get(bot).and_then(|m| m.bot.as_ref());
    let granted = bot.and_then(|b| b.grants.get(&channel));
    granted.copied().unwrap_or_default()
}

fn set_otherwise(place: Place, a: &Overwrites, b: &Overwrites, facts: &mut BTreeSet<Fact>) {
    if a == b {
        return;
    }
    let sees = |set: &Overwrites, who| {
        let o: Overwrite = set.get(who).copied().unwrap_or_default();
        (o.allow.contains(VIEW), o.deny.contains(VIEW))
    };
    let subjects = a.keys().chain(b.keys());
    let differ = subjects.filter(|who| sees(a, who) != sees(b, who));
    facts.extend(differ.map(|&who| Fact::Set(place, who)));
}

/// Whether `entry`, which found the state `before`, is someone joining
/// against the rules.
fn broken_join(before: Option<&Community>, entry: &pb::CommunityEntry) -> bool {
    before.is_some() && matches!(entry.change, Some(PbChange::Join(_)))
}

/// Sets for `who` what `to` says of `bits`.
fn write_bits(set: &mut Overwrites, who: Subject, to: Overwrite, bits: Permissions) {
    let mut o = set.remove(&who).unwrap_or_default();
    o.allow = Permissions(o.allow.0 & !bits.0 | to.allow.0 & bits.0);
    o.deny = Permissions(o.deny.0 & !bits.0 | to.deny.0 & bits.0);
    if !(o.allow.is_empty() && o.deny.is_empty()) {
        set.insert(who, o);
    }
}

impl Shadow {
    /// Of the state before the first entry that breaks the rules.
    pub fn of(before: &Community) -> Self {
        let mut state = before.clone();
        // Not asked for here.
        (state.carried, state.failover_base) = (None, None);
        Self {
            state,
            left_out: BTreeMap::new(),
            held: BTreeMap::new(),
            invites: BTreeSet::new(),
            joined: BTreeMap::new(),
        }
    }

    /// Whether [`Shadow::follow`] needs the state before `change`, whether or
    /// not that breaks the rules by itself.
    pub fn needs_before(&self, change: &PbChange) -> bool {
        match change {
            PbChange::Join(join) => self.asked_in_by_timed_out(join),
            _ => moves_sight(change),
        }
    }

    fn asked_in_by_timed_out(&self, join: &pb::Join) -> bool {
        let invite = super::invite_named(join).ok().flatten();
        invite.is_some_and(|invite| self.invites.contains(&invite))
    }

    /// Who let in `who`, who joined `before` against the rules, and why they
    /// shouldn't have.
    fn asked_in(&self, before: &Community, join: &pb::Join, who: PublicKey) -> (PublicKey, Joined) {
        let invite = super::invite_named(join).ok().flatten();
        let invite = invite.and_then(|invite| before.invites.get(&invite));
        match invite {
            Some(invite) if before.maker_banned(invite) => (invite.creator, Joined::ByBanned),
            Some(invite) if self.asked_in_by_timed_out(join) => {
                (invite.creator, Joined::ByTimedOut)
            }
            _ => (who, Joined::TimedOut),
        }
    }

    /// Whether the log's state shows everyone the same as this.
    pub fn is_even(&self) -> bool {
        self.left_out.is_empty() && self.held.is_empty() && self.invites.is_empty()
    }

    /// Follows `entry`, with its `effect`, which made the log's state
    /// `after`; `before` is what it was where [`Shadow::needs_before`] says
    /// so, or the entry breaks the rules.
    pub fn follow(
        &mut self,
        before: Option<&Community>,
        after: &Community,
        entry: &pb::CommunityEntry,
        effect: &Effect,
    ) {
        let Ok(by) = key(&entry.author) else {
            return;
        };
        let time = entry.created_at.max(before.map_or(0, |b| b.head_time));
        let barred = before.is_some_and(|b| b.held_back(&by, time));
        // Where whoever wrote it may let nobody in: they don't see it, here
        // or in the log.
        let shut = before.map(|before| {
            let (here, there) = (self.hidden(&by, barred), before.hidden_from(&by));
            (here, there)
        });
        match effect {
            // One who joins comes with the state before only where that
            // breaks the rules: they are left out.
            Effect::MemberJoined(_) if broken_join(before, entry) => {}
            Effect::MemberJoined(who) => {
                let mut member = after.members[who].clone();
                if let Some(bot) = &mut member.bot {
                    bot.grants.clear();
                }
                self.state.members.insert(*who, member);
            }
            Effect::MemberRemoved { member, .. } => {
                self.state.members.remove(member);
            }
            Effect::IdentityDisputed(who) => {
                if after.members.contains_key(who) {
                    // The owner stays, with no role.
                    if let Some(member) = self.state.members.get_mut(who) {
                        member.roles.clear();
                    }
                } else {
                    self.state.members.remove(who);
                }
            }
            Effect::IdentityRotated { old, new } => self.rekey(*old, *new, after),
            _ => {}
        }
        let maker = match (before, &entry.change) {
            (Some(before), Some(PbChange::Join(join))) => {
                let (maker, why) = self.asked_in(before, join, by);
                self.joined.insert(by, why);
                maker
            }
            (Some(_), Some(PbChange::CreateInvite(c))) => {
                self.invites.extend(Hash::try_from(c.code_hash.as_slice()));
                by
            }
            _ => by,
        };
        self.invites.retain(|invite| {
            after.invites.get(invite).is_some_and(|i| {
                !i.revoked
                    && (i.max_uses == 0 || i.uses < i.max_uses)
                    && (i.expires_at == 0 || after.head_time <= i.expires_at)
            })
        });
        let mut broke = false;
        if let (Some(before), Some(change)) = (before, &entry.change) {
            broke = self.take(before, after, &by, barred, change);
        } else if let Some(change) = &entry.change {
            self.take_new(after, entry.sequence, change);
        }
        self.state.owner = after.owner;
        self.state.disputed.clone_from(&after.disputed);
        self.order_roles(after);
        self.drop_gone_roles(after);
        // The only entries that can take a role without saying so.
        if matches!(
            entry.change,
            Some(
                PbChange::SetOverwrite(_)
                    | PbChange::DeleteChannel(_)
                    | PbChange::DeleteCategory(_)
            )
        ) {
            self.take_lost_roles(after);
        }
        if let (Some(before), Some((here, there)), Some(change)) = (before, &shut, &entry.change) {
            let entitled = before.acts_as_owner(&by);
            let moved = match change {
                PbChange::EditChannel(c) if broke => Some(c.channel),
                _ => None,
            };
            let may = |id| entitled || !(here.hides(id) || there.hides(id) || moved == Some(id));
            if !matches!(change, PbChange::LostBranch(_) | PbChange::Join(_)) {
                self.hold(before, after, (entry.sequence, by), may);
            }
            self.release((before, after), change, may);
        }
        if !self.held.is_empty() {
            let people = People::here(after);
            let views = Views::of(after, &people);
            let channels: BTreeSet<Id> = self.held.keys().map(|(id, _)| *id).collect();
            let seen = channels.into_iter().filter_map(|id| {
                let set = after.overwrites_of(after.channels.get(&id)?);
                Some((id, people.rows(&views.viewers(set))))
            });
            let seen: BTreeMap<Id, LetIn> = seen.collect();
            self.held
                .retain(|(id, who), _| seen.get(id).is_some_and(|seen| seen.has(who)));
        }
        let differs = self.state.differs(after);
        let known = std::mem::take(&mut self.left_out);
        // Where what this entry changed is taken, an earlier one made the
        // difference: what a channel copies from its category was set there.
        let earlier = |fact: &Fact| {
            let copied = match fact {
                Fact::Set(Place::Channel(id), who) => {
                    let category = before.and_then(|c| c.channels.get(id)?.category);
                    let there = category.map(|id| Fact::Set(Place::Category(id), *who));
                    let there = there.and_then(|fact| known.get(&fact)).into_iter();
                    there.chain(known.get(&Fact::Follows(*id))).min()
                }
                _ => None,
            };
            copied.or_else(|| known.values().min().filter(|_| !broke))
        };
        let made = |fact: &Fact| {
            let known = known.get(fact).or_else(|| earlier(fact));
            known.copied().unwrap_or((entry.sequence, maker))
        };
        self.left_out = differs.into_iter().map(|f| (f, made(&f))).collect();
        self.joined
            .retain(|who, _| self.left_out.contains_key(&Fact::Member(*who)));
    }

    /// Takes the roles that the log's state, `after`, took as they denied
    /// nothing more (`settle_carried`), which no entry says, unless one still
    /// denies something here, where what removed that was left out.
    fn take_lost_roles(&mut self, after: &Community) {
        let denying = self.state.denying_roles();
        for (who, member) in &mut self.state.members {
            let Some(there) = after.members.get(who) else {
                continue;
            };
            member.roles.retain(|role| {
                there.roles.contains(role)
                    || denying.contains(role)
                    || self.left_out.contains_key(&Fact::Holds(*who, *role))
            });
        }
    }

    /// Where `who` may let nobody in; `barred`, as they are timed out.
    fn hidden(&self, who: &PublicKey, barred: bool) -> Hidden {
        if barred {
            Hidden::all(&self.state)
        } else {
            self.state.hidden_from(who)
        }
    }

    /// Holds whoever sees a channel by the entry `made`, which made `after`
    /// of `before`, where its author may not let them in and the state here
    /// shows it to them.
    fn hold(
        &mut self,
        before: &Community,
        after: &Community,
        made: (u64, PublicKey),
        may: impl Fn(Id) -> bool,
    ) {
        let people = People::here(after);
        let (was, is) = (Views::of(before, &people), Views::of(after, &people));
        let here = Views::of(&self.state, &people);
        for (id, channel) in after.channels.iter().filter(|(id, _)| !may(**id)) {
            let (Some(old), Some(own)) = (before.channels.get(id), self.state.channels.get(id))
            else {
                continue;
            };
            let mut new = is.viewers(after.overwrites_of(channel));
            new.remove(&was.viewers(before.overwrites_of(old)));
            let mut shown = here.viewers(self.state.overwrites_of(own));
            self.state.without_strangers(&people, &mut shown);
            let mut unseen = new.clone();
            unseen.remove(&shown);
            new.remove(&unseen);
            for who in people.rows(&new).all() {
                self.held.entry((*id, who)).or_insert(made);
            }
        }
    }

    /// Whoever someone entitled lets see a channel, by name or by a role, is
    /// held there no more.
    fn release(
        &mut self,
        (before, after): (&Community, &Community),
        change: &PbChange,
        may: impl Fn(Id) -> bool,
    ) {
        if self.held.is_empty() {
            return;
        }
        let holds = |who: &Who, role: Id| match who {
            Who::Person(who) => {
                role == EVERYONE
                    || after
                        .members
                        .get(who)
                        .is_some_and(|m| m.roles.contains(&role))
            }
            Who::Holder(held) => role == EVERYONE || role == *held,
        };
        let lets = |id: Id, who: &Who| match change {
            PbChange::SetOverwrite(c) => {
                let there = match c.target {
                    Some(set_overwrite::Target::Channel(channel)) => channel == id,
                    Some(set_overwrite::Target::Category(category)) => {
                        let channel = after.channels.get(&id);
                        channel.is_some_and(|ch| ch.synced && ch.category == Some(category))
                    }
                    None => false,
                };
                let named = match (&c.subject, who) {
                    (Some(set_overwrite::Subject::Role(role)), who) => holds(who, *role),
                    (Some(set_overwrite::Subject::Member(member)), Who::Person(who)) => {
                        member.as_slice() == who.as_bytes()
                    }
                    _ => false,
                };
                there && named && Permissions(c.allow).contains(VIEW)
            }
            PbChange::SetMemberRoles(c) => {
                let (Who::Person(who), Some(channel)) = (who, after.channels.get(&id)) else {
                    return false;
                };
                let set = after.overwrites_of(channel);
                let had = before.members.get(who).map(|m| &m.roles);
                let given = c
                    .roles
                    .iter()
                    .filter(|r| had.is_some_and(|had| !had.contains(r)));
                c.member.as_slice() == who.as_bytes()
                    && given.into_iter().any(|role| {
                        let set = set.get(&Subject::Role(*role)).copied().unwrap_or_default();
                        let may = after.roles.get(role).map(|r| r.permissions.0 & SEES.0);
                        set.allow.contains(VIEW)
                            || !set.deny.contains(VIEW) && may.is_some_and(|may| may != 0)
                    })
            }
            _ => false,
        };
        self.held
            .retain(|(id, who), _| !(may(*id) && lets(*id, who)));
    }

    /// A role deleted in the log is kept here only for what it denies to
    /// whoever held it: the rest would show them more than the log does.
    fn drop_gone_roles(&mut self, after: &Community) {
        let gone = self
            .state
            .roles
            .keys()
            .filter(|r| !after.roles.contains_key(r));
        let gone: Vec<Id> = gone.copied().collect();
        for id in gone {
            let state = &mut self.state;
            let role = state.roles.get_mut(&id).expect("listed above");
            role.permissions = role.permissions.minus(SEES);
            let subject = Subject::Role(id);
            let channels = state.channels.values_mut().map(|c| &mut c.overwrites);
            let sets = channels.chain(state.categories.values_mut().map(|c| &mut c.overwrites));
            let mut denies = false;
            for set in sets {
                if let Some(mut o) = set.remove(&subject) {
                    o.allow = o.allow.minus(VIEW);
                    denies |= o.deny.contains(VIEW);
                    if o.deny.contains(VIEW) {
                        set.insert(subject, o);
                    }
                }
            }
            if !denies || !state.members.values().any(|m| m.roles.contains(&id)) {
                state.drop_role(id);
            }
        }
    }

    /// Someone's identity key changed.
    fn rekey(&mut self, old: PublicKey, new: PublicKey, after: &Community) {
        if let Some(member) = after.members.get(&new) {
            let known = member.identity.clone();
            self.state.rekey(old, new, known, after.head_time);
        }
        let now = |who: &mut PublicKey| {
            if *who == old {
                *who = new;
            }
        };
        let left_out = std::mem::take(&mut self.left_out).into_iter();
        let renamed = left_out.map(|(mut fact, (sequence, mut by))| {
            match &mut fact {
                Fact::Member(who)
                | Fact::Holds(who, _)
                | Fact::Granted(who, _)
                | Fact::Set(_, Subject::Member(who)) => now(who),
                _ => {}
            }
            now(&mut by);
            (fact, (sequence, by))
        });
        self.left_out = renamed.collect();
        let held = std::mem::take(&mut self.held).into_iter();
        let renamed = held.map(|((id, mut who), (sequence, mut by))| {
            if let Who::Person(who) = &mut who {
                now(who);
            }
            now(&mut by);
            ((id, who), (sequence, by))
        });
        self.held = renamed.collect();
        if let Some(why) = self.joined.remove(&old) {
            self.joined.insert(new, why);
        }
    }

    /// What is new, or gone, whoever sees it.
    fn take_new(&mut self, after: &Community, sequence: u64, change: &PbChange) {
        let state = &mut self.state;
        match change {
            PbChange::CreateRole(_) => {
                let new = after.roles.get(&sequence);
                state.roles.extend(new.map(|r| (sequence, r.clone())));
            }
            PbChange::CreateCategory(_) => {
                let new = after.categories.get(&sequence);
                state.categories.extend(new.map(|c| (sequence, c.clone())));
            }
            PbChange::CreateChannel(_) => {
                let new = after.channels.get(&sequence);
                state.channels.extend(new.map(|c| (sequence, c.clone())));
            }
            PbChange::DeleteChannel(c) => {
                state.channels.remove(&c.channel);
                state.drop_grants(c.channel);
            }
            _ => {}
        }
    }

    /// The roles in the order they are in there; one that is only here stays
    /// where it is.
    fn order_roles(&mut self, after: &Community) {
        if self.state.role_order == after.role_order {
            return;
        }
        let mut order = after.role_order.clone();
        for (at, role) in self.state.role_order.iter().enumerate() {
            if !after.roles.contains_key(role) && self.state.roles.contains_key(role) {
                order.insert(at.min(order.len()), *role);
            }
        }
        self.state.role_order = order;
    }

    /// Takes what `write` does unless it lets someone in where `who` may not;
    /// whether it does.
    fn judge(
        &mut self,
        (who, barred): (&PublicKey, bool),
        write: impl FnOnce(&mut Community),
    ) -> bool {
        if self.state.acts_as_owner(who) {
            write(&mut self.state);
            return false;
        }
        let mut next = self.state.clone();
        write(&mut next);
        let breaks = self.state.opens(&self.hidden(who, barred), &next);
        if !breaks {
            self.state = next;
        }
        breaks
    }

    /// Takes what `change` by `by` changed from `before` to `after`, each
    /// thing by itself, but for what breaks the rules here; whether anything
    /// does.
    fn take(
        &mut self,
        before: &Community,
        after: &Community,
        by: &PublicKey,
        barred: bool,
        change: &PbChange,
    ) -> bool {
        let mut broke = false;
        let who = (by, barred);
        match change {
            PbChange::SetOverwrite(c) => {
                let (place, set) = match c.target {
                    Some(set_overwrite::Target::Channel(id)) => {
                        let set = before.channels.get(&id).map(|c| before.overwrites_of(c));
                        (Place::Channel(id), set)
                    }
                    Some(set_overwrite::Target::Category(id)) => {
                        let place = Place::Category(id);
                        (place, before.set_in(place))
                    }
                    None => return false,
                };
                let subject = match &c.subject {
                    Some(set_overwrite::Subject::Role(role)) => Subject::Role(*role),
                    Some(set_overwrite::Subject::Member(member)) => match key(member) {
                        Ok(member) => Subject::Member(member),
                        Err(_) => return false,
                    },
                    None => return false,
                };
                let was = set.and_then(|set| set.get(&subject)).copied();
                let was = was.unwrap_or_default();
                let is = after.set_in(place).and_then(|set| set.get(&subject));
                let is = is.copied().unwrap_or_default();
                // Allowed, denied or neither: each bit is one thing.
                let changed = was.allow.0 ^ is.allow.0 | was.deny.0 ^ is.deny.0;
                let bits = Permissions(changed);
                broke = self.judge(who, |c| {
                    if let Place::Channel(id) = place {
                        c.follow_no_more(id);
                    }
                    if let Some(set) = c.set_in_mut(place) {
                        write_bits(set, subject, is, bits);
                    }
                });
            }
            PbChange::EditChannel(c) => {
                let id = c.channel;
                let (Some(was), Some(is)) = (before.channels.get(&id), after.channels.get(&id))
                else {
                    return false;
                };
                let mut next = self.state.clone();
                let Some(moved) = next.channels.get_mut(&id) else {
                    return false;
                };
                if was.category != is.category {
                    moved.category = is.category;
                }
                if was.synced != is.synced {
                    moved.synced = is.synced;
                }
                moved.synced &= moved.category.is_some();
                let from = self.state.overwrites_of(&self.state.channels[&id]);
                let to = next.overwrites_of(&next.channels[&id]);
                let may = self.state.may_set(by, from, to).is_ok();
                broke = !may || self.state.opens(&self.hidden(by, barred), &next);
                if !broke {
                    self.state = next;
                }
            }
            PbChange::SetMemberRoles(c) => {
                let Ok(member) = key(&c.member) else {
                    return false;
                };
                let roles = |c: &Community| c.members.get(&member).map(|m| m.roles.clone());
                let (Some(was), Some(is)) = (roles(before), roles(after)) else {
                    return false;
                };
                let whole = |c: &mut Community| {
                    if let Some(m) = c.members.get_mut(&member) {
                        m.roles.extend(is.difference(&was));
                        m.roles
                            .retain(|role| is.contains(role) || !was.contains(role));
                    }
                };
                if !self.judge(who, whole) {
                    return false;
                }
                // What of it lets nobody in stays: given before taken, or
                // one role for another would let them in.
                broke = true;
                for &role in is.difference(&was) {
                    self.judge(who, |c| {
                        c.members.get_mut(&member).map(|m| m.roles.insert(role));
                    });
                }
                for role in was.difference(&is) {
                    self.judge(who, |c| {
                        c.members.get_mut(&member).map(|m| m.roles.remove(role));
                    });
                }
            }
            PbChange::EditRole(c) => {
                let may = |state: &Community| state.roles.get(&c.role).map(|r| r.permissions);
                let (Some(was), Some(is)) = (may(before), may(after)) else {
                    return false;
                };
                let whole = |state: &mut Community| {
                    if let Some(role) = state.roles.get_mut(&c.role) {
                        role.permissions = role.permissions.union(is.minus(was));
                        role.permissions = role.permissions.minus(was.minus(is));
                    }
                };
                // Else what it takes away stays.
                broke = self.judge(who, whole);
                if let Some(role) = self.state.roles.get_mut(&c.role) {
                    role.permissions = role.permissions.minus(was.minus(is));
                }
            }
            PbChange::DeleteRole(c) => {
                broke = self.judge(who, |state| state.drop_role(c.role));
            }
            PbChange::DeleteCategory(c) => {
                self.state.drop_category(c.category);
            }
            PbChange::AddBot(_) | PbChange::EditBot(_) => {
                let bots = after.members.iter().filter(|(_, m)| m.bot.is_some());
                for (who, _) in bots {
                    broke |= self.take_grants(before, after, (by, barred), who);
                }
            }
            // Whoever carries it, the replay judged each entry in it.
            PbChange::LostBranch(_) => {
                self.state.go_along(before, after, after.head_time, None);
                let here = |who: &PublicKey| after.members.contains_key(who);
                self.state.members.retain(|who, _| here(who));
            }
            PbChange::Join(_) => broke = true,
            _ => {}
        }
        broke
    }

    /// A bot sees what whoever granted it sees; whether more was granted.
    fn take_grants(
        &mut self,
        before: &Community,
        after: &Community,
        (by, barred): (&PublicKey, bool),
        bot: &PublicKey,
    ) -> bool {
        let mut broke = false;
        for (&id, channel) in &after.channels {
            let (was, is) = (grant(before, bot, id), grant(after, bot, id));
            if was == is {
                continue;
            }
            let here = self.state.channels.get(&id).unwrap_or(channel);
            let may = !barred && self.state.sees(by, self.state.overwrites_of(here));
            if may || !is.minus(was).contains(VIEW) {
                let member = self.state.members.get_mut(bot);
                if let Some(bot) = member.and_then(|m| m.bot.as_mut()) {
                    bot.grants.insert(id, is);
                }
            } else {
                broke = true;
            }
        }
        broke
    }

    /// Whom each channel of `real`, the log's state, is open to and
    /// shouldn't be, but for those `accepted`: people for themselves, and
    /// roles for whoever holds them.
    pub fn let_in(&self, real: &Community, accepted: &BTreeMap<Id, LetIn>) -> BTreeMap<Id, LetIn> {
        let people = People::here(real);
        let sees = Views::of(real, &people);
        let should = Views::of(&self.state, &people);
        let mut held = BTreeMap::<Id, Vec<Who>>::new();
        for (id, who) in self.held.keys() {
            held.entry(*id).or_default().push(*who);
        }
        let mut open = BTreeMap::new();
        for (&id, channel) in &real.channels {
            let mut seen = sees.viewers(real.overwrites_of(channel));
            let accepted = accepted.get(&id);
            if let Some(here) = self.state.channels.get(&id) {
                let set = self.state.overwrites_of(here);
                let mut right = match accepted {
                    Some(accepted) if !accepted.roles.is_empty() => {
                        should.allowing(&sees, &accepted.roles, set)
                    }
                    _ => should.viewers(set),
                };
                self.state.without_strangers(&people, &mut right);
                seen.remove(&right);
            }
            let mut let_in = people.rows(&seen);
            for who in held.get(&id).into_iter().flatten() {
                let_in.add(*who);
            }
            let bots = real.members.iter().filter(|(_, m)| m.bot.is_some());
            let sees = |c, bot| grant(c, bot, id).contains(VIEW);
            let bots = bots.filter(|(bot, _)| sees(real, bot) && !sees(&self.state, bot));
            let_in.people.extend(bots.map(|(bot, _)| *bot));
            if let Some(accepted) = accepted {
                let_in.people.retain(|who| !accepted.people.contains(who));
                let_in.roles.retain(|role| !accepted.roles.contains(role));
            }
            if !let_in.is_empty() {
                open.insert(id, let_in);
            }
        }
        open
    }

    /// For each channel of `open`, who made the oldest entry left out that
    /// lets anyone in there, or the invite by which that let someone join.
    pub fn opened_by(
        &self,
        real: &Community,
        open: &BTreeMap<Id, LetIn>,
    ) -> BTreeMap<Id, OpenedBy> {
        let mut entries = BTreeMap::<_, Vec<Fact>>::new();
        for (fact, made) in &self.left_out {
            entries.entry(*made).or_default().push(*fact);
        }
        // Whom to look for in each channel: those held are named already.
        let people = People::here(real);
        let mut named = BTreeMap::<Id, (u64, PublicKey)>::new();
        let mut sought = BTreeMap::new();
        for (&id, let_in) in open {
            let (mut rows, mut bots) = (people.none(), Vec::new());
            // Beside others, who joined isn't what it is about.
            let joined = |who: &Who| matches!(who, Who::Person(p) if self.joined.contains_key(p));
            let all = let_in.all().all(|who| joined(&who));
            for who in let_in.all().filter(|who| all || !joined(who)) {
                if let Some(made) = self.held.get(&(id, who)) {
                    let first = named.entry(id).or_insert(*made);
                    *first = (*first).min(*made);
                    continue;
                }
                match (who, people.at(who)) {
                    (_, Some(at)) => rows.set(at, true),
                    (Who::Person(bot), None) => bots.push(bot),
                    (Who::Holder(_), None) => {}
                }
            }
            sought.insert(id, (rows, bots));
        }
        let mut with = self.state.clone();
        let mut views = Views::of(&with, &people);
        let mut strangers = people.none();
        for (at, who) in people.members.iter().enumerate() {
            strangers.set(at, !with.members.contains_key(who));
        }
        for (made, facts) in entries {
            if sought.is_empty() {
                break;
            }
            // Only where one of these may matter is looked at again.
            let (mut all, mut channels) = (false, BTreeSet::new());
            for fact in facts {
                with.adopt(real, fact);
                match fact {
                    Fact::Role(_) => {
                        views = Views::of(&with, &people);
                        all = true;
                    }
                    Fact::Member(who) | Fact::Holds(who, _) => {
                        if let (Some(at), Some(member)) = (people.row(&who), with.members.get(&who))
                        {
                            views.hold(&with, at, &member.roles);
                            strangers.set(at, false);
                        }
                        all = true;
                    }
                    Fact::Set(Place::Channel(id), _) | Fact::Follows(id) | Fact::Granted(_, id) => {
                        channels.insert(id);
                    }
                    Fact::Set(Place::Category(category), _) => {
                        let within = with.channels.iter();
                        let within = within.filter(|(_, c)| c.category == Some(category));
                        channels.extend(within.map(|(id, _)| *id));
                    }
                }
            }
            sought.retain(|id, (rows, bots)| {
                let Some(channel) = with.channels.get(id) else {
                    return true;
                };
                if !all && !channels.contains(id) {
                    return true;
                }
                let mut seen = views.viewers(with.overwrites_of(channel));
                seen.remove(&strangers);
                let bot = |who: &PublicKey| grant(&with, who, *id).contains(VIEW);
                let found = seen.meets(rows) || bots.iter().any(bot);
                if found {
                    let first = named.entry(*id).or_insert(made);
                    *first = (*first).min(made);
                }
                !found
            });
        }
        let joins = self.joined.iter().filter_map(|(who, why)| {
            let made = self.left_out.get(&Fact::Member(*who))?;
            Some((*made, *why))
        });
        let joins: BTreeMap<_, _> = joins.collect();
        let opened = named.into_iter().map(|(id, made)| {
            let joined = joins.get(&made).copied();
            (id, OpenedBy { by: made.1, joined })
        });
        opened.collect()
    }
}

impl Community {
    /// Takes out of `seen` whoever isn't a member here.
    fn without_strangers(&self, people: &People, seen: &mut Bits) {
        for (at, who) in people.members.iter().enumerate() {
            if !self.members.contains_key(who) {
                seen.set(at, false);
            }
        }
    }

    /// A channel keeps what its category sets, for itself.
    fn follow_no_more(&mut self, channel: Id) {
        if let Some(c) = self.channels.get(&channel).filter(|c| c.synced) {
            let set = self.overwrites_of(c).clone();
            let channel = self.channels.get_mut(&channel).expect("as above");
            (channel.overwrites, channel.synced) = (set, false);
        }
    }
}

impl<'a> People<'a> {
    /// Whoever is a member of `state`, but for its owner and bots, and its
    /// roles.
    fn here(state: &'a Community) -> Self {
        let members = state.members.iter().filter(|(_, m)| m.bot.is_none());
        let members = members.map(|(key, _)| key);
        Self {
            members: members.filter(|key| !state.acts_as_owner(key)).collect(),
            roles: state.roles.keys().copied().collect(),
            gone: Vec::new(),
        }
    }

    fn none(&self) -> Bits {
        Bits::all(self.count(), false)
    }

    /// The row of someone who is a member, or who holds a role alone.
    fn at(&self, who: Who) -> Option<usize> {
        match who {
            Who::Person(who) => self.row(&who),
            Who::Holder(role) => {
                let role = self.roles.binary_search(&role).ok()?;
                Some(self.members.len() + role)
            }
        }
    }

    fn rows(&self, bits: &Bits) -> LetIn {
        let (people, roles) = (self.members.iter(), self.roles.iter());
        let held = |at: &usize| bits.has(*at);
        let people = people.enumerate().filter(|(at, _)| held(at));
        let first = self.members.len();
        let roles = roles.enumerate().filter(|(at, _)| held(&(first + at)));
        LetIn {
            people: people.map(|(_, who)| **who).collect(),
            roles: roles.map(|(_, role)| *role).collect(),
        }
    }
}

impl Views<'_> {
    /// [`Views::viewers`] of a place with `overwrites`, were it open to
    /// `roles` and whoever holds them in `real`.
    fn allowing(&self, real: &Self, roles: &BTreeSet<Id>, overwrites: &Overwrites) -> Bits {
        let mut open = overwrites.clone();
        let mut holders = self.holders.clone();
        for role in roles {
            let allowed = Overwrite {
                allow: VIEW,
                deny: Permissions::NONE,
            };
            write_bits(&mut open, Subject::Role(*role), allowed, VIEW);
            if let Some(held) = real.holders.get(role).filter(|_| *role != EVERYONE) {
                let here = holders.entry(*role).or_insert_with(|| held.clone());
                here.add(held);
            }
        }
        let views = Views {
            people: self.people,
            holders,
            base: self.base.clone(),
            administrators: self.administrators.clone(),
        };
        views.viewers(&open)
    }
}
