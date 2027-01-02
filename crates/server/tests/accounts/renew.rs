//! A renewal: one request that takes devices off an account and replaces its
//! password, its account code and its whole vault.

use super::*;
use moose_core::account::{VaultKey, renewal_digest};
use moose_core::identity::{next_document, revoke_device};
use moose_core::secrets::{open_as_device, seal_to_device};

/// How the person shows that they are the one.
pub enum By<'a> {
    /// The password of the account of that name.
    Password(&'a str, &'a str),
    Recovery(&'a RecoveryKey),
}

/// A renewal made from how the account stood when it was begun.
struct Renewing {
    started: HttpReply,
    upload: Vec<u8>,
    document: pb::Signed,
    base: i64,
    wrapped: String,
    devices: serde_json::Map<String, Value>,
}

/// What every renewal here puts into the vault.
const VAULT: [&str; 2] = ["identity under the new key", "lists under the new key"];

impl Renewing {
    /// The account is as `document` has it from then on, and opens with the
    /// password `new`.
    async fn begin(http: &Http, token: &str, document: pb::Signed, new: &str) -> Self {
        let mut rng = rand_core::OsRng;
        let client = ClientRegistration::<Suite>::start(&mut rng, new.as_bytes()).unwrap();
        let request = json!({ "request": B64.encode(client.message.serialize()) });
        let started = http
            .post_json_as("/v1/account/renew/start", token, request)
            .await;
        assert_eq!(started.status, 200, "{:?}", started.body);
        let response = B64
            .decode(started.body["response"].as_str().unwrap())
            .unwrap();
        let finished = client
            .state
            .finish(
                &mut rng,
                new.as_bytes(),
                RegistrationResponse::<Suite>::deserialize(&response).unwrap(),
                ClientRegistrationFinishParameters::default(),
            )
            .unwrap();
        let listed = moose_core::identity::verify_document(&document).unwrap();
        let devices = listed.devices.iter().map(|device| {
            let key = B64.encode(device.device_key.to_vec());
            (key, json!(B64.encode("for this device")))
        });
        Self {
            devices: devices.collect(),
            started,
            upload: finished.message.serialize().to_vec(),
            document,
            base: vault_of(http, token).await.0,
            wrapped: format!("for the password {new}"),
        }
    }

    async fn proof(&self, http: &Http, token: &str, by: By<'_>) -> Value {
        match by {
            By::Password(name, password) => signin::password_shown(http, name, password).await,
            By::Recovery(key) => {
                let digest = renewal_digest(&self.document, &self.upload, self.wrapped.as_bytes());
                json!({ "recovery": ordered(key, RecoveryOrder::Renew(&digest), token) })
            }
        }
    }

    fn body(&self, proof: Value) -> Value {
        json!({
            "proof": proof,
            "ceremony": self.started.body["ceremony"],
            "upload": B64.encode(&self.upload),
            "document": B64.encode(self.document.encode_to_vec()),
            "base": self.base,
            "pieces": VAULT.map(piece),
            "wraps": {
                "password": B64.encode(&self.wrapped),
                "recovery": B64.encode("for the recovery key"),
            },
            "devices": self.devices,
        })
    }

    async fn send(&self, http: &Http, token: &str, by: By<'_>) -> HttpReply {
        let proof = self.proof(http, token, by).await;
        send(http, token, self.body(proof)).await
    }
}

async fn send(http: &Http, token: &str, body: Value) -> HttpReply {
    http.post_json_as("/v1/account/renew", token, body).await
}

/// The document after the stored one of the account `name`, without `off`.
async fn without(http: &Http, name: &str, person: &Person, off: &[PublicKey]) -> pb::Signed {
    let stored = signed_document(http, name).await;
    next_document(&person.identity, &stored, |c| {
        for device in off {
            revoke_device(c, device);
        }
    })
    .unwrap()
}

async fn name_of(http: &Http, token: &str) -> String {
    let me = http.get_as("/v1/account/me", token).await;
    me.body["name"].as_str().unwrap_or_default().to_string()
}

/// The account `token` is signed in to, without the devices `off`. Its
/// password stays what it was, or is "new" by the recovery key.
pub async fn taking_off(
    http: &Http,
    token: &str,
    person: &Person,
    off: &[PublicKey],
    by: By<'_>,
) -> HttpReply {
    let document = without(http, &name_of(http, token).await, person, off).await;
    let new = match by {
        By::Password(_, password) => password,
        By::Recovery(_) => "new",
    };
    Renewing::begin(http, token, document, new)
        .await
        .send(http, token, by)
        .await
}

