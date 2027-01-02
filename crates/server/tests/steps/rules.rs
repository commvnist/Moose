//! What no step does, whoever brings it: take another device off without the
//! password or the recovery key, let a device in that didn't agree, or come
//! without end.

use super::*;
use moose_core::chain::consent;
use moose_core::community::sign_card;

#[tokio::test]
async fn removal_without_a_way_is_refused() {
    let here = Here::new().await;
    let alone = |laptop: &Person, phone: &Person| {
        let off = phone.device.public();
        laptop.draft(&laptop.device, None, |draft| draft.remove(&off))
    };
    each_refused(here.at_each_door(now(), alone).await, "NOT_PERMITTED");
    // A way approves it, and the phone keeps the keys to all that is there.
    let with_old_keys = |laptop: &Person, phone: &Person| {
        let off = phone.device.public();
        let way = same_key(&laptop.password);
        laptop.draft(&laptop.device, Some(&way), |draft| draft.remove(&off))
    };
    let all = here.at_each_door(now(), with_old_keys).await;
    each_refused(all, "NOT_PERMITTED");
    // Approved by a way that isn't the account's.
    let by_another = |laptop: &Person, phone: &Person| {
        let off = phone.device.public();
        let way = SigningKey::generate();
        laptop.draft(&laptop.device, Some(&way), |draft| draft.remove(&off))
    };
    let all = here.at_each_door(now(), by_another).await;
    each_refused(all, "NOT_PERMITTED");

    // One renewal does it at once.
    let mut ada = here.at_two("ada").await;
    let mut open = here.client(&ada.phone).await;
    let off = [ada.phone_key()];
    take_off(&here.http, &ada.token, &mut ada.laptop, &off, "new").await;
    assert!(open.closes().await);
    assert_eq!(me(&here.http, &ada.phones).await, 401);
}

#[tokio::test]
async fn device_without_consent_is_refused() {
    let here = Here::new().await;
    // Agreed to by another key, and by the device to another account.
    for of_another_account in [false, true] {
        let lists = |laptop: &Person, _: &Person| {
            let tablet = SigningKey::generate();
            let agreed = match of_another_account {
                true => consent(&Person::new().id(), &tablet),
                false => consent(&laptop.id(), &SigningKey::generate()),
            };
            laptop.draft(&laptop.device, None, |draft| {
                draft.add(&tablet.public(), agreed, vec![1], pb::DeviceKind::App)
            })
        };
        let all = here.at_each_door(now(), lists).await;
        each_refused(all, "BAD_SIGNATURE");
    }
}

/// A stolen device doesn't use up what an account may ever change. The person
/// gets it off all the same.
#[tokio::test]
async fn too_many_steps_a_day_without_a_way_are_refused_and_a_renewal_is_not() {
    let here = Here::new().await;
    let mut ada = here.at_two("ada").await;
    let (http, token) = (&here.http, ada.token.clone());
    // Their phone was the first.
    for n in 2..=20 {
        ada.laptop.rename(&format!("Ada {n}"));
        let sent = send_newest(http, &token, &ada.laptop, &[]).await;
        assert_eq!(sent.status, 204, "{n}: {sent:?}");
    }
    let bob = here.member().await;
    let laptop = &ada.laptop;
    let more = laptop.draft(&laptop.device, None, |draft| draft.display_name("More"));
    for door in [Door::Steps, Door::Give, Door::SignIn, Door::Entry] {
        let done = here.brought(door, &bob, &ada.laptop, &more).await;
        let code = refused("RATE_LIMITED");
        assert_eq!(done, code, "{door:?}");
    }
    let token = session(http, &ada.laptop).await;
    let off = [ada.phone_key()];
    take_off(http, &token, &mut ada.laptop, &off, "new").await;
    assert_eq!(me(http, &ada.phones).await, 401);
    // What a way approves isn't counted, and what it doesn't still is.
    let laptop = &ada.laptop;
    let way = same_key(&laptop.password);
    let change = |draft: StepDraft| draft.display_name("More");
    let refusal = laptop.draft(&laptop.device, None, change);
    let taken = laptop.draft(&laptop.device, Some(&way), change);
    let done = here.brought(Door::Steps, &bob, laptop, &refusal).await;
    assert_eq!(done, refused("RATE_LIMITED"));
    let done = here.brought(Door::Steps, &bob, laptop, &taken).await;
    assert_eq!(done, Ok(()));
}

