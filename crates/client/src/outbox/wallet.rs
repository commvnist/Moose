//! The wallet of anonymous tokens: what is fetched and when, what is held, and
//! whether it is good.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::community::Id;
use moose_core::permissions::Permissions;
use moose_core::tokens::{self, Blinded, Class, Token};
use moose_proto::v1::{self as pb, ErrorCode, client_frame::Request};

use super::ended::{Ended, Judged};
use super::sealed::Upload;
use super::{Around, Outbox};
use crate::out::Out;
use crate::{Event, Keep, Notice, Pending, random_below};

/// Batches one fetch may ask for.
const MAX_BATCHES: usize = 256;
/// Tokens it may ask for in all of them.
const MAX_TOKENS: usize = 2048;
/// Tokens that one text or file may take, a file so many MiB: what needs more
/// goes only signed in, as the person says.
const MOST_FOR_ONE: usize = 512;
/// SEND tokens fetched for each channel at the hour, at sign-in and after
/// rights narrow. All that is fetched then is the same for every device.
const FIXED_BATCH: usize = 8;
/// CONTROL tokens fetched then for each channel: a deletion takes one.
const FIXED_CONTROL_BATCH: usize = 1;
/// SEND_FILES and MENTION_ALL tokens fetched then for each channel they may
/// be used in.
const FIXED_RARE_BATCH: usize = 1;
/// MENTION tokens fetched then.
const FIXED_MENTION_BATCH: usize = 3;
/// WAKE_HERE tokens fetched then: one for the texts of some seconds.
const FIXED_WAKE_BATCH: usize = 4;
/// PIN tokens fetched then for each channel whose messages this person manages.
const FIXED_PIN_BATCH: usize = 2;
/// REPORT tokens fetched then. The server gives a member few in an hour, and an
/// app starts anew often.
const FIXED_REPORT_BATCH: usize = 1;
/// UPLOAD tokens fetched then: one pays for a MiB.
const FIXED_UPLOAD_BATCH: usize = 8;
/// Channels whose tokens are asked for with those of the channel somebody
/// writes in, where this device holds none of any yet: which of them it was
/// for doesn't show.
pub(super) const DECOYS: usize = 5;
/// The looks: every ten minutes but at the hour, each up to two minutes later,
/// a device asks for more of what it holds less than half of.
const LOOK_EVERY_MS: u64 = 10 * 60 * 1000;
const LOOKS: u64 = 5;
const LOOK_WINDOW_MS: u64 = 2 * 60 * 1000;
/// A look that is later than this, as a device slept, is left out.
const LOOK_LATE_MS: u64 = 60 * 1000;
/// Answers in a row that may be for a moment that has passed, as an entry or the
/// hour's turn got in between, before the person is asked.
pub(super) const PASSED_ANSWERS: u8 = 2;
/// The longest that the server may say to wait for more (seconds).
const MOST_WAIT_SECONDS: u32 = 3600;
/// The window after the hour, or after rights narrow, in which the fixed
/// batches are fetched at a random moment (ms).
pub(super) const WINDOW_MS: u64 = 5 * 60 * 1000;
/// How long after a fetch prompted by rights narrowing another may be.
const RIGHTS_FETCH_EVERY_MS: u64 = 3600 * 1000;
/// How long after the hour the tokens of the one before may still be spent
/// at most, as this device's clock has it (seconds): until every device has
/// asked for new ones ([`WINDOW_MS`]).
pub(super) const HOUR_BEFORE_SECONDS: u64 = WINDOW_MS / 1000;
/// How long the tokens asked for may take before the server is asked for
/// something else: once it answers that, and not them, they aren't waited
/// for any longer (ms).
pub(super) const TOKENS_WAIT_MS: u64 = 30_000;
/// Token keys other than this device's told of per connection: more say
/// nothing new, and a member could name any number.
const MAX_OTHER_KEYS_TOLD: usize = 8;

/// How many tokens of `class` are asked for at once, and at a look, where the
/// fixed ones are used up.
pub(super) fn more_of(class: Class) -> usize {
    match class {
        Class::Send => 16,
        Class::SendFiles | Class::Control | Class::Pin => 4,
        Class::Mention => FIXED_MENTION_BATCH,
        Class::WakeHere => 8,
        Class::Upload => FIXED_UPLOAD_BATCH,
        // Of those few hours see more than one.
        _ => FIXED_RARE_BATCH,
    }
}

