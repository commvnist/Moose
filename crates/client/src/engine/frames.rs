//! A connection's frames: what comes in, what each answers, and what goes
//! when the connection ends.

use crate::requests::by_pass;
use crate::*;

impl Engine {
    /// The connection closed: forgets what was in flight. Call before
    /// passing frames from a new connection.
    pub fn disconnected(&mut self) {
        // An upload or a set asked for and not yet answered never will be.
        let mut lost = self.outbox.uploads_dropped();
        let asked = (self.out.requests.pending_requests()).filter_map(|pending| match pending {
            Pending::OpenSet { opening } => Some(opening.handle()),
            _ => None,
        });
        let mut sets: Vec<u64> = asked.collect();
        sets.extend(self.outbox.openings_dropped());
        for handle in sets {
            self.out.tell(Event::SetRefused {
                handle,
                why: "The connection dropped before the upload began. Try again.".into(),
            });
        }
        let asked = self
            .out
            .requests
            .pending_requests()
            .filter_map(|pending| match pending {
                Pending::Upload { handle, .. } => Some(*handle),
                _ => None,
            });
        lost.extend(asked);
        for handle in lost {
            self.out.tell(Event::UploadRefused {
                handle,
                message: "The connection dropped before the upload began. Try again.".into(),
            });
        }
        self.wake_disconnected();
        self.out.requests.capture_unanswered(self.member());
        self.out.requests.changes_outlast_the_connection();
        self.out.requests.clear_request_connection();
        // The next connection takes nothing before it signed in.
        self.out.drop_frames();
        self.session.clear_before_switch();
        self.out.requests.clear_submitted();
        // An announcement may have been missed while away.
        self.groups.all_may_be_claimed();
        self.session.set_signed_in(false);
        self.names.names_disconnected(self.out.clock.now_ms);
        self.session.clear_door();
        self.calls.voice_disconnected();
        self.messages.reports_disconnected();
        self.outbox.sealing_disconnected();
        self.line.disconnected();
        self.out.requests.set_submitting(false);
        self.set_retried(false);
        // Heads are heard again from the next messages.
        self.history.disconnected();
        self.session.clear_published();
        self.session.set_packages_dated(None);
        self.presence.disconnected();
        self.calls_disconnected();
        self.restoring_disconnected();
        self.groups.slots_disconnected();
        self.outside_paused();
        self.messages.channels_disconnected();
        self.outbox.queues_disconnected();
        self.groups.channels_disconnected();
    }

    /// Takes one frame from the server; `now_ms` is Unix milliseconds.
    /// After an error the connection's state is unknown: call
    /// [`Engine::disconnected`] and connect again.
    pub fn receive(&mut self, frame: &[u8], now_ms: u64) -> Result<(), ClientError> {
        self.set_time(now_ms);
        let result = self.receive_frame(frame);
        self.pump();
        result
    }

    /// Takes the answer to the request `id` that was posted
    /// ([`Engine::take_sealed`]). One that can't be read is as none.
    pub fn receive_sealed(
        &mut self,
        id: u64,
        answer: &[u8],
        now_ms: u64,
    ) -> Result<(), ClientError> {
        let frame = server_frame(answer).ok();
        let frame = frame
            .filter(|f| f.space == self.space())
            .and_then(|f| f.frame);
        let Some(Frame::Response(mut response)) = frame else {
            self.sealed_unposted(id, now_ms);
            return Ok(());
        };
        self.set_time(now_ms);
        // The server was told no number.
        response.request_id = id;
        let result = self.take_frame(Some(Frame::Response(response)));
        self.pump();
        result
    }

    fn receive_frame(&mut self, frame: &[u8]) -> Result<(), ClientError> {
        let frame = server_frame(frame)?;
        if frame.space != self.space() {
            // Another space's engine on the same connection takes it.
            return Ok(());
        }
        self.take_frame(frame.frame)
    }

