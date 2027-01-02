//! What a hostile server, and a hostile member, may try against members'
//! statuses, names keys and texts sent without a sender: each against the
//! app of someone who joined for real, then handed what the attacker made.
//! What the honest server refuses by itself is in statuses.rs and
//! delivery.rs.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

#[path = "common/app.rs"]
mod app;
mod common;

use std::time::Duration;

use app::*;
use common::*;
use moose_client::{Engine, Event, Question, Signing};
use moose_core::names::{self, Field, NamesKey, NamesKeys};
use moose_core::secrets::Secrets;
use moose_core::status::{self, Status};
use moose_core::tokens::{self, Class, TokenKey};

fn frame(frame: Frame) -> Vec<u8> {
    let frame = pb::ServerFrame {
        frame: Some(frame),
        space: 0,
    };
    frame.encode_to_vec()
}

// -- Statuses ---------------------------------------------------------------

/// Tells `app` that `member`'s status is now `sealed`, as its server would.
fn told_status(app: &mut App, member: &Person, sealed: &[u8]) {
    let row = pb::StatusRow {
        member: member.id().to_vec(),
        tag: vec![sealed[40]; 8],
        sealed: sealed.to_vec(),
    };
    let event = pb::event::Event::StatusChanged(pb::StatusChanged { row: Some(row) });
    let event = pb::Event::from(event);
    let now = app.clock();
    let frame = frame(Frame::Event(event));
    app.engine.receive(&frame, now).unwrap();
}

fn said(changed_at: u64, text: &str) -> Status {
    Status {
        changed_at,
        text: text.into(),
        own_text: true,
        ..Status::default()
    }
}

fn shows(app: &App, member: &Person) -> Option<String> {
    app.engine.status_of(&member.id()).map(|s| s.text)
}

/// The server holds every status anyone set, and Mallory the names key: the
/// two together make no member say what they don't.
#[tokio::test]
async fn nobody_is_shown_a_status_its_member_does_not_have_there() {
    let (server, owner, mut owner_app, general) = set_up(|_| ()).await;
    let (bob, mallory, alice) = (Person::new(), Person::new(), Person::new());
    let mut bob_app = App::joining(&server, &bob).await;
    let mut mallory_app = App::joining(&server, &mallory).await;
    let mut app = App::joining(&server, &alice).await;
    app.engine.use_statuses();
    let everyone = [&mut owner_app, &mut bob_app, &mut mallory_app, &mut app];
    run("all joined", everyone, |a| {
        a.iter()
            .all(|a| a.engine.community().map_or(0, |c| c.members.len()) == 4)
    })
    .await;
    // The names key comes with a message.
    let others = [&mut bob_app, &mut mallory_app, &mut app];
    say(&mut owner_app, general, "hello", others).await;
    let log = app.engine.community().unwrap().clone();
    let key = mallory_app.engine.newest_names_key_held().unwrap();
    let by = |who: &Person, status: &Status| status::seal(&log, &key, &who.device, status).unwrap();

    let first = by(&bob, &said(1_000, "at lunch"));
    let second = by(&bob, &said(2_000, "back"));
    told_status(&mut app, &bob, &first);
    assert_eq!(shows(&app, &bob).as_deref(), Some("at lunch"));
    told_status(&mut app, &bob, &second);
    assert_eq!(shows(&app, &bob).as_deref(), Some("back"));

    // One he had before, his given as another's, one Mallory signed for
    // him, one he set in another community, and one changed on the way.
    told_status(&mut app, &bob, &first);
    assert_eq!(shows(&app, &bob), None);
    told_status(&mut app, &owner, &second);
    assert_eq!(shows(&app, &owner), None);
    told_status(&mut app, &bob, &by(&mallory, &said(3_000, "I quit")));
    assert_eq!(shows(&app, &bob), None);
    let mut elsewhere = log.clone();
    elsewhere.root_hash[0] ^= 1;
    let there = status::seal(&elsewhere, &key, &bob.device, &said(3_000, "on holiday"));
    told_status(&mut app, &bob, &there.unwrap());
    assert_eq!(shows(&app, &bob), None);
    let mut changed = second.clone();
    *changed.last_mut().unwrap() ^= 1;
    told_status(&mut app, &bob, &changed);
    assert_eq!(shows(&app, &bob), None);

    // None of it keeps his own from being shown.
    told_status(&mut app, &bob, &second);
    assert_eq!(shows(&app, &bob).as_deref(), Some("back"));

    // Nor does an earlier one count once the app was closed and opened.
    let engine = Engine::restore(&app.engine.snapshot(), DOMAIN).unwrap();
    let mut app = App::connect(&server, engine, 0).await;
    app.engine.use_statuses();
    told_status(&mut app, &bob, &first);
    assert_eq!(shows(&app, &bob), None);
    told_status(&mut app, &bob, &second);
    assert_eq!(shows(&app, &bob).as_deref(), Some("back"));
}

