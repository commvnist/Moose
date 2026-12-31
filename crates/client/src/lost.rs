//! Names whose key this device was never given. The key a community's names
//! are sealed with comes from the identity that named it, so someone who
//! made one and changed their keys may hold none, and only a message from
//! someone who holds it brings it back. Whoever manages the community may
//! name a new key on top of none, and write the names again under it:
//!
//! - by any change that writes a name, where nobody is left who could hold
//!   the older one and send it ([`Engine::names_lost`]);
//! - by saying so, whoever else is there ([`Engine::change_anew`]).
//!
//! Any other member who may change their own nickname may do so too, once
//! three days went by in which no message brought a key
//! ([`Engine::name_anew`]): so a group whose key nobody holds, or a
//! conversation of two, gets its names back. The entry writes that member's
//! nickname again, which every release follows, and everyone is shown who
//! named the key ([`Engine::named_anew`]).
//!
//! The first is taken as sure only where the log, which its members signed,
//! has this account as its only member, with this device alone, and each
//! text channel's group, as far as the server has ordered it, holds this
//! device alone. Both wait for what is still on its way: entries, and the
//! channels' newest messages, since keys travel in messages alone. A server
//! that keeps an entry back from this device can't have one signed here
//! stand beside it. If the older key turns up after all, whoever holds both
//! joins them ([`crate::leaving`]).
//!
//! A member may name a key and tell nobody. The log's newest is then one no
//! device ever gets, and after a while each goes on as if it weren't there:
//! [`Engine::newest_never_came`].

use moose_core::community::Community;
use moose_core::identity::{self, Document};
use moose_core::keys::PublicKey;
use moose_core::names::{self, KeyId, NamesKeys};
use moose_core::permissions::Permissions;
use moose_proto::v1 as pb;
use moose_proto::v1::community_entry::Change;

use crate::outbox::sealed::random_below;
use crate::telling::TELL_EVERY_MS;
use crate::{CarriedNamesKeys, Engine, Id, Keep, Pending};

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

const OR_ANEW: &str = "The names here can't be read on this device. A message from someone who can read them brings them back, or you can name everything anew.";
const NOT_YET: &str = "The names here can't be read on this device yet. Try again once it is connected and has read the newest messages.";
/// Said once such an entry was refused twice.
const NOT_NAMED: &str = "The names couldn't be named anew just now. Try again in a moment.";
const BY_MESSAGE: &str = "The names here can't be read on this device. A message from someone who can read them brings them back.";

