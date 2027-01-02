//! Tests of the engine as a whole, and what other modules' tests share.

use crate::*;

#[test]
fn a_names_key_has_reopened_the_statuses_by_the_time_it_is_taken() {
    let (mut e, log) = member();
    assert!(!e.presence.statuses.is_reopened());
    e.offer_names_key(moose_core::names::new_key(&log.newcomer).0);
    assert!(e.presence.statuses.is_reopened());
}

/// `cargo test --release -p moose-client engine_benchmark -- --ignored --nocapture`
/// What goes out of a full queue, in order: each read's channel and the
/// kind it is of, or 0 and the head a commit claim names.
fn sent_in_order(e: &mut Engine) -> Vec<(u64, u64)> {
    let mut order = Vec::new();
    while !e.queued_requests().is_empty() {
        let now = e.now_ms() + 1000;
        e.tick(now);
        for frame in e.take().0 {
            let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            match frame.request.unwrap() {
                Request::GetHistory(g) => order.push((g.channel, g.before)),
                Request::ClaimCommit(c) => order.push((0, c.head_sequence)),
                _ => {}
            }
        }
    }
    order
}

fn queue_reads_then_claims(e: &mut Engine, channels: u64, claims: u64) {
    for channel in 1..=channels {
        for page in 1..=3 {
            e.ask_pins(channel, page, 1);
        }
    }
    for head_sequence in 1..=claims {
        let claim = pb::ClaimCommit {
            group: 1,
            head_sequence,
            restart_at: 0,
        };
        e.request(
            Pending::Lease { slot: 1, head: 0 },
            Request::ClaimCommit(claim),
        );
    }
}

#[test]
fn what_isnt_a_read_passes_the_reads_of_all_channels_and_keeps_its_order() {
    let mut e = engine();
    queue_reads_then_claims(&mut e, 200, 3);
    let order = sent_in_order(&mut e);
    assert_eq!(order[..3], [(0, 1), (0, 2), (0, 3)]);
    let reads: Vec<_> = (1..=200)
        .flat_map(|c| (1..=3).map(move |page| (c, page)))
        .collect();
    assert_eq!(order[3..], reads);
}

#[test]
fn the_open_channels_reads_keep_one_request_in_four() {
    let mut e = engine();
    queue_reads_then_claims(&mut e, 50, 100);
    e.set_open_channel(Some(30));
    let order = sent_in_order(&mut e);
    let at = |wanted| order.iter().position(|o| *o == wanted).unwrap();
    assert_eq!([at((30, 1)), at((30, 2)), at((30, 3))], [3, 7, 11]);
    // Then the others', so that nothing keeps any of them for good.
    assert_eq!(at((1, 1)), 15);
    let claims: Vec<_> = order.iter().filter(|o| o.0 == 0).map(|o| o.1).collect();
    assert_eq!(claims, (1..=100).collect::<Vec<_>>());
}

#[test]
fn the_engine_looked_at_asks_again_first_where_a_connection_is_shared() {
    for (looked_at, sends, waits) in [
        (false, false, [1_000, 2_000, 4_000, 4_000]),
        (false, true, [1_000; 4]),
        (true, false, [100; 4]),
    ] {
        let mut e = engine();
        e.set_now_ms(T0);
        e.set_refilled_ms(T0);
        e.set_open_channel(looked_at.then_some(30));
        if sends {
            e.outbox
                .queue_mut(30)
                .push_back(Outgoing::Text(Queued::text("waits")));
        }
        let answer = |id, result| {
            pb::ServerFrame {
                frame: Some(Frame::Response(pb::Response {
                    request_id: id,
                    result: Some(result),
                })),
                space: 0,
            }
            .encode_to_vec()
        };
        let ids = |e: &mut Engine| -> Vec<u64> {
            e.pump();
            let frames = e.take().0;
            let decode = |f: &Vec<u8>| pb::ClientFrame::decode(f.as_slice()).unwrap();
            frames.iter().map(|f| decode(f).request_id).collect()
        };
        e.clear_queued_requests();
        e.ask_pins(1, 1, 1);
        e.ask_pins(2, 1, 1);
        let mut now = T0;
        for wait in waits {
            let asked = ids(&mut e);
            assert_eq!(asked.len(), 2, "{looked_at} {sends} {wait}");
            for id in asked {
                // Both refused at once wait as one.
                let busy = pb::Error {
                    code: ErrorCode::RateLimited as i32,
                    ..Default::default()
                };
                e.receive(&answer(id, Reply::Error(busy)), now).unwrap();
            }
            assert!(
                e.queued_requests().iter().all(|(at, ..)| *at == now + wait),
                "{wait}"
            );
            now += wait;
            e.set_now_ms(now);
            e.set_refilled_ms(now);
            e.out.requests.set_tokens(2.0);
        }
        // One that is taken ends them.
        let id = ids(&mut e)[0];
        let none = Reply::Messages(pb::Messages::default());
        e.receive(&answer(id, none), now).unwrap();
        assert_eq!(e.out.requests.too_fast(), (0, 0));
    }
}

#[test]
#[ignore = "run by hand with --release"]
fn engine_benchmark_a_year_of_a_1000_member_community() {
    let start = std::time::Instant::now();
    let result = benchmark_engine(1000, 4000, &|| start.elapsed().as_secs_f64() * 1000.0).unwrap();
    println!("{result:?}");
    assert_eq!(result.entries, 4002);
    // The 3 s join target needs the network's share left over; the
    // browser takes about twice the native time.
    assert!(result.joined_ms < 1100.0, "{result:?}");
}

/// The engine of a member of a community of a few entries, signed in,
/// with what it was built from.
pub(crate) fn member() -> (Engine, moose_core::community::BenchmarkLog) {
    let built = moose_core::community::benchmark_log(3, 10).unwrap();
    let state = pb::ClientState {
        identity_seed: built.newcomer.to_seed().to_vec(),
        device_seed: built.newcomer_device.to_seed().to_vec(),
        document: Some(built.newcomer_document.clone()),
        certificate: Some(built.newcomer_certificate.clone()),
        log: built.log.clone(),
        ..Default::default()
    }
    .encode_to_vec();
    let mut e = Engine::restore(&state, "chat.example").unwrap();
    e.set_member(true);
    e.set_signed_in(true);
    e.set_now_ms(T0);
    e.set_now(T0 / 1000);
    e.take();
    (e, built)
}

fn asked(frames: &[Vec<u8>]) -> Vec<(u64, Request)> {
    let decode = |f: &Vec<u8>| {
        let f = pb::ClientFrame::decode(f.as_slice()).unwrap();
        (f.request_id, f.request.unwrap())
    };
    frames.iter().map(decode).collect()
}

fn answered(id: u64, result: Reply) -> Vec<u8> {
    pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id: id,
            result: Some(result),
        })),
        space: 0,
    }
    .encode_to_vec()
}

#[test]
fn a_split_is_placed_only_where_a_log_can_reach() {
    assert_eq!(split_at::<u32>(0, false), None);
    assert_eq!(split_at::<u32>(3, false), Some((2, 2)));
    assert_eq!(split_at::<u32>(3, true), Some((2, 3)));
    let most = u64::from(u32::MAX);
    assert_eq!(split_at::<u32>(most + 1, false), Some((u32::MAX, u32::MAX)));
    assert_eq!(split_at::<u32>(most + 1, true), None);
    assert_eq!(split_at::<u32>(u64::MAX, true), None);
}

#[test]
fn entries_asked_for_twice_are_asked_for_once_until_the_connection_drops() {
    let (mut e, built) = member();
    let wanted = Request::GetEntries(pb::GetEntries {
        after: built.state.head_sequence,
        from_start: false,
        limit: ENTRIES_PAGE,
        reads_take_over: true,
    });
    let requests = |e: &mut Engine| {
        e.pump();
        let frames = asked(&e.take().0).into_iter();
        frames.map(|(_, request)| request).collect::<Vec<_>>()
    };

    e.fetch_entries();
    e.fetch_entries();
    assert_eq!(requests(&mut e), std::slice::from_ref(&wanted));
    e.fetch_entries();
    assert_eq!(requests(&mut e), [], "its answer is awaited");

    e.disconnected();
    e.take();
    e.set_signed_in(true);
    assert_eq!(requests(&mut e), [], "nothing is asked again by itself");
    e.fetch_entries();
    assert_eq!(requests(&mut e), [wanted]);
}

#[test]
fn entries_that_bring_the_log_no_further_are_not_asked_for_again() {
    let (mut e, built) = member();
    let head = pb::Head {
        sequence: built.state.head_sequence + 1,
        ..Default::default()
    };
    e.fetch_entries();
    let mut at = T0;
    let mut fetches = 0;
    for _ in 0..5 {
        at += 1_000;
        e.tick(at);
        for (id, request) in asked(&e.take().0) {
            if !matches!(request, Request::GetEntries(_)) {
                continue;
            }
            fetches += 1;
            let old = pb::Entries {
                entries: vec![built.log[0].clone()],
                head: Some(head.clone()),
            };
            e.receive(&answered(id, Reply::Entries(old)), at).unwrap();
        }
    }
    assert_eq!(fetches, 1);
}

#[test]
fn an_entry_given_back_that_is_never_taken_or_refused_ends_with_its_message_marked() {
    // `takes`: after a minute, as a server put back to a backup does.
    for (slow_down, takes) in [(true, false), (false, false), (true, true)] {
        let (mut e, built) = member();
        let entry = sign_entry(
            &built.owner,
            built.state.head_sequence + 1,
            Some(built.state.head_hash),
            T0 / 1000,
            Change::CreateChannel(pb::CreateChannel {
                name: "plans".into(),
                ..Default::default()
            }),
        );
        let device = SigningKey::generate().public();
        e.heard(1, 5, device, entry.clone(), T0 / 1000);
        let mut events = Vec::new();
        let mut given_back = 0;
        for second in 1..=120 {
            let at = T0 + second * 1_000;
            e.tick(at);
            let (frames, told) = e.take();
            events.extend(told);
            for (id, request) in asked(&frames) {
                let answer = match request {
                    Request::GetEntries(_) => Reply::Entries(pb::Entries::default()),
                    Request::SubmitEntry(s) if s.relay.is_some() => {
                        given_back += 1;
                        if !slow_down {
                            continue;
                        }
                        if takes && second > 61 {
                            Reply::EntryAccepted(pb::EntryAccepted::default())
                        } else {
                            Reply::Error(pb::Error {
                                code: ErrorCode::RateLimited.into(),
                                ..Default::default()
                            })
                        }
                    }
                    _ => continue,
                };
                e.receive(&answered(id, answer), at).unwrap();
            }
            let entries = vec![entry.clone()];
            e.entries_delivered(device, pb::EntriesDelivery { entries });
        }
        assert!(given_back > 0);
        assert!(e.heads_settled(), "slow down: {slow_down}");
        let marked = Event::Notice(Notice::InvalidState { channel: 1, id: 5 });
        assert_eq!(events.contains(&marked), !takes, "{events:?}");
        assert_eq!(e.log().last() == Some(&entry), takes);
        assert!(!events.contains(&Event::Notice(Notice::HidingChanges)));
    }
}

/// Its sender did nothing wrong: they are asked again for what they name
/// later, and their message isn't marked.
#[test]
fn a_head_the_log_comes_to_while_its_sender_is_asked_is_waited_for_no_longer() {
    // Whether the server orders the change named, or another in its place.
    for same in [true, false] {
        let (mut e, built) = member();
        let named = |name: &str| {
            let change = Change::CreateChannel(pb::CreateChannel {
                name: name.into(),
                ..Default::default()
            });
            let (at, before) = (built.state.head_sequence + 1, built.state.head_hash);
            sign_entry(&built.owner, at, Some(before), T0 / 1000, change)
        };
        let entry = named("plans");
        let device = SigningKey::generate().public();
        e.heard(1, 5, device, entry.clone(), T0 / 1000);
        e.tick(T0 + 1_000);
        for (id, request) in asked(&e.take().0) {
            if matches!(request, Request::GetEntries(_)) {
                let none = Reply::Entries(pb::Entries::default());
                e.receive(&answered(id, none), T0 + 1_000).unwrap();
            }
        }
        assert!(!e.heads_settled(), "its sender is asked");
        let ordered = if same { entry } else { named("other") };
        let event = pb::event::Event::EntryAppended(ordered.clone());
        let frame = pb::ServerFrame {
            frame: Some(Frame::Event(pb::Event { event: Some(event) })),
            space: 0,
        };
        e.receive(&frame.encode_to_vec(), T0 + 2_000).unwrap();
        assert_eq!(e.log().last(), Some(&ordered));
        assert!(e.heads_settled(), "same: {same}");
        e.tick(T0 + 60_000);
        let marked = |e: &Event| matches!(e, Event::Notice(Notice::InvalidState { .. }));
        assert!(!e.take().1.iter().any(marked), "same: {same}");
    }
}

fn channel_made(
    built: &moose_core::community::BenchmarkLog,
    before: (u64, moose_core::community::Hash),
    name: &str,
) -> Signed {
    let change = Change::CreateChannel(pb::CreateChannel {
        name: name.into(),
        ..Default::default()
    });
    sign_entry(
        &built.owner,
        before.0 + 1,
        Some(before.1),
        T0 / 1000,
        change,
    )
}

/// The server takes `entry` as a change `e` made, which it answers also
/// while `e` waits for the log.
fn accepted(e: &mut Engine, entry: &Signed) {
    let submit = pb::SubmitEntry {
        entry: Some(entry.clone()),
        ..Default::default()
    };
    let asked = (Pending::Submit(entry.clone()), Request::SubmitEntry(submit));
    // Higher than any it asks by itself, and one a server may name.
    let number = 1 << 60;
    e.insert_inflight_request(number, asked.0, asked.1);
    let taken = Reply::EntryAccepted(pb::EntryAccepted::default());
    e.receive(&answered(number, taken), e.now_ms()).unwrap();
}

/// The number of the first request of the kind `is` that `e` sends: it
/// asks for much at once here, and only so much each second.
fn asks(e: &mut Engine, is: fn(&Request) -> bool) -> u64 {
    for _ in 0..30 {
        e.tick(e.now_ms() + 1_000);
        if let Some((id, _)) = asked(&e.take().0).into_iter().find(|(_, r)| is(r)) {
            return id;
        }
    }
    panic!("doesn't ask")
}

fn is_fetch(request: &Request) -> bool {
    matches!(request, Request::GetEntries(_))
}

/// Its sender didn't answer once, so only the server's answer counts:
/// a change of this device that is taken before it says nothing.
#[test]
fn an_own_change_taken_before_the_log_came_marks_nobodys_message() {
    let (mut e, built) = member();
    let at = (built.state.head_sequence, built.state.head_hash);
    let device = SigningKey::generate().public();
    e.heard(1, 5, device, channel_made(&built, at, "never"), T0 / 1000);
    let none = Reply::Entries(pb::Entries::default());
    let id = asks(&mut e, is_fetch);
    e.receive(&answered(id, none), e.now_ms()).unwrap();
    e.tick(e.now_ms() + 11_000);
    let marked = |e: &Event| matches!(e, Event::Notice(Notice::InvalidState { .. }));
    assert_eq!(e.take().1.iter().filter(|e| marked(e)).count(), 1);
    assert!(e.heads_settled());

    let own = channel_made(&built, at, "own");
    let hash = moose_core::community::entry_hash(&own);
    let theirs = channel_made(&built, (at.0 + 1, hash), "theirs");
    e.heard(1, 6, device, theirs.clone(), T0 / 1000);
    let id = asks(&mut e, is_fetch);
    accepted(&mut e, &own);
    assert_eq!(e.log().last(), Some(&own));
    let both = Reply::Entries(pb::Entries {
        entries: vec![own, theirs.clone()],
        ..Default::default()
    });
    e.receive(&answered(id, both), e.now_ms()).unwrap();
    assert_eq!(e.log().last(), Some(&theirs));
    assert!(e.heads_settled());
    assert!(!e.take().1.iter().any(marked));
}

