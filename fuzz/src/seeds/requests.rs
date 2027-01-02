use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_identity::pieces;
use moose_proto::Message;
use moose_proto::v1 as pb;

use super::{Seeds, input};
use crate::people::{people, unsigned};
use crate::requests::{
    BODY, HERE, ITEM, KINDS, NONCE, PACKAGES, PASSWORD, PAYMENT, POSTED, SIGN_IN, VAULT,
};
use crate::server::NOW;

/// A change that the server takes, of a piece as long as all are.
fn vault_change() -> Vec<u8> {
    let [new, old] = [1, 2].map(|byte| B64.encode([byte; pieces::NAME]));
    let sealed = B64.encode([7; pieces::SEALED]);
    let put = format!(r#"{{"name":"{new}","sealed":"{sealed}"}}"#);
    format!(r#"{{"base":1,"put":[{put}],"drop":["{old}"]}}"#).into_bytes()
}

pub fn requests() -> Seeds {
    let me = &people()[0];
    let auth = pb::Auth {
        identity_document: Some(unsigned(&me.document(1))),
        device_key: me.device.public().to_vec(),
        challenge_signature: Some(unsigned(&pb::LoginChallenge {
            nonce: NONCE.to_vec(),
            server_name: HERE.into(),
        })),
        ..Default::default()
    };
    let payment = pb::TokenPayment {
        rights: 3,
        ended: 2,
        period: 4,
        tokens: vec![pb::SendToken {
            input: vec![1; 32],
            output: vec![2; 64],
        }],
    };
    let item = pb::InboxItem {
        id: vec![1; 16],
        sender_document: Some(unsigned(&me.document(1))),
        recipient: people()[1].id(),
        sent_at: NOW,
        kind: Some(pb::inbox_item::Kind::FriendRequest(pb::FriendRequest {
            dms_at_home: true,
        })),
        sealed_door: vec![7; 160],
    };
    let packages = pb::PublishKeyPackages {
        packages: vec![vec![1; 40]],
        last_resort: vec![2; 40],
        ..Default::default()
    };
    let key = B64.encode(me.id());
    // By the order of `fuzzing::BODIES`.
    let bodies = |from: u8, all: &[String]| {
        let body = |(n, body): (u8, &String)| (BODY, [&[n][..], body.as_bytes()].concat());
        input(&[], &(from..).zip(all).map(body).collect::<Vec<_>>())
    };
    let account = format!(
        r#"{{"identity_document":"AAAA","vault":[{{"name":"AAAA","sealed":"AAAA"}}],"wraps":{{"password":"AAAA","recovery":"AAAA","said":"AAAA"}},"device_key":"{key}"}}"#
    );
    let proof = r#"{"document":"AAAA","signature":"AAAA","time":5}"#;
    let one = |tag: u8, bytes: Vec<u8>| input(&[], &[(tag, bytes)]);
    vec![
        ("sign-in", one(SIGN_IN, auth.encode_to_vec())),
        ("payment", one(PAYMENT + KINDS, payment.encode_to_vec())),
        ("uploader", one(PAYMENT, vec![9; 32])),
        (
            "passwords",
            bodies(
                0,
                &[
                    format!(r#"{{"name":"ada","request":"AAAA","member_proof":{proof}}}"#),
                    format!(r#"{{"ceremony":"a","upload":"AAAA","account":{account}}}"#),
                    r#"{"name":"ada","request":"AAAA"}"#.into(),
                    format!(r#"{{"ceremony":"a","finalization":"AAAA","device_key":"{key}"}}"#),
                    r#"{"request":"AAAA"}"#.into(),
                ],
            ),
        ),
        (
            "recovery",
            bodies(
                5,
                &[
                    r#"{"recovery":"AAAA","ceremony":"a","upload":"AAAA","wrapped":"AAAA"}"#.into(),
                    r#"{"name":"ada"}"#.into(),
                    format!(r#"{{"ceremony":"a","signature":"AAAA","device_key":"{key}"}}"#),
                    r#"{"recovery":"AAAA","check":true}"#.into(),
                    r#"{"ids":[1,2]}"#.into(),
                    r#"{"invite_code":"AAAA"}"#.into(),
                    format!(r#"{{"device_key":"{key}"}}"#),
                    r#"{"signature":"AAAA"}"#.into(),
                ],
            ),
        ),
        (
            "devices",
            bodies(
                13,
                &[
                    format!(r#"{{"device_key":"{key}","recovery":"AAAA"}}"#),
                    r#"{"address":"ada@other.example","version":2}"#.into(),
                    r#"{"base":1,"put":[{"name":"AAAA","sealed":"AAAA"}],"drop":["AAAA"]}"#.into(),
                    format!(r#"{{"device_key":"{key}"}}"#),
                    r#"{"document":"AAAA"}"#.into(),
                    r#"{"password_request":"AAAA"}"#.into(),
                    r#"{"ceremony":"a","upload":"AAAA","statement":"AAAA","document":"AAAA","vault":[],"wraps":{}}"#.into(),
                    r#"{"friend":true}"#.into(),
                ],
            ),
        ),
        (
            "settings",
            bodies(
                21,
                &[r#"{"friend_requests":"nobody","dms_at_home":true}"#.into()],
            ),
        ),
        (
            "locks and wakes",
            bodies(
                22,
                &[
                    r#"{"id":"AAAA","share":"AAAA","auths":["AAAA"],"keep":"AAAA"}"#.into(),
                    r#"{"id":"AAAA","auth":"AAAA"}"#.into(),
                    r#"{"wakes":[{"token":"AAAA","kind":"mention"}]}"#.into(),
                    r#"{"gone":[0,99]}"#.into(),
                ],
            ),
        ),
        (
            "quiet",
            input(
                &[],
                &[
                    (BODY, b"\x1a{\"until\":1800000000}".to_vec()),
                    (BODY, b"\x1a{\"until\":18446744073709551615}".to_vec()),
                ],
            ),
        ),
        (
            "vault",
            one(
                VAULT,
                vault_change(),
            ),
        ),
        ("inbox", one(ITEM, item.encode_to_vec())),
        ("posted", one(POSTED, br#"{"data":"AAAA"}"#.to_vec())),
        // A point of the group: its base point.
        (
            "password",
            one(
                PASSWORD,
                vec![
                    0xe2, 0xf2, 0xae, 0x0a, 0x6a, 0xbc, 0x4e, 0x71, 0xa8, 0x84, 0xa9, 0x61, 0xc5,
                    0x00, 0x51, 0x5f, 0x58, 0xe3, 0x0b, 0x6a, 0xa5, 0x82, 0xdd, 0x8d, 0xb6, 0xa6,
                    0x59, 0x45, 0xe0, 0x8d, 0x2d, 0x76,
                ],
            ),
        ),
        ("packages", one(PACKAGES, packages.encode_to_vec())),
    ]
}
