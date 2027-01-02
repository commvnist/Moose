//! Accounts over HTTPS, as an app makes them, signs in to them, changes them
//! and renews them.

use super::*;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use moose_core::account::{Suite, VaultKey, kept, sign_in as signed_challenge};
use moose_core::address::Host;
use moose_core::chain::{Secrets as Traces, WayKind};
use moose_core::pieces::{NAME, SEALED};
use moose_core::secrets::{Secrets, seal_to_device};
use moose_core::ways::{WayOrder, password_way, vault_id};
use opaque_ke::{
    ClientLogin, ClientLoginFinishParameters, ClientRegistration,
    ClientRegistrationFinishParameters, CredentialResponse, RegistrationResponse,
    RegistrationUpload, ServerRegistration,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU32, Ordering};

pub struct Http {
    pub base: String,
    pub client: reqwest::Client,
    /// The client address a trusted proxy names for each request, if any.
    pub forwarded_for: Option<String>,
    /// Each request comes from another network, at a server behind a proxy:
    /// for a test that makes more than one network may.
    pub spread: bool,
}

#[derive(Debug)]
pub struct HttpReply {
    pub status: u16,
    pub body: Value,
}

impl HttpReply {
    pub fn code(&self) -> &str {
        self.body["code"].as_str().unwrap_or("")
    }

    /// The session or ticket it gave.
    pub fn token(&self) -> String {
        let token = self.body["token"].as_str();
        let token = token.or(self.body["ticket"].as_str());
        token.unwrap_or_else(|| panic!("{self:?}")).to_string()
    }
}

impl Http {
    pub fn new(server: &TestServer) -> Self {
        Self {
            base: format!("http://{}", server.addr),
            client: reqwest::Client::new(),
            forwarded_for: None,
            spread: false,
        }
    }

    /// Requests from many networks, for a test that makes more than one may.
    pub fn spread(server: &TestServer) -> Self {
        Self {
            spread: true,
            ..Self::new(server)
        }
    }

