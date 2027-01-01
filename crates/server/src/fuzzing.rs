//! The server's readers of what others send, for the fuzz targets (fuzz/):
//! each takes what came as bytes and stops before the database. Built only
//! with the feature `fuzzing`, which no release turns on.

use std::net::{IpAddr, Ipv4Addr};

use axum::http::{HeaderMap, HeaderName, HeaderValue, header};
use moose_crypto::keys::PublicKey;
use moose_identity::address::Host;
use moose_log::community::{Community, Hub};
use moose_proto::v1 as pb;

use crate::peer::{self, PeerHeader};
use crate::webhooks::Posted;
use crate::{
    account, bus, calls, device_lock, doors, failover, gateway, helpers, identity, inbox, link,
    media, moves, network, push, relay, sealed, servers, status, tickets,
};

fn with(name: HeaderName, value: &[u8]) -> Option<HeaderMap> {
    let value = HeaderValue::from_bytes(value).ok()?;
    Some(HeaderMap::from_iter([(name, value)]))
}

/// The server a request's `Moose-Peer` header names, as each of the two
/// that read it gives it.
pub fn peer_header(value: &[u8]) -> Option<(Host, Option<Host>)> {
    let headers = with(HeaderName::from_static(peer::HEADER), value)?;
    let read = PeerHeader::read(&headers, IpAddr::V4(Ipv4Addr::LOCALHOST)).ok()?;
    Some((read.from().clone(), peer::named(&headers)))
}

/// The hash of the session token an `Authorization` header carries.
pub fn bearer(value: &[u8]) -> Option<Vec<u8>> {
    account::bearer_hash(&with(header::AUTHORIZATION, value)?).ok()
}

pub fn blob_id(path: &str) -> Option<[u8; 16]> {
    media::blob_id(path)
}

