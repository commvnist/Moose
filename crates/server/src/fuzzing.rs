//! The server's readers of what others send, for the fuzz targets (fuzz/):
//! each takes what came as bytes and stops before the database. Built only
//! with the feature `fuzzing`, which no release turns on.

use axum::http::{HeaderMap, HeaderName, HeaderValue, header};
use moose_crypto::keys::PublicKey;
use moose_proto::v1 as pb;

use crate::{
    account, calls, device_lock, doors, gateway, identity, inbox, link, media, push, sealed,
    status, vault,
};

fn with(name: HeaderName, value: &[u8]) -> Option<HeaderMap> {
    let value = HeaderValue::from_bytes(value).ok()?;
    Some(HeaderMap::from_iter([(name, value)]))
}

/// The hash of the session token an `Authorization` header carries.
pub fn bearer(value: &[u8]) -> Option<Vec<u8>> {
    account::bearer_hash(&with(header::AUTHORIZATION, value)?).ok()
}

pub fn blob_id(path: &str) -> Option<[u8; 16]> {
    media::blob_id(path)
}

pub fn subscription(body: &[u8]) -> Option<push::Subscription> {
    serde_json::from_slice(body).ok()
}

/// The endpoint a subscription is stored with, if pushes may go there.
pub fn push_endpoint(s: &push::Subscription) -> Option<reqwest::Url> {
    push::checked(s, false).map(|(url, ..)| url)
}

pub fn participant(body: &[u8]) -> bool {
    serde_json::from_slice(body).is_ok_and(|v| calls::read_participant(&v).is_some())
}

/// Whether a header's value is read as a door, which is then `value`.
pub fn door(value: &[u8]) -> bool {
    let name = HeaderName::from_static(doors::CAME_THROUGH);
    let Some(headers) = with(name, value) else {
        return false;
    };
    doors::door_in(&headers, doors::CAME_THROUGH).is_some_and(|d| d.as_str().as_bytes() == value)
}

pub fn sized(part: &pb::SubmitCommitPart, each: usize) -> bool {
    gateway::sized(part, each)
}

/// The identity and the device `auth` signs in with.
pub fn login(here: &str, nonce: &[u8], auth: &pb::Auth) -> Option<(PublicKey, PublicKey)> {
    let (_, document, device) = identity::read_login(here, nonce, auth).ok()?;
    Some((document.identity_key, device))
}

/// How many tokens a payment for `count` of them shows.
pub fn payment(payment: &pb::TokenPayment, count: usize) -> Option<usize> {
    sealed::shown(payment, count).map(|tokens| tokens.len())
}

pub fn uploader(secret: &[u8]) -> bool {
    sealed::uploader_of(secret).is_ok()
}

/// Whether a member's own status is taken as `s` says it.
pub fn status_set(s: &pb::SetStatus) -> bool {
    status::well_formed(s)
}

/// What one who holds the statuses tagged as `have` says is given of `held`.
pub fn statuses(held: &[pb::StatusRow], have: &[Vec<u8>]) -> pb::Statuses {
    // As the query answers.
    let row = |r: &pb::StatusRow| {
        let sealed = (!have.contains(&r.tag)).then(|| r.sealed.clone());
        (r.member.clone(), r.tag.clone(), sealed)
    };
    status::but_held(held.iter().map(row).collect(), have, vec![])
}

/// Until when a body quiets an account's pushes, as stored.
pub fn quiet_ends(body: &[u8]) -> Option<i64> {
    serde_json::from_slice::<account::Quiet>(body).ok()?.ends()
}

/// Who sent the item an inbox's post holds.
pub fn inbox_post(body: &[u8], now: u64) -> Option<PublicKey> {
    let posted = serde_json::from_slice(body).ok()?;
    let (_, item) = inbox::read_posted(&posted, now).ok()?;
    Some(item.sender_key())
}

/// The length of the message a device being linked left.
pub fn link_message(body: &[u8]) -> Option<usize> {
    let message = serde_json::from_slice(body).ok()?;
    link::read_message(&message).ok().map(|m| m.len())
}

/// How many pieces a change of a vault puts there and drops.
pub fn vault(body: &[u8]) -> Option<(usize, usize)> {
    let sent: vault::VaultChange = serde_json::from_slice(body).ok()?;
    vault::parse_change(&sent)
        .ok()
        .map(|change| change.counts())
}

/// What a password sign-up or sign-in sends, sealed by OPAQUE.
pub fn password_message(which: u8, bytes: &[u8]) -> bool {
    use moose_identity::account::Suite;
    use opaque_ke::{
        CredentialFinalization, CredentialRequest, RegistrationRequest, RegistrationUpload,
    };
    match which % 4 {
        0 => RegistrationRequest::<Suite>::deserialize(bytes).is_ok(),
        1 => RegistrationUpload::<Suite>::deserialize(bytes).is_ok(),
        2 => CredentialRequest::<Suite>::deserialize(bytes).is_ok(),
        _ => CredentialFinalization::<Suite>::deserialize(bytes).is_ok(),
    }
}

macro_rules! bodies {
    ($($name:ident: $($body:ident),*;)*) => {
        /// The bodies an account's requests carry, by name.
        pub const BODIES: &[(&str, fn(&[u8]) -> Option<Vec<u8>>)] = &[
            $($((stringify!($body), again::<$name::$body>),)*)*
        ];
    };
}

/// `body` as it is written once read as a `T`.
fn again<T: serde::Serialize + serde::de::DeserializeOwned>(body: &[u8]) -> Option<Vec<u8>> {
    let read: T = serde_json::from_slice(body).ok()?;
    serde_json::to_vec(&read).ok()
}

bodies! {
    account: PasswordRegisterStart, PasswordRegisterFinish, PasswordLoginStart, PasswordLoginFinish,
        PasswordChangeStart, PasswordChangeFinish, RecoveryLoginStart, RecoveryLoginFinish,
        AccountDeletion, NoticesSeen, InviteCode, SessionDevice, SessionProof, DeviceRemoval,
        Move;
    vault: VaultChange;
    account: SessionRequest, IdentityPut, RotateStart, RotateFinish;
    inbox: Contact, Settings;
    device_lock: LockPut, LockOpen;
    push: Wakes, WakesAnswer;
    account: Quiet;
    vault: WrapPut;
}