    pub async fn send(&self, mut request: reqwest::RequestBuilder) -> HttpReply {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let [_, _, a, b] = NEXT.fetch_add(1, Ordering::Relaxed).to_be_bytes();
        let spread = self.spread.then(|| format!("10.{a}.{b}.1"));
        if let Some(address) = spread.as_ref().or(self.forwarded_for.as_ref()) {
            request = request.header("x-forwarded-for", address);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        let text = response.text().await.unwrap();
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        HttpReply { status, body }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub async fn post(&self, path: &str, body: Value) -> HttpReply {
        self.send(self.client.post(self.url(path)).json(&body))
            .await
    }

    pub async fn get_as(&self, path: &str, token: &str) -> HttpReply {
        self.send(self.client.get(self.url(path)).bearer_auth(token))
            .await
    }

    pub async fn delete_as(&self, path: &str, token: &str) -> HttpReply {
        self.send(self.client.delete(self.url(path)).bearer_auth(token))
            .await
    }

    pub async fn put_as(&self, path: &str, token: &str, body: Value) -> HttpReply {
        let request = self.client.put(self.url(path));
        self.send(request.bearer_auth(token).json(&body)).await
    }

    pub async fn post_as(&self, path: &str, token: &str) -> HttpReply {
        self.send(self.client.post(self.url(path)).bearer_auth(token))
            .await
    }

    pub async fn post_json_as(&self, path: &str, token: &str, body: Value) -> HttpReply {
        let request = self.client.post(self.url(path));
        self.send(request.bearer_auth(token).json(&body)).await
    }
}

pub fn here() -> Host {
    Host::parse(DOMAIN).unwrap()
}

pub fn b64(bytes: impl AsRef<[u8]>) -> String {
    B64.encode(bytes)
}

pub fn key_of(device: &SigningKey) -> String {
    b64(device.public().to_vec())
}

fn bytes_of(value: &Value) -> Vec<u8> {
    B64.decode(value.as_str().unwrap()).unwrap()
}

fn with(mut body: Value, more: Value) -> Value {
    let more = more.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(more);
    body
}

// -- What an account keeps at its server -------------------------------------

/// What came to the server with an account's newest renewal, or its making.
#[derive(Clone)]
pub struct Kept {
    /// The registration's last message, from which the server makes the
    /// password's record.
    pub upload: Vec<u8>,
    pub password: Vec<u8>,
    pub recovery: Vec<u8>,
    /// For a recovery key that waits for its day.
    pub waiting: Option<Vec<u8>>,
}

impl Kept {
    pub fn record(&self) -> Vec<u8> {
        let upload = RegistrationUpload::<Suite>::deserialize(&self.upload).unwrap();
        ServerRegistration::<Suite>::finish(upload)
            .serialize()
            .to_vec()
    }

    pub fn wraps(&self) -> Value {
        let mut wraps = json!({ "password": b64(&self.password), "recovery": b64(&self.recovery) });
        if let Some(waiting) = &self.waiting {
            wraps["waiting"] = json!(b64(waiting));
        }
        wraps
    }

    fn traces(&self, secrets: &Secrets, vault: &VaultKey) -> Traces {
        Traces {
            seal_key: secrets.newest().seal_key(),
            vault_id: vault_id(vault),
            kept: kept(
                &self.record(),
                &self.password,
                &self.recovery,
                self.waiting.as_deref().unwrap_or_default(),
            ),
        }
    }
}

/// A password as it was registered: what the server gets, and what opens the
/// vault.
pub struct Entered {
    pub upload: Vec<u8>,
    pub export: Vec<u8>,
}

impl Entered {
    /// `vault` wrapped for this password and for `recovery`.
    fn keeps(&self, vault: &VaultKey, recovery: &PublicKey) -> Kept {
        Kept {
            upload: self.upload.clone(),
            password: vault.wrap_for_password(&self.export),
            recovery: vault.seal_to_recovery(recovery).unwrap(),
            waiting: None,
        }
    }

    /// Somebody new whose account is named `name` and made with this password
    /// at `at`.
    pub fn person(&self, name: &str, at: u64) -> Person {
        let mut person = Person::at(at);
        person.name = name.into();
        let kept = self.keeps(&person.vault, &person.recovery.signing_key().public());
        person.password = password_way(&self.export);
        let first = StepDraft::begin(at, |draft| {
            adding(draft, &person.device, "laptop", &person.secrets)
                .password(&person.password)
                .recovery(&person.recovery.signing_key())
                .secrets(&kept.traces(&person.secrets, &person.vault))
        });
        person.state = AccountState::begin(&first).unwrap();
        person.kept = Some(kept);
        person
    }
}

/// A piece that stands for a sealed one which holds `what`: as long as all
/// are, and always under the same name.
pub fn piece(what: &str) -> Value {
    let mut sealed = what.as_bytes().to_vec();
    sealed.resize(SEALED, 0);
    json!({ "name": piece_name(what), "sealed": b64(sealed) })
}

pub fn piece_name(what: &str) -> String {
    b64(&Sha256::digest(what)[..NAME])
}

/// What a new account's vault holds.
pub const FIRST_VAULT: &str = "the first vault";
/// What every renewal here puts into the vault.
pub const VAULT: [&str; 2] = ["lists under the new key", "names under the new key"];

/// The steps of `account` after the first `skip`, as a request carries them.
pub fn steps_of(person: &Person, skip: usize) -> String {
    b64(person.state.to_proto(skip).encode_to_vec())
}

/// `step` alone, as a request carries it.
pub fn one_step(account: PublicKey, step: &Signed) -> String {
    let given = pb::Account {
        account: account.to_vec(),
        steps: vec![step.clone()],
    };
    b64(given.encode_to_vec())
}

/// The account `person` has, as the app sends it that makes it.
pub fn new_account(person: &Person) -> Value {
    json!({
        "steps": steps_of(person, 0),
        "vault": [piece(FIRST_VAULT)],
        "wraps": person.kept.as_ref().unwrap().wraps(),
    })
}

/// The vault key of `person` sealed to each of `devices`.
pub fn sealed_to<'a>(
    person: &Person,
    devices: impl IntoIterator<Item = &'a PublicKey>,
) -> Map<String, Value> {
    let number = person.secrets.newest().number();
    let seal = |to| seal_to_device(&person.vault, number, &person.device, to).unwrap();
    let devices = devices.into_iter();
    devices
        .map(|to| (b64(to.to_vec()), json!(b64(seal(to)))))
        .collect()
}

// -- Making one -----------------------------------------------------------------

/// A registration under way: `name`'s account with this password.
pub struct Registering {
    pub name: String,
    pub ceremony: Value,
    pub entered: Entered,
}

/// What registering `password` here comes to, from the answer to `state`.
fn entered(state: ClientRegistration<Suite>, password: &str, started: &HttpReply) -> Entered {
    let response =
        RegistrationResponse::<Suite>::deserialize(&bytes_of(&started.body["response"])).unwrap();
    let finished = state
        .finish(
            &mut rand_core::OsRng,
            password.as_bytes(),
            response,
            ClientRegistrationFinishParameters::default(),
        )
        .unwrap();
    Entered {
        upload: finished.message.serialize().to_vec(),
        export: finished.export_key.to_vec(),
    }
}

fn entering(password: &str) -> (String, ClientRegistration<Suite>) {
    let begun = ClientRegistration::<Suite>::start(&mut rand_core::OsRng, password.as_bytes());
    let begun = begun.unwrap();
    (b64(begun.message.serialize()), begun.state)
}

impl Registering {
    /// Begins it, or hears why not.
    pub async fn begin(
        http: &Http,
        name: &str,
        password: &str,
        admission: Value,
    ) -> Result<Self, HttpReply> {
        let (request, state) = entering(password);
        let start = with(json!({ "name": name, "request": request }), admission);
        let started = http
            .post("/v1/account/password/register/start", start)
            .await;
        if started.status != 200 {
            return Err(started);
        }
        Ok(Self {
            name: name.to_lowercase(),
            entered: entered(state, password, &started),
            ceremony: started.body["ceremony"].clone(),
        })
    }

