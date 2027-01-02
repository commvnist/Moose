//! Names of channels and categories, and why somebody was banned, go only to
//! who may see them: against a real server and the apps of those in it.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

#[path = "common/app.rs"]
mod app;
mod common;

use std::time::Duration;

use app::*;
use common::*;
use moose_client::Engine;
use moose_core::names::{self, Field, PLACEHOLDER};
use moose_core::permissions::Permissions;
use pb::set_overwrite::{Subject, Target};

fn category(name: &str) -> Change {
    Change::CreateCategory(pb::CreateCategory {
        name: name.into(),
        ..Default::default()
    })
}

fn channel_in(category: u64, name: &str) -> Change {
    Change::CreateChannel(pb::CreateChannel {
        name: name.into(),
        category,
        ..Default::default()
    })
}

fn renamed(channel: u64, name: &str) -> Change {
    Change::EditChannel(pb::EditChannel {
        channel,
        name: Some(name.into()),
        ..Default::default()
    })
}

/// Whether `who`, or everyone, may see what `target` is.
fn sight(target: Target, who: Option<&Person>, may: bool) -> Change {
    let view = Permissions::VIEW_CHANNEL.0;
    let (allow, deny) = if may { (view, 0) } else { (0, view) };
    let member = |who: &Person| Subject::Member(who.id().to_vec());
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(target),
        subject: Some(who.map_or(Subject::Role(0), member)),
        allow,
        deny,
    })
}

/// What `app` shows the channels and categories as.
fn shown(app: &App) -> Vec<String> {
    let c = app.engine.shown_community().unwrap();
    let categories = c.categories.values().map(|c| c.name.clone());
    categories
        .chain(c.channels.values().map(|c| c.name.clone()))
        .collect()
}

fn shows(app: &App, name: &str) -> bool {
    shown(app).iter().any(|shown| shown == name)
}

/// The owner makes `change`, and every app of `apps` has it; its sequence.
async fn change(apps: [&mut App; 2], change: Change) -> u64 {
    let [owner, other] = apps;
    let (before, now) = (owner.head(), owner.clock());
    assert!(owner.engine.change(change, now));
    run("the change", [owner, other], |a| {
        a.iter().all(|a| a.head() > before)
    })
    .await;
    owner.head()
}

/// The hashes that the log `app` holds has at `place`.
fn hashes(app: &App, place: u64) -> Vec<Vec<u8>> {
    let hashes = app.engine.community().unwrap().hashes_at(place);
    hashes.into_iter().map(|(_, hash)| hash.to_vec()).collect()
}

async fn asked(client: &mut Client, hashes: Vec<Vec<u8>>) -> Vec<pb::SealedName> {
    match client
        .request(Request::GetNames(pb::GetNames { hashes }))
        .await
    {
        Ok(Reply::Names(names)) => names.names,
        other => panic!("unexpected reply {other:?}"),
    }
}

async fn stored(server: &TestServer) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM log_names")
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

/// The community, with Bob in it and a channel "salaries" in a category
/// "board" that only the owner sees.
struct Hidden {
    server: TestServer,
    person: Person,
    owner: App,
    bob: Person,
    bob_app: App,
    board: u64,
    salaries: u64,
}

async fn hidden() -> Hidden {
    let (server, person, mut owner, general) = set_up(|_| ()).await;
    let bob = Person::new();
    let mut bob_app = App::joining(&server, &bob).await;
    run("Bob joined", [&mut owner, &mut bob_app], |a| {
        let all = |a: &App| a.engine.community().is_some_and(|c| c.members.len() == 2);
        a.iter().all(|a| all(a))
    })
    .await;
    // With it goes the key of the names.
    say(&mut owner, general, "hello", [&mut bob_app]).await;
    let board = change([&mut owner, &mut bob_app], category("board")).await;
    let closed = sight(Target::Category(board), None, false);
    change([&mut owner, &mut bob_app], closed).await;
    let salaries = channel_in(board, "salaries");
    let salaries = change([&mut owner, &mut bob_app], salaries).await;
    Hidden {
        server,
        person,
        owner,
        bob,
        bob_app,
        board,
        salaries,
    }
}