/// While the groups' names are awaited no entry joins the log, so an own
/// change that is taken says nothing of what the server holds.
#[test]
fn an_entry_set_aside_while_a_refusal_is_checked_hides_nothing() {
    let (mut e, built) = member();
    let at = (built.state.head_sequence, built.state.head_hash);
    let device = SigningKey::generate().public();
    let theirs = channel_made(&built, at, "theirs");
    e.heard(1, 5, device, theirs.clone(), T0 / 1000);
    let none = Reply::Entries(pb::Entries::default());
    let id = asks(&mut e, is_fetch);
    e.receive(&answered(id, none), e.now_ms()).unwrap();
    let entries = vec![theirs];
    e.entries_delivered(device, pb::EntriesDelivery { entries });
    let given = asks(&mut e, |r| matches!(r, Request::SubmitEntry(_)));
    let refused = Reply::Error(pb::Error {
        code: ErrorCode::EntryRefused.into(),
        ..Default::default()
    });
    e.receive(&answered(given, refused), e.now_ms()).unwrap();
    assert!(e.sending_held(), "the refusal is checked");
    e.start_group_names(at.0);
    let other = channel_made(&built, at, "other");
    accepted(&mut e, &other);
    let hiding = Event::Notice(Notice::HidingChanges);
    assert!(!e.take().1.contains(&hiding));
    assert!(e.sending_held(), "still checked");
}

#[test]
fn messages_of_channels_the_log_never_names_are_kept_for_a_few_only() {
    let (mut e, _) = member();
    let before = e.channels().len();
    for channel in 1_000_000..1_000_100 {
        let message = pb::StoredMessage {
            id: 1,
            channel,
            ..Default::default()
        };
        e.arrived(message, true);
    }
    assert_eq!(e.channels().len() - before, 16);
}

#[test]
fn an_entry_not_tied_to_its_author_is_dropped_without_failing() {
    let built = moose_core::community::benchmark_log(3, 400).unwrap();
    let mut log = built.log.clone();
    let last = log.pop().unwrap();
    let state = pb::ClientState {
        identity_seed: built.newcomer.to_seed().to_vec(),
        device_seed: built.newcomer_device.to_seed().to_vec(),
        document: Some(built.newcomer_document.clone()),
        certificate: Some(built.newcomer_certificate.clone()),
        log,
        ..Default::default()
    }
    .encode_to_vec();
    let mut engine = Engine::restore(&state, "chat.example").unwrap();
    engine.events_mut().clear();
    // A signature that fails, and an author that is no key.
    let mut forged = last.clone();
    forged.signature[0] ^= 1;
    let mut keyless = last.clone();
    let mut body = pb::CommunityEntry::decode(keyless.body.as_slice()).unwrap();
    body.author = vec![1, 2, 3];
    keyless.body = body.encode_to_vec();
    for entry in [&forged, &keyless] {
        engine.take_entry(entry);
        assert!(
            !engine
                .events()
                .iter()
                .any(|e| matches!(e, Event::Failed { .. })),
            "{:?}",
            engine.events()
        );
    }
    assert_eq!(engine.log().len(), 401);
    engine.take_entry(&last);
    assert_eq!(engine.log().len(), 402);
    let me = engine.identity();
    assert!(engine.community().unwrap().is_member(&me));
}

#[test]
fn a_report_names_its_author_only_when_the_log_shows_that_device_as_theirs() {
    use moose_core::address::Address;
    use moose_core::community::{invite_code_hash, sign_entry};
    use moose_core::identity::{
        DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
    };
    use moose_core::keys::{Purpose, SigningKey};
    use moose_core::report;
    let built = moose_core::community::benchmark_log(3, 10).unwrap();
    // The author joins last, with a device whose key is known here.
    let (author, device) = (SigningKey::generate(), &SigningKey::generate());
    let (mut log, mut state) = (built.log.clone(), built.state.clone());
    let mut add = |by: &SigningKey, change| {
        let at = built.state.members[&built.newcomer.public()].joined_at + 1;
        let head = Some(state.head_hash);
        let entry = sign_entry(by, state.head_sequence + 1, head, at, change);
        state.apply(&entry).unwrap();
        log.push(entry);
    };
    let code = b"a code for the author".to_vec();
    add(
        &built.owner,
        pb::community_entry::Change::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(&code).to_vec(),
            ..Default::default()
        }),
    );
    let document = DocumentContent {
        recovery: RecoveryKey::generate().public(),
        address: Address::parse("author@home.example").unwrap(),
        display_name: "Author".into(),
        devices: vec![issue_device_certificate(&author, device.public(), "", 1)],
        revoked: vec![],
        version: 1,
    };
    add(
        &author,
        pb::community_entry::Change::Join(pb::Join {
            invite_code: code,
            identity_document: Some(sign_document(&author, &document)),
            ..Default::default()
        }),
    );
    let state = pb::ClientState {
        identity_seed: built.newcomer.to_seed().to_vec(),
        device_seed: built.newcomer_device.to_seed().to_vec(),
        document: Some(built.newcomer_document.clone()),
        certificate: Some(built.newcomer_certificate.clone()),
        log,
        ..Default::default()
    }
    .encode_to_vec();
    let mut engine = Engine::restore(&state, "chat.example").unwrap();
    let channel = *built.state.channels.keys().next().unwrap();
    let body = pb::SealedBody {
        group_id: channel.to_be_bytes().to_vec(),
        epoch: 3,
        sent_at: 1000,
        content: Some(pb::Content {
            kind: Some(pb::content::Kind::Text(pb::Text {
                body: "buy now".into(),
                ..Default::default()
            })),
        }),
        ..Default::default()
    };
    let signed = device.sign(Purpose::Message, body.encode_to_vec());
    // The same body the author's device signed, under its own
    // certificate, under one a stranger issued for that device, and
    // under one another member issued for it.
    let stranger = SigningKey::generate();
    let report_of = |id: u64, by: &SigningKey| {
        let sealed = pb::Sealed {
            body: Some(signed.clone()),
            device_certificate: Some(issue_device_certificate(by, device.public(), "", 1)),
            padding: Vec::new(),
        };
        let (_, seal_key) =
            report::verify_report_key(&report::report_key(&built.newcomer_device)).unwrap();
        pb::Report {
            id,
            channel,
            message: 42,
            created_at: 1,
            sealed: report::seal(
                &seal_key,
                &pb::ReportBody {
                    channel,
                    message: 42,
                    sealed_message: sealed.encode_to_vec(),
                    reason: pb::ReportReason::Spam.into(),
                    comment: String::new(),
                },
            ),
            sender_device: device.public().to_vec(),
            epoch: 3,
            closed_at: 0,
            closed_by: Vec::new(),
            envelope: Vec::new(),
        }
    };
    engine.events_mut().clear();
    engine.reports(vec![
        report_of(1, &author),
        report_of(2, &stranger),
        report_of(3, &built.owner),
    ]);
    let Some(Event::Reports(reports)) = engine.events_mut().pop() else {
        panic!("{:?}", engine.events())
    };
    let shown: Vec<_> = reports
        .iter()
        .map(|r| (r.reported.as_ref().map(|x| x.sender), r.problem.is_some()))
        .collect();
    assert_eq!(
        shown,
        [(Some(author.public()), false), (None, true), (None, true)]
    );
}

#[test]
fn the_view_is_shown_again_when_the_verification_wait_ends() {
    let built = moose_core::community::benchmark_log(3, 10).unwrap();
    let mut log = built.log.clone();
    let joined = built.state.members[&built.newcomer.public()].joined_at;
    log.push(moose_core::community::sign_entry(
        &built.owner,
        built.state.head_sequence + 1,
        Some(built.state.head_hash),
        joined + 1,
        pb::community_entry::Change::SetCommunity(pb::SetCommunity {
            verification_level: Some(pb::VerificationLevel::Wait.into()),
            ..Default::default()
        }),
    ));
    let state = pb::ClientState {
        identity_seed: built.newcomer.to_seed().to_vec(),
        device_seed: built.newcomer_device.to_seed().to_vec(),
        document: Some(built.newcomer_document.clone()),
        certificate: Some(built.newcomer_certificate.clone()),
        log,
        ..Default::default()
    }
    .encode_to_vec();
    let mut engine = Engine::restore(&state, "chat.example").unwrap();
    engine.tick((joined + 60) * 1000);
    assert_eq!(engine.verification_wait(), 540);
    let ends = (joined + 600) * 1000;
    assert!(engine.next_wakeup().is_some_and(|at| at <= ends));
    assert!(engine.take_log_moved(), "the restored log was replayed");
    engine.events_mut().clear();
    engine.tick(ends);
    assert_eq!(engine.verification_wait(), 0);
    assert!(
        engine.events().contains(&Event::CommunityChanged),
        "{:?}",
        engine.events()
    );
    // A change shown without a new entry leaves nothing to save.
    assert!(!engine.take_log_moved());
}

/// `cargo test --release -p moose-client join_benchmark -- --ignored --nocapture`
#[test]
#[ignore = "takes a minute; run by hand with --release"]
fn join_benchmark_a_1000_member_community_of_3000_devices() {
    let start = std::time::Instant::now();
    let result = benchmark_join(1000, 4000, 3000, 50, 50.0, &|| {
        start.elapsed().as_secs_f64() * 1000.0
    })
    .unwrap();
    // Each part's WebAssembly time over its native time, as measured by
    // `benchmark_join` in Node (V8) at this size: the add and the join
    // are slower there than the replay, so each part is scaled by its
    // own ratio rather than the total by one.
    const REPLAY: f64 = 2.0;
    const ADD: f64 = 5.3;
    const JOIN: f64 = 3.1;
    const APPLY: f64 = 1.2;
    let browser = (REPLAY * result.replay_ms).max(ADD * result.add_ms + result.upload_ms)
        + result.download_ms
        + JOIN * result.join_ms;
    println!(
        "{result:?} total_ms {:.0} browser estimate {browser:.0}",
        result.total_ms()
    );
    // #general opens within 8 s in the browser, with 1.3 s left for
    // events, the claim, ordering and round trips.
    assert!(browser < 6_700.0, "{browser:.0} ms: {result:?}");
    // Each other device applies one commit per shared group entered:
    // within 0.4 s in the browser.
    assert!(APPLY * result.apply_ms < 400.0, "{result:?}");
    // A device away for a week in which 50 members joined: its
    // restore, the replay of the week's entries (bounded here by a
    // whole replay), and the 50 adds of that channel's group.
    let back = REPLAY * (result.restore_ms + result.replay_ms)
        + APPLY * result.away_ms
        + result.away_download_ms;
    println!("back after 50 joins: browser estimate {back:.0}");
    // A device away for a week in which 50 members joined opens a
    // channel within 20 s in the browser.
    assert!(back < 20_000.0, "{back:.0} ms: {result:?}");
}

#[test]
fn the_join_benchmark_runs_on_a_small_community() {
    let start = std::time::Instant::now();
    let result = benchmark_join(3, 400, 4, 2, 50.0, &|| {
        start.elapsed().as_secs_f64() * 1000.0
    })
    .unwrap();
    assert!(result.add_bytes.iter().all(|&b| b > 0), "{result:?}");
    assert!(result.total_ms() >= result.download_ms + result.join_ms);
    assert!(result.away_ms > 0.0, "{result:?}");
}

#[test]
fn a_document_that_hides_the_device_s_name_hides_it_in_key_packages_and_messages_too() {
    let mut e = engine();
    let names = |bytes: &[u8]| bytes.windows(6).any(|w| w == b"Laptop");
    let shown = |e: &Engine| {
        let d = &e.device();
        names(&d.key_package().unwrap()) || names(&d.last_resort_key_package().unwrap())
    };
    assert!(shown(&e));
    e.set_published(true);
    let hidden = moose_core::identity::hide_details(&e.keys().identity, &e.keys().document)
        .unwrap()
        .unwrap();
    e.set_document(hidden, 5_000);
    assert_eq!(e.document_version(), 2);
    assert!(!shown(&e));
    assert!(!names(&e.keys().certificate.body));
    assert!(!e.published(), "the packages the server holds name it");

    // One saved with the certificate from before takes the document's.
    let keys = Keys {
        identity: SigningKey::from_seed(&e.keys().identity.to_seed()),
        device: SigningKey::from_seed(&e.keys().device.to_seed()),
        document: e.keys().document.clone(),
        certificate: issue_device_certificate(
            &e.keys().identity,
            e.keys().device.public(),
            "Laptop",
            1,
        ),
    };
    let again = Engine::new(keys, "chat.example", Intent::SignIn).unwrap();
    assert!(!shown(&again));
}

#[test]
fn the_engine_benchmark_runs_on_a_small_log() {
    let start = std::time::Instant::now();
    let result = benchmark_engine(3, 400, &|| start.elapsed().as_secs_f64() * 1000.0).unwrap();
    assert_eq!(result.entries, 402);
}
use moose_core::address::Address;
use moose_core::identity::{DocumentContent, RecoveryKey, issue_device_certificate, sign_document};

pub(crate) fn engine() -> Engine {
    engine_of(&RecoveryKey::generate())
}

/// One whose person has this `recovery` key.
pub(crate) fn engine_of(recovery: &RecoveryKey) -> Engine {
    let identity = SigningKey::generate();
    let device = SigningKey::generate();
    let certificate = issue_device_certificate(&identity, device.public(), "Laptop", 1);
    let document = sign_document(
        &identity,
        &DocumentContent {
            recovery: recovery.public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: vec![certificate.clone()],
            revoked: vec![],
            version: 1,
        },
    );
    let keys = Keys {
        identity,
        device,
        document,
        certificate,
    };
    Engine::new(keys, "chat.example", Intent::SignIn).unwrap()
}

#[test]
fn a_document_above_what_changes_lead_to_is_not_taken() {
    let mut e = engine();
    let now = 1_750_000_000;
    // The highest a version may be: 10 minutes ahead, in milliseconds.
    let most = (now + 600) * 1_000;
    for (version, taken) in [(most + 1, false), (most, true)] {
        let mut body = pb::IdentityDocument::decode(e.keys().document.body.as_slice()).unwrap();
        body.version = version;
        let document = e
            .keys()
            .identity
            .sign(Purpose::IdentityDocument, body.encode_to_vec());
        e.set_document(document, now * 1_000);
        assert_eq!(e.document_version() == version, taken);
    }
}

/// Whether it says so itself or by the home that passes it on.
#[test]
fn a_number_too_high_to_count_on_from_is_refused() {
    let named = |n: u64| pb::Response {
        request_id: 99,
        result: Some(Reply::Commits(pb::Commits {
            epoch: n,
            ..Default::default()
        })),
    };
    let frame = |space, frame| {
        let frame = Some(frame);
        pb::ServerFrame { space, frame }.encode_to_vec()
    };
    for (n, taken) in [(1 << 61, true), ((1 << 61) + 1, false), (u64::MAX, false)] {
        let mut e = engine();
        let direct = frame(e.space(), Frame::Response(named(n)));
        assert_eq!(e.receive(&direct, T0).is_ok(), taken, "{n}");
        e.set_reading(Some(("hub.example".into(), 8)));
        e.set_relaying_state(true);
        let hub = frame(8, Frame::Response(named(n)));
        let passed_on = frame(e.space(), Frame::FromHub(hub));
        assert_eq!(e.receive(&passed_on, T0).is_ok(), taken, "{n}");
    }
}

/// An old invite redeemed at a community's founding server once it
/// moved: the server refuses the Join naming the hub, and the joiner is
/// told to join there with the same invite rather than given up.
#[test]
fn a_join_at_a_community_that_moved_is_sent_on_to_its_hub() {
    let mut e = engine();
    e.set_intent(Intent::Join {
        invite_code: b"code".to_vec(),
    });
    e.take();
    e.admit_at(pb::Head {
        root_hash: vec![1; 32],
        sequence: 4,
        hash: vec![2; 32],
        invite_keyed: false,
    });
    e.pump();
    let (frames, _) = e.take();
    let asked = frames
        .iter()
        .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
        .find(|f| matches!(f.request, Some(Request::SubmitEntry(_))))
        .expect("the join is submitted");
    let moved = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id: asked.request_id,
            result: Some(Reply::Error(pb::Error {
                code: ErrorCode::SpaceMoved as i32,
                message: "This community moved to b.example.".into(),
                moved_domain: "b.example".into(),
                moved_space: 7,
                ..Default::default()
            })),
        })),
        space: 0,
    };
    e.receive(&moved.encode_to_vec(), 1_800_000_000_000)
        .unwrap();
    let (frames, events) = e.take();
    assert!(frames.is_empty(), "nothing more is sent here");
    assert!(
        events
            .iter()
            .any(|ev| matches!(ev, Event::JoinMoved { domain, space: 7 } if domain == "b.example")),
        "{events:?}"
    );
    assert!(!events.iter().any(|ev| matches!(ev, Event::Failed { .. })));
}