    pub fn person(&self) -> Person {
        self.entered.person(&self.name, now())
    }

    pub fn body(&self, account: Value) -> Value {
        json!({
            "ceremony": self.ceremony,
            "upload": b64(&self.entered.upload),
            "account": account,
        })
    }

    pub async fn finish(&self, http: &Http, account: Value) -> HttpReply {
        finish_registering(http, self.body(account)).await
    }
}

pub async fn finish_registering(http: &Http, body: Value) -> HttpReply {
    http.post("/v1/account/password/register/finish", body)
        .await
}

/// Somebody new makes an account, if they may.
pub async fn try_register(
    http: &Http,
    name: &str,
    password: &str,
    admission: Value,
) -> Result<(Person, String), HttpReply> {
    let registering = Registering::begin(http, name, password, admission).await?;
    let person = registering.person();
    let made = registering.finish(http, new_account(&person)).await;
    match made.status {
        200 => Ok((person, made.token())),
        _ => Err(made),
    }
}

/// Somebody new with an account, and the session of their device.
pub async fn register(
    http: &Http,
    name: &str,
    password: &str,
    admission: Value,
) -> (Person, String) {
    let made = try_register(http, name, password, admission).await;
    made.unwrap_or_else(|refused| panic!("{refused:?}"))
}

/// Why nobody new can make an account so.
pub async fn register_refused(
    http: &Http,
    name: &str,
    password: &str,
    admission: Value,
) -> HttpReply {
    let made = try_register(http, name, password, admission).await;
    made.err().expect("an account was made")
}

pub fn claim(server: &TestServer) -> Value {
    json!({ "claim_token": server.claim_token.clone().unwrap() })
}

pub fn invited(code: &[u8]) -> Value {
    json!({ "invite_code": b64(code) })
}

// -- Signing in -----------------------------------------------------------------

/// A challenge of the server and what it goes by.
pub async fn challenge(http: &Http) -> (Value, [u8; 32]) {
    let given = http.post("/v1/account/challenge", json!({})).await;
    assert_eq!(given.status, 200, "{given:?}");
    let challenge = bytes_of(&given.body["challenge"]).try_into().unwrap();
    (given.body["ceremony"].clone(), challenge)
}

/// What the person's device signs in with.
pub async fn shown(http: &Http, person: &Person) -> Value {
    let (ceremony, challenge) = challenge(http).await;
    let signature = signed_challenge(&person.device, &here(), &person.id(), &challenge);
    json!({
        "account": b64(person.id().to_vec()),
        "device_key": key_of(&person.device),
        "ceremony": ceremony,
        "signature": b64(signature),
    })
}

/// Signs the person's device in by its key.
pub async fn sign_in(http: &Http, person: &Person) -> HttpReply {
    http.post("/v1/account/session", shown(http, person).await)
        .await
}

/// The session of the person's device, signed in by its key.
pub async fn session(http: &Http, person: &Person) -> String {
    let made = sign_in(http, person).await;
    assert_eq!(made.status, 200, "{made:?}");
    made.token()
}

/// The status of a request by `token` that any session may make.
pub async fn me(http: &Http, token: &str) -> u16 {
    http.get_as("/v1/account/me", token).await.status
}

/// Starts a password sign-in, returning the start's reply and what the
/// device needs to finish it.
pub async fn password_login_begun(
    http: &Http,
    name: &str,
    password: &str,
) -> (HttpReply, ClientLogin<Suite>) {
    let begun = ClientLogin::<Suite>::start(&mut rand_core::OsRng, password.as_bytes()).unwrap();
    let start = json!({ "name": name, "request": b64(begun.message.serialize()) });
    let started = http.post("/v1/account/password/login/start", start).await;
    (started, begun.state)
}

/// Finishes it. A wrong password fails on the device, as OPAQUE does, before
/// anything is sent: the device then sends a finalization that isn't this
/// exchange's, so the server sees a failed attempt.
pub async fn password_login_ended(
    http: &Http,
    started: &HttpReply,
    state: ClientLogin<Suite>,
    password: &str,
) -> HttpReply {
    let response =
        CredentialResponse::<Suite>::deserialize(&bytes_of(&started.body["response"])).unwrap();
    let finished = state.finish(
        &mut rand_core::OsRng,
        password.as_bytes(),
        response,
        ClientLoginFinishParameters::default(),
    );
    let finalization = match finished {
        Ok(finished) => finished.message.serialize().to_vec(),
        Err(_) => other_finalization(),
    };
    let finish = json!({
        "ceremony": started.body["ceremony"],
        "finalization": b64(finalization),
    });
    http.post("/v1/account/password/login/finish", finish).await
}

/// Shows the password, which gives a ticket.
pub async fn password_login(http: &Http, name: &str, password: &str) -> HttpReply {
    let (started, state) = password_login_begun(http, name, password).await;
    if started.status != 200 {
        return started;
    }
    password_login_ended(http, &started, state, password).await
}

/// The finalization of some other successful exchange.
pub fn other_finalization() -> Vec<u8> {
    use opaque_ke::{ServerLogin, ServerLoginParameters, ServerSetup};
    let mut rng = rand_core::OsRng;
    let setup = ServerSetup::<Suite>::new(&mut rng);
    let reg = ClientRegistration::<Suite>::start(&mut rng, b"x").unwrap();
    let response = ServerRegistration::<Suite>::start(&setup, reg.message, b"x").unwrap();
    let upload = reg
        .state
        .finish(&mut rng, b"x", response.message, Default::default())
        .unwrap();
    let record = ServerRegistration::finish(upload.message);
    let login = ClientLogin::<Suite>::start(&mut rng, b"x").unwrap();
    let server = ServerLogin::start(
        &mut rng,
        &setup,
        Some(record),
        login.message,
        b"x",
        ServerLoginParameters::default(),
    )
    .unwrap();
    login
        .state
        .finish(&mut rng, b"x", server.message, Default::default())
        .unwrap()
        .message
        .serialize()
        .to_vec()
}

/// An order of one of the account's ways, over a fresh challenge.
pub async fn ordered(http: &Http, order: WayOrder, way: &SigningKey, account: &PublicKey) -> Value {
    let (ceremony, challenge) = challenge(http).await;
    let signature = order.sign(way, &here(), account, &challenge);
    json!({ "ceremony": ceremony, "signature": b64(signature) })
}

/// Shows `recovery` for the account named `name`, which gives a ticket.
pub async fn recovery_login(http: &Http, name: &str, recovery: &RecoveryKey) -> HttpReply {
    let way = recovery.signing_key();
    let order = ordered(http, WayOrder::SignIn, &way, &way.public()).await;
    let body = with(order, json!({ "name": name }));
    http.post("/v1/account/recovery/login", body).await
}

// -- Changing one ---------------------------------------------------------------

/// Sends `step` with the vault key sealed to `devices`.
pub async fn send_step(
    http: &Http,
    token: &str,
    account: PublicKey,
    step: &Signed,
    devices: Map<String, Value>,
) -> HttpReply {
    let body = json!({ "steps": one_step(account, step), "devices": devices });
    http.post_json_as("/v1/account/steps", token, body).await
}

/// Sends the newest step of `person`, which lets in `devices`.
pub async fn send_newest(
    http: &Http,
    token: &str,
    person: &Person,
    devices: &[PublicKey],
) -> HttpReply {
    let step = person.state.steps().last().unwrap().clone();
    send_step(http, token, person.id(), &step, sealed_to(person, devices)).await
}

/// The device signed in as `token` lets a new one in, which signs in.
pub async fn another_at(http: &Http, token: &str, person: &mut Person) -> (Person, String) {
    let new = person.another_device();
    let sent = send_newest(http, token, person, &[new.device.public()]).await;
    assert_eq!(sent.status, 204, "{sent:?}");
    let token = session(http, &new).await;
    (new, token)
}

/// A new device comes onto the account by the password alone: it adds itself
/// with the ticket that the password gives, and signs in. It knows the
/// account's secrets, as its vault tells them.
pub async fn come_by_password(
    http: &Http,
    name: &str,
    password: &str,
    person: &mut Person,
) -> (Person, String) {
    let ticket = password_login(http, name, password).await;
    assert_eq!(ticket.status, 200, "{ticket:?}");
    let new = adds_itself(person);
    let sent = send_newest(http, &ticket.token(), &new, &[new.device.public()]).await;
    assert_eq!(sent.status, 204, "{sent:?}");
    person.state = new.state.clone();
    let token = session(http, &new).await;
    (new, token)
}

/// The person at a new device that added itself by the password.
pub fn adds_itself(person: &Person) -> Person {
    let mut new = person.on(&SigningKey::generate());
    let way = same_key(&new.password);
    let step = new.draft(&new.device, Some(&way), |draft| {
        adding(draft, &new.device, "phone", &new.secrets)
    });
    new.take(step);
    new
}

/// A way into an account, for the steps that need one.
pub enum By {
    Password,
    Recovery,
}

impl By {
    fn way(&self, person: &Person) -> SigningKey {
        match self {
            By::Password => same_key(&person.password),
            By::Recovery => person.recovery.signing_key(),
        }
    }
}

/// A renewal made from how the account stood when it was begun.
pub struct Renewing {
    /// The person once it is taken.
    pub after: Person,
    pub step: Signed,
    pub ceremony: Value,
    pub base: i64,
    pub wraps: Value,
    pub devices: Map<String, Value>,
}

impl Renewing {
    /// Begins it at the person's device, with the password `password` from
    /// then on and what `change` adds to the step.
    pub async fn begin(
        http: &Http,
        token: &str,
        person: &Person,
        by: By,
        password: &str,
        change: impl FnOnce(StepDraft) -> StepDraft,
    ) -> Self {
        let way = by.way(person);
        Self::begin_by(http, token, person, &way, password, change).await
    }

