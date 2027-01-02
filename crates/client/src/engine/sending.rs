//! What the person writes: queued, sent, deleted and given back.

use crate::messages::{library, post_state};
use crate::outbox::queues::{Dropped, Recalled, Silenced};
use crate::outbox::{Outbox, publishing};
use crate::*;

impl Engine {
    /// The texts queued, and those done with, since the last call, for the
    /// app to save beside the state it saved last and give in this order to
    /// [`Engine::queue_again`] after a restart. A [`Engine::snapshot`] made
    /// since holds them itself.
    pub fn take_queued(&mut self) -> Vec<Vec<u8>> {
        self.outbox.take_queued()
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
        let was_sent = || self.messages.sent_with(send_id);
        self.outbox
            .queue_again(saved.channel, text, send_id, saved.done, was_sent);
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
        if saved.done || self.messages.sent_with(send_id) {
            return Ok(false);
        }
        let held = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.send_id == send_id);
        if self.outbox.all().any(|(_, o)| held(o)) {
            return Ok(true);
        }
        let text = Queued::restored(text, send_id);
        self.outbox
            .keep_queued(&mut self.out, saved.channel, text.saved());
        self.outbox.push(saved.channel, Outgoing::Text(text));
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
        self.outbox.forget_queued(send_id)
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
        queued.set = sending.set.unwrap_or_default();
        queued.lasting = match (&queued.content.kind, sending.lasting) {
            (_, Some(lasting)) => Lasting {
                after: timer::counted(lasting.after),
                ..lasting
            },
            (Some(pb::content::Kind::Text(_)), None) => self.text_lasting(channel),
            _ => Lasting::default(),
        };
        let thread = queued.thread;
        if let Some(pb::content::Kind::Text(t)) = &mut queued.content.kind {
            t.thread = thread.map_or(0, |t| t.id);
            t.thread_hash = thread.map_or_else(Vec::new, |t| t.hash.to_vec());
            t.title = t.title.trim().to_owned();
        }
        if let Some(pb::content::Kind::Edit(e)) = &mut queued.content.kind {
            e.title = e.title.trim().to_owned();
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

    /// Whether `sender` moderates the forum `channel`, as what they wrote
    /// arrives.
    pub(crate) fn is_moderator(&self, channel: Id, sender: &PublicKey) -> bool {
        self.is_forum(channel)
            && post_state::by_moderator(
                self.replay.community.as_ref(),
                sender,
                channel,
                self.out.clock.now,
            )
    }

    /// Closes the forum post `post`, with ref `reference`, or marks it
    /// solved, or takes that back: both said at once, quietly, in the post's
    /// own thread. `lasting` is the post's ([`Sending::lasting`]).
    #[allow(clippy::too_many_arguments)]
    pub fn set_post_state(
        &mut self,
        channel: Id,
        post: ThreadRef,
        reference: [u8; 16],
        closed: bool,
        solved: bool,
        lasting: Lasting,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        self.news();
        if !self.is_forum(channel) {
            return self.fail(Some(channel), "Only forum posts can be closed or solved.");
        }
        let content = post_state::content(post.id, &reference, closed, solved);
        let mut queued = Queued::placed(content, Some(post));
        queued.quiet = true;
        queued.lasting = Lasting {
            after: timer::counted(lasting.after),
            ..lasting
        };
        self.queue_text(channel, queued);
    }

    /// How long a text written here now stays: in a library, which keeps
    /// what is published, for good.
    fn text_lasting(&self, channel: Id) -> Lasting {
        if self.is_library(channel) {
            return Lasting::default();
        }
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
        if self.is_library(channel) {
            if !library_takes(content, threaded) {
                return Some("A library takes items, their versions and added files.".into());
            }
        } else if of_a_library(content) {
            return Some("Only libraries take releases and documents.".into());
        } else if let Some(pb::content::Kind::Text(t)) = &content.kind {
            let forum_post = !threaded && self.is_forum(channel);
            if forum_post && (t.title.is_empty() || t.title.chars().count() > MAX_TITLE) {
                return Some(format!(
                    "Give the post a title of up to {MAX_TITLE} characters."
                ));
            }
            if !forum_post && !t.title.is_empty() {
                return Some("Only forum posts have titles.".into());
            }
            if !forum_post && !t.tags.is_empty() {
                return Some("Only forum posts have tags.".into());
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
        self.outbox.queued(self.identity())
    }

    /// Whether [`Engine::queued`] lists a text sent as `send_id`.
    pub(crate) fn is_queued(&self, send_id: &[u8; 16]) -> bool {
        self.outbox.is_queued(self.identity(), send_id)
    }

    /// The edits a person made here that their servers haven't taken yet, in
    /// the order they go, those of an earlier run too. Not a deletion, nor
    /// an edit of a message whose deletion waits behind it.
    pub fn edits_queued(&self) -> Vec<UnsentEdit> {
        self.outbox.edits_queued()
    }

    /// Sends `content`, which shows nothing, for what every sealed message
    /// carries (the names key): no device is woken for it.
    /// Returns its reference.
    pub fn send_quietly(&mut self, channel: Id, content: pb::Content, now_ms: u64) -> [u8; 16] {
        self.set_time(now_ms);
        let mut queued = Queued::new(content);
        queued.quiet = true;
        queued.lasting = self.text_lasting(channel);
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
    /// whether the server knows already that they are this member's: where
    /// not, and it can only go signed in, it waits ([`Engine::asks_to_sign`]).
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
        queued.sent_with = self.outbox.sent_with(&queued.deletes);
        queued.signing = signing;
        queued.pay = Pay::first(signing);
        self.queue_text(channel, queued);
    }

    /// The message of this member's with ref `reference` was sent with the
    /// account secret `number` ([`Message::secret`]), which deletes it: to be
    /// said before [`Engine::delete_message`], as an account gets new ones.
    pub fn sent_with(&mut self, reference: [u8; 16], number: u64) {
        self.outbox.note_sent_with(reference, number);
    }

    /// This member deletes a message: its edits that never went out don't.
    /// One that did may be stored, so it stays before the deletion, which
    /// then names it too ([`Engine::name_in_deletion`]). Answers the newest,
    /// for the deletion to keep.
    fn drop_new_edits(&mut self, channel: Id, named: (Id, [u8; 16])) -> Option<UnsentEdit> {
        let newest = self.outbox.newest_edit(channel, named);
        self.recall(channel, |t| t.edits() == Some(named));
        self.drop_queued(channel, |t| t.edits() == Some(named) && !t.tried);
        newest
    }

    /// As [`crate::outbox::Outbox::recall`]: answers whether it took one back;
    /// the slot is then to go on.
    fn recall(&mut self, channel: Id, which: impl Fn(&Queued) -> bool) -> bool {
        let Some(Recalled { slot }) = self.outbox.recall(&mut self.out, channel, which) else {
            return false;
        };
        self.groups.step_over(slot);
        true
    }

    /// Whether `text`, queued in `channel`, is an edit of a message deleted
    /// since.
    pub(crate) fn says_nothing(&self, channel: Id, text: &Queued) -> bool {
        self.outbox.says_nothing(channel, text)
    }

    /// Whether the send `pending`, to go again, carries an edit's words
    /// though its message was deleted since: it doesn't, and what is queued
    /// goes on without it. Or whether it gives back an entry the catch-up
    /// no longer waits for.
    pub(crate) fn taken_back_since(&mut self, pending: &Pending) -> bool {
        if let Pending::Relay(entry) = pending {
            return !self.history.gives_back(entry);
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
        if !self.outbox.front_says_nothing(channel) {
            return false;
        }
        self.groups.step_over(slot);
        self.sync_slot(slot);
        true
    }

    /// A message is gone, by its log or its sender: no edit of it that
    /// `named` picks goes out any more. One with the server now stays in
    /// the queue for its answer, saying nothing should it go again. Answers
    /// whether the server may keep one no deletion waiting here names.
    pub(super) fn drop_edits(&mut self, channel: Id, named: impl Fn(&Queued) -> bool) -> bool {
        let named = |t: &Queued| t.edits().is_some() && named(t);
        let recalled = self.recall(channel, named);
        let Silenced { left, waited_for } =
            self.outbox.silence_edits(&mut self.out, channel, named);
        self.drop_queued(channel, |t| named(t) && !waited_for.contains(&t.send_id));
        if recalled && let Some(slot) = self.slot_of(channel) {
            self.sync_slot(slot);
        }
        left
    }

    /// Drops the texts queued in `channel` that `which` picks, but for one
    /// with the server now, and has the app keep that they are gone.
    pub(crate) fn drop_queued(&mut self, channel: Id, which: impl Fn(&Queued) -> bool) {
        match self.outbox.drop_queued(&mut self.out, channel, which) {
            Dropped::Nothing => {}
            Dropped::Some => {
                if self.waits_for_owner(channel) {
                    self.out.tell(Event::CommunityChanged);
                }
            }
        }
    }

    /// The messages whose deletion ([`Engine::delete_message`]) still waits
    /// to be sent, by channel and id.
    pub fn deletions_queued(&self) -> Vec<(Id, u64)> {
        self.outbox.deletions_queued()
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
        let group = self
            .slot_of(channel)
            .and_then(|slot| self.groups.group_of(slot));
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
        } else if self.history.hiding() {
            Some(HIDING.into())
        } else if !text.deletes.is_empty() {
            // A deletion takes words away: what holds back a text (automod,
            // slow mode) doesn't hold it.
            None
        } else {
            self.automod_refusal(channel, text.title())
                .or_else(|| self.automod_refusal(channel, &text.judged()))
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
        text.secrets = self.outbox.secrets_of(text.files());
        if text.secrets.iter().all(Vec::is_empty) {
            text.secrets.clear();
        }
        self.outbox
            .keep_queued(&mut self.out, channel, text.saved());
        self.messages.know(channel);
        self.outbox.push(channel, Outgoing::Text(text));
        if self.waits_for_owner(channel) || !self.held_for_signed(channel).is_empty() {
            // The person is asked, now that something waits.
            self.out.tell(Event::CommunityChanged);
        }
        self.look_unlisted();
        self.send_waiting(channel);
        self.pump();
    }

    /// Has the app keep that `text` left the queue, before anything after it
    /// goes out: a restart from an older state doesn't send it again.
    pub(crate) fn done_with(&mut self, channel: Id, text: &Queued) {
        self.outbox.done_with(&mut self.out, channel, text);
    }

    /// Drops a queued text that won't be sent, and tells the person why.
    pub(crate) fn give_up_text(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        let me = self.identity();
        self.outbox
            .give_up_text(me, &mut self.out, channel, text, why);
    }

    /// Says that a text won't be sent, with the text where it is a message
    /// of its own or an edit; for a deletion, which message stands.
    pub(crate) fn unsent(&mut self, channel: Id, text: &Queued, why: impl Into<String>) {
        let me = self.identity();
        self.outbox.unsent(me, &mut self.out, channel, text, why);
    }

    /// Asks the server to take an upload of `size` sealed bytes for
    /// `channel`; `read_hash` is the SHA-256 of the file's read secret. In a
    /// library, and nowhere else, it names the release `set` it is a file of,
    /// as [`Event::SetOpened`] does; `list` says it is the file that lists the
    /// set's files. Answers [`Event::UploadReady`] or [`Event::UploadRefused`] with
    /// the handle returned.
    pub fn create_upload(
        &mut self,
        channel: Id,
        size: u64,
        read_hash: Vec<u8>,
        set: Option<Vec<u8>>,
        list: bool,
        now_ms: u64,
    ) -> u64 {
        self.set_time(now_ms);
        let handle = self.outbox.new_upload(channel, size, read_hash, set, list);
        self.pump();
        handle
    }

    /// Asks for a release set in the library `channel`, for a new version of
    /// the item `thread` roots, or, where `adds_to` names a version of this
    /// member's by its id and ref, for files to add to it. The files come to
    /// `bytes`, sealed. Answers [`Event::SetOpened`] or [`Event::SetRefused`]
    /// with the handle returned. Say before which account secret the version was
    /// sent with ([`Engine::sent_with`]).
    pub fn open_set(
        &mut self,
        channel: Id,
        thread: u64,
        adds_to: Option<(u64, [u8; 16])>,
        bytes: u64,
        now_ms: u64,
    ) -> u64 {
        self.set_time(now_ms);
        let secrets = &self.keys.secrets;
        let adds_to = adds_to.map(|version| {
            let sent_with = self.outbox.sent_with(&[version]);
            let with = sent_with.get(&version.0).and_then(|n| secrets.numbered(*n));
            let secret = deletion::secret(with.unwrap_or(secrets.newest()), &version.1);
            (version.0, secret)
        });
        let at = (channel, thread);
        let handle = (self.outbox).open_set(secrets.newest(), at, adds_to, bytes);
        self.pump();
        handle
    }

    /// Asks for this member's unfinished sets in `channel`, answered by
    /// [`Event::SetsRead`]: first which sets there are, and then about those
    /// that are theirs.
    pub fn load_sets(&mut self, channel: Id, now_ms: u64) {
        self.set_time(now_ms);
        self.ask_sets(channel, Vec::new());
        self.pump();
    }

    pub(crate) fn ask_sets(&mut self, channel: Id, own: Vec<pb::OwnSet>) {
        let request = pb::GetSets {
            channel,
            pass: None,
            own: own.clone(),
        };
        self.request(Pending::Sets { channel, own }, Request::GetSets(request));
    }

    /// Gives up this member's unfinished `set` in `channel` and its files, or
    /// those of them in `blobs` alone. Answered by [`Event::SetDropped`].
    pub fn drop_set(&mut self, channel: Id, set: &[u8], blobs: Vec<Vec<u8>>, now_ms: u64) {
        self.set_time(now_ms);
        let Some((id, secret)) = publishing::of_key(set) else {
            return;
        };
        if blobs.is_empty() {
            self.outbox.set_dropped(&mut self.out, set);
        }
        let request = pb::DropSet {
            set: id,
            channel,
            secret,
            pass: None,
            blobs,
        };
        let pending = Pending::DropSet { set: set.to_vec() };
        self.request(pending, Request::DropSet(request));
        self.pump();
    }

    /// Asks this space's server to wake this device through its home
    /// (`token` from `POST /v1/push/tokens`) at `level` while
    /// it isn't connected; an empty token stops it. `channels` and `threads`
    /// are those chosen here, in place of any given before. Answered only on
    /// refusal, with [`Event::WakeRefused`].
    pub fn set_wake(
        &mut self,
        token: Vec<u8>,
        level: pb::WakeLevel,
        channels: Vec<pb::ChannelWake>,
        threads: Vec<pb::ThreadWake>,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        self.request(
            Pending::SetWake,
            Request::SetWake(pb::SetWake {
                token,
                level: level as i32,
                channels,
                threads,
            }),
        );
        self.pump();
    }

    /// Knows again what attaches the upload `blob`, which an earlier run had
    /// from [`Event::UploadReady`]: for sending or removing it.
    pub fn attaches_with(&mut self, blob: &[u8], secret: Vec<u8>) {
        self.outbox.uploaded(blob, secret, false);
    }

    /// Gives up an upload not yet sent with a message.
    pub fn remove_upload(&mut self, blob: Vec<u8>, now_ms: u64) {
        self.set_time(now_ms);
        let secret = self.outbox.secret_done(&blob);
        Outbox::drop_upload(&mut self.out, blob, secret.unwrap_or_default());
        self.pump();
    }

    /// The server is hiding changes: every queued text fails, except one
    /// the server is already answering, and nothing else goes.
    pub(crate) fn stop_sending(&mut self) {
        let me = self.identity();
        self.outbox.stop_sending(me, &mut self.out);
    }
}

/// Whether `content` says something of a library.
fn of_a_library(content: &pb::Content) -> bool {
    match &content.kind {
        Some(pb::content::Kind::Text(t)) => {
            t.library_item.is_some() || t.library_version.is_some() || t.library_addition.is_some()
        }
        Some(pb::content::Kind::Edit(e)) => e.library.is_some(),
        _ => false,
    }
}

/// Whether a library takes `content` where it goes: at its top level an item
/// with a title, in a thread a version or added files, and edits of each.
fn library_takes(content: &pb::Content, threaded: bool) -> bool {
    match &content.kind {
        Some(pb::content::Kind::Text(t)) => {
            let titled = t.title.chars().count() <= MAX_TITLE;
            let place = library::of_text(t).is_some_and(|l| l.stands(threaded));
            let named = threaded || !t.title.is_empty();
            place && titled && named && t.tags.is_empty() && t.attachments.is_empty()
        }
        Some(pb::content::Kind::Edit(_)) => true,
        _ => false,
    }
}
