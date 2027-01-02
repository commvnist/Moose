//! Names keys named after someone went, against a real server and the apps
//! of those who stay.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

#[path = "common/app.rs"]
mod app;
mod common;

use std::time::Duration;

use app::*;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use moose_client::{Engine, Event, Intent};
use moose_core::community::Community;
use moose_core::encryption::GroupMode;
use moose_core::names::{self, Field, NamesKeys, PLACEHOLDER};
use moose_core::permissions::Permissions;
use moose_core::secrets::Secrets;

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
    shown_with(app, with.engine.kept_names_keys())
}

/// The same, read with `keys` and the names `app` was given.
fn shown_with(app: &App, keys: impl IntoIterator<Item = names::NamesKey>) -> Community {
    let log = app.engine.community().unwrap();
    let mut keys = NamesKeys::of(log, keys);
    for (place, sealed) in app.engine.names_keys().all_sealed() {
        keys.keep(place, sealed.to_vec());
    }
    names::shown(log, &keys)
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
    // Sealed under the key from before the ban, as apps don't yet.
    let key = owner.engine.newest_names_key_held().unwrap();
    let named = Change::SetCommunity(pb::SetCommunity {
        name: Some(PLACEHOLDER.into()),
        sealed_name: Some(names::seal(&key, Field::CommunityName, b"Close friends")),
        ..Default::default()
    });
    assert!(owner.engine.change(named, now));
    run("the new name", [&mut owner, &mut bob_app], |[a, _]| {
        !a.engine.community().unwrap().sealed_name.is_empty()
    })
    .await;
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
    let why = |app: &App| app.engine.shown_community().unwrap().bans[&bob.id()].clone();
    assert_eq!(why(&owner), "spam");
    // Carol may neither ban nor open the audit log: why isn't for her.
    assert_eq!(why(&carol_app), PLACEHOLDER);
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
    let shown = shown_with(&owner, [key]);
    assert!(shown.channels.values().all(|c| c.name != PLACEHOLDER));
    // And the page it opens is given the way to the community's name.
    let page = reqwest::Client::new()
        .post(format!("http://{}/v1/invite", server.addr))
        .json(&serde_json::json!({ "invite_code": B64.encode(b"welcome") }));
    let preview = page.send().await.unwrap().json().await.unwrap();
    let preview: moose_server::account::making::InvitePreview =
        serde_json::from_value(preview).unwrap();
    let sealed = B64.decode(&preview.sealed_name).unwrap();
    let steps: Vec<_> = preview
        .names_steps
        .iter()
        .map(|step| B64.decode(step).unwrap())
        .map(|step| pb::NamesKeyStep::decode(step.as_slice()).unwrap())
        .collect();
    assert_eq!(steps.len(), 1);
    let key = owner.engine.newest_names_key_held().unwrap();
    assert_eq!(
        names::open_name(&key, &sealed, &steps).as_deref(),
        Some("Close friends")
    );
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
    let entry = admin.entry(owner.signer(), role).await;
    let keepers = admin.submit(entry).await.unwrap().sequence;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: carol.id().to_vec(),
        roles: vec![keepers],
    });
    let entry = admin.entry(owner.signer(), given).await;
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
    let key = carol_app.engine.names_key().unwrap();
    let shown = shown_with(&carol_app, [key]);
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
    let (key, step) = names::next_step(owner.secrets.newest(), log, &held);
    let mut change = channel("plans");
    let beside = names::seal_change(&mut change, &key, true);
    let entry = moose_core::community::sign_entry_with(
        owner.signer(),
        log.head_sequence + 1,
        Some(log.head_hash),
        now(),
        change,
        Some(step),
    );
    let mut raw = Client::login(&server, &owner).await.0;
    let head = raw.submit_naming(entry, beside).await.unwrap().sequence;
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
    let keys = keys_of(person);
    let invite_code = b"welcome".to_vec();
    let mut engine = Engine::new(keys, DOMAIN, Intent::Join { invite_code }).unwrap();
    engine.offer_names_key(key);
    App::connect(server, engine, 0).await
}

