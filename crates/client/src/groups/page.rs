//! What one page of commits says of a slot's group, and what each commit in
//! it does to the group held.

use moose_core::community::Id;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::{EncryptionError, Group, Head};
use moose_proto::v1 as pb;

use super::place::{OutAt, Seek};
use super::{Around, Groups};
use crate::out::Out;
use crate::{BEYOND_FETCHES, ClientError, Keep, catch_up};

/// What became of this device's commit whose answer was lost.
#[must_use]
pub(crate) enum Sent {
    /// It is the one ordered, and `started` the group or not.
    Merged { started: bool },
    /// It would have started the group, which another did first.
    Dropped,
}

/// What a commit that names entries past this device's log leads to.
#[must_use]
pub(crate) enum Beyond {
    /// Nothing yet: they may still come.
    Wait,
    /// The log is fetched again.
    Fetch,
    /// They were fetched for as often as they are.
    GaveUp,
}

/// A commit as this device judged it.
#[must_use]
pub(crate) struct Verdict {
    /// The log head the group stood at before it.
    pub(crate) before: u64,
    /// Who broke the group, where the commit shows that.
    pub(crate) wrong_by: Option<PublicKey>,
    /// Who made it, or why it was refused.
    pub(crate) by: Result<PublicKey, EncryptionError>,
}

impl Groups {
    /// Notes where the server says the slot's group began, and stands.
    pub(crate) fn page_came(&mut self, slot: Id, page: &pb::Commits) {
        self.slots.entry(slot).or_default().seen = (page.start, page.epoch);
    }

    /// Takes in a page for a slot with no group here. Returns whether the
    /// place this device came to be out at is gone from the server.
    #[must_use]
    pub(crate) fn out_of_group(&mut self, slot: Id, page: &pb::Commits, reading: bool) -> bool {
        let s = self.slots.entry(slot).or_default();
        s.outside.group_head = Some(page.head_sequence);
        // A replica is only behind its hub.
        let was_out = s.out_at.is_some();
        s.out_at = s.out_at.filter(|at| reading || at.stands(page));
        was_out && s.out_at.is_none()
    }

    /// Whether the slot's name was formed again by an entry past `head`.
    pub(crate) fn formed_after(&self, slot: Id, head: u64) -> bool {
        self.slots[&slot].started_at.is_some_and(|at| head < at)
    }

    /// Ends the look through the commits that is under way, to go on with it.
    pub(crate) fn take_seek(&mut self, slot: Id) -> Option<Seek> {
        self.slots.get_mut(&slot).expect("present").seek.take()
    }

    /// A welcome from before may lead into the slot's group again.
    pub(crate) fn forget_out_at(&mut self, slot: Id) {
        self.slots.entry(slot).or_default().out_at = None;
    }

    /// This device came to be in no group here at `commit`.
    pub(crate) fn out_since(&mut self, slot: Id, commit: &pb::GroupCommit) {
        self.slots.entry(slot).or_default().out_at = Some(OutAt::of(commit));
    }

    /// Settles a commit of this device's that was sent and not answered, now
    /// that `ordered` is the one at its epoch.
    pub(crate) fn settle_sent(
        &mut self,
        device: &moose_e2ee::encryption::Device,
        out: &mut Out,
        slot: Id,
        ordered: &[u8],
    ) -> Result<Option<Sent>, ClientError> {
        // The answer was lost with a connection: it either landed here or
        // lost to this one.
        let s = self.slots.get_mut(&slot).expect("present");
        let Some(sent) = s.sent_commit.take() else {
            return Ok(None);
        };
        let unordered = std::mem::take(&mut s.unordered);
        let group = s.group.as_mut().expect("checked above");
        if sent == ordered {
            group.merge_own_commit(device)?;
            return Ok(Some(Sent::Merged { started: unordered }));
        }
        group.discard_own_commit(device)?;
        out.keep(Keep::Now);
        if !unordered {
            return Ok(None);
        }
        self.drop_unordered(device, slot)?;
        self.slots.get_mut(&slot).expect("present").again = true;
        Ok(Some(Sent::Dropped))
    }

