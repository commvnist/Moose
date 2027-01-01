//! Telling a names key named after the log's first to the members who may
//! not have it. It rides every message; where no message of someone who has
//! it is likely, one that shows nothing carries it. Those are stored like
//! any other and take their place in a page of history, so they are few:
//! only in as many channels as reach everyone, and one for all the keys
//! named shortly after another.
//!
//! Whoever named a key tells it in the channels they read. A device that
//! heard it there tells it on in channels whose readers it can't have
//! reached that way, and to members who see their first channel later.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{ChannelKind, Community, decode_entry};
use moose_core::keys::PublicKey;
use moose_core::names::{self, KeyId};
use moose_core::permissions::Permissions;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed};

use super::Names;
use super::host::{NamesHost, NamesView};
use crate::layout::Seen;
use crate::random_below;
use crate::{Id, Keep, Outgoing};

/// How long after one such message the next waits, where the key sealed no
/// more than why someone went.
pub(crate) const TELL_EVERY_MS: u64 = 10 * 60 * 1000;
/// How long the pages asked for on connecting have to come: one may show
/// the key as told.
pub(crate) const PAGES_COME_MS: u64 = 5_000;
/// Those who heard a key wait between these, so the first to tell it on
/// spares the others.
const RELAY_MS: (u64, u64) = (10_000, 60_000);
/// How long those who heard it wait more where a channel's group has only
/// just let anyone tell it.
const TURN_MS: u64 = 10_000;
/// A key older than this has been carried wherever people write.
const RELAY_DAYS: u64 = 7;

/// A names key being told.
pub(crate) struct Telling {
    pub(crate) id: KeyId,
    /// The channels it was told or heard in.
    pub(crate) told: BTreeSet<Id>,
    /// The groups it is to be told in once each can take it.
    pub(crate) waits: BTreeSet<Id>,
    /// When to see where it is still to be told, Unix ms.
    pub(crate) at: Option<u64>,
    /// When it is this device's turn in groups that couldn't take it as
    /// they were chosen, Unix ms; 0: not before they can.
    turns: BTreeMap<Id, u64>,
    /// It is for members who see their first channel since.
    newcomers: bool,
}

impl Telling {
    fn new(id: KeyId) -> Self {
        Self {
            id,
            told: BTreeSet::new(),
            waits: BTreeSet::new(),
            at: None,
            turns: BTreeMap::new(),
            newcomers: false,
        }
    }

    pub(crate) fn saved(&self) -> pb::NamesKeyTelling {
        pb::NamesKeyTelling {
            key_id: self.id.to_vec(),
            told: self.told.iter().copied().collect(),
            newcomers: self.newcomers,
        }
    }

    pub(crate) fn of(saved: &pb::NamesKeyTelling) -> Option<Self> {
        let mut telling = Self::new(saved.key_id.as_slice().try_into().ok()?);
        telling.told.extend(&saved.told);
        telling.newcomers = saved.newcomers;
        Some(telling)
    }
}

pub(crate) fn text_channels(c: &Community) -> impl Iterator<Item = Id> + '_ {
    let text = |ch: &&ChannelKind| **ch == ChannelKind::Text;
    let channels = c.channels.iter().map(|(&id, ch)| (id, &ch.kind));
    channels
        .filter(move |(_, kind)| text(kind))
        .map(|(id, _)| id)
}

impl Names {
    /// The names key this device is to tell: the newest of those this
    /// identity made that no other key held opens; else the log's newest, or
    /// the newest it holds, where it heard that from someone. Not one it is done with, nor the
    /// log's first, which every message carries.
    pub(crate) fn names_key_to_tell(&self, view: &NamesView<'_>) -> Option<KeyId> {
        let c = view.community()?;
        let held = self.names_keys.roots().iter();
        let ids = held.filter_map(|key| c.names_key(&names::check(key)));
        let untold =
            ids.filter(|id| c.names_key_id != Some(*id) && !self.names_keys_told.contains(id));
        let (mine, others): (Vec<_>, Vec<_>) =
            untold.partition(|id| names::recover(&view.keys().identity, id).is_some());
        let order = |id: &KeyId| c.names_steps.get(&names::check_of(id)).map(|s| s.order);
        let heard = self.names_key_telling.as_ref().map(|t| t.id);
        let newest = |id: &KeyId| self.is_newest_to_tell(view, id) && heard == Some(*id);
        let mine = mine.into_iter().max_by_key(order);
        mine.or_else(|| others.into_iter().find(newest))
    }