/// `person`, back by the recovery key on a new device that was handed nothing
/// of what the old one held, nor the secrets of the account from before.
async fn back_with_nothing(server: &TestServer, person: &mut Person) -> App {
    person.come_back();
    Client::login(server, person).await;
    person.secrets = Secrets::generate();
    let engine = Engine::new(keys_of(person), DOMAIN, Intent::SignIn).unwrap();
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
    let (server, mut owner, mut before, general) = set_up(|_| ()).await;
    let first = before.engine.newest_names_key_held().unwrap();
    let at = before.clock();
    assert!(before.engine.change(channel("plans"), at));
    run("the channel", [&mut before], |[a]| shows(a, "plans")).await;
    let claims = |r: &Request| matches!(r, Request::ClaimCommit(_));
    assert!(
        !before.sent.iter().any(claims),
        "nobody to share a turn with"
    );
    drop(before);

    let mut app = back_with_nothing(&server, &mut owner).await;
    told("nobody else", [&mut app], Engine::names_lost).await;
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
    let (server, mut owner, mut before, general) = set_up(|_| ()).await;
    let first = before.engine.newest_names_key_held().unwrap();
    let mut bob = joining_with(&server, &Person::new(), first).await;
    let both = [&mut before, &mut bob];
    run("Bob joined", both, |a| a.iter().all(|a| members(a) == 2)).await;
    drop(before);
    let mut app = back_with_nothing(&server, &mut owner).await;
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
    let (server, mut owner, before, general) = set_up(|_| ()).await;
    let first = before.engine.newest_names_key_held().unwrap();
    drop(before);
    let mut app = back_with_nothing(&server, &mut owner).await;
    run("nobody else", [&mut app], |[a]| a.engine.names_lost()).await;
    // The server has him join, and the owner hasn't heard.
    let mut bob = joining_with(&server, &Person::new(), first).await;
    run("Bob joined", [&mut bob], |[a]| members(a) == 2).await;
    assert_eq!(members(&app), 1);
    let at = app.clock();
    assert!(app.engine.change(renamed(general, "lobby"), at));
    let failed = |a: &App| {
        let failed = |e: &Event| matches!(e, Event::Failed { message, .. } if message.starts_with("The names here can't be read"));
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

/// Whether `app` was told that the names can be written anew.
fn told_of_anew(app: &App) -> bool {
    let told = |e: &Event| matches!(e, Event::Failed { message, .. } if message.ends_with("or you can name everything anew."));
    app.events.iter().any(told)
}

/// `app` closed and opened again.
async fn restarted(server: &TestServer, app: App) -> App {
    let state = app.engine.snapshot();
    drop(app);
    App::connect(server, Engine::restore(&state, DOMAIN).unwrap(), 0).await
}

fn roots(app: &App) -> usize {
    app.engine.names_keys().roots().len()
}

/// Says in `app` that `change` writes a name anew.
fn write_anew(app: &mut App, change: Change) {
    let at = app.clock();
    assert!(app.engine.change_anew(change, at));
}

/// Runs `apps` until the first one's `flag` holds and an event since says
/// that what is shown changed.
async fn told<const N: usize>(what: &str, apps: [&mut App; N], flag: impl Fn(&Engine) -> bool) {
    let before = std::cell::Cell::new(0);
    run(what, apps, |a| {
        if !flag(&a[0].engine) {
            before.set(a[0].events.len());
            return false;
        }
        let mut since = a[0].events.iter().skip(before.get());
        since.any(|e| matches!(e, Event::CommunityChanged))
    })
    .await;
}

/// Bob came before anyone wrote, by a link without the key.
#[tokio::test]
async fn names_are_written_anew_beside_a_friend_who_cannot_open_them_either() {
    let (server, mut owner, before, general) = set_up(|_| ()).await;
    // Gone before he comes, or it lets him in and tells him the names.
    drop(before);
    let mut bob = App::joining(&server, &Person::new()).await;
    run("Bob joined", [&mut bob], |[b]| members(b) == 2).await;
    let mut app = back_with_nothing(&server, &mut owner).await;
    told("in step", [&mut app, &mut bob], Engine::may_name_anew).await;
    assert!(members(&app) == 2);
    assert!(!app.engine.names_lost() && !bob.engine.may_name_anew());
    // Not by an ordinary change, which says what helps.
    let at = app.clock();
    assert!(!app.engine.change(renamed(general, "lobby"), at));
    app.events.extend(app.engine.take().1);
    assert!(told_of_anew(&app));
    write_anew(&mut app, renamed(general, "lobby"));
    run("the name", [&mut app, &mut bob], |[a, _]| shows(a, "lobby")).await;
    say(&mut app, general, "hello", [&mut bob]).await;
    say(&mut bob, general, "hi", [&mut app]).await;
    run("Bob's names", [&mut app, &mut bob], |[_, b]| {
        shows(b, "lobby")
    })
    .await;
    assert_eq!((roots(&app), roots(&bob)), (1, 1));
}

/// The phone of `person`, listed beside their laptop.
async fn phone_of(server: &TestServer, person: &Person) -> App {
    let phone = person.clone().another_device();
    let engine = Engine::new(keys_of(&phone), DOMAIN, Intent::SignIn).unwrap();
    Client::login(server, &phone).await;
    App::connect(server, engine, 0).await
}

/// Nobody has written a message: whoever lets the device in tells it the
/// names, be it its person's own laptop or a friend, themselves let in so.
#[tokio::test]
async fn a_new_device_reads_the_names_before_anyone_writes() {
    for friend in [false, true] {
        println!("let in by a friend: {friend}");
        let (server, _, mut first, _) = set_up(|_| ()).await;
        // Whoever began it could work its first key out again.
        let (bob, carol) = (Person::new(), Person::new());
        let mut laptop = App::joining(&server, &bob).await;
        let both = [&mut first, &mut laptop];
        run("Bob's names", both, |[_, b]| shows(b, "general")).await;
        let mut other = if friend {
            let mut carol = App::joining(&server, &carol).await;
            let all = [&mut first, &mut laptop, &mut carol];
            run("Carol's names", all, |[_, _, c]| shows(c, "general")).await;
            drop(laptop);
            carol
        } else {
            laptop
        };
        drop(first);
        let mut phone = phone_of(&server, &bob).await;
        let began = std::time::Instant::now();
        let both = [&mut other, &mut phone];
        run("the phone's names", both, |[_, p]| shows(p, "general")).await;
        assert!(began.elapsed() < Duration::from_secs(8));
        // Nor did it ask, or anyone say anything.
        for app in [&other, &phone] {
            let send = |r: &Request| matches!(r, Request::SendMessage(_));
            assert!(!app.sent.iter().any(send));
        }
    }
}

/// The phone started the group itself, with nobody to tell it the names, and
/// asks for them once someone is there.
#[tokio::test]
async fn a_device_nobody_told_the_names_asks_for_them() {
    let (server, _, mut first, _) = set_up(|_| ()).await;
    let bob = Person::new();
    let mut laptop = App::joining(&server, &bob).await;
    let both = [&mut first, &mut laptop];
    run("Bob's names", both, |[_, b]| shows(b, "general")).await;
    let state = laptop.engine.snapshot();
    drop((first, laptop));
    let mut phone = phone_of(&server, &bob).await;
    run_for(Duration::from_secs(1), [&mut phone]).await;
    phone.ahead_ms = 13_000;
    let ready = |a: &App| {
        let ready = |e: &Event| matches!(e, Event::ChannelReady { .. });
        a.events.iter().any(ready)
    };
    run("the group", [&mut phone], |[p]| ready(p)).await;
    assert!(!shows(&phone, "general"));
    let engine = Engine::restore(&state, DOMAIN).unwrap();
    let mut laptop = App::connect(&server, engine, 0).await;
    let both = [&mut laptop, &mut phone];
    run("the laptop let in", both, |[l, _]| ready(l)).await;
    phone.ahead_ms = 30_000;
    let both = [&mut laptop, &mut phone];
    run("the phone's names", both, |[_, p]| shows(p, "general")).await;
}

/// A phone listed beside the laptop that changed the keys: neither was
/// handed the older one.
#[tokio::test]
async fn names_are_written_anew_beside_another_device_of_the_same_account() {
    let (server, mut owner, before, general) = set_up(|_| ()).await;
    drop(before);
    let mut laptop = back_with_nothing(&server, &mut owner).await;
    run("nobody else", [&mut laptop], |[a]| a.engine.names_lost()).await;
    let at_phone = owner.another_device();
    let at = laptop.clock();
    laptop.engine.take_account(&owner.account(), at);
    assert!(!laptop.engine.names_lost());
    Client::login(&server, &at_phone).await;
    let engine = Engine::new(keys_of(&at_phone), DOMAIN, Intent::SignIn).unwrap();
    let mut phone = App::connect(&server, engine, 0).await;
    let both = [&mut laptop, &mut phone];
    run("both in step", both, |a| {
        a.iter().all(|a| a.engine.may_name_anew())
    })
    .await;
    assert!(!laptop.engine.names_lost() && !phone.engine.names_lost());
    let mut laptop = restarted(&server, laptop).await;
    let both = [&mut laptop, &mut phone];
    run("in step again", both, |[a, _]| a.engine.may_name_anew()).await;
    write_anew(&mut laptop, renamed(general, "lobby"));
    let both = [&mut laptop, &mut phone];
    run("the name", both, |a| a.iter().all(|a| shows(a, "lobby"))).await;
}

/// Bob holds the older key after all, and wrote nothing until then.
#[tokio::test]
async fn names_written_anew_are_joined_with_those_someone_else_could_open() {
    let (server, mut owner, mut before, general) = set_up(|_| ()).await;
    let first = before.engine.newest_names_key_held().unwrap();
    let at = before.clock();
    assert!(before.engine.change(channel("plans"), at));
    let mut bob = joining_with(&server, &Person::new(), first).await;
    let both = [&mut before, &mut bob];
    run("Bob joined", both, |a| {
        a.iter().all(|a| members(a) == 2 && shows(a, "plans"))
    })
    .await;
    drop(before);
    let mut app = back_with_nothing(&server, &mut owner).await;
    run("in step", [&mut app, &mut bob], |[a, _]| {
        members(a) == 2 && a.engine.may_name_anew()
    })
    .await;
    write_anew(&mut app, renamed(general, "lobby"));
    run("the name", [&mut app, &mut bob], |[a, _]| shows(a, "lobby")).await;
    let mut app = restarted(&server, app).await;
    let mut bob = restarted(&server, bob).await;
    assert!(shows(&app, "lobby") && !shows(&app, "plans"));
    say(&mut app, general, "hello", [&mut bob]).await;
    say(&mut bob, general, "hi", [&mut app]).await;
    let both = [&mut app, &mut bob];
    run("every name", both, |a| {
        let whole = |a: &App| shows(a, "lobby") && shows(a, "plans");
        a.iter().all(|a| whole(a))
    })
    .await;
    joined_by_the_next(app, bob, &["lobby", "plans"]).await;
}

/// Bob may manage the community too, and holds no key either.
#[tokio::test]
async fn two_who_write_names_anew_at_once_read_each_others() {
    let (server, mut owner, mut before, general) = set_up(|_| ()).await;
    let person = Person::new();
    let mut bob = App::joining(&server, &person).await;
    let both = [&mut before, &mut bob];
    run("Bob joined", both, |a| a.iter().all(|a| members(a) == 2)).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let role = Change::CreateRole(pb::CreateRole {
        name: "Keepers".into(),
        permissions: (Permissions::MANAGE_SERVER | Permissions::MANAGE_CHANNELS).0,
        ..Default::default()
    });
    let entry = admin.entry(owner.signer(), role).await;
    let keepers = admin.submit(entry).await.unwrap().sequence;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: person.id().to_vec(),
        roles: vec![keepers],
    });
    let entry = admin.entry(owner.signer(), given).await;
    admin.submit(entry).await.unwrap();
    drop((before, admin));
    let mut app = back_with_nothing(&server, &mut owner).await;
    run("in step", [&mut app, &mut bob], |a| {
        a[0].head() == a[1].head() && a.iter().all(|a| a.engine.may_name_anew())
    })
    .await;
    write_anew(&mut app, renamed(general, "lobby"));
    write_anew(&mut bob, channel("plans"));
    // The one that lands second does so before the first one's key is told:
    // whoever has that by then names no other.
    let head = app.head();
    run("the first", [&mut app], |[a]| a.head() > head).await;
    run("the second", [&mut bob], |[b]| shows(b, "plans")).await;
    run("both names", [&mut app, &mut bob], |[a, b]| {
        shows(a, "lobby") && shows(b, "plans") && a.head() == b.head()
    })
    .await;
    let log = app.engine.community().unwrap();
    assert_eq!(log.names_steps.len(), 2);
    say(&mut app, general, "hello", [&mut bob]).await;
    say(&mut bob, general, "hi", [&mut app]).await;
    joined_by_the_next(app, bob, &["lobby", "plans"]).await;
}

