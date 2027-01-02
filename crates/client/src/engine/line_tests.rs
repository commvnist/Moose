use moose_core::keys::{Purpose, SigningKey};
use moose_core::tokens::{self, Class, TokenKey};

use crate::names::names_keys::Read;
use crate::*;

const HOUR_MS: u64 = tokens::PERIOD_SECONDS * 1000;
const WINDOW_MS: u64 = 5 * 60 * 1000;

/// Somebody whose app uses a line, half an hour into an hour, where the number
/// is 3; and when the next hour begins.
fn uses_a_line() -> (Read, u64) {
    let mut r = Read::joined();
    let hour = tokens::period(r.e.now()) + 1;
    r.e.set_time(hour * HOUR_MS + HOUR_MS / 2);
    r.e.lines_ended(3);
    r.e.use_line(true);
    (r, (hour + 1) * HOUR_MS)
}

/// The classes asked for now, as the one request in flight says.
fn asked(r: &Read) -> Vec<(Class, usize)> {
    let mut asked = vec![];
    for (pending, request) in r.e.inflight_requests().values() {
        if let (Pending::LineTokens, Request::GetSendTokens(request)) = (pending, request) {
            let of = |b: &pb::TokenBatch| (Class::from_u32(b.class).unwrap(), b.blinded.len());
            asked.extend(request.batches.iter().map(of));
        }
    }
    asked
}

/// The answer to what is asked, for these.
fn given(r: &Read, key: &TokenKey, ended: u64, period: u64) -> pb::SendTokens {
    let asked = r.e.inflight_requests().values();
    let batches = asked.filter_map(|(pending, request)| match (pending, request) {
        (Pending::LineTokens, Request::GetSendTokens(asked)) => Some(asked.batches.clone()),
        _ => None,
    });
    let issued = batches.flatten().map(|batch| {
        let class = Class::from_u32(batch.class).unwrap();
        let info = tokens::info_by_line(class, ended, period);
        let issued = key.issue(&info, &batch.blinded).unwrap();
        pb::IssuedTokens {
            evaluated: issued.evaluated,
            proof: issued.proof,
            ..Default::default()
        }
    });
    pb::SendTokens {
        key: key.public().to_vec(),
        rights: 0,
        ended,
        period,
        batches: issued.collect(),
        places: Vec::new(),
    }
}

fn answers(r: &mut Read, answer: pb::SendTokens) {
    let to = |p: &Pending| matches!(p, Pending::LineTokens);
    r.answer(to, Reply::SendTokens(answer));
}

/// The server answers as it should.
fn gives(r: &mut Read, key: &TokenKey, ended: u64) {
    let period = tokens::period(r.e.now());
    let answer = given(r, key, ended, period);
    answers(r, answer);
}

/// Runs the engine to `until` (ms) by its own wake-ups, which are answered;
/// what was asked for, and when.
fn runs(r: &mut Read, key: &TokenKey, until: u64) -> Vec<(u64, Vec<(Class, usize)>)> {
    let mut all = vec![];
    loop {
        let now = r.e.now_ms();
        r.e.tick(now);
        let asks = asked(r);
        if !asks.is_empty() {
            all.push((now, asks));
            let ended = r.e.line.ended();
            gives(r, key, ended);
        }
        if now >= until {
            return all;
        }
        let next = r.e.next_wakeup().unwrap_or(until);
        r.e.set_time(next.clamp(now + 1, until));
    }
}

/// The pass that `frame` shows.
fn shown(frame: &[u8]) -> pb::TokenPayment {
    let frame = pb::ClientFrame::decode(frame).unwrap();
    let Some(Request::OpenLine(open)) = frame.request else {
        panic!("it shows a pass")
    };
    open.pass.unwrap()
}

fn of_line(space: u64, frame: Frame) -> Vec<u8> {
    let frame = Some(frame);
    pb::ServerFrame { space, frame }.encode_to_vec()
}

fn replied(to: &[u8], reply: Reply) -> Vec<u8> {
    let asked = pb::ClientFrame::decode(to).unwrap();
    let response = pb::Response {
        request_id: asked.request_id,
        result: Some(reply),
    };
    of_line(0, Frame::Response(response))
}

fn refusal(code: ErrorCode) -> Reply {
    Reply::Error(pb::Error {
        code: code.into(),
        ..Default::default()
    })
}

/// A line opens at once as the app starts; all else is asked for at a moment of
/// the app's own, the same each hour whatever was used.
#[test]
fn a_line_needs_a_pass_and_as_many_tokens_every_hour() {
    let key = TokenKey::generate();
    let (mut r, turns) = uses_a_line();
    let now = r.e.now_ms();
    assert_eq!(asked(&r), [(Class::Line, 1)]);
    assert!(r.e.line_frame().is_none(), "before it came");
    let all = runs(&mut r, &key, now + WINDOW_MS);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(all[1].1, [(Class::Talk, 30)]);
    let pass = shown(&r.e.line_frame().unwrap());
    assert_eq!((pass.ended, pass.rights, pass.tokens.len()), (3, 0, 1));
    assert_eq!(pass.period + 1, turns / HOUR_MS);
    // The same opens the next line, while its hour lasts.
    assert_eq!(shown(&r.e.line_frame().unwrap()), pass);

    let all = runs(&mut r, &key, turns + WINDOW_MS);
    let (at, asks) = &all[0];
    assert!((turns..turns + WINDOW_MS).contains(at), "{at} {turns}");
    assert_eq!(asks[..], [(Class::Line, 1), (Class::Talk, 30)]);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(shown(&r.e.line_frame().unwrap()).period, turns / HOUR_MS);
}

