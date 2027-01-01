//! Divergence: what to do when two records of this conversation's log
//! disagree.
//!
//! The server may have gone back to an older state, or a failover may have
//! moved the conversation to a copy that lacked changes this device holds.
//! This module owns the record of what the log, groups and messages last
//! agreed on and what is still to be given back, carried over or settled, the
//! server's restored state and split being read, what another side of a split
//! took away, and the stays at hubs that failovers left.
//!
//! That state is private here. The engine reaches it through its own methods,
//! and the divergence logic reads and changes engine state through
//! [`host::DivergenceHost`] (which gives the inputs it reads and the effects
//! it asks for) and [`host::DivergenceView`] where it only reads. The
//! `impl Engine` wrappers in this file still have full access to the engine's
//! fields.

use std::collections::{BTreeSet, VecDeque};

use moose_core::community::{Community, Given, Id, sign_entry};
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::Opened;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, ErrorCode, Signed, Stay, community_entry::Change};

use crate::{
    CARRIES_AGAIN_MS, ClientError, Engine, Keep, LOST_ENTRY_BYTES, LOST_PART_BYTES, Queued,
    SentText, decode_entry,
};

use host::{DivergenceHost, DivergenceView};
use lacking::WentOn;
use restored::Restored;
use taken_over::{Ask, LeftOpen, Move, StillThere};

pub(crate) mod host;
pub(crate) mod lacking;
mod replies;
pub(crate) mod restored;
pub(crate) mod split;
pub(crate) mod taken_over;

use restored::Restoring;
use taken_over::Unsettled;

/// One engine's divergence state: what two records of the log disagree on,
/// and what is still to be settled about it.
#[derive(Default)]
pub(crate) struct Divergence {
    /// How this engine's log and groups compare with the server's.
    restoring: Restoring,
    /// How often this engine was told to read anew, never less than a time
    /// in Unix seconds, so that none comes twice
    /// ([`Engine::times_read_anew`]).
    times_read_anew: u64,
    /// What is still to be settled after failovers.
    unsettled: Unsettled,
    /// Which stay at its hub this device is in (`pb::Stay::since`), once the
    /// log said so.
    stay: Option<u64>,
    /// The deletions of members' own messages heard lately.
    deleted_lately: VecDeque<pb::DeletedByAuthor>,
    /// Those before, by number.
    sent_before: Vec<pb::SentBefore>,
    /// The entries of a side this log lost to a failover, still to be
    /// carried over as `LostBranch` parts once the log is caught up; kept
    /// until the log shows that they were.
    lost_branch: Vec<Signed>,
    /// The losing side as the hub offers it. It may be anything until the log
    /// takes it, so nothing else goes by it, and no state keeps it: the hub
    /// offers it again.
    offered_branch: Vec<Signed>,
    /// Those lost to a failover before the latest, or that can't be carried:
    /// the removals in them are made again.
    lost_before: Vec<Signed>,
    /// Entries of a lost side another member brought, of which this member may
    /// make again what no log takes over ([`taken_over::goes_by_hand`]).
    lost_carried: Vec<Signed>,
    /// What [`moose_core::community::Community::given_before`] lists, once it
    /// was looked for in the log as it goes on now.
    given_before: Option<Vec<(Signed, Given)>>,
    /// A side of a split the server said won, starting past this log's
    /// head: settled once the log is caught up ([`Engine::give_way`]).
    pending_side: Option<pb::Superseded>,
    /// When a lost side the server doesn't take yet is offered to it again, and
    /// whether the person knows.
    carries_at: Option<u64>,
    carries_later: bool,
}

impl Divergence {
    pub(super) fn read_unsettled(
        &mut self,
        m: &pb::StoredMessage,
        o: Option<&Opened>,
        me: &PublicKey,
        log: &[Signed],
    ) {
        self.unsettled.read(m, o, me, log);
    }

    pub(super) fn unsettled_keys_came(&mut self, channel: Id) {
        self.unsettled.keys_came(channel);
    }

    /// `side` parts from the log past its head: it is settled once the log
    /// reaches the split.
    pub(super) fn waits_for_split(&mut self, side: pb::Superseded) {
        self.pending_side = Some(side);
    }

