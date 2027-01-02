//! Who stands behind a member key: every text of a member carries their
//! profile (moose-core `member`), so whoever opens any of them knows who they
//! are. The log binds each member key to one identity by a commitment, which
//! the profile opens. A change of keys brings a new member key; where one
//! stayed, a further identity counts only where the one before, by its recovery
//! key, signed for it. Any other that a text names isn't taken for the member:
//! somebody else may be using their key.
//!
//! - A name is certain only by a binding that counts now and a profile that
//!   opens it, or because this app held it as certain before. Nothing else makes
//!   it so: no failover, no time gone by, and not that it was the first seen.
//! - That somebody else was seen under a key is a lasting fact about that key,
//!   wherever its member is. It is saved and never taken back; a new key begins
//!   clean. Whom signed changes of keys show to be the same person never was
//!   somebody else.
//! - After a failover without the binding, what was held before stays, and all
//!   else is as unconfirmed or as doubted as it was.
//!
//! A member who joined before 0.18 is bound by an entry their app writes by
//! itself: within ten minutes, or, where they appear offline, as they write what
//! every member can see. Until then their name isn't confirmed for whoever sees
//! them first.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::keys::PublicKey;
use moose_core::member::{self, Profile};
use moose_core::names;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::called::Called;
use super::{Around, Names, ToSubmit};
use crate::out::Out;
use crate::random_below;
use crate::{Id, Keep, Queued, decode_entry, entry_hash};

/// Within this of signing in, each at another time, as everybody's app is new
/// at once after an update. Any entry the member writes meanwhile does it too.
const BIND_WITHIN_MS: u64 = 600_000;
/// The same at a server that took over: what was lost with the one before may
/// have bound the key, and whoever holds it could bind it first.
const BIND_AGAIN_WITHIN_MS: u64 = 5_000;
/// For how long after they wrote a member who appears offline is there for all to
/// see, so that binding their key shows nothing more.
const THERE_MS: u64 = 60_000;
/// After a refusal, doubled with each up to a day.
const BIND_AGAIN_MS: u64 = 3_600_000;
const DAY_MS: u64 = 86_400_000;
/// How many others seen under one key are kept to be asked about: past that
/// only that there were more.
const OTHERS_KEPT: usize = 4;
/// How many bindings of one key are kept that failovers lost.
const LOST_KEPT: usize = 4;

/// What the log bound a member key to.
pub(crate) type Commitment = [u8; 32];

/// Who stands behind one member key.
pub(crate) struct Behind {
    /// The profile as it was signed, for the saved state.
    plain: Vec<u8>,
    profile: Profile,
    /// This app held it as certain: the key was bound to it once, or it is from
    /// before 0.18.
    held: bool,
    /// A text without a salt named them that was written after the key was
    /// bound, which no app of the member's does.
    late: bool,
    /// Those who counted before, each of whom signed for the one after them.
    before: Vec<PublicKey>,
    /// Others that texts named, encoded, the last one last: each somebody else
    /// unless signed changes of keys show otherwise.
    others: Vec<(Vec<u8>, Profile)>,
    /// There were more of them than are kept.
    more: bool,
    /// The doubt arose since this app started, so it may yet be settled: not
    /// saved.
    fresh: bool,
}

/// How far it is known that a profile is the member's.
#[derive(Clone, Copy, PartialEq)]
enum Stands {
    /// The log says so.
    Bound,
    /// This app held it as certain before, and the log says nothing against it.
    Held,
    /// Nothing says so, and nothing speaks against it.
    Unconfirmed,
    /// It may be somebody else's.
    Not,
}

/// Why it isn't certain who a member is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsure {
    /// Their log moved them to this key and nothing read since says who has
    /// it: they are named as whoever had the one before.
    Unread,
    /// Something under their key named somebody else, who may be using it.
    Doubted,
    /// Nothing shows yet that the name is theirs ([`Engine::unconfirmed`]).
    Unconfirmed,
}

impl Unsure {
    /// What stands beside their name.
    pub fn words(self) -> &'static str {
        match self {
            Self::Unread => "keys changed",
            Self::Doubted => "may be someone else",
            Self::Unconfirmed => "not confirmed yet",
        }
    }
}

