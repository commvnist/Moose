//! Messages sealed at steps of a channel's group that this device has no
//! key of: what was sent before it joined, and while the group went on
//! without it. Another member's keyring brings the keys, and the messages
//! are fetched again then. And the other side: answering a request that
//! whoever took it on may have left without the right keys.

use moose_core::permissions::Permissions;
use moose_e2ee::encryption::{Group, KeyringTaken, MAX_EPOCHS_ASKED};

use crate::random_below;
use crate::{BTreeMap, BTreeSet, Event, Id, MAX_PINS, Opened, Outgoing, PublicKey, pb};

use super::Groups;
use super::host::{GroupsHost, GroupsView};

/// Messages remembered per channel; past this the oldest are forgotten
/// (reading back to them finds them again).
const MAX_MESSAGES: usize = 500;
/// How many requests a device makes at once per channel. Each spent one
/// comes back [`ASK_BACK_MS`] after it or the one before came back, so an
/// app connected for days doesn't run out.
pub(crate) const SAVED_UP: usize = 4;
const ASK_BACK_MS: u64 = 15 * 60 * 1000;
/// And so soon after a message opened that keys were asked for: whoever is
/// taken out of the group again and again lacks some each time.
const HELPED_BACK_MS: u64 = 60 * 1000;
/// A request nobody answered in this long is made again, the first soon: a
/// person who has just come in waits for it, and whoever took it on may have
/// closed the app.
const FIRST_SILENCE_MS: u64 = 10 * 1000;
const SILENCE_MS: u64 = 5 * 60 * 1000;
/// And one still unanswered this long after this device came into another
/// group: whoever wasn't in the one before never read it, as somebody who
/// wrote apart and was let in again since.
const MOVED_MS: u64 = 10 * 1000;
/// How often an epoch's key is asked for at once, the second time of other
/// members if the first answer lacked it. Nobody reachable holds it then,
/// so it is asked for after [`EPOCH_AGAIN_MS`], and after twice as long each
/// time, [`MAX_DOUBLINGS`] times at most.
const ASKS_FOR_EPOCH: u8 = 2;
const EPOCH_AGAIN_MS: u64 = 60 * 60 * 1000;
const MAX_DOUBLINGS: u8 = 5;

/// Told once per epoch asked for that often.
const IN_VAIN: &str = "Some older messages here can't be read yet: nobody who answered had keys that open them. The app goes on asking.";

/// What one channel lacks keys for.
#[derive(Default)]
pub(crate) struct MissingKeys {
    /// The messages by id, each with the epoch it was sealed at, and
    /// whether the keys offered for that epoch failed to open it.
    messages: BTreeMap<u64, (u64, bool)>,
    /// When the request still unanswered was made, the epochs it asked for
    /// (these, and those below that) and whom it named.
    asked_at: Option<u64>,
    /// How many before it went unanswered.
    silences: u8,
    /// When this device came into another group since then.
    moved_at: Option<u64>,
    asked_epochs: BTreeSet<u64>,
    asked_below: Option<u64>,
    named: BTreeSet<PublicKey>,
    /// What came of asking for each epoch on this connection.
    epochs: BTreeMap<u64, Asked>,
    /// The epochs the person was told of as asked for in vain.
    told: BTreeSet<u64>,
    /// Requests spent of [`SAVED_UP`], and when the next one comes back.
    spent: usize,
    back_at: u64,
    /// When to ask again for what is still lacking.
    ask_at: Option<u64>,
    /// When to look whether the server still has the messages, and how often
    /// it was looked for.
    look_at: Option<u64>,
    looks: u8,
}

/// Why keys are asked for besides the messages that lack theirs.
struct Reasons {
    /// Keys older than any held.
    missing_older: bool,
    /// The newest epoch whose keys, from the members `failed_from`, opened
    /// nothing.
    wrong_key: Option<u64>,
    failed_from: BTreeSet<PublicKey>,
}

/// A request for the keys of `epochs` and those below epoch `below`, or for the
/// newest if there is neither, from anyone but `not_from`.
struct Ask {
    epochs: Vec<u64>,
    below: Option<u64>,
    not_from: BTreeSet<PublicKey>,
}

/// What came of asking for an epoch's key.
#[derive(Default)]
struct Asked {
    /// How often it was asked for, and when last. A request whose answer
    /// had no room for it isn't counted.
    times: u8,
    at: u64,
    /// The members who answered without it, whatever else they sent.
    without: BTreeSet<PublicKey>,
}

impl MissingKeys {
    /// Message `id` was sealed at `epoch`, whose key isn't held, or whose
    /// keys `failed` to open it, none of them confirmed.
    pub(crate) fn note(&mut self, id: u64, epoch: u64, failed: bool) {
        self.messages.insert(id, (epoch, failed));
        if self.messages.len() > MAX_MESSAGES
            && let Some((_, (epoch, _))) = self.messages.pop_first()
        {
            self.settled(epoch);
        }
    }

