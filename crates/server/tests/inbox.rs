//! Inboxes end to end: posting signed items, the recipient reading
//! and clearing them, contacts, settings and limits, against a real
//! PostgreSQL (MOOSE_TEST_DATABASE_URL, as for the gateway tests).

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::unanswered::{Unanswered, told, ways};
use common::*;
use moose_core::inbox::{Kind, SEALED_BYTES, open_item, sign_item};
use serde_json::{Value, json};

struct Http {
    pool: sqlx::PgPool,
    base: String,
    client: reqwest::Client,
}

#[derive(Debug)]
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or("")
    }
}

impl Http {
    fn new(server: &TestServer) -> Self {
        Self {
            pool: server.pool.clone(),
            base: format!("http://{}", server.addr),
            client: reqwest::Client::new(),
        }
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Reply {
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        Reply {
            status,
            body: serde_json::from_str(&text).unwrap_or(Value::Null),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// Posts `item`, whose sender has an account.
    async fn post_item(&self, name: &str, item: &Item) -> Reply {
        self.sender_has_account(item).await;
        self.post_as_it_is(name, item).await
    }

    async fn sender_has_account(&self, item: &Item) {
        account_of_chain(&self.pool, &item.sender).await;
    }

    /// Where items are posted for whoever signs in as `name`.
    async fn inbox_of(&self, name: &str) -> String {
        let id: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT identity_key FROM home_accounts WHERE name = $1")
                .bind(name)
                .fetch_optional(&self.pool)
                .await
                .unwrap();
        let id = id.map_or_else(|| name.to_owned(), |id| B64.encode(id));
        self.url(&format!("/v1/inbox/{id}"))
    }

    async fn post_as_it_is(&self, name: &str, item: &Signed) -> Reply {
        let body = json!({ "item": B64.encode(item.encode_to_vec()) });
        self.send(self.client.post(self.inbox_of(name).await).json(&body))
            .await
    }

    /// As [`Http::post_item`], as a trusted proxy forwards it for `from`.
    async fn post_item_from(&self, name: &str, item: &Item, from: &str) -> Reply {
        self.sender_has_account(item).await;
        let body = json!({ "item": B64.encode(item.encode_to_vec()) });
        self.send(
            self.client
                .post(self.inbox_of(name).await)
                .header("x-forwarded-for", from)
                .json(&body),
        )
        .await
    }

    async fn get(&self, path: &str, token: &str) -> Reply {
        self.send(self.client.get(self.url(path)).bearer_auth(token))
            .await
    }

    async fn put(&self, path: &str, token: &str, body: Value) -> Reply {
        self.send(
            self.client
                .put(self.url(path))
                .bearer_auth(token)
                .json(&body),
        )
        .await
    }

    async fn delete(&self, path: &str, token: &str) -> Reply {
        self.send(self.client.delete(self.url(path)).bearer_auth(token))
            .await
    }

    /// The inbox's waiting items, opened.
    async fn inbox(&self, token: &str) -> Vec<(i64, moose_core::inbox::Item)> {
        let reply = self.get("/v1/inbox", token).await;
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        reply.body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                let bytes = B64.decode(w["item"].as_str().unwrap()).unwrap();
                let signed = Signed::decode(bytes.as_slice()).unwrap();
                (w["id"].as_i64().unwrap(), open_item(&signed).unwrap())
            })
            .collect()
    }
}

/// Makes `person` an account `name` of `server`, signed in on the
/// gateway (whose client is returned), with an account session token.
async fn home(server: &TestServer, person: &Person, name: &str) -> (Client, String) {
    let (client, _) = Client::login(server, person).await;
    make_home_account(server, person, name).await;
    let token = session_of_device(server, name, &person.device.public()).await;
    (client, token)
}

/// An item and the account that sends it.
struct Item {
    signed: Signed,
    sender: AccountState,
}

impl std::ops::Deref for Item {
    type Target = Signed;

