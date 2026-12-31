//! Messages that disappear: how long what this device sends stays, and when
//! something is due.
//!
//! A message carries its own lifetime, inside what its sender signs. An edit
//! or reaction carries that of the message it belongs to, so devices clear
//! both together; the server, which can't tell what belongs to what, is told
//! how much is left of it.

use moose_core::community::MESSAGE_TIMER;
use moose_core::keys::PublicKey;

/// How much longer than its message a server may keep an edit or reaction,
/// so that it never goes first.
const MARGIN_SECONDS: u64 = 300;
/// The most of it, where the server's clock stands still or went back.
const MOST_MARGIN_SECONDS: u32 = 7_200;

/// How much further one clock of this device may move than the other before
/// what was heard of the server's no longer counts.
const JUMP_MS: u64 = 300_000;

/// How long a message stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lasting {
    /// In seconds ([`crate::Message::disappears_after`]); 0: for good.
    pub after: u32,
    /// For an edit or reaction, whose `after` is its message's: that
    /// message's [`crate::Message::server_time`]. 0 for any other.
    pub since: u64,
}

impl Lasting {
    /// A text's own.
    pub(crate) fn text(after: u32) -> Self {
        Self {
            after: counted(after),
            since: 0,
        }
    }

    /// Whether the message it belongs to is due by the server's clock.
    pub(crate) fn is_over(self, server_now: u64) -> bool {
        self.after != 0
            && self.since != 0
            && server_now >= self.since.saturating_add(self.after.into())
    }

    /// What the server is told (SendMessage.disappears_after).
    pub(crate) fn told(self, server_now: u64) -> u32 {
        if self.after == 0 || self.since == 0 {
            return self.after;
        }
        let until = u64::from(self.after) + MARGIN_SECONDS;
        let until = self.since.saturating_add(until);
        let most = self.after + MOST_MARGIN_SECONDS;
        u32::try_from(until.saturating_sub(server_now)).map_or(most, |left| left.clamp(1, most))
    }
}

/// `after` as it counts: outside its limits a message stays.
pub(crate) fn counted(after: u32) -> u32 {
    if MESSAGE_TIMER.contains(&after) {
        after
    } else {
        0
    }
}

/// What this device knows of its server's clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct ServerClock {
    /// How far it is ahead of this device's, in seconds; `None` before the
    /// server said, and once this device's was set anew since.
    pub ahead: Option<i64>,
    /// It said so once.
    pub(crate) told: bool,
    /// The time two other members reached: each signed a message from here
    /// at it or later. It can't be earlier than that, and nobody says so
    /// alone. In a place with only one other member it stays 0, so where
    /// that server's clock is behind, messages stay until it says otherwise.
    pub newest_sent: u64,
    /// Who signed the newest, and when; and who the newest of the others.
    first: Option<(PublicKey, u64)>,
    second: Option<PublicKey>,
    /// How far this device's clock is from one that nobody sets, in ms: now,
    /// and when the server's was heard last.
    offset: Option<i64>,
    heard_at: Option<i64>,
}

impl ServerClock {
    pub(crate) fn heard(&mut self, server_time: u64, now: u64) {
        if server_time != 0 {
            self.ahead = Some(server_time.cast_signed().wrapping_sub(now.cast_signed()));
            (self.heard_at, self.told) = (self.offset, true);
        }
    }

    /// This device's clock says `now_ms` where one that only runs says
    /// `steady_ms`. Where that one stops while the device sleeps, a long
    /// sleep counts as a jump: the server says its time again.
    pub(crate) fn runs(&mut self, now_ms: u64, steady_ms: u64) {
        let offset = now_ms.cast_signed().wrapping_sub(steady_ms.cast_signed());
        self.offset = Some(offset);
        if self
            .heard_at
            .is_some_and(|at| at.abs_diff(offset) > JUMP_MS)
        {
            (self.ahead, self.heard_at) = (None, None);
        }
    }

    /// `sender`, another member, signed a message at `sent_at`.
    pub(crate) fn signed(&mut self, sender: PublicKey, sent_at: u64) {
        match self.first {
            Some((first, at)) if first == sender => {
                self.first = Some((sender, at.max(sent_at)));
            }
            Some((first, at)) if sent_at > at => {
                (self.second, self.newest_sent) = (Some(first), at);
                self.first = Some((sender, sent_at));
            }
            Some(_) if self.second.is_none() || sent_at > self.newest_sent => {
                (self.second, self.newest_sent) = (Some(sender), sent_at);
            }
            Some(_) => {}
            None => self.first = Some((sender, sent_at)),
        }
    }

