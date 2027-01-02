use moose_core::community::invite_code_hash;
use moose_core::keys::SigningKey;
use moose_core::names::NamesKeys;
use moose_core::testing::Person;

use super::*;
use crate::names::names_keys::Read;
use crate::names::place::Place;
use crate::restoring::words::GONE;
use crate::signing::sign_card;

/// What `member` is called, as the page and the engine's own words have it.
fn shown(e: &crate::Engine, member: &PublicKey) -> String {
    e.called(member).unwrap_or_else(|| "nobody".into())
}

fn comes(r: &mut Read, who: &Person) {
    let by = r.owner_key();
    let code = SigningKey::generate().public().to_vec();
    let invite = pb::CreateInvite {
        code_hash: invite_code_hash(&code).to_vec(),
        ..Default::default()
    };
    r.write(&by, Change::CreateInvite(invite), None);
    let join = r.join_of(who, &code);
    r.write(who, join, None);
}

#[test]
fn everybody_is_called_the_same_wherever_they_are() {
    for name in ["Alice", ""] {
        let (mut r, key) = (Read::owned(), Person::named(name));
        let id = key.id();
        let named = (!name.is_empty()).then(|| name.to_owned());
        let called = |r: &Read, nobody: &str| {
            assert_eq!(r.e.called(&id), named);
            let who = named.clone().unwrap_or_else(|| nobody.to_owned());
            assert_eq!(r.e.who(&id), who);
        };
        assert_eq!((r.e.called(&id), r.e.who(&id)), (None, GONE.to_owned()));
        // Only entries that the log lost knew them.
        let lost = r.signed(&key, r.join_of(&key, &[1; 32]), None);
        r.e.names_in_lost([&lost]);
        called(&r, GONE);
        comes(&mut r, &key);
        called(&r, "someone unnamed");
        r.write(&key, Change::Leave(pb::Leave {}), None);
        called(&r, GONE);
        assert_eq!(r.e.called(&Person::new().id()), None);
    }
}

/// Entries that the log lost are checked by nobody else: whoever gives them could
/// else name anybody by a bot's card.
#[test]
fn only_a_card_that_a_bot_signed_names_it_in_what_the_log_lost() {
    let (r, bot, other) = (Read::owned(), Person::bot(1), Person::new());
    for (signs, name) in [(&other, "nobody"), (&bot, "Weather")] {
        let card = sign_card(&bot);
        let card = (signs.device).sign(moose_core::keys::Purpose::BotCard, card.body);
        let add = Change::AddBot(pb::AddBot {
            card: Some(card),
            ..Default::default()
        });
        r.e.names_in_lost([&r.signed(&r.owner_key(), add, None)]);
        assert_eq!(shown(&r.e, &bot.id()), name);
    }
}

#[test]
fn the_name_the_log_last_gave_stays_with_whoever_left() {
    let (mut r, key) = (Read::owned(), Person::named("Bo"));
    let by = r.owner_key();
    let id = key.id();
    comes(&mut r, &key);
    assert_eq!(shown(&r.e, &id), "Bo");
    let mut named = Change::SetNickname(pb::SetNickname {
        member: id.to_vec(),
        nickname: "Captain".into(),
        ..Default::default()
    });
    names::seal_change(&mut named, &r.first, true);
    r.write(&by, named, None);
    assert_eq!(shown(&r.e, &id), "Captain");
    r.write(&key, Change::Leave(pb::Leave {}), None);
    assert_eq!(shown(&r.e, &id), "Captain");
    comes(&mut r, &key);
    r.write(&key, Change::Leave(pb::Leave {}), None);
    assert_eq!(shown(&r.e, &id), "Bo", "as they came the last time");
    // Another log took the place of that one.
    r.e.log_mut().truncate(2);
    assert_eq!(shown(&r.e, &id), "nobody");
}

/// Nobody else can say what somebody is called who joined by a link without
/// the key, nor can this device where it holds none.
#[test]
fn a_name_that_no_held_key_opens_is_no_name() {
    let (mut r, mut key) = (Read::owned(), Person::named("Bo"));
    let first = std::mem::replace(&mut r.first, [7; 32]);
    comes(&mut r, &key);
    assert_eq!(r.e.called(&key.id()), None);
    r.first = first;
    key.name = "Bob".into();
    let code = SigningKey::generate().public().to_vec();
    let join = r.join_of(&key, &code);
    r.write(&key, Change::Leave(pb::Leave {}), None);
    let invite = pb::CreateInvite {
        code_hash: invite_code_hash(&code).to_vec(),
        ..Default::default()
    };
    let by = r.owner_key();
    r.write(&by, Change::CreateInvite(invite), None);
    r.write(&key, join, None);
    assert_eq!(shown(&r.e, &key.id()), "Bob");
}

/// Without an engine: a member is called what the log says they are, also by a
/// record that no longer has them; one it never knew has no name.
#[test]
fn what_a_member_is_called_takes_only_the_log_and_who_is_here() {
    let place = Place::new();
    let mut names = Names::default();
    names.set_names_keys(NamesKeys::of(place.community(), [place.first]));
    let around = place.around(Place::clock().now_ms);
    let owner = place.owner.id();
    let name = place.owner.name.clone();
    assert_eq!(names.called(&around, &owner), Some(name.clone()));
    // By nobody's record of who is here, what the log last said.
    assert_eq!(names.called_in(&around, None, &owner), Some(name));
    let stranger = SigningKey::generate().public();
    assert_eq!(names.called(&around, &stranger), None);
}
