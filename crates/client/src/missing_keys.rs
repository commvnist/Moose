//! Messages sealed at steps of a channel's group that this device has no
//! key of: what was sent before it joined, and while the group went on
//! without it. Another member's keyring brings the keys, and the messages
//! are fetched again then.

use comvoip_core::permissions::Permissions;

use crate::{BTreeMap, BTreeSet, Engine, Id, Outgoing, PublicKey};

/// Messages remembered per channel; past this the oldest are forgotten
/// (reading back to them finds them again).
const MAX_MESSAGES: usize = 500;
/// How many requests a device makes at once per channel. Each spent one
/// comes back [`ASK_BACK_MS`] after it or the one before came back, so an
/// app connected for days doesn't run out.
pub(crate) const SAVED_UP: usize = 4;
const ASK_BACK_MS: u64 = 15 * 60 * 1000;
/// A request nobody answered in this long is made again.
const SILENCE_MS: u64 = 5 * 60 * 1000;
/// How often an epoch's key is asked for at once, the second time of other
/// members if the first answer lacked it. Nobody reachable holds it then,
/// so it is asked for after [`EPOCH_AGAIN_MS`], and after twice as long each
/// time, [`MAX_DOUBLINGS`] times at most.
const ASKS_FOR_EPOCH: u8 = 2;
const EPOCH_AGAIN_MS: u64 = 60 * 60 * 1000;
const MAX_DOUBLINGS: u8 = 5;

/// What one channel lacks keys for.
#[derive(Default)]
pub(crate) struct MissingKeys {
    /// The messages by id, each with the epoch it was sealed at.
    messages: BTreeMap<u64, u64>,
    /// When the request still unanswered was made.
    asked_at: Option<u64>,
    /// How often, and when last, each epoch was asked for on this
    /// connection.
    epochs: BTreeMap<u64, (u8, u64)>,
    /// The members who answered a request on this connection.
    answered_by: BTreeSet<PublicKey>,
    /// Requests spent of [`SAVED_UP`], and when the next one comes back.
    spent: usize,
    back_at: u64,
    /// When to ask again for what is still lacking.
    ask_at: Option<u64>,
}

impl MissingKeys {
    /// Message `id` was sealed at `epoch`, whose key isn't held.
    pub(crate) fn note(&mut self, id: u64, epoch: u64) {
        self.messages.insert(id, epoch);
        if self.messages.len() > MAX_MESSAGES {
            self.messages.pop_first();
        }
    }

    /// Message `id` opened.
    pub(crate) fn opened(&mut self, id: u64) {
        self.messages.remove(&id);
    }

    /// Each message with its epoch, newest first.
    pub(crate) fn messages(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.messages.iter().rev().map(|(&id, &epoch)| (id, epoch))
    }

    /// Requests and answers belong to one connection's view.
    pub(crate) fn reconnected(&mut self) {
        let messages = std::mem::take(&mut self.messages);
        *self = Self {
            messages,
            ..Self::default()
        };
    }

    /// Member `by` answered a request, the newest made or not, with `added`
    /// keys that were lacking.
    pub(crate) fn answered(&mut self, by: PublicKey, newest_request: bool, added: usize) {
        self.answered_by.insert(by);
        if added > 0 {
            // A page of keys at a time comes: epochs below it were asked
            // for, and not yet refused.
            self.epochs.clear();
        }
        if newest_request || added > 0 {
            self.asked_at = None;
        }
    }

    /// Takes back the requests that came back by `now`.
    fn refill(&mut self, now: u64) {
        while self.spent > 0 && self.back_at <= now {
            self.spent -= 1;
            self.back_at += ASK_BACK_MS;
        }
    }
}

impl Engine {
    /// Whether this member may read `channel`'s history in the log as
    /// replayed so far.
    pub(crate) fn reads_history(&self, channel: Id) -> bool {
        let me = self.identity();
        self.community.as_ref().is_some_and(|c| {
            c.channel_permissions(&me, channel, self.now)
                .contains(Permissions::READ_MESSAGE_HISTORY)
        })
    }