/// Bob and Carol, who manage nothing, have held no key for three days, and
/// both say that names are to be named anew: one does it, the other is told or
/// has that key by then, and once whoever holds the older key is back everyone reads all of them.
#[tokio::test]
async fn two_who_name_everything_anew_at_once_name_one_key_and_get_the_old_names_back() {
    let (server, _owner, mut app, _) = set_up(|_| ()).await;
    let mut bob = App::joining(&server, &Person::new()).await;
    let mut carol = App::joining(&server, &Person::new()).await;
    run("both joined", [&mut app, &mut bob, &mut carol], |a| {
        a.iter().all(|a| members(a) == 3 && shows(a, "general"))
    })
    .await;
    let kept = app.engine.snapshot();
    drop(app);
    let without_keys = |app: App| {
        let mut state = pb::ClientState::decode(app.engine.snapshot().as_slice()).unwrap();
        state.names_keys.clear();
        state.names_keys_from.clear();
        state.names_lacked_since_ms = app.clock() - 3 * 24 * 60 * 60 * 1000 - 1_000;
        Engine::restore(&state.encode_to_vec(), DOMAIN).unwrap()
    };
    let mut bob = App::connect(&server, without_keys(bob), 0).await;
    let mut carol = App::connect(&server, without_keys(carol), 0).await;
    let may = |a: &App| {
        let at = a.engine.may_name_anew_at();
        at.is_some_and(|at| at <= a.clock())
    };
    let both = [&mut bob, &mut carol];
    run("both may", both, |a| a.iter().all(|a| may(a))).await;
    assert!(!shows(&bob, "general") && !shows(&carol, "general"));
    for app in [&mut bob, &mut carol] {
        let at = app.clock();
        assert!(app.engine.name_anew(at));
    }
    let both = [&mut bob, &mut carol];
    run("one key", both, |a| a.iter().all(|a| roots(a) == 1)).await;
    let log = bob.engine.community().unwrap();
    assert_eq!(log.names_steps.len(), 1);
    let failed = |a: &App| a.events.iter().any(|e| matches!(e, Event::Failed { .. }));
    // Whose came second hears nothing where the key came before the answer.
    assert!(!(failed(&bob) && failed(&carol)), "one of them named it");

    let engine = Engine::restore(&kept, DOMAIN).unwrap();
    let mut app = App::connect(&server, engine, 0).await;
    let all = [&mut app, &mut bob, &mut carol];
    run("the new key", all, |[a, _, _]| roots(a) == 2).await;
    let at = app.clock();
    assert!(app.engine.change(channel("plans"), at));
    run("every name", [&mut app, &mut bob, &mut carol], |a| {
        a.iter().all(|a| shows(a, "general") && shows(a, "plans"))
    })
    .await;
}

