//! Changes a person made to the community, until the server has answered for
//! them: whether one on its way as the connection dropped was made shows
//! only in the log.
//!
//! Once the log is whole again it is there, and done; or nothing came in
//! its place, and the same entry goes again, which the server takes once
//! however often it comes. In every other case, and for those queued behind
//! it, a change is signed on top of the log as it is now only where nobody
//! touched what it changes since the person made it, no change before it that
//! touched the same was lost, and, where the connection dropped, little time
//! went by. Otherwise the person is told that it wasn't made
//! ([`Event::ChangeLost`]) and decides again. One the server refuses takes
//! along only those behind it that touch the same.
//!
//! What takes something from somebody ([`takes_from`]) is stopped by nothing
//! that they did themselves meanwhile, nor by the loss of another change: or
//! whoever is to be removed could prevent it by a new name. What somebody else
//! decided about the same does stop it.

use std::collections::BTreeMap;

use moose_core::community::{EVERYONE, Hash, Subject, entry_hash, sign_entry};
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::permissions::{Overwrite, Permissions};
use moose_proto::v1::{self as pb, Signed, community_entry::Change, set_overwrite};

use crate::out::{Clock, Out};
use crate::{Community, Event, Keep, Pending, change_refused, decode_entry, open_change};

use super::Requests;

/// How long after it was made a change still goes without asking, once a
/// connection dropped: servers take an entry for five minutes, by their
/// clock.
const STILL_MEANT_SECONDS: u64 = 4 * 60;

/// An entry signed longer ago than this may have grown too old for a server
/// whose clock is ahead.
const SENT_JUST_NOW_SECONDS: u64 = 10;

const CHANGED: &str = "It was changed since.";

/// What a change not answered for is held against.
pub(crate) struct Around<'a> {
    /// Unix seconds.
    pub(crate) now: u64,
    /// This member's key.
    pub(crate) me: PublicKey,
    /// The community as the log replays, once known.
    pub(crate) community: Option<&'a Community>,
}

/// What settling a change not answered for leaves the engine to do.
pub(crate) enum Settled {
    /// The log holds the entry, which makes this change.
    Landed(Signed, Change),
    /// It wasn't made, nor what relied on it.
    Lost(Lost),
    /// It goes once more as it is.
    Again(Signed, Asked),
}

/// What a change refused for good leaves the engine to do.
pub(crate) enum ForGood {
    /// It goes once more, signed anew.
    SignsAnew,
    /// It alone is lost, for this reason.
    Alone(String),
    /// Those that relied on it are lost with it.
    WithOthers(Lost),
}

/// A change to sign and submit.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub(crate) change: Change,
    /// None for what this device does by itself: it does that again where
    /// the log lacks it.
    pub(crate) made: Option<Made>,
    /// The ref of the message a moderator's deletion is of, where the app or
    /// this device knows it: after a failover its number may be another's.
    pub(crate) of: Option<[u8; 16]>,
}

impl From<Change> for Asked {
    fn from(change: Change) -> Self {
        Self {
            change,
            made: None,
            of: None,
        }
    }
}

/// When a person made a change, and what they saw.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Made {
    /// Unix seconds.
    at: u64,
    /// The log's head then.
    pub(crate) on: u64,
    pub(crate) hash: Hash,
    /// There was no connection then, or it dropped since.
    dropped: bool,
    /// The entry the server refused before it is signed anew.
    refused: Option<Hash>,
}

/// An entry sent and not answered, or refused for another in its place.
#[derive(Clone, Debug)]
pub(crate) struct Unanswered {
    entry: Signed,
    asked: Asked,
    refused: bool,
}

/// Changes that aren't made any more: each as [`named`] calls it, with how
/// often, in their order, and why.
#[derive(Default)]
pub(crate) struct Lost {
    things: Vec<Option<Vec<Thing>>>,
    named: Vec<(&'static str, usize)>,
    why: Vec<String>,
    /// A move among them, which has an event of its own.
    moves: bool,
}

impl Lost {
    /// One notice for all of it.
    pub(crate) fn tell(&self, out: &mut Out) {
        if self.moves {
            out.tell(Event::MoveRefused {
                message: "The move didn't begin. Try again.".into(),
                again: true,
            });
        }
        if let Some(message) = self.message() {
            out.tell(Event::ChangeLost { message });
        }
        if !self.things.is_empty() {
            out.keep(Keep::Soon);
        }
    }

    fn add(&mut self, change: &Change, things: Option<Vec<Thing>>, why: impl Into<String>) {
        self.things.push(things);
        if let Change::HubMove(_) = change {
            self.moves = true;
            return;
        }
        let what = named(change);
        match self.named.iter_mut().find(|(name, _)| *name == what) {
            Some((_, times)) => *times += 1,
            None => self.named.push((what, 1)),
        }
        let why = why.into();
        if !why.is_empty() && !self.why.contains(&why) {
            self.why.push(why);
        }
    }

    fn message(&self) -> Option<String> {
        let (last, before) = self.named.split_last()?;
        let say = |(what, times): &(&str, usize)| match times {
            1 => (*what).to_owned(),
            _ => format!("{what} ({times} times)"),
        };
        let what = match before {
            [] => say(last),
            _ => {
                let before: Vec<String> = before.iter().map(say).collect();
                format!("{} and {}", before.join(", "), say(last))
            }
        };
        let many = !before.is_empty() || last.1 > 1;
        let why = match &self.why[..] {
            [] => "The connection dropped before that.".to_owned(),
            [one] if many && one == CHANGED => "Something was changed since.".to_owned(),
            why => why.join(" "),
        };
        Some(format!(
            "This wasn't saved: {what}. {why} Check how things are now, then try again."
        ))
    }
}

/// Whether two changes about these have something in common.
fn meet(a: Option<&Vec<Thing>>, b: Option<&Vec<Thing>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.iter().any(|t| b.iter().any(|u| t.meets(u) || u.meets(t))),
        _ => true,
    }
}

/// What a change is about. Two changes with none in common don't meddle
/// with each other.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Thing {
    Community,
    Member(Vec<u8>),
    /// What somebody is called: nobody stays for changing that.
    Name(Vec<u8>),
    Channel(u64),
    Category(u64),
    Role(u64),
    /// The order of the roles.
    Roles,
    Invite(Vec<u8>),
    Webhook(u64),
    Message(u64, Vec<u8>),
    /// Rights set for one channel alone: from then on it no longer follows
    /// its category, and keeps the category's other rights as they are then.
    ChannelRights,
    /// Rights set for a category, and so for the channels that follow it.
    CategoryRights,
    /// Whether a channel follows a category, and which.
    Follows,
    /// The end of a category: what followed it follows none.
    CategoryGone,
    /// Whose rights in channels are set. Setting them in two channels has
    /// nothing in common.
    RightsOfRole(u64),
    RightsOfMember(Vec<u8>),
}

impl Thing {
    /// Whether they are the same, or this one bears on `other`.
    fn meets(&self, other: &Self) -> bool {
        use Thing::*;
        match (self, other) {
            // A change of a category's rights names none of the channels it
            // reaches, nor does one of a channel name its category.
            (CategoryRights, ChannelRights | Follows) | (CategoryGone, Follows) => true,
            (RightsOfRole(a), Role(b)) => a == b,
            (RightsOfMember(a), Member(b)) => a == b,
            (
                ChannelRights | CategoryRights | Follows | CategoryGone | RightsOfRole(_)
                | RightsOfMember(_),
                _,
            ) => false,
            _ => self == other,
        }
    }
}

