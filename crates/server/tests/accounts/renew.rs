//! A renewal: one request that gives an account a new password, a new account
//! code and a whole new vault, and takes devices off it.

use super::*;
use moose_core::secrets::open_as_device;

/// Every row that a renewal changes, as text.
async fn state(server: &TestServer) -> String {
    sqlx::query_scalar(
        "SELECT concat_ws(E'\\n',
            (SELECT string_agg(r::text, E'\\n') FROM home_accounts r),
            (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM account_steps r),
            (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM vault_pieces r),
            (SELECT string_agg(r::text, E'\\n') FROM vault_versions r),
            (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM account_wraps r),
            (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM device_wraps r),
            (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM account_notices r),
            (SELECT string_agg(token_hash::text, E'\\n' ORDER BY id) FROM account_sessions))",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap()
}

/// Whatever is wrong with a renewal, and wherever the server stops in it,
/// nothing of it is there.
#[tokio::test]
async fn renew_is_whole_or_nothing() {
    let two = Two::new().await;
    let (http, token) = (&two.http, &two.laptop);
    let phone = two.phone_key();
    let begin = async || {
        let off = |draft: StepDraft| draft.remove(&phone);
        Renewing::begin(http, token, &two.owner, By::Password, "new", off).await
    };
    let before = state(&two.server).await;
    let refused = async |what: &str, body: Value, status: u16| {
        let reply = send_renewal(http, token, body).await;
        assert_eq!(reply.status, status, "{what}: {reply:?}");
        assert_eq!(state(&two.server).await, before, "{what}");
    };

    // Approved by somebody else's password or recovery key, or by nobody.
    for what in ["another password", "another recovery key"] {
        let way = SigningKey::generate();
        let off = |draft: StepDraft| draft.remove(&phone);
        let renewing = Renewing::begin_by(http, token, &two.owner, &way, "new", off).await;
        refused(what, renewing.body(), 403).await;
    }
    let mut renewing = begin().await;
    renewing.step.second.clear();
    refused("its second signature gone", renewing.body(), 400).await;
    let mut renewing = begin().await;
    renewing.step = two.owner.draft(&two.owner.device, None, |draft| {
        let secrets = renewing.after.state.secrets().unwrap();
        let draft = draft.password(&renewing.after.password);
        draft.secrets(secrets).remove(&phone)
    });
    refused("approved by nobody", renewing.body(), 403).await;
    let mut renewing = begin().await;
    let way = same_key(&two.owner.password);
    renewing.step = two
        .owner
        .draft(&two.owner.device, Some(&way), |draft| draft.remove(&phone));
    refused("no new keys", renewing.body(), 400).await;

    // What comes with it is what its step names.
    let other = begin().await;
    for (what, field) in [("another's wraps", "wraps"), ("another password", "upload")] {
        let mut body = begin().await.body();
        body[field] = other.body()[field].clone();
        refused(what, body, 400).await;
    }
    for way in ["password", "recovery"] {
        let mut body = begin().await.body();
        body["wraps"].as_object_mut().unwrap().remove(way);
        refused(way, body, 400).await;
    }

    // The vault's key goes to the devices that stay, and to all of them.
    let mut renewing = begin().await;
    assert_eq!(renewing.devices.len(), 1);
    let phones = json!(b64("x"));
    renewing.devices.insert(b64(phone.to_vec()), phones);
    refused("a key for the device that leaves", renewing.body(), 400).await;
    let mut renewing = begin().await;
    renewing.devices.clear();
    refused("no key for the one that stays", renewing.body(), 400).await;

    let own = two.owner.device.public();
    let itself = |draft: StepDraft| draft.remove(&own);
    let renewing = Renewing::begin(http, token, &two.owner, By::Password, "new", itself).await;
    refused("without the asking device", renewing.body(), 400).await;
    let stranger = entered_alone("pw").person("owner", now());
    let theirs = Renewing::begin(http, token, &stranger, By::Password, "new", |d| d).await;
    refused("another account's", theirs.body(), 400).await;

    // The server fails at each table in turn.
    for table in [
        "account_steps",
        "home_accounts",
        "vault_pieces",
        "device_wraps",
        "account_wraps",
        "account_notices",
    ] {
        let fails = format!(
            "CREATE FUNCTION fails() RETURNS trigger LANGUAGE plpgsql
                 AS $$ BEGIN RAISE EXCEPTION 'made to fail'; END $$;
             CREATE TRIGGER fails BEFORE INSERT OR UPDATE ON {table}
                 FOR EACH ROW EXECUTE FUNCTION fails()"
        );
        let body = begin().await.body();
        sqlx::raw_sql(sqlx::AssertSqlSafe(fails))
            .execute(&two.server.pool)
            .await
            .unwrap();
        let reply = send_renewal(http, token, body).await;
        two.sql("DROP FUNCTION fails() CASCADE").await;
        assert_eq!(reply.status, 500, "{table}: {reply:?}");
        assert_eq!(state(&two.server).await, before, "{table}");
    }

    let renewing = begin().await;
    let reply = renewing.send(http, token).await;
    assert_eq!(reply.status, 204, "{reply:?}");
    let chain = chain_of(http, "owner").await;
    assert!(chain.device(&phone).is_none());
    assert_eq!(chain.head(), renewing.after.state.head());
    assert_eq!(vault_of(http, token).await.1, VAULT.map(String::from));
    assert_eq!(password_login(http, "owner", "new").await.status, 200);
    assert_eq!(home::me(http, token).await, 200);
    assert_eq!(home::me(http, &two.phone).await, 401);
    // Sent once more, as an app would that got no answer: it finds its change.
    let again = renewing.send(http, token).await;
    assert_eq!(again.status, 400, "{again:?}");
}

