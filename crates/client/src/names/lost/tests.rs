//! When names may be written anew, by what names are lent and no engine.

use moose_core::keys::SigningKey;
use moose_core::testing::Person;
use moose_e2ee::encryption::{GroupMode, ReaderTracker};

use super::*;
use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::out::Clock;
use crate::session::Session;
use crate::signing::sign_entry;

#[test]
fn an_only_member_gives_names_up_by_what_the_engine_found() {
    let owner = Person::new();
    let (me, device) = (owner.id(), owner.device.public());
    let (_, id) = names::new_key(owner.secrets.newest());
    let found = Change::Found(pb::Found {
        name: "Friends".into(),
        steps: owner.state.signed(),
        names_key_id: id.to_vec(),
        ..Default::default()
    });
    let log = vec![sign_entry(&owner, 0, None, 1_000, found)];
    let (community, _) = Community::found(&log[0]).unwrap();
    let replay = Replay {
        log,
        community: Some(community),
        tracker: ReaderTracker::with_history(),
        log_moved: false,
    };
    let (layout, session) = (Layout::new(GroupMode::PerChannel), Session::default());
    let around = |account| Around {
        secrets: &owner.secrets,
        account,
        session: &session,
        seen: Seen {
            layout: &layout,
            replay: &replay,
            me,
            device,
            now: 1_000,
        },
        clock: Clock::default(),
    };
    let here = around(&owner.state);
    let standing = |read_all, alone| Standing { read_all, alone };
    // It holds none of the keys.
    let mut names = Names::default();
    let wanted = names.wants_standing(here.community(), me);
    assert!(wanted.read_all && wanted.alone);
    let stranger = SigningKey::generate().public();
    assert!(!names.wants_standing(here.community(), stranger).alone);

    let change = Change::SetNickname(pb::SetNickname {
        member: me.to_vec(),
        nickname: "Bee".into(),
        ..Default::default()
    });
    let behind = standing(false, false);
    assert!(!names.names_lost(&here, behind) && !names.may_name_anew(&here, behind));
    assert!(!names.may_start_over(&here, behind, &change));
    assert_eq!(names.no_names_key(&here, behind), NOT_YET);

    let alone = standing(false, true);
    assert!(names.names_lost(&here, alone));
    assert!(names.may_start_over(&here, alone, &change));

    // Having read all is not enough for a change that nobody said it of.
    let read = standing(true, false);
    assert!(names.may_name_anew(&here, read));
    assert!(!names.may_start_over(&here, read, &change));
    assert_eq!(names.no_names_key(&here, read), OR_ANEW);
    names.anew.push(change.clone());
    assert!(names.may_start_over(&here, read, &change));
    assert!(!names.may_start_over(&here, behind, &change));

    // Another device that no log lists yet counts.
    let mut two = owner.clone();
    two.add_device();
    assert!(!names.names_lost(&around(&two.state), alone));
}
