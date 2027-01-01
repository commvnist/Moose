//! What arrives by itself: events, messages and the keys they carry.

use crate::messages::pins;
use crate::*;

impl Engine {
    // -- Events ---------------------------------------------------------------

    pub(crate) fn event(&mut self, event: Option<pb::event::Event>) {
        use pb::event::Event as E;
        match event {
            Some(E::Superseded(side)) => {
                self.give_way(side);
            }
            Some(E::LostBranch(side)) => {
                self.offered_lost_branch(side);
                if !self.fetching_entries() && self.member() {
                    self.carry_lost_branch();
                    self.submit_next();
                }
            }
            // While fetching, the fetch brings it, but for one in the place of
            // an entry this log holds: only what follows that is fetched.
            Some(E::EntryAppended(entry)) if self.fetching_entries() => {
                let held = self.replay.log.len() as u64;
                if decode_entry(&entry).is_some_and(|e| e.sequence < held) {
                    let _ = self.take_entry(&entry);
                }
            }
            Some(E::EntryAppended(entry)) => {
                let changed = self.take_entry(&entry);
                self.after_entry(changed);
            }
            Some(E::GroupBehind(b)) => {
                // Readers changed, or a device that had no key packages of use
                // published some: ask for every missing device again.
                self.unclaimable.clear();
                if self.replay.community.as_ref().map(|c| c.head_sequence) < Some(b.head_sequence) {
                    self.fetch_entries();
                }
                let slot = self.named_slot(b.group, b.channel);
                if let Some(slot) = slot {
                    self.moved_on(slot);
                }
                // A notice that only names a device to add ranks no one.
                let most = self
                    .replay
                    .community
                    .as_ref()
                    .map_or(0, |c| c.channels.len());
                let room = self.groups.slots.len() < most + MAX_UNKNOWN_CHANNELS;
                if let Some(slot) = slot
                    .filter(|_| !b.ranked.is_empty())
                    .filter(|slot| room || self.groups.slots.contains_key(slot))
                {
                    let ranked = b
                        .ranked
                        .iter()
                        .filter_map(|k| PublicKey::from_bytes(k).ok())
                        .collect();
                    self.groups.slots.entry(slot).or_default().ranked =
                        Some((b.head_sequence, ranked));
                }
                self.sync_group(b.group, b.channel);
            }
            Some(E::ToAddAnew(a)) => self.asked_to_add_anew(&a),
            Some(E::CallKeys(from)) => self.call_keys_came(from),
            Some(E::Commit(c)) => {
                if let Some(slot) = self.named_slot(c.group, c.channel) {
                    self.moved_on(slot);
                }
                self.sync_group(c.group, c.channel);
            }
            Some(E::Presence(p)) => {
                if let Ok(who) = PublicKey::from_bytes(&p.identity) {
                    let changed = self.presence.online_changes(who, p.online);
                    if changed {
                        if p.online {
                            self.somebody_may_add_anew();
                        }
                        self.online_changed();
                        self.out.tell(Event::CommunityChanged);
                    }
                }
            }
            Some(E::VoiceChanged(v)) => {
                self.calls.voice_changed(v, true, self.clock_ms());
                self.out.tell(Event::CommunityChanged);
            }
            Some(E::Message(m)) => {
                self.session
                    .server_clock_mut()
                    .heard(m.server_time, self.out.clock.now);
                let channel = m.channel;
                self.arrived(m, true);
                self.messages.ask_late(channel, &mut self.out);
            }
            Some(E::InboxChanged(_)) => self.out.tell(Event::InboxChanged),
            Some(E::StatusChanged(s)) => {
                if let Some(row) = s.row {
                    self.status_changed(row);
                }
            }
            Some(E::AccountActivity(a)) => {
                self.out.tell(Event::AccountActivity { active: a.active });
            }
            Some(E::ReportsChanged(_)) => self.fetch_reports(true),
            Some(E::WebhookPostsWaiting(_)) => self.ask_posts(),
            Some(E::RenewRights(_)) => self.asked_to_renew_rights(),
            Some(E::IdentityUpdated(document)) => {
                let own = moose_core::identity::verify_document(&document)
                    .is_ok_and(|d| d.identity_key == self.keys.identity.public());
                if own {
                    self.out.tell(Event::OwnDocument { document });
                }
            }
            Some(E::Attestation(a)) => {
                if let (Ok(signer), Some(signed)) =
                    (PublicKey::from_bytes(&a.signer), a.attestation)
                {
                    self.heard_attestation(signer, &signed);
                }
            }
            _ => {}
        }
    }

    // -- Messages -------------------------------------------------------------

