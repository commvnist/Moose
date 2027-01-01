//! Catching up with a log head another member gossiped.
//!
//! Every sealed message carries its sender's newest server-accepted log
//! entry. When that head is ahead of this device's log, the device fetches
//! the entries in between from the server; if the server stops short, it
//! asks the sender inside the channel's group, replays what the sender
//! supplies, and gives the server back each entry it lacked, vouched for
//! by this member. A server that then refuses a chain that replays, while
//! supplying nothing in its place, is hiding changes: sending stops, unless
//! the change it refused is one an honest server may refuse
//! ([`History::may_be_refused`]). A sender that can't supply a chain that
//! replays has its message marked.
//! An error that says nothing of the entries (the server failing) is
//! retried a few times, sending held meanwhile, and only then counts as a
//! refusal, so a server can't escape by failing instead of refusing.

use std::collections::{BTreeSet, VecDeque};

use moose_core::community::{Hash, Id, adds_bots, check_lengths, open_entry, sign_vouch};
use moose_core::gossip::{self, Heard, MemberChain, Need};
use moose_core::keys::PublicKey;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, ErrorCode, Signed, client_frame::Request};

use crate::out::Out;
use crate::{Event, Notice, Pending};

use super::{Around, History, Left};

/// How long the sender has to answer a request for entries (ms). A sender
/// that is online answers within a round trip; one that went offline
/// leaves its message marked.
pub(crate) const MEMBER_ANSWER_WAIT_MS: u64 = 10_000;
/// Heads heard while a catch-up runs, kept to check after it; past this
/// the oldest are dropped (the newest head covers them).
const MAX_HEARD: usize = 64;
/// How far ahead (seconds) an entry a sender supplies may be dated; the
/// server refuses entries further ahead, so a member could otherwise make
/// every receiver take an honest refusal for hiding. It is judged against
/// the later of the server's time for the message that carried the head
/// and this device's clock: the server alone can't backdate its way out
/// of being caught, and only a device whose clock runs over 5 minutes fast
/// can mistake such a refusal for hiding.
const MAX_AHEAD_SECONDS: u64 = 300;
/// How many entries past the server's head a sender's chain is followed.
/// Past this a sender's message is marked rather than its chain asked for
/// and replayed: the server's own log is seldom more than a few entries
/// behind a member's, and a longer chain is one a member signed to make
/// every receiver replay and give back.
pub const MAX_MEMBER_ENTRIES: u64 = 500;
/// Requests for entries answered per connection; past this, requests are
/// left unanswered (each answer is a stored message of up to 40 KiB).
const MAX_ANSWERS: usize = 256;
/// How long the server may take to order each entry given back to it (ms),
/// also while it asks to slow down: past this the catch-up ends as when the
/// sender supplies nothing, and what later messages name is looked at. A
/// server put back to a backup says so for up to a minute, until those who
/// may know of another entry in its place have come back.
const GIVEN_BACK_WAIT_MS: u64 = 90_000;
/// Server failures retried before one counts as a refusal, and the first
/// wait before a retry (ms), tripled for each (1 s, 3 s, 9 s).
pub(crate) const MAX_TRIES: u32 = 3;
pub(crate) const RETRY_MS: u64 = 1_000;

/// A gossiped head and the message that carried it.
#[derive(Clone, Debug)]
pub(crate) struct HeardHead {
    channel: Id,
    message: u64,
    device: PublicKey,
    entry: Signed,
    sequence: u64,
    hash: Hash,
    /// When the server stored the message that carried it (seconds).
    server_time: u64,
    /// Earlier messages from the same device whose heads this one
    /// replaced while waiting: marked with it if it isn't reached.
    earlier: Vec<(Id, u64)>,
}

