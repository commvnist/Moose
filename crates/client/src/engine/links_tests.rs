//! What the engine does with links, over keys made up: back along them to the
//! first message with nobody asked, and putting right what is lacking or
//! false.

use std::collections::BTreeSet;

use moose_core::community::Id;
use moose_e2ee::encryption::HeldKey;
use moose_e2ee::links::{self, Step};
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::set_overwrite::{Subject, Target};

use super::groups_tests::{gives, grouped, in_step, pass, said, sealed, set_at, two_channels};
use crate::groups::links::MENDED_WITHIN_MS;
use crate::groups::opened::tests::{private, sight};
use crate::groups::place::tests::four;
use crate::names::names_keys::Read;
use crate::signing::me_of;
use crate::*;
use moose_core::permissions::Permissions;

const NOTHING: [String; 0] = [];

/// A channel that stands at the step `now`, of which `r` has that key alone,
/// and a text of its step `old`, which `r` has met. The keys of both, and who
/// else is there.
fn behind(now: u64, old: u64) -> (Read, Id, [[u8; 32]; 2], [Engine; 3], pb::StoredMessage) {
    let (mut r, them, [channel, _], ..) = two_channels(false);
    set_at(&mut r, channel, now);
    let head = r.e.current_readers(channel).unwrap().head;
    let mut theirs = them[0].device().create_group(channel, 0, head).unwrap();
    theirs.uncarry(channel).unwrap();
    theirs.carry(channel, old, 0, Vec::new());
    let text = sealed(&r, &them[0], &theirs, channel, 900);
    let (_, then) = theirs.key_now(channel).unwrap();
    let key = key_now(&r, channel);
    asked(&mut r);
    r.e.arrived(text.clone(), false);
    (r, channel, [then, key], them, text)
}

fn key_now(r: &Read, channel: Id) -> [u8; 32] {
    let group = r.e.slots()[&channel].group().as_ref().unwrap();
    group.key_now(channel).unwrap().1
}

/// The links between the steps from `old` to `now`, whose keys are `ends`;
/// those between are made up.
fn chain(channel: Id, (old, now): (u64, u64), ends: [[u8; 32]; 2]) -> Vec<pb::KeyLink> {
    let key = |at: u64| match at {
        at if at == old => ends[0],
        at if at == now => ends[1],
        at => [at as u8; 32],
    };
    let link = |to: u64| link(channel, (to - 1, to), key(to - 1), key(to));
    (old + 1..=now).map(link).collect()
}

fn link(channel: Id, (from, to): (u64, u64), key: [u8; 32], under: [u8; 32]) -> pb::KeyLink {
    let step = Step {
        space: 0,
        channel,
        from,
        to,
    };
    links::seal(step, &key, &under)
}

/// The server gives `links` to who looks whether they are good.
fn shows(r: &mut Read, links: &[pb::KeyLink]) {
    let came = pb::KeyLinks {
        links: links.to_vec(),
        ..Default::default()
    };
    r.answer(
        |p| matches!(p, Pending::LinksLookedAt { .. }),
        Reply::KeyLinks(came),
    );
}

/// The server takes the links put there.
fn takes(r: &mut Read) {
    takes_all_but(r, &[]);
}

/// But those of the steps `misled`.
fn takes_all_but(r: &mut Read, misled: &[u64]) {
    let misled = misled.to_vec();
    r.answer(
        |p| matches!(p, Pending::LinksPut { .. }),
        Reply::KeyLinksPut(pb::KeyLinksPut { misled }),
    );
}

/// What is asked of the server, and shown; not what every channel asks for as
/// it is come into.
fn asked(r: &mut Read) -> Vec<String> {
    let all = said(r).into_iter();
    let other = |s: &String| s.starts_with("GetHistory") && !s.contains('[');
    all.filter(|s| !s.contains(" {") && !other(s)).collect()
}

/// What is asked of links once it is time to.
fn looks_after(r: &mut Read, ms: u64) -> Vec<String> {
    said(r);
    pass(r, ms);
    r.e.missing_keys_tick();
    let all = said(r).into_iter();
    all.filter(|s| s.contains("KeyLinks")).collect()
}