    /// The server's time where this device's is `now`, as the server has it.
    pub(crate) fn at(&self, now: u64) -> u64 {
        now.saturating_add_signed(self.ahead.unwrap_or(0))
    }

    /// Whether what this device sent at `sent`, by its own clock, is due.
    /// Both clocks must say so: neither a server that lies about the time
    /// nor a wrong clock here ends it early alone, and where the server's
    /// isn't known, what others signed must.
    pub(crate) fn is_due(&self, sent: u64, after: u32, now: u64) -> bool {
        let due = sent.saturating_add(after.into());
        let server = self.ahead.map_or(0, |_| self.at(now));
        after != 0 && now >= due && server.max(self.newest_sent) >= due
    }
}

/// How often one request goes again for its date: once where the clock was set
/// while it was under way, and once by the other clock.
const DATE_TRIES: u8 = 2;
/// How far apart two dates are for a server to take only one of them, in s.
const FAR_SECONDS: u64 = 60;

/// The date of a request signed for the server a home passes it on to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Dated {
    pub at: u64,
    by_steady: bool,
    offset: Option<i64>,
    /// How often the request was refused for its date before.
    pub tries: u8,
}

/// By what those requests are dated: this device's clock, and once a server
/// refused one for that, the last date of that clock a server took and what
/// the clock nobody sets has counted since. Never by what a server says the
/// time is: one that lies could have requests signed for days to come.
#[derive(Default)]
pub(crate) struct RequestDates {
    /// How far this device's clock is from the one nobody sets, in ms.
    offset: Option<i64>,
    /// A date taken, and what the clock nobody sets said then, both in ms.
    taken: Option<(i64, i64)>,
    by_steady: bool,
    /// The other of the two was refused, and nothing taken since.
    refused: bool,
}

impl RequestDates {
    pub(crate) fn runs(&mut self, now_ms: u64, steady_ms: u64) {
        self.offset = Some(now_ms.cast_signed().wrapping_sub(steady_ms.cast_signed()));
    }

    fn date(&self, by_steady: bool, now_ms: u64) -> Option<u64> {
        if !by_steady {
            return Some(now_ms / 1_000);
        }
        let ((at, then), offset) = (self.taken?, self.offset?);
        let since = { now_ms.cast_signed() }.wrapping_sub(offset);
        let since = since.wrapping_sub(then).max(0);
        u64::try_from(at.saturating_add(since) / 1_000).ok()
    }

    /// The date of a request signed now.
    pub(crate) fn next(&mut self, now_ms: u64, tries: u8) -> Dated {
        let own = now_ms / 1_000;
        let steady = self.date(true, now_ms).filter(|_| self.by_steady);
        let steady = steady.filter(|at| at.abs_diff(own) > FAR_SECONDS);
        self.by_steady = steady.is_some();
        Dated {
            at: steady.unwrap_or(own),
            by_steady: self.by_steady,
            offset: self.offset,
            tries,
        }
    }

    pub(crate) fn was_taken(&mut self, dated: Dated) {
        self.refused = false;
        // Where the clock was set meanwhile, it isn't known which of the two
        // the date was by.
        if let (false, Some(offset)) = (dated.by_steady, dated.offset)
            && self.offset.is_some_and(|now| now.abs_diff(offset) < 1_000)
        {
            let at = dated.at.cast_signed().saturating_mul(1_000);
            self.taken = Some((at, at.wrapping_sub(offset)));
        }
    }

    /// A server refused a request for its date: whether it goes once more
    /// with another.
    pub(crate) fn was_refused(&mut self, dated: Dated, now_ms: u64) -> bool {
        if dated.tries >= DATE_TRIES {
            return false;
        }
        let far = |at: Option<u64>| at.is_some_and(|at| at.abs_diff(dated.at) > FAR_SECONDS);
        let set = { self.offset.zip(dated.offset) }
            .is_some_and(|(now, then)| now.abs_diff(then) > FAR_SECONDS * 1_000);
        if set && far(self.date(dated.by_steady, now_ms)) {
            // The clock was set since; that the answer took long is no such
            // thing.
            return true;
        }
        if self.by_steady == dated.by_steady {
            if self.refused {
                (self.refused, self.by_steady) = (false, false);
                return false;
            }
            (self.refused, self.by_steady) = (true, !dated.by_steady);
        }
        far(self.date(self.by_steady, now_ms))
    }
}

#[cfg(test)]
mod tests {
    use moose_proto::Message as _;
    use moose_proto::v1 as pb;

    use super::*;
    use crate::names::names_keys::Read;
    use crate::{Engine, Event, Sending};

