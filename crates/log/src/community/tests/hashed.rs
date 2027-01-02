//! Names that entries hold as a hash alone: who may see them, and which of
//! those brought are taken.

use super::*;
use crate::community::hashed::{check_brought, hashes_of};
use crate::names::{Field, hash_of};

/// A name, as if sealed.
fn sealed(of: u8) -> Vec<u8> {
    vec![of; 76]
}

fn hash(of: u8) -> Vec<u8> {
    hash_of(&sealed(of)).to_vec()
}

fn named_channel(of: u8, category: Id) -> PbChange {
    let PbChange::CreateChannel(mut c) = channel("…", category) else {
        unreachable!()
    };
    c.name_hash = hash(of);
    PbChange::CreateChannel(c)
}

fn category(of: u8) -> PbChange {
    PbChange::CreateCategory(pb::CreateCategory {
        name: "…".into(),
        name_hash: hash(of),
        ..Default::default()
    })
}

fn sight(target: pb::set_overwrite::Target, who: Option<&Person>) -> PbChange {
    use pb::set_overwrite::Subject::{Member, Role};
    let view = Permissions::VIEW_CHANNEL.0;
    let (subject, allow, deny) = match who {
        Some(who) => (Member(who.id().to_vec()), view, 0),
        None => (Role(EVERYONE), 0, view),
    };
    PbChange::SetOverwrite(pb::SetOverwrite {
        target: Some(target),
        subject: Some(subject),
        allow,
        deny,
    })
}

#[test]
fn a_channels_name_is_for_who_sees_it_and_a_categorys_for_who_sees_one_in_it() {
    use pb::set_overwrite::Target::{Category, Channel};
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &bob);
    log.admit(&owner, &carol);
    let board = log.by(&owner, category(1)).sequence;
    log.by(&owner, sight(Category(board), None));
    let salaries = log.by(&owner, named_channel(2, board)).sequence;
    let may = |log: &Log, who: &Person| {
        let who = who.id();
        [board, salaries].map(|place| log.state.may_read_names(&who, place))
    };
    assert_eq!(may(&log, &owner), [true, true]);
    assert_eq!(may(&log, &bob), [false, false]);
    log.by(&owner, sight(Channel(salaries), Some(&bob)));
    assert_eq!(may(&log, &bob), [true, true]);
    assert_eq!(may(&log, &carol), [false, false]);
    // Moved out, it takes the category's name from Bob.
    log.by(
        &owner,
        PbChange::EditChannel(pb::EditChannel {
            channel: salaries,
            category: Some(0),
            ..Default::default()
        }),
    );
    assert_eq!(may(&log, &bob), [false, true]);
    // Whoever may add channels to a category has to know which it is.
    let keeper = role("Keepers", Permissions::MANAGE_CHANNELS);
    let keeper = log.by(&owner, keeper).sequence;
    log.by(&owner, set_roles(&carol, &[keeper]));
    assert_eq!(may(&log, &carol), [true, false]);
    // What is at no place, or of nobody here, is for nobody.
    assert!(!log.state.may_read_names(&owner.id(), 9_999));
    assert!(!log.state.may_read_names(&Person::new().id(), board));
}

#[test]
fn a_reason_is_for_who_opens_the_audit_log_and_a_bans_also_for_who_lifts_it() {
    let (owner, bob, carol) = (Person::new(), Person::new(), Person::new());
    let (dave, eve) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    for person in [&bob, &carol, &dave, &eve] {
        log.admit(&owner, person);
    }
    for (who, may) in [
        (&bob, Permissions::BAN_MEMBERS),
        (&carol, Permissions::VIEW_AUDIT_LOG),
    ] {
        let role = log.by(&owner, role("May", may)).sequence;
        log.by(&owner, set_roles(who, &[role]));
    }
    let kicked = log
        .by(
            &owner,
            PbChange::Kick(pb::Kick {
                member: eve.id().to_vec(),
                reason: "…".into(),
                reason_hash: hash(1),
            }),
        )
        .sequence;
    let banned = |of| {
        PbChange::Ban(pb::Ban {
            member: eve.id().to_vec(),
            reason: "…".into(),
            reason_hash: hash(of),
            suspend: false,
        })
    };
    let ban = log.by(&owner, banned(2)).sequence;
    let may = |who: &Person| [kicked, ban].map(|at| log.state.may_read_names(&who.id(), at));
    assert_eq!(may(&owner), [true, true]);
    assert_eq!(may(&bob), [false, true]);
    assert_eq!(may(&carol), [true, true]);
    assert_eq!(may(&dave), [false, false]);
    // A ban's goes with it, and that of a removal stays.
    log.by(
        &owner,
        PbChange::Unban(pb::Unban {
            member: eve.id().to_vec(),
        }),
    );
    assert!(log.state.hashes_at(ban).is_empty());
    assert_eq!(log.state.hashes_at(kicked).len(), 1);
}

#[test]
fn a_name_brought_has_to_be_the_one_signed_for() {
    let change = named_channel(1, 0);
    let held = hashes_of(&change, 7).unwrap();
    assert_eq!(held.0, 7);
    assert_eq!(held.1[0].0, Field::ChannelName);
    let taken = check_brought(&change, 7, &[sealed(1)]).unwrap();
    assert_eq!(taken[0].hash.to_vec(), hash(1));
    for wrong in [vec![sealed(2)], vec![sealed(1), sealed(2)], vec![vec![]]] {
        assert!(check_brought(&change, 7, &wrong).is_err(), "{wrong:?}");
    }
    assert!(check_brought(&PbChange::Leave(pb::Leave {}), 7, &[sealed(1)]).is_err());
    // One longer than a name is, whose hash was signed.
    let long = vec![1; 100_000];
    let PbChange::CreateChannel(mut c) = change.clone() else {
        unreachable!()
    };
    c.name_hash = hash_of(&long).to_vec();
    assert!(check_brought(&PbChange::CreateChannel(c), 7, &[long]).is_err());
}

#[test]
fn a_hash_written_into_another_place_lacks_its_name_there() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    let first = log.by(&owner, named_channel(1, 0)).sequence;
    let edit = |channel| {
        PbChange::EditChannel(pb::EditChannel {
            channel,
            name: Some("⋯".into()),
            name_hash: Some(hash(1)),
            ..Default::default()
        })
    };
    let other = log.by(&owner, named_channel(2, 0)).sequence;
    let lacks = |change: &PbChange| log.state.lacks_name(change, 99, &[]);
    assert!(!lacks(&edit(first)), "it stands there");
    assert!(lacks(&edit(other)));
    let brought = check_brought(&edit(other), 99, &[sealed(1)]).unwrap();
    assert!(!log.state.lacks_name(&edit(other), 99, &brought));
}

#[test]
fn a_field_for_a_hash_holds_one_or_nothing() {
    let owner = Person::new();
    let mut log = Log::found(&owner);
    for length in [1, 31, 33, 76] {
        let PbChange::CreateChannel(mut c) = channel("…", 0) else {
            unreachable!()
        };
        c.name_hash = vec![1; length];
        let made = log.try_by(&owner, PbChange::CreateChannel(c));
        assert!(made.is_err(), "{length}");
    }
}
