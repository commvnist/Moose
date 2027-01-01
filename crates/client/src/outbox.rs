//! The outbox: what this device has yet to send, sealed sending, slow mode
//! and token renewal.
//!
//! Sealed sending keeps the wallet of anonymous tokens, when it is filled and
//! which texts go sealed ([`sealed`]); token renewal writes the entry that
//! ends tokens ([`renewing`]); slow mode counts what this device saw sent and
//! what the server holds it back for; and verification pacing says when the
//! wait level lets this member write.
//!
//! The token wallet and what is in flight, the renewal it asked for, and the
//! slow-mode records are private here. The engine reaches them through its
//! own methods (`engine/outbox.rs`), and the outbox logic reads and changes
//! engine state through [`host::OutboxHost`] (which gives the inputs it reads
//! and the effects it asks for) and [`host::OutboxView`] where it only reads.

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

use moose_core::community::{
    Community, Id, MAX_SLOWMODE_SECONDS, VERIFICATION_WAIT_SECONDS, Verification,
};
use moose_core::wait;
use moose_proto::v1 as pb;

use crate::layout::Seen;
use crate::out::Clock;
use crate::session::Session;
use crate::{Outgoing, Queued};

pub(crate) mod host;
pub(crate) mod renewing;
mod replies;
pub(crate) mod sealed;

/// What the outbox may see of the engine. Whether the log differs from the
/// server's, and whether this member appears offline, are arguments of what
/// asks.
pub(crate) struct Around<'a> {
    pub(crate) session: &'a Session,
    pub(crate) seen: Seen<'a>,
    pub(crate) clock: Clock,
}

impl<'a> Around<'a> {
    fn community(&self) -> Option<&'a Community> {
        self.seen.replay.community.as_ref()
    }

    fn log_head(&self) -> u64 {
        self.community().map_or(0, |c| c.head_sequence)
    }

    /// The server's time, as far as it is known.
    fn server_now(&self) -> u64 {
        self.session.server_clock().at(self.clock.now)
    }
}

/// One engine's outbox: what waits to be sent in each channel, sealed
/// sending, token renewal, and slow mode.
#[derive(Default)]
pub(crate) struct Outbox {
    /// Texts and keyring messages waiting to be sealed and sent, oldest
    /// first, by channel.
    pub(crate) queues: BTreeMap<Id, VecDeque<Outgoing>>,
    /// Sealed sending: tokens and requests posted with no session.
    sealing: sealed::Sealing,
    /// The entry this app is to write that ends tokens ([`renewing`]).
    renewing: Option<renewing::Renewing>,
    /// When this identity's last text in each channel was stored, Unix
    /// seconds, by what this device saw.
    last_sent: BTreeMap<Id, u64>,
    /// Where the server's slow mode holds this identity back for longer than
    /// the log here says: since when and until when, by the server's clock, and
    /// as of which entry. The next one may say it too.
    held: BTreeMap<Id, (Range<u64>, u64)>,
}

impl Outbox {
    #[cfg(test)]
    pub(crate) fn queue(&self, channel: Id) -> &VecDeque<Outgoing> {
        static EMPTY: std::sync::LazyLock<VecDeque<Outgoing>> =
            std::sync::LazyLock::new(VecDeque::new);
        self.queues.get(&channel).unwrap_or(&EMPTY)
    }

    #[cfg(test)]
    pub(crate) fn queue_mut(&mut self, channel: Id) -> &mut VecDeque<Outgoing> {
        self.queues.entry(channel).or_default()
    }

    /// Built anew, it is used as `before` was: what the app set of sealed
    /// sending goes on.
    pub(crate) fn goes_on_as(&mut self, before: &mut Self) {
        self.sealing = std::mem::take(&mut before.sealing);
    }

