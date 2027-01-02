//! Accounts for the app: making one, each step of its chain, reading one, and
//! what its devices and ways sign for its home.
//!
//! An account crosses as the `Account` message (base64url), which the server
//! takes and gives: its id and its steps, all of them unless said otherwise. A
//! step crosses the same way, as an `Account` of that one step. Keys and ids
//! are base64url.
//!
//! A way is the password (`exportKey`, the OPAQUE export key of a sign-in or a
//! registration) or the recovery key (`recovery`, as shown or typed); a function
//! that takes both wants one of them.

use moose_client::{Took, offered};
use moose_core::account::{self, VaultKey};
use moose_core::address::Host;
use moose_core::chain::{
    self, AccountState, Device, StepDraft, StepError, WayKind, consent as consent_of,
};
use moose_core::details::Details;
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::recovery::RecoveryKey;
use moose_core::secrets::Secrets;
use moose_core::ways::{self, WayOrder};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, DeviceKind, Signed};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::{b64, err, hex, key32, public_key, secrets_of, signing_key, unb64};

pub(crate) fn steps_of(account: &str) -> Result<pb::Account, JsError> {
    pb::Account::decode(unb64(account)?.as_slice()).map_err(err)
}

/// The account that `account`, with all its steps, is.
pub(crate) fn state_of(account: &str) -> Result<AccountState, JsError> {
    let given = steps_of(account)?;
    let state = AccountState::replay(&given.steps).map_err(err)?;
    if given.account != state.account().as_bytes() {
        return Err(JsError::new("the steps are another account's"));
    }
    Ok(state)
}

pub(crate) fn encoded(state: &AccountState) -> String {
    b64(&state.to_proto(0).encode_to_vec())
}

fn seconds(now_ms: f64) -> u64 {
    (now_ms / 1000.0) as u64
}

fn parsed(given: &str) -> Result<Value, JsError> {
    serde_json::from_str(given).map_err(err)
}

fn said<'a>(given: &'a Value, name: &str) -> Result<&'a str, JsError> {
    let text = given[name].as_str();
    text.ok_or_else(|| JsError::new(&format!("{name} is missing")))
}

/// The one of both ways that is given.
pub(crate) fn way_of(
    export_key: Option<&str>,
    recovery: Option<&str>,
) -> Result<SigningKey, JsError> {
    match (export_key, recovery) {
        (Some(key), None) => Ok(ways::password_way(&unb64(key)?)),
        (None, Some(key)) => {
            let key = RecoveryKey::parse(key).map_err(|_| wrong_recovery())?;
            Ok(key.signing_key())
        }
        _ => Err(JsError::new("one way, the password or the recovery key")),
    }
}

fn wrong_recovery() -> JsError {
    JsError::new("That isn't your recovery key.")
}

/// A device as a step adds it: what the account's own devices know of it is
/// sealed by the newest of `secrets`.
struct Added {
    key: PublicKey,
    consent: Vec<u8>,
    sealed: Vec<u8>,
    kind: DeviceKind,
}

impl Added {
    /// From `{label, browser, startedFrom?}`.
    fn new(
        key: PublicKey,
        consent: Vec<u8>,
        secrets: &Secrets,
        given: &Value,
        now: u64,
    ) -> Result<Self, JsError> {
        let details = Details {
            label: said(given, "label")?.to_owned(),
            added_at: now,
            started_from: given["startedFrom"].as_u64(),
        };
        Ok(Self {
            key,
            consent,
            sealed: details.seal(secrets, &key),
            kind: match given["browser"].as_bool() {
                Some(true) => DeviceKind::Browser,
                _ => DeviceKind::App,
            },
        })
    }

    fn into(self, draft: StepDraft) -> StepDraft {
        draft.add(&self.key, self.consent, self.sealed, self.kind)
    }
}