#[test]
fn a_join_proves_a_keyed_invites_code_and_shows_any_other() {
    use moose_core::community::{invite_code_hash, invite_proof, new_invite_code};
    let code = new_invite_code();
    for keyed in [true, false] {
        let mut e = engine();
        e.set_intent(Intent::Join {
            invite_code: code.clone(),
        });
        e.take();
        e.request(Pending::Head, Request::GetHead(e.head_request()));
        e.pump();
        let (frames, _) = e.take();
        let asked = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        assert_eq!(
            asked.request,
            Some(Request::GetHead(pb::GetHead {
                invite_code_hash: invite_code_hash(&code).to_vec(),
            }))
        );
        e.admit_at(pb::Head {
            root_hash: vec![1; 32],
            sequence: 4,
            hash: vec![2; 32],
            invite_keyed: keyed,
        });
        e.pump();
        let (frames, _) = e.take();
        let join = frames
            .iter()
            .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
            .find_map(|f| match f.request {
                Some(Request::SubmitEntry(s)) => match decode_entry(&s.entry?)?.change {
                    Some(Change::Join(j)) => Some(j),
                    _ => None,
                },
                _ => None,
            })
            .expect("a join is submitted");
        if keyed {
            assert!(join.invite_code.is_empty());
            assert_eq!(join.code_hash, invite_code_hash(&code));
            assert_eq!(
                join.code_proof,
                invite_proof(&code, &[1; 32], &e.keys().identity.public(), &[2; 32])
            );
        } else {
            // A code of the keyed form, for an invite without a key, is
            // shown: apps before 0.3.0 replay no proof.
            assert_eq!(join.invite_code, code);
            assert!(join.code_proof.is_empty() && join.code_hash.is_empty());
        }
    }
}

#[test]
fn a_commit_too_large_for_a_frame_goes_in_parts_one_at_a_time() {
    let mut e = engine();
    let commit = pb::SubmitCommit {
        unreadable_at: None,
        group: 0,
        channel: 7,
        epoch: 3,
        commit: vec![1; 100],
        welcome: vec![2; 12 * 1024 * 1024],
        tree: vec![3; 8 * 1024 * 1024],
        head_sequence: 9,
    };
    e.request(
        Pending::Commit { slot: 7 },
        Request::SubmitCommit(commit.clone()),
    );
    // A small one goes whole.
    let small = pb::SubmitCommit {
        welcome: vec![],
        tree: vec![],
        ..commit.clone()
    };
    e.request(
        Pending::Commit { slot: 8 },
        Request::SubmitCommit(small.clone()),
    );
    e.pump();
    let decode = |frames: Vec<Vec<u8>>| -> Vec<pb::ClientFrame> {
        frames
            .iter()
            .map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap())
            .collect()
    };
    let part = |frame: &pb::ClientFrame| match &frame.request {
        Some(Request::SubmitCommitPart(p)) => p.clone(),
        other => panic!("not a part: {other:?}"),
    };
    let answer = |id, result| {
        pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: id,
                result: Some(result),
            })),
            space: 0,
        }
        .encode_to_vec()
    };
    let busy = pb::Error {
        code: ErrorCode::RateLimited as i32,
        ..Default::default()
    };
    // Only the first part goes until it is taken.
    let frames = decode(e.take().0);
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[1].request, Some(Request::SubmitCommit(small)));
    let first = part(&frames[0]);
    assert_eq!((first.index, first.last), (0, false));
    let mut whole = first.bytes.clone();
    // A refusal of a part waits and sends the whole again, from part 0.
    e.receive(&answer(frames[0].request_id, Reply::Error(busy)), T0)
        .unwrap();
    assert!(e.take().0.is_empty(), "nothing more is sent at once");
    assert!(matches!(
        e.queued_requests().front(),
        Some((_, Pending::Commit { slot: 7 }, Request::SubmitCommit(c))) if *c == commit
    ));
    e.tick(T0 + RATE_LIMITED_WAIT_MS);
    let again = decode(e.take().0);
    assert_eq!(part(&again[0]).index, 0);
    // Each Ok sends the next part; the last is answered for the whole.
    let mut id = again[0].request_id;
    for n in 1..3u32 {
        e.receive(
            &answer(id, Reply::Ok(pb::Empty {})),
            T0 + RATE_LIMITED_WAIT_MS,
        )
        .unwrap();
        let next = decode(e.take().0);
        assert_eq!(next.len(), 1);
        assert!(next[0].encoded_len() <= 16 * 1024 * 1024);
        let p = part(&next[0]);
        assert_eq!((p.index, p.last), (n, n == 2));
        whole.extend_from_slice(&p.bytes);
        id = next[0].request_id;
    }
    assert_eq!(pb::SubmitCommit::decode(whole.as_slice()).unwrap(), commit);
    assert!(matches!(
        e.inflight_requests().get(&id),
        Some((Pending::Commit { slot: 7 }, _))
    ));
}

#[test]
fn a_second_commit_in_parts_waits_until_the_first_has_sent_its_last_part() {
    let mut e = engine();
    let large = |channel| pb::SubmitCommit {
        unreadable_at: None,
        group: 0,
        channel,
        epoch: 3,
        commit: vec![1; 100],
        welcome: vec![2; 12 * 1024 * 1024],
        tree: vec![3; 8 * 1024 * 1024],
        head_sequence: 9,
    };
    for channel in [7, 8] {
        e.request(
            Pending::Commit { slot: channel },
            Request::SubmitCommit(large(channel)),
        );
    }
    let decode = |frames: Vec<Vec<u8>>| -> Vec<(u64, pb::SubmitCommitPart)> {
        frames
            .iter()
            .map(|f| {
                let frame = pb::ClientFrame::decode(f.as_slice()).unwrap();
                match frame.request {
                    Some(Request::SubmitCommitPart(p)) => (frame.request_id, p),
                    other => panic!("not a part: {other:?}"),
                }
            })
            .collect()
    };
    let ok = |id| {
        pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: id,
                result: Some(Reply::Ok(pb::Empty {})),
            })),
            space: 0,
        }
        .encode_to_vec()
    };
    e.pump();
    let shape = |sent: &[(u64, pb::SubmitCommitPart)]| -> Vec<(u32, bool)> {
        sent.iter().map(|(_, p)| (p.index, p.last)).collect()
    };
    // The second commit's first part goes only once the first commit's
    // last part is out: never between its parts.
    let sent = decode(e.take().0);
    assert_eq!(shape(&sent), vec![(0, false)]);
    // Until the answer, no time passing lets the second go.
    e.tick(T0);
    assert_eq!(e.next_wakeup(), None);
    e.receive(&ok(sent[0].0), T0).unwrap();
    let sent = decode(e.take().0);
    assert_eq!(shape(&sent), vec![(1, false)]);
    e.receive(&ok(sent[0].0), T0).unwrap();
    let sent = decode(e.take().0);
    assert_eq!(shape(&sent), vec![(2, true), (0, false)]);
}

#[test]
fn an_upload_in_parts_waits_longer_each_time_no_place_is_free() {
    let mut e = engine();
    e.request(
        Pending::Commit { slot: 7 },
        Request::SubmitCommit(pb::SubmitCommit {
            unreadable_at: None,
            group: 0,
            channel: 7,
            epoch: 3,
            commit: vec![1; 100],
            welcome: vec![2; 12 * 1024 * 1024],
            tree: vec![3; 8 * 1024 * 1024],
            head_sequence: 9,
        }),
    );
    let answer = |id, result| {
        pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: id,
                result: Some(result),
            })),
            space: 0,
        }
        .encode_to_vec()
    };
    let busy = || {
        Reply::Error(pb::Error {
            code: ErrorCode::RateLimited as i32,
            ..Default::default()
        })
    };
    let first_id = |e: &mut Engine| {
        let frames = e.take().0;
        assert_eq!(frames.len(), 1);
        pb::ClientFrame::decode(frames[0].as_slice())
            .unwrap()
            .request_id
    };
    e.pump();
    let mut now = T0;
    // 1 s, 2 s, 4 s ... between tries, up to a minute.
    for wait in [1_000, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000] {
        let id = first_id(&mut e);
        e.receive(&answer(id, busy()), now).unwrap();
        assert_eq!(
            e.queued_requests().front().map(|(at, _, _)| *at),
            Some(now + wait)
        );
        now += wait;
        e.tick(now);
    }
    // A part taken starts the waits again from a second.
    let id = first_id(&mut e);
    e.receive(&answer(id, Reply::Ok(pb::Empty {})), now)
        .unwrap();
    let id = first_id(&mut e);
    e.receive(&answer(id, busy()), now).unwrap();
    assert_eq!(
        e.queued_requests().front().map(|(at, _, _)| *at),
        Some(now + 1_000)
    );
}

#[test]
fn a_conversations_engine_takes_only_its_own_spaces_frames() {
    let mut e = engine();
    e.set_space(5);
    e.open_space(T0);
    let (frames, _) = e.take();
    let open = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
    assert_eq!(open.space, 5);
    let ready = |space| {
        pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: open.request_id,
                result: Some(Reply::Ready(pb::Ready {
                    member: true,
                    ..Default::default()
                })),
            })),
            space,
        }
        .encode_to_vec()
    };
    // The community's answer to a request of the same number.
    e.receive(&ready(0), T0).unwrap();
    assert!(!e.take().1.contains(&Event::SignedIn { member: true }));
    e.receive(&ready(5), T0).unwrap();
    assert!(e.take().1.contains(&Event::SignedIn { member: true }));
}

#[test]
fn a_refused_space_says_so_apart_from_other_failures() {
    let mut e = engine();
    e.create_space(pb::SpaceKind::Direct, T0);
    let (frames, _) = e.take();
    let asked = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
    let refusal = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id: asked.request_id,
            result: Some(Reply::Error(pb::Error {
                code: ErrorCode::NotPermitted.into(),
                message: "Too many conversations.".into(),
                ..Default::default()
            })),
        })),
        space: 0,
    };
    e.receive(&refusal.encode_to_vec(), T0).unwrap();
    assert_eq!(
        e.take().1,
        vec![Event::SpaceRefused {
            message: "Too many conversations.".into()
        }]
    );
}

fn voice_frame(
    event: Option<pb::VoiceChanged>,
    answer: Option<(u64, Vec<pb::VoiceChanged>)>,
) -> Vec<u8> {
    let frame = match (event, answer) {
        (Some(v), _) => Frame::Event(pb::Event {
            event: Some(pb::event::Event::VoiceChanged(v)),
        }),
        (None, Some((request_id, rooms))) => Frame::Response(pb::Response {
            request_id,
            result: Some(Reply::Voice(pb::Voice { rooms })),
        }),
        _ => unreachable!(),
    };
    pb::ServerFrame {
        frame: Some(frame),
        space: 0,
    }
    .encode_to_vec()
}

fn in_call(channel: Id, who: &[&SigningKey]) -> pb::VoiceChanged {
    pb::VoiceChanged {
        channel,
        participants: who
            .iter()
            .map(|k| pb::VoiceParticipant {
                identity: k.public().as_bytes().to_vec(),
                device: k.public().as_bytes().to_vec(),
            })
            .collect(),
    }
}

fn ask_voice(e: &mut Engine, request_id: u64) {
    e.insert_inflight_request(
        request_id,
        Pending::Voice,
        Request::GetVoice(pb::GetVoice {}),
    );
}

#[test]
fn only_a_call_seen_starting_after_the_calls_were_listed_is_dated() {
    let mut e = engine();
    let bea = SigningKey::generate();
    let gil = SigningKey::generate();
    // Before the listing, an event can't tell a new call from one
    // under way.
    e.receive(&voice_frame(Some(in_call(1, &[&bea])), None), T0)
        .unwrap();
    ask_voice(&mut e, 7);
    e.receive(
        &voice_frame(None, Some((7, vec![in_call(1, &[&bea])]))),
        T0 + 1,
    )
    .unwrap();
    assert!(
        e.call_started().is_empty(),
        "a call found on connecting rang"
    );
    // A call beginning in another channel is dated; a second person
    // joining doesn't move its start.
    e.receive(&voice_frame(Some(in_call(2, &[&gil])), None), T0 + 5)
        .unwrap();
    e.receive(&voice_frame(Some(in_call(2, &[&gil, &bea])), None), T0 + 9)
        .unwrap();
    assert_eq!(e.call_started().get(&2), Some(&(T0 + 5)));
    assert_eq!(e.call_started().get(&1), None);
    // An ended call is forgotten, and the next one dated anew.
    e.receive(&voice_frame(Some(in_call(2, &[])), None), T0 + 20)
        .unwrap();
    assert_eq!(e.call_started().get(&2), None);
    e.receive(&voice_frame(Some(in_call(2, &[&bea])), None), T0 + 30)
        .unwrap();
    assert_eq!(e.call_started().get(&2), Some(&(T0 + 30)));
}

#[test]
fn a_reconnect_keeps_the_start_of_a_call_still_going_and_dates_none_found() {
    let mut e = engine();
    let bea = SigningKey::generate();
    ask_voice(&mut e, 7);
    e.receive(&voice_frame(None, Some((7, vec![]))), T0)
        .unwrap();
    e.receive(&voice_frame(Some(in_call(1, &[&bea])), None), T0 + 5)
        .unwrap();
    e.receive(&voice_frame(Some(in_call(2, &[&bea])), None), T0 + 6)
        .unwrap();
    e.disconnected();
    // Events after reconnecting and before the listing date nothing.
    e.receive(&voice_frame(Some(in_call(3, &[&bea])), None), T0 + 8)
        .unwrap();
    ask_voice(&mut e, 8);
    e.receive(
        &voice_frame(
            None,
            Some((8, vec![in_call(1, &[&bea]), in_call(3, &[&bea])])),
        ),
        T0 + 9,
    )
    .unwrap();
    assert_eq!(
        e.call_started()
            .iter()
            .map(|(k, v)| (*k, *v))
            .collect::<Vec<_>>(),
        vec![(1, T0 + 5)],
    );
}

#[test]
fn an_answer_to_a_call_that_was_left_is_ignored() {
    let mut e = engine();
    e.insert_inflight_request(
        9,
        Pending::Call(call::PendingCall::Keys { channel: 1 }),
        Request::SendCallKeys(pb::SendCallKeys::default()),
    );
    let frame = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id: 9,
            result: Some(Reply::CallKeysSent(pb::CallKeysSent::default())),
        })),
        space: 0,
    };
    e.receive(&frame.encode_to_vec(), T0).unwrap();
    assert!(e.take().1.is_empty());
}

#[test]
fn an_inbox_change_is_passed_on() {
    let mut e = engine();
    let frame = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event {
            event: Some(pb::event::Event::InboxChanged(pb::InboxChanged {})),
        })),
        space: 0,
    };
    e.receive(&frame.encode_to_vec(), T0).unwrap();
    assert_eq!(e.take().1, vec![Event::InboxChanged]);
}

#[test]
fn a_restored_conversations_engine_keeps_its_space() {
    let mut e = engine();
    e.set_space(5);
    let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
    assert_eq!(restored.space(), 5);
}

