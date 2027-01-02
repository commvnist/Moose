//! What was done at a server that was put back to an older state since then, by
//! whom, and whether they may by what this record holds.
//!
//! How things stand there is compared with this record as it is
//! ([`Onward::stands`]). Who made the difference is known from the server's
//! entries, which are read one after another ([`Onward::take`]), each by what it
//! changed there, not by what it says in full: whoever sets somebody's roles
//! anew says nothing of a role that was taken here and that they were still
//! shown.
//!
//! Somebody did it by right who is in this record by the same key and may here
//! all that they may there, or who came in there by a way that is open here or
//! that such a person opened, and has no more than everybody. Anything else
//! counts as undue, also where a longer look would find a right to it: then
//! the owner is asked, and nothing is followed in silence.
//!
//! Roles, channels and categories are named by the number of the entry that made
//! them, and both records gave out the same numbers since: those of the
//! server's are moved on past this record's, where nothing has them.

use super::parted::{Lack, Lacked};
use super::places::Place;
use super::*;

/// Something that was done in the server's record since and is so there, and not
/// in this one. By the server's keys and numbers.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Undue {
    /// Somebody is a member there and not here.
    Member(PublicKey),
    /// A member here isn't one there.
    Gone(PublicKey),
    Banned(PublicKey),
    Unbanned(PublicKey),
    TimedOut(PublicKey),
    Approved(PublicKey),
    /// A member there has a key that isn't theirs here.
    Keys(PublicKey),
    Recovery(PublicKey),
    Owner,
    Offered(PublicKey),
    Role(PublicKey, Id),
    RoleTaken(PublicKey, Id),
    /// What a role may do.
    May(Id),
    RoleMade(Id),
    RoleDeleted(Id),
    RoleOrder,
    InChannel(Id, Subject),
    InCategory(Id, Subject),
    /// A channel's category, whether it follows that, or its slow mode.
    Placed(Id),
    ChannelMade(Id),
    ChannelDeleted(Id),
    CategoryDeleted(Id),
    Grants(PublicKey),
    Invite(Hash),
    Joining,
    Verification,
    Automod,
    Retention,
    Timer,
    /// Messages that this member deleted.
    Messages(PublicKey),
    /// Whatever else this member did there without a right to, by this record.
    Else(PublicKey),
}

/// Who made something so there, where an entry says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct By {
    /// The key it is signed with.
    pub author: PublicKey,
    /// When, as it says.
    pub at: u64,
    /// The permissions it changed, or how many messages it deleted, or other
    /// things it did.
    pub bits: u64,
    /// They may, by this record.
    pub by_right: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stands {
    pub what: Undue,
    pub by: Option<By>,
}

impl Stands {
    /// Whoever did it may: it is told, and nobody has to decide about it.
    pub fn by_right(&self) -> bool {
        self.by.is_some_and(|by| by.by_right)
    }
}

/// The server's record from where it parts from this one on, beside this one.
#[derive(Clone, Debug)]
pub struct Onward {
    /// The last entry both hold.
    after: u64,
    /// By how much the numbers given out there since are moved on here.
    shift: u64,
    /// The state at that entry.
    base: Community,
    there: Community,
    here: Community,
    /// The offers of the community that this record held since the two part,
    /// each by its signature: one that is made again there is no new one.
    orders: BTreeSet<Vec<u8>>,
    /// Who came in there by right, and the invites made there by right.
    came: BTreeSet<PublicKey>,
    opened: BTreeSet<Hash>,
    did: BTreeMap<Undue, By>,
}

fn of(all: Option<&BTreeMap<Subject, Overwrite>>, subject: &Subject) -> Overwrite {
    all.and_then(|all| all.get(subject))
        .copied()
        .unwrap_or_default()
}

pub(super) fn is_open(invite: &Invite, now: u64) -> bool {
    !invite.revoked
        && (invite.expires_at == 0 || invite.expires_at > now)
        && (invite.max_uses == 0 || invite.uses < invite.max_uses)
}

impl Onward {
    /// `base` is the last state both hold, `ours` this record, and `since`
    /// its entries after `base`.
    pub fn new(base: Community, ours: Community, since: &[Signed]) -> Self {
        let orders = since
            .iter()
            .filter_map(|signed| match open_entry(signed).ok()?.0.change? {
                PbChange::SetCommunity(c) => Some(c.offer_order?.signature),
                _ => None,
            });
        Self {
            after: base.head_sequence,
            shift: ours.head_sequence.saturating_sub(base.head_sequence),
            orders: orders.collect(),
            base: base.clone(),
            there: base,
            here: ours,
            came: BTreeSet::new(),
            opened: BTreeSet::new(),
            did: BTreeMap::new(),
        }
    }

    /// The server's record.
    pub fn there(&self) -> &Community {
        &self.there
    }

    /// The number here of what the server gave `id`.
    fn id(&self, id: Id) -> Id {
        match id > self.after {
            true => id.saturating_add(self.shift),
            false => id,
        }
    }