/// Whether `body` reads as a webhook's post.
pub fn posted(body: &[u8]) -> bool {
    serde_json::from_slice::<Posted>(body).is_ok()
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

/// The grant a `Moose-Grant` header carries.
pub fn grant(value: &[u8]) -> Option<pb::Signed> {
    peer::grant_of(&with(HeaderName::from_static(peer::GRANT_HEADER), value)?)
}

pub fn own_grant(
    grant: &pb::Signed,
    identity: &PublicKey,
    from: &Host,
    space: u64,
    here: &Host,
) -> bool {
    moves::own_grant(grant, identity, from, space, here)
}

/// The networks a server's card names, if it is `domain`'s.
pub fn card(body: &[u8], domain: &Host) -> Option<Vec<String>> {
    servers::read_card(body, domain).ok().map(|c| c.networks)
}

/// How many servers a network's list names.
pub fn network_list(signed: &[u8], id: &str, key: &PublicKey) -> Option<usize> {
    network::read_list(signed, id, key)
        .ok()
        .map(|held| held.servers.len())
}

/// The device that signed a relayed request for `space` at `here`, and what
/// it asked.
pub fn relayed(
    body: &[u8],
    here: &Host,
    space: u64,
    now: u64,
) -> Option<(PublicKey, pb::ClientFrame)> {
    relay::asked(body, here, space, now)
        .ok()
        .map(|a| (a.device, a.frame))
}

pub fn sized(part: &pb::SubmitCommitPart, each: usize) -> bool {
    gateway::sized(part, each)
}

/// How many of `entries` a copy to land at `here` takes on from `state`
/// within `max_bytes`, and what it holds then.
pub fn copied(
    state: &Community,
    here: Hub,
    entries: &[pb::Signed],
    max_bytes: u64,
) -> (usize, Community) {
    let mut copy = moves::Copied::of(state.clone(), here);
    let taken = entries
        .iter()
        .take_while(|e| copy.take(e, max_bytes).is_ok());
    let taken = taken.count();
    (taken, copy.state)
}

/// Whose ticket a `RedeemTicket` sent to `here` presents: the identity, the
/// device and the issuer.
pub fn ticket(body: &[u8], here: &Host, now: u64) -> Option<(PublicKey, PublicKey, Host)> {
    let read = tickets::read_presented(body, here, now).ok()?;
    Some((read.identity, read.device, read.issuer))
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

/// The server a failover `peer` tells of moved from.
pub fn told(body: &[u8], peer: &Host) -> Option<Host> {
    failover::read_told(body, peer).ok().map(|(.., from)| from)
}

/// What another server answers in rows, unless it has too many.
pub fn page<T: peer::Page>(body: &[u8]) -> Option<T> {
    peer::read_page(body).ok()
}

/// Whether a page of messages asked for after id `after` is taken.
pub fn messages_page(page: &pb::PeerMessages, after: u64) -> bool {
    moves::check_page(page, after).is_ok()
}

pub fn ids_page(page: &pb::PeerMessageIds, after: u64) -> bool {
    moves::ids_ordered(page, after)
}

pub fn keep_known(groups: &mut pb::PeerGroups, head: u64) {
    moves::keep_known(groups, head);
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

/// What a copy whose log says `state` stores of a page of its hub's
/// statuses: whose, whether they appear offline, and the tag and the sealed.
pub type StoredStatus = (Vec<u8>, bool, Option<Vec<u8>>, Option<Vec<u8>>);
pub fn copied_statuses(state: &Community, page: pb::PeerStatuses) -> Vec<StoredStatus> {
    let mut all = status::Columns::default();
    all.add(state, page.statuses);
    let sealed = all.tags.into_iter().zip(all.sealed);
    let rows = all.members.into_iter().zip(all.hidden).zip(sealed);
    rows.map(|((member, hidden), (tag, sealed))| (member, hidden, tag, sealed))
        .collect()
}

/// What another process says of a status it stored, and that written again.
pub fn status_notice(body: &[u8]) -> Option<(Option<bool>, Vec<u8>)> {
    let (space, of) = bus::read_status_notice(body)?;
    let again = bus::status_notice(space, of.as_ref().map(|(who, here)| (who, *here)));
    Some((of.map(|(_, here)| here), again))
}

/// Until when a body quiets an account's pushes, as stored.
pub fn quiet_ends(body: &[u8]) -> Option<i64> {
    serde_json::from_slice::<account::Quiet>(body).ok()?.ends()
}

/// Whether a copier and a relay each read `body`, which came with `status`,
/// as another server's refusal.
pub fn refusals(status: u16, body: &[u8], retry_after: Option<u64>) -> Option<[bool; 2]> {
    let status = reqwest::StatusCode::from_u16(status).ok()?;
    let pulled = peer::refusal(status, body, retry_after);
    let _ = moves::later(&pulled);
    let refused = matches!(pulled, peer::PullError::Refused { .. });
    Some([refused, relay::refusal(body).is_some()])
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

/// How many friends a set of those who can give an account back holds, and
/// how many of them must agree.
pub fn helper_set(body: &[u8]) -> Option<(usize, usize)> {
    let (set, needed) = helpers::set_of(&serde_json::from_slice(body).ok()?).ok()?;
    Some((set.slots.len(), needed))
}

/// How many items a vault sent whole holds.
pub fn vault(body: &[u8]) -> Option<usize> {
    let items: Vec<account::VaultWrite> = serde_json::from_slice(body).ok()?;
    account::parse_vault(&items).ok().map(|items| items.len())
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
    account: PasskeyRegisterStart, PasskeyRegisterFinish, PasskeyLoginFinish,
        PasswordRegisterStart, PasswordRegisterFinish, PasswordLoginStart, PasswordLoginFinish,
        PasswordChangeStart, PasswordChangeFinish, RecoveryLoginStart, RecoveryLoginFinish,
        AccountDeletion, NoticesSeen, InviteCode, SessionDevice, SessionProof, DeviceRemoval,
        Move, VaultPut, SessionRequest, IdentityPut, RotateStart, RotateFinish;
    inbox: Contact, Settings;
    device_lock: LockPut, LockOpen;
    push: Wakes, WakesAnswer;
    account: Quiet;
    helpers: SetPut, Drop, Ask, Look, Answer;
}