#[test]
fn a_pass_opens_lines_for_ten_minutes_after_its_hour() {
    let key = TokenKey::generate();
    let (mut r, turns) = uses_a_line();
    gives(&mut r, &key, 3);
    for (after, good) in [(0, true), (599, true), (600, false)] {
        r.e.set_time(turns + after * 1000);
        assert_eq!(r.e.line_frame().is_some(), good, "{after}");
    }
}

/// They name nobody only as long as everybody's are alike.
#[test]
fn what_would_tell_whose_it_is_is_never_shown() {
    let key = TokenKey::generate();
    for odd in 0..5 {
        let (mut r, _) = uses_a_line();
        let hour = tokens::period(r.e.now());
        let answer = match odd {
            // For another hour, after a rise nobody else was told of, or with
            // some rights.
            0 => given(&r, &key, 3, hour + 1),
            1 => given(&r, &key, 2, hour),
            2 => pb::SendTokens {
                rights: 1,
                ..given(&r, &key, 3, hour)
            },
            // Made with another key than the one it names.
            3 => pb::SendTokens {
                key: TokenKey::generate().public().to_vec(),
                ..given(&r, &key, 3, hour)
            },
            // None at all.
            _ => pb::SendTokens {
                batches: vec![],
                ..given(&r, &key, 3, hour)
            },
        };
        answers(&mut r, answer);
        assert!(r.e.line_frame().is_none(), "{odd}");
        assert!(asked(&r).is_empty(), "not at once: {odd}");
        let until = r.e.now_ms() + WINDOW_MS;
        runs(&mut r, &key, until);
        assert!(r.e.line_frame().is_some(), "asked for again: {odd}");
    }
}

#[test]
fn passes_that_were_ended_are_fetched_anew_at_once() {
    let key = TokenKey::generate();
    let (mut r, _) = uses_a_line();
    let until = r.e.now_ms() + WINDOW_MS;
    runs(&mut r, &key, until);
    assert!(r.e.pay_on_line(2).is_some());
    r.e.lines_ended(4);
    assert!(r.e.line_frame().is_none());
    assert!(r.e.pay_on_line(2).is_none());
    r.e.tick(r.e.now_ms());
    assert_eq!(asked(&r), [(Class::Line, 1)]);
    gives(&mut r, &key, 4);
    assert_eq!(shown(&r.e.line_frame().unwrap()).ended, 4);
    // One of before that comes late changes nothing.
    r.e.lines_ended(3);
    assert_eq!(shown(&r.e.line_frame().unwrap()).ended, 4);
}

#[test]
fn a_text_is_paid_with_tokens_nobody_shows_twice() {
    let key = TokenKey::generate();
    let (mut r, turns) = uses_a_line();
    runs(&mut r, &key, turns - 1);
    let mut inputs = std::collections::BTreeSet::new();
    for _ in 0..10 {
        let paid = r.e.pay_on_line(3).unwrap();
        assert_eq!(paid.tokens.len(), 3);
        inputs.extend(paid.tokens.into_iter().map(|t| t.input));
    }
    assert_eq!(inputs.len(), 30);
    assert!(r.e.pay_on_line(1).is_none());
}

/// A server that ends passes again and again tells by who asks next.
#[test]
fn a_number_that_rises_too_often_is_told() {
    let (mut r, _) = uses_a_line();
    let told = |r: &Read| {
        let notice = Event::Notice(Notice::TrackingSenders);
        r.e.events().iter().filter(|e| **e == notice).count()
    };
    let at = r.e.now_ms();
    for n in 1..=24 {
        r.e.set_time(at + n * 60_000);
        r.e.lines_ended(3 + n);
    }
    assert_eq!(told(&r), 0);
    for n in 25..=27 {
        r.e.set_time(at + n * 60_000);
        r.e.lines_ended(3 + n);
    }
    assert_eq!(told(&r), 1, "and once");
}

#[test]
fn a_connection_that_drops_asks_again_on_the_next() {
    let key = TokenKey::generate();
    let (mut r, _) = uses_a_line();
    assert_eq!(asked(&r).len(), 1);
    r.e.disconnected();
    assert!(asked(&r).is_empty());
    r.e.set_signed_in(true);
    let now = r.e.now_ms();
    r.e.tick(now);
    assert_eq!(asked(&r), [(Class::Line, 1)]);
    gives(&mut r, &key, 3);
    assert!(r.e.line_frame().is_some());
}