/// Both read `names`; the next name written joins the keys that open them.
async fn joined_by_the_next(mut app: App, mut bob: App, names: &[&str]) {
    let whole = |a: &App| names.iter().all(|n| shows(a, n));
    let both = [&mut app, &mut bob];
    run("each other's", both, |a| {
        a.iter().all(|a| whole(a) && roots(a) == 2)
    })
    .await;
    let at = app.clock();
    assert!(app.engine.change(channel("trips"), at));
    let both = [&mut app, &mut bob];
    run("one key", both, |a| {
        a.iter()
            .all(|a| whole(a) && shows(a, "trips") && roots(a) == 1)
    })
    .await;
}

/// A member's app sends a key that no entry names, and the member leaves.
#[tokio::test]
async fn a_key_the_log_never_names_keeps_nobody_from_writing_names_anew() {
    let (server, mut owner, before, general) = set_up(|_| ()).await;
    drop(before);
    let mut app = back_with_nothing(&server, &mut owner).await;
    run("nobody else", [&mut app], |[a]| a.engine.names_lost()).await;

    let bob = Person::new();
    let mut raw = Client::login(&server, &bob).await.0;
    let mut own = device(&bob);
    let packages = pb::PublishKeyPackages {
        packages: vec![own.key_package().unwrap()],
        last_resort: own.last_resort_key_package().unwrap(),
    };
    let entry = raw.entry(bob.signer(), join(&bob, b"welcome")).await;
    let joins = pb::SubmitEntry {
        entry: Some(entry),
        key_packages: Some(packages),
        ..Default::default()
    };
    raw.request(Request::SubmitEntry(joins)).await.unwrap();
    let group = added(&mut raw, &own, general, &mut app).await;
    own.carry_newest_names_key(Some([7; 32]));
    let text = pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: "hello".into(),
            ..Default::default()
        })),
    };
    let send = pb::SendMessage {
        channel: general,
        epoch: group.epoch(),
        envelope: own.seal_in(&group, general, text, None, now()).unwrap(),
        send_id: vec![1; 16],
        ..Default::default()
    };
    raw.request(Request::SendMessage(send)).await.unwrap();
    run("Bob's words", [&mut app], |[a]| a.heard("hello")).await;
    let waits = |app: &App| app.engine.kept_names_keys().any(|k| k == [7; 32]);
    assert!(waits(&app) && app.engine.may_name_anew());

    let entry = raw.entry(bob.signer(), Change::Leave(pb::Leave {})).await;
    raw.submit(entry).await.unwrap();
    run("alone again", [&mut app], |[a]| {
        members(a) == 1 && a.engine.names_lost()
    })
    .await;
    let mut app = restarted(&server, app).await;
    assert!(waits(&app));
    run("alone still", [&mut app], |[a]| a.engine.names_lost()).await;
    let at = app.clock();
    assert!(app.engine.change(renamed(general, "lobby"), at));
    run("the name", [&mut app], |[a]| shows(a, "lobby")).await;
}

