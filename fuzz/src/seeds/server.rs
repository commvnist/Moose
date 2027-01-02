use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_e2ee::status::SEALED_BYTES;
use moose_proto::Message;
use moose_proto::v1 as pb;
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::community_entry::Change;

use super::{Seeds, input};
use crate::people::people;
use crate::server::{
    ADDRESS, BEARER, BLOB, CARD, CLAIMS, DOOR, FAILOVER, FRAME, FROM, GRANT, GRANT_HEADER, HEADER,
    HERE, LIST, LIVEKIT, NETWORK, NOTICE, NOW, PART, PARTICIPANT, POST, RELAYED, ROOM, SPACE,
    SUBSCRIPTION, TOKEN, status_tag,
};

/// The key of a browser, from RFC 8291's example.
const BROWSER_KEY: &str =
    "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";

pub fn peer() -> Seeds {
    let signature = B64.encode([1; 64]);
    let moved = pb::CommunityEntry {
        sequence: 4,
        previous_hash: vec![1; 32],
        author: people()[0].id(),
        created_at: NOW,
        change: Some(pb::community_entry::Change::HubMove(pb::HubMove {
            to_domain: "other.example".into(),
            space: 5,
            reason: pb::MoveReason::Failover as i32,
            ..Default::default()
        })),
        ..Default::default()
    };
    let grant = pb::CopyGrant {
        hub: FROM.into(),
        space: SPACE,
        to: HERE.into(),
        expires: 60,
        member: people()[0].id(),
    }
    .encode_to_vec();
    let signed_grant = pb::Signed {
        body: grant.clone(),
        signature: vec![1; 64],
        second: Vec::new(),
    }
    .encode_to_vec();
    let card = pb::ServerCard {
        domain: FROM.into(),
        server_key: people()[0].id(),
        networks: vec![NETWORK.into()],
        ..Default::default()
    };
    let list = pb::Network {
        id: NETWORK.into(),
        servers: vec![HERE.into(), FROM.into()],
        version: 3,
    };
    vec![
        (
            "grant",
            input(
                &[],
                &[
                    (GRANT, grant.clone()),
                    (GRANT_HEADER, B64.encode(signed_grant).into()),
                ],
            ),
        ),
        (
            "door",
            input(&[], &[(DOOR, b"0123456789abcdef0123456789abcdef")]),
        ),
        (
            "card",
            input(
                &[],
                &[(CARD, card.encode_to_vec()), (LIST, list.encode_to_vec())],
            ),
        ),
        (
            "header",
            input(
                &[],
                &[(HEADER, format!("other.example:8443 now {signature}"))],
            ),
        ),
        (
            "status stored",
            input(
                &[],
                &[
                    (
                        NOTICE,
                        [&[0, 0, 0, 0, 0, 0, 0, 5][..], &people()[1].id(), &[1]].concat(),
                    ),
                    (NOTICE, vec![0, 0, 0, 0, 0, 0, 0, 5]),
                ],
            ),
        ),
        ("failover", input(&[], &[(FAILOVER, moved.encode_to_vec())])),
        (
            "addresses",
            input(
                &[],
                &[
                    (ADDRESS, vec![93, 184, 215, 14]),
                    (ADDRESS, vec![100, 64, 0, 1]),
                    (
                        ADDRESS,
                        vec![0x20, 1, 0xd, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
                    ),
                ],
            ),
        ),
    ]
}

pub fn http_in() -> Seeds {
    let claims = serde_json::json!({
        "iss": LIVEKIT, "exp": NOW + 60, "nbf": NOW, "sha256": "AAAA",
    });
    let key = B64.encode(people()[0].id());
    let participant = serde_json::json!({
        "identity": key, "name": key,
        "permission": { "can_publish_sources": ["microphone"] },
    });
    let subscription = serde_json::json!({
        "endpoint": "https://push.example/send/1", "p256dh": BROWSER_KEY, "auth": "AAAAAAAAAAAAAAAAAAAAAA",
    });
    vec![
        (
            "call service",
            input(
                &[],
                &[
                    (CLAIMS, claims.to_string()),
                    (TOKEN, "eyJhbGciOiJIUzI1NiJ9.e30.AAAA".into()),
                    (ROOM, "5.12".into()),
                ],
            ),
        ),
        (
            "browser",
            input(
                &[],
                &[
                    (SUBSCRIPTION, subscription.to_string()),
                    (BEARER, format!("Bearer {}", B64.encode([1; 32]))),
                    (PARTICIPANT, participant.to_string()),
                    (BLOB, "0123456789abcdef".repeat(2)),
                ],
            ),
        ),
        (
            "webhook",
            input(
                &[],
                &[(POST, r#"{"content":"hi","text":null,"n":[1.5e3]}"#)],
            ),
        ),
    ]
}

pub fn client_frame() -> Seeds {
    let frame = |request| pb::ClientFrame {
        request_id: 1,
        space: SPACE,
        request: Some(request),
    };
    let part = |index, bytes, last| {
        let part = pb::SubmitCommitPart {
            index,
            bytes: vec![1; bytes],
            last,
        };
        (
            FRAME,
            frame(Request::SubmitCommitPart(part)).encode_to_vec(),
        )
    };
    let relayed = |request| {
        let asked = pb::HubRequest {
            hub: HERE.into(),
            space: SPACE,
            frame: Some(frame(request)),
            time: NOW,
            nonce: vec![1; 16],
            device_key: people()[0].device.public().to_vec(),
        };
        (RELAYED, asked.encode_to_vec())
    };
    let set = |sealed, hidden| {
        Request::SetStatus(pb::SetStatus {
            sealed,
            replaces: status_tag(0),
            hidden,
        })
    };
    let get = Request::GetStatuses(pb::GetStatuses {
        have: (0..9).map(status_tag).rev().collect(),
        ..Default::default()
    });
    vec![
        (
            "parts",
            input(&[], &[part(0, PART, false), part(1, 3, true)]),
        ),
        (
            "relayed",
            input(&[], &[relayed(Request::GetHead(pb::GetHead::default()))]),
        ),
        (
            "own status",
            input(
                &[],
                &[
                    relayed(set(Some(vec![1; SEALED_BYTES]), None)),
                    (FRAME, frame(set(None, Some(true))).encode_to_vec()),
                    // Neither is taken.
                    relayed(set(Some(vec![1; SEALED_BYTES + 1]), None)),
                    (FRAME, frame(set(None, None)).encode_to_vec()),
                ],
            ),
        ),
        // A last byte of `kept` that holds one bit.
        (
            "statuses",
            input(&[], &[(FRAME, frame(get).encode_to_vec())]),
        ),
    ]
}

pub fn copy() -> Seeds {
    let change = |change| {
        let entry = pb::CommunityEntry {
            change: Some(change),
            ..Default::default()
        };
        entry.encode_to_vec()
    };
    let moved = change(Change::HubMove(pb::HubMove {
        to_domain: HERE.into(),
        space: 9,
        ..Default::default()
    }));
    let left = change(Change::Leave(pb::Leave {}));
    vec![
        (
            "moved",
            input(&[20], &[(0, moved.clone()), (2, left.clone())]),
        ),
        ("full", input(&[3], &[(1, left), (0, moved)])),
    ]
}
