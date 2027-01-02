//! The outbox: what this device has yet to send, sealed sending and slow
//! mode.
//!
//! Sealed sending keeps the wallet of anonymous tokens, when it is filled and
//! which texts go sealed ([`sealed`]), and compares the number that ends
//! tokens with what other members were told ([`ended`]); slow mode counts what this device saw sent and
//! what the server holds it back for; and verification pacing says when the
//! wait level lets this member write.
//!
//! The queues of what waits to be sent ([`queues`]), with what the app is to
//! keep of them, the token wallet and what is in flight, and the slow-mode records are private here. The engine reaches them
//! through the outbox's methods. The outbox logic reads what is lent it
//! ([`Around`]), asks and tells through [`crate::out::Out`], and leaves what
//! other modules are to do to the engine (`engine/outbox.rs`). What is said and
//! given up where a queued text won't go as it is stands in `handed_back`.

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

use moose_core::community::{
    Community, Id, MAX_SLOWMODE_SECONDS, VERIFICATION_WAIT_SECONDS, Verification,
};
use moose_core::secrets::Secrets;
use moose_core::wait;
use moose_proto::v1 as pb;

use crate::layout::Seen;
use crate::out::Clock;
use crate::session::Session;
use crate::{Outgoing, Queued};

mod allowance;
pub(crate) mod ended;
mod handed_back;
pub(crate) mod passes;
pub(crate) mod publishing;
pub(crate) mod queues;
pub(crate) mod sealed;
pub(crate) mod wallet;

/// What the outbox may see of the engine. Whether the log differs from the
/// server's, and whether this member appears offline, are arguments of what
/// asks.
pub(crate) struct Around<'a> {
    /// The account's.
    pub(crate) secrets: &'a Secrets,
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
/// sending, and slow mode.
#[derive(Default)]
pub(crate) struct Outbox {
    /// Texts and keyring messages waiting to be sealed and sent, oldest
    /// first, by channel.
    queues: BTreeMap<Id, VecDeque<Outgoing>>,
    /// The texts queued, and those done with, since
    /// [`crate::Engine::take_queued`].
    queued: Vec<pb::QueuedSince>,
    /// The handle of the newest file asked to be uploaded.
    uploads: u64,
    /// Sealed sending: tokens and requests posted with no session.
    sealing: wallet::Sealing,
    /// The passes this device reads with.
    passes: passes::Passes,
    /// Release sets and their files.
    publishing: publishing::Publishing,
    /// When this identity's last text in each channel was stored, Unix
    /// seconds, by what this device saw.
    last_sent: BTreeMap<Id, u64>,
    /// Where the server's slow mode holds this identity back for longer than
    /// the log here says: since when and until when, by the server's clock, and
    /// as of which entry. The next one may say it too.
    held: BTreeMap<Id, (Range<u64>, u64)>,
    /// Texts over the member's allowance ([`allowance`]): the refused one's
    /// send id by channel, and until when it waits, ms.
    over_limit: BTreeMap<Id, ([u8; 16], u64)>,
    /// The account secrets that messages of this member's were sent with, by
    /// ref, as this device was told ([`crate::Engine::sent_with`]).
    sent_with: BTreeMap<[u8; 16], u64>,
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
    /// sending goes on. The files that wait keep their handles, so these
    /// count on too.
    pub(crate) fn goes_on_as(&mut self, before: &mut Self) {
        self.sent_with = std::mem::take(&mut before.sent_with);
        self.sealing = std::mem::take(&mut before.sealing);
        self.passes = std::mem::take(&mut before.passes);
        self.publishing = std::mem::take(&mut before.publishing);
        self.uploads = self.uploads.max(before.uploads);
    }

    /// Gives way to `saved`, restored from the state. Of a channel `saved` has
    /// no queue for, what waits here goes on, as does what the app is yet to
    /// keep; the handles count on.
    pub(crate) fn give_way_to(&mut self, mut saved: Self) {
        for (channel, queue) in std::mem::take(&mut self.queues) {
            saved.queues.entry(channel).or_insert(queue);
        }
        saved.queued.append(&mut self.queued);
        saved.uploads = self.uploads;
        saved.sent_with = std::mem::take(&mut self.sent_with);
        *self = saved;
    }

    /// The message with ref `reference` was sent with the account secret
    /// `number`.
    pub(crate) fn note_sent_with(&mut self, reference: [u8; 16], number: u64) {
        if number > 0 {
            self.sent_with.insert(reference, number);
        }
    }

