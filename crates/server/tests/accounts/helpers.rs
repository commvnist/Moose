//! Getting an account back through friends, as its home handles it.

use super::*;
use moose_core::account::RecoveryOrder;
use moose_core::address::Address;
use moose_core::helpers::{self, HelperSet};
use moose_server::operator;

/// An account "owner" with helpers, and a device that asks for it.
struct Case {
    server: TestServer,
    http: Http,
    owner: Person,
    token: String,
    address: Address,
    friends: Vec<SigningKey>,
    set: HelperSet,
    /// The new device's token, secret and key.
    asks: ([u8; 32], [u8; 32], [u8; 32]),
}

/// What the code ties the request to.
const TIE: [u8; 32] = [8; 32];

async fn case(count: usize) -> Case {
    case_answering_after(count, 100).await
}

/// `ms`: how long each answer takes at least.
async fn case_answering_after(count: usize, ms: u64) -> Case {
    let server = TestServer::start_configured(fresh_database().await, |c| {
        c.web_origin = Url::parse(ORIGIN).unwrap();
        c.behind_proxy = true;
        c.helper_step = std::time::Duration::from_millis(ms);
    })
    .await;
    let mut http = Http::new(&server);
    http.forwarded_for = Some("10.1.0.1".into());
    let owner = Person::new();
    let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
    let token = token_of(&made);
    let address = Address::parse(&format!("owner@{DOMAIN}")).unwrap();
    let friends: Vec<SigningKey> = (0..count).map(|_| SigningKey::generate()).collect();
    let keys: Vec<PublicKey> = friends.iter().map(SigningKey::public).collect();
    let set = HelperSet::make(&owner.identity, &address, &keys, &owner.recovery).unwrap();
    let (secret, key) = helpers::request_key();
    let case = Case {
        server,
        http,
        owner,
        token,
        address,
        friends,
        set,
        asks: ([5; 32], secret, key),
    };
    assert_eq!(case.puts(&case.owner.recovery).await, 204);
    case
}

impl Case {
    fn set_json(&self, signer: &RecoveryKey) -> Value {
        let slots: Vec<Value> = self
            .set
            .slots
            .iter()
            .map(|s| {
                json!({
                    "token": B64.encode(s.token_hash),
                    "answer_hash": B64.encode(s.answer_hash),
                    "answer": B64.encode(&s.answer),
                    "share": B64.encode(&s.share),
                })
            })
            .collect();
        json!({
            "set": B64.encode(self.set.id),
            "slots": slots,
            "boxes": B64.encode(&self.set.boxes),
            "order": ordered(signer, RecoveryOrder::Helpers(&self.set.digest()), &self.token),
        })
    }

    async fn puts(&self, signer: &RecoveryKey) -> u16 {
        let body = self.set_json(signer);
        self.http
            .put_as("/v1/account/helpers", &self.token, body)
            .await
            .status
    }

    async fn held(&self) -> Value {
        self.http
            .get_as("/v1/account/helpers", &self.token)
            .await
            .body
    }

    fn request(&self) -> [u8; 32] {
        helpers::request_id(&self.asks.0)
    }

    async fn asks_as(&self, name: &str, token: [u8; 32], asked: impl Into<Value>) -> HttpReply {
        let body = json!({
            "name": name,
            "token": B64.encode(token),
            "key": B64.encode(self.asks.2),
            "asked": asked.into(),
        });
        let reply = self.http.post("/v1/helpers/ask", body).await;
        self.looked_at().await;
        reply
    }

    /// Waits until the home looked at every request that came.
    async fn looked_at(&self) {
        let began = std::time::Instant::now();
        while !self.server.app.helper_inbox.is_done() {
            assert!(began.elapsed().as_secs() < 120, "nobody looks at requests");
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    }

    /// Has enough friends say yes, waits, and has them pass on their shares.
    async fn has_all_passed_on(&self) {
        self.asks().await;
        for slot in 0..3 {
            assert_eq!(self.says(slot, "yes").await, 200);
        }
        self.later("7 days").await;
        for slot in 0..3 {
            assert_eq!(self.passes(slot).await, 204);
        }
    }

    async fn asks(&self) -> Value {
        let reply = self.asks_as("owner", self.asks.0, now()).await;
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        reply.body
    }

    async fn looks(&self, name: &str, friend: &SigningKey) -> Value {
        let owner = self.owner.id();
        let token = helpers::token(friend, &owner, &owner, &self.address).unwrap();
        let body = json!({ "name": name, "token": B64.encode(token.as_ref()) });
        let reply = self.http.post("/v1/helpers/look", body).await;
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        reply.body
    }

    /// The ids of the requests the first friend's app finds.
    async fn open(&self) -> Vec<String> {
        let found = self.looks("owner", &self.friends[0]).await;
        let requests = found["found"]["requests"].as_array().unwrap().clone();
        let id = |r: &Value| r["id"].as_str().unwrap().to_owned();
        requests.iter().map(id).collect()
    }

    /// What friend `slot` sends to `/v1/helpers/{what}`.
    async fn answers(&self, slot: usize, what: &str, more: Value) -> HttpReply {
        let sealed = &self.set.slots[slot].answer;
        let (own, id) = (&self.friends[slot], &self.set.id);
        let key = helpers::open_answer(own, &self.address, id, slot as u8, sealed).unwrap();
        let mut body = json!({
            "name": "owner",
            "request": B64.encode(self.request()),
            "answer": B64.encode(key.as_ref()),
        });
        body.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        self.http.post(&format!("/v1/helpers/{what}"), body).await
    }

    async fn says(&self, slot: usize, what: &str) -> u16 {
        self.answers(slot, what, json!({})).await.status
    }

    async fn passes(&self, slot: usize) -> u16 {
        let shared = self.answers(slot, "share", json!({})).await;
        if shared.status != 200 {
            return shared.status;
        }
        let share = B64.decode(shared.body["share"].as_str().unwrap()).unwrap();
        let sealed = helpers::pass_on(
            &self.friends[slot],
            &self.owner.id(),
            &self.address,
            &self.set.id,
            slot as u8,
            &share,
            &TIE,
            &self.asks.2,
        )
        .unwrap();
        let sealed = json!({ "sealed": B64.encode(sealed) });
        self.answers(slot, "pass", sealed).await.status
    }

    /// Has `interval` go by for everything about helpers.
    async fn later(&self, interval: &str) {
        for sql in [
            "UPDATE helper_requests SET asked_at = asked_at - $1::interval,
                    put_at = put_at - $1::interval, waits_from = waits_from - $1::interval",
            "UPDATE helper_sets SET drops_at = drops_at - $1::interval,
                    asks_from = asks_from - $1::interval, paused_at = paused_at - $1::interval",
            "UPDATE home_accounts SET suspended_at = suspended_at - $1::interval",
            "UPDATE helper_slots SET drops_at = drops_at - $1::interval",
            "UPDATE account_notices SET at = at - $1::interval WHERE kind LIKE 'friends%'",
        ] {
            sqlx::query(sql)
                .bind(interval)
                .execute(&self.server.pool)
                .await
                .unwrap();
        }
    }

    async fn notices(&self, token: &str) -> Vec<String> {
        let listed = self.http.get_as("/v1/account/notices", token).await;
        let all = listed.body["notices"].as_array().unwrap().clone();
        let kind = |n: &Value| n["kind"].as_str().unwrap().to_owned();
        let friends = |kind: &String| kind.starts_with("friends");
        all.iter().map(kind).filter(friends).collect()
    }

    fn drop_json(&self, slot: Option<u8>, signer: Option<&RecoveryKey>) -> Value {
        let digest = helpers::drop_digest(&self.set.id, slot);
        let order = |r| ordered(r, RecoveryOrder::DropHelpers(&digest), &self.token);
        json!({ "set": B64.encode(self.set.id), "slot": slot, "order": signer.map(order) })
    }

    async fn drops(&self, slot: Option<u8>, signer: Option<&RecoveryKey>) -> u16 {
        let body = self.drop_json(slot, signer);
        self.http
            .post_json_as("/v1/account/helpers/drop", &self.token, body)
            .await
            .status
    }
}

#[tokio::test]
async fn enough_friends_give_the_recovery_key_back_after_seven_days_and_no_sooner() {
    let case = case(4).await;
    assert_eq!(case.asks().await["yes"], 0);
    assert_eq!(
        case.asks().await,
        case.asks_as("nobody", [6; 32], now()).await.body
    );
    let found = case.looks("owner", &case.friends[2]).await["found"].clone();
    assert_eq!(found["slot"], 2);
    assert_eq!(found["requests"][0]["key"], B64.encode(case.asks.2));

    for slot in 0..2 {
        assert_eq!(case.says(slot, "yes").await, 200);
    }
    let waits = case.asks().await;
    assert_eq!(
        (waits["yes"].as_i64(), waits["needed"].as_i64()),
        (Some(2), Some(3))
    );
    assert!(waits["ready_at"].as_u64().unwrap() >= now() + 7 * 24 * 3600 - 60);
    case.later("6 days 23 hours").await;
    assert_eq!(case.passes(0).await, 403);
    case.later("1 hour").await;
    for slot in 0..2 {
        assert_eq!(case.passes(slot).await, 204);
    }
    // A majority is there only with the third, who has to have said yes.
    assert_eq!(case.asks().await["given"], Value::Null);
    assert_eq!(case.passes(2).await, 403);
    assert_eq!(case.says(2, "yes").await, 200);
    assert_eq!(case.passes(2).await, 204);
    let given = case.asks().await["given"].clone();
    let shares: Vec<(u8, Vec<u8>)> = given["shares"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let sealed = B64.decode(s[1].as_str().unwrap()).unwrap();
            (s[0].as_u64().unwrap() as u8, sealed)
        })
        .collect();
    let boxes = B64.decode(given["boxes"].as_str().unwrap()).unwrap();
    let id = &case.set.id;
    let back = helpers::give_back(&case.asks.1, &case.address, id, &TIE, &shares, &boxes);
    let (back, identity) = back.unwrap();
    assert_eq!(identity, case.owner.id());
    assert_eq!(back.to_display(), case.owner.recovery.to_display());