#[test]
fn new_device_goes_back_over_hundreds_of_steps_and_asks_nobody() {
    let (now, old) = (600, 3);
    let (mut r, channel, keys, _, text) = behind(now, old);
    assert_eq!(asked(&mut r), ["GetKeyLinks 1 600 above 0"]);
    let all = chain(channel, (old, now), keys);
    let (older, newer) = all.split_at(300);
    // A page of them, and a server that says there are more.
    let page = pb::KeyLinks {
        links: newer.to_vec(),
        more: true,
    };
    r.answer(
        |p| matches!(p, Pending::LinksWalked { .. }),
        Reply::KeyLinks(page),
    );
    let next = older.last().unwrap().to_epoch;
    assert_eq!(asked(&mut r), [format!("GetKeyLinks 1 {next} above 0")]);
    gives(&mut r, channel, older.to_vec());
    assert_eq!(asked(&mut r), ["GetHistory 1 [900]"]);
    let came = pb::Messages {
        messages: vec![text],
        ..Default::default()
    };
    r.answer(
        |p| matches!(p, Pending::History { .. }),
        Reply::Messages(came),
    );
    let then = asked(&mut r);
    assert!(then.contains(&"Message 1 900 hello".to_owned()), "{then:?}");
    // One text shows little of a key that a link led to.
    let group = r.e.slots()[&channel].group().as_ref().unwrap();
    assert!(group.has_key_for(channel, old) && !group.holds_confirmed_key(channel, old));
    pass(&mut r, 600_000);
    r.e.told_keys_tick();
    assert_eq!(asked(&mut r), NOTHING);
}

/// A server that says there are more, and gives none, is asked no more.
#[test]
fn a_server_that_always_has_more_ends_the_walk() {
    let (mut r, ..) = behind(600, 3);
    assert_eq!(asked(&mut r).len(), 1);
    let page = pb::KeyLinks {
        links: Vec::new(),
        more: true,
    };
    r.answer(
        |p| matches!(p, Pending::LinksWalked { .. }),
        Reply::KeyLinks(page),
    );
    assert_eq!(asked(&mut r), NOTHING);
}

#[test]
fn four_false_links_then_keys_wanted() {
    let (mut r, channel, [_, now], _, text) = behind(9, 8);
    assert_eq!(asked(&mut r), ["GetKeyLinks 1 9 above 0"]);
    pass(&mut r, 120_000);
    r.e.told_keys_tick();
    assert_eq!(asked(&mut r), NOTHING);
    let falses = (1..=4).map(|k| link(channel, (8, 9), [k; 32], now));
    // Each leads to a key: those are tried, and open nothing.
    gives(&mut r, channel, falses.collect());
    assert_eq!(asked(&mut r), ["GetHistory 1 [900]"]);
    let came = pb::Messages {
        messages: vec![text],
        ..Default::default()
    };
    r.answer(
        |p| matches!(p, Pending::History { .. }),
        Reply::Messages(came),
    );
    // The server has no others, and so the members are asked.
    assert_eq!(asked(&mut r), ["GetKeyLinks 1 9 above 0"]);
    gives(&mut r, channel, Vec::new());
    asked(&mut r);
    pass(&mut r, 120_000);
    r.e.told_keys_tick();
    assert_eq!(asked(&mut r), ["GetCommits 1 from 1"]);
    in_step(&mut r, channel);
    assert_eq!(asked(&mut r), ["SendMessage 1 control true"]);
}

#[test]
fn false_link_is_mended() {
    for (standing, puts) in [(0, true), (1, true), (5, true), (6, false)] {
        let (mut r, channel, [then, now], ..) = behind(9, 8);
        let group = r.e.slots_mut().get_mut(&channel).unwrap();
        let group = group.group_mut().as_mut().unwrap();
        let kept = HeldKey::confirmed(8, then);
        group.adopt_channel_keys(channel, vec![kept]);
        let falses = (1..=standing).map(|k| link(channel, (8, 9), [k; 32], now));
        let falses: Vec<_> = falses.collect();
        r.e.check_links(channel, Some(&falses));
        assert_eq!(looks_after(&mut r, 0), NOTHING);
        // Each app at a moment of its own.
        assert_eq!(
            looks_after(&mut r, MENDED_WITHIN_MS),
            ["GetKeyLinks 1 9 above 0"]
        );
        shows(&mut r, &falses);
        let put: &[&str] = if puts { &["PutKeyLinks [(8, 9)]"] } else { &[] };
        assert_eq!(asked(&mut r), put);
        if puts {
            takes(&mut r);
        }
        assert_eq!(looks_after(&mut r, 2 * MENDED_WITHIN_MS), NOTHING);
    }
}

