//! Reports: a member hands a message to the community's moderators.
//!
//! Each device has a report key, an X25519 key derived from its device
//! key's seed and published signed by the device key, so a key the server
//! makes up fails the reporter's check. The reporter seals a [`pb::ReportBody`]
//! to each moderator device's key; the body carries the reported message's
//! `Sealed` exactly as it opened, so a moderator checks its author's
//! signature ([`crate::encryption::verify_sealed`]) and that it is the
//! message the server lists for the report ([`verify`]).

use comvoip_proto::Message;
use comvoip_proto::v1::{self as pb, Signed};
use hkdf::Hkdf;
use sha2::Sha256;

use crate::community::Id;
use crate::encryption::{EncryptionError, VerifiedSealed, verify_sealed};
use crate::keys::{PublicKey, Purpose, SigningKey};
use crate::sealed_box;

const SEAL_INFO: &[u8] = b"comvoip.v1 report seal";
const LABEL: &[u8] = b"comvoip.v1 report";
/// The longest comment a report carries, in characters.
pub const MAX_COMMENT: usize = 1000;
/// The most moderator devices one report is sealed to.
pub const MAX_COPIES: usize = 50;
/// The largest sealed copy: a 64 KiB message and the rest of the body.
pub const MAX_COPY_BYTES: usize = 80 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ReportError {
    #[error("the report key isn't signed by the device it names")]
    BadKey,
    #[error("the report doesn't open with this device's key")]
    Unopened,
    #[error("the report is malformed")]
    Malformed,
    #[error("the reported message doesn't verify: {0}")]
    Message(#[from] EncryptionError),
    #[error("the reported message isn't the one the server lists for this report")]
    Mismatch,
}

fn seal_secret(device: &SigningKey) -> x25519_dalek::StaticSecret {
    let seed = zeroize::Zeroizing::new(device.to_seed());
    let mut out = zeroize::Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, seed.as_ref())
        .expand(SEAL_INFO, out.as_mut())
        .expect("32 bytes is a valid HKDF length");
    x25519_dalek::StaticSecret::from(*out)
}

/// This device's report key, signed by its device key, to publish.
pub fn report_key(device: &SigningKey) -> Signed {
    let seal = x25519_dalek::PublicKey::from(&seal_secret(device));
    let body = pb::ReportKey {
        device_key: device.public().to_vec(),
        seal_key: seal.as_bytes().to_vec(),
    };
    device.sign(Purpose::ReportKey, body.encode_to_vec())
}

/// The device a report key names and its X25519 key, once the device's
/// signature over it verifies.
pub fn verify_report_key(signed: &Signed) -> Result<(PublicKey, [u8; 32]), ReportError> {
    let body = pb::ReportKey::decode(signed.body.as_slice()).map_err(|_| ReportError::BadKey)?;
    let device = PublicKey::from_bytes(&body.device_key).map_err(|_| ReportError::BadKey)?;
    device
        .verify(Purpose::ReportKey, signed)
        .map_err(|_| ReportError::BadKey)?;
    let seal: [u8; 32] = body
        .seal_key
        .as_slice()
        .try_into()
        .map_err(|_| ReportError::BadKey)?;
    Ok((device, seal))
}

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
    use crate::identity::issue_device_certificate;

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