    fn take_frame(&mut self, frame: Option<Frame>) -> Result<(), ClientError> {
        match frame {
            Some(Frame::Challenge(c)) => self.challenged(c),
            Some(Frame::Response(r)) => {
                let Some((pending, request)) =
                    self.out.requests.take_inflight_request(r.request_id)
                else {
                    return Ok(());
                };
                // A part before the last: its Ok sends the next; a refusal
                // is taken as the whole commit's.
                let (pending, request) = match pending {
                    Pending::CommitPart {
                        whole,
                        bytes,
                        index,
                    } => {
                        if matches!(r.result, Some(Reply::Ok(_))) {
                            self.out.requests.part_succeeded();
                            self.send_part(whole, bytes, index + 1);
                            return Ok(());
                        }
                        *whole
                    }
                    pending => (pending, request),
                };
                if by_pass(&request).is_some() {
                    self.outbox.read_answered();
                    // An upload's own tokens may be what was refused: it is
                    // paid for anew.
                    let pays = matches!(request, Request::CreateUpload(_));
                    let refused = match &r.result {
                        Some(Reply::Error(e)) if pays => e.code() == ErrorCode::StaleToken,
                        Some(Reply::Error(e)) => self.reads_by_pass() && pass_refused(e),
                        _ => false,
                    };
                    self.outbox.pass_answered(r.request_id, !refused);
                    if refused && !pays {
                        // Asked again with another pass, by what the log says
                        // then: the server tells no reason.
                        self.queue_request_at(0, pending, request);
                        return Ok(());
                    }
                }
                match r.result {
                    Some(Reply::Error(e))
                        if e.code == ErrorCode::RateLimited as i32
                            && (!matches!(pending, Pending::Auth) || self.space() != 0)
                            && !self.refusal_stands(&request)
                            // A change of a group: the group may move on
                            // meanwhile, and this one says for how long.
                            && !(e.wait_ms > 0 && matches!(pending, Pending::Commit { .. }))
                            // There may be newer keys by then.
                            && !matches!(pending, Pending::Call(call::PendingCall::Keys { .. }))
                            && !self.outbox.slowed(&pending, &e)
                            // Its channel's texts wait as long as it says,
                            // and what costs nothing goes on meanwhile.
                            && !self.outbox.over_allowance(&pending, &e)
                            // Any answer to it will do.
                            && !matches!(pending, Pending::TokensOverdue(_) | Pending::LineTokens)
                            // Made anew: there may be a newer one by then.
                            && !matches!(request, Request::SetStatus(_)) =>
                    {
                        // Sent again once the server's allowance refills; an
                        // upload in parts waits longer each time no place is
                        // free, up to a minute, as each try sends 8 MiB.
                        let wait = self.rate_limited_wait(&request);
                        let at = self.out.clock.now_ms + wait;
                        if !self.taken_back_since(&pending) {
                            self.queue_request_at(at, pending, request);
                        }
                        Ok(())
                    }
                    Some(Reply::Error(e)) if self.goes_again(&pending, &request, &e) => {
                        self.ask_again(pending, request, e.message);
                        Ok(())
                    }
                    result => {
                        self.out.requests.request_succeeded(&request);
                        if let (Some(Reply::Messages(came)), Request::GetHistory(asked)) =
                            (&result, &request)
                            && !came.recent_only
                        {
                            self.no_longer_there(asked.channel, &asked.ids, came);
                        }
                        match result {
                            Some(Reply::Error(e)) => self.failed(pending, e),
                            Some(reply) => self.answered(pending, reply),
                            None => Err(ClientError::Malformed),
                        }
                    }
                }
            }
            Some(Frame::Event(e)) => {
                self.news();
                self.event(e);
                Ok(())
            }
            // A line says these, and whoever holds it reads them
            // ([`Engine::line_said`]).
            Some(Frame::LineOld(_) | Frame::SpaceClosed(_)) => Ok(()),
            None => Err(ClientError::Malformed),
        }
    }

    // -- Requests -----------------------------------------------------------