#[tokio::test]
async fn hidden_channel_name_is_not_sent() {
    let mut h = hidden().await;
    run_for(Duration::from_millis(300), [&mut h.owner, &mut h.bob_app]).await;
    assert!(shows(&h.owner, "salaries") && shows(&h.owner, "board"));
    // Bob's app was given neither name, though the category's while he saw it
    // would have been; he holds the key that opens both.
    assert!(shows(&h.bob_app, "general") && !shows(&h.bob_app, "salaries"));
    let kept = |app: &App, place| {
        let mut all = app.engine.names_keys().all_sealed();
        all.any(|(of, _)| of == place)
    };
    assert!(kept(&h.owner, h.salaries) && !kept(&h.bob_app, h.salaries));

    // A modified app, which asks for the hashes it finds in the log, and reads
    // that from its start.
    let mut bob = Client::login(&h.server, &h.bob).await.0;
    let wants = [hashes(&h.bob_app, h.board), hashes(&h.bob_app, h.salaries)].concat();
    assert_eq!(wants.len(), 2);
    assert_eq!(asked(&mut bob, wants.clone()).await, []);
    let page = bob
        .request(Request::GetEntries(pb::GetEntries {
            from_start: true,
            ..Default::default()
        }))
        .await;
    let Ok(Reply::Entries(page)) = page else {
        panic!("unexpected reply {page:?}");
    };
    assert!(!page.entries.is_empty());
    let secret = [h.board, h.salaries];
    assert!(page.names.iter().all(|name| !secret.contains(&name.place)));

    // He can't have it by a channel of his own either: a hash that he writes
    // there has to come with its name.
    let allowed = Change::CreateRole(pb::CreateRole {
        name: "Makers".into(),
        permissions: Permissions::MANAGE_CHANNELS.0,
        ..Default::default()
    });
    let makers = change([&mut h.owner, &mut h.bob_app], allowed).await;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: h.bob.id().to_vec(),
        roles: vec![makers],
    });
    change([&mut h.owner, &mut h.bob_app], given).await;
    let copied = Change::CreateChannel(pb::CreateChannel {
        name: PLACEHOLDER.into(),
        name_hash: hashes(&h.bob_app, h.salaries).remove(0),
        ..Default::default()
    });
    let entry = bob.entry(h.bob.signer(), copied).await;
    assert!(bob.submit(entry).await.is_err());
    // Now he may add to the category, and has its name alone.
    let named = asked(&mut bob, wants).await;
    let places: Vec<u64> = named.iter().map(|name| name.place).collect();
    assert_eq!(places, [h.board]);
}

#[tokio::test]
async fn gaining_sight_brings_the_name() {
    let mut h = hidden().await;
    let opened = sight(Target::Channel(h.salaries), Some(&h.bob), true);
    change([&mut h.owner, &mut h.bob_app], opened).await;
    run("the names", [&mut h.owner, &mut h.bob_app], |[_, bob]| {
        shows(bob, "salaries") && shows(bob, "board")
    })
    .await;
    // From then on they come with each change, and no more once he is out.
    let pay = renamed(h.salaries, "pay");
    change([&mut h.owner, &mut h.bob_app], pay).await;
    run("the next name", [&mut h.owner, &mut h.bob_app], |[_, b]| {
        shows(b, "pay")
    })
    .await;
    let closed = sight(Target::Channel(h.salaries), Some(&h.bob), false);
    change([&mut h.owner, &mut h.bob_app], closed).await;
    let raises = renamed(h.salaries, "raises");
    change([&mut h.owner, &mut h.bob_app], raises).await;
    run_for(Duration::from_millis(300), [&mut h.owner, &mut h.bob_app]).await;
    assert!(shows(&h.owner, "raises") && !shows(&h.bob_app, "raises"));
    let mut bob = Client::login(&h.server, &h.bob).await.0;
    let wants = hashes(&h.owner, h.salaries);
    assert_eq!(asked(&mut bob, wants).await, []);
}

