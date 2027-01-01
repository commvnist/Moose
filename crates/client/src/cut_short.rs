//! Tests of what a connection or an app cut short, or a change made
//! meanwhile, leaves behind: nothing is lost untold, sent twice or stuck.

use moose_core::community::decode_entry;
use moose_core::encryption::Head;
use moose_core::keys::{Purpose, SigningKey};

use super::*;
use crate::engine::tests::engine;
use crate::names::names_keys::{Read, channel};
use crate::requests::failed::tests::{failure, told};

/// A slot goes on to its next step only by the answer to the one before:
/// else a text goes out twice, and the second answer takes the text
/// behind it, which was never sent, off the queue.
#[test]
fn history_refused_while_a_text_is_out_sends_nothing_twice() {
    let mut r = Read::owned();
    let (slot, now) = (r.channel, r.e.now_ms());
    let group =
        r.e.device()
            .create_group(slot, 0, Head::of(r.log()))
            .unwrap();
    let s = r.e.slots_mut().entry(slot).or_default();
    *s.group_mut() = Some(group);
    *s.busy_mut() = true;
    *s.again_mut() = false;
    r.e.channels_mut().entry(slot).or_default().set_ready(true);
    r.e.send_text(slot, "one", now);
    r.e.send_text(slot, "two", now);
    r.e.clear_queued_requests();
    r.e.clear_inflight_requests();
    let sends = |r: &mut Read| {
        let sent = r.requests().into_iter();
        sent.filter(|(_, q)| matches!(q, Request::SendMessage(_)))
            .count()
    };
    *r.e.slots_mut().get_mut(&slot).unwrap().again_mut() = false;
    r.e.send_next(slot).unwrap();
    r.e.load_messages(slot, vec![1]);
    r.e.pump();
    assert_eq!(sends(&mut r), 1);
    let history = |p: &Pending| matches!(p, Pending::History { .. });
    r.answer(history, failure(ErrorCode::NotPermitted));
    assert!(r.e.slots()[&slot].busy(), "the text is still out");
    // Nor by any other way to the next step.
    r.e.send_next(slot).unwrap();
    r.e.pump();
    assert_eq!(sends(&mut r), 0);
}

/// The move itself reaches the device a moment later, and takes the text to
/// the new server.
#[test]
fn a_text_the_server_refuses_while_the_conversation_moves_isnt_given_back() {
    for code in [ErrorCode::SpaceMoving, ErrorCode::SpaceMoved] {
        let mut r = Read::owned();
        let (slot, now) = (r.channel, r.e.now_ms());
        let group =
            r.e.device()
                .create_group(slot, 0, Head::of(r.log()))
                .unwrap();
        let s = r.e.slots_mut().entry(slot).or_default();
        *s.group_mut() = Some(group);
        *s.busy_mut() = false;
        *s.again_mut() = false;
        r.e.channels_mut().entry(slot).or_default().set_ready(true);
        r.e.clear_queued_requests();
        r.e.clear_inflight_requests();
        r.e.events_mut().clear();
        r.e.send_text(slot, "one", now);
        let (mut tries, mut given_back) = (0, 0);
        for second in 0..400 {
            r.e.tick(now + second * 1_000);
            let mut asked = r.requests();
            if asked
                .iter()
                .any(|(_, q)| matches!(q, Request::GetCommits(_)))
            {
                // The group went on nowhere.
                let none = Reply::Commits(pb::Commits::default());
                r.answer(|p| matches!(p, Pending::Commits { .. }), none);
                r.e.pump();
                asked = r.requests();
            }
            let sent = asked
                .iter()
                .filter(|(_, q)| matches!(q, Request::SendMessage(_)))
                .count();
            assert!(sent <= 1);
            tries += sent;
            if sent == 1 {
                r.answer(|p| matches!(p, Pending::Send { .. }), failure(code));
                let told = told(&mut r).into_iter();
                given_back += told.filter(|(text, _)| text.is_some()).count();
            }
            if second == 10 {
                assert!(tries > 5, "{code:?}: {tries} tries");
                assert_eq!(given_back, 0, "{code:?}");
            }
        }
        // One that never comes would leave it waiting unseen.
        assert_eq!(given_back, usize::from(code == ErrorCode::SpaceMoved));
    }
}

