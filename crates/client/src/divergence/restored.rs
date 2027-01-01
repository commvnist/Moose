//! A server that went back: its database was restored from a backup older
//! than what this device holds. It then lacks changes it once accepted, and
//! its groups stand at steps this device left behind, or, so that no step
//! is given out twice, at steps far ahead. This device gives the changes
//! back, and takes its groups for lost, so that the slot's group is
//! started again ([`Engine::outside`]).

use moose_core::community::{Hash, entry_hash, key_replaced, sign_vouch};
use moose_proto::v1::{self as pb, ErrorCode, Signed, client_frame::Request};

use super::Divergence;
use super::host::{DivergenceHost, DivergenceView};
use crate::random_below;
use crate::{
    BTreeSet, Change, ClientError, ENTRIES_PAGE, Event, Id, Pending, commit_frame, decode_entry,
    parse_group_id, replaces,
};

/// The changes are given back after up to this long, at random, so that of
/// many members connecting at once most find it done.
const GIVE_BACK_SPREAD_MS: u64 = 3_000;
/// The waits after answers in a row that put a change off (the server
/// failing, or still collecting changes).
const GIVE_BACK_WAITS_MS: [u64; 10] = [
    1_000, 2_000, 5_000, 15_000, 30_000, 60_000, 60_000, 60_000, 60_000, 300_000,
];
/// The waits between looks whether another member's app gave this member's
/// join back.
const JOIN_WAITS_MS: [u64; 8] = [
    5_000, 10_000, 30_000, 60_000, 60_000, 60_000, 60_000, 300_000,
];
/// A server moves the steps of its groups on by more than this after a
/// restore. No device falls this far behind by being away.
const STEPS_JUMPED: u64 = 1 << 19;

/// What a restored server's older copy means for this community here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Restored {
    /// Nothing, or nothing any more.
    #[default]
    Over,
    /// Changes are being given back and groups started again: texts wait.
    SettingUp,
    /// The server doesn't know this member joined: another member's app has
    /// to give the join back, as nobody vouches for their own.
    JoinLost,
    /// The same, or it knows them by the keys they had before: this app hands
    /// in the change of them again.
    KeysLost,
    /// It knows them by keys that took the place of theirs, restored or not:
    /// by their own doing on another device, or that of whoever has a recovery
    /// key they replaced after the backup. Which of these it is, this app
    /// can't tell where the server says no more to somebody who is no member.
    Replaced,
    /// The server has taken other changes than this log holds. Nothing is
    /// given back or started here, as following the server could undo a
    /// removal: the person decides ([`Engine::went_on`]).
    Differs,
}

/// How this engine's log and groups compare with the server's.
#[derive(Default)]
pub(crate) struct Restoring {
    told: Restored,
    /// Changes the server lacks, being given back on this connection.
    giving: Option<Giving>,
    /// The server doesn't know this member's join: when to look again.
    join_at: Option<u64>,
    /// How often it was looked for.
    join_looks: usize,
    differs: bool,
    /// Other keys took the place of this member's there.
    pub(crate) replaced: bool,
    /// The server's log, being read back to where it parts from this one,
    /// and whether it was on this connection.
    pub(crate) split: Option<super::split::Split>,
    pub(crate) split_looked: bool,
    /// When it is asked for again, as it couldn't be had.
    pub(crate) split_at: Option<u64>,
    /// It was, and can't be followed.
    pub(crate) unreadable: bool,
    /// The server's log where it went on without this one's last changes,
    /// and without which of them the person goes on with it.
    pub(crate) parted: Option<super::lacking::Parted>,
    pub(crate) agreed: Option<super::lacking::Agreed>,
    /// The slots whose group the server lost, until a group holds this
    /// device there again.
    lost: BTreeSet<Id>,
}

pub(crate) struct Giving {
    /// The sequence of the next entry to give back.
    next: u64,
    /// The first this device doesn't vouch for: what its log gained since
    /// it connected came from the server.
    end: u64,
    /// When it goes; `None` while the answer is awaited.
    at: Option<u64>,
    /// Answers in a row that put it off.
    put_off: usize,
    /// The server takes the next entry not from this member, and perhaps
    /// from another, whose app holds it too: only looked for then.
    left: bool,
}