#[test]
fn a_good_link_is_left_alone_and_one_put_meanwhile_is_enough() {
    let (mut r, channel, [then, _], ..) = behind(9, 8);
    let readers = r.e.current_readers(channel).unwrap();
    let slot = r.e.slots_mut().get_mut(&channel).unwrap();
    let mut group = slot.group_mut().take().unwrap();
    // The run begins two steps before.
    while group.epoch() < group.start() + 2 {
        let device = r.e.device();
        let commit = device.reconcile(&mut group, &readers, &|_| None, true);
        commit.unwrap().unwrap();
        group.merge_own_commit(device).unwrap();
    }
    group.uncarry(channel).unwrap();
    let kept = HeldKey::confirmed(8, then);
    group.carry(channel, 7, group.epoch() - 2, vec![kept]);
    let slot = r.e.slots_mut().get_mut(&channel).unwrap();
    *slot.group_mut() = Some(group);
    let now = key_now(&r, channel);
    let good = [link(channel, (8, 9), then, now)];
    r.e.check_links(channel, Some(&good));
    assert_eq!(looks_after(&mut r, MENDED_WITHIN_MS), NOTHING);
    r.e.check_links(channel, Some(&[]));
    assert_eq!(looks_after(&mut r, MENDED_WITHIN_MS).len(), 1);
    shows(&mut r, &good);
    assert_eq!(asked(&mut r), NOTHING);
}

/// The server was put back to step 5 of a channel that stood at 8, and its
/// group begins anew: whoever kept the keys puts the links that are lost, and
/// one over the steps that never were.
#[test]
fn links_after_restore() {
    let (mut r, channel, [_, now], ..) = behind(1_000, 8);
    let old = |at: u8| HeldKey::confirmed(at.into(), [at; 32]);
    let group = r.e.slots_mut().get_mut(&channel).unwrap();
    let group = group.group_mut().as_mut().unwrap();
    group.adopt_channel_keys(channel, (3..=8).map(old).collect());
    let ch = r.e.groups.keys_mut(channel);
    ch.groups_mut().took(3..=8);
    r.e.check_links(channel, None);
    assert_eq!(
        looks_after(&mut r, MENDED_WITHIN_MS),
        ["GetKeyLinks 1 1000 above 936"]
    );
    // That one went with the group's first commit.
    shows(&mut r, &[link(channel, (8, 1_000), [8; 32], now)]);
    assert_eq!(asked(&mut r), NOTHING);
    assert_eq!(looks_after(&mut r, 0), ["GetKeyLinks 1 8 above 0"]);
    let stand = [
        link(channel, (4, 5), [4; 32], [5; 32]),
        link(channel, (3, 4), [3; 32], [4; 32]),
    ];
    shows(&mut r, &stand);
    assert_eq!(asked(&mut r), ["PutKeyLinks [(7, 8), (6, 7), (5, 6)]"]);
    takes(&mut r);
    assert_eq!(looks_after(&mut r, 2 * MENDED_WITHIN_MS), NOTHING);
}

/// Who began the group puts the link into it at once, the others look later.
#[test]
fn moved_channel_keeps_its_past() {
    for begun_here in [true, false] {
        let (mut r, channel, [then, _], ..) = behind(9, 8);
        let slot = r.e.slots_mut().get_mut(&channel).unwrap();
        slot.begun_here = begun_here;
        let kept = HeldKey::confirmed(8, then);
        let group = slot.group_mut().as_mut().unwrap();
        group.adopt_channel_keys(channel, vec![kept]);
        let (groups, around, _) = r.e.groups_parts();
        groups.link_first_steps(&around, channel, &[channel]);
        let at_once = looks_after(&mut r, 0);
        assert_eq!(at_once.len(), usize::from(begun_here));
        if !begun_here {
            assert_eq!(looks_after(&mut r, MENDED_WITHIN_MS).len(), 1);
        }
        shows(&mut r, &[]);
        assert_eq!(asked(&mut r), ["PutKeyLinks [(8, 9)]"]);
    }
}