/// A bot has no password and no recovery key. So none of its devices takes
/// another off, and none of what a person's ways do is open to it.
#[tokio::test]
async fn bot_has_no_grave_rights() {
    let here = Here::with(|c| c.bots = true).await;
    let mut bot = Person::bot();
    let card = sign_card(&bot.device, bot.state.signed(), "Weather", [7; 32], &[]);
    let add = Change::AddBot(pb::AddBot {
        card: Some(card),
        ..Default::default()
    });
    assert_eq!(here.submits(&here.owner, add).await, Ok(()));
    let second = SigningKey::generate();
    let agreed = consent(&bot.id(), &second);
    let step = bot.draft(&bot.device, None, |draft| {
        draft.add(&second.public(), agreed, vec![], pb::DeviceKind::Bot)
    });
    bot.take(step);
    let given = Client::login_giving(&here.server, &bot, bot.state.signed()).await;
    given.1.unwrap();

    let (bob, way) = (here.member().await, same_key(&bot.password));
    let recovery = bot.recovery.signing_key();
    let second = second.public();
    let secrets = Person::new().renew(&[]);
    let secrets = pb::AccountStep::decode(secrets.body.as_slice()).unwrap();
    assert!(secrets.secrets.is_some());
    let forged: [(&str, Signed); 5] = [
        (
            "alone",
            bot.draft(&bot.device, None, |draft| draft.remove(&second)),
        ),
        (
            "by a key it names as its password",
            bot.draft(&bot.device, Some(&way), |draft| draft.remove(&second)),
        ),
        (
            "a password",
            bot.draft(&bot.device, None, |draft| draft.password(&way)),
        ),
        (
            "a recovery key",
            bot.draft(&bot.device, None, |draft| draft.recovery(&recovery)),
        ),
        (
            "secrets",
            bot.draft(&bot.device, None, |draft| {
                draft.secrets(&moose_core::chain::Secrets {
                    seal_key: [3; 32],
                    vault_id: [1; 16],
                    kept: [2; 32],
                })
            }),
        ),
    ];
    for (what, step) in &forged {
        for door in [Door::Give, Door::SignIn, Door::Entry] {
            let done = here.brought(door, &bob, &bot, step).await;
            assert!(done.is_err(), "{what}, {door:?}");
            assert_eq!(here.held(&bot).await.head(), bot.state.head());
        }
    }

    // Nor has it a session, by which a person's requests go.
    let http = &here.http;
    let refusal = sign_in(http, &bot).await;
    assert_eq!((refusal.status, refusal.code()), (404, "NOT_FOUND"));
    let registering = Registering::begin(http, "weather", "pw", invited(CODE)).await;
    let registering = registering.unwrap_or_else(|e| panic!("{e:?}"));
    let mut account = new_account(&registering.person());
    account["steps"] = json!(steps_of(&bot, 0));
    let refusal = registering.finish(http, account).await;
    assert_eq!(refusal.status, 400, "{refusal:?}");
    let mut again = bot.clone();
    again.kept = registering.person().kept;
    let refusal = made_again(http, &again, json!({})).await;
    assert!((400..404).contains(&refusal.status), "{refusal:?}");
    let named: i64 =
        sqlx::query_scalar("SELECT count(*) FROM home_accounts WHERE identity_key = $1")
            .bind(bot.id().to_vec())
            .fetch_one(&here.server.pool)
            .await
            .unwrap();
    assert_eq!(named, 0);
}
