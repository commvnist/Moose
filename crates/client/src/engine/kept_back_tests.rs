//! A server that keeps a removal from some members: here it is the tests'
//! own, which passes on what the others name as their newest entry, also where
//! it never gave them the rest.

use moose_core::community::{decode_entry, sign_attestation};
use moose_core::testing::Person;
use moose_proto::v1::community_entry::Change;

use crate::engine::groups_tests::{grouped, pass};
use crate::groups::place::tests::four;
use crate::history::kept_back::MENDS_SECONDS;
use crate::names::names_keys::{Read, channel};
use crate::signing::{me_of, steps_for};
use crate::*;

const MINUTE: u64 = 60;

/// The server tells `r` what the app of `who`, whose log is `theirs` and whose
/// clock says `now`, attests.
fn attests_at(r: &mut Read, who: &Person, theirs: &Community, now: u64) {
    let event = pb::AttestationEvent {
        signer: who.id().to_vec(),
        attestation: Some(sign_attestation(who.signer(), theirs, now)),
    };
    let event = pb::event::Event::Attestation(event);
    let frame = pb::ServerFrame {
        frame: Some(Frame::Event(pb::Event { event: Some(event) })),
        space: r.e.space(),
    };
    r.e.receive(&frame.encode_to_vec(), r.e.now_ms()).unwrap();
}

fn attests(r: &mut Read, who: &Person, theirs: &Community) {
    attests_at(r, who, theirs, r.e.now());
}

fn after(r: &mut Read, seconds: u64) {
    pass(r, seconds * 1000);
    let now = r.e.now_ms();
    r.e.tick(now);
}

fn kept_from(r: &Read) -> Vec<PublicKey> {
    r.e.kept_from().into_iter().collect()
}

/// The entries queued to be sent to whoever lacks them, which are then gone.
fn sends(r: &mut Read) -> Vec<Vec<Signed>> {
    let queue = std::mem::take(r.e.outbox_mut().queue_mut(r.channel));
    let sent = queue.into_iter().filter_map(|o| match o {
        Outgoing::Control(content) => match content.kind {
            Some(pb::content::Kind::EntriesDelivery(d)) => Some(d.entries),
            _ => None,
        },
        _ => None,
    });
    sent.collect()
}

fn renames(name: &str) -> Change {
    Change::SetCommunity(pb::SetCommunity {
        name: Some(name.into()),
        ..Default::default()
    })
}

/// A member's removal, a lost role, and a device taken off: each by its
/// change, once what comes before it is in the log.
fn removals(r: &mut Read, out: &Engine) -> Vec<Change> {
    let by = r.owner_key();
    let mut who = me_of(out);
    let role = pb::CreateRole {
        name: "helpers".into(),
        ..Default::default()
    };
    r.write(&by, Change::CreateRole(role), None);
    let role = r.log().head_sequence;
    let roles = |roles| {
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: who.id().to_vec(),
            roles,
        })
    };
    r.write(&by, roles(vec![role]), None);
    let kick = Change::Kick(pb::Kick {
        member: who.id().to_vec(),
        ..Default::default()
    });
    let lost = roles(Vec::new());
    let off = who.draft(&who.device, None, |d| d.remove(&who.device.public()));
    who.take(off);
    vec![kick, lost, steps_for(r.log(), &who)]
}

#[test]
fn hidden_removal_is_noticed() {
    for n in 0..3 {
        let (mut r, them) = four();
        let removal = removals(&mut r, &them[0]).swap_remove(n);
        let (by, bob) = (r.owner_key(), me_of(&them[1]));
        let theirs = r.log().clone();
        r.write(&by, removal, None);
        let hidden = r.e.log().last().unwrap().clone();

        // Somebody may not have it yet.
        after(&mut r, 9 * MINUTE);
        attests(&mut r, &bob, &theirs);
        after(&mut r, MINUTE / 2);
        assert!(sends(&mut r).is_empty(), "{n}");

        // Then it is sent to them, once.
        after(&mut r, MINUTE);
        attests(&mut r, &bob, &theirs);
        let due = r.e.kept_back_wakeup().expect("it has its turn");
        assert!(r.e.next_wakeup().is_some_and(|at| at <= due), "{n}");
        after(&mut r, MINUTE / 2);
        assert_eq!(sends(&mut r), [vec![hidden]], "{n}");
        assert_eq!(r.e.kept_back_wakeup(), None, "{n}");
        attests(&mut r, &bob, &theirs);
        after(&mut r, MINUTE / 2);
        assert!(sends(&mut r).is_empty(), "{n}");
        assert!(kept_from(&r).is_empty(), "{n}: they have time to catch up");

        // And they go on without it.
        after(&mut r, MENDS_SECONDS);
        assert!(kept_from(&r).is_empty(), "{n}: silence says nothing");
        r.e.events_mut().clear();
        attests(&mut r, &bob, &theirs);
        assert_eq!(kept_from(&r), [bob.id()], "{n}");
        assert!(r.e.events().contains(&Event::CommunityChanged), "{n}");
        // Also on the next connection.
        r.e.disconnected();
        assert_eq!(kept_from(&r), [bob.id()], "{n}");
    }
}