/// Who may not read the history neither walks nor puts links.
#[test]
fn no_links_without_history_right() {
    for may in [true, false] {
        let mut r = Read::joined();
        let (channel, by) = (r.channel, r.owner_key());
        if !may {
            let overwrite = pb::SetOverwrite {
                target: Some(Target::Channel(channel)),
                subject: Some(Subject::Role(0)),
                allow: 0,
                deny: Permissions::READ_MESSAGE_HISTORY.0,
            };
            r.write(&by, Change::SetOverwrite(overwrite), None);
        }
        alone(&mut r, 9);
        let ch = r.e.groups.keys_mut(channel);
        ch.groups_mut().missing_note(900, 3, false);
        asked(&mut r);
        r.e.walk_back(channel, BTreeSet::new());
        assert_eq!(asked(&mut r).len(), usize::from(may));
        r.e.check_links(channel, None);
        let looks = looks_after(&mut r, MENDED_WITHIN_MS);
        assert_eq!(looks.iter().any(|s| s.contains("above")), may);
    }
}

/// This device alone in its channel's group, at the channel's step `epoch`,
/// with the key before.
fn alone(r: &mut Read, epoch: u64) {
    let channel = r.channel;
    let head = r.e.current_readers(channel).unwrap().head;
    let group = r.e.device().create_group(channel, 0, head).unwrap();
    *r.e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
    let ch = r.e.channels_mut().entry(channel).or_default();
    ch.set_ready(true);
    set_at(r, channel, epoch);
    let kept = HeldKey::confirmed(epoch - 1, [1; 32]);
    let slot = r.e.slots_mut().get_mut(&channel).unwrap();
    let group = slot.group_mut().as_mut().unwrap();
    group.adopt_channel_keys(channel, vec![kept]);
}

/// Who was let in against the rules has that step's key, and a link would give
/// them all before it: nobody puts one, also later and after a restart.
#[test]
fn a_step_taken_while_somebody_saw_the_channel_by_no_right_gets_no_link() {
    for (as_open, looks) in [(0, 1), (1, 0), (2, 1)] {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        for (n, (who, allow)) in [(&mallory, true), (&by, false)].into_iter().enumerate() {
            if n == as_open {
                alone(&mut r, 9);
            }
            let whom = Subject::Member(mallory.id().to_vec());
            r.write(who, sight(channel, whom, allow), None);
        }
        if as_open == 2 {
            alone(&mut r, 9);
        }
        r.e.check_links(channel, Some(&[]));
        assert_eq!(looks_after(&mut r, MENDED_WITHIN_MS).len(), looks);
        let withheld = if looks == 0 { vec![9] } else { vec![] };
        assert_eq!(r.e.groups.links_saved(channel).withheld, withheld);
        let kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        let kept = kept.groups.links_saved(channel);
        assert_eq!((kept.withheld, kept.taken), (withheld, vec![9, 9]));
    }
}

