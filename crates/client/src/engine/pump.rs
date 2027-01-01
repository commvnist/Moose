//! The pump: asks for what is due by then, and sends the queued requests as
//! the rate allows.

use crate::requests::in_parts;
use crate::*;

impl Engine {
    /// Sends queued requests as the rate allows ([`Requests::take_next`]).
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
                                self.outbox.queues.get(&channel).and_then(|q| q.front()),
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
}
