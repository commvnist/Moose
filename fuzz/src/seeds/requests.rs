use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_identity::pieces;
use moose_proto::Message;
use moose_proto::v1 as pb;
use moose_server::fuzzing::BODIES;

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
        account: me.id(),
        steps: vec![unsigned(&me.first_step())],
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
        ..Default::default()
    };
    let item = pb::InboxItem {
        id: vec![1; 16],
        sender: me.id(),
        recipient: people()[1].id(),
        sent_at: NOW,
        kind: Some(pb::inbox_item::Kind::FriendRequest(pb::FriendRequest {
            sealed: vec![7; moose_identity::inbox::SEALED_BYTES],
        })),
        device: me.device.public().to_vec(),
    };
    let packages = pb::PublishKeyPackages {
        packages: vec![vec![1; 40]],
        last_resort: vec![2; 40],
    };
    let key = B64.encode(me.id());
    let bodies = |all: &[(&str, String)]| {
        let body = |(name, body): &(&str, String)| {
            let which = BODIES.iter().position(|(other, _)| other == name);
            let which = which.expect("the server reads such a body") as u8;
            (BODY, [&[which][..], body.as_bytes()].concat())
        };
        input(&[], &all.iter().map(body).collect::<Vec<_>>())
    };
    let piece = r#"{"name":"AAAA","sealed":"AAAA"}"#;
    let wraps = r#"{"password":"AAAA","recovery":"AAAA","waiting":"AAAA"}"#;
    let account = format!(
        r#"{{"steps":"AAAA","vault":[{piece}],"wraps":{wraps},"devices":{{"{key}":"AAAA"}}}}"#
    );
    let sign_in =
        format!(r#""account":"{key}","device_key":"{key}","ceremony":"a","signature":"AAAA""#);
    let one = |tag: u8, bytes: Vec<u8>| input(&[], &[(tag, bytes)]);
    vec![
        ("sign-in", one(SIGN_IN, auth.encode_to_vec())),
        ("payment", one(PAYMENT + KINDS, payment.encode_to_vec())),
        ("uploader", one(PAYMENT, vec![9; 32])),
        (
            "passwords",
            bodies(&[
                (
                    "PasswordRegisterStart",
                    r#"{"name":"ada","request":"AAAA","invite_code":"AAAA"}"#.into(),
                ),
                (
                    "PasswordRegisterFinish",
                    format!(r#"{{"ceremony":"a","upload":"AAAA","account":{account}}}"#),
                ),
                (
                    "PasswordLoginStart",
                    r#"{"name":"ada","request":"AAAA"}"#.into(),
                ),
                (
                    "PasswordLoginFinish",
                    r#"{"ceremony":"a","finalization":"AAAA"}"#.into(),
                ),
                ("InviteCode", r#"{"invite_code":"AAAA"}"#.into()),
            ]),
        ),
        (
            "recovery",
            bodies(&[
                (
                    "RecoveryLogin",
                    r#"{"name":"ada","ceremony":"a","signature":"AAAA"}"#.into(),
                ),
                ("RenewStart", r#"{"request":"AAAA"}"#.into()),
                (
                    "Renewal",
                    format!(
                        r#"{{"ceremony":"a","upload":"AAAA","steps":"AAAA","base":1,"pieces":[{piece}],"wraps":{wraps},"devices":{{"{key}":"AAAA"}}}}"#
                    ),
                ),
                (
                    "LastRenewal",
                    format!(
                        r#"{{"record":"AAAA","base":1,"pieces":[{piece}],"wraps":{wraps},"devices":{{"{key}":"AAAA"}}}}"#
                    ),
                ),
                (
                    "AccountDeletion",
                    r#"{"ceremony":"a","signature":"AAAA","check":true}"#.into(),
                ),
            ]),
        ),
        (
            "devices",
            bodies(&[
                ("DeviceSignIn", format!("{{{sign_in}}}")),
                (
                    "StepPut",
                    format!(r#"{{"steps":"AAAA","devices":{{"{key}":"AAAA"}}}}"#),
                ),
                (
                    "Again",
                    format!(
                        r#"{{"name":"ada","record":"AAAA","made":{account},"open":true,{sign_in}}}"#
                    ),
                ),
                ("NoticesSeen", r#"{"ids":[1,2],"signature":"AAAA"}"#.into()),
                (
                    "VaultChange",
                    format!(r#"{{"base":1,"put":[{piece}],"drop":["AAAA"]}}"#),
                ),
                ("Contact", r#"{"friend":true}"#.into()),
            ]),
        ),
        (
            "settings",
            bodies(&[("Settings", r#"{"friend_requests":"nobody"}"#.into())]),
        ),
        (
            "locks",
            bodies(&[
                (
                    "LockPut",
                    r#"{"id":"AAAA","share":"AAAA","auths":["AAAA"],"keep":"AAAA"}"#.into(),
                ),
                ("LockOpen", r#"{"id":"AAAA","auth":"AAAA"}"#.into()),
            ]),
        ),
        (
            "quiet",
            bodies(&[
                ("Quiet", r#"{"until":1800000000}"#.into()),
                ("Quiet", r#"{"until":18446744073709551615}"#.into()),
            ]),
        ),
        ("vault", one(VAULT, vault_change())),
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
