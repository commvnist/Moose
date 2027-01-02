//! What another record of the same log lacks of this one, where the two part:
//! a server was put back to an older state and went on from there.
//!
//! What is compared is how things stand in both, not which changes made them
//! so: a change may have been undone. What the other record has
//! that this one never knew, as somebody who joined there since, lacks
//! nothing.

use std::collections::BTreeSet;

use super::onward::is_open;
use super::places::{Place, Rights};
use super::*;

/// One thing taken away or decided here, since the two part, that isn't so in
/// the other record. By it a thing is known again as that record goes on.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lacked {
    /// Somebody who is out here is in there.
    Banned(PublicKey),
    Removed(PublicKey),
    Left(PublicKey),
    /// Out of both, and banned here alone.
    BannedOut(PublicKey),
    TimedOut(PublicKey),
    /// Devices they removed here count there, or a password or recovery key
    /// that they replaced.
    Devices(PublicKey),
    /// They have roles there that were taken here.
    Roles(PublicKey),
    /// A bot has grants there that were taken here.
    Grants(PublicKey),
    /// A role was deleted here.
    RoleDeleted(Id),
    /// A role may do there what it may not here any more.
    Role(Id),
    RoleOrder,
    /// Somebody may do there what they may not here any more.
    InChannel(Id, Subject),
    InCategory(Id, Subject),
    /// Who owns the community changed here.
    Owner,
    /// It is offered there to somebody it was no longer offered to here.
    Offer(PublicKey),
    /// The owner's deputy there is so no longer here.
    Deputy(PublicKey),
    Invite(Hash),
    /// Anybody may join there.
    Joining,
    Verification,
    Automod,
    Retention,
    Timer,
    Channel(Id),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lack {
    pub what: Lacked,
    /// The key there of whom it is about.
    pub there: Option<PublicKey>,
    /// What makes it so there as well, and nothing else: about whoever it is
    /// by the key they have there. None where no change does.
    pub again: Option<PbChange>,
}

impl Community {
    /// What was taken away or decided here since `base`, the last state both
    /// records hold, and isn't so in `theirs` at `now`.
    pub fn lacked_by(&self, theirs: &Self, base: &Self, now: u64) -> Vec<Lack> {
        let mut lacks = Vec::new();
        self.people_lacked_by(theirs, base, now, &mut lacks);
        self.rights_lacked_by(theirs, base, &mut lacks);
        self.ways_in_lacked_by(theirs, base, now, &mut lacks);
        self.settings_lacked_by(theirs, base, &mut lacks);
        lacks
    }

    /// What makes the deputy in `next`, another record of this log, whom this one
    /// has: nobody, where they can't be it there.
    pub(super) fn deputy_there(&self, next: &Self) -> pb::NameDeputy {
        let here = self
            .deputy
            .filter(|who| next.may_own(who, next.head_time) && next.deputy != Some(*who));
        pb::NameDeputy {
            member: here.map(|who| who.to_vec()).unwrap_or_default(),
        }
    }

    /// Whether `who` is a member here or ever was, or is banned.
    pub fn knew_person(&self, who: &PublicKey) -> bool {
        self.been_members.contains_key(who) || self.bans.contains_key(who)
    }