#[test]
fn hidden_removal_is_noticed_by_what_a_member_writes() {
    let (mut r, them) = four();
    let channel = r.channel;
    let group = grouped(&mut r, channel, &[channel], &them);
    let (by, bob) = (r.owner_key(), me_of(&them[1]));
    let theirs = r.e.log().last().unwrap().clone();
    r.write(&by, renames("Others"), None);
    let writes = |r: &mut Read, id: u64| {
        let text = pb::Text {
            body: "hello".into(),
            ..Default::default()
        };
        let content = pb::Content {
            kind: Some(pb::content::Kind::Text(text)),
        };
        let (device, head) = (them[1].device(), Some(theirs.clone()));
        let envelope = device.seal_in(&group, channel, content, head, r.e.now());
        let message = pb::StoredMessage {
            id,
            channel,
            server_time: r.e.now(),
            epoch: group.channel_epoch(channel).unwrap(),
            envelope: envelope.unwrap(),
            ..Default::default()
        };
        r.e.arrived(message, false);
    };
    after(&mut r, 11 * MINUTE);
    writes(&mut r, 1);
    assert!(r.e.kept_back_wakeup().is_some());
    after(&mut r, MENDS_SECONDS);
    writes(&mut r, 2);
    assert_eq!(kept_from(&r), [bob.id()]);
}

#[test]
fn slow_member_is_no_alarm() {
    let hour = 60 * MINUTE;
    // `says` what the member's app does once the removal is an hour old.
    let quiet = |case: &str, says: &dyn Fn(&mut Read, &Person, &Community)| {
        let (mut r, them) = four();
        let (by, bob) = (r.owner_key(), me_of(&them[1]));
        let theirs = r.log().clone();
        r.write(&by, renames("Others"), None);
        after(&mut r, hour);
        says(&mut r, &bob, &theirs);
        assert!(kept_from(&r).is_empty(), "{case}");
    };
    quiet("away for days", &|r, _, _| after(r, 72 * hour));
    quiet("named once as they left", &|r, bob, theirs| {
        attests(r, bob, theirs);
        after(r, 72 * hour);
    });
    quiet("slow to catch up", &|r, bob, theirs| {
        for _ in 0..4 {
            attests(r, bob, theirs);
            after(r, MINUTE / 2);
        }
        let now = r.log().clone();
        attests(r, bob, &now);
        after(r, hour);
        // What they said before comes late.
        attests(r, bob, theirs);
        after(r, hour);
        attests(r, bob, theirs);
    });
    quiet(
        "what the server had stored from before",
        &|r, bob, theirs| {
            let before = sign_attestation(bob.signer(), theirs, r.e.now() - 2 * hour);
            for _ in 0..3 {
                r.e.attestation_named(bob.id(), &before, true);
                after(r, hour);
            }
            assert!(sends(r).is_empty());
        },
    );
    // It lacks the removal itself, until it was given back.
    quiet("a server put back to a backup", &|r, bob, theirs| {
        attests(r, bob, theirs);
        r.e.seem_giving_back();
        for _ in 0..3 {
            after(r, hour);
            attests(r, bob, theirs);
        }
        r.e.restoring_disconnected();
        attests(r, bob, theirs);
        after(r, MINUTE);
        let now = r.log().clone();
        attests(r, bob, &now);
    });
}

/// An app lets an entry wait that brings steps dated ahead of its clock.
#[test]
fn slow_clock_is_no_alarm() {
    let (mut r, them) = four();
    let (by, bob) = (r.owner_key(), me_of(&them[1]));
    let theirs = r.log().clone();
    let mut who = me_of(&them[0]);
    who.at = r.e.now();
    let off = who.draft(&who.device, None, |d| d.remove(&who.device.public()));
    who.take(off);
    let steps = steps_for(r.log(), &who);
    r.write(&by, steps, None);
    for _ in 0..3 {
        after(&mut r, 15 * MINUTE);
        let slow = r.e.now() - 60 * MINUTE;
        attests_at(&mut r, &bob, &theirs, slow);
    }
    assert!(kept_from(&r).is_empty());
    // This device's own clock says nothing of it.
    for set_to in [-3600_i64, 3600] {
        let (mut r, them) = four();
        let bob = me_of(&them[1]);
        let theirs = r.log().clone();
        let (by, now) = (r.owner_key(), r.e.now());
        r.write(&by, renames("Others"), None);
        r.e.hear_server_clock(now.saturating_add_signed(set_to), now);
        attests(&mut r, &bob, &theirs);
        let sent = r.e.kept_back_wakeup().is_some();
        assert_eq!(sent, set_to > 0, "by the server's clock");
        assert!(kept_from(&r).is_empty());
    }
    // Once their clock says so, they have it too.
    for _ in 0..2 {
        after(&mut r, 60 * MINUTE);
        attests(&mut r, &bob, &theirs);
    }
    assert_eq!(kept_from(&r), [bob.id()]);
}

