//! Tests of what goes out sealed, and what pays for it.

use moose_core::tokens::{Blinded, TokenKey};
use moose_proto::v1::community_entry::Change;

use super::super::wallet::*;
use super::*;
use crate::engine::tests::{T0, engine};
use crate::names::names_keys::Read;
use crate::{Engine, Event, Frame, Queued, Reply};

impl Engine {
    /// Whether a short text goes sealed now, or else only with the person's
    /// name, which is asked; none where it waits for tokens on their way.
    fn sealed_plan(&mut self, channel: Id) -> Option<bool> {
        let text = Paying {
            count: 1,
            ..Default::default()
        };
        match self.text_plan(channel, &text) {
            TextPlan::Sealed(_) => Some(true),
            TextPlan::Ask(_) => Some(false),
            TextPlan::Wait => None,
            other => panic!("{other:?}"),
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

/// The owner, who pins `what` with sealed sending on.
fn pinning() -> (Read, u64, u64) {
    let mut r = Read::owned();
    r.e.outbox_mut().sealing.on = true;
    let hour = tokens::period(r.e.now()) + 1;
    at(&mut r, hour, 1800);
    let (head, channel) = (r.log().head_sequence, r.channel);
    let pins = Outgoing::Pins(pb::Content::default(), [5; 16]);
    r.e.outbox_mut().queue_mut(channel).push_back(pins);
    (r, hour, head)
}

#[test]
fn pins_go_with_tokens_of_their_own_and_never_signed_in() {
    let key = TokenKey::generate();
    let (mut r, hour, head) = pinning();
    let (ch, rights) = (r.channel, r.log().rights);
    assert!(r.send_queued(head).is_none(), "they wait for tokens");
    let asked = r.e.outbox().sealing.fetching.as_ref().expect("it asked");
    let pins = |(of, class, _): &(Id, Class, Blinded)| (*of, *class) == (ch, Class::Pin);
    assert!(asked.iter().any(pins));
    answer(&mut r, &key, hour, rights);
    assert!(r.send_queued(head).is_none(), "nothing goes signed in");
    let posted = r.e.take_sealed().pop().expect("they go sealed").1;
    let frame = pb::ClientFrame::decode(posted.as_slice()).unwrap();
    let Some(Request::SendMessage(sent)) = frame.request else {
        panic!("no pins");
    };
    assert!(sent.pins && sent.payment.is_some());
    assert_eq!(sent.send_id, [5; 16]);

    // The server doesn't take the tokens: it isn't told who pins.
    let refusal = pb::Error {
        code: ErrorCode::NotPermitted.into(),
        ..Default::default()
    };
    let sends = |p: &Pending| matches!(p, Pending::Send { .. });
    r.e.events_mut().clear();
    r.answer(sends, Reply::Error(refusal));
    r.e.send_next(ch).unwrap();
    let (_, events) = r.e.take();
    assert!(r.e.take_sealed().is_empty());
    assert!(r.e.outbox().front(ch).is_none());
    let told =
        |e: &Event| matches!(e, Event::Failed { message, .. } if message == crate::NOT_PINNED);
    assert!(events.iter().any(told), "{events:?}");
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
    let texts = |(of, class, _): &&(Id, Class, Blinded)| (*of, *class) == (ch, Class::Send);
    let (.., blinded) = asked.iter().find(texts).expect("a batch for its texts");
    let needs = tokens::tokens_for_message(bytes, true);
    assert!(needs > 1 && blinded.blinded.len() >= needs);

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

fn refuse_as_sealed(r: &mut Read) {
    let refusal = pb::Error {
        code: ErrorCode::SendSignedIn.into(),
        ..Default::default()
    };
    let sends = |p: &Pending| matches!(p, Pending::Send { .. });
    r.answer(sends, Reply::Error(refusal));
}

/// Sends `text` sealed, and has the server take it only signed in.
fn refused_as_sealed(r: &mut Read, text: &str) {
    let (ch, head) = (r.channel, r.log().head_sequence);
    r.e.queue_text(ch, Queued::text(text));
    assert!(r.send_queued(head).is_none(), "it goes sealed");
    assert_eq!(r.e.take_sealed().len(), 1);
    refuse_as_sealed(r);
    // It waits until the log has been read, which may explain this.
    assert!(r.send_queued(head).is_none(), "it went before the log");
    read_no_entries(r);
}

/// The server's log holds nothing this device hasn't read.
fn read_no_entries(r: &mut Read) {
    let fetch = |p: &Pending| matches!(p, Pending::Entries);
    r.answer(fetch, Reply::Entries(pb::Entries::default()));
}

/// A server that takes a text only signed in, with no slow mode in the
/// log, gets it so only as its writer says; the next goes sealed again.
#[test]
fn a_text_the_server_takes_only_signed_in_asks_first() {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1800);
    let (ch, rights) = (r.channel, r.log().rights);
    let head = r.log().head_sequence;
    assert_eq!(r.e.sealed_plan(ch), None);
    answer(&mut r, &key, hour, rights);
    refused_as_sealed(&mut r, "one");
    let (_, events) = r.e.take();
    assert!(events.iter().any(|e| matches!(e, Event::CommunityChanged)));
    assert!(r.send_queued(head).is_none(), "it asks");
    assert_eq!(r.e.held_for_signed(ch).len(), 1);

    let now = r.e.now_ms();
    r.e.send_signed(ch, now);
    assert!(r.e.held_for_signed(ch).is_empty());
    assert!(r.send_queued(head).is_some(), "it goes signed in");
    r.accept(100, r.e.now());
    refused_as_sealed(&mut r, "two");
    assert!(r.send_queued(head).is_none(), "it asks again");
}

/// The entry that turned slow mode on may come after the refusal.
#[test]
fn a_text_the_server_takes_only_signed_in_goes_where_the_log_has_slow_mode() {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1800);
    let (ch, rights) = (r.channel, r.log().rights);
    let head = r.log().head_sequence;
    assert_eq!(r.e.sealed_plan(ch), None);
    answer(&mut r, &key, hour, rights);
    r.e.queue_text(ch, Queued::text("one"));
    assert!(r.send_queued(head).is_none(), "it goes sealed");
    assert_eq!(r.e.take_sealed().len(), 1);
    refuse_as_sealed(&mut r);
    assert!(r.send_queued(head).is_none(), "it went before the log");
    let by = r.owner_key();
    let edit = pb::EditChannel {
        channel: ch,
        slowmode_seconds: Some(5),
        ..Default::default()
    };
    r.write(&by, Change::EditChannel(edit), None);
    read_no_entries(&mut r);
    assert!(r.e.held_for_signed(ch).is_empty());
    let head = r.log().head_sequence;
    assert!(r.send_queued(head).is_some(), "it goes signed in");
}

#[test]
fn keeping_what_waits_gives_the_messages_back_and_sends_nothing() {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1800);
    let (ch, rights) = (r.channel, r.log().rights);
    assert_eq!(r.e.sealed_plan(ch), None);
    answer(&mut r, &key, hour, rights);
    refused_as_sealed(&mut r, "before");
    let held = r.e.held_for_signed(ch);
    assert_eq!(held.len(), 1);
    let now = r.e.now_ms();
    assert_eq!(r.e.keep_for_signed(ch, now), held);
    // The app takes it into a field.
    assert!(r.e.take_back(&held[0]).is_some());
    assert!(r.e.held_for_signed(ch).is_empty());
    let head = r.log().head_sequence;
    assert!(r.send_queued(head).is_none());
}

#[test]
fn what_the_person_agreed_to_is_kept_over_a_restart() {
    for agreed in [false, true] {
        let text = Queued {
            agreed,
            ..Queued::text("later")
        };
        let restored = Queued::restored(text.saved(), text.send_id);
        assert_eq!(restored.agreed, agreed);
    }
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
            ..Default::default()
        }
    });
    let answer = pb::SendTokens {
        key: key.public().to_vec(),
        rights,
        ended: 0,
        period,
        batches: batches.collect(),
        places: Vec::new(),
    };
    r.e.tokens_came(answer);
}

