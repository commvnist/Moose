//! Sealed sending on this device (decision record 0006): the wallet of
//! anonymous tokens, when it is filled, and which texts go sealed.
//!
//! While signed in to a community that knows `GetSendTokens`, the engine
//! fetches a fixed batch of tokens for every channel it may send in, and
//! of those that pay for deletions for every channel it reads, at a
//! random moment in the first minutes of each hour and after an entry that
//! narrows rights, and tops a channel up when it runs out. A text then goes
//! as a request with no session, which the app posts to the server's
//! `/v1/sealed` ([`Engine::take_sealed`]) and whose answer it feeds back as
//! any frame ([`Engine::receive`]). Files are uploaded the same way, each
//! known to the server by a secret only this device holds, and a text that
//! mentions people shows one more token, for waking them. Anything the
//! server takes only signed in (pins, slow mode), and any text or file the
//! wallet can't pay for, goes on the connection as before; a deletion that
//! can't go sealed does only once the person agreed ([`Signing`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::community::{ChannelKind, Community, Id};
use moose_core::member::SENDER_BYTES;
use moose_core::permissions::Permissions;
use moose_core::tokens::{self, Blinded, Class, Token};
use moose_e2ee::encryption::{MAX_CIPHERTEXT_BYTES, padded_len};
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

#[cfg(doc)]
use crate::Message;
use crate::messages::mentions;
use crate::{Event, Notice, Outgoing, Pending, Queued, random_below};

use super::ended::{Ended, Judged};
use super::{Around, Outbox};
use crate::out::Out;

/// Batches one fetch may ask for.
const MAX_BATCHES: usize = 8;
/// Tokens fetched for each channel at the hour and after rights narrow.
const FIXED_BATCH: usize = 2;
/// CONTROL tokens fetched then for each channel: a deletion takes one.
const FIXED_CONTROL_BATCH: usize = 1;
/// SEND_FILES and MENTION_ALL tokens fetched then for each channel they may
/// be used in.
const FIXED_RARE_BATCH: usize = 1;
/// MENTION tokens fetched then.
const FIXED_MENTION_BATCH: usize = 2;
/// READ tokens fetched then: one lasts for the hour.
const FIXED_READ_BATCH: usize = 1;
/// UPLOAD tokens fetched then: one pays for a MiB.
const FIXED_UPLOAD_BATCH: usize = 8;
/// Tokens a channel is topped up with at least when it runs out.
const TOP_UP: usize = 4;
/// The window after the hour, or after rights narrow, in which the fixed
/// batches are fetched at a random moment (ms).
const WINDOW_MS: u64 = 5 * 60 * 1000;
/// How long after a fetch prompted by rights narrowing another may be.
const RIGHTS_FETCH_EVERY_MS: u64 = 3600 * 1000;
/// How long after the hour the tokens of the one before may still be spent
/// at most, as this device's clock has it (seconds): until every device has
/// asked for new ones ([`WINDOW_MS`]).
const HOUR_BEFORE_SECONDS: u64 = WINDOW_MS / 1000;
/// How long the tokens asked for may take before the server is asked for
/// something else: once it answers that, and not them, they aren't waited
/// for any longer (ms).
const TOKENS_WAIT_MS: u64 = 30_000;
/// How long after a READ token was asked for another may be (ms).
const READ_EVERY_MS: u64 = 3000;
/// How long after the server gave none another is asked for (ms).
const READ_REFUSED_MS: u64 = 60_000;
/// How far this device's clock may be from the server's for files to be read
/// also while the two are in different hours, seconds: as far as the server
/// takes what is signed.
const READ_CLOCK_OFF_SECONDS: u64 = 300;
/// Waits between tries of a sealed request the app couldn't post (ms).
const POST_RETRY_MS: u64 = 2000;
const POST_RETRY_MAX_MS: u64 = 60_000;

/// What a sealed deletion is paid with next: CONTROL tokens, which every
/// reader gets; SEND tokens, as a text, where the server takes it for one
/// (it takes nothing back); or nothing, signed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pay {
    Control,
    Send,
    Signed,
}

impl Pay {
    /// What a deletion the server may be told `signing` about starts with.
    pub(crate) fn first(signing: Signing) -> Self {
        match signing {
            Signing::Known => Pay::Signed,
            Signing::Never | Signing::IfNeeded => Pay::Control,
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Pay::Control => Pay::Send,
            Pay::Send | Pay::Signed => Pay::Signed,
        }
    }
}

/// Whether deleting messages may tell the server that this member sent
/// them, which a signed-in deletion does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Signing {
    /// No: refused instead ([`Event::DeletionRefused`]'s `ask`).
    #[default]
    Never,
    /// Where it can't go sealed: the person agreed.
    IfNeeded,
    /// The server knows already ([`Message::server_knows`]).
    Known,
}

impl Signing {
    pub(crate) fn saved(self) -> u32 {
        match self {
            Signing::Never => 0,
            Signing::IfNeeded => 1,
            Signing::Known => 2,
        }
    }

    pub(crate) fn restored(saved: u32) -> Self {
        match saved {
            1 => Signing::IfNeeded,
            2 => Signing::Known,
            _ => Signing::Never,
        }
    }
}

/// A file waiting to be announced to the server ([`Engine::create_upload`]).
#[derive(Clone, Debug)]
pub(crate) struct Upload {
    pub(crate) handle: u64,
    pub(crate) channel: Id,
    pub(crate) size: u64,
    pub(crate) read_hash: Vec<u8>,
    /// The release set it is a file of, empty for none, and whether it is
    /// the one that lists the set's files.
    pub(crate) set: Vec<u8>,
    pub(crate) list: bool,
    /// How often the server refused its tokens.
    pub(crate) refusals: u8,
}

/// Times a file's tokens may be refused before it goes signed in.
const UPLOAD_REFUSALS: u8 = 2;
/// Token keys other than this device's told of per connection: more say
/// nothing new, and a member could name any number.
const MAX_OTHER_KEYS_TOLD: usize = 8;

/// How long after signed sending ends here a server may still ask for it,
/// its clock and this device's view of it differing (seconds).
const ENDED_GRACE_SECONDS: u64 = 5 * 60;

/// How a text goes out.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TextPlan {
    /// Paid for with tokens of `class`, and one of `mention` for waking those
    /// it names.
    Sealed {
        class: Class,
        mention: Option<(Id, Class)>,
    },
    Signed,
    /// For the tokens being fetched.
    Wait,
}

/// What [`Engine::deletion_plan`] found.
pub(crate) enum DeletionPlan {
    Sealed(Class),
    Signed,
    /// For the tokens being fetched.
    Wait,
    /// Only signed in, which would tell the server who sent the messages:
    /// the person is asked first.
    Ask,
}

/// Whether the texts that wait for tokens may go on.
#[must_use]
pub(crate) enum Waiting {
    Stays,
    /// They may: each slot that isn't busy is to be synced.
    GoOn,
}

/// What the tokens that came leave to do.
#[must_use]
pub(crate) struct Came {
    /// The server's token key, for the device to carry from now on, before
    /// anything goes on.
    pub(crate) carry: Option<[u8; 32]>,
    pub(crate) waiting: Waiting,
}

/// The device is to carry no token key until the next is known.
#[must_use]
pub(crate) struct CarriesNone;

/// What a server with no sealed path leaves to do.
#[must_use]
pub(crate) enum NotServed {
    Nothing,
    Pump,
    /// The slot's send is refused: it goes again, and then the pump.
    SendAgain(Id),
}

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
    /// The number by which the server ended the tokens before those held.
    ended: u64,
    period: u64,
    wallet: BTreeMap<(Id, Class), Vec<Token>>,
    /// A fetch in flight: each batch's channel, class and blinded inputs.
    fetching: Option<Vec<(Id, Class, Blinded)>>,
    /// What is left of the fixed batches being fetched, a request at a time.
    left: Vec<(Id, Class, usize)>,
    /// Files waiting for tokens.
    uploads: VecDeque<Upload>,
    /// The attach secret of each file uploaded sealed and not yet sent, by
    /// its blob.
    secrets: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The period it was asked for in, by this device's clock, or one in
    /// which it was due while the server was in another.
    asked_in: u64,
    /// When it was asked for, Unix ms, and whether the server was asked for
    /// something else since ([`TOKENS_WAIT_MS`]).
    asked_ms: u64,
    overdue: bool,
    /// When a READ token was last asked for by itself, Unix ms.
    read_asked_ms: u64,
    /// When the server last gave none, Unix ms.
    read_refused_ms: Option<u64>,
    /// The server left a fetch unanswered, and none brought tokens since on
    /// this connection: what the wallet can't pay for goes signed in without
    /// waiting, in every channel. That is no more than a server gets by
    /// refusing each fetch, so it learns nothing by it.
    withheld: bool,
    /// When the next fixed batches are fetched, Unix ms.
    fetch_at: Option<u64>,
    /// The period whose fixed batches were fetched or scheduled.
    hourly: Option<u64>,
    /// When a fetch was last scheduled for narrowed rights, Unix ms.
    rights_fetch_ms: Option<u64>,
    /// Channels and classes a top-up came back empty for, at these rights
    /// and period: what they would pay for goes signed in until either
    /// changes.
    unpaid: BTreeSet<(Id, Class)>,
    /// Channels whose server takes texts only signed in now, and until when,
    /// by its clock.
    signed_only: BTreeMap<Id, u64>,
    /// Channels where it asked for that, until a text goes that way: then
    /// the log shows whether somebody there turned it on.
    asked_who: BTreeSet<Id>,
    /// The person was told that it asks by itself: once for each server
    /// and run.
    asked_told: bool,
    /// Sealed requests for the app to post: request id and frame.
    out: VecDeque<(u64, Vec<u8>)>,
    /// Tries of each sealed request the app couldn't post, by send id.
    tries: BTreeMap<Vec<u8>, u32>,
    /// Token keys other members' messages named that differ from this
    /// device's: told once each.
    told: BTreeSet<[u8; 32]>,
    /// The newest such number this device was told, and what others were.
    numbers: Ended,
    /// The person was told of a number that isn't everybody's: once a run.
    numbers_told: bool,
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

impl Outbox {
    /// Sends texts sealed where the server allows it (decision record
    /// 0006), or stops; texts already queued follow the setting when sent.
    pub(crate) fn set_sealed_sending(&mut self, on: bool) {
        self.sealing.on = on;
        if !on {
            self.sealing.fetch_at = None;
        }
    }

    /// Sealed requests for the app to post, each its request id and an
    /// encoded `ClientFrame`: POST each to `https://{server}/v1/sealed`
    /// and pass the answer's body to [`Engine::receive`], or call
    /// [`Engine::sealed_unposted`] when it couldn't be posted.
    pub(crate) fn take_sealed(&mut self) -> Vec<(u64, Vec<u8>)> {
        self.sealing.out.drain(..).collect()
    }

    /// The sealed `request` couldn't be posted (no answer, or one that isn't
    /// a frame): it is tried again later, with the same tokens and send id,
    /// so the server stores it once.
    pub(crate) fn sealed_unposted(&mut self, out: &mut Out, pending: Pending, request: Request) {
        let key = match &request {
            Request::SendMessage(m) => m.send_id.clone(),
            Request::CreateUpload(c) => c.read_hash.clone(),
            Request::RemoveUpload(r) => r.blob.clone(),
            _ => Vec::new(),
        };
        let tries = self.sealing.tries.entry(key).or_insert(0);
        *tries += 1;
        let wait = (POST_RETRY_MS << (*tries).min(5)).min(POST_RETRY_MAX_MS);
        let at = out.clock.now_ms + wait;
        out.ask_at(at, pending, request);
    }

