//! Names keys named after someone went, against a real server and the apps
//! of those who stay.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

#[path = "common/app.rs"]
mod app;
mod common;

use std::time::Duration;

use app::*;
use common::*;
use moose_client::{Engine, Event, Intent, Keys};
use moose_core::community::Community;
use moose_core::encryption::GroupMode;
use moose_core::names::{self, NamesKeys, PLACEHOLDER};
use moose_core::permissions::Permissions;

fn channel(name: &str) -> Change {
    Change::CreateChannel(pb::CreateChannel {
        name: name.into(),
        ..Default::default()
    })
}

fn ban(member: &Person, reason: &str) -> Change {
    Change::Ban(pb::Ban {
        member: member.id().to_vec(),
        reason: reason.into(),
        ..Default::default()
    })
}

/// Whether `app` shows a channel `name`.
fn shows(app: &App, name: &str) -> bool {
    app.engine
        .text_channels()
        .iter()
        .any(|(_, shown)| shown == name)
}

/// The log as `app` holds it, read with the keys `with` holds.
fn read_by(app: &App, with: &App) -> Community {
    let log = app.engine.community().unwrap();
    names::shown(log, &NamesKeys::of(log, with.engine.kept_names_keys()))
}

fn members(app: &App) -> usize {
    app.engine.community().map_or(0, |c| c.members.len())
}

/// Bob is banned; Carol was away and hears of the new key only from a page
/// of history, in a message that shows nothing.
#[tokio::test]
async fn names_written_after_a_ban_are_read_by_all_who_stay_and_not_by_who_went() {
    let (server, _owner, mut owner, general) = set_up(|_| ()).await;
    let (bob, carol) = (Person::new(), Person::new());
    let mut bob_app = App::joining(&server, &bob).await;
    let mut carol_app = App::joining(&server, &carol).await;
    let everyone = [&mut owner, &mut bob_app, &mut carol_app];
    run("all joined", everyone, |a| {
        a.iter().all(|a| members(a) == 3)
    })
    .await;
    say(&mut owner, general, "hello", [&mut bob_app, &mut carol_app]).await;

    let away = carol_app.engine.snapshot();
    drop(carol_app);
    let now = owner.clock();
    assert!(owner.engine.change(ban(&bob, "spam"), now));
    assert!(owner.engine.change(channel("plans"), now));
    run("the channel", [&mut owner, &mut bob_app], |[a, _]| {
        shows(a, "plans")
    })
    .await;
    // Both rode under one new key: the ban's own.
    assert_eq!(owner.engine.community().unwrap().names_steps.len(), 1);
    // Told in the group once Bob is out of it.
    let told = |app: &App| {
        let state = pb::ClientState::decode(app.engine.snapshot().as_slice()).unwrap();
        !state.names_key_told.is_empty()
    };
    run("the key told", [&mut owner, &mut bob_app], |[a, _]| told(a)).await;

    let engine = Engine::restore(&away, DOMAIN).unwrap();
    let mut carol_app = App::connect(&server, engine, 0).await;
    run("the name", [&mut carol_app], |[a]| shows(a, "plans")).await;
    let shown = carol_app.engine.shown_community().unwrap();
    assert_eq!(shown.bans[&bob.id()], "spam");
    // Bob, given the whole log and all his messages, reads neither.
    let read = read_by(&owner, &bob_app);
    assert_eq!(read.bans[&bob.id()], PLACEHOLDER);
    let names: Vec<_> = read.channels.values().map(|c| c.name.as_str()).collect();
    assert!(
        names.contains(&"general") && names.contains(&PLACEHOLDER) && !names.contains(&"plans"),
        "{names:?}"
    );

    // Whoever joins by a link of now reads every name at once.
    let key = owner.engine.newest_names_key_held().unwrap();
    let log = owner.engine.community().unwrap();
    let shown = names::shown(log, &NamesKeys::of(log, [key]));
    assert!(shown.channels.values().all(|c| c.name != PLACEHOLDER));
}

