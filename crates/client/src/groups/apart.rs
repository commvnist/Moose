//! Where this device stood in its channels. A wrong welcome lets it into a
//! group that nobody else is in, and nothing there shows that: what others
//! write doesn't open, as what anybody makes up doesn't either. So whoever comes
//! into another group tells the keys of where it was alone, and asks for those
//! of what it couldn't open there ([`super::told_keys`], where the rules are that
//! this keeps to as well).

use moose_core::told::{MARK, Step};
use moose_e2ee::encryption::{EpochKey, Group, Head, is_marked, key_mark};
use moose_proto::Message as _;

use crate::random_below;
use crate::{BTreeMap, BTreeSet, Id, PublicKey, pb};

use super::told_keys::{ASKED_IN_A_MESSAGE, HOUR, TOGETHER};
use super::{Around, Groups};

/// Of how many keys of one step it is kept where this device had them from, also
/// if its group doesn't hold them: twice as many as a group holds.
const STOOD_AT_ONE_STEP: usize = 8;
/// The texts kept that open with no key held. Whose they are nobody can tell, so
/// each may be somebody's: where there are more, some of them by chance go, which
/// are found again as the person reads there.
const UNOPENED_KEPT: usize = 4_000;
/// Of so many it is saved how often they were asked for.
const ASKED_SAVED: usize = 500;
/// How long after each asking the key of a text is asked for again (seconds),
/// the last time for ever: whoever has it may come back at any time, or it is
/// made up.
const ASK_AGAIN: [u64; 5] = [30, 600, 3_600, 6 * 3_600, 24 * 3_600];
/// How long another member's request for the key of a text puts this device's own
/// off, once (seconds): by then it is answered.
const PUT_OFF: u64 = 20;
/// Asking is spread, as each device that lacks a key would ask: by this, a tenth
/// of a second for each device there, and a quarter of what was waited for.
const ASK_MS: u64 = 2_000;
const ASK_SPREAD_MS: u64 = 4_000;
/// From when on (by the server's clock) no text without a mark is read: apps
/// after 0.17.2 mark each, and by then no other is in use.
const MARKED_SINCE: u64 = 1_801_440_000; // 1 February 2027

/// Whether `m` is one that this device reads with those before it: marked with
/// its key, or of before there were marks.
pub(crate) fn is_of_some_key(m: &pb::StoredMessage) -> bool {
    m.server_time < MARKED_SINCE || is_marked(&m.envelope)
}

/// The key of a text, as far as somebody told it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TextKey {
    #[default]
    Unknown,
    /// This one, by whom.
    Told(EpochKey, PublicKey),
    /// It opened nothing, so nothing does.
    Useless,
}

/// A text no key held opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unopened {
    pub(crate) epoch: u64,
    nonce: Vec<u8>,
    mark: Vec<u8>,
    /// No key of its step is held, or none that is known to be right, and links
    /// may lead to one ([`super::links`]): the members aren't asked for it yet.
    pub(crate) lacking: bool,
    /// The group isn't at its step yet: it is read again there. Where the server
    /// was put back to a backup, that may be long after.
    ahead: bool,
    pub(crate) key: TextKey,
    /// As the server says it, for [`GivenUp`].
    server_time: u64,
}

/// So often the key of a text is asked for before it counts as one that nobody
/// brings.
const ASKS_BEFORE_GIVING_UP: u32 = 2;

/// A text that opens with no key held, and for whose key nothing more is
/// expected: the app is told of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GivenUp {
    pub(crate) id: u64,
    pub(crate) server_time: u64,
}

impl Unopened {
    /// `m`, if no key that `group` holds of its step made it.
    pub(crate) fn of(group: &Group, m: &pb::StoredMessage) -> Option<Self> {
        if m.control {
            return None;
        }
        let ahead = group.channel_epoch(m.channel)? < m.epoch;
        let e = pb::Envelope::decode(m.envelope.as_slice()).ok()?;
        let marked = e.epoch == m.epoch && e.nonce.len() == 24 && e.key_mark.len() == 32;
        let held = |e: &pb::Envelope| group.key_marked(m.channel, e.epoch, &e.nonce, &e.key_mark);
        (marked && held(&e).is_none()).then(|| Self {
            epoch: m.epoch,
            nonce: e.nonce,
            mark: e.key_mark,
            lacking: !group.holds_confirmed_key(m.channel, m.epoch),
            ahead,
            key: TextKey::Unknown,
            server_time: m.server_time,
        })
    }

    /// This text, stored as `id` and asked for `times`, if nothing more is
    /// expected of it.
    fn given_up(&self, id: u64, times: u32) -> Option<GivenUp> {
        let no_more = match self.key {
            TextKey::Useless => true,
            TextKey::Unknown => times >= ASKS_BEFORE_GIVING_UP,
            TextKey::Told(..) => false,
        };
        (no_more && !self.lacking && !self.ahead).then_some(GivenUp {
            id,
            server_time: self.server_time,
        })
    }

    pub(crate) fn is_of(&self, epoch: u64, key: &EpochKey) -> bool {
        self.epoch == epoch && key_mark(key, &self.nonce)[..] == self.mark
    }

    /// Whether its key is to be asked for.
    fn waits(&self) -> bool {
        !self.lacking && !self.ahead && self.key == TextKey::Unknown
    }
}

/// How often the key of a text was asked for, and when last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Asked {
    times: u32,
    at: u64,
    /// The member who asked for the same since, and when.
    by: Option<(PublicKey, u64)>,
}

impl Asked {
    fn again_after(self) -> u64 {
        let nth = |n: u32| ASK_AGAIN[ASK_AGAIN.len().min(n as usize) - 1];
        self.times.checked_sub(1).map_or(0, |n| nth(n + 1))
    }

    fn due(self) -> u64 {
        let put_off = self.by.map_or(0, |(_, at)| at + PUT_OFF);
        self.at.saturating_add(self.again_after()).max(put_off)
    }

