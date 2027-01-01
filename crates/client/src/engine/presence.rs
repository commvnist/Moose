//! The engine's part in presence and statuses: what it lends them, the order
//! of what they do together with other modules, and the server's answers.

use moose_core::community::Community;

use crate::names::Names;
use crate::out::Clock;
use crate::presence::{Around, Statuses};
use crate::session::Session;
use crate::*;

/// What statuses may see of the engine.
fn around<'a>(
    keys: &'a Keys,
    session: &'a Session,
    community: Option<&'a Community>,
    names: &'a Names,
    clock: Clock,
) -> Around<'a> {
    Around {
        me: keys.identity.public(),
        device: &keys.device,
        session,
        community,
        names,
        clock,
    }
}

impl Engine {
    /// The statuses, to be changed, with what they may see and where what they
    /// ask and tell goes.
    fn presence_parts(&mut self) -> (&mut Statuses, Around<'_>, &mut Out) {
        let around = around(
            &self.keys,
            &self.session,
            self.community.as_ref(),
            &self.names,
            self.out.clock,
        );
        (self.presence.statuses_mut(), around, &mut self.out)
    }

    /// The app shows and sets statuses, so they are read, and the server is
    /// told when it isn't known yet whether this member appears offline.
    /// Call it before connecting.
    pub fn use_statuses(&mut self) {
        self.presence.statuses_mut().use_statuses();
    }

    /// What this member shows here, and where the app has it from. Before a
    /// connection it may give what it kept, so that whoever appears offline
    /// stays so; then, on every connection, what it read since signing in
    /// there: until then nothing is posted, and nobody is shown again.
    pub fn set_status(&mut self, wish: Wish, from: Source, now_ms: u64) {
        self.set_time(now_ms);
        let (statuses, around, _) = self.presence_parts();
        statuses.set_status(&around, wish, from);
        self.pump();
    }

    /// Whether this device is used, in the space 0 of its account's home,
    /// which tells the account's devices whether any is
    /// ([`Event::AccountActivity`]).
    pub fn set_idle(&mut self, idle: bool, now_ms: u64) {
        self.set_time(now_ms);
        self.presence.statuses_mut().set_idle(idle);
        self.pump();
    }

    /// Whether this server keeps statuses; false before signing in.
    pub fn statuses_served(&self) -> bool {
        self.presence.statuses().statuses_served()
    }

    /// Whether the server tells others this member is offline; `None`
    /// before it said.
    pub fn status_hidden(&self) -> Option<bool> {
        self.presence.statuses().status_hidden()
    }

    /// What `member` says of themselves now; `None` where they said
    /// nothing, or nothing that counts.
    pub fn status_of(&self, member: &PublicKey) -> Option<Status> {
        let server_now = self.session.server_clock.at(self.out.clock.now);
        self.presence.statuses().status_of(server_now, member)
    }

    /// What the server is told at sign-in.
    pub(crate) fn hidden_said(&self) -> pb::Hidden {
        self.presence.statuses().hidden_said()
    }

    /// Whether this member appears offline; `None` while that isn't known
    /// and still may be.
    pub(crate) fn appears_offline(&self) -> Option<bool> {
        let now_ms = self.out.clock.now_ms;
        self.presence.statuses().appears_offline(now_ms)
    }

    /// When [`Engine::appears_offline`] stops waiting for the app (ms).
    pub(crate) fn statuses_undecided_until(&self) -> Option<u64> {
        let now_ms = self.out.clock.now_ms;
        self.presence.statuses().statuses_undecided_until(now_ms)
    }

    /// Signed in.
    pub(crate) fn statuses_ready(&mut self, served: bool, hidden: bool) {
        let (now_ms, relaying) = (self.out.clock.now_ms, self.relaying());
        let statuses = self.presence.statuses_mut();
        statuses.statuses_ready(now_ms, relaying, served, hidden);
    }

    /// Reads and posts what is due.
    pub(crate) fn statuses_due(&mut self) {
        let (statuses, around, out) = self.presence_parts();
        if !statuses.begin_due(&around, out) {
            return;
        }
        // What is posted goes by whether the newest names key is here.
        self.look_for_names_key();
        let (statuses, around, out) = self.presence_parts();
        statuses.read_and_post(&around, out);
    }