#[tokio::test]
async fn two_who_ban_two_at_once_name_two_keys_and_everyone_who_stays_reads_both() {
    let (server, owner, mut owner_app, general) = set_up(|_| ()).await;
    let people = [Person::new(), Person::new(), Person::new()];
    let [bob, dave, carol] = &people;
    let mut carol_app = App::joining(&server, carol).await;
    let mut bob_app = App::joining(&server, bob).await;
    let mut dave_app = App::joining(&server, dave).await;
    let everyone = [&mut owner_app, &mut carol_app, &mut bob_app, &mut dave_app];
    run("all joined", everyone, |a| {
        a.iter().all(|a| members(a) == 4)
    })
    .await;
    let mut admin = Client::login(&server, &owner).await.0;
    let role = Change::CreateRole(pb::CreateRole {
        name: "Keepers".into(),
        permissions: Permissions::BAN_MEMBERS.0,
        ..Default::default()
    });
    let entry = admin.entry(&owner.identity, role).await;
    let keepers = admin.submit(entry).await.unwrap().sequence;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: carol.id().to_vec(),
        roles: vec![keepers],
    });
    let entry = admin.entry(&owner.identity, given).await;
    let head = admin.submit(entry).await.unwrap().sequence;
    let staying = [&mut owner_app, &mut carol_app];
    run("the roles", staying, |a| a.iter().all(|a| a.head() == head)).await;
    say(&mut owner_app, general, "hello", [&mut carol_app]).await;

    // Each before hearing of the other's.
    let now = owner_app.clock();
    assert!(owner_app.engine.change(ban(bob, "spam"), now));
    assert!(carol_app.engine.change(ban(dave, "threats"), now));
    let reads = |app: &App| {
        let c = app.engine.shown_community().unwrap();
        let why = |p: &Person| c.bans.get(&p.id()).cloned().unwrap_or_default();
        why(bob) == "spam" && why(dave) == "threats"
    };
    let staying = [&mut owner_app, &mut carol_app];
    run("both reasons", staying, |a| a.iter().all(|a| reads(a))).await;
    let log = owner_app.engine.community().unwrap();
    assert_eq!(log.names_steps.len(), 2);

    // The next name joins what the two named apart, for whoever joins later.
    let now = owner_app.clock();
    assert!(owner_app.engine.change(channel("plans"), now));
    let staying = [&mut owner_app, &mut carol_app];
    run("the channel", staying, |a| {
        a.iter().all(|a| shows(a, "plans"))
    })
    .await;
    let log = carol_app.engine.community().unwrap();
    let key = carol_app.engine.names_key().unwrap();
    let shown = names::shown(log, &NamesKeys::of(log, [key]));
    assert_eq!(shown.bans[&bob.id()], "spam");
    assert_eq!(shown.bans[&dave.id()], "threats");
}

/// The device that made the key is lost before it could tell anyone.
#[tokio::test]
async fn another_device_of_whoever_named_a_key_reads_it_at_once_and_tells_the_others() {
    let (server, owner, mut laptop, general) = set_up(|_| ()).await;
    let bob = Person::new();
    let mut bob_app = App::joining(&server, &bob).await;
    let everyone = [&mut laptop, &mut bob_app];
    run("both joined", everyone, |a| {
        a.iter().all(|a| members(a) == 2)
    })
    .await;
    say(&mut laptop, general, "hello", [&mut bob_app]).await;
    // The same account's state, from before: its keys, not this one.
    let before = laptop.engine.snapshot();
    drop(laptop);

    let log = bob_app.engine.community().unwrap();
    let held = NamesKeys::of(log, bob_app.engine.kept_names_keys());
    let (key, step) = names::next_step(&owner.identity, log, &held);
    let mut change = channel("plans");
    names::seal_change(&mut change, &key, true);
    let entry = moose_core::community::sign_naming_entry(
        &owner.identity,
        log.head_sequence + 1,
        Some(log.head_hash),
        now(),
        change,
        Some(step),
    );
    let mut raw = Client::login(&server, &owner).await.0;
    let head = raw.submit(entry).await.unwrap().sequence;
    run("the entry", [&mut bob_app], |[a]| a.head() == head).await;
    run_for(Duration::from_secs(1), [&mut bob_app]).await;
    assert!(!shows(&bob_app, "plans"));

    let engine = Engine::restore(&before, DOMAIN).unwrap();
    let mut other = App::connect(&server, engine, 0).await;
    run("the owner's names", [&mut other], |[a]| shows(a, "plans")).await;
    let both = [&mut other, &mut bob_app];
    run("Bob's names", both, |[_, b]| shows(b, "plans")).await;
    let nickname = Change::SetNickname(pb::SetNickname {
        member: bob.id().to_vec(),
        nickname: "B".into(),
        ..Default::default()
    });
    let at = bob_app.clock();
    assert!(bob_app.engine.change(nickname, at));
}

