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
                self.online = o
                    .identities
                    .iter()
                    .filter_map(|k| PublicKey::from_bytes(k).ok())
                    .collect();
                self.presence_known = true;
                self.online_changed();
                self.events.push(Event::CommunityChanged);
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
                // As for presence: events before the answer are in it.
                self.voice.clear();
                // A call that went on while away keeps its start; one that
                // ended is forgotten, and one begun meanwhile isn't dated.
                let mut started = std::mem::take(&mut self.call_started);
                for room in v.rooms {
                    self.voice_changed(room, false);
                }
                started.retain(|channel, _| self.voice.contains_key(channel));
                self.call_started = started;
                self.voice_known = true;
                self.events.push(Event::CommunityChanged);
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
