//! Requests: the ids and queue of what this device asks the server, what
//! awaits an answer, the rate and retry limits, and the changes waiting to
//! be submitted.
//!
//! The request ids, the requests in flight and queued, the rate allowance,
//! the retry records and the changes the server has yet to answer for are
//! private here. What the request logic goes by is given to it, and what it
//! leaves to be done in other modules it returns: the engine does that
//! (`engine/pump.rs`, `engine/changes.rs`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::community::Id;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, client_frame::Request};

use crate::{
    LOOKED_AT_WAIT_MS, MAX_WHOLE_FRAME_BYTES, PARTS_REFUSED_MAX_WAIT_MS, Pending,
    RATE_LIMITED_MAX_WAIT_MS, RATE_LIMITED_WAIT_MS, READS_ONE_IN, REQUEST_BURST,
    REQUESTS_PER_SECOND,
};
use unanswered::{Asked, Unanswered};

use crate::call::PendingCall;

pub(crate) mod asking;
pub(crate) mod failed;
pub(crate) mod unanswered;

/// In place of a channel's id, for what is read by the pass of whichever
/// channel: no channel has it.
pub(crate) const ANY_CHANNEL: Id = 0;

/// Where the ids of posted requests begin: past any that a connection reaches,
/// and still a number that JavaScript holds.
const FIRST_POSTED: u64 = 1 << 52;

