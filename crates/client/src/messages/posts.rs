//! Webhook posts this device relays: when more are asked for. Which of those
//! given are this member's to send, and queueing them, is the engine's, as it
//! asks other modules.

use moose_proto::v1::{self as pb, client_frame::Request};

use super::Around;
use crate::out::Out;
use crate::{POST_MS, POSTS_AT_ONCE, Pending, WEBHOOK_POSTS_PAGE};

/// The asking for webhook posts.
#[derive(Default)]
pub(crate) struct Posts {
    /// Webhook posts are being asked for; another ask waits for the answer.
    asking: bool,
    /// To be asked for once the log is read, which says what this member may
    /// relay.
    wait_for_log: bool,
    /// Until when the posts relayed so far last ([`POST_MS`] each), and when
    /// the next are asked for where that is too far off.
    until: u64,
    at: Option<u64>,
    again: bool,
    /// The last answer was a full page: more are asked for once its posts
    /// are sent.
    more: bool,
}

impl Posts {
    /// Asks for webhook posts this device may relay.
    pub(crate) fn ask(&mut self, around: &Around<'_>, out: &mut Out) {
        // Where nothing can be asked now, what changes that asks.
        self.at = None;
        let session = around.session;
        if !session.relays_posts()
            || !session.member()
            || !session.signed_in()
            || (around.seen.replay.community.as_ref()).is_none_or(|c| c.is_conversation())
            || session.is_reading()
        {
            return;
        }
        if self.asking {
            self.again = true;
            return;
        }
        let now_ms = around.clock.now_ms;
        if self.until > now_ms + 2 * POSTS_AT_ONCE * POST_MS {
            // The clock was set back.
            self.until = now_ms;
        }
        let at = self.until.saturating_sub(POSTS_AT_ONCE * POST_MS);
        self.at = (at > now_ms).then_some(at);
        if self.at.is_some() {
            return;
        }
        self.asking = true;
        out.ask(
            Pending::WebhookPosts,
            Request::GetWebhookPosts(pb::GetWebhookPosts {}),
        );
    }

    /// The server gave `posts` of them: answers how many of those are looked
    /// at, and counts them against the rate.
    #[must_use]
    pub(crate) fn came(&mut self, posts: usize, now_ms: u64) -> usize {
        self.asking = false;
        self.more = posts >= WEBHOOK_POSTS_PAGE;
        let given = posts.min(WEBHOOK_POSTS_PAGE);
        self.until = self.until.max(now_ms) + given as u64 * POST_MS;
        given
    }

    /// Asks again where that was wanted while an ask was under way.
    pub(crate) fn ask_again(&mut self, around: &Around<'_>, out: &mut Out) {
        if std::mem::take(&mut self.again) {
            self.ask(around, out);
        }
    }

    /// A relayed post was sent or given up: once none is `left` queued after
    /// a full page, the next page is asked for.
    pub(crate) fn relayed_one(&mut self, left: bool, around: &Around<'_>, out: &mut Out) {
        if self.more && !left {
            self.more = false;
            self.ask(around, out);
        }
    }

    /// The server refused the ask: it is asked at the next post's notice or
    /// sign-in.
    pub(crate) fn refused(&mut self) {
        self.asking = false;
    }

    /// A new connection signed in: what was asked on the one before never
    /// comes, and the posts wait for the log.
    pub(crate) fn signed_in(&mut self) {
        self.asking = false;
        self.wait_for_log = true;
    }

    /// Has them asked for once the log is read.
    pub(crate) fn wait_for_log(&mut self) {
        self.wait_for_log = true;
    }

    /// Whether the posts waited for the log, which is read now.
    #[must_use]
    pub(crate) fn take_wait_for_log(&mut self) -> bool {
        std::mem::take(&mut self.wait_for_log)
    }

    /// When the next are to be asked for (ms), where the rate put that off.
    pub(crate) fn due_at(&self) -> Option<u64> {
        self.at
    }

    #[cfg(test)]
    pub(crate) fn set_until(&mut self, until: u64) {
        self.until = until;
    }

    #[cfg(test)]
    pub(crate) fn set_asking(&mut self, asking: bool) {
        self.asking = asking;
    }
}

#[cfg(test)]
mod tests {
    use moose_core::community::benchmark_log;
    use moose_core::keys::SigningKey;
    use moose_e2ee::encryption::{GroupMode, ReaderTracker};

    use super::*;
    use crate::Intent;
    use crate::history::Replay;
    use crate::layout::{Layout, Seen};
    use crate::out::Clock;
    use crate::session::Session;

    /// No more than one ask is under way, and one wanted meanwhile follows;
    /// past the rate, the next waits.
    #[test]
    fn posts_are_asked_one_at_a_time_and_within_the_rate() {
        let built = benchmark_log(3, 10).unwrap();
        let replay = Replay {
            log: built.log.clone(),
            community: Some(built.state.clone()),
            tracker: ReaderTracker::with_history(),
            log_moved: false,
        };
        let layout = Layout::new(GroupMode::PerChannel);
        let mut session = Session::new("chat.example", Intent::SignIn);
        session.set_member(true);
        session.set_signed_in(true);
        let now_ms = 1_800_000_000_000;
        let around = Around {
            session: &session,
            seen: Seen {
                layout: &layout,
                replay: &replay,
                me: SigningKey::from_seed(&built.newcomer.to_seed()).public(),
                device: SigningKey::from_seed(&built.newcomer_device.to_seed()).public(),
                now: now_ms / 1000,
            },
            clock: Clock {
                now: now_ms / 1000,
                now_ms,
                set_back_ms: 0,
            },
        };
        let (mut posts, mut out) = (Posts::default(), Out::default());
        let asked = |out: &Out| out.requests.queued_requests().len();
        posts.ask(&around, &mut out);
        posts.ask(&around, &mut out);
        assert_eq!(asked(&out), 1);
        assert_eq!(posts.came(1, now_ms), 1);
        posts.ask_again(&around, &mut out);
        assert_eq!(asked(&out), 2);
        posts.ask_again(&around, &mut out);
        assert_eq!(asked(&out), 2);

        posts.set_asking(false);
        let past = now_ms + (POSTS_AT_ONCE + 2) * POST_MS;
        posts.set_until(past);
        posts.ask(&around, &mut out);
        assert_eq!(
            (asked(&out), posts.due_at()),
            (2, Some(now_ms + 2 * POST_MS))
        );
    }
}