    /// A commit names the log head `head`, past this device's. Entries are
    /// fetched again a few times, then the server is taken for hiding them.
    /// One fetch still unanswered is waited for.
    pub(crate) fn awaits_entries(
        &mut self,
        slot: Id,
        head: u64,
        now: u64,
        fetching: bool,
    ) -> Beyond {
        let s = self.slots.get_mut(&slot).expect("present");
        let (fetches, due) = match s.beyond {
            Some((h, n, at)) if h == head => (n, at),
            _ => (0, now),
        };
        if now < due {
            s.turn_at = Some(due);
        } else if fetching {
            s.turn_at = Some(now + catch_up::RETRY_MS);
        } else if fetches < BEYOND_FETCHES {
            let next = now + catch_up::RETRY_MS * 3u64.pow(fetches);
            s.beyond = Some((head, fetches + 1, next));
            s.turn_at = Some(next);
            return Beyond::Fetch;
        } else {
            return Beyond::GaveUp;
        }
        Beyond::Wait
    }

    /// Judges `commit` against the slot's group, which follows it where it is
    /// as it should be.
    pub(crate) fn judge(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        slot: Id,
        commit: &pb::GroupCommit,
    ) -> Verdict {
        let s = self.slots.get_mut(&slot).expect("present");
        let group = s.group.as_mut().expect("checked above");
        let before = group.head().map_or(0, |h| h.sequence);
        let mut wrong_by = None;
        let readers = |h: Head| {
            around
                .seen
                .slot_readers_at(slot, h.sequence)
                .ok_or(EncryptionError::UnknownHead)
        };
        let by = around
            .device
            .judge_commit(group, &commit.commit, readers, &mut wrong_by);
        // Reading a commit uses up the secret it was sealed with, also where
        // it is refused.
        out.keep(Keep::Now);
        Verdict {
            before,
            wrong_by,
            by,
        }
    }

    /// The slot's group took `commit`. Returns the group, which isn't held
    /// any more, where that took this device out.
    #[must_use]
    pub(crate) fn took_commit(&mut self, slot: Id, commit: &pb::GroupCommit) -> Option<Group> {
        let s = self.slots.get_mut(&slot).expect("present");
        s.beyond = None;
        s.refusals = 0;
        let group = s.group.take_if(|g| !g.is_active())?;
        s.out_at = Some(OutAt::of(commit));
        Some(group)
    }

    /// Whether this is the first refusal of the slot's commits or segments at
    /// the log head `head`.
    pub(crate) fn first_refusal(&mut self, slot: Id, head: u64) -> bool {
        let s = self.slots.get_mut(&slot);
        s.is_none_or(|s| s.refused_at.replace(head) != Some(head))
    }

    /// A group started here takes the slot: its first commit isn't ordered.
    pub(crate) fn start_with(&mut self, slot: Id, group: Group) {
        let s = self.slots.entry(slot).or_default();
        s.group = Some(group);
        s.unordered = true;
    }

    /// `group`, started at the server's epoch `at`, takes the place of the
    /// slot's, which is kept until its first commit is ordered.
    pub(crate) fn replace_with(&mut self, slot: Id, mut group: Group, at: u64, shared: bool) {
        let s = self.slots.get_mut(&slot).expect("synced slot");
        let previous = s.group.take().expect("a group to replace");
        if shared {
            for c in previous.carried() {
                let epoch = c.channel_start + at.saturating_sub(c.group_start);
                group.carry(c.channel, epoch + 1, at + 1, c.keys);
            }
        } else {
            group.adopt_keys(previous.epoch_keys());
        }
        s.previous = Some(previous);
        s.group = Some(group);
        s.unordered = true;
    }

    /// Begins a look through the slot's commits, `starts` a group if it finds
    /// no way in; `log` is the log's head. Returns the epoch to look from.
    pub(crate) fn begin_look(&mut self, slot: Id, log: u64, starts: bool) -> u64 {
        let s = self.slots.entry(slot).or_default();
        let from = s.out_at.map_or(s.seen.0, |at| at.epoch);
        let looked = s.looked.filter(|l| l.log == log && l.from <= from);
        let from = looked.map_or(from, |l| l.until.max(from));
        s.seek = Some(Seek::new(from, log, starts));
        from
    }

    /// The look goes on with the next page.
    pub(crate) fn look_on(&mut self, slot: Id, seek: Seek) {
        self.slots.entry(slot).or_default().seek = Some(seek);
    }

    /// A failover or a restore makes every slot's older welcomes good again.
    pub(crate) fn forget_every_out_at(&mut self) {
        for slot in self.slots.values_mut() {
            slot.out_at = None;
        }
    }
}