/// Asked for again, the same page would come again, as fast as the server
/// answers.
#[test]
fn a_page_of_changes_that_dont_follow_on_isnt_asked_for_again() {
    let mut r = Read::owned();
    let by = r.owner_key();
    let next = r.log().head_sequence + 1;
    let entry = sign_entry(&by, next, Some([7; 32]), r.e.now(), channel("other"));
    r.e.fetch_entries();
    r.e.pump();
    r.requests();
    let page = pb::Entries {
        entries: vec![entry],
        head: Some(pb::Head {
            sequence: next + 5,
            ..Default::default()
        }),
    };
    r.answer(|p| matches!(p, Pending::Entries), Reply::Entries(page));
    let asked = r.requests().into_iter();
    let same = |q: &Request| matches!(q, Request::GetEntries(g) if g.after == next - 1);
    assert_eq!(asked.filter(|(_, q)| same(q)).count(), 0);
}

/// The server hangs up on one who asks for anything before signing in.
#[test]
fn what_was_not_taken_before_a_connection_ended_goes_out_on_no_other() {
    let mut r = Read::owned();
    r.requests();
    r.e.keep_open(r.e.now_ms());
    r.e.disconnected();
    assert_eq!(r.requests().len(), 0);
}

#[test]
fn a_second_answer_to_one_text_leaves_the_next_queued() {
    for refused in [false, true] {
        let mut r = Read::owned();
        let (channel, now) = (r.channel, r.e.now_ms());
        r.e.send_text(channel, "one", now);
        r.e.send_text(channel, "two", now);
        r.e.clear_queued_requests();
        r.e.clear_inflight_requests();
        let ids = r.e.queued().into_iter().map(|u| u.send_id.to_vec());
        let first = ids.collect::<Vec<_>>().swap_remove(0);
        for _ in 0..2 {
            let pending = Pending::Send {
                channel,
                slot: channel,
                send_id: first.clone(),
                hash: [0; 32],
                paid: Vec::new(),
                repeat: true,
                emptied: false,
                names_key: None,
            };
            r.e.request(pending, Request::SendMessage(Default::default()));
        }
        r.e.pump();
        for _ in 0..2 {
            let answer = if refused {
                failure(ErrorCode::NotFound)
            } else {
                Reply::MessageAccepted(pb::MessageAccepted {
                    id: 9,
                    ..Default::default()
                })
            };
            r.answer(|p| matches!(p, Pending::Send { .. }), answer);
        }
        let left = r.e.queued().into_iter().map(|u| u.text.body);
        assert_eq!(left.collect::<Vec<_>>(), ["two"]);
    }
}

/// Closes `channel` to everyone but who runs the place.
fn hidden(channel: Id) -> Change {
    Change::SetOverwrite(pb::SetOverwrite {
        target: Some(pb::set_overwrite::Target::Channel(channel)),
        subject: Some(pb::set_overwrite::Subject::Role(0)),
        allow: 0,
        deny: Permissions::VIEW_CHANNEL.0,
    })
}

/// Nothing would send them any more, or say so.
#[test]
fn texts_waiting_in_a_channel_that_went_away_are_given_back() {
    let deleted = |channel| Change::DeleteChannel(pb::DeleteChannel { channel });
    for change in [&deleted as &dyn Fn(Id) -> Change, &hidden] {
        let mut r = Read::joined();
        let (owner, general, now) = (r.owner_key(), r.channel, r.e.now_ms());
        r.e.send_text(general, "are you there", now);
        r.e.events_mut().clear();
        r.write(&owner, change(general), None);
        r.e.caught_up();
        let told = told(&mut r);
        assert_eq!(told, [(Some("are you there".into()), UNREADABLE.into())]);
        assert!(r.e.outbox().queue(general).is_empty());
    }
}

/// The account's document at `version`, with this device in it or another
/// alone.
fn document(e: &Engine, version: u64, listed: bool) -> Change {
    let mut body = pb::IdentityDocument::decode(e.keys().document.body.as_slice()).unwrap();
    if !listed {
        let other = moose_core::identity::issue_device_certificate;
        body.devices = vec![other(
            &e.keys().identity,
            SigningKey::generate().public(),
            "Phone",
            1,
        )];
    }
    body.version = version;
    let purpose = Purpose::IdentityDocument;
    let document = e.keys().identity.sign(purpose, body.encode_to_vec());
    Change::UpdateIdentity(pb::UpdateIdentity {
        document: Some(document),
    })
}

