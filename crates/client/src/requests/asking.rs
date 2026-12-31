//! A bound on asking. Most of what an app asks follows from what a server
//! said before, so an answer that settles nothing could have it ask the same
//! again, as fast as the answers come and for as long as it is connected.
//! Whatever the reason, the same question goes a few times at once and then
//! once a minute, until there is news: a message or change that arrives by
//! itself, a message or an entry of this device that was taken, a change of its
//! own that brought a group nearer to the log, or something the person does, is
//! a new reason to ask.

use std::collections::BTreeSet;

use moose_proto::Message as _;
use moose_proto::v1::{self as pb, client_frame::Request};

use crate::{Id, Pending};

use super::Requests;
use super::host::RequestsHost;

/// How often one question goes without a wait, and what each costs of that.
const AT_ONCE: u64 = 10;
/// The same of a page of messages, which a person asks for by going back
/// and forth between channels.
const PAGES_AT_ONCE: u64 = 40;
const EACH_MS: u64 = 60_000;
/// How many questions are remembered before those long past are forgotten.
const REMEMBERED: usize = 500;
/// What the questions begin with that are no requests as sent.
const CHANGE: u8 = 0;
const PACKAGES: u8 = 1;

/// What makes `request` the same question as one before; None for what
/// people do and what has its own time.
fn question(pending: &Pending, request: &Request) -> Option<(Vec<u8>, u64)> {
    let of = |kind: u8, group: u64| {
        let mut key = vec![kind];
        key.extend(group.to_be_bytes());
        (key, AT_ONCE)
    };
    match request {
        // Made of fresh keys each time.
        Request::SubmitCommit(c) => Some(of(CHANGE, c.group.max(c.channel))),
        Request::PublishKeyPackages(_) => Some(of(PACKAGES, 0)),
        Request::GetHistory(_)
        | Request::GetEntries(_)
        | Request::GetCommits(_)
        | Request::GetWelcome(_)
        | Request::GetSegments(_)
        | Request::GetGroups(_)
        | Request::GetAttestations(_)
        | Request::GetPresence(_)
        | Request::GetVoice(_)
        | Request::GetReportKeys(_)
        | Request::GetWebhookPosts(_)
        | Request::GetStatuses(_)
        | Request::ClaimKeyPackage(_)
        | Request::ClaimKeyPackages(_)
        | Request::ClaimKeyringRequest(_)
        | Request::ClaimCommit(_)
        | Request::AddAnew(_) => {
            let frame = pb::ClientFrame {
                request: Some(request.clone()),
                ..Default::default()
            };
            let pages = matches!(request, Request::GetHistory(_));
            let at_once = if pages { PAGES_AT_ONCE } else { AT_ONCE };
            let mut key = frame.encode_to_vec();
            // One device may be let into many groups at once.
            if let Pending::Claim { slot, .. } = pending {
                key.extend(slot.to_be_bytes());
            }
            Some((key, at_once))
        }
        _ => None,
    }
}

/// A question asked lately.
pub(crate) struct Lately {
    /// Until when it counts, and when it was asked last.
    until: u64,
    asked: u64,
    /// When those that wait for that go. Other waits are the server's.
    waits: Vec<u64>,
}

impl Requests {
    /// When `request` may go, having been asked before: 0 for at once.
    pub(super) fn asks_at(&mut self, now_ms: u64, pending: &Pending, request: &Request) -> u64 {
        let Some((question, at_once)) = question(pending, request) else {
            return 0;
        };
        let now = now_ms;
        if self.asked_lately.len() >= REMEMBERED {
            self.asked_lately.retain(|_, known| known.until > now);
        }
        // Each takes a minute, and `until` is when they are through.
        let known = self.asked_lately.entry(question).or_insert(Lately {
            until: now,
            asked: now,
            waits: vec![],
        });
        let (until, asked) = (known.until, known.asked);
        // The clock was set back.
        let before = if asked > now { now } else { until.max(now) };
        let until = (before + EACH_MS).min(now + 2 * at_once * EACH_MS);
        (known.until, known.asked) = (until, now);
        known.waits.retain(|at| *at > now);
        let ahead = until - now;
        match ahead.saturating_sub(at_once * EACH_MS) {
            0 => 0,
            wait => {
                known.waits.push(now + wait);
                now + wait
            }
        }
    }

