//! The engine's part in messages: what it lends them, the order of what they
//! do together with other modules, what the app asks of moderation, and what
//! the server answers to the requests of messages, reports and posts, with
//! its refusals.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::keys::PublicKey;
use moose_e2ee::encryption::Opened;
use moose_proto::v1 as pb;

use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::messages::channel::ChannelMessages;
use crate::messages::moderation::{self, Filing};
use crate::messages::own_changes::{self, Compared, Late};
use crate::messages::{Around, Messages, pages};
use crate::out::{Clock, Out};
use crate::session::Session;
use crate::*;

/// What messages may see, of the parts of the engine that are lent to them.
fn around<'a>(
    keys: &'a Keys,
    session: &'a Session,
    layout: &'a Layout,
    replay: &'a Replay,
    device: PublicKey,
    clock: Clock,
) -> Around<'a> {
    Around {
        session,
        seen: Seen {
            layout,
            replay,
            me: keys.identity.public(),
            device,
            now: clock.now,
        },
        clock,
    }
}

impl Engine {
    /// What messages are read by.
    fn messages_around(&self) -> Around<'_> {
        around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        )
    }

    /// Messages, to be changed, with what they may see and where what they ask
    /// and tell goes.
    fn messages_parts(&mut self) -> (&mut Messages, Around<'_>, &mut Out) {
        // As [`Engine::messages_around`], field by field, which leaves the
        // messages and the way out free.
        let around = around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        );
        (&mut self.messages, around, &mut self.out)
    }

    /// Each channel's messages, for the Host of divergence, which is handed
    /// the whole engine (docs/adr/0021). Nothing else reads them this way; the
    /// same holds for the three below and for
    /// [`Engine::hosts_posts_wait_for_log`].
    pub(crate) fn hosts_channels(&self) -> &BTreeMap<Id, ChannelMessages> {
        self.messages.lent_channels()
    }

    pub(crate) fn hosts_channels_mut(&mut self) -> &mut BTreeMap<Id, ChannelMessages> {
        self.messages.lent_channels_mut()
    }

    pub(crate) fn hosts_sent(&self) -> &VecDeque<SentText> {
        self.messages.lent_sent()
    }

    pub(crate) fn hosts_sent_mut(&mut self) -> &mut VecDeque<SentText> {
        self.messages.lent_sent_mut()
    }

    /// Has webhook posts asked for once the log is read, for divergence's
    /// Host.
    pub(crate) fn hosts_posts_wait_for_log(&mut self) {
        self.messages.posts.wait_for_log();
    }

    /// Why `text` may not be sent in `channel` under the automod rules
    /// now, if it may not. Checked again before a queued text is sealed,
    /// since a rule may have come meanwhile; slow mode is not, because a
    /// text resent after a lost answer may already be stored, and the
    /// server takes that one again by its send id before judging slow mode.
    pub(crate) fn automod_refusal(&self, channel: Id, text: &str) -> Option<String> {
        self.messages_around().automod_refusal(channel, text)
    }

    /// The automod rule a text from `sender` in `channel` matches, if any:
    /// such a text is hidden until someone chooses to show it.
    pub fn automod_hold(&self, sender: &PublicKey, channel: Id, text: &str) -> Option<String> {
        self.messages_around().automod_hold(sender, channel, text)
    }

    /// The automod rule a message matches, if any: its forum post title
    /// (empty for none) judged apart from its body, so no term matches
    /// across the two.
    pub fn automod_hold_post(
        &self,
        sender: &PublicKey,
        channel: Id,
        title: &str,
        body: &str,
    ) -> Option<String> {
        self.messages_around()
            .automod_hold_post(sender, channel, title, body)
    }

    /// Publishes this device's report key, once per connection.
    pub(crate) fn publish_report_key(&mut self) {
        let around = around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        );
        self.messages
            .publish_report_key(&around, &self.keys.device, &mut self.out);
    }

    /// Whether this member holds Manage Messages in any channel now.
    pub fn moderates(&self) -> bool {
        self.messages_around().moderates()
    }

    /// Asks for the open reports this device holds a copy of, once per
    /// connection unless `again`; they come as [`crate::Event::Reports`].
    pub fn fetch_reports(&mut self, again: bool) {
        let (messages, around, out) = self.messages_parts();
        messages.fetch_reports(&around, out, again);
    }

    /// Closes a report for every moderator.
    pub fn close_report(&mut self, id: u64, now_ms: u64) {
        self.set_time(now_ms);
        moderation::close_report(&mut self.out, id);
    }

    /// Reports message `message` of `channel` to the channel's moderators.
    /// Answers [`crate::Event::Reported`], or a failure for the channel.
    pub fn report(
        &mut self,
        channel: Id,
        message: u64,
        reason: pb::ReportReason,
        comment: &str,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        self.news();
        moderation::report(&mut self.out, channel, message, reason, comment);
    }

    /// The reported message came: its sealed bytes are opened with the
    /// channel's keys, then the moderators' keys asked for.
    pub(crate) fn report_message(&mut self, filing: Filing, messages: Vec<pb::StoredMessage>) {
        let around = around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        );
        let groups = &self.groups;
        moderation::report_message(&mut self.out, filing, messages, |channel, envelope| {
            groups
                .groups_of(around.seen.slot_of(channel)?)
                .find_map(|g| g.sealed_plaintext(envelope).ok())
        });
    }

    /// The moderators' report keys came: the report is sealed to them.
    pub(crate) fn report_to(&mut self, filing: Filing, sealed: Vec<u8>, keys: Vec<pb::Signed>) {
        let (_, around, out) = self.messages_parts();
        around.report_to(out, filing, sealed, keys);
    }

    /// The open reports came: a message stored sealed is opened with the
    /// group its channel has now.
    pub(crate) fn reports(&mut self, listed: Vec<pb::Report>) {
        let around = around(
            &self.keys,
            &self.session,
            &self.layout,
            &self.replay,
            self.device.device_key(),
            self.out.clock,
        );
        let groups = &self.groups;
        around.reports(
            &mut self.out,
            &self.keys.device,
            listed,
            |channel, envelope| {
                let slot = around.seen.slot_of(channel)?;
                groups.group_of(slot)?.open(envelope).ok()
            },
        );
    }

    /// Takes in pin list `id` of `channel` from `sender`, and answers
    /// whether it counted.
    pub(crate) fn pins_seen(
        &mut self,
        channel: Id,
        id: u64,
        sender: PublicKey,
        list: &pb::PinList,
    ) -> bool {
        let (messages, around, out) = self.messages_parts();
        messages.pins_seen(&around.seen, out, channel, id, sender, list)
    }

    /// `o`, stored as `m`, may be an edit or a reaction of this member's, of
    /// this device or another. What is compared comes first, what that lost is
    /// told, and only then is the rest taken in.
    pub(crate) fn own_change_heard(&mut self, m: &pb::StoredMessage, o: &Opened) {
        self.is_what_was_there(m, o);
        // Asked first, as the stay costs a copy.
        let Some(named) = own_changes::own_change(m, o, &self.identity()) else {
            return;
        };
        let here = self.here();
        self.messages
            .own_change_heard(m, o, &named, &here, &mut self.out);
    }

    /// The hub has `text` as message `id` from an earlier try, whose answer
    /// never came: it is read again where it may say otherwise.
    pub(crate) fn was_there(&mut self, channel: Id, id: u64, text: &Queued) {
        if !own_changes::is_compared(text) {
            return;
        }
        let here = self.here();
        let late = self
            .messages
            .was_there(channel, id, text, &here, &mut self.out);
        if let Late::Ask = late {
            self.messages.ask_late(channel, &mut self.out);
        }
    }

    /// Reads those of `channel` that are still to be compared.
    pub(crate) fn read_what_was_there(&mut self, channel: Id) {
        let here = self.here();
        if let Late::Ask = self.messages.read_what_was_there(channel, &here) {
            self.messages.ask_late(channel, &mut self.out);
        }
    }

    /// `o`, stored as `m`, may be one of those: what it lacks is lost.
    pub(crate) fn is_what_was_there(&mut self, m: &pb::StoredMessage, o: &Opened) {
        if o.identity != self.identity() {
            return;
        }
        let here = self.here();
        let compared = self.messages.is_what_was_there(m, o, &here, &mut self.out);
        if let Compared::Lost(text) = compared {
            self.change_was_lost(m.channel, &text);
        }
    }

    /// Asks for webhook posts this device may relay.
    pub(crate) fn ask_posts(&mut self) {
        let (messages, around, out) = self.messages_parts();
        messages.posts.ask(&around, out);
    }

    /// Queues the posts given to relay (each is this device's to send for
    /// a minute): those of webhooks this member may relay, in their own
    /// channel, and not queued already.
    pub(crate) fn take_posts(&mut self, posts: Vec<pb::WebhookPost>) {
        let given = self.messages.posts.came(posts.len(), self.out.clock.now_ms);
        let me = self.identity();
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
            let queued = self.outbox.in_channel(post.channel).any(
                |o| matches!(o, Outgoing::Text(t) if t.relay.is_some_and(|(_, id)| id == post.id)),
            );
            if !queued {
                let relayed = Outgoing::Text(Queued {
                    lasting: Lasting::text(community.message_timer),
                    ..Queued::relaying(&post, since)
                });
                self.outbox.push(post.channel, relayed);
                touched.insert(post.channel);
            }
        }
        for channel in touched {
            self.sync_channel(channel);
        }
        let (messages, around, out) = self.messages_parts();
        messages.posts.ask_again(&around, out);
    }

    /// A relayed post was sent or given up: once none is left queued after
    /// a full page, the next page is asked for.
    pub(crate) fn relayed_one(&mut self) {
        let left = self
            .outbox
            .all()
            .any(|(_, o)| matches!(o, Outgoing::Text(t) if t.relay.is_some()));
        let (messages, around, out) = self.messages_parts();
        messages.posts.relayed_one(left, &around, out);
    }

    pub(crate) fn messages_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::WebhookPosts, Reply::WebhookPosts(p)) => self.take_posts(p.posts),
            (Pending::ReportKey, Reply::Ok(_)) => {}
            (Pending::Reports, Reply::Reports(r)) => self.reports(r.reports),
            (Pending::CloseReport, Reply::Ok(_)) => self.fetch_reports(true),
            (Pending::ReportMessage(filing), Reply::Messages(m)) => {
                self.report_message(filing, m.messages);
            }
            (Pending::ReportKeys(filing, sealed), Reply::ReportKeys(k)) => {
                self.report_to(filing, sealed, k.keys);
            }
            (
                Pending::Report {
                    channel,
                    message,
                    reached,
                    moderators,
                },
                Reply::Ok(_),
            ) => self.out.tell(Event::Reported {
                channel,
                message,
                reached,
                moderators,
            }),
            (Pending::History { channel, back }, Reply::Messages(m)) => match back {
                Some(back) => self.read_back(channel, m, back),
                None => {
                    self.history(channel, m.messages);
                }
            },
            (
                Pending::Posts {
                    channel,
                    before,
                    newest,
                },
                Reply::Messages(m),
            ) => self.posts_page(channel, before, newest, m),
            (
                Pending::Thread {
                    channel,
                    root,
                    before,
                },
                Reply::Messages(m),
            ) => self.thread_page(channel, root, before, m.messages),
            (
                Pending::Headlines {
                    channel,
                    roots,
                    before,
                    page,
                },
                Reply::Messages(m),
            ) => self.headlines_page(channel, roots, before, page, m.messages),
            (Pending::Numbers { channel, ask }, Reply::Messages(m)) => {
                self.numbers_looked_at(channel, ask, &m.messages);
            }
            (Pending::ControlRows { channel }, Reply::Messages(m)) => {
                let more = m.messages.len() >= BACK_PAGE as usize;
                self.groups
                    .notes(channel)
                    .stays_rows_read(&m.messages, more);
                self.read_page(channel, m.messages);
            }
            (
                Pending::Deletions {
                    channel,
                    after,
                    stuck,
                    from,
                },
                Reply::Messages(m),
            ) => self.deletions(channel, m.messages, after, stuck, from),
            (Pending::PinLists { channel, page }, Reply::Messages(m)) => {
                // A full page with none that counts: read further back.
                let asked = pages::pin_page(&m.messages);
                let read = self.history(channel, m.messages);
                self.messages
                    .pin_page_read(channel, page, asked, &read, &mut self.out);
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn messages_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            // Sent again on the next connection.
            Pending::ReportKey => {}
            Pending::Reports | Pending::CloseReport => self.fail(None, e.message),
            Pending::ReportMessage(moderation::Filing { channel, .. })
            | Pending::ReportKeys(moderation::Filing { channel, .. }, _)
            | Pending::Report { channel, .. } => self.fail(Some(channel), e.message),
            // Asked again at the next post's notice or sign-in.
            Pending::WebhookPosts => self.messages.posts.refused(),
            // The slot isn't busy with it: another step may be under way.
            // Of a channel closed to this member the log tells.
            Pending::History { channel, back } => {
                if code != ErrorCode::NotPermitted || self.can_read(channel) {
                    self.fail(Some(channel), e.message);
                }
                if back.is_some() {
                    self.newest_was_read(channel, true, false);
                }
            }
            Pending::Posts {
                channel,
                before,
                newest,
            } => self.out.tell(Event::PostsRead {
                channel,
                before,
                newest,
                next: None,
                posts: Vec::new(),
            }),
            Pending::Thread {
                channel,
                root,
                before,
            } => self.out.tell(Event::ThreadRead {
                channel,
                root,
                before,
                next: None,
                ids: Vec::new(),
                had: Vec::new(),
            }),
            Pending::Headlines { channel, roots, .. } => self.out.tell(Event::HeadlinesRead {
                channel,
                roots,
                whole: false,
            }),
            Pending::Numbers { channel, .. } => self.newest_was_read(channel, true, false),
            // Asked for again on the next connection.
            Pending::PinLists { .. } | Pending::ControlRows { .. } => {}
            Pending::Deletions { channel, from, .. } => {
                if from.is_none() {
                    self.deletions_answered(channel);
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
