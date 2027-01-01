//! The engine's part in the session: what it lends it, and the order of what
//! it does together with other modules.

use moose_core::community::Hub;

use crate::session::{self, Around, Session};
use crate::*;

impl Engine {
    /// The session, to be changed, with what it may see and where what it asks
    /// and tells goes.
    fn session_parts(&mut self) -> (&mut Session, Around<'_>, &mut Out) {
        let around = Around {
            fetching: self.fetching_entries(),
            community: self.replay.community.as_ref(),
            identity: &self.keys.identity,
            clock: self.out.clock,
        };
        (&mut self.session, around, &mut self.out)
    }

    /// An engine for a space other than the community (a conversation),
    /// which [`Engine::open_space`] opens once space 0's engine has
    /// signed in on the same connection.
    pub fn in_space(
        keys: crate::Keys,
        server_name: &str,
        space: u64,
        intent: Intent,
    ) -> Result<Self, ClientError> {
        let mut engine = Self::new(keys, server_name, intent)?;
        engine.session.set_space(space);
        Ok(engine)
    }

    pub fn space(&self) -> u64 {
        self.session.space()
    }

    /// Makes this space 0 engine sign in only, for the other spaces on its
    /// connection: it reads and writes nothing of the server's community,
    /// whose log moved it to another hub, where another engine follows it.
    pub fn sign_in_only(&mut self) {
        self.session.sign_in_only();
    }

    /// Opens this engine's space on a connection space 0's engine has
    /// signed in on; its answer signs this engine in. A conversation whose
    /// log names another hub raises [`Event::Moved`] instead.
    pub fn open_space(&mut self, now_ms: u64) {
        self.set_time(now_ms);
        let (session, around, out) = self.session_parts();
        if session.open_space(&around, out).is_some() {
            self.pump();
        }
    }

    pub(crate) fn hub_name(&self) -> &str {
        self.session.hub_name()
    }

    pub(crate) fn hub_space(&self) -> u64 {
        self.session.hub_space()
    }

    /// The hub this conversation's log names, if it isn't this engine's
    /// server and space (the ones left, while reading a replica).
    pub(crate) fn moved_away(&self) -> Option<Hub> {
        self.session.moved_away(self.replay.community.as_ref())
    }

    /// Reads this conversation or community from a replica, `space` on
    /// `server_name` (a member's home or a server its log names that
    /// keeps one, [`Engine::ask_replica`]), while its hub can't be
    /// reached: call [`Engine::open_space`] on that server's connection
    /// next. Everything read is checked as it is from the hub (entries
    /// against the log held, messages by their groups); nothing is
    /// written, and a text sent meanwhile fails at once.
    /// [`Engine::back_to_hub`] returns, to space 0 for a community at its
    /// founding server, signed in on its connection again. Refused for a
    /// log not yet held, and while reading.
    pub fn read_at(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        let (session, around, _) = self.session_parts();
        session.may_read_at(&around, server_name)?;
        self.disconnected();
        self.session.reads_at(&mut self.out, server_name, space);
        Ok(())
    }

    /// Reaches this conversation's hub through this device's home,
    /// `server_name`, which keeps its replica `space`: every request goes
    /// signed for the hub in a `ToHub` frame on the replica's space there,
    /// and the hub's answers and events come back, so the device needs no
    /// connection of its own to the hub. Call [`Engine::open_space`] on the
    /// home's connection next; [`Event::RelayEnded`] says when the relay
    /// ends, and [`Engine::back_to_hub`] returns. Refused as
    /// [`Engine::read_at`] is.
    pub fn relay_through(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        let (session, around, _) = self.session_parts();
        session.may_relay(&around)?;
        self.read_at(server_name, space)?;
        self.session.starts_relaying(&mut self.out);
        Ok(())
    }

    /// Whether this engine reaches its hub through its home
    /// ([`Engine::relay_through`]).
    pub fn is_relayed(&self) -> bool {
        self.session.relaying()
    }

    /// Stops reading a replica ([`Engine::read_at`]) or relaying through
    /// the home ([`Engine::relay_through`]) and returns to the
    /// conversation's hub: call [`Engine::open_space`] on its connection
    /// next. A relay's end goes out first: send this engine's frames on
    /// the home's connection before opening it at the hub. False when
    /// neither.
    pub fn back_to_hub(&mut self) -> bool {
        let Some(left) = self.session.leaves_copy(&mut self.out) else {
            return false;
        };
        self.disconnected();
        self.session.back_at(left);
        true
    }

    /// Whether this engine reads a replica ([`Engine::read_at`]), and
    /// sends nothing.
    pub fn is_reading(&self) -> bool {
        self.session.is_reading()
    }

