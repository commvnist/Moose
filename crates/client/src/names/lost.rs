//! Names whose key this device was never given. The key a community's names
//! are sealed with comes from the identity that named it, so someone who
//! made one and changed their keys may hold none, and only a message from
//! someone who holds it brings it back. Whoever manages the community may
//! name a new key on top of none, and write the names again under it:
//!
//! - by any change that writes a name, where nobody is left who could hold
//!   the older one and send it ([`crate::Engine::names_lost`]);
//! - by saying so, whoever else is there ([`crate::Engine::change_anew`]).
//!
//! Any other member who may change their own name may do so too, once
//! three days went by in which no message brought a key
//! ([`crate::Engine::name_anew`]): so a group whose key nobody holds, or a
//! conversation of two, gets its names back. The entry writes that member's
//! name again, and everyone is shown who named the key ([`crate::Engine::named_anew`]).
//!
//! The first is taken as sure only where the log, which its members signed,
//! has this account as its only member, with this device alone, and each
//! text channel's group, as far as the server has ordered it, holds this
//! device alone. Both wait for what is still on its way: entries, and the
//! channels' newest messages, since keys travel in messages alone. A server
//! that keeps an entry back from this device can't have one signed here
//! stand beside it. If the older key turns up after all, whoever holds both
//! joins them ([`crate::names::leaving`]).
//!
//! A member may name a key and tell nobody. The log's newest is then one no
//! device ever gets, and after a while each goes on as if it weren't there:
//! `newest_never_came`.

use moose_core::chain::AccountState;
use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_core::names::{self, KeyId, NamesKeys};
use moose_core::permissions::Permissions;
use moose_proto::v1 as pb;
use moose_proto::v1::community_entry::Change;

use super::telling::TELL_EVERY_MS;
use super::{Around, Names, Standing, ToSubmit};
use crate::out::Out;
use crate::random_below;
use crate::{CarriedNamesKeys, Id, Keep};

/// How long a member who manages nothing waits for a message from someone
/// who can read the names: over a weekend. Naming anew takes nothing from
/// anyone who can: the next app that holds both keys joins them.
const NAMED_ANEW_AFTER_MS: u64 = 3 * 24 * 60 * 60 * 1000;
/// How long a key that somebody names at the end of that time has to come:
/// whoever named it is online and tells it at once.
const NAMED_LATE_COMES_MS: u64 = 60 * 60 * 1000;

/// How long the newest names key has to come by itself, with the welcome into
/// a channel or a message there, before it is asked for; after each time
/// nobody told it, that many times longer, [`NAMES_ASKS`] times a connection.
const NAMES_ASK_AFTER_MS: u64 = 10_000;
const NAMES_ASK_LONGER: u64 = 30;
const NAMES_ASKS: u32 = 3;
/// A newer key is told some time after it was named ([`TELL_EVERY_MS`]), and
/// told on by others where a group couldn't take it yet: until then who
/// holds older ones asks nobody.
const NAMES_TOLD_MS: u64 = TELL_EVERY_MS + 2 * 60 * 1000;
/// All who lack a key notice it at once. They ask at some moment within this
/// time, the shorter one where they can read no name at all or joined after
/// the key was named, and the first one's answer reaches the others.
const NAMES_ASK_APART_MS: (u64, u64) = (5_000, 5 * 60 * 1000);

/// How long the log's newest names key has to come where this device lacks
/// it: until then its entry is taken at its word about what it opens, and
/// what waits for it does.
pub(crate) const KEY_WAIT_MS: u64 = 10 * 60 * 1000;

/// For how long a member whose key never came in that time is taken for one
/// who tells nobody theirs. They may have lost it with their only device,
/// which costs them little: nobody waits for their next one.
const KEPT_KEY_COUNTS_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// The log's newest names key where this device lacks it.
pub(crate) struct Missing {
    id: KeyId,
    /// Since when (ms).
    since: u64,
}

impl Missing {
    pub(crate) fn until(&self) -> u64 {
        self.since + KEY_WAIT_MS
    }
}

/// When this device asks for the newest names key, which it lacks.
pub(crate) struct NamesAsk {
    id: KeyId,
    /// It holds no other key of the names here.
    blank: bool,
    at: u64,
    /// How often it asked on this connection.
    asked: u32,
    /// Members whose requests put its own off, each of them once.
    heard: Vec<PublicKey>,
}

