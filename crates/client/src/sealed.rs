//! Sealed sending on this device (decision record 0006): the wallet of
//! anonymous tokens, when it is filled, and which texts go sealed.
//!
//! While signed in to a community that knows `GetSendTokens`, the engine
//! fetches a fixed batch of tokens for every channel it may send in, at a
//! random moment in the first minutes of each hour and after an entry that
//! narrows rights, and tops a channel up when it runs out. A text then goes
//! as a request with no session, which the app posts to the server's
//! `/v1/sealed` ([`Engine::take_sealed`]) and whose answer it feeds back as
//! any frame ([`Engine::receive`]). Anything the server takes only signed
//! in (pins, slow mode, files for now), and any text the wallet can't pay
//! for, goes on the connection as before.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use comvoip_core::community::{ChannelKind, Id};
use comvoip_core::tokens::{self, Blinded, Class, Token};
use comvoip_proto::v1::{self as pb, ErrorCode, client_frame::Request};

use crate::{Engine, Event, Notice, Pending, Queued};

/// Batches one fetch may ask for.
const MAX_BATCHES: usize = 8;
/// Tokens fetched for each channel at the hour and after rights narrow.
const FIXED_BATCH: usize = 2;
/// Tokens a channel is topped up with when it runs out.
const TOP_UP: usize = 4;
/// The window after the hour, or after rights narrow, in which the fixed
/// batches are fetched at a random moment (ms).
const WINDOW_MS: u64 = 5 * 60 * 1000;
/// How long after a fetch prompted by rights narrowing another may be.
const RIGHTS_FETCH_EVERY_MS: u64 = 3600 * 1000;
/// Waits between tries of a sealed request the app couldn't post (ms).
const POST_RETRY_MS: u64 = 2000;
const POST_RETRY_MAX_MS: u64 = 60_000;

/// One engine's tokens and sealed requests.
#[derive(Default)]
pub(crate) struct Sealing {
    /// The app sends sealed where it can ([`Engine::set_sealed_sending`]).
    on: bool,
    /// The server has no sealed sending (`GetSendTokens` refused as unknown,
    /// or `/v1/sealed` not found): texts go signed in until the next
    /// connection.
    refused: bool,
    /// The token key the server gave, and the rights and period of the
    /// tokens held.
    key: Option<[u8; 32]>,
    rights: u64,
    period: u64,
    wallet: BTreeMap<(Id, Class), Vec<Token>>,
    /// A fetch in flight: each batch's channel, class and blinded inputs.
    fetching: Option<Vec<(Id, Class, Blinded)>>,
    /// When the next fixed batches are fetched, Unix ms.
    fetch_at: Option<u64>,
    /// The period whose fixed batches were fetched or scheduled.
    hourly: Option<u64>,
    /// When a fetch was last scheduled for narrowed rights, Unix ms.
    rights_fetch_ms: Option<u64>,
    /// Channels a top-up came back empty for, at these rights and period:
    /// their texts go signed in until either changes.
    unpaid: BTreeSet<Id>,
    /// Channels whose server takes texts only signed in now.
    signed_only: BTreeSet<Id>,
    /// Sealed requests for the app to post: request id and frame.
    out: VecDeque<(u64, Vec<u8>)>,
    /// Tries of each sealed request the app couldn't post, by send id.
    tries: BTreeMap<Vec<u8>, u32>,
    /// Token keys other members' messages named that differ from this
    /// device's: told once each.
    told: BTreeSet<[u8; 32]>,
}

impl Sealing {
    fn clear_wallet(&mut self) {
        self.wallet.clear();
        self.unpaid.clear();
    }
}

impl std::fmt::Debug for Sealing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sealing")
            .field("on", &self.on)
            .field("refused", &self.refused)
            .field("rights", &self.rights)
            .field("period", &self.period)
            .finish_non_exhaustive()
    }
}