    // It signs in, which ends the request.
    assert_eq!(recovery_login(&case.http, "owner", &back).await.status, 200);
    assert_eq!(
        case.asks().await,
        json!({ "ended": true, "yes": 0, "needed": null, "ready_at": null, "given": null })
    );
    assert_eq!(case.says(0, "yes").await, 404);
}

#[tokio::test]
async fn whoever_can_use_the_account_is_told_of_a_request_and_ends_it() {
    let case = case(4).await;
    let phone = token_of(&password_login(&case.http, "owner", "pw").await);
    let told = async || (case.notices(&case.token).await, case.notices(&phone).await);
    // Not of one no friend took for the person's, which anybody can make.
    case.asks().await;
    assert_eq!(told().await, (vec![], vec!["friends-changed".into()]));
    assert_eq!(case.says(0, "yes").await, 200);
    let asked = String::from("friends");
    assert_eq!(
        told().await,
        (
            vec![asked.clone()],
            vec![asked.clone(), "friends-changed".into()]
        )
    );
    // Taken back, it is as if it had never been said.
    assert_eq!(case.says(0, "no").await, 204);
    assert_eq!(case.notices(&case.token).await, Vec::<String>::new());
    assert_eq!(case.held().await["gives_at"], Value::Null);

    // By "Stop it", on any device.
    assert_eq!(case.says(0, "yes").await, 200);
    assert!(case.held().await["gives_at"].as_u64().unwrap() > now());
    let stopped = case.http.post_as("/v1/account/helpers/stop", &phone).await;
    assert_eq!(stopped.status, 204);
    assert_eq!(case.asks().await["ended"], true);
    assert!(case.open().await.is_empty());
    assert_eq!(case.notices(&case.token).await, Vec::<String>::new());

    // And by any way in, with a request of its own each time.
    let mut case = case;
    let ways = ["password", "recovery key", "new password"];
    for (nth, way) in ways.into_iter().enumerate() {
        case.asks.0 = [40 + nth as u8; 32];
        assert_eq!(case.asks().await["ended"], false);
        assert_eq!(case.says(0, "yes").await, 200, "{way}");
        // Not by calling off another way in.
        sqlx::query(
            "INSERT INTO password_requests (name, instead_of, device_key, record, wrapped, due_at)
             VALUES ('owner', '', $1, '', '', now() + interval '3 days')",
        )
        .bind(case.owner.device.public().to_vec())
        .execute(&case.server.pool)
        .await
        .unwrap();
        let path = "/v1/account/password/request";
        assert_eq!(case.http.delete_as(path, &case.token).await.status, 204);
        // Nor by a device that another one links, which shows no way in.
        let owner = &case.owner.device;
        assert_eq!(prove(&case.http, &case.token, owner).await, 204);
        let new = SigningKey::generate().public();
        let linked = signin::links(&case.http, &case.token, owner, &new).await;
        assert_eq!(linked.status, 200, "{:?}", linked.body);
        assert_eq!(case.asks().await["ended"], false, "{way}");
        let signed_in = match nth {
            0 => password_login(&case.http, "owner", "pw").await,
            2 => {
                let to = "another password";
                let changed = password_change(&case.http, &case.token, "owner", "pw", to).await;
                assert_eq!(changed.status, 204);
                assert_eq!(case.asks().await["ended"], true, "{way}");
                continue;
            }
            _ => recovery_login(&case.http, "owner", &case.owner.recovery).await,
        };
        assert_eq!(signed_in.status, 200);
        assert_eq!(case.asks().await["ended"], true, "{way}");
    }
}

#[tokio::test]
async fn an_answer_takes_the_helpers_own_key_which_no_device_of_the_account_has() {
    let case = case(3).await;
    case.asks().await;
    // The owner's identity key, which a removed device has too, makes each
    // friend's token, and finds the answer key sealed.
    let owner = &case.owner;
    let friend = case.friends[0].public();
    let token = helpers::token(&owner.identity, &friend, &owner.id(), &case.address).unwrap();
    let body = json!({ "name": "owner", "token": B64.encode(token.as_ref()) });
    let found = case.http.post("/v1/helpers/look", body).await.body["found"].clone();
    let sealed = B64.decode(found["answer"].as_str().unwrap()).unwrap();
    let id = &case.set.id;
    assert!(helpers::open_answer(&owner.identity, &case.address, id, 0, &sealed).is_err());
    for what in ["yes", "no", "share", "pass"] {
        let body = json!({
            "name": "owner",
            "request": B64.encode(case.request()),
            "answer": B64.encode(token.as_ref()),
            "sealed": B64.encode([0; helpers::PASSED_BYTES]),
        });
        let refused = case.http.post(&format!("/v1/helpers/{what}"), body).await;
        assert_eq!(refused.status, 404, "{what}");
    }

    // Nothing tells a stranger who has helpers, or who they are.
    let nothing = json!({ "found": null });
    assert_eq!(case.looks("nobody", &case.friends[0]).await, nothing);
    assert_eq!(case.looks("owner", &SigningKey::generate()).await, nothing);
    // One friend's yes is of one request at a time.
    let other = helpers::request_id(&[9; 32]);
    case.asks_as("owner", [9; 32], now()).await;
    assert_eq!(case.says(0, "yes").await, 200);
    let body = json!({ "request": B64.encode(other) });
    assert_eq!(case.answers(0, "yes", body).await.status, 200);
    assert_eq!(case.asks().await["yes"], 0);
}

#[tokio::test]
async fn who_asks_from_a_few_networks_pushes_out_nobody_elses_request() {
    let mut case = case(4).await;
    let real = B64.encode(case.request());
    let began = now() - 3600;
    case.later("2 hours").await;
    let mut asks_from = async |address: String, token: [u8; 32]| {
        case.http.forwarded_for = Some(address);
        assert_eq!(case.asks_as("owner", token, began).await.status, 200);
        case.open().await
    };
    let token = |n: u8| {
        let mut token = [100; 32];
        token[0] = n;
        token
    };
    let open = asks_from("10.1.0.1".into(), [5; 32]).await;
    assert!(open.contains(&real));
    // Ten addresses in five networks fill every place, and ask on.
    for n in 0..120 {
        let from = format!("10.{}.{}.1", 2 + n % 5, n / 5 % 2);
        let open = asks_from(from, token(n)).await;
        assert!(open.contains(&real), "{n}");
        assert!(open.len() <= 50);
    }
    assert_eq!(asks_from("10.1.0.1".into(), [5; 32]).await.len(), 50);
}

