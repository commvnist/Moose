use super::*;
use crate::engine::tests::engine;
use crate::groups::Groups;
use crate::groups::opened::tests::{member, private, sight};
use crate::out::{Clock, Out};
use crate::session::Session;
use crate::*;
use moose_core::call_keys::{self, Party, Place};
use moose_core::community::invite_code_hash;
use moose_core::keys::SigningKey;
use moose_core::testing::Person as Member;

fn voice(r: &mut crate::names::names_keys::Read) -> Id {
    let by = r.owner_key();
    r.write(
        &by,
        Change::CreateChannel(pb::CreateChannel {
            name: format!("voice-{}", r.log().head_sequence),
            kind: pb::ChannelKind::Voice.into(),
            ..Default::default()
        }),
        None,
    );
    r.log().head_sequence
}

fn receive(e: &mut Engine, frame: Frame, now: u64) {
    let wire = pb::ServerFrame {
        frame: Some(frame),
        space: 0,
    };
    e.receive(&wire.encode_to_vec(), now).unwrap();
}

fn reply(e: &mut Engine, request_id: u64, result: Reply, now: u64) {
    receive(
        e,
        Frame::Response(pb::Response {
            request_id,
            result: Some(result),
        }),
        now,
    );
}

fn request_id(r: &mut crate::names::names_keys::Read, is: impl Fn(&Request) -> bool) -> u64 {
    r.requests()
        .into_iter()
        .find(|(_, request)| is(request))
        .expect("request on the wire")
        .0
}

/// Signs in again and returns every request the engine made while doing so.
fn sign_in(r: &mut crate::names::names_keys::Read, now: u64) -> Vec<(u64, Request)> {
    let server_name = r.e.server_name().to_owned();
    receive(
        &mut r.e,
        Frame::Challenge(pb::Challenge {
            server_name,
            ..Default::default()
        }),
        now,
    );
    let mut made = r.requests();
    let find = |made: &[(u64, Request)], is: fn(&Request) -> bool| {
        made.iter()
            .rfind(|(_, q)| is(q))
            .expect("request on the wire")
            .0
    };
    let auth = find(&made, |q| matches!(q, Request::Auth(_)));
    let head = pb::Head {
        sequence: r.log().head_sequence,
        hash: r.log().head_hash.to_vec(),
        ..Default::default()
    };
    reply(
        &mut r.e,
        auth,
        Reply::Ready(pb::Ready {
            member: true,
            head: Some(head.clone()),
            ..Default::default()
        }),
        now,
    );
    made.extend(r.requests());
    let entries = find(&made, |q| matches!(q, Request::GetEntries(_)));
    reply(
        &mut r.e,
        entries,
        Reply::Entries(pb::Entries {
            head: Some(head),
            ..Default::default()
        }),
        now,
    );
    made.extend(r.requests());
    made
}

fn add_caller(r: &mut crate::names::names_keys::Read) -> (Member, PublicKey) {
    let other = engine();
    let who = add_member(r, &other);
    (who, other.device().device_key())
}

/// Makes `other`'s identity a member, and returns its key.
fn add_member(r: &mut crate::names::names_keys::Read, other: &Engine) -> Member {
    let who = crate::signing::me_of(other);
    let by = r.owner_key();
    let code = who.id().to_vec();
    r.write(
        &by,
        Change::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(&code).to_vec(),
            ..Default::default()
        }),
        None,
    );
    r.write(
        &who,
        Change::Join(pb::Join {
            invite_code: code,
            steps: other.keys().account.signed(),
            ..Default::default()
        }),
        None,
    );
    who
}