/// Two devices renew at once: the second changes nothing, and is shown the
/// account as it is.
#[tokio::test]
async fn renew_conflict() {
    let two = Two::new().await;
    let http = &two.http;
    let begin = async |token: &str, who: &Person, new| {
        Renewing::begin(http, token, who, By::Password, new, |draft| draft).await
    };
    let laptops = begin(&two.laptop, &two.owner, "the laptop's").await;
    let phones = begin(&two.phone, &two.at_phone, "the phone's").await;
    let (one, other) = tokio::join!(
        laptops.send(http, &two.laptop),
        phones.send(http, &two.phone),
    );
    let (password, won, late) = if one.status == 204 {
        ("the laptop's", &laptops, other)
    } else {
        assert_eq!(other.status, 204, "{one:?} {other:?}");
        ("the phone's", &phones, one)
    };
    // A renewal ends the ceremonies under way, so one that came as the other
    // was written has to begin anew.
    assert!(matches!(late.status, 400 | 409), "{late:?}");
    assert_eq!(password_login(http, "owner", password).await.status, 200);
    let owner = won.after.on(&two.owner.device);

    // From a version of the vault before, or from a step before.
    let token = &two.laptop;
    let conflict = async |renewing: Renewing, chain: &AccountState| {
        let before = state(&two.server).await;
        let refused = renewing.send(http, token).await;
        assert_eq!(refusal(&refused), (409, "STALE_HEAD"), "{refused:?}");
        let shown = B64.decode(refused.body["steps"].as_str().unwrap()).unwrap();
        let shown = pb::Account::decode(shown.as_slice()).unwrap();
        assert_eq!(shown, chain.to_proto(0));
        let held = vault_of(http, token).await.0;
        assert_eq!(refused.body["version"], held);
        assert_eq!(state(&two.server).await, before);
    };
    let mut stale = begin(token, &owner, "late").await;
    stale.base -= 1;
    conflict(stale, &owner.state).await;
    let late = begin(token, &owner, "late").await;
    let mut owner = owner;
    owner.rename("Another");
    let named = send_newest(http, token, &owner, &[]).await;
    assert_eq!(named.status, 204, "{named:?}");
    conflict(late, &owner.state).await;
    assert_eq!(password_login(http, "owner", password).await.status, 200);
}