/// The catch-up under way, toward one heard head.
#[derive(Debug)]
pub(crate) struct CatchingUp {
    head: HeardHead,
    stage: Stage,
    /// The sender's chain as replayed so far, once it is asked for.
    from_member: Option<MemberChain>,
    /// Where the last request to the sender started: it is asked again
    /// only from further on.
    asked_after: Option<u64>,
    /// The entries the server lacked, to give back to it, in order.
    resubmit: VecDeque<Signed>,
    /// The sequence of the entry the server refused, while checking.
    refused_at: Option<u64>,
    /// Server failures so far.
    failures: u32,
    /// Messages whose gossip named this head, marked if it isn't reached.
    messages: Vec<(Id, u64)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    /// Fetching from the server.
    Server,
    /// Waiting for the sender's entries until this time (ms).
    Member { until_ms: u64 },
    /// Giving the server the entries it lacked: `entry` now, whose answer is
    /// waited for until `until_ms`.
    Resubmitting { until_ms: u64, entry: Signed },
    /// The server refused one: fetching again to see whether it now
    /// supplies another entry in its place.
    Verifying,
    /// The server failed; this is tried again at `until_ms`.
    Retrying { until_ms: u64, retry: Retry },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Retry {
    /// Give this entry back again.
    Relay(Signed),
    /// Fetch again, while checking a refusal.
    Fetch,
}

/// Catch-up state of one connection.
#[derive(Debug, Default)]
pub(crate) struct Gossip {
    current: Option<CatchingUp>,
    waiting: VecDeque<HeardHead>,
    /// The server refused a chain that replays: nothing more is sent on
    /// this connection.
    pub(super) hiding: bool,
    /// Requests for entries answered on this connection.
    answers: usize,
    /// Devices that didn't answer a request on this connection: their
    /// later heads are not waited on.
    silent: BTreeSet<PublicKey>,
}

impl History {
    /// The message `at`, a channel and its number there, from another device
    /// opened, gossiping `entry` as its sender's head.
    pub(crate) fn heard(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        at: (Id, u64),
        device: PublicKey,
        entry: Signed,
        server_time: u64,
    ) -> Left {
        let (channel, message) = at;
        if device == around.device {
            return Left::Nothing;
        }
        let Ok(h) = Heard::gossiped(&entry) else {
            return Left::Nothing;
        };
        let head = HeardHead {
            channel,
            message,
            device,
            sequence: h.sequence,
            hash: h.hash,
            entry,
            server_time,
            earlier: Vec::new(),
        };
        if let Some(current) = &mut self.gossip.current {
            if (current.head.sequence, current.head.hash) == (head.sequence, head.hash) {
                current.messages.push((channel, message));
                return Left::Nothing;
            }
            // One waiting head per device, its newest, so no member's
            // heads crowd out another's.
            let mut head = head;
            self.gossip.waiting.retain_mut(|w| {
                if w.device != device {
                    return true;
                }
                head.earlier.append(&mut w.earlier);
                head.earlier.push((w.channel, w.message));
                false
            });
            if self.gossip.waiting.len() == MAX_HEARD {
                self.gossip.waiting.pop_front();
            }
            self.gossip.waiting.push_back(head);
            return Left::Nothing;
        }
        self.start_catch_up(around, out, head)
    }

    fn start_catch_up(&mut self, around: &Around<'_>, out: &mut Out, mut head: HeardHead) -> Left {
        let need = {
            let (Some(community), true) = (around.community(), around.session.member()) else {
                return Left::Nothing;
            };
            gossip::need(
                community,
                &around.replay.log,
                &Heard {
                    sequence: head.sequence,
                    hash: head.hash,
                    entry: Some(&head.entry),
                },
            )
        };
        match need {
            Need::Nothing => self.ended(),
            Need::Conflict { equivocator } => {
                self.equivocated(out, equivocator);
                self.ended()
            }
            Need::Entries { .. } => {
                let mut messages = std::mem::take(&mut head.earlier);
                messages.push((head.channel, head.message));
                self.gossip.current = Some(CatchingUp {
                    head,
                    stage: Stage::Server,
                    from_member: None,
                    asked_after: None,
                    resubmit: VecDeque::new(),
                    refused_at: None,
                    failures: 0,
                    messages,
                });
                self.fetch(around.community(), out);
                Left::Nothing
            }
        }
    }