    /// The key here of whoever has `key` there.
    fn key(&self, key: &PublicKey) -> PublicKey {
        self.here.key_here(key, &self.there).unwrap_or(*key)
    }

    fn subject(&self, subject: &Subject) -> Subject {
        match subject {
            Subject::Role(id) => Subject::Role(self.id(*id)),
            Subject::Member(who) => Subject::Member(self.key(who)),
        }
    }

    fn place(&self, place: Place) -> Place {
        match place {
            Place::Channel(id) => Place::Channel(self.id(id)),
            Place::Category(id) => Place::Category(self.id(id)),
        }
    }

    /// The server's next entry. Err where it doesn't follow there.
    pub fn take(&mut self, signed: &Signed) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        let change = entry.change.ok_or(EntryError::Malformed)?;
        let by_right = self.by_right(&author, &change, entry.created_at);
        let does = self.does(&author, entry.sequence, &change);
        self.there.apply(signed)?;
        if by_right {
            match &change {
                PbChange::Join(_) => {
                    self.came.insert(author);
                }
                PbChange::AddBot(_) => {
                    let added = does.iter().filter_map(|(what, _)| match what {
                        Undue::Member(bot) => Some(*bot),
                        _ => None,
                    });
                    self.came.extend(added);
                }
                PbChange::CreateInvite(c) => {
                    let hash = Hash::try_from(c.code_hash.as_slice());
                    self.opened.extend(hash);
                }
                PbChange::RotateIdentity(_) => {
                    let moved = does.iter().filter_map(|(what, _)| match what {
                        Undue::Keys(new) => Some(*new),
                        _ => None,
                    });
                    self.came.extend(moved);
                }
                _ => {}
            }
        }
        for (what, bits) in does {
            let before = self.did.get(&what).copied();
            // What both did is told by whoever may not.
            if by_right && before.is_some_and(|before| !before.by_right) {
                continue;
            }
            let before = before.filter(|before| before.by_right == by_right);
            let before = before.map_or(0, |by| by.bits);
            let by = By {
                author,
                at: entry.created_at,
                bits: match what {
                    Undue::Messages(_) | Undue::Else(_) => before + 1,
                    _ => before | bits,
                },
                by_right,
            };
            self.did.insert(what, by);
        }
        Ok(())
    }

    /// Whether `author` may all here that they may there, at `at`.
    fn is_entitled(&self, author: &PublicKey, at: u64) -> bool {
        let (there, here) = (&self.there, &self.here);
        let may = there.base_permissions(author);
        let mine = match here.members.get(author) {
            Some(member) if member.timeout_until > at => return false,
            Some(_) => here.base_permissions(author),
            None if !self.came.contains(author) => return false,
            // By a key of after the two part, or somebody new.
            None => match here.key_here(author, there) {
                Some(mine) if here.members[&mine].timeout_until > at => return false,
                Some(mine) => here.base_permissions(&mine),
                None => here.roles[&EVERYONE].permissions,
            },
        };
        may.minus(mine).is_empty()
            && (!there.acts_as_owner(author) || here.acts_as_owner(&self.key(author)))
    }

    /// Whether `author` may make `change`, next there, by this record.
    fn by_right(&self, author: &PublicKey, change: &PbChange, at: u64) -> bool {
        let (there, here) = (&self.there, &self.here);
        let recovery = |c: &Community, who: &PublicKey| {
            let member = c.members.get(who)?;
            Some(member.identity.recovery())
        };
        // Signed by a recovery key: that of whoever has `key`, as it is here.
        let same_recovery = |key: Option<PublicKey>| {
            let who = key.and_then(|key| there.member_with_key(&key).ok());
            who.is_some_and(|who| match here.key_here(&who, there) {
                Some(mine) => recovery(here, &mine) == recovery(there, &who),
                None => self.came.contains(&who),
            })
        };
        match change {
            PbChange::Join(c) => {
                let keys = here.keys_of(author, there);
                let Ok(named) = invite_named(c) else {
                    return false;
                };
                let open = named.map_or(here.join_policy == JoinPolicy::Open, |hash| {
                    self.opened.contains(&hash) || { here.invites.get(&hash) }
                        .is_some_and(|i| is_open(i, at) && !here.maker_out(i))
                });
                // Somebody known here has the recovery key they have here.
                let document = c.identity_document.as_ref().map(identity::verify_document);
                let document = document.and_then(Result::ok).map(|d| d.recovery);
                let same = here
                    .key_here(author, there)
                    .is_none_or(|mine| document == Some(here.members[&mine].identity.recovery()));
                open && same && !keys.iter().any(|key| here.bans.contains_key(key))
            }
            PbChange::RotateIdentity(c) => same_recovery(key_replaced(c)),
            PbChange::ChangeRecovery(c) => {
                let named = c.statement.as_ref();
                let named = named.and_then(|s| pb::RecoveryChange::decode(s.body.as_slice()).ok());
                same_recovery(named.and_then(|n| key(&n.identity_key).ok()))
            }
            PbChange::UpdateIdentity(c) => {
                let document = c.document.as_ref().map(identity::verify_document);
                same_recovery(document.and_then(Result::ok).map(|d| d.identity_key))
            }
            PbChange::SetCommunity(c) if c.offer_to.as_ref().is_some_and(|to| !to.is_empty()) => {
                let order = c.offer_order.as_ref();
                self.is_entitled(author, at)
                    && here.acts_as_owner(&self.key(author))
                    && order.is_some_and(|order| !self.orders.contains(&order.signature))
                    && same_recovery(Some(*author))
            }
            // Anybody may, but by a key they replaced here it isn't they.
            PbChange::Leave(_) => here.is_member(author) || self.came.contains(author),
            // Who owns it was known here to be somebody else.
            PbChange::TakeOver(_) | PbChange::NewBeginning(_) => false,
            _ => self.is_entitled(author, at),
        }
    }

    /// What `change` does there, next after how things stand there now, with the
    /// permissions it changes.
    fn does(&self, author: &PublicKey, sequence: Id, change: &PbChange) -> Vec<(Undue, u64)> {
        use pb::set_overwrite::{Subject as Whose, Target};
        let there = &self.there;
        let who = |bytes: &[u8]| key(bytes).ok();
        let all = |does: Vec<Option<Undue>>| -> Vec<(Undue, u64)> {
            { does.into_iter().flatten() }
                .map(|what| (what, u64::MAX))
                .collect()
        };
        match change {
            // Of no weight: names, and what a key is bound to. Who owns it is
            // seen by itself.
            PbChange::Found(_)
            | PbChange::BindIdentity(_)
            | PbChange::SetNickname(_)
            | PbChange::EditCategory(_)
            | PbChange::NewBeginning(_)
            // No log takes these.
            | PbChange::HubMove(_)
            | PbChange::ReplicaSet(_)
            | PbChange::LostBranch(_)
            // Only in older logs.
            | PbChange::CreateWebhook(_)
            | PbChange::RotateWebhook(_)
            | PbChange::DeleteWebhook(_) => Vec::new(),
            PbChange::CreateCategory(_) | PbChange::RevokeInvite(_) => {
                all(vec![Some(Undue::Else(*author))])
            }
            PbChange::Join(_) => all(vec![
                Some(Undue::Member(*author)),
                Some(Undue::Keys(*author)),
                Some(Undue::Recovery(*author)),
            ]),
            PbChange::UpdateIdentity(c) => {
                let document = c.document.as_ref().map(identity::verify_document);
                let document = document.and_then(Result::ok);
                all(vec![document.map(|d| Undue::Recovery(d.identity_key))])
            }
            PbChange::ChangeRecovery(c) => {
                let named = c.statement.as_ref();
                let named = named.and_then(|s| pb::RecoveryChange::decode(s.body.as_slice()).ok());
                let member = named.and_then(|n| there.member_with_key(&who(&n.identity_key)?).ok());
                all(vec![member.map(Undue::Recovery)])
            }
            PbChange::RotateIdentity(c) => {
                let named = c.statement.as_ref();
                let named =
                    named.and_then(|s| pb::RotationStatement::decode(s.body.as_slice()).ok());
                let new = named.as_ref().and_then(|n| who(&n.new_identity_key));
                let old = named.and_then(|n| there.member_with_key(&who(&n.old_identity_key)?).ok());
                all(vec![
                    new.map(Undue::Keys),
                    new.map(Undue::Recovery),
                    old.map(Undue::Gone),
                ])
            }
            // By a key they replaced here, it is somebody else who leaves.
            PbChange::Leave(_) => all(vec![Some(Undue::Gone(*author))]),
            PbChange::Kick(c) => all(vec![who(&c.member).map(Undue::Gone)]),
            PbChange::RemoveBot(c) => all(vec![who(&c.bot).map(Undue::Gone)]),
            PbChange::Ban(c) => {
                let member = who(&c.member);
                all(vec![member.map(Undue::Gone), member.map(Undue::Banned)])
            }
            PbChange::Unban(c) => all(vec![who(&c.member).map(Undue::Unbanned)]),
            PbChange::Timeout(c) => {
                let member = who(&c.member);
                let approved = member.filter(|_| c.approve).map(Undue::Approved);
                all(vec![member.map(Undue::TimedOut), approved])
            }
            PbChange::TakeOver(_) => all(vec![Some(Undue::Owner)]),
            PbChange::SetCommunity(c) => self.sets(c),
            PbChange::AddBot(c) => {
                let bot = c.card.as_ref().and_then(|card| open_card(card).ok());
                let bot = bot.map(|card| card.identity.current_key());
                all(vec![bot.map(Undue::Member), bot.map(Undue::Grants)])
            }
            PbChange::EditBot(c) => all(vec![who(&c.bot).map(Undue::Grants)]),
            PbChange::DeleteCategory(c) => all(vec![Some(Undue::CategoryDeleted(c.category))]),
            PbChange::CreateChannel(_) => all(vec![Some(Undue::ChannelMade(sequence))]),
            PbChange::EditChannel(c) => {
                let placed = there.channels.get(&c.channel).is_some_and(|was| {
                    c.category.is_some_and(|to| to != was.category.unwrap_or(0))
                        || c.synced_with_category.is_some_and(|to| to != was.synced)
                        || c.slowmode_seconds.is_some_and(|to| to != was.slowmode_seconds)
                });
                all(vec![placed.then_some(Undue::Placed(c.channel))])
            }
            PbChange::DeleteChannel(c) => all(vec![Some(Undue::ChannelDeleted(c.channel))]),
            PbChange::CreateRole(_) => all(vec![Some(Undue::RoleMade(sequence))]),
            PbChange::EditRole(c) => match (c.permissions, there.roles.get(&c.role)) {
                (Some(to), Some(was)) => vec![(
                    Undue::May(c.role),
                    was.permissions.0 ^ Permissions::from_bits(to).0,
                )],
                _ => Vec::new(),
            },
            PbChange::DeleteRole(c) => all(vec![Some(Undue::RoleDeleted(c.role))]),
            PbChange::MoveRole(_) => all(vec![Some(Undue::RoleOrder)]),
            PbChange::SetMemberRoles(c) => {
                let Some(who) = who(&c.member) else {
                    return Vec::new();
                };
                let Some(was) = there.members.get(&who).map(|m| &m.roles) else {
                    return Vec::new();
                };
                let to: BTreeSet<Id> = c.roles.iter().copied().collect();
                let given = to.difference(was).map(|id| Undue::Role(who, *id));
                let taken = was.difference(&to).map(|id| Undue::RoleTaken(who, *id));
                given.chain(taken).map(|what| (what, u64::MAX)).collect()
            }
            PbChange::SetOverwrite(c) => {
                let place = match c.target {
                    Some(Target::Channel(id)) => Place::Channel(id),
                    Some(Target::Category(id)) => Place::Category(id),
                    None => return Vec::new(),
                };
                let subject = match &c.subject {
                    Some(Whose::Role(id)) => Some(Subject::Role(*id)),
                    Some(Whose::Member(bytes)) => who(bytes).map(Subject::Member),
                    None => None,
                };
                let Some(subject) = subject else {
                    return Vec::new();
                };
                let was = of(there.in_force_at(place), &subject);
                let bits = was.allow.0 ^ Permissions::from_bits(c.allow).0;
                let denied = was.deny.0 ^ Permissions::from_bits(c.deny).0;
                vec![(in_place(place, subject), bits | denied)]
            }
            PbChange::CreateInvite(c) => {
                let hash = Hash::try_from(c.code_hash.as_slice()).ok();
                all(vec![hash.map(Undue::Invite)])
            }
            // Of what isn't here any more either none matters.
            PbChange::DeleteMessage(c) => {
                let here = self.here.channels.contains_key(&self.id(c.channel));
                all(vec![here.then_some(Undue::Messages(*author))])
            }
        }
    }

    fn sets(&self, c: &pb::SetCommunity) -> Vec<(Undue, u64)> {
        let there = &self.there;
        let policy = match there.join_policy {
            JoinPolicy::InviteOnly => pb::JoinPolicy::InviteOnly,
            JoinPolicy::Open => pb::JoinPolicy::Open,
        } as i32;
        let level = level_there(there.verification);
        let timer = there.message_timer;
        let to = c.offer_to.as_deref().and_then(|to| key(to).ok());
        let does = [
            (c.join_policy.is_some_and(|to| to != policy), Undue::Joining),
            (
                c.verification_level.is_some_and(|to| to != level),
                Undue::Verification,
            ),
            (
                c.retention_days
                    .is_some_and(|to| to != there.retention_days),
                Undue::Retention,
            ),
            (
                c.message_timer_seconds.is_some_and(|to| to != timer),
                Undue::Timer,
            ),
            (
                c.automod
                    .as_ref()
                    .is_some_and(|to| to.rules != there.automod),
                Undue::Automod,
            ),
        ];
        let does = does.into_iter().filter_map(|(is, what)| is.then_some(what));
        does.chain(to.map(Undue::Offered))
            .map(|what| (what, u64::MAX))
            .collect()
    }

    fn rules(&self, rules: &[pb::AutomodRule]) -> Vec<pb::AutomodRule> {
        let mut rules = rules.to_vec();
        for rule in &mut rules {
            let ids = { rule.exempt_roles.iter_mut() }.chain(&mut rule.exempt_channels);
            ids.for_each(|id| *id = self.id(*id));
        }
        rules
    }

    /// What was done there since and is so there at `now`, but for what `lacks`
    /// names.
    pub fn stands(&self, lacks: &[Lack], now: u64) -> Vec<Stands> {
        let mut all = Vec::new();
        for (what, by) in &self.did {
            // A ban says it.
            let said = matches!(what, Undue::Gone(who) if {
                let ban = Undue::Banned(*who);
                self.did.contains_key(&ban) && self.is_so(&ban, u64::MAX, now)
            });
            let light = matches!(what, Undue::Messages(_) | Undue::Else(_));
            let passed = by.by_right && (light || self.is_in_new(what));
            if !said && !passed && self.is_so(what, by.bits, now) && !named(what, lacks) {
                all.push(Stands {
                    what: what.clone(),
                    by: Some(*by),
                });
            }
        }
        let known: BTreeSet<Undue> = all.iter().map(|s: &Stands| s.what.clone()).collect();
        for what in self.more_there(now) {
            // By right, and passed over above.
            let passed = self.did.get(&what).is_some_and(|by| by.by_right);
            if !passed
                && !known.contains(&what)
                && !named(&what, lacks)
                && !taken(&what, lacks, &self.there)
            {
                all.push(Stands { what, by: None });
            }
        }
        all
    }

    /// Whether it is about the rights of a role or in a channel that was made
    /// there since, which is named itself.
    fn is_in_new(&self, what: &Undue) -> bool {
        match what {
            Undue::May(id) | Undue::Placed(id) => *id > self.after,
            Undue::InChannel(id, _) | Undue::InCategory(id, _) => *id > self.after,
            _ => false,
        }
    }

    fn overwrites_differ(&self, place: Place, subject: &Subject) -> Option<(Overwrite, Overwrite)> {
        let mine = self.subject(subject);
        let is_there = match subject {
            Subject::Role(id) => self.there.roles.contains_key(id),
            Subject::Member(who) => self.there.is_member(who),
        };
        let there = self.there.in_force_at(place)?;
        // What is only there gives nobody anything here.
        let here = self.here.in_force_at(self.place(place));
        is_there.then(|| (of(Some(there), subject), of(here, &mine)))
    }

    fn is_so(&self, what: &Undue, bits: u64, now: u64) -> bool {
        let (there, here) = (&self.there, &self.here);
        let both = |who: &PublicKey| {
            let mine = here.key_here(who, there)?;
            Some((there.members.get(who)?, &here.members[&mine]))
        };
        let bits = Permissions::from_bits(bits);
        let within = |a: Permissions| !a.minus(a.minus(bits)).is_empty();
        let differs = |place, subject: &Subject| {
            let differ = self.overwrites_differ(place, subject);
            differ.is_some_and(|(a, b)| {
                within(Permissions((a.allow.0 ^ b.allow.0) | (a.deny.0 ^ b.deny.0)))
            })
        };
        match what {
            Undue::Member(who) => there.is_member(who) && !here.has_person(who, there),
            Undue::Gone(who) => !there.has_person(who, here) && here.has_person(who, there),
            Undue::Banned(who) => {
                let keys = here.keys_of(who, there);
                keys.iter().any(|key| there.bans.contains_key(key))
                    && !keys.iter().any(|key| here.bans.contains_key(key))
            }
            Undue::Unbanned(who) => {
                let keys = here.keys_of(who, there);
                keys.iter().any(|key| here.bans.contains_key(key))
                    && !keys.iter().any(|key| there.bans.contains_key(key))
            }
            Undue::TimedOut(who) => both(who)
                .is_some_and(|(a, b)| a.timeout_until > now && a.timeout_until > b.timeout_until),
            Undue::Approved(who) => both(who).is_some_and(|(a, b)| a.approved && !b.approved),
            Undue::Keys(who) => {
                there.is_member(who)
                    && !here.been_members.contains(who)
                    && here.has_person(who, there)
            }
            Undue::Recovery(who) => {
                both(who).is_some_and(|(a, b)| a.identity.recovery() != b.identity.recovery())
            }
            Undue::Owner => self.key(&there.owner) != here.owner,
            Undue::Offered(to) => {
                there.offered_to == Some(*to) && here.offered_to != Some(self.key(to))
            }
            Undue::Role(who, id) => {
                let mine = both(who).map(|(_, b)| &b.roles);
                let theirs = there.members.get(who).map(|a| &a.roles);
                theirs.is_some_and(|roles| roles.contains(id))
                    && !mine.is_some_and(|roles| roles.contains(&self.id(*id)))
            }
            Undue::RoleTaken(who, id) => {
                there.roles.contains_key(id)
                    && both(who).is_some_and(|(a, b)| {
                        !a.roles.contains(id) && b.roles.contains(&self.id(*id))
                    })
            }
            Undue::May(id) => {
                let (a, b) = (there.roles.get(id), here.roles.get(&self.id(*id)));
                a.is_some_and(|a| {
                    let mine = b.map_or(Permissions::NONE, |b| b.permissions);
                    within(Permissions(a.permissions.0 ^ mine.0))
                })
            }
            Undue::RoleMade(id) => {
                there.roles.contains_key(id) && !here.roles.contains_key(&self.id(*id))
            }
            Undue::RoleDeleted(id) => {
                !there.roles.contains_key(id) && here.roles.contains_key(&self.id(*id))
            }
            Undue::RoleOrder => {
                let ids = there.role_order.iter().map(|id| self.id(*id));
                let theirs: Vec<Id> = ids.filter(|id| here.roles.contains_key(id)).collect();
                let mine = here.role_order.iter().filter(|id| theirs.contains(id));
                !mine.eq(&theirs)
            }
            Undue::InChannel(id, subject) => differs(Place::Channel(*id), subject),
            Undue::InCategory(id, subject) => differs(Place::Category(*id), subject),
            Undue::Placed(id) => {
                let (a, b) = (there.channels.get(id), here.channels.get(&self.id(*id)));
                a.zip(b).is_some_and(|(a, b)| {
                    let theirs = a.category.map(|id| self.id(id));
                    (theirs, a.synced, a.slowmode_seconds)
                        != (b.category, b.synced, b.slowmode_seconds)
                })
            }
            Undue::ChannelMade(id) => {
                there.channels.contains_key(id) && !here.channels.contains_key(&self.id(*id))
            }
            Undue::ChannelDeleted(id) => {
                !there.channels.contains_key(id) && here.channels.contains_key(&self.id(*id))
            }
            Undue::CategoryDeleted(id) => {
                !there.categories.contains_key(id) && here.categories.contains_key(&self.id(*id))
            }
            Undue::Grants(bot) => !self.grants_more(bot).is_empty(),
            Undue::Invite(hash) => {
                let is = |c: &Community| c.invites.get(hash).is_some_and(|i| is_open(i, now));
                is(there) && !is(here)
            }
            Undue::Joining => there.join_policy != here.join_policy,
            Undue::Verification => there.verification != here.verification,
            Undue::Automod => self.rules(&there.automod) != here.automod,
            Undue::Retention => there.retention_days != here.retention_days,
            Undue::Timer => there.message_timer != here.message_timer,
            Undue::Messages(_) | Undue::Else(_) => true,
        }
    }

    /// What a bot may do there and not here.
    fn grants_more(&self, bot: &PublicKey) -> BTreeMap<Id, Permissions> {
        let Some(there) = self.there.bot(bot) else {
            return BTreeMap::new();
        };
        let here = self.here.bot(bot);
        let more = there.grants.iter().map(|(id, may)| {
            let mine = here.and_then(|here| here.grants.get(&self.id(*id)).copied());
            (*id, may.minus(mine.unwrap_or_default()))
        });
        more.filter(|(_, may)| !may.is_empty()).collect()
    }

    /// Whoever and whatever has more there than here, whether or not an entry
    /// says so: nothing is followed in silence because a case was forgotten.
    fn more_there(&self, now: u64) -> Vec<Undue> {
        let (there, here) = (&self.there, &self.here);
        // What a role deleted here still gives there is told with that.
        let deleted = |id: &Id| *id <= self.after && !here.roles.contains_key(id);
        let mut all = Vec::new();
        for (who, member) in &there.members {
            let Some(mine) = here.key_here(who, there) else {
                all.push(Undue::Member(*who));
                all.extend(member.roles.iter().map(|id| Undue::Role(*who, *id)));
                continue;
            };
            all.extend([Undue::Keys(*who), Undue::Recovery(*who)]);
            let mine = &here.members[&mine];
            let more = member.roles.iter().copied();
            let more = more.filter(|id| !deleted(id) && !mine.roles.contains(&self.id(*id)));
            all.extend(more.map(|id| Undue::Role(*who, id)));
            all.push(Undue::Grants(*who));
        }
        for (id, role) in there.roles.iter().filter(|(id, _)| !deleted(id)) {
            let mine = here.roles.get(&self.id(*id));
            let more = role
                .permissions
                .minus(mine.map_or(Permissions::NONE, |r| r.permissions));
            if !more.is_empty() {
                all.push(match mine {
                    Some(_) => Undue::May(*id),
                    None => Undue::RoleMade(*id),
                });
            }
        }
        let channels = there.channels.iter().filter(|(id, channel)| {
            // Where it follows its category in both, that says it.
            let mine = here.channels.get(&self.id(**id));
            mine.is_none_or(|mine| {
                let same = channel.category.map(|id| self.id(id)) == mine.category;
                !(channel.synced && mine.synced && same)
            })
        });
        let places = { channels.map(|(id, _)| Place::Channel(*id)) }
            .chain(there.categories.keys().copied().map(Place::Category));
        for place in places {
            let mine = here.in_force_at(self.place(place));
            let (Some(theirs), Some(mine)) = (there.in_force_at(place), mine) else {
                // One made there: that is named itself.
                continue;
            };
            // Somebody a rule is about only here is looked up by their key
            // there.
            let back = |subject: &Subject| match subject {
                Subject::Role(id) => (*id <= self.after).then_some(Subject::Role(*id)),
                Subject::Member(who) => there.key_here(who, here).map(Subject::Member),
            };
            let subjects: BTreeSet<Subject> = { theirs.keys().copied() }
                .chain(mine.keys().filter_map(back))
                .collect();
            for subject in subjects {
                let more = self.overwrites_differ(place, &subject);
                if more.is_some_and(|(a, b)| !more_of(a, b).is_empty()) {
                    all.push(in_place(place, subject));
                }
            }
        }
        for (hash, invite) in &there.invites {
            if is_open(invite, now) && here.invite_ended(hash, there, &self.base, now) {
                all.push(Undue::Invite(*hash));
            }
        }
        all.extend(there.channels.keys().map(|id| Undue::ChannelMade(*id)));
        all.push(Undue::Owner);
        all.extend(there.offered_to.map(Undue::Offered));
        all.retain(|what| self.is_so(what, u64::MAX, now));
        all
    }

    /// The change that ends it there, next after `next`, the server's record
    /// as it will be. None where a person has to see to it.
    pub fn undo(&self, what: &Undue, next: &Community) -> Option<PbChange> {
        let there = &self.there;
        let here = &self.here;
        let set = |c| Some(PbChange::SetCommunity(c));
        Some(match what {
            Undue::Member(who) if there.is_bot(who) => {
                PbChange::RemoveBot(pb::RemoveBot { bot: who.to_vec() })
            }
            Undue::Member(who) | Undue::Keys(who) | Undue::Recovery(who) => {
                PbChange::Kick(pb::Kick {
                    member: who.to_vec(),
                    ..Default::default()
                })
            }
            Undue::Banned(who) => {
                let mut keys = here.keys_of(who, there).into_iter();
                let member = keys.find(|key| next.bans.contains_key(key))?;
                PbChange::Unban(pb::Unban {
                    member: member.to_vec(),
                })
            }
            Undue::TimedOut(who) => PbChange::Timeout(pb::Timeout {
                member: who.to_vec(),
                ..Default::default()
            }),
            Undue::Offered(_) => {
                return set(pb::SetCommunity {
                    offer_to: Some(Vec::new()),
                    ..Default::default()
                });
            }
            Undue::Role(who, id) => {
                let roles = &next.members.get(who)?.roles;
                PbChange::SetMemberRoles(pb::SetMemberRoles {
                    member: who.to_vec(),
                    roles: roles.iter().copied().filter(|r| r != id).collect(),
                })
            }
            Undue::May(id) => {
                let mine = here.roles.get(&self.id(*id));
                let mine = mine.map_or(Permissions::NONE, |role| role.permissions);
                let more = there.roles.get(id)?.permissions.minus(mine);
                if more.is_empty() {
                    return None;
                }
                PbChange::EditRole(pb::EditRole {
                    role: *id,
                    permissions: Some(next.roles.get(id)?.permissions.minus(more).0),
                    ..Default::default()
                })
            }
            Undue::RoleMade(id) => PbChange::DeleteRole(pb::DeleteRole { role: *id }),
            Undue::InChannel(id, subject) => self.narrows(Place::Channel(*id), subject, next)?,
            Undue::InCategory(id, subject) => self.narrows(Place::Category(*id), subject, next)?,
            Undue::Grants(bot) => {
                let more = self.grants_more(bot);
                let grants = next.bot(bot)?.grants.iter().map(|(id, may)| {
                    let less = more.get(id).copied().unwrap_or_default();
                    (*id, may.minus(less))
                });
                let grants = { grants }
                    .filter(|(_, may)| !may.is_empty())
                    .map(|(channel, may)| pb::ChannelGrant {
                        channel,
                        permissions: may.0,
                    });
                PbChange::EditBot(pb::EditBot {
                    bot: bot.to_vec(),
                    grants: grants.collect(),
                    card: None,
                })
            }
            Undue::Invite(hash) => PbChange::RevokeInvite(pb::RevokeInvite {
                code_hash: hash.to_vec(),
            }),
            Undue::Joining => {
                return set(pb::SetCommunity {
                    join_policy: Some(match here.join_policy {
                        JoinPolicy::InviteOnly => pb::JoinPolicy::InviteOnly,
                        JoinPolicy::Open => pb::JoinPolicy::Open,
                    } as i32),
                    ..Default::default()
                });
            }
            Undue::Verification => {
                return set(pb::SetCommunity {
                    verification_level: Some(level_there(here.verification)),
                    ..Default::default()
                });
            }
            Undue::Retention => {
                return set(pb::SetCommunity {
                    retention_days: Some(here.retention_days),
                    ..Default::default()
                });
            }
            Undue::Timer => {
                return set(pb::SetCommunity {
                    message_timer_seconds: Some(here.message_timer),
                    ..Default::default()
                });
            }
            // A person has to say what should be.
            Undue::Gone(_)
            | Undue::Unbanned(_)
            | Undue::Approved(_)
            | Undue::Owner
            | Undue::RoleTaken(..)
            | Undue::RoleDeleted(_)
            | Undue::RoleOrder
            | Undue::Placed(_)
            | Undue::ChannelMade(_)
            | Undue::ChannelDeleted(_)
            | Undue::CategoryDeleted(_)
            | Undue::Automod
            | Undue::Messages(_)
            | Undue::Else(_) => return None,
        })
    }

    /// Takes from what is set at `place` for `subject` what it gives there and
    /// not here.
    fn narrows(&self, place: Place, subject: &Subject, next: &Community) -> Option<PbChange> {
        use pb::set_overwrite::{Subject as Whose, Target};
        let (there, here) = self.overwrites_differ(place, subject)?;
        if more_of(there, here).is_empty() {
            return None;
        }
        let now = of(next.in_force_at(place), subject);
        let deny = now.deny.union(here.deny.minus(there.deny));
        let allow = now.allow.minus(there.allow.minus(here.allow)).minus(deny);
        Some(PbChange::SetOverwrite(pb::SetOverwrite {
            target: Some(match place {
                Place::Channel(id) => Target::Channel(id),
                Place::Category(id) => Target::Category(id),
            }),
            subject: Some(match subject {
                Subject::Role(id) => Whose::Role(*id),
                Subject::Member(who) => Whose::Member(who.to_vec()),
            }),
            allow: allow.0,
            deny: deny.0,
        }))
    }
}

