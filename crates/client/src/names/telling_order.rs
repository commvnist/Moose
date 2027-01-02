//! Which groups a key is told in, in which order, and what goes out for it.

use std::collections::BTreeSet;

use moose_core::encryption::Head;

use crate::names::names_keys::{Read, channel};
use crate::names::telling::Telling;
use crate::*;
use moose_core::names::{KeyId, NamesKeys};

/// The requests of one `take`, in order, a request for a group's commits with
/// its channel, without the log's attestations, and the events.
fn taken(r: &mut Read) -> (Vec<String>, Vec<Event>) {
    r.e.pump();
    let (frames, events) = r.e.take();
    let requests = frames
        .iter()
        .map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap())
        .filter_map(|f| f.request)
        .filter(|r| !matches!(r, Request::Attest(_) | Request::GetAttestations(_)))
        .map(|request| match request {
            Request::GetCommits(g) => commits(g.channel),
            other => {
                let named = format!("{other:?}");
                named.split('(').next().unwrap().to_owned()
            }
        })
        .collect();
    (requests, events)
}

fn commits(channel: Id) -> String {
    format!("commits of {channel}")
}

fn asked(channels: &[Id]) -> (Vec<String>, Vec<Event>) {
    (channels.iter().map(|&c| commits(c)).collect(), Vec::new())
}

/// Denies each of `who` the view of `channel`.
fn hide(r: &mut Read, channel: Id, who: &[&SigningKey]) {
    let by = r.owner_key();
    for who in who {
        let change = Change::SetOverwrite(pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Member(who.public().to_vec())),
            allow: 0,
            deny: Permissions::VIEW_CHANNEL.0,
        });
        r.write(&by, change, None);
    }
}

fn made(r: &mut Read, name: &str) -> Id {
    let by = r.owner_key();
    r.write(&by, channel(name), None);
    r.log().head_sequence
}

/// Sets what is being told, due at once.
fn tells(r: &mut Read, id: KeyId, told: &[Id]) {
    let saved = pb::NamesKeyTelling {
        key_id: id.to_vec(),
        told: told.to_vec(),
        newcomers: true,
    };
    let mut telling = Telling::of(&saved).unwrap();
    telling.at = Some(0);
    r.e.set_names_key_telling(Some(telling));
}

/// Gives `channel` a group that stands at the log's head.
fn group(r: &mut Read, channel: Id) {
    let head = Head {
        sequence: r.log().head_sequence,
        hash: r.log().head_hash,
    };
    let group = r.e.device().create_group(channel, 0, head).unwrap();
    *r.e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
}

fn queued(r: &Read, channel: Id) -> bool {
    let queue = r.e.outbox().queue(channel);
    queue.iter().any(|o| matches!(o, Outgoing::NamesKey))
}

fn waits(r: &Read) -> Option<BTreeSet<Id>> {
    r.e.names_key_telling().map(|t| t.waits.clone())
}

fn quiet(r: &mut Read) {
    let _ = taken(r);
    r.e.take_keep();
}

/// A community of the owner, bob, carol and dave, with a new key named after
/// the first, and channels of which `general` reaches bob, `x` carol and dave,
/// `y` bob, `z` dave, and the key's own channel nobody else.
struct Four {
    r: Read,
    id: KeyId,
    x: Id,
    y: Id,
}

fn four() -> Four {
    let mut r = Read::owned();
    let [bob, carol, dave] = [(); 3].map(|()| SigningKey::generate());
    for who in [&bob, &carol, &dave] {
        r.admit(who);
    }
    let general = r.channel;
    hide(&mut r, general, &[&carol, &dave]);
    let x = made(&mut r, "x");
    hide(&mut r, x, &[&bob]);
    let y = made(&mut r, "y");
    hide(&mut r, y, &[&carol, &dave]);
    let z = made(&mut r, "z");
    hide(&mut r, z, &[&bob, &carol]);
    r.step("plans");
    let plans = r.log().head_sequence;
    hide(&mut r, plans, &[&bob, &carol, &dave]);
    let id = r.log().names_key_newest.unwrap();
    quiet(&mut r);
    Four { r, id, x, y }
}

#[test]
fn the_largest_group_is_told_first_and_of_two_alike_the_one_with_the_lower_id() {
    let Four { mut r, id, x, .. } = four();
    let general = r.channel;
    tells(&mut r, id, &[]);
    r.e.telling_tick();
    assert_eq!(taken(&mut r), asked(&[x, general]));
    assert_eq!(r.e.take_keep(), Keep::Soon);
    assert_eq!(waits(&r), Some([general, x].into()));
    assert!(!queued(&r, x) && !queued(&r, general));
    assert_eq!(r.e.telling_wakeup(), None);
}