/// What `change` by `author` is about; `None`: anything.
fn things(change: &Change, author: &[u8]) -> Option<Vec<Thing>> {
    use Thing::*;
    let member = |m: &[u8]| Member(m.to_vec());
    Some(match change {
        Change::SetCommunity(_) => vec![Community],
        Change::CreateCategory(_) => vec![],
        Change::EditCategory(c) => vec![Category(c.category)],
        Change::DeleteCategory(c) => vec![Category(c.category), CategoryGone],
        Change::CreateChannel(c) => vec![Category(c.category)],
        Change::EditChannel(c) => {
            let into = c.category.map(Category);
            let follows = c.category.is_some() || c.synced_with_category.is_some();
            let also = into.into_iter().chain(follows.then_some(Follows));
            also.chain([Channel(c.channel)]).collect()
        }
        Change::DeleteChannel(c) => vec![Channel(c.channel)],
        Change::CreateRole(_) => vec![Roles],
        Change::EditRole(r) => vec![Role(r.role)],
        Change::DeleteRole(r) => vec![Role(r.role), Roles],
        Change::MoveRole(r) => vec![Role(r.role), Roles],
        Change::SetMemberRoles(s) => {
            let roles = s.roles.iter().copied().map(Role);
            roles.chain([member(&s.member)]).collect()
        }
        Change::SetOverwrite(o) => {
            use set_overwrite::{Subject, Target};
            let target = match o.target.as_ref()? {
                Target::Channel(c) => vec![Channel(*c), ChannelRights],
                Target::Category(c) => vec![Category(*c), CategoryRights],
            };
            let subject = match o.subject.as_ref()? {
                Subject::Role(r) => RightsOfRole(*r),
                Subject::Member(m) => RightsOfMember(m.clone()),
            };
            target.into_iter().chain([subject]).collect()
        }
        Change::CreateInvite(i) => vec![Invite(i.code_hash.clone())],
        Change::RevokeInvite(i) => vec![Invite(i.code_hash.clone())],
        Change::Join(_) | Change::Leave(_) => vec![member(author)],
        // Their devices, which nobody else's change is about.
        Change::UpdateIdentity(_) | Change::ChangeRecovery(_) | Change::BindIdentity(_) => {
            vec![]
        }
        // By the new key.
        Change::RotateIdentity(r) => {
            let old = moose_core::community::key_replaced(r);
            let old = old.map(|key| member(key.as_bytes()));
            old.into_iter().chain([member(author)]).collect()
        }
        Change::Kick(k) => vec![member(&k.member)],
        Change::Ban(b) => vec![member(&b.member)],
        Change::Unban(u) => vec![member(&u.member)],
        Change::Timeout(t) => vec![member(&t.member)],
        Change::SetNickname(n) => vec![Name(n.member.clone())],
        Change::DeleteMessage(d) => vec![Message(d.channel, d.message_id.clone())],
        Change::EditBot(b) => vec![member(&b.bot)],
        Change::RemoveBot(b) => vec![member(&b.bot)],
        Change::CreateWebhook(w) => vec![Channel(w.channel)],
        Change::RotateWebhook(w) => vec![Webhook(w.webhook)],
        Change::DeleteWebhook(w) => vec![Webhook(w.webhook)],
        Change::Found(_)
        | Change::HubMove(_)
        | Change::ReplicaSet(_)
        | Change::LostBranch(_)
        | Change::TakeOver(_)
        | Change::AddBot(_) => return None,
    })
}

/// The one member that `change` is about.
fn whom(change: &mut Change) -> Option<&mut Vec<u8>> {
    Some(match change {
        Change::Kick(k) => &mut k.member,
        Change::Ban(b) => &mut b.member,
        Change::Timeout(t) => &mut t.member,
        Change::SetMemberRoles(s) => &mut s.member,
        Change::SetNickname(n) => &mut n.member,
        Change::SetOverwrite(o) => match o.subject.as_mut()? {
            set_overwrite::Subject::Member(m) => m,
            set_overwrite::Subject::Role(_) => return None,
        },
        _ => return None,
    })
}

/// Whom a change takes something from.
enum Whom {
    Member(PublicKey),
    /// Whoever has the role.
    Role(u64),
    /// Who uses an invite: nobody can open one again.
    Anybody,
}

impl Whom {
    /// Whether `author` is one of them, by any key they had. `left`: who went
    /// since the change was made.
    fn is(&self, c: &Community, left: &[PublicKey], author: &PublicKey) -> bool {
        let now = c.key_here(author, c);
        match self {
            Whom::Member(member) => author == member || now.as_ref() == Some(member),
            Whom::Anybody => true,
            // Who went lost it by that, and may be in again.
            Whom::Role(role) => now.is_none_or(|key| match *role {
                _ if left.contains(&key) => true,
                EVERYONE => !c.base_permissions(&key).contains(Permissions::MANAGE_ROLES),
                role => c.members[&key].roles.contains(&role),
            }),
        }
    }
}

/// Whom `change` takes something from that they have in `c`, if it does.
fn takes_from(c: &Community, change: &Change) -> Option<Whom> {
    let member = |key: &[u8]| PublicKey::from_bytes(key).ok().map(Whom::Member);
    match change {
        Change::Kick(k) => member(&k.member),
        Change::Ban(b) => member(&b.member),
        Change::Timeout(t) => member(&t.member),
        Change::EditBot(b) => member(&b.bot),
        Change::RemoveBot(b) => member(&b.bot),
        Change::RevokeInvite(_) => Some(Whom::Anybody),
        Change::DeleteRole(r) => Some(Whom::Role(r.role)),
        Change::EditRole(r) => {
            let less = Permissions::from_bits(r.permissions?);
            let role = c.roles.get(&r.role)?;
            (!role.permissions.minus(less).is_empty()).then_some(Whom::Role(r.role))
        }
        Change::SetMemberRoles(s) => {
            let key = PublicKey::from_bytes(&s.member).ok()?;
            let mut held = c.members.get(&key)?.roles.iter();
            held.any(|role| !s.roles.contains(role))
                .then_some(Whom::Member(key))
        }
        Change::SetOverwrite(o) => {
            let (subject, whom) = match o.subject.as_ref()? {
                set_overwrite::Subject::Role(r) => (Subject::Role(*r), Whom::Role(*r)),
                set_overwrite::Subject::Member(m) => {
                    let key = PublicKey::from_bytes(m).ok()?;
                    (Subject::Member(key), Whom::Member(key))
                }
            };
            let set = match o.target.as_ref()? {
                set_overwrite::Target::Channel(id) => c.overwrites_of(c.channels.get(id)?),
                set_overwrite::Target::Category(id) => &c.categories.get(id)?.overwrites,
            };
            let Overwrite { allow, deny } = set.get(&subject).copied().unwrap_or_default();
            let allowed = allow.minus(Permissions::from_bits(o.allow));
            let denied = Permissions::from_bits(o.deny).minus(deny);
            (!allowed.is_empty() || !denied.is_empty()).then_some(whom)
        }
        _ => None,
    }
}

/// `change`, as a sentence names it.
fn named(change: &Change) -> &'static str {
    match change {
        Change::SetCommunity(_) => "your change to the settings",
        Change::CreateCategory(_) => "the new category",
        Change::EditCategory(_) => "your change to a category",
        Change::DeleteCategory(_) => "the deletion of a category",
        Change::CreateChannel(_) => "the new channel",
        Change::EditChannel(_) => "your change to a channel",
        Change::DeleteChannel(_) => "the deletion of a channel",
        Change::CreateRole(_) => "the new role",
        Change::EditRole(_) | Change::MoveRole(_) => "your change to a role",
        Change::DeleteRole(_) => "the deletion of a role",
        Change::SetMemberRoles(_) => "your change to a member's roles",
        Change::SetOverwrite(_) => "your change to who may do what",
        Change::CreateInvite(_) => "the new invite",
        Change::RevokeInvite(_) => "the end of an invite",
        Change::Kick(_) => "the removal of a member",
        Change::Ban(_) => "a ban",
        Change::Unban(_) => "the end of a ban",
        Change::Timeout(_) => "your change to a member's timeout",
        Change::SetNickname(_) => "a nickname",
        Change::DeleteMessage(_) => "the deletion of a message",
        _ => "your last change",
    }
}

impl Asked {
    /// `change`, which a person makes now on top of `c`; or, where it is one
    /// this device makes by itself, or the app repeats (joining, leaving, and
    /// a conversation's invites), that alone. The message a deletion is of is
    /// left to name.
    pub(crate) fn as_made(
        change: Change,
        c: &Community,
        renews_names_key: bool,
        now: u64,
        signed_in: bool,
    ) -> Self {
        let by_itself = renews_names_key
            || crate::only_renews(&change)
            || match &change {
                Change::Found(_)
                | Change::Join(_)
                | Change::Leave(_)
                | Change::RotateIdentity(_)
                | Change::UpdateIdentity(_)
                | Change::BindIdentity(_)
                | Change::LostBranch(_) => true,
                Change::CreateInvite(_) => c.is_conversation(),
                // A community's first names key.
                Change::SetCommunity(s) => s.names_key_id.is_some(),
                _ => false,
            };
        let made = (!by_itself).then_some(Made {
            at: now,
            on: c.head_sequence,
            hash: c.head_hash,
            dropped: !signed_in,
            refused: None,
        });
        Self {
            change,
            made,
            of: None,
        }
    }
}

impl Requests {
    /// As [`crate::Engine::changes_waiting`].
    pub(crate) fn changes_waiting(&self) -> usize {
        self.changes().len() + usize::from(self.submitting() || self.has_unanswered())
    }

    /// Whether a change that brings this identity's document to the log waits.
    pub(crate) fn queued_identity_update(&self) -> bool {
        self.changes()
            .iter()
            .any(|a| matches!(a.change, Change::UpdateIdentity(_)))
    }

