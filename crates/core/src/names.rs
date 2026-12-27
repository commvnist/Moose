//! Names sealed under a community's or conversation's names key, so the
//! server holding the log sees placeholders instead of what members call
//! things.
//!
//! A log names its first key by [`key_id`] (in `Found` or `SetCommunity`),
//! and a new one in the entry that writes the first name after someone who
//! holds the key is gone (`NamesKeyStep`); each new key's step holds the one
//! before it, sealed, so whoever has the newest reads every name
//! ([`NamesKeys`]). The keys themselves travel only between members (inside
//! sealed messages, invites and links). A key is derived from the identity key of whoever named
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

use std::collections::{BTreeMap, BTreeSet};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use moose_proto::v1::{self as pb, community_entry::Change};
use sha2::{Digest, Sha256};

use hkdf::Hkdf;

use crate::community::Community;
use crate::keys::{PublicKey, SigningKey, random_bytes};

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

const KEY_ID_LABEL: &[u8] = b"moose.v1 names-key";
const DERIVE_LABEL: &[u8] = b"moose.v1 names-key derive";
const SALT: usize = 8;
const CHECK: usize = 8;
/// The most older keys one step links ([`next_step`]).
pub const MAX_OLDER: usize = 4;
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

/// The half of a key's id that tells it from others, which a value sealed
/// under it starts with.
pub type Check = [u8; CHECK];

/// The check of the key `id` names.
pub fn check_of(id: &KeyId) -> Check {
    id[SALT..].try_into().expect("8 of 16 bytes")
}

/// The check of `key`.
pub fn check(key: &NamesKey) -> Check {
    let digest = Sha256::new()
        .chain_update(KEY_ID_LABEL)
        .chain_update(key)
        .finalize();
    digest[..CHECK].try_into().expect("8 of 32 bytes")
}

/// The keys one log names that a member holds: those given to them, and
/// every older one these open.
#[derive(Clone, Debug, Default)]
pub struct NamesKeys {
    keys: BTreeMap<Check, NamesKey>,
    /// Those held that no other one held opens.
    roots: Vec<NamesKey>,
}

impl NamesKeys {
    /// What `given` opens in `log`; keys it doesn't name are left out.
    pub fn of(log: &Community, given: impl IntoIterator<Item = NamesKey>) -> Self {
        let mut keys = Self::default();
        for key in given {
            keys.learn(log, key);
        }
        keys
    }

    /// Takes `key` in, and each older one it opens. False, changing
    /// nothing, where `log` doesn't name it or it is held.
    pub fn learn(&mut self, log: &Community, key: NamesKey) -> bool {
        if self.holds(&key) || log.names_key(&check(&key)).is_none() {
            return false;
        }
        let mut opened = vec![key];
        while let Some(next) = opened.pop() {
            let check = check(&next);
            if self.keys.insert(check, next).is_some() {
                self.roots.retain(|root| *root != next);
                continue;
            }
            let Some(step) = log.names_steps.get(&check) else {
                continue;
            };
            opened.extend(step.older.iter().filter_map(|(id, sealed)| {
                let older = open(&next, Field::OlderKey, sealed)?.try_into().ok()?;
                (names(id, &older) && log.names_key(&check_of(id)).is_some()).then_some(older)
            }));
        }
        self.roots.push(key);
        true
    }

    pub fn holds(&self, key: &NamesKey) -> bool {
        self.keys.get(&check(key)) == Some(key)
    }

    /// The key `id` names, if held.
    pub fn get(&self, id: &KeyId) -> Option<NamesKey> {
        self.keys.get(&check_of(id)).copied()
    }

    /// The fewest of the keys held that open all of them, in the order
    /// they came.
    pub fn roots(&self) -> &[NamesKey] {
        &self.roots
    }

    /// The newest key held of those `log` names.
    pub fn newest(&self, log: &Community) -> Option<NamesKey> {
        self.newest_first(log).into_iter().next()
    }

    /// The one that is the log's newest, or opens it, before the others: a
    /// failover's losing side names keys that come later in the order and
    /// seal nothing new.
    fn newest_first(&self, log: &Community) -> Vec<NamesKey> {
        let mut roots = self.roots.clone();
        let newest = log.names_key_newest.and_then(|id| self.get(&id));
        let opens_newest = |key: &NamesKey| {
            newest.is_some_and(|n| n == *key || NamesKeys::of(log, [*key]).holds(&n))
        };
        let named = |key: &NamesKey| log.names_steps.get(&check(key)).map(|s| s.order);
        roots.sort_by_cached_key(|key| std::cmp::Reverse((opens_newest(key), named(key))));
        roots
    }

    /// The key held that opens the most names others wrote, of several alike
    /// the newest.
    pub fn opens_most(&self, log: &Community) -> Option<NamesKey> {
        if self.roots.len() < 2 {
            return self.newest(log);
        }
        self.to_link(log).into_iter().next()
    }