/// The group of `channel`, once `by` has added `own`.
async fn added(raw: &mut Client, own: &Device, channel: u64, by: &mut App) -> Group {
    for _ in 0..100 {
        run_for(Duration::from_millis(100), [&mut *by]).await;
        let ask = pb::GetCommits {
            channel,
            ..Default::default()
        };
        let Ok(Reply::Commits(page)) = raw.request(Request::GetCommits(ask)).await else {
            panic!("no commits");
        };
        let entries = raw.entries().await.unwrap();
        let readers = |h: Head| Ok(readers_at(&entries, channel, h.sequence));
        for c in page.commits.iter().rev() {
            let ask = pb::GetWelcome {
                channel,
                epoch: c.epoch,
                ..Default::default()
            };
            if let Ok(Reply::Welcome(w)) = raw.request(Request::GetWelcome(ask)).await {
                let head = moose_e2ee::encryption::commit_head_hint(&c.commit);
                return own.join_at(&w.welcome, &w.tree, head, readers).unwrap();
            }
        }
    }
    panic!("never added");
}

/// Keys travel in the messages of text channels, and there is none.
#[tokio::test]
async fn names_are_written_anew_where_there_is_no_text_channel() {
    let (server, mut owner, mut before, general) = set_up(|_| ()).await;
    let gone = Change::DeleteChannel(pb::DeleteChannel { channel: general });
    let at = before.clock();
    assert!(before.engine.change(gone, at));
    run("no text channel", [&mut before], |[a]| {
        a.engine.text_channels().is_empty()
    })
    .await;
    drop(before);
    let mut app = back_with_nothing(&server, &mut owner).await;
    run("nobody else", [&mut app], |[a]| a.engine.names_lost()).await;
    let voice = *app
        .engine
        .community()
        .unwrap()
        .channels
        .keys()
        .next()
        .unwrap();
    let at = app.clock();
    assert!(app.engine.change(renamed(voice, "Hall"), at));
    let named = |a: &App, name: &str| {
        let c = a.engine.shown_community().unwrap();
        c.channels.values().any(|c| c.name == name)
    };
    run("the name", [&mut app], |[a]| named(a, "Hall")).await;

    // Bob comes without the key, and hears it once there is a channel.
    let mut bob = App::joining(&server, &Person::new()).await;
    let both = [&mut app, &mut bob];
    run("Bob joined", both, |a| a.iter().all(|a| members(a) == 2)).await;
    assert!(!named(&bob, "Hall"));
    let at = app.clock();
    assert!(app.engine.change(channel("chat"), at));
    run("Bob's names", [&mut app, &mut bob], |[_, b]| {
        named(b, "Hall") && named(b, "chat")
    })
    .await;
}

