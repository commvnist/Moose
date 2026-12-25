//! Inbox items and identity documents for the app: signing the items it
//! posts to another account's home inbox, opening those its own inbox
//! holds, and reading identity documents fetched from a home server.
//!
//! Space ids are 63-bit, past what a JavaScript number holds exactly, so
//! they cross as decimal strings.

use moose_core::address::Host;
use moose_core::identity::{Held, verify_document};
use moose_core::inbox::{ID_BYTES, Kind, open_item, sign_item_with_door};
use moose_core::keys::{PublicKey, SigningKey};
use moose_proto::Message as _;
use moose_proto::v1 as pb;
use moose_proto::v1::Signed;
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::held::held_json;
use crate::{b64, err, hex, key32, unb64};

/// `kind` as the app writes it: `{type: "friendRequest" | "friendAccept",
/// dmsAtHome}` or `{type: "conversationInvite", host, space, root,
/// inviteCode, kind: "direct" | "group", name}`.
fn kind_of(kind: &Value) -> Result<Kind, JsError> {
    let flag = kind["dmsAtHome"].as_bool().unwrap_or(false);
    Ok(match kind["type"].as_str() {
        Some("friendRequest") => Kind::FriendRequest { dms_at_home: flag },
        Some("friendAccept") => Kind::FriendAccept { dms_at_home: flag },
        Some("conversationInvite") => Kind::ConversationInvite {
            host: Host::parse(kind["host"].as_str().unwrap_or_default()).map_err(err)?,
            space: kind["space"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| JsError::new("space"))?,
            root: key32(kind["root"].as_str().unwrap_or_default())?,
            invite_code: unb64(kind["inviteCode"].as_str().unwrap_or_default())?,
            kind: space_kind(kind["kind"].as_str().unwrap_or_default())?,
            name: kind["name"].as_str().unwrap_or_default().to_owned(),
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
        Kind::FriendRequest { dms_at_home } => {
            json!({"type": "friendRequest", "dmsAtHome": dms_at_home})
        }
        Kind::FriendAccept { dms_at_home } => {
            json!({"type": "friendAccept", "dmsAtHome": dms_at_home})
        }
        Kind::ConversationInvite {
            host,
            space,
            root,
            invite_code,
            kind,
            name,
        } => json!({
            "type": "conversationInvite",
            "host": host.to_string(),
            "space": space.to_string(),
            "root": b64(root),
            "inviteCode": b64(invite_code),
            "kind": if *kind == pb::SpaceKind::Group { "group" } else { "direct" },
            "name": name,
        }),
    }
}

/// An item to post to `recipient`'s home inbox (`recipient` its identity
/// key, base64url), from the identity `identity` holds (the JSON a
/// [`crate::Session`] takes), sent now. `id` is 16 random bytes
/// (base64url) kept across retries. Returns the encoded `Signed`,
/// base64url, as the inbox's `item` field takes it. `door` is that of this
/// account's home, for the recipient alone, where the home is private.
#[wasm_bindgen]
pub fn inbox_item(
    identity: &str,
    id: &str,
    recipient: &str,
    now_ms: f64,
    kind: &str,
    door: Option<String>,
) -> Result<String, JsError> {
    let identity: Value = serde_json::from_str(identity).map_err(err)?;
    let seed = key32(identity["identitySeed"].as_str().unwrap_or_default())?;
    let document =
        Signed::decode(unb64(identity["document"].as_str().unwrap_or_default())?.as_slice())
            .map_err(err)?;
    let id: [u8; ID_BYTES] = unb64(id)?
        .try_into()
        .map_err(|_| JsError::new("an item id is 16 bytes"))?;
    let recipient = PublicKey::from_bytes(&unb64(recipient)?).map_err(err)?;
    let kind = kind_of(&serde_json::from_str(kind).map_err(err)?)?;
    let signed = sign_item_with_door(
        &SigningKey::from_seed(&seed),
        document,
        id,
        recipient,
        (now_ms / 1000.0) as u64,
        kind,
        door.as_deref(),
    );
    Ok(b64(&signed.encode_to_vec()))
}

/// An item from the inbox listing (base64url `Signed`), checked, as JSON:
/// `{id, sender, senderHex, address, name, sentAt, recipient, kind, door}`,
/// `sender` and `recipient` base64url identity keys and `kind` as
/// [`inbox_item`] takes it. `door`, or null, is that of the sender's home,
/// which only `identity` (as [`inbox_item`] takes it) opens. The sender's address is only its claim until
/// [`identity_of`] reads the same key from the home it names.
#[wasm_bindgen]
pub fn open_inbox_item(identity: &str, item: &str) -> Result<String, JsError> {
    let identity: Value = serde_json::from_str(identity).map_err(err)?;
    let seed = key32(identity["identitySeed"].as_str().unwrap_or_default())?;
    let signed = Signed::decode(unb64(item)?.as_slice()).map_err(err)?;
    let item = open_item(&signed).map_err(err)?;
    let sender = &item.sender;
    Ok(json!({
        "id": b64(&item.id),
        "sender": b64(sender.identity_key.as_bytes()),
        "senderHex": hex(&sender.identity_key),
        "address": sender.address.to_string(),
        "name": sender.display_name,
        "sentAt": item.sent_at,
        "recipient": b64(item.recipient.as_bytes()),
        "kind": kind_json(&item.kind),
        "door": item.door(&SigningKey::from_seed(&seed)),
    })
    .to_string())
}

/// A server card as `/.well-known/moose/server` serves it, signed by the
/// key it gives, as JSON `{domain, key, keyMadeAt, calls, members,
/// communityCopies}`: the server's name, its key and when it was made (Unix
/// seconds; 0 where it doesn't say), whether it runs calls for spaces hosted elsewhere,
/// whether it hosts conversations for the members of its community, and
/// whether it keeps and serves copies of communities, and whether apps there
/// take the doors friends give.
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
        "calls": body.accepts.is_some_and(|a| a.calls),
        "members": body.accepts.is_some_and(|a| a.members),
        "communityCopies": body.accepts.is_some_and(|a| a.community_copies),
        "doors": body.accepts.is_some_and(|a| a.friends_doors),
    })
    .to_string())
}