/// As [`App::joining`], by a link that carries `key`.
async fn joining_with(server: &TestServer, person: &Person, key: names::NamesKey) -> App {
    let keys = keys_of(person, &person.device, person.document(1, vec![]));
    let invite_code = b"welcome".to_vec();
    let mut engine = Engine::new(keys, DOMAIN, Intent::Join { invite_code }).unwrap();
    engine.offer_names_key(key);
    App::connect(server, engine, 0).await
}

/// `person`, whose keys were changed on a new device that was handed nothing
/// of what the old one held.
async fn with_changed_keys(server: &TestServer, person: &Person) -> App {
    let (identity, device) = (SigningKey::generate(), SigningKey::generate());
    let certificate = issue_device_certificate(&identity, device.public(), "Laptop", 1);
    let (statement, document) = moose_core::identity::rotate_identity(
        &person.recovery,
        &person.document(1, vec![]),
        &identity,
        &certificate,
        now(),
    )
    .unwrap();
    let keys = Keys {
        identity,
        device,
        document,
        certificate,
    };
    let engine = Engine::new(keys, DOMAIN, Intent::Rotate { statement }).unwrap();
    App::connect(server, engine, 0).await
}

fn renamed(channel: u64, name: &str) -> Change {
    Change::EditChannel(pb::EditChannel {
        channel,
        name: Some(name.into()),
        ..Default::default()
    })
}

/// The owner changes their keys before anyone wrote or came: nobody is left
/// who holds the key of the names.
#[tokio::test]
async fn whoever_is_alone_with_names_nobody_can_open_writes_them_again() {
    let (server, owner, mut before, general) = set_up(|_| ()).await;
    let first = before.engine.newest_names_key_held().unwrap();
    let at = before.clock();
    assert!(before.engine.change(channel("plans"), at));
    run("the channel", [&mut before], |[a]| shows(a, "plans")).await;
    drop(before);

    let mut app = with_changed_keys(&server, &owner).await;
    run("nobody else", [&mut app], |[a]| a.engine.names_lost()).await;
    assert!(app.engine.newest_names_key_held().is_none());
    assert!(!shows(&app, "general") && !shows(&app, "plans"));
    let at = app.clock();
    assert!(app.engine.change(renamed(general, "lobby"), at));
    assert!(app.engine.change(channel("trips"), at));
    run("the names", [&mut app], |[a]| {
        shows(a, "lobby") && shows(a, "trips")
    })
    .await;
    let log = app.engine.community().unwrap();
    let steps: Vec<_> = log.names_steps.values().map(|s| s.older.len()).collect();
    assert_eq!(steps, [0], "one new key, which opens none");
    // Neither name reached the server.
    let told = |name: &str| {
        let holds = |e: &Signed| e.body.windows(name.len()).any(|w| w == name.as_bytes());
        app.engine.log().iter().any(holds)
    };
    assert!(!told("lobby") && !told("trips"));
    // "plans" shows no more to anyone, and may be written again.
    run("ready again", [&mut app], |[a]| a.engine.names_lost()).await;

    // Whoever comes by a link of now reads what can be read, and whoever
    // comes by one from before brings the older key.
    let link = app.engine.newest_names_key_held().unwrap();
    let mut bob = joining_with(&server, &Person::new(), link).await;
    run("Bob joined", [&mut app, &mut bob], |a| {
        a.iter().all(|a| members(a) == 2) && shows(a[1], "lobby")
    })
    .await;
    assert!(!app.engine.names_lost() && !bob.engine.names_lost());
    let mut carol = joining_with(&server, &Person::new(), first).await;
    let all = [&mut app, &mut bob, &mut carol];
    run("Carol joined", all, |a| a.iter().all(|a| members(a) == 3)).await;
    say(&mut carol, general, "hello", [&mut app, &mut bob]).await;
    say(&mut app, general, "welcome", [&mut bob, &mut carol]).await;
    let all = [&mut app, &mut bob, &mut carol];
    run("every name", all, |a| {
        let whole = |a: &App| ["lobby", "plans", "trips"].iter().all(|n| shows(a, n));
        a.iter().all(|a| whole(a))
    })
    .await;
}

