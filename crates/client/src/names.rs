//! Names keys and what members are called: which keys are held, when to make
//! and tell one, and what the log says each member is called.
//!
//! The names keys held and waiting, telling and leaving schedules, lost-key
//! state and the log-name cache are private here. What names
//! decide by is lent to them ([`Around`], [`Standing`]), and what they ask and
//! tell goes to `Out`; the sequences with other modules are in
//! `engine/names.rs`.

pub(crate) mod beside;
pub(crate) mod called;
pub(crate) mod leaving;
pub(crate) mod lost;
pub(crate) mod telling;

#[cfg(test)]
pub(crate) mod names_keys;
#[cfg(test)]
mod order;
#[cfg(test)]
mod place;
#[cfg(test)]
mod telling_order;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use moose_core::chain::AccountState;
use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_core::names::{KeyId, NamesKey, NamesKeys};
use moose_core::secrets::{Secret, Secrets};
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use crate::layout::Seen;
use crate::out::{Clock, Out};
use crate::session::Session;
use crate::{Event, Id, Keep, NAMES_KEYS_WAITING, NAMES_KEYS_WAITING_OF_ONE};
use moose_e2ee::encryption::Head;
use telling::Telling;

/// What names are read and decided by, and may not change.
pub(crate) struct Around<'a> {
    /// The account's secrets: names keys are made and opened with them.
    pub(crate) secrets: &'a Secrets,
    /// The account, as this device holds it.
    pub(crate) account: &'a AccountState,
    pub(crate) session: &'a Session,
    /// Which group each channel is in, the log and what follows from it.
    pub(crate) seen: Seen<'a>,
    /// The time as last given.
    pub(crate) clock: Clock,
}

impl<'a> Around<'a> {
    pub(crate) fn me(&self) -> PublicKey {
        self.seen.me
    }

    pub(crate) fn device(&self) -> PublicKey {
        self.seen.device
    }

    pub(crate) fn community(&self) -> Option<&'a Community> {
        self.seen.replay.community.as_ref()
    }

    pub(crate) fn log(&self) -> &'a [Signed] {
        &self.seen.replay.log
    }
}

/// What the rules about names go by that other modules know: the engine works
/// it out anew for each call that takes it ([`Names::wants_standing`]).
#[derive(Clone, Copy, Default)]
pub(crate) struct Standing {
    /// This device is in step and has read the newest messages.
    pub(crate) read_all: bool,
    /// This device is in step, and the group of each text channel holds it
    /// alone, with nothing of it left to read.
    pub(crate) alone: bool,
}

/// Whether names keys came or became the log's that weren't known before.
#[must_use = "the device may have one to carry, and statuses may open"]
pub(crate) enum Came {
    Known,
    New,
}

/// What is to follow where names may have queued a change.
#[must_use = "a queued change has to be sent"]
pub(crate) enum ToSubmit {
    Nothing,
    Change,
}