/// The password and the account code together are what signs in. With the same
/// password and a new code, what was written down before opens nothing.
#[tokio::test]
async fn renew_old_code_opens_nothing() {
    let two = Two::new().await;
    let (http, token) = (&two.http, &two.laptop);
    let mut owner = two.owner.clone();
    let wraps = async || http.get_as("/v1/account/vault", token).await.body["wraps"].clone();
    change_password(http, token, &mut owner, "pw OLD-CODE").await;
    let (old, way) = (wraps().await, same_key(&owner.password));
    let (begun, state) = password_login_begun(http, "owner", "pw OLD-CODE").await;
    let ticket = password_login(http, "owner", "pw OLD-CODE").await.token();
    change_password(http, token, &mut owner, "pw NEW-CODE").await;

    let late = password_login_ended(http, &begun, state, "pw OLD-CODE").await;
    assert!((400..500).contains(&late.status), "{late:?}");
    let wrong = password_login(http, "owner", "pw OLD-CODE").await;
    assert_eq!(wrong.status, 401);
    let late = http.get_as("/v1/account/vault", &ticket).await;
    assert_eq!(late.status, 401, "{late:?}");
    let same = |draft| draft;
    let theirs = Renewing::begin_by(http, token, &owner, &way, "theirs", same).await;
    let refused = theirs.send(http, token).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
    assert_ne!(wraps().await["password"], old["password"]);
    let right = password_login(http, "owner", "pw NEW-CODE").await;
    assert_eq!(right.status, 200);
}

/// Whoever has all that the phone had gets nothing of the new vault: not by
/// its session, which ended, not by its keys, nor by the password.
#[tokio::test]
async fn removed_device_reads_no_new_vault() {
    let two = Two::new().await;
    let http = &two.http;
    let mut owner = two.owner.clone();
    let (laptop, phone) = (&two.owner.device, &two.at_phone.device);
    let held = async |token: &str| {
        let vault = http.get_as("/v1/account/vault", token).await;
        vault.body["wraps"]["device"].as_str().map(str::to_string)
    };
    let opens = |device: &SigningKey, sealed: &str| {
        open_as_device(device, &B64.decode(sealed).unwrap()).map(|r| (r.key, r.number))
    };
    change_password(http, &two.laptop, &mut owner, "pw 1").await;
    let phones = held(&two.phone).await.unwrap();
    assert_eq!(opens(phone, &phones), Some((*owner.vault.as_bytes(), 2)));

    let off = [phone.public()];
    take_off(http, &two.laptop, &mut owner, &off, "pw 2").await;
    let vault = http.get_as("/v1/account/vault", &two.phone).await;
    assert_eq!(vault.status, 401, "{vault:?}");
    assert_eq!(sign_in(http, &two.at_phone).await.status, 403);
    assert_eq!(password_login(http, "owner", "pw 1").await.status, 401);
    let new = held(&two.laptop).await.unwrap();
    assert_eq!(opens(laptop, &new), Some((*owner.vault.as_bytes(), 3)));
    assert_eq!(opens(phone, &new), None);
    let rows: i64 = two.read("SELECT count(*) FROM device_wraps").await;
    assert_eq!(rows, 1);
}

/// A device leaves by its own step or by a renewal, and no device comes off
/// by a step that another one sends.
#[tokio::test]
async fn a_step_takes_no_other_device_off() {
    let two = Two::new().await;
    let http = &two.http;
    let phone = two.phone_key();
    let way = same_key(&two.owner.password);
    for way in [None, Some(&way)] {
        let step = two
            .owner
            .draft(&two.owner.device, way, |draft| draft.remove(&phone));
        let id = two.owner.id();
        let refused = send_step(http, &two.laptop, id, &step, Default::default()).await;
        assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
    }
    assert_eq!(home::me(http, &two.phone).await, 200);
}

