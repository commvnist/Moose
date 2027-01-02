//! What the server answers to the requests of logs that parted, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn divergence_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Split, Reply::Entries(e)) => self.split_read(Some(e)),
            (Pending::GiveBack, Reply::EntryAccepted(_)) => self.given_back(),
            (Pending::LostJoin, Reply::Entries(e)) => self.join_found(e),
            (Pending::OwnKeysHead, Reply::Head(head)) => self.give_own_keys(&head),
            (Pending::OwnKeys, Reply::EntryAccepted(_)) => self.look_for_join(),
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn divergence_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            Pending::Split if matches!(code, ErrorCode::NotAMember | ErrorCode::Banned) => {
                self.split_kept_from_me();
            }
            Pending::Split => self.split_read(None),
            Pending::GiveBack => self.give_back_refused(code),
            Pending::LostJoin => self.join_still_lost(),
            Pending::OwnKeysHead | Pending::OwnKeys => self.look_for_join(),
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
