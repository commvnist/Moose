//! Requests the server failed at: not refused for what they ask, but because
//! its database or the like was away, or the conversation is still on its way
//! there. Each goes again on the same connection,
//! ever later, so that a channel or a call isn't left as it is until the next
//! connection.

use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request, community_entry::Change};

use crate::Pending;
use crate::outbox::sealed::random_below;

use super::Requests;
use super::host::{RequestsHost, RequestsView};

/// How long a request the server failed at waits to go again, by how often it
/// failed in a row, and up to half as long more, so that not every app asks a
/// server in trouble at once.
const FAILED_WAITS_MS: [u64; 5] = [1_000, 3_000, 9_000, 27_000, 60_000];
/// The person is told once a request failed this often in a row.
const FAILURES_TOLD: usize = 3;

impl Requests {
    /// Whether `request` is sent again though nothing else would ask for it
    /// on this connection: the server failed at it, not at what it asks, and
    /// it does no harm twice. Those that a person made or that have waits of
    /// their own aren't.
    pub(super) fn goes_again(
        &self,
        view: &RequestsView<'_>,
        pending: &Pending,
        request: &Request,
        e: &pb::Error,
    ) -> bool {
        match ErrorCode::try_from(e.code) {
            Ok(ErrorCode::Internal | ErrorCode::Unavailable) => {}
            // It has a wait of its own.
            Ok(ErrorCode::SpaceMoving) if !matches!(pending, Pending::Auth) => {}
            // A group started without that device would leave it out.
            Ok(ErrorCode::RateLimited) if matches!(pending, Pending::Claim { .. }) => {}
            _ => return false,
        }
        match pending {
            Pending::Auth => matches!(request, Request::OpenSpace(_)) && !view.relaying(),
            Pending::Entries => !view.catches_up() && !view.giving_back(),
            // This device's own, which nobody asked for: its channels stay
            // closed to it until the log has it.
            Pending::Submit(entry) => {
                view.member()
                    && matches!(crate::open_change(entry), Some(Change::UpdateIdentity(_)))
            }
            Pending::Head
            | Pending::Split
            | Pending::Publish
            | Pending::Commits { .. }
            | Pending::Welcome { .. }
            | Pending::Claim { .. }
            | Pending::KeyringClaim { .. }
            | Pending::Claims { .. }
            | Pending::Lease { .. }
            | Pending::ControlRows { .. }
            | Pending::Posts { .. }
            | Pending::Thread { .. }
            | Pending::History { .. }
            | Pending::Numbers { .. }
            | Pending::PinLists { .. }
            | Pending::Deletions { .. }
            | Pending::Presence
            | Pending::Voice => true,
            _ => false,
        }
    }

