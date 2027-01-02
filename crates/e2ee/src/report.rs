//! Reports sealed to moderators' report keys.

use moose_proto::Message;
use moose_proto::v1::{self as pb};

use crate::encryption::{VerifiedSealed, verify_sealed};
use moose_crypto::keys::SigningKey;
use moose_crypto::sealed_box;
use moose_log::community::{Community, Id};

const LABEL: &[u8] = b"moose.v1 report";

pub use moose_log::report::*;

/// Seals a report body to one moderator device's report key.
pub fn seal(seal_key: &[u8; 32], body: &pb::ReportBody) -> Vec<u8> {
    sealed_box::seal(LABEL, seal_key, &body.encode_to_vec())
}

/// Opens this device's copy of a report.
pub fn open(device: &SigningKey, sealed: &[u8]) -> Result<pb::ReportBody, ReportError> {
    let plain =
        sealed_box::open(LABEL, &seal_secret(device), sealed).map_err(|_| ReportError::Unopened)?;
    let body = pb::ReportBody::decode(plain.as_slice()).map_err(|_| ReportError::Malformed)?;
    if body.comment.chars().count() > MAX_COMMENT {
        return Err(ReportError::Malformed);
    }
    Ok(body)
}

/// What the server lists for a report: the channel and message it names,
/// and its own record of the message's sending device and epoch.
#[derive(Clone, Copy)]
pub struct Listed<'a> {
    pub channel: Id,
    pub message: u64,
    pub sender_device: &'a [u8],
    pub epoch: u64,
}

/// Checks an opened report against what the server lists: the body names
/// the listed channel and message, and its message verifies, was sealed in
/// that channel, by the device and at the epoch the server recorded, and that
/// device is or was its author's by `log`: whoever reports it could name
/// another author. Then
/// the moderator sees the author's real message, and actions taken on the
/// listed message reach that one, unless the server and the reporter
/// together name another message of the same device and epoch.
pub fn verify(
    log: &Community,
    body: &pb::ReportBody,
    listed: &Listed,
) -> Result<VerifiedSealed, ReportError> {
    if body.channel != listed.channel || body.message != listed.message {
        return Err(ReportError::Mismatch);
    }
    let checked = verify_sealed(&body.sealed_message)?;
    if checked.channel != listed.channel
        || checked.device.as_bytes().as_slice() != listed.sender_device
        || checked.epoch != listed.epoch
        || !log.ever_listed(&checked.identity, &checked.device)
    {
        return Err(ReportError::Mismatch);
    }
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_crypto::keys::PublicKey;
    use moose_crypto::keys::Purpose;
    use moose_log::testing::{Log, Person};

    /// A message's `Sealed` as `device` seals it, naming `account`.
    fn sealed_message(account: PublicKey, device: &SigningKey, channel: Id, epoch: u64) -> Vec<u8> {
        let body = pb::SealedBody {
            group_id: channel.to_be_bytes().to_vec(),
            epoch,
            sent_at: 1000,
            content: Some(pb::Content {
                kind: Some(pb::content::Kind::Text(pb::Text {
                    body: "buy now".into(),
                    ..Default::default()
                })),
            }),
            ..Default::default()
        };
        pb::Sealed {
            body: Some(device.sign(Purpose::Message, body.encode_to_vec())),
            account: account.to_vec(),
            device: device.public().to_vec(),
            padding: Vec::new(),
        }
        .encode_to_vec()
    }

    #[test]
    fn a_report_verifies_only_as_the_message_the_server_lists() {
        let (mut dan, erin) = (Person::new(), Person::new());
        let mut log = Log::found(&dan);
        log.admit(&dan, &erin);
        let moderator = SigningKey::generate();
        let body = pb::ReportBody {
            channel: 7,
            message: 42,
            sealed_message: sealed_message(dan.id(), &dan.device, 7, 3),
            reason: pb::ReportReason::Spam as i32,
            comment: String::new(),
        };
        let (device, seal_key) = verify_report_key(&report_key(&moderator)).unwrap();
        assert_eq!(device, moderator.public());
        let opened = open(&moderator, &seal(&seal_key, &body)).unwrap();
        let dans = dan.device.public();
        let listed = Listed {
            channel: 7,
            message: 42,
            sender_device: dans.as_bytes(),
            epoch: 3,
        };
        let checked = verify(&log.state, &opened, &listed).unwrap();
        assert_eq!(checked.identity, dan.id());
        // As somebody else's, by whoever reports it: of a member who doesn't
        // list the device, or an account that isn't there.
        for other in [erin.id(), Person::new().id()] {
            let framed = pb::ReportBody {
                sealed_message: sealed_message(other, &dan.device, 7, 3),
                ..body.clone()
            };
            let framed = verify(&log.state, &framed, &listed);
            assert_eq!(framed.err(), Some(ReportError::Mismatch));
        }
        // As his, by a device that never was.
        let unlisted = SigningKey::generate();
        let made_up = pb::ReportBody {
            sealed_message: sealed_message(dan.id(), &unlisted, 7, 3),
            ..body.clone()
        };
        let its = unlisted.public();
        let named = Listed {
            sender_device: its.as_bytes(),
            ..listed
        };
        let made_up = verify(&log.state, &made_up, &named);
        assert_eq!(made_up.err(), Some(ReportError::Mismatch));
        // What he wrote stays his once the device is off his account.
        let (had, lost) = (dan.state.steps().len(), dan.device.public());
        dan.device = dan.add_device();
        dan.remove(&lost);
        log.try_key(dan.signer(), moose_log::testing::steps(&dan, had))
            .unwrap();
        verify(&log.state, &opened, &listed).unwrap();
        // The server lists another message: one of Eve's, another epoch,
        // or another id in the body.
        let eve = SigningKey::generate().public();
        let others = [
            Listed {
                sender_device: eve.as_bytes(),
                ..listed
            },
            Listed { epoch: 4, ..listed },
            Listed {
                message: 43,
                ..listed
            },
            Listed {
                channel: 8,
                ..listed
            },
        ];
        for other in others {
            assert_eq!(
                verify(&log.state, &opened, &other).err(),
                Some(ReportError::Mismatch)
            );
        }
    }

    #[test]
    fn a_report_key_must_be_signed_by_the_device_it_names() {
        let (device, other) = (SigningKey::generate(), SigningKey::generate());
        let mut signed = report_key(&device);
        assert!(verify_report_key(&signed).is_ok());
        // Another key's signature over the same body.
        signed.signature = other
            .sign(Purpose::ReportKey, signed.body.clone())
            .signature;
        assert_eq!(verify_report_key(&signed), Err(ReportError::BadKey));
        // Another device's copy doesn't open.
        let (_, seal_key) = verify_report_key(&report_key(&device)).unwrap();
        let sealed = seal(&seal_key, &pb::ReportBody::default());
        assert_eq!(open(&other, &sealed), Err(ReportError::Unopened));
    }
}
