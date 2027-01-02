//! The vault: what an account's devices keep here for each other.

use super::*;
use moose_core::account::VaultKey;
use moose_core::pieces::{self, MOST, NAME, SEALED};

/// Neither a session nor the last renewal given back puts in place other
/// wrapped keys, or another password, than the account's newest renewal names.
#[tokio::test]
async fn what_opens_the_vault_changes_only_with_the_step_that_names_it() {
    let server = server().await;
    let (http, owner, token) = owner_at(&server).await;
    let wraps = async || {
        let vault = http.get_as("/v1/account/vault", &token).await;
        vault.body["wraps"].clone()
    };
    let before = wraps().await;
    let kept = owner.kept.as_ref().unwrap();
    assert_eq!(before, kept.wraps());

    let right = last_renewal(&owner, 1, &[FIRST_VAULT]);
    let other = entered_alone("another");
    for (what, field, value) in [
        ("the password's", "wraps", {
            let mut wraps = kept.wraps();
            wraps["password"] = json!(b64("new"));
            wraps
        }),
        ("the recovery key's", "wraps", {
            let mut wraps = kept.wraps();
            wraps["recovery"] = json!(b64("new"));
            wraps
        }),
        ("one more", "wraps", {
            let mut wraps = kept.wraps();
            wraps["waiting"] = json!(b64("new"));
            wraps
        }),
        ("another password", "record", json!(b64(&other.upload))),
    ] {
        let mut body = right.clone();
        body[field] = value;
        let refused = http.put_as("/v1/account/kept", &token, body).await;
        assert_eq!(refusal(&refused), (400, "MALFORMED"), "{what}");
        assert_eq!(wraps().await, before, "{what}");
    }
    let taken = http.put_as("/v1/account/kept", &token, right).await;
    assert_eq!(taken.status, 204, "{taken:?}");
    let now = wraps().await;
    assert_eq!(now["password"], before["password"]);
    assert_eq!(now["recovery"], before["recovery"]);
    assert_eq!(password_login(&http, "owner", "pw").await.status, 200);
}

/// What a recovery key that waits is to open is given out only from its day.
#[tokio::test]
async fn the_vault_s_key_for_a_waiting_recovery_key_is_given_out_from_its_day() {
    let server = server().await;
    let (http, owner, token) = owner_at(&server).await;
    let new = RecoveryKey::generate();
    let (way, same) = (same_key(&owner.password), |draft| draft);
    let (by, more) = (Some(&new), "pw 2");
    let renewing = Renewing::bringing(&http, &token, &owner, &way, more, by, same).await;
    let waiting = renewing.wraps["waiting"].clone();
    let mut without = renewing.body();
    without["wraps"].as_object_mut().unwrap().remove("waiting");
    let refused = send_renewal(&http, &token, without).await;
    assert_eq!(refused.status, 400, "{refused:?}");
    let renewing = Renewing::bringing(&http, &token, &owner, &way, more, by, same).await;
    assert_ne!(renewing.wraps["waiting"], waiting);
    let (waiting, sent) = (
        renewing.wraps["waiting"].clone(),
        renewing.send(&http, &token).await,
    );
    assert_eq!(sent.status, 204, "{sent:?}");
    let wraps = http.get_as("/v1/account/vault", &token).await.body["wraps"].clone();
    assert_eq!(wraps["recovery"], renewing.wraps["recovery"]);
    assert!(!wraps.to_string().contains(waiting.as_str().unwrap()));
    // Nor does it sign in.
    let early = recovery_login(&http, "owner", &new).await;
    assert_eq!(early.status, 401, "{early:?}");
    let old = recovery_login(&http, "owner", &owner.recovery).await;
    assert_eq!(old.status, 200, "{old:?}");
}

