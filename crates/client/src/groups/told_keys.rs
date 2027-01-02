//! Keys told to a whole channel. Where devices stood apart at some step, each of
//! their groups has its own key of it, and what was written in one opens with no
//! key of the others. Who can't open a text asks for its key, and whoever has
//! that tells it; and a device that was in a group where it heard nobody else
//! tells the keys it had there unasked, as an answer would show who wrote.
//!
//! Members may say and store anything, and the server may order and hold back
//! what it likes. So each place here keeps to these rules:
//!
//! 1. What others send keeps this device from its part only as far as it has
//!    checked that by itself, to the end. A key counts as told to those who are
//!    sure to open it ([`told::told`]) of a message that they are sure to read.
//!    A request counts if it is for the very text that waits here, and puts this
//!    device's own off once, for a bounded time ([`super::apart`]).
//! 2. Nothing that others can fill pushes out what is real. A list has a share
//!    for each member, or, where nobody can tell whose something is, makes room
//!    at random where most is; a told key is tried before it goes, and what went
//!    is found, or asked for, again.
//! 3. A key is known by itself and by the log entry of the group that gave it to
//!    this device, never by its step alone. One that this device doesn't have
//!    from a group of its own is told only to those who may read the past.
//! 4. A message counts before it is sent, this member's other devices' too, and
//!    is made as things stand at that moment. A turn is two of them at most; what
//!    the person wrote goes first; and a key is told only once the server took
//!    the message that says so.
//!
//! A told key is a guess of whoever told it: it is tried only on texts marked as
//! sealed with it, whose own signatures say who wrote them.

use moose_core::keys::PublicKey;
use moose_core::told::{self, Step};
use moose_e2ee::encryption::{EpochKey, Head, MAX_CIPHERTEXT_BYTES, Readers};

use crate::out::Out;
use crate::random_below;
use crate::{BTreeMap, BTreeSet, Id, Keep, Outgoing, pb};

use super::apart::{KeyId, Now, TextKey, Unopened, id_of};
use super::{Around, Groups};

/// The most keys one message tells; one with more tells none.
const IN_A_MESSAGE: usize = 64;
/// What of a message its keys and whom they are sealed to may take, beside who
/// wrote it.
const MESSAGE_BYTES: usize = MAX_CIPHERTEXT_BYTES - 3 * 1024;
/// How many messages this device sends in a row to tell keys.
const IN_A_TURN: usize = 2;
/// The most texts one asks the keys of: as many as fit in 4 KiB, with what every
/// message says of its sender.
pub(crate) const ASKED_IN_A_MESSAGE: usize = 48;
/// How many told keys are kept for a text that may yet be read, of one member
/// and of all, and how long (seconds).
const KEPT_OF_ONE: usize = 128;
const KEPT: usize = 1024;
const KEPT_FOR: u64 = 24 * HOUR;
pub(crate) const HOUR: u64 = 3_600;
const HOUR_MS: u64 = HOUR * 1_000;
/// How many messages of one member that tell keys are read in a channel within
/// an hour, and how many that ask for some. Never by what they send elsewhere:
/// who holds a key is silent because another told it, so whoever lacks it must
/// have read that too.
const TELLS: usize = 100;
const ASKS: usize = 24;
/// What this device sends in a channel within an hour, less, as a person has
/// more than one: messages that tell the keys of where it was alone, that
/// answer one member, whoever answers, and that answer anybody it answered
/// before; and that ask.
const OWN_TELLS: usize = 10;
const ANSWERS_TO_ONE: usize = 4;
/// And how many one member has of all together: as many as they may ask for. Not
/// fewer, or somebody who tells them some of what they lack keeps the rest back.
const ANSWERED: usize = ASKS;
const ANSWERS: usize = 20;
const OWN_ASKS: usize = 8;
/// After the first request the next may follow so soon, and after each other in
/// twice the time: somebody who goes on storing what nobody can open doesn't have
/// this device ask as often as it may at once, and then not for an hour.
const ASK_GAP_MS: u64 = 15_000;
/// Told at a random time from the first on within the second, and a tenth of a
/// second more for each device there: whoever hears a key told by another
/// doesn't tell it. What only this device has waits for nobody.
const TELL_MS: u64 = 1_000;
const TELL_SPREAD_MS: u64 = 19_000;
const ALONE_SPREAD_MS: u64 = 4_000;
/// A request made so soon after a key was told may have crossed it (seconds).
const CROSSED: u64 = 10;
/// Of two members who ask within so long for a key, it is told to all who may
/// have it (seconds).
pub(crate) const TOGETHER: u64 = HOUR;
/// How many keys are known as told.
const HEARD_KEPT: usize = 1024;
/// While the group is behind the log, it is tried again after this long.
const BEHIND_MS: u64 = 2_000;
/// A turn that can't go on is over after this long.
const TURN_MS: u64 = 60_000;

struct ToldKey {
    channel: Id,
    epoch: u64,
    key: EpochKey,
    from: PublicKey,
    at: u64,
}

/// The messages read of each member in a channel lately: the id, and when.
#[derive(Default)]
struct Read(BTreeMap<(PublicKey, Id), Vec<(u64, u64)>>);

impl Read {
    /// Whether message `id` of `by` is read: not twice, and not past `most`
    /// within an hour. Counted by the server's time, so that reading back counts
    /// the same, and with those passed over, so that whoever read one that others
    /// didn't agrees with them on the next.
    fn take(&mut self, by: PublicKey, channel: Id, id: u64, at: u64, most: usize) -> bool {
        let is_full = self.is_full(by, channel, at, most);
        let all = self.0.entry((by, channel)).or_default();
        if all.iter().any(|(known, _)| *known == id) {
            return false;
        }
        all.push((id, at));
        if all.len() > 2 * most {
            all.remove(0);
        }
        !is_full
    }

    /// Whether one more of `by` at `at` would be passed over.
    fn is_full(&self, by: PublicKey, channel: Id, at: u64, most: usize) -> bool {
        let near = |(_, other): &&(u64, u64)| other.abs_diff(at) < HOUR;
        let all = self.0.get(&(by, channel));
        all.is_some_and(|all| all.iter().filter(near).count() >= most)
    }
}

/// The keys other members told, until one opens a text.
#[derive(Default)]
pub(crate) struct Told {
    keys: Vec<ToldKey>,
    tells: Read,
    asks: Read,
}

impl Told {
    fn keep(&mut self, new: ToldKey) {
        self.keys.retain(|k| new.at < k.at + KEPT_FOR);
        let same = |k: &ToldKey| (k.channel, k.epoch, k.key) == (new.channel, new.epoch, new.key);
        if self.keys.iter().any(same) {
            return;
        }
        let mut of = BTreeMap::<PublicKey, usize>::new();
        for k in &self.keys {
            *of.entry(k.from).or_default() += 1;
        }
        let most = of.iter().max_by_key(|(_, n)| **n).map(|(m, _)| *m);
        let gives_way = match of.get(&new.from) {
            Some(n) if *n >= KEPT_OF_ONE => Some(new.from),
            _ if self.keys.len() >= KEPT => most,
            _ => None,
        };
        if let Some(i) = self.keys.iter().position(|k| Some(k.from) == gives_way) {
            self.keys.remove(i);
        }
        self.keys.push(new);
    }

    /// The key `text` is marked with, and who told it.
    pub(crate) fn find(&self, channel: Id, text: &Unopened) -> TextKey {
        let of = |k: &&ToldKey| k.channel == channel && text.is_of(k.epoch, &k.key);
        let key = self.keys.iter().find(of);
        key.map_or(TextKey::Unknown, |k| TextKey::Told(k.key, k.from))
    }

    /// The key opened a text, and is held.
    pub(crate) fn done_with(&mut self, channel: Id, epoch: u64, key: &EpochKey) {
        self.keys
            .retain(|k| (k.channel, k.epoch, k.key) != (channel, epoch, *key));
    }
}

/// A key that is to be told.
#[derive(Clone, Debug, Default)]
struct Due {
    /// When (ms), or 0 where that is to be chosen.
    at: u64,
    /// The newest reason, by the server's clock.
    since: u64,
    /// Only this device may have it.
    alone: bool,
    /// The members who asked for it.
    by: BTreeSet<PublicKey>,
    /// It is for all who may have it, not only for those.
    all: bool,
    /// The devices that were told it, and when.
    told: BTreeMap<PublicKey, u64>,
}

impl Due {
    /// For whom it is told, as it counts: the members, or none for what only
    /// this device has.
    fn whom(&self) -> impl Iterator<Item = Option<PublicKey>> {
        let alone = self.alone.then_some(None);
        alone.into_iter().chain(self.by.iter().copied().map(Some))
    }