/// An engine of a conversation, and an app that doesn't use one, ask for
/// nothing.
#[test]
fn only_an_account_that_uses_a_line_asks_for_passes() {
    let mut r = Read::joined();
    r.e.pump();
    assert!(asked(&r).is_empty());
    r.e.set_space(7);
    r.e.use_line(true);
    assert!(asked(&r).is_empty());
}

#[test]
fn a_line_opens_conversations_by_what_each_ones_key_signs() {
    let key = TokenKey::generate();
    let (mut r, _) = uses_a_line();
    gives(&mut r, &key, 3);
    let server = r.e.server_name().to_string();
    let (here, there) = (SigningKey::generate(), SigningKey::generate());
    let members = [SigningKey::generate(), SigningKey::generate()].map(|k| k.public());
    let seats = [
        LineSeat {
            space: 5,
            member: members[0],
            key: &here,
        },
        LineSeat {
            space: 9,
            member: members[1],
            key: &there,
        },
    ];
    assert!(r.e.open_on_line(&seats).is_empty(), "before it is open");
    let open = |server_name: &str| {
        Reply::LineOpen(pb::LineOpen {
            challenge: vec![8; 32],
            server_name: server_name.into(),
            good_for: 900,
        })
    };
    // One that asks for what opens conversations elsewhere gets nothing.
    let frame = r.e.line_frame().unwrap();
    assert!(
        r.e.line_said(&replied(&frame, open("elsewhere.example")))
            .is_err()
    );
    assert!(r.e.open_on_line(&seats).is_empty());
    r.e.line_lost();

    let frame = r.e.line_frame().unwrap();
    let said = r.e.line_said(&replied(&frame, open(&server))).unwrap();
    assert_eq!(said, LineSaid::Open { good_for: 900 });
    let frames = r.e.open_on_line(&seats);
    assert_eq!(frames.len(), 1);
    let asked = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
    assert_eq!(asked.space, 0);
    let Some(Request::OpenSpaces(asked)) = asked.request else {
        panic!("it opens spaces")
    };
    for (seat, asked) in seats.iter().zip(asked.spaces) {
        let by = PublicKey::from_bytes(&asked.device_key).unwrap();
        assert_eq!(by, seat.key.public());
        let signed = asked.signature.unwrap();
        let says = by.verify(Purpose::LineSpace, &signed).unwrap();
        let says = pb::LineSpace::decode(says).unwrap();
        assert_eq!(says.challenge, [8; 32]);
        assert_eq!(says.server_name, server);
        assert_eq!(
            (says.space, says.member),
            (seat.space, seat.member.to_vec())
        );
    }
    let many = vec![seats[0]; 450];
    assert_eq!(r.e.open_on_line(&many).len(), 3);

    let opened = pb::SpacesOpened {
        spaces: vec![
            pb::SpaceOpened {
                space: 5,
                result: Some(pb::space_opened::Result::Ready(Default::default())),
            },
            pb::SpaceOpened {
                space: 9,
                result: Some(pb::space_opened::Result::Error(pb::Error {
                    message: "It isn't there.".into(),
                    ..Default::default()
                })),
            },
        ],
    };
    let said = replied(&frames[0], Reply::SpacesOpened(opened));
    assert_eq!(
        r.e.line_said(&said).unwrap(),
        LineSaid::Spaces(vec![
            (5, Ok(Default::default())),
            (9, Err("It isn't there.".into()))
        ])
    );
    r.e.line_lost();
    assert!(r.e.open_on_line(&seats).is_empty(), "the next asks anew");
}

#[test]
fn what_a_line_says_of_itself_is_told_from_what_is_a_spaces() {
    let (mut r, _) = uses_a_line();
    let why = pb::space_closed::Why::Taken;
    let closed = Frame::SpaceClosed(pb::SpaceClosed { why: why.into() });
    for (frame, said) in [
        (of_line(0, Frame::LineOld(pb::LineOld {})), LineSaid::Old),
        (of_line(5, closed), LineSaid::Closed { space: 5, why }),
        (
            of_line(5, Frame::Event(Default::default())),
            LineSaid::Space(5),
        ),
        (
            of_line(0, Frame::Event(Default::default())),
            LineSaid::Nothing,
        ),
    ] {
        assert_eq!(r.e.line_said(&frame).unwrap(), said);
    }
    assert!(r.e.line_said(&[0xff; 9]).is_err());
}

/// A pass the server takes no more isn't shown again and again.
#[test]
fn a_pass_that_is_refused_is_let_go_of_where_it_ended() {
    let key = TokenKey::generate();
    for (code, kept) in [
        (ErrorCode::StaleToken, false),
        (ErrorCode::NotPermitted, false),
        (ErrorCode::RateLimited, true),
        (ErrorCode::Internal, true),
    ] {
        let (mut r, _) = uses_a_line();
        gives(&mut r, &key, 3);
        let frame = r.e.line_frame().unwrap();
        let said = r.e.line_said(&replied(&frame, refusal(code))).unwrap();
        assert_eq!(said, LineSaid::Refused { code: code.into() });
        assert_eq!(r.e.line_frame().is_some(), kept, "{code:?}");
        assert_eq!(asked(&r).is_empty(), kept, "{code:?}");
    }
}