    /// As [`Self::begin`], approved by `way`, whosever it is.
    pub async fn begin_by(
        http: &Http,
        token: &str,
        person: &Person,
        way: &SigningKey,
        password: &str,
        change: impl FnOnce(StepDraft) -> StepDraft,
    ) -> Self {
        Self::bringing(http, token, person, way, password, None, change).await
    }

    /// As [`Self::begin_by`], with the new recovery key `new`, if any.
    pub async fn bringing(
        http: &Http,
        token: &str,
        person: &Person,
        way: &SigningKey,
        password: &str,
        new: Option<&RecoveryKey>,
        change: impl FnOnce(StepDraft) -> StepDraft,
    ) -> Self {
        let (request, state) = entering(password);
        let start = json!({ "request": request });
        let started = http
            .post_json_as("/v1/account/renew/start", token, start)
            .await;
        assert_eq!(started.status, 200, "{started:?}");
        let entered = entered(state, password, &started);
        let base = http.get_as("/v1/account/vault", token).await.body["version"]
            .as_i64()
            .unwrap();
        let (after, step) = renewed_with(person, way, &entered, new, change);
        Self {
            wraps: after.kept.as_ref().unwrap().wraps(),
            devices: sealed_to(&after, after.state.devices().keys()),
            after,
            step,
            ceremony: started.body["ceremony"].clone(),
            base,
        }
    }