/// Changes the password of the account `token` signs in, proving `current`
/// by a sign-in of `prover`.
pub async fn password_change(
    http: &Http,
    token: &str,
    prover: &str,
    current: &str,
    new: &str,
) -> HttpReply {
    let document = signed_document(http, &name_of(http, token).await).await;
    Renewing::begin(http, token, document, new)
        .await
        .send(http, token, By::Password(prover, current))
        .await
}

/// Requests from many networks: a renewal takes several that are limited.
fn spread(server: &TestServer) -> Http {
    Http {
        spread: true,
        ..Http::new(server)
    }
}

/// An account "owner" with the password "pw" on a laptop and a phone, both
/// signed in with their keys.
struct Two {
    server: TestServer,
    http: Http,
    owner: Person,
    phone_key: SigningKey,
    laptop: String,
    phone: String,
}

impl Two {
    async fn new() -> Self {
        let server = TestServer::start_configured(fresh_database().await, |c| {
            c.web_origin = Url::parse(ORIGIN).unwrap();
            c.behind_proxy = true;
        })
        .await;
        let http = spread(&server);
        let owner = Person::new();
        let made = password_register(&http, "owner", "pw", &owner, claim(&server)).await;
        let laptop = token_of(&made);
        assert_eq!(prove(&http, &laptop, &owner.device).await, 204);
        let phone_key = SigningKey::generate();
        let named = Some(B64.encode(phone_key.public().to_vec()));
        let phone = token_of(&password_login_naming(&http, "owner", "pw", named).await);
        assert_eq!(prove(&http, &phone, &phone_key).await, 204);
        let listing = document_listing(
            &owner,
            &format!("owner@{DOMAIN}"),
            2,
            &[phone_key.public()],
            &owner.recovery,
        );
        assert_eq!(put_identity(&http, &laptop, &listing).await.status, 204);
        Self {
            server,
            http,
            owner,
            phone_key,
            laptop,
            phone,
        }
    }

    /// Every row that a renewal changes, as text.
    async fn state(&self) -> String {
        sqlx::query_scalar(
            "SELECT concat_ws(E'\\n',
                (SELECT string_agg(r::text, E'\\n') FROM home_accounts r),
                (SELECT string_agg(r::text, E'\\n') FROM identities r),
                (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM vault_pieces r),
                (SELECT string_agg(r::text, E'\\n') FROM vault_versions r),
                (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM account_wraps r),
                (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM device_wraps r),
                (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM removed_devices r),
                (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM signed_out_devices r),
                (SELECT string_agg(r::text, E'\\n' ORDER BY r::text) FROM account_notices r),
                (SELECT string_agg(token_hash::text, E'\\n' ORDER BY id) FROM account_sessions))",
        )
        .fetch_one(&self.server.pool)
        .await
        .unwrap()
    }

    async fn me(&self, token: &str) -> u16 {
        self.http.get_as("/v1/account/me", token).await.status
    }
}

