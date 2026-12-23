use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_proto::Message;
use moose_proto::v1 as pb;

use super::{Seeds, input};
use crate::people::people;
use crate::server::{
    ADDRESS, BEARER, BLOB, CLAIMS, FAILOVER, HEADER, LIVEKIT, NOW, POST, ROOM, SUBSCRIPTION, TOKEN,
};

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
    vec![
        (
            "header",
            input(
                &[],
                &[(HEADER, format!("other.example:8443 now {signature}"))],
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
    let subscription = serde_json::json!({
        "endpoint": "https://push.example/send/1", "p256dh": "BAAA", "auth": "AAAA",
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
