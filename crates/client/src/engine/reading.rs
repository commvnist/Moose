//! Reading what the server keeps: history, deletions, pins and webhook
//! posts, and opening what comes back.

use crate::*;

impl Engine {
    /// Replaces `channel`'s pin list with `pins`, newest pin first (at most
    /// [`MAX_PINS`]); answered by [`Event::Pins`] once the server takes it.
    /// Needs Manage Messages there, else [`Event::Failed`].
    pub fn set_pins(&mut self, channel: Id, pins: Vec<ThreadRef>, now_ms: u64) {
        self.set_time(now_ms);
        self.news();
        let me = self.identity();
        let may = self.replay.community.as_ref().is_some_and(|c| {
            c.channel_permissions(&me, channel, self.out.clock.now)
                .contains(Permissions::MANAGE_MESSAGES)
        });
        if !self.reads_texts(channel) || !may {
            return self.fail(Some(channel), "You can't change the pins here.");
        }
        if pins.len() > MAX_PINS {
            return self.fail(
                Some(channel),
                format!("A channel holds at most {MAX_PINS} pins. Unpin one first."),
            );
        }
        if self.is_reading() {
            return self.fail(Some(channel), READING);
        }
        let content = pb::Content {
            kind: Some(pb::content::Kind::Pins(pb::PinList {
                messages: pins
                    .iter()
                    .map(|p| pb::PinnedMessage {
                        id: p.id,
                        hash: p.hash.to_vec(),
                    })
                    .collect(),
            })),
        };
        self.messages.channels.entry(channel).or_default();
        self.outbox
            .queues
            .entry(channel)
            .or_default()
            .push_back(Outgoing::Pins(content));
        self.sync_channel(channel);
        self.pump();
    }

