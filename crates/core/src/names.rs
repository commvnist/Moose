//! Names sealed under a community's or conversation's names key, so the
//! server holding the log sees placeholders instead of what members call
//! things.
//!
//! A log names its key by [`key_id`] (in `Found` or `SetCommunity`); the
//! key itself travels only between members (inside sealed messages, invites
//! and links). A sealed value is `key_id (16) ‖ nonce (24) ‖
//! XChaCha20-Poly1305(length (4, big-endian) ‖ text ‖ zero padding)`, the
//! plaintext padded to a power of two of at least 32 bytes, with the
//! field's label as associated data, so a value cannot be moved to another
//! kind of field.
//!
//! The replay never judges sealed values: [`shown`] applies the display
//! rules, so apps of every version agree on what the log holds.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use comvoip_proto::v1::{self as pb, community_entry::Change};
use sha2::{Digest, Sha256};

use crate::community::Community;
use crate::keys::random_bytes;

/// A names key.
pub type NamesKey = [u8; 32];
/// What a log names its names key by.
pub type KeyId = [u8; 16];

/// What a writer puts in a plain field beside a sealed value, which apps
/// from before sealed names show.
pub const PLACEHOLDER: &str = "…";

/// The placeholder a sealed value takes where [`PLACEHOLDER`] would equal
/// the plain value it replaces (a nickname, which older replays refuse to
/// set to what it already is).
pub const OTHER_PLACEHOLDER: &str = "⋯";

/// The placeholder other than `current`.
pub fn other_placeholder(current: &str) -> &'static str {
    if current == PLACEHOLDER {
        OTHER_PLACEHOLDER
    } else {
        PLACEHOLDER
    }
}

const KEY_ID_LABEL: &[u8] = b"comvoip.v1 names-key";
const ID: usize = 16;
const NONCE: usize = 24;
const TAG: usize = 16;
const MIN_PLAIN: usize = 32;

/// A new random names key.
pub fn new_key() -> NamesKey {
    random_bytes()
}

/// The id a log names `key` by.
pub fn key_id(key: &NamesKey) -> KeyId {
    let digest = Sha256::new()
        .chain_update(KEY_ID_LABEL)
        .chain_update(key)
        .finalize();
    digest[..ID].try_into().expect("16 of 32 bytes")
}

/// The kind of field a sealed value fills, bound into its seal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    CommunityName,
    CategoryName,
    ChannelName,
    ChannelTopic,
    RoleName,
    Nickname,
    BanReason,
    /// A member's profile (identity document and binding) behind a member
    /// key.
    Profile,
}

impl Field {
    fn label(self) -> &'static [u8] {
        match self {
            Field::CommunityName => b"comvoip.v1 name community",
            Field::CategoryName => b"comvoip.v1 name category",
            Field::ChannelName => b"comvoip.v1 name channel",
            Field::ChannelTopic => b"comvoip.v1 name topic",
            Field::RoleName => b"comvoip.v1 name role",
            Field::Nickname => b"comvoip.v1 name nickname",
            Field::BanReason => b"comvoip.v1 name ban-reason",
            Field::Profile => b"comvoip.v1 name profile",
        }
    }

    /// The most characters a shown value of this field may hold, as the
    /// log's limits for the plain field; none for profiles, which are bytes.
    fn max_chars(self) -> Option<usize> {
        match self {
            Field::CommunityName | Field::CategoryName | Field::ChannelName | Field::RoleName => {
                Some(100)
            }
            Field::ChannelTopic | Field::BanReason => Some(1024),
            Field::Nickname => Some(32),
            Field::Profile => None,
        }
    }
}

/// Seals `value` for `field` under `key`.
pub fn seal(key: &NamesKey, field: Field, value: &[u8]) -> Vec<u8> {
    let len = u32::try_from(value.len()).expect("a name is far below 4 GiB");
    let padded = (4 + value.len()).next_power_of_two().max(MIN_PLAIN);
    let mut plain = Vec::with_capacity(padded);
    plain.extend_from_slice(&len.to_be_bytes());
    plain.extend_from_slice(value);
    plain.resize(padded, 0);
    let nonce: [u8; NONCE] = random_bytes();
    let ciphertext = XChaCha20Poly1305::new(key.into())
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &plain,
                aad: field.label(),
            },
        )
        .expect("XChaCha20-Poly1305 encryption cannot fail for in-memory buffers");
    let mut out = key_id(key).to_vec();
    out.extend_from_slice(&nonce);
    out.extend(ciphertext);
    out
}

/// Opens a value sealed for `field` under `key`: `None` when it was sealed
/// under another key or for another field, was changed, or is malformed.
pub fn open(key: &NamesKey, field: Field, sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < ID + NONCE + TAG || sealed[..ID] != key_id(key) {
        return None;
    }
    let (nonce, ciphertext) = sealed[ID..].split_at(NONCE);
    let plain = XChaCha20Poly1305::new(key.into())
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: field.label(),
            },
        )
        .ok()?;
    let (len, rest) = plain.split_first_chunk::<4>()?;
    let len = u32::from_be_bytes(*len) as usize;
    (len <= rest.len()).then(|| rest[..len].to_vec())
}