    const DAY: u32 = 86_400;

    #[test]
    fn an_edit_is_kept_by_the_server_for_what_is_left_of_its_message() {
        let of = |since| Lasting { after: DAY, since };
        assert_eq!(Lasting::text(DAY).told(5_000_000), DAY);
        assert_eq!(Lasting::default().told(5_000_000), 0);
        assert_eq!(of(1_000).told(1_000), DAY + 300);
        assert_eq!(of(1_000).told(1_000 + 80_000), 6_700);
        // A server whose clock went back or stands still.
        assert_eq!(of(1_000_000).told(1_000), DAY + 7_200);
        assert_eq!(of(1_000).told(u64::MAX), 1);
        // One that says the end of time.
        assert_eq!(of(u64::MAX).told(1_000), DAY + 7_200);
        assert_eq!(of(u64::MAX).told(u64::MAX), 1);
        assert!(!of(1_000).is_over(1_000 + 86_399));
        assert!(of(1_000).is_over(1_000 + 86_400));
        assert!(!Lasting::text(DAY).is_over(u64::MAX));
    }

    /// Each answer takes longer than two dates may be apart: the clock that
    /// went on meanwhile wasn't set.
    #[test]
    fn a_server_slow_to_refuse_a_date_is_asked_three_times_at_most() {
        for set in [0, 7_200_000] {
            let mut dates = RequestDates::default();
            let (mut now, mut steady) = (1_750_000_000_000, 5_000);
            dates.runs(now, steady);
            let first = dates.next(now, 0);
            dates.was_taken(first);
            let mut tries = 0;
            loop {
                let dated = dates.next(now, tries);
                (now, steady) = (now + 90_000 + set, steady + 90_000);
                dates.runs(now, steady);
                if !dates.was_refused(dated, now) {
                    break;
                }
                tries += 1;
                assert!(tries <= DATE_TRIES, "{set}");
            }
        }
    }

    #[test]
    fn a_length_outside_its_limits_is_none() {
        for (said, counts) in [(1, 0), (86_399, 0), (DAY, DAY), (31_536_001, 0)] {
            assert_eq!(counted(said), counts);
        }
    }

    #[test]
    fn a_sent_text_is_due_once_both_clocks_say_so() {
        let sent = 1_750_000_000;
        let due = sent + u64::from(DAY);
        let mut clock = ServerClock::default();
        // Nobody but this device says what time it is.
        assert!(!clock.is_due(sent, DAY, due));
        clock.heard(sent, sent);
        assert!(!clock.is_due(sent, DAY, due - 1));
        assert!(clock.is_due(sent, DAY, due));
        assert!(!clock.is_due(sent, 0, u64::MAX));
        // The server's a year ahead: this device's own still counts.
        clock.heard(sent + 31_536_000, sent);
        assert!(!clock.is_due(sent, DAY, due - 1));
        // This device's a year ahead, its server's right.
        clock.heard(sent, sent + 31_536_000);
        assert!(!clock.is_due(sent, DAY, sent + 31_536_000));
        assert!(clock.is_due(sent, DAY, due + 31_536_000));
        // The server's a year behind, while people go on writing.
        clock.heard(sent - 31_536_000, sent);
        assert!(!clock.is_due(sent, DAY, due));
        let people: [PublicKey; 3] =
            std::array::from_fn(|_| moose_core::keys::SigningKey::generate().public());
        // Not by the word of one, however often and however far ahead.
        clock.signed(people[0], due);
        clock.signed(people[0], u64::MAX);
        assert!(!clock.is_due(sent, DAY, due));
        clock.signed(people[1], due - 1);
        assert!(!clock.is_due(sent, DAY, due));
        clock.signed(people[2], due);
        assert!(clock.is_due(sent, DAY, due));
        clock.signed(people[1], due + 5);
        clock.signed(people[2], due + 3);
        assert_eq!(clock.newest_sent, due + 5);
        // Two others, the second of whom comes to be the newest.
        let mut clock = ServerClock::default();
        for (who, at, newest) in [(0, 5, 0), (1, 3, 3), (1, 9, 5), (0, 7, 7), (1, 8, 7)] {
            clock.signed(people[who], at);
            assert_eq!(clock.newest_sent, newest);
        }
    }

