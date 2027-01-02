//! What reaches an inbox, a moderator, a bot, and the tokens that pay for
//! sealed requests.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use moose_crypto::keys::{PublicKey, Purpose};
use moose_crypto::tokens::{Blinded, Class, Token, TokenKey, info};
use moose_e2ee::bot_commands::{self, CommandSecret};
use moose_e2ee::report::{self, Listed};
use moose_identity::account::{self, RecoveryOrder};
use moose_identity::address::Host;
use moose_identity::inbox::open_item;
use moose_log::automod;
use moose_log::community::open_card;
use moose_log::placement::{self, Load, Measurement, Placement};
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};
use sha2::{Digest, Sha256};

use crate::group::CHANNEL;
use crate::messages;
use crate::patch::patched;
use crate::people::{self, PEOPLE, Person, people};
use crate::reach::{reached, read};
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
/// The two sides of a proof ([`proof`]).
pub const PROOF: u8 = 10;
pub const MEASURED: u8 = 11;
pub const KINDS: u8 = 12;

pub fn items(data: &[u8]) {
    static KEY: OnceLock<TokenKey> = OnceLock::new();
    let key = KEY.get_or_init(TokenKey::generate);
    let mut rules = vec![];
    for (tag, bytes) in Records(data).take(6) {
        let who = &people()[usize::from(tag / KINDS) % PEOPLE];
        match tag % KINDS {
            INBOX => {
                let _ = read("inbox item", open_item(&signed_item(bytes)));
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
                };
                people::card(&mut card);
                let _ = read("card", open_card(&card));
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
            MEASURED => placed(bytes),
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

/// An inbox item, signed by the identity its document names.
pub fn signed_item(bytes: &[u8]) -> Signed {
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
    signed
}

/// A report's body about `author`'s message, sealed to a moderator's key:
/// `place` is the channel, the message and its epoch.
pub fn reported(author: &Person, place: (u64, u64, u64), to: &[u8; 32], bytes: &[u8]) -> Vec<u8> {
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
    boxed(b"moose.v1 report", to, &bytes)
}

fn report(bytes: &[u8]) {
    let author = &people()[0];
    let moderator = &people()[2].device;
    let (_, to) = report::verify_report_key(&report::report_key(moderator)).expect("its own key");
    let sealed = reported(author, (CHANNEL, 5, 1), &to, bytes);
    if let Ok(body) = report::open(moderator, &sealed) {
        reached("report opened");
        let device = author.device.public();
        let listed = Listed {
            channel: body.channel,
            message: body.message,
            sender_device: device.as_bytes(),
            epoch: 1,
        };
        if let Ok(checked) = report::verify(&body, &listed) {
            assert_eq!((checked.channel, checked.device), (body.channel, device));
            reached("report verified");
        }
    }
}

/// What a proof is signed over and what it is checked against, both from the
/// input: it holds for the same server, name, time or subject and no other.
fn proof(choice: u8, bytes: &[u8]) {
    let mut parts = bytes.split(|b| *b == 0xff);
    let mut part = || parts.next().unwrap_or_default();
    let mut side = || {
        let host = Host::parse(&String::from_utf8_lossy(part()));
        (host, part(), part())
    };
    let ((Ok(host), name, rest), (Ok(other), others, last)) = (side(), side()) else {
        return;
    };
    let me = &people()[0];
    let hash = |token: &[u8]| Sha256::digest(token).to_vec();
    let (good, same) = match choice % 3 {
        0 => {
            let time = |b: &[u8]| b.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
            let [(name, at), (others, then)] =
                [(name, rest), (others, last)].map(|(n, t)| (String::from_utf8_lossy(n), time(t)));
            // Neither a name nor a host holds a NUL (account.rs).
            if name.contains('\0') || others.contains('\0') {
                return;
            }
            let made = account::sign_move_proof(&me.key, &host, &name, at);
            let key = me.key.public();
            let good = account::verify_move_proof(&key, &made, &other, &others, then);
            (good, (&host, name, at) == (&other, others, then))
        }
        1 => {
            let made = account::sign_session_proof(&me.device, &host, name);
            let key = me.device.public();
            let good = account::verify_session_proof(&key, &made, &other, &hash(others));
            (good, (&host, name) == (&other, others))
        }
        _ => {
            let (device, key) = (me.device.public(), me.key.public());
            let challenge = [6; 32];
            let digests = [rest, last].map(|s| <[u8; 32]>::from(Sha256::digest(s)));
            let orders = |subject, digest| match rest.len() % 6 {
                0 => RecoveryOrder::Erase(&device),
                1 => RecoveryOrder::SignIn(&challenge),
                2 => RecoveryOrder::Password(subject),
                3 => RecoveryOrder::Delete(&key),
                4 => RecoveryOrder::Helpers(digest),
                _ => RecoveryOrder::DropHelpers(digest),
            };
            let recovery = me.recovery.signing_key();
            let made = orders(rest, &digests[0]).sign(&recovery, &host, name);
            let good =
                orders(last, &digests[1]).verify(&recovery.public(), &made, &other, &hash(others));
            let same = !matches!(rest.len() % 6, 2 | 4 | 5) || rest == last;
            (good, same && (&host, name) == (&other, others))
        }
    };
    assert_eq!(good.is_ok(), same, "a proof serves for something else");
    let _ = read("proof", good);
}

/// Measurements members shared, for a hub and where it may move.
fn placed(bytes: &[u8]) {
    let Ok(all) = pb::ClientState::decode(bytes) else {
        return;
    };
    let mut measurements = vec![];
    for kept in all.measurements.into_iter().take(200) {
        if let (Ok(device), Some(m)) = (PublicKey::from_bytes(&kept.device), kept.measurements) {
            let round_trips = m.round_trips.iter();
            measurements.push(Measurement {
                device,
                at: m.at,
                round_trips: round_trips
                    .filter_map(|r| Some((Host::parse(&r.domain).ok()?, r.ms)))
                    .collect(),
                weight: m.activity_weight,
            });
        }
    }
    let now = measurements.iter().map(|m| m.at).max().unwrap_or(0);
    let [hub, other] = ["home.example", "other.example"].map(|h| Host::parse(h).expect("a host"));
    let placement = Placement {
        hub: &hub,
        candidates: &[hub.clone(), other.clone()],
        measurements: &measurements,
        last_moved_at: None,
    };
    let load = Load {
        at: now,
        cpu_spare_pct: 50,
    };
    if let Some(to) = placement.choose(&[(other.clone(), load)].into(), now) {
        assert_eq!(to, other, "it moves to where it is");
        reached("moves");
    }
    let signer = placement::signer(&measurements, now);
    assert!(signer.is_none_or(|who| measurements.iter().any(|m| m.device == who)));
}
