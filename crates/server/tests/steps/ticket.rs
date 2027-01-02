//! What a password or a recovery key gives to a device that isn't on the
//! account yet: a ticket, to read what opens the vault and to send the one
//! step that lets the device in.

use super::*;

#[tokio::test]
async fn a_ticket_reads_the_vault_and_sends_one_step_and_no_more() {
    let here = Here::new().await;
    let (http, mut ada) = (&here.http, here.at_two("ada").await);
    let shown = password_login(http, "ada", "pw").await;
    assert_eq!(shown.status, 200, "{shown:?}");
    let ticket = shown.token();
    let vault = http.get_as("/v1/account/vault", &ticket).await;
    assert_eq!(vault.status, 200, "{vault:?}");
    for way in ["password", "recovery"] {
        assert!(vault.body["wraps"][way].is_string(), "{vault:?}");
    }
    assert!(vault.body["wraps"]["device"].is_null(), "{vault:?}");

    // All else is for a device of the account.
    for path in [
        "/v1/account/me",
        "/v1/account/sessions",
        "/v1/account/notices",
        "/v1/account/door",
        "/v1/account/settings",
        "/v1/inbox",
        "/v1/push/listen",
    ] {
        let refused = http.get_as(path, &ticket).await;
        assert_eq!(refused.status, 401, "{path}: {refused:?}");
    }
    let contact = format!("/v1/inbox/contacts/{}", b64(here.owner.id().to_vec()));
    for path in [
        "/v1/account/quiet",
        "/v1/account/device-lock/AAAAAAAAAAAAAAAAAAAAAA",
        "/v1/inbox/1",
        "/v1/push/subscription",
        &contact,
    ] {
        let refused = http.delete_as(path, &ticket).await;
        assert_eq!(refused.status, 401, "{path}: {refused:?}");
    }
    let (id, way) = (ada.laptop.id(), ada.laptop.recovery.signing_key());
    let delete = ordered(http, moose_core::ways::WayOrder::Delete, &way, &id).await;
    for (path, body) in [
        ("/v1/account/delete", delete),
        (
            "/v1/account/vault",
            json!({ "base": 1, "put": [piece("theirs")], "drop": [] }),
        ),
        ("/v1/account/notices/seen", json!({ "ids": [1] })),
        ("/v1/account/door", json!({ "door": "main" })),
        ("/v1/push/tokens", json!({})),
    ] {
        let refused = http.post_json_as(path, &ticket, body).await;
        assert_eq!(refused.status, 401, "{path}: {refused:?}");
    }
    let lock = json!({ "id": b64([1; 16]), "share": b64([1; 32]), "auths": [b64([1; 32])] });
    for (path, body) in [
        ("/v1/account/kept", last_renewal(&ada.laptop, 1, &VAULT)),
        ("/v1/account/quiet", json!({ "until": null })),
        ("/v1/account/device-lock", lock),
        (
            "/v1/account/settings",
            json!({ "friend_requests": "everyone" }),
        ),
        (&contact, json!({ "friend": true })),
    ] {
        let refused = http.put_as(path, &ticket, body).await;
        assert_eq!(refused.status, 401, "{path}: {refused:?}");
    }
    // At the gateway a device shows its own key.
    let stranger = ada.laptop.on(&SigningKey::generate());
    let (_, refused) = Client::try_login(&here.server, &stranger).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::DeviceRevoked);

    // A step that is refused leaves it, and one that is taken ends it, with
    // any other.
    let other = password_login(http, "ada", "pw").await.token();
    let new = adds_itself(&ada.laptop);
    let key = [new.device.public()];
    let refused = send_newest(http, &ticket, &new, &[]).await;
    assert_eq!(refused.status, 400, "{refused:?}");
    let sent = send_newest(http, &ticket, &new, &key).await;
    assert_eq!(sent.status, 204, "{sent:?}");
    session(http, &new).await;
    ada.laptop = new;
    ada.laptop.rename("Ada");
    for ticket in [&ticket, &other] {
        let refused = http.get_as("/v1/account/vault", ticket).await;
        assert_eq!(refused.status, 401, "{refused:?}");
        let refused = send_newest(http, ticket, &ada.laptop, &[]).await;
        assert_eq!(refused.status, 401, "{refused:?}");
    }
}

#[tokio::test]
async fn a_ticket_lasts_ten_minutes_and_a_suspended_account_gets_none() {
    let here = Here::new().await;
    let (http, pool) = (&here.http, &here.server.pool);
    let ada = here.at_two("ada").await;
    let reads = async |ticket: &str| http.get_as("/v1/account/vault", ticket).await.status;
    let ticket = password_login(http, "ada", "pw").await.token();
    let within =
        "SELECT expires_at BETWEEN now() + interval '9 minutes' AND now() + interval '10 minutes'
                  FROM tickets";
    let ten: bool = sqlx::query_scalar(within).fetch_one(pool).await.unwrap();
    assert!(ten);
    assert_eq!(reads(&ticket).await, 200);
    sql(
        &here.server,
        "UPDATE tickets SET expires_at = expires_at - interval '10 minutes'",
    )
    .await;
    assert_eq!(reads(&ticket).await, 401);
    let new = adds_itself(&ada.laptop);
    let late = send_newest(http, &ticket, &new, &[new.device.public()]).await;
    assert_eq!(late.status, 401, "{late:?}");

    let ticket = password_login(http, "ada", "pw").await.token();
    moose_server::operator::suspend(pool, "ada").await.unwrap();
    assert_eq!(reads(&ticket).await, 401);
    let (id, recovery) = (ada.laptop.id(), &ada.laptop.recovery);
    for refused in [
        password_login(http, "ada", "pw").await,
        recovery_login(http, "ada", &id, recovery).await,
    ] {
        assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));
    }
}