/// One engine's names state: keys held and waiting, what is being told or
/// named anew, keys lost and asked for, and the names read from the log.
pub(crate) struct Names {
    /// The names keys held of those the log names.
    names_keys: NamesKeys,
    /// Keys offered (by an invite, a link or a message) that the log doesn't
    /// name, or not yet.
    names_keys_waiting: Vec<(NamesKey, Option<PublicKey>)>,
    /// How many names keys the log named when `names_keys` was last brought
    /// in step with it.
    names_keys_named: usize,
    /// The names keys this device told others, or heard from them, of those
    /// no other opens.
    names_keys_told: BTreeSet<KeyId>,
    /// The one being told.
    names_key_telling: Option<Telling>,
    /// When to name a new key after someone left, or to join those held,
    /// unless another app has by then (Unix ms; [`leaving`]); and the newest
    /// key that links others, as that was drawn.
    names_key_due_at: Option<u64>,
    names_key_due_after: Option<KeyId>,
    /// Whose keys put that off already, each of them once.
    names_key_put_off_by: BTreeSet<PublicKey>,
    /// The log's newest names key where this device lacks it.
    newest_missing: Option<lost::Missing>,
    /// The names keys this device lacks that it saw as the log's newest, with
    /// since when it waits for each (ms).
    names_waited: BTreeMap<KeyId, u64>,
    /// Since when (ms) it had no connection by which they could come.
    names_away: Option<u64>,
    /// Since when this device has held no key of the names here, Unix ms.
    names_lacked_since: Option<u64>,
    /// The newest of them, where this device lacks it, and when it asks
    /// another for it.
    names_ask: Option<lost::NamesAsk>,
    /// Where others asked for it and this device answers, and when (ms).
    names_answers: BTreeMap<Id, u64>,
    /// The changes on their way that may name a key though others may hold
    /// one.
    anew: Vec<Change>,
    /// When this device last told one by a message for that alone, Unix ms.
    names_key_row_at: Option<u64>,
    /// Whether that was looked at on this connection.
    names_key_looked: bool,
    /// A key was made for a log that names none, on this connection.
    naming_sent: bool,
    /// What logs say everybody is called, read on as it is asked for.
    log_names: RefCell<called::LogNames>,
    /// Automod's rules as the log last had them, sealed and opened.
    automod: RefCell<(Vec<u8>, Arc<Vec<pb::AutomodRule>>)>,
    /// This person's own name was written again, on this connection.
    own_name_written: bool,
    /// A names key came since `take_names_moved`.
    names_moved: bool,
    /// What the last `take` told of `names_lost` and `may_name_anew`.
    names_told: (bool, bool, Option<u64>),
    /// The sealed names beside the log, as far as this connection goes.
    beside: beside::Beside,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            names_keys: NamesKeys::default(),
            names_keys_waiting: Vec::new(),
            names_keys_named: 0,
            names_keys_told: BTreeSet::new(),
            names_key_telling: None,
            names_key_due_at: None,
            names_key_due_after: None,
            names_key_put_off_by: BTreeSet::new(),
            newest_missing: None,
            names_waited: BTreeMap::new(),
            names_away: Some(0),
            names_lacked_since: None,
            names_ask: None,
            names_answers: BTreeMap::new(),
            anew: Vec::new(),
            names_key_row_at: None,
            names_key_looked: false,
            naming_sent: false,
            log_names: Default::default(),
            automod: Default::default(),
            own_name_written: false,
            names_moved: false,
            names_told: (false, false, None),
            beside: Default::default(),
        }
    }
}

impl Names {
    /// Which of [`Standing`] can matter: the others are false by what is held
    /// here, whatever the rest says.
    pub(crate) fn wants_standing(&self, c: Option<&Community>, me: PublicKey) -> Standing {
        let Some(c) = c else {
            return Standing::default();
        };
        Standing {
            read_all: c.names_key_newest.is_some() && self.names_keys.roots().is_empty(),
            // Who is in the log first: that costs the least.
            alone: c.members.keys().eq([&me]) && Self::manages(me, c) && self.lacks_any(c),
        }
    }

    /// Whether this device lacks a names key that the log names.
    fn lacks_any(&self, c: &Community) -> bool {
        let lacks = |id| self.names_keys.get(id).is_none();
        c.names_ids.iter().any(lacks)
    }

    #[cfg(test)]
    pub(crate) fn set_names_keys(&mut self, keys: NamesKeys) {
        self.names_keys = keys;
    }

    #[cfg(test)]
    pub(crate) fn names_keys_told(&self) -> &BTreeSet<KeyId> {
        &self.names_keys_told
    }

    #[cfg(test)]
    pub(crate) fn names_keys_told_mut(&mut self) -> &mut BTreeSet<KeyId> {
        &mut self.names_keys_told
    }

