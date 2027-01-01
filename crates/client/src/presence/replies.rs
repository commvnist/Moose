//! What the server answers to the requests of presence and statuses, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn presence_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Presence, Reply::Online(o)) => {
                // The server answers between events on this connection:
                // those before the answer are in it, later ones follow it.
                self.presence.online.members = o
                    .identities
                    .iter()
                    .filter_map(|k| PublicKey::from_bytes(k).ok())
                    .collect();
                self.presence.online.known = true;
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