    fn done(&mut self, at: u64) {
        (self.times, self.at) = (self.times.saturating_add(1), at);
        self.by = None;
    }

    /// Another member asked for the same. That puts this device's own request
    /// off once, as the answer may be for them alone. Once a second one asks, it
    /// is for all who may have the key ([`super::told_keys`]), so this device's
    /// would bring nothing more, if that one is `believed`.
    fn by_another(&mut self, by: PublicKey, at: u64, believed: bool) {
        match self.by {
            _ if self.due() > at.saturating_add(PUT_OFF) => {}
            None => self.by = Some((by, at)),
            Some((other, since)) => {
                if believed && other != by && at < since + TOGETHER {
                    self.done(at);
                }
            }
        }
    }
}

/// Which half of the others this device believes where it can't check. Nobody
/// else knows, so nobody can count on it, while among many the first few still
/// spare the rest the same.
#[derive(Clone, Copy, Debug)]
struct Coin([u8; 32]);

impl Default for Coin {
    fn default() -> Self {
        Self(moose_core::keys::random_bytes())
    }
}

impl PartialEq for Coin {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Coin {}

impl Coin {
    /// Whether `by` is believed of what was asked for so many times: of all in
    /// one request alike, or what is left of it would be asked for in many.
    fn of(self, times: u32, by: &PublicKey) -> bool {
        key_mark(
            &self.0,
            &[&times.to_be_bytes(), &by.as_bytes()[..]].concat(),
        )[0] & 1
            == 0
    }
}

/// When it is by the server's clock (seconds) and by this device's own (ms),
/// and among how many devices.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Now {
    pub(crate) clock: u64,
    pub(crate) ms: u64,
    pub(crate) among: usize,
}

/// A key by its own mark.
pub(crate) type KeyId = (u64, [u8; 32]);

pub(crate) fn id_of((epoch, key): &Step) -> KeyId {
    (*epoch, key_mark(key, &[]))
}

/// Where this device had a key from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stood {
    /// The log entry its group was under. By its hash too, as another may take
    /// its place in the log.
    head: Head,
    /// It stands there still, or did last, and heard nobody else.
    alone: bool,
}

/// Where this device stood in a channel, and what it couldn't open there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stays {
    /// By key, as groups may have had one each of the same step. None goes for
    /// being old: whoever was away may ask for it at any time, and without this
    /// it is told only to those who may read the past. So there are about as many
    /// as this device's groups took steps, whose keys they hold as well.
    stood: BTreeMap<KeyId, Stood>,
    unopened: BTreeMap<u64, Unopened>,
    /// What came of asking for the keys of those.
    asked: BTreeMap<u64, Asked>,
    /// Those the app is yet to be told of.
    given_up: Vec<GivenUp>,
    /// When to look for what is due (ms), and when that is (seconds).
    ask: Option<(u64, u64)>,
    /// The newest control message read, and whether all until then were on this
    /// connection.
    rows_to: u64,
    rows_whole: bool,
    /// From when on (by the server's clock) all control messages were read,
    /// once some were since the app was opened.
    rows_from: u64,
    rows_known: bool,
    coin: Coin,
}

impl Stays {
    /// The channel's group is another. The keys of the one before that nobody
    /// else may have. What was said there may have reached nobody who is here,
    /// so it counts no more.
    fn moved(&mut self) -> BTreeSet<KeyId> {
        self.asked.clear();
        self.ask = None;
        let alone = self.stood.iter_mut().filter(|(_, s)| s.alone);
        alone
            .map(|(id, s)| {
                s.alone = false;
                *id
            })
            .collect()
    }

    /// Its group gives this device `key`, under the log entry `head`. Of that
    /// step, the group holds the keys `held`.
    fn stepped(&mut self, key: KeyId, head: Head, alone: bool, held: &[EpochKey]) {
        let of = (key.0, [0; 32])..=(key.0, [0xff; 32]);
        if self.stood.range(of).count() >= STOOD_AT_ONE_STEP {
            let held: Vec<KeyId> = held.iter().map(|held| id_of(&(key.0, *held))).collect();
            (self.stood).retain(|id, _| id.0 != key.0 || held.contains(id));
        }
        self.stood.entry(key).or_insert(Stood { head, alone });
    }

    /// Somebody else is in the group.
    pub(crate) fn heard_beside(&mut self) {
        self.stood.values_mut().for_each(|s| s.alone = false);
    }

    /// The log entries this device's groups were under at `epoch`.
    pub(crate) fn heads_at(&self, epoch: u64) -> Vec<Head> {
        let of = (epoch, [0; 32])..=(epoch, [0xff; 32]);
        self.stood.range(of).map(|(_, s)| s.head).collect()
    }

    /// The log entry this device's group was under as it gave it `key`.
    pub(crate) fn under(&self, key: &KeyId) -> Option<Head> {
        self.stood.get(key).map(|s| s.head)
    }

    /// Whether this device may have been a reader at `epoch`: it had a key then,
    /// or before. Others judge it by the log as they tell a key.
    pub(crate) fn stood_at(&self, epoch: u64) -> bool {
        let first = self.stood.keys().next();
        first.is_some_and(|(first, _)| *first <= epoch)
    }

    /// Keeps `text`, stored as `id`, for a key that may be told, if this
    /// device may read it: it `reads` the history, or was there. Answers that.
    pub(crate) fn unopened(&mut self, id: u64, mut text: Unopened, reads: bool) -> bool {
        let may = reads || self.stood_at(text.epoch);
        if may {
            if text.key == TextKey::Unknown {
                text.key = self.key_of(id);
            }
            let times = self.asked(id).times;
            self.given_up.extend(text.given_up(id, times));
            self.unopened.insert(id, text);
            if self.unopened.len() > UNOPENED_KEPT {
                self.make_room();
            }
        }
        may
    }