    /// Sends part `index` of a commit sent in parts: the last part is
    /// answered for the whole, each other part's `Ok` sends the next.
    pub(crate) fn send_part(
        &mut self,
        whole: Box<(Pending, Request)>,
        bytes: Vec<u8>,
        index: usize,
    ) {
        let count = bytes.len().div_ceil(COMMIT_PART_BYTES).max(1);
        let last = index + 1 == count;
        let start = index * COMMIT_PART_BYTES;
        let part = bytes[start..(start + COMMIT_PART_BYTES).min(bytes.len())].to_vec();
        let id = self.out.requests.allocate_request_id();
        self.out.frame(
            pb::ClientFrame {
                request_id: id,
                space: self.space(),
                request: Some(Request::SubmitCommitPart(pb::SubmitCommitPart {
                    index: index as u32,
                    last,
                    bytes: part,
                })),
            }
            .encode_to_vec(),
        );
        let (pending, request) = if last {
            *whole
        } else {
            (
                Pending::CommitPart {
                    whole,
                    bytes,
                    index,
                },
                Request::SubmitCommitPart(Default::default()),
            )
        };
        self.out
            .requests
            .insert_inflight_request(id, pending, request);
    }

    pub(crate) fn fail(&mut self, channel: Option<Id>, message: impl Into<String>) {
        self.out.fail(channel, message);
    }

    fn challenged(&mut self, c: pb::Challenge) -> Result<(), ClientError> {
        // A signature names the server, so it can't be replayed to another.
        if c.server_name.as_str() != self.session.server_name() {
            return Err(ClientError::WrongServer {
                expected: self.session.server_name().to_owned(),
                got: c.server_name,
            });
        }
        let signature = self.keys.device.sign(
            Purpose::LoginChallenge,
            pb::LoginChallenge {
                nonce: c.nonce,
                server_name: c.server_name,
            }
            .encode_to_vec(),
        );
        let steps = self.session.steps_to_hand_in(&self.keys.account);
        self.request(
            Pending::Auth,
            Request::Auth(pb::Auth {
                account: self.identity().to_vec(),
                steps,
                device_key: self.keys.device.public().to_vec(),
                challenge_signature: Some(signature),
                hidden: self.presence.statuses.hidden_said().into(),
                // By `keep_open`, which the app calls then.
                says_got: true,
            }),
        );
        Ok(())
    }

    pub(crate) fn answered(&mut self, pending: Pending, reply: Reply) -> Result<(), ClientError> {
        match &pending {
            Pending::Call(..) => self.call_answered(pending, reply),
            Pending::Auth | Pending::LogAhead | Pending::LeftSegments { .. } => {
                self.sign_in_answered(pending, reply)
            }
            Pending::KeepOpen
            | Pending::CreateSpace
            | Pending::Head
            | Pending::Publish
            | Pending::OwnSteps { .. }
            | Pending::GiveSteps { .. }
            | Pending::HostState
            | Pending::AskHost
            | Pending::SetTags
            | Pending::WakeTags(_) => self.session_answered(pending, reply),
            Pending::Split
            | Pending::GiveBack
            | Pending::LostJoin
            | Pending::StartOver
            | Pending::StepsThere
            | Pending::GiveLost
            | Pending::GetLost => self.restoring_answered(pending, reply),
            Pending::TokensOverdue(..)
            | Pending::Send { .. }
            | Pending::Tokens
            | Pending::Upload { .. }
            | Pending::RemoveUpload
            | Pending::OpenSet { .. }
            | Pending::Sets { .. }
            | Pending::DropSet { .. } => self.outbox_answered(pending, reply),
            Pending::LineTokens => self.line_answered(reply),
            Pending::Entries
            | Pending::Submit(..)
            | Pending::Relay(..)
            | Pending::Attestations
            | Pending::Attest(..) => self.history_answered(pending, reply),
            Pending::Names | Pending::GiveNames => self.names_answered(pending, reply),
            Pending::Presence
            | Pending::Statuses { .. }
            | Pending::Status { .. }
            | Pending::Idle
            | Pending::Voice => self.presence_answered(pending, reply),
            Pending::Commits { .. }
            | Pending::Welcome { .. }
            | Pending::Claim { .. }
            | Pending::Claims { .. }
            | Pending::Commit { .. }
            | Pending::Segments { .. }
            | Pending::Lease { .. }
            | Pending::RestartLease { .. }
            | Pending::Groups
            | Pending::AddAnew
            | Pending::LinksWalked { .. }
            | Pending::LinksLookedAt { .. }
            | Pending::LinksPut { .. } => self.groups_answered(pending, reply),
            Pending::ReportKey
            | Pending::Reports
            | Pending::CloseReport
            | Pending::ReportMessage(..)
            | Pending::ReportKeys
            | Pending::Report
            | Pending::Profiles(..)
            | Pending::History { .. }
            | Pending::Posts { .. }
            | Pending::Thread { .. }
            | Pending::Headlines { .. }
            | Pending::ControlRows { .. }
            | Pending::Deletions { .. }
            | Pending::PinLists { .. } => self.messages_answered(pending, reply),
            _ => Err(ClientError::Malformed),
        }
    }