/// What `a` lets somebody do and `b` doesn't.
fn more_of(a: Overwrite, b: Overwrite) -> Permissions {
    a.allow.minus(b.allow).union(b.deny.minus(a.deny))
}

fn in_place(place: Place, subject: Subject) -> Undue {
    match place {
        Place::Channel(id) => Undue::InChannel(id, subject),
        Place::Category(id) => Undue::InCategory(id, subject),
    }
}

fn level_there(level: Verification) -> i32 {
    match level {
        Verification::None => pb::VerificationLevel::None as i32,
        Verification::Wait => pb::VerificationLevel::Wait as i32,
        Verification::Approval => pb::VerificationLevel::Approval as i32,
    }
}

/// Whether one of `lacks` says the same.
fn named(what: &Undue, lacks: &[Lack]) -> bool {
    let of = |who: &PublicKey, is: fn(&Lacked) -> bool| {
        lacks.iter().any(|l| l.there == Some(*who) && is(&l.what))
    };
    let is = |what: &Lacked| lacks.iter().any(|lack| lack.what == *what);
    match what {
        Undue::Member(who) => of(who, |what| {
            matches!(
                what,
                Lacked::Banned(_) | Lacked::Removed(_) | Lacked::Left(_)
            )
        }),
        Undue::Keys(who) => of(who, |what| matches!(what, Lacked::Keys(..))),
        Undue::Recovery(who) => of(who, |what| {
            matches!(what, Lacked::Recovery(_) | Lacked::Keys(..))
        }),
        Undue::Offered(who) => of(who, |what| matches!(what, Lacked::Offer(_))),
        Undue::Joining => is(&Lacked::Joining),
        Undue::Verification => is(&Lacked::Verification),
        Undue::Automod => is(&Lacked::Automod),
        Undue::Retention => is(&Lacked::Retention),
        Undue::Timer => is(&Lacked::Timer),
        _ => false,
    }
}

