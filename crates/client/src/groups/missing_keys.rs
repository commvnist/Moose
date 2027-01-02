//! Messages sealed at steps of a channel's group that this device has no
//! key of: what was sent before it joined, and while the group went on
//! without it. Links bring the keys ([`super::links`]), or a member tells them
//! ([`super::told_keys`]), and the messages are fetched again then.

use moose_e2ee::encryption::Group;

use crate::out::Out;
use crate::{BTreeMap, BTreeSet, Event, Id, pb};

use super::{Around, Groups};

/// Messages remembered per channel; past this the oldest are forgotten
/// (reading back to them finds them again).
const MAX_MESSAGES: usize = 500;
/// When it is looked for first whether the server still has what lacks a key,
/// and when again, which is twice as long each time, so many times (ms).
const LOOKED_FOR_MS: u64 = 5 * 60 * 1000;
const LOOKED_FOR_AGAIN_MS: u64 = 60 * 60 * 1000;
const MAX_DOUBLINGS: u8 = 5;

/// What one channel lacks keys for.
#[derive(Default)]
pub(crate) struct MissingKeys {
    /// The messages by id, each with the epoch it was sealed at, and
    /// whether the keys held of that epoch failed to open it.
    messages: BTreeMap<u64, (u64, bool)>,
    /// When to look whether the server still has the messages, and how often
    /// it was looked for.
    look_at: Option<u64>,
    looks: u8,
}

impl MissingKeys {
    /// Message `id` was sealed at `epoch`, whose key isn't held, or whose
    /// keys `failed` to open it, none of them confirmed.
    pub(crate) fn note(&mut self, id: u64, epoch: u64, failed: bool) {
        self.messages.insert(id, (epoch, failed));
        if self.messages.len() > MAX_MESSAGES {
            self.messages.pop_first();
        }
    }

    #[cfg(test)]
    pub(crate) fn remembers(&self, id: u64) -> bool {
        self.messages.contains_key(&id)
    }

    fn lacks_any(&self) -> bool {
        !self.messages.is_empty()
    }

    /// Message `id` opened, or never will.
    pub(crate) fn done_with(&mut self, id: u64) {
        self.messages.remove(&id);
    }

    /// The messages to look for at the server at `now`: it may have lost
    /// them, or deleted them while this device was away, and then no key is
    /// to come for them, whatever is asked for and whoever holds one. After
    /// [`LOOKED_FOR_MS`], then after [`LOOKED_FOR_AGAIN_MS`] and ever longer.
    fn look(&mut self, now: u64) -> Vec<u64> {
        if self.messages.is_empty() {
            (self.look_at, self.looks) = (None, 0);
            return Vec::new();
        }
        if now < *self.look_at.get_or_insert(now + LOOKED_FOR_MS) {
            return Vec::new();
        }
        self.look_at = Some(now + (LOOKED_FOR_AGAIN_MS << self.looks.min(MAX_DOUBLINGS)));
        self.looks = self.looks.saturating_add(1);
        self.messages.keys().copied().collect()
    }

    /// The epochs whose keys are lacking: `group` holds none, or none that
    /// opens a message of that epoch.
    pub(super) fn lacking(&self, group: &Group, channel: Id) -> BTreeSet<u64> {
        let lacks = |(epoch, failed): &&(u64, bool)| {
            !group.has_key_for(channel, *epoch)
                || (*failed && !group.holds_confirmed_key(channel, *epoch))
        };
        let all = self.messages.values().filter(lacks);
        all.map(|(epoch, _)| *epoch).collect()
    }

    /// The messages that may open now, newest first.
    pub(crate) fn may_open(&self, group: &Group, channel: Id) -> Vec<u64> {
        let all = self.messages.iter().rev();
        all.filter(|(_, (epoch, failed))| !failed && group.has_key_for(channel, *epoch))
            .map(|(&id, _)| id)
            .collect()
    }

    /// Other keys of the steps `found` are held now: what failed to open may.
    pub(super) fn keys_found(&mut self, found: &BTreeSet<u64>) {
        for (epoch, failed) in self.messages.values_mut() {
            *failed &= !found.contains(epoch);
        }
    }
}