/// Its device asks again each minute, which keeps its place among as many
/// networks as there are places.
#[tokio::test]
async fn a_request_whose_device_asks_again_isnt_the_oldest() {
    let mut case = case(4).await;
    let real = B64.encode(case.request());
    let mut asks_from = async |n: u8, token: [u8; 32]| {
        case.http.forwarded_for = Some(format!("10.{n}.0.1"));
        assert_eq!(case.asks_as("owner", token, now()).await.status, 200);
        case.open().await
    };
    asks_from(200, [5; 32]).await;
    for n in 1..50 {
        asks_from(n, [100 + n; 32]).await;
    }
    asks_from(200, [5; 32]).await;
    for n in 50..99 {
        let open = asks_from(n, [100 + n; 32]).await;
        assert_eq!(open.len(), 50);
        assert!(open.contains(&real), "{n}");
    }
}

/// One friend can't have a device try one thing after the other.
#[tokio::test]
async fn a_friend_passes_on_once_for_a_request_also_after_taking_it_back() {
    let case = case(4).await;
    case.has_all_passed_on().await;
    let given = case.asks().await["given"].clone();
    assert_eq!(given["shares"].as_array().unwrap().len(), 3);
    let other = json!({ "sealed": B64.encode([1; helpers::PASSED_BYTES]) });
    assert_eq!(case.answers(2, "pass", other.clone()).await.status, 204);
    assert_eq!(case.asks().await["given"], given);
    // The yes again is the one there is.
    assert_eq!(case.says(2, "yes").await, 200);
    assert_eq!(case.asks().await["given"], given);
    assert_eq!(case.says(2, "no").await, 204);
    assert_eq!(case.says(2, "yes").await, 403);
    assert_eq!(case.answers(2, "pass", other.clone()).await.status, 403);
    // Nor by way of another request.
    let asked = json!({ "request": B64.encode(helpers::request_id(&[9; 32])) });
    case.asks_as("owner", [9; 32], now()).await;
    assert_eq!(case.answers(2, "yes", asked).await.status, 200);
    assert_eq!(case.says(2, "yes").await, 403);
    // Another friend still can.
    assert_eq!(case.says(3, "yes").await, 200);
    assert_eq!(case.passes(3).await, 204);
    let shares = case.asks().await["given"]["shares"].clone();
    let slots: Vec<_> = shares.as_array().unwrap().iter().map(|s| &s[0]).collect();
    assert_eq!(slots, [0, 1, 3]);
}

#[tokio::test]
async fn requests_from_many_networks_push_one_out_until_its_device_asks_again() {
    let mut case = case(4).await;
    let real = B64.encode(case.request());
    let began = now() - 3600;
    case.later("2 hours").await;
    let asks_from = async |case: &mut Case, address: String, token: [u8; 32], asked| {
        case.http.forwarded_for = Some(address);
        assert_eq!(case.asks_as("owner", token, asked).await.status, 200);
    };
    // One site has 5 places, and one provider 10.
    asks_from(&mut case, "10.1.0.1".into(), [5; 32], began).await;
    let token = |n: u8, m: u8| {
        let mut token = [n; 32];
        token[0] = m;
        token
    };
    for m in 0..20 {
        asks_from(&mut case, "10.2.0.1".into(), token(100, m), now()).await;
        asks_from(&mut case, format!("10.3.{m}.1"), token(101, m), now()).await;
    }
    assert_eq!(case.open().await.len(), 1 + 5 + 10);
    // Many providers push it out; its device puts it back as it was.
    for m in 0..60 {
        asks_from(
            &mut case,
            format!("10.{}.0.1", 20 + m),
            token(102, m),
            now(),
        )
        .await;
    }
    assert_eq!(case.open().await.len(), 50);
    assert!(!case.open().await.contains(&real));
    asks_from(&mut case, "10.1.0.1".into(), [5; 32], began).await;
    let found = case.looks("owner", &case.friends[0]).await;
    let requests = found["found"]["requests"].as_array().unwrap().clone();
    let back = requests.iter().find(|r| r["id"] == real.as_str()).unwrap();
    assert_eq!(back["asked"].as_u64(), Some(began));
    // With a yes it stays, whatever comes.
    assert_eq!(case.says(0, "yes").await, 200);
    for m in 0..60 {
        asks_from(
            &mut case,
            format!("10.{}.0.1", 20 + m),
            token(103, m),
            now(),
        )
        .await;
    }
    assert!(case.open().await.contains(&real));
    // The others go after two days, and one that is too old isn't taken.
    case.later("2 days 1 minute").await;
    assert_eq!(case.open().await, [real]);
    let old = now() - 31 * 24 * 3600;
    let refused = case.asks_as("owner", [77; 32], old).await;
    assert_eq!(refused.body["ended"], true);
}

#[tokio::test]
async fn no_time_a_request_can_say_tells_who_has_helpers() {
    let case = case(3).await;
    let without = self::case(3).await;
    let recovery = &without.owner.recovery;
    assert_eq!(without.drops(None, Some(recovery)).await, 204);
    let day = 24 * 3600;
    let now = now() as i64;
    for (nth, (asked, ended)) in [
        (i64::MIN, true),
        (-1, true),
        (0, true),
        (now - 31 * day, true),
        (now - 29 * day, false),
        (now + 30, false),
    ]
    .into_iter()
    .enumerate()
    {
        for (case, name) in [(&case, "owner"), (&without, "owner"), (&case, "nobody")] {
            let reply = case.asks_as(name, [60 + nth as u8; 32], asked).await;
            assert_eq!(reply.status, 200, "{name} {asked}: {:?}", reply.body);
            let expected = json!({
                "ended": ended, "yes": 0, "needed": null, "ready_at": null, "given": null
            });
            assert_eq!(reply.body, expected, "{name} {asked}");
        }
    }
    // One from the future is told so, whoever it is for.
    for (nth, asked) in [now + 90, now + 400 * day, i64::MAX]
        .into_iter()
        .enumerate()
    {
        for (case, name) in [(&case, "owner"), (&without, "owner"), (&case, "nobody")] {
            let reply = case.asks_as(name, [80 + nth as u8; 32], asked).await;
            assert_eq!(reply.status, 400, "{name} {asked}");
            let said = reply.body.to_string();
            assert!(said.contains("ahead of the server's clock"), "{said}");
        }
    }
}

/// The same steps with a name nobody has, an account without helpers and one
/// with some: no order of requests and times has them answered otherwise.
#[tokio::test]
async fn whatever_is_asked_and_when_the_answer_is_the_same_without_a_yes() {
    let case = case(3).await;
    let without = self::case(3).await;
    let recovery = &without.owner.recovery;
    assert_eq!(without.drops(None, Some(recovery)).await, 204);
    let day = 24 * 3600;
    let now = now() as i64;
    // What goes by first, whose token, and how long ago it says it was made.
    let steps = [
        ("0 days", 1, 30 * day - 60),
        ("2 minutes", 1, 30 * day - 60),
        ("0 days", 1, 30 * day + 60),
        ("0 days", 1, 0),
        ("0 days", 2, 0),
        ("3 days", 2, 3 * day),
        ("0 days", 2, 0),
        ("40 days", 2, 0),
        ("0 days", 2, 43 * day),
        ("0 days", 2, -5 * day),
        ("0 days", 1, 29 * day),
    ];
    for (nth, (goes_by, whose, ago)) in steps.into_iter().enumerate() {
        for case in [&case, &without] {
            case.later(goes_by).await;
        }
        let mut answers = Vec::new();
        for (case, name) in [(&case, "owner"), (&without, "owner"), (&case, "nobody")] {
            let began = std::time::Instant::now();
            let reply = case.asks_as(name, [whose; 32], now - ago).await;
            assert_eq!(reply.status, if ago < 0 { 400 } else { 200 });
            // Nor does how busy the server is.
            assert!(began.elapsed().as_millis() >= 100, "{:?}", began.elapsed());
            answers.push(reply.body);
        }
        if ago < 0 {
            // But for the number by which the log is searched.
            for answer in &mut answers {
                assert!(
                    answer
                        .as_object_mut()
                        .unwrap()
                        .remove("reference")
                        .is_some()
                );
            }
            assert!(answers.iter().all(|a| *a == answers[0]), "{answers:?}");
            continue;
        }
        let expected = json!({
            "ended": ago >= 30 * day, "yes": 0, "needed": null, "ready_at": null, "given": null
        });
        assert_eq!(answers, vec![expected; 3], "step {nth}");
    }
    // Nor does a yes that was taken back.
    case.asks().await;
    assert_eq!(case.says(0, "yes").await, 200);
    assert_eq!(case.says(0, "no").await, 204);
    assert_eq!(
        case.asks().await,
        case.asks_as("nobody", [6; 32], now).await.body
    );
}

