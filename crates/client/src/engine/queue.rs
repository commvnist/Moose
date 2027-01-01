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

    pub(crate) fn allocate_request_id(&mut self) -> u64 {
        self.out.requests.allocate_request_id()
    }

    pub(crate) fn insert_inflight_request(&mut self, id: u64, pending: Pending, request: Request) {
        self.out
            .requests
            .insert_inflight_request(id, pending, request);
    }

    pub(crate) fn take_inflight_request(&mut self, id: u64) -> Option<(Pending, Request)> {
        self.out.requests.take_inflight_request(id)
    }

    pub(crate) fn pending_requests(&self) -> impl Iterator<Item = &Pending> {
        self.out.requests.pending_requests()
    }

    pub(crate) fn inflight_requests(&self) -> &BTreeMap<u64, (Pending, Request)> {
        self.out.requests.inflight_requests()
    }

    #[cfg(test)]
    pub(crate) fn queued_requests(&self) -> &VecDeque<(u64, Pending, Request)> {
        self.out.requests.queued_requests()
    }

    pub(crate) fn clear_pending_requests(&mut self) {
        self.out.requests.clear_pending_requests();
    }

    /// Whether an answer is due that may be large, so that nothing else comes
    /// for a while on a slow line. A call's own don't count: they are small,
    /// and one is always due where a call is just back.
    #[must_use]
    pub fn awaits_much(&self) -> bool {
        self.inflight_requests().values().any(|(pending, _)| {
            matches!(
                pending,
                Pending::MoveSpace { .. }
                    | Pending::KeepReplica { .. }
                    | Pending::GatherReports { .. }
                    | Pending::Entries
                    | Pending::LogAhead
                    | Pending::Attestations
                    | Pending::Statuses { .. }
                    | Pending::Commits { .. }
                    | Pending::Welcome { .. }
                    | Pending::Segments { .. }
                    | Pending::LeftSegments { .. }
                    | Pending::Groups
                    | Pending::ControlRows { .. }
                    | Pending::Posts { .. }
                    | Pending::Thread { .. }
                    | Pending::History { .. }
                    | Pending::PinLists { .. }
                    | Pending::Reports
                    | Pending::ReportMessage(_)
                    | Pending::WebhookPosts
                    | Pending::Deletions { .. }
            )
        })
    }

    pub(crate) fn has_unanswered(&self) -> bool {
        self.out.requests.has_unanswered()
    }

    pub(crate) fn clear_unanswered(&mut self) {
        self.out.requests.clear_unanswered();
    }

    pub(crate) fn changes(&self) -> &VecDeque<Asked> {
        self.out.requests.changes()
    }

    pub(crate) fn changes_mut(&mut self) -> &mut VecDeque<Asked> {
        self.out.requests.changes_mut()
    }

    pub(crate) fn clear_changes(&mut self) {
        self.out.requests.clear_changes();
    }

    pub(crate) fn submitted(&self) -> Option<&Asked> {
        self.out.requests.submitted()
    }

    pub(crate) fn submitted_mut(&mut self) -> &mut Option<Asked> {
        self.out.requests.submitted_mut()
    }

    pub(crate) fn clear_submitted(&mut self) {
        self.out.requests.clear_submitted();
    }

    pub(crate) fn submitting(&self) -> bool {
        self.out.requests.submitting()
    }

    pub(crate) fn set_submitting(&mut self, submitting: bool) {
        self.out.requests.set_submitting(submitting);
    }

    pub(crate) fn retried(&self) -> bool {
        self.out.requests.retried()
    }

    pub(crate) fn set_retried(&mut self, retried: bool) {
        self.out.requests.set_retried(retried);
    }

    pub(crate) fn take_retried(&mut self) -> bool {
        self.out.requests.take_retried()
    }

    pub(crate) fn races(&self) -> u32 {
        self.out.requests.races()
    }

    pub(crate) fn set_races(&mut self, races: u32) {
        self.out.requests.set_races(races);
    }

    pub(crate) fn clear_offered(&mut self) {
        self.out.requests.clear_offered();
    }

    pub(crate) fn joins_waited(&self) -> usize {
        self.out.requests.joins_waited()
    }

    pub(crate) fn set_joins_waited(&mut self, waited: usize) {
        self.out.requests.set_joins_waited(waited);
    }
}