/// What a step by request brings is the one thing it says, and comes with the
/// vault's key for the device it lets in alone.
#[tokio::test]
async fn a_step_comes_with_what_it_says() {
    let two = Two::new().await;
    let (http, token, id) = (&two.http, &two.laptop, two.owner.id());
    let before = state(&two.server).await;
    let mut owner = two.owner.clone();
    let tablet = owner.another_device().device.public();
    for devices in [vec![], vec![two.phone_key()], vec![tablet, two.phone_key()]] {
        let refused = send_newest(http, token, &owner, &devices).await;
        assert_eq!(refusal(&refused), (400, "MALFORMED"));
    }
    // New keys come with a renewal.
    let renewed = two.owner.clone().renew(&[]);
    let refused = send_step(http, token, id, &renewed, Default::default()).await;
    assert_eq!(refusal(&refused), (400, "MALFORMED"));
    // Neither two at once nor another account's.
    let two_steps = pb::Account {
        account: id.to_vec(),
        steps: owner.state.signed_after(1),
    };
    let body = json!({ "steps": b64(two_steps.encode_to_vec()), "devices": {} });
    let refused = http.post_json_as("/v1/account/steps", token, body).await;
    assert_eq!(refused.status, 400, "{refused:?}");
    let mut other = Person::new();
    let theirs = other.rename("Theirs");
    let refused = send_step(http, token, other.id(), &theirs, Default::default()).await;
    assert_eq!(refused.status, 400, "{refused:?}");
    assert_eq!(state(&two.server).await, before);

    let sent = send_newest(http, token, &owner, &[tablet]).await;
    assert_eq!(sent.status, 204, "{sent:?}");
    // Once more, as where its answer was lost.
    let after = state(&two.server).await;
    let sent = send_newest(http, token, &owner, &[tablet]).await;
    assert_eq!(sent.status, 204, "{sent:?}");
    assert_eq!(state(&two.server).await, after);
    // From the step before, as another device that didn't know of it.
    let mut late = two.at_phone.clone();
    late.rename("Late");
    let conflict = send_newest(http, &two.phone, &late, &[]).await;
    assert_eq!(refusal(&conflict), (409, "STALE_HEAD"));
    let shown = B64
        .decode(conflict.body["steps"].as_str().unwrap())
        .unwrap();
    let shown = pb::Account::decode(shown.as_slice()).unwrap();
    assert_eq!(shown, owner.account());
    assert_eq!(state(&two.server).await, after);
}

#[tokio::test]
async fn a_renewal_ends_the_sessions_of_what_it_takes_off_and_no_other() {
    let two = Two::new().await;
    let http = &two.http;
    let mut owner = two.owner.clone();
    let (_, tablet) = another_at(http, &two.laptop, &mut owner).await;
    take_off(http, &two.laptop, &mut owner, &[two.phone_key()], "pw").await;
    for (token, status, which) in [
        (&two.laptop, 200, "the asking one"),
        (&tablet, 200, "the tablet, which stays"),
        (&two.phone, 401, "the phone"),
    ] {
        assert_eq!(home::me(http, token).await, status, "{which}");
    }
}