impl Restoring {
    /// What was under way ends with the connection: the next one compares
    /// the logs afresh.
    pub(crate) fn disconnected(&mut self) {
        self.giving = None;
        self.join_at = None;
        self.split = None;
        self.split_looked = false;
        self.split_at = None;
        self.unreadable = false;
    }
}

impl Divergence {
    /// The server's log ended at `head` as this device connected: whether
    /// it went back behind this log, or took other changes.
    pub(crate) fn compare_heads(&mut self, host: &mut DivergenceHost<'_>, head: Option<&pb::Head>) {
        self.restoring.disconnected();
        self.restoring.differs = false;
        self.restoring.parted = None;
        self.compare_logs(host, head);
        if !self.restoring.differs {
            self.restoring.agreed = None;
        }
    }

    pub(super) fn compare_logs(&mut self, host: &mut DivergenceHost<'_>, head: Option<&pb::Head>) {
        let (root_hash, head_sequence) = match host.community() {
            Some(c) => (c.root_hash, c.head_sequence),
            None => return,
        };
        let Some(head) = head else {
            return;
        };
        // A hub the log names elsewhere is followed there.
        if host.moved_away() || head.root_hash != root_hash.to_vec() {
            return;
        }
        let ours = usize::try_from(head.sequence)
            .ok()
            .and_then(|s| host.log().get(s));
        let Some(ours) = ours else {
            return;
        };
        let same = entry_hash(ours).as_slice() == head.hash.as_slice();
        // A replica lags by design.
        if host.is_reading() {
            if !same {
                self.look_for_split(host);
            }
        } else if !same {
            self.restoring.differs = true;
            self.look_for_split(host);
        } else if head.sequence < head_sequence {
            self.restoring.giving = Some(Giving {
                next: head.sequence + 1,
                end: head_sequence + 1,
                at: Some(host.now_ms() + random_below(GIVE_BACK_SPREAD_MS)),
                put_off: 0,
                left: false,
            });
        }
    }

    /// Whether the server went back to before this member joined, or knows
    /// them by the key they had then, rather than them being removed since.
    /// Gives it the changes all the same: what a member it knows wrote it
    /// takes from anybody, and more once it knows who this is. Looks again
    /// later where it went on without them.
    pub(crate) fn join_lost(&mut self, host: &mut DivergenceHost<'_>) -> bool {
        let me = host.identity();
        let lost = (self.restoring.giving.is_some() || self.restoring.differs)
            && host.community().is_some_and(|c| c.is_member(&me));
        if lost {
            host.set_member(self, false);
            if self.restoring.giving.is_some() {
                self.restoring.join_looks += 1;
            } else {
                self.join_still_lost(host);
            }
        }
        lost
    }

    /// This member was removed: the server takes nothing back from them, and
    /// their join isn't what it lacks. Nor is there anything to go on with.
    pub(crate) fn restores_no_more(&mut self) {
        (self.restoring.giving, self.restoring.join_at) = (None, None);
        self.restoring.join_looks = 0;
        self.restoring.differs = false;
        (self.restoring.split, self.restoring.split_at) = (None, None);
        (self.restoring.parted, self.restoring.agreed) = (None, None);
    }

    /// Looks whether the server knows this member's join by now.
    pub(crate) fn look_for_join(&mut self, host: &mut DivergenceHost<'_>) {
        let after = host.community().map_or(0, |c| c.head_sequence);
        host.request(
            self,
            Pending::LostJoin,
            Request::GetEntries(pb::GetEntries {
                after,
                from_start: false,
                limit: ENTRIES_PAGE,
                reads_take_over: true,
            }),
        );
    }

    /// The server still refuses this member.
    pub(crate) fn join_still_lost(&mut self, host: &mut DivergenceHost<'_>) {
        if let Some(giving) = &mut self.restoring.giving {
            // Nor did another's app give it back: it may be taken by now.
            giving.left = false;
            return self.give_back_next(host);
        }
        let wait = JOIN_WAITS_MS[self.restoring.join_looks.min(JOIN_WAITS_MS.len() - 1)];
        self.restoring.join_looks += 1;
        self.restoring.join_at = Some(host.now_ms() + wait);
    }