/// The server says of the change that lets them in that it came before.
#[test]
fn a_server_that_names_an_older_entry_gets_no_link_for_who_was_let_in() {
    for older in [false, true] {
        let (mut r, them) = four();
        let (channel, by, mallory) = (r.channel, r.owner_key(), me_of(&them[0]));
        let role = Change::CreateRole(pb::CreateRole {
            name: "Keepers".into(),
            permissions: Permissions::MANAGE_ROLES.0,
            ..Default::default()
        });
        r.write(&by, role, None);
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: mallory.id().to_vec(),
            roles: vec![r.log().head_sequence],
        });
        r.write(&by, given, None);
        let member = |who: &Engine| Subject::Member(who.identity().to_vec());
        r.write(&by, sight(channel, Subject::Role(0), false), None);
        r.write(&by, sight(channel, member(&them[1]), true), None);
        let (log, me) = (r.log().clone(), r.e.identity());
        r.e.groups.start_openings(Some(&log), &me);
        let mut theirs = grouped(&mut r, channel, &[channel], &them);
        let before = r.log().head_sequence;
        r.write(&mallory, sight(channel, member(&them[0]), true), None);
        let readers = r.e.current_readers(channel).unwrap();
        let package = them[0].device().key_package().unwrap();
        let commit = them[1]
            .device()
            .reconcile(&mut theirs, &readers, &|_| Some(package.clone()), false)
            .unwrap()
            .unwrap();
        said(&mut r);
        r.e.sync_slot(channel);
        said(&mut r);
        let epoch = theirs.epoch();
        let page = pb::Commits {
            epoch: epoch + 1,
            head_sequence: readers.head.sequence,
            commits: vec![pb::GroupCommit {
                epoch,
                commit: commit.commit,
                head_sequence: if older { before } else { readers.head.sequence },
                has_welcome: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        r.answer(
            |p| matches!(p, Pending::Commits { .. }),
            Reply::Commits(page),
        );
        let links = r.e.groups.links_saved(channel);
        assert_eq!((links.due, links.withheld), (vec![], vec![epoch + 1]));
    }
}

/// With nobody else there, a link that was on its way as the connection was
/// lost would be lacking for good.
#[test]
fn a_link_is_put_again_until_the_server_has_it() {
    let mut r = Read::joined();
    let channel = r.channel;
    alone(&mut r, 9);
    r.e.check_links(channel, None);
    let (look, put) = (["GetKeyLinks 1 9 above 0"], ["PutKeyLinks [(8, 9)]"]);
    assert_eq!(looks_after(&mut r, MENDED_WITHIN_MS), look);
    shows(&mut r, &[]);
    assert_eq!(asked(&mut r), put);
    let due = |e: &Engine| e.groups.links_saved(channel).due;
    let kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
    assert_eq!((due(&r.e), due(&kept)), (vec![9], vec![9]));
    r.e.disconnected();
    r.e.set_signed_in(true);
    let ch = r.e.channels_mut().entry(channel).or_default();
    ch.set_ready(true);
    assert_eq!(looks_after(&mut r, 0), look);
    shows(&mut r, &[]);
    assert_eq!(asked(&mut r), put);
    // Nor where it had too many to take just then.
    r.e.groups.links_were_put(channel, |_| false, r.e.now_ms());
    r.e.clear_inflight_requests();
    assert_eq!(looks_after(&mut r, 0), NOTHING);
    assert_eq!(looks_after(&mut r, MENDED_WITHIN_MS), look);
    shows(&mut r, &[]);
    assert_eq!(asked(&mut r), put);
    takes(&mut r);
    assert_eq!(due(&r.e), [0; 0]);
    assert_eq!(looks_after(&mut r, 2 * MENDED_WITHIN_MS), NOTHING);
}

/// Of steps that others were there for alone this device doesn't know whether
/// they have a link for good reason.
#[test]
fn a_step_this_device_was_not_there_for_gets_no_link_from_it() {
    for there in [false, true] {
        let (mut r, channel, [_, now], ..) = behind(1_000, 8);
        let old = |at: u8| HeldKey::confirmed(at.into(), [at; 32]);
        let group = r.e.slots_mut().get_mut(&channel).unwrap();
        let group = group.group_mut().as_mut().unwrap();
        group.adopt_channel_keys(channel, (7..=8).map(old).collect());
        if there {
            r.e.groups.keys_mut(channel).groups_mut().took(8..=8);
        }
        r.e.check_links(channel, None);
        looks_after(&mut r, MENDED_WITHIN_MS);
        shows(&mut r, &[link(channel, (8, 1_000), [8; 32], now)]);
        looks_after(&mut r, 0);
        shows(&mut r, &[]);
        let put: &[&str] = if there {
            &["PutKeyLinks [(7, 8)]"]
        } else {
            &[]
        };
        assert_eq!(asked(&mut r), put);
    }
}

/// A link that leads past the right way gives a key that leads nowhere: after a
/// while the way is walked again from where a key is sure.
#[test]
fn a_false_key_that_a_link_led_to_does_not_end_the_walk_for_good() {
    let (mut r, channel, keys, ..) = behind(20, 3);
    let asks = ["GetKeyLinks 1 20 above 0"];
    assert_eq!(asked(&mut r), asks);
    let mut all = chain(channel, (3, 20), keys);
    let lacking = all.remove(20 - 3 - 2);
    assert_eq!(lacking.to_epoch, 19);
    let false_one = link(channel, (10, 20), [99; 32], keys[1]);
    let given = [&all[..], &[false_one]].concat();
    gives(&mut r, channel, given.clone());
    asked(&mut r);
    pass(&mut r, 15 * 60 * 1000);
    r.e.missing_keys_tick();
    let again = asked(&mut r);
    assert!(again.contains(&asks[0].to_owned()), "{again:?}");
    gives(&mut r, channel, [given, vec![lacking]].concat());
    let group = r.e.slots()[&channel].group().as_ref().unwrap();
    assert!(group.has_key_for(channel, 3));
}

/// Below where the group begins anew stand links of steps that never were, more
/// than fit on a page, or on two: the one that leads over them waits until all
/// of them have come, and leads on then.
#[test]
fn a_link_that_leads_over_many_pages_is_followed_once_they_have_come() {
    let (mut r, channel, [then, now], ..) = behind(1_000, 8);
    assert_eq!(asked(&mut r), ["GetKeyLinks 1 1000 above 0"]);
    let junk = |to: u64| link(channel, (to - 1, to), [1; 32], [2; 32]);
    let mut page: Vec<_> = (700..1_000).map(junk).collect();
    page.push(link(channel, (8, 1_000), then, now));
    for next in [700, 400] {
        let links = std::mem::take(&mut page);
        let came = Reply::KeyLinks(pb::KeyLinks { links, more: true });
        r.answer(|p| matches!(p, Pending::LinksWalked { .. }), came);
        let asks = format!("GetKeyLinks 1 {} above 0", next - 1);
        assert_eq!(asked(&mut r), [asks]);
        let group = r.e.slots()[&channel].group().as_ref().unwrap();
        assert!(!group.has_key_for(channel, 8));
        page = (next - 300..next).map(junk).collect();
    }
    gives(&mut r, channel, page);
    assert_eq!(asked(&mut r), ["GetHistory 1 [900]"]);
}

/// A server answers what wasn't asked.
#[test]
fn links_of_other_steps_than_asked_for_are_nothing() {
    let mut r = Read::joined();
    let channel = r.channel;
    alone(&mut r, 9);
    r.e.check_links(channel, None);
    assert_eq!(looks_after(&mut r, MENDED_WITHIN_MS).len(), 1);
    let came = pb::KeyLinks {
        links: vec![link(channel, (20, 21), [1; 32], [2; 32])],
        more: true,
    };
    r.answer(
        |p| matches!(p, Pending::LinksLookedAt { .. }),
        Reply::KeyLinks(came),
    );
    assert_eq!(asked(&mut r), ["PutKeyLinks [(8, 9)]"]);
}

/// A link that the server says leads where none may isn't forgotten: it is
/// looked at again, later each time.
#[test]
fn a_link_the_server_leaves_out_is_looked_at_again() {
    let mut r = Read::joined();
    let channel = r.channel;
    alone(&mut r, 9);
    r.e.check_links(channel, None);
    assert_eq!(looks_after(&mut r, MENDED_WITHIN_MS).len(), 1);
    for wait in [1, 2, 4] {
        shows(&mut r, &[]);
        assert_eq!(asked(&mut r), ["PutKeyLinks [(8, 9)]"]);
        takes_all_but(&mut r, &[9]);
        assert_eq!(looks_after(&mut r, wait * MENDED_WITHIN_MS - 1), NOTHING);
        assert_eq!(looks_after(&mut r, 1).len(), 1);
    }
}

/// A device that was away for some steps puts those it was there for before.
#[test]
fn a_look_goes_past_the_steps_this_device_was_not_there_for() {
    let (mut r, channel, [_, now], ..) = behind(1_000, 8);
    let old = |at: u8| HeldKey::confirmed(at.into(), [at; 32]);
    let group = r.e.slots_mut().get_mut(&channel).unwrap();
    let group = group.group_mut().as_mut().unwrap();
    group.adopt_channel_keys(channel, (3..=8).map(old).collect());
    r.e.groups.keys_mut(channel).groups_mut().took(4..=5);
    r.e.check_links(channel, None);
    looks_after(&mut r, MENDED_WITHIN_MS);
    shows(&mut r, &[link(channel, (8, 1_000), [8; 32], now)]);
    looks_after(&mut r, 0);
    shows(&mut r, &[]);
    assert_eq!(asked(&mut r), ["PutKeyLinks [(4, 5), (3, 4)]"]);
}
