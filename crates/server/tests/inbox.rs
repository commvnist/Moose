//! Inboxes end to end: who may put an item into one and how often, and the
//! recipient reading and clearing theirs, against a real PostgreSQL
//! (MOOSE_TEST_DATABASE_URL, as for the gateway tests).

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use common::home::{Http, HttpReply, b64};
use common::inbox::{item, put_in, request};
use common::unanswered::{told, ways};
use common::*;
use moose_core::inbox::{Invite, Item, Kind, open_item};
use moose_server::inbox::{A_DAY, PER_SITE_PER_HOUR, Posted, WAITING, expire};
use serde_json::json;

/// Somebody with an account and a session.
struct One {
    person: Person,
    name: String,
    token: String,
}

struct Here {
    server: TestServer,
    http: Http,
}

impl Here {
    async fn new() -> Self {
        Self::on(TestServer::start_on(fresh_database().await).await)
    }

    /// Where each request comes from another network.
    async fn spread() -> Self {
        let pool = fresh_database().await;
        let server = TestServer::start_configured(pool, |c| c.behind_proxy = true).await;
        let http = Http::spread(&server);
        Self { server, http }
    }

    fn on(server: TestServer) -> Self {
        let http = Http::new(&server);
        Self { server, http }
    }

    async fn one(&self, name: &str) -> One {
        let person = Person::new();
        make_home_account(&self.server, &person, name).await;
        let token = session_of_device(&self.server, name, &person.device.public()).await;
        One {
            person,
            name: name.into(),
            token,
        }
    }

    async fn put(&self, from: &One, to: &One, item: &Posted) -> HttpReply {
        put_in(&self.http, &from.token, &to.person, item).await
    }

    /// `from` asks `to` to be friends, with an item of that id.
    async fn asks(&self, from: &One, to: &One, id: u8) -> HttpReply {
        self.put(from, to, &request(&from.person, &to.person, id))
            .await
    }

    /// `from` answers `to` with the conversation of the two.
    async fn answers(&self, from: &One, to: &One, id: u8) -> HttpReply {
        let kind = Kind::Invite(Invite {
            space: 7,
            root: [1; 32],
            code: vec![2; 16],
            names_key: None,
            title: String::new(),
        });
        self.put(from, to, &item(&from.person, &to.person, id, &kind))
            .await
    }

    /// The waiting items, opened as the app of whose they are does, each with
    /// its id.
    async fn inbox(&self, of: &One) -> Vec<(String, Item)> {
        let listed = self.http.get_as("/v1/inbox", &of.token).await;
        assert_eq!(listed.status, 200, "{listed:?}");
        let open = |waiting: &serde_json::Value| {
            let sealed = B64.decode(waiting["sealed"].as_str().unwrap()).unwrap();
            let item = open_item(&of.person.secrets, &of.person.id(), &sealed);
            (waiting["id"].as_str().unwrap().to_owned(), item.unwrap())
        };
        let items = listed.body["items"].as_array().unwrap();
        items.iter().map(open).collect()
    }

    /// `of` deals with all that waits for them.
    async fn clears(&self, of: &One) {
        for (id, _) in self.inbox(of).await {
            let path = format!("/v1/inbox/{id}");
            let gone = self.http.delete_as(&path, &of.token).await;
            assert_eq!(gone.status, 204, "{gone:?}");
        }
        assert!(self.inbox(of).await.is_empty());
    }

    async fn closes(&self, of: &One) {
        let body = json!({ "open": false });
        let closed = self.http.put_as("/v1/inbox/open", &of.token, body).await;
        assert_eq!(closed.status, 204, "{closed:?}");
    }
}

fn changed(e: pb::event::Event) -> Option<()> {
    matches!(e, pb::event::Event::InboxChanged(_)).then_some(())
}

fn refused(reply: &HttpReply) -> (u16, &str) {
    (reply.status, reply.code())
}

