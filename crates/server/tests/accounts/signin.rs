//! What a sign-in alone can't have done: linking, renewing and a move.

use super::*;
use moose_core::account::{DeviceOrder, RecoveryOrder};
use moose_core::address::Host;

fn here() -> Host {
    Host::parse(DOMAIN).unwrap()
}

/// `order` signed by `device` over a fresh challenge, as a request carries it.
pub async fn ordered(http: &Http, device: &SigningKey, order: DeviceOrder<'_>) -> Value {
    let given = http.post("/v1/account/challenge", json!({})).await;
    assert_eq!(given.status, 200, "{:?}", given.body);
    let challenge = B64
        .decode(given.body["challenge"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let signature = order.sign(device, &here(), &challenge);
    json!({ "ceremony": given.body["ceremony"], "signature": B64.encode(signature) })
}

fn with(mut body: Value, more: Value) -> Value {
    body.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    body
}

fn key(device: &SigningKey) -> String {
    B64.encode(device.public().to_vec())
}

/// `device`, signed in as `token`, links the one with the key `new`.
pub async fn links(http: &Http, token: &str, device: &SigningKey, new: &PublicKey) -> HttpReply {
    let order = ordered(http, device, DeviceOrder::Link(new)).await;
    let body = with(json!({ "device_key": B64.encode(new.to_vec()) }), order);
    http.post_json_as("/v1/account/sessions", token, body).await
}

pub async fn renew(http: &Http, device: &SigningKey) -> HttpReply {
    let order = ordered(http, device, DeviceOrder::Renew).await;
    let body = with(json!({ "device_key": key(device) }), order);
    http.post("/v1/account/session/renew", body).await
}

/// The current password, as a request shows it.
pub async fn password_shown(http: &Http, name: &str, password: &str) -> Value {
    let (started, state) = password_login_begun(http, name, password).await;
    let response = B64
        .decode(started.body["response"].as_str().unwrap())
        .unwrap();
    let finished = state.finish(
        &mut rand_core::OsRng,
        password.as_bytes(),
        CredentialResponse::<Suite>::deserialize(&response).unwrap(),
        ClientLoginFinishParameters::default(),
    );
    let finalization = match finished {
        Ok(finished) => finished.message.serialize().to_vec(),
        Err(_) => other_finalization(),
    };
    let ceremony = &started.body["ceremony"];
    json!({ "password": { "ceremony": ceremony, "finalization": B64.encode(finalization) } })
}

/// Has the account of `token` allowed to move to `to`, by its password.
pub async fn allow_move(http: &Http, token: &str, name: &str, password: &str, to: &str) -> u16 {
    let proof = password_shown(http, name, password).await;
    let body = json!({ "to": to, "proof": proof });
    let reply = http
        .post_json_as("/v1/account/move/allow", token, body)
        .await;
    reply.status
}

/// As if the person of `name` had shown a way in for a move to `to` on
/// `device`.
pub async fn move_let(server: &TestServer, name: &str, device: &SigningKey, to: &str) {
    sqlx::query(
        "INSERT INTO moves_allowed (name, device_key, host, until)
         VALUES ($1, $2, $3, now() + interval '1 day')
         ON CONFLICT (name) DO UPDATE SET device_key = $2, host = $3",
    )
    .bind(name)
    .bind(device.public().to_vec())
    .bind(to)
    .execute(&server.pool)
    .await
    .unwrap();
}

/// A server with the account "owner", whose password is "pw", on a laptop
/// and a phone, both on it for 40 days.
struct Settled {
    server: TestServer,
    http: Http,
    owner: Person,
    phone_key: SigningKey,
    laptop: String,
    phone: String,
}

impl Settled {
    async fn new() -> Self {
        let server = server().await;
        let http = Http::new(&server);
        let owner = Person::new();
        let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
        let laptop = token_of(&made);
        assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
        let phone_key = SigningKey::generate();
        let phone = sign_in(&http, &phone_key).await;
        let own = Self {
            server,
            http,
            owner,
            phone_key,
            laptop,
            phone,
        };
        own.put(&own.phone, &own.listing(2, &[&own.phone_key]))
            .await;
        own.sql("UPDATE home_accounts SET created_at = now() - interval '40 days'")
            .await;
        own.sql(
            "UPDATE listed_devices SET listed_at = GREATEST(listed_at, now() - interval '40 days')",
        )
        .await;
        own.sql("UPDATE listed_devices SET listed_at = now() - interval '40 days' WHERE isfinite(listed_at)")
            .await;
        own
    }

    fn listing(&self, version: u64, more: &[&SigningKey]) -> pb::Signed {
        let more: Vec<_> = more.iter().map(|d| d.public()).collect();
        let address = format!("owner@{DOMAIN}");
        document_listing(&self.owner, &address, version, &more, &self.owner.recovery)
    }

    async fn put(&self, token: &str, document: &pb::Signed) {
        let reply = put_identity(&self.http, token, document).await;
        assert_eq!(reply.status, 204, "{:?}", reply.body);
    }

    async fn sql(&self, query: &'static str) {
        sqlx::query(query).execute(&self.server.pool).await.unwrap();
    }

    async fn read<T>(&self, query: &'static str) -> T
    where
        T: Send + Unpin + sqlx::Type<sqlx::Postgres> + for<'r> sqlx::Decode<'r, sqlx::Postgres>,
    {
        sqlx::query_scalar(query)
            .fetch_one(&self.server.pool)
            .await
            .unwrap()
    }

    async fn me(&self, token: &str) -> u16 {
        self.http.get_as("/v1/account/me", token).await.status
    }
}

async fn sign_in(http: &Http, device: &SigningKey) -> String {
    let made = password_login_naming(http, "owner", "pw", Some(key(device))).await;
    let token = token_of(&made);
    assert_eq!(prove(http, &token, device).await, 204);
    token
}

/// The deciding test of "sign-ins end when they should": whatever a sign-in
/// asks for by itself, it gets none that lasts longer.
#[tokio::test]
async fn a_sign_in_alone_makes_no_other_and_lasts_no_longer() {
    let a = Settled::new().await;
    let http = &a.http;
    let theirs = SigningKey::generate();
    let ends = "SELECT string_agg(expires_at::text, ' ' ORDER BY id) FROM account_sessions";
    a.sql("UPDATE account_sessions SET expires_at = now() + interval '1 day', used_at = now() - interval '3 days'")
        .await;
    let before: String = a.read(ends).await;
    assert_eq!(a.me(&a.phone).await, 200);

    let bare = json!({ "device_key": key(&theirs) });
    let refused = http
        .post_json_as("/v1/account/sessions", &a.phone, bare)
        .await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    // Signed by whoever asks to be linked, or for another device.
    let refused = links(http, &a.phone, &theirs, &theirs.public()).await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    let other = SigningKey::generate();
    let order = ordered(http, &a.phone_key, DeviceOrder::Link(&other.public())).await;
    let body = with(json!({ "device_key": key(&theirs) }), order);
    let refused = http
        .post_json_as("/v1/account/sessions", &a.phone, body)
        .await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    // Named another device, listed as the identity key can have it.
    a.put(&a.phone, &a.listing(3, &[&a.phone_key, &theirs]))
        .await;
    let named = json!({ "device_key": key(&theirs) });
    let refused = http
        .put_as("/v1/account/session", &a.phone, named.clone())
        .await;
    assert_eq!(refused.status, 400, "{:?}", refused.body);
    assert_eq!(renew(http, &theirs).await.status, 401);
    let order = ordered(http, &theirs, DeviceOrder::Renew).await;
    let body = with(json!({ "device_key": key(&a.phone_key) }), order);
    let refused = http.post("/v1/account/session/renew", body).await;
    assert_eq!(refused.status, 401, "{:?}", refused.body);
    assert_eq!(a.read::<String>(ends).await, before);
    assert_eq!(
        a.read::<i64>("SELECT count(*) FROM account_sessions").await,
        2
    );

    // An answer is spent, whatever came of it.
    let order = ordered(http, &a.phone_key, DeviceOrder::Renew).await;
    let body = with(json!({ "device_key": key(&a.phone_key) }), order);
    let renewed = http.post("/v1/account/session/renew", body.clone()).await;
    assert_eq!(renewed.status, 200, "{:?}", renewed.body);
    let again = http.post("/v1/account/session/renew", body).await;
    assert_eq!(again.status, 400, "{:?}", again.body);

    // The phone itself links one.
    let phone = token_of(&renewed);
    let new = SigningKey::generate();
    let linked = links(http, &phone, &a.phone_key, &new.public()).await;
    assert_eq!(linked.status, 200, "{:?}", linked.body);
    let by: Vec<u8> = a
        .read("SELECT linked_by FROM account_sessions WHERE linked_by IS NOT NULL")
        .await;
    assert_eq!(by, a.phone_key.public().to_vec());
}

#[tokio::test]
async fn a_device_in_use_stays_signed_in_and_a_copied_sign_in_ends() {
    let a = Settled::new().await;
    let http = &a.http;
    let row =
        "SELECT id FROM account_sessions WHERE token_hash = (SELECT session FROM push_tokens)";
    sqlx::query(
        "INSERT INTO push_tokens (id, hash, session, created_at)
         VALUES ('\\x0000000000000001', $1, $1, now())",
    )
    .bind(session_of(&a.phone))
    .execute(&a.server.pool)
    .await
    .unwrap();
    let id: i64 = a.read(row).await;
    let told = async |token: &str| notices(http, token, "sign-in").await.len();
    let laptops = told(&a.laptop).await;
    // Two hundred days, a renewal every twenty.
    let mut phone = a.phone.clone();
    for _ in 0..10 {
        a.sql(
            "UPDATE account_sessions SET created_at = created_at - interval '20 days',
                 expires_at = expires_at - interval '20 days', used_at = used_at - interval '20 days'
             WHERE proved_device <> (SELECT device_key FROM account_sessions ORDER BY id LIMIT 1)",
        )
        .await;
        assert_eq!(a.me(&phone).await, 200);
        let next = renew(http, &a.phone_key).await;
        assert_eq!(next.status, 200, "{:?}", next.body);
        assert_eq!(
            a.me(&phone).await,
            401,
            "the copy ends as the device renews"
        );
        phone = token_of(&next);
    }
    assert_eq!(a.me(&phone).await, 200);
    assert_eq!(a.read::<i64>(row).await, id, "its pushes go on");
    assert_eq!(told(&phone).await, 0, "nor is it told of itself");
    assert_eq!(told(&a.laptop).await, laptops);

    // A copy of one whose device stays away ends after 30 days, in daily use.
    a.sql("UPDATE account_sessions SET expires_at = expires_at - interval '30 days'")
        .await;
    assert_eq!(a.me(&phone).await, 401);
    moose_server::account::expire(&a.server.pool).await.unwrap();
    // The device comes back within 180 days.
    a.sql("UPDATE account_sessions SET used_at = now() - interval '179 days'")
        .await;
    assert_eq!(renew(http, &a.phone_key).await.status, 200);
    a.sql("UPDATE account_sessions SET used_at = now() - interval '181 days', expires_at = now() - interval '1 day'")
        .await;
    assert_eq!(renew(http, &a.phone_key).await.status, 401);
    moose_server::account::expire(&a.server.pool).await.unwrap();
    assert_eq!(
        a.read::<i64>("SELECT count(*) FROM account_sessions").await,
        0
    );
}

fn session_of(token: &str) -> Vec<u8> {
    use sha2::Digest;
    sha2::Sha256::digest(B64.decode(token).unwrap()).to_vec()
}

/// A copied token ends itself, and nothing else of its device.
#[tokio::test]
async fn a_token_alone_signs_only_itself_out() {
    let a = Settled::new().await;
    let http = &a.http;
    let path = "/v1/account/sign-out";
    let theirs = SigningKey::generate();
    let forged = ordered(http, &theirs, DeviceOrder::SignOut).await;
    let refused = http.post_json_as(path, &a.phone, forged).await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    assert_eq!(a.me(&a.phone).await, 200);

    assert_eq!(http.post_as(path, &a.phone).await.status, 204);
    assert_eq!(a.me(&a.phone).await, 401);
    let back = renew(http, &a.phone_key).await;
    assert_eq!(back.status, 200, "{:?}", back.body);
    assert_eq!(a.me(&token_of(&back)).await, 200);
}

/// The identity key alone, which a removed device still holds, signs nobody
/// out here.
#[tokio::test]
async fn a_document_from_a_device_not_signed_in_ends_no_sign_in() {
    let a = Settled::new().await;
    a.sql("DELETE FROM account_sessions WHERE id = (SELECT min(id) FROM account_sessions)")
        .await;
    let (_, ready) = Client::login_with(&a.server, &a.owner, a.listing(3, &[])).await;
    ready.unwrap();
    assert_eq!(a.me(&a.phone).await, 200);
    assert_eq!(renew(&a.http, &a.phone_key).await.status, 401);
    // Listed again, it goes on.
    a.put(&a.phone, &a.listing(4, &[&a.phone_key])).await;
    assert_eq!(renew(&a.http, &a.phone_key).await.status, 200);
}

/// Each way a device goes ends all its sign-ins.
#[tokio::test]
async fn a_device_taken_off_by_any_route_does_not_come_back() {
    for route in ["renewal", "gateway", "sign out", "suspended"] {
        let a = Settled::new().await;
        let http = &a.http;
        // Two of the phone's.
        sqlx::query(
            "INSERT INTO account_sessions (token_hash, name, expires_at, device_key, proved_device)
             VALUES ('\\x01', 'owner', now() + interval '9 days', $1, $1)",
        )
        .bind(a.phone_key.public().to_vec())
        .execute(&a.server.pool)
        .await
        .unwrap();
        match route {
            "renewal" => {
                let off = [a.phone_key.public()];
                let by = By::Password("owner", "pw");
                let reply = taking_off(http, &a.laptop, &a.owner, &off, by).await;
                assert_eq!(reply.status, 204, "{:?}", reply.body);
            }
            "gateway" => {
                let (_, ready) = Client::login_with(&a.server, &a.owner, a.listing(3, &[])).await;
                ready.unwrap();
            }
            "sign out" => {
                let order = ordered(http, &a.phone_key, DeviceOrder::SignOut).await;
                let path = "/v1/account/sign-out";
                let reply = http.post_json_as(path, &a.phone, order).await;
                assert_eq!(reply.status, 204);
            }
            _ => {
                use moose_server::operator;
                operator::suspend(&a.server.pool, "owner").await.unwrap();
                operator::resume(&a.server.pool, "owner").await.unwrap();
            }
        }
        assert_eq!(renew(http, &a.phone_key).await.status, 401, "{route}");
        assert_eq!(a.me(&a.phone).await, 401, "{route}");
        let left: i64 = a
            .read("SELECT count(*) FROM account_sessions WHERE token_hash = '\\x01'")
            .await;
        assert_eq!(left, 0, "{route}");
    }
}

/// A sign-in of a listed device that showed its key ends only as the device
/// is taken off, and any other at once.
#[tokio::test]
async fn only_a_sign_in_that_showed_no_key_ends_by_itself() {
    let a = Settled::new().await;
    let id: i64 = a.read("SELECT min(id) FROM account_sessions").await;
    let path = format!("/v1/account/sessions/{id}");
    assert_eq!(a.http.delete_as(&path, &a.phone).await.status, 403);
    a.sql("UPDATE account_sessions SET proved_device = NULL WHERE id = (SELECT min(id) FROM account_sessions)")
        .await;
    assert_eq!(a.http.delete_as(&path, &a.phone).await.status, 204);
}

/// The hourly upkeep, which runs at start too.
#[tokio::test]
async fn the_server_ends_sign_ins_by_itself() {
    let a = Settled::new().await;
    a.sql("UPDATE account_sessions SET expires_at = now() - interval '1 day', used_at = now() - interval '181 days'
           WHERE id = (SELECT min(id) FROM account_sessions)")
        .await;
    a.sql("UPDATE account_sessions SET expires_at = now() - interval '1 day', used_at = now() - interval '179 days'
           WHERE id = (SELECT max(id) FROM account_sessions)")
        .await;
    let server = a.server.restart().await;
    let http = Http::new(&server);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM account_sessions")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, 1);
    assert_eq!(renew(&http, &a.phone_key).await.status, 200);
}

#[tokio::test]
async fn showing_a_key_ends_that_device_s_earlier_sign_ins() {
    let a = Settled::new().await;
    let again = sign_in(&a.http, &a.phone_key).await;
    assert_eq!(a.me(&a.phone).await, 401);
    assert_eq!(a.me(&again).await, 200);
}

#[tokio::test]
async fn a_move_needs_a_way_in() {
    let a = Settled::new().await;
    let http = &a.http;
    let there = "owner@elsewhere.example";
    let moved = document_listing(
        &a.owner,
        there,
        3,
        &[a.phone_key.public()],
        &a.owner.recovery,
    );
    let says = json!({ "address": there, "version": 3 });
    let say = async || {
        http.put_as("/v1/account/move", &a.laptop, says.clone())
            .await
            .status
    };
    assert_eq!(say().await, 403);
    assert_eq!(put_identity(http, &a.laptop, &moved).await.status, 403);
    let (_, ready) = Client::login_with(&a.server, &a.owner, moved.clone()).await;
    ready.unwrap();
    assert_eq!(served_document(http, "owner").await.version, 2);

    assert_eq!(
        allow_move(http, &a.laptop, "owner", "no", "elsewhere.example").await,
        401
    );
    // A newer device may not, by any way in.
    assert_eq!(
        allow_move(http, &a.phone, "owner", "pw", "elsewhere.example").await,
        403
    );
    assert_eq!(
        allow_move(http, &a.laptop, "owner", "pw", "third.example").await,
        204
    );
    assert_eq!(say().await, 403, "only where it was allowed");
    let recovery = async |to: &str| {
        let token = B64.decode(&a.laptop).unwrap();
        let named = Host::parse(to).unwrap();
        let key = a.owner.recovery.signing_key();
        let order = RecoveryOrder::Move(&named).sign(&key, &here(), &token);
        let body = json!({ "to": "elsewhere.example", "proof": { "recovery": B64.encode(order) } });
        let path = "/v1/account/move/allow";
        http.post_json_as(path, &a.laptop, body).await.status
    };
    assert_eq!(recovery("third.example").await, 403);
    assert_eq!(recovery("elsewhere.example").await, 204);
    assert_eq!(say().await, 204);
    assert_eq!(put_identity(http, &a.laptop, &moved).await.status, 204);
}

/// Gone back to, 0.15.2 ends no sign-in renewed here before its time, and
/// it is renewed again once the server is on this version again.
#[tokio::test]
async fn a_renewed_sign_in_holds_on_the_version_before() {
    let a = Settled::new().await;
    a.sql(
        "UPDATE account_sessions SET signed_in_at = signed_in_at - interval '100 days',
             created_at = created_at - interval '100 days'",
    )
    .await;
    assert_eq!(renew(&a.http, &a.phone_key).await.status, 200);
    // As its `signed_in` looks a token up and moves its end on.
    let (holds, kept, since): (bool, bool, bool) = sqlx::query_as(
        "SELECT created_at > now() - interval '90 days' AND expires_at > now(),
                LEAST(date_trunc('day', now(), 'UTC') + interval '30 days',
                      created_at + interval '90 days') >= expires_at,
                signed_in_at < now() - interval '99 days'
         FROM account_sessions WHERE device_key = $1",
    )
    .bind(a.phone_key.public().to_vec())
    .fetch_one(&a.server.pool)
    .await
    .unwrap();
    assert_eq!((holds, kept, since), (true, true, true));
    a.sql(
        "UPDATE account_sessions SET expires_at = LEAST(date_trunc('day', now(), 'UTC')
             + interval '30 days', created_at + interval '90 days')",
    )
    .await;
    assert_eq!(renew(&a.http, &a.phone_key).await.status, 200);
}

/// A device that comes back after months hears what was done meanwhile.
#[tokio::test]
async fn what_was_done_is_told_as_long_as_a_device_may_come_back() {
    let a = Settled::new().await;
    let changed = password_change(&a.http, &a.laptop, "owner", "pw", "new").await;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    a.sql("UPDATE account_notices SET at = now() - interval '170 days'")
        .await;
    let changed = password_change(&a.http, &a.laptop, "owner", "new", "newer").await;
    assert_eq!(changed.status, 204, "{:?}", changed.body);
    assert_eq!(notices(&a.http, &a.phone, "password").await.len(), 2);
}

/// Each may push out the oldest of too many, which it writes to the account.
#[tokio::test]
async fn sign_ins_at_once_do_not_hold_each_other_up() {
    let a = Settled::new().await;
    a.sql(
        "INSERT INTO account_sessions (token_hash, name, expires_at, device_key, proved_device)
         SELECT token_hash || int4send(n), name, now() + interval '1 day', device_key, proved_device
         FROM account_sessions, generate_series(1, 30) n",
    )
    .await;
    let sign_ins = (0..8).map(|_| password_login(&a.http, "owner", "pw"));
    for made in futures_util::future::join_all(sign_ins).await {
        assert_eq!(made.status, 200, "{:?}", made.body);
    }
}