#[tokio::test]
async fn once_the_shares_went_out_every_device_is_told_until_the_recovery_key_is_replaced() {
    let case = case(4).await;
    let phone = token_of(&password_login(&case.http, "owner", "pw").await);
    let given = "friends-given";
    case.asks().await;
    for slot in 0..3 {
        assert_eq!(case.says(slot, "yes").await, 200);
    }
    case.later("7 days").await;
    for slot in 0..2 {
        assert_eq!(case.passes(slot).await, 204);
    }
    assert!(!case.notices(&case.token).await.contains(&given.to_owned()));
    assert_eq!(case.held().await["given"], json!([]));
    // Before the new device can have any of it.
    assert_eq!(case.passes(2).await, 204);
    assert_eq!(case.notices(&case.token).await, [given]);
    assert_ne!(case.asks().await["given"], Value::Null);
    let agreed = json!([{ "set": B64.encode(case.set.id), "slots": [0, 1, 2] }]);
    assert_eq!(case.held().await["given"], agreed);
    // It is too late to be told that it can be stopped.
    assert_eq!(case.notices(&case.token).await, [given]);
    assert!(case.notices(&phone).await.contains(&given.to_owned()));
    assert_eq!(case.held().await["gives_at"], Value::Null);

    // "Stop it" of a device that didn't know yet hides nothing.
    let stopped = case.http.post_as("/v1/account/helpers/stop", &phone).await;
    assert_eq!(stopped.status, 204);
    assert_eq!(case.asks().await["ended"], true);
    assert_eq!(case.notices(&case.token).await, [given]);
    // One device's answer is for that one alone.
    let listed = case.http.get_as("/v1/account/notices", &phone).await.body;
    let ids: Vec<i64> = listed["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_i64().unwrap())
        .collect();
    let seen = json!({ "ids": ids });
    case.http
        .post_json_as("/v1/account/notices/seen", &phone, seen)
        .await;
    assert_eq!(case.notices(&phone).await, Vec::<String>::new());
    assert_eq!(case.notices(&case.token).await, [given]);

    // New keys keep the recovery key; a new recovery key ends it.
    let renewed = Person {
        identity: SigningKey::generate(),
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&case.owner.recovery.to_display()).unwrap(),
    };
    let address = case.address.to_string();
    let recovery = &case.owner.recovery;
    let change = key_change(&case.owner, &renewed, &address, recovery, Some("new"));
    let changed = rotate(&case.http, &case.token, &change).await.0;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    assert_eq!(case.notices(&case.token).await, [given]);
    // However long nobody answers it, and who agreed is known still.
    case.later("91 days").await;
    assert_eq!(case.notices(&case.token).await, [given]);
    assert_eq!(case.held().await["given"], agreed);
    let stored = signed_document(&case.http, "owner").await;
    let new = RecoveryKey::generate();
    let next =
        moose_core::identity::change_recovery(&renewed.identity, &stored, recovery, &new, now())
            .unwrap();
    assert_eq!(prove(&case.http, &case.token, &renewed.device).await, 204);
    let put = put_identity(&case.http, &case.token, &next).await;
    assert_eq!(put.status, 204, "{:?}", put.body);
    assert_eq!(case.notices(&case.token).await, Vec::<String>::new());
    assert_eq!(case.held().await["given"], json!([]));
}

#[tokio::test]
async fn only_the_recovery_key_sets_helpers_and_a_session_alone_drops_them_slowly() {
    let case = case(4).await;
    let phone = token_of(&password_login(&case.http, "owner", "pw").await);
    let other = RecoveryKey::generate();
    assert_eq!(case.puts(&other).await, 403);
    let mut changed = case.set_json(&case.owner.recovery);
    changed["slots"][0]["share"] = changed["slots"][1]["share"].clone();
    let refused = case
        .http
        .put_as("/v1/account/helpers", &case.token, changed)
        .await;
    assert_eq!(refused.status, 403);
    let mut short = case.set_json(&case.owner.recovery);
    short["slots"].as_array_mut().unwrap().truncate(2);
    let refused = case
        .http
        .put_as("/v1/account/helpers", &case.token, short)
        .await;
    assert_eq!(refused.status, 400);

    // By a session alone: told, undone, and else done after 7 days.
    let answered = case.http.get_as("/v1/account/notices", &phone).await;
    let ids: Vec<i64> = answered.body["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_i64().unwrap())
        .collect();
    let seen = json!({ "ids": ids });
    case.http
        .post_json_as("/v1/account/notices/seen", &phone, seen)
        .await;
    assert_eq!(case.notices(&phone).await, Vec::<String>::new());
    assert_eq!(case.drops(None, None).await, 204);
    assert_eq!(case.notices(&phone).await, ["friends-changed"]);
    let soon = case.held().await["drops_at"].as_u64().unwrap();
    assert!(soon >= now() + 7 * 24 * 3600 - 60);
    case.later("6 days").await;
    assert_eq!(
        case.http
            .post_as("/v1/account/helpers/undo", &phone)
            .await
            .status,
        204
    );
    case.later("2 days").await;
    assert_eq!(case.held().await["set"], B64.encode(case.set.id));

    // One of four may go, and the request with them; with a second, all do.
    case.asks().await;
    assert_eq!(case.says(0, "yes").await, 200);
    assert_eq!(case.drops(Some(3), Some(&other)).await, 403);
    assert_eq!(case.asks().await["ended"], false);
    assert_eq!(case.drops(Some(3), Some(&case.owner.recovery)).await, 204);
    assert_eq!(case.asks().await["ended"], true);
    assert_eq!(case.held().await["slots"].as_array().unwrap().len(), 3);
    assert_eq!(
        case.looks("owner", &case.friends[3]).await["found"],
        Value::Null
    );
    assert_eq!(case.drops(Some(2), None).await, 204);
    assert_eq!(case.held().await["slots"].as_array().unwrap().len(), 3);
    case.later("7 days").await;
    assert_eq!(case.held().await["set"], Value::Null);
    assert_eq!(case.drops(None, None).await, 404);
}

/// As if the server hadn't run for the last `interval`, or had run a version
/// that knows nothing of this.
async fn off_for(case: &Case, interval: &str) {
    let sql = "INSERT INTO server_alive (id, at) VALUES (1, now() - $1::interval)
               ON CONFLICT (id) DO UPDATE SET at = EXCLUDED.at";
    let pool = &case.server.pool;
    sqlx::query(sql).bind(interval).execute(pool).await.unwrap();
}

#[tokio::test]
async fn the_time_the_server_did_not_run_is_added_to_the_seven_days() {
    let day = 24 * 3600;
    let case = case(4).await;
    case.asks().await;
    for slot in 0..3 {
        assert_eq!(case.says(slot, "yes").await, 200);
    }
    // One day it ran, then eight not. The first to come is a friend's app.
    case.later("9 days").await;
    off_for(&case, "8 days").await;
    assert_eq!(case.passes(0).await, 403);
    let left = case.asks().await["ready_at"].as_u64().unwrap() - now();
    assert!((6 * day - 60..=6 * day).contains(&left), "{left} s left");
    case.later("5 days 23 hours").await;
    assert_eq!(case.passes(0).await, 403);
    case.later("1 hour").await;
    assert_eq!(case.passes(0).await, 204);

    // Friends whom a session alone removed, all or one.
    for (slot, left) in [(None, 0), (Some(3), 3)] {
        let case = self::case(4).await;
        assert_eq!(case.drops(slot, None).await, 204);
        case.later("9 days").await;
        off_for(&case, "8 days").await;
        moose_server::helpers::expire(&case.server.pool)
            .await
            .unwrap();
        assert_eq!(case.held().await["set"], B64.encode(case.set.id));
        let count = |held: Value| held["slots"].as_array().map(Vec::len);
        assert_eq!(count(case.held().await), Some(4));
        case.later("6 days").await;
        let held = case.held().await;
        assert_eq!(held["set"].is_null(), left == 0);
        assert_eq!(count(held).unwrap_or(0), left);
    }
}

/// Nobody can stop anything while the account is suspended.
#[tokio::test]
async fn while_an_account_is_suspended_nothing_goes_on_that_its_person_could_stop() {
    let mut case = case(4).await;
    let pool = case.server.pool.clone();
    case.asks().await;
    for slot in 0..3 {
        assert_eq!(case.says(slot, "yes").await, 200);
    }
    case.later("6 days").await;
    operator::suspend(&pool, "owner").await.unwrap();
    case.later("2 days").await;
    assert_eq!(case.asks().await["ended"], true);
    for slot in 0..3 {
        assert_eq!(case.says(slot, "yes").await, 404);
        assert_eq!(case.passes(slot).await, 404);
    }
    let before = now();
    case.asks.0 = [6; 32];
    case.asks_as("owner", [6; 32], before).await;
    let found = case.looks("owner", &case.friends[0]).await;
    assert_eq!(found["found"], Value::Null);

    // One made meanwhile is over too, and one made since is as any other.
    case.later("1 minute").await;
    operator::resume(&pool, "owner").await.unwrap();
    case.token = token_of(&password_login(&case.http, "owner", "pw").await);
    case.later("1 minute").await;
    case.asks_as("owner", [6; 32], before - 120).await;
    assert!(case.open().await.is_empty());
    case.asks().await;
    assert_eq!(case.says(0, "yes").await, 200);
    let told = case.notices(&case.token).await;
    assert!(told.contains(&"friends".into()), "{told:?}");

    // Given already, though its device didn't have it yet.
    let case = self::case(4).await;
    case.has_all_passed_on().await;
    operator::suspend(&case.server.pool, "owner").await.unwrap();
    assert_eq!(case.asks().await["given"], Value::Null);
}

/// An older version suspends or lets in without a word to this one's tables.
#[tokio::test]
async fn friends_a_session_removed_stay_as_much_longer_as_the_account_is_suspended() {
    for by_an_older_version in [false, true] {
        for (slot, left) in [(None, 0), (Some(3), 3)] {
            let mut case = case(4).await;
            let pool = case.server.pool.clone();
            assert_eq!(case.drops(slot, None).await, 204);
            case.later("5 days").await;
            let set = async |to: &str| {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "UPDATE home_accounts SET suspended_at = {to}"
                )))
                .execute(&pool)
                .await
                .unwrap();
            };
            match by_an_older_version {
                true => set("now()").await,
                false => operator::suspend(&pool, "owner").await.unwrap(),
            }
            case.later("30 days").await;
            moose_server::helpers::expire(&pool).await.unwrap();
            case.looks("owner", &case.friends[0]).await;
            case.later("30 days").await;
            match by_an_older_version {
                true => set("NULL").await,
                false => operator::resume(&pool, "owner").await.unwrap(),
            }
            case.token = token_of(&password_login(&case.http, "owner", "pw").await);
            let count = |held: Value| held["slots"].as_array().map_or(0, Vec::len);
            assert_eq!(count(case.held().await), 4);
            case.later("47 hours").await;
            assert_eq!(count(case.held().await), 4);
            case.later("1 hour").await;
            assert_eq!(count(case.held().await), left);
        }
    }
}

