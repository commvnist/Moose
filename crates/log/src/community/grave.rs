//! What [`gives_power`] compares, and what becomes of an entry that lacks the
//! second signature it takes.

use super::*;
use crate::permissions::{RoleStands, Stands};

/// What of the state an entry without a second signature may have to give
/// back.
pub(super) enum Kept {
    Nothing,
    Member(PublicKey, BTreeSet<Id>),
    Address(Option<Addressed>, u64),
    All(Box<Community>),
}

impl Community {
    /// Who has power here, and who would be given it. `before` is how it stood
    /// before the change that led here.
    pub(super) fn standing(&self, before: Option<&Standing>) -> Standing {
        let mut held = BTreeSet::from([EVERYONE]);
        let mut people = BTreeMap::new();
        let rights = |id: &Id| { self.roles.get(id) }.map_or(Permissions::NONE, |r| r.permissions);
        let everyone = rights(&EVERYONE).power();
        for (who, member) in self.members.iter().filter(|(_, m)| !m.roles.is_empty()) {
            held.extend(&member.roles);
            if self.acts_as_owner(who) || member.bot.is_some() {
                continue;
            }
            let all = member.roles.iter().map(rights);
            let all = all.fold(everyone, |all, more| all.union(more.power()));
            let stands = Stands {
                rights: all,
                rank: self.rank(who),
            };
            people.insert(*who, stands);
        }
        let roles = self.role_order.iter().map(|id| RoleStands {
            id: *id,
            rights: rights(id).power(),
            held: held.contains(id),
        });
        let channels = self.channels.iter();
        let channels = channels.map(|(id, c)| (false, *id, self.overwrites_of(c)));
        let categories = self.categories.iter();
        let categories = categories.map(|(id, c)| (true, *id, &c.overwrites));
        let set = channels.chain(categories).flat_map(|(category, id, all)| {
            let all = all.iter();
            all.map(move |(whose, set)| ((category, id, *whose), set.allow.power()))
        });
        let named = |who: Option<PublicKey>, at| who.map(|who| (who, at));
        let asked = before.map(|before| {
            let deputy = before.deputy.map(|(who, _)| who);
            [Some(before.owner), deputy]
        });
        Standing {
            conversation: self.is_conversation(),
            owner: self.owner,
            offered: named(self.offered_to, self.offer_changed),
            deputy: named(self.deputy, self.deputy_changed),
            addressed: self.address_changed,
            begun: self.begun.len(),
            roles: roles.collect(),
            people,
            overwrites: set.filter(|(_, may)| !may.is_empty()).collect(),
            stayed: { asked.into_iter().flatten().flatten() }
                .filter(|who| self.is_member(who))
                .collect(),
        }
    }

    /// Whether `change` by `author`, made next at `time`, counts only with their
    /// second signature. False too where it doesn't count at all.
    pub fn needs_second(&self, author: &PublicKey, change: &PbChange, time: u64) -> bool {
        let stood = self.standing(None);
        self.with_change(author, change, time)
            .is_ok_and(|after| gives_power(&stood, &after.standing(Some(&stood))))
    }

    /// Whether `way` is the password's or the recovery key's of `who`, a member
    /// here, for what they sign at `at`.
    pub fn is_way(&self, who: &PublicKey, way: &PublicKey, at: u64) -> bool {
        let member = self.members.get(who);
        member.is_some_and(|m| m.account.which_way(way, at).is_some())
    }

    /// What `change` might have to give back. A whole copy is dear in a large
    /// community, so it is made for those alone that can give power; which do
    /// is for [`gives_power`] to say, of every entry.
    pub(super) fn kept(&self, change: &PbChange) -> Kept {
        match change {
            PbChange::SetMemberRoles(c) => {
                let who = key(&c.member).ok();
                let member = who.and_then(|who| Some((who, self.members.get(&who)?)));
                member.map_or(Kept::Nothing, |(who, m)| Kept::Member(who, m.roles.clone()))
            }
            PbChange::NewAddress(_) => {
                Kept::Address(self.new_address.clone(), self.address_changed)
            }
            PbChange::SetCommunity(c) if c.offer_to.as_ref().is_none_or(Vec::is_empty) => {
                Kept::Nothing
            }
            PbChange::SetCommunity(_)
            | PbChange::CreateRole(_)
            | PbChange::EditRole(_)
            | PbChange::MoveRole(_)
            | PbChange::TakeOver(_)
            | PbChange::Deputy(_)
            | PbChange::NewBeginning(_) => Kept::All(Box::new(self.clone())),
            // Takes away, or is refused by itself where it would give any of
            // the three rights (an overwrite, a bot's grants); who joins has no
            // role.
            PbChange::DeleteRole(_)
            | PbChange::SetOverwrite(_)
            | PbChange::Found(_)
            | PbChange::CreateCategory(_)
            | PbChange::EditCategory(_)
            | PbChange::DeleteCategory(_)
            | PbChange::CreateChannel(_)
            | PbChange::EditChannel(_)
            | PbChange::DeleteChannel(_)
            | PbChange::CreateInvite(_)
            | PbChange::RevokeInvite(_)
            | PbChange::Join(_)
            | PbChange::Leave(_)
            | PbChange::Kick(_)
            | PbChange::Ban(_)
            | PbChange::Unban(_)
            | PbChange::Timeout(_)
            | PbChange::SetNickname(_)
            | PbChange::DeleteMessage(_)
            | PbChange::Account(_)
            | PbChange::AddBot(_)
            | PbChange::EditBot(_)
            | PbChange::RemoveBot(_)
            | PbChange::HubMove(_)
            | PbChange::ReplicaSet(_)
            | PbChange::LostBranch(_)
            | PbChange::CreateWebhook(_)
            | PbChange::RotateWebhook(_)
            | PbChange::DeleteWebhook(_) => Kept::Nothing,
        }
    }

    pub(super) fn put_back(&mut self, kept: Kept) {
        match kept {
            Kept::Nothing => debug_assert!(false, "no such change gives power"),
            Kept::Member(who, roles) => {
                if let Some(member) = self.members.get_mut(&who) {
                    member.roles = roles;
                }
            }
            Kept::Address(was, changed) => {
                (self.new_address, self.address_changed) = (was, changed);
            }
            Kept::All(was) => *self = *was,
        }
    }
}