/// The same, beside a friend who holds no key either.
#[tokio::test]
async fn names_are_written_anew_beside_a_friend_where_there_is_no_text_channel() {
    let (server, mut owner, mut before, general) = set_up(|_| ()).await;
    let mut bob = App::joining(&server, &Person::new()).await;
    let gone = Change::DeleteChannel(pb::DeleteChannel { channel: general });
    let at = before.clock();
    assert!(before.engine.change(gone, at));
    let both = [&mut before, &mut bob];
    run("Bob joined", both, |a| {
        a.iter()
            .all(|a| members(a) == 2 && a.engine.text_channels().is_empty())
    })
    .await;
    drop(before);
    let mut app = back_with_nothing(&server, &mut owner).await;
    run("in step", [&mut app, &mut bob], |[a, _]| {
        members(a) == 2 && a.engine.may_name_anew()
    })
    .await;
    assert!(!app.engine.names_lost());
    write_anew(&mut app, channel("chat"));
    let both = [&mut app, &mut bob];
    run("the name", both, |a| a.iter().all(|a| shows(a, "chat"))).await;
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
        let (key, step) = names::next_step(by.secrets.newest(), &log, &held);
        let beside = names::seal_change(&mut change, &key, true);
        let entry = moose_core::community::sign_entry_with(
            by.signer(),
            log.head_sequence + 1,
            Some(log.head_hash),
            at,
            change,
            Some(step),
        );
        log.apply(&entry).unwrap();
        let mut raw = Client::login(&server, by).await.0;
        raw.submit_naming(entry, beside).await.unwrap();
    }
    // Each tells its own as it is back.
    let back = async |state: &[u8]| {
        let engine = Engine::restore(state, DOMAIN).unwrap();
        App::connect(&server, engine, -FAR).await
    };
    let mut owner_app = back(&states[0]).await;
    let mut bob_app = back(&states[1]).await;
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
    let shown = shown_with(&owner_app, [link]);
    assert!(shown.channels.values().all(|c| c.name != PLACEHOLDER));
}