/// Another device of the account changed its document, which doesn't list
/// this one: until this one is back in the log, if ever, what waits neither
/// goes nor is said to be refused, as the channel is open to its writer.
#[test]
fn a_text_waits_while_the_log_doesnt_list_its_device() {
    for refused in [false, true] {
        let mut r = Read::joined();
        let (general, now) = (r.channel, r.e.now_ms());
        let head = r.log().head_sequence;
        r.e.send_text(general, "still at home", now);
        if refused {
            // It was with the server as that heard of the other document.
            r.send_queued(head).expect("it goes");
        }
        r.e.events_mut().clear();
        let me = SigningKey::from_seed(&r.e.keys().identity.to_seed());
        let others = document(&r.e, 2, false);
        r.write(&me, others, None);
        assert!(!r.e.log_lists_this_device());
        if refused {
            let no = failure(ErrorCode::NotPermitted);
            r.answer(|p| matches!(p, Pending::Send { .. }), no);
        }
        r.e.caught_up();
        r.e.pump();
        for hour in 1..30 {
            // Its own document is on its way for that long.
            r.e.tick(now + hour * 3_600_000);
        }
        let sends = |(_, q): &(u64, Request)| matches!(q, Request::SendMessage(_));
        assert!(!r.requests().iter().any(sends), "{refused}");
        assert_eq!(told(&mut r), [], "{refused}");
        let waits = r.e.queued().into_iter().map(|u| u.text.body);
        assert_eq!(waits.collect::<Vec<_>>(), ["still at home"], "{refused}");
        // Back in the log, it goes.
        let own = document(&r.e, 3, true);
        r.write(&me, own, None);
        r.e.caught_up();
        assert!(told(&mut r).is_empty());
        let head = r.log().head_sequence;
        let (_, opened) = r.send_queued(head).expect("it goes");
        assert_eq!(crate::said(&opened.content), "still at home");
    }
}

/// The server heard of the other document first: its refusal comes before the
/// entry that says why.
#[test]
fn a_text_refused_before_the_log_says_why_is_given_back_only_once_it_does() {
    for unlisted in [true, false] {
        let mut r = Read::joined();
        let (general, now) = (r.channel, r.e.now_ms());
        let head = r.log().head_sequence;
        r.e.send_text(general, "still at home", now);
        r.send_queued(head).expect("it goes");
        r.e.events_mut().clear();
        let no = || failure(ErrorCode::NotPermitted);
        r.answer(|p| matches!(p, Pending::Send { .. }), no());
        assert_eq!(told(&mut r), [], "{unlisted}");
        // Whatever else comes meanwhile, it isn't given back before the log is
        // here.
        r.e.sync_channel(general);
        r.e.pump();
        assert_eq!(told(&mut r), [], "{unlisted}");
        assert!(r.e.fetching_entries());
        if unlisted {
            let me = SigningKey::from_seed(&r.e.keys().identity.to_seed());
            r.write(&me, document(&r.e, 2, false), None);
        }
        r.answer(
            |p| matches!(p, Pending::Entries),
            Reply::Entries(pb::Entries::default()),
        );
        r.e.pump();
        if unlisted {
            assert_eq!(told(&mut r), []);
            assert_eq!(r.e.queued().len(), 1);
            continue;
        }
        // The log has nothing against it, and the server refuses it again.
        r.send_queued(head).expect("it goes once more");
        r.answer(|p| matches!(p, Pending::Send { .. }), no());
        assert_eq!(told(&mut r).len(), 1);
        assert!(r.e.queued().is_empty());
    }
}

/// Once, after an hour, and no more once the device is listed again.
#[test]
fn who_waits_for_the_log_to_list_their_device_is_told_so_once() {
    let mut r = Read::joined();
    let (general, now) = (r.channel, r.e.now_ms());
    let me = SigningKey::from_seed(&r.e.keys().identity.to_seed());
    let others = document(&r.e, 2, false);
    r.write(&me, others, None);
    r.e.set_signed_in(true);
    let said = |r: &mut Read| {
        let events = std::mem::take(r.e.events_mut());
        let said = |e: &&Event| matches!(e, Event::Failed { message, .. } if message == UNLISTED);
        events.iter().filter(said).count()
    };
    r.e.send_text(general, "still at home", now);
    let mut told = Vec::new();
    for minutes in [1, 59, 61, 62, 300, 3_000] {
        r.e.tick(now + minutes * 60_000);
        told.push(said(&mut r));
    }
    assert_eq!(told, [0, 0, 1, 0, 0, 0]);
    let own = document(&r.e, 3, true);
    r.write(&me, own, None);
    r.e.caught_up();
    r.e.tick(now + 4_000 * 60_000);
    assert_eq!((said(&mut r), r.e.unlisted_at()), (0, None));
}