    /// The server has no sealed path (`/v1/sealed` answered not found: an
    /// older server, or one rolled back to it), so the request `taken` back
    /// stored nothing: it and every later text go signed in on this
    /// connection.
    pub(crate) fn sealed_not_served(&mut self, taken: Option<Pending>) -> NotServed {
        self.sealing.refused = true;
        self.sealing.clear_wallet();
        let Some(pending) = taken else {
            return NotServed::Nothing;
        };
        match pending {
            Pending::Send { slot, .. } => return NotServed::SendAgain(slot),
            Pending::Upload {
                sealed: Some(upload),
                ..
            } => self.sealing.uploads.push_front(*upload),
            _ => {}
        }
        NotServed::Pump
    }

    /// Whether texts in `channel` go signed in for signed sending: it is on,
    /// or the server still asks and it ended too lately here to say it isn't.
    pub(crate) fn signed_asked(&self, around: &Around<'_>, channel: Id) -> bool {
        self.signed_until(around, channel)
            .is_some_and(|until| server_now(around) < until)
    }

    /// Until when, by the server's clock, [`Outbox::signed_asked`] holds.
    pub(crate) fn signed_until(&self, around: &Around<'_>, channel: Id) -> Option<u64> {
        let ch = around.community()?.channels.get(&channel)?;
        let held = self.sealing.signed_only.get(&channel);
        match ch.signed_until {
            0 => None,
            until if until > server_now(around) => Some(until),
            until => {
                let late = until.saturating_add(ENDED_GRACE_SECONDS);
                held.map(|&held| held.min(late))
            }
        }
    }

    /// The milliseconds until [`Outbox::signed_asked`] ends.
    pub(crate) fn signed_ms_left(&self, around: &Around<'_>, channel: Id) -> Option<u64> {
        let until = self.signed_until(around, channel)?;
        let left = until.saturating_sub(server_now(around));
        (left > 0).then(|| left.saturating_mul(1000))
    }

    /// Whether `text`, queued in `channel`, waits for the person: it was
    /// written to go sealed, and sending it signed in tells the server who
    /// wrote it. Not where it would go signed in for another reason, nor one
    /// an earlier try went so.
    pub(crate) fn asks_before_signing(
        &self,
        around: &Around<'_>,
        channel: Id,
        text: &Queued,
    ) -> bool {
        self.goes_by_consent(around, channel, text) && self.signed_asked(around, channel)
    }

    /// As [`Outbox::asks_before_signing`], where the server has just asked for
    /// it and the log, being fetched, may say that somebody turned it on.
    pub(crate) fn asks_the_log_before_signing(
        &self,
        around: &Around<'_>,
        channel: Id,
        text: &Queued,
    ) -> bool {
        self.goes_by_consent(around, channel, text) && self.sealing.asked_who.contains(&channel)
    }

    /// Whether only signed sending would make `text` tell who wrote it.
    fn goes_by_consent(&self, around: &Around<'_>, channel: Id, text: &Queued) -> bool {
        !text.signed
            && text.saw_signed != Some(true)
            && text.relay.is_none()
            && text.deletes.is_empty()
            && self.sealing.on
            && around
                .community()
                .filter(|c| !c.is_conversation())
                .and_then(|c| c.channels.get(&channel))
                .is_some_and(|ch| {
                    ch.kind == ChannelKind::Text && ch.slowmode_seconds == 0 && !ch.library
                })
    }

    /// Whether texts in `channel` may go sealed now, tokens aside.
    pub(crate) fn seals_in(&self, around: &Around<'_>, channel: Id) -> bool {
        self.seals_deletions(around, channel)
            && !self.held_signed(around, channel)
            && around
                .community()
                .filter(|c| !c.signed_now(channel, server_now(around)))
                .and_then(|c| c.channels.get(&channel))
                // A library's server knows who publishes, and takes neither its
                // files nor its texts sealed.
                .is_some_and(|ch| ch.slowmode_seconds == 0 && !ch.library)
    }

    /// Whether a deletion in `channel` may go sealed now, tokens aside:
    /// wherever a text may, and in slow mode.
    pub(crate) fn seals_deletions(&self, around: &Around<'_>, channel: Id) -> bool {
        let s = &self.sealing;
        s.on && !s.refused
            && !around.session.relaying()
            && !around.session.is_reading()
            && around
                .community()
                .filter(|c| !c.is_conversation())
                .and_then(|c| c.channels.get(&channel))
                .is_some_and(|ch| ch.kind == ChannelKind::Text)
    }

    /// How the deletion `text` goes out of `channel` now, passing over what
    /// was refused or can't be paid for.
    pub(crate) fn deletion_plan(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        pay: &mut Pay,
        signing: Signing,
    ) -> DeletionPlan {
        // In a conversation and in a library every message is sent signed in,
        // and so is what deletes one.
        let signed = |c: &Community| {
            c.is_conversation() || c.channels.get(&channel).is_some_and(|ch| ch.library)
        };
        if around.community().is_none_or(signed) {
            return DeletionPlan::Signed;
        }
        loop {
            let class = match *pay {
                Pay::Control if self.seals_deletions(around, channel) => Class::Control,
                Pay::Send if self.seals_in(around, channel) && around.seen.may_send(channel) => {
                    Class::Send
                }
                Pay::Control | Pay::Send => {
                    *pay = pay.next();
                    continue;
                }
                Pay::Signed if signing == Signing::Never => return DeletionPlan::Ask,
                Pay::Signed => return DeletionPlan::Signed,
            };
            match self.held_plan(around, out, channel, class, 1) {
                Some(true) => return DeletionPlan::Sealed(class),
                Some(false) => *pay = pay.next(),
                None => return DeletionPlan::Wait,
            }
        }
    }

    /// Whether the wallet's tokens are for the rights in force, as far as
    /// this device has replayed (the server may be ahead: its newer
    /// rights are kept, and spent once the replay reaches them), and for
    /// this hour, or right after its turn the one before.
    fn wallet_current(&self, around: &Around<'_>) -> bool {
        around
            .community()
            .is_some_and(|c| c.rights <= self.sealing.rights)
            && self.sealing.ended == self.sealing.numbers.number()
            && (self.sealing.period == tokens::period(around.clock.now)
                || self.of_hour_before(around, self.sealing.period))
    }

    /// Whether `period` is the hour before this one, which only just began,
    /// and this device hasn't asked for this one's tokens nor been due to.
    /// Once it asked, those of the hour before would tell a server that
    /// leaves only this device's fetch unanswered whose texts they pay for.
    fn of_hour_before(&self, around: &Around<'_>, period: u64) -> bool {
        let now = tokens::period(around.clock.now);
        let due = self.sealing.hourly == Some(now)
            && self
                .sealing
                .fetch_at
                .is_some_and(|at| around.clock.now_ms >= at);
        period + 1 == now
            && around.clock.now % tokens::PERIOD_SECONDS < HOUR_BEFORE_SECONDS
            && self.sealing.asked_in != now
            && !due
    }

    /// Whether the server, by the clock it tells, is in the hour this device
    /// is in. Where it isn't, tokens it issues are for another hour, which
    /// this device doesn't take ([`Engine::tokens_came`]), so none are asked
    /// for.
    fn in_servers_hour(&self, around: &Around<'_>) -> bool {
        tokens::period(around.session.server_clock().at(around.clock.now))
            == tokens::period(around.clock.now)
    }

    /// How long `content` is once it is sealed, or a little longer, never less:
    /// a text that takes more tokens than it asked for would go signed in.
    pub(crate) fn sealed_bytes(&self, around: &Around<'_>, content: &pb::Content) -> usize {
        // Keys, times, the signature and what frames them all, at most.
        const REST: usize = 360;
        let head = around.seen.replay.log.last().map_or(0, |e| e.encoded_len());
        let whole = content.encoded_len() + head + SENDER_BYTES + REST;
        padded_len(whole).unwrap_or(MAX_CIPHERTEXT_BYTES) + 64
    }

    /// How a text that takes `count` tokens goes out in `channel`, before it
    /// is sealed. `files`: it carries some, each uploaded sealed; `wake`: whom
    /// it names.
    pub(crate) fn text_plan(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        files: bool,
        wake: Option<&pb::Wake>,
        count: usize,
    ) -> TextPlan {
        if !self.seals_in(around, channel) {
            return TextPlan::Signed;
        }
        let class = if files { Class::SendFiles } else { Class::Send };
        let mention = wake.map(|wake| {
            let all = around
                .community()
                .is_some_and(|c| mentions::needs_all(c, wake))
                && self.may_name_all(around, channel);
            if all {
                (channel, Class::MentionAll)
            } else {
                (0, Class::Mention)
            }
        });
        let texts = (channel, class, count);
        let names = mention.map(|(channel, class)| (channel, class, 1));
        for (channel, class, count) in [Some(texts), names].into_iter().flatten() {
            match self.held_plan(around, out, channel, class, count) {
                Some(true) => {}
                Some(false) => return TextPlan::Signed,
                None => return TextPlan::Wait,
            }
        }
        TextPlan::Sealed { class, mention }
    }

    /// Whether this member may mention everyone in `channel`.
    fn may_name_all(&self, around: &Around<'_>, channel: Id) -> bool {
        around.community().is_some_and(|c| {
            mentions::may_mention_everyone(c, &around.seen.me, channel, around.clock.now)
        })
    }

    /// Whether `count` tokens of `class` for `channel` are held:
    /// `Some(true)` go sealed, `Some(false)` go signed in, `None` wait for
    /// the tokens being fetched.
    fn held_plan(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        class: Class,
        count: usize,
    ) -> Option<bool> {
        if !self.wallet_current(around) {
            self.sealing.clear_wallet();
        }
        // Tokens issued under rights this device's replay hasn't reached
        // are spent only once it does: a server could otherwise give each
        // member a rights value of its own and tell their sealed texts
        // apart by it. Meanwhile texts go signed in.
        if around
            .community()
            .is_some_and(|c| c.rights < self.sealing.rights)
        {
            return Some(false);
        }
        let wallet = &self.sealing.wallet;
        let held = wallet.get(&(channel, class)).map_or(0, Vec::len);
        if held >= count {
            return Some(true);
        }
        let mut missing = (count - held).max(TOP_UP);
        if class == Class::Upload {
            // The number asked for says less of the size that follows.
            missing = missing.next_power_of_two();
        }
        if missing > MAX_BATCHES * tokens::MAX_BATCH {
            return Some(false);
        }
        // An hour's refusal says nothing of the next.
        let asked = self.sealing.period == tokens::period(around.clock.now)
            && self.sealing.unpaid.contains(&(channel, class));
        if asked || self.sealing.withheld || !self.in_servers_hour(around) {
            return Some(false);
        }
        if self.sealing.fetching.is_none() {
            let batches = (0..missing).step_by(tokens::MAX_BATCH);
            let batches = batches.map(|at| (channel, class, missing - at)).collect();
            self.fetch_tokens(around, out, batches);
        }
        None
    }

    /// Whether tokens given out after `rights` and `ended`, in `period`, are
    /// good now as far as this device knows.
    pub(crate) fn good_now(&self, around: &Around<'_>, of: &pb::TokenPayment) -> bool {
        self.not_ended(around, of)
            && (of.period == tokens::period(around.clock.now)
                || self.of_hour_before(around, of.period))
    }

    /// The same, whatever their hour.
    pub(crate) fn not_ended(&self, around: &Around<'_>, of: &pb::TokenPayment) -> bool {
        around.community().is_some_and(|c| c.rights == of.rights)
            && self.sealing.numbers.number() == of.ended
    }

