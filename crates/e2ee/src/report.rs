//! Reports sealed to moderators' report keys.

use moose_proto::Message;
use moose_proto::v1::{self as pb};

use crate::encryption::{VerifiedSealed, verify_sealed};
use moose_crypto::chance::OsRng;
use moose_crypto::keys::{PublicKey, SigningKey};
use moose_crypto::sealed_box;
use moose_log::community::{Community, Id};
use zeroize::Zeroizing;

const BODY_LABEL: &[u8] = b"moose.v1 report body";
const KEY_LABEL: &[u8] = b"moose.v1 report key";

pub use moose_log::report::*;

/// Seals a report's body once, and the key to it to the report key of each of
/// `devices`. However many they are, the whole is hardly longer than the
/// message it reports.
pub fn seal(
    devices: &[(PublicKey, [u8; 32])],
    body: &pb::ReportBody,
) -> (Vec<u8>, Vec<pb::ReportCopy>) {
    let key = x25519_dalek::StaticSecret::random_from_rng(OsRng);
    let public = x25519_dalek::PublicKey::from(&key);
    let sealed = sealed_box::seal(BODY_LABEL, public.as_bytes(), &body.encode_to_vec());
    let copies = devices.iter().map(|(device, seal_key)| pb::ReportCopy {
        device: device.to_vec(),
        sealed: sealed_box::seal(KEY_LABEL, seal_key, key.as_bytes()),
    });
    (sealed, copies.collect())
}

/// Opens a report's `body` with this device's `copy` of the key to it.
pub fn open(device: &SigningKey, copy: &[u8], body: &[u8]) -> Result<pb::ReportBody, ReportError> {
    let key = sealed_box::open(KEY_LABEL, &seal_secret(device), copy)
        .map_err(|_| ReportError::Unopened)?;
    let key: Zeroizing<[u8; 32]> = Zeroizing::new(
        key.as_slice()
            .try_into()
            .map_err(|_| ReportError::Malformed)?,
    );
    let plain = sealed_box::open(BODY_LABEL, &x25519_dalek::StaticSecret::from(*key), body)
        .map_err(|_| ReportError::Unopened)?;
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

/// The message a report carries, and who wrote it.
#[derive(Debug)]
pub struct Written {
    /// As its device signed it; `identity` is who the report says it is of.
    pub message: VerifiedSealed,
    /// Who the log shows with the device that signed it.
    pub signer: PublicKey,
}

impl Written {
    /// The report says that somebody else wrote it.
    pub fn misnamed(&self) -> bool {
        self.signer != self.message.identity
    }
}

/// Who wrote the message a report carries. The account it names lies outside
/// what the device signed, so whoever reports it could name any: the signer is
/// found by the device, in `log`, among those who are or were members.
pub fn written(log: &Community, sealed_message: &[u8]) -> Result<Written, ReportError> {
    let message = verify_sealed(sealed_message)?;
    let signer = log
        .signer(&message.identity, &message.device)
        .ok_or(ReportError::Nobody)?;
    Ok(Written { message, signer })
}

/// Whether the message of an opened report is the one the server lists: the
/// body names the listed channel and message, and its message was sealed in
/// that channel, by the device and at the epoch the server recorded. Then
/// the moderator sees the author's real message, and actions taken on the
/// listed message reach that one, unless the server and the reporter
/// together name another message of the same device and epoch.
pub fn verify(
    body: &pb::ReportBody,
    message: &VerifiedSealed,
    listed: &Listed,
) -> Result<(), ReportError> {
    if body.channel != listed.channel
        || body.message != listed.message
        || message.channel != listed.channel
        || message.device.as_bytes().as_slice() != listed.sender_device
        || message.epoch != listed.epoch
    {
        return Err(ReportError::Mismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let to = verify_report_key(&report_key(&moderator)).unwrap();
        assert_eq!(to.0, moderator.public());
        let (sealed, copies) = seal(&[to], &body);
        let opened = open(&moderator, &copies[0].sealed, &sealed).unwrap();
        let dans = dan.device.public();
        let listed = Listed {
            channel: 7,
            message: 42,
            sender_device: dans.as_bytes(),
            epoch: 3,
        };
        let his = written(&log.state, &opened.sealed_message).unwrap();
        assert_eq!((his.signer, his.misnamed()), (dan.id(), false));
        verify(&opened, &his.message, &listed).unwrap();
        // What he wrote stays his once the device is off his account.
        let (had, lost) = (dan.state.steps().len(), dan.device.public());
        dan.device = dan.add_device();
        dan.remove(&lost);
        log.try_key(dan.signer(), moose_log::testing::steps(&dan, had))
            .unwrap();
        let still = written(&log.state, &opened.sealed_message).unwrap();
        assert_eq!(still.signer, dan.id());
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
            let other = verify(&opened, &his.message, &other);
            assert_eq!(other, Err(ReportError::Mismatch));
        }
    }

    #[test]
    fn a_report_that_names_another_author_shows_who_signed() {
        let (dan, erin) = (Person::new(), Person::new());
        let mut log = Log::found(&dan);
        log.admit(&dan, &erin);
        // Erin wrote it. It is said to be Dan's, or of somebody never here.
        for said in [dan.id(), Person::new().id()] {
            let framed = sealed_message(said, &erin.device, 7, 3);
            let framed = written(&log.state, &framed).unwrap();
            assert_eq!((framed.signer, framed.misnamed()), (erin.id(), true));
        }
        // Said to be Erin's, by a device that nobody here ever had.
        let made_up = sealed_message(erin.id(), &SigningKey::generate(), 7, 3);
        let made_up = written(&log.state, &made_up);
        assert_eq!(made_up.err(), Some(ReportError::Nobody));
        // She is banned for it, and the report still says whose it is.
        log.by(&dan, moose_log::testing::ban(&erin));
        let framed = sealed_message(dan.id(), &erin.device, 7, 3);
        assert_eq!(written(&log.state, &framed).unwrap().signer, erin.id());
    }

    #[test]
    fn the_largest_report_to_the_most_devices_fits_its_limits() {
        let keys: Vec<_> = (0..MAX_COPIES)
            .map(|_| verify_report_key(&report_key(&SigningKey::generate())).unwrap())
            .collect();
        let body = pb::ReportBody {
            channel: u64::MAX,
            message: u64::MAX,
            sealed_message: vec![1; crate::encryption::MAX_CIPHERTEXT_BYTES],
            reason: pb::ReportReason::Harmful as i32,
            comment: "\u{1F98C}".repeat(MAX_COMMENT),
        };
        let (sealed, copies) = seal(&keys, &body);
        assert!(sealed.len() <= MAX_BODY_BYTES, "{}", sealed.len());
        assert!(copies.iter().all(|c| c.sealed.len() <= MAX_COPY_BYTES));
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
        let to = verify_report_key(&report_key(&device)).unwrap();
        let (body, copies) = seal(&[to], &pb::ReportBody::default());
        let opened = open(&other, &copies[0].sealed, &body);
        assert_eq!(opened, Err(ReportError::Unopened));
    }
}
