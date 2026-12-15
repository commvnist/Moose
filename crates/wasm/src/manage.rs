//! Managing a community from the app: the changes it can ask for, as
//! JSON, and the community's roles, bans and audit log for its screens.

use std::collections::HashMap;

use comvoip_core::community::{Community, Subject};
use comvoip_core::keys::PublicKey;
use comvoip_core::permissions::Permissions;
use comvoip_proto::Message as _;
use comvoip_proto::v1::{self as pb, CommunityEntry, Signed, community_entry::Change};
use serde_json::{Value, json};
use wasm_bindgen::JsError;

use crate::hex;

/// How many of the newest log entries the audit log shows.
const AUDIT_ENTRIES: usize = 200;

fn bad(what: &str) -> JsError {
    JsError::new(&format!("bad action: {what}"))
}

fn text(v: &Value, key: &str) -> Result<String, JsError> {
    v[key].as_str().map(str::to_owned).ok_or_else(|| bad(key))
}

fn number(v: &Value, key: &str) -> Result<u64, JsError> {
    v[key].as_u64().ok_or_else(|| bad(key))
}

fn optional_text(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().map(str::to_owned)
}

fn member(v: &Value) -> Result<Vec<u8>, JsError> {
    let hex = text(v, "member")?;
    if hex.len() != 64 || !hex.is_ascii() {
        return Err(bad("member"));
    }
    (0..32)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| bad("member")))
        .collect()
}

/// The change an app action asks for. Actions: `{kind: "createCategory",
/// name}`, `{kind: "createChannel", name, voice?, forum?, category?}`, `{kind:
/// "editChannel", channel, name?, topic?, category?}`, `{kind:
/// "deleteChannel", channel}`, `{kind: "deleteCategory", category}`,
/// `{kind: "createRole", name, color?, permissions?, hoist?,
/// mentionable?}`, `{kind: "editRole", role, name?, color?, permissions?,
/// hoist?, mentionable?}`, `{kind: "deleteRole", role}`,
/// `{kind: "setMemberRoles", member, roles}`, `{kind: "setOverwrite",
/// channel, role? | member?, allow, deny}`, `{kind: "kick" | "unban",
/// member}`, `{kind: "ban", member, reason?}`, `{kind: "timeout", member,
/// until}`, `{kind: "setNickname", member, nickname}`, `{kind: "rename",
/// name}`, `{kind: "leave"}`. Members are hex identity keys; permissions
/// are numbers.
pub fn change_of(action: &Value) -> Result<Change, JsError> {
    let kind = text(action, "kind")?;
    Ok(match kind.as_str() {
        "createCategory" => Change::CreateCategory(pb::CreateCategory {
            name: text(action, "name")?,
            position: 0,
        }),
        "createChannel" => Change::CreateChannel(pb::CreateChannel {
            forum: action["forum"].as_bool() == Some(true)
                && action["voice"].as_bool() != Some(true),
            kind: if action["voice"].as_bool() == Some(true) {
                pb::ChannelKind::Voice.into()
            } else {
                pb::ChannelKind::Text.into()
            },
            name: text(action, "name")?,
            category: action["category"].as_u64().unwrap_or(0),
            topic: optional_text(action, "topic").unwrap_or_default(),
            position: 0,
        }),
        "editChannel" => Change::EditChannel(pb::EditChannel {
            channel: number(action, "channel")?,
            name: optional_text(action, "name"),
            topic: optional_text(action, "topic"),
            category: action["category"].as_u64(),
            position: action["position"].as_i64(),
            synced_with_category: action["synced"].as_bool(),
        }),
        "deleteChannel" => Change::DeleteChannel(pb::DeleteChannel {
            channel: number(action, "channel")?,
        }),
        "editCategory" => Change::EditCategory(pb::EditCategory {
            category: number(action, "category")?,
            name: optional_text(action, "name"),
            position: action["position"].as_i64(),
        }),
        "deleteMessage" => Change::DeleteMessage(pb::DeleteMessage {
            channel: number(action, "channel")?,
            message_id: number(action, "id")?.to_be_bytes().to_vec(),
        }),
        "deleteCategory" => Change::DeleteCategory(pb::DeleteCategory {
            category: number(action, "category")?,
        }),
        "createRole" => Change::CreateRole(pb::CreateRole {
            name: text(action, "name")?,
            color: action["color"].as_u64().unwrap_or(0) as u32,
            permissions: action["permissions"].as_u64().unwrap_or(0),
            hoist: action["hoist"].as_bool().unwrap_or(false),
            mentionable: action["mentionable"].as_bool().unwrap_or(false),
        }),
        "editRole" => Change::EditRole(pb::EditRole {
            role: number(action, "role")?,
            name: optional_text(action, "name"),
            color: action["color"].as_u64().map(|c| c as u32),
            permissions: action["permissions"].as_u64(),
            hoist: action["hoist"].as_bool(),
            mentionable: action["mentionable"].as_bool(),
        }),
        "deleteRole" => Change::DeleteRole(pb::DeleteRole {
            role: number(action, "role")?,
        }),
        "setMemberRoles" => Change::SetMemberRoles(pb::SetMemberRoles {
            member: member(action)?,
            roles: action["roles"]
                .as_array()
                .ok_or_else(|| bad("roles"))?
                .iter()
                .map(|r| r.as_u64().ok_or_else(|| bad("roles")))
                .collect::<Result<_, _>>()?,
        }),
        "setOverwrite" => Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(number(
                action, "channel",
            )?)),
            subject: Some(match action["role"].as_u64() {
                Some(role) => pb::set_overwrite::Subject::Role(role),
                None => pb::set_overwrite::Subject::Member(member(action)?),
            }),
            allow: number(action, "allow")?,
            deny: number(action, "deny")?,
        }),
        "kick" => Change::Kick(pb::Kick {
            member: member(action)?,
        }),
        "ban" => Change::Ban(pb::Ban {
            member: member(action)?,
            reason: optional_text(action, "reason").unwrap_or_default(),
        }),
        "unban" => Change::Unban(pb::Unban {
            member: member(action)?,
        }),
        "timeout" => Change::Timeout(pb::Timeout {
            member: member(action)?,
            until: number(action, "until")?,
        }),
        "setNickname" => Change::SetNickname(pb::SetNickname {
            member: member(action)?,
            nickname: text(action, "nickname")?,
        }),
        "rename" => Change::SetCommunity(pb::SetCommunity {
            name: Some(text(action, "name")?),
            ..Default::default()
        }),
        "leave" => Change::Leave(pb::Leave {}),
        _ => return Err(bad("kind")),
    })
}