impl NamesAsk {
    pub(crate) fn wakeup(&self) -> Option<u64> {
        (self.asked < NAMES_ASKS).then_some(self.at)
    }

    /// It asked: the next time is much later.
    fn was_asked(&mut self, now: u64) {
        self.asked += 1;
        let longer = NAMES_ASK_LONGER.pow(self.asked);
        self.at = now + NAMES_ASK_AFTER_MS * longer + random_below(NAMES_ASK_APART_MS.1);
    }

    /// `member` asks just now: the answer has some minutes to come here too,
    /// and longer the more members asked for nothing, so that few of many
    /// ask. One member alone puts it off once.
    fn heard_asking(&mut self, member: PublicKey, now: u64) {
        if self.heard.contains(&member) {
            return;
        }
        self.heard.push(member);
        let longer = NAMES_ASK_LONGER * self.heard.len() as u64;
        let later = now + NAMES_ASK_AFTER_MS * longer + random_below(NAMES_ASK_APART_MS.1);
        self.at = self.at.max(later);
    }
}

/// When a device answers who asked for the newest names key, at the soonest and
/// at the latest (ms): `r` is a random number below `others`, how many more may
/// answer. A few of them do early however many they are, and most come too late
/// to need to.
const ANSWERS_MS: (u64, u64) = (1_000, 10_000);

fn answers_after(r: u64, others: u64) -> u64 {
    let (soonest, latest) = ANSWERS_MS;
    let share = (r as f64).ln_1p() / (others.max(2) as f64).ln();
    soonest + ((latest - soonest) as f64 * share) as u64
}

/// What is left to the engine after a refused naming.
#[must_use = "the log is to be read, or the next change sent"]
pub(crate) enum Refused {
    Fetch,
    SubmitNext,
}

const OR_ANEW: &str = "The names here can't be read on this device. A message from someone who can read them brings them back, or you can name everything anew.";
const NOT_YET: &str = "The names here can't be read on this device yet. Try again once it is connected and has read the newest messages.";
/// Said once such an entry was refused twice.
const NOT_NAMED: &str = "The names couldn't be named anew just now. Try again in a moment.";
const BY_MESSAGE: &str = "The names here can't be read on this device. A message from someone who can read them brings them back.";

impl Names {
    /// Whether names here can't be opened any more by anyone, and this
    /// person may write them again: true until this device holds every names
    /// key the log names, or someone else comes.
    pub(crate) fn names_lost(&self, around: &Around<'_>, standing: Standing) -> bool {
        let Some(c) = around.community() else {
            return false;
        };
        self.lacks_any(c) && Self::manages(around.me(), c) && Self::is_alone(around, c, standing)
    }

    /// Whether `change_anew` would name a new key: this device
    /// holds none that the log names, though it is in step and has read the
    /// newest messages, and its member manages the community. Someone else
    /// may hold one.
    pub(crate) fn may_name_anew(&self, around: &Around<'_>, standing: Standing) -> bool {
        let Some(c) = around.community() else {
            return false;
        };
        c.names_key_newest.is_some()
            && self.names_keys.roots().is_empty()
            && Self::manages(around.me(), c)
            && standing.read_all
    }

    /// From when on this member may name the names anew though they manage
    /// nothing here (`name_anew`), Unix ms: nobody who can read
    /// them came in all that time, nor did anyone name a key, who tells it.
    /// None where they never may, or needn't.
    pub(crate) fn may_name_anew_at(&self, around: &Around<'_>, standing: Standing) -> Option<u64> {
        let c = around.community()?;
        let may = c.names_key_newest.is_some()
            && self.names_keys.roots().is_empty()
            && !Self::manages(around.me(), c)
            && c.base_permissions(&around.me())
                .contains(Permissions::CHANGE_NICKNAME)
            && standing.read_all;
        let since = self.names_lacked_since.filter(|_| may)?;
        let due = since.saturating_add(NAMED_ANEW_AFTER_MS);
        // One named before that never came. The first named about then may
        // yet, and no later one: whoever goes on naming them and tells nobody
        // would put it off for good.
        let named = c.names_steps.values().map(|s| s.at.saturating_mul(1000));
        let comes = named.map(|at| at.saturating_add(NAMED_LATE_COMES_MS));
        Some(comes.filter(|&at| at > due).min().unwrap_or(due))
    }

