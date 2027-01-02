//! The names that entries hold as a hash alone: of channels, categories and
//! forum tags, topics, and the reasons of bans, removals and time-outs. Each
//! is sealed under the names key, and the sealed name travels beside the
//! entry, to those who may see it ([`Community::may_read_names`]).

use std::collections::BTreeMap;

use super::{Community, EntryError, Hash, Id, PbChange};
use crate::names::{Field, hash_of};
use crate::permissions::Permissions;
use moose_crypto::keys::PublicKey;
use moose_proto::v1 as pb;

/// What a hash in an entry is of, and the hash as the entry holds it.
type Held<'a> = (Field, &'a [u8]);

/// Why a member was banned, removed or timed out: the sealed reason's hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reason {
    pub hash: Hash,
    /// Whose ban it is of. It goes with the ban; the others stay, for the
    /// audit log.
    pub banned: Option<PublicKey>,
}

/// A name brought for an entry, whose hash the entry holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Brought {
    pub hash: Hash,
    pub sealed: Vec<u8>,
}

/// The hash an entry's field holds: none where it is empty.
pub(super) fn held(field: &[u8]) -> Result<Option<Hash>, EntryError> {
    if field.is_empty() {
        return Ok(None);
    }
    Hash::try_from(field)
        .map(Some)
        .map_err(|_| EntryError::Limit("hash of a name"))
}

/// What the names that `change`, at `sequence`, sets belong to, with their
/// hashes: the channel or category by the sequence of the entry that made it,
/// or this entry, which gives a reason. None where it sets none.
pub fn hashes_of(change: &PbChange, sequence: u64) -> Option<(Id, Vec<(Field, Hash)>)> {
    let (place, fields): (Id, Vec<Held<'_>>) = match change {
        PbChange::CreateCategory(c) => (sequence, vec![(Field::CategoryName, &c.name_hash)]),
        PbChange::EditCategory(c) => (c.category, vec![(Field::CategoryName, given(&c.name_hash))]),
        PbChange::CreateChannel(c) => (
            sequence,
            vec![
                (Field::ChannelName, &c.name_hash),
                (Field::ChannelTopic, &c.topic_hash),
            ],
        ),
        PbChange::EditChannel(c) => {
            let named = [
                (Field::ChannelName, given(&c.name_hash)),
                (Field::ChannelTopic, given(&c.topic_hash)),
            ];
            let tags = c.tags.iter().flat_map(|t| &t.tags);
            let tags = tags.map(|t| (Field::TagName, t.name_hash.as_slice()));
            (c.channel, named.into_iter().chain(tags).collect())
        }
        PbChange::Ban(c) => (sequence, vec![(Field::BanReason, &c.reason_hash)]),
        PbChange::Kick(c) => (sequence, vec![(Field::Reason, &c.reason_hash)]),
        PbChange::Timeout(c) => (sequence, vec![(Field::Reason, &c.reason_hash)]),
        _ => return None,
    };
    let hashes = fields.into_iter();
    let hashes: Vec<_> = hashes
        .filter_map(|(field, hash)| Some((field, Hash::try_from(hash).ok()?)))
        .collect();
    (!hashes.is_empty()).then_some((place, hashes))
}

fn given(field: &Option<Vec<u8>>) -> &[u8] {
    field.as_deref().unwrap_or_default()
}

/// The sealed names `brought` beside `change`, each with its hash: refused
/// where one is there that the change doesn't name, or is longer than its
/// field allows.
pub fn check_brought(
    change: &PbChange,
    sequence: u64,
    brought: &[Vec<u8>],
) -> Result<Vec<Brought>, EntryError> {
    let hashes = hashes_of(change, sequence).map_or_else(Vec::new, |(_, hashes)| hashes);
    if brought.len() > hashes.len() {
        return Err(EntryError::Invalid(
            "a name came that the change doesn't hold",
        ));
    }
    let brought = brought.iter().map(|sealed| {
        let hash = hash_of(sealed);
        let field = hashes.iter().find(|(_, of)| *of == hash);
        let (field, _) = field.ok_or(EntryError::Invalid("a name isn't the one signed for"))?;
        if !fits(*field, sealed) {
            return Err(EntryError::Limit("sealed name"));
        }
        let sealed = sealed.clone();
        Ok(Brought { hash, sealed })
    });
    brought.collect()
}

