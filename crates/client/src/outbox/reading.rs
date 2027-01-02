//! The pass that this device reads files of its server's community with: a
//! token that names nobody, shown with each file until it ends. Fetched with
//! the other tokens of the hour whether or not any file is read, and by itself
//! only where that one is used up or ended.

use moose_proto::{Message as _, v1 as pb};

use super::{Around, Outbox};
use crate::out::Out;

/// What a file of the community is asked for with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadPass {
    /// This, an encoded `TokenPayment`, in the header `moose-pass`.
    Ready(Vec<u8>),
    /// One is on its way: ask again in a moment.
    Coming,
    /// The server gives this member no more for now.
    None,
    /// This device's clock is too far off for one to be good.
    ClockOff,
}

impl Outbox {
    pub(crate) fn read_pass(&mut self, around: &Around<'_>, out: &mut Out) -> ReadPass {
        let hour = self.read_hour(around);
        if let Some(pass) = &self.pass {
            let of_hour = hour == Some(pass.period);
            if self.good_now(around, pass) || of_hour && self.not_ended(around, pass) {
                return ReadPass::Ready(pass.encode_to_vec());
            }
            // For changes that this device has still to read.
            if around.community().is_none_or(|c| c.rights < pass.rights) {
                return ReadPass::Coming;
            }
        }
        self.pass = None;
        if hour.is_none() {
            return ReadPass::ClockOff;
        }
        match self.read_token(around, out) {
            Ok(pass) => {
                let shown = pass.encode_to_vec();
                self.pass = Some(pass);
                ReadPass::Ready(shown)
            }
            Err(true) => ReadPass::Coming,
            Err(false) => ReadPass::None,
        }
    }

    /// The server takes `pass` no longer: another is asked for next.
    pub(crate) fn read_pass_over(&mut self, pass: &[u8]) {
        let over = |held: &pb::TokenPayment| held.encode_to_vec() == pass;
        if self.pass.as_ref().is_some_and(over) {
            self.pass = None;
        }
    }
}