/// Has `of`, answers that help nothing, come until a text in `channel` isn't
/// kept waiting for more.
fn passed_answers(r: &mut Read, channel: Id, of: impl Fn(&mut Read)) {
    for _ in 0..PASSED_ANSWERS {
        of(r);
        assert_eq!(r.e.sealed_plan(channel), None, "it asks once more");
    }
    of(r);
    assert_eq!(r.e.sealed_plan(channel), Some(false));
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
        r.e.outbox_mut().sealing.fixed_for = Some((rights, 0));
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
    let first = r.e.read_pass(0, now_ms);
    if first != crate::ReadPass::Coming {
        return first;
    }
    answer(&mut r, &key, hour, rights);
    r.e.read_pass(0, now_ms)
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
    passed_answers(&mut r, ch, |r| answer(r, &key, hour - 1, rights));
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
    passed_answers(&mut r, ch, |r| answer(r, &key, hour + 3, rights));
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
    let ch = r.channel;
    assert_eq!(r.e.sealed_plan(ch), None);
    passed_answers(&mut r, ch, |r| answer(r, &key, hour - 1, rights));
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
    assert_eq!(r.e.sealed_plan(ch), None, "before a tick");
    at(&mut r, hour, 130);
    assert_eq!(r.e.sealed_plan(ch), Some(false), "it lasts");
    let (mut r, hour) = holds_tokens_as_the_hour_turns(&key);
    r.e.hear_server_clock(r.e.now() - 600, r.e.now());
    r.e.tick((hour * tokens::PERIOD_SECONDS + 100) * 1000);
    assert!(r.e.sealing_wakeup().is_some_and(|at| at > r.e.now_ms()));
    assert_eq!(r.e.sealed_plan(ch), None, "after one");
    at(&mut r, hour, 130);
    assert_eq!(r.e.sealed_plan(ch), Some(false), "it lasts after one");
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
    assert_eq!(r.e.sealing_wakeup(), Some(r.e.now_ms() + 100_000));
    // A clock that is behind: at the server's hour.
    r.e.hear_server_clock(now - 3550, now);
    assert_eq!(r.e.sealing_wakeup(), Some(r.e.now_ms() + 50_000));
    // It mostly ends within seconds; then the person is asked.
    assert_eq!(r.e.sealed_plan(r.channel), None);
    let asks = r.e.now_ms() + TOKENS_WAIT_MS;
    assert_eq!(r.e.sealing_wakeup(), Some(asks));
    r.e.set_time(asks);
    assert_eq!(r.e.sealed_plan(r.channel), Some(false));
    assert!(r.e.outbox().sealing.fetching.is_none());
}

