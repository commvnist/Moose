//! Names sealed under a community's or conversation's names key, so the
//! server holding the log sees placeholders instead of what members call
//! things. Key ids, checks and fields live in moose-log; sealing and opening
//! live here.

use std::collections::{BTreeMap, BTreeSet};

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, community_entry::Change};

use moose_crypto::keys::{PublicKey, random_bytes};
use moose_identity::secrets::Secret;
use moose_log::community::{Community, Hash, Id};

pub use moose_log::names::*;

/// The keys one log names that a member holds: those given to them, and
/// every older one these open. With them go the sealed names whose hashes
/// alone the log holds ([`moose_log::community::hashed`]).
#[derive(Clone, Debug, Default)]
pub struct NamesKeys {
    keys: BTreeMap<Check, NamesKey>,
    /// Those held that no other one held opens.
    roots: Vec<NamesKey>,
    /// The sealed names this member was given, by what they belong to and
    /// their hash: what the log holds says which of them stand. Those of an
    /// entry not yet in the log are under 0.
    sealed: BTreeMap<(Id, Hash), Vec<u8>>,
}

/// Where the names of an entry that isn't in the log yet are kept.
pub const NOT_LANDED: Id = 0;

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

    /// The one that is the log's newest, or opens it, before the others.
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
        let names = names_under(log, self);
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

    /// Keeps `sealed`, a name of what is at `place`.
    pub fn keep(&mut self, place: Id, sealed: Vec<u8>) {
        self.sealed.insert((place, hash_of(&sealed)), sealed);
    }

    /// The sealed name at `place` with this hash, if this member has it.
    pub fn sealed_at(&self, place: Id, hash: &Hash) -> Option<&[u8]> {
        self.sealed.get(&(place, *hash)).map(Vec::as_slice)
    }

    /// The sealed name with this hash, wherever it belongs.
    pub fn sealed_as(&self, hash: &Hash) -> Option<&[u8]> {
        let mut all = self.sealed.iter();
        all.find_map(|((_, of), sealed)| (of == hash).then_some(sealed.as_slice()))
    }

    /// Every sealed name kept, with its place.
    pub fn all_sealed(&self) -> impl Iterator<Item = (Id, &[u8])> {
        let all = self.sealed.iter();
        all.map(|((place, _), sealed)| (*place, sealed.as_slice()))
    }

    /// The entry with these hashes landed at `place`: what was kept for it
    /// before belongs there.
    pub fn landed(&mut self, place: Id, hashes: &[(Field, Hash)]) {
        for (_, hash) in hashes {
            if let Some(sealed) = self.sealed.remove(&(NOT_LANDED, *hash)) {
                self.sealed.insert((place, *hash), sealed);
            }
        }
    }

    /// Forgets the names of entries that never landed, but for those with
    /// these hashes.
    pub fn forget_not_landed(&mut self, but: &[Hash]) {
        self.sealed
            .retain(|(place, hash), _| *place != NOT_LANDED || but.contains(hash));
    }

    /// As [`show`], of a name at `place` that the log holds as `hash`.
    pub fn show_at(&self, field: Field, plain: &str, place: Id, hash: Option<&Hash>) -> String {
        let Some(hash) = hash else {
            return plain.to_owned();
        };
        self.sealed_at(place, hash)
            .and_then(|sealed| self.open_text(field, sealed))
            .unwrap_or_else(|| PLACEHOLDER.to_owned())
    }
}

/// The key each sealed name in `log` is under now, as far as `held` has it, by
/// its check, with the member whose own name it is.
fn names_under(log: &Community, held: &NamesKeys) -> Vec<(Check, Option<PublicKey>)> {
    let hashed = log.categories.keys().chain(log.channels.keys());
    let hashed = hashed.flat_map(|&place| {
        let hashes = log.hashes_at(place).into_iter();
        hashes.filter_map(move |(_, hash)| held.sealed_at(place, &hash))
    });
    let roles = log.roles.values().map(|r| &r.sealed_name);
    let shared = [&log.sealed_name].into_iter().chain(roles);
    let shared = shared.map(Vec::as_slice).chain(hashed);
    let members = log.members.iter();
    let members = members.map(|(who, m)| (m.sealed_nickname.as_slice(), Some(*who)));
    let all = shared.map(|sealed| (sealed, None)).chain(members);
    all.filter_map(|(sealed, whose)| Some((*sealed.first_chunk::<CHECK>()?, whose)))
        .collect()
}

