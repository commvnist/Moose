//! Which devices may be asked for a key package, after requests that brought
//! none of use.

#[cfg(test)]
use std::collections::BTreeMap;

use moose_core::keys::PublicKey;

use super::Groups;
#[cfg(test)]
use super::Unclaimable;
use crate::{HAD_NONE_MS, UNCLAIMABLE_WAITS_MS};

impl Groups {
    /// Whether `device` may be asked for: not where it had no key packages,
    /// or none of use, a while ago.
    pub(crate) fn may_be_claimed(&self, device: &PublicKey, now: u64) -> bool {
        let wait = |times: usize| {
            let last = UNCLAIMABLE_WAITS_MS.len() - 1;
            UNCLAIMABLE_WAITS_MS[times.saturating_sub(1).min(last)]
        };
        let found = self.unclaimable.get(device);
        found.is_none_or(|u| now.saturating_sub(u.at) >= wait(u.times))
    }

    /// The same for whoever starts a group: it would be without the device,
    /// so what was wrong with its packages before doesn't count.
    pub(crate) fn may_be_started_with(&self, device: &PublicKey, now: u64) -> bool {
        let found = self.unclaimable.get(device);
        found.is_none_or(|u| !u.none || now.saturating_sub(u.at) >= HAD_NONE_MS)
    }

    /// A request for `device`'s key package found `none`, or none of use.
    pub(crate) fn found_unclaimable(&mut self, device: PublicKey, none: bool, now: u64) {
        let found = self.unclaimable.entry(device).or_default();
        (found.at, found.none) = (now, none);
        found.times += 1;
    }

    /// Every device may be asked for again: one may have published packages
    /// meanwhile.
    pub(crate) fn all_may_be_claimed(&mut self) {
        self.unclaimable.clear();
    }

    /// `device` may be asked for again, as it asked to be added.
    pub(crate) fn may_be_claimed_again(&mut self, device: &PublicKey) {
        self.unclaimable.remove(device);
    }

    /// Forgets what was found of the devices whose packages `had` says a
    /// commit has.
    pub(crate) fn had_packages(&mut self, had: impl Fn(&PublicKey) -> bool) {
        self.unclaimable.retain(|d, _| !had(d));
    }

    #[cfg(test)]
    pub(crate) fn unclaimable_mut(&mut self) -> &mut BTreeMap<PublicKey, Unclaimable> {
        &mut self.unclaimable
    }
}
