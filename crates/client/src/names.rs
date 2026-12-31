//! Names keys and what members are called: which keys are held, when to make
//! and tell one, who stands behind a member key, and what each member's log
//! says they are called.
//!
//! The names keys held and waiting, telling and leaving schedules, lost-key
//! state, member bindings and the log-name cache are private here. The engine
//! reaches them through its own methods, and the names logic reads and changes
//! engine state through [`host::NamesHost`] (which gives the inputs it reads
//! and the effects it asks for) and [`host::NamesView`] where it only reads.
//! The `impl Engine` wrappers in this file still have full access to the
//! engine's fields.

pub(crate) mod behind;
pub(crate) mod called;
mod host;
pub(crate) mod leaving;
pub(crate) mod lost;
pub(crate) mod telling;

#[cfg(test)]
pub(crate) mod names_keys;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_core::names::{KeyId, NamesKey, NamesKeys};
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use crate::{
    CarriedNamesKeys, Engine, Event, Id, Keep, NAMES_KEYS_WAITING, NAMES_KEYS_WAITING_OF_ONE,
};
use called::{Called, Last};
use host::{NamesHost, NamesView};
use moose_e2ee::encryption::Head;
use telling::Telling;

/// One engine's names state: keys held and waiting, what is being told or
/// named anew, keys lost and asked for, member profiles and bindings, and the
/// names read from the log.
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
    /// The changes on their way that may name a key though others may hold
    /// one.
    anew: Vec<Change>,
    /// When this device last told one by a message for that alone, Unix ms.
    names_key_row_at: Option<u64>,
    /// Whether that was looked at on this connection.
    names_key_looked: bool,
    /// A key was made for a log that names none, on this connection.
    naming_sent: bool,
    /// This member's own profile (moose-core `member::profile`), when it
    /// takes part under a member key.
    own_profile: Vec<u8>,
    /// Who they were before.
    own_former: Vec<PublicKey>,
    /// Who was seen behind each member key, as the profiles members' texts
    /// carry say.
    behind: BTreeMap<PublicKey, behind::Behind>,
    /// What logs that lost to another had bound member keys to.
    lost_bindings: BTreeMap<PublicKey, Vec<behind::Commitment>>,
    /// When an entry of its own binds this member's key, unless another has by
    /// then (Unix ms), and how often one was refused.
    bind_at: Option<u64>,
    binds_refused: u32,
    wrote: Option<behind::Wrote>,
    /// What logs say everybody is called, read on as it is asked for.
    log_names: RefCell<called::LogNames>,
    /// A names key or a member's profile came since `take_names_moved`.
    names_moved: bool,
    /// What the last `take` told of `names_lost` and `may_name_anew`.
    names_told: (bool, bool, Option<u64>),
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
            anew: Vec::new(),
            names_key_row_at: None,
            names_key_looked: false,
            naming_sent: false,
            own_profile: Vec::new(),
            own_former: Vec::new(),
            behind: BTreeMap::new(),
            lost_bindings: BTreeMap::new(),
            bind_at: None,
            binds_refused: 0,
            wrote: None,
            log_names: Default::default(),
            names_moved: false,
            names_told: (false, false, None),
        }
    }
}

impl Names {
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
    pub(crate) fn set_names_key_telling(&mut self, telling: Option<Telling>) {
        self.names_key_telling = telling;
    }

    #[cfg(test)]
    pub(crate) fn names_key_due_at(&self) -> Option<u64> {
        self.names_key_due_at
    }

    #[cfg(test)]
    pub(crate) fn bind_at(&self) -> Option<u64> {
        self.bind_at
    }