/// Bob holds the key the owner lacks, and wrote nothing.
#[tokio::test]
async fn names_someone_else_can_open_are_not_given_up() {
    let (server, owner, mut before, general) = set_up(|_| ()).await;
    let first = before.engine.newest_names_key_held().unwrap();
    let mut bob = joining_with(&server, &Person::new(), first).await;
    let both = [&mut before, &mut bob];
    run("Bob joined", both, |a| a.iter().all(|a| members(a) == 2)).await;
    drop(before);
    let mut app = with_changed_keys(&server, &owner).await;
    let both = [&mut app, &mut bob];
    run_for(Duration::from_secs(5), both).await;
    assert_eq!(members(&app), 2);
    assert!(!app.engine.names_lost());
    let at = app.clock();
    assert!(!app.engine.change(renamed(general, "lobby"), at));
    say(&mut bob, general, "hello", [&mut app]).await;
    run("the key", [&mut app], |[a]| shows(a, "general")).await;
}

/// Bob comes with the key while the owner, alone until then, names another.
#[tokio::test]
async fn a_name_goes_out_neither_plain_nor_anew_once_someone_came_first() {
    let (server, owner, before, general) = set_up(|_| ()).await;
    let first = before.engine.newest_names_key_held().unwrap();
    drop(before);
    let mut app = with_changed_keys(&server, &owner).await;
    run("nobody else", [&mut app], |[a]| a.engine.names_lost()).await;
    // The server has him join, and the owner hasn't heard.
    let mut bob = joining_with(&server, &Person::new(), first).await;
    run("Bob joined", [&mut bob], |[a]| members(a) == 2).await;
    assert_eq!(members(&app), 1);
    let at = app.clock();
    assert!(app.engine.change(renamed(general, "lobby"), at));
    let failed = |a: &App| {
        let failed = |e: &Event| matches!(e, Event::Failed { message, .. } if message.starts_with("Names here are sealed"));
        a.events.iter().any(failed)
    };
    run("told so", [&mut app, &mut bob], |[a, _]| failed(a)).await;
    let log = app.engine.community().unwrap();
    assert!(log.is_member(&bob.engine.identity()) && log.names_steps.is_empty());
    assert_ne!(log.channels[&general].name, "lobby");
    let edits = |r: &&Request| matches!(r, Request::SubmitEntry(s) if matches!(open_change(s.entry.as_ref().unwrap()), Change::EditChannel(_)));
    assert_eq!(
        app.sent.iter().filter(edits).count(),
        1,
        "the first try alone"
    );
}

fn open_change(entry: &Signed) -> Change {
    moose_core::community::open_entry(entry)
        .unwrap()
        .0
        .change
        .unwrap()
}

#[tokio::test]
async fn a_link_from_before_a_new_key_still_lets_in_and_shows_all_names_after_one_message() {
    let (server, _owner, mut owner, general) = set_up(|_| ()).await;
    let (bob, carol) = (Person::new(), Person::new());
    let old = owner.engine.newest_names_key_held().unwrap();
    let mut bob_app = App::joining(&server, &bob).await;
    let both = [&mut owner, &mut bob_app];
    run("Bob joined", both, |a| a.iter().all(|a| members(a) == 2)).await;
    let now = owner.clock();
    assert!(owner.engine.change(ban(&bob, ""), now));
    assert!(owner.engine.change(channel("plans"), now));
    run("the channel", [&mut owner], |[a]| shows(a, "plans")).await;

    let mut carol_app = joining_with(&server, &carol, old).await;
    let both = [&mut owner, &mut carol_app];
    run("Carol joined", both, |a| a.iter().all(|a| members(a) == 2)).await;
    assert!(shows(&carol_app, "general"));
    say(&mut owner, general, "welcome", [&mut carol_app]).await;
    assert!(shows(&carol_app, "plans"));
}