/// The roles, highest first: `[{id, name, color, permissions, everyone}]`.
pub fn roles(c: &Community) -> Vec<Value> {
    c.role_order
        .iter()
        .rev()
        .filter_map(|id| {
            let role = c.roles.get(id)?;
            Some(json!({
                "id": id,
                "name": role.name,
                "color": role.color,
                "permissions": role.permissions.0,
                "everyone": *id == comvoip_core::community::EVERYONE,
                "hoist": role.hoist,
                "mentionable": role.mentionable,
            }))
        })
        .collect()
}

/// The overwrites that apply in a channel (its category's while it is
/// synced with it): `[{role?, member?, allow, deny}]`.
pub fn overwrites(c: &Community, channel: u64) -> Vec<Value> {
    let Some(ch) = c.channels.get(&channel) else {
        return vec![];
    };
    c.overwrites_of(ch)
        .iter()
        .map(|(subject, o)| {
            let mut v = json!({"allow": o.allow.0, "deny": o.deny.0});
            match subject {
                Subject::Role(id) => v["role"] = json!(id),
                Subject::Member(key) => v["member"] = json!(hex(key)),
            }
            v
        })
        .collect()
}

/// Every permission with the name the app shows: `[{value, name,
/// channel}]`, `channel` true for those overwrites can change.
pub fn permission_names() -> Vec<Value> {
    Permissions::NAMED
        .iter()
        .map(|(p, name)| {
            json!({"value": p.0, "name": name, "channel": Permissions::CHANNEL.contains(*p)})
        })
        .collect()
}

