//! Requests: the ids and queue of what this device asks the server, what
//! awaits an answer, the rate and retry limits, and the changes waiting to
//! be submitted.
//!
//! The request ids, the requests in flight and queued, the rate allowance,
//! the retry records and the changes the server has yet to answer for are
//! private here. The engine reaches them through its own methods, and the
//! request logic reads and changes engine state through
//! [`host::RequestsHost`] (which gives the inputs it reads and the effects it
//! asks for) and [`host::RequestsView`] where it only reads. The `impl Engine`
//! wrappers in this file still have full access to the engine's fields.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::community::Id;
use moose_proto::Message as _;
use moose_proto::v1::{
    self as pb, ErrorCode, Signed, client_frame::Request, community_entry::Change,
};

use crate::{
    Engine, Event, LOOKED_AT_WAIT_MS, MAX_WHOLE_FRAME_BYTES, PARTS_REFUSED_MAX_WAIT_MS, Pending,
    RATE_LIMITED_MAX_WAIT_MS, RATE_LIMITED_WAIT_MS, READING, READS_ONE_IN, REQUEST_BURST,
    REQUESTS_PER_SECOND, goes_by_relay, kept_for,
};
use host::{RequestsHost, RequestsView};
use unanswered::{Asked, Unanswered};

pub(crate) mod asking;
pub(crate) mod failed;
mod host;
pub(crate) mod unanswered;

/// One engine's requests: what it asks the server, how often it may, what
/// awaits an answer and the changes waiting to be submitted.
pub(crate) struct Requests {
    /// A replica is read from and no relay leads on to the hub
    /// ([`Engine::is_reading`]): only reads are asked. The session sets it as
    /// it changes.
    reads_only: bool,
    /// Requests sent since the last read of a channel's messages.
    since_read: u32,
    next_id: u64,
    /// Requests sent and not yet answered, kept whole to send again if the
    /// server refuses one as too fast.
    requests: BTreeMap<u64, (Pending, Request)>,
    /// Requests waiting for the rate allowance, each with the earliest
    /// time (ms) it may go.
    queue: VecDeque<(u64, Pending, Request)>,
    tokens: f64,
    refilled_ms: u64,
    /// Uploads in parts refused for want of a place since one was taken:
    /// each refusal doubles the wait before the next 8 MiB first part.
    parts_refused: u32,
    /// Waits in a row that ended with a request refused as too fast, and until
    /// when the last of them goes.
    too_fast: (u32, u64),
    /// The requests the server failed at that go again
    /// ([`Engine::goes_again`]), with how often in a row it did.
    server_failed: Vec<(Request, usize)>,
    /// A join was refused as it was dated ([`Engine::joins_at`]).
    joins_late: bool,
    /// How often in a row it waited after that ([`crate::JOINS_AGAIN`]).
    joins_waited: usize,
    /// Each question asked lately ([`Engine::asks_at`]).
    asked_lately: BTreeMap<Vec<u8>, asking::Lately>,
    /// How far this device's changes brought each group on this connection:
    /// the log entry it follows, and how many devices are missing or too many
    /// ([`Engine::change_taken`]).
    brought_to: BTreeMap<Id, (u64, usize)>,
    /// Changes to sign and submit, one at a time, on top of the log.
    changes: VecDeque<Asked>,
    /// The change submitted last, its names plain: signed again, they are
    /// sealed under the key the log names by then.
    submitted: Option<Asked>,
    submitting: bool,
    /// The change at the front was refused once and is being signed again.
    retried: bool,
    /// Times in a row the entry sent last was told STALE_HEAD and is signed
    /// again for it (see `failed`).
    races: u32,
    /// The key packages sent with the last entry, until the server says it
    /// stored them: an entry that met another is sent again with the same.
    offered: Option<pb::PublishKeyPackages>,
    /// One whose answer never came, or that met another entry in its place,
    /// until the log shows what became of it; those queued wait for that.
    unanswered: Option<Unanswered>,
    /// Where this device's own entries landed while changes waited: they
    /// aren't in the way of those.
    changes_landed: BTreeSet<u64>,
    /// The log's head when the changes waiting were last held against it.
    changes_looked_at: Option<u64>,
}

