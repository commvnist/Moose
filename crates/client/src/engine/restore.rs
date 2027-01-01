//! Saving the engine's state and loading it again.

use crate::*;

impl Engine {
    /// This engine's state, to restore with [`Engine::restore`] after a
    /// reload: the device's keys, the log, the MLS store and each
    /// channel's group and queued texts. It holds the device's secrets, so
    /// the caller keeps it encrypted at rest and sends it nowhere.
    pub fn snapshot(&self) -> Vec<u8> {
        let (member_profiles, behind_keys) = self.names.saved_behind();
        let channel_ids: BTreeSet<Id> = self
            .groups
            .channels
            .keys()
            .chain(self.outbox.queues.keys())
            .chain(self.messages.channels.keys())
            .copied()
            .collect();
        let groups = channel_ids
            .into_iter()
            .filter_map(|channel| {
                let keys = self.groups.channels.get(&channel);
                let queue = self.outbox.queues.get(&channel);
                let waited = self.waited_ms(channel) / 1000;
                let kept = keys.map_or(&[][..], |k| k.kept_keys.as_slice());
                if queue.is_none_or(|q| q.is_empty()) && kept.is_empty() && waited == 0 {
                    return None;
                }
                let (epoch_keys, more_keys) = saved_keys(kept);
                let queued = queue
                    .into_iter()
                    .flatten()
                    .filter_map(|o| match o {
                        Outgoing::Text(text) => Some(text.saved()),
                        // A pin change still queued isn't kept across a
                        // restart: the moderator makes it again.
                        Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
                    })
                    .collect();
                Some(pb::ChannelGroup {
                    channel,
                    epoch_keys,
                    more_keys,
                    keys_checked: true,
                    // Keyring messages aren't kept: a restored device asks again.
                    queued,
                    inherited: keys.is_some_and(|k| k.inherited),
                    left_out: keys.is_some_and(|k| k.left_out),
                    waited_seconds: waited,
                    ..Default::default()
                })
            })
            .collect();
        let channel_stays = self.stays_saved();
        let replay_from = restore::replay_stays_from(self.replay_from(), &channel_stays);
        // A restored engine starts working out readers at `replay_from`,
        // and takes these names for the groups it finds there; where that is
        // 0, at the entry that first let this device read.
        let names_at = if replay_from > 0 {
            replay_from
        } else {
            self.replay.tracker.reads_from(&self.device.device_key())
        };
        let names = if self.shared() {
            self.layout.snapshot(names_at)
        } else {
            Vec::new()
        };
        let mut state = pb::ClientState {
            identity_seed: self.keys.identity.to_seed().to_vec(),
            device_seed: self.keys.device.to_seed().to_vec(),
            document: Some(self.keys.document.clone()),
            certificate: Some(self.keys.certificate.clone()),
            log: self.replay.log.clone(),
            store: self
                .device
                .export_store()
                .into_iter()
                .map(|(key, value)| pb::StoreEntry { key, value })
                .collect(),
            groups,
            pinned_root: self
                .session
                .pinned_root()
                .map(|r| r.to_vec())
                .unwrap_or_default(),
            member_profiles,
            behind_keys,
            // Never a replica's: a reload follows the hub again.
            space: self
                .session
                .reading()
                .map_or(self.space(), |(_, space)| *space),
            replay_from,
            shared_groups: self.shared(),
            names_at: if names.is_empty() { 0 } else { names_at },
            names,
            measurements: self.presence.measured.saved(),
            deletions_kept: !self.messages.deletions_missed,
            deletions_whole: true,
            introduced: self.presence.statuses.introduced(),
            statuses_seen: self.presence.statuses.statuses_seen(),
            unanswered: self.out.requests.unanswered_saved(self.member()),
            changes_landed: self.out.requests.changes_landed_saved(),
            groups_noted: self.noted_saved(),
            channel_stays,
            sent: self
                .messages
                .sent
                .iter()
                .map(|t| pb::SentText {
                    hub: t.hub.clone(),
                    space: t.space,
                    id: t.id,
                    channel: t.channel,
                    text: Some(t.text.saved()),
                    taken_at: t.taken_at,
                    since: Some(t.since),
                    earlier: { t.earlier.iter() }
                        .map(|(edited_in, words)| pb::EarlierWords {
                            edited_in: *edited_in,
                            words: Some(words.clone()),
                        })
                        .collect(),
                    unread: t.unread,
                })
                .collect(),
            ..Default::default()
        };
        let community = self.replay.community.as_ref();
        self.names.save(community, &mut state);
        self.groups.save(&mut state);
        self.history.save(&mut state);
        self.save_unsettled(&mut state);
        self.messages.save(&mut state);
        self.outbox.save(
            &mut state,
            self.session.server_clock().at(self.out.clock.now),
        );
        state.encode_to_vec()
    }

