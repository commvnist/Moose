//! The chain of an account's steps, as others hand it over.

use moose_crypto::keys::{PublicKey, Purpose};
use moose_identity::chain::{AccountState, MAX_DEVICES, Offer, WayKind, step_hash};
use moose_proto::Message;
use moose_proto::v1::{AccountStep, Signed};

use crate::people;
use crate::reach::{reached, read};
use crate::records::Records;

/// A body to be signed by whoever it names, on the first chain.
pub const STEP: u8 = 0;
/// The same on the second chain, which parts from the first where the two
/// differ.
pub const OTHER: u8 = 1;
/// A `Signed` as it is, offered to the first chain.
pub const SIGNED: u8 = 2;
const KINDS: u8 = 3;

fn body(signed: &Signed) -> AccountStep {
    AccountStep::decode(signed.body.as_slice()).expect("it was read")
}

/// The devices that one which stayed took off: each by a renewal.
pub fn taken_off(state: &AccountState) -> Vec<PublicKey> {
    let steps = state.steps().iter().map(|signed| body(signed));
    let renewals = steps.filter(|step| step.secrets.is_some());
    let removed = renewals.flat_map(|step| step.remove);
    removed
        .map(|key| PublicKey::from_bytes(&key).expect("it was listed"))
        .collect()
}

/// `after` is what `before` became by steps others offered: it goes on from
/// there or takes its place, and no device that was taken off is back.
pub fn moved(before: &AccountState, after: &AccountState) {
    match before.offer_all(after) {
        Ok(Offer::Known) => {
            assert_eq!(before.head(), after.head(), "an account went back");
        }
        Ok(Offer::Newer(next) | Offer::Replaces(next)) => {
            assert_eq!(next.head(), after.head());
        }
        other => panic!("an account went another way: {other:?}"),
    }
    for device in taken_off(before) {
        assert!(
            after.device(&device).is_none(),
            "a device taken off is back"
        );
    }
}

/// Each record is one more step of one of two chains.
pub fn chain(data: &[u8]) {
    let mut chains: [Option<AccountState>; 2] = [None, None];
    for (tag, bytes) in Records(data).take(24) {
        let kind = tag % KINDS;
        if kind == SIGNED {
            let signed = Signed::decode(bytes).unwrap_or_default();
            let begun = read("read as it is", AccountState::begin(&signed));
            match &chains[0] {
                Some(state) => {
                    if let Ok(after) = state.apply(&signed) {
                        follows(state, &after, &signed);
                        reached("taken as it is");
                    }
                    let _ = state.offer(&[signed]);
                }
                None => chains[0] = begun.ok(),
            }
            continue;
        }
        let at = usize::from(kind == OTHER);
        let Some(signed) = people::step(bytes, chains[at].as_ref()) else {
            continue;
        };
        let after = match &chains[at] {
            None => read("begun", AccountState::begin(&signed)),
            Some(before) => {
                let after = before.apply(&signed);
                if let Ok(after) = &after {
                    follows(before, after, &signed);
                }
                after
            }
        };
        let Ok(after) = after else { continue };
        chains[at] = Some(after);
    }
    if let [Some(one), Some(other)] = &chains {
        meet(one, other);
    }
}