// -- Names keys -------------------------------------------------------------

/// A member can name a key and link what they like as an older one. Whoever
/// holds the right keys keeps them, and nobody takes a wrong one.
#[tokio::test]
async fn a_member_passes_no_wrong_key_off_as_one_the_log_names() {
    let (server, _owner, mut owner_app, general) = set_up(|_| ()).await;
    let mallory = Person::new();
    let mut app = App::joining(&server, &mallory).await;
    say(&mut owner_app, general, "hello", [&mut app]).await;
    let log = app.engine.community().unwrap();
    let first = app.engine.newest_names_key_held().unwrap();
    let wrong: NamesKey = [7; 32];

    // The step says it links the first key, and seals another.
    let (theirs, id) = names::new_key(mallory.secrets.newest());
    let step = pb::NamesKeyStep {
        key_id: id.to_vec(),
        older: vec![pb::OlderKey {
            key_id: log.names_key_id.unwrap().to_vec(),
            sealed: names::seal(&theirs, Field::OlderKey, &wrong),
        }],
    };
    let nickname = Change::SetNickname(pb::SetNickname {
        member: mallory.id().to_vec(),
        nickname: "Mal".into(),
        ..Default::default()
    });
    let entry = moose_core::community::sign_entry_with(
        mallory.signer(),
        log.head_sequence + 1,
        Some(log.head_hash),
        now(),
        nickname,
        Some(step),
    );
    let mut log = log.clone();
    log.apply(&entry).unwrap();
    assert_eq!(log.names_key_newest, Some(id), "the step counts");

    let read = NamesKeys::of(&log, [theirs]);
    assert!(read.holds(&theirs));
    assert!(!read.holds(&wrong) && read.get(&log.names_key_id.unwrap()).is_none());
    let mut both = NamesKeys::of(&log, [first]);
    assert!(both.learn(&log, theirs) && !both.learn(&log, wrong));
    assert_eq!(both.get(&log.names_key_id.unwrap()), Some(first));

    // Told as the newest in a message, a key the log doesn't name is no key.
    app.engine.offer_names_key(wrong);
    assert_eq!(app.engine.newest_names_key_held(), Some(first));
    assert!(!app.engine.names_keys().holds(&wrong));
}

/// The page of an invite is given the sealed name and the way to it by the
/// server, which holds no key: it can show no name of its own making.
#[test]
fn a_server_shows_no_name_of_its_own_on_an_invites_page() {
    let ((linked, id), (own, own_id)) = (
        names::new_key(Secrets::generate().newest()),
        names::new_key(Secrets::generate().newest()),
    );
    let (name, field) = ("Trust me", Field::CommunityName);
    let real = names::seal(&linked, field, b"Friends");
    assert_eq!(
        names::open_name(&linked, &real, &[]).as_deref(),
        Some("Friends")
    );
    let forged = names::seal(&own, field, name.as_bytes());
    let step = |key_id: &names::KeyId, under: &NamesKey| pb::NamesKeyStep {
        key_id: key_id.to_vec(),
        older: vec![pb::OlderKey {
            key_id: own_id.to_vec(),
            sealed: names::seal(under, Field::OlderKey, &own),
        }],
    };
    // Its check made that of the key in the link, or with steps to its key.
    let mut same_check = forged.clone();
    same_check[..8].copy_from_slice(&names::check(&linked));
    assert_eq!(names::open_name(&linked, &same_check, &[]), None);
    for steps in [
        vec![],
        vec![step(&id, &own)],
        vec![step(&own_id, &own)],
        vec![step(&own_id, &own); 10_000],
    ] {
        assert_eq!(names::open_name(&linked, &forged, &steps), None);
    }
    // Another field's value, sealed by a member, is no name either.
    let nickname = names::seal(&linked, Field::Nickname, name.as_bytes());
    assert_eq!(names::open_name(&linked, &nickname, &[]), None);
}