    /// Whether the person removed somebody and the server hasn't taken that
    /// yet: what they write after it isn't for whoever goes.
    pub(crate) fn is_removing(&self) -> bool {
        let sent = self.submitted().into_iter().filter(|_| self.submitting());
        self.changes().iter().chain(sent).any(|asked| {
            matches!(
                asked.change,
                Change::Kick(_) | Change::Ban(_) | Change::RemoveBot(_)
            )
        })
    }

    /// The person's change sent and not answered.
    pub(super) fn unanswered(&self, member: bool) -> Option<Unanswered> {
        if let Some(waiting) = &self.unanswered {
            return Some(waiting.clone());
        }
        let queued = self.queue.iter().map(|(_, pending, _)| pending);
        let sent = self.requests.values().map(|(pending, _)| pending);
        let entry = queued.chain(sent).find_map(|pending| match pending {
            Pending::Submit(entry) => Some(entry),
            _ => None,
        })?;
        let asked = self.submitted.as_ref().filter(|_| member)?;
        asked.made.is_some().then(|| Unanswered {
            entry: entry.clone(),
            asked: asked.clone(),
            refused: false,
        })
    }

    /// Takes the person's deletions as a moderator that wait, made before
    /// entry `before` or all: they name messages by numbers of the hub then.
    pub(crate) fn take_waiting_deletions(
        &mut self,
        log: &[Signed],
        before: Option<u64>,
    ) -> Vec<(u64, u64, Option<[u8; 16]>)> {
        let of = |asked: &Asked| {
            let old = |made: &Made| before.is_none_or(|before| made.on < before);
            let deletion = crate::divergence::taken_over::deleted_by(&asked.change);
            let deletion = deletion.filter(|_| asked.made.as_ref().is_none_or(old));
            deletion.map(|(channel, id)| (channel, id, asked.of))
        };
        let mut taken = Vec::new();
        let mut deletion = None;
        if let Some(sent) = &self.unanswered
            && !self.is_in_the_log(log, &sent.entry)
        {
            deletion = of(&sent.asked);
        }
        if let Some(deletion) = deletion {
            taken.push(deletion);
            self.unanswered = None;
        }
        // One on its way was signed before the log named this hub, which so
        // refuses it.
        if let Some(deletion) = self.submitted.as_ref().and_then(of) {
            taken.push(deletion);
            self.submitted = None;
            (self.submitting, self.retried, self.races) = (false, false, 0);
            self.requests
                .retain(|_, (p, _)| !matches!(p, Pending::Submit(_)));
            self.queue
                .retain(|(_, p, _)| !matches!(p, Pending::Submit(_)));
        }
        self.changes.retain(|asked| {
            let deletion = of(asked);
            taken.extend(deletion);
            deletion.is_none()
        });
        taken
    }

    /// The connection dropped: what waits goes on only for so long.
    pub(crate) fn changes_outlast_the_connection(&mut self) {
        let sent = self.unanswered.iter_mut().map(|u| &mut u.asked);
        for asked in sent.chain(&mut self.changes) {
            if let Some(made) = &mut asked.made {
                made.dropped = true;
            }
        }
        self.changes_looked_at = None;
    }

    /// The server found something else in the place of the entry sent: the
    /// log says what.
    pub(crate) fn unanswered_refused(&mut self, entry: &Signed, asked: Asked) {
        self.unanswered = Some(Unanswered {
            entry: entry.clone(),
            asked,
            refused: true,
        });
    }

    /// `entry`, this device's own, is in the log: it is in the way of none
    /// queued behind it.
    pub(crate) fn change_landed(&mut self, entry: &Signed) {
        let Some(sequence) = decode_entry(entry).map(|e| e.sequence) else {
            return;
        };
        if !self.changes.is_empty() {
            self.changes_landed.insert(sequence);
        }
        if self.changes_looked_at.map(|at| at + 1) == Some(sequence) {
            self.changes_looked_at = Some(sequence);
        }
    }

    /// Whether the log holds `entry`, whatever the server says of it now.
    pub(crate) fn is_in_the_log(&self, log: &[Signed], entry: &Signed) -> bool {
        let place = decode_entry(entry).and_then(|e| usize::try_from(e.sequence).ok());
        place.is_some_and(|n| log.get(n) == Some(entry))
    }

    /// `asked` goes once more in place of `entry`, which was refused.
    pub(crate) fn signs_anew(&mut self, entry: &Signed, mut asked: Asked) {
        if let Some(made) = &mut asked.made {
            made.refused = Some(entry_hash(entry));
        }
        self.retried = true;
        self.changes.push_front(asked);
    }

    /// The server won't have `entry`, which stood for `asked`, and says why:
    /// those queued behind it go on, but for what touched the same. `anew`:
    /// it may only have been too old by the server's clock, which is ahead of
    /// this one.
    pub(crate) fn change_refused_for_good(
        &mut self,
        around: &Around<'_>,
        entry: &Signed,
        asked: Option<Asked>,
        anew: bool,
        why: String,
    ) -> ForGood {
        let &Around { now, me, community } = around;
        let sent_at = decode_entry(entry).map_or(now, |e| e.created_at);
        if anew
            && let Some(asked) = asked
                .as_ref()
                .filter(|a| a.made.is_some() || matches!(a.change, Change::UpdateIdentity(_)))
            && now.abs_diff(sent_at) > SENT_JUST_NOW_SECONDS
        {
            self.signs_anew(entry, asked.clone());
            return ForGood::SignsAnew;
        }
        let mut lost = Lost::default();
        if let Some(Asked { change, .. }) = &asked {
            lost.add(change, things(change, me.as_bytes()), why.clone());
        }
        let waiting = self.changes.len();
        let lost = self.with_what_relied_on(me, community, lost);
        if self.changes.len() == waiting {
            ForGood::Alone(why)
        } else {
            ForGood::WithOthers(lost)
        }
    }

    /// Settles what is unanswered, the log being whole.
    pub(crate) fn settle_unanswered(
        &mut self,
        around: &Around<'_>,
        log: &[Signed],
    ) -> Option<Settled> {
        let &Around {
            now,
            me,
            community: c,
        } = around;
        let Unanswered {
            entry,
            asked,
            refused,
        } = self.unanswered.take()?;
        let sent = decode_entry(&entry)?;
        let (community_head, community_hash) = c.map(|c| (c.head_sequence, c.head_hash))?;
        if self.is_in_the_log(log, &entry) {
            self.change_landed(&entry);
            return Some(Settled::Landed(entry, asked.change));
        }
        let next = sent.sequence == community_head + 1 && sent.previous_hash == community_hash;
        if next && refused {
            // Nothing took its place, and still the server won't have it.
            let mut lost = Lost::default();
            let about = things(&asked.change, me.as_bytes());
            lost.add(&asked.change, about, "The server didn't take it.");
            return Some(Settled::Lost(self.with_what_relied_on(me, c, lost)));
        }
        let soon = now.abs_diff(sent.created_at) <= STILL_MEANT_SECONDS;
        if next && soon && self.still_meant(now, &asked) {
            return Some(Settled::Again(entry, asked));
        }
        self.changes_looked_at = None;
        self.changes.push_front(asked);
        None
    }

    /// Whether too much time went by with no connection for `asked` to go
    /// without asking. The deletion of a message is meant whenever it goes.
    fn still_meant(&self, now: u64, asked: &Asked) -> bool {
        matches!(asked.change, Change::DeleteMessage(_))
            || (asked.made)
                .is_none_or(|made| !made.dropped || now.abs_diff(made.at) <= STILL_MEANT_SECONDS)
    }

