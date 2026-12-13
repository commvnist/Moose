//! Catching up with a log head another member gossiped.
//!
//! Every sealed message carries its sender's newest server-accepted log
//! entry. When that head is ahead of this device's log, the device fetches
//! the entries in between from the server; if the server stops short, it
//! asks the sender inside the channel's group, replays what the sender
//! supplies, and gives the server back each entry it lacked, vouched for
//! by this member. A server that then refuses a chain that replays, while
//! supplying nothing in its place, is hiding changes: sending stops. A
//! sender that can't supply a chain that replays has its message marked.
//! An error that says nothing of the entries (the server failing) is
//! retried a few times, sending held meanwhile, and only then counts as a
//! refusal, so a server can't escape by failing instead of refusing.

use std::collections::{BTreeSet, VecDeque};

use comvoip_core::community::{Community, Hash, Id, sign_vouch};
use comvoip_core::gossip::{self, Heard, Need, Outcome};
use comvoip_core::keys::PublicKey;
use comvoip_proto::v1::{self as pb, ErrorCode, Signed, client_frame::Request};

use crate::{Engine, Event, Notice, Outgoing, Pending};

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
/// Requests for entries answered per connection; past this, requests are
/// left unanswered (each answer is a stored message of up to 40 KiB).
const MAX_ANSWERS: usize = 256;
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
    /// Entries the sender supplied so far, in order.
    from_member: Vec<Signed>,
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
    /// Giving the server the entries it lacked.
    Resubmitting,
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
    pub(crate) hiding: bool,
    /// Requests for entries answered on this connection.
    answers: usize,
    /// Devices that didn't answer a request on this connection: their
    /// later heads are not waited on.
    silent: BTreeSet<PublicKey>,
}

impl Engine {
    /// A message from another device opened, gossiping `entry` as its
    /// sender's head.
    pub(crate) fn heard(
        &mut self,
        channel: Id,
        message: u64,
        device: PublicKey,
        entry: Signed,
        server_time: u64,
    ) {
        if device == self.keys.device.public() {
            return;
        }
        let Ok(h) = Heard::gossiped(&entry) else {
            return;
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
                return;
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
            return;
        }
        self.start_catch_up(head);
    }

    fn start_catch_up(&mut self, mut head: HeardHead) {
        let (Some(community), true) = (&self.community, self.member) else {
            return;
        };
        let need = gossip::need(
            community,
            &self.log,
            &Heard {
                sequence: head.sequence,
                hash: head.hash,
                entry: Some(&head.entry),
            },
        );
        match need {
            Need::Nothing => self.next_catch_up(),
            Need::Conflict { equivocator } => {
                self.equivocated(equivocator);
                self.next_catch_up();
            }
            Need::Entries { .. } => {
                let mut messages = std::mem::take(&mut head.earlier);
                messages.push((head.channel, head.message));
                self.gossip.current = Some(CatchingUp {
                    head,
                    stage: Stage::Server,
                    from_member: Vec::new(),
                    asked_after: None,
                    resubmit: VecDeque::new(),
                    refused_at: None,
                    failures: 0,
                    messages,
                });
                self.fetch_entries();
            }
        }
    }

    fn next_catch_up(&mut self) {
        self.gossip.current = None;
        // Anything held while the catch-up ran goes now (a busy channel
        // ignores this and sends when its step ends).
        let queued: Vec<Id> = self
            .channels
            .iter()
            .filter(|(_, ch)| !ch.outbox.is_empty())
            .map(|(&id, _)| id)
            .collect();
        for channel in queued {
            self.sync_channel(channel);
        }
        if let Some(head) = self.gossip.waiting.pop_front() {
            self.start_catch_up(head);
        }
    }

    /// Whether sending waits: a refusal of changes other members hold is
    /// being checked, or the server failed and is being tried again.
    /// Queued texts go once it settles.
    pub fn sending_held(&self) -> bool {
        self.gossip
            .current
            .as_ref()
            .is_some_and(|c| matches!(c.stage, Stage::Verifying | Stage::Retrying { .. }))
    }

    /// The server refuses entries that replay and supplies nothing in
    /// their place.
    pub(crate) fn hiding_found(&mut self) {
        self.gossip.hiding = true;
        self.events.push(Event::Notice(Notice::HidingChanges));
        self.gossip.current = None;
        self.gossip.waiting.clear();
        self.stop_sending();
    }

    fn equivocated(&mut self, equivocator: Option<PublicKey>) {
        if let Some(identity) = equivocator {
            self.events
                .push(Event::Notice(Notice::Equivocated { identity }));
        }
    }