impl Groups {
    /// The server answered a request for the messages `ids` with those that
    /// `came`: no key is waited for to open one it no longer has.
    pub(crate) fn no_longer_there(&mut self, channel: Id, ids: &[u64], came: &pb::Messages) {
        let Some(ch) = self.channels.get_mut(&channel) else {
            return;
        };
        let shown = |m: &&pb::StoredMessage| m.deleted_hash.is_empty();
        let there: BTreeSet<u64> = (came.messages.iter().filter(shown).map(|m| m.id)).collect();
        for id in ids.iter().filter(|id| !there.contains(id)) {
            ch.groups.missing.done_with(*id);
            ch.groups.stays.done_with(*id);
        }
    }

    /// Tells the app of each channel where messages began or ceased to wait
    /// for keys. Where this member may not read history, nobody sends those,
    /// so it is never told to wait.
    pub(crate) fn tell_lacking(&mut self, around: &Around<'_>, out: &mut Out) {
        let changed: Vec<(Id, bool)> = {
            let channels = &self.channels;
            channels
                .iter()
                .filter_map(|(&channel, ch)| {
                    let lacks = ch.groups.missing.lacks_any() && around.seen.reads_history(channel);
                    (lacks != ch.groups.lacks_told).then_some((channel, lacks))
                })
                .collect()
        };
        for (channel, lacks) in changed {
            let first = around.clock.now_ms + LOOKED_FOR_MS;
            let ch = self.channels.entry(channel).or_default();
            ch.groups.lacks_told = lacks;
            if lacks {
                ch.groups.missing.look_at.get_or_insert(first);
            }
            out.tell(Event::LacksKeys { channel, lacks });
        }
    }

    /// When to look for messages again.
    pub(crate) fn missing_keys_wakeup(&self, ready: impl Fn(Id) -> bool) -> Option<u64> {
        let all = self.channels.iter().filter(|(id, _)| ready(**id));
        let missing = all.map(|(_, ch)| &ch.groups.missing);
        missing
            .filter(|missing| missing.lacks_any())
            .filter_map(|missing| missing.look_at)
            .min()
    }

    /// The messages that wait for a key, of the channels that are `ready`, to
    /// look whether the server still has them.
    #[must_use]
    pub(crate) fn look_for_messages(
        &mut self,
        around: &Around<'_>,
        ready: impl Fn(Id) -> bool,
    ) -> Vec<(Id, Vec<u64>)> {
        if !around.session.signed_in() {
            return Vec::new();
        }
        let now = around.clock.now_ms;
        self.channels
            .iter_mut()
            .filter(|(id, _)| ready(**id))
            .map(|(&channel, c)| (channel, c.groups.missing.look(now)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine;
    use moose_e2ee::encryption::{Head, HeldKey};

    /// Also where a key is held for its epoch, so that none is asked for.
    #[test]
    fn a_message_that_waits_for_a_key_is_looked_for_ever_more_rarely() {
        let mut missing = MissingKeys::default();
        assert!(missing.look(0).is_empty());
        missing.note(1, 3, true);
        let (mut now, mut looked) = (0, Vec::new());
        while looked.len() < 4 {
            if missing.look(now) == [1] {
                looked.push(now);
            }
            now += LOOKED_FOR_MS;
        }
        let again = |n: u64| LOOKED_FOR_MS + n * LOOKED_FOR_AGAIN_MS;
        assert_eq!(looked, [again(0), again(1), again(3), again(7)]);
        missing.done_with(1);
        assert_eq!((missing.look(now), missing.look_at), (vec![], None));
    }

    #[test]
    fn a_key_that_failed_to_open_a_message_leaves_it_lacking_until_one_is_confirmed() {
        let e = engine();
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let mut group = e.device().create_group(7, 5, head).unwrap();
        let offered = HeldKey {
            epoch: 3,
            key: [1; 32],
            vouched_by: vec![e.identity()],
            unchecked: false,
            by_link: 0,
        };
        group.adopt_channel_keys(7, vec![offered]);
        let mut missing = MissingKeys::default();
        missing.note(1, 3, false);
        assert_eq!(missing.lacking(&group, 7), BTreeSet::new());
        missing.note(1, 3, true);
        assert_eq!(missing.lacking(&group, 7), BTreeSet::from([3]));
        assert_eq!(missing.may_open(&group, 7), Vec::<u64>::new());
        group.adopt_channel_keys(7, vec![HeldKey::confirmed(3, [2; 32])]);
        assert_eq!(missing.lacking(&group, 7), BTreeSet::new());
    }
}