#[test]
fn a_restore_uses_shared_group_names_from_where_reader_history_begins() {
    use crate::names::names_keys::{Read, channel};

    let mut r = Read::owned();
    let by = r.owner_key();
    r.e.switch_mode(true).unwrap();
    let early = r.log().head_sequence;
    let early_hash = r.log().head_hash;
    let early_names = r.e.assignment().names_at(early);
    r.write(&by, channel("second"), None);
    let late = r.log().head_sequence;
    let late_names = r.e.assignment().names_at(late);
    let (&slot, channels) = late_names.first_key_value().unwrap();
    assert_eq!(channels.len(), 2);
    let mut group = r.e.new_group(slot, 2, Head::of(r.log())).unwrap();
    for &channel in channels {
        group.carry(channel, 2, 2, Vec::new());
    }
    *r.e.slots_mut().entry(slot).or_default().group_mut() = Some(group);
    assert_eq!(r.e.replay_from(), late);

    r.e.restore_stays(&[pb::ChannelStay {
        channel: r.channel,
        stood: vec![pb::StoodUnder {
            epoch: 1,
            keys: vec![1; 32],
            head: early,
            head_hash: early_hash.to_vec(),
            ..Default::default()
        }],
        ..Default::default()
    }]);
    let bytes = r.e.snapshot();
    let mut state = pb::ClientState::decode(bytes.as_slice()).unwrap();
    assert_eq!(state.replay_from, early);
    assert_eq!(state.names_at, early);
    let restored = Engine::restore(&bytes, "chat.example").unwrap();
    assert_eq!(restored.group_names().pending(), None);
    assert_eq!(restored.assignment().names_at(late), late_names);
    assert!(restored.slots()[&slot].group().is_some());

    // An earlier snapshot saved readers and group names at the newer head.
    state.replay_from = late;
    state.names_at = late;
    state.names = late_names
        .iter()
        .map(|(&group, channels)| pb::GroupNames {
            group,
            channels: channels.iter().copied().collect(),
        })
        .collect();
    let names = pb::Groups {
        groups: early_names
            .into_iter()
            .map(|(group, channels)| pb::GroupChannels {
                group,
                channels: channels.into_iter().collect(),
            })
            .collect(),
    };
    let head = pb::Head {
        sequence: late,
        hash: r.log().head_hash.to_vec(),
        ..Default::default()
    };
    let entries = Reply::Entries(pb::Entries {
        head: Some(head.clone()),
        entries: state.log[early as usize + 1..].to_vec(),
    });
    let snapshot = state.encode_to_vec();
    for wrong_names in [true, false] {
        let mut restored = Engine::restore(&snapshot, "chat.example").unwrap();
        assert_eq!(restored.group_names().pending(), Some(early));
        // What this device would call the groups meanwhile isn't saved.
        let saved = pb::ClientState::decode(restored.snapshot().as_slice()).unwrap();
        assert!(saved.names.is_empty() && saved.names_at == 0);
        let challenge = pb::ServerFrame {
            space: 0,
            frame: Some(Frame::Challenge(pb::Challenge {
                server_name: "chat.example".into(),
                ..Default::default()
            })),
        };
        let now = r.e.now_ms();
        restored.receive(&challenge.encode_to_vec(), now).unwrap();
        let auth = asked(&restored.take().0)
            .into_iter()
            .find(|(_, request)| matches!(request, Request::Auth(_)))
            .unwrap()
            .0;
        let ready = Reply::Ready(pb::Ready {
            head: Some(head.clone()),
            member: true,
            shared_groups: true,
            ..Default::default()
        });
        restored.receive(&answered(auth, ready), now).unwrap();
        let requests = asked(&restored.take().0);
        let naming = requests
            .iter()
            .find(|(_, request)| matches!(request, Request::GetGroups(_)))
            .unwrap();
        assert!(matches!(naming.1, Request::GetGroups(pb::GetGroups { at }) if at == early));
        let fetch = requests
            .iter()
            .find(|(_, request)| is_fetch(request))
            .unwrap()
            .0;
        restored
            .receive(&answered(fetch, entries.clone()), now)
            .unwrap();
        assert_eq!(restored.log_head(), early);

        let supplied = if wrong_names {
            pb::Groups::default()
        } else {
            names.clone()
        };
        restored
            .receive(&answered(naming.0, Reply::Groups(supplied)), now)
            .unwrap();
        if wrong_names {
            assert_eq!(restored.group_names().pending(), Some(early));
            assert_eq!(restored.log_head(), early);
            let (frames, events) = restored.take();
            assert!(asked(&frames).iter().all(|(_, request)| !is_fetch(request)));
            assert!(events.iter().any(|event| matches!(
                event, Event::Failed { message, .. } if message.contains("groups wrongly")
            )));
            continue;
        }
        let resumed = asks(&mut restored, is_fetch);
        restored
            .receive(&answered(resumed, entries.clone()), restored.now_ms())
            .unwrap();
        assert_eq!(restored.group_names().pending(), None);
        assert_eq!(restored.log_head(), late);
        assert_eq!(restored.assignment().names_at(late), late_names);
        assert!(restored.readers_at(r.channel, early).is_some());
        assert!(restored.slots()[&slot].group().is_some());
    }
}

#[test]
fn a_zero_replay_limit_can_keep_names_from_when_the_device_was_first_listed() {
    let mut r = crate::names::names_keys::Read::joined();
    r.e.switch_mode(true).unwrap();
    let bytes = r.e.snapshot();
    let state = pb::ClientState::decode(bytes.as_slice()).unwrap();
    assert_eq!(state.replay_from, 0);
    assert!(state.names_at > 0);
    assert!(!state.names.is_empty());

    let restored = Engine::restore(&bytes, "chat.example").unwrap();
    assert_eq!(restored.group_names().pending(), None);
    assert_eq!(restored.log_head(), r.e.log_head());
    assert_eq!(
        restored.assignment().names_at(state.names_at),
        r.e.assignment().names_at(state.names_at)
    );
}

#[test]
fn keys_a_state_saved_before_vouchers_were_recorded_holds_come_back_unchecked() {
    let mut e = engine();
    e.inherit_keys(BTreeMap::from([(3, vec![HeldKey::confirmed(4, [7; 32])])]));
    // As an earlier version saved it: no keys_checked.
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    for g in &mut state.groups {
        g.keys_checked = false;
    }
    let restored = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    assert_eq!(
        restored.epoch_keys(),
        BTreeMap::from([(3, vec![HeldKey::unchecked(4, [7; 32])])])
    );
}

#[test]
fn an_unchecked_key_stays_where_an_earlier_version_reads_it() {
    let mut e = engine();
    e.inherit_keys(BTreeMap::from([(3, vec![HeldKey::confirmed(4, [7; 32])])]));
    // Saved by an earlier version, which reads only epoch_keys.
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    for g in &mut state.groups {
        g.keys_checked = false;
    }
    let restored = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    let state = pb::ClientState::decode(restored.snapshot().as_slice()).unwrap();
    let g = state.groups.iter().find(|g| g.channel == 3).unwrap();
    let epochs: Vec<u64> = g.epoch_keys.iter().map(|k| k.epoch).collect();
    assert_eq!(epochs, [4]);
    // Read back as itself, not as a confirmed key beside it.
    let again = Engine::restore(&restored.snapshot(), "chat.example").unwrap();
    assert_eq!(
        again.epoch_keys(),
        BTreeMap::from([(3, vec![HeldKey::unchecked(4, [7; 32])])])
    );
}

#[test]
fn a_key_one_member_vouched_for_stays_where_an_earlier_version_reads_it() {
    // A key carried over from 0.4.0 that one member's message opened
    // is vouched for, not confirmed: going back to 0.4.0 must still
    // find it, or that epoch's history no longer opens there.
    let mut e = engine();
    let vouched = HeldKey {
        epoch: 5,
        key: [7; 32],
        vouched_by: vec![SigningKey::generate().public()],
        unchecked: false,
    };
    e.inherit_keys(BTreeMap::from([(
        3,
        vec![
            HeldKey::confirmed(4, [6; 32]),
            vouched.clone(),
            HeldKey::confirmed(6, [8; 32]),
        ],
    )]));
    let state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    let g = state.groups.iter().find(|g| g.channel == 3).unwrap();
    let epochs: Vec<u64> = g.epoch_keys.iter().map(|k| k.epoch).collect();
    assert_eq!(epochs, [4, 5, 6]);
    let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
    assert!(restored.epoch_keys()[&3].contains(&vouched));
}

#[test]
fn inherited_keys_of_a_channel_with_no_group_survive_a_restore_as_vouched_for() {
    let mut e = engine();
    let keys = vec![
        HeldKey::confirmed(4, [7; 32]),
        HeldKey {
            epoch: 5,
            key: [8; 32],
            vouched_by: vec![SigningKey::generate().public()],
            unchecked: false,
        },
        HeldKey::unchecked(6, [9; 32]),
    ];
    e.inherit_keys(BTreeMap::from([(3, keys.clone())]));
    let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
    assert_eq!(restored.epoch_keys(), BTreeMap::from([(3, keys)]));
}

#[test]
fn queued_texts_keep_their_send_ids_across_a_restore() {
    let mut e = engine();
    let texts = [Queued::text("first"), Queued::text("second")];
    assert_ne!(texts[0].send_id, texts[1].send_id);
    e.outbox
        .queue_mut(1)
        .extend(texts.iter().cloned().map(Outgoing::Text));
    let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
    let kept: Vec<(String, [u8; 16])> = restored
        .outbox
        .queue(1)
        .iter()
        .map(|o| match o {
            Outgoing::Text(t) => (t.body().to_owned(), t.send_id),
            Outgoing::Control(_) | Outgoing::Pins(_) | Outgoing::NamesKey => {
                panic!("a control message was kept")
            }
        })
        .collect();
    assert_eq!(
        kept,
        texts.map(|t| (t.body().to_owned(), t.send_id)).to_vec()
    );
}

#[test]
fn a_text_not_sent_is_given_back_whole_by_the_reference_it_was_queued_under() {
    let mut e = engine();
    let post = pb::Content {
        kind: Some(pb::content::Kind::Text(pb::Text {
            body: "words".into(),
            title: "Title".into(),
            ..Default::default()
        })),
    };
    let given_up = |e: &mut Engine| {
        let mut found = e.take().1.into_iter().filter_map(|ev| match ev {
            Event::Failed { unsent, .. } => unsent,
            _ => None,
        });
        found
            .next()
            .map(|u| (u.reference, u.text.title, u.text.body))
    };
    let whole = |reference| Some((reference, "Title".to_owned(), "words".to_owned()));
    // Refused at once: no such channel, and no forum.
    let reference = e.send_content(1, post.clone(), None, T0);
    assert_eq!(given_up(&mut e), whole(reference));
    // Queued, then kept through a restart, then given up.
    let mut queued = Queued::placed(post, None);
    queued.queued_at = 7;
    let reference = e.reference_of(&queued);
    e.outbox.queue_mut(1).push_back(Outgoing::Text(queued));
    let mut restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
    let listed = restored.queued();
    assert_eq!(
        listed
            .iter()
            .map(|u| (u.channel, u.reference, u.queued_at))
            .collect::<Vec<_>>(),
        [(1, reference, 7)]
    );
    restored.stop_sending();
    assert_eq!(given_up(&mut restored), whole(reference));
    assert!(restored.queued().is_empty());
}

#[test]
fn a_text_removed_elsewhere_leaves_the_queue_alone_and_for_good() {
    let mut e = engine();
    let reaction = pb::Content {
        kind: Some(pb::content::Kind::Reaction(pb::Reaction {
            emoji: "x".into(),
            ..Default::default()
        })),
    };
    let texts = [Queued::text("removed"), Queued::placed(reaction, None)];
    let [removed, kept] = [texts[0].send_id, texts[1].send_id];
    let outbox = &mut e.outbox.queue_mut(1);
    outbox.extend(texts.map(Outgoing::Text));
    let saved = e.snapshot();
    let waiting = |e: &Engine| -> Vec<[u8; 16]> {
        let texts = e.outbox.queue(1).iter().filter_map(|o| match o {
            Outgoing::Text(t) => Some(t.send_id),
            _ => None,
        });
        texts.collect()
    };
    let done = e.forget_queued(&removed).unwrap();
    assert_eq!(waiting(&e), [kept]);
    assert!(e.forget_queued(&removed).is_none());
    // Kept beside the state saved before, it says the same there.
    let mut restored = Engine::restore(&saved, "chat.example").unwrap();
    assert_eq!(waiting(&restored), [removed, kept]);
    restored.queue_again(&done).unwrap();
    assert_eq!(waiting(&restored), [kept]);
}

#[test]
fn what_another_engine_left_to_send_is_taken_over_once_and_kept() {
    let mut e = engine();
    let mut left = Queued::text("left");
    left.tried = true;
    // Its file was uploaded before the other ended.
    let Some(pb::content::Kind::Text(text)) = &mut left.content.kind else {
        panic!("no text");
    };
    text.attachments.push(pb::Attachment {
        blob: vec![1; 16],
        name: "a.txt".into(),
        ..Default::default()
    });
    let content = left.content.clone();
    let id = left.send_id;
    let since = pb::QueuedSince {
        channel: 1,
        text: Some(left.saved()),
        done: false,
    }
    .encode_to_vec();
    assert!(e.take_over(&since, T0).unwrap());
    assert!(e.take_over(&since, T0).unwrap());
    let waiting: Vec<[u8; 16]> = e.queued().iter().map(|u| u.send_id).collect();
    assert_eq!(waiting, [id]);
    assert!(matches!(e.outbox.queue(1).front(),
            Some(Outgoing::Text(t)) if t.content == content));
    // The app keeps it as this engine's from now on.
    let kept = e.take_queued();
    assert_eq!(kept.len(), 1);
    let kept = pb::QueuedSince::decode(kept[0].as_slice()).unwrap();
    assert!(!kept.done && kept.text.unwrap().tried);
    let done = no_longer_queued(1, &[7; 16]).encode_to_vec();
    assert!(!e.take_over(&done, T0).unwrap());
    assert!(e.take_over(b"\xff", T0).is_err());
}

#[test]
fn the_log_says_after_a_restart_which_messages_moderators_deleted() {
    let mut r = crate::names::names_keys::Read::owned();
    let (channel, by) = (r.channel, r.owner_key());
    assert_eq!(r.e.deleted_by_log(), []);
    let gone = pb::DeleteMessage {
        channel,
        message_id: 7u64.to_be_bytes().to_vec(),
    };
    r.write(&by, Change::DeleteMessage(gone), None);
    let kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
    assert_eq!(kept.deleted_by_log(), [(channel, 7)]);
}

#[test]
fn a_text_taken_over_that_had_arrived_before_is_said_to_be_stored() {
    let mut r = crate::names::names_keys::Read::owned();
    let (channel, now) = (r.channel, r.e.now_ms());
    let mut left = Queued::text("left");
    left.tried = true;
    let reference = r.e.reference_of(&left);
    let since = pb::QueuedSince {
        channel,
        text: Some(left.saved()),
        done: false,
    };
    // The other engine sent it, and this one was given it.
    r.e.channels_mut()
        .entry(channel)
        .or_default()
        .seen_mut()
        .insert(5);
    assert!(r.e.take_over(&since.encode_to_vec(), now).unwrap());
    assert!(r.send_queued(r.log().head_sequence).is_some());
    r.accept(5, now / 1_000);
    let events = r.e.take().1;
    assert!(events.iter().any(|e| matches!(e,
            Event::Stored { channel: c, reference: r } if (*c, *r) == (channel, reference))));
    assert!(!events.iter().any(|e| matches!(e, Event::Message(_))));
    assert!(r.e.queued().is_empty());
}

#[test]
fn a_message_sent_again_while_its_first_try_is_still_queued_goes_once() {
    let mut e = engine();
    e.outbox
        .queue_mut(1)
        .push_back(Outgoing::Text(Queued::text("once")));
    let first = e.queued().remove(0);
    let content = pb::Content {
        kind: Some(pb::content::Kind::Text(first.text.clone())),
    };
    let again = e.send_again(1, content, None, first.send_id, T0);
    assert_eq!(again, first.reference);
    assert_eq!(e.queued().len(), 1);
    assert!(e.take().1.is_empty());
}