    /// From when on nobody is expected to answer the request that is out.
    fn silent_at(&self) -> Option<u64> {
        let first = match self.named.is_empty() {
            true => FIRST_SILENCE_MS,
            // Others may answer it so late, whoever takes it on.
            false => LATE_ANSWER_MS + FIRST_SILENCE_MS,
        };
        let waits = if self.silences == 0 {
            first
        } else {
            SILENCE_MS
        };
        let at = self.asked_at? + waits;
        Some(self.moved_at.map_or(at, |moved| at.min(moved + MOVED_MS)))
    }

    /// This device is in another group from `now` on.
    pub(crate) fn moved(&mut self, now: u64) {
        if self.asked_at.is_some() {
            self.moved_at.get_or_insert(now);
            self.ask_at = self.silent_at();
        }
    }

    #[cfg(test)]
    pub(crate) fn remembers(&self, id: u64) -> bool {
        self.messages.contains_key(&id)
    }

    fn lacks_any(&self) -> bool {
        !self.messages.is_empty()
    }

    /// Message `id` opened.
    pub(crate) fn opened(&mut self, id: u64, now: u64) {
        let asked = |(epoch, _): &(u64, bool)| self.epochs.contains_key(epoch);
        if self.messages.get(&id).is_some_and(asked) {
            self.back_at = self.back_at.min(now + HELPED_BACK_MS);
        }
        self.done_with(id);
    }

    /// Message `id` opened, or never will.
    pub(crate) fn done_with(&mut self, id: u64) {
        if let Some((epoch, _)) = self.messages.remove(&id) {
            self.settled(epoch);
        }
    }

    /// The messages to look for at the server at `now`: it may have lost
    /// them, or deleted them while this device was away, and then no key is
    /// to come for them, whatever is asked for and whoever holds one. After
    /// [`SILENCE_MS`], then after [`EPOCH_AGAIN_MS`] and ever longer.
    fn look(&mut self, now: u64) -> Vec<u64> {
        if self.messages.is_empty() {
            (self.look_at, self.looks) = (None, 0);
            return Vec::new();
        }
        if now < *self.look_at.get_or_insert(now + SILENCE_MS) {
            return Vec::new();
        }
        self.look_at = Some(now + (EPOCH_AGAIN_MS << self.looks.min(MAX_DOUBLINGS)));
        self.looks = self.looks.saturating_add(1);
        self.messages.keys().copied().collect()
    }

    /// Forgets what came of asking for `epoch` if no message needs it. Not
    /// before: a key that came may be a wrong one.
    fn settled(&mut self, epoch: u64) {
        if !self.messages.values().any(|&(e, _)| e == epoch) {
            self.epochs.remove(&epoch);
            self.told.remove(&epoch);
        }
    }

