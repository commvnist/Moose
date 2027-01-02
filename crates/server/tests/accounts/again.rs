//! Who has no account here: an account that the server lost and a device
//! makes again, and whoever signs in without one.

use super::*;
use moose_server::operator;

/// A server that was put back to before Alice made her account, though its
/// community's log lists her: she has given that back already.
struct Lost {
    server: TestServer,
    http: Http,
    alice: Person,
    at_phone: Person,
}

impl Lost {
    async fn new() -> Self {
        let (server, _, _client) = founded_with_invite(b"welcome", 0).await;
        let http = Http::spread(&server);
        let (mut alice, token) = register(&http, "alice", "pw", invited(b"welcome")).await;
        let (at_phone, _) = another_at(&http, &token, &mut alice).await;
        joins(&server, &alice, b"welcome").await;
        sql(
            &server,
            "DELETE FROM home_accounts WHERE name = 'alice'; DELETE FROM account_chains c
             WHERE NOT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = c.account)",
        )
        .await;
        Self {
            server,
            http,
            alice,
            at_phone,
        }
    }
}

/// Nobody types anything: the chain says that all that comes is the
/// account's, and the device says what they sign in as.
#[tokio::test]
async fn a_device_of_a_member_makes_a_lost_account_again() {
    let lost = Lost::new().await;
    let http = &lost.http;
    assert_eq!(sign_in(http, &lost.alice).await.status, 404);
    // Either device does, and the session is that device's.
    let made = made_again(http, &lost.at_phone, json!({})).await;
    assert_eq!(made.status, 200, "{made:?}");
    assert_eq!(made.body["name"], "alice");
    let held: Vec<Vec<u8>> = sqlx::query_scalar("SELECT device_key FROM account_sessions")
        .fetch_all(&lost.server.pool)
        .await
        .unwrap();
    assert_eq!(held, [lost.at_phone.device.public().to_vec()]);
    assert_eq!(home::me(http, &made.token()).await, 200);
    let kept = vault_of(http, &made.token()).await;
    assert_eq!(kept, (1, VAULT.map(String::from).to_vec()));

    let held = chain_of(http, &lost.alice).await;
    assert_eq!(held.head(), lost.alice.state.head());
    assert_eq!(password_login(http, "alice", "pw").await.status, 200);
    session(http, &lost.alice).await;
}

/// The log and the account's steps tell nobody what somebody signs in as, so
/// a server that lost the sign-up hears it of the account's own device.
#[tokio::test]
async fn login_name_comes_back_after_restore() {
    let mut lost = Lost::new().await;
    let http = &lost.http;
    register(http, "robert", "another", invited(b"welcome")).await;
    let told: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT entry FROM governance_log UNION ALL SELECT signed FROM account_steps",
    )
    .fetch_all(&lost.server.pool)
    .await
    .unwrap();
    assert!(!told.is_empty());
    for name in ["alice", "robert"] {
        let holds = |bytes: &Vec<u8>| bytes.windows(name.len()).any(|w| w == name.as_bytes());
        assert!(!told.iter().any(holds), "{name}");
    }

    // Not one that somebody else signs in as by now.
    lost.alice.name = "robert".into();
    let refused = made_again(http, &lost.alice, json!({})).await;
    assert_eq!(refused.status, 409, "{refused:?}");
    lost.alice.name = "Alice".into();
    let made = made_again(http, &lost.alice, json!({})).await;
    assert_eq!(made.status, 200, "{made:?}");
    assert_eq!(made.body["name"], "alice");
    assert_eq!(password_login(http, "alice", "pw").await.status, 200);
}

