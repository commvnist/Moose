//! What reaches the server from other servers, browsers and services, up to
//! the database.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{SystemTime, UNIX_EPOCH};

use moose_identity::address::Host;
use moose_log::community::Hub;
use moose_crypto::keys::Purpose;
use moose_e2ee::status::SEALED_BYTES;
use moose_proto::Message;
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::{self as pb, Signed};
use moose_server::servers::public_address;
use moose_server::{calls, failover, fuzzing};

use crate::log::{GROUP, start};
use crate::people::{PEOPLE, Person, people};
use crate::reach::reached;
use crate::records::Records;

/// A `Moose-Peer` header, whose `now` is the time it is read.
pub const HEADER: u8 = 0;
/// An entry that may be a failover.
pub const FAILOVER: u8 = 1;
/// An IP address, as 4 or 16 bytes.
pub const ADDRESS: u8 = 2;
/// A grant to copy a conversation, signed by its member.
pub const GRANT: u8 = 3;
pub const GRANT_HEADER: u8 = 4;
/// A server's card, signed by the key it names.
pub const CARD: u8 = 5;
/// The list of a network, signed by its keeper.
pub const LIST: u8 = 6;
/// The header that says which door a request came through.
pub const DOOR: u8 = 7;
/// What another process of this server says of a status it stored.
pub const NOTICE: u8 = 8;
const PEER_KINDS: u8 = 9;

pub const HERE: &str = "home.example";
pub const FROM: &str = "other.example";
pub const SPACE: u64 = 5;
pub const NETWORK: &str = "network";

fn host(name: &str) -> Host {
    Host::parse(name).expect("a host")
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.expect("after 1970").as_secs()
}

