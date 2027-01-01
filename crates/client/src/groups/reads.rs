//! What the rest of the engine reads of a slot, and the looks it is due.

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::Group;

use super::{Around, Groups};

impl Groups {
    /// The group in `slot`, if one is held or being started there.
    pub(crate) fn group_of(&self, slot: Id) -> Option<&Group> {
        self.slots.get(&slot).and_then(|s| s.group.as_ref())
    }

    /// [`Groups::group_of`], to open with or to doubt.
    pub(crate) fn group_mut(&mut self, slot: Id) -> Option<&mut Group> {
        self.slots.get_mut(&slot).and_then(|s| s.group.as_mut())
    }

    /// [`Groups::group_of`], unless it is one started here that the server
    /// hasn't ordered.
    pub(crate) fn ordered_group(&self, slot: Id) -> Option<&Group> {
        let s = self.slots.get(&slot).filter(|s| !s.unordered)?;
        s.group.as_ref()
    }

    /// [`Groups::wants_sync`] and [`Groups::ordered_group`], looked up once:
    /// for each message that arrives.
    pub(crate) fn standing(&self, slot: Id) -> (bool, Option<&Group>) {
        let Some(s) = self.slots.get(&slot) else {
            return (false, None);
        };
        (s.again, s.group.as_ref().filter(|_| !s.unordered))
    }

    /// The group in `slot`, and the one it is to replace.
    pub(crate) fn groups_of(&self, slot: Id) -> impl Iterator<Item = &Group> {
        let s = self.slots.get(&slot);
        s.into_iter()
            .flat_map(|s| [s.group.as_ref(), s.previous.as_ref()])
            .flatten()
    }

    /// Every group held, those to be replaced too.
    pub(crate) fn held(&self) -> impl Iterator<Item = &Group> {
        self.slots
            .values()
            .flat_map(|s| [s.group.as_ref(), s.previous.as_ref()])
            .flatten()
    }

    /// Whether `slot` has an ordered group that is this device's to read
    /// with, and behind on no entry it was told of.
    pub(crate) fn is_settled(&self, slot: Id) -> bool {
        self.slots.get(&slot).is_some_and(|s| {
            s.group.as_ref().is_some_and(|g| g.is_active()) && !s.unordered && s.beyond.is_none()
        })
    }

    /// Whether the slot's group can seal now, with no step under way.
    pub(crate) fn stands_ready(&self, slot: Id) -> bool {
        self.slots
            .get(&slot)
            .is_some_and(|s| s.group.is_some() && !s.busy && !s.again)
    }

    /// Whether something happened that calls for another sync of the slot.
    pub(crate) fn wants_sync(&self, slot: Id) -> bool {
        self.slots.get(&slot).is_some_and(|s| s.again)
    }

    /// The slots with no step under way.
    pub(crate) fn idle_slots(&self) -> Vec<Id> {
        let idle = self.slots.iter().filter(|(_, s)| !s.busy);
        idle.map(|(&slot, _)| slot).collect()
    }

    /// The slots whose group stood at a head past `base`.
    pub(crate) fn headed_past(&self, base: u64) -> Vec<Id> {
        let past = self.slots.iter().filter_map(|(&slot, s)| {
            let head = s.group.as_ref()?.head()?;
            (head.sequence > base).then_some(slot)
        });
        past.collect()
    }

    /// The slot's keys can't be counted on: the server's record forked.
    pub(crate) fn doubt_keys(&mut self, slot: Id) {
        if let Some(group) = self.group_mut(slot) {
            group.doubt_keys();
        }
    }

    /// The slots in no group with a welcome whose entry came, the log now
    /// ending at `head`.
    pub(crate) fn early_came(&self, head: u64) -> Vec<Id> {
        let came = |s: &super::slot::Slot| {
            let mut early = s.early.values();
            early.any(|e| e.tried.sequence < e.logged && e.logged <= head)
        };
        let slots = self.slots.iter();
        let due = slots.filter(|(_, s)| s.group.is_none() && came(s));
        due.map(|(&id, _)| id).collect()
    }

    /// Whether some group lacks segments the log places in it.
    pub(crate) fn any_lacks(&self, around: &Around<'_>) -> bool {
        self.slots
            .keys()
            .any(|&s| !self.lacks(around, s).is_empty())
    }

    /// When slots are to be looked at again (ms).
    pub(crate) fn wakeups(&self) -> impl Iterator<Item = u64> + '_ {
        let turns = self.slots.values().filter_map(|s| s.turn_at);
        turns.chain(self.slots.values().filter_map(|s| s.outside.look_at))
    }

    /// The slots whose turn to be looked at came by `now` (ms); each is told
    /// once.
    pub(crate) fn turns_due(&mut self, now: u64) -> Vec<Id> {
        self.slots
            .iter_mut()
            .filter(|(_, s)| s.turn_at.is_some_and(|at| now >= at))
            .map(|(&slot, s)| {
                s.turn_at = None;
                slot
            })
            .collect()
    }

    /// The server ranked the devices to commit the change of `slot` at
    /// `head`. Of a slot not held here, only while there are few of those;
    /// `channels` is how many the community has.
    pub(crate) fn ranks(&mut self, slot: Id, head: u64, ranked: &[Vec<u8>], channels: usize) {
        let room = self.slots.len() < channels + crate::MAX_UNKNOWN_CHANNELS;
        if !room && !self.slots.contains_key(&slot) {
            return;
        }
        let ranked = ranked
            .iter()
            .filter_map(|k| PublicKey::from_bytes(k).ok())
            .collect();
        self.slots.entry(slot).or_default().ranked = Some((head, ranked));
    }

    /// Each slot with the head its group stood at (0 without one), and the
    /// channels it lacks.
    pub(crate) fn all_lacking(&self, around: &Around<'_>) -> Vec<(Id, u64, Vec<Id>)> {
        let lacking = self.slots.iter().map(|(&slot, s)| {
            let of = s.group.as_ref().and_then(|g| g.head());
            let lacks = self.lacks(around, slot).into_iter().map(|(c, _)| c);
            (slot, of.map_or(0, |h| h.sequence), lacks.collect())
        });
        lacking.collect()
    }
}