pub(crate) fn random_below(bound: u64) -> u64 {
    if bound == 0 {
        0
    } else {
        u64::from_le_bytes(comvoip_core::keys::random_bytes::<8>()) % bound
    }
}

impl Engine {
    /// Sends texts sealed where the server allows it (decision record
    /// 0006), or stops; texts already queued follow the setting when sent.
    pub fn set_sealed_sending(&mut self, on: bool) {
        self.sealing.on = on;
        if !on {
            self.sealing.fetch_at = None;
        }
        self.pump();
    }

    /// Sealed requests for the app to post, each its request id and an
    /// encoded `ClientFrame`: POST each to `https://{server}/v1/sealed`
    /// and pass the answer's body to [`Engine::receive`], or call
    /// [`Engine::sealed_unposted`] when it couldn't be posted.
    pub fn take_sealed(&mut self) -> Vec<(u64, Vec<u8>)> {
        self.sealing.out.drain(..).collect()
    }

    /// The sealed request `id` couldn't be posted (no answer, or one that
    /// isn't a frame): it is tried again later, with the same tokens and
    /// send id, so the server stores it once.
    pub fn sealed_unposted(&mut self, id: u64, now_ms: u64) {
        self.set_time(now_ms);
        let Some((pending, request)) = self.requests.remove(&id) else {
            return;
        };
        let key = match &request {
            Request::SendMessage(m) => m.send_id.clone(),
            _ => Vec::new(),
        };
        let tries = self.sealing.tries.entry(key).or_insert(0);
        *tries += 1;
        let wait = (POST_RETRY_MS << (*tries).min(5)).min(POST_RETRY_MAX_MS);
        self.queue.push_back((self.now_ms + wait, pending, request));
        self.pump();
    }

    /// The server has no sealed path (`/v1/sealed` answered not found: an
    /// older server, or one rolled back to it), so request `id` stored
    /// nothing: it and every later text go signed in on this connection.
    pub fn sealed_not_served(&mut self, id: u64, now_ms: u64) {
        self.set_time(now_ms);
        self.sealing.refused = true;
        self.sealing.clear_wallet();
        let Some((pending, _)) = self.requests.remove(&id) else {
            return;
        };
        if let Pending::Send { slot, .. } = pending {
            let s = self.slots.entry(slot).or_default();
            s.busy = false;
            s.again = true;
            self.sync_slot(slot);
        }
        self.pump();
    }

    /// Whether texts in `channel` may go sealed now, tokens aside.
    pub(crate) fn seals_in(&self, channel: Id) -> bool {
        let s = &self.sealing;
        s.on && !s.refused
            && self.space == 0
            && !self.relaying
            && !self.is_reading()
            && !s.signed_only.contains(&channel)
            && self.community.as_ref().is_some_and(|c| {
                !c.is_conversation()
                    && c.channels
                        .get(&channel)
                        .is_some_and(|ch| ch.kind == ChannelKind::Text && ch.slowmode_seconds == 0)
            })
    }

    /// Whether the wallet's tokens are for the rights in force, as far as
    /// this device has replayed (the server may be ahead: its newer
    /// rights are kept, and spent once the replay reaches them), and a
    /// period still open.
    fn wallet_current(&self) -> bool {
        self.community
            .as_ref()
            .is_some_and(|c| c.rights <= self.sealing.rights)
            && tokens::period_open(self.sealing.period, self.now)
    }

    /// Whether `text` mentions what only some senders may: @everyone, or
    /// a role not everyone may mention.
    pub(crate) fn mentions_need_sender(&self, text: &Queued) -> bool {
        let Some(wake) = crate::mentions::wake_hints(text.body()) else {
            return false;
        };
        wake.everyone
            || wake.roles.iter().any(|id| {
                self.community
                    .as_ref()
                    .and_then(|c| c.roles.get(id))
                    .is_none_or(|role| !role.mentionable)
            })
    }