    /// The log reaches the server's head: what the server supplied settles
    /// the catch-up, or the sender is asked for the rest.
    pub(crate) fn fetched_for_catch_up(&mut self) {
        let Some(current) = &self.gossip.current else {
            return;
        };
        if !matches!(current.stage, Stage::Server | Stage::Verifying) {
            return;
        }
        let Some(community) = &self.community else {
            return;
        };
        let head = &current.head;
        let need = gossip::need(
            community,
            &self.log,
            &Heard {
                sequence: head.sequence,
                hash: head.hash,
                entry: Some(&head.entry),
            },
        );
        match need {
            // Reached, or the server supplied its own entry there.
            Need::Nothing => self.next_catch_up(),
            Need::Conflict { equivocator } => {
                self.equivocated(equivocator);
                self.next_catch_up();
            }
            Need::Entries { .. }
                if current.stage == Stage::Server && self.gossip.silent.contains(&head.device) =>
            {
                self.unreached();
            }
            Need::Entries { after, through } if current.stage == Stage::Server => {
                self.ask_member(after, through);
            }
            // The server now holds an entry where it refused the sender's:
            // it took another change there first, so the sender's chain
            // isn't the community's.
            Need::Entries { .. }
                if current
                    .refused_at
                    .is_some_and(|at| community.head_sequence >= at) =>
            {
                self.unreached();
            }
            Need::Entries { .. } => self.hiding_found(),
        }
    }

    /// The server answered a fetch with an error. Before the sender is
    /// asked, that is the server supplying nothing, so the sender is asked;
    /// while checking a refusal, it is a server failure, tried again and in
    /// the end taken for hiding.
    pub(crate) fn entries_failed_for_catch_up(&mut self) {
        match self.gossip.current.as_ref().map(|c| c.stage.clone()) {
            Some(Stage::Server) => self.fetched_for_catch_up(),
            Some(Stage::Verifying) => self.server_failed(Retry::Fetch),
            _ => {}
        }
    }

    fn ask_member(&mut self, after: u64, through: u64) {
        let until_ms = self.now_ms + MEMBER_ANSWER_WAIT_MS;
        let Some(current) = &mut self.gossip.current else {
            return;
        };
        current.stage = Stage::Member { until_ms };
        current.asked_after = Some(after);
        let channel = current.head.channel;
        let device = current.head.device.to_vec();
        self.channels
            .entry(channel)
            .or_default()
            .outbox
            .push_back(Outgoing::Control(pb::Content {
                kind: Some(pb::content::Kind::EntriesRequest(pb::EntriesRequest {
                    after,
                    through,
                    device,
                })),
            }));
        self.sync_channel(channel);
    }

    /// Another member asks this device for entries its message gossiped.
    pub(crate) fn entries_requested(
        &mut self,
        channel: Id,
        requester: PublicKey,
        r: &pb::EntriesRequest,
    ) {
        if r.device != self.keys.device.public().to_vec()
            || requester == self.keys.device.public()
            || self.gossip.answers >= MAX_ANSWERS
        {
            return;
        }
        let entries = gossip::answer(&self.log, r.after, r.through);
        if entries.is_empty() {
            return;
        }
        self.gossip.answers += 1;
        self.channels
            .entry(channel)
            .or_default()
            .outbox
            .push_back(Outgoing::Control(pb::Content {
                kind: Some(pb::content::Kind::EntriesDelivery(pb::EntriesDelivery {
                    entries,
                })),
            }));
        self.sync_channel(channel);
    }

    /// The sender's entries arrived: replay them toward the heard head.
    pub(crate) fn entries_delivered(&mut self, device: PublicKey, d: pb::EntriesDelivery) {
        let (Some(current), Some(community)) = (&mut self.gossip.current, &self.community) else {
            return;
        };
        if !matches!(current.stage, Stage::Member { .. }) || device != current.head.device {
            return;
        }
        let got_any = !d.entries.is_empty();
        current.from_member.extend(d.entries);
        let heard = Heard {
            sequence: current.head.sequence,
            hash: current.head.hash,
            entry: Some(&current.head.entry),
        };
        let result = gossip::catch_up(community, &heard, &[], &current.from_member);
        match result.outcome {
            Outcome::Reached
                if result
                    .resubmit
                    .iter()
                    .any(|e| ahead(e, current.head.server_time.max(self.now))) =>
            {
                // Dated past what the server takes: this sender's chain
                // can't be the community's.
                self.unreached();
            }
            Outcome::Reached => {
                current.stage = Stage::Resubmitting;
                current.resubmit = result.resubmit.into();
                self.resubmit_next();
            }
            // No server entries were given, so the server's chain can't
            // be followed here.
            Outcome::FollowedServer | Outcome::Unreached => {
                // An answer holds at most 40 KiB of entries: ask again
                // from where the chain the sender supplied ends, only if
                // the answer moved it on.
                let reached = replays_through(community, &current.from_member);
                let through = current.head.sequence;
                if got_any && reached < through && Some(reached) > current.asked_after {
                    self.ask_member(reached, through);
                } else {
                    self.unreached();
                }
            }
        }
    }