#[test]
fn a_step_tells_the_app_then_fetches_the_log_then_sends_keys() {
    let mut r = crate::names::names_keys::Read::owned();
    let channel = voice(&mut r);
    let (_, peer) = add_caller(&mut r);
    let other = engine();
    let who = add_member(&mut r, &other);
    let second = other.device().device_key();
    let me = Party {
        identity: r.e.identity(),
        device: r.e.device().device_key(),
    };
    let now = r.e.now_ms();
    r.e.join_call(channel, now);
    r.e.call_room(channel, &[me.device, peer], now);
    let sends = |q: &Request| matches!(q, Request::SendCallKeys(k) if k.channel == channel);
    let sent = request_id(&mut r, sends);
    reply(
        &mut r.e,
        sent,
        Reply::CallKeysSent(pb::CallKeysSent::default()),
        now,
    );
    r.e.call_room(channel, &[me.device], now + 1);
    // The second device holds an entry that this one lacks.
    let place = Place {
        community: moose_core::community::entry_hash(&r.e.log()[0]),
        channel,
    };
    let asker = Party {
        identity: who.id(),
        device: second,
    };
    let head = (r.log().head_sequence + 1, [1; 32]);
    let asked = call_keys::ask(&other.keys().device, place, (asker, [2; 16]), me, now, head);
    let message = pb::CallKeyMessage {
        ask: Some(asked.signed),
        ..Default::default()
    };
    let from = pb::CallKeysFrom {
        channel,
        identity: asker.identity.to_vec(),
        device: asker.device.to_vec(),
        message: message.encode_to_vec(),
    };
    receive(
        &mut r.e,
        Frame::Event(pb::Event {
            event: Some(pb::event::Event::CallKeys(from)),
            names: Vec::new(),
        }),
        now + 2,
    );
    // A longer gap would count as sleep, which starts the grace anew.
    for at in [now + 4_000, now + 8_000] {
        r.e.call_room(channel, &[me.device], at);
    }
    let _ = r.e.take();
    // The first is gone for good, the second is there: one step does all.
    r.e.call_room(channel, &[me.device, second], now + 1 + keys::LEFT_GRACE_MS);
    let (frames, events) = r.e.take();
    let [
        Event::CallKeys { puts, .. },
        Event::CallPeople {
            me: mine, people, ..
        },
    ] = &events[..]
    else {
        panic!("{events:?}");
    };
    let slots: Vec<_> = puts.iter().map(|p| (p.device, u64::from(p.slot))).collect();
    let scrubbed: Vec<_> = (0..call_keys::SLOTS).map(|slot| (peer, slot)).collect();
    assert_eq!(slots, scrubbed);
    let person = keys::Person {
        device: second,
        identity: Some(who.id()),
        shut_out: false,
        unheard: false,
        unhearing: false,
    };
    assert_eq!((*mine, &people[..]), (me.identity, &[person][..]));
    let asked: Vec<Request> = (frames.iter())
        .map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap())
        .filter_map(|f| f.request)
        .collect();
    let [Request::GetEntries(entries), Request::SendCallKeys(keys)] = &asked[..] else {
        panic!("{asked:?}");
    };
    assert_eq!(entries.after, r.log().head_sequence);
    assert_eq!(keys.channel, channel);
    let to: Vec<_> = keys.to.iter().map(|to| to.device.clone()).collect();
    assert_eq!(to, [second.to_vec()]);
}

