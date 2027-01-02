//! What the engine and the groups do together, each step with all that is
//! asked of the server and told to the app, in order.

use moose_core::community::Id;
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::testing::Person;
use moose_e2ee::encryption::{Group, HeldKey, Readers};
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::set_overwrite::{Subject, Target};

use crate::engine::tests::engine;
use crate::groups::place::OutAt;
use crate::groups::place::tests::{asked_by_a_reader, four, hand_out, package_of};
use crate::names::names_keys::{Read, channel};
use crate::signing::{me_of, steps_for};
use crate::*;

/// What was asked of the server and then told to the app since the last call.
pub(super) fn said(r: &mut Read) -> Vec<String> {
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
        Request::GetKeyLinks(l) => {
            format!("GetKeyLinks {} {} above {}", l.channel, l.through, l.above)
        }
        Request::PutKeyLinks(p) => {
            let steps = p.links.iter().map(|l| (l.from_epoch, l.to_epoch));
            format!("PutKeyLinks {:?}", steps.collect::<Vec<_>>())
        }
        Request::SendMessage(m) => format!("SendMessage {} control {}", m.channel, m.control),
        other => {
            let all = format!("{other:?}");
            all.split(['(', ' ']).next().unwrap_or_default().to_owned()
        }
    }
}

/// Lets `ms` pass, with nothing done about it.
pub(super) fn pass(r: &mut Read, ms: u64) {
    r.e.set_time(r.e.now_ms() + ms);
}

/// The server's answer that the group of `slot` stands where it does here.
pub(super) fn in_step(r: &mut Read, slot: Id) {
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
        r.admit(&Person::new());
    }
}

