//! Inbox items for the app: signing those it posts to another account's inbox
//! and opening those its own inbox holds.
//!
//! Space ids are 63-bit, past what a JavaScript number holds exactly, so
//! they cross as decimal strings.

use moose_core::inbox::{ForRecipient, ID_BYTES, Kind, open_item, sign_item};
use moose_core::keys::{PublicKey, Signer};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::account::state_of;
use crate::{b64, err, hex, key32, public_key, secrets_of, signing_key, unb64};

/// `kind` as the app writes it: `{type: "friendRequest" | "friendAccept"}`
/// or `{type: "conversationInvite", space, root,
/// inviteCode, kind: "direct" | "group"}`.
fn kind_of(kind: &Value) -> Result<Kind, JsError> {
    Ok(match kind["type"].as_str() {
        Some("friendRequest") => Kind::FriendRequest,
        Some("friendAccept") => Kind::FriendAccept,
        Some("conversationInvite") => Kind::ConversationInvite {
            space: kind["space"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| JsError::new("space"))?,
            root: key32(kind["root"].as_str().unwrap_or_default())?,
            invite_code: unb64(kind["inviteCode"].as_str().unwrap_or_default())?,
            kind: space_kind(kind["kind"].as_str().unwrap_or_default())?,
        },
        _ => return Err(JsError::new("unknown item kind")),
    })
}

pub(crate) fn space_kind(kind: &str) -> Result<pb::SpaceKind, JsError> {
    match kind {
        "direct" => Ok(pb::SpaceKind::Direct),
        "group" => Ok(pb::SpaceKind::Group),
        _ => Err(JsError::new("a conversation is direct or group")),
    }
}

fn kind_json(kind: &Kind) -> Value {
    match kind {
        Kind::FriendRequest => json!({"type": "friendRequest"}),
        Kind::FriendAccept => json!({"type": "friendAccept"}),
        Kind::ConversationInvite {
            space,
            root,
            invite_code,
            kind,
        } => json!({
            "type": "conversationInvite",
            "space": space.to_string(),
            "root": b64(root),
            "inviteCode": b64(invite_code),
            "kind": if *kind == pb::SpaceKind::Group { "group" } else { "direct" },
        }),
    }
}

/// An item to post to the inbox of `recipient` (an account with its steps, as
/// the server last gave it), from this device, `device_seed`, of the account
/// `id`, sent now. `item` is 16 random bytes (base64url) kept across retries.
/// `told` is what the recipient alone reads, JSON `{name, namesKey?, title?}`:
/// what the sender is called, and of a conversation the key of its names and
/// what it is called. Returns the encoded `Signed`, base64url, as the inbox's
/// `item` field takes it.
#[wasm_bindgen]
pub fn inbox_item(
    id: &str,
    device_seed: &str,
    item: &str,
    recipient: &str,
    now_ms: f64,
    kind: &str,
    told: &str,
) -> Result<String, JsError> {
    let device = signing_key(device_seed)?;
    let signer = Signer {
        account: public_key(id)?,
        device: &device,
    };
    let item: [u8; ID_BYTES] = unb64(item)?
        .try_into()
        .map_err(|_| JsError::new("an item id is 16 bytes"))?;
    let recipient = state_of(recipient)?;
    let told: Value = serde_json::from_str(told).map_err(err)?;
    let text = |name: &str| told[name].as_str().unwrap_or_default().to_owned();
    let names_key = told["namesKey"].as_str().map(key32).transpose()?;
    let told = ForRecipient {
        name: text("name"),
        names_key,
        title: text("title"),
    };
    let sealed = told
        .seal(&signer.account, &recipient)
        .ok_or_else(|| JsError::new("Nothing can be sent to this account."))?;
    let kind = kind_of(&serde_json::from_str(kind).map_err(err)?)?;
    let sent_at = (now_ms / 1000.0) as u64;
    let signed = sign_item(signer, item, *recipient.account(), sent_at, kind, sealed);
    Ok(b64(&signed.encode_to_vec()))
}

/// An item from the inbox listing (base64url `Signed`) as JSON: `{id, sender,
/// senderHex, device, sentAt, recipient, kind, told}`, `sender` and `recipient`
/// ids of accounts, `kind` and `told` as [`inbox_item`] takes them; `told` null
/// where the account's `secrets` don't open it. Only `device` signed it: that
/// it is the sender's is for [`inbox_item_is_by`] to say, and until then the
/// item counts for nothing.
#[wasm_bindgen]
pub fn open_inbox_item(item: &str, secrets: &str) -> Result<String, JsError> {
    let signed = Signed::decode(unb64(item)?.as_slice()).map_err(err)?;
    let item = open_item(&signed).map_err(err)?;
    let told = ForRecipient::open(&secrets_of(secrets)?, &item);
    Ok(json!({
        "id": b64(&item.id),
        "sender": b64(item.sender.as_bytes()),
        "senderHex": hex(&item.sender),
        "device": b64(item.device.as_bytes()),
        "sentAt": item.sent_at,
        "recipient": b64(item.recipient.as_bytes()),
        "kind": kind_json(&item.kind),
        "told": told.map(|told| json!({
            "name": told.name,
            "namesKey": told.names_key.map(|key| b64(&key)),
            "title": told.title,
        })),
    })
    .to_string())
}

/// Whether `item` is by a device that its sender's `account` lists, whose
/// newest steps the caller asked the server for. An account dated ahead of
/// `now_ms` shows nothing.
#[wasm_bindgen]
pub fn inbox_item_is_by(item: &str, account: &str, now_ms: f64) -> Result<bool, JsError> {
    let signed = Signed::decode(unb64(item)?.as_slice()).map_err(err)?;
    let (item, account) = (open_item(&signed).map_err(err)?, state_of(account)?);
    Ok(!account.ahead_of((now_ms / 1000.0) as u64) && item.is_by(&account))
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
