//! Signing in: a device by its key, and what the password or the recovery key
//! gives to one that isn't on the account yet.

use super::*;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

#[tokio::test]
async fn a_password_gives_a_ticket_and_a_wrong_one_or_unknown_name_fails_alike() {
    let (server, _, _) = founded_with_invite(b"welcome", 0).await;
    let http = Http::new(&server);
    let (bob, _) = register(&http, "bob", "correct horse", invited(b"welcome")).await;

    let ok = password_login(&http, "Bob", "correct horse").await;
    assert_eq!(ok.status, 200, "{ok:?}");
    assert_eq!(ok.body["name"], "bob");
    assert_eq!(ok.body["account"], b64(bob.id().to_vec()));
    let vault = http.get_as("/v1/account/vault", &ok.token()).await;
    assert_eq!(vault.status, 200, "{vault:?}");

    let wrong = password_login(&http, "bob", "battery staple").await;
    let unknown = password_login(&http, "nobody", "correct horse").await;
    assert_eq!(refusal(&wrong), (401, "BAD_SIGNATURE"));
    assert_eq!(refusal(&unknown), (401, "BAD_SIGNATURE"));
    assert_eq!(wrong.body["message"], unknown.body["message"]);
}

/// Each of these would sign in somebody who doesn't hold the device's key.
#[tokio::test]
async fn a_device_signs_in_only_with_its_own_key_over_a_fresh_challenge() {
    let two = Two::new().await;
    let http = &two.http;
    let sign = async |body: &Value| http.post("/v1/account/session", body.clone()).await;
    let revoked = (403, "DEVICE_REVOKED");

    let stranger = two.owner.on(&SigningKey::generate());
    let refused = sign_in(http, &stranger).await;
    assert_eq!(refusal(&refused), revoked);
    // The laptop's key named, and not held.
    let mut claimed = shown(http, &stranger).await;
    claimed["device_key"] = json!(key_of(&two.owner.device));
    assert_eq!(refusal(&sign(&claimed).await), revoked);
    // Signed by the phone for itself.
    let mut phones = shown(http, &two.at_phone).await;
    phones["device_key"] = json!(key_of(&two.owner.device));
    assert_eq!(refusal(&sign(&phones).await), revoked);
    // For another account, which isn't here.
    let other = sign_in(http, &Person::new()).await;
    assert_eq!(refusal(&other), (404, "NOT_FOUND"));
    // For another server.
    let mut elsewhere = shown(http, &two.owner).await;
    let (ceremony, challenge) = challenge(http).await;
    let there = moose_core::address::Host::parse("other.example").unwrap();
    let (device, id) = (&two.owner.device, two.owner.id());
    let signed = moose_core::account::sign_in(device, &there, &id, &challenge);
    elsewhere["ceremony"] = ceremony;
    elsewhere["signature"] = json!(b64(signed));
    assert_eq!(refusal(&sign(&elsewhere).await), revoked);
    // The sessions that are there are left alone.
    assert_eq!(home::me(http, &two.laptop).await, 200);
    assert_eq!(home::me(http, &two.phone).await, 200);

    // An answer is spent, whatever came of it.
    let right = shown(http, &two.owner).await;
    assert_eq!(sign(&right).await.status, 200);
    assert_eq!(refusal(&sign(&right).await), (400, "NOT_FOUND"));
}

#[tokio::test]
async fn a_session_names_the_device_that_signed_in() {
    let two = Two::new().await;
    for (token, device) in [(&two.laptop, &two.owner), (&two.phone, &two.at_phone)] {
        let named: Vec<u8> =
            sqlx::query_scalar("SELECT device_key FROM account_sessions WHERE token_hash = $1")
                .bind(hash_of(token))
                .fetch_one(&two.server.pool)
                .await
                .unwrap();
        assert_eq!(named, device.device.public().to_vec());
    }
    let listed = two.http.get_as("/v1/account/sessions", &two.phone).await;
    let listed = listed.body["sessions"].as_array().unwrap().clone();
    let current = |s: &Value| (s["device_key"].clone(), s["current"] == true);
    let mut listed: Vec<_> = listed.iter().map(current).collect();
    listed.sort_by_key(|(_, current)| *current);
    let (laptop, phone) = (key_of(&two.owner.device), key_of(&two.at_phone.device));
    assert_eq!(listed, [(json!(laptop), false), (json!(phone), true)]);
}