    /// The log lost `lost` as it went over to another side: to a `failover`,
    /// or because the person had `chosen` so, or to neither, as the server
    /// refused this device's own failover.
    pub(super) fn lost_a_side(&mut self, lost: &[Signed], failover: bool, chosen: bool) {
        // One failover's log says nothing of what was lost to one before.
        let before = std::mem::take(&mut self.lost_branch);
        self.lost_before.extend(before);
        if failover {
            let by_hand = lost.iter().filter(|e| taken_over::goes_by_hand(e));
            self.lost_before.extend(by_hand.cloned());
            self.lost_branch = lost.to_vec();
        } else if !chosen {
            // This device's failover, which was refused, isn't made again.
            let from = 1;
            self.lost_before.extend(lost.iter().skip(from).cloned());
        }
    }
}

impl Engine {
    pub(crate) fn with_divergence<T>(
        &mut self,
        f: impl FnOnce(&mut Divergence, &mut DivergenceHost<'_>) -> T,
    ) -> T {
        let mut divergence = std::mem::take(&mut self.divergence);
        let result = f(&mut divergence, &mut DivergenceHost::new(self));
        self.divergence = divergence;
        result
    }

    pub(crate) fn divergence_disconnected(&mut self) {
        self.divergence.restoring.disconnected();
        self.divergence.unsettled.disconnected();
    }

    pub(crate) fn divergence_wakeup(&self) -> Option<u64> {
        let waits = self.divergence.unsettled.wakeup();
        waits.into_iter().chain(self.divergence.carries_at).min()
    }

    pub(crate) fn divergence_tick(&mut self, now_ms: u64) {
        if self.divergence.carries_at.is_some_and(|at| at <= now_ms) {
            self.divergence.carries_at = None;
            if self.member() && !self.fetching_entries() {
                self.carry_lost_branch();
                self.submit_next();
            }
        }
    }

    pub(crate) fn stay_since(&self) -> Option<u64> {
        self.divergence.stay
    }

    pub(crate) fn lost_branch_empty(&self) -> bool {
        self.divergence.lost_branch.is_empty()
    }

    pub(crate) fn offered_branch_empty(&self) -> bool {
        self.divergence.offered_branch.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn lost_branch(&self) -> &[Signed] {
        &self.divergence.lost_branch
    }

    #[cfg(test)]
    pub(crate) fn push_lost_branch(&mut self, entry: Signed) {
        self.divergence.lost_branch.push(entry);
    }

    /// As while changes are given back to a server that lacks them.
    #[cfg(test)]
    pub(crate) fn seem_giving_back(&mut self) {
        self.divergence.seem_giving();
    }

    pub(crate) fn take_pending_side(&mut self) -> Option<pb::Superseded> {
        self.divergence.pending_side.take()
    }

    pub(crate) fn unsettled(&self) -> &taken_over::Unsettled {
        &self.divergence.unsettled
    }

    pub(crate) fn unsettled_mut(&mut self) -> &mut taken_over::Unsettled {
        &mut self.divergence.unsettled
    }

    pub(crate) fn hub_says_unsettled(&mut self, takeovers: &[pb::Takeover]) {
        self.divergence.unsettled.hub_says(takeovers);
    }

    pub(crate) fn set_restoring_replaced(&mut self, replaced: bool) {
        self.divergence.restoring.replaced = replaced;
    }

    /// Whether `entry` is a failover that moved this conversation to the
    /// hub this engine follows.
    pub(crate) fn failover_to_hub(&self, entry: &Signed) -> bool {
        let Some(Change::HubMove(m)) = decode_entry(entry).and_then(|e| e.change) else {
            return false;
        };
        m.reason == pb::MoveReason::Failover as i32
            && m.space == self.hub_space()
            && moose_core::address::Host::parse(&m.to_domain)
                .is_ok_and(|to| to.to_string() == self.hub_name())
    }

    /// Carries the entries of the side this log lost to a failover over as
    /// `LostBranch` parts, each following on from the last, so what they
    /// took away (members removed, permissions taken) holds here too.
    /// Carried only as far as the log as it is takes them: another member
    /// may have carried them, or their start, already.
    pub(crate) fn carry_lost_branch(&mut self) {
        if self.is_reading() || self.divergence.carries_at.is_some() {
            return;
        }
        if self.divergence.lost_branch.is_empty() {
            return self.carry_offered_branch();
        }
        let Some(c) = &self.replay.community else {
            return;
        };
        let Some(base) = c.failover_base.as_deref() else {
            return;
        };
        // Lost to a failover before the latest, whose log no entry carries.
        let first = self.divergence.lost_branch.first().and_then(decode_entry);
        let fits = first.is_some_and(|e| {
            let next = e.sequence == base.head_sequence + 1;
            e.sequence > base.head_sequence
                && (!next || e.previous_hash.as_slice() == base.head_hash.as_slice())
        });
        if !fits {
            return self
                .divergence
                .lost_before
                .append(&mut self.divergence.lost_branch);
        }
        let lost = c.left_to_carry(&self.divergence.lost_branch).to_vec();
        if self.carries_already() {
            return;
        }
        let carries = self.carry(&lost);
        // What no part takes is made again by hand. The rest is kept until all
        // of it is here: should the log lose track of where a part ended, it
        // goes from the split again.
        if carries == 0 {
            self.divergence.lost_branch.clear();
        }
        let taken = self
            .divergence
            .lost_branch
            .len()
            .saturating_sub(lost.len() - carries);
        self.divergence.lost_branch.truncate(taken);
        self.divergence
            .lost_before
            .extend_from_slice(&lost[carries..]);
        self.keep(Keep::State);
    }

    /// The hub takes nothing of `lost` for good: what this device's log held
    /// of it is made again or told like all that no entry carries. Told
    /// `why` where that is anything.
    pub(crate) fn carries_never(&mut self, why: String) {
        self.set_retried(false);
        self.changes_mut()
            .retain(|a| !matches!(a.change, Change::LostBranch(_)));
        self.divergence.offered_branch.clear();
        if !self.divergence.lost_branch.is_empty() {
            self.fail(None, why);
            self.divergence
                .lost_before
                .append(&mut self.divergence.lost_branch);
            self.keep(Keep::State);
            self.make_lost_changes_again();
        }
        self.submit_next();
    }

    /// The same for what the hub offers.
    pub(crate) fn carry_offered_branch(&mut self) {
        let offered = std::mem::take(&mut self.divergence.offered_branch);
        let Some(c) = self
            .replay
            .community
            .as_ref()
            .filter(|_| !offered.is_empty())
        else {
            return;
        };
        if self.carries_already() {
            return;
        }
        let rest = c.left_to_carry(&offered).to_vec();
        self.carry(&rest);
    }

    /// The server takes `lost` only later, as it is dated ahead where it says
    /// `why`: that is told once where it is this device's own, and offered
    /// again then. Other changes go on meanwhile.
    pub(crate) fn carries_later(&mut self, lost: pb::LostBranch, why: Option<String>) {
        self.set_retried(false);
        let wait = match why {
            Some(_) => CARRIES_AGAIN_MS,
            None => CARRIES_AGAIN_MS / 60,
        };
        if let Some(why) = why.filter(|_| !self.divergence.lost_branch.is_empty())
            && !std::mem::replace(&mut self.divergence.carries_later, true)
        {
            self.fail(None, why);
        }
        // Its later parts follow on from it.
        self.changes_mut()
            .retain(|a| !matches!(a.change, Change::LostBranch(_)));
        if self.divergence.lost_branch.is_empty() {
            self.divergence.offered_branch = lost.entries;
        }
        self.divergence.carries_at = Some(self.out.clock.now_ms + wait);
        self.submit_next();
    }

    pub(crate) fn carries_already(&self) -> bool {
        let asked = self.changes().iter().chain(self.submitted());
        { asked }.any(|a| matches!(a.change, Change::LostBranch(_)))
    }

    /// Queues `lost` in parts, and says how many entries of it the log takes.
    pub(crate) fn carry(&mut self, lost: &[Signed]) -> usize {
        let Some(mut c) = self.replay.community.clone() else {
            return 0;
        };
        let mut parts: Vec<Vec<Signed>> = vec![Vec::new()];
        let mut size = 0;
        for entry in lost {
            let n = entry.encoded_len();
            if n > LOST_ENTRY_BYTES {
                // Past what one part carries: the rest no longer follows on.
                break;
            }
            if size > 0 && size + n > LOST_PART_BYTES {
                parts.push(Vec::new());
                size = 0;
            }
            size += n;
            let part = parts.last_mut().expect("one part at least");
            part.push(entry.clone());
        }
        let mut carries = 0;
        for entries in parts.into_iter().filter(|p| !p.is_empty()) {
            let n = entries.len();
            let change = Change::LostBranch(pb::LostBranch { entries });
            let entry = sign_entry(
                &self.keys.identity,
                c.head_sequence + 1,
                Some(c.head_hash),
                self.next_time(&c),
                change.clone(),
            );
            if c.apply(&entry).is_err() {
                break;
            }
            carries += n;
            self.changes_mut().push_back(change.into());
        }
        carries
    }

    /// Takes the losing side of this conversation's latest failover's
    /// split, as the hub offers it while some of it is yet to be carried
    /// ([`Engine::carry_lost_branch`] carries it as far as the log takes
    /// it), after a side of its own that this device holds.
    pub(crate) fn offered_lost_branch(&mut self, side: pb::LostBranch) {
        self.divergence.offered_branch = side.entries;
    }
}

impl Engine {
    #[cfg(test)]
    pub(crate) fn read_split_anew(&mut self) {
        self.with_divergence(|divergence, host| divergence.read_split_anew(host));
    }

    #[cfg(test)]
    pub(crate) fn look_for_split(&mut self) -> bool {
        self.with_divergence(|divergence, host| divergence.look_for_split(host))
    }

    pub(crate) fn split_read(&mut self, page: Option<pb::Entries>) {
        self.with_divergence(|divergence, host| divergence.split_read(host, page));
    }

    pub(crate) fn split_kept_from_me(&mut self) {
        self.with_divergence(|divergence, host| divergence.split_kept_from_me(host));
    }

    #[cfg(test)]
    pub(crate) fn split_asks_after(&self) -> Option<u64> {
        self.divergence.split_asks_after()
    }

    #[cfg(test)]
    pub(crate) fn cannot_read_split(&mut self) {
        self.with_divergence(|divergence, host| divergence.cannot_read_split(host));
    }

    pub(crate) fn as_copied(&self, head: Option<&pb::Head>) -> Result<Community, &'static str> {
        let view = DivergenceView::new(self);
        self.divergence.as_copied(&view, head)
    }

    pub(crate) fn failover_wins(
        &self,
        copied: &Community,
        entry: &Signed,
    ) -> Result<(), &'static str> {
        let view = DivergenceView::new(self);
        self.divergence.failover_wins(&view, copied, entry)
    }