/// The owner names #plans under a new key, and Bob, who hasn't heard of it,
/// his nickname under another: ten minutes later one app joins them, though
/// nobody changes anything.
#[tokio::test]
async fn keys_that_parted_are_joined_for_whoever_comes_later() {
    // As far as a server lets clocks differ, and a little to be safe.
    const FAR: i64 = 290_000;
    let (server, owner, mut owner_app, general) = set_up_at(-FAR, |_| ()).await;
    let first = owner_app.engine.newest_names_key_held().unwrap();
    let come = async |key| {
        let person = Person::new();
        let mut app = joining_with(&server, &person, key).await;
        app.ahead_ms = -FAR;
        (person, app)
    };
    let (bob, mut bob_app) = come(first).await;
    let both = [&mut owner_app, &mut bob_app];
    run("Bob joined", both, |a| a.iter().all(|a| members(a) == 2)).await;
    say(&mut owner_app, general, "hello", [&mut bob_app]).await;

    let states = [&owner_app, &bob_app].map(|a| a.engine.snapshot());
    let (mut log, at) = (
        owner_app.engine.community().unwrap().clone(),
        owner_app.clock() / 1_000,
    );
    drop((owner_app, bob_app));
    let nickname = Change::SetNickname(pb::SetNickname {
        member: bob.id().to_vec(),
        nickname: "Bobby".into(),
        ..Default::default()
    });
    let held = NamesKeys::of(&log, [first]);
    for (by, mut change) in [(&owner, channel("plans")), (&bob, nickname)] {
        let (key, step) = names::next_step(&by.identity, &log, &held);
        names::seal_change(&mut change, &key, true);
        let entry = moose_core::community::sign_naming_entry(
            &by.identity,
            log.head_sequence + 1,
            Some(log.head_hash),
            at,
            change,
            Some(step),
        );
        log.apply(&entry).unwrap();
        let mut raw = Client::login(&server, by).await.0;
        raw.submit(entry).await.unwrap();
    }
    // Each tells its own as it is back.
    let back = async |state: &[u8]| {
        let engine = Engine::restore(state, DOMAIN).unwrap();
        App::connect(&server, engine, -FAR).await
    };
    let mut owner_app = back(&states[0]).await;
    let mut bob_app = back(&states[1]).await;
    let roots = |app: &App| app.engine.names_keys().roots().len();
    let both = [&mut owner_app, &mut bob_app];
    run("both keys", both, |a| a.iter().all(|a| roots(a) == 2)).await;

    // By a link from before, and by one made now.
    let link = owner_app.engine.newest_names_key_held().unwrap();
    let (_, mut earlier) = come(first).await;
    let (_, mut later) = come(link).await;
    let all = [&mut owner_app, &mut bob_app, &mut earlier, &mut later];
    run("both joined", all, |a| a.iter().all(|a| members(a) == 4)).await;
    let head = owner_app.head();
    assert_eq!(head, log.head_sequence + 2);

    // Ten minutes less a few seconds pass on their clocks, the rest here.
    let all = [&mut owner_app, &mut bob_app, &mut earlier, &mut later];
    for app in all {
        app.ahead_ms = FAR;
    }
    let all = [&mut owner_app, &mut bob_app, &mut earlier, &mut later];
    run_for(Duration::from_secs(35), all).await;
    let all = [&mut owner_app, &mut bob_app, &mut earlier, &mut later];
    run("the names", all, |a| {
        let whole = |a: &App| {
            let c = a.engine.shown_community().unwrap();
            shows(a, "plans") && c.members[&bob.id()].nickname == "Bobby" && roots(a) == 1
        };
        a.iter().all(|a| whole(a))
    })
    .await;
    // Whoever comes by a link of now reads them at once.
    let link = owner_app.engine.newest_names_key_held().unwrap();
    let log = owner_app.engine.community().unwrap();
    assert_eq!(log.names_steps.len(), 3);
    let shown = names::shown(log, &NamesKeys::of(log, [link]));
    assert!(shown.channels.values().all(|c| c.name != PLACEHOLDER));
}