/// A device has one session: each sign-in takes the place of the one before,
/// so a copied token ends as the device signs in again.
#[tokio::test]
async fn a_device_in_use_stays_signed_in_and_a_copied_sign_in_ends() {
    let two = Two::new().await;
    let http = &two.http;
    let row = "SELECT id FROM account_sessions WHERE id = (SELECT session FROM wake_tags)";
    sqlx::query(
        "INSERT INTO wake_tags (tag, session, needs, urgent, period)
         SELECT gen_random_uuid(), id, 1, false, 0 FROM account_sessions WHERE token_hash = $1",
    )
    .bind(hash_of(&two.phone))
    .execute(&two.server.pool)
    .await
    .unwrap();
    let id: i64 = two.read(row).await;
    let told = async |token: &str| notices::told(http, token, "sign-in").await.len();
    let laptops = told(&two.laptop).await;
    // Two hundred days, a sign-in every twenty.
    let mut phone = two.phone.clone();
    for _ in 0..10 {
        two.sql(
            "UPDATE account_sessions SET created_at = created_at - interval '20 days',
                 expires_at = expires_at - interval '20 days', used_at = used_at - interval '20 days'
             WHERE id = (SELECT max(id) FROM account_sessions)",
        )
        .await;
        assert_eq!(home::me(http, &phone).await, 200);
        let next = session(http, &two.at_phone).await;
        assert_eq!(home::me(http, &phone).await, 401, "the copy ends");
        phone = next;
    }
    assert_eq!(home::me(http, &phone).await, 200);
    assert_eq!(two.read::<i64>(row).await, id, "its pushes go on");
    assert_eq!(told(&phone).await, 0, "nor is it told of itself");
    assert_eq!(told(&two.laptop).await, laptops);

    // A copy of one whose device stays away ends after 30 days, in daily use.
    two.sql("UPDATE account_sessions SET expires_at = expires_at - interval '30 days'")
        .await;
    assert_eq!(home::me(http, &phone).await, 401);
    // The device itself comes back whenever it likes.
    for days in ["'179 days'", "'181 days'"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE account_sessions SET used_at = now() - interval {days},
                 expires_at = now() - interval '1 day'"
        )))
        .execute(&two.server.pool)
        .await
        .unwrap();
        moose_server::account::sessions::expire(&two.server.pool)
            .await
            .unwrap();
        session(http, &two.at_phone).await;
    }
}

/// What a session asks for by itself gives it none that lasts longer, nor one
/// for another device.
#[tokio::test]
async fn a_session_alone_makes_no_other_and_lasts_no_longer() {
    let two = Two::new().await;
    let http = &two.http;
    let ends = "SELECT string_agg(expires_at::text, ' ' ORDER BY id) FROM account_sessions";
    two.sql(
        "UPDATE account_sessions SET expires_at = now() + interval '1 day',
             used_at = now() - interval '3 days'",
    )
    .await;
    let before: String = two.read(ends).await;
    assert_eq!(home::me(http, &two.phone).await, 200);
    // A device let in by it signs in with its own key, and that is told.
    let mut at_phone = two.at_phone.clone();
    let theirs = at_phone.another_device();
    let bare =
        json!({ "device_key": key_of(&theirs.device), "account": b64(theirs.id().to_vec()) });
    let refused = http
        .post_json_as("/v1/account/session", &two.phone, bare)
        .await;
    assert_eq!(refused.status, 422, "{refused:?}");
    assert_eq!(sign_in(http, &theirs).await.status, 403);
    assert_eq!(two.read::<String>(ends).await, before);
    let sent = send_newest(http, &two.phone, &at_phone, &[theirs.device.public()]).await;
    assert_eq!(sent.status, 204, "{sent:?}");
    assert_eq!(two.read::<String>(ends).await, before);
    let newest = notices::told(http, &two.laptop, "sign-in").await;
    assert_eq!(newest[0]["device_key"], key_of(&theirs.device));
    assert_eq!(newest[0]["by"], key_of(&two.at_phone.device));
}

/// A step that the device signs itself is how it leaves. A copied token alone
/// does nothing to the account.
#[tokio::test]
async fn a_device_leaves_by_its_own_step_and_its_session_with_it() {
    let two = Two::new().await;
    let http = &two.http;
    let phone = two.phone_key();
    let leaves = |by: &SigningKey| two.at_phone.draft(by, None, |draft| draft.remove(&phone));
    let id = two.at_phone.id();
    let forged = leaves(&SigningKey::generate());
    let forged = send_step(http, &two.phone, id, &forged, Default::default()).await;
    assert_eq!(refusal(&forged), (403, "NOT_PERMITTED"));
    assert_eq!(home::me(http, &two.phone).await, 200);
    let left = leaves(&two.at_phone.device);
    let (mut open, _) = Client::login(&two.server, &two.at_phone).await;
    let sent = send_step(http, &two.phone, id, &left, Default::default()).await;
    assert_eq!(sent.status, 204, "{sent:?}");
    assert!(open.closes().await, "its connection");
    assert_eq!(home::me(http, &two.phone).await, 401);
    assert_eq!(sign_in(http, &two.at_phone).await.status, 403);
    assert_eq!(home::me(http, &two.laptop).await, 200);
}