    fn deref(&self) -> &Signed {
        &self.signed
    }
}

/// What an item tells its recipient alone, which the server can't open.
fn sealed() -> Vec<u8> {
    vec![7; SEALED_BYTES]
}

/// An item from `sender` to `recipient`, sent at `sent_at`.
/// Item `id` of `sender`: as the apps' random ids, no two senders'
/// items share an id.
fn item_at(sender: &Person, recipient: &Person, id: u8, sent_at: u64, kind: Kind) -> Item {
    let mut item_id = [id; 16];
    item_id[..8].copy_from_slice(&sender.id().as_bytes()[..8]);
    Item {
        signed: sign_item(
            sender.signer(),
            item_id,
            recipient.id(),
            sent_at,
            kind,
            sealed(),
        ),
        sender: sender.state.clone(),
    }
}

fn request(sender: &Person, recipient: &Person, id: u8) -> Item {
    item_at(sender, recipient, id, now(), Kind::FriendRequest)
}

fn accept(sender: &Person, recipient: &Person, id: u8) -> Item {
    item_at(sender, recipient, id, now(), Kind::FriendAccept)
}

fn invite(sender: &Person, recipient: &Person, id: u8) -> Item {
    let kind = Kind::ConversationInvite {
        space: 7,
        root: [1; 32],
        invite_code: vec![2; 16],
        kind: pb::SpaceKind::Direct,
    };
    item_at(sender, recipient, id, now(), kind)
}

fn contact_path(person: &Person) -> String {
    format!("/v1/inbox/contacts/{}", B64.encode(person.id().as_bytes()))
}

fn changed(e: pb::event::Event) -> Option<()> {
    matches!(e, pb::event::Event::InboxChanged(_)).then_some(())
}

/// The same for all that an account's devices are told of.
#[tokio::test]
async fn an_item_stored_or_cleared_without_the_databases_answer_is_told() {
    for (lost, unanswered) in ways().await {
        let unanswered: Unanswered = unanswered;
        let server = TestServer::start_on(unanswered.pool.clone()).await;
        let (alice, bob) = (Person::new(), Person::new());
        let (mut bob_client, bob_token) = home(&server, &bob, "bob").await;
        let http = Http::new(&server);
        let item = request(&alice, &bob, 1);
        http.sender_has_account(&item).await;
        unanswered.lose_next();
        http.post_as_it_is("bob", &item).await;
        told(&mut bob_client, changed, &format!("the item: {lost:?}")).await;
        let id = http.inbox(&bob_token).await[0].0;
        unanswered.lose_next();
        http.delete(&format!("/v1/inbox/{id}"), &bob_token).await;
        told(&mut bob_client, changed, &format!("its end: {lost:?}")).await;
    }
}

#[tokio::test]
async fn a_request_is_kept_once_however_often_retried_and_its_recipient_told() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob) = (Person::new(), Person::new());
    let (mut bob_client, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);

    let first = http.post_item("bob", &request(&alice, &bob, 1)).await;
    assert_eq!(first.status, 204, "{:?}", first.body);
    bob_client
        .event_where(|e| matches!(e, pb::event::Event::InboxChanged(_)).then_some(()))
        .await;
    let waiting = http.inbox(&bob_token).await;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].1.sender, alice.id());
    assert_eq!(waiting[0].1.kind, Kind::FriendRequest);

    // Sent again while it waits: its sender never heard that it was stored,
    // so nor may the recipient have.
    let again = http.post_item("bob", &request(&alice, &bob, 1)).await;
    assert_eq!(again.status, 204);
    told(&mut bob_client, changed, "the item that still waits").await;

    // A retry, signed again later, is the same item.
    let retry = item_at(&alice, &bob, 1, now() + 1, Kind::FriendRequest);
    assert_eq!(http.post_item("bob", &retry).await.status, 204);
    assert_eq!(http.inbox(&bob_token).await.len(), 1);

    let path = format!("/v1/inbox/{}", waiting[0].0);
    assert_eq!(http.delete(&path, &bob_token).await.status, 204);
    assert!(http.inbox(&bob_token).await.is_empty());
    // The server keeps no record of who sent a handled item.
    let senders: Vec<Vec<u8>> = sqlx::query_scalar("SELECT sender FROM inbox_items")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(senders.len(), 1);
    assert_ne!(senders[0], alice.id().to_vec());
    // Handled, then retried: not shown again.
    assert_eq!(http.post_item("bob", &retry).await.status, 204);
    assert!(http.inbox(&bob_token).await.is_empty());
    // A new request is.
    assert_eq!(
        http.post_item("bob", &request(&alice, &bob, 2))
            .await
            .status,
        204
    );
    assert_eq!(http.inbox(&bob_token).await.len(), 1);
}