/// A load card as `/.well-known/moose/load` serves it, checked against
/// the key `server_card` (as `/.well-known/moose/server` serves it)
/// gives, as JSON `{domain, at, cpuSparePct}`.
#[wasm_bindgen]
pub fn load_card(card: &[u8], server_card: &[u8]) -> Result<String, JsError> {
    use moose_core::keys::Purpose;
    let signed_card = Signed::decode(server_card).map_err(err)?;
    let server = pb::ServerCard::decode(signed_card.body.as_slice()).map_err(err)?;
    let key = PublicKey::from_bytes(&server.server_key).map_err(err)?;
    key.verify(Purpose::ServerCard, &signed_card).map_err(err)?;
    let signed = Signed::decode(card).map_err(err)?;
    let body = key.verify(Purpose::LoadCard, &signed).map_err(err)?;
    let load = pb::LoadCard::decode(body).map_err(err)?;
    if load.domain != server.domain {
        return Err(JsError::new("the load card names another server"));
    }
    Ok(json!({
        "domain": load.domain,
        "at": load.at,
        "cpuSparePct": load.cpu_spare_pct,
    })
    .to_string())
}

/// An identity document as a home server's `/.well-known/moose/id/{name}`
/// serves it, checked, as JSON `{identity, hex, address, name, version,
/// held}`, `held` as [`crate::held`] compares it.
#[wasm_bindgen]
pub fn identity_of(document: &[u8]) -> Result<String, JsError> {
    let signed = Signed::decode(document).map_err(err)?;
    let document = verify_document(&signed).map_err(err)?;
    Ok(json!({
        "identity": b64(document.identity_key.as_bytes()),
        "hex": hex(&document.identity_key),
        "address": document.address.to_string(),
        "name": document.display_name,
        "version": document.version,
        "held": held_json(&Held::from(&document)),
    })
    .to_string())
}