    /// A READ token. `Err(true)` while one is on its way, or it isn't known
    /// yet whether everybody else gets those of the same rights; `Err(false)`
    /// where the server gives this member none.
    pub(crate) fn read_token(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
    ) -> Result<pb::TokenPayment, bool> {
        const READ: (Id, Class) = (0, Class::Read);
        if !self.wallet_current(around) {
            self.sealing.clear_wallet();
        }
        let ahead = around
            .community()
            .is_none_or(|c| c.rights < self.sealing.rights);
        if ahead {
            return Err(true);
        }
        if let Some(token) = self.pay(READ.0, READ.1, 1) {
            return Ok(token);
        }
        let refused = self.sealing.read_refused_ms;
        if refused.is_some_and(|at| around.clock.now_ms < at + READ_REFUSED_MS) {
            return Err(false);
        }
        if self.sealing.fetching.is_none()
            && around.session.signed_in()
            && around.session.member()
            && around.clock.now_ms >= self.sealing.read_asked_ms + READ_EVERY_MS
        {
            self.sealing.read_asked_ms = around.clock.now_ms;
            self.fetch_tokens(around, out, vec![(READ.0, READ.1, FIXED_READ_BATCH)]);
        }
        Err(true)
    }

    /// The hour that files are read in: the server's, as they are read in no
    /// other way where a clock is a little off. By it a server could tell
    /// somebody's reading from everybody else's only as an hour turns, and it
    /// sees what is read with one pass as it is. `None` where the clock is so
    /// far off that the hours differ for longer.
    pub(crate) fn read_hour(&self, around: &Around<'_>) -> Option<u64> {
        let here = around.clock.now;
        let servers = around.session.server_clock().at(here);
        let hour = tokens::period(servers);
        (servers.abs_diff(here) <= READ_CLOCK_OFF_SECONDS || hour == tokens::period(here))
            .then_some(hour)
    }

    /// The pass asked for by itself came, where it is one that everybody else
    /// gets too.
    fn pass_came(
        &mut self,
        around: &Around<'_>,
        key: &[u8; 32],
        blinded: Blinded,
        answer: pb::SendTokens,
    ) {
        let (rights, ended, period) = (answer.rights, answer.ended, answer.period);
        if self.read_hour(around) != Some(period)
            || around.community().is_none_or(|c| rights < c.rights)
            || ended != self.sealing.numbers.number()
        {
            return;
        }
        let Some(issued) = answer.batches.into_iter().next() else {
            return;
        };
        let info = tokens::info(
            around.session.space(),
            Class::Read,
            0,
            (rights, ended),
            period,
        );
        let got = blinded.finish(key, &info, &issued.evaluated, &issued.proof);
        let token = got.ok().and_then(|got| got.into_iter().next());
        // None, or one that could mark who shows it.
        let Some(token) = token else {
            self.sealing.read_refused_ms = Some(around.clock.now_ms);
            return;
        };
        self.pass = Some(pb::TokenPayment {
            rights,
            ended,
            period,
            tokens: vec![pb::SendToken {
                input: token.input.to_vec(),
                output: token.output,
            }],
        });
    }

    /// Announces the files waiting, each sealed where the wallet pays for it.
    pub(crate) fn start_uploads(&mut self, around: &Around<'_>, out: &mut Out) {
        while let Some(upload) = self.sealing.uploads.front() {
            let (channel, count) = (upload.channel, tokens::tokens_for_upload(upload.size));
            let tries = upload.refusals < UPLOAD_REFUSALS && self.seals_in(around, channel);
            let plan = if tries {
                self.held_plan(around, out, 0, Class::Upload, count)
            } else {
                Some(false)
            };
            let Some(seal) = plan else { return };
            let upload = self.sealing.uploads.pop_front().expect("seen above");
            let payment = seal.then(|| self.pay(0, Class::Upload, count)).flatten();
            let request = pb::CreateUpload {
                channel,
                size: upload.size,
                read_hash: upload.read_hash.clone(),
                payment,
                set: upload.set.clone(),
                list: upload.list,
            };
            let pending = Pending::Upload {
                handle: upload.handle,
                sealed: request.payment.is_some().then(|| Box::new(upload)),
            };
            out.ask(pending, Request::CreateUpload(request));
        }
    }

    /// The server refused `upload`'s tokens or, with another `code`, the file
    /// itself: whether it is announced again.
    pub(crate) fn sealed_upload_refused(&mut self, mut upload: Upload, code: ErrorCode) -> bool {
        match code {
            ErrorCode::StaleToken => self.sealing.clear_wallet(),
            ErrorCode::NotPermitted | ErrorCode::Malformed => {}
            _ => return false,
        }
        upload.refusals += 1;
        self.sealing.uploads.push_front(upload);
        true
    }

    /// Queues a file of `size` sealed bytes to announce, and answers its
    /// handle.
    pub(crate) fn new_upload(
        &mut self,
        channel: Id,
        size: u64,
        read_hash: Vec<u8>,
        set: Option<Vec<u8>>,
        list: bool,
    ) -> u64 {
        let handle = self.new_handle();
        self.upload(Upload {
            handle,
            channel,
            size,
            read_hash,
            set: set.unwrap_or_default(),
            list,
            refusals: 0,
        });
        handle
    }

    /// A handle to tell an answer by: no two that wait have one.
    pub(crate) fn new_handle(&mut self) -> u64 {
        self.uploads += 1;
        self.uploads
    }

    pub(crate) fn upload(&mut self, upload: Upload) {
        self.sealing.uploads.push_back(upload);
    }

    /// The files that wait for tokens, which are forgotten.
    pub(crate) fn uploads_dropped(&mut self) -> Vec<u64> {
        let waiting = self.sealing.uploads.drain(..);
        waiting.map(|u| u.handle).collect()
    }

    /// The server took a file; `secret` is empty for one uploaded signed in.
    pub(crate) fn uploaded(&mut self, blob: &[u8], secret: Vec<u8>) {
        if !secret.is_empty() {
            self.sealing.secrets.insert(blob.to_vec(), secret);
        }
    }