#[test]
fn a_queued_reaction_stays_one_across_a_restore_and_an_older_saved_text_keeps_its_files() {
    let reaction = pb::Content {
        kind: Some(pb::content::Kind::Reaction(pb::Reaction {
            target: 4,
            emoji: "👍".into(),
            ..Default::default()
        })),
    };
    let mut e = engine();
    let in_thread = ThreadRef {
        id: 3,
        hash: [2; 32],
    };
    let queued = Queued::placed(reaction.clone(), Some(in_thread));
    e.outbox
        .queue_mut(1)
        .push_back(Outgoing::Text(queued.clone()));
    let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
    match restored.outbox.queue(1).front() {
        Some(Outgoing::Text(t)) => {
            assert_eq!(t.content, reaction);
            assert_eq!(t.send_id, queued.send_id);
            assert_eq!(t.thread(), Some(in_thread));
        }
        _ => panic!("the reaction wasn't kept"),
    }
}

#[test]
fn a_side_its_server_says_won_is_given_way_to_only_where_a_failover_wins_against_this_log() {
    let mut e = engine();
    let me = &SigningKey::from_seed(&e.keys().identity.to_seed());
    let at = 1_700_000_000;
    let found = sign_entry(
        me,
        0,
        None,
        at,
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(e.keys().document.clone()),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    let channel = |at, name: &str| {
        sign_entry(
            me,
            1,
            Some(entry_hash(&found)),
            at,
            Change::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Text.into(),
                name: name.into(),
                ..Default::default()
            }),
        )
    };
    // Two entries a member signed at one sequence: no failover
    // explains the split, so the entry this log accepted stays.
    let (accepted, other) = (channel(at + 1, "accepted"), channel(at + 2, "other"));
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    state.log = vec![found.clone(), accepted.clone()];
    state.space = 3;
    e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    e.take();
    let superseded = |entries: Vec<Signed>| {
        pb::ServerFrame {
            frame: Some(Frame::Event(pb::Event {
                event: Some(pb::event::Event::Superseded(pb::Superseded {
                    domain: "elsewhere.example".into(),
                    space: 7,
                    entries,
                    messages_after: 0,
                    refused: None,
                })),
            })),
            space: 3,
        }
        .encode_to_vec()
    };
    e.receive(&superseded(vec![other.clone()]), T0).unwrap();
    // A side starting past this log's head waits for the log to
    // reach it.
    let past = sign_entry(
        me,
        5,
        Some([1; 32]),
        at + 3,
        Change::CreateChannel(Default::default()),
    );
    e.receive(&superseded(vec![past]), T0).unwrap();
    assert!(
        !e.take()
            .1
            .iter()
            .any(|ev| matches!(ev, Event::Superseded { .. }))
    );
    assert_eq!((e.server_name(), e.space()), ("chat.example", 3));
    assert_eq!(e.log(), vec![found, accepted]);
    assert!(e.lost_branch().is_empty());
}

fn given_back(events: Vec<Event>) -> Vec<String> {
    let unsent = events.into_iter().filter_map(|event| match event {
        Event::Failed { unsent, .. } => unsent.map(|u| u.text.body),
        _ => None,
    });
    unsent.collect()
}

#[test]
fn a_split_won_by_a_failover_rebuilds_the_log_and_sends_again_only_texts_it_dropped() {
    let mut e = engine();
    let me = &e.keys().identity;
    let at = 1_700_000_000;
    let found = sign_entry(
        me,
        0,
        None,
        at,
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(e.keys().document.clone()),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    let (at_fork, _) = Community::found(&found).unwrap();
    let channel = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "chat".into(),
        ..Default::default()
    });
    let lost = sign_entry(me, 1, Some(entry_hash(&found)), at + 1, channel);
    let report = moose_core::community::sign_reachability(
        me,
        &at_fork,
        &moose_core::address::Host::parse("chat.example").unwrap(),
        at - moose_core::community::FAILOVER_AFTER_SECONDS,
        at + 1,
    );
    let moved = sign_entry(
        me,
        1,
        Some(entry_hash(&found)),
        at + 1,
        Change::HubMove(pb::HubMove {
            space: 7,
            to_domain: "b.example".into(),
            reason: pb::MoveReason::Failover as i32,
            base_sequence: 0,
            reachability: vec![report],
        }),
    );
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    state.log = vec![found.clone(), lost.clone()];
    state.space = 3;
    e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    // Texts the losing copy took, before and after the failover's
    // replica last copied its messages (id 7).
    for (id, body) in [(6, "copied"), (8, "dropped"), (9, "")] {
        e.sent_mut().push_back(SentText {
            hub: "chat.example".into(),
            space: 3,
            since: 0,
            id,
            channel: 1,
            text: Queued::text(body),
            taken_at: 0,
            earlier: Vec::new(),
            unread: false,
        });
    }
    e.take();

    // The side names the hub its server gives; the app follows the
    // one the rebuilt log names.
    let event = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event {
            event: Some(pb::event::Event::Superseded(pb::Superseded {
                domain: "elsewhere.example".into(),
                space: 9,
                entries: vec![moved.clone()],
                messages_after: 7,
                refused: None,
            })),
        })),
        space: 3,
    };
    e.receive(&event.encode_to_vec(), T0).unwrap();
    assert!(e.take().1.contains(&Event::Superseded {
        domain: "b.example".into(),
        space: 7
    }));
    assert_eq!((e.server_name(), e.space()), ("b.example", 7));
    assert_eq!(e.log(), vec![found, moved]);
    assert_eq!(e.lost_branch().to_vec(), vec![lost]);
    // The channel went with the log, so the person gets the text back.
    e.set_signed_in(true);
    e.set_member(true);
    e.set_fetching_entries(false);
    e.settling_starts();
    // Nothing can be looked up there, so both.
    assert_eq!(given_back(e.take().1), ["copied", "dropped"]);
    assert!(e.sent().is_empty());
}

#[test]
fn a_failover_the_old_hub_refused_is_undone_only_by_the_failovers_own_server() {
    let base = engine();
    let me = &base.keys().identity;
    let at = 1_700_000_000;
    let found = sign_entry(
        me,
        0,
        None,
        at,
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(base.keys().document.clone()),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    let (at_fork, _) = Community::found(&found).unwrap();
    let failover = |signed_at: u64| {
        let report = moose_core::community::sign_reachability(
            me,
            &at_fork,
            &moose_core::address::Host::parse("a.example").unwrap(),
            at - moose_core::community::FAILOVER_AFTER_SECONDS,
            signed_at,
        );
        sign_entry(
            me,
            1,
            Some(entry_hash(&found)),
            signed_at,
            Change::HubMove(pb::HubMove {
                space: 7,
                to_domain: "b.example".into(),
                reason: pb::MoveReason::Failover as i32,
                base_sequence: 0,
                reachability: vec![report],
            }),
        )
    };
    let moved = failover(at + 1);
    // The conversation moved on from b.example to d.example's space 9.
    let moved_on = sign_entry(
        me,
        2,
        Some(entry_hash(&moved)),
        at + 2,
        Change::HubMove(pb::HubMove {
            space: 9,
            to_domain: "d.example".into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: 1,
            reachability: vec![],
        }),
    );
    // This log follows `log`'s hub, `hub` as `space`.
    let following = |log: &[Signed], hub: &str, space: u64| {
        let mut state = pb::ClientState::decode(base.snapshot().as_slice()).unwrap();
        state.log = log.to_vec();
        state.space = space;
        let mut e = Engine::restore(&state.encode_to_vec(), hub).unwrap();
        e.sent_mut().push_back(SentText {
            hub: hub.into(),
            space,
            since: log.len() as u64 - 1,
            id: 8,
            channel: 1,
            text: Queued::text("written at b"),
            taken_at: 0,
            earlier: Vec::new(),
            unread: false,
        });
        e.take();
        e
    };
    let told = |refused: &Signed, space: u64| {
        pb::ServerFrame {
            frame: Some(Frame::Event(pb::Event {
                event: Some(pb::event::Event::Superseded(pb::Superseded {
                    domain: "a.example".into(),
                    space: 3,
                    entries: vec![],
                    messages_after: 7,
                    refused: Some(refused.clone()),
                })),
            })),
            space,
        }
        .encode_to_vec()
    };
    let unchanged = |e: &mut Engine, log: &[Signed], hub: &str, space: u64| {
        assert!(
            !e.take()
                .1
                .iter()
                .any(|ev| matches!(ev, Event::Superseded { .. }))
        );
        assert_eq!((e.server_name(), e.space()), (hub, space));
        assert_eq!(e.log(), log);
    };

    // The hub the conversation moved on to can't undo the failover
    // before it, nor can b.example undo another failover to it, one
    // this log doesn't hold.
    let log = [found.clone(), moved.clone(), moved_on];
    let mut e = following(&log, "d.example", 9);
    e.receive(&told(&moved, 9), T0).unwrap();
    unchanged(&mut e, &log, "d.example", 9);
    let log = [found.clone(), moved.clone()];
    let mut e = following(&log, "b.example", 7);
    e.receive(&told(&failover(at + 2), 7), T0).unwrap();
    unchanged(&mut e, &log, "b.example", 7);

    // b.example undoes its own: the log goes back to the split, the app
    // follows the hub the failover left, and sends again what it wrote
    // at b. What it heard deleted there doesn't count at the hub, whose
    // own messages have the same numbers.
    let ch = e.channels_mut().entry(1).or_default();
    ch.set_heard(Some(9_000), 8_000);
    let ch = e.channels_mut().entry(2).or_default();
    ch.set_heard(Some(5), 3);
    e.receive(&told(&moved, 7), T0).unwrap();
    let heard = [1, 2].map(|c| {
        (
            e.channels()[&c].heard_deletions(),
            e.channels()[&c].deletions_from(),
        )
    });
    assert_eq!(heard, [(Some(0), 0); 2]);
    assert!(e.take().1.contains(&Event::Superseded {
        domain: "a.example".into(),
        space: 3
    }));
    assert_eq!((e.server_name(), e.space()), ("a.example", 3));
    assert_eq!(e.log(), vec![found.clone()]);
    assert!(e.lost_branch().is_empty());
    // The channel went with the log, so the person gets the text back.
    e.set_signed_in(true);
    e.set_member(true);
    e.set_fetching_entries(false);
    e.settling_starts();
    assert_eq!(given_back(e.take().1), ["written at b"]);
}

#[test]
fn the_lost_side_a_hub_offers_is_carried_from_where_the_log_carried_it_to() {
    let e = engine();
    let me = &SigningKey::from_seed(&e.keys().identity.to_seed());
    let at = T0 / 1000;
    let found = sign_entry(
        me,
        0,
        None,
        at,
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(e.keys().document.clone()),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    let (at_fork, _) = Community::found(&found).unwrap();
    let channel = |sequence, previous: &Signed, name: &str| {
        sign_entry(
            me,
            sequence,
            Some(entry_hash(previous)),
            at,
            Change::CreateChannel(pb::CreateChannel {
                kind: pb::ChannelKind::Text.into(),
                name: name.into(),
                ..Default::default()
            }),
        )
    };
    let first = channel(1, &found, "first");
    let second = channel(2, &first, "second");
    let report = moose_core::community::sign_reachability(
        me,
        &at_fork,
        &moose_core::address::Host::parse("chat.example").unwrap(),
        at - moose_core::community::FAILOVER_AFTER_SECONDS,
        at,
    );
    let moved = sign_entry(
        me,
        1,
        Some(entry_hash(&found)),
        at,
        Change::HubMove(pb::HubMove {
            space: 7,
            to_domain: "b.example".into(),
            reason: pb::MoveReason::Failover as i32,
            base_sequence: 0,
            reachability: vec![report],
        }),
    );
    let carried = sign_entry(
        me,
        2,
        Some(entry_hash(&moved)),
        at,
        Change::LostBranch(pb::LostBranch {
            entries: vec![first.clone()],
        }),
    );
    let offered = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event {
            event: Some(pb::event::Event::LostBranch(pb::LostBranch {
                entries: vec![first.clone(), second.clone()],
            })),
        })),
        space: 7,
    }
    .encode_to_vec();
    let saved = e.snapshot();
    let submitted = |log: Vec<Signed>| {
        let mut state = pb::ClientState::decode(saved.as_slice()).unwrap();
        state.log = log;
        state.space = 7;
        let mut e = Engine::restore(&state.encode_to_vec(), "b.example").unwrap();
        e.take();
        e.receive(&offered, T0).unwrap();
        e.take()
            .0
            .iter()
            .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
            .find_map(|f| match f.request {
                Some(Request::SubmitEntry(s)) => decode_entry(&s.entry.unwrap())?.change,
                _ => None,
            })
    };
    // Nothing carried yet: all of it, at once.
    assert_eq!(
        submitted(vec![found.clone(), moved.clone()]),
        Some(Change::LostBranch(pb::LostBranch {
            entries: vec![first, second.clone()]
        }))
    );
    // Another device carried the first entry: the rest.
    assert_eq!(
        submitted(vec![found, moved, carried]),
        Some(Change::LostBranch(pb::LostBranch {
            entries: vec![second]
        }))
    );
}

#[test]
fn a_failover_goes_to_the_replica_read_once_the_hub_was_out_of_reach_for_15_minutes() {
    let mut e = engine();
    let found = sign_entry(
        &e.keys().identity,
        0,
        None,
        T0 / 1000,
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(e.keys().document.clone()),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    state.log = vec![found];
    state.space = 3;
    e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    e.set_member(true);
    let now = T0 + 1000;
    let since = now - moose_core::community::FAILOVER_AFTER_SECONDS * 1000;
    // Not while reaching the hub.
    assert!(!e.fail_over(since, now));
    e.read_at("home.example", 9).unwrap();
    e.take();
    // Nor before it signed in there.
    assert!(!e.fail_over(since, now));
    e.set_signed_in(true);
    assert!(!e.fail_over(since + 1000, now));
    assert!(e.fail_over(since, now));
    // Other members' reports are gathered at the replica's server
    // first: one for another conversation is left out.
    let (frames, _) = e.take();
    let gather = frames
        .iter()
        .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
        .find(|f| matches!(f.request, Some(Request::GatherReports(_))))
        .expect("reports are gathered first");
    assert_eq!(gather.space, 9);
    let elsewhere = {
        let other = sign_entry(
            &e.keys().identity,
            0,
            None,
            T0 / 1000 + 1,
            Change::Found(pb::Found {
                everyone: None,
                name: "Another".into(),
                owner_document: Some(e.keys().document.clone()),
                kind: pb::SpaceKind::Group.into(),
                names_key_id: Default::default(),
                sealed_name: Default::default(),
            }),
        );
        moose_core::community::sign_reachability(
            &e.keys().identity,
            &Community::found(&other).unwrap().0,
            &moose_core::address::Host::parse("chat.example").unwrap(),
            since / 1000,
            now / 1000,
        )
    };
    e.receive(
        &pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: gather.request_id,
                result: Some(Reply::GatheredReports(pb::GatheredReports {
                    reports: vec![elsewhere],
                })),
            })),
            space: 9,
        }
        .encode_to_vec(),
        now,
    )
    .unwrap();
    copy_ends(&mut e, None, now);
    let (frames, _) = e.take();
    let mut asked = 0;
    let submitted = frames
        .iter()
        .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
        .find_map(|f| match f.request {
            Some(Request::SubmitEntry(s)) => {
                asked = f.request_id;
                Some((f.space, s.entry.unwrap()))
            }
            _ => None,
        })
        .expect("the failover is sent to the replica");
    assert_eq!(submitted.0, 9);
    match decode_entry(&submitted.1).and_then(|d| d.change) {
        Some(Change::HubMove(m)) => assert_eq!(m.reachability.len(), 1),
        other => panic!("not a move: {other:?}"),
    }
    let mut c = e.community().cloned().unwrap();
    c.apply(&submitted.1).unwrap();
    assert_eq!(
        c.hub,
        Some(moose_core::community::Hub {
            domain: moose_core::address::Host::parse("home.example").unwrap(),
            space: 9,
        })
    );
    // The replica's server lost the hub a little later than this device.
    let refusal = pb::Error {
        code: ErrorCode::NotPermitted as i32,
        ..Default::default()
    };
    answer_at_9(&mut e, asked, Reply::Error(refusal), now);
    let gathers = |e: &mut Engine, at: u64| {
        e.tick(at);
        let frames = e.take().0.into_iter();
        let asked = frames.map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap().request);
        asked
            .filter(|r| matches!(r, Some(Request::GatherReports(_))))
            .count()
    };
    assert_eq!(gathers(&mut e, now + 59_000), 0);
    assert_eq!(gathers(&mut e, now + 60_000), 1);
}