/// A device says itself whose it is. The account's chain here says whether
/// that is so.
#[tokio::test]
async fn an_item_of_a_device_its_account_took_off_is_refused() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (mut alice, bob) = (Person::new(), Person::new());
    let (_bob_client, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);
    let phone = alice.another_device();
    let item = |id: u8, by: &Person| {
        let kind = Kind::FriendRequest;
        sign_item(by.signer(), [id; 16], bob.id(), now(), kind, sealed())
    };
    Client::login(&server, &alice).await;
    let taken = http.post_as_it_is("bob", &item(1, &phone)).await;
    assert_eq!(taken.status, 204, "{:?}", taken.body);

    alice.remove(&phone.device.public());
    Client::login(&server, &alice).await;
    let late = http.post_as_it_is("bob", &item(2, &phone)).await;
    assert_eq!((late.status, late.code()), (403, "NOT_PERMITTED"));
    // Nor one that the account never listed.
    let stranger = alice.on(&SigningKey::generate());
    let strangers = http.post_as_it_is("bob", &item(3, &stranger)).await;
    assert_eq!((strangers.status, strangers.code()), (403, "NOT_PERMITTED"));
    let own = http.post_as_it_is("bob", &item(4, &alice)).await;
    assert_eq!(own.status, 204, "{:?}", own.body);
    assert_eq!(http.inbox(&bob_token).await.len(), 2);
}

#[tokio::test]
async fn an_item_is_refused_unless_signed_by_its_sender_for_this_account_and_recent() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob, carol) = (Person::new(), Person::new(), Person::new());
    let (_bob_client, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);

    // Nor taken from someone whose account here is suspended.
    home(&server, &alice, "alice").await;
    moose_server::operator::suspend(&server.pool, "alice")
        .await
        .unwrap();
    let reply = http.post_item("bob", &request(&alice, &bob, 1)).await;
    assert_eq!((reply.status, reply.code()), (403, "NOT_PERMITTED"));
    moose_server::operator::resume(&server.pool, "alice")
        .await
        .unwrap();

    let mut forged = request(&alice, &bob, 1);
    forged.signed.signature = carol
        .device
        .sign(Purpose::InboxItem, forged.body.clone())
        .signature;
    let reply = http.post_item("bob", &forged).await;
    assert_eq!((reply.status, reply.code()), (400, "BAD_SIGNATURE"));

    let reply = http.post_item("bob", &request(&alice, &carol, 2)).await;
    assert_eq!((reply.status, reply.code()), (403, "NOT_PERMITTED"));
    let reply = http.post_item("bob", &request(&bob, &bob, 4)).await;
    assert_eq!((reply.status, reply.code()), (400, "MALFORMED"));
    let reply = http.post_item("nobody", &request(&alice, &bob, 3)).await;
    assert_eq!((reply.status, reply.code()), (404, "NOT_FOUND"));
    let reply = http
        .post_item(&B64.encode(carol.id().to_vec()), &request(&alice, &bob, 3))
        .await;
    assert_eq!((reply.status, reply.code()), (404, "NOT_FOUND"));

    // 5 minutes either way is allowed; the margins cover the test's own
    // seconds.
    let kind = Kind::FriendRequest;
    let t = now();
    for (offset, ok) in [(-296i64, true), (296, true), (-305, false), (305, false)] {
        let at = t.checked_add_signed(offset).unwrap();
        let id = 10 + (offset.unsigned_abs() % 200) as u8 + u8::from(offset > 0);
        let reply = http
            .post_item("bob", &item_at(&alice, &bob, id, at, kind.clone()))
            .await;
        if ok {
            assert_eq!(reply.status, 204, "{offset}: {:?}", reply.body);
        } else {
            assert_eq!((reply.status, reply.code()), (400, "CLOCK"), "{offset}");
        }
    }
    assert_eq!(http.inbox(&bob_token).await.len(), 2);

    let junk = json!({ "item": B64.encode(b"not an item") });
    let reply = http
        .send(http.client.post(http.url("/v1/inbox/bob")).json(&junk))
        .await;
    assert_eq!((reply.status, reply.code()), (400, "MALFORMED"));
    let huge = json!({ "item": B64.encode(vec![0u8; 20_000]) });
    let reply = http
        .send(http.client.post(http.url("/v1/inbox/bob")).json(&huge))
        .await;
    assert_eq!(reply.status, 413);
}

