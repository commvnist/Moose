//! Channels an entry opened against the rules for new entries.
//!
//! A server that keeps the rules refuses such an entry, but one that
//! doesn't can give it to every app, and a replay takes it, or members would
//! part. So each app also judges the entries that came since it first could.
//! For each channel it keeps the grants made by someone who wasn't entitled
//! to: who couldn't see it themselves, those left out. While anyone sees the
//! channel who wouldn't with those left out, or would once they join or get
//! a role, what this person writes there waits, or the person sends anyway;
//! and those let in get no keys. Who that is, is asked of the log's state
//! each time, never kept. Each entry is judged once.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{Community, EVERYONE, Effect, Id, Subject};
use moose_core::keys::PublicKey;
use moose_core::permissions::{Overwrite, Permissions};
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed, opening_grant::Kind};

use crate::{Engine, Event, Outgoing};

const VIEW: Permissions = Permissions::VIEW_CHANNEL;

/// Whether entries are judged so at all. Off, nothing is judged or kept, and
/// nothing waits: the server's own refusal is what there is.
pub const HOLDS_OPENED: bool = false;

/// How a channel is open against the rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    /// Who let them in.
    pub by: PublicKey,
    /// The newest entry that let anyone in there, or may yet.
    pub sequence: u64,
    /// Who sees the channel and shouldn't.
    outside: BTreeSet<PublicKey>,
    /// Everyone who joins would see it as well.
    everyone: bool,
}

impl Opening {
    /// Who sees the channel and shouldn't.
    pub fn outside(&self) -> &BTreeSet<PublicKey> {
        &self.outside
    }

    /// Whether everyone who joins sees it as well.
    pub fn is_to_everyone(&self) -> bool {
        self.everyone
    }
}

/// What someone who wasn't entitled to changed in who sees a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grant {
    /// What is set for `who` in the channel, or was by moving it, lets them
    /// see it more than before, when it kept them out (`denied`) or left it
    /// open.
    Set { who: Subject, denied: bool },
    /// A role may do more in the whole community.
    Permissions { role: Id, bits: Permissions },
    /// A member got a role that sees it.
    Given { member: PublicKey, role: Id },
    /// A member lost a role that is kept out.
    Taken { member: PublicKey, role: Id },
}

impl Grant {
    /// Whether both are about the same: the later one goes on from there.
    fn renews(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Set { who: a, .. }, Self::Set { who: b, .. }) => a == b,
            (Self::Permissions { role: a, .. }, Self::Permissions { role: b, .. }) => a == b,
            _ => self == other,
        }
    }

    /// `old` goes on as `new`.
    fn rekey(&mut self, old: &PublicKey, new: PublicKey) {
        match self {
            Self::Set {
                who: Subject::Member(member),
                ..
            }
            | Self::Given { member, .. }
            | Self::Taken { member, .. }
                if member == old =>
            {
                *member = new;
            }
            _ => {}
        }
    }
}

/// A [`Grant`], and the entry that made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Granted {
    by: PublicKey,
    sequence: u64,
    grant: Grant,
}

impl Granted {
    fn restored(g: &pb::OpeningGrant) -> Option<Self> {
        let member = || PublicKey::from_bytes(&g.member).ok();
        let who = || match g.role {
            Some(role) => Some(Subject::Role(role)),
            None => member().map(Subject::Member),
        };
        let role = g.role;
        let grant = match g.kind() {
            Kind::Unspecified => return None,
            Kind::Set | Kind::SetDenied => Grant::Set {
                who: who()?,
                denied: g.kind() == Kind::SetDenied,
            },
            Kind::Permissions => Grant::Permissions {
                role: role?,
                bits: Permissions::from_bits(g.permissions),
            },
            Kind::Given => Grant::Given {
                member: member()?,
                role: role?,
            },
            Kind::Taken => Grant::Taken {
                member: member()?,
                role: role?,
            },
        };
        Some(Self {
            by: PublicKey::from_bytes(&g.by).ok()?,
            sequence: g.sequence,
            grant,
        })
    }

    fn save(&self) -> pb::OpeningGrant {
        let none = Permissions::NONE;
        let (kind, member, role, bits) = match self.grant {
            Grant::Set { who, denied } => {
                let kind = if denied { Kind::SetDenied } else { Kind::Set };
                match who {
                    Subject::Member(member) => (kind, Some(member), None, none),
                    Subject::Role(role) => (kind, None, Some(role), none),
                }
            }
            Grant::Permissions { role, bits } => (Kind::Permissions, None, Some(role), bits),
            Grant::Given { member, role } => (Kind::Given, Some(member), Some(role), none),
            Grant::Taken { member, role } => (Kind::Taken, Some(member), Some(role), none),
        };
        pb::OpeningGrant {
            sequence: self.sequence,
            by: self.by.to_vec(),
            kind: kind.into(),
            member: member.map(|m| m.to_vec()).unwrap_or_default(),
            role,
            permissions: bits.0,
        }
    }
}

/// What is set for someone about seeing a channel.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Denied,
    Open,
    Allowed,
}

/// What is set for `who` in `channel`; for a bot, by its own grants.
fn level(c: &Community, channel: Id, who: &Subject) -> Level {
    if let Some(member) = bot(c, who) {
        return if sees(c, member, channel) {
            Level::Allowed
        } else {
            Level::Open
        };
    }
    let set = c.channels.get(&channel);
    match set.and_then(|ch| c.overwrites_of(ch).get(who)) {
        Some(o) if o.allow.contains(VIEW) => Level::Allowed,
        Some(o) if o.deny.contains(VIEW) => Level::Denied,
        _ => Level::Open,
    }
}

fn bot<'a>(c: &Community, who: &'a Subject) -> Option<&'a PublicKey> {
    match who {
        Subject::Member(member) if c.members.get(member)?.bot.is_some() => Some(member),
        _ => None,
    }
}

fn sees(c: &Community, member: &PublicKey, channel: Id) -> bool {
    let permissions = c.channel_permissions(member, channel, c.head_time);
    permissions.contains(VIEW)
}

/// Whether someone who holds `role` alone sees `channel`.
fn role_sees(c: &Community, role: Id, channel: Id) -> bool {
    c.role_permissions(role, channel).contains(VIEW)
}

/// The category `channel` takes what is set from, or none: its own.
fn follows(c: &Community, channel: Id) -> Option<Id> {
    let ch = c.channels.get(&channel)?;
    ch.category.filter(|_| ch.synced)
}

/// Who sees a channel by right: with some grants left out.
struct Rightful<'a> {
    c: &'a Community,
    overwrites: Cow<'a, BTreeMap<Subject, Overwrite>>,
    without: &'a [Granted],
}

impl<'a> Rightful<'a> {
    fn new(c: &'a Community, channel: Id, without: &'a [Granted]) -> Option<Self> {
        let mut overwrites = Cow::Borrowed(c.overwrites_of(c.channels.get(&channel)?));
        for g in without {
            if let Grant::Set { who, denied } = g.grant {
                let set = overwrites.to_mut().entry(who).or_default();
                set.allow = set.allow.minus(VIEW);
                if denied {
                    set.deny = set.deny.union(VIEW);
                }
            }
        }
        Some(Self {
            c,
            overwrites,
            without,
        })
    }

    fn denies(&self, role: Id) -> bool {
        let set = self.overwrites.get(&Subject::Role(role));
        set.is_some_and(|o| o.deny.contains(VIEW))
    }

    fn permissions(&self, role: Id) -> Option<Permissions> {
        let all = self.c.roles.get(&role)?.permissions;
        let left_out = self.without.iter().filter_map(|g| match g.grant {
            Grant::Permissions { role: of, bits } if of == role => Some(bits),
            _ => None,
        });
        Some(left_out.fold(all, Permissions::minus))
    }

    fn sees(&self, member: &PublicKey) -> bool {
        let who = Subject::Member(*member);
        if bot(self.c, &who).is_some() {
            // It has what it was granted, and nothing by a role.
            let set = |g: &Granted| matches!(g.grant, Grant::Set { who: to, .. } if to == who);
            return !self.without.iter().any(set);
        }
        let Some(m) = self.c.members.get(member) else {
            return false;
        };
        let mut roles = Cow::Borrowed(&m.roles);
        for g in self.without {
            match g.grant {
                Grant::Given { member: to, role } if to == *member => {
                    roles.to_mut().remove(&role);
                }
                Grant::Taken { member: of, role } if of == *member => {
                    roles.to_mut().insert(role);
                }
                _ => {}
            }
        }
        self.would_see(Some(member), &roles)
    }

    /// Whether someone who holds `role` alone does.
    fn role_sees(&self, role: Id) -> bool {
        let held = Some(role).filter(|&role| role != EVERYONE);
        self.would_see(None, &held.into_iter().collect())
    }

