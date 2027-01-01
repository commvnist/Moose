//! The engine's part in calls: what it lends them, the order of what they do
//! together with other modules, and the server's answers.

use crate::call::{Around, CallReply, Calls, PendingCall, ToStep};
use crate::*;

impl Engine {
    /// The calls, to be changed, with what they may see and where what they ask
    /// and tell goes.
    pub(super) fn calls_parts(&mut self) -> (&mut Calls, Around<'_>, &mut Out) {
        let current = self.signed_in() && !self.fetching_entries();
        let listed = self.log_lists_this_device();
        let around = Around {
            me: self.keys.identity.public(),
            device: &self.keys.device,
            document: &self.keys.document,
            session: &self.session,
            community: self.replay.community.as_ref(),
            log: &self.replay.log,
            groups: &self.groups,
            current,
            listed,
            clock: self.out.clock,
        };
        (&mut self.calls, around, &mut self.out)
    }

    /// Joins `channel`'s call: asks the server for a LiveKit token ([`Event::CallToken`]), or for
    /// a ticket when the call is held elsewhere ([`Event::CallTicket`]),
    /// and from then on gives and gets its keys ([`Event::CallKeys`]).
    /// `via` is the server whose LiveKit this device
    /// would rather use, as the app measured (this server's own name for
    /// none other); the server keeps it only for the first device to join.
    /// Report LiveKit's participants with [`Engine::call_room`].
    pub fn join_call(&mut self, channel: Id, via: &str, now_ms: u64) {
        self.set_time(now_ms);
        let (_, around, _) = self.calls_parts();
        if let Some(why) = around.refuses_to_join(channel) {
            return self.fail(Some(channel), why);
        }
        // The person wants it, however often they were in and out just now.
        self.news();
        let (calls, around, out) = self.calls_parts();
        let to_step = calls.join_call(&around, out, channel, via);
        self.step_call(to_step);
        self.pump();
    }

    /// The devices LiveKit lists in `channel`'s room now (this device's
    /// own included or not), as the app reads them from LiveKit.
    pub fn call_room(&mut self, channel: Id, devices: &[PublicKey], now_ms: u64) {
        self.set_time(now_ms);
        let (calls, around, out) = self.calls_parts();
        if let Some(to_step) = calls.call_room(&around, out, channel, devices) {
            self.step_call(to_step);
            self.pump();
        }
    }

    /// The app has no connection to `channel`'s room for now: it doesn't see
    /// who leaves and who comes back, until it says anew who is there.
    pub fn call_room_unseen(&mut self, channel: Id) {
        if let Some(to_step) = self.calls.call_room_unseen(channel) {
            self.step_call(to_step);
        }
    }

    /// Frames of `device` have come for a second and none opened (`blind`), or
    /// they open again. The app says the first each second while it is so.
    pub fn call_blind(&mut self, channel: Id, device: &PublicKey, blind: bool, now_ms: u64) {
        self.set_time(now_ms);
        let now = self.out.clock.now_ms;
        if let Some(to_step) = self.calls.call_blind(channel, device, blind, now) {
            self.step_call(to_step);
            self.pump();
        }
    }

    /// Leaves `channel`'s call: forgets its keys. The app leaves LiveKit's room
    /// itself.
    pub fn leave_call(&mut self, channel: Id, now_ms: u64) {
        self.set_time(now_ms);
        let (calls, around, out) = self.calls_parts();
        calls.forget_call(&around, out, channel);
        self.pump();
    }

    /// Does what `channel`'s call needs now.
    fn step_call(&mut self, ToStep(channel): ToStep) {
        let (calls, around, out) = self.calls_parts();
        let Some(stepped) = calls.step_call(&around, out, channel) else {
            return;
        };
        // The log is fetched before the keys are passed on.
        if stepped.lacks {
            self.fetch_entries();
        }
        stepped.send(&mut self.out);
    }

    pub(super) fn calls_unlisted(&mut self) {
        let (calls, around, out) = self.calls_parts();
        calls.calls_unlisted(&around, out);
    }

    /// After reconnecting, or after the log moved: every call goes on.
    pub(crate) fn sync_calls(&mut self) {
        for channel in self.calls.channels() {
            let (calls, around, out) = self.calls_parts();
            let to_step = calls.sync_call(&around, out, channel);
            self.step_call(to_step);
        }
    }

    /// The connection dropped: nothing in flight will be answered.
    pub(super) fn calls_disconnected(&mut self) {
        for channel in self.calls.channels() {
            self.step_call(ToStep(channel));
        }
    }

    /// Lets time pass for calls: those with something due go on.
    pub(crate) fn calls_tick(&mut self) {
        for to_step in self.calls.calls_due(self.out.clock.now_ms) {
            self.step_call(to_step);
        }
        let (calls, around, out) = self.calls_parts();
        calls.tell_presences(&around, out);
    }

    pub(super) fn call_keys_came(&mut self, from: pb::CallKeysFrom) {
        let now_ms = self.out.clock.now_ms;
        if let Some(to_step) = self.calls.call_keys_came(from, now_ms) {
            self.step_call(to_step);
        }
    }

    // -- The server's answers -------------------------------------------------

    fn call_reply(&mut self, reply: CallReply) {
        let (calls, around, out) = self.calls_parts();
        if let Some(to_step) = calls.answered(&around, out, reply) {
            self.step_call(to_step);
        }
    }

    pub(super) fn call_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::Call(pending), reply) => {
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

    pub(super) fn call_refused(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        match pending {
            Pending::Call(PendingCall::Presence | PendingCall::Gone) => {}
            Pending::Call(PendingCall::Token { channel }) => {
                self.call_reply(CallReply::JoinRefused { channel, error: e })
            }
            Pending::Call(PendingCall::Keys { channel }) => {
                self.call_reply(CallReply::KeysRefused { channel, error: e })
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }
}