/// The first message of its thread was lost with a server that failed: the
/// words are given back, and what waits behind them goes.
#[test]
fn a_reply_whose_thread_is_gone_is_given_back_and_the_next_text_goes() {
    let mut r = Read::joined();
    let (general, now) = (r.channel, r.e.now_ms());
    let head = r.log().head_sequence;
    let root = ThreadRef {
        id: 80,
        hash: [7; 32],
    };
    let mut reply = Queued::text("in the thread");
    reply.thread = Some(root);
    r.e.set_time(now);
    r.e.queue_text(general, reply);
    r.e.send_text(general, "in the channel", now);
    let (sent, _) = r.send_queued(head).expect("it goes");
    assert_eq!(sent.thread, 80);
    r.e.events_mut().clear();
    let gone = "That thread is gone.";
    let no = Reply::Error(pb::Error {
        code: ErrorCode::NotFound.into(),
        message: gone.into(),
        ..Default::default()
    });
    r.answer(|p| matches!(p, Pending::Send { .. }), no);
    assert_eq!(told(&mut r), [(Some("in the thread".into()), gone.into())]);
    let (_, opened) = r.send_queued(head).expect("the next one goes");
    assert_eq!(crate::said(&opened.content), "in the channel");
}

/// Queued by an engine that ended before the channel closed to them.
#[test]
fn a_text_taken_over_for_a_channel_that_closed_is_given_back() {
    let mut r = Read::joined();
    let (owner, general, now) = (r.owner_key(), r.channel, r.e.now_ms());
    r.write(&owner, hidden(general), None);
    r.e.caught_up();
    r.e.set_signed_in(true);
    let since = pb::QueuedSince {
        channel: general,
        text: Some(Queued::text("are you there").saved()),
        done: false,
    };
    r.e.take();
    assert!(r.e.take_over(&since.encode_to_vec(), now).unwrap());
    let told = told(&mut r);
    assert_eq!(told, [(Some("are you there".into()), UNREADABLE.into())]);
    assert!(r.e.outbox().queue(general).is_empty());
}

/// What this device holds of the log may be from before it opened again.
#[test]
fn a_text_taken_over_isnt_given_back_before_the_log_is_here() {
    let mut r = Read::joined();
    let (owner, general, now) = (r.owner_key(), r.channel, r.e.now_ms());
    r.write(&owner, hidden(general), None);
    r.e.caught_up();
    r.e.fetch_entries();
    let since = pb::QueuedSince {
        channel: general,
        text: Some(Queued::text("are you there").saved()),
        done: false,
    };
    r.e.take();
    assert!(r.e.take_over(&since.encode_to_vec(), now).unwrap());
    r.e.caught_up();
    assert_eq!(told(&mut r), []);
    assert_eq!(r.e.queued().len(), 1);
    r.e.pump();
    r.answer(
        |p| matches!(p, Pending::Entries),
        Reply::Entries(pb::Entries::default()),
    );
    let told = told(&mut r);
    assert_eq!(told, [(Some("are you there".into()), UNREADABLE.into())]);
}

/// Let in again later, they would send what they wrote to people who took them
/// for gone.
#[test]
fn what_waits_is_given_back_to_who_was_removed_while_away() {
    let mut r = Read::joined();
    let (general, now) = (r.channel, r.e.now_ms());
    r.e.set_intent(Intent::SignIn);
    r.e.disconnected();
    r.e.send_text(general, "are you there", now);
    r.e.take();
    let ready = |member| pb::Ready {
        member,
        ..Default::default()
    };
    r.e.server_ready(ready(false));
    assert!(r.e.is_removed());
    let back = (Some("are you there".into()), REMOVED.into());
    assert_eq!(told(&mut r), [back, (None, REMOVED.into())]);
    // Told once, and nothing goes once they are in again.
    r.e.disconnected();
    r.e.server_ready(ready(false));
    assert_eq!(told(&mut r), []);
    r.e.disconnected();
    r.e.server_ready(ready(true));
    assert!(r.e.queued().is_empty());
}

/// A message may be deleted, or its time over, while its key is lacking.
#[test]
fn a_message_the_server_no_longer_has_waits_for_no_key() {
    let mut r = Read::owned();
    let general = r.channel;
    let ch = r.e.groups_mut().keys_mut(general);
    for id in [4, 5, 6] {
        ch.groups_mut().missing_note(id, 1, false);
    }
    let lacks = |r: &mut Read| {
        r.e.tell_lacking();
        let events = r.e.take().1.into_iter().rev();
        let mut told = events.filter_map(|e| match e {
            Event::LacksKeys { lacks, .. } => Some(lacks),
            _ => None,
        });
        told.next()
    };
    assert_eq!(lacks(&mut r), Some(true));
    let answer = |r: &mut Read, ids: Vec<u64>, there: &[u64]| {
        r.e.load_messages(general, ids);
        r.e.pump();
        let there = there.iter().map(|&id| pb::StoredMessage {
            id,
            channel: general,
            epoch: 1,
            ..Default::default()
        });
        let page = pb::Messages {
            messages: there.collect(),
            ..Default::default()
        };
        r.answer(
            |p| matches!(p, Pending::History { .. }),
            Reply::Messages(page),
        );
    };
    answer(&mut r, vec![4, 5], &[4]);
    let held = |r: &Read, id| r.e.groups().channel(general).groups().missing_remembers(id);
    assert!(held(&r, 4) && !held(&r, 5) && held(&r, 6));
    assert_eq!(lacks(&mut r), None);
    // Deleted by a moderator.
    let by = r.owner_key();
    let gone = pb::DeleteMessage {
        channel: general,
        message_id: 6u64.to_be_bytes().to_vec(),
    };
    r.write(&by, Change::DeleteMessage(gone), None);
    assert!(!held(&r, 6));
    answer(&mut r, vec![4], &[]);
    assert_eq!(lacks(&mut r), Some(false));
}