#[test]
fn a_text_waits_for_no_tokens_that_are_no_use() {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1800);
    let ch = r.channel;
    // For rights older than the log's.
    r.e.community_mut().as_mut().unwrap().rights = 7;
    assert_eq!(r.e.sealed_plan(ch), None);
    passed_answers(&mut r, ch, |r| answer(r, &key, hour, 6));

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
    let batch = |(channel, class, b): &(Id, Class, Blinded)| (*channel, *class, b.blinded.len());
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
        places: Vec::new(),
    });
}

#[test]
fn a_channel_out_of_tokens_asks_for_its_own_alone() {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1800);
    let (ch, rights) = (r.channel, r.log().rights);
    assert_eq!(r.e.sealed_plan(ch), None);
    answer(&mut r, &key, hour, rights);
    let held = r.e.outbox().sealing.wallet[&(ch, Class::Send)].len();
    assert!(r.e.outbox_mut().pay(ch, Class::Send, held).is_some());
    assert!(r.e.outbox_mut().pay(ch, Class::Send, 1).is_none());

    assert_eq!(r.e.sealed_plan(ch), None);
    // With what wakes people by it, so that it needn't ask for that then.
    let asked = [
        (ch, Class::Send, more_of(Class::Send)),
        (0, Class::WakeHere, more_of(Class::WakeHere)),
    ];
    assert_eq!(fetched(&r), asked);
    answer_with_none(&mut r, &key, hour, rights);
    assert_eq!(r.e.sealed_plan(ch), Some(false));
    assert!(r.e.outbox().sealing.fetching.is_none(), "not asked again");
}

