//! What another record of the same log lacks of this one, where the two part
//! and no failover says which counts: a server was put back to an older state
//! and went on from there.
//!
//! What is compared is how things stand in both, not which changes made them
//! so: a change may have been undone, made by a side that was carried over, or
//! be about somebody whose key is another by now, there or here. People are
//! compared by every key they ever had, in either. What the other record has
//! that this one never knew, as somebody who joined there since, lacks
//! nothing.

use std::collections::BTreeSet;

use super::carried::{Place, Rights, newest_subject};
use super::onward::is_open;
use super::*;

/// One thing taken away or decided here, since the two part, that isn't so in
/// the other record. By it a thing is known again as that record goes on:
/// people by the key they had where the two part, or else here.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lacked {
    /// Somebody who is out here is in there.
    Banned(PublicKey),
    Removed(PublicKey),
    Left(PublicKey),
    /// Out of both, and banned here alone.
    BannedOut(PublicKey),
    TimedOut(PublicKey),
    /// They changed their keys here, and count there by others: the ones from
    /// before (`true`), or ones this record doesn't know.
    Keys(PublicKey, bool),
    /// They replaced their recovery key here, and another counts there.
    Recovery(PublicKey),
    /// Devices they removed here count there.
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
    Invite(Hash),
    Webhook(Id),
    /// Whoever knows a webhook's old address can post there.
    WebhookAddress(Id),
    /// Anybody may join there.
    Joining,
    Verification,
    Automod,
    Retention,
    Timer,
    Channel(Id),
    /// A server keeps a copy there.
    Copy(Host),
    CopiesOnHomes,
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
    /// records hold, and isn't so in `theirs` at `now`. `me`: whose webhook
    /// addresses may be made again.
    pub fn lacked_by(&self, theirs: &Self, base: &Self, me: &PublicKey, now: u64) -> Vec<Lack> {
        let mut lacks = Vec::new();
        self.people_lacked_by(theirs, base, now, &mut lacks);
        self.rights_lacked_by(theirs, base, &mut lacks);
        self.ways_in_lacked_by(theirs, base, me, now, &mut lacks);
        self.settings_lacked_by(theirs, base, &mut lacks);
        lacks
    }

    /// Whether the one who has `key`, in this record or `other`, is a member
    /// here, by whichever key.
    pub fn has_person(&self, key: &PublicKey, other: &Self) -> bool {
        self.key_here(key, other).is_some()
    }

    /// The key by which whoever has `key`, in this record or `other`, is a
    /// member here.
    pub fn key_here(&self, key: &PublicKey, other: &Self) -> Option<PublicKey> {
        let mut keys = self.keys_of(key, other).into_iter();
        keys.find(|key| self.members.contains_key(key))
    }

    /// Whether they ever were.
    pub fn knew_person(&self, key: &PublicKey, other: &Self) -> bool {
        let mut keys = self.keys_of(key, other).into_iter();
        keys.any(|key| self.been_members.contains(&key) || self.bans.contains_key(&key))
    }

    /// The first of the keys by which this record ever knew them.
    pub fn first_known_as(&self, key: &PublicKey, other: &Self) -> Option<PublicKey> {
        let keys = self.keys_of(key, other).into_iter();
        keys.filter(|key| self.been_members.contains(key) || self.bans.contains_key(key))
            .min()
    }

    fn people_lacked_by(&self, theirs: &Self, base: &Self, now: u64, lacks: &mut Vec<Lack>) {
        let mut banned = BTreeSet::new();
        for (there, member) in &theirs.members {
            let keys = self.keys_of(there, theirs);
            let was = keys.iter().find(|key| base.members.contains_key(key));
            let named = was.or_else(|| keys.iter().find(|k| self.been_members.contains(k)));
            let named = *named.unwrap_or(there);
            let to = there.to_vec();
            let Some(here) = keys.iter().find(|key| self.members.contains_key(key)) else {
                let banned_here = keys.iter().find(|key| {
                    self.bans.contains_key(key) && !keys.iter().any(|k| base.bans.contains_key(k))
                });
                let removed = |key: &PublicKey| {
                    let gone = self.gone.get(key);
                    gone.is_some_and(|gone| gone.removed_at > base.head_sequence)
                        || self.disputed.contains_key(key)
                };
                let out_since = was.is_some() || banned_here.is_some() || keys.iter().any(removed);
                if !out_since {
                    // Whom this record never knew, or who was out before.
                    continue;
                }
                let (what, again) = if let Some(key) = banned_here {
                    banned.extend(keys.iter().copied());
                    let ban = PbChange::Ban(self.ban_of(key, *there));
                    (Lacked::Banned(named), ban)
                } else {
                    let kick = pb::Kick {
                        member: to.clone(),
                        ..Default::default()
                    };
                    let what = match member.bot.is_some() || keys.iter().any(removed) {
                        true => Lacked::Removed(named),
                        false => Lacked::Left(named),
                    };
                    (what, PbChange::Kick(kick))
                };
                let again = match &member.bot {
                    Some(_) => PbChange::RemoveBot(pb::RemoveBot { bot: to }),
                    None => again,
                };
                lacks.push(Lack {
                    what,
                    there: Some(*there),
                    again: Some(again),
                });
                continue;
            };
            let of = |what, again| Lack {
                what,
                there: Some(*there),
                again,
            };
            let ours = &self.members[here];
            if ours.timeout_until > now && ours.timeout_until > member.timeout_until {
                let again = PbChange::Timeout(pb::Timeout {
                    member: to,
                    until: ours.timeout_until,
                    ..Default::default()
                });
                lacks.push(of(Lacked::TimedOut(named), Some(again)));
            }
            let changed = { keys.iter() }
                .any(|key| self.retired.contains(key) && !base.retired.contains(key));
            if changed && here != there {
                let before = self.retired.contains(there);
                lacks.push(of(Lacked::Keys(named, before), None));
                continue;
            }
            let recovery = |member: &Member| member.identity.recovery();
            let replaced = was.is_none_or(|key| recovery(&base.members[key]) != recovery(ours));
            if replaced && recovery(ours) != recovery(member) {
                lacks.push(of(Lacked::Recovery(named), None));
            }
            let (ours, there) = (ours.identity.document(), member.identity.document());
            let before = was.map(|key| base.members[key].identity.document());
            let lists =
                |document: &identity::Document, key: &PublicKey| document.device(key).is_ok();
            let back = there
                .devices
                .iter()
                .map(|device| &device.device_key)
                .any(|key| {
                    lists(there, key)
                        && !lists(ours, key)
                        && (ours.revoked.contains(key)
                            || before.is_some_and(|before| lists(before, key)))
                });
            if back {
                lacks.push(of(Lacked::Devices(named), None));
            }
            if let (Some(ours), Some(bot)) = (&self.members[here].bot, &member.bot) {
                self.grants_lacked(ours, bot, base, (named, &of), lacks);
            }
        }
        // Out of both, but free to come back there.
        for key in self.bans.keys() {
            let keys = self.keys_of(key, theirs);
            let known = |c: &Self| keys.iter().any(|key| c.bans.contains_key(key));
            if banned.contains(key) || known(base) || known(theirs) {
                continue;
            }
            banned.extend(keys.iter().copied());
            let there = theirs.renamed_to(key);
            lacks.push(Lack {
                what: Lacked::BannedOut(*key),
                there: None,
                again: Some(PbChange::Ban(self.ban_of(key, there))),
            });
        }
    }

    fn ban_of(&self, key: &PublicKey, there: PublicKey) -> pb::Ban {
        let sealed = self.sealed_ban_reasons.get(key).cloned();
        pb::Ban {
            suspend: false,
            member: there.to_vec(),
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
        // Of those whose key is another here.
        for (key, member) in &base.members {
            let here = self.key_here(key, theirs).filter(|here| here != key);
            if let Some(here) = here {
                let now = &self.members[&here].roles;
                let less: BTreeSet<Id> = member.roles.difference(now).copied().collect();
                if !less.is_empty() {
                    rights.members.insert(*key, less);
                }
            }
        }
        rights.settle(theirs);
        let gone = |id: &&Id| !self.roles.contains_key(id) && theirs.roles.contains_key(id);
        let mut deleted = BTreeSet::new();
        for id in base.roles.keys().filter(gone) {
            deleted.insert(*id);
            let now = theirs.roles[id].permissions;
            let less = rights.roles.get(id).copied().unwrap_or(Permissions::NONE);
            let had = |who: &PublicKey| {
                let keys = theirs.keys_of(who, base);
                let had = keys.iter().filter_map(|key| base.members.get(key));
                had.flat_map(|member| &member.roles).any(|role| role == id)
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
            let named = self.named_at(there, theirs, base);
            lacks.push(Lack {
                what: Lacked::Roles(named),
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
            let subject = match subject {
                Subject::Member(who) => Subject::Member(self.named_at(who, theirs, base)),
                role => *role,
            };
            lacks.push(Lack {
                what: match place {
                    Place::Channel(id) => Lacked::InChannel(*id, subject),
                    Place::Category(id) => Lacked::InCategory(*id, subject),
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
        let same = |a: &PublicKey, b: &PublicKey| self.keys_of(a, theirs).contains(b);
        if !same(&base.owner, &self.owner) && !same(&theirs.owner, &self.owner) {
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
    }

    /// Whether the invite with `hash`, still open in `theirs`, is over here:
    /// ended or unknown, or else open no more with nobody left who may come back
    /// there by it. While a member here who came since `base` is missing from
    /// `theirs`, one used up stays, as it may be the way they get back.
    pub(super) fn invite_ended(&self, hash: &Hash, theirs: &Self, base: &Self, now: u64) -> bool {
        let Some(invite) = self.invites.get(hash).filter(|invite| !invite.revoked) else {
            return true;
        };
        let missing =
            |key: &PublicKey| !base.has_person(key, self) && !theirs.has_person(key, self);
        !is_open(invite, now) && !self.members.keys().any(missing)
    }

    fn ways_in_lacked_by(
        &self,
        theirs: &Self,
        base: &Self,
        me: &PublicKey,
        now: u64,
        lacks: &mut Vec<Lack>,
    ) {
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
        for (id, before) in &base.webhooks {
            let Some(there) = theirs.webhooks.get(id) else {
                continue;
            };
            match self.webhooks.get(id) {
                // It went with its channel.
                None if !self.channels.contains_key(&there.channel) => {}
                None => {
                    let again = PbChange::DeleteWebhook(pb::DeleteWebhook { webhook: *id });
                    lacks_this(Lacked::Webhook(*id), Some(again));
                }
                Some(here)
                    if here.token_hash != before.token_hash
                        && there.token_hash == before.token_hash =>
                {
                    // Only this person's own: whoever chose it can post there.
                    let again = (here.maker == *me).then(|| {
                        PbChange::RotateWebhook(pb::RotateWebhook {
                            webhook: *id,
                            token_hash: here.token_hash.to_vec(),
                        })
                    });
                    lacks_this(Lacked::WebhookAddress(*id), again);
                }
                Some(_) => {}
            }
        }
        let copy = |host: Option<&Host>, homes: bool| {
            let homes = match homes {
                true => pb::ReplicaHomes::On,
                false => pb::ReplicaHomes::Off,
            };
            PbChange::ReplicaSet(pb::ReplicaSet {
                remove: host.into_iter().map(ToString::to_string).collect(),
                homes: homes as i32,
                ..Default::default()
            })
        };
        for host in base.replica_servers.intersection(&theirs.replica_servers) {
            // What holds the whole of it is no copy.
            let hub = theirs.hub.as_ref().is_some_and(|hub| hub.domain == *host);
            if !hub && !self.replica_servers.contains(host) {
                let again = copy(Some(host), theirs.replicas_on_homes);
                lacks_this(Lacked::Copy(host.clone()), Some(again));
            }
        }
        if base.replicas_on_homes && theirs.replicas_on_homes && !self.replicas_on_homes {
            lacks_this(Lacked::CopiesOnHomes, Some(copy(None, false)));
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
                        rules: self.automod.clone(),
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

    /// The key that whoever is a member by `key` had in `base`, or that one.
    fn named_at(&self, key: &PublicKey, theirs: &Self, base: &Self) -> PublicKey {
        let keys = self.keys_of(key, theirs);
        let was = keys.iter().find(|key| base.members.contains_key(key));
        *was.unwrap_or(key)
    }

    /// The key whoever had `key` changed it to here.
    fn renamed_to(&self, key: &PublicKey) -> PublicKey {
        match newest_subject(self, Subject::Member(*key)) {
            Subject::Member(key) => key,
            Subject::Role(_) => *key,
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
