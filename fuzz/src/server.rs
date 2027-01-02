//! What reaches the server from browsers and services, up to the database.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use moose_e2ee::status::SEALED_BYTES;
use moose_proto::Message;
use moose_proto::v1 as pb;
use moose_proto::v1::client_frame::Request;
use moose_server::public_only::public_address;
use moose_server::{calls, fuzzing};

use crate::people::{Person, people};
use crate::reach::reached;
use crate::records::Records;

pub const SPACE: u64 = 5;

/// What a LiveKit token says, signed with this server's secret.
pub const CLAIMS: u8 = 0;
/// A token as it is.
pub const TOKEN: u8 = 1;
pub const ROOM: u8 = 2;
pub const SUBSCRIPTION: u8 = 3;
pub const BEARER: u8 = 4;
pub const BLOB: u8 = 5;
pub const PARTICIPANT: u8 = 6;
/// The header that says which door a request came through.
pub const DOOR: u8 = 7;
/// An IP address, as 4 or 16 bytes.
pub const ADDRESS: u8 = 8;
const HTTP_KINDS: u8 = 9;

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
                if let Some(subscription) = fuzzing::subscription(bytes)
                    && let Some(url) = fuzzing::push_endpoint(&subscription)
                {
                    let host = url.host_str().expect("it was checked");
                    let host = host.trim_matches(['[', ']']);
                    assert!(host.parse::<IpAddr>().is_err(), "a push to an address");
                    reached("subscription");
                }
            }
            PARTICIPANT => {
                if fuzzing::participant(bytes) {
                    reached("participant");
                }
            }
            DOOR => {
                if fuzzing::door(bytes) {
                    let hex = |b: &u8| b.is_ascii_digit() || (b'a'..=b'f').contains(b);
                    assert!(bytes.len() == 32 && bytes.iter().all(hex));
                    reached("door");
                }
            }
            ADDRESS => {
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

/// The size of each part but the last, for the small ones of an input.
pub const PART: usize = 16;

pub fn client_frame(data: &[u8]) {
    for (_, bytes) in Records(data).take(8) {
        let frame = pb::ClientFrame::decode(bytes).unwrap_or_default();
        match &frame.request {
            Some(Request::SubmitCommitPart(part)) if fuzzing::sized(part, PART) => {
                assert!(part.bytes.len() == PART || part.last && part.bytes.len() < PART);
                reached("part");
            }
            Some(request) => statuses(request),
            None => {}
        }
    }
}

/// The tag of what the person `n` stored.
pub fn status_tag(n: u8) -> Vec<u8> {
    vec![n; 8]
}

fn statuses(request: &Request) {
    match request {
        Request::SetStatus(s) if fuzzing::status_set(s) => {
            let size = s.sealed.as_ref().map(Vec::len);
            assert!(match size {
                None => s.hidden.is_some(),
                Some(size) => size == 0 || size == SEALED_BYTES,
            });
            reached("status set");
        }
        Request::GetStatuses(g) => {
            let row = |(n, who): (u8, &Person)| pb::StatusRow {
                member: who.id(),
                tag: status_tag(n),
                sealed: vec![n; SEALED_BYTES],
            };
            let held: Vec<_> = (0..).zip(people()).map(row).collect();
            let given = fuzzing::statuses(&held, &g.have);
            // Each is either sent or said to be kept.
            let has = |r: &pb::StatusRow| g.have.contains(&r.tag);
            let lacked: Vec<_> = held.iter().filter(|r| !has(r)).cloned().collect();
            assert_eq!(given.rows, lacked);
            assert_eq!(given.kept.len(), g.have.len().div_ceil(8));
            for (i, tag) in g.have.iter().enumerate() {
                let kept = given.kept[i / 8] >> (i % 8) & 1 == 1;
                assert_eq!(kept, held.iter().any(|r| r.tag == *tag));
            }
            if lacked.len() < held.len() {
                reached("statuses kept");
            }
        }
        _ => {}
    }
}