    #[cfg(test)]
    pub(crate) fn set_bind_at(&mut self, at: Option<u64>) {
        self.bind_at = at;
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

    #[cfg(test)]
    pub(crate) fn set_own_profile(&mut self, profile: Vec<u8>) {
        self.own_profile = profile;
    }

    /// The names keys this device holds, for [`crate::names`] display.
    pub(crate) fn names_keys(&self) -> &NamesKeys {
        &self.names_keys
    }

    pub(crate) fn first_names_key(&self, view: &NamesView<'_>) -> Option<NamesKey> {
        self.names_keys.get(&view.community()?.names_key_id?)
    }

    fn names_key(&self, view: &NamesView<'_>) -> Option<NamesKey> {
        self.names_keys.get(&view.community()?.names_key_newest?)
    }

    fn names_key_for_links(&self, view: &NamesView<'_>) -> Option<NamesKey> {
        self.names_keys.opens_most(view.community()?)
    }

    fn newest_names_key_held(&self, view: &NamesView<'_>) -> Option<NamesKey> {
        self.names_keys.newest(view.community()?)
    }

    pub(crate) fn names_key_for(
        &self,
        view: &NamesView<'_>,
        c: &Community,
        change: &Change,
    ) -> (Option<NamesKey>, Option<pb::NamesKeyStep>) {
        let key = self.names_key(view);
        let removes = matches!(change, Change::Kick(_) | Change::Ban(_));
        let held = self.names_keys.roots().len();
        // Whoever leaves names no key, nor whoever could tell it to nobody.
        let due = (c.names_key_due || removes || held > 1)
            && !matches!(change, Change::Leave(_))
            && self.names_key_reaches(view, c);
        let community = c.kind == pb::SpaceKind::Community;
        let lacks = key.is_none() && moose_core::names::writes_name(change, community);
        if (held > 0 && (due || lacks)) || (held == 0 && lacks && self.may_start_over(view, change))
        {
            let (key, step) =
                moose_core::names::next_step(&view.keys().identity, c, &self.names_keys);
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
        view: &NamesView<'_>,
        c: &Community,
        change: &Change,
    ) -> bool {
        let community = c.kind == pb::SpaceKind::Community;
        c.names_key_newest.is_some()
            && moose_core::names::writes_name(change, community)
            && self.names_keys.roots().is_empty()
            && !self.may_start_over(view, change)
    }

    pub(crate) fn names_key_carried(
        &self,
        view: &NamesView<'_>,
        slot: Id,
        head: Option<Head>,
    ) -> Option<KeyId> {
        let c = view.community()?;
        let telling = self.names_key_telling.as_ref();
        let telling = telling.filter(|t| t.waits.contains(&slot)).map(|t| t.id);
        let held = |id: &KeyId| self.names_keys.get(id).is_some();
        let newest = || {
            c.names_key_newest.filter(held).or_else(|| {
                let key = self.names_keys.newest(c)?;
                c.names_key(&moose_core::names::check(&key))
            })
        };
        let since = view.slot_newest(slot);
        telling
            .filter(held)
            .or_else(newest)
            .filter(|id| c.names_key_id != Some(*id))
            .filter(|_| head.is_some_and(|head| head.sequence >= since))
    }

    pub(crate) fn names_key_id_of(&self, view: &NamesView<'_>, key: &NamesKey) -> Option<KeyId> {
        view.community()?.names_key(&moose_core::names::check(key))
    }

    fn carry_names_key(&mut self, host: &mut NamesHost<'_>) {
        let key = self.first_names_key(&host.view());
        if let Some(key) = key {
            host.carry_names_key(key);
        }
    }

    fn take_names_key(
        &mut self,
        host: &mut NamesHost<'_>,
        key: NamesKey,
        from: Option<PublicKey>,
    ) -> bool {
        let waiting = &mut self.names_keys_waiting;
        if self.names_keys.holds(&key) || waiting.iter().any(|(k, _)| *k == key) {
            return false;
        }
        let community = host.community();
        if !community.is_some_and(|c| self.names_keys.learn(c, key)) {
            let theirs = |(_, of): &(NamesKey, Option<PublicKey>)| from.is_some() && *of == from;
            let many = waiting.iter().filter(|w| theirs(w)).count() >= NAMES_KEYS_WAITING_OF_ONE;
            if many && let Some(oldest) = waiting.iter().position(theirs) {
                waiting.remove(oldest);
            } else if waiting.len() >= NAMES_KEYS_WAITING {
                waiting.remove(0);
            }
            waiting.push((key, from));
        }
        self.carry_names_key(host);
        host.reopen_statuses();
        self.plan_names_key(host);
        true
    }

    fn offer_names_key(&mut self, host: &mut NamesHost<'_>, key: NamesKey) -> bool {
        if self.take_names_key(host, key, None) {
            self.names_moved = true;
            host.keep(Keep::State);
            true
        } else {
            false
        }
    }

    fn learn_names_keys(&mut self, host: &mut NamesHost<'_>) {
        let Some(c) = host.community() else { return };
        let named = c.names_ids.len();
        let before = std::mem::replace(&mut self.names_keys_named, named);
        if named == before {
            return;
        }
        let new = c.names_ids[before..].iter();
        let made = new.filter_map(|id| moose_core::names::recover(&host.keys().identity, id));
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
        host.reopen_statuses();
        self.carry_names_key(host);
    }

    fn names_caught_up(&mut self, host: &mut NamesHost<'_>, unnamed: bool) {
        // A log founded before names were sealed gets a key from its
        // owner's device, once a session.
        if unnamed && !self.naming_sent {
            self.naming_sent = true;
            let (key, id) = moose_core::names::new_key(&host.keys().identity);
            self.offer_names_key(host, key);
            host.changes_mut()
                .push_back(moose_core::names::naming(&id).into());
        }
        // One this device made may have landed as it closed, untold.
        if host.signed_in() && !std::mem::replace(&mut self.names_key_looked, true) {
            self.plan_telling(host, telling::PAGES_COME_MS);
        }
        self.names_key_due_at = None;
        self.plan_names_key(host);
        self.plan_binding(host);
    }

    fn names_refresh_for_take(&mut self, host: &mut NamesHost<'_>) {
        // These follow from what was read and answered, which has no event.
        self.look_for_names_key(host);
        self.note_names_lacked(host);
        self.plan_names_ask(host);
        let names = (
            self.names_lost(&host.view()),
            self.may_name_anew(&host.view()),
            self.may_name_anew_at(&host.view()),
        );
        if std::mem::replace(&mut self.names_told, names) != names {
            host.event(Event::CommunityChanged);
        }
    }

    fn names_disconnected(&mut self, host: &mut NamesHost<'_>) {
        self.names_away.get_or_insert(host.now_ms());
        self.names_key_looked = false;
        self.names_ask = None;
    }
}

impl Engine {
    fn with_names<T>(&mut self, f: impl FnOnce(&mut Names, &mut NamesHost<'_>) -> T) -> T {
        let mut names = std::mem::take(&mut self.names);
        let (result, effects) = {
            let mut host = NamesHost::new(self);
            let result = f(&mut names, &mut host);
            let effects = std::mem::take(&mut host.effects);
            (result, effects)
        };
        self.names = names;
        self.apply(effects);
        result
    }

    /// What `member` is called, wherever they are: here, gone, or under another
    /// key since.
    pub fn called(&self, member: &PublicKey) -> Called {
        self.names.called(&NamesView::new(self), member)
    }

    /// The same, by the record `c` of who is here.
    pub(crate) fn called_in(&self, c: Option<&Community>, member: &PublicKey) -> Called {
        self.names.called_in(&NamesView::new(self), c, member)
    }

    /// Whether `member` is a key made for this community, whose name is in what
    /// they wrote and not in the log. So is one that only what they wrote shows.
    pub fn is_member_key(&self, member: &PublicKey) -> bool {
        self.names.is_member_key(&NamesView::new(self), member)
    }

    /// What the log last said of `member`, also once they left, or one that lost
    /// to it where it never knew them.
    pub fn last_said(&self, member: &PublicKey) -> Option<Last> {
        self.names.last_said(&NamesView::new(self), member)
    }

    /// Entries that this log doesn't hold: whom only they know has a name all
    /// the same.
    pub(crate) fn names_in_lost<'a>(&self, entries: impl IntoIterator<Item = &'a Signed>) {
        self.names.names_in_lost(entries);
    }

    /// Sets this member's own profile, which every text of theirs carries;
    /// empty sends none (a member under its identity key).
    pub fn set_member_profile(&mut self, profile: Vec<u8>) {
        self.with_names(|names, host| names.set_member_profile(host, profile));
    }

    /// The identities this member had before, where their member key stayed as
    /// they changed their keys: one that the log binds it to is no one else's.
    pub fn set_own_former(&mut self, former: Vec<PublicKey>) {
        self.with_names(|names, host| names.set_own_former(host, former));
    }

    /// Whether somebody else may be using this member's own key: the log binds
    /// it to an identity that was never theirs, or a text under it named one.
    pub fn own_key_taken(&self) -> bool {
        self.names.own_key_taken(&NamesView::new(self))
    }

    /// Who stands behind `member`, as the texts this device opened show it:
    /// nobody where that isn't known or not certain.
    pub fn member_profile(&self, member: &PublicKey) -> Option<&moose_core::member::Profile> {
        self.names.member_profile(&NamesView::new(self), member)
    }

    /// The name of whoever stands behind `member`, as far as one was seen who
    /// may be them.
    pub fn name_behind(&self, member: &PublicKey) -> Option<&str> {
        self.names.name_behind(&NamesView::new(self), member)
    }

    /// Whether anything named somebody else as `member`, who may be using their
    /// key.
    pub fn doubted(&self, member: &PublicKey) -> bool {
        self.names.doubted(&NamesView::new(self), member)
    }

    /// Whether nothing shows that the name of `member` is theirs, and nothing
    /// contradicts it.
    pub fn unconfirmed(&self, member: &PublicKey) -> bool {
        self.names.unconfirmed(&NamesView::new(self), member)
    }

    /// The one who counts as `member` and the others that texts named, whom
    /// signed changes of keys may show to be one person.
    pub fn both_behind(
        &self,
        member: &PublicKey,
    ) -> Option<(
        &moose_core::member::Profile,
        Vec<&moose_core::member::Profile>,
    )> {
        self.names.both_behind(&NamesView::new(self), member)
    }

    /// Whether the doubt about `member` arose since this app started.
    pub fn doubted_lately(&self, member: &PublicKey) -> bool {
        self.names.doubted_lately(member)
    }

    /// Those who stood behind `member` before the one who does.
    pub fn former_behind(&self, member: &PublicKey) -> &[PublicKey] {
        self.names.former_behind(member)
    }

    /// Signed changes of keys lead between `held` and another of `both_behind`.
    pub fn settle_behind(
        &mut self,
        member: &PublicKey,
        held: &PublicKey,
        other: &PublicKey,
        newer: bool,
    ) -> bool {
        self.with_names(|names, host| names.settle_behind(host, member, held, other, newer))
    }

    /// The profile a text from `member` carried, or, `sealed`, as one from
    /// before 0.18 has it.
    pub(crate) fn offer_profile(
        &mut self,
        member: &PublicKey,
        plain: &[u8],
        sealed: &[u8],
        written: &behind::Written,
    ) {
        self.with_names(|names, host| names.offer_profile(host, member, plain, sealed, written));
    }

    /// The log binds `member` since: what was seen before counts by that.
    pub(crate) fn bound_now(&mut self, member: &PublicKey) {
        self.with_names(|names, host| names.bound_now(host, member));
    }

    /// The same for everybody, where another log took the place of the one that
    /// bound `before`.
    pub(crate) fn all_bound_now(&mut self, before: &BTreeMap<PublicKey, behind::Commitment>) {
        self.with_names(|names, host| names.all_bound_now(host, before));
    }

    /// What binds this member's key to who they are, where nothing in the log
    /// does yet: for any entry they write.
    pub(crate) fn own_commitment(&self) -> Vec<u8> {
        self.names.own_commitment(&NamesView::new(self))
    }

    pub(crate) fn own_profile(&self) -> &Vec<u8> {
        &self.names.own_profile
    }

    /// The server has a text or a reaction of this member's in `channel`.
    pub(crate) fn wrote(&mut self, channel: Id, text: &crate::Queued) {
        self.with_names(|names, host| names.wrote(host, channel, text));
    }

    /// Draws when to bind this member's key.
    pub(crate) fn plan_binding(&mut self) {
        self.with_names(|names, host| names.plan_binding(host));
    }

    pub(crate) fn binding_wakeup(&self) -> Option<u64> {
        self.names.binding_wakeup(&NamesView::new(self))
    }

    pub(crate) fn binding_tick(&mut self) {
        self.with_names(|names, host| names.binding_tick(host));
    }

    pub(crate) fn binding_refused(&mut self) {
        self.with_names(|names, host| names.binding_refused(host));
    }

    pub(crate) fn binding_disconnected(&mut self) {
        self.with_names(|names, host| names.binding_disconnected(host));
    }

    pub(crate) fn saved_behind(&self) -> (Vec<Vec<u8>>, Vec<pb::BehindKey>) {
        self.names.saved_behind()
    }

    pub(crate) fn restore_behind(&mut self, profiles: &[Vec<u8>], more: &[pb::BehindKey]) {
        self.names.restore_behind(profiles, more);
    }

    /// Whether names here can't be opened any more by anyone.
    pub fn names_lost(&self) -> bool {
        self.names.names_lost(&NamesView::new(self))
    }

    /// Whether `change_anew` would name a new key.
    pub fn may_name_anew(&self) -> bool {
        self.names.may_name_anew(&NamesView::new(self))
    }

    /// From when on this member may name the names anew though they manage
    /// nothing here.
    pub fn may_name_anew_at(&self) -> Option<u64> {
        self.names.may_name_anew_at(&NamesView::new(self))
    }

    #[cfg(test)]
    pub(crate) fn plan_names_ask(&mut self) {
        self.with_names(|names, host| names.plan_names_ask(host));
    }

    pub(crate) fn look_for_names_key(&mut self) {
        self.with_names(|names, host| names.look_for_names_key(host));
    }

    #[cfg(test)]
    pub(crate) fn newest_never_came(&self) -> bool {
        self.names.newest_never_came(&NamesView::new(self))
    }

    pub(crate) fn names_keys_may_come(&mut self) {
        let now_ms = self.now_ms;
        self.names.names_keys_may_come(now_ms);
    }

    pub(crate) fn ask_for_names(&mut self) {
        self.with_names(|names, host| names.ask_for_names(host));
    }

    pub(crate) fn leaves_names_ask(&mut self, held: &CarriedNamesKeys, just_now: bool) -> bool {
        self.with_names(|names, host| names.leaves_names_ask(host, held, just_now))
    }

    /// Names a new key for the names here.
    pub fn name_anew(&mut self, now_ms: u64) -> bool {
        self.with_names(|names, host| names.name_anew(host, now_ms))
    }

    pub(crate) fn not_named_anew(&mut self, stale: bool) {
        self.with_names(|names, host| names.not_named_anew(host, stale));
    }

    /// The change that names a key on top of `c` and shows nobody another name.
    pub(crate) fn nickname_anew(&self, c: &Community) -> Option<Change> {
        self.names.nickname_anew(&NamesView::new(self), c)
    }

    /// Who last named a names key that opens none of those before it.
    pub fn named_anew(&self) -> Option<(PublicKey, u64)> {
        self.names.named_anew(&NamesView::new(self))
    }

    /// As `change`, by someone who said that names are to be written anew.
    pub fn change_anew(&mut self, change: Change, now_ms: u64) -> bool {
        self.with_names(|names, host| names.change_anew(host, change, now_ms))
    }

    pub(crate) fn no_names_key(&self) -> &'static str {
        self.names.no_names_key(&NamesView::new(self))
    }

    /// Draws when to name a new key, if one is due that this app may name.
    pub(crate) fn plan_names_key(&mut self) {
        self.with_names(|names, host| names.plan_names_key(host));
    }

    pub(crate) fn names_key_due_wakeup(&self) -> Option<u64> {
        self.names.names_key_due_wakeup(&NamesView::new(self))
    }

    pub(crate) fn names_key_due_tick(&mut self) {
        self.with_names(|names, host| names.names_key_due_tick(host));
    }

    pub(crate) fn renews_names_key(&self, change: &Change) -> bool {
        self.names.renews_names_key(&NamesView::new(self), change)
    }

    pub(crate) fn nickname_again(&self, c: &Community) -> Option<Change> {
        self.names.nickname_again(&NamesView::new(self), c)
    }

    pub(crate) fn names_key_stands(&self, c: &Community, entry: &Signed) -> bool {
        self.names.names_key_stands(c, entry)
    }

    #[cfg(test)]
    pub(crate) fn names_key_to_tell(&self) -> Option<KeyId> {
        self.names.names_key_to_tell(&NamesView::new(self))
    }

    #[cfg(test)]
    pub(crate) fn plan_telling(&mut self, after: u64) {
        self.with_names(|names, host| names.plan_telling(host, after));
    }

    pub(crate) fn named_names_key(&mut self, entry: &Signed, plain: Option<&Change>) {
        self.with_names(|names, host| names.named_names_key(host, entry, plain));
    }

    pub(crate) fn telling_wakeup(&self) -> Option<u64> {
        self.names.telling_wakeup(&NamesView::new(self))
    }

    pub(crate) fn telling_tick(&mut self) {
        self.with_names(|names, host| names.telling_tick(host));
    }

    pub(crate) fn members_in_no_channel(&self, entry: &pb::CommunityEntry) -> BTreeSet<PublicKey> {
        self.names
            .members_in_no_channel(&NamesView::new(self), entry)
    }

    pub(crate) fn telling_after(&mut self, blind: &BTreeSet<PublicKey>) {
        self.with_names(|names, host| names.telling_after(host, blind));
    }

    pub(crate) fn tell_in(&mut self, slot: Id) {
        self.with_names(|names, host| names.tell_in(host, slot));
    }

    pub(crate) fn told_names_key(&mut self, slot: Id, id: KeyId) {
        self.with_names(|names, host| names.told_names_key(host, slot, id));
    }

    pub(crate) fn names_key_untold(&mut self, slot: Id) {
        self.names.names_key_untold(slot);
    }

    pub(crate) fn heard_names_key(&mut self, channel: Id, id: KeyId) {
        self.with_names(|names, host| names.heard_names_key(host, channel, id));
    }

    /// Whether what names are shown by changed since the last call.
    pub fn take_names_moved(&mut self) -> bool {
        std::mem::take(&mut self.names.names_moved)
    }

    /// Whether what names are shown by, or an event not yet taken, may have
    /// changed what is shown since the last `take`.
    pub fn view_may_have_moved(&self) -> bool {
        self.names.names_moved || !self.events.is_empty()
    }

    /// The community with its names as members see them: sealed names opened
    /// with the names keys held, placeholders where they don't open.
    pub fn shown_community(&self) -> Option<Community> {
        self.community
            .as_ref()
            .map(|c| moose_core::names::shown(c, &self.names.names_keys))
    }

    /// The names key that seals what is written now, if this device was given it.
    pub fn names_key(&self) -> Option<NamesKey> {
        self.names.names_key(&NamesView::new(self))
    }

    /// The names key for a link to carry.
    pub fn names_key_for_links(&self) -> Option<NamesKey> {
        self.names.names_key_for_links(&NamesView::new(self))
    }

    /// The newest names key this device holds.
    pub fn newest_names_key_held(&self) -> Option<NamesKey> {
        self.names.newest_names_key_held(&NamesView::new(self))
    }

    /// The names keys this device holds, for `names::show`.
    pub fn names_keys(&self) -> &NamesKeys {
        self.names.names_keys()
    }

    /// The names keys to keep, in the order another engine takes them.
    pub fn kept_names_keys(&self) -> impl Iterator<Item = NamesKey> {
        let first = self.names.first_names_key(&NamesView::new(self));
        let mut others: Vec<NamesKey> = self
            .names
            .names_keys_waiting
            .iter()
            .map(|(k, _)| *k)
            .collect();
        others.extend(
            self.names
                .names_keys
                .roots()
                .iter()
                .copied()
                .filter(|k| Some(*k) != first),
        );
        if let Some(first) = first {
            others.push(first);
        }
        others.into_iter()
    }

    #[cfg(test)]
    pub(crate) fn first_names_key(&self) -> Option<NamesKey> {
        self.names.first_names_key(&NamesView::new(self))
    }

    /// Offers a names key (from an invite, a link or an engine before this one):
    /// kept, and used once the log names its id.
    pub fn offer_names_key(&mut self, key: NamesKey) {
        self.with_names(|names, host| {
            names.offer_names_key(host, key);
        });
    }

    pub(crate) fn learn_names_keys(&mut self) {
        self.with_names(|names, host| names.learn_names_keys(host));
    }

    pub(crate) fn offer_carried_names_keys(&mut self, channel: Id, heard: &CarriedNamesKeys) {
        if let Some(id) = self.learn_carried_names_keys(heard) {
            self.heard_names_key(channel, id);
        }
    }

    pub(crate) fn learn_carried_names_keys(&mut self, heard: &CarriedNamesKeys) -> Option<KeyId> {
        if let Some(key) = heard
            .first
            .filter(|key| self.names_key_id_of(key).is_some())
        {
            self.offer_names_key(key);
        }
        let key = heard.newest?;
        let id = self.names_key_id_of(&key);
        if id.is_some() {
            self.offer_names_key(key);
        } else {
            self.with_names(|names, host| {
                names.take_names_key(host, key, Some(heard.from));
            });
        }
        id
    }

    fn names_key_id_of(&self, key: &NamesKey) -> Option<KeyId> {
        self.names.names_key_id_of(&NamesView::new(self), key)
    }

    pub(crate) fn names_key_carried(&self, slot: Id, head: Option<Head>) -> Option<KeyId> {
        self.names
            .names_key_carried(&NamesView::new(self), slot, head)
    }

    pub(crate) fn names_key_for(
        &self,
        c: &Community,
        change: &Change,
    ) -> (Option<NamesKey>, Option<pb::NamesKeyStep>) {
        self.names.names_key_for(&NamesView::new(self), c, change)
    }

    pub(crate) fn waits_for_names_key(&self, c: &Community, change: &Change) -> bool {
        self.names
            .waits_for_names_key(&NamesView::new(self), c, change)
    }

    pub(crate) fn keep_anew(&mut self, waiting: &[Change]) {
        self.names.anew.retain(|c| waiting.iter().any(|a| a == c));
    }

    pub(crate) fn keep_queued_anew(&mut self) {
        let keep: Vec<_> = self
            .changes()
            .iter()
            .chain(self.submitted())
            .map(|a| a.change.clone())
            .collect();
        self.keep_anew(&keep);
    }

    pub(crate) fn newest_missing(&self) -> Option<&lost::Missing> {
        self.names.newest_missing.as_ref()
    }

    pub(crate) fn remember_anew(&mut self, change: &Change) {
        self.names.anew.push(change.clone());
    }

    pub(crate) fn names_caught_up(&mut self, unnamed: bool) {
        self.with_names(|names, host| names.names_caught_up(host, unnamed));
    }

    pub(crate) fn names_checked_for_take(&mut self) {
        self.with_names(|names, host| names.names_refresh_for_take(host));
    }

    pub(crate) fn names_disconnected(&mut self) {
        self.with_names(|names, host| names.names_disconnected(host));
    }

    pub(crate) fn reset_names_keys_named(&mut self) {
        self.names.names_keys_named = 0;
    }

    pub(crate) fn save_names(&self, state: &mut pb::ClientState) {
        state.names_keys = self.kept_names_keys().map(|k| k.to_vec()).collect();
        state.names_keys_from = self
            .names
            .names_keys_waiting
            .iter()
            .map(|(_, from)| from.map(|m| m.to_vec()).unwrap_or_default())
            .collect();
        state.names_key_told = self
            .names
            .names_keys_told
            .iter()
            .map(|id| id.to_vec())
            .collect();
        state.names_key_telling = self.names.names_key_telling.as_ref().map(Telling::saved);
        state.names_lacked_since_ms = self.names.names_lacked_since.unwrap_or_default();
    }

    pub(crate) fn restore_names_waiting(&mut self, keys: &[Vec<u8>], from: &[Vec<u8>]) {
        self.names.names_keys_waiting = keys
            .iter()
            .enumerate()
            .filter_map(|(n, k)| {
                let from = from.get(n);
                let from = from.and_then(|from| PublicKey::from_bytes(from).ok());
                Some((k.as_slice().try_into().ok()?, from))
            })
            .collect();
    }

    pub(crate) fn restore_names_saved(
        &mut self,
        lacked_since_ms: u64,
        telling: Option<&pb::NamesKeyTelling>,
        told: &[Vec<u8>],
    ) {
        self.names.names_lacked_since = Some(lacked_since_ms).filter(|&at| at != 0);
        self.learn_names_keys();
        self.names.names_keys_waiting.truncate(NAMES_KEYS_WAITING);
        self.names.names_key_telling = telling.and_then(Telling::of);
        self.names.names_keys_told = told
            .iter()
            .filter_map(|id| id.as_slice().try_into().ok())
            .collect();
    }

    pub(crate) fn keep_app_set_names(&mut self, before: &mut Engine) {
        let bound = before.community.as_ref().map(|c| c.bound.clone());
        self.names.own_profile = std::mem::take(&mut before.names.own_profile);
        self.names.own_former = std::mem::take(&mut before.names.own_former);
        self.names.behind = std::mem::take(&mut before.names.behind);
        self.names.binds_refused = before.names.binds_refused;
        self.names.lost_bindings = std::mem::take(&mut before.names.lost_bindings);
        self.all_bound_now(&bound.unwrap_or_default());
    }

    pub(crate) fn names_ask_wakeup(&self) -> Option<u64> {
        self.names
            .names_ask
            .as_ref()
            .and_then(lost::NamesAsk::wakeup)
    }

    pub(crate) fn names_roots_empty(&self) -> bool {
        self.names.names_keys.roots().is_empty()
    }

    pub(crate) fn names_next_step(&self, c: &Community) -> (NamesKey, pb::NamesKeyStep) {
        moose_core::names::next_step(&self.keys.identity, c, &self.names.names_keys)
    }

    pub(crate) fn names_key_held(&self, id: &KeyId) -> Option<NamesKey> {
        self.names.names_keys.get(id)
    }

    pub(crate) fn may_bind(&self) -> bool {
        self.names.may_bind(&NamesView::new(self))
    }

    #[cfg(test)]
    pub(crate) fn names_key_telling(&self) -> Option<&Telling> {
        self.names.names_key_telling.as_ref()
    }

    pub(crate) fn names_keys_telling_waits(&self, slot: Id) -> Option<KeyId> {
        self.names
            .names_key_telling
            .as_ref()
            .filter(|t| t.waits.contains(&slot))
            .map(|t| t.id)
    }
}
