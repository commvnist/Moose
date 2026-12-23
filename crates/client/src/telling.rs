//! Telling a names key named after the log's first to the members who may
//! not have it. It rides every message; where no message of someone who has
//! it is likely, one that shows nothing carries it. Those are stored like
//! any other and take their place in a page of history, so they are few:
//! only in as many channels as reach everyone, and one for all the keys
//! named shortly after another.
//!
//! Whoever named a key tells it in the channels they read. A device that
//! heard it there tells it on in channels whose readers it can't have
//! reached that way.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use moose_core::community::{ChannelKind, Community, decode_entry};
use moose_core::keys::PublicKey;
use moose_core::names::{self, KeyId};
use moose_core::permissions::Permissions;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed};

use crate::sealed::random_below;
use crate::{Engine, Id, Keep, Outgoing};

/// How long after one such message the next waits, where the key sealed no
/// more than why someone went.
const TELL_EVERY_MS: u64 = 10 * 60 * 1000;
/// How long the pages asked for on connecting have to come: one may show
/// the key as told.
pub(crate) const PAGES_COME_MS: u64 = 5_000;
/// Those who heard a key wait between these, so the first to tell it on
/// spares the others.
const RELAY_MS: (u64, u64) = (10_000, 60_000);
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
}

impl Telling {
    fn new(id: KeyId) -> Self {
        Self {
            id,
            told: BTreeSet::new(),
            waits: BTreeSet::new(),
            at: None,
        }
    }

    pub(crate) fn saved(&self) -> pb::NamesKeyTelling {
        pb::NamesKeyTelling {
            key_id: self.id.to_vec(),
            told: self.told.iter().copied().collect(),
        }
    }

    pub(crate) fn of(saved: &pb::NamesKeyTelling) -> Option<Self> {
        let mut telling = Self::new(saved.key_id.as_slice().try_into().ok()?);
        telling.told.extend(&saved.told);
        Some(telling)
    }
}

impl Engine {
    /// The names key this device is to tell: the newest of those this
    /// identity made that no other key held opens; else the log's newest,
    /// where it heard that from someone. Not one it is done with, nor the
    /// log's first, which every message carries.
    pub(crate) fn names_key_to_tell(&self) -> Option<KeyId> {
        let c = self.community.as_ref()?;
        let held = self.names_keys.roots().iter();
        let ids = held.filter_map(|key| c.names_key(&names::check(key)));
        let untold =
            ids.filter(|id| c.names_key_id != Some(*id) && !self.names_keys_told.contains(id));
        let (mine, others): (Vec<_>, Vec<_>) =
            untold.partition(|id| names::recover(&self.keys.identity, id).is_some());
        let order = |id: &KeyId| c.names_steps.get(&names::check_of(id)).map(|s| s.order);
        let heard = self.names_key_telling.as_ref().map(|t| t.id);
        let newest = |id: &KeyId| c.names_key_newest == Some(*id) && heard == Some(*id);
        let mine = mine.into_iter().max_by_key(order);
        mine.or_else(|| others.into_iter().find(newest))
    }

