//! What the server answers to the requests of the session with the server, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn session_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::MoveSpace { from, space }, Reply::MoveState(m)) => {
                let stage = match pb::move_state::State::try_from(m.state) {
                    Ok(pb::move_state::State::Ready) => MoveStage::Ready,
                    Ok(pb::move_state::State::Moved) => MoveStage::Moved,
                    _ => MoveStage::Copying,
                };
                self.out.tell(Event::MoveProgress {
                    from,
                    space,
                    stage,
                    to: m.space,
                })
            }
            (Pending::KeepReplica { from, space }, Reply::ReplicaState(r)) => {
                let stage = match pb::replica_state::State::try_from(r.state) {
                    Ok(pb::replica_state::State::Ready) => MoveStage::Ready,
                    Ok(pb::replica_state::State::Hub) => MoveStage::Moved,
                    _ => MoveStage::Copying,
                };
                self.out.tell(Event::ReplicaProgress {
                    from,
                    space,
                    stage,
                    to: r.space,
                })
            }
            (Pending::GatherReports { since }, Reply::GatheredReports(g)) => {
                self.session.ask_copy_head(&mut self.out, since, g.reports);
            }
            (Pending::CopyHead { since, reports }, Reply::Head(head)) => {
                self.sign_failover(since, reports, Some(&head));
            }
            (Pending::LeaveReport, Reply::Ok(_)) => {}
            (Pending::KeepOpen, _) => {}
            (Pending::CreateSpace, Reply::SpaceCreated(created)) => {
                self.out.tell(Event::SpaceCreated {
                    space: created.space,
                })
            }
            (Pending::Head, Reply::Head(head)) => self.admit_at(head),
            (Pending::Publish, Reply::Ok(_)) => self.newest_set_held(),
            (Pending::PublishIdentity, Reply::Ok(_)) => {}
            (Pending::HostState | Pending::AskHost, Reply::HostState(h)) => {
                self.out.tell(Event::HostState(h));
            }
            (Pending::SetWake, Reply::Ok(_)) => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn session_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            Pending::CreateSpace => self.out.tell(Event::SpaceRefused { message: e.message }),
            Pending::MoveSpace { .. } => self.out.tell(Event::MoveRefused {
                message: e.message,
                again: false,
            }),
            Pending::KeepReplica { from, space } => self.out.tell(Event::ReplicaRefused {
                from,
                space,
                message: e.message,
            }),
            // A server that gathers none (an older version, say): the
            // failover carries this member's report alone.
            Pending::GatherReports { since } => {
                self.session.ask_copy_head(&mut self.out, since, Vec::new())
            }
            Pending::CopyHead { since, reports } => self.sign_failover(since, reports, None),
            // Left again with the next round; a failover elsewhere then
            // counts this member's report only if it was left before.
            Pending::LeaveReport => {}
            // The next one is sent a minute later.
            Pending::KeepOpen => {}
            // The home or the hub refused the relay: the app reaches the
            // hub another way.
            Pending::Auth if self.relaying() => self.relay_ended(e.message),
            // Being moved here: opened once its move lands.
            Pending::Auth if code == ErrorCode::SpaceMoving => {
                let at = self.out.clock.now_ms + MOVING_RETRY_MS;
                let tries = self.session.count_moving_try();
                if tries == LEFT_TRIES {
                    self.fail(None, STILL_MOVING);
                }
                self.queue_request_at(at, Pending::Auth, Request::OpenSpace(pb::OpenSpace {}));
            }
            // A server that doesn't take it (an older one) gives this
            // device no wakes until it connects again.
            Pending::SetWake => self.out.tell(Event::WakeRefused {
                message: e.message,
                again: matches!(code, ErrorCode::SpaceMoved | ErrorCode::SpaceMoving),
            }),
            Pending::Auth if code == ErrorCode::DeviceRevoked => {
                self.set_fetching_entries(false);
                // What leaves it out, for the app to look into.
                if let Some(document) = e.newest_document {
                    self.offer_document(document);
                }
                self.out.tell(Event::DeviceRevoked);
                self.fail(None, e.message);
            }
            // A community moved before this device joined it: joined at
            // its hub instead, with the same invite.
            Pending::Head
                if code == ErrorCode::SpaceMoved
                    && !self.member()
                    && !e.moved_domain.is_empty() =>
            {
                self.set_submitting(false);
                self.out.tell(Event::JoinMoved {
                    domain: e.moved_domain,
                    space: e.moved_space,
                });
            }
            Pending::Auth | Pending::Head | Pending::Publish => {
                if matches!(pending, Pending::Publish) {
                    // Nobody can let this device in without them: they go
                    // again once it is in step the next time.
                    self.clear_published();
                    self.session.set_packages_dated(None);
                }
                self.set_fetching_entries(false);
                self.fail(None, e.message);
            }
            // Not this server's owner, or a server that doesn't tell.
            Pending::HostState => {}
            Pending::AskHost => self.fail(None, e.message),
            // Each server also takes the document at sign-in and from the
            // log's entries; a refused push loses nothing.
            Pending::PublishIdentity => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
