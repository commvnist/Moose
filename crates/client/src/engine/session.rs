//! The engine's part in the session: the order of what it does together with
//! other modules.

use crate::*;

impl Engine {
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

    pub(crate) fn server_name(&self) -> &str {
        self.session.server_name()
    }

    pub fn space(&self) -> u64 {
        self.session.space()
    }

    /// Opens this engine's space on a connection space 0's engine has
    /// signed in on; its answer signs this engine in.
    pub fn open_space(&mut self, now_ms: u64) {
        self.set_time(now_ms);
        if self.session.open_space(&mut self.out).is_some() {
            self.pump();
        }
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

    /// The numbers of the messages that this server lost as it was put back to
    /// an older backup: what this device holds of them is nowhere else.
    pub fn numbers_lost(&self) -> &[pb::NumbersLost] {
        self.messages.numbers_lost()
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
            (Pending::KeepOpen, _) => {}
            (Pending::CreateSpace, Reply::SpaceCreated(created)) => {
                self.out.tell(Event::SpaceCreated {
                    space: created.space,
                })
            }
            (Pending::Head, Reply::Head(head)) => self.admit_at(head),
            (Pending::Publish, Reply::Ok(_)) => self.newest_set_held(),
            (Pending::OwnSteps { skip }, Reply::Account(a)) => self.own_steps_came(skip, &a),
            (Pending::GiveSteps { .. }, Reply::Account(a)) => self.own_steps_given(&a),
            (Pending::HostState | Pending::AskHost, Reply::HostState(h)) => {
                self.out.tell(Event::HostState(h));
            }
            (Pending::SetTags, Reply::TagsSet(set)) => {
                if !self.wake.left(set) {
                    return Err(ClientError::Malformed);
                }
            }
            (Pending::WakeTags(_), Reply::Ok(_)) => {}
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
            // The next one is sent a minute later.
            Pending::KeepOpen => {}
            Pending::SetTags => {
                self.wake.not_left();
                self.out.tell(Event::WakeRefused { message: e.message });
            }
            Pending::WakeTags(text) => self.not_woken(*text, code),
            Pending::Auth if code == ErrorCode::DeviceRevoked => {
                self.set_fetching_entries(false);
                // The server's word takes no device off: a step may, and is
                // looked at here.
                let settled = (e.account).is_some_and(|account| self.sign_in_by_steps(&account));
                if !settled {
                    self.fail(None, e.message);
                }
            }
            Pending::Auth if code == ErrorCode::NotAuthenticated => {
                self.set_fetching_entries(false);
                self.out.tell(Event::NoAccount { message: e.message });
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
            Pending::GiveSteps { skip } => self.own_steps_refused(skip, code),
            // Asked again on the next connection.
            Pending::OwnSteps { .. } => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
