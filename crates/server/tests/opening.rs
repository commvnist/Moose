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
use moose_client::Notice;
use moose_core::community::sign_vouch;
use moose_core::encryption::GroupMode;
use moose_core::permissions::Permissions;

/// Mallory manages roles, and can't see #plans.
#[tokio::test]
async fn opening_a_channel_unseen_is_refused_and_passed_on_stops_no_one() {
    let (server, owner, mut owner_app, general) =
        set_up(|c| c.group_mode = GroupMode::PerChannel).await;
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
    let view = |allow, deny| {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(plans)),
            subject: Some(pb::set_overwrite::Subject::Role(0)),
            allow,
            deny,
        })
    };
    let closed = view(0, Permissions::VIEW_CHANNEL.0);
    let entry = admin.entry(&owner.identity, closed).await;
    let head = admin.submit(entry).await.unwrap().sequence;
    let everyone = [&mut owner_app, &mut mallory_app, &mut bob_app];
    run("the log", everyone, |apps| {
        apps.iter().all(|a| a.head() == head)
    })
    .await;

    // As an app from before the rule sends it, and as one passes it on.
    let opening = view(Permissions::VIEW_CHANNEL.0, 0);
    let opening = admin.entry(&mallory.identity, opening).await;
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
