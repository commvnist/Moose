use moose_proto::Message;
use moose_proto::v1::automod_rule::Trigger;
use moose_proto::v1::inbox_item::Kind;
use moose_proto::v1::{self as pb};

use super::{Seeds, input};
use crate::group::{CHANNEL, text};
use crate::items::{ASKED, CARD, COMMAND, INBOX, ISSUED, PAID, REPORT, REPORT_KEY, RULES, TEXT};
use crate::items::{KINDS, MEASURED, PROOF};
use crate::log::bot_card;
use crate::people::{people, unsigned};

pub fn items() -> Seeds {
    let item = |kind| {
        pb::InboxItem {
            id: vec![1; 16],
            sender_document: Some(unsigned(&people()[0].document(1))),
            recipient: people()[1].id(),
            sent_at: 100_000,
            kind: Some(kind),
            sealed_door: vec![7; 160],
        }
        .encode_to_vec()
    };
    let invite = Kind::ConversationInvite(pb::ConversationInvite {
        host: "home.example".into(),
        space: 5,
        root: vec![2; 32],
        invite_code: vec![3; 16],
        kind: pb::SpaceKind::Group as i32,
        name: "Friends".into(),
    });
    let message = pb::Sealed {
        body: Some(unsigned(&pb::SealedBody {
            content: Some(text("spam")),
            ..Default::default()
        })),
        ..Default::default()
    };
    let report = pb::ReportBody {
        channel: CHANNEL,
        message: 5,
        sealed_message: message.encode_to_vec(),
        reason: pb::ReportReason::Spam as i32,
        comment: "again".into(),
    };
    let report_key = pb::ReportKey {
        device_key: people()[0].device.public().to_vec(),
        seal_key: vec![4; 32],
    };
    let command = pb::CommandBody {
        name: "roll".into(),
        args: "2d6".into(),
        channel: CHANNEL,
        sender: people()[0].id(),
    };
    let card = bot_card(vec![pb::BotCommand {
        name: "roll".into(),
        description: "Rolls dice".into(),
    }]);
    let rule = |name: &str, trigger| pb::AutomodRule {
        name: name.into(),
        trigger: Some(trigger),
        ..Default::default()
    };
    let rules = pb::AutomodRules {
        rules: vec![
            rule(
                "words",
                Trigger::Keywords(pb::Keywords {
                    terms: vec!["spam*".into(), "*ham".into()],
                    allow: vec!["spamalot".into()],
                }),
            ),
            rule(
                "links",
                Trigger::Links(pb::Links {
                    allowed_domains: vec!["home.example".into()],
                }),
            ),
        ],
    };
    let asked = pb::GetSendTokens {
        batches: vec![pb::TokenBatch {
            class: 1,
            channel: CHANNEL,
            // A point of the group: twice its base point.
            blinded: vec![
                [
                    0x6a, 0x49, 0x32, 0x10, 0xf7, 0x49, 0x9c, 0xd1, 0x7f, 0xec, 0xb5, 0x10, 0xae,
                    0x0c, 0xea, 0x23, 0xa1, 0x10, 0xe8, 0xd5, 0xb9, 0x01, 0xf8, 0xac, 0xad, 0xd3,
                    0x09, 0x5c, 0x73, 0xa3, 0xb9, 0x19,
                ]
                .to_vec(),
            ],
        }],
    };
    let paid = pb::TokenPayment {
        rights: 3,
        ended: 2,
        period: 4,
        tokens: vec![pb::SendToken {
            input: vec![1; 32],
            output: vec![2; 64],
        }],
    };
    let one = |tag: u8, bytes: Vec<u8>| input(&[], &[(tag, bytes)]);
    let friend = Kind::FriendRequest(pb::FriendRequest { dms_at_home: true });
    let proof = |choice: u8, subject: &[u8]| {
        let side = [&b"home.example"[..], b"ada", subject].join(&0xff);
        one(PROOF + choice * KINDS, [&side[..], &side].join(&0xff))
    };
    // A day of hours in which the other server is nearer.
    let measurements = (0..=25u64).map(|hour| pb::KeptMeasurements {
        device: people()[0].device.public().to_vec(),
        measurements: Some(pb::Measurements {
            at: 200_000 + hour * 3600,
            round_trips: [("home.example", 200), ("other.example", 20)]
                .map(|(domain, ms)| pb::RoundTrip {
                    domain: domain.into(),
                    ms,
                })
                .into(),
            activity_weight: 3,
        }),
    });
    let measured = pb::ClientState {
        measurements: measurements.collect(),
        ..Default::default()
    };
    vec![
        ("move proof", proof(0, &[0, 0, 5])),
        ("session proof", proof(1, b"")),
        ("order to erase", proof(2, b"")),
        ("order to sign in", proof(2, b"a")),
        ("order of a password", proof(2, b"ab")),
        ("order to delete", proof(2, b"abc")),
        (
            "orders about friends",
            [proof(2, b"abcd"), proof(2, b"abcde")].concat(),
        ),
        ("measured", one(MEASURED, measured.encode_to_vec())),
        ("friend", one(INBOX, item(friend))),
        ("invite", one(INBOX, item(invite))),
        ("report", one(REPORT, report.encode_to_vec())),
        ("report key", one(REPORT_KEY, report_key.encode_to_vec())),
        ("card", one(CARD, card.body)),
        ("command", one(COMMAND, command.encode_to_vec())),
        (
            "rules",
            input(
                &[],
                &[
                    (RULES, rules.encode_to_vec()),
                    (
                        TEXT,
                        b"no spamming at https://evil.example/x, spamalot".to_vec(),
                    ),
                ],
            ),
        ),
        ("asked", one(ASKED, asked.encode_to_vec())),
        ("issued", one(ISSUED, vec![])),
        ("issued changed", one(ISSUED, vec![3, 0, 0, 1])),
        ("paid", one(PAID, paid.encode_to_vec())),
    ]
}