/// A server put back to a backup lacks them, and nothing says so.
#[test]
fn what_waits_for_a_key_is_looked_for_though_none_is_asked_for() {
    let mut r = Read::owned();
    let (general, now) = (r.channel, r.e.now_ms());
    r.e.channels_mut()
        .entry(general)
        .or_default()
        .set_ready(true);
    r.e.groups_mut()
        .keys_mut(general)
        .groups_mut()
        .missing_note(4, 1, false);
    r.e.take();
    r.requests();
    r.e.tick(now + 4 * 60_000);
    let looked = |r: &mut Read| {
        let asked = r.requests().into_iter().filter_map(|(_, q)| match q {
            Request::GetHistory(h) if !h.ids.is_empty() => Some(h.ids),
            _ => None,
        });
        asked.flatten().collect::<Vec<u64>>()
    };
    assert!(looked(&mut r).is_empty());
    assert!(r.e.missing_keys_wakeup().is_some());
    r.e.tick(now + 6 * 60_000);
    assert_eq!(looked(&mut r), [4]);
    r.answer(
        |p| matches!(p, Pending::History { .. }),
        Reply::Messages(pb::Messages::default()),
    );
    assert!(!r.e.groups().channel(general).groups().missing_remembers(4));
    assert_eq!(r.e.missing_keys_wakeup(), None);
}

#[test]
fn a_change_is_dated_no_earlier_than_the_one_before_it() {
    let mut r = Read::owned();
    r.requests();
    let (owner, now) = (r.owner_key(), r.e.now_ms());
    // Made on a device whose clock is four minutes ahead.
    r.e.set_time(now + 240_000);
    let ahead = r.signed(&owner, channel("plans"), None);
    r.e.set_time(now);
    r.e.set_now(now / 1000);
    r.e.take_entry(&ahead);
    assert!(r.e.change(channel("notes"), now));
    let made = r.requests().into_iter().find_map(|(_, q)| match q {
        Request::SubmitEntry(s) => s.entry,
        _ => None,
    });
    let made = decode_entry(&made.expect("it goes out").body).unwrap();
    assert_eq!(made.created_at, now / 1000 + 240);
}

/// Who joins doesn't know when the log's last change is dated.
#[test]
fn a_join_refused_as_dated_too_early_goes_once_more_as_late_as_may_be() {
    // A server whose clock is this far ahead, and what is added for it.
    for (ahead, more) in [
        (0, LATEST_SECONDS),
        (200, 200 + LATEST_SECONDS),
        (10 * 365 * 86_400, 2 * LATEST_SECONDS),
    ] {
        assert_eq!(second_join_after(ahead), more);
    }
}

fn second_join_after(ahead: u64) -> u64 {
    let owned = Read::owned();
    let mut r = owned.beside(engine());
    let now = owned.e.now_ms();
    r.e.set_time(now);
    r.e.set_signed_in(true);
    r.e.hear_server_clock(now / 1000 + ahead, now / 1000);
    r.e.set_intent(Intent::Join {
        invite_code: b"welcome".to_vec(),
    });
    let head = pb::Head {
        sequence: owned.log().head_sequence,
        hash: owned.log().head_hash.to_vec(),
        root_hash: vec![1; 32],
        ..Default::default()
    };
    let mut dated = Vec::new();
    for _ in 0..2 {
        r.e.request(Pending::Head, Request::GetHead(pb::GetHead::default()));
        r.e.pump();
        r.answer(|p| matches!(p, Pending::Head), Reply::Head(head.clone()));
        r.e.pump();
        let sent = r.requests().into_iter().find_map(|(_, q)| match q {
            Request::SubmitEntry(s) => s.entry,
            _ => None,
        });
        dated.push(
            decode_entry(&sent.expect("a join").body)
                .unwrap()
                .created_at,
        );
        r.e.events_mut().clear();
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            failure(ErrorCode::EntryRefused),
        );
        let refused = |e: &Event| matches!(e, Event::AdmissionRefused { .. });
        let refused = r.e.events().iter().any(refused);
        assert_eq!(refused, dated.len() == 2);
    }
    let now = now / 1000;
    assert_eq!(dated[0], now);
    dated[1] - now
}