    #[cfg(test)]
    pub(crate) fn names_key_telling(&self) -> Option<&Telling> {
        self.names_key_telling.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn set_names_key_telling(&mut self, telling: Option<Telling>) {
        self.names_key_telling = telling;
    }

    #[cfg(test)]
    pub(crate) fn names_key_due_at(&self) -> Option<u64> {
        self.names_key_due_at
    }

    #[cfg(test)]
    pub(crate) fn names_keys_waiting(&self) -> &Vec<(NamesKey, Option<PublicKey>)> {
        &self.names_keys_waiting
    }

    #[cfg(test)]
    pub(crate) fn names_ask(&self) -> Option<&lost::NamesAsk> {
        self.names_ask.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn set_names_ask(&mut self, ask: Option<lost::NamesAsk>) {
        self.names_ask = ask;
    }

    #[cfg(test)]
    pub(crate) fn set_names_key_looked(&mut self, looked: bool) {
        self.names_key_looked = looked;
    }

    #[cfg(test)]
    pub(crate) fn names_lacked_since(&self) -> Option<u64> {
        self.names_lacked_since
    }

    #[cfg(test)]
    pub(crate) fn set_anew(&mut self, anew: Vec<Change>) {
        self.anew = anew;
    }

    #[cfg(test)]
    pub(crate) fn set_names_keys_waiting(&mut self, waiting: Vec<(NamesKey, Option<PublicKey>)>) {
        self.names_keys_waiting = waiting;
    }

    /// The names keys this device holds, for [`crate::names`] display.
    pub(crate) fn names_keys(&self) -> &NamesKeys {
        &self.names_keys
    }

    pub(crate) fn first_names_key(&self, c: Option<&Community>) -> Option<NamesKey> {
        self.names_keys.get(&c?.names_key_id?)
    }

    pub(crate) fn names_key(&self, c: Option<&Community>) -> Option<NamesKey> {
        self.names_keys.get(&c?.names_key_newest?)
    }

    pub(crate) fn names_key_for_links(&self, c: Option<&Community>) -> Option<NamesKey> {
        self.names_keys.opens_most(c?)
    }

    /// Until when the log's newest names key is waited for (ms), where it
    /// isn't here.
    pub(crate) fn newest_missing_until(&self) -> Option<u64> {
        self.newest_missing.as_ref().map(|m| m.until())
    }

    pub(crate) fn newest_names_key_held(&self, c: Option<&Community>) -> Option<NamesKey> {
        self.names_keys.newest(c?)
    }

    /// The key that whoever joins seals their name under: the one that the
    /// link or invite brought, or the newest held of a community they were in
    /// before.
    pub(crate) fn key_to_join_by(&self, c: Option<&Community>) -> Option<NamesKey> {
        let brought = self.names_keys_waiting.iter().rev();
        let brought = brought.filter(|(_, from)| from.is_none());
        let brought = brought.map(|(key, _)| *key).next();
        brought.or_else(|| self.newest_names_key_held(c))
    }

    /// Automod's rules as this device reads them, none where it can't.
    pub(crate) fn automod(&self, c: &Community) -> Arc<Vec<pb::AutomodRule>> {
        let mut opened = self.automod.borrow_mut();
        if opened.0 != c.sealed_automod {
            let rules = moose_core::names::open_automod(&self.names_keys, &c.sealed_automod);
            let Some(rules) = rules else {
                return Arc::default();
            };
            *opened = (c.sealed_automod.clone(), Arc::new(rules));
        }
        opened.1.clone()
    }

    /// Whether the name of `me` in the log `c` is one that this device can't
    /// open though it holds the newest key, so nobody reads it who came with
    /// that: they joined without a key, or the names were written anew.
    pub(crate) fn own_name_is_closed(&self, c: &Community, me: &PublicKey) -> bool {
        self.names_key(Some(c)).is_some()
            && c.members.get(me).is_some_and(|m| {
                let opened = self
                    .names_keys
                    .open(moose_core::names::Field::Nickname, &m.sealed_nickname);
                opened.is_none()
            })
    }

    /// Whether it was written again on this connection already: true once.
    #[must_use = "it has to be written"]
    pub(crate) fn writes_own_name(&mut self) -> bool {
        !std::mem::replace(&mut self.own_name_written, true)
    }

    pub(crate) fn names_key_for(
        &self,
        around: &Around<'_>,
        standing: Standing,
        c: &Community,
        change: &Change,
    ) -> (Option<NamesKey>, Option<pb::NamesKeyStep>) {
        let key = self.names_key(around.community());
        let removes = matches!(change, Change::Kick(_) | Change::Ban(_));
        let held = self.names_keys.roots().len();
        // Whoever leaves names no key, nor whoever could tell it to nobody.
        let due = (c.names_key_due || removes || held > 1)
            && !matches!(change, Change::Leave(_))
            && self.names_key_reaches(&around.seen, c);
        let community = c.kind == pb::SpaceKind::Community;
        let lacks = key.is_none() && moose_core::names::writes_name(change, community);
        if (held > 0 && (due || lacks))
            || (held == 0 && lacks && self.may_start_over(around, standing, change))
        {
            let (key, step) =
                moose_core::names::next_step(around.secrets.newest(), c, &self.names_keys);
            (Some(key), Some(step))
        } else {
            (key, None)
        }
    }

    /// Whether `change` writes a name this device can't seal, holding no
    /// names key: any message brings the log's first. One that lacks only
    /// the newest names another on top of what it holds, so nobody's key
    /// keeps anyone waiting; so does one where nobody is left to send any,
    /// or whose member said so.
    pub(crate) fn waits_for_names_key(
        &self,
        around: &Around<'_>,
        standing: Standing,
        c: &Community,
        change: &Change,
    ) -> bool {
        let community = c.kind == pb::SpaceKind::Community;
        c.names_key_newest.is_some()
            && moose_core::names::writes_name(change, community)
            && self.names_keys.roots().is_empty()
            && !self.may_start_over(around, standing, change)
    }

    pub(crate) fn names_key_carried(
        &self,
        around: &Around<'_>,
        slot: Id,
        head: Option<Head>,
    ) -> Option<KeyId> {
        let c = around.community()?;
        let telling = self.names_key_telling.as_ref();
        let telling = telling.filter(|t| t.waits.contains(&slot)).map(|t| t.id);
        let held = |id: &KeyId| self.names_keys.get(id).is_some();
        let newest = || {
            c.names_key_newest.filter(held).or_else(|| {
                let key = self.names_keys.newest(c)?;
                c.names_key(&moose_core::names::check(&key))
            })
        };
        let since = around.seen.slot_newest(slot);
        telling
            .filter(held)
            .or_else(newest)
            .filter(|id| c.names_key_id != Some(*id))
            .filter(|_| head.is_some_and(|head| head.sequence >= since))
    }

    pub(crate) fn names_key_id_of(&self, c: Option<&Community>, key: &NamesKey) -> Option<KeyId> {
        c?.names_key(&moose_core::names::check(key))
    }

    /// A names key from `from`, or from nobody in particular: held where the
    /// log `c` names it, else kept until it does.
    pub(crate) fn take_names_key(
        &mut self,
        c: Option<&Community>,
        key: NamesKey,
        from: Option<PublicKey>,
    ) -> Came {
        let waiting = &mut self.names_keys_waiting;
        if self.names_keys.holds(&key) || waiting.iter().any(|(k, _)| *k == key) {
            return Came::Known;
        }
        if !c.is_some_and(|c| self.names_keys.learn(c, key)) {
            let theirs = |(_, of): &(NamesKey, Option<PublicKey>)| from.is_some() && *of == from;
            let many = waiting.iter().filter(|w| theirs(w)).count() >= NAMES_KEYS_WAITING_OF_ONE;
            if many && let Some(oldest) = waiting.iter().position(theirs) {
                waiting.remove(oldest);
            } else if waiting.len() >= NAMES_KEYS_WAITING {
                waiting.remove(0);
            }
            waiting.push((key, from));
        }
        Came::New
    }

    /// A key that was offered is new: what names are shown by may change, and
    /// it is to be saved.
    pub(crate) fn offered(&mut self, out: &mut Out) {
        self.names_moved = true;
        out.keep(Keep::State);
    }

    /// The account has new secrets: the log may name keys made from them.
    pub(crate) fn look_again(&mut self) {
        self.names_keys_named = 0;
    }

    /// Brings the keys held in step with the log `c`, which may name more
    /// than it did.
    pub(crate) fn learn_names_keys(&mut self, c: &Community, secrets: &Secrets) -> Came {
        let named = c.names_ids.len();
        let before = std::mem::replace(&mut self.names_keys_named, named);
        if named == before {
            return Came::Known;
        }
        let new = c.names_ids[before..].iter();
        let made = new.filter_map(|id| moose_core::names::recover(secrets, id));
        let made: Vec<_> = made.collect();
        for key in made {
            self.names_keys.learn(c, key);
        }
        let waiting = std::mem::take(&mut self.names_keys_waiting);
        for (key, from) in waiting {
            if c.names_key(&moose_core::names::check(&key)).is_none() {
                self.names_keys_waiting.push((key, from));
            } else {
                self.names_keys.learn(c, key);
            }
        }
        self.names_moved = true;
        Came::New
    }

    /// Whether a key is to be made for a log that names none (`unnamed`):
    /// true once a session.
    #[must_use = "the key has to be made"]
    pub(crate) fn starts_naming(&mut self, unnamed: bool) -> bool {
        let starts = unnamed && !self.naming_sent;
        self.naming_sent |= starts;
        starts
    }

    /// Whether this connection has yet to look at what is to be told: true
    /// once.
    #[must_use = "it has to be looked at"]
    pub(crate) fn looks_at_telling(&mut self) -> bool {
        !std::mem::replace(&mut self.names_key_looked, true)
    }

    /// The time to name a key is to be drawn again.
    pub(crate) fn forget_due(&mut self) {
        self.names_key_due_at = None;
    }

    /// Brings what follows from what was read and answered, which has no
    /// event, up to date, and tells where what may be asked about it changed.
    pub(crate) fn refresh_for_take(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        standing: Standing,
    ) {
        self.look_for_names_key(around);
        self.note_names_lacked(around, out, standing);
        self.plan_names_ask(around);
        let names = (
            self.names_lost(around, standing),
            self.may_name_anew(around, standing),
            self.may_name_anew_at(around, standing),
        );
        if std::mem::replace(&mut self.names_told, names) != names {
            out.tell(Event::CommunityChanged);
        }
    }

    /// Whether what names are shown by changed since the last call.
    pub(crate) fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.names_moved)
    }