    /// Asks this server (space 0's engine) to keep a replica of the
    /// conversation hosted at `from` as `space`, whose founding entry is
    /// `root`, for its members at home here to read when the hub can't be
    /// reached; [`Event::ReplicaProgress`] says how far it got, or
    /// [`Event::ReplicaRefused`] why it keeps none.
    pub fn ask_replica(
        &mut self,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        self.session.ask_replica(&mut self.out, from, space, root);
        self.pump();
    }

    /// Signs the change that turns this conversation's replicas on its
    /// members' homes on or off (any member may); off, its history is on
    /// its hub alone, and the homes delete theirs.
    pub fn set_replicas_on_homes(&mut self, on: bool, now_ms: u64) -> bool {
        self.change(session::replicas_on_homes(on), now_ms)
    }

    /// Signs the change that adds `add` to the servers keeping copies of
    /// this conversation besides its members' homes, and removes `remove`
    /// (any member may); copies on homes stay as they are. A server added
    /// copies it only if it shares a network with the hub.
    pub fn set_replica_servers(&mut self, add: &[String], remove: &[String], now_ms: u64) -> bool {
        let (_, around, _) = self.session_parts();
        let change = around.replica_servers(add, remove);
        self.change(change, now_ms)
    }

    /// Follows this conversation to the hub its log names, `server_name`
    /// and `space` there, keeping its log, groups and keys: call
    /// [`Engine::open_space`] on that server's connection next. Refused
    /// for any other server or space, since only the log says where it is.
    pub fn move_to(&mut self, server_name: &str, space: u64) -> Result<(), ClientError> {
        let (session, around, _) = self.session_parts();
        let hub = session.may_move_to(&around, server_name, space)?;
        self.disconnected();
        let from = self.here();
        self.session.moves_to(&mut self.out, &hub);
        self.moved_from(&from);
        Ok(())
    }

    /// Asks this server (space 0's engine) to copy the conversation
    /// hosted at `from` as `space`, whose founding entry is `root`, for a
    /// move here; [`Event::MoveProgress`] says how far it got. Ask again
    /// until it is ready. It carries this member's grant to copy it here,
    /// for a week, which a server that is no member's home needs.
    pub fn ask_move(
        &mut self,
        from: &str,
        space: u64,
        root: moose_core::community::Hash,
        now_ms: u64,
    ) {
        self.set_time(now_ms);
        let (session, around, out) = self.session_parts();
        session.ask_move(&around, out, from, space, root);
        self.pump();
    }

    /// Signs and submits the move of this conversation to `domain`, where
    /// a copy is ready as `space` ([`Engine::ask_move`]). Once it lands,
    /// [`Event::Moved`] follows; a refusal raises [`Event::MoveRefused`].
    /// `reason` is `Manual` for a person's choice, `Placement` for
    /// [`Engine::hub_choice`]'s.
    pub fn move_hub(
        &mut self,
        domain: &str,
        space: u64,
        reason: pb::MoveReason,
        now_ms: u64,
    ) -> bool {
        let (_, around, _) = self.session_parts();
        let change = around.hub_move(domain, space, reason);
        self.change(change, now_ms)
    }

    /// While reading a copy of this conversation ([`Engine::read_at`]: the
    /// replica at this device's home, or one a server keeps for the hub's
    /// network) because its hub can't be reached: asks the copy's server
    /// for the reports other members left there and at the other servers
    /// the log names (`GatherReports`), then signs this member's report
    /// that the hub has been out of reach since `since_ms`, and the
    /// failover move to the copy carrying it and the gathered reports that
    /// verify and the move takes (its own alone where the server gathers
    /// none, or the move takes none of them), and submits it to the copy's server, which
    /// takes it once it too has found the hub out of reach for 15 minutes.
    /// Once it lands, [`Event::Moved`] follows to the copy, now the hub; a
    /// refusal raises [`Event::Failed`]. False, sending nothing, unless
    /// reading a copy as a member with the whole log, or with the report
    /// under 15 minutes.
    pub fn fail_over(&mut self, since_ms: u64, now_ms: u64) -> bool {
        self.set_time(now_ms);
        let (session, around, out) = self.session_parts();
        let asked = session.fail_over(&around, out, since_ms).is_some();
        if asked {
            self.pump();
        }
        asked
    }

    /// While reading a copy of this conversation because its hub has been
    /// out of reach since `since_ms`, 15 minutes or more: signs this
    /// member's report of it and leaves it with the copy's server
    /// (`LeaveReport`), which keeps it an hour, so a member failing over
    /// elsewhere can carry it. False, sending nothing, unless reading a
    /// copy as a member, or with the report under 15 minutes.
    pub fn leave_report(&mut self, since_ms: u64, now_ms: u64) -> bool {
        self.set_time(now_ms);
        let (session, around, out) = self.session_parts();
        let asked = session.leave_report(&around, out, since_ms).is_some();
        if asked {
            self.pump();
        }
        asked
    }

