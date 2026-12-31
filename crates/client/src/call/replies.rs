//! What the server answers to the requests of live calls, and its refusals.

use crate::*;

impl Engine {
    pub(crate) fn call_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Call(pending), reply) => {
                use call::{CallReply, PendingCall};
                let reply = match (pending, reply) {
                    (PendingCall::Token { channel }, Reply::VoiceToken(token)) => {
                        CallReply::Token { channel, token }
                    }
                    (PendingCall::Token { channel }, Reply::CallTicket(issued)) => {
                        CallReply::Ticket {
                            channel,
                            via: issued.via,
                            ticket: issued.ticket.ok_or(ClientError::Malformed)?,
                        }
                    }
                    (PendingCall::Keys { channel }, Reply::CallKeysSent(sent)) => {
                        CallReply::Keys { channel, sent }
                    }
                    (PendingCall::Presence, Reply::Ok(_)) | (PendingCall::Gone, _) => return Ok(()),
                    _ => return Err(ClientError::Malformed),
                };
                self.call_reply(reply);
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn call_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        match pending {
            Pending::Call(call::PendingCall::Presence | call::PendingCall::Gone) => {}
            Pending::Call(call::PendingCall::Token { channel }) => {
                self.call_reply(call::CallReply::JoinRefused { channel, error: e })
            }
            Pending::Call(call::PendingCall::Keys { channel }) => {
                self.call_reply(call::CallReply::KeysRefused { channel, error: e })
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