    /// Those of `may`, the devices that may have it, who are to be told it and
    /// weren't yet.
    fn left(&self, may: &BTreeSet<PublicKey>, now: &Readers) -> BTreeSet<PublicKey> {
        let asked = |d: &PublicKey| {
            let who = now.devices.get(d);
            self.all || who.is_some_and(|who| self.by.contains(who))
        };
        let told = |d: &PublicKey| (self.told.get(d)).is_some_and(|at| serves(*at, self.since));
        (may.iter().filter(|d| asked(d) && !told(d)).copied()).collect()
    }
}

/// A key was told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Heard {
    /// By the server's clock.
    at: u64,
    /// To this member alone, who asked for it, or to all who may have it.
    to: Option<PublicKey>,
}

/// To whom a message told a key: every device there, or these.
type To = Option<BTreeSet<PublicKey>>;

/// Keys this device is telling, in a few messages.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Turn {
    /// Since when (ms).
    at: u64,
    whom: Option<PublicKey>,
    keys: BTreeSet<Step>,
    /// How many messages it has left.
    left: usize,
    /// What the one that is with the server says.
    says: Vec<(Step, To)>,
}

/// What this device is to tell in a channel.
#[derive(Default)]
pub(crate) struct Telling {
    due: BTreeMap<Step, Due>,
    turn: Option<Turn>,
    /// The keys it holds that were told.
    heard: BTreeMap<Step, Heard>,
    /// When it sent some, and for whom, and when anybody answered whom (ms).
    said: Vec<(u64, Option<PublicKey>)>,
    answered: Vec<(u64, PublicKey)>,
    asked_at: Vec<u64>,
}

/// When there may be one more of what was `sent`, with `most` in an hour.
fn free_at(sent: impl Iterator<Item = u64>, most: usize) -> u64 {
    let mut sent: Vec<u64> = sent.collect();
    sent.sort_unstable_by(|a, b| b.cmp(a));
    sent.get(most - 1).map_or(0, |at| at + HOUR_MS)
}

/// When this device may ask again.
fn may_ask_at(asked: &[u64], now: u64) -> u64 {
    let lately: Vec<u64> = (asked.iter().copied())
        .filter(|at| now < at + HOUR_MS)
        .collect();
    match (lately.len(), lately.iter().max()) {
        (n @ 1..OWN_ASKS, Some(last)) => last + (ASK_GAP_MS << (n - 1)),
        _ => free_at(lately.into_iter(), OWN_ASKS),
    }
}

/// Whether what was told `at` serves for what is to be told `since`.
fn serves(at: u64, since: u64) -> bool {
    at.saturating_add(CROSSED) > since
}

fn chosen(now: Now, alone: bool) -> u64 {
    let spread = match alone {
        true => ALONE_SPREAD_MS,
        false => TELL_SPREAD_MS + 100 * now.among as u64,
    };
    now.ms + TELL_MS + random_below(spread)
}

impl Telling {
    /// `keys` are to be told since `since`, because `by` asked for them, or as
    /// only this device has them.
    fn tell(&mut self, keys: Vec<Step>, since: u64, by: Option<PublicKey>, now: Now) {
        let at = chosen(now, by.is_none());
        for key in keys {
            let heard = self.heard.get(&key);
            let served = |h: &&Heard| serves(h.at, since) && (h.to.is_none() || h.to == by);
            if heard.is_some_and(|h| served(&h)) {
                continue;
            }
            // Answered to another just now: so more than one lack it.
            let another = |h: &Heard| {
                h.to.is_some_and(|to| Some(to) != by) && h.at.saturating_add(TOGETHER) > since
            };
            let another = heard.is_some_and(another);
            let new = || Due {
                at,
                ..Due::default()
            };
            let due = self.due.entry(key).or_insert_with(new);
            due.since = due.since.max(since);
            match by {
                Some(by) => _ = due.by.insert(by),
                None => due.alone = true,
            }
            due.all |= due.alone || another || due.by.len() > 1;
        }
    }

    /// The group is another: `alone` are the keys of the one before that nobody
    /// else may have. Who heard what in that one says nothing of who is here.
    pub(crate) fn moved(&mut self, alone: Vec<Step>, now: Now) {
        self.heard.clear();
        self.answered.clear();
        self.asked_at.clear();
        self.turn = None;
        self.due.values_mut().for_each(|due| due.told.clear());
        self.tell(alone, now.clock, None, now);
    }

    /// `key` was told `at`, to all who have it due here or to every device.
    fn heard(&mut self, key: Step, at: u64, to: Option<PublicKey>) {
        self.heard.insert(key, Heard { at, to });
        while self.heard.len() > HEARD_KEPT {
            let oldest = self.heard.iter().min_by_key(|(_, h)| h.at);
            let oldest = *oldest.expect("there are more").0;
            self.heard.remove(&oldest);
        }
    }

    /// A message told `said` at `at`. What was told to everybody it is due for
    /// is due no more, and counts for those who asked, once for a message,
    /// whoever answered.
    fn told(
        &mut self,
        said: Vec<(Step, To)>,
        at: u64,
        now: Now,
        reach: &BTreeMap<Step, Option<Reach>>,
        readers: &Readers,
    ) {
        let mut answered = BTreeSet::new();
        for (key, to) in said {
            let Some(to) = to else {
                let due = self.due.get(&key);
                if due.is_some_and(|due| serves(at, due.since)) {
                    answered.extend(self.due.remove(&key).into_iter().flat_map(|due| due.by));
                }
                let known = self.heard.get(&key).map_or(0, |h| h.at);
                self.heard(key, at.max(known), None);
                continue;
            };
            let Some(due) = self.due.get_mut(&key) else {
                continue;
            };
            for device in to {
                let told = due.told.entry(device).or_default();
                *told = at.max(*told);
            }
            let left = match reach.get(&key) {
                Some(Some(Reach::Some(may))) => due.left(may, readers).len(),
                Some(Some(Reach::All)) => {
                    let all = readers.devices.keys().copied().collect();
                    due.left(&all, readers).len()
                }
                _ => 1,
            };
            if left == 0 {
                let due = self.due.remove(&key).unwrap_or_default();
                let one = due.by.first().copied().filter(|_| !due.all);
                self.heard(key, at, one);
                answered.extend(due.by);
            }
        }
        let own = self.turn.as_ref().and_then(|turn| turn.whom);
        let others = answered.into_iter().filter(|by| Some(*by) != own);
        self.answered.extend(others.map(|by| (now.ms, by)));
    }

    /// The turn is over; what is left of it is due from `at` on, or at a time
    /// yet to be chosen (0).
    fn again(&mut self, at: u64) {
        for key in self.turn.take().into_iter().flat_map(|turn| turn.keys) {
            if let Some(due) = self.due.get_mut(&key) {
                due.at = at;
            }
        }
    }

    /// The connection is gone, for others too: all that is due is to be told at
    /// another time.
    pub(crate) fn interrupted(&mut self) {
        self.turn = None;
        self.due.values_mut().for_each(|due| due.at = 0);
    }

    fn choose(&mut self, now: Now) {
        for due in self.due.values_mut().filter(|due| due.at == 0) {
            due.at = chosen(now, due.alone);
        }
    }

    /// The keys that only this device has and that are still to be told.
    pub(crate) fn untold(&self) -> BTreeSet<KeyId> {
        let alone = self.due.iter().filter(|(_, due)| due.alone);
        alone.map(|(key, _)| id_of(key)).collect()
    }

    /// How often this device told something for `whom` lately.
    fn times(&self, whom: Option<PublicKey>) -> impl Iterator<Item = u64> {
        let said = self.said.iter().filter(move |(_, to)| *to == whom);
        said.map(|(at, _)| *at)
    }

    /// When this device may tell something for `whom` ([`Due::whom`]). Whoever
    /// had no answer within the hour gets one, however many others ask.
    fn may_at(&self, whom: Option<PublicKey>) -> u64 {
        if whom.is_none() {
            return free_at(self.times(None), OWN_TELLS);
        }
        let others = self.answered.iter().filter(|(_, to)| Some(*to) == whom);
        let all = self.times(whom).chain(others.map(|(at, _)| *at));
        let all: Vec<u64> = all.collect();
        let is_first = all.is_empty();
        let one = free_at(self.times(whom), ANSWERS_TO_ONE).max(free_at(all.into_iter(), ANSWERED));
        if is_first {
            return one;
        }
        let answers = self.said.iter().filter(|(_, to)| to.is_some());
        one.max(free_at(answers.map(|(at, _)| *at), ANSWERS))
    }

    fn next(&self) -> Option<u64> {
        if let Some(turn) = &self.turn {
            return Some(turn.at + TURN_MS);
        }
        let mut may = BTreeMap::new();
        let mut may_at = |whom| *may.entry(whom).or_insert_with(|| self.may_at(whom));
        let all = self.due.values().filter_map(|due| {
            let whom = due.whom().map(&mut may_at).min()?;
            Some(due.at.max(whom))
        });
        all.min()
    }