    /// The epochs whose keys are lacking: `group` holds none, or none that
    /// opens a message of that epoch.
    fn lacking(&self, group: &Group, channel: Id) -> BTreeSet<u64> {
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

    /// Whether some of the epochs `lacking` were asked for in vain, first
    /// of one member and then of others, and the person wasn't told yet.
    fn newly_in_vain(&mut self, lacking: &BTreeSet<u64>) -> bool {
        let vain = |epoch: &&u64| {
            let asked = self.epochs.get(*epoch);
            asked.is_some_and(|a| a.times >= ASKS_FOR_EPOCH)
        };
        let vain: Vec<u64> = lacking.iter().filter(vain).copied().collect();
        let told = self.told.len();
        self.told.extend(vain);
        self.told.len() > told
    }

    /// Requests and answers belong to one connection's view.
    pub(crate) fn reconnected(&mut self) {
        let messages = std::mem::take(&mut self.messages);
        let told = std::mem::take(&mut self.told);
        *self = Self {
            messages,
            told,
            look_at: self.look_at,
            looks: self.looks,
            ..Self::default()
        };
    }

    /// Member `by` answered a request, the newest made or not, with the
    /// keys `taken`, which `group` holds by now. Only a key for what is
    /// lacking counts for `by`: anyone can make up keys for other epochs.
    pub(crate) fn answered(
        &mut self,
        by: PublicKey,
        newest_request: bool,
        taken: &KeyringTaken,
        group: &Group,
        channel: Id,
    ) {
        for (epoch, failed) in self.messages.values_mut() {
            *failed &= !taken.epochs.contains(epoch);
        }
        let lacking = self.lacking(group, channel);
        if lacking.is_empty() {
            self.asked_at = None;
        }
        // Whoever the request named wasn't asked: the others still may
        // answer.
        if !newest_request || self.named.contains(&by) {
            return;
        }
        let first = self.asked_at.take().is_some();
        self.silences = 0;
        self.moved_at = None;
        let (named, below) = (&self.asked_epochs, self.asked_below);
        let of_page = |e: &u64| below.is_some_and(|b| *e < b);
        for epoch in lacking.iter().filter(|e| named.contains(e) || of_page(e)) {
            let asked = self.epochs.entry(*epoch).or_default();
            // Those named have room in any answer.
            if named.contains(epoch) || *epoch >= taken.reached {
                asked.without.insert(by);
            } else if first {
                asked.times = asked.times.saturating_sub(1);
            }
        }
    }

    /// What to ask for at `now`, if anything, and counts it as asked for.
    /// `Err(true)`: nothing, and the person is to be told that some was
    /// asked for in vain. `me` is this device's key.
    fn ask(
        &mut self,
        now: u64,
        group: &Group,
        channel: Id,
        reasons: Reasons,
        me: PublicKey,
    ) -> Result<Ask, bool> {
        let silent = self.silent_at().is_some_and(|at| now >= at);
        if self.asked_at.is_some() && !silent {
            return Err(false);
        }
        self.ask_at = None;
        self.refill(now);
        let lacking = self.lacking(group, channel);
        let otherwise = reasons.missing_older || reasons.wrong_key.is_some();
        let asked = |epoch: &u64| self.epochs.get(epoch).map_or((0, 0), |a| (a.times, a.at));
        let due = |epoch: &u64| match asked(epoch) {
            (0, _) => 0,
            (n, _) if n < ASKS_FOR_EPOCH && !otherwise => 0,
            (n, at) => at + (EPOCH_AGAIN_MS << n.saturating_sub(ASKS_FOR_EPOCH).min(MAX_DOUBLINGS)),
        };
        let all_due: Vec<u64> = lacking
            .iter()
            .rev()
            .filter(|e| due(e) <= now)
            .copied()
            .collect();
        let newest_due = all_due.first().copied();
        if !otherwise && newest_due.is_none() {
            self.ask_at = lacking.iter().map(due).min();
            return Err(self.newly_in_vain(&lacking));
        }
        if self.spent >= SAVED_UP {
            self.ask_at = Some(self.back_at);
            return Err(self.newly_in_vain(&lacking));
        }
        // Keys that failed came from the members who offered them, and who
        // answered without a key lacks it: any other reader answers.
        let lacked_by = |epoch: u64| {
            let mut all = BTreeSet::new();
            if let Some(asked) = self.epochs.get(&epoch) {
                all.extend(asked.without.iter().copied());
            }
            if group.has_key_for(channel, epoch) {
                all.extend(group.vouchers(channel, epoch));
            }
            all
        };
        // Below those held without a gap, if any are.
        let page = (reasons.missing_older).then(|| group.keys_unbroken_since(channel));
        // A page may hold what was asked for before.
        let of_page = || {
            let page = page?;
            lacking.iter().rev().find(|e| page.is_none_or(|p| **e < p))
        };
        let newest = newest_due.or_else(|| of_page().copied());
        let mut not_from = newest.map_or_else(BTreeSet::new, lacked_by);
        // One request leaves out the same members for all it names: the others
        // are asked for next.
        let mut epochs: BTreeSet<u64> = (all_due.into_iter())
            .filter(|e| lacked_by(*e) == not_from)
            .take(MAX_EPOCHS_ASKED - 1)
            .collect();
        epochs.extend(reasons.wrong_key);
        not_from.extend(reasons.failed_from);
        let below = match page {
            Some(None) if !epochs.is_empty() => Some(u64::MAX),
            page => page.flatten(),
        };
        let whole = epochs.is_empty() && below.is_none();
        let asked_for =
            |e: &&u64| whole || epochs.contains(*e) || below.is_some_and(|below| **e < below);
        if silent && not_from.is_empty() {
            // Whoever took the request on never answered. A request that
            // names somebody is answered by others too, whoever takes it
            // on; this device's own key is no member's, so none is left out.
            not_from.insert(me);
        }
        for epoch in lacking.iter().filter(asked_for) {
            let asked = self.epochs.entry(*epoch).or_default();
            // A first silence says nothing of who holds it, and few read one made
            // in a group left since.
            if !(silent && self.silences == 0) && self.moved_at.is_none() {
                asked.times = asked.times.saturating_add(1);
            }
            asked.at = now;
        }
        if self.spent == 0 {
            self.back_at = now + ASK_BACK_MS;
        }
        self.spent += 1;
        self.silences = match silent {
            true => self.silences.saturating_add(1),
            false => 0,
        };
        (self.asked_at, self.moved_at) = (Some(now), None);
        self.asked_below = if whole { Some(u64::MAX) } else { below };
        self.asked_epochs = epochs.clone();
        self.named = not_from.clone();
        self.ask_at = self.silent_at();
        Ok(Ask {
            epochs: epochs.into_iter().collect(),
            below,
            not_from,
        })
    }

    /// Takes back the requests that came back by `now`.
    fn refill(&mut self, now: u64) {
        while self.spent > 0 && self.back_at <= now {
            self.spent -= 1;
            self.back_at += ASK_BACK_MS;
        }
    }
}

/// This device answers one member this often within [`ANSWERS_MS`], besides
/// the first time in each channel, which lets a new device read them all at
/// once. Answers take up this member's storage allowance, and requests cost
/// next to nothing.
const ANSWERS: usize = 8;
const ANSWERS_MS: u64 = 15 * 60 * 1000;

/// The answers to each other member's requests lately, by channel and when.
#[derive(Default)]
pub(crate) struct Answered(BTreeMap<PublicKey, Vec<(Id, u64)>>);

impl Answered {
    /// Counts an answer to `asker` in `channel`, or says when the next may
    /// be.
    pub(crate) fn count(&mut self, asker: PublicKey, channel: Id, now: u64) -> Result<(), u64> {
        self.0.retain(|_, all| {
            all.retain(|&(_, at)| now < at + ANSWERS_MS);
            !all.is_empty()
        });
        let all = self.0.entry(asker).or_default();
        let channels: BTreeSet<Id> = all.iter().map(|&(channel, _)| channel).collect();
        if channels.contains(&channel) && all.len() - channels.len() >= ANSWERS {
            return Err(all
                .iter()
                .map(|&(_, at)| at + ANSWERS_MS)
                .min()
                .unwrap_or(now));
        }
        all.push((channel, now));
        Ok(())
    }

