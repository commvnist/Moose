//! Which steps gain by their date, by the rules alone.

use moose_core::recovery::RecoveryKey;
use moose_core::testing::Person;
use moose_crypto::keys::SigningKey;

use super::*;
use crate::db::Lost;

const DAY: u64 = 24 * 60 * 60;
const NOW: u64 = 1_800_000_000;

fn same(key: &SigningKey) -> SigningKey {
    SigningKey::from_seed(&key.to_seed())
}

/// Who holds a device and the password brings a recovery key of their own. Were
/// it dated a week back, it would count at once and the person's no more.
#[test]
fn a_recovery_key_that_the_password_brings_gains_by_its_date() {
    let mut ada = Person::at(NOW - 20 * DAY);
    let before = ada.state.steps().len();
    for (ago, gains) in [
        (0, false),
        (DAY - 1, false),
        (2 * DAY, true),
        (8 * DAY, true),
    ] {
        let mut thief = ada.clone();
        thief.at = NOW - ago;
        let (way, theirs) = (same(&ada.password), RecoveryKey::generate());
        thief.renew_by(&way, |draft| draft.recovery(&theirs.signing_key()));
        let counts = thief.state.which_way(&theirs.signing_key().public(), NOW);
        assert_eq!(counts.is_some(), ago > 7 * DAY, "{ago}");
        let hanging = hang_on_dates(&thief.state, before, NOW).unwrap();
        assert_eq!(
            hanging,
            if gains { vec![thief.at] } else { vec![] },
            "{ago}"
        );
        let whole = hang_on_dates(&thief.state, 0, NOW).unwrap();
        assert!(whole.is_empty(), "a whole account that isn't here");
    }
    // By the one that counts, nothing waits.
    ada.at = NOW - 8 * DAY;
    let (way, new) = (ada.recovery.signing_key(), RecoveryKey::generate());
    ada.renew_by(&way, |draft| draft.recovery(&new.signing_key()));
    assert!(
        hang_on_dates(&ada.state, before, ada.at)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_old_recovery_key_gains_by_its_date() {
    let mut ada = Person::at(NOW - 20 * DAY);
    ada.at = NOW - 9 * DAY;
    let (way, old, new) = (
        same(&ada.password),
        ada.recovery.signing_key(),
        RecoveryKey::generate(),
    );
    ada.renew_by(&way, |draft| draft.recovery(&new.signing_key()));
    let before = ada.state.steps().len();
    ada.at = NOW - 3 * DAY;
    ada.renew_by(&old, |draft| draft);
    assert_eq!(
        hang_on_dates(&ada.state, before, NOW).unwrap(),
        vec![ada.at]
    );
    assert!(
        hang_on_dates(&ada.state, before, ada.at)
            .unwrap()
            .is_empty()
    );
}

/// Nobody's word brings a step that the restore can't have lost.
#[test]
fn a_restore_lost_what_came_after_its_backup() {
    let lost = Lost {
        since: Some(NOW - 2 * DAY),
        until: NOW - DAY,
    };
    for (ago, has) in [
        (3 * DAY, false),
        (2 * DAY + 60, true),
        (36 * 3600, true),
        (3600, false),
    ] {
        assert_eq!(lost.has(NOW - ago), has, "{ago}");
    }
    let unknown = Lost {
        since: None,
        ..lost
    };
    assert!(unknown.has(1) && !unknown.has(NOW));
}

/// A stolen device that lets in as many as an account holds keeps nobody from
/// taking them off: the recovery key does it at a new device in one step.
#[test]
fn a_full_list_keeps_no_way_out() {
    let mut ada = Person::at(NOW);
    let (way, mut thief) = (same(&ada.password), ada.clone());
    while thief.state.devices().len() < moose_identity::chain::MAX_DEVICES {
        thief.add_device();
    }
    assert!(check_pace(&thief.state, 1, NOW).is_ok());
    ada.state = thief.state.clone();
    let others: Vec<_> = ada.state.devices().keys().copied().collect();
    let more = SigningKey::generate();
    let by_password = ada.draft(&more, Some(&way), |draft| {
        moose_core::testing::adding(draft, &more, "phone", &ada.secrets)
    });
    let full = ada.state.apply(&by_password).unwrap_err();
    assert!(matches!(full, StepError::TooManyDevices), "{full:?}");
    let mine = ada.device.public();
    let off: Vec<_> = others.into_iter().filter(|d| *d != mine).collect();
    ada.renew(&off);
    assert_eq!(ada.state.devices().len(), 1);
    ada.state = thief.state;
    ada.come_back();
    assert_eq!(ada.state.devices().len(), 1, "at a new device");
}
