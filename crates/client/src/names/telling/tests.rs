//! Where a key is told, by what names are lent, what is found of the groups,
//! and no engine.

use std::collections::BTreeSet;

use moose_core::names::KeyId;

use super::*;
use crate::names::place::Place;

/// A group that doesn't take the key, as this device found it.
fn taker(slot: Id, may_move: bool, inside: bool) -> Taker {
    Taker {
        slot,
        takes: false,
        may_move,
        inside,
    }
}

/// Bob reads `first` and `third`, carol `second`; the owner's first key is
/// being told.
fn told_in(place: &mut Place) -> (Names, KeyId, [Id; 3]) {
    let (bob, carol) = (place.admit(), place.admit());
    let members = [&bob, &carol];
    let first = place.channel(&members, &[bob.public()]);
    let second = place.channel(&members, &[carol.public()]);
    let third = place.channel(&members, &[bob.public()]);
    let id = place.community().names_key_id.unwrap();
    (told_in_again(place).0, id, [first, second, third])
}

fn chosen(names: &mut Names, place: &Place, takers: &[Taker]) -> Vec<Id> {
    let around = place.around(Place::clock().now_ms);
    match names.tell_names_key(&around, &mut Out::default(), takers) {
        Tells::In(slots) => slots,
        Tells::Done => panic!("somebody may lack it"),
    }
}

#[test]
fn a_key_is_told_in_as_few_groups_as_reach_everyone_and_best_in_one_at_hand() {
    let mut place = Place::new();
    let (mut names, _, [first, second, third]) = told_in(&mut place);
    let mut takers = [first, second, third].map(|slot| taker(slot, true, false));
    assert_eq!(chosen(&mut names, &place, &takers), [first, second]);
    assert_eq!(
        names.telling_waits().collect::<BTreeSet<_>>(),
        [first, second].into()
    );

    let (mut names, ..) = told_in_again(&mut place);
    takers[2].inside = true;
    assert_eq!(chosen(&mut names, &place, &takers), [third, second]);

    // One that can't take it is chosen only for whom no other reaches.
    let (mut names, ..) = told_in_again(&mut place);
    takers = [
        taker(first, false, true),
        taker(second, true, false),
        taker(third, true, false),
    ];
    assert_eq!(chosen(&mut names, &place, &takers), [second, third]);
    let (mut names, ..) = told_in_again(&mut place);
    assert_eq!(chosen(&mut names, &place, &takers[..2]), [second, first]);
}

/// The same key told anew in the same place.
fn told_in_again(place: &mut Place) -> (Names, KeyId) {
    let id = place.community().names_key_id.unwrap();
    let mut names = Names::default();
    assert!(names.names_keys.learn(place.community(), place.first));
    names.names_key_telling = Some(Telling::new(id));
    (names, id)
}

#[test]
fn a_key_that_reached_everyone_is_done_with_and_a_turn_is_drawn_once() {
    let mut place = Place::new();
    let (mut names, id, [first, second, third]) = told_in(&mut place);
    let telling = names.names_key_telling.as_mut().unwrap();
    telling.turns.insert(first, 0);
    telling.waits.insert(first);
    assert!(names.is_to_tell(first) && !names.is_to_tell(second));
    assert!(!names.turn_has_come(first, 5_000));
    let at = names.names_key_telling.as_ref().unwrap().turns[&first];
    assert!((5_001..=5_000 + TURN_MS).contains(&at));
    assert!(!names.turn_has_come(first, 9_000));
    assert_eq!(names.names_key_telling.as_ref().unwrap().turns[&first], at);
    assert!(names.turn_has_come(third, 5_000));

    let telling = names.names_key_telling.as_mut().unwrap();
    telling.told = [first, second].into();
    telling.waits.clear();
    let around = place.around(Place::clock().now_ms);
    let mut out = Out::default();
    let tells = names.tell_names_key(&around, &mut out, &[]);
    assert!(matches!(tells, Tells::Done));
    assert_eq!(names.names_keys_told, [id].into());
    assert!(names.names_key_telling.is_none());
    assert_eq!(out.take_keep(), Keep::State);
}