    fn would_see(&self, who: Option<&PublicKey>, roles: &BTreeSet<Id>) -> bool {
        let permissions = |role| self.permissions(role);
        self.c.would_see(who, roles, permissions, &self.overwrites)
    }
}

/// How `channel` is open by `grants`, if they let anyone in.
fn opening(c: &Community, channel: Id, grants: &[Granted]) -> Option<Opening> {
    let newest = grants.last()?;
    let right = Rightful::new(c, channel, grants)?;
    let members = c.members.keys().filter(|m| sees(c, m, channel));
    let outside: BTreeSet<_> = members.filter(|m| !right.sees(m)).copied().collect();
    let roles = c.roles.keys().copied();
    let roles = roles.filter(|&r| role_sees(c, r, channel) && !right.role_sees(r));
    let roles: Vec<Id> = roles.collect();
    if outside.is_empty() && roles.is_empty() {
        return None;
    }
    // Named is who let anyone in: a newer grant may be to someone who saw
    // it anyway.
    let lets_in = |g: &&Granted| {
        let right = Rightful::new(c, channel, std::slice::from_ref(*g));
        right.is_some_and(|right| {
            outside.iter().any(|m| !right.sees(m)) || roles.iter().any(|&r| !right.role_sees(r))
        })
    };
    let by = grants.iter().rev().find(lets_in).unwrap_or(newest).by;
    Some(Opening {
        by,
        sequence: newest.sequence,
        everyone: roles.contains(&EVERYONE),
        outside,
    })
}

/// Leaves out the grants that ended.
fn drop_ended(c: &Community, channel: Id, grants: &mut Vec<Granted>) {
    let holds = |m: &PublicKey, role: &Id| c.members.get(m).map(|m| m.roles.contains(role));
    grants.retain_mut(|g| match &mut g.grant {
        Grant::Set { who, denied } => {
            let before = if *denied { Level::Denied } else { Level::Open };
            level(c, channel, who) > before
        }
        Grant::Permissions { role, bits } => {
            let all = c
                .roles
                .get(role)
                .map_or(Permissions::NONE, |r| r.permissions);
            *bits = Permissions(bits.0 & all.0);
            !bits.is_empty() && role_sees(c, *role, channel)
        }
        Grant::Given { member, role } => {
            holds(member, role) == Some(true) && role_sees(c, *role, channel)
        }
        Grant::Taken { .. } => true,
    });
    let left = grants.clone();
    let right = Rightful::new(c, channel, &left);
    grants.retain(|g| match &g.grant {
        Grant::Taken { member, role } => {
            holds(member, role) == Some(false) && right.as_ref().is_some_and(|r| r.denies(*role))
        }
        _ => true,
    });
}

/// A channel as an entry finds it.
struct Before {
    /// Whether the entry's author may let people in there.
    right: bool,
    /// Whether anyone was let in.
    waited: bool,
    /// What is set there, and for whom.
    levels: BTreeMap<Subject, Level>,
    follows: Option<Id>,
}

/// What [`Engine::judge_opening`] finds before an entry is applied.
#[derive(Default)]
pub(crate) struct Judged {
    /// Those with grants, or that the entry's author may not open.
    channels: BTreeMap<Id, Before>,
    /// The roles of whomever the entry may give or take one.
    roles: BTreeMap<PublicKey, BTreeSet<Id>>,
    /// The role it edits, and what that may do.
    edited: Option<(Id, Permissions)>,
}

impl Judged {
    /// What the entry granted in `channel`.
    fn granted(
        &self,
        c: &Community,
        channel: Id,
        before: &Before,
        joined: Option<PublicKey>,
    ) -> Vec<Grant> {
        let set = c.channels.get(&channel).map(|ch| c.overwrites_of(ch));
        let set = set.into_iter().flat_map(BTreeMap::keys);
        let subjects = before.levels.keys().chain(set).copied();
        let subjects: BTreeSet<_> = subjects.chain(joined.map(Subject::Member)).collect();
        let raised = subjects.into_iter().filter_map(|who| {
            let was = before.levels.get(&who).copied().unwrap_or(Level::Open);
            let denied = was == Level::Denied;
            (level(c, channel, &who) > was).then_some(Grant::Set { who, denied })
        });
        let mut grants: Vec<_> = raised.collect();
        if let Some((role, was)) = self.edited
            && let Some(is) = c.roles.get(&role).map(|r| r.permissions)
            && role_sees(c, role, channel)
        {
            let sees = VIEW.union(Permissions::ADMINISTRATOR);
            let bits = Permissions(is.minus(was).0 & sees.0);
            let grant = Grant::Permissions { role, bits };
            let by = c.owner;
            let sequence = c.head_sequence;
            let only = [Granted {
                by,
                sequence,
                grant,
            }];
            if Rightful::new(c, channel, &only).is_some_and(|right| !right.role_sees(role)) {
                grants.push(grant);
            }
        }
        for (&member, was) in &self.roles {
            let Some(is) = c.members.get(&member).map(|m| &m.roles) else {
                continue;
            };
            let lets_in = |role: &&Id| {
                level(c, channel, &Subject::Role(**role)) == Level::Allowed
                    || role_sees(c, **role, channel) && !role_sees(c, EVERYONE, channel)
            };
            let given = is.difference(was).filter(lets_in);
            grants.extend(given.map(|&role| Grant::Given { member, role }));
            let kept_out = |role: &&Id| {
                before.levels.get(&Subject::Role(**role)) == Some(&Level::Denied)
                    && sees(c, &member, channel)
            };
            let taken = was.difference(is).filter(kept_out);
            grants.extend(taken.map(|&role| Grant::Taken { member, role }));
        }
        grants
    }
}

pub(crate) struct Openings {
    /// [`HOLDS_OPENED`]; this module's tests say it themselves.
    on: bool,
    /// The log sequence from which entries are judged; 0: none yet.
    pub(crate) judges_from: u64,
    /// Up to where they were (exclusive).
    judged_to: u64,
    /// For each channel, the grants there by those who weren't entitled to,
    /// the newest last.
    grants: BTreeMap<Id, Vec<Granted>>,
    /// For each channel, the entry up to which the person sent anyway: what
    /// was granted up to there counts as by right.
    anyway: BTreeMap<Id, u64>,
}

impl Default for Openings {
    fn default() -> Self {
        Self::new(HOLDS_OPENED || cfg!(test))
    }
}

impl Openings {
    fn new(on: bool) -> Self {
        Self {
            on,
            judges_from: 0,
            judged_to: 0,
            grants: BTreeMap::new(),
            anyway: BTreeMap::new(),
        }
    }

    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        Self::restored_as(HOLDS_OPENED || cfg!(test), state)
    }

    fn restored_as(on: bool, state: &pb::ClientState) -> Self {
        if !on {
            return Self::new(false);
        }
        let grants = |o: &pb::ChannelOpening| {
            let grants: Option<_> = o.grants.iter().map(Granted::restored).collect();
            Some((o.channel, grants?))
        };
        let grants: Option<_> = state.openings.iter().map(grants).collect();
        let anyway = state.opened_anyway.iter();
        Self {
            on,
            judges_from: state.judges_from,
            // What can't be read is judged again.
            judged_to: if grants.is_some() { state.judged_to } else { 0 },
            grants: grants.unwrap_or_default(),
            anyway: anyway.map(|o| (o.channel, o.sequence)).collect(),
        }
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        state.judges_from = self.judges_from;
        state.judged_to = self.judged_to;
        let grants = self.grants.iter();
        state.openings = grants
            .map(|(&channel, grants)| pb::ChannelOpening {
                channel,
                grants: grants.iter().map(Granted::save).collect(),
            })
            .collect();
        let anyway = self.anyway.iter();
        state.opened_anyway = anyway
            .map(|(&channel, &sequence)| pb::OpenedAnyway { channel, sequence })
            .collect();
    }

    /// Whether the entry `sequence` is still to be judged.
    fn judges(&self, sequence: u64) -> bool {
        self.judges_from != 0 && sequence >= self.judges_from.max(self.judged_to)
    }

    /// The log is known up to `head`: what comes after is judged.
    pub(crate) fn start(&mut self, head: u64) {
        if self.on && self.judges_from == 0 {
            self.judges_from = head + 1;
        }
    }

    fn in_channel(&self, channel: Id) -> &[Granted] {
        self.grants.get(&channel).map_or(&[], Vec::as_slice)
    }
}

/// Whether `change` can say anew who sees a channel, or who is a member.
fn moves_sight(change: &Change) -> bool {
    !matches!(
        change,
        Change::Unban(_)
            | Change::SetNickname(_)
            | Change::DeleteMessage(_)
            | Change::UpdateIdentity(_)
            | Change::CreateInvite(_)
            | Change::RevokeInvite(_)
    )
}

/// Whether `change` can let a member into a channel there is.
fn lets_in(change: &Change) -> bool {
    matches!(
        change,
        Change::SetOverwrite(_)
            | Change::EditChannel(_)
            | Change::SetMemberRoles(_)
            | Change::EditRole(_)
            | Change::DeleteRole(_)
            | Change::AddBot(_)
            | Change::EditBot(_)
    )
}

