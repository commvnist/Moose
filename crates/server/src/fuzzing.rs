//! The server's readers of what others send, for the fuzz targets (fuzz/):
//! each takes what came as bytes and stops before the database. Built only
//! with the feature `fuzzing`, which no release turns on.

use std::net::{IpAddr, Ipv4Addr};

use axum::http::{HeaderMap, HeaderName, HeaderValue, header};
use moose_core::address::Host;
use moose_core::community::{Community, Hub};
use moose_core::keys::PublicKey;
use moose_proto::v1 as pb;

use crate::peer::{self, PeerHeader};
use crate::webhooks::Posted;
use crate::{account, calls, gateway, media, moves, network, push, relay, servers};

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
