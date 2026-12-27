//! Changes that would let people into a channel their author can't see,
//! against a real server and the apps of other members.
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says.

#[path = "common/app.rs"]
mod app;
mod common;

use std::time::Duration;

use app::*;
use common::*;
use moose_client::{Engine, Event, HOLDS_OPENED, Notice};
use moose_core::community::sign_vouch;
use moose_core::encryption::GroupMode;
use moose_core::permissions::Permissions;

/// #plans, which only the owner sees, and Mallory, who manages roles.
struct Plans {
    server: TestServer,
    owner: Person,
    mallory: Person,
    bob: Person,
    owner_app: App,
    mallory_app: App,
    bob_app: App,
    general: u64,
    plans: u64,
    head: u64,
}

fn view(channel: u64, allow: bool) -> Change {
    let view = Permissions::VIEW_CHANNEL.0;
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Role(0)),
        allow: if allow { view } else { 0 },
        deny: if allow { 0 } else { view },
    })
}

async fn with_plans() -> Plans {
    let (server, owner, mut owner_app, general) = set_up(|c| {
        c.group_mode = GroupMode::PerChannel;
        // No LiveKit answers: a call's group needs only the settings.
        c.livekit = Some(moose_server::config::LiveKitConfig {
            public_url: "ws://127.0.0.1:9".into(),
            api_url: "http://127.0.0.1:9".into(),
            api_key: "moose".into(),
            api_secret: "a-test-secret-of-at-least-32-chars".into(),
        });
    })
    .await;
    let (mallory, bob) = (Person::new(), Person::new());
    let mut mallory_app = App::joining(&server, &mallory).await;
    let mut bob_app = App::joining(&server, &bob).await;
    let everyone = [&mut owner_app, &mut mallory_app, &mut bob_app];
    run("both joined", everyone, |apps| {
        apps.iter()
            .all(|a| a.engine.community().is_some_and(|c| c.members.len() == 3))
    })
    .await;
    say(
        &mut owner_app,
        general,
        "hello",
        [&mut mallory_app, &mut bob_app],
    )
    .await;

    let mut admin = Client::login(&server, &owner).await.0;
    let role = Change::CreateRole(pb::CreateRole {
        name: "Keepers".into(),
        permissions: Permissions::MANAGE_ROLES.0,
        ..Default::default()
    });
    let entry = admin.entry(&owner.identity, role).await;
    let keepers = admin.submit(entry).await.unwrap().sequence;
    let given = Change::SetMemberRoles(pb::SetMemberRoles {
        member: mallory.id().to_vec(),
        roles: vec![keepers],
    });
    let entry = admin.entry(&owner.identity, given).await;
    admin.submit(entry).await.unwrap();
    let plans = Change::CreateChannel(pb::CreateChannel {
        name: "plans".into(),
        ..Default::default()
    });
    let entry = admin.entry(&owner.identity, plans).await;
    let plans = admin.submit(entry).await.unwrap().sequence;
    let entry = admin.entry(&owner.identity, view(plans, false)).await;
    let head = admin.submit(entry).await.unwrap().sequence;
    let everyone = [&mut owner_app, &mut mallory_app, &mut bob_app];
    run("the log", everyone, |apps| {
        apps.iter().all(|a| a.head() == head)
    })
    .await;
    Plans {
        server,
        owner,
        mallory,
        bob,
        owner_app,
        mallory_app,
        bob_app,
        general,
        plans,
        head,
    }
}