    /// Whether what names are shown by changed since `take_moved`.
    pub(crate) fn moved(&self) -> bool {
        self.names_moved
    }

    /// The community `c` with its names as members see them.
    pub(crate) fn shown(&self, c: &Community) -> Community {
        moose_core::names::shown(c, &self.names_keys)
    }

    /// The names keys to keep, in the order another engine takes them: the
    /// log's first, by `c`, last.
    pub(crate) fn kept_keys(&self, c: Option<&Community>) -> Vec<NamesKey> {
        let first = self.first_names_key(c);
        let mut others: Vec<NamesKey> = self.names_keys_waiting.iter().map(|(k, _)| *k).collect();
        let roots = self.names_keys.roots().iter().copied();
        others.extend(roots.filter(|k| Some(*k) != first));
        if let Some(first) = first {
            others.push(first);
        }
        others
    }

    /// Forgets which changes may name a key, but for those `waiting` to go.
    pub(crate) fn keep_anew(&mut self, waiting: &[Change]) {
        self.anew.retain(|c| waiting.iter().any(|a| a == c));
    }

    pub(crate) fn remember_anew(&mut self, change: &Change) {
        self.anew.push(change.clone());
    }

    /// The log is to be looked through for names keys from its start.
    pub(crate) fn reset_names_keys_named(&mut self) {
        self.names_keys_named = 0;
    }

