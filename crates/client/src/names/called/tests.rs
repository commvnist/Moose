use moose_core::community::invite_code_hash;
use moose_core::keys::SigningKey;
use moose_core::testing::Person;
use moose_e2ee::encryption::{GroupMode, ReaderTracker};

use super::*;
use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::names::names_keys::Read;
use crate::out::Clock;
use crate::restoring::words::GONE;
use crate::session::Session;
use crate::signing::{sign_card, steps_for};

/// What `member` is called, as the page and the engine's own words have it.
fn shown(e: &crate::Engine, member: &PublicKey) -> String {
    e.called(member).unwrap_or_else(|| "nobody".into())
}

fn joining(code: &[u8], who: &Person) -> Change {
    Change::Join(pb::Join {
        invite_code: code.to_vec(),
        steps: who.state.signed(),
        ..Default::default()
    })
}

fn comes(r: &mut Read, who: &Person) {
    let by = r.owner_key();
    let code = SigningKey::generate().public().to_vec();
    let invite = pb::CreateInvite {
        code_hash: invite_code_hash(&code).to_vec(),
        ..Default::default()
    };
    r.write(&by, Change::CreateInvite(invite), None);
    r.write(who, joining(&code, who), None);
}

#[test]
fn everybody_is_called_the_same_wherever_they_are() {
    for name in ["Alice", ""] {
        let (mut r, key) = (Read::owned(), Person::named("al", name, 1));
        let id = key.id();
        let named = (!name.is_empty()).then(|| name.to_owned());
        let called = |r: &Read, nobody: &str| {
            assert_eq!(r.e.called(&id), named);
            let who = named.clone().unwrap_or_else(|| nobody.to_owned());
            assert_eq!(r.e.who(&id), who);
        };
        assert_eq!((r.e.called(&id), r.e.who(&id)), (None, GONE.to_owned()));
        // Only entries that the log lost knew them.
        let lost = r.signed(&key, joining(&[1; 32], &key), None);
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
fn the_name_and_nickname_the_log_last_gave_stay_with_whoever_left() {
    let (mut r, mut key) = (Read::owned(), Person::named("bo", "Bo", 1));
    let by = r.owner_key();
    let id = key.id();
    comes(&mut r, &key);
    let nickname = Change::SetNickname(pb::SetNickname {
        member: id.to_vec(),
        nickname: "Captain".into(),
        ..Default::default()
    });
    r.write(&by, nickname, None);
    let said = |r: &Read| {
        let last = r.e.last_said(&id).unwrap();
        (shown(&r.e, &id), last.nickname, last.login_name)
    };
    let all = |name: &str, nickname: &str| (name.into(), nickname.into(), "bo".into());
    assert_eq!(said(&r), all("Bo", "Captain"));
    key.rename("Bob");
    let renamed = steps_for(r.log(), &key);
    r.write(&key, renamed, None);
    r.write(&key, Change::Leave(pb::Leave {}), None);
    assert_eq!(said(&r), all("Bob", "Captain"));
    comes(&mut r, &key);
    r.write(&key, Change::Leave(pb::Leave {}), None);
    assert_eq!(said(&r), all("Bob", ""));
    // Another log took the place of that one.
    r.e.log_mut().truncate(2);
    assert!(r.e.last_said(&id).is_none());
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
    let around = Around {
        secrets: &built.newcomer.secrets,
        account: &built.newcomer.state,
        session: &session,
        seen: Seen {
            layout: &layout,
            replay: &replay,
            me: built.newcomer.id(),
            device: built.newcomer.device.public(),
            now: 0,
        },
        clock: Clock::default(),
    };
    let owner = built.owner.id();
    let here = &built.state.members[&owner];
    let name = here.account.known().unwrap().display_name().to_owned();
    assert_eq!(names.called(&around, &owner), Some(name.clone()));
    // By nobody's record of who is here, what the log last said.
    assert_eq!(names.called_in(&around, None, &owner), Some(name));
    let stranger = SigningKey::generate().public();
    assert_eq!(names.called(&around, &stranger), None);
}
