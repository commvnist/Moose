//! The server's readers of what others send, for the fuzz targets (fuzz/):
//! each takes what came as bytes and stops before the database. Built only
//! with the feature `fuzzing`, which no release turns on.

use std::net::{IpAddr, Ipv4Addr};

use axum::http::{HeaderMap, HeaderName, HeaderValue, header};
use moose_core::address::Host;

use crate::peer::{self, PeerHeader};
use crate::webhooks::Posted;
use crate::{account, media, push};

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