#[tokio::test]
async fn vault_pieces_conflict() {
    let server = server().await;
    let (http, _, token) = owner_at(&server).await;
    let first = FIRST_VAULT;
    assert_eq!(vault_of(&http, &token).await, (1, vec![first.to_string()]));

    // Several items change in one request.
    let changed = vault_change(&http, &token, 1, &["a", "b"], &[first]).await;
    assert_eq!((changed.status, &changed.body["version"]), (200, &json!(2)));
    let now = (2, vec!["a".to_string(), "b".to_string()]);
    assert_eq!(vault_of(&http, &token).await, now);
    // Sent again, as where its answer was lost, it does nothing more.
    let again = vault_change(&http, &token, 1, &["a", "b"], &[first]).await;
    assert_eq!((again.status, &again.body["version"]), (200, &json!(2)));
    assert_eq!(vault_of(&http, &token).await, now);

    // Another device's, from the version before, loses it nothing: it hears
    // of the newer one.
    let stale = vault_change(&http, &token, 1, &["c"], &[first]).await;
    assert_eq!(refusal(&stale), (409, "STALE_HEAD"));
    assert_eq!(stale.body["version"], 2);
    // Nor is one done of which a part is there.
    let part = vault_change(&http, &token, 1, &["a", "c"], &[]).await;
    assert_eq!(part.status, 409);
    let dropped = vault_change(&http, &token, 1, &["a"], &["b"]).await;
    assert_eq!(dropped.status, 409);
    let mut other = piece("a");
    other["sealed"] = piece("b")["sealed"].clone();
    let other = json!({ "base": 1, "put": [other, piece("b")] });
    let other = http.post_json_as("/v1/account/vault", &token, other).await;
    assert_eq!(other.status, 409);
    assert_eq!(vault_of(&http, &token).await, now);

    // Whole or not at all: each of these would do something before it fails.
    for (what, put, drop) in [
        ("a piece that is there", vec!["c", "a"], vec!["b"]),
        ("one dropped that isn't", vec!["c"], vec!["a", "d"]),
    ] {
        let refused = vault_change(&http, &token, 2, &put, &drop).await;
        assert_eq!(refused.status, 400, "{what}");
        assert_eq!(vault_of(&http, &token).await, now, "{what}");
    }

    // A device that has the pieces of a version is sent those after it.
    let next = vault_change(&http, &token, 2, &["c"], &["a"]).await;
    assert_eq!(next.body["version"], 3);
    let since = http.get_as("/v1/account/vault?after=2", &token).await;
    let given = since.body["pieces"].as_array().unwrap();
    let given: BTreeSet<_> = given
        .iter()
        .map(|p| (p["name"].as_str().unwrap(), p.get("sealed").is_some()))
        .collect();
    let (b, c) = (piece_name("b"), piece_name("c"));
    assert_eq!(given, BTreeSet::from([(&b[..], false), (&c[..], true)]));

    let outsider = vault_change(&http, "AAAA", 3, &["d"], &[]).await;
    assert_eq!(refusal(&outsider), (401, "NOT_AUTHENTICATED"));
}

#[tokio::test]
async fn vault_pieces_of_another_form_are_refused() {
    let server = server().await;
    let (http, _, token) = owner_at(&server).await;
    let sized = |length: usize| json!({ "name": piece_name("a"), "sealed": b64(vec![7; length]) });
    let named =
        |bytes: usize| json!({ "name": b64(vec![7; bytes]), "sealed": piece("a")["sealed"] });
    let many: Vec<_> = (0..=MOST).map(|i| piece_name(&i.to_string())).collect();
    for (what, put, drop) in [
        ("nothing", json!([]), json!([])),
        ("a short one", json!([sized(SEALED - 1)]), json!([])),
        ("a long one", json!([sized(SEALED + 1)]), json!([])),
        ("a short name", json!([named(NAME - 1)]), json!([])),
        ("a long name", json!([named(NAME + 1)]), json!([])),
        ("one twice", json!([piece("a"), piece("a")]), json!([])),
        (
            "one put and dropped",
            json!([piece("a")]),
            json!([piece_name("a")]),
        ),
        (
            "one dropped twice",
            json!([]),
            json!([piece_name("a"), piece_name("a")]),
        ),
        ("too many dropped", json!([]), json!(many)),
    ] {
        let change = json!({ "base": 1, "put": put, "drop": drop });
        let refused = http.post_json_as("/v1/account/vault", &token, change).await;
        assert_eq!(refusal(&refused), (400, "MALFORMED"), "{what}");
    }
    assert_eq!(vault_of(&http, &token).await.0, 1);
}

