//! The channels' groups: which there are, their commits, and keeping in
//! step with them.

use crate::*;

impl Engine {
    pub(crate) fn commits(
        &mut self,
        slot: Id,
        searching: bool,
        page: CommitsPage,
    ) -> Result<(), ClientError> {
        let mut came = BTreeSet::new();
        let read = self.read_commits(slot, searching, page, &mut came);
        // Once for the page: each asks the server for messages again.
        for channel in came {
            self.keys_came(channel);
        }
        read
    }

    /// Reads the page for [`Engine::commits`]; `came` gets the channels in
    /// use whose older messages may open now.
    fn read_commits(
        &mut self,
        slot: Id,
        searching: bool,
        page: CommitsPage,
        came: &mut BTreeSet<Id>,
    ) -> Result<(), ClientError> {
        let CommitsPage {
            commits: page,
            mut moved,
        } = page;
        let s = self.groups.slots.entry(slot).or_default();
        s.seen = (page.start, page.epoch);
        let has_group = s.group.is_some();
        if !has_group {
            if page.epoch == 0 {
                return self.start_group(slot);
            }
            let reading = self.is_reading();
            let s = self.groups.slots.entry(slot).or_default();
            s.outside.group_head = Some(page.head_sequence);
            // A replica is only behind its hub.
            let was_out = s.out_at.is_some();
            s.out_at = s.out_at.filter(|at| reading || at.stands(&page));
            let elsewhere = was_out && s.out_at.is_none();
            // A name formed again: the group the server keeps under it is
            // the one that ended before the log formed this one, which no
            // commit carries yet.
            if self.groups.slots[&slot]
                .started_at
                .is_some_and(|at| page.head_sequence < at)
                && self.may_commit(slot)
            {
                return self.restart_group(slot, page.epoch);
            }
            let s = self.groups.slots.get_mut(&slot).expect("present");
            if let Some(seek) = s.seek.take().filter(|_| !elsewhere) {
                return self.looked_at(slot, seek, &page);
            }
            if !searching && (elsewhere || page.epoch > WELCOME_SEARCH) {
                // Look among the newest commits for the one that added
                // this device.
                let from = page.epoch.saturating_sub(WELCOME_SEARCH);
                self.get_commits(slot, from, 0, true);
                return Ok(());
            }
            self.try_page(slot, &page);
            return Ok(());
        }
        if self.group_forked(slot, &page) {
            // At once: what is sealed in it opens for nobody here.
            self.doubt_group(slot);
            self.let_go(slot)?;
            self.groups.slots.entry(slot).or_default().out_at = None;
            self.try_welcomes(slot, Vec::new());
            return Ok(());
        }
        if self.group_lost(slot, &page) {
            self.doubt_group(slot);
            return self.let_go_of_lost(slot, &page);
        }
        let head = self
            .replay
            .community
            .as_ref()
            .map_or(0, |c| c.head_sequence);
        let mut ask = None;
        for commit in &page.commits {
            let s = &self.groups.slots[&slot];
            let group = s.group.as_ref().expect("checked above");
            if commit.epoch < group.epoch() {
                continue;
            }
            // The next epoch replaces this one's secrets, so every channel
            // the group ran for here is carried first.
            ask = self.ask_segments(slot);
            if ask.is_some() {
                break;
            }
            if let Some(sent) = self.groups.slots[&slot].sent_commit.clone() {
                // The answer to this device's commit was lost with a
                // connection: it either landed here or lost to this one.
                let s = self.groups.slots.get_mut(&slot).expect("present");
                s.sent_commit = None;
                let unordered = std::mem::take(&mut s.unordered);
                let group = s.group.as_mut().expect("checked above");
                if sent == commit.commit {
                    group.merge_own_commit(&self.device)?;
                    moved = true;
                    self.own_change_ordered(slot, unordered);
                    self.added_anew(slot);
                    came.extend(self.hand_on_left(slot));
                    self.keep(Keep::Now);
                    continue;
                }
                group.discard_own_commit(&self.device)?;
                self.keep(Keep::Now);
                if unordered {
                    self.drop_unordered(slot)?;
                    self.groups.slots.get_mut(&slot).expect("present").again = true;
                    self.idle(slot);
                    return Ok(());
                }
            }
            let start = self.groups.slots[&slot]
                .group
                .as_ref()
                .expect("checked above")
                .start();
            if replaces(slot, commit) && commit.epoch != start {
                return self.group_replaced(slot, commit, &page);
            }
            if commit.head_sequence > head {
                // The commit names entries this device hasn't replayed yet:
                // fetched again a few times, then the server is taken for
                // hiding them. A fetch that brings them syncs the group at
                // once; one still unanswered is waited for.
                let now = self.out.clock.now_ms;
                let fetching = self.fetching_entries();
                let hiding = self.hiding_changes();
                let s = self.groups.slots.get_mut(&slot).expect("present");
                let (fetches, due) = match s.beyond {
                    Some((h, n, at)) if h == commit.head_sequence => (n, at),
                    _ => (0, now),
                };
                if now < due {
                    s.turn_at = Some(due);
                } else if fetching {
                    s.turn_at = Some(now + catch_up::RETRY_MS);
                } else if fetches < BEYOND_FETCHES {
                    let next = now + catch_up::RETRY_MS * 3u64.pow(fetches);
                    s.beyond = Some((commit.head_sequence, fetches + 1, next));
                    s.turn_at = Some(next);
                    self.fetch_entries();
                } else if !hiding {
                    self.hiding_found();
                }
                self.idle(slot);
                return Ok(());
            }
            // Taken out while the commit is judged, which reads the log.
            let mut group = self
                .groups
                .slots
                .get_mut(&slot)
                .and_then(|s| s.group.take())
                .expect("checked above");
            let before = group.head().map_or(0, |h| h.sequence);
            let mut wrong_by = None;
            let readers = |h: Head| {
                self.slot_readers_at(slot, h.sequence)
                    .ok_or(EncryptionError::UnknownHead)
            };
            let result =
                (self.device).judge_commit(&mut group, &commit.commit, readers, &mut wrong_by);
            // Reading a commit uses up the secret it was sealed with, also
            // where it is refused.
            self.keep(Keep::Now);
            let s = self.groups.slots.get_mut(&slot).expect("present");
            s.group = Some(group);
            let by = match result {
                Ok(by) => by,
                Err(e) => {
                    // Of a server that failed: both sides' groups went on, and
                    // nobody broke one.
                    let forked = self.stood_before_a_failover(slot);
                    self.doubt_group(slot);
                    if let Some(by) = wrong_by {
                        self.note_meddling(slot, by, before, commit.epoch);
                    } else if !forked && !self.log_differs() {
                        let by = apart::key(&commit.sent_by);
                        // Lacking keys, as in a group an earlier version
                        // joined, it can't read some that are as they should
                        // be, nor by a wrong clock.
                        let group = self.groups.slots[&slot].group.as_ref();
                        let sure = group.is_some_and(|g| self.device.holds_its_keys(g))
                            && self.is_their_doing(&e);
                        self.note_broken(slot, by, before, commit.epoch, sure);
                    }
                    // A group that replaced this one later on is joined, also
                    // where this page ends before it; else this device
                    // replaces it, if it may send.
                    if page.start > commit.epoch {
                        return self.group_replaced(slot, commit, &page);
                    }
                    if self.may_commit(slot) {
                        return self.replace_in_turn(slot, page.epoch);
                    }
                    // One that went on at a hub that failed can't follow.
                    if !self.moved_between(before, commit.head_sequence) {
                        self.fail(
                            Some(self.lead(slot)),
                            format!("A change to this channel's encryption was refused ({e})."),
                        );
                    }
                    if self.is_reading() || self.log_differs() {
                        self.idle(slot);
                        return Ok(());
                    }
                    // It opens nothing more here: out of the group, it asks
                    // to be added anew.
                    self.let_go(slot)?;
                    self.groups.slots.entry(slot).or_default().out_at = Some(OutAt::of(commit));
                    let seek = Seek::new(commit.epoch, self.log_head(), false);
                    return self.looked_at(slot, seek, &page);
                }
            };
            moved = true;
            s.beyond = None;
            s.refusals = 0;
            if let Some(group) = s.group.take_if(|g| !g.is_active()) {
                s.out_at = Some(OutAt::of(commit));
                // Removed from the group: it can't be read until re-added,
                // and a welcome back to the same group id needs the old
                // one gone from the store.
                let readers = group
                    .head()
                    .and_then(|h| self.slot_readers_at(slot, h.sequence))
                    .filter(|r| self.holds_me(r));
                if let Some(readers) = readers {
                    self.taken_out(slot, &group, &readers);
                    self.note_meddling(slot, by, before, commit.epoch);
                }
                group.delete(&self.device)?;
                self.unready(slot);
                break;
            }
            self.stepped(slot);
            self.added_anew(slot);
            came.extend(self.hand_on_left(slot));
        }
        // Before a commit of this device's own, too.
        if let Some((of, request)) = ask.or_else(|| self.ask_segments(slot)) {
            let page = Some(Box::new(CommitsPage {
                commits: page,
                moved,
            }));
            self.request(Pending::Segments { slot, of, page }, request);
            return Ok(());
        }
        let epoch = self.groups.slots[&slot]
            .group
            .as_ref()
            .map_or(0, Group::epoch);
        if page.epoch > epoch && moved {
            self.get_next_commits(slot);
            return Ok(());
        }
        self.follow_log(slot)
    }

