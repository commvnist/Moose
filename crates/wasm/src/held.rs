//! Keys someone is known by, compared (`moose_core::identity::compare`).
//! One crosses as JSON `{key, recovery, changes}`: the identity key, the
//! recovery key named with it and the signed changes of recovery key its
//! document carries, all base64url.

use moose_client::KeyDiffers;
use moose_core::identity::{Compared, Held, compare};
use moose_core::keys::PublicKey;
use moose_core::member::is_member_address;
use moose_proto::Message as _;
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

use crate::{Session, b64, err, hex, manage, signed, unb64};

pub(crate) fn held_json(held: &Held) -> Value {
    let changes = held.changes.iter().map(|c| b64(&c.encode_to_vec()));
    json!({
        "key": b64(held.key.as_bytes()),
        "recovery": b64(held.recovery.as_bytes()),
        "changes": changes.collect::<Vec<_>>(),
    })
}

fn key(value: &Value) -> Result<PublicKey, JsError> {
    PublicKey::from_bytes(&unb64(value.as_str().unwrap_or_default())?).map_err(err)
}

fn held_of(text: &str) -> Result<Held, JsError> {
    let held: Value = serde_json::from_str(text).map_err(err)?;
    let changes = held["changes"].as_array().into_iter().flatten();
    Ok(Held {
        key: key(&held["key"])?,
        recovery: key(&held["recovery"])?,
        changes: changes
            .map(|c| signed(c.as_str().unwrap_or_default()))
            .collect::<Result<_, _>>()?,
    })
}

/// Compares what this account goes by (`held`) with what is `seen`, by the
/// rotation `statements` read so far (a JSON list, base64url) and `none`, the
/// keys for which their homes have no statement: JSON `{is: "same"}` one
/// person, whose newest key is the one held; `{is: "moved"}` one who has the
/// key seen now; `{is: "unsettled", keys}` the statements for these keys would
/// tell; `{is: "differs"}` nobody can show that it is one person.
#[wasm_bindgen]
pub fn compare_keys(
    held: &str,
    seen: &str,
    statements: &str,
    none: &str,
) -> Result<String, JsError> {
    let statements: Vec<String> = serde_json::from_str(statements).map_err(err)?;
    // One that can't be read is no statement.
    let statements: Vec<_> = statements.iter().filter_map(|s| signed(s).ok()).collect();
    let none: Vec<Value> = serde_json::from_str(none).map_err(err)?;
    let none = none.iter().map(key).collect::<Result<Vec<_>, _>>()?;
    let compared = compare(&held_of(held)?, &held_of(seen)?, &statements, &none);
    Ok(match compared {
        Compared::Same => json!({"is": "same"}),
        Compared::Moved => json!({"is": "moved"}),
        Compared::Differs => json!({"is": "differs"}),
        Compared::Unsettled(keys) => {
            let keys = keys.iter().map(|k| b64(k.as_bytes()));
            json!({"is": "unsettled", "keys": keys.collect::<Vec<_>>()})
        }
    }
    .to_string())
}

#[wasm_bindgen]
impl Session {
    /// Tells the friend of this direct conversation that this account knows
    /// `member` (hex) of the community founded by the entry hashed `root`
    /// (base64url) as `held`. Answers whether it is on its way.
    pub fn tell_key_differs(
        &mut self,
        root: &str,
        member: &str,
        held: &str,
        now_ms: f64,
    ) -> Result<bool, JsError> {
        let held = held_of(held)?;
        let told = KeyDiffers {
            community_root: unb64(root)?.try_into().map_err(|_| JsError::new("root"))?,
            member: PublicKey::from_bytes(
                &manage::key_hex(member).map_err(|()| JsError::new("member"))?,
            )
            .map_err(err)?,
            identity: held.key,
            recovery: held.recovery,
        };
        Ok(self.engine.tell_key_differs(&told, now_ms as u64))
    }

    /// Whether the other members here may know who this account is.
    pub fn may_be_known(&self) -> bool {
        self.engine.may_be_known()
    }

    /// What the members say of themselves who claim one of the addresses in
    /// `who` (a JSON list) or are named there by their key (hex), in documents their devices signed, which the server can't
    /// alter: JSON `[{member, address, name, held}]`, `member` hex. Bots and
    /// those not known yet are left out.
    pub fn claims(&self, who: &str) -> Result<String, JsError> {
        let who: Vec<String> = serde_json::from_str(who).map_err(err)?;
        let members = self.engine.community().into_iter().flat_map(|c| &c.members);
        let claims = members.filter_map(|(id, m)| {
            let own = m.identity.document();
            let document = self.engine.member_profile(id).unwrap_or(own);
            let address = document.address.to_string();
            let named = who.contains(&address) || who.contains(&hex(id));
            let known = !is_member_address(&document.address);
            if m.bot.is_some() || !named || !known {
                return None;
            }
            let mut held = Held::from(document);
            // Its log moved them to a key whose document hasn't come yet.
            if document.identity_key == own.identity_key && !m.identity.document_is_current() {
                held.key = m.identity.current_key();
                held.recovery = m.identity.recovery().sign_key;
            }
            Some(json!({
                "member": hex(id),
                "address": address,
                "name": if m.nickname.is_empty() { &document.display_name } else { &m.nickname },
                "held": held_json(&held),
            }))
        });
        Ok(Value::Array(claims.collect()).to_string())
    }
}