impl Engine {
    /// Judges `signed`, the next of the log, before it is applied; `entry`
    /// is what it holds.
    pub(crate) fn judge_opening(&self, signed: &Signed, entry: &pb::CommunityEntry) -> Judged {
        let mut judged = Judged::default();
        let judges = self.openings.judges(entry.sequence);
        let Some(c) = self.community.as_ref().filter(|_| judges) else {
            return judged;
        };
        let Some(change) = entry.change.as_ref().filter(|c| moves_sight(c)) else {
            return judged;
        };
        let lets_in = lets_in(change);
        if !lets_in && self.openings.grants.is_empty() {
            return judged;
        }
        let against = c.opened_against_rules(signed);
        let author = PublicKey::from_bytes(&entry.author).ok();
        let author = author.filter(|a| c.members.contains_key(a));
        let bot = match change {
            Change::EditBot(edit) => PublicKey::from_bytes(&edit.bot).ok(),
            _ => None,
        };
        for (&channel, ch) in &c.channels {
            let grants = self.openings.in_channel(channel);
            if !lets_in && grants.is_empty() {
                continue;
            }
            let right = Rightful::new(c, channel, grants);
            let right = !against.contains(&channel)
                && author.is_some_and(|a| {
                    sees(c, &a, channel) && right.is_some_and(|right| right.sees(&a))
                });
            if right && grants.is_empty() {
                continue;
            }
            let named = grants.iter().filter_map(|g| match g.grant {
                Grant::Set { who, .. } => Some(who),
                _ => None,
            });
            let named = named.chain(bot.map(Subject::Member));
            let subjects = c.overwrites_of(ch).keys().copied().chain(named);
            let before = Before {
                right,
                waited: opening(c, channel, grants).is_some(),
                levels: subjects.map(|s| (s, level(c, channel, &s))).collect(),
                follows: follows(c, channel),
            };
            judged.channels.insert(channel, before);
        }
        match change {
            Change::SetMemberRoles(set) => {
                let member = PublicKey::from_bytes(&set.member).ok();
                let known = member.and_then(|m| Some((m, c.members.get(&m)?.roles.clone())));
                judged.roles.extend(known);
            }
            Change::DeleteRole(gone) => {
                let held = c
                    .members
                    .iter()
                    .filter(|(_, m)| m.roles.contains(&gone.role));
                judged.roles = held.map(|(member, m)| (*member, m.roles.clone())).collect();
            }
            Change::EditRole(edit) => {
                let role = c.roles.get(&edit.role);
                judged.edited = role.map(|r| (edit.role, r.permissions));
            }
            _ => {}
        }
        judged
    }

    /// After an entry: keeps what it granted against the rules, and leaves
    /// out what it ended or settled. Answers the channels where nobody is
    /// let in any longer.
    pub(crate) fn openings_after(
        &mut self,
        entry: &pb::CommunityEntry,
        effect: &Effect,
        judged: Judged,
    ) -> Vec<Id> {
        if !self.openings.judges(entry.sequence) {
            return Vec::new();
        }
        let Openings {
            judged_to,
            grants,
            anyway,
            ..
        } = &mut *self.openings;
        *judged_to = entry.sequence + 1;
        let (Some(c), Ok(by)) = (&self.community, PublicKey::from_bytes(&entry.author)) else {
            return Vec::new();
        };
        anyway.retain(|channel, _| c.channels.contains_key(channel));
        let joined = match effect {
            Effect::MemberJoined(member) => Some(*member),
            _ => None,
        };
        let mut settled = Vec::new();
        for (&channel, before) in &judged.channels {
            let mut kept = grants.remove(&channel).unwrap_or_default();
            if let Effect::IdentityRotated { old, new } = effect {
                kept.iter_mut().for_each(|g| g.grant.rekey(old, *new));
            } else if before.right {
                // What they set is by right, and all of it where they put
                // the channel under what is set elsewhere.
                let moved = matches!(entry.change, Some(Change::EditChannel(_)))
                    && follows(c, channel) != before.follows;
                kept.retain(|g| match &g.grant {
                    Grant::Set { who, .. } => {
                        !moved && before.levels.get(who) == Some(&level(c, channel, who))
                    }
                    _ => true,
                });
            } else if anyway.get(&channel).is_none_or(|&to| entry.sequence > to) {
                for mut grant in judged.granted(c, channel, before, joined) {
                    let earlier = kept.iter().position(|g| g.grant.renews(&grant));
                    let earlier = earlier.map(|at| kept.remove(at).grant);
                    match (&mut grant, earlier) {
                        (Grant::Set { denied, .. }, Some(Grant::Set { denied: was, .. })) => {
                            *denied |= was;
                        }
                        (
                            Grant::Permissions { bits, .. },
                            Some(Grant::Permissions { bits: was, .. }),
                        ) => *bits = bits.union(was),
                        _ => {}
                    }
                    let sequence = entry.sequence;
                    kept.push(Granted {
                        by,
                        sequence,
                        grant,
                    });
                }
            }
            drop_ended(c, channel, &mut kept);
            if before.waited && opening(c, channel, &kept).is_none() {
                settled.push(channel);
            }
            if !kept.is_empty() {
                grants.insert(channel, kept);
            }
        }
        settled
    }

    /// Whether `next`, queued in `channel`, waits for the person while
    /// someone is let in there: words they wrote. A deletion takes words
    /// away, an edit of a message deleted since says none, and the rest
    /// carries none.
    fn may_wait(&self, channel: Id, next: &Outgoing) -> bool {
        matches!(next, Outgoing::Text(text)
            if text.deletes.is_empty() && !self.says_nothing(channel, text))
    }

    /// Whether it does now.
    pub(crate) fn waits_for_person(&self, channel: Id, next: &Outgoing) -> bool {
        self.may_wait(channel, next) && self.opening(channel).is_some()
    }

    /// Puts what doesn't wait for the person before what does in `channel`'s
    /// queue, each in its order.
    pub(crate) fn pass_waiting(&mut self, channel: Id) {
        if self.opening(channel).is_none() {
            return;
        }
        let Some(ch) = self.channels.get(&channel) else {
            return;
        };
        let queued = ch.outbox.iter();
        let waits: Vec<bool> = queued.map(|o| self.may_wait(channel, o)).collect();
        if waits.is_sorted() {
            return;
        }
        let ch = self.channels.get_mut(&channel).expect("as above");
        let mut waits = waits.into_iter();
        let (held, next): (Vec<_>, Vec<_>) =
            (ch.outbox.drain(..)).partition(|_| waits.next().expect("one for each"));
        ch.outbox.extend(next.into_iter().chain(held));
    }

    /// How `channel` is open against the rules, where what is written there
    /// waits for that.
    pub fn opening(&self, channel: Id) -> Option<Opening> {
        let grants = self.openings.in_channel(channel);
        opening(self.community.as_ref()?, channel, grants)
    }

    /// Whether `member` is in `channel` only as someone was let in so.
    pub(crate) fn let_in(&self, channel: Id, member: &PublicKey) -> bool {
        let grants = self.openings.in_channel(channel);
        let Some(c) = self.community.as_ref().filter(|_| !grants.is_empty()) else {
            return false;
        };
        let right = Rightful::new(c, channel, grants);
        sees(c, member, channel) && right.is_some_and(|right| !right.sees(member))
    }

    /// The person chose to send in `channel` though the entries up to
    /// `sequence` opened it; one that opens it later asks again.
    pub fn send_anyway(&mut self, channel: Id, sequence: u64, now_ms: u64) {
        self.set_time(now_ms);
        if self.opening(channel).is_none_or(|o| o.sequence != sequence) {
            return;
        }
        self.openings.anyway.insert(channel, sequence);
        self.openings.grants.remove(&channel);
        self.keep(crate::Keep::State);
        self.events.push(Event::CommunityChanged);
        self.sync_channel(channel);
        self.pump();
    }
}

#[cfg(test)]
mod tests {
    use moose_core::community::sign_card;
    use moose_core::keys::SigningKey;
    use moose_proto::Message as _;
    use moose_proto::v1::set_overwrite::{Subject, Target};

    use super::*;
    use crate::names_keys::{Read, document_for};