#[tokio::test]
async fn name_must_match_its_hash() {
    let (server, owner, mut client) = founded().await;
    let name = |of: &[u8]| names::seal(&[7; 32], Field::ChannelName, of);
    let (right, wrong) = (name(b"plans"), name(b"plans"));
    let create = |hash: &[u8]| {
        Change::CreateChannel(pb::CreateChannel {
            name: PLACEHOLDER.into(),
            name_hash: hash.to_vec(),
            ..Default::default()
        })
    };
    let hash = names::hash_of(&right);
    let entry = client.entry(owner.signer(), create(&hash)).await;
    for brought in [
        vec![],
        vec![wrong.clone()],
        vec![right.clone(), wrong],
        vec![names::seal(&[7; 32], Field::ChannelTopic, &[b'x'; 4096])],
    ] {
        let refused = client.submit_naming(entry.clone(), brought.clone()).await;
        assert!(refused.is_err(), "{} names", brought.len());
    }
    let long = vec![7; 4096];
    let too_long = create(&names::hash_of(&long));
    let too_long = client.entry(owner.signer(), too_long).await;
    assert!(client.submit_naming(too_long, vec![long]).await.is_err());
    assert_eq!(stored(&server).await, 0);

    client
        .submit_naming(entry, vec![right.clone()])
        .await
        .unwrap();
    let named = asked(&mut client, vec![hash.to_vec()]).await;
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].sealed, right);
}

#[tokio::test]
async fn renamed_name_is_gone() {
    let mut h = hidden().await;
    let (old, before) = (hashes(&h.owner, h.salaries), stored(&h.server).await);
    change([&mut h.owner, &mut h.bob_app], renamed(h.salaries, "pay")).await;
    let mut owner = Client::login(&h.server, &h.person).await.0;
    assert_eq!(asked(&mut owner, old).await, []);
    let new = hashes(&h.owner, h.salaries);
    assert_eq!(asked(&mut owner, new).await.len(), 1);
    assert_eq!(stored(&h.server).await, before);
    // With the channel goes its name.
    let deleted = Change::DeleteChannel(pb::DeleteChannel {
        channel: h.salaries,
    });
    change([&mut h.owner, &mut h.bob_app], deleted).await;
    assert_eq!(stored(&h.server).await, before - 1);
}

/// The server has the log and none of the names, as one that lost them: who
/// has them gives them, and who may see them gets them.
#[tokio::test]
async fn names_come_back_after_restore() {
    let mut h = hidden().await;
    // Bob's app from before the channel everyone sees.
    let bobs = h.bob_app.engine.snapshot();
    change([&mut h.owner, &mut h.bob_app], channel_in(0, "plans")).await;
    let owners = h.owner.engine.snapshot();
    let before = stored(&h.server).await;
    drop((h.owner, h.bob_app));
    let server = h
        .server
        .restart_after(async |db| {
            let all = sqlx::query("DELETE FROM log_names");
            all.execute(db).await.unwrap();
        })
        .await;
    let bobs = Engine::restore(&bobs, DOMAIN).unwrap();
    let mut bob_app = App::connect(&server, bobs, 0).await;
    run("the log", [&mut bob_app], |[a]| a.head() > h.salaries).await;
    assert!(!shows(&bob_app, "plans"));
    // The owner's app kept them with what it saves.
    let owners = Engine::restore(&owners, DOMAIN).unwrap();
    let mut owner = App::connect(&server, owners, 0).await;
    run("the names", [&mut owner, &mut bob_app], |[owner, bob]| {
        shows(owner, "salaries") && shows(bob, "plans")
    })
    .await;
    assert!(!shows(&bob_app, "salaries"));
    assert_eq!(stored(&server).await, before);
}

/// Why somebody was banned is for who may ban, or open the audit log.
#[tokio::test]
async fn a_reason_goes_to_who_may_lift_the_ban() {
    let mut h = hidden().await;
    let gone = Person::new();
    let ban = Change::Ban(pb::Ban {
        member: gone.id().to_vec(),
        reason: "spam".into(),
        ..Default::default()
    });
    change([&mut h.owner, &mut h.bob_app], ban).await;
    let why = |app: &App| app.engine.shown_community().unwrap().bans[&gone.id()].clone();
    run_for(Duration::from_millis(300), [&mut h.owner, &mut h.bob_app]).await;
    assert_eq!(why(&h.owner), "spam");
    assert_eq!(why(&h.bob_app), PLACEHOLDER);
    let role = Change::CreateRole(pb::CreateRole {
        name: "Mods".into(),
        permissions: Permissions::BAN_MEMBERS.0,
        ..Default::default()
    });
    let mods = change([&mut h.owner, &mut h.bob_app], role).await;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: h.bob.id().to_vec(),
        roles: vec![mods],
    });
    change([&mut h.owner, &mut h.bob_app], given).await;
    run("the reason", [&mut h.owner, &mut h.bob_app], |[_, bob]| {
        why(bob) == "spam"
    })
    .await;
}