/// Two who hold another chain each are shown the other's.
fn meet(one: &AccountState, other: &AccountState) {
    let common = one.steps().iter().zip(other.steps());
    let common = common.take_while(|(a, b)| a.body == b.body).count();
    let renewed = |state: &AccountState| {
        let after = &state.steps()[common..];
        after.iter().any(|s| body(s).secrets.is_some())
    };
    for (held, offered) in [(one, other), (other, one)] {
        let offer = held.offer(&offered.signed());
        assert_eq!(held.offer_all(offered), offer);
        // Without the steps both have it is the same offer.
        if common > 0 {
            assert_eq!(held.offer(&offered.signed_after(common)), offer);
        }
        let Ok(offer) = offer else {
            assert_eq!(common, 0, "a chain that stands was refused");
            continue;
        };
        assert!(common > 0, "a chain that begins otherwise was taken");
        let (goes_on, parted) = (common < offered.steps().len(), common < held.steps().len());
        // Whoever holds either ends with the one that was renewed after the
        // parting, if one alone was.
        let wins = renewed(offered) && !renewed(held);
        match offer {
            Offer::Known => assert!(!goes_on),
            Offer::Newer(taken) => {
                reached("newer");
                assert!(goes_on && !parted);
                assert_eq!(taken.head(), offered.head());
                assert_eq!(taken.devices(), offered.devices());
                moved(held, &taken);
            }
            Offer::Replaces(taken) => {
                reached("replaces");
                assert!(goes_on && parted && wins, "the wrong chain won");
                // The steps both have are kept as they were held, so only a
                // signature may differ.
                assert_eq!(taken.head(), offered.head());
                assert_eq!(taken.devices(), offered.devices());
                moved(held, &taken);
            }
            Offer::Parted => {
                reached("parted");
                assert!(goes_on && parted && !wins, "the right chain lost");
            }
        }
    }
}

/// What every step that counts has to keep.
fn follows(before: &AccountState, after: &AccountState, signed: &Signed) {
    reached("step");
    assert_eq!(after.number(), before.number() + 1);
    assert_eq!(*after.head(), step_hash(&signed.body));
    assert!(after.reaches(before.number(), before.head()));
    assert!(after.made_at() >= before.made_at());
    assert!(after.devices().len() <= MAX_DEVICES);
    assert_eq!(after.is_bot(), before.is_bot());
    let at = after.made_at();
    let ways = [WayKind::Password, WayKind::Recovery];
    let way = |state: &AccountState, kind| state.way(kind, at);
    for kind in ways {
        let key = way(after, kind);
        assert_eq!(key.is_none(), after.is_bot());
        assert_eq!(key.and_then(|k| after.which_way(&k, at)), key.map(|_| kind));
    }
    let renewed = after.secrets() != before.secrets();
    let password = way(after, WayKind::Password) != way(before, WayKind::Password);
    assert_eq!(renewed, password, "half a renewal");
    let recovery = way(after, WayKind::Recovery) != way(before, WayKind::Recovery);
    let step = body(signed);
    let listed = before.devices().keys();
    let gone: Vec<_> = listed.filter(|k| after.device(k).is_none()).collect();
    if recovery || !gone.is_empty() && gone.iter().any(|k| k.as_bytes()[..] != step.signer) {
        assert!(renewed, "a device left without a renewal");
    }
    for device in gone {
        assert!(after.was_device(device));
        assert_eq!(after.removed_at(device), Some(at));
    }
    if renewed {
        reached("renewed");
        assert!(!signed.second.is_empty(), "a device renewed alone");
        assert!(!after.owes_renewal());
    }
    // One that left stays away, however it went.
    for device in before.devices_ever().filter(|k| before.device(k).is_none()) {
        assert!(after.device(device).is_none(), "a device that left is back");
        assert!(after.was_device(device));
    }
    for device in after.devices_ever() {
        let others = after.let_in_by(device);
        assert!(!others.contains(device));
        assert!(others.iter().all(|k| after.device(k).is_some()));
    }
    // The new device agreed to this account and no other.
    for device in after
        .devices()
        .keys()
        .filter(|k| before.device(k).is_none())
    {
        let agreed = Signed {
            body: [after.account().to_vec(), device.to_vec()].concat(),
            signature: step.add[0].consent.clone(),
            second: Vec::new(),
        };
        assert!(device.verify(Purpose::DeviceConsent, &agreed).is_ok());
    }
    let steps = after.signed();
    assert_eq!(before.offer(&steps), Ok(Offer::Newer(after.clone())));
    assert_eq!(after.offer(&before.signed()), Ok(Offer::Known));
    assert_eq!(AccountState::replay(&steps).as_ref(), Ok(after));
}