/// Whatever is wrong with a renewal, and wherever the server stops in it,
/// nothing of it is there.
#[tokio::test]
async fn renew_is_whole_or_nothing() {
    let two = Two::new().await;
    let (http, token) = (&two.http, &two.laptop);
    let phone = two.phone_key.public();
    let next = || without(http, "owner", &two.owner, std::slice::from_ref(&phone));
    let begin = async |document| Renewing::begin(http, token, document, "new").await;
    let right = || By::Password("owner", "pw");
    let before = two.state().await;
    let refused = async |what: &str, reply: HttpReply, status: u16| {
        assert_eq!(reply.status, status, "{what}: {:?}", reply.body);
        assert_eq!(two.state().await, before, "{what}");
    };

    let renewing = begin(next().await).await;
    let reply = renewing
        .send(http, token, By::Password("owner", "no"))
        .await;
    refused("a wrong password", reply, 401).await;
    let other = RecoveryKey::generate();
    let reply = begin(next().await).await;
    let reply = reply.send(http, token, By::Recovery(&other)).await;
    refused("another recovery key", reply, 403).await;
    // The order of the right key, for another renewal.
    let renewing = begin(next().await).await;
    let by = By::Recovery(&two.owner.recovery);
    let proof = begin(next().await).await.proof(http, token, by).await;
    refused(
        "another order",
        send(http, token, renewing.body(proof)).await,
        403,
    )
    .await;

    let mut renewing = begin(next().await).await;
    let left_out = renewing.devices.clone();
    renewing
        .devices
        .insert(B64.encode(phone.to_vec()), json!(B64.encode("x")));
    let reply = renewing.send(http, token, right()).await;
    refused("a key for the device that leaves", reply, 400).await;
    let mut renewing = begin(next().await).await;
    renewing.devices.clear();
    let reply = renewing.send(http, token, right()).await;
    refused("no key for the one that stays", reply, 400).await;
    assert_eq!(left_out.len(), 1);
    let own = [two.owner.device.public()];
    let itself = without(http, "owner", &two.owner, &own).await;
    let reply = begin(itself).await.send(http, token, right()).await;
    refused("without the asking device", reply, 400).await;
    let stranger = Person::new();
    let theirs = document_listing(
        &stranger,
        &format!("owner@{DOMAIN}"),
        3,
        &[],
        &stranger.recovery,
    );
    let mut renewing = begin(theirs).await;
    renewing.devices = left_out;
    let reply = renewing.send(http, token, right()).await;
    assert!((400..404).contains(&reply.status), "{:?}", reply.body);
    assert_eq!(two.state().await, before, "another identity");
    let renewing = begin(next().await).await;
    let mut body = renewing.body(renewing.proof(http, token, right()).await);
    body["wraps"].as_object_mut().unwrap().remove("recovery");
    refused(
        "no key for the recovery key",
        send(http, token, body).await,
        400,
    )
    .await;

    // The server fails at each table in turn.
    for table in [
        "identities",
        "home_accounts",
        "vault_pieces",
        "device_wraps",
        "account_wraps",
        "account_notices",
        "signed_out_devices",
        "removed_devices",
    ] {
        let fails = format!(
            "CREATE FUNCTION fails() RETURNS trigger LANGUAGE plpgsql
                 AS $$ BEGIN RAISE EXCEPTION 'made to fail'; END $$;
             CREATE TRIGGER fails BEFORE INSERT OR UPDATE ON {table}
                 FOR EACH ROW EXECUTE FUNCTION fails()"
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(fails))
            .execute(&two.server.pool)
            .await
            .unwrap();
        let reply = begin(next().await).await.send(http, token, right()).await;
        sqlx::raw_sql("DROP FUNCTION fails() CASCADE")
            .execute(&two.server.pool)
            .await
            .unwrap();
        refused(table, reply, 500).await;
    }

    let renewing = begin(next().await).await;
    let reply = renewing.send(http, token, right()).await;
    assert_eq!(reply.status, 204, "{:?}", reply.body);
    let served = served_document(http, "owner").await;
    assert!(served.device(&phone).is_err());
    assert_eq!(vault_of(http, token).await.1, VAULT.map(String::from));
    assert_eq!(password_login(http, "owner", "new").await.status, 200);
    assert_eq!((two.me(token).await, two.me(&two.phone).await), (200, 401));
    assert!(word(http, &two.owner, &phone).await.removed);
    // Sent once more, as an app would that got no answer: it finds its change.
    let again = renewing
        .send(http, token, By::Password("owner", "new"))
        .await;
    assert_eq!(again.status, 400, "{:?}", again.body);
}