#[tokio::test]
async fn accepts_and_invites_come_only_from_contacts_and_only_while_they_last() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob) = (Person::new(), Person::new());
    let (_bob_client, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);

    for item in [accept(&alice, &bob, 1), invite(&alice, &bob, 2)] {
        let reply = http.post_item("bob", &item).await;
        assert_eq!((reply.status, reply.code()), (403, "NOT_PERMITTED"));
    }
    // Bob asked Alice: she may answer.
    let asked = http
        .put(
            &contact_path(&alice),
            &bob_token,
            json!({ "friend": false }),
        )
        .await;
    assert_eq!(asked.status, 204, "{:?}", asked.body);
    assert_eq!(
        http.post_item("bob", &accept(&alice, &bob, 1)).await.status,
        204
    );
    assert_eq!(
        http.post_item("bob", &invite(&alice, &bob, 2)).await.status,
        204
    );

    let until = || async {
        sqlx::query_scalar::<_, Option<i64>>(
            "SELECT (extract(epoch FROM until - now()) / 86400)::bigint FROM inbox_contacts",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap()
    };
    assert_eq!(until().await, Some(44));
    // Asking again doesn't extend the first ask.
    sqlx::query("UPDATE inbox_contacts SET until = now() + interval '3 days'")
        .execute(&server.pool)
        .await
        .unwrap();
    http.put(
        &contact_path(&alice),
        &bob_token,
        json!({ "friend": false }),
    )
    .await;
    assert_eq!(until().await, Some(3));
    // Once lapsed, she may not; a new ask starts again.
    sqlx::query("UPDATE inbox_contacts SET until = now() - interval '1 second'")
        .execute(&server.pool)
        .await
        .unwrap();
    let reply = http.post_item("bob", &invite(&alice, &bob, 3)).await;
    assert_eq!((reply.status, reply.code()), (403, "NOT_PERMITTED"));
    http.put(
        &contact_path(&alice),
        &bob_token,
        json!({ "friend": false }),
    )
    .await;
    assert_eq!(until().await, Some(44));

    // A friend lasts, and asking again keeps them a friend.
    http.put(&contact_path(&alice), &bob_token, json!({ "friend": true }))
        .await;
    http.put(
        &contact_path(&alice),
        &bob_token,
        json!({ "friend": false }),
    )
    .await;
    assert_eq!(until().await, None);
    assert_eq!(
        http.post_item("bob", &invite(&alice, &bob, 4)).await.status,
        204
    );

    // Unfriended: no longer.
    assert_eq!(
        http.delete(&contact_path(&alice), &bob_token).await.status,
        204
    );
    let reply = http.post_item("bob", &invite(&alice, &bob, 5)).await;
    assert_eq!((reply.status, reply.code()), (403, "NOT_PERMITTED"));
    // Strangers may still ask.
    assert_eq!(
        http.post_item("bob", &request(&alice, &bob, 6))
            .await
            .status,
        204
    );
}