#[test]
fn late_key_reply_does_not_affect_a_rejoined_call() {
    for (queued, stale_refused) in [(false, true), (true, true), (true, false), (false, false)] {
        let mut r = crate::names::names_keys::Read::owned();
        let channel = voice(&mut r);
        let other = voice(&mut r);
        let (_, peer) = add_caller(&mut r);
        let room = [r.e.device().device_key(), peer];
        let now = r.e.now_ms();
        let sends =
            |id| move |q: &Request| matches!(q, Request::SendCallKeys(k) if k.channel == id);
        r.e.join_call(other, now);
        r.e.call_room(other, &room, now);
        let other_id = request_id(&mut r, sends(other));
        r.e.join_call(channel, now);
        let _ = r.e.take();
        // Hold the old payload in the rate queue until after rejoin.
        if queued {
            r.e.spend_tokens();
        }
        r.e.call_room(channel, &room, now);
        let sent = (!queued).then(|| request_id(&mut r, sends(channel)));
        if queued {
            assert!(r.requests().iter().all(|(_, q)| !sends(channel)(q)));
        }
        r.e.leave_call(channel, now);
        r.e.join_call(channel, now);
        r.e.call_room(channel, &room, now);
        let later = now + 500;
        r.e.tick(later);
        let (frames, _) = r.e.take();
        let new: Vec<_> = frames
            .iter()
            .map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap())
            .filter(|f| f.request.as_ref().is_some_and(sends(channel)))
            .map(|f| f.request_id)
            .collect();
        let (old, fresh) = match (sent, new.as_slice()) {
            (Some(old), [fresh]) => (old, *fresh),
            (None, [old, fresh]) => (*old, *fresh),
            pair => panic!("unexpected request order: {pair:?}"),
        };
        let refused = || {
            Reply::Error(pb::Error {
                code: ErrorCode::NotPermitted.into(),
                ..Default::default()
            })
        };
        reply(
            &mut r.e,
            old,
            if stale_refused {
                refused()
            } else {
                Reply::CallKeysSent(pb::CallKeysSent {
                    later: vec![peer.to_vec()],
                    wait_ms: 60_000,
                })
            },
            later,
        );
        assert!(!r.e.take().1.iter().any(|e| matches!(
            e,
            Event::CallLeft { .. } | Event::CallKeys { .. } | Event::CallPeople { .. }
        )));
        reply(&mut r.e, other_id, refused(), later);
        assert!(r.e.take().1.iter().any(|e| matches!(
            e, Event::CallLeft { channel, .. } if *channel == other
        )));
        let (fresh, when) = if stale_refused {
            (fresh, later)
        } else {
            // The stale acknowledgement must not impose its one-minute
            // retry delay on the fresh call's recipient.
            reply(
                &mut r.e,
                fresh,
                Reply::Error(pb::Error {
                    code: ErrorCode::RateLimited.into(),
                    wait_ms: 1_000,
                    ..Default::default()
                }),
                later,
            );
            let when = later + 4_000;
            r.e.tick(when);
            (request_id(&mut r, sends(channel)), when)
        };
        reply(&mut r.e, fresh, refused(), when);
        assert!(r.e.take().1.iter().any(|e| matches!(
            e, Event::CallLeft { channel: id, .. } if *id == channel
        )));
    }
}

#[test]
fn call_recovers_after_transport_reconnect() {
    let mut r = crate::names::names_keys::Read::owned();
    let channel = voice(&mut r);
    let queued = voice(&mut r);
    let now = r.e.now_ms();
    let joins = |id| move |q: &Request| matches!(q, Request::JoinVoice(j) if j.channel == id);
    r.e.join_call(channel, now);
    let before = request_id(&mut r, joins(channel));
    // One request is on the wire and one waits to be sent as the line drops.
    r.e.spend_tokens();
    r.e.join_call(queued, now);
    assert!(r.requests().is_empty());
    r.e.disconnected();
    let later = now + 60_000;
    r.e.tick(later);
    assert!(r.requests().is_empty());
    let mut made = sign_in(&mut r, later);
    r.e.tick(later + 60_000);
    made.extend(r.requests());
    // Each call asks to get in once: nothing of the old connection is sent.
    for id in [channel, queued] {
        let asked: Vec<_> = made.iter().filter(|(_, q)| joins(id)(q)).collect();
        let [(after, _)] = asked.as_slice() else {
            panic!("asked {} times to get into a call", asked.len());
        };
        assert_ne!(before, *after);
        reply(
            &mut r.e,
            *after,
            Reply::VoiceToken(pb::VoiceToken::default()),
            later + 60_000,
        );
        assert!(r.e.take().1.iter().any(|e| matches!(
            e, Event::CallToken { channel, .. } if *channel == id
        )));
    }
}

#[test]
fn removed_member_gets_no_later_call_keys() {
    let mut r = crate::names::names_keys::Read::owned();
    let channel = voice(&mut r);
    let (who, peer) = add_caller(&mut r);
    let (_, stays) = add_caller(&mut r);
    let by = r.owner_key();
    let now = r.e.now_ms();
    let room = [r.e.device().device_key(), peer, stays];
    let sends = |q: &Request| matches!(q, Request::SendCallKeys(k) if k.channel == channel);
    let told = |q: &Request, device: PublicKey| match q {
        Request::SendCallKeys(k) => k.to.iter().any(|to| to.device == device.to_vec()),
        _ => false,
    };
    r.e.join_call(channel, now);
    r.e.call_room(channel, &room, now);
    let first = request_id(&mut r, sends);
    // The server held both back, so both are still owed the key.
    reply(
        &mut r.e,
        first,
        Reply::CallKeysSent(pb::CallKeysSent {
            later: vec![peer.to_vec(), stays.to_vec()],
            wait_ms: 1_000,
        }),
        now,
    );
    let entry = r.signed(
        &by,
        Change::Kick(pb::Kick {
            member: who.id().to_vec(),
            ..Default::default()
        }),
        None,
    );
    receive(
        &mut r.e,
        Frame::Event(pb::Event {
            event: Some(pb::event::Event::EntryAppended(entry)),
            names: Vec::new(),
        }),
        now,
    );
    assert!(!r.log().is_member(&who.id()));
    let mut made = r.requests();
    for at in [now + 2_000, now + 5_000, now + 20_000] {
        r.e.call_room(channel, &room, at);
        r.e.tick(at);
        made.extend(r.requests());
    }
    assert!(made.iter().any(|(_, q)| told(q, stays)));
    assert!(!made.iter().any(|(_, q)| told(q, peer)));
}