    pub(crate) fn statuses_read(
        &mut self,
        after: Vec<u8>,
        through: Vec<u8>,
        held: Vec<PublicKey>,
        answer: pb::Statuses,
    ) {
        let (statuses, around, out) = self.presence_parts();
        statuses.statuses_read(&around, out, after, through, held, answer);
    }

    /// The server didn't give them.
    pub(crate) fn statuses_refused(&mut self, code: ErrorCode) {
        let now_ms = self.out.clock.now_ms;
        self.presence.statuses_mut().statuses_refused(now_ms, code);
    }

    /// One changed.
    pub(crate) fn status_changed(&mut self, row: pb::StatusRow) {
        let (statuses, around, out) = self.presence_parts();
        statuses.status_changed(&around, out, row);
    }

    /// Some may open now that didn't.
    pub(crate) fn reopen_statuses(&mut self) {
        self.presence.statuses_mut().reopen();
    }

    /// The newest one seen of each member, for the saved state.
    pub(crate) fn statuses_seen(&self) -> Vec<pb::StatusSeen> {
        self.presence.statuses().statuses_seen()
    }

    /// Takes in what was saved of that, for whoever the log has now.
    pub(crate) fn statuses_were_seen(&mut self, saved: &[pb::StatusSeen]) {
        let community = self.community.as_ref();
        self.presence
            .statuses_mut()
            .statuses_were_seen(community, saved);
    }

    /// After an entry of the log: whoever is out has no status here, and one
    /// counts by the devices its member has now.
    pub(crate) fn statuses_after(&mut self, entry: &pb::CommunityEntry) {
        let (statuses, around, out) = self.presence_parts();
        statuses.statuses_after(&around, out, entry);
    }

    /// The server took it, or says what is there instead.
    pub(crate) fn status_kept(
        &mut self,
        sealed: Option<Vec<u8>>,
        hidden: Option<bool>,
        answer: pb::StatusKept,
    ) {
        let (statuses, around, out) = self.presence_parts();
        statuses.status_kept(&around, out, sealed, hidden, answer);
    }

    pub(crate) fn status_refused(&mut self, code: ErrorCode) {
        let now_ms = self.out.clock.now_ms;
        self.presence.statuses_mut().status_refused(now_ms, code);
    }

    /// A text of this member's own was seen here.
    pub(crate) fn seen_from(&mut self, sender: &PublicKey) {
        let me = self.identity();
        self.presence.statuses_mut().seen_from(me, sender);
    }

    /// When there is something to do next (ms).
    pub(crate) fn statuses_wakeup(&self) -> Option<u64> {
        let around = around(
            &self.keys,
            &self.session,
            self.community.as_ref(),
            &self.names,
            self.out.clock,
        );
        self.presence.statuses().statuses_wakeup(&around)
    }

    /// Whether this connection has heard who is online.
    pub(crate) fn online_known(&self) -> bool {
        self.presence.online_known()
    }

    /// Built anew, presence is used as it was by `before`.
    pub(crate) fn presence_goes_on_as(&mut self, before: &Self) {
        self.presence.goes_on_as(&before.presence);
    }

    // -- The server's answers -------------------------------------------------

    pub(crate) fn presence_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Presence, Reply::Online(o)) => {
                // The server answers between events on this connection:
                // those before the answer are in it, later ones follow it.
                let listed = o
                    .identities
                    .iter()
                    .filter_map(|k| PublicKey::from_bytes(k).ok())
                    .collect();
                self.presence.online_listed(listed);
                self.online_changed();
                self.out.tell(Event::CommunityChanged);
            }
            (
                Pending::Statuses {
                    after,
                    through,
                    held,
                },
                Reply::Statuses(s),
            ) => self.statuses_read(after, through, held, s),
            (Pending::Status { sealed, hidden }, Reply::StatusKept(kept)) => {
                self.status_kept(sealed, hidden, kept);
            }
            (Pending::Idle, Reply::Ok(_)) => {}
            (Pending::Voice, Reply::Voice(v)) => {
                self.calls.voice_listed(v.rooms, self.clock_ms());
                self.out.tell(Event::CommunityChanged);
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn presence_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            // Shown as offline until the next connection asks again.
            Pending::Presence => {}
            Pending::Statuses { .. } => self.statuses_refused(code),
            Pending::Status { .. } => self.status_refused(code),
            // Told again when it changes, or on the next connection.
            Pending::Idle => {}
            // Shown as empty until the next connection asks again.
            Pending::Voice => {}
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