impl Engine {
    /// Whether names here can't be opened any more by anyone, and this
    /// person may write them again: true until this device holds every names
    /// key the log names, or someone else comes.
    pub fn names_lost(&self) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        let lacks = |id| self.names_keys.get(id).is_none();
        c.names_ids.iter().any(lacks) && self.manages(c) && self.is_alone(c)
    }

    /// Whether [`Engine::change_anew`] would name a new key: this device
    /// holds none that the log names, though it is in step and has read the
    /// newest messages, and its member manages the community. Someone else
    /// may hold one.
    pub fn may_name_anew(&self) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        c.names_key_newest.is_some()
            && self.names_keys.roots().is_empty()
            && self.manages(c)
            && self.has_read_all()
    }

    /// Whether this device is in step and has read the newest messages.
    fn has_read_all(&self) -> bool {
        let channels = self.text_channel_ids();
        self.log_is_settled() && channels.iter().all(|&ch| self.has_read(ch))
    }

    /// From when on this member may name the names anew though they manage
    /// nothing here ([`Engine::name_anew`]), Unix ms: nobody who can read
    /// them came in all that time, nor did anyone name a key, who tells it.
    /// None where they never may, or needn't.
    pub fn may_name_anew_at(&self) -> Option<u64> {
        let c = self.community.as_ref()?;
        let may = c.names_key_newest.is_some()
            && self.names_keys.roots().is_empty()
            && !self.manages(c)
            && c.base_permissions(&self.identity())
                .contains(Permissions::CHANGE_NICKNAME)
            && self.has_read_all();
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
    pub(crate) fn note_names_lacked(&mut self) {
        let named = |c: &Community| c.names_key_newest.is_some();
        let lacks = self.member
            && self.names_keys.roots().is_empty()
            && self.community.as_ref().is_some_and(named);
        if lacks && self.names_lacked_since.is_none() {
            if self.has_read_all() {
                self.names_lacked_since = Some(self.clock_ms());
                self.keep(Keep::Soon);
            }
        } else if !lacks {
            self.names_lacked_since = None;
        }
    }

    /// Plans to ask for the newest names key where this device lacks it:
    /// whoever let it in may have lacked it too, or have an app of 0.10.0,
    /// which tells it in messages alone.
    pub(crate) fn plan_names_ask(&mut self) {
        let Some(id) = self.newest_names_key_lacked() else {
            self.names_ask = None;
            return;
        };
        if !self.signed_in || !self.member {
            return;
        }
        let blank = self.names_keys.roots().is_empty();
        let same = |a: &NamesAsk| a.id == id && (a.blank == blank || a.asked > 0);
        if self.names_ask.as_ref().is_some_and(same) {
            return;
        }
        let now = self.now_ms;
        let (from, apart) = if blank {
            (now, NAMES_ASK_APART_MS.0)
        } else {
            let c = self.community.as_ref();
            let step = c.and_then(|c| c.names_steps.get(&names::check_of(&id)));
            let named = step.map_or(0, |s| s.at);
            let me = c.and_then(|c| c.members.get(&self.identity()));
            if me.is_some_and(|m| m.joined_at > named) {
                // It came with the welcome, or whoever let them in lacked it.
                (now, NAMES_ASK_APART_MS.0)
            } else {
                let named = self.waits_until(named.saturating_mul(1000)).min(now);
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
    pub(crate) fn look_for_names_key(&mut self) {
        let (now, held) = (self.now_ms, &self.names_keys);
        self.names_waited.retain(|id, since| {
            held.get(id).is_none() && now < *since + KEY_WAIT_MS + KEPT_KEY_COUNTS_MS
        });
        let Some(id) = self.newest_names_key_lacked() else {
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
        let before = before.filter(|_| self.is_of_who_keeps_keys(&id));
        let since = before.map_or(self.now_ms, |m| m.since);
        self.newest_missing = Some(Missing { id, since });
    }

    /// Whether the log's newest names key is one this device lacks and need
    /// not expect any more: what its entry says it opens may be made up.
    pub(crate) fn newest_never_came(&self) -> bool {
        self.newest_missing
            .as_ref()
            .is_some_and(|m| self.now_ms >= m.until() || self.is_of_who_keeps_keys(&m.id))
    }

    /// A connection is there again: only then does the wait for a names key
    /// go on.
    pub(crate) fn names_keys_may_come(&mut self) {
        let Some(away) = self.names_away.take() else {
            return;
        };
        let now = self.now_ms;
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
    fn is_of_who_keeps_keys(&self, id: &KeyId) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        let by = |id: &KeyId| c.names_steps.get(&names::check_of(id)).map(|s| s.by);
        let (Some(member), now) = (by(id), self.now_ms) else {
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

    fn newest_names_key_lacked(&self) -> Option<KeyId> {
        let newest = self.community.as_ref()?.names_key_newest?;
        self.names_keys.get(&newest).is_none().then_some(newest)
    }

    /// Asks for the newest names key once it is time. It asks as for older
    /// keys of a channel, as every message carries the names keys, so the
    /// answer does.
    pub(crate) fn ask_for_names(&mut self) {
        self.plan_names_ask();
        let now = self.now_ms;
        let due = |a: &&mut NamesAsk| a.wakeup().is_some_and(|at| now >= at);
        if self.names_ask.as_mut().filter(due).is_none() {
            return;
        }
        let may = self.signed_in && self.member && !self.is_reading() && !self.fetching_entries();
        let mut channels = self.text_channel_ids().into_iter();
        let channel = channels.find(|&ch| may && self.may_answer(ch));
        let Some(ask) = &mut self.names_ask else {
            return;
        };
        let Some(channel) = channel else {
            ask.at = now + NAMES_ASK_AFTER_MS;
            return;
        };
        // One that names somebody is answered by others too, should whoever
        // takes it on lack the key; this device's own is no member's.
        let me = self.device.device_key();
        let first = ask.asked == 0 && ask.heard.is_empty();
        let not_from: &[PublicKey] = if first { &[] } else { &[me] };
        ask.was_asked(now);
        self.ask_for_keyring(channel, None, &[], not_from, true);
    }

    /// Another device asks for the newest names key by a message that carried
    /// `held`, the keys it holds: whether
    /// this one leaves that to others, as it lacks it itself. Where it asks
    /// `just_now`, this one waits with its own request, as the answer
    /// reaches it too. Where that key never came to this one either, those
    /// it holds are the most anyone may have: it answers if they open more
    /// than the other's do. Else each member would, every time one asks.
    pub(crate) fn leaves_names_ask(&mut self, held: &CarriedNamesKeys, just_now: bool) -> bool {
        self.look_for_names_key();
        let lacks = self.newest_missing.is_some();
        let has_more = self.newest_never_came() && self.opens_more_than(held);
        self.plan_names_ask();
        let now = self.now_ms;
        if let Some(ask) = self.names_ask.as_mut().filter(|_| just_now) {
            ask.heard_asking(held.from, now);
        }
        lacks && !has_more
    }

    /// Whether an answer of this device's would carry a names key that those
    /// of `held` don't open.
    fn opens_more_than(&self, held: &CarriedNamesKeys) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        let theirs = NamesKeys::of(c, [held.first, held.newest].into_iter().flatten());
        let carried = [self.first_names_key(), self.newest_names_key_held()];
        carried.into_iter().flatten().any(|key| !theirs.holds(&key))
    }

    /// Whether another device in `channel`'s group could answer this one.
    fn may_answer(&self, channel: Id) -> bool {
        let group = self.slot_of(channel).and_then(|slot| self.slots.get(&slot));
        let others = (group.and_then(|s| s.group.as_ref()))
            .is_some_and(|g| g.members().len() > 1 && g.channel_epoch(channel).is_some());
        others && self.reads_history(channel) && self.may_send(channel)
    }

    /// Names a new key for the names here, by a change this member may make
    /// already and that changes nothing else, so that new names can be read
    /// and written again. False, changing nothing, before
    /// [`Engine::may_name_anew_at`].
    pub fn name_anew(&mut self, now_ms: u64) -> bool {
        self.set_time(now_ms);
        if self.may_name_anew_at().is_none_or(|at| now_ms < at) {
            return false;
        }
        let change = self.community.as_ref().and_then(|c| self.nickname_anew(c));
        let Some(change) = change.filter(|_| !self.names_go_anew()) else {
            return false;
        };
        self.changes.push_back(change.into());
        self.submit_next();
        self.pump();
        true
    }

    /// The server refused such an entry, or another came first: the same
    /// goes once more where it still may, and then its member is told.
    pub(crate) fn not_named_anew(&mut self, stale: bool) {
        if stale && !self.retried {
            self.retried = true;
            let me = self.identity().to_vec();
            let again = Change::SetNickname(pb::SetNickname {
                member: me,
                nickname: names::PLACEHOLDER.to_owned(),
                sealed_nickname: vec![0],
            });
            // Written as the log has it by then ([`Engine::nickname_anew`]).
            self.changes.push_front(again.into());
            return self.fetch_entries();
        }
        self.retried = false;
        self.fail(None, NOT_NAMED);
        self.submit_next();
    }

    /// Whether such a change is on its way.
    fn names_go_anew(&self) -> bool {
        let waiting = self.changes.iter().chain(&self.submitted);
        waiting
            .into_iter()
            .any(|a| self.renews_names_key(&a.change))
    }

    /// This member's own nickname written again, for the entry that names a
    /// key on top of none and shows nobody another name: sealed as it is, or
    /// as `[0]`, to be sealed under that key. None once that isn't theirs to
    /// do.
    pub(crate) fn nickname_anew(&self, c: &Community) -> Option<Change> {
        self.may_name_anew_at()
            .filter(|&at| self.clock_ms() >= at)?;
        let me = self.identity();
        let member = c.members.get(&me)?;
        let sealed_nickname = match member.sealed_nickname.as_slice() {
            [] => vec![0],
            sealed => sealed.to_vec(),
        };
        Some(Change::SetNickname(pb::SetNickname {
            member: me.to_vec(),
            nickname: names::other_placeholder(&member.nickname).to_owned(),
            sealed_nickname,
        }))
    }

    /// Who last named a names key that opens none of those before it, and
    /// when, Unix seconds: older names stay closed to whoever lacks theirs.
    pub fn named_anew(&self) -> Option<(PublicKey, u64)> {
        let c = self.community.as_ref()?;
        let first = c.names_ids.first();
        let anew = c.names_steps.values();
        let anew = anew.filter(|s| s.older.is_empty() && first != Some(&s.id));
        let last = anew.max_by_key(|s| s.order)?;
        Some((last.by, last.at))
    }

    /// As [`Engine::change`], by someone who said that names are to be
    /// written anew though others may still open those there are: where this
    /// device holds no names key ([`Engine::may_name_anew`]), a change that
    /// writes a name names one. Where it holds one by the time the change
    /// goes out, that seals the name as ever.
    pub fn change_anew(&mut self, change: Change, now_ms: u64) -> bool {
        self.queue_change(change, None, now_ms, true)
    }

    /// Whether `change` may name a key on top of none.
    pub(crate) fn may_start_over(&self, change: &Change) -> bool {
        self.names_lost() || (self.anew.contains(change) && self.may_name_anew())
    }

    /// Why a change that writes a name is refused where this device holds no
    /// names key, and what helps.
    pub(crate) fn no_names_key(&self) -> &'static str {
        let manages = self.community.as_ref().is_some_and(|c| self.manages(c));
        match (manages, self.may_name_anew()) {
            (_, true) => OR_ANEW,
            (true, false) => NOT_YET,
            (false, false) => BY_MESSAGE,
        }
    }

    fn manages(&self, c: &Community) -> bool {
        let me = self.identity();
        c.kind == pb::SpaceKind::Community
            && c.is_member(&me)
            && c.base_permissions(&me).contains(Permissions::MANAGE_SERVER)
    }

    fn is_alone(&self, c: &Community) -> bool {
        let me = self.identity();
        let log = c.members.keys().eq([&me])
            && c.members[&me]
                .identity
                .document()
                .is_only(self.device_key());
        // One listed since, which the log doesn't hold yet, counts too.
        let own = identity::verify_document(&self.keys.document);
        log && own.is_ok_and(|d| d.is_only(self.device_key()))
            && self.log_is_settled()
            && crate::telling::text_channels(c).all(|ch| self.reads_alone(ch))
    }

    /// Nothing says that this device's log is behind, or another than the
    /// one others follow.
    fn log_is_settled(&self) -> bool {
        self.signed_in
            && self.member
            && !self.is_reading()
            && !self.fetching_entries()
            && !self.giving_back()
            && !self.log_differs()
            && self.lost_branch.is_empty()
            && self.offered_branch.is_empty()
            && self.heads_settled()
    }

    /// Whether this device has read what was last written in `channel`.
    fn has_read(&self, channel: Id) -> bool {
        let slot = self.slot_of(channel).and_then(|slot| self.slots.get(&slot));
        let (Some(s), Some(ch)) = (slot, self.channels.get(&channel)) else {
            return false;
        };
        s.group.as_ref().is_some_and(|g| g.is_active())
            && !s.unordered
            && s.beyond.is_none()
            && ch.ready
            && ch.newest_read
            && ch.early.is_empty()
            && !self.asked(|p| matches!(p, Pending::ControlRows { channel: of } if *of == channel))
    }

    /// Whether, besides, the group that carries `channel` holds this device
    /// alone.
    fn reads_alone(&self, channel: Id) -> bool {
        let Some(slot) = self.slot_of(channel) else {
            return false;
        };
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
        self.has_read(channel)
            && group.is_some_and(|g| {
                g.members() == [(self.identity(), self.device_key())]
                    && g.head()
                        .is_some_and(|h| h.sequence >= self.slot_newest(slot))
            })
            && !self.asked(|p| {
                // An answer about segments may have commits waiting for it.
                matches!(p, Pending::Commits { slot: of, .. } | Pending::Segments { slot: of, .. } if *of == slot)
            })
    }

    /// Whether the server still owes an answer to such a request.
    fn asked(&self, such: impl Fn(&Pending) -> bool) -> bool {
        let sent = self.requests.values().map(|(p, _)| p);
        sent.chain(self.queue.iter().map(|(_, p, _)| p)).any(such)
    }
}

trait Only {
    /// Whether `device` is the only one listed.
    fn is_only(&self, device: PublicKey) -> bool;
}

impl Only for Document {
    fn is_only(&self, device: PublicKey) -> bool {
        let listed = self.devices.iter().map(|d| d.device_key);
        let mut listed = listed.filter(|d| !self.revoked.contains(d));
        listed.next() == Some(device) && listed.next().is_none()
    }
}
