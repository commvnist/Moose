//! A member may send only so many texts an hour. One the server refuses for
//! that stays queued: it and the channel's later texts wait as long as the
//! server said, then it goes again by itself. What costs nothing passes.

use moose_core::community::Id;
use moose_proto::v1::{self as pb, ErrorCode};

use super::Outbox;
use crate::{Outgoing, Pending};

impl Outbox {
    /// Whether `e` refuses the text at the head of its channel for now, and
    /// says how long. Slow mode's own refusal gives the text back instead.
    pub(crate) fn over_allowance(&self, pending: &Pending, e: &pb::Error) -> bool {
        let Pending::Send {
            channel, send_id, ..
        } = pending
        else {
            return false;
        };
        let front = self.front(*channel);
        e.code == ErrorCode::RateLimited as i32
            && e.wait_ms > 0
            && e.slow_mode_seconds == 0
            && matches!(front, Some(Outgoing::Text(t)) if t.deletes.is_empty())
            && !self.answered_before(*channel, send_id)
    }

    /// Holds `channel`'s texts until `until` (ms), for the one at the head of
    /// its queue. Answers whether none were held at `now`.
    pub(crate) fn hold_texts(&mut self, channel: Id, now: u64, until: u64) -> bool {
        let Some(Outgoing::Text(text)) = self.front(channel) else {
            return false;
        };
        let send_id = text.send_id;
        let before = self.over_limit.insert(channel, (send_id, until));
        before.is_none_or(|(_, until)| until <= now)
    }

    /// Until when (ms) `channel`'s texts are held at `now`: for as long as
    /// the text that was refused is still queued.
    pub(crate) fn held_until(&self, channel: Id, now: u64) -> Option<u64> {
        let &(send_id, until) = self.over_limit.get(&channel)?;
        let queued = self
            .in_channel(channel)
            .any(|o| matches!(o, Outgoing::Text(t) if t.send_id == send_id));
        (now < until && queued).then_some(until)
    }

    /// Whether `next`, queued in `channel`, waits at `now` for the allowance.
    /// A deletion costs nothing and doesn't.
    pub(crate) fn over_limit(&self, channel: Id, next: &Outgoing, now: u64) -> bool {
        matches!(next, Outgoing::Text(t) if t.deletes.is_empty())
            && self.held_until(channel, now).is_some()
    }
}
