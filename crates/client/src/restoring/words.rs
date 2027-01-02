//! What is said of people and of what they did in the log, as the person reads
//! it where two logs part.

use moose_core::community::{Community, Id};
use moose_core::keys::PublicKey;
use moose_core::names::{OTHER_PLACEHOLDER, PLACEHOLDER};
use moose_proto::v1::{self as pb, community_entry::Change};

use super::Divergence;
use super::host::DivergenceView;

/// What stands for the name of somebody who has none here.
const SOMEONE: &str = "someone";

/// One who left and whom nothing here names.
pub(crate) const GONE: &str = "someone who isn't here any more";

/// `who`, as [`Engine::who`] says it, at the head of a sentence. A name stays as
/// it is.
pub(crate) fn first(who: &str) -> String {
    match who.strip_prefix(SOMEONE) {
        Some(rest)
            if [" unnamed (", " (", " who isn't here"]
                .iter()
                .any(|is| rest.starts_with(is)) =>
        {
            format!("Someone{rest}")
        }
        _ => who.to_owned(),
    }
}

impl Divergence {
    /// Whether `c` takes `change` by this member next, which it then holds.
    pub(crate) fn takes(
        &self,
        view: &DivergenceView<'_>,
        c: &mut Community,
        change: &Change,
    ) -> bool {
        let entry = moose_core::community::sign_entry(
            view.signing_key(),
            c.head_sequence + 1,
            Some(c.head_hash),
            view.next_time(c),
            change.clone(),
        );
        let taken = c.check_new(&entry);
        taken.and_then(|()| c.apply(&entry).map(|_| ())).is_ok()
    }

    /// What people call `member` here, with the word that says so where it isn't
    /// certain who they are.
    pub(crate) fn who(&self, view: &DivergenceView<'_>, member: &PublicKey) -> String {
        match view.shown_community() {
            Some(c) => self.who_in(view, &c, member),
            None if *member == view.identity() => "You".to_owned(),
            None => GONE.to_owned(),
        }
    }

    /// The same, of the record `shown`, its names opened: a nickname, or else what
    /// they are called ([`Engine::called`]).
    pub(crate) fn who_in(
        &self,
        view: &DivergenceView<'_>,
        shown: &Community,
        member: &PublicKey,
    ) -> String {
        if *member == view.identity() {
            return "You".to_owned();
        }
        let here = shown.members.get(member);
        let nickname = here.map(|m| m.nickname.as_str());
        let nickname = nickname.filter(|n| !matches!(*n, "" | PLACEHOLDER | OTHER_PLACEHOLDER));
        let called = view.called_in(Some(shown), member);
        let name = nickname.map(str::to_owned).or(called.name);
        let address = moose_core::member::address(member);
        let mark = address.name().get(2..8).unwrap_or_default();
        match (name, called.unsure.map(crate::Unsure::words)) {
            (Some(name), None) => name,
            (Some(name), Some(word)) => format!("{name} ({word})"),
            (None, Some(word)) => format!("{SOMEONE} ({mark}, {word})"),
            (None, None) if here.is_some() => format!("{SOMEONE} unnamed ({mark})"),
            (None, None) => GONE.to_owned(),
        }
    }

    /// The same, by the names in the record `c`.
    pub(super) fn what_it_did_in(
        &self,
        view: &DivergenceView<'_>,
        c: &Community,
        change: &Change,
    ) -> Option<String> {
        use pb::set_overwrite::{Subject, Target};
        let of = |key: &[u8]| {
            let key = PublicKey::from_bytes(key).ok();
            key.map_or_else(|| "somebody".to_owned(), |key| self.who_in(view, c, &key))
        };
        let channel = |id: Id| {
            let name = c.channels.get(&id).map(|c| c.name.as_str());
            format!("the channel {}", name.unwrap_or("that is gone"))
        };
        let role = |id: Id| match c.roles.get(&id) {
            Some(role) if id != 0 => format!("the role {}", role.name),
            _ => "everyone's role".to_owned(),
        };
        Some(match change {
            Change::Leave(_) => "left".to_owned(),
            Change::Kick(k) => format!("removed {}", of(&k.member)),
            Change::Ban(b) => format!("banned {}", of(&b.member)),
            Change::Timeout(t) => format!("timed out {}", of(&t.member)),
            Change::RevokeInvite(i) => {
                let hash = <[u8; 32]>::try_from(i.code_hash.as_slice()).ok();
                let invite = hash.and_then(|hash| c.invites.get(&hash))?;
                format!(
                    "ended an invite made by {}",
                    self.who(view, &invite.creator)
                )
            }
            Change::SetCommunity(s) if s.join_policy.is_some() => {
                "let people join by invite only".to_owned()
            }
            Change::SetCommunity(_) => {
                "changed how new members are checked, or the automatic moderation".to_owned()
            }
            Change::ReplicaSet(r) if r.remove.is_empty() => {
                "ended the copies on the members' own servers".to_owned()
            }
            Change::ReplicaSet(r) => format!("ended the copy on {}", r.remove.join(", ")),
            Change::DeleteChannel(d) => format!("deleted {}", channel(d.channel)),
            Change::EditChannel(e) => format!("changed {}", channel(e.channel)),
            Change::EditRole(r) => format!("took permissions from {}", role(r.role)),
            Change::DeleteRole(r) => format!("deleted {}", role(r.role)),
            Change::MoveRole(r) => format!("moved {}", role(r.role)),
            Change::SetMemberRoles(s) => format!("took roles from {}", of(&s.member)),
            Change::SetOverwrite(o) => {
                let place = match o.target {
                    Some(Target::Channel(id)) => channel(id),
                    Some(Target::Category(id)) => {
                        format!("the category {}", c.categories.get(&id)?.name)
                    }
                    None => return None,
                };
                let whose = match &o.subject {
                    Some(Subject::Role(id)) => role(*id),
                    Some(Subject::Member(m)) => of(m),
                    None => return None,
                };
                format!("changed what {whose} may do in {place}")
            }
            Change::RemoveBot(b) => format!("removed the bot {}", of(&b.bot)),
            Change::EditBot(b) => format!("changed what the bot {} may do", of(&b.bot)),
            _ => return None,
        })
    }
}