/// The same for all that an account's devices are told of.
#[tokio::test]
async fn an_item_stored_or_cleared_without_the_databases_answer_is_told() {
    for (lost, unanswered) in ways().await {
        let here = Here::on(TestServer::start_on(unanswered.pool.clone()).await);
        let (alice, bob) = (here.one("alice").await, here.one("bob").await);
        let (mut open, _) = Client::login(&here.server, &bob.person).await;
        unanswered.lose_next();
        here.asks(&alice, &bob, 1).await;
        told(&mut open, changed, &format!("the item: {lost:?}")).await;
        // Another commit of the server's may be the one that was lost, so that
        // the database is away only now.
        while here.http.get_as("/v1/inbox", &bob.token).await.status != 200 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let id = here.inbox(&bob).await.remove(0).0;
        unanswered.lose_next();
        let path = format!("/v1/inbox/{id}");
        here.http.delete_as(&path, &bob.token).await;
        told(&mut open, changed, &format!("its end: {lost:?}")).await;
    }
}

/// Nor can the sender ring somebody again whose app dropped what they sent.
#[tokio::test]
async fn one_item_from_a_sender_in_30_days_though_it_was_dealt_with() {
    let here = Here::new().await;
    let (alice, bob) = (here.one("alice").await, here.one("bob").await);
    let (mut open, _) = Client::login(&here.server, &bob.person).await;
    assert_eq!(here.asks(&alice, &bob, 1).await.status, 204);
    told(&mut open, changed, "the item").await;
    // Sent again while it waits: its sender never heard that it was stored, so
    // nor may the recipient have.
    assert_eq!(here.asks(&alice, &bob, 1).await.status, 204);
    told(&mut open, changed, "the item that still waits").await;
    let waiting = here.inbox(&bob).await;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].1.sender, alice.person.id());
    assert_eq!(waiting[0].1.kind, Kind::Friend);
    let more = here.asks(&alice, &bob, 2).await;
    assert_eq!(refused(&more), (403, "NOT_PERMITTED"));

    here.clears(&bob).await;
    told(&mut open, changed, "that it was dealt with").await;
    let content: Option<Vec<u8>> = sqlx::query_scalar("SELECT sealed FROM inbox_items")
        .fetch_one(&here.server.pool)
        .await
        .unwrap();
    assert_eq!(content, None);
    assert_eq!(here.asks(&alice, &bob, 1).await.status, 204, "a late retry");
    let more = here.asks(&alice, &bob, 2).await;
    assert_eq!(refused(&more), (403, "NOT_PERMITTED"));
    assert!(here.inbox(&bob).await.is_empty());

    for (days, left) in [(30, 1), (31, 0)] {
        sqlx::query(
            "UPDATE inbox_items SET received_on = (now() AT TIME ZONE 'UTC')::date - $1::int",
        )
        .bind(days)
        .execute(&here.server.pool)
        .await
        .unwrap();
        expire(&here.server.pool).await.unwrap();
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM inbox_items")
            .fetch_one(&here.server.pool)
            .await
            .unwrap();
        assert_eq!(rows, left, "{days} days on");
    }
    assert_eq!(here.asks(&alice, &bob, 2).await.status, 204);
}

/// Whoever somebody wrote to may answer them, once.
#[tokio::test]
async fn a_closed_inbox_takes_answers_alone() {
    let here = Here::new().await;
    let (alice, bob) = (here.one("alice").await, here.one("bob").await);
    let carol = here.one("carol").await;
    here.closes(&bob).await;
    let reply = here.asks(&carol, &bob, 1).await;
    assert_eq!(refused(&reply), (403, "NOT_PERMITTED"));
    assert_eq!(reply.body["message"], "They take no friend requests.");

    assert_eq!(here.asks(&bob, &alice, 1).await.status, 204);
    here.clears(&alice).await;
    assert_eq!(here.answers(&alice, &bob, 2).await.status, 204);
    let answered = here.inbox(&bob).await;
    assert!(matches!(answered[0].1.kind, Kind::Invite(_)));
    here.clears(&bob).await;
    let more = here.answers(&alice, &bob, 3).await;
    assert_eq!(refused(&more), (403, "NOT_PERMITTED"));
    // He may ask her again, who answered, and she answer again.
    assert_eq!(here.asks(&bob, &alice, 4).await.status, 204);
    here.clears(&alice).await;
    assert_eq!(here.answers(&alice, &bob, 5).await.status, 204);

    let open = json!({ "open": true });
    here.http.put_as("/v1/inbox/open", &bob.token, open).await;
    assert_eq!(here.asks(&carol, &bob, 1).await.status, 204);
}