    /// Drops a group started here whose first commit another commit beat
    /// to the server, going back to the group it would have replaced.
    pub(crate) fn drop_unordered(&mut self, slot: Id) -> Result<(), ClientError> {
        let s = self.groups.slots.entry(slot).or_default();
        s.unordered = false;
        if let Some(group) = s.group.take() {
            let was_given = |c: &Id| {
                let made = group.key_now(*c);
                let mut held = group.channel_keys(*c).into_iter();
                held.any(|k| made != Some((k.epoch, k.key)))
            };
            let given = group.start() > 0 || group.channels().iter().any(was_given);
            if s.previous.is_none() && given {
                // It replaced no group of this device's (a restart after
                // being left out): its keys are the ones kept from the
                // group replaced before. At epoch 0 too, where the server
                // was put back to before all of the group's changes.
                Self::keep_keys(&mut self.groups.channels, &group);
            }
            group.delete(&self.device)?;
        }
        s.group = s.previous.take();
        Ok(())
    }

    /// Whether a refusal of a group's commits or segments means only that
    /// the group ended, or moved on, in entries this device hasn't
    /// replayed yet: with shared groups, a group's channels move between
    /// groups and a group ends, so the server may know a group no longer
    /// stands before this device does.
    fn behind_on_groups(&self, code: ErrorCode) -> bool {
        self.shared() && matches!(code, ErrorCode::NotPermitted | ErrorCode::NotFound)
    }