    /// One goes: what nothing opens, else one of the step with the most, as
    /// whoever stores many can only do so at the step that is; and only then one
    /// whose key was told.
    fn make_room(&mut self) {
        let kind = |t: &Unopened| match t.key {
            TextKey::Useless => 0,
            TextKey::Unknown => 1,
            TextKey::Told(..) => 2,
        };
        let first = self.unopened.values().map(kind).min();
        let first = |t: &Unopened| Some(kind(t)) == first;
        let mut of = BTreeMap::<u64, usize>::new();
        for text in self.unopened.values().filter(|t| first(t)) {
            *of.entry(text.epoch).or_default() += 1;
        }
        let Some((&epoch, &n)) = of.iter().max_by_key(|(_, n)| **n) else {
            return;
        };
        let of = self.unopened.iter();
        let of = of.filter(|(_, t)| first(t) && t.epoch == epoch);
        let id = of.map(|(id, _)| *id).nth(random_below(n as u64) as usize);
        id.into_iter().for_each(|id| self.done_with(id));
    }

    /// No link leads to the keys of the steps that are `over`: the members are
    /// asked for those of the texts.
    pub(super) fn nothing_leads_to(&mut self, over: impl Fn(u64) -> bool) {
        for (id, text) in self.unopened.iter_mut() {
            if text.lacking && over(text.epoch) {
                text.lacking = false;
                let times = self.asked.get(id).map_or(0, |asked| asked.times);
                self.given_up.extend(text.given_up(*id, times));
            }
        }
    }

    /// What is known of the key of the text `id`.
    pub(crate) fn key_of(&self, id: u64) -> TextKey {
        self.unopened.get(&id).map_or(TextKey::Unknown, |t| t.key)
    }

    /// The text `id` opened, or is gone.
    pub(crate) fn done_with(&mut self, id: u64) {
        self.unopened.remove(&id);
        self.asked.remove(&id);
    }

    /// The texts whose key was told, of a step before `now`, and those that are
    /// ahead no more.
    pub(crate) fn may_open(&self, now: u64) -> Vec<u64> {
        let may = |t: &Unopened| match t.key {
            TextKey::Told(..) if t.epoch < now => true,
            _ => t.ahead && t.epoch <= now,
        };
        let all = self.unopened.iter().filter(|(_, t)| may(t));
        all.map(|(id, _)| *id).collect()
    }

    pub(crate) fn take_given_up(&mut self) -> Vec<GivenUp> {
        std::mem::take(&mut self.given_up)
    }

    /// `key` is told for `epoch`, by `from`. What it is the key of keeps it, or
    /// whoever tells many others would push it out before the text is read.
    pub(crate) fn told(&mut self, epoch: u64, key: &EpochKey, from: PublicKey) {
        for text in self.unopened.values_mut() {
            if text.key == TextKey::Unknown && text.is_of(epoch, key) {
                text.key = TextKey::Told(*key, from);
            }
        }
    }

    fn asked(&self, id: u64) -> Asked {
        self.asked.get(&id).copied().unwrap_or_default()
    }

    fn waiting(&self) -> impl Iterator<Item = (u64, &Unopened)> {
        let all = self.unopened.iter().map(|(id, text)| (*id, text));
        all.filter(|(_, text)| text.waits())
    }

    /// Sees to it that what waits is asked for once it is due.
    pub(crate) fn ask_soon(&mut self, now: Now) {
        let due = self.waiting().map(|(id, _)| self.asked(id).due()).min();
        let Some(due) = due else {
            self.ask = None;
            return;
        };
        // Not chosen anew while something was due sooner, or whoever asks for
        // some text would have the others wait each time.
        if self.ask.is_some_and(|(_, planned)| planned <= due) {
            return;
        }
        let wait = 1_000 * due.saturating_sub(now.clock);
        let spread = ASK_SPREAD_MS + 100 * now.among as u64 + wait / 4;
        let at = now.ms + ASK_MS + wait + random_below(spread);
        self.ask = Some((at, due));
    }

    pub(crate) fn ask_at(&self) -> Option<u64> {
        self.ask.map(|(at, _)| at)
    }

    pub(crate) fn put_off(&mut self, until: u64) {
        self.ask = self.ask.map(|(_, due)| (until, due));
    }

    /// What to ask for, what was asked for least before the rest: whoever
    /// stores what nobody can open is one of all. Where there is room, what is
    /// due soon goes along.
    pub(crate) fn ask(&mut self, now: Now) -> Vec<pb::MarkedText> {
        self.ask = None;
        let mut due: Vec<_> = (self.waiting())
            .map(|(id, text)| (self.asked(id), text))
            .map(|(asked, text)| {
                let later = asked.due().saturating_sub(now.clock);
                (later, asked, random_below(u64::MAX), text)
            })
            // Not what another asked for just now.
            .filter(|(later, asked, ..)| {
                *later == 0 || asked.by.is_none() && *later <= asked.again_after() / 2
            })
            .map(|(later, asked, by_chance, text)| (later, asked.times, by_chance, text))
            .collect();
        if due.iter().all(|(later, ..)| *later > 0) {
            return Vec::new();
        }
        due.sort_by_key(|(later, times, by_chance, _)| (*later, *times, *by_chance));
        let text = |(.., t): (u64, u32, u64, &Unopened)| pb::MarkedText {
            epoch: t.epoch,
            nonce: t.nonce.clone(),
            key_mark: t.mark[..MARK].to_vec(),
        };
        due.into_iter().take(ASKED_IN_A_MESSAGE).map(text).collect()
    }