    /// The server took this device's change of the group `slot`. The next one
    /// goes at once if the group follows a later entry than ever by now, or
    /// lacks fewer of the devices that read there, or holds fewer that don't:
    /// that comes to an end, whatever the server says.
    pub(super) fn change_taken(&mut self, host: &mut RequestsHost<'_>, slot: Id) {
        let now_ms = host.now_ms();
        let left = {
            let view = host.view();
            let group = view.slots().get(&slot).and_then(|s| s.group.as_ref());
            let readers = view.current_readers(view.lead(slot));
            let (Some(group), Some(readers)) = (group, readers) else {
                return;
            };
            let members: BTreeSet<_> = group.members().into_iter().map(|(_, d)| d).collect();
            let missing = readers.devices.keys().filter(|d| !members.contains(d));
            let too_many = members.iter().filter(|d| !readers.devices.contains_key(d));
            let left = missing.count() + too_many.count();
            let entry = group.head().map_or(0, |h| h.sequence);
            (entry, left)
        };
        let (entry, left) = left;
        let before = self.brought_to.get(&slot);
        if before.is_none_or(|&(at, n)| entry > at || entry == at && left < n) {
            self.brought_to.insert(slot, (entry, left));
            self.news(now_ms);
        }
    }

    /// Something happened that no question brought, or the person asks. A wait
    /// that the server set by refusing stays.
    pub(super) fn news(&mut self, now_ms: u64) {
        let asked = std::mem::take(&mut self.asked_lately);
        for (at, pending, request) in &mut self.queue {
            if *at <= now_ms {
                continue;
            }
            let known = question(pending, request).and_then(|(question, _)| asked.get(&question));
            if known.is_some_and(|known| known.waits.contains(at)) {
                *at = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use moose_core::keys::SigningKey;
    use moose_proto::v1::{ErrorCode, client_frame::Request};

    use super::*;
    use crate::names::names_keys::Read;
    use crate::requests::failed::tests::failure;
    use crate::{Pending, Reply, Signing};

    fn entries(r: &mut Read) -> usize {
        let asked = r.requests().into_iter();
        asked
            .filter(|(_, q)| matches!(q, Request::GetEntries(_)))
            .count()
    }

    /// An answer without use, asked about again as soon as it comes.
    fn asks_for_an_hour(r: &mut Read, same: bool) -> usize {
        let (began, mut asked) = (r.e.now_ms(), 0);
        for step in 0..3_600 {
            r.e.set_time(began + step * 1_000);
            let from = if same { 5 } else { step };
            let ask = pb::GetEntries {
                after: from,
                ..Default::default()
            };
            if !r
                .e
                .queued_requests()
                .iter()
                .any(|(_, _, q)| matches!(q, Request::GetEntries(_)))
            {
                r.e.request(Pending::Entries, Request::GetEntries(ask));
            }
            r.e.pump();
            asked += entries(r);
            r.e.clear_inflight_requests();
        }
        asked
    }

    #[test]
    fn the_same_is_asked_a_few_times_and_then_once_a_minute() {
        let mut r = Read::owned();
        r.requests();
        let asked = asks_for_an_hour(&mut r, true);
        assert!((60..=71).contains(&asked), "{asked}");
        // On a new connection it starts over.
        r.e.disconnected();
        let ask = Request::GetEntries(pb::GetEntries {
            after: 5,
            ..Default::default()
        });
        assert_eq!(r.e.asks_at(&Pending::Entries, &ask), 0);
    }

    /// Each text sent looks for changes of its group first.
    #[test]
    fn news_is_a_new_reason_to_ask() {
        let mut r = Read::owned();
        r.requests();
        let ask = Request::GetEntries(pb::GetEntries::default());
        for _ in 0..30 {
            r.e.request(Pending::Entries, ask.clone());
        }
        r.e.pump();
        assert_eq!(entries(&mut r), 10);
        r.e.news();
        r.e.pump();
        assert_eq!(entries(&mut r), 20);
    }

    /// Whoever writes while the server is busy would else ask it all the more.
    #[test]
    fn news_ends_no_wait_the_server_set() {
        let mut r = Read::owned();
        r.requests();
        let ask = Request::GetEntries(pb::GetEntries::default());
        r.e.request(Pending::Entries, ask);
        r.e.pump();
        r.answer(
            |p| matches!(p, Pending::Entries),
            failure(ErrorCode::RateLimited),
        );
        let waits = |r: &Read| {
            r.e.queued_requests()
                .iter()
                .any(|(at, ..)| *at > r.e.now_ms())
        };
        assert!(waits(&r));
        r.e.news();
        assert!(waits(&r));
    }

    /// A question that has to wait, and whether `then` has it go at once.
    fn goes_after(r: &mut Read, then: impl FnOnce(&mut Read)) -> bool {
        r.e.news();
        let ask = Request::GetEntries(pb::GetEntries {
            after: 5,
            ..Default::default()
        });
        let waits = |r: &Read| {
            let mut queued = r.e.queued_requests().iter();
            queued.any(|(at, _, q)| *q == ask && *at > r.e.now_ms())
        };
        while !waits(r) {
            r.e.request(Pending::Entries, ask.clone());
        }
        then(r);
        let goes = !waits(r);
        r.e.clear_queued_requests();
        goes
    }

    #[test]
    fn what_the_person_does_is_a_reason_to_ask() {
        let mut r = Read::owned();
        r.requests();
        let (channel, now) = (r.channel, r.e.now_ms());
        assert!(!goes_after(&mut r, |r| r.e.tick(now)));
        assert!(goes_after(&mut r, |r| {
            r.e.send_text(channel, "hello", now);
        }));
        assert!(goes_after(&mut r, |r| r.e.set_pins(channel, vec![], now)));
        assert!(goes_after(&mut r, |r| {
            r.e.change(crate::names::names_keys::channel("second"), now);
        }));
        assert!(goes_after(&mut r, |r| r.e.send_anyway(channel, 0, now)));
        assert!(goes_after(&mut r, |r| {
            r.e.answer_away(channel, 0, true, now);
        }));
        assert!(goes_after(&mut r, |r| {
            let reason = pb::ReportReason::Other;
            r.e.report(channel, 7, reason, "", now);
        }));
        let named = [(7, [7; 16])];
        assert!(goes_after(&mut r, |r| {
            let signing = Signing::Never;
            r.e.delete_message(channel, &named, None, signing, now);
        }));
        let looks = |r: &mut Read| r.e.set_open_channel(Some(channel));
        assert!(goes_after(&mut r, looks));
        // Said again of the same one, it is nothing new.
        assert!(!goes_after(&mut r, looks));
    }

    /// Somebody who changes much in a row is told of none of it by events.
    #[test]
    fn a_change_the_server_took_is_a_reason_to_ask() {
        let mut r = Read::owned();
        let now = r.e.now_ms();
        assert!(r.e.change(crate::names::names_keys::channel("second"), now));
        r.requests();
        assert!(goes_after(&mut r, |r| r.answer(
            |p| matches!(p, Pending::Submit(_)),
            Reply::EntryAccepted(pb::EntryAccepted::default()),
        )));
    }

    /// Only one that brings the group further: that comes to an end.
    #[test]
    fn a_change_of_a_group_that_the_server_took_is_a_reason_to_ask_once() {
        let mut r = Read::owned();
        let slot = r.channel;
        let head = moose_core::encryption::Head::of(r.log());
        let group = r.e.device().create_group(slot, 0, head).unwrap();
        r.e.slots_mut().entry(slot).or_default().group = Some(group);
        r.requests();
        assert!(goes_after(&mut r, |r| r.e.change_taken(slot)));
        assert!(!goes_after(&mut r, |r| r.e.change_taken(slot)));
    }

    /// Someone new may be let into many groups in one moment.
    #[test]
    fn a_device_is_let_into_many_groups_at_once() {
        let mut r = Read::owned();
        let device = SigningKey::generate().public();
        let ask = Request::ClaimKeyPackage(pb::ClaimKeyPackage {
            device_key: device.to_vec(),
        });
        for slot in 0..100 {
            let pending = Pending::Claim { slot, device };
            assert_eq!(r.e.asks_at(&pending, &ask), 0, "{slot}");
        }
        let again = Pending::Claim { slot: 7, device };
        let waited = (0..20).filter(|_| r.e.asks_at(&again, &ask) > 0);
        assert_eq!(waited.count(), 11);
    }

    #[test]
    fn something_else_each_time_waits_for_nothing() {
        let mut r = Read::owned();
        r.requests();
        assert_eq!(asks_for_an_hour(&mut r, false), 3_600);
    }

    #[test]
    fn a_clock_set_back_holds_up_no_question() {
        let mut r = Read::owned();
        let ask = Request::GetEntries(pb::GetEntries::default());
        let now = r.e.now_ms();
        for _ in 0..12 {
            r.e.asks_at(&Pending::Entries, &ask);
        }
        r.e.set_now_ms(now - 86_400_000);
        assert_eq!(r.e.asks_at(&Pending::Entries, &ask), 0);
    }

    /// One listed in a member's document that never came to this server.
    #[test]
    fn a_device_without_key_packages_is_asked_for_ever_less() {
        let mut r = Read::owned();
        let device = SigningKey::generate().public();
        let (mut asked, began) = (0, r.e.now_ms());
        for step in 0..(6 * 360) {
            r.e.set_time(began + step * 10_000);
            if r.e.may_be_claimed(&device) {
                asked += 1;
                r.e.found_unclaimable(device, true);
            }
        }
        assert!((70..=80).contains(&asked), "{asked}");
    }
}