    /// Notes from when on this device lacks every key of the names here.
    pub(crate) fn note_names_lacked(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        standing: Standing,
    ) {
        let named = |c: &Community| c.names_key_newest.is_some();
        let lacks = around.session.member()
            && self.names_keys.roots().is_empty()
            && around.community().is_some_and(named);
        if lacks && self.names_lacked_since.is_none() {
            if standing.read_all {
                self.names_lacked_since = Some(around.clock.given_ms());
                out.keep(Keep::Soon);
            }
        } else if !lacks {
            self.names_lacked_since = None;
        }
    }

    /// Plans to ask for the newest names key where this device lacks it:
    /// whoever let it in may have lacked it too, or have an app of 0.10.0,
    /// which tells it in messages alone.
    pub(crate) fn plan_names_ask(&mut self, around: &Around<'_>) {
        let Some(id) = self.newest_names_key_lacked(around) else {
            self.names_ask = None;
            return;
        };
        if !around.session.signed_in() || !around.session.member() {
            return;
        }
        let blank = self.names_keys.roots().is_empty();
        let same = |a: &NamesAsk| a.id == id && (a.blank == blank || a.asked > 0);
        if self.names_ask.as_ref().is_some_and(same) {
            return;
        }
        let now = around.clock.now_ms;
        let (from, apart) = if blank {
            (now, NAMES_ASK_APART_MS.0)
        } else {
            let c = around.community();
            let step = c.and_then(|c| c.names_steps.get(&names::check_of(&id)));
            let named = step.map_or(0, |s| s.at);
            let me = c.and_then(|c| c.members.get(&around.me()));
            if me.is_some_and(|m| m.joined_at > named) {
                // It came with the welcome, or whoever let them in lacked it.
                (now, NAMES_ASK_APART_MS.0)
            } else {
                let named = around
                    .clock
                    .waits_until(named.saturating_mul(1000))
                    .min(now);
                (now.max(named + NAMES_TOLD_MS), NAMES_ASK_APART_MS.1)
            }
        };
        self.names_ask = Some(NamesAsk {
            id,
            blank,
            at: from + NAMES_ASK_AFTER_MS + random_below(apart),
            asked: 0,
            heard: Vec::new(),
        });
    }

    /// Whether the log's newest names key is here, with since when it isn't.
    pub(crate) fn look_for_names_key(&mut self, around: &Around<'_>) {
        let (now, held) = (around.clock.now_ms, &self.names_keys);
        self.names_waited.retain(|id, since| {
            held.get(id).is_none() && now < *since + KEY_WAIT_MS + KEPT_KEY_COUNTS_MS
        });
        let Some(id) = self.newest_names_key_lacked(around) else {
            self.newest_missing = None;
            return;
        };
        self.names_waited.entry(id).or_insert(now);
        if self.newest_missing.as_ref().is_some_and(|m| m.id == id) {
            return;
        }
        // Each is waited for from when it was named, as who has the one
        // before may be who it was named for; but no longer for one of a
        // member who names one after another and tells nobody.
        let before = self.newest_missing.take();
        let before = before.filter(|_| self.is_of_who_keeps_keys(around, &id));
        let since = before.map_or(now, |m| m.since);
        self.newest_missing = Some(Missing { id, since });
    }

    /// Whether the log's newest names key is one this device lacks and need
    /// not expect any more: what its entry says it opens may be made up.
    pub(crate) fn newest_never_came(&self, around: &Around<'_>) -> bool {
        self.newest_missing.as_ref().is_some_and(|m| {
            around.clock.now_ms >= m.until() || self.is_of_who_keeps_keys(around, &m.id)
        })
    }

    /// A connection is there again: only then does the wait for a names key
    /// go on.
    pub(crate) fn names_keys_may_come(&mut self, now: u64) {
        let Some(away) = self.names_away.take() else {
            return;
        };
        let newest = self.newest_missing.as_mut().map(|m| &mut m.since);
        for since in self.names_waited.values_mut().chain(newest) {
            if *since + KEY_WAIT_MS > away {
                *since += now.saturating_sub(away.max(*since));
            }
        }
    }

