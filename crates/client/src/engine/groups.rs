//! The engine's part in the channels' groups: what it lends them, the order of
//! what they do together with other modules, and what the app asks of them.

use crate::groups::{Around, Online};
use crate::*;

impl Engine {
    /// What the groups are read by.
    pub(crate) fn groups_around(&self) -> Around<'_> {
        let now_ms = self.out.clock.now_ms;
        let statuses = &self.presence.statuses;
        Around {
            keys: &self.keys,
            device: &self.device,
            session: &self.session,
            seen: self.seen(),
            clock: self.out.clock,
            online: Online {
                who: self.presence.online(),
                known: self.presence.online_known(),
                appears_offline: statuses.appears_offline(now_ms),
                undecided_until: statuses.statuses_undecided_until(now_ms),
            },
            log_differs: self.log_differs(),
        }
    }
}