/// What a release from before names keys takes and stores: an entry whose
/// field for one holds no names key.
#[tokio::test]
async fn a_log_with_a_names_key_that_does_not_decode_still_loads_and_goes_on() {
    let (server, owner, mut owner_app, _) = set_up(|_| ()).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, channel("plans")).await;
    let mut body = entry.body.clone();
    // Field 90 as a number.
    body.extend([0xd0, 0x05, 1]);
    let entry = owner.identity.sign(Purpose::CommunityEntry, body);
    let refused = admin.submit(entry.clone()).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::EntryRefused, "{refused:?}");

    let head = owner_app.head() + 1;
    sqlx::query("INSERT INTO governance_log (space, sequence, hash, entry) VALUES (0, $1, $2, $3)")
        .bind(head as i64)
        .bind(entry_hash(&entry).as_slice())
        .bind(entry.encode_to_vec())
        .execute(&server.pool)
        .await
        .unwrap();
    let state = owner_app.engine.snapshot();
    drop(owner_app);
    let server = server.restart().await;
    let mut admin = Client::login(&server, &owner).await.0;
    assert_eq!(admin.head().await.sequence, head);
    let engine = Engine::restore(&state, DOMAIN).unwrap();
    owner_app = App::connect(&server, engine, 0).await;
    run("the entry", [&mut owner_app], |[a]| shows(a, "plans")).await;
    let now = owner_app.clock();
    assert!(owner_app.engine.change(channel("trips"), now));
    run("the next", [&mut owner_app], |[a]| shows(a, "trips")).await;
}

async fn rows(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM messages WHERE control")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// What tells a key takes the place of messages in a page of history.
#[tokio::test]
async fn two_hundred_bans_hide_no_message_from_who_joins_after() {
    let (server, _owner, mut app, general) = set_up(|_| ()).await;
    let bob = Person::new();
    let mut bob_app = App::joining(&server, &bob).await;
    let both = [&mut app, &mut bob_app];
    run("Bob joined", both, |a| a.iter().all(|a| members(a) == 2)).await;
    say(&mut app, general, "hello", [&mut bob_app]).await;
    let before = rows(&server).await;
    for n in 0..200 {
        let now = app.clock();
        assert!(app.engine.change(ban(&Person::new(), "raid"), now));
        run("the ban", [&mut app, &mut bob_app], |[a, _]| {
            a.engine.community().unwrap().bans.len() == n + 1
        })
        .await;
    }
    let both = [&mut app, &mut bob_app];
    run_for(Duration::from_secs(3), both).await;
    assert!(rows(&server).await - before <= 2);

    // As apps of before that, or many at once, leave them.
    for _ in 0..200 {
        sqlx::query(
            "INSERT INTO messages (id, space, channel, sender_device, epoch, envelope, server_time, control)
             SELECT nextval('messages_id_seq'), space, channel, sender_device, epoch, envelope, server_time, true
             FROM messages WHERE NOT control ORDER BY id LIMIT 1",
        )
        .execute(&server.pool)
        .await
        .unwrap();
    }
    let carol = Person::new();
    let mut carol_app = App::joining(&server, &carol).await;
    let all = [&mut carol_app, &mut app, &mut bob_app];
    run("the text", all, |[carol, ..]| carol.heard("hello")).await;
}

/// The first channel is one where only the owner may write, and the owner is
/// away: whoever stays still learns the key a name was written under.
#[tokio::test]
async fn a_key_is_told_where_whoever_named_it_may_write() {
    let (server, owner, mut owner_app, general) =
        set_up(|c| c.group_mode = GroupMode::PerChannel).await;
    let (bob, carol, dave) = (Person::new(), Person::new(), Person::new());
    let mut bob_app = App::joining(&server, &bob).await;
    let mut carol_app = App::joining(&server, &carol).await;
    let mut dave_app = App::joining(&server, &dave).await;
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("all joined", all, |a| a.iter().all(|a| members(a) == 4)).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(&owner.identity, channel("chat")).await;
    let chat = admin.submit(entry).await.unwrap().sequence;
    let quiet = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(general)),
        subject: Some(pb::set_overwrite::Subject::Role(0)),
        allow: 0,
        deny: Permissions::SEND_MESSAGES.0,
    });
    let entry = admin.entry(&owner.identity, quiet).await;
    let head = admin.submit(entry).await.unwrap().sequence;
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("the log", all, |a| a.iter().all(|a| a.head() == head)).await;
    let others = [&mut bob_app, &mut carol_app, &mut dave_app];
    say(&mut owner_app, general, "the rules", others).await;
    let others = [&mut bob_app, &mut carol_app, &mut dave_app];
    say(&mut owner_app, chat, "hello", others).await;
    drop((owner_app, admin));

    let now = dave_app.clock();
    assert!(dave_app.engine.change(Change::Leave(pb::Leave {}), now));
    let both = [&mut bob_app, &mut carol_app, &mut dave_app];
    run("Dave left", both, |[b, c, _]| {
        members(b) == 3 && members(c) == 3
    })
    .await;
    let nickname = Change::SetNickname(pb::SetNickname {
        member: bob.id().to_vec(),
        nickname: "Bobby".into(),
        ..Default::default()
    });
    let now = bob_app.clock();
    assert!(bob_app.engine.change(nickname, now));
    run(
        "Bob's name",
        [&mut bob_app, &mut carol_app],
        |[_, carol]| {
            let c = carol.engine.shown_community().unwrap();
            c.members[&bob.id()].nickname == "Bobby"
        },
    )
    .await;
}