    /// Fetches a page of the thread message `root` of `channel` roots: its
    /// messages before message `before` (0: the newest). They come as
    /// [`Event::Message`]s naming the thread, then [`Event::ThreadRead`].
    pub fn load_thread(&mut self, channel: Id, root: u64, before: u64) {
        self.ask_older_deletions(channel, root);
        self.request(
            Pending::Thread {
                channel,
                root,
                before,
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                thread: root,
                before,
                limit: BACK_PAGE,
                deleted_roots: true,
                ..Default::default()
            }),
        );
    }

    pub(crate) fn thread_page(
        &mut self,
        channel: Id,
        root: u64,
        before: u64,
        messages: Vec<pb::StoredMessage>,
    ) {
        let ids: Vec<u64> = messages.iter().map(|m| m.id).collect();
        let seen = self.messages.channels.get(&channel).map(|ch| &ch.seen);
        let had = ids
            .iter()
            .copied()
            .filter(|id| seen.is_some_and(|seen| seen.contains(id)))
            .collect();
        // Not the same page again and again, whatever the server says.
        let next = match ids.iter().min() {
            Some(&oldest)
                if ids.len() >= BACK_PAGE as usize && (before == 0 || oldest < before) =>
            {
                oldest
            }
            _ => 0,
        };
        self.history(channel, messages);
        self.out.tell(Event::ThreadRead {
            channel,
            root,
            before,
            next: Some(next),
            ids,
            had,
        });
    }

    /// Fetches messages `ids` of `channel` once more, which the app lost
    /// since they were shown.
    pub fn load_again(&mut self, channel: Id, ids: Vec<u64>) {
        if let Some(ch) = self.messages.channels.get_mut(&channel) {
            for id in &ids {
                ch.seen.remove(id);
            }
        }
        for ids in ids.chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec());
        }
    }

    /// Fetches the posts of forum `channel` last answered before message
    /// `before` (0: the first), answered by [`Event::PostsRead`].
    pub fn load_posts(&mut self, channel: Id, before: u64) {
        self.request(
            Pending::Posts { channel, before },
            Request::GetHistory(pb::GetHistory {
                channel,
                before,
                limit: HISTORY_PAGE,
                deleted_roots: true,
                by_activity: true,
                ..Default::default()
            }),
        );
    }

    pub(crate) fn posts_page(&mut self, channel: Id, before: u64, page: pb::Messages) {
        let posts = page
            .messages
            .iter()
            .map(|m| PostRead {
                id: m.id,
                at: m.server_time.max(m.last_reply_at),
                replies: m.replies,
                last_reply_at: m.last_reply_at,
                last_reply: m.last_reply,
            })
            .collect();
        let oldest = page.messages.iter().map(|m| m.id).min();
        self.take_history(channel, page.messages);
        // Not the same page again and again, whatever the server says.
        let next = if before == 0 || page.next < before {
            page.next
        } else {
            0
        };
        self.out.tell(Event::PostsRead {
            channel,
            before,
            next: Some(next),
            posts,
        });
        if let Some(oldest) = oldest {
            self.ask_older_deletions(channel, oldest);
        }
    }

    /// Whether `channel`'s newest messages were read since this connection let
    /// this device in.
    pub fn has_newest(&self, channel: Id) -> bool {
        let channel = self.messages.channels.get(&channel);
        channel.is_some_and(|c| c.ready && c.newest_read)
    }

    /// Fetches messages of `channel` by id, at most 50 (pinned messages
    /// and thread roots outside the loaded page); each comes as an
    /// [`Event::Message`], unless already shown.
    pub fn load_messages(&mut self, channel: Id, ids: Vec<u64>) {
        let ids: Vec<u64> = ids.into_iter().take(MAX_PINS).collect();
        let Some(&oldest) = ids.iter().min() else {
            return;
        };
        self.ask_older_deletions(channel, oldest);
        self.request(
            Pending::History {
                channel,
                back: None,
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                ids,
                deleted_roots: true,
                ..Default::default()
            }),
        );
    }

    /// Reads the messages of `channel` that came late from the server's
    /// history, each once and as many together as it gives.
    pub(crate) fn ask_late(&mut self, channel: Id) {
        let Some(ch) = self.messages.channels.get_mut(&channel) else {
            return;
        };
        let mut late = std::mem::take(&mut ch.late);
        if late.is_empty() {
            return;
        }
        for (pending, request) in self.out.requests.outstanding_requests() {
            // What only settles a failover shows nobody a message.
            if let Request::GetHistory(h) = request
                && h.channel == channel
                && !matches!(pending, Pending::Numbers { .. })
            {
                h.ids.iter().for_each(|id| {
                    late.remove(id);
                });
            }
        }
        for ids in late.into_iter().collect::<Vec<_>>().chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec());
        }
    }

    /// Asks for the deletions in `channel`, in any thread, since the last
    /// this device heard of: what it keeps of older messages, or of a
    /// thread it hasn't opened, is deleted too.
    pub(crate) fn ask_deletions(&mut self, channel: Id) {
        let ch = self.messages.channels.entry(channel).or_default();
        ch.deletions_caught_up = false;
        if self.messages.deletions_missed {
            ch.heard_deletions.get_or_insert(0);
        }
        if let Some(heard) = ch.heard_deletions {
            ch.asking_deletions = true;
            let after = heard.saturating_sub(DELETIONS_OVERLAP);
            self.ask_deletions_after(channel, after, 0, None);
        }
    }

    /// Asks for every deletion in `channel` after message `after` once more,
    /// now or as the server next lets this device in: messages from there on
    /// are back on this device that may have been deleted while it had none
    /// of them.
    pub fn hear_deletions_again(&mut self, channel: Id, after: u64) {
        let ch = self.messages.channels.entry(channel).or_default();
        ch.deletions_from = match ch.heard_deletions {
            Some(_) => ch.deletions_from.min(after),
            None => after,
        };
        ch.heard_deletions = Some(ch.heard_deletions.map_or(after, |heard| heard.min(after)));
        ch.deletions_caught_up = false;
        let ready = ch.ready;
        self.keep(Keep::Soon);
        if ready {
            self.ask_deletions(channel);
        }
    }

    /// Asks for the deletions after message `id` of `channel`, about to be
    /// fetched, that this device never heard of: it has read the newest
    /// messages only, and the server may still hold one deleted since.
    fn ask_older_deletions(&mut self, channel: Id, id: u64) {
        let ch = self.messages.channels.entry(channel).or_default();
        if ch.heard_deletions.is_none() && self.messages.deletions_missed {
            // It keeps messages from before `id`, so it asks for them all.
            self.ask_deletions(channel);
        } else if ch.heard_deletions.is_none() {
            ch.heard_deletions = Some(id);
            ch.deletions_from = id;
            self.ask_deletions(channel);
        } else if id < ch.deletions_from {
            self.ask_deletions_after(channel, id, 0, Some(id));
        }
    }

    fn ask_deletions_after(&mut self, channel: Id, after: u64, stuck: u8, from: Option<u64>) {
        self.request(
            Pending::Deletions {
                channel,
                after,
                stuck,
                from,
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                after,
                deletions: true,
                limit: DELETIONS_PAGE,
                ..Default::default()
            }),
        );
    }

    /// Takes in the page of deletions after message `after`, and asks for
    /// the next after a full one that went further. From one that can't be
    /// opened yet (`stuck`), they are asked for again once a keyring comes,
    /// or on the next connection.
    pub(crate) fn deletions(
        &mut self,
        channel: Id,
        mut page: Vec<pb::StoredMessage>,
        after: u64,
        stuck: u8,
        from: Option<u64>,
    ) {
        // Only those were asked for, whatever the server adds.
        page.retain(|m| m.deletion);
        let last = page.iter().map(|m| m.id).max();
        // Not after one that brings nothing past `after`: a server that
        // gives the same page again would be asked without end.
        let full = page.len() >= DELETIONS_PAGE as usize && last > Some(after);
        let unopened = self.read_page(channel, page).unopened;
        let asked_stuck = stuck;
        let stuck = match stuck {
            0 => u8::from(unopened),
            DELETIONS_STUCK_PAGES => 0,
            pages => pages + 1,
        };
        let ch = self.messages.channels.entry(channel).or_default();
        if let Some(from) = from {
            match last {
                Some(last) if full && last < ch.deletions_from => {
                    self.ask_deletions_after(channel, last, stuck, Some(from));
                }
                _ if stuck == 0 => {
                    ch.deletions_from = ch.deletions_from.min(from);
                    self.keep(Keep::Soon);
                }
                // Asked for again when an older message next is.
                _ => {}
            }
            return;
        }
        // Asked for before this device had to hear older ones again
        // (`hear_deletions_again`), whose answers are still to come and
        // give these too. One read past what doesn't open is ahead as well.
        if asked_stuck == 0 && ch.heard_deletions.is_some_and(|heard| after > heard) {
            return;
        }
        if stuck == 0 {
            ch.heard_deletions = ch.heard_deletions.max(last);
            if last.is_some() {
                self.keep(Keep::Soon);
            }
        }
        let ch = self.messages.channels.entry(channel).or_default();
        match last {
            Some(last) if full => self.ask_deletions_after(channel, last, stuck, None),
            _ => {
                ch.deletions_caught_up = stuck == 0;
                self.deletions_answered(channel);
            }
        }
    }

    /// No more deletions are to come of those asked for: an edit that
    /// waited for them goes.
    pub(crate) fn deletions_answered(&mut self, channel: Id) {
        let ch = self.messages.channels.entry(channel).or_default();
        let waited = std::mem::take(&mut ch.asking_deletions);
        let edit = matches!(
            self.outbox.queues.get(&channel).and_then(|q| q.front()),
            Some(Outgoing::Text(t)) if t.edits().is_some()
        );
        if waited && edit {
            self.send_waiting(channel);
        }
        self.settle_taken_over();
    }

    /// Asks for a page of `channel`'s pin lists before message `before`
    /// (0 for the newest).
    pub(crate) fn ask_pins(&mut self, channel: Id, before: u64, page: u8) {
        self.request(
            Pending::PinLists { channel, page },
            Request::GetHistory(pb::GetHistory {
                channel,
                before,
                limit: PIN_PAGE,
                pins: true,
                ..Default::default()
            }),
        );
    }

    /// Whether this device relays webhook posts (on by default); a device
    /// that stops relaying leaves them to other members' apps or the
    /// webhook's bot.
    pub fn set_relaying(&mut self, on: bool, now_ms: u64) {
        self.set_time(now_ms);
        self.set_relays(on);
        if on {
            self.ask_posts();
            self.pump();
        }
    }

    /// The webhook a text's mark names, when `sender` may relay it and
    /// `channel` is its channel at `at` (Unix seconds); a text with any other
    /// mark is [`Message::webhook_gone`].
    pub(crate) fn webhook_shown(
        &self,
        channel: Id,
        sender: &PublicKey,
        text: &pb::Text,
        at: u64,
    ) -> Option<Id> {
        self.webhook_allowed(channel, sender, text.webhook.as_ref()?.webhook, at)
    }

    fn webhook_allowed(&self, channel: Id, sender: &PublicKey, webhook: Id, at: u64) -> Option<Id> {
        self.replay
            .community
            .as_ref()?
            .relayed(channel, sender, webhook, at)
            .then_some(webhook)
    }

    /// Asks for webhook posts this device may relay.
    pub(crate) fn ask_posts(&mut self) {
        // Where nothing can be asked now, what changes that asks.
        self.messages.posts_at = None;
        if !self.relays_posts()
            || !self.member()
            || !self.signed_in()
            || (self.replay.community.as_ref()).is_none_or(Community::is_conversation)
            || self.is_reading()
        {
            return;
        }
        if self.messages.asking_posts {
            self.messages.posts_again = true;
            return;
        }
        if self.messages.posts_until > self.out.clock.now_ms + 2 * POSTS_AT_ONCE * POST_MS {
            // The clock was set back.
            self.messages.posts_until = self.out.clock.now_ms;
        }
        let at = self
            .messages
            .posts_until
            .saturating_sub(POSTS_AT_ONCE * POST_MS);
        self.messages.posts_at = (at > self.out.clock.now_ms).then_some(at);
        if self.messages.posts_at.is_some() {
            return;
        }
        self.messages.asking_posts = true;
        self.request(
            Pending::WebhookPosts,
            Request::GetWebhookPosts(pb::GetWebhookPosts {}),
        );
    }

    /// Queues the posts given to relay (each is this device's to send for
    /// a minute): those of webhooks this member may relay, in their own
    /// channel, and not queued already.
    pub(crate) fn take_posts(&mut self, posts: Vec<pb::WebhookPost>) {
        self.messages.asking_posts = false;
        self.messages.posts_more = posts.len() >= WEBHOOK_POSTS_PAGE;
        let me = self.identity();
        let given = posts.len().min(WEBHOOK_POSTS_PAGE);
        self.messages.posts_until =
            self.messages.posts_until.max(self.out.clock.now_ms) + given as u64 * POST_MS;
        let since = self.stay_since().unwrap_or(0);
        let mut touched = BTreeSet::new();
        for post in posts.into_iter().take(given) {
            let Some(community) = &self.replay.community else {
                break;
            };
            let ours = community
                .webhooks
                .get(&post.webhook)
                .is_some_and(|w| w.channel == post.channel)
                && self.opening(post.channel).is_none()
                && !self.waits_for_owner(post.channel)
                && community.may_relay(&me, post.webhook, self.out.clock.now);
            if !ours {
                continue;
            }
            let queue = self.outbox.queues.entry(post.channel).or_default();
            let queued = queue.iter().any(
                |o| matches!(o, Outgoing::Text(t) if t.relay.is_some_and(|(_, id)| id == post.id)),
            );
            if !queued {
                queue.push_back(Outgoing::Text(Queued {
                    lasting: Lasting::text(community.message_timer),
                    ..Queued::relaying(&post, since)
                }));
                touched.insert(post.channel);
            }
        }
        for channel in touched {
            self.sync_channel(channel);
        }
        if std::mem::take(&mut self.messages.posts_again) {
            self.ask_posts();
        }
    }

    /// A relayed post was sent or given up: once none is left queued after
    /// a full page, the next page is asked for.
    pub(crate) fn relayed_one(&mut self) {
        let left = self.outbox.queues.values().any(|queue| {
            queue
                .iter()
                .any(|o| matches!(o, Outgoing::Text(t) if t.relay.is_some()))
        });
        if self.messages.posts_more && !left {
            self.messages.posts_more = false;
            self.ask_posts();
        }
    }

    /// Asks for `channel`'s newest page, and further back while what came
    /// shows less than a page ([`Engine::read_back`]).
    pub(crate) fn ask_newest(&mut self, channel: Id) {
        self.read_what_was_there(channel);
        self.ask_back(channel, 0, HISTORY_PAGE, Back::default());
    }

    /// Asks for the rows a page without them left out.
    pub(crate) fn ask_control_rows(&mut self, channel: Id) {
        self.request(
            Pending::ControlRows { channel },
            Request::GetHistory(pb::GetHistory {
                channel,
                limit: BACK_PAGE,
                control: pb::ControlRows::Only.into(),
                ..Default::default()
            }),
        );
    }

    fn ask_back(&mut self, channel: Id, before: u64, limit: u32, back: Back) {
        self.request(
            Pending::History {
                channel,
                back: Some(back),
            },
            Request::GetHistory(pb::GetHistory {
                channel,
                before,
                limit,
                deleted_roots: true,
                control: pb::ControlRows::Without.into(),
                ..Default::default()
            }),
        );
    }

    /// Reads a page of `channel` on the way back from its newest message:
    /// messages that show nothing (keys told, keyrings asked for) are
    /// stored among the others and must not stand for them. A server from
    /// 0.10 on leaves them out; past those of an older one, or deletions,
    /// it reads on, and notes where nothing shows, to go past that at once
    /// from then on.
    pub(crate) fn read_back(&mut self, channel: Id, page: pb::Messages, mut back: Back) {
        let pb::Messages {
            messages,
            control_apart,
            ..
        } = page;
        let slot = self.slot_of(channel);
        let slot = slot.and_then(|slot| self.groups.slots.get(&slot));
        if slot.is_none_or(|s| s.group.is_none()) {
            // Nothing opens, so this says nothing of what is there: it is
            // read once the channel is ready again.
            self.history(channel, messages);
            return;
        }
        // Only of these is it sure that they show nothing, whatever this
        // device knows by now.
        let empty = messages.iter().all(|m| m.control || m.deletion);
        if control_apart && back.pages == 0 {
            self.ask_control_rows(channel);
        }
        let limit = if back.pages == 0 {
            HISTORY_PAGE
        } else {
            BACK_PAGE
        };
        let full = messages.len() >= limit as usize;
        let ids: Vec<u64> = messages.iter().map(|m| m.id).collect();
        let (oldest, newest) = (ids.iter().min().copied(), ids.iter().max().copied());
        back.newest = back.newest.max(newest);
        let shown = self.take_history(channel, messages).shown;
        back.shown += shown;
        back.pages += 1;
        if let (Some(newest), Some(oldest)) = (newest, oldest) {
            back.empty = match back.empty {
                _ if shown > 0 || !empty => None,
                None => Some((newest.saturating_add(1), oldest)),
                Some((before, _)) => Some((before, oldest)),
            };
        }
        let mut next = oldest;
        let known = self.messages.channels.entry(channel).or_default().empty;
        if let (Some(before), Some((top, end))) = (&mut next, known)
            && (end.saturating_add(1)..=top).contains(before)
        {
            back.empty = Some((back.empty.map_or(top, |(b, _)| b.max(top)), end));
            *before = end;
        }
        if let Some((before, oldest)) = back.empty
            && known.is_none_or(|(b, o)| before.saturating_sub(oldest) > b.saturating_sub(o))
        {
            self.messages.channels.entry(channel).or_default().empty = back.empty;
            self.keep(Keep::Soon);
        }
        let short = back.shown < HISTORY_PAGE as usize && back.pages < BACK_PAGES;
        match next {
            Some(before) if full && short => self.ask_back(channel, before, BACK_PAGE, back),
            _ => {
                self.messages
                    .channels
                    .entry(channel)
                    .or_default()
                    .newest_read = true;
                self.out.tell(Event::HistoryRead {
                    channel,
                    newest: back.newest,
                });
                self.newest_was_read(channel, false, !full);
            }
        }
    }

    /// Opens a page of `channel`'s history (any thread, pin lists or ids
    /// asked for) and shows what it holds.
    pub(crate) fn history(&mut self, channel: Id, messages: Vec<pb::StoredMessage>) -> PageRead {
        let newest = messages.iter().map(|m| m.id).max();
        let read = self.take_history(channel, messages);
        self.out.tell(Event::HistoryRead { channel, newest });
        read
    }

    fn take_history(&mut self, channel: Id, messages: Vec<pb::StoredMessage>) -> PageRead {
        let newest = messages.iter().map(|m| m.id).max();
        let written = messages.iter().map(written_at).max();
        let read = self.read_page(channel, messages);
        // What this device reads from here on, it hears the deletion of.
        let ch = self.messages.channels.entry(channel).or_default();
        ch.written_at = ch.written_at.max(written.unwrap_or(0));
        if ch.heard_deletions.is_none() {
            ch.heard_deletions = Some(newest.unwrap_or(0));
            ch.deletions_from = newest.unwrap_or(0);
            ch.deletions_caught_up = true;
        }
        read
    }

    pub(crate) fn read_page(&mut self, channel: Id, messages: Vec<pb::StoredMessage>) -> PageRead {
        let stay = self.stay_since().unwrap_or(0);
        let slot = self.slot_of(channel);
        let Some(group) = slot
            .and_then(|slot| self.groups.slots.get_mut(&slot))
            .and_then(|s| s.group.as_mut())
        else {
            return PageRead {
                unopened: !messages.is_empty(),
                ..Default::default()
            };
        };
        let community = self.replay.community.as_ref();
        let own = self.keys.identity.public();
        let clock = self.session.server_clock().at(self.out.clock.now);
        let now_epoch = group.channel_epoch(channel);
        let reads = community.is_some_and(|c| {
            c.channel_permissions(&own, channel, self.out.clock.now)
                .contains(Permissions::READ_MESSAGE_HISTORY)
        });
        let ch = self.messages.channels.entry(channel).or_default();
        let mut keys_said = Vec::new();
        let mut unopened = false;
        let mut shown = 0;
        // Opened texts and pin lists, shown once the page is read.
        let mut pages = Vec::new();
        // Some text was sealed before this device's oldest key, so only
        // another member's keyring opens it.
        let mut missing_older = false;
        // The newest past epoch whose keys, held or offered, none
        // confirmed, failed to open a text stored at that epoch: a keyring
        // may have carried a wrong key, so the keys up to it are asked for
        // again.
        let mut wrong_key: Option<u64> = None;
        // The members whose keyrings offered the keys that failed.
        let mut failed_from = BTreeSet::new();
        // Keyring requests in this page, and the requests already answered
        // in it (by the seal key and the device each answer names), and by
        // whom.
        let mut requests = Vec::new();
        let mut answered = Vec::new();
        // Heads the texts gossiped, checked once the page is shown.
        let mut heads = Vec::new();
        let mut carried_keys = Vec::new();
        let mut profiles = Vec::new();
        let mut seen_before = Vec::new();
        for m in messages {
            if ch.seen.contains(&m.id) {
                shown += usize::from(!m.control && !m.deletion);
                // It may have been seen while this device's text still waited.
                let unread = |t: &SentText| t.unread && (t.channel, t.id) == (channel, m.id);
                if self.messages.sent.iter().any(unread)
                    && let Ok(o) = group.open_history(&m.envelope, m.epoch)
                    && o.channel == channel
                {
                    seen_before.push((m, o));
                }
                continue;
            }
            if let Ok(hash) = <[u8; 32]>::try_from(m.deleted_hash.as_slice()) {
                shown += 1;
                self.out.tell(Event::DeletedRoot {
                    channel,
                    id: m.id,
                    hash,
                    server_time: m.server_time,
                    replies: m.replies,
                    last_reply_at: m.last_reply_at,
                    last_reply: m.last_reply,
                });
                continue;
            }
            if !apart::is_of_some_key(&m) {
                self.divergence
                    .read_unsettled(&m, None, &own, &self.replay.log);
                if !m.control {
                    unopened = true;
                    shown += 1;
                }
                continue;
            }
            if m.control {
                self.divergence
                    .read_unsettled(&m, None, &own, &self.replay.log);
                // A request made while no reader was online waits here
                // for one to come.
                if let Ok(o) = group.open(&m.envelope)
                    && o.channel == channel
                    && sent_by_member(community, &o, m.server_time)
                {
                    carried_keys.push(CarriedNamesKeys::of(&o));
                    match &o.content.kind {
                        Some(pb::content::Kind::KeyringRequest(_)) => {
                            // Copies others store count against whoever
                            // made it.
                            if clock.saturating_sub(m.server_time) <= KEYRING_REQUEST_FRESH
                                && first_opening(
                                    ch,
                                    &mut self.messages.opened_recent,
                                    channel,
                                    o.body_id,
                                    FirstOpening::of(&o, m.id, stay),
                                )
                            {
                                requests.push((m.id, o));
                            }
                        }
                        Some(pb::content::Kind::KeyringDelivery(d)) => {
                            answered.push((d.clone(), o.identity));
                        }
                        Some(pb::content::Kind::Measurements(r)) => {
                            self.presence.measured.take(
                                o.device,
                                r,
                                m.server_time,
                                self.out.clock.now,
                            );
                        }
                        Some(
                            kind @ (pb::content::Kind::KeysTold(_)
                            | pb::content::Kind::KeysWanted(_)),
                        ) => {
                            let by = (o.device, o.identity, o.epoch);
                            keys_said.push(((m.id, m.server_time), by, kind.clone()));
                        }
                        _ => {}
                    }
                }
                continue;
            }
            let mut marked = apart::Unopened::of(group, &m);
            if let Some(text) = &mut marked {
                text.key = match self
                    .groups
                    .channels
                    .entry(channel)
                    .or_default()
                    .groups
                    .stays_key_of(m.id)
                {
                    apart::TextKey::Unknown => self.groups.told.find(channel, text),
                    known => known,
                };
            }
            let over = |t: &&mut apart::Unopened| now_epoch.is_some_and(|now| t.epoch < now);
            let told = marked.as_mut().filter(over).map(|t| &mut t.key);
            let opened = match told {
                Some(told @ &mut apart::TextKey::Told(key, from)) => {
                    let opened = group.open_told(&m.envelope, m.epoch, &key, from);
                    if opened.is_ok() && group.holds_key(channel, m.epoch, &key) {
                        self.groups.told.done_with(channel, m.epoch, &key);
                    }
                    if matches!(opened, Err(EncryptionError::BadMessage)) {
                        // No other key opens what is marked with this one.
                        *told = apart::TextKey::Useless;
                    }
                    opened
                }
                _ => group.open_history(&m.envelope, m.epoch),
            };
            match marked {
                Some(text) if opened.is_err() => {
                    _ = self
                        .groups
                        .channels
                        .entry(channel)
                        .or_default()
                        .groups
                        .stays_unopened(m.id, text, reads)
                }
                _ => self
                    .groups
                    .channels
                    .entry(channel)
                    .or_default()
                    .groups
                    .stays_done_with(m.id),
            }
            let o = match opened {
                // Sealed in another channel of the same group: the server
                // moved it.
                Ok(o) if o.channel != channel || !sent_by_member(community, &o, m.server_time) => {
                    self.groups
                        .channels
                        .entry(channel)
                        .or_default()
                        .groups
                        .missing_done_with(m.id);
                    continue;
                }
                Ok(o) => o,
                Err(EncryptionError::NoEpochKey(epoch)) => {
                    self.divergence
                        .read_unsettled(&m, None, &own, &self.replay.log);
                    if group
                        .keys_unbroken_since(channel)
                        .is_none_or(|oldest| epoch < oldest)
                    {
                        missing_older = true;
                    }
                    if !m.pins && now_epoch.is_some_and(|now| epoch < now) {
                        self.groups
                            .channels
                            .entry(channel)
                            .or_default()
                            .groups
                            .missing_note(m.id, epoch, false);
                    }
                    unopened = true;
                    shown += 1;
                    continue;
                }
                Err(EncryptionError::BadMessage) => {
                    self.divergence
                        .read_unsettled(&m, None, &own, &self.replay.log);
                    if now_epoch.is_some_and(|now| m.epoch < now)
                        && may_lack_key(group, channel, &m)
                    {
                        wrong_key = wrong_key.max(Some(m.epoch));
                        failed_from.extend(group.vouchers(channel, m.epoch));
                        if !m.pins {
                            self.groups
                                .channels
                                .entry(channel)
                                .or_default()
                                .groups
                                .missing_note(m.id, m.epoch, true);
                        }
                    } else {
                        // No key a keyring brings opens it.
                        self.groups
                            .channels
                            .entry(channel)
                            .or_default()
                            .groups
                            .missing_done_with(m.id);
                    }
                    unopened = true;
                    shown += 1;
                    continue;
                }
                Err(_) => {
                    self.divergence
                        .read_unsettled(&m, None, &own, &self.replay.log);
                    unopened = true;
                    shown += 1;
                    continue;
                }
            };
            ch.seen.insert(m.id);
            self.groups
                .channels
                .entry(channel)
                .or_default()
                .groups
                .missing_opened(m.id, self.out.clock.now_ms);
            self.divergence
                .read_unsettled(&m, Some(&o), &own, &self.replay.log);
            let opening = FirstOpening::of(&o, m.id, stay);
            if !first_opening(
                ch,
                &mut self.messages.opened_recent,
                channel,
                o.body_id,
                opening,
            ) {
                continue;
            }
            carried_keys.push(CarriedNamesKeys::of(&o));
            if !o.profile.is_empty() || !o.sealed_profile.is_empty() {
                let profile = (o.profile.clone(), o.sealed_profile.clone());
                profiles.push((o.identity, profile, m.server_time, o.gossip.clone()));
            }
            if let Some(gossip) = o.gossip.clone() {
                heads.push((m.id, o.device, gossip, m.server_time));
            }
            pages.push((m, o));
        }
        if group.took_offered() {
            // A reload would have to ask for these keys again, and nobody
            // may be there, or allowed, to give them.
            self.keep(Keep::Now);
        }
        for (m, o) in seen_before {
            self.is_what_was_there(&m, &o);
        }
        pages.sort_by_key(|(m, _)| m.id);
        let mut pins_counted = false;
        let me = self.identity();
        for (m, o) in pages {
            if let Some(pb::content::Kind::Pins(list)) = &o.content.kind {
                pins_counted |= self.pins_seen(channel, m.id, o.identity, list);
            } else if self.is_gone(&m, &o) {
                self.delete_gone(&m, &o);
                shown += 1;
            } else if let Some(mut message) = self.opened_content(&m, &o, true) {
                if message.sender == me && message.counts_for_slow_mode(&m) {
                    self.sent_at(channel, m.server_time);
                }
                message.held =
                    self.automod_hold_post(&message.sender, channel, &message.title, &message.text);
                self.seen_from(&message.sender);
                shown += 1;
                self.out.tell(Event::Message(Box::new(message)));
            }
        }
        for keys in carried_keys {
            self.offer_carried_names_keys(channel, &keys);
        }
        for (member, (plain, sealed), server_time, head) in profiles {
            let head = head.as_ref();
            let written = names::behind::Written { server_time, head };
            self.offer_profile(&member, &plain, &sealed, &written);
        }
        for (id, device, gossip, server_time) in heads {
            self.heard(channel, id, device, gossip, server_time);
        }
        let newest = slot.map_or(0, |s| self.slot_newest(s));
        for (id, request) in requests {
            let answers =
                |(d, by): &(pb::KeyringDelivery, PublicKey)| missing_keys::answers(&request, d, by);
            if !answered.iter().any(answers) {
                self.keyring_content(channel, id, &request, newest, false);
            }
        }
        keys_said.sort_by_key(|((id, _), ..)| *id);
        for (id, by, kind) in keys_said {
            self.keys_said(channel, id, by, &kind);
        }
        let now = self.now_in(channel);
        let kept = self.groups.channels.entry(channel).or_default();
        kept.groups.stays_ask_soon(now);
        self.ask_keyring(channel, missing_older, wrong_key, failed_from);
        PageRead {
            pins_counted,
            unopened,
            shown,
        }
    }

    /// What an opened, non-control message shows: a text, placed by its
    /// sealed thread, a reaction or an edit ([`rich::shown`]), or
    /// nothing. A pin list is taken in as one.
    pub(crate) fn opened_content(
        &mut self,
        m: &pb::StoredMessage,
        o: &Opened,
        history: bool,
    ) -> Option<Message> {
        if let Some(pb::content::Kind::Pins(list)) = &o.content.kind {
            self.pins_seen(m.channel, m.id, o.identity, list);
            return None;
        }
        self.own_change_heard(m, o);
        self.deleted_one_came(m, o);
        let shown = rich::shown(&o.content)?;
        if let (rich::Kind::Deletion { target }, Some(of)) = (&shown.kind, shown.target_ref) {
            self.heard_deletion(m.channel, m.id, (*target, of), &o.identity);
        }
        match (&shown.kind, shown.target_ref) {
            (rich::Kind::Deletion { .. }, Some(reference)) if o.identity == self.identity() => {
                if self.forget_sent(m.channel, &reference)
                    && let rich::Kind::Deletion { target } = shown.kind
                {
                    self.out.tell(Event::DeletionKept {
                        channel: m.channel,
                        id: target,
                    });
                }
            }
            (rich::Kind::Deletion { .. }, _) => {}
            // The server takes a message that deletes from those who may
            // not send now, so it says nothing else.
            _ if m.deletion => return None,
            _ => {}
        }
        // A bot is no other person: whoever runs it may be one already.
        let of_bot = |c: &Community| c.is_bot(&o.identity);
        if o.identity != self.identity() && !self.replay.community.as_ref().is_some_and(of_bot) {
            self.session
                .server_clock_mut()
                .signed(o.identity, o.sent_at);
        }
        let at = Sent {
            channel: m.channel,
            id: m.id,
            sender: o.identity,
            device: o.device,
            sent_at: o.sent_at,
            server_time: m.server_time,
            disappears_after: o.disappears_after,
            nonce: o.nonce.clone(),
            hash: o.id,
        };
        let mut message = Message::new(at, shown, history);
        message.replies = m.replies;
        message.last_reply_at = m.last_reply_at;
        message.last_reply = m.last_reply;
        if let Some(pb::content::Kind::Text(t)) = &o.content.kind {
            message.thread = match t.thread {
                0 => None,
                // A reference without its root's hash can be shown under no
                // root.
                id => Some(ThreadRef {
                    id,
                    hash: t.thread_hash.as_slice().try_into().ok()?,
                }),
            };
            if message.thread.is_none() && self.is_forum(m.channel) {
                message.title = t.title.chars().take(MAX_TITLE).collect();
            }
            message.webhook = self.webhook_shown(m.channel, &o.identity, t, m.server_time);
            message.webhook_gone = t.webhook.is_some() && message.webhook.is_none();
            message.command.clone_from(&t.command);
            // Never later than what it is sealed with.
            if t.first_sent_at < o.sent_at {
                message.first_sent_at = t.first_sent_at;
            }
        }
        Some(message)
    }

    /// This member deleted the message with ref `reference`, here or on
    /// another device: no try of it still queued here goes out, nor again
    /// after a split that dropped it. One already on its way goes; every
    /// app that saw the deletion knows it by its ref. Nor does an edit of
    /// it: answers whether the server may keep one ([`Engine::drop_edits`]).
    pub(crate) fn forget_sent(&mut self, channel: Id, reference: &[u8; 16]) -> bool {
        let me = self.identity();
        let named =
            |send_id: &[u8; 16]| moose_e2ee::encryption::message_ref(&me, send_id) == *reference;
        self.messages.sent.retain(|t| !named(&t.text.send_id));
        self.drop_queued(channel, |t| named(&t.send_id));
        let edits = |t: &Queued| t.edits().is_some_and(|(_, of)| of == *reference);
        let left = self.drop_edits(channel, edits);
        // A deletion of it alone that waits here has nothing left to do.
        let queue = self.outbox.queues.get(&channel);
        let waits = |o: &Outgoing| matches!(o, Outgoing::Text(t) if edits(t));
        if queue.is_none_or(|q| !q.iter().any(waits)) {
            self.drop_queued(
                channel,
                |t| matches!(t.deletes[..], [(_, of)] if of == *reference),
            );
        }
        left
    }

    /// Takes in pin list `id` from `sender`: shown when its sender may
    /// manage messages in the channel by the log as replayed now, it is
    /// well formed, and it is newer than the list shown. True when it
    /// counted (shown, or older than the one shown).
    pub(crate) fn pins_seen(
        &mut self,
        channel: Id,
        id: u64,
        sender: PublicKey,
        list: &pb::PinList,
    ) -> bool {
        let may = self.replay.community.as_ref().is_some_and(|c| {
            c.channel_permissions(&sender, channel, self.out.clock.now)
                .contains(Permissions::MANAGE_MESSAGES)
        });
        let pins: Option<Vec<ThreadRef>> = list
            .messages
            .iter()
            .map(|p| {
                Some(ThreadRef {
                    id: p.id,
                    hash: p.hash.as_slice().try_into().ok()?,
                })
            })
            .collect();
        let (true, Some(pins)) = (may && list.messages.len() <= MAX_PINS, pins) else {
            return false;
        };
        let ch = self.messages.channels.entry(channel).or_default();
        if ch.pins.as_ref().is_some_and(|(shown, _)| *shown >= id) {
            return true;
        }
        ch.pins = Some((id, pins.clone()));
        self.out.tell(Event::Pins {
            channel,
            pins,
            by: Some(sender),
            id,
        });
        true
    }
}