    pub(super) fn ask_again(
        &mut self,
        host: &mut RequestsHost<'_>,
        pending: Pending,
        request: Request,
        message: String,
    ) {
        let before = self.server_failed.iter().map(|(_, times)| *times).max();
        let known = self.server_failed.iter_mut().find(|(r, _)| *r == request);
        let times = match known {
            Some((_, times)) => {
                *times += 1;
                *times
            }
            None => {
                self.server_failed.push((request.clone(), 1));
                1
            }
        };
        // Once, however many requests it fails at.
        if times == FAILURES_TOLD && before < Some(FAILURES_TOLD) {
            host.fail(None, message);
        }
        let wait = FAILED_WAITS_MS[(times - 1).min(FAILED_WAITS_MS.len() - 1)];
        let at = host.now_ms() + wait + random_below(wait / 2);
        self.queue.push_back((at, pending, request));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use moose_core::encryption::Head;
    use moose_core::keys::SigningKey;
    use moose_proto::v1::ErrorCode;

    use super::*;
    use crate::names::names_keys::Read;
    use crate::{
        Change, Event, KEYS_TRIES, MOVING_RETRY_MS, Outgoing, Pending, Queued, Reply, Request,
    };

    pub(crate) fn failure(code: ErrorCode) -> Reply {
        Reply::Error(pb::Error {
            code: code.into(),
            message: "Something went wrong on the server.".into(),
            ..Default::default()
        })
    }

    pub(crate) fn told(r: &mut Read) -> Vec<(Option<String>, String)> {
        let events = std::mem::take(r.e.events_mut());
        let told = events.into_iter().filter_map(|e| match e {
            Event::Failed {
                message, unsent, ..
            } => Some((unsent.map(|u| u.text.body), message)),
            _ => None,
        });
        told.collect()
    }

    fn heads(r: &mut Read) -> usize {
        let asked = r.requests().into_iter();
        asked
            .filter(|(_, q)| matches!(q, Request::GetHead(_)))
            .count()
    }

    #[test]
    fn a_request_the_server_failed_at_goes_again_ever_later_and_is_told_once() {
        let mut r = Read::owned();
        r.requests();
        r.e.events_mut().clear();
        let ask = Request::GetHead(pb::GetHead::default());
        r.e.request(Pending::Head, ask);
        r.e.pump();
        assert_eq!(heads(&mut r), 1);
        for (times, wait) in [1_000, 3_000, 9_000, 27_000, 60_000, 60_000]
            .into_iter()
            .enumerate()
        {
            r.answer(
                |p| matches!(p, Pending::Head),
                failure(ErrorCode::Unavailable),
            );
            assert_eq!(told(&mut r).len(), usize::from(times == 2), "{times}");
            let now = r.e.now_ms();
            r.e.tick(now + wait - 1);
            assert_eq!(heads(&mut r), 0, "sooner than {wait} ms");
            r.e.tick(now + wait * 3 / 2);
            assert_eq!(heads(&mut r), 1, "after {wait} ms");
        }
        r.answer(
            |p| matches!(p, Pending::Head),
            Reply::Head(pb::Head::default()),
        );
        assert!(r.e.requests.server_failed.is_empty());
    }

    #[test]
    fn keys_and_requests_for_them_go_again_where_the_server_failed_a_few_times() {
        let mut r = Read::joined();
        let (channel, head) = (r.channel, r.log().head_sequence);
        let of_keys = pb::Content::default;
        let waits = |r: &Read| r.e.channels()[&channel].outbox.len();
        for code in [ErrorCode::Internal, ErrorCode::Unavailable] {
            let ch = r.e.channels_mut().entry(channel).or_default();
            ch.outbox.push_back(Outgoing::Control(of_keys()));
            for _ in 0..KEYS_TRIES {
                assert!(r.send_queued(head).is_some());
                r.answer(|p| matches!(p, Pending::Send { .. }), failure(code));
                assert_eq!(waits(&r), 1);
                let at = r.e.slots()[&channel].turn_at;
                assert_eq!(at, Some(r.e.now_ms() + MOVING_RETRY_MS));
            }
            assert!(r.send_queued(head).is_some());
            r.answer(|p| matches!(p, Pending::Send { .. }), failure(code));
            assert_eq!(waits(&r), 0, "the texts behind it go");
        }
        let ch = r.e.channels_mut().entry(channel).or_default();
        ch.outbox.push_back(Outgoing::Control(of_keys()));
        assert!(r.send_queued(head).is_some());
        r.answer(
            |p| matches!(p, Pending::Send { .. }),
            failure(ErrorCode::NotPermitted),
        );
        assert_eq!(waits(&r), 0);
    }

    #[test]
    fn who_answers_a_request_for_keys_says_so_again_where_the_server_failed() {
        let mut r = Read::owned();
        r.requests();
        let claims = |r: &mut Read| {
            let asked = r.requests().into_iter();
            let claims = asked.filter(|(_, q)| matches!(q, Request::ClaimKeyringRequest(_)));
            claims.count()
        };
        let claim = pb::ClaimKeyringRequest {
            channel: r.channel,
            message_id: 5,
        };
        let pending = Pending::KeyringClaim {
            channel: r.channel,
            message: 5,
            asker: r.e.identity(),
            answer: Box::default(),
            unclaimed: false,
        };
        r.e.request(pending, Request::ClaimKeyringRequest(claim));
        r.e.pump();
        assert_eq!(claims(&mut r), 1);
        r.answer(
            |p| matches!(p, Pending::KeyringClaim { .. }),
            failure(ErrorCode::Unavailable),
        );
        let now = r.e.now_ms();
        r.e.tick(now + 1_500);
        assert_eq!(claims(&mut r), 1);
    }

    #[test]
    fn key_packages_the_server_refused_go_again_once_the_device_is_in_step() {
        let mut r = Read::owned();
        r.requests();
        r.e.set_published(false);
        r.e.publish_once_listed();
        r.e.pump();
        let publishes = |r: &mut Read| {
            let asked = r.requests().into_iter();
            asked
                .filter(|(_, q)| matches!(q, Request::PublishKeyPackages(_)))
                .count()
        };
        assert_eq!(publishes(&mut r), 1);
        r.answer(
            |p| matches!(p, Pending::Publish),
            failure(ErrorCode::NotAMember),
        );
        assert_eq!(publishes(&mut r), 0, "not at once");
        r.e.caught_up();
        r.e.pump();
        assert_eq!(publishes(&mut r), 1);
    }

    /// Without them every group others start leaves this device out.
    #[test]
    fn key_packages_go_again_once_the_conversation_has_moved_here() {
        let mut r = Read::owned();
        r.requests();
        r.e.set_published(false);
        r.e.publish_once_listed();
        r.e.pump();
        r.requests();
        r.e.events_mut().clear();
        r.answer(
            |p| matches!(p, Pending::Publish),
            failure(ErrorCode::SpaceMoving),
        );
        assert!(told(&mut r).is_empty());
        let now = r.e.now_ms();
        r.e.tick(now + 1_500);
        let mut asked = r.requests().into_iter();
        assert!(asked.any(|(_, q)| matches!(q, Request::PublishKeyPackages(_))));
    }

    /// It is tried on without end, as the server may take long.
    #[test]
    fn a_server_that_never_ends_taking_over_is_told_of_once() {
        let mut r = Read::owned();
        r.requests();
        r.e.events_mut().clear();
        let open = Request::OpenSpace(pb::OpenSpace {});
        r.e.request(Pending::Auth, open);
        r.e.pump();
        let mut said = 0;
        for _ in 0..40 {
            let asked = r.requests().into_iter();
            let opens = asked.filter(|(_, q)| matches!(q, Request::OpenSpace(_)));
            assert_eq!(opens.count(), 1);
            let moving = failure(ErrorCode::SpaceMoving);
            r.answer(|p| matches!(p, Pending::Auth), moving);
            let now = r.e.now_ms();
            said += told(&mut r).len();
            r.e.tick(now + 1_500);
        }
        assert_eq!(said, 1);

        let mut r = Read::owned();
        let (channel, head) = (r.channel, r.log().head_sequence);
        r.e.queue_text(channel, crate::Queued::text("hello"));
        r.e.events_mut().clear();
        let mut said = 0;
        for _ in 0..40 {
            r.send_queued(head).expect("it is offered again");
            let moving = failure(ErrorCode::SpaceMoving);
            r.answer(|p| matches!(p, Pending::Send { .. }), moving);
            said += told(&mut r).len();
            r.e.set_time(r.e.now_ms() + 1_500);
        }
        assert_eq!(said, 1);
    }

    /// A text that slow mode refuses is given back at once, with the time the
    /// server says: what else waits goes on. By that server's clock, however
    /// wrong this device's is, and also where the log here doesn't say why.
    #[test]
    fn a_text_refused_for_slow_mode_comes_back_with_its_wait_and_its_files_secrets() {
        for ahead in [0, 7_200] {
            let mut r = Read::owned();
            let (channel, head) = (r.channel, r.log().head_sequence);
            let now = r.e.now();
            r.e.hear_server_clock(now - ahead, now);
            let mut text = Queued::text("hello");
            if let Some(pb::content::Kind::Text(t)) = &mut text.content.kind {
                t.attachments.push(pb::Attachment {
                    blob: vec![7; 16],
                    ..Default::default()
                });
            }
            r.e.sealing_secret(&[7; 16], vec![9; 32]);
            r.e.queue_text(channel, text);
            r.e.queue_text(channel, Queued::text("next"));
            r.send_queued(head).expect("it is sent");
            r.e.events_mut().clear();
            // As after a restart.
            r.e.secret_done(&[7; 16]);
            let refused = Reply::Error(pb::Error {
                code: ErrorCode::RateLimited.into(),
                message: "Slow mode is on here.".into(),
                slow_mode_seconds: 3_600,
                ..Default::default()
            });
            r.answer(|p| matches!(p, Pending::Send { .. }), refused);
            let given = std::mem::take(r.e.events_mut());
            let given: Vec<_> = given
                .into_iter()
                .filter_map(|e| match e {
                    Event::Failed { unsent, .. } => unsent.map(|u| (u.text.body, u.wait)),
                    _ => None,
                })
                .collect();
            assert_eq!(given, [("hello".to_owned(), 3_600)]);
            assert_eq!(r.e.secret_done(&[7; 16]), Some(vec![9; 32]));
            assert_eq!(r.e.queued().len(), 1, "the next one is still to go");
            assert_eq!(r.e.slowmode_wait(channel, now + 600), 3_000);
        }
    }

    /// A message given back for any reason keeps its files at the server, with
    /// what attaches them, so that another try, in a later run too, sends the
    /// same ones; it says where the server doesn't have them.
    #[test]
    fn a_message_refused_keeps_its_files_for_another_try() {
        for missing in [false, true] {
            let mut r = Read::owned();
            let (channel, head) = (r.channel, r.log().head_sequence);
            let mut text = Queued::text("hello");
            let file = pb::Attachment {
                blob: vec![7; 16],
                ..Default::default()
            };
            if let Some(pb::content::Kind::Text(t)) = &mut text.content.kind {
                t.attachments.push(file.clone());
            }
            r.e.attaches_with(&file.blob, vec![9; 32]);
            r.e.queue_text(channel, text.clone());
            r.send_queued(head).expect("it is sent");
            r.e.events_mut().clear();
            let refused = Reply::Error(pb::Error {
                code: ErrorCode::NotFound.into(),
                message: "Not this one.".into(),
                files_missing: missing,
                ..Default::default()
            });
            r.answer(|p| matches!(p, Pending::Send { .. }), refused);
            let given: Vec<_> = std::mem::take(r.e.events_mut())
                .into_iter()
                .filter_map(|e| match e {
                    Event::Failed { unsent, .. } => {
                        unsent.map(|u| (u.attach_secrets, u.files_missing))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(given, [(vec![vec![9; 32]], missing)]);
            let given_up = |r: &Read| {
                let asked = r.e.inflight_requests().values();
                asked
                    .filter(|(p, _)| matches!(p, Pending::RemoveUpload))
                    .count()
            };
            assert_eq!(given_up(&r), 0);
            // An engine of a later run is told what attaches it.
            r.e.secret_done(&file.blob);
            r.e.attaches_with(&file.blob, vec![9; 32]);
            assert_eq!(r.e.secrets_of(&[file]), [vec![9; 32]]);
        }
    }

    /// Slow mode holds nobody back for longer than it is set to, whatever a
    /// clock or a server says.
    #[test]
    fn a_wrong_clock_makes_no_wait_longer_than_slow_mode() {
        let mut r = Read::owned();
        let channel = r.channel;
        let now = r.e.now();
        let month = 30 * 86_400;
        r.e.held_by_slow_mode(channel, month);
        assert_eq!(r.e.slowmode_wait(channel, now), 6 * 3600);
        assert_eq!(r.e.slowmode_wait(channel, now + 6 * 3600), 0);
        // Set back since, it doesn't last until that time comes again.
        assert_eq!(r.e.slowmode_wait(channel, now - month), 0);

        // One noted for tomorrow doesn't hide that of just now.
        r.e.sent_at(channel, now + 86_400);
        r.e.sent_at(channel, now);
        assert_eq!(r.e.last_sent_in(channel), Some(now));
    }

    /// Until the log lists it, a device reads nothing.
    #[test]
    fn a_devices_own_document_goes_again_after_the_server_failed() {
        let mut r = Read::joined();
        r.requests();
        let me = SigningKey::from_seed(&r.e.keys().identity.to_seed());
        let (at, hash) = (r.log().head_sequence + 1, r.log().head_hash);
        let update = Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(r.e.keys().document.clone()),
        });
        let entry = crate::sign_entry(&me, at, Some(hash), r.e.now(), update);
        r.e.submit(entry, String::new());
        r.e.pump();
        let submits = |r: &mut Read| {
            let asked = r.requests().into_iter();
            asked
                .filter(|(_, q)| matches!(q, Request::SubmitEntry(_)))
                .count()
        };
        assert_eq!(submits(&mut r), 1);
        r.e.events_mut().clear();
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            failure(ErrorCode::Unavailable),
        );
        assert!(told(&mut r).is_empty());
        let now = r.e.now_ms();
        r.e.tick(now + 1_500);
        assert_eq!(submits(&mut r), 1);
    }

    /// It may have been ordered as the server failed: only the group's
    /// commits tell.
    #[test]
    fn a_commit_the_server_failed_at_is_looked_for_among_the_groups() {
        let mut r = Read::owned();
        let slot = r.channel;
        let head = Head::of(r.log());
        let group = r.e.device().create_group(slot, 0, head).unwrap();
        let s = r.e.slots_mut().entry(slot).or_default();
        (s.group, s.busy, s.again) = (Some(group), true, false);
        s.sent_commit = Some(vec![7]);
        r.e.clear_queued_requests();
        r.e.clear_inflight_requests();
        let commit = Request::SubmitCommit(pb::SubmitCommit::default());
        r.e.request(Pending::Commit { slot }, commit);
        r.e.pump();
        r.requests();
        r.answer(
            |p| matches!(p, Pending::Commit { .. }),
            failure(ErrorCode::Internal),
        );
        assert_eq!(r.e.slots()[&slot].sent_commit, Some(vec![7]));
        let mut asked = r.requests().into_iter();
        assert!(asked.any(|(_, q)| matches!(q, Request::GetCommits(_))));
    }
}