    /// `by` asked for the keys of `texts` at `at`, or this device itself: those
    /// that are just what a text here says of its key count.
    pub(crate) fn asked_for(
        &mut self,
        texts: &[pb::MarkedText],
        by: Option<PublicKey>,
        at: u64,
        now: Now,
    ) {
        let at = at.min(now.clock);
        let named: BTreeSet<(u64, &[u8], &[u8])> = (texts.iter())
            .map(|t| (t.epoch, t.nonce.as_slice(), t.key_mark.as_slice()))
            .collect();
        let is_named = |t: &Unopened| named.contains(&(t.epoch, &t.nonce[..], &t.mark[..MARK]));
        for (id, text) in self.unopened.iter().filter(|(_, t)| is_named(t)) {
            let asked = self.asked.entry(*id).or_default();
            let before = asked.times;
            match by {
                None => asked.done(at),
                Some(by) => {
                    let believed = self.coin.of(asked.times, &by);
                    asked.by_another(by, at, believed);
                }
            }
            if before < ASKS_BEFORE_GIVING_UP {
                self.given_up.extend(text.given_up(*id, asked.times));
            }
        }
        while self.asked.len() > UNOPENED_KEPT {
            self.asked.pop_first();
        }
        self.ask_soon(now);
    }

    /// The newest control messages were read, of which there may be more: what
    /// this device missed of them may have told the key of something.
    pub(crate) fn rows_read(&mut self, rows: &[pb::StoredMessage], more: bool) {
        let ids = || rows.iter().map(|m| m.id);
        let missed = more && ids().min().is_some_and(|oldest| oldest > self.rows_to);
        if missed {
            let again = |asked: &mut Asked| (asked.at, asked.by) = (0, None);
            self.asked.values_mut().for_each(again);
        }
        if missed || !self.rows_known {
            let oldest = rows.iter().map(|m| m.server_time).min();
            self.rows_from = oldest.filter(|_| more).unwrap_or(0);
            self.rows_known = true;
        }
        self.rows_to = ids().max().unwrap_or(0).max(self.rows_to);
        self.rows_whole = true;
    }

    /// Whether a message of `by` at `at` counts as read by everybody. They pass
    /// over what is too much within an hour, so where this device doesn't know
    /// that whole hour, it believes only some.
    pub(crate) fn all_read(&self, by: &PublicKey, at: u64) -> bool {
        self.rows_from == 0 || at >= self.rows_from + HOUR || self.coin.of(u32::MAX, by)
    }

    /// The control message `id` came.
    pub(crate) fn row_came(&mut self, id: u64) {
        if self.rows_whole {
            self.rows_to = self.rows_to.max(id);
        }
    }

    pub(crate) fn disconnected(&mut self) {
        (self.ask, self.rows_whole) = (None, false);
    }

    /// With the keys that are still `untold`.
    fn saved(&self, channel: Id, untold: &BTreeSet<KeyId>) -> Option<pb::ChannelStay> {
        let mut stood: Vec<pb::StoodUnder> = Vec::new();
        for (id, s) in &self.stood {
            let new = pb::StoodUnder {
                epoch: id.0,
                keys: id.1.to_vec(),
                head: s.head.sequence,
                alone: s.alone,
                untold: untold.contains(id),
                head_hash: s.head.hash.to_vec(),
            };
            let goes_on = |last: &&mut pb::StoodUnder| {
                last.epoch + (last.keys.len() / 32) as u64 == new.epoch
                    && (last.head, last.alone, last.untold) == (new.head, new.alone, new.untold)
                    && last.head_hash == new.head_hash
            };
            match stood.last_mut().filter(goes_on) {
                Some(last) => last.keys.extend(new.keys),
                None => stood.push(new),
            }
        }
        let asked = |(&id, asked): (&u64, &Asked)| {
            let (by, by_at) = asked
                .by
                .map_or_else(Default::default, |(by, at)| (by.to_vec(), at));
            pb::TextAsked {
                id,
                times: asked.times,
                at: asked.at,
                by,
                by_at,
            }
        };
        (!self.stood.is_empty()).then(|| pb::ChannelStay {
            channel,
            stood,
            asked: (self.asked.iter().rev().take(ASKED_SAVED).map(asked)).collect(),
            rows_to: self.rows_to,
        })
    }

    /// As it was saved, and the keys that were still untold.
    fn restored(s: &pb::ChannelStay) -> (Self, BTreeSet<KeyId>) {
        let ids = |s: &pb::StoodUnder| {
            let keys = s.keys.as_chunks().0.to_vec();
            (s.epoch..).zip(keys)
        };
        let stood = |s: &pb::StoodUnder| {
            let head = Head {
                sequence: s.head,
                hash: s.head_hash.as_slice().try_into().ok()?,
            };
            let alone = s.alone;
            Some(ids(s).map(move |id| (id, Stood { head, alone })))
        };
        let asked = |a: &pb::TextAsked| {
            let (times, at) = (a.times, a.at);
            let by = key(&a.by).map(|by| (by, a.by_at));
            (a.id, Asked { times, at, by })
        };
        let stays = Self {
            stood: s.stood.iter().filter_map(stood).flatten().collect(),
            asked: s.asked.iter().map(asked).collect(),
            rows_to: s.rows_to,
            ..Self::default()
        };
        let untold = s.stood.iter().filter(|s| s.untold);
        (stays, untold.flat_map(ids).collect())
    }
}

impl Groups {
    /// The slot's group carries `channel` from here on, or is another one:
    /// others may lack the keys of where this device was, as it does theirs.
    #[must_use]
    pub(crate) fn stands_in_another(
        &mut self,
        around: &Around<'_>,
        slot: Id,
        channel: Id,
    ) -> Option<(Now, Vec<u64>)> {
        let clock = around.session.server_clock().at(around.clock.now);
        let ms = around.clock.now_ms;
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
        let group = group.filter(|g| g.channel_epoch(channel).is_some())?;
        let now = Now {
            clock,
            ms,
            among: group.members().len(),
        };
        let ch = self.channels.entry(channel).or_default();
        let alone = own_keys(group, channel, ch.groups.stays.moved());
        ch.groups.telling.moved(alone, now);
        Some((now, self.stepped_in(around, slot, channel)))
    }