/// What a release from before names keys takes and stores: an entry whose
/// field for one holds no names key.
#[tokio::test]
async fn a_log_with_a_names_key_that_does_not_decode_still_loads_and_goes_on() {
    let (server, owner, mut owner_app, _) = set_up(|_| ()).await;
    let mut admin = Client::login(&server, &owner).await.0;
    let entry = admin.entry(owner.signer(), channel("plans")).await;
    let mut body = entry.body.clone();
    // Field 90 as a number.
    body.extend([0xd0, 0x05, 1]);
    let entry = owner.device.sign(Purpose::CommunityEntry, body);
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

/// How many hold the newest names key.
fn hold_the_newest(apps: &[&mut App]) -> usize {
    let holds = |a: &&&mut App| {
        let newest = a.engine.community().unwrap().names_key_newest.unwrap();
        let held = a.engine.newest_names_key_held();
        held.is_some_and(|key| names::names(&newest, &key))
    };
    apps.iter().filter(holds).count()
}

/// Two bans within a minute: the second one's key is told ten minutes after
/// the first one's, or never, where its maker closes the app. Members who
/// lack it meanwhile don't each ask for it, nor answer one another with keys
/// that are of no use. One who lost the keys is given those there are.
#[tokio::test]
async fn a_key_not_told_yet_has_the_members_ask_next_to_nothing() {
    for told in [true, false] {
        println!("told: {told}");
        let (server, _, mut owner, _) = set_up(|_| ()).await;
        let mut others = Vec::new();
        for _ in 0..5 {
            others.push(App::joining(&server, &Person::new()).await);
        }
        let [a, b, c, d, e] = &mut others[..] else {
            unreachable!()
        };
        run("all joined", [&mut owner, a, b, c, d, e], |a| {
            a.iter().all(|a| members(a) == 6 && shows(a, "general"))
        })
        .await;
        for ahead in [0, 60_000] {
            owner.ahead_ms = ahead;
            let now = owner.clock();
            assert!(owner.engine.change(ban(&Person::new(), "raid"), now));
            let head = owner.head() + 1;
            run("the ban", [&mut owner, a, b, c, d, e], |a| {
                a.iter().all(|a| a.head() == head)
            })
            .await;
            run_for(Duration::from_secs(1), [&mut owner, a, b, c, d, e]).await;
        }
        assert_eq!(hold_the_newest(&[&mut owner, a, b, c, d, e]), 1);
        let before = rows(&server).await;
        // Time goes on, for all alike, to well past the telling.
        let mut owner = told.then_some(owner);
        // The first asks after 790 seconds, the next at least 300 later. It
        // ends well before that, as the time this takes comes on top.
        let mut asked = before;
        for seconds in (60..780).step_by(5).chain((780..1_020).step_by(2)) {
            for app in [&mut *a, b, c, d, e].into_iter().chain(&mut owner) {
                app.ahead_ms = seconds * 1000;
            }
            let moment = Duration::from_millis(40);
            match &mut owner {
                Some(owner) => run_for(moment, [owner, a, b, c, d, e]).await,
                None => run_for(moment, [a, b, c, d, e]).await,
            }
            let now_there = rows(&server).await;
            if seconds <= 500 {
                assert_eq!(now_there, before, "asked before it is told");
            }
            // Seconds pass here in no time, a message takes as long as ever.
            if now_there != asked {
                asked = now_there;
                let moment = Duration::from_millis(300);
                match &mut owner {
                    Some(owner) => run_for(moment, [owner, a, b, c, d, e]).await,
                    None => run_for(moment, [a, b, c, d, e]).await,
                }
            }
        }
        let came = rows(&server).await - before;
        let all = [&mut *a, b, c, d, e];
        if told {
            assert_eq!((hold_the_newest(&all), came), (5, 1));
        } else {
            assert_eq!(hold_the_newest(&all), 0);
            // By chance two may ask at the same moment.
            assert!((1..=2).contains(&came), "{came} asked");
        }
        let claims = |r: &&Request| matches!(r, Request::ClaimKeyringRequest(_));
        let claims = |all: &[&mut App]| all.iter().flat_map(|a| &a.sent).filter(claims).count();
        assert_eq!(claims(&all), 0, "who lacks it answers nobody");
        if told {
            continue;
        }

        let e = others.pop().unwrap();
        let mut state = pb::ClientState::decode(e.engine.snapshot().as_slice()).unwrap();
        state.names_keys.clear();
        state.names_keys_from.clear();
        // No message brings them.
        sqlx::query("DELETE FROM messages")
            .execute(&server.pool)
            .await
            .unwrap();
        let [a, b, c, d] = &mut others[..] else {
            unreachable!()
        };
        let engine = Engine::restore(&state.encode_to_vec(), DOMAIN).unwrap();
        let mut e = App::connect(&server, engine, e.ahead_ms).await;
        assert!(!shows(&e, "general"));
        run("the older keys", [&mut e, a, b, c, d], |[e, ..]| {
            shows(e, "general")
        })
        .await;
        // Unless another's message, which carries them too, came before it asked.
        let asked = e.sent.iter().any(|r| matches!(r, Request::SendMessage(_)));
        let answered = claims(&[a, b, c, d]) > 0;
        assert!(answered || !asked, "it was not answered");
    }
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
    let entry = admin.entry(owner.signer(), channel("chat")).await;
    let chat = admin.submit(entry).await.unwrap().sequence;
    let quiet = Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(general)),
        subject: Some(pb::set_overwrite::Subject::Role(0)),
        allow: 0,
        deny: Permissions::SEND_MESSAGES.0,
    });
    let entry = admin.entry(owner.signer(), quiet).await;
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
    let entry = admin.entry(owner.signer(), channel("side")).await;
    let side = admin.submit(entry).await.unwrap().sequence;
    let view = Permissions::VIEW_CHANNEL.0;
    let moderates = Change::CreateRole(pb::CreateRole {
        name: "Mods".into(),
        permissions: Permissions::BAN_MEMBERS.0,
        ..Default::default()
    });
    let entry = admin.entry(owner.signer(), moderates).await;
    let mods = admin.submit(entry).await.unwrap().sequence;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: bob.id().to_vec(),
        roles: vec![mods],
    });
    let entry = admin.entry(owner.signer(), given).await;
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
        let entry = admin.entry(owner.signer(), change).await;
        head = admin.submit(entry).await.unwrap().sequence;
    }
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("the log", all, |a| a.iter().all(|a| a.head() == head)).await;
    let now = bob_app.clock();
    let gone = Person::new();
    assert!(bob_app.engine.change(ban(&gone, "spam"), now));
    let reads = |app: &App| {
        // The ban named a new key.
        let c = app.engine.community().unwrap();
        let newest = c.names_key_newest.unwrap();
        c.bans.contains_key(&gone.id()) && app.engine.names_keys().get(&newest).is_some()
    };
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("Carol's names", all, |a| reads(a[2])).await;
    // Time passes for Carol: none tells it on at once.
    carol_app.ahead_ms += 60_000;
    let all = [&mut owner_app, &mut bob_app, &mut carol_app, &mut dave_app];
    run("Dave's names", all, |a| reads(a[3])).await;
}