    /// The last answer counted wasn't given: another device's was.
    pub(crate) fn take_back(&mut self, asker: &PublicKey, channel: Id) {
        if let Some(all) = self.0.get_mut(asker)
            && let Some(i) = all.iter().rposition(|&(c, _)| c == channel)
        {
            all.remove(i);
        }
    }
}

/// A request that names somebody is answered by every reader within this
/// long, unless another's answer comes first: the devices that answer it at
/// once may all be closed.
const LATE_ANSWER_MS: u64 = 60_000;
/// Nobody answers late sooner than this, so that the answers given at once
/// come first.
const LATE_ANSWER_MIN_MS: u64 = 5_000;

/// When a device answers so, after it heard that another holds the request:
/// `r` is a random number below `among`, how many devices may answer. A few
/// of them answer early however many they are, and most come too late to
/// need to.
fn late_answer_ms(r: u64, among: u64) -> u64 {
    let share = (r as f64).ln_1p() / (among.max(2) as f64).ln();
    LATE_ANSWER_MIN_MS + ((LATE_ANSWER_MS - LATE_ANSWER_MIN_MS) as f64 * share) as u64
}

/// Whether `delivery` from member `by` answers `request`: it goes to the
/// device that asked, and `by` isn't one whose keys aren't wanted.
pub(crate) fn answers(request: &Opened, delivery: &pb::KeyringDelivery, by: &PublicKey) -> bool {
    matches!(
        &request.content.kind,
        Some(pb::content::Kind::KeyringRequest(ask))
            if ask.seal_key == delivery.request_seal_key
                && request.device.to_vec() == delivery.device_key
                && !ask.not_from.contains(&by.to_vec())
    )
}

/// Requests for keys this device could answer, and didn't yet: those that
/// name somebody whose keys aren't wanted, as that member's app may take
/// them on all the same, and those of a member it answered too often
/// lately.
#[derive(Default)]
pub(crate) struct LateAnswers(Vec<LateAnswer>);

struct LateAnswer {
    /// The request's message.
    message: u64,
    request: Opened,
    /// How many devices may answer it.
    among: u64,
    /// When it is answered; `None` until the server said who holds it.
    at: Option<u64>,
}

impl LateAnswers {
    /// This device may answer `request`, stored as `message`. A device can
    /// open the answers to its [`SAVED_UP`] newest requests only.
    pub(crate) fn keep(&mut self, message: u64, request: &Opened, among: usize) {
        let same = |l: &LateAnswer| l.request.device == request.device;
        if self.0.iter().filter(|l| same(l)).count() >= SAVED_UP
            && let Some(oldest) = self.0.iter().position(same)
        {
            self.0.remove(oldest);
        }
        self.0.push(LateAnswer {
            message,
            request: request.clone(),
            among: among as u64,
            at: None,
        });
    }

    /// Another device holds the request: it answers, unless the request
    /// names somebody.
    pub(crate) fn refused(&mut self, message: u64, now: u64) {
        self.0.retain_mut(|l| {
            if l.message == message {
                l.at = Some(now + late_answer_ms(random_below(l.among), l.among));
            }
            let names = matches!(
                &l.request.content.kind,
                Some(pb::content::Kind::KeyringRequest(ask)) if !ask.not_from.is_empty()
            );
            l.message != message || names
        });
    }

    /// This device answers the request at `at`.
    pub(crate) fn put_off(&mut self, message: u64, at: u64) {
        for late in self.0.iter_mut().filter(|l| l.message == message) {
            late.at = Some(at);
        }
    }

    /// The request is answered by this device now, or gone.
    pub(crate) fn drop_request(&mut self, message: u64) {
        self.0.retain(|l| l.message != message);
    }

