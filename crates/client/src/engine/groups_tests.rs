//! What the engine and the groups do together, each step with all that is
//! asked of the server and told to the app, in order.

use moose_core::community::{Id, first_device, invite_code_hash};
use moose_core::identity::{DocumentContent, RecoveryKey, issue_device_certificate, sign_document};
use moose_core::keys::{PublicKey, SigningKey};
use moose_e2ee::encryption::{Group, HeldKey};
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::set_overwrite::{Subject, Target};

use crate::groups::place::OutAt;
use crate::groups::place::tests::{asked_by_a_reader, four, hand_out, package_of};
use crate::names::names_keys::{Read, channel};
use crate::signing::first_certificate;
use crate::*;

/// What was asked of the server and then told to the app since the last call.
fn said(r: &mut Read) -> Vec<String> {
    r.e.pump();
    let (frames, events) = r.e.take();
    let asked = frames.iter().filter_map(|f| {
        let frame = pb::ClientFrame::decode(f.as_slice()).unwrap();
        frame.request.map(short)
    });
    asked.chain(events.iter().map(told)).collect()
}

fn told(event: &Event) -> String {
    match event {
        Event::Message(m) => format!("Message {} {} {}", m.channel, m.id, m.text),
        other => format!("{other:?}"),
    }
}

fn short(request: Request) -> String {
    match request {
        Request::GetCommits(g) => format!("GetCommits {} from {}", g.channel, g.from_epoch),
        Request::SubmitCommit(c) => {
            format!(
                "SubmitCommit {} at {} under {}",
                c.channel, c.epoch, c.head_sequence
            )
        }
        Request::ClaimCommit(c) => {
            format!(
                "ClaimCommit {} under {} restart {}",
                c.group, c.head_sequence, c.restart_at
            )
        }
        Request::ClaimKeyPackage(_) => "ClaimKeyPackage".into(),
        Request::AddAnew(a) => format!("AddAnew {}", a.group),
        Request::GetHistory(h) => {
            let what = match (h.pins, h.deletions, h.ids.is_empty()) {
                (true, ..) => "pins".to_owned(),
                (_, true, _) => "deletions".to_owned(),
                (_, _, false) => format!("{:?}", h.ids),
                _ => "newest".to_owned(),
            };
            format!("GetHistory {} {what}", h.channel)
        }
        Request::GetSegments(s) => format!("GetSegments {} {}", s.channel, s.group),
        Request::SendMessage(m) => format!("SendMessage {} control {}", m.channel, m.control),
        other => {
            let all = format!("{other:?}");
            all.split(['(', ' ']).next().unwrap_or_default().to_owned()
        }
    }
}

/// Lets `ms` pass, with nothing done about it.
fn pass(r: &mut Read, ms: u64) {
    r.e.set_time(r.e.now_ms() + ms);
}

/// The server's answer that the group of `slot` stands where it does here.
fn in_step(r: &mut Read, slot: Id) {
    let group = r.e.slots()[&slot].group().as_ref().unwrap();
    let page = pb::Commits {
        epoch: group.epoch(),
        start: group.start(),
        head_sequence: group.head().unwrap().sequence,
        ..Default::default()
    };
    r.answer(
        |p| matches!(p, Pending::Commits { slot: s, .. } if *s == slot),
        Reply::Commits(page),
    );
}

/// `n` more members, each with a device.
fn crowd(r: &mut Read, n: usize) {
    for _ in 0..n {
        let who = SigningKey::generate();
        admit_with_device(r, &who, first_device(&who).public());
    }
}

/// Lets `who` in, who lists `device` as theirs beside their first.
fn admit_with_device(r: &mut Read, who: &SigningKey, device: PublicKey) {
    let by = r.owner_key();
    let code = who.public().to_vec();
    let invite = pb::CreateInvite {
        code_hash: invite_code_hash(&code).to_vec(),
        ..Default::default()
    };
    r.write(&by, Change::CreateInvite(invite), None);
    let mut devices = vec![first_certificate(who)];
    if device != first_device(who).public() {
        devices.push(issue_device_certificate(who, device, "Phone", 1));
    }
    let document = sign_document(
        who,
        &DocumentContent {
            recovery: RecoveryKey::generate().public(),
            address: moose_core::address::Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices,
            revoked: vec![],
            version: 1,
        },
    );
    let join = pb::Join {
        invite_code: code,
        identity_document: Some(document),
        ..Default::default()
    };
    r.write(who, Change::Join(join), None);
}