    /// Whether anything is kept of `channel`: of each the log has, and of a
    /// few it may be about to bring.
    fn has_room_for(&self, channel: Id) -> bool {
        let known = |id: &Id| {
            self.replay
                .community
                .as_ref()
                .is_some_and(|c| c.channels.contains_key(id))
        };
        let kept = |id: &Id| {
            self.messages.channels.contains_key(id)
                || self.groups.channels.contains_key(id)
                || self.outbox.has_queue(*id)
        };
        let unknown: BTreeSet<Id> = self
            .messages
            .channels
            .keys()
            .chain(self.groups.channels.keys())
            .copied()
            .chain(self.outbox.channels())
            .filter(|id| !known(id))
            .collect();
        kept(&channel) || known(&channel) || unknown.len() < MAX_UNKNOWN_CHANNELS
    }

    /// Opens a message as it arrives. One the group can't open yet waits
    /// for the group to catch up, once (`wait`), and on while another look
    /// at the group's commits is due; after that it is dropped.
    pub(super) fn arrived(&mut self, m: pb::StoredMessage, wait: bool) {
        let channel = m.channel;
        if !self.has_room_for(channel) {
            return;
        }
        let slot = self.slot_of(channel);
        let newest = slot.map_or(0, |s| self.slot_newest(s));
        let may_read_history = self.reads_history(channel);
        // A group that doesn't carry the channel yet (it moved in, and the
        // group's commit after the move hasn't come) opens nothing of it.
        // Nor does one of this device's own that the server hasn't ordered:
        // at its epoch others still seal in the group it is to replace.
        let standing = slot.and_then(|s| self.groups.slots.get(&s));
        let again = standing.is_some_and(|s| s.again);
        let may_fork = slot.is_some_and(|s| self.stood_before_a_failover(s));
        let stay = self.stay_since().unwrap_or(0);
        let me = self.identity();
        let group = standing
            .filter(|s| !s.unordered)
            .and_then(|s| s.group.as_ref())
            .and_then(|g| Some((g, g.channel_epoch(channel)?)));
        let ch = self.messages.channels.entry(channel).or_default();
        ch.written_at = ch.written_at.max(written_at(&m));
        if ch.seen.contains(&m.id) {
            return;
        }
        let Some((group, now_epoch)) = group else {
            keep_early(&mut ch.early, m);
            return self.sync_channel(channel);
        };
        let mut unopened = apart::Unopened::of(group, &m);
        if let Some(text) = &mut unopened {
            text.key = self.groups.told.find(channel, text);
        }
        let opened = match group.open_live(&m.envelope, newest) {
            Ok(opened) => Ok(opened),
            // Sealed at an epoch this device's group hasn't reached, or
            // under a log head it hasn't replayed: wait for the group.
            Err(EncryptionError::BehindLog) => Err(true),
            Err(EncryptionError::NoEpochKey(e)) if e > now_epoch => Err(true),
            // Sealed while the group went on without this device: shown with
            // history once another member's keyring brings the key. A control
            // message is shown to nobody, so nothing is missed.
            Err(EncryptionError::NoEpochKey(e))
                if (may_read_history || m.control) && e < now_epoch =>
            {
                if m.control {
                    ch.seen.insert(m.id);
                    return;
                }
                self.groups
                    .channels
                    .entry(channel)
                    .or_default()
                    .groups
                    .missing_note(m.id, e, false);
                if let Some(text) = unopened {
                    self.groups
                        .channels
                        .entry(channel)
                        .or_default()
                        .groups
                        .stays_unopened(m.id, text, true);
                    self.open_with_told(channel);
                }
                return self.ask_keyring(channel, false, None, BTreeSet::new());
            }
            // Another group may stand at this step here: its commits tell.
            Err(EncryptionError::BadMessage) if may_fork && m.epoch == now_epoch => Err(true),
            // The same, with a key from a keyring that may be a wrong one.
            Err(EncryptionError::BadMessage)
                if may_read_history
                    && !m.control
                    && m.epoch < now_epoch
                    && may_lack_key(group, channel, &m) =>
            {
                let from = group.vouchers(channel, m.epoch);
                self.groups
                    .channels
                    .entry(channel)
                    .or_default()
                    .groups
                    .missing_note(m.id, m.epoch, true);
                if let Some(text) = unopened {
                    self.groups
                        .channels
                        .entry(channel)
                        .or_default()
                        .groups
                        .stays_unopened(m.id, text, true);
                    self.open_with_told(channel);
                }
                return self.ask_keyring(channel, false, Some(m.epoch), from);
            }
            // The server accepted it at the group's epoch then; a commit
            // ordered after it has since moved this device on. Whoever is
            // gone sends nothing new.
            Err(EncryptionError::StaleEpoch(_)) => match group.open(&m.envelope) {
                Ok(o)
                    if self.replay.community.as_ref().is_some_and(|c| {
                        c.is_member(&o.identity)
                            && c.sender_known(&o.identity, &o.device, m.server_time)
                    }) =>
                {
                    Ok(o)
                }
                // Unless they wrote it before they went, and this device
                // was behind as it came: the server's history shows that.
                Ok(o)
                    if !m.control
                        && o.channel == channel
                        && sent_by_member(self.replay.community.as_ref(), &o, m.server_time) =>
                {
                    ch.late.insert(m.id);
                    return;
                }
                _ => Err(false),
            },
            Err(_) => Err(false),
        }
        // Sealed in another channel of the same group: the server moved it.
        .and_then(|opened| {
            if opened.channel == channel {
                Ok(opened)
            } else {
                Err(false)
            }
        });
        match opened {
            Ok(opened) => {
                ch.seen.insert(m.id);
                if m.control {
                    self.groups
                        .channels
                        .entry(channel)
                        .or_default()
                        .groups
                        .stays_row_came(m.id);
                }
                self.divergence
                    .read_unsettled(&m, Some(&opened), &me, &self.replay.log);
                if m.deletion && ch.deletions_caught_up {
                    ch.heard_deletions = ch.heard_deletions.max(Some(m.id));
                }
                if !first_opening(
                    ch,
                    &mut self.messages.opened_recent,
                    channel,
                    opened.body_id,
                    FirstOpening::of(&opened, m.id, stay),
                ) {
                    return;
                }
                self.offer_carried_names_keys(channel, &CarriedNamesKeys::of(&opened));
                let written = names::behind::Written {
                    server_time: m.server_time,
                    head: opened.gossip.as_ref(),
                };
                let (plain, sealed) = (&opened.profile, &opened.sealed_profile);
                self.offer_profile(&opened.identity, plain, sealed, &written);
                if opened.identity != self.identity() {
                    self.token_key_heard(opened.token_key);
                    if let Some(slot) = slot {
                        self.heard_beside(slot, opened.identity);
                    }
                }
                // A control message may come from a reader who may not
                // send, so it carries keys only, never text; keyring
                // contents travel only as control messages.
                if let Some(gossip) = opened.gossip.clone() {
                    self.heard(channel, m.id, opened.device, gossip, m.server_time);
                }
                if m.control {
                    self.control_content(channel, m.id, m.server_time, opened, newest);
                } else if self.is_gone(&m, &opened) {
                    // Deleted before the server that has it now took over.
                    self.delete_gone(&m, &opened);
                } else if let Some(mut message) = self.opened_content(&m, &opened, false) {
                    if message.sender == self.identity() && message.counts_for_slow_mode(&m) {
                        self.sent_at(channel, m.server_time);
                    }
                    message.held = self.automod_hold_post(
                        &message.sender,
                        channel,
                        &message.title,
                        &message.text,
                    );
                    self.seen_from(&message.sender);
                    self.out.tell(Event::Message(Box::new(message)));
                }
            }
            Err(true) if wait => {
                keep_early(&mut ch.early, m);
                self.sync_channel(channel);
            }
            // It came while the commits fetched last were on their way.
            Err(true) if again => keep_early(&mut ch.early, m),
            Err(_) => {
                ch.deletions_caught_up &= !m.deletion;
                // Somebody may tell the key it is marked with, and the history has
                // it where there is no more room for it.
                let keeps = match unopened {
                    Some(text) => self
                        .groups
                        .channels
                        .entry(channel)
                        .or_default()
                        .groups
                        .stays_unopened(m.id, text, may_read_history),
                    None => false,
                };
                if keeps {
                    let now = self.now_in(channel);
                    self.groups
                        .channels
                        .entry(channel)
                        .or_default()
                        .groups
                        .stays_ask_soon(now);
                    self.open_with_told(channel);
                } else {
                    ch.seen.insert(m.id);
                }
                self.fail(Some(channel), UNOPENED);
            }
        }
    }

