//! A new names key soon after someone left. Whoever is removed goes by an
//! entry that names one; whoever leaves names none, and until the next
//! change they hold the newest. So one of the apps online writes its
//! member's own nickname again, unchanged, in an entry that names one.
//!
//! Every app draws a wait, and the first to write spares the others.

use moose_core::community::Community;
use moose_core::names;
use moose_core::permissions::Permissions;
use moose_proto::v1::Signed;
use moose_proto::v1::community_entry::Change;

use crate::Engine;
use crate::sealed::random_below;

/// Several who leave together are answered with one key.
const LEAST_MS: u64 = 5_000;
/// The wait is drawn from a second for each member, within these: about one
/// app writes in the second it takes the others to hear of it.
const WINDOW_MS: (u64, u64) = (30_000, 600_000);
/// Nor sooner than this after the newest key, so people who come and go
/// don't fill the log.
const APART_SECONDS: u64 = 600;

impl Engine {
    /// Draws when to name a new key, if one is due that this app may name.
    pub(crate) fn plan_names_key(&mut self) {
        let c = self.community.as_ref();
        let Some(c) = c.filter(|c| self.may_renew_names_key(c)) else {
            self.names_key_due_at = None;
            return;
        };
        if self.names_key_due_at.is_some() {
            return;
        }
        let newest = c.names_key_newest;
        let step = newest.and_then(|id| c.names_steps.get(&names::check_of(&id)));
        let apart = step.map_or(0, |s| {
            let ready = s.at.saturating_add(APART_SECONDS);
            ready.saturating_sub(self.now).min(APART_SECONDS)
        });
        let (least, most) = WINDOW_MS;
        let window = (c.members.len() as u64 * 1000).clamp(least, most);
        self.names_key_due_at = Some(self.now_ms + apart * 1000 + LEAST_MS + random_below(window));
    }

    /// Not where the member appears offline: the entry would show they
    /// aren't.
    fn may_renew_names_key(&self, c: &Community) -> bool {
        let me = self.identity();
        c.names_key_due
            && self.signed_in
            && self.member
            && !self.is_reading()
            && self.appears_offline() != Some(true)
            && c.members.len() > 1
            && !self.names_keys.roots().is_empty()
            && c.base_permissions(&me)
                .contains(Permissions::CHANGE_NICKNAME)
            && self.names_key_reaches(c)
    }

    pub(crate) fn names_key_due_wakeup(&self) -> Option<u64> {
        self.names_key_due_at.filter(|_| self.signed_in)
    }

    pub(crate) fn names_key_due_tick(&mut self) {
        if !self
            .names_key_due_wakeup()
            .is_some_and(|at| self.now_ms >= at)
        {
            return;
        }
        self.names_key_due_at = None;
        // Any change of the member's own names one just as well.
        let waits = self.submitting || !self.changes.is_empty();
        let c = self.community.as_ref();
        let c = c.filter(|c| !waits && self.may_renew_names_key(c));
        // Whether they appear offline may not be known yet.
        let again = c.filter(|_| self.appears_offline().is_some());
        let change = again.and_then(|c| self.nickname_again(c));
        if let Some(change) = change {
            self.changes.push_back(change);
            self.submit_next();
        } else if waits || again.is_none() {
            self.plan_names_key();
        }
    }

    /// Whether `change` is one [`Engine::names_key_due_tick`] made: the only
    /// one queued with its name sealed.
    pub(crate) fn renews_names_key(&self, change: &Change) -> bool {
        matches!(change, Change::SetNickname(n)
            if n.member == self.identity().as_bytes() && !n.sealed_nickname.is_empty())
    }

    /// The change that names a key on top of `c` and shows nobody another
    /// name; none where no key is due any more.
    pub(crate) fn nickname_again(&self, c: &Community) -> Option<Change> {
        let due = c.names_key_due;
        due.then(|| names::nickname_again(c, &self.names_keys, &self.identity()))?
    }

    /// Whether `entry`, made of such a change, does what it is for.
    pub(crate) fn names_key_stands(&self, c: &Community, entry: &Signed) -> bool {
        let mut after = c.clone();
        c.check_new(entry).is_ok() && after.apply(entry).is_ok() && !after.names_key_due
    }
}