/// `count` tokens in batches that the server takes.
pub(super) fn in_batches(channel: Id, class: Class, count: usize) -> Vec<(Id, Class, usize)> {
    let batches = (0..count).step_by(tokens::MAX_BATCH);
    batches.map(|at| (channel, class, count - at)).collect()
}

/// What [`Outbox::held_plan`] found of the tokens that something takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Held {
    Yes,
    /// They are on their way.
    Coming,
    /// None come now: it goes only with the person's name, or waits.
    Lacking,
    /// This person had all that one gets, signed in or not, until then (ms).
    Later(u64),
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

/// One engine's tokens and sealed requests.
#[derive(Default)]
pub(crate) struct Sealing {
    /// The app sends sealed where it can ([`Engine::set_sealed_sending`]).
    pub(super) on: bool,
    /// The server has no sealed sending (`GetSendTokens` refused as unknown,
    /// or `/v1/sealed` not found): the person is asked until the next
    /// connection.
    pub(super) refused: bool,
    /// The token key the server gave, and the rights and period of the
    /// tokens held.
    pub(super) key: Option<[u8; 32]>,
    pub(super) rights: u64,
    /// The number by which the server ended the tokens before those held.
    pub(super) ended: u64,
    pub(super) period: u64,
    pub(super) wallet: BTreeMap<(Id, Class), Vec<Token>>,
    /// A fetch in flight: each batch's channel, class and blinded inputs.
    pub(super) fetching: Option<Vec<(Id, Class, Blinded)>>,
    /// What is left of the fixed batches being fetched, a request at a time.
    pub(super) left: Vec<(Id, Class, usize)>,
    /// Files waiting for tokens.
    pub(super) uploads: VecDeque<Upload>,
    /// The attach secret of each file uploaded sealed and not yet sent, by
    /// its blob.
    pub(super) secrets: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The period it was asked for in, by this device's clock, or one in
    /// which it was due while the server was in another.
    pub(super) asked_in: u64,
    /// When it was asked for, Unix ms, and whether the server was asked for
    /// something else since ([`TOKENS_WAIT_MS`]).
    pub(super) asked_ms: u64,
    pub(super) overdue: bool,
    /// The server left a fetch unanswered, and none brought tokens since on
    /// this connection: what the wallet can't pay for isn't waited for, and the
    /// person is asked, in every channel.
    pub(super) withheld: bool,
    /// When the next fixed batches are fetched, Unix ms, and whether the
    /// request under way is for those.
    pub(super) fetch_at: Option<u64>,
    pub(super) fixed: bool,
    /// Rights and [`Sealing::ended`] that the fixed batches were last fetched
    /// or scheduled for.
    pub(super) fixed_for: Option<(u64, u64)>,
    /// The period in which this device's fixed batches last came, over a
    /// restart too.
    pub(super) fetched_in: u64,
    /// When the next look is, Unix ms.
    pub(super) look_at: Option<u64>,
    /// Channels and classes that tokens came for, under the rights and in the
    /// period of those held.
    pub(super) filled: BTreeSet<(Id, Class)>,
    /// They are fetched whole then, whatever is held: something in them is
    /// wanted that is never asked for by itself.
    pub(super) whole: bool,
    /// The period whose fixed batches were fetched or scheduled.
    pub(super) hourly: Option<u64>,
    /// When a fetch was last scheduled for narrowed rights, Unix ms.
    pub(super) rights_fetch_ms: Option<u64>,
    /// Channels and classes that the server gave nothing for, at these rights
    /// and period: asked for again at each look.
    pub(super) unpaid: BTreeSet<(Id, Class)>,
    /// Those this person had all of that one gets, and until when (ms).
    pub(super) used_up: BTreeMap<(Id, Class), u64>,
    /// Since when (ms) tokens can't be asked for or spent, as the server is in
    /// another hour or ahead of this device's log, and whether what waits was
    /// told that it takes long.
    pub(super) stalled: Option<(u64, bool)>,
    /// Answers in a row that were for a moment that had passed.
    pub(super) passed: u8,
    /// Files uploaded signed in as the person agreed: a message with them
    /// tells nothing more.
    pub(super) by_name: BTreeSet<Vec<u8>>,
    /// Channels where the server took a text only signed in, until one goes
    /// that way or is kept: the next is tried sealed again.
    pub(super) asked_who: BTreeSet<Id>,
    /// Sealed requests for the app to post: request id and frame.
    pub(super) out: VecDeque<(u64, Vec<u8>)>,
    /// Tries of each sealed request the app couldn't post, by send id.
    pub(super) tries: BTreeMap<Vec<u8>, u32>,
    /// Token keys other members' messages named that differ from this
    /// device's: told once each.
    pub(super) told: BTreeSet<[u8; 32]>,
    /// The newest such number this device was told, and what others were.
    pub(super) numbers: Ended,
    /// The person was told of a number that isn't everybody's: once a run.
    pub(super) numbers_told: bool,
}