    /// Begins to tell what is due now: what only this device has first, then for
    /// whom was told least. So nobody has others wait by asking.
    fn begin(&mut self, now: u64) -> bool {
        self.said.retain(|(at, _)| now < at + HOUR_MS);
        self.answered.retain(|(at, _)| now < at + HOUR_MS);
        if self.turn.is_some() {
            // It couldn't go on.
            self.again(0);
            return false;
        }
        let ripe = || self.due.iter().filter(|(_, due)| due.at <= now);
        let whom: BTreeSet<_> = ripe().flat_map(|(_, due)| due.whom()).collect();
        let whom = whom.into_iter().filter(|whom| self.may_at(*whom) <= now);
        let whom = whom.min_by_key(|whom| (whom.is_some(), self.times(*whom).count()));
        let Some(whom) = whom else {
            return false;
        };
        let its = ripe()
            .rev()
            .filter(|(_, due)| due.whom().any(|w| w == whom));
        self.turn = Some(Turn {
            at: now,
            whom,
            keys: its.map(|(key, _)| *key).take(IN_A_MESSAGE).collect(),
            left: IN_A_TURN,
            says: Vec::new(),
        });
        true
    }

    /// The next message of the turn, as the keys may be told now, and what it
    /// says.
    fn message(
        &self,
        reach: &BTreeMap<Step, Option<Reach>>,
        under: impl Fn(&Step) -> Option<Head>,
        readers: &Readers,
    ) -> Option<(pb::KeysTold, Vec<(Step, To)>)> {
        let keys = &self.turn.as_ref()?.keys;
        let due = || {
            keys.iter()
                .filter_map(|key| Some((key, self.due.get(key)?)))
        };
        let is_to_all = |key: &Step| matches!(reach.get(key), Some(Some(Reach::All)));
        let to_all: Vec<Step> = due().map(|(key, _)| *key).filter(is_to_all).collect();
        if !to_all.is_empty() {
            let key = |(epoch, key): &Step| pb::EpochKey {
                epoch: *epoch,
                key: key.to_vec(),
            };
            let told = pb::KeysTold {
                keys: to_all.iter().map(key).collect(),
                ..Default::default()
            };
            return Some((told, to_all.into_iter().map(|key| (key, None)).collect()));
        }
        // Whoever may have the key of one step may mostly have those since.
        let mut steps: Vec<(Option<u64>, Step)> = Vec::new();
        let mut may = BTreeMap::<PublicKey, BTreeSet<usize>>::new();
        let mut lack = BTreeSet::new();
        for (key, due) in due() {
            if let Some(Some(Reach::Some(to))) = reach.get(key) {
                let left = due.left(to, readers);
                if !left.is_empty() {
                    lack.extend(left);
                    steps.push((under(key).map(|head| head.sequence), *key));
                }
            }
        }
        steps.sort_unstable();
        let steps: Vec<Step> = steps.into_iter().map(|(_, key)| key).collect();
        for (i, key) in steps.iter().enumerate() {
            let (Some(Some(Reach::Some(to))), Some(due)) = (reach.get(key), self.due.get(key))
            else {
                continue;
            };
            let mut whole = due.clone();
            whole.told.clear();
            for device in whole.left(to, readers).intersection(&lack) {
                may.entry(*device).or_default().insert(i);
            }
        }
        packed(&steps, &may)
    }
}

/// Whom a key may be told.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Reach {
    /// Every device that reads the channel.
    All,
    /// These alone.
    Some(BTreeSet<PublicKey>),
}

impl Reach {
    /// Those of the readers `now` that may read the history, or could read the
    /// channel under the log entry of the key's step, whose readers were `then`
    /// (none known: only the former), but for the `let_in`, who get none
    /// ([`Groups::get_no_keys`]). None if that is nobody but `me`, or nobody to
    /// whom anything can be sealed.
    fn of(
        now: &Readers,
        then: Option<&Readers>,
        let_in: &BTreeSet<PublicKey>,
        me: &PublicKey,
    ) -> Option<Self> {
        let may = |device: &PublicKey, identity: &PublicKey| {
            let was_there = || then.is_some_and(|r| r.devices.get(device) == Some(identity));
            !let_in.contains(identity) && (now.history.contains(identity) || was_there())
        };
        let others = now.devices.iter().filter(|(d, _)| *d != me);
        let all = others.clone().count();
        let to: BTreeSet<PublicKey> =
            (others.filter(|(d, i)| may(d, i)).map(|(d, _)| *d)).collect();
        if to.len() == all && all > 0 {
            return Some(Self::All);
        }
        let to: BTreeSet<_> = to.into_iter().filter(told::can_be_told).collect();
        (!to.is_empty()).then_some(Self::Some(to))
    }
}

/// `steps` sealed to the devices that may have those of each, as many as one
/// message holds, and what it says. Those who may have all from some step on
/// share a set, whatever the step.
fn packed(
    steps: &[Step],
    may: &BTreeMap<PublicKey, BTreeSet<usize>>,
) -> Option<(pb::KeysTold, Vec<(Step, To)>)> {
    type Set = (Vec<usize>, Vec<(PublicKey, usize)>);
    let mut chain: Set = ((0..steps.len()).collect(), Vec::new());
    let mut others = BTreeMap::<&BTreeSet<usize>, Vec<(PublicKey, usize)>>::new();
    for (device, of) in may {
        match of.first() {
            Some(&from) if of.len() == steps.len() - from => chain.1.push((*device, from)),
            Some(_) => others.entry(of).or_default().push((*device, 0)),
            None => {}
        }
    }
    // Those of the last steps last: what is left of them needs fewer steps.
    chain.1.sort_by_key(|(_, from)| *from);
    let others = others
        .into_iter()
        .map(|(of, to)| (of.iter().copied().collect(), to));
    let (mut told, mut says) = (pb::KeysTold::default(), BTreeMap::new());
    let (mut room, mut left) = (MESSAGE_BYTES, IN_A_MESSAGE);
    for (of, mut to) in [chain].into_iter().chain(others) {
        let Some(first) = to.iter().map(|(_, from)| *from).min() else {
            continue;
        };
        let of = &of[first..];
        let most = (0..=to.len())
            .rev()
            .find(|n| told::size(of.len(), *n) <= room);
        let most = most.filter(|n| *n > 0 && of.len() <= left);
        let Some(most) = most else {
            continue;
        };
        to.truncate(most);
        to.iter_mut().for_each(|(_, from)| *from -= first);
        let keys: Vec<Step> = of.iter().map(|i| steps[*i]).collect();
        let (sealed, named) = told::seal(&keys, &to);
        for (device, from) in to.into_iter().filter(|(d, _)| named.contains(d)) {
            for key in &keys[from..] {
                says.entry(*key)
                    .or_insert_with(BTreeSet::new)
                    .insert(device);
            }
        }
        room -= told::size(keys.len(), named.len());
        left -= keys.len();
        told.sealed.push(sealed);
    }
    let says: Vec<_> = says.into_iter().map(|(key, to)| (key, Some(to))).collect();
    (!says.is_empty()).then_some((told, says))
}

pub(crate) fn is_telling(next: &Outgoing) -> bool {
    let Outgoing::Control(content) = next else {
        return false;
    };
    matches!(content.kind, Some(pb::content::Kind::KeysTold(_)))
}

fn step_of(k: &pb::EpochKey) -> Option<Step> {
    Some((k.epoch, k.key.as_slice().try_into().ok()?))
}

impl Groups {
    pub(crate) fn told_keys_wakeup(
        &self,
        around: &Around<'_>,
        ready: impl Fn(Id) -> bool,
    ) -> Option<u64> {
        if !around.session.signed_in() {
            return None;
        }
        let ready = self
            .channels
            .iter()
            .filter(|(id, _)| ready(**id))
            .map(|(_, c)| c);
        ready
            .flat_map(|c| [c.groups.telling.next(), c.groups.stays.ask_at()])
            .flatten()
            .min()
    }

    /// Chooses whom `channel` tells what, and gives what is to be queued
    /// where keys of its texts are due to be asked for.
    /// [`Groups::tell_begins`] comes after that is queued.
    #[must_use]
    pub(crate) fn ask_if_due(
        &mut self,
        around: &Around<'_>,
        channel: Id,
    ) -> (Now, Option<pb::Content>) {
        let now = self.now_in(around, channel);
        let me = around.seen.me;
        let full = (self.told.asks).is_full(me, channel, now.clock, ASKS);
        let ask = {
            let ch = self.channels.entry(channel).or_default();
            ch.groups.telling.choose(now);
            let mut ask = false;
            if ch.groups.stays.ask_at().is_some_and(|at| now.ms >= at) {
                match may_ask_at(&ch.groups.telling.asked_at, now.ms) {
                    until if until > now.ms => ch.groups.stays.put_off(until),
                    _ if full => ch.groups.stays.put_off(now.ms + HOUR_MS / 4),
                    _ => ask = true,
                }
            }
            ask
        };
        (now, ask.then(|| self.ask_due(channel, now)).flatten())
    }