    /// Whether the member who named `id` named another that never came here,
    /// though this device waited for it for as long as one has to come. Two
    /// named while it was away say nothing.
    fn is_of_who_keeps_keys(&self, around: &Around<'_>, id: &KeyId) -> bool {
        let Some(c) = around.community() else {
            return false;
        };
        let by = |id: &KeyId| c.names_steps.get(&names::check_of(id)).map(|s| s.by);
        let (Some(member), now) = (by(id), around.clock.now_ms) else {
            return false;
        };
        self.names_waited.iter().any(|(waited, since)| {
            let ended = since + KEY_WAIT_MS;
            waited != id
                && (ended..ended + KEPT_KEY_COUNTS_MS).contains(&now)
                && self.names_keys.get(waited).is_none()
                && by(waited) == Some(member)
        })
    }

    fn newest_names_key_lacked(&self, around: &Around<'_>) -> Option<KeyId> {
        let newest = around.community()?.names_key_newest?;
        self.names_keys.get(&newest).is_none().then_some(newest)
    }

    /// Whether the time to ask for the newest names key has come.
    pub(crate) fn names_ask_due(&self, now: u64) -> bool {
        let due = |a: &&NamesAsk| a.wakeup().is_some_and(|at| now >= at);
        self.names_ask.as_ref().filter(due).is_some()
    }

    /// The ask that is due is made in `channel`, which has somebody who can
    /// answer, or put off a little where none has. Answers the channel.
    #[must_use = "the request has to be made"]
    pub(crate) fn asks_in(&mut self, channel: Option<Id>, now: u64) -> Option<Id> {
        if let Some(ask) = &mut self.names_ask {
            match channel {
                Some(_) => ask.was_asked(now),
                None => ask.at = now + NAMES_ASK_AFTER_MS,
            }
        }
        channel
    }

    /// Who asked in `channel` is answered a little later, among `others` who
    /// may answer as well.
    pub(crate) fn plan_answer(&mut self, channel: Id, others: u64, now: u64) {
        let at = now + answers_after(random_below(others.max(1)), others);
        self.names_answers.entry(channel).or_insert(at);
    }

    /// A message of `channel` carried the keys `heard`: whoever asked there has
    /// them, and needs no answer that brings no more.
    pub(crate) fn answered_by(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        heard: &CarriedNamesKeys,
    ) {
        if self.names_answers.contains_key(&channel) && !self.opens_more_than(around, heard) {
            self.names_answers.remove(&channel);
        }
    }

    /// The channels where an answer is due by `now`, each once.
    pub(crate) fn answers_due(&mut self, now: u64) -> Vec<Id> {
        let due = self.names_answers.extract_if(.., |_, at| *at <= now);
        due.map(|(channel, _)| channel).collect()
    }

    /// Another device asks for the newest names key by a message that carried
    /// `held`, the keys it holds: whether
    /// this one leaves that to others, as it lacks it itself. Where it asks
    /// `just_now`, this one waits with its own request, as the answer
    /// reaches it too. Where that key never came to this one either, those
    /// it holds are the most anyone may have: it answers if they open more
    /// than the other's do. Else each member would, every time one asks.
    pub(crate) fn leaves_names_ask(
        &mut self,
        around: &Around<'_>,
        held: &CarriedNamesKeys,
        just_now: bool,
    ) -> bool {
        self.look_for_names_key(around);
        let lacks = self.newest_missing.is_some();
        let has_more = self.newest_never_came(around) && self.opens_more_than(around, held);
        self.plan_names_ask(around);
        let now = around.clock.now_ms;
        if let Some(ask) = self.names_ask.as_mut().filter(|_| just_now) {
            ask.heard_asking(held.from, now);
        }
        lacks && !has_more
    }

    /// Whether an answer of this device's would carry a names key that those
    /// of `held` don't open.
    fn opens_more_than(&self, around: &Around<'_>, held: &CarriedNamesKeys) -> bool {
        let Some(c) = around.community() else {
            return false;
        };
        let theirs = NamesKeys::of(c, [held.first, held.newest].into_iter().flatten());
        let carried = [
            self.first_names_key(Some(c)),
            self.newest_names_key_held(Some(c)),
        ];
        carried.into_iter().flatten().any(|key| !theirs.holds(&key))
    }

