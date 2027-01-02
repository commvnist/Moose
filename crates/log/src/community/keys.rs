//! Which keys here were the same person's, one after another.

use std::collections::{BTreeMap, BTreeSet};

use moose_crypto::keys::PublicKey;

use super::Community;

/// Which keys were changed to which.
#[derive(Clone, Debug, Default)]
pub(super) struct Renamed {
    to: BTreeMap<PublicKey, PublicKey>,
    /// Both ways.
    links: BTreeMap<PublicKey, BTreeSet<PublicKey>>,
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

impl Community {
    /// Every key that whoever has `key` had here or in `other`, that one first.
    pub(super) fn keys_of(&self, key: &PublicKey, other: &Community) -> Vec<PublicKey> {
        let mut keys = vec![*key];
        let mut at = 0;
        while let Some(key) = keys.get(at).copied() {
            let links = [&self.renamed, &other.renamed].map(|names| names.links.get(&key));
            for next in links.into_iter().flatten().flatten() {
                if !keys.contains(next) {
                    keys.push(*next);
                }
            }
            at += 1;
        }
        keys
    }
}