/// The log's last change may be dated some seconds later than a join may be.
#[test]
fn a_join_still_dated_too_early_waits_and_goes_again_before_anybody_is_told() {
    let owned = Read::owned();
    let mut r = owned.beside(engine());
    r.e.set_time(owned.e.now_ms());
    r.e.set_signed_in(true);
    r.e.out.requests.set_joins_late(true);
    r.e.hear_server_clock(r.e.now(), r.e.now());
    r.e.set_intent(Intent::Join {
        invite_code: b"welcome".to_vec(),
    });
    let head = pb::Head {
        sequence: owned.log().head_sequence,
        hash: owned.log().head_hash.to_vec(),
        root_hash: vec![1; 32],
        ..Default::default()
    };
    let refusal = |why: &str| {
        Reply::Error(pb::Error {
            code: ErrorCode::EntryRefused.into(),
            message: format!("The server refused this change: {why}."),
            ..Default::default()
        })
    };
    let too_early = EntryError::TimeWentBackwards.to_string();
    let told = |r: &mut Read| {
        let refused = |e: &Event| matches!(e, Event::AdmissionRefused { .. });
        std::mem::take(r.e.events_mut()).iter().any(refused)
    };
    r.e.request(Pending::Head, Request::GetHead(pb::GetHead::default()));
    for tried in 0..=JOINS_AGAIN {
        r.e.pump();
        r.answer(|p| matches!(p, Pending::Head), Reply::Head(head.clone()));
        r.e.pump();
        r.requests();
        r.answer(|p| matches!(p, Pending::Submit(_)), refusal(&too_early));
        assert_eq!(told(&mut r), tried == JOINS_AGAIN);
        r.e.pump();
        assert!(r.requests().is_empty(), "it waits");
        let next = r.e.next_wakeup().unwrap_or(0);
        if tried < JOINS_AGAIN {
            assert!(next <= r.e.now_ms() + JOINS_AGAIN_MS);
            r.e.tick(r.e.now_ms() + JOINS_AGAIN_MS);
        }
    }
    // Refused for anything else, the person is told at once.
    r.e.request(Pending::Head, Request::GetHead(pb::GetHead::default()));
    r.e.pump();
    r.answer(|p| matches!(p, Pending::Head), Reply::Head(head));
    r.e.pump();
    r.answer(
        |p| matches!(p, Pending::Submit(_)),
        refusal("something else"),
    );
    assert!(told(&mut r));
}

/// The waits of a connection that dropped, or of a join that worked, don't
/// count for the next.
#[test]
fn a_join_waits_as_often_on_each_connection() {
    let mut r = Read::owned();
    r.e.set_joins_waited(JOINS_AGAIN);
    r.e.disconnected();
    assert_eq!(r.e.joins_waited(), 0);
    r.e.set_signed_in(true);
    r.e.set_joins_waited(JOINS_AGAIN);
    let entry = r.signed(&r.owner_key(), channel("more"), None);
    let submit = Request::SubmitEntry(pb::SubmitEntry::default());
    r.e.request(Pending::Submit(entry), submit);
    r.e.pump();
    let accepted = Reply::EntryAccepted(pb::EntryAccepted::default());
    r.answer(|p| matches!(p, Pending::Submit(_)), accepted);
    assert_eq!(r.e.joins_waited(), 0);
}

/// Many people may have written just before they were removed.
#[test]
fn messages_that_came_late_are_asked_for_together_and_once() {
    let mut r = Read::owned();
    let general = r.channel;
    r.requests();
    let asked = |r: &mut Read, late: std::ops::Range<u64>| {
        r.e.channels_mut()
            .entry(general)
            .or_default()
            .late_mut()
            .extend(late);
        r.e.ask_late(general);
        r.e.pump();
        let asked = r.requests().into_iter().filter_map(|(_, q)| match q {
            Request::GetHistory(h) if !h.ids.is_empty() => Some(h.ids.len()),
            _ => None,
        });
        asked.collect::<Vec<_>>()
    };
    assert_eq!(asked(&mut r, 1..61), [50, 10]);
    assert_eq!(asked(&mut r, 20..62), [1]);
    assert!(asked(&mut r, 5..10).is_empty());
}

