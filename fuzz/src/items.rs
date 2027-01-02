//! What reaches an inbox, a moderator, a bot, and the tokens that pay for
//! sealed requests.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use moose_crypto::keys::Purpose;
use moose_crypto::tokens::{Blinded, Class, Token, TokenKey, info};
use moose_e2ee::bot_commands::{self, CommandSecret};
use moose_e2ee::report::{self, Listed};
use moose_identity::account;
use moose_identity::address::Host;
use moose_identity::chain::consent;
use moose_identity::inbox::read_item;
use moose_identity::ways::WayOrder;
use moose_log::automod;
use moose_log::community::open_card;
use moose_proto::Message;
use moose_proto::v1::{self as pb, AccountStep, DeviceKind, Signed};
use sha2::{Digest, Sha256};

use crate::group::CHANNEL;
use crate::log::{COMMUNITY, start};
use crate::messages;
use crate::patch::patched;
use crate::people::{self, PEOPLE, Person, SPARE, people};
use crate::reach::{reached, read};
use crate::records::Records;
use crate::sealing::{boxed, report_boxed};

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
/// The two sides of a proof ([`proof`]).
pub const PROOF: u8 = 10;
pub const KINDS: u8 = 11;

pub fn items(data: &[u8]) {
    static KEY: OnceLock<TokenKey> = OnceLock::new();
    let key = KEY.get_or_init(TokenKey::generate);
    let mut rules = vec![];
    for (tag, bytes) in Records(data).take(6) {
        let who = &people()[usize::from(tag / KINDS) % PEOPLE];
        match tag % KINDS {
            INBOX => {
                let opened = people::item(bytes).encode_length_delimited_to_vec();
                if let Some(item) = read_item(&who.public(), &opened) {
                    reached("inbox item");
                    for who in people().iter().filter(|who| item.is_by(who.chain())) {
                        assert_eq!(item.sender, who.public());
                        assert_eq!(item.device, who.device.public());
                        reached("inbox item of theirs");
                    }
                }
            }
            REPORT => report(bytes),
            REPORT_KEY => {
                let signed = who.device.sign(Purpose::ReportKey, bytes.to_vec());
                if let Ok((device, _)) = report::verify_report_key(&signed) {
                    assert_eq!(device, who.device.public());
                    reached("report key");
                }
            }
            CARD => {
                let mut card = Signed {
                    body: bytes.to_vec(),
                    signature: vec![],
                    second: Vec::new(),
                };
                people::card(&mut card);
                if let Ok(card) = read("card", open_card(&card)) {
                    assert!(card.account.is_bot(), "a person's card");
                }
            }
            COMMAND => {
                let secret = CommandSecret::from_bytes([31; 32]);
                let command = pb::Command {
                    bot: vec![],
                    sealed: boxed(b"moose.v1 bot command", &secret.public(), bytes),
                };
                let sender = who.public();
                if bot_commands::open(&secret, &command, CHANNEL, &sender).is_some() {
                    let elsewhere = bot_commands::open(&secret, &command, CHANNEL + 1, &sender);
                    assert_eq!(elsewhere, None, "a command opened in two channels");
                    reached("command");
                }
            }
            RULES => {
                if let Ok(all) = pb::AutomodRules::decode(bytes)
                    && automod::check_rules(&all, &[1].into(), &[CHANNEL].into()).is_ok()
                {
                    rules = all.rules;
                    reached("rules");
                }
            }
            TEXT => {
                let text = String::from_utf8_lossy(bytes);
                for roles in [BTreeSet::new(), [1].into()] {
                    if automod::check(&rules, CHANNEL, &roles, &text).is_some() {
                        reached("caught");
                    }
                }
            }
            ASKED => {
                if let Ok(asked) = pb::GetSendTokens::decode(bytes) {
                    for batch in asked.batches.iter().take(2) {
                        let class = Class::from_u32(batch.class).unwrap_or(Class::Send);
                        let info = info(1, class, batch.channel, (3, 0), 4);
                        let _ = read("issued", key.issue(&info, &batch.blinded));
                    }
                }
            }
            ISSUED => {
                let info = info(1, Class::Send, CHANNEL, (3, 0), 4);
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
                let _ = read("answer", taken);
            }
            PROOF => proof(tag / KINDS, bytes),
            _ => {
                if let Ok(paid) = pb::TokenPayment::decode(bytes) {
                    for token in paid.tokens.into_iter().take(4) {
                        if let Ok(input) = token.input.try_into() {
                            let token = Token {
                                input,
                                output: token.output,
                            };
                            let made = key.check(&info(1, Class::Send, CHANNEL, (3, 0), 4), &token);
                            assert!(!made, "a made-up token was taken");
                            reached("payment");
                        }
                    }
                }
            }
        }
    }
}