    /// What slow mode may still count at `now`, by the server's clock.
    pub(crate) fn save(&self, state: &mut pb::ClientState, now: u64) {
        state.last_sent = self
            .last_sent
            .iter()
            .filter(|&(_, at)| at.saturating_add(MAX_SLOWMODE_SECONDS.into()) > now)
            .map(|(&channel, &at)| pb::LastSent { channel, at })
            .collect();
    }

    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        let last_sent = state.last_sent.iter().map(|l| (l.channel, l.at)).collect();
        let mut queues = BTreeMap::new();
        for g in &state.groups {
            if g.queued.is_empty() {
                continue;
            }
            let queue = g
                .queued
                .iter()
                .map(|q| {
                    let send_id = q
                        .send_id
                        .clone()
                        .try_into()
                        .unwrap_or_else(|_| moose_core::keys::random_bytes());
                    Outgoing::Text(Queued::restored(q.clone(), send_id))
                })
                .collect();
            queues.insert(g.channel, queue);
        }
        Self {
            queues,
            last_sent,
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn last_sent_in(&self, channel: Id) -> Option<u64> {
        self.last_sent.get(&channel).copied()
    }

    /// Whether `edit` edits a message whose deletion waits to be sent.
    pub(crate) fn deletion_waits(&self, channel: Id, edit: &Queued) -> bool {
        let Some(named) = edit.edits() else {
            return false;
        };
        self.queues.get(&channel).is_some_and(|q| {
            q.iter()
                .any(|o| matches!(o, Outgoing::Text(t) if t.deletes.first() == Some(&named)))
        })
    }

    /// Whether `text`, queued in `channel`, is an edit of a message deleted
    /// since.
    pub(crate) fn says_nothing(&self, channel: Id, text: &Queued) -> bool {
        text.content.kind.is_none() || self.deletion_waits(channel, text)
    }

    /// Why this member may not send a text in `channel` now under its slow
    /// mode, if they may not.
    pub(crate) fn slowmode_refusal(&self, around: &Around<'_>, channel: Id) -> Option<String> {
        let wait = self.slowmode_wait(around, channel, around.clock.now);
        (wait > 0).then(|| {
            format!(
                "Slow mode is on here. You can send again {}.",
                wait::after(wait)
            )
        })
    }

    /// Seconds this member must still wait to send text in `channel`
    /// under its slow mode at `now` (this device's clock, Unix seconds); 0
    /// when they may send. The engine's own time stands still while nothing is
    /// asked of it.
    pub(crate) fn slowmode_wait(&self, around: &Around<'_>, channel: Id, now: u64) -> u64 {
        let now = around.session.server_clock().at(now);
        let held = self.held.get(&channel);
        // Before it began, a clock was set back since: it says nothing more.
        let held = held.filter(|(at, as_of)| at.contains(&now) && *as_of == around.log_head());
        let held = held.map_or(0, |(at, _)| at.end - now);
        held.max(self.slowmode_here(around, channel, now))
    }

    /// The same by the log and what this device saw alone, `now` being the
    /// server's time.
    fn slowmode_here(&self, around: &Around<'_>, channel: Id, now: u64) -> u64 {
        let last = self.last_sent.get(&channel);
        around.community().zip(last).map_or(0, |(c, &last)| {
            c.slowmode_wait(&around.seen.me, channel, last, now)
        })
    }

    /// Notes that slow mode lets this member write in `channel` in `wait`
    /// seconds, as the server just said: another of their devices may have
    /// written there, or this one's clock be wrong.
    pub(crate) fn held_by_slow_mode(&mut self, around: &Around<'_>, channel: Id, wait: u64) {
        // It may count more than the log here says yet, but never more than a
        // channel can be set to.
        let wait = wait.min(MAX_SLOWMODE_SECONDS.into());
        let now = around.server_now();
        let interval = around
            .community()
            .and_then(|c| c.channels.get(&channel))
            .map_or(0, |c| u64::from(c.slowmode_seconds));
        if wait <= interval {
            self.sent_at(
                around,
                channel,
                now.saturating_add(wait) - interval.min(now),
            );
        }
        if self.slowmode_here(around, channel, now) < wait {
            let until = now.saturating_add(wait);
            let held = (now..until, around.log_head());
            self.held.insert(channel, held);
        }
    }

    /// Seconds until the wait verification level stops holding this
    /// member back; 0 when it doesn't hold them back.
    pub(crate) fn verification_wait(&self, around: &Around<'_>) -> u64 {
        let Some(c) = around.community() else {
            return 0;
        };
        let me = around.seen.me;
        if c.verification != Verification::Wait || !c.is_unverified(&me, around.clock.now) {
            return 0;
        }
        c.members.get(&me).map_or(0, |m| {
            m.joined_at
                .saturating_add(VERIFICATION_WAIT_SECONDS)
                .saturating_sub(around.clock.now)
        })
    }

    /// When (Unix ms) the wait level stops holding this member back, so
    /// the view is shown again then; None when it doesn't hold them back.
    pub(crate) fn verification_wakeup(&self, around: &Around<'_>) -> Option<u64> {
        let wait = self.verification_wait(around);
        (wait > 0).then(|| (around.clock.now + wait) * 1000)
    }

    /// Notes a text of this identity's stored at `server_time`. One noted for
    /// later than now, before a clock was set back, gives way to any other.
    pub(crate) fn sent_at(&mut self, around: &Around<'_>, channel: Id, server_time: u64) {
        let now = around.server_now();
        let last = self.last_sent.entry(channel).or_default();
        if *last > now {
            *last = 0;
        }
        *last = (*last).max(server_time);
    }
}

#[cfg(test)]
mod tests {
    use crate::names::names_keys::Read;

    #[test]
    fn a_wait_the_server_says_counts_whether_the_log_says_more_or_less() {
        let mut r = Read::joined();
        let ch = r.channel;
        let community = r.e.community_mut().as_mut().unwrap();
        community.channels.get_mut(&ch).unwrap().slowmode_seconds = 600;
        let now = r.e.now();

        // Less than a whole wait: the text it counts from was sent before.
        r.e.held_by_slow_mode(ch, 100);
        assert_eq!(r.e.slowmode_wait(ch, now), 100);
        assert_eq!(r.e.last_sent_in(ch), Some(now - 500));

        // More than the log says: held for as long, until the log moves on.
        r.e.held_by_slow_mode(ch, 900);
        assert_eq!(r.e.slowmode_wait(ch, now), 900);
        assert_eq!(r.e.last_sent_in(ch), Some(now - 500));
        let by = r.owner_key();
        r.write(&by, crate::names::names_keys::channel("more"), None);
        assert_eq!(r.e.slowmode_wait(ch, now), 100);
    }
}