    pub(crate) fn took_over_a_shorter_log(&mut self, entry: &Signed) -> bool {
        self.with_divergence(|divergence, host| divergence.took_over_a_shorter_log(host, entry))
    }
}

impl Engine {
    pub(crate) fn compare_heads(&mut self, head: Option<&pb::Head>) {
        self.with_divergence(|divergence, host| divergence.compare_heads(host, head));
    }

    pub(crate) fn join_lost(&mut self) -> bool {
        self.with_divergence(|divergence, host| divergence.join_lost(host))
    }

    pub(crate) fn restores_no_more(&mut self) {
        self.divergence.restores_no_more();
    }

    pub(crate) fn look_for_join(&mut self) {
        self.with_divergence(|divergence, host| divergence.look_for_join(host));
    }

    pub(crate) fn join_still_lost(&mut self) {
        self.with_divergence(|divergence, host| divergence.join_still_lost(host));
    }

    pub(crate) fn give_own_keys(&mut self, head: &pb::Head) {
        self.with_divergence(|divergence, host| divergence.give_own_keys(host, head));
    }

    pub(crate) fn join_found(&mut self, e: pb::Entries) {
        self.with_divergence(|divergence, host| divergence.join_found(host, e));
    }

    pub(crate) fn giving_back(&self) -> bool {
        self.divergence.giving_back()
    }

