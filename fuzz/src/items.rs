//! What reaches an inbox, a moderator, a bot, and the tokens that pay for
//! sealed requests.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use moose_core::automod;
use moose_core::bot_commands::{self, CommandSecret};
use moose_core::community::open_card;
use moose_core::inbox::open_item;
use moose_core::keys::Purpose;
use moose_core::report::{self, Listed};
use moose_core::tokens::{Blinded, Class, Token, TokenKey, info};
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};

use crate::group::CHANNEL;
use crate::messages;
use crate::patch::patched;
use crate::people::{self, PEOPLE, people};
use crate::records::Records;
use crate::sealing::boxed;

pub const INBOX: u8 = 0;
pub const REPORT: u8 = 1;
pub const REPORT_KEY: u8 = 2;
pub const CARD: u8 = 3;
pub const COMMAND: u8 = 4;
/// Rules, tried on the text of the record after.
pub const RULES: u8 = 5;
pub const TEXT: u8 = 6;
/// A member's ask for tokens.
pub const ASKED: u8 = 7;
/// Changes to the server's answer to one.
pub const ISSUED: u8 = 8;
pub const PAID: u8 = 9;
pub const KINDS: u8 = 10;

pub fn items(data: &[u8]) {
    static KEY: OnceLock<TokenKey> = OnceLock::new();
    let key = KEY.get_or_init(TokenKey::generate);
    let mut rules = vec![];
    for (tag, bytes) in Records(data).take(6) {
        let who = &people()[usize::from(tag / KINDS) % PEOPLE];
        match tag % KINDS {
            INBOX => inbox(bytes),
            REPORT => reported(bytes),
            REPORT_KEY => {
                let signed = who.device.sign(Purpose::ReportKey, bytes.to_vec());
                if let Ok((device, _)) = report::verify_report_key(&signed) {
                    assert_eq!(device, who.device.public());
                }
            }
            CARD => {
                let mut card = Signed {
                    body: bytes.to_vec(),
                    signature: vec![],
                };
                people::card(&mut card);
                let _ = open_card(&card);
            }
            COMMAND => {
                let secret = CommandSecret::from_bytes([31; 32]);
                let command = pb::Command {
                    bot: vec![],
                    sealed: boxed(b"moose.v1 bot command", &secret.public(), bytes),
                };
                let sender = who.key.public();
                if bot_commands::open(&secret, &command, CHANNEL, &sender).is_some() {
                    let elsewhere = bot_commands::open(&secret, &command, CHANNEL + 1, &sender);
                    assert_eq!(elsewhere, None, "a command opened in two channels");
                }
            }
            RULES => {
                if let Ok(all) = pb::AutomodRules::decode(bytes)
                    && automod::check_rules(&all, &[1].into(), &[CHANNEL].into()).is_ok()
                {
                    rules = all.rules;
                }
            }
            TEXT => {
                let text = String::from_utf8_lossy(bytes);
                for roles in [BTreeSet::new(), [1].into()] {
                    let _ = automod::check(&rules, CHANNEL, &roles, &text);
                }
            }
            ASKED => {
                if let Ok(asked) = pb::GetSendTokens::decode(bytes) {
                    for batch in asked.batches.iter().take(2) {
                        let class = Class::from_u32(batch.class).unwrap_or(Class::Send);
                        let _ = key.issue(&info(1, class, batch.channel, 3, 4), &batch.blinded);
                    }
                }
            }
            ISSUED => {
                let info = info(1, Class::Send, CHANNEL, 3, 4);
                let asked = Blinded::new(2);
                let issued = key
                    .issue(&info, &asked.blinded)
                    .expect("it was asked right");
                let whole = [&issued.evaluated.concat()[..], &issued.proof].concat();
                let changed = patched(&whole, bytes);
                let mut parts = changed.chunks(32).map(<[u8]>::to_vec);
                let evaluated: Vec<_> = parts.by_ref().take(2).collect();
                let proof = parts.collect::<Vec<_>>().concat();
                let taken = asked.finish(&key.public(), &info, &evaluated, &proof);
                // What follows the proof isn't read.
                assert_eq!(
                    taken.is_ok(),
                    changed.starts_with(&whole),
                    "a changed answer was taken"
                );
            }
            _ => {
                if let Ok(paid) = pb::TokenPayment::decode(bytes) {
                    for token in paid.tokens.into_iter().take(4) {
                        if let Ok(input) = token.input.try_into() {
                            let token = Token {
                                input,
                                output: token.output,
                            };
                            let made = key.check(&info(1, Class::Send, CHANNEL, 3, 4), &token);
                            assert!(!made, "a made-up token was taken");
                        }
                    }
                }
            }
        }
    }
}

/// An inbox item, signed by the identity its document names.
fn inbox(bytes: &[u8]) {
    let mut signed = Signed {
        body: bytes.to_vec(),
        signature: vec![],
    };
    if let Ok(mut item) = pb::InboxItem::decode(bytes)
        && let Some(document) = &mut item.sender_document
        && let Ok(named) = pb::IdentityDocument::decode(document.body.as_slice())
        && let Some(sender) = people::person(&named.identity_key)
    {
        people::document(document);
        signed = sender.key.sign(Purpose::InboxItem, item.encode_to_vec());
    }
    let _ = open_item(&signed);
}

/// A report's body, sealed to a moderator's device, about a message of the
/// first person's.
fn reported(bytes: &[u8]) {
    let author = &people()[0];
    let moderator = &people()[2].device;
    let mut bytes = bytes.to_vec();
    if let Ok(mut body) = pb::ReportBody::decode(&bytes[..]) {
        body.sealed_message =
            messages::signed(author, (CHANNEL, 1), &[0; 32], &body.sealed_message);
        bytes = body.encode_to_vec();
    }
    let (_, to) = report::verify_report_key(&report::report_key(moderator)).expect("its own key");
    let opened = report::open(moderator, &boxed(b"moose.v1 report", &to, &bytes));
    if let Ok(body) = opened {
        let device = author.device.public();
        let listed = Listed {
            channel: body.channel,
            message: body.message,
            sender_device: device.as_bytes(),
            epoch: 1,
        };
        if let Ok(checked) = report::verify(&body, &listed) {
            assert_eq!((checked.channel, checked.device), (body.channel, device));
        }
    }
}