/// What the backup was made before is as if it hadn't been.
#[tokio::test]
async fn what_was_stopped_since_the_backup_does_not_go_on_after_it_is_put_back() {
    let case = case(4).await;
    let pool = &case.server.pool;
    let before = now() - 5;
    case.later("1 minute").await;
    assert_eq!(case.asks_as("owner", [6; 32], before).await.status, 200);
    case.asks().await;
    assert_eq!(case.open().await.len(), 2);
    for slot in 0..3 {
        assert_eq!(case.says(slot, "yes").await, 200);
    }
    assert_eq!(case.drops(Some(3), None).await, 204);
    case.later("6 days").await;
    for sql in [
        "INSERT INTO server_settings (name, value) VALUES ('restored',
             convert_to('{\"at\":1,\"went_back\":true,\"steps_moved\":false}', 'UTF8'))
         ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value",
        "INSERT INTO server_settings (name, value)
         SELECT 'database_seen', convert_to(s.system_identifier || '/' || d.oid || '/'
                    || 'server_settings'::regclass::oid, 'UTF8')
         FROM pg_database d, pg_control_system() s WHERE d.datname = current_database()
         ON CONFLICT (name) DO UPDATE SET value = EXCLUDED.value",
    ] {
        sqlx::query(sql).execute(pool).await.unwrap();
    }
    moose_server::db::after_restore(pool).await.unwrap();
    assert_eq!(case.asks().await["ended"], true);
    assert_eq!(case.says(0, "yes").await, 404);
    // Nor does one that no friend had answered, which its device puts again.
    assert_eq!(case.asks_as("owner", [6; 32], before).await.status, 200);
    assert_eq!(case.open().await, Vec::<String>::new());
    assert_eq!(case.notices(&case.token).await, Vec::<String>::new());
    case.later("6 days 23 hours").await;
    let count = |held: Value| held["slots"].as_array().map_or(0, Vec::len);
    assert_eq!(count(case.held().await), 4);
    // Once.
    moose_server::db::after_restore(pool).await.unwrap();
    case.later("1 hour").await;
    assert_eq!(count(case.held().await), 3);
}

/// As a device brings it that signs in to a community here, after a change
/// it made elsewhere.
#[tokio::test]
async fn a_recovery_key_or_address_changed_in_a_document_brought_here_ends_the_set() {
    for what in ["recovery key", "address"] {
        let case = case(4).await;
        case.has_all_passed_on().await;
        assert_eq!(case.notices(&case.token).await, ["friends-given"]);
        let owner = &case.owner;
        let stored = signed_document(&case.http, "owner").await;
        let next = match what {
            "address" => {
                document_listing(owner, "owner@elsewhere.example", 2, &[], &owner.recovery)
            }
            _ => {
                let new = RecoveryKey::generate();
                let (own, old) = (&owner.identity, &owner.recovery);
                moose_core::identity::change_recovery(own, &stored, old, &new, now()).unwrap()
            }
        };
        assert_eq!(prove(&case.http, &case.token, &owner.device).await, 204);
        signin::move_let(&case.server, "owner", &owner.device, "elsewhere.example").await;
        let (_, signed_in) = Client::login_with(&case.server, owner, next).await;
        signed_in.unwrap();
        let held = case.held().await;
        assert_eq!(held["set"], Value::Null, "{what}");
        let replaced = what == "recovery key";
        let still = held["given"].as_array().unwrap().len();
        assert_eq!(still, usize::from(!replaced), "{what}");
        assert_eq!(case.notices(&case.token).await.len(), still, "{what}");
        assert_eq!(case.asks().await["ended"], true, "{what}");
    }
}

