//! Managing a community from the app: the changes it can ask for, as
//! JSON, and the community's roles, bans and audit log for its screens.

use std::collections::{BTreeMap, HashMap};

use moose_core::community::{Community, Subject, decode_entry, invite_named};
use moose_core::identity::RecoveryKey;
use moose_core::keys::PublicKey;
use moose_core::permissions::{Overwrite, Permissions};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};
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
    key_hex(&text(v, "member")?).map_err(|()| bad("member"))
}

/// The 32 bytes of a key written as 64 hex digits.
pub(crate) fn key_hex(hex: &str) -> Result<Vec<u8>, ()> {
    if hex.len() != 64 || !hex.is_ascii() {
        return Err(());
    }
    (0..32)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| ()))
        .collect()
}

/// A channel's slow mode in seconds, if the action sets one.
fn slowmode(v: &Value) -> Result<Option<u32>, JsError> {
    match &v["slowmode"] {
        Value::Null => Ok(None),
        n => n
            .as_u64()
            .and_then(|s| u32::try_from(s).ok())
            .map(Some)
            .ok_or_else(|| bad("slowmode")),
    }
}

fn strings(v: &Value, key: &str) -> Result<Vec<String>, JsError> {
    match &v[key] {
        Value::Null => Ok(Vec::new()),
        Value::Array(a) => a
            .iter()
            .map(|s| s.as_str().map(str::to_owned).ok_or_else(|| bad(key)))
            .collect(),
        _ => Err(bad(key)),
    }
}

fn numbers(v: &Value, key: &str) -> Result<Vec<u64>, JsError> {
    match &v[key] {
        Value::Null => Ok(Vec::new()),
        Value::Array(a) => a
            .iter()
            .map(|n| n.as_u64().ok_or_else(|| bad(key)))
            .collect(),
        _ => Err(bad(key)),
    }
}

/// One automod rule from the app: `{name, keywords?: {terms, allow},
/// links?: {allowedDomains}, exemptRoles, exemptChannels}`.
fn automod_rule(v: &Value) -> Result<pb::AutomodRule, JsError> {
    use pb::automod_rule::Trigger;
    let trigger = if v["links"].is_object() {
        Trigger::Links(pb::Links {
            allowed_domains: strings(&v["links"], "allowedDomains")?,
        })
    } else {
        Trigger::Keywords(pb::Keywords {
            terms: strings(&v["keywords"], "terms")?,
            allow: strings(&v["keywords"], "allow")?,
        })
    };
    Ok(pb::AutomodRule {
        name: text(v, "name")?,
        trigger: Some(trigger),
        exempt_roles: numbers(v, "exemptRoles")?,
        exempt_channels: numbers(v, "exemptChannels")?,
    })
}

/// The community's automod rules as the app edits them, in the form
/// [`change_of`]'s `setAutomod` takes.
pub fn automod(c: &Community) -> Value {
    use pb::automod_rule::Trigger;
    c.automod
        .iter()
        .map(|r| {
            let mut rule = json!({
                "name": r.name,
                "exemptRoles": r.exempt_roles,
                "exemptChannels": r.exempt_channels,
            });
            match &r.trigger {
                Some(Trigger::Links(l)) => {
                    rule["links"] = json!({"allowedDomains": l.allowed_domains});
                }
                Some(Trigger::Keywords(k)) => {
                    rule["keywords"] = json!({"terms": k.terms, "allow": k.allow});
                }
                None => {}
            }
            rule
        })
        .collect()
}

/// The change that approves `member` under the approval level: a timeout
/// marked as an approval, ending at a time long past (1, or 2 where their
/// stored timeout already ends at 1, so the entry changes it).
pub fn approval(c: &Community, action: &Value) -> Result<Change, JsError> {
    let id = member(action)?;
    let stored = PublicKey::from_bytes(&id)
        .ok()
        .and_then(|k| c.members.get(&k))
        .map_or(0, |m| m.timeout_until);
    Ok(Change::Timeout(pb::Timeout {
        member: id,
        until: if stored == 1 { 2 } else { 1 },
        approve: true,
        ..Default::default()
    }))
}

