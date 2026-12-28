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
use std::ops::Range;

use moose_core::community::{
    Community, Id, MAX_SLOWMODE_SECONDS, VERIFICATION_WAIT_SECONDS, Verification,
};
use moose_core::encryption::{VerifiedSealed, verify_sealed};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_core::report::{self, Listed, MAX_COMMENT, MAX_COPIES};
use moose_core::wait;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, client_frame::Request};

use crate::{Engine, Event, Pending};

/// The member who wrote the sealed message `sealed`, by the key they hold
/// now: they may have changed it since.
fn author_now(c: &Community, sealed: &[u8]) -> Option<PublicKey> {
    let written = verify_sealed(sealed).ok()?;
    c.member_with_key(&written.identity).ok()
}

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
    /// Where the server's slow mode holds this identity back for longer than
    /// the log here says: since when and until when, by the server's clock, and
    /// as of which entry. The next one may say it too.
    held: BTreeMap<Id, (Range<u64>, u64)>,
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
    /// When it was closed (Unix seconds) and by whom, once it was.
    pub closed: Option<(u64, Option<PublicKey>)>,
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

    #[cfg(test)]
    pub(crate) fn last_sent_in(&self, channel: Id) -> Option<u64> {
        self.last_sent.get(&channel).copied()
    }

    /// What slow mode may still count at `now`, by the server's clock.
    pub(crate) fn save(&self, now: u64) -> Vec<pb::LastSent> {
        self.last_sent
            .iter()
            .filter(|&(_, at)| at.saturating_add(MAX_SLOWMODE_SECONDS.into()) > now)
            .map(|(&channel, &at)| pb::LastSent { channel, at })
            .collect()
    }

    pub(crate) fn restored(last_sent: Vec<pb::LastSent>) -> Self {
        Self {
            last_sent: last_sent.into_iter().map(|l| (l.channel, l.at)).collect(),
            ..Default::default()
        }
    }
}

