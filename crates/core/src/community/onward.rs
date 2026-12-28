//! What a server that was put back to an older state took since, judged by
//! what this record holds.
//!
//! Its entries from where the two part on are replayed on this record as it
//! stands, in their order, each by the rules for an entry that comes in now
//! ([`Onward::take`]). One that counts here changes this record as it changed
//! that one. One that doesn't, as its author is out here or lacks the right,
//! or it rests on an offer, an invite or a recovery key that counts no more,
//! changes nothing here, and neither does what others built on it. What such
//! entries did and is still so there at the end is what the person has to
//! know of ([`Onward::stands`]): it is nobody's by right.
//!
//! Entries are compared by what each changed there, not by what it says in
//! full: whoever sets somebody's roles anew says nothing of a role that was
//! taken here and that they were still shown.
//!
//! Roles, channels, categories and webhooks are named by the number of the
//! entry that made them, and both records gave out the same numbers since:
//! those of the server's are moved on past this record's.
//!
//! Whatever anybody has there and not here, though no entry was refused, is
//! named as well, but for what this record took away itself: nothing is
//! followed in silence because a case was forgotten.

use super::carried::Place;
use super::parted::{Lack, Lacked};
use super::*;

/// Something that is so in the server's record and that nobody entitled to it,
/// by this one, made so. By the server's keys and numbers.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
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
    Webhook(Id),
    WebhookAddress(Id),
    WebhookDeleted(Id),
    Joining,
    Verification,
    Automod,
    Retention,
    Timer,
    Copy(Host),
    CopyEnded(Host),
    CopiesOnHomes,
    Hub,
    /// Messages that this member deleted.
    Messages(PublicKey),
    /// Whatever else this member did that doesn't count here.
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stands {
    pub what: Undue,
    pub by: Option<By>,
}

/// The server's record from where it parts from this one on, and this one with
/// what counts of it.
#[derive(Clone, Debug)]
pub struct Onward {
    /// The last entry both hold.
    after: u64,
    /// By how much the numbers given out there since are moved on here.
    shift: u64,
    there: Community,
    here: Community,
    /// The offers of the community that this record held since the two part,
    /// each by its signature: one that is made again there is no new one.
    orders: BTreeSet<Vec<u8>>,
    undue: BTreeMap<Undue, By>,
}

/// What an entry there tries here.
enum Tries {
    /// Nothing: it is so here, or of no weight.
    Nothing,
    /// What it is about isn't here.
    Refused,
    Change(Box<PbChange>),
}

struct Step {
    tries: Tries,
    /// What it does there, with the permissions it changes. Where it is
    /// refused here and this names nothing, it is told of all the same.
    does: Vec<(Undue, u64)>,
    /// What of that isn't here to be done, whatever becomes of the rest.
    lost: Vec<(Undue, u64)>,
}

impl Step {
    fn nothing() -> Self {
        Self::of(Tries::Nothing, [])
    }

    fn of(tries: Tries, does: impl IntoIterator<Item = Undue>) -> Self {
        Self {
            tries,
            does: does.into_iter().map(|what| (what, u64::MAX)).collect(),
            lost: Vec::new(),
        }
    }

    fn change(change: PbChange, does: impl IntoIterator<Item = Undue>) -> Self {
        Self::of(Tries::Change(Box::new(change)), does)
    }
}

/// `now` with what a step from `was` to `is` gave and took.
fn stepped(now: Permissions, was: Permissions, is: Permissions) -> Permissions {
    now.union(is.minus(was)).minus(was.minus(is))
}

fn of(all: Option<&BTreeMap<Subject, Overwrite>>, subject: &Subject) -> Overwrite {
    all.and_then(|all| all.get(subject))
        .copied()
        .unwrap_or_default()
}

