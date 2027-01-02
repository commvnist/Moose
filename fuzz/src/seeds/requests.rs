use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_e2ee::status::SEALED_BYTES;
use moose_identity::helpers::{BOX_BYTES, SEALED_BYTES as SEALED, SET_ID_BYTES};
use moose_proto::Message;
use moose_proto::v1 as pb;

use super::{Seeds, input};
use crate::people::{people, unsigned};
use crate::requests::{
    BODY, GROUPS, HERE, IDS, INVITE, ITEM, KINDS, MESSAGES, NONCE, OTHER, PACKAGES, PAGE_KINDS,
    PASSWORD, PAYMENT, POSTED, REFUSED, SIGN_IN, STATUSES, TICKET, TOLD, VAULT,
};
use crate::server::NOW;

pub fn requests() -> Seeds {
    let me = &people()[0];
    let ticket = pb::CallTicket {
        issuer: "other.example".into(),
        via: HERE.into(),
        identity: me.id(),
        device: me.device.public().to_vec(),
        space: 5,
        channel: 7,
        publish: vec!["microphone".into()],
        expires: NOW + 60,
    };
    let redeem = pb::RedeemTicket {
        presentation: Some(unsigned(&pb::TicketPresentation {
            ticket: Some(unsigned(&ticket)),
            via: HERE.into(),
            time: NOW,
            nonce: vec![5; 16],
        })),
        identity_document: Some(unsigned(&me.document(1))),
    };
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
        r#"{{"identity_document":"AAAA","vault":[{{"item":"wrap/password","ciphertext":"AAAA"}}],"device_key":"{key}"}}"#
    );
    let created = r#"{"id":"AAAA","rawId":"AAAA","response":{"attestationObject":"AAAA","clientDataJSON":"AAAA"},"type":"public-key"}"#;
    let signed = r#"{"id":"AAAA","rawId":"AAAA","response":{"authenticatorData":"AAAA","clientDataJSON":"AAAA","signature":"AAAA"},"type":"public-key"}"#;
    let proof = r#"{"document":"AAAA","signature":"AAAA","time":5}"#;
    let one = |tag: u8, bytes: Vec<u8>| input(&[], &[(tag, bytes)]);
    let zeros = |n: usize| B64.encode(vec![0; n]);
    let slot = |n: usize| {
        let (token, sealed) = (B64.encode(people()[n].id()), zeros(SEALED));
        format!(
            r#"{{"token":"{token}","answer_hash":"{key}","answer":"{sealed}","share":"{sealed}"}}"#
        )
    };
    // Three friends have three pairs.
    let chosen = format!(
        r#"{{"set":"{}","slots":[{},{},{}],"boxes":"{}","order":"AAAA"}}"#,
        zeros(SET_ID_BYTES),
        slot(1),
        slot(2),
        slot(3),
        zeros(3 * BOX_BYTES)
    );
    vec![
        ("ticket", one(TICKET, redeem.encode_to_vec())),
        ("sign-in", one(SIGN_IN, auth.encode_to_vec())),
        (
            "invite",
            one(INVITE, format!("moose-network:{key}#{HERE}").into_bytes()),
        ),
        ("payment", one(PAYMENT + KINDS, payment.encode_to_vec())),
        ("uploader", one(PAYMENT, vec![9; 32])),
        (
            "passkeys",
            bodies(
                0,
                &[
                    format!(r#"{{"name":"ada","display_name":"Ada","member_proof":{proof}}}"#),
                    format!(r#"{{"ceremony":"a","credential":{created},"account":{account}}}"#),
                    format!(r#"{{"ceremony":"a","credential":{signed},"device_key":"{key}"}}"#),
                    r#"{"name":"ada","request":"AAAA","open":true}"#.into(),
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
                8,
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
                16,
                &[
                    format!(r#"{{"device_key":"{key}","recovery":"AAAA"}}"#),
                    r#"{"address":"ada@other.example","version":2}"#.into(),
                    r#"{"ciphertext":"AAAA","version":1}"#.into(),
                    format!(r#"{{"device_key":"{key}"}}"#),
                    r#"{"document":"AAAA"}"#.into(),
                    r#"{"display_name":"Ada","password_request":"AAAA"}"#.into(),
                    r#"{"ceremony":"a","upload":"AAAA","statement":"AAAA","document":"AAAA","vault":[]}"#.into(),
                    r#"{"friend":true}"#.into(),
                ],
            ),
        ),
        (
            "settings",
            bodies(
                24,
                &[r#"{"friend_requests":"nobody","dms_at_home":true}"#.into()],
            ),
        ),
        (
            "locks and wakes",
            bodies(
                25,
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
                    (BODY, b"\x1d{\"until\":1800000000}".to_vec()),
                    (BODY, b"\x1d{\"until\":18446744073709551615}".to_vec()),
                ],
            ),
        ),
        (
            "vault",
            one(
                VAULT,
                br#"[{"item":"wrap/password","ciphertext":"AAAA"},{"item":"a","ciphertext":""}]"#
                    .to_vec(),
            ),
        ),
        (
            "friends",
            bodies(
                30,
                &[
                    chosen,
                    r#"{"set":"AAAA","slot":1,"order":"AAAA"}"#.into(),
                    r#"{"name":"ada","token":"AAAA","key":"AAAA","proof":"AAAA","asked":5}"#.into(),
                    r#"{"name":"ada","token":"AAAA"}"#.into(),
                    r#"{"name":"ada","request":"AAAA","answer":"AAAA","sealed":"AAAA"}"#.into(),
                ],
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

pub fn pages() -> Seeds {
    let message = |id| pb::PeerMessage {
        id,
        channel: 7,
        epoch: 2,
        envelope: vec![1; 40],
        server_time: NOW,
        delete_tag: vec![3; 32],
        ..Default::default()
    };
    let messages = pb::PeerMessages {
        messages: vec![message(5), message(9)],
        through: 9,
        blobs: vec![pb::PeerBlob {
            id: vec![4; 16],
            channel: 7,
            size: 100,
            read_hash: vec![5; 32],
            message: 9,
            ..Default::default()
        }],
    };
    let ids = pb::PeerMessageIds {
        ids: vec![5, 9],
        through: 9,
    };
    let group = |name| pb::PeerGroup {
        name,
        epoch: 3,
        ..Default::default()
    };
    let groups = pb::PeerGroups {
        groups: vec![group(5), group(50)],
        segments: vec![pb::PeerSegment {
            channel: 5,
            channel_start: 1,
            group_name: 5,
            group_start: 1,
            ..Default::default()
        }],
    };
    let commits = pb::PeerCommits {
        commits: vec![pb::PeerCommit {
            epoch: 3,
            commit: vec![1; 40],
            ..Default::default()
        }],
    };
    let heads = pb::PeerHeads {
        heads: vec![pb::PeerHead {
            space: 5,
            log_head: 6,
            messages_through: 9,
            groups: vec![group(5)],
            statuses: vec![6; 32],
        }],
    };
    let status = |member, tag, hidden| pb::PeerStatus {
        row: Some(pb::StatusRow {
            member,
            tag,
            sealed: vec![1; SEALED_BYTES],
        }),
        hidden,
    };
    let statuses = pb::PeerStatuses {
        statuses: vec![
            status(people()[0].id(), vec![1; 8], false),
            status(people()[1].id(), vec![], true),
            status(vec![9; 32], vec![1; 8], false),
        ],
        more: true,
    };
    let reach = pb::PeerReach {
        out_of_reach: true,
        reports: vec![unsigned(&pb::Reachability::default())],
    };
    let answer = pb::PeerFailoverAnswer {
        lost: true,
        domain: HERE.into(),
        space: 5,
        ..Default::default()
    };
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
    let told = pb::PeerFailover {
        from_domain: HERE.into(),
        from_space: 4,
        space: 5,
        entry: Some(unsigned(&moved)),
        messages_through: 9,
        superseded: None,
        entries: vec![unsigned(&moved)],
    };
    let refused = [
        &[29][..],
        br#"{"code":"RATE_LIMITED","message":"Later.","reference":"","moved_to":{"domain":"a.example","space":5}}"#,
    ]
    .concat();
    let after = |kind: u8, id: u8| kind + PAGE_KINDS * id;
    let one = |tag: u8, bytes: Vec<u8>| input(&[], &[(tag, bytes)]);
    vec![
        (
            "messages",
            one(after(MESSAGES, 4), messages.encode_to_vec()),
        ),
        ("ids", one(after(IDS, 4), ids.encode_to_vec())),
        ("groups", one(after(GROUPS, 6), groups.encode_to_vec())),
        ("told", one(TOLD, told.encode_to_vec())),
        ("refused", one(REFUSED, refused)),
        ("commits", one(OTHER, commits.encode_to_vec())),
        ("statuses", one(STATUSES, statuses.encode_to_vec())),
        ("too many statuses", one(STATUSES, [0x0a, 0].repeat(601))),
        ("heads", one(OTHER, heads.encode_to_vec())),
        ("reach", one(OTHER, reach.encode_to_vec())),
        ("answer", one(OTHER, answer.encode_to_vec())),
    ]
}