/// Answers, as space 9, where the copy's log ends: at entry `at` of
/// this one, else at its last.
pub(crate) fn copy_ends(e: &mut Engine, at: Option<usize>, now: u64) {
    let (frames, _) = e.take();
    let asked = frames
        .iter()
        .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
        .find(|f| matches!(f.request, Some(Request::GetHead(_))))
        .expect("it asks where the copy ends");
    let at = at.unwrap_or(e.log().len() - 1);
    let head = pb::Head {
        root_hash: e.community().unwrap().root_hash.to_vec(),
        sequence: at as u64,
        hash: entry_hash(&e.log()[at]).to_vec(),
        ..Default::default()
    };
    answer_at_9(e, asked.request_id, Reply::Head(head), now);
}

pub(crate) fn answer_at_9(e: &mut Engine, request_id: u64, reply: Reply, now: u64) {
    let frame = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id,
            result: Some(reply),
        })),
        space: 9,
    };
    e.receive(&frame.encode_to_vec(), now).unwrap();
}

#[test]
fn a_failover_keeps_the_gathered_reports_it_can_carry_past_one_out_of_date() {
    let mut e = engine();
    let (bob_engine, carol_engine) = (engine(), engine());
    let (bob, carol) = (bob_engine.keys(), carol_engine.keys());
    let t = T0 / 1000;
    let mut log = vec![sign_entry(
        &e.keys().identity,
        0,
        None,
        t,
        Change::Found(pb::Found {
            everyone: None,
            name: "Chat".into(),
            owner_document: Some(e.keys().document.clone()),
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            kind: pb::SpaceKind::Group.into(),
        }),
    )];
    for keys in [&bob, &carol] {
        let code = keys.identity.public().as_bytes().to_vec();
        for (by, change) in [
            (
                &e.keys().identity,
                Change::CreateInvite(pb::CreateInvite {
                    code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                    ..Default::default()
                }),
            ),
            (
                &keys.identity,
                Change::Join(pb::Join {
                    invite_code: code.clone(),
                    identity_document: Some(keys.document.clone()),
                    ..Default::default()
                }),
            ),
        ] {
            let previous = entry_hash(log.last().unwrap());
            log.push(sign_entry(by, log.len() as u64, Some(previous), t, change));
        }
    }
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    state.log = log;
    state.space = 3;
    e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    e.set_member(true);
    let now = T0 + 10_000;
    let since = now - moose_core::community::FAILOVER_AFTER_SECONDS * 1000;
    e.read_at("home.example", 9).unwrap();
    e.take();
    e.set_signed_in(true);
    assert!(e.fail_over(since, now));
    let (frames, _) = e.take();
    let gather = frames
        .iter()
        .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
        .find(|f| matches!(f.request, Some(Request::GatherReports(_))))
        .expect("reports are gathered first");
    let c = e.community().cloned().unwrap();
    let hub = moose_core::address::Host::parse("chat.example").unwrap();
    let report = |keys: &Keys, at: u64| {
        moose_core::community::sign_reachability(
            &keys.identity,
            &c,
            &hub,
            at - moose_core::community::FAILOVER_AFTER_SECONDS,
            at,
        )
    };
    // Bob's report is fresh; Carol's, from over an hour ago, is one the
    // move refuses.
    let gathered = vec![report(carol, now / 1000 - 3601), report(bob, now / 1000)];
    e.receive(
        &pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: gather.request_id,
                result: Some(Reply::GatheredReports(pb::GatheredReports {
                    reports: gathered,
                })),
            })),
            space: 9,
        }
        .encode_to_vec(),
        now,
    )
    .unwrap();
    copy_ends(&mut e, None, now);
    let (frames, _) = e.take();
    let entry = frames
        .iter()
        .filter_map(|f| pb::ClientFrame::decode(f.as_slice()).ok())
        .find_map(|f| match f.request {
            Some(Request::SubmitEntry(s)) => s.entry,
            _ => None,
        })
        .expect("the failover is sent to the replica");
    let Some(Change::HubMove(m)) = decode_entry(&entry).and_then(|d| d.change) else {
        panic!("not a move");
    };
    let reporters: std::collections::BTreeSet<_> = m
        .reachability
        .iter()
        .map(|r| {
            moose_core::community::verify_reachability(&c, r)
                .unwrap()
                .member
        })
        .collect();
    // The core counts which members reported, in any order.
    assert_eq!(
        reporters,
        [e.keys().identity.public(), bob.identity.public()].into()
    );
    c.clone().apply(&entry).unwrap();
}

fn head_requests(engine: &mut Engine, n: usize) {
    for _ in 0..n {
        engine.request(Pending::Head, Request::GetHead(pb::GetHead::default()));
    }
}

pub(crate) const T0: u64 = 1_800_000_000_000;

#[test]
fn once_a_server_is_hiding_changes_queued_texts_fail_but_one_being_sent_is_left() {
    let mut e = engine();
    for (channel, texts) in [(1, ["sending", "queued"]), (2, ["first", "second"])] {
        e.outbox.queue_mut(channel).extend([
            Outgoing::Text(Queued::text(texts[0])),
            Outgoing::Control(pb::Content::default()),
            Outgoing::Text(Queued::text(texts[1])),
        ]);
    }
    // Channel 1's front text is with the server.
    e.request(
        Pending::Send {
            channel: 1,
            slot: 1,
            send_id: Vec::new(),
            hash: [0; 32],
            paid: Vec::new(),
            repeat: false,
            emptied: false,
            names_key: None,
        },
        Request::GetHead(pb::GetHead::default()),
    );
    e.stop_sending();
    let mut failed = BTreeMap::new();
    for ev in e.take().1 {
        if let Event::Failed {
            channel: Some(c), ..
        } = ev
        {
            *failed.entry(c).or_insert(0) += 1;
        }
    }
    assert_eq!(failed, BTreeMap::from([(1, 1), (2, 2)]));
    assert!(matches!(
        e.outbox.queue(1).iter().collect::<Vec<_>>()[..],
        [Outgoing::Text(t)] if t.body() == "sending"
    ));
    assert!(e.outbox.queue(2).is_empty());
}

#[test]
fn an_edit_with_the_server_as_its_message_goes_says_nothing_should_it_go_again() {
    let edit = |target, body: &str| {
        Outgoing::Text(Queued::new(pb::Content {
            kind: Some(pb::content::Kind::Edit(pb::Edit {
                target,
                target_ref: vec![target as u8; 16],
                body: body.into(),
                ..Default::default()
            })),
        }))
    };
    let mut e = engine();
    e.outbox.queue_mut(1).extend([
        edit(4, "with the server"),
        edit(4, "queued"),
        edit(5, "of another"),
    ]);
    if let Some(Outgoing::Text(t)) = e.outbox.queue_mut(1).front_mut() {
        t.tried = true;
    }
    e.request(
        Pending::Send {
            channel: 1,
            slot: 1,
            send_id: Vec::new(),
            hash: [0; 32],
            paid: Vec::new(),
            repeat: false,
            emptied: false,
            names_key: None,
        },
        Request::GetHead(pb::GetHead::default()),
    );
    e.pump();
    // One the server has, to go again should a split drop it.
    let Outgoing::Text(text) = edit(4, "had") else {
        panic!("an edit is a text");
    };
    e.sent_mut().push_back(SentText {
        hub: "chat.example".into(),
        space: 0,
        since: 0,
        id: 9,
        channel: 1,
        text,
        taken_at: 0,
        earlier: Vec::new(),
        unread: false,
    });
    // Another device's deletion; the server may keep the first edit.
    assert!(e.forget_sent(1, &[4; 16]));
    let left = |e: &Engine| -> Vec<String> {
        let queued = e.outbox.queue(1).iter();
        queued
            .map(|o| match o {
                Outgoing::Text(t) => t.said().to_owned(),
                _ => panic!("no text"),
            })
            .collect()
    };
    assert_eq!(left(&e), ["", "of another"]);
    assert!(e.sent().is_empty());
    let restored = Engine::restore(&e.snapshot(), "chat.example").unwrap();
    assert_eq!(left(&restored), ["", "of another"]);
    // Nor does the same request go again, words and all, as the server
    // was only busy.
    let request_id = *e
        .inflight_requests()
        .keys()
        .next()
        .expect("the send is in flight");
    let busy = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id,
            result: Some(Reply::Error(pb::Error {
                code: ErrorCode::RateLimited as i32,
                ..Default::default()
            })),
        })),
        ..Default::default()
    };
    e.receive(&busy.encode_to_vec(), T0).unwrap();
    assert!(!e.outbox.with_server(&e.out, 1));
}

#[test]
fn a_deletion_that_is_refused_gives_back_the_edit_it_kept_from_going() {
    let mut e = engine();
    let mut deletion = Queued::new(pb::Content::default());
    deletion.deletes = vec![(4, [4; 16])];
    let edit = pb::Edit {
        target: 4,
        target_ref: vec![4; 16],
        body: "words".into(),
        ..Default::default()
    };
    deletion.edit = Some(Box::new(edit.clone()));
    let deletion = Queued::restored(deletion.saved(), deletion.send_id);
    e.give_up_text(1, &deletion, "Not now.");
    let refused =
        |event: &Event| matches!(event, Event::EditRefused { edit: e, .. } if e.edit == edit);
    assert!(e.take().1.iter().any(refused));
}

#[test]
fn a_refused_control_message_is_dropped_and_the_texts_behind_it_still_go() {
    let mut e = engine();
    e.outbox.queue_mut(1).extend([
        Outgoing::Control(pb::Content::default()),
        Outgoing::Text(Queued::text("text")),
    ]);
    e.request(
        Pending::Send {
            channel: 1,
            slot: 1,
            send_id: Vec::new(),
            hash: [0; 32],
            paid: Vec::new(),
            repeat: false,
            emptied: false,
            names_key: None,
        },
        Request::GetHead(pb::GetHead::default()),
    );
    e.pump();
    let request_id = *e
        .inflight_requests()
        .keys()
        .next()
        .expect("the send is in flight");
    let refusal = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id,
            result: Some(Reply::Error(pb::Error {
                code: ErrorCode::NotPermitted.into(),
                message: "refused".into(),
                ..Default::default()
            })),
        })),
        space: 0,
    };
    e.receive(&refusal.encode_to_vec(), T0).unwrap();
    let left: Vec<&str> = e
        .outbox
        .queue(1)
        .iter()
        .map(|o| match o {
            Outgoing::Text(t) => t.body(),
            Outgoing::Control(_) | Outgoing::NamesKey => "control",
            Outgoing::Pins(_) => "pins",
        })
        .collect();
    assert_eq!(left, ["text"]);
}

#[test]
fn a_message_queued_while_reading_a_replica_leaves_the_channel_free() {
    let mut e = engine();
    e.set_assignment(Assignment::new(GroupMode::PerChannel));
    let head = Head {
        sequence: 0,
        hash: [0; 32],
    };
    let group = e.device().create_group(7, 0, head).unwrap();
    let slot = e.slots_mut().entry(7).or_default();
    *slot.group_mut() = Some(group);
    *slot.busy_mut() = true;
    e.outbox
        .queue_mut(7)
        .push_back(Outgoing::Control(pb::Content::default()));
    e.set_reading(Some(("hub.example".into(), 5)));
    e.send_next(7).unwrap();
    assert!(!e.slots()[&7].busy());
}

#[test]
fn requests_stay_within_the_servers_allowance() {
    // The server allows each connection 20 requests a second, in
    // bursts of 60 (gateway.rs); every request must still go out.
    let mut e = engine();
    head_requests(&mut e, 200);
    let mut sent = Vec::new();
    let mut now = T0;
    loop {
        e.tick(now);
        sent.extend(e.take().0.iter().map(|_| now));
        match e.next_wakeup() {
            Some(at) => now = at.max(now + 1),
            None => break,
        }
    }
    assert_eq!(sent.len(), 200);
    let (mut tokens, mut last) = (60.0_f64, T0);
    for t in sent {
        tokens = (tokens + (t - last) as f64 / 1000.0 * 20.0).min(60.0);
        last = t;
        assert!(tokens >= 1.0, "refused at {} ms", t - T0);
        tokens -= 1.0;
    }
}

#[test]
fn a_clock_set_back_a_month_holds_up_no_request_and_no_wait() {
    const MONTH_MS: u64 = 30 * 86_400_000;
    let mut e = engine();
    e.tick(T0 + MONTH_MS);
    head_requests(&mut e, 200);
    // Set right: the waits go on from there.
    let mut now = T0;
    let mut sent = 0;
    while sent < 200 {
        e.tick(now);
        sent += e.take().0.len();
        let Some(at) = e.next_wakeup() else { break };
        assert!(at < T0 + 60_000, "waits {} ms", at - T0);
        now = at.max(now + 1);
    }
    assert_eq!(sent, 200);
    assert_eq!(e.now(), now / 1000, "what it signs is dated by the clock");
}

#[test]
fn a_space_whose_opening_is_refused_as_too_fast_is_opened_a_second_later() {
    let mut e = engine();
    e.set_space(9);
    e.open_space(T0);
    let (frames, _) = e.take();
    let first = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
    let refusal = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id: first.request_id,
            result: Some(Reply::Error(pb::Error {
                code: ErrorCode::RateLimited.into(),
                message: "Slow down.".into(),
                ..Default::default()
            })),
        })),
        space: 9,
    };
    e.receive(&refusal.encode_to_vec(), T0 + 10).unwrap();
    let (_, events) = e.take();
    assert!(events.is_empty());
    e.tick(T0 + 1_010);
    let (frames, _) = e.take();
    assert_eq!(frames.len(), 1);
    let again = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
    assert_eq!(again.request, Some(Request::OpenSpace(pb::OpenSpace {})));
}

/// Asks for one read and two things only the hub takes, and says what went
/// out, those through the home unwrapped, and which upload was refused.
fn asked_for_hub_things(e: &mut Engine) -> (Vec<Request>, Vec<Event>) {
    e.request(Pending::Head, Request::GetHead(pb::GetHead::default()));
    let upload = Pending::Upload {
        handle: 7,
        sealed: None,
    };
    let create = pb::CreateUpload::default();
    e.request(upload, Request::CreateUpload(create));
    e.request(Pending::SetWake, Request::SetWake(pb::SetWake::default()));
    e.pump();
    let (frames, events) = e.take();
    (frames.iter().map(|f| unwrapped(f)).collect(), events)
}

fn unwrapped(frame: &[u8]) -> Request {
    let frame = pb::ClientFrame::decode(frame).unwrap();
    match frame.request.unwrap() {
        Request::ToHub(to_hub) if to_hub.request.is_some() => {
            let body = to_hub.request.unwrap().body;
            let asked = pb::HubRequest::decode(body.as_slice()).unwrap();
            asked.frame.unwrap().request.unwrap()
        }
        request => request,
    }
}