// -- Texts without a sender ---------------------------------------------------

/// How a server answers a member's request for tokens.
struct Issuer {
    key: TokenKey,
    /// The key it says that is.
    says: [u8; 32],
    rights: u64,
    /// How many hours ago it makes them out for.
    hours_ago: u64,
}

impl Issuer {
    fn answer(&self, request: &Request) -> Option<Reply> {
        let Request::GetSendTokens(asked) = request else {
            return None;
        };
        let period = tokens::period(now()) - self.hours_ago;
        let batches = asked.batches.iter().map(|b| {
            let class = Class::from_u32(b.class).unwrap();
            let info = tokens::info(0, class, b.channel, (self.rights, 1), period);
            let issued = self.key.issue(&info, &b.blinded).unwrap();
            pb::IssuedTokens {
                evaluated: issued.evaluated,
                proof: issued.proof,
                ..Default::default()
            }
        });
        Some(Reply::SendTokens(pb::SendTokens {
            key: self.says.to_vec(),
            rights: self.rights,
            ended: 1,
            period,
            batches: batches.collect(),
            places: vec![],
        }))
    }
}

/// Has `app` say `body` where `issuer` answers its request for tokens, and
/// gives back whether the text goes with no sender, or else waits for whoever
/// wrote it to say that it goes with their name.
async fn goes_sealed(app: &mut App, channel: u64, body: &str, issuer: Issuer) -> bool {
    app.instead = Some(Box::new(move |request| issuer.answer(request)));
    app.sent.clear();
    app.engine.set_sealed_sending(true);
    app.say(channel, body);
    let text = |app: &App| {
        app.sent.iter().find_map(|r| match r {
            Request::SendMessage(m) => Some(m.payment.is_some()),
            _ => None,
        })
    };
    let asked = |app: &App| {
        let asks = |r: &Request| matches!(r, Request::GetSendTokens(_));
        app.sent.iter().any(asks)
    };
    run("it asks for tokens", [&mut *app], |[a]| asked(a)).await;
    run_for(Duration::from_millis(300), [&mut *app]).await;
    if text(app).is_none() {
        // What mostly ends within seconds is waited for.
        app.ahead_ms += 30_000;
    }
    let asks = |app: &App| app.engine.asks_to_sign(channel) == Some(Question::Asks);
    run("the text goes or asks", [&mut *app], |[a]| {
        text(a).is_some() || asks(a)
    })
    .await;
    text(app).unwrap_or(false)
}

/// A server that gives one member tokens it would know again gets no text for
/// them: whoever wrote it is asked whether it goes with their name.
#[tokio::test]
async fn tokens_made_to_know_their_member_again_are_never_spent() {
    let (server, _owner, mut owner_app, general) = set_up(|_| ()).await;
    let people = [(); 4].map(|()| Person::new());
    let mut apps = Vec::new();
    for person in &people {
        apps.push(App::joining(&server, person).await);
    }
    let [honest, proof, rights, hour] = &mut apps[..] else {
        unreachable!()
    };
    say(
        &mut owner_app,
        general,
        "hello",
        [&mut *honest, &mut *proof, &mut *rights, &mut *hour],
    )
    .await;
    let log_rights = owner_app.engine.community().unwrap().rights;
    let everyones = TokenKey::generate();
    let secret = everyones.secret();
    let everyone = || TokenKey::from_secret(&secret).unwrap();
    let issuer = |key, rights| Issuer {
        key,
        says: everyones.public(),
        rights,
        hours_ago: 0,
    };
    let fair = issuer(everyone(), log_rights);
    assert!(goes_sealed(honest, general, "one", fair).await);
    // Made with a key of its own for one member.
    let marking = issuer(TokenKey::generate(), log_rights);
    assert!(!goes_sealed(proof, general, "two", marking).await);
    // Made out for rights that only one member is told of.
    let ahead = issuer(everyone(), log_rights + 1);
    assert!(!goes_sealed(rights, general, "three", ahead).await);
    // Made out for the hour before, where everyone else has this one's.
    let before = Issuer {
        hours_ago: 1,
        ..issuer(everyone(), log_rights)
    };
    assert!(!goes_sealed(hour, general, "four", before).await);
}