    /// What a sealed text in `channel` should do before it is sealed:
    /// `Some(true)` go sealed, `Some(false)` go signed in, `None` wait for
    /// the tokens being fetched.
    pub(crate) fn sealed_plan(&mut self, channel: Id) -> Option<bool> {
        if !self.seals_in(channel) {
            return Some(false);
        }
        if !self.wallet_current() {
            self.sealing.clear_wallet();
        }
        // Tokens issued under rights this device's replay hasn't reached
        // are spent only once it does: a server could otherwise give each
        // member a rights value of its own and tell their sealed texts
        // apart by it. Meanwhile texts go signed in.
        if self
            .community
            .as_ref()
            .is_some_and(|c| c.rights < self.sealing.rights)
        {
            return Some(false);
        }
        let held = self
            .sealing
            .wallet
            .get(&(channel, Class::Send))
            .is_some_and(|t| !t.is_empty());
        if held {
            return Some(true);
        }
        if self.sealing.unpaid.contains(&channel) {
            return Some(false);
        }
        if self.sealing.fetching.is_none() {
            self.fetch_tokens(vec![(channel, Class::Send, TOP_UP)]);
        }
        None
    }

    /// Takes the tokens paying for an envelope of `bytes` in `channel`, if
    /// the wallet holds them all.
    pub(crate) fn pay(&mut self, channel: Id, bytes: usize) -> Option<pb::TokenPayment> {
        let count = tokens::tokens_for_message(bytes);
        let held = self.sealing.wallet.get_mut(&(channel, Class::Send))?;
        if held.len() < count {
            return None;
        }
        let spent: Vec<Token> = held.drain(..count).collect();
        Some(pb::TokenPayment {
            rights: self.sealing.rights,
            period: self.sealing.period,
            tokens: spent
                .into_iter()
                .map(|t| pb::SendToken {
                    input: t.input.to_vec(),
                    output: t.output,
                })
                .collect(),
        })
    }

    /// Asks for `count` tokens of each `(channel, class)`, at most 8
    /// batches a request; one fetch at a time.
    fn fetch_tokens(&mut self, mut batches: Vec<(Id, Class, usize)>) {
        if self.sealing.fetching.is_some() || batches.is_empty() {
            return;
        }
        batches.truncate(MAX_BATCHES);
        let blinded: Vec<(Id, Class, Blinded)> = batches
            .into_iter()
            .map(|(channel, class, n)| (channel, class, Blinded::new(n.min(tokens::MAX_BATCH))))
            .collect();
        let request = pb::GetSendTokens {
            batches: blinded
                .iter()
                .map(|(channel, class, b)| pb::TokenBatch {
                    class: class.to_u32(),
                    channel: *channel,
                    blinded: b.blinded.clone(),
                })
                .collect(),
        };
        self.sealing.fetching = Some(blinded);
        self.request(Pending::Tokens, Request::GetSendTokens(request));
    }

    /// The channels this device may send texts in that go sealed, for the
    /// fixed batches.
    fn sealed_channels(&self) -> Vec<Id> {
        let Some(c) = self.community.as_ref() else {
            return Vec::new();
        };
        c.channels
            .keys()
            .copied()
            .filter(|&ch| self.seals_in(ch) && self.may_send(ch))
            .collect()
    }

    /// Whether this connection fetches tokens at all.
    fn fetches_tokens(&self) -> bool {
        let sealing = &self.sealing;
        let on = sealing.on && !sealing.refused && self.signed_in && self.member;
        on && self.space == 0 && !self.relaying && !self.is_reading()
    }