    /// Asks the server for its head, answer unread, so a connection that has
    /// sent nothing else in a while isn't closed as idle: the server closes
    /// one silent for 120 seconds, and a browser can't send a WebSocket
    /// ping.
    pub fn keep_open(&mut self, now_ms: u64) {
        self.set_time(now_ms);
        self.session.keep_open(&mut self.out);
        self.pump();
    }

    pub(crate) fn fail_over_again(&mut self, refused: &Signed) {
        let (session, around, out) = self.session_parts();
        session.fail_over_again(&around, out, refused);
    }

    /// Signs the failover to the copy read and submits it, once the copy's
    /// head is heard, or the server gave none.
    fn sign_failover(&mut self, since: u64, gathered: Vec<Signed>, head: Option<&pb::Head>) {
        let (session, around, _) = self.session_parts();
        let Some(own) = session.failover_report(&around, since) else {
            return;
        };
        let c = match self.as_copied(head) {
            Ok(c) => c,
            Err(why) => return self.fail(None, why),
        };
        let (session, around, _) = self.session_parts();
        let entry = match session.failover_entry(&around, &c, own, gathered) {
            Ok(entry) => entry,
            Err(why) => return self.fail(None, why),
        };
        if let Err(why) = self.failover_wins(&c, &entry) {
            return self.fail(None, why);
        }
        // Nothing else is submitted while reading, so nothing is in flight.
        self.submit(entry, String::new());
        self.pump();
    }

    /// Gives an engine restored as a member the [`Intent::Found`] or
    /// [`Intent::Start`] that founded its community or conversation, while
    /// the app has not yet seen the setup done ([`Engine::is_set_up`]):
    /// once caught up, it submits the channels and invites the log lacks.
    /// The engine keeps those only in memory until they land, so restored
    /// it would sign in only, and what a restart cut off after the
    /// founding would never be sent. Ignored for any other intent, or by a
    /// non-member, whose founding the app starts again.
    pub fn resume_setup(&mut self, intent: Intent) {
        self.session.resume_setup(intent);
    }

    /// Takes only a community whose founding entry hashes to `root`, as
    /// the invite link (or the saved server list) named it.
    pub fn pin_root(&mut self, root: moose_core::community::Hash) {
        self.session.pin_root(root);
    }

    /// Whether this server deletes messages by their timer, as it said when
    /// this device signed in.
    pub fn hub_clears(&self) -> bool {
        self.session.hub_clears()
    }

    /// The largest file this server takes, in bytes before padding, as it said
    /// when this device signed in; 0 where it hasn't said.
    pub fn max_file(&self) -> u64 {
        self.session.max_file()
    }

    /// The largest file a library channel takes here, as [`Engine::max_file`];
    /// 0 where it takes none.
    pub fn max_library_file(&self) -> u64 {
        self.session.max_library_file()
    }

    /// The most files in one release here, never more than
    /// [`MAX_RELEASE_FILES`](crate::MAX_RELEASE_FILES).
    pub fn max_release_files(&self) -> u32 {
        self.session.max_release_files().min(MAX_RELEASE_FILES)
    }

    /// The secret path a private server's addresses start with, as it said
    /// when this device signed in; none anywhere else. Kept out of logs and
    /// of this engine's saved state.
    pub fn door(&self) -> Option<&str> {
        self.session.door()
    }

    /// Before a frame or a tick at `now_ms`: what a clock nobody sets, from
    /// whatever start, says then (ms). By it the engine notices that this
    /// device's was set anew, and doesn't go by what it knew of the server's.
    pub fn steady(&mut self, now_ms: u64, steady_ms: u64) {
        self.session.clocks_run(now_ms, steady_ms);
    }

    // -- Crate-internal access to the session state ---------------------------

    pub(crate) fn signed_in(&self) -> bool {
        self.session.signed_in()
    }

    pub(crate) fn member(&self) -> bool {
        self.session.member()
    }

    pub(crate) fn removed(&self) -> bool {
        self.session.removed()
    }

    pub(crate) fn relaying(&self) -> bool {
        self.session.relaying()
    }

    #[cfg(test)]
    pub(crate) fn packages_dated(&self) -> Option<(u64, u64)> {
        self.session.packages_dated()
    }

    pub(crate) fn set_member(&mut self, member: bool) {
        self.session.set_member(member);
    }

    // -- The server's answers -------------------------------------------------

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
                self.out.requests.set_submitting(false);
                self.out.tell(Event::JoinMoved {
                    domain: e.moved_domain,
                    space: e.moved_space,
                });
            }
            Pending::Auth | Pending::Head | Pending::Publish => {
                if matches!(pending, Pending::Publish) {
                    // Nobody can let this device in without them: they go
                    // again once it is in step the next time.
                    self.session.clear_published();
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