/// Its answer shows nobody a message.
#[test]
fn a_message_that_came_late_is_asked_for_though_a_failover_looks_at_its_number() {
    for sent in [false, true] {
        let mut r = Read::owned();
        let channel = r.channel;
        r.requests();
        let ids = |from: u64, to: u64| {
            Request::GetHistory(pb::GetHistory {
                channel,
                ids: (from..to).collect(),
                ..Default::default()
            })
        };
        let ask = crate::divergence::taken_over::Ask::Block(100);
        let looks = Pending::Numbers { channel, ask };
        r.e.request(looks, ids(100, 150));
        if sent {
            r.e.pump();
            assert_eq!(r.requests().len(), 1);
        }
        r.e.channels_mut()
            .entry(channel)
            .or_default()
            .late_mut()
            .insert(120);
        r.e.ask_late(channel);
        r.e.pump();
        let asks = r.requests().into_iter().filter(|(_, q)| match q {
            Request::GetHistory(h) => h.ids == [120],
            _ => false,
        });
        assert_eq!(asks.count(), 1, "{sent}");
    }
}

/// The change that removed it came as it couldn't be told.
#[test]
fn who_is_refused_the_log_as_no_member_knows_they_were_removed() {
    let mut r = Read::joined();
    let (general, now) = (r.channel, r.e.now_ms());
    r.e.send_text(general, "are you there", now);
    r.e.set_fetching_entries(false);
    r.e.fetch_entries();
    r.e.pump();
    r.e.events_mut().clear();
    r.answer(
        |p| matches!(p, Pending::Entries),
        failure(ErrorCode::NotAMember),
    );
    assert!(r.e.is_removed());
    assert_eq!(
        told(&mut r)[0],
        (Some("are you there".into()), REMOVED.into())
    );
}

/// Where the log closed it to them that change tells; otherwise they hear
/// that the server gave nothing.
#[test]
fn refused_history_is_passed_over_only_where_the_log_closed_the_channel() {
    for closed in [true, false] {
        let mut r = Read::joined();
        let (owner, channel) = (r.owner_key(), r.channel);
        r.requests();
        let ask = Request::GetHistory(pb::GetHistory {
            channel,
            ..Default::default()
        });
        let asked = Pending::History {
            channel,
            back: None,
        };
        r.e.request(asked, ask);
        r.e.pump();
        r.requests();
        if closed {
            r.write(&owner, hidden(channel), None);
            r.e.caught_up();
        }
        r.e.events_mut().clear();
        r.answer(
            |p| matches!(p, Pending::History { .. }),
            failure(ErrorCode::NotPermitted),
        );
        // An app would take it for read, and a bot start at its first message.
        let read = |e: &Event| matches!(e, Event::HistoryRead { .. });
        assert!(!r.e.events().iter().any(read));
        assert_eq!(told(&mut r).len(), usize::from(!closed));
    }
}

/// An app that closes right after someone joined has what they wrote.
#[test]
fn joining_is_saved_before_anything_is_written() {
    let mut r = Read::joined();
    r.e.set_member(false);
    r.e.take_keep();
    r.e.caught_up();
    assert!(r.e.is_member());
    assert_eq!(r.e.take_keep(), Keep::State);
}

/// Also where the server was put back to before all of the group's changes, so
/// that the new one starts at 0 as the channel's first did.
#[test]
fn a_start_that_another_beat_leaves_the_keys_this_device_had() {
    for (at, keys) in [(0, 1), (7, 1), (0, 0)] {
        let mut r = Read::joined();
        let channel = r.channel;
        let kept: Vec<_> = (0..keys)
            .map(|_| HeldKey::confirmed(at + 1, [5; 32]))
            .collect();
        *r.e.slots_mut().entry(channel).or_default().group_mut() = None;
        let ch = r.e.groups_mut().keys_mut(channel);
        *ch.kept_keys_mut() = kept.clone();
        ch.set_left_out(keys > 0);
        match at {
            0 => r.e.start_group(channel).unwrap(),
            _ => r.e.restart_group(channel, at).unwrap(),
        }
        let given = r.e.slots()[&channel].group().as_ref().unwrap();
        let held = |k: &HeldKey| given.holds_key(channel, k.epoch, &k.key);
        assert!(kept.iter().all(held), "at {at}");
        assert!(
            r.e.slots()[&channel].unordered()
                && r.e.groups().channel(channel).kept_keys().is_empty()
        );
        r.e.drop_unordered(channel).unwrap();
        let ch = r.e.groups().channel(channel);
        assert_eq!(ch.left_out(), keys > 0);
        assert!(kept.iter().all(|k| ch.kept_keys().contains(k)), "at {at}");
    }
}