#[tokio::test]
async fn opening_a_channel_unseen_is_refused_and_passed_on_stops_no_one() {
    let Plans {
        server,
        owner,
        mallory,
        bob,
        mut owner_app,
        mut mallory_app,
        mut bob_app,
        general,
        plans,
        head,
    } = with_plans().await;
    let mut admin = Client::login(&server, &owner).await.0;

    // As an app from before the rule sends it, and as one passes it on.
    let opening = admin.entry(&mallory.identity, view(plans, true)).await;
    let mut raw = Client::login(&server, &mallory).await.0;
    let refused = raw.submit(opening.clone()).await.unwrap_err();
    assert!(
        refused.message.contains("a channel you can't see"),
        "{refused:?}"
    );
    let community = bob_app.engine.community().unwrap();
    let hash = entry_hash(&opening);
    let relay = pb::Relay {
        attester: bob.id().to_vec(),
        attestation: Some(sign_vouch(&bob.identity, community, head + 1, hash, now())),
    };
    let mut raw = Client::login(&server, &bob).await.0;
    // Put off: apps from before the rule take a refusal of what they pass on
    // for a server hiding changes.
    let waits = raw.relay(opening.clone(), relay).await.unwrap_err();
    assert_eq!(code(&waits), ErrorCode::RateLimited, "{waits:?}");

    // Mallory's app holds it all the same, and names it in a text.
    mallory_app.announce(&opening);
    assert_eq!(mallory_app.head(), head + 1);
    say(&mut mallory_app, general, "see this", [&mut bob_app]).await;
    run_for(Duration::from_secs(5), [&mut mallory_app, &mut bob_app]).await;
    assert_eq!((bob_app.given_back(), bob_app.head()), (0, head));
    say(&mut bob_app, general, "still here", [&mut owner_app]).await;
    assert!(!bob_app.told(&Notice::HidingChanges));
    assert_eq!(admin.head().await.sequence, head);
}

/// `app` as it stands, connected anew.
async fn again(server: &TestServer, app: App) -> App {
    let engine = Engine::restore(&app.engine.snapshot(), DOMAIN).unwrap();
    App::connect(server, engine, 0).await
}

/// [`with_plans`] at a server that took Mallory's entry opening #plans to
/// everybody, as one that doesn't keep the rule does; the owner then writes
/// there.
async fn opened() -> Plans {
    let mut p = with_plans().await;
    p.owner_app.say(p.plans, "before");
    run("the first text", [&mut p.owner_app], |[a]| {
        a.heard("before")
    })
    .await;
    let plans = p.plans;
    p = let_in(p, plans).await;

    p.owner_app.say(plans, "secret");
    // Other channels go on.
    say(&mut p.owner_app, p.general, "lunch?", [&mut p.bob_app]).await;
    p.owner_app = again(&p.server, p.owner_app).await;
    let everyone = [&mut p.owner_app, &mut p.mallory_app, &mut p.bob_app];
    run_for(Duration::from_secs(5), everyone).await;
    for app in [&p.owner_app, &p.mallory_app, &p.bob_app] {
        assert!(!app.heard("secret"));
    }
    // Nor does the owner's app give them the keys of what was said before.
    assert!(!p.mallory_app.heard("before") && !p.bob_app.heard("before"));
    p
}

/// The server takes Mallory's entry opening `channel` to everybody, and starts
/// anew.
async fn let_in(mut p: Plans, channel: u64) -> Plans {
    let mut admin = Client::login(&p.server, &p.owner).await.0;
    let opening = admin.entry(&p.mallory.identity, view(channel, true)).await;
    drop(admin);
    sqlx::query("INSERT INTO governance_log (space, sequence, hash, entry) VALUES (0, $1, $2, $3)")
        .bind(p.head as i64 + 1)
        .bind(entry_hash(&opening).to_vec())
        .bind(opening.encode_to_vec())
        .execute(&p.server.pool)
        .await
        .unwrap();
    p.server = p.server.restart_with(|_| ()).await;
    p.head += 1;
    p.owner_app = again(&p.server, p.owner_app).await;
    p.mallory_app = again(&p.server, p.mallory_app).await;
    p.bob_app = again(&p.server, p.bob_app).await;
    let head = p.head;
    let everyone = [&mut p.owner_app, &mut p.mallory_app, &mut p.bob_app];
    run("the opening", everyone, |apps| {
        apps.iter().all(|a| a.head() == head)
    })
    .await;
    if HOLDS_OPENED {
        let opening = p.owner_app.engine.opening(channel).unwrap();
        assert_eq!(opening.by, p.mallory.id());
    }
    p
}

#[tokio::test]
async fn what_is_written_in_a_channel_a_server_let_someone_open_waits_for_the_person() {
    if !HOLDS_OPENED {
        return;
    }
    let mut p = opened().await;
    let now = p.owner_app.clock();
    let mark = p.owner_app.engine.opening(p.plans).unwrap().mark();
    // A bot says so to whoever runs it: only where it has something to post.
    assert_eq!(p.owner_app.engine.texts_waiting(), [(p.plans, mark)]);
    assert_eq!(p.bob_app.engine.texts_waiting(), []);
    p.owner_app.engine.send_anyway(p.plans, mark, now);
    let both = [&mut p.owner_app, &mut p.bob_app];
    run("the text", both, |apps| {
        apps.iter().all(|a| a.heard("secret"))
    })
    .await;
    assert_eq!(p.owner_app.engine.texts_waiting(), []);
    // What was said before stays with who could see it, though Bob's app
    // asks for its keys.
    p.bob_app = again(&p.server, p.bob_app).await;
    run_for(Duration::from_secs(5), [&mut p.owner_app, &mut p.bob_app]).await;
    assert!(!p.bob_app.heard("before"));
}