#[test]
fn restored_engine_starts_with_no_calls() {
    let mut r = crate::names::names_keys::Read::owned();
    let channel = voice(&mut r);
    let device = r.e.device().device_key();
    let now = r.e.now_ms();
    let joined = |q: &Request| matches!(q, Request::JoinVoice(j) if j.channel == channel);
    r.e.join_call(channel, now);
    r.e.call_room(channel, &[device], now);
    assert!(r.e.take().1.iter().any(|event| matches!(
        event, Event::CallKeys { channel: id, .. } if *id == channel
    )));
    r.e = Engine::restore(&r.e.snapshot(), r.e.server_name()).unwrap();
    sign_in(&mut r, now);
    assert!(r.requests().iter().all(|(_, q)| !joined(q)));
    r.e.call_room(channel, &[device], now);
    assert!(!r.e.take().1.iter().any(|event| matches!(
        event, Event::CallKeys { channel: id, .. } if *id == channel
    )));
    r.e.join_call(channel, now);
    let _ = request_id(&mut r, joined);
}

#[test]
fn removal_from_the_log_ends_this_devices_call() {
    let mut r = crate::names::names_keys::Read::joined();
    let channel = voice(&mut r);
    let by = r.owner_key();
    let me = r.e.identity();
    let device = r.e.device().device_key();
    let now = r.e.now_ms();
    r.e.join_call(channel, now);
    r.e.call_room(channel, &[device], now);
    assert!(r.e.take().1.iter().any(|event| matches!(
        event, Event::CallKeys { channel: id, .. } if *id == channel
    )));
    let entry = r.signed(
        &by,
        Change::Kick(pb::Kick {
            member: me.to_vec(),
            ..Default::default()
        }),
        None,
    );
    receive(
        &mut r.e,
        Frame::Event(pb::Event {
            event: Some(pb::event::Event::EntryAppended(entry)),
            names: Vec::new(),
        }),
        now,
    );
    r.e.call_room(channel, &[device], now + 1_000);
    assert!(r.e.take().1.iter().any(|event| matches!(
        event, Event::CallLeft { channel: id, .. } if *id == channel
    )));
}

fn called(e: &Engine) -> Vec<&Pending> {
    let queued = e.queued_requests().iter().map(|(_, p, _)| p);
    (e.inflight_requests().values().map(|(p, _)| p))
        .chain(queued)
        .collect()
}

#[test]
fn whoever_is_let_in_against_the_rules_gets_no_key_and_the_call_goes_on() {
    let (mut r, by, mallory) = private();
    let channel = r.channel;
    let them = engine();
    let eve = crate::signing::me_of(&them);
    let invite = pb::CreateInvite {
        code_hash: invite_code_hash(b"eve").to_vec(),
        ..Default::default()
    };
    r.write(&by, Change::CreateInvite(invite), None);
    let join = pb::Join {
        invite_code: b"eve".to_vec(),
        steps: them.keys().account.signed(),
        ..Default::default()
    };
    r.write(&eve, Change::Join(join), None);
    r.write(&mallory, sight(channel, member(&eve), true), None);
    let device = them.device().device_key();
    let all = Readers::of_call(r.log(), channel, &|_| None, r.e.now());
    assert!(all.devices.contains_key(&device));
    let mine = r.e.call_readers_with_me(channel).unwrap();
    assert!(!mine.devices.contains_key(&device));

    r.e.seed_call(channel);
    let me = r.e.device().device_key();
    let _ = r.e.take();
    let now = r.e.now_ms();
    r.e.call_room(channel, &[me, device], now);
    r.e.call_room(channel, &[me, device], now + keys::UNHEARD_MS);
    let (_, told) = r.e.take();
    let shown = told.iter().rev().find_map(|e| match e {
        Event::CallPeople { people, .. } => Some(people),
        _ => None,
    });
    let [eve_there] = &shown.unwrap()[..] else {
        panic!("{told:?}");
    };
    assert!(eve_there.shut_out && eve_there.device == device);
    assert_eq!(eve_there.identity, Some(eve.id()));
    let left = |e: &Event| matches!(e, Event::CallLeft { .. });
    assert!(!told.iter().any(left) && r.e.calls().calls.contains_key(&channel));
    assert!(!(called(&r.e).iter()).any(|p| matches!(p, Pending::Call(PendingCall::Keys { .. }))));
}