/// Two devices renew at once: the second changes nothing, is shown the
/// account as it is, and is told so though its password is the old one.
#[tokio::test]
async fn renew_conflict() {
    let two = Two::new().await;
    let http = &two.http;
    let document = signed_document(http, "owner").await;
    let begin = async |token: &str, new| Renewing::begin(http, token, document.clone(), new).await;
    let by = || By::Password("owner", "pw");
    let laptops = begin(&two.laptop, "the laptop's").await;
    let phones = begin(&two.phone, "the phone's").await;
    let (by_laptop, by_phone) = (
        laptops.proof(http, &two.laptop, by()).await,
        phones.proof(http, &two.phone, by()).await,
    );
    let (one, other) = tokio::join!(
        send(http, &two.laptop, laptops.body(by_laptop)),
        send(http, &two.phone, phones.body(by_phone)),
    );
    let (password, late, token) = if one.status == 204 {
        ("the laptop's", other, &two.phone)
    } else {
        assert_eq!(other.status, 204, "{:?} {:?}", one.body, other.body);
        ("the phone's", one, &two.laptop)
    };
    // A renewal ends the ceremonies under way, so one that came as the other
    // was written has to begin anew.
    assert!(matches!(late.status, 400 | 409), "{:?}", late.body);
    assert_eq!(password_login(http, "owner", password).await.status, 200);
    let by = || By::Password("owner", password);

    // From a version before, or from a document before.
    let mut stale = begin(token, "late").await;
    stale.base -= 1;
    let conflict = stale.send(http, token, by()).await;
    assert_eq!(conflict.status, 409, "{:?}", conflict.body);
    assert_eq!(conflict.code(), "STALE_HEAD");
    assert_eq!(conflict.body["version"], stale.base + 1);
    assert_eq!(
        conflict.body["current"],
        B64.encode(document.encode_to_vec())
    );
    let gone = [two.phone_key.public()];
    let off = Renewing::begin(
        http,
        &two.laptop,
        without(http, "owner", &two.owner, &gone).await,
        "late",
    )
    .await;
    let named = next_document(&two.owner.identity, &document, |c| {
        c.display_name = "Another".into()
    })
    .unwrap();
    assert_eq!(put_identity(http, &two.laptop, &named).await.status, 204);
    let conflict = off.send(http, &two.laptop, by()).await;
    assert_eq!(conflict.status, 409, "{:?}", conflict.body);
    assert_eq!(password_login(http, "owner", password).await.status, 200);
}

/// The password and the account code together are what signs in. With the same
/// password and a new code, what was written down before opens nothing.
#[tokio::test]
async fn renew_old_code_opens_nothing() {
    let two = Two::new().await;
    let http = &two.http;
    let wraps = async || http.get_as("/v1/account/vault", &two.laptop).await.body["wraps"].clone();
    let set = password_change(http, &two.laptop, "owner", "pw", "pw OLD-CODE").await;
    assert_eq!(set.status, 204, "{:?}", set.body);
    let old = wraps().await;
    let (begun, state) = password_login_begun(http, "owner", "pw OLD-CODE").await;
    let set = password_change(http, &two.laptop, "owner", "pw OLD-CODE", "pw NEW-CODE").await;
    assert_eq!(set.status, 204, "{:?}", set.body);

    let late = password_login_ended(http, &begun, state, "pw OLD-CODE").await;
    assert!((400..500).contains(&late.status), "{:?}", late.body);
    assert_eq!(
        password_login(http, "owner", "pw OLD-CODE").await.status,
        401
    );
    let refused = password_change(http, &two.laptop, "owner", "pw OLD-CODE", "theirs").await;
    assert_eq!(refused.status, 401, "{:?}", refused.body);
    let new = wraps().await;
    assert_ne!(new["password"], old["password"]);
    assert_eq!(
        password_login(http, "owner", "pw NEW-CODE").await.status,
        200
    );
}