/// Somebody who overheard the code, or a friend who was told it, asks with a
/// key of their own. The home, which is honest, tells the two apart as little
/// as anybody; the friends' apps do by the code alone.
#[tokio::test]
async fn whoever_was_told_the_code_is_not_given_the_account_for_it() {
    let mut case = case(4).await;
    let asked = now();
    let (code, real) =
        helpers::new_code(&case.address, &case.request(), &case.asks.2, asked as i64);
    let (_, theirs) = helpers::request_key();
    // Before the real one, and with an id that comes before it.
    let token = (0..=u8::MAX)
        .map(|n| [n; 32])
        .find(|token| helpers::request_id(token) < case.request())
        .unwrap();
    let own = std::mem::replace(&mut case.asks.2, theirs);
    assert_eq!(case.asks_as("owner", token, asked).await.status, 200);
    case.asks.2 = own;
    let device = case.asks.0;
    assert_eq!(case.asks_as("owner", device, asked).await.status, 200);

    for friend in &case.friends[..3] {
        let found = case.looks("owner", friend).await;
        let shown = found["found"]["requests"].as_array().unwrap().clone();
        assert_eq!(shown.len(), 2);
        let of = |v: &Value| -> [u8; 32] {
            B64.decode(v.as_str().unwrap()).unwrap().try_into().unwrap()
        };
        let fits: Vec<_> = shown
            .iter()
            .filter_map(|r| {
                let (id, key) = (of(&r["id"]), of(&r["key"]));
                let at = r["asked"].as_i64().unwrap();
                Some((id, key, helpers::tie(&code, &case.address, &id, &key, at)?))
            })
            .collect();
        assert_eq!(fits, [(case.request(), own, real.clone())]);
    }
}

/// Though nobody asks for the account.
#[tokio::test]
async fn a_request_nobody_answered_goes_after_two_days() {
    let case = case(4).await;
    let left = async || -> i64 {
        moose_server::helpers::expire(&case.server.pool)
            .await
            .unwrap();
        sqlx::query_scalar("SELECT count(*) FROM helper_requests")
            .fetch_one(&case.server.pool)
            .await
            .unwrap()
    };
    case.asks().await;
    case.later("47 hours").await;
    assert_eq!(left().await, 1);
    case.later("2 hours").await;
    assert_eq!(left().await, 0);
}

/// The friends' apps check it against the code (`helpers::tie`), and one
/// that says it is yet to be made could be put again once it was stopped.
#[tokio::test]
async fn the_time_a_request_says_is_kept_as_it_is_or_not_at_all() {
    let case = case(4).await;
    case.later("1 minute").await;
    let now = now();
    for (nth, asked) in [now - 5, now + 30, now + 300].into_iter().enumerate() {
        case.asks_as("owner", [70 + nth as u8; 32], asked).await;
    }
    let found = case.looks("owner", &case.friends[0]).await["found"].clone();
    let mut kept: Vec<u64> = found["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["asked"].as_u64().unwrap())
        .collect();
    kept.sort();
    assert_eq!(kept, [now - 5, now + 30]);
}

#[tokio::test]
async fn a_change_of_keys_address_or_recovery_key_ends_the_set() {
    // Changed keys.
    let case = case(3).await;
    case.asks().await;
    assert_eq!(case.says(0, "yes").await, 200);
    let renewed = Person {
        identity: SigningKey::generate(),
        device: SigningKey::generate(),
        recovery: RecoveryKey::parse(&case.owner.recovery.to_display()).unwrap(),
    };
    let address = case.address.to_string();
    let change = key_change(
        &case.owner,
        &renewed,
        &address,
        &case.owner.recovery,
        Some("new"),
    );
    let changed = rotate(&case.http, &case.token, &change).await.0;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    assert_eq!(case.held().await["set"], Value::Null);
    assert_eq!(case.asks().await["ended"], true);
    assert_eq!(case.notices(&case.token).await, Vec::<String>::new());

    // Another recovery key, and another home; a new device changes nothing.
    for (what, ends) in [("device", false), ("recovery key", true), ("address", true)] {
        let case = self::case(3).await;
        let owner = &case.owner;
        let stored = signed_document(&case.http, "owner").await;
        let device = SigningKey::generate().public();
        let next = match what {
            "device" => document_listing(owner, &address, 2, &[device], &owner.recovery),
            "address" => {
                document_listing(owner, "owner@elsewhere.example", 2, &[], &owner.recovery)
            }
            _ => {
                let new = RecoveryKey::generate();
                let (own, old) = (&owner.identity, &owner.recovery);
                moose_core::identity::change_recovery(own, &stored, old, &new, now()).unwrap()
            }
        };
        assert_eq!(prove(&case.http, &case.token, &owner.device).await, 204);
        signin::move_let(&case.server, "owner", &owner.device, "elsewhere.example").await;
        let put = put_identity(&case.http, &case.token, &next).await;
        assert_eq!(put.status, 204, "{what}: {:?}", put.body);
        assert_eq!(case.held().await["set"].is_null(), ends, "{what}");
    }
}

impl Case {
    /// Replaces the recovery key, which ends the set.
    async fn replaces_the_recovery_key(&mut self) {
        let owner = &self.owner;
        let stored = signed_document(&self.http, "owner").await;
        let new = RecoveryKey::generate();
        let (own, old) = (&owner.identity, &owner.recovery);
        let next = moose_core::identity::change_recovery(own, &stored, old, &new, now()).unwrap();
        assert_eq!(prove(&self.http, &self.token, &owner.device).await, 204);
        let put = put_identity(&self.http, &self.token, &next).await;
        assert_eq!(put.status, 204, "{:?}", put.body);
        self.owner.recovery = new;
    }

    async fn changes_the_keys(&mut self) {
        let old = &self.owner;
        let renewed = Person {
            identity: SigningKey::generate(),
            device: SigningKey::generate(),
            recovery: RecoveryKey::parse(&old.recovery.to_display()).unwrap(),
        };
        let address = self.address.to_string();
        let change = key_change(old, &renewed, &address, &old.recovery, Some("pw"));
        let changed = rotate(&self.http, &self.token, &change).await.0;
        assert_eq!(changed.status, 204, "{:?}", changed.body);
        self.owner = renewed;
    }

    /// The same friends, in a new set.
    async fn chooses_again(&mut self) {
        let keys: Vec<PublicKey> = self.friends.iter().map(SigningKey::public).collect();
        let owner = &self.owner;
        self.set = HelperSet::make(&owner.identity, &self.address, &keys, &owner.recovery).unwrap();
        assert_eq!(self.puts(&self.owner.recovery).await, 204);
    }
}

/// One set's request, given or not, is nothing to the next, though the
/// friends are the same.
#[tokio::test]
async fn a_request_is_nothing_to_friends_chosen_after_it() {
    let mut case = case(4).await;
    let began = now();
    case.later("1 minute").await;
    case.has_all_passed_on().await;
    assert_ne!(case.asks().await["given"], Value::Null);
    for slot in 0..3 {
        assert_eq!(case.says(slot, "no").await, 204);
    }
    // Nor one that nobody had said yes to.
    let first = case.asks.0;
    case.asks.0 = [6; 32];
    case.asks().await;
    case.replaces_the_recovery_key().await;
    case.later("2 minutes").await;
    case.chooses_again().await;
    for token in [first, [6; 32]] {
        case.asks.0 = token;
        case.asks_as("owner", token, began - 60).await;
        assert!(case.open().await.is_empty());
        assert_eq!(case.says(0, "yes").await, 404);
    }
    // One made now is one like any other.
    assert_eq!(case.asks().await["ended"], false);
    assert_eq!(case.says(0, "yes").await, 200);
    assert_eq!(case.passes(0).await, 403);
    assert_eq!(case.notices(&case.token).await, ["friends"]);
    assert_ne!(case.held().await["gives_at"], Value::Null);
}

/// Whoever isn't a friend, and has no yes, is answered though all of the
/// account is held by somebody: nothing about it is waited for.
#[tokio::test]
async fn no_stranger_is_answered_later_for_what_an_account_is_busy_with() {
    let case = case(3).await;
    case.asks().await;
    let mut held = case.server.pool.begin().await.unwrap();
    for sql in [
        "SELECT 1 FROM home_accounts FOR UPDATE",
        "SELECT 1 FROM helper_sets FOR UPDATE",
        "SELECT 1 FROM helper_slots FOR UPDATE",
        "SELECT 1 FROM helper_requests FOR UPDATE",
    ] {
        sqlx::query(sql).execute(&mut *held).await.unwrap();
    }
    let within = std::time::Duration::from_millis(900);
    for token in [case.asks.0, [9; 32]] {
        let body = json!({
            "name": "owner", "token": B64.encode(token), "key": B64.encode(case.asks.2),
            "asked": now(),
        });
        let asked = case.http.post("/v1/helpers/ask", body);
        let reply = tokio::time::timeout(within, asked).await.expect("ask");
        assert_eq!(reply.status, 200);
    }
    let stranger = SigningKey::generate();
    let looked = tokio::time::timeout(within, case.looks("owner", &stranger));
    assert_eq!(looked.await.expect("look")["found"], Value::Null);
    for what in ["yes", "no", "share", "pass"] {
        let body = json!({
            "name": "owner", "request": B64.encode(case.request()), "answer": B64.encode([3; 32]),
            "sealed": B64.encode([0; helpers::PASSED_BYTES]),
        });
        let path = format!("/v1/helpers/{what}");
        let said = tokio::time::timeout(within, case.http.post(&path, body)).await;
        assert_eq!(said.expect(what).status, 404);
    }
    held.rollback().await.unwrap();
}

/// 55 at once, five times for each name in turn: what is done for an account
/// with friends doesn't show in how long the others wait.
#[tokio::test]
async fn a_crowd_of_requests_is_answered_as_soon_for_any_name() {
    // Without the step that would hide it.
    let case = case_answering_after(5, 1).await;
    let mut took: [Vec<f64>; 2] = [vec![], vec![]];
    // The first two warm it up. Each name comes first as often.
    for round in 0..2 + 4 * 5 {
        let who = [0, 1, 1, 0][round % 4];
        let name = ["owner", "nobody"][who];
        let asks = (0..55u8).map(|n| {
            let mut token = [round as u8; 32];
            token[0] = n;
            let body = json!({
                "name": name,
                "token": B64.encode(token),
                "key": B64.encode(case.asks.2),
                "asked": now(),
            });
            let request = case
                .http
                .client
                .post(format!("{}/v1/helpers/ask", case.http.base))
                .header("x-forwarded-for", format!("10.{round}.{n}.1"))
                .json(&body);
            async move {
                let began = std::time::Instant::now();
                assert_eq!(request.send().await.unwrap().status(), 200);
                began.elapsed().as_secs_f64() * 1000.0
            }
        });
        let all = futures_util::future::join_all(asks).await;
        if round > 1 {
            took[who].extend(all);
        }
        case.looked_at().await;
    }
    let [with, without] = took.map(|mut all| {
        all.sort_by(f64::total_cmp);
        [all[all.len() / 2], all[all.len() * 9 / 10]]
    });
    println!("median and 90 % in ms: with friends {with:.1?}, nobody {without:.1?}");
    // Far less than it took to do the work before the answer.
    assert!(with[0] < 2.0 * without[0] + 5.0, "{with:?} {without:?}");
}

/// Numbers that look random, the same each time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) % most
    }
}