    /// Member `by` answered a request.
    pub(crate) fn answered(&mut self, delivery: &pb::KeyringDelivery, by: &PublicKey) {
        self.0.retain(|l| !answers(&l.request, delivery, by));
    }

    fn next(&self) -> Option<u64> {
        self.0.iter().filter_map(|l| l.at).min()
    }

    fn take_due(&mut self, now: u64) -> Vec<LateAnswer> {
        let due = |l: &LateAnswer| l.at.is_some_and(|at| now >= at);
        let (due, rest) = std::mem::take(&mut self.0).into_iter().partition(due);
        self.0 = rest;
        due
    }
}

impl Groups {
    /// Whether this member may read `channel`'s history in the log as
    /// replayed so far.
    pub(super) fn reads_history(&self, view: &GroupsView<'_>, channel: Id) -> bool {
        let me = view.identity();
        view.community().is_some_and(|c| {
            c.channel_permissions(&me, channel, view.now())
                .contains(Permissions::READ_MESSAGE_HISTORY)
        })
    }

    /// Asks `channel`'s other readers for keys this device lacks, if it may
    /// read history: those older than any it has (`missing_older`); those
    /// up to epoch `wrong_key`, whose keys from the members `failed_from`
    /// opened nothing; and those of the messages in [`MissingKeys`]. One
    /// request is out at a time.
    pub(super) fn ask_keyring(
        &mut self,
        host: &mut GroupsHost<'_>,
        channel: Id,
        missing_older: bool,
        wrong_key: Option<u64>,
        failed_from: BTreeSet<PublicKey>,
    ) {
        // A replica takes no request: they are made anew at the hub.
        if host.is_reading() || !self.reads_history(&host.view(), channel) {
            return;
        }
        let now = host.now_ms();
        let reasons = Reasons {
            missing_older,
            wrong_key,
            failed_from,
        };
        let me = host.device().device_key();
        let Some(slot) = host.slot_of(channel) else {
            return;
        };
        let ask = {
            let (channels, slots) = host.channels_mut_and_slots();
            let Some(group) = slots.get(&slot).and_then(|s| s.group.as_ref()) else {
                return;
            };
            let ch = channels.entry(channel).or_default();
            ch.groups.missing.ask(now, group, channel, reasons, me)
        };
        let ask = match ask {
            Ok(ask) => ask,
            Err(told) => {
                if told {
                    host.fail(Some(channel), IN_VAIN);
                }
                return;
            }
        };
        let not_from: Vec<_> = ask.not_from.into_iter().collect();
        self.ask_for_keyring(host, channel, ask.below, &ask.epochs, &not_from, false);
    }

    /// The hub answered a request for the messages `ids` with those that
    /// `came`: no key is waited for to open one it no longer has.
    pub(super) fn no_longer_there(
        &mut self,
        host: &mut GroupsHost<'_>,
        channel: Id,
        ids: &[u64],
        came: &pb::Messages,
    ) {
        // A copy may only be behind.
        if host.is_reading() {
            return;
        }
        let Some(ch) = host.channels_mut().get_mut(&channel) else {
            return;
        };
        let shown = |m: &&pb::StoredMessage| m.deleted_hash.is_empty();
        let there: BTreeSet<u64> = (came.messages.iter().filter(shown).map(|m| m.id)).collect();
        for id in ids.iter().filter(|id| !there.contains(id)) {
            ch.groups.missing.done_with(*id);
            ch.groups.stays.done_with(*id);
        }
    }

    /// Asks `channel`'s readers but `not_from` for its keys of `epochs` and
    /// those below `below`, or for the newest; or (`for_names`) for the names
    /// keys that come with them.
    pub(super) fn ask_for_keyring(
        &mut self,
        host: &mut GroupsHost<'_>,
        channel: Id,
        below: Option<u64>,
        epochs: &[u64],
        not_from: &[PublicKey],
        for_names: bool,
    ) {
        let (secret, mut request) = host.device().keyring_request_for(below, epochs, not_from);
        if let Some(pb::content::Kind::KeyringRequest(r)) = &mut request.kind {
            r.for_names = for_names;
        }
        let ch = host.channels_mut().entry(channel).or_default();
        if ch.groups.keyring.len() == SAVED_UP {
            ch.groups.keyring.remove(0);
        }
        ch.groups.keyring.push(secret);
        host.queues_mut()
            .entry(channel)
            .or_default()
            .push_back(Outgoing::Control(request));
        host.sync_channel(self, channel);
    }

    /// Tells the app of each channel where messages began or ceased to wait
    /// for keys. Where this member may not read history, nobody sends those,
    /// so it is never told to wait.
    pub(super) fn tell_lacking(&mut self, host: &mut GroupsHost<'_>) {
        let changed: Vec<(Id, bool)> = {
            let channels = host.channels();
            channels
                .iter()
                .filter_map(|(&channel, ch)| {
                    let lacks =
                        ch.groups.missing.lacks_any() && self.reads_history(&host.view(), channel);
                    (lacks != ch.groups.lacks_told).then_some((channel, lacks))
                })
                .collect()
        };
        for (channel, lacks) in changed {
            let first = host.now_ms() + SILENCE_MS;
            let ch = host.channels_mut().entry(channel).or_default();
            ch.groups.lacks_told = lacks;
            if lacks {
                ch.groups.missing.look_at.get_or_insert(first);
            }
            host.event(Event::LacksKeys { channel, lacks });
        }
    }