    /// Sets what `who` may do about seeing `channel`.
    fn sight(channel: Id, who: Subject, allow: bool) -> Change {
        let view = Permissions::VIEW_CHANNEL.0;
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(Target::Channel(channel)),
            subject: Some(who),
            allow: if allow { view } else { 0 },
            deny: if allow { 0 } else { view },
        })
    }

    fn member(who: &SigningKey) -> Subject {
        Subject::Member(who.public().to_vec())
    }

    /// The owner's app, a channel only the owner sees, and Mallory, who
    /// manages roles.
    fn private() -> (Read, SigningKey, SigningKey) {
        let mut r = Read::owned();
        let (by, mallory) = (r.owner_key(), SigningKey::generate());
        r.admit(&mallory);
        let role = Change::CreateRole(pb::CreateRole {
            name: "Keepers".into(),
            permissions: Permissions::MANAGE_ROLES.0,
            ..Default::default()
        });
        r.write(&by, role, None);
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: mallory.public().to_vec(),
            roles: vec![r.log().head_sequence],
        });
        r.write(&by, given, None);
        r.write(&by, sight(r.channel, Subject::Role(EVERYONE), false), None);
        let head = r.log().head_sequence;
        r.e.openings.start(head);
        // Nothing waits for word of the moderators.
        r.e.attestations_failed();
        r.e.attest_failed();
        (r, by, mallory)
    }

    fn says(r: &mut Read, body: &str) {
        let (channel, now) = (r.channel, r.e.now_ms);
        r.e.send_text(channel, body, now);
    }

    #[test]
    fn what_is_written_in_a_channel_opened_unseen_waits_for_the_person() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.e.opening(channel).unwrap();
        assert_eq!(first.by, mallory.public());
        assert_eq!(first.sequence, r.log().head_sequence);
        says(&mut r, "secret");
        assert!(r.send_queued(99).is_none());
        // Mallory sees it now, and so sets who does by the rules.
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert_eq!(r.e.opening(channel), Some(first.clone()));
        // Not for another entry than the one shown.
        let now = r.e.now_ms;
        r.e.send_anyway(channel, first.sequence - 1, now);
        assert!(r.send_queued(99).is_none());
        r.e.send_anyway(channel, first.sequence, now);
        let (sent, _) = r.send_queued(99).unwrap();
        assert_eq!(sent.channel, channel);
        r.accept(1, now / 1_000);

        // Kept through a restart, and only for that entry.
        assert_eq!(r.e.opening(channel), None);
        agrees(&r);
        r.e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();

        r.write(&by, sight(channel, member(&mallory), false), None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
    }

    #[test]
    fn a_channel_opened_twice_asks_again_and_lets_neither_in() {
        let (mut r, by, mallory) = private();
        let (channel, nina) = (r.channel, SigningKey::generate());
        r.admit(&nina);
        let roles = r.log().members[&mallory.public()].roles.iter();
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.public().to_vec(),
            roles: roles.copied().collect(),
        });
        r.write(&by, given, None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let (first, now) = (r.e.opening(channel).unwrap().sequence, r.e.now_ms);
        r.write(&nina, sight(channel, member(&nina), true), None);
        let second = r.e.opening(channel).unwrap();
        assert_eq!(second.by, nina.public());
        assert!(second.sequence > first);
        // Whom the first let in saw it when the second came, but not by right.
        assert!(r.e.let_in(channel, &mallory.public()));
        assert!(r.e.let_in(channel, &nina.public()));
        assert!(!r.e.let_in(channel, &by.public()));

        // Sent anyway after one, the person is asked again after the next.
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.admit(&nina);
        let roles = r.log().members[&mallory.public()].roles.iter();
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.public().to_vec(),
            roles: roles.copied().collect(),
        });
        r.write(&by, given, None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.e.opening(channel).unwrap().sequence;
        r.e.send_anyway(channel, first, now);
        assert_eq!(r.e.opening(channel), None);
        r.write(&nina, sight(channel, member(&nina), true), None);
        assert_eq!(r.e.opening(channel).unwrap().by, nina.public());
    }

    #[test]
    fn who_saw_a_channel_before_settles_who_sees_it() {
        let (mut r, by, mallory) = private();
        let (channel, bob) = (r.channel, SigningKey::generate());
        r.admit(&bob);
        r.write(&by, sight(channel, member(&mallory), false), None);
        let everyone = Subject::Role(EVERYONE);
        r.write(&mallory, sight(channel, everyone.clone(), true), None);
        let opened = r.e.opening(channel).unwrap();
        assert!(opened.outside.contains(&bob.public()));
        assert!(r.e.let_in(channel, &bob.public()));
        assert!(!r.e.let_in(channel, &by.public()));
        says(&mut r, "secret");
        // It names nobody anew: Bob saw it as much before.
        r.write(&by, sight(channel, everyone.clone(), true), None);
        assert!(r.e.opening(channel).is_some());
        // Bob is meant to see it, but not whoever joins.
        r.write(&by, sight(channel, member(&bob), true), None);
        assert!(!r.e.let_in(channel, &bob.public()));
        let waits = r.e.opening(channel).unwrap();
        assert!(waits.outside().is_empty() && waits.is_to_everyone());
        assert!(r.send_queued(99).is_none());
        let entry = r.signed(&by, sight(channel, everyone, false), None);
        // What waited there goes on.
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
        assert!(r.send_queued(99).is_some());
    }

    fn role(r: &mut Read, by: &SigningKey, holders: &[&SigningKey]) -> Id {
        let new = Change::CreateRole(pb::CreateRole {
            name: "Readers".into(),
            ..Default::default()
        });
        r.write(by, new, None);
        let role = r.log().head_sequence;
        for who in holders {
            let held = r.log().members[&who.public()].roles.iter().copied();
            gives(r, by, who, held.chain([role]).collect());
        }
        role
    }

    fn gives(r: &mut Read, by: &SigningKey, who: &SigningKey, roles: Vec<Id>) {
        let member = who.public().to_vec();
        let given = Change::SetMemberRoles(pb::SetMemberRoles { member, roles });
        r.write(by, given, None);
    }

    /// As the page writes it: all that is set for `who` at once.
    fn sets(channel: Id, who: Subject, allow: Permissions, deny: Permissions) -> Change {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(Target::Channel(channel)),
            subject: Some(who),
            allow: allow.0,
            deny: deny.0,
        })
    }

    /// [`private`], where Mallory let herself and Eve in, and the owner has
    /// written since.
    fn two_let_in() -> (Read, SigningKey, SigningKey, SigningKey) {
        let (mut r, by, mallory) = private();
        let (channel, eve) = (r.channel, SigningKey::generate());
        r.admit(&eve);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        r.write(&mallory, sight(channel, member(&eve), true), None);
        says(&mut r, "secret");
        (r, by, mallory, eve)
    }

    /// What waits goes to nobody the owner didn't take out.
    fn waits_for(r: &mut Read, who: &[&SigningKey]) {
        let left = r.e.opening(r.channel).expect("it still waits");
        assert_eq!(left.outside, who.iter().map(|w| w.public()).collect());
        assert!(r.send_queued(99).is_none());
    }

    #[test]
    fn taking_out_one_of_two_lets_nothing_go_to_the_other() {
        let (mut r, by, mallory, eve) = two_let_in();
        let (channel, none) = (r.channel, Permissions::NONE);
        r.write(&by, sets(channel, member(&mallory), none, none), None);
        waits_for(&mut r, &[&eve]);
        // Nor does it change anything that she may do less there.
        let (view, files) = (Permissions::VIEW_CHANNEL, Permissions::ATTACH_FILES);
        r.write(&by, sets(channel, member(&eve), view, files), None);
        waits_for(&mut r, &[&eve]);
        r.e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        assert!(r.e.let_in(channel, &eve.public()));
        let entry = r.signed(&by, sets(channel, member(&eve), none, none), None);
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn changing_what_one_of_two_may_do_lets_nothing_go() {
        let (mut r, by, mallory, eve) = two_let_in();
        let (view, files) = (Permissions::VIEW_CHANNEL, Permissions::ATTACH_FILES);
        r.write(&by, sets(r.channel, member(&eve), view, files), None);
        waits_for(&mut r, &[&mallory, &eve]);
        let bob = SigningKey::generate();
        r.admit(&bob);
        // Letting in somebody else says nothing of them either.
        r.write(&by, sight(r.channel, member(&bob), true), None);
        waits_for(&mut r, &[&mallory, &eve]);
        assert!(!r.e.let_in(r.channel, &bob.public()));
    }

    #[test]
    fn whoever_is_newly_allowed_is_entitled_while_that_stands() {
        let (mut r, by, mallory, eve) = two_let_in();
        let channel = r.channel;
        r.write(&by, sight(channel, member(&mallory), false), None);
        let readers = role(&mut r, &by, &[&eve]);
        waits_for(&mut r, &[&eve]);
        let readers = Subject::Role(readers);
        r.write(&by, sight(channel, readers.clone(), true), None);
        assert_eq!(r.e.opening(channel), None);
        assert!(!r.e.let_in(channel, &eve.public()));
        r.e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        // Out of that again, she still sees it as Mallory let her in.
        let clear = sets(
            channel,
            readers.clone(),
            Permissions::NONE,
            Permissions::NONE,
        );
        r.write(&by, clear, None);
        assert_eq!(r.e.opening(channel).unwrap().outside, [eve.public()].into());
        // The same once the role is taken from her.
        r.write(&by, sight(channel, readers, true), None);
        assert_eq!(r.e.opening(channel), None);
        gives(&mut r, &by, &eve, vec![]);
        assert_eq!(r.e.opening(channel).unwrap().outside, [eve.public()].into());
        // Taken out and let in by the owner, she sees it by right.
        let clear = sets(channel, member(&eve), Permissions::NONE, Permissions::NONE);
        r.write(&by, clear, None);
        assert_eq!(r.e.opening(channel), None);
        r.write(&by, sight(channel, member(&eve), true), None);
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn whoever_was_let_in_by_a_role_and_for_themselves_is_out_once_both_are_gone() {
        let (mut r, by, mallory) = private();
        let (channel, eve, dana) = (r.channel, SigningKey::generate(), SigningKey::generate());
        r.admit(&eve);
        r.admit(&dana);
        let readers = Subject::Role(role(&mut r, &by, &[&eve, &dana]));
        r.write(&mallory, sight(channel, readers.clone(), true), None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        r.write(&mallory, sight(channel, member(&eve), true), None);
        says(&mut r, "secret");
        r.write(&by, sight(channel, member(&mallory), false), None);
        waits_for(&mut r, &[&eve, &dana]);
        let none = Permissions::NONE;
        r.write(&by, sets(channel, member(&eve), none, none), None);
        waits_for(&mut r, &[&eve, &dana]);
        // Dana is kept out for herself, the role still lets Eve in.
        r.write(&by, sight(channel, member(&dana), false), None);
        waits_for(&mut r, &[&eve]);
        // One change of the role settles it for all who hold it.
        r.write(&by, sets(channel, readers.clone(), none, none), None);
        assert_eq!(r.e.opening(channel), None);
        // What the owner allows the role, all who hold it see by right.
        r.write(&by, sight(channel, readers, true), None);
        r.write(&by, sets(channel, member(&dana), none, none), None);
        assert_eq!(r.e.opening(channel), None);
    }

    /// Dana reads there by a role; Mallory opens the channel to everyone.
    #[test]
    fn whoever_loses_what_let_them_read_there_sees_it_by_what_was_opened() {
        let (mut r, by, mallory) = private();
        let (channel, dana) = (r.channel, SigningKey::generate());
        r.admit(&dana);
        let readers = role(&mut r, &by, &[&dana]);
        r.write(&by, sight(channel, Subject::Role(readers), true), None);
        let everyone = Subject::Role(EVERYONE);
        r.write(&mallory, sight(channel, everyone.clone(), true), None);
        says(&mut r, "secret");
        waits_for(&mut r, &[&mallory]);
        gives(&mut r, &by, &dana, vec![]);
        waits_for(&mut r, &[&mallory, &dana]);
        r.write(&by, sight(channel, member(&mallory), false), None);
        waits_for(&mut r, &[&dana]);
        gives(&mut r, &by, &dana, vec![readers]);
        // With the way everyone had closed, the readers stay by right.
        r.write(&by, sight(channel, member(&dana), true), None);
        r.write(&by, sight(channel, everyone, false), None);
        assert_eq!(r.e.opening(channel), None);
        assert!(r.send_queued(99).is_some());
    }

    #[test]
    fn an_administrator_no_more_sees_it_by_what_was_opened() {
        let (mut r, by, mallory) = private();
        let (channel, dana) = (r.channel, SigningKey::generate());
        r.admit(&dana);
        let admin = Change::EditRole(pb::EditRole {
            role: role(&mut r, &by, &[&dana]),
            permissions: Some(Permissions::ADMINISTRATOR.0),
            ..Default::default()
        });
        r.write(&by, admin, None);
        let everyone = Subject::Role(EVERYONE);
        r.write(&mallory, sight(channel, everyone, true), None);
        says(&mut r, "secret");
        waits_for(&mut r, &[&mallory]);
        gives(&mut r, &by, &dana, vec![]);
        waits_for(&mut r, &[&mallory, &dana]);
    }

    /// Open to everyone and shut again, by right, it is what it was.
    #[test]
    fn whoever_was_let_in_waits_out_what_everyone_sees_for_a_while() {
        let (mut r, by, mallory, eve) = two_let_in();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        r.write(&by, sight(channel, everyone.clone(), true), None);
        assert_eq!(r.e.opening(channel), None);
        r.write(&by, sight(channel, everyone, false), None);
        waits_for(&mut r, &[&mallory, &eve]);
    }

    #[test]
    fn what_nobody_uses_yet_is_over_once_the_owner_shuts_it() {
        let (mut r, by, mallory) = private();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        r.write(&by, sight(channel, member(&mallory), false), None);
        r.write(&mallory, sight(channel, everyone.clone(), true), None);
        says(&mut r, "secret");
        waits_for(&mut r, &[]);
        // Whoever joins would see it.
        r.write(
            &by,
            sets(
                channel,
                member(&mallory),
                Permissions::NONE,
                Permissions::VIEW_CHANNEL,
            ),
            None,
        );
        waits_for(&mut r, &[]);
        r.write(&by, sight(channel, everyone, false), None);
        assert_eq!(r.e.opening(channel), None);
        assert!(r.send_queued(99).is_some());
    }

    #[test]
    fn a_channel_is_as_before_once_whoever_was_let_in_is_gone() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
        let kick = pb::Kick {
            member: mallory.public().to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::Kick(kick), None);
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn a_channel_waits_while_anyone_let_in_sees_it_and_again_once_one_is_back() {
        let (mut r, by, mallory) = private();
        let (channel, eve) = (r.channel, SigningKey::generate());
        r.admit(&eve);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        says(&mut r, "secret");
        // By the rules, as Mallory sees it now.
        r.write(&mallory, sight(channel, member(&eve), true), None);
        r.write(&mallory, Change::Leave(pb::Leave {}), None);
        assert!(r.e.opening(channel).is_some());
        assert!(r.e.let_in(channel, &eve.public()));
        assert!(r.send_queued(99).is_none());
        let entry = r.signed(&eve, Change::Leave(pb::Leave {}), None);
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
        r.join(&eve);
        assert!(r.e.opening(channel).is_some());

        // Whoever comes by someone entitled is, and settles it as well.
        let (nina, view) = (SigningKey::generate(), Subject::Role(EVERYONE));
        r.admit(&nina);
        let role = Change::CreateRole(pb::CreateRole {
            name: "Lead".into(),
            permissions: Permissions::ADMINISTRATOR.0,
            ..Default::default()
        });
        r.write(&by, role, None);
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.public().to_vec(),
            roles: vec![r.log().head_sequence],
        });
        r.write(&by, given, None);
        assert!(!r.e.let_in(channel, &nina.public()));
        assert!(r.e.opening(channel).is_some());
        // Eve isn't whom she names.
        r.write(&nina, sight(channel, view, false), None);
        assert!(r.e.opening(channel).is_some());
        r.write(&nina, sight(channel, member(&eve), false), None);
        assert_eq!(r.e.opening(channel), None);
    }

    fn kicks(who: &SigningKey) -> Change {
        Change::Kick(pb::Kick {
            member: who.public().to_vec(),
            ..Default::default()
        })
    }

    #[test]
    fn an_opening_that_is_over_is_gone_once_someone_entitled_lets_people_in() {
        let view = |permissions: Permissions| {
            Change::EditRole(pb::EditRole {
                role: EVERYONE,
                permissions: Some(permissions.0),
                ..Default::default()
            })
        };
        for kicked_first in [true, false] {
            let (mut r, by, mallory) = private();
            let (channel, nina) = (r.channel, SigningKey::generate());
            r.admit(&SigningKey::generate());
            // Hidden by what everyone may do, and from Mallory's role.
            let keepers = *r.log().members[&mallory.public()].roles.first().unwrap();
            let role = Change::EditRole(pb::EditRole {
                role: keepers,
                permissions: Some(Permissions::MANAGE_ROLES.0 | Permissions::VIEW_CHANNEL.0),
                ..Default::default()
            });
            r.write(&by, role, None);
            r.write(&by, sight(channel, Subject::Role(keepers), false), None);
            let everyone = r.log().roles[&EVERYONE].permissions;
            let seen = everyone.union(Permissions::VIEW_CHANNEL);
            let hidden = Permissions(seen.0 & !Permissions::VIEW_CHANNEL.0);
            r.write(&by, view(hidden), None);
            let clear = Change::SetOverwrite(pb::SetOverwrite {
                target: Some(Target::Channel(channel)),
                subject: Some(Subject::Role(EVERYONE)),
                ..Default::default()
            });
            r.write(&by, clear, None);
            r.write(&mallory, sight(channel, member(&mallory), true), None);
            assert!(r.e.opening(channel).is_some());
            if kicked_first {
                r.write(&by, kicks(&mallory), None);
                assert_eq!(r.e.opening(channel), None);
                assert_eq!(r.e.openings.grants.len(), 1);
            }
            r.write(&by, view(seen), None);
            if kicked_first {
                assert_eq!(r.e.opening(channel), None);
            } else {
                // She sees it still as she let herself in.
                assert!(r.e.opening(channel).is_some());
                r.write(&by, kicks(&mallory), None);
                assert_eq!(r.e.opening(channel), None);
            }
            r.admit(&nina);
            assert_eq!(r.e.opening(channel), None);
            if kicked_first {
                // Also Mallory sees it by right now.
                r.join(&mallory);
                assert_eq!(r.e.opening(channel), None);
            }
            says(&mut r, "hello");
            assert!(r.send_queued(99).is_some());
        }
    }

    #[test]
    fn a_channel_is_as_before_once_whoever_opened_it_closes_it() {
        let (mut r, _, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
        let entry = r.signed(&mallory, sight(channel, member(&mallory), false), None);
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
    }

    /// The rest of the queue goes on past what waits.
    #[test]
    fn a_deletion_and_a_key_pass_what_waits_and_the_words_keep_their_order() {
        let (mut r, _, mallory) = private();
        let (channel, now) = (r.channel, r.e.now_ms);
        says(&mut r, "before");
        r.send_queued(9).unwrap();
        r.accept(7, now / 1_000);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        says(&mut r, "one");
        says(&mut r, "two");
        let head = r.log().head_sequence;
        assert!(r.send_queued(head).is_none());
        let named = [(7, [1; 16])];
        r.e.delete_message(channel, &named, None, crate::Signing::IfNeeded, now);
        let queued = &mut r.e.channels.get_mut(&channel).unwrap().outbox;
        if let Some(Outgoing::Text(deletion)) = queued.back_mut() {
            deletion.signed = true;
        }
        queued.push_back(Outgoing::Control(pb::Content::default()));
        r.e.pass_waiting(channel);
        let bodies = |r: &Read| -> Vec<String> {
            let queued = r.e.channels[&channel].outbox.iter();
            queued
                .map(|o| match o {
                    Outgoing::Text(t) if t.deletes.is_empty() => t.body().to_owned(),
                    Outgoing::Text(_) => "deletion".into(),
                    _ => "key".into(),
                })
                .collect()
        };
        assert_eq!(bodies(&r), ["deletion", "key", "one", "two"]);
        r.e.pass_waiting(channel);
        assert_eq!(bodies(&r), ["deletion", "key", "one", "two"]);
        let (sent, _) = r.send_queued(head).unwrap();
        assert_eq!(sent.deletes.len(), 1);
    }

    #[test]
    fn a_restart_judges_only_what_came_since() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.e.opening(channel).unwrap();
        let head = r.log().head_sequence;
        let mut state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        assert_eq!(state.judged_to, head + 1);
        // What is kept counts, not the log again.
        state.openings[0].grants[0].sequence = 1;
        let restored = |state: &pb::ClientState| {
            Engine::restore(&state.encode_to_vec(), "chat.example").unwrap()
        };
        assert_eq!(restored(&state).opening(channel).unwrap().sequence, 1);
        state.openings[0].grants[0].sequence = first.sequence;
        assert_eq!(restored(&state).opening(channel), Some(first.clone()));
        // A log further on than the state is judged from there.
        let entry = r.signed(&by, sight(channel, member(&mallory), false), None);
        state.log.push(entry);
        assert_eq!(restored(&state).opening(channel), None);
        // What can't be read is judged again.
        state.log.pop();
        state.openings[0].grants[0].by = vec![1];
        assert_eq!(restored(&state).opening(channel), Some(first.clone()));
    }

    /// As the app is with [`HOLDS_OPENED`] off.
    #[test]
    fn turned_off_nothing_waits_and_nothing_is_kept() {
        let (mut r, _, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
        // What an app that held it kept is left out as well.
        let kept = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        *r.e.openings = Openings::restored_as(false, &kept);
        assert_eq!(r.e.opening(channel), None);
        let head = r.log().head_sequence;
        r.e.openings.start(head);
        r.write(
            &mallory,
            sight(channel, Subject::Role(EVERYONE), true),
            None,
        );
        assert_eq!(r.e.opening(channel), None);
        assert!(!r.e.let_in(channel, &mallory.public()));
        says(&mut r, "hello");
        assert!(r.send_queued(99).is_some());
        let state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        assert_eq!((state.judges_from, state.judged_to), (0, 0));
        assert!(state.openings.is_empty() && state.opened_anyway.is_empty());
    }

    #[test]
    fn what_was_opened_before_this_app_judged_is_left_alone() {
        let (mut r, _, mallory) = private();
        let (channel, head) = (r.channel, r.log().head_sequence);
        r.e.openings.judges_from = head + 2;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert_eq!(r.e.opening(channel), None);
        // Nor does knowing the log further move where it began.
        r.e.openings.start(head + 9);
        assert_eq!(r.e.openings.judges_from, head + 2);
    }

    /// [`Read::write`], and the state kept is what judging the whole log
    /// anew finds, also after a restart.
    fn step(r: &mut Read, by: &SigningKey, change: Change) {
        r.write(by, change, None);
        agrees(r);
    }

    fn agrees(r: &Read) {
        let mut state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        for anew in [false, true] {
            if anew {
                state.openings.clear();
                state.judged_to = 0;
            }
            let other = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
            assert_eq!(other.openings.grants, r.e.openings.grants);
            assert_eq!(other.opening(r.channel), r.e.opening(r.channel));
        }
    }

    fn admitted<const N: usize>(r: &mut Read) -> [SigningKey; N] {
        std::array::from_fn(|_| {
            let who = SigningKey::generate();
            r.admit(&who);
            who
        })
    }

    fn clear(channel: Id, who: Subject) -> Change {
        sets(channel, who, Permissions::NONE, Permissions::NONE)
    }

    fn may(role: Id, permissions: Permissions) -> Change {
        Change::EditRole(pb::EditRole {
            role,
            permissions: Some(permissions.0),
            ..Default::default()
        })
    }

    fn keepers(r: &Read, mallory: &SigningKey) -> Id {
        *r.log().members[&mallory.public()].roles.first().unwrap()
    }

    #[test]
    fn whoever_reads_by_a_role_no_more_waits_once_let_in() {
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let readers = role(&mut r, &by, &[&dana]);
        step(&mut r, &by, sight(channel, Subject::Role(readers), true));
        step(&mut r, &mallory, sight(channel, member(&mallory), true));
        says(&mut r, "secret");
        gives(&mut r, &by, &dana, vec![]);
        step(&mut r, &mallory, sight(channel, member(&dana), true));
        step(&mut r, &by, clear(channel, member(&mallory)));
        waits_for(&mut r, &[&dana]);
    }

    #[test]
    fn whoever_was_let_in_and_is_back_waits() {
        let (mut r, by, mallory) = private();
        let (channel, [eve, dana]) = (r.channel, admitted(&mut r));
        step(&mut r, &mallory, sight(channel, member(&eve), true));
        step(&mut r, &mallory, sight(channel, member(&dana), true));
        says(&mut r, "secret");
        step(&mut r, &by, kicks(&dana));
        waits_for(&mut r, &[&eve]);
        r.join(&dana);
        agrees(&r);
        step(&mut r, &by, clear(channel, member(&eve)));
        waits_for(&mut r, &[&dana]);
    }

    #[test]
    fn whoever_gets_a_role_let_in_waits() {
        let (mut r, by, mallory) = private();
        let (channel, [eve, nina]) = (r.channel, admitted(&mut r));
        let guests = role(&mut r, &by, &[&eve]);
        step(
            &mut r,
            &mallory,
            sight(channel, Subject::Role(guests), true),
        );
        says(&mut r, "secret");
        gives(&mut r, &by, &nina, vec![guests]);
        gives(&mut r, &by, &eve, vec![]);
        agrees(&r);
        waits_for(&mut r, &[&nina]);

        // Held by nobody at first, and somebody else let in by right.
        let (mut r, by, mallory) = private();
        let (channel, [bob, nina]) = (r.channel, admitted(&mut r));
        let guests = role(&mut r, &by, &[]);
        step(
            &mut r,
            &mallory,
            sight(channel, Subject::Role(guests), true),
        );
        says(&mut r, "secret");
        waits_for(&mut r, &[]);
        gives(&mut r, &by, &nina, vec![guests]);
        step(&mut r, &by, sight(channel, member(&bob), true));
        waits_for(&mut r, &[&nina]);
    }

    /// Nobody sees a channel but by a role that may see every one.
    #[test]
    fn whoever_sees_every_channel_by_a_role_no_more_waits_once_let_in() {
        let (mut r, by, mallory) = private();
        let (channel, [eve, dana]) = (r.channel, admitted(&mut r));
        let staff = role(&mut r, &by, &[&dana]);
        let keepers = keepers(&r, &mallory);
        let everyone = r.log().roles[&EVERYONE].permissions;
        step(
            &mut r,
            &by,
            may(keepers, Permissions::MANAGE_ROLES.union(VIEW)),
        );
        step(&mut r, &by, sight(channel, Subject::Role(keepers), false));
        step(&mut r, &by, may(staff, VIEW));
        step(&mut r, &by, may(EVERYONE, everyone.minus(VIEW)));
        step(&mut r, &by, clear(channel, Subject::Role(EVERYONE)));
        assert!(sees(r.log(), &dana.public(), channel));
        step(&mut r, &mallory, sight(channel, member(&eve), true));
        step(&mut r, &mallory, sight(channel, member(&dana), true));
        says(&mut r, "secret");
        waits_for(&mut r, &[&eve]);
        gives(&mut r, &by, &dana, vec![]);
        step(&mut r, &by, clear(channel, member(&eve)));
        waits_for(&mut r, &[&dana]);
    }

    /// Dana, who reads there by a role, is let in as well: before Mallory or
    /// after.
    #[test]
    fn whoever_was_let_in_besides_reading_there_waits_once_that_is_gone() {
        for dana_first in [true, false] {
            let (mut r, by, mallory) = private();
            let (channel, [dana]) = (r.channel, admitted(&mut r));
            let readers = role(&mut r, &by, &[&dana]);
            step(&mut r, &by, sight(channel, Subject::Role(readers), true));
            let mut let_in = [&mallory, &dana];
            if dana_first {
                let_in.reverse();
            }
            for (n, who) in let_in.into_iter().enumerate() {
                step(&mut r, &mallory, sight(channel, member(who), true));
                assert_eq!(r.e.opening(channel).is_some(), !dana_first || n == 1);
            }
            says(&mut r, "secret");
            step(&mut r, &by, clear(channel, member(&mallory)));
            assert_eq!(r.e.opening(channel), None);
            gives(&mut r, &by, &dana, vec![]);
            agrees(&r);
            waits_for(&mut r, &[&dana]);
        }
    }

    fn category(r: &mut Read, by: &SigningKey) -> Id {
        let new = pb::CreateCategory {
            name: "Rooms".into(),
            ..Default::default()
        };
        step(r, by, Change::CreateCategory(new));
        r.log().head_sequence
    }

    fn in_category(category: Id, who: Subject, allow: bool) -> Change {
        let Change::SetOverwrite(set) = sight(0, who, allow) else {
            unreachable!()
        };
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(Target::Category(category)),
            ..set
        })
    }

    fn moves(channel: Id, category: Option<Id>, synced: bool) -> Change {
        Change::EditChannel(pb::EditChannel {
            channel,
            category,
            synced_with_category: Some(synced),
            ..Default::default()
        })
    }

    #[test]
    fn nothing_by_right_opens_a_channel_that_was_shut_again() {
        let (mut r, by, mallory) = private();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        let [bob, eve, dana] = admitted(&mut r);
        let staff = role(&mut r, &by, &[&dana]);
        let admins = role(&mut r, &by, &[]);
        step(&mut r, &by, may(admins, Permissions::ADMINISTRATOR));
        step(&mut r, &by, sight(channel, Subject::Role(staff), true));
        step(&mut r, &mallory, sight(channel, everyone.clone(), true));
        waits_for(&mut r, &[&mallory, &bob, &eve]);
        step(&mut r, &by, sight(channel, everyone.clone(), false));
        assert!(r.e.openings.grants.is_empty());
        gives(&mut r, &by, &bob, vec![staff]);
        agrees(&r);
        assert_eq!(r.e.opening(channel), None);
        gives(&mut r, &by, &bob, vec![admins]);
        assert_eq!(r.e.opening(channel), None);
        let rooms = category(&mut r, &by);
        step(&mut r, &by, in_category(rooms, everyone, false));
        step(&mut r, &by, in_category(rooms, member(&eve), true));
        step(&mut r, &by, moves(channel, Some(rooms), true));
        assert!(sees(r.log(), &eve.public(), channel));
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn what_a_role_may_do_elsewhere_opens_nothing_here() {
        let (mut r, by, mallory) = private();
        let (channel, [bob]) = (r.channel, admitted(&mut r));
        let fans = role(&mut r, &by, &[&bob]);
        let everyone = Subject::Role(EVERYONE);
        step(&mut r, &mallory, may(fans, VIEW));
        assert_eq!(r.e.opening(channel), None);
        // Nor once the owner opens the channel to that role.
        step(&mut r, &by, sight(channel, Subject::Role(fans), true));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &by, clear(channel, Subject::Role(fans)));
        // Whoever gets a role let in sees it by right with everyone.
        step(&mut r, &mallory, sight(channel, Subject::Role(fans), true));
        waits_for(&mut r, &[&bob]);
        step(&mut r, &by, sight(channel, everyone.clone(), true));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &by, sight(channel, everyone, false));
        waits_for(&mut r, &[&bob]);
    }

    #[test]
    fn whoever_sees_it_by_two_roles_together_waits_once_they_hold_both() {
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let (muted, guests) = (role(&mut r, &by, &[]), role(&mut r, &by, &[]));
        step(&mut r, &by, sight(channel, member(&mallory), false));
        step(&mut r, &by, sight(channel, Subject::Role(EVERYONE), true));
        step(&mut r, &by, sight(channel, Subject::Role(muted), false));
        step(
            &mut r,
            &mallory,
            sight(channel, Subject::Role(guests), true),
        );
        gives(&mut r, &by, &dana, vec![guests]);
        // Either role alone sees what it should.
        assert_eq!(r.e.opening(channel), None);
        gives(&mut r, &by, &dana, vec![muted, guests]);
        agrees(&r);
        waits_for(&mut r, &[&dana]);
    }

    #[test]
    fn whoever_is_let_in_by_what_a_role_may_do_or_who_holds_it_waits() {
        // Hidden by what everyone may do.
        let hidden = |r: &mut Read, by: &SigningKey, mallory: &SigningKey| {
            let (channel, keepers) = (r.channel, keepers(r, mallory));
            let everyone = r.log().roles[&EVERYONE].permissions;
            step(r, by, may(keepers, Permissions::MANAGE_ROLES.union(VIEW)));
            step(r, by, sight(channel, Subject::Role(keepers), false));
            step(r, by, may(EVERYONE, everyone.minus(VIEW)));
            step(r, by, clear(channel, Subject::Role(EVERYONE)));
        };
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let fans = role(&mut r, &by, &[&dana]);
        hidden(&mut r, &by, &mallory);
        step(&mut r, &mallory, may(fans, VIEW));
        waits_for(&mut r, &[&dana]);
        step(
            &mut r,
            &by,
            may(fans, VIEW.union(Permissions::ATTACH_FILES)),
        );
        waits_for(&mut r, &[&dana]);
        step(&mut r, &by, may(fans, Permissions::NONE));
        step(&mut r, &by, may(fans, VIEW));
        assert_eq!(r.e.opening(channel), None);

        // By getting a role that sees it.
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let readers = role(&mut r, &by, &[]);
        step(&mut r, &by, sight(channel, Subject::Role(readers), true));
        gives(&mut r, &mallory, &dana, vec![readers]);
        agrees(&r);
        waits_for(&mut r, &[&dana]);
        gives(&mut r, &by, &dana, vec![]);
        gives(&mut r, &by, &dana, vec![readers]);
        assert_eq!(r.e.opening(channel), None);

        // By losing one that is kept out, taken from them or deleted.
        for deleted in [false, true] {
            let (mut r, by, mallory) = private();
            let (channel, [dana]) = (r.channel, admitted(&mut r));
            let muted = role(&mut r, &by, &[&dana]);
            step(&mut r, &by, sight(channel, member(&mallory), false));
            step(&mut r, &by, sight(channel, Subject::Role(EVERYONE), true));
            step(&mut r, &by, sight(channel, Subject::Role(muted), false));
            if deleted {
                let gone = pb::DeleteRole { role: muted };
                step(&mut r, &mallory, Change::DeleteRole(gone));
            } else {
                gives(&mut r, &mallory, &dana, vec![]);
            }
            agrees(&r);
            waits_for(&mut r, &[&dana]);
            step(&mut r, &by, sight(channel, member(&dana), true));
            assert_eq!(r.e.opening(channel), None);
        }
    }

    #[test]
    fn whoever_is_let_in_by_moving_a_channel_waits() {
        let (mut r, by, mallory) = private();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        let [eve] = admitted(&mut r);
        let keepers = keepers(&r, &mallory);
        let manages = Permissions::MANAGE_ROLES.union(Permissions::MANAGE_CHANNELS);
        step(&mut r, &by, may(keepers, manages));
        let rooms = category(&mut r, &by);
        step(&mut r, &by, in_category(rooms, everyone.clone(), false));
        step(&mut r, &by, in_category(rooms, member(&eve), true));
        step(&mut r, &by, moves(channel, Some(rooms), false));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &mallory, moves(channel, None, true));
        waits_for(&mut r, &[&eve]);
        // Mallory allows it for the category, then for the channel, which
        // follows it no more.
        step(&mut r, &mallory, in_category(rooms, member(&mallory), true));
        waits_for(&mut r, &[&mallory, &eve]);
        let files = Permissions::ATTACH_FILES;
        let none = Permissions::NONE;
        step(
            &mut r,
            &by,
            sets(channel, everyone, none, VIEW.union(files)),
        );
        waits_for(&mut r, &[&mallory, &eve]);
        step(&mut r, &by, clear(channel, member(&mallory)));
        waits_for(&mut r, &[&eve]);
        // Where the owner puts it, all that is set there is by right.
        step(&mut r, &by, moves(channel, None, true));
        assert_eq!(r.e.opening(channel), None);
    }

    /// Someone may see a channel and yet not move it.
    #[test]
    fn a_move_against_the_rules_by_one_who_sees_it_waits() {
        let (mut r, by, _) = private();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        let [nina, eve] = admitted(&mut r);
        let movers = role(&mut r, &by, &[&nina]);
        step(&mut r, &by, may(movers, Permissions::MANAGE_CHANNELS));
        step(&mut r, &by, sight(channel, member(&nina), true));
        let rooms = category(&mut r, &by);
        step(&mut r, &by, in_category(rooms, everyone, false));
        step(&mut r, &by, in_category(rooms, member(&nina), true));
        step(&mut r, &by, in_category(rooms, member(&eve), true));
        step(&mut r, &nina, moves(channel, Some(rooms), true));
        waits_for(&mut r, &[&eve]);
        assert_eq!(r.e.opening(channel).unwrap().by, nina.public());
    }

    #[test]
    fn a_bot_let_in_waits_as_a_person_does() {
        let (mut r, by, mallory) = private();
        let (channel, keepers) = (r.channel, keepers(&r, &mallory));
        let manages = Permissions::MANAGE_ROLES.union(Permissions::MANAGE_SERVER);
        step(&mut r, &by, may(keepers, manages));
        let adds = |r: &Read, bot: &SigningKey| {
            let document = document_for(&r.e, bot);
            let grant = pb::ChannelGrant {
                channel,
                permissions: VIEW.0,
            };
            Change::AddBot(pb::AddBot {
                card: Some(sign_card(bot, document, "Weather", [7; 32], &[])),
                grants: vec![grant],
            })
        };
        let [theirs, ours] = [SigningKey::generate(), SigningKey::generate()];
        step(&mut r, &mallory, sight(channel, member(&mallory), true));
        let bot = adds(&r, &theirs);
        step(&mut r, &mallory, bot);
        let bot = adds(&r, &ours);
        step(&mut r, &by, bot);
        says(&mut r, "secret");
        waits_for(&mut r, &[&mallory, &theirs]);
        step(&mut r, &by, clear(channel, member(&mallory)));
        waits_for(&mut r, &[&theirs]);
        let bot = theirs.public().to_vec();
        step(&mut r, &by, Change::RemoveBot(pb::RemoveBot { bot }));
        assert_eq!(r.e.opening(channel), None);
    }

    /// What is so, and what would be with Mallory's grants left out.
    type Both<T> = [T; 2];

    /// Who sees a channel, said a second, plain way.
    struct Plain {
        /// For everyone (0), the two roles (1, 2) and the people after.
        set: [Both<i8>; 7],
        /// Whether each person holds each role.
        holds: [Both<[bool; 2]>; 4],
        here: [bool; 4],
    }

    impl Plain {
        fn seen(&self, way: usize, alone: i8, roles: [bool; 2]) -> bool {
            let of = |role: usize| roles[role] as i8 * self.set[role + 1][way];
            let roles = of(0).max(of(1));
            let denied = of(0).min(of(1));
            let all = [
                alone,
                if roles > 0 { roles } else { denied },
                self.set[0][way],
            ];
            all.into_iter().find(|level| *level != 0).unwrap_or(1) > 0
        }

        fn person(&self, way: usize, who: usize) -> bool {
            self.here[who] && self.seen(way, self.set[who + 3][way], self.holds[who][way])
        }

        /// Someone who holds that role alone.
        fn role(&self, way: usize, role: usize) -> bool {
            self.seen(way, 0, [role == 1, role == 2])
        }

        fn let_in(&self, who: usize) -> bool {
            self.person(0, who) && !self.person(1, who)
        }

        fn waits(&self) -> bool {
            (0..4).any(|who| self.let_in(who))
                || (0..3).any(|role| self.role(0, role) && !self.role(1, role))
        }

        fn sets(&mut self, right: bool, who: usize, level: i8) {
            let [now, by_right] = &mut self.set[who];
            if right && *now != level {
                *by_right = level;
            }
            *by_right = level.min(*by_right);
            *now = level;
            self.ends();
        }

        fn gives(&mut self, right: bool, who: usize, role: usize, given: bool) {
            let level = self.set[role + 1][0];
            self.holds[who][0][role] = given;
            let counts = match given {
                true => level > 0,
                false => level < 0 && self.person(0, who),
            };
            self.holds[who][1][role] = given != (counts && !right);
            self.ends();
        }

        /// A role given is as any once it sees nothing, and one taken once
        /// it isn't kept out by right.
        fn ends(&mut self) {
            for who in 0..4 {
                for role in 0..2 {
                    let [now, by_right] = self.holds[who].map(|roles| roles[role]);
                    let over = match (now, by_right) {
                        (true, false) => !self.role(0, role + 1),
                        (false, true) => self.set[role + 1][1] >= 0,
                        _ => false,
                    };
                    if over {
                        self.holds[who][1][role] = now;
                    }
                }
            }
        }
    }

    /// The owner and Mallory change who sees a channel at random.
    #[test]
    fn a_channel_waits_just_while_someone_is_let_in() {
        let (mut waited, mut went) = (0, 0);
        for seed in 1..=16_u64 {
            let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut random = |below: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 16) as usize % below
            };
            let (mut r, by, mallory) = private();
            let (channel, others) = (r.channel, admitted::<3>(&mut r));
            let people = [&mallory, &others[0], &others[1], &others[2]];
            let roles = [role(&mut r, &by, &[]), role(&mut r, &by, &[])];
            let mut plain = Plain {
                set: [[0; 2]; 7],
                holds: [[[false; 2]; 2]; 4],
                here: [true; 4],
            };
            plain.set[0] = [-1; 2];
            for n in 0..50 {
                let owner = random(2) == 0;
                let author = if owner { &by } else { &mallory };
                let right = owner || plain.person(0, 0) && plain.person(1, 0);
                let who = random(4);
                match random(10) {
                    0 if who > 0 => {
                        plain.here[who] = !plain.here[who];
                        plain.holds[who] = [[false; 2]; 2];
                        if plain.here[who] {
                            r.join(people[who]);
                        } else {
                            r.write(&by, kicks(people[who]), None);
                        }
                    }
                    1..=3 if who > 0 && plain.here[who] => {
                        let role = random(2);
                        let given = !plain.holds[who][0][role];
                        plain.gives(right, who, role, given);
                        let held = plain.holds[who][0];
                        let held = (0..2).filter(|&role| held[role]).map(|role| roles[role]);
                        gives(&mut r, author, people[who], held.collect());
                    }
                    4 if random(4) == 0 => {
                        let Some(o) = r.e.opening(channel) else {
                            continue;
                        };
                        let now = r.e.now_ms;
                        r.e.send_anyway(channel, o.sequence, now);
                        plain.set = plain.set.map(|[now, _]| [now; 2]);
                        plain.holds = plain.holds.map(|[now, _]| [now; 2]);
                    }
                    _ => {
                        let who = random(7);
                        if who >= 3 && !plain.here[who - 3] {
                            continue;
                        }
                        let subject = match who {
                            0 => Subject::Role(EVERYONE),
                            1 | 2 => Subject::Role(roles[who - 1]),
                            _ => member(people[who - 3]),
                        };
                        let level = random(3) as i8 - 1;
                        plain.sets(right, who, level);
                        let change = match level {
                            0 => clear(channel, subject),
                            _ => sight(channel, subject, level > 0),
                        };
                        r.write(author, change, None);
                    }
                }
                for (who, key) in people.iter().enumerate() {
                    let let_in = r.e.let_in(channel, &key.public());
                    assert_eq!(let_in, plain.let_in(who), "{seed} {n} {who}");
                }
                let waits = r.e.opening(channel).is_some();
                assert_eq!(waits, plain.waits(), "{seed} {n}");
                *(if waits { &mut waited } else { &mut went }) += 1;
                if n % 10 == 9 {
                    agrees(&r);
                }
            }
        }
        // Both happen often.
        assert!(waited > 100 && went > 100, "{waited} {went}");
    }
}