#[test]
fn whoever_joins_while_the_connection_is_gone_gets_in_once_it_is_back() {
    let of = |p: &Pending| matches!(p, Pending::Call(PendingCall::Token { .. }));
    let asked = |e: &Engine| called(e).into_iter().filter(|p| of(p)).count();
    for joined_before in [true, false] {
        println!("joined before it went: {joined_before}");
        let mut r = crate::names::names_keys::Read::owned();
        let channel = r.channel;
        let held = r.e.community_mut().as_mut().unwrap();
        held.channels.get_mut(&channel).unwrap().kind = moose_core::community::ChannelKind::Voice;
        r.e.set_signed_in(joined_before);
        let now = r.e.now_ms();
        r.e.join_call(channel, now);
        assert_eq!(asked(&r.e), usize::from(joined_before));
        r.e.disconnected();
        assert_eq!(asked(&r.e), 0);
        r.e.set_signed_in(true);
        r.e.sync_calls();
        r.e.sync_calls();
        assert_eq!(asked(&r.e), 1);
        r.e.pump();
        r.answer(of, Reply::VoiceToken(pb::VoiceToken::default()));
        // Once in, the next connection asks for nothing.
        r.e.disconnected();
        r.e.set_signed_in(true);
        r.e.sync_calls();
        assert_eq!(asked(&r.e), 0);
    }
}

#[test]
fn a_device_shut_out_of_a_call_leaves_it_and_asks_no_more() {
    for code in [
        ErrorCode::NotPermitted,
        ErrorCode::Banned,
        ErrorCode::NotAMember,
        ErrorCode::DeviceRevoked,
    ] {
        let mut e = engine();
        e.set_signed_in(true);
        e.seed_call(7);
        let refusal = pb::Error {
            code: code as i32,
            message: "No.".into(),
            ..Default::default()
        };
        let pending = Pending::Call(PendingCall::Keys { channel: 7 });
        e.failed(pending, refusal).unwrap();
        assert!(e.calls().calls.is_empty(), "{code:?}");
        assert_eq!(e.calls_wakeup(), None);
        let left = |event: &Event| matches!(event, Event::CallLeft { channel: 7, .. });
        assert!(e.events().iter().any(left));
    }
}

/// An app that joins anew has an empty keyring: it is given its key once
/// more, and an answer to what it sent before counts for nothing.
#[test]
fn whoever_joins_a_call_anew_is_given_all_keys_anew() {
    let mut r = crate::names::names_keys::Read::owned();
    let channel = r.channel;
    let held = r.e.community_mut().as_mut().unwrap();
    held.channels.get_mut(&channel).unwrap().kind = moose_core::community::ChannelKind::Voice;
    r.e.set_signed_in(true);
    let me = r.e.device().device_key();
    let mut keys = vec![];
    for _ in 0..2 {
        let now = r.e.now_ms();
        r.e.join_call(channel, now);
        r.e.call_room(channel, &[me], now);
        let (_, told) = r.e.take();
        let mut puts = told.into_iter().filter_map(|e| match e {
            Event::CallKeys { puts, .. } => Some(puts),
            _ => None,
        });
        let puts = puts.next().expect("its own key");
        assert_eq!(puts.iter().map(|p| p.device).collect::<Vec<_>>(), [me]);
        keys.push(puts[0].key);
    }
    assert_ne!(keys[0], keys[1]);
}