#[test]
fn a_group_this_device_is_in_goes_first_and_each_is_queued_as_it_is_synced() {
    let Four { mut r, id, x, y } = four();
    group(&mut r, y);
    quiet(&mut r);
    tells(&mut r, id, &[]);
    r.e.telling_tick();
    assert_eq!(taken(&mut r), asked(&[y, x]));
    assert_eq!(r.e.take_keep(), Keep::Soon);
    assert_eq!(waits(&r), Some([x, y].into()));
    assert!(queued(&r, y) && !queued(&r, x));

    // One told leaves the other waiting; the last one told ends it.
    r.e.told_names_key(y, id);
    assert_eq!(r.e.take_keep(), Keep::State);
    assert_eq!(waits(&r), Some([x].into()));
    assert_eq!(r.e.names_key_telling().unwrap().told, [y].into());
    r.e.told_names_key(x, id);
    assert_eq!(r.e.take_keep(), Keep::State);
    assert_eq!(waits(&r), None);
    assert_eq!(r.e.names_keys_told(), &BTreeSet::from([id]));
    assert_eq!(taken(&mut r), asked(&[]));
}

#[test]
fn a_refused_message_leaves_its_group_for_the_next_connection() {
    let Four { mut r, id, x, .. } = four();
    let general = r.channel;
    tells(&mut r, id, &[]);
    r.e.telling_tick();
    quiet(&mut r);
    r.e.names_key_untold(x);
    assert_eq!(waits(&r), Some([general].into()));
    assert_eq!(r.e.take_keep(), Keep::Nothing);
    assert_eq!(taken(&mut r), asked(&[]));
}

/// A key another member named is queued at once only where the group takes it;
/// elsewhere this device takes its turn once the group can.
#[test]
fn a_heard_key_takes_its_turn_in_the_groups_that_could_not_take_it() {
    let Four { mut r, x, y, .. } = four();
    let bob = SigningKey::generate();
    r.admit(&bob);
    let (key, step) = moose_core::names::next_step(
        Secrets::first(bob.to_seed()).newest(),
        r.log(),
        &NamesKeys::default(),
    );
    let change = Change::SetNickname(pb::SetNickname {
        member: bob.public().to_vec(),
        nickname: "Bobby".into(),
        ..Default::default()
    });
    r.write(&bob, change, Some(step));
    r.e.offer_names_key(key);
    let id = r.log().names_key_newest.unwrap();
    group(&mut r, y);
    quiet(&mut r);
    tells(&mut r, id, &[]);
    r.e.telling_tick();
    let general = r.channel;
    // Bob is in the general channel and in y alike: y, which this device is
    // in, is chosen.
    assert_eq!(taken(&mut r), asked(&[y, x]));
    assert!(queued(&r, y) && !queued(&r, x) && !queued(&r, general));
    assert_eq!(r.e.telling_wakeup(), None);

    group(&mut r, x);
    r.e.tell_in(x);
    assert!(!queued(&r, x));
    let at = r.e.telling_wakeup().expect("its turn is drawn");
    assert!((1..=10_000).contains(&(at - r.e.now_ms())));
    // Asked again, it keeps the turn it drew.
    r.e.tell_in(x);
    assert_eq!(r.e.telling_wakeup(), Some(at));
    r.e.set_time(at);
    quiet(&mut r);
    r.e.telling_tick();
    assert!(queued(&r, x));
    // The group is still being brought in step: it is to be looked at again,
    // and nothing is asked twice.
    assert!(r.e.slots_mut()[&x].again());
    assert_eq!(taken(&mut r), asked(&[]));
    assert_eq!(r.e.telling_wakeup(), None);
}

#[test]
fn a_key_everyone_has_is_done_with_and_the_next_goes_out_in_the_same_call() {
    let mut r = Read::owned();
    r.admit(&SigningKey::generate());
    r.step("one");
    let older = r.log().names_key_newest.unwrap();
    let one = r.log().head_sequence;
    r.step("two");
    let newer = r.log().names_key_newest.unwrap();
    let two = r.log().head_sequence;
    quiet(&mut r);
    let general = r.channel;
    tells(&mut r, newer, &[general, one, two]);
    r.e.telling_tick();
    assert_eq!(r.e.take_keep(), Keep::State);
    assert_eq!(r.e.names_keys_told(), &BTreeSet::from([newer]));
    assert_eq!(r.e.names_key_telling().unwrap().id, older);
    assert_eq!(waits(&r), Some([general].into()));
    assert_eq!(taken(&mut r), asked(&[general]));

    // Where there is nobody to tell, both are done with at once.
    let mut r = Read::owned();
    r.step("one");
    let older = r.log().names_key_newest.unwrap();
    r.step("two");
    let newer = r.log().names_key_newest.unwrap();
    quiet(&mut r);
    tells(&mut r, newer, &[]);
    r.e.telling_tick();
    assert_eq!(r.e.take_keep(), Keep::State);
    assert_eq!(r.e.names_keys_told(), &BTreeSet::from([older, newer]));
    assert_eq!(waits(&r), None);
    assert_eq!(taken(&mut r), asked(&[]));
}