    /// Schedules and makes the fixed fetches; called as time passes and
    /// as answers arrive.
    pub(crate) fn sealing_tick(&mut self) {
        if !self.fetches_tokens() {
            return;
        }
        let period = tokens::period(self.now);
        if self.sealing.hourly != Some(period) {
            // A random moment in the first minutes of the hour, or soon
            // when the hour's window has passed (a device just online).
            let start = period * tokens::PERIOD_SECONDS * 1000;
            let at = if self.now_ms < start + WINDOW_MS {
                start + random_below(WINDOW_MS)
            } else {
                self.now_ms + random_below(WINDOW_MS)
            };
            self.sealing.hourly = Some(period);
            self.sealing.fetch_at = Some(at.max(self.now_ms));
        } else if !self.sealing.wallet.is_empty()
            && self
                .community
                .as_ref()
                .is_some_and(|c| c.rights > self.sealing.rights)
        {
            // Rights narrowed: the wallet is stale. The fixed batches are
            // fetched again once an hour at most, else at the next hour.
            self.sealing.clear_wallet();
            let recent = self
                .sealing
                .rights_fetch_ms
                .is_some_and(|at| self.now_ms < at + RIGHTS_FETCH_EVERY_MS);
            if !recent {
                self.sealing.rights_fetch_ms = Some(self.now_ms);
                let at = self.now_ms + random_below(WINDOW_MS);
                self.sealing.fetch_at = Some(self.sealing.fetch_at.map_or(at, |f| f.min(at)));
            }
        }
        if self.sealing.fetch_at.is_some_and(|at| self.now_ms >= at)
            && self.sealing.fetching.is_none()
        {
            let channels = self.sealed_channels();
            let batches: Vec<(Id, Class, usize)> = channels
                .iter()
                .filter(|&&ch| {
                    self.sealing
                        .wallet
                        .get(&(ch, Class::Send))
                        .is_none_or(|t| t.len() < FIXED_BATCH)
                        || !self.wallet_current()
                })
                .map(|&ch| (ch, Class::Send, FIXED_BATCH))
                .collect();
            let first = batches.len().min(MAX_BATCHES);
            // The rest follow as each answer comes.
            self.sealing.fetch_at = (batches.len() > first).then_some(self.now_ms);
            self.fetch_tokens(batches);
        }
    }

    /// When [`Engine::sealing_tick`] next has work, Unix ms. One fetch is
    /// made at a time: the answer to it goes on with the next.
    pub(crate) fn sealing_wakeup(&self) -> Option<u64> {
        if !self.fetches_tokens() {
            return None;
        }
        let next_hour = (tokens::period(self.now) + 1) * tokens::PERIOD_SECONDS * 1000;
        let fetch = self.sealing.fetch_at;
        fetch
            .filter(|_| self.sealing.fetching.is_none())
            .into_iter()
            .chain([next_hour])
            .min()
    }

    /// The tokens asked for came.
    pub(crate) fn tokens_came(&mut self, answer: pb::SendTokens) {
        let Some(asked) = self.sealing.fetching.take() else {
            return;
        };
        let Ok(key) = <[u8; 32]>::try_from(answer.key.as_slice()) else {
            return;
        };
        if self.sealing.key.is_some_and(|k| k != key) {
            // The server gave this device a new token key: its readers will
            // see the change. Tokens under the old one are void.
            self.sealing.clear_wallet();
        }
        self.sealing.key = Some(key);
        self.device.carry_token_key(key);
        if answer.rights != self.sealing.rights || answer.period != self.sealing.period {
            self.sealing.clear_wallet();
            self.sealing.rights = answer.rights;
            self.sealing.period = answer.period;
        }
        for ((channel, class, blinded), issued) in asked.into_iter().zip(answer.batches) {
            if issued.evaluated.is_empty() {
                self.sealing.unpaid.insert(channel);
                continue;
            }
            let info = tokens::info(0, class, channel, answer.rights, answer.period);
            match blinded.finish(&key, &info, &issued.evaluated, &issued.proof) {
                Ok(got) => {
                    self.sealing.unpaid.remove(&channel);
                    self.sealing
                        .wallet
                        .entry((channel, class))
                        .or_default()
                        .extend(got);
                }
                // A proof that fails is a server not using the key it gave:
                // these tokens could mark their spender.
                Err(_) => {
                    self.sealing.unpaid.insert(channel);
                }
            }
        }
        self.resume_sealed_texts();
    }

