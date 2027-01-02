//! When names may be written anew, by what names are lent and no engine.

use moose_core::address::Address;
use moose_core::community::first_device;
use moose_core::identity::{DocumentContent, RecoveryKey, issue_device_certificate, sign_document};
use moose_core::keys::SigningKey;
use moose_core::secrets::Secrets;
use moose_e2ee::encryption::{GroupMode, ReaderTracker};
use moose_proto::v1::Signed;

use super::*;
use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::out::Clock;
use crate::session::Session;
use crate::signing::sign_entry;

/// `owner`'s document, listing `devices`.
fn document(owner: &SigningKey, devices: &[PublicKey]) -> Signed {
    let listed = devices.iter();
    let certificates = listed.map(|&d| issue_device_certificate(owner, d, "Laptop", 1));
    sign_document(
        owner,
        &DocumentContent {
            recovery: RecoveryKey::generate().public(),
            address: Address::parse("someone@home.example").unwrap(),
            display_name: "Someone".into(),
            devices: certificates.collect(),
            revoked: vec![],
            version: 1,
        },
    )
}

#[test]
fn an_only_member_gives_names_up_by_what_the_engine_found() {
    let owner = SigningKey::generate();
    let (me, device) = (owner.public(), first_device(&owner).public());
    let listed = document(&owner, &[device]);
    let (_, id) = names::new_key(Secrets::first(owner.to_seed()).newest());
    let found = Change::Found(pb::Found {
        name: "Friends".into(),
        owner_document: Some(listed.clone()),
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
    let secrets = Secrets::first(owner.to_seed());
    let around = |document| Around {
        secrets: &secrets,
        document,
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
    let here = around(&listed);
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

    // Another device that only this one's document lists yet counts.
    let two = document(&owner, &[device, SigningKey::generate().public()]);
    assert!(!names.names_lost(&around(&two), alone));
}