/// What the server is given to keep and passes on: none of it holds what
/// somebody is called, or a word that automod looks for, while every member's
/// app shows them. Bob comes by a link without the key, and is called by his
/// name once somebody told him that.
#[tokio::test]
async fn entries_hold_no_plain_name() {
    let (server, owner, mut owner_app, general) = set_up(|_| ()).await;
    let (bob, carol) = (Person::new(), Person::new());
    let called = [&owner, &bob, &carol].map(|who| who.id());
    let called: Vec<_> = called
        .iter()
        .zip(["Ottokar", "Brunhilde", "Carmelita"])
        .collect();
    let (rule, term) = ("Nofrogs", "kermit");
    let mut bob_app = App::joining(&server, &bob).await;
    bob_app.engine.set_own_name("Brunhilde");
    let mut carol_app = App::joining(&server, &carol).await;
    carol_app.engine.set_own_name("Carmelita");
    let key = owner_app.engine.newest_names_key_held().unwrap();
    carol_app.engine.offer_names_key(key);
    let now = owner_app.clock();
    let named = Change::SetNickname(pb::SetNickname {
        member: owner.id().to_vec(),
        nickname: "Ottokar".into(),
        ..Default::default()
    });
    assert!(owner_app.engine.change(named, now));
    let keywords = pb::Keywords {
        terms: vec![term.into()],
        allow: vec![],
    };
    let rules = pb::AutomodRules {
        rules: vec![pb::AutomodRule {
            name: rule.into(),
            trigger: Some(pb::automod_rule::Trigger::Keywords(keywords)),
            ..Default::default()
        }],
    };
    let set = Change::SetCommunity(pb::SetCommunity {
        automod: Some(rules),
        ..Default::default()
    });
    assert!(owner_app.engine.change(set, now));
    let everyone = [&mut owner_app, &mut bob_app, &mut carol_app];
    run("all joined", everyone, |a| {
        a.iter().all(|a| members(a) == 3)
    })
    .await;
    let others = [&mut bob_app, &mut carol_app];
    say(&mut owner_app, general, "hello", others).await;
    let everyone = [&mut owner_app, &mut bob_app, &mut carol_app];
    run("every name and rule", everyone, |apps| {
        apps.iter().all(|app| {
            let is =
                |(id, name): &(&PublicKey, &str)| app.engine.called(id).as_deref() == Some(*name);
            let c = app.engine.shown_community().unwrap();
            let rules = c.automod.unwrap_or_default();
            called.iter().all(is) && rules.iter().any(|r| r.name == rule)
        })
    })
    .await;

    let kept: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT entry FROM governance_log UNION ALL SELECT signed FROM account_steps",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    for word in called.iter().map(|(_, name)| *name).chain([rule, term]) {
        let holds = |bytes: &Vec<u8>| bytes.windows(word.len()).any(|w| w == word.as_bytes());
        assert!(!kept.iter().any(holds), "{word}");
    }
}
