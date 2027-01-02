//! What is wrong with a server for longer (trouble.rs): what the owner's own
//! address is told, where it can lead, and what administrators hear. And what
//! the owner asks of its machine (asks.rs).

mod common;

use std::time::Duration;

use common::*;
use moose_core::permissions::Permissions;
use tokio::sync::mpsc;

/// A server that has had a full disk for `ago`, and whose address is `at`.
async fn full_for(ago: &str, any_endpoint: bool, at: &str) -> (TestServer, Client, Person) {
    let folder = media_dir();
    std::fs::create_dir_all(&folder).unwrap();
    let noted = "format: 2\nwritten: 9999-01-01T00:00:00Z\ndisk-used-percent: 100\n";
    std::fs::write(folder.join("state"), noted).unwrap();
    let (server, owner, client) = founded_with(|c| {
        c.host_state = Some(folder.join("state"));
        c.push_any_endpoint = any_endpoint;
        c.notice_url = Some(at.parse().unwrap());
    })
    .await;
    look(&server).await;
    sqlx::query("UPDATE host_troubles SET since = now() - $1::text::interval")
        .bind(ago)
        .execute(&server.pool)
        .await
        .unwrap();
    (server, client, owner)
}

async fn look(server: &TestServer) {
    moose_server::trouble::look(&server.app).await.unwrap();
}

/// What stands for the owner's address: answers `status`, pointing `to`.
async fn address(status: u16, to: String) -> (String, mpsc::UnboundedReceiver<String>) {
    let (asked, heard) = mpsc::unbounded_channel();
    let app = axum::Router::new().fallback(move |headers: axum::http::HeaderMap, body: String| {
        let _ = asked.send(format!("{headers:?} {body}"));
        let answer = axum::http::StatusCode::from_u16(status).unwrap();
        async move { (answer, [("location", to)]) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/topic", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, heard)
}

#[tokio::test]
async fn an_address_is_told_once_of_what_lasts_and_nothing_of_the_server() {
    let (at, mut heard) = address(200, String::new()).await;
    let (server, _client, _) = full_for("9 minutes", true, &at).await;
    look(&server).await;
    assert!(heard.try_recv().is_err(), "it may be over in a minute");
    let past = |table: &'static str| {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE host_troubles SET {table}"
        )))
        .execute(&server.pool)
    };
    past("since = now() - interval '11 minutes'").await.unwrap();
    look(&server).await;
    let said = heard.try_recv().expect("the address is told");
    assert!(
        said.contains("Your Moose server's disk is nearly full."),
        "{said}"
    );
    let domain = server.app.config.domain.to_string();
    assert!(!said.contains(&domain), "{said}");
    look(&server).await;
    past("told_at = now() - interval '6 days'").await.unwrap();
    look(&server).await;
    assert!(heard.try_recv().is_err(), "told already");
    past("told_at = now() - interval '8 days'").await.unwrap();
    look(&server).await;
    heard.try_recv().expect("it is told again after a week");
    // A clock that was a year ahead is right again.
    past("since = now() + interval '1 year', told_at = now() + interval '1 year'")
        .await
        .unwrap();
    look(&server).await;
    assert!(
        heard.try_recv().is_err(),
        "it began now, as far as is known"
    );
    past("since = since - interval '11 minutes'").await.unwrap();
    look(&server).await;
    heard.try_recv().expect("it is told once it lasts");
}

