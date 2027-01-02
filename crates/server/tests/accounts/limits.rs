//! How often anybody may ask, and guess, and what is kept of where they were.

use super::*;

#[tokio::test]
async fn account_requests_from_one_network_are_rate_limited() {
    let server = server().await;
    let http = Http::new(&server);
    let mut limited = None;
    for attempt in 0..30 {
        let reply = http.post("/v1/account/challenge", json!({})).await;
        if reply.status == 429 {
            limited = Some((attempt, reply));
            break;
        }
    }
    let (attempt, reply) = limited.expect("a 429 within 30 attempts");
    assert_eq!(attempt, 20, "the burst is 20");
    assert_eq!(reply.code(), "RATE_LIMITED");
}

#[tokio::test]
async fn refusals_say_when_to_try_again_and_keep_the_error_form() {
    let server = server().await;
    let http = Http::new(&server);
    // A body of the wrong shape: the usual error body, not parser text.
    let wrong = http
        .client
        .post(http.url("/v1/account/password/login/start"));
    let wrong = wrong
        .header("content-type", "application/json")
        .body(r#"{"name":1}"#);
    let wrong = wrong.send().await.unwrap();
    assert_eq!(wrong.status(), 422);
    let body: Value = wrong.json().await.unwrap();
    assert_eq!(body["code"], "MALFORMED", "{body}");
    assert!(!body["reference"].as_str().unwrap().is_empty());
    // Past the limit, the answer says how long to wait, in its header as
    // in its words.
    for _ in 0..100 {
        let asked = http.client.post(http.url("/v1/account/challenge"));
        let r = asked.json(&json!({})).send().await.unwrap();
        if r.status() != 429 {
            continue;
        }
        let wait = r.headers()["retry-after"].to_str().unwrap();
        let wait: u64 = wait.parse().unwrap();
        let body: Value = r.json().await.unwrap();
        assert!(wait >= 1, "Retry-After {wait}");
        let said = body["message"].as_str().unwrap();
        assert!(said.contains(&moose_core::wait::after(wait)), "{body}");
        return;
    }
    panic!("no request was limited");
}

#[tokio::test]
async fn wrong_passwords_are_limited_per_name_and_network_and_starts_lock_no_one_out() {
    let server = server_behind_a_proxy().await;
    let mut http = Http::new(&server);
    http.forwarded_for = Some("10.1.0.1".into());
    register(&http, "owner", "pw", claim(&server)).await;
    // Anyone may start sign-ins for the name, from many networks: that
    // costs the owner nothing.
    for i in 0..15 {
        http.forwarded_for = Some(format!("10.0.{i}.1"));
        let (begun, _) = password_login_begun(&http, "owner", "guess").await;
        assert_eq!(begun.status, 200, "start {i}");
    }
    // Wrong passwords from one network: 10, and one more each 6 seconds,
    // then refused there.
    let started = std::time::Instant::now();
    let mut n = 0;
    while guess_is_taken(&mut http, "10.9.0.1".into()).await {
        n += 1;
        let most = 10 + started.elapsed().as_secs() / 6 + 1;
        assert!(n <= most, "{n} wrong passwords from one network");
    }
    assert!(n >= 10, "only {n} wrong passwords from one network");
    // The owner, on their own network, still signs in.
    http.forwarded_for = Some("10.1.0.1".into());
    assert_eq!(password_login(&http, "owner", "pw").await.status, 200);
}

/// Whether a wrong password for "owner" from `address` is looked at, and not
/// refused as one too many.
async fn guess_is_taken(http: &mut Http, address: String) -> bool {
    http.forwarded_for = Some(address);
    let answer = password_login(http, "owner", "guess").await;
    match answer.status {
        401 => true,
        429 => {
            assert_eq!(answer.code(), "RATE_LIMITED");
            false
        }
        other => panic!("{other}: {:?}", answer.body),
    }
}

/// Guesses from fresh sites, `site` the next, until the name takes no more:
/// one comes back every 36 seconds, so also in the middle of a slow test.
async fn name_is_spent(http: &mut Http, site: &mut u32) {
    while guess_is_taken(http, format!("2001:db8:{site:x}::1")).await {
        *site += 1;
    }
    *site += 1;
}

#[tokio::test]
async fn wrong_passwords_are_limited_per_site_and_per_name_across_networks() {
    let server = server_behind_a_proxy().await;
    let mut http = Http::new(&server);
    http.forwarded_for = Some("10.1.0.1".into());
    let (owner, _) = register(&http, "owner", "pw", claim(&server)).await;
    http.forwarded_for = Some("10.2.0.1".into());
    assert_eq!(password_login(&http, "owner", "pw").await.status, 200);
    http.forwarded_for = Some("10.3.0.1".into());
    let recovered = recovery_login(&http, "owner", &owner.id(), &owner.recovery).await;
    assert_eq!(recovered.status, 200, "{:?}", recovered.body);
    // Every /64 of one /56 spends the same 10 a minute, and what comes back
    // while the guesses are made.
    let started = std::time::Instant::now();
    let mut n = 0;
    while guess_is_taken(&mut http, format!("2001:db8:9:1{n:02x}::1")).await {
        n += 1;
        let most = 10 + started.elapsed().as_secs() / 6 + 1;
        assert!(n <= most, "{n} wrong passwords from one /56");
    }
    assert!(n >= 10, "only {n} wrong passwords from one /56");
    // Across sites, the name takes only so many wrong passwords an hour.
    let per_name = moose_server::account::WRONG_PASSWORDS_PER_NAME as u64;
    let mut site = 0x100;
    while guess_is_taken(&mut http, format!("2001:db8:{site:x}::1")).await {
        (n, site) = (n + 1, site + 1);
        let most = per_name + started.elapsed().as_secs() / 36 + 1;
        assert!(n <= most, "{n} wrong passwords for one name");
    }
    assert!(n >= per_name, "only {n} wrong passwords for one name");
    // The right one too, or an answer would tell that it was right.
    let mut refused = false;
    for _ in 0..5 {
        name_is_spent(&mut http, &mut site).await;
        http.forwarded_for = Some(format!("2001:db8:{site:x}::2"));
        site += 1;
        refused = password_login(&http, "owner", "pw").await.status == 429;
        if refused {
            break;
        }
    }
    assert!(refused, "the right password is taken from a fresh site");
    // Where the owner signed up or in before, a wrong one is answered alike,
    // and the right one still signs in.
    for before in ["10.1.0.1", "10.2.0.1", "10.3.0.1"] {
        let mut taken = true;
        for _ in 0..5 {
            name_is_spent(&mut http, &mut site).await;
            taken = guess_is_taken(&mut http, before.into()).await;
            if !taken {
                break;
            }
        }
        assert!(!taken, "a wrong password from {before} is told apart");
        let right = password_login(&http, "owner", "pw").await;
        assert_eq!(right.status, 200, "{before}: {:?}", right.body);
    }
}

#[tokio::test]
async fn a_place_signed_in_from_is_told_by_no_copy_of_the_database() {
    use hmac::{Hmac, Mac};
    let server = server_behind_a_proxy().await;
    let mut http = Http::new(&server);
    http.forwarded_for = Some("10.1.0.1".into());
    register(&http, "owner", "pw", claim(&server)).await;
    let places = async || -> Vec<(Vec<u8>, bool)> {
        sqlx::query_as("SELECT place, sealed FROM sign_in_places")
            .fetch_all(&server.pool)
            .await
            .unwrap()
    };
    let stored = places().await;

    // As versions up to 0.13 stored it: with what the database holds alone.
    let seed: Vec<u8> = sqlx::query_scalar("SELECT seed FROM server_key")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    let key = Sha256::digest([&b"sign-in places"[..], &seed].concat());
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).unwrap();
    mac.update(b"owner\x0010.1.0.1/32");
    let before = mac.finalize().into_bytes().to_vec();
    assert_ne!(stored, [(before.clone(), true)]);

    // One stored so counts on, whether or not the place is known already.
    for known in [false, true] {
        if !known {
            sql(&server, "DELETE FROM sign_in_places").await;
        }
        sqlx::query("INSERT INTO sign_in_places (name, place) VALUES ('owner', $1)")
            .bind(&before)
            .execute(&server.pool)
            .await
            .unwrap();
        server.app.places.seal_earlier(&server.pool).await.unwrap();
        assert_eq!(places().await, stored, "known before: {known}");
    }
    let exact: bool = sqlx::query_scalar(
        "SELECT bool_or(last_at <> date_trunc('day', last_at, 'UTC')) FROM sign_in_places",
    )
    .fetch_one(&server.pool)
    .await
    .unwrap();
    assert!(!exact, "the time of a sign-in is kept");

    // Backups leave the key out by its file's ending.
    let files = std::fs::read_dir(&server.app.config.media_dir).unwrap();
    for file in files.map(|f| f.unwrap()) {
        let held = std::fs::read(file.path()).unwrap();
        let name = file.file_name().into_string().unwrap();
        assert!(held.len() != 32 || name.ends_with(".part"), "{name}");
    }
}
