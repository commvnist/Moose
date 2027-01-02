//! Accounts that whoever runs the server suspends or deletes, or that their
//! person deletes.

use super::device_lock::{lock_open, lock_put, put_share};
use super::*;
use moose_core::community::Community;
use moose_core::ways::WayOrder;
use moose_server::operator;

#[tokio::test]
async fn a_suspended_account_is_closed_out_at_once_until_it_is_resumed() {
    let (server, _owner, mut owner_client) = founded_with_invite(b"code", 0).await;
    let http = Http::spread(&server);
    let (mut ada, token) = register(&http, "ada", "pw", invited(b"code")).await;
    joins(&server, &ada, b"code").await;
    let sign_in = async || Client::try_login(&server, &ada).await;
    let (mut open, ready) = sign_in().await;
    ready.unwrap();
    let ticket = password_login(&http, "ada", "pw").await.token();
    let reads = async |token: &str| http.get_as("/v1/account/vault", token).await.status;
    assert_eq!(reads(&ticket).await, 200);

    operator::suspend(&server.pool, "ada").await.unwrap();
    assert!(open.closes().await, "its connection");
    assert_eq!(home::me(&http, &token).await, 401);
    assert_eq!(reads(&ticket).await, 401);
    let refused = [
        password_login(&http, "ada", "pw").await,
        recovery_login(&http, "ada", &ada.id(), &ada.recovery).await,
        home::sign_in(&http, &ada).await,
    ];
    for refused in refused {
        assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
        assert!(
            refused.body["message"]
                .as_str()
                .unwrap()
                .contains("suspended")
        );
    }
    let refused = sign_in().await.1.unwrap_err();
    assert!(refused.message.contains("suspended"), "{refused:?}");

    operator::resume(&server.pool, "ada").await.unwrap();
    assert_eq!(home::me(&http, &token).await, 401, "signed out it stays");
    let token = session(&http, &ada).await;
    sign_in().await.1.unwrap();

    // Suspended while the server can't hear of it, as when the database was
    // out of its reach: it looks once it can again.
    let (mut open, ready) = sign_in().await;
    ready.unwrap();
    sql(
        &server,
        "UPDATE home_accounts SET suspended_at = now() WHERE name = 'ada';
         DELETE FROM account_sessions WHERE name = 'ada'",
    )
    .await;
    let cut: Vec<bool> = sqlx::query_scalar(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
         WHERE datname = current_database() AND query LIKE 'LISTEN%moose_account_ended%'",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(cut, [true]);
    assert!(open.closes().await, "its connection");
    assert_eq!(home::me(&http, &token).await, 401);

    // Nor does a device get in that another member's app tells of.
    let phone = ada.another_device();
    let _ = owner_client.give_steps(phone.account()).await;
    let (_, refused) = Client::try_login(&server, &phone).await;
    let refused = refused.unwrap_err();
    assert!(refused.message.contains("suspended"), "{refused:?}");
    assert_eq!(home::sign_in(&http, &phone).await.status, 403);
    owner_client.head().await;
    let unknown = operator::suspend(&server.pool, "nobody").await;
    assert!(matches!(unknown, Err(operator::Refusal::Unknown(_))));
}

/// What an account's person signs once it is suspended or deleted here
/// doesn't come in by way of another member, nor by a clock that runs ahead.
/// What they signed before goes back, as after a restore.
#[tokio::test]
async fn what_a_suspended_or_deleted_account_signs_is_not_passed_on() {
    let (server, owner, mut client) = founded_with_invite(b"code", 0).await;
    let (bob, cy) = (Person::new(), Person::new());
    for person in [&bob, &cy] {
        joins(&server, person, b"code").await;
    }
    let root = entry_hash(&client.entries().await.unwrap()[0]).to_vec();
    make_home_account(&server, &owner, "owner").await;

    let (mut passing, _) = Client::login(&server, &bob).await;
    let head = passing.head().await;
    let signed = |head: &pb::Head, at: u64, change: Change| {
        let before = Some(head.hash.clone().try_into().unwrap());
        sign_entry(owner.signer(), head.sequence + 1, before, at, change)
    };
    let relay = |entry: &Signed, sequence: u64| vouch(&bob, &root, sequence, entry);
    let before = signed(&head, now(), invite(b"before"));
    let next_second = || tokio::time::sleep(std::time::Duration::from_millis(1100));
    next_second().await;
    operator::suspend(&server.pool, "owner").await.unwrap();
    let role = pb::CreateRole {
        name: "Helpers".into(),
        ..Default::default()
    };
    let kick = pb::Kick {
        member: cy.id().to_vec(),
        ..Default::default()
    };
    for (case, at, change) in [
        ("an invite", now(), invite(b"since")),
        ("an invite, dated ahead", now() + 200, invite(b"ahead")),
        ("a role", now(), Change::CreateRole(role)),
        ("a removal", now(), Change::Kick(kick)),
    ] {
        let entry = signed(&head, at, change);
        let vouched = relay(&entry, head.sequence + 1);
        let refused = passing.relay(entry, vouched).await;
        let refused = refused.expect_err(case);
        // Apps take any other refusal of it for a server hiding changes.
        assert_eq!(code(&refused), ErrorCode::RateLimited, "{case}");
        assert_eq!(passing.head().await.sequence, head.sequence, "{case}");
    }
    let vouched = relay(&before, head.sequence + 1);
    passing.relay(before, vouched).await.unwrap();

    // Resumed, they are taken at their word again, for the time before too.
    let head = passing.head().await;
    let meanwhile = signed(&head, now(), invite(b"meanwhile"));
    operator::resume(&server.pool, "owner").await.unwrap();
    let vouched = relay(&meanwhile, head.sequence + 1);
    passing.relay(meanwhile, vouched).await.unwrap();

    let head = passing.head().await;
    let before = signed(&head, now(), invite(b"before it went"));
    next_second().await;
    let here = &server.app.config.domain;
    operator::delete(&server.pool, here, "owner", true)
        .await
        .unwrap();
    let since = signed(&head, now(), invite(b"since it went"));
    let vouched = relay(&since, head.sequence + 1);
    let refused = passing.relay(since, vouched).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited);
    let vouched = relay(&before, head.sequence + 1);
    passing.relay(before, vouched).await.unwrap();
}

