//! Reports sealed to moderators' report keys.

use moose_proto::Message;
use moose_proto::v1::{self as pb};

use crate::encryption::{VerifiedSealed, verify_sealed};
use moose_crypto::keys::SigningKey;
use moose_crypto::sealed_box;
use moose_log::community::Id;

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
/// that channel, by the device and at the epoch the server recorded. Then
/// the moderator sees the author's real message, and actions taken on the
/// listed message reach that one, unless the server and the reporter
/// together name another message of the same device and epoch.
pub fn verify(body: &pb::ReportBody, listed: &Listed) -> Result<VerifiedSealed, ReportError> {
    if body.channel != listed.channel || body.message != listed.message {
        return Err(ReportError::Mismatch);
    }
    let checked = verify_sealed(&body.sealed_message)?;
    if checked.channel != listed.channel
        || checked.device.as_bytes().as_slice() != listed.sender_device
        || checked.epoch != listed.epoch
    {
        return Err(ReportError::Mismatch);
    }
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_crypto::keys::Purpose;
    use moose_identity::identity::issue_device_certificate;

    /// A message's `Sealed` as `device` of `identity` seals it.
    fn sealed_message(
        identity: &SigningKey,
        device: &SigningKey,
        channel: Id,
        epoch: u64,
    ) -> Vec<u8> {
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
            device_certificate: Some(issue_device_certificate(identity, device.public(), "", 1)),
            padding: Vec::new(),
        }
        .encode_to_vec()
    }

    #[test]
    fn a_report_verifies_only_as_the_message_the_server_lists() {
        let (dan, dans_device) = (SigningKey::generate(), SigningKey::generate());
        let moderator = SigningKey::generate();
        let body = pb::ReportBody {
            channel: 7,
            message: 42,
            sealed_message: sealed_message(&dan, &dans_device, 7, 3),
            reason: pb::ReportReason::Spam as i32,
            comment: String::new(),
        };
        let (device, seal_key) = verify_report_key(&report_key(&moderator)).unwrap();
        assert_eq!(device, moderator.public());
        let opened = open(&moderator, &seal(&seal_key, &body)).unwrap();
        let dans = dans_device.public();
        let listed = Listed {
            channel: 7,
            message: 42,
            sender_device: dans.as_bytes(),
            epoch: 3,
        };
        let checked = verify(&opened, &listed).unwrap();
        assert_eq!(checked.identity, dan.public());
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
            assert_eq!(verify(&opened, &other).err(), Some(ReportError::Mismatch));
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