    /// The keys the next one links: those held that no other one held opens,
    /// or [`MAX_OLDER`] of them. First comes whichever opens the most names
    /// that those before it don't, then, where none opens any more, the next
    /// of whoever made the fewest of those before. So a member who names many
    /// keys, or long chains of them, pushes out none that opens names, nor
    /// another member's.
    fn to_link(&self, log: &Community) -> Vec<NamesKey> {
        struct Root {
            key: NamesKey,
            by: Option<PublicKey>,
            opens: usize,
            names: BTreeSet<usize>,
            named: Option<usize>,
        }
        let names = names_under(log);
        let roots = self.roots.iter().map(|key| {
            let (step, opened) = (
                log.names_steps.get(&check(key)),
                NamesKeys::of(log, [*key]).keys,
            );
            let by = step.map(|s| s.by);
            let opens = |(_, (under, whose)): &(usize, &(Check, Option<PublicKey>))| {
                // Anyone can put a name of their own under a key of theirs.
                opened.contains_key(under) && (whose.is_none() || *whose != by)
            };
            Root {
                key: *key,
                by,
                opens: opened.len(),
                names: names
                    .iter()
                    .enumerate()
                    .filter(opens)
                    .map(|(n, _)| n)
                    .collect(),
                named: step.map(|s| s.order),
            }
        });
        let mut roots: Vec<Root> = roots.collect();
        let (mut linked, mut makers) = (Vec::new(), Vec::new());
        let mut open = BTreeSet::new();
        while linked.len() < MAX_OLDER {
            let next = roots.iter().enumerate().max_by_key(|(_, root)| {
                let made = makers.iter().filter(|by| **by == root.by).count();
                let more = root.names.difference(&open).count();
                (more, std::cmp::Reverse(made), root.opens, root.named)
            });
            let Some(root) = next.map(|(n, _)| n).map(|n| roots.swap_remove(n)) else {
                break;
            };
            open.extend(root.names);
            makers.push(root.by);
            linked.push(root.key);
        }
        linked
    }

    /// The key that opens `sealed`, by the check it starts with.
    fn opening(&self, sealed: &[u8]) -> Option<&NamesKey> {
        self.keys.get(sealed.first_chunk::<CHECK>()?)
    }

    /// [`open`], under whichever key held opens it.
    pub fn open(&self, field: Field, sealed: &[u8]) -> Option<Vec<u8>> {
        open(self.opening(sealed)?, field, sealed)
    }

    fn open_text(&self, field: Field, sealed: &[u8]) -> Option<String> {
        open_text(self.opening(sealed)?, field, sealed)
    }
}

/// The key each sealed name in `log` is under now, by its check, with the
/// member whose own name it is.
fn names_under(log: &Community) -> Vec<(Check, Option<PublicKey>)> {
    let categories = log.categories.values().map(|c| &c.sealed_name);
    let channels = log.channels.values();
    let channels = channels.flat_map(|c| [&c.sealed_name, &c.sealed_topic]);
    let shared = [&log.sealed_name].into_iter().chain(categories);
    let shared = (shared.chain(channels)).chain(log.roles.values().map(|r| &r.sealed_name));
    let members = log.members.iter();
    let members = members.map(|(who, m)| (&m.sealed_nickname, Some(*who)));
    let all = shared.map(|sealed| (sealed, None)).chain(members);
    all.filter_map(|(sealed, whose)| Some((*sealed.first_chunk::<CHECK>()?, whose)))
        .collect()
}

/// A new key by `identity` for the names `log` is given from the next entry
/// on, and the step that names it, linking what `held` holds.
pub fn next_step(
    identity: &SigningKey,
    log: &Community,
    held: &NamesKeys,
) -> (NamesKey, pb::NamesKeyStep) {
    let (key, id) = new_key(identity);
    let linked = held.to_link(log).into_iter();
    let older = linked
        .filter_map(|older| {
            Some(pb::OlderKey {
                key_id: log.names_key(&check(&older))?.to_vec(),
                sealed: seal(&key, Field::OlderKey, &older),
            })
        })
        .collect();
    let key_id = id.to_vec();
    (key, pb::NamesKeyStep { key_id, older })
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
    /// An older names key, under a newer one.
    OlderKey,
    /// A member's status ([`crate::status`]).
    Status,
}

