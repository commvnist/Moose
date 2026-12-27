//! What a sign-in alone can't have done: linking, renewing, a new password
//! without the old one, a move, and a change of passkeys.

use super::*;
use moose_core::account::{DeviceOrder, RecoveryOrder};
use moose_core::address::Host;
use std::time::Duration;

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

async fn renew(http: &Http, device: &SigningKey) -> HttpReply {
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

/// Asks for the password `password` as `device`, signed in as `token`.
async fn ask(http: &Http, token: &str, device: &SigningKey, password: &str) -> HttpReply {
    let mut rng = rand_core::OsRng;
    let client = ClientRegistration::<Suite>::start(&mut rng, password.as_bytes()).unwrap();
    let request = json!({ "request": B64.encode(client.message.serialize()) });
    let started = http
        .post_json_as("/v1/account/password/change/start", token, request)
        .await;
    assert_eq!(started.status, 200, "{:?}", started.body);
    let response = B64
        .decode(started.body["response"].as_str().unwrap())
        .unwrap();
    let finished = client
        .state
        .finish(
            &mut rng,
            password.as_bytes(),
            RegistrationResponse::<Suite>::deserialize(&response).unwrap(),
            ClientRegistrationFinishParameters::default(),
        )
        .unwrap();
    let upload = finished.message.serialize();
    let wrapped = b"the vault key under the new password";
    let order = DeviceOrder::Password {
        upload: &upload,
        wrapped,
    };
    let order = ordered(http, device, order).await;
    let body = json!({
        "change": started.body["ceremony"],
        "upload": B64.encode(upload),
        "wrapped": B64.encode(wrapped),
    });
    http.post_json_as("/v1/account/password/request", token, with(body, order))
        .await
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

    async fn asks(&self) -> HttpReply {
        ask(&self.http, &self.phone, &self.phone_key, "new").await
    }

    async fn waits(&self) -> bool {
        self.read("SELECT EXISTS (SELECT 1 FROM password_requests)")
            .await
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

/// Each way a device goes ends all its sign-ins, and is noted.
#[tokio::test]
async fn a_device_taken_off_by_any_route_does_not_come_back() {
    for route in [
        "remove",
        "document",
        "left out",
        "gateway",
        "end",
        "sign out",
        "suspended",
        "keys",
    ] {
        let a = Settled::new().await;
        let http = &a.http;
        // Two of the phone's, as an app of 0.15.2 left them.
        sqlx::query(
            "INSERT INTO account_sessions (token_hash, name, expires_at, device_key, proved_device)
             VALUES ('\\x01', 'owner', now() + interval '9 days', $1, $1)",
        )
        .bind(a.phone_key.public().to_vec())
        .execute(&a.server.pool)
        .await
        .unwrap();
        let mut noted = true;
        match route {
            "remove" => {
                let status = remove_device(http, &a.laptop, &a.phone_key.public()).await;
                assert_eq!(status, 200);
            }
            "document" => {
                let gone = |c: &mut DocumentContent| {
                    moose_core::identity::revoke_device(c, &a.phone_key.public())
                };
                let listing = a.listing(2, &[&a.phone_key]);
                let next = moose_core::identity::next_document(&a.owner.identity, &listing, gone);
                a.put(&a.laptop, &next.unwrap()).await;
            }
            "left out" => a.put(&a.laptop, &a.listing(3, &[])).await,
            "gateway" => {
                let (_, ready) = Client::login_with(&a.server, &a.owner, a.listing(3, &[])).await;
                ready.unwrap();
            }
            "end" => {
                let id: i64 = a.read("SELECT max(id) FROM account_sessions").await;
                let path = format!("/v1/account/sessions/{id}");
                assert_eq!(http.delete_as(&path, &a.laptop).await.status, 204);
            }
            "sign out" => {
                let order = ordered(http, &a.phone_key, DeviceOrder::SignOut).await;
                let path = "/v1/account/sign-out";
                let reply = http.post_json_as(path, &a.phone, order).await;
                assert_eq!(reply.status, 204);
            }
            "suspended" => {
                use moose_server::operator;
                operator::suspend(&a.server.pool, "owner").await.unwrap();
                operator::resume(&a.server.pool, "owner").await.unwrap();
                noted = false;
            }
            _ => {
                let new = Person::new();
                let address = format!("owner@{DOMAIN}");
                let change = key_change(&a.owner, &new, &address, &a.owner.recovery, Some("new"));
                assert_eq!(rotate(http, &a.laptop, &change).await.0.status, 204);
                let proved: Option<Vec<u8>> =
                    a.read("SELECT proved_device FROM account_sessions").await;
                assert_eq!(proved, None, "its new key is still to be shown");
            }
        }
        assert_eq!(renew(http, &a.phone_key).await.status, 401, "{route}");
        assert_eq!(a.me(&a.phone).await, 401, "{route}");
        let left: i64 = a
            .read("SELECT count(*) FROM account_sessions WHERE token_hash = '\\x01'")
            .await;
        assert_eq!(left, 0, "{route}");
        let removed = "SELECT coalesce(device_removed_at > now() - interval '1 hour', false) FROM home_accounts";
        assert_eq!(a.read::<bool>(removed).await, noted, "{route}");
    }
}

/// Somebody else may have held the phone that asked, for a moment.
#[tokio::test]
async fn the_phone_that_asked_for_a_password_is_woken_as_well() {
    use p256::elliptic_curve::sec1::ToEncodedPoint;
    let a = Settled::new().await;
    let secret = p256::SecretKey::random(&mut rand_core::OsRng);
    let point = secret.public_key().to_encoded_point(false);
    let subscription = json!({
        "endpoint": format!("moose-line:{}", "0f".repeat(32)),
        "p256dh": B64.encode(point.as_bytes()),
        "auth": B64.encode([7; 16]),
    });
    let path = "/v1/push/subscription";
    let put = a.http.put_as(path, &a.phone, subscription).await;
    assert_eq!(put.status, 204, "{:?}", put.body);
    assert_eq!(a.asks().await.status, 200);
    let mut woken = 0i64;
    for _ in 0..50 {
        woken = sqlx::query_scalar(
            "SELECT count(*) FROM push_waiting WHERE session = $1 AND kind = 'account'",
        )
        .bind(session_of(&a.phone))
        .fetch_one(&a.server.pool)
        .await
        .unwrap();
        if woken > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(woken, 1);
}

/// A copied token ends itself, and nothing else of its device.
#[tokio::test]
async fn a_token_alone_signs_only_itself_out() {
    let a = Settled::new().await;
    let http = &a.http;
    assert_eq!(a.asks().await.status, 200);
    let path = "/v1/account/sign-out";
    let theirs = SigningKey::generate();
    let forged = ordered(http, &theirs, DeviceOrder::SignOut).await;
    let refused = http.post_json_as(path, &a.phone, forged).await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    assert_eq!(a.me(&a.phone).await, 200);

    assert_eq!(http.post_as(path, &a.phone).await.status, 204);
    assert_eq!(a.me(&a.phone).await, 401);
    assert!(a.waits().await, "what the phone asked for stands");
    let noted = "SELECT device_removed_at IS NOT NULL FROM home_accounts";
    assert!(!a.read::<bool>(noted).await);
    let back = renew(http, &a.phone_key).await;
    assert_eq!(back.status, 200, "{:?}", back.body);
    assert_eq!(a.me(&token_of(&back)).await, 200);
}

/// The identity key alone, which a removed device still holds, signs nobody
/// out here; what it left out is noted all the same.
#[tokio::test]
async fn a_document_from_a_device_not_signed_in_ends_no_sign_in() {
    let a = Settled::new().await;
    a.sql("DELETE FROM account_sessions WHERE id = (SELECT min(id) FROM account_sessions)")
        .await;
    let (_, ready) = Client::login_with(&a.server, &a.owner, a.listing(3, &[])).await;
    ready.unwrap();
    assert_eq!(a.me(&a.phone).await, 200);
    assert_eq!(renew(&a.http, &a.phone_key).await.status, 401);
    let noted = "SELECT device_removed_at IS NOT NULL FROM home_accounts";
    assert!(a.read::<bool>(noted).await);
    // Listed again, it goes on.
    a.put(&a.phone, &a.listing(4, &[&a.phone_key])).await;
    assert_eq!(renew(&a.http, &a.phone_key).await.status, 200);
}

#[tokio::test]
async fn showing_a_key_ends_that_device_s_earlier_sign_ins() {
    let a = Settled::new().await;
    let again = sign_in(&a.http, &a.phone_key).await;
    assert_eq!(a.me(&a.phone).await, 401);
    assert_eq!(a.me(&again).await, 200);
}

#[tokio::test]
async fn a_new_password_from_a_signed_in_device_counts_after_three_days() {
    let a = Settled::new().await;
    let http = &a.http;
    let asked = a.asks().await;
    assert_eq!(asked.status, 200, "{:?}", asked.body);
    let days = asked.body["due"].as_i64().unwrap() - asked.body["at"].as_i64().unwrap();
    assert_eq!(days, 3 * 86_400);
    // Every other device hears, one of 0.15.2 as of a changed password.
    let told = http.get_as("/v1/account/notices", &a.laptop).await.body;
    assert_eq!(told["request"]["device_key"], json!(key(&a.phone_key)));
    let changed = notices(http, &a.laptop, "password").await;
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["asked"], true);
    assert!(notices(http, &a.phone, "password").await.is_empty());

    let due = async || {
        let _ = password_login(http, "owner", "no").await;
        a.waits().await
    };
    a.sql("UPDATE password_requests SET due_at = now() + interval '1 hour'")
        .await;
    assert!(due().await);
    // The server didn't run for a day: so nobody could object.
    a.sql("UPDATE password_requests SET asked_at = now() - interval '4 days', due_at = now() - interval '1 hour'")
        .await;
    a.sql("UPDATE server_alive SET at = now() - interval '1 day'")
        .await;
    assert!(due().await);
    let stranger = token_of(&password_login(http, "owner", "pw").await);
    assert!(!a.waits().await, "a sign-in drops it");
    assert_eq!(a.me(&stranger).await, 200);

    assert_eq!(a.asks().await.status, 200);
    a.sql("UPDATE password_requests SET due_at = now() - interval '1 second'")
        .await;
    assert_eq!(password_login(http, "owner", "new").await.status, 200);
    assert_eq!(password_login(http, "owner", "pw").await.status, 401);
    assert_eq!(a.me(&stranger).await, 401);
    assert_eq!((a.me(&a.phone).await, a.me(&a.laptop).await), (200, 200));
    let changed = notices(http, &a.laptop, "password").await;
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["asked"], Value::Null);
    // Somebody else may have held the phone as it asked.
    assert_eq!(notices(http, &a.phone, "password").await.len(), 1);
    let wrapped: Vec<u8> = a
        .read("SELECT ciphertext FROM vault_items WHERE item = 'wrap/password'")
        .await;
    assert_eq!(wrapped, b"the vault key under the new password");
}

#[tokio::test]
async fn whoever_has_a_way_in_drops_a_password_that_waits() {
    let a = Settled::new().await;
    let http = &a.http;
    for way in ["device", "signature", "password", "recovery", "changed"] {
        assert_eq!(a.asks().await.status, 200, "{way}");
        match way {
            "device" => {
                let path = "/v1/account/password/request";
                assert_eq!(http.delete_as(path, &a.laptop).await.status, 204);
            }
            "signature" => {
                // One whose own sign-in is long gone.
                let laptop = &a.owner.device;
                a.sql("DELETE FROM account_sessions WHERE id = (SELECT min(id) FROM account_sessions)").await;
                let hears = async |device: &SigningKey, cancel: bool| {
                    let order = if cancel {
                        DeviceOrder::Cancel
                    } else {
                        DeviceOrder::Waiting
                    };
                    let body = with(
                        json!({ "device_key": key(device), "cancel": cancel }),
                        ordered(http, device, order).await,
                    );
                    http.post("/v1/account/password/waiting", body).await
                };
                assert_eq!(hears(&SigningKey::generate(), true).await.status, 401);
                assert_eq!(
                    hears(laptop, false).await.body["request"]["device_key"],
                    json!(key(&a.phone_key))
                );
                // Only told, it isn't dropped by the same signature.
                let order = ordered(http, laptop, DeviceOrder::Waiting).await;
                let body = with(json!({ "device_key": key(laptop), "cancel": true }), order);
                let refused = http.post("/v1/account/password/waiting", body).await;
                assert_eq!(refused.status, 401);
                assert!(a.waits().await);
                assert_eq!(hears(laptop, true).await.status, 200);
            }
            "password" => assert_eq!(password_login(http, "owner", "pw").await.status, 200),
            "recovery" => {
                let reply = recovery_login(http, "owner", &a.owner.recovery).await;
                assert_eq!(reply.status, 200, "{:?}", reply.body);
            }
            _ => {
                let reply = password_change(http, &a.phone, "owner", "pw", "pw").await;
                assert_eq!(reply.status, 204, "{:?}", reply.body);
            }
        }
        assert!(!a.waits().await, "{way}");
        let left = "SELECT count(*) FROM account_notices WHERE asked";
        assert_eq!(a.read::<i64>(left).await, 0, "{way}");
    }
}

/// Whoever holds an unlocked phone can't use the wait, or shorten it, by
/// taking the others' say from them.
#[tokio::test]
async fn while_a_password_waits_nobody_is_kept_from_objecting() {
    let a = Settled::new().await;
    let http = &a.http;
    assert_eq!(a.asks().await.status, 200);
    assert_eq!(a.asks().await.status, 409);
    let laptop = a.owner.device.public();
    let id: i64 = a.read("SELECT min(id) FROM account_sessions").await;
    let to = json!({ "address": "owner@elsewhere.example", "version": 3 });
    assert_eq!(remove_device(http, &a.phone, &laptop).await, 409);
    let path = format!("/v1/account/sessions/{id}");
    assert!(http.delete_as(&path, &a.phone).await.status >= 403);
    let only = document_of_only(&a.owner, 3, &a.phone_key);
    assert_eq!(put_identity(http, &a.phone, &only).await.status, 409);
    let holder = Person {
        identity: SigningKey::from_seed(&a.owner.identity.to_seed()),
        device: SigningKey::from_seed(&a.phone_key.to_seed()),
        recovery: RecoveryKey::parse(&a.owner.recovery.to_display()).unwrap(),
    };
    let _ = Client::login_with(&a.server, &holder, only).await;
    assert_eq!(served_document(http, "owner").await.version, 2);
    let new = SigningKey::generate().public();
    let linked = links(http, &a.phone, &a.phone_key, &new).await;
    assert_eq!(linked.status, 409, "{:?}", linked.body);
    assert_eq!(
        http.put_as("/v1/account/move", &a.laptop, to).await.status,
        409
    );
    let allowed = allow_move(http, &a.laptop, "owner", "pw", "elsewhere.example").await;
    assert_eq!(allowed, 409);
    assert!(a.waits().await);
    assert_eq!(a.me(&a.laptop).await, 200);
    // The one that asked goes, and what it asked for with it.
    assert_eq!(
        remove_device(http, &a.laptop, &a.phone_key.public()).await,
        200
    );
    assert!(!a.waits().await);
}

#[tokio::test]
async fn a_password_is_asked_for_only_on_a_settled_account() {
    let a = Settled::new().await;
    let refused = async |why: &str| {
        let reply = a.asks().await;
        assert_eq!(reply.status, 403, "{why}: {:?}", reply.body);
    };
    a.sql("UPDATE home_accounts SET device_removed_at = now() - interval '29 days'")
        .await;
    refused("a device removed").await;
    a.sql("UPDATE home_accounts SET device_removed_at = now() - interval '31 days'")
        .await;
    a.sql("UPDATE listed_devices SET listed_at = now() - interval '29 days' WHERE isfinite(listed_at)")
        .await;
    refused("a device of 29 days").await;
    a.sql("UPDATE listed_devices SET listed_at = '-infinity'")
        .await;
    a.sql("UPDATE home_accounts SET created_at = now() - interval '29 days'")
        .await;
    refused("an account of 29 days").await;
    a.sql("UPDATE home_accounts SET created_at = now() - interval '31 days'")
        .await;
    // By the sign-in alone, with another device's signature.
    let theirs = SigningKey::generate();
    let reply = ask(&a.http, &a.phone, &theirs, "new").await;
    assert_eq!(reply.status, 403, "{:?}", reply.body);
    assert_eq!(a.asks().await.status, 200);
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

/// What adds a new passkey to the account, but for the order and the proof.
async fn passkey_made(a: &Settled) -> (Value, Passkey) {
    let http = &a.http;
    let start = json!({ "display_name": "Owner" });
    let path = "/v1/account/passkeys/start";
    let started = http.post_json_as(path, &a.laptop, start).await;
    assert_eq!(started.status, 200, "{:?}", started.body);
    let mut options: CreationChallengeResponse =
        serde_json::from_value(started.body["options"].clone()).unwrap();
    let user_handle = options.public_key.user.id.to_vec();
    let selection = options.public_key.authenticator_selection.as_mut().unwrap();
    selection.resident_key = Some(webauthn_rs_proto::ResidentKeyRequirement::Discouraged);
    selection.require_resident_key = false;
    let mut authenticator = SoftPasskey::new(true);
    let origin = Url::parse(ORIGIN).unwrap();
    let credential = authenticator.do_registration(origin, options).unwrap();
    let body = json!({
        "adding": started.body["ceremony"],
        "credential": credential,
        "wrapped": B64.encode(b"the vault key under the passkey"),
    });
    let passkey = Passkey {
        authenticator,
        credential_id: credential.raw_id.to_vec(),
        user_handle,
    };
    (body, passkey)
}

async fn adds_passkey(a: &Settled, device: &SigningKey, password: &str) -> (HttpReply, Passkey) {
    let http = &a.http;
    let (body, passkey) = passkey_made(a).await;
    let order = DeviceOrder::AddPasskey(&passkey.credential_id);
    let order = ordered(http, device, order).await;
    let proof = password_shown(http, "owner", password).await;
    let body = with(with(body, order), json!({ "proof": proof }));
    let path = "/v1/account/passkeys/finish";
    (http.post_json_as(path, &a.laptop, body).await, passkey)
}

#[tokio::test]
async fn a_passkey_sets_a_password_at_once() {
    let a = Settled::new().await;
    let http = &a.http;
    let (added, mut passkey) = adds_passkey(&a, &a.owner.device, "pw").await;
    assert_eq!(added.status, 204, "{:?}", added.body);
    // Also where there is none; and only one of the account's.
    a.sql("UPDATE home_accounts SET opaque_record = NULL").await;
    let (_, mut other) = passkey_made(&a).await;
    for (used, status) in [(&mut other, 401), (&mut passkey, 204)] {
        let handle = used.user_handle.clone();
        let (ceremony, credential) = passkey_shown(http, used, handle, ORIGIN).await;
        let proof = json!({ "ceremony": ceremony, "credential": credential });
        let changed = password_put(http, &a.laptop, "pw", json!({ "passkey": proof })).await;
        assert_eq!(changed.status, status, "{:?}", changed.body);
    }
    assert_eq!(password_login(http, "owner", "pw").await.status, 200);
}

#[tokio::test]
async fn a_passkey_an_account_has_already_is_refused_in_words() {
    let a = Settled::new().await;
    let http = &a.http;
    let (body, passkey) = passkey_made(&a).await;
    sqlx::query("INSERT INTO passkeys (credential_id, name, passkey) VALUES ($1, 'owner', '{}')")
        .bind(&passkey.credential_id)
        .execute(&a.server.pool)
        .await
        .unwrap();
    let order = DeviceOrder::AddPasskey(&passkey.credential_id);
    let order = ordered(http, &a.owner.device, order).await;
    let proof = password_shown(http, "owner", "pw").await;
    let body = with(with(body, order), json!({ "proof": proof }));
    let path = "/v1/account/passkeys/finish";
    let again = http.post_json_as(path, &a.laptop, body).await;
    assert_eq!(again.status, 409, "{:?}", again.body);
    let kept: i64 = a.read("SELECT count(*) FROM passkeys").await;
    assert_eq!(kept, 1);
}

#[tokio::test]
async fn passkeys_are_added_and_removed_by_a_device_with_a_way_in() {
    let a = Settled::new().await;
    let http = &a.http;
    // A sign-in with the password, or with the device's key: neither alone.
    assert_eq!(
        adds_passkey(&a, &SigningKey::generate(), "pw")
            .await
            .0
            .status,
        403
    );
    assert_eq!(adds_passkey(&a, &a.owner.device, "no").await.0.status, 401);
    let (added, mut passkey) = adds_passkey(&a, &a.owner.device, "pw").await;
    assert_eq!(added.status, 204, "{:?}", added.body);
    assert_eq!(notices(http, &a.phone, "passkey-added").await.len(), 1);
    assert_eq!(passkey_login(http, &mut passkey).await.status, 200);

    let listed = http.get_as("/v1/account/passkeys", &a.laptop).await.body;
    let id = B64.encode(&passkey.credential_id);
    assert_eq!(listed["passkeys"][0]["id"], json!(id));
    assert_eq!(listed["password"], true);
    let remove = async |proof: Value| {
        let order = DeviceOrder::RemovePasskey(&passkey.credential_id);
        let order = ordered(http, &a.owner.device, order).await;
        let body = with(json!({ "id": id, "proof": proof }), order);
        let path = "/v1/account/passkeys/remove";
        http.post_json_as(path, &a.laptop, body).await.status
    };
    let recovery = |key: &RecoveryKey| {
        let token = B64.decode(&a.laptop).unwrap();
        let order = RecoveryOrder::RemovePasskey(&passkey.credential_id);
        let key = key.signing_key();
        json!({ "recovery": B64.encode(order.sign(&key, &here(), &token)) })
    };
    assert_eq!(remove(password_shown(http, "owner", "no").await).await, 401);
    a.sql("UPDATE home_accounts SET opaque_record = NULL").await;
    assert_eq!(
        remove(recovery(&a.owner.recovery)).await,
        409,
        "the last way in stays"
    );
    a.sql("UPDATE home_accounts SET opaque_record = '\\x00'")
        .await;
    assert_ne!(remove(recovery(&RecoveryKey::generate())).await, 204);
    assert_eq!(remove(recovery(&a.owner.recovery)).await, 204);
    let wraps = "SELECT count(*) FROM vault_items WHERE item LIKE 'wrap/passkey/%'";
    assert_eq!(a.read::<i64>(wraps).await, 0);
    let gone = http.get_as("/v1/account/passkeys", &a.laptop).await.body;
    assert_eq!(gone["passkeys"], json!([]));
}

/// What a server of 0.15.2 left goes on: its sign-ins until they would have
/// ended, and from then on by their devices' keys.
#[tokio::test]
async fn sign_ins_of_an_older_server_carry_over() {
    let a = Settled::new().await;
    // As 0.15.2 has it: the phone signed in 80 days ago and is used daily,
    // another device was removed once, and the laptop has read a notice.
    sqlx::raw_sql(
        "DROP TABLE password_requests, server_alive, moves_allowed;
         ALTER TABLE account_notices DROP COLUMN asked;
         ALTER TABLE home_accounts DROP COLUMN device_removed_at;
         ALTER TABLE removed_devices DROP COLUMN at;
         ALTER TABLE signed_out_devices DROP COLUMN at;
         ALTER TABLE account_sessions DROP COLUMN linked_by, DROP COLUMN signed_in_at;
         ALTER TABLE push_subscriptions DROP CONSTRAINT push_subscriptions_session_fkey,
             ADD CONSTRAINT push_subscriptions_session_fkey
                 FOREIGN KEY (session) REFERENCES account_sessions (token_hash) ON DELETE CASCADE;
         ALTER TABLE push_tokens DROP CONSTRAINT push_tokens_session_fkey,
             ADD CONSTRAINT push_tokens_session_fkey
                 FOREIGN KEY (session) REFERENCES account_sessions (token_hash) ON DELETE CASCADE;
         DELETE FROM _sqlx_migrations WHERE version = 300;
         UPDATE account_sessions SET created_at = now() - interval '80 days',
             used_at = date_trunc('day', now(), 'UTC'), expires_at = now() + interval '30 days';
         INSERT INTO push_tokens (id, hash, session, created_at)
             SELECT '\\x0000000000000001', token_hash, token_hash, now()
             FROM account_sessions ORDER BY id DESC LIMIT 1;
         INSERT INTO account_notices (name, kind, session) VALUES ('owner', 'password', '\\x01');
         INSERT INTO account_notices_seen (notice, session)
             SELECT max(n.id), max(s.token_hash) FROM account_notices n, account_sessions s;
         INSERT INTO removed_devices (identity_key, device_key)
             SELECT identity_key, '\\x02' FROM home_accounts",
    )
    .execute(&a.server.pool)
    .await
    .unwrap();
    moose_server::db::migrate(&a.server.pool).await.unwrap();
    assert_eq!((a.me(&a.phone).await, a.me(&a.laptop).await), (200, 200));
    // Never past the 90 days it was given.
    let ends =
        "SELECT bool_and(expires_at <= created_at + interval '90 days') FROM account_sessions";
    assert!(a.read::<bool>(ends).await);
    assert_eq!(
        a.asks().await.status,
        403,
        "one was removed, no telling when"
    );
    for device in [&a.phone_key, &a.owner.device] {
        let renewed = renew(&a.http, device).await;
        assert_eq!(renewed.status, 200, "{:?}", renewed.body);
        assert_eq!(a.me(&token_of(&renewed)).await, 200);
    }
    let followed =
        "SELECT count(*) FROM push_tokens t JOIN account_sessions s ON s.token_hash = t.session";
    assert_eq!(a.read::<i64>(followed).await, 1);
    let lost = "SELECT count(*) FROM account_notices_seen WHERE session NOT IN (SELECT token_hash FROM account_sessions)";
    assert_eq!(a.read::<i64>(lost).await, 0);
}

/// Notes that the server runs each `every` for `running`, as `serve` does.
async fn runs_for(server: &TestServer, every: Duration, running: Duration) {
    let noting = moose_server::account::signin::keep_alive(&server.pool, every);
    let _ = tokio::time::timeout(running, noting).await;
}

#[tokio::test]
async fn only_the_time_the_server_did_not_run_is_added_to_a_wait() {
    let a = Settled::new().await;
    assert_eq!(a.asks().await.status, 200);
    let left =
        "SELECT extract(epoch FROM due_at - asked_at)::float8 - 3 * 86400 FROM password_requests";
    // Asked two hours ago, and noted as running since, as far as said.
    let every = Duration::from_secs(60);
    let noted = async |ago: &str| {
        let sql = format!("UPDATE server_alive SET at = now() - interval '{ago}'");
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&a.server.pool)
            .await
            .unwrap();
        runs_for(&a.server, every, Duration::from_secs(2)).await;
    };
    runs_for(&a.server, every, Duration::from_secs(2)).await;
    a.sql(
        "UPDATE password_requests SET asked_at = asked_at - interval '2 hours',
                                      due_at = due_at - interval '2 hours'",
    )
    .await;
    let before = a.read::<f64>(left).await;
    noted("2 minutes").await;
    assert_eq!(a.read::<f64>(left).await, before, "it ran all the time");
    noted("1 hour").await;
    let added = a.read::<f64>(left).await - before;
    assert!((3600.0..3700.0).contains(&added), "{added} seconds of 3600");
    // Before it was asked for, it kept nobody waiting.
    noted("5 hours").await;
    let added = a.read::<f64>(left).await - before - added;
    assert!((7200.0..7300.0).contains(&added), "{added} seconds of 7200");
}

/// The hourly upkeep, which runs at start too.
#[tokio::test]
async fn the_server_puts_a_password_in_place_and_ends_sign_ins_by_itself() {
    let a = Settled::new().await;
    assert_eq!(a.asks().await.status, 200);
    a.sql("UPDATE password_requests SET due_at = now() - interval '1 second'")
        .await;
    a.sql("UPDATE account_sessions SET expires_at = now() - interval '1 day', used_at = now() - interval '181 days'
           WHERE id = (SELECT min(id) FROM account_sessions)")
        .await;
    a.sql("UPDATE account_sessions SET expires_at = now() - interval '1 day', used_at = now() - interval '179 days'
           WHERE id = (SELECT max(id) FROM account_sessions)")
        .await;
    let server = a.server.restart().await;
    let http = Http::new(&server);
    let waits: i64 = sqlx::query_scalar("SELECT count(*) FROM password_requests")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(waits, 0);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM account_sessions")
        .fetch_one(&server.pool)
        .await
        .unwrap();
    assert_eq!(left, 1);
    assert_eq!(renew(&http, &a.phone_key).await.status, 200);
    assert_eq!(password_login(&http, "owner", "new").await.status, 200);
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

/// Gone back to, 0.15.2 changes a password, signs in and takes devices off
/// without knowing what each does to a password that waits. Each statement is
/// as 0.15.2 writes it.
#[tokio::test]
async fn what_the_version_before_did_counts_for_a_password_that_waits() {
    let signed_in = "INSERT INTO account_sessions (token_hash, name, expires_at, device_key)
                     VALUES (sha256('t'), 'owner', now() + interval '30 days', NULL)";
    let linked = "UPDATE account_sessions SET linked_by = '\\x01' WHERE token_hash = sha256('t')";
    for (done, waits) in [
        (vec![], true),
        (
            vec!["UPDATE home_accounts SET opaque_record = '\\x01' WHERE name = 'owner'"],
            false,
        ),
        (vec![signed_in], false),
        // As this version does it.
        (vec![signed_in, linked], true),
    ] {
        let mut a = Settled::new().await;
        assert_eq!(a.asks().await.status, 200);
        for sql in &done {
            a.sql(sql).await;
        }
        a.server = a.server.restart_with(|_| {}).await;
        assert_eq!(a.waits().await, waits, "{done:?}");
        let told = notices(&a.http, &a.laptop, "password").await.len();
        assert_eq!(told, usize::from(waits), "{done:?}");
    }

    for table in ["removed_devices", "signed_out_devices"] {
        let mut a = Settled::new().await;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO {table} (identity_key, device_key)
             SELECT identity_key, '\\x02' FROM home_accounts ON CONFLICT DO NOTHING"
        )))
        .execute(&a.server.pool)
        .await
        .unwrap();
        a.server = a.server.restart_with(|_| {}).await;
        assert_eq!(a.asks().await.status, 403, "{table}");
    }
}

/// Whatever waits is still there, to the row, after two ordinary starts, and
/// nobody is told of anything again.
#[tokio::test]
async fn an_ordinary_start_changes_nothing_that_waits() {
    let mut a = Settled::new().await;
    assert_eq!(a.asks().await.status, 200);
    let rows = "SELECT concat_ws(E'\\n',
        (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM password_requests r),
        (SELECT string_agg(n::text, E'\\n' ORDER BY n::text) FROM account_notices n),
        (SELECT string_agg(h::text, E'\\n' ORDER BY h::text) FROM home_accounts h))";
    let before = a.read::<String>(rows).await;
    for _ in 0..2 {
        a.server = a.server.restart_with(|_| {}).await;
        assert_eq!(a.read::<String>(rows).await, before);
    }
}

/// Where that can't be done, the server says why instead of starting, and
/// nothing of it is done until the next start.
#[tokio::test]
async fn a_start_makes_good_for_all_of_it_or_none() {
    let a = Settled::new().await;
    assert_eq!(a.asks().await.status, 200);
    a.sql("UPDATE home_accounts SET opaque_record = '\\x01' WHERE name = 'owner'")
        .await;
    a.sql("INSERT INTO removed_devices (identity_key, device_key) SELECT identity_key, '\\x02' FROM home_accounts")
        .await;
    // What comes last fails.
    a.sql("ALTER TABLE home_accounts ADD CONSTRAINT no_date CHECK (device_removed_at IS NULL)")
        .await;
    let start = async || {
        moose_server::start_with_pool(a.server.app.config.clone(), a.server.pool.clone()).await
    };
    let refused = start().await.err().expect("it doesn't start").to_string();
    assert!(refused.contains("no_date"), "{refused}");
    assert!(a.waits().await);
    a.sql("ALTER TABLE home_accounts DROP CONSTRAINT no_date")
        .await;
    assert!(start().await.is_ok());
    assert!(!a.waits().await);
}

/// A copy put in place after ten days: the wait goes on where it was, and
/// what 0.15.2 changed in it before counts.
#[tokio::test]
async fn a_backup_put_back_later_holds_to_the_same() {
    for (changed, waits) in [(false, true), (true, false)] {
        let a = Settled::new().await;
        assert_eq!(a.asks().await.status, 200);
        if changed {
            a.sql("UPDATE home_accounts SET opaque_record = '\\x01' WHERE name = 'owner'")
                .await;
        }
        a.sql("UPDATE password_requests SET asked_at = asked_at - interval '10 days', due_at = due_at - interval '10 days'")
            .await;
        a.sql(
            "INSERT INTO server_alive (id, at) VALUES (1, now() - interval '10 days')
               ON CONFLICT (id) DO UPDATE SET at = excluded.at",
        )
        .await;
        a.sql("UPDATE account_sessions SET signed_in_at = signed_in_at - interval '10 days'")
            .await;
        // Another table of settings, as a restored database has.
        a.sql("UPDATE server_settings SET value = '\\x30' WHERE name = 'database_seen'")
            .await;
        let server = a.server.restart_with(|_| {}).await;
        let noted = "SELECT at > now() - interval '1 minute' FROM server_alive";
        while !sqlx::query_scalar::<_, bool>(noted)
            .fetch_one(&server.pool)
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let left: Option<f64> = sqlx::query_scalar(
            "SELECT extract(epoch FROM due_at - now())::float8 FROM password_requests",
        )
        .fetch_optional(&server.pool)
        .await
        .unwrap();
        assert_eq!(left.is_some(), waits);
        if let Some(left) = left {
            assert!((2.9 * 86_400.0..=3.0 * 86_400.0).contains(&left), "{left}");
        }
    }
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

/// The only sign-in a listed device has may never have shown its key.
#[tokio::test]
async fn ending_a_listed_device_s_unproved_sign_in_is_a_removal() {
    let a = Settled::new().await;
    a.sql("UPDATE account_sessions SET proved_device = NULL WHERE id = (SELECT min(id) FROM account_sessions)")
        .await;
    let id: i64 = a.read("SELECT min(id) FROM account_sessions").await;
    let path = format!("/v1/account/sessions/{id}");
    assert_eq!(a.asks().await.status, 200);
    assert_eq!(a.http.delete_as(&path, &a.phone).await.status, 409);
    a.sql("DELETE FROM password_requests").await;
    assert_eq!(a.http.delete_as(&path, &a.phone).await.status, 204);
    let noted = "SELECT device_removed_at IS NOT NULL FROM home_accounts";
    assert!(a.read::<bool>(noted).await);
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

/// Whoever holds the identity key alone can list a device, which then has no
/// say over what was asked for before.
#[tokio::test]
async fn a_device_listed_only_since_does_not_object() {
    let a = Settled::new().await;
    assert_eq!(a.asks().await.status, 200);
    let fresh = SigningKey::generate();
    let listing = a.listing(3, &[&a.phone_key, &fresh]);
    let (_, ready) = Client::login_with(&a.server, &a.owner, listing).await;
    ready.unwrap();
    let objects = async |device: &SigningKey| {
        let order = ordered(&a.http, device, DeviceOrder::Cancel).await;
        let body = with(json!({ "device_key": key(device), "cancel": true }), order);
        a.http
            .post("/v1/account/password/waiting", body)
            .await
            .status
    };
    assert_eq!(objects(&fresh).await, 401);
    assert!(a.waits().await);
    assert_eq!(objects(&a.owner.device).await, 200);
    assert!(!a.waits().await);
}