/// Puts `r` and `them` into a new group at `slot` that carries `channels`,
/// and gives the side of the second of them.
pub(super) fn grouped(r: &mut Read, slot: Id, channels: &[Id], them: &[Engine; 3]) -> Group {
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
pub(super) fn sealed(
    r: &Read,
    other: &Engine,
    group: &Group,
    channel: Id,
    id: u64,
) -> pb::StoredMessage {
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

/// By the log, or by steps that only the server told of so far.
#[test]
fn removed_device_or_made_up_account_writes_nothing() {
    for by_log in [true, false] {
        let (mut r, them) = four();
        let slot = r.channel;
        let theirs = grouped(&mut r, slot, &[slot], &them);
        let shown = |r: &mut Read, by: &Engine, id: u64| {
            let m = sealed(r, by, &theirs, slot, id);
            r.e.events_mut().clear();
            r.e.arrived(m, false);
            let events = std::mem::take(r.e.events_mut());
            events.iter().any(|e| matches!(e, Event::Message(_)))
        };
        // Their device says that it is the owner's.
        let liar = {
            let mut liar = engine();
            let key = SigningKey::from_seed(&them[1].keys().device.to_seed());
            *liar.device_mut() = Device::new(key, r.e.identity()).unwrap();
            liar
        };
        assert!(!shown(&mut r, &liar, 1), "{by_log}");
        assert!(shown(&mut r, &them[1], 2), "{by_log}");
        let mut who = me_of(&them[1]);
        let out = who.draft(&who.device, None, |d| d.remove(&who.device.public()));
        who.take(out);
        if by_log {
            let (by, steps) = (r.owner_key(), steps_for(r.log(), &who));
            r.write(&by, steps, None);
        } else {
            r.e.account_steps_came(&who.state.to_proto(1));
        }
        assert!(!shown(&mut r, &them[1], 3), "{by_log}");
    }
}

/// After a start the log may be read only up to some entry until the server
/// has answered, while the group stands at a later one.
#[test]
fn a_text_by_somebody_the_log_doesnt_reach_yet_waits_for_it() {
    let (mut r, them) = four();
    let slot = r.channel;
    let theirs = grouped(&mut r, slot, &[slot], &them);
    let m = sealed(&r, &them[1], &theirs, slot, 9);
    let (whole, who) = (r.log().clone(), them[1].identity());
    let entries = r.e.replay.log.clone();
    let before = (1..entries.len())
        .map_while(|n| Community::replay(&entries[..n]).ok())
        .take_while(|c| !c.is_member(&who));
    r.e.set_community(Some(before.last().unwrap()));
    r.e.events_mut().clear();
    // Nor is it lost where the group is looked at before the log goes on.
    for wait in [true, false] {
        r.e.arrived(m.clone(), wait);
        let ch = r.e.channels_mut().get_mut(&slot).unwrap();
        assert!(!ch.seen_mut().contains(&9) && !ch.early().is_empty());
        assert!(r.e.events().is_empty(), "{:?}", r.e.events());
    }
    r.e.set_community(Some(whole));
    r.e.in_step(slot).unwrap();
    let shown = |e: &&Event| matches!(e, Event::Message(m) if m.id == 9);
    assert_eq!(r.e.events().iter().filter(shown).count(), 1);
}

/// A group's leaf says whose it is, and only the log lists it: a group whose
/// leaf is a device taken off is no group to be in.
#[test]
fn removed_device_has_no_place_in_a_group() {
    let (mut r, them) = four();
    let slot = r.channel;
    let gone = them[0].device().device_key();
    let before = r.e.current_readers(slot).unwrap();
    assert!(before.devices.contains_key(&gone));
    let mut who = me_of(&them[0]);
    let out = who.draft(&who.device, None, |d| d.remove(&gone));
    who.take(out);
    let (by, steps) = (r.owner_key(), steps_for(r.log(), &who));
    r.write(&by, steps, None);
    let readers = r.e.current_readers(slot).unwrap();
    assert!(!readers.devices.contains_key(&gone));
    // Another member's app lets the device in all the same.
    let other = them[1].device();
    let mut group = other.create_group(slot, 0, before.head).unwrap();
    let packages = [&r.e, &them[0]].map(|e| e.device());
    let packages = packages.map(|d| (d.device_key(), d.key_package().unwrap()));
    let packages = BTreeMap::from(packages);
    let commit = other
        .reconcile(&mut group, &before, &|d| packages.get(d).cloned(), true)
        .unwrap()
        .unwrap();
    let (welcome, tree) = (commit.welcome.unwrap(), commit.tree.unwrap());
    let join = |readers: &Readers| {
        let readers = readers.clone();
        let hint = moose_e2ee::encryption::commit_head_hint(&commit.commit);
        r.e.device()
            .join_at(&welcome, &tree, hint, move |_| Ok(readers.clone()))
    };
    assert!(join(&readers).is_err());
    assert!(join(&before).is_ok());
}

#[test]
fn of_two_changes_at_once_the_refused_one_is_dropped_and_the_other_followed() {
    let (mut r, them) = four();
    let slot = r.channel;
    let (mut theirs, _) = asked_by_a_reader(&mut r, &them);
    let who = Person::new();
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
    let new = who.device.public();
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
    r.admit(&Person::new());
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
pub(super) fn two_channels(shared: bool) -> (Read, [Engine; 3], [Id; 2], [Id; 2], Vec<Group>) {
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
fn links_lacking_in_two_channels_are_walked_again_and_the_messages_looked_for() {
    let (mut r, _, channels, _, _) = two_channels(false);
    for channel in channels {
        set_at(&mut r, channel, 9);
        let ch = r.e.groups.keys_mut(channel);
        ch.groups_mut().missing_note(900 + channel, 7, false);
    }
    said(&mut r);
    let asked = ["GetKeyLinks 1 9 above 0", "GetKeyLinks 8 9 above 0"];
    for channel in channels {
        r.e.walk_back(channel, BTreeSet::new());
        // One at a time.
        r.e.walk_back(channel, BTreeSet::new());
    }
    assert_eq!(said(&mut r), asked);
    for channel in channels {
        gives(&mut r, channel, Vec::new());
    }
    assert_eq!(said(&mut r), <[String; 0]>::default());
    // None led on: after a while the server is asked anew, and whether it has
    // the messages still.
    pass(&mut r, 6 * 60 * 1000);
    r.e.missing_keys_tick();
    assert_eq!(
        said(&mut r),
        [
            "GetHistory 1 deletions",
            "GetHistory 1 [901]",
            "GetHistory 8 deletions",
            "GetHistory 8 [908]"
        ]
    );
    pass(&mut r, 10 * 60 * 1000);
    r.e.missing_keys_tick();
    assert_eq!(said(&mut r), asked);
}

/// Has the group of `slot` carry its channel at the channel's step `epoch`,
/// with the key it has now and none before.
pub(super) fn set_at(r: &mut Read, slot: Id, epoch: u64) {
    let slot_ = r.e.slots_mut().get_mut(&slot).unwrap();
    let group = slot_.group_mut().as_mut().unwrap();
    let now = group.epoch();
    group.uncarry(slot).unwrap();
    group.carry(slot, epoch, now, Vec::new());
}

/// The server gives `links` to who walks along those of `channel`.
pub(super) fn gives(r: &mut Read, channel: Id, links: Vec<pb::KeyLink>) {
    let came = pb::KeyLinks {
        links,
        ..Default::default()
    };
    r.answer(
        |p| matches!(p, Pending::LinksWalked { channel: c, .. } if *c == channel),
        Reply::KeyLinks(came),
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

/// Whoever lacks the newest names key asks, and every message carries the
/// keys: one that says nothing else answers, unless another came before.
#[test]
fn who_asks_for_the_names_key_is_answered_once_by_any_message() {
    for another in [false, true] {
        let (mut r, them, [channel, _], ..) = two_channels(false);
        let asks = CarriedNamesKeys {
            from: them[1].identity(),
            first: None,
            newest: None,
        };
        said(&mut r);
        r.e.names_key_wanted(channel, &asks, true);
        r.e.names_key_wanted(channel, &asks, true);
        // One that carries no more than they have leaves them without.
        r.e.heard_names_keys(channel, &asks);
        if another {
            let first = r.e.first_names_key();
            let carries = CarriedNamesKeys { first, ..asks };
            r.e.heard_names_keys(channel, &carries);
        }
        r.e.tick(r.e.now_ms() + 900);
        let sent = |r: &Read| r.e.outbox().queue(channel).len();
        assert_eq!(sent(&r), 0);
        r.e.tick(r.e.now_ms() + 10_000);
        assert_eq!(sent(&r), usize::from(!another));
        r.e.tick(r.e.now_ms() + 20_000);
        assert_eq!(sent(&r), usize::from(!another));
    }
}
