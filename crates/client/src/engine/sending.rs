//! What the person writes: queued, sent, deleted and given back.

use crate::*;

impl Engine {
    /// The texts queued, and those done with, since the last call, for the
    /// app to save beside the state it saved last and give in this order to
    /// [`Engine::queue_again`] after a restart. A [`Engine::snapshot`] made
    /// since holds them itself.
    pub fn take_queued(&mut self) -> Vec<Vec<u8>> {
        self.queued
            .drain(..)
            .map(|text| text.encode_to_vec())
            .collect()
    }

    /// Queues a text of [`Engine::take_queued`], in the place of what the
    /// restored state holds of it, or drops one done with since. One queued
    /// may have been sent: the server stores it once.
    pub fn queue_again(&mut self, text: &[u8]) -> Result<(), ClientError> {
        let saved = pb::QueuedSince::decode(text).map_err(|_| ClientError::Malformed)?;
        let text = saved.text.ok_or(ClientError::Malformed)?;
        let send_id = text
            .send_id
            .as_slice()
            .try_into()
            .map_err(|_| ClientError::Malformed)?;
        let outbox = self.outbox.queues.entry(saved.channel).or_default();
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == send_id);
        if saved.done {
            outbox.retain(|o| !held(o));
            return Ok(());
        }
        let text = Outgoing::Text(Queued::restored(text, send_id));
        if let Some(before) = outbox.iter_mut().find(|o| held(o)) {
            *before = text;
        } else if !self.messages.sent.iter().any(|t| t.text.send_id == send_id) {
            outbox.push_back(text);
        }
        Ok(())
    }

    /// Queues a text of [`Engine::take_queued`] that another engine of this
    /// device had still to send as it ended, unless this one has it too, and
    /// sends it where it can. Answers whether it waits here now: not where
    /// this one sent it already. As after a restart, it goes as it was to
    /// go, and the server stores it once where it had been sent.
    pub fn take_over(&mut self, text: &[u8], now_ms: u64) -> Result<bool, ClientError> {
        self.set_time(now_ms);
        let saved = pb::QueuedSince::decode(text).map_err(|_| ClientError::Malformed)?;
        let text = saved.text.ok_or(ClientError::Malformed)?;
        let send_id: [u8; 16] = text
            .send_id
            .as_slice()
            .try_into()
            .map_err(|_| ClientError::Malformed)?;
        if saved.done || self.messages.sent.iter().any(|t| t.text.send_id == send_id) {
            return Ok(false);
        }
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == send_id);
        if self
            .outbox
            .queues
            .values()
            .any(|queue| queue.iter().any(held))
        {
            return Ok(true);
        }
        let text = Queued::restored(text, send_id);
        self.keep_queued(saved.channel, text.saved());
        self.outbox
            .queues
            .entry(saved.channel)
            .or_default()
            .push_back(Outgoing::Text(text));
        // It may be for a channel closed or deleted since.
        if self.signed_in() && self.member() {
            self.give_up_unreadable();
        }
        self.send_waiting(saved.channel);
        self.pump();
        Ok(true)
    }

    /// Drops the text of `send_id` if one still waits to be sent: it was
    /// removed, or had arrived, where this state doesn't know it. Answers
    /// what [`Engine::take_queued`] would have the app keep of that.
    pub fn forget_queued(&mut self, send_id: &[u8; 16]) -> Option<Vec<u8>> {
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == *send_id);
        let channel = self.outbox.queues.iter_mut().find_map(|(id, queue)| {
            let before = queue.len();
            queue.retain(|o| !held(o));
            (queue.len() < before).then_some(*id)
        })?;
        Some(no_longer_queued(channel, send_id).encode_to_vec())
    }

    /// Queues `text` for `channel`; it is sealed and sent once the
    /// channel's group is in step with the log. A channel that isn't a
    /// text channel this identity may view in the log as replayed so far
    /// (any channel, before the log loads) gets [`Event::Failed`] at once
    /// instead.
    pub fn send_text(&mut self, channel: Id, text: &str, now_ms: u64) {
        self.send_message(channel, text, vec![], now_ms);
    }

    /// As [`Engine::send_text`], with files uploaded for the channel
    /// ([`Engine::create_upload`]); the text may be empty when there are
    /// files.
    pub fn send_message(
        &mut self,
        channel: Id,
        text: &str,
        attachments: Vec<pb::Attachment>,
        now_ms: u64,
    ) {
        self.send_placed(channel, None, "", text, attachments, now_ms);
    }

    /// As [`Engine::send_message`], placed: in the thread `thread` roots
    /// (a top-level message of the channel, by its id and hash as its
    /// [`Message`] gave them), or, at the top level of a forum channel, as
    /// a post titled `title` (1 to [`MAX_TITLE`] characters, which a
    /// forum post needs and nothing else may have). Answers as
    /// [`Engine::send_content`].
    pub fn send_placed(
        &mut self,
        channel: Id,
        thread: Option<ThreadRef>,
        title: &str,
        text: &str,
        attachments: Vec<pb::Attachment>,
        now_ms: u64,
    ) -> [u8; 16] {
        self.send_content(
            channel,
            pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    body: text.to_owned(),
                    attachments,
                    title: title.to_owned(),
                    ..Default::default()
                })),
            },
            thread,
            now_ms,
        )
    }

    /// As [`Engine::send_placed`], for any person's message: a text with
    /// a reply, custom emoji or link previews (titled by its `title`), a
    /// reaction or an edit. `thread` places a text, and is sealed in it;
    /// for a reaction or edit it is the thread of the message named, so
    /// that thread's pages carry it (the server, which can't tell, counts
    /// it as a reply there). One that may not be sent gets
    /// [`Event::Failed`] at once, saying why. Answers the
    /// [`Message::reference`] it has once sent, by which it is told from
    /// another with the same words.
    pub fn send_content(
        &mut self,
        channel: Id,
        content: pb::Content,
        thread: Option<ThreadRef>,
        now_ms: u64,
    ) -> [u8; 16] {
        let sending = Sending {
            thread,
            ..Sending::new(content)
        };
        self.send(channel, sending, now_ms)
    }

    /// As [`Engine::send_content`], for the first try of a message whose
    /// later ones [`Engine::send_again`] makes: `send_id` is 16 random
    /// bytes of its own.
    pub fn send_as(
        &mut self,
        channel: Id,
        content: pb::Content,
        thread: Option<ThreadRef>,
        send_id: [u8; 16],
        now_ms: u64,
    ) -> [u8; 16] {
        let sending = Sending {
            thread,
            send_id: Some(send_id),
            ..Sending::new(content)
        };
        self.send(channel, sending, now_ms)
    }

    /// Sends the same message once more, by the `send_id` it had
    /// ([`Unsent::send_id`]): the server stores it once, also where an
    /// earlier try reached it and the answer didn't come back. It goes
    /// signed in, since this engine may not know how that try went.
    pub fn send_again(
        &mut self,
        channel: Id,
        content: pb::Content,
        thread: Option<ThreadRef>,
        send_id: [u8; 16],
        now_ms: u64,
    ) -> [u8; 16] {
        let sending = Sending {
            thread,
            send_id: Some(send_id),
            again: true,
            ..Sending::new(content)
        };
        self.send(channel, sending, now_ms)
    }

    /// [`Engine::send_content`], with everything that may be said of a
    /// message.
    pub fn send(&mut self, channel: Id, sending: Sending, now_ms: u64) -> [u8; 16] {
        self.set_time(now_ms);
        self.news();
        let mut queued = Queued::placed(sending.content, sending.thread);
        if let Some(send_id) = sending.send_id {
            queued.send_id = send_id;
        }
        queued.tried = sending.again;
        queued.signed = sending.again;
        queued.lasting = match (&queued.content.kind, sending.lasting) {
            (_, Some(lasting)) => Lasting {
                after: timer::counted(lasting.after),
                ..lasting
            },
            (Some(pb::content::Kind::Text(_)), None) => self.text_lasting(),
            _ => Lasting::default(),
        };
        let thread = queued.thread;
        if let Some(pb::content::Kind::Text(t)) = &mut queued.content.kind {
            t.thread = thread.map_or(0, |t| t.id);
            t.thread_hash = thread.map_or_else(Vec::new, |t| t.hash.to_vec());
            t.title = t.title.trim().to_owned();
        }
        let reference = self.reference_of(&queued);
        // Still on its way: that try goes on.
        if self.is_queued(&queued.send_id) {
            return reference;
        }
        let problem = self.content_problem(channel, &queued.content, thread.is_some());
        match problem {
            Some(why) => self.give_up_text(channel, &queued, why),
            None => self.queue_text(channel, queued),
        }
        reference
    }

    /// How long a text written here now stays.
    fn text_lasting(&self) -> Lasting {
        Lasting::text(
            self.replay
                .community
                .as_ref()
                .map_or(0, |c| c.message_timer),
        )
    }

    /// Why `content` can't be sent in `channel` as it is made.
    fn content_problem(
        &self,
        channel: Id,
        content: &pb::Content,
        threaded: bool,
    ) -> Option<String> {
        if let Some(pb::content::Kind::Text(t)) = &content.kind {
            let forum_post = !threaded && self.is_forum(channel);
            if forum_post && (t.title.is_empty() || t.title.chars().count() > MAX_TITLE) {
                return Some(format!(
                    "Give the post a title of up to {MAX_TITLE} characters."
                ));
            }
            if !forum_post && !t.title.is_empty() {
                return Some("Only forum posts have titles.".into());
            }
            if t.attachments.len() > MAX_ATTACHMENTS {
                return Some("Send up to 10 files at once.".into());
            }
        }
        rich::check(content).err().map(Into::into)
    }

    /// The reference `queued` has as a message of this identity's.
    pub(crate) fn reference_of(&self, queued: &Queued) -> [u8; 16] {
        moose_e2ee::encryption::message_ref(&self.identity(), &queued.send_id)
    }

    /// The texts a person wrote here that their servers haven't taken yet,
    /// in the order they go, channel by channel: those of an earlier run
    /// too. Not a command, which is never shown.
    pub fn queued(&self) -> Vec<Unsent> {
        self.outbox
            .queues
            .iter()
            .flat_map(|(&channel, queue)| queue.iter().map(move |o| (channel, o)))
            .filter_map(|(channel, o)| match o {
                Outgoing::Text(text) => self.as_unsent(channel, text),
                Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
            })
            .collect()
    }

    /// Whether [`Engine::queued`] lists a text sent as `send_id`.
    pub(crate) fn is_queued(&self, send_id: &[u8; 16]) -> bool {
        self.outbox.queues.iter().any(|(&channel, queue)| {
            queue.iter().any(|o| match o {
                Outgoing::Text(text) if text.send_id == *send_id => {
                    self.as_unsent(channel, text).is_some()
                }
                _ => false,
            })
        })
    }

    /// `text` as the person wrote it; `None` for what they see no message
    /// of: a reaction, an edit, a command or a relayed webhook post. Nor of
    /// a call's note: it says what became of a call just now, and tried
    /// again later it could be taken for another's.
    fn as_unsent(&self, channel: Id, text: &Queued) -> Option<Unsent> {
        let Some(pb::content::Kind::Text(t)) = &text.content.kind else {
            return None;
        };
        let note = t.call != pb::CallNote::None as i32;
        (!note && t.command.is_none() && !text.is_post()).then(|| Unsent {
            channel,
            reference: self.reference_of(text),
            send_id: text.send_id,
            queued_at: text.queued_at,
            thread: text.thread(),
            text: t.clone(),
            disappears_after: text.lasting.after,
            wait: 0,
            attach_secrets: if text.secrets.is_empty() {
                self.secrets_of(&t.attachments)
            } else {
                text.secrets.clone()
            },
            files_missing: false,
        })
    }

    /// Whether `e` refuses a text that the person wrote for slow mode alone.
    /// It is given back with the time it says: up to hours, which nothing else
    /// of its group is to wait for.
    pub(crate) fn slowed(&self, pending: &Pending, e: &pb::Error) -> bool {
        let Pending::Send {
            channel, send_id, ..
        } = pending
        else {
            return false;
        };
        let front = self.outbox.queues.get(channel).and_then(|q| q.front());
        e.code == ErrorCode::RateLimited as i32
            && e.slow_mode_seconds > 0
            && matches!(front, Some(Outgoing::Text(t)) if t.deletes.is_empty())
            && !self.answered_before(*channel, send_id)
    }

    /// Gives back a text for `channel` that slow mode refused. A message
    /// keeps its files.
    pub(crate) fn give_back_slowed(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        let wait = self.slowmode_wait(channel, self.out.clock.now);
        let Some(unsent) = self.as_unsent(channel, text) else {
            return self.give_up_text(channel, text, why);
        };
        self.done_with(channel, text);
        self.keep_secrets(text.files(), &text.secrets);
        self.out.tell(Event::Failed {
            channel: Some(channel),
            message: why.into(),
            unsent: Some(Box::new(Unsent { wait, ..unsent })),
        });
    }

    /// The edits a person made here that their servers haven't taken yet, in
    /// the order they go, those of an earlier run too. Not a deletion, nor
    /// an edit of a message whose deletion waits behind it.
    pub fn edits_queued(&self) -> Vec<UnsentEdit> {
        self.outbox
            .queues
            .iter()
            .flat_map(|(&channel, queue)| queue.iter().map(move |o| (channel, o)))
            .filter_map(|(channel, o)| match o {
                Outgoing::Text(text) if self.deletion_waits(channel, text) => None,
                Outgoing::Text(text) => text.as_edit(channel),
                Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
            })
            .collect()
    }

    /// Sends `content`, which shows nothing, for what every sealed message
    /// carries (the names key): no device is woken for it.
    /// Returns its reference.
    pub fn send_quietly(&mut self, channel: Id, content: pb::Content, now_ms: u64) -> [u8; 16] {
        self.set_time(now_ms);
        let mut queued = Queued::new(content);
        queued.quiet = true;
        queued.lasting = self.text_lasting();
        let reference = self.reference_of(&queued);
        match rich::check(&queued.content) {
            Ok(()) => self.queue_text(channel, queued),
            Err(problem) => self.fail(Some(channel), problem),
        }
        reference
    }

    /// Deletes this member's own message for everyone: `named` holds the
    /// message's id and [`Message::reference`], then those of its edits,
    /// which the server can't tell belong to it. A sealed message tells
    /// every device, and the server deletes what is named as it stores that
    /// one. `thread` is the message's thread. Waits its turn in the
    /// channel's queue as a text does; answered by the deletion as an
    /// [`Event::Message`], or [`Event::DeletionRefused`]. `signing` is
    /// whether the server may learn by it that they are this member's.
    pub fn delete_message(
        &mut self,
        channel: Id,
        named: &[(u64, [u8; 16])],
        thread: Option<ThreadRef>,
        signing: Signing,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        let Some((target, reference)) = named.first() else {
            return;
        };
        self.news();
        let content = pb::Content {
            kind: Some(pb::content::Kind::Edit(pb::Edit {
                target: *target,
                body: rich::DELETED.into(),
                target_ref: reference.to_vec(),
                deleted: true,
                ..Default::default()
            })),
        };
        let mut queued = Queued::placed(content, thread);
        // The message itself, then the newest edits: an older one left over
        // names a message no app shows.
        let edits = &named[1..];
        let newest = edits.len().saturating_sub(MAX_DELETIONS - 1);
        queued.deletes = std::iter::once(named[0])
            .chain(edits[newest..].iter().copied())
            .collect();
        queued.signing = signing;
        queued.pay = Pay::first(signing);
        self.queue_text(channel, queued);
    }

    /// Whether `edit` edits a message whose deletion waits to be sent.
    fn deletion_waits(&self, channel: Id, edit: &Queued) -> bool {
        let Some(named) = edit.edits() else {
            return false;
        };
        self.outbox.queues.get(&channel).is_some_and(|q| {
            q.iter()
                .any(|o| matches!(o, Outgoing::Text(t) if t.deletes.first() == Some(&named)))
        })
    }

    /// Whether the oldest item queued in `channel` is with the server.
    pub(super) fn with_server(&self, channel: Id) -> bool {
        self.pending_requests()
            .any(|p| matches!(p, Pending::Send { channel: c, .. } if *c == channel))
    }

    /// This member deletes a message: its edits that never went out don't.
    /// One that did may be stored, so it stays before the deletion, which
    /// then names it too ([`Engine::name_in_deletion`]). Answers the newest,
    /// for the deletion to keep.
    fn drop_new_edits(&mut self, channel: Id, named: (Id, [u8; 16])) -> Option<UnsentEdit> {
        let outbox = self.outbox.queues.get(&channel);
        let newest = outbox.into_iter().flatten().rev().find_map(|o| match o {
            Outgoing::Text(t) if t.edits() == Some(named) => t.as_edit(channel),
            _ => None,
        });
        self.recall(channel, |t| t.edits() == Some(named));
        self.drop_queued(channel, |t| t.edits() == Some(named) && !t.tried);
        newest
    }

    /// Whether the text sent as `send_id` is no longer the oldest queued in
    /// `channel`: this answers a second try of it, and the text that is there
    /// now hasn't been sent.
    pub(crate) fn answered_before(&self, channel: Id, send_id: &[u8]) -> bool {
        let front = self.outbox.queues.get(&channel).and_then(|q| q.front());
        let same = matches!(front, Some(Outgoing::Text(t)) if t.send_id == send_id);
        !send_id.is_empty() && !same
    }

    /// Takes back the oldest item queued in `channel`, where `which` picks
    /// it and its request waits here to go out or to go again: it is sealed
    /// anew, or dropped, as things now stand. Answers whether it did; the
    /// slot is then to go on.
    fn recall(&mut self, channel: Id, which: impl Fn(&Queued) -> bool) -> bool {
        let front = self
            .outbox
            .queues
            .get(&channel)
            .and_then(|q| q.front())
            .is_some_and(|o| matches!(o, Outgoing::Text(t) if which(t)));
        if !front {
            return false;
        }
        let Some((not_before, pending, _)) = self.out.requests.take_queued_request(
            |p| matches!(p, Pending::Send { channel: c, .. } if *c == channel),
        ) else {
            return false;
        };
        let Pending::Send { slot, repeat, .. } = pending else {
            return false;
        };
        if not_before == 0 {
            // This try never left.
            if let Some(Outgoing::Text(front)) = self
                .outbox
                .queues
                .get_mut(&channel)
                .and_then(|q| q.front_mut())
            {
                front.tried = repeat;
            }
        }
        self.groups.slots.entry(slot).or_default().busy = false;
        true
    }

    /// Whether the oldest item queued in `channel` is an edit of a message
    /// deleted since. It says nothing then: it goes only to learn what
    /// became of an earlier try, whose id the deletion behind it names.
    fn taken_back(&self, channel: Id) -> bool {
        let front = self.outbox.queues.get(&channel).and_then(|q| q.front());
        matches!(front, Some(Outgoing::Text(t)) if self.says_nothing(channel, t))
    }

    /// Whether `text`, queued in `channel`, is an edit of a message deleted
    /// since.
    pub(crate) fn says_nothing(&self, channel: Id, text: &Queued) -> bool {
        text.content.kind.is_none() || self.deletion_waits(channel, text)
    }

    /// Whether the send `pending`, to go again, carries an edit's words
    /// though its message was deleted since: it doesn't, and what is queued
    /// goes on without it. Or whether it gives back an entry the catch-up
    /// no longer waits for.
    pub(crate) fn taken_back_since(&mut self, pending: &Pending) -> bool {
        if let Pending::Relay(entry) = pending {
            return !self.gives_back(entry);
        }
        let Pending::Send {
            channel,
            slot,
            emptied: false,
            ..
        } = pending
        else {
            return false;
        };
        let (channel, slot) = (*channel, *slot);
        if !self.taken_back(channel) {
            return false;
        }
        self.groups.slots.entry(slot).or_default().busy = false;
        self.sync_slot(slot);
        true
    }

    /// A message is gone, by its log or its sender: no edit of it that
    /// `named` picks goes out any more. One with the server now stays in
    /// the queue for its answer, saying nothing should it go again. Answers
    /// whether the server may keep one no deletion waiting here names.
    pub(super) fn drop_edits(&mut self, channel: Id, named: impl Fn(&Queued) -> bool) -> bool {
        let named = |t: &Queued| t.edits().is_some() && named(t);
        // Nor should a split that dropped one have it sent again.
        self.messages
            .sent
            .retain(|t| t.channel != channel || !named(&t.text));
        let recalled = self.recall(channel, named);
        let mut left = false;
        let sending = self.with_server(channel);
        let mut waited_for = BTreeSet::new();
        for o in self.outbox.queues.get(&channel).into_iter().flatten() {
            if let Outgoing::Text(t) = o
                && named(t)
                && t.tried
            {
                if self.deletion_waits(channel, t) {
                    waited_for.insert(t.send_id);
                } else {
                    left = true;
                }
            }
        }
        if sending
            && let Some(Outgoing::Text(t)) = self
                .outbox
                .queues
                .get_mut(&channel)
                .and_then(|q| q.front_mut())
            && named(t)
            && !waited_for.contains(&t.send_id)
        {
            t.content = pb::Content::default();
            let text = t.saved();
            self.keep_queued(channel, text);
        }
        self.drop_queued(channel, |t| named(t) && !waited_for.contains(&t.send_id));
        if recalled && let Some(slot) = self.slot_of(channel) {
            self.sync_slot(slot);
        }
        left
    }

    /// Drops the texts queued in `channel` that `which` picks, but for one
    /// with the server now, and has the app keep that they are gone.
    pub(crate) fn drop_queued(&mut self, channel: Id, which: impl Fn(&Queued) -> bool) {
        let mut first = self.with_server(channel);
        let Some(queue) = self.outbox.queues.get_mut(&channel) else {
            return;
        };
        let mut gone = Vec::new();
        queue.retain(|o| match o {
            _ if std::mem::take(&mut first) => true,
            Outgoing::Text(t) if which(t) => {
                gone.push(no_longer_queued(channel, &t.send_id));
                false
            }
            _ => true,
        });
        if !gone.is_empty() {
            self.queued.append(&mut gone);
            self.keep(Keep::Queued);
            if self.waits_for_owner(channel) {
                self.out.tell(Event::CommunityChanged);
            }
        }
    }

    /// The server stores `edit` as message `id`: a deletion of the message
    /// it edits that waits here takes it back too. `sealed`: the server
    /// wasn't told who sent it, so nor may that deletion say so unasked.
    /// `said`: it is stored with its words, which stand should the deletion
    /// not go through.
    pub(crate) fn name_in_deletion(
        &mut self,
        channel: Id,
        edit: &Queued,
        id: Id,
        sealed: bool,
        said: bool,
    ) {
        let Some(named) = edit.edits() else { return };
        let reference = self.reference_of(edit);
        let outbox = self.outbox.queues.get_mut(&channel);
        let Some(deletion) = outbox.into_iter().flatten().find_map(|o| match o {
            Outgoing::Text(t) if t.deletes.first() == Some(&named) => Some(t),
            _ => None,
        }) else {
            return;
        };
        if said && deletion.edit.as_deref() == edit.as_edit(channel).map(|e| e.edit).as_ref() {
            deletion.edit = None;
        }
        if deletion.deletes.iter().any(|(named, _)| *named == id) {
            let text = deletion.saved();
            return self.keep_queued(channel, text);
        }
        if deletion.deletes.len() >= MAX_DELETIONS {
            // The oldest edit: it names a message no app shows.
            deletion.deletes.remove(1);
        }
        deletion.deletes.push((id, reference));
        if sealed && deletion.signing == Signing::Known {
            deletion.signing = Signing::Never;
            deletion.pay = Pay::first(Signing::Never);
        }
        let text = deletion.saved();
        self.keep_queued(channel, text);
    }

    /// The messages whose deletion ([`Engine::delete_message`]) still waits
    /// to be sent, by channel and id.
    pub fn deletions_queued(&self) -> Vec<(Id, u64)> {
        self.outbox
            .queues
            .iter()
            .flat_map(|(&channel, queue)| {
                queue.iter().filter_map(move |o| match o {
                    Outgoing::Text(t) => t.deletes.first().map(|(id, _)| (channel, *id)),
                    _ => None,
                })
            })
            .collect()
    }

    /// Sends the command `name` with `args` in `channel`, sealed so that
    /// only `bot` reads which command it is and its arguments; other
    /// members see that a command was used for the bot. Fails at once
    /// ([`Event::Failed`]) when the bot can't read the channel, isn't in its
    /// encryption yet, or lists no such command.
    pub fn send_command(
        &mut self,
        channel: Id,
        bot: &PublicKey,
        name: &str,
        args: &str,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        let me = self.identity();
        let sealed = self.replay.community.as_ref().and_then(|c| {
            let card = c.bot(bot)?;
            let reads = c
                .channel_permissions(bot, channel, self.out.clock.now)
                .contains(Permissions::VIEW_CHANNEL);
            (reads && card.commands.contains_key(name)).then(|| {
                moose_core::bot_commands::seal(bot, &card.command_key, name, args, channel, &me)
            })
        });
        let Some(command) = sealed else {
            return self.fail(Some(channel), "That bot has no such command here.");
        };
        if args.len() > moose_core::bot_commands::MAX_ARGS {
            return self.fail(Some(channel), "That command is too long to send.");
        }
        // It comes in once its program has connected and a member's device
        // let it in, and never reads what was written before.
        let slot = self
            .slot_of(channel)
            .and_then(|slot| self.groups.slots.get(&slot));
        let group = slot.and_then(|s| s.group.as_ref());
        if group.is_some_and(|g| g.members().iter().all(|(who, _)| who != bot)) {
            return self.fail(Some(channel), BOT_NOT_IN);
        }
        self.queue_text(
            channel,
            Queued::new(pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    command: Some(command),
                    ..Default::default()
                })),
            }),
        );
    }

    /// Queues a text for `channel`, or gives it up at once where none may
    /// be sent.
    pub(crate) fn queue_text(&mut self, channel: Id, mut text: Queued) {
        let refused = if !self.reads_texts(channel) {
            Some("Messages can't be sent here.".to_owned())
        } else if self.hiding_changes() {
            Some(HIDING.into())
        } else if self.is_reading() {
            Some(READING.into())
        } else if !text.deletes.is_empty() {
            // A deletion takes words away: what holds back a text (automod,
            // slow mode) doesn't hold it.
            None
        } else {
            self.automod_refusal(channel, text.title())
                .or_else(|| self.automod_refusal(channel, text.said()))
        };
        if let Some(why) = refused {
            return self.give_up_text(channel, &text, why);
        }
        if text.deletes.is_empty()
            && let Some(why) = self.slowmode_refusal(channel)
        {
            return self.give_back_slowed(channel, &text, why);
        }
        if let Some(&named) = text.deletes.first()
            && let Some(waiting) = self.drop_new_edits(channel, named)
        {
            // Both belong to one message, and last as long as it.
            text.lasting = waiting.lasting;
            text.edit = Some(Box::new(waiting.edit));
        }
        text.queued_at = self.out.clock.now.max(1);
        text.secrets = self.secrets_of(text.files());
        if text.secrets.iter().all(Vec::is_empty) {
            text.secrets.clear();
        }
        self.keep_queued(channel, text.saved());
        self.messages.channels.entry(channel).or_default();
        self.outbox
            .queues
            .entry(channel)
            .or_default()
            .push_back(Outgoing::Text(text));
        if self.waits_for_owner(channel) {
            // The person is asked, now that something waits.
            self.out.tell(Event::CommunityChanged);
        }
        self.look_unlisted();
        self.send_waiting(channel);
        self.pump();
    }

    /// Has the app keep `text` as it now waits in `channel`, in the place of
    /// what it was to keep of it before.
    fn keep_queued(&mut self, channel: Id, text: pb::QueuedText) {
        let same = |q: &&mut pb::QueuedSince| {
            !q.done && q.text.as_ref().is_some_and(|t| t.send_id == text.send_id)
        };
        match self.queued.iter_mut().find(same) {
            Some(before) => before.text = Some(text),
            None => self.queued.push(pb::QueuedSince {
                channel,
                text: Some(text),
                done: false,
            }),
        }
        self.keep(Keep::Queued);
    }

    /// Has the app keep that `text` left the queue, before anything after it
    /// goes out: a restart from an older state doesn't send it again.
    pub(crate) fn done_with(&mut self, channel: Id, text: &Queued) {
        self.queued.push(no_longer_queued(channel, &text.send_id));
        self.keep(Keep::Queued);
    }

    /// Sends what is queued in `channel`. Where its group was in step, this
    /// goes by what the device knows and asks the server nothing first:
    /// commits reach it as they are ordered, and the server refuses a text
    /// sealed for a group that moved, which is then sealed again after a
    /// sync. The group still follows the log before anything is sealed.
    pub(super) fn send_waiting(&mut self, channel: Id) {
        let Some(slot) = self.slot_of(channel) else {
            return;
        };
        let in_step = self.signed_in()
            && self.member()
            && self
                .messages
                .channels
                .get(&channel)
                .is_some_and(|ch| ch.ready)
            && self
                .groups
                .slots
                .get(&slot)
                .is_some_and(|s| s.group.is_some() && !s.busy && !s.again);
        if !in_step {
            return self.sync_slot(slot);
        }
        self.groups.slots.entry(slot).or_default().busy = true;
        if let Err(e) = self.follow_log(slot) {
            self.groups.slots.entry(slot).or_default().busy = false;
            self.fail(
                Some(channel),
                format!("That message couldn't be sent ({e})."),
            );
        }
    }

    /// Done with a text that won't be sent as it is. The files of a message
    /// that the person is told of stay at the server, for them to try it
    /// again or put it away; all others are given up.
    fn hand_back(&mut self, channel: Id, text: &Queued) {
        let told = text.relay.is_none() && !self.deletion_waits(channel, text);
        if told && self.as_unsent(channel, text).is_some() {
            self.done_with(channel, text);
            self.keep_secrets(text.files(), &text.secrets);
        } else {
            self.give_up(channel, text);
        }
    }

    /// Drops a queued text that won't be sent, and tells the person why,
    /// unless it relays a webhook post (which the person didn't write;
    /// another relayer may send it).
    pub(crate) fn give_up_text(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        self.hand_back(channel, text);
        if text.relay.is_none() {
            self.unsent(channel, text, why);
        }
    }

    /// Says that a text won't be sent, with the text where it is a message
    /// of its own or an edit; for a deletion, which message stands.
    pub(crate) fn unsent(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        if !text.deletes.is_empty() {
            return self.undeleted(channel, text, why, false);
        }
        // An edit of a message deleted since: its words went with it.
        if text.content.kind.is_none() || self.deletion_waits(channel, text) {
            return;
        }
        if let Some(edit) = text.as_edit(channel) {
            return self.out.tell(Event::EditRefused {
                edit: Box::new(edit),
                message: why.into(),
            });
        }
        if text.is_post() {
            return self.fail(Some(channel), POST_LOST);
        }
        let unsent = self.as_unsent(channel, text).map(Box::new);
        self.out.tell(Event::Failed {
            channel: Some(channel),
            message: why.into(),
            unsent,
        });
    }

    /// Says that `deletion` didn't go through, and gives back the edit it
    /// kept from going out.
    fn undeleted(&mut self, channel: Id, deletion: &Queued, why: impl Into<String>, ask: bool) {
        if let Some(edit) = &deletion.edit {
            let edit = UnsentEdit {
                channel,
                edit: pb::Edit::clone(edit),
                lasting: deletion.lasting,
                send_id: deletion.send_id,
                queued_at: deletion.queued_at,
            };
            self.out.tell(Event::EditRefused {
                edit: Box::new(edit),
                message: EDIT_HELD.into(),
            });
        }
        self.out.tell(Event::DeletionRefused {
            channel,
            id: deletion.deletes[0].0,
            message: why.into(),
            ask,
        });
    }

    /// Asks the server to take an upload of `size` sealed bytes for
    /// `channel`; `read_hash` is the SHA-256 of the file's read secret.
    /// Answers [`Event::UploadReady`] or [`Event::UploadRefused`] with
    /// the handle returned.
    pub fn create_upload(
        &mut self,
        channel: Id,
        size: u64,
        read_hash: Vec<u8>,
        now_ms: u64,
    ) -> u64 {
        self.set_time(now_ms);
        self.uploads += 1;
        let handle = self.uploads;
        self.upload(outbox::sealed::Upload {
            handle,
            channel,
            size,
            read_hash,
            refusals: 0,
        });
        self.pump();
        handle
    }

    /// Done with a text that won't be sent. The uploads it carried are given
    /// up, so they stop counting against this member's waiting files at once.
    pub(crate) fn give_up(&mut self, channel: Id, text: &Queued) {
        self.done_with(channel, text);
        for (i, a) in text.files().iter().enumerate() {
            let known = self.secret_done(&a.blob);
            let kept = text.secrets.get(i).cloned();
            self.drop_upload(a.blob.clone(), kept.or(known).unwrap_or_default());
        }
    }

    /// Gives up the upload `blob`; `attach_secret` is empty for one uploaded
    /// signed in.
    fn drop_upload(&mut self, blob: Vec<u8>, attach_secret: Vec<u8>) {
        self.request(
            Pending::RemoveUpload,
            Request::RemoveUpload(pb::RemoveUpload {
                blob,
                attach_secret,
            }),
        );
    }

    /// Asks this space's server to wake this device through its home
    /// (`token` from the home's `POST /v1/push/tokens`) at `level` while
    /// it isn't connected; an empty token stops it. Answered only on
    /// refusal, with [`Event::WakeRefused`].
    pub fn set_wake(&mut self, token: Vec<u8>, level: pb::WakeLevel, now_ms: u64) {
        self.set_time(now_ms);
        self.request(
            Pending::SetWake,
            Request::SetWake(pb::SetWake {
                token,
                level: level as i32,
            }),
        );
        self.pump();
    }

    /// Knows again what attaches the upload `blob`, which an earlier run had
    /// from [`Event::UploadReady`]: for sending or removing it.
    pub fn attaches_with(&mut self, blob: &[u8], secret: Vec<u8>) {
        self.uploaded(blob, secret);
    }

    /// Gives up an upload not yet sent with a message.
    pub fn remove_upload(&mut self, blob: Vec<u8>, now_ms: u64) {
        self.set_time(now_ms);
        let secret = self.secret_done(&blob);
        self.drop_upload(blob, secret.unwrap_or_default());
        self.pump();
    }

    /// The server is hiding changes: every queued text fails, except one
    /// the server is already answering, and nothing else goes.
    pub(crate) fn stop_sending(&mut self) {
        let sending: BTreeSet<Id> = self
            .pending_requests()
            .filter_map(|p| match p {
                Pending::Send { channel, .. } => Some(*channel),
                _ => None,
            })
            .collect();
        let mut failed = Vec::new();
        for (&id, queue) in &mut self.outbox.queues {
            let keep = usize::from(sending.contains(&id)).min(queue.len());
            for item in queue.drain(keep..) {
                if let Outgoing::Text(text) = item {
                    failed.push((id, text));
                }
            }
        }
        for (id, text) in failed {
            self.hand_back(id, &text);
            self.unsent(id, &text, HIDING);
        }
    }

    /// Takes the message that tells keys from the head of what is queued in
    /// `channel`, if that is one.
    pub(crate) fn take_telling(&mut self, channel: Id) -> Option<pb::Content> {
        let outbox = self.outbox.queues.get_mut(&channel)?;
        match outbox.pop_front_if(|next| told_keys::is_telling(next))? {
            Outgoing::Control(content) => Some(content),
            _ => None,
        }
    }

    /// Queues what is to be told of keys in a channel the slot's group carries,
    /// if it can go now, before what waits there.
    fn queue_telling(&mut self, slot: Id) -> Option<Id> {
        if self.hiding_changes() || self.sending_held() {
            return None;
        }
        self.slot_channels(slot).into_iter().find(|&channel| {
            let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
            if group.is_none_or(|g| g.channel_epoch(channel).is_none())
                || self.with_server(channel)
                || self.awaiting_trust(channel)
            {
                return false;
            }
            let Some(content) = self.tells_next(channel) else {
                return false;
            };
            self.outbox
                .queues
                .entry(channel)
                .or_default()
                .push_front(Outgoing::Control(content));
            true
        })
    }

    /// Whether the person removed somebody and the server hasn't taken that
    /// yet: what they write after it isn't for whoever goes.
    fn is_removing(&self) -> bool {
        let sent = self.submitted().into_iter().filter(|_| self.submitting());
        self.changes().iter().chain(sent).any(|asked| {
            matches!(
                asked.change,
                Change::Kick(_) | Change::Ban(_) | Change::RemoveBot(_)
            )
        })
    }

    /// Seals and sends the oldest item queued in a channel the slot's
    /// group carries (the first such channel by id), if the group is
    /// ready.
    pub(crate) fn send_next(&mut self, slot: Id) -> Result<(), ClientError> {
        if self.is_reading() || self.log_differs() {
            // A replica takes no message: a send would go unanswered, and
            // the slot would follow nothing while it waits. Texts stay
            // queued for the hub. Nor does anything go to a server whose
            // record is another, until the person says that it counts: it may
            // know somebody as a member who was removed.
            self.idle(slot);
            return Ok(());
        }
        if self.is_removing() {
            // Whoever is on their way out is still in the group.
            let look = self.out.clock.now_ms + catch_up::RETRY_MS;
            let s = self.groups.slots.entry(slot).or_default();
            s.turn_at = s.turn_at.or(Some(look));
            self.idle(slot);
            return Ok(());
        }
        for channel in self.slot_channels(slot) {
            self.pass_waiting(channel);
            let outbox = self.outbox.queues.get(&channel);
            let tells = outbox
                .and_then(VecDeque::front)
                .is_some_and(told_keys::is_telling);
            // One that didn't go is made anew.
            if tells
                && !self.with_server(channel)
                && let Some(content) = self.take_telling(channel)
            {
                self.unsaid(channel, &content, true);
            }
        }
        let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
        let queued = self.slot_channels(slot).into_iter().find(|c| {
            group.is_some_and(|g| g.channel_epoch(*c).is_some())
                && self
                    .outbox
                    .queues
                    .get(c)
                    .and_then(|q| q.front())
                    .is_some_and(|next| !self.waits(*c, next))
        });
        if self.groups.slots.get(&slot).is_some_and(|s| s.again) {
            self.idle(slot);
            return Ok(());
        }
        // What the person wrote goes first.
        let Some(channel) = queued.or_else(|| self.queue_telling(slot)) else {
            self.idle(slot);
            return Ok(());
        };
        let asking = self
            .messages
            .channels
            .get(&channel)
            .is_some_and(|ch| ch.asking_deletions);
        if asking
            && matches!(
                self.outbox.queues.get(&channel).and_then(|q| q.front()),
                Some(Outgoing::Text(t)) if t.edits().is_some()
            )
        {
            // Its message may have been deleted on another device.
            self.idle(slot);
            return Ok(());
        }
        if self.with_server(channel) {
            // One at a time: the next goes once that is answered, wherever
            // the channel was when it left.
            let look = self.out.clock.now_ms + catch_up::RETRY_MS;
            let s = self.groups.slots.entry(slot).or_default();
            s.turn_at = s.turn_at.or(Some(look));
            self.idle(slot);
            return Ok(());
        }
        let taken_back = self.taken_back(channel);
        let refused = match self.outbox.queues.get(&channel).and_then(|q| q.front()) {
            Some(Outgoing::Text(text))
                if taken_back && (!text.tried || text.content.kind.is_none()) =>
            {
                // The server refused the only try, or no deletion here
                // waits to name it.
                Some(String::new())
            }
            Some(Outgoing::Text(text))
                if !taken_back
                    && text
                        .lasting
                        .is_over(self.session.server_clock().at(self.out.clock.now)) =>
            {
                Some(DISAPPEARED.into())
            }
            Some(Outgoing::Text(text))
                if !taken_back && text.stays(self.out.clock.now).is_none() =>
            {
                Some(taken_over::TIME_LEFT.into())
            }
            Some(Outgoing::Text(text)) if !taken_back && self.deleted_unanswered(channel, text) => {
                Some(taken_over::MAY_BE_DELETED.into())
            }
            Some(Outgoing::Text(text)) if text.deletes.is_empty() && !taken_back => {
                // A forum post's title is judged on its own, so no term
                // matches across it and the body.
                self.automod_refusal(channel, text.title())
                    .or_else(|| self.automod_refusal(channel, text.said()))
            }
            _ => None,
        };
        if let Some(why) = refused {
            if let Some(Outgoing::Text(text)) = self
                .outbox
                .queues
                .get_mut(&channel)
                .and_then(|q| q.pop_front())
            {
                self.give_up_text(channel, &text, why);
            }
            return self.send_next(slot);
        }
        // A text goes sealed where the wallet pays for it; one waiting for
        // tokens goes once they come. A relayed webhook post goes signed in:
        // the server checks who may relay it. So does one with a file that
        // was uploaded signed in, whose uploader the server knows.
        let plain = match self.outbox.queues.get(&channel).and_then(|q| q.front()) {
            Some(Outgoing::Text(t)) if t.relay.is_none() && !t.signed => {
                let files = t.files().len();
                let sealed = t.secrets.iter().filter(|s| !s.is_empty()).count();
                let bytes = self.sealed_bytes(&t.content);
                (sealed == files).then(|| (files > 0, mentions::wake_hints(t.body()), bytes))
            }
            _ => None,
        };
        let mut mention = None;
        let deletion = match self.outbox.queues.get(&channel).and_then(|q| q.front()) {
            // One that went signed in stays so, as a text does.
            Some(Outgoing::Text(t)) if !t.deletes.is_empty() && t.signed => {
                Some((Pay::Signed, Signing::IfNeeded))
            }
            Some(Outgoing::Text(t)) if !t.deletes.is_empty() => Some((t.pay, t.signing)),
            _ => None,
        };
        let seal = if self.hiding_changes() {
            None
        } else if let Some((mut pay, signing)) = deletion {
            let plan = self.deletion_plan(channel, &mut pay, signing);
            let outbox = self.outbox.queues.get_mut(&channel).expect("as above");
            if let Some(Outgoing::Text(t)) = outbox.front_mut() {
                t.pay = pay;
            }
            match plan {
                DeletionPlan::Sealed(class) => Some(class),
                DeletionPlan::Signed => None,
                DeletionPlan::Wait => {
                    self.idle(slot);
                    return Ok(());
                }
                DeletionPlan::Ask => {
                    if let Some(Outgoing::Text(t)) = outbox.pop_front() {
                        self.undeleted(channel, &t, TELLS_SERVER, true);
                        self.done_with(channel, &t);
                    }
                    return self.send_next(slot);
                }
            }
        } else if let Some((files, wake, bytes)) = plain {
            match self.text_plan(channel, files, wake.as_ref(), bytes) {
                TextPlan::Sealed { class, mention: of } => {
                    mention = of;
                    Some(class)
                }
                TextPlan::Signed => None,
                TextPlan::Wait => {
                    self.idle(slot);
                    return Ok(());
                }
            }
        } else {
            None
        };
        let gossip = self.replay.log.last().cloned();
        let on_hold = self.sending_held();
        let awaiting = self.awaiting_trust(channel);
        let group = self.groups.slots[&slot]
            .group
            .as_ref()
            .expect("checked above");
        let telling = self.names_keys_telling_waits(slot);
        let carried_names_key = self.names_key_carried(slot, group.head());
        if matches!(
            self.outbox.queues.get(&channel).and_then(|q| q.front()),
            Some(Outgoing::NamesKey)
        ) && (telling.is_none() || carried_names_key != telling)
        {
            // Told since by another message, or not to be told here yet.
            let queue = self.outbox.queues.get_mut(&channel).expect("checked above");
            queue.pop_front();
            return self.send_next(slot);
        }
        let newest_names_key = carried_names_key.and_then(|id| self.names_key_held(&id));
        let hiding = self.hiding_changes();
        let own_profile = self.own_profile().clone();
        let queue = self.outbox.queues.get_mut(&channel).expect("checked above");
        let next = queue.front().expect("checked above");
        if hiding {
            if let Some(Outgoing::Text(text)) = queue.pop_front() {
                self.give_up_text(channel, &text, HIDING);
            }
            return self.send_next(slot);
        }
        if on_hold || awaiting {
            // Sent once the server's state is settled.
            self.idle(slot);
            return Ok(());
        }
        let control = matches!(next, Outgoing::Control(_) | Outgoing::NamesKey);
        let pins = matches!(next, Outgoing::Pins(_));
        let quiet = taken_back || matches!(next, Outgoing::Text(text) if text.quiet);
        let thread = match next {
            Outgoing::Text(text) => text.thread().map_or(0, |t| t.id),
            _ => 0,
        };
        let (content, send_id, webhook_post) = match next {
            Outgoing::Text(text) => {
                let mut content = if taken_back {
                    pb::Content::default()
                } else {
                    text.content.clone()
                };
                // The profile key goes on as each try is sealed, so a text
                // queued before a new key carries the new one.
                if let Some(pb::content::Kind::Text(t)) = &mut content.kind {
                    t.profile_key = self.session.profile_key().clone();
                }
                (
                    content,
                    text.send_id.to_vec(),
                    text.relay.map_or(0, |(_, post)| post),
                )
            }
            Outgoing::Control(content) | Outgoing::Pins(content) => (content.clone(), vec![], 0),
            Outgoing::NamesKey => (pb::Content::default(), vec![], 0),
        };
        let attachments = match next {
            Outgoing::Text(text) => text.files().iter().map(|a| a.blob.clone()).collect(),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => vec![],
        };
        let attach_secrets = match next {
            Outgoing::Text(text) => text.secrets.clone(),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => vec![],
        };
        let (delete_tag, deletes) = match next {
            // Nothing deletes a deletion; a relayed post isn't the relaying
            // member's own.
            Outgoing::Text(text) if text.deletes.is_empty() && !text.is_post() => {
                let me = &self.keys.identity;
                let own = moose_e2ee::encryption::message_ref(&me.public(), &text.send_id);
                let secret = deletion::secret(me, &own);
                (deletion::tag(&secret).to_vec(), vec![])
            }
            Outgoing::Text(text) => {
                let deletion = |(id, reference): &(u64, [u8; 16])| pb::Deletion {
                    id: *id,
                    secret: deletion::secret(&self.keys.identity, reference).to_vec(),
                };
                (vec![], text.deletes.iter().map(deletion).collect())
            }
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => (vec![], vec![]),
        };
        let wake_hints = match next {
            Outgoing::Text(text) => mentions::wake_hints(text.body()),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => None,
        };
        // Who stands behind a member key goes with every text, so whichever
        // of them another device opens tells it.
        let epoch = group.channel_epoch(channel).expect("checked above");
        let profile = match next {
            Outgoing::Text(t) if t.deletes.is_empty() => own_profile,
            _ => Vec::new(),
        };
        self.device.carry_profile(profile);
        self.device.carry_newest_names_key(newest_names_key);
        // Said of everything a person sends, for good too; a control message
        // or a pin list is never timed.
        let lasting = match next {
            Outgoing::Text(text) => text.lasting,
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => Lasting::default(),
        };
        let again = match next {
            // One sent again keeps the time it began with.
            Outgoing::Text(text) if !text.content_is_of_another() => text.stays(self.out.clock.now),
            _ => None,
        };
        let lasting = again.map_or(lasting, Lasting::text);
        let disappears_after =
            Some(lasting.told(self.session.server_clock().at(self.out.clock.now)));
        self.device.disappear_after(lasting.after);
        // Every try of a person's message seals its send id as the body's
        // nonce, so its reference is the same whichever try is stored.
        let sealed = match next {
            Outgoing::Text(text) => self.device.seal_once(
                group,
                channel,
                content,
                gossip,
                self.out.clock.now,
                text.send_id,
            ),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => {
                self.device
                    .seal_in(group, channel, content, gossip, self.out.clock.now)
            }
        };
        self.device.carry_profile(Vec::new());
        self.device.carry_newest_names_key(None);
        self.device.disappear_after(0);
        let envelope = match sealed {
            Ok(envelope) => envelope,
            Err(EncryptionError::TooLarge) => {
                match self
                    .outbox
                    .queues
                    .get_mut(&channel)
                    .and_then(|q| q.pop_front())
                {
                    Some(Outgoing::Text(text)) => {
                        self.give_up_text(channel, &text, "That message is too long to send.")
                    }
                    _ => self.fail(Some(channel), "That message is too long to send."),
                }
                return self.send_next(slot);
            }
            Err(e) => return Err(e.into()),
        };
        let hash = moose_e2ee::encryption::envelope_hash(&envelope);
        // One too long for the tokens held goes signed in.
        let count = moose_core::tokens::tokens_for_message(envelope.len());
        let payment = seal.and_then(|class| self.pay(channel, class, count));
        if deletion.is_some() && seal.is_some() && payment.is_none() {
            // Not one that deletes: it would tell who sent the messages.
            if let Some(Outgoing::Text(t)) = self
                .outbox
                .queues
                .get_mut(&channel)
                .and_then(|q| q.front_mut())
            {
                t.pay = t.pay.next();
            }
            return self.send_next(slot);
        }
        let sealed = payment.is_some();
        let mention = mention.filter(|_| sealed);
        let mention_payment = mention.and_then(|(of, class)| self.pay(of, class, 1));
        let paid = seal.filter(|_| sealed).map(|class| (channel, class));
        let paid = paid.into_iter().chain(mention).collect();
        let mut repeat = false;
        let head = self
            .replay
            .community
            .as_ref()
            .map_or(0, |c| c.head_sequence);
        let queue = self.outbox.queues.entry(channel).or_default();
        if let Some(Outgoing::Text(text)) = queue.front_mut() {
            repeat = std::mem::replace(&mut text.tried, true);
            if !repeat {
                text.tried_at = head;
            }
            let first_signed = !sealed && !std::mem::replace(&mut text.signed, !sealed);
            // Kept before it leaves: a restart that took a text sent signed
            // for a new one could send it sealed, and it would be there twice.
            if !repeat || first_signed {
                let text = text.saved();
                self.keep_queued(channel, text);
            }
        }
        self.request(
            Pending::Send {
                channel,
                slot,
                send_id: send_id.clone(),
                hash,
                paid,
                repeat,
                emptied: taken_back,
                names_key: carried_names_key,
            },
            Request::SendMessage(pb::SendMessage {
                pins,
                thread,
                channel,
                epoch,
                envelope,
                control,
                send_id,
                attachments,
                wake: wake_hints,
                webhook_post,
                quiet,
                payment,
                attach_secrets,
                mention_payment,
                delete_tag,
                deletes,
                disappears_after,
            }),
        );
        Ok(())
    }
}