#[tokio::test]
async fn closed_to_requests_refuses_strangers_but_not_those_asked() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob, carol) = (Person::new(), Person::new(), Person::new());
    let (_bob_client, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);

    let settings = http.get("/v1/account/settings", &bob_token).await;
    assert_eq!(settings.body, json!({ "friend_requests": "everyone" }));
    let closed = json!({ "friend_requests": "nobody" });
    assert_eq!(
        http.put("/v1/account/settings", &bob_token, closed.clone())
            .await
            .status,
        204
    );
    assert_eq!(
        http.get("/v1/account/settings", &bob_token).await.body,
        closed
    );

    let reply = http.post_item("bob", &request(&carol, &bob, 1)).await;
    assert_eq!((reply.status, reply.code()), (403, "NOT_PERMITTED"));
    assert_eq!(
        reply.body["message"],
        "They aren't accepting friend requests."
    );
    // Alice, whom Bob asked, crosses his request with her own.
    http.put(
        &contact_path(&alice),
        &bob_token,
        json!({ "friend": false }),
    )
    .await;
    assert_eq!(
        http.post_item("bob", &request(&alice, &bob, 1))
            .await
            .status,
        204
    );

    let bad = json!({ "friend_requests": "some" });
    assert_eq!(
        http.put("/v1/account/settings", &bob_token, bad)
            .await
            .status,
        422
    );
}

#[tokio::test]
async fn waiting_items_are_capped_per_sender_and_per_recipient() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob) = (Person::new(), Person::new());
    let (_bob_client, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);

    for id in 1..=5 {
        assert_eq!(
            http.post_item("bob", &request(&alice, &bob, id))
                .await
                .status,
            204
        );
    }
    let reply = http.post_item("bob", &request(&alice, &bob, 6)).await;
    assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED"));
    let first = http.inbox(&bob_token).await[0].0;
    http.delete(&format!("/v1/inbox/{first}"), &bob_token).await;
    assert_eq!(
        http.post_item("bob", &request(&alice, &bob, 6))
            .await
            .status,
        204
    );

    // Stand-ins from 494 other senders fill the inbox to one short of 500.
    sqlx::query(
        "INSERT INTO inbox_items (recipient, sender, item_id, item)
         SELECT 'bob', sha256(g::text::bytea), '\\x00000000000000000000000000000000', 'x'
         FROM generate_series(1, 494) g",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let carol = Person::new();
    assert_eq!(
        http.post_item("bob", &request(&carol, &bob, 1))
            .await
            .status,
        204
    );
    let reply = http.post_item("bob", &request(&carol, &bob, 2)).await;
    assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED"));
    // Strangers filling the inbox don't hold back the answer of someone
    // bob asked.
    let dave = Person::new();
    http.put(&contact_path(&dave), &bob_token, json!({ "friend": false }))
        .await;
    let reply = http.post_item("bob", &accept(&dave, &bob, 1)).await;
    assert_eq!(reply.status, 204, "{:?}", reply.body);
    let listed = http.get("/v1/inbox", &bob_token).await.body["items"].clone();
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 501);
    let from_dave = listed.iter().any(|w| {
        let bytes = B64.decode(w["item"].as_str().unwrap()).unwrap();
        Signed::decode(bytes.as_slice())
            .ok()
            .and_then(|s| open_item(&s).ok())
            .is_some_and(|i| i.sender == dave.id())
    });
    assert!(from_dave, "dave's accept is listed");

    // Contacts' stand-ins fill the inbox to 1,000, all of it listed, and
    // then even a contact waits.
    sqlx::query(
        "WITH g AS (SELECT sha256(('c' || n)::bytea) AS sender FROM generate_series(1, 499) n),
         c AS (INSERT INTO inbox_contacts (name, identity) SELECT 'bob', sender FROM g)
         INSERT INTO inbox_items (recipient, sender, item_id, item)
         SELECT 'bob', sender, '\\x00000000000000000000000000000000', 'x' FROM g",
    )
    .execute(&server.pool)
    .await
    .unwrap();
    let listed = http.get("/v1/inbox", &bob_token).await.body["items"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(listed, 1000);
    let reply = http.post_item("bob", &accept(&dave, &bob, 2)).await;
    assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED"));
}

