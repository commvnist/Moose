//! The sealed names that travel beside the log, whose entries hold their
//! hashes alone ([`hashed`]): which this device keeps, which it asks for since
//! it sees what they belong to, and which it gives a server that lacks them
//! since it was put back to an older state.

use std::collections::BTreeSet;

use moose_core::community::hashed::{self, fits, hashes_of};
use moose_core::community::{Community, Hash};
use moose_core::keys::PublicKey;
use moose_core::names::{NOT_LANDED, hash_of};
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::Names;
use crate::{decode_entry, random_below};

/// The most asked for or given in one request.
const AT_ONCE: usize = 200;
/// Names a server lacks are given after up to this long, at random, so that of
/// many members connected most find it done.
const GIVE_SPREAD_MS: u64 = 3_000;

/// What is asked for and given on one connection.
#[derive(Default)]
pub(super) struct Beside {
    /// The hashes asked for, each once while this device sees what it is of.
    asked: BTreeSet<Hash>,
    /// The log's head when it was last looked for what is lacking.
    looked_at: Option<Hash>,
    /// What the server lacks of what is kept here, and when it goes.
    gives: BTreeSet<Hash>,
    give_at: Option<u64>,
}

impl Names {
    /// Takes the names that came with what the log `c` holds by now. Those it
    /// holds no hash of, or has replaced, are left. Whether any was new.
    #[must_use = "names are shown by it"]
    pub(crate) fn take_beside(&mut self, c: &Community, names: Vec<pb::SealedName>) -> bool {
        let mut new = false;
        for pb::SealedName { place, sealed } in names {
            let hash = hash_of(&sealed);
            let mut stands = c.hashes_at(place).into_iter();
            if !stands.any(|(field, of)| of == hash && fits(field, &sealed)) {
                continue;
            }
            self.beside.gives.remove(&hash);
            if self.names_keys.sealed_at(place, &hash).is_none() {
                self.names_keys.keep(place, sealed);
                new = true;
            }
        }
        self.names_moved |= new;
        new
    }

    /// The same of names that came with `entries` of another log.
    pub(crate) fn take_beside_lost(&mut self, entries: &[Signed], names: &[pb::SealedName]) {
        for entry in entries.iter().filter_map(decode_entry) {
            let Some((place, hashes)) = entry.change.and_then(|c| hashes_of(&c, entry.sequence))
            else {
                continue;
            };
            for name in names.iter().filter(|name| name.place == place) {
                let hash = hash_of(&name.sealed);
                let mut of = hashes.iter().filter(|(_, h)| *h == hash);
                if of.any(|(field, _)| fits(*field, &name.sealed)) {
                    self.names_keys.keep(place, name.sealed.clone());
                }
            }
        }
    }

    /// Keeps the names of an entry this device is about to make, in place of
    /// those of one that never landed.
    pub(crate) fn keep_not_landed(&mut self, sealed: Vec<Vec<u8>>) {
        self.names_keys.forget_not_landed(&[]);
        for sealed in sealed {
            self.names_keys.keep(NOT_LANDED, sealed);
        }
    }

    /// `entry` is in the log: names kept for it belong to what it names.
    pub(crate) fn entry_landed(&mut self, entry: &pb::CommunityEntry) {
        let change = entry.change.as_ref();
        if let Some((place, hashes)) = change.and_then(|c| hashes_of(c, entry.sequence)) {
            self.names_keys.landed(place, &hashes);
        }
    }

    /// The names to go with `entry`, which this device makes: as far as it has
    /// them, wherever they belonged before.
    pub(crate) fn beside_own(&self, entry: &Signed) -> Vec<Vec<u8>> {
        let sealed = |_, hash: &Hash| self.names_keys.sealed_as(hash);
        beside(entry, sealed).1
    }

    /// The names to go with `entries` of the log, given back: only as names of
    /// what they belong to here, so that nobody who writes another's hash into
    /// a channel of theirs is given it.
    pub(crate) fn beside_given(&self, entries: &[Signed]) -> Vec<pb::SealedName> {
        let kept = |place, hash: &Hash| self.names_keys.sealed_at(place, hash);
        let names = entries.iter().flat_map(|entry| {
            let (place, names) = beside(entry, kept);
            names.into_iter().map(move |sealed| (place, sealed))
        });
        hashed::placed(names)
    }

