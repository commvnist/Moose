use moose_core::community::{invite_code_hash, sign_card};
use moose_core::identity::{DocumentContent, RecoveryKey, sign_document, sign_rotation};
use moose_core::keys::SigningKey;
use moose_core::secrets::Secrets;
use moose_e2ee::encryption::{GroupMode, ReaderTracker};

use super::*;
use crate::divergence::taken_over::GONE;
use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::names::behind::tests::{binds, people, reads, says_as, shown};
use crate::names::names_keys::Read;
use crate::out::Clock;
use crate::session::Session;

/// Whoever `key` is, as they sign it: any name goes, also under a member key.
fn document(key: &SigningKey, name: &str, address: &str, version: u64) -> Signed {
    let content = DocumentContent {
        recovery: RecoveryKey::from_seed([7; 32]).public(),
        address: moose_core::address::Address::parse(address).unwrap(),
        display_name: name.into(),
        devices: vec![],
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

/// Every way somebody can be known, wherever they are: the log's name counts for
/// an identity alone, and what they wrote for a member key alone.
#[test]
fn everybody_is_called_the_same_wherever_they_are_and_with_what_is_uncertain() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Is {
        Here,
        Left,
        /// Only a log that lost to this one knew them.
        Lost,
    }
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Known {
        Unbound,
        Bound,
        Doubted,
    }
    for is in [Is::Here, Is::Left, Is::Lost] {
        for member_key in [false, true] {
            for wrote in [false, true] {
                for known in [Known::Unbound, Known::Bound, Known::Doubted] {
                    let what = format!("{is:?}, member key {member_key}, wrote {wrote}, {known:?}");
                    let (mut r, [key, ada, eve]) = (Read::owned(), people());
                    let made = moose_core::member::address(&key.public()).to_string();
                    let address = if member_key { &made } else { "al@a.example" };
                    let own = document(&key, "Alice", address, 1);
                    match is {
                        Is::Lost if known == Known::Bound => continue,
                        Is::Lost => {
                            let lost = r.signed(&key, joining(&[1; 32], own), None);
                            r.e.names_in_lost([&lost]);
                        }
                        _ => comes(&mut r, &key, own),
                    }
                    if is != Is::Lost && known != Known::Unbound {
                        binds(&mut r, &key, &ada);
                    }
                    if wrote {
                        reads(&mut r.e, &key, &says_as("Ada", &ada, &key));
                    }
                    if known == Known::Doubted {
                        reads(&mut r.e, &key, &says_as("Eve", &eve, &key));
                    }
                    if is == Is::Left {
                        r.write(&key, Change::Leave(pb::Leave {}), None);
                    }
                    let mark = made[2..8].to_owned();
                    let (called, who) = match (member_key, wrote, known) {
                        (false, ..) => ("Alice".to_owned(), "Alice".to_owned()),
                        (true, true, Known::Bound) => ("Ada".into(), "Ada".into()),
                        (true, true, Known::Unbound) => {
                            let name = "Ada (not confirmed yet)";
                            (name.into(), name.into())
                        }
                        (true, true, Known::Doubted) if is != Is::Lost => {
                            let name = "Ada (may be someone else)";
                            (name.into(), name.into())
                        }
                        // The only one seen, and nothing binds the key.
                        (true, false, Known::Doubted) if is == Is::Lost => {
                            let name = "Eve (not confirmed yet)";
                            (name.into(), name.into())
                        }
                        (true, _, Known::Doubted) => (
                            "nobody (may be someone else)".into(),
                            format!("someone ({mark}, may be someone else)"),
                        ),
                        (true, false, _) if is == Is::Here => {
                            ("nobody".into(), format!("someone unnamed ({mark})"))
                        }
                        (true, false, _) => ("nobody".into(), GONE.into()),
                    };
                    let id = key.public();
                    assert_eq!(shown(&r.e, &id), called, "{what}");
                    assert_eq!(r.e.who(&id), who, "{what}");
                    assert_eq!(r.e.is_member_key(&id), member_key, "{what}");
                }
            }
        }
    }
}

#[test]
fn whoever_was_let_in_again_by_a_log_that_lost_is_named_as_they_are_to_be_invited() {
    let (mut r, [key]) = (Read::owned(), people());
    comes(&mut r, &key, document(&key, "Alice", "al@a.example", 1));
    r.write(&key, Change::Leave(pb::Leave {}), None);
    let c = r.log().clone();
    let said =
        r.e.stays_out(&c, &joining(&[1; 32], Signed::default()), &key.public());
    let said = said.unwrap();
    assert!(said.starts_with("Alice had been let in again"), "{said}");
}

/// Entries that lost are checked by nobody else: whoever carries them over could
/// else name anybody by a bot's card.
#[test]
fn only_a_card_that_a_bot_signed_names_it_where_a_log_lost() {
    let (r, [bot, other]) = (Read::owned(), people());
    let own = document(&bot, "News", "news@bot.invalid", 1);
    for (signs, name) in [(&other, "nobody"), (&bot, "Weather")] {
        let mut card = sign_card(&bot, own.clone(), "Weather", [0; 32], &[]);
        if signs.public() != bot.public() {
            card = signs.sign(moose_core::keys::Purpose::BotCard, card.body);
        }
        let add = Change::AddBot(pb::AddBot {
            card: Some(card),
            ..Default::default()
        });
        r.e.names_in_lost([&r.signed(&r.owner_key(), add, None)]);
        assert_eq!(shown(&r.e, &bot.public()), name);
    }
}

/// Whoever holds a member key could else make themselves an identity of any
/// name, about which nothing would be uncertain.
#[test]
fn a_member_key_stays_one_whatever_address_it_names_later() {
    let (mut r, [key, ada, eve]) = (Read::owned(), people());
    let made = moose_core::member::address(&key.public()).to_string();
    comes(&mut r, &key, document(&key, "", &made, 1));
    reads(&mut r.e, &key, &says_as("Ada", &ada, &key));
    reads(&mut r.e, &key, &says_as("Eve", &eve, &key));
    let doubted = "nobody (may be someone else)";
    let id = key.public();
    assert_eq!(shown(&r.e, &id), doubted);
    let posing = |version| document(&key, "Ada", "ada@a.example", version);
    let who = r.e.who(&id);
    updates(&mut r, &key, posing(2));
    assert_eq!(r.e.who(&id), who);
    assert_eq!(shown(&r.e, &id), doubted);
    r.write(&key, Change::Leave(pb::Leave {}), None);
    assert_eq!(shown(&r.e, &id), doubted);
    comes(&mut r, &key, posing(3));
    assert_eq!(shown(&r.e, &id), doubted);
    assert!(r.e.is_member_key(&id));

    // Nor by a change of keys, or by two; that ends the doubt alone. The name
    // read under the key before stands with that word beside it.
    let recovery = RecoveryKey::from_seed([7; 32]);
    let mut before = key;
    for (version, now) in [(4, "nobody"), (5, "Ada (keys changed)")] {
        let [fresh] = people();
        let rotation = Change::RotateIdentity(pb::RotateIdentity {
            statement: Some(sign_rotation(
                &recovery,
                before.public(),
                fresh.public(),
                version,
            )),
            new_document: Some(document(&fresh, "Ada", "ada@a.example", version)),
        });
        let lost = r.signed(&fresh, rotation.clone(), None);
        r.write(&fresh, rotation, None);
        let id = fresh.public();
        assert!(r.log().members.contains_key(&id));
        let is_so = |r: &Read, called: &str| {
            assert_eq!(shown(&r.e, &id), called);
            assert!(r.e.is_member_key(&id));
        };
        is_so(&r, now);
        assert_ne!(r.e.who(&id), "Ada");
        // The same where only a log that lost knew of the change.
        let log = r.e.log().to_vec();
        r.e.log_mut().pop();
        r.e.set_community(Some(Community::replay(r.e.log()).unwrap()));
        r.e.names_in_lost([&lost]);
        is_so(&r, "nobody");
        r.e.set_log(log);
        r.e.set_community(Some(Community::replay(r.e.log()).unwrap()));
        reads(&mut r.e, &fresh, &says_as("Ada", &ada, &fresh));
        assert_eq!(shown(&r.e, &id), "Ada (not confirmed yet)");
        before = fresh;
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
    let certain = Called {
        name: Some(name),
        unsure: None,
    };
    assert_eq!(names.called(&around, &owner), certain);
    // By nobody's record of who is here, what the log last said.
    assert_eq!(names.called_in(&around, None, &owner), certain);
    let stranger = SigningKey::generate().public();
    let none = Called {
        name: None,
        unsure: None,
    };
    assert_eq!(names.called(&around, &stranger), none);
}