pub fn peer(data: &[u8]) {
    for (tag, bytes) in Records(data).take(8) {
        match tag % PEER_KINDS {
            HEADER => {
                let header =
                    String::from_utf8_lossy(bytes).replace(" now ", &format!(" {} ", now()));
                if let Some((from, named)) = fuzzing::peer_header(header.as_bytes()) {
                    assert_eq!(Some(from), named, "read as another server");
                    reached("header");
                }
            }
            FAILOVER => {
                let who = &people()[usize::from(tag / PEER_KINDS) % PEOPLE];
                let entry = who.key.sign(Purpose::CommunityEntry, bytes.to_vec());
                if let Some((entry, of)) = failover::failover_move(&entry) {
                    assert_eq!(entry.change, Some(pb::community_entry::Change::HubMove(of)));
                    reached("failover");
                }
                if let Ok(any) = Signed::decode(bytes) {
                    failover::failover_move(&any);
                }
            }
            GRANT => {
                if let Ok(mut grant) = pb::CopyGrant::decode(bytes) {
                    // Short of a day, as from now.
                    grant.expires = grant.expires.min(1 << 32) + now();
                    let who = &people()[usize::from(tag / PEER_KINDS) % PEOPLE];
                    let signed = who.key.sign(Purpose::CopyGrant, grant.encode_to_vec());
                    let me = people()[0].key.public();
                    if fuzzing::own_grant(&signed, &me, &host(FROM), SPACE, &host(HERE)) {
                        assert_eq!(grant.member, me.to_vec());
                        assert_eq!(who.key.public(), me, "another's grant was taken");
                        reached("grant");
                    }
                }
            }
            DOOR => {
                if fuzzing::door(bytes) {
                    let hex = |b: &u8| b.is_ascii_digit() || (b'a'..=b'f').contains(b);
                    assert!(bytes.len() == 32 && bytes.iter().all(hex));
                    reached("door");
                }
            }
            NOTICE => {
                if let Some((here, again)) = fuzzing::status_notice(bytes) {
                    // Its last byte is 1 or anything else.
                    let whose = bytes.len() - usize::from(here.is_some());
                    assert_eq!(again.len(), bytes.len());
                    assert_eq!(again[..whose], bytes[..whose]);
                    assert_eq!(here, bytes.get(whose).map(|&b| b == 1));
                    reached(if here.is_some() {
                        "notice"
                    } else {
                        "notice of all"
                    });
                }
            }
            GRANT_HEADER => {
                if fuzzing::grant(bytes).is_some() {
                    reached("grant header");
                }
            }
            CARD => {
                let who = &people()[usize::from(tag / PEER_KINDS) % PEOPLE];
                let card = who.key.sign(Purpose::ServerCard, bytes.to_vec());
                if fuzzing::card(&card.encode_to_vec(), &host(FROM)).is_some() {
                    reached("card");
                }
            }
            LIST => {
                let who = &people()[usize::from(tag / PEER_KINDS) % PEOPLE];
                let list = who.key.sign(Purpose::NetworkList, bytes.to_vec());
                let keeper = people()[0].key.public();
                let read = fuzzing::network_list(&list.encode_to_vec(), NETWORK, &keeper);
                assert!(read.is_none() || who.key.public() == keeper);
                if read.is_some() {
                    reached("list");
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
pub const PARTICIPANT: u8 = 7;
const HTTP_KINDS: u8 = 8;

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
            POST => {
                if fuzzing::posted(bytes) {
                    reached("post");
                }
            }
            PARTICIPANT => {
                if fuzzing::participant(bytes) {
                    reached("participant");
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

/// A frame as it comes.
pub const FRAME: u8 = 0;
/// What a device asks this hub through its home, signed by it.
pub const RELAYED: u8 = 1;
const FRAME_KINDS: u8 = 2;

/// The size of each part but the last, for the small ones of an input.
pub const PART: usize = 16;

pub fn client_frame(data: &[u8]) {
    for (tag, bytes) in Records(data).take(8) {
        match tag % FRAME_KINDS {
            FRAME => {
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
            _ => {
                let who = &people()[usize::from(tag / FRAME_KINDS) % PEOPLE];
                let relay = pb::PeerRelay {
                    request: Some(who.device.sign(Purpose::HubRequest, bytes.to_vec())),
                    identity_document: None,
                };
                let body = relay.encode_to_vec();
                if let Some((device, frame)) = fuzzing::relayed(&body, &host(HERE), SPACE, NOW) {
                    assert_eq!(device, who.device.public(), "taken as another device's");
                    assert_eq!(frame.space, SPACE);
                    reached("relayed");
                    frame.request.iter().for_each(statuses);
                }
                fuzzing::relayed(bytes, &host(HERE), SPACE, NOW);
            }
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

/// A conversation's log as its hub sends it: each record a change by the
/// member its tag names, the input's first byte how much a copy may hold.
pub fn copy(data: &[u8]) {
    let Some((&most, rest)) = data.split_first() else {
        return;
    };
    let most = u64::from(most) * 64;
    let begun = start(GROUP);
    let mut log = begun.clone();
    let mut entries = vec![];
    for (tag, bytes) in Records(rest).take(16) {
        if let Some(entry) = log.next(tag, bytes) {
            let _ = log.state.apply(&entry);
            entries.push(entry);
        }
    }
    let here = Hub {
        domain: host(HERE),
        space: 9,
    };
    let (taken, state) = fuzzing::copied(&begun.state, here.clone(), &entries, most);
    if taken > 0 {
        reached("taken");
    }
    if state.hub.as_ref() == Some(&here) {
        reached("moved here");
    }
    let holds: usize = entries[..taken].iter().map(Message::encoded_len).sum();
    // Twice as much where what it holds moves here; an entry it has no room
    // for may have moved on.
    let mut held = begun.state.clone();
    for entry in &entries[..taken] {
        held.apply(entry).expect("it was taken");
    }
    let twice = if held.hub.as_ref() == Some(&here) {
        2
    } else {
        1
    };
    assert!(holds as u64 <= most * twice, "a copy holds {holds} bytes");
}
