//! The chain of an account's steps, as others hand it over.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use moose_crypto::keys::{PublicKey, Purpose, SigningKey};
use moose_identity::chain::{
    AccountState, MAX_DEVICES, Offer, WayKind, consent, step_hash, way_proof,
};
use moose_proto::Message;
use moose_proto::v1::{AccountStep, Signed};

use crate::people::people;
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

/// Every key an input may name, by its public half.
fn holders() -> &'static BTreeMap<Vec<u8>, SigningKey> {
    static HOLDERS: OnceLock<BTreeMap<Vec<u8>, SigningKey>> = OnceLock::new();
    HOLDERS.get_or_init(|| {
        let all = people().iter().flat_map(|p| {
            let same = |key: &SigningKey| SigningKey::from_seed(&key.to_seed());
            [
                same(&p.key),
                same(&p.device),
                p.recovery.signing_key(),
                p.next_recovery.signing_key(),
            ]
        });
        all.map(|key| (key.public().to_vec(), key)).collect()
    })
}

/// The step in `body` as its signers would send it: what an input can't hold,
/// its place in the chain and the signatures, is filled in where it is empty.
fn sign(body: &[u8], before: Option<&AccountState>) -> Option<Signed> {
    let mut step = AccountStep::decode(body).ok()?;
    if let Some(before) = before
        && step.previous.is_empty()
    {
        step.previous = before.head().to_vec();
        step.number = before.number() + 1;
    }
    if let Ok(account) = PublicKey::from_bytes(&step.account) {
        for add in step.add.iter_mut().filter(|add| add.consent.is_empty()) {
            if let Some(key) = holders().get(&add.key) {
                add.consent = consent(&account, key);
            }
        }
        for (way, kind) in [
            (&mut step.password, WayKind::Password),
            (&mut step.recovery, WayKind::Recovery),
        ] {
            if let Some(way) = way
                && way.proof.is_empty()
                && let Some(key) = holders().get(&way.key)
            {
                way.proof = way_proof(&account, kind, step.number, &step.previous, key);
            }
        }
    }
    let signer = holders().get(&step.signer)?;
    let signed = signer.sign(Purpose::AccountStep, step.encode_to_vec());
    match holders().get(&step.approver) {
        Some(way) => way.sign_second(Purpose::AccountStep, signed),
        None => Some(signed),
    }
}

fn whole(state: &AccountState) -> Vec<Signed> {
    state.steps().iter().map(|s| Signed::clone(s)).collect()
}

/// Each record is one more step of one of two chains.
pub fn chain(data: &[u8]) {
    let mut chains: [Option<AccountState>; 2] = [None, None];
    for (tag, bytes) in Records(data).take(24) {
        let kind = tag % KINDS;
        if kind == SIGNED {
            let signed = Signed::decode(bytes).unwrap_or_default();
            let _ = AccountState::begin(&signed);
            if let Some(state) = &chains[0] {
                let _ = state.apply(&signed);
                let _ = state.offer(&[signed]);
            }
            continue;
        }
        let at = usize::from(kind == OTHER);
        let Some(signed) = sign(bytes, chains[at].as_ref()) else {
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
    let [Some(one), Some(other)] = &chains else {
        return;
    };
    let (a, b) = (one.offer(&whole(other)), other.offer(&whole(one)));
    let replaces = |offer: &Result<Offer, _>| matches!(offer, Ok(Offer::Replaces(_)));
    assert!(!(replaces(&a) && replaces(&b)), "each takes the other's");
    for (offer, offered) in [(a, other), (b, one)] {
        match offer {
            Ok(Offer::Newer(taken)) => {
                reached("newer");
                assert_eq!(taken, *offered);
            }
            Ok(Offer::Replaces(taken)) => {
                reached("replaces");
                // The steps both have are kept as they were held, so only a
                // signature may differ.
                assert_eq!(taken.head(), offered.head());
                assert_eq!(taken.devices(), offered.devices());
            }
            Ok(Offer::Parted) => reached("parted"),
            _ => {}
        }
    }
}

/// What every step that counts has to keep.
fn follows(before: &AccountState, after: &AccountState, signed: &Signed) {
    reached("step");
    assert_eq!(after.number(), before.number() + 1);
    assert_eq!(*after.head(), step_hash(&signed.body));
    assert!(after.made_at() >= before.made_at());
    assert!(after.devices().len() <= MAX_DEVICES);
    let at = after.made_at();
    let way = |state: &AccountState, kind| state.way(kind, at);
    let renewed = after.secrets() != before.secrets();
    let password = way(after, WayKind::Password) != way(before, WayKind::Password);
    assert_eq!(renewed, password, "half a renewal");
    let recovery = way(after, WayKind::Recovery) != way(before, WayKind::Recovery);
    let gone = before
        .devices()
        .keys()
        .filter(|key| after.device(key).is_none());
    let gone: Vec<_> = gone.map(|key| key.to_vec()).collect();
    let step = AccountStep::decode(signed.body.as_slice()).expect("it was read");
    if recovery || !gone.is_empty() && gone != [step.signer] {
        assert!(renewed, "a device left without a renewal");
    }
    if renewed {
        reached("renewed");
        assert!(!signed.second.is_empty(), "a device renewed alone");
    }
    assert_eq!(before.offer(&whole(after)), Ok(Offer::Newer(after.clone())));
    assert_eq!(after.offer(&whole(before)), Ok(Offer::Known));
    assert_eq!(AccountState::replay(&whole(after)).as_ref(), Ok(after));
}