#[test]
fn what_only_the_hub_takes_is_not_asked_of_a_replica_but_goes_through_the_home() {
    let mut e = engine();
    let found = sign_entry(
        &e.keys().identity,
        0,
        None,
        T0 / 1000,
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(e.keys().document.clone()),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    state.log = vec![found];
    state.space = 3;
    e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    e.tick(T0);
    e.take();
    let head = Request::GetHead(pb::GetHead::default());
    let all = vec![
        head.clone(),
        Request::CreateUpload(pb::CreateUpload::default()),
        Request::SetWake(pb::SetWake::default()),
    ];
    let refused = Event::UploadRefused {
        handle: 7,
        message: READING.into(),
    };
    let at_hub = (all.clone(), Vec::new());

    assert_eq!(asked_for_hub_things(&mut e), at_hub);
    e.read_at("home.example", 9).unwrap();
    e.take();
    assert_eq!(asked_for_hub_things(&mut e), (vec![head], vec![refused]));
    assert!(e.back_to_hub());
    e.take();
    assert_eq!(asked_for_hub_things(&mut e), at_hub);
    e.relay_through("home.example", 9).unwrap();
    e.take();
    assert_eq!(asked_for_hub_things(&mut e), at_hub);
    assert!(e.back_to_hub());
    e.take();
    assert_eq!(asked_for_hub_things(&mut e), at_hub);
}

/// The frames that went out, each with its space and whether it goes through
/// the home, and what was told.
fn went_out(e: &mut Engine) -> (Vec<(u64, bool, Request)>, Vec<Event>) {
    let (frames, events) = e.take();
    let sent = frames.iter().map(|bytes| {
        let frame = pb::ClientFrame::decode(bytes.as_slice()).unwrap();
        let through = matches!(frame.request, Some(Request::ToHub(_)));
        (frame.space, through, unwrapped(bytes))
    });
    (sent.collect(), events)
}

/// A read asked, an upload asked and a change of wakes asked, none taken yet.
fn ask_three(e: &mut Engine, handle: u64) {
    e.request(Pending::Head, Request::GetHead(pb::GetHead::default()));
    let upload = Pending::Upload {
        handle,
        sealed: None,
    };
    let create = pb::CreateUpload::default();
    e.request(upload, Request::CreateUpload(create));
    e.request(Pending::SetWake, Request::SetWake(pb::SetWake::default()));
    e.pump();
}

#[test]
fn a_copy_read_relayed_to_and_left_sends_and_tells_in_this_order() {
    let mut e = engine();
    let found = sign_entry(
        &e.keys().identity,
        0,
        None,
        T0 / 1000,
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(e.keys().document.clone()),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
    state.log = vec![found];
    state.space = 3;
    e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
    e.tick(T0);
    e.take();

    let dropped = |handle| Event::UploadRefused {
        handle,
        message: "The connection dropped before the upload began. Try again.".into(),
    };
    let read_only = |handle| Event::UploadRefused {
        handle,
        message: READING.into(),
    };
    let open = Request::OpenSpace(pb::OpenSpace {});
    let head = Request::GetHead(pb::GetHead::default());
    let create = Request::CreateUpload(pb::CreateUpload::default());
    let wake = Request::SetWake(pb::SetWake::default());
    let all = |space, through| {
        [&head, &create, &wake]
            .map(|request| (space, through, request.clone()))
            .to_vec()
    };
    let nothing = |events: Vec<Event>| (Vec::new(), events);
    let opens = |space, through| (vec![(space, through, open.clone())], Vec::new());

    // Reading the copy: what wasn't taken is gone, and only reads go.
    ask_three(&mut e, 1);
    e.read_at("home.example", 9).unwrap();
    assert_eq!(went_out(&mut e), nothing(vec![dropped(1)]));
    e.open_space(T0 + 1_000);
    assert_eq!(went_out(&mut e), opens(9, false));
    ask_three(&mut e, 5);
    let reads = (vec![(9, false, head.clone())], vec![read_only(5)]);
    assert_eq!(went_out(&mut e), reads);

    // Back at the hub.
    ask_three(&mut e, 2);
    assert!(e.back_to_hub());
    assert_eq!(went_out(&mut e), nothing(vec![read_only(2)]));
    e.open_space(T0 + 2_000);
    assert_eq!(went_out(&mut e), opens(3, false));
    ask_three(&mut e, 6);
    assert_eq!(went_out(&mut e), (all(3, false), Vec::new()));

    // Through the home.
    ask_three(&mut e, 3);
    e.relay_through("home.example", 9).unwrap();
    let told = vec![dropped(6), dropped(3)];
    assert_eq!(went_out(&mut e), nothing(told));
    e.open_space(T0 + 3_000);
    assert_eq!(went_out(&mut e), opens(9, true));
    ask_three(&mut e, 7);
    assert_eq!(went_out(&mut e), (all(9, true), Vec::new()));

    // Back at the hub again, and once there no further.
    ask_three(&mut e, 4);
    assert!(e.back_to_hub());
    let told = vec![dropped(7), dropped(4)];
    assert_eq!(went_out(&mut e), nothing(told));
    e.open_space(T0 + 4_000);
    assert_eq!(went_out(&mut e), opens(3, false));
    ask_three(&mut e, 8);
    assert_eq!(went_out(&mut e), (all(3, false), Vec::new()));
    assert!(!e.back_to_hub());
    assert_eq!(went_out(&mut e), nothing(Vec::new()));
}

/// A server that takes a request dated within 5 minutes of `real`, and
/// says the time is `says`: what it was asked, and after how many tries.
fn relayed_at(e: &mut Engine, real: u64, clock: u64, steady: u64, says: u64) -> (u64, usize) {
    // The app asks before anything tells the engine of its clock.
    e.set_time(clock);
    head_requests(e, 1);
    e.pump();
    for tries in 1.. {
        let (frames, _) = e.take();
        let [frame] = &frames[..] else {
            return (0, tries - 1);
        };
        let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
        let Some(Request::ToHub(asked)) = frame.request else {
            panic!("not through the home")
        };
        let asked = pb::HubRequest::decode(asked.request.unwrap().body.as_slice()).unwrap();
        let taken = asked.time.abs_diff(real / 1_000) <= 300;
        let result = if taken {
            Reply::Head(pb::Head::default())
        } else {
            Reply::Error(pb::Error {
                code: ErrorCode::Clock.into(),
                ..Default::default()
            })
        };
        let answer = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: frame.request_id,
                result: Some(result),
            })),
            space: 9,
        };
        e.steady(clock, steady);
        e.hear_server_clock(says / 1_000, clock / 1_000);
        let _ = e.receive(&answer.encode_to_vec(), clock);
        if taken {
            return (asked.time, tries);
        }
    }
    unreachable!()
}

fn relayed() -> Engine {
    let mut e = engine();
    e.set_space(9);
    e.set_reading(Some(("hub.example".into(), 5)));
    e.set_relaying_state(true);
    e.steady(T0, 7_000);
    e.tick(T0);
    e
}

const HOUR_MS: u64 = 3_600_000;

#[test]
fn requests_through_the_home_go_on_when_the_clock_is_set() {
    // The two servers' own clocks are minutes apart.
    for ahead in [0, 240_000] {
        let mut e = relayed();
        let mut now = 0;
        let mut at = |e: &mut Engine, clock: u64| {
            now += 60_000;
            let real = T0 + ahead + now;
            relayed_at(e, real, clock + now, 7_000 + now, real)
        };
        assert_eq!(at(&mut e, T0), (T0 / 1_000 + 60, 1));
        let back = T0 - 30 * HOUR_MS;
        assert_eq!(at(&mut e, back), (T0 / 1_000 + 120, 2), "found once");
        assert_eq!(at(&mut e, back), (T0 / 1_000 + 180, 1), "and kept");
        assert_eq!(at(&mut e, T0 - 20 * HOUR_MS).0, T0 / 1_000 + 240);
        assert_eq!(at(&mut e, T0 + 30 * HOUR_MS).0, T0 / 1_000 + 300);
        // Right again, it is what counts.
        assert_ne!(at(&mut e, T0).0, 0);
        assert_eq!(at(&mut e, T0), (T0 / 1_000 + 420, 1));
        assert_eq!(at(&mut e, T0 + 30 * HOUR_MS), (T0 / 1_000 + 480, 2));
    }
}

#[test]
fn a_server_that_lies_about_the_time_gets_no_request_dated_so() {
    let mut e = relayed();
    let day = 24 * HOUR_MS;
    let real = T0 + 60_000;
    assert_eq!(relayed_at(&mut e, real, real, 67_000, real + day).1, 1);
    // It refuses what is dated right, and gives up nothing for it.
    for _ in 0..3 {
        let (at, tries) = relayed_at(&mut e, real + day, real, 67_000, real + day);
        assert_eq!((at, tries), (0, 1));
    }
    assert_eq!(relayed_at(&mut e, real, real, 67_000, real + day).1, 1);
    // Nor where the clock was set: two dates are all there are.
    let back = real - 30 * HOUR_MS;
    for _ in 0..3 {
        let (at, tries) = relayed_at(&mut e, real + day, back, 67_000, real + day);
        assert!(at == 0 && tries <= 2, "{at} after {tries}");
    }
}

/// One asleep for long has the right time, though the clock nobody sets
/// stood still.
#[test]
fn after_a_long_sleep_this_devices_clock_counts() {
    let mut e = relayed();
    assert_eq!(relayed_at(&mut e, T0, T0, 7_000, T0).1, 1);
    let woken = T0 + 9 * HOUR_MS;
    assert_eq!(relayed_at(&mut e, woken, woken, 8_000, woken).1, 1);
    // With its own clock wrong as well there is no right date to be had:
    // it is said, and nothing goes round in circles.
    let mut e = relayed();
    assert_eq!(relayed_at(&mut e, T0, T0, 7_000, T0).1, 1);
    let wrong = woken - 30 * HOUR_MS;
    for steady in [8_000, 9_000, 10_000] {
        let (at, tries) = relayed_at(&mut e, woken, wrong, steady, woken);
        assert!(at == 0 && tries <= 2, "{at} after {tries}");
    }
    assert_eq!(relayed_at(&mut e, woken, woken, 11_000, woken).1, 1);
}

#[test]
fn a_relay_the_home_refuses_as_too_fast_ends_and_is_not_asked_again() {
    let mut e = engine();
    e.set_space(9);
    e.set_reading(Some(("hub.example".into(), 5)));
    e.set_relaying_state(true);
    e.open_space(T0);
    let (frames, _) = e.take();
    let first = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
    let refusal = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id: first.request_id,
            result: Some(Reply::Error(pb::Error {
                code: ErrorCode::RateLimited.into(),
                ..Default::default()
            })),
        })),
        space: 9,
    };
    e.receive(&refusal.encode_to_vec(), T0 + 10).unwrap();
    let (_, events) = e.take();
    assert!(matches!(events[..], [Event::RelayEnded { .. }]));
    e.tick(T0 + 1_010);
    assert!(e.take().0.is_empty());
}

#[test]
fn a_request_refused_as_too_fast_goes_again_a_second_later() {
    let mut e = engine();
    e.tick(T0);
    head_requests(&mut e, 1);
    e.tick(T0);
    let (frames, _) = e.take();
    let first = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
    let refusal = pb::ServerFrame {
        frame: Some(Frame::Response(pb::Response {
            request_id: first.request_id,
            result: Some(Reply::Error(pb::Error {
                code: ErrorCode::RateLimited.into(),
                message: "Slow down.".into(),
                reference: String::new(),
                ..Default::default()
            })),
        })),
        space: 0,
    };
    e.receive(&refusal.encode_to_vec(), T0 + 10).unwrap();
    let (frames, events) = e.take();
    assert!(frames.is_empty() && events.is_empty());
    assert_eq!(e.next_wakeup(), Some(T0 + 1_010));
    e.tick(T0 + 1_010);
    let (frames, _) = e.take();
    assert_eq!(frames.len(), 1);
    let again = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
    assert_ne!(again.request_id, first.request_id);
    assert_eq!(again.request, first.request);
}

#[test]
fn group_names_refused_are_asked_again_after_a_doubling_pause_and_told_on_the_third() {
    let mut e = engine();
    e.set_signed_in(true);
    e.start_group_names(7);
    // Answers the one request sent with a refusal; returns the events.
    let refuse = |e: &mut Engine, at: u64| -> Vec<Event> {
        let (frames, _) = e.take();
        assert_eq!(frames.len(), 1);
        let asked = pb::ClientFrame::decode(frames[0].as_slice()).unwrap();
        assert!(
            matches!(
                asked.request,
                Some(Request::GetGroups(pb::GetGroups { at: 7 }))
            ),
            "asked {:?}",
            asked.request
        );
        let refusal = pb::ServerFrame {
            frame: Some(Frame::Response(pb::Response {
                request_id: asked.request_id,
                result: Some(Reply::Error(pb::Error {
                    code: ErrorCode::NotFound.into(),
                    message: "Not there yet.".into(),
                    reference: String::new(),
                    ..Default::default()
                })),
            })),
            space: 0,
        };
        e.receive(&refusal.encode_to_vec(), at).unwrap();
        let (frames, events) = e.take();
        assert!(frames.is_empty());
        events
    };
    e.ask_names();
    e.tick(T0);
    assert!(refuse(&mut e, T0).is_empty());
    assert_eq!(e.next_wakeup(), Some(T0 + 2_000));
    e.tick(T0 + 1_999);
    assert!(e.take().0.is_empty(), "not asked before the pause ends");
    e.tick(T0 + 2_000);
    assert!(refuse(&mut e, T0 + 2_000).is_empty());
    assert_eq!(e.next_wakeup(), Some(T0 + 6_000));
    e.tick(T0 + 6_000);
    let told = refuse(&mut e, T0 + 6_000);
    assert!(
        matches!(&told[..], [Event::Failed { channel: None, message, .. }] if message.contains("Not there yet.")),
        "{told:?}"
    );
    assert_eq!(e.next_wakeup(), Some(T0 + 14_000));
}

#[test]
fn a_call_ticket_for_a_server_no_member_calls_home_is_not_presented() {
    // A conversation whose other member, Ann, has her home at
    // near.example.
    let ann = SigningKey::generate();
    let ann_device = SigningKey::generate();
    let document = sign_document(
        &ann,
        &DocumentContent {
            recovery: RecoveryKey::generate().public(),
            address: Address::parse("ann@near.example").unwrap(),
            display_name: "Ann".into(),
            devices: vec![issue_device_certificate(
                &ann,
                ann_device.public(),
                "Laptop",
                1,
            )],
            revoked: vec![],
            version: 1,
        },
    );
    let found = sign_entry(
        &ann,
        0,
        None,
        1,
        Change::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Chat".into(),
            owner_document: Some(document),
            kind: pb::SpaceKind::Group.into(),
        }),
    );
    let (mut conversation, founded) = Community::found(&found).unwrap();
    // Ann names keep.example to keep copies of it.
    conversation
        .apply(&sign_entry(
            &ann,
            1,
            Some(founded.hash),
            2,
            Change::ReplicaSet(pb::ReplicaSet {
                add: vec!["keep.example".into()],
                remove: vec![],
                homes: pb::ReplicaHomes::On.into(),
            }),
        ))
        .unwrap();
    let mut e = engine();
    e.set_community(Some(conversation));
    let mut issue = |via: &str| {
        e.seed_call(2);
        e.answered(
            Pending::Call(call::PendingCall::Token { channel: 2 }),
            Reply::CallTicket(pb::CallTicketIssued {
                ticket: Some(Signed::default()),
                via: via.into(),
            }),
        )
        .unwrap();
        std::mem::take(e.events_mut())
    };
    let sent = issue("evil.example");
    assert!(
        matches!(&sent[..], [Event::CallLeft { channel: 2, .. }]),
        "{sent:?}"
    );
    let sent = issue("near.example");
    assert!(
        matches!(&sent[..], [Event::CallTicket { channel: 2, via, .. }] if via == "near.example"),
        "{sent:?}"
    );
    let sent = issue("keep.example");
    assert!(
        matches!(&sent[..], [Event::CallTicket { channel: 2, via, .. }] if via == "keep.example"),
        "{sent:?}"
    );
}

