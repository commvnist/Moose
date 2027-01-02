//! Who may do what, and where.

use super::*;

impl Community {
    /// Position of a member's highest role; the owner is above everyone.
    pub(super) fn rank(&self, member: &PublicKey) -> usize {
        if self.acts_as_owner(member) {
            return usize::MAX;
        }
        let Some(m) = self.members.get(member) else {
            return 0;
        };
        self.role_order
            .iter()
            .rposition(|id| m.roles.contains(id))
            .unwrap_or(0)
    }

    pub(super) fn role_rank(&self, role: Id) -> Option<usize> {
        self.role_order.iter().position(|&id| id == role)
    }

    /// A member's community-level permissions.
    pub fn base_permissions(&self, member: &PublicKey) -> Permissions {
        let Some(m) = self.members.get(member) else {
            return Permissions::NONE;
        };
        if m.bot.is_some() {
            return Permissions::NONE;
        }
        let roles: Vec<_> = m
            .roles
            .iter()
            .filter_map(|id| self.roles.get(id))
            .map(|r| r.permissions)
            .collect();
        permissions::base(
            self.acts_as_owner(member),
            self.roles[&EVERYONE].permissions,
            &roles,
        )
    }

    /// The overwrites that apply to a channel: its category's while synced.
    pub fn overwrites_of<'a>(&'a self, channel: &'a Channel) -> &'a BTreeMap<Subject, Overwrite> {
        match channel.category.and_then(|c| self.categories.get(&c)) {
            Some(category) if channel.synced => &category.overwrites,
            _ => &channel.overwrites,
        }
    }

    /// A member's permissions in one channel, at time `now` (for timeouts).
    pub fn channel_permissions(&self, member: &PublicKey, channel: Id, now: u64) -> Permissions {
        let (Some(m), Some(c)) = (self.members.get(member), self.channels.get(&channel)) else {
            return Permissions::NONE;
        };
        // A bot holds its grant and nothing else: roles, @everyone and
        // overwrites neither widen nor narrow it.
        if let Some(bot) = &m.bot {
            let granted = bot.grants.get(&channel).copied().unwrap_or_default();
            return if m.timeout_until > now {
                granted.minus(Permissions::TIMEOUT_REVOKES)
            } else {
                granted
            };
        }
        self.member_permissions(member, self.overwrites_of(c), now)
    }

    /// A person's permissions wherever `overwrites` apply, at time `now`.
    pub(super) fn member_permissions(
        &self,
        member: &PublicKey,
        overwrites: &BTreeMap<Subject, Overwrite>,
        now: u64,
    ) -> Permissions {
        let Some(m) = self.members.get(member) else {
            return Permissions::NONE;
        };
        let get = |s: Subject| overwrites.get(&s).copied().unwrap_or_default();
        permissions::in_channel(&Evaluation {
            is_owner: self.acts_as_owner(member),
            everyone: self.roles[&EVERYONE].permissions,
            roles: m
                .roles
                .iter()
                .filter_map(|id| self.roles.get(id))
                .map(|r| r.permissions)
                .collect(),
            everyone_overwrite: get(Subject::Role(EVERYONE)),
            role_overwrites: m.roles.iter().map(|&id| get(Subject::Role(id))).collect(),
            member_overwrite: get(Subject::Member(*member)),
            timed_out: m.timeout_until > now,
            unverified: self.is_unverified(member, now),
        })
    }

    /// Who holds Manage Messages in any channel at time `now`. Asked of a
    /// community of ten thousand, so only those are looked at closely whom
    /// something gives it somewhere.
    pub fn moderators(&self, now: u64) -> BTreeSet<PublicKey> {
        let enough = Permissions::MANAGE_MESSAGES.union(Permissions::ADMINISTRATOR);
        let gives = |p: Permissions| p.intersects(enough);
        let roles = self.roles.iter().filter(|(_, r)| gives(r.permissions));
        let mut given: BTreeSet<Subject> = roles.map(|(&id, _)| Subject::Role(id)).collect();
        for c in self.channels.values() {
            let allowed = self.overwrites_of(c).iter();
            given.extend(allowed.filter(|(_, o)| gives(o.allow)).map(|(s, _)| *s));
        }
        let everyone = given.contains(&Subject::Role(EVERYONE));
        let may = |who: &PublicKey, m: &Member| {
            everyone
                || m.bot.is_some()
                || self.acts_as_owner(who)
                || given.contains(&Subject::Member(*who))
                || m.roles.iter().any(|&r| given.contains(&Subject::Role(r)))
        };
        let members = self.members.iter().filter(|(who, m)| may(who, m));
        let moderates = |who: &PublicKey| {
            self.channels.keys().any(|&channel| {
                self.channel_permissions(who, channel, now)
                    .contains(Permissions::MANAGE_MESSAGES)
            })
        };
        members.map(|(who, _)| *who).filter(moderates).collect()
    }