/// One engine's requests: what it asks the server, how often it may, what
/// awaits an answer and the changes waiting to be submitted.
pub(crate) struct Requests {
    /// Requests sent since the last read of a channel's messages.
    since_read: u32,
    next_id: u64,
    /// How many requests were posted without a session.
    posted: u64,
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
    /// A join was refused as it was dated ([`crate::session::Session::joins_at`]).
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
            since_read: 0,
            next_id: 1,
            posted: 0,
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
    pub(crate) fn refill(&mut self, now_ms: u64) {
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
    pub(crate) fn request(&mut self, now_ms: u64, pending: Pending, request: Request) {
        let at = self.asks_at(now_ms, &pending, &request);
        self.queue_at(at, pending, request);
    }

    /// Queues a request to go no earlier than `at` (ms), asked as it is.
    pub(crate) fn queue_at(&mut self, at: u64, pending: Pending, request: Request) {
        self.queue.push_back((at, pending, request));
    }

    /// How long a request refused as too fast waits. What was refused with it
    /// waits as long; a text waiting to be sent puts no wait off. `looked_at`:
    /// the person looks at a channel.
    fn waits_for_its_turn(
        &mut self,
        now_ms: u64,
        looked_at: bool,
        texts_wait: impl FnOnce() -> bool,
    ) -> u64 {
        if looked_at {
            return LOOKED_AT_WAIT_MS;
        }
        let (times, until) = &mut self.too_fast;
        if now_ms >= *until {
            *times += 1;
            let sends = texts_wait();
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

    /// The rate hold after a request was refused as too fast, noting the
    /// refusal: parts wait longer each time, others for as long as `too_fast`
    /// counts.
    pub(crate) fn rate_limited_wait(
        &mut self,
        now_ms: u64,
        looked_at: bool,
        texts_wait: impl FnOnce() -> bool,
        request: &Request,
    ) -> u64 {
        self.tokens = 0.0;
        if in_parts(request) {
            let doubled = RATE_LIMITED_WAIT_MS << self.parts_refused.min(6);
            self.parts_refused += 1;
            doubled.min(PARTS_REFUSED_MAX_WAIT_MS)
        } else {
            self.waits_for_its_turn(now_ms, looked_at, texts_wait)
        }
    }

    pub(crate) fn part_succeeded(&mut self) {
        self.parts_refused = 0;
    }

    pub(crate) fn request_succeeded(&mut self, request: &Request) {
        self.too_fast = (0, 0);
        self.server_failed.retain(|(failed, _)| *failed != *request);
    }

    /// Which queued request goes next, if any may now. They go oldest first,
    /// but reads of channels' messages step back behind everything else: a
    /// start asks for some of every channel, and what was just written would
    /// wait for them all. One request in [`READS_ONE_IN`] is a read all the
    /// same, so that whoever adds many people still sees messages. Reads of
    /// the channel the person looks at come before the others', as do those
    /// an edit waits for. Those of a channel that `may_read` holds back stay.
    fn next_request(
        &self,
        now_ms: u64,
        may_read: impl Fn(Id) -> bool,
        wants_reads: impl Fn(Id) -> bool,
    ) -> Option<usize> {
        let uploading = self.uploading();
        let (mut other, mut wanted, mut read) = (None, None, None);
        for (i, (at, _, request)) in self.queue.iter().enumerate() {
            if *at > now_ms || (uploading && in_parts(request)) {
                continue;
            }
            if by_pass(request).is_some_and(|channel| !may_read(channel)) {
                continue;
            }
            let first = match request {
                Request::GetHistory(pb::GetHistory { channel, .. })
                | Request::GetKeyLinks(pb::GetKeyLinks { channel, .. }) => {
                    if wants_reads(*channel) {
                        &mut wanted
                    } else {
                        &mut read
                    }
                }
                _ => &mut other,
            };
            first.get_or_insert(i);
            if other.is_some() && wanted.is_some() {
                break;
            }
        }
        let read = wanted.or(read);
        if self.since_read + 1 >= READS_ONE_IN {
            read.or(other)
        } else {
            other.or(read)
        }
    }

    /// Takes the queued request that goes now ([`Requests::next_request`]),
    /// if the rate allows one and one is due by `now_ms`. `wants_reads` says
    /// of which channels the reads come before the others', `may_read` of which
    /// they may go at all.
    pub(crate) fn take_next(
        &mut self,
        now_ms: u64,
        may_read: impl Fn(Id) -> bool,
        wants_reads: impl Fn(Id) -> bool,
    ) -> Option<(Pending, Request)> {
        if self.tokens < 1.0 {
            return None;
        }
        let i = self.next_request(now_ms, may_read, wants_reads)?;
        let (_, pending, request) = self.queue.remove(i).expect("found above");
        self.tokens -= 1.0;
        self.since_read = match request {
            Request::GetHistory(_) | Request::GetKeyLinks(_) => 0,
            _ => self.since_read.saturating_add(1),
        };
        Some((pending, request))
    }

    /// The channels whose passes are shown by what is due by `now_ms`.
    pub(crate) fn channels_read(&self, now_ms: u64) -> BTreeSet<Id> {
        let due = self.queue.iter().filter(|(at, ..)| *at <= now_ms);
        let channels = due.filter_map(|(_, _, request)| by_pass(request));
        channels.collect()
    }

    /// Takes the queued requests that show a pass of `channels`.
    pub(crate) fn take_reads(&mut self, channels: &[Id]) -> Vec<(Pending, Request)> {
        if channels.is_empty() {
            return Vec::new();
        }
        let queue = std::mem::take(&mut self.queue).into_iter();
        let (taken, left): (VecDeque<_>, VecDeque<_>) = queue.partition(|(_, _, request)| {
            by_pass(request).is_some_and(|channel| channels.contains(&channel))
        });
        self.queue = left;
        taken.into_iter().map(|(_, p, r)| (p, r)).collect()
    }

    /// When the next queued request may go, or the rate allows one (ms); and
    /// whether a read is held back by `may_read` beside that.
    pub(crate) fn wakeup(&self, may_read: impl Fn(Id) -> bool) -> (Option<u64>, bool) {
        let token_at = if self.tokens >= 1.0 {
            self.refilled_ms
        } else {
            let wait = (1.0 - self.tokens) / REQUESTS_PER_SECOND * 1000.0;
            self.refilled_ms + wait.ceil() as u64
        };
        let uploading = self.uploading();
        let mut waits = false;
        let may_go = self.queue.iter().filter(|(_, _, request)| {
            if by_pass(request).is_some_and(|channel| !may_read(channel)) {
                waits = true;
                return false;
            }
            !(uploading && in_parts(request))
        });
        let at = may_go
            .map(|(not_before, _, _)| (*not_before).max(token_at))
            .min();
        (at, waits)
    }
}

/// The channel whose pass `request` shows, where it shows one: whoever reads
/// messages or what opens them, or asks about a release set. [`ANY_CHANNEL`]
/// for who asks for profiles.
pub(crate) fn by_pass(request: &Request) -> Option<Id> {
    match request {
        Request::GetHistory(g) => Some(g.channel),
        // Not to look at them: it would be seen whose pass that is, as what is
        // put right is put signed in.
        Request::GetKeyLinks(g) if !g.look => Some(g.channel),
        Request::GetSets(g) => Some(g.channel),
        Request::DropSet(d) => Some(d.channel),
        Request::GetProfiles(_) => Some(ANY_CHANNEL),
        Request::CreateUpload(c) if !c.set.is_empty() => Some(c.channel),
        _ => None,
    }
}

/// The place for that pass.
pub(crate) fn pass_in(request: &mut Request) -> Option<&mut Option<pb::TokenPayment>> {
    match request {
        Request::GetHistory(g) => Some(&mut g.pass),
        Request::GetKeyLinks(g) if !g.look => Some(&mut g.pass),
        Request::GetSets(g) => Some(&mut g.pass),
        Request::DropSet(d) => Some(&mut d.pass),
        Request::GetProfiles(p) => Some(&mut p.pass),
        Request::CreateUpload(c) if !c.set.is_empty() => Some(&mut c.pass),
        _ => None,
    }
}

/// Whether a request is too large for one frame and goes in parts:
/// a commit whose frame, with a little for the framing around it,
/// would pass the whole-frame limit.
pub(crate) fn in_parts(request: &Request) -> bool {
    matches!(request, Request::SubmitCommit(c)
        if c.encoded_len() + 64 > MAX_WHOLE_FRAME_BYTES)
}

/// What the engine reads and changes of the requests.
impl Requests {
    /// As [`crate::Engine::awaits_much`].
    #[must_use]
    pub(crate) fn awaits_much(&self) -> bool {
        self.requests.values().any(|(pending, _)| {
            matches!(
                pending,
                Pending::Entries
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
                    | Pending::Headlines { .. }
                    | Pending::History { .. }
                    | Pending::PinLists { .. }
                    | Pending::Reports
                    | Pending::ReportMessage(_)
                    | Pending::Deletions { .. }
                    | Pending::LinksWalked { .. }
            )
        })
    }

    pub(crate) fn allocate_request_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// The id of a request posted without a session, which the server isn't
    /// told. It is none of the connection's: one left out there would say that
    /// this device posted something in between.
    pub(crate) fn allocate_posted_id(&mut self) -> u64 {
        self.posted += 1;
        FIRST_POSTED + self.posted
    }

    pub(crate) fn inflight_request(&self, id: u64) -> Option<&(Pending, Request)> {
        self.requests.get(&id)
    }

    pub(crate) fn insert_inflight_request(&mut self, id: u64, pending: Pending, request: Request) {
        self.requests.insert(id, (pending, request));
    }

    pub(crate) fn take_inflight_request(&mut self, id: u64) -> Option<(Pending, Request)> {
        self.requests.remove(&id)
    }

    pub(crate) fn pending_requests(&self) -> impl Iterator<Item = &Pending> {
        let sent = self.requests.values().map(|(pending, _)| pending);
        let queued = self.queue.iter().map(|(_, pending, _)| pending);
        sent.chain(queued)
    }

    pub(crate) fn pending_requests_mut(&mut self) -> impl Iterator<Item = &mut Pending> {
        let sent = self.requests.values_mut().map(|(pending, _)| pending);
        let queued = self.queue.iter_mut().map(|(_, pending, _)| pending);
        sent.chain(queued)
    }

    /// Whether a token for `channel`'s call is asked for.
    pub(crate) fn asks_for_call_token(&self, channel: Id) -> bool {
        self.pending_requests().any(|p| {
            matches!(
                p, Pending::Call(PendingCall::Token { channel: of }) if *of == channel
            )
        })
    }

    /// What asks to send keys in `channel`'s call counts for nothing any
    /// more: its answer is let go, though it still goes.
    pub(crate) fn forget_call_keys(&mut self, channel: Id) {
        for pending in self.pending_requests_mut() {
            if matches!(pending, Pending::Call(PendingCall::Keys { channel: of }) if *of == channel)
            {
                *pending = Pending::Call(PendingCall::Gone);
            }
        }
    }

    pub(crate) fn outstanding_requests(&self) -> impl Iterator<Item = (&Pending, &Request)> {
        let sent = self
            .requests
            .values()
            .map(|(pending, request)| (pending, request));
        let queued = self
            .queue
            .iter()
            .map(|(_, pending, request)| (pending, request));
        sent.chain(queued)
    }

    #[cfg(test)]
    pub(crate) fn inflight_requests(&self) -> &BTreeMap<u64, (Pending, Request)> {
        &self.requests
    }

    #[cfg(test)]
    pub(crate) fn queued_requests(&self) -> &VecDeque<(u64, Pending, Request)> {
        &self.queue
    }

    pub(crate) fn take_queued_request(
        &mut self,
        mut which: impl FnMut(&Pending) -> bool,
    ) -> Option<(u64, Pending, Request)> {
        let at = self
            .queue
            .iter()
            .position(|(_, pending, _)| which(pending))?;
        self.queue.remove(at)
    }

    pub(crate) fn clear_pending_requests(&mut self) {
        self.requests.clear();
        self.queue.clear();
    }

    #[cfg(test)]
    pub(crate) fn clear_inflight_requests(&mut self) {
        self.requests.clear();
    }

    #[cfg(test)]
    pub(crate) fn clear_queued_requests(&mut self) {
        self.queue.clear();
    }

    #[cfg(test)]
    pub(crate) fn take_queued_requests(&mut self) -> VecDeque<(u64, Pending, Request)> {
        std::mem::take(&mut self.queue)
    }

    #[cfg(test)]
    pub(crate) fn retain_inflight_requests(&mut self, mut keep: impl FnMut(&Pending) -> bool) {
        self.requests.retain(|_, (pending, _)| keep(pending));
    }

    pub(crate) fn retain_pending_requests(&mut self, mut keep: impl FnMut(&Pending) -> bool) {
        self.requests.retain(|_, (pending, _)| keep(pending));
        self.queue.retain(|(_, pending, _)| keep(pending));
    }

    pub(crate) fn clear_request_connection(&mut self) {
        self.requests.clear();
        self.queue.clear();
        self.server_failed.clear();
        self.too_fast = (0, 0);
        self.asked_lately.clear();
        self.brought_to.clear();
        self.joins_waited = 0;
    }

    /// Notes the person's change that was sent and not answered. `member`:
    /// this identity is one.
    pub(crate) fn capture_unanswered(&mut self, member: bool) {
        let unanswered = self.unanswered(member);
        self.unanswered = unanswered;
    }

    pub(crate) fn has_unanswered(&self) -> bool {
        self.unanswered.is_some()
    }

    pub(crate) fn clear_unanswered(&mut self) {
        self.unanswered = None;
    }

    pub(crate) fn changes_landed_saved(&self) -> Vec<u64> {
        self.changes_landed.iter().copied().collect()
    }

    pub(crate) fn restore_changes_landed(&mut self, landed: Vec<u64>) {
        self.changes_landed = landed.into_iter().collect();
    }

    pub(crate) fn clear_changes_landed(&mut self) {
        self.changes_landed.clear();
    }

    pub(crate) fn changes(&self) -> &VecDeque<Asked> {
        &self.changes
    }

    pub(crate) fn changes_mut(&mut self) -> &mut VecDeque<Asked> {
        &mut self.changes
    }

    pub(crate) fn clear_changes(&mut self) {
        self.changes.clear();
    }

    pub(crate) fn submitted(&self) -> Option<&Asked> {
        self.submitted.as_ref()
    }

    pub(crate) fn submitted_mut(&mut self) -> &mut Option<Asked> {
        &mut self.submitted
    }

    pub(crate) fn clear_submitted(&mut self) {
        self.submitted = None;
    }

    pub(crate) fn submitting(&self) -> bool {
        self.submitting
    }

    pub(crate) fn set_submitting(&mut self, submitting: bool) {
        self.submitting = submitting;
    }

    pub(crate) fn retried(&self) -> bool {
        self.retried
    }

    pub(crate) fn set_retried(&mut self, retried: bool) {
        self.retried = retried;
    }

    pub(crate) fn take_retried(&mut self) -> bool {
        std::mem::take(&mut self.retried)
    }

    pub(crate) fn races(&self) -> u32 {
        self.races
    }

    pub(crate) fn set_races(&mut self, races: u32) {
        self.races = races;
    }

    pub(crate) fn offered(&self) -> Option<&pb::PublishKeyPackages> {
        self.offered.as_ref()
    }

    pub(crate) fn set_offered(&mut self, offered: Option<pb::PublishKeyPackages>) {
        self.offered = offered;
    }

    pub(crate) fn take_offered(&mut self) -> Option<pb::PublishKeyPackages> {
        self.offered.take()
    }

    pub(crate) fn clear_offered(&mut self) {
        self.offered = None;
    }

    pub(crate) fn joins_late(&self) -> bool {
        self.joins_late
    }

    #[cfg(test)]
    pub(crate) fn set_joins_late(&mut self, late: bool) {
        self.joins_late = late;
    }

    pub(crate) fn replace_joins_late(&mut self, late: bool) -> bool {
        std::mem::replace(&mut self.joins_late, late)
    }

    pub(crate) fn joins_waited(&self) -> usize {
        self.joins_waited
    }

    pub(crate) fn set_joins_waited(&mut self, waited: usize) {
        self.joins_waited = waited;
    }

    #[cfg(test)]
    pub(crate) fn set_tokens(&mut self, tokens: f64) {
        self.tokens = tokens;
    }

    #[cfg(test)]
    pub(crate) fn set_refilled_ms(&mut self, refilled_ms: u64) {
        self.refilled_ms = refilled_ms;
    }

    #[cfg(test)]
    pub(crate) fn too_fast(&self) -> (u32, u64) {
        self.too_fast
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
            let next = requests.take_next(0, |_| true, |channel| channel == looked_at);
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
