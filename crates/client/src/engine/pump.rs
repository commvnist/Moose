//! The pump: asks for what is due by then, and sends the queued requests as
//! the rate allows.

use crate::outbox::Outbox;
use crate::requests::failed::{self, Standing};
use crate::requests::{ANY_CHANNEL, in_parts};
use crate::*;

impl Engine {
    /// Sends queued requests as the rate allows ([`crate::requests::Requests::take_next`]).
    pub(crate) fn pump(&mut self) {
        self.statuses_due();
        self.sealing_tick();
        self.line_tick();
        self.start_uploads();
        self.file_reports();
        let now_ms = self.out.clock.now_ms;
        self.out.requests.refill(now_ms);
        let by_pass = self.reads_by_pass();
        let passes = if by_pass {
            self.passes_to_read()
        } else {
            BTreeMap::new()
        };
        let may_read = |channel| !by_pass || passes.contains_key(&channel);
        // Sending one may change which reads the next turn puts first.
        while let Some((pending, request)) =
            self.out
                .requests
                .take_next(self.out.clock.now_ms, may_read, |channel| {
                    // The person looks at it, or an edit waits for its messages.
                    self.open_channel == Some(channel)
                        || (self.messages.asking_deletions(channel)
                            && matches!(
                                self.outbox.front(channel),
                                Some(Outgoing::Text(t)) if t.edits().is_some()
                            ))
                })
        {
            self.keep(kept_for(&request));
            if let (true, Request::SubmitCommit(commit)) = (in_parts(&request), &request) {
                let bytes = commit.encode_to_vec();
                self.send_part(Box::new((pending, request)), bytes, 0);
                continue;
            }
            // What is kept to ask again has no pass: it goes with that of then.
            let mut sent = request.clone();
            let mut shown = None;
            match &mut sent {
                Request::GetHistory(h) => {
                    h.pass = passes.get(&h.channel).cloned();
                    shown.clone_from(&h.pass);
                }
                Request::GetProfiles(p) => {
                    p.pass = passes.get(&ANY_CHANNEL).cloned();
                    shown.clone_from(&p.pass);
                }
                _ => {}
            }
            let space = self.space();
            let id = if Outbox::is_sealed(&sent) {
                let id = self.out.requests.allocate_posted_id();
                if let Some(pass) = &shown {
                    self.outbox.pass_shown(id, pass);
                }
                self.outbox.post(space, id, sent);
                id
            } else {
                let id = self.out.requests.allocate_request_id();
                let frame = pb::ClientFrame {
                    request_id: id,
                    space,
                    request: Some(sent),
                };
                self.out.frame(frame.encode_to_vec());
                id
            };
            self.out
                .requests
                .insert_inflight_request(id, pending, request);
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
        let group = self.groups.group_of(slot);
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