    /// What a member holding `role` and no other could do in one channel,
    /// with nothing set for them alone.
    pub fn role_permissions(&self, role: Id, channel: Id) -> Permissions {
        self.channels.get(&channel).map_or(Permissions::NONE, |c| {
            self.lone_role_permissions(role, self.overwrites_of(c))
        })
    }

    /// The same wherever `overwrites` apply.
    pub(super) fn lone_role_permissions(
        &self,
        role: Id,
        overwrites: &BTreeMap<Subject, Overwrite>,
    ) -> Permissions {
        let Some(r) = self.roles.get(&role) else {
            return Permissions::NONE;
        };
        let get = |id| overwrites.get(&Subject::Role(id)).copied();
        let held = role != EVERYONE;
        permissions::in_channel(&Evaluation {
            is_owner: false,
            everyone: self.roles[&EVERYONE].permissions,
            roles: held.then_some(r.permissions).into_iter().collect(),
            everyone_overwrite: get(EVERYONE).unwrap_or_default(),
            role_overwrites: held.then(|| get(role)).flatten().into_iter().collect(),
            member_overwrite: Overwrite::default(),
            timed_out: false,
            unverified: false,
        })
    }

    /// Whether the verification level still holds a member back at `now`:
    /// they may read but not send, speak or share video. The owner and
    /// members holding any role are exempt. Under [`Verification::Wait`]
    /// this counts from the join entry's own time; a server also counts
    /// from when it stored the join, which a joiner can't backdate. A bot,
    /// which an admin added, is exempt too.
    pub fn is_unverified(&self, member: &PublicKey, now: u64) -> bool {
        let Some(m) = self.members.get(member) else {
            return false;
        };
        if self.acts_as_owner(member) || !m.roles.is_empty() || m.bot.is_some() {
            return false;
        }
        match self.verification {
            Verification::None => false,
            Verification::Wait => m.joined_at.saturating_add(VERIFICATION_WAIT_SECONDS) > now,
            Verification::Approval => !m.approved,
        }
    }

    /// The sequence of the join entry a [`Verification::Wait`] counts
    /// from for `member`, where the level holds them back at all: a
    /// server also counts the wait from when it stored that entry, which
    /// the joiner can't backdate as they can the entry's own time.
    pub fn wait_counts_from(&self, member: &PublicKey) -> Option<u64> {
        let m = self.members.get(member)?;
        (self.verification == Verification::Wait
            && !self.acts_as_owner(member)
            && m.roles.is_empty()
            && m.bot.is_none())
        .then_some(m.joined_sequence)
    }

    /// Whether `who` may set all that differs between `before` and `after`
    /// in one channel.
    pub(super) fn may_set(
        &self,
        who: &PublicKey,
        before: &BTreeMap<Subject, Overwrite>,
        after: &BTreeMap<Subject, Overwrite>,
    ) -> Result<(), EntryError> {
        if before == after {
            return Ok(());
        }
        self.require(who, Permissions::MANAGE_ROLES)
            .map_err(|_| EntryError::OpensChannel)?;
        for subject in before.keys().chain(after.keys()) {
            let was = before.get(subject).copied().unwrap_or_default();
            let is = after.get(subject).copied().unwrap_or_default();
            if was == is {
                continue;
            }
            let changed = (was.allow.0 ^ is.allow.0) | (was.deny.0 ^ is.deny.0);
            self.require_grantable(who, Permissions::from_bits(changed))?;
            match subject {
                Subject::Role(EVERYONE) => {}
                Subject::Role(role) => self.require_role_below(who, *role)?,
                Subject::Member(member) if member == who => {}
                Subject::Member(member) => self.require_above(who, member)?,
            }
        }
        Ok(())
    }

    /// Whether @everyone, with no other role, may view a channel: such a
    /// channel hides nothing from any person (bots hold only their grants:
    /// see [`Community::hides_from_a_bot`]).
    pub fn everyone_may_view(&self, channel: Id) -> bool {
        let Some(c) = self.channels.get(&channel) else {
            return false;
        };
        let overwrites = self.overwrites_of(c);
        permissions::in_channel(&Evaluation {
            is_owner: false,
            everyone: self.roles[&EVERYONE].permissions,
            roles: vec![],
            everyone_overwrite: overwrites
                .get(&Subject::Role(EVERYONE))
                .copied()
                .unwrap_or_default(),
            role_overwrites: vec![],
            member_overwrite: Overwrite::default(),
            timed_out: false,
            unverified: false,
        })
        .contains(Permissions::VIEW_CHANNEL)
    }

    /// The members who may view a channel: the readers of its encryption
    /// group. Timeouts do not change who may read.
    pub fn channel_viewers(&self, channel: Id) -> BTreeSet<PublicKey> {
        self.members
            .keys()
            .filter(|m| {
                self.channel_permissions(m, channel, 0)
                    .contains(Permissions::VIEW_CHANNEL)
            })
            .copied()
            .collect()
    }

    /// Roles in display order, highest first, with their members.
    pub fn roles_highest_first(&self) -> impl Iterator<Item = (Id, &Role)> {
        self.role_order
            .iter()
            .rev()
            .map(move |id| (*id, &self.roles[id]))
    }
}