/// Whether one of `lacks` says that it was taken away here, so that somebody
/// has it there without having been given it.
fn taken(what: &Undue, lacks: &[Lack], there: &Community) -> bool {
    let of = |who: &PublicKey, is: fn(&Lacked) -> bool| {
        lacks.iter().any(|l| l.there == Some(*who) && is(&l.what))
    };
    let is = |what: Lacked| lacks.iter().any(|lack| lack.what == what);
    let any = |is: &dyn Fn(&Lacked) -> bool| lacks.iter().any(|lack| is(&lack.what));
    match what {
        Undue::Owner => is(Lacked::Owner),
        Undue::Role(who, id) => {
            let out = |what: &Lacked| {
                matches!(
                    what,
                    Lacked::Banned(_) | Lacked::Removed(_) | Lacked::Left(_) | Lacked::Roles(_)
                )
            };
            of(who, out) || is(Lacked::RoleDeleted(*id))
        }
        Undue::May(id) => is(Lacked::Role(*id)),
        Undue::RoleMade(id) => is(Lacked::RoleDeleted(*id)),
        Undue::Grants(who) => of(who, |what| matches!(what, Lacked::Grants(_))),
        Undue::InChannel(id, _) => any(&|what| match what {
            Lacked::InChannel(at, _) => at == id,
            // It has them from there.
            Lacked::InCategory(at, _) => there
                .channels
                .get(id)
                .is_some_and(|c| c.category == Some(*at)),
            _ => false,
        }),
        Undue::InCategory(id, _) => {
            any(&|what| matches!(what, Lacked::InCategory(at, _) if at == id))
        }
        Undue::Invite(hash) => is(Lacked::Invite(*hash)),
        Undue::ChannelMade(id) => is(Lacked::Channel(*id)),
        _ => false,
    }
}
