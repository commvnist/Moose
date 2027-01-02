//! Moderation on this device: automod before and after sending, reports
//! filed to moderators, and reports opened and checked for a moderator.
//! Slow mode and verification pacing belong to [`crate::outbox`].
//!
//! Automod rules are in the community's log, so every member's device
//! applies the same ones. A report is sealed to each moderator device's
//! report key; the server stores it without knowing who filed it, and the
//! moderator's device checks the message it carries against the server's
//! record of that message.

use std::collections::BTreeMap;

use moose_core::community::{Community, Id};
use moose_core::encryption::{VerifiedSealed, verify_sealed};
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::permissions::Permissions;
use moose_core::report::{self, Listed, MAX_COMMENT, MAX_COPIES};
use moose_e2ee::encryption::Opened;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, client_frame::Request};

use super::library::ReportedNote;
use super::{Around, Messages};
use crate::out::Out;
use crate::{Event, Pending};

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
}

/// A report being filed: the message, and what the reporter said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Filing {
    pub(crate) channel: Id,
    message: u64,
    reason: pb::ReportReason,
    comment: String,
}

#[cfg(test)]
impl Filing {
    /// A report of some message of `channel`.
    pub(crate) fn on(channel: Id) -> Self {
        Self {
            channel,
            message: 1,
            reason: pb::ReportReason::Other,
            comment: String::new(),
        }
    }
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
    /// Of a library's item or version: what it says of it.
    pub library: Option<ReportedNote>,
}