#[test]
fn hidden_removal_ends_when_mended() {
    for gone in [false, true] {
        let (mut r, them) = four();
        let (by, bob) = (r.owner_key(), me_of(&them[1]));
        let theirs = r.log().clone();
        r.write(&by, renames("Others"), None);
        for _ in 0..2 {
            after(&mut r, 11 * MINUTE);
            attests(&mut r, &bob, &theirs);
        }
        assert_eq!(kept_from(&r), [bob.id()]);
        // A head past it does as well, and later changes that take nothing
        // away don't count.
        r.write(&by, channel("more"), None);
        let mended = r.log().clone();
        r.write(&by, channel("still more"), None);
        r.e.events_mut().clear();
        if gone {
            let kick = pb::Kick {
                member: bob.id().to_vec(),
                ..Default::default()
            };
            r.write(&by, Change::Kick(kick), None);
        } else {
            attests(&mut r, &bob, &mended);
        }
        assert!(kept_from(&r).is_empty(), "{gone}");
        assert!(r.e.events().contains(&Event::CommunityChanged), "{gone}");
        for _ in 0..2 {
            after(&mut r, 11 * MINUTE);
            attests(&mut r, &bob, &theirs);
        }
        assert!(kept_from(&r).is_empty(), "{gone}");
    }
}

/// With changes every few minutes, the newest never gets old enough.
#[test]
fn hidden_removal_is_noticed_while_others_follow() {
    let (mut r, them) = four();
    let (by, bob) = (r.owner_key(), me_of(&them[1]));
    let theirs = r.log().clone();
    for n in 0..8 {
        r.write(&by, renames(&format!("Others {n}")), None);
        after(&mut r, 4 * MINUTE);
        attests(&mut r, &bob, &theirs);
    }
    assert_eq!(kept_from(&r), [bob.id()]);
}

/// What a member can do who names an old head on purpose: be named.
#[test]
fn a_member_brings_about_a_notice_of_themselves_alone() {
    let (mut r, them) = four();
    let (by, bob, eve) = (r.owner_key(), me_of(&them[1]), me_of(&them[2]));
    let theirs = r.log().clone();
    // A change of their own in place of the others'.
    let mut other = r.log().clone();
    let made_up = moose_core::community::sign_entry(
        eve.signer(),
        other.head_sequence + 1,
        Some(other.head_hash),
        r.e.now(),
        Change::SetNickname(pb::SetNickname {
            member: eve.id().to_vec(),
            nickname: "Eve".into(),
            ..Default::default()
        }),
    );
    other.apply(&made_up).unwrap();
    r.write(&by, renames("Others"), None);
    let as_bob = Person {
        device: SigningKey::from_seed(&eve.device.to_seed()),
        ..bob.clone()
    };
    for log in [&theirs, &other, &other] {
        after(&mut r, 11 * MINUTE);
        attests(&mut r, &as_bob, log);
        attests(&mut r, &eve, log);
    }
    assert_eq!(kept_from(&r), [eve.id()]);
}

#[test]
fn one_answers_an_old_head_though_many_see_it() {
    let (mut r, them) = four();
    let (by, bob) = (r.owner_key(), me_of(&them[1]));
    let theirs = r.log().clone();
    r.write(&by, renames("Others"), None);
    r.write(&by, renames("Yet others"), None);
    let missing = r.e.log()[theirs.head_sequence as usize + 1..].to_vec();
    assert_eq!(missing.len(), 2);
    after(&mut r, 11 * MINUTE);
    attests(&mut r, &bob, &theirs);
    assert!(r.e.kept_back_wakeup().is_some());
    let from = them[2].device().device_key();
    let delivery = |entries| pb::EntriesDelivery { entries };
    let now = r.e.now();
    // One that leaves out what comes first is of no use to them.
    let later = delivery(missing[1..].to_vec());
    r.e.entries_came(r.channel, (1, now), from, later);
    assert!(r.e.kept_back_wakeup().is_some());
    r.e.entries_came(r.channel, (2, now), from, delivery(missing.clone()));
    assert_eq!(r.e.kept_back_wakeup(), None);
    after(&mut r, MINUTE);
    assert!(sends(&mut r).is_empty());
    // An hour later they are sent them again, from where they are.
    after(&mut r, 60 * MINUTE);
    attests(&mut r, &bob, &theirs);
    after(&mut r, MINUTE / 2);
    let sent = sends(&mut r);
    let first = sent[0].first().and_then(|e| decode_entry(&e.body));
    assert_eq!(first.map(|e| e.sequence), Some(theirs.head_sequence + 1));
    assert_eq!(sent, [missing]);
}