    /// The change by which this member got the key they have.
    pub(super) fn own_key_change(&self, view: &DivergenceView<'_>) -> Option<pb::RotateIdentity> {
        let me = view.identity();
        let entries = view.log().iter().rev().filter_map(decode_entry);
        let changes = entries.filter_map(|entry| match entry.change {
            Some(Change::RotateIdentity(change)) => Some(change),
            _ => None,
        });
        { changes }.find(|change| {
            let named = change.new_document.as_ref();
            let named = named.and_then(|d| moose_core::identity::verify_document(d).ok());
            named.is_some_and(|d| d.identity_key == me)
        })
    }

    /// The server went on where it knows this member by the key they had
    /// before: their recovery key said that it is another now, and that says
    /// it again. Nobody but them can put it into a log that went on.
    pub(super) fn asks_where_to_give_own_keys(&mut self, host: &mut DivergenceHost<'_>) -> bool {
        let gives = self.restoring.differs && self.own_key_change(&host.view()).is_some();
        if gives {
            let head = Request::GetHead(pb::GetHead::default());
            host.request(self, Pending::OwnKeysHead, head);
        }
        gives
    }

    pub(crate) fn give_own_keys(&mut self, host: &mut DivergenceHost<'_>, head: &pb::Head) {
        let previous = head.hash.as_slice().try_into().ok();
        let (Some(change), Some(previous)) = (self.own_key_change(&host.view()), previous) else {
            return self.look_for_join(host);
        };
        let entry = moose_core::community::sign_entry(
            host.signing_key(),
            head.sequence + 1,
            Some(previous),
            host.now(),
            Change::RotateIdentity(change),
        );
        host.request(
            self,
            Pending::OwnKeys,
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                claim_token: String::new(),
                relay: None,
                key_packages: None,
            }),
        );
    }

    /// The server knows this member again.
    pub(crate) fn join_found(&mut self, host: &mut DivergenceHost<'_>, e: pb::Entries) {
        self.restoring.join_looks = 0;
        self.restoring.replaced = false;
        self.compare_heads(host, e.head.as_ref());
        host.set_member(self, true);
        host.event(Event::SignedIn { member: true });
        host.ask_names(self);
        host.set_posts_wait_for_log();
        host.entries(self, e);
    }

    #[cfg(test)]
    pub(crate) fn seem_giving(&mut self) {
        self.restoring.giving = Some(Giving {
            next: 1,
            end: 2,
            at: None,
            put_off: 0,
            left: false,
        });
    }

    /// Whether changes are being given back: until that is done, the server
    /// takes no group and no change built on this log.
    pub(crate) fn giving_back(&self) -> bool {
        self.restoring.giving.is_some()
    }

    /// Whether the server's log holds other changes than this one, so that
    /// what is built on either is refused by those who follow the other.
    pub(crate) fn log_differs(&self) -> bool {
        self.restoring.differs
    }

    /// What a restore of the server means here now.
    pub fn restored(&self) -> Restored {
        self.restoring.told
    }

    pub(crate) fn found_to_differ(&mut self, host: &mut DivergenceHost<'_>) {
        self.restoring.differs = true;
        self.restoring.giving = None;
        self.look_for_split(host);
        self.tell_restored(host);
    }

    pub(crate) fn restoring_wakeup(&self) -> Option<u64> {
        let giving = self.restoring.giving.as_ref().and_then(|g| g.at);
        let split = self.restoring.split.as_ref().and_then(|s| s.tell_at);
        let waits = giving.into_iter().chain(self.restoring.join_at);
        waits.chain(split).chain(self.restoring.split_at).min()
    }

    pub(crate) fn restoring_tick(&mut self, host: &mut DivergenceHost<'_>) {
        let now = host.now_ms();
        if !host.signed_in() {
            return;
        }
        if self.restoring.join_at.is_some_and(|at| now >= at) {
            self.restoring.join_at = None;
            if !self.asks_where_to_give_own_keys(host) {
                self.look_for_join(host);
            }
        }
        if self.restoring.split_at.is_some_and(|at| now >= at) {
            self.restoring.split_at = None;
            self.look_for_split(host);
        }
        if let Some(split) = &mut self.restoring.split
            && split.tell_at.is_some_and(|at| now >= at)
        {
            split.tell_at = None;
            self.tell_restored(host);
        }
        let due = |g: &Giving| g.at.is_some_and(|at| now >= at);
        if self.restoring.giving.as_ref().is_some_and(due) {
            self.give_back_next(host);
        }
    }

    /// Gives the server the next change it lacks, vouched for by this
    /// member, or looks whether another member's app did; with none left,
    /// goes on as any connection does.
    pub(super) fn give_back_next(&mut self, host: &mut DivergenceHost<'_>) {
        let Some(giving) = &mut self.restoring.giving else {
            return;
        };
        giving.at = None;
        if giving.left {
            return self.look_at_log(host);
        }
        let sequence = giving.next;
        let end = giving.end;
        let next = usize::try_from(sequence)
            .ok()
            .filter(|_| sequence < end)
            .and_then(|s| host.log().get(s).cloned());
        let (Some(entry), Some(community)) = (next, host.community().cloned()) else {
            self.restoring.giving = None;
            return self.look_at_log(host);
        };
        let hash: Hash = entry_hash(&entry);
        let vouch = sign_vouch(host.signing_key(), &community, sequence, hash, host.now());
        let attester = host.identity().to_vec();
        let replaced = self.own_keys_replaced(&host.view(), sequence);
        host.request(
            self,
            Pending::GiveBack,
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                claim_token: String::new(),
                relay: Some(pb::Relay {
                    attester,
                    attestation: Some(vouch),
                    replaced,
                }),
                key_packages: None,
            }),
        );
    }

    /// The changes of this member's keys from entry `from` on, oldest first,
    /// by which a server whose log ends before them knows who this is.
    pub(super) fn own_keys_replaced(
        &self,
        view: &DivergenceView<'_>,
        from: u64,
    ) -> Vec<pb::RotateIdentity> {
        let from = usize::try_from(from).unwrap_or(usize::MAX);
        let mut key = view.identity();
        let mut replaced = Vec::new();
        for entry in view.log().iter().skip(from).rev().filter_map(decode_entry) {
            let Some(Change::RotateIdentity(change)) = entry.change else {
                continue;
            };
            let named = change.new_document.as_ref();
            let named = named.and_then(|d| moose_core::identity::verify_document(d).ok());
            if named.is_some_and(|d| d.identity_key == key)
                && let Some(old) = key_replaced(&change)
            {
                key = old;
                replaced.push(change);
            }
        }
        replaced.reverse();
        replaced
    }

    /// Asks where the server's log ends by now: as a member, or whether it
    /// knows this one by now.
    pub(super) fn look_at_log(&mut self, host: &mut DivergenceHost<'_>) {
        if host.member() {
            host.fetch_entries(self);
        } else {
            self.look_for_join(host);
        }
    }

    pub(crate) fn given_back(&mut self, host: &mut DivergenceHost<'_>) {
        if let Some(giving) = &mut self.restoring.giving {
            giving.next += 1;
            giving.put_off = 0;
            self.give_back_next(host);
        }
    }

    pub(crate) fn give_back_refused(&mut self, host: &mut DivergenceHost<'_>, code: ErrorCode) {
        let member = host.member();
        let Some(giving) = &mut self.restoring.giving else {
            return;
        };
        match code {
            // Another member's app gave it back first, or the server took
            // another change there: its log says which.
            ErrorCode::StaleHead if member => host.fetch_entries(self),
            // Says nothing of the server's log: this member may be no
            // member there yet, or may not vouch for this entry.
            ErrorCode::StaleHead
            | ErrorCode::EntryRefused
            | ErrorCode::NotPermitted
            | ErrorCode::NotAMember
            | ErrorCode::BadSignature
            | ErrorCode::Malformed
            | ErrorCode::TooLarge => {
                giving.left = true;
                self.put_giving_off(host);
            }
            _ => self.put_giving_off(host),
        }
    }

    /// Nothing came of the last try: the next is later.
    pub(super) fn put_giving_off(&mut self, host: &mut DivergenceHost<'_>) {
        if let Some(giving) = &mut self.restoring.giving {
            let wait = GIVE_BACK_WAITS_MS[giving.put_off.min(GIVE_BACK_WAITS_MS.len() - 1)];
            giving.put_off += 1;
            giving.at = Some(host.now_ms() + wait);
        }
    }

    /// The server didn't say where its log ends: asked again later, if
    /// giving back goes on from there.
    pub(crate) fn giving_look_failed(&mut self, host: &mut DivergenceHost<'_>) {
        if self
            .restoring
            .giving
            .as_ref()
            .is_some_and(|g| g.at.is_none())
        {
            self.put_giving_off(host);
        }
    }

    /// The server's log ends at `head`, while changes are given back: goes
    /// on from there. Whether the rest of catching up waits for that.
    pub(crate) fn give_back_from(
        &mut self,
        host: &mut DivergenceHost<'_>,
        head: Option<&pb::Head>,
    ) -> bool {
        let Some(giving) = &mut self.restoring.giving else {
            return false;
        };
        let Some(head) = head else {
            return true;
        };
        let ours = usize::try_from(head.sequence)
            .ok()
            .and_then(|s| host.log().get(s));
        if ours.is_none_or(|o| entry_hash(o).as_slice() != head.hash.as_slice()) {
            self.found_to_differ(host);
            return false;
        }
        if head.sequence + 1 >= giving.end {
            self.restoring.giving = None;
            return false;
        }
        if giving.at.is_none() {
            if head.sequence + 1 > giving.next {
                giving.next = head.sequence + 1;
                giving.put_off = 0;
                giving.left = false;
                self.give_back_next(host);
            } else {
                self.put_giving_off(host);
            }
        }
        true
    }

    /// The server sent `entry`, whose sequence this log holds already or
    /// goes on from: whether it follows another log.
    pub(crate) fn other_log(&self, view: &DivergenceView<'_>, entry: &Signed) -> bool {
        let Some(e) = decode_entry(entry) else {
            return false;
        };
        let Ok(sequence) = usize::try_from(e.sequence) else {
            return false;
        };
        let own = match (view.log().get(sequence), &e.change) {
            (Some(own), _) => entry_hash(own) != entry_hash(entry),
            // A conversation's split is settled by its own rule.
            (None, Some(Change::HubMove(_))) => false,
            (None, _) if sequence == view.log().len() => view
                .log()
                .last()
                .is_some_and(|last| entry_hash(last).as_slice() != e.previous_hash.as_slice()),
            _ => false,
        };
        own && moose_core::community::open_entry(entry).is_ok()
    }

    /// Whether the server lost the slot's group: `page`, its commits from
    /// this device's step on, names a step the group is past, or one that
    /// nobody reached commit by commit, or moves another group on from there.
    /// A server takes a commit only to the group standing, or the first of one
    /// that starts there, so the other group stands since before.
    pub(crate) fn group_lost(
        &self,
        view: &DivergenceView<'_>,
        slot: Id,
        page: &pb::Commits,
    ) -> bool {
        // A replica is only behind its hub.
        if view.is_reading() {
            return false;
        }
        let Some(s) = view.slots().get(&slot) else {
            return false;
        };
        let Some(group) = s.group.as_ref().filter(|_| !s.unordered) else {
            return false;
        };
        let at = group.epoch();
        let another = page.commits.iter().any(|c| {
            c.epoch == at
                && !replaces(slot, c)
                && commit_frame(&c.commit)
                    .and_then(|(id, _)| parse_group_id(&id))
                    .is_some_and(|(_, start)| start != group.start())
        });
        another
            || page.epoch < at
            || (page.epoch - at >= STEPS_JUMPED && page.commits.iter().all(|c| c.epoch > at))
    }

    /// Lets go of a group the server lost, keeping its keys. Where another
    /// device started it again, a commit from `page` on lets this one in.
    pub(crate) fn let_go_of_lost(
        &mut self,
        host: &mut DivergenceHost<'_>,
        slot: Id,
        page: &pb::Commits,
    ) -> Result<(), ClientError> {
        host.let_go(self, slot)?;
        // The server counts from an older step again.
        host.slots_mut().entry(slot).or_default().out_at = None;
        self.restoring.lost.insert(slot);
        self.tell_restored(host);
        host.try_page(self, slot, page);
        Ok(())
    }

    /// A group holds this device in the slot again.
    pub(crate) fn lost_no_more(&mut self, host: &mut DivergenceHost<'_>, slot: Id) {
        if self.restoring.lost.remove(&slot) {
            self.tell_restored(host);
        }
    }

    /// Tells the person what a restore means here, if that changed.
    pub(crate) fn tell_restored(&mut self, host: &mut DivergenceHost<'_>) {
        // A slot that ended, or whose channels this member may no longer
        // read, gets no group back. While the groups are being named
        // nothing says which slots there are.
        if !host.group_names_pending() {
            let mut lost = std::mem::take(&mut self.restoring.lost);
            let channels = |slot| host.slot_channels(slot);
            let reads = |c| host.reads_texts(c);
            lost.retain(|&slot| channels(slot).iter().any(|&c| reads(c)));
            self.restoring.lost = lost;
        }
        let out = !host.member() && !host.removed();
        let r = &self.restoring;
        let looks = !out && r.split.as_ref().is_some_and(|s| s.tell_at.is_some());
        let state = if r.differs && looks {
            // Told once it is known which side counts, or that takes long.
            r.told
        } else if !host.member() && r.replaced {
            Restored::Replaced
        } else if out && (r.join_at.is_some() || r.join_looks > 0) {
            match self.own_key_change(&host.view()) {
                Some(_) => Restored::KeysLost,
                None => Restored::JoinLost,
            }
        } else if r.differs {
            Restored::Differs
        } else if r.giving.is_some() || !r.lost.is_empty() {
            Restored::SettingUp
        } else {
            Restored::Over
        };
        if state != r.told {
            self.restoring.told = state;
            host.event(Event::Restored(state));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::OutAt;
    use crate::engine::tests::{T0, engine};

    #[test]
    fn a_restore_is_over_once_nothing_is_left_to_wait_for() {
        // Nobody but the server knows that the join was given back.
        let mut e = engine();
        e.divergence.restoring.join_looks = 2;
        e.tell_restored();
        assert_eq!(e.divergence.restoring.told, Restored::JoinLost);
        e.server_ready(pb::Ready {
            member: true,
            ..Default::default()
        });
        assert_eq!(e.divergence.restoring.told, Restored::Over);

        // A channel deleted, or closed to this member, before its group
        // was started again.
        e.divergence.restoring.told = Restored::SettingUp;
        e.divergence.restoring.lost.insert(7);
        e.tell_restored();
        assert_eq!(e.divergence.restoring.told, Restored::Over);
    }

    #[test]
    fn where_a_device_came_to_be_out_counts_only_while_the_server_holds_it() {
        let commit = |epoch, commit: &[u8]| pb::GroupCommit {
            epoch,
            commit: commit.to_vec(),
            ..Default::default()
        };
        let out = OutAt::of(&commit(6, b"left"));
        let stands = |epoch, commits: &[pb::GroupCommit]| {
            out.stands(&pb::Commits {
                epoch,
                commits: commits.to_vec(),
                ..Default::default()
            })
        };
        // The server took that commit, so it stands past its epoch.
        assert!(!stands(5, &[]) && !stands(6, &[commit(5, b"before")]));
        assert!(stands(7, &[commit(5, b"before"), commit(6, b"left")]));
        assert!(!stands(7, &[commit(6, b"another")]));
        // A page that begins past it.
        assert!(stands(40, &[commit(20, b"later")]));
    }

    #[test]
    fn another_side_of_a_split_says_nothing_of_where_a_device_was_out() {
        let mut r = crate::names::names_keys::Read::owned();
        let (by, out) = (r.owner_key(), OutAt::of(&pb::GroupCommit::default()));
        r.e.slots_mut().entry(r.channel).or_default().out_at = Some(out);
        let kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        assert_eq!(kept.slots()[&r.channel].out_at, Some(out));
        let entry = r.signed(&by, crate::names::names_keys::channel("theirs"), None);
        let side = pb::Superseded {
            entries: vec![entry],
            ..Default::default()
        };
        assert!(r.e.give_way(side));
        assert!(r.e.slots().values().all(|s| s.out_at.is_none()));
    }

    /// Whether this device hears it while changes are given back, or as it
    /// connects.
    #[test]
    fn who_was_removed_gives_nothing_back_and_asks_no_more() {
        let r = crate::names::names_keys::Read::owned();
        let length = r.e.log().len() as u64;
        for connects in [false, true] {
            let mut e = engine();
            e.set_log(r.e.log().to_vec());
            e.set_community(Some(r.log().clone()));
            e.set_member(true);
            e.set_signed_in(true);
            let refused = || pb::Error {
                code: ErrorCode::NotAMember.into(),
                ..Default::default()
            };
            if connects {
                let ready = pb::Ready {
                    head: Some(pb::Head {
                        sequence: 0,
                        hash: entry_hash(&e.log()[0]).to_vec(),
                        root_hash: r.log().root_hash.to_vec(),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                e.set_member(false);
                e.set_intent(crate::Intent::SignIn);
                e.server_ready(ready);
            } else {
                e.divergence.restoring.giving = Some(Giving {
                    next: 1,
                    end: length,
                    at: None,
                    put_off: 0,
                    left: true,
                });
                e.failed(Pending::Entries, refused()).unwrap();
            }
            assert!(e.removed() && !e.member(), "{connects}");
            assert!(!e.giving_back());
            assert_eq!(e.restoring_wakeup(), None, "{connects}");
        }
    }

    /// Its log goes to members only: asked for every minute, it would be
    /// refused for as long as the app is open.
    #[test]
    fn a_log_that_is_kept_from_this_member_is_not_asked_for_again() {
        for code in [ErrorCode::NotAMember, ErrorCode::Banned] {
            for (member, removed) in [(true, false), (false, false), (false, true)] {
                let r = crate::names::names_keys::Read::owned();
                let mut e = engine();
                e.set_log(r.e.log().to_vec());
                e.set_community(Some(r.log().clone()));
                e.set_member(member);
                e.set_removed(removed);
                e.set_signed_in(true);
                e.divergence.restoring.differs = true;
                assert!(e.look_for_split());
                let refused = || pb::Error {
                    code: code.into(),
                    ..Default::default()
                };
                e.failed(Pending::Split, refused()).unwrap();
                let case = format!("{code:?} {member} {removed}");
                // A member's own log says whether they still are one.
                assert_eq!(e.fetching_entries(), member, "{case}");
                assert!(e.divergence.restoring.split.is_none(), "{case}");
                assert_eq!(e.restoring_wakeup(), None, "{case}");
                // Any other failure passes.
                e.set_member(member);
                e.divergence.restoring.split_looked = false;
                assert!(e.look_for_split());
                let failure = pb::Error {
                    code: ErrorCode::Internal.into(),
                    ..Default::default()
                };
                e.failed(Pending::Split, failure).unwrap();
                assert!(e.restoring_wakeup().is_some(), "{case}");
            }
        }
    }

    #[test]
    fn nothing_of_a_restore_is_due_while_offline() {
        let mut e = engine();
        e.set_signed_in(true);
        e.divergence.restoring.giving = Some(Giving {
            next: 1,
            end: 3,
            at: Some(T0 + 1_000),
            put_off: 0,
            left: false,
        });
        e.divergence.restoring.join_at = Some(T0 + 1_000);
        assert_eq!(e.next_wakeup(), Some(T0 + 1_000));
        e.disconnected();
        e.tick(T0 + 2_000);
        let next = e.next_wakeup();
        assert!(next.is_none_or(|at| at > T0 + 2_000), "{next:?}");
    }
}
