//! The key that the person's password or recovery key gives, for the second
//! signature under a change that gives power. This device never keeps it: it is
//! neither saved nor shown, and wiped once it was used or its time is over.

use std::sync::Arc;

use moose_core::keys::SigningKey;

/// How long a change is signed again with it, where others came first.
pub(crate) const FOR_A_CHANGE_MS: u64 = 60_000;
/// How long the steps of starting over are signed with it.
pub(crate) const FOR_STARTING_OVER_MS: u64 = 10 * 60_000;

/// Each copy shares the one key, which is wiped with the last of them.
#[derive(Clone, Debug)]
pub(crate) struct Approval {
    way: Option<Arc<SigningKey>>,
    /// By the clock that waits count by, in milliseconds.
    until: u64,
}

impl Approval {
    pub(crate) fn new(way: SigningKey, until: u64) -> Self {
        Self {
            way: Some(Arc::new(way)),
            until,
        }
    }

    /// The key, while its time lasts.
    pub(crate) fn way(&self, now_ms: u64) -> Option<&SigningKey> {
        self.way.as_deref().filter(|_| now_ms < self.until)
    }

    /// Lets go of the key once its time is over. Whether it did so now.
    pub(crate) fn end(&mut self, now_ms: u64) -> bool {
        now_ms >= self.until && self.way.take().is_some()
    }

    /// When [`Approval::end`] has something to do.
    pub(crate) fn ends_at(&self) -> Option<u64> {
        self.way.as_ref().map(|_| self.until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_approves_a_change_is_let_go_of_in_time() {
        let way = SigningKey::generate();
        let public = way.public();
        let mut approval = Approval::new(way, 100);
        let mut copy = approval.clone();
        assert!(!approval.end(99));
        assert_eq!(approval.way(99).map(SigningKey::public), Some(public));
        assert!(approval.way(100).is_none() && approval.ends_at() == Some(100));
        let key = approval.way.as_ref().map(Arc::downgrade).unwrap();
        assert!(approval.end(100) && !approval.end(100));
        assert!(approval.ends_at().is_none());
        assert!(copy.end(100));
        assert!(key.upgrade().is_none(), "no copy is left");
    }
}