    fn people_lacked_by(&self, theirs: &Self, base: &Self, now: u64, lacks: &mut Vec<Lack>) {
        let mut banned = BTreeSet::new();
        for (who, member) in &theirs.members {
            let of = |what, again| Lack {
                what,
                there: Some(*who),
                again,
            };
            let Some(ours) = self.members.get(who) else {
                let banned_here = self.bans.contains_key(who) && !base.bans.contains_key(who);
                let gone = self.gone.get(who);
                let removed = gone.is_some_and(|gone| gone.removed_at > base.head_sequence);
                if !base.is_member(who) && !banned_here && !removed {
                    // Whom this record never knew, or who was out before.
                    continue;
                }
                let (what, again) = if banned_here {
                    banned.insert(*who);
                    (Lacked::Banned(*who), PbChange::Ban(self.ban_of(who)))
                } else {
                    let kick = pb::Kick {
                        member: who.to_vec(),
                        ..Default::default()
                    };
                    let what = match member.bot.is_some() || removed {
                        true => Lacked::Removed(*who),
                        false => Lacked::Left(*who),
                    };
                    (what, PbChange::Kick(kick))
                };
                let again = match &member.bot {
                    Some(_) => PbChange::RemoveBot(pb::RemoveBot { bot: who.to_vec() }),
                    None => again,
                };
                lacks.push(of(what, Some(again)));
                continue;
            };
            if ours.timeout_until > now && ours.timeout_until > member.timeout_until {
                let again = PbChange::Timeout(pb::Timeout {
                    member: who.to_vec(),
                    until: ours.timeout_until,
                    ..Default::default()
                });
                lacks.push(of(Lacked::TimedOut(*who), Some(again)));
            }
            let listed = |device: &PublicKey| ours.account.device(device).is_some();
            let was = |device: &PublicKey| ours.account.was_device(device);
            // Their chain here takes the one there further, or its place.
            let goes_on = member.account.offer_all(&ours.account);
            let goes_on = matches!(goes_on, Ok(Offer::Newer(_) | Offer::Replaces(_)));
            let renewed = goes_on && ours.account.secrets() != member.account.secrets();
            let mut there = member.account.devices().keys();
            if renewed || there.any(|d| !listed(d) && (goes_on || was(d))) {
                let again = goes_on.then(|| PbChange::Account(ours.account.to_proto(0)));
                lacks.push(of(Lacked::Devices(*who), again));
            }
            if let (Some(ours), Some(bot)) = (&ours.bot, &member.bot) {
                self.grants_lacked(ours, bot, base, (*who, &of), lacks);
            }
        }
        // Out of both, but free to come back there.
        for who in self.bans.keys() {
            let known = |c: &Self| c.bans.contains_key(who);
            if banned.contains(who) || known(base) || known(theirs) {
                continue;
            }
            lacks.push(Lack {
                what: Lacked::BannedOut(*who),
                there: None,
                again: Some(PbChange::Ban(self.ban_of(who))),
            });
        }
    }

    fn ban_of(&self, key: &PublicKey) -> pb::Ban {
        let sealed = self.sealed_ban_reasons.get(key).cloned();
        pb::Ban {
            suspend: false,
            member: key.to_vec(),
            reason: self.bans.get(key).cloned().unwrap_or_default(),
            sealed_reason: sealed.unwrap_or_default(),
        }
    }

    fn grants_lacked(
        &self,
        ours: &Bot,
        there: &Bot,
        base: &Self,
        (named, of): (PublicKey, &dyn Fn(Lacked, Option<PbChange>) -> Lack),
        lacks: &mut Vec<Lack>,
    ) {
        let before = base.members.get(&named).and_then(|m| m.bot.as_ref());
        let Some(before) = before else {
            return;
        };
        let of_bot = |bot: &Bot, id: &Id| bot.grants.get(id).copied().unwrap_or_default();
        let mut left = there.grants.clone();
        for (id, had) in &before.grants {
            // With its channel, which is named itself.
            if !self.channels.contains_key(id) {
                continue;
            }
            let taken = had.minus(of_bot(ours, id));
            if let Some(may) = left.get_mut(id) {
                *may = may.minus(taken);
            }
        }
        if left == there.grants {
            return;
        }
        let grants =
            { left.into_iter() }
                .filter(|(_, may)| !may.is_empty())
                .map(|(channel, may)| pb::ChannelGrant {
                    channel,
                    permissions: may.0,
                });
        let again = PbChange::EditBot(pb::EditBot {
            bot: named.to_vec(),
            grants: grants.collect(),
            card: None,
        });
        lacks.push(of(Lacked::Grants(named), Some(again)));
    }

