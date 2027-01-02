use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_e2ee::status::SEALED_BYTES;
use moose_proto::Message;
use moose_proto::v1 as pb;
use moose_proto::v1::client_frame::Request;

use super::{Seeds, input};
use crate::people::people;
use crate::server::{
    ADDRESS, BEARER, BLOB, CLAIMS, DOOR, LIVEKIT, NOW, PART, PARTICIPANT, ROOM, SPACE,
    SUBSCRIPTION, TOKEN, status_tag,
};

/// The key of a browser, from RFC 8291's example.
const BROWSER_KEY: &str =
    "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";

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
                    (DOOR, "0123456789abcdef".repeat(2)),
                ],
            ),
        ),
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
        (0, frame(Request::SubmitCommitPart(part)).encode_to_vec())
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
            "own status",
            input(
                &[],
                &[
                    (
                        0,
                        frame(set(Some(vec![1; SEALED_BYTES]), None)).encode_to_vec(),
                    ),
                    (0, frame(set(None, Some(true))).encode_to_vec()),
                    // Neither is taken.
                    (
                        0,
                        frame(set(Some(vec![1; SEALED_BYTES + 1]), None)).encode_to_vec(),
                    ),
                    (0, frame(set(None, None)).encode_to_vec()),
                ],
            ),
        ),
        // A last byte of `kept` that holds one bit.
        ("statuses", input(&[], &[(0, frame(get).encode_to_vec())])),
    ]
}