    /// The last of [`Groups::stands_in_another`], once what it gave was read
    /// again.
    pub(crate) fn ask_soon(&mut self, channel: Id, now: Now) {
        let ch = self.channels.entry(channel).or_default();
        ch.groups.stays.ask_soon(now);
    }

    /// Keeps the key that the slot's group gives `channel` now.
    #[must_use]
    pub(crate) fn stepped_in(&mut self, around: &Around<'_>, slot: Id, channel: Id) -> Vec<u64> {
        let Some(s) = self.slots.get(&slot) else {
            return Vec::new();
        };
        let group = s.group.as_ref();
        if let Some((key, head, held)) = group.and_then(|g| gives(g, channel)) {
            let ch = self.channels.entry(channel).or_default();
            (ch.groups.stays).stepped(id_of(&key), head, s.alone_with.is_some(), &held);
        }
        self.open_with_told(around, channel)
    }

    pub(crate) fn now_in(&self, around: &Around<'_>, channel: Id) -> Now {
        let slot = around
            .seen
            .slot_of(channel)
            .and_then(|slot| self.slots.get(&slot));
        let group = slot.and_then(|s| s.group.as_ref());
        Now {
            clock: around.session.server_clock().at(around.clock.now),
            ms: around.clock.now_ms,
            among: group.map_or(0, |g| g.members().len()),
        }
    }

    /// The texts given up since the last call, by their channel.
    pub(crate) fn take_given_up(&mut self) -> Vec<(Id, GivenUp)> {
        let all = self.channels.iter_mut().flat_map(|(channel, ch)| {
            let given = ch.groups.stays.take_given_up();
            given.into_iter().map(|g| (*channel, g))
        });
        all.collect()
    }

    pub(crate) fn stays_saved(&self) -> Vec<pb::ChannelStay> {
        let all = self.channels.iter();
        all.filter_map(|(channel, ch)| ch.groups.stays.saved(*channel, &ch.groups.telling.untold()))
            .collect()
    }

    /// Of a group held of which nothing was saved, where it stands now is
    /// all that is known.
    pub(crate) fn restore_stays(&mut self, stays: &[pb::ChannelStay]) {
        let mut untold = BTreeMap::new();
        for s in stays {
            let ch = self.channels.entry(s.channel).or_default();
            let (stays, left) = Stays::restored(s);
            ch.groups.stays = stays;
            untold.insert(s.channel, left);
        }
        for s in self.slots.values() {
            let Some(group) = &s.group else {
                continue;
            };
            for channel in group.channels() {
                let ch = self.channels.entry(channel).or_default();
                if ch.groups.stays.stood.is_empty()
                    && let Some((key, head, held)) = gives(group, channel)
                {
                    (ch.groups.stays).stepped(id_of(&key), head, s.alone_with.is_some(), &held);
                }
                let untold = untold.remove(&channel).unwrap_or_default();
                ch.groups
                    .telling
                    .moved(own_keys(group, channel, untold), Now::default());
                ch.groups.telling.interrupted();
            }
        }
    }
}

/// The key that `group` gives `channel` now, the log entry it is under, and all
/// keys it holds of that step.
fn gives(group: &Group, channel: Id) -> Option<(Step, Head, Vec<EpochKey>)> {
    let key = group.key_now(channel)?;
    Some((key, group.head()?, group.keys_at(channel, key.0)))
}

/// Those of the keys `ids` that `group` holds as this device's own.
fn own_keys(group: &Group, channel: Id, ids: BTreeSet<KeyId>) -> Vec<Step> {
    let own = |id: KeyId| {
        let keys = group.own_keys(channel, id.0).into_iter();
        keys.map(move |key| (id.0, key)).find(|k| id_of(k) == id)
    };
    ids.into_iter().filter_map(own).collect()
}

