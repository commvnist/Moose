//! A new names key without anyone changing anything. Whoever is removed goes
//! by an entry that names one; whoever leaves names none, and until the next
//! change they hold the newest. And two who each name one before hearing of
//! the other's leave two that don't open each other, so whoever joins later
//! reads only half of the names. In both cases one of the apps online writes
//! its member's own name again, unchanged, in an entry that names one,
//! which opens those its app holds.
//!
//! Every app draws a wait, and the first to write spares the others.

use std::collections::BTreeSet;

use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_core::names::{self, KeyId};
use moose_core::permissions::Permissions;
use moose_proto::v1::Signed;
use moose_proto::v1::community_entry::Change;

use super::{Around, Names, ToSubmit};
use crate::out::Out;
use crate::random_below;

/// Several who leave together are answered with one key.
const LEAST_MS: u64 = 5_000;
/// The wait is drawn from a second for each member, within these: about one
/// app writes in the second it takes the others to hear of it.
const WINDOW_MS: (u64, u64) = (30_000, 600_000);
/// Nor sooner than this after the newest key, so people who come and go
/// don't fill the log.
const APART_SECONDS: u64 = 600;

impl Names {
    /// Draws when to name a new key, if one is due that this app may name.
    pub(crate) fn plan_names_key(&mut self, around: &Around<'_>, offline: Option<bool>) {
        self.look_for_names_key(around);
        let c = around.community();
        if !c.is_some_and(|c| c.names_key_due || self.names_keys_parted(around, c)) {
            self.names_key_put_off_by.clear();
        }
        let Some(c) = c.filter(|c| self.may_renew_names_key(around, offline, c)) else {
            self.names_key_due_at = None;
            return;
        };
        // Whatever this app, or another like it, names links one it held; one
        // that links nothing puts nothing off. Nor does a second one by the
        // same member, while it is still due: theirs doesn't do.
        let steps = c.names_steps.values().filter(|s| !s.older.is_empty());
        let linked = steps.max_by_key(|s| s.order).map(|s| (s.id, s.by));
        let (after, by) = (linked.map(|(id, _)| id), linked.map(|(_, by)| by));
        let put_off = by.is_some_and(|by| self.names_key_put_off_by.contains(&by));
        let planned = self.names_key_due_at;
        if self.names_key_due_at.is_some() && (put_off || self.names_key_due_after == after) {
            return;
        }
        let newest = c.names_key_newest;
        let step = newest.and_then(|id| c.names_steps.get(&names::check_of(&id)));
        let apart = step.map_or(0, |s| {
            let ready = s.at.saturating_add(APART_SECONDS);
            ready.saturating_sub(around.clock.now).min(APART_SECONDS)
        });
        let (least, most) = WINDOW_MS;
        let window = (c.members.len() as u64 * 1000).clamp(least, most);
        let drawn = around.clock.now_ms + LEAST_MS + random_below(window);
        // A plan put off has waited for its distance already: a key named
        // since only gives its own time to come.
        self.names_key_due_at = Some(match planned {
            Some(at) => at.max(drawn),
            None => drawn + apart * 1000,
        });
        self.names_key_due_after = after;
        self.names_key_put_off_by.extend(by);
    }

    /// Not where the member appears offline: the entry would show they
    /// aren't.
    fn may_renew_names_key(
        &self,
        around: &Around<'_>,
        offline: Option<bool>,
        c: &Community,
    ) -> bool {
        let me = around.me();
        (c.names_key_due || self.names_keys_parted(around, c))
            && around.session.signed_in()
            && around.session.member()
            && offline != Some(true)
            && c.members.len() > 1
            && !self.names_keys.roots().is_empty()
            && c.base_permissions(&me)
                .contains(Permissions::CHANGE_NICKNAME)
            && self.names_key_reaches(&around.seen, c)
    }

