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

//!
//! Names decides; the engine, which knows the groups and the outbox, carries
//! it out ([`Taker`], [`Tells`]).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{ChannelKind, Community, decode_entry};
use moose_core::keys::PublicKey;
use moose_core::names::{self, KeyId};
use moose_core::permissions::Permissions;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed};

use super::{Around, Names};
use crate::layout::Seen;
use crate::out::Out;
use crate::random_below;
use crate::session::Session;
use crate::{Id, Keep};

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

/// What the engine found of the group of one slot, as it stood when asked.
#[derive(Clone, Copy)]
pub(crate) struct Taker {
    pub(crate) slot: Id,
    /// The group's head has reached what the log asks of it (`slot_newest`).
    pub(crate) takes: bool,
    /// This device may move the group (`may_commit`): asked only where it
    /// doesn't take the key.
    pub(crate) may_move: bool,
    /// There is a group.
    pub(crate) inside: bool,
}

impl Taker {
    /// Whether the group can take the key, now or once this device moved it:
    /// whoever went must be out of it first.
    pub(crate) fn may_take(&self) -> bool {
        self.takes || self.may_move
    }
}

/// What is left to do of telling a key once it was looked where.
#[must_use = "the engine has to carry it out"]
pub(crate) enum Tells {
    /// Done with this one: another may be due at once.
    Done,
    /// To be queued and synced in these groups, one by one.
    In(Vec<Id>),
}

/// Whether what is being told is to be looked at right away.
#[must_use = "the engine has to look"]
pub(crate) enum Look {
    No,
    Now,
}

/// What of a telling is due.
#[must_use = "what was due is no longer noted"]
pub(crate) struct Due {
    /// The groups in which this device's turn has come.
    pub(crate) turns: Vec<Id>,
    /// Whether to see where it is still to be told.
    pub(crate) looks: bool,
}

/// What follows once a group has the key.
#[must_use = "the key may have reached everyone"]
pub(crate) enum Left {
    Waits,
    /// No group waits for it: where else it is to be told has to be seen.
    Nothing,
}