/// Each way a device goes ends its session, and its key gives no other.
#[tokio::test]
async fn a_device_taken_off_by_any_route_does_not_come_back() {
    for route in ["renewal", "a gateway sign-in", "given", "suspended"] {
        let mut two = Two::new().await;
        let http = &two.http;
        let off = [two.phone_key()];
        match route {
            "renewal" => take_off(http, &two.laptop, &mut two.owner, &off, "pw").await,
            "a gateway sign-in" => {
                two.owner.renew(&off);
                Client::login(&two.server, &two.owner).await;
            }
            "given" => {
                let (mut client, _) = Client::login(&two.server, &two.owner).await;
                two.owner.renew(&off);
                client.give_steps(two.owner.account()).await.unwrap();
            }
            _ => {
                use moose_server::operator;
                operator::suspend(&two.server.pool, "owner").await.unwrap();
                assert_eq!(sign_in(http, &two.at_phone).await.status, 403);
                operator::resume(&two.server.pool, "owner").await.unwrap();
            }
        }
        assert_eq!(home::me(http, &two.phone).await, 401, "{route}");
        let again = sign_in(http, &two.at_phone).await;
        // A suspension takes nothing off.
        let expected = if route == "suspended" { 200 } else { 403 };
        assert_eq!(again.status, expected, "{route}: {again:?}");
    }
}

#[tokio::test]
async fn a_removed_device_s_open_connection_is_closed() {
    let two = Two::new().await;
    // The laptop has the gateway open. The phone removes it.
    let (mut laptop, _) = Client::login(&two.server, &two.owner).await;
    let (mut stays, _) = Client::login(&two.server, &two.at_phone).await;
    let off = [two.owner.device.public()];
    let mut at_phone = two.at_phone.clone();
    take_off(&two.http, &two.phone, &mut at_phone, &off, "pw").await;
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match laptop.socket.next().await {
                Some(Ok(WsMessage::Binary(_) | WsMessage::Ping(_) | WsMessage::Pong(_))) => {}
                other => break other,
            }
        }
    })
    .await
    .expect("the removed device's socket is closed within 5 s");
    assert!(
        matches!(&closed, Some(Ok(WsMessage::Close(Some(f)))) if f.code == CloseCode::Policy),
        "expected the removed device's socket closed, got {closed:?}"
    );
    stays.head().await;
}

/// A device that was away while it was taken off learns by which steps, and
/// can check them itself.
#[tokio::test]
async fn a_refused_device_is_shown_the_steps_that_leave_it_out() {
    let mut two = Two::new().await;
    let off = [two.phone_key()];
    take_off(&two.http, &two.laptop, &mut two.owner, &off, "pw").await;
    let (_, refused) = Client::try_login(&two.server, &two.at_phone).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code(), ErrorCode::DeviceRevoked);
    let shown = refused.account.unwrap();
    let chain = AccountState::replay(&shown.steps).unwrap();
    assert_eq!(chain.head(), two.owner.state.head());
    assert!(chain.device(&off[0]).is_none());
    // Anybody reads the same.
    assert_eq!(chain_of(&two.http, &two.owner).await.head(), chain.head());
}

#[tokio::test]
async fn an_account_s_steps_are_public_for_home_accounts_only() {
    let server = server().await;
    let (http, owner, _) = owner_at(&server).await;
    assert_eq!(chain_of(&http, &owner).await.head(), owner.state.head());
    let id = b64(owner.id().to_vec());
    let get = |path: String| http.client.get(http.url(&path)).send();
    let by_id = get(format!("/.well-known/moose/account/{id}"))
        .await
        .unwrap();
    assert_eq!(by_id.status(), 200);
    assert_eq!(by_id.headers()["moose-signs-in"], "yes");
    let shown = pb::Account::decode(by_id.bytes().await.unwrap()).unwrap();
    assert_eq!(shown, owner.account());

    let other = b64(Person::new().id().to_vec());
    for missing in [
        // Nobody is found by what they sign in as.
        "/.well-known/moose/account/owner".into(),
        format!("/.well-known/moose/account/{other}"),
        "/.well-known/moose/account/AAAA".into(),
    ] {
        let missing = get(missing).await.unwrap();
        assert_eq!(missing.status(), 404);
        // In words: with none it would look like a private server's wall.
        assert!(!missing.bytes().await.unwrap().is_empty());
    }
    let by_name = get("/.well-known/moose/id/owner".into()).await.unwrap();
    assert_eq!(by_name.status(), 404);
}