impl Engine {
    /// Why this member may not send a text in `channel` now under its slow
    /// mode, if they may not.
    pub(crate) fn slowmode_refusal(&self, channel: Id) -> Option<String> {
        let wait = self.slowmode_wait(channel, self.now);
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
    /// under its slow mode at `now` (this device's clock, Unix seconds); 0
    /// when they may send. The engine's own time stands still while nothing is
    /// asked of it.
    pub fn slowmode_wait(&self, channel: Id, now: u64) -> u64 {
        let now = self.server_clock.at(now);
        let held = self.moderation.held.get(&channel);
        // Before it began, a clock was set back since: it says nothing more.
        let held = held.filter(|(at, as_of)| at.contains(&now) && *as_of == self.log_head());
        let held = held.map_or(0, |(at, _)| at.end - now);
        held.max(self.slowmode_here(channel, now))
    }

    /// The same by the log and what this device saw alone, `now` being the
    /// server's time.
    fn slowmode_here(&self, channel: Id, now: u64) -> u64 {
        let last = self.moderation.last_sent.get(&channel);
        self.community.as_ref().zip(last).map_or(0, |(c, &last)| {
            c.slowmode_wait(&self.identity(), channel, last, now)
        })
    }

    /// Notes that slow mode lets this member write in `channel` in `wait`
    /// seconds, as the server just said: another of their devices may have
    /// written there, or this one's clock be wrong.
    pub(crate) fn held_by_slow_mode(&mut self, channel: Id, wait: u64) {
        // It may count more than the log here says yet, but never more than a
        // channel can be set to.
        let wait = wait.min(MAX_SLOWMODE_SECONDS.into());
        let now = self.server_clock.at(self.now);
        let interval = self
            .community
            .as_ref()
            .and_then(|c| c.channels.get(&channel))
            .map_or(0, |c| u64::from(c.slowmode_seconds));
        if wait <= interval {
            self.sent_at(channel, now.saturating_add(wait) - interval.min(now));
        }
        if self.slowmode_here(channel, now) < wait {
            let until = now.saturating_add(wait);
            let held = (now..until, self.log_head());
            self.moderation.held.insert(channel, held);
        }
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

    /// Notes a text of this identity's stored at `server_time`. One noted for
    /// later than now, before a clock was set back, gives way to any other.
    pub(crate) fn sent_at(&mut self, channel: Id, server_time: u64) {
        let now = self.server_clock.at(self.now);
        let last = self.moderation.last_sent.entry(channel).or_default();
        if *last > now {
            *last = 0;
        }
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
        // One's own server passes on nothing of reports.
        if self.moderation.key_sent || self.is_relayed() {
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
        if self.is_relayed() && !again {
            return;
        }
        self.moderation.reports_asked = true;
        self.request(
            Pending::Reports,
            Request::GetReports(pb::GetReports { closed: true }),
        );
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
        self.news();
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
    /// Who wrote the message isn't one of them.
    pub(crate) fn report_to(&mut self, filing: Filing, sealed: Vec<u8>, keys: Vec<pb::Signed>) {
        let Some(c) = &self.community else { return };
        let author = author_now(c, &sealed);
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
            if Some(member) != author
                && c.channel_permissions(&member, filing.channel, self.now)
                    .contains(Permissions::MANAGE_MESSAGES)
            {
                by_moderator
                    .entry(member)
                    .or_default()
                    .push((issued, device, seal));
            }
        }
        if by_moderator.is_empty() {
            let alone = author.is_some_and(|a| {
                c.channel_permissions(&a, filing.channel, self.now)
                    .contains(Permissions::MANAGE_MESSAGES)
            });
            return self.fail(
                Some(filing.channel),
                if alone { "No moderator but who wrote this message can receive reports here yet, so this wasn't sent." } else { "No moderator here can receive reports yet, so this wasn't sent." },
            );
        }
        // Every moderator the replay shows here, key or none, so a report
        // that reached only some of them says so.
        let moderators = c
            .members
            .keys()
            .filter(|m| {
                Some(**m) != author
                    && c.channel_permissions(m, filing.channel, self.now)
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

    /// Whether this community's log shows `identity` holding `device`, now
    /// or while they were a member: a report outlives a ban. The log was
    /// checked as it was applied, so its entries are only decoded here.
    fn ever_held(&self, identity: &PublicKey, device: &PublicKey) -> bool {
        use moose_proto::v1::community_entry::Change;
        let Some(c) = &self.community else {
            return false;
        };
        if let Some(m) = c.members.get(identity) {
            let d = m.identity.document();
            return d.devices.iter().any(|x| x.device_key == *device) || d.revoked.contains(device);
        }
        self.log().iter().any(|signed| {
            let document = crate::decode_entry(signed)
                .and_then(|e| match e.change? {
                    Change::Found(f) => f.owner_document,
                    Change::Join(j) => j.identity_document,
                    Change::UpdateIdentity(u) => u.document,
                    Change::RotateIdentity(r) => r.new_document,
                    _ => None,
                })
                .and_then(|d| pb::IdentityDocument::decode(d.body.as_slice()).ok());
            document.is_some_and(|d| {
                d.identity_key == identity.as_bytes()
                    && d.devices.iter().any(|x| {
                        pb::DeviceCertificate::decode(x.body.as_slice())
                            .is_ok_and(|x| x.device_key == device.as_bytes())
                    })
            })
        })
    }

    /// The open reports came: each is opened with this device's key and
    /// checked against the server's record of the message it names. One of
    /// this member's own message is left out: an older app may have sealed
    /// a copy to them all the same.
    pub(crate) fn reports(&mut self, listed: Vec<pb::Report>) {
        let me = self.identity();
        let reports = listed
            .into_iter()
            .filter_map(|r| {
                let mut report = Report {
                    id: r.id,
                    channel: r.channel,
                    message: r.message,
                    created_at: r.created_at,
                    reason: pb::ReportReason::Other,
                    comment: String::new(),
                    reported: None,
                    problem: None,
                    closed: (r.closed_at > 0)
                        .then(|| (r.closed_at, PublicKey::from_bytes(&r.closed_by).ok())),
                };
                let body = match report::open(&self.keys.device, &r.sealed) {
                    Ok(body) => body,
                    Err(e) => {
                        report.problem = Some(e.to_string());
                        return Some(report);
                    }
                };
                let c = self.community.as_ref();
                if c.and_then(|c| author_now(c, &body.sealed_message)) == Some(me) {
                    return None;
                }
                report.reason = body.reason();
                report.comment = body.comment.clone();
                let listed = Listed {
                    channel: r.channel,
                    message: r.message,
                    sender_device: &r.sender_device,
                    epoch: r.epoch,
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
                    Ok(checked) if !self.ever_held(&checked.identity, &checked.device) => {
                        report.problem = Some(
                            "Who sent this can't be confirmed: nobody who is or was a member here holds the device that signed it."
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
                Some(report)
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
