//! Moderation on this device: automod and slow mode before sending,
//! automod on what arrives, reports filed to moderators, and reports
//! opened and checked for a moderator.
//!
//! Automod rules and slow mode are in the community's log, so every
//! member's device applies the same ones. A report is sealed to each
//! moderator device's report key; the server stores it without knowing
//! who filed it, and the moderator's device checks the message it
//! carries against the server's record of that message.

use std::collections::BTreeMap;

use comvoip_core::community::{Id, VERIFICATION_WAIT_SECONDS, Verification};
use comvoip_core::encryption::{VerifiedSealed, verify_sealed};
use comvoip_core::keys::PublicKey;
use comvoip_core::permissions::Permissions;
use comvoip_core::report::{self, Listed, MAX_COMMENT, MAX_COPIES};
use comvoip_core::wait;
use comvoip_proto::v1::{self as pb, client_frame::Request};

use crate::{Engine, Event, Pending};

/// Moderation state of one engine.
#[derive(Debug, Default)]
pub(crate) struct Moderation {
    /// This device's report key was sent on this connection.
    key_sent: bool,
    /// Open reports were asked for on this connection.
    reports_asked: bool,
    /// When this identity's last text in each channel was stored, Unix
    /// seconds, by what this device saw.
    last_sent: BTreeMap<Id, u64>,
}

/// A report being filed: the message, and what the reporter said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Filing {
    pub(crate) channel: Id,
    message: u64,
    reason: pb::ReportReason,
    comment: String,
}

/// A report as a moderator sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub id: u64,
    pub channel: Id,
    pub message: u64,
    /// When it was filed, Unix seconds.
    pub created_at: u64,
    pub reason: pb::ReportReason,
    pub comment: String,
    /// The reported message, once it checks out against the server's
    /// record of it; `None` where it doesn't (the reason is in `problem`).
    pub reported: Option<Reported>,
    pub problem: Option<String>,
}

/// The message a report carries, verified as its author signed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reported {
    pub sender: PublicKey,
    pub device: PublicKey,
    pub sent_at: u64,
    /// A forum post's title; empty for none.
    pub title: String,
    pub text: String,
    /// For a reported edit: the id and reference of the message it
    /// claims to change, which a moderator deletes with it only after
    /// checking it is the same sender's.
    pub edits: Option<(u64, [u8; 16])>,
}

impl Moderation {
    /// Forgets what a connection asked, when it drops.
    pub(crate) fn disconnected(&mut self) {
        self.key_sent = false;
        self.reports_asked = false;
    }
}

impl Engine {
    /// Why `text` from this member may not be sent in `channel` now, if
    /// it may not: an automod rule it matches, or slow mode.
    pub(crate) fn refuse_text(&self, channel: Id, text: &str) -> Option<String> {
        if let Some(why) = self.automod_refusal(channel, text) {
            return Some(why);
        }
        let wait = self.slowmode_wait(channel);
        (wait > 0).then(|| {
            format!(
                "Slow mode is on here. You can send again {}.",
                wait::after(wait)
            )
        })
    }

    /// Why `text` may not be sent in `channel` under the automod rules
    /// now, if it may not. Checked again before a queued text is sealed,
    /// since a rule may have come meanwhile; slow mode is not, because a
    /// text resent after a lost answer may already be stored, and the
    /// server takes that one again by its send id before judging slow mode.
    pub(crate) fn automod_refusal(&self, channel: Id, text: &str) -> Option<String> {
        let c = self.community.as_ref()?;
        let rule = c.automod_match(&self.identity(), channel, text)?;
        Some(format!(
            "This message wasn't sent: it matches this server's rule \"{rule}\"."
        ))
    }

    /// Seconds this member must still wait to send text in `channel`
    /// under its slow mode; 0 when they may send.
    pub fn slowmode_wait(&self, channel: Id) -> u64 {
        let (Some(c), Some(&last)) = (
            self.community.as_ref(),
            self.moderation.last_sent.get(&channel),
        ) else {
            return 0;
        };
        c.slowmode_wait(&self.identity(), channel, last, self.now)
    }