    pub(crate) fn log_differs(&self) -> bool {
        self.divergence.log_differs()
    }

    pub fn restored(&self) -> Restored {
        self.divergence.restored()
    }

    pub(crate) fn found_to_differ(&mut self) {
        self.with_divergence(|divergence, host| divergence.found_to_differ(host));
    }

    pub(crate) fn restoring_wakeup(&self) -> Option<u64> {
        self.divergence.restoring_wakeup()
    }

    pub(crate) fn restoring_tick(&mut self) {
        self.with_divergence(|divergence, host| divergence.restoring_tick(host));
    }

    pub(crate) fn given_back(&mut self) {
        self.with_divergence(|divergence, host| divergence.given_back(host));
    }

    pub(crate) fn give_back_refused(&mut self, code: ErrorCode) {
        self.with_divergence(|divergence, host| divergence.give_back_refused(host, code));
    }

    pub(crate) fn giving_look_failed(&mut self) {
        self.with_divergence(|divergence, host| divergence.giving_look_failed(host));
    }

    pub(crate) fn give_back_from(&mut self, head: Option<&pb::Head>) -> bool {
        self.with_divergence(|divergence, host| divergence.give_back_from(host, head))
    }

    pub(crate) fn other_log(&self, entry: &Signed) -> bool {
        let view = DivergenceView::new(self);
        self.divergence.other_log(&view, entry)
    }