    /// `change`, made again from a log that no longer counts: without the
    /// reason where this device doesn't have it.
    pub(crate) fn with_names_held(&self, change: Change) -> Change {
        match change {
            Change::Ban(mut ban) => {
                let hash = Hash::try_from(ban.reason_hash.as_slice());
                if hash.is_ok_and(|hash| self.names_keys.sealed_as(&hash).is_none()) {
                    (ban.reason, ban.reason_hash) = Default::default();
                }
                Change::Ban(ban)
            }
            change => change,
        }
    }

    /// What to ask for, in as many requests as it takes: the names that `me`
    /// may see in `c` and this device lacks. Looked for once after each entry.
    pub(crate) fn asks_beside(&mut self, c: &Community, me: &PublicKey) -> Vec<pb::GetNames> {
        if self.beside.looked_at.replace(c.head_hash) == Some(c.head_hash) {
            return Vec::new();
        }
        let lacks = |place| {
            let hashes = c.hashes_at(place).into_iter().map(|(_, hash)| hash);
            let kept = |hash: &Hash| self.names_keys.sealed_at(place, hash).is_some();
            hashes.filter(|hash| !kept(hash)).collect::<Vec<_>>()
        };
        let places = c.named_places().map(|place| (place, lacks(place)));
        let wanted: BTreeSet<Hash> = places
            .filter(|(place, lacks)| !lacks.is_empty() && c.may_read_names(me, *place))
            .flat_map(|(_, lacks)| lacks)
            .collect();
        // Whoever loses sight of something and gains it again asks again.
        self.beside.asked.retain(|hash| wanted.contains(hash));
        let new = wanted.iter().filter(|h| !self.beside.asked.contains(*h));
        let new: Vec<Vec<u8>> = new.map(|hash| hash.to_vec()).collect();
        self.beside.asked = wanted;
        let pages = new.chunks(AT_ONCE);
        pages
            .map(|hashes| pb::GetNames {
                hashes: hashes.to_vec(),
            })
            .collect()
    }

    /// The server lacks the names with these hashes.
    pub(crate) fn server_lacks(&mut self, hashes: &[Vec<u8>], now_ms: u64) {
        let hashes = hashes.iter().filter_map(|h| Hash::try_from(&h[..]).ok());
        let held: Vec<Hash> = hashes
            .filter(|hash| self.names_keys.sealed_as(hash).is_some())
            .collect();
        if !held.is_empty() {
            self.beside.gives.extend(held);
            let at = now_ms + random_below(GIVE_SPREAD_MS);
            self.beside.give_at.get_or_insert(at);
        }
    }

    pub(crate) fn gives_names_at(&self) -> Option<u64> {
        self.beside.give_at
    }

    /// What to give of it, once its time has come.
    pub(crate) fn gives_beside(&mut self, now_ms: u64) -> Vec<pb::GiveNames> {
        if self.beside.give_at.is_none_or(|at| now_ms < at) {
            return Vec::new();
        }
        self.beside.give_at = None;
        let gives = std::mem::take(&mut self.beside.gives);
        let kept = self.names_keys.all_sealed();
        let given: Vec<pb::SealedName> = kept
            .filter(|(place, sealed)| *place != NOT_LANDED && gives.contains(&hash_of(sealed)))
            .map(|(place, sealed)| pb::SealedName {
                place,
                sealed: sealed.to_vec(),
            })
            .collect();
        let pages = given.chunks(AT_ONCE);
        pages
            .map(|names| pb::GiveNames {
                names: names.to_vec(),
            })
            .collect()
    }

    pub(super) fn beside_saved(&self) -> Vec<pb::SealedName> {
        let kept = self.names_keys.all_sealed();
        hashed::placed(kept.map(|(place, sealed)| (place, sealed.to_vec())))
    }

    pub(crate) fn restore_beside(&mut self, saved: Vec<pb::SealedName>) {
        for pb::SealedName { place, sealed } in saved {
            self.names_keys.keep(place, sealed);
        }
    }
}

/// What the names that `entry` sets belong to, and those of them that `kept`
/// has.
fn beside<'a>(
    entry: &Signed,
    kept: impl Fn(u64, &Hash) -> Option<&'a [u8]>,
) -> (u64, Vec<Vec<u8>>) {
    let entry = decode_entry(entry);
    let named = entry.and_then(|e| hashes_of(&e.change?, e.sequence));
    let Some((place, hashes)) = named else {
        return (NOT_LANDED, Vec::new());
    };
    // Two tags may hold one hash, whose name goes once.
    let hashes: BTreeSet<Hash> = hashes.into_iter().map(|(_, hash)| hash).collect();
    let names = hashes.iter().filter_map(|hash| kept(place, hash));
    (place, names.map(<[u8]>::to_vec).collect())
}