#[tokio::test]
async fn posts_at_once_keep_to_the_caps_and_store_a_retry_once() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, carol, bob) = (Person::new(), Person::new(), Person::new());
    let (_b, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);

    let distinct = futures_util::future::join_all((1..=20).map(|id| {
        let item = request(&alice, &bob, id);
        let http = &http;
        async move { http.post_item("bob", &item).await.status }
    }))
    .await;
    assert_eq!(distinct.iter().filter(|s| **s == 204).count(), 5);
    assert_eq!(distinct.iter().filter(|s| **s == 429).count(), 15);

    let item = request(&carol, &bob, 1);
    let copies =
        futures_util::future::join_all((0..10).map(|_| http.post_item("bob", &item))).await;
    assert!(copies.iter().all(|r| r.status == 204), "{copies:?}");

    let waiting = http.inbox(&bob_token).await;
    let from = |p: &Person| waiting.iter().filter(|(_, i)| i.sender == p.id()).count();
    assert_eq!((from(&alice), from(&carol)), (5, 1));
}

#[tokio::test]
async fn clearing_an_item_or_saving_to_the_vault_tells_each_of_the_owners_devices() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob) = (Person::new(), Person::new());
    let (mut laptop, bob_token) = home(&server, &bob, "bob").await;
    let (mut phone, _) = Client::login(&server, &bob).await;
    let http = Http::new(&server);
    let changed =
        |e: pb::event::Event| matches!(e, pb::event::Event::InboxChanged(_)).then_some(());

    http.post_item("bob", &request(&alice, &bob, 1)).await;
    laptop.event_where(changed).await;
    phone.event_where(changed).await;
    let id = http.inbox(&bob_token).await[0].0;
    assert_eq!(
        http.delete(&format!("/v1/inbox/{id}"), &bob_token)
            .await
            .status,
        204
    );
    laptop.event_where(changed).await;
    phone.event_where(changed).await;

    // What one device saves to the vault is read by the others at once.
    let piece = json!({ "name": B64.encode([1; 16]), "sealed": B64.encode([2; 16_424]) });
    let change = json!({ "base": 0, "put": [piece] });
    let put = http.client.post(http.url("/v1/account/vault"));
    let put = http.send(put.bearer_auth(&bob_token).json(&change)).await;
    assert_eq!(put.status, 200);
    phone.event_where(changed).await;
}

#[tokio::test]
async fn an_account_keeps_10000_live_contacts_and_may_still_change_one() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, carol, bob) = (Person::new(), Person::new(), Person::new());
    let (_b, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);
    http.put(
        &contact_path(&alice),
        &bob_token,
        json!({ "friend": false }),
    )
    .await;
    // Stand-ins, with alice's ask, make 10,000 live contacts, beside one
    // lapsed ask that doesn't count.
    sqlx::query(
        "INSERT INTO inbox_contacts (name, identity, until)
         SELECT 'bob', sha256(g::text::bytea), CASE WHEN g = 0 THEN now() - interval '1 second' END
         FROM generate_series(0, 9999) g",
    )
    .execute(&server.pool)
    .await
    .unwrap();

    let reply = http
        .put(&contact_path(&alice), &bob_token, json!({ "friend": true }))
        .await;
    assert_eq!(reply.status, 204, "{:?}", reply.body);
    let reply = http
        .put(&contact_path(&carol), &bob_token, json!({ "friend": true }))
        .await;
    assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED"));

    sqlx::query("UPDATE inbox_contacts SET until = now() - interval '1 second' WHERE identity = sha256('1'::bytea)")
        .execute(&server.pool)
        .await
        .unwrap();
    let reply = http
        .put(&contact_path(&carol), &bob_token, json!({ "friend": true }))
        .await;
    assert_eq!(reply.status, 204, "{:?}", reply.body);
}