    /// A control message as it arrives: a request for entries, or their
    /// delivery (head gossip), or a keyring request or answer.
    fn control_content(
        &mut self,
        channel: Id,
        id: u64,
        server_time: u64,
        opened: Opened,
        newest: u64,
    ) {
        match opened.content.kind.clone() {
            Some(pb::content::Kind::EntriesRequest(r)) => {
                self.entries_requested(channel, opened.device, &r);
            }
            Some(pb::content::Kind::EntriesDelivery(d)) => self.entries_delivered(opened.device, d),
            Some(pb::content::Kind::Measurements(m)) => {
                self.presence
                    .measured
                    .take(opened.device, &m, server_time, self.out.clock.now);
            }
            Some(kind @ (pb::content::Kind::KeysTold(_) | pb::content::Kind::KeysWanted(_))) => {
                let by = (opened.device, opened.identity, opened.epoch);
                self.keys_said(channel, (id, server_time), by, &kind);
            }
            _ => self.keyring_content(channel, id, &opened, newest, true),
        }
    }

    /// A keyring request from another device, which this device answers
    /// if it may, claiming it first so one reader answers (a request asked
    /// again, also a few more: [`Device::answers_claimed_request`]), or the
    /// answer to one of this device's own requests. It came `just_now`, or
    /// was read with the messages before.
    pub(super) fn keyring_content(
        &mut self,
        channel: Id,
        id: u64,
        opened: &Opened,
        newest: u64,
        just_now: bool,
    ) {
        let readers = self.current_readers(channel);
        let mine = self.keys.device.public();
        let let_in = self.gets_no_keys(channel, &opened.identity);
        let asks_names = match &opened.content.kind {
            Some(pb::content::Kind::KeyringRequest(r)) => r.for_names && opened.device != mine,
            _ => false,
        };
        let answerable = |r: &Readers| r.history.contains(&opened.identity);
        if asks_names
            && readers.as_ref().is_some_and(answerable)
            && self.leaves_names_ask(&CarriedNamesKeys::of(opened), just_now)
        {
            return;
        }
        let group = self
            .slot_of(channel)
            .and_then(|slot| self.groups.slots.get_mut(&slot))
            .and_then(|s| s.group.as_mut());
        let kept = self.groups.channels.entry(channel).or_default();
        let (Some(group), Some(readers)) = (group, readers) else {
            return;
        };
        if let Some(pb::content::Kind::KeyringDelivery(d)) = &opened.content.kind {
            kept.groups.late_answers_answered(d, &opened.identity);
        }
        match &opened.content.kind {
            Some(pb::content::Kind::KeyringRequest(_))
                if opened.device != mine && !let_in && !kept.groups.keyring_claimed(id) =>
            {
                // Not entitled, behind the log, or named as a member whose
                // keys failed: another reader answers, or the requester
                // asks again later.
                if let Ok(answer) = self.device.answer_keyring(group, opened, &readers, newest) {
                    kept.groups.claim_keyring(id);
                    let unclaimed = self.device.answers_claimed_request(opened, &readers);
                    let reading = |m: &&PublicKey| readers.history.contains(*m);
                    let among = readers.devices.values().filter(reading).count();
                    kept.groups.late_answers_keep(id, opened, among);
                    let (asker, now) = (opened.identity, self.out.clock.now_ms);
                    if asker != self.keys.identity.public()
                        && let Err(at) = self.groups.answered.count(asker, channel, now)
                    {
                        return kept.groups.late_answers_put_off(id, at);
                    }
                    self.request(
                        Pending::KeyringClaim {
                            channel,
                            message: id,
                            asker,
                            answer: Box::new(answer),
                            unclaimed,
                        },
                        Request::ClaimKeyringRequest(pb::ClaimKeyringRequest {
                            channel,
                            message_id: id,
                        }),
                    );
                }
            }
            Some(pb::content::Kind::KeyringDelivery(d)) if d.device_key == mine.to_vec() => {
                // One addressed to this device that can't be used brought no
                // key: others take whoever sent it to have answered. An
                // answer to a request forgotten says nothing of anybody.
                let Some(i) = kept.groups.keyring_position(d) else {
                    return;
                };
                let newest_request = i + 1 == kept.groups.keyring_len();
                let taken = self
                    .device
                    .accept_keyring_page(
                        group,
                        kept.groups.keyring_at(i).expect("seen above"),
                        opened,
                        &readers,
                    )
                    .unwrap_or_default();
                kept.groups.missing_answered(
                    opened.identity,
                    newest_request,
                    &taken,
                    group,
                    channel,
                );
                if taken.added == 0 {
                    // Whoever answered lacks what was asked for.
                    if newest_request {
                        self.ask_keyring(channel, false, None, BTreeSet::new());
                    }
                } else {
                    self.keys_came(channel);
                }
            }
            _ => {}
        }
    }

    /// Older messages of `channel` may open now, by keys its group took in; a
    /// later page of keys, if any is still missing or wrong, is asked for
    /// from there.
    pub(super) fn keys_came(&mut self, channel: Id) {
        let slot = self
            .slot_of(channel)
            .and_then(|slot| self.groups.slots.get(&slot));
        let Some(group) = slot.and_then(|s| s.group.as_ref()) else {
            return;
        };
        let opens = self
            .groups
            .channels
            .get(&channel)
            .map_or_else(Vec::new, |ch| ch.groups.missing_may_open(group, channel));
        for ids in opens.chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec());
        }
        self.divergence.unsettled_keys_came(channel);
        self.ask_newest(channel);
        // Pin lists and deletions sealed before this device's keys open now
        // too.
        pins::ask_pins(&mut self.out, channel, 0, 1);
        self.ask_deletions(channel);
    }
}