/// Puts `r` and `them` into a new group at `slot` that carries `channels`,
/// and gives the side of the second of them.
fn grouped(r: &mut Read, slot: Id, channels: &[Id], them: &[Engine; 3]) -> Group {
    let readers = r.e.current_readers(channels[0]).unwrap();
    let device = r.e.device();
    let mut group = if r.e.shared() {
        let mut group = device.create_shared_group(slot, 0, readers.head).unwrap();
        for &channel in channels {
            group.carry(channel, 0, 0, vec![]);
        }
        group
    } else {
        device.create_group(slot, 0, readers.head).unwrap()
    };
    let packages = them
        .each_ref()
        .map(|o| (o.device().device_key(), o.device().key_package().unwrap()));
    let packages = BTreeMap::from(packages);
    let commit = device
        .reconcile(&mut group, &readers, &|d| packages.get(d).cloned(), true)
        .unwrap()
        .unwrap();
    group.merge_own_commit(device).unwrap();
    let hint = moose_e2ee::encryption::commit_head_hint(&commit.commit);
    let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
    let mut theirs = them[1]
        .device()
        .join_at(&welcome, &tree, hint, |_| Ok(readers.clone()))
        .unwrap();
    if r.e.shared() {
        for &channel in channels {
            theirs.carry(channel, 0, 0, vec![]);
        }
    }
    *r.e.slots_mut().entry(slot).or_default().group_mut() = Some(group);
    for &channel in channels {
        r.e.channels_mut()
            .entry(channel)
            .or_default()
            .set_ready(true);
    }
    theirs
}

/// A text from `other`, sealed for `channel` where `group` stands.
fn sealed(r: &Read, other: &Engine, group: &Group, channel: Id, id: u64) -> pb::StoredMessage {
    let text = pb::Text {
        body: "hello".into(),
        ..Default::default()
    };
    let content = pb::Content {
        kind: Some(pb::content::Kind::Text(text)),
    };
    let envelope = other
        .device()
        .seal_in(group, channel, content, None, r.e.now())
        .unwrap();
    pb::StoredMessage {
        id,
        channel,
        server_time: r.e.now(),
        epoch: group.channel_epoch(channel).unwrap(),
        envelope,
        ..Default::default()
    }
}