#[tokio::test]
async fn an_address_is_told_of_a_clock_that_went_days_ahead() {
    for (hours, told) in [(8 * 24, true), (10, false)] {
        let (at, mut heard) = address(200, String::new()).await;
        let pool = fresh_database().await;
        let then = moose_server::gateway::now_seconds() - hours * 3600;
        let kept = format!(r#"{{"at":{then}}}"#);
        moose_server::db::set_setting(&pool, moose_server::expiry::CLOCK, kept.as_bytes())
            .await
            .unwrap();
        let server = TestServer::start_configured(pool, |c| {
            c.push_any_endpoint = true;
            c.notice_url = Some(at.parse().unwrap());
        })
        .await;
        look(&server).await;
        sqlx::query("UPDATE host_troubles SET since = since - interval '11 minutes'")
            .execute(&server.pool)
            .await
            .unwrap();
        look(&server).await;
        let mut said = Vec::new();
        while let Ok(one) = heard.try_recv() {
            said.push(one);
        }
        let of_it = said
            .iter()
            .any(|s| s.contains("The clock of your Moose server"));
        assert_eq!(of_it, told, "{hours} hours: {said:?}");
    }
}

#[tokio::test]
async fn an_address_is_told_when_new_versions_stay_away_though_they_should_install_themselves() {
    let folder = media_dir();
    std::fs::create_dir_all(&folder).unwrap();
    let (at, mut heard) = address(200, String::new()).await;
    let (server, _owner, _client) = founded_with(|c| {
        c.host_state = Some(folder.join("state"));
        c.push_any_endpoint = true;
        c.notice_url = Some(at.parse().unwrap());
    })
    .await;
    let mut told = async |more: &str| {
        let noted = format!("format: 2\nwritten: 9999-01-01T00:00:00Z\nupdates: on\n{more}");
        std::fs::write(folder.join("state"), noted).unwrap();
        look(&server).await;
        sqlx::query("UPDATE host_troubles SET since = since - interval '11 minutes'")
            .execute(&server.pool)
            .await
            .unwrap();
        look(&server).await;
        heard.try_recv().ok()
    };
    let early = told("").await;
    assert!(!early.is_some_and(|said| said.contains("new version")));
    let said = told("newer: 0.11.1\n").await.expect("the address is told");
    assert!(said.contains("hasn't installed itself"), "{said}");
}

/// Weeks before nobody can use the server, once for each certificate, and
/// again only where it didn't get there.
#[tokio::test]
async fn an_address_is_told_once_of_each_certificate_that_is_not_renewed() {
    let folder = media_dir();
    std::fs::create_dir_all(&folder).unwrap();
    let note = |more: &str| {
        let noted = format!("format: 2\nwritten: 9999-01-01T00:00:00Z\n{more}");
        std::fs::write(folder.join("state"), noted).unwrap();
    };
    note("certificate-ends: 2027-01-20T04:00:00Z\n");
    let (at, mut heard) = address(200, String::new()).await;
    let (server, _owner, _client) = founded_with(|c| {
        c.host_state = Some(folder.join("state"));
        c.push_any_endpoint = true;
        c.notice_url = Some(at.parse().unwrap());
    })
    .await;
    let mut told_after = async |past: &'static str| {
        look(&server).await;
        sqlx::query(past).execute(&server.pool).await.unwrap();
        look(&server).await;
        let said: Vec<String> = std::iter::from_fn(|| heard.try_recv().ok()).collect();
        said.iter().filter(|s| s.contains("certificate")).count()
    };
    let lasts = "UPDATE host_troubles SET since = since - interval '11 minutes'";
    assert_eq!(told_after(lasts).await, 1);
    let weeks = "UPDATE host_troubles SET since = since - interval '15 days', told_at = told_at - interval '15 days'";
    assert_eq!(told_after(weeks).await, 0, "told already");
    // Renewed, and the next one isn't.
    note("");
    look(&server).await;
    note("certificate-ends: 2027-04-20T04:00:00Z\n");
    assert_eq!(told_after(lasts).await, 1);
    // One that didn't get there is due again, as with the others.
    let missed = "UPDATE host_troubles SET told_at = now() - interval '7 days'";
    assert_eq!(told_after(missed).await, 1);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Why it didn't get there is said, and not where that is.
#[tokio::test]
async fn a_test_that_fails_says_why_without_the_address() {
    let (server, _owner, _client) = founded_with(|c| {
        c.push_any_endpoint = false;
        c.notice_url = Some("https://localhost:9/secret-topic".parse().unwrap());
    })
    .await;
    let why = moose_server::trouble::test(&server.app.config).await;
    let why = why.unwrap().unwrap_err();
    assert!(why.contains("it has no public address"), "{why}");
    assert!(
        !why.contains("localhost") && !why.contains("secret"),
        "{why}"
    );
}

#[tokio::test]
async fn an_answer_of_the_address_sends_the_server_nowhere_and_is_tried_again_later() {
    let (inside, mut reached) = address(200, String::new()).await;
    let (at, mut heard) = address(307, inside).await;
    let (server, _client, _) = full_for("1 hour", true, &at).await;
    look(&server).await;
    look(&server).await;
    heard.try_recv().unwrap();
    assert!(heard.try_recv().is_err(), "not again within the hour");
    assert!(reached.try_recv().is_err());
    let again = "UPDATE host_troubles SET told_at = told_at - interval '1 hour'";
    sqlx::query(again).execute(&server.pool).await.unwrap();
    look(&server).await;
    heard.try_recv().expect("it is tried again");
}

/// The name could be made to lead inside after it was set.
#[tokio::test]
async fn an_address_that_leads_inside_is_never_reached() {
    let inside = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("https://localhost:{}/", inside.local_addr().unwrap().port());
    let (server, _client, _) = full_for("1 hour", false, &at).await;
    look(&server).await;
    let reached = tokio::time::timeout(Duration::from_millis(200), inside.accept()).await;
    assert!(reached.is_err(), "the server connected to itself");
}

#[tokio::test]
async fn administrators_are_told_after_a_week_that_the_owner_is_needed_and_no_more() {
    let (at, _heard) = address(200, String::new()).await;
    let (server, mut at_owner, owner) = full_for("6 days", true, &at).await;
    let entry = at_owner.entry(&owner.identity, invite(b"welcome")).await;
    at_owner.submit(entry).await.unwrap();
    let bob = Person::new();
    let (mut at_bob, _) = Client::login(&server, &bob).await;
    let entry = at_bob.entry(&bob.identity, join(&bob, b"welcome")).await;
    at_bob.submit(entry).await.unwrap();
    let ask = || Request::GetHostState(pb::GetHostState {});
    let refused = at_bob.request(ask()).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);

    let role = Change::CreateRole(pb::CreateRole {
        name: "admin".into(),
        permissions: Permissions::ADMINISTRATOR.0,
        ..Default::default()
    });
    let entry = at_owner.entry(&owner.identity, role).await;
    let role = at_owner.submit(entry).await.unwrap().sequence;
    let give = Change::SetMemberRoles(pb::SetMemberRoles {
        member: bob.id().to_vec(),
        roles: vec![role],
    });
    let entry = at_owner.entry(&owner.identity, give).await;
    at_owner.submit(entry).await.unwrap();
    for (since, needed) in [("6 days", false), ("8 days", true)] {
        sqlx::query("UPDATE host_troubles SET since = now() - $1::text::interval")
            .bind(since)
            .execute(&server.pool)
            .await
            .unwrap();
        let Reply::HostState(told) = at_bob.request(ask()).await.unwrap() else {
            panic!("another reply");
        };
        let expected = pb::HostState {
            now: told.now,
            needs_owner: needed,
            ..Default::default()
        };
        assert_eq!(*told, expected, "after {since}");
    }
    let Reply::HostState(told) = at_owner.request(ask()).await.unwrap() else {
        panic!("another reply");
    };
    assert!(told.disk_used_percent == 100 && !told.needs_owner && told.notice);
}