    /// Those secrets for the messages `named`, by id, where they are known.
    pub(crate) fn sent_with(&self, named: &[(u64, [u8; 16])]) -> BTreeMap<u64, u64> {
        named
            .iter()
            .filter_map(|(id, reference)| Some((*id, *self.sent_with.get(reference)?)))
            .collect()
    }

    /// This device got the tokens of the hour of `now` already.
    #[cfg(test)]
    pub(crate) fn fetched_in(&mut self, now: u64) {
        self.sealing.fetched_in = moose_core::tokens::period(now);
    }

    /// What slow mode may still count at `now`, by the server's clock.
    pub(crate) fn save(&self, state: &mut pb::ClientState, now: u64) {
        state.last_sent = self
            .last_sent
            .iter()
            .filter(|&(_, at)| at.saturating_add(MAX_SLOWMODE_SECONDS.into()) > now)
            .map(|(&channel, &at)| pb::LastSent { channel, at })
            .collect();
        state.tokens_hour = self.sealing.fetched_in;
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
            sealing: wallet::Sealing {
                fetched_in: state.tokens_hour,
                ..Default::default()
            },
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
    use moose_core::community::{ChannelKind, benchmark_log};
    use moose_e2ee::encryption::{GroupMode, ReaderTracker};

    use super::sealed::{DeletionPlan, Pay, Paying, TextPlan};
    use super::*;
    use crate::history::Replay;
    use crate::layout::Layout;
    use crate::names::names_keys::Read;
    use crate::out::Out;
    use crate::{Intent, Pending};

    /// In slow mode only what deletes goes sealed, and no deletion goes
    /// signed in unless the person agreed.
    #[test]
    fn a_slow_mode_channel_takes_texts_signed_in_and_deletions_sealed() {
        let built = benchmark_log(3, 10).unwrap();
        let mut community = built.state.clone();
        let (&channel, _) = (community.channels.iter())
            .find(|(_, c)| c.kind == ChannelKind::Text)
            .expect("a text channel");
        community
            .channels
            .get_mut(&channel)
            .unwrap()
            .slowmode_seconds = 0;
        let mut replay = Replay {
            log: built.log.clone(),
            community: Some(community),
            tracker: ReaderTracker::with_history(),
            log_moved: false,
        };
        let layout = Layout::new(GroupMode::PerChannel);
        let session = Session::new("chat.example", Intent::SignIn);
        let me = built.newcomer.id();
        let device = built.newcomer.device.public();
        let secrets = &built.newcomer.secrets;
        let mut out = Out::default();
        let now = 1_800_000_000;
        (out.clock.now, out.clock.now_ms) = (now, now * 1000);
        fn around<'a>(
            session: &'a Session,
            layout: &'a Layout,
            replay: &'a Replay,
            (me, device): (moose_core::keys::PublicKey, moose_core::keys::PublicKey),
            secrets: &'a Secrets,
            clock: Clock,
        ) -> Around<'a> {
            let seen = Seen {
                layout,
                replay,
                me,
                device,
                now: clock.now,
            };
            Around {
                secrets,
                session,
                seen,
                clock,
            }
        }
        let mut outbox = Outbox::default();
        outbox.set_sealed_sending(true);

        let text = Paying {
            count: 1,
            ..Default::default()
        };

        // With no slow mode a text waits for the tokens it then fetches.
        let lent = around(&session, &layout, &replay, (me, device), secrets, out.clock);
        let plan = outbox.text_plan(&lent, &mut out, channel, &text);
        assert_eq!(plan, TextPlan::Wait);
        let fetches = |out: &Out| {
            let asked = out.requests.pending_requests();
            asked.filter(|p| matches!(p, Pending::Tokens)).count()
        };
        assert_eq!(fetches(&out), 1);

        let community = replay.community.as_mut().unwrap();
        community
            .channels
            .get_mut(&channel)
            .unwrap()
            .slowmode_seconds = 60;
        let lent = around(&session, &layout, &replay, (me, device), secrets, out.clock);
        let plan = outbox.text_plan(&lent, &mut out, channel, &text);
        assert_eq!(plan, TextPlan::Signed);
        let mut deletion = |mut pay, named| {
            let plan = outbox.deletion_plan(&lent, &mut out, channel, &mut pay, named);
            (plan, pay)
        };
        assert!(matches!(
            deletion(Pay::Control, false),
            (DeletionPlan::Wait, Pay::Control)
        ));
        assert!(matches!(
            deletion(Pay::Send, false),
            (DeletionPlan::Ask(None), Pay::Signed)
        ));
        assert!(matches!(
            deletion(Pay::Send, true),
            (DeletionPlan::Signed, Pay::Signed)
        ));
        assert_eq!(fetches(&out), 1, "one fetch at a time");
    }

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