impl Default for Requests {
    fn default() -> Self {
        Self {
            reads_only: false,
            since_read: 0,
            next_id: 1,
            requests: BTreeMap::new(),
            queue: VecDeque::new(),
            tokens: REQUEST_BURST,
            refilled_ms: 0,
            parts_refused: 0,
            too_fast: (0, 0),
            server_failed: Vec::new(),
            joins_late: false,
            joins_waited: 0,
            asked_lately: BTreeMap::new(),
            brought_to: BTreeMap::new(),
            changes: VecDeque::new(),
            submitted: None,
            submitting: false,
            retried: false,
            races: 0,
            offered: None,
            unanswered: None,
            changes_landed: BTreeSet::new(),
            changes_looked_at: None,
        }
    }
}

impl Requests {
    /// Adds to the rate allowance what the time gone by allows, once before
    /// the requests that are due are taken ([`Requests::take_next`]).
    fn refill(&mut self, now_ms: u64) {
        let elapsed = now_ms.saturating_sub(self.refilled_ms) as f64 / 1000.0;
        self.tokens = (self.tokens + elapsed * REQUESTS_PER_SECOND).min(REQUEST_BURST);
        self.refilled_ms = now_ms;
    }

    fn uploading(&self) -> bool {
        self.requests
            .values()
            .any(|(pending, _)| matches!(pending, Pending::CommitPart { .. }))
    }

    /// Queues a request; [`Engine::pump`] sends it within the rate.
    /// Returns what to tell the app where it isn't asked.
    pub(crate) fn request(
        &mut self,
        now_ms: u64,
        pending: Pending,
        request: Request,
    ) -> Option<Event> {
        // A replica serves reads only, and is no place to write to, but
        // for a failover to it and the reports one gathers.
        let failover = matches!(&request, Request::SubmitEntry(s)
            if s.entry.as_ref().is_some_and(crate::is_failover));
        if self.reads_only
            && !failover
            && !matches!(
                request,
                Request::OpenSpace(_)
                    | Request::GetHead(_)
                    | Request::GetEntries(_)
                    | Request::GetAttestations(_)
                    | Request::GetCommits(_)
                    | Request::GetWelcome(_)
                    | Request::GetSegments(_)
                    | Request::GetGroups(_)
                    | Request::GetHistory(_)
                    | Request::GetPresence(_)
                    | Request::GetVoice(_)
                    | Request::GetStatuses(_)
                    | Request::GatherReports(_)
                    | Request::LeaveReport(_)
            )
        {
            if let Pending::Upload { handle, .. } = pending {
                return Some(Event::UploadRefused {
                    handle,
                    message: READING.into(),
                });
            }
            return None;
        }
        let at = self.asks_at(now_ms, &pending, &request);
        self.queue_at(at, pending, request);
        None
    }

    /// Queues a request to go no earlier than `at` (ms), asked as it is.
    pub(crate) fn queue_at(&mut self, at: u64, pending: Pending, request: Request) {
        self.queue.push_back((at, pending, request));
    }

    pub(crate) fn set_reads_only(&mut self, reads_only: bool) {
        self.reads_only = reads_only;
    }

    /// How long a request refused as too fast waits. What was refused with it
    /// waits as long; a text waiting to be sent puts no wait off.
    fn waits_for_its_turn(&mut self, view: &RequestsView<'_>) -> u64 {
        if view.open_channel().is_some() {
            return LOOKED_AT_WAIT_MS;
        }
        let now_ms = view.now_ms();
        let (times, until) = &mut self.too_fast;
        if now_ms >= *until {
            *times += 1;
            let texts = |o: &crate::Outgoing| matches!(o, crate::Outgoing::Text(_));
            let sends = view.queues().values().any(|q| q.iter().any(texts));
            let doubled = RATE_LIMITED_WAIT_MS << (*times - 1).min(6);
            let most = if sends {
                RATE_LIMITED_WAIT_MS
            } else {
                RATE_LIMITED_MAX_WAIT_MS
            };
            *until = now_ms + doubled.min(most);
        }
        *until - now_ms
    }

