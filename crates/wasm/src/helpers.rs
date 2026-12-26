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

/// A new request, made at `asked` (Unix seconds): JSON `{token, secret, key,
/// code, tie}`, the code for people alone, and the tie for this device.
#[wasm_bindgen]
pub fn helper_request(address: &str, asked: f64) -> Result<String, JsError> {
    let address = Address::parse(address).map_err(err)?;
    let token = random_bytes::<32>();
    let (secret, key) = helpers::request_key();
    let id = helpers::request_id(&token);
    let (code, tie) = helpers::new_code(&address, &id, &key, asked as i64);
    let made = json!({
        "token": b64(&token),
        "secret": b64(&secret),
        "key": b64(&key),
        "code": code,
        "tie": b64(tie.as_ref()),
    });
    Ok(made.to_string())
}

/// Whether `typed` has the form of a request's code.
#[wasm_bindgen]
pub fn helper_is_code(typed: &str) -> bool {
    helpers::is_code(typed)
}

/// The tie of the request `id`, made at `asked`, with `key` for the account
/// at `address`, where `typed` is its code; nothing where it isn't.
#[wasm_bindgen]
pub fn helper_tie(
    typed: &str,
    address: &str,
    id: &str,
    key: &str,
    asked: f64,
) -> Result<Option<String>, JsError> {
    let address = Address::parse(address).map_err(err)?;
    let tie = helpers::tie(typed, &address, &key32(id)?, &key32(key)?, asked as i64);
    Ok(tie.map(|tie| b64(tie.as_ref())))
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

/// The friend's share, kept `sealed` at the home, and the identity key of
/// the account's `owner` as they know it, sealed to the `key` of the request
/// with the `tie`.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn helper_pass(
    seed: &str,
    owner: &str,
    address: &str,
    set: &str,
    slot: u8,
    sealed: &str,
    tie: &str,
    key: &str,
) -> Result<String, JsError> {
    let owner = PublicKey::from_bytes(&unb64(owner)?).map_err(err)?;
    let address = Address::parse(address).map_err(err)?;
    let (own, set, sealed) = (signing_key(seed)?, set_id(set)?, unb64(sealed)?);
    let (tie, key) = (key32(tie)?, key32(key)?);
    let passed = helpers::pass_on(&own, &owner, &address, &set, slot, &sealed, &tie, &key);
    Ok(b64(&passed.map_err(err)?))
}

/// JSON `{recovery, identity}`: the recovery key, as shown to people, and the
/// identity key of the account it is of, from the `shares` (JSON, `[slot,
/// sealed]` each) passed on to the request with the `tie`, whose `secret`
/// this is. Where they don't give it, `{opened, differ}`: the slots of those
/// that open, and whether they are for different accounts.
#[wasm_bindgen]
pub fn helper_give_back(
    tie: &str,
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
    let tie = key32(tie)?;
    let (secret, set, boxes) = (key32(secret)?, set_id(set)?, unb64(boxes)?);
    let back = helpers::give_back(&secret, &address, &set, &tie, &shares, &boxes);
    let said = match back {
        Ok((recovery, identity)) => {
            json!({ "recovery": recovery.to_display(), "identity": b64(identity.as_bytes()) })
        }
        Err(short) => json!({ "opened": short.opened, "differ": short.differ }),
    };
    Ok(said.to_string())
}
