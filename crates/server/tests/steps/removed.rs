//! A device that its account took off.

use super::*;
use moose_core::inbox::{Kind, SEALED_BYTES, sign_item};

/// With everything that it kept: its key, the chain and the secrets from
/// before, its session and the password from before.
#[tokio::test]
async fn removed_device_cannot_return() {
    let here = Here::new().await;
    let (http, server) = (&here.http, &here.server);
    let mut ada = here.at_two("ada").await;
    let bob = here.member().await;
    let mut open = here.client(&ada.phone).await;
    let off = [ada.phone_key()];
    take_off(http, &ada.token, &mut ada.laptop, &off, "new").await;
    assert!(open.closes().await, "its connection");
    here.logged(&ada.laptop).await;
    let (was, held) = (&ada.phone, ada.laptop.state.clone());

    // Its session, its key and the password.
    let steps = json!({ "steps": steps_of(was, 1), "devices": {} });
    for reply in [
        http.get_as("/v1/account/me", &ada.phones).await,
        http.get_as("/v1/account/vault", &ada.phones).await,
        http.post_json_as("/v1/account/steps", &ada.phones, steps)
            .await,
        password_login(http, "ada", "pw").await,
    ] {
        assert_eq!(reply.status, 401, "{reply:?}");
    }
    let reply = sign_in(http, was).await;
    assert_eq!((reply.status, reply.code()), (403, "DEVICE_REVOKED"));

    // What it can sign: on the chain of now it lists itself again, or another
    // device; on that of before, another device, and a renewal by the old
    // password that takes the laptop off.
    let knows = ada.laptop.on(&was.device);
    let tablet = SigningKey::generate();
    let lists = |who: &Person, new: &SigningKey| {
        who.draft(&who.device, None, |draft| {
            adding(draft, new, "phone", &who.secrets)
        })
    };
    let refusals = [lists(&knows, &knows.device), lists(&knows, &tablet)];
    let mut lets_in = was.clone();
    let parted = lists(&lets_in, &tablet);
    lets_in.take(parted);
    let mut renews = was.clone();
    renews.remove(&ada.laptop.device.public());
    for step in &refusals {
        for door in [Door::Give, Door::SignIn, Door::Entry] {
            let done = here.brought(door, &bob, &knows, step).await;
            assert_eq!(done, door.refused("NOT_PERMITTED"), "{door:?}");
        }
        let account = Change::Account(followed_by(&knows, std::slice::from_ref(step)));
        assert!(here.relays(&bob, &knows, account).await.is_err());
    }
    // Every device that such a chain lists is told how the account is.
    for (who, steps) in [
        (was.clone(), vec![]),
        (was.clone(), was.state.signed()),
        (was.clone(), renews.state.signed()),
        (lets_in.clone(), lets_in.state.signed()),
        (lets_in.on(&tablet), lets_in.state.signed()),
    ] {
        let (_, ready) = Client::login_giving(server, &who, steps).await;
        let refused = ready.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::DeviceRevoked);
        assert_eq!(refused.account.unwrap(), ada.laptop.account());
    }
    for chain in [&lets_in, &renews] {
        // Who gives them hears what they lack.
        let given = here.client(&bob).await.give_steps(chain.account()).await;
        let lacks = held.signed_after(was.state.steps().len());
        assert_eq!(given.unwrap().steps, lacks);
        assert!(here.submits(chain, chain.steps()).await.is_err());
        assert!(here.relays(&bob, chain, chain.steps()).await.is_err());
    }

    // Anything else it signs.
    let change = invite(b"by the phone");
    assert_eq!(
        here.submits(was, change.clone()).await,
        refused("NOT_PERMITTED")
    );
    let relayed = here.relays(&bob, was, change).await;
    assert_eq!(relayed, refused("NOT_PERMITTED"));
    make_home_account(server, &bob, "bob").await;
    let (kind, sealed) = (Kind::FriendRequest, vec![7; SEALED_BYTES]);
    let item = sign_item(was.signer(), [1; 16], bob.id(), now(), kind, sealed);
    let item = json!({ "item": b64(item.encode_to_vec()) });
    let bobs = format!("/v1/inbox/{}", b64(bob.id().to_vec()));
    let posted = http.post(&bobs, item).await;
    assert_eq!((posted.status, posted.code()), (403, "NOT_PERMITTED"));

    assert_eq!(here.held(was).await.head(), held.head());
    let listed = server.app.community.inspect(|c| {
        let lists = |device: &SigningKey| c.lists_device(&was.id(), &device.public());
        (
            lists(&ada.laptop.device),
            lists(&was.device),
            lists(&tablet),
        )
    });
    assert_eq!(listed.await, Some((true, false, false)));
    here.client(&ada.laptop).await.head().await;
}

/// The server's own list is the newest: a log learns of a removal only once
/// a device of the account tells it.
#[tokio::test]
async fn an_entry_of_a_device_taken_off_is_refused_though_the_log_still_lists_it() {
    let here = Here::new().await;
    let mut ada = here.at_two("ada").await;
    let off = [ada.phone_key()];
    take_off(&here.http, &ada.token, &mut ada.laptop, &off, "new").await;
    let id = ada.phone.id();
    let lists = here
        .server
        .app
        .community
        .inspect(|c| c.lists_device(&id, &off[0]));
    assert_eq!(lists.await, Some(true), "precondition: the log is behind");

    let leaves = || Change::Leave(pb::Leave::default());
    let refusal = here.submits(&ada.phone, leaves()).await;
    assert_eq!(refusal, refused("NOT_PERMITTED"));
    let bob = here.member().await;
    let head = here.server.app.community.head().await.unwrap();
    let relayed = here.relays(&bob, &ada.phone, leaves()).await;
    assert_eq!(relayed, refused("RATE_LIMITED"), "by somebody else either");
    // With the steps that list it, as another device of theirs would.
    let refusal = here.submits(&ada.phone, ada.phone.steps()).await;
    assert!(refusal.is_err());
    assert_eq!(here.server.app.community.head().await.unwrap(), head);
    assert_eq!(here.submits(&ada.laptop, leaves()).await, Ok(()));
}