    /// Whether a telling of `channel` that is due begins, so that the channel
    /// is to be synced.
    #[must_use]
    pub(crate) fn tell_begins(&mut self, channel: Id, now: Now) -> bool {
        let ch = self.channels.entry(channel).or_default();
        ch.groups.telling.next().is_some_and(|at| now.ms >= at) && ch.groups.telling.begin(now.ms)
    }

    fn ask_due(&mut self, channel: Id, now: Now) -> Option<pb::Content> {
        let ch = self.channels.entry(channel).or_default();
        let texts = ch.groups.stays.ask(now);
        if texts.is_empty() {
            // Put off meanwhile, or told.
            ch.groups.stays.ask_soon(now);
            None
        } else {
            let asked = &mut ch.groups.telling.asked_at;
            asked.retain(|at| now.ms < at + HOUR_MS);
            asked.push(now.ms);
            let wanted = pb::KeysWanted { texts };
            let kind = Some(pb::content::Kind::KeysWanted(wanted));
            Some(pb::Content { kind })
        }
    }

    /// The message to send now in `channel` that tells keys, if it is this
    /// device's turn: it counts from here on.
    pub(crate) fn tells_next(&mut self, around: &Around<'_>, channel: Id) -> Option<pb::Content> {
        let now = self.now_in(around, channel);
        let ch = self.channels.get(&channel)?;
        let turn = ch.groups.telling.turn.as_ref()?;
        let (over, steps) = (turn.left == 0, turn.keys.clone());
        let me = around.seen.me;
        let full = (self.told.tells).is_full(me, channel, now.clock, TELLS);
        let reach = self.reach(around, channel, steps.iter());
        let readers = around.seen.current_readers(channel);
        let ch = self.channels.get_mut(&channel)?;
        let telling = &mut ch.groups.telling;
        let (Some(reach), Some(readers)) = (reach, readers) else {
            telling.again(now.ms + BEHIND_MS);
            return None;
        };
        // Nobody may have those, or whoever asked may not.
        for step in steps {
            let may = match &reach[&step] {
                Some(Reach::Some(may)) => may,
                Some(Reach::All) => continue,
                None => &BTreeSet::new(),
            };
            if (telling.due.get(&step)).is_some_and(|due| due.left(may, &readers).is_empty()) {
                telling.due.remove(&step);
            }
        }
        if over || full {
            let wait = if full { HOUR_MS / 4 } else { 0 };
            telling.again(chosen(now, false) + wait);
            return None;
        }
        let stays = &ch.groups.stays;
        let said = telling.message(&reach, |step| stays.under(&id_of(step)), &readers);
        let Some((told, says)) = said else {
            telling.again(0);
            return None;
        };
        let turn = telling.turn.as_mut()?;
        (turn.left, turn.says) = (turn.left - 1, says);
        telling.said.push((now.ms, turn.whom));
        let kind = Some(pb::content::Kind::KeysTold(told));
        Some(pb::Content { kind })
    }

    /// The server took `content` as message `id` at `at`.
    pub(crate) fn said(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        content: &pb::Content,
        (id, at): (u64, u64),
    ) {
        let now = self.now_in(around, channel);
        let me = around.seen.me;
        match &content.kind {
            Some(pb::content::Kind::KeysWanted(w)) => {
                self.told.asks.take(me, channel, id, at, ASKS);
                let ch = self.channels.entry(channel).or_default();
                ch.groups.stays.asked_for(&w.texts, None, at, now);
            }
            Some(pb::content::Kind::KeysTold(_)) => {
                self.told.tells.take(me, channel, id, at, TELLS);
                let says = {
                    let ch = self.channels.entry(channel).or_default();
                    ch.groups
                        .telling
                        .turn
                        .as_mut()
                        .map(|t| std::mem::take(&mut t.says))
                };
                self.was_told(around, channel, says.unwrap_or_default(), at, None);
                let ch = self.channels.entry(channel).or_default();
                let telling = &mut ch.groups.telling;
                let done = |t: &Turn| !t.keys.iter().any(|key| telling.due.contains_key(key));
                if telling.turn.as_ref().is_some_and(done) {
                    telling.turn = None;
                }
            }
            _ => return,
        }
        out.keep(Keep::Soon);
    }

    /// The server didn't take `content`, and it isn't sent again; as this device
    /// was `behind`, or for good.
    pub(crate) fn unsaid(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        content: &pb::Content,
        behind: bool,
    ) {
        let now = self.now_in(around, channel);
        let ch = self.channels.entry(channel).or_default();
        match content.kind {
            Some(pb::content::Kind::KeysWanted(_)) => ch.groups.stays.ask_soon(now),
            Some(pb::content::Kind::KeysTold(_)) if behind => {
                // Nobody got it.
                ch.groups.telling.said.pop();
                ch.groups.telling.again(now.ms + BEHIND_MS);
            }
            Some(pb::content::Kind::KeysTold(_)) => ch.groups.telling.again(0),
            _ => {}
        }
    }

