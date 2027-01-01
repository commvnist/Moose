//! The engine's part in messages: what it lends them, and what the app asks
//! of moderation.

use std::collections::BTreeMap;

use moose_core::keys::PublicKey;
use moose_proto::v1 as pb;

use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::messages::moderation::{self, Filing};
use crate::messages::{Around, Messages};
use crate::out::{Clock, Out};
use crate::session::Session;
use crate::{Engine, Id, Keys};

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
        let slots = &self.groups.slots;
        moderation::report_message(&mut self.out, filing, messages, |channel, envelope| {
            let s = slots.get(&around.seen.slot_of(channel)?)?;
            [s.group.as_ref(), s.previous.as_ref()]
                .into_iter()
                .flatten()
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
        let slots: &BTreeMap<_, _> = &self.groups.slots;
        around.reports(
            &mut self.out,
            &self.keys.device,
            listed,
            |channel, envelope| {
                let s = slots.get(&around.seen.slot_of(channel)?)?;
                s.group.as_ref()?.open(envelope).ok()
            },
        );
    }
}