#[test]
fn a_call_is_due_only_while_something_can_be_done_for_it() {
    let mut r = crate::names::names_keys::Read::owned();
    let channel = r.channel;
    let held = r.e.community_mut().as_mut().unwrap();
    held.channels.get_mut(&channel).unwrap().kind = moose_core::community::ChannelKind::Voice;
    r.e.set_signed_in(true);
    let me = r.e.device().device_key();
    let mut now = r.e.now_ms();
    r.e.join_call(channel, now);
    r.e.call_room(channel, &[me], now);
    let _ = r.e.take();
    // Each time it wakes it does what was due: no turn after turn.
    let mut turns = 0;
    let end = now + 600_000;
    while let Some(at) = r.e.calls_wakeup().filter(|at| *at < end) {
        assert!(at > now, "due at {at}, looked at {now}");
        now = at;
        r.e.set_time(now);
        r.e.calls_tick();
        turns += 1;
        assert!(turns < 50, "{turns} times in {} ms", now + 600_000 - end);
    }
}

/// The requests asked and not yet sent, which are then gone.
fn asked(out: &mut Out) -> Vec<Request> {
    let queued = out.requests.take_queued_requests();
    queued.into_iter().map(|(_, _, request)| request).collect()
}

/// Though the log hasn't got the step that took it off, and its account is
/// still in.
#[test]
fn removed_device_gets_no_key_of_a_call() {
    for gone in [false, true] {
        let mut r = crate::names::names_keys::Read::owned();
        let channel = voice(&mut r);
        let other = engine();
        let mut who = add_member(&mut r, &other);
        let device = other.device().device_key();
        if gone {
            let out = who.draft(&who.device, None, |d| d.remove(&device));
            who.take(out);
            r.e.account_steps_came(&who.state.to_proto(1));
        }
        assert!(r.log().lists_device(&who.id(), &device));
        let readers = r.e.call_readers_with_me(channel).unwrap();
        assert_eq!(readers.devices.contains_key(&device), !gone);
        let (me, now) = (r.e.device().device_key(), r.e.now_ms());
        r.e.join_call(channel, now);
        r.e.call_room(channel, &[me, device], now);
        let sends = |p: &&Pending| matches!(p, Pending::Call(PendingCall::Keys { .. }));
        assert_eq!(called(&r.e).iter().any(sends), !gone, "{gone}");
    }
}

#[test]
fn calls_ask_and_tell_by_what_they_are_lent_alone() {
    let (me, device) = (Member::new(), SigningKey::generate());
    let mut session = Session::new("here.example", Intent::SignIn);
    session.seem_signed_in();
    let (groups, accounts) = (Groups::default(), Accounts::default());
    let now_ms = 1_000_000;
    let around = Around {
        me: me.id(),
        device: &device,
        session: &session,
        community: None,
        accounts: &accounts,
        log: &[],
        groups: &groups,
        current: true,
        listed: true,
        clock: Clock {
            now: now_ms / 1000,
            now_ms,
            set_back_ms: 0,
        },
    };
    let (mut calls, mut out) = (Calls::default(), Out::default());
    let join = |channel| Request::JoinVoice(pb::JoinVoice { channel });

    // The way in is asked for once, however often the call goes on.
    let _ = calls.join_call(&around, &mut out, 7);
    let _ = calls.sync_call(&around, &mut out, 7);
    assert_eq!(asked(&mut out), [join(7)]);
    let token = CallReply::Token {
        channel: 7,
        token: pb::VoiceToken::default(),
    };
    assert!(calls.answered(&around, &mut out, token).is_none());
    assert!(matches!(
        out.events().last(),
        Some(Event::CallToken { channel: 7, .. })
    ));
    // Nor once it came.
    let _ = calls.sync_call(&around, &mut out, 7);
    assert_eq!(asked(&mut out), []);
    assert!(
        calls
            .call_room(&device.public(), 7, &[device.public()])
            .is_some()
    );
    // Without a log there is nothing to step.
    assert!(calls.step_call(&around, &mut out, 7).is_none());
    calls.forget_call(&mut out, 7);
    assert_eq!(asked(&mut out), []);
    assert!(calls.channels().is_empty());
}
