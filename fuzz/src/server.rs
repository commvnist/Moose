//! What reaches the server from other servers, browsers and services, up to
//! the database.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{SystemTime, UNIX_EPOCH};

use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};
use moose_server::servers::public_address;
use moose_server::{calls, failover, fuzzing};

use crate::people::{PEOPLE, people};
use crate::reach::reached;
use crate::records::Records;

/// A `Moose-Peer` header, whose `now` is the time it is read.
pub const HEADER: u8 = 0;
/// An entry that may be a failover.
pub const FAILOVER: u8 = 1;
/// An IP address, as 4 or 16 bytes.
pub const ADDRESS: u8 = 2;
const PEER_KINDS: u8 = 3;

pub fn peer(data: &[u8]) {
    for (tag, bytes) in Records(data).take(8) {
        match tag % PEER_KINDS {
            HEADER => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                let now = now.expect("after 1970").as_secs().to_string();
                let header = String::from_utf8_lossy(bytes).replace(" now ", &format!(" {now} "));
                if let Some((from, named)) = fuzzing::peer_header(header.as_bytes()) {
                    assert_eq!(Some(from), named, "read as another server");
                    reached("header");
                }
            }
            FAILOVER => {
                let who = &people()[usize::from(tag / PEER_KINDS) % PEOPLE];
                let entry = who
                    .key
                    .sign(moose_core::keys::Purpose::CommunityEntry, bytes.to_vec());
                if let Some((entry, of)) = failover::failover_move(&entry) {
                    assert_eq!(entry.change, Some(pb::community_entry::Change::HubMove(of)));
                    reached("failover");
                }
                if let Ok(any) = Signed::decode(bytes) {
                    failover::failover_move(&any);
                }
            }
            _ => {
                let v4 = <[u8; 4]>::try_from(bytes).map(Ipv4Addr::from);
                let v6 = <[u8; 16]>::try_from(bytes).map(Ipv6Addr::from);
                if let Ok(v4) = v4 {
                    assert_eq!(
                        public_address(IpAddr::V4(v4)),
                        public_address(IpAddr::V6(v4.to_ipv6_mapped())),
                    );
                } else if let Ok(v6) = v6 {
                    public_address(IpAddr::V6(v6));
                    reached("address");
                }
            }
        }
    }
}

/// What a LiveKit token says, signed with this server's secret.
pub const CLAIMS: u8 = 0;
/// A token as it is.
pub const TOKEN: u8 = 1;
pub const ROOM: u8 = 2;
pub const SUBSCRIPTION: u8 = 3;
pub const POST: u8 = 4;
pub const BEARER: u8 = 5;
pub const BLOB: u8 = 6;
const HTTP_KINDS: u8 = 7;

pub const LIVEKIT: &str = "livekit";
pub const NOW: u64 = 1_800_000_000;
const SECRET: &str = "a secret of the call service";

pub fn http_in(data: &[u8]) {
    for (tag, bytes) in Records(data).take(8) {
        let text = String::from_utf8_lossy(bytes);
        match tag % HTTP_KINDS {
            CLAIMS => {
                if let Ok(claims) = serde_json::from_slice(bytes) {
                    let token = calls::sign(SECRET, &claims);
                    if let Some(read) = calls::verify(SECRET, LIVEKIT, &token, NOW) {
                        assert_eq!(read["iss"], LIVEKIT);
                        reached("claims");
                    }
                    let other = calls::verify("another secret", LIVEKIT, &token, NOW);
                    assert!(other.is_none(), "taken without the secret");
                }
            }
            TOKEN => {
                let read = calls::verify(SECRET, LIVEKIT, &text, NOW);
                assert!(read.is_none(), "taken without the secret");
            }
            ROOM => {
                if let Some((space, channel)) = calls::parse_room(&text) {
                    assert_eq!(format!("{space}.{channel}"), text);
                    reached("room");
                }
            }
            SUBSCRIPTION => {
                if fuzzing::subscription(bytes).is_some() {
                    reached("subscription");
                }
            }
            POST => {
                if fuzzing::posted(bytes) {
                    reached("post");
                }
            }
            BEARER => {
                if let Some(hash) = fuzzing::bearer(bytes) {
                    assert_eq!(hash.len(), 32);
                    reached("bearer");
                }
            }
            _ => {
                if fuzzing::blob_id(&text).is_some() {
                    reached("blob");
                }
            }
        }
    }
}
