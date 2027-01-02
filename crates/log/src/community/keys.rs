//! Which keys here were the same person's, one after another.

use std::collections::{BTreeMap, BTreeSet};

use moose_crypto::keys::PublicKey;

use super::Community;

/// Which keys were changed to which.
#[derive(Clone, Debug, Default)]
pub(super) struct Renamed {
    pub(super) to: BTreeMap<PublicKey, PublicKey>,
    /// Both ways, and all where one was changed to several, on several sides.
    pub(super) links: BTreeMap<PublicKey, BTreeSet<PublicKey>>,
}

impl Renamed {
    pub(super) fn note(&mut self, old: PublicKey, new: PublicKey) {
        self.to.insert(old, new);
        self.links.entry(old).or_default().insert(new);
        self.links.entry(new).or_default().insert(old);
    }

    /// The key whoever had `key` has now.
    pub(super) fn newest(&self, key: PublicKey) -> PublicKey {
        let (mut newest, mut left) = (key, self.to.len());
        while let Some(next) = self.to.get(&newest).filter(|_| left > 0) {
            (newest, left) = (*next, left - 1);
        }
        newest
    }
}

/// Every key of whoever has `key` that `all` know of, that one first.
fn keys_in(key: PublicKey, all: &[&Renamed]) -> Vec<PublicKey> {
    let mut keys = vec![key];
    let mut at = 0;
    while let Some(key) = keys.get(at).copied() {
        for next in all
            .iter()
            .filter_map(|names| names.links.get(&key))
            .flatten()
        {
            if !keys.contains(next) {
                keys.push(*next);
            }
        }
        at += 1;
    }
    keys
}

impl Community {
    /// Every key of whoever has `key`, here or on a side carried here, that one
    /// first.
    pub(super) fn keys_known(&self, key: &PublicKey) -> Vec<PublicKey> {
        keys_in(*key, &[&self.renamed, &self.elsewhere])
    }

    /// The same, or in `other`.
    pub(super) fn keys_of(&self, key: &PublicKey, other: &Community) -> Vec<PublicKey> {
        let names = [
            &self.renamed,
            &self.elsewhere,
            &other.renamed,
            &other.elsewhere,
        ];
        keys_in(*key, &names)
    }
}
