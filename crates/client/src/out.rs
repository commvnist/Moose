//! What the engine puts out, and the clock it does so by.

use moose_core::community::{Community, Id};
use moose_proto::v1::client_frame::Request;

use crate::requests::Requests;
use crate::{Event, Keep, Pending};

/// The time as last given.
#[derive(Clone, Copy, Default)]
pub(crate) struct Clock {
    /// Unix seconds: what is signed is dated by it, and what others dated
    /// held against it.
    pub(crate) now: u64,
    /// What waits count in, ms: it runs with the clock given and never goes
    /// back, as whatever waits would wait for as long as that did.
    pub(crate) now_ms: u64,
    /// How far that is ahead of the clock given, once that was set back.
    pub(crate) set_back_ms: u64,
}

impl Clock {
    /// When the next change to `c` is dated. Whoever made the last one may
    /// have a clock some minutes ahead, and none may be dated before it.
    pub(crate) fn next_time(self, c: &Community) -> u64 {
        self.now.max(c.head_time)
    }

    /// The clock as last given, Unix ms.
    pub(crate) fn given_ms(self) -> u64 {
        self.now_ms - self.set_back_ms
    }

    /// When the clock says `at` (Unix ms), as waits count (`now_ms`).
    pub(crate) fn waits_until(self, at: u64) -> u64 {
        at.saturating_add(self.set_back_ms)
    }
}

/// The engine's way out.
#[derive(Default)]
pub(crate) struct Out {
    /// Requests: ids, queue and rate, retries, and changes awaiting answers.
    pub(crate) requests: Requests,
    pub(crate) clock: Clock,
    /// What the app is told, oldest first.
    events: Vec<Event>,
    /// What goes to the server, oldest first.
    frames: Vec<Vec<u8>>,
    /// The most that what changed asks to be saved.
    keep: Keep,
}

impl Out {
    /// Queues a request; [`Engine::pump`] sends it within the rate.
    pub(crate) fn ask(&mut self, pending: Pending, request: Request) {
        if let Some(told) = self.requests.request(self.clock.now_ms, pending, request) {
            self.tell(told);
        }
    }

    /// Queues a request to go no earlier than `at` (ms).
    pub(crate) fn ask_at(&mut self, at: u64, pending: Pending, request: Request) {
        self.requests.queue_at(at, pending, request);
    }

    /// Tells the app.
    pub(crate) fn tell(&mut self, event: Event) {
        self.events.push(event);
    }

    /// Tells the app that something failed, `channel`'s where it was one's.
    pub(crate) fn fail(&mut self, channel: Option<Id>, message: impl Into<String>) {
        self.tell(Event::Failed {
            channel,
            message: message.into(),
            unsent: None,
        });
    }

    /// Notes what is to be saved.
    pub(crate) fn keep(&mut self, what: Keep) {
        self.keep = self.keep.max(what);
    }

    /// Sends a frame.
    pub(crate) fn frame(&mut self, bytes: Vec<u8>) {
        self.frames.push(bytes);
    }

    /// The frames to send and the events to tell, which are then gone.
    pub(crate) fn take(&mut self) -> (Vec<Vec<u8>>, Vec<Event>) {
        (
            std::mem::take(&mut self.frames),
            std::mem::take(&mut self.events),
        )
    }

    /// What is to be saved since this was last asked.
    pub(crate) fn take_keep(&mut self) -> Keep {
        std::mem::take(&mut self.keep)
    }

    /// Drops the frames not yet taken: their connection is gone.
    pub(crate) fn drop_frames(&mut self) {
        self.frames.clear();
    }

    /// Drops the events not yet taken.
    pub(crate) fn drop_events(&mut self) {
        self.events.clear();
    }

    pub(crate) fn has_events(&self) -> bool {
        !self.events.is_empty()
    }

    /// How many events wait, to [`Out::forget_events_after`] those that follow.
    pub(crate) fn events_waiting(&self) -> usize {
        self.events.len()
    }

    pub(crate) fn forget_events_after(&mut self, waiting: usize) {
        self.events.truncate(waiting);
    }

    pub(crate) fn last_event_mut(&mut self) -> Option<&mut Event> {
        self.events.last_mut()
    }

    /// Takes over the events `before` had not told: they come first.
    pub(crate) fn tell_after(&mut self, before: &mut Out) {
        let mut events = std::mem::take(&mut before.events);
        events.append(&mut self.events);
        self.events = events;
    }

    #[cfg(test)]
    pub(crate) fn events(&self) -> &Vec<Event> {
        &self.events
    }

    #[cfg(test)]
    pub(crate) fn events_mut(&mut self) -> &mut Vec<Event> {
        &mut self.events
    }
}