    /// The oldest log sequence a commit or welcome this device may yet
    /// judge can name: the head of each group it holds (a commit never winds
    /// a group back), or 0 if it reads a channel it holds no group for (a
    /// welcome there may name any head since it was listed) or holds no
    /// group at all.
    pub(super) fn replay_from(&self) -> u64 {
        let device = self.device.device_key();
        let text = |channel: &Id| {
            self.replay
                .community
                .as_ref()
                .and_then(|c| c.channels.get(channel))
                .is_some_and(|ch| ch.kind == moose_core::community::ChannelKind::Text)
        };
        // Voice channels hold no group (their calls' groups aren't kept).
        let groupless = self.replay.tracker.readers.iter().any(|(channel, r)| {
            text(channel)
                && r.devices.contains_key(&device)
                && !self
                    .slot_of(*channel)
                    .and_then(|slot| self.groups.slots.get(&slot))
                    .and_then(|s| s.group.as_ref())
                    .is_some_and(|g| g.channels().contains(channel))
        });
        if groupless {
            return 0;
        }
        self.groups
            .slots
            .values()
            .flat_map(|s| [s.group.as_ref(), s.previous.as_ref()])
            .flatten()
            .map(|g| g.head().map_or(0, |h| h.sequence))
            .min()
            .unwrap_or(0)
    }

