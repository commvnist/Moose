//! The pump: asks for what is due by then, and sends the queued requests as
//! the rate allows.

use crate::requests::failed::{self, Standing};
use crate::requests::in_parts;
use crate::*;

impl Engine {
    /// Sends queued requests as the rate allows ([`crate::requests::Requests::take_next`]).
    pub(crate) fn pump(&mut self) {
        self.statuses_due();
        self.sealing_tick();
        self.start_uploads();
        debug_assert_eq!(self.out.requests.reads_only(), self.is_reading());
        let now_ms = self.out.clock.now_ms;
        self.out.requests.refill(now_ms);
        // Sending one may change which reads the next turn puts first.
        while let Some((pending, request)) =
            self.out
                .requests
                .take_next(self.out.clock.now_ms, |channel| {
                    // The person looks at it, or an edit waits for its messages.
                    self.open_channel == Some(channel)
                        || (self
                            .messages
                            .channels
                            .get(&channel)
                            .is_some_and(|ch| ch.asking_deletions)
                            && matches!(
                                self.outbox.front(channel),
                                Some(Outgoing::Text(t)) if t.edits().is_some()
                            ))
                })
        {
            self.keep(kept_for(&request));
            if self.relaying() {
                if goes_by_relay(&request) {
                    self.send_relayed(pending, request, 0);
                } else {
                    let refused = pb::Error {
                        code: ErrorCode::Malformed.into(),
                        message: NOT_BY_RELAY.into(),
                        ..Default::default()
                    };
                    // Nothing came that could be wrong.
                    let _ = self.failed(pending, refused);
                }
                continue;
            }
            if let (true, Request::SubmitCommit(commit)) = (in_parts(&request), &request) {
                let bytes = commit.encode_to_vec();
                self.send_part(Box::new((pending, request)), bytes, 0);
                continue;
            }
            let id = self.allocate_request_id();
            if !self.route_sealed(id, &request) {
                let frame = pb::ClientFrame {
                    request_id: id,
                    space: self.space(),
                    request: Some(request.clone()),
                };
                self.out.frame(frame.encode_to_vec());
            }
            self.insert_inflight_request(id, pending, request);
        }
    }

    /// How long a request refused as too fast waits, and notes the refusal.
    pub(crate) fn rate_limited_wait(&mut self, request: &Request) -> u64 {
        self.out.requests.rate_limited_wait(
            self.out.clock.now_ms,
            self.open_channel.is_some(),
            || {
                let mut all = self.outbox.all();
                all.any(|(_, o)| matches!(o, Outgoing::Text(_)))
            },
            request,
        )
    }

    /// Whether `request` is sent again though nothing else would ask for it
    /// on this connection ([`failed::goes_again`]).
    pub(crate) fn goes_again(&self, pending: &Pending, request: &Request, e: &pb::Error) -> bool {
        let at = Standing {
            member: self.member(),
            relaying: self.relaying(),
            catches_up: self.history.catches_up(),
            giving_back: self.giving_back(),
        };
        failed::goes_again(&at, pending, request, e)
    }

    pub(crate) fn ask_again(&mut self, pending: Pending, request: Request, message: String) {
        let now_ms = self.out.clock.now_ms;
        if self.out.requests.ask_again(now_ms, pending, request) {
            self.fail(None, message);
        }
    }

    /// The server took this device's change of the group `slot`: the next one
    /// may go at once.
    pub(crate) fn change_taken(&mut self, slot: Id) {
        let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
        let readers = self.current_readers(self.lead(slot));
        let (Some(group), Some(readers)) = (group, readers) else {
            return;
        };
        let members: BTreeSet<_> = group.members().into_iter().map(|(_, d)| d).collect();
        let missing = readers.devices.keys().filter(|d| !members.contains(d));
        let too_many = members.iter().filter(|d| !readers.devices.contains_key(d));
        let left = missing.count() + too_many.count();
        let entry = group.head().map_or(0, |h| h.sequence);
        self.out
            .requests
            .change_taken(self.out.clock.now_ms, slot, entry, left);
    }
}