    /// Gives the server the next entry it lacked, vouched for by this
    /// member; each accepted one joins the log as any entry does.
    fn resubmit_next(&mut self) {
        let Some(current) = &mut self.gossip.current else {
            return;
        };
        let Some(entry) = current.resubmit.pop_front() else {
            return self.next_catch_up();
        };
        let Some(community) = &self.community else {
            return;
        };
        let Some(h) = Heard::gossiped(&entry).ok() else {
            return self.unreached();
        };
        let vouch = sign_vouch(&self.keys.identity, community, h.sequence, h.hash, self.now);
        self.request(
            Pending::Relay(entry.clone()),
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                claim_token: String::new(),
                relay: Some(pb::Relay {
                    attester: self.keys.identity.public().to_vec(),
                    attestation: Some(vouch),
                }),
                key_packages: None,
            }),
        );
    }

    /// The server took an entry it lacked.
    pub(crate) fn relayed(&mut self, entry: &Signed) {
        let changed = self.take_entry(entry);
        self.after_entry(changed);
        self.resubmit_next();
    }

    /// The server refused an entry it lacked: fetch again, and stop
    /// sending if it still supplies nothing in that entry's place. An
    /// error that says nothing of the entry (the server failing) is tried
    /// again.
    pub(crate) fn relay_refused(&mut self, entry: &Signed, code: ErrorCode) {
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
            return self.server_failed(Retry::Relay(entry.clone()));
        }
        self.check_refusal(entry);
    }

    fn check_refusal(&mut self, entry: &Signed) {
        let Some(current) = &mut self.gossip.current else {
            return;
        };
        current.stage = Stage::Verifying;
        current.refused_at = Heard::gossiped(entry).ok().map(|h| h.sequence);
        current.resubmit.clear();
        self.fetch_entries();
    }

    /// The server failed: try again after a wait, holding sending; past
    /// [`MAX_TRIES`] the failure counts as a refusal.
    fn server_failed(&mut self, retry: Retry) {
        let Some(current) = &mut self.gossip.current else {
            return;
        };
        current.failures += 1;
        if current.failures > MAX_TRIES {
            return match retry {
                Retry::Relay(entry) => self.check_refusal(&entry),
                // Still nothing in the refused entry's place.
                Retry::Fetch => self.hiding_found(),
            };
        }
        let until_ms = self.now_ms + RETRY_MS * 3_u64.pow(current.failures - 1);
        current.stage = Stage::Retrying { until_ms, retry };
    }

    /// No one supplied a chain that replays to the heard head: the
    /// messages that named it are marked.
    fn unreached(&mut self) {
        if let Some(current) = self.gossip.current.take() {
            for (channel, id) in current.messages {
                self.events
                    .push(Event::Notice(Notice::InvalidState { channel, id }));
            }
        }
        self.next_catch_up();
    }

    /// When the sender's answer is due (ms), if one is awaited.
    pub(crate) fn catch_up_wakeup(&self) -> Option<u64> {
        match self.gossip.current.as_ref()?.stage {
            Stage::Member { until_ms } | Stage::Retrying { until_ms, .. } => Some(until_ms),
            _ => None,
        }
    }

    pub(crate) fn catch_up_tick(&mut self) {
        if !self
            .catch_up_wakeup()
            .is_some_and(|until_ms| self.now_ms >= until_ms)
        {
            return;
        }
        let Some(current) = &mut self.gossip.current else {
            return;
        };
        match std::mem::replace(&mut current.stage, Stage::Resubmitting) {
            Stage::Member { .. } => {
                self.gossip.silent.insert(current.head.device);
                self.unreached();
            }
            Stage::Retrying {
                retry: Retry::Relay(entry),
                ..
            } => {
                current.resubmit.push_front(entry);
                self.resubmit_next();
            }
            Stage::Retrying {
                retry: Retry::Fetch,
                ..
            } => {
                current.stage = Stage::Verifying;
                self.fetch_entries();
            }
            stage => current.stage = stage,
        }
    }
}

/// Whether `entry` is dated further past the server's time `now` than the
/// server takes.
fn ahead(entry: &Signed, now: u64) -> bool {
    comvoip_core::community::open_entry(entry)
        .is_ok_and(|(e, _)| e.created_at > now.saturating_add(MAX_AHEAD_SECONDS))
}

/// The sequence a chain of `entries` replays through on top of
/// `community`, in order from its head.
fn replays_through(community: &Community, entries: &[Signed]) -> u64 {
    let mut state = community.clone();
    for entry in entries {
        if state.apply(entry).is_err() {
            break;
        }
    }
    state.head_sequence
}