const DAY: f64 = 24.0 * 3600.0;

/// So many steps come to all that a walk is for, whatever its seed.
const WHOLE_WALK: u64 = 10_000;

/// What the walk below knows without the home's word for it, in seconds since
/// it began.
#[derive(Default)]
struct Walk {
    /// Let go by, beside what went by itself.
    shifted: f64,
    /// When everything asked before was last over.
    over: f64,
    /// Since when each request waits with every device told of it.
    told: std::collections::HashMap<Vec<u8>, f64>,
    states: std::collections::HashMap<Vec<u8>, String>,
    /// How often each step was seen, so that the walk shows what it covers.
    seen: std::collections::BTreeMap<(String, String), u32>,
    /// How often every friend took back their yes to one that was given.
    taken_back: u32,
    /// How many devices had what gives them the account.
    had: u32,
    suspended: u32,
}

/// Everything that anybody can do, in any order: a new device never has the
/// recovery key without 7 days in which each device was told that it asked,
/// nor of friends or keys chosen after it asked. `MOOSE_WALK="<seed> <steps>"`
/// walks another way or further.
#[tokio::test]
async fn in_no_order_of_steps_is_an_account_given_untold_or_to_an_older_request() {
    let mut said = std::env::var("MOOSE_WALK").unwrap_or_default();
    if said.is_empty() {
        said = "2026 300".into();
    }
    let mut said = said.split(' ').map(|n| n.parse::<u64>().unwrap());
    let (seed, steps) = (said.next().unwrap(), said.next().unwrap());
    let mut dice = Dice(seed);
    let mut case = case_answering_after(4, 1).await;
    let mut phone = token_of(&password_login(&case.http, "owner", "pw").await);
    let mut walk = Walk::default();
    let began = std::time::Instant::now();
    // Each device's secret, and when it began to ask. The third one lies: it
    // says each time that it only began.
    let mut devices: Vec<([u8; 32], f64)> = vec![([1; 32], 0.0), ([2; 32], 0.0), ([3; 32], 0.0)];
    let mut yes = [0usize; 4];
    // Whom most friends take for the person, for a while.
    let mut liked = 0;
    for nth in 0..steps {
        // From another place each time, so that nothing is refused for being
        // too much.
        let place = (nth / 250 + 1, nth % 250);
        case.http.forwarded_for = Some(format!("10.{}.{}.1", place.0, place.1));
        let by = [3, 60, 3600, 8 * 3600, 20 * 3600, 30 * 3600][dice.below(6) as usize];
        case.later(&format!("{by} seconds")).await;
        walk.shifted += by as f64;
        let clock = walk.shifted + began.elapsed().as_secs_f64();
        let gone: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM helper_sets WHERE drops_at <= now())
                 OR EXISTS (SELECT 1 FROM helper_slots WHERE drops_at <= now())",
        )
        .fetch_one(&case.server.pool)
        .await
        .unwrap();
        if gone {
            walk.over = clock;
        }

        if nth % 100 == 0 {
            liked = dice.below(3) as usize;
            // So that one that hangs is told from one that is slow.
            println!("step {nth} after {:.0?}", began.elapsed());
        }
        let which = match dice.below(5) {
            0 => dice.below(3) as usize,
            _ => liked,
        };
        let slot = dice.below(4) as usize;
        case.asks.0 = devices[which].0;
        let mut ends = false;
        // For a while now and then a device only asks, so that a yes comes
        // long after that.
        let quiet = (nth / 100) % 3 == 1 && nth % 100 < 45;
        let what = match dice.below(1000) {
            260.. if quiet => 0,
            what => what,
        };
        match what {
            0..260 => {
                let ago = if which == 2 {
                    0.0
                } else {
                    clock - devices[which].1
                };
                let asked = now() as i64 - ago as i64;
                let reply = case.asks_as("owner", devices[which].0, asked).await;
                assert_eq!(reply.status, 200, "{:?}", reply.body);
                let given = &reply.body["given"];
                if !given.is_null() {
                    walk.had += 1;
                    assert_eq!(given["set"], B64.encode(case.set.id), "step {nth}");
                    assert!(clock - walk.over >= 7.0 * DAY - 2.0, "step {nth}");
                    for token in [&case.token, &phone] {
                        let told = case.notices(token).await;
                        assert!(told.contains(&"friends-given".into()), "step {nth}");
                    }
                }
                if reply.body["ended"] == true {
                    devices[which] = (moose_server::random_bytes(), clock);
                }
            }
            260..268 => devices[which] = (moose_server::random_bytes(), clock),
            268..600 => {
                let status = case.says(slot, "yes").await;
                assert!([200, 403, 404].contains(&status), "step {nth}: {status}");
                if status == 200 {
                    yes[slot] = which;
                }
            }
            600..620 => assert!(case.says(slot, "no").await < 500),
            620..900 => {
                case.asks.0 = devices[yes[slot]].0;
                let status = case.passes(slot).await;
                assert!([204, 403, 404].contains(&status), "step {nth}: {status}");
            }
            900..915 => {
                let found = case.looks("owner", &case.friends[slot]).await["found"].clone();
                for request in found["requests"].as_array().into_iter().flatten() {
                    let ago = now() as f64 - request["asked"].as_f64().unwrap();
                    assert!(clock - ago >= walk.over - 2.0, "step {nth}: {ago}");
                }
            }
            // They all learn that it isn't the person.
            915..925 => {
                let given = walk.states.values().any(|state| state == "given");
                for slot in 0..4 {
                    case.asks.0 = devices[yes[slot]].0;
                    let status = case.says(slot, "no").await;
                    assert!([204, 404].contains(&status), "step {nth}: {status}");
                }
                walk.taken_back += u32::from(given);
            }
            925..929 => {
                let stop = "/v1/account/helpers/stop";
                assert_eq!(case.http.post_as(stop, &phone).await.status, 204);
                ends = true;
            }
            929..934 => {
                let all = dice.below(2) == 0;
                let slot = (!all).then_some(slot as u8);
                let status = case.drops(slot, None).await;
                assert!([204, 404].contains(&status), "step {nth}: {status}");
            }
            934..937 => {
                let recovery = &case.owner.recovery;
                let before = case.held().await["slots"].clone();
                let status = case.drops(Some(slot as u8), Some(recovery)).await;
                assert!([204, 404].contains(&status), "step {nth}: {status}");
                ends = case.held().await["slots"] != before;
            }
            937..957 => {
                let undo = "/v1/account/helpers/undo";
                assert_eq!(case.http.post_as(undo, &case.token).await.status, 204);
            }
            957..960 => {
                case.replaces_the_recovery_key().await;
                ends = true;
            }
            960..962 => {
                case.changes_the_keys().await;
                // It signed the phone out.
                phone = token_of(&password_login(&case.http, "owner", "pw").await);
                ends = true;
            }
            962..966 => {
                let signed_in = match dice.below(2) {
                    0 => password_login(&case.http, "owner", "pw").await,
                    _ => recovery_login(&case.http, "owner", &case.owner.recovery).await,
                };
                assert_eq!(signed_in.status, 200, "{:?}", signed_in.body);
                ends = true;
            }
            966..969 => {
                case.chooses_again().await;
                ends = true;
            }
            // Whatever they all try meanwhile, over hours or weeks.
            969..975 => {
                let pool = case.server.pool.clone();
                operator::suspend(&pool, "owner").await.unwrap();
                for _ in 0..dice.below(12) {
                    let by = [60, 20 * 3600, 8 * 24 * 3600][dice.below(3) as usize];
                    case.later(&format!("{by} seconds")).await;
                    walk.shifted += by as f64;
                    let which = dice.below(3) as usize;
                    case.asks.0 = devices[which].0;
                    let slot = dice.below(4) as usize;
                    match dice.below(4) {
                        0 => assert_eq!(case.says(slot, "yes").await, 404, "step {nth}"),
                        1 => assert_eq!(case.passes(slot).await, 404, "step {nth}"),
                        2 => assert_eq!(case.asks().await["given"], Value::Null, "step {nth}"),
                        _ => moose_server::helpers::expire(&pool).await.unwrap(),
                    }
                }
                operator::resume(&pool, "owner").await.unwrap();
                walk.suspended += 1;
                let own = Some(B64.encode(case.owner.device.public().to_vec()));
                let again = password_login_naming(&case.http, "owner", "pw", own).await;
                case.token = token_of(&again);
                phone = token_of(&password_login(&case.http, "owner", "pw").await);
                ends = true;
            }
            _ => moose_server::helpers::expire(&case.server.pool)
                .await
                .unwrap(),
        }
        // Without friends there is little to see.
        if case.held().await["set"].is_null() && dice.below(4) == 0 {
            case.chooses_again().await;
            ends = true;
        }
        let clock = walk.shifted + began.elapsed().as_secs_f64();
        if ends {
            walk.over = clock;
        }

        let mut told = true;
        for token in [&case.token, &phone] {
            told &= case.notices(token).await.contains(&"friends".into());
        }
        let rows: Vec<(Vec<u8>, String)> = sqlx::query_as("SELECT id, state FROM helper_requests")
            .fetch_all(&case.server.pool)
            .await
            .unwrap();
        let mut states = std::collections::HashMap::new();
        for (id, state) in rows {
            let before = walk.states.remove(&id).unwrap_or_else(|| "none".into());
            if before != state {
                let step = (before.as_str(), state.as_str());
                let allowed = [
                    ("none", "asked"),
                    ("asked", "waiting"),
                    ("waiting", "asked"),
                    ("waiting", "given"),
                    ("waiting", "ended"),
                    ("given", "ended"),
                ];
                assert!(allowed.contains(&step), "step {nth} ({what}): {step:?}");
                *walk.seen.entry((before, state.clone())).or_default() += 1;
            }
            match state.as_str() {
                "waiting" => {
                    assert!(told, "step {nth} ({what}): waits untold");
                    walk.told.entry(id.clone()).or_insert(clock);
                }
                "given" => {
                    let since = walk.told.get(&id).copied();
                    let waited = clock - since.expect("given without a wait");
                    assert!(waited >= 7.0 * DAY - 2.0, "step {nth}: {waited} s");
                }
                _ => drop(walk.told.remove(&id)),
            }
            states.insert(id, state);
        }
        walk.told.retain(|id, _| states.contains_key(id));
        walk.states = states;
    }
    println!(
        "seed {seed}, {steps} steps in {:.0?}: {:?}, {} answers gave the account, {} taken back after",
        began.elapsed(),
        walk.seen,
        walk.had,
        walk.taken_back
    );
    if steps < WHOLE_WALK {
        return;
    }
    // It walked where it matters.
    for (from, to) in [
        ("waiting", "given"),
        ("waiting", "asked"),
        ("given", "ended"),
    ] {
        let seen = walk.seen.get(&(from.into(), to.into())).copied();
        assert!(seen.unwrap_or_default() >= 5, "{from} to {to}: {seen:?}");
    }
    assert!(
        walk.had >= 5 && walk.taken_back >= 1 && walk.suspended >= 5,
        "{} {} {}",
        walk.had,
        walk.taken_back,
        walk.suspended
    );
}