    /// Whether this device holds names keys that nobody has joined: no one
    /// it holds opens the others. Where it lacks the newest and the log says
    /// that one opens them, it only has yet to hear of it, for a while.
    fn names_keys_parted(&self, around: &Around<'_>, c: &Community) -> bool {
        let roots = self.names_keys.roots();
        let Some(newest) = c.names_key_newest.filter(|_| roots.len() > 1) else {
            return false;
        };
        if self.names_keys.get(&newest).is_some() || self.newest_never_came(around) {
            return true;
        }
        let mut linked: BTreeSet<KeyId> = [newest].into();
        let mut next = vec![newest];
        while let Some(id) = next.pop() {
            let step = c.names_steps.get(&names::check_of(&id));
            for (older, _) in step.iter().flat_map(|s| &s.older) {
                if linked.insert(*older) {
                    next.push(*older);
                }
            }
        }
        let is_linked = |key| {
            c.names_key(&names::check(key))
                .is_some_and(|id| linked.contains(&id))
        };
        !roots.iter().all(is_linked)
    }

    pub(crate) fn names_key_due_wakeup(&self, around: &Around<'_>) -> Option<u64> {
        // Where this device waits for a key that would join those it holds.
        let doubts = || {
            let missing = self.newest_missing.as_ref()?;
            let parted = self.names_keys.roots().len() > 1;
            Some(missing.until()).filter(|&at| parted && around.clock.now_ms < at)
        };
        (self.names_key_due_at.or_else(doubts)).filter(|_| around.session.signed_in())
    }

    /// Names the key that is due, if it is time: the change is queued.
    pub(crate) fn names_key_due_tick(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        offline: Option<bool>,
    ) -> ToSubmit {
        if self.names_key_due_at.is_none() && self.newest_never_came(around) {
            self.plan_names_key(around, offline);
        }
        if !self
            .names_key_due_wakeup(around)
            .is_some_and(|at| around.clock.now_ms >= at)
        {
            return ToSubmit::Nothing;
        }
        self.names_key_due_at = None;
        // Any change of the member's own names one just as well.
        let waits = out.requests.submitting() || !out.requests.changes().is_empty();
        let change = {
            let c = around.community();
            let c = c.filter(|c| !waits && self.may_renew_names_key(around, offline, c));
            // Whether they appear offline may not be known yet.
            let again = c.filter(|_| offline.is_some());
            again.and_then(|c| self.nickname_again(around, c))
        };
        if let Some(change) = change {
            out.requests.changes_mut().push_back(change.into());
            return ToSubmit::Change;
        } else if waits || {
            let c = around.community();
            let c = c.filter(|c| self.may_renew_names_key(around, offline, c));
            c.filter(|_| offline.is_some()).is_none()
        } {
            self.plan_names_key(around, offline);
        }
        ToSubmit::Nothing
    }

    /// Whether `change` is one `names_key_due_tick` made: the only
    /// one queued with its name sealed.
    pub(crate) fn renews_names_key(&self, me: PublicKey, change: &Change) -> bool {
        matches!(change, Change::SetNickname(n)
            if n.member == me.as_bytes() && !n.sealed_nickname.is_empty())
    }

    /// The change that names a key on top of `c` and shows nobody another
    /// name; none where it is needed no more.
    pub(crate) fn nickname_again(&self, around: &Around<'_>, c: &Community) -> Option<Change> {
        let due = c.names_key_due || self.names_keys_parted(around, c);
        let name = around.session.own_name();
        due.then(|| names::nickname_again(c, &self.names_keys, &around.me(), name))?
    }

    /// Whether `entry`, made of such a change, does what it is for.
    pub(crate) fn names_key_stands(&self, c: &Community, entry: &Signed) -> bool {
        let mut after = c.clone();
        c.check_new(entry).is_ok()
            && after.apply(entry).is_ok()
            && !after.names_key_due
            && after.names_key_newest != c.names_key_newest
    }
}

#[cfg(test)]
mod tests;