    /// The attach secret of each of `files`, empty for one uploaded signed in.
    pub(crate) fn secrets_of(&self, files: &[pb::Attachment]) -> Vec<Vec<u8>> {
        let secret = |f: &pb::Attachment| self.sealing.secrets.get(&f.blob).cloned();
        files
            .iter()
            .map(|f| secret(f).unwrap_or_default())
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn sealing_secret(&mut self, blob: &[u8], secret: Vec<u8>) {
        self.sealing.secrets.insert(blob.to_vec(), secret);
    }

    /// Knows the attach secrets of `files` again, for a message of an earlier
    /// run that is to be sent anew.
    pub(crate) fn keep_secrets(&mut self, files: &[pb::Attachment], secrets: &[Vec<u8>]) {
        for (file, secret) in files.iter().zip(secrets).filter(|(_, s)| !s.is_empty()) {
            let known = &mut self.sealing.secrets;
            known.insert(file.blob.clone(), secret.clone());
        }
    }

    /// A file went with a message, or was given up: its secret, if it was
    /// uploaded sealed, which is forgotten.
    pub(crate) fn secret_done(&mut self, blob: &[u8]) -> Option<Vec<u8>> {
        self.sealing.secrets.remove(blob)
    }

    /// Takes `count` tokens of `class` for `channel`, if the wallet holds
    /// them all.
    pub(crate) fn pay(
        &mut self,
        channel: Id,
        class: Class,
        count: usize,
    ) -> Option<pb::TokenPayment> {
        let held = self.sealing.wallet.get_mut(&(channel, class))?;
        if held.len() < count {
            return None;
        }
        let spent: Vec<Token> = held.drain(..count).collect();
        Some(pb::TokenPayment {
            rights: self.sealing.rights,
            ended: self.sealing.ended,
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
    /// batches a request; one fetch at a time. Answers what is left to ask
    /// for.
    fn fetch_tokens(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        mut batches: Vec<(Id, Class, usize)>,
    ) -> Vec<(Id, Class, usize)> {
        if batches.is_empty() || self.sealing.fetching.is_some() {
            return batches;
        }
        let left = batches.split_off(batches.len().min(MAX_BATCHES));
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
        self.sealing.asked_in = tokens::period(around.clock.now);
        self.sealing.asked_ms = around.clock.now_ms;
        self.sealing.overdue = false;
        out.ask(Pending::Tokens, Request::GetSendTokens(request));
        left
    }

    /// The fixed batches: for texts, of each channel this device may send
    /// sealed in; for deletions, of each it reads; for files and mentions,
    /// wherever it may use them. All whether or not it ever does, so that
    /// fetching says nothing.
    fn fixed_batches(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
        let mut batches = vec![(0, Class::Mention, FIXED_MENTION_BATCH)];
        if around.session.space() == 0 {
            batches.push((0, Class::Read, FIXED_READ_BATCH));
        }
        batches.extend(self.text_batches(around));
        batches.extend(self.rare_batches(around));
        batches
    }

    /// The fixed batches for files, and for mentioning everyone.
    fn rare_batches(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
        let me = around.seen.me;
        let sends: Vec<Id> = around
            .seen
            .text_channel_ids()
            .into_iter()
            .filter(|&ch| self.seals_in(around, ch) && around.seen.may_send(ch))
            .collect();
        let attaches = |&ch: &Id| {
            around.community().is_some_and(|c| {
                c.channel_permissions(&me, ch, around.clock.now)
                    .contains(Permissions::ATTACH_FILES)
            })
        };
        let files: Vec<Id> = sends.iter().copied().filter(attaches).collect();
        let upload = (!files.is_empty()).then_some((0, Class::Upload, FIXED_UPLOAD_BATCH));
        let files = files
            .into_iter()
            .map(|ch| (ch, Class::SendFiles, FIXED_RARE_BATCH));
        let all = sends
            .into_iter()
            .filter(|&ch| self.may_name_all(around, ch));
        files
            .chain(upload)
            .chain(all.map(|ch| (ch, Class::MentionAll, FIXED_RARE_BATCH)))
            .collect()
    }

    fn text_batches(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
        let sends = |&ch: &Id| self.seals_in(around, ch) && around.seen.may_send(ch);
        let reads = around.seen.text_channel_ids();
        let texts = reads.iter().copied().filter(sends);
        let deletions = reads
            .iter()
            .copied()
            .filter(|&ch| self.seals_deletions(around, ch));
        texts
            .map(|ch| (ch, Class::Send, FIXED_BATCH))
            .chain(deletions.map(|ch| (ch, Class::Control, FIXED_CONTROL_BATCH)))
            .collect()
    }

    /// Whether this connection fetches tokens at all.
    fn fetches_tokens(&self, around: &Around<'_>) -> bool {
        let sealing = &self.sealing;
        let on =
            sealing.on && !sealing.refused && around.session.signed_in() && around.session.member();
        on && !around.session.relaying()
            && !around.session.is_reading()
            && around
                .community()
                .map_or(around.session.space() == 0, |c| !c.is_conversation())
    }

    /// Schedules and makes the fixed fetches; called as time passes and
    /// as answers arrive.
    pub(crate) fn sealing_tick(&mut self, around: &Around<'_>, out: &mut Out) {
        if !self.fetches_tokens(around) {
            return;
        }
        if self
            .tokens_overdue_at()
            .is_some_and(|at| around.clock.now_ms >= at)
        {
            // A connection that is gone without a word answers nothing: a
            // text sent on it signed in would have to stay so on the next.
            self.sealing.overdue = true;
            let asked = Pending::TokensOverdue(self.sealing.asked_ms);
            out.ask(asked, Request::GetHead(pb::GetHead::default()));
        }
        let period = tokens::period(around.clock.now);
        if self.sealing.hourly != Some(period) {
            // A random moment in the first minutes of the hour, or soon
            // when the hour's window has passed (a device just online).
            let start = around
                .clock
                .waits_until(period * tokens::PERIOD_SECONDS * 1000);
            let at = if around.clock.now_ms < start + WINDOW_MS {
                start + random_below(WINDOW_MS)
            } else {
                around.clock.now_ms + random_below(WINDOW_MS)
            };
            self.sealing.hourly = Some(period);
            self.sealing.left.clear();
            self.sealing.fetch_at = Some(at.max(around.clock.now_ms));
        } else if !self.sealing.wallet.is_empty()
            && (self.sealing.ended != self.sealing.numbers.number()
                || around
                    .community()
                    .is_some_and(|c| c.rights > self.sealing.rights))
        {
            // Rights narrowed, or the server ended tokens: the wallet is stale. The fixed batches are
            // fetched again once an hour at most, else at the next hour.
            self.sealing.clear_wallet();
            let recent = self
                .sealing
                .rights_fetch_ms
                .is_some_and(|at| around.clock.now_ms < at + RIGHTS_FETCH_EVERY_MS);
            if !recent {
                self.sealing.rights_fetch_ms = Some(around.clock.now_ms);
                self.sealing.left.clear();
                let at = around.clock.now_ms + random_below(WINDOW_MS);
                self.sealing.fetch_at = Some(self.sealing.fetch_at.map_or(at, |f| f.min(at)));
            }
        }
        if self
            .sealing
            .fetch_at
            .is_some_and(|at| around.clock.now_ms >= at)
            && self.sealing.fetching.is_none()
        {
            if !self.in_servers_hour(around) {
                // At another random moment, so that not everyone asks as the
                // server's hour turns.
                self.sealing.asked_in = period;
                self.sealing.left.clear();
                self.sealing.fetch_at = Some(around.clock.now_ms + 1 + random_below(WINDOW_MS));
                return;
            }
            let left = std::mem::take(&mut self.sealing.left);
            let batches: Vec<(Id, Class, usize)> = self
                .fixed_batches(around)
                .into_iter()
                .filter(|b| left.is_empty() || left.contains(b))
                .filter(|&(ch, class, n)| {
                    self.sealing
                        .wallet
                        .get(&(ch, class))
                        .is_none_or(|t| t.len() < n)
                        || !self.wallet_current(around)
                        || self.sealing.period != period
                })
                .collect();
            // The rest follow as each answer comes.
            self.sealing.left = self.fetch_tokens(around, out, batches);
            self.sealing.fetch_at = (!self.sealing.left.is_empty()).then_some(around.clock.now_ms);
        }
    }

    /// When the fetch under way will have taken too long, Unix ms.
    fn tokens_overdue_at(&self) -> Option<u64> {
        let s = &self.sealing;
        (s.fetching.is_some() && !s.overdue).then_some(s.asked_ms + TOKENS_WAIT_MS)
    }

    /// The server answered what it was asked after the tokens asked for at
    /// `asked_ms`: if those still haven't come they aren't waited for, and
    /// count for nothing when they do. Texts in every channel go signed in
    /// until a later fetch brings some.
    pub(crate) fn tokens_unanswered(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        asked_ms: u64,
    ) -> Waiting {
        let s = &self.sealing;
        if !s.overdue || s.asked_ms != asked_ms {
            return Waiting::Stays;
        }
        let Some(asked) = self.sealing.fetching.take() else {
            return Waiting::Stays;
        };
        out.requests
            .retain_pending_requests(|pending| !matches!(pending, Pending::Tokens));
        self.sealing.withheld = true;
        self.fetch_later(around.clock.now_ms);
        self.not_paid(around, asked)
    }

    /// Fetches what is missing again in some minutes, or before if that is
    /// due anyway.
    fn fetch_later(&mut self, now_ms: u64) {
        self.sealing.left.clear();
        let later = now_ms + WINDOW_MS;
        let due = self.sealing.fetch_at.filter(|&at| at > now_ms);
        self.sealing.fetch_at = Some(due.map_or(later, |at| at.min(later)));
    }

    /// When [`Engine::sealing_tick`] next has work, Unix ms. One fetch is
    /// made at a time: the answer to it goes on with the next.
    pub(crate) fn sealing_wakeup(&self, around: &Around<'_>) -> Option<u64> {
        if !self.fetches_tokens(around) {
            return None;
        }
        let next_hour = (tokens::period(around.clock.now) + 1) * tokens::PERIOD_SECONDS * 1000;
        let next_hour = around.clock.waits_until(next_hour);
        let servers_hour = (!self.in_servers_hour(around)).then(|| {
            let at = around.session.server_clock().at(around.clock.now);
            around.clock.now_ms + (tokens::PERIOD_SECONDS - at % tokens::PERIOD_SECONDS) * 1000
        });
        let fetch = self.sealing.fetch_at;
        fetch
            .filter(|_| self.sealing.fetching.is_none())
            .into_iter()
            .chain([next_hour])
            .chain(servers_hour)
            .chain(self.tokens_overdue_at())
            .min()
    }

    /// The tokens asked for came. Only those for this device's own hour
    /// and for rights as new as its log's are taken: a server could
    /// otherwise give one member tokens of another hour than everyone else,
    /// and know their texts by it.
    pub(crate) fn tokens_came(&mut self, around: &Around<'_>, answer: pb::SendTokens) -> Came {
        let Some(asked) = self.sealing.fetching.take() else {
            return Came {
                carry: None,
                waiting: Waiting::Stays,
            };
        };
        let Ok(key) = <[u8; 32]>::try_from(answer.key.as_slice()) else {
            return Came {
                carry: None,
                waiting: self.not_paid(around, asked),
            };
        };
        if self.sealing.key.is_some_and(|k| k != key) {
            // The server gave this device a new token key: its readers will
            // see the change. Tokens under the old one are void.
            self.sealing.clear_wallet();
        }
        self.sealing.key = Some(key);
        let came = |waiting| Came {
            carry: Some(key),
            waiting,
        };
        let mut asked = asked;
        if matches!(asked[..], [(_, Class::Read, _)])
            && let Some((.., blinded)) = asked.pop()
        {
            self.pass_came(around, &key, blinded, answer);
            return came(Waiting::GoOn);
        }
        let this_hour = answer.period == tokens::period(around.clock.now)
            || answer.period == self.sealing.asked_in && self.of_hour_before(around, answer.period);
        if !this_hour && answer.period == self.sealing.asked_in {
            // Asked for before the hour turned, and too late now.
            return came(Waiting::GoOn);
        }
        let rights = around.community().map_or(0, |c| c.rights);
        // The server was told of before this answer came ([`Ended`]).
        let ended = answer.ended != self.sealing.numbers.number();
        if !this_hour || answer.rights < rights || ended {
            self.sealing.clear_wallet();
            self.fetch_later(around.clock.now_ms);
            return came(self.not_paid(around, asked));
        }
        let of = (answer.rights, answer.ended, answer.period);
        if of != (self.sealing.rights, self.sealing.ended, self.sealing.period) {
            self.sealing.clear_wallet();
            self.sealing.rights = answer.rights;
            self.sealing.ended = answer.ended;
            self.sealing.period = answer.period;
        }
        let mut unpaid = Vec::new();
        for ((channel, class, blinded), issued) in asked.into_iter().zip(answer.batches) {
            if issued.evaluated.is_empty() {
                unpaid.push((channel, class));
                continue;
            }
            let space = around.session.space();
            let after = (answer.rights, answer.ended);
            let info = tokens::info(space, class, channel, after, answer.period);
            match blinded.finish(&key, &info, &issued.evaluated, &issued.proof) {
                Ok(got) => {
                    self.sealing.withheld = false;
                    self.sealing.unpaid.remove(&(channel, class));
                    self.sealing
                        .wallet
                        .entry((channel, class))
                        .or_default()
                        .extend(got);
                }
                // A proof that fails is a server not using the key it gave:
                // these tokens could mark their spender.
                Err(_) => unpaid.push((channel, class)),
            }
        }
        // Said last: of several batches alike, one may have been too many.
        self.sealing.unpaid.extend(unpaid);
        came(Waiting::GoOn)
    }

    /// The server refused a token fetch: one that predates sealed sending
    /// is not asked again on this connection; otherwise texts go signed in
    /// until the next fetch.
    pub(crate) fn tokens_refused(&mut self, around: &Around<'_>, code: ErrorCode) -> Waiting {
        let asked = self.sealing.fetching.take().unwrap_or_default();
        if matches!(code, ErrorCode::Malformed | ErrorCode::Unspecified) {
            self.sealing.refused = true;
        }
        self.not_paid(around, asked)
    }

    /// No tokens came for what was `asked`: it goes signed in this hour, or
    /// until a later fetch brings some.
    fn not_paid(&mut self, around: &Around<'_>, asked: Vec<(Id, Class, Blinded)>) -> Waiting {
        let rights = around.community().map_or(0, |c| c.rights);
        let period = tokens::period(around.clock.now);
        let ended = self.sealing.numbers.number();
        if self.sealing.period != period
            || self.sealing.rights < rights
            || self.sealing.ended != ended
        {
            self.sealing.clear_wallet();
            self.sealing.ended = ended;
            self.sealing.period = period;
            self.sealing.rights = self.sealing.rights.max(rights);
        }
        for (channel, class, _) in asked {
            // Files aren't read in another way, so a pass is asked for again.
            if class != Class::Read {
                self.sealing.unpaid.insert((channel, class));
            }
        }
        Waiting::GoOn
    }

    /// A sealed text paid for with tokens of `paid` was refused with `code`:
    /// whether it goes again (its tokens were stale, or it must go signed
    /// in).
    pub(crate) fn sealed_refused(
        &mut self,
        channel: Id,
        paid: &[(Id, Class)],
        code: ErrorCode,
    ) -> bool {
        match code {
            ErrorCode::StaleToken => {
                self.sealing.clear_wallet();
                true
            }
            ErrorCode::SendSignedIn => {
                self.sealing.signed_only.insert(channel, u64::MAX);
                self.sealing.asked_who.insert(channel);
                true
            }
            // Tokens that don't pay (spent, or not for this): sent signed
            // in, where the server says plainly whether it may be sent.
            ErrorCode::NotPermitted | ErrorCode::Malformed => {
                for of in paid {
                    self.sealing.wallet.remove(of);
                    self.sealing.unpaid.insert(*of);
                }
                true
            }
            _ => false,
        }
    }

    /// The sealed deletion at the head of `channel`'s queue was refused
    /// with `code`: whether it goes again, paid for in the next way.
    pub(crate) fn sealed_deletion_refused(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        code: ErrorCode,
    ) -> bool {
        if code == ErrorCode::StaleToken {
            self.sealing.clear_wallet();
            return true;
        }
        let may_send = around.seen.may_send(channel);
        let front = self.queues.get_mut(&channel).and_then(|q| q.front_mut());
        let Some(Outgoing::Text(text)) = front else {
            return false;
        };
        let pay = &mut text.pay;
        match code {
            // The server says it knows who sent it.
            ErrorCode::SendSignedIn => {
                *pay = Pay::Signed;
                true
            }
            // It took nothing back, so it is a text, for those who may send
            // one.
            ErrorCode::AlreadyDone if may_send => {
                *pay = pay.next();
                true
            }
            ErrorCode::NotPermitted | ErrorCode::Malformed => {
                *pay = pay.next();
                true
            }
            _ => false,
        }
    }

    /// A message another member sealed named `key` as its server's token
    /// key: told once when it differs from the one this device was given.
    pub(crate) fn token_key_heard(&mut self, out: &mut Out, key: Option<[u8; 32]>) {
        let (Some(theirs), Some(mine)) = (key, self.sealing.key) else {
            return;
        };
        if theirs != mine
            && self.sealing.told.len() < MAX_OTHER_KEYS_TOLD
            && self.sealing.told.insert(theirs)
        {
            out.tell(Event::Notice(Notice::TrackingSenders));
        }
    }

    /// The server says by which `number` it ended the tokens of before. What
    /// this device holds of them goes at the next tick.
    /// Answers the number that holds now.
    pub(crate) fn tokens_ended(&mut self, around: &Around<'_>, out: &mut Out, number: u64) -> u64 {
        let judged = self.sealing.numbers.told(number, server_now(around));
        self.judged(out, judged);
        self.sealing.numbers.number()
    }

    /// Another member's message, stored at `stored`, names the number they
    /// were told.
    pub(crate) fn tokens_ended_heard(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        number: Option<u64>,
        stored: u64,
    ) {
        let Some(number) = number else {
            return;
        };
        let judged = self
            .sealing
            .numbers
            .heard(number, stored, server_now(around));
        self.judged(out, judged);
    }

    fn judged(&mut self, out: &mut Out, judged: Judged) {
        if judged == Judged::Unfair && !std::mem::replace(&mut self.sealing.numbers_told, true) {
            out.tell(Event::Notice(Notice::TrackingSenders));
        }
    }

    /// Routes a request to the sealed outbox if it is one; gives it back
    /// otherwise.
    pub(crate) fn route_sealed(&mut self, space: u64, id: u64, request: &Request) -> bool {
        let sealed = match request {
            Request::SendMessage(m) => m.payment.is_some(),
            Request::CreateUpload(c) => c.payment.is_some(),
            Request::RemoveUpload(r) => !r.attach_secret.is_empty(),
            _ => false,
        };
        if sealed {
            self.sealing.out.push_back((
                id,
                pb::ClientFrame {
                    request_id: id,
                    space,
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
        self.sealing.withheld = false;
        self.sealing.fetching = None;
        self.sealing.left.clear();
        self.sealing.out.clear();
        self.sealing.signed_only.clear();
        self.sealing.asked_who.clear();
    }

    /// Whether the server's word still keeps texts in `channel` signed in.
    fn held_signed(&self, around: &Around<'_>, channel: Id) -> bool {
        let held = self.sealing.signed_only.get(&channel);
        held.is_some_and(|&until| server_now(around) < until)
    }

    /// The server took a text signed in, in `channel`. Where it had refused
    /// one sent sealed, the log has arrived by now: slow mode or signed
    /// sending there explains it, and one that just ended does for a while
    /// yet. Otherwise the server asked by itself, and the person is told.
    pub(crate) fn signed_taken(&mut self, around: &Around<'_>, out: &mut Out, channel: Id) {
        if !self.sealing.asked_who.remove(&channel) {
            return;
        }
        let Some(c) = around.community().and_then(|c| c.channels.get(&channel)) else {
            return;
        };
        let now = server_now(around);
        let ended = c.signed_until.saturating_add(ENDED_GRACE_SECONDS);
        if c.slowmode_seconds > 0 || c.signed_until > now {
            self.sealing.signed_only.remove(&channel);
        } else if c.signed_until != 0 && ended > now {
            self.sealing.signed_only.insert(channel, ended);
        } else if !std::mem::replace(&mut self.sealing.asked_told, true) {
            out.tell(Event::Notice(Notice::AsksWhoSends));
        }
    }

    /// The community went on at another server, whose tokens and token key
    /// are its own. Members may name the key of the one before for a while.
    pub(crate) fn sealing_moved(&mut self) -> CarriesNone {
        let before = std::mem::take(&mut self.sealing);
        self.sealing.on = before.on;
        self.sealing.told = before.told;
        self.sealing.told.extend(before.key);
        self.sealing.uploads = before.uploads;
        CarriesNone
    }

    /// Signed in on a new connection: posts that failed before say nothing
    /// of the server now, so a text's next failure waits as its first did.
    pub(crate) fn sealing_reached(&mut self) {
        self.sealing.tries.clear();
    }

    /// A sealed message was accepted: its retries are forgotten.
    pub(crate) fn sealed_accepted(&mut self, send_id: &[u8]) {
        self.sealing.tries.remove(send_id);
    }
}

use moose_proto::Message as _;

/// The time by the server's clock, which signed sending ends by.
fn server_now(around: &Around<'_>) -> u64 {
    around.session.server_clock().at(around.clock.now)
}

#[cfg(test)]
mod tests {
    use moose_core::tokens::TokenKey;
    use moose_proto::v1::community_entry::Change;

    use super::*;
    use crate::engine::tests::{T0, engine};
    use crate::names::names_keys::Read;
    use crate::{Engine, Event, Frame, Queued, Reply};

    impl Engine {
        /// How a short text goes out.
        fn sealed_plan(&mut self, channel: Id) -> Option<bool> {
            match self.text_plan(channel, false, None, 1) {
                TextPlan::Sealed { .. } => Some(true),
                TextPlan::Signed => Some(false),
                TextPlan::Wait => None,
            }
        }
    }

    /// A text the server refuses for now is neither given back nor sent at
    /// once: it goes when the wait the server named is over.
    #[test]
    fn a_text_over_the_limit_waits_and_goes_by_itself() {
        let mut r = Read::joined();
        let ch = r.channel;
        let head = r.log().head_sequence;
        r.e.queue_text(ch, Queued::text("hello"));
        let (first, _) = r.send_queued(head).expect("it is sent");
        r.e.events_mut().clear();
        let why = "You're sending a lot. Your message goes in about 1 minute.";
        let refusal = pb::Error {
            code: ErrorCode::RateLimited.into(),
            message: why.into(),
            wait_ms: 60_000,
            ..Default::default()
        };
        let until = r.e.now_ms() + 60_000;
        let sends = |p: &Pending| matches!(p, Pending::Send { .. });
        r.answer(sends, Reply::Error(refusal));
        let (_, events) = r.e.take();
        assert!(
            events.iter().any(|e| matches!(
                e,
                Event::Failed { message, unsent: None, .. } if message == why
            )),
            "{events:?}"
        );
        assert!(r.e.outbox().front(ch).is_some(), "it stays queued");

        // Only what costs nothing may go meanwhile.
        r.e.set_time(until - 1);
        assert!(r.send_queued(head).is_none_or(|(m, _)| m.control));
        assert_eq!(r.e.slots()[&ch].turn_at(), Some(until));

        r.e.tick(until);
        let (again, _) = r.send_queued(head).expect("it goes by itself");
        assert_eq!(again.send_id, first.send_id);
    }

    /// A headline costs more than its bytes, and the app asks for that many.
    #[test]
    fn a_headline_asks_for_the_tokens_it_needs() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let (ch, rights) = (r.channel, r.log().rights);
        let head = r.log().head_sequence;
        let closed = pb::Content {
            kind: Some(pb::content::Kind::PostState(pb::PostState {
                target: 7,
                ..Default::default()
            })),
        };
        let post = crate::ThreadRef {
            id: 7,
            hash: [0; 32],
        };
        let bytes = r.e.sealed_bytes(&closed);
        r.e.outbox_mut()
            .queue_mut(ch)
            .push_back(Outgoing::Text(Queued::placed(closed, Some(post))));
        assert!(r.send_queued(head).is_none(), "it waits for tokens");
        let asked = r.e.outbox().sealing.fetching.as_ref().expect("it asked");
        let [(of, Class::Send, blinded)] = &asked[..] else {
            panic!("one batch for its texts");
        };
        let needs = tokens::tokens_for_message(bytes, true);
        assert_eq!((*of, blinded.blinded.len()), (ch, needs));

        answer(&mut r, &key, hour, rights);
        assert!(r.send_queued(head).is_none(), "nothing goes signed in");
        let posted = r.e.take_sealed().pop().expect("it goes sealed").1;
        let frame = pb::ClientFrame::decode(posted.as_slice()).unwrap();
        let Some(Request::SendMessage(sent)) = frame.request else {
            panic!("no text");
        };
        assert!(sent.headline);
        let takes = tokens::tokens_for_message(sent.envelope.len(), true);
        assert_eq!(sent.payment.map(|p| p.tokens.len()), Some(takes));
    }

    /// Sends `text` sealed, and has the server take it only signed in.
    fn refused_as_sealed(r: &mut Read, text: &str) {
        let (ch, head) = (r.channel, r.log().head_sequence);
        r.e.queue_text(ch, Queued::text(text));
        assert!(r.send_queued(head).is_none(), "it goes sealed");
        assert_eq!(r.e.take_sealed().len(), 1);
        let refusal = pb::Error {
            code: ErrorCode::SendSignedIn.into(),
            ..Default::default()
        };
        let sends = |p: &Pending| matches!(p, Pending::Send { .. });
        r.answer(sends, Reply::Error(refusal));
        // It waits until the log has been read, which may explain this.
        assert!(r.send_queued(head).is_none(), "it went before the log");
        read_no_entries(r);
    }

    /// The server's log holds nothing this device hasn't read.
    fn read_no_entries(r: &mut Read) {
        let fetch = |p: &Pending| matches!(p, Pending::Entries);
        r.answer(fetch, Reply::Entries(pb::Entries::default()));
    }

    /// Takes the text that waits as message `id`, sent signed in: how often
    /// the person is told that the server asks who sends.
    fn taken_signed(r: &mut Read, id: u64) -> usize {
        let head = r.log().head_sequence;
        assert!(r.send_queued(head).is_some(), "it goes signed in");
        r.accept(id, r.e.now());
        let (_, events) = r.e.take();
        let told = |e: &&Event| matches!(e, Event::Notice(Notice::AsksWhoSends));
        events.iter().filter(told).count()
    }

    fn signed_sending(r: &mut Read, until: u64) {
        let by = r.owner_key();
        let channel = r.channel;
        let edit = pb::EditChannel {
            channel,
            signed_until: Some(until),
            ..Default::default()
        };
        r.write(&by, Change::EditChannel(edit), None);
    }

    #[test]
    fn a_server_that_asks_by_itself_is_named() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour, rights);

        refused_as_sealed(&mut r, "one");
        assert_eq!(taken_signed(&mut r, 100), 1);
        assert_eq!(r.e.sealed_plan(ch), Some(false), "it keeps to that");
        // Once in a run, over connections too.
        r.e.outbox_mut().sealing_disconnected();
        refused_as_sealed(&mut r, "two");
        assert_eq!(taken_signed(&mut r, 101), 0);
    }

    /// The refusal may come before the entry that explains it, and after
    /// signed sending ended by this device's view of the server's clock.
    #[test]
    fn a_server_that_asks_as_the_log_does_is_not_named() {
        let key = TokenKey::generate();
        for ends_in in [3600, 10] {
            let (mut r, hour) = sender(1800);
            let (ch, rights) = (r.channel, r.log().rights);
            assert_eq!(r.e.sealed_plan(ch), None);
            answer(&mut r, &key, hour, rights);
            let until = r.e.now() + ends_in;
            let (head, now) = (r.log().head_sequence, r.e.now_ms());
            r.e.queue_text(ch, Queued::text("one"));
            assert!(r.send_queued(head).is_none(), "it goes sealed");
            r.e.take_sealed();
            signed_sending(&mut r, until);
            r.e.set_time(now + 20_000);
            let refusal = pb::Error {
                code: ErrorCode::SendSignedIn.into(),
                ..Default::default()
            };
            let sends = |p: &Pending| matches!(p, Pending::Send { .. });
            r.answer(sends, Reply::Error(refusal));
            read_no_entries(&mut r);
            // Somebody turned it on, so the writer is asked first.
            assert!(r.send_queued(head).is_none(), "ends in {ends_in}");
            let now = r.e.now_ms();
            r.e.send_signed(ch, now);
            assert_eq!(taken_signed(&mut r, 100), 0, "ends in {ends_in}");
        }
    }

    /// Queues `text` to go sealed, and gives its channel with the log's head.
    fn queued_sealed(r: &mut Read, key: &TokenKey, hour: u64, text: &str) -> (Id, u64) {
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(r, key, hour, rights);
        let head = r.log().head_sequence;
        r.e.queue_text(ch, Queued::text(text));
        assert!(r.send_queued(head).is_none(), "it goes sealed");
        (ch, head)
    }

    /// A text written before signed sending came on goes signed in only as
    /// its writer says so, also after a restart. One written since goes.
    #[test]
    fn a_text_waiting_as_signed_sending_comes_on_asks_first() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let (ch, _) = queued_sealed(&mut r, &key, hour, "before");
        r.e.take_sealed();
        let until = r.e.now() + 3600;
        signed_sending(&mut r, until);
        // The one on its way is the server's to answer.
        assert!(r.e.held_for_signed(ch).is_empty());
        let refusal = pb::Error {
            code: ErrorCode::SendSignedIn.into(),
            ..Default::default()
        };
        let sends = |p: &Pending| matches!(p, Pending::Send { .. });
        r.answer(sends, Reply::Error(refusal));
        read_no_entries(&mut r);
        let head = r.log().head_sequence;
        assert!(r.send_queued(head).is_none(), "it asks");
        let held = r.e.held_for_signed(ch);
        assert_eq!(held.len(), 1);

        // One written since doesn't wait behind it.
        r.e.queue_text(ch, Queued::text("since"));
        let (_, opened) = r.send_queued(head).unwrap();
        assert!(matches!(
            opened.content.kind,
            Some(pb::content::Kind::Text(t)) if t.body == "since"
        ));
        r.accept(100, r.e.now());
        assert!(r.send_queued(head).is_none(), "it still asks");

        let now = r.e.now_ms();
        r.e.send_signed(ch, now);
        assert!(r.e.held_for_signed(ch).is_empty());
        assert!(r.send_queued(head).is_some());
    }

    #[test]
    fn keeping_what_waits_gives_the_messages_back_and_sends_nothing() {
        let (mut r, _) = sender(1800);
        let ch = r.channel;
        let until = r.e.now() + 3600;
        signed_sending(&mut r, until);
        let head = r.log().head_sequence;
        let text = Queued {
            saw_signed: Some(false),
            ..Queued::text("before")
        };
        let send_id = text.send_id;
        r.e.queue_text(ch, text);
        assert!(r.send_queued(head).is_none(), "it asks");
        let now = r.e.now_ms();
        assert_eq!(r.e.keep_for_signed(ch, now), [send_id]);
        // The app takes it into a field.
        assert!(r.e.take_back(&send_id).is_some());
        assert!(r.e.held_for_signed(ch).is_empty());
        assert!(r.send_queued(head).is_none());
    }

    #[test]
    fn a_text_kept_back_is_still_kept_back_when_restored() {
        let text = Queued {
            saw_signed: Some(false),
            ..Queued::text("later")
        };
        let restored = Queued::restored(text.saved(), text.send_id);
        assert_eq!(restored.saw_signed, Some(false));
        let agreed = Queued {
            saw_signed: Some(true),
            ..Queued::text("later")
        };
        let restored = Queued::restored(agreed.saved(), agreed.send_id);
        assert_eq!(restored.saw_signed, Some(true));
    }

    #[test]
    fn what_waits_for_signed_sending_goes_sealed_once_it_ends() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let ch = r.channel;
        let until = r.e.now() + 60;
        signed_sending(&mut r, until);
        let head = r.log().head_sequence;
        r.e.queue_text(
            ch,
            Queued {
                saw_signed: Some(false),
                ..Queued::text("before")
            },
        );
        assert!(r.send_queued(head).is_none(), "it asks");
        assert_eq!(r.e.held_for_signed(ch).len(), 1);
        at(&mut r, hour, 1800 + 61);
        assert!(r.e.held_for_signed(ch).is_empty());
        let rights = r.log().rights;
        assert!(r.send_queued(head).is_none(), "it goes sealed");
        answer(&mut r, &key, hour, rights);
        assert!(r.send_queued(head).is_none());
        assert_eq!(r.e.take_sealed().len(), 1);
    }

    /// While signed sending is on, by the server's clock, texts don't go
    /// sealed and no tokens are asked for them; after, they do again.
    #[test]
    fn signed_sending_in_the_log_keeps_texts_signed_in_until_it_ends() {
        let (mut r, _) = sender(1800);
        let ch = r.channel;
        let now = r.e.now();
        signed_sending(&mut r, now + 60);
        assert_eq!(r.e.sealed_plan(ch), Some(false));
        // The server's clock is what it ends by.
        r.e.hear_server_clock(now + 120, now);
        assert_ne!(r.e.sealed_plan(ch), Some(false));
    }

    /// Answers the fetch under way with tokens for `period`.
    fn answer(r: &mut Read, key: &TokenKey, period: u64, rights: u64) {
        let asked = r.e.outbox().sealing.fetching.as_ref().expect("it asked");
        let batches = asked.iter().map(|(channel, class, blinded)| {
            let info = tokens::info(r.e.space(), *class, *channel, (rights, 0), period);
            let issued = key.issue(&info, &blinded.blinded).unwrap();
            pb::IssuedTokens {
                evaluated: issued.evaluated,
                proof: issued.proof,
            }
        });
        let answer = pb::SendTokens {
            key: key.public().to_vec(),
            rights,
            ended: 0,
            period,
            batches: batches.collect(),
        };
        r.e.tokens_came(answer);
    }

    /// Someone who sends sealed, at `seconds` past the hour this gives too.
    fn sender(seconds: u64) -> (Read, u64) {
        let mut r = Read::joined();
        r.e.outbox_mut().sealing.on = true;
        let hour = tokens::period(r.e.now()) + 1;
        at(&mut r, hour, seconds);
        (r, hour)
    }

    fn at(r: &mut Read, hour: u64, seconds: u64) {
        r.e.set_time((hour * tokens::PERIOD_SECONDS + seconds) * 1000);
    }

    /// Of 5,000 apps that hear of one entry at the same moment, none asks for
    /// more than its share of the server at once.
    #[test]
    fn after_an_entry_that_ends_tokens_apps_ask_for_new_ones_over_five_minutes() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour, rights);
        let by = r.owner_key();
        let empty = pb::SetCommunity::default();
        r.write(&by, Change::SetCommunity(empty), None);
        let (wallet, asks) = (
            r.e.outbox().sealing.wallet.clone(),
            r.e.outbox().sealing.fetch_at,
        );
        let mut a_minute = [0; 5];
        for _ in 0..5_000 {
            r.e.outbox_mut().sealing.hourly = Some(hour);
            r.e.outbox_mut().sealing.wallet = wallet.clone();
            (
                r.e.outbox_mut().sealing.fetch_at,
                r.e.outbox_mut().sealing.rights_fetch_ms,
            ) = (None, None);
            r.e.outbox_mut().sealing.fetching = None;
            r.e.sealing_tick();
            // One whose moment is this very one has asked already.
            let at = r.e.outbox().sealing.fetch_at;
            let after = at.map_or(0, |at| at - r.e.now_ms());
            assert!(at.is_some() || r.e.outbox().sealing.fetching.is_some());
            a_minute[usize::try_from(after / 60_000).unwrap()] += 1;
        }
        let even = |n: &i32| (850..1150).contains(n);
        assert!(a_minute.iter().all(even), "{a_minute:?} {asks:?}");
    }

    /// What a file is asked for with by a device whose clock is `seconds` past
    /// an hour and the server's `ahead` of it; the server answers with a pass
    /// of its own hour, where it is asked.
    fn pass_where_the_server_is(ahead: i64, seconds: u64) -> crate::ReadPass {
        let key = TokenKey::generate();
        let (mut r, _) = sender(seconds);
        let (rights, now, now_ms) = (r.log().rights, r.e.now(), r.e.now_ms());
        let servers = now.saturating_add_signed(ahead);
        let hour = tokens::period(servers);
        r.e.hear_server_clock(servers, now);
        let first = r.e.read_pass(now_ms);
        if first != crate::ReadPass::Coming {
            return first;
        }
        answer(&mut r, &key, hour, rights);
        r.e.read_pass(now_ms)
    }

    /// Files open though a device's clock is a few minutes off and the hour
    /// turns; a clock further off is named as what is wrong.
    #[test]
    fn files_are_read_by_the_servers_hour() {
        use crate::ReadPass;
        let ready = |pass: ReadPass| matches!(pass, ReadPass::Ready(_));
        assert!(ready(pass_where_the_server_is(0, 1800)));
        assert!(ready(pass_where_the_server_is(-120, 60)), "fast");
        assert!(ready(pass_where_the_server_is(120, 3540)), "slow");
        assert!(ready(pass_where_the_server_is(1200, 60)), "the same hour");
        let hours_off = pass_where_the_server_is(7200, 1800);
        assert_eq!(hours_off, ReadPass::ClockOff);
    }

    #[test]
    fn only_tokens_of_this_devices_hour_are_taken() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour - 1, rights);
        assert_eq!(r.e.sealed_plan(ch), Some(false));
        assert!(r.e.outbox().sealing.fetching.is_none(), "it asks later");

