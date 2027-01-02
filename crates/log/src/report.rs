//! Report keys and limits shared with the server. Sealing, opening and
//! verifying reports live in moose-e2ee.

use hkdf::Hkdf;
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};
use sha2::Sha256;

use moose_crypto::EncryptionError;
use moose_crypto::keys::{PublicKey, Purpose, SigningKey};

const SEAL_INFO: &[u8] = b"moose.v1 report seal";
/// The longest comment a report carries, in characters.
pub const MAX_COMMENT: usize = 1000;
/// The most moderator devices one report is sealed to.
pub const MAX_COPIES: usize = 50;
/// The largest sealed body: a 64 KiB message, the longest comment and the rest.
pub const MAX_BODY_BYTES: usize = 72 * 1024;
/// The largest copy of the key to it.
pub const MAX_COPY_BYTES: usize = 128;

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
    #[error("nobody who is or was a member here holds the device that signed the message")]
    Nobody,
    #[error("the reported message isn't the one the server lists for this report")]
    Mismatch,
}

pub fn seal_secret(device: &SigningKey) -> x25519_dalek::StaticSecret {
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