    /// The catch-up under way is over.
    fn ended(&mut self) -> Left {
        self.gossip.current = None;
        Left::Ended
    }

    /// Looks at the next head heard, once what was held has gone
    /// ([`Left::Ended`]).
    pub(crate) fn next_heard(&mut self, around: &Around<'_>, out: &mut Out) -> Left {
        match self.gossip.waiting.pop_front() {
            Some(head) => self.start_catch_up(around, out, head),
            None => Left::Nothing,
        }
    }

    /// Whether no message names a head this device's log doesn't have yet.
    pub(crate) fn heads_settled(&self) -> bool {
        let g = &self.gossip;
        g.current.is_none() && g.waiting.is_empty() && !g.hiding
    }

    /// Whether sending waits: a refusal of changes other members hold is
    /// being checked, or the server failed and is being tried again.
    /// Queued texts go once it settles.
    pub(crate) fn sending_held(&self) -> bool {
        self.gossip
            .current
            .as_ref()
            .is_some_and(|c| matches!(c.stage, Stage::Verifying | Stage::Retrying { .. }))
    }

    /// The server refuses entries that replay and supplies nothing in
    /// their place.
    pub(crate) fn hiding_found(&mut self, out: &mut Out) -> Left {
        self.gossip.hiding = true;
        out.tell(Event::Notice(Notice::HidingChanges));
        self.gossip.current = None;
        self.gossip.waiting.clear();
        Left::Stop
    }

    fn equivocated(&mut self, out: &mut Out, equivocator: Option<PublicKey>) {
        if let Some(identity) = equivocator {
            out.tell(Event::Notice(Notice::Equivocated { identity }));
        }
    }

    /// An entry came by itself, or this device's own was taken: it may be the
    /// one the sender is waited for, or stand in its place. While the server
    /// is asked, only its answer tells what it lacks.
    pub(crate) fn appended_for_catch_up(&mut self, around: &Around<'_>, out: &mut Out) -> Left {
        let current = self.gossip.current.as_ref();
        if current.is_some_and(|c| matches!(c.stage, Stage::Member { .. })) {
            return self.fetched_for_catch_up(around, out);
        }
        Left::Nothing
    }

    /// The log reaches the server's head: what the server supplied settles
    /// the catch-up, also while the sender is waited for, or the sender is
    /// asked for the rest.
    pub(crate) fn fetched_for_catch_up(&mut self, around: &Around<'_>, out: &mut Out) -> Left {
        let Some(current) = &self.gossip.current else {
            return Left::Nothing;
        };
        if !matches!(
            current.stage,
            Stage::Server | Stage::Verifying | Stage::Member { .. }
        ) {
            return Left::Nothing;
        }
        let stage = current.stage.clone();
        let (community_head, need) = {
            let Some(community) = around.community() else {
                return Left::Nothing;
            };
            let need = gossip::need(
                community,
                &around.replay.log,
                &Heard {
                    sequence: current.head.sequence,
                    hash: current.head.hash,
                    entry: Some(&current.head.entry),
                },
            );
            (community.head_sequence, need)
        };
        let device = current.head.device;
        let refused_at = current.refused_at;
        match need {
            // Reached, or the server supplied its own entry there.
            Need::Nothing => self.ended(),
            Need::Conflict { equivocator } => {
                self.equivocated(out, equivocator);
                self.ended()
            }
            Need::Entries { .. } if matches!(&stage, Stage::Member { .. }) => Left::Nothing,
            Need::Entries { after, through }
                if stage == Stage::Server
                    && (self.gossip.silent.contains(&device)
                        || through.saturating_sub(after) > MAX_MEMBER_ENTRIES) =>
            {
                self.unreached(out)
            }
            Need::Entries { after, through } if stage == Stage::Server => {
                self.ask_member(around, after, through)
            }
            // The server now holds an entry where it refused the sender's:
            // it took another change there first, so the sender's chain
            // isn't the community's.
            Need::Entries { .. } if refused_at.is_some_and(|at| community_head >= at) => {
                self.unreached(out)
            }
            Need::Entries { .. } => self.hiding_found(out),
        }
    }

