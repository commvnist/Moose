//! The line: a second connection on which this device says no account
//! (`/v1/line`), to be in its conversations. What opens it, a pass, and what
//! texts there are paid with are fetched here on the signed-in connection, and
//! name nobody once they are unblinded.
//!
//! Everybody's pass is for the same hour and after the same rise of the number
//! that ends them ([`Line::ended`]). So this fetches by the same checks as the
//! wallet of the community's tokens does: of its own hour alone, for the number
//! it was told, and under the key that every message names.
//!
//! It doesn't use the line for anything itself: whoever holds the connection
//! sends what this gives and hands in what comes. The engine's part is in
//! `engine/line.rs`.

use std::collections::BTreeMap;

use moose_core::keys::{PublicKey, Purpose, SigningKey};
use moose_core::tokens::{self, Blinded, Class, Token};
use moose_proto::Message as _;
use moose_proto::v1::{
    self as pb, client_frame::Request, response::Result as Reply, server_frame::Frame,
    space_closed::Why, space_opened::Result as Opening,
};

use crate::out::{Clock, Out};
use crate::outbox::ended::{Ended, Judged};
use crate::session::Session;
use crate::{ClientError, Pending, random_below};

/// In how long after the hour everybody's app asks for what the new one needs,
/// each at a moment of its own (ms).
const WINDOW_MS: u64 = 5 * 60 * 1000;
/// How long after its hour a pass opens a line still (seconds).
const PASS_AFTER_ITS_HOUR: u64 = 10 * 60;
/// How long an answer may take (ms).
const WAIT_MS: u64 = 30_000;
/// TALK tokens fetched each hour, whether or not any is used, so that fetching
/// says nothing.
const FIXED_TALK: usize = 30;
/// Spaces one request opens at most.
const SPACES_AT_ONCE: usize = 200;

/// A conversation to open on the line: who this person is there, and the key
/// this device has there.
#[derive(Clone, Copy)]
pub struct LineSeat<'a> {
    pub space: u64,
    pub member: PublicKey,
    pub key: &'a SigningKey,
}

/// What a frame of the line says that is no space's own.
#[derive(Debug, PartialEq)]
pub enum LineSaid {
    /// The pass was taken; it is good for so many seconds more.
    Open { good_for: u32 },
    /// The pass wasn't taken ([`ErrorCode`](pb::ErrorCode)). One that ended
    /// isn't shown again.
    Refused { code: i32 },
    /// It is good no more: nothing comes until a new one is shown
    /// ([`Engine::line_frame`](crate::Engine::line_frame)), and what happened
    /// meanwhile is to be asked for.
    Old,
    /// What became of each space asked for.
    Spaces(Vec<(u64, Result<Box<pb::Ready>, String>)>),
    /// A space isn't open here any more.
    Closed { space: u64, why: Why },
    /// A space's own: its engine takes it ([`Engine::receive`](crate::Engine::receive)).
    Space(u64),
    /// Nothing to do for it.
    Nothing,
}

/// Which hour and number something is for.
type Of = (u64, u64);

/// One engine's line.
#[derive(Default)]
pub(crate) struct Line {
    /// The app uses one.
    on: bool,
    /// The number that ends passes, as this device was told.
    numbers: Numbers,
    /// What this was last planned for.
    planned: Option<Of>,
    /// When each class is asked for next (ms).
    due: BTreeMap<Class, u64>,
    /// What was asked for and when (ms).
    fetching: Option<(Vec<(Class, Blinded)>, u64)>,
    pass: Option<pb::TokenPayment>,
    talk: Vec<Token>,
    talk_of: Of,
    /// What the line gave to sign, once it is open.
    challenge: Option<Vec<u8>>,
    /// Requests sent on the line.
    sent: u64,
    /// The one that showed a pass, until it is answered.
    showing: Option<u64>,
}

/// As [`Ended`], for the number of passes, and whether the person was told that
/// it isn't everybody's.
struct Numbers {
    ended: Ended,
    told: bool,
}

impl Default for Numbers {
    fn default() -> Self {
        Self {
            ended: Ended::daily(),
            told: false,
        }
    }
}