/// `step` after `state`, where the rules take it: `{step, account}`, the step
/// for the server and the account with it.
fn taken(state: &AccountState, step: Signed) -> Result<Value, JsError> {
    let next = state.apply(&step).map_err(|e| match e {
        StepError::UnknownWay => JsError::new("That isn't the account's password or recovery key."),
        other => err(other),
    })?;
    let alone = next.to_proto(next.number() as usize);
    Ok(json!({
        "step": b64(&alone.encode_to_vec()),
        "account": encoded(&next),
    }))
}

// -- A new account ------------------------------------------------------------

/// A new account with this device as its first. `given` is JSON `{loginName,
/// displayName, label, browser, vaultKey, exportKey, upload, wrapped}`: the
/// last three from [`crate::PasswordRegistration::finish`], which took
/// `vaultKey`. Returns JSON: `account`, `id`, `secrets`, `deviceSeed`,
/// `recovery` (the recovery key to show for saving) and `wraps: {password,
/// recovery}`, for the server.
#[wasm_bindgen]
pub fn new_account(given: &str, now_ms: f64) -> Result<String, JsError> {
    let given = parsed(given)?;
    let now = seconds(now_ms);
    let (device, recovery) = (SigningKey::generate(), RecoveryKey::generate());
    let secrets = Secrets::generate();
    let vault = VaultKey::from_bytes(key32(said(&given, "vaultKey")?)?);
    let password = ways::password_way(&unb64(said(&given, "exportKey")?)?);
    let wrapped = unb64(said(&given, "wrapped")?)?;
    let sealed = sealed_to(&vault, &recovery.signing_key().public())?;
    let kept = account::kept(&unb64(said(&given, "upload")?)?, &wrapped, &sealed, &[]);
    let (login, display) = (said(&given, "loginName")?, said(&given, "displayName")?);
    let mut added = Added::new(device.public(), Vec::new(), &secrets, &given, now)?;
    let first = StepDraft::begin(now, |draft| {
        added.consent = consent_of(draft.account(), &device);
        added
            .into(draft)
            .password(&password)
            .recovery(&recovery.signing_key())
            .secrets(&traces(&secrets, &vault, kept))
            .login_name(login)
            .display_name(display)
    });
    let state = AccountState::begin(&first).map_err(err)?;
    Ok(json!({
        "account": encoded(&state),
        "id": b64(state.account().as_bytes()),
        "secrets": b64(&secrets.to_bytes()),
        "deviceSeed": b64(&device.to_seed()),
        "recovery": recovery.to_display(),
        "wraps": { "password": b64(&wrapped), "recovery": b64(&sealed) },
    })
    .to_string())
}

fn sealed_to(vault: &VaultKey, recovery: &PublicKey) -> Result<Vec<u8>, JsError> {
    let sealed = vault.seal_to_recovery(recovery);
    sealed.ok_or_else(|| JsError::new("nothing can be sealed to this recovery key"))
}

fn traces(secrets: &Secrets, vault: &VaultKey, kept: [u8; 32]) -> chain::Secrets {
    chain::Secrets {
        seal_key: secrets.newest().seal_key(),
        vault_id: ways::vault_id(vault),
        kept,
    }
}

// -- Steps ---------------------------------------------------------------------

/// The new device's word that it is to be the account `id`'s: what
/// [`let_in_step`] needs of it.
#[wasm_bindgen]
pub fn consent(device_seed: &str, id: &str) -> Result<String, JsError> {
    Ok(b64(&consent_of(
        &public_key(id)?,
        &signing_key(device_seed)?,
    )))
}

/// The step by which this device, `device_seed`, lets another in. `given` is
/// JSON `{device, consent, label, browser, startedFrom?}`: its key, its
/// [`consent`], its name, whether it is a browser's, and the counter of the
/// saved lists it is given. Returns JSON `{step, account}`: the step for the
/// server, and the account with it.
#[wasm_bindgen]
pub fn let_in_step(
    account: &str,
    device_seed: &str,
    secrets: &str,
    given: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let (state, given, now) = (state_of(account)?, parsed(given)?, seconds(now_ms));
    let key = public_key(said(&given, "device")?)?;
    let consent = unb64(said(&given, "consent")?)?;
    let added = Added::new(key, consent, &secrets_of(secrets)?, &given, now)?;
    let step = added.into(StepDraft::after(&state, now));
    let step = step.sign(&signing_key(device_seed)?);
    Ok(taken(&state, step)?.to_string())
}