    /// Has [`Engine::telling_tick`] look in `after` ms, or sooner where it
    /// will already, where a key is still to be told.
    pub(crate) fn plan_telling(&mut self, after: u64) {
        if self.is_reading() {
            return;
        }
        let Some(id) = self.names_key_to_tell() else {
            self.names_key_telling = None;
            return;
        };
        let at = self.now_ms + after;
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
    pub(crate) fn named_names_key(&mut self, entry: &Signed, plain: Option<&Change>) {
        let conversation = self
            .community
            .as_ref()
            .is_some_and(Community::is_conversation);
        let removes = matches!(plain, Some(Change::Kick(_) | Change::Ban(_)));
        let writes = !removes && plain.is_some_and(|c| names::writes_name(c, !conversation));
        if !writes && decode_entry(&entry.body).is_none_or(|e| e.names_key.is_none()) {
            return;
        }
        let next = self.names_key_row_at.map_or(0, |at| at + TELL_EVERY_MS);
        let wait = if writes {
            0
        } else {
            next.saturating_sub(self.now_ms)
        };
        self.plan_telling(wait);
        self.telling_tick();
    }

    pub(crate) fn telling_wakeup(&self) -> Option<u64> {
        let telling = self.names_key_telling.as_ref();
        let telling = telling.filter(|_| self.signed_in && self.member);
        telling.and_then(|t| t.at)
    }

    pub(crate) fn telling_tick(&mut self) {
        if self.telling_wakeup().is_some_and(|at| self.now_ms >= at) {
            self.tell_names_key();
        }
    }

    /// Tells the key in the groups that reach whoever it hasn't, and is
    /// done with it once it reached everyone it can.
    fn tell_names_key(&mut self) {
        let slots = self.slots_to_tell();
        let Some(telling) = &mut self.names_key_telling else {
            return;
        };
        telling.at = None;
        telling.waits.extend(&slots);
        if telling.waits.is_empty() {
            let id = telling.id;
            self.names_key_telling = None;
            self.names_keys_told.insert(id);
            // One that another opens is told no more.
            let c = self.community.as_ref();
            let held = self.names_keys.roots().iter();
            let ids = held.filter_map(|key| c?.names_key(&names::check(key)));
            let roots: BTreeSet<KeyId> = ids.collect();
            self.names_keys_told.retain(|id| roots.contains(id));
            self.keep(Keep::State);
            // Two who name one at the same time each have to tell theirs.
            self.plan_telling(0);
            return self.telling_tick();
        }
        for slot in slots {
            self.names_key_row_at = Some(self.now_ms);
            self.tell_in(slot);
            self.sync_slot(slot);
        }
    }

    /// The fewest groups this device reads that reach every member who may
    /// not have the key being told, as near as taking the largest each time
    /// comes; one it is in already before one it isn't.
    fn slots_to_tell(&self) -> Vec<Id> {
        let (Some(c), Some(telling)) = (&self.community, &self.names_key_telling) else {
            return Vec::new();
        };
        let me = self.identity();
        let mut reached = BTreeSet::from([me]);
        for &channel in &telling.told {
            reached.extend(self.members_reading(channel));
        }
        for &slot in &telling.waits {
            reached.extend(self.members_reading(self.lead(slot)));
        }
        let step = c.names_steps.get(&names::check_of(&telling.id));
        if let Some(by) = step.map(|s| s.by).filter(|by| *by != me) {
            let of_text = |ch: &ChannelKind| *ch == ChannelKind::Text;
            for (&channel, _) in c.channels.iter().filter(|(_, ch)| of_text(&ch.kind)) {
                let may = c.channel_permissions(&by, channel, self.now);
                if may.contains(Permissions::VIEW_CHANNEL) {
                    reached.extend(self.members_reading(channel));
                }
            }
        }
        let texts = self.text_channels().into_iter();
        let slots: BTreeSet<Id> = texts.filter_map(|(ch, _)| self.slot_of(ch)).collect();
        let slots = slots.into_iter().filter(|s| !telling.waits.contains(s));
        let mut groups: Vec<(bool, Id, BTreeSet<PublicKey>)> = slots
            .map(|slot| {
                let inside = self.slots.get(&slot).is_some_and(|s| s.group.is_some());
                (inside, slot, self.members_reading(self.lead(slot)))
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

    fn members_reading(&self, channel: Id) -> BTreeSet<PublicKey> {
        let c = self.community.as_ref();
        c.map_or_else(BTreeSet::new, |c| c.channel_viewers(channel))
    }

    /// Whether this device could tell anyone a new key: it reads a text
    /// channel with someone else, or `c` has nobody else.
    pub(crate) fn names_key_reaches(&self, c: &Community) -> bool {
        let me = self.identity();
        let sees = |who: &PublicKey, channel| {
            let may = c.channel_permissions(who, channel, self.now);
            may.contains(Permissions::VIEW_CHANNEL)
        };
        let mut texts = self.text_channels().into_iter();
        c.members.len() < 2
            || texts.any(|(ch, _)| c.members.keys().any(|m| *m != me && sees(m, ch)))
    }

    /// Queues the message that tells the key in the group in `slot`, if it
    /// is to be told there, none is waiting, and whoever went is out of it.
    pub(crate) fn tell_in(&mut self, slot: Id) {
        let telling = self.names_key_telling.as_ref();
        if !telling.is_some_and(|t| t.waits.contains(&slot)) {
            return;
        }
        let newest = self.slot_newest(slot);
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
        let up_to_date = |g: &&crate::Group| g.head().is_some_and(|h| h.sequence >= newest);
        let Some(group) = group.filter(up_to_date) else {
            return;
        };
        let channels = self.slot_channels(slot);
        let queued = |ch: &Id| {
            let outbox = self.channels.get(ch).map(|ch| &ch.outbox);
            outbox.is_some_and(|o| o.iter().any(|o| matches!(o, Outgoing::NamesKey)))
        };
        if channels.iter().any(queued) {
            return;
        }
        let texts = self.text_channels();
        let carried = |ch: &&Id| {
            group.channel_epoch(**ch).is_some() && texts.iter().any(|(text, _)| text == *ch)
        };
        if let Some(&channel) = channels.iter().find(carried) {
            let ch = self.channels.entry(channel).or_default();
            ch.outbox.push_back(Outgoing::NamesKey);
        }
    }

    /// The server took a message of the group in `slot` that carried the
    /// names key `id`.
    pub(crate) fn told_names_key(&mut self, slot: Id, id: KeyId) {
        let channels = self.slot_channels(slot);
        let Some(telling) = self.names_key_telling.as_mut().filter(|t| t.id == id) else {
            return;
        };
        telling.told.extend(channels);
        let waited = telling.waits.remove(&slot);
        let done = waited && telling.waits.is_empty() && telling.at.is_none();
        self.keep(Keep::State);
        if done {
            self.tell_names_key();
        }
    }

    /// The server refused the message for it: tried again on the next
    /// connection.
    pub(crate) fn names_key_untold(&mut self, slot: Id) {
        if let Some(telling) = &mut self.names_key_telling {
            telling.waits.remove(&slot);
        }
    }

    /// A message in `channel` carried the names key `id`.
    pub(crate) fn heard_names_key(&mut self, channel: Id, id: KeyId) {
        let Some(slot) = self.slot_of(channel) else {
            return;
        };
        let c = self.community.as_ref();
        let step = c.and_then(|c| c.names_steps.get(&names::check_of(&id)));
        let fresh = step.is_some_and(|s| self.now < s.at.saturating_add(RELAY_DAYS * 86_400));
        let newest = c.is_some_and(|c| c.names_key_newest == Some(id));
        let of_another = names::recover(&self.keys.identity, &id).is_none();
        if fresh
            && newest
            && of_another
            && !self.names_keys_told.contains(&id)
            && self
                .names_key_to_tell()
                .is_none_or(|t| t != id && self.is_others(&t))
        {
            self.names_key_telling = Some(Telling::new(id));
            let (least, most) = RELAY_MS;
            self.plan_telling(least + random_below(most - least));
        }
        self.told_names_key(slot, id);
    }

    fn is_others(&self, id: &KeyId) -> bool {
        names::recover(&self.keys.identity, id).is_none()
    }
}