/// A server that leaves a member's requests for tokens unanswered holds
/// neither their texts nor their deletions back without a word: they are asked
/// whether those go with their name.
#[tokio::test]
async fn nobody_waits_for_tokens_that_never_come() {
    let (server, _owner, mut owner_app, general) = set_up(|_| ()).await;
    // Texts and deletions: asking for a names key says nothing of either.
    let sealed = |app: &App| {
        let texts = app.sent.iter().filter_map(|r| match r {
            Request::SendMessage(m) if !m.control => Some(m.payment.is_some()),
            _ => None,
        });
        texts.collect::<Vec<_>>()
    };
    let mut app = App::joining(&server, &Person::new()).await;
    say(&mut owner_app, general, "hello", [&mut app]).await;
    app.engine.set_sealed_sending(true);
    say(&mut app, general, "one", [&mut owner_app]).await;
    assert_eq!(sealed(&app).last(), Some(&true));
    let one = app.events.iter().find_map(|e| match e {
        Event::Message(m) if m.text == "one" => Some((m.id, m.reference)),
        _ => None,
    });

    // Started anew, it holds no tokens, whenever it asked for some before.
    let engine = Engine::restore(&app.engine.snapshot(), DOMAIN).unwrap();
    let mut app = App::connect(&server, engine, 0).await;
    say(&mut owner_app, general, "hello again", [&mut app]).await;
    app.unanswered = |r| matches!(r, Request::GetSendTokens(_));
    app.engine.set_sealed_sending(true);
    app.sent.clear();
    app.say(general, "two");
    // Its time for them runs from when it asks, which it may do only after
    // looking for changes of the group.
    run("it asks for tokens", [&mut app], |[app]| {
        app.sent
            .iter()
            .any(|r| matches!(r, Request::GetSendTokens(_)))
    })
    .await;
    run_for(Duration::from_millis(300), [&mut app]).await;
    assert!(sealed(&app).is_empty(), "it waits for tokens");
    app.ahead_ms += 30_000;
    let asks = |a: &App| a.engine.asks_to_sign(general) == Some(Question::Asks);
    run("it asks", [&mut app], |[app]| asks(app)).await;
    assert!(sealed(&app).is_empty(), "nothing went before they said so");
    app.engine.send_signed(general, app.clock());
    run("it goes", [&mut app], |[app]| !sealed(app).is_empty()).await;
    assert_eq!(sealed(&app), [false], "without a token");
    run("the text read", [&mut owner_app, &mut app], |[owner, _]| {
        owner.heard("two")
    })
    .await;

    let now = app.clock();
    app.engine
        .delete_message(general, &[one.unwrap()], None, Signing::Never, now);
    run("it asks", [&mut app], |[app]| asks(app)).await;
    assert!(app.clock() < now + 25_000, "without waiting again");
    assert_eq!(sealed(&app), [false], "and nothing was sent");
}

/// Where a member's clock and the server's are in different hours, no tokens can
/// be had, and their texts go out as soon as they say so.
#[tokio::test]
async fn a_text_goes_out_whatever_the_time_is_on_its_members_device() {
    let (server, _owner, mut owner_app, general) = set_up(|_| ()).await;
    let alice = Person::new();
    let mut app = App::joining(&server, &alice).await;
    say(&mut owner_app, general, "hello", [&mut app]).await;
    for (n, hours) in [1, -1, 5, -5].into_iter().enumerate() {
        let engine = Engine::restore(&app.engine.snapshot(), DOMAIN).unwrap();
        app = App::connect(&server, engine, hours * 3_600_000).await;
        app.engine.set_sealed_sending(true);
        let text = format!("from {hours} hours away");
        app.say(general, &text);
        run_for(Duration::from_millis(300), [&mut app]).await;
        app.ahead_ms += 30_000;
        let asks = |a: &App| a.engine.asks_to_sign(general).is_some();
        run("it asks", [&mut app], |[app]| asks(app)).await;
        app.engine.send_signed(general, app.clock());
        run("the text read", [&mut owner_app, &mut app], |[owner, _]| {
            owner.heard(&text)
        })
        .await;
        assert!(app.sent.len() < 100, "try {n}: {} requests", app.sent.len());
    }
}