/// Gone back to, 0.15.2 changes keys, signs in and deletes notices without
/// knowing of friends. Each statement is as 0.15.2 writes it.
#[tokio::test]
async fn what_the_version_before_did_counts_for_friends() {
    let given = "friends-given";
    // Whether friends still can give the account back, whether what they were
    // asked for goes on, and what the devices are told.
    for (done, set, goes_on, told) in [
        (vec![], true, true, vec![given]),
        (
            vec!["UPDATE identities SET recovery_key = sha256('new')"],
            false,
            false,
            vec![],
        ),
        // Friends were dropped before.
        (
            vec![
                "UPDATE helper_requests SET state = 'ended'",
                "DELETE FROM helper_sets",
                "UPDATE identities SET recovery_key = sha256('new')",
            ],
            false,
            false,
            vec![],
        ),
        // As `moosed accounts suspend` does.
        (
            vec!["UPDATE home_accounts SET suspended_at = now()"],
            true,
            false,
            vec![given],
        ),
        (
            vec!["UPDATE identities SET address = 'owner@elsewhere.example'"],
            false,
            false,
            vec![given],
        ),
        (
            vec![
                "INSERT INTO account_sessions (token_hash, name, expires_at, device_key)
                 VALUES (sha256('t'), 'owner', now() + interval '30 days', NULL)",
            ],
            true,
            false,
            vec![given],
        ),
        (
            vec!["DELETE FROM account_notices WHERE name = 'owner'"],
            true,
            true,
            vec![given],
        ),
    ] {
        let mut case = case(3).await;
        case.has_all_passed_on().await;
        let earlier = "UPDATE account_sessions SET signed_in_at = signed_in_at - interval '7 days'";
        for sql in [earlier].iter().chain(&done) {
            sqlx::query(*sql).execute(&case.server.pool).await.unwrap();
        }
        // The second start finds nothing left to do.
        for _ in 0..2 {
            case.server = case.server.restart_with(|_| {}).await;
        }
        // Read from the tables, as one that is suspended is told nothing.
        let found: (bool, bool, Vec<String>) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM helper_sets),
                    EXISTS (SELECT 1 FROM helper_requests WHERE state <> 'ended'),
                    ARRAY(SELECT kind FROM account_notices
                          WHERE kind LIKE 'friends%' AND kind <> 'friends-changed')",
        )
        .fetch_one(&case.server.pool)
        .await
        .unwrap();
        let told = told.into_iter().map(String::from).collect();
        assert_eq!(found, (set, goes_on, told), "{done:?}");
    }
}