#[tokio::test]
async fn an_account_is_made_again_only_by_its_own_device_and_from_what_its_steps_name() {
    let lost = Lost::new().await;
    let http = &lost.http;
    let stranger = lost.alice.on(&SigningKey::generate());
    let refused = made_again(http, &stranger, json!({})).await;
    assert_eq!(refusal(&refused), (401, "NOT_AUTHENTICATED"));

    // The password of another renewal, as a device that missed the newest
    // one holds it.
    let mut before = lost.alice.clone();
    before.kept.as_mut().unwrap().upload = entered_alone("before").upload;
    let refused = made_again(http, &before, json!({})).await;
    assert_eq!(refusal(&refused), (400, "MALFORMED"));

    // An answer to a challenge is spent, whatever came of it.
    let mut shows = shown(http, &lost.alice).await;
    let again = async |shows: &Value| {
        let mut body = json!({
            "name": lost.alice.name,
            "record": b64(&lost.alice.kept.as_ref().unwrap().upload),
            "made": {
                "steps": steps_of(&lost.alice, 0),
                "vault": [],
                "wraps": lost.alice.kept.as_ref().unwrap().wraps(),
                "devices": {},
            },
        });
        let more = shows.as_object().unwrap().clone();
        body.as_object_mut().unwrap().extend(more);
        http.post("/v1/account/again", body).await
    };
    // Sealed to none of its two devices.
    assert_eq!(again(&shows).await.status, 400);
    assert_eq!(refusal(&again(&shows).await), (400, "NOT_FOUND"));
    // Signed for another account.
    shows = shown(http, &Person::new()).await;
    assert_eq!(refusal(&again(&shows).await), (401, "NOT_AUTHENTICATED"));

    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM home_accounts WHERE name = 'alice'")
        .fetch_one(&lost.server.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// Whoever isn't in the community here comes as they came the first time.
#[tokio::test]
async fn somebody_else_makes_a_lost_account_again_by_an_invite() {
    let (server, _, _client) = founded_with_invite(b"welcome", 0).await;
    let http = Http::spread(&server);
    let lost = entered_alone("pw").person("bob", now());
    let refused = made_again(&http, &lost, json!({})).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
    let made = made_again(&http, &lost, invited(b"welcome")).await;
    assert_eq!(made.status, 200, "{made:?}");

    // The first account of a server was lost nowhere.
    let fresh = server_behind_a_proxy().await;
    let at_fresh = Http::spread(&fresh);
    let refused = made_again(&at_fresh, &lost, claim(&fresh)).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
}

/// A device that was stolen and then taken off knows all that it takes to
/// make an account from before.
#[tokio::test]
async fn no_account_is_made_from_steps_older_than_the_log_s() {
    let mut lost = Lost::new().await;
    let http = &lost.http;
    let stolen = lost.at_phone.clone();
    // Alice took the phone off, which the log here tells already.
    lost.alice.remove(&stolen.device.public());
    let (mut client, _) = Client::login(&lost.server, &lost.alice).await;
    let told = client.entry(lost.alice.signer(), lost.alice.steps()).await;
    client.submit(told).await.unwrap();
    sql(
        &lost.server,
        "DELETE FROM home_accounts WHERE name LIKE 'p%'; DELETE FROM account_chains c
         WHERE NOT EXISTS (SELECT 1 FROM home_accounts WHERE identity_key = c.account)",
    )
    .await;

    let refused = made_again(http, &stolen, json!({})).await;
    assert_eq!(refusal(&refused), (401, "NOT_AUTHENTICATED"));
    let mut theirs = stolen.clone();
    theirs.add_device();
    let refused = made_again(http, &theirs, json!({})).await;
    assert_eq!(refusal(&refused), (409, "STALE_HEAD"));
    let holds: i64 = sqlx::query_scalar("SELECT count(*) FROM home_accounts")
        .fetch_one(&lost.server.pool)
        .await
        .unwrap();
    assert_eq!(holds, 0);
}

/// What a stolen device holds replaces nothing.
#[tokio::test]
async fn whoever_has_an_account_here_makes_none_again() {
    let lost = Lost::new().await;
    let http = &lost.http;
    let made = made_again(http, &lost.alice, json!({})).await;
    assert_eq!(made.status, 200, "{made:?}");
    for who in [&lost.alice, &lost.at_phone] {
        let refused = made_again(http, who, json!({})).await;
        assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
        assert_eq!(
            refused.body["message"],
            "You already have an account here. Sign in to it instead."
        );
    }
    assert_eq!(home::me(http, &made.token()).await, 200);

    // Nor does one that is suspended or was deleted come back so.
    operator::suspend(&lost.server.pool, "alice").await.unwrap();
    let refused = made_again(http, &lost.alice, json!({})).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
    let here = &lost.server.app.config.domain;
    operator::delete(&lost.server.pool, here, "alice", false)
        .await
        .unwrap();
    let refused = made_again(http, &lost.alice, json!({})).await;
    assert_eq!(refusal(&refused), (403, "NOT_PERMITTED"));
}

/// Whoever has no account here doesn't sign in, a member of its community
/// included, and nothing is kept of them.
#[tokio::test]
async fn nobody_signs_in_without_an_account() {
    let lost = Lost::new().await;
    let stranger = Person::new();
    for person in [&stranger, &lost.alice] {
        for steps in [vec![], person.state.signed()] {
            let (mut client, refused) = Client::login_giving(&lost.server, person, steps).await;
            assert_eq!(refused.unwrap_err().code(), ErrorCode::NotAuthenticated);
            assert!(client.closes().await, "the connection");
        }
    }
    let kept = super::operator::tables_holding(&lost.server.pool, &stranger.id()).await;
    assert!(kept.is_empty(), "{kept:?}");

    let made = made_again(&lost.http, &lost.alice, json!({})).await;
    assert_eq!(made.status, 200, "{made:?}");
    let (_client, ready) = Client::login_without_account(&lost.server, &lost.alice).await;
    assert!(ready.unwrap().member);
}

/// What the operator deleted or suspended stays shut, whoever's log knows
/// its person.
#[tokio::test]
async fn a_member_whose_account_is_suspended_or_deleted_does_not_sign_in() {
    let (server, _owner, _client) = founded_with_invite(b"code", 0).await;
    let alice = Person::new();
    joins(&server, &alice, b"code").await;
    make_home_account(&server, &alice, "alice").await;
    let signs_in = async || {
        let (_, ready) = Client::login_without_account(&server, &alice).await;
        ready.map_err(|e| e.message)
    };
    signs_in().await.unwrap();
    operator::suspend(&server.pool, "alice").await.unwrap();
    assert!(signs_in().await.unwrap_err().contains("suspended"));
    operator::resume(&server.pool, "alice").await.unwrap();
    signs_in().await.unwrap();
    let here = &server.app.config.domain;
    operator::delete(&server.pool, here, "alice", false)
        .await
        .unwrap();
    assert!(signs_in().await.unwrap_err().contains("deleted"));
}
