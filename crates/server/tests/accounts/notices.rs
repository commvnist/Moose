//! What was done to an account, told to its other devices.

use super::*;
use moose_core::account::sign_notice_answer;

/// What the device signed in as `token` has yet to answer, of `kind`.
pub async fn told(http: &Http, token: &str, kind: &str) -> Vec<Value> {
    let reply = http.get_as("/v1/account/notices", token).await;
    assert_eq!(reply.status, 200, "{reply:?}");
    let mut told = reply.body["notices"].as_array().unwrap().clone();
    told.retain(|n| n["kind"] == kind);
    told
}

fn ids(told: &[Value]) -> Vec<i64> {
    told.iter().map(|n| n["id"].as_i64().unwrap()).collect()
}

/// Answers `ids` for the asking device alone.
async fn seen(http: &Http, token: &str, ids: &[i64]) {
    let path = "/v1/account/notices/seen";
    let reply = http.post_json_as(path, token, json!({ "ids": ids })).await;
    assert_eq!(reply.status, 204, "{reply:?}");
}

/// Answers `ids` with a signature of `by` over `signed`.
async fn answer(http: &Http, token: &str, by: &SigningKey, ids: &[i64], signed: &[i64]) -> u16 {
    let signature = sign_notice_answer(by, &here(), signed);
    let body = json!({ "ids": ids, "signature": b64(signature) });
    http.post_json_as("/v1/account/notices/seen", token, body)
        .await
        .status
}

/// Whoever learned a password can change it: every other device hears of it
/// until it answers for itself, however many others answered.
#[tokio::test]
async fn a_renewal_is_told_to_each_other_device_until_that_one_answers() {
    let two = Two::new().await;
    let http = &two.http;
    let mut owner = two.owner.clone();
    let (thief, thiefs) = come_by_password(http, "owner", "pw", &mut owner).await;
    let told = async |token: &str| told(http, token, "password").await;

    let guess = SigningKey::generate();
    let wrong = Renewing::begin_by(http, &thiefs, &thief, &guess, "new", |draft| draft).await;
    let refused = wrong.send(http, &thiefs).await;
    assert_eq!(refused.status, 403, "{refused:?}");
    assert!(told(&two.laptop).await.is_empty(), "nothing was changed");
    let mut thief = thief;
    change_password(http, &thiefs, &mut thief, "new").await;
    for token in [&two.laptop, &two.phone] {
        let notice = told(token).await;
        assert_eq!(notice.len(), 1);
        assert_eq!(notice[0]["by"], key_of(&thief.device));
        assert_eq!(notice[0]["device_key"], key_of(&thief.device));
    }
    assert!(told(&thiefs).await.is_empty());

    // The thief answers, signed and not, and so does the phone: each for
    // itself. A device that came since isn't told.
    let change = ids(&told(&two.laptop).await);
    seen(http, &thiefs, &change).await;
    let signed = answer(http, &thiefs, &thief.device, &change, &change).await;
    assert_eq!(signed, 204);
    assert_eq!(told(&two.phone).await.len(), 1);
    seen(http, &two.phone, &change).await;
    assert!(told(&two.phone).await.is_empty());
    let (_, later) = come_by_password(http, "owner", "new", &mut thief).await;
    assert!(told(&later).await.is_empty(), "since it came");

    // Nor is it forgotten as the device that did it leaves.
    let leaves = thief.draft(&thief.device, None, |draft| {
        draft.remove(&thief.device.public())
    });
    let sent = send_step(http, &thiefs, thief.id(), &leaves, Default::default()).await;
    assert_eq!(sent.status, 204, "{sent:?}");
    assert_eq!(told(&two.laptop).await.len(), 1);
    seen(http, &two.laptop, &change).await;
    assert!(told(&two.laptop).await.is_empty());
}

/// Whoever learned a password lets a device in without a word to the person it
/// belongs to, unless their devices are told and can take it off.
#[tokio::test]
async fn a_device_that_comes_is_told_to_the_others_and_taken_off_by_one() {
    let two = Two::new().await;
    let http = &two.http;
    let mut owner = two.owner.clone();
    let told = async |token: &str| told(http, token, "sign-in").await;
    let of_phone = told(&two.laptop).await;
    assert!(of_phone.is_empty(), "what it did itself");

    let (thief, thiefs) = come_by_password(http, "owner", "pw", &mut owner).await;
    for token in [&two.laptop, &two.phone] {
        let notice = told(token).await;
        assert_eq!(notice.len(), 1);
        assert_eq!(notice[0]["device_key"], key_of(&thief.device));
        assert_eq!(notice[0]["by"], key_of(&thief.device), "by the password");
    }
    assert!(
        told(&thiefs).await.is_empty(),
        "what it did, or came before"
    );
    // One let in by a device is that one's doing.
    let (tablet, _) = another_at(http, &two.laptop, &mut owner).await;
    let notice = told(&two.phone).await;
    assert_eq!(notice[0]["device_key"], key_of(&tablet.device));
    assert_eq!(notice[0]["by"], key_of(&owner.device));
    // A device that signs in again isn't told of.
    session(http, &two.at_phone).await;
    assert_eq!(told(&two.laptop).await.len(), 1);

    take_off(
        http,
        &two.laptop,
        &mut owner,
        &[thief.device.public()],
        "new",
    )
    .await;
    assert_eq!(home::me(http, &thiefs).await, 401);
    assert_eq!(password_login(http, "owner", "pw").await.status, 401);
}