/// Two who asked each other: the one who dealt with the other's answers, and
/// the answer takes the place of what they asked.
#[tokio::test]
async fn requests_that_cross_are_answered() {
    let here = Here::new().await;
    let (alice, bob) = (here.one("alice").await, here.one("bob").await);
    assert_eq!(here.asks(&alice, &bob, 1).await.status, 204);
    assert_eq!(here.asks(&bob, &alice, 2).await.status, 204);
    let early = here.answers(&alice, &bob, 3).await;
    assert_eq!(refused(&early), (403, "NOT_PERMITTED"));
    here.clears(&alice).await;
    assert_eq!(here.answers(&alice, &bob, 3).await.status, 204);
    let waiting = here.inbox(&bob).await;
    assert_eq!(waiting.len(), 1);
    assert!(matches!(waiting[0].1.kind, Kind::Invite(_)));
}

#[tokio::test]
async fn what_waits_still_is_withdrawn_and_counts_as_sent() {
    let here = Here::new().await;
    let (alice, bob) = (here.one("alice").await, here.one("bob").await);
    here.asks(&alice, &bob, 1).await;
    let (mut open, _) = Client::login(&here.server, &bob.person).await;
    let path = format!("/v1/inbox/to/{}", b64(bob.person.id().to_vec()));
    let of_nobody = here.http.delete_as(&path, &bob.token).await;
    assert_eq!(of_nobody.status, 204);
    assert_eq!(here.inbox(&bob).await.len(), 1);
    let withdrawn = here.http.delete_as(&path, &alice.token).await;
    assert_eq!(withdrawn.status, 204);
    told(&mut open, changed, "that it was withdrawn").await;
    assert!(here.inbox(&bob).await.is_empty());
    let more = here.asks(&alice, &bob, 2).await;
    assert_eq!(refused(&more), (403, "NOT_PERMITTED"));
}

#[tokio::test]
async fn a_full_inbox_refuses() {
    let here = Here::new().await;
    let (alice, bob) = (here.one("alice").await, here.one("bob").await);
    let filled = |from: i64, to: i64| {
        sqlx::query(
            "INSERT INTO inbox_items (mark, recipient, id, sealed)
             SELECT sha256(g::text::bytea), 'bob', '\\x00', $3::bytea FROM generate_series($1, $2) g",
        )
        .bind(from)
        .bind(to)
        .bind(vec![7u8; moose_core::inbox::SEALED_BYTES])
        .execute(&here.server.pool)
    };
    filled(1, WAITING - 1).await.unwrap();
    assert_eq!(here.asks(&alice, &bob, 1).await.status, 204);
    let listed = here.http.get_as("/v1/inbox", &bob.token).await;
    let listed = listed.body["items"].as_array().unwrap().len();
    assert_eq!(listed as i64, WAITING);
    let carol = here.one("carol").await;
    let reply = here.asks(&carol, &bob, 1).await;
    assert_eq!(refused(&reply), (429, "RATE_LIMITED"));
}

/// Answers don't count, nor what is refused.
#[tokio::test]
async fn a_person_asks_so_many_in_a_day() {
    let here = Here::spread().await;
    let alice = here.one("alice").await;
    for n in 0..A_DAY {
        let other = here.one(&format!("other{n}")).await;
        let reply = here.asks(&alice, &other, 1).await;
        assert_eq!(reply.status, 204, "{n}: {reply:?}");
        assert_eq!(here.asks(&alice, &other, 1).await.status, 204);
        assert_eq!(here.asks(&alice, &other, 2).await.status, 403);
    }
    let bob = here.one("bob").await;
    let reply = here.asks(&alice, &bob, 1).await;
    assert_eq!(refused(&reply), (429, "RATE_LIMITED"));
    assert_eq!(here.asks(&bob, &alice, 1).await.status, 204);
    here.clears(&alice).await;
    assert_eq!(here.answers(&alice, &bob, 2).await.status, 204);
}