    pub fn body(&self) -> Value {
        json!({
            "ceremony": self.ceremony,
            "upload": b64(&self.after.kept.as_ref().unwrap().upload),
            "steps": one_step(self.after.id(), &self.step),
            "base": self.base,
            "pieces": VAULT.map(piece),
            "wraps": self.wraps,
            "devices": self.devices,
        })
    }

    pub async fn send(&self, http: &Http, token: &str) -> HttpReply {
        send_renewal(http, token, self.body()).await
    }
}

pub async fn send_renewal(http: &Http, token: &str, body: Value) -> HttpReply {
    http.post_json_as("/v1/account/renew", token, body).await
}

/// `person` with new secrets, a new vault key and the password `entered`, and
/// the step that says so. Where the rules refuse the step, their chain stays.
pub fn renewed(
    person: &Person,
    way: &SigningKey,
    entered: &Entered,
    change: impl FnOnce(StepDraft) -> StepDraft,
) -> (Person, Signed) {
    renewed_with(person, way, entered, None, change)
}

/// As [`renewed`], with the new recovery key `new`, if any: it counts at once
/// where the one before approves it, and waits where the password does.
fn renewed_with(
    person: &Person,
    way: &SigningKey,
    entered: &Entered,
    new: Option<&RecoveryKey>,
    change: impl FnOnce(StepDraft) -> StepDraft,
) -> (Person, Signed) {
    let mut after = person.clone();
    (after.secrets, after.vault) = (person.secrets.renewed(), VaultKey::generate());
    after.password = password_way(&entered.export);
    let recovery = person.state.way(WayKind::Recovery, now()).unwrap();
    let mut kept = entered.keeps(&after.vault, &recovery);
    if let Some(new) = new {
        let new = new.signing_key().public();
        let sealed = after.vault.seal_to_recovery(&new).unwrap();
        match way.public() == recovery {
            true => kept.recovery = sealed,
            false => kept.waiting = Some(sealed),
        }
    }
    let traces = kept.traces(&after.secrets, &after.vault);
    let step = person.draft(&person.device, Some(way), |draft| {
        let draft = change(draft).password(&after.password).secrets(&traces);
        match new {
            Some(new) => draft.recovery(&new.signing_key()),
            None => draft,
        }
    });
    if let Ok(state) = person.state.apply(&step) {
        after.state = state;
    }
    if let Some(new) = new.filter(|_| kept.waiting.is_none()) {
        after.recovery = RecoveryKey::parse(&new.to_display()).unwrap();
    }
    after.kept = Some(kept);
    (after, step)
}

/// A password registered with nobody, for a renewal that no server saw.
pub fn entered_alone(password: &str) -> Entered {
    let begun = ClientRegistration::<Suite>::start(&mut rand_core::OsRng, password.as_bytes());
    let begun = begun.unwrap();
    let setup = opaque_ke::ServerSetup::<Suite>::new(&mut rand_core::OsRng);
    let answer = ServerRegistration::<Suite>::start(&setup, begun.message, b"x").unwrap();
    let started = HttpReply {
        status: 200,
        body: json!({ "response": b64(answer.message.serialize()) }),
    };
    entered(begun.state, password, &started)
}

/// Takes `off` off the account of the person signed in as `token`, whose
/// password is `password` from then on.
pub async fn taking_off(
    http: &Http,
    token: &str,
    person: &mut Person,
    off: &[PublicKey],
    by: By,
    password: &str,
) -> HttpReply {
    let without = |draft| off.iter().fold(draft, StepDraft::remove);
    let renewing = Renewing::begin(http, token, person, by, password, without).await;
    let reply = renewing.send(http, token).await;
    if reply.status == 204 {
        *person = renewing.after;
    }
    reply
}

/// As [`taking_off`], which goes through.
pub async fn take_off(
    http: &Http,
    token: &str,
    person: &mut Person,
    off: &[PublicKey],
    password: &str,
) {
    let taken = taking_off(http, token, person, off, By::Password, password).await;
    assert_eq!(taken.status, 204, "{taken:?}");
}

/// Changes the password of the person signed in as `token`.
pub async fn change_password(http: &Http, token: &str, person: &mut Person, new: &str) {
    take_off(http, token, person, &[], new).await;
}

// -- What the server holds of one ---------------------------------------------------

/// The vault's version, and what its pieces stand for ([`piece`]).
pub async fn vault_of(http: &Http, token: &str) -> (i64, Vec<String>) {
    let listed = http.get_as("/v1/account/vault", token).await;
    assert_eq!(listed.status, 200, "{listed:?}");
    let pieces = listed.body["pieces"].as_array().unwrap().iter();
    let mut held: Vec<_> = pieces
        .map(|piece| {
            let what = String::from_utf8(bytes_of(&piece["sealed"])).unwrap();
            what.trim_end_matches('\0').to_string()
        })
        .collect();
    held.sort();
    (listed.body["version"].as_i64().unwrap(), held)
}

/// Changes the vault from its version `base`: puts a piece there for each of
/// `put`, and drops those of `drop`.
pub async fn vault_change(
    http: &Http,
    token: &str,
    base: i64,
    put: &[&str],
    drop: &[&str],
) -> HttpReply {
    let change = json!({
        "base": base,
        "put": put.iter().map(|what| piece(what)).collect::<Vec<_>>(),
        "drop": drop.iter().map(|what| piece_name(what)).collect::<Vec<_>>(),
    });
    http.post_json_as("/v1/account/vault", token, change).await
}

/// The chain anybody may read of `person`'s account.
pub async fn chain_of(http: &Http, person: &Person) -> AccountState {
    let id = b64(person.id().to_vec());
    let url = http.url(&format!("/.well-known/moose/account/{id}"));
    let answer = http.client.get(url).send().await.unwrap();
    assert_eq!(answer.status(), 200);
    let account = pb::Account::decode(answer.bytes().await.unwrap()).unwrap();
    AccountState::replay(&account.steps).unwrap()
}

/// Waits until `waiting` connections to this test's database wait on a
/// lock, so a test knows each side has reached the lock it holds for them.
pub async fn until_waiting(server: &TestServer, waiting: i64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let now: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity
             WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(&server.pool)
        .await
        .unwrap();
        if now >= waiting {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{now} of {waiting} waiting on a lock after 10 s"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// Every session of `name`.
pub async fn sessions_of(server: &TestServer, name: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM account_sessions WHERE name = $1")
        .bind(name)
        .fetch_one(&server.pool)
        .await
        .unwrap()
}

pub async fn sql(server: &TestServer, query: &'static str) {
    sqlx::raw_sql(query).execute(&server.pool).await.unwrap();
}

// -- After a restore ------------------------------------------------------------

/// What `person`'s newest renewal put at the server, with `pieces` in the
/// vault, as a device gives it back.
pub fn last_renewal(person: &Person, base: i64, pieces: &[&str]) -> Value {
    let kept = person.kept.as_ref().unwrap();
    json!({
        "record": b64(&kept.upload),
        "base": base,
        "pieces": pieces.iter().map(|what| piece(what)).collect::<Vec<_>>(),
        "wraps": kept.wraps(),
        "devices": sealed_to(person, person.state.devices().keys()),
    })
}

/// The person's device makes the account again at a server that lost it.
pub async fn made_again(http: &Http, person: &Person, admission: Value) -> HttpReply {
    let kept = person.kept.as_ref().unwrap();
    let made = json!({
        "steps": steps_of(person, 0),
        "vault": VAULT.map(piece),
        "wraps": kept.wraps(),
        "devices": sealed_to(person, person.state.devices().keys()),
    });
    let body = json!({ "name": person.name, "record": b64(&kept.upload), "made": made });
    let body = with(with(body, shown(http, person).await), admission);
    http.post("/v1/account/again", body).await
}