    /// Seconds until the wait verification level stops holding this
    /// member back; 0 when it doesn't hold them back.
    pub fn verification_wait(&self) -> u64 {
        let Some(c) = &self.community else { return 0 };
        let me = self.identity();
        if c.verification != Verification::Wait || !c.is_unverified(&me, self.now) {
            return 0;
        }
        c.members.get(&me).map_or(0, |m| {
            m.joined_at
                .saturating_add(VERIFICATION_WAIT_SECONDS)
                .saturating_sub(self.now)
        })
    }

    /// When (Unix ms) the wait level stops holding this member back, so
    /// the view is shown again then; None when it doesn't hold them back.
    pub(crate) fn verification_wakeup(&self) -> Option<u64> {
        let wait = self.verification_wait();
        (wait > 0).then(|| (self.now + wait) * 1000)
    }

    /// Notes a text of this identity's stored at `server_time`.
    pub(crate) fn sent_at(&mut self, channel: Id, server_time: u64) {
        let last = self.moderation.last_sent.entry(channel).or_default();
        *last = (*last).max(server_time);
    }

    /// The automod rule a text from `sender` in `channel` matches, if any:
    /// such a text is hidden until someone chooses to show it.
    pub fn automod_hold(&self, sender: &PublicKey, channel: Id, text: &str) -> Option<String> {
        self.community
            .as_ref()?
            .automod_match(sender, channel, text)
            .map(str::to_owned)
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
        self.automod_hold(sender, channel, title)
            .or_else(|| self.automod_hold(sender, channel, body))
    }

    /// Publishes this device's report key, once per connection.
    pub(crate) fn publish_report_key(&mut self) {
        if self.moderation.key_sent {
            return;
        }
        self.moderation.key_sent = true;
        let key = report::report_key(&self.keys.device);
        self.request(
            Pending::ReportKey,
            Request::SetReportKey(pb::SetReportKey { key: Some(key) }),
        );
    }

