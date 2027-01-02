//! How long the fields of a new entry may be that replay takes at any
//! length: sealed values above all, which no one without the names key can
//! judge by what they say.

use moose_proto::Message;
use moose_proto::v1::{self as pb, CommunityEntry, community_entry::Change as C};

use super::{EntryError, MAX_ROLES};
use crate::names::{Field, MAX_OLDER};

/// What an entry may hold beyond the fields this release knows, so one a
/// later release adds is still taken here.
const UNKNOWN_BYTES: usize = 1024;
/// A names key's id, as `names::KeyId`.
const KEY_ID_BYTES: usize = 16;
/// An invite's code: apps make 17 bytes.
const INVITE_CODE_BYTES: usize = 64;
/// A signed statement of fixed fields: keys, hashes, times and a domain.
const STATEMENT_BYTES: usize = 1024;
/// An entry that offers the community to somebody, with the order for it.
const OFFER_BYTES: usize = 2048;

/// Checks that a new entry, whose signed body is `body_bytes` long, holds
/// no field longer than its purpose needs. Judged only where a server
/// takes an entry made now, never on replay, a copy or an entry relayed:
/// earlier releases took longer ones, and a log that holds one must still
/// open everywhere. [`super::Community::apply`] limits the other fields.
///
/// Every field is named below, so adding one asks for its limit.
pub fn check_lengths(entry: &CommunityEntry, body_bytes: usize) -> Result<(), EntryError> {
    if body_bytes.saturating_sub(entry.encoded_len()) > UNKNOWN_BYTES {
        return Err(EntryError::Limit("fields this server doesn't know"));
    }
    if let Some(pb::NamesKeyStep { key_id, older }) = &entry.names_key {
        at_most(key_id, KEY_ID_BYTES, "names key id")?;
        if older.len() > MAX_OLDER {
            return Err(EntryError::Limit("older names keys"));
        }
        for pb::OlderKey {
            key_id,
            sealed: key,
        } in older
        {
            at_most(key_id, KEY_ID_BYTES, "names key id")?;
            sealed(key, Field::OlderKey)?;
        }
    }
    let Some(change) = &entry.change else {
        return Ok(());
    };
    match change {
        C::Found(pb::Found {
            everyone: _,
            name: _,
            owner_document: _,
            kind: _,
            names_key_id,
            sealed_name,
        }) => {
            at_most(names_key_id, KEY_ID_BYTES, "names key id")?;
            sealed(sealed_name, Field::CommunityName)
        }
        C::SetCommunity(pb::SetCommunity {
            name: _,
            icon: _,
            join_policy: _,
            retention_days: _,
            verification_level: _,
            automod: _,
            offer_to,
            offer_order,
            message_timer_seconds: _,
            names_key_id,
            sealed_name,
        }) => {
            at_most(given(offer_to), 32, "member's key")?;
            statements(offer_order)?;
            at_most(given(names_key_id), KEY_ID_BYTES, "names key id")?;
            sealed(given(sealed_name), Field::CommunityName)
        }
        C::CreateCategory(pb::CreateCategory {
            name: _,
            position: _,
            sealed_name,
        }) => sealed(sealed_name, Field::CategoryName),
        C::EditCategory(pb::EditCategory {
            category: _,
            name: _,
            position: _,
            sealed_name,
        }) => sealed(given(sealed_name), Field::CategoryName),
        C::CreateChannel(pb::CreateChannel {
            kind: _,
            name: _,
            category: _,
            topic: _,
            position: _,
            slowmode_seconds: _,
            forum: _,
            library: _,
            sealed_name,
            sealed_topic,
        }) => {
            sealed(sealed_name, Field::ChannelName)?;
            sealed(sealed_topic, Field::ChannelTopic)
        }
        C::EditChannel(pb::EditChannel {
            channel: _,
            name: _,
            topic: _,
            category: _,
            position: _,
            synced_with_category: _,
            slowmode_seconds: _,
            sealed_name,
            sealed_topic,
            tags,
            signed_until: _,
        }) => {
            sealed(given(sealed_name), Field::ChannelName)?;
            sealed(given(sealed_topic), Field::ChannelTopic)?;
            for pb::ForumTag {
                id: _,
                name: _,
                sealed_name,
            } in tags.iter().flat_map(|t| &t.tags)
            {
                sealed(sealed_name, Field::TagName)?;
            }
            Ok(())
        }
        C::CreateRole(pb::CreateRole {
            name: _,
            color: _,
            permissions: _,
            hoist: _,
            mentionable: _,
            sealed_name,
        }) => sealed(sealed_name, Field::RoleName),
        C::EditRole(pb::EditRole {
            role: _,
            name: _,
            color: _,
            permissions: _,
            hoist: _,
            mentionable: _,
            sealed_name,
        }) => sealed(given(sealed_name), Field::RoleName),
        // A role named twice counts once, so replay takes any number.
        C::SetMemberRoles(pb::SetMemberRoles { member: _, roles }) if roles.len() > MAX_ROLES => {
            Err(EntryError::Limit("roles"))
        }
        C::Join(pb::Join {
            invite_code,
            identity_document: _,
            code_proof: _,
            code_hash,
        }) => {
            at_most(invite_code, INVITE_CODE_BYTES, "invite code")?;
            at_most(code_hash, 32, "invite code hash")
        }
        C::Ban(pb::Ban {
            suspend: _,
            member: _,
            reason: _,
            sealed_reason,
        }) => sealed(sealed_reason, Field::BanReason),
        C::SetNickname(pb::SetNickname {
            member: _,
            nickname: _,
            sealed_nickname,
        }) => sealed(sealed_nickname, Field::Nickname),
        C::RotateIdentity(pb::RotateIdentity {
            statement,
            new_document: _,
        })
        | C::ChangeRecovery(pb::ChangeRecovery { statement }) => statements(statement),
        // Nothing of any length that replay takes: ids, keys, a document,
        // a card or lists it checks item by item; or a kind no log takes.
        C::SetMemberRoles(_)
        | C::DeleteCategory(_)
        | C::DeleteChannel(_)
        | C::DeleteRole(_)
        | C::MoveRole(_)
        | C::SetOverwrite(_)
        | C::CreateInvite(_)
        | C::RevokeInvite(_)
        | C::Leave(_)
        | C::Kick(_)
        | C::Unban(_)
        | C::Timeout(_)
        | C::DeleteMessage(_)
        | C::UpdateIdentity(_)
        | C::BindIdentity(_)
        | C::HubMove(_)
        | C::ReplicaSet(_)
        | C::LostBranch(_)
        | C::TakeOver(_)
        | C::AddBot(_)
        | C::EditBot(_)
        | C::RemoveBot(_)
        | C::CreateWebhook(_)
        | C::RotateWebhook(_)
        | C::DeleteWebhook(_) => Ok(()),
        C::NewBeginning(pb::NewBeginning {
            replaces_sequence: _,
            replaces_hash: _,
            parted_sequence: _,
            known_after: _,
            known: _,
            owner_since,
        }) => {
            let shown = owner_since.iter().flat_map(|s| [&s.offer, &s.taken]);
            { shown.flatten() }.try_for_each(|s| at_most(&s.body, OFFER_BYTES, "entry"))
        }
    }
}

fn given(field: &Option<Vec<u8>>) -> &[u8] {
    field.as_deref().unwrap_or_default()
}

fn at_most(value: &[u8], most: usize, what: &'static str) -> Result<(), EntryError> {
    if value.len() > most {
        return Err(EntryError::Limit(what));
    }
    Ok(())
}

fn sealed(value: &[u8], field: Field) -> Result<(), EntryError> {
    let most = field.max_sealed().expect("a name's characters are limited");
    at_most(value, most, "sealed name")
}

fn statements<'a>(signed: impl IntoIterator<Item = &'a pb::Signed>) -> Result<(), EntryError> {
    signed
        .into_iter()
        .try_for_each(|s| at_most(&s.body, STATEMENT_BYTES, "signed statement"))
}