    /// Whether none of the keys of the names is held.
    pub(crate) fn holds_no_key(&self) -> bool {
        self.names_keys.roots().is_empty()
    }

    /// A new key on top of those held and of `c`, and what names it.
    pub(crate) fn next_step(&self, secret: &Secret, c: &Community) -> (NamesKey, pb::NamesKeyStep) {
        moose_core::names::next_step(secret, c, &self.names_keys)
    }

    /// The key being told, where it waits for the group in `slot`.
    pub(crate) fn telling_waits_in(&self, slot: Id) -> Option<KeyId> {
        let telling = self.names_key_telling.as_ref();
        telling.filter(|t| t.waits.contains(&slot)).map(|t| t.id)
    }

    pub(crate) fn names_ask_wakeup(&self) -> Option<u64> {
        let asks = self.names_ask.as_ref().and_then(lost::NamesAsk::wakeup);
        asks.into_iter()
            .chain(self.names_answers.values().copied())
            .min()
    }

    /// Notes in `state` the keys held and waiting, by the log `c`, and what
    /// was told.
    pub(crate) fn save(&self, c: Option<&Community>, state: &mut pb::ClientState) {
        state.names_keys = self.kept_keys(c).iter().map(|k| k.to_vec()).collect();
        state.names_keys_from = self
            .names_keys_waiting
            .iter()
            .map(|(_, from)| from.map(|m| m.to_vec()).unwrap_or_default())
            .collect();
        state.names_key_told = self.names_keys_told.iter().map(|id| id.to_vec()).collect();
        state.names_key_telling = self.names_key_telling.as_ref().map(Telling::saved);
        state.names_lacked_since_ms = self.names_lacked_since.unwrap_or_default();
        state.sealed_names = self.beside_saved();
    }

    pub(crate) fn restore_waiting(&mut self, keys: &[Vec<u8>], from: &[Vec<u8>]) {
        self.names_keys_waiting = keys
            .iter()
            .enumerate()
            .filter_map(|(n, k)| {
                let from = from.get(n);
                let from = from.and_then(|from| PublicKey::from_bytes(from).ok());
                Some((k.as_slice().try_into().ok()?, from))
            })
            .collect();
    }

    pub(crate) fn restore_lacked(&mut self, since_ms: u64) {
        self.names_lacked_since = Some(since_ms).filter(|&at| at != 0);
    }

    /// The rest of what was saved, once the log's keys are learnt: those
    /// still waiting are then no more than may.
    pub(crate) fn restore_told(&mut self, telling: Option<&pb::NamesKeyTelling>, told: &[Vec<u8>]) {
        self.names_keys_waiting.truncate(NAMES_KEYS_WAITING);
        self.names_key_telling = telling.and_then(Telling::of);
        self.names_keys_told = told
            .iter()
            .filter_map(|id| id.as_slice().try_into().ok())
            .collect();
    }

    pub(crate) fn names_disconnected(&mut self, now_ms: u64) {
        self.names_away.get_or_insert(now_ms);
        self.names_key_looked = false;
        self.own_name_written = false;
        self.names_ask = None;
        self.names_answers.clear();
        self.beside = Default::default();
    }
}