/// Someone who lost every device and the password comes back on a new one.
#[tokio::test]
async fn the_recovery_key_signs_in_and_renews_the_account() {
    let two = Two::new().await;
    let (http, owner) = (&two.http, &two.owner);
    let other = RecoveryKey::generate();
    for (name, key) in [("owner", &other), ("nobody", &owner.recovery)] {
        let refused = recovery_login(http, name, &owner.id(), key).await;
        assert_eq!(refusal(&refused), (401, "NOT_AUTHENTICATED"), "{name}");
    }
    let shown = recovery_login(http, "owner", &owner.id(), &owner.recovery).await;
    assert_eq!(shown.status, 200, "{shown:?}");
    let ticket = shown.token();

    let fresh = owner.on(&SigningKey::generate());
    let lost = [owner.device.public(), two.phone_key()];
    let by = By::Recovery;
    let renewing = Renewing::begin(http, &ticket, &fresh, by, "new", |draft| {
        let draft = lost.iter().fold(draft, StepDraft::remove);
        adding(draft, &fresh.device, "new", &fresh.secrets)
    })
    .await;
    let renewed = renewing.send(http, &ticket).await;
    assert_eq!(renewed.status, 204, "{renewed:?}");
    assert_eq!(password_login(http, "owner", "new").await.status, 200);
    assert_eq!(password_login(http, "owner", "pw").await.status, 401);
    let token = session(http, &fresh).await;
    assert_eq!(vault_of(http, &token).await.1, VAULT.map(String::from));
    let spent = http.get_as("/v1/account/vault", &ticket).await;
    assert_eq!(spent.status, 401, "{spent:?}");
    for (who, token) in [(owner, &two.laptop), (&two.at_phone, &two.phone)] {
        assert_eq!(home::me(http, token).await, 401);
        assert_eq!(sign_in(http, who).await.status, 403);
    }
}

/// The new recovery key is the account's with the same request where the
/// current one approved it.
#[tokio::test]
async fn a_renewal_sets_a_new_recovery_key_that_the_current_one_approved() {
    let two = Two::new().await;
    let (http, token, owner) = (&two.http, &two.laptop, &two.owner);
    let new = RecoveryKey::generate();
    let off = |draft: StepDraft| draft.remove(&two.at_phone.device.public());
    let thief = RecoveryKey::generate().signing_key();
    let bringing = async |way: &SigningKey, who: &Person, new: &RecoveryKey| {
        Renewing::bringing(http, token, who, way, "pw", Some(new), off).await
    };
    let forged = bringing(&thief, owner, &new).await;
    let refused = forged.send(http, token).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));

    let old = owner.recovery.signing_key();
    let renewing = bringing(&old, owner, &new).await;
    let taken = renewing.send(http, token).await;
    assert_eq!(taken.status, 204, "{taken:?}");
    let after = &renewing.after;
    let key = chain_of(http, "owner")
        .await
        .way(moose_core::chain::WayKind::Recovery, now());
    assert_eq!(key, Some(new.signing_key().public()));

    // The replaced one approves nothing more, and signs nobody in.
    let same = |draft| draft;
    let again = Renewing::begin_by(http, token, after, &old, "pw", same).await;
    let refused = again.send(http, token).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
    let refused = recovery_login(http, "owner", &owner.id(), &owner.recovery).await;
    assert_eq!(refused.status, 401, "{refused:?}");
    let shown = recovery_login(http, "owner", &owner.id(), &new).await;
    assert_eq!(shown.status, 200, "{shown:?}");

    // Devices that were away come with the steps from before: one that stays
    // gets in, and the one taken off hears that it was.
    let before = owner.state.signed();
    let (_, ready) = Client::login_giving(&two.server, owner, before.clone()).await;
    ready.unwrap();
    let (_, refused) = Client::login_giving(&two.server, &two.at_phone, before).await;
    let refused = refused.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::DeviceRevoked);
    assert_eq!(refused.account.unwrap(), after.account());
}

/// One that the password brought waits, and while it does the password brings
/// no other.
#[tokio::test]
async fn a_recovery_key_that_waits_takes_no_other_s_place() {
    let two = Two::new().await;
    let (http, token) = (&two.http, &two.laptop);
    let same = |draft| draft;
    let bringing = async |who: &Person, new: &RecoveryKey| {
        let way = same_key(&who.password);
        Renewing::bringing(http, token, who, &way, "pw", Some(new), same).await
    };
    let first = bringing(&two.owner, &RecoveryKey::generate()).await;
    let taken = first.send(http, token).await;
    assert_eq!(taken.status, 204, "{taken:?}");
    let second = bringing(&first.after, &RecoveryKey::generate()).await;
    let refused = second.send(http, token).await;
    assert_eq!(refusal(&refused), (400, "ENTRY_REFUSED"));
    // The one that counts goes on, and ends the waiting.
    let way = two.owner.recovery.signing_key();
    let third = RecoveryKey::generate();
    let third = Renewing::bringing(http, token, &first.after, &way, "pw", Some(&third), same);
    let taken = third.await.send(http, token).await;
    assert_eq!(taken.status, 204, "{taken:?}");
    assert!(chain_of(http, "owner").await.waiting(now()).is_none());
}