        // The next hour starts anew.
        at(&mut r, hour + 1, 0);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour + 1, rights);
        assert_eq!(r.e.sealed_plan(ch), Some(true));

        // Those are spent until every device has asked for new ones.
        at(&mut r, hour + 2, HOUR_BEFORE_SECONDS - 1);
        assert_eq!(r.e.sealed_plan(ch), Some(true));
        at(&mut r, hour + 2, HOUR_BEFORE_SECONDS);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour + 3, rights);
        assert_eq!(r.e.sealed_plan(ch), Some(false));
    }

    #[test]
    fn tokens_on_their_way_at_the_turn_of_the_hour_are_taken() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(3599);
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        at(&mut r, hour + 1, 1);
        answer(&mut r, &key, hour, rights);
        assert_eq!(r.e.sealed_plan(ch), Some(true));

        // Asked for after it, those of the hour before aren't.
        let (mut r, hour) = sender(1);
        assert_eq!(r.e.sealed_plan(r.channel), None);
        answer(&mut r, &key, hour - 1, rights);
        assert_eq!(r.e.sealed_plan(r.channel), Some(false));
    }

    /// Someone who sends sealed and holds tokens, as the next hour starts;
    /// they are due to ask for new ones 100 s into it.
    fn holds_tokens_as_the_hour_turns(key: &TokenKey) -> (Read, u64) {
        let (mut r, hour) = sender(1800);
        let rights = r.log().rights;
        assert_eq!(r.e.sealed_plan(r.channel), None);
        answer(&mut r, key, hour, rights);
        at(&mut r, hour + 1, 0);
        r.e.outbox_mut().sealing.hourly = Some(hour + 1);
        r.e.outbox_mut().sealing.fetch_at = Some(r.e.now_ms() + 100_000);
        (r, hour + 1)
    }

    #[test]
    fn tokens_of_the_hour_before_end_as_new_ones_are_asked_for() {
        let key = TokenKey::generate();
        let (mut r, hour) = holds_tokens_as_the_hour_turns(&key);
        let ch = r.channel;
        r.e.tick((hour * tokens::PERIOD_SECONDS + 99) * 1000);
        assert_eq!(r.e.sealed_plan(ch), Some(true));
        r.e.tick((hour * tokens::PERIOD_SECONDS + 100) * 1000);
        assert!(r.e.outbox().sealing.fetching.is_some());
        // The server doesn't answer this one.
        for seconds in [100, 298] {
            at(&mut r, hour, seconds);
            assert_eq!(r.e.sealed_plan(ch), None, "at {seconds} s");
        }

        // Nor does it help to tell one device that it is another hour there.
        let (mut r, hour) = holds_tokens_as_the_hour_turns(&key);
        let ch = r.channel;
        at(&mut r, hour, 99);
        r.e.hear_server_clock(r.e.now() - 600, r.e.now());
        assert_eq!(r.e.sealed_plan(ch), Some(true));
        at(&mut r, hour, 100);
        assert_eq!(r.e.sealed_plan(ch), Some(false), "before a tick");
        let (mut r, hour) = holds_tokens_as_the_hour_turns(&key);
        r.e.hear_server_clock(r.e.now() - 600, r.e.now());
        r.e.tick((hour * tokens::PERIOD_SECONDS + 100) * 1000);
        assert!(r.e.sealing_wakeup().is_some_and(|at| at > r.e.now_ms()));
        assert_eq!(r.e.sealed_plan(ch), Some(false), "after one");
    }

    #[test]
    fn tokens_too_late_for_their_hour_are_asked_for_again() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(3599);
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        // Those of the new hour are due before they come.
        at(&mut r, hour + 1, 2);
        r.e.outbox_mut().sealing.hourly = Some(hour + 1);
        r.e.outbox_mut().sealing.fetch_at = Some(r.e.now_ms());
        answer(&mut r, &key, hour, rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour + 1, rights);
        assert_eq!(r.e.sealed_plan(ch), Some(true));
    }

    #[test]
    fn no_tokens_are_asked_for_while_the_server_is_in_another_hour() {
        let (mut r, _) = sender(3500);
        r.e.set_signed_in(true);
        r.e.set_member(true);
        let now = r.e.now();
        r.e.hear_server_clock(now + 200, now);
        assert_eq!(r.e.sealed_plan(r.channel), Some(false));
        assert!(r.e.outbox().sealing.fetching.is_none());
        assert_eq!(r.e.sealing_wakeup(), Some(r.e.now_ms() + 100_000));
        // A clock that is behind: at the server's hour.
        r.e.hear_server_clock(now - 3550, now);
        assert_eq!(r.e.sealing_wakeup(), Some(r.e.now_ms() + 50_000));
    }

    #[test]
    fn a_text_waits_for_no_tokens_that_are_no_use() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let ch = r.channel;
        // For rights older than the log's.
        r.e.community_mut().as_mut().unwrap().rights = 7;
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour, 6);
        assert_eq!(r.e.sealed_plan(ch), Some(false));

        // Refused, before any came.
        let (mut r, _) = sender(1800);
        assert_eq!(r.e.sealed_plan(ch), None);
        r.e.tokens_refused(ErrorCode::Unavailable);
        assert_eq!(r.e.sealed_plan(ch), Some(false));
    }

    /// The server answers the request on its way for which `is` holds.
    fn hears(r: &mut Read, is: impl Fn(&Pending) -> bool, reply: Reply) {
        let sent =
            r.e.inflight_requests()
                .iter()
                .find(|(_, (pending, _))| is(pending));
        let id = *sent.expect("it was asked").0;
        let response = pb::Response {
            request_id: id,
            result: Some(reply),
        };
        let frame = pb::ServerFrame {
            frame: Some(Frame::Response(response)),
            space: 0,
        };
        r.e.receive(&frame.encode_to_vec(), r.e.now_ms()).unwrap();
    }

    #[test]
    fn a_text_stops_waiting_for_tokens_the_server_leaves_out() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let another = pb::CreateChannel {
            name: "random".into(),
            kind: pb::ChannelKind::Text as i32,
            ..Default::default()
        };
        let by = r.owner_key();
        r.write(&by, Change::CreateChannel(another), None);
        let random = r.log().head_sequence;
        let (ch, rights) = (r.channel, r.log().rights);
        // Nothing else is due.
        r.e.outbox_mut().sealing.hourly = Some(hour);
        assert_eq!(r.e.sealed_plan(ch), None);
        r.e.tick(r.e.now_ms());
        let asked = r.e.now_ms();
        let tokens = |r: &Read| {
            let mut sent = r.e.inflight_requests().iter();
            sent.find(|(_, (p, _))| matches!(p, Pending::Tokens))
                .map(|(id, _)| *id)
        };
        let id = tokens(&r).expect("it asked");
        assert_eq!(r.e.sealing_wakeup(), Some(asked + TOKENS_WAIT_MS));

        // The connection may be gone: the server is asked something else.
        r.e.tick(asked + TOKENS_WAIT_MS);
        assert!(r.e.sealing_wakeup().is_some_and(|at| at > r.e.now_ms()));
        assert_eq!(r.e.sealed_plan(ch), None);
        let overdue = |p: &Pending| matches!(p, Pending::TokensOverdue(_));
        hears(&mut r, overdue, Reply::Head(pb::Head::default()));
        assert_eq!(r.e.sealed_plan(ch), Some(false));

        // What comes for it now is dropped, and no other channel waits.
        assert_eq!(tokens(&r), None, "request {id} is forgotten");
        assert_eq!(r.e.sealed_plan(random), Some(false), "nor another");

        // Nor in the next hour, while it asks again.
        at(&mut r, hour + 1, 600);
        assert_eq!(r.e.sealed_plan(random), Some(false), "an hour on");
        r.e.tick(r.e.now_ms());
        r.e.tick(r.e.now_ms() + WINDOW_MS);
        assert!(r.e.outbox().sealing.fetching.is_some());
        assert_eq!(r.e.sealed_plan(ch), Some(false), "without waiting");

        // Once tokens come it sends sealed, and waits for them again.
        answer(&mut r, &key, hour + 1, rights);
        assert_eq!(r.e.sealed_plan(ch), Some(true));
        r.e.outbox_mut().sealing.wallet.clear();
        assert_eq!(r.e.sealed_plan(random), None);

        // What one connection left out says nothing of the next.
        r.e.outbox_mut().sealing.withheld = true;
        r.e.outbox_mut().sealing_disconnected();
        assert_eq!(r.e.sealed_plan(random), None);
    }

    /// The batches of the fetch under way: channel, class and count.
    fn fetched(r: &Read) -> Vec<(Id, Class, usize)> {
        let asked = r.e.outbox().sealing.fetching.as_ref().expect("it asked");
        let batch =
            |(channel, class, b): &(Id, Class, Blinded)| (*channel, *class, b.blinded.len());
        asked.iter().map(batch).collect()
    }

    /// Answers the fetch under way with no token in any batch.
    fn answer_with_none(r: &mut Read, key: &TokenKey, period: u64, rights: u64) {
        let asked = r.e.outbox().sealing.fetching.as_ref().expect("it asked");
        let batches = asked.iter().map(|_| pb::IssuedTokens::default()).collect();
        r.e.tokens_came(pb::SendTokens {
            key: key.public().to_vec(),
            rights,
            ended: 0,
            period,
            batches,
        });
    }

    #[test]
    fn a_channel_out_of_tokens_is_topped_up_and_goes_signed_in_where_none_come() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour, rights);
        assert!(
            r.e.outbox_mut().pay(ch, Class::Send, TOP_UP).is_some(),
            "all it holds"
        );
        assert!(r.e.outbox_mut().pay(ch, Class::Send, 1).is_none());

        assert_eq!(r.e.sealed_plan(ch), None);
        assert_eq!(fetched(&r), [(ch, Class::Send, TOP_UP)]);
        answer_with_none(&mut r, &key, hour, rights);
        assert_eq!(r.e.sealed_plan(ch), Some(false));
        assert!(r.e.outbox().sealing.fetching.is_none(), "not asked again");
    }

    /// The files announced since the last call, and whether each goes sealed.
    fn announced(r: &mut Read) -> Vec<bool> {
        let posted =
            r.e.take_sealed().into_iter().filter_map(|(_, frame)| {
                pb::ClientFrame::decode(frame.as_slice()).unwrap().request
            });
        let mut requests: Vec<Request> = posted.collect();
        requests.extend(r.requests().into_iter().map(|(_, request)| request));
        let uploads = requests.into_iter().filter_map(|request| match request {
            Request::CreateUpload(c) => Some(c.payment.is_some()),
            _ => None,
        });
        uploads.collect()
    }

    /// A file of `r`'s waiting to be announced, with the hour's fixed batches
    /// done with.
    fn file_waiting(seconds: u64) -> (Read, u64) {
        let (mut r, hour) = sender(seconds);
        r.e.outbox_mut().sealing.hourly = Some(hour);
        r.e.outbox_mut().upload(Upload {
            handle: 1,
            channel: r.channel,
            size: 10,
            read_hash: vec![1; 32],
            set: Vec::new(),
            list: false,
            refusals: 0,
        });
        (r, hour)
    }

    fn refuse_upload(r: &mut Read, code: ErrorCode) {
        let error = pb::Error {
            code: code.into(),
            ..Default::default()
        };
        r.answer(|p| matches!(p, Pending::Upload { .. }), Reply::Error(error));
    }

    /// The files the app was told are refused, and hasn't taken yet.
    fn refused_uploads(r: &Read) -> usize {
        let told = r.e.events().iter();
        told.filter(|e| matches!(e, Event::UploadRefused { .. }))
            .count()
    }

    /// A sealed upload would take no set, and a text nobody could be told of.
    #[test]
    fn uploads_to_a_library_go_signed_in() {
        let (mut r, hour) = sender(1800);
        r.e.outbox_mut().sealing.hourly = Some(hour);
        let by = r.owner_key();
        let downloads = pb::CreateChannel {
            kind: pb::ChannelKind::Text.into(),
            name: "downloads".into(),
            library: true,
            ..Default::default()
        };
        r.write(&by, Change::CreateChannel(downloads), None);
        let all = r.log().channels.iter();
        let library = all.clone().find(|(_, c)| c.library);
        let library = *library.expect("it was made").0;
        assert!(!r.e.seals_in(library));
        assert!(r.e.seals_in(r.channel), "text channels go on as they did");
        r.requests();
        let now = r.e.now_ms();
        r.e.create_upload(library, 10, vec![1; 32], Some(vec![2; 16]), true, now);
        assert!(r.e.take_sealed().is_empty());
        let sent: Vec<_> = (r.requests().into_iter())
            .filter_map(|(_, request)| match request {
                Request::CreateUpload(c) => Some((c.payment, c.set, c.list)),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [(None, vec![2; 16], true)]);
    }

    #[test]
    fn a_file_whose_tokens_are_refused_is_announced_again_and_then_signed_in() {
        let key = TokenKey::generate();
        for code in [
            ErrorCode::StaleToken,
            ErrorCode::NotPermitted,
            ErrorCode::Malformed,
        ] {
            let (mut r, hour) = file_waiting(1800);
            let rights = r.log().rights;
            r.e.pump();
            assert_eq!(announced(&mut r), [] as [bool; 0], "it waits for tokens");
            answer(&mut r, &key, hour, rights);
            r.e.pump();
            assert_eq!(announced(&mut r), [true]);

            refuse_upload(&mut r, code);
            if code == ErrorCode::StaleToken {
                // All the wallet held is void: new ones are fetched.
                assert_eq!(announced(&mut r), [] as [bool; 0]);
                answer(&mut r, &key, hour, rights);
                r.e.pump();
            }
            assert_eq!(announced(&mut r), [true], "{code:?}");

            refuse_upload(&mut r, code);
            assert_eq!(refused_uploads(&r), 0);
            assert_eq!(announced(&mut r), [false], "{code:?}, twice");
            refuse_upload(&mut r, code);
            assert_eq!(refused_uploads(&r), 1, "{code:?}, signed in");
            assert_eq!(announced(&mut r), [] as [bool; 0]);
        }

        // Refused for what it is, it isn't announced again.
        let (mut r, hour) = file_waiting(1800);
        let rights = r.log().rights;
        r.e.pump();
        answer(&mut r, &key, hour, rights);
        r.e.pump();
        assert_eq!(announced(&mut r), [true]);
        refuse_upload(&mut r, ErrorCode::NotFound);
        assert_eq!(refused_uploads(&r), 1);
        assert_eq!(announced(&mut r), [] as [bool; 0]);
        assert!(!r.e.outbox().sealing.wallet.is_empty());
    }

    /// A file announced sealed: the request id it was posted under.
    fn posted_file(key: &TokenKey) -> (Read, u64) {
        let (mut r, hour) = file_waiting(1800);
        let rights = r.log().rights;
        r.e.pump();
        answer(&mut r, key, hour, rights);
        r.e.pump();
        let posted = r.e.take_sealed();
        assert_eq!(posted.len(), 1);
        (r, posted[0].0)
    }

    #[test]
    fn a_post_that_failed_goes_again_ever_later_with_the_same_tokens() {
        let (mut r, mut id) = posted_file(&TokenKey::generate());
        let first = r.e.inflight_requests()[&id].1.clone();
        r.e.clear_queued_requests();
        for seconds in [4, 8, 16, 32, 60, 60] {
            let now = r.e.now_ms();
            r.e.sealed_unposted(id, now);
            let queued = r.e.queued_requests().iter();
            let again: Vec<_> = queued
                .filter(|(_, p, _)| matches!(p, Pending::Upload { .. }))
                .map(|(at, _, request)| (*at - now, request.clone()))
                .collect();
            assert_eq!(again, [(seconds * 1000, first.clone())]);
            r.e.tick(now + seconds * 1000 - 1);
            assert!(r.e.take_sealed().is_empty());
            r.e.tick(now + seconds * 1000);
            let posted = r.e.take_sealed();
            assert_eq!(posted.len(), 1);
            id = posted[0].0;
        }
        // One answered for an unknown request changes nothing.
        r.e.sealed_unposted(id + 100, r.e.now_ms());
        assert!(r.e.queued_requests().is_empty());
    }

    /// A sealed text of `channel`'s, as one in flight is kept.
    fn in_flight(r: &mut Read, channel: Id, emptied: bool) -> u64 {
        let id = r.e.allocate_request_id();
        let pending = Pending::Send {
            channel,
            slot: channel,
            send_id: vec![7; 16],
            hash: [0; 32],
            paid: vec![(channel, Class::Send)],
            repeat: false,
            emptied,
            names_key: None,
        };
        let request = pb::SendMessage {
            channel,
            send_id: vec![7; 16],
            payment: Some(pb::TokenPayment::default()),
            ..Default::default()
        };
        r.e.insert_inflight_request(id, pending, Request::SendMessage(request));
        id
    }

    /// The slots whose commits are asked for and not yet sent, in that order.
    fn synced(r: &Read) -> Vec<Id> {
        let queued = r.e.queued_requests().iter();
        let slots = queued.filter_map(|(_, p, _)| match p {
            Pending::Commits { slot, .. } => Some(*slot),
            _ => None,
        });
        slots.collect()
    }

    /// What was sent and what waits to be.
    fn asked_of_slots(r: &mut Read) -> (usize, usize) {
        let sent = r.requests().into_iter();
        let mut sends = sent.filter(|(_, q)| matches!(q, Request::SendMessage(_)));
        let commits = r.e.inflight_requests().values();
        let commits = commits.filter(|(p, _)| matches!(p, Pending::Commits { .. }));
        (sends.by_ref().count(), commits.count())
    }

    #[test]
    fn a_failed_post_of_a_text_taken_back_since_leaves_its_slot_to_go_on() {
        let (mut r, _) = sender(1800);
        let ch = r.channel;
        // An edit whose words are gone says nothing any more.
        let mut text = Queued::text("gone");
        text.content.kind = None;
        r.e.outbox_mut()
            .queue_mut(ch)
            .push_back(Outgoing::Text(text));
        *r.e.slots_mut().entry(ch).or_default().busy_mut() = true;
        let id = in_flight(&mut r, ch, false);
        r.e.take();
        r.e.clear_queued_requests();
        r.e.sealed_unposted(id, r.e.now_ms());
        assert!(r.e.outbox().sealing.tries.is_empty(), "not tried again");
        assert_eq!(asked_of_slots(&mut r), (0, 1), "its slot is synced");

        // One already emptied goes again.
        let id = in_flight(&mut r, ch, true);
        r.e.sealed_unposted(id, r.e.now_ms());
        assert_eq!(r.e.outbox().sealing.tries.get(&vec![7; 16]), Some(&1));
        assert_eq!(asked_of_slots(&mut r), (0, 1), "nothing more is asked");
    }

    #[test]
    fn with_no_sealed_path_a_text_and_a_file_go_signed_in_at_once() {
        let key = TokenKey::generate();
        let (mut r, hour) = sender(1800);
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour, rights);
        *r.e.slots_mut().entry(ch).or_default().busy_mut() = true;
        let id = in_flight(&mut r, ch, false);
        r.e.clear_queued_requests();
        r.e.sealed_not_served(id, r.e.now_ms());
        assert!(r.e.outbox().sealing.wallet.is_empty());
        assert_eq!(r.e.sealed_plan(ch), Some(false));
        assert!(!r.e.inflight_requests().contains_key(&id));
        assert_eq!(asked_of_slots(&mut r), (0, 1), "its slot is synced");

        let (mut r, id) = posted_file(&key);
        r.e.sealed_not_served(id, r.e.now_ms());
        assert_eq!(announced(&mut r), [false]);

        // Also where the request it answers is gone.
        let (mut r, _) = sender(1800);
        r.e.sealed_not_served(99, r.e.now_ms());
        assert_eq!(r.e.sealed_plan(r.channel), Some(false));
        assert!(r.e.queued_requests().is_empty());
    }

    /// Someone whose four text channels each have a slot, the second one
    /// busy, and whose text in the first waits for tokens. The slots that may
    /// be synced come with them.
    fn slots_waiting() -> (Read, u64, [Id; 3], Id) {
        let (mut r, hour) = sender(1800);
        let mut channels = vec![r.channel];
        for name in ["second", "third", "fourth"] {
            let by = r.owner_key();
            r.write(&by, crate::names::names_keys::channel(name), None);
            channels.push(r.log().head_sequence);
        }
        for &channel in &channels {
            *r.e.slots_mut().entry(channel).or_default().busy_mut() = false;
        }
        *r.e.slots_mut().entry(channels[1]).or_default().busy_mut() = true;
        assert_eq!(r.e.sealed_plan(r.channel), None);
        r.e.clear_queued_requests();
        let idle = [channels[0], channels[2], channels[3]];
        (r, hour, idle, channels[1])
    }

    #[test]
    fn whatever_becomes_of_a_fetch_the_idle_slots_are_synced_in_their_order() {
        type Ends = fn(&mut Read, &TokenKey, u64, u64);
        let ends: [(&str, Ends); 7] = [
            ("they come", |r, key, hour, rights| {
                answer(r, key, hour, rights);
            }),
            ("for another hour", |r, key, hour, rights| {
                answer(r, key, hour + 1, rights);
            }),
            ("too late for their hour", |r, key, hour, rights| {
                at(r, hour + 1, 600);
                answer(r, key, hour, rights);
            }),
            ("for older rights", |r, key, hour, rights| {
                r.e.community_mut().as_mut().unwrap().rights = rights + 1;
                answer(r, key, hour, rights);
            }),
            ("under no key", |r, _, hour, rights| {
                r.e.tokens_came(pb::SendTokens {
                    rights,
                    period: hour,
                    ..Default::default()
                });
            }),
            ("refused", |r, _, _, _| {
                r.e.tokens_refused(ErrorCode::Unavailable);
            }),
            ("never", |r, _, _, _| {
                r.e.outbox_mut().sealing.overdue = true;
                r.e.tokens_unanswered(r.e.outbox().sealing.asked_ms);
            }),
        ];
        let key = TokenKey::generate();
        for (what, end) in ends {
            let (mut r, hour, idle, busy) = slots_waiting();
            let rights = r.log().rights;
            end(&mut r, &key, hour, rights);
            assert_eq!(synced(&r), idle, "{what}");
            let s = &r.e.slots()[&busy];
            assert!(s.busy() && !s.again(), "{what}");
        }

        // No fetch was under way, or one that isn't overdue: nothing goes on.
        let (mut r, hour, _, _) = slots_waiting();
        r.e.tokens_unanswered(r.e.outbox().sealing.asked_ms);
        assert_eq!(synced(&r), [] as [Id; 0]);
        r.e.outbox_mut().sealing.fetching = None;
        let rights = r.log().rights;
        r.e.tokens_came(pb::SendTokens {
            key: key.public().to_vec(),
            rights,
            ended: 0,
            period: hour,
            batches: Vec::new(),
        });
        assert_eq!(synced(&r), [] as [Id; 0]);
    }

    /// The token key a message `r` sends now names.
    fn carried(r: &mut Read) -> Option<[u8; 32]> {
        r.e.set_sealed_sending(false);
        r.e.queue_text(r.channel, Queued::text("hello"));
        let head = r.log().head_sequence;
        let (_, opened) = r.send_queued(head).expect("it is sent");
        opened.token_key
    }

    #[test]
    fn the_device_carries_the_servers_token_key_however_its_tokens_are_taken() {
        let key = TokenKey::generate();
        // Taken, for another hour, and too late for theirs.
        for (period, late) in [(0, false), (1, false), (0, true)] {
            let (mut r, hour) = sender(1800);
            let (ch, rights) = (r.channel, r.log().rights);
            assert_eq!(r.e.sealed_plan(ch), None);
            if late {
                at(&mut r, hour + 1, 600);
            }
            answer(&mut r, &key, hour + period, rights);
            assert_eq!(carried(&mut r), Some(key.public()), "{period} {late}");
        }

        // At another server, it names none until that one's is known.
        let (mut r, hour) = sender(1800);
        let (ch, rights) = (r.channel, r.log().rights);
        assert_eq!(r.e.sealed_plan(ch), None);
        answer(&mut r, &key, hour, rights);
        r.e.sealing_moved();
        assert_eq!(carried(&mut r), None);
    }

    #[test]
    fn a_token_fetch_is_due_only_while_one_can_be_made() {
        let mut e = engine();
        e.outbox_mut().sealing.on = true;
        e.set_signed_in(true);
        e.set_member(true);
        e.set_time(T0);
        e.outbox_mut().sealing.fetch_at = Some(T0);
        assert_eq!(e.sealing_wakeup(), Some(T0));

        // The rest follows the answer awaited.
        e.outbox_mut().sealing.fetching = Some(Vec::new());
        e.outbox_mut().sealing.asked_ms = T0;
        let next = e.sealing_wakeup();
        assert!(next.is_some_and(|at| at > T0), "{next:?}");

        // A conversation's device fetches none.
        e.outbox_mut().sealing.fetching = None;
        e.set_space(5);
        assert_eq!(e.sealing_wakeup(), None);
    }
}