/// Opens a sealed text for `field`: `None` when it doesn't open, isn't
/// UTF-8, or is longer than the field allows.
pub fn open_text(key: &NamesKey, field: Field, sealed: &[u8]) -> Option<String> {
    let text = String::from_utf8(open(key, field, sealed)?).ok()?;
    let fits = field
        .max_chars()
        .is_none_or(|max| text.chars().count() <= max);
    fits.then_some(text)
}

/// What a field shows: the plain text where nothing is sealed, the sealed
/// text where it opens under `key`, and [`PLACEHOLDER`] otherwise.
pub fn show(key: Option<&NamesKey>, field: Field, plain: &str, sealed: &[u8]) -> String {
    if sealed.is_empty() {
        return plain.to_owned();
    }
    key.and_then(|key| open_text(key, field, sealed))
        .unwrap_or_else(|| PLACEHOLDER.to_owned())
}

/// `community` with every name as [`show`] gives it, opened with `key`
/// where the log names that key.
pub fn shown(community: &Community, key: Option<&NamesKey>) -> Community {
    let key = key.filter(|k| community.names_key_id == Some(key_id(k)));
    let mut c = community.clone();
    c.name = show(key, Field::CommunityName, &c.name, &c.sealed_name);
    for category in c.categories.values_mut() {
        category.name = show(
            key,
            Field::CategoryName,
            &category.name,
            &category.sealed_name,
        );
    }
    for channel in c.channels.values_mut() {
        channel.name = show(key, Field::ChannelName, &channel.name, &channel.sealed_name);
        channel.topic = show(
            key,
            Field::ChannelTopic,
            &channel.topic,
            &channel.sealed_topic,
        );
    }
    for role in c.roles.values_mut() {
        role.name = show(key, Field::RoleName, &role.name, &role.sealed_name);
    }
    for member in c.members.values_mut() {
        member.nickname = show(
            key,
            Field::Nickname,
            &member.nickname,
            &member.sealed_nickname,
        );
    }
    for (member, reason) in c.bans.iter_mut() {
        let sealed = c
            .sealed_ban_reasons
            .get(member)
            .map_or(&[][..], Vec::as_slice);
        *reason = show(key, Field::BanReason, reason, sealed);
    }
    c
}

/// Seals every name `change` sets under `key`, leaving [`PLACEHOLDER`] in
/// each non-empty plain field (an empty topic, nickname or reason stays
/// empty: clearing one says nothing). A founding entry also names the key.
/// A field already sealed is left as it is, so a change sealed once and
/// submitted again is not sealed twice.
///
/// A community's (space 0's) own name stays plain where `community` is
/// true: its invite page shows it to people who hold no key until invite
/// links carry the key (the release after sealed names).
pub fn seal_change(change: &mut Change, key: &NamesKey, community: bool) {
    // Seals `plain` into `sealed` unless something is sealed there already.
    let fill = |field: Field, plain: &mut String, sealed: &mut Vec<u8>| {
        if plain.is_empty() || !sealed.is_empty() {
            return;
        }
        *sealed = seal(key, field, plain.as_bytes());
        *plain = PLACEHOLDER.to_owned();
    };
    // The same for an edit's optional field, which only a set name fills.
    let fill_edit = |field: Field, plain: &mut Option<String>, sealed: &mut Option<Vec<u8>>| {
        // A cleared field (empty text) writes no name, so it stays unsealed.
        if let (Some(plain), None) = (plain.as_mut(), sealed.as_ref())
            && !plain.is_empty()
        {
            let mut value = Vec::new();
            fill(field, plain, &mut value);
            *sealed = Some(value);
        }
    };
    match change {
        Change::Found(c) => {
            if c.names_key_id.is_empty() {
                c.names_key_id = key_id(key).to_vec();
                if !community {
                    fill(Field::CommunityName, &mut c.name, &mut c.sealed_name);
                }
            }
        }
        Change::SetCommunity(c) if !community => {
            fill_edit(Field::CommunityName, &mut c.name, &mut c.sealed_name);
        }
        Change::CreateCategory(c) => fill(Field::CategoryName, &mut c.name, &mut c.sealed_name),
        Change::EditCategory(c) => fill_edit(Field::CategoryName, &mut c.name, &mut c.sealed_name),
        Change::CreateChannel(c) => {
            fill(Field::ChannelName, &mut c.name, &mut c.sealed_name);
            fill(Field::ChannelTopic, &mut c.topic, &mut c.sealed_topic);
        }
        Change::EditChannel(c) => {
            fill_edit(Field::ChannelName, &mut c.name, &mut c.sealed_name);
            fill_edit(Field::ChannelTopic, &mut c.topic, &mut c.sealed_topic);
        }
        Change::CreateRole(c) => fill(Field::RoleName, &mut c.name, &mut c.sealed_name),
        Change::EditRole(c) => fill_edit(Field::RoleName, &mut c.name, &mut c.sealed_name),
        Change::Ban(c) => fill(Field::BanReason, &mut c.reason, &mut c.sealed_reason),
        Change::SetNickname(c) => fill(Field::Nickname, &mut c.nickname, &mut c.sealed_nickname),
        _ => {}
    }
}

/// A `SetCommunity` naming `key` for a log whose founding named none.
pub fn naming(key: &NamesKey) -> Change {
    Change::SetCommunity(pb::SetCommunity {
        names_key_id: Some(key_id(key).to_vec()),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests;