    #[test]
    fn a_clock_set_anew_ends_nothing_until_the_server_says_its_time_again() {
        let (year, sent) = (31_536_000, 1_750_000_000);
        let mut r = timed();
        let (channel, now) = (r.channel, r.e.now());
        r.e.steady(now * 1_000, 5_000);
        r.e.hear_server_clock(now, now);
        r.e.send_text(channel, "hello", now * 1_000);
        r.send_queued(9).unwrap();
        r.accept(1, now);
        // Minutes pass, on both; then this device's is set a year on.
        r.e.steady((now + 900) * 1_000, 905_000);
        assert_eq!(r.e.server_clock().ahead, Some(0));
        let jumped = (now + 900 + year) * 1_000;
        r.e.steady(jumped, 905_000);
        assert_eq!(r.e.server_clock().ahead, None);
        r.e.tick(jumped);
        assert_eq!(r.e.sent().len(), 1);
        // The server's word is what counts from here.
        r.e.hear_server_clock(now + 901, now + 900 + year);
        r.e.steady(jumped + 60_000, 965_000);
        assert_eq!(r.e.server_clock().ahead, Some(1 - year.cast_signed()));
        r.e.tick(jumped + 60_000);
        assert_eq!(r.e.sent().len(), 1);
        // Set back, it is as unknown.
        let mut clock = ServerClock::default();
        clock.runs(sent * 1_000, 0);
        clock.heard(sent, sent);
        clock.runs((sent - year) * 1_000, 1_000);
        assert_eq!(clock.ahead, None);
    }

    /// A device a year fast, whose texts would go as it reads its own.
    #[test]
    fn a_device_whose_clock_is_ahead_keeps_its_texts_until_the_server_says_so() {
        let year = 31_536_000;
        let mut r = timed();
        let channel = r.channel;
        let server = r.e.now();
        r.e.set_time((server + year) * 1_000);
        r.e.hear_server_clock(server, r.e.now());
        let now = r.e.now_ms();
        r.e.send_text(channel, "hello", now);
        r.send_queued(9).unwrap();
        r.accept(1, server);
        // Its own text again, from the server, as it is signed.
        let head = r.log().head_sequence;
        r.e.send_text(channel, "again", now);
        let (sent, _) = r.send_queued(head).unwrap();
        r.accept(2, server);
        let stored = |id, server_time| pb::StoredMessage {
            id,
            channel,
            sender_device: vec![],
            epoch: 0,
            envelope: sent.envelope.clone(),
            server_time,
            ..Default::default()
        };
        let group = r.e.slots_mut().get_mut(&channel).unwrap().group.as_mut();
        let opened = group.unwrap().open(&sent.envelope).unwrap();
        assert!(opened.sent_at >= server + year);
        r.e.opened_content(&stored(2, server), &opened, false)
            .unwrap();
        assert_eq!(r.e.server_clock().newest_sent, 0);
        assert_eq!(r.e.server_clock().first, None);
        r.e.tick(now + u64::from(DAY) * 1_000 - 1_000);
        assert_eq!(r.e.sent().len(), 2);

        // Each message that comes says what time the server has.
        let live = |id, server_time| {
            let message = pb::event::Event::Message(stored(id, server_time));
            let event = pb::Event {
                event: Some(message),
            };
            let frame = Some(pb::server_frame::Frame::Event(event));
            pb::ServerFrame { space: 0, frame }.encode_to_vec()
        };
        let now = r.e.now_ms();
        r.e.receive(&live(3, server + 50), now).unwrap();
        assert_eq!(r.e.server_clock().at(r.e.now()), server + 50);
    }

    fn set(seconds: u32) -> pb::community_entry::Change {
        pb::community_entry::Change::SetCommunity(pb::SetCommunity {
            message_timer_seconds: Some(seconds),
            ..Default::default()
        })
    }

    fn text(body: &str) -> pb::Content {
        pb::Content {
            kind: Some(pb::content::Kind::Text(pb::Text {
                body: body.into(),
                ..Default::default()
            })),
        }
    }

    fn edit(body: &str) -> pb::Content {
        pb::Content {
            kind: Some(pb::content::Kind::Edit(pb::Edit {
                target: 7,
                body: body.into(),
                target_ref: vec![1; 16],
                ..Default::default()
            })),
        }
    }

    /// A community whose timer is a day.
    fn timed() -> Read {
        let mut r = Read::owned();
        let by = r.owner_key();
        r.write(&by, set(DAY), None);
        r
    }

    fn shown(r: &mut Read) -> Vec<(String, u32)> {
        let events = r.e.take().1.into_iter();
        let texts = events.filter_map(|e| match e {
            Event::Message(m) => Some((m.text, m.disappears_after)),
            _ => None,
        });
        texts.collect()
    }