/// The step by which this new device, `device_seed`, adds itself, approved by a
/// way. `given` is JSON `{label, browser, startedFrom?}`. Returns as
/// [`let_in_step`].
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn come_in_step(
    account: &str,
    device_seed: &str,
    secrets: &str,
    export_key: Option<String>,
    recovery: Option<String>,
    given: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let (state, given, now) = (state_of(account)?, parsed(given)?, seconds(now_ms));
    let way = way_of(export_key.as_deref(), recovery.as_deref())?;
    let device = signing_key(device_seed)?;
    let consent = consent_of(state.account(), &device);
    let added = Added::new(device.public(), consent, &secrets_of(secrets)?, &given, now)?;
    let step = added.into(StepDraft::after(&state, now));
    Ok(taken(&state, step.sign_with(&device, &way))?.to_string())
}

/// The step by which this device signs out of the account for good. Returns as
/// [`let_in_step`].
#[wasm_bindgen]
pub fn sign_out_step(account: &str, device_seed: &str, now_ms: f64) -> Result<String, JsError> {
    let (state, device) = (state_of(account)?, signing_key(device_seed)?);
    let step = StepDraft::after(&state, seconds(now_ms)).remove(&device.public());
    Ok(taken(&state, step.sign(&device))?.to_string())
}

/// The step that shows the account as `name`, 1 to 64 characters, trimmed.
/// Returns as [`let_in_step`].
#[wasm_bindgen]
pub fn name_step(
    account: &str,
    device_seed: &str,
    name: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(JsError::new("A display name has 1 to 64 characters."));
    }
    let state = state_of(account)?;
    let step = StepDraft::after(&state, seconds(now_ms)).display_name(name);
    Ok(taken(&state, step.sign(&signing_key(device_seed)?))?.to_string())
}