    /// Whether this member holds Manage Messages in any channel now.
    pub fn moderates(&self) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        let me = self.identity();
        c.channels.keys().any(|&ch| {
            c.channel_permissions(&me, ch, self.now)
                .contains(Permissions::MANAGE_MESSAGES)
        })
    }

    /// Asks for the open reports this device holds a copy of, once per
    /// connection unless `again`; they come as [`Event::Reports`].
    pub fn fetch_reports(&mut self, again: bool) {
        if !self.signed_in || !self.moderates() || (self.moderation.reports_asked && !again) {
            return;
        }
        self.moderation.reports_asked = true;
        self.request(Pending::Reports, Request::GetReports(pb::GetReports {}));
    }

    /// Closes a report for every moderator.
    pub fn close_report(&mut self, id: u64, now_ms: u64) {
        self.set_time(now_ms);
        self.request(
            Pending::CloseReport,
            Request::CloseReport(pb::CloseReport { id }),
        );
    }

    /// Reports message `message` of `channel` to the channel's moderators.
    /// Answers [`Event::Reported`], or a failure for the channel.
    pub fn report(
        &mut self,
        channel: Id,
        message: u64,
        reason: pb::ReportReason,
        comment: &str,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        if comment.chars().count() > MAX_COMMENT {
            return self.fail(
                Some(channel),
                format!("Keep the reason under {MAX_COMMENT} characters."),
            );
        }
        let filing = Filing {
            channel,
            message,
            reason,
            comment: comment.to_owned(),
        };
        // The message as stored, to carry its sealed bytes: asked by id,
        // so a reply in a thread is found too (a server that predates ids
        // answers by `before`, which finds top-level messages).
        self.request(
            Pending::ReportMessage(filing),
            Request::GetHistory(pb::GetHistory {
                channel,
                before: message.saturating_add(1),
                limit: 1,
                ids: vec![message],
                ..Default::default()
            }),
        );
    }

    /// The reported message came: its sealed bytes are opened with the
    /// channel's keys, then the moderators' keys asked for.
    pub(crate) fn report_message(&mut self, filing: Filing, messages: Vec<pb::StoredMessage>) {
        let stored = messages.into_iter().find(|m| {
            m.id == filing.message && m.channel == filing.channel && !m.control && !m.pins
        });
        let sealed = stored.and_then(|m| {
            let slot = self.slot_of(filing.channel)?;
            let s = self.slots.get(&slot)?;
            [s.group.as_ref(), s.previous.as_ref()]
                .into_iter()
                .flatten()
                .find_map(|g| g.sealed_plaintext(&m.envelope).ok())
        });
        let Some(sealed) = sealed else {
            return self.fail(
                Some(filing.channel),
                "This message can't be reported from this device: it isn't stored here any more, or this device can't open it.",
            );
        };
        let channel = filing.channel;
        self.request(
            Pending::ReportKeys(filing, sealed),
            Request::GetReportKeys(pb::GetReportKeys { channel }),
        );
    }

    /// The moderators' report keys came: the report is sealed to those
    /// this device's own replay shows are moderators' devices here, one
    /// device per moderator first (their newest), then more up to 50.
    pub(crate) fn report_to(&mut self, filing: Filing, sealed: Vec<u8>, keys: Vec<pb::Signed>) {
        let Some(c) = &self.community else { return };
        let mut by_moderator: BTreeMap<PublicKey, Vec<(u64, PublicKey, [u8; 32])>> =
            BTreeMap::new();
        for signed in &keys {
            let Ok((device, seal)) = report::verify_report_key(signed) else {
                continue;
            };
            let owner = c.members.iter().find_map(|(id, m)| {
                let d = m.identity.document();
                d.devices
                    .iter()
                    .find(|x| x.device_key == device && !d.revoked.contains(&device))
                    .map(|x| (*id, x.issued_at))
            });
            let Some((member, issued)) = owner else {
                continue;
            };
            if c.channel_permissions(&member, filing.channel, self.now)
                .contains(Permissions::MANAGE_MESSAGES)
            {
                by_moderator
                    .entry(member)
                    .or_default()
                    .push((issued, device, seal));
            }
        }
        if by_moderator.is_empty() {
            return self.fail(
                Some(filing.channel),
                "No moderator here can receive reports yet, so this wasn't sent.",
            );
        }
        // Every moderator the replay shows here, key or none, so a report
        // that reached only some of them says so.
        let moderators = c
            .members
            .keys()
            .filter(|m| {
                c.channel_permissions(m, filing.channel, self.now)
                    .contains(Permissions::MANAGE_MESSAGES)
            })
            .count();
        for devices in by_moderator.values_mut() {
            devices.sort_by_key(|d| std::cmp::Reverse(d.0));
        }
        let mut chosen = Vec::new();
        let mut round = 0;
        while chosen.len() < MAX_COPIES {
            let before = chosen.len();
            for devices in by_moderator.values() {
                if let Some(d) = devices.get(round)
                    && chosen.len() < MAX_COPIES
                {
                    chosen.push((d.1, d.2));
                }
            }
            if chosen.len() == before {
                break;
            }
            round += 1;
        }
        // One device per moderator comes first, so up to 50 are reached.
        let reached = by_moderator.len().min(MAX_COPIES);
        let body = pb::ReportBody {
            channel: filing.channel,
            message: filing.message,
            sealed_message: sealed,
            reason: filing.reason.into(),
            comment: filing.comment.clone(),
        };
        let copies = chosen
            .iter()
            .map(|(device, seal)| pb::ReportCopy {
                device: device.to_vec(),
                sealed: report::seal(seal, &body),
            })
            .collect();
        let (channel, message) = (filing.channel, filing.message);
        self.request(
            Pending::Report {
                channel,
                message,
                reached,
                moderators,
            },
            Request::SubmitReport(pb::SubmitReport {
                channel,
                message,
                copies,
            }),
        );
    }

    /// The open reports came: each is opened with this device's key and
    /// checked against the server's record of the message it names.
    pub(crate) fn reports(&mut self, listed: Vec<pb::Report>) {
        let reports = listed
            .into_iter()
            .map(|r| {
                let mut report = Report {
                    id: r.id,
                    channel: r.channel,
                    message: r.message,
                    created_at: r.created_at,
                    reason: pb::ReportReason::Other,
                    comment: String::new(),
                    reported: None,
                    problem: None,
                };
                let body = match report::open(&self.keys.device, &r.sealed) {
                    Ok(body) => body,
                    Err(e) => {
                        report.problem = Some(e.to_string());
                        return report;
                    }
                };
                report.reason = body.reason();
                report.comment = body.comment.clone();
                let listed = Listed {
                    channel: r.channel,
                    message: r.message,
                    sender_device: &r.sender_device,
                    epoch: r.epoch,
                };
                let member_device = |identity: &PublicKey, device: &PublicKey| {
                    self.community.as_ref().is_some_and(|c| {
                        c.members.get(identity).is_some_and(|m| {
                            let d = m.identity.document();
                            d.devices.iter().any(|x| x.device_key == *device)
                                || d.revoked.contains(device)
                        })
                    })
                };
                // A message stored sealed has no sending device on record:
                // this device opens the stored envelope itself.
                let verified = if r.sender_device.is_empty() {
                    self.verify_sealed_report(&body, &r)
                } else {
                    report::verify(&body, &listed).map_err(|e| e.to_string())
                };
                match verified {
                    // The certificate needs only its own identity's
                    // signature, so the author is the one this community's
                    // log shows holding that device, never the certificate's
                    // word alone.
                    Ok(checked) if !member_device(&checked.identity, &checked.device) => {
                        report.problem = Some(
                            "Who sent this can't be confirmed: no member here holds the device that signed it."
                                .into(),
                        );
                    }
                    Ok(checked) => {
                        // A reported edit shows its new text.
                        let title = match &checked.content.kind {
                            Some(pb::content::Kind::Text(t)) => t.title.clone(),
                            _ => String::new(),
                        };
                        let text = crate::said(&checked.content).to_owned();
                        let edits = match &checked.content.kind {
                            Some(pb::content::Kind::Edit(e)) => e
                                .target_ref
                                .as_slice()
                                .try_into()
                                .ok()
                                .map(|r| (e.target, r)),
                            _ => None,
                        };
                        report.reported = Some(Reported {
                            sender: checked.identity,
                            device: checked.device,
                            sent_at: checked.sent_at,
                            title,
                            text,
                            edits,
                        });
                    }
                    Err(e) => report.problem = Some(e),
                }
                report
            })
            .collect();
        self.events.push(Event::Reports(reports));
    }

    /// Checks a report of a message stored sealed (decision record 0006):
    /// the body names the listed message, and its copy is the message this
    /// device opens from the stored envelope, word for word, from the same
    /// device at the same epoch.
    fn verify_sealed_report(
        &self,
        body: &pb::ReportBody,
        listed: &pb::Report,
    ) -> Result<VerifiedSealed, String> {
        if body.channel != listed.channel || body.message != listed.message {
            return Err(report::ReportError::Mismatch.to_string());
        }
        let copy = verify_sealed(&body.sealed_message).map_err(|e| e.to_string())?;
        let group = self
            .slot_of(listed.channel)
            .and_then(|slot| self.slots.get(&slot))
            .and_then(|s| s.group.as_ref());
        if listed.envelope.is_empty() {
            return Err(
                "The server didn't send the reported message with this report (too many large ones are open), so who sent it can't be confirmed. Close older reports to see it."
                    .into(),
            );
        }
        let opened = group.and_then(|g| g.open(&listed.envelope).ok()).ok_or(
            "This device can't read the reported message, so who sent it can't be confirmed.",
        )?;
        let same = opened.channel == listed.channel
            && copy.channel == listed.channel
            && opened.identity == copy.identity
            && opened.device == copy.device
            && opened.epoch == copy.epoch
            && opened.sent_at == copy.sent_at
            && opened.content == copy.content;
        if !same {
            return Err(report::ReportError::Mismatch.to_string());
        }
        Ok(copy)
    }
}