    /// Has `telling_tick` look in `after` ms, or sooner where it
    /// will already, where a key is still to be told.
    pub(crate) fn plan_telling(&mut self, host: &mut NamesHost<'_>, after: u64) {
        if host.is_reading() {
            return;
        }
        let Some(id) = self.names_key_to_tell(&host.view()) else {
            self.names_key_telling = None;
            return;
        };
        let at = host.now_ms() + after;
        let telling = self.names_key_telling.take().filter(|t| t.id == id);
        let telling = telling.unwrap_or_else(|| Telling::new(id));
        self.names_key_telling = Some(Telling {
            at: Some(telling.at.map_or(at, |a| a.min(at))),
            ..telling
        });
    }

    /// The log took this device's `entry`, which makes the change `plain`
    /// before its names were sealed: a key it names, or that seals a name it
    /// writes, is told at once; one that seals only why someone went, with
    /// what follows shortly.
    pub(crate) fn named_names_key(
        &mut self,
        host: &mut NamesHost<'_>,
        entry: &Signed,
        plain: Option<&Change>,
    ) {
        let conversation = host.community().is_some_and(Community::is_conversation);
        let removes = matches!(plain, Some(Change::Kick(_) | Change::Ban(_)));
        let writes = !removes && plain.is_some_and(|c| names::writes_name(c, !conversation));
        if !writes && decode_entry(&entry.body).is_none_or(|e| e.names_key.is_none()) {
            return;
        }
        let next = self.names_key_row_at.map_or(0, |at| at + TELL_EVERY_MS);
        let wait = if writes {
            0
        } else {
            next.saturating_sub(host.now_ms())
        };
        self.plan_telling(host, wait);
        self.telling_tick(host);
    }

    pub(crate) fn telling_wakeup(&self, view: &NamesView<'_>) -> Option<u64> {
        let telling = self.names_key_telling.as_ref();
        let telling = telling.filter(|_| view.signed_in() && view.member())?;
        let turns = telling.turns.values().copied().filter(|&at| at != 0);
        telling.at.into_iter().chain(turns).min()
    }

    pub(crate) fn telling_tick(&mut self, host: &mut NamesHost<'_>) {
        if self
            .telling_wakeup(&host.view())
            .is_none_or(|at| host.now_ms() < at)
        {
            return;
        }
        let now = host.now_ms();
        let turns = {
            let Some(telling) = &mut self.names_key_telling else {
                return;
            };
            let looks = telling.at.is_some_and(|at| now >= at);
            let due = |at: &u64| *at != 0 && now >= *at;
            let turns = telling.turns.iter().filter(|(_, at)| due(at));
            let turns: Vec<Id> = turns.map(|(slot, _)| *slot).collect();
            for slot in &turns {
                telling.turns.remove(slot);
            }
            (looks, turns)
        };
        let (looks, turns) = turns;
        for slot in turns {
            self.tell_in(host, slot);
            host.sync_slot(self, slot);
        }
        if looks {
            self.tell_names_key(host);
        }
    }