    /// Asks `channel`'s other readers for keys this device lacks, if it may
    /// read history: those older than any it has (`missing_older`); those
    /// up to epoch `wrong_key`, whose keys from the members `failed_from`
    /// opened nothing; and those of the messages in [`MissingKeys`]. One
    /// request is out at a time.
    pub(crate) fn ask_keyring(
        &mut self,
        channel: Id,
        missing_older: bool,
        wrong_key: Option<u64>,
        failed_from: BTreeSet<PublicKey>,
    ) {
        // A replica takes no request: they are made anew at the hub.
        if self.is_reading() || !self.reads_history(channel) {
            return;
        }
        let now = self.now_ms;
        let Some(group) = self
            .slot_of(channel)
            .and_then(|slot| self.slots.get(&slot))
            .and_then(|s| s.group.as_ref())
        else {
            return;
        };
        let ch = self.channels.entry(channel).or_default();
        let missing = &mut ch.missing;
        let silent = missing.asked_at.is_some_and(|at| now >= at + SILENCE_MS);
        if missing.asked_at.is_some() && !silent {
            return;
        }
        missing.ask_at = None;
        missing.refill(now);
        let lacking: BTreeSet<u64> = missing
            .messages
            .values()
            .copied()
            .filter(|&epoch| !group.has_key_for(channel, epoch))
            .collect();
        // An epoch asked for before is asked for again only by itself, so
        // a key nobody holds doesn't hold up the older ones.
        let otherwise = missing_older || wrong_key.is_some();
        let asked = |epoch: &u64| missing.epochs.get(epoch).copied().unwrap_or_default();
        let due = |epoch: &u64| match asked(epoch) {
            (0, _) => 0,
            (n, _) if n < ASKS_FOR_EPOCH && !otherwise => 0,
            (n, at) => at + (EPOCH_AGAIN_MS << n.saturating_sub(ASKS_FOR_EPOCH).min(MAX_DOUBLINGS)),
        };
        let newest_due = lacking.iter().rev().find(|e| due(e) <= now).copied();
        if !otherwise && newest_due.is_none() {
            missing.ask_at = lacking.iter().map(due).min();
            return;
        }
        if missing.spent >= SAVED_UP {
            missing.ask_at = Some(missing.back_at);
            return;
        }
        // Keys below those held without a gap, or up to the newest epoch a
        // wrong key may hold or a message lacks, whichever reaches further.
        let oldest = group.keys_unbroken_since(channel);
        let below = if missing_older && oldest.is_none() {
            None
        } else {
            oldest
                .filter(|_| missing_older)
                .max(wrong_key.max(newest_due).map(|e| e + 1))
        };
        // Keys that failed came from the members who offered them, and who
        // answered without a key lacks it: any other reader answers.
        let again = newest_due.is_some_and(|e| asked(&e).0 > 0);
        let mut not_from = failed_from;
        if again {
            not_from.extend(missing.answered_by.iter().copied());
        }
        if silent && not_from.is_empty() {
            // Whoever took the request on never answered. A request that
            // names somebody is answered by others too, whoever takes it
            // on; this device's own key is no member's, so none is left out.
            not_from.insert(self.device.device_key());
        }
        for epoch in lacking {
            if below.is_none_or(|below| epoch < below) {
                let (times, at) = missing.epochs.entry(epoch).or_default();
                *times = times.saturating_add(1);
                *at = now;
            }
        }
        if missing.spent == 0 {
            missing.back_at = now + ASK_BACK_MS;
        }
        missing.spent += 1;
        missing.asked_at = Some(now);
        missing.ask_at = Some(now + SILENCE_MS);
        let not_from: Vec<_> = not_from.into_iter().collect();
        let (secret, request) = self.device.keyring_request_not_from(below, &not_from);
        if ch.keyring.len() == SAVED_UP {
            ch.keyring.remove(0);
        }
        ch.keyring.push(secret);
        ch.outbox.push_back(Outgoing::Control(request));
        self.sync_channel(channel);
    }

    pub(crate) fn missing_keys_wakeup(&self) -> Option<u64> {
        let all = self.channels.values().filter(|c| c.ready);
        all.filter_map(|c| c.missing.ask_at).min()
    }

    pub(crate) fn missing_keys_tick(&mut self) {
        let now = self.now_ms;
        let due: Vec<Id> = self
            .channels
            .iter()
            .filter(|(_, c)| c.ready && c.missing.ask_at.is_some_and(|at| now >= at))
            .map(|(&channel, _)| channel)
            .collect();
        for channel in due {
            if let Some(ch) = self.channels.get_mut(&channel) {
                ch.missing.ask_at = None;
            }
            self.ask_keyring(channel, false, None, BTreeSet::new());
        }
    }
}