    /// Names a new key for the names here, by a change this member may make
    /// already and that changes nothing else, so that new names can be read
    /// and written again. Nothing is queued before
    /// `may_name_anew_at`.
    pub(crate) fn name_anew(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        standing: Standing,
        now_ms: u64,
    ) -> ToSubmit {
        if self
            .may_name_anew_at(around, standing)
            .is_none_or(|at| now_ms < at)
        {
            return ToSubmit::Nothing;
        }
        let change = around
            .community()
            .and_then(|c| self.nickname_anew(around, standing, c));
        let Some(change) = change.filter(|_| !self.names_go_anew(around, out)) else {
            return ToSubmit::Nothing;
        };
        out.requests.changes_mut().push_back(change.into());
        ToSubmit::Change
    }

    /// The server refused such an entry, or another came first: the same
    /// goes once more where it still may, and then its member is told.
    pub(crate) fn not_named_anew(me: PublicKey, out: &mut Out, stale: bool) -> Refused {
        if stale && !out.requests.retried() {
            out.requests.set_retried(true);
            let again = Change::SetNickname(pb::SetNickname {
                member: me.to_vec(),
                nickname: names::PLACEHOLDER.to_owned(),
                sealed_nickname: vec![0],
            });
            // Written as the log has it by then (`nickname_anew`).
            out.requests.changes_mut().push_front(again.into());
            return Refused::Fetch;
        }
        out.requests.set_retried(false);
        out.fail(None, NOT_NAMED);
        Refused::SubmitNext
    }

    /// Whether such a change is on its way.
    fn names_go_anew(&self, around: &Around<'_>, out: &Out) -> bool {
        let waiting = out
            .requests
            .changes()
            .iter()
            .chain(out.requests.submitted());
        waiting
            .into_iter()
            .any(|a| self.renews_names_key(around.me(), &a.change))
    }

    /// This member's own name written again, for the entry that names a key
    /// on top of none and shows nobody another name: sealed as `[0]` until
    /// that key seals it. None once that isn't theirs to do.
    pub(crate) fn nickname_anew(
        &self,
        around: &Around<'_>,
        standing: Standing,
        c: &Community,
    ) -> Option<Change> {
        self.may_name_anew_at(around, standing)
            .filter(|&at| around.clock.given_ms() >= at)?;
        let me = around.me();
        let member = c.members.get(&me)?;
        Some(Change::SetNickname(pb::SetNickname {
            member: me.to_vec(),
            nickname: names::other_placeholder(&member.nickname).to_owned(),
            sealed_nickname: vec![0],
        }))
    }

    /// Who last named a names key that opens none of those before it, and
    /// when, Unix seconds: older names stay closed to whoever lacks theirs.
    pub(crate) fn named_anew(&self, c: Option<&Community>) -> Option<(PublicKey, u64)> {
        let c = c?;
        let first = c.names_ids.first();
        let anew = c.names_steps.values();
        let anew = anew.filter(|s| s.older.is_empty() && first != Some(&s.id));
        let last = anew.max_by_key(|s| s.order)?;
        Some((last.by, last.at))
    }

    /// Whether `change` may name a key on top of none.
    pub(crate) fn may_start_over(
        &self,
        around: &Around<'_>,
        standing: Standing,
        change: &Change,
    ) -> bool {
        self.names_lost(around, standing)
            || (self.anew.contains(change) && self.may_name_anew(around, standing))
    }

    /// Why a change that writes a name is refused where this device holds no
    /// names key, and what helps.
    pub(crate) fn no_names_key(&self, around: &Around<'_>, standing: Standing) -> &'static str {
        let manages = around
            .community()
            .is_some_and(|c| Self::manages(around.me(), c));
        match (manages, self.may_name_anew(around, standing)) {
            (_, true) => OR_ANEW,
            (true, false) => NOT_YET,
            (false, false) => BY_MESSAGE,
        }
    }

    pub(super) fn manages(me: PublicKey, c: &Community) -> bool {
        c.kind == pb::SpaceKind::Community
            && c.is_member(&me)
            && c.base_permissions(&me).contains(Permissions::MANAGE_SERVER)
    }

    /// Whether this account is the only member, with this device alone, and
    /// the engine found the same of every text channel's group.
    fn is_alone(around: &Around<'_>, c: &Community, standing: Standing) -> bool {
        let me = around.me();
        let device = around.device();
        let only = |account: &AccountState| account.devices().keys().eq([&device]);
        // One listed since, which the log doesn't hold yet, counts too.
        c.members.keys().eq([&me])
            && only(&c.members[&me].account)
            && only(around.account)
            && standing.alone
    }
}

#[cfg(test)]
mod tests;