    /// Before `entry`, just come: the members who see no text channel, where
    /// it may let them into one and there is a newer names key to have.
    pub(crate) fn members_in_no_channel(
        &self,
        view: &NamesView<'_>,
        entry: &pb::CommunityEntry,
    ) -> BTreeSet<PublicKey> {
        let Some(c) = view.community() else {
            return BTreeSet::new();
        };
        let lets_in = matches!(
            entry.change,
            Some(
                Change::SetMemberRoles(_)
                    | Change::SetOverwrite(_)
                    | Change::EditRole(_)
                    | Change::DeleteRole(_)
                    | Change::EditChannel(_)
                    | Change::CreateChannel(_)
            )
        );
        let live = view.signed_in() && view.member() && !view.fetching_entries();
        if !lets_in || !live || c.names_key_newest == c.names_key_id {
            return BTreeSet::new();
        }
        let mut blind: BTreeSet<PublicKey> = c.members.keys().copied().collect();
        for channel in text_channels(c) {
            if blind.is_empty() {
                break;
            }
            for member in c.channel_viewers(channel) {
                blind.remove(&member);
            }
        }
        blind
    }

    /// After an entry: those of `blind` who see a channel now are told the
    /// newest key there, though it was told before; and where a group it
    /// waits for can't take it any more, another is looked for.
    pub(crate) fn telling_after(&mut self, host: &mut NamesHost<'_>, blind: &BTreeSet<PublicKey>) {
        let waits = self.names_key_telling.as_ref().map(|t| &t.waits);
        if waits.is_some_and(|w| w.iter().any(|&slot| !self.may_tell_in(&host.view(), slot))) {
            self.plan_telling(host, 0);
        }
        let Some(c) = host.community().filter(|_| !blind.is_empty()) else {
            return;
        };
        let (gained, others): (BTreeSet<Id>, BTreeSet<Id>) =
            text_channels(c).partition(|&ch| !c.channel_viewers(ch).is_disjoint(blind));
        let newest = c
            .names_key_newest
            .filter(|id| self.names_keys.get(id).is_some());
        let (Some(id), false) = (newest, gained.is_empty()) else {
            return;
        };
        self.names_keys_told.remove(&id);
        match &mut self.names_key_telling {
            Some(telling) if telling.id == id => {
                telling.told.retain(|ch| !gained.contains(ch));
                telling.newcomers = true;
            }
            // This one tells its own first.
            Some(telling) if names::recover(&host.keys().identity, &telling.id).is_some() => return,
            telling => {
                let mut new = Telling::new(id);
                new.told = others;
                new.newcomers = true;
                *telling = Some(new);
            }
        }
        let (least, most) = RELAY_MS;
        self.plan_telling(host, least + random_below(most - least));
    }

    /// Whether the group in `slot` can take the key, now or once this device
    /// moved it: whoever went must be out of it first.
    fn may_tell_in(&self, view: &NamesView<'_>, slot: Id) -> bool {
        self.takes_key(view, slot) || view.may_commit(slot)
    }

    fn takes_key(&self, view: &NamesView<'_>, slot: Id) -> bool {
        let newest = view.slot_newest(slot);
        let group = view.slots().get(&slot).and_then(|s| s.group.as_ref());
        group
            .and_then(crate::Group::head)
            .is_some_and(|head| head.sequence >= newest)
    }

    /// Tells the key in the groups that reach whoever it hasn't, and is
    /// done with it once it reached everyone it can.
    fn tell_names_key(&mut self, host: &mut NamesHost<'_>) {
        let slots = self.slots_to_tell(&host.view());
        let telling = self.names_key_telling.as_ref();
        let relays = telling.is_some_and(|t| self.is_others(&host.view(), &t.id));
        let later: Vec<Id> = (slots.iter().copied())
            .filter(|&slot| relays && !self.takes_key(&host.view(), slot))
            .collect();
        let Some(telling) = &mut self.names_key_telling else {
            return;
        };
        telling.at = None;
        telling.waits.extend(&slots);
        telling
            .turns
            .extend(later.into_iter().map(|slot| (slot, 0)));
        if telling.waits.is_empty() {
            let id = telling.id;
            self.names_key_telling = None;
            self.names_keys_told.insert(id);
            // One that another opens is told no more.
            let c = host.community();
            let held = self.names_keys.roots().iter();
            let ids = held.filter_map(|key| c?.names_key(&names::check(key)));
            let roots: BTreeSet<KeyId> = ids.collect();
            self.names_keys_told.retain(|id| roots.contains(id));
            host.keep(Keep::State);
            // Two who name one at the same time each have to tell theirs.
            self.plan_telling(host, 0);
            return self.telling_tick(host);
        }
        for slot in slots {
            let now_ms = host.now_ms();
            self.names_key_row_at = Some(now_ms);
            self.tell_in(host, slot);
            host.sync_slot(self, slot);
        }
    }