/// Whoever has all that the phone had gets nothing of the new vault: not by
/// its sign-in, which ended, not by its keys, nor by the password.
#[tokio::test]
async fn removed_device_reads_no_new_vault() {
    let two = Two::new().await;
    let http = &two.http;
    let (laptop, phone) = (&two.owner.device, &two.phone_key);
    let sealed = |key: [u8; 32], number, to: &SigningKey| {
        B64.encode(
            seal_to_device(&VaultKey::from_bytes(key), number, laptop, &to.public()).unwrap(),
        )
    };
    let keys = |devices: &[(&SigningKey, String)]| {
        let named = devices.iter();
        named
            .map(|(device, sealed)| (B64.encode(device.public().to_vec()), json!(sealed)))
            .collect::<serde_json::Map<_, _>>()
    };
    let held = async |token: &str| {
        let vault = http.get_as("/v1/account/vault", token).await;
        vault.body["wraps"]["device"].as_str().map(str::to_string)
    };
    let opens = |device: &SigningKey, sealed: &str| {
        open_as_device(device, &B64.decode(sealed).unwrap()).map(|r| (r.key, r.number))
    };
    let stored = signed_document(http, "owner").await;
    let mut first = Renewing::begin(http, &two.laptop, stored, "pw 1").await;
    first.devices = keys(&[
        (laptop, sealed([1; 32], 2, laptop)),
        (phone, sealed([1; 32], 2, phone)),
    ]);
    let by = By::Password("owner", "pw");
    assert_eq!(first.send(http, &two.laptop, by).await.status, 204);
    let phones = held(&two.phone).await.unwrap();
    assert_eq!(opens(phone, &phones), Some(([1; 32], 2)));

    let gone = [phone.public()];
    let off = without(http, "owner", &two.owner, &gone).await;
    let mut second = Renewing::begin(http, &two.laptop, off, "pw 2").await;
    second.devices = keys(&[(laptop, sealed([2; 32], 3, laptop))]);
    let by = By::Password("owner", "pw 1");
    assert_eq!(second.send(http, &two.laptop, by).await.status, 204);

    let vault = http.get_as("/v1/account/vault", &two.phone).await;
    assert_eq!(vault.status, 401, "{:?}", vault.body);
    assert_eq!(signin::renew(http, phone).await.status, 401);
    assert_eq!(password_login(http, "owner", "pw 1").await.status, 401);
    let new = held(&two.laptop).await.unwrap();
    assert_eq!(opens(laptop, &new), Some(([2; 32], 3)));
    assert_eq!(opens(phone, &new), None);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM device_wraps")
        .fetch_one(&two.server.pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

/// A device leaves by its own document or by a renewal, and no device comes
/// off by a document another one stores.
#[tokio::test]
async fn a_document_takes_no_other_device_off() {
    let two = Two::new().await;
    let http = &two.http;
    let off = [two.phone_key.public()];
    let removal = without(http, "owner", &two.owner, &off).await;
    let refused = put_identity(http, &two.laptop, &removal).await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    assert_eq!(two.me(&two.phone).await, 200);
    assert_eq!(put_identity(http, &two.phone, &removal).await.status, 204);
    assert_eq!(two.me(&two.phone).await, 401);
}

/// Every sign-in ends with a renewal but the asking one and those that showed
/// the key of a device that stays.
#[tokio::test]
async fn a_renewal_ends_the_sign_ins_of_what_it_takes_off_and_those_without_a_key() {
    let two = Two::new().await;
    let http = &two.http;
    let tablet_key = SigningKey::generate();
    let named = |device: &SigningKey| Some(B64.encode(device.public().to_vec()));
    let sign_in =
        async |device| token_of(&password_login_naming(http, "owner", "pw", device).await);
    let tablet = sign_in(named(&tablet_key)).await;
    assert_eq!(prove(http, &tablet, &tablet_key).await, 204);
    let stored = signed_document(http, "owner").await;
    let tablets =
        issue_device_certificate(&two.owner.identity, tablet_key.public(), "Tablet", now());
    let listing = next_document(&two.owner.identity, &stored, |c| c.devices.push(tablets)).unwrap();
    assert_eq!(put_identity(http, &two.laptop, &listing).await.status, 204);
    let nameless = sign_in(None).await;
    let claimed = sign_in(named(&tablet_key)).await;
    let by = By::Password("owner", "pw");
    let off = [two.phone_key.public()];
    let taken = taking_off(http, &two.laptop, &two.owner, &off, by).await;
    assert_eq!(taken.status, 204, "{:?}", taken.body);
    for (token, status, which) in [
        (&two.laptop, 200, "the asking one"),
        (&tablet, 200, "the tablet, which stays"),
        (&two.phone, 401, "the phone"),
        (&nameless, 401, "one that names no device"),
        (&claimed, 401, "one that names the tablet without its key"),
    ] {
        assert_eq!(two.me(token).await, status, "{which}");
    }
}

/// Whoever is left with a newer device alone has a lost older one erased by
/// the recovery key.
#[tokio::test]
async fn the_recovery_key_has_an_earlier_device_erased() {
    for (by_recovery, erases) in [(true, true), (false, false)] {
        let two = Two::new().await;
        let lost = [two.owner.device.public()];
        let by = if by_recovery {
            By::Recovery(&two.owner.recovery)
        } else {
            By::Password("owner", "pw")
        };
        let taken = taking_off(&two.http, &two.phone, &two.owner, &lost, by).await;
        assert_eq!(taken.status, 204, "{:?}", taken.body);
        let told = word(&two.http, &two.owner, &lost[0]).await.removed;
        assert_eq!(told, erases);
    }
}

/// Someone who lost every device and the password signs in on a new one.
#[tokio::test]
async fn the_recovery_key_signs_in_and_renews_the_account() {
    let two = Two::new().await;
    let http = &two.http;
    let owner = &two.owner;
    let other = RecoveryKey::generate();
    let fresh = SigningKey::generate();
    let login = async |name, key| recovery_login(http, name, key, &fresh).await;
    assert_eq!(login("owner", &other).await.status, 401);
    assert_eq!(login("nobody", &other).await.status, 401);
    let token = token_of(&login("owner", &owner.recovery).await);
    assert_eq!(prove(http, &token, &fresh).await, 204);

    let stored = signed_document(http, "owner").await;
    let lost = [owner.device.public(), two.phone_key.public()];
    let next = next_document(&owner.identity, &stored, |c| {
        for device in &lost {
            revoke_device(c, device);
        }
        c.devices.push(issue_device_certificate(
            &owner.identity,
            fresh.public(),
            "New",
            now(),
        ));
    })
    .unwrap();
    let renewing = Renewing::begin(http, &token, next, "new").await;
    let by = By::Recovery(&owner.recovery);
    let renewed = renewing.send(http, &token, by).await;
    assert_eq!(renewed.status, 204, "{:?}", renewed.body);
    assert_eq!(password_login(http, "owner", "new").await.status, 200);
    assert_eq!(password_login(http, "owner", "pw").await.status, 401);
    assert_eq!(two.me(&token).await, 200);
    for (device, session) in lost.iter().zip([&two.laptop, &two.phone]) {
        assert_eq!(two.me(session).await, 401);
        assert!(word(http, owner, device).await.removed);
    }
}

/// The new recovery key is the account's with the same request, by the
/// current one's signature alone.
#[tokio::test]
async fn a_renewal_sets_a_new_recovery_key_that_the_current_one_signed() {
    let two = Two::new().await;
    let (http, token, owner) = (&two.http, &two.laptop, &two.owner);
    let stored = signed_document(http, "owner").await;
    let new = RecoveryKey::generate();
    let change = |by: &RecoveryKey, from: &pb::Signed, to: &RecoveryKey| {
        moose_core::identity::change_recovery(&owner.identity, from, by, to, now()).unwrap()
    };
    // Signed by a key that isn't the account's recovery key.
    let thief = RecoveryKey::generate();
    let theirs = document_listing(owner, &format!("owner@{DOMAIN}"), 2, &[], &thief);
    let forged = change(&thief, &theirs, &new);
    let by = || By::Password("owner", "pw");
    let renewing = Renewing::begin(http, token, forged, "pw").await;
    let refused = renewing.send(http, token, by()).await;
    assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));

    let changed = change(&owner.recovery, &stored, &new);
    let refused = put_identity(http, token, &changed).await;
    assert_eq!(refused.status, 403, "{:?}", refused.body);
    let changed = next_document(&owner.identity, &changed, |c| {
        revoke_device(c, &two.phone_key.public());
    })
    .unwrap();
    let renewing = Renewing::begin(http, token, changed, "pw").await;
    let taken = renewing.send(http, token, by()).await;
    assert_eq!(taken.status, 204, "{:?}", taken.body);
    let served = served_document(http, "owner").await;
    assert_eq!(served.recovery.sign_key, new.signing_key().public());
    let held = http.get_as("/v1/account/vault", token).await.body;
    let key = B64.encode(new.public().sign_key);
    assert_eq!(held["recovery_key"], json!(key));

    // The replaced one signs no further change, and signs nobody in.
    let again = change(&owner.recovery, &stored, &RecoveryKey::generate());
    let again = next_document(&owner.identity, &again, |_| {}).unwrap();
    let again = next_document(&owner.identity, &again, |_| {}).unwrap();
    let renewing = Renewing::begin(http, token, again, "pw").await;
    let refused = renewing.send(http, token, by()).await;
    assert_eq!((refused.status, refused.code()), (403, "NOT_PERMITTED"));
    let old = recovery_login(http, "owner", &owner.recovery, &owner.device).await;
    assert_eq!(old.status, 401, "{:?}", old.body);
    assert_eq!(
        recovery_login(http, "owner", &new, &owner.device)
            .await
            .status,
        200
    );

    // Devices that were away come with the document from before: one that
    // stays gets in, and the one taken off hears that it was.
    let (_, ready) = Client::login_with(&two.server, owner, stored.clone()).await;
    ready.unwrap();
    let phone = Person {
        identity: SigningKey::from_seed(&owner.identity.to_seed()),
        device: SigningKey::from_seed(&two.phone_key.to_seed()),
        recovery: RecoveryKey::generate(),
    };
    let (_, refused) = Client::login_with(&two.server, &phone, stored).await;
    let refused = refused.unwrap_err();
    assert_eq!(code(&refused), ErrorCode::DeviceRevoked);
    assert!(refused.newest_document.is_some());
}