/// The owner's offer of the community to `member`, by the recovery key
/// typed (`recovery`): it signs itself, or where the owner is a member key
/// opens that one's own (`sealedRecovery`), which does.
pub fn offer(c: &Community, action: &Value) -> Result<Change, JsError> {
    let wrong = || JsError::new("That isn't your recovery key.");
    let typed = RecoveryKey::parse(&text(action, "recovery")?).map_err(|_| wrong())?;
    let recovery = match action["sealedRecovery"].as_str() {
        Some(sealed) => {
            moose_core::member::open_recovery(&typed, &crate::unb64(sealed)?).ok_or_else(wrong)?
        }
        None => typed,
    };
    let to = PublicKey::from_bytes(&member(action)?).map_err(crate::err)?;
    let offer = c.offer(&recovery, &to).ok_or_else(wrong)?;
    Ok(Change::SetCommunity(offer))
}

/// The change an app action asks for. Actions: `{kind: "createCategory",
/// name}`, `{kind: "createChannel", name, voice?, forum?, category?}`, `{kind:
/// "editChannel", channel, name?, topic?, category?}`, `{kind:
/// "deleteChannel", channel}`, `{kind: "deleteCategory", category}`,
/// `{kind: "createRole", name, color?, permissions?, hoist?,
/// mentionable?}`, `{kind: "editRole", role, name?, color?, permissions?,
/// hoist?, mentionable?}`, `{kind: "deleteRole", role}`,
/// `{kind: "moveRole", role, position}` (1 is just above @everyone),
/// `{kind: "setMemberRoles", member, roles}`, `{kind: "setOverwrite",
/// channel | category, role? | member?, allow, deny}`, `{kind: "unban", member}`,
/// `{kind: "kick" | "ban", member, reason?}`, `{kind: "timeout", member,
/// until, reason?}`, `{kind: "revokeInvite", invite}` (its id, as
/// [`invites`] gives it), `{kind: "setNickname", member, nickname}`,
/// `{kind: "rename", name}`, `{kind: "withdrawOffer"}` (takes back
/// the offer [`offer`] makes), `{kind: "takeOver", member}` (from the
/// owner), `{kind: "leave"}`, `{kind: "setVerification", level: "none" |
/// "wait" | "approval"}`, `{kind: "setAutomod", rules}` (see [`automod`]),
/// `{kind: "addBot", card, channels: [{channel, permissions}]}`, `{kind:
/// "editBot", member, channels}`, `{kind: "removeBot", member}`, `{kind:
/// "createWebhook", channel, name, token, relayBot?}`, `{kind:
/// "rotateWebhook", webhook, token}`, `{kind: "deleteWebhook", webhook}`.
/// `createChannel` and `editChannel` take `slowmode`, seconds. Members are
/// hex identity keys; permissions are numbers; a card is its code and a
/// token base64url.
pub fn change_of(action: &Value) -> Result<Change, JsError> {
    let kind = text(action, "kind")?;
    Ok(match kind.as_str() {
        "createCategory" => Change::CreateCategory(pb::CreateCategory {
            sealed_name: Default::default(),
            name: text(action, "name")?,
            position: 0,
        }),
        "createChannel" => Change::CreateChannel(pb::CreateChannel {
            forum: action["forum"].as_bool() == Some(true)
                && action["voice"].as_bool() != Some(true),
            sealed_name: Default::default(),
            sealed_topic: Default::default(),
            kind: if action["voice"].as_bool() == Some(true) {
                pb::ChannelKind::Voice.into()
            } else {
                pb::ChannelKind::Text.into()
            },
            name: text(action, "name")?,
            category: action["category"].as_u64().unwrap_or(0),
            topic: optional_text(action, "topic").unwrap_or_default(),
            position: 0,
            slowmode_seconds: slowmode(action)?.unwrap_or(0),
        }),
        "editChannel" => Change::EditChannel(pb::EditChannel {
            sealed_name: Default::default(),
            sealed_topic: Default::default(),
            channel: number(action, "channel")?,
            name: optional_text(action, "name"),
            topic: optional_text(action, "topic"),
            category: action["category"].as_u64(),
            position: action["position"].as_i64(),
            synced_with_category: action["synced"].as_bool(),
            slowmode_seconds: slowmode(action)?,
        }),
        "deleteChannel" => Change::DeleteChannel(pb::DeleteChannel {
            channel: number(action, "channel")?,
        }),
        "editCategory" => Change::EditCategory(pb::EditCategory {
            sealed_name: Default::default(),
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
            sealed_name: Default::default(),
            name: text(action, "name")?,
            color: action["color"].as_u64().unwrap_or(0) as u32,
            permissions: action["permissions"].as_u64().unwrap_or(0),
            hoist: action["hoist"].as_bool().unwrap_or(false),
            mentionable: action["mentionable"].as_bool().unwrap_or(false),
        }),
        "editRole" => Change::EditRole(pb::EditRole {
            sealed_name: Default::default(),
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
        "moveRole" => Change::MoveRole(pb::MoveRole {
            role: number(action, "role")?,
            position: u32::try_from(number(action, "position")?).map_err(|_| bad("position"))?,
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
            target: Some(match action["category"].as_u64() {
                Some(category) => pb::set_overwrite::Target::Category(category),
                None => pb::set_overwrite::Target::Channel(number(action, "channel")?),
            }),
            subject: Some(match action["role"].as_u64() {
                Some(role) => pb::set_overwrite::Subject::Role(role),
                None => pb::set_overwrite::Subject::Member(member(action)?),
            }),
            allow: number(action, "allow")?,
            deny: number(action, "deny")?,
        }),
        "kick" => Change::Kick(pb::Kick {
            member: member(action)?,
            reason: optional_text(action, "reason").unwrap_or_default(),
            sealed_reason: Default::default(),
        }),
        "ban" => Change::Ban(pb::Ban {
            sealed_reason: Default::default(),
            member: member(action)?,
            reason: optional_text(action, "reason").unwrap_or_default(),
        }),
        "unban" => Change::Unban(pb::Unban {
            member: member(action)?,
        }),
        "timeout" => Change::Timeout(pb::Timeout {
            member: member(action)?,
            until: number(action, "until")?,
            reason: optional_text(action, "reason").unwrap_or_default(),
            ..Default::default()
        }),
        "revokeInvite" => Change::RevokeInvite(pb::RevokeInvite {
            code_hash: crate::unb64(&text(action, "invite")?).map_err(|_| bad("invite"))?,
        }),
        "setNickname" => Change::SetNickname(pb::SetNickname {
            sealed_nickname: Default::default(),
            member: member(action)?,
            nickname: text(action, "nickname")?,
        }),
        "setVerification" => Change::SetCommunity(pb::SetCommunity {
            verification_level: Some(match text(action, "level")?.as_str() {
                "none" => pb::VerificationLevel::None,
                "wait" => pb::VerificationLevel::Wait,
                "approval" => pb::VerificationLevel::Approval,
                _ => return Err(bad("level")),
            } as i32),
            ..Default::default()
        }),
        "setMessageTimer" => Change::SetCommunity(pb::SetCommunity {
            message_timer_seconds: Some(
                u32::try_from(number(action, "seconds")?).map_err(|_| bad("seconds"))?,
            ),
            ..Default::default()
        }),
        "setAutomod" => Change::SetCommunity(pb::SetCommunity {
            automod: Some(pb::AutomodRules {
                rules: action["rules"]
                    .as_array()
                    .ok_or_else(|| bad("rules"))?
                    .iter()
                    .map(automod_rule)
                    .collect::<Result<_, _>>()?,
            }),
            ..Default::default()
        }),
        "rename" => Change::SetCommunity(pb::SetCommunity {
            name: Some(text(action, "name")?),
            ..Default::default()
        }),
        "withdrawOffer" => Change::SetCommunity(pb::SetCommunity {
            offer_to: Some(vec![]),
            ..Default::default()
        }),
        "takeOver" => Change::TakeOver(pb::TakeOver {
            from: member(action)?,
        }),
        "leave" => Change::Leave(pb::Leave {}),
        "addBot" => Change::AddBot(pb::AddBot {
            card: Some(card(action)?),
            grants: grants(action)?,
        }),
        "editBot" => Change::EditBot(pb::EditBot {
            bot: member(action)?,
            grants: grants(action)?,
            card: None,
        }),
        "removeBot" => Change::RemoveBot(pb::RemoveBot {
            bot: member(action)?,
        }),
        "createWebhook" => Change::CreateWebhook(pb::CreateWebhook {
            channel: number(action, "channel")?,
            name: text(action, "name")?,
            token_hash: token(action)?,
            relay_bot: match optional_text(action, "relayBot") {
                Some(bot) => key_hex(&bot).map_err(|()| bad("relayBot"))?,
                None => vec![],
            },
        }),
        "rotateWebhook" => Change::RotateWebhook(pb::RotateWebhook {
            webhook: number(action, "webhook")?,
            token_hash: token(action)?,
        }),
        "deleteWebhook" => Change::DeleteWebhook(pb::DeleteWebhook {
            webhook: number(action, "webhook")?,
        }),
        _ => return Err(bad("kind")),
    })
}

/// A bot card given as its code (base64url), as `moose-bot card` prints.
fn card(action: &Value) -> Result<Signed, JsError> {
    let bytes = crate::unb64(text(action, "card")?.trim()).map_err(|_| bad("card"))?;
    Signed::decode(bytes.as_slice()).map_err(|_| bad("card"))
}

/// `channels: [{channel, permissions}]` as grants.
fn grants(action: &Value) -> Result<Vec<pb::ChannelGrant>, JsError> {
    action["channels"]
        .as_array()
        .ok_or_else(|| bad("channels"))?
        .iter()
        .map(|g| {
            Ok(pb::ChannelGrant {
                channel: number(g, "channel")?,
                permissions: number(g, "permissions")?,
            })
        })
        .collect()
}

/// The hash of `token` (base64url, the secret in the webhook's URL).
fn token(action: &Value) -> Result<Vec<u8>, JsError> {
    let token = crate::unb64(&text(action, "token")?).map_err(|_| bad("token"))?;
    if token.len() < 16 {
        return Err(bad("token"));
    }
    Ok(moose_core::community::hash_token(&token).to_vec())
}

/// A bot card's name and commands, from its code, before it is added:
/// `{id, name, commands: [{name, description}]}`.
pub fn card_preview(code: &str) -> Result<Value, JsError> {
    let card = card(&json!({ "card": code }))?;
    let opened = moose_core::community::open_card(&card).map_err(|e| match e {
        moose_core::community::EntryError::Limit(what) => {
            JsError::new(&format!("over the limit: {what}"))
        }
        _ => bad("card"),
    })?;
    Ok(json!({
        "id": hex(&opened.identity.current_key()),
        "name": opened.name,
        "commands": opened.commands.iter().map(|(name, description)| json!({"name": name, "description": description})).collect::<Vec<_>>(),
    }))
}

/// The bots and webhooks: bots by member id, `{commands, grants: [{channel,
/// permissions}], reads: [channel]}`; webhooks `[{id, channel, name,
/// relayBot, tokenHash, maker}]`, `maker` who made its present URL.
pub fn bot_of(c: &Community, member: &PublicKey) -> Value {
    match c.bot(member) {
        Some(bot) => json!({
            "commands": bot.commands.iter().map(|(name, description)| json!({"name": name, "description": description})).collect::<Vec<_>>(),
            "grants": bot.grants.iter().map(|(channel, p)| json!({"channel": channel, "permissions": p.0})).collect::<Vec<_>>(),
            "reads": bot.grants.iter().filter(|(_, p)| p.contains(Permissions::VIEW_CHANNEL)).map(|(channel, _)| channel).collect::<Vec<_>>(),
        }),
        None => Value::Null,
    }
}

pub fn webhooks(c: &Community) -> Vec<Value> {
    c.webhooks
        .iter()
        .map(|(id, w)| {
            json!({
                "id": id,
                "channel": w.channel,
                "name": w.name,
                "relayBot": w.relay_bot.as_ref().map(hex),
                "tokenHash": crate::b64(&w.token_hash),
                "maker": hex(&w.maker),
            })
        })
        .collect()
}

/// Every invite the log holds, newest first: `[{id, maker, makerName, made,
/// expiresAt, maxUses, state, revealing, invitee, joined: [{member, name, at}]}]`.
/// `id` is its code's hash, base64url; times are Unix seconds, 0 for never;
/// `state` is "open", or why nobody can join with it: "cancelled",
/// "banned" (its maker is), "used" up or "expired". `revealing` marks one
/// whose code its joins leave in the log. `joined` are those who came by
/// it, oldest first, under the keys they have now.
pub fn invites(c: &Community, log: &[Signed], names: &Names, now: u64) -> Vec<Value> {
    let mut made = HashMap::new();
    let mut joined: HashMap<_, Vec<Value>> = HashMap::new();
    for signed in log {
        let Some(entry) = decode_entry(&signed.body) else {
            continue;
        };
        match &entry.change {
            Some(Change::CreateInvite(_)) => {
                made.insert(entry.sequence, entry.created_at);
            }
            Some(Change::Join(join)) => {
                if let (Ok(Some(invite)), Ok(member)) =
                    (invite_named(join), PublicKey::from_bytes(&entry.author))
                {
                    joined.entry(invite).or_default().push(json!({
                        "member": hex(&member),
                        "name": names.get(&entry.author).map(|n| &n.name),
                        "at": entry.created_at,
                    }));
                }
            }
            Some(Change::RotateIdentity(change)) => {
                if let Some((old, new)) = key_change(change, &c.disputed) {
                    for who in joined.values_mut().flatten() {
                        if who["member"] == hex(&old) {
                            who["member"] = json!(hex(&new));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut list: Vec<_> = c.invites.iter().collect();
    list.sort_by_key(|(_, i)| std::cmp::Reverse(i.created));
    list.into_iter()
        .map(|(hash, i)| {
            let state = if i.revoked {
                "cancelled"
            } else if c.maker_banned(i) {
                "banned"
            } else if i.max_uses != 0 && i.uses >= i.max_uses {
                "used"
            } else if i.expires_at != 0 && now > i.expires_at {
                "expired"
            } else {
                "open"
            };
            json!({
                "id": crate::b64(hash),
                "maker": hex(&i.creator),
                "makerName": names.get(i.creator.as_bytes().as_slice()).map(|n| &n.name),
                "made": made.get(&i.created),
                "expiresAt": i.expires_at,
                "maxUses": i.max_uses,
                "state": state,
                "revealing": i.reveals(),
                "invitee": i.invitee.as_ref().map(hex),
                "joined": joined.remove(hash).unwrap_or_default(),
            })
        })
        .collect()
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
                "everyone": *id == moose_core::community::EVERYONE,
                "hoist": role.hoist,
                "mentionable": role.mentionable,
            }))
        })
        .collect()
}

/// The overwrites of a channel or a category: `[{role?, member?, allow,
/// deny}]`.
pub fn overwrites(of: &BTreeMap<Subject, Overwrite>) -> Vec<Value> {
    of.iter()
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

/// The identity key a bot card's document names.
pub(crate) fn bot_of_card(card: Option<&Signed>) -> Option<Vec<u8>> {
    let card = pb::BotCard::decode(card?.body.as_slice()).ok()?;
    let document = pb::IdentityDocument::decode(card.identity_document?.body.as_slice()).ok()?;
    Some(document.identity_key)
}

/// The old key and the new one of a logged change of identity key that
/// changed someone's key, given the community's `disputed` keys.
///
/// One whose new key is disputed changed nobody's: the log keeps a
/// rotation that only disputed an identity, and its new key may be anyone's,
/// a member's too. One applied before its identity was found disputed is
/// left out as well, since that identity lost its place then.
pub(crate) fn key_change(
    change: &pb::RotateIdentity,
    disputed: &BTreeMap<PublicKey, u64>,
) -> Option<(PublicKey, PublicKey)> {
    let statement = change.statement.as_ref()?;
    let named = pb::RotationStatement::decode(statement.body.as_slice()).ok()?;
    let key = |bytes| PublicKey::from_bytes(bytes).ok();
    let (old, new) = (key(&named.old_identity_key)?, key(&named.new_identity_key)?);
    (!disputed.contains_key(&new)).then_some((old, new))
}

/// Every key the holder of `identity` has had by `log`, the one they have
/// now first. The log knows them also once they left or were banned.
/// `disputed` is the community's (see [`key_change`]).
pub fn keys_of(
    log: &[Signed],
    disputed: &BTreeMap<PublicKey, u64>,
    identity: PublicKey,
) -> Vec<PublicKey> {
    let changes: Vec<_> = log
        .iter()
        .filter_map(|signed| match decode_entry(&signed.body)?.change? {
            Change::RotateIdentity(change) => key_change(&change, disputed),
            _ => None,
        })
        .collect();
    let now = changes.iter().fold(
        identity,
        |now, (old, new)| if *old == now { *new } else { now },
    );
    let mut keys = vec![now];
    for (old, new) in changes.iter().rev() {
        if keys.last() == Some(new) {
            keys.push(*old);
        }
    }
    keys
}

/// What the log last called someone.
#[derive(Default)]
pub struct Named {
    pub name: String,
    pub address: String,
    /// The address is a member key's: the name says nothing.
    pub member_key: bool,
    /// The nickname they had, plain or sealed under the names key.
    pub nickname: String,
    pub sealed_nickname: Vec<u8>,
}

/// By identity key.
pub type Names = HashMap<Vec<u8>, Named>;

/// Adds to `names` what each identity is called in `entries`, later
/// entries winning, so members who left are still named. The log was
/// verified as it was applied, so entries are only decoded here.
pub fn add_names(names: &mut Names, entries: &[Signed]) {
    for signed in entries {
        let Some(entry) = decode_entry(&signed.body) else {
            continue;
        };
        let (document, card) = match entry.change {
            Some(Change::SetNickname(n)) => {
                if let Some(named) = names.get_mut(&n.member) {
                    named.nickname = n.nickname;
                    named.sealed_nickname = n.sealed_nickname;
                }
                continue;
            }
            Some(Change::AddBot(b)) => {
                let Some(card) = b
                    .card
                    .and_then(|c| pb::BotCard::decode(c.body.as_slice()).ok())
                else {
                    continue;
                };
                (card.identity_document, Some(card.name))
            }
            // Nobody keeps a nickname over leaving and joining again.
            Some(Change::Join(j)) => {
                names.remove(&entry.author);
                (j.identity_document, None)
            }
            Some(Change::Found(f)) => (f.owner_document, None),
            Some(Change::UpdateIdentity(u)) => (u.document, None),
            Some(Change::RotateIdentity(r)) => (r.new_document, None),
            _ => continue,
        };
        if let Some(d) = document.and_then(|d| pb::IdentityDocument::decode(d.body.as_slice()).ok())
        {
            let named = names.entry(d.identity_key).or_default();
            named.name = card.unwrap_or(d.display_name);
            named.member_key = moose_core::address::Address::parse(&d.address)
                .is_ok_and(|a| moose_core::member::is_member_address(&a));
            named.address = d.address;
        }
    }
}

/// The newest log entries, newest first: `[{sequence, author, authorName,
/// time, kind, target?, targetName?}]`, `kind` the change's name and
/// `target` the member it acts on, named by `names` (see [`names`]).
/// The log was verified as it was applied, so entries are only decoded.
pub fn audit(log: &[Signed], names: &Names) -> Vec<Value> {
    log.iter()
        .rev()
        .take(AUDIT_ENTRIES)
        .filter_map(|signed| {
            let entry = decode_entry(&signed.body)?;
            let author = PublicKey::from_bytes(&entry.author).ok()?;
            let (kind, target): (&str, Option<Vec<u8>>) = match entry.change.as_ref()? {
                Change::AddBot(c) => ("added the bot", bot_of_card(c.card.as_ref())),
                Change::EditBot(c) => ("changed what this bot may do:", Some(c.bot.clone())),
                Change::RemoveBot(c) => ("removed the bot", Some(c.bot.clone())),
                Change::CreateWebhook(_) => ("created a webhook", None),
                Change::RotateWebhook(_) => ("changed a webhook's secret URL", None),
                Change::DeleteWebhook(_) => ("deleted a webhook", None),
                Change::Found(_) => ("founded the community", None),
                // Written by their app itself, after a suspension.
                Change::SetCommunity(c) if *c == pb::SetCommunity::default() => {
                    (moose_client::RENEWED, None)
                }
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
                Change::SetMemberRoles(c) => ("changed the roles of", Some(c.member.clone())),
                Change::SetOverwrite(_) => ("changed a channel's permissions", None),
                Change::CreateInvite(_) => ("created an invite", None),
                Change::RevokeInvite(_) => ("revoked an invite", None),
                Change::Join(_) => ("joined", None),
                Change::Leave(_) => ("left", None),
                Change::Kick(c) => ("kicked", Some(c.member.clone())),
                Change::Ban(c) => ("banned", Some(c.member.clone())),
                Change::Unban(c) => ("unbanned", Some(c.member.clone())),
                Change::Timeout(c) => ("timed out", Some(c.member.clone())),
                Change::SetNickname(c) => ("changed the nickname of", Some(c.member.clone())),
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
                Change::TakeOver(c) => ("took over the community from", Some(c.from.clone())),
            };
            let mut v = json!({
                "sequence": entry.sequence,
                "author": hex(&author),
                "authorName": names.get(author.as_bytes().as_slice()).map(|n| &n.name),
                "time": entry.created_at,
                "kind": kind,
            });
            if let Some(target) = target.and_then(|t| PublicKey::from_bytes(&t).ok()) {
                v["target"] = json!(hex(&target));
                v["targetName"] = json!(names.get(target.as_bytes().as_slice()).map(|n| &n.name));
            }
            Some(v)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_proto::v1::CommunityEntry;

    fn key() -> PublicKey {
        moose_core::keys::SigningKey::generate().public()
    }

    fn entry(change: Change) -> Signed {
        let body = CommunityEntry {
            change: Some(change),
            ..Default::default()
        };
        Signed {
            body: body.encode_to_vec(),
            ..Default::default()
        }
    }

    fn change(old: PublicKey, new: PublicKey) -> Signed {
        let statement = pb::RotationStatement {
            old_identity_key: old.to_vec(),
            new_identity_key: new.to_vec(),
            ..Default::default()
        };
        entry(Change::RotateIdentity(pb::RotateIdentity {
            statement: Some(Signed {
                body: statement.encode_to_vec(),
                ..Default::default()
            }),
            ..Default::default()
        }))
    }

    #[test]
    fn someone_banned_keeps_the_name_and_nickname_the_log_last_gave_them() {
        let document = |name: &str| {
            Some(Signed {
                body: pb::IdentityDocument {
                    identity_key: vec![7; 32],
                    display_name: name.into(),
                    address: "bo@a.example".into(),
                    ..Default::default()
                }
                .encode_to_vec(),
                ..Default::default()
            })
        };
        let entry = |change| Signed {
            body: CommunityEntry {
                author: vec![7; 32],
                change: Some(change),
                ..Default::default()
            }
            .encode_to_vec(),
            ..Default::default()
        };
        let join = || {
            entry(Change::Join(pb::Join {
                identity_document: document("Bo"),
                ..Default::default()
            }))
        };
        let mut names = Names::new();
        let log = [
            join(),
            entry(Change::SetNickname(pb::SetNickname {
                member: vec![7; 32],
                nickname: "Captain".into(),
                ..Default::default()
            })),
            entry(Change::UpdateIdentity(pb::UpdateIdentity {
                document: document("Bob"),
            })),
            entry(Change::Ban(pb::Ban {
                member: vec![7; 32],
                ..Default::default()
            })),
        ];
        add_names(&mut names, &log);
        let bo = &names[[7; 32].as_slice()];
        assert_eq!((bo.name.as_str(), bo.nickname.as_str()), ("Bob", "Captain"));

        add_names(&mut names, &[join()]);
        assert_eq!(names[[7; 32].as_slice()].nickname, "");
    }

    #[test]
    fn a_removal_names_whom_it_took_out_by_the_key_they_have_now() {
        let [first, second, third] = [key(), key(), key()];
        let kick = entry(Change::Kick(pb::Kick {
            member: first.to_vec(),
            ..Default::default()
        }));
        let log = [kick, change(first, second), change(second, third)];
        let query = crate::audit::Query {
            person: Vec::new(),
            kind: None,
            limit: 10,
        };
        let page = crate::audit::read(&log, &BTreeMap::new(), &Default::default(), &query);
        let entries = page["entries"].as_array().unwrap();
        assert_eq!(entries.last().unwrap()["removed"], json!(hex(&third)));
    }

    #[test]
    fn someones_keys_are_found_from_any_of_them() {
        let [first, second, third, other, others] = [key(), key(), key(), key(), key()];
        let log = [
            change(first, second),
            change(other, others),
            change(second, third),
        ];
        for one in [first, second, third] {
            assert_eq!(keys_of(&log, &BTreeMap::new(), one), [third, second, first]);
        }
        assert_eq!(keys_of(&[], &BTreeMap::new(), first), [first]);
    }

    #[test]
    fn a_rotation_that_only_disputed_an_identity_joins_nobodys_keys() {
        let [attacker, member] = [key(), key()];
        let kick = entry(Change::Kick(pb::Kick {
            member: attacker.to_vec(),
            ..Default::default()
        }));
        let roles = |member: PublicKey, roles: Vec<u64>| {
            entry(Change::SetMemberRoles(pb::SetMemberRoles {
                member: member.to_vec(),
                roles,
            }))
        };
        // The log keeps a rotation by a replaced recovery key, naming a
        // member's key, and holds both keys disputed by it.
        let log = [
            kick,
            roles(attacker, vec![5]),
            change(attacker, member),
            roles(member, Vec::new()),
        ];
        let disputed = BTreeMap::from([(attacker, 2), (member, 2)]);
        assert_eq!(keys_of(&log, &disputed, attacker), [attacker]);
        assert_eq!(keys_of(&log, &disputed, member), [member]);
        let query = crate::audit::Query {
            person: Vec::new(),
            kind: None,
            limit: 10,
        };
        let page = crate::audit::read(&log, &disputed, &Default::default(), &query);
        let entries = page["entries"].as_array().unwrap();
        assert_eq!(entries.last().unwrap()["removed"], json!(hex(&attacker)));
        // The member had no roles, so emptying them takes none away.
        let newest = entries.first().unwrap()["parts"].to_string();
        assert!(!newest.contains("took from"), "{newest}");
    }
}