/// Nor does one whose account was deleted.
#[tokio::test]
async fn nobody_without_an_account_writes_to_anybody() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob) = (Person::new(), Person::new());
    let (_bob_client, bob_token) = home(&server, &bob, "bob").await;
    home(&server, &alice, "alice").await;
    let http = Http::new(&server);
    http.put(&contact_path(&alice), &bob_token, json!({ "friend": true }))
        .await;
    let here = server.app.config.domain.clone();
    moose_server::operator::delete(&server.pool, &here, "alice", false)
        .await
        .unwrap();
    for item in [
        request(&alice, &bob, 1),
        invite(&alice, &bob, 2),
        request(&Person::new(), &bob, 3),
    ] {
        let reply = http.post_as_it_is("bob", &item).await;
        assert_eq!((reply.status, reply.code()), (403, "NOT_PERMITTED"));
    }
    assert!(http.inbox(&bob_token).await.is_empty());
}

#[tokio::test]
async fn a_sender_and_a_network_post_only_so_often() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, carol, bob) = (Person::new(), Person::new(), Person::new());
    home(&server, &bob, "bob").await;
    let http = Http::new(&server);
    // Items for someone else are refused, but still count.
    let stranger = Person::new();
    for id in 0..30 {
        let reply = http.post_item("bob", &request(&alice, &stranger, id)).await;
        assert_eq!(reply.status, 403);
    }
    let reply = http.post_item("bob", &request(&alice, &bob, 30)).await;
    assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED"));
    // Carol is another sender on the same network: 29 more reach 60.
    for id in 0..29 {
        let reply = http.post_item("bob", &request(&carol, &stranger, id)).await;
        assert_eq!(reply.status, 403);
    }
    let reply = http.post_item("bob", &request(&carol, &bob, 29)).await;
    assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED"));
}

#[tokio::test]
async fn one_ipv6_site_shares_a_limit_and_one_site_cannot_keep_strangers_out() {
    let server =
        TestServer::start_configured(fresh_database().await, |c| c.behind_proxy = true).await;
    let bob = Person::new();
    home(&server, &bob, "bob").await;
    let http = Http::new(&server);
    // Every /64 of one /56 spends the same 60 an hour. Items for someone
    // else are refused, but still count.
    let stranger = Person::new();
    for n in 0..60 {
        let from = format!("2001:db8:1:2{n:02x}::1");
        let reply = http
            .post_item_from("bob", &request(&Person::new(), &stranger, 1), &from)
            .await;
        assert_eq!(reply.status, 403, "{from}");
    }
    let reply = http
        .post_item_from(
            "bob",
            &request(&Person::new(), &bob, 1),
            "2001:db8:1:2ff::1",
        )
        .await;
    assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED"));
    // Strangers from one site bring one inbox only that site's share of
    // new items an hour, so a genuine stranger from elsewhere still gets in.
    let share = moose_server::inbox::STRANGER_ITEMS_PER_SITE_PER_HOUR as usize;
    let mut landed = 0;
    for _ in 0..60 {
        let reply = http
            .post_item_from("bob", &request(&Person::new(), &bob, 1), "198.51.100.7")
            .await;
        match reply.status {
            204 => landed += 1,
            _ => assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED")),
        }
    }
    assert_eq!(landed, share, "new items from strangers at one site");
    let reply = http
        .post_item_from("bob", &request(&Person::new(), &bob, 1), "203.0.113.9")
        .await;
    assert_eq!(
        reply.status, 204,
        "a stranger from elsewhere: {:?}",
        reply.body
    );
}