    /// The fewest groups this device reads that reach every member who may
    /// not have the key being told, as near as taking the largest each time
    /// comes; one it is in already before one it isn't. One that can't take
    /// the key, nor be moved by this device, is chosen only for whom no other
    /// reaches, and reaches nobody while it waits.
    fn slots_to_tell(&self, view: &NamesView<'_>) -> Vec<Id> {
        let (Some(c), Some(telling)) = (view.community(), &self.names_key_telling) else {
            return Vec::new();
        };
        let me = view.identity();
        let mut reached = BTreeSet::from([me]);
        for &channel in &telling.told {
            reached.extend(self.members_reading(view, channel));
        }
        for &slot in telling.waits.iter().filter(|&&s| self.may_tell_in(view, s)) {
            reached.extend(self.members_reading(view, view.lead(slot)));
        }
        let step = c.names_steps.get(&names::check_of(&telling.id));
        let by = step.map(|s| s.by).filter(|by| *by != me);
        if let Some(by) = by.filter(|_| !telling.newcomers) {
            for channel in text_channels(c) {
                let may = c.channel_permissions(&by, channel, view.now());
                if may.contains(Permissions::VIEW_CHANNEL) {
                    reached.extend(self.members_reading(view, channel));
                }
            }
        }
        let texts = view.text_channel_ids().into_iter();
        let slots: BTreeSet<Id> = texts.filter_map(|ch| view.slot_of(ch)).collect();
        let slots = slots.into_iter().filter(|s| !telling.waits.contains(s));
        let mut groups: Vec<((bool, bool), Id, BTreeSet<PublicKey>)> = slots
            .map(|slot| {
                let inside = view.slots().get(&slot).is_some_and(|s| s.group.is_some());
                let order = (self.may_tell_in(view, slot), inside);
                (order, slot, self.members_reading(view, view.lead(slot)))
            })
            .collect();
        let mut chosen = Vec::new();
        loop {
            for (_, _, members) in &mut groups {
                members.retain(|m| !reached.contains(m));
            }
            groups.retain(|(_, _, members)| !members.is_empty());
            let best = (0..groups.len())
                .max_by_key(|&i| (groups[i].0, groups[i].2.len(), Reverse(groups[i].1)));
            let Some(best) = best else { break };
            let (_, slot, members) = groups.swap_remove(best);
            reached.extend(members);
            chosen.push(slot);
        }
        chosen
    }

    fn members_reading(&self, view: &NamesView<'_>, channel: Id) -> BTreeSet<PublicKey> {
        let c = view.community();
        c.map_or_else(BTreeSet::new, |c| c.channel_viewers(channel))
    }

    /// Whether this device could tell anyone a new key: it reads a text
    /// channel with someone else, or `c` has nobody else.
    pub(crate) fn names_key_reaches(&self, seen: &Seen<'_>, c: &Community) -> bool {
        let me = seen.me;
        let sees = |who: &PublicKey, channel| {
            let may = c.channel_permissions(who, channel, seen.now);
            may.contains(Permissions::VIEW_CHANNEL)
        };
        let mut texts = seen.text_channel_ids().into_iter();
        c.members.len() < 2 || texts.any(|ch| c.members.keys().any(|m| *m != me && sees(m, ch)))
    }

