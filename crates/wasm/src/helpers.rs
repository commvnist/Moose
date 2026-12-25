//! Getting an account back through friends, for the web app: binary values
//! are unpadded base64url, slots plain numbers.

use moose_core::address::Address;
use moose_core::helpers::{self, HelperSet, SetId};
use moose_core::identity::RecoveryKey;
use moose_core::keys::{PublicKey, random_bytes};
use serde_json::json;
use wasm_bindgen::prelude::*;

use crate::{b64, err, key32, signing_key, unb64};

fn set_id(text: &str) -> Result<SetId, JsError> {
    unb64(text)?
        .try_into()
        .map_err(|_| JsError::new("expected 16 bytes"))
}

/// Has the friends with the identity keys `friends` (a JSON list) able to
/// give `recovery` back to the account of `seed` at `address`: JSON
/// `{set, digest, slots: [{token, answer_hash, answer, share}], boxes}`, as
/// the home takes it, with what the recovery key is to sign.
#[wasm_bindgen]
pub fn helper_set(
    seed: &str,
    address: &str,
    friends: &str,
    recovery: &str,
) -> Result<String, JsError> {
    let friends: Vec<String> = serde_json::from_str(friends).map_err(err)?;
    let friends = friends
        .iter()
        .map(|key| PublicKey::from_bytes(&unb64(key)?).map_err(err))
        .collect::<Result<Vec<_>, _>>()?;
    let address = Address::parse(address).map_err(err)?;
    let recovery = RecoveryKey::parse(recovery).map_err(err)?;
    let set = HelperSet::make(&signing_key(seed)?, &address, &friends, &recovery).map_err(err)?;
    let slots: Vec<_> = set
        .slots
        .iter()
        .map(|slot| {
            json!({
                "token": b64(&slot.token_hash),
                "answer_hash": b64(&slot.answer_hash),
                "answer": b64(&slot.answer),
                "share": b64(&slot.share),
            })
        })
        .collect();
    let made = json!({
        "set": b64(&set.id),
        "digest": b64(&set.digest()),
        "slots": slots,
        "boxes": b64(&set.boxes),
    });
    Ok(made.to_string())
}

/// What the recovery key is to sign to have `slot` of the set, or all of it,
/// dropped at once.
#[wasm_bindgen]
pub fn helper_drop_digest(set: &str, slot: Option<u8>) -> Result<String, JsError> {
    Ok(b64(&helpers::drop_digest(&set_id(set)?, slot)))
}

/// The token by which the friend with `seed` finds the set of the account of
/// `owner` at `address`.
#[wasm_bindgen]
pub fn helper_token(seed: &str, owner: &str, address: &str) -> Result<String, JsError> {
    let owner = PublicKey::from_bytes(&unb64(owner)?).map_err(err)?;
    let address = Address::parse(address).map_err(err)?;
    let token = helpers::token(&signing_key(seed)?, &owner, &owner, &address).map_err(err)?;
    Ok(b64(token.as_ref()))
}

/// A new request: JSON `{token, secret, key, code}`, the code for people.
#[wasm_bindgen]
pub fn helper_request(address: &str) -> Result<String, JsError> {
    let address = Address::parse(address).map_err(err)?;
    let token = random_bytes::<32>();
    let (secret, key) = helpers::request_key();
    let code = helpers::code(&address, &helpers::request_id(&token), &key);
    let made =
        json!({ "token": b64(&token), "secret": b64(&secret), "key": b64(&key), "code": code });
    Ok(made.to_string())
}

/// Whether `typed` is the code of the request `id` with `key` for the
/// account at `address`.
#[wasm_bindgen]
pub fn helper_is_code(typed: &str, address: &str, id: &str, key: &str) -> Result<bool, JsError> {
    let address = Address::parse(address).map_err(err)?;
    let code = helpers::code(&address, &key32(id)?, &key32(key)?);
    Ok(helpers::is_code(typed, &code))
}

/// The key every answer takes, from what the home keeps `sealed` for the
/// friend with `seed`.
#[wasm_bindgen]
pub fn helper_answer(
    seed: &str,
    address: &str,
    set: &str,
    slot: u8,
    sealed: &str,
) -> Result<String, JsError> {
    let address = Address::parse(address).map_err(err)?;
    let own = signing_key(seed)?;
    let key = helpers::open_answer(&own, &address, &set_id(set)?, slot, &unb64(sealed)?);
    Ok(b64(key.map_err(err)?.as_ref()))
}

/// The friend's share, kept `sealed` at the home, sealed to the `key` of the
/// request `id`.
#[wasm_bindgen]
pub fn helper_pass(
    seed: &str,
    address: &str,
    set: &str,
    slot: u8,
    sealed: &str,
    id: &str,
    key: &str,
) -> Result<String, JsError> {
    let address = Address::parse(address).map_err(err)?;
    let (own, set, sealed) = (signing_key(seed)?, set_id(set)?, unb64(sealed)?);
    let (id, key) = (key32(id)?, key32(key)?);
    let passed = helpers::pass_on(&own, &address, &set, slot, &sealed, &id, &key);
    Ok(b64(&passed.map_err(err)?))
}

/// The recovery key, as shown to people, from the `shares` (JSON, `[slot,
/// sealed]` each) passed on to the request of `token`, whose `secret` this
/// is.
#[wasm_bindgen]
pub fn helper_give_back(
    token: &str,
    secret: &str,
    address: &str,
    set: &str,
    shares: &str,
    boxes: &str,
) -> Result<String, JsError> {
    let address = Address::parse(address).map_err(err)?;
    let shares: Vec<(u8, String)> = serde_json::from_str(shares).map_err(err)?;
    let shares = shares
        .into_iter()
        .map(|(slot, sealed)| Ok((slot, unb64(&sealed)?)))
        .collect::<Result<Vec<_>, JsError>>()?;
    let id = helpers::request_id(&key32(token)?);
    let (secret, set, boxes) = (key32(secret)?, set_id(set)?, unb64(boxes)?);
    let back = helpers::give_back(&secret, &address, &set, &id, &shares, &boxes);
    Ok(back.map_err(err)?.to_display())
}
