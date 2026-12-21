//! Names sealed under a community's or conversation's names key, so the
//! server holding the log sees placeholders instead of what members call
//! things.
//!
//! A log names its key by [`key_id`] (in `Found` or `SetCommunity`); the
//! key itself travels only between members (inside sealed messages, invites
//! and links). The key is derived from the identity key of whoever named
//! it and the id's random salt, so every device of that identity can derive
//! it again ([`recover`]) even if the device that made it is lost before
//! sending anything. A sealed value is `check (8) ‖ nonce (24) ‖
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

use hkdf::Hkdf;

use crate::community::Community;
use crate::keys::{SigningKey, random_bytes};

/// A names key.
pub type NamesKey = [u8; 32];
/// What a log names its names key by: a random salt (8 bytes) and the key's
/// check (8 bytes).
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
const DERIVE_LABEL: &[u8] = b"comvoip.v1 names-key derive";
const SALT: usize = 8;
const CHECK: usize = 8;
const NONCE: usize = 24;
const TAG: usize = 16;
const MIN_PLAIN: usize = 32;

/// A new names key for a log `identity` names, and the id the log names it
/// by.
pub fn new_key(identity: &SigningKey) -> (NamesKey, KeyId) {
    let salt: [u8; SALT] = random_bytes();
    let key = derive(identity, &salt);
    (key, key_id(salt, &key))
}

/// The key `identity` named a log's names key by `id` with, if it did.
pub fn recover(identity: &SigningKey, id: &KeyId) -> Option<NamesKey> {
    let salt: [u8; SALT] = id[..SALT].try_into().expect("8 of 16 bytes");
    let key = derive(identity, &salt);
    names(id, &key).then_some(key)
}

fn derive(identity: &SigningKey, salt: &[u8; SALT]) -> NamesKey {
    let seed = zeroize::Zeroizing::new(identity.to_seed());
    let mut key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt), seed.as_ref())
        .expand(DERIVE_LABEL, &mut key)
        .expect("32 bytes is a valid HKDF length");
    key
}

/// The id naming `key` with `salt`.
pub fn key_id(salt: [u8; SALT], key: &NamesKey) -> KeyId {
    let mut id = [0u8; 16];
    id[..SALT].copy_from_slice(&salt);
    id[SALT..].copy_from_slice(&check(key));
    id
}

/// Whether `id` names `key`.
pub fn names(id: &KeyId, key: &NamesKey) -> bool {
    id[SALT..] == check(key)
}

fn check(key: &NamesKey) -> [u8; CHECK] {
    let digest = Sha256::new()
        .chain_update(KEY_ID_LABEL)
        .chain_update(key)
        .finalize();
    digest[..CHECK].try_into().expect("8 of 32 bytes")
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
    /// Why someone was removed or timed out.
    Reason,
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
            Field::Reason => b"comvoip.v1 name reason",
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
            Field::ChannelTopic | Field::BanReason | Field::Reason => Some(1024),
            Field::Nickname => Some(32),
            Field::Profile => None,
        }
    }

    /// The most bytes [`seal`] makes of a value this field allows (four to
    /// a character at most); none for profiles.
    pub fn max_sealed(self) -> Option<usize> {
        self.max_chars()
            .map(|chars| CHECK + NONCE + padded(4 * chars) + TAG)
    }
}

/// The bytes a value of `len` bytes is padded to, its length before it.
fn padded(len: usize) -> usize {
    (4 + len).next_power_of_two().max(MIN_PLAIN)
}

/// Seals `value` for `field` under `key`.
pub fn seal(key: &NamesKey, field: Field, value: &[u8]) -> Vec<u8> {
    let len = u32::try_from(value.len()).expect("a name is far below 4 GiB");
    let padded = padded(value.len());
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
    let mut out = check(key).to_vec();
    out.extend_from_slice(&nonce);
    out.extend(ciphertext);
    out
}

/// Opens a value sealed for `field` under `key`: `None` when it was sealed
/// under another key or for another field, was changed, or is malformed.
pub fn open(key: &NamesKey, field: Field, sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < CHECK + NONCE + TAG || sealed[..CHECK] != check(key) {
        return None;
    }
    let (nonce, ciphertext) = sealed[CHECK..].split_at(NONCE);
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

/// A nickname as last set, plain or sealed; empty when it can't be read.
pub fn open_nickname(key: Option<&NamesKey>, plain: &str, sealed: &[u8]) -> String {
    if sealed.is_empty() {
        return plain.to_owned();
    }
    key.and_then(|key| open_text(key, Field::Nickname, sealed))
        .unwrap_or_default()
}

/// `community` with every name as [`show`] gives it, opened with `key`
/// where the log names that key.
pub fn shown(community: &Community, key: Option<&NamesKey>) -> Community {
    let key = key.filter(|k| community.names_key_id.is_some_and(|id| names(&id, k)));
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
/// empty: clearing one says nothing). A founding entry's own name is sealed
/// only where the entry already names `key` (see [`new_key`]).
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
            let named =
                <KeyId>::try_from(c.names_key_id.as_slice()).is_ok_and(|id| names(&id, key));
            if named && !community {
                fill(Field::CommunityName, &mut c.name, &mut c.sealed_name);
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
        Change::Kick(c) => fill(Field::Reason, &mut c.reason, &mut c.sealed_reason),
        Change::Timeout(c) => fill(Field::Reason, &mut c.reason, &mut c.sealed_reason),
        Change::SetNickname(c) => fill(Field::Nickname, &mut c.nickname, &mut c.sealed_nickname),
        _ => {}
    }
}

/// A `SetCommunity` naming a key by `id` for a log whose founding named
/// none.
pub fn naming(id: &KeyId) -> Change {
    Change::SetCommunity(pb::SetCommunity {
        names_key_id: Some(id.to_vec()),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests;