    /// A refusal of a group's commits or segments: caught up from once per
    /// log head where it may mean this device is behind, else told, so a
    /// refusal that stands doesn't send requests without end unseen.
    pub(crate) fn group_refused(&mut self, slot: Id, code: ErrorCode, message: String) {
        let head = self
            .replay
            .community
            .as_ref()
            .map_or(0, |c| c.head_sequence);
        let first = self
            .groups
            .slots
            .get_mut(&slot)
            .is_none_or(|s| s.refused_at.replace(head) != Some(head));
        if first && self.behind_on_groups(code) {
            self.fetch_entries();
        } else {
            self.fail(Some(self.lead(slot)), message);
        }
    }

    /// Whether this device commits the change the slot's group needs now.
    /// One about to send does, at once; else the device the server ranked
    /// first does at once, the one ranked r after 10 s + 3 s × r, and one
    /// given no rank after 10 s + 3 s × its place among the group's readers
    /// by the same order, so a silent first choice hands over to one device
    /// at a time. A change that moves the group to a newer head (`claim`)
    /// is made only under the server's claim on it, so no two devices
    /// compute it; adding a device that has since published packages moves
    /// no head and needs none. A group's replacement after a commit every
    /// device refuses doesn't come here ([`Engine::replace_in_turn`]): the
    /// claim is keyed by log head, which the refused commit already covers.
    /// It and an orphaned group's start have turns of their own
    /// ([`Engine::start_turn`], [`Engine::claim_restart`]).
    ///
    /// The only device that reads there waits for nobody and claims nothing:
    /// a claim still held is one of a device that reads there no more, such
    /// as this person's from before a change of keys.
    /// Nor does a change that takes a device out: whoever was removed reads on
    /// until it is made, and a claim may be one of somebody who never makes
    /// it. Two who compute it cost less than that.
    /// `own`: one of this member's devices is to be added.
    pub(super) fn my_turn(&mut self, slot: Id, claim: bool, own: bool) -> Turn {
        // A replica takes no commit, whatever is queued for the hub, and a
        // hub with another log none built on this one.
        if self.sending(slot) && !self.is_reading() && !self.log_differs() {
            return Turn::Now;
        }
        // A reader who may send in none of the group's channels never
        // commits there: the server would refuse its claim and commit.
        if !self.may_commit(slot) {
            return Turn::Later;
        }
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            return Turn::Later;
        };
        let head = readers.head.sequence;
        let newest = self.slot_newest(slot);
        let (me, identity) = (self.device.device_key(), self.identity());
        if readers.devices.keys().eq([&me]) {
            return Turn::Now;
        }
        let now = self.out.clock.now_ms;
        let s = self.groups.slots.entry(slot).or_default();
        let group = s.group.as_ref();
        let present: Vec<PublicKey> = group.map_or_else(Vec::new, |g| {
            g.members().into_iter().map(|(_, d)| d).collect()
        });
        // The claim is on the group until a commit is made: entries that came
        // since are carried by it as well.
        let made = group.and_then(Group::head).map_or(0, |h| h.sequence);
        if s.lease == Some(head) || s.lease.is_some_and(|h| h > made) {
            return Turn::Now;
        }
        let removes = present.iter().any(|d| !readers.devices.contains_key(d));
        let since = match s.waiting {
            Some((h, since)) if h == newest => since,
            _ => {
                s.waiting = Some((newest, now));
                now
            }
        };
        let ranked = s.ranked.as_ref().filter(|(h, _)| *h == newest);
        let ranked = ranked.map(|(_, ranked)| ranked);
        let rank = ranked.and_then(|r| r.iter().position(|d| *d == me));
        let own = own && ranked.is_none();
        let wait = match rank {
            Some(0) => 0,
            Some(r) => TURN_WAIT_MS + TURN_STEP_MS * r as u64,
            None => {
                let order =
                    |d: &PublicKey| moose_e2ee::encryption::committer_order(slot, newest, d);
                let mine = order(&me);
                let before = |d: &&PublicKey| order(d) < mine;
                if own {
                    let mine = |d: &&PublicKey| readers.devices.get(d) == Some(&identity);
                    let place = present.iter().filter(before).filter(mine).count();
                    OWN_TURN_MS * (1 + place as u64)
                } else {
                    let place = readers.devices.keys().filter(before).count();
                    TURN_WAIT_MS + TURN_STEP_MS * place as u64
                }
            }
        };
        let held = s.lease_held_until.filter(|_| !removes);
        let at = (since + wait).max(held.unwrap_or(0));
        if now < at {
            s.turn_at = Some(at);
            return Turn::Later;
        }
        if !claim || removes {
            return Turn::Now;
        }
        self.request(
            Pending::Lease { slot, head },
            Request::ClaimCommit(pb::ClaimCommit {
                group: slot,
                head_sequence: head,
                restart_at: 0,
            }),
        );
        Turn::Claiming
    }

    /// Whether this device has texts or keyring messages queued in a
    /// channel the slot carries: they wait on the group being current.
    pub(crate) fn sending(&self, slot: Id) -> bool {
        self.slot_channels(slot)
            .iter()
            .any(|c| self.outbox.queues.get(c).is_some_and(|q| !q.is_empty()))
    }

    /// A group started here at group epoch `at` under `head`: one carrying
    /// the channel it is named by in per-channel mode, else one carrying no
    /// channel until the server's segments say where each starts.
    pub(super) fn new_group(
        &self,
        slot: Id,
        at: u64,
        head: Head,
    ) -> Result<Group, EncryptionError> {
        if self.shared() {
            self.device.create_shared_group(slot, at, head)
        } else {
            self.device.create_group(slot, at, head)
        }
    }

    /// Every device refused an ordered commit (this one did): a new group
    /// replaces the slot's, starting at the server's epoch `at` under the
    /// log's current head, with every device the log entitles. It keeps
    /// the old group's keys, and each channel goes on in it from its epoch
    /// after the old group's epoch `at`, so history still opens.
    pub(crate) fn replace_group(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        if self.contested() {
            self.outside(slot);
            return Ok(());
        }
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let mut group = self.new_group(slot, at, readers.head)?;
        let s = self.groups.slots.get_mut(&slot).expect("synced slot");
        let previous = s.group.take().expect("a group to replace");
        if self.assignment.mode() == GroupMode::Shared {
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
        self.follow_log(slot)
    }

    /// Gives `group` the keys kept for the channels it carries.
    pub(super) fn takes_kept_keys(&mut self, group: &mut Group) {
        for channel in group.channels() {
            let ch = self.groups.channels.entry(channel).or_default();
            group.adopt_channel_keys(channel, std::mem::take(&mut ch.kept_keys));
            (ch.inherited, ch.left_out) = (false, false);
        }
    }

    /// Starts a group at the slot's epoch `at` for a device that no group
    /// holds ([`Engine::outside`]), or that held the channels of a group
    /// formed again under a name the server keeps at an epoch past 0,
    /// keeping the keys it held.
    pub(crate) fn restart_group(&mut self, slot: Id, at: u64) -> Result<(), ClientError> {
        if !self.may_restart(slot) {
            self.idle(slot);
            return Ok(());
        }
        let Some(readers) = self.readers_with_me(self.lead(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let mut group = self.new_group(slot, at, readers.head)?;
        self.takes_kept_keys(&mut group);
        let s = self.groups.slots.get_mut(&slot).expect("synced slot");
        s.group = Some(group);
        s.unordered = true;
        self.follow_log(slot)
    }

    /// Another device replaced the slot's group, which ended for this device
    /// at `commit`, one of the page's: it leaves the group, keeps its keys, and
    /// joins the newest one that lets it in, by its welcome (or waits to be
    /// added). The very newest may be one that nobody can join.
    pub(crate) fn group_replaced(
        &mut self,
        slot: Id,
        commit: &pb::GroupCommit,
        page: &pb::Commits,
    ) -> Result<(), ClientError> {
        let (now, log) = (self.out.clock.now_ms, self.log_head());
        let s = self.groups.slots.get_mut(&slot).expect("synced slot");
        s.rounds.over(now);
        s.out_at = Some(OutAt::of(commit));
        s.outside.replaced_at = Some(commit.epoch);
        s.outside.started_by.clear();
        if let Some(group) = s.group.take() {
            let before = group.head().map_or(0, |h| h.sequence);
            s.outside.stood_at = Some((before, commit.epoch));
            Self::keep_keys(&mut self.groups.channels, &group);
            group.delete(&self.device)?;
            self.keep(Keep::Now);
        }
        self.unready(slot);
        self.looked_at(slot, Seek::new(commit.epoch, log, false), page)
    }

    /// Looks through the commits of the slot's group for one that lets this
    /// device in, however many pages they are: from the one it came to be out
    /// at, else from the group's first; and `starts` a group itself if there
    /// is none. Nobody should find a new group where they had a place.
    pub(crate) fn look_through(&mut self, slot: Id, starts: bool) {
        let log = self.log_head();
        let s = self.groups.slots.entry(slot).or_default();
        let from = s.out_at.map_or(s.seen.0, |at| at.epoch);
        let looked = s.looked.filter(|l| l.log == log && l.from <= from);
        let from = looked.map_or(from, |l| l.until.max(from));
        s.seek = Some(Seek::new(from, log, starts));
        self.get_commits(slot, from, 0, false);
    }

    /// Joins the slot's group by a welcome in `page`. The commits of a large
    /// group may be a page each: where this one ends before the newest, the
    /// look goes on with those of the group that stands.
    pub(crate) fn try_page(&mut self, slot: Id, page: &pb::Commits) {
        let found = Candidate::among(&page.commits);
        let Some((first, last)) = page.commits.first().zip(page.commits.last()) else {
            return self.try_welcomes(slot, found);
        };
        if last.epoch + 1 >= page.epoch {
            return self.try_welcomes(slot, found);
        }
        let mut seek = Seek::new(first.epoch, self.log_head(), false);
        seek.found = found;
        seek.next = page.start.max(last.epoch + 1);
        let next = seek.next;
        self.groups.slots.entry(slot).or_default().seek = Some(seek);
        self.get_commits(slot, next, 0, false);
    }

    /// One page of such a look.
    fn looked_at(
        &mut self,
        slot: Id,
        mut seek: Seek,
        page: &pb::Commits,
    ) -> Result<(), ClientError> {
        let there = page.commits.iter().filter(|c| c.epoch >= seek.next);
        let there: Vec<_> = there.cloned().collect();
        seek.found.extend(Candidate::among(&there));
        // Each that began while this device is out, not only the first.
        let out = &mut self.groups.slots.entry(slot).or_default().outside;
        if let Some((before, noted)) = &mut out.stood_at {
            let starts = there.iter().filter(|c| c.epoch >= *noted);
            let starts = starts.filter(|c| replaces(slot, c));
            let starts = starts.filter_map(|c| Started::of(c, *before));
            out.started_by.extend(starts);
            let more = out.started_by.len().saturating_sub(STARTS_NOTED);
            out.started_by.drain(..more);
            *noted = there.last().map_or(*noted, |c| c.epoch + 1).max(*noted);
        }
        let s = self.groups.slots.entry(slot).or_default();
        let last = there.last().map(|c| c.epoch + 1);
        // The server may order one while it puts the page together, which
        // then lacks it. Lacking it twice, it is gone.
        let lacks = last.is_none() && seek.next < page.epoch && !seek.asked_again;
        if lacks || last.is_some_and(|last| last < page.epoch) {
            seek.next = last.unwrap_or(seek.next);
            seek.asked_again = lacks;
            let next = seek.next;
            s.seek = Some(seek);
            self.get_commits(slot, next, 0, false);
            return Ok(());
        }
        // What it went on from was looked through before.
        let before = s
            .looked
            .filter(|l| l.log == seek.log && l.until >= seek.from);
        s.looked = Some(Looked {
            from: before.map_or(seek.from, |l| l.from.min(seek.from)),
            until: page.epoch,
            log: seek.log,
        });
        if seek.starts && seek.found.is_empty() {
            return self.start_again(slot, page.epoch);
        }
        self.try_welcomes(slot, seek.found);
        Ok(())
    }

    /// Starts the slot's group here, committed under the log's first entry
    /// so the server orders it; another device starting it first wins.
    pub(crate) fn start_group(&mut self, slot: Id) -> Result<(), ClientError> {
        if self.contested() {
            self.outside(slot);
            return Ok(());
        }
        if self.replay.log.is_empty() {
            self.idle(slot);
            return Ok(());
        }
        match self.my_turn(slot, true, false) {
            Turn::Now => {}
            Turn::Later => {
                self.idle(slot);
                return Ok(());
            }
            Turn::Claiming => return Ok(()),
        }
        let first = &self.replay.log[0];
        let start = Head {
            sequence: 0,
            hash: entry_hash(first),
        };
        let mut group = self.new_group(slot, 0, start)?;
        // Not only its first: where the server was put back to before all of
        // the group's changes, this device has the keys of what was read then.
        self.takes_kept_keys(&mut group);
        let s = self.groups.slots.entry(slot).or_default();
        s.group = Some(group);
        s.unordered = true;
        self.follow_log(slot)
    }

    pub(crate) fn commit(&mut self, slot: Id, readers: &Readers) -> Result<(), ClientError> {
        // Named by a channel this device may send in, where the server
        // checks the sender's right to commit.
        let channel = self
            .slot_channels(slot)
            .into_iter()
            .find(|&c| self.may_send(c))
            .unwrap_or_else(|| self.lead(slot));
        let request_group = self.request_group(slot);
        let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
        let renew = group.map(|g| moose_e2ee::encryption::Renew {
            regardless: self.returned(g, readers),
            if_added: self.asked_anew(slot, g),
        });
        let names_key = self.names_key_carried(slot, Some(readers.head));
        let wrong = !self.clocks_agree() && self.session.server_clock().told;
        let wrong = wrong.then(|| (self.server_ahead(), self.slot_newest(slot)));
        let server_now = self.session.server_clock().at(self.out.clock.now);
        let names_key = names_key.and_then(|id| self.names_key_held(&id));
        // A group that ended while an answer was out commits nothing.
        let Some(s) = self
            .groups
            .slots
            .get_mut(&slot)
            .filter(|s| s.group.is_some())
        else {
            return Ok(());
        };
        let claims = std::mem::take(&mut s.claims);
        let group = s.group.as_mut().expect("checked above");
        let epoch = group.epoch();
        // By a wrong clock others' packages aren't valid yet, or no more: a
        // group started so would leave them out, and is left to others. So
        // while the server is yet to say its time again.
        if let Some((ahead, newest)) = wrong
            && s.unordered
            && group.start() > 0
            && (claims.values().flatten()).any(|p| match ahead {
                Some(_) => moose_e2ee::encryption::addable_by(p, server_now),
                None => moose_e2ee::encryption::is_misdated(p),
            })
        {
            let wait = match (ahead, s.time_unheard) {
                (None, 0 | 1) => CLOCK_UNHEARD_WAIT_MS,
                _ => WRONG_CLOCK_WAIT_MS,
            };
            let at = self.out.clock.now_ms + wait;
            (s.not_before, s.turn_at) = (Some((at, newest)), Some(at));
            self.drop_unordered(slot)?;
            self.idle(slot);
            if ahead.is_none() {
                let waits = &mut self
                    .groups
                    .slots
                    .get_mut(&slot)
                    .expect("present")
                    .time_unheard;
                *waits += 1;
                match *waits {
                    1 => self.out.tell(Event::TimeUnheard),
                    2 => {
                        let message = "Your device's clock was changed, and this server hasn't said what time it is since. This channel's encryption can't be repaired until it does. Check your clock, then close Moose and open it again.";
                        self.fail(Some(channel), message.to_owned());
                    }
                    _ => {}
                }
                return Ok(());
            }
            let message = "Your device's clock is more than 5 minutes off, so it can't repair this channel's encryption. Set it to update automatically.";
            self.fail(Some(channel), message.to_owned());
            return Ok(());
        }
        let packages = |d: &PublicKey| claims.get(d).cloned().flatten().filter(|p| !p.is_empty());
        // A group started here is committed even alone, so the server
        // orders it.
        self.device.carry_newest_names_key(names_key);
        let made = (self.device).reconcile_renewing(
            group,
            readers,
            &renew.unwrap_or_default(),
            &packages,
            s.unordered,
        );
        self.device.carry_newest_names_key(None);
        let made = match made {
            Ok(made) => made,
            // What a member's own commit put into the group keeps anyone from
            // changing it: another takes its place.
            Err(_) if !s.unordered => return self.replace_in_turn(slot, epoch),
            Err(e) => {
                self.drop_unordered(slot)?;
                self.idle(slot);
                self.fail(
                    Some(channel),
                    format!("This channel's encryption couldn't be changed ({e})."),
                );
                return Ok(());
            }
        };
        s.time_unheard = 0;
        match made {
            Some(commit) => {
                s.sent_commit = Some(commit.commit.clone());
                let unreadable_at = s.unreadable_at.filter(|_| s.unordered);
                let had = |d: &PublicKey| {
                    claims
                        .get(d)
                        .is_some_and(|c| c.as_ref().is_some_and(|p| !p.is_empty()))
                };
                self.unclaimable.retain(|d, _| !had(d));
                // Sealing it used a secret up, and it may wait its turn.
                self.keep(Keep::Now);
                self.request(
                    Pending::Commit { slot },
                    Request::SubmitCommit(pb::SubmitCommit {
                        group: request_group,
                        channel,
                        epoch,
                        commit: commit.commit,
                        welcome: commit.welcome.unwrap_or_default(),
                        tree: commit.tree.unwrap_or_default(),
                        head_sequence: readers.head.sequence,
                        unreadable_at,
                    }),
                );
                Ok(())
            }
            // Nothing changes: the devices to add have no packages (a
            // listed device that never connected here), or none that can be
            // used; they are asked for again later, not with every message.
            None => {
                for device in claims.into_keys() {
                    // Counted already where the server had none.
                    if self.may_be_claimed(&device) {
                        self.found_unclaimable(device, false);
                    }
                }
                self.in_step(slot)
            }
        }
    }
}