    pub(crate) fn group_lost(&self, slot: Id, page: &pb::Commits) -> bool {
        let view = DivergenceView::new(self);
        self.divergence.group_lost(&view, slot, page)
    }

    pub(crate) fn let_go_of_lost(
        &mut self,
        slot: Id,
        page: &pb::Commits,
    ) -> Result<(), ClientError> {
        self.with_divergence(|divergence, host| divergence.let_go_of_lost(host, slot, page))
    }

    pub(crate) fn lost_no_more(&mut self, slot: Id) {
        self.with_divergence(|divergence, host| divergence.lost_no_more(host, slot));
    }

    pub(crate) fn tell_restored(&mut self) {
        self.with_divergence(|divergence, host| divergence.tell_restored(host));
    }
}

impl Engine {
    /// What the server lacks where it went back to an older state and on
    /// from there, while the person hasn't said whether to go on with it.
    /// Until then this device shows what it has, and sends nothing.
    pub fn went_on(&self) -> Option<WentOn> {
        self.divergence.went_on()
    }

    /// The person goes on with the server's state as [`Engine::went_on`] says
    /// it as `id`: asked again should it lack more by the time it is
    /// followed. This device does again what they may. False where nothing
    /// is to be decided, or not yet, or it says something else by now.
    pub fn go_on(&mut self, id: &str) -> bool {
        let done = self.with_divergence(|divergence, host| divergence.go_on(host, id));
        if done {
            self.pump();
        }
        done
    }

    pub(crate) fn parted_goes_on(&mut self, entry: &Signed) {
        self.with_divergence(|divergence, host| divergence.parted_goes_on(host, entry));
    }

    #[cfg(test)]
    pub(crate) fn reads_on(&mut self, after: u64, entries: Vec<Signed>) {
        self.with_divergence(|divergence, host| divergence.reads_on(host, after, entries));
    }
}

impl Engine {
    pub(crate) fn moves(&self) -> Vec<Move> {
        let view = DivergenceView::new(self);
        self.divergence.moves(&view)
    }

    #[cfg(test)]
    pub(crate) fn failovers(&self) -> Vec<u64> {
        let view = DivergenceView::new(self);
        self.divergence.failovers(&view)
    }

    pub(crate) fn log_stay(&self) -> Stay {
        let view = DivergenceView::new(self);
        self.divergence.log_stay(&view)
    }

    pub(crate) fn here(&self) -> Stay {
        let view = DivergenceView::new(self);
        self.divergence.here(&view)
    }

    pub(crate) fn moved_from(&mut self, from: &Stay) {
        self.with_divergence(|divergence, host| divergence.moved_from(host, from))
    }

    pub(crate) fn gave_way(&mut self, from: &Stay, before: &[Move], split: u64, lost: &[Signed]) {
        self.with_divergence(|divergence, host| {
            divergence.gave_way(host, from, before, split, lost)
        })
    }