#[tokio::test]
async fn a_senders_allowance_is_kept_per_recipient() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob, carol) = (Person::new(), Person::new(), Person::new());
    home(&server, &bob, "bob").await;
    home(&server, &carol, "carol").await;
    let http = Http::new(&server);
    // Someone replaying alice's items at bob's name spends her allowance
    // for bob alone. Items refused as someone else's still count.
    let stranger = Person::new();
    for id in 0..30 {
        let reply = http.post_item("bob", &request(&alice, &stranger, id)).await;
        assert_eq!(reply.status, 403);
    }
    let reply = http.post_item("bob", &request(&alice, &bob, 30)).await;
    assert_eq!((reply.status, reply.code()), (429, "RATE_LIMITED"));
    let reply = http.post_item("carol", &request(&alice, &carol, 1)).await;
    assert_eq!(reply.status, 204, "{:?}", reply.body);
}

#[tokio::test]
async fn only_the_owner_reads_or_clears_an_inbox() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, bob, carol) = (Person::new(), Person::new(), Person::new());
    let (_b, bob_token) = home(&server, &bob, "bob").await;
    let (_c, carol_token) = home(&server, &carol, "carol").await;
    let http = Http::new(&server);
    http.post_item("bob", &request(&alice, &bob, 1)).await;

    let reply = http.send(http.client.get(http.url("/v1/inbox"))).await;
    assert_eq!((reply.status, reply.code()), (401, "NOT_AUTHENTICATED"));
    assert!(http.inbox(&carol_token).await.is_empty());
    let id = http.inbox(&bob_token).await[0].0;
    assert_eq!(
        http.delete(&format!("/v1/inbox/{id}"), &carol_token)
            .await
            .status,
        204
    );
    assert_eq!(http.inbox(&bob_token).await.len(), 1);
    let reply = http
        .send(http.client.delete(http.url(&format!("/v1/inbox/{id}"))))
        .await;
    assert_eq!(reply.status, 401);
    let reply = http
        .send(
            http.client
                .put(http.url(&contact_path(&alice)))
                .json(&json!({ "friend": true })),
        )
        .await;
    assert_eq!(reply.status, 401);
}

#[tokio::test]
async fn items_go_after_30_days_and_asks_when_they_lapse() {
    let server = TestServer::start_on(fresh_database().await).await;
    let (alice, carol, bob) = (Person::new(), Person::new(), Person::new());
    let (_b, bob_token) = home(&server, &bob, "bob").await;
    let http = Http::new(&server);
    http.post_item("bob", &request(&alice, &bob, 1)).await;
    http.post_item("bob", &request(&carol, &bob, 1)).await;
    sqlx::query("UPDATE inbox_items SET received_at = now() - interval '30 days 1 minute' WHERE sender = $1")
        .bind(alice.id().as_bytes().as_slice())
        .execute(&server.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE inbox_items SET received_at = now() - interval '29 days 23 hours' WHERE sender = $1")
        .bind(carol.id().as_bytes().as_slice())
        .execute(&server.pool)
        .await
        .unwrap();
    http.put(
        &contact_path(&alice),
        &bob_token,
        json!({ "friend": false }),
    )
    .await;
    http.put(&contact_path(&carol), &bob_token, json!({ "friend": true }))
        .await;
    sqlx::query(
        "UPDATE inbox_contacts SET until = now() - interval '1 second' WHERE until IS NOT NULL",
    )
    .execute(&server.pool)
    .await
    .unwrap();

    moose_server::inbox::expire(&server.pool).await.unwrap();
    let left = http.inbox(&bob_token).await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].1.sender, carol.id());
    let contacts: Vec<Vec<u8>> = sqlx::query_scalar("SELECT identity FROM inbox_contacts")
        .fetch_all(&server.pool)
        .await
        .unwrap();
    assert_eq!(contacts, vec![carol.id().to_vec()]);
    // Alice's expired item no longer blocks a retry of it.
    assert_eq!(
        http.post_item("bob", &request(&alice, &bob, 1))
            .await
            .status,
        204
    );
}