    /// The rate hold after a request was refused as too fast: parts wait
    /// longer each time, others for as long as `too_fast` counts.
    fn rate_limited_wait(&mut self, view: &RequestsView<'_>, request: &Request) -> u64 {
        self.tokens = 0.0;
        if in_parts(request) {
            let doubled = RATE_LIMITED_WAIT_MS << self.parts_refused.min(6);
            self.parts_refused += 1;
            doubled.min(PARTS_REFUSED_MAX_WAIT_MS)
        } else {
            self.waits_for_its_turn(view)
        }
    }

    fn part_succeeded(&mut self) {
        self.parts_refused = 0;
    }

    fn request_succeeded(&mut self, request: &Request) {
        self.too_fast = (0, 0);
        self.server_failed.retain(|(failed, _)| *failed != *request);
    }

    /// Which queued request goes next, if any may now. They go oldest first,
    /// but reads of channels' messages step back behind everything else: a
    /// start asks for some of every channel, and what was just written would
    /// wait for them all. One request in [`READS_ONE_IN`] is a read all the
    /// same, so that whoever adds many people still sees messages. Reads of
    /// the channel the person looks at come before the others', as do those
    /// an edit waits for.
    fn next_request(&self, now_ms: u64, wants_reads: impl Fn(Id) -> bool) -> Option<usize> {
        let uploading = self.uploading();
        let (mut other, mut wanted, mut read) = (None, None, None);
        for (i, (at, _, request)) in self.queue.iter().enumerate() {
            if *at > now_ms || (uploading && in_parts(request)) {
                continue;
            }
            let first = match request {
                Request::GetHistory(g) if wants_reads(g.channel) => &mut wanted,
                Request::GetHistory(_) => &mut read,
                _ => &mut other,
            };
            first.get_or_insert(i);
            if other.is_some() && wanted.is_some() {
                break;
            }
        }
        let reads = wanted.or(read);
        if self.since_read + 1 >= READS_ONE_IN {
            reads.or(other)
        } else {
            other.or(reads)
        }
    }

    /// Takes the queued request that goes now ([`Requests::next_request`]),
    /// if the rate allows one and one is due by `now_ms`. `wants_reads` says
    /// of which channels the reads come before the others'.
    fn take_next(
        &mut self,
        now_ms: u64,
        wants_reads: impl Fn(Id) -> bool,
    ) -> Option<(Pending, Request)> {
        if self.tokens < 1.0 {
            return None;
        }
        let i = self.next_request(now_ms, wants_reads)?;
        let (_, pending, request) = self.queue.remove(i).expect("found above");
        self.tokens -= 1.0;
        self.since_read = match request {
            Request::GetHistory(_) => 0,
            _ => self.since_read.saturating_add(1),
        };
        Some((pending, request))
    }