/// Something this member wrote while they appeared offline, or before it was known
/// whether they do.
#[derive(Clone, Copy)]
pub(crate) struct Wrote {
    at: u64,
    channel: Id,
    /// The log's newest entry then.
    sequence: u64,
    /// It is still to be looked at, once it is known whether they do.
    waits: bool,
}

/// What a message shows of when it was written: the server's time for it, and
/// the newest log entry its sender signed that they had.
pub(crate) struct Written<'a> {
    pub server_time: u64,
    pub head: Option<&'a Signed>,
}

/// How far a sender's clock, and with it an entry's time, may be from the
/// server's (seconds).
const CLOCKS_DIFFER: u64 = 300;

/// What a member key's commitment says of an identity.
#[derive(Clone, Copy, PartialEq)]
enum Bound {
    /// Nothing binds the key yet.
    Free,
    /// It is the one bound, or follows from it by signed changes.
    Theirs,
    /// It brought no salt, as before 0.18.
    Untold,
    /// It is another.
    Not,
}

impl Behind {
    fn bound(&self, member: &PublicKey, by: Option<&Commitment>) -> Bound {
        bound(&self.profile, &self.before, member, by)
    }

    /// `lost`: what the log bound the key to before failovers undid it.
    fn stands(&self, member: &PublicKey, by: Option<&Commitment>, lost: &[Commitment]) -> Stands {
        match self.bound(member, by) {
            Bound::Theirs => Stands::Bound,
            Bound::Not => Stands::Not,
            Bound::Free | Bound::Untold if self.held => Stands::Held,
            _ if self.late || self.another(member, lost) => Stands::Not,
            _ => Stands::Unconfirmed,
        }
    }

    /// Whether anything named somebody else under the key.
    fn another(&self, member: &PublicKey, lost: &[Commitment]) -> bool {
        let not = |by| self.bound(member, Some(by)) == Bound::Not;
        self.more || !self.others.is_empty() || lost.iter().any(not)
    }

    fn add_other(&mut self, plain: Vec<u8>, profile: Profile) {
        self.others.push((plain, profile));
        if self.others.len() > OTHERS_KEPT {
            self.others.remove(0);
            self.more = true;
        }
    }

    /// Another profile takes the place of the one that stood here, who is one of
    /// the others now.
    fn replace(&mut self, plain: Vec<u8>, profile: Profile) {
        let plain = std::mem::replace(&mut self.plain, plain);
        let before = std::mem::replace(&mut self.profile, profile);
        self.before = Vec::new();
        self.late = false;
        self.add_other(plain, before);
    }
}

fn bound(
    who: &Profile,
    before: &[PublicKey],
    member: &PublicKey,
    by: Option<&Commitment>,
) -> Bound {
    match (by, &who.salt) {
        (None, _) => Bound::Free,
        (Some(_), None) => Bound::Untold,
        (Some(by), Some(salt)) => {
            let mut theirs = before.iter().chain([&who.identity_key]);
            if theirs.any(|who| member::commitment(salt, member, who) == *by) {
                Bound::Theirs
            } else {
                Bound::Not
            }
        }
    }
}

impl Names {
    /// Sets this member's own profile, which every text of theirs carries;
    /// empty sends none (a member under its identity key).
    pub(crate) fn set_member_profile(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        offline: Option<bool>,
        profile: Vec<u8>,
    ) {
        if self.own_profile != profile {
            self.own_profile = profile.clone();
            // Shown for this member here too, as others see it.
            self.keep_profile(around, out, &profile, false);
            self.plan_binding(around, offline);
        }
    }

    /// The identities this member had before, where their member key stayed as
    /// they changed their keys: one that the log binds it to is no one else's.
    pub(crate) fn set_own_former(&mut self, me: PublicKey, out: &mut Out, former: Vec<PublicKey>) {
        self.own_former = former;
        let former = &self.own_former;
        if let Some(b) = self.behind.get_mut(&me) {
            let seen = b.others.len();
            b.others.retain(|(_, o)| !former.contains(&o.identity_key));
            if b.others.len() != seen {
                self.behind_changed(out);
            }
        }
    }