/// A report's body about `author`'s message, and the key to it sealed to a
/// moderator's: `place` is the channel, the message and its epoch.
pub fn reported(
    author: &Person,
    place: (u64, u64, u64),
    to: &[u8; 32],
    bytes: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    let mut bytes = bytes.to_vec();
    if let Ok(mut body) = pb::ReportBody::decode(&bytes[..]) {
        if body.message == 0 {
            (body.channel, body.message) = (place.0, place.1);
        }
        body.sealed_message = messages::signed(
            author,
            (body.channel, place.2),
            &[0; 32],
            &body.sealed_message,
        );
        bytes = body.encode_to_vec();
    }
    report_boxed(to, &bytes)
}

fn report(bytes: &[u8]) {
    let author = &people()[0];
    let moderator = &people()[2].device;
    let (_, to) = report::verify_report_key(&report::report_key(moderator)).expect("its own key");
    let (sealed, key) = reported(author, (CHANNEL, 5, 1), &to, bytes);
    if let Ok(body) = report::open(moderator, &key, &sealed) {
        reached("report opened");
        let device = author.device.public();
        let listed = Listed {
            channel: body.channel,
            message: body.message,
            sender_device: device.as_bytes(),
            epoch: 1,
        };
        let log = &start(COMMUNITY).state;
        if let Ok(written) = report::written(log, &body.sealed_message)
            && report::verify(&body, &written.message, &listed).is_ok()
        {
            let checked = &written.message;
            assert_eq!((checked.channel, checked.device), (body.channel, device));
            assert_eq!(written.signer, author.public(), "framed");
            reached("report verified");
        }
    }
}

/// What a proof is signed over and what it is checked against, both from the
/// input: it holds for the same server, account and challenge and no other.
fn proof(choice: u8, bytes: &[u8]) {
    let mut parts = bytes.split(|b| *b == 0xff);
    let mut part = || parts.next().unwrap_or_default();
    let mut side = || {
        let host = Host::parse(&String::from_utf8_lossy(part()));
        (host, part(), part())
    };
    let ((Ok(host), whose, rest), (Ok(other), others, last)) = (side(), side()) else {
        return;
    };
    let person = |n: &[u8]| &people()[usize::from(n.first().copied().unwrap_or(0)) % PEOPLE];
    let (whose, others) = (person(whose), person(others));
    let (account, theirs) = (whose.public(), others.public());
    let (asked, answered) = (Sha256::digest(rest).into(), Sha256::digest(last).into());
    let same = (&host, account, rest) == (&other, theirs, last);
    let (device, way) = (&whose.device, &whose.password);
    let (good, same) = match choice % 5 {
        0 => {
            let made = account::sign_in(device, &host, &account, &asked);
            let key = device.public();
            let good = account::verify_sign_in(&key, &made, &other, &theirs, &answered);
            let by = people()[SPARE].device.public();
            let good_by = account::verify_sign_in(&by, &made, &other, &theirs, &answered);
            assert!(good_by.is_err() || by == key, "another device's sign-in");
            (good.is_ok(), same)
        }
        1 | 2 => {
            let (order, another) = match choice % 5 {
                1 => (WayOrder::SignIn, WayOrder::Delete),
                _ => (WayOrder::Delete, WayOrder::SignIn),
            };
            let made = order.sign(way, &host, &account, &asked);
            let key = way.public();
            let good = order.verify(&key, &made, &other, &theirs, &answered);
            let orders = another.verify(&key, &made, &other, &theirs, &answered);
            assert!(orders.is_err(), "an order serves for another");
            (good.is_ok(), same)
        }
        3 => {
            let ids = |bytes: &[u8]| -> Vec<i64> {
                let each = bytes.as_chunks::<8>().0.iter();
                each.map(|id| i64::from_be_bytes(*id)).collect()
            };
            let (ids, seen) = (ids(rest), ids(last));
            let made = account::sign_notice_answer(device, &host, &ids);
            let key = others.device.public();
            let good = account::verify_notice_answer(&key, &made, &other, &seen);
            (
                good.is_ok(),
                (&host, account, ids) == (&other, theirs, seen),
            )
        }
        _ => {
            // A device that agreed to one account, in a step of another's. The
            // bot's has its one device.
            let lent = |n: &[u8]| &people()[SPARE + n.len() % 2].device;
            let (agreed, added) = (lent(rest), lent(last));
            let listed = others.chain().device(&added.public()).is_some();
            if others.chain().is_bot() || listed {
                return;
            }
            let add = pb::AddDevice {
                consent: consent(&account, agreed),
                ..people::adding(&added.public(), DeviceKind::App)
            };
            let step = AccountStep {
                add: vec![add],
                ..others.next_step(&others.device)
            };
            let step = people::step(&step.encode_to_vec(), Some(others.chain()));
            let after = others.chain().apply(&step.expect("its keys are known"));
            (
                after.is_ok(),
                (account, agreed.public()) == (theirs, added.public()),
            )
        }
    };
    assert_eq!(good, same, "a proof serves for something else");
    if good {
        reached("proof");
    }
}