/// What moderation reads: rules and roles by the log.
impl Around<'_> {
    fn community(&self) -> Option<&Community> {
        self.seen.replay.community.as_ref()
    }

    /// Why `text` may not be sent in `channel` under the automod rules
    /// now, if it may not. Checked again before a queued text is sealed,
    /// since a rule may have come meanwhile; slow mode is not, because a
    /// text resent after a lost answer may already be stored, and the
    /// server takes that one again by its send id before judging slow mode.
    pub(crate) fn automod_refusal(&self, channel: Id, text: &str) -> Option<String> {
        let c = self.community()?;
        let rule = c.automod_match(&self.seen.me, channel, text)?;
        Some(format!(
            "This message wasn't sent: it matches this server's rule \"{rule}\"."
        ))
    }

    /// The automod rule a text from `sender` in `channel` matches, if any:
    /// such a text is hidden until someone chooses to show it.
    pub(crate) fn automod_hold(
        &self,
        sender: &PublicKey,
        channel: Id,
        text: &str,
    ) -> Option<String> {
        self.community()?
            .automod_match(sender, channel, text)
            .map(str::to_owned)
    }

    /// The automod rule a message matches, if any: its forum post title
    /// (empty for none) judged apart from its body, so no term matches
    /// across the two.
    pub(crate) fn automod_hold_post(
        &self,
        sender: &PublicKey,
        channel: Id,
        title: &str,
        body: &str,
    ) -> Option<String> {
        self.automod_hold(sender, channel, title)
            .or_else(|| self.automod_hold(sender, channel, body))
    }

    /// Whether this member holds Manage Messages in any channel now.
    pub(crate) fn moderates(&self) -> bool {
        let Some(c) = self.community() else {
            return false;
        };
        let me = self.seen.me;
        c.channels.keys().any(|&ch| {
            c.channel_permissions(&me, ch, self.seen.now)
                .contains(Permissions::MANAGE_MESSAGES)
        })
    }

    /// The moderators' report keys came: the report is sealed to those
    /// this device's own replay shows are moderators' devices here, one
    /// device per moderator first (their newest), then more up to 50.
    /// Who wrote the message isn't one of them.
    pub(crate) fn report_to(
        &self,
        out: &mut Out,
        filing: Filing,
        sealed: Vec<u8>,
        keys: Vec<pb::Signed>,
    ) {
        let Some(c) = self.community() else { return };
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
                && c.channel_permissions(&member, filing.channel, self.seen.now)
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
                c.channel_permissions(&a, filing.channel, self.seen.now)
                    .contains(Permissions::MANAGE_MESSAGES)
            });
            return out.fail(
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
                    && c.channel_permissions(m, filing.channel, self.seen.now)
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
        out.ask(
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
        let Some(c) = self.community() else {
            return false;
        };
        if let Some(m) = c.members.get(identity) {
            let d = m.identity.document();
            return d.devices.iter().any(|x| x.device_key == *device) || d.revoked.contains(device);
        }
        self.seen.replay.log.iter().any(|signed| {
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
    pub(crate) fn reports(
        &self,
        out: &mut Out,
        device: &SigningKey,
        listed: Vec<pb::Report>,
        opens: impl Fn(Id, &[u8]) -> Option<Opened>,
    ) {
        let me = self.seen.me;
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
                let body = match report::open(device, &r.sealed) {
                    Ok(body) => body,
                    Err(e) => {
                        report.problem = Some(e.to_string());
                        return Some(report);
                    }
                };
                let c = self.community();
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
                    self.verify_sealed_report(&body, &r, &opens)
                } else {
                    report::verify(&body, &listed).map_err(|e| e.to_string())
                };
                match verified {
                    // The certificate needs only its own identity's
                    // signature, so the author is the one this community's
                    // log shows holding that device, never the certificate's
                    // word alone.
                    Ok(checked)
                        if !self.ever_held(&checked.identity, &checked.device) =>
                    {
                        report.problem = Some(
                            "Who sent this can't be confirmed: nobody who is or was a member here holds the device that signed it."
                                .into(),
                        );
                    }
                    Ok(checked) => {
                        // A reported edit shows its new text.
                        let title = match &checked.content.kind {
                            Some(pb::content::Kind::Text(t)) => super::rich::titled(&t.title),
                            Some(pb::content::Kind::Edit(e)) => super::rich::titled(&e.title),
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
                        // Only a library's messages are read as one.
                        let of_library = c
                            .and_then(|c| c.channels.get(&r.channel))
                            .is_some_and(|ch| ch.library);
                        let library = match &checked.content.kind {
                            Some(pb::content::Kind::Text(t)) if of_library => {
                                super::library::reported(t)
                            }
                            Some(pb::content::Kind::Edit(e)) if of_library => {
                                super::library::reported_edit(e)
                            }
                            _ => None,
                        };
                        report.reported = Some(Reported {
                            sender: checked.identity,
                            device: checked.device,
                            sent_at: checked.sent_at,
                            title,
                            text,
                            edits,
                            library,
                        });
                    }
                    Err(e) => report.problem = Some(e),
                }
                Some(report)
            })
            .collect();
        out.tell(Event::Reports(reports));
    }

    /// Checks a report of a message stored sealed (decision record 0006):
    /// the body names the listed message, and its copy is the message this
    /// device opens from the stored envelope, word for word, from the same
    /// device at the same epoch.
    fn verify_sealed_report(
        &self,
        body: &pb::ReportBody,
        listed: &pb::Report,
        opens: impl Fn(Id, &[u8]) -> Option<Opened>,
    ) -> Result<VerifiedSealed, String> {
        if body.channel != listed.channel || body.message != listed.message {
            return Err(report::ReportError::Mismatch.to_string());
        }
        let copy = verify_sealed(&body.sealed_message).map_err(|e| e.to_string())?;
        if listed.envelope.is_empty() {
            return Err(
                "The server didn't send the reported message with this report (too many large ones are open), so who sent it can't be confirmed. Close older reports to see it."
                    .into(),
            );
        }
        let opened = opens(listed.channel, &listed.envelope).ok_or(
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

impl Messages {
    /// Forgets what a connection asked, when it drops.
    pub(crate) fn reports_disconnected(&mut self) {
        self.moderation.key_sent = false;
        self.moderation.reports_asked = false;
    }

    /// Publishes this device's report key, once per connection.
    pub(crate) fn publish_report_key(
        &mut self,
        around: &Around<'_>,
        device: &SigningKey,
        out: &mut Out,
    ) {
        // One's own server passes on nothing of reports.
        if self.moderation.key_sent || around.session.relaying() {
            return;
        }
        self.moderation.key_sent = true;
        let key = report::report_key(device);
        out.ask(
            Pending::ReportKey,
            Request::SetReportKey(pb::SetReportKey { key: Some(key) }),
        );
    }

    /// Asks for the open reports this device holds a copy of, once per
    /// connection unless `again`; they come as [`Event::Reports`].
    pub(crate) fn fetch_reports(&mut self, around: &Around<'_>, out: &mut Out, again: bool) {
        let asked = self.moderation.reports_asked;
        if !around.session.signed_in() || !around.moderates() || (asked && !again) {
            return;
        }
        if around.session.relaying() && !again {
            return;
        }
        self.moderation.reports_asked = true;
        out.ask(
            Pending::Reports,
            Request::GetReports(pb::GetReports { closed: true }),
        );
    }
}

/// Closes a report for every moderator.
pub(crate) fn close_report(out: &mut Out, id: u64) {
    out.ask(
        Pending::CloseReport,
        Request::CloseReport(pb::CloseReport { id }),
    );
}

/// Reports message `message` of `channel` to the channel's moderators.
/// Answers [`Event::Reported`], or a failure for the channel.
pub(crate) fn report(
    out: &mut Out,
    channel: Id,
    message: u64,
    reason: pb::ReportReason,
    comment: &str,
) {
    if comment.chars().count() > MAX_COMMENT {
        return out.fail(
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
    out.ask(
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
/// channel's keys (`plain`), then the moderators' keys asked for.
pub(crate) fn report_message(
    out: &mut Out,
    filing: Filing,
    messages: Vec<pb::StoredMessage>,
    plain: impl Fn(Id, &[u8]) -> Option<Vec<u8>>,
) {
    let stored = messages
        .into_iter()
        .find(|m| m.id == filing.message && m.channel == filing.channel && !m.control && !m.pins);
    let sealed = stored.and_then(|m| plain(filing.channel, &m.envelope));
    let Some(sealed) = sealed else {
        return out.fail(
            Some(filing.channel),
            "This message can't be reported from this device: it isn't stored here any more, or this device can't open it.",
        );
    };
    let channel = filing.channel;
    out.ask(
        Pending::ReportKeys(filing, sealed),
        Request::GetReportKeys(pb::GetReportKeys { channel }),
    );
}