    /// Sends queued requests as the rate allows ([`Engine::next_request`]).
    fn pump(&mut self, host: &mut RequestsHost<'_>) {
        host.statuses_due(self);
        host.sealing_tick(self);
        host.start_uploads(self);
        debug_assert_eq!(self.reads_only, host.is_reading());
        self.refill(host.now_ms());
        while let Some((pending, request)) =
            self.take_next(host.now_ms(), |channel| wants_reads(&host.view(), channel))
        {
            host.keep(kept_for(&request));
            if host.relaying() {
                if goes_by_relay(&request) {
                    host.send_relayed(self, pending, request, 0);
                } else {
                    let refused = pb::Error {
                        code: ErrorCode::Malformed.into(),
                        message: crate::NOT_BY_RELAY.into(),
                        ..Default::default()
                    };
                    // Nothing came that could be wrong.
                    let _ = host.failed(self, pending, refused);
                }
                continue;
            }
            if let (true, Request::SubmitCommit(commit)) = (in_parts(&request), &request) {
                let bytes = commit.encode_to_vec();
                host.send_part(self, Box::new((pending, request)), bytes, 0);
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            if !host.route_sealed(self, id, &request) {
                let frame = pb::ClientFrame {
                    request_id: id,
                    space: host.space(),
                    request: Some(request.clone()),
                };
                host.push_frame(frame.encode_to_vec());
            }
            self.requests.insert(id, (pending, request));
        }
    }

    /// When the next queued request may go, or the rate allows one (ms).
    fn wakeup(&self) -> Option<u64> {
        let token_at = if self.tokens >= 1.0 {
            self.refilled_ms
        } else {
            let wait = (1.0 - self.tokens) / REQUESTS_PER_SECOND * 1000.0;
            self.refilled_ms + wait.ceil() as u64
        };
        let uploading = self.uploading();
        self.queue
            .iter()
            .filter(|(_, _, request)| !(uploading && in_parts(request)))
            .map(|(not_before, _, _)| (*not_before).max(token_at))
            .min()
    }
}

/// Whether the reads of `channel`'s messages come before others': the person
/// looks at it, or an edit waits for them.
fn wants_reads(view: &RequestsView<'_>, channel: Id) -> bool {
    view.open_channel() == Some(channel)
        || (view
            .channels()
            .get(&channel)
            .is_some_and(|ch| ch.asking_deletions)
            && matches!(
                view.queues().get(&channel).and_then(|q| q.front()),
                Some(crate::Outgoing::Text(t)) if t.edits().is_some()
            ))
}

/// Whether a request is too large for one frame and goes in parts:
/// a commit whose frame, with a little for the framing around it,
/// would pass the whole-frame limit.
fn in_parts(request: &Request) -> bool {
    matches!(request, Request::SubmitCommit(c)
        if c.encoded_len() + 64 > MAX_WHOLE_FRAME_BYTES)
}

impl Engine {
    // Requests work can enqueue requests and events, and a change can be
    // submitted. Some host callbacks swap the state back into the engine and
    // call functions that enter Requests again, so never call this while
    // Requests is already borrowed.
    fn with_requests<T>(&mut self, f: impl FnOnce(&mut Requests, &mut RequestsHost<'_>) -> T) -> T {
        let mut requests = std::mem::take(&mut self.out.requests);
        let result = f(&mut requests, &mut RequestsHost::new(self));
        self.out.requests = requests;
        result
    }

    /// Queues a request; [`Engine::pump`] sends it within the rate.
    pub(crate) fn request(&mut self, pending: Pending, request: Request) {
        self.out.ask(pending, request);
    }

    /// Sends queued requests as the rate allows ([`Engine::next_request`]).
    pub(crate) fn pump(&mut self) {
        self.with_requests(|requests, host| requests.pump(host));
    }

    /// When the next request waits for the rate allowance (ms), if any.
    pub(crate) fn requests_wakeup(&self) -> Option<u64> {
        self.out.requests.wakeup()
    }

    /// How long a request refused as too fast waits, and note the refusal.
    pub(crate) fn rate_limited_wait(&mut self, request: &Request) -> u64 {
        self.with_requests(|requests, host| requests.rate_limited_wait(&host.view(), request))
    }

    pub(crate) fn part_succeeded(&mut self) {
        self.out.requests.part_succeeded();
    }

    pub(crate) fn request_succeeded(&mut self, request: &Request) {
        self.out.requests.request_succeeded(request);
    }

    pub(crate) fn allocate_request_id(&mut self) -> u64 {
        let id = self.out.requests.next_id;
        self.out.requests.next_id += 1;
        id
    }

    pub(crate) fn insert_inflight_request(&mut self, id: u64, pending: Pending, request: Request) {
        self.out.requests.requests.insert(id, (pending, request));
    }

    pub(crate) fn take_inflight_request(&mut self, id: u64) -> Option<(Pending, Request)> {
        self.out.requests.requests.remove(&id)
    }

    pub(crate) fn queue_request_at(&mut self, at: u64, pending: Pending, request: Request) {
        self.out.ask_at(at, pending, request);
    }

    pub(crate) fn pending_requests(&self) -> impl Iterator<Item = &Pending> {
        let sent = self
            .out
            .requests
            .requests
            .values()
            .map(|(pending, _)| pending);
        let queued = self
            .out
            .requests
            .queue
            .iter()
            .map(|(_, pending, _)| pending);
        sent.chain(queued)
    }

    pub(crate) fn pending_requests_mut(&mut self) -> impl Iterator<Item = &mut Pending> {
        let sent = self
            .out
            .requests
            .requests
            .values_mut()
            .map(|(pending, _)| pending);
        let queued = self
            .out
            .requests
            .queue
            .iter_mut()
            .map(|(_, pending, _)| pending);
        sent.chain(queued)
    }

    pub(crate) fn outstanding_requests(&self) -> impl Iterator<Item = (&Pending, &Request)> {
        let sent = self
            .out
            .requests
            .requests
            .values()
            .map(|(pending, request)| (pending, request));
        let queued = self
            .out
            .requests
            .queue
            .iter()
            .map(|(_, pending, request)| (pending, request));
        sent.chain(queued)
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

    pub(crate) fn inflight_requests(&self) -> &BTreeMap<u64, (Pending, Request)> {
        &self.out.requests.requests
    }

    pub(crate) fn queued_requests(&self) -> &VecDeque<(u64, Pending, Request)> {
        &self.out.requests.queue
    }

    pub(crate) fn take_queued_request(
        &mut self,
        mut which: impl FnMut(&Pending) -> bool,
    ) -> Option<(u64, Pending, Request)> {
        let at = self
            .out
            .requests
            .queue
            .iter()
            .position(|(_, pending, _)| which(pending))?;
        self.out.requests.queue.remove(at)
    }

    pub(crate) fn clear_pending_requests(&mut self) {
        self.out.requests.requests.clear();
        self.out.requests.queue.clear();
    }

    #[cfg(test)]
    pub(crate) fn clear_inflight_requests(&mut self) {
        self.out.requests.requests.clear();
    }

    #[cfg(test)]
    pub(crate) fn clear_queued_requests(&mut self) {
        self.out.requests.queue.clear();
    }

    #[cfg(test)]
    pub(crate) fn take_queued_requests(&mut self) -> VecDeque<(u64, Pending, Request)> {
        std::mem::take(&mut self.out.requests.queue)
    }

    #[cfg(test)]
    pub(crate) fn retain_inflight_requests(&mut self, mut keep: impl FnMut(&Pending) -> bool) {
        self.out
            .requests
            .requests
            .retain(|_, (pending, _)| keep(pending));
    }

    pub(crate) fn retain_pending_requests(&mut self, mut keep: impl FnMut(&Pending) -> bool) {
        self.out
            .requests
            .requests
            .retain(|_, (pending, _)| keep(pending));
        self.out
            .requests
            .queue
            .retain(|(_, pending, _)| keep(pending));
    }

    pub(crate) fn clear_request_connection(&mut self) {
        let requests = &mut self.out.requests;
        requests.requests.clear();
        requests.queue.clear();
        requests.server_failed.clear();
        requests.too_fast = (0, 0);
        requests.asked_lately.clear();
        requests.brought_to.clear();
        requests.joins_waited = 0;
    }

    pub(crate) fn capture_unanswered(&mut self) {
        self.with_requests(|requests, host| {
            let unanswered = requests.unanswered(&host.view());
            requests.unanswered = unanswered;
        });
    }

    pub(crate) fn has_unanswered(&self) -> bool {
        self.out.requests.unanswered.is_some()
    }

    pub(crate) fn clear_unanswered(&mut self) {
        self.out.requests.unanswered = None;
    }

    pub(crate) fn changes_landed_saved(&self) -> Vec<u64> {
        self.out.requests.changes_landed.iter().copied().collect()
    }

    pub(crate) fn restore_changes_landed(&mut self, landed: Vec<u64>) {
        self.out.requests.changes_landed = landed.into_iter().collect();
    }

    pub(crate) fn clear_changes_landed(&mut self) {
        self.out.requests.changes_landed.clear();
    }

    pub(crate) fn changes(&self) -> &VecDeque<Asked> {
        &self.out.requests.changes
    }

    pub(crate) fn changes_mut(&mut self) -> &mut VecDeque<Asked> {
        &mut self.out.requests.changes
    }

    pub(crate) fn clear_changes(&mut self) {
        self.out.requests.changes.clear();
    }

    pub(crate) fn submitted(&self) -> Option<&Asked> {
        self.out.requests.submitted.as_ref()
    }

    pub(crate) fn submitted_mut(&mut self) -> &mut Option<Asked> {
        &mut self.out.requests.submitted
    }

    pub(crate) fn clear_submitted(&mut self) {
        self.out.requests.submitted = None;
    }

    #[cfg(test)]
    pub(crate) fn clear_changes_and_submitted(&mut self) {
        self.out.requests.changes.clear();
        self.out.requests.submitted = None;
    }

    pub(crate) fn submitting(&self) -> bool {
        self.out.requests.submitting
    }

    pub(crate) fn set_submitting(&mut self, submitting: bool) {
        self.out.requests.submitting = submitting;
    }

    pub(crate) fn retried(&self) -> bool {
        self.out.requests.retried
    }

    pub(crate) fn set_retried(&mut self, retried: bool) {
        self.out.requests.retried = retried;
    }

    pub(crate) fn take_retried(&mut self) -> bool {
        std::mem::take(&mut self.out.requests.retried)
    }

    pub(crate) fn races(&self) -> u32 {
        self.out.requests.races
    }

    pub(crate) fn set_races(&mut self, races: u32) {
        self.out.requests.races = races;
    }

    pub(crate) fn offered(&self) -> Option<&pb::PublishKeyPackages> {
        self.out.requests.offered.as_ref()
    }

    pub(crate) fn set_offered(&mut self, offered: Option<pb::PublishKeyPackages>) {
        self.out.requests.offered = offered;
    }

    pub(crate) fn take_offered(&mut self) -> Option<pb::PublishKeyPackages> {
        self.out.requests.offered.take()
    }

    pub(crate) fn clear_offered(&mut self) {
        self.out.requests.offered = None;
    }

    pub(crate) fn joins_late(&self) -> bool {
        self.out.requests.joins_late
    }

    #[cfg(test)]
    pub(crate) fn set_joins_late(&mut self, late: bool) {
        self.out.requests.joins_late = late;
    }

    pub(crate) fn replace_joins_late(&mut self, late: bool) -> bool {
        std::mem::replace(&mut self.out.requests.joins_late, late)
    }

    pub(crate) fn joins_waited(&self) -> usize {
        self.out.requests.joins_waited
    }

    pub(crate) fn set_joins_waited(&mut self, waited: usize) {
        self.out.requests.joins_waited = waited;
    }

    #[cfg(test)]
    pub(crate) fn spend_tokens(&mut self) {
        self.out.requests.tokens = 0.0;
    }

    #[cfg(test)]
    pub(crate) fn set_tokens(&mut self, tokens: f64) {
        self.out.requests.tokens = tokens;
    }

    #[cfg(test)]
    pub(crate) fn set_refilled_ms(&mut self, refilled_ms: u64) {
        self.out.requests.refilled_ms = refilled_ms;
    }

    #[cfg(test)]
    pub(crate) fn too_fast(&self) -> (u32, u64) {
        self.out.requests.too_fast
    }

    /// When `request` may go, having been asked before: 0 for at once.
    #[cfg(test)]
    pub(crate) fn asks_at(&mut self, pending: &Pending, request: &Request) -> u64 {
        self.with_requests(|requests, host| requests.asks_at(host.now_ms(), pending, request))
    }

    /// The server took this device's change of the group `slot`. The next one
    /// goes at once if the group follows a later entry than ever by now, or
    /// lacks fewer of the devices that read there, or holds fewer that don't:
    /// that comes to an end, whatever the server says.
    pub(crate) fn change_taken(&mut self, slot: Id) {
        self.with_requests(|requests, host| requests.change_taken(host, slot));
    }

    /// Something happened that no question brought, or the person asks. A wait
    /// that the server set by refusing stays.
    pub(crate) fn news(&mut self) {
        self.with_requests(|requests, host| requests.news(host.now_ms()));
    }

    /// Whether `request` is sent again though nothing else would ask for it
    /// on this connection: the server failed at it, not at what it asks, and
    /// it does no harm twice. Those that a person made or that have waits of
    /// their own aren't.
    pub(crate) fn goes_again(&self, pending: &Pending, request: &Request, e: &pb::Error) -> bool {
        self.out
            .requests
            .goes_again(&RequestsView::new(self), pending, request, e)
    }

    pub(crate) fn ask_again(&mut self, pending: Pending, request: Request, message: String) {
        self.with_requests(|requests, host| requests.ask_again(host, pending, request, message));
    }

    /// `change`, which a person makes now; or, where it is one this device
    /// makes by itself, or the app repeats (joining, leaving, and a
    /// conversation's invites), that alone.
    pub(crate) fn made_now(&self, change: Change) -> Asked {
        self.out.requests.made_now(&RequestsView::new(self), change)
    }

    /// Takes the person's deletions as a moderator that wait, made before
    /// entry `before` or all: they name messages by numbers of the hub then.
    pub(crate) fn take_waiting_deletions(
        &mut self,
        before: Option<u64>,
    ) -> Vec<(u64, u64, Option<[u8; 16]>)> {
        self.with_requests(|requests, host| requests.take_waiting_deletions(&host.view(), before))
    }

    /// The connection dropped: what waits goes on only for so long.
    pub(crate) fn changes_outlast_the_connection(&mut self) {
        self.with_requests(|requests, _| requests.changes_outlast_the_connection());
    }

    /// The server found something else in the place of the entry sent: the
    /// log says what.
    pub(crate) fn unanswered_refused(&mut self, entry: &Signed, asked: Asked) {
        self.with_requests(|requests, host| requests.unanswered_refused(host, entry, asked));
    }

    /// `entry`, this device's own, is in the log: it is in the way of none
    /// queued behind it.
    pub(crate) fn change_landed(&mut self, entry: &Signed) {
        self.with_requests(|requests, _| requests.change_landed(entry));
    }

    /// Whether the log holds `entry`, whatever the server says of it now.
    pub(crate) fn is_in_the_log(&self, entry: &Signed) -> bool {
        self.out
            .requests
            .is_in_the_log(&RequestsView::new(self), entry)
    }

    /// `asked` goes once more in place of `entry`, which was refused.
    pub(crate) fn signs_anew(&mut self, entry: &Signed, asked: Asked) {
        self.with_requests(|requests, _| requests.signs_anew(entry, asked));
    }

    /// The server won't have `entry`, which stood for `asked`, and says why:
    /// those queued behind it go on, but for what touched the same. `anew`:
    /// it may only have been too old by the server's clock, which is ahead of
    /// this one.
    pub(crate) fn change_refused_for_good(
        &mut self,
        entry: &Signed,
        asked: Option<Asked>,
        anew: bool,
        why: String,
    ) {
        self.with_requests(|requests, host| {
            requests.change_refused_for_good(host, entry, asked, anew, why);
        });
    }

    /// Settles what is unanswered, the log being whole.
    pub(crate) fn settle_unanswered(&mut self) {
        self.with_requests(|requests, host| requests.settle_unanswered(host));
    }

    /// Holds the person's changes waiting against what came into the log
    /// since each was made, and drops those not to be made any more.
    pub(crate) fn look_at_changes(&mut self) {
        self.with_requests(|requests, host| requests.look_at_changes(host));
    }

    pub(crate) fn unanswered_saved(&self) -> Vec<pb::UnansweredChange> {
        self.out.requests.unanswered_saved(&RequestsView::new(self))
    }

    pub(crate) fn restore_unanswered(&mut self, saved: Vec<pb::UnansweredChange>) {
        self.with_requests(|requests, _| requests.restore_unanswered(saved));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head() -> (Pending, Request) {
        (Pending::Head, Request::GetHead(pb::GetHead::default()))
    }

    fn read(channel: Id) -> (Pending, Request) {
        let history = pb::GetHistory {
            channel,
            ..Default::default()
        };
        (Pending::Head, Request::GetHistory(history))
    }

    fn queued(requests: impl IntoIterator<Item = (Pending, Request)>) -> Requests {
        let mut queued = Requests::default();
        for (pending, request) in requests {
            queued.queue_at(0, pending, request);
        }
        queued
    }

    /// What goes now: each read's channel, and 0 for the rest.
    fn taken(requests: &mut Requests, looked_at: Id) -> Vec<Id> {
        let next = || {
            let next = requests.take_next(0, |channel| channel == looked_at);
            next.map(|(_, request)| match request {
                Request::GetHistory(g) => g.channel,
                _ => 0,
            })
        };
        std::iter::from_fn(next).collect()
    }

    #[test]
    fn no_more_goes_than_the_rate_allows() {
        let burst = REQUEST_BURST as usize;
        let mut requests = queued((0..burst + 2).map(|_| head()));
        requests.refill(0);
        assert_eq!(taken(&mut requests, 0).len(), burst);
        // The time for one more.
        requests.refill((1_000.0 / REQUESTS_PER_SECOND).ceil() as u64);
        assert_eq!(taken(&mut requests, 0).len(), 1);
        assert_eq!(requests.queue.len(), 1);
    }

    #[test]
    fn an_upload_in_parts_holds_back_the_next_one_alone() {
        let large = Request::SubmitCommit(pb::SubmitCommit {
            welcome: vec![0; MAX_WHOLE_FRAME_BYTES],
            ..Default::default()
        });
        let mut requests = queued([(Pending::Head, large), head()]);
        let part = Pending::CommitPart {
            whole: Box::new(head()),
            bytes: Vec::new(),
            index: 0,
        };
        let sent = Request::SubmitCommitPart(Default::default());
        requests.requests.insert(1, (part, sent));
        assert_eq!(taken(&mut requests, 0).len(), 1);
        assert_eq!(requests.queue.len(), 1);
        requests.requests.clear();
        assert_eq!(taken(&mut requests, 0).len(), 1);
    }

    #[test]
    fn reads_of_the_channel_looked_at_go_first() {
        let mut requests = queued([read(1), read(2), read(3), read(2)]);
        assert_eq!(taken(&mut requests, 2), [2, 2, 1, 3]);
    }

    #[test]
    fn one_request_in_a_few_is_a_read_whatever_else_waits() {
        let rest = (0..2 * READS_ONE_IN).map(|_| head());
        let mut requests = queued([read(1), read(2)].into_iter().chain(rest));
        let order = taken(&mut requests, 0);
        let reads: Vec<usize> = (0..order.len()).filter(|&i| order[i] != 0).collect();
        let one_in = READS_ONE_IN as usize;
        assert_eq!(reads, [one_in - 1, 2 * one_in - 1]);
    }
}