    /// The server answered a fetch with an error. Before the sender is
    /// asked, that is the server supplying nothing, so the sender is asked;
    /// while checking a refusal, it is a server failure, tried again and in
    /// the end taken for hiding.
    pub(crate) fn entries_failed_for_catch_up(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
    ) -> Left {
        match self.gossip.current.as_ref().map(|c| c.stage.clone()) {
            Some(Stage::Server) => self.fetched_for_catch_up(around, out),
            Some(Stage::Verifying) => self.server_failed(around, out, Retry::Fetch),
            _ => Left::Nothing,
        }
    }

    /// Whether a message named entries this device looks for.
    pub(crate) fn catches_up(&self) -> bool {
        self.gossip.current.is_some()
    }

    fn ask_member(&mut self, around: &Around<'_>, after: u64, through: u64) -> Left {
        let until_ms = around.clock.now_ms + MEMBER_ANSWER_WAIT_MS;
        let Some(current) = &mut self.gossip.current else {
            return Left::Nothing;
        };
        current.stage = Stage::Member { until_ms };
        current.asked_after = Some(after);
        let channel = current.head.channel;
        let device = current.head.device.to_vec();
        Left::Ask {
            channel,
            content: Box::new(pb::Content {
                kind: Some(pb::content::Kind::EntriesRequest(pb::EntriesRequest {
                    after,
                    through,
                    device,
                })),
            }),
        }
    }

    /// Another member asks this device for entries its message gossiped.
    pub(crate) fn entries_requested(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        requester: PublicKey,
        r: &pb::EntriesRequest,
    ) -> Left {
        let device = around.device;
        if r.device != device.to_vec() || requester == device || self.gossip.answers >= MAX_ANSWERS
        {
            return Left::Nothing;
        }
        let entries = gossip::answer(&around.replay.log, r.after, r.through);
        if entries.is_empty() {
            return Left::Nothing;
        }
        self.gossip.answers += 1;
        Left::Ask {
            channel,
            content: Box::new(pb::Content {
                kind: Some(pb::content::Kind::EntriesDelivery(pb::EntriesDelivery {
                    entries,
                })),
            }),
        }
    }

    /// The sender's entries arrived: replay them toward the heard head.
    pub(crate) fn entries_delivered(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        device: PublicKey,
        d: pb::EntriesDelivery,
    ) -> Left {
        let (Some(current), Some(community)) = (&mut self.gossip.current, around.community())
        else {
            return Left::Nothing;
        };
        if !matches!(current.stage, Stage::Member { .. }) || device != current.head.device {
            return Left::Nothing;
        }
        let got_any = !d.entries.is_empty();
        let heard = Heard {
            sequence: current.head.sequence,
            hash: current.head.hash,
            entry: Some(&current.head.entry),
        };
        // Each answer replays only its own entries, on top of the ones
        // before it.
        let chain = current
            .from_member
            .get_or_insert_with(|| MemberChain::new(community));
        chain.extend(&heard, &d.entries);
        if chain.reaches(&heard) {
            let now = current.head.server_time.max(around.clock.now);
            if chain.entries().iter().any(|e| ahead(e, now)) {
                // Dated past what the server takes: this sender's chain
                // can't be the community's.
                return self.unreached(out);
            }
            current.resubmit = chain.entries().iter().cloned().collect();
            return self.resubmit_next(around, out);
        }
        // An answer holds at most 40 KiB of entries: ask again from where
        // the chain the sender supplied ends, only if the answer moved it
        // on.
        let reached = chain.head_sequence();
        let through = current.head.sequence;
        if got_any && reached < through && Some(reached) > current.asked_after {
            self.ask_member(around, reached, through)
        } else {
            self.unreached(out)
        }
    }