/// A renewal by this device: a new password and new secrets, without the
/// devices taken off. `given` is JSON:
///
/// - `approveExportKey` or `approveRecovery`: the way that approves it.
/// - `remove`: the keys of the devices taken off.
/// - `vaultKey` (the new one), `exportKey`, `upload`, `wrapped`: of the new
///   password, from [`crate::PasswordRegistration::finish`], which took
///   `vaultKey`.
/// - `newRecovery`, optional: a new recovery key as shown
///   ([`crate::new_recovery_key`]). Approved by the password, it waits for its
///   day ([`read_account`]'s `waiting`).
/// - `comesIn: {label, browser, startedFrom?}`, optional: this device is new and
///   adds itself with the same step.
///
/// Returns JSON `{step, account, secrets, wraps: {password, recovery,
/// waiting?}, devices}`: as [`let_in_step`], the account's secrets from here
/// on, and for the server the new vault key as each way opens it and, by device
/// key, sealed to each device the account lists then.
#[wasm_bindgen]
pub fn renewal_step(
    account: &str,
    device_seed: &str,
    secrets: &str,
    given: &str,
    now_ms: f64,
) -> Result<String, JsError> {
    let (state, given, now) = (state_of(account)?, parsed(given)?, seconds(now_ms));
    let device = signing_key(device_seed)?;
    let approver = way_of(
        given["approveExportKey"].as_str(),
        given["approveRecovery"].as_str(),
    )?;
    let secrets = secrets_of(secrets)?.renewed();
    let vault = VaultKey::from_bytes(key32(said(&given, "vaultKey")?)?);
    let password = ways::password_way(&unb64(said(&given, "exportKey")?)?);
    let recovery = match given["newRecovery"].as_str() {
        Some(key) => Some(RecoveryKey::parse(key).map_err(err)?.signing_key()),
        None => None,
    };
    let off = given["remove"].as_array().into_iter().flatten();
    let off = off
        .map(|key| public_key(key.as_str().unwrap_or_default()))
        .collect::<Result<Vec<_>, _>>()?;
    let draft = |kept: [u8; 32]| -> Result<Signed, JsError> {
        let mut draft = StepDraft::after(&state, now)
            .password(&password)
            .secrets(&traces(&secrets, &vault, kept));
        draft = off.iter().fold(draft, StepDraft::remove);
        if let Some(recovery) = &recovery {
            draft = draft.recovery(recovery);
        }
        if given["comesIn"].is_object() {
            let consent = consent_of(state.account(), &device);
            let new = &given["comesIn"];
            draft = Added::new(device.public(), consent, &secrets, new, now)?.into(draft);
        }
        Ok(draft.sign_with(&device, &approver))
    };

    // The step says what both recovery keys open, and it says itself which ones
    // count after it.
    let next = taken(&state, draft([0; 32])?)?;
    let next = state_of(said(&next, "account")?)?;
    let at = next.made_at();
    let counts = next.way(WayKind::Recovery, at);
    let counts = counts.ok_or_else(|| JsError::new("the account has no recovery key"))?;
    let (wrapped, sealed) = (
        unb64(said(&given, "wrapped")?)?,
        sealed_to(&vault, &counts)?,
    );
    let waiting = match next.waiting(at) {
        Some(waiting) => Some(sealed_to(&vault, &waiting.key)?),
        None => None,
    };
    let kept = account::kept(
        &unb64(said(&given, "upload")?)?,
        &wrapped,
        &sealed,
        waiting.as_deref().unwrap_or_default(),
    );

    let mut made = taken(&state, draft(kept)?)?;
    let number = secrets.newest().number();
    let mut devices = serde_json::Map::new();
    for to in next.devices().keys() {
        let sealed = moose_core::secrets::seal_to_device(&vault, number, &device, to);
        let sealed =
            sealed.ok_or_else(|| JsError::new("nothing can be sealed to one of the devices"))?;
        devices.insert(b64(to.as_bytes()), json!(b64(&sealed)));
    }
    made["secrets"] = json!(b64(&secrets.to_bytes()));
    made["devices"] = Value::Object(devices);
    made["wraps"] = json!({ "password": b64(&wrapped), "recovery": b64(&sealed) });
    if let Some(waiting) = waiting {
        made["wraps"]["waiting"] = json!(b64(&waiting));
    }
    Ok(made.to_string())
}

// -- Reading one ----------------------------------------------------------------

fn kind_name(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Browser => "browser",
        DeviceKind::Bot => "bot",
        DeviceKind::App | DeviceKind::Unspecified => "app",
    }
}

fn key_json(key: &[u8]) -> Value {
    match key {
        [] => Value::Null,
        key => json!(b64(key)),
    }
}

/// Every device the account ever had, oldest first, with what `secrets` open.
fn devices_json(state: &AccountState, secrets: Option<&Secrets>) -> Vec<Value> {
    let mut all: Vec<(PublicKey, Value)> = Vec::new();
    for step in state.steps() {
        let Ok(step) = pb::AccountStep::decode(step.body.as_slice()) else {
            continue;
        };
        for device in &step.add {
            let Ok(key) = PublicKey::from_bytes(&device.key) else {
                continue;
            };
            let details = secrets.and_then(|s| Details::open(s, &key, &device.sealed));
            let by = state.device(&key).and_then(|d: &Device| d.let_in_by);
            all.push((
                key,
                json!({
                    "device": b64(key.as_bytes()),
                    "label": details.as_ref().map(|d| d.label.clone()),
                    "startedFrom": details.as_ref().and_then(|d| d.started_from),
                    "kind": kind_name(device.kind()),
                    "addedAt": step.made_at,
                    "letInBy": by.map(|by| b64(by.as_bytes())),
                    "gone": null,
                }),
            ));
        }
        for key in &step.remove {
            if let Some((_, device)) = all.iter_mut().find(|(k, _)| k.as_bytes() == &key[..]) {
                device["gone"] = json!({ "at": step.made_at, "by": key_json(&step.signer) });
            }
        }
    }
    all.into_iter().map(|(_, device)| device).collect()
}