/// A server put back to a backup from before a new recovery key knows the one
/// before. The document the devices hold carries its word for the new one.
#[tokio::test]
async fn a_renewal_by_the_new_recovery_key_goes_on_after_the_server_was_put_back() {
    let two = Two::new().await;
    let (http, token, owner) = (&two.http, &two.laptop, &two.owner);
    let stored = signed_document(http, "owner").await;
    let new = RecoveryKey::generate();
    let changed = moose_core::identity::change_recovery(
        &owner.identity,
        &stored,
        &owner.recovery,
        &new,
        now(),
    )
    .unwrap();
    let ahead = next_document(&owner.identity, &changed, |_| {}).unwrap();
    let renewing = Renewing::begin(http, token, ahead, "new").await;
    let taken = renewing.send(http, token, By::Recovery(&new)).await;
    assert_eq!(taken.status, 204, "{:?}", taken.body);
    let served = served_document(http, "owner").await;
    assert_eq!(served.recovery.sign_key, new.signing_key().public());
}

/// A write under way from a sign-in that the renewal ended comes too late.
#[tokio::test]
async fn a_write_waiting_on_a_renewal_from_an_ended_session_is_refused() {
    let two = Two::new().await;
    let http = &two.http;
    let off = [two.phone_key.public()];
    let next = without(http, "owner", &two.owner, &off).await;
    let renewing = Renewing::begin(http, &two.laptop, next, "new").await;
    let by = By::Password("owner", "pw");
    let body = renewing.body(renewing.proof(http, &two.laptop, by).await);
    // Pause the renewal after it locks the account, before it ends sessions.
    let mut hold = two.server.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM account_wraps WHERE name = 'owner' FOR UPDATE")
        .execute(&mut *hold)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM vault_versions WHERE name = 'owner' FOR UPDATE")
        .execute(&mut *hold)
        .await
        .unwrap();
    let renewing = tokio::spawn({
        let (http, token) = (spread(&two.server), two.laptop.clone());
        async move { send(&http, &token, body).await }
    });
    until_waiting(&two.server, 1).await;
    let writing = tokio::spawn({
        let (http, token) = (spread(&two.server), two.phone.clone());
        async move { vault_change(&http, &token, 1, &["the phone's"], &[]).await }
    });
    until_waiting(&two.server, 2).await;
    hold.commit().await.unwrap();
    assert_eq!(renewing.await.unwrap().status, 204);
    assert_eq!(writing.await.unwrap().status, 401);
    assert_eq!(vault_of(http, &two.laptop).await.1, VAULT.map(String::from));
}