#[tokio::test]
async fn vault_pieces_show_no_names() {
    let server = server().await;
    let (http, _, token) = owner_at(&server).await;
    let key = VaultKey::generate();
    let long = vec![b'x'; 40_000];
    let items: [(&str, &[u8]); 3] = [("friends", b"[]"), ("blocked", b"[1]"), ("servers", &long)];
    let put: Vec<_> = items
        .iter()
        .flat_map(|(item, bytes)| pieces::seal(&key, item, 1, bytes).unwrap())
        .map(|p| json!({ "name": b64(p.name), "sealed": b64(p.sealed) }))
        .collect();
    assert_eq!(put.len(), 5);
    let change = json!({ "base": 1, "put": put });
    let changed = http.post_json_as("/v1/account/vault", &token, change).await;
    assert_eq!(changed.status, 200, "{changed:?}");

    // Of the five, all that the server holds is the same but for what is
    // random.
    let held: Vec<(i32, i32, i64)> = sqlx::query_as(
        "SELECT length(piece), length(sealed), version FROM vault_pieces WHERE version = 2",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(held, [(NAME as i32, SEALED as i32, 2); 5]);
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_name = 'vault_pieces' ORDER BY column_name",
    )
    .fetch_all(&server.pool)
    .await
    .unwrap();
    assert_eq!(columns, ["name", "piece", "sealed", "version"]);
}

/// Puts `count` more pieces in the owner's vault.
async fn fill(server: &TestServer, count: i32) {
    sqlx::query(
        "INSERT INTO vault_pieces (name, piece, sealed, version)
         SELECT 'owner', decode(md5(n::text), 'hex'), decode(repeat('00', $2), 'hex'), 1
         FROM generate_series(1, $1) n",
    )
    .bind(count)
    .bind(SEALED as i32)
    .execute(&server.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_full_vault_takes_no_more_pieces_but_still_changes() {
    let server = server().await;
    let (http, _, token) = owner_at(&server).await;
    // The account starts with one.
    fill(&server, MOST as i32 - 2).await;
    let last = vault_change(&http, &token, 1, &["a"], &[]).await;
    assert_eq!(last.status, 200, "{last:?}");
    let more = vault_change(&http, &token, 2, &["b", "c"], &["a"]).await;
    assert_eq!(more.status, 400);
    assert_eq!(more.body["message"], "The vault is full.");
    let other = vault_change(&http, &token, 2, &["b"], &["a"]).await;
    assert_eq!(other.status, 200, "{other:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_vault_changes_at_once_from_one_version_one_is_taken() {
    let server = server().await;
    let (http, _, token) = owner_at(&server).await;
    let names: Vec<_> = (0..20).map(|i| i.to_string()).collect();
    let changes = names.iter().map(|name| {
        let (http, token) = (&http, &token);
        async move {
            let put = [name.as_str()];
            vault_change(http, token, 1, &put, &[FIRST_VAULT])
                .await
                .status
        }
    });
    let statuses = futures_util::future::join_all(changes).await;
    let taken: Vec<_> = names
        .iter()
        .zip(&statuses)
        .filter(|(_, status)| **status == 200)
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(taken.len(), 1, "{statuses:?}");
    assert!(statuses.iter().all(|s| [200, 409].contains(s)));
    assert_eq!(vault_of(&http, &token).await, (2, taken));
}

async fn put_profile(http: &Http, token: &str, sealed: Vec<u8>) -> u16 {
    let put = http.client.put(http.url("/v1/account/profile"));
    let put = put.bearer_auth(token).body(sealed);
    put.send().await.unwrap().status().as_u16()
}

#[tokio::test]
async fn a_sealed_profile_is_stored_and_read_by_its_account() {
    let server = server().await;
    let (http, owner, token) = owner_at(&server).await;
    let get = |token: &str| {
        let url = http.url("/v1/account/profile");
        http.client.get(url).bearer_auth(token).send()
    };
    let none = get(&token).await.unwrap();
    assert_eq!(none.status(), 404);
    assert!(!none.bytes().await.unwrap().is_empty());
    assert_eq!(put_profile(&http, "AAAA", vec![1; 10]).await, 401);
    assert_eq!(put_profile(&http, &token, vec![]).await, 400);
    let long = put_profile(&http, &token, vec![1; 64 * 1024 + 1]).await;
    assert_eq!(long, 413);

    assert_eq!(put_profile(&http, &token, vec![1; 64 * 1024]).await, 204);
    assert_eq!(put_profile(&http, &token, vec![2; 100]).await, 204);
    let served = get(&token).await.unwrap();
    assert_eq!(served.status(), 200);
    assert_eq!(served.bytes().await.unwrap().as_ref(), &[2; 100]);
    assert_eq!(get("AAAA").await.unwrap().status(), 401);
    // Nobody is given it by the account's id.
    let id = b64(owner.id().to_vec());
    let old = http.url(&format!("/.well-known/moose/profile/{id}"));
    assert_eq!(http.client.get(old).send().await.unwrap().status(), 404);
}