/// The tables in which any column holds `key`.
pub async fn tables_holding(pool: &PgPool, key: &PublicKey) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE' ORDER BY 1",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    // One question for all: one for each column took minutes among other tests.
    let each: Vec<String> = tables
        .iter()
        .map(|t| {
            format!(
                "SELECT '{t}'::text WHERE EXISTS (SELECT 1 FROM \"{t}\" AS r
                 WHERE position($1 IN r::text) > 0 OR position($2 IN r::text) > 0)"
            )
        })
        .collect();
    let hex: String = key.to_vec().iter().map(|b| format!("{b:02x}")).collect();
    let mut holding: Vec<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(each.join(" UNION ALL ")))
            .bind(hex)
            .bind(b64(key.to_vec()))
            .fetch_all(pool)
            .await
            .unwrap();
    holding.sort();
    holding
}

/// Deleted, an account's keys stand nowhere but in the log of a community
/// that lists them, and with it in their steps. Its name goes to nobody else,
/// and nobody makes an account with its steps again, a member of the community
/// included.
#[tokio::test]
async fn a_deleted_account_leaves_its_keys_nowhere_else() {
    let (server, _owner, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::spread(&server);
    let (ada, token) = register(&http, "ada", "pw", invited(b"code")).await;
    let (mut bob, bobs) = register(&http, "bob", "pw", invited(b"code")).await;
    let (cy, _) = register(&http, "cy", "pw", invited(b"code")).await;
    // Bob took a stolen phone off, which was off since.
    let (stolen, _) = another_at(&http, &bobs, &mut bob).await;
    let stolen = stolen.device.public();
    take_off(&http, &bobs, &mut bob, &[stolen], "pw").await;
    // Two of the devices open what they keep by a share here.
    for (token, id) in [(&token, 1), (&bobs, 2)] {
        let put = put_share(&http, token, lock_put(id, &[7], None)).await;
        assert_eq!(put.status, 204, "{put:?}");
    }
    joins(&server, &cy, b"code").await;
    // What a member's device leaves ready, and where it was last seen.
    for kept in [
        "INSERT INTO key_packages (device_key, package) VALUES ($1, '')",
        "INSERT INTO member_presence (identity_key, prefix) VALUES ($2, 'x')",
        "INSERT INTO attestations (signer, head_sequence, created_at, attestation)
         VALUES ($2, 1, 1, '')",
        "INSERT INTO commit_senders (space, group_name, epoch, identity) VALUES (0, 1, 1, $2)",
        "INSERT INTO commit_pace (space, group_name, identity, full_at, following_full_at, counted_at)
         VALUES (0, 1, $2, now() + interval '1 day', now(), now())",
    ] {
        let kept = format!("WITH keys AS (SELECT $1::bytea, $2::bytea) {kept}");
        sqlx::query(sqlx::AssertSqlSafe(kept))
            .bind(cy.device.public().to_vec())
            .bind(cy.id().to_vec())
            .execute(&server.pool)
            .await
            .unwrap();
    }
    let held = tables_holding(&server.pool, &ada.id()).await;
    assert!(held.contains(&"home_accounts".into()), "{held:?}");
    let (mut open, _) = Client::login(&server, &ada).await;

    let order = async |way: &SigningKey, of: &PublicKey| {
        home::ordered(&http, WayOrder::Delete, way, of).await
    };
    let delete = async |mut order: Value, check: bool| {
        order["check"] = json!(check);
        let answer = http.post_json_as("/v1/account/delete", &token, order);
        answer.await.status
    };
    let (hers, theirs) = (ada.recovery.signing_key(), bob.recovery.signing_key());
    for (what, way, of) in [
        ("another's recovery key", &theirs, ada.id()),
        ("for another account", &hers, bob.id()),
        ("the device alone", &ada.device, ada.id()),
    ] {
        let order = order(way, &of).await;
        assert_eq!(delete(order.clone(), true).await, 403, "{what}");
        assert_eq!(delete(order, false).await, 403, "{what}");
    }
    let by_password = order(&ada.password, &ada.id()).await;
    assert_eq!(delete(by_password, true).await, 204);
    let order = order(&hers, &ada.id()).await;
    assert_eq!(delete(order.clone(), true).await, 204);
    assert_eq!(home::me(&http, &token).await, 200);
    assert_eq!(delete(order, false).await, 204);
    assert!(open.closes().await, "its connection");
    assert_eq!(lock_open(&http, 1, 7).await.status, 404);
    let refused = Client::try_login(&server, &ada).await.1.unwrap_err();
    assert!(refused.message.contains("deleted"), "{refused:?}");
    let here = server.app.config.domain.clone();
    for name in ["bob", "cy"] {
        operator::delete(&server.pool, &here, name, false)
            .await
            .unwrap();
    }
    // As the hourly upkeep does.
    moose_server::forget_unlisted(&server.app).await.unwrap();
    for key in [
        ada.id(),
        ada.device.public(),
        bob.id(),
        bob.device.public(),
        stolen,
    ] {
        let held = tables_holding(&server.pool, &key).await;
        assert!(held.is_empty(), "{held:?}");
    }
    assert_eq!(lock_open(&http, 2, 7).await.status, 200, "still his");
    let held = tables_holding(&server.pool, &cy.id()).await;
    assert_eq!(held, ["account_chains", "account_steps", "governance_log"]);
    let held = tables_holding(&server.pool, &cy.device.public()).await;
    assert_eq!(held, ["account_steps", "governance_log"]);

    // A device that looks for itself hears of a deletion that its person
    // ordered, and of no other.
    for (who, said) in [(&ada, 410), (&bob, 404), (&cy, 200)] {
        let id = b64(who.id().to_vec());
        let url = http.url(&format!("/.well-known/moose/account/{id}"));
        let said_now = http.client.get(url).send().await.unwrap().status();
        assert_eq!(said_now, said);
    }

    for person in [&ada, &bob, &cy] {
        let again = Registering::begin(&http, "again", "pw", invited(b"code")).await;
        let again = again.unwrap_or_else(|refused| panic!("{refused:?}"));
        let refused = again.finish(&http, new_account(person)).await;
        assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
        let refused = made_again(&http, person, invited(b"code")).await;
        assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
    }
    let named = register_refused(&http, "ada", "pw", invited(b"code")).await;
    assert_eq!(named.status, 409, "{named:?}");
}

/// Without its owner, nobody could manage a community here.
#[tokio::test]
async fn the_owner_of_a_community_here_is_deleted_only_by_the_operator_who_insists() {
    let (server, owner, _client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    make_home_account(&server, &owner, "owner").await;
    let token = session(&http, &owner).await;
    let way = owner.recovery.signing_key();
    let order = home::ordered(&http, WayOrder::Delete, &way, &owner.id()).await;
    let refused = http.post_json_as("/v1/account/delete", &token, order).await;
    assert_eq!(refused.status, 409, "{refused:?}");
    let here = &server.app.config.domain;
    let refused = operator::delete(&server.pool, here, "owner", false).await;
    assert!(matches!(refused, Err(operator::Refusal::Owner(_))));
    operator::delete(&server.pool, here, "owner", true)
        .await
        .unwrap();
}

/// Nobody hands the community to someone whose account the operator
/// suspended, whoever sends what they signed before.
#[tokio::test]
async fn a_suspended_account_is_not_offered_the_community_and_does_not_take_it() {
    let (server, owner, mut client) = founded_with_invite(b"code", 0).await;
    let http = Http::new(&server);
    let (ada, _) = register(&http, "ada", "pw", invited(b"code")).await;
    joins(&server, &ada, b"code").await;
    let log = client.entries().await.unwrap();
    let root = entry_hash(&log[0]).to_vec();
    let offer = |log: &[Signed]| {
        let log = Community::replay(log).unwrap();
        Change::SetCommunity(log.offer(&owner.recovery, &ada.id(), now()).unwrap())
    };

    operator::suspend(&server.pool, "ada").await.unwrap();
    let entry = client.entry(owner.signer(), offer(&log)).await;
    let refused = client.submit(entry).await.unwrap_err();
    assert!(refused.message.starts_with("Their account"), "{refused:?}");

    // Offered before, and accepted after, by way of a member.
    operator::resume(&server.pool, "ada").await.unwrap();
    let entry = client.entry(owner.signer(), offer(&log)).await;
    client.submit(entry).await.unwrap();
    operator::suspend(&server.pool, "ada").await.unwrap();
    let from = owner.id().to_vec();
    let take_over = Change::TakeOver(pb::TakeOver { from });
    let entry = client.entry(ada.signer(), take_over).await;
    let next = client.head().await.sequence + 1;
    let relay = vouch(&owner, &root, next, &entry);
    // Apps take any other refusal of it for a server hiding changes.
    let refused = client.relay(entry.clone(), relay.clone()).await;
    assert_eq!(code(&refused.unwrap_err()), ErrorCode::RateLimited);

    operator::resume(&server.pool, "ada").await.unwrap();
    let (mut hers, _) = Client::login(&server, &ada).await;
    hers.submit(entry).await.unwrap();
    let here = &server.app.config.domain;
    let refused = operator::delete(&server.pool, here, "ada", false).await;
    assert!(matches!(refused, Err(operator::Refusal::Owner(_))));
}
