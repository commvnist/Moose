//! Members' statuses, sealed under the names key.

use moose_proto::Message as _;
use moose_proto::v1::member_status::State;
use moose_proto::v1::{self as pb, Signed};

use crate::names::{self, Field, NamesKey, NamesKeys};
use moose_crypto::keys::{PublicKey, Purpose, SigningKey};
use moose_log::community::Community;

pub use moose_log::status::*;

fn place(log: &Community) -> &[u8] {
    &log.root_hash[..16]
}

/// Seals `status` for `log` under its names key, signed by `device`; `None`
/// where it doesn't fit.
pub fn seal(
    log: &Community,
    key: &NamesKey,
    device: &SigningKey,
    status: &Status,
) -> Option<Vec<u8>> {
    let body = pb::MemberStatus {
        place: place(log).to_vec(),
        device: device.public().to_vec(),
        changed_at: status.changed_at,
        state: status.state.into(),
        state_until: status.state_until,
        emoji: status.emoji.clone(),
        text: status.text.clone(),
        text_until: status.text_until,
        own_text: status.own_text,
        raised: status.raised,
    };
    let signed = device.sign(Purpose::MemberStatus, body.encode_to_vec());
    let sealed = names::seal(key, Field::Status, &signed.encode_to_vec());
    (status.fits() && sealed.len() == SEALED_BYTES).then_some(sealed)
}

/// `member`'s status in `log`, from what its server gave: `None` where the
/// keys held don't open it, or it isn't one `member` set there.
pub fn open(
    log: &Community,
    keys: &NamesKeys,
    member: &PublicKey,
    sealed: &[u8],
) -> Option<Status> {
    Some(open_signed(log, keys, member, sealed)?.0)
}

/// As [`open`], with the device that signed it.
pub fn open_signed(
    log: &Community,
    keys: &NamesKeys,
    member: &PublicKey,
    sealed: &[u8],
) -> Option<(Status, PublicKey)> {
    if sealed.len() != SEALED_BYTES {
        return None;
    }
    let signed = keys.open(Field::Status, sealed)?;
    let signed = Signed::decode(signed.as_slice()).ok()?;
    let said = pb::MemberStatus::decode(signed.body.as_slice()).ok()?;
    let device = PublicKey::from_bytes(&said.device).ok()?;
    let document = log.members.get(member)?.identity.document();
    document.device(&device).ok()?;
    device.verify(Purpose::MemberStatus, &signed).ok()?;
    if said.place != place(log) {
        return None;
    }
    let status = Status {
        changed_at: said.changed_at,
        raised: said.raised,
        state: State::try_from(said.state).ok()?,
        state_until: said.state_until,
        emoji: said.emoji,
        text: said.text,
        text_until: said.text_until,
        own_text: said.own_text,
    };
    status.fits().then_some((status, device))
}

#[cfg(test)]
mod tests;