/// The hourly upkeep, which runs at start too.
#[tokio::test]
async fn the_server_ends_sessions_by_itself() {
    let two = Two::new().await;
    for (which, days) in [("min", "'181 days'"), ("max", "'179 days'")] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE account_sessions SET expires_at = now() - interval '1 day',
                 used_at = now() - interval {days}
             WHERE id = (SELECT {which}(id) FROM account_sessions)"
        )))
        .execute(&two.server.pool)
        .await
        .unwrap();
    }
    sql(
        &two.server,
        "INSERT INTO tickets (token_hash, name, expires_at)
         VALUES (sha256('gone'), 'owner', now() - interval '1 second'),
                (sha256('good'), 'owner', now() + interval '1 minute')",
    )
    .await;
    let server = two.server.restart().await;
    let left: Vec<Vec<u8>> = sqlx::query_scalar("SELECT device_key FROM account_sessions")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, [two.at_phone.device.public().to_vec()]);
    let tickets: Vec<bool> = sqlx::query_scalar("SELECT token_hash = sha256('good') FROM tickets")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(tickets, [true]);
    session(&Http::spread(&server), &two.at_phone).await;
}

#[tokio::test]
async fn expiry_removes_only_what_expired() {
    let two = Two::new().await;
    two.sql(
        "UPDATE account_sessions SET expires_at = now() - interval '1 second',
             used_at = now() - interval '181 days'
         WHERE id = (SELECT max(id) FROM account_sessions)",
    )
    .await;
    moose_server::account::sessions::expire(&two.server.pool)
        .await
        .unwrap();
    let left: Vec<u8> = two.read("SELECT token_hash FROM account_sessions").await;
    assert_eq!(left, hash_of(&two.laptop));
    assert_eq!(home::me(&two.http, &two.laptop).await, 200);
    assert_eq!(home::me(&two.http, &two.phone).await, 401);
}

#[tokio::test]
async fn a_session_s_use_is_kept_by_the_day() {
    let two = Two::new().await;
    let http = &two.http;
    // Last used yesterday, a day ahead by a clock since set right, and
    // earlier today.
    for (days, written) in [(1, true), (-1, true), (0, false)] {
        sqlx::query(
            "UPDATE account_sessions SET signed_in_at = now() - interval '9 days',
                 used_at = date_trunc('day', now(), 'UTC') - make_interval(days => $1)",
        )
        .bind(days)
        .execute(&two.server.pool)
        .await
        .unwrap();
        let version = "SELECT string_agg(xmin::text, ' ' ORDER BY id) FROM account_sessions";
        let before: String = two.read(version).await;
        assert_eq!(home::me(http, &two.laptop).await, 200);
        let after: String = two.read(version).await;
        assert_eq!(after != before, written, "{days} days ago");
        let days_alone: bool = two
            .read(
                "SELECT used_at = date_trunc('day', now(), 'UTC')
                 FROM account_sessions ORDER BY id LIMIT 1",
            )
            .await;
        assert!(days_alone, "{days} days ago");
    }

    // The list gives a time within the day, never one to come.
    let day = 86_400;
    let today = now() as i64 / day * day;
    sqlx::query("UPDATE account_sessions SET used_at = to_timestamp($1)")
        .bind((today - 3 * day) as f64)
        .execute(&two.server.pool)
        .await
        .unwrap();
    let list = async |token: &str| {
        let reply = http.get_as("/v1/account/sessions", token).await;
        let listed = reply.body["sessions"].as_array().unwrap().clone();
        let used = |s: &Value| (s["current"] == true, s["used"].as_i64().unwrap());
        listed.iter().map(used).collect::<Vec<_>>()
    };
    let listed = list(&two.laptop).await;
    assert!(listed[0].0 && listed[0].1 >= today, "{listed:?}");
    assert_eq!(listed[1], (false, today - 3 * day + day / 2));
    // Midday, or midnight until then: it doesn't move along with the clock,
    // as if someone were there.
    let listed = list(&two.phone).await;
    let expected = [today, today + day / 2];
    assert!(expected.contains(&listed[1].1), "{listed:?}");
    assert!(listed[1].1 <= now() as i64, "{listed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sign_ins_at_once_do_not_hold_each_other_up() {
    let two = Two::new().await;
    let http = &two.http;
    let tickets = (0..8).map(|_| password_login(http, "owner", "pw"));
    let sessions = (0..8).map(|n| {
        let who = if n % 2 == 0 {
            &two.owner
        } else {
            &two.at_phone
        };
        sign_in(http, who)
    });
    let (tickets, sessions) = tokio::join!(
        futures_util::future::join_all(tickets),
        futures_util::future::join_all(sessions)
    );
    for made in tickets.iter().chain(&sessions) {
        assert_eq!(made.status, 200, "{made:?}");
    }
    // One of each device's is left.
    assert_eq!(sessions_of(&two.server, "owner").await, 2);
}