/// The rest of what it kept is there, and the keys of what it could read.
#[test]
fn a_state_with_a_damaged_group_loads_and_comes_into_the_group_again() {
    let mut r = Read::joined();
    let (channel, now) = (r.channel, r.e.now_ms());
    let head = Head::of(r.log());
    let mut group = r.e.device().create_group(channel, 0, head).unwrap();
    group.carry(channel, 0, 0, vec![]);
    *r.e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
    r.e.send_text(channel, "still here", now);
    let whole = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
    let load = |state: &pb::ClientState| Engine::restore(&state.encode_to_vec(), "chat.example");
    assert!(load(&whole).unwrap().slots()[&channel].group().is_some());

    let mut emptied = whole.clone();
    emptied.store.clear();
    let mut cut = whole.clone();
    for entry in &mut cut.store {
        entry.value.truncate(entry.value.len() / 2);
    }
    let mut keyless = whole.clone();
    keyless.store.clear();
    for c in &mut keyless.saved_groups[0].channels {
        c.epoch_keys[0].key.pop();
    }
    for (state, keys) in [(emptied, 1), (cut, 1), (keyless, 0)] {
        let e = load(&state).unwrap();
        assert!(e.slots().get(&channel).is_none_or(|s| s.group().is_none()));
        let ch = e.groups().channel(channel);
        assert_eq!((ch.kept_keys().len(), ch.left_out()), (keys, true));
        assert_eq!(e.queued().len(), 1);
        assert_eq!(e.community().unwrap().head_sequence, r.log().head_sequence);
        // Nothing of it stands in the way of a welcome to that group.
        assert!(e.device().create_group(channel, 0, head).is_ok());
    }
}

/// The store the groups are kept in panics on some of these.
#[test]
fn a_state_with_any_one_value_of_a_group_damaged_loads() {
    let mut r = Read::joined();
    let channel = r.channel;
    let head = Head::of(r.log());
    let group = r.e.device().create_group(channel, 0, head).unwrap();
    *r.e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
    let whole = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
    assert!(whole.store.len() > 5);
    for at in 0..whole.store.len() {
        for value in [&b"[918]"[..], b"{}", b"null", b"[[]]", b""] {
            let mut damaged = whole.clone();
            damaged.store[at].value = value.to_vec();
            let e = Engine::restore(&damaged.encode_to_vec(), "chat.example").unwrap();
            assert_eq!(e.log().len(), r.e.log().len());
        }
    }
}

/// OpenMLS counts from the place it saved as this device's in the group,
/// and stops where the tree has none there.
#[test]
fn a_group_whose_own_place_is_damaged_is_lost_alone() {
    let mut r = Read::joined();
    let channel = r.channel;
    let head = Head::of(r.log());
    let group = r.e.device().create_group(channel, 0, head).unwrap();
    *r.e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
    let whole = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
    let held = |state: &pb::ClientState| {
        let e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        assert_eq!(e.log().len(), r.e.log().len());
        e.slots().get(&channel).is_some_and(|s| s.group().is_some())
    };
    assert!(held(&whole));
    let own = |e: &&mut pb::StoreEntry| e.key.starts_with(b"OwnLeafNodeIndex");
    let mut damaged = whole.clone();
    let place = damaged.store.iter_mut().find(own).expect("a place saved");
    place.value = b"918".to_vec();
    assert!(!held(&damaged));
}

/// The hub reached by way of one's own server takes only what that passes
/// on: the app asks for nothing else by itself, and says so in words that
/// help where the person asks for it.
#[test]
fn what_goes_by_no_relay_isnt_sent_by_one() {
    let mut r = Read::owned();
    r.e.set_signed_in(true);
    assert!(r.e.moderates());
    r.e.set_reading(Some(("b.example".into(), 7)));
    r.e.set_relaying_state(true);
    r.e.take();
    r.e.publish_report_key();
    r.e.fetch_reports(false);
    r.e.pump();
    let (out, events) = r.e.take();
    assert!(out.is_empty() && events.is_empty(), "{events:?}");
    r.e.fetch_reports(true);
    r.e.pump();
    let (out, events) = r.e.take();
    assert!(out.is_empty());
    let said = events.iter().any(|e| match e {
        Event::Failed { message, .. } => message.contains("pass this on"),
        _ => false,
    });
    assert!(said, "{events:?}");
    // By itself again, once the hub is reached.
    r.e.set_reading(None);
    r.e.set_relaying_state(false);
    r.e.publish_report_key();
    r.e.pump();
    let asks = |(_, q): &(Pending, Request)| matches!(q, Request::SetReportKey(_));
    assert!(r.e.inflight_requests().values().any(asks));
}