/// The files announced since the last call, and whether each goes sealed.
fn announced(r: &mut Read) -> Vec<bool> {
    let posted =
        r.e.take_sealed()
            .into_iter()
            .filter_map(|(_, frame)| pb::ClientFrame::decode(frame.as_slice()).unwrap().request);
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
        paid: 0,
        refusals: 0,
        word: Word::default(),
    });
    (r, hour)
}

/// What waits in the channel is asked about, and may go with the name.
fn send_signed(r: &mut Read) {
    assert_eq!(r.e.asks_to_sign(r.channel), Some(Question::Asks));
    r.e.send_signed(r.channel, r.e.now_ms());
    assert_eq!(r.e.asks_to_sign(r.channel), None);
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

#[test]
fn a_file_whose_tokens_are_refused_is_announced_again_and_then_asks() {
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
        assert_eq!(announced(&mut r), [] as [bool; 0], "{code:?}, twice");
        send_signed(&mut r);
        assert_eq!(announced(&mut r), [false], "{code:?}, as agreed");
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
fn with_no_sealed_path_a_text_and_a_file_ask_at_once() {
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
    assert_eq!(announced(&mut r), [] as [bool; 0]);
    send_signed(&mut r);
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
        places: Vec::new(),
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

    // After the server went back, it names none until its key is known.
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

    // In a conversation none is, until its log lists this device.
    e.outbox_mut().sealing.fetching = None;
    e.set_space(5);
    assert_eq!(e.sealing_wakeup(), None);
}

/// At which second of the hour something was asked for, and what.
type Asked = (u64, Vec<(Id, Class, usize)>);

/// What a device asks for in an hour, at each moment it does: how far into the
/// hour, and the batches. It sends `texts` as the hour's tokens have come.
fn fetched_in_an_hour(texts: usize) -> Vec<Asked> {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1);
    r.e.set_signed_in(true);
    r.e.set_member(true);
    let (ch, rights) = (r.channel, r.log().rights);
    let mut all = Vec::new();
    for seconds in (1..tokens::PERIOD_SECONDS + 330).step_by(30) {
        at(&mut r, hour, seconds);
        r.e.sealing_tick();
        if r.e.outbox().sealing.fetching.is_some() {
            all.push((seconds, fetched(&r)));
            answer(
                &mut r,
                &key,
                hour + seconds / tokens::PERIOD_SECONDS,
                rights,
            );
        }
        if seconds == 1 && texts > 0 {
            let paid = r.e.outbox_mut().pay(ch, Class::Send, texts);
            assert!(paid.is_some());
        }
    }
    all
}

/// Of two devices of which one writes, both ask for the same as they start and
/// at the next hour; only at a look does the one ask for more.
#[test]
fn two_devices_fetch_alike() {
    let quiet = fetched_in_an_hour(0);
    let [(1, starts), (next, hourly)] = &quiet[..] else {
        panic!("{quiet:?}");
    };
    assert_eq!(starts, hourly);
    assert!((3600..3930).contains(next), "{next}");
    for texts in [1, 4] {
        assert_eq!(fetched_in_an_hour(texts).len(), 2, "{texts} leave half");
    }
    let writes = fetched_in_an_hour(5);
    let [(1, first), (look, more), (_, last)] = &writes[..] else {
        panic!("{writes:?}");
    };
    assert_eq!([first, last], [starts, hourly]);
    assert!((600..=750).contains(look), "at {look} s");
    let [(_, Class::Send, 16), (0, Class::WakeHere, 8)] = more[..] else {
        panic!("{more:?}");
    };
}

/// Queues the texts `said`, sent signed in where they may be.
fn says(r: &mut Read, text: &str) -> Option<pb::SendMessage> {
    r.e.queue_text(r.channel, Queued::text(text));
    let head = r.log().head_sequence;
    r.send_queued(head).map(|(sent, _)| sent)
}

/// Lets time go to the next look, at which the device asks.
fn looks(r: &mut Read) {
    r.e.sealing_tick();
    let look = r.e.outbox().sealing.look_at.expect("one is due");
    r.e.set_time(look);
    r.e.sealing_tick();
    assert!(r.e.outbox().sealing.fetching.is_some(), "it asks again");
}

/// Where the server gives no tokens, nothing goes with the person's name
/// before they say so; told to wait, it goes sealed once it can.
#[test]
fn withheld_tokens_ask_first() {
    let key = TokenKey::generate();
    for waits in [false, true] {
        let (mut r, hour) = file_waiting(1800);
        r.e.set_signed_in(true);
        r.e.set_member(true);
        let (ch, rights) = (r.channel, r.log().rights);
        let head = r.log().head_sequence;
        assert!(says(&mut r, "hello").is_none());
        answer_with_none(&mut r, &key, hour, rights);
        assert!(r.send_queued(head).is_none(), "nothing goes signed in");
        if r.e.outbox().sealing.fetching.is_some() {
            // For the file and for the text, one after the other.
            answer_with_none(&mut r, &key, hour, rights);
            assert!(r.send_queued(head).is_none());
        }
        assert_eq!(announced(&mut r), [] as [bool; 0]);
        assert_eq!(r.e.asks_to_sign(ch), Some(Question::Asks));
        assert_eq!(r.e.held_for_signed(ch).len(), 1);

        if !waits {
            send_signed(&mut r);
            assert!(r.send_queued(head).is_some(), "it goes as agreed");
            continue;
        }
        r.e.wait_unsigned(ch, r.e.now_ms());
        assert_eq!(r.e.asks_to_sign(ch), Some(Question::Waits));
        assert!(r.send_queued(head).is_none());
        looks(&mut r);
        answer(&mut r, &key, hour, rights);
        assert!(r.send_queued(head).is_none(), "nor does it now");
        let posted = r.e.take_sealed().into_iter().map(|(_, frame)| {
            let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            matches!(frame.request, Some(Request::SendMessage(_)))
        });
        assert!(posted.collect::<Vec<_>>().contains(&true), "it goes sealed");
        assert_eq!(r.e.asks_to_sign(ch), None);
    }
}

/// A deletion that can only tell who sent the message waits as a text does.
#[test]
fn a_deletion_the_server_gives_no_tokens_for_asks_first() {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1800);
    let (ch, rights) = (r.channel, r.log().rights);
    let head = r.log().head_sequence;
    let now = r.e.now_ms();
    r.e.delete_message(ch, &[(7, [1; 16])], None, Signing::Never, now);
    assert!(r.send_queued(head).is_none());
    answer_with_none(&mut r, &key, hour, rights);
    assert!(r.send_queued(head).is_none());
    assert!(r.e.outbox().front(ch).is_some(), "it stays queued");
    send_signed(&mut r);
    let (sent, _) = r.send_queued(head).expect("it goes as agreed");
    assert!(sent.payment.is_none() && !sent.deletes.is_empty());
}