/// Pauses whatever writes the vault of "owner": a renewal stands past the
/// account's lock then, with the sessions it ends not yet seen to end.
async fn paused(server: &TestServer) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut hold = server.pool.begin().await.unwrap();
    for held in [
        "SELECT 1 FROM account_wraps WHERE name = 'owner' FOR UPDATE",
        "SELECT 1 FROM vault_versions WHERE name = 'owner' FOR UPDATE",
    ] {
        sqlx::query(held).execute(&mut *hold).await.unwrap();
    }
    hold
}

/// What is under way from a device that the renewal takes off comes too late.
#[tokio::test]
async fn what_waits_on_a_renewal_from_a_device_it_takes_off_is_refused() {
    let two = Two::new().await;
    let http = &two.http;
    let phone = two.phone_key();
    let off = |draft: StepDraft| draft.remove(&phone);
    let (who, by) = (&two.owner, By::Password);
    let renewing = Renewing::begin(http, &two.laptop, who, by, "new", off).await;
    let signing_in = shown(http, &two.at_phone).await;
    let mut lets_in = two.at_phone.clone();
    let another = lets_in.another_device();
    let hold = paused(&two.server).await;
    let (renewed, (written, signed_in, let_in), ()) = tokio::join!(
        renewing.send(http, &two.laptop),
        async {
            until_waiting(&two.server, 1).await;
            let new = [another.device.public()];
            tokio::join!(
                vault_change(http, &two.phone, 1, &["the phone's"], &[]),
                http.post("/v1/account/session", signing_in),
                send_newest(http, &two.phone, &lets_in, &new),
            )
        },
        async {
            until_waiting(&two.server, 4).await;
            hold.commit().await.unwrap();
        },
    );
    assert_eq!(renewed.status, 204, "{renewed:?}");
    assert_eq!(written.status, 401, "{written:?}");
    assert_eq!(signed_in.status, 403, "{signed_in:?}");
    assert_eq!(let_in.status, 401, "{let_in:?}");
    assert_eq!(vault_of(http, &two.laptop).await.1, VAULT.map(String::from));
    assert_eq!(chain_of(http, "owner").await.devices().len(), 1);
}

/// A sign-in that took its ceremony as the password changed finds the
/// password it ran against gone.
#[tokio::test]
async fn a_sign_in_past_its_ceremony_as_the_account_is_renewed_gives_no_ticket() {
    let two = Two::new().await;
    let http = &two.http;
    let (started, state) = password_login_begun(http, "owner", "pw").await;
    let (who, by) = (&two.owner, By::Password);
    let renewing = Renewing::begin(http, &two.laptop, who, by, "new", |draft| draft).await;
    let mut hold = two.server.pool.begin().await.unwrap();
    let id = started.body["ceremony"].as_str().unwrap();
    sqlx::query("SELECT 1 FROM ceremonies WHERE id = $1 FOR UPDATE")
        .bind(B64.decode(id).unwrap())
        .execute(&mut *hold)
        .await
        .unwrap();
    let (late, renewed, ()) = tokio::join!(
        password_login_ended(http, &started, state, "pw"),
        async {
            until_waiting(&two.server, 1).await;
            renewing.send(http, &two.laptop).await
        },
        async {
            until_waiting(&two.server, 2).await;
            hold.commit().await.unwrap();
        },
    );
    assert_eq!(renewed.status, 204, "{renewed:?}");
    assert_eq!(late.status, 401, "{late:?}");
    assert_eq!(two.read::<i64>("SELECT count(*) FROM tickets").await, 0);
    assert_eq!(sessions_of(&two.server, "owner").await, 2);
}