    pub(crate) fn reference_at(&self, channel: Id, id: u64, stay: &Stay) -> Option<[u8; 16]> {
        let view = DivergenceView::new(self);
        self.divergence.reference_at(&view, channel, id, stay)
    }

    pub fn times_read_anew(&self) -> u64 {
        let view = DivergenceView::new(self);
        self.divergence.times_read_anew(&view)
    }

    pub(crate) fn restore_unsettled(&mut self, state: pb::ClientState) {
        self.with_divergence(|divergence, host| divergence.restore_unsettled(host, state))
    }

    pub(crate) fn save_unsettled(&self, state: &mut pb::ClientState) {
        let view = DivergenceView::new(self);
        self.divergence.save_unsettled(&view, state)
    }

    pub fn unsettled_channels(&self) -> Vec<Id> {
        let view = DivergenceView::new(self);
        self.divergence.unsettled_channels(&view)
    }

    pub fn copied_through_kept(&mut self, channel: Id) {
        self.with_divergence(|divergence, host| divergence.copied_through_kept(host, channel))
    }

    pub(crate) fn group_forked(&self, slot: Id, page: &pb::Commits) -> bool {
        let view = DivergenceView::new(self);
        self.divergence.group_forked(&view, slot, page)
    }

    pub(crate) fn doubt_group(&mut self, slot: Id) {
        self.with_divergence(|divergence, host| divergence.doubt_group(host, slot))
    }

    pub(crate) fn stood_before_a_failover(&self, slot: Id) -> bool {
        let view = DivergenceView::new(self);
        self.divergence.stood_before_a_failover(&view, slot)
    }

    pub(crate) fn moved_between(&self, from: u64, to: u64) -> bool {
        let view = DivergenceView::new(self);
        self.divergence.moved_between(&view, from, to)
    }

    pub(crate) fn is_gone(&self, m: &pb::StoredMessage, o: &Opened) -> bool {
        let view = DivergenceView::new(self);
        self.divergence.is_gone(&view, m, o)
    }

    pub(crate) fn delete_gone(&mut self, m: &pb::StoredMessage, o: &Opened) {
        self.with_divergence(|divergence, host| divergence.delete_gone(host, m, o))
    }

    pub(crate) fn stays_undeleted(&mut self, channel: Id, id: u64) -> bool {
        self.with_divergence(|divergence, host| divergence.stays_undeleted(host, channel, id))
    }

    pub(crate) fn deleted_one_came(&mut self, m: &pb::StoredMessage, o: &Opened) {
        self.with_divergence(|divergence, host| divergence.deleted_one_came(host, m, o))
    }

    pub(crate) fn deletion_landed(&mut self, channel: Id, id: u64) {
        self.with_divergence(|divergence, host| divergence.deletion_landed(host, channel, id))
    }

    pub(crate) fn nothing_to_delete(&mut self, channel: Id, id: u64) {
        self.with_divergence(|divergence, host| divergence.nothing_to_delete(host, channel, id))
    }

    pub(crate) fn nothing_deleted(&mut self, channel: Id, text: &Queued) {
        self.with_divergence(|divergence, host| divergence.nothing_deleted(host, channel, text))
    }

    pub(crate) fn own_deleted(&mut self, channel: Id, ids: impl Fn(u64) -> bool) {
        self.with_divergence(|divergence, host| divergence.own_deleted(host, channel, ids))
    }

    pub(crate) fn passed_over(&self, entry: &pb::CommunityEntry) -> Vec<Signed> {
        let view = DivergenceView::new(self);
        self.divergence.passed_over(&view, entry)
    }

    pub(crate) fn lost_were_carried(&mut self, entries: &[Signed], passed_over: &[Signed]) {
        self.with_divergence(|divergence, host| {
            divergence.lost_were_carried(host, entries, passed_over)
        })
    }

    pub(crate) fn looks_for_given(&mut self) {
        self.with_divergence(|divergence, host| divergence.looks_for_given(host))
    }

    pub fn deleted_by_log(&self) -> Vec<(Id, u64)> {
        let view = DivergenceView::new(self);
        self.divergence.deleted_by_log(&view)
    }