    #[test]
    fn a_text_keeps_the_lifetime_the_timer_gave_it_as_it_was_queued() {
        let mut r = timed();
        let (channel, now) = (r.channel, r.e.now_ms());
        r.e.send_text(channel, "hello", now);
        assert_eq!(r.e.queued()[0].disappears_after, DAY);
        // Longer from now on, and restarted before it went.
        let by = r.owner_key();
        r.write(&by, set(7 * DAY), None);
        let state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        let kept = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        assert_eq!(kept.queued()[0].disappears_after, DAY);

        let (sent, opened) = r.send_queued(9).unwrap();
        assert_eq!(sent.disappears_after, Some(DAY));
        assert_eq!(opened.disappears_after, DAY);
        r.accept(1, now / 1_000);
        assert_eq!(shown(&mut r), [("hello".to_owned(), DAY)]);

        r.write(&by, set(0), None);
        r.e.send_text(channel, "stays", now);
        let (sent, opened) = r.send_queued(9).unwrap();
        assert_eq!(sent.disappears_after, Some(0));
        assert_eq!(opened.disappears_after, 0);
    }

    #[test]
    fn a_text_sent_again_keeps_what_its_first_try_said() {
        let mut r = timed();
        let (channel, now) = (r.channel, r.e.now_ms());
        let sending = Sending {
            send_id: Some([3; 16]),
            again: true,
            lasting: Some(Lasting::text(30 * DAY)),
            ..Sending::new(text("again"))
        };
        r.e.send(channel, sending, now);
        let (sent, opened) = r.send_queued(9).unwrap();
        assert_eq!(sent.disappears_after, Some(30 * DAY));
        assert_eq!(opened.disappears_after, 30 * DAY);
    }

    #[test]
    fn an_edit_says_its_messages_lifetime_to_readers_and_what_is_left_of_it_to_the_server() {
        let mut r = timed();
        let (channel, now) = (r.channel, r.e.now_ms() / 1_000);
        // The server's clock is an hour ahead of this device's.
        r.e.hear_server_clock(now + 3_600, now);
        let of = |lasting| Sending {
            lasting,
            ..Sending::new(edit("better"))
        };
        let since = now + 3_600 - 80_000;
        let after = 30 * DAY;
        r.e.send(channel, of(Some(Lasting { after, since })), now * 1_000);
        let (sent, opened) = r.send_queued(9).unwrap();
        assert_eq!(sent.disappears_after, Some(after - 80_000 + 300));
        assert_eq!(opened.disappears_after, after);
        r.accept(1, now + 3_600);
        // One of a message that stays, though the timer is on.
        r.e.send(channel, of(None), now * 1_000);
        let (sent, opened) = r.send_queued(9).unwrap();
        assert_eq!(
            (sent.disappears_after, opened.disappears_after),
            (Some(0), 0)
        );
    }

    #[test]
    fn an_edit_of_a_message_gone_by_now_is_not_sent() {
        let mut r = timed();
        let (channel, now) = (r.channel, r.e.now_ms() / 1_000);
        r.e.hear_server_clock(now, now);
        let sending = Sending {
            lasting: Some(Lasting {
                after: DAY,
                since: now - u64::from(DAY) + 60,
            }),
            ..Sending::new(edit("late"))
        };
        r.e.send(channel, sending, now * 1_000);
        r.e.take();
        r.e.set_time((now + 60) * 1_000);
        // Its group is formed only now.
        assert!(r.send_queued(9).is_none());
        assert!(r.e.edits_queued().is_empty());
        assert!(r.e.queued_since().iter().any(|q| q.done));
    }

    #[test]
    fn a_sent_text_is_forgotten_once_it_is_due() {
        let mut r = timed();
        let (channel, now) = (r.channel, r.e.now_ms() / 1_000);
        r.e.hear_server_clock(now, now);
        for (id, seconds) in [(1, DAY), (2, 0)] {
            let sending = Sending {
                lasting: Some(Lasting::text(seconds)),
                ..Sending::new(text("words"))
            };
            r.e.send(channel, sending, now * 1_000);
            r.send_queued(9).unwrap();
            r.accept(id, now);
        }
        let left = |e: &Engine| e.sent().iter().map(|t| t.id).collect::<Vec<_>>();
        let due = now + u64::from(DAY);
        r.e.tick((due - 1) * 1_000);
        assert_eq!(left(&r.e), [1, 2]);
        let mut kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        // Started again, it first hears what time its server has.
        kept.tick(due * 1_000);
        assert_eq!(left(&kept), [1, 2]);
        kept.server_clock_mut().heard(due, due);
        for e in [&mut r.e, &mut kept] {
            e.tick(due * 1_000);
            assert_eq!(left(e), [2]);
        }
    }
}
