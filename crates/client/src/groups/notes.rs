//! What is noted of one channel's messages as they are read: the keys they
//! lack, the keys told that may open them, and those that stay unopened.

use std::collections::BTreeMap;

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::{EpochKey, Group};
use moose_proto::v1 as pb;

use super::apart::{TextKey, Unopened};
use super::told_keys::Told;
use super::{ChannelGroups, ChannelKeys, Groups};

/// One channel's notes, lent beside its slot's group. The channel gets an
/// entry once something is noted, not when this is lent.
pub(crate) struct Notes<'a> {
    channel: Id,
    channels: &'a mut BTreeMap<Id, ChannelKeys>,
    told: &'a mut Told,
}

impl Notes<'_> {
    fn of(&mut self) -> &mut ChannelGroups {
        &mut self.channels.entry(self.channel).or_default().groups
    }

    /// The key message `id`, marked as `text`, is to be opened with: what is
    /// noted of it, else a key told.
    pub(crate) fn key_of(&mut self, id: u64, text: &Unopened) -> TextKey {
        match self.of().stays_key_of(id) {
            TextKey::Unknown => self.told.find(self.channel, text),
            known => known,
        }
    }

    /// A key told opened a text and is confirmed, so it isn't kept as told.
    pub(crate) fn told_done_with(&mut self, epoch: u64, key: &EpochKey) {
        self.told.done_with(self.channel, epoch, key);
    }

    /// Message `id` of `epoch` lacks a key, or one failed to open it.
    pub(crate) fn missing_note(&mut self, id: u64, epoch: u64, failed: bool) {
        self.of().missing_note(id, epoch, failed);
    }

    /// No key a keyring brings is wanted for message `id` any more.
    pub(crate) fn missing_done_with(&mut self, id: u64) {
        self.of().missing_done_with(id);
    }

    /// Message `id` opened.
    pub(crate) fn missing_opened(&mut self, id: u64, now: u64) {
        self.of().missing_opened(id, now);
    }

    /// Notes message `id` as unopened; whether it is kept so.
    pub(crate) fn stays_unopened(&mut self, id: u64, text: Unopened, reads: bool) -> bool {
        self.of().stays_unopened(id, text, reads)
    }

    pub(crate) fn stays_done_with(&mut self, id: u64) {
        self.of().stays_done_with(id);
    }

    pub(crate) fn stays_row_came(&mut self, id: u64) {
        self.of().stays_row_came(id);
    }

    /// Rows that may answer what stays unopened were read; `more` follow.
    pub(crate) fn stays_rows_read(&mut self, rows: &[pb::StoredMessage], more: bool) {
        self.of().stays_rows_read(rows, more);
    }
}

impl Groups {
    /// The notes of `channel`.
    pub(crate) fn notes(&mut self, channel: Id) -> Notes<'_> {
        Notes {
            channel,
            channels: &mut self.channels,
            told: &mut self.told,
        }
    }

    /// The group in `slot`, to open a page of `channel` with, and the
    /// channel's notes beside it.
    pub(crate) fn reading(
        &mut self,
        slot: Option<Id>,
        channel: Id,
    ) -> Option<(&mut Group, Notes<'_>)> {
        let group = slot
            .and_then(|slot| self.slots.get_mut(&slot))
            .and_then(|s| s.group.as_mut())?;
        let notes = Notes {
            channel,
            channels: &mut self.channels,
            told: &mut self.told,
        };
        Some((group, notes))
    }

    /// The key told that may open `text` of `channel`.
    pub(crate) fn told_key(&self, channel: Id, text: &Unopened) -> TextKey {
        self.told.find(channel, text)
    }

    /// The messages of `channel` that wait for a key `group` may hold now.
    pub(crate) fn may_open(&self, group: &Group, channel: Id) -> Vec<u64> {
        let ch = self.channels.get(&channel);
        ch.map_or_else(Vec::new, |ch| ch.groups.missing_may_open(group, channel))
    }

    /// Message `id` of `channel` was deleted: no key is wanted for it.
    pub(crate) fn message_deleted(&mut self, channel: Id, id: u64) {
        if let Some(ch) = self.channels.get_mut(&channel) {
            ch.groups.missing_done_with(id);
        }
    }

    /// For the Host of divergence: forgets which keys every channel lacks, as
    /// the numbers the old hub gave mean other messages now, or none.
    pub(crate) fn forget_all_missing(&mut self) {
        for ch in self.channels.values_mut() {
            ch.groups.forget_missing();
        }
    }

    /// Another reader's claim, or the server, settled the request `message`:
    /// it is no longer answered late.
    pub(crate) fn late_answer_dropped(&mut self, channel: Id, message: u64) {
        let ch = self.channels.entry(channel).or_default();
        ch.groups.late_answers_drop_request(message);
    }

    /// The claim to answer `asker`'s request `message` was refused, `taken`
    /// as somebody holds it: the answer isn't counted against the asker.
    pub(crate) fn claim_refused(
        &mut self,
        channel: Id,
        message: u64,
        asker: &PublicKey,
        taken: bool,
        now: u64,
    ) {
        let ch = self.channels.entry(channel).or_default();
        if taken {
            ch.groups.late_answers_refused(message, now);
        } else {
            ch.groups.late_answers_drop_request(message);
        }
        self.answered_take_back(asker, channel);
    }
}
