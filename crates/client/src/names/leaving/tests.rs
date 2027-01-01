//! When this app names a key after someone left, by what names are lent and no
//! engine.

use moose_core::names::NamesKeys;
use moose_proto::v1::{self as pb, community_entry::Change};

use super::*;
use crate::names::place::Place;

#[test]
fn a_new_key_is_named_after_a_wait_by_a_member_who_does_not_appear_offline() {
    let mut place = Place::new();
    let (bob, carol) = (place.admit(), place.admit());
    place.channel(&[&bob, &carol], &[bob.public(), carol.public()]);
    let mut names = Names::default();
    names.set_names_keys(NamesKeys::of(place.community(), [place.first]));
    let now = Place::clock().now_ms;
    names.plan_names_key(&place.around(now), Some(false));
    assert_eq!(names.names_key_due_at, None, "nothing is due");

    place.write(&bob, Change::Leave(pb::Leave {}));
    // Not where the entry would show that the member is here.
    names.plan_names_key(&place.around(now), Some(true));
    assert_eq!(names.names_key_due_at, None);
    names.plan_names_key(&place.around(now), Some(false));
    let at = names.names_key_due_at.expect("one is due");
    assert!((now + LEAST_MS..now + LEAST_MS + WINDOW_MS.0).contains(&at));
    names.plan_names_key(&place.around(now + 1), Some(false));
    assert_eq!(names.names_key_due_at, Some(at), "drawn once");

    let mut out = Out::default();
    let early = names.names_key_due_tick(&place.around(at - 1), &mut out, Some(false));
    assert!(matches!(early, ToSubmit::Nothing));
    assert!(out.requests.changes().is_empty());
    let due = names.names_key_due_tick(&place.around(at), &mut out, Some(false));
    assert!(matches!(due, ToSubmit::Change));
    assert_eq!(out.requests.changes().len(), 1);
    assert_eq!(names.names_key_due_at, None);

    // Where it isn't known yet whether they appear offline, it is drawn again.
    names.plan_names_key(&place.around(now), None);
    let at = names.names_key_due_at.unwrap();
    let mut out = Out::default();
    let unknown = names.names_key_due_tick(&place.around(at), &mut out, None);
    assert!(matches!(unknown, ToSubmit::Nothing));
    assert!(names.names_key_due_at.is_some_and(|next| next > at));

    place.session.set_signed_in(false);
    names.plan_names_key(&place.around(now), Some(false));
    assert_eq!(names.names_key_due_at, None);
}