    pub(crate) fn failed(&mut self, pending: Pending, e: pb::Error) -> Result<(), ClientError> {
        match &pending {
            Pending::CommitPart { .. }
            | Pending::AddAnew
            | Pending::Commits { .. }
            | Pending::Welcome { .. }
            | Pending::LinksWalked { .. }
            | Pending::LinksLookedAt { .. }
            | Pending::LinksPut { .. }
            | Pending::Claim { .. }
            | Pending::Claims { .. }
            | Pending::Commit { .. }
            | Pending::Segments { .. }
            | Pending::Lease { .. }
            | Pending::RestartLease { .. }
            | Pending::Groups => self.groups_refused(pending, e),
            Pending::Entries
            | Pending::Submit(..)
            | Pending::Relay(..)
            | Pending::Attestations
            | Pending::Attest(..) => self.history_refused(pending, e),
            Pending::CreateSpace
            | Pending::KeepOpen
            | Pending::Auth
            | Pending::SetTags
            | Pending::WakeTags(_)
            | Pending::Head
            | Pending::Publish
            | Pending::HostState
            | Pending::AskHost
            | Pending::OwnSteps { .. }
            | Pending::GiveSteps { .. } => self.session_refused(pending, e),
            Pending::LogAhead | Pending::LeftSegments { .. } => self.sign_in_refused(pending, e),
            // Asked and given again with the next connection.
            Pending::Names | Pending::GiveNames => Ok(()),
            Pending::Split
            | Pending::GiveBack
            | Pending::LostJoin
            | Pending::StartOver
            | Pending::StepsThere
            | Pending::GiveLost
            | Pending::GetLost => self.restoring_refused(pending, e),
            Pending::TokensOverdue(..)
            | Pending::Upload { .. }
            | Pending::RemoveUpload
            | Pending::OpenSet { .. }
            | Pending::Sets { .. }
            | Pending::DropSet { .. }
            | Pending::Tokens
            | Pending::Send { .. } => self.outbox_refused(pending, e),
            Pending::LineTokens => {
                self.line_refused();
                Ok(())
            }
            Pending::ReportKey
            | Pending::Reports
            | Pending::CloseReport
            | Pending::ReportMessage(..)
            | Pending::ReportKeys
            | Pending::Report
            | Pending::Profiles(..)
            | Pending::History { .. }
            | Pending::Posts { .. }
            | Pending::Thread { .. }
            | Pending::Headlines { .. }
            | Pending::PinLists { .. }
            | Pending::ControlRows { .. }
            | Pending::Deletions { .. } => self.messages_refused(pending, e),
            Pending::Presence
            | Pending::Statuses { .. }
            | Pending::Status { .. }
            | Pending::Idle
            | Pending::Voice => self.presence_refused(pending, e),
            Pending::Call(..) => self.call_refused(pending, e),
        }
    }
}

/// Whether `e` is about the pass shown, and not about what was asked.
fn pass_refused(e: &pb::Error) -> bool {
    [ErrorCode::StaleToken, ErrorCode::NotPermitted].contains(&e.code())
}