/// Adds to `names` the display name each identity has in `entries`,
/// later entries winning, so members who left are still named. The log
/// was verified as it was applied, so entries are only decoded here.
pub fn add_names(names: &mut HashMap<Vec<u8>, String>, entries: &[Signed]) {
    for signed in entries {
        let Ok(entry) = CommunityEntry::decode(signed.body.as_slice()) else {
            continue;
        };
        let document = match entry.change {
            Some(Change::Found(f)) => f.owner_document,
            Some(Change::Join(j)) => j.identity_document,
            Some(Change::UpdateIdentity(u)) => u.document,
            Some(Change::RotateIdentity(r)) => r.new_document,
            _ => None,
        };
        if let Some(d) = document.and_then(|d| pb::IdentityDocument::decode(d.body.as_slice()).ok())
        {
            names.insert(d.identity_key, d.display_name);
        }
    }
}

/// The newest log entries, newest first: `[{sequence, author, authorName,
/// time, kind, target?, targetName?}]`, `kind` the change's name and
/// `target` the member it acts on, named by `names` (see [`names`]).
/// The log was verified as it was applied, so entries are only decoded.
pub fn audit(log: &[Signed], names: &HashMap<Vec<u8>, String>) -> Vec<Value> {
    log.iter()
        .rev()
        .take(AUDIT_ENTRIES)
        .filter_map(|signed| {
            let entry = CommunityEntry::decode(signed.body.as_slice()).ok()?;
            let author = PublicKey::from_bytes(&entry.author).ok()?;
            let (kind, target): (&str, Option<&[u8]>) = match entry.change.as_ref()? {
                Change::Found(_) => ("founded the community", None),
                Change::SetCommunity(_) => ("changed the community", None),
                Change::CreateCategory(_) => ("created a category", None),
                Change::EditCategory(_) => ("edited a category", None),
                Change::DeleteCategory(_) => ("deleted a category", None),
                Change::CreateChannel(_) => ("created a channel", None),
                Change::EditChannel(_) => ("edited a channel", None),
                Change::DeleteChannel(_) => ("deleted a channel", None),
                Change::CreateRole(_) => ("created a role", None),
                Change::EditRole(_) => ("edited a role", None),
                Change::DeleteRole(_) => ("deleted a role", None),
                Change::MoveRole(_) => ("moved a role", None),
                Change::SetMemberRoles(c) => ("changed the roles of", Some(&c.member)),
                Change::SetOverwrite(_) => ("changed a channel's permissions", None),
                Change::CreateInvite(_) => ("created an invite", None),
                Change::RevokeInvite(_) => ("revoked an invite", None),
                Change::Join(_) => ("joined", None),
                Change::Leave(_) => ("left", None),
                Change::Kick(c) => ("kicked", Some(&c.member)),
                Change::Ban(c) => ("banned", Some(&c.member)),
                Change::Unban(c) => ("unbanned", Some(&c.member)),
                Change::Timeout(c) => ("timed out", Some(&c.member)),
                Change::SetNickname(c) => ("changed the nickname of", Some(&c.member)),
                Change::DeleteMessage(_) => ("deleted a message", None),
                Change::RotateIdentity(_) => ("moved to a new identity key", None),
                Change::ChangeRecovery(_) => ("changed their recovery key", None),
                Change::UpdateIdentity(_) => ("updated their devices", None),
                Change::HubMove(_) => ("moved the conversation to another server", None),
                Change::ReplicaSet(c) if c.homes == pb::ReplicaHomes::Off as i32 => {
                    ("stopped copies on members' servers", None)
                }
                Change::ReplicaSet(_) => ("turned on copies on members' servers", None),
                Change::LostBranch(_) => ("carried over what changed during a split", None),
            };
            let mut v = json!({
                "sequence": entry.sequence,
                "author": hex(&author),
                "authorName": names.get(author.as_bytes().as_slice()),
                "time": entry.created_at,
                "kind": kind,
            });
            if let Some(target) = target.and_then(|t| PublicKey::from_bytes(t).ok()) {
                v["target"] = json!(hex(&target));
                v["targetName"] = json!(names.get(target.as_bytes().as_slice()));
            }
            Some(v)
        })
        .collect()
}