/// What is good now: everybody's hour, if this device and the server agree on
/// it, and the seconds of it that are over.
fn hour(session: &Session, clock: Clock) -> Option<(u64, u64)> {
    let here = tokens::period(clock.now);
    let there = tokens::period(session.server_clock().at(clock.now));
    (here == there).then_some((here, clock.now % tokens::PERIOD_SECONDS))
}

impl Line {
    /// The app uses a line from now on, or doesn't.
    pub(crate) fn set_on(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.planned = None;
            self.due.clear();
        }
    }

    /// The newest number this device was told by which passes of before ended.
    pub(crate) fn ended(&self) -> u64 {
        self.numbers.ended.number()
    }

    /// The server says by which `number` they ended, at `now` by its clock.
    pub(crate) fn told(&mut self, number: u64, now: u64) -> bool {
        let judged = self.numbers.ended.told(number, now);
        self.unfair(judged)
    }

    /// Another member's message, stored at `stored`, names the one they know.
    pub(crate) fn heard(&mut self, number: u64, stored: u64, now: u64) -> bool {
        let judged = self.numbers.ended.heard(number, stored, now);
        self.unfair(judged)
    }

    /// Whether the person is to be told, which is done once.
    fn unfair(&mut self, judged: Judged) -> bool {
        judged == Judged::Unfair && !std::mem::replace(&mut self.numbers.told, true)
    }

    /// The signed-in connection is gone, and what was asked on it.
    pub(crate) fn disconnected(&mut self) {
        if let Some((asked, _)) = self.fetching.take() {
            for (class, _) in asked {
                self.due.insert(class, 0);
            }
        }
    }

    /// Goes on as `before` was used, whose server went back to an older state
    /// and so to other numbers.
    pub(crate) fn goes_on_as(&mut self, before: &Self) {
        self.on = before.on;
        self.sent = before.sent;
    }

    /// Whether anything is fetched: by the account's own engine alone.
    fn fetches(&self, session: &Session) -> bool {
        self.on && session.signed_in() && session.space() == 0
    }

    /// Plans what is to be fetched and asks for what is due.
    pub(crate) fn tick(&mut self, session: &Session, clock: Clock, out: &mut Out) {
        if !self.fetches(session) {
            return;
        }
        let now = clock.now_ms;
        if let Some((_, at)) = &self.fetching
            && now >= at + WAIT_MS
            && let Some((asked, _)) = self.fetching.take()
        {
            out.requests
                .retain_pending_requests(|pending| !matches!(pending, Pending::LineTokens));
            self.later(asked.iter().map(|(class, _)| *class), now);
        }
        let Some((hour, over)) = hour(session, clock) else {
            return;
        };
        let of = (hour, self.ended());
        if self.planned != Some(of) {
            let ended = self.planned.is_none_or(|(_, number)| number != of.1);
            self.planned = Some(of);
            let left = WINDOW_MS.saturating_sub(over * 1000);
            let at = now + random_below(if left > 0 { left } else { WINDOW_MS });
            // At the hour everybody's old pass is good for a while, and each
            // app shows the new one at another time than it fetched it. Where
            // they were ended the line stands still until then.
            self.due.insert(Class::Line, if ended { now } else { at });
            self.due.insert(Class::Talk, at);
        }
        if self.fetching.is_some() {
            return;
        }
        let due = self.due.iter().filter(|(_, at)| now >= **at);
        let due: Vec<Class> = due.map(|(class, _)| *class).collect();
        if due.is_empty() {
            return;
        }
        self.due.retain(|class, _| !due.contains(class));
        let count = |class| if class == Class::Talk { FIXED_TALK } else { 1 };
        let asked: Vec<_> = due.iter().map(|&c| (c, Blinded::new(count(c)))).collect();
        let batches = asked.iter().map(|(class, blinded)| pb::TokenBatch {
            class: class.to_u32(),
            channel: 0,
            blinded: blinded.blinded.clone(),
        });
        let request = pb::GetSendTokens {
            batches: batches.collect(),
            places: Vec::new(),
        };
        self.fetching = Some((asked, now));
        out.ask(Pending::LineTokens, Request::GetSendTokens(request));
    }

    /// When [`Line::tick`] next has something to do (ms).
    pub(crate) fn wakeup(&self, session: &Session, clock: Clock) -> Option<u64> {
        if !self.fetches(session) {
            return None;
        }
        let left = |now: u64| (tokens::PERIOD_SECONDS - now % tokens::PERIOD_SECONDS) * 1000;
        let there = session.server_clock().at(clock.now);
        let turns = [left(clock.now), left(there)].map(|left| clock.now_ms + left);
        let due = match &self.fetching {
            Some((_, at)) => Some(at + WAIT_MS),
            None => hour(session, clock).and(self.due.values().min().copied()),
        };
        turns.into_iter().chain(due).min()
    }

    fn later(&mut self, classes: impl Iterator<Item = Class>, now: u64) {
        for class in classes {
            self.due.insert(class, now + WINDOW_MS);
        }
    }

    /// The server refused them.
    pub(crate) fn refused(&mut self, clock: Clock) {
        if let Some((asked, _)) = self.fetching.take() {
            self.later(asked.iter().map(|(class, _)| *class), clock.now_ms);
        }
    }

    /// They came, issued under `key`. Those for another hour than everybody's,
    /// or after another rise than this device was told of, would tell whose
    /// they are as they are used: they are asked for again.
    pub(crate) fn came(
        &mut self,
        session: &Session,
        clock: Clock,
        key: &[u8; 32],
        answer: pb::SendTokens,
    ) {
        let Some((asked, _)) = self.fetching.take() else {
            return;
        };
        let of = (answer.period, answer.ended);
        let fits = answer.rights == 0
            && answer.ended == self.ended()
            && hour(session, clock).is_some_and(|(hour, _)| hour == answer.period);
        let mut issued = answer.batches.into_iter();
        let mut missing = Vec::new();
        for (class, blinded) in asked {
            let issued = issued.next().filter(|_| fits).unwrap_or_default();
            let info = tokens::info_by_line(class, of.1, of.0);
            // One whose proof fails could mark who shows it.
            let got = blinded.finish(key, &info, &issued.evaluated, &issued.proof);
            match (class, got) {
                (_, Err(_)) => missing.push(class),
                (Class::Talk, Ok(got)) => {
                    if self.talk_of != of {
                        self.talk.clear();
                        self.talk_of = of;
                    }
                    self.talk.extend(got);
                }
                (_, Ok(got)) => self.pass = Some(payment(of, got)),
            }
        }
        // Sooner where the hour turns or they are ended before.
        self.later(missing.into_iter(), clock.now_ms);
    }

    /// Whether `of` is good at this moment, where what is for the hour before
    /// is for `after` seconds.
    fn good(&self, session: &Session, clock: Clock, (period, number): Of, after: u64) -> bool {
        number == self.ended()
            && hour(session, clock)
                .is_some_and(|(hour, over)| period == hour || period + 1 == hour && over < after)
    }

    /// Takes `count` TALK tokens, which pay for one text, if so many are held
    /// that are good.
    pub(crate) fn pay(
        &mut self,
        session: &Session,
        clock: Clock,
        count: usize,
    ) -> Option<pb::TokenPayment> {
        let good = self.good(session, clock, self.talk_of, WINDOW_MS / 1000);
        if !good || self.talk.len() < count {
            return None;
        }
        let spent = self.talk.drain(..count).collect();
        Some(payment(self.talk_of, spent))
    }

    /// The frame that opens a line or keeps one open, if a pass is held that is
    /// good.
    pub(crate) fn frame(&mut self, session: &Session, clock: Clock) -> Option<Vec<u8>> {
        let pass = self.pass.clone()?;
        if !self.good(
            session,
            clock,
            (pass.period, pass.ended),
            PASS_AFTER_ITS_HOUR,
        ) {
            return None;
        }
        let open = pb::OpenLine { pass: Some(pass) };
        let (id, frame) = self.request(Request::OpenLine(open));
        self.showing = Some(id);
        Some(frame)
    }

    fn request(&mut self, request: Request) -> (u64, Vec<u8>) {
        self.sent += 1;
        let frame = pb::ClientFrame {
            request_id: self.sent,
            space: 0,
            request: Some(request),
        };
        (self.sent, frame.encode_to_vec())
    }

    /// The frames that open `seats` on the line, which has to be open.
    pub(crate) fn open(&mut self, server_name: &str, seats: &[LineSeat<'_>]) -> Vec<Vec<u8>> {
        let Some(challenge) = self.challenge.clone() else {
            return Vec::new();
        };
        let opened = |seat: &LineSeat<'_>| {
            let body = pb::LineSpace {
                challenge: challenge.clone(),
                server_name: server_name.to_owned(),
                space: seat.space,
                member: seat.member.to_vec(),
            };
            pb::OpenedBy {
                space: seat.space,
                member: seat.member.to_vec(),
                device_key: seat.key.public().to_vec(),
                signature: Some(seat.key.sign(Purpose::LineSpace, body.encode_to_vec())),
            }
        };
        seats
            .chunks(SPACES_AT_ONCE)
            .map(|seats| {
                let spaces = seats.iter().map(opened).collect();
                let asked = Request::OpenSpaces(pb::OpenSpaces { spaces });
                self.request(asked).1
            })
            .collect()
    }

    /// The line is gone. Its pass opens the next one.
    pub(crate) fn lost(&mut self) {
        self.challenge = None;
        self.showing = None;
    }

    /// What `frame`, which came on the line, says. The server has to be
    /// `server_name`: signed for another, it could pass for this device there.
    pub(crate) fn said(
        &mut self,
        server_name: &str,
        frame: &[u8],
    ) -> Result<LineSaid, ClientError> {
        let malformed = |_| ClientError::Malformed;
        let pb::ServerFrame { space, frame } = pb::ServerFrame::decode(frame).map_err(malformed)?;
        let response = match frame {
            Some(Frame::LineOld(_)) => return Ok(LineSaid::Old),
            Some(Frame::SpaceClosed(closed)) => {
                let why = Why::try_from(closed.why).unwrap_or(Why::Unspecified);
                return Ok(LineSaid::Closed { space, why });
            }
            Some(_) if space != 0 => return Ok(LineSaid::Space(space)),
            Some(Frame::Response(response)) => response,
            _ => return Ok(LineSaid::Nothing),
        };
        let shown = self.showing == Some(response.request_id);
        Ok(match response.result {
            Some(Reply::LineOpen(open)) if shown => {
                if open.server_name != server_name || open.challenge.len() != 32 {
                    return Err(ClientError::Malformed);
                }
                self.showing = None;
                self.challenge = Some(open.challenge);
                LineSaid::Open {
                    good_for: open.good_for,
                }
            }
            Some(Reply::Error(e)) if shown => {
                self.showing = None;
                let over = [pb::ErrorCode::StaleToken, pb::ErrorCode::NotPermitted];
                if over.iter().any(|&code| code as i32 == e.code) {
                    self.pass = None;
                    self.due.entry(Class::Line).or_insert(0);
                }
                LineSaid::Refused { code: e.code }
            }
            Some(Reply::SpacesOpened(opened)) => {
                let spaces = opened.spaces.into_iter().map(|opened| {
                    let result = match opened.result {
                        Some(Opening::Ready(ready)) => Ok(Box::new(ready)),
                        Some(Opening::Error(e)) => Err(e.message),
                        None => Err(String::new()),
                    };
                    (opened.space, result)
                });
                LineSaid::Spaces(spaces.collect())
            }
            _ => LineSaid::Nothing,
        })
    }
}

fn payment((period, number): Of, tokens: Vec<Token>) -> pb::TokenPayment {
    let token = |t: Token| pb::SendToken {
        input: t.input.to_vec(),
        output: t.output,
    };
    pb::TokenPayment {
        ended: number,
        period,
        tokens: tokens.into_iter().map(token).collect(),
        ..Default::default()
    }
}
