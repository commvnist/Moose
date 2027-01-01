//! What the engine, and what it hosts, reads and changes of the requests.

use crate::*;

impl Engine {
    /// Queues a request; [`Engine::pump`] sends it within the rate.
    pub(crate) fn request(&mut self, pending: Pending, request: Request) {
        self.out.ask(pending, request);
    }

    pub(crate) fn queue_request_at(&mut self, at: u64, pending: Pending, request: Request) {
        self.out.ask_at(at, pending, request);
    }

    /// Something happened that no question brought, or the person asks. A wait
    /// that the server set by refusing stays.
    pub(crate) fn news(&mut self) {
        self.out.requests.news(self.out.clock.now_ms);
    }

    /// Whether an answer is due that may be large, so that nothing else comes
    /// for a while on a slow line. A call's own don't count: they are small,
    /// and one is always due where a call is just back.
    #[must_use]
    pub fn awaits_much(&self) -> bool {
        self.out.requests.awaits_much()
    }

    pub(crate) fn changes(&self) -> &VecDeque<Asked> {
        self.out.requests.changes()
    }

    pub(crate) fn changes_mut(&mut self) -> &mut VecDeque<Asked> {
        self.out.requests.changes_mut()
    }

    pub(crate) fn submitted(&self) -> Option<&Asked> {
        self.out.requests.submitted()
    }

    pub(crate) fn set_retried(&mut self, retried: bool) {
        self.out.requests.set_retried(retried);
    }
}
