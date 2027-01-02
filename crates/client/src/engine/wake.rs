//! Waking closed apps and the rest of the engine ([`crate::wake`]).

use moose_core::tokens::Class;
use moose_core::wake::{self, Needs};

use crate::wake::{AGAIN_MS, Choice, FETCHED_MS, Waking, Wanted, rules, unnamed};
use crate::*;

impl Engine {
    /// The tags this device wants to be woken by in this space, in this period
    /// and the next, as `chosen`. None before the log lists this device or a
    /// names key came.
    pub fn wake_wanted(&self, chosen: &Choice, now_ms: u64) -> Option<Vec<Wanted>> {
        if !self.log_lists_this_device() {
            return None;
        }
        let c = self.replay.community.as_ref()?;
        let (me, device) = (self.keys.id(), self.device.device_key());
        let held = self.names.names_keys();
        let kept = rules::wanted(c, &me, &device, &self.text_channel_ids(), chosen);
        let period = wake::period(self.session.server_clock().at(now_ms / 1000));
        rules::roots(c, held, period).first()?;
        let left = [period, period + 1].map(|period| rules::left(c, held, &kept, period));
        Some(left.concat())
    }

    /// Leaves `wanted`, of all spaces together, with the server and nothing
    /// else, filled up so that their number says little; `None`: nothing at
    /// all. For the engine of the account (space 0) alone.
    pub fn leave_tags(&mut self, wanted: Option<&[moose_core::wake::Left]>, now_ms: u64) {
        self.set_time(now_ms);
        let period = wake::period(self.session.server_clock().at(now_ms / 1000));
        let left = wanted.map(|wanted| {
            let own = wake::own_root(&self.keys.device);
            rules::filled(wanted, &own, [period, period + 1])
        });
        self.wake.leave(left.unwrap_or_default());
        self.pump();
    }

    /// Has those woken now who are to hear of what this device sent: the app
    /// goes out of sight, and may be closed.
    pub fn wake_now(&mut self, now_ms: u64) {
        self.set_time(now_ms);
        self.wake.hurry();
        self.pump();
    }

    /// `text` was stored `at` in `channel`: whoever is to hear of it is woken.
    pub(crate) fn wake_for(&mut self, channel: Id, text: &Queued, at: u64, sealed: bool) {
        if text.quiet || !text.deletes.is_empty() {
            return;
        }
        let Some(c) = self.replay.community.as_ref() else {
            return;
        };
        let place = (channel, text.thread().map_or(0, |t| t.id));
        let named = mentions::wake_hints(text.body());
        let now = self.out.clock.now;
        let naming = rules::naming(c, &self.keys.id(), place, named.as_ref(), now);
        self.wake.sent(self.out.clock, place, naming, at, sealed);
    }

    pub(crate) fn wake_tick(&mut self) {
        if !self.signed_in() {
            return;
        }
        if self.space() == 0 {
            self.wake.leave_due(&mut self.out);
        }
        if !self.member() {
            return;
        }
        for text in self.wake.due(self.out.clock) {
            self.name_tags(text);
        }
    }

    pub(crate) fn wake_wakeup(&self) -> Option<u64> {
        let at = self
            .wake
            .wakeup()
            .filter(|_| self.signed_in() && self.member())?;
        Some(at.max(self.out.clock.now_ms + 1))
    }

    /// Asks the server to wake by the tags of `text`, or keeps it for later.
    fn name_tags(&mut self, text: Waking) {
        let Some(c) = self.replay.community.as_ref() else {
            return;
        };
        let period = wake::period(self.server_now());
        let tags = rules::tags(c, self.names.names_keys(), &text.naming, period);
        if tags.is_empty() {
            return self.wake.later(self.out.clock, text, AGAIN_MS);
        }
        let shows = text.naming.shows;
        let class = match shows {
            Needs::Everyone => Class::MentionAll,
            Needs::Mention => Class::Mention,
            _ => Class::WakeHere,
        };
        let channel = match class {
            Class::MentionAll => text.channel,
            _ => 0,
        };
        let mut payment = None;
        if text.sealed {
            match self.pay_to_wake(channel, class) {
                Some(Some(paid)) => payment = Some(paid),
                // It tells nobody who was named, and the texts of it all the
                // same.
                Some(None) if class != Class::WakeHere => {
                    return unnamed(text)
                        .into_iter()
                        .for_each(|text| self.name_tags(text));
                }
                // Never signed in: the server would know who wrote it.
                Some(None) => return self.wake.later(self.out.clock, text, AGAIN_MS),
                None => return self.wake.later(self.out.clock, text, FETCHED_MS),
            }
        }
        // One that is paid for names no more than one request may
        // ([`crate::wake::Wake::sent`]).
        for named in tags.chunks(wake::MOST_NAMED) {
            let request = pb::WakeTags {
                tags: named.iter().map(|tag| tag.to_vec()).collect(),
                at: text.at,
                shows: shows.number().into(),
                channel,
                payment: payment.take(),
            };
            self.out.ask(
                Pending::WakeTags(Box::new(text.clone())),
                Request::WakeTags(request),
            );
        }
    }

    /// The server refused to wake for `text`, with `code`.
    pub(crate) fn not_woken(&mut self, text: Waking, code: ErrorCode) {
        if code == ErrorCode::StaleToken {
            self.outbox.tokens_stale();
        }
        self.wake.refused(self.out.clock, text);
    }

    /// The texts that are being named, as the connection ends.
    pub(crate) fn wake_disconnected(&mut self) {
        let pending = self.out.requests.pending_requests();
        let lost = pending.filter_map(|pending| match pending {
            Pending::WakeTags(text) => Some((**text).clone()),
            _ => None,
        });
        let lost: Vec<Waking> = lost.collect();
        self.wake.disconnected(lost);
    }
}