    /// Gives the server the next entry it lacked, vouched for by this
    /// member; each accepted one joins the log as any entry does.
    pub(crate) fn resubmit_next(&mut self, around: &Around<'_>, out: &mut Out) -> Left {
        let Some(current) = &mut self.gossip.current else {
            return Left::Nothing;
        };
        let Some(entry) = current.resubmit.pop_front() else {
            return self.ended();
        };
        let Some(community) = around.community() else {
            return Left::Nothing;
        };
        let Some(h) = Heard::gossiped(&entry).ok() else {
            return self.unreached(out);
        };
        let until_ms = around.clock.now_ms + GIVEN_BACK_WAIT_MS;
        let vouch = sign_vouch(
            around.identity,
            community,
            h.sequence,
            h.hash,
            around.clock.now,
        );
        current.stage = Stage::Resubmitting {
            until_ms,
            entry: entry.clone(),
        };
        out.ask(
            Pending::Relay(entry.clone()),
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                claim_token: String::new(),
                relay: Some(pb::Relay {
                    replaced: vec![],
                    attester: around.me.to_vec(),
                    attestation: Some(vouch),
                }),
                key_packages: None,
            }),
        );
        Left::Nothing
    }

    /// Whether the catch-up under way waits for the server's answer to
    /// `entry`, given back to it.
    pub(crate) fn gives_back(&self, entry: &Signed) -> bool {
        self.gossip.current.as_ref().is_some_and(
            |c| matches!(&c.stage, Stage::Resubmitting { entry: asked, .. } if asked == entry),
        )
    }

    /// Whether an honest server may refuse `entry`, given back on top of
    /// this log, though it replays: refusing one hides nothing, so the
    /// catch-up ends there. Its reasons aren't in the log, and any member
    /// may name such an entry:
    ///
    /// - whether it moves conversations and communities, where to and how
    ///   often, and whether it takes bots, are its own settings and records;
    /// - this member's vouch counts for nothing where the entry gives them
    ///   another key, which no member has yet;
    /// - it holds this member's own entries to the lengths of new ones;
    /// - once the log names another hub, it takes nothing more.
    ///
    /// A removal by another member, this member's own too, is never among
    /// them at the hub: a server that refuses that is caught.
    fn may_be_refused(&self, around: &Around<'_>, entry: &Signed) -> bool {
        let Ok((opened, author)) = open_entry(entry) else {
            return false;
        };
        let me = around.me;
        let too_long = author == me && check_lengths(&opened, entry.body.len()).is_err();
        let ends_vouch = match &opened.change {
            Some(Change::RotateIdentity(change)) => {
                moose_core::community::key_replaced(change) == Some(me)
            }
            _ => false,
        };
        around.moved_away()
            || adds_bots(&opened)
            || matches!(opened.change, Some(Change::HubMove(_)))
            || too_long
            || ends_vouch
    }

    /// Whether `request` gives back an entry whose refusal is final here
    /// also where the server says to try later: it says so for apps that
    /// take any other answer for hiding changes.
    pub(crate) fn refusal_stands(&self, around: &Around<'_>, request: &Request) -> bool {
        matches!(request, Request::SubmitEntry(s)
            if s.relay.is_some() && s.entry.as_ref().is_some_and(|e| self.may_be_refused(around, e)))
    }

    /// The server refused an entry it lacked: fetch again, and stop
    /// sending if it still supplies nothing in that entry's place. An
    /// error that says nothing of the entry (the server failing) is tried
    /// again.
    pub(crate) fn relay_refused(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        entry: &Signed,
        code: ErrorCode,
    ) -> Left {
        // Answered after the wait for it ended.
        if !self.gives_back(entry) {
            return Left::Nothing;
        }
        // Another entry in its place is fetched, and a failure tried again,
        // as for any.
        if !matches!(code, ErrorCode::StaleHead | ErrorCode::Internal)
            && self.may_be_refused(around, entry)
        {
            return self.unreached(out);
        }
        let refusal = matches!(
            code,
            ErrorCode::EntryRefused
                | ErrorCode::NotPermitted
                | ErrorCode::StaleHead
                | ErrorCode::Clock
                | ErrorCode::BadSignature
                | ErrorCode::Malformed
                | ErrorCode::TooLarge
        );
        if !refusal {
            return self.server_failed(around, out, Retry::Relay(entry.clone()));
        }
        self.check_refusal(around, out, entry)
    }

    fn check_refusal(&mut self, around: &Around<'_>, out: &mut Out, entry: &Signed) -> Left {
        let Some(current) = &mut self.gossip.current else {
            return Left::Nothing;
        };
        current.stage = Stage::Verifying;
        current.refused_at = Heard::gossiped(entry).ok().map(|h| h.sequence);
        current.resubmit.clear();
        self.fetch(around.community(), out);
        Left::Nothing
    }

    /// The server failed: try again after a wait, holding sending; past
    /// [`MAX_TRIES`] the failure counts as a refusal.
    fn server_failed(&mut self, around: &Around<'_>, out: &mut Out, retry: Retry) -> Left {
        let now_ms = around.clock.now_ms;
        let Some(current) = &mut self.gossip.current else {
            return Left::Nothing;
        };
        current.failures += 1;
        if current.failures > MAX_TRIES {
            return match retry {
                Retry::Relay(entry) => self.check_refusal(around, out, &entry),
                // Still nothing in the refused entry's place.
                Retry::Fetch => self.hiding_found(out),
            };
        }
        let until_ms = now_ms + RETRY_MS * 3_u64.pow(current.failures - 1);
        current.stage = Stage::Retrying { until_ms, retry };
        Left::Nothing
    }

    /// No one supplied a chain that replays to the heard head: the
    /// messages that named it are marked.
    fn unreached(&mut self, out: &mut Out) -> Left {
        if let Some(current) = self.gossip.current.take() {
            for (channel, id) in current.messages {
                out.tell(Event::Notice(Notice::InvalidState { channel, id }));
            }
        }
        self.ended()
    }

    /// When the answer awaited is due, or the server is tried again (ms).
    pub(crate) fn catch_up_wakeup(&self) -> Option<u64> {
        match self.gossip.current.as_ref()?.stage {
            Stage::Member { until_ms }
            | Stage::Resubmitting { until_ms, .. }
            | Stage::Retrying { until_ms, .. } => Some(until_ms),
            Stage::Server | Stage::Verifying => None,
        }
    }

    pub(crate) fn catch_up_tick(&mut self, around: &Around<'_>, out: &mut Out) -> Left {
        let now_ms = around.clock.now_ms;
        if !self
            .catch_up_wakeup()
            .is_some_and(|until_ms| now_ms >= until_ms)
        {
            return Left::Nothing;
        }
        let Some(current) = &mut self.gossip.current else {
            return Left::Nothing;
        };
        match std::mem::replace(&mut current.stage, Stage::Server) {
            Stage::Member { .. } => {
                self.gossip.silent.insert(current.head.device);
                self.unreached(out)
            }
            Stage::Resubmitting { .. } => self.unreached(out),
            Stage::Retrying {
                retry: Retry::Relay(entry),
                ..
            } => {
                current.resubmit.push_front(entry);
                self.resubmit_next(around, out)
            }
            Stage::Retrying {
                retry: Retry::Fetch,
                ..
            } => {
                current.stage = Stage::Verifying;
                self.fetch(around.community(), out);
                Left::Nothing
            }
            stage => {
                current.stage = stage;
                Left::Nothing
            }
        }
    }
}

/// Whether `entry` is dated further past the server's time `now` than the
/// server takes.
fn ahead(entry: &Signed, now: u64) -> bool {
    moose_core::community::open_entry(entry)
        .is_ok_and(|(e, _)| e.created_at > now.saturating_add(MAX_AHEAD_SECONDS))
}