    pub fn still_there(&self) -> Vec<StillThere> {
        let view = DivergenceView::new(self);
        self.divergence.still_there(&view)
    }

    pub fn left_open(&self) -> Vec<LeftOpen> {
        let view = DivergenceView::new(self);
        self.divergence.left_open(&view)
    }

    pub fn take_again(&mut self, id: &[u8], now_ms: u64) -> bool {
        self.with_divergence(|divergence, host| divergence.take_again(host, id, now_ms))
    }

    pub fn let_be(&mut self, id: &[u8]) {
        self.with_divergence(|divergence, host| divergence.let_be(host, id))
    }

    pub(crate) fn settles_what_was_left(&mut self, change: &Change, by: &PublicKey) {
        self.with_divergence(|divergence, host| divergence.settles_what_was_left(host, change, by))
    }

    pub(crate) fn settling_starts(&mut self) {
        self.with_divergence(|divergence, host| divergence.settling_starts(host))
    }

    pub(crate) fn newest_was_read(&mut self, channel: Id, refused: bool, whole: bool) {
        self.with_divergence(|divergence, host| {
            divergence.newest_was_read(host, channel, refused, whole)
        })
    }

    pub(crate) fn numbers_looked_at(&mut self, channel: Id, ask: Ask, page: &[pb::StoredMessage]) {
        self.with_divergence(|divergence, host| {
            divergence.numbers_looked_at(host, channel, ask, page)
        })
    }

    pub(crate) fn settle_taken_over(&mut self) {
        self.with_divergence(|divergence, host| divergence.settle_taken_over(host))
    }

    pub(crate) fn settling_tick(&mut self) {
        self.with_divergence(|divergence, host| divergence.settling_tick(host))
    }

    pub(crate) fn own_one_goes(&mut self, channel: Id, id: u64) {
        self.with_divergence(|divergence, host| divergence.own_one_goes(host, channel, id))
    }

    pub(crate) fn change_was_lost(&mut self, channel: Id, text: &Queued) {
        self.with_divergence(|divergence, host| divergence.change_was_lost(host, channel, text))
    }

    pub(crate) fn deleted_unanswered(&self, channel: Id, text: &Queued) -> bool {
        let view = DivergenceView::new(self);
        self.divergence.deleted_unanswered(&view, channel, text)
    }

    pub(crate) fn sent_long_before(&mut self, t: &SentText) {
        self.with_divergence(|divergence, host| divergence.sent_long_before(host, t))
    }

    pub(crate) fn make_lost_changes_again(&mut self) {
        self.with_divergence(|divergence, host| divergence.make_lost_changes_again(host))
    }

    #[cfg(test)]
    pub(crate) fn who(&self, member: &PublicKey) -> String {
        let view = DivergenceView::new(self);
        self.divergence.who(&view, member)
    }

    #[cfg(test)]
    pub(crate) fn was_lost(
        &self,
        change: &Change,
        author: &PublicKey,
        then: &str,
    ) -> Option<String> {
        let view = DivergenceView::new(self);
        self.divergence.was_lost(&view, change, author, then)
    }

    #[cfg(test)]
    pub(crate) fn in_words_of_what_happened(&self, said: String) -> String {
        let view = DivergenceView::new(self);
        self.divergence.in_words_of_what_happened(&view, said)
    }
}

impl Engine {
    pub(crate) fn named_elsewhere(
        &self,
        channel: Id,
        id: u64,
    ) -> (BTreeSet<[u8; 16]>, Option<[u8; 16]>) {
        let view = DivergenceView::new(self);
        self.divergence.named_elsewhere(&view, channel, id)
    }

    pub(crate) fn heard_deletion(
        &mut self,
        channel: Id,
        at: u64,
        (id, reference): (u64, [u8; 16]),
        by: &PublicKey,
    ) {
        self.with_divergence(|divergence, host| {
            divergence.heard_deletion(host, channel, at, (id, reference), by)
        });
    }

    #[cfg(test)]
    pub(crate) fn stays_out(
        &self,
        c: &Community,
        change: &Change,
        author: &PublicKey,
    ) -> Option<String> {
        let view = DivergenceView::new(self);
        self.divergence.stays_out(&view, c, change, author)
    }
}
