use moose_core::community::{first_device, invite_code_hash};
use moose_core::identity::{DocumentContent, RecoveryKey, sign_document, sign_rotation};
use moose_core::keys::SigningKey;
use moose_core::secrets::Secrets;
use moose_e2ee::encryption::{GroupMode, ReaderTracker};

use super::*;
use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::names::names_keys::Read;
use crate::out::Clock;
use crate::restoring::words::GONE;
use crate::session::Session;
use crate::signing::{first_certificate, sign_card};

fn people<const N: usize>() -> [SigningKey; N] {
    std::array::from_fn(|_| SigningKey::generate())
}

/// What `member` is called, as the page and the engine's own words have it.
fn shown(e: &crate::Engine, member: &PublicKey) -> String {
    e.called(member).unwrap_or_else(|| "nobody".into())
}

/// Whoever `key` is, as they sign it.
fn document(key: &SigningKey, name: &str, address: &str, version: u64) -> Signed {
    let content = DocumentContent {
        recovery: RecoveryKey::from_seed([7; 32]).public(),
        address: moose_core::address::Address::parse(address).unwrap(),
        display_name: name.into(),
        devices: vec![first_certificate(key)],
        revoked: vec![],
        version,
    };
    sign_document(key, &content)
}

fn joining(code: &[u8], document: Signed) -> Change {
    Change::Join(pb::Join {
        invite_code: code.to_vec(),
        identity_document: Some(document),
        ..Default::default()
    })
}

fn comes(r: &mut Read, key: &SigningKey, document: Signed) {
    let by = r.owner_key();
    let code = SigningKey::generate().public().to_vec();
    let invite = pb::CreateInvite {
        code_hash: invite_code_hash(&code).to_vec(),
        ..Default::default()
    };
    r.write(&by, Change::CreateInvite(invite), None);
    r.write(key, joining(&code, document), None);
}

fn updates(r: &mut Read, key: &SigningKey, document: Signed) {
    let update = pb::UpdateIdentity {
        document: Some(document),
    };
    r.write(key, Change::UpdateIdentity(update), None);
}

#[test]
fn everybody_is_called_the_same_wherever_they_are() {
    for name in ["Alice", ""] {
        let (mut r, [key, other]) = (Read::owned(), people());
        let id = key.public();
        let own = |version| document(&key, name, "al@a.example", version);
        let named = (!name.is_empty()).then(|| name.to_owned());
        let called = |r: &Read, nobody: &str| {
            assert_eq!(r.e.called(&id), named);
            let who = named.clone().unwrap_or_else(|| nobody.to_owned());
            assert_eq!(r.e.who(&id), who);
        };
        assert_eq!((r.e.called(&id), r.e.who(&id)), (None, GONE.to_owned()));
        // Only entries that the log lost knew them.
        let lost = r.signed(&key, joining(&[1; 32], own(1)), None);
        r.e.names_in_lost([&lost]);
        called(&r, GONE);
        comes(&mut r, &key, own(1));
        called(&r, "someone unnamed");
        r.write(&key, Change::Leave(pb::Leave {}), None);
        called(&r, GONE);
        assert_eq!(r.e.called(&other.public()), None);
    }
}

/// What they signed with the keys they had stays what those are called.
#[test]
fn a_change_of_keys_takes_the_name_along() {
    let (mut r, [key, fresh]) = (Read::owned(), people());
    comes(&mut r, &key, document(&key, "Ada", "ada@a.example", 1));
    let recovery = RecoveryKey::from_seed([7; 32]);
    let statement = sign_rotation(&recovery, key.public(), fresh.public(), 2);
    let rotation = Change::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(document(&fresh, "Ada L", "ada@a.example", 2)),
    });
    r.write(&fresh, rotation, None);
    assert!(r.log().members.contains_key(&fresh.public()));
    assert_eq!(shown(&r.e, &fresh.public()), "Ada L");
    assert_eq!(shown(&r.e, &key.public()), "Ada");
}

/// Entries that the log lost are checked by nobody else: whoever gives them could
/// else name anybody by a bot's card.
#[test]
fn only_a_card_that_a_bot_signed_names_it_in_what_the_log_lost() {
    let (r, [bot, other]) = (Read::owned(), people());
    let own = document(&bot, "News", "news@bot.invalid", 1);
    for (signs, name) in [(&other, "nobody"), (&bot, "Weather")] {
        let mut card = sign_card(&bot, own.clone());
        if signs.public() != bot.public() {
            card = first_device(signs).sign(moose_core::keys::Purpose::BotCard, card.body);
        }
        let add = Change::AddBot(pb::AddBot {
            card: Some(card),
            ..Default::default()
        });
        r.e.names_in_lost([&r.signed(&r.owner_key(), add, None)]);
        assert_eq!(shown(&r.e, &bot.public()), name);
    }
}

#[test]
fn the_name_and_nickname_the_log_last_gave_stay_with_whoever_left() {
    let (mut r, [key]) = (Read::owned(), people());
    let by = r.owner_key();
    let named = |name: &str, version| document(&key, name, "bo@a.example", version);
    comes(&mut r, &key, named("Bo", 1));
    let nickname = Change::SetNickname(pb::SetNickname {
        member: key.public().to_vec(),
        nickname: "Captain".into(),
        ..Default::default()
    });
    r.write(&by, nickname, None);
    let said = |r: &Read| {
        let last = r.e.last_said(&key.public()).unwrap();
        (shown(&r.e, &key.public()), last.nickname, last.address)
    };
    let all = |name: &str, nickname: &str| (name.into(), nickname.into(), "bo@a.example".into());
    assert_eq!(said(&r), all("Bo", "Captain"));
    updates(&mut r, &key, named("Bob", 2));
    r.write(&key, Change::Leave(pb::Leave {}), None);
    assert_eq!(said(&r), all("Bob", "Captain"));
    comes(&mut r, &key, named("Bob", 3));
    r.write(&key, Change::Leave(pb::Leave {}), None);
    assert_eq!(said(&r), all("Bob", ""));
    // Another log took the place of that one.
    r.e.log_mut().truncate(2);
    assert!(r.e.last_said(&key.public()).is_none());
}

/// Without an engine: a member is called what the log says they are, also by a
/// record that no longer has them; one it never knew has no name.
#[test]
fn what_a_member_is_called_takes_only_the_log_and_who_is_here() {
    let built = moose_core::community::benchmark_log(3, 10).unwrap();
    let names = Names::default();
    let replay = Replay {
        log: built.log.clone(),
        community: Some(built.state.clone()),
        tracker: ReaderTracker::with_history(),
        log_moved: false,
    };
    let layout = Layout::new(GroupMode::PerChannel);
    let session = Session::default();
    let document = Signed::default();
    let secrets = Secrets::first(built.newcomer.to_seed());
    let around = Around {
        secrets: &secrets,
        document: &document,
        session: &session,
        seen: Seen {
            layout: &layout,
            replay: &replay,
            me: built.newcomer.public(),
            device: built.newcomer.public(),
            now: 0,
        },
        clock: Clock::default(),
    };
    let owner = built.owner.public();
    let here = &built.state.members[&owner];
    let name = here.identity.document().display_name.clone();
    assert_eq!(names.called(&around, &owner), Some(name.clone()));
    // By nobody's record of who is here, what the log last said.
    assert_eq!(names.called_in(&around, None, &owner), Some(name));
    let stranger = SigningKey::generate().public();
    assert_eq!(names.called(&around, &stranger), None);
}
