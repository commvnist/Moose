//! What a server put back to a backup takes until its record is whole again
//! (src/collecting.rs).
//!
//! Set MOOSE_TEST_DATABASE_URL as tests/gateway.rs says, and
//! MOOSE_TEST_VALKEY_URL as tests/fanout.rs does.

mod common;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::*;
use moose_core::community::{Community, sign_vouch};
use moose_server::collecting::{LONGEST, NOBODY_CAME, OTHERS_FOLLOW};
use moose_server::community::Failure;

/// A conversation whose server went back in time.
struct Restored {
    server: TestServer,
    owner: Person,
    /// The change the server lost, which the owner's app has.
    lost: Signed,
    /// What the owner's app has, the lost change included.
    known: Community,
    joiner: Person,
}

/// The server had the founding and an invite when it was backed up, and took
/// one more change since. `declared`: its owner says that it went back.
async fn restored(declared: bool) -> Restored {
    let (server, owner, mut client) = founded().await;
    let first = client.entry(&owner.identity, invite(b"welcome")).await;
    client.submit(first).await.unwrap();
    let lost = client.entry(&owner.identity, invite(b"later")).await;
    client.submit(lost.clone()).await.unwrap();
    let known = Community::replay(&client.entries().await.unwrap()).unwrap();
    drop(client);
    sqlx::query("DELETE FROM governance_log WHERE sequence > 1")
        .execute(&server.pool)
        .await
        .unwrap();
    let mut db = server.pool.acquire().await.unwrap();
    for sql in [
        match declared {
            true => "SET moose.went_back = 'yes'",
            false => "SET moose.went_back = ''",
        },
        include_str!("../../../deploy/after-restore.sql"),
        "RESET moose.went_back",
    ] {
        sqlx::raw_sql(sql).execute(&mut *db).await.unwrap();
    }
    drop(db);
    Restored {
        server: server.restart_with(|_| {}).await,
        owner,
        lost,
        known,
        joiner: Person::new(),
    }
}

impl Restored {
    /// What becomes of a join signed and sent `later` seconds from now.
    async fn join(&self, later: u64) -> Result<u64, (ErrorCode, String)> {
        self.join_made(later, 0).await
    }

    /// The same, signed `ago` seconds before it is sent.
    async fn join_made(&self, later: u64, ago: u64) -> Result<u64, (ErrorCode, String)> {
        let log = &self.server.app.community;
        let head = log.head().await.unwrap();
        let (at, who) = (now() + later, &self.joiner);
        let previous = Some(head.hash.try_into().unwrap());
        let join = join(who, b"welcome");
        let entry = sign_entry(&who.identity, head.sequence + 1, previous, at - ago, join);
        let (id, device) = (who.id(), who.device.public());
        let taken = log.submit(&id, &device, &entry, "", None, None, None, at);
        match taken.await {
            Ok(taken) => Ok(taken.sequence),
            Err(Failure::Refused(e)) => Err((e.code, e.message)),
            Err(e) => panic!("{e:?}"),
        }
    }

    async fn is_held(&self, later: u64) -> bool {
        match self.join(later).await {
            Ok(_) => false,
            Err((_, says)) if says.contains("put back to a backup") => true,
            Err(e) => panic!("{e:?}"),
        }
    }

    /// The owner's app connects, whose record ends at `known`.
    async fn owner_knows(&self, known: Option<u64>) -> Client {
        app_knows(&self.server, &self.owner, known).await
    }

    async fn restart(self) -> Self {
        let server = self.server.restart_with(|_| {}).await;
        Self { server, ..self }
    }
}

/// `person`'s app connects and asks for what comes after `known`.
async fn app_knows(server: &TestServer, person: &Person, known: Option<u64>) -> Client {
    let (mut client, ready) = Client::login(server, person).await;
    assert!(ready.member);
    let asked = pb::GetEntries {
        after: known.unwrap_or(0),
        from_start: known.is_none(),
        limit: 500,
        reads_take_over: true,
    };
    client.request(Request::GetEntries(asked)).await.unwrap();
    client
}