impl Sealing {
    pub(super) fn clear_wallet(&mut self) {
        self.wallet.clear();
        self.filled.clear();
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
    /// Whether the wallet's tokens are for the rights in force, as far as
    /// this device has replayed (the server may be ahead: its newer
    /// rights are kept, and spent once the replay reaches them), and for
    /// this hour, or right after its turn the one before.
    pub(super) fn wallet_current(&self, around: &Around<'_>) -> bool {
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
    pub(super) fn of_hour_before(&self, around: &Around<'_>, period: u64) -> bool {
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
    pub(super) fn in_servers_hour(&self, around: &Around<'_>) -> bool {
        tokens::period(around.session.server_clock().at(around.clock.now))
            == tokens::period(around.clock.now)
    }

    /// Whether this device's log is behind the rights that its tokens are for. A
    /// server could give each member a rights value of its own and tell their
    /// sealed texts apart by it, so they are spent only once the log is there.
    fn is_ahead_of_log(&self, around: &Around<'_>) -> bool {
        around
            .community()
            .is_some_and(|c| c.rights < self.sealing.rights)
    }

    /// Whether `count` tokens of `class` for `channel` are held. Where they
    /// aren't, they are asked for, unless it is known that none come.
    pub(super) fn held_plan(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
        class: Class,
        count: usize,
    ) -> Held {
        if !self.wallet_current(around) {
            self.sealing.clear_wallet();
        }
        let of = (channel, class);
        let now_ms = around.clock.now_ms;
        if self.is_ahead_of_log(around) {
            return self.stalls(now_ms);
        }
        let held = self.sealing.wallet.get(&of).map_or(0, Vec::len);
        if held >= count {
            return Held::Yes;
        }
        if let Some(&until) = self.sealing.used_up.get(&of)
            && until > now_ms
        {
            return Held::Later(until);
        }
        let mut missing = (count - held).max(more_of(class));
        if class == Class::Upload {
            // The number asked for says less of the size that follows.
            missing = missing.next_power_of_two();
        }
        // An hour's refusal says nothing of the next.
        let asked = self.sealing.period == tokens::period(around.clock.now)
            && self.sealing.unpaid.contains(&of);
        if asked || self.sealing.withheld || missing > MOST_FOR_ONE {
            return Held::Lacking;
        }
        if !self.in_servers_hour(around) {
            return self.stalls(now_ms);
        }
        if self.sealing.fetching.is_none() {
            let batches = self.at_once(around, of, missing);
            let _ = self.fetch_tokens(around, out, batches);
        }
        Held::Coming
    }

    /// Nothing can be asked for now, for a reason that mostly ends by itself
    /// within seconds: after [`TOKENS_WAIT_MS`] it isn't waited for.
    fn stalls(&mut self, now_ms: u64) -> Held {
        let (since, _) = *self.sealing.stalled.get_or_insert((now_ms, false));
        if now_ms >= since + TOKENS_WAIT_MS {
            Held::Lacking
        } else {
            Held::Coming
        }
    }

    /// Whether `count` tokens of `of` still aren't there to be spent.
    pub(super) fn still_lacks(
        &self,
        around: &Around<'_>,
        (channel, class, count): (Id, Class, usize),
    ) -> bool {
        let held = self.sealing.wallet.get(&(channel, class));
        !self.wallet_current(around)
            || self.is_ahead_of_log(around)
            || held.map_or(0, Vec::len) < count
    }

    /// What is asked for the moment `missing` tokens of `of` are needed. Where
    /// some came before, and are used up, those alone. Else, as after a ban, all
    /// that the channel gets at the hour, and the same for [`DECOYS`] others
    /// drawn at random; the rest follows at its time.
    fn at_once(
        &self,
        around: &Around<'_>,
        of: (Id, Class),
        missing: usize,
    ) -> Vec<(Id, Class, usize)> {
        let (channel, class) = of;
        let fixed = self.fixed_batches(around);
        let this_hour = self.sealing.period == tokens::period(around.clock.now);
        let filled = |of: &(Id, Class)| this_hour && self.sealing.filled.contains(of);
        if filled(&of) {
            let more = in_batches(channel, class, missing);
            return self.with_wakes(around, &fixed, more);
        }
        let mut fixed = fixed;
        fixed.retain(|&(ch, c, _)| !c.is_pass() && !filled(&(ch, c)));
        let mut others: Vec<Id> = fixed
            .iter()
            .filter(|&&(ch, c, _)| c == class && ch != channel)
            .map(|b| b.0)
            .collect();
        let mut drawn = BTreeSet::from([0, channel]);
        while drawn.len() < 2 + DECOYS && !others.is_empty() {
            let at = random_below(others.len() as u64) as usize;
            drawn.insert(others.swap_remove(at));
        }
        fixed.retain(|b| drawn.contains(&b.0));
        if !fixed.iter().any(|b| (b.0, b.1) == of) {
            fixed.push((channel, class, missing));
        }
        let each = |(ch, c, n): (Id, Class, usize)| {
            in_batches(ch, c, if c == class { n.max(missing) } else { n })
        };
        fixed.into_iter().flat_map(each).collect()
    }

    /// `batches`, and where those are for texts, also what wakes people by them:
    /// somebody who writes needs it seconds later, and would ask for it then.
    fn with_wakes(
        &self,
        around: &Around<'_>,
        fixed: &[(Id, Class, usize)],
        mut batches: Vec<(Id, Class, usize)>,
    ) -> Vec<(Id, Class, usize)> {
        let wakes = (0, Class::WakeHere);
        let is = |b: &(Id, Class, usize)| (b.0, b.1) == wakes;
        let later = self.sealing.used_up.get(&wakes);
        if batches
            .iter()
            .any(|b| matches!(b.1, Class::Send | Class::SendFiles))
            && !batches.iter().any(is)
            && fixed.iter().any(is)
            && later.is_none_or(|until| *until <= around.clock.now_ms)
        {
            batches.push((0, Class::WakeHere, more_of(Class::WakeHere)));
        }
        batches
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
            channel: if class.is_pass() { channel } else { 0 },
            older: class == Class::ReadOlder,
        })
    }

    /// Whether tokens are on their way.
    pub(super) fn is_fetching(&self) -> bool {
        self.sealing.fetching.is_some()
    }

    /// Asks for `count` tokens of each `(channel, class)`, as many as one
    /// request may; one fetch at a time. Answers what is left to ask
    /// for.
    pub(super) fn fetch_tokens(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        mut batches: Vec<(Id, Class, usize)>,
    ) -> Vec<(Id, Class, usize)> {
        if batches.is_empty() || self.sealing.fetching.is_some() {
            return batches;
        }
        let mut tokens = 0;
        let fits = batches.iter().take(MAX_BATCHES).take_while(|(.., n)| {
            tokens += (*n).min(tokens::MAX_BATCH);
            tokens <= MAX_TOKENS
        });
        let left = batches.split_off(fits.count());
        let space = around.session.space();
        let blinded: Vec<(Id, Class, Blinded)> = batches
            .into_iter()
            .map(|(channel, class, n)| {
                let blinded = if space == 0 {
                    Blinded::new(n.min(tokens::MAX_BATCH))
                } else {
                    Blinded::of(vec![tokens::shared_input(space)])
                };
                (channel, class, blinded)
            })
            .collect();
        // Places go unasked with passes alone, which any reader asks for.
        let places = if blinded.iter().any(|(_, class, _)| !class.is_pass()) {
            self.ask_places(around)
        } else {
            Vec::new()
        };
        let request = pb::GetSendTokens {
            places,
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
    /// sealed in; for deletions, of each it reads; for files, mentions and
    /// waking, wherever it may use them; for release sets, of each library it may
    /// publish in; and a pass of each kind for each group it reads. All
    /// whether or not it ever does, so that fetching says nothing.
    pub(super) fn fixed_batches(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
        let mut batches = self.pass_batches();
        batches.push((0, Class::Mention, FIXED_MENTION_BATCH));
        if around.community().is_some_and(|c| !c.is_conversation()) {
            batches.push((0, Class::WakeHere, FIXED_WAKE_BATCH));
        }
        batches.push((0, Class::Report, FIXED_REPORT_BATCH));
        batches.extend(self.text_batches(around));
        batches.extend(self.rare_batches(around));
        batches.extend(self.pin_batches(around));
        batches.extend(self.publish_batches(around));
        batches
    }

    /// The fixed batches for pinning, also where texts go signed in.
    fn pin_batches(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
        let pins = |&ch: &Id| {
            self.seals_deletions(around, ch)
                && around.seen.may_send(ch)
                && around.community().is_some_and(|c| {
                    c.channel_permissions(&around.seen.me, ch, around.clock.now)
                        .contains(Permissions::MANAGE_MESSAGES)
                })
        };
        let channels = around.seen.text_channel_ids().into_iter().filter(pins);
        channels
            .map(|ch| (ch, Class::Pin, FIXED_PIN_BATCH))
            .collect()
    }

    /// Whether a REPORT token is held: `Some(true)` for one, `Some(false)`
    /// where the server gives this member none for now. None are asked for by
    /// themselves, which would tell who is about to report: where they are used
    /// up, everything is fetched anew at a random moment, as by an app that
    /// starts.
    pub(super) fn holds_report_token(&mut self, around: &Around<'_>) -> Option<bool> {
        if !self.wallet_current(around) {
            self.sealing.clear_wallet();
        }
        // Tokens for entries this device has yet to read, as in `held_plan`.
        if around
            .community()
            .is_none_or(|c| c.rights < self.sealing.rights)
        {
            return None;
        }
        let of = (0, Class::Report);
        if self.sealing.wallet.get(&of).is_some_and(|t| !t.is_empty()) {
            return Some(true);
        }
        let this_hour = self.sealing.period == tokens::period(around.clock.now);
        if this_hour && self.sealing.unpaid.contains(&of) {
            return Some(false);
        }
        if !self.sealing.whole && self.fetches_tokens(around) {
            self.sealing.whole = true;
            let at = around.clock.now_ms + random_below(WINDOW_MS);
            self.sealing.fetch_at = Some(self.sealing.fetch_at.map_or(at, |f| f.min(at)));
        }
        None
    }

    /// The fixed batches for files, and for mentioning everyone.
    pub(super) fn rare_batches(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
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

    pub(super) fn text_batches(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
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
    pub(super) fn fetches_tokens(&self, around: &Around<'_>) -> bool {
        let sealing = &self.sealing;
        let on =
            sealing.on && !sealing.refused && around.session.signed_in() && around.session.member();
        on && around.session.space() == 0
    }

    /// Schedules and makes the fixed fetches; called as time passes and
    /// as answers arrive.
    pub(crate) fn sealing_tick(&mut self, around: &Around<'_>, out: &mut Out) -> Waiting {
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
        if around.session.space() != 0 {
            self.pass_tick(around, out);
            return Waiting::Stays;
        }
        if !self.fetches_tokens(around) {
            return Waiting::Stays;
        }
        let mut waiting = self.stall_ends(around);
        let period = tokens::period(around.clock.now);
        if self.sealing.hourly != Some(period) {
            // A random moment in the first minutes of the hour, or soon when
            // those have passed (a device just online). Right away as the app
            // starts, which says nothing of who writes; but once an hour, as
            // what it held then counts in what the person gets.
            let now_ms = around.clock.now_ms;
            let starts = self.sealing.hourly.is_none() && self.sealing.fetched_in != period;
            let start = around
                .clock
                .waits_until(period * tokens::PERIOD_SECONDS * 1000);
            let at = if starts {
                now_ms
            } else if now_ms < start + WINDOW_MS {
                start + random_below(WINDOW_MS)
            } else {
                now_ms + random_below(WINDOW_MS)
            };
            self.sealing.hourly = Some(period);
            self.sealing.fixed_for = Some(self.numbers_now(around));
            self.sealing.left.clear();
            self.sealing.fetch_at = Some(at.max(now_ms));
        } else if self.sealing.fixed_for.is_some_and(|(rights, ended)| {
            let now = self.numbers_now(around);
            now.0 > rights || now.1 != ended
        }) {
            // Rights narrowed, or the server ended tokens: those held before are
            // void. The fixed batches are fetched again once an hour at most,
            // else at the next hour.
            let now = self.numbers_now(around);
            self.sealing.fixed_for = Some(now);
            if self.sealing.rights < now.0 || self.sealing.ended != now.1 {
                self.sealing.clear_wallet();
            }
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
                return waiting;
            }
            self.look_at_scopes(around);
            let left = std::mem::take(&mut self.sealing.left);
            if left.is_empty() {
                // With each hour's tokens, so that asking says nothing of a
                // report.
                let keys = pb::GetReportKeys::default();
                out.ask(Pending::ReportKeys, Request::GetReportKeys(keys));
            }
            let whole = self.sealing.whole;
            let batches: Vec<(Id, Class, usize)> = self
                .fixed_batches(around)
                .into_iter()
                .filter(|b| left.is_empty() || left.contains(b))
                .filter(|&(ch, class, _)| {
                    // What some came for says by its number how many are used.
                    whole
                        || !self.sealing.filled.contains(&(ch, class))
                        || !self.wallet_current(around)
                        || self.sealing.period != period
                })
                .collect();
            // The rest follow as each answer comes.
            self.sealing.left = self.fetch_tokens(around, out, batches);
            self.sealing.fixed = self.sealing.fetching.is_some();
            self.sealing.whole = whole && !self.sealing.left.is_empty();
            self.sealing.fetch_at = (!self.sealing.left.is_empty()).then_some(around.clock.now_ms);
        }
        if self.look(around, out) {
            waiting = Waiting::GoOn;
        }
        waiting
    }

    /// The rights and the number that tokens have to be for now.
    fn numbers_now(&self, around: &Around<'_>) -> (u64, u64) {
        let rights = around.community().map_or(0, |c| c.rights);
        (rights, self.sealing.numbers.number())
    }

    /// Whether what couldn't ask for tokens or spend them can again, or waited
    /// for that long enough.
    fn stall_ends(&mut self, around: &Around<'_>) -> Waiting {
        let Some((since, told)) = self.sealing.stalled else {
            return Waiting::Stays;
        };
        if !self.is_ahead_of_log(around) && self.in_servers_hour(around) {
            self.sealing.stalled = None;
            self.try_anew();
            return Waiting::GoOn;
        }
        if told || around.clock.now_ms < since + TOKENS_WAIT_MS {
            return Waiting::Stays;
        }
        self.sealing.stalled = Some((since, true));
        Waiting::GoOn
    }

    /// The first look after now, drawn anew.
    fn next_look(around: &Around<'_>) -> u64 {
        let hour = tokens::period(around.clock.now) * tokens::PERIOD_SECONDS * 1000;
        let start = around.clock.waits_until(hour);
        let looks = (1..=LOOKS).map(|nth| start + nth * LOOK_EVERY_MS);
        let next = looks.into_iter().find(|at| *at > around.clock.now_ms);
        let next = next.unwrap_or(start + tokens::PERIOD_SECONDS * 1000 + LOOK_EVERY_MS);
        next + random_below(LOOK_WINDOW_MS)
    }

    /// Asks at a look for more of what is nearly used up, and again for what the
    /// server didn't give. Whether what it took only signed in may be tried once
    /// more.
    fn look(&mut self, around: &Around<'_>, out: &mut Out) -> bool {
        let now_ms = around.clock.now_ms;
        let at = *self
            .sealing
            .look_at
            .get_or_insert_with(|| Self::next_look(around));
        // What is asked for now comes first.
        if now_ms < at || (self.is_fetching() && now_ms < at + LOOK_LATE_MS) {
            return false;
        }
        self.sealing.look_at = Some(Self::next_look(around));
        if now_ms >= at + LOOK_LATE_MS || !self.in_servers_hour(around) {
            return false;
        }
        let batches = self.nearly_used(around);
        let _ = self.fetch_tokens(around, out, batches);
        let refused = self.refused_deletions();
        !std::mem::take(&mut self.sealing.asked_who).is_empty() || refused
    }

    /// What a look asks for: more of the fixed batches less than half of which
    /// is left, those that nothing came for, where no fetch of them all is due,
    /// and what waits here lacks.
    fn nearly_used(&self, around: &Around<'_>) -> Vec<(Id, Class, usize)> {
        let now_ms = around.clock.now_ms;
        let s = &self.sealing;
        let held = |of: &(Id, Class)| s.wallet.get(of).map_or(0, Vec::len);
        let current = self.wallet_current(around) && s.period == tokens::period(around.clock.now);
        let mut wanted = BTreeMap::new();
        let fixed = self.fixed_batches(around);
        for &(channel, class, n) in &fixed {
            let of = (channel, class);
            let filled = s.filled.contains(&of);
            if !current || class.is_pass() {
                continue;
            }
            // That a report's is used up would tell of the report.
            if class != Class::Report && filled && held(&of) * 2 < n {
                wanted.insert(of, more_of(class));
            } else if !filled && s.fetch_at.is_none() {
                wanted.insert(of, n);
            }
        }
        for (channel, class, count) in self.lacked() {
            let of = (channel, class);
            if self.still_lacks(around, (channel, class, count)) {
                let missing = count.saturating_sub(held(&of)).max(more_of(class));
                let most = wanted.entry(of).or_insert(0);
                *most = missing.min(MOST_FOR_ONE).max(*most);
            }
        }
        wanted.retain(|of, _| s.used_up.get(of).is_none_or(|until| *until <= now_ms));
        let each = |((channel, class), n)| in_batches(channel, class, n);
        let wanted = wanted.into_iter().flat_map(each).collect();
        self.with_wakes(around, &fixed, wanted)
    }

    /// When the fetch under way will have taken too long, Unix ms.
    pub(super) fn tokens_overdue_at(&self) -> Option<u64> {
        let s = &self.sealing;
        (s.fetching.is_some() && !s.overdue).then_some(s.asked_ms + TOKENS_WAIT_MS)
    }

    /// The server answered what it was asked after the tokens asked for at
    /// `asked_ms`: if those still haven't come they aren't waited for, and
    /// count for nothing when they do. Until a later fetch brings some the
    /// person is asked, in every channel.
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
        self.sealing.fixed = false;
        let Some(asked) = self.sealing.fetching.take() else {
            return Waiting::Stays;
        };
        out.requests
            .retain_pending_requests(|pending| !matches!(pending, Pending::Tokens));
        // By its passes alone no text was kept waiting.
        if !asked.iter().all(|(_, class, _)| class.is_pass()) {
            self.sealing.withheld = true;
            self.fetch_later(around.clock.now_ms);
        }
        self.not_paid(around, asked)
    }

    /// Fetches what is missing again in some minutes, or before if that is
    /// due anyway.
    pub(super) fn fetch_later(&mut self, now_ms: u64) {
        self.sealing.left.clear();
        let later = now_ms + WINDOW_MS;
        let due = self.sealing.fetch_at.filter(|&at| at > now_ms);
        self.sealing.fetch_at = Some(due.map_or(later, |at| at.min(later)));
    }

    /// When [`Engine::sealing_tick`] next has work, Unix ms. One fetch is
    /// made at a time: the answer to it goes on with the next.
    pub(crate) fn sealing_wakeup(&self, around: &Around<'_>) -> Option<u64> {
        if around.session.space() != 0 {
            let pass = self.pass_wakeup(around).filter(|_| !self.is_fetching());
            return pass.into_iter().chain(self.tokens_overdue_at()).min();
        }
        if !self.fetches_tokens(around) {
            return self.tokens_overdue_at();
        }
        let next_hour = (tokens::period(around.clock.now) + 1) * tokens::PERIOD_SECONDS * 1000;
        let next_hour = around.clock.waits_until(next_hour);
        let servers_hour = (!self.in_servers_hour(around)).then(|| {
            let at = around.session.server_clock().at(around.clock.now);
            around.clock.now_ms + (tokens::PERIOD_SECONDS - at % tokens::PERIOD_SECONDS) * 1000
        });
        let fetch = self.sealing.fetch_at;
        let look = self.sealing.look_at;
        let stalled = self.sealing.stalled.filter(|(_, told)| !told);
        fetch
            .into_iter()
            .chain(look)
            .filter(|_| self.sealing.fetching.is_none())
            .chain(stalled.map(|(since, _)| since + TOKENS_WAIT_MS))
            .chain([next_hour])
            .chain(servers_hour)
            .chain(self.tokens_overdue_at())
            .chain(self.large_wakeup(around.clock.now_ms))
            .min()
    }

    /// The server gives `key` as its token key.
    pub(crate) fn token_key_given(&mut self, key: [u8; 32]) {
        if self.sealing.key.is_some_and(|k| k != key) {
            // The server gave this device a new token key: its readers will
            // see the change. Tokens under the old one are void.
            self.sealing.clear_wallet();
            self.publishing.forget_places();
        }
        self.sealing.key = Some(key);
    }

    /// The tokens asked for came. Only those for this device's own hour
    /// and for rights as new as its log's are taken: a server could
    /// otherwise give one member tokens of another hour than everyone else,
    /// and know their texts by it.
    pub(crate) fn tokens_came(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        mut answer: pb::SendTokens,
    ) -> Came {
        let fixed = std::mem::take(&mut self.sealing.fixed);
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
        self.token_key_given(key);
        let came = |waiting| Came {
            carry: Some(key),
            waiting,
        };
        self.places_came(
            around.session.space(),
            &key,
            std::mem::take(&mut answer.places),
        );
        if asked.iter().all(|(_, class, _)| class.is_pass()) {
            self.passes_came(around, out, &key, asked, answer);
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
            if fixed {
                self.fetch_later(around.clock.now_ms);
            }
            self.sealing.passed += 1;
            if self.sealing.passed <= PASSED_ANSWERS {
                // What waits asks once more, for what holds by now.
                return came(Waiting::GoOn);
            }
            self.fetch_later(around.clock.now_ms);
            return came(self.not_paid(around, asked));
        }
        self.sealing.passed = 0;
        let of = (answer.rights, answer.ended, answer.period);
        if of != (self.sealing.rights, self.sealing.ended, self.sealing.period) {
            self.sealing.clear_wallet();
            self.sealing.rights = answer.rights;
            self.sealing.ended = answer.ended;
            self.sealing.period = answer.period;
        }
        if fixed {
            self.sealing.fixed_for = Some((answer.rights, answer.ended));
            if self.sealing.fetched_in != answer.period {
                self.sealing.fetched_in = answer.period;
                out.keep(Keep::Soon);
            }
        }
        let mut unpaid = Vec::new();
        for ((channel, class, blinded), issued) in asked.into_iter().zip(answer.batches) {
            if issued.evaluated.is_empty() {
                let wait = issued.wait_seconds.min(MOST_WAIT_SECONDS);
                if wait > 0 && !class.is_pass() {
                    let until = around.clock.now_ms + u64::from(wait) * 1000;
                    self.sealing.used_up.insert((channel, class), until);
                    self.sealing.unpaid.remove(&(channel, class));
                } else {
                    unpaid.push((channel, class));
                }
                continue;
            }
            let space = around.session.space();
            let after = (answer.rights, answer.ended);
            let info = tokens::info(space, class, channel, after, answer.period);
            match blinded.finish(&key, &info, &issued.evaluated, &issued.proof) {
                Ok(got) => {
                    self.sealing.withheld = false;
                    self.sealing.unpaid.remove(&(channel, class));
                    self.sealing.used_up.remove(&(channel, class));
                    self.sealing.filled.insert((channel, class));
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
        // Nothing is read in another way, so a pass is asked for again.
        unpaid.retain(|(_, class)| !class.is_pass());
        // Said last: of several batches alike, one may have been too many.
        self.sealing.unpaid.extend(unpaid);
        came(Waiting::GoOn)
    }

    /// The server refused a token fetch: one that predates sealed sending
    /// is not asked again on this connection.
    pub(crate) fn tokens_refused(&mut self, around: &Around<'_>, code: ErrorCode) -> Waiting {
        self.sealing.fixed = false;
        let asked = self.sealing.fetching.take().unwrap_or_default();
        if matches!(code, ErrorCode::Malformed | ErrorCode::Unspecified) {
            self.sealing.refused = true;
        }
        self.not_paid(around, asked)
    }

    /// No tokens came for what was `asked`: what needs them waits for a later
    /// fetch, or for the person to say that it goes signed in.
    pub(super) fn not_paid(
        &mut self,
        around: &Around<'_>,
        asked: Vec<(Id, Class, Blinded)>,
    ) -> Waiting {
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
        self.passes_refused(around.clock.now_ms, &asked);
        for (channel, class, _) in asked {
            if !class.is_pass() {
                self.sealing.unpaid.insert((channel, class));
            }
        }
        Waiting::GoOn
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

    pub(super) fn judged(&mut self, out: &mut Out, judged: Judged) {
        if judged == Judged::Unfair && !std::mem::replace(&mut self.sealing.numbers_told, true) {
            out.tell(Event::Notice(Notice::TrackingSenders));
        }
    }
}

/// The time by the server's clock.
fn server_now(around: &Around<'_>) -> u64 {
    around.session.server_clock().at(around.clock.now)
}