/// Who did something is kept by their key.
pub(crate) fn key(bytes: &[u8]) -> Option<PublicKey> {
    PublicKey::from_bytes(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unopened(epoch: u64, key: u8) -> Unopened {
        let nonce = vec![key; 24];
        Unopened {
            epoch,
            mark: key_mark(&[key; 32], &nonce).to_vec(),
            nonce,
            lacking: false,
            ahead: false,
            key: TextKey::Unknown,
            server_time: 1_000,
        }
    }

    #[test]
    fn a_text_is_given_up_once_its_key_was_asked_for_twice() {
        let mut stays = Stays::default();
        stays.unopened(1, unopened(5, 1), true);
        let lacking = Unopened {
            lacking: true,
            ..unopened(5, 2)
        };
        stays.unopened(2, lacking, true);
        let asks: Vec<pb::MarkedText> = [1, 2]
            .map(|key| unopened(5, key))
            .map(|t| pb::MarkedText {
                epoch: t.epoch,
                nonce: t.nonce,
                key_mark: t.mark[..MARK].to_vec(),
            })
            .into();
        let given = |stays: &mut Stays| {
            let all = stays.take_given_up().into_iter();
            all.map(|g| g.id).collect::<Vec<_>>()
        };
        stays.asked_for(&asks, None, 1_000, at(1_000));
        assert!(given(&mut stays).is_empty(), "somebody may still answer");
        stays.asked_for(&asks, None, 1_031, at(1_031));
        // Not the one whose epoch's keys are lacking.
        assert_eq!(given(&mut stays), [1]);
        stays.asked_for(&asks, None, 1_700, at(1_700));
        assert!(given(&mut stays).is_empty(), "told once");
        // Read again, it is told again.
        stays.unopened(1, unopened(5, 1), true);
        assert_eq!(given(&mut stays), [1]);
    }

    fn reopened(stays: &Stays) -> Stays {
        let saved = stays.saved(1, &BTreeSet::new()).unwrap();
        Stays::restored(&saved).0
    }

    fn entry(sequence: u64) -> Head {
        let hash = [sequence as u8; 32];
        Head { sequence, hash }
    }

    fn step(epoch: u64) -> KeyId {
        id_of(&(epoch, [epoch as u8; 32]))
    }

    fn at(clock: u64) -> Now {
        let (ms, among) = (clock * 1_000, 10);
        Now { clock, ms, among }
    }

    fn someone() -> PublicKey {
        moose_core::keys::SigningKey::generate().public()
    }

    #[test]
    fn a_text_is_asked_for_as_long_as_it_waits_ever_less_often() {
        let mut stays = Stays::default();
        stays.stepped(step(5), entry(1), false, &[]);
        stays.unopened(70, unopened(6, 1), true);
        let mut now = 1_000_000;
        for wait in [&[0][..], &ASK_AGAIN, &[86_400; 3]].concat() {
            stays.ask_soon(at(now));
            let ms = stays.ask_at().unwrap() - now * 1_000;
            let least = ASK_MS + wait * 1_000;
            let spread = ASK_SPREAD_MS + 1_000 + wait * 250;
            assert!((least..least + spread).contains(&ms), "{ms} after {wait}");
            now += ms.div_ceil(1_000);
            // However often the app is opened, too.
            stays.disconnected();
            stays = reopened(&stays);
            stays.unopened(70, unopened(6, 1), true);
            stays.ask_soon(at(now));
            let asks = stays.ask(at(now));
            assert_eq!(asks.len(), 1);
            stays.asked_for(&asks, None, now, at(now));
            assert_eq!(stays.ask(at(now + 1)), []);
        }
        stays.done_with(70);
        assert_eq!(reopened(&stays).asked, BTreeMap::new());
    }

    /// And not again, whoever that is, also once the app was closed.
    #[test]
    fn a_request_puts_another_members_off_once() {
        let mut stays = Stays::default();
        stays.stepped(step(5), entry(1), false, &[]);
        stays.unopened(70, unopened(6, 1), true);
        stays.ask_soon(at(1_000));
        let first = stays.ask_at().unwrap();
        let asks = stays.ask(at(1_000));
        stays.ask_soon(at(1_000));
        let planned = stays.ask;
        let other = someone();
        for n in 0..100 {
            let clock = 1_000 + n;
            stays.asked_for(&asks, Some(other), clock, at(clock));
            stays = reopened(&stays);
            stays.unopened(70, unopened(6, 1), true);
            assert_eq!(stays.ask(at(clock)).len(), usize::from(n >= PUT_OFF));
        }
        assert!(planned.is_some() && first < 1_020_000);
        // Not one again later, whoever that is.
        let mut later = stays.clone();
        for n in 0..100 {
            let clock = 1_000 + TOGETHER + n;
            later.asked_for(&asks, Some(someone()), clock, at(clock));
            assert_eq!(later.ask(at(clock)).len(), 1);
        }
        // A second one's is answered to all, so it counts as this device's own,
        // and so for the next time; if this device believes them.
        let (believed, not): (Vec<_>, Vec<_>) = (0..200)
            .map(|_| someone())
            .partition(|by| stays.coin.of(0, by));
        assert!(believed.len().abs_diff(not.len()) < 80);
        for by in not {
            stays.asked_for(&asks, Some(by), 1_100, at(1_100));
        }
        assert_eq!(stays.ask(at(1_100)).len(), 1);
        stays.asked_for(&asks, Some(believed[0]), 1_100, at(1_100));
        assert_eq!(stays.asked[&70].due(), 1_100 + ASK_AGAIN[0]);
        assert_eq!(stays.asked[&70].times, 1);
        // One long before it is due again says nothing.
        stays.asked_for(&asks, Some(other), 1_100, at(1_100));
        assert_eq!(stays.asked[&70].by, None);
        stays.asked_for(&asks, Some(other), 1_125, at(1_125));
        assert_eq!(stays.asked[&70].due(), 1_125 + PUT_OFF);
        stays.asked_for(&asks, None, 1_145, at(1_145));
        assert_eq!(stays.asked[&70].due(), 1_145 + ASK_AGAIN[1]);
    }

    /// They pass over what is too much within an hour, and so must this device
    /// know what was said in it.
    #[test]
    fn a_message_counts_as_read_by_all_if_the_hour_before_is_known() {
        let row = |n: u64| pb::StoredMessage {
            id: n,
            server_time: 10_000 + n,
            ..Default::default()
        };
        let by: Vec<PublicKey> = (0..64).map(|_| someone()).collect();
        let read = |stays: &Stays, at| by.iter().filter(|by| stays.all_read(by, at)).count();
        let mut stays = Stays::default();
        stays.rows_read(&[row(80), row(90)], true);
        assert!((10..54).contains(&read(&stays, 10_079 + HOUR)));
        assert_eq!(read(&stays, 10_080 + HOUR), 64);
        // What follows on that leaves nothing out, and what doesn't does.
        stays.disconnected();
        stays.rows_read(&[row(90), row(300)], true);
        assert_eq!(read(&stays, 10_080 + HOUR), 64);
        stays.rows_read(&[row(400), row(500)], true);
        assert!(read(&stays, 10_399 + HOUR) < 54);
        // All there are.
        let mut stays = Stays::default();
        stays.rows_read(&[row(80), row(90)], false);
        assert_eq!(read(&stays, 10_080), 64);
    }

    /// Or who makes up what looks much like it would have the others silent.
    #[test]
    fn only_a_request_for_the_very_text_counts() {
        let mut stays = Stays::default();
        stays.unopened(70, unopened(6, 1), true);
        let asks = stays.ask(at(1_000));
        let mut like = vec![asks[0].clone(); 3];
        like[0].nonce[0] ^= 1;
        like[1].epoch += 1;
        like[2].key_mark[0] ^= 1;
        for n in 0..100 {
            stays.asked_for(&like, Some(someone()), 1_000 + n, at(1_000 + n));
        }
        assert_eq!(stays.ask(at(1_100)).len(), 1);
        assert_eq!(stays.asked, BTreeMap::new());
        // Nor is another choice of when to ask made for each.
        stays.ask_soon(at(1_000));
        let planned = stays.ask;
        for n in 0..100 {
            stays.asked_for(&asks, Some(someone()), 1_000 + n, at(1_000 + n));
        }
        assert_eq!(stays.ask, planned);
    }

    /// Nobody there may have heard what was asked in the group before.
    #[test]
    fn what_was_asked_in_another_group_is_asked_again() {
        let mut stays = Stays::default();
        stays.stepped(step(5), entry(1), true, &[]);
        stays.unopened(70, unopened(5, 1), false);
        let asks = stays.ask(at(1_000));
        stays.asked_for(&asks, None, 1_000, at(1_000));
        stays.asked_for(&asks, Some(someone()), 1_031, at(1_031));
        assert_eq!(stays.ask(at(1_032)), []);
        stays.moved();
        assert_eq!(stays.ask(at(1_032)).len(), 1);
    }

    #[test]
    fn what_was_told_meanwhile_and_not_read_is_asked_for_at_once() {
        let row = |id| pb::StoredMessage {
            id,
            ..Default::default()
        };
        let mut stays = Stays::default();
        stays.unopened(70, unopened(6, 1), true);
        stays.rows_read(&[row(80), row(90)], true);
        let asks = stays.ask(at(1_000));
        stays.asked_for(&asks, None, 1_000, at(1_000));
        stays.row_came(95);
        stays.disconnected();
        // What comes now says nothing of what was before.
        stays.row_came(400);
        let mut other = stays.clone();
        stays.rows_read(&[row(95), row(300)], true);
        assert_eq!(stays.ask(at(1_001)), []);
        other.rows_read(&[row(96), row(300)], false);
        assert_eq!(other.ask(at(1_001)), []);
        other.rows_read(&[row(301), row(400)], true);
        assert_eq!(other.ask(at(1_001)).len(), 1);
    }

    /// Or whoever stores what nobody can open would use up what is asked for
    /// others.
    #[test]
    fn all_are_asked_for_in_turn() {
        let mut stays = Stays::default();
        for id in 0..150 {
            stays.unopened(id, unopened(6, id as u8), true);
        }
        for _ in 0..7 {
            let asks = stays.ask(at(1_000));
            assert!(asks.len() <= ASKED_IN_A_MESSAGE);
            stays.asked_for(&asks, None, 1_000, at(1_000));
        }
        assert!((0..150).all(|id| stays.asked(id).times == 1));
    }

    #[test]
    fn what_is_due_soon_is_asked_for_along_with_the_rest() {
        let mut stays = Stays::default();
        stays.unopened(70, unopened(6, 1), true);
        let asks = stays.ask(at(1_000));
        stays.asked_for(&asks, None, 1_000, at(1_000));
        assert_eq!(stays.clone().ask(at(1_020)), []);
        stays.unopened(71, unopened(6, 2), true);
        assert_eq!(stays.clone().ask(at(1_010)).len(), 1);
        assert_eq!(stays.clone().ask(at(1_020)).len(), 2);
        // Not where somebody else asked for it just before.
        stays.asked_for(&asks, Some(someone()), 1_019, at(1_019));
        assert_eq!(stays.ask(at(1_020)).len(), 1);
    }

    /// And what goes is found again.
    #[test]
    fn whoever_stores_much_pushes_out_what_is_of_their_own_step() {
        let mut stays = Stays::default();
        for id in 0..100 {
            stays.unopened(id, unopened(5, 1), true);
        }
        let of_five = |stays: &Stays| stays.unopened.values().filter(|t| t.epoch == 5).count();
        let most = 1_000 + UNOPENED_KEPT as u64;
        for id in 1_000..most + 2_000 {
            assert!(stays.unopened(id, unopened(6, 2), true));
        }
        assert_eq!(
            (stays.unopened.len(), of_five(&stays)),
            (UNOPENED_KEPT, 100)
        );
        // By chance and not by age, so of the ones there first some stay.
        let first = stays.unopened.range(1_000..2_000).count();
        assert!((300..900).contains(&first), "{first} of 1000");
        // What nothing opens goes first of all, wherever.
        stays.unopened.get_mut(&7).unwrap().key = TextKey::Useless;
        stays.unopened(500, unopened(6, 2), true);
        assert!(!stays.unopened.contains_key(&7) && of_five(&stays) == 99);
        // Read again, it is kept as it was at first.
        assert!(stays.unopened(7, unopened(5, 1), true) && stays.unopened.contains_key(&7));
    }

    /// Whenever the one or the other comes, and once the step is over.
    #[test]
    fn a_told_key_is_kept_with_what_it_is_of() {
        let mut stays = Stays::default();
        let by = someone();
        for (id, epoch, key) in [(1, 6, 1), (2, 6, 2), (3, 7, 1)] {
            stays.unopened(id, unopened(epoch, key), true);
        }
        stays.told(6, &[1; 32], by);
        stays.told(6, &[9; 32], by);
        assert_eq!((stays.may_open(6), stays.may_open(7)), (vec![], vec![1]));
        stays.told(6, &[2; 32], by);
        // However much else comes, and though it is read again.
        for id in 1_000..6_000 {
            stays.unopened(id, unopened(6, 1), true);
        }
        stays.unopened(2, unopened(6, 2), true);
        assert_eq!(stays.may_open(8), [1, 2]);
        assert_eq!(stays.key_of(2), TextKey::Told([2; 32], by));
        stays.done_with(1);
        assert_eq!(stays.may_open(8), [2]);
        assert!(stays.unopened.len() <= UNOPENED_KEPT);
    }

    /// As where the server was put back to a backup, and counts on from there.
    #[test]
    fn a_text_of_a_step_to_come_is_read_again_there() {
        let mut stays = Stays::default();
        stays.stepped(step(5), entry(1), false, &[]);
        let ahead = Unopened {
            ahead: true,
            ..unopened(6, 1)
        };
        stays.unopened(3, ahead, true);
        stays.ask_soon(at(1_000));
        assert_eq!(stays.ask_at(), None);
        assert_eq!((stays.may_open(5), stays.may_open(6)), (vec![], vec![3]));
        stays.unopened(3, unopened(6, 1), true);
        stays.ask_soon(at(1_000));
        assert!(stays.ask_at().is_some() && stays.may_open(6).is_empty());
    }

    #[test]
    fn a_text_is_kept_only_where_this_device_may_read_it() {
        let mut stays = Stays::default();
        stays.stepped(step(5), entry(1), false, &[]);
        assert!(!stays.unopened(1, unopened(4, 1), false));
        assert_eq!(stays.unopened, BTreeMap::new());
        assert!(stays.unopened(2, unopened(5, 1), false));
        assert!(stays.unopened(1, unopened(4, 1), true));
    }

    /// Whether something was written there or not, which nobody is to see.
    #[test]
    fn the_keys_of_where_this_device_was_alone_are_all_it_had_there() {
        let mut stays = Stays::default();
        stays.stepped(step(4), entry(1), false, &[]);
        for (epoch, head) in [(5, 2), (6, 3), (7, 4)] {
            stays.stepped(step(epoch), entry(head), true, &[]);
        }
        let mut stays = reopened(&stays);
        let mut heard = stays.clone();
        assert_eq!(stays.moved(), [5, 6, 7].map(step).into());
        assert_eq!(stays.moved(), [].into());
        // Whoever else was there tells them if somebody asks.
        heard.heard_beside();
        assert_eq!(heard.moved(), [].into());
        let saved = stays.saved(1, &[step(6)].into()).unwrap();
        assert_eq!(Stays::restored(&saved).1, [step(6)].into());
    }

    /// As where a server put back to a backup counts on from before.
    #[test]
    fn a_key_stays_of_the_group_that_gave_it() {
        let mut stays = Stays::default();
        let (old, new) = ((7, [1; 32]), (7, [2; 32]));
        stays.stepped(id_of(&old), entry(3), false, &[]);
        stays.moved();
        stays.stepped(id_of(&new), entry(9), false, &[]);
        stays.stepped(id_of(&old), entry(9), false, &[]);
        let stays = reopened(&stays);
        let under = [old, new, (7, [3; 32])].map(|k| stays.under(&id_of(&k)));
        assert_eq!(under, [Some(entry(3)), Some(entry(9)), None]);
        assert!(stays.stood_at(7) && !stays.stood_at(6) && stays.stood_at(8));
    }

    /// Whoever was away meanwhile may ask for the first one.
    #[test]
    fn however_many_steps_follow_a_key_stays_under_its_entry() {
        let mut stays = Stays::default();
        stays.stepped(step(5), entry(1), false, &[]);
        for epoch in 6..3_000 {
            stays.stepped(step(epoch), entry(2 + epoch / 1_000), false, &[]);
        }
        let saved = stays.saved(1, &[step(7)].into()).unwrap();
        assert_eq!(Stays::restored(&saved), (stays.clone(), [step(7)].into()));
        assert_eq!(stays.under(&step(5)), Some(entry(1)));
        assert_eq!(stays.under(&step(6)), Some(entry(2)));
        // As much as the marks of its keys.
        assert!(saved.encoded_len() < 3_000 * 33, "{}", saved.encoded_len());
    }

    /// As where groups are started at one step again and again.
    #[test]
    fn of_one_step_only_a_few_keys_are_kept_beside_those_held() {
        let mut stays = Stays::default();
        let key = |n: u64| {
            let mut key = [0; 32];
            key[..8].copy_from_slice(&n.to_be_bytes());
            key
        };
        let held = [key(0), key(3)];
        stays.stepped(id_of(&(6, key(0))), entry(1), false, &[]);
        for n in 0..1_000 {
            stays.stepped(id_of(&(7, key(n))), entry(2 + n), false, &held);
            assert!(stays.stood.len() <= 1 + STOOD_AT_ONE_STEP);
        }
        let of = [(6, 0), (7, 0), (7, 3), (7, 5)];
        let under = of.map(|(epoch, n)| stays.under(&id_of(&(epoch, key(n)))));
        let under = under.map(|head| head.map(|head| head.sequence));
        assert_eq!(under, [Some(1), Some(2), Some(5), None]);
    }

    #[test]
    fn a_text_without_a_mark_is_read_only_from_before_there_were_marks() {
        let m = |server_time, key_mark: &[u8]| pb::StoredMessage {
            server_time,
            envelope: pb::Envelope {
                key_mark: key_mark.to_vec(),
                ..Default::default()
            }
            .encode_to_vec(),
            ..Default::default()
        };
        assert!(is_of_some_key(&m(MARKED_SINCE - 1, &[])));
        assert!(!is_of_some_key(&m(MARKED_SINCE, &[])));
        assert!(is_of_some_key(&m(MARKED_SINCE, &[1; 32])));
    }

    /// An app up to 0.17.2 saved nothing of it.
    #[test]
    fn a_group_from_before_an_update_is_where_it_stands() {
        assert_eq!(Stays::default().saved(1, &BTreeSet::new()), None);
        let mut e = crate::engine::tests::engine();
        let head = moose_e2ee::encryption::Head {
            sequence: 4,
            hash: [0; 32],
        };
        let group = e.device().create_group(7, 0, head).unwrap();
        e.slots_mut().entry(7).or_default().group = Some(group);
        e.restore_stays(&[]);
        let key = e.slots()[&7].group.as_ref().unwrap().key_now(7).unwrap();
        let stays = &e.groups().channels[&7].groups.stays;
        assert_eq!((key.0, stays.under(&id_of(&key))), (0, Some(head)));
    }
}
