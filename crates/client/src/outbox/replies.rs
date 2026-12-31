//! What the server answers to the requests of sending, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn outbox_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::TokensOverdue(asked), _) => self.tokens_unanswered(asked),
            (
                Pending::Send {
                    channel,
                    slot,
                    hash,
                    paid,
                    repeat,
                    names_key,
                    send_id,
                    ..
                },
                Reply::MessageAccepted(a),
            ) => {
                let sealed = !paid.is_empty();
                let s = self.groups.slots.entry(slot).or_default();
                (s.busy, s.left, s.moving) = (false, 0, 0);
                if self.answered_before(channel, &send_id) {
                    self.sync_slot(slot);
                    return Ok(());
                }
                self.news();
                self.moved_on(slot);
                self.session
                    .server_clock
                    .heard(a.server_time, self.out.clock.now);
                if sealed
                    && let Some(Outgoing::Text(text)) =
                        self.outbox.queues.get(&channel).and_then(|q| q.front())
                {
                    let send_id = text.send_id;
                    self.sealed_accepted(&send_id);
                }
                // Slow mode counts what the server knows this member sent:
                // texts, which go signed in where it is on, and deletions.
                if self.outbox.queues.get(&channel).is_some_and(
                    |q| matches!(q.front(), Some(Outgoing::Text(t)) if t.deletes.is_empty() || !sealed),
                ) {
                    self.sent_at(channel, a.server_time);
                }
                let queue = self.outbox.queues.entry(channel).or_default();
                let sent = queue.pop_front();
                if let Some(Outgoing::Control(content)) = &sent {
                    self.said(channel, content, (a.id, a.server_time));
                }
                if let Some(id) = names_key {
                    self.told_names_key(slot, id);
                }
                // One named since that was sealed is still to be told.
                self.tell_in(slot);
                if let Some(Outgoing::Text(text)) = &sent {
                    self.done_with(channel, text);
                    self.wrote(channel, text);
                    for file in text.files() {
                        self.secret_done(&file.blob);
                    }
                    if !a.deleted.contains(&a.id) {
                        self.name_in_deletion(channel, text, a.id, sealed, !repeat);
                    }
                }
                let ch = self.messages.channels.entry(channel).or_default();
                if let Some(Outgoing::Pins(content)) = &sent
                    && ch.seen.insert(a.id)
                    && let Some(pb::content::Kind::Pins(list)) = &content.kind
                {
                    let me = self.keys.identity.public();
                    self.pins_seen(channel, a.id, me, list);
                }
                if let Some(Outgoing::Text(queued)) = &sent
                    && let Some(&(id, _)) = queued.deletes.first()
                {
                    let left = queued.deletes.iter().any(|(id, _)| !a.deleted.contains(id));
                    if left {
                        self.events.push(Event::DeletionKept { channel, id });
                    }
                    let deletes = queued.deletes.clone();
                    self.forget_sent(channel, &deletes[0].1);
                    let me = self.identity();
                    for &(id, of) in deletes.iter().filter(|(id, _)| a.deleted.contains(id)) {
                        self.heard_deletion(channel, a.id, (id, of), &me);
                    }
                    self.own_deleted(channel, |id| deletes.iter().any(|(of, _)| *of == id));
                }
                if let Some(Outgoing::Text(queued)) = &sent
                    && queued.deletes.is_empty()
                    && self.messages.channels[&channel].seen.contains(&a.id)
                {
                    let reference = self.reference_of(queued);
                    self.events.push(Event::Stored { channel, reference });
                }
                // Stored by an earlier try, whose answer didn't arrive, and
                // deleted since: never sent again, and shown no more.
                let deleted = a.deleted.contains(&a.id);
                if let Some(Outgoing::Text(queued)) = &sent
                    && !deleted
                {
                    self.note_sent(channel, a.id, queued);
                    if repeat {
                        self.was_there(channel, a.id, queued);
                    }
                }
                let ch = self.messages.channels.entry(channel).or_default();
                if let Some(Outgoing::Text(queued)) = sent
                    && !ch.seen.contains(&a.id)
                {
                    // Shown from here only where this try is what's
                    // stored: an earlier one has another envelope, and
                    // perhaps other uploads of the same files.
                    if !repeat || deleted {
                        ch.seen.insert(a.id);
                    }
                    if repeat && !deleted {
                        ch.late.insert(a.id);
                        self.ask_late(channel);
                    } else if let Some(shown) = rich::shown(&queued.content) {
                        let at = Sent {
                            channel,
                            id: a.id,
                            sender: self.keys.identity.public(),
                            device: self.keys.device.public(),
                            sent_at: self.out.clock.now,
                            server_time: a.server_time,
                            disappears_after: queued.stays(self.out.clock.now).unwrap_or(0),
                            nonce: queued.send_id.to_vec(),
                            hash,
                        };
                        let mut message = Message::new(at, shown, false);
                        message.server_knows = !sealed;
                        if matches!(message.kind, rich::Kind::Text) {
                            message.profile_key = self.session.profile_key.clone();
                            message.thread = queued.thread();
                            message.title = queued.title().to_owned();
                            if let Some(pb::content::Kind::Text(t)) = &queued.content.kind {
                                let me = self.identity();
                                message.webhook =
                                    self.webhook_shown(channel, &me, t, a.server_time);
                                message.webhook_gone =
                                    t.webhook.is_some() && message.webhook.is_none();
                                message.command.clone_from(&t.command);
                                message.first_sent_at = t.first_sent_at;
                            }
                        }
                        self.seen_from(&message.sender);
                        self.events.push(Event::Message(Box::new(message)));
                    }
                    if deleted {
                        // Shown first, so the app's copy waiting to be sent
                        // goes with it.
                        self.events
                            .push(Event::MessageDeleted { channel, id: a.id });
                    }
                    if queued.relay.is_some() {
                        self.relayed_one();
                    }
                }
                self.sync_slot(slot);
            }
            (Pending::Tokens, Reply::SendTokens(t)) => self.tokens_came(t),
            (Pending::Upload { handle, .. }, Reply::UploadReady(u)) => {
                self.uploaded(&u.blob, u.attach_secret.clone());
                self.events.push(Event::UploadReady {
                    handle,
                    blob: u.blob,
                    token: u.token,
                    attach_secret: u.attach_secret,
                });
            }
            (Pending::RemoveUpload, Reply::Ok(_)) => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn outbox_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            Pending::TokensOverdue(asked) => self.tokens_unanswered(asked),
            Pending::Upload { handle, sealed } => {
                if !sealed.is_some_and(|upload| self.sealed_upload_refused(*upload, code)) {
                    self.events.push(Event::UploadRefused {
                        handle,
                        message: e.message,
                    });
                }
            }
            // The sweep deletes it either way.
            Pending::RemoveUpload => {}
            Pending::Tokens => self.tokens_refused(code),
            Pending::Send { channel, slot, .. } if self.slowed(&pending, &e) => {
                let s = self.groups.slots.entry(slot).or_default();
                (s.busy, s.left) = (false, 0);
                self.held_by_slow_mode(channel, e.slow_mode_seconds.into());
                let queue = self.outbox.queues.entry(channel).or_default();
                if let Some(Outgoing::Text(text)) = queue.pop_front() {
                    self.give_back_slowed(channel, &text, e.message);
                }
                self.sync_slot(slot);
            }
            Pending::Send {
                channel,
                slot,
                paid,
                repeat,
                send_id,
                ..
            } => {
                if self.answered_before(channel, &send_id) {
                    self.idle(slot);
                    return Ok(());
                }
                if let Some(content) = self.take_telling(channel) {
                    // Made anew for each try.
                    let moving = matches!(code, ErrorCode::SpaceMoving | ErrorCode::SpaceMoved);
                    let behind = matches!(code, ErrorCode::StaleEpoch | ErrorCode::GroupBehind);
                    self.unsaid(channel, &content, moving || behind);
                    self.groups.slots.entry(slot).or_default().busy = false;
                    match () {
                        () if behind => self.refused_as_behind(slot),
                        () if moving => self.offer_later(slot),
                        () => self.sync_slot(slot),
                    }
                    return Ok(());
                }
                // This try isn't stored; one before it may be.
                if let Some(Outgoing::Text(text)) = self
                    .outbox
                    .queues
                    .get_mut(&channel)
                    .and_then(|q| q.front_mut())
                {
                    text.tried = repeat;
                }
                // Tokens that went stale, or a message the server takes
                // only signed in: the text stays queued and goes again.
                let deletion = matches!(
                    self.outbox.queues.get(&channel).and_then(|q| q.front()),
                    Some(Outgoing::Text(t)) if !t.deletes.is_empty()
                );
                let again = !paid.is_empty()
                    && if deletion {
                        self.sealed_deletion_refused(channel, code)
                    } else {
                        self.sealed_refused(channel, &paid, code)
                    };
                let s = self.groups.slots.entry(slot).or_default();
                s.busy = false;
                if again || matches!(code, ErrorCode::StaleEpoch | ErrorCode::GroupBehind) {
                    // It would go again, but where to?
                    self.give_up_unreadable();
                }
                let front = self.outbox.queues.get(&channel).and_then(|q| q.front());
                let keys = matches!(front, Some(Outgoing::Control(_)));
                let refused = !again && code == ErrorCode::NotPermitted;
                let unlisted = !self.log_lists_this_device() && self.reads_texts(channel);
                let asks = refused && !unlisted && self.asks_the_log(channel, &send_id);
                let s = self.groups.slots.entry(slot).or_default();
                match code {
                    _ if again => {
                        s.again = true;
                        self.sync_slot(slot);
                    }
                    // The group moved or must follow the log first; the
                    // text stays queued and is sealed again.
                    ErrorCode::StaleEpoch | ErrorCode::GroupBehind => {
                        self.refused_as_behind(slot);
                    }
                    // Still on its way here.
                    ErrorCode::SpaceMoving => self.offer_later(slot),
                    // Somebody waits for these keys, or to be given them.
                    ErrorCode::Internal | ErrorCode::Unavailable if keys && s.left < KEYS_TRIES => {
                        s.left += 1;
                        s.turn_at = Some(self.out.clock.now_ms + MOVING_RETRY_MS);
                        self.idle(slot);
                    }
                    ErrorCode::SpaceMoved if s.left < LEFT_TRIES => {
                        s.left += 1;
                        self.offer_later(slot);
                    }
                    // Refused for this device alone, which the log doesn't
                    // list for now: it goes once the log does.
                    ErrorCode::NotPermitted if unlisted => {
                        self.idle(slot);
                        self.look_unlisted();
                    }
                    // The log may say why, and not have come yet: it decides
                    // whether the text waits or is given back.
                    ErrorCode::NotPermitted if asks => {
                        self.idle(slot);
                        self.fetch_entries();
                    }
                    _ => {
                        s.left = 0;
                        let queue = self.outbox.queues.entry(channel).or_default();
                        match queue.front() {
                            Some(Outgoing::Text(t))
                                if code == ErrorCode::NotFound && !t.deletes.is_empty() =>
                            {
                                if let Some(Outgoing::Text(text)) = queue.pop_front() {
                                    self.nothing_deleted(channel, &text);
                                }
                            }
                            Some(Outgoing::Text(_)) => {
                                if let Some(Outgoing::Text(text)) = queue.pop_front() {
                                    self.give_up_text(channel, &text, e.message);
                                    if e.files_missing
                                        && let Some(Event::Failed {
                                            unsent: Some(unsent),
                                            ..
                                        }) = self.events.last_mut()
                                    {
                                        unsent.files_missing = true;
                                    }
                                    if let Some(&(id, _)) = text.deletes.first()
                                        && refuses_for_good(code)
                                    {
                                        self.stays_undeleted(channel, id);
                                    }
                                    if text.relay.is_some() {
                                        self.relayed_one();
                                    }
                                }
                            }
                            Some(Outgoing::Pins(_)) => {
                                queue.pop_front();
                                self.fail(Some(channel), e.message);
                            }
                            // A refused keyring message is dropped, as
                            // before: the texts behind it still go.
                            Some(Outgoing::Control(content)) => {
                                let content = content.clone();
                                queue.pop_front();
                                self.unsaid(channel, &content, false);
                            }
                            Some(Outgoing::NamesKey) => {
                                queue.pop_front();
                                self.names_key_untold(slot);
                            }
                            None => {}
                        }
                        self.sync_slot(slot);
                    }
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