/// A sign-in that took its ceremony as the password changed finds the
/// password it ran against gone.
#[tokio::test]
async fn a_sign_in_past_its_ceremony_as_the_account_is_renewed_makes_no_session() {
    let two = Two::new().await;
    let http = &two.http;
    let (started, state) = password_login_begun(http, "owner", "pw").await;
    let stored = signed_document(http, "owner").await;
    let renewing = Renewing::begin(http, &two.laptop, stored, "new").await;
    let by = By::Password("owner", "pw");
    let body = renewing.body(renewing.proof(http, &two.laptop, by).await);
    let mut hold = two.server.pool.begin().await.unwrap();
    let id = B64
        .decode(started.body["ceremony"].as_str().unwrap())
        .unwrap();
    sqlx::query("SELECT 1 FROM ceremonies WHERE id = $1 FOR UPDATE")
        .bind(&id)
        .execute(&mut *hold)
        .await
        .unwrap();
    let late = tokio::spawn({
        let http = spread(&two.server);
        async move { password_login_ended(&http, &started, state, "pw").await }
    });
    until_waiting(&two.server, 1).await;
    let renewing = tokio::spawn({
        let (http, token) = (spread(&two.server), two.laptop.clone());
        async move { send(&http, &token, body).await }
    });
    until_waiting(&two.server, 2).await;
    hold.commit().await.unwrap();
    assert_eq!(renewing.await.unwrap().status, 204);
    let late = late.await.unwrap();
    assert_eq!(late.status, 401, "{:?}", late.body);
    assert_eq!(sessions_of(&two.server, "owner").await, 2);
}
