//! What the server answers to the requests of logs that parted, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn restoring_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Split, Reply::Entries(e)) => self.split_read(Some(e)),
            (Pending::GiveBack, Reply::EntryAccepted(_)) => self.given_back(),
            (Pending::LostJoin, Reply::Entries(e)) => self.join_found(e),
            (Pending::StartOver, Reply::EntryAccepted(_)) => {
                self.with_restoring(|restoring, host| restoring.start_accepted(host));
            }
            // The log tells of it, or has gone on meanwhile, and it is tried
            // again after that.
            (Pending::StepsThere, Reply::EntryAccepted(_)) => {}
            (Pending::GiveLost, Reply::Ok(_)) => {
                self.with_restoring(|restoring, host| restoring.lost_taken(host));
            }
            (Pending::GetLost, Reply::Entries(e)) => {
                self.with_restoring(|restoring, host| restoring.lost_came(host, Some(e)));
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn restoring_refused(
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
            Pending::StartOver => {
                self.with_restoring(|restoring, host| restoring.start_refused(host, code));
            }
            Pending::StepsThere => {}
            // The server keeps no more of this member's.
            Pending::GiveLost => {}
            Pending::GetLost => {
                self.with_restoring(|restoring, host| restoring.lost_came(host, None));
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