    /// Whether somebody else may be using this member's own key: the log binds
    /// it to an identity that was never theirs, or a text under it named one.
    pub(crate) fn own_key_taken(&self, around: &Around<'_>) -> bool {
        let me = around.me();
        let here = around.session.member() && around.community().is_some();
        let own = member::open_profile(&self.own_profile, &me).ok();
        let Some((own, salt)) = own
            .filter(|_| here)
            .and_then(|o| Some((o.clone(), o.salt?)))
        else {
            return false;
        };
        let was_mine = |by: &Commitment| {
            let mut all = self.own_former.iter().chain([&own.identity_key]);
            all.any(|who| member::commitment(&salt, &me, who) == *by)
        };
        let mut bound = self
            .bound_by(around, &me)
            .into_iter()
            .chain(self.lost_by(&me));
        let seen = self.behind.get(&me);
        !bound.all(was_mine) || seen.is_some_and(|b| b.more || !b.others.is_empty())
    }

    fn bound_by<'a>(&self, around: &Around<'a>, member: &PublicKey) -> Option<&'a Commitment> {
        around.community()?.bound.get(member)
    }

    fn lost_by(&self, member: &PublicKey) -> &[Commitment] {
        self.lost_bindings.get(member).map_or(&[], Vec::as_slice)
    }

    fn stands(&self, around: &Around<'_>, member: &PublicKey, b: &Behind) -> Stands {
        b.stands(member, self.bound_by(around, member), self.lost_by(member))
    }

    /// Whether `profile` is the one this device sends. Who its member is needs
    /// no proof here.
    fn is_own(&self, around: &Around<'_>, member: &PublicKey, profile: &Profile) -> bool {
        *member == around.me()
            && member::open_profile(&self.own_profile, member)
                .is_ok_and(|own| own.identity_key == profile.identity_key)
    }

    /// Whether `member` is this one, shown as their own device has them:
    /// nothing changes who that is.
    fn shows_own(&self, around: &Around<'_>, member: &PublicKey) -> bool {
        let shown = self.behind.get(member);
        shown.is_some_and(|b| self.is_own(around, member, &b.profile))
    }

    /// Who stands behind `member`, as the texts this device opened show it:
    /// nobody where that isn't known or not certain.
    pub(crate) fn member_profile(
        &self,
        around: &Around<'_>,
        member: &PublicKey,
    ) -> Option<&Profile> {
        let b = self.behind.get(member)?;
        let certain = match self.stands(around, member, b) {
            Stands::Bound => true,
            Stands::Held => !b.another(member, self.lost_by(member)),
            Stands::Unconfirmed | Stands::Not => false,
        };
        (certain || self.is_own(around, member, &b.profile)).then_some(&b.profile)
    }

    /// The name of whoever stands behind `member`, as far as one was seen who
    /// may be them.
    pub(crate) fn name_behind(&self, around: &Around<'_>, member: &PublicKey) -> Option<&str> {
        let b = self.behind.get(member)?;
        let may_be = self.stands(around, member, b) != Stands::Not;
        (may_be || self.is_own(around, member, &b.profile)).then_some(&b.profile.display_name)
    }

    /// Whether anything named somebody else as `member`, who may be using their
    /// key.
    pub(crate) fn doubted(&self, around: &Around<'_>, member: &PublicKey) -> bool {
        self.behind.get(member).is_some_and(|b| {
            let not = self.stands(around, member, b) == Stands::Not;
            (not || b.another(member, self.lost_by(member)))
                && !self.is_own(around, member, &b.profile)
        })
    }

    /// Whether nothing shows that the name of `member` is theirs, and nothing
    /// contradicts it: their key isn't bound, or all that was read of them is from
    /// before it was. With the server's help, whoever holds their key could have
    /// put it there.
    pub(crate) fn unconfirmed(&self, around: &Around<'_>, member: &PublicKey) -> bool {
        self.behind.get(member).is_some_and(|b| {
            self.stands(around, member, b) == Stands::Unconfirmed
                && !self.is_own(around, member, &b.profile)
        })
    }

    /// What the texts that this device read say `member` is called, and how far
    /// that is known: of `called` what isn't the log's.
    pub(crate) fn called_behind(&self, around: &Around<'_>, member: &PublicKey) -> Called {
        let owned = |name: Option<&str>| name.map(str::to_owned);
        let doubted = self.doubted(around, member);
        let unsure = match () {
            () if doubted => Some(Unsure::Doubted),
            () if self.unconfirmed(around, member) => Some(Unsure::Unconfirmed),
            () => None,
        };
        let name = self.name_behind(around, member);
        if name.is_some() || doubted {
            return Called {
                name: owned(name),
                unsure,
            };
        }
        let name = owned(self.stood_before(around, member));
        let unsure = name.as_ref().map(|_| Unsure::Unread);
        Called { name, unsure }
    }

    /// The name of whoever stood behind the last key that `member` had before
    /// the one it has, where this device knows it.
    fn stood_before(&self, around: &Around<'_>, member: &PublicKey) -> Option<&str> {
        let member = around.community()?.members.get(member)?;
        let keys = member.identity.key_history().into_iter().rev();
        keys.skip_while(|key| *key == member.identity.current_key())
            .find_map(|key| self.name_behind(around, &key))
    }

    /// Whether a message was written once the log had bound `member`'s key, as
    /// far as that shows. Its place in a log that lost to another says nothing.
    fn written_since(&self, around: &Around<'_>, member: &PublicKey, written: &Written) -> bool {
        let at = around.community().and_then(|c| c.bound_at.get(member));
        let Some(at) = at else {
            return false;
        };
        let after = |head: &Signed| {
            let sequence = decode_entry(head).map_or(0, |e| e.sequence);
            let ours = usize::try_from(sequence)
                .ok()
                .and_then(|n| around.log().get(n));
            sequence >= at.sequence && ours.is_some_and(|o| entry_hash(o) == entry_hash(head))
        };
        !at.was_here
            || written.server_time > at.time.saturating_add(CLOCKS_DIFFER)
            || written.head.is_some_and(after)
    }

    /// The one who counts as `member` and the others that texts named, whom
    /// signed changes of keys may show to be one person.
    pub(crate) fn both_behind(
        &self,
        around: &Around<'_>,
        member: &PublicKey,
    ) -> Option<(&Profile, Vec<&Profile>)> {
        let b = self.behind.get(member)?;
        let not = b.bound(member, self.bound_by(around, member)) == Bound::Not;
        let others: Vec<_> = b.others.iter().map(|(_, other)| other).collect();
        (!not && !others.is_empty() && self.doubted(around, member)).then_some((&b.profile, others))
    }

    /// Whether the doubt about `member` arose since this app started.
    pub(crate) fn doubted_lately(&self, member: &PublicKey) -> bool {
        self.behind.get(member).is_some_and(|b| b.fresh)
    }

    /// Those who stood behind `member` before the one who does.
    pub(crate) fn former_behind(&self, member: &PublicKey) -> &[PublicKey] {
        self.behind.get(member).map_or(&[], |b| &b.before)
    }

    /// Signed changes of keys lead between `held`, who counted as that was asked,
    /// and one of the others of `both_behind`: `other` is the same person, by the
    /// `newer` key of the two or by one they had before. False where that isn't
    /// asked any more, as where another counts since: which of those two is the
    /// newer one is a question of its own.
    pub(crate) fn settle_behind(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        member: &PublicKey,
        held: &PublicKey,
        other: &PublicKey,
        newer: bool,
    ) -> bool {
        let both = self.both_behind(around, member);
        if both.is_none_or(|(counts, _)| counts.identity_key != *held) {
            return false;
        }
        let Some(b) = self.behind.get_mut(member) else {
            return false;
        };
        let at = b.others.iter().position(|(_, o)| o.identity_key == *other);
        let Some((plain, profile)) = at.map(|at| b.others.remove(at)) else {
            return false;
        };
        if newer {
            b.before.push(b.profile.identity_key);
            (b.plain, b.profile, b.late) = (plain, profile, false);
        } else {
            b.before.insert(0, profile.identity_key);
        }
        self.behind_changed(out);
        true
    }

    fn behind_changed(&mut self, out: &mut Out) {
        self.names_moved = true;
        out.keep(Keep::State);
    }

    /// The profile a text from `member` carried, or, `sealed`, as one from
    /// before 0.18 has it.
    pub(crate) fn offer_profile(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        member: &PublicKey,
        plain: &[u8],
        sealed: &[u8],
        written: &Written,
    ) {
        if self.is_identity(around, member) {
            // The log says who they are, and no text anything else.
            return;
        }
        // From 0.18 on every app puts its salt there.
        let late = !plain.is_empty() || self.written_since(around, member, written);
        let opened;
        let plain = match (plain, sealed) {
            ([], []) => return,
            ([], sealed) => match self.names_keys.open(names::Field::Profile, sealed) {
                Some(plain) => {
                    opened = plain;
                    &opened
                }
                None => return,
            },
            _ => plain,
        };
        // As nearly every text says.
        let same = self.behind.get(member).is_some_and(|b| {
            let mut others = b.others.iter();
            (b.plain == plain && (b.late || !late)) || others.any(|(other, _)| other == plain)
        });
        if !same && member::open_profile(plain, member).is_ok() {
            self.keep_profile(around, out, plain, late);
        }
    }

    /// Keeps a profile; one that doesn't check is dropped. `late`: it was written
    /// after the key was bound, which counts against one without a salt.
    fn keep_profile(&mut self, around: &Around<'_>, out: &mut Out, plain: &[u8], late: bool) {
        let Ok((member, profile)) = member::read_profile(plain) else {
            return;
        };
        let by = self.bound_by(around, &member).copied();
        let own = self.is_own(around, &member, &profile);
        let mine = self.shows_own(around, &member);
        let doubted = self.doubted(around, &member);
        let is = bound(&profile, &[], &member, by.as_ref());
        let late = late && is == Bound::Untold;
        let plain = plain.to_vec();
        let Some(b) = self.behind.get_mut(&member) else {
            let behind = Behind {
                plain,
                profile,
                held: own || is == Bound::Theirs,
                late,
                before: Vec::new(),
                others: Vec::new(),
                more: false,
                // Whatever doubt there is about one first seen now.
                fresh: true,
            };
            self.behind.insert(member, behind);
            return self.behind_changed(out);
        };
        let was = b.bound(&member, by.as_ref());
        if b.profile.identity_key == profile.identity_key {
            // The salt comes with the first text its app of 0.18 wrote.
            let told = profile.salt.is_some() && b.profile.salt.is_none();
            let lacks = profile.salt.is_none() && b.profile.salt.is_some();
            let news = late && !b.late && !lacks;
            b.late |= news;
            if lacks || (!told && profile.version <= b.profile.version) {
                if news {
                    self.behind_changed(out);
                }
                return;
            }
            (b.plain, b.profile) = (plain, profile);
            b.held |= is == Bound::Theirs;
        } else if own {
            b.replace(plain, profile);
            b.held = true;
            // Theirs too. A text from before 0.18 may be of an identity they had
            // then, which nothing here remembers.
            let (me, former) = (b.profile.identity_key, &self.own_former);
            b.others.retain(|(_, o)| {
                o.salt.is_some() && o.identity_key != me && !former.contains(&o.identity_key)
            });
        } else if b.before.contains(&profile.identity_key) {
            // What they wrote before they changed their keys.
            return;
        } else if mine
            && (profile.salt.is_none() || self.own_former.contains(&profile.identity_key))
        {
            // The same of this member's own.
            return;
        } else if is == Bound::Theirs && was != Bound::Theirs && !mine {
            b.others
                .retain(|(_, o)| o.identity_key != profile.identity_key);
            b.replace(plain, profile);
            b.held = true;
        } else {
            let mut others = b.others.iter_mut();
            match others.find(|(_, o)| o.identity_key == profile.identity_key) {
                Some((_, o)) if o.version >= profile.version => return,
                Some(other) => *other = (plain, profile),
                None => b.add_other(plain, profile),
            }
        }
        b.fresh |= !doubted;
        self.behind_changed(out);
    }

    /// The log binds `member` since: what was seen before counts by that.
    pub(crate) fn bound_now(&mut self, around: &Around<'_>, out: &mut Out, member: &PublicKey) {
        let by = self.bound_by(around, member).copied();
        if let Some(lost) = self.lost_bindings.get_mut(member) {
            // It has that one again.
            lost.retain(|lost| Some(lost) != by.as_ref());
            if lost.is_empty() {
                self.lost_bindings.remove(member);
            }
            self.behind_changed(out);
        }
        let (mine, doubted) = (self.shows_own(around, member), self.doubted(around, member));
        let Some(b) = self.behind.get_mut(member).filter(|_| !mine) else {
            return;
        };
        if b.bound(member, by.as_ref()) == Bound::Theirs {
            b.held = true;
        } else if let Some(at) = b
            .others
            .iter()
            .position(|(_, other)| bound(other, &[], member, by.as_ref()) == Bound::Theirs)
        {
            let (plain, other) = b.others.remove(at);
            b.replace(plain, other);
            b.held = true;
            b.fresh |= !doubted;
        } else {
            return;
        }
        self.behind_changed(out);
    }

    /// The same for everybody, where another log took the place of the one that
    /// bound `before`: what that one bound otherwise was seen all the same.
    pub(crate) fn all_bound_now(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        before: &BTreeMap<PublicKey, Commitment>,
    ) {
        for (member, by) in before {
            if self.bound_by(around, member) == Some(by) {
                continue;
            }
            let lost = self.lost_bindings.entry(*member).or_default();
            if !lost.contains(by) {
                lost.push(*by);
                lost.truncate(LOST_KEPT);
            }
        }
        let members: BTreeSet<_> = self.behind.keys().chain(before.keys()).copied().collect();
        for member in members {
            self.bound_now(around, out, &member);
        }
    }

    /// What binds this member's key to who they are, where nothing in the log
    /// does yet: for any entry they write.
    pub(crate) fn own_commitment(&self, around: &Around<'_>) -> Vec<u8> {
        let me = around.me();
        if self.bound_by(around, &me).is_some() {
            return Vec::new();
        }
        let own = member::open_profile(&self.own_profile, &me).ok();
        own.and_then(|own| {
            let salt = own.salt?;
            Some(member::commitment(&salt, &me, &own.identity_key).to_vec())
        })
        .unwrap_or_default()
    }

    /// The server has a text or a reaction of this member's in `channel`. Where
    /// every member can see it, they are there for all to see now, also where they
    /// appear offline, whose key nothing else would bind.
    pub(crate) fn wrote(
        &mut self,
        around: &Around<'_>,
        offline: Option<bool>,
        channel: Id,
        text: &Queued,
    ) {
        use pb::content::Kind;
        let by_itself = text.quiet || text.relay.is_some() || !text.deletes.is_empty();
        let shows = match &text.content.kind {
            Some(Kind::Text(_)) => true,
            Some(Kind::Reaction(r)) => !r.remove,
            Some(Kind::PollVote(v)) => !v.choices.is_empty(),
            _ => false,
        };
        if by_itself || !shows || offline == Some(false) {
            return;
        }
        let wrote = Wrote {
            at: around.clock.now_ms,
            channel,
            sequence: around.community().map_or(0, |c| c.head_sequence),
            waits: true,
        };
        // One that not everybody sees takes nothing from one before it.
        if self.all_see(around, &wrote) && !self.own_commitment(around).is_empty() {
            self.wrote = Some(wrote);
            self.look_at_wrote(around, offline);
        }
    }

    /// It is known by now whether this member appears offline. If not, their app
    /// keeps to the time it drew, so that nothing hangs on what they write.
    fn look_at_wrote(&mut self, around: &Around<'_>, offline: Option<bool>) {
        let Some(wrote) = self.wrote.as_mut().filter(|w| w.waits) else {
            return;
        };
        match offline {
            None => {}
            Some(false) => self.wrote = None,
            Some(true) => {
                wrote.waits = false;
                self.plan_binding(around, offline);
            }
        }
    }

    /// Whether every member can see what was written: whoever can't would learn
    /// from the log that its author is there. So would one who came since.
    fn all_see(&self, around: &Around<'_>, wrote: &Wrote) -> bool {
        around.community().is_some_and(|c| {
            let came_since = |m: &moose_core::community::Member| m.joined_sequence > wrote.sequence;
            !c.members.values().any(came_since)
                && c.channel_viewers(wrote.channel).len() == c.members.len()
        })
    }

    /// Whether this member appears offline and is there for all to see even so.
    fn just_wrote(&self, around: &Around<'_>, offline: Option<bool>) -> bool {
        offline == Some(true)
            && self.wrote.is_some_and(|wrote| {
                around.clock.now_ms < wrote.at.saturating_add(THERE_MS)
                    && self.all_see(around, &wrote)
            })
    }

    /// Whether an entry of its own is to bind this member's key. Not where they
    /// appear offline and didn't just write what all can see: it would show they
    /// aren't.
    pub(crate) fn may_bind(
        &self,
        around: &Around<'_>,
        log_differs: bool,
        offline: Option<bool>,
    ) -> bool {
        around.session.signed_in()
            && around.session.member()
            && around.community().is_some()
            && !around.session.is_reading()
            && !log_differs
            && (offline == Some(false) || self.just_wrote(around, offline))
            && !self.own_commitment(around).is_empty()
    }

    /// Draws when, once for each connection; soon where another server took
    /// over, whose log may lack what bound the key at the one before, and where
    /// somebody who appears offline wrote what all can see. After a refusal it
    /// waits as long as that takes.
    pub(crate) fn plan_binding(&mut self, around: &Around<'_>, offline: Option<bool>) {
        let binds = around.session.member()
            && around.community().is_some()
            && !self.own_commitment(around).is_empty();
        let now_ms = around.clock.now_ms;
        let anew = around
            .community()
            .is_some_and(|c| c.failover_base.is_some())
            && self.binds_refused == 0;
        self.bind_at = match self.bind_at {
            _ if !binds => None,
            Some(at) if at > now_ms + BIND_WITHIN_MS => Some(at),
            planned if anew || self.just_wrote(around, offline) => {
                let soon = now_ms + random_below(BIND_AGAIN_WITHIN_MS);
                Some(planned.map_or(soon, |at| at.min(soon)))
            }
            None => Some(now_ms + random_below(BIND_WITHIN_MS)),
            planned => planned,
        };
    }

    /// `undecided_until`: when it stops being waited for whether this member
    /// appears offline.
    pub(crate) fn binding_wakeup(
        &self,
        around: &Around<'_>,
        out: &Out,
        undecided_until: Option<u64>,
    ) -> Option<u64> {
        // What is under way may do it as well.
        let waits = out.requests.submitting() || !out.requests.changes().is_empty();
        let wrote = self.wrote.filter(|wrote| wrote.waits);
        let known = wrote.map(|_| undecided_until.unwrap_or(around.clock.now_ms));
        { self.bind_at.into_iter().chain(known) }
            .min()
            .filter(|_| !waits && around.session.signed_in())
    }

    /// Binds this member's key, if it is time: the change is queued.
    pub(crate) fn binding_tick(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        undecided_until: Option<u64>,
        log_differs: bool,
        offline: Option<bool>,
    ) -> ToSubmit {
        if !self
            .binding_wakeup(around, out, undecided_until)
            .is_some_and(|at| around.clock.now_ms >= at)
        {
            return ToSubmit::Nothing;
        }
        self.look_at_wrote(around, offline);
        let now_ms = around.clock.now_ms;
        if self.bind_at.is_none_or(|at| now_ms < at) {
            return ToSubmit::Nothing;
        }
        self.bind_at = None;
        if self.may_bind(around, log_differs, offline) {
            out.requests
                .changes_mut()
                .push_back(Change::BindIdentity(pb::BindIdentity {}).into());
            return ToSubmit::Change;
        } else if offline == Some(false) || self.just_wrote(around, offline) {
            self.plan_binding(around, offline);
        } else {
            // They may appear offline for long: it isn't looked at again every few
            // seconds, also where another server took over.
            self.bind_at = Some(now_ms + random_below(BIND_WITHIN_MS));
        }
        ToSubmit::Nothing
    }

    /// The server refused the entry that was to bind this member's key. Nobody
    /// asked for it, so nobody is told.
    pub(crate) fn binding_refused(&mut self, now_ms: u64) {
        let wait = BIND_AGAIN_MS << self.binds_refused.min(5);
        self.binds_refused += 1;
        self.bind_at = Some(now_ms + wait.min(DAY_MS) + random_below(BIND_WITHIN_MS));
    }

    /// The connection ended: one on its way, or its answer, may be lost with
    /// it. The next draws anew where the log still binds nothing.
    pub(crate) fn binding_disconnected(out: &mut Out) {
        out.requests
            .changes_mut()
            .retain(|asked| !only_binds(&asked.change));
    }

    /// For the saved state: the profiles, and what else is known of the member
    /// keys that they don't say.
    pub(crate) fn saved_behind(&self) -> (Vec<Vec<u8>>, Vec<pb::BehindKey>) {
        let profiles = self.behind.values().map(|b| b.plain.clone());
        let members: BTreeSet<_> = self
            .behind
            .keys()
            .chain(self.lost_bindings.keys())
            .collect();
        let more = members.into_iter().filter_map(|member| {
            let lost = self.lost_by(member).iter().map(|by| by.to_vec()).collect();
            let more = pb::BehindKey {
                member_key: member.to_vec(),
                lost,
                ..Default::default()
            };
            let Some(b) = self.behind.get(member) else {
                return Some(more);
            };
            let more = pb::BehindKey {
                uncounted: !b.held,
                before: b.before.iter().map(|key| key.to_vec()).collect(),
                others: b.others.iter().map(|(other, _)| other.clone()).collect(),
                late: b.late,
                more: b.more,
                ..more
            };
            let plain = pb::BehindKey {
                member_key: member.to_vec(),
                ..Default::default()
            };
            (more != plain).then_some(more)
        });
        (profiles.collect(), more.collect())
    }

    /// Takes back what `saved_behind` gave. A state of 0.17.2 has the profiles
    /// alone, one for each key, each of which counts.
    pub(crate) fn restore_behind(&mut self, profiles: &[Vec<u8>], more: &[pb::BehindKey]) {
        for plain in profiles {
            let Ok((member, profile)) = member::read_profile(plain) else {
                continue;
            };
            let behind = Behind {
                plain: plain.clone(),
                profile,
                held: true,
                late: false,
                before: Vec::new(),
                others: Vec::new(),
                more: false,
                fresh: false,
            };
            self.behind.insert(member, behind);
        }
        for more in more {
            let Ok(member) = PublicKey::from_bytes(&more.member_key) else {
                continue;
            };
            let lost = more.lost.iter().filter_map(|by| by[..].try_into().ok());
            let lost: Vec<Commitment> = lost.take(LOST_KEPT).collect();
            if !lost.is_empty() {
                self.lost_bindings.insert(member, lost);
            }
            let Some(b) = self.behind.get_mut(&member) else {
                continue;
            };
            (b.held, b.late, b.more) = (!more.uncounted, more.late, more.more);
            let before = more.before.iter();
            b.before = before
                .filter_map(|key| PublicKey::from_bytes(key).ok())
                .collect();
            let others = more.others.iter().take(OTHERS_KEPT);
            b.others = others
                .filter_map(|other| Some((other.clone(), member::read_profile(other).ok()?.1)))
                .collect();
        }
    }
}

/// Whether `change` is there to bind its author's key and for nothing else.
pub(crate) fn only_binds(change: &Change) -> bool {
    matches!(change, Change::BindIdentity(_))
}

#[cfg(test)]
pub(crate) mod tests;