#[test]
fn of_two_changes_at_once_the_refused_one_is_dropped_and_the_other_followed() {
    let (mut r, them) = four();
    let slot = r.channel;
    let (mut theirs, _) = asked_by_a_reader(&mut r, &them);
    let who = SigningKey::generate();
    r.admit(&who);
    let head = r.e.current_readers(slot).unwrap().head.sequence;
    let me = r.e.device().device_key();
    *r.e.slots_mut().get_mut(&slot).unwrap().ranked_mut() = Some((head, vec![me]));
    said(&mut r);
    r.e.sync_slot(slot);
    assert_eq!(said(&mut r), ["GetCommits 1 from 1"]);
    in_step(&mut r, slot);
    assert_eq!(said(&mut r), ["ClaimCommit 1 under 9 restart 0"]);
    let lease = Reply::CommitLease(pb::CommitLease::default());
    r.answer(|p| matches!(p, Pending::Lease { .. }), lease);
    assert_eq!(said(&mut r), ["GetCommits 1 from 1"]);
    in_step(&mut r, slot);
    assert_eq!(said(&mut r), ["ClaimKeyPackage"]);
    hand_out(&mut r, &[&who]);
    assert_eq!(said(&mut r), ["SubmitCommit 1 at 1 under 9"]);

    // The other's change reaches the server first.
    let other = them[1].device();
    let readers = r.e.current_readers(slot).unwrap();
    let epoch = theirs.epoch();
    let new = first_device(&who).public();
    let package = |d: &PublicKey| (*d == new).then(|| package_of(&who));
    let commit = other
        .reconcile(&mut theirs, &readers, &package, false)
        .unwrap()
        .unwrap();
    let stale = Reply::Error(pb::Error {
        code: ErrorCode::StaleEpoch.into(),
        ..Default::default()
    });
    r.answer(|p| matches!(p, Pending::Commit { .. }), stale);
    assert_eq!(said(&mut r), ["GetCommits 1 from 1"]);
    let page = pb::Commits {
        epoch: epoch + 1,
        head_sequence: readers.head.sequence,
        commits: vec![pb::GroupCommit {
            epoch,
            commit: commit.commit,
            head_sequence: readers.head.sequence,
            has_welcome: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    r.answer(
        |p| matches!(p, Pending::Commits { .. }),
        Reply::Commits(page),
    );
    assert_eq!(
        said(&mut r),
        [
            "GetHistory 1 newest",
            "GetHistory 1 pins",
            "ChannelReady { channel: 1 }"
        ]
    );
    assert_eq!(
        r.e.slots()[&slot].group().as_ref().unwrap().epoch(),
        epoch + 1
    );
}

#[test]
fn a_text_of_the_epoch_before_is_read_after_the_group_moved_on() {
    let (mut r, them) = four();
    let slot = r.channel;
    let (mut theirs, _) = asked_by_a_reader(&mut r, &them);
    r.e.channels_mut().entry(slot).or_default().set_ready(true);
    let text = sealed(&r, &them[1], &theirs, slot, 7);
    r.admit(&SigningKey::generate());
    let readers = r.e.current_readers(slot).unwrap();
    let epoch = theirs.epoch();
    let commit = them[1]
        .device()
        .reconcile(&mut theirs, &readers, &|_| None, false)
        .unwrap()
        .unwrap();
    r.e.sync_slot(slot);
    said(&mut r);
    let page = pb::Commits {
        epoch: epoch + 1,
        head_sequence: readers.head.sequence,
        commits: vec![pb::GroupCommit {
            epoch,
            commit: commit.commit,
            head_sequence: readers.head.sequence,
            ..Default::default()
        }],
        ..Default::default()
    };
    r.answer(
        |p| matches!(p, Pending::Commits { .. }),
        Reply::Commits(page),
    );
    assert_eq!(said(&mut r), <[String; 0]>::default());
    assert_eq!(
        r.e.slots()[&slot].group().as_ref().unwrap().epoch(),
        epoch + 1
    );
    r.e.arrived(text, false);
    assert_eq!(said(&mut r), ["Message 1 7 hello"]);
}

#[test]
fn a_commit_not_looked_through_is_looked_at() {
    let (mut r, _) = four();
    let slot = r.channel;
    r.e.slots_mut().entry(slot).or_default();
    said(&mut r);
    let hash = [1; 32];
    *r.e.slots_mut().get_mut(&slot).unwrap().out_at_mut() = Some(OutAt { epoch: 3, hash });
    r.e.outside(slot);
    assert_eq!(said(&mut r), ["GetCommits 1 from 3"]);
}

#[test]
fn the_only_reader_starts_its_group_at_once() {
    let mut r = Read::owned();
    let slot = r.channel;
    said(&mut r);
    r.e.outside(slot);
    assert_eq!(said(&mut r), ["GetCommits 1 from 0"]);
}

#[test]
fn one_of_several_out_waits_its_turn_and_then_looks_before_it_starts() {
    let (mut r, _) = four();
    let slot = r.channel;
    said(&mut r);
    r.e.outside(slot);
    assert_eq!(said(&mut r), <[String; 0]>::default());
    assert!(r.e.slots()[&slot].turn_at().is_some());
    pass(&mut r, 70_000);
    r.e.outside(slot);
    assert_eq!(
        said(&mut r),
        [
            "GetCommits 1 from 0",
            "Place { channel: 1, place: Out }",
            "Awaits { channel: 1, what: Some(Others) }"
        ]
    );
}

#[test]
fn who_may_start_no_group_asks_to_be_added_anew() {
    let mut r = Read::joined();
    let (slot, by) = (r.channel, r.owner_key());
    let deny = pb::SetOverwrite {
        target: Some(Target::Channel(slot)),
        subject: Some(Subject::Role(moose_core::community::EVERYONE)),
        allow: 0,
        deny: Permissions::SEND_MESSAGES.0,
    };
    r.write(&by, Change::SetOverwrite(deny), None);
    let kept = HeldKey::confirmed(1, [1; 32]);
    r.e.channels_mut().entry(slot).or_default();
    *r.e.groups.keys_mut(slot).kept_keys_mut() = vec![kept];
    said(&mut r);
    r.e.outside(slot);
    assert_eq!(said(&mut r), <[String; 0]>::default());
    pass(&mut r, 11_000);
    r.e.outside(slot);
    assert_eq!(
        said(&mut r),
        ["AddAnew 1", "Place { channel: 1, place: Out }"]
    );
}

#[test]
fn one_out_of_a_large_group_asks_the_others_before_it_would_start_one() {
    let (mut r, them) = four();
    let slot = r.channel;
    crowd(&mut r, 70);
    said(&mut r);
    r.e.outside(slot);
    assert_eq!(said(&mut r), <[String; 0]>::default());
    pass(&mut r, 11_000);
    r.e.outside(slot);
    assert_eq!(
        said(&mut r),
        [
            "AddAnew 1",
            "Place { channel: 1, place: Out }",
            "Awaits { channel: 1, what: Some(Others) }"
        ]
    );
    // One that a change took out of a group so large is kept to read by.
    let readers = r.e.current_readers(slot).unwrap();
    let (theirs, _) = asked_by_a_reader(&mut r, &them);
    r.e.taken_out(slot, &theirs, &readers);
    *r.e.slots_mut().get_mut(&slot).unwrap().group_mut() = None;
    said(&mut r);
    pass(&mut r, 600_000);
    r.e.outside(slot);
    assert_eq!(
        said(&mut r),
        [
            "GetCommits 1 from 0",
            "Place { channel: 1, place: Waiting }"
        ]
    );
}

#[test]
fn a_group_of_a_small_channel_is_started_and_replaced_in_turn() {
    let (mut r, _) = four();
    let slot = r.channel;
    // Held back by the server for now.
    let later = r.e.now_ms() + 5_000;
    *r.e.slots_mut().entry(slot).or_default().not_before_mut() = Some((later, 0));
    said(&mut r);
    r.e.start_again(slot, 3).unwrap();
    assert_eq!(said(&mut r), <[String; 0]>::default());
    assert_eq!(r.e.slots()[&slot].turn_at(), Some(later));
    pass(&mut r, 5_000);
    r.e.start_again(slot, 3).unwrap();
    assert_eq!(
        said(&mut r),
        ["ClaimKeyPackage", "ClaimKeyPackage", "ClaimKeyPackage"]
    );
    // Nothing to send: it leaves others the first turns.
    let (mut r, them) = four();
    let slot = r.channel;
    let _ = asked_by_a_reader(&mut r, &them);
    said(&mut r);
    r.e.replace_in_turn(slot, 1).unwrap();
    assert_eq!(said(&mut r), <[String; 0]>::default());
    let turn = r.e.slots()[&slot].turn_at().unwrap();
    let wait = turn - r.e.now_ms();
    pass(&mut r, wait);
    r.e.replace_in_turn(slot, 1).unwrap();
    assert_eq!(
        said(&mut r),
        ["ClaimKeyPackage", "ClaimKeyPackage", "ClaimKeyPackage"]
    );
    // At once again: as many starts as this device may make are used up.
    r.e.replace_in_turn(slot, 2).unwrap();
    assert_eq!(said(&mut r), <[String; 0]>::default());
    let turn = r.e.slots()[&slot].turn_at().unwrap();
    let wait = turn - r.e.now_ms();
    pass(&mut r, wait);
    r.e.replace_in_turn(slot, 2).unwrap();
    assert_eq!(
        said(&mut r),
        ["ClaimKeyPackage", "ClaimKeyPackage", "ClaimKeyPackage"]
    );
}

#[test]
fn a_device_another_member_lists_replaces_no_group() {
    let (mut r, them) = four();
    let slot = r.channel;
    let _ = asked_by_a_reader(&mut r, &them);
    let me = r.e.device().device_key();
    let other = SigningKey::generate();
    admit_with_device(&mut r, &other, me);
    said(&mut r);
    r.e.replace_in_turn(slot, 1).unwrap();
    assert_eq!(said(&mut r), <[String; 0]>::default());
    // Out of it, it says who else lists the device once that has taken long.
    *r.e.slots_mut().get_mut(&slot).unwrap().group_mut() = None;
    pass(&mut r, 11_000);
    r.e.outside(slot);
    let by = other.public();
    let place = format!("Place {{ channel: 1, place: Contested {{ by: [{by:?}] }} }}");
    assert_eq!(said(&mut r), [place]);
}

#[test]
fn the_start_of_a_large_group_is_claimed_first() {
    for replacing in [false, true] {
        let (mut r, them) = four();
        let slot = r.channel;
        crowd(&mut r, 45);
        if replacing {
            let _ = asked_by_a_reader(&mut r, &them);
        } else {
            *r.e.slots_mut().entry(slot).or_default().busy_mut() = true;
        }
        said(&mut r);
        let looks = match replacing {
            true => "GetCommits 1 from 1",
            false => "GetCommits 1 from 0",
        };
        let go = |r: &mut Read| match replacing {
            true => r.e.replace_in_turn(slot, 3).unwrap(),
            false => r.e.start_again(slot, 3).unwrap(),
        };
        go(&mut r);
        assert_eq!(said(&mut r), ["ClaimCommit 1 under 97 restart 3"]);
        let lease = |other| {
            Reply::CommitLease(pb::CommitLease {
                other,
                ..Default::default()
            })
        };
        let claimed = |p: &Pending| matches!(p, Pending::RestartLease { .. });
        r.answer(claimed, lease(true));
        assert_eq!(said(&mut r), <[String; 0]>::default());
        // Later: another holds it.
        go(&mut r);
        assert_eq!(said(&mut r), <[String; 0]>::default());
        pass(&mut r, 120_000);
        go(&mut r);
        assert_eq!(said(&mut r), ["ClaimCommit 1 under 97 restart 3"]);
        r.answer(claimed, lease(false));
        assert_eq!(said(&mut r), [looks]);
        // Now: the claim is this device's.
        go(&mut r);
        assert_eq!(said(&mut r), ["ClaimKeyPackages"]);
    }
}

/// A channel more, and with `shared` one group for it and the first; `r` and
/// the second of `them` are in the groups, theirs by channel.
fn two_channels(shared: bool) -> (Read, [Engine; 3], [Id; 2], [Id; 2], Vec<Group>) {
    let (mut r, them) = four();
    let first = r.channel;
    let by = r.owner_key();
    r.write(&by, channel("second"), None);
    let second = r.log().head_sequence;
    if shared {
        r.e.switch_mode(true).unwrap();
    }
    let slots = [first, second].map(|c| r.e.slot_of(c).unwrap());
    let theirs = match shared {
        true => vec![grouped(&mut r, slots[0], &[first, second], &them)],
        false => [first, second]
            .map(|c| grouped(&mut r, c, &[c], &them))
            .into(),
    };
    (r, them, [first, second], slots, theirs)
}

#[test]
fn late_keyring_answers_due_at_once_are_queued_and_synced_one_by_one() {
    for shared in [false, true] {
        let (mut r, them, channels, slots, theirs) = two_channels(shared);
        let now = r.e.now_ms();
        for (n, channel) in channels.into_iter().enumerate() {
            let theirs = &theirs[if shared { 0 } else { n }];
            for message in [3, 4] {
                let (_, ask) = them[1].device().keyring_request_for(None, &[], &[]);
                let envelope = them[1]
                    .device()
                    .seal_in(theirs, channel, ask, None, r.e.now())
                    .unwrap();
                let group = r.e.slots()[&slots[n]].group().as_ref().unwrap();
                let opened = group.open(&envelope).unwrap();
                let ch = r.e.groups.keys_mut(channel);
                ch.groups_mut().late_answers_keep(message, &opened, 9);
                ch.groups_mut().late_answers_put_off(message, now + 1_000);
            }
        }
        said(&mut r);
        pass(&mut r, 3_600_000);
        r.e.missing_keys_tick();
        // A slot is synced once however many of its answers are queued.
        let asked: &[&str] = match shared {
            true => &["GetCommits 1 from 1"],
            false => &["GetCommits 1 from 1", "GetCommits 8 from 1"],
        };
        assert_eq!(said(&mut r), asked);
        // Synced again, as the second answer asked while the first was out.
        let mut due = slots.to_vec();
        due.dedup();
        let then: &[&str] = match shared {
            true => &["GetCommits 1 from 1", "SendMessage 1 control true"],
            false => &[
                "GetCommits 1 from 1",
                "GetCommits 8 from 1",
                "SendMessage 1 control true",
                "SendMessage 8 control true",
            ],
        };
        for (slot, then) in due.iter().chain(&due).zip(then) {
            in_step(&mut r, *slot);
            assert_eq!(said(&mut r), [*then]);
        }
    }
}

const SENDS: [&str; 2] = ["SendMessage 1 control true", "SendMessage 8 control true"];

/// The server takes each message sent, and answers what that brings.
fn accept_all(r: &mut Read) {
    for (id, then) in [
        (2_000, "GetCommits 1 from 1"),
        (2_001, "GetCommits 8 from 1"),
    ] {
        let now = r.e.now();
        r.accept(id, now);
        assert_eq!(said(r), [then]);
    }
}

#[test]
fn keys_lacking_in_two_channels_are_asked_for_again_and_then_the_messages() {
    let (mut r, _, channels, _, _) = two_channels(false);
    for channel in channels {
        let ch = r.e.groups.keys_mut(channel);
        ch.groups_mut().missing_note(900 + channel, 7, false);
    }
    said(&mut r);
    for channel in channels {
        r.e.ask_keyring(channel, false, None, BTreeSet::new());
    }
    assert_eq!(said(&mut r), ["GetCommits 1 from 1", "GetCommits 8 from 1"]);
    for (slot, sent) in channels.into_iter().zip(SENDS) {
        in_step(&mut r, slot);
        assert_eq!(said(&mut r), [sent]);
    }
    accept_all(&mut r);
    for slot in channels {
        in_step(&mut r, slot);
        assert_eq!(said(&mut r), <[String; 0]>::default());
    }
    // Another step's key lacks meanwhile.
    for channel in channels {
        let ch = r.e.groups.keys_mut(channel);
        ch.groups_mut().missing_note(950 + channel, 8, false);
    }
    pass(&mut r, 11_000);
    r.e.missing_keys_tick();
    assert_eq!(said(&mut r), ["GetCommits 1 from 1", "GetCommits 8 from 1"]);
    pass(&mut r, 6 * 60 * 1000);
    r.e.missing_keys_tick();
    assert_eq!(
        said(&mut r),
        [
            "GetHistory 1 deletions",
            "GetHistory 1 [901, 951]",
            "GetHistory 8 deletions",
            "GetHistory 8 [908, 958]"
        ]
    );
}

#[test]
fn keys_to_ask_for_and_to_tell_in_two_channels_go_channel_by_channel() {
    let (mut r, them, channels, _, _) = two_channels(false);
    for channel in channels {
        let head = r.e.current_readers(channel).unwrap().head;
        let elsewhere = them[0].device().create_group(channel, 0, head).unwrap();
        let text = sealed(&r, &them[0], &elsewhere, channel, 900 + channel);
        let group = r.e.slots()[&channel].group().as_ref().unwrap();
        let unopened = crate::groups::apart::Unopened::of(group, &text).unwrap();
        let (epoch, key) = group.key_now(channel).unwrap();
        let now = r.e.now_in(channel);
        let ch = r.e.groups.keys_mut(channel);
        assert!(ch.groups_mut().stays_unopened(text.id, unopened, true));
        r.e.groups.ask_soon(channel, now);
        let nonce = [1; 24];
        let mark = moose_e2ee::encryption::key_mark(&key, &nonce);
        let wanted = pb::KeysWanted {
            texts: vec![pb::MarkedText {
                epoch,
                nonce: nonce.to_vec(),
                key_mark: mark[..moose_core::told::MARK].to_vec(),
            }],
        };
        let who = (them[1].device().device_key(), them[1].identity(), epoch);
        let kind = pb::content::Kind::KeysWanted(wanted);
        let now = r.e.now();
        r.e.keys_said(channel, (1, now), who, &kind);
    }
    said(&mut r);
    pass(&mut r, 120_000);
    r.e.told_keys_tick();
    assert_eq!(said(&mut r), ["GetCommits 1 from 1", "GetCommits 8 from 1"]);
    let then = ["GetCommits 1 from 1", "GetCommits 8 from 1"]
        .into_iter()
        .chain(SENDS);
    for (slot, then) in channels.into_iter().chain(channels).zip(then) {
        in_step(&mut r, slot);
        assert_eq!(said(&mut r), [then]);
    }
    accept_all(&mut r);
    for (slot, sent) in channels.into_iter().zip(SENDS) {
        in_step(&mut r, slot);
        assert_eq!(said(&mut r), [sent]);
    }
}

#[test]
fn once_in_again_the_places_and_the_wait_end_before_the_app_is_told_who_took_it_out() {
    let (mut r, them) = four();
    let slot = r.channel;
    let head = r.e.current_readers(slot).unwrap().head.sequence;
    let by = them[0].identity();
    for epoch in [1, 2] {
        r.e.note_meddling(slot, by, head, epoch);
    }
    said(&mut r);
    r.e.outside(slot);
    pass(&mut r, 20_000);
    r.e.outside(slot);
    assert_eq!(
        said(&mut r),
        [
            "Place { channel: 1, place: Out }",
            "Awaits { channel: 1, what: Some(Others) }"
        ]
    );
    let readers = r.e.current_readers(slot).unwrap();
    let (theirs, _) = asked_by_a_reader(&mut r, &them);
    r.e.taken_out(slot, &theirs, &readers);
    r.e.inside(slot);
    assert_eq!(
        said(&mut r),
        [
            "Place { channel: 1, place: In }".to_owned(),
            "Awaits { channel: 1, what: None }".to_owned(),
            format!("TakenOut {{ channels: [1], by: {by:?}, times: 2 }}"),
        ]
    );
}

/// The app hears of what opens with nothing, to tell whoever moderates. Not
/// of what is marked with a key that may yet be told.
#[test]
fn a_message_whose_key_is_on_its_way_isnt_counted_and_one_nothing_opens_is() {
    let (mut r, them, channels, slots, _) = two_channels(false);
    let channel = channels[0];
    said(&mut r);
    let unopened = |events: Vec<String>| {
        let all = events.into_iter();
        all.filter(|e| e.starts_with("Unopened"))
            .collect::<Vec<_>>()
    };

    let head = r.e.current_readers(channel).unwrap().head;
    let elsewhere = them[0].device().create_group(channel, 0, head).unwrap();
    let marked = sealed(&r, &them[0], &elsewhere, channel, 901);
    r.e.arrived(marked, false);
    assert_eq!(unopened(said(&mut r)), <[String; 0]>::default());

    let group = r.e.slots()[&slots[0]].group().as_ref().unwrap();
    let junk = pb::StoredMessage {
        id: 900,
        channel,
        server_time: r.e.now(),
        epoch: group.channel_epoch(channel).unwrap(),
        envelope: vec![1, 2, 3],
        ..Default::default()
    };
    r.e.arrived(junk.clone(), false);
    let told = Event::Unopened {
        channel,
        message: 900,
        server_time: junk.server_time,
    };
    assert_eq!(unopened(said(&mut r)), [format!("{told:?}")]);
    r.e.arrived(junk, false);
    assert_eq!(unopened(said(&mut r)), <[String; 0]>::default());
}