/// Nothing but the two wishes, from nobody but the owner, once an hour, and in
/// nothing but the two files that are there.
#[tokio::test]
async fn the_owner_alone_asks_the_machine_for_one_of_two_things() {
    let folder = media_dir();
    std::fs::create_dir_all(folder.join("asked")).unwrap();
    let note = |rest: &str| {
        let noted = format!("format: 2\nwritten: 9999-01-01T00:00:00Z\n{rest}");
        std::fs::write(folder.join("state"), noted).unwrap();
    };
    note("");
    let at = |name: &str| folder.join("asked").join(name);
    let (server, owner, mut at_owner) = founded_with(|c| {
        c.host_state = Some(folder.join("state"));
        c.host_asked = Some(folder.join("asked"));
    })
    .await;
    let entry = at_owner.entry(&owner.identity, invite(b"welcome")).await;
    at_owner.submit(entry).await.unwrap();
    let bob = Person::new();
    let (mut at_bob, _) = Client::login(&server, &bob).await;
    let entry = at_bob.entry(&bob.identity, join(&bob, b"welcome")).await;
    at_bob.submit(entry).await.unwrap();
    let role = Change::CreateRole(pb::CreateRole {
        name: "admin".into(),
        permissions: Permissions::ADMINISTRATOR.0,
        ..Default::default()
    });
    let entry = at_owner.entry(&owner.identity, role).await;
    let role = at_owner.submit(entry).await.unwrap().sequence;
    let give = Change::SetMemberRoles(pb::SetMemberRoles {
        member: bob.id().to_vec(),
        roles: vec![role],
    });
    let entry = at_owner.entry(&owner.identity, give).await;
    at_owner.submit(entry).await.unwrap();

    let ask = |wish: i32| Request::AskHost(pb::AskHost { wish });
    let (backup, update) = (pb::HostWish::Backup as i32, pb::HostWish::Update as i32);
    // The files aren't there, and none is made.
    let refused = at_owner.request(ask(backup)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Unavailable);
    assert!(!at("backup").exists());
    for name in ["backup", "update"] {
        std::fs::write(at(name), "").unwrap();
    }
    let refused = at_bob.request(ask(backup)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::NotPermitted);
    for unknown in [0, 3, -1] {
        let refused = at_owner.request(ask(unknown)).await.unwrap_err();
        assert_eq!(code(&refused), ErrorCode::Malformed, "{unknown}");
    }
    assert_eq!(std::fs::read(at("backup")).unwrap(), b"");

    let Reply::HostState(told) = at_owner.request(ask(backup)).await.unwrap() else {
        panic!("another reply");
    };
    assert!(told.backup_asked && !told.update_asked && told.hears);
    assert_eq!(std::fs::read(at("backup")).unwrap(), b"1");
    assert_eq!(std::fs::read(at("update")).unwrap(), b"");
    // Done by the machine.
    std::fs::write(at("backup"), "").unwrap();
    let refused = at_owner.request(ask(backup)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::RateLimited);
    assert_eq!(std::fs::read(at("backup")).unwrap(), b"");
    at_owner.request(ask(update)).await.unwrap();
    assert_eq!(std::fs::read(at("update")).unwrap(), b"1");
    let past = "UPDATE host_asks SET asked_at = now() - interval '61 minutes'";
    sqlx::query(past).execute(&server.pool).await.unwrap();
    // A machine that doesn't look any more isn't asked.
    std::fs::write(
        folder.join("state"),
        "format: 2\nwritten: 2026-01-02T03:04:05Z\n",
    )
    .unwrap();
    let refused = at_owner.request(ask(backup)).await.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::Unavailable);
    note("");
    at_owner.request(ask(backup)).await.unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}