/// The owner makes a key where only Carol hears it; Dave shares no channel
/// with the owner's others but one with Carol.
#[tokio::test]
async fn whoever_hears_a_key_tells_it_on_where_its_maker_does_not_read() {
    let (server, owner, mut owner_app, _) = set_up(|c| c.group_mode = GroupMode::PerChannel).await;
    let (bob, carol, dave) = (Person::new(), Person::new(), Person::new());
    let mut bob_app = App::joining(&server, &bob).await;
    let mut carol_app = App::joining(&server, &carol).await;
    let mut dave_app = App::joining(&server, &dave).await;
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("all joined", all, |a| a.iter().all(|a| members(a) == 4)).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let general = owner_app.engine.text_channels()[0].0;
    let others = [&mut bob_app, &mut carol_app, &mut dave_app];
    say(&mut owner_app, general, "hello", others).await;
    let entry = admin.entry(&owner.identity, channel("side")).await;
    let side = admin.submit(entry).await.unwrap().sequence;
    let view = Permissions::VIEW_CHANNEL.0;
    let moderates = Change::CreateRole(pb::CreateRole {
        name: "Mods".into(),
        permissions: Permissions::BAN_MEMBERS.0,
        ..Default::default()
    });
    let entry = admin.entry(&owner.identity, moderates).await;
    let mods = admin.submit(entry).await.unwrap().sequence;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: bob.id().to_vec(),
        roles: vec![mods],
    });
    let entry = admin.entry(&owner.identity, given).await;
    admin.submit(entry).await.unwrap();
    // Bob, who bans, doesn't see #side, nor Dave #general.
    let hidden = |channel, who: &Person| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Member(who.id().to_vec())),
            allow: 0,
            deny: view,
        })
    };
    let mut head = 0;
    for change in [hidden(side, &bob), hidden(general, &dave)] {
        let entry = admin.entry(&owner.identity, change).await;
        head = admin.submit(entry).await.unwrap().sequence;
    }
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("the log", all, |a| a.iter().all(|a| a.head() == head)).await;
    let now = bob_app.clock();
    let gone = Person::new();
    assert!(bob_app.engine.change(ban(&gone, "spam"), now));
    let reads = |app: &App| {
        let c = app.engine.shown_community().unwrap();
        c.bans.get(&gone.id()).is_some_and(|why| why == "spam")
    };
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("Carol's names", all, |a| reads(a[2])).await;
    // Time passes for Carol: none tells it on at once.
    carol_app.ahead_ms += 60_000;
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("Dave's names", all, |a| reads(a[3])).await;
}