    /// Holds the person's changes waiting against what came into the log
    /// since each was made, and drops those not to be made any more.
    /// Returns what was dropped, for the person to be told.
    pub(crate) fn look_at_changes(
        &mut self,
        clock: Clock,
        identity: &SigningKey,
        community: Option<&Community>,
        log: &[Signed],
    ) -> Lost {
        let Some(c) = community else {
            return Lost::default();
        };
        let head = c.head_sequence;
        if self.changes_looked_at.replace(head) == Some(head) {
            return Lost::default();
        }
        let as_seen = |made: &Made| made.on == head && made.hash == c.head_hash;
        // Whom one is about may have other keys by now.
        for asked in &mut self.changes {
            if let Some(whom) = whom(&mut asked.change)
                && let Ok(key) = PublicKey::from_bytes(whom)
                && let Some(now) = c.key_here(&key, c)
            {
                *whom = now.to_vec();
            }
        }
        let goes =
            |a: &Asked| a.made.as_ref().is_none_or(as_seen) && self.still_meant(clock.now, a);
        if self.changes.iter().all(goes) {
            return Lost::default();
        }
        // Whose place in the log is another's now: the log was replaced.
        let hashes: BTreeMap<u64, Option<Hash>> = self
            .changes
            .iter()
            .filter_map(|a| Some(a.made?.on))
            .map(|on| (on, None))
            .collect();
        let entry_at = |on: u64| log.get(usize::try_from(on).ok()?);
        let hashes: BTreeMap<u64, Option<Hash>> = hashes
            .into_keys()
            .map(|on| (on, entry_at(on).map(entry_hash)))
            .collect();
        let first = hashes.keys().next().copied().unwrap_or(head);
        let from = usize::try_from(first).unwrap_or(usize::MAX);
        let since = log.iter().enumerate().skip(from.saturating_add(1));
        let refused = |made: &Made| {
            let mut entries = since.clone().filter(|(n, _)| *n as u64 > made.on);
            made.refused
                .is_some_and(|hash| entries.any(|(_, entry)| entry_hash(entry) == hash))
        };
        // Refused, and yet it came.
        let came: Vec<bool> = (self.changes.iter())
            .map(|a| a.made.as_ref().is_some_and(refused))
            .collect();
        let mut gone = Vec::new();
        let since: Vec<(u64, Option<PublicKey>, Option<Vec<Thing>>)> = since
            .map(|(n, entry)| (n as u64, entry))
            .filter(|(n, _)| !self.changes_landed.contains(n))
            .map(|(n, entry)| {
                let entry = decode_entry(entry);
                let by = { entry.as_ref() }.and_then(|e| {
                    let by = PublicKey::from_bytes(&e.author).ok()?;
                    match e.change {
                        // It holds what others decided.
                        Some(Change::LostBranch(_)) => return None,
                        Some(Change::Leave(_)) => gone.push(c.key_here(&by, c).unwrap_or(by)),
                        _ => {}
                    }
                    Some(by)
                });
                let about = entry.and_then(|e| things(e.change.as_ref()?, &e.author));
                (n, by, about)
            })
            .collect();
        let me = identity.public();
        let mut after = c.clone();
        let mut lost = Lost::default();
        let mut left = std::collections::VecDeque::new();
        for (asked, came) in self.changes.iter().zip(came) {
            let Some(made) = &asked.made else {
                left.push_back(asked.clone());
                continue;
            };
            let change = &asked.change;
            let about = things(change, me.as_bytes());
            let replaced = hashes.get(&made.on).copied().flatten() != Some(made.hash);
            let deletes = matches!(change, Change::DeleteMessage(_));
            let from = takes_from(c, change);
            let own = |by: &Option<PublicKey>| {
                let by = by.as_ref().zip(from.as_ref());
                by.is_some_and(|(by, from)| from.is(c, &gone, by))
            };
            let touched = since
                .iter()
                .filter(|(n, by, _)| *n > made.on && !own(by))
                .any(|(_, _, theirs)| match (deletes, theirs) {
                    // What nobody can tell says nothing of a message.
                    (true, None) => false,
                    _ => meet(about.as_ref(), theirs.as_ref()),
                });
            if let Change::DeleteMessage(d) = change
                && (touched || !c.channels.contains_key(&d.channel))
            {
                // Gone already.
                continue;
            }
            if replaced || touched || came {
                lost.add(change, about, CHANGED);
                continue;
            }
            if !self.still_meant(clock.now, asked) {
                lost.add(change, about, "");
                continue;
            }
            if deletes {
                left.push_back(asked.clone());
                continue;
            }
            let relied = |l: &Option<Vec<Thing>>| meet(l.as_ref(), about.as_ref());
            if from.is_none() && lost.things.iter().any(relied) {
                lost.add(change, about, "");
                continue;
            }
            let anew = sign_entry(
                identity,
                after.head_sequence + 1,
                Some(after.head_hash),
                clock.next_time(&after),
                change.clone(),
            );
            let taken = after.check_new(&anew);
            match taken.and_then(|()| after.apply(&anew).map(|_| ())) {
                Ok(()) => left.push_back(asked.clone()),
                Err(e) => lost.add(change, about, change_refused(&e)),
            }
        }
        self.changes = left;
        lost
    }

    /// Drops with `lost` whatever queued relied on it.
    fn with_what_relied_on(
        &mut self,
        me: PublicKey,
        c: Option<&Community>,
        mut lost: Lost,
    ) -> Lost {
        self.changes.retain(|asked| {
            let about = things(&asked.change, me.as_bytes());
            let alone = asked.made.is_none()
                || c.is_some_and(|c| takes_from(c, &asked.change).is_some())
                || matches!(asked.change, Change::DeleteMessage(_))
                || !lost.things.iter().any(|l| meet(l.as_ref(), about.as_ref()));
            if !alone {
                lost.add(&asked.change, about, "");
            }
            alone
        });
        lost
    }

    pub(crate) fn unanswered_saved(&self, member: bool) -> Vec<pb::UnansweredChange> {
        let sent = self.unanswered(member);
        let sent = sent.map(|u| (Some(u.entry), u.asked, u.refused));
        let queued = self.changes.iter().map(|a| (None, a.clone(), false));
        let all = sent.into_iter().chain(queued);
        all.filter_map(|(entry, Asked { change, made, of }, refused)| {
            let made = made?;
            Some(pb::UnansweredChange {
                entry,
                change: Some(pb::CommunityEntry {
                    change: Some(change),
                    ..Default::default()
                }),
                refused,
                made_at: made.at,
                made_on: made.on,
                made_on_hash: made.hash.to_vec(),
                message_ref: of.map_or_else(Vec::new, |of| of.to_vec()),
            })
        })
        .collect()
    }