#[test]
fn looking_is_planned_for_the_sooner_time_and_for_the_key_to_tell() {
    let mut r = Read::owned();
    r.admit(&SigningKey::generate());
    r.step("one");
    let id = r.log().names_key_newest.unwrap();
    r.e.set_names_key_telling(None);
    let now = r.e.now_ms();
    r.e.plan_telling(100);
    assert_eq!(r.e.telling_wakeup(), Some(now + 100));
    r.e.plan_telling(500);
    assert_eq!(r.e.telling_wakeup(), Some(now + 100));
    r.e.plan_telling(10);
    assert_eq!(r.e.telling_wakeup(), Some(now + 10));
    r.e.set_member(false);
    assert_eq!(r.e.telling_wakeup(), None);
    r.e.set_member(true);
    r.e.set_signed_in(false);
    assert_eq!(r.e.telling_wakeup(), None);
    r.e.set_signed_in(true);
    // Another key's telling gives way.
    let first = r.log().names_key_id.unwrap();
    let general = r.channel;
    tells(&mut r, first, &[general]);
    r.e.plan_telling(7);
    let telling = r.e.names_key_telling().unwrap();
    assert!(telling.id == id && telling.told.is_empty());
    assert_eq!(r.e.telling_wakeup(), Some(now + 7));
    r.e.names_keys_told_mut().insert(id);
    r.e.plan_telling(7);
    assert_eq!(waits(&r), None);
}

#[test]
fn a_heard_key_is_told_on_only_where_it_is_another_members_new_and_untold() {
    let mut r = Read::joined();
    let bob = SigningKey::generate();
    r.admit(&bob);
    let (key, step) = moose_core::names::next_step(
        Secrets::first(bob.to_seed()).newest(),
        r.log(),
        &NamesKeys::default(),
    );
    let change = Change::SetNickname(pb::SetNickname {
        member: bob.public().to_vec(),
        nickname: "Bobby".into(),
        ..Default::default()
    });
    r.write(&bob, change, Some(step));
    r.e.offer_names_key(key);
    let id = r.log().names_key_newest.unwrap();
    r.e.set_names_key_telling(None);
    quiet(&mut r);
    let start = r.e.now_ms();

    r.e.names_keys_told_mut().insert(id);
    r.e.heard_names_key(r.channel, id);
    assert_eq!(waits(&r), None);
    r.e.names_keys_told_mut().clear();

    r.e.set_time(start + 8 * 86_400_000);
    r.e.heard_names_key(r.channel, id);
    assert_eq!(waits(&r), None);
    r.e.set_time(start);

    quiet(&mut r);
    r.e.heard_names_key(r.channel, id);
    let telling = r.e.names_key_telling().unwrap();
    assert!(telling.id == id && telling.told == [r.channel].into());
    let at = r.e.telling_wakeup().unwrap();
    assert!((10_000..=60_000).contains(&(at - r.e.now_ms())));
    assert_eq!(r.e.take_keep(), Keep::State);
    assert_eq!(taken(&mut r), asked(&[]));
}

#[test]
fn what_was_told_where_is_saved_and_the_rest_of_a_telling_is_not() {
    let Four { mut r, id, x, .. } = four();
    let general = r.channel;
    tells(&mut r, id, &[x]);
    r.e.telling_tick();
    assert_eq!(waits(&r), Some([general].into()));
    let state = r.e.snapshot();
    let saved = pb::ClientState::decode(state.as_slice()).unwrap();
    let telling = pb::NamesKeyTelling {
        key_id: id.to_vec(),
        told: vec![x],
        newcomers: true,
    };
    assert_eq!(saved.names_key_telling, Some(telling));
    assert!(saved.names_key_told.is_empty());
    let mut restored = Engine::restore(&state, "chat.example").unwrap();
    let kept = restored.names_key_telling().unwrap();
    assert!(kept.waits.is_empty() && kept.at.is_none());
    let again = pb::ClientState::decode(restored.snapshot().as_slice()).unwrap();
    assert_eq!(again.names_key_telling, saved.names_key_telling);
    restored.names_keys_told_mut().insert(id);
    let told = pb::ClientState::decode(restored.snapshot().as_slice()).unwrap();
    assert_eq!(told.names_key_told, vec![id.to_vec()]);
}