impl Field {
    fn label(self) -> &'static [u8] {
        match self {
            Field::CommunityName => b"moose.v1 name community",
            Field::CategoryName => b"moose.v1 name category",
            Field::ChannelName => b"moose.v1 name channel",
            Field::ChannelTopic => b"moose.v1 name topic",
            Field::RoleName => b"moose.v1 name role",
            Field::Nickname => b"moose.v1 name nickname",
            Field::BanReason => b"moose.v1 name ban-reason",
            Field::Reason => b"moose.v1 name reason",
            Field::Profile => b"moose.v1 name profile",
            Field::OlderKey => b"moose.v1 name older-key",
            Field::Status => b"moose.v1 name status",
        }
    }

    /// The most characters a shown value of this field may hold, as the
    /// log's limits for the plain field; none for profiles and keys, which
    /// are bytes.
    fn max_chars(self) -> Option<usize> {
        match self {
            Field::CommunityName | Field::CategoryName | Field::ChannelName | Field::RoleName => {
                Some(100)
            }
            Field::ChannelTopic | Field::BanReason | Field::Reason => Some(1024),
            Field::Nickname => Some(32),
            Field::Profile | Field::OlderKey | Field::Status => None,
        }
    }

    /// The most bytes [`seal`] makes of a value this field allows (four to
    /// a character at most); none for profiles.
    pub fn max_sealed(self) -> Option<usize> {
        let bytes = match self {
            Field::OlderKey => 32,
            _ => 4 * self.max_chars()?,
        };
        Some(CHECK + NONCE + self.padded(bytes) + TAG)
    }

    /// The bytes a value of `len` bytes is padded to, its length before it.
    /// Statuses are all of one size, so none is told by it.
    fn padded(self, len: usize) -> usize {
        let least = match self {
            Field::Status => 512,
            _ => MIN_PLAIN,
        };
        (4 + len).next_power_of_two().max(least)
    }
}

/// Seals `value` for `field` under `key`.
pub fn seal(key: &NamesKey, field: Field, value: &[u8]) -> Vec<u8> {
    let len = u32::try_from(value.len()).expect("a name is far below 4 GiB");
    let padded = field.padded(value.len());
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

/// Opens a community's or conversation's sealed name with `key`, from a
/// link, or with one `steps` lead back to from it
/// ([`Community::steps_to_name`]).
pub fn open_name(key: &NamesKey, sealed: &[u8], steps: &[pb::NamesKeyStep]) -> Option<String> {
    let mut key = *key;
    for step in steps {
        if check(&key) == sealed.get(..CHECK)? {
            break;
        }
        let id = KeyId::try_from(step.key_id.as_slice()).ok()?;
        if !names(&id, &key) {
            continue;
        }
        let mut links = step.older.iter();
        key = links.find_map(|older| {
            let opened = open(&key, Field::OlderKey, &older.sealed)?;
            opened.try_into().ok()
        })?;
    }
    open_text(&key, Field::CommunityName, sealed)
}

/// What a field shows: the plain text where nothing is sealed, the sealed
/// text where one of `keys` opens it, and [`PLACEHOLDER`] otherwise.
pub fn show(keys: &NamesKeys, field: Field, plain: &str, sealed: &[u8]) -> String {
    if sealed.is_empty() {
        return plain.to_owned();
    }
    keys.open_text(field, sealed)
        .unwrap_or_else(|| PLACEHOLDER.to_owned())
}

/// A nickname as last set, plain or sealed; empty when it can't be read.
pub fn open_nickname(keys: &NamesKeys, plain: &str, sealed: &[u8]) -> String {
    if sealed.is_empty() {
        return plain.to_owned();
    }
    keys.open_text(Field::Nickname, sealed).unwrap_or_default()
}

/// `community` with every name as [`show`] gives it, opened with `keys`.
pub fn shown(community: &Community, keys: &NamesKeys) -> Community {
    let mut c = community.clone();
    c.name = show(keys, Field::CommunityName, &c.name, &c.sealed_name);
    for category in c.categories.values_mut() {
        category.name = show(
            keys,
            Field::CategoryName,
            &category.name,
            &category.sealed_name,
        );
    }
    for channel in c.channels.values_mut() {
        channel.name = show(
            keys,
            Field::ChannelName,
            &channel.name,
            &channel.sealed_name,
        );
        channel.topic = show(
            keys,
            Field::ChannelTopic,
            &channel.topic,
            &channel.sealed_topic,
        );
    }
    for role in c.roles.values_mut() {
        role.name = show(keys, Field::RoleName, &role.name, &role.sealed_name);
    }
    for member in c.members.values_mut() {
        member.nickname = show(
            keys,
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
        *reason = show(keys, Field::BanReason, reason, sealed);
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

/// Whether `change` sets a name that [`seal_change`] seals.
pub fn writes_name(change: &Change, community: bool) -> bool {
    let mut sealed = change.clone();
    seal_change(&mut sealed, &[0; 32], community);
    sealed != *change
}

/// `who`'s own nickname written again, for an entry that names a key and
/// shows nobody another name: sealed as it is, or, where it was written
/// plain or there is none, under the log's first key, which every release
/// opens, or the newest of `held` where it lacks that. None where it holds
/// none.
pub fn nickname_again(log: &Community, held: &NamesKeys, who: &PublicKey) -> Option<Change> {
    let member = log.members.get(who)?;
    let sealed_nickname = if member.sealed_nickname.is_empty() {
        let first = held.get(&log.names_key_id?);
        let key = first.or_else(|| held.newest(log))?;
        seal(&key, Field::Nickname, member.nickname.as_bytes())
    } else {
        member.sealed_nickname.clone()
    };
    Some(Change::SetNickname(pb::SetNickname {
        member: who.to_vec(),
        nickname: other_placeholder(&member.nickname).to_owned(),
        sealed_nickname,
    }))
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