/// What an account says, as JSON:
///
/// - `id`, `hex` (the id as members are named in a [`crate::Session`]),
///   `number` and `head` (of its newest step), `madeAt`, `loginName`,
///   `displayName`, `bot`.
/// - `devices`: every one it ever had, `[{device, label, startedFrom, kind:
///   "app" | "browser" | "bot", addedAt, letInBy, gone}]`. `gone` is null for
///   one it lists, else `{at, by}`; `letInBy` null for the first, for one that
///   came in by a way and for one that is gone; `label` and `startedFrom` null
///   without the account's `secrets`.
/// - `ways: {password, recovery}`: the public keys of the ways that count at
///   `now_ms`.
/// - `waiting`: a recovery key that doesn't count yet, `{key, by, since, due}`,
///   or null.
/// - `owesRenewal`: a device that knows the secrets signed out.
/// - `vaultId`, `kept`: of the vault key that is right and what the server keeps
///   beside it ([`vault_id`], [`kept`]), null for a bot.
/// - `ahead`: its steps are dated ahead of `now_ms`, and it must not be taken.
///
/// Times are Unix seconds. Fails where a step doesn't hold.
#[wasm_bindgen]
pub fn read_account(
    account: &str,
    secrets: Option<String>,
    now_ms: f64,
) -> Result<String, JsError> {
    let (state, now) = (state_of(account)?, seconds(now_ms));
    let secrets = secrets.map(|s| secrets_of(&s)).transpose()?;
    let way = |kind| state.way(kind, now).map(|key| b64(key.as_bytes()));
    let traces = state.secrets();
    Ok(json!({
        "id": b64(state.account().as_bytes()),
        "hex": hex(state.account()),
        "number": state.number(),
        "head": b64(state.head()),
        "madeAt": state.made_at(),
        "loginName": state.login_name(),
        "displayName": state.display_name(),
        "bot": state.is_bot(),
        "devices": devices_json(&state, secrets.as_ref()),
        "ways": {
            "password": way(WayKind::Password),
            "recovery": way(WayKind::Recovery),
        },
        "waiting": state.waiting(now).map(|w| json!({
            "key": b64(w.key.as_bytes()),
            "by": b64(w.by.as_bytes()),
            "since": w.since,
            "due": w.due(),
        })),
        "owesRenewal": state.owes_renewal(),
        "vaultId": traces.map(|s| b64(&s.vault_id)),
        "kept": traces.map(|s| b64(&s.kept)),
        "ahead": state.ahead_of(now),
    })
    .to_string())
}

/// The devices that `device` let in, and those let in by them, as a JSON list
/// of keys.
#[wasm_bindgen]
pub fn let_in_by(account: &str, device: &str) -> Result<String, JsError> {
    let all = state_of(account)?.let_in_by(&public_key(device)?);
    let all: Vec<String> = all.iter().map(|key| b64(key.as_bytes())).collect();
    Ok(json!(all).to_string())
}

/// What the account `other` is to who holds `held`: JSON `{is, account?}`.
///
/// - `"known"`: nothing new. `"older"`: it gives way to the one held.
/// - `"newer"`: it goes on from the one held; `"replaces"`: a renewal takes the
///   place of its last steps. `account` is what is held from here on.
/// - `"parted"`: it went another way and neither gives way. It isn't followed.
/// - `"ahead"`: dated ahead of `now_ms`; it isn't taken.
/// - `"wrong"`: it doesn't hold, or is another account's.
///
/// `other` may begin with a later step, if the one held reaches up to there.
#[wasm_bindgen]
pub fn offer_account(held: &str, other: &str, now_ms: f64) -> Result<String, JsError> {
    let (held, other) = (state_of(held)?, steps_of(other)?);
    if other.account != held.account().as_bytes() {
        return Ok(json!({"is": "wrong"}).to_string());
    }
    Ok(took_json(&held, offered(&held, &other.steps, seconds(now_ms))).to_string())
}