fn is_open(invite: &Invite, now: u64) -> bool {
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
            there: base,
            here: ours,
            undue: BTreeMap::new(),
        }
    }

    /// The server's record.
    pub fn there(&self) -> &Community {
        &self.there
    }

    /// This record with what counts of the server's.
    pub fn here(&self) -> &Community {
        &self.here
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

    fn whose(&self, bytes: &[u8]) -> Option<(PublicKey, Vec<u8>)> {
        let there = key(bytes).ok()?;
        Some((there, self.key(&there).to_vec()))
    }

    fn subject(&self, subject: &Subject) -> Subject {
        match subject {
            Subject::Role(id) => Subject::Role(self.id(*id)),
            Subject::Member(who) => Subject::Member(self.key(who)),
        }
    }

    /// The server's next entry. Err where it doesn't follow there.
    pub fn take(&mut self, signed: &Signed) -> Result<(), EntryError> {
        let (entry, author) = open_entry(signed)?;
        let change = entry.change.ok_or(EntryError::Malformed)?;
        let order = match &change {
            PbChange::SetCommunity(c) => c.offer_to.clone().map(|to| (to, c.offer_order.clone())),
            _ => None,
        };
        let step = self.step(&author, entry.sequence, change);
        // Whether they may all here that they may there: what they gave then
        // counts for nothing only as what it is for isn't here.
        let entitled = self.is_as_there(&author, entry.created_at);
        let previous = self.there.head_hash;
        let applied = self.there.apply(signed)?;
        // A time-out here isn't got round by an entry dated before it.
        let cx = Context {
            author,
            sequence: self.id(entry.sequence),
            time: entry.created_at.max(self.here.head_time),
        };
        let disputes = matches!(applied.effect, Effect::IdentityDisputed(_));
        let counts = match step.tries {
            Tries::Nothing => true,
            Tries::Refused => entitled,
            Tries::Change(change) => self.counts(&cx, *change, previous, disputes),
        };
        let mut undue = match entitled {
            true => Vec::new(),
            false => step.lost,
        };
        if !counts && step.does.is_empty() {
            undue.push((Undue::Else(author), u64::MAX));
        } else if !counts {
            undue.extend(step.does);
        }
        if let Some((to, order)) = order
            && self.there.offer_changed == entry.sequence
            && let Some(to) = self.offered(&cx, &to, order)
        {
            undue.push((Undue::Offered(to), u64::MAX));
        }
        for (what, bits) in undue {
            let before = self.undue.get(&what).map_or(0, |by| by.bits);
            let by = By {
                author,
                at: entry.created_at,
                bits: match what {
                    Undue::Messages(_) | Undue::Else(_) => before + 1,
                    _ => before | bits,
                },
            };
            self.undue.insert(what, by);
        }
        Ok(())
    }

    /// Whether `author` is in here by the same key and may all that they may
    /// there, at `at`.
    pub fn is_as_there(&self, author: &PublicKey, at: u64) -> bool {
        let may = |c: &Community| c.base_permissions(author);
        self.here.is_member(author)
            && self.here.members[author].timeout_until <= at
            && may(&self.there).minus(may(&self.here)).is_empty()
            && (self.here.acts_as_owner(author) || !self.there.acts_as_owner(author))
    }

    /// An offer that stands there, or one taken back. To whom, where it
    /// doesn't count here. The order names the owner and the offer before it
    /// as they are there, which this record may have moved on from.
    fn offered(&mut self, cx: &Context, to: &[u8], order: Option<Signed>) -> Option<PublicKey> {
        let (here, there) = (&self.here, &self.there);
        let owner = here.acts_as_owner(&cx.author);
        let Ok(to) = key(to) else {
            if owner {
                (self.here.offered_to, self.here.offer_changed) = (None, cx.sequence);
            }
            return None;
        };
        let recovery = |c: &Community| {
            let owner = c.members.get(&c.owner);
            owner.map(|owner| owner.identity.recovery())
        };
        let mine = self.key(&to);
        let counts = owner
            && here.may_own(&mine, cx.time)
            && recovery(here) == recovery(there)
            && order.is_some_and(|order| !self.orders.contains(&order.signature));
        if !counts {
            return Some(to);
        }
        (self.here.offered_to, self.here.offer_changed) = (Some(mine), cx.sequence);
        None
    }

    /// Whether `change` counts here, and if so makes it.
    fn counts(&mut self, cx: &Context, change: PbChange, previous: Hash, disputed: bool) -> bool {
        // What an invite's proof is made for.
        self.here.head_hash = previous;
        self.here.head_sequence = cx.sequence - 1;
        self.here.head_time = cx.time;
        let here = &self.here;
        // What a replay passes over without a word.
        let skipped = match &change {
            PbChange::SetCommunity(c) => {
                let community = c.join_policy.is_some()
                    || c.retention_days.is_some()
                    || c.verification_level.is_some()
                    || c.automod.is_some();
                here.is_conversation() && community
                    || (c.message_timer_seconds).is_some_and(|s| !here.sets_timer(&cx.author, s))
                    || (c.automod.as_ref()).is_some_and(|rules| here.check_automod(rules).is_err())
            }
            PbChange::Timeout(c) if c.approve => {
                let member = key(&c.member).ok();
                !member.is_some_and(|m| here.approval_holds(&m, c.until, cx.time))
            }
            _ => false,
        };
        if skipped
            || !disputed && here.would_dispute(&change)
            || here
                .check_timeout(&cx.author, cx.time, Some(&change))
                .is_err()
            || here
                .check_standing(&cx.author, &cx.author, Some(&change))
                .is_err()
        {
            return false;
        }
        self.here.change(cx, change).is_ok()
    }

    /// What `change` does there, next after how things stand there now, and
    /// what of that is to be done here.
    fn step(&self, author: &PublicKey, sequence: Id, change: PbChange) -> Step {
        let (there, here) = (&self.there, &self.here);
        match change {
            // Of no weight: names, and what a key is bound to. What a side
            // lost to a failover had taken away gives nobody anything.
            PbChange::Found(_)
            | PbChange::BindIdentity(_)
            | PbChange::SetNickname(_)
            | PbChange::EditCategory(_)
            | PbChange::LostBranch(_) => Step::nothing(),
            PbChange::Join(c) if here.members.contains_key(author) => {
                // They are in here already.
                let document = c.identity_document;
                Step::change(
                    PbChange::UpdateIdentity(pb::UpdateIdentity { document }),
                    [Undue::Recovery(*author)],
                )
            }
            change @ PbChange::Join(_) => {
                Step::change(change, [Undue::Member(*author), Undue::Keys(*author)])
            }
            PbChange::UpdateIdentity(c) => {
                let document = c.document.as_ref().map(identity::verify_document);
                let Some(Ok(document)) = document else {
                    return Step::nothing();
                };
                let who = document.identity_key;
                Step::change(PbChange::UpdateIdentity(c), [Undue::Recovery(who)])
            }
            PbChange::ChangeRecovery(c) => {
                let named = c.statement.as_ref();
                let named = named.and_then(|s| pb::RecoveryChange::decode(s.body.as_slice()).ok());
                let who =
                    named.and_then(|n| there.member_with_key(&key(&n.identity_key).ok()?).ok());
                Step::change(
                    PbChange::ChangeRecovery(c),
                    who.into_iter().map(Undue::Recovery),
                )
            }
            PbChange::RotateIdentity(c) => {
                let named = c.statement.as_ref();
                let named =
                    named.and_then(|s| pb::RotationStatement::decode(s.body.as_slice()).ok());
                let keys = named.and_then(|n| {
                    Some((
                        there
                            .member_with_key(&key(&n.old_identity_key).ok()?)
                            .ok()?,
                        key(&n.new_identity_key).ok()?,
                    ))
                });
                let does = keys
                    .map(|(old, new)| [Undue::Keys(new), Undue::Recovery(new), Undue::Gone(old)]);
                Step::change(PbChange::RotateIdentity(c), does.into_iter().flatten())
            }
            // By a key they replaced here, it is somebody else who leaves.
            PbChange::Leave(c) => Step::change(PbChange::Leave(c), [Undue::Gone(*author)]),
            PbChange::Kick(mut c) => {
                let Some((who, mine)) = self.whose(&c.member) else {
                    return Step::nothing();
                };
                c.member = mine;
                Step::change(PbChange::Kick(c), [Undue::Gone(who)])
            }
            PbChange::RemoveBot(c) => {
                let Some((who, bot)) = self.whose(&c.bot) else {
                    return Step::nothing();
                };
                Step::change(
                    PbChange::RemoveBot(pb::RemoveBot { bot }),
                    [Undue::Gone(who)],
                )
            }
            PbChange::Ban(mut c) => {
                let Some((who, mine)) = self.whose(&c.member) else {
                    return Step::nothing();
                };
                c.member = mine;
                Step::change(PbChange::Ban(c), [Undue::Gone(who), Undue::Banned(who)])
            }
            PbChange::Unban(mut c) => {
                let Ok(who) = key(&c.member) else {
                    return Step::nothing();
                };
                let keys = here.keys_of(&who, there);
                let banned = keys.into_iter().find(|key| here.bans.contains_key(key));
                let Some(banned) = banned else {
                    return Step::nothing();
                };
                c.member = banned.to_vec();
                Step::change(PbChange::Unban(c), [Undue::Unbanned(who)])
            }
            PbChange::Timeout(mut c) => {
                let Some((who, mine)) = self.whose(&c.member) else {
                    return Step::nothing();
                };
                c.member = mine;
                let approves = c.approve.then_some(Undue::Approved(who));
                Step::change(
                    PbChange::Timeout(c),
                    [Undue::TimedOut(who)].into_iter().chain(approves),
                )
            }
            PbChange::TakeOver(c) => {
                let from = self.whose(&c.from).map_or(c.from, |(_, mine)| mine);
                Step::change(PbChange::TakeOver(pb::TakeOver { from }), [Undue::Owner])
            }
            PbChange::SetCommunity(c) => self.sets(c),
            PbChange::AddBot(_) | PbChange::EditBot(_) => self.grants(change),
            PbChange::CreateWebhook(mut c) => {
                c.channel = self.id(c.channel);
                Step::change(PbChange::CreateWebhook(c), [Undue::Webhook(sequence)])
            }
            PbChange::RotateWebhook(mut c) => {
                let id = c.webhook;
                c.webhook = self.id(id);
                Step::change(PbChange::RotateWebhook(c), [Undue::WebhookAddress(id)])
            }
            PbChange::DeleteWebhook(c) => {
                let webhook = self.id(c.webhook);
                Step::change(
                    PbChange::DeleteWebhook(pb::DeleteWebhook { webhook }),
                    [Undue::WebhookDeleted(c.webhook)],
                )
            }
            change @ PbChange::CreateCategory(_) => Step::change(change, []),
            PbChange::DeleteCategory(c) => {
                let category = self.id(c.category);
                Step::change(
                    PbChange::DeleteCategory(pb::DeleteCategory { category }),
                    [Undue::CategoryDeleted(c.category)],
                )
            }
            PbChange::CreateChannel(mut c) => {
                c.category = self.id(c.category);
                Step::change(PbChange::CreateChannel(c), [Undue::ChannelMade(sequence)])
            }
            PbChange::EditChannel(c) => self.places(&c),
            PbChange::DeleteChannel(c) => {
                let channel = self.id(c.channel);
                Step::change(
                    PbChange::DeleteChannel(pb::DeleteChannel { channel }),
                    [Undue::ChannelDeleted(c.channel)],
                )
            }
            change @ PbChange::CreateRole(_) => Step::change(change, [Undue::RoleMade(sequence)]),
            PbChange::EditRole(c) => {
                let (Some(to), Some(was)) = (c.permissions, there.roles.get(&c.role)) else {
                    return Step::nothing();
                };
                let (was, to) = (was.permissions, Permissions::from_bits(to));
                let role = self.id(c.role);
                let does = vec![(Undue::May(c.role), was.0 ^ to.0)];
                let tries = match here.roles.get(&role).map(|role| role.permissions) {
                    None => Tries::Refused,
                    Some(now) if stepped(now, was, to) == now => Tries::Nothing,
                    Some(now) => Tries::Change(Box::new(PbChange::EditRole(pb::EditRole {
                        role,
                        permissions: Some(stepped(now, was, to).0),
                        ..Default::default()
                    }))),
                };
                Step {
                    tries,
                    does,
                    lost: Vec::new(),
                }
            }
            PbChange::DeleteRole(c) => {
                let role = self.id(c.role);
                match here.roles.contains_key(&role) {
                    true => Step::change(
                        PbChange::DeleteRole(pb::DeleteRole { role }),
                        [Undue::RoleDeleted(c.role)],
                    ),
                    false => Step::nothing(),
                }
            }
            PbChange::MoveRole(c) => self.moves_role(&c),
            PbChange::SetMemberRoles(c) => self.sets_roles(&c),
            PbChange::SetOverwrite(c) => self.overwrites(&c),
            PbChange::CreateInvite(c) => {
                let hash = Hash::try_from(c.code_hash.as_slice()).ok();
                Step::change(
                    PbChange::CreateInvite(c),
                    hash.into_iter().map(Undue::Invite),
                )
            }
            // One that doesn't work here is as good as ended.
            PbChange::RevokeInvite(c) => {
                let hash = Hash::try_from(c.code_hash.as_slice()).ok();
                let invite = hash.and_then(|hash| here.invites.get(&hash));
                match invite.is_some_and(|invite| !invite.revoked) {
                    true => Step::change(PbChange::RevokeInvite(c), []),
                    false => Step::nothing(),
                }
            }
            PbChange::DeleteMessage(mut c) => {
                c.channel = self.id(c.channel);
                match here.channels.contains_key(&c.channel) {
                    true => Step::change(PbChange::DeleteMessage(c), [Undue::Messages(*author)]),
                    false => Step::nothing(),
                }
            }
            PbChange::HubMove(mut c) => {
                c.base_sequence = self.id(c.base_sequence + 1).saturating_sub(1);
                Step::change(PbChange::HubMove(c), [Undue::Hub])
            }
            PbChange::ReplicaSet(c) => self.copies(c),
        }
    }

    fn sets(&self, c: pb::SetCommunity) -> Step {
        let there = &self.there;
        let policy = match there.join_policy {
            JoinPolicy::InviteOnly => pb::JoinPolicy::InviteOnly,
            JoinPolicy::Open => pb::JoinPolicy::Open,
        } as i32;
        let level = level_there(there.verification);
        let set = pb::SetCommunity {
            join_policy: c.join_policy.filter(|to| *to != policy),
            verification_level: c.verification_level.filter(|to| *to != level),
            retention_days: c.retention_days.filter(|to| *to != there.retention_days),
            message_timer_seconds: { c.message_timer_seconds }
                .filter(|to| *to != there.message_timer),
            automod: { c.automod }
                .filter(|to| to.rules != there.automod)
                .map(|to| pb::AutomodRules {
                    rules: self.rules(&to.rules),
                }),
            ..Default::default()
        };
        let does = [
            (set.join_policy.is_some(), Undue::Joining),
            (set.verification_level.is_some(), Undue::Verification),
            (set.retention_days.is_some(), Undue::Retention),
            (set.message_timer_seconds.is_some(), Undue::Timer),
            (set.automod.is_some(), Undue::Automod),
        ];
        let does = does.into_iter().filter_map(|(is, what)| is.then_some(what));
        match set == pb::SetCommunity::default() {
            true => Step::nothing(),
            false => Step::change(PbChange::SetCommunity(set), does),
        }
    }

    fn rules(&self, rules: &[pb::AutomodRule]) -> Vec<pb::AutomodRule> {
        let mut rules = rules.to_vec();
        for rule in &mut rules {
            let ids = { rule.exempt_roles.iter_mut() }.chain(&mut rule.exempt_channels);
            ids.for_each(|id| *id = self.id(*id));
        }
        rules
    }

    fn grants(&self, change: PbChange) -> Step {
        let (bot, to, card, adds) = match change {
            PbChange::AddBot(c) => {
                let bot = c.card.as_ref().and_then(|card| open_card(card).ok());
                let Some(bot) = bot.map(|card| card.identity.current_key()) else {
                    return Step::nothing();
                };
                (bot, c.grants, c.card, true)
            }
            PbChange::EditBot(c) => {
                let Ok(bot) = key(&c.bot) else {
                    return Step::nothing();
                };
                (bot, c.grants, c.card, false)
            }
            _ => return Step::nothing(),
        };
        let Some(now) = self.here.bot(&bot) else {
            // Whoever has one that is out here has it named by that.
            let grants = to.into_iter().map(|g| pb::ChannelGrant {
                channel: self.id(g.channel),
                ..g
            });
            return match adds {
                true => Step::change(
                    PbChange::AddBot(pb::AddBot {
                        card,
                        grants: grants.collect(),
                    }),
                    [Undue::Member(bot)],
                ),
                false => Step::nothing(),
            };
        };
        let was = self.there.bot(&bot).map(|bot| bot.grants.clone());
        let was = was.unwrap_or_default();
        let to: BTreeMap<Id, Permissions> = { to.iter() }
            .map(|g| (g.channel, Permissions::from_bits(g.permissions)))
            .collect();
        let mut grants = now.grants.clone();
        for id in was.keys().chain(to.keys()) {
            let one = |all: &BTreeMap<Id, Permissions>| all.get(id).copied().unwrap_or_default();
            let mine = grants.entry(self.id(*id)).or_default();
            *mine = stepped(*mine, one(&was), one(&to));
        }
        grants.retain(|_, may| !may.is_empty());
        if grants == now.grants {
            return Step::nothing();
        }
        let grants = grants.into_iter().map(|(channel, may)| pb::ChannelGrant {
            channel,
            permissions: may.0,
        });
        Step::change(
            PbChange::EditBot(pb::EditBot {
                bot: bot.to_vec(),
                grants: grants.collect(),
                card: None,
            }),
            [Undue::Grants(bot)],
        )
    }

    fn places(&self, c: &pb::EditChannel) -> Step {
        let Some(was) = self.there.channels.get(&c.channel) else {
            return Step::nothing();
        };
        let edit = pb::EditChannel {
            channel: self.id(c.channel),
            category: { c.category }
                .filter(|to| *to != was.category.unwrap_or(0))
                .map(|to| self.id(to)),
            synced_with_category: c.synced_with_category.filter(|to| *to != was.synced),
            slowmode_seconds: { c.slowmode_seconds }.filter(|to| *to != was.slowmode_seconds),
            ..Default::default()
        };
        let looks = edit.category.is_none()
            && edit.synced_with_category.is_none()
            && edit.slowmode_seconds.is_none();
        match looks {
            true => Step::nothing(),
            false => Step::change(PbChange::EditChannel(edit), [Undue::Placed(c.channel)]),
        }
    }

    /// A role goes above the one it is above there, or the next below that
    /// one which is here.
    fn moves_role(&self, c: &pb::MoveRole) -> Step {
        let (role, does) = (self.id(c.role), [Undue::RoleOrder]);
        if !self.here.roles.contains_key(&role) {
            return Step::nothing();
        }
        let others = |c: &Community, id: Id| -> Vec<Id> {
            c.role_order.iter().copied().filter(|r| *r != id).collect()
        };
        let there = others(&self.there, c.role);
        let mine = others(&self.here, role);
        let to = usize::try_from(c.position).unwrap_or(usize::MAX);
        let below = there.iter().take(to).rev().map(|id| self.id(*id));
        let below = { below }.find_map(|id| mine.iter().position(|r| *r == id));
        let to = below.map_or(1, |at| at + 1);
        if self.here.role_order.get(to) == Some(&role) {
            return Step::nothing();
        }
        let position = u32::try_from(to).unwrap_or(u32::MAX);
        Step::change(PbChange::MoveRole(pb::MoveRole { role, position }), does)
    }

    fn sets_roles(&self, c: &pb::SetMemberRoles) -> Step {
        let Some((who, mine)) = self.whose(&c.member) else {
            return Step::nothing();
        };
        let was = self.there.members.get(&who).map(|m| &m.roles);
        let now = self.here.members.get(&self.key(&who)).map(|m| &m.roles);
        let (Some(was), Some(now)) = (was, now) else {
            // Whoever isn't in here is named by that.
            return Step::nothing();
        };
        let to: BTreeSet<Id> = c.roles.iter().copied().collect();
        let is_here = |id: &Id| self.here.roles.contains_key(&self.id(*id));
        let (given, lost): (Vec<Id>, Vec<Id>) = to.difference(was).partition(|id| is_here(id));
        let taken: BTreeSet<Id> = was.difference(&to).map(|id| self.id(*id)).collect();
        let mut roles = now.clone();
        roles.retain(|id| !taken.contains(id));
        roles.extend(given.iter().map(|id| self.id(*id)));
        let does = { given.iter().map(|id| Undue::Role(who, *id)) }
            .chain(was.difference(&to).map(|id| Undue::RoleTaken(who, *id)));
        let mut step = match roles == *now {
            true => Step::nothing(),
            false => Step::change(
                PbChange::SetMemberRoles(pb::SetMemberRoles {
                    member: mine,
                    roles: roles.into_iter().collect(),
                }),
                does,
            ),
        };
        let lost = lost.into_iter().map(|id| (Undue::Role(who, id), u64::MAX));
        step.lost.extend(lost);
        step
    }

    fn overwrites(&self, c: &pb::SetOverwrite) -> Step {
        use pb::set_overwrite::{Subject as Whose, Target};
        let place = match c.target {
            Some(Target::Channel(id)) => Place::Channel(id),
            Some(Target::Category(id)) => Place::Category(id),
            None => return Step::nothing(),
        };
        let subject = match &c.subject {
            Some(Whose::Role(id)) => Subject::Role(*id),
            Some(Whose::Member(who)) => match key(who) {
                Ok(who) => Subject::Member(who),
                Err(_) => return Step::nothing(),
            },
            None => return Step::nothing(),
        };
        let (mine, at) = (self.subject(&subject), self.place(place));
        let was = of(self.there.in_force_at(place), &subject);
        let to = Overwrite {
            allow: Permissions::from_bits(c.allow),
            deny: Permissions::from_bits(c.deny),
        };
        let does = vec![(
            in_place(place, subject),
            (was.allow.0 ^ to.allow.0) | (was.deny.0 ^ to.deny.0),
        )];
        let lost = Vec::new();
        let is_here = self.here.in_force_at(at).is_some()
            && match &mine {
                Subject::Role(id) => self.here.roles.contains_key(id),
                Subject::Member(who) => self.here.is_member(who),
            };
        if !is_here {
            let tries = Tries::Refused;
            return Step { tries, does, lost };
        }
        let now = of(self.here.in_force_at(at), &mine);
        // What it sets anew decides where the two contradict each other.
        let (allowed, denied) = (to.allow.minus(was.allow), to.deny.minus(was.deny));
        let is = Overwrite {
            allow: stepped(now.allow, was.allow, to.allow).minus(denied),
            deny: stepped(now.deny, was.deny, to.deny).minus(allowed),
        };
        let tries = match is == now {
            true => Tries::Nothing,
            false => Tries::Change(Box::new(PbChange::SetOverwrite(pb::SetOverwrite {
                target: Some(match at {
                    Place::Channel(id) => Target::Channel(id),
                    Place::Category(id) => Target::Category(id),
                }),
                subject: Some(match mine {
                    Subject::Role(id) => Whose::Role(id),
                    Subject::Member(who) => Whose::Member(who.to_vec()),
                }),
                allow: is.allow.0,
                deny: is.deny.0,
            }))),
        };
        Step { tries, does, lost }
    }

    fn place(&self, place: Place) -> Place {
        match place {
            Place::Channel(id) => Place::Channel(self.id(id)),
            Place::Category(id) => Place::Category(self.id(id)),
        }
    }

    fn copies(&self, c: pb::ReplicaSet) -> Step {
        let on = c.homes == pb::ReplicaHomes::On as i32;
        let homes = match on == self.there.replicas_on_homes {
            true => self.here.replicas_on_homes,
            false => on,
        };
        let has = |host: &Host| self.here.replica_servers.contains(host);
        let named = |all: &[String], is: bool| -> Vec<Host> {
            let all = all.iter().filter_map(|host| Host::parse(host).ok());
            all.filter(|host| has(host) == is).collect()
        };
        let (add, remove) = (named(&c.add, false), named(&c.remove, true));
        if add.is_empty() && remove.is_empty() && homes == self.here.replicas_on_homes {
            return Step::nothing();
        }
        let does = { add.iter().cloned().map(Undue::Copy) }
            .chain(remove.iter().cloned().map(Undue::CopyEnded))
            .chain([Undue::CopiesOnHomes]);
        let does: Vec<Undue> = does.collect();
        let said = |all: Vec<Host>| all.iter().map(ToString::to_string).collect();
        let homes = match homes {
            true => pb::ReplicaHomes::On,
            false => pb::ReplicaHomes::Off,
        } as i32;
        let change = pb::ReplicaSet {
            add: said(add),
            remove: said(remove),
            homes,
        };
        Step::change(PbChange::ReplicaSet(change), does)
    }

    /// What is so there at `now` and doesn't count here, but for what `lacks`
    /// names.
    pub fn stands(&self, lacks: &[Lack], now: u64) -> Vec<Stands> {
        let mut all = Vec::new();
        for (what, by) in &self.undue {
            // A ban says it.
            let said = matches!(what, Undue::Gone(who) if {
                let ban = Undue::Banned(*who);
                self.undue.contains_key(&ban) && self.is_so(&ban, u64::MAX, now)
            });
            if !said && self.is_so(what, by.bits, now) && !named(what, lacks) {
                all.push(Stands {
                    what: what.clone(),
                    by: Some(*by),
                });
            }
        }
        let known: BTreeSet<Undue> = all.iter().map(|s: &Stands| s.what.clone()).collect();
        for what in self.more_there(now) {
            if !known.contains(&what) && !named(&what, lacks) && !taken(&what, lacks, &self.there) {
                all.push(Stands { what, by: None });
            }
        }
        all
    }

    fn overwrites_differ(&self, place: Place, subject: &Subject) -> Option<(Overwrite, Overwrite)> {
        let mine = self.subject(subject);
        let known = match (subject, &mine) {
            (Subject::Role(id), Subject::Role(at)) => {
                self.there.roles.contains_key(id) && self.here.roles.contains_key(at)
            }
            (Subject::Member(who), Subject::Member(at)) => {
                self.there.is_member(who) && self.here.is_member(at)
            }
            _ => false,
        };
        let (there, here) = (
            self.there.in_force_at(place)?,
            self.here.in_force_at(self.place(place))?,
        );
        known.then(|| (of(Some(there), subject), of(Some(here), &mine)))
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
            Undue::Role(who, id) => both(who)
                .is_some_and(|(a, b)| a.roles.contains(id) && !b.roles.contains(&self.id(*id))),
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
            Undue::Webhook(id) => {
                there.webhooks.contains_key(id) && !here.webhooks.contains_key(&self.id(*id))
            }
            Undue::WebhookAddress(id) => {
                let (a, b) = (there.webhooks.get(id), here.webhooks.get(&self.id(*id)));
                a.zip(b).is_some_and(|(a, b)| a.token_hash != b.token_hash)
            }
            Undue::WebhookDeleted(id) => {
                !there.webhooks.contains_key(id) && here.webhooks.contains_key(&self.id(*id))
            }
            Undue::Joining => there.join_policy != here.join_policy,
            Undue::Verification => there.verification != here.verification,
            Undue::Automod => self.rules(&there.automod) != here.automod,
            Undue::Retention => there.retention_days != here.retention_days,
            Undue::Timer => there.message_timer != here.message_timer,
            Undue::Copy(host) => {
                there.replica_servers.contains(host) && !here.replica_servers.contains(host)
            }
            Undue::CopyEnded(host) => {
                !there.replica_servers.contains(host) && here.replica_servers.contains(host)
            }
            Undue::CopiesOnHomes => there.replicas_on_homes != here.replicas_on_homes,
            Undue::Hub => there.hub != here.hub,
            // Those that aren't here any more either don't matter.
            Undue::Messages(_) | Undue::Else(_) => true,
        }
    }

    /// What a bot may do there and not here.
    fn grants_more(&self, bot: &PublicKey) -> BTreeMap<Id, Permissions> {
        let (Some(there), Some(here)) = (self.there.bot(bot), self.here.bot(bot)) else {
            return BTreeMap::new();
        };
        let more = there.grants.iter().map(|(id, may)| {
            let mine = here.grants.get(&self.id(*id)).copied();
            (*id, may.minus(mine.unwrap_or_default()))
        });
        more.filter(|(_, may)| !may.is_empty()).collect()
    }

    /// Whoever and whatever has more there than here, whether or not an entry
    /// was refused.
    fn more_there(&self, now: u64) -> Vec<Undue> {
        let (there, here) = (&self.there, &self.here);
        let mut all = Vec::new();
        for (who, member) in &there.members {
            let Some(mine) = here.key_here(who, there) else {
                all.push(Undue::Member(*who));
                continue;
            };
            all.extend([Undue::Keys(*who), Undue::Recovery(*who)]);
            let mine = &here.members[&mine];
            let more = member.roles.iter().copied();
            let more = more.filter(|id| !mine.roles.contains(&self.id(*id)));
            all.extend(more.map(|id| Undue::Role(*who, id)));
            all.push(Undue::Grants(*who));
        }
        for (id, role) in &there.roles {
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
                continue;
            };
            // Somebody a rule is about only here is looked up by their key
            // there.
            let back = |subject: &Subject| match subject {
                Subject::Role(id) if *id > self.after => {
                    let from = self.after + self.shift;
                    (*id > from).then(|| Subject::Role(id - self.shift))
                }
                Subject::Role(id) => Some(Subject::Role(*id)),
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
            // One that was used up here is no way in that somebody closed.
            let ended = here.invites.get(hash).is_none_or(|mine| mine.revoked);
            if is_open(invite, now) && ended {
                all.push(Undue::Invite(*hash));
            }
        }
        for id in there.webhooks.keys() {
            all.extend([Undue::Webhook(*id), Undue::WebhookAddress(*id)]);
        }
        all.extend(there.channels.keys().map(|id| Undue::ChannelMade(*id)));
        all.push(Undue::Owner);
        all.extend(there.offered_to.map(Undue::Offered));
        all.extend(there.replica_servers.iter().cloned().map(Undue::Copy));
        if there.replicas_on_homes {
            all.push(Undue::CopiesOnHomes);
        }
        all.retain(|what| self.is_so(what, u64::MAX, now));
        all
    }

    /// The change that ends it there, next after `next`, the server's record
    /// as it will be. None where a person has to see to it.
    pub fn undo(&self, what: &Undue, next: &Community) -> Option<PbChange> {
        let there = &self.there;
        let here = &self.here;
        let set = |c| Some(PbChange::SetCommunity(c));
        let copies = |remove: Option<&Host>, homes: bool| {
            PbChange::ReplicaSet(pb::ReplicaSet {
                remove: remove.into_iter().map(ToString::to_string).collect(),
                homes: match homes {
                    true => pb::ReplicaHomes::On,
                    false => pb::ReplicaHomes::Off,
                } as i32,
                ..Default::default()
            })
        };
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
            Undue::Webhook(id) | Undue::WebhookAddress(id) => {
                PbChange::DeleteWebhook(pb::DeleteWebhook { webhook: *id })
            }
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
            Undue::Copy(host) => copies(Some(host), next.replicas_on_homes),
            Undue::CopiesOnHomes => copies(None, here.replicas_on_homes),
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
            | Undue::WebhookDeleted(_)
            | Undue::Automod
            | Undue::CopyEnded(_)
            | Undue::Hub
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
            of(who, |what| matches!(what, Lacked::Roles(_))) || is(Lacked::RoleDeleted(*id))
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
        Undue::Webhook(id) => {
            let channel = there.webhooks.get(id).map(|webhook| webhook.channel);
            is(Lacked::Webhook(*id)) || channel.is_some_and(|id| is(Lacked::Channel(id)))
        }
        Undue::WebhookAddress(id) => is(Lacked::WebhookAddress(*id)),
        Undue::ChannelMade(id) => is(Lacked::Channel(*id)),
        Undue::Copy(host) => is(Lacked::Copy(host.clone())),
        Undue::CopiesOnHomes => is(Lacked::CopiesOnHomes),
        _ => false,
    }
}

impl Community {
    /// Whether `change`, signed by a recovery key that was replaced here,
    /// would only show that two people hold it.
    fn would_dispute(&self, change: &PbChange) -> bool {
        let of = |bytes: &[u8]| {
            let subject = self.member_with_key(&key(bytes).ok()?).ok()?;
            Some(self.members[&subject].identity.clone())
        };
        let disputes = match change {
            PbChange::RotateIdentity(c) => (|| {
                let statement = c.statement.as_ref()?;
                let named = pb::RotationStatement::decode(statement.body.as_slice()).ok()?;
                let mut known = of(&named.old_identity_key)?;
                let document = identity::verify_document(c.new_document.as_ref()?).ok()?;
                known.follow_recovery_changes(&document);
                known.offer_rotation(statement).ok()
            })(),
            PbChange::ChangeRecovery(c) => (|| {
                let statement = c.statement.as_ref()?;
                let named = pb::RecoveryChange::decode(statement.body.as_slice()).ok()?;
                let mut known = of(&named.identity_key)?;
                known.offer_recovery_change(statement).ok()
            })(),
            _ => None,
        };
        disputes == Some(identity::Change::Disputed)
    }
}
