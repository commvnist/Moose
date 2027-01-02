//! A server put back to a backup that is older than some steps.

use super::*;

/// As `moose restore` puts it back; what it lost of its log isn't waited for
/// any more.
async fn restored(here: Here) -> Here {
    let Here {
        server,
        owner,
        root,
        ..
    } = here;
    let server = waited_out(put_back(server, true).await, 3).await;
    Here {
        http: Http::spread(&server),
        server,
        owner,
        root,
    }
}

async fn gives_at_sign_in(here: &Here, person: &Person) -> Result<pb::Ready, pb::Error> {
    let steps = person.state.signed();
    Client::login_giving(&here.server, person, steps).await.1
}

/// The removed device comes first, and lets another one in.
#[tokio::test]
async fn removed_device_after_restore_loses() {
    for by_another in [false, true] {
        let here = Here::new().await;
        let mut ada = here.at_two("ada").await;
        let bob = here.member().await;
        back_up(&here.server).await;
        let off = [ada.phone_key()];
        take_off(&here.http, &ada.token, &mut ada.laptop, &off, "new").await;

        let here = restored(here).await;
        let http = &here.http;
        let mut thief = ada.phone.clone();
        let phones = session(http, &thief).await;
        let (tablet, tablets) = another_at(http, &phones, &mut thief).await;
        let mut open = [here.client(&thief).await, here.client(&tablet).await];
        assert_eq!(here.held(&thief).await.head(), thief.state.head());

        if by_another {
            let mut bobs = here.client(&bob).await;
            let given = bobs.give_steps(ada.laptop.account()).await.unwrap();
            assert_eq!(given.steps, []);
        } else {
            gives_at_sign_in(&here, &ada.laptop).await.unwrap();
        }
        assert_eq!(here.held(&thief).await.head(), ada.laptop.state.head());
        for connection in &mut open {
            assert!(connection.closes().await);
        }
        for (who, token) in [(&thief, &phones), (&tablet, &tablets)] {
            assert_eq!(me(http, token).await, 401);
            let reply = sign_in(http, who).await;
            assert_eq!((reply.status, reply.code()), (403, "DEVICE_REVOKED"));
            let refused = gives_at_sign_in(&here, who).await.unwrap_err();
            assert_eq!(code(&refused), ErrorCode::DeviceRevoked);
        }
        session(http, &ada.laptop).await;
    }
}

/// The steps come back first, and then what the last of them names: the
/// password's record, the vault and its wraps.
#[tokio::test]
async fn restore_gives_steps_back() {
    let here = Here::new().await;
    let mut ada = here.at_two("ada").await;
    back_up(&here.server).await;
    let off = [ada.phone_key()];
    take_off(&here.http, &ada.token, &mut ada.laptop, &off, "new").await;
    let (mut dora, _) = register(&here.http, "dora", "hers", invited(CODE)).await;

    let here = restored(here).await;
    let (http, laptop) = (&here.http, &ada.laptop);
    assert_eq!(password_login(http, "ada", "new").await.status, 401);
    gives_at_sign_in(&here, laptop).await.unwrap();
    // The record is of the password before, which the account doesn't name.
    let early = password_login(http, "ada", "pw").await;
    assert_eq!((early.status, early.code()), (409, "STALE_HEAD"));

    let token = session(http, laptop).await;
    let (base, pieces) = vault_of(http, &token).await;
    assert_eq!(pieces, [FIRST_VAULT]);
    let put = async |body: Value| http.put_as("/v1/account/kept", &token, body).await;
    let right = last_renewal(laptop, base, &VAULT);
    let mut another = laptop.clone();
    another.kept.as_mut().unwrap().upload = entered_alone("new").upload;
    let mut no_wrap = right.clone();
    no_wrap["wraps"].as_object_mut().unwrap().remove("recovery");
    let mut to_the_phone = right.clone();
    to_the_phone["devices"][b64(off[0].to_vec())] = json!(b64("x"));
    let mut to_nobody = right.clone();
    to_nobody["devices"] = json!({});
    for (what, body, status) in [
        ("another record", last_renewal(&another, base, &VAULT), 400),
        ("a wrap missing", no_wrap, 400),
        ("a key for the phone", to_the_phone, 400),
        ("none for the laptop", to_nobody, 400),
        ("an old vault", last_renewal(laptop, base - 1, &VAULT), 409),
    ] {
        let refused = put(body).await;
        assert_eq!(refused.status, status, "{what}: {refused:?}");
        let unchanged = (base, vec![FIRST_VAULT.to_string()]);
        assert_eq!(vault_of(http, &token).await, unchanged, "{what}");
        assert_eq!(password_login(http, "ada", "pw").await.status, 409);
    }
    let taken = put(right).await;
    assert_eq!(taken.status, 204, "{taken:?}");
    assert_eq!(vault_of(http, &token).await.1, VAULT.map(String::from));
    assert_eq!(password_login(http, "ada", "new").await.status, 200);
    assert_eq!(password_login(http, "ada", "pw").await.status, 401);

    // Dora's whole account is younger than the backup.
    assert_eq!(sign_in(http, &dora).await.status, 404);
    let made = made_again(http, &dora, invited(CODE)).await;
    assert_eq!(made.status, 200, "{made:?}");
    assert_eq!(made.body["name"], "dora");
    assert_eq!(here.held(&dora).await.head(), dora.state.head());
    let ticket = password_login(http, "dora", "hers").await;
    assert_eq!(ticket.status, 200, "{ticket:?}");
    another_at(http, &made.token(), &mut dora).await;
}

/// Who has the phone and the password from before comes first and renews the
/// account. Of two renewals the server can't tell which is the person's: it
/// keeps to the one that it took. Another member's app keeps to the one that
/// it knew (tests/client.rs).
#[tokio::test]
async fn an_account_renewed_first_by_who_was_removed_stays_theirs_at_the_server() {
    let here = Here::new().await;
    let mut ada = here.at_two("ada").await;
    let bob = here.member().await;
    back_up(&here.server).await;
    let off = [ada.phone_key()];
    take_off(&here.http, &ada.token, &mut ada.laptop, &off, "new").await;

    let here = restored(here).await;
    let (http, laptop) = (&here.http, &ada.laptop);
    let mut thief = ada.phone.clone();
    let phones = session(http, &thief).await;
    let off = [laptop.device.public()];
    take_off(http, &phones, &mut thief, &off, "theirs").await;
    let theirs = thief.state.head();

    let refused = gives_at_sign_in(&here, laptop).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::DeviceRevoked);
    assert_eq!(refused.account.unwrap(), thief.account());
    let reply = sign_in(http, laptop).await;
    assert_eq!((reply.status, reply.code()), (403, "DEVICE_REVOKED"));
    let given = here.client(&bob).await.give_steps(laptop.account()).await;
    let since = ada.phone.state.steps().len();
    assert_eq!(given.unwrap().steps, thief.state.signed_after(since));
    assert!(here.submits(laptop, laptop.steps()).await.is_err());
    assert_eq!(here.held(laptop).await.head(), theirs);

    // Given back, it stands in the log, and lets nobody in here.
    assert_eq!(here.relays(&bob, laptop, laptop.steps()).await, Ok(()));
    assert_eq!(here.held(laptop).await.head(), theirs);
    let refused = gives_at_sign_in(&here, laptop).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::DeviceRevoked);
    assert_eq!(me(http, &phones).await, 200);
}