#[test]
fn a_text_that_cannot_be_opened_yet_is_not_given_up() {
    let mut e = engine();
    let me = SigningKey::from_seed(&e.keys().identity.to_seed());
    let found = Change::Found(pb::Found {
        name: "Chat".into(),
        owner_document: Some(e.keys().document.clone()),
        kind: pb::SpaceKind::Group.into(),
        ..Default::default()
    });
    let found = sign_entry(&me, 0, None, 1, found);
    let (mut community, founded) = Community::found(&found).unwrap();
    let create = Change::CreateChannel(pb::CreateChannel {
        kind: pb::ChannelKind::Text.into(),
        name: "general".into(),
        ..Default::default()
    });
    let create = sign_entry(&me, 1, Some(founded.hash), 2, create);
    community.apply(&create).unwrap();
    let channel = *community.channels.keys().next().unwrap();
    e.set_community(Some(community));
    let head = Head {
        sequence: 0,
        hash: [0; 32],
    };
    // The channel came from another group: it is at epoch 5, and the
    // group that carries it at 50.
    let mut group = e.device().create_shared_group(channel, 50, head).unwrap();
    let offered = HeldKey {
        epoch: 3,
        key: [1; 32],
        vouched_by: vec![SigningKey::generate().public()],
        unchecked: false,
    };
    group.carry(channel, 5, 50, vec![offered]);
    *e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
    let text = |id: u64, epoch: u64| {
        let envelope = pb::Envelope {
            group_id: channel.to_be_bytes().to_vec(),
            epoch,
            nonce: vec![0; 24],
            ciphertext: vec![0; 64],
            key_mark: vec![1; 32],
        };
        pb::StoredMessage {
            id,
            channel,
            epoch,
            envelope: envelope.encode_to_vec(),
            ..Default::default()
        }
    };
    let early = |e: &Engine| e.channels()[&channel].early().len();

    // The group gets there with the commits that follow.
    e.arrived(text(1, 6), true);
    assert_eq!(early(&e), 1);
    // Those fetched last were on their way when it came.
    *e.slots_mut().get_mut(&channel).unwrap().again_mut() = true;
    e.arrived(text(2, 6), false);
    assert_eq!(early(&e), 2);
    *e.slots_mut().get_mut(&channel).unwrap().again_mut() = false;
    // The group is this device's own, which no server has ordered: the
    // text was sealed in the one before it.
    *e.slots_mut().get_mut(&channel).unwrap().unordered_mut() = true;
    e.arrived(text(3, 5), true);
    assert_eq!(early(&e), 3);
    *e.slots_mut().get_mut(&channel).unwrap().unordered_mut() = false;
    // The key a member offered for it is a wrong one.
    e.arrived(text(4, 3), true);
    assert!(e.groups.channel(channel).groups().missing_remembers(4));
    assert!(e.events().is_empty(), "{:?}", e.events());

    // Nothing to come opens these: the group has been there, and no
    // look at it is due.
    e.arrived(text(5, 6), false);
    e.arrived(text(6, 5), true);
    assert_eq!(e.events().len(), 2, "{:?}", e.events());
}

/// The questions for deletions `e` has waiting: after which message,
/// and how many pages it read past one it couldn't open.
fn deletions_asked(e: &mut Engine) -> Vec<(u64, u8)> {
    let asked = e.out.requests.take_queued_requests();
    asked
        .into_iter()
        .filter_map(|(_, pending, _)| match pending {
            Pending::Deletions { after, stuck, .. } => Some((after, stuck)),
            _ => None,
        })
        .collect()
}

/// A full page of deletions after `after`, none of which opens.
fn deletions_after(after: u64) -> Vec<pb::StoredMessage> {
    let deletion = |n| pb::StoredMessage {
        id: after + n,
        deletion: true,
        ..Default::default()
    };
    (1..=u64::from(DELETIONS_PAGE)).map(deletion).collect()
}

#[test]
fn a_device_updated_from_an_older_version_asks_for_every_deletion_whatever_it_opens_first() {
    let mut e = engine();
    e.set_deletions_missed(true);
    e.load_thread(1, 9_000, 0);
    assert_eq!(deletions_asked(&mut e), [(0, 0)]);
    e.ask_deletions(1);
    assert_eq!(deletions_asked(&mut e), [(0, 0)]);
}

#[test]
fn deletions_already_heard_are_asked_for_again_from_a_message_that_came_back() {
    let mut e = engine();
    let ch = e.channels_mut().entry(1).or_default();
    ch.set_heard(Some(9_000), 8_000);
    // Not connected: they are asked for as the channel is next read.
    e.hear_deletions_again(1, 5_000);
    assert_eq!(deletions_asked(&mut e), []);
    let ch = e.channels_mut().entry(1).or_default();
    assert_eq!(
        (ch.heard_deletions(), ch.deletions_from()),
        (Some(5_000), 5_000)
    );
    ch.set_ready(true);
    e.hear_deletions_again(1, 6_000);
    assert_eq!(deletions_asked(&mut e), [(5_000 - DELETIONS_OVERLAP, 0)]);
    // A channel that never heard of any asks from there too.
    e.hear_deletions_again(2, 70);
    assert_eq!(e.channels()[&2].heard_deletions(), Some(70));
}

#[test]
fn deletions_asked_for_before_older_ones_are_heard_again_do_not_stand_for_those() {
    let mut r = crate::names::names_keys::Read::owned();
    let channel = r.channel;
    let head = Head {
        sequence: 0,
        hash: [0; 32],
    };
    let group = r.e.device().create_shared_group(channel, 1, head).unwrap();
    *r.e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
    let e = &mut r.e;
    let ch = e.channels_mut().entry(channel).or_default();
    ch.set_heard(Some(9_000), 8_000);
    ch.set_ready(true);
    e.ask_deletions(channel);
    e.hear_deletions_again(channel, 5_000);
    let asked = [9_000, 5_000].map(|heard| (heard - DELETIONS_OVERLAP, 0));
    assert_eq!(deletions_asked(e), asked);
    // The first is answered, with one that opened before.
    let one = |id| pb::StoredMessage {
        id,
        deletion: true,
        ..Default::default()
    };
    let ch = e.channels_mut().entry(channel).or_default();
    ch.seen_mut().extend([6_000, 9_500]);
    e.deletions(channel, vec![one(9_500)], asked[0].0, 0, None);
    let heard = |e: &Engine| {
        let ch = &e.channels()[&channel];
        (ch.heard_deletions(), ch.deletions_caught_up())
    };
    assert_eq!(heard(e), (Some(5_000), false));
    // The connection drops before the second is: it is asked for again.
    e.disconnected();
    e.clear_queued_requests();
    e.ask_deletions(channel);
    assert_eq!(deletions_asked(e), asked[1..]);
    e.deletions(channel, vec![one(6_000), one(9_500)], asked[1].0, 0, None);
    assert_eq!(heard(e), (Some(9_500), true));
}

#[test]
fn a_server_that_gives_the_same_deletions_again_is_not_asked_without_end() {
    let mut e = engine();
    for from in [None, Some(50)] {
        e.channels_mut()
            .entry(1)
            .or_default()
            .set_deletions_from(9_000);
        e.deletions(1, deletions_after(100), 100, 0, from);
        assert_eq!(deletions_asked(&mut e), [(200, 1)]);
        e.deletions(1, deletions_after(100), 200, 1, from);
        assert_eq!(deletions_asked(&mut e), []);
    }
}

#[test]
fn deletions_nobody_can_open_are_given_up_after_ten_more_pages() {
    let mut e = engine();
    let (mut after, mut stuck) = (0, 0);
    for page in 1..=11 {
        assert_eq!(
            e.channels_mut().entry(1).or_default().heard_deletions(),
            None
        );
        e.deletions(1, deletions_after(after), after, stuck, None);
        let asked = deletions_asked(&mut e);
        assert_eq!(asked.len(), 1, "after page {page}");
        (after, stuck) = asked[0];
    }
    assert_eq!(e.channels()[&1].heard_deletions(), Some(1_100));
}

/// Each request goes within one `pump`: what was queued, then what is due by
/// then. A read steps back behind the rest, but for one request in four, and
/// a request posted sealed takes an id and leaves no frame.
#[test]
fn what_is_due_at_once_goes_out_in_one_order() {
    use crate::names::names_keys::{Read, channel};

    let mut r = Read::owned();
    r.e.set_time((500_000 * moose_core::tokens::PERIOD_SECONDS + 1_800) * 1_000);
    r.e.set_sealed_sending(true);
    r.e.set_idle(true, r.e.now_ms());
    r.e.statuses_ready(true, false);
    r.e.seem_undecided();
    // Draws the moment of the hour's token fetch.
    r.e.sealing_tick();
    r.e.set_time(r.e.now_ms() + 301_000);
    r.e.clear_queued_requests();
    r.e.take();

    r.e.outbox.upload(crate::outbox::sealed::Upload {
        handle: 1,
        channel: r.channel,
        size: 10,
        read_hash: vec![1; 32],
        set: Vec::new(),
        list: false,
        // Goes signed in, without waiting for tokens.
        refusals: 2,
    });
    r.e.ask_pins(r.channel, 1, 1);
    r.e.ask_pins(r.channel, 2, 1);
    r.e.request(Pending::Head, Request::GetHead(pb::GetHead::default()));
    let secret = pb::RemoveUpload {
        attach_secret: vec![1],
        ..Default::default()
    };
    r.e.request(Pending::RemoveUpload, Request::RemoveUpload(secret));
    r.e.changes_mut().push_back(channel("second").into());
    r.e.submit_next();
    r.e.pump();

    let posted: Vec<u64> = r.e.take_sealed().into_iter().map(|(id, _)| id).collect();
    assert_eq!(posted, [2]);
    let sent: Vec<_> = (r.requests().into_iter())
        .map(|(id, request)| {
            let kind = match request {
                Request::GetHead(_) => "head",
                Request::GetHistory(_) => "history",
                Request::SubmitEntry(_) => "submit",
                Request::SetIdle(_) => "idle",
                Request::GetStatuses(_) => "statuses",
                Request::GetSendTokens(_) => "tokens",
                Request::CreateUpload(_) => "upload",
                other => panic!("{other:?}"),
            };
            (id, kind)
        })
        .collect();
    let expected = [
        (1, "head"),
        (3, "submit"),
        (4, "history"),
        (5, "idle"),
        (6, "statuses"),
        (7, "tokens"),
        (8, "history"),
        (9, "upload"),
    ];
    assert_eq!(sent, expected);
}

#[test]
fn a_channels_group_follows_the_mode_and_waits_for_the_names_of_the_groups() {
    use crate::names::names_keys::{Read, channel};

    let mut r = Read::owned();
    let by = r.owner_key();
    let first = r.channel;
    r.write(&by, channel("second"), None);
    let second = r.log().head_sequence;
    let mut voice = channel("voice");
    if let Change::CreateChannel(c) = &mut voice {
        c.kind = pb::ChannelKind::Voice.into();
    }
    r.write(&by, voice, None);
    let voice = r.log().head_sequence;

    // Each channel has its own group, named by it.
    assert_eq!(r.e.slot_of(second), Some(second));
    assert_eq!(r.e.slot_of(voice), Some(voice));
    assert_eq!(r.e.slot_channels(second), [second]);
    assert_eq!(r.e.lead(second), second);
    assert_eq!(r.e.slot_newest(second), second);
    assert_eq!(r.e.text_channel_ids(), [first, second]);
    assert!(r.e.may_send(first) && r.e.may_send(second));
    assert!(!r.e.may_send(999));

    // Channels with the same readers share one.
    r.e.switch_mode(true).unwrap();
    let slot = r.e.slot_of(first).expect("a group");
    assert_eq!(r.e.slot_of(second), Some(slot));
    assert_eq!(r.e.slot_of(voice), None);
    assert_eq!(r.e.slot_channels(slot), [first, second]);
    assert_eq!(r.e.lead(slot), first);
    assert_eq!(r.e.slot_newest(slot), second);
    assert_eq!((r.e.slot_channels(999), r.e.lead(999)), (Vec::new(), 999));
    assert_eq!(r.e.text_channel_ids(), [first, second]);
    assert!(r.e.may_send(first) && r.e.may_send(second));

    // While the groups' names are asked for, no channel is known to be in
    // one; who reads and sends is as before.
    let newest = r.e.assignment().group(slot).expect("a group").newest;
    r.e.start_group_names(r.log().head_sequence);
    assert_eq!(r.e.slot_of(first), None);
    assert_eq!(r.e.slot_channels(slot), Vec::<Id>::new());
    assert_eq!(r.e.lead(slot), slot);
    assert_eq!(r.e.slot_newest(slot), newest);
    assert_eq!(r.e.text_channel_ids(), [first, second]);
    assert!(r.e.may_send(first) && r.e.may_send(second));
}

#[test]
fn who_may_send_follows_the_time_and_the_log() {
    use crate::names::names_keys::Read;

    let mut r = Read::joined();
    let by = r.owner_key();
    let channel = r.channel;
    let me = r.e.identity().to_vec();
    assert!(r.e.may_send(channel));

    let until = r.e.now() + 100;
    let timeout = pb::Timeout {
        member: me.clone(),
        until,
        ..Default::default()
    };
    r.write(&by, Change::Timeout(timeout), None);
    assert!(r.e.can_read(channel) && !r.e.may_send(channel));
    r.e.set_time((until + 1) * 1000);
    assert!(r.e.may_send(channel));

    let head = r.log().head_sequence;
    let kick = pb::Kick {
        member: me,
        ..Default::default()
    };
    r.write(&by, Change::Kick(kick), None);
    assert!(!r.e.can_read(channel) && !r.e.may_send(channel));
    assert_eq!(r.e.text_channel_ids(), Vec::<Id>::new());
    let mine = r.e.device_key();
    assert!(r.e.readers_with_me(channel).is_none());
    let now = r.e.current_readers(channel).expect("the channel stands");
    let then = r.e.readers_at(channel, head).expect("it stood");
    assert!(!now.devices.contains_key(&mine) && then.devices.contains_key(&mine));
    assert_eq!(now.head.sequence, head + 1);
    assert_eq!(then.head.sequence, head);
}

#[test]
fn a_set_is_opened_listed_and_dropped() {
    let (mut e, _) = member();
    let asks = |e: &mut Engine| asked(&e.take().0);
    let answer = |e: &mut Engine, id: u64, reply: Reply| {
        e.receive(&answered(id, reply), T0 + 1).unwrap();
        e.take().1
    };

    let handle = e.open_set(3, 5, 7);
    let open = pb::OpenSet {
        channel: 3,
        thread: 5,
        adds_to: 7,
    };
    let sent = asks(&mut e);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, Request::OpenSet(open));
    let opened = pb::SetOpened {
        set: vec![9; 16],
        room: u32::MAX,
    };
    assert_eq!(
        answer(&mut e, sent[0].0, Reply::SetOpened(opened)),
        [Event::SetOpened {
            handle,
            set: vec![9; 16],
            room: MAX_RELEASE_FILES,
        }]
    );

    e.load_sets(3);
    let sent = asks(&mut e);
    assert_eq!(sent[0].1, Request::GetSets(pb::GetSets { channel: 3 }));
    let one = pb::UnfinishedSet {
        set: vec![9; 16],
        thread: 5,
        ..Default::default()
    };
    let many = pb::Sets {
        sets: vec![one.clone(); 10],
    };
    assert_eq!(
        answer(&mut e, sent[0].0, Reply::Sets(many)),
        [Event::SetsRead {
            channel: 3,
            sets: vec![one; 3],
        }]
    );

    e.drop_set(vec![9; 16]);
    let sent = asks(&mut e);
    let dropped = pb::DropSet { set: vec![9; 16] };
    assert_eq!(sent[0].1, Request::DropSet(dropped));
    assert_eq!(answer(&mut e, sent[0].0, Reply::Ok(pb::Empty {})), []);

    let second = e.open_set(3, 5, 0);
    assert_ne!(second, handle);
    let sent = asks(&mut e);
    let refusal = pb::Error {
        code: ErrorCode::RateLimited.into(),
        message: "Finish or delete one of your unfinished releases first.".into(),
        ..Default::default()
    };
    assert_eq!(
        answer(&mut e, sent[0].0, Reply::Error(refusal)),
        [Event::SetRefused {
            handle: second,
            why: "Finish or delete one of your unfinished releases first.".into(),
        }]
    );
}

#[test]
fn a_set_asked_for_as_the_connection_goes_is_refused_not_forgotten() {
    let (mut e, _) = member();
    let sent = e.open_set(3, 5, 0);
    assert_eq!(asked(&e.take().0).len(), 1);
    // And one still waiting its turn.
    e.out.requests.set_tokens(0.0);
    let queued = e.open_set(3, 6, 0);
    e.disconnected();
    let refused: Vec<u64> = (e.take().1.into_iter())
        .filter_map(|event| match event {
            Event::SetRefused { handle, .. } => Some(handle),
            _ => None,
        })
        .collect();
    assert_eq!(refused, [sent, queued]);
}