#[tokio::test]
async fn what_waited_goes_on_once_the_owner_sets_who_sees_the_channel() {
    if !HOLDS_OPENED {
        return;
    }
    let mut p = opened().await;
    let mut admin = Client::login(&p.server, &p.owner).await.0;
    let entry = admin.entry(&p.owner.identity, view(p.plans, false)).await;
    admin.submit(entry).await.unwrap();
    let all = [&mut p.owner_app, &mut p.mallory_app, &mut p.bob_app];
    run("the text", all, |[owner, ..]| owner.heard("secret")).await;
    assert_eq!(p.owner_app.engine.opening(p.plans), None);
    let others = [&mut p.mallory_app, &mut p.bob_app];
    run_for(Duration::from_secs(5), others).await;
    assert!(!p.mallory_app.heard("secret") && !p.bob_app.heard("secret"));
}

/// The keys `app` was given last for the call in `channel`, by whose they are.
fn frame_keys(app: &App, channel: u64) -> Vec<(PublicKey, [u8; 16])> {
    let given = app.events.iter().rev().find_map(|e| match e {
        Event::CallKeys {
            channel: c, keys, ..
        } if *c == channel => Some(keys.iter().map(|k| (k.device, k.key)).collect()),
        _ => None,
    });
    given.unwrap_or_default()
}

/// The owner is alone in a call as somebody comes into it whom the server let
/// in: they never have the key the owner speaks with, and the owner's app
/// leaves within seconds.
#[tokio::test]
async fn a_call_is_left_once_somebody_a_server_let_in_joins_it() {
    if !HOLDS_OPENED {
        return;
    }
    let mut p = with_plans().await;
    let mut admin = Client::login(&p.server, &p.owner).await.0;
    let talks = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Voice.into(),
        name: "talks".into(),
        ..Default::default()
    });
    let entry = admin.entry(&p.owner.identity, talks).await;
    let talks = admin.submit(entry).await.unwrap().sequence;
    let entry = admin.entry(&p.owner.identity, view(talks, false)).await;
    p.head = admin.submit(entry).await.unwrap().sequence;
    drop(admin);
    let head = p.head;
    let everyone = [&mut p.owner_app, &mut p.mallory_app, &mut p.bob_app];
    run("the call's channel", everyone, |apps| {
        apps.iter().all(|a| a.head() == head)
    })
    .await;
    let mut p = let_in(p, talks).await;

    let (owner, mallory) = (&mut p.owner_app, &mut p.mallory_app);
    let (me, them) = (owner.engine.device_key(), mallory.engine.device_key());
    owner.engine.join_call(talks, "", owner.clock());
    owner.engine.call_room(talks, &[me], owner.clock());
    run_for(Duration::from_secs(1), [&mut *owner, &mut *mallory]).await;
    let mine = |app: &App| {
        let mut keys = frame_keys(app, talks).into_iter();
        keys.find(|(d, _)| *d == me).map(|(_, key)| key)
    };
    let spoken_with = mine(owner).unwrap();

    mallory.engine.join_call(talks, "", mallory.clock());
    mallory
        .engine
        .call_room(talks, &[me, them], mallory.clock());
    owner.engine.call_room(talks, &[me, them], owner.clock());
    let left = |app: &App| {
        let left = |e: &Event| matches!(e, Event::CallLeft { channel, .. } if *channel == talks);
        app.events.iter().any(left)
    };
    let began = std::time::Instant::now();
    while !left(owner) && began.elapsed() < Duration::from_secs(20) {
        run_for(Duration::from_millis(20), [&mut *owner, &mut *mallory]).await;
        assert_ne!(mine(mallory), Some(spoken_with));
    }
    println!("left after {:?}: {}", began.elapsed(), left(owner));
    assert!(left(owner), "still in the call with them");
    assert!(began.elapsed() < Duration::from_secs(5));
}