/// A new key from the account secret `secret` for the names `log` is given from the next entry
/// on, and the step that names it, linking what `held` holds.
pub fn next_step(
    secret: &Secret,
    log: &Community,
    held: &NamesKeys,
) -> (NamesKey, pb::NamesKeyStep) {
    let (key, id) = new_key(secret);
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

/// What a person is called, as they sealed it; empty where it can't be read.
pub fn open_own_name(keys: &NamesKeys, sealed: &[u8]) -> String {
    keys.open_text(Field::Nickname, sealed).unwrap_or_default()
}

/// Seals what a person is called, which may be nothing.
pub fn seal_own_name(key: &NamesKey, name: &str) -> Vec<u8> {
    seal(key, Field::Nickname, name.as_bytes())
}

/// Automod's rules as they were sealed: none where they don't open, or break
/// the limits that whoever wrote them was to keep.
pub fn open_automod(keys: &NamesKeys, sealed: &[u8]) -> Option<Vec<pb::AutomodRule>> {
    let rules = keys.open(Field::Automod, sealed)?;
    let rules = pb::AutomodRules::decode(rules.as_slice()).ok()?;
    moose_log::automod::check_limits(&rules).ok()?;
    Some(rules.rules)
}

/// `community` with every name as [`show`] gives it, and automod's rules,
/// opened with `keys`.
pub fn shown(community: &Community, keys: &NamesKeys) -> Community {
    let mut c = community.clone();
    c.name = show(keys, Field::CommunityName, &c.name, &c.sealed_name);
    c.automod = open_automod(keys, &c.sealed_automod);
    for (&id, category) in c.categories.iter_mut() {
        let hash = category.name_hash.as_ref();
        category.name = keys.show_at(Field::CategoryName, &category.name, id, hash);
    }
    for (&id, channel) in c.channels.iter_mut() {
        let (name, topic) = (channel.name_hash.as_ref(), channel.topic_hash.as_ref());
        channel.name = keys.show_at(Field::ChannelName, &channel.name, id, name);
        channel.topic = keys.show_at(Field::ChannelTopic, &channel.topic, id, topic);
        for tag in &mut channel.tags {
            tag.name = keys.show_at(Field::TagName, &tag.name, id, tag.name_hash.as_ref());
        }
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
        if let Some((place, hash)) = community.ban_reason(member) {
            *reason = keys.show_at(Field::BanReason, reason, place, Some(&hash));
        }
    }
    c
}

/// Seals every name `change` sets under `key`, leaving [`PLACEHOLDER`] in
/// each non-empty plain field (an empty topic or reason stays empty: clearing
/// one says nothing). What a person is called is sealed though it is empty,
/// and so are automod's rules though there are none. A founding entry's own
/// name is sealed only where the entry already names `key` (see [`new_key`]).
/// A field already sealed is left as it is, so a change sealed once and
/// submitted again is not sealed twice.
///
/// A community's (space 0's) own name stays plain where `community` is
/// true: its invite page shows it to people who hold no key until invite
/// links carry the key (the release after sealed names).
///
/// What the change holds as a hash alone ([`moose_log::community::hashed`]) is
/// returned: it goes with the entry, beside it.
pub fn seal_change(change: &mut Change, key: &NamesKey, community: bool) -> Vec<Vec<u8>> {
    let mut beside = Vec::new();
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
    // The same where the entry holds a hash: the sealed name goes beside it.
    let mut hash = |field: Field, plain: &mut String, hash: &mut Vec<u8>| {
        if plain.is_empty() || !hash.is_empty() {
            return;
        }
        let sealed = seal(key, field, plain.as_bytes());
        *hash = hash_of(&sealed).to_vec();
        *plain = PLACEHOLDER.to_owned();
        beside.push(sealed);
    };
    let mut hash_edit = |field: Field, plain: &mut Option<String>, of: &mut Option<Vec<u8>>| {
        if let (Some(plain), None) = (plain.as_mut(), of.as_ref())
            && !plain.is_empty()
        {
            let mut value = Vec::new();
            hash(field, plain, &mut value);
            *of = Some(value);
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
        Change::SetCommunity(c) => {
            if !community {
                fill_edit(Field::CommunityName, &mut c.name, &mut c.sealed_name);
            }
            if let Some(rules) = c.automod.take() {
                c.sealed_automod = Some(seal(key, Field::Automod, &rules.encode_to_vec()));
            }
        }
        Change::CreateCategory(c) => hash(Field::CategoryName, &mut c.name, &mut c.name_hash),
        Change::EditCategory(c) => hash_edit(Field::CategoryName, &mut c.name, &mut c.name_hash),
        Change::CreateChannel(c) => {
            hash(Field::ChannelName, &mut c.name, &mut c.name_hash);
            hash(Field::ChannelTopic, &mut c.topic, &mut c.topic_hash);
        }
        Change::EditChannel(c) => {
            hash_edit(Field::ChannelName, &mut c.name, &mut c.name_hash);
            hash_edit(Field::ChannelTopic, &mut c.topic, &mut c.topic_hash);
            for tag in c.tags.iter_mut().flat_map(|t| &mut t.tags) {
                hash(Field::TagName, &mut tag.name, &mut tag.name_hash);
            }
        }
        Change::CreateRole(c) => fill(Field::RoleName, &mut c.name, &mut c.sealed_name),
        Change::EditRole(c) => fill_edit(Field::RoleName, &mut c.name, &mut c.sealed_name),
        Change::Ban(c) => hash(Field::BanReason, &mut c.reason, &mut c.reason_hash),
        Change::Kick(c) => hash(Field::Reason, &mut c.reason, &mut c.reason_hash),
        Change::Timeout(c) => hash(Field::Reason, &mut c.reason, &mut c.reason_hash),
        Change::SetNickname(c) if c.sealed_nickname.is_empty() => {
            c.sealed_nickname = seal_own_name(key, &c.nickname);
            c.nickname = PLACEHOLDER.to_owned();
        }
        _ => {}
    }
    beside
}

/// Whether `change` sets a name that [`seal_change`] seals.
pub fn writes_name(change: &Change, community: bool) -> bool {
    let mut sealed = change.clone();
    seal_change(&mut sealed, &[0; 32], community);
    sealed != *change
}

/// `who`'s own name written again, for an entry that names a key and shows
/// nobody another name: sealed as it is, or, where `held` doesn't open it and
/// `name` is known, that under the newest of those. None where it holds none.
pub fn nickname_again(
    log: &Community,
    held: &NamesKeys,
    who: &PublicKey,
    name: Option<&str>,
) -> Option<Change> {
    let member = log.members.get(who)?;
    let sealed = &member.sealed_nickname;
    let stands = held.open_text(Field::Nickname, sealed).is_some();
    let sealed_nickname = match name {
        Some(name) if !stands => seal_own_name(&held.newest(log)?, name),
        None if sealed.is_empty() => seal_own_name(&held.newest(log)?, ""),
        _ => sealed.clone(),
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