    /// The server refused a token fetch: one that predates sealed sending
    /// is not asked again on this connection; otherwise texts go signed in
    /// until the next fetch.
    pub(crate) fn tokens_refused(&mut self, code: ErrorCode) {
        let asked = self.sealing.fetching.take();
        if matches!(code, ErrorCode::Malformed | ErrorCode::Unspecified) {
            self.sealing.refused = true;
        }
        for (channel, _, _) in asked.into_iter().flatten() {
            self.sealing.unpaid.insert(channel);
        }
        self.resume_sealed_texts();
    }

    /// A sealed text was refused with `code`: whether it goes again (its
    /// tokens were stale, or it must go signed in).
    pub(crate) fn sealed_refused(&mut self, channel: Id, code: ErrorCode) -> bool {
        match code {
            ErrorCode::StaleToken => {
                self.sealing.clear_wallet();
                true
            }
            ErrorCode::SendSignedIn => {
                self.sealing.signed_only.insert(channel);
                true
            }
            // Tokens that don't pay (spent, or not for this): sent signed
            // in, where the server says plainly whether it may be sent.
            ErrorCode::NotPermitted | ErrorCode::Malformed => {
                self.sealing.unpaid.insert(channel);
                true
            }
            _ => false,
        }
    }

    /// Texts waiting for tokens go on.
    fn resume_sealed_texts(&mut self) {
        let waiting: Vec<Id> = self
            .slots
            .iter()
            .filter(|(_, s)| !s.busy)
            .map(|(&slot, _)| slot)
            .collect();
        for slot in waiting {
            self.sync_slot(slot);
        }
    }

    /// A message another member sealed named `key` as its server's token
    /// key: told once when it differs from the one this device was given.
    pub(crate) fn token_key_heard(&mut self, key: Option<[u8; 32]>) {
        let (Some(theirs), Some(mine)) = (key, self.sealing.key) else {
            return;
        };
        if theirs != mine && self.sealing.told.insert(theirs) {
            self.events.push(Event::Notice(Notice::TrackingSenders));
        }
    }

    /// Routes a request to the sealed outbox if it is one; gives it back
    /// otherwise.
    pub(crate) fn route_sealed(&mut self, id: u64, request: &Request) -> bool {
        let sealed = matches!(request, Request::SendMessage(m) if m.payment.is_some());
        if sealed {
            self.sealing.out.push_back((
                id,
                pb::ClientFrame {
                    request_id: id,
                    space: self.space,
                    request: Some(request.clone()),
                }
                .encode_to_vec(),
            ));
        }
        sealed
    }

    /// Clears what a connection held: fetches and posts in flight, and a
    /// server's refusal of sealed sending, asked again on the next one
    /// (the server may have been upgraded meanwhile).
    pub(crate) fn sealing_disconnected(&mut self) {
        self.sealing.refused = false;
        self.sealing.fetching = None;
        self.sealing.out.clear();
        self.sealing.signed_only.clear();
    }

    /// A sealed message was accepted: its retries are forgotten.
    pub(crate) fn sealed_accepted(&mut self, send_id: &[u8]) {
        self.sealing.tries.remove(send_id);
    }
}

use comvoip_proto::Message as _;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{T0, engine};

    #[test]
    fn a_token_fetch_is_due_only_while_one_can_be_made() {
        let mut e = engine();
        e.sealing.on = true;
        e.signed_in = true;
        e.member = true;
        e.set_time(T0);
        e.sealing.fetch_at = Some(T0);
        assert_eq!(e.sealing_wakeup(), Some(T0));

        // The rest follows the answer awaited.
        e.sealing.fetching = Some(Vec::new());
        let next = e.sealing_wakeup();
        assert!(next.is_some_and(|at| at > T0), "{next:?}");

        // A conversation's device fetches none.
        e.sealing.fetching = None;
        e.space = 5;
        assert_eq!(e.sealing_wakeup(), None);
    }
}
