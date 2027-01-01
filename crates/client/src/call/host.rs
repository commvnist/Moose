use moose_proto::Message as _;

use super::PendingCall;
use crate::{Engine, Event, Id, Pending, PublicKey, Purpose, Readers, Request, Signed, pb};

/// Engine's synchronous inputs and effects for the call state machine.
pub(super) struct CallHost<'a>(&'a mut Engine);

impl<'a> CallHost<'a> {
    pub(super) fn new(engine: &'a mut Engine) -> Self {
        Self(engine)
    }

    pub(super) fn now_ms(&self) -> u64 {
        self.0.out.clock.now_ms
    }

    pub(super) fn signed_in(&self) -> bool {
        self.0.signed_in()
    }

    pub(super) fn current(&self) -> bool {
        self.0.signed_in() && !self.0.fetching_entries()
    }

    pub(super) fn log(&self) -> &[Signed] {
        &self.0.log
    }

    pub(super) fn identity(&self) -> PublicKey {
        self.0.identity()
    }

    pub(super) fn device_key(&self) -> PublicKey {
        self.0.device.device_key()
    }

    pub(super) fn device_signing_key(&self) -> &moose_core::keys::SigningKey {
        &self.0.keys.device
    }

    pub(super) fn redeem_ticket(&self, via: &str, ticket: Signed) -> Vec<u8> {
        let presentation = pb::TicketPresentation {
            ticket: Some(ticket),
            via: via.into(),
            time: self.0.out.clock.now,
            nonce: moose_core::keys::random_bytes::<16>().to_vec(),
        };
        pb::RedeemTicket {
            presentation: Some(
                self.device_signing_key()
                    .sign(Purpose::TicketPresentation, presentation.encode_to_vec()),
            ),
            identity_document: Some(self.0.keys.document.clone()),
        }
        .encode_to_vec()
    }

    pub(super) fn readers(&self, channel: Id) -> Option<Readers> {
        self.0.call_readers_with_me(channel)
    }

    pub(super) fn unlisted_in(&self, channel: Id) -> bool {
        self.0.unlisted_in(channel)
    }

    pub(super) fn whose_device(&self, device: &PublicKey) -> Option<PublicKey> {
        self.0.whose_device(device)
    }

    pub(super) fn may_hold_call(&self, via: &str) -> bool {
        self.0.may_hold_call(via)
    }

    pub(super) fn event(&mut self, event: Event) {
        self.0.out.tell(event);
    }

    pub(super) fn request(&mut self, pending: PendingCall, request: Request) {
        self.0.request(Pending::Call(pending), request);
    }

    pub(super) fn fetch_entries(&mut self) {
        self.0.fetch_entries();
    }

    pub(super) fn has_token_request(&self, channel: Id) -> bool {
        self.0.pending_requests().any(|p| {
            matches!(
                p, Pending::Call(PendingCall::Token { channel: of }) if *of == channel
            )
        })
    }

    pub(super) fn invalidate_keys(&mut self, channel: Id) {
        for pending in self.0.out.requests.pending_requests_mut() {
            if matches!(pending, Pending::Call(PendingCall::Keys { channel: of }) if *of == channel)
            {
                *pending = Pending::Call(PendingCall::Gone);
            }
        }
    }
}
