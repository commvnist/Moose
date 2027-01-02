//! What a state was before the entry that is being applied.
//!
//! Every map of a [`Community`] is a [`Tracked`], which keeps what was at a key
//! before it gives it out to be written: no change goes past that, as it can't
//! be written in any other way. The rest is small and copied for each entry
//! ([`Was`]). So an entry that is refused, for whatever reason and after
//! whatever it did, leaves the state as it was, and what gives power is found by
//! looking at what an entry touched, whichever kind it is of.

use std::fmt;
use std::ops::Deref;

use super::*;

/// A map that knows what it held before the entry that is being applied. It is
/// read as the map it holds, and written by what is here alone.
pub struct Tracked<K, V> {
    now: BTreeMap<K, V>,
    /// What was at each key that was touched; `None`: nothing.
    was: BTreeMap<K, Option<V>>,
}

impl<K: Ord + Clone, V: Clone> Tracked<K, V> {
    /// Only for a state that begins: put in the place of another it would know
    /// nothing of what that held.
    pub(super) fn holding(now: BTreeMap<K, V>) -> Self {
        Self {
            now,
            was: BTreeMap::new(),
        }
    }

    fn touch(&mut self, key: &K) {
        if !self.was.contains_key(key) {
            self.was.insert(key.clone(), self.now.get(key).cloned());
        }
    }

    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.touch(&key);
        self.now.insert(key, value)
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        if self.now.contains_key(key) {
            self.touch(key);
        }
        self.now.remove(key)
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if self.now.contains_key(key) {
            self.touch(key);
        }
        self.now.get_mut(key)
    }

    /// Keeps those alone that are `meant`.
    pub fn retain(&mut self, meant: impl Fn(&K, &V) -> bool) {
        let gone = self.now.iter().filter(|(key, value)| !meant(key, value));
        let gone: Vec<K> = gone.map(|(key, _)| key.clone()).collect();
        for key in &gone {
            self.remove(key);
        }
    }

    /// Every one of them, to be written: it copies them all, so an entry that
    /// means a few names them by [`Self::change_each`].
    pub fn iter_mut(&mut self) -> std::collections::btree_map::IterMut<'_, K, V> {
        for (key, value) in &self.now {
            if !self.was.contains_key(key) {
                self.was.insert(key.clone(), Some(value.clone()));
            }
        }
        self.now.iter_mut()
    }

    /// As [`Self::iter_mut`].
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut V> {
        self.iter_mut().map(|(_, value)| value)
    }

    /// Changes each one that is `meant`.
    pub fn change_each(&mut self, meant: impl Fn(&K, &V) -> bool, mut change: impl FnMut(&mut V)) {
        let meant = self.now.iter().filter(|(key, value)| meant(key, value));
        let meant: Vec<K> = meant.map(|(key, _)| key.clone()).collect();
        for key in &meant {
            self.get_mut(key).into_iter().for_each(&mut change);
        }
    }

    /// Whose place was given out to be written.
    pub(super) fn touched(&self) -> impl Iterator<Item = &K> {
        self.was.keys()
    }

    /// What was at `key` before.
    pub(super) fn before(&self, key: &K) -> Option<&V> {
        match self.was.get(key) {
            Some(was) => was.as_ref(),
            None => self.now.get(key),
        }
    }

    /// What it holds is what it was from here on.
    fn settle(&mut self) {
        self.was.clear();
    }

    fn undo(&mut self) {
        for (key, was) in std::mem::take(&mut self.was) {
            match was {
                Some(value) => self.now.insert(key, value),
                None => self.now.remove(&key),
            };
        }
    }
}

impl<K, V> Deref for Tracked<K, V> {
    type Target = BTreeMap<K, V>;

    fn deref(&self) -> &Self::Target {
        &self.now
    }
}

/// A copy is as it is now, and knows nothing of before.
impl<K: Clone, V: Clone> Clone for Tracked<K, V> {
    fn clone(&self) -> Self {
        Self {
            now: self.now.clone(),
            was: BTreeMap::new(),
        }
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for Tracked<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.now.fmt(f)
    }
}

impl<K: PartialEq, V: PartialEq> PartialEq for Tracked<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.now == other.now
    }
}

impl<K: Ord + Clone, V: Clone> Extend<(K, V)> for Tracked<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, more: I) {
        for (key, value) in more {
            self.insert(key, value);
        }
    }
}

impl<'a, K, V> IntoIterator for &'a Tracked<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = std::collections::btree_map::Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.now.iter()
    }
}

/// Names every field of [`Community`] once: one that is missing here doesn't
/// build.
macro_rules! parts {
    (
        copied: { $($copied:ident: $of:ty,)* }
        growing: { $($grows:ident,)* }
        growing_shared: { $($begun:ident,)* }
        maps: { $($map:ident,)* }
        maps_shared: { $($shared:ident,)* }
    ) => {
        /// What of a state is no map, as it was before an entry.
        pub(super) struct Was {
            $(pub(super) $copied: $of,)*
            /// How many there were: nothing but the end of these is written.
            $(pub(super) $grows: usize,)*
            $(pub(super) $begun: usize,)*
        }

        impl Community {
            pub(super) fn was(&self) -> Was {
                let Self { $($copied,)* $($grows,)* $($begun,)* $($map: _,)* $($shared: _,)* } = self;
                Was {
                    $($copied: $copied.clone(),)*
                    $($grows: $grows.len(),)*
                    $($begun: $begun.len(),)*
                }
            }

            /// An entry is applied from here on.
            pub(super) fn begin(&mut self) -> Was {
                self.settle();
                self.was()
            }

            /// The entry counts.
            pub(super) fn settle(&mut self) {
                $(self.$map.settle();)*
                $(if !self.$shared.was.is_empty() {
                    Arc::make_mut(&mut self.$shared).settle();
                })*
            }

            /// Everything is as [`Self::begin`] found it.
            pub(super) fn undo(&mut self, was: Was) {
                $(self.$copied = was.$copied;)*
                $(self.$grows.truncate(was.$grows);)*
                $(if self.$begun.len() > was.$begun {
                    Arc::make_mut(&mut self.$begun).truncate(was.$begun);
                })*
                $(self.$map.undo();)*
                $(if !self.$shared.was.is_empty() {
                    Arc::make_mut(&mut self.$shared).undo();
                })*
            }
        }
    };
}

parts! {
    copied: {
        kind: pb::SpaceKind,
        root_hash: Hash,
        head_sequence: u64,
        head_hash: Hash,
        head_time: u64,
        name: String,
        sealed_name: Vec<u8>,
        names_key_id: Option<KeyId>,
        names_key_newest: Option<KeyId>,
        names_key_due: bool,
        icon: Vec<u8>,
        join_policy: JoinPolicy,
        retention_days: u32,
        message_timer: u32,
        timed_until: u64,
        verification: Verification,
        sealed_automod: Vec<u8>,
        automod: Option<Vec<pb::AutomodRule>>,
        owner: PublicKey,
        offered_to: Option<PublicKey>,
        offered_by: Option<PublicKey>,
        offer_changed: u64,
        deputy: Option<PublicKey>,
        deputy_changed: u64,
        new_address: Option<Addressed>,
        address_changed: u64,
        taken_over_at: Option<u64>,
        role_order: Vec<Id>,
        rights: u64,
        masks: Option<Arc<Masks>>,
    }
    growing: { names_ids, }
    growing_shared: { begun, }
    maps: {
        names_steps,
        roles,
        categories,
        channels,
        members,
        bans,
        reasons,
        invites,
        removed_bots,
        been_members,
        gone,
    }
    maps_shared: { listed, }
}