    /// An engine from a [`Engine::snapshot`], for `server_name`, to sign
    /// in again on a new connection. It signs in only; a snapshot saved
    /// before this device was a member restores as a non-member.
    pub fn restore(state: &[u8], server_name: &str) -> Result<Self, ClientError> {
        let mut state = pb::ClientState::decode(state).map_err(|_| ClientError::Malformed)?;
        let plan = restore::RestorePlan::prepare(&state);
        let unsettled = pb::ClientState {
            unsettled: state.unsettled.take(),
            times_read_anew: state.times_read_anew,
            stay_since: state.stay_since,
            deleted_lately: std::mem::take(&mut state.deleted_lately),
            sent_before: std::mem::take(&mut state.sent_before),
            ..Default::default()
        };
        let outbox = outbox::Outbox::restored(&state);
        let groups = groups::Groups::restored(&state);
        let history = history::History::restored(&state);
        let seed = |bytes: &[u8]| -> Result<SigningKey, ClientError> {
            let seed: [u8; 32] = bytes.try_into().map_err(|_| ClientError::Malformed)?;
            Ok(SigningKey::from_seed(&seed))
        };
        let keys = Keys {
            identity: seed(&state.identity_seed)?,
            device: seed(&state.device_seed)?,
            document: state.document.clone().ok_or(ClientError::Malformed)?,
            certificate: state.certificate.clone().ok_or(ClientError::Malformed)?,
        };
        let mut engine = Self::new(keys, server_name, Intent::SignIn)?;
        // Older snapshots saved the group heads as the replay limit, even
        // when a saved channel key still needed readers from before them.
        engine.replay.tracker = ReaderTracker::with_history().waiting_for(
            engine.identity(),
            engine.device.device_key(),
            plan.replay_from,
        );
        engine.session.set_space(state.space);
        if let Some(group_names) = plan.naming.shared() {
            engine.layout = Layout::restored(group_names);
        }
        // Load the state that take_entry consults before replaying the log.
        if !state.pinned_root.is_empty() {
            let root = state
                .pinned_root
                .clone()
                .try_into()
                .map_err(|_| ClientError::Malformed)?;
            engine.pin_root(root);
        }
        engine
            .names
            .restore_waiting(&state.names_keys, &state.names_keys_from);
        engine
            .names
            .restore_behind(&state.member_profiles, &state.behind_keys);
        engine.device.import_store(
            std::mem::take(&mut state.store)
                .into_iter()
                .map(|e| (e.key, e.value))
                .collect(),
        );
        engine
            .presence
            .statuses
            .restore_introduced(state.introduced);
        engine.groups = groups;
        engine.history = history;
        engine.groups.replay_openings();
        for entry in &state.log {
            let _ = engine.take_entry(entry);
        }
        let me = engine.identity();
        engine
            .groups
            .replayed_openings(engine.replay.community.as_ref(), &me);
        // Restore the remaining state against the replayed community.
        engine.set_fetching_entries(false);
        engine
            .presence
            .statuses
            .statuses_were_seen(engine.replay.community.as_ref(), &state.statuses_seen);
        engine
            .out
            .requests
            .restore_unanswered(std::mem::take(&mut state.unanswered));
        engine
            .out
            .requests
            .restore_changes_landed(std::mem::take(&mut state.changes_landed));
        engine.presence.measured =
            presence::Measured::restore(std::mem::take(&mut state.measurements), 0);
        engine.messages.sent = std::mem::take(&mut state.sent)
            .into_iter()
            .filter_map(|t| {
                let text = t.text?;
                let send_id = text.send_id.clone().try_into().ok()?;
                Some(SentText {
                    hub: t.hub,
                    space: t.space,
                    since: t.since.unwrap_or(taken_over::UNNAMED),
                    id: t.id,
                    channel: t.channel,
                    text: Queued::restored(text, send_id),
                    taken_at: t.taken_at,
                    earlier: { t.earlier.into_iter() }
                        .filter_map(|e| Some((e.edited_in, e.words?)))
                        .collect(),
                    unread: t.unread,
                })
            })
            .collect();
        engine.clear_pending_requests();
        engine.messages.deletions_missed = !(state.deletions_kept && state.deletions_whole);
        let me = engine.identity();
        engine.set_member(
            engine
                .replay
                .community
                .as_ref()
                .is_some_and(|c| c.is_member(&me)),
        );
        engine.restore_names_saved(
            state.names_lacked_since_ms,
            state.names_key_telling.as_ref(),
            &state.names_key_told,
        );
        engine.groups.restore_saved(&state, &mut engine.device);
        engine.restore_noted(&state.groups_noted);
        engine.restore_stays(&state.channel_stays);
        // A channel the state lists starts from what was saved of it, not
        // from what the replay above did to it; the others keep that.
        for g in &state.groups {
            engine.messages.channels.remove(&g.channel);
            engine.outbox.queues.remove(&g.channel);
        }
        engine.messages.restore_saved(&state);
        for g in &state.groups {
            engine.messages.channels.entry(g.channel).or_default();
        }
        let shown: Vec<Id> = engine.messages.channels.keys().copied().collect();
        for channel in shown {
            engine.groups.channels.entry(channel).or_default();
        }
        engine.out.drop_events();
        let mut outbox = outbox;
        for (channel, queue) in std::mem::take(&mut engine.outbox.queues) {
            outbox.queues.entry(channel).or_insert(queue);
        }
        // What the replay above left for the app to keep goes on, and the
        // handles count on.
        outbox.queued.append(&mut engine.outbox.queued);
        outbox.uploads = engine.outbox.uploads;
        engine.outbox = outbox;
        engine.restore_unsettled(unsettled);
        Ok(engine)
    }

    /// What the app sets once, as it starts an engine, and no snapshot holds,
    /// goes on as `before` had it.
    pub(crate) fn keep_what_the_app_set(&mut self, before: &mut Self) {
        self.session
            .set_profile_key(before.session.take_profile_key());
        self.keep_app_set_names(before);
        let relays = before.relays_posts();
        self.set_relays(relays);
        self.open_channel = before.open_channel;
        self.outbox.goes_on_as(&mut before.outbox);
        self.history.goes_on_as(&before.history);
        self.presence_goes_on_as(before);
    }
}