/// A message carried the key `id`: the group it came in has it.
#[must_use = "the group has to be noted as told"]
pub(crate) struct Carried(pub(crate) KeyId);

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
    pub(crate) fn names_key_to_tell(&self, around: &Around<'_>) -> Option<KeyId> {
        let c = around.community()?;
        let held = self.names_keys.roots().iter();
        let ids = held.filter_map(|key| c.names_key(&names::check(key)));
        let untold =
            ids.filter(|id| c.names_key_id != Some(*id) && !self.names_keys_told.contains(id));
        let (mine, others): (Vec<_>, Vec<_>) =
            untold.partition(|id| names::recover(around.identity, id).is_some());
        let order = |id: &KeyId| c.names_steps.get(&names::check_of(id)).map(|s| s.order);
        let heard = self.names_key_telling.as_ref().map(|t| t.id);
        let newest = |id: &KeyId| self.is_newest_to_tell(around, id) && heard == Some(*id);
        let mine = mine.into_iter().max_by_key(order);
        mine.or_else(|| others.into_iter().find(newest))
    }

    /// Has `telling_tick` look in `after` ms, or sooner where it
    /// will already, where a key is still to be told.
    pub(crate) fn plan_telling(&mut self, around: &Around<'_>, after: u64) {
        if around.session.is_reading() {
            return;
        }
        let Some(id) = self.names_key_to_tell(around) else {
            self.names_key_telling = None;
            return;
        };
        let at = around.clock.now_ms + after;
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
        around: &Around<'_>,
        entry: &Signed,
        plain: Option<&Change>,
    ) -> Look {
        let conversation = around.community().is_some_and(Community::is_conversation);
        let removes = matches!(plain, Some(Change::Kick(_) | Change::Ban(_)));
        let writes = !removes && plain.is_some_and(|c| names::writes_name(c, !conversation));
        if !writes && decode_entry(&entry.body).is_none_or(|e| e.names_key.is_none()) {
            return Look::No;
        }
        let next = self.names_key_row_at.map_or(0, |at| at + TELL_EVERY_MS);
        let wait = if writes {
            0
        } else {
            next.saturating_sub(around.clock.now_ms)
        };
        self.plan_telling(around, wait);
        Look::Now
    }

    pub(crate) fn telling_wakeup(&self, session: &Session) -> Option<u64> {
        let telling = self.names_key_telling.as_ref();
        let telling = telling.filter(|_| session.signed_in() && session.member())?;
        let turns = telling.turns.values().copied().filter(|&at| at != 0);
        telling.at.into_iter().chain(turns).min()
    }

    /// Takes what is due by `now` (ms), where anything is.
    pub(crate) fn telling_due(&mut self, session: &Session, now: u64) -> Option<Due> {
        if self.telling_wakeup(session).is_none_or(|at| now < at) {
            return None;
        }
        let telling = self.names_key_telling.as_mut()?;
        let looks = telling.at.is_some_and(|at| now >= at);
        let due = |at: &u64| *at != 0 && now >= *at;
        let turns = telling.turns.iter().filter(|(_, at)| due(at));
        let turns: Vec<Id> = turns.map(|(slot, _)| *slot).collect();
        for slot in &turns {
            telling.turns.remove(slot);
        }
        Some(Due { turns, looks })
    }

    /// Before `entry`, just come: the members who see no text channel, where
    /// it may let them into one and there is a newer names key to have.
    pub(crate) fn members_in_no_channel(
        &self,
        around: &Around<'_>,
        fetching_entries: bool,
        entry: &pb::CommunityEntry,
    ) -> BTreeSet<PublicKey> {
        let Some(c) = around.community() else {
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
        let live = around.session.signed_in() && around.session.member() && !fetching_entries;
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

    /// The groups the key being told waits for.
    pub(crate) fn telling_waits(&self) -> impl Iterator<Item = Id> + '_ {
        let waits = self.names_key_telling.iter().flat_map(|t| &t.waits);
        waits.copied()
    }

    /// After an entry: those of `blind` who see a channel now are told the
    /// newest key there, though it was told before; and where a group it
    /// waits for can't take it any more (`stuck`), another is looked for.
    pub(crate) fn telling_after(
        &mut self,
        around: &Around<'_>,
        stuck: bool,
        blind: &BTreeSet<PublicKey>,
    ) {
        if stuck {
            self.plan_telling(around, 0);
        }
        let Some(c) = around.community().filter(|_| !blind.is_empty()) else {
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
            Some(telling) if names::recover(around.identity, &telling.id).is_some() => return,
            telling => {
                let mut new = Telling::new(id);
                new.told = others;
                new.newcomers = true;
                *telling = Some(new);
            }
        }
        let (least, most) = RELAY_MS;
        self.plan_telling(around, least + random_below(most - least));
    }

    /// Looks where the key being told is still to be told, by what the
    /// engine found of the groups (`takers`: those of all text channels and
    /// those it waits for), and is done with it once it reached everyone it
    /// can.
    pub(crate) fn tell_names_key(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        takers: &[Taker],
    ) -> Tells {
        let slots = self.slots_to_tell(around, takers);
        let telling = self.names_key_telling.as_ref();
        let relays = telling.is_some_and(|t| self.is_others(around, &t.id));
        let takes = |slot| takers.iter().any(|t| t.slot == slot && t.takes);
        let later: Vec<Id> = (slots.iter().copied())
            .filter(|&slot| relays && !takes(slot))
            .collect();
        let Some(telling) = &mut self.names_key_telling else {
            return Tells::In(Vec::new());
        };
        telling.at = None;
        telling.waits.extend(&slots);
        telling
            .turns
            .extend(later.into_iter().map(|slot| (slot, 0)));
        if !telling.waits.is_empty() {
            return Tells::In(slots);
        }
        let id = telling.id;
        self.names_key_telling = None;
        self.names_keys_told.insert(id);
        // One that another opens is told no more.
        let c = around.community();
        let held = self.names_keys.roots().iter();
        let ids = held.filter_map(|key| c?.names_key(&names::check(key)));
        let roots: BTreeSet<KeyId> = ids.collect();
        self.names_keys_told.retain(|id| roots.contains(id));
        out.keep(Keep::State);
        // Two who name one at the same time each have to tell theirs.
        self.plan_telling(around, 0);
        Tells::Done
    }

    /// The key is queued for a group by a message for that alone.
    pub(crate) fn row_goes(&mut self, now_ms: u64) {
        self.names_key_row_at = Some(now_ms);
    }

    /// The fewest groups this device reads that reach every member who may
    /// not have the key being told, as near as taking the largest each time
    /// comes; one it is in already before one it isn't. One that can't take
    /// the key, nor be moved by this device, is chosen only for whom no other
    /// reaches, and reaches nobody while it waits.
    fn slots_to_tell(&self, around: &Around<'_>, takers: &[Taker]) -> Vec<Id> {
        let (Some(c), Some(telling)) = (around.community(), &self.names_key_telling) else {
            return Vec::new();
        };
        let me = around.me();
        let mut reached = BTreeSet::from([me]);
        for &channel in &telling.told {
            reached.extend(self.members_reading(around, channel));
        }
        let waited = takers.iter().filter(|t| telling.waits.contains(&t.slot));
        for taker in waited.filter(|t| t.may_take()) {
            reached.extend(self.members_reading(around, around.seen.lead(taker.slot)));
        }
        let step = c.names_steps.get(&names::check_of(&telling.id));
        let by = step.map(|s| s.by).filter(|by| *by != me);
        if let Some(by) = by.filter(|_| !telling.newcomers) {
            for channel in text_channels(c) {
                let may = c.channel_permissions(&by, channel, around.clock.now);
                if may.contains(Permissions::VIEW_CHANNEL) {
                    reached.extend(self.members_reading(around, channel));
                }
            }
        }
        // Any it doesn't wait for is the group of a text channel.
        let others = takers.iter().filter(|t| !telling.waits.contains(&t.slot));
        let mut groups: Vec<((bool, bool), Id, BTreeSet<PublicKey>)> = others
            .map(|taker| {
                let order = (taker.may_take(), taker.inside);
                let members = self.members_reading(around, around.seen.lead(taker.slot));
                (order, taker.slot, members)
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

    fn members_reading(&self, around: &Around<'_>, channel: Id) -> BTreeSet<PublicKey> {
        let c = around.community();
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

    /// Whether the key being told waits for the group in `slot`.
    pub(crate) fn is_to_tell(&self, slot: Id) -> bool {
        let telling = self.names_key_telling.as_ref();
        telling.is_some_and(|t| t.waits.contains(&slot))
    }

    /// Whether the message for the key may be queued in the group in `slot`,
    /// which waits for it and takes it, at `now` (ms). Where this device is
    /// to take a turn there that it hasn't drawn yet, that is drawn.
    #[must_use = "the message has to be queued"]
    pub(crate) fn turn_has_come(&mut self, slot: Id, now: u64) -> bool {
        let telling = self.names_key_telling.as_mut();
        if let Some(turn) = telling.and_then(|t| t.turns.get_mut(&slot)) {
            if *turn == 0 {
                *turn = now + 1 + random_below(TURN_MS);
            }
            return false;
        }
        true
    }

    /// The server took a message of the group in `slot`, which carries
    /// `channels`, that carried the names key `id`.
    pub(crate) fn told_names_key(
        &mut self,
        out: &mut Out,
        channels: Vec<Id>,
        slot: Id,
        id: KeyId,
    ) -> Left {
        let done = {
            let Some(telling) = self.names_key_telling.as_mut().filter(|t| t.id == id) else {
                return Left::Waits;
            };
            telling.told.extend(channels);
            let waited = telling.waits.remove(&slot);
            telling.turns.remove(&slot);
            waited && telling.waits.is_empty() && telling.at.is_none()
        };
        out.keep(Keep::State);
        if done { Left::Nothing } else { Left::Waits }
    }

    /// The server refused the message for it: tried again on the next
    /// connection.
    pub(crate) fn names_key_untold(&mut self, slot: Id) {
        if let Some(telling) = &mut self.names_key_telling {
            telling.waits.remove(&slot);
            telling.turns.remove(&slot);
        }
    }

    /// A message carried the names key `id`: it may be for this device to
    /// tell on.
    pub(crate) fn heard_names_key(&mut self, around: &Around<'_>, id: KeyId) -> Carried {
        let c = around.community();
        let step = c.and_then(|c| c.names_steps.get(&names::check_of(&id)));
        let fresh =
            step.is_some_and(|s| around.clock.now < s.at.saturating_add(RELAY_DAYS * 86_400));
        let newest = self.is_newest_to_tell(around, &id);
        let of_another = names::recover(around.identity, &id).is_none();
        if fresh
            && newest
            && of_another
            && !self.names_keys_told.contains(&id)
            && self
                .names_key_to_tell(around)
                .is_none_or(|t| t != id && self.is_others(around, &t))
        {
            self.names_key_telling = Some(Telling::new(id));
            let (least, most) = RELAY_MS;
            self.plan_telling(around, least + random_below(most - least));
        }
        Carried(id)
    }

    /// Whether `id` names the log's newest key, or where this device lacks
    /// that one the newest it holds: a key nobody is told keeps no other from
    /// being told on.
    fn is_newest_to_tell(&self, around: &Around<'_>, id: &KeyId) -> bool {
        let Some(c) = around.community() else {
            return false;
        };
        let newest = c.names_key_newest;
        let held = || c.names_key(&names::check(&self.names_keys.newest(c)?));
        let lacked = newest.is_some_and(|id| self.names_keys.get(&id).is_none());
        (if lacked { held() } else { newest }) == Some(*id)
    }

    fn is_others(&self, around: &Around<'_>, id: &KeyId) -> bool {
        names::recover(around.identity, id).is_none()
    }
}

#[cfg(test)]
mod tests;