#[tokio::test]
async fn nobody_joins_a_server_put_back_to_a_backup_before_its_lost_changes_are_back() {
    let r = restored(true).await;
    let (code, says) = r.join(0).await.unwrap_err();
    assert_eq!(code, ErrorCode::RateLimited, "{says}");
    assert_eq!(
        says,
        "This server was put back to a backup and is still collecting what changed since. Try again in a few minutes."
    );
    // The app sends it again each second. Before it is too old, it is told
    // for the person to read.
    let (code, _) = r.join_made(0, 280).await.unwrap_err();
    assert_eq!(code, ErrorCode::EntryRefused);

    // The page of an invite says the same, of one that is lost as well.
    let ask = async |code: &[u8]| {
        reqwest::Client::new()
            .post(format!("http://{}/v1/invite", r.server.addr))
            .json(&serde_json::json!({ "invite_code": B64.encode(code) }))
            .send()
            .await
            .unwrap()
    };
    for code in [b"welcome".as_slice(), b"later"] {
        let answer = ask(code).await;
        assert_eq!(answer.status(), 429);
        assert!(answer.headers().contains_key("retry-after"));
        let answer: serde_json::Value = answer.json().await.unwrap();
        assert_eq!(answer["code"], "RATE_LIMITED");
        assert_eq!(answer["message"], says);
    }

    // The owner's app knows more, and gives it back; its own new changes
    // wait meanwhile, as everyone's.
    let mut app = r.owner_knows(Some(2)).await;
    let own = app.entry(&r.owner.identity, invite(b"new")).await;
    let refused = app.submit(own).await.unwrap_err();
    assert_eq!(common::code(&refused), ErrorCode::RateLimited);
    assert!(
        r.is_held(OTHERS_FOLLOW + 1).await,
        "a change is still missing"
    );
    let hash = r.known.head_hash;
    let vouch = sign_vouch(&r.owner.identity, &r.known, 2, hash, now());
    let relay = pb::Relay {
        attester: r.owner.id().to_vec(),
        attestation: Some(vouch),
    };
    app.relay(r.lost.clone(), relay).await.unwrap();
    assert!(r.is_held(0).await, "others may know more");
    assert_eq!(r.join(OTHERS_FOLLOW + 1).await.unwrap(), 3);
    assert_eq!(ask(b"later").await.status(), 200);
    // Over for good, also for a server started again.
    let mut r = r.restart().await;
    r.joiner = Person::new();
    assert_eq!(r.join(OTHERS_FOLLOW + 2).await.unwrap(), 4);
}

#[tokio::test]
async fn an_app_that_knows_less_than_the_backup_proves_nothing() {
    let r = restored(true).await;
    drop(r.owner_knows(Some(0)).await);
    // Nor once it caught up here, or a new device that has no record.
    drop(r.owner_knows(Some(1)).await);
    let r = r.restart().await;
    drop(r.owner_knows(Some(1)).await);
    assert!(r.is_held(LONGEST + 60).await);
    let (code, says) = r.join(LONGEST + 60).await.unwrap_err();
    assert_eq!(code, ErrorCode::EntryRefused);
    assert!(
        says.contains("once another member has opened the app"),
        "{says}"
    );
    assert!(r.is_held(NOBODY_CAME - 60).await);
    // Nobody who knew it comes back: it isn't shut for good.
    assert!(!r.is_held(NOBODY_CAME + 60).await);
}

#[tokio::test]
async fn an_app_that_knows_as_much_as_the_backup_ends_the_wait_unless_another_knows_more() {
    let r = restored(true).await;
    drop(r.owner_knows(Some(1)).await);
    assert!(r.is_held(OTHERS_FOLLOW - 10).await);
    // Remembered by a server started again meanwhile.
    let r = r.restart().await;
    assert!(r.is_held(0).await);
    assert!(!r.is_held(OTHERS_FOLLOW + 1).await);
}

#[tokio::test]
async fn nobody_holds_the_others_up_for_ever_by_naming_changes_nobody_has() {
    let r = restored(true).await;
    drop(r.owner_knows(Some(u64::MAX)).await);
    assert!(r.is_held(LONGEST - 60).await);
    let r = r.restart().await;
    drop(r.owner_knows(Some(u64::MAX)).await);
    assert!(!r.is_held(LONGEST + 1).await);
}

#[tokio::test]
async fn a_server_that_lost_nothing_or_went_back_long_ago_takes_changes_at_once() {
    let r = restored(false).await;
    assert_eq!(r.join(0).await.unwrap(), 2);

    let r = restored(true).await;
    sqlx::query(
        "UPDATE server_settings SET value = convert_to(jsonb_set(
             convert_from(value, 'UTF8')::jsonb, '{at}', to_jsonb($1::bigint))::text, 'UTF8')
         WHERE name = 'restored'",
    )
    .bind((now() - NOBODY_CAME - 60) as i64)
    .execute(&r.server.pool)
    .await
    .unwrap();
    let r = r.restart().await;
    assert_eq!(r.join(0).await.unwrap(), 2);

    // A community set up after the restore lacks nothing.
    let r = restored(true).await;
    sqlx::query("UPDATE governance_log SET appended_at = now() + interval '5 seconds'")
        .execute(&r.server.pool)
        .await
        .unwrap();
    let r = r.restart().await;
    assert_eq!(r.join(0).await.unwrap(), 2);
}

#[tokio::test]
async fn what_one_process_heard_counts_for_the_others() {
    let url = std::env::var("MOOSE_TEST_VALKEY_URL").expect("set MOOSE_TEST_VALKEY_URL");
    let mut r = restored(true).await;
    let pool = r.server.pool.clone();
    r.server = r
        .server
        .restart_with(|config| config.valkey_url = Some(url.clone()))
        .await;
    let other = TestServer::start_configured(pool, |config| config.valkey_url = Some(url)).await;
    assert!(r.is_held(LONGEST + 1).await);
    drop(app_knows(&other, &r.owner, Some(2)).await);
    assert!(r.is_held(LONGEST - 60).await, "a change is still missing");
    assert_eq!(r.join(LONGEST + 1).await.unwrap(), 2);
    // That the wait is over counts for the other as well.
    r.server = other;
    r.joiner = Person::new();
    r.server.app.community.sync().await.unwrap();
    assert_eq!(r.join(LONGEST + 2).await.unwrap(), 3);
}