/// So that one site, with as many accounts as it likes, can't keep everybody
/// else out.
#[tokio::test]
async fn one_site_has_a_share_of_what_strangers_send() {
    let pool = fresh_database().await;
    let server = TestServer::start_configured(pool, |c| c.behind_proxy = true).await;
    let mut here = Here::on(server);
    let bob = here.one("bob").await;
    let mut landed = 0;
    for n in 0..PER_SITE_PER_HOUR as usize + 3 {
        // Every /64 of a /56 is of one site.
        here.http.forwarded_for = Some(format!("2001:db8:1:2{n:02x}::1"));
        let other = here.one(&format!("other{n}")).await;
        match here.asks(&other, &bob, 1).await {
            reply if reply.status == 204 => landed += 1,
            reply => assert_eq!(refused(&reply), (429, "RATE_LIMITED")),
        }
    }
    assert_eq!(landed, PER_SITE_PER_HOUR as usize);
    here.http.forwarded_for = Some("203.0.113.9".into());
    let carol = here.one("carol").await;
    assert_eq!(here.asks(&carol, &bob, 1).await.status, 204);
}

#[tokio::test]
async fn only_a_signed_in_account_sends_and_only_an_item() {
    let here = Here::new().await;
    let (alice, bob) = (here.one("alice").await, here.one("bob").await);
    let good = request(&alice.person, &bob.person, 1);
    let bobs = format!("/v1/inbox/{}", b64(bob.person.id().to_vec()));
    let body = serde_json::to_value(&good).unwrap();
    let reply = here.http.post(&bobs, body).await;
    assert_eq!(refused(&reply), (401, "NOT_AUTHENTICATED"));
    let nobody = One {
        person: Person::new(),
        ..here.one("carol").await
    };
    let reply = here.put(&alice, &nobody, &good).await;
    assert_eq!(refused(&reply), (404, "NOT_FOUND"));
    let reply = here.put(&alice, &alice, &good).await;
    assert_eq!(refused(&reply), (400, "MALFORMED"));
    for (id, sealed) in [
        (b64([1; 15]), good.sealed.clone()),
        (good.id.clone(), b64(vec![7; 1000])),
        (good.id.clone(), "?".into()),
    ] {
        let reply = here.put(&alice, &bob, &Posted { id, sealed }).await;
        assert_eq!(refused(&reply), (400, "MALFORMED"));
    }
    moose_server::operator::suspend(&here.server.pool, &alice.name)
        .await
        .unwrap();
    assert_eq!(here.put(&alice, &bob, &good).await.status, 401);
    assert!(here.inbox(&bob).await.is_empty());
}

#[tokio::test]
async fn only_the_owner_reads_or_clears_an_inbox() {
    let here = Here::new().await;
    let (alice, bob) = (here.one("alice").await, here.one("bob").await);
    here.asks(&alice, &bob, 1).await;
    let reply = here.http.get_as("/v1/inbox", "AAAA").await;
    assert_eq!(reply.status, 401);
    assert!(here.inbox(&alice).await.is_empty());
    let path = format!("/v1/inbox/{}", here.inbox(&bob).await[0].0);
    assert_eq!(here.http.delete_as(&path, &alice.token).await.status, 204);
    assert_eq!(here.inbox(&bob).await.len(), 1);
}

/// What the database holds of an item doesn't say who sent it.
#[tokio::test]
async fn the_database_names_no_sender() {
    let here = Here::new().await;
    let (alice, bob) = (here.one("alice").await, here.one("bob").await);
    here.asks(&alice, &bob, 1).await;
    let row: String = sqlx::query_scalar("SELECT i::text FROM inbox_items i")
        .fetch_one(&here.server.pool)
        .await
        .unwrap();
    let hex = |key: PublicKey| -> String {
        (key.as_bytes().iter().map(|b| format!("{b:02x}"))).collect()
    };
    for told in [
        alice.name,
        hex(alice.person.id()),
        hex(alice.person.device.public()),
    ] {
        assert!(!row.contains(&told), "{told} in {row}");
    }
}