    pub(super) fn missing_keys_wakeup(&self, view: &GroupsView<'_>) -> Option<u64> {
        let all = view
            .channels()
            .iter()
            .filter(|(id, _)| view.ready(**id))
            .map(|(_, c)| c);
        let reads = view.is_reading();
        let look_at = |c: &crate::ChannelKeys| {
            let looks = !reads && !c.groups.missing.messages.is_empty();
            c.groups.missing.look_at.filter(|_| looks)
        };
        all.flat_map(|c| {
            [
                c.groups.missing.ask_at,
                look_at(c),
                c.groups.late_answers.next(),
            ]
        })
        .flatten()
        .min()
    }

    /// Answers the requests nobody else answered in time, if this device
    /// still may.
    fn answer_late(&mut self, host: &mut GroupsHost<'_>) {
        let now = host.now_ms();
        let mut due = Vec::new();
        {
            let ready = host.ready_channels();
            let channels = host.channels_mut();
            for (&channel, ch) in channels.iter_mut().filter(|(id, _)| ready.contains(id)) {
                due.extend(
                    ch.groups
                        .late_answers
                        .take_due(now)
                        .into_iter()
                        .map(|r| (channel, r)),
                );
            }
        }
        let mine = host.keys().identity.public();
        for (channel, mut late) in due {
            let Some(slot) = host.slot_of(channel) else {
                continue;
            };
            let newest = host.slot_newest(slot);
            let request = &late.request;
            let answer = {
                let group = host.slots().get(&slot).and_then(|s| s.group.as_ref());
                let (Some(group), Some(readers)) = (group, host.current_readers(channel)) else {
                    continue;
                };
                if self.gets_no_keys(&host.view(), channel, &request.identity) {
                    continue;
                }
                host.device()
                    .answer_keyring(group, request, &readers, newest)
                    .ok()
            };
            if let Some(answer) = answer {
                let asker = request.identity;
                if asker != mine
                    && let Err(at) = self.answered.count(asker, channel, now)
                {
                    late.at = Some(at);
                    let ch = host.channels_mut().entry(channel).or_default();
                    ch.groups.late_answers.0.push(late);
                    continue;
                }
                host.queues_mut()
                    .entry(channel)
                    .or_default()
                    .push_back(Outgoing::Control(answer));
                host.sync_channel(self, channel);
            }
        }
    }

    pub(super) fn missing_keys_tick(&mut self, host: &mut GroupsHost<'_>) {
        self.answer_late(host);
        let now = host.now_ms();
        let due: Vec<Id> = {
            let channels = host.channels();
            channels
                .iter()
                .filter(|(id, c)| {
                    host.ready(**id) && c.groups.missing.ask_at.is_some_and(|at| now >= at)
                })
                .map(|(&channel, _)| channel)
                .collect()
        };
        for channel in due {
            if let Some(ch) = host.channels_mut().get_mut(&channel) {
                ch.groups.missing.ask_at = None;
            }
            self.ask_keyring(host, channel, false, None, BTreeSet::new());
        }
        self.look_for_messages(host);
    }