/// Who writes in slow mode is said there all the time.
#[test]
fn slow_mode_asks_nothing() {
    let (mut r, _) = sender(1800);
    let by = r.owner_key();
    let edit = pb::EditChannel {
        channel: r.channel,
        slowmode_seconds: Some(5),
        ..Default::default()
    };
    r.write(&by, Change::EditChannel(edit), None);
    r.e.outbox_mut().sealing.withheld = true;
    let sent = says(&mut r, "slowly").expect("it goes at once");
    assert!(sent.payment.is_none());
    assert_eq!(r.e.asks_to_sign(r.channel), None);
}

/// Who writes as others' rights narrowed asks at once, for five more channels
/// too, and for each the same; the rest follows within five minutes.
#[test]
fn after_a_ban_decoys_go_along() {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1800);
    r.e.set_signed_in(true);
    r.e.set_member(true);
    let by = r.owner_key();
    for n in 0..9 {
        let another = crate::names::names_keys::channel(&format!("room {n}"));
        r.write(&by, another, None);
    }
    let (ch, rights) = (r.channel, r.log().rights);
    r.e.sealing_tick();
    let all = fetched(&r);
    answer(&mut r, &key, hour, rights);
    assert_eq!(r.e.sealed_plan(ch), Some(true));

    let empty = pb::SetCommunity::default();
    r.write(&by, Change::SetCommunity(empty), None);
    let narrowed = r.log().rights;
    assert!(narrowed > rights);
    r.e.sealing_tick();
    r.e.outbox_mut().sealing.fetching = None;
    assert_eq!(r.e.sealed_plan(ch), None);
    let first = fetched(&r);
    let of = |channel: Id| -> Vec<(Class, usize)> {
        let of = first.iter().filter(|b| b.0 == channel);
        of.map(|b| (b.1, b.2)).collect()
    };
    let channels: std::collections::BTreeSet<Id> = first.iter().map(|b| b.0).collect();
    assert_eq!(channels.len(), 1 + 1 + DECOYS, "{first:?}");
    for &channel in channels.iter().filter(|c| **c != 0) {
        assert_eq!(of(channel), of(ch), "{channel}");
    }
    answer(&mut r, &key, hour, narrowed);
    assert_eq!(r.e.sealed_plan(ch), Some(true));

    r.e.set_time(r.e.now_ms() + WINDOW_MS);
    r.e.sealing_tick();
    let rest = fetched(&r);
    let those = |b: &[(Id, Class, usize)]| -> std::collections::BTreeSet<(Id, Class)> {
        let those = b.iter().filter(|b| !b.1.is_pass());
        those.map(|b| (b.0, b.1)).collect()
    };
    assert!(those(&rest).is_disjoint(&those(&first)));
    assert_eq!(&those(&rest) | &those(&first), those(&all));
}

