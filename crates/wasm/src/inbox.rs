//! Inbox items for the app: sealing those it puts into somebody's inbox and
//! opening those its own inbox holds.
//!
//! Space ids are 63-bit, past what a JavaScript number holds exactly, so
//! they cross as decimal strings.

use moose_core::inbox::{Invite, Kind, open_item, seal_item};
use moose_core::keys::{PublicKey, Signer};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::account::state_of;
use crate::{b64, err, hex, key32, public_key, secrets_of, signing_key, unb64};

pub(crate) fn space_kind(kind: &str) -> Result<pb::SpaceKind, JsError> {
    match kind {
        "direct" => Ok(pb::SpaceKind::Direct),
        "group" => Ok(pb::SpaceKind::Group),
        _ => Err(JsError::new("a conversation is direct or group")),
    }
}

/// The conversation an invite is to, as the app writes it: `{space, root,
/// inviteCode, namesKey, title}`, `namesKey` null where it has none.
pub(crate) fn invite_of(invite: &Value) -> Result<Invite, JsError> {
    let text = |name: &str| invite[name].as_str().ok_or_else(|| JsError::new(name));
    Ok(Invite {
        space: text("space")?.parse().map_err(|_| JsError::new("space"))?,
        root: key32(text("root")?)?,
        code: unb64(text("inviteCode")?)?,
        names_key: invite["namesKey"].as_str().map(key32).transpose()?,
        title: text("title")?.to_owned(),
    })
}

pub(crate) fn invite_json(invite: &Invite) -> Value {
    json!({
        "space": invite.space.to_string(),
        "root": b64(&invite.root),
        "inviteCode": b64(&invite.code),
        "namesKey": invite.names_key.map(|key| b64(&key)),
        "title": invite.title,
    })
}

/// An item for the inbox of `recipient` (an account with its steps, as the
/// server last gave it), from this device, `device_seed`, of the account `id`,
/// sent now. `name` is what the sender is called and `invite` the conversation
/// of the two ([`invite_of`]); without one the item asks to be friends. Returns
/// it sealed, base64url.
#[wasm_bindgen]
pub fn inbox_item(
    id: &str,
    device_seed: &str,
    recipient: &str,
    now_ms: f64,
    name: &str,
    invite: Option<String>,
) -> Result<String, JsError> {
    let device = signing_key(device_seed)?;
    let signer = Signer {
        account: public_key(id)?,
        device: &device,
    };
    let kind = match invite {
        Some(invite) => Kind::Invite(invite_of(&serde_json::from_str(&invite).map_err(err)?)?),
        None => Kind::Friend,
    };
    let sent_at = (now_ms / 1000.0) as u64;
    let sealed = seal_item(signer, &state_of(recipient)?, sent_at, name, &kind)
        .ok_or_else(|| JsError::new("Nothing can be sent to this account."))?;
    Ok(b64(&sealed))
}

/// An item from the inbox listing (base64url) as JSON: `{sender, senderHex,
/// device, sentAt, name, invite}`, `sender` the id of an account and `invite` as
/// [`invite_of`] takes it, null where it asks to be friends. Null where it isn't
/// for the account `own` of `secrets`, or says what no honest app does. Only
/// `device` signed it: that it is the sender's is for [`inbox_item_is_by`] to
/// say, and until then the item counts for nothing.
#[wasm_bindgen]
pub fn open_inbox_item(sealed: &str, own: &str, secrets: &str) -> Result<String, JsError> {
    let (own, secrets) = (public_key(own)?, secrets_of(secrets)?);
    let item = open_item(&secrets, &own, &unb64(sealed)?).map(|item| {
        json!({
            "sender": b64(item.sender.as_bytes()),
            "senderHex": hex(&item.sender),
            "device": b64(item.device.as_bytes()),
            "sentAt": item.sent_at,
            "name": item.name,
            "invite": match &item.kind {
                Kind::Friend => Value::Null,
                Kind::Invite(invite) => invite_json(invite),
            },
        })
    });
    Ok(json!(item).to_string())
}

/// Whether `item`, as [`open_inbox_item`] gave it, is by a device that its
/// sender's `account` lists, whose newest steps the caller asked the server for.
/// An account dated ahead of `now_ms` shows nothing.
#[wasm_bindgen]
pub fn inbox_item_is_by(item: &str, account: &str, now_ms: f64) -> Result<bool, JsError> {
    let item: Value = serde_json::from_str(item).map_err(err)?;
    let key = |name: &str| public_key(item[name].as_str().unwrap_or_default());
    let account = state_of(account)?;
    Ok(!account.ahead_of((now_ms / 1000.0) as u64)
        && *account.account() == key("sender")?
        && account.device(&key("device")?).is_some())
}

/// Whether `answer` to `asked`, one of what [`crate::Session::moved_to`] gave
/// for `moved`, shows that the server is at the new address.
#[wasm_bindgen]
pub fn is_there(moved: &[u8], asked: &[u8], answer: &[u8]) -> bool {
    let (Ok(moved), Ok(asked), Ok(answer)) = (
        pb::Moved::decode(moved),
        pb::HoldsAsked::decode(asked),
        Signed::decode(answer),
    ) else {
        return false;
    };
    moose_core::community::address::is_there(&moved, &asked, &answer)
}

/// Where a closed server says that it went, by its own word alone.
#[wasm_bindgen]
pub fn says_it_moved(moved: &[u8]) -> Option<String> {
    moose_core::community::address::says(&pb::Moved::decode(moved).ok()?)
}

/// A server card as `/.well-known/moose/server` serves it, signed by the
/// key it gives, as JSON `{domain, key, keyMadeAt}`: the server's name, its key and
/// when it was made (Unix seconds; 0 where it doesn't say).
#[wasm_bindgen]
pub fn server_card(card: &[u8]) -> Result<String, JsError> {
    use moose_core::keys::Purpose;
    let signed = Signed::decode(card).map_err(err)?;
    let body = pb::ServerCard::decode(signed.body.as_slice()).map_err(err)?;
    let key = PublicKey::from_bytes(&body.server_key).map_err(err)?;
    key.verify(Purpose::ServerCard, &signed).map_err(err)?;
    Ok(json!({
        "domain": body.domain,
        "key": b64(&body.server_key),
        "keyMadeAt": body.key_made_at,
    })
    .to_string())
}