/// One answer is enough for all of a person's devices, but not one of whoever
/// came, nor of whoever has a device's session without its key.
#[tokio::test]
async fn a_new_device_is_answered_for_all_by_one_listed_before_it_alone() {
    let two = Two::new().await;
    let http = &two.http;
    let mut owner = two.owner.clone();
    let told = async |token: &str| told(http, token, "sign-in").await;
    let (tablet, tablets) = come_by_password(http, "owner", "pw", &mut owner).await;
    let (_, _) = come_by_password(http, "owner", "pw", &mut owner).await;
    let both = ids(&told(&two.laptop).await);
    assert_eq!(both.len(), 2);
    let (of_last, of_tablet) = (both[0], both[1]);
    assert_eq!(ids(&told(&tablets).await), [of_last]);

    // The tablet doesn't answer for its own coming, but for what came after.
    let (laptop, phone) = (&two.owner.device, &two.at_phone.device);
    assert_eq!(
        answer(http, &tablets, &tablet.device, &both, &both).await,
        204
    );
    assert_eq!(ids(&told(&two.laptop).await), [of_tablet]);
    // Nor who has the phone's session and not its key, or an old signature.
    let (one, last) = (&[of_tablet], &[of_last]);
    let forged = answer(http, &two.phone, &tablet.device, one, one).await;
    assert_eq!(forged, 400);
    assert_eq!(answer(http, &two.phone, phone, one, last).await, 400);
    assert_eq!(ids(&told(&two.laptop).await), [of_tablet]);
    // Without a signature it is for the phone alone.
    seen(http, &two.phone, one).await;
    assert!(told(&two.phone).await.is_empty());
    assert_eq!(ids(&told(&two.laptop).await), [of_tablet]);
    // The phone was there before the tablet.
    assert_eq!(answer(http, &two.phone, phone, one, one).await, 204);
    assert!(told(&two.laptop).await.is_empty());

    // A renewal is still told to each.
    let mut tablet = tablet;
    tablet.state = owner.state.clone();
    change_password(http, &tablets, &mut tablet, "new").await;
    let change = ids(&self::told(http, &two.laptop, "password").await);
    assert_eq!(
        answer(http, &two.laptop, laptop, &change, &change).await,
        204
    );
    let left = self::told(http, &two.laptop, "password").await;
    assert!(left.is_empty());
    let phones = self::told(http, &two.phone, "password").await;
    assert_eq!(phones.len(), 1);
}

/// However many devices someone lets in, a renewal is still told.
#[tokio::test]
async fn many_new_devices_hide_no_renewal() {
    let two = Two::new().await;
    let http = &two.http;
    let mut owner = two.owner.clone();
    change_password(http, &two.laptop, &mut owner, "new").await;
    two.sql(
        "INSERT INTO account_notices (name, kind, step, by_device, device_key)
         SELECT 'owner', 'sign-in', 100 + n, 'x', 'x' FROM generate_series(1, 21) n",
    )
    .await;
    assert_eq!(told(http, &two.phone, "password").await.len(), 1);
    assert_eq!(told(http, &two.phone, "sign-in").await.len(), 20);
}

/// A device that comes back after months hears what was done meanwhile.
#[tokio::test]
async fn what_was_done_is_told_as_long_as_a_device_may_come_back() {
    let two = Two::new().await;
    let http = &two.http;
    let mut owner = two.owner.clone();
    change_password(http, &two.laptop, &mut owner, "new").await;
    two.sql("UPDATE account_notices SET at = now() - interval '170 days'")
        .await;
    change_password(http, &two.laptop, &mut owner, "newer").await;
    assert_eq!(told(http, &two.phone, "password").await.len(), 2);
    two.sql("UPDATE account_notices SET at = at - interval '11 days'")
        .await;
    assert_eq!(told(http, &two.phone, "password").await.len(), 1);
}