    /// Queues the message that tells the key in the group in `slot`, if it
    /// is to be told there, none is waiting, and whoever went is out of it.
    pub(crate) fn tell_in(&mut self, host: &mut NamesHost<'_>, slot: Id) {
        let telling = self.names_key_telling.as_ref();
        if !telling.is_some_and(|t| t.waits.contains(&slot)) {
            return;
        }
        if !self.takes_key(&host.view(), slot) {
            return;
        }
        let now = host.now_ms();
        let telling = self.names_key_telling.as_mut();
        if let Some(turn) = telling.and_then(|t| t.turns.get_mut(&slot)) {
            if *turn == 0 {
                *turn = now + 1 + random_below(TURN_MS);
            }
            return;
        }
        let Some(group) = host.slots().get(&slot).and_then(|s| s.group.as_ref()) else {
            return;
        };
        let channels = host.slot_channels(slot);
        let queued = |ch: &Id| {
            let outbox = host.engine.outbox.queues.get(ch);
            outbox.is_some_and(|o| o.iter().any(|o| matches!(o, Outgoing::NamesKey)))
        };
        if channels.iter().any(queued) {
            return;
        }
        let carried = |ch: &&Id| group.channel_epoch(**ch).is_some() && host.reads_texts(**ch);
        if let Some(&channel) = channels.iter().find(carried) {
            host.engine
                .outbox
                .queues
                .entry(channel)
                .or_default()
                .push_back(Outgoing::NamesKey);
        }
    }

    /// The server took a message of the group in `slot` that carried the
    /// names key `id`.
    pub(crate) fn told_names_key(&mut self, host: &mut NamesHost<'_>, slot: Id, id: KeyId) {
        let channels = host.slot_channels(slot);
        let done = {
            let Some(telling) = self.names_key_telling.as_mut().filter(|t| t.id == id) else {
                return;
            };
            telling.told.extend(channels);
            let waited = telling.waits.remove(&slot);
            telling.turns.remove(&slot);
            waited && telling.waits.is_empty() && telling.at.is_none()
        };
        host.keep(Keep::State);
        if done {
            self.tell_names_key(host);
        }
    }

    /// The server refused the message for it: tried again on the next
    /// connection.
    pub(crate) fn names_key_untold(&mut self, slot: Id) {
        if let Some(telling) = &mut self.names_key_telling {
            telling.waits.remove(&slot);
            telling.turns.remove(&slot);
        }
    }

    /// A message in `channel` carried the names key `id`.
    pub(crate) fn heard_names_key(&mut self, host: &mut NamesHost<'_>, channel: Id, id: KeyId) {
        let Some(slot) = host.slot_of(channel) else {
            return;
        };
        let c = host.community();
        let step = c.and_then(|c| c.names_steps.get(&names::check_of(&id)));
        let fresh = step.is_some_and(|s| host.now() < s.at.saturating_add(RELAY_DAYS * 86_400));
        let newest = self.is_newest_to_tell(&host.view(), &id);
        let of_another = names::recover(&host.keys().identity, &id).is_none();
        if fresh
            && newest
            && of_another
            && !self.names_keys_told.contains(&id)
            && self
                .names_key_to_tell(&host.view())
                .is_none_or(|t| t != id && self.is_others(&host.view(), &t))
        {
            self.names_key_telling = Some(Telling::new(id));
            let (least, most) = RELAY_MS;
            self.plan_telling(host, least + random_below(most - least));
        }
        self.told_names_key(host, slot, id);
    }

    /// Whether `id` names the log's newest key, or where this device lacks
    /// that one the newest it holds: a key nobody is told keeps no other from
    /// being told on.
    fn is_newest_to_tell(&self, view: &NamesView<'_>, id: &KeyId) -> bool {
        let Some(c) = view.community() else {
            return false;
        };
        let newest = c.names_key_newest;
        let held = || c.names_key(&names::check(&self.names_keys.newest(c)?));
        let lacked = newest.is_some_and(|id| self.names_keys.get(&id).is_none());
        (if lacked { held() } else { newest }) == Some(*id)
    }

    fn is_others(&self, view: &NamesView<'_>, id: &KeyId) -> bool {
        names::recover(&view.keys().identity, id).is_none()
    }
}