    pub(crate) fn restore_unanswered(&mut self, saved: Vec<pb::UnansweredChange>) {
        for saved in saved {
            let (Some(change), Ok(hash)) = (
                saved.change.and_then(|e| e.change),
                saved.made_on_hash.as_slice().try_into(),
            ) else {
                continue;
            };
            let made = Made {
                at: saved.made_at,
                on: saved.made_on,
                hash,
                dropped: true,
                refused: None,
            };
            let asked = Asked {
                change,
                made: Some(made),
                of: saved.message_ref.as_slice().try_into().ok(),
            };
            match saved.entry {
                Some(entry) if open_change(&entry).is_some() => {
                    self.unanswered = Some(Unanswered {
                        entry,
                        asked,
                        refused: saved.refused,
                    });
                }
                Some(_) => {}
                None => self.changes.push_back(asked),
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use moose_core::keys::SigningKey;
    use moose_proto::Message as _;
    use moose_proto::v1::ErrorCode;

    use super::*;
    use crate::names::names_keys::Read;
    use crate::{Engine, Reply, Request};

    /// A change made here, and gone out as the connection dropped.
    fn on_its_way(change: Change) -> (Read, Signed) {
        let mut r = Read::owned();
        r.requests();
        let now = r.e.now_ms();
        assert!(r.e.change(change, now));
        let sent = submitted(&mut r).expect("it went out");
        r.e.disconnected();
        assert_eq!(r.e.changes_waiting(), 1);
        (r, sent)
    }

    fn submitted(r: &mut Read) -> Option<Signed> {
        r.requests().into_iter().find_map(|(_, q)| match q {
            Request::SubmitEntry(s) => s.entry,
            _ => None,
        })
    }

    /// Signed in again, with the whole log: what goes out, and what the
    /// person is told.
    fn back(r: &mut Read) -> (Option<Signed>, Option<String>) {
        r.e.set_signed_in(true);
        r.e.set_fetching_entries(false);
        r.e.caught_up();
        r.e.pump();
        let mut told = None;
        r.e.events_mut().retain(|e| match e {
            Event::ChangeLost { message } if told.is_none() => {
                told = Some(message.clone());
                false
            }
            _ => true,
        });
        (submitted(r), told)
    }

    fn category(name: &str) -> Change {
        Change::CreateCategory(pb::CreateCategory {
            name: name.into(),
            ..Default::default()
        })
    }

    fn slow(channel: u64, seconds: u32) -> Change {
        Change::EditChannel(pb::EditChannel {
            channel,
            slowmode_seconds: Some(seconds),
            ..Default::default()
        })
    }

    #[test]
    fn a_change_goes_again_as_it_was_for_a_few_minutes() {
        let channel = Read::owned().channel;
        for (minutes, goes) in [(1, true), (5, false)] {
            let (mut r, sent) = on_its_way(slow(channel, 5));
            r.e.set_time(r.e.now_ms() + minutes * 60_000);
            let (again, told) = back(&mut r);
            assert_eq!(again, goes.then_some(sent));
            assert_eq!(told.is_some(), !goes, "after {minutes} minutes");
            assert_eq!(r.e.changes_waiting(), usize::from(goes));
        }
    }

    #[test]
    fn a_change_that_landed_as_it_went_again_is_made_once() {
        let channel = Read::owned().channel;
        let (mut r, sent) = on_its_way(slow(channel, 5));
        assert_eq!(back(&mut r), (Some(sent.clone()), None));
        // The server took the first try, and another's entry after it.
        answered(&mut r, Some(ErrorCode::StaleHead));
        r.e.take_entry(&sent);
        assert_eq!(back(&mut r), (None, None));
        assert_eq!(r.e.changes_waiting(), 0);
    }

    #[test]
    fn a_change_is_signed_anew_only_where_nobody_touched_the_same() {
        let member = SigningKey::generate();
        let kick = Change::Kick(pb::Kick {
            member: member.public().to_vec(),
            ..Default::default()
        });
        let renamed = Change::SetNickname(pb::SetNickname {
            member: member.public().to_vec(),
            nickname: "Somebody else".into(),
            ..Default::default()
        });
        let channel = Read::owned().channel;
        for (mine, theirs, made) in [
            (slow(channel, 5), slow(channel, 9), false),
            (slow(channel, 5), kick.clone(), true),
            // Nobody gets out of a removal by another name.
            (kick, renamed, true),
        ] {
            let mut r = Read::owned();
            r.admit(&member);
            r.requests();
            let now = r.e.now_ms();
            assert!(r.e.change(mine.clone(), now));
            let sent = submitted(&mut r).expect("it went out");
            r.e.disconnected();
            let owner = r.owner_key();
            r.write(&owner, theirs, None);
            let (again, told) = back(&mut r);
            assert_eq!(again.is_some(), made, "{mine:?}");
            assert_ne!(again.as_ref(), Some(&sent));
            assert_eq!(told.is_some(), !made, "{mine:?}");
        }
    }

    /// Whatever takes something from somebody goes though they did all they
    /// can to themselves, and to the place, while it waited: it is held
    /// against their new keys, and nobody is told that it was lost.
    #[test]
    fn nobody_gets_out_of_what_is_taken_from_them_by_what_they_do_meanwhile() {
        use moose_core::identity::{DocumentContent, RecoveryKey, sign_document, sign_rotation};
        use set_overwrite::{Subject as Whose, Target};
        const SEND: Permissions = Permissions::SEND_MESSAGES;
        let recovery = RecoveryKey::generate();
        let document = |key: &SigningKey, version| {
            let content = DocumentContent {
                recovery: recovery.public(),
                address: moose_core::address::Address::parse("cara@home.example").unwrap(),
                display_name: "Cara".into(),
                devices: vec![],
                revoked: vec![],
                version,
            };
            Some(sign_document(key, &content))
        };
        let invite = |code: &[u8]| {
            Change::CreateInvite(pb::CreateInvite {
                code_hash: moose_core::community::invite_code_hash(code).to_vec(),
                ..Default::default()
            })
        };
        let role = |name: &str, may: Permissions| {
            Change::CreateRole(pb::CreateRole {
                name: name.into(),
                permissions: may.0,
                ..Default::default()
            })
        };
        let kinds = [
            "kick",
            "ban",
            "timeout",
            "roles",
            "rights here",
            "rights here by role",
            "a role's rights",
            "the role",
            "an invite",
            "a bot",
            "a device",
        ];
        let mut lost = Vec::new();
        for kind in kinds {
            for leaves in [false, true] {
                // Leaving takes the roles, and rights named for them alone.
                if leaves && matches!(kind, "roles" | "rights here") {
                    continue;
                }
                let mut r = Read::owned();
                let (owner, cara, bot) = (
                    r.owner_key(),
                    SigningKey::generate(),
                    SigningKey::generate(),
                );
                let (channel, me) = (r.channel, cara.public().to_vec());
                let manages = Permissions::MANAGE_ROLES
                    | Permissions::MANAGE_CHANNELS
                    | Permissions::MANAGE_SERVER
                    | Permissions::CREATE_INVITE
                    | SEND;
                // Each new role goes below those there are.
                r.write(&owner, role("keepers", manages), None);
                let keepers = r.log().head_sequence;
                r.write(&owner, role("lowest", SEND), None);
                let lowest = r.log().head_sequence;
                r.write(&owner, invite(b"cara"), None);
                let joins = |version| {
                    Change::Join(pb::Join {
                        invite_code: b"cara".to_vec(),
                        identity_document: document(&cara, version),
                        ..Default::default()
                    })
                };
                r.write(&cara, joins(1), None);
                let roles = |roles: &[u64]| {
                    Change::SetMemberRoles(pb::SetMemberRoles {
                        member: me.clone(),
                        roles: roles.to_vec(),
                    })
                };
                let set = |subject, allow: Permissions, deny: Permissions| {
                    Change::SetOverwrite(pb::SetOverwrite {
                        target: Some(Target::Channel(channel)),
                        subject: Some(subject),
                        allow: allow.0,
                        deny: deny.0,
                    })
                };
                r.write(&owner, roles(&[lowest, keepers]), None);
                r.write(&cara, invite(b"hers"), None);
                let card = moose_core::community::sign_card(
                    &bot,
                    document(&bot, 1).unwrap(),
                    "Weather",
                    [7; 32],
                    &[],
                );
                let adds = Change::AddBot(pb::AddBot {
                    card: Some(card),
                    grants: vec![],
                });
                r.write(&owner, adds, None);
                r.requests();
                let none = Permissions::NONE;
                let mine = match kind {
                    "kick" => Change::Kick(pb::Kick {
                        member: me.clone(),
                        ..Default::default()
                    }),
                    "ban" => Change::Ban(pb::Ban {
                        member: me.clone(),
                        ..Default::default()
                    }),
                    "timeout" => Change::Timeout(pb::Timeout {
                        member: me.clone(),
                        until: r.e.now() + 9_999,
                        ..Default::default()
                    }),
                    "roles" => roles(&[lowest]),
                    "rights here" => set(Whose::Member(me.clone()), none, SEND),
                    "rights here by role" => set(Whose::Role(keepers), none, SEND),
                    "a role's rights" => Change::EditRole(pb::EditRole {
                        role: keepers,
                        permissions: Some(SEND.0),
                        ..Default::default()
                    }),
                    "the role" => Change::DeleteRole(pb::DeleteRole { role: keepers }),
                    "an invite" => Change::RevokeInvite(pb::RevokeInvite {
                        code_hash: moose_core::community::invite_code_hash(b"hers").to_vec(),
                    }),
                    "a bot" => Change::RemoveBot(pb::RemoveBot {
                        bot: bot.public().to_vec(),
                    }),
                    _ => {
                        let document = Some(crate::names::names_keys::two_devices(&r.e, 2));
                        Change::UpdateIdentity(pb::UpdateIdentity { document })
                    }
                };
                let now = r.e.now_ms();
                if let Change::UpdateIdentity(u) = &mine {
                    r.e.set_document(u.document.clone().unwrap(), now);
                } else {
                    assert!(r.e.change(mine.clone(), now), "{kind}");
                }
                assert!(submitted(&mut r).is_some(), "{kind}");
                r.e.disconnected();
                r.write(&cara, slow(channel, 9), None);
                let named = Change::SetNickname(pb::SetNickname {
                    member: me.clone(),
                    nickname: "Somebody else".into(),
                    ..Default::default()
                });
                r.write(&cara, named, None);
                r.write(&cara, role("mine", SEND), None);
                let own = Whose::Member(me.clone());
                r.write(&cara, set(own, none, Permissions::ATTACH_FILES), None);
                r.write(&cara, roles(&[keepers]), None);
                if leaves {
                    r.write(&cara, Change::Leave(pb::Leave::default()), None);
                    r.write(&cara, joins(1), None);
                }
                let new = SigningKey::generate();
                let at = r.log().head_time;
                let moves = Change::RotateIdentity(pb::RotateIdentity {
                    statement: Some(sign_rotation(&recovery, cara.public(), new.public(), at)),
                    new_document: document(&new, 2),
                });
                r.write(&new, moves, None);
                let (again, told) = back(&mut r);
                let (Some(again), None) = (again, told) else {
                    lost.push((kind, leaves));
                    continue;
                };
                let mut change = open_change(&again).unwrap();
                r.log().check_new(&again).unwrap();
                if let Some(whom) = whom(&mut change) {
                    assert_eq!(*whom, new.public().to_vec(), "{kind}");
                }
            }
        }
        assert_eq!(lost, [], "what, and whether they left and came back");
    }

    /// What somebody else decided meanwhile about the same person or role
    /// stands: whoever made the waiting change is told, and decides again.
    #[test]
    fn what_another_decided_meanwhile_stops_what_waited() {
        let (cara, dana) = (SigningKey::generate(), SigningKey::generate());
        let me = cara.public().to_vec();
        let kick = || {
            Change::Kick(pb::Kick {
                member: me.clone(),
                ..Default::default()
            })
        };
        let kinds = [
            "removed and let in again",
            "unbanned",
            "given the role anew",
            "the role changed",
        ];
        for kind in kinds {
            let mut r = Read::owned();
            let owner = r.owner_key();
            let role = |name: &str, may: Permissions| {
                Change::CreateRole(pb::CreateRole {
                    name: name.into(),
                    permissions: may.0,
                    ..Default::default()
                })
            };
            let of = |who: &SigningKey, roles: &[u64]| {
                Change::SetMemberRoles(pb::SetMemberRoles {
                    member: who.public().to_vec(),
                    roles: roles.to_vec(),
                })
            };
            let edit = |role, may: Permissions| {
                Change::EditRole(pb::EditRole {
                    role,
                    permissions: Some(may.0),
                    ..Default::default()
                })
            };
            let ban = Change::Ban(pb::Ban {
                member: me.clone(),
                ..Default::default()
            });
            let unban = Change::Unban(pb::Unban { member: me.clone() });
            let (send, attach) = (Permissions::SEND_MESSAGES, Permissions::ATTACH_FILES);
            r.write(&owner, role("admins", Permissions::ADMINISTRATOR), None);
            let admins = r.log().head_sequence;
            r.write(&owner, role("low", send | attach), None);
            let low = r.log().head_sequence;
            for who in [&cara, &dana] {
                r.admit(who);
            }
            r.write(&owner, of(&dana, &[admins]), None);
            r.write(&owner, of(&cara, &[low]), None);
            r.requests();
            let (mine, theirs) = match kind {
                "removed and let in again" => (kick(), vec![kick()]),
                "unbanned" => (ban.clone(), vec![ban, unban]),
                "given the role anew" => (of(&cara, &[]), vec![of(&cara, &[]), of(&cara, &[low])]),
                _ => (edit(low, send), vec![edit(low, attach)]),
            };
            let now = r.e.now_ms();
            assert!(r.e.change(mine, now), "{kind}");
            assert!(submitted(&mut r).is_some());
            r.e.disconnected();
            for change in theirs {
                r.write(&dana, change, None);
            }
            if !r.log().is_member(&cara.public()) {
                // By an invite made after that.
                let code = Change::CreateInvite(pb::CreateInvite {
                    code_hash: moose_core::community::invite_code_hash(&me).to_vec(),
                    ..Default::default()
                });
                let code = match r.log().invites.is_empty() {
                    true => Some(code),
                    false => None,
                };
                if let Some(code) = code {
                    r.write(&dana, code, None);
                }
                r.join(&cara);
            }
            let (again, told) = back(&mut r);
            assert_eq!(again, None, "{kind}");
            assert!(told.is_some_and(|t| t.contains(CHANGED)), "{kind}");
        }
    }

    #[test]
    fn what_was_on_its_way_outlasts_the_app() {
        let channel = Read::owned().channel;
        let mut r = Read::owned();
        r.requests();
        let now = r.e.now_ms();
        assert!(r.e.change(slow(channel, 5), now));
        let sent = submitted(&mut r).expect("it went out");
        let e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        let mut closed = r.beside(e);
        closed.e.set_time(now);
        assert_eq!(back(&mut closed), (Some(sent), None));
    }

    fn ban(member: &SigningKey) -> Change {
        Change::Ban(pb::Ban {
            member: member.public().to_vec(),
            ..Default::default()
        })
    }

    fn unban(member: &SigningKey) -> Change {
        Change::Unban(pb::Unban {
            member: member.public().to_vec(),
        })
    }

    fn renamed(channel: u64, name: &str) -> Change {
        Change::EditChannel(pb::EditChannel {
            channel,
            topic: Some(name.into()),
            ..Default::default()
        })
    }

    /// The server's answer to the entry in flight.
    fn answered(r: &mut Read, code: Option<ErrorCode>) {
        let answer = match code {
            None => Reply::EntryAccepted(pb::EntryAccepted::default()),
            Some(code) => Reply::Error(pb::Error {
                code: code.into(),
                ..Default::default()
            }),
        };
        r.answer(|p| matches!(p, Pending::Submit(_)), answer);
    }

    /// Someone banned, then a change on its way and the end of the ban
    /// behind it, both made now.
    fn two_changes() -> (Read, SigningKey, Signed) {
        let (mut r, member) = (Read::owned(), SigningKey::generate());
        r.admit(&member);
        let owner = r.owner_key();
        r.write(&owner, ban(&member), None);
        r.requests();
        let (now, channel) = (r.e.now_ms(), r.channel);
        assert!(r.e.change(slow(channel, 5), now));
        assert!(r.e.change(unban(&member), now));
        let sent = submitted(&mut r).expect("the first went out");
        (r, member, sent)
    }

    /// Another device lifts the ban and sets it again.
    fn banned_anew(r: &mut Read, member: &SigningKey) {
        let owner = r.owner_key();
        r.write(&owner, unban(member), None);
        r.write(&owner, ban(member), None);
    }

    #[test]
    fn what_was_queued_behind_a_lost_change_is_held_against_the_log_too() {
        let (mut r, member, _) = two_changes();
        r.e.disconnected();
        banned_anew(&mut r, &member);
        r.e.set_time(r.e.now_ms() + 8 * 3_600_000);
        let (sent, told) = back(&mut r);
        assert_eq!(sent, None);
        let told = told.expect("they are told");
        assert!(
            told.contains("your change to a channel and the end of a ban"),
            "{told}"
        );
        let notices = r.e.events().iter();
        let notices = notices.filter(|e| matches!(e, Event::ChangeLost { .. }));
        assert_eq!(notices.count(), 0, "one notice, taken above");
        assert_eq!(r.e.changes_waiting(), 0);
        assert!(r.log().bans.contains_key(&member.public()));
    }

    #[test]
    fn a_change_refused_for_another_in_its_place_is_not_forced_on_top() {
        // Still connected: someone else set another slow mode.
        let (mut r, _, _) = two_changes();
        answered(&mut r, Some(ErrorCode::StaleHead));
        assert_eq!(submitted(&mut r), None);
        let (owner, channel) = (r.owner_key(), r.channel);
        r.write(&owner, slow(channel, 9), None);
        let (sent, told) = back(&mut r);
        assert!(told.is_some_and(|t| t.contains("your change to a channel. It was changed")));
        let next = sent.and_then(|s| open_change(&s));
        assert!(matches!(next, Some(Change::Unban(_))), "{next:?}");

        // Then the connection dropped, or the app was closed.
        for closed in [false, true] {
            let (mut r, member, _) = two_changes();
            answered(&mut r, Some(ErrorCode::StaleHead));
            r.e.disconnected();
            if closed {
                let now = r.e.now_ms();
                let e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
                r = r.beside(e);
                r.e.set_time(now);
            }
            banned_anew(&mut r, &member);
            r.e.set_time(r.e.now_ms() + 8 * 3_600_000);
            let (sent, told) = back(&mut r);
            assert_eq!(sent, None, "closed: {closed}");
            let both = "your change to a channel and the end of a ban";
            assert!(told.is_some_and(|t| t.contains(both)), "closed: {closed}");
        }
    }

    #[test]
    fn a_second_drop_is_no_refusal() {
        let channel = Read::owned().channel;
        let (mut r, sent) = on_its_way(slow(channel, 5));
        for _ in 0..3 {
            assert_eq!(back(&mut r), (Some(sent.clone()), None));
            r.e.disconnected();
        }
        r.e.take_entry(&sent);
        assert_eq!(back(&mut r), (None, None));
        assert_eq!(r.e.changes_waiting(), 0);
    }

    #[test]
    fn the_time_a_change_is_still_meant_counts_from_when_it_was_made() {
        let (mut r, sent) = on_its_way(slow(Read::owned().channel, 5));
        let owner = r.owner_key();
        r.e.set_time(r.e.now_ms() + 3 * 60_000);
        r.write(&owner, category("a"), None);
        let anew = back(&mut r).0.expect("nobody touched it");
        assert_ne!(anew, sent);
        r.e.disconnected();
        r.e.set_time(r.e.now_ms() + 3 * 60_000);
        let (sent, told) = back(&mut r);
        assert_eq!(sent, None);
        assert!(told.is_some());
    }

    #[test]
    fn a_change_made_on_a_log_since_replaced_is_said_to_be_lost() {
        let mut r = Read::owned();
        let owner = r.owner_key();
        r.write(&owner, category("before"), None);
        r.requests();
        let (now, channel) = (r.e.now_ms(), r.channel);
        assert!(r.e.change(slow(channel, 5), now));
        r.e.disconnected();
        let mut state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        state.log.pop();
        for as_long in [true, false] {
            let e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
            let mut other = r.beside(e);
            other.e.set_time(now);
            if as_long {
                other.write(&owner, category("instead"), None);
            }
            let (sent, told) = back(&mut other);
            assert_eq!(sent, None, "as long: {as_long}");
            assert!(told.is_some(), "as long: {as_long}");
        }
    }

    #[test]
    fn what_was_queued_outlasts_the_app() {
        for minutes in [1, 5] {
            let (r, member, sent) = two_changes();
            let now = r.e.now_ms();
            let e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
            let mut closed = r.beside(e);
            assert_eq!(closed.e.changes_waiting(), 2);
            closed.e.set_time(now + minutes * 60_000);
            let (again, told) = back(&mut closed);
            if minutes == 5 {
                assert_eq!(again, None);
                let both = "your change to a channel and the end of a ban";
                assert!(told.is_some_and(|t| t.contains(both)));
                continue;
            }
            assert_eq!((again, told), (Some(sent), None));
            answered(&mut closed, None);
            let next = submitted(&mut closed).expect("the second goes too");
            assert_eq!(open_change(&next), Some(unban(&member)));
        }
    }

    #[test]
    fn ones_own_change_before_is_in_the_way_of_none_after() {
        for closed in [false, true] {
            let mut r = Read::owned();
            r.requests();
            let (now, channel, owner) = (r.e.now_ms(), r.channel, r.owner_key());
            assert!(r.e.change(slow(channel, 5), now));
            assert!(r.e.change(renamed(channel, "plans"), now));
            assert!(r.e.change(renamed(channel, "other plans"), now));
            let _ = submitted(&mut r);
            answered(&mut r, None);
            assert!(submitted(&mut r).is_some());
            answered(&mut r, Some(ErrorCode::StaleHead));
            if closed {
                let e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
                r = r.beside(e);
                r.e.set_time(now);
            }
            r.write(&owner, category("a"), None);
            let (sent, told) = back(&mut r);
            assert_eq!(told, None, "closed: {closed}");
            let Some(Change::EditChannel(e)) = sent.and_then(|s| open_change(&s)) else {
                panic!("closed: {closed}");
            };
            assert!(e.topic.is_some() && e.slowmode_seconds.is_none());
        }
    }

    /// What is said once the entry in flight was refused.
    fn refused(r: &mut Read, code: ErrorCode) -> (Vec<String>, Vec<String>) {
        r.e.events_mut().clear();
        answered(r, Some(code));
        let (mut failed, mut lost) = (Vec::new(), Vec::new());
        for e in r.e.events() {
            match e {
                Event::Failed { message, .. } => failed.push(message.clone()),
                Event::ChangeLost { message } => lost.push(message.clone()),
                _ => {}
            }
        }
        (failed, lost)
    }

    #[test]
    fn a_refused_change_takes_along_only_what_touched_the_same() {
        let deletion = |channel| {
            Change::DeleteMessage(pb::DeleteMessage {
                channel,
                message_id: 7u64.to_be_bytes().to_vec(),
            })
        };
        for code in [ErrorCode::NotPermitted, ErrorCode::Internal] {
            let (mut r, member, _) = two_changes();
            let (now, channel) = (r.e.now_ms(), r.channel);
            assert!(r.e.change(renamed(channel, "plans"), now));
            assert!(r.e.change(deletion(channel), now));
            let (failed, lost) = refused(&mut r, code);
            assert_eq!((failed.len(), lost.len()), (0, 1), "one notice");
            let both = "your change to a channel (2 times).";
            assert!(lost[0].contains(both), "{lost:?}");
            let next = submitted(&mut r).and_then(|s| open_change(&s));
            assert_eq!(next, Some(unban(&member)));
            // Nothing relied on this one: told as ever.
            let (failed, lost) = refused(&mut r, code);
            assert_eq!((failed.len(), lost.len()), (1, 0));
            let next = submitted(&mut r).and_then(|s| open_change(&s));
            assert_eq!(next, Some(deletion(channel)));
            answered(&mut r, None);
            assert_eq!(r.e.changes_waiting(), 0);
        }
    }

    fn rights(target: set_overwrite::Target, whose: set_overwrite::Subject, deny: bool) -> Change {
        let view = Permissions::VIEW_CHANNEL.0;
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(target),
            subject: Some(whose),
            allow: if deny { 0 } else { view },
            deny: if deny { view } else { 0 },
        })
    }

    /// Who sees a channel: every two changes that bear on it, and whether
    /// they meet. Where the outcome depends on which comes first, they do.
    #[test]
    fn changes_to_who_sees_a_channel_meet_where_their_order_matters() {
        use set_overwrite::Subject::{Member as Whom, Role as Whose};
        use set_overwrite::Target::{Category as Cat, Channel as Ch};
        let mut r = Read::owned();
        let (owner, member) = (r.owner_key(), SigningKey::generate());
        r.admit(&member);
        let mut made = |change| {
            r.write(&owner, change, None);
            r.log().head_sequence
        };
        let (a, b) = (made(category("a")), made(category("b")));
        let mut inside = |name: &str, category| {
            made(Change::CreateChannel(pb::CreateChannel {
                name: name.into(),
                kind: pb::ChannelKind::Text.into(),
                category,
                ..Default::default()
            }))
        };
        // Two channels that follow the first category, one of the second
        // with rights of its own.
        let (one, two, three) = (inside("1", a), inside("2", a), inside("3", b));
        let role = made(Change::CreateRole(pb::CreateRole {
            name: "crew".into(),
            ..Default::default()
        }));
        made(rights(Ch(three), Whose(role), false));
        let edit = |channel, category, synced_with_category| {
            Change::EditChannel(pb::EditChannel {
                channel,
                category,
                synced_with_category,
                ..Default::default()
            })
        };
        let permits = |role, permissions: Permissions| {
            Change::EditRole(pb::EditRole {
                role,
                permissions: Some(permissions.0),
                ..Default::default()
            })
        };
        let whom = member.public().to_vec();
        let all: Vec<(&str, Change)> = vec![
            ("1: a role", rights(Ch(one), Whose(role), false)),
            ("1: everyone", rights(Ch(one), Whose(0), false)),
            ("2: a role", rights(Ch(two), Whose(role), true)),
            ("2: a member", rights(Ch(two), Whom(whom.clone()), true)),
            ("a: everyone", rights(Cat(a), Whose(0), true)),
            ("b: everyone", rights(Cat(b), Whose(0), true)),
            ("1 follows none", edit(one, None, Some(false))),
            ("3 follows", edit(three, None, Some(true))),
            ("1 into b", edit(one, Some(b), None)),
            ("2 into none", edit(two, Some(0), None)),
            (
                "new in a",
                Change::CreateChannel(pb::CreateChannel {
                    name: "new".into(),
                    kind: pb::ChannelKind::Text.into(),
                    category: a,
                    ..Default::default()
                }),
            ),
            (
                "1 deleted",
                Change::DeleteChannel(pb::DeleteChannel { channel: one }),
            ),
            (
                "a deleted",
                Change::DeleteCategory(pb::DeleteCategory { category: a }),
            ),
            ("the role", permits(role, Permissions::VIEW_CHANNEL)),
            ("everyone", permits(0, Permissions::NONE)),
            (
                "a member's roles",
                Change::SetMemberRoles(pb::SetMemberRoles {
                    member: whom,
                    roles: vec![role],
                }),
            ),
            (
                "the role deleted",
                Change::DeleteRole(pb::DeleteRole { role }),
            ),
        ];
        // Each with those after it in the list that it meets.
        let meets: [(&str, &[&str]); 17] = [
            (
                "1: a role",
                &[
                    "1: everyone",
                    "a: everyone",
                    "b: everyone",
                    "1 follows none",
                    "1 into b",
                    "1 deleted",
                    "the role",
                    "a member's roles",
                    "the role deleted",
                ],
            ),
            (
                "1: everyone",
                &[
                    "a: everyone",
                    "b: everyone",
                    "1 follows none",
                    "1 into b",
                    "1 deleted",
                    "everyone",
                ],
            ),
            (
                "2: a role",
                &[
                    "2: a member",
                    "a: everyone",
                    "b: everyone",
                    "2 into none",
                    "the role",
                    "a member's roles",
                    "the role deleted",
                ],
            ),
            (
                "2: a member",
                &[
                    "a: everyone",
                    "b: everyone",
                    "2 into none",
                    "a member's roles",
                ],
            ),
            (
                "a: everyone",
                &[
                    "1 follows none",
                    "3 follows",
                    "1 into b",
                    "2 into none",
                    "new in a",
                    "a deleted",
                    "everyone",
                ],
            ),
            (
                "b: everyone",
                &[
                    "1 follows none",
                    "3 follows",
                    "1 into b",
                    "2 into none",
                    "everyone",
                ],
            ),
            ("1 follows none", &["1 into b", "1 deleted", "a deleted"]),
            ("3 follows", &["a deleted"]),
            ("1 into b", &["1 deleted", "a deleted"]),
            ("2 into none", &["a deleted"]),
            ("new in a", &["a deleted"]),
            ("1 deleted", &[]),
            ("a deleted", &[]),
            ("the role", &["a member's roles", "the role deleted"]),
            ("everyone", &[]),
            ("a member's roles", &["the role deleted"]),
            ("the role deleted", &[]),
        ];
        // Who may do what in each channel, by its name, after both.
        let after = |first: &Change, then: &Change| {
            let mut c = r.log().clone();
            for change in [first, then] {
                let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
                let entry = sign_entry(&owner, next, head, r.e.now(), change.clone());
                c.check_new(&entry).ok()?;
                c.apply(&entry).ok()?;
            }
            let shown = c.channels.values().map(|ch| {
                let rights = c.overwrites_of(ch).clone();
                (ch.name.clone(), (ch.category, ch.synced, rights))
            });
            let shown: BTreeMap<_, _> = shown.collect();
            let roles = c.roles.iter().map(|(id, role)| (*id, role.permissions));
            let held = c.members.values().map(|m| m.roles.clone());
            let (roles, held): (Vec<_>, Vec<_>) = (roles.collect(), held.collect());
            Some((shown, roles, held))
        };
        let about = |c: &Change| things(c, &[]);
        let mut wrong = Vec::new();
        for (n, ((name, change), (row, with))) in all.iter().zip(meets).enumerate() {
            assert_eq!(*name, row);
            for (other, theirs) in &all[n + 1..] {
                let expected = with.contains(other);
                let matters = after(change, theirs) != after(theirs, change);
                assert!(expected || !matters, "{name} and {other}: the table");
                for (x, y) in [(change, theirs), (theirs, change)] {
                    if meet(about(x).as_ref(), about(y).as_ref()) != expected {
                        wrong.push((*name, *other, expected));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
        // Another setting of a channel has nothing to do with any of it.
        let slower = about(&slow(two, 9));
        assert!(!meet(slower.as_ref(), about(&all[4].1).as_ref()));
    }

    /// The channel set apart keeps the rights its category had: closing the
    /// category wouldn't close it any more.
    #[test]
    fn a_category_isn_t_closed_over_a_channel_set_apart_meanwhile() {
        use set_overwrite::{Subject, Target};
        let mut r = Read::owned();
        let (owner, general) = (r.owner_key(), r.channel);
        r.write(&owner, category("a"), None);
        let a = r.log().head_sequence;
        let into = Change::EditChannel(pb::EditChannel {
            channel: general,
            category: Some(a),
            synced_with_category: Some(true),
            ..Default::default()
        });
        r.write(&owner, into, None);
        let role = Change::CreateRole(pb::CreateRole {
            name: "crew".into(),
            ..Default::default()
        });
        r.write(&owner, role, None);
        let role = r.log().head_sequence;
        r.requests();
        let now = r.e.now_ms();
        let closed = rights(Target::Category(a), Subject::Role(0), true);
        assert!(r.e.change(closed, now));
        assert!(submitted(&mut r).is_some());
        r.e.disconnected();
        let apart = rights(Target::Channel(general), Subject::Role(role), false);
        r.write(&owner, apart, None);
        let (sent, told) = back(&mut r);
        assert_eq!(sent, None);
        assert!(told.is_some_and(|t| t.contains("your change to who may do what")));
    }

    #[test]
    fn a_change_too_old_by_the_servers_clock_is_signed_anew_once() {
        for refusals in [1, 2] {
            let (mut r, sent) = on_its_way(slow(Read::owned().channel, 5));
            r.e.set_time(r.e.now_ms() + 3 * 60_000);
            assert_eq!(back(&mut r), (Some(sent.clone()), None));
            let told = refused(&mut r, ErrorCode::Clock);
            assert_eq!(told, (vec![], vec![]));
            let anew = submitted(&mut r).expect("it goes once more");
            assert_eq!(open_change(&anew), open_change(&sent));
            assert_eq!(decode_entry(&anew).unwrap().created_at, r.e.now());
            if refusals == 1 {
                answered(&mut r, None);
            } else {
                r.e.set_time(r.e.now_ms() + 60_000);
                let (failed, _) = refused(&mut r, ErrorCode::Clock);
                assert_eq!(failed.len(), 1);
                assert_eq!(submitted(&mut r), None);
            }
            assert_eq!(r.e.changes_waiting(), 0);
        }
    }

    /// A server that shows the entry in the log and refuses it as well, in
    /// either order, gets no second one.
    #[test]
    fn a_change_refused_but_seen_in_the_log_is_not_made_twice() {
        for code in [ErrorCode::Clock, ErrorCode::EntryRefused] {
            let (mut r, sent) = on_its_way(category("plans"));
            assert_eq!(back(&mut r).0.as_ref(), Some(&sent));
            r.e.set_time(r.e.now_ms() + 60_000);
            r.e.take_entry(&sent);
            let (failed, lost) = refused(&mut r, code);
            assert_eq!((failed.len(), lost.len()), (1, 0), "{code:?}");
            assert_eq!(back(&mut r), (None, None), "{code:?}");
            assert_eq!(r.e.changes_waiting(), 0);
        }
        for code in [ErrorCode::Clock, ErrorCode::EntryRefused] {
            let (mut r, sent) = on_its_way(category("plans"));
            assert_eq!(back(&mut r).0.as_ref(), Some(&sent));
            r.e.set_time(r.e.now_ms() + 60_000);
            assert_eq!(refused(&mut r, code), (vec![], vec![]));
            if code == ErrorCode::Clock {
                assert!(submitted(&mut r).is_some_and(|anew| anew != sent));
                answered(&mut r, Some(ErrorCode::StaleHead));
            }
            r.e.take_entry(&sent);
            let (again, told) = back(&mut r);
            assert_eq!(again, None, "{code:?}");
            assert!(told.is_some_and(|t| t.contains("the new category")));
        }
    }

    #[test]
    fn a_change_that_relied_on_a_lost_one_is_not_made_and_deletions_go_on() {
        let mut r = Read::owned();
        let owner = r.owner_key();
        let (member, friend) = (SigningKey::generate(), SigningKey::generate());
        r.admit(&member);
        r.admit(&friend);
        r.requests();
        let (now, channel) = (r.e.now_ms(), r.channel);
        let let_in = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(set_overwrite::Target::Channel(channel)),
            subject: Some(set_overwrite::Subject::Member(friend.public().to_vec())),
            allow: Permissions::VIEW_CHANNEL.0,
            ..Default::default()
        });
        let banned = Change::Ban(pb::Ban {
            member: friend.public().to_vec(),
            ..Default::default()
        });
        let deletion = Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: 7u64.to_be_bytes().to_vec(),
        });
        let timeout = Change::Timeout(pb::Timeout {
            member: member.public().to_vec(),
            until: r.e.now() + 9_999,
            ..Default::default()
        });
        assert!(r.e.change(slow(channel, 5), now));
        assert!(r.e.change(let_in, now));
        // What takes something away relies on nothing.
        assert!(r.e.change(banned, now));
        assert!(r.e.change(timeout, now));
        assert!(r.e.change(deletion.clone(), now));
        assert!(submitted(&mut r).is_some());
        r.e.disconnected();
        r.write(&owner, slow(channel, 9), None);
        let (sent, told) = back(&mut r);
        let told = told.expect("two are lost");
        let all = "your change to a channel and your change to who may do what.";
        assert!(told.contains(all), "{told}");
        let sent = sent.and_then(|s| open_change(&s));
        assert!(matches!(sent, Some(Change::Ban(_))), "{sent:?}");
        r.e.disconnected();
        r.e.set_time(r.e.now_ms() + 8 * 3_600_000);
        let (sent, told) = back(&mut r);
        assert_eq!(sent.and_then(|s| open_change(&s)), Some(deletion));
        assert!(told.is_some_and(|t| t.contains("a member's timeout")));
    }
}