pub(crate) fn took_json(held: &AccountState, took: Took) -> Value {
    match took {
        Took::Known => json!({"is": "known"}),
        Took::Older => json!({"is": "older"}),
        Took::Parted => json!({"is": "parted"}),
        Took::Ahead => json!({"is": "ahead"}),
        Took::Wrong => json!({"is": "wrong"}),
        Took::Newer(next) => json!({
            "is": match next.reaches(held.number(), held.head()) {
                true => "newer",
                false => "replaces",
            },
            "account": encoded(&next),
        }),
    }
}

/// Whether the step `number` of `account` is the one with the hash `head`: a new
/// device checks by it that the account it was given goes as far as the device
/// that lets it in said.
#[wasm_bindgen]
pub fn account_reaches(account: &str, number: u32, head: &str) -> Result<bool, JsError> {
    Ok(state_of(account)?.reaches(number, &key32(head)?))
}

// -- What devices and ways sign ---------------------------------------------------

fn challenge_of(challenge: &str) -> Result<[u8; 32], JsError> {
    key32(challenge)
}

/// This device's answer to `challenge`, to sign in to the account `id` at its
/// home, whose domain is `host`.
#[wasm_bindgen]
pub fn sign_in(
    device_seed: &str,
    host: &str,
    id: &str,
    challenge: &str,
) -> Result<String, JsError> {
    Ok(b64(&account::sign_in(
        &signing_key(device_seed)?,
        &Host::parse(host).map_err(err)?,
        &public_key(id)?,
        &challenge_of(challenge)?,
    )))
}

/// The order `order` of a way for the account `id` at `host`, in answer to
/// `challenge`: `"sign-in"`, which lets a new device read what it needs to add
/// itself, or `"delete"`, which deletes the account.
#[wasm_bindgen]
pub fn way_order(
    export_key: Option<String>,
    recovery: Option<String>,
    host: &str,
    order: &str,
    id: &str,
    challenge: &str,
) -> Result<String, JsError> {
    let way = way_of(export_key.as_deref(), recovery.as_deref())?;
    let order = match order {
        "sign-in" => WayOrder::SignIn,
        "delete" => WayOrder::Delete,
        _ => return Err(JsError::new("no such order")),
    };
    let host = Host::parse(host).map_err(err)?;
    Ok(b64(&order.sign(
        &way,
        &host,
        &public_key(id)?,
        &challenge_of(challenge)?,
    )))
}

/// The public key of a way, as [`read_account`]'s `ways` name it.
#[wasm_bindgen]
pub fn way_public(export_key: Option<String>, recovery: Option<String>) -> Result<String, JsError> {
    let way = way_of(export_key.as_deref(), recovery.as_deref())?;
    Ok(b64(way.public().as_bytes()))
}

/// What the account says of the vault key that is right
/// ([`read_account`]'s `vaultId`): any other opens nothing of it.
#[wasm_bindgen]
pub fn vault_id(vault_key: &str) -> Result<String, JsError> {
    Ok(b64(&ways::vault_id(&VaultKey::from_bytes(key32(
        vault_key,
    )?))))
}

/// What the account says of the password's record (`upload`) and the vault key
/// as each way opens it ([`read_account`]'s `kept`). `waiting` is empty where no
/// recovery key waits.
#[wasm_bindgen]
pub fn kept(
    upload: &str,
    password: &str,
    recovery: &str,
    waiting: &str,
) -> Result<String, JsError> {
    Ok(b64(&account::kept(
        &unb64(upload)?,
        &unb64(password)?,
        &unb64(recovery)?,
        &unb64(waiting)?,
    )))
}

/// The vault key sealed to the recovery key whose public key is `recovery`.
#[wasm_bindgen]
pub fn wrap_for_recovery(vault_key: &str, recovery: &str) -> Result<String, JsError> {
    let vault = VaultKey::from_bytes(key32(vault_key)?);
    Ok(b64(&sealed_to(&vault, &public_key(recovery)?)?))
}

#[cfg(test)]
pub(crate) mod tests;