/// Who had all that one person gets isn't asked for their name: their text
/// waits for the next hour.
#[test]
fn who_had_all_of_an_hour_waits_and_is_told_how_long() {
    let key = TokenKey::generate();
    let (mut r, hour) = sender(1800);
    let (ch, rights) = (r.channel, r.log().rights);
    let head = r.log().head_sequence;
    assert!(says(&mut r, "too much").is_none());
    let asked = r.e.outbox().sealing.fetching.as_ref().unwrap().len();
    let none = pb::IssuedTokens {
        wait_seconds: 1800,
        ..Default::default()
    };
    r.e.tokens_came(pb::SendTokens {
        key: key.public().to_vec(),
        rights,
        period: hour,
        batches: vec![none; asked],
        ..Default::default()
    });
    assert!(r.send_queued(head).is_none());
    assert_eq!(r.e.asks_to_sign(ch), None);
    let until = r.e.now_ms() + 1_800_000;
    assert_eq!(r.e.outbox().held_until(ch, r.e.now_ms()), Some(until));
    assert!(r.e.outbox().sealing.fetching.is_none(), "nor asks again");
}

/// Pins are asked for as texts are: a device that made one more than half of
/// those it held asks again at the next look, and for no other reason.
#[test]
fn pins_used_up_are_asked_for_at_a_look() {
    let key = TokenKey::generate();
    let (mut r, hour, _) = pinning();
    r.e.set_signed_in(true);
    r.e.set_member(true);
    let (ch, rights) = (r.channel, r.log().rights);
    r.e.outbox_mut().queue_mut(ch).clear();
    r.e.sealing_tick();
    assert!(fetched(&r).contains(&(ch, Class::Pin, 2)));
    answer(&mut r, &key, hour, rights);
    // A report's is not: that it was asked for would tell of the report.
    assert!(r.e.outbox_mut().pay(0, Class::Report, 1).is_some());
    assert!(r.e.outbox_mut().pay(ch, Class::Pin, 2).is_some());
    looks(&mut r);
    assert_eq!(fetched(&r), [(ch, Class::Pin, more_of(Class::Pin))]);
}