/// Whether `sealed` is no longer than a name of this kind is.
pub fn fits(field: Field, sealed: &[u8]) -> bool {
    field.max_sealed().is_some_and(|most| sealed.len() <= most)
}

impl Community {
    /// The hashes that stand at `place` now.
    pub fn hashes_at(&self, place: Id) -> Vec<(Field, Hash)> {
        let category = self.categories.get(&place);
        let category = category.and_then(|c| Some((Field::CategoryName, c.name_hash?)));
        let reason = self.reasons.get(&place).map(|reason| {
            let field = match reason.banned {
                Some(_) => Field::BanReason,
                None => Field::Reason,
            };
            (field, reason.hash)
        });
        let channel = self.channels.get(&place).into_iter().flat_map(|c| {
            let named = [
                (Field::ChannelName, c.name_hash),
                (Field::ChannelTopic, c.topic_hash),
            ];
            let tags = c.tags.iter().map(|t| (Field::TagName, t.name_hash));
            named.into_iter().chain(tags)
        });
        let channel = channel.filter_map(|(field, hash)| Some((field, hash?)));
        category.into_iter().chain(reason).chain(channel).collect()
    }

    /// Everything that may hold a hash: see [`hashes_of`].
    pub fn named_places(&self) -> impl Iterator<Item = Id> + '_ {
        let made = self.categories.keys().chain(self.channels.keys());
        made.chain(self.reasons.keys()).copied()
    }

    /// Whether `member` may see now what the names at `place` say: of a
    /// channel, who may view it; of a category, who may view a channel in it
    /// or manage channels; of a reason, who may open the audit log or, of a
    /// ban's, lift it.
    pub fn may_read_names(&self, member: &PublicKey, place: Id) -> bool {
        // No time changes who may view a channel.
        let views = |channel: Id| {
            let may = self.channel_permissions(member, channel, 0);
            may.contains(Permissions::VIEW_CHANNEL)
        };
        if self.channels.contains_key(&place) {
            return views(place);
        }
        let base = self.base_permissions(member);
        if self.categories.contains_key(&place) {
            let inside = self.channels.iter();
            let mut inside = inside.filter(|(_, c)| c.category == Some(place));
            return base.contains(Permissions::MANAGE_CHANNELS) || inside.any(|(id, _)| views(*id));
        }
        self.reasons.get(&place).is_some_and(|reason| {
            base.contains(Permissions::VIEW_AUDIT_LOG)
                || reason.banned.is_some() && base.contains(Permissions::BAN_MEMBERS)
        })
    }

    /// Whether `member` may see every name at each place they see and of
    /// every reason, so that nothing is kept from them.
    pub fn may_read_all_names(&self, member: &PublicKey) -> bool {
        self.acts_as_owner(member)
            || self
                .base_permissions(member)
                .contains(Permissions::ADMINISTRATOR)
    }

    /// Of the hashes `change` holds, one that neither stands at its place
    /// here nor is among `brought`: an entry made now has to bring it.
    pub fn lacks_name(&self, change: &PbChange, sequence: u64, brought: &[Brought]) -> bool {
        let Some((place, hashes)) = hashes_of(change, sequence) else {
            return false;
        };
        let stands = self.hashes_at(place);
        hashes.iter().any(|(field, hash)| {
            !stands.contains(&(*field, *hash)) && brought.iter().all(|b| b.hash != *hash)
        })
    }

    /// The hash of the reason `who` was banned for, with its place.
    pub fn ban_reason(&self, who: &PublicKey) -> Option<(Id, Hash)> {
        let mut reasons = self.reasons.iter();
        reasons.find_map(|(at, r)| (r.banned == Some(*who)).then_some((*at, r.hash)))
    }

    pub(super) fn drop_ban_reason(&mut self, who: &PublicKey) {
        self.reasons.retain(|_, r| r.banned != Some(*who));
    }

    pub(super) fn keep_reason(&mut self, at: Id, hash: Option<Hash>, banned: Option<PublicKey>) {
        if let Some(hash) = hash {
            self.reasons.insert(at, Reason { hash, banned });
        }
    }
}

/// The names at each place, as [`pb::SealedName`] carries them.
pub fn placed(names: impl IntoIterator<Item = (Id, Vec<u8>)>) -> Vec<pb::SealedName> {
    let names = names.into_iter();
    names
        .map(|(place, sealed)| pb::SealedName { place, sealed })
        .collect()
}

pub type Reasons = BTreeMap<Id, Reason>;
