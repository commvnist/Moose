//! The community's log: what is submitted to it, and what each entry and
//! catching up bring about.

use crate::*;

impl Engine {
    /// Signs `change` as this member and submits it once the changes
    /// queued before it land. A change the log's rules refuse at the
    /// current head gets [`Event::Failed`] at once, saying why, as does
    /// any change while reading a replica; one the server refuses later
    /// gets it then.
    /// Returns whether the change was queued.
    pub fn change(&mut self, change: Change, now_ms: u64) -> bool {
        self.queue_change(change, None, now_ms, false)
    }

    /// As [`Engine::change`], of a moderator's deletion of the message with
    /// ref `of`: should the server fail before it is made, its number may be
    /// another message's at the next.
    pub fn delete_as_moderator(
        &mut self,
        channel: Id,
        id: u64,
        of: Option<[u8; 16]>,
        now_ms: u64,
    ) -> bool {
        let change = Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        });
        self.queue_change(change, of, now_ms, false)
    }

    /// [`Engine::change`], or with `anew` [`Engine::change_anew`].
    pub(crate) fn queue_change(
        &mut self,
        change: Change,
        of: Option<[u8; 16]>,
        now_ms: u64,
        anew: bool,
    ) -> bool {
        self.set_time(now_ms);
        self.news();
        // Said of one change, it holds for no later one like it.
        self.keep_queued_anew();
        if anew {
            self.names.remember_anew(&change);
        }
        let Some(mut c) = self.replay.community.clone().filter(|_| self.member()) else {
            self.fail(None, "Join the community first.");
            return false;
        };
        if self.is_reading() {
            self.fail(None, READING);
            return false;
        }
        if self.waits_for_names_key(&c, &change) {
            self.fail(None, self.no_names_key());
            return false;
        }
        let entry = sign_entry(
            &self.keys.identity,
            c.head_sequence + 1,
            Some(c.head_hash),
            self.next_time(&c),
            change.clone(),
        );
        if let Err(e) = c
            .check_new(&entry)
            .and_then(|()| c.apply(&entry).map(|_| ()))
        {
            self.fail(None, change_refused(&e));
            return false;
        }
        let mut asked = self.made_now(change);
        asked.of = of.or(asked.of);
        self.changes_mut().push_back(asked);
        self.keep(Keep::Soon);
        self.submit_next();
        self.pump();
        true
    }

    /// How many changes the server hasn't answered for yet.
    pub fn changes_waiting(&self) -> usize {
        self.changes().len() + usize::from(self.submitting() || self.has_unanswered())
    }

    /// When the next change to `c` is dated ([`Clock::next_time`]).
    pub(crate) fn next_time(&self, c: &Community) -> u64 {
        self.out.clock.next_time(c)
    }

    /// Submits an entry, carrying this device's key packages when the
    /// entry is what makes the device a reader.
    pub(crate) fn submit(&mut self, entry: Signed, claim_token: String) {
        let key_packages = match open_change(&entry) {
            Some(
                Change::Found(_)
                | Change::Join(_)
                | Change::UpdateIdentity(_)
                | Change::RotateIdentity(_),
            ) => {
                self.session.set_published(true);
                let offered = self.key_packages();
                self.out.requests.set_offered(offered);
                self.out.requests.offered().cloned()
            }
            _ => None,
        };
        self.set_submitting(true);
        self.clear_submitted();
        self.request(
            Pending::Submit(entry.clone()),
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                claim_token,
                relay: None,
                key_packages,
            }),
        );
    }

    pub(crate) fn submit_next(&mut self) {
        if self.submitting()
            || self.fetching_entries()
            || self.giving_back()
            || self.log_differs()
            || self.layout.pending().is_some()
            || self.has_unanswered()
            || (self.is_reading() && !self.changes().is_empty())
        {
            return;
        }
        self.look_at_changes();
        let Some(Asked { change, made, of }) = self.changes_mut().pop_front() else {
            self.out.requests.clear_changes_landed();
            return;
        };
        if matches!(change, Change::UpdateIdentity(_)) && !self.log_needs_document() {
            // Another of this identity's devices carried the document into
            // the log first: sent again, it would be refused as changing
            // nothing. Its key packages, which that entry would have
            // carried, go on their own. Its retry is over, so the next
            // change gets one of its own.
            self.set_retried(false);
            self.set_races(0);
            self.publish_once_listed();
            return self.submit_next();
        }
        let Some(c) = &self.replay.community else {
            self.changes_mut().push_front(Asked { change, made, of });
            return;
        };
        let change = match change {
            // A move builds on the entry it is signed after.
            Change::HubMove(m) => Change::HubMove(pb::HubMove {
                base_sequence: c.head_sequence,
                ..m
            }),
            other => other,
        };
        let ends_tokens = only_renews(&change);
        if ends_tokens && !self.renewal_is_due() {
            self.outbox.renewing_over();
            return self.submit_next();
        }
        let binds = only_binds(&change);
        if binds && !self.may_bind() {
            // Bound since, or no longer for all to see that its member is there.
            self.plan_binding();
            return self.submit_next();
        }
        let renews = self.renews_names_key(&change);
        let change = if renews {
            // Another app has named a key, or the nickname is another.
            let anew = self.names.holds_no_key();
            let again = if anew {
                self.nickname_anew(c)
            } else {
                self.nickname_again(c)
            };
            let Some(change) = again else {
                let retried = self.take_retried();
                if anew && retried {
                    self.fail(None, self.no_names_key());
                }
                return self.submit_next();
            };
            change
        } else {
            change
        };
        if self.waits_for_names_key(c, &change) {
            // What allowed it without a key is so no more: someone came
            // meanwhile, who may hold it.
            self.fail(None, self.no_names_key());
            return self.submit_next();
        }
        let community = c.kind == pb::SpaceKind::Community;
        let plain = change.clone();
        let mut change = change;
        let (key, step) = if renews && self.names.holds_no_key() {
            let (key, step) = self.names.next_step(&self.keys.identity, c);
            if let Change::SetNickname(n) = &mut change
                && n.sealed_nickname == [0]
            {
                let mine = c.members.get(&self.identity());
                let plain = mine.map_or("", |m| m.nickname.as_str());
                n.sealed_nickname =
                    core_names::seal(&key, core_names::Field::Nickname, plain.as_bytes());
            }
            (Some(key), Some(step))
        } else if ends_tokens || binds {
            // What it is for and nothing else.
            (None, None)
        } else {
            self.names_key_for(c, &change)
        };
        if let Some(key) = key {
            core_names::seal_change(&mut change, &key, community);
        }
        // Apps from before sealed names compare plain nicknames alone, and
        // refuse one equal to the member's current one as changing
        // nothing: a sealed nickname's placeholder differs from it.
        if let Change::SetNickname(n) = &mut change
            && !n.sealed_nickname.is_empty()
        {
            let current = PublicKey::from_bytes(&n.member)
                .ok()
                .and_then(|m| c.members.get(&m))
                .map(|m| m.nickname.as_str());
            if current == Some(n.nickname.as_str()) {
                n.nickname = core_names::other_placeholder(&n.nickname).to_owned();
            }
        }
        // What was lost to a failover, which more than one device may bring.
        let carrying = match &change {
            Change::LostBranch(_) => true,
            Change::Kick(_)
            | Change::Ban(_)
            | Change::Timeout(_)
            | Change::RevokeInvite(_)
            | Change::DeleteWebhook(_)
            | Change::RotateWebhook(_)
            | Change::DeleteChannel(_)
            | Change::ReplicaSet(_) => made.is_none(),
            Change::SetCommunity(s) => made.is_none() && taken_over::only_closes(s),
            _ => false,
        };
        let commitment = self.own_commitment();
        let sign = |change: Change, step: Option<pb::NamesKeyStep>| {
            let signed = |commitment| {
                let next = c.head_sequence + 1;
                let (head, at) = (Some(c.head_hash), self.next_time(c));
                let (change, step) = (change.clone(), step.clone());
                sign_entry_with(
                    &self.keys.identity,
                    next,
                    head,
                    at,
                    change,
                    step,
                    commitment,
                )
            };
            let entry = signed(commitment.clone());
            // One with no room for it leaves it to the next.
            if commitment.is_empty() || entry.body.len() <= moose_core::community::MAX_ENTRY_BYTES {
                entry
            } else {
                signed(Vec::new())
            }
        };
        let entry = if step.is_none() || core_names::writes_name(&plain, community) {
            sign(change, step)
        } else {
            // One that writes no name goes without where it has no room.
            Some(sign(change.clone(), step))
                .filter(|e| e.body.len() <= moose_core::community::MAX_ENTRY_BYTES)
                .unwrap_or_else(|| sign(change, None))
        };
        let closes = matches!(&plain, Change::SetCommunity(_));
        let closed = closes && c.join_policy != moose_core::community::JoinPolicy::Open;
        if carrying && (closed || c.clone().apply(&entry).is_err()) {
            // Another member's device carried it meanwhile.
            self.set_retried(false);
            self.set_races(0);
            return self.submit_next();
        }
        if renews && !self.names.names_key_stands(c, &entry) {
            return self.submit_next();
        }
        self.submit(entry, String::new());
        *self.submitted_mut() = Some(Asked {
            change: plain,
            made,
            of,
        });
    }

    pub(crate) fn entries(&mut self, e: pb::Entries) {
        self.set_fetching_entries(false);
        let held = self.replay.log.len();
        for entry in &e.entries {
            let _ = self.take_entry(entry);
            if self.history.wrong_community() {
                return;
            }
        }
        let behind = match (&self.replay.community, &e.head) {
            (Some(c), Some(head)) => c.head_sequence < head.sequence,
            (None, Some(_)) => true,
            _ => false,
        };
        // Asked on only from further on: entries that don't bring the log on
        // would come again just so.
        if behind && self.replay.log.len() > held {
            return self.fetch_entries();
        }
        // Fetched again once the groups have their names.
        if behind && self.layout.pending().is_some() {
            return;
        }
        if let Some(side) = self.take_pending_side()
            && self.give_way(side)
        {
            return;
        }
        if self.give_back_from(e.head.as_ref()) {
            return;
        }
        self.tell_restored();
        self.caught_up();
        self.load_if_answered();
        self.fetched_for_catch_up();
    }

    /// Notes what this device sent, now stored as message `id`: sent again if
    /// a failover drops it.
    pub(crate) fn note_sent(&mut self, channel: Id, id: u64, text: &Queued) {
        self.note_sent_at(channel, id, text, self.out.clock.now);
    }

    /// The same, taken by a server at `taken_at`.
    pub(crate) fn note_sent_at(&mut self, channel: Id, id: u64, text: &Queued, taken_at: u64) {
        let (hub, space) = (self.hub_name().to_owned(), self.hub_space());
        let since = self.stay_since().unwrap_or(0);
        let noted = |t: &SentText| (t.channel, t.id, t.since) == (channel, id, since);
        if self.messages.sent.iter().any(noted) {
            return;
        }
        if self.messages.sent.len() >= SENT_KEPT
            && let Some(before) = self.messages.sent.pop_front()
        {
            self.sent_long_before(&before);
        }
        let mut text = text.clone();
        if text.deletes.is_empty() {
            // The hub's says so, or it was given back.
            (text.edit, text.edited_in) = (None, 0);
        }
        self.messages.sent.push_back(SentText {
            hub,
            space,
            since,
            id,
            channel,
            text,
            taken_at,
            earlier: Vec::new(),
            unread: false,
        });
    }

    /// The log reaches the server's head: list this device if the log
    /// doesn't yet, publish key packages, bring every channel in step, and
    /// submit what is queued.
    pub(crate) fn caught_up(&mut self) {
        let me = self.identity();
        let Some(c) = &self.replay.community else {
            return;
        };
        let unnamed = c.names_key_id.is_none() && c.acts_as_owner(&me);
        let is_member = c.is_member(&me);
        let head = c.head_sequence;
        let was = self.member();
        self.set_member(is_member);
        if self.member() && !was {
            // An app that starts from before this joins anew, without what is
            // written here from now on.
            self.keep(Keep::State);
        }
        if !self.member() {
            self.clear_unanswered();
            self.changes_mut().retain(|asked| asked.made.is_none());
            return self.all_outside_ended();
        }
        self.session.set_removed(false);
        self.groups.start_openings(head);
        self.carry_lost_branch();
        self.looks_for_given();
        self.settling_starts();
        // The join or founding is done; a later sign-in only signs in. A
        // founding goes on to what the log lacks of its setup, judged on
        // the whole log, so waits for a fetch under way.
        let founding = matches!(
            self.session.intent(),
            Intent::Found { .. } | Intent::Start { .. }
        );
        if !(founding && self.fetching_entries()) {
            let intent = self.session.replace_intent(Intent::SignIn);
            let missing = self.setup_missing(&intent);
            self.changes_mut()
                .extend(missing.into_iter().map(Asked::from));
        }
        if self.signed_in() {
            self.publish_report_key();
        }
        self.fetch_reports(false);
        if self.signed_in() && std::mem::take(&mut self.messages.posts_wait_for_log) {
            self.ask_posts();
        }
        self.names_caught_up(unnamed);
        if self.signed_in() && self.presence.ask_who_is_online() {
            self.request(Pending::Presence, Request::GetPresence(pb::GetPresence {}));
            self.request(Pending::Voice, Request::GetVoice(pb::GetVoice {}));
        }
        let listed = self.log_lists_this_device();
        if self.log_needs_document() && !self.queued_identity_update() {
            // Only devices the log lists can read channels, and a change
            // another device made (a new or removed device) reaches this
            // log from whichever of the identity's devices connects.
            let document = self.keys.document.clone();
            let asked = Asked::from(Change::UpdateIdentity(pb::UpdateIdentity {
                document: Some(document),
            }));
            self.changes_mut().push_front(asked);
        } else {
            self.publish_once_listed();
        }
        self.settle_unanswered();
        self.submit_next();
        self.give_up_unreadable();
        // An unlisted device is refused every channel until its entry lands.
        if listed {
            for id in self.text_channel_ids() {
                self.sync_channel(id);
            }
            self.sync_calls();
            self.attest_if_due();
        } else {
            self.calls_unlisted();
        }
    }

    /// A member was taken out, who may have been the one that spoiled groups:
    /// one that waits to be replaced is now.
    fn rounds_forgotten(&mut self) {
        let now = self.out.clock.now_ms;
        for s in self.groups.slots.values_mut() {
            if std::mem::take(&mut s.rounds).waits() {
                s.turn_at = Some(now);
            }
        }
    }

    /// Applies one entry from the server: the next in sequence is replayed,
    /// a repeat is ignored, and a gap is filled by fetching.
    /// Returns the channels whose readers it changed.
    pub(crate) fn take_entry(&mut self, entry: &Signed) -> Vec<Id> {
        // Set aside until the groups' names come, then fetched again.
        if self.layout.pending().is_some() {
            return Vec::new();
        }
        let sequence = self.replay.log.len() as u64;
        // Its signature is checked once, by the replay below, which drops
        // a forged entry; a forged later sequence costs only a fetch.
        let Some(decoded) = decode_entry(entry) else {
            return Vec::new();
        };
        let next = decoded.sequence;
        if next <= sequence && !self.log_differs() && self.other_log(entry) {
            self.found_to_differ();
        }
        if self.log_differs() {
            self.parted_goes_on(entry);
        }
        if next < sequence {
            return Vec::new();
        }
        if next > sequence {
            self.fetch_entries();
            return Vec::new();
        }
        let opened = self.judge_opening(entry, &decoded);
        let blind = self.members_in_no_channel(&decoded);
        let passed_over = self.passed_over(&decoded);
        let applied = match &mut self.replay.community {
            None => match Community::found(entry) {
                Ok((c, _)) if self.session.wrong_root(&c.root_hash) => {
                    self.history.mark_wrong_community();
                    self.out.tell(Event::AdmissionRefused {
                        message: WRONG_COMMUNITY.into(),
                    });
                    return Vec::new();
                }
                found => found.map(|(c, _)| {
                    self.replay.community = Some(c);
                    LogEffect::AccessChanged
                }),
            },
            Some(c) => c.apply(entry).map(|a| a.effect),
        };
        let effect = match applied {
            Ok(effect) => effect,
            // Not tied to its author (no valid key, or its signature
            // fails): dropped, as a made-up entry stops no one.
            Err(_) if moose_core::community::open_entry(entry).is_err() => return Vec::new(),
            Err(e) => {
                // One on top of another log, which is told of by itself.
                if !self.log_differs() {
                    self.refused_entry(e);
                }
                return Vec::new();
            }
        };
        self.replay.log.push(entry.clone());
        if matches!(decoded.change, Some(Change::Kick(_) | Change::Ban(_))) {
            self.rounds_forgotten();
        }
        let settled = self.openings_after(&decoded, &effect, opened);
        self.telling_after(&blind);
        self.statuses_after(&decoded);
        if !decoded.identity_commitment.is_empty()
            && let Ok(author) = PublicKey::from_bytes(&decoded.author)
        {
            self.bound_now(&author);
        }
        let slots: Vec<Id> = self.groups.slots.keys().copied().collect();
        for slot in slots {
            self.moved_on(slot);
        }
        self.learn_names_keys();
        self.replay.log_moved = true;
        self.offer_logged_document(&decoded);
        if let LogEffect::IdentityRotated { old, new } = &effect {
            self.renamed(*old, *new);
        }
        if let LogEffect::IdentityRotated { old, new } = &effect
            && *old != self.identity()
        {
            self.out.tell(Event::MemberKeysChanged {
                old: *old,
                new: *new,
            });
        }
        if let LogEffect::IdentityRotated { old, .. } = &effect
            && *old == self.identity()
            && let Some(Change::RotateIdentity(pb::RotateIdentity {
                statement: Some(statement),
                ..
            })) = decoded.change.clone()
        {
            self.out.tell(Event::KeysChanged { statement });
        }
        if let LogEffect::MessageDeleted {
            channel,
            message_id,
        } = &effect
            && let Ok(id) = <[u8; 8]>::try_from(message_id.as_slice())
        {
            let (channel, id) = (*channel, u64::from_be_bytes(id));
            // A thread's root takes its replies with it.
            let (elsewhere, deleted) = self.named_elsewhere(channel, id);
            self.drop_edits(channel, |t| match t.edits() {
                // By the number another hub gave, that may be another message.
                Some((_, of)) if elsewhere.contains(&t.send_id) => Some(of) == deleted,
                edits => {
                    edits.is_some_and(|(of, _)| of == id) || t.thread.is_some_and(|t| t.id == id)
                }
            });
            self.own_one_goes(channel, id);
            // Nor does the hub of a failover get it again.
            let there = self.log_stay();
            self.messages.sent.retain(|t| {
                t.channel != channel
                    || t.stay() != there
                    || (t.id != id
                        && taken_over::target(&t.text.content) != Some(id)
                        && t.text.thread.is_none_or(|t| t.id != id))
            });
            self.deletion_landed(channel, id);
            if let Some(ch) = self.groups.channels.get_mut(&channel) {
                ch.groups.missing_done_with(id);
            }
            self.out.tell(Event::MessageDeleted { channel, id });
        }
        if let Some(Change::LostBranch(carried)) = &decoded.change {
            let c = self.replay.community.as_ref();
            let left_out = |e: &Signed| c.is_some_and(|c| c.left_out(e));
            let there = carried.entries.iter().filter(|e| !left_out(e));
            let there: Vec<Signed> = there.cloned().collect();
            self.lost_were_carried(&there, &passed_over);
        }
        if let (Some(change), Ok(by)) = (&decoded.change, PublicKey::from_bytes(&decoded.author)) {
            self.settles_what_was_left(change, &by);
        }
        if let LogEffect::HubMoved(_) = &effect
            && let Some(hub) = self.moved_away()
        {
            self.out.tell(Event::Moved {
                domain: hub.domain.to_string(),
                space: hub.space,
            });
        }
        let c = self.replay.community.as_ref().expect("applied above");
        let was_waiting = self.replay.tracker.waiting();
        let mut changed = self.replay.tracker.observe(c, &effect, &|_| None);
        if !self.replay.tracker.waiting() {
            let change = self.layout.update(c, &self.replay.tracker, &changed);
            if self.shared() {
                if was_waiting && sequence > 0 {
                    // Started part way: the groups found here are named
                    // as the server named them, and what this entry
                    // changed is the starting state, not a change.
                    self.name_groups(sequence);
                } else {
                    self.groups_changed(&change, sequence);
                    for name in &change.changed {
                        changed.extend(self.slot_channels(*name));
                    }
                    changed.sort_unstable();
                    changed.dedup();
                }
            }
        }
        self.out.tell(Event::CommunityChanged);
        // What waited there goes on.
        changed.extend(settled);
        changed
    }

    /// After one entry: becoming a member starts everything; otherwise the
    /// channels whose readers changed follow, and queued changes go on.
    pub(crate) fn after_entry(&mut self, changed: Vec<Id>) {
        let me = self.identity();
        let member = self
            .replay
            .community
            .as_ref()
            .is_some_and(|c| c.is_member(&me));
        if !self.member() && member {
            return self.caught_up();
        }
        if self.member() && !member {
            return self.no_longer_member();
        }
        self.give_up_unreadable();
        for channel in changed {
            self.sync_channel(channel);
        }
        let head = self.log_head();
        let came = |e: &Early| e.tried.sequence < e.logged && e.logged <= head;
        let slots = self.groups.slots.iter();
        let due = slots.filter(|(_, s)| s.group.is_none() && s.early.values().any(came));
        for slot in due.map(|(&id, _)| id).collect::<Vec<_>>() {
            self.sync_slot(slot);
        }
        self.appended_for_catch_up();
        self.tell_contested();
        self.tell_restored();
        // Who may be in a call may have changed.
        self.sync_calls();
        self.submit_next();
        self.plan_names_key();
        // Who moderates may have changed.
        self.update_trust();
    }

    /// Whether the log is to be fetched before the text `send_id`, which the
    /// server refused in `channel`, is given back: once for each.
    pub(crate) fn asks_the_log(&mut self, channel: Id, send_id: &[u8]) -> bool {
        let fetching = self.fetching_entries();
        if !self.reads_texts(channel) {
            return false;
        }
        let text = matches!(
            self.outbox.queues.get(&channel).and_then(|q| q.front()),
            Some(Outgoing::Text(_))
        );
        let ch = self.messages.channels.entry(channel).or_default();
        let first = ch.refused.as_deref() != Some(send_id);
        if text && first {
            ch.refused = Some(send_id.to_vec());
        }
        text && (first || fetching)
    }

    /// Whether something waits because the log doesn't list this device: the
    /// person is told, once, after [`UNLISTED_MS`].
    pub(crate) fn look_unlisted(&mut self) {
        let waits = |o: &Outgoing| match o {
            Outgoing::Text(t) => Some(t.queued_at.saturating_mul(1_000)),
            _ => None,
        };
        let waiting = |(id, queue): (&Id, &VecDeque<Outgoing>)| {
            let first = queue.iter().filter_map(waits).min()?;
            self.reads_texts(*id).then_some(first)
        };
        let first = self.outbox.queues.iter().filter_map(waiting).min();
        match first.filter(|_| self.member() && !self.log_lists_this_device()) {
            None => self.session.forget_unlisted(),
            // Its own document may be on its way.
            Some(first) => {
                let at = first.saturating_add(UNLISTED_MS);
                let soonest = self.out.clock.now_ms + NAMES_RETRY_MAX_MS;
                self.session.unlisted_told_at(at.max(soonest));
            }
        }
    }

    /// Gives up what waits to be sent in a channel that was deleted, or closed
    /// to this member: nothing would send it any more, or say so. One with the
    /// server now is for its answer to settle. A device the log doesn't list
    /// for now, as after another one changed the account's document, keeps
    /// what waits: it goes once the log has this device again. Nor while the
    /// log is still being fetched, which may open the channel again.
    pub(crate) fn give_up_unreadable(&mut self) {
        if self.fetching_entries() {
            return;
        }
        let waits = |(id, queue): (&Id, &VecDeque<Outgoing>)| (!queue.is_empty()).then_some(*id);
        let waiting: Vec<Id> = self.outbox.queues.iter().filter_map(waits).collect();
        for channel in waiting {
            if self.reads_texts(channel) {
                continue;
            }
            let from = usize::from(self.with_server(channel));
            let queue = self.outbox.queues.get_mut(&channel).expect("listed");
            let from = from.min(queue.len());
            for item in queue.split_off(from) {
                if let Outgoing::Text(text) = item {
                    self.give_up_text(channel, &text, UNREADABLE);
                }
            }
        }
        self.look_unlisted();
    }

    pub(crate) fn no_longer_member(&mut self) {
        // Kicked, banned or left: nothing more is sent here.
        self.set_member(false);
        self.session.set_removed(true);
        self.restores_no_more();
        self.clear_changes();
        self.clear_unanswered();
        self.all_outside_ended();
        let mut written = Vec::new();
        for (&id, queue) in &mut self.outbox.queues {
            for item in queue.drain(..) {
                if let Outgoing::Text(text) = item
                    && text.relay.is_none()
                {
                    written.push((id, text));
                }
            }
        }
        for (id, text) in written {
            self.unsent(id, &text, REMOVED);
        }
        self.tell_restored();
        self.fail(None, REMOVED);
    }

    fn refused_entry(&mut self, e: EntryError) {
        self.fail(
            None,
            format!("The server sent a change that doesn't follow the community's rules ({e})."),
        );
    }

    // -- Group names ------------------------------------------------------------

    /// Takes in what one entry changed in the groups: a channel that left a
    /// group (moved, or deleted) is no longer carried there, its keys kept
    /// for the group it moves to; a group with no channel left is dropped.
    /// Commits made before a channel moved may not be read yet, as after
    /// time away: its keys at the epochs they start are handed on too
    /// ([`Engine::hand_on_left`]), unless this device reads it no more.
    fn groups_changed(&mut self, change: &AssignmentChange, sequence: u64) {
        for &name in &change.started {
            self.groups.slots.entry(name).or_default().started_at = Some(sequence);
        }
        let me = self.device.device_key();
        let readers = &self.replay.tracker.readers;
        let reads = |c: Id| {
            let of = readers.get(&c);
            of.is_some_and(|r| r.devices.contains_key(&me))
        };
        let slots: Vec<Id> = self.groups.slots.keys().copied().collect();
        for slot in slots {
            let channels = self.slot_channels(slot);
            let s = self.groups.slots.get_mut(&slot).expect("listed");
            for group in [s.group.as_mut(), s.previous.as_mut()]
                .into_iter()
                .flatten()
            {
                for channel in group.channels() {
                    if channels.contains(&channel) {
                        continue;
                    }
                    let keys = group.leave(channel, sequence).unwrap_or_default();
                    let ch = self.groups.channels.entry(channel).or_default();
                    ch.kept_keys.extend(keys);
                    self.messages.channels.entry(channel).or_default().ready = false;
                }
                // One this device reads no more is followed no further.
                let leaving: Vec<Id> = group.leaving().map(|l| l.channel).collect();
                for channel in leaving.into_iter().filter(|&c| !reads(c)) {
                    group.uncarry(channel);
                }
            }
        }
        for name in &change.ended {
            if let Some(s) = self.groups.slots.remove(name) {
                for group in [s.group, s.previous].into_iter().flatten() {
                    // Its state stays in the store, unused: nothing reads
                    // a group whose name holds no channel.
                    if let Err(e) = group.delete(&self.device) {
                        self.fail(
                            None,
                            format!("An ended encryption group couldn't be removed ({e})."),
                        );
                    }
                }
            }
        }
    }

    /// The tracker started working out readers at the entry at `sequence`,
    /// part way through the log, so the groups it worked out there carry
    /// names of its own: they are renamed by the names saved at that entry,
    /// else by the server's.
    fn name_groups(&mut self, sequence: u64) {
        self.layout.start(sequence);
        self.ask_names();
    }

    pub(crate) fn group_names_pending(&self) -> bool {
        self.layout.pending().is_some()
    }

    /// Returns whether the person is to be told ([`Layout::refused`]).
    #[must_use = "the person may have to be told"]
    pub(crate) fn group_names_refused(&mut self) -> bool {
        self.layout.refused(self.out.clock.now_ms)
    }

    pub(crate) fn ask_names(&mut self) {
        if !self.signed_in() {
            return;
        }
        if let Some(at) = self.layout.pending() {
            self.request(Pending::Groups, Request::GetGroups(pb::GetGroups { at }));
        }
    }

    /// The server's names for the groups standing where the tracker
    /// started: taken only if they name exactly this device's own groups.
    pub(crate) fn named(&mut self, groups: pb::Groups) {
        match self.layout.accept(groups) {
            Ok(true) => {}
            Ok(false) => return,
            Err(_) => return self.fail(
                None,
                "This server named the channels' encryption groups wrongly, so nothing more is read here. Reconnect later, or ask the server's owner.",
            ),
        }
        // Entries after the one named were set aside; they come again.
        self.fetch_entries();
        for channel in self.text_channel_ids() {
            self.sync_channel(channel);
        }
    }

    /// The server shares groups by readers (or stopped): every group held
    /// was formed under the other mode. Each is left, its keys kept for the
    /// groups of the new mode, and the log is replayed to assign them.
    pub(crate) fn switch_mode(&mut self, shared: bool) -> Result<(), ClientError> {
        let mode = if shared {
            GroupMode::Shared
        } else {
            GroupMode::PerChannel
        };
        for (_, s) in std::mem::take(&mut self.groups.slots) {
            for group in [s.group, s.previous].into_iter().flatten() {
                Self::keep_keys(&mut self.groups.channels, &group);
                group.delete(&self.device)?;
                self.keep(Keep::Now);
            }
        }
        for ch in self.messages.channels.values_mut() {
            ch.ready = false;
        }
        let log = std::mem::take(&mut self.replay.log);
        let events = self.out.events_waiting();
        self.replay.community = None;
        self.names.reset_names_keys_named();
        self.replay.tracker = ReaderTracker::with_history();
        self.layout.reset(mode);
        self.groups.replay_openings();
        for entry in &log {
            let _ = self.take_entry(entry);
        }
        let me = self.identity();
        self.groups
            .replayed_openings(self.replay.community.as_ref(), &me);
        self.out.forget_events_after(events);
        Ok(())
    }
}