    /// Whom each of `keys` may be told ([`Reach::of`]). None while this device's
    /// group isn't at the log's newest change of who reads.
    fn reach<'a>(
        &self,
        around: &Around<'_>,
        channel: Id,
        keys: impl Iterator<Item = &'a Step>,
    ) -> Option<BTreeMap<Step, Option<Reach>>> {
        let slot = around.seen.slot_of(channel)?;
        let head = self.slots.get(&slot)?.group.as_ref()?.head()?;
        if head.sequence < around.seen.slot_newest(slot) {
            return None;
        }
        let now = around.seen.current_readers(channel)?;
        let me = around.device.device_key();
        let let_in = self.get_no_keys(around, channel);
        let stays = &self.channels.get(&channel)?.groups.stays;
        let mut at = BTreeMap::new();
        let mut of = |key: &Step| {
            let under = stays.under(&id_of(key));
            let entry = under.map(|head| (head.sequence, head.hash));
            let reach = at.entry(entry).or_insert_with(|| {
                let then = under.and_then(|head| self.readers_under(around, channel, head));
                Reach::of(&now, then.as_ref(), &let_in, &me)
            });
            (*key, reach.clone())
        };
        Some(keys.map(&mut of).collect())
    }

    /// A message told `said` at `at`; if it is another's, only those `who` could
    /// read it know.
    fn was_told(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        mut said: Vec<(Step, To)>,
        at: u64,
        who: Option<&BTreeSet<PublicKey>>,
    ) {
        let now = self.now_in(around, channel);
        let reach = self.reach(around, channel, said.iter().map(|(key, _)| key));
        let reach = reach.unwrap_or_default();
        if let Some(readers) = around.seen.current_readers(channel) {
            if let Some(who) = who.filter(|who| !readers.devices.keys().all(|d| who.contains(d))) {
                for (_, to) in &mut said {
                    match to {
                        Some(to) => to.retain(|d| who.contains(d)),
                        None => *to = Some(who.clone()),
                    }
                }
            }
            let ch = self.channels.entry(channel).or_default();
            ch.groups.telling.told(said, at, now, &reach, &readers);
        }
    }

    /// Reads what message `id`, which `device` of member `by` sent at `at`, says
    /// of keys: some it tells, or some it asks for. What others pass over, this
    /// device does too, also of its own.
    pub(crate) fn keys_said(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        (id, at): (u64, u64),
        (device, by, epoch): (PublicKey, PublicKey, u64),
        kind: &pb::content::Kind,
    ) -> Vec<u64> {
        match kind {
            pb::content::Kind::KeysTold(told) => {
                let sealed: usize = told.sealed.iter().map(|s| s.steps.len()).sum();
                let either = told.keys.is_empty() || told.sealed.is_empty();
                if either
                    && told.keys.len() + sealed <= IN_A_MESSAGE
                    && self.told.tells.take(by, channel, id, at, TELLS)
                {
                    return self.keys_told(around, channel, (device, by, epoch), at, told);
                }
            }
            pb::content::Kind::KeysWanted(wanted)
                if wanted.texts.len() <= ASKED_IN_A_MESSAGE
                    && self.told.asks.take(by, channel, id, at, ASKS)
                    && device != around.device.device_key() =>
            {
                self.keys_wanted(around, channel, by, at, &wanted.texts);
            }
            _ => {}
        }
        Vec::new()
    }

    fn keys_told(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        (device, by, epoch): (PublicKey, PublicKey, u64),
        at: u64,
        told: &pb::KeysTold,
    ) -> Vec<u64> {
        let reads = around.seen.reads_history(channel);
        let keys: Vec<Step> = {
            let keys = around.keys;
            let mine = (told.sealed.iter()).filter_map(|s| told::open(&keys.device, s));
            (told.keys.iter().filter_map(step_of))
                .chain(mine.flatten())
                .collect()
        };
        let (held, new): (Vec<Step>, Vec<Step>) = {
            let slot = around.seen.slot_of(channel);
            let slots = &self.slots;
            let group = slot
                .and_then(|slot| slots.get(&slot))
                .and_then(|s| s.group.as_ref());
            let is_held = |(epoch, key): &Step| {
                let held = |g: &moose_e2ee::encryption::Group| g.holds_key(channel, *epoch, key);
                group.is_some_and(held)
            };
            keys.into_iter().partition(is_held)
        };
        let mut said: Vec<(Step, To)> = Vec::new();
        if told.sealed.is_empty() {
            said.extend(held.into_iter().map(|key| (key, None)));
        }
        for sealed in &told.sealed {
            said.extend(self.told_to_some(around, channel, device, sealed));
        }
        let all_read = self
            .channels
            .get(&channel)
            .is_some_and(|ch| ch.groups.stays.all_read(&by, at));
        if !said.is_empty() && all_read {
            let who = self.could_read(around, channel, epoch);
            self.was_told(around, channel, said, at, Some(&who));
        }
        let ch = self.channels.entry(channel).or_default();
        for (epoch, key) in new {
            if reads || ch.groups.stays.stood_at(epoch) {
                ch.groups.stays.told(epoch, &key, by);
                self.told.keep(ToldKey {
                    channel,
                    epoch,
                    key,
                    from: by,
                    at,
                });
            }
        }
        self.open_with_told(around, channel)
    }

    /// The readers of `channel` at the log entry `head`, if the log still holds
    /// it: another may stand in its place since the server lost that one.
    fn readers_under(&self, around: &Around<'_>, channel: Id, head: Head) -> Option<Readers> {
        let readers = around.seen.readers_at(channel, head.sequence);
        readers.filter(|readers| readers.head == head)
    }

    /// The devices that could read the channel where this device was at `epoch`:
    /// what was sealed there opens for no other.
    fn could_read(&self, around: &Around<'_>, channel: Id, epoch: u64) -> BTreeSet<PublicKey> {
        let stays = self.channels.get(&channel).map(|ch| &ch.groups.stays);
        let heads = stays.map_or_else(Vec::new, |stays| stays.heads_at(epoch));
        let all = heads.into_iter().map(|head| {
            let readers = self.readers_under(around, channel, head);
            readers.map_or_else(BTreeSet::new, |r| r.devices.keys().copied().collect())
        });
        all.reduce(|a, b| &a & &b).unwrap_or_default()
    }

    /// `device` told keys to some alone. Of those this device holds and is to
    /// tell, it can check who got them.
    fn told_to_some(
        &self,
        around: &Around<'_>,
        channel: Id,
        device: PublicKey,
        sealed: &pb::SealedKeys,
    ) -> Vec<(Step, To)> {
        let slot = around
            .seen
            .slot_of(channel)
            .and_then(|slot| self.slots.get(&slot));
        let (Some(group), Some(ch), Some(now)) = (
            slot.and_then(|s| s.group.as_ref()),
            self.channels.get(&channel),
            around.seen.current_readers(channel),
        ) else {
            return Vec::new();
        };
        let held = |epoch, nonce: &[u8], mark: &[u8]| group.key_told(channel, epoch, nonce, mark);
        let due = |step: &pb::SealedStep| {
            let key = held(step.epoch, &sealed.nonce, &step.mark);
            key.is_some_and(|key| ch.groups.telling.due.contains_key(&(step.epoch, key)))
        };
        if !sealed.steps.iter().any(due) {
            return Vec::new();
        }
        let (keys, opens) = told::told(sealed, held, now.devices.keys());
        let from = |i: usize| {
            let opens = opens.iter().filter(|(_, from)| **from <= i);
            opens.map(|(d, _)| *d).chain([device]).collect()
        };
        let all = keys.into_iter().enumerate();
        all.map(|(i, key)| (key, Some(from(i)))).collect()
    }

    fn keys_wanted(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        by: PublicKey,
        at: u64,
        texts: &[pb::MarkedText],
    ) {
        let now = self.now_in(around, channel);
        {
            let ch = self.channels.entry(channel).or_default();
            ch.groups.stays.asked_for(texts, Some(by), at, now);
        }
        let Some(slot) = around.seen.slot_of(channel) else {
            return;
        };
        let keys = {
            let slots = &self.slots;
            let Some(group) = slots.get(&slot).and_then(|s| s.group.as_ref()) else {
                return;
            };
            let held = |t: &pb::MarkedText| {
                let key = group.key_told(channel, t.epoch, &t.nonce, &t.key_mark)?;
                Some((t.epoch, key))
            };
            texts.iter().filter_map(held).collect()
        };
        let ch = self.channels.entry(channel).or_default();
        ch.groups.telling.tell(keys, at, Some(by), now);
    }

    /// Reads again what a told key may open. The step this device's own group is
    /// at waits until it is over: its key is this device's to make.
    #[must_use]
    pub(crate) fn open_with_told(&self, around: &Around<'_>, channel: Id) -> Vec<u64> {
        let Some(slot) = around.seen.slot_of(channel) else {
            return Vec::new();
        };
        let now = self
            .slots
            .get(&slot)
            .and_then(|s| s.group.as_ref())
            .and_then(|g| g.channel_epoch(channel));
        let Some(now) = now else {
            return Vec::new();
        };
        let Some(ch) = self.channels.get(&channel) else {
            return Vec::new();
        };
        ch.groups.stays.may_open(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::names::names_keys::{Read as Place, channel};
    use moose_core::keys::SigningKey;
    use moose_core::permissions::Permissions;
    use moose_proto::v1::community_entry::Change;

    fn member() -> PublicKey {
        SigningKey::generate().public()
    }

    fn key(n: u64) -> EpochKey {
        let mut key = [0; 32];
        key[..8].copy_from_slice(&n.to_be_bytes());
        key
    }

    fn told(channel: Id, n: u64, from: PublicKey) -> ToldKey {
        let (epoch, key, at) = (n, key(n), 0);
        ToldKey {
            channel,
            epoch,
            key,
            from,
            at,
        }
    }

    #[test]
    fn however_many_messages_one_member_sends_a_few_are_read_in_an_hour() {
        let mut r = Place::owned();
        let (by, device, channel) = (member(), member(), r.channel);
        let me = r.e.device().device_key();
        let mut id = 0;
        for hour in 0..3 {
            for _ in 0..500 {
                id += 1;
                let keys = (0..IN_A_MESSAGE as u64).map(|n| pb::EpochKey {
                    epoch: n,
                    key: key(id * 1_000 + n).to_vec(),
                });
                let mut keys = pb::KeysTold {
                    keys: keys.collect(),
                    ..Default::default()
                };
                if id % 2 == 0 {
                    // As many again, sealed to this device alone.
                    let steps = std::mem::take(&mut keys.keys);
                    let steps: Vec<Step> = steps.iter().filter_map(step_of).collect();
                    keys.sealed = vec![told::seal(&steps, &[(me, 0)]).0];
                }
                let kind = pb::content::Kind::KeysTold(keys);
                let at = r.e.now() + hour * HOUR;
                r.e.keys_said(channel, (id, at), (device, by, 0), &kind);
            }
        }
        let read = &r.e.groups().told.tells.0[&(by, channel)];
        assert_eq!(read.len(), 2 * TELLS);
        assert_eq!(r.e.groups().told.keys.len(), KEPT_OF_ONE);
        // Not the same one twice, nor one with more keys than one tells.
        let mut read = Read::default();
        assert!(read.take(by, 1, 7, 0, TELLS) && !read.take(by, 1, 7, 0, TELLS));
        let more = (0..1_000).filter(|n| read.take(by, 1, 100 + n, 0, TELLS));
        assert_eq!(more.count(), TELLS - 1);
        assert!(read.take(by, 2, 2_000, 0, TELLS));
        let many = |n: u64| (0..n).map(|n| (n, key(n))).collect::<Vec<Step>>();
        let plain = |n: u64| {
            let key = |(epoch, key): Step| pb::EpochKey {
                epoch,
                key: key.to_vec(),
            };
            many(n).into_iter().map(key).collect::<Vec<_>>()
        };
        let sealed = |n: u64| told::seal(&many(n), &[(me, 0)]).0;
        let other = member();
        for (n, (keys, sealed)) in [
            (plain(65), vec![]),
            (plain(1), vec![sealed(1)]),
            (vec![], vec![sealed(64), sealed(1)]),
        ]
        .into_iter()
        .enumerate()
        {
            let kind = pb::content::Kind::KeysTold(pb::KeysTold { keys, sealed });
            let id = (n as u64, 0);
            r.e.keys_said(channel, id, (device, other, 0), &kind);
        }
        assert!(!r.e.groups().told.tells.0.contains_key(&(other, channel)));
        assert!(r.e.groups().told.keys.iter().all(|k| k.from != other));
    }

    /// One of them was away as the first came, so that it read one more.
    #[test]
    fn those_who_read_a_message_and_those_who_passed_it_over_agree_on_the_next() {
        let (by, half) = (member(), HOUR / 2);
        let (mut there, mut away) = (Read::default(), Read::default());
        for id in 0..TELLS as u64 {
            assert!(there.take(by, 1, id, 0, TELLS));
        }
        assert!(!there.take(by, 1, 1_000, half, TELLS));
        assert!(away.take(by, 1, 1_000, half, TELLS));
        let mut read = Vec::new();
        for id in 1_001..1_001 + TELLS as u64 {
            let by_each = [&mut there, &mut away].map(|r| r.take(by, 1, id, HOUR + 60, TELLS));
            assert_eq!(by_each[0], by_each[1], "{id}");
            read.push(by_each[0]);
        }
        assert_eq!(read.iter().filter(|read| **read).count(), TELLS - 1);
    }

    /// A channel whose past only the owner may read, with somebody else in it who
    /// has a device, and this device in no group.
    fn hides_its_past() -> (Place, Engine) {
        let mut r = Place::owned();
        let by = r.owner_key();
        let from_now_on = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(r.channel)),
            subject: Some(pb::set_overwrite::Subject::Role(0)),
            allow: 0,
            deny: Permissions::READ_MESSAGE_HISTORY.0,
        });
        r.write(&by, from_now_on, None);
        let there = comes_in(&mut r);
        (r, there)
    }

    /// Somebody new, with a device.
    fn comes_in(r: &mut Place) -> Engine {
        let (by, new) = (r.owner_key(), crate::engine::tests::engine());
        let code = new.identity().to_vec();
        let invite = pb::CreateInvite {
            code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::CreateInvite(invite), None);
        let join = pb::Join {
            invite_code: code,
            steps: new.keys().account.signed(),
            ..Default::default()
        };
        let who = crate::signing::me_of(&new);
        r.write(&who, Change::Join(join), None);
        new
    }

    /// This device is in a new group with `others` at `epoch`, and the key it has
    /// there.
    fn stands_at(r: &mut Place, epoch: u64, others: &[&Engine]) -> Step {
        let readers = r.e.current_readers(r.channel).unwrap();
        let package = |d: &PublicKey| {
            let of = others.iter().find(|e| e.device().device_key() == *d)?;
            Some(of.device().last_resort_key_package().unwrap())
        };
        let old = r.e.slots_mut().entry(r.channel).or_default().group.take();
        let device = r.e.device();
        let keys = old.as_ref().map(|old| old.channel_keys(r.channel));
        old.into_iter().for_each(|old| old.delete(device).unwrap());
        let mut group = device
            .create_group(r.channel, epoch - 1, readers.head)
            .unwrap();
        let adds = device.reconcile(&mut group, &readers, &package, true);
        adds.unwrap().unwrap();
        group.merge_own_commit(device).unwrap();
        assert_eq!(group.epoch(), epoch);
        group.adopt_channel_keys(r.channel, keys.unwrap_or_default());
        let key = group.key_now(r.channel).unwrap();
        let slot = r.e.slots_mut().entry(r.channel).or_default();
        slot.group = Some(group);
        r.e.stands_in_another(r.channel, r.channel);
        key
    }

    fn only(devices: &[PublicKey]) -> Option<Reach> {
        Some(Reach::Some(devices.iter().copied().collect()))
    }

    #[test]
    fn two_keys_of_one_step_go_each_to_those_who_were_there_under_its_entry() {
        let (mut r, there) = hides_its_past();
        let first = stands_at(&mut r, 5, &[&there]);
        let later = comes_in(&mut r);
        // The server was put back, and the group counts on from before.
        let second = stands_at(&mut r, 5, &[&there, &later]);
        let next = stands_at(&mut r, 6, &[&there, &later]);
        let [there, later] = [&there, &later].map(|e| e.device().device_key());
        assert!(first.0 == second.0 && first.1 != second.1);
        let keys = [first, second, next];
        let reach =
            r.e.groups()
                .reach(&r.e.groups_around(), r.channel, keys.iter())
                .unwrap();
        assert_eq!(reach[&first], only(&[there]));
        assert_eq!(
            (&reach[&second], &reach[&next]),
            (&Some(Reach::All), &Some(Reach::All))
        );
        // Nor does anybody get it by asking for it.
        let readers = r.e.current_readers(r.channel).unwrap();
        let now = at(1_000);
        let telling = &mut r.e.groups_mut().keys_mut(r.channel).groups.telling;
        telling.tell(
            vec![first, second],
            1_000,
            Some(readers.devices[&later]),
            now,
        );
        telling.tell(vec![first], 1_000, Some(readers.devices[&there]), now);
        let left = |step: &Step| match &reach[step] {
            Some(Reach::Some(may)) => telling.due[step].left(may, &readers),
            _ => BTreeSet::new(),
        };
        assert_eq!(left(&first), [there].into());
    }

    /// Another entry has the number of the one that the key was under, and
    /// somebody came in there by then who wasn't in on the side given up.
    #[test]
    fn a_key_from_a_side_given_up_goes_to_nobody_who_came_in_on_the_other() {
        let (mut r, there) = hides_its_past();
        let by = r.owner_key();
        let (before, base) = (r.e.snapshot(), r.e.log().len());
        let new = comes_in(&mut r);
        r.write(&by, channel("theirs"), None);
        let entries = r.e.log()[base..].to_vec();
        r.e = Engine::restore(&before, "chat.example").unwrap();
        for name in ["one", "two", "three"] {
            r.write(&by, channel(name), None);
        }
        let key = stands_at(&mut r, 5, &[&there]);
        assert_eq!(
            r.e.groups()
                .reach(&r.e.groups_around(), r.channel, [key].iter())
                .unwrap()[&key],
            Some(Reach::All)
        );
        // The group goes with the side, and its keys stay.
        let old =
            r.e.slots_mut()
                .get_mut(&r.channel)
                .unwrap()
                .group
                .take()
                .unwrap();
        old.delete(r.e.device()).unwrap();
        assert!(r.e.go_on_with(entries, Default::default()));
        let now = r.e.current_readers(r.channel).unwrap();
        let is_in = |e: &Engine| now.devices.contains_key(&e.device().device_key());
        assert!(is_in(&there) && is_in(&new));
        stands_at(&mut r, 6, &[&there, &new]);
        let stays = &r.e.groups().channels[&r.channel].groups.stays;
        assert_eq!(
            stays.under(&id_of(&key)).unwrap().sequence,
            now.head.sequence
        );
        assert_eq!(
            r.e.groups()
                .reach(&r.e.groups_around(), r.channel, [key].iter())
                .unwrap()[&key],
            None
        );
        assert_eq!(
            r.e.groups().could_read(&r.e.groups_around(), r.channel, 5),
            [].into()
        );
    }

    /// Whoever was let in against the rules may read the history as the log has
    /// it, and with one key from before and the links they would.
    #[test]
    fn who_was_let_in_against_the_rules_asks_and_is_told_nothing() {
        use crate::groups::opened::tests::{private, sight};
        use pb::set_overwrite::Subject::Member;
        for (let_in, anyway) in [(false, false), (true, false), (true, true)] {
            let (mut r, by, mallory) = private();
            let (channel, ivan) = (r.channel, moose_core::testing::Person::new());
            r.admit(&ivan);
            r.write(&by, sight(channel, Member(ivan.id().to_vec()), true), None);
            let theirs = Member(mallory.id().to_vec());
            r.write(&mallory, sight(channel, theirs, true), None);
            if anyway {
                let mark = r.e.opening(channel).unwrap().mark();
                r.e.send_anyway(channel, mark, r.e.now_ms());
                assert_eq!(r.e.opening(channel), None);
            }
            let head = r.e.current_readers(channel).unwrap().head;
            let mut group = r.e.device().create_group(channel, 5, head).unwrap();
            let (epoch, key) = (4, [2; 32]);
            let held = moose_e2ee::encryption::HeldKey::confirmed(epoch, key);
            group.adopt_channel_keys(channel, vec![held]);
            r.e.slots_mut().entry(channel).or_default().group = Some(group);
            let text = pb::MarkedText {
                epoch,
                nonce: vec![1; 24],
                key_mark: moose_e2ee::encryption::key_mark(&key, &[1; 24])[..told::MARK].to_vec(),
            };
            let wanted = pb::content::Kind::KeysWanted(pb::KeysWanted { texts: vec![text] });
            let who = if let_in { &mallory } else { &ivan };
            let (by, at) = ((who.device.public(), who.id(), 5), r.e.now());
            r.e.keys_said(channel, (1, at), by, &wanted);
            r.e.set_time(r.e.now_ms() + 10 * 60 * 1000);
            let now = r.e.now_ms();
            let keys = r.e.groups_mut().channels.get_mut(&channel).unwrap();
            assert!(keys.groups.telling.begin(now));
            let (groups, around, _) = r.e.groups_parts();
            let told = groups.tells_next(&around, channel);
            if let_in {
                assert_eq!(told, None);
                continue;
            }
            // Nor can they read what is told to somebody else.
            let Some(pb::content::Kind::KeysTold(told)) = told.unwrap().kind else {
                panic!("no keys were told");
            };
            assert!(told.keys.is_empty() && !told.sealed.is_empty());
            let reach = groups
                .reach(&around, channel, [(epoch, key)].iter())
                .unwrap();
            assert_eq!(reach[&(epoch, key)], only(&[ivan.device.public()]));
        }
    }

    /// However long ago, and whatever this device's own clock says.
    #[test]
    fn a_request_is_answered_whenever_it_is_read() {
        for (fast, ago) in [(0, 0), (2 * HOUR, 0), (0, 30 * 24 * HOUR)] {
            let mut r = Place::owned();
            let clock = r.e.now() - fast;
            r.e.hear_server_clock(clock, r.e.now());
            let head = moose_e2ee::encryption::Head {
                sequence: 1,
                hash: [0; 32],
            };
            let mut group = r.e.device().create_group(r.channel, 5, head).unwrap();
            let (epoch, key) = (4, [2; 32]);
            let held = moose_e2ee::encryption::HeldKey::confirmed(epoch, key);
            group.adopt_channel_keys(r.channel, vec![held]);
            r.e.slots_mut().entry(r.channel).or_default().group = Some(group);
            let text = pb::MarkedText {
                epoch,
                nonce: vec![1; 24],
                key_mark: moose_e2ee::encryption::key_mark(&key, &[1; 24])[..told::MARK].to_vec(),
            };
            let wanted = pb::KeysWanted { texts: vec![text] };
            let kind = pb::content::Kind::KeysWanted(wanted);
            let by = (member(), member(), 5);
            r.e.keys_said(r.channel, (1, clock - ago), by, &kind);
            let due = r.e.groups().channels[&r.channel].groups.telling.due.keys();
            assert_eq!(due.collect::<Vec<_>>(), [&(epoch, key)]);
        }
    }

    #[test]
    fn a_key_is_for_who_was_there_or_may_read_the_past() {
        let (me, there, later, gone) = (member(), member(), member(), member());
        let readers = |of: &[PublicKey], history: &[PublicKey]| Readers {
            history: history.iter().copied().collect(),
            ..readers(of)
        };
        let some = |of: &[PublicKey]| Some(Reach::Some(of.iter().copied().collect()));
        let then = readers(&[me, there, gone], &[]);
        let nobody = BTreeSet::new();
        let of = |now: &Readers, then: Option<&Readers>| Reach::of(now, then, &nobody, &me);
        // Not for who came later, nor for who is gone.
        let now = readers(&[me, there, later], &[]);
        assert_eq!(of(&now, Some(&then)), some(&[there]));
        // Unless they may read the past now; that they might then is nothing.
        let may = readers(&[me, there, later], &[later]);
        assert_eq!(of(&may, Some(&then)), Some(Reach::All));
        assert_eq!(of(&may, None), some(&[later]));
        let might = readers(&[me, there, gone], &[later]);
        assert_eq!(of(&now, Some(&might)), some(&[there]));
        assert_eq!(
            of(&readers(&[me, there], &[]), Some(&then)),
            Some(Reach::All)
        );
        // Nobody is left to tell.
        assert_eq!(of(&readers(&[me, later], &[]), Some(&then)), None);
        assert_eq!(of(&readers(&[me], &[]), Some(&then)), None);
        // A device that is somebody else's now.
        let mut moved = now;
        moved.devices.insert(there, later);
        assert_eq!(of(&moved, Some(&then)), None);
    }

    /// Those who may have all since some step share a set, whatever the step, and
    /// what one message can't hold is left for the next.
    #[test]
    fn keys_for_many_go_in_as_few_messages_as_hold_them() {
        let steps: Vec<Step> = (0..3).map(|n| (n, key(n))).collect();
        let may = |to: Vec<(PublicKey, &[usize])>| {
            let to = to.into_iter();
            to.map(|(d, of)| (d, of.iter().copied().collect()))
                .collect::<BTreeMap<_, BTreeSet<usize>>>()
        };
        let (a, b, c) = (member(), member(), member());
        let of = may(vec![(a, &[0, 1, 2]), (b, &[2]), (c, &[0, 2])]);
        let (told, says) = packed(&steps, &of).unwrap();
        let shape = |told: &pb::KeysTold| {
            let one = |s: &pb::SealedKeys| s.steps.iter().map(|s| s.epoch).collect::<Vec<_>>();
            told.sealed.iter().map(one).collect::<Vec<_>>()
        };
        assert_eq!(shape(&told), [vec![0, 1, 2], vec![0, 2]]);
        let to = |of: &[PublicKey]| Some(of.iter().copied().collect::<BTreeSet<_>>());
        let expected = [to(&[a, c]), to(&[a]), to(&[a, b, c])];
        assert_eq!(
            says,
            steps.iter().copied().zip(expected).collect::<Vec<_>>()
        );
        // Only the steps that somebody is given.
        let (told, _) = packed(&steps, &may(vec![(b, &[2])])).unwrap();
        assert_eq!(shape(&told), [vec![2]]);
        assert!(packed(&steps, &may(vec![])).is_none());
        let mut left = may((0..4_000).map(|_| (member(), &[0, 1, 2][..])).collect());
        let mut times = 0;
        while let Some((told, says)) = packed(&steps, &left) {
            assert!(prost_len(&told) <= MESSAGE_BYTES);
            let to = says[0].1.as_ref().unwrap();
            assert!(!to.is_empty());
            left.retain(|d, _| !to.contains(d));
            times += 1;
        }
        assert_eq!(times, 3);
    }

    fn prost_len(told: &pb::KeysTold) -> usize {
        moose_proto::Message::encoded_len(told)
    }

    /// A device alone for 64 steps, with somebody new at each, tells its keys to
    /// all the others: what that is in bytes as sent, padded, to every device.
    #[test]
    fn what_it_takes_to_tell_the_keys_of_many_steps_to_many_devices() {
        use moose_e2ee::encryption::padded_len;
        for (devices, most_mb) in [(100, 2), (500, 20), (2_000, 200)] {
            let steps: Vec<Step> = (0..64).map(|n| (n, key(n))).collect();
            let of = |n: usize| (n.saturating_sub(devices - 64)..64).collect();
            let mut left: BTreeMap<PublicKey, BTreeSet<usize>> =
                (1..devices).map(|n| (member(), of(n))).collect();
            let (mut messages, mut bytes) = (0, 0);
            while let Some((told, says)) = packed(&steps, &left) {
                let last = says.last().unwrap().1.as_ref().unwrap();
                left.retain(|d, _| !last.contains(d));
                messages += 1;
                bytes += padded_len(prost_len(&told) + 1_024).unwrap() * devices;
            }
            println!("{devices} devices: {messages} messages, {bytes} bytes to all");
            assert!(left.is_empty() && messages <= IN_A_TURN);
            assert!(bytes <= most_mb * 1_000_000, "{devices}: {bytes}");
        }
    }

    /// So what somebody stores on and on has no text wait for the rest of the hour.
    #[test]
    fn requests_follow_each_other_ever_more_slowly() {
        let (mut asked, mut now) = (Vec::new(), 5_000);
        while asked.len() < OWN_ASKS {
            now = may_ask_at(&asked, now).max(now);
            asked.push(now);
        }
        let waits: Vec<u64> = asked.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(waits[..3], [15_000, 30_000, 60_000]);
        assert!((HOUR_MS / 2..HOUR_MS).contains(&(now - asked[0])));
        assert_eq!(may_ask_at(&asked, now), asked[0] + HOUR_MS);
        assert_eq!(may_ask_at(&asked, now + HOUR_MS), 0);
    }

    #[test]
    fn those_who_tell_the_most_make_room() {
        let mut all = Told::default();
        let honest = member();
        all.keep(told(1, 5, honest));
        for _ in 0..12 {
            let by = member();
            (0..200).for_each(|n| all.keep(told(1, 100 + n, by)));
            (0..200).for_each(|n| all.keep(told(2 + n, 7, by)));
        }
        assert!(all.keys.len() <= KEPT);
        assert!(all.keys.iter().any(|k| k.from == honest));
        // For a day.
        all.keep(ToldKey {
            at: KEPT_FOR,
            ..told(1, 6, honest)
        });
        assert_eq!(all.keys.len(), 1);
    }

    fn at(clock: u64) -> Now {
        let (ms, among) = (clock * 1_000, 10);
        Now { clock, ms, among }
    }

    fn untold(telling: &Telling) -> Vec<u64> {
        telling.due.keys().map(|(epoch, _)| *epoch).collect()
    }

    /// `of`: each person has one device, and its key is theirs here.
    fn readers(of: &[PublicKey]) -> Readers {
        Readers {
            head: moose_e2ee::encryption::Head {
                sequence: 0,
                hash: [0; 32],
            },
            devices: of.iter().map(|d| (*d, *d)).collect(),
            history: BTreeSet::new(),
        }
    }

    #[test]
    fn a_key_told_by_another_is_told_no_more_but_for_who_asks_later() {
        let mut telling = Telling::default();
        let (a, b) = ((3, key(1)), (4, key(2)));
        let (one, other) = (member(), member());
        let of = readers(&[one, other]);
        let told = |telling: &mut Telling, step, clock| {
            telling.told(vec![(step, None)], clock, at(clock), &BTreeMap::new(), &of);
        };
        telling.moved(vec![a, b], at(1_000));
        let due = telling.next().unwrap() - 1_000_000;
        assert!((TELL_MS..TELL_MS + ALONE_SPREAD_MS).contains(&due));
        told(&mut telling, a, 1_000);
        assert_eq!(untold(&telling), [4]);
        // Nor for a request that crossed it.
        telling.tell(vec![a], 1_000 + CROSSED - 1, Some(one), at(1_009));
        assert_eq!(untold(&telling), [4]);
        telling.tell(vec![a], 1_000 + CROSSED, Some(one), at(1_010));
        assert_eq!(untold(&telling), [3, 4]);
        // Read late, it is no answer to that.
        told(&mut telling, a, 1_000);
        assert_eq!(untold(&telling), [3, 4]);
        told(&mut telling, a, 1_011);
        assert_eq!(untold(&telling), [4]);
        // It counts for who asked, as if this device had answered.
        assert_eq!(telling.answered.len(), 1);
        // In another group nobody may have heard it.
        telling.moved(vec![], at(1_012));
        telling.tell(vec![a], 1_013, Some(one), at(1_013));
        assert_eq!(untold(&telling), [3, 4]);
    }

    /// And once a second member asks, to all who may have it.
    #[test]
    fn a_sealed_key_is_told_to_who_asked() {
        let (one, two, three) = (member(), member(), member());
        let of = readers(&[one, two, three]);
        let step = (3, key(1));
        let may = Reach::Some([one, two].into());
        let reach: BTreeMap<_, _> = [(step, Some(may))].into();
        let mut telling = Telling::default();
        let next = |telling: &mut Telling, clock: u64| {
            assert!(telling.begin(clock * 1_000 + 60_000));
            let (_, says) = telling.message(&reach, |_| None, &of).unwrap();
            telling.turn = None;
            says[0].1.clone().unwrap()
        };
        let told = |telling: &mut Telling, to: &[PublicKey], clock| {
            let said = vec![(step, Some(to.iter().copied().collect()))];
            telling.told(said, clock, at(clock), &reach, &of);
        };
        telling.tell(vec![step], 1_000, Some(one), at(1_000));
        assert_eq!(next(&mut telling, 1_000), [one].into());
        // Who may not have it gets nothing by asking, and another who was told
        // it is no answer.
        told(&mut telling, &[two, three], 1_001);
        assert_eq!(untold(&telling), [3]);
        told(&mut telling, &[one], 1_002);
        assert!(untold(&telling).is_empty());
        telling.tell(vec![step], 1_030, Some(two), at(1_030));
        assert_eq!(next(&mut telling, 1_030), [one, two].into());
        told(&mut telling, &[two], 1_031);
        assert_eq!(untold(&telling), [3]);
        assert_eq!(next(&mut telling, 1_031), [one].into());
        told(&mut telling, &[one], 1_032);
        assert_eq!((untold(&telling), telling.heard[&step].to), (vec![], None));
        // Two at once, too.
        let mut telling = Telling::default();
        telling.tell(vec![step], 1_000, Some(one), at(1_000));
        telling.tell(vec![step], 1_001, Some(two), at(1_001));
        assert_eq!(next(&mut telling, 1_001), [one, two].into());
        // One for whom it isn't.
        let mut telling = Telling::default();
        telling.tell(vec![step], 1_000, Some(three), at(1_000));
        assert!(telling.begin(1_060_000));
        assert_eq!(telling.message(&reach, |_| None, &of), None);
    }

    /// Until the server took it, and only what that message says.
    #[test]
    fn what_is_said_and_not_taken_is_due_again() {
        let mut telling = Telling::default();
        let a = (3, key(1));
        telling.moved(vec![a], at(1_000));
        assert!(!telling.begin(1_000_500) && telling.begin(1_006_000));
        assert_eq!(untold(&telling), [3]);
        assert_eq!(telling.next(), Some(1_006_000 + TURN_MS));
        telling.interrupted();
        assert_eq!((telling.next(), telling.untold().len()), (Some(0), 1));
        telling.choose(at(2_000));
        assert!(telling.next().unwrap() > 2_000_000);
        // A turn that nothing comes of ends.
        assert!(telling.begin(2_006_000) && !telling.begin(2_066_000));
        assert_eq!(telling.next(), Some(0));
        let of = readers(&[member()]);
        telling.told(vec![(a, None)], 2_070, at(2_070), &BTreeMap::new(), &of);
        assert_eq!((telling.next(), telling.untold()), (None, [].into()));
        assert_eq!(telling.heard[&a].at, 2_070);
    }

    /// And the keys of a group left wait for nobody's.
    #[test]
    fn who_asks_for_much_has_nobody_else_wait() {
        let mut telling = Telling::default();
        let (many, one) = (member(), member());
        let mut now = 1_000_000;
        let mut turn = |telling: &mut Telling| {
            now += 60_000;
            let turn = telling.begin(now).then(|| telling.turn.take()).flatten()?;
            turn.keys.iter().for_each(|k| _ = telling.due.remove(k));
            telling.said.push((now, turn.whom));
            Some((turn.whom, turn.keys.into_iter().collect::<Vec<_>>()))
        };
        for n in 0..10 {
            telling.tell(vec![(n, key(n))], 1_000, Some(many), at(1_000));
            let answered = turn(&mut telling);
            assert_eq!(answered.is_some(), n < ANSWERS_TO_ONE as u64);
        }
        let both = vec![(9, key(9)), (50, key(50))];
        telling.tell(both.clone(), 1_000, Some(one), at(1_000));
        telling.moved(vec![(60, key(60))], at(1_000));
        assert_eq!(turn(&mut telling), Some((None, vec![(60, key(60))])));
        assert_eq!(turn(&mut telling), Some((Some(one), both)));
        assert_eq!(turn(&mut telling), None);
        // The rest within the hour.
        let next = telling.next().unwrap();
        assert!((HOUR_MS..2 * HOUR_MS).contains(&(next - 1_000_000)));
    }

    /// Or a few who ask would leave none for anybody.
    #[test]
    fn whoever_wasnt_answered_is_however_many_others_were() {
        let mut telling = Telling::default();
        let others: Vec<PublicKey> = (0..8).map(|_| member()).collect();
        for n in 0..ANSWERS_TO_ONE as u64 {
            let said = others.iter().map(|m| (1_000_000 + n, Some(*m)));
            telling.said.extend(said);
        }
        assert_eq!(telling.may_at(Some(member())), 0);
        assert!(telling.may_at(Some(others[0])) > 1_000_000);
        telling.said.retain(|(at, _)| *at == 1_000_000);
        telling.said.extend([(1_000_000, Some(member())); 12]);
        // One who was answered waits while there were so many.
        assert!(telling.may_at(Some(others[0])) > 1_000_000);
    }

    #[test]
    fn a_device_sends_a_few_of_these_in_an_hour() {
        let sent = [0, 10, 20];
        assert_eq!(free_at(sent.into_iter(), 4), 0);
        assert_eq!(free_at(sent.into_iter(), 3), HOUR_MS);
        assert_eq!(free_at(sent.into_iter(), 2), HOUR_MS + 10);
    }
}