    /// Looks whether the server still has the messages that wait for a key.
    fn look_for_messages(&mut self, host: &mut GroupsHost<'_>) {
        // A copy may only be behind.
        if host.is_reading() || !host.signed_in() {
            return;
        }
        let now = host.now_ms();
        let due: Vec<(Id, Vec<u64>)> = {
            let ready = host.ready_channels();
            let ready = host
                .channels_mut()
                .iter_mut()
                .filter(|(id, _)| ready.contains(id));
            ready
                .map(|(&channel, c)| (channel, c.groups.missing.look(now)))
                .collect()
        };
        for (channel, all) in due {
            for ids in all.chunks(MAX_PINS) {
                host.load_messages(channel, ids.to_vec());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine;
    use moose_e2ee::encryption::{Head, HeldKey, MAX_KEYRING_KEYS};

    /// A message lies further back than one answer reaches from where this
    /// device joined, and the member who answers holds every key.
    #[test]
    fn an_honest_member_whose_answer_had_no_room_for_a_key_is_not_passed_over() {
        let e = engine();
        let member = moose_core::keys::SigningKey::generate().public();
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let mut group = e.device().create_group(7, 2000, head).unwrap();
        group.adopt_channel_keys(7, vec![HeldKey::confirmed(2000, [1; 32])]);
        let mut missing = MissingKeys::default();
        // More than one request names.
        for epoch in 100..180 {
            missing.note(epoch, epoch, false);
        }
        for _ in 0..2 {
            let reasons = Reasons {
                missing_older: true,
                wrong_key: None,
                failed_from: BTreeSet::new(),
            };
            let Ok(ask) = missing.ask(1, &group, 7, reasons, e.device().device_key()) else {
                break;
            };
            assert_eq!(ask.not_from, BTreeSet::new());
            let below = ask.below.unwrap();
            let from = below.saturating_sub(MAX_KEYRING_KEYS as u64).max(1);
            let brought: BTreeSet<u64> = (ask.epochs.into_iter()).chain(from..below).collect();
            let keys = brought.iter().map(|e| HeldKey::confirmed(*e, [1; 32]));
            group.adopt_channel_keys(7, keys.collect());
            let taken = KeyringTaken {
                added: brought.len(),
                epochs: brought,
                reached: if from > 1 { from } else { 0 },
            };
            missing.answered(member, true, &taken, &group, 7);
        }
        assert_eq!(missing.lacking(&group, 7), BTreeSet::new());
    }

    /// Whoever takes each request on at once, and answers with keys of steps
    /// nobody wants, would keep all others from it.
    #[test]
    fn who_answered_without_a_key_is_left_out_as_older_keys_are_asked_for() {
        let e = engine();
        let by = moose_core::keys::SigningKey::generate().public();
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let mut group = e.device().create_group(7, 6, head).unwrap();
        group.adopt_channel_keys(7, vec![HeldKey::confirmed(6, [1; 32])]);
        let mut missing = MissingKeys::default();
        missing.note(1, 5, false);
        let ask = |missing: &mut MissingKeys, missing_older| {
            let reasons = Reasons {
                missing_older,
                wrong_key: None,
                failed_from: BTreeSet::new(),
            };
            missing.ask(1, &group, 7, reasons, e.device().device_key())
        };
        let first = ask(&mut missing, false).ok().unwrap();
        assert_eq!((first.epochs, first.not_from), (vec![5], [].into()));
        let taken = KeyringTaken {
            added: 1,
            epochs: [3].into(),
            reached: 0,
        };
        missing.answered(by, true, &taken, &group, 7);
        let next = ask(&mut missing, true).ok().unwrap();
        assert_eq!((next.below, next.not_from), (Some(6), [by].into()));
        // The others have a minute to answer it.
        assert!(missing.ask_at.unwrap() > LATE_ANSWER_MS);
    }

    #[test]
    fn a_request_nobody_answers_is_made_again_within_seconds_and_then_rarely() {
        let e = engine();
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let group = e.device().create_group(7, 5, head).unwrap();
        let me = e.device().device_key();
        let mut missing = MissingKeys::default();
        missing.note(1, 3, false);
        let (mut asked, mut told) = (Vec::new(), None);
        for now in 0..2 * EPOCH_AGAIN_MS / 1_000 {
            let now = now * 1_000;
            if missing.ask_at.is_some_and(|at| now < at) {
                continue;
            }
            let reasons = Reasons {
                missing_older: false,
                wrong_key: None,
                failed_from: BTreeSet::new(),
            };
            match missing.ask(now, &group, 7, reasons, me) {
                Ok(_) => asked.push(now / 1_000),
                Err(true) => told = Some(now / 1_000),
                Err(false) => {}
            }
        }
        assert_eq!(asked[..3], [0, 10, 310]);
        assert_eq!((asked.len(), told), (4, Some(610)), "{asked:?}");
    }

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
            now += SILENCE_MS;
            missing.reconnected();
        }
        let again = |n: u64| SILENCE_MS + n * EPOCH_AGAIN_MS;
        assert_eq!(looked, [again(0), again(1), again(3), again(7)]);
        missing.done_with(1);
        assert_eq!((missing.look(now), missing.look_at), (vec![], None));
    }

    /// Whoever wrote in no group this device was in reads only what is asked in
    /// the one they are in together.
    #[test]
    fn a_request_made_in_a_group_left_since_is_made_again_soon() {
        let e = engine();
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let group = e.device().create_group(7, 5, head).unwrap();
        let me = e.device().device_key();
        let ask = |missing: &mut MissingKeys, now| {
            let reasons = Reasons {
                missing_older: false,
                wrong_key: None,
                failed_from: BTreeSet::new(),
            };
            missing.ask(now, &group, 7, reasons, me).is_ok()
        };
        for moves in [&[][..], &[1_000], &[1_000, 9_000, 10_500]] {
            let mut missing = MissingKeys::default();
            missing.note(1, 3, false);
            missing.moved(0);
            assert!(ask(&mut missing, 0));
            let since = FIRST_SILENCE_MS;
            assert!(ask(&mut missing, since));
            for at in moves {
                missing.moved(since + at);
            }
            let due = missing.ask_at.unwrap();
            let soon = moves.first().map_or(SILENCE_MS, |at| at + MOVED_MS);
            assert_eq!(due, since + soon, "{moves:?}");
            assert!(!ask(&mut missing, due - 1));
            assert!(ask(&mut missing, due));
            // The one few could read doesn't count as one asked in vain.
            assert_eq!(missing.epochs[&3].times, 2 - u8::from(!moves.is_empty()));
            assert_eq!(missing.ask_at, Some(due + SILENCE_MS));
        }
    }

    /// Else, after four, a text waits a quarter of an hour for its key.
    #[test]
    fn requests_whose_keys_opened_something_come_back_within_a_minute() {
        let e = engine();
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let member = moose_core::keys::SigningKey::generate().public();
        for (opens, asks) in [(true, 12), (false, 4)] {
            let mut group = e.device().create_group(7, 100, head).unwrap();
            let mut missing = MissingKeys::default();
            let mut asked = 0;
            for n in 0..12 {
                let now = 1 + n * HELPED_BACK_MS;
                missing.note(n, 10 + n, false);
                let reasons = Reasons {
                    missing_older: false,
                    wrong_key: None,
                    failed_from: BTreeSet::new(),
                };
                let me = e.device().device_key();
                if missing.ask(now, &group, 7, reasons, me).is_err() {
                    continue;
                }
                asked += 1;
                let taken = KeyringTaken {
                    added: 1,
                    epochs: [10 + n].into(),
                    reached: 0,
                };
                group.adopt_channel_keys(7, vec![HeldKey::confirmed(10 + n, [1; 32])]);
                missing.answered(member, true, &taken, &group, 7);
                if opens {
                    missing.opened(n, now);
                } else {
                    missing.done_with(n);
                }
            }
            assert_eq!(asked, asks);
            group.delete(e.device()).unwrap();
        }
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

    #[test]
    fn a_request_that_names_somebody_is_answered_late_unless_another_member_did() {
        let mut e = engine();
        let (named, other) = (
            moose_core::keys::SigningKey::generate().public(),
            moose_core::keys::SigningKey::generate().public(),
        );
        let head = Head {
            sequence: 0,
            hash: [0; 32],
        };
        let group = e.device().create_group(7, 0, head).unwrap();
        let (_, ask) = e.device().keyring_request_for(None, &[], &[named]);
        let Some(pb::content::Kind::KeyringRequest(asked)) = &ask.kind else {
            unreachable!()
        };
        let answer = pb::KeyringDelivery {
            device_key: e.device().device_key().to_vec(),
            request_seal_key: asked.seal_key.clone(),
            ..Default::default()
        };
        let elsewhere = pb::KeyringDelivery {
            device_key: named.to_vec(),
            ..answer.clone()
        };
        let request = e.device().seal(&group, ask, None, 1).unwrap();
        let request = group.open(&request).unwrap();
        e.set_signed_in(true);
        e.messages.channels.entry(7).or_default().ready = true;
        let ch = e.groups.keys_mut(7);
        let late = &mut ch.groups.late_answers;
        late.keep(3, &request, 9);
        assert_eq!(late.next(), None);
        late.refused(3, 1_000);
        late.answered(&answer, &named);
        late.answered(&elsewhere, &other);
        let at = late.next().expect("answered late");
        assert!((1_000..=1_000 + LATE_ANSWER_MS).contains(&at));
        assert_eq!(e.missing_keys_wakeup(), Some(at));
        let late = &mut e.groups.keys_mut(7).groups.late_answers;
        late.answered(&answer, &other);
        assert_eq!(late.next(), None);
        // Another's answer may come before the server's word on the claim.
        late.keep(3, &request, 9);
        late.answered(&answer, &other);
        late.refused(3, 1_000);
        assert_eq!(late.next(), None);
    }

    #[test]
    fn of_a_thousand_devices_few_answer_late_at_the_same_time() {
        let waits: Vec<u64> = (0..1000).map(|r| late_answer_ms(r, 1000)).collect();
        let soon = LATE_ANSWER_MIN_MS + 10_000;
        assert_eq!(waits.iter().filter(|w| **w < soon).count(), 3);
        let window = LATE_ANSWER_MIN_MS..=LATE_ANSWER_MS;
        assert!(waits.iter().all(|w| window.contains(w)));
    }

    #[test]
    fn a_member_is_answered_in_every_channel_at_once_but_not_over_and_over() {
        let asker = moose_core::keys::SigningKey::generate().public();
        let mut answered = Answered::default();
        for channel in 0..50 {
            assert_eq!(answered.count(asker, channel, 0), Ok(()));
        }
        for _ in 0..ANSWERS {
            assert_eq!(answered.count(asker, 7, 1), Ok(()));
        }
        assert_eq!(answered.count(asker, 8, 2), Err(ANSWERS_MS));
        answered.take_back(&asker, 7);
        assert_eq!(answered.count(asker, 8, 2), Ok(()));
        assert_eq!(answered.count(asker, 8, 2), Err(ANSWERS_MS));
        assert_eq!(answered.count(asker, 8, ANSWERS_MS), Ok(()));
    }
}