    fn rights_lacked_by(&self, theirs: &Self, base: &Self, lacks: &mut Vec<Lack>) {
        let nobody = |what, again| Lack {
            what,
            there: None,
            again,
        };
        let mut rights = Rights::between(base, self);
        rights.settle(theirs);
        let gone = |id: &&Id| !self.roles.contains_key(id) && theirs.roles.contains_key(id);
        let mut deleted = BTreeSet::new();
        for id in base.roles.keys().filter(gone) {
            deleted.insert(*id);
            let now = theirs.roles[id].permissions;
            let less = rights.roles.get(id).copied().unwrap_or(Permissions::NONE);
            let had = |who: &PublicKey| {
                let had = base.members.get(who);
                had.is_some_and(|member| member.roles.contains(id))
            };
            let mut holders = { theirs.members.iter() }
                .filter(|(_, member)| member.roles.contains(id))
                .map(|(who, _)| who);
            // Nobody was given it since, nor it anything: then it goes.
            let again = if now.minus(less).is_empty() && holders.all(had) {
                PbChange::DeleteRole(pb::DeleteRole { role: *id })
            } else if less.is_empty() {
                continue;
            } else {
                edits(*id, now.minus(less))
            };
            lacks.push(nobody(Lacked::RoleDeleted(*id), Some(again)));
        }
        for (id, less) in rights.roles.iter().filter(|(id, _)| !deleted.contains(id)) {
            let left = theirs.roles[id].permissions.minus(*less);
            lacks.push(nobody(Lacked::Role(*id), Some(edits(*id, left))));
        }
        for (there, less) in &rights.members {
            let less: BTreeSet<Id> = less.difference(&deleted).copied().collect();
            if less.is_empty() {
                continue;
            }
            let left = theirs.members[there].roles.difference(&less);
            let again = PbChange::SetMemberRoles(pb::SetMemberRoles {
                member: there.to_vec(),
                roles: left.copied().collect(),
            });
            lacks.push(Lack {
                what: Lacked::Roles(*there),
                there: Some(*there),
                again: Some(again),
            });
        }
        for ((place, subject), less) in &rights.overwrites {
            // Taken in its category, which it has them from there.
            if let Place::Channel(id) = place
                && let Some(channel) = theirs.channels.get(id).filter(|c| c.synced)
                && let Some(category) = channel.category
                && rights
                    .overwrites
                    .get(&(Place::Category(category), *subject))
                    == Some(less)
            {
                continue;
            }
            if matches!(subject, Subject::Role(id) if !theirs.roles.contains_key(id))
                || matches!(subject, Subject::Member(who) if !theirs.is_member(who))
            {
                continue;
            }
            let now = theirs.in_force_at(*place).and_then(|all| all.get(subject));
            let now = now.copied().unwrap_or_default();
            let deny = now.deny.union(less.deny);
            use pb::set_overwrite::{Subject as Whose, Target};
            let again = PbChange::SetOverwrite(pb::SetOverwrite {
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
            });
            let there = match subject {
                Subject::Member(who) => Some(*who),
                Subject::Role(_) => None,
            };
            lacks.push(Lack {
                what: match place {
                    Place::Channel(id) => Lacked::InChannel(*id, *subject),
                    Place::Category(id) => Lacked::InCategory(*id, *subject),
                },
                there,
                again: Some(again),
            });
        }
        // Of the roles all three hold.
        let order = |c: &Self| -> Vec<Id> {
            let all = [self, theirs, base];
            let held = |id: &&Id| all.iter().all(|c| c.roles.contains_key(id));
            c.role_order.iter().filter(held).copied().collect()
        };
        if order(self) != order(base) && order(theirs) != order(self) {
            lacks.push(nobody(Lacked::RoleOrder, None));
        }
        if base.owner != self.owner && theirs.owner != self.owner {
            lacks.push(Lack {
                what: Lacked::Owner,
                there: Some(theirs.owner),
                again: None,
            });
        }
        if let Some(to) = theirs.offered_to
            && base.offered_to == Some(to)
            && self.offered_to != Some(to)
        {
            let again = PbChange::SetCommunity(pb::SetCommunity {
                offer_to: Some(Vec::new()),
                ..Default::default()
            });
            lacks.push(Lack {
                what: Lacked::Offer(to),
                there: Some(to),
                again: Some(again),
            });
        }
        if let Some(who) = theirs.deputy
            && base.deputy == Some(who)
            && self.deputy != Some(who)
        {
            lacks.push(Lack {
                what: Lacked::Deputy(who),
                there: Some(who),
                again: Some(PbChange::Deputy(self.deputy_there(theirs))),
            });
        }
    }

