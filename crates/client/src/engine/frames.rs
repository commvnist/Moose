//! A connection's frames: what comes in, what each answers, and what goes
//! when the connection ends.

use crate::names::Names;
use crate::*;

impl Engine {
    /// The connection closed: forgets what was in flight. Call before
    /// passing frames from a new connection.
    pub fn disconnected(&mut self) {
        // An upload or a set asked for and not yet answered never will be.
        let mut lost = self.outbox.uploads_dropped();
        let sets: Vec<u64> = (self.out.requests.pending_requests())
            .filter_map(|pending| match pending {
                Pending::OpenSet { handle } => Some(*handle),
                _ => None,
            })
            .collect();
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
        self.out.requests.capture_unanswered(self.member());
        self.out.requests.changes_outlast_the_connection();
        self.outbox.renewing_disconnected(&mut self.out);
        Names::binding_disconnected(&mut self.out);
        self.out.requests.clear_request_connection();
        self.session.clear_relay_dates();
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
        self.out.requests.set_submitting(false);
        self.set_retried(false);
        // Heads are heard again from the next messages.
        self.history.disconnected();
        self.session.clear_published();
        self.session.set_packages_dated(None);
        self.presence.disconnected();
        self.calls_disconnected();
        self.divergence_disconnected();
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

    fn receive_frame(&mut self, frame: &[u8]) -> Result<(), ClientError> {
        let frame = server_frame(frame)?;
        if frame.space != self.space() {
            // Another space's engine on the same connection takes it.
            return Ok(());
        }
        match frame.frame {
            // The hub's, passed on by the home: taken as if from the hub.
            Some(Frame::FromHub(bytes)) => {
                let hub_space = match (self.session.reading(), self.relaying()) {
                    (Some((_, space)), true) => *space,
                    _ => return Ok(()),
                };
                let inner = server_frame(&bytes)?;
                if inner.space != hub_space
                    || matches!(inner.frame, Some(Frame::FromHub(_) | Frame::RelayEnded(_)))
                {
                    return Err(ClientError::Malformed);
                }
                self.take_frame(inner.frame)
            }
            Some(Frame::RelayEnded(ended)) => {
                if self.relaying() {
                    self.relay_ended(ended.reason);
                }
                Ok(())
            }
            other => self.take_frame(other),
        }
    }

    /// The relay through the home ended: what was in flight is lost, as on
    /// a dropped connection.
    pub(crate) fn relay_ended(&mut self, reason: String) {
        self.disconnected();
        self.out.tell(Event::RelayEnded { reason });
    }

    fn take_frame(&mut self, frame: Option<Frame>) -> Result<(), ClientError> {
        match frame {
            Some(Frame::Challenge(c)) => self.challenged(c),
            Some(Frame::Response(r)) => {
                let dated = self.session.take_relay_date(r.request_id);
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
                if let (Some(dated), Some(reply)) = (dated, &r.result)
                    && !matches!(reply, Reply::Error(_))
                {
                    self.session.relay_date_taken(dated);
                }
                let clock_ms = self.clock_ms();
                match r.result {
                    Some(Reply::Error(e))
                        if e.code == ErrorCode::RateLimited as i32
                            && (!matches!(pending, Pending::Auth) || self.session.opens_own_space())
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
                            // Every other change would wait behind it.
                            && !carries_lost(&pending)
                            // Any answer to it will do.
                            && !matches!(pending, Pending::TokensOverdue(_))
                            // Made anew: there may be a newer one by then.
                            && !matches!(request, Request::SetStatus(_))
                            // Also the answer to a fourth unfinished set,
                            // which no wait changes.
                            && !matches!(pending, Pending::OpenSet { .. }) =>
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
                    // Nothing was done: this device's clock was set anew.
                    Some(Reply::Error(e))
                        if e.code == ErrorCode::Clock as i32
                            && self.session.reading().is_some()
                            && dated.is_some_and(|dated| {
                                self.session.relay_date_refused(dated, clock_ms)
                            }) =>
                    {
                        let tries = dated.map_or(0, |dated| dated.tries + 1);
                        self.send_relayed(pending, request, tries);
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
            // Nothing of the community is followed here.
            Some(Frame::Event(_)) if self.session.only_signs_in() => Ok(()),
            Some(Frame::Event(e)) => {
                // A server the log no longer names as the hub is followed
                // only for log entries: messages, commits and the rest
                // come from the hub alone.
                if self.moved_away().is_some()
                    && !matches!(e.event, Some(pb::event::Event::EntryAppended(_)))
                {
                    return Ok(());
                }
                self.news();
                self.event(e.event);
                Ok(())
            }
            Some(Frame::FromHub(_) | Frame::RelayEnded(_)) | None => Err(ClientError::Malformed),
        }
    }

    // -- Requests -----------------------------------------------------------

    /// Sends a request to the hub through the home ([`Engine::relay_through`]):
    /// signed for the hub, in a `ToHub` frame, or several carrying its
    /// parts when it passes the frame limit; answered once, whole. `tries`:
    /// how often it was refused for its date.
    pub(crate) fn send_relayed(&mut self, pending: Pending, request: Request, tries: u8) {
        let Some((hub, hub_space)) = self.session.reading().cloned() else {
            return;
        };
        let id = self.out.requests.allocate_request_id();
        let clock_ms = self.clock_ms();
        let dated = self.session.dated_relayed_request(id, clock_ms, tries);
        let signed = self.keys.device.sign(
            Purpose::HubRequest,
            pb::HubRequest {
                hub,
                space: hub_space,
                frame: Some(pb::ClientFrame {
                    request_id: id,
                    space: hub_space,
                    request: Some(request.clone()),
                }),
                time: dated.at,
                nonce: moose_core::keys::random_bytes::<16>().to_vec(),
                device_key: self.keys.device.public().to_vec(),
            }
            .encode_to_vec(),
        );
        let frame = |to_hub: pb::ToHub| {
            pb::ClientFrame {
                request_id: id,
                space: self.space(),
                request: Some(Request::ToHub(to_hub)),
            }
            .encode_to_vec()
        };
        if signed.encoded_len() + 64 <= MAX_WHOLE_FRAME_BYTES {
            let whole = frame(pb::ToHub {
                request: Some(signed),
                ..Default::default()
            });
            self.out.frame(whole);
        } else {
            let bytes = signed.encode_to_vec();
            let count = bytes.len().div_ceil(COMMIT_PART_BYTES);
            let parts: Vec<Vec<u8>> = bytes
                .chunks(COMMIT_PART_BYTES)
                .enumerate()
                .map(|(i, part)| {
                    frame(pb::ToHub {
                        request: None,
                        part: part.to_vec(),
                        more: i + 1 < count,
                    })
                })
                .collect();
            for part in parts {
                self.out.frame(part);
            }
        }
        self.out
            .requests
            .insert_inflight_request(id, pending, request);
    }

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
        self.request(
            Pending::Auth,
            Request::Auth(pb::Auth {
                identity_document: Some(self.keys.document.clone()),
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
            Pending::MoveSpace { .. }
            | Pending::KeepReplica { .. }
            | Pending::GatherReports { .. }
            | Pending::CopyHead { .. }
            | Pending::LeaveReport
            | Pending::KeepOpen
            | Pending::CreateSpace
            | Pending::Head
            | Pending::Publish
            | Pending::PublishIdentity
            | Pending::HostState
            | Pending::AskHost
            | Pending::SetWake => self.session_answered(pending, reply),
            Pending::Split
            | Pending::GiveBack
            | Pending::LostJoin
            | Pending::OwnKeysHead
            | Pending::OwnKeys => self.divergence_answered(pending, reply),
            Pending::TokensOverdue(..)
            | Pending::Send { .. }
            | Pending::Tokens
            | Pending::Upload { .. }
            | Pending::RemoveUpload
            | Pending::OpenSet { .. }
            | Pending::Sets { .. }
            | Pending::DropSet => self.outbox_answered(pending, reply),
            Pending::Entries
            | Pending::Submit(..)
            | Pending::Relay(..)
            | Pending::Attestations
            | Pending::Attest(..) => self.history_answered(pending, reply),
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
            | Pending::KeyringClaim { .. } => self.groups_answered(pending, reply),
            Pending::WebhookPosts
            | Pending::ReportKey
            | Pending::Reports
            | Pending::CloseReport
            | Pending::ReportMessage(..)
            | Pending::ReportKeys(..)
            | Pending::Report { .. }
            | Pending::History { .. }
            | Pending::Posts { .. }
            | Pending::Thread { .. }
            | Pending::Headlines { .. }
            | Pending::Numbers { .. }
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
            | Pending::KeyringClaim { .. }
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
            | Pending::MoveSpace { .. }
            | Pending::KeepReplica { .. }
            | Pending::GatherReports { .. }
            | Pending::CopyHead { .. }
            | Pending::LeaveReport
            | Pending::KeepOpen
            | Pending::Auth
            | Pending::SetWake
            | Pending::Head
            | Pending::Publish
            | Pending::HostState
            | Pending::AskHost
            | Pending::PublishIdentity => self.session_refused(pending, e),
            Pending::LogAhead | Pending::LeftSegments { .. } => self.sign_in_refused(pending, e),
            Pending::Split
            | Pending::GiveBack
            | Pending::LostJoin
            | Pending::OwnKeysHead
            | Pending::OwnKeys => self.divergence_refused(pending, e),
            Pending::TokensOverdue(..)
            | Pending::Upload { .. }
            | Pending::RemoveUpload
            | Pending::OpenSet { .. }
            | Pending::Sets { .. }
            | Pending::DropSet
            | Pending::Tokens
            | Pending::Send { .. } => self.outbox_refused(pending, e),
            Pending::ReportKey
            | Pending::Reports
            | Pending::CloseReport
            | Pending::ReportMessage(..)
            | Pending::ReportKeys(..)
            | Pending::Report { .. }
            | Pending::WebhookPosts
            | Pending::History { .. }
            | Pending::Posts { .. }
            | Pending::Thread { .. }
            | Pending::Headlines { .. }
            | Pending::Numbers { .. }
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