    /// Whether the invite with `hash`, still open in `theirs`, is over here:
    /// ended or unknown, or else open no more with nobody left who may come back
    /// there by it. While a member here who came since `base` is missing from
    /// `theirs`, one used up stays, as it may be the way they get back.
    pub(super) fn invite_ended(&self, hash: &Hash, theirs: &Self, base: &Self, now: u64) -> bool {
        let Some(invite) = self.invites.get(hash).filter(|invite| !invite.revoked) else {
            return true;
        };
        let missing = |who: &PublicKey| !base.is_member(who) && !theirs.is_member(who);
        !is_open(invite, now) && !self.members.keys().any(missing)
    }

    fn ways_in_lacked_by(&self, theirs: &Self, base: &Self, now: u64, lacks: &mut Vec<Lack>) {
        let mut lacks_this = |what, again| {
            lacks.push(Lack {
                what,
                there: None,
                again,
            });
        };
        for (hash, invite) in &theirs.invites {
            if is_open(invite, now)
                && self.invite_ended(hash, theirs, base, now)
                && base.invites.get(hash).is_some_and(|i| !i.revoked)
            {
                let again = PbChange::RevokeInvite(pb::RevokeInvite {
                    code_hash: hash.to_vec(),
                });
                lacks_this(Lacked::Invite(*hash), Some(again));
            }
        }
        let both = |id: &Id| base.channels.contains_key(id) && theirs.channels.contains_key(id);
        for id in base.channels.keys().filter(|id| both(id)) {
            if !self.channels.contains_key(id) {
                lacks_this(Lacked::Channel(*id), None);
            }
        }
    }

    fn settings_lacked_by(&self, theirs: &Self, base: &Self, lacks: &mut Vec<Lack>) {
        let mut lacks_this = |what, set| {
            lacks.push(Lack {
                what,
                there: None,
                again: Some(PbChange::SetCommunity(set)),
            });
        };
        if self.join_policy == JoinPolicy::InviteOnly
            && base.join_policy == JoinPolicy::Open
            && theirs.join_policy == JoinPolicy::Open
        {
            lacks_this(
                Lacked::Joining,
                pb::SetCommunity {
                    join_policy: Some(pb::JoinPolicy::InviteOnly as i32),
                    ..Default::default()
                },
            );
        }
        let level = |c: &Self| match c.verification {
            Verification::None => pb::VerificationLevel::None,
            Verification::Wait => pb::VerificationLevel::Wait,
            Verification::Approval => pb::VerificationLevel::Approval,
        } as i32;
        if level(self) != level(base) && level(theirs) < level(self) {
            lacks_this(
                Lacked::Verification,
                pb::SetCommunity {
                    verification_level: Some(level(self)),
                    ..Default::default()
                },
            );
        }
        if self.automod != base.automod && theirs.automod != self.automod {
            lacks_this(
                Lacked::Automod,
                pb::SetCommunity {
                    automod: Some(pb::AutomodRules {
                        rules: self.automod.to_vec(),
                    }),
                    ..Default::default()
                },
            );
        }
        if self.retention_days != base.retention_days
            && theirs.retention_days != self.retention_days
        {
            lacks_this(
                Lacked::Retention,
                pb::SetCommunity {
                    retention_days: Some(self.retention_days),
                    ..Default::default()
                },
            );
        }
        if self.message_timer != base.message_timer && theirs.message_timer != self.message_timer {
            lacks_this(
                Lacked::Timer,
                pb::SetCommunity {
                    message_timer_seconds: Some(self.message_timer),
                    ..Default::default()
                },
            );
        }
    }
}

fn edits(role: Id, may: Permissions) -> PbChange {
    PbChange::EditRole(pb::EditRole {
        role,
        permissions: Some(may.0),
        ..Default::default()
    })
}
