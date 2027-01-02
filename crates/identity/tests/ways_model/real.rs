//! The same search over the rules that the server and the apps go by: each
//! step is written and signed, and must end as the small rules say.

use std::collections::BTreeMap;

use moose_crypto::keys::{PublicKey, SigningKey};
use moose_identity::chain::{
    AccountState, Offer, Secrets, StepDraft, StepError, WAIT, WayKind, consent,
};
use moose_proto::v1::{DeviceKind, Signed};
use sha2::{Digest, Sha256};

use crate::*;

const T0: u64 = 1_800_000_000;

/// When a step is dated: on the first day, or as the seven are over.
fn date(late: bool) -> u64 {
    T0 + if late { WAIT } else { 0 }
}

fn bytes(what: &str, n: u32) -> [u8; 32] {
    Sha256::digest(format!("{what} {n}")).into()
}

fn sk(what: &str, n: u32) -> SigningKey {
    SigningKey::from_seed(&bytes(what, n))
}

fn device(n: u8) -> SigningKey {
    sk("device", n.into())
}

fn way(way: Way, account: &Account, late: bool) -> Option<SigningKey> {
    match way {
        Way::None => None,
        Way::Password => Some(sk("password", account.password)),
        Way::Recovery => Some(sk("recovery", account.recovery_at(late))),
    }
}

fn secrets(n: u32) -> Secrets {
    let seal = x25519_dalek::StaticSecret::from(bytes("seal", n));
    let mut vault_id = [0; 16];
    vault_id.copy_from_slice(&bytes("vault", n)[..16]);
    Secrets {
        seal_key: *x25519_dalek::PublicKey::from(&seal).as_bytes(),
        vault_id,
        kept: bytes("kept", n),
    }
}

fn adding(draft: StepDraft, n: u8) -> StepDraft {
    let key = device(n);
    let consent = consent(draft.account(), &key);
    draft.add(&key.public(), consent, vec![], DeviceKind::App)
}

/// The step `s`, which brings its keys as `me`.
fn write(before: &AccountState, small: &Account, s: &Step, me: Node) -> Signed {
    let mut draft = StepDraft::after(before, date(s.late));
    for n in (0..4).filter(|n| s.add >> n & 1 == 1) {
        draft = adding(draft, n);
    }
    for n in (0..4).filter(|n| s.remove >> n & 1 == 1) {
        draft = draft.remove(&device(n).public());
    }
    if s.renew {
        draft = draft.password(&sk("password", me)).secrets(&secrets(me));
    }
    if s.recovery {
        draft = draft.recovery(&sk("recovery", me));
    }
    if s.stop {
        draft = draft.stop_recovery();
    }
    match way(s.way, small, s.late) {
        Some(way) => draft.sign_with(&device(s.signer), &way),
        None => draft.sign(&device(s.signer)),
    }
}

/// Whether the two say the same of the account.
fn alike(real: &AccountState, small: &Account) -> bool {
    let at = date(small.late);
    let listed: BTreeMap<PublicKey, u8> = (0..4).map(|n| (device(n).public(), n)).collect();
    let devices = real.devices().keys().map(|key| 1 << listed[key]);
    let waiting = small.waiting.map(|w| {
        let key = sk("recovery", w.key).public();
        (key, date(w.late), device(w.by).public())
    });
    devices.fold(0, |all: u8, one: u8| all | one) == small.listed
        && real.made_at() == at
        && real.way(WayKind::Password, at) == Some(sk("password", small.password).public())
        && real.way(WayKind::Recovery, at) == Some(sk("recovery", small.recovery).public())
        && real.waiting(at).map(|w| (w.key, w.since, w.by)) == waiting
}

type Taken = Result<AccountState, StepError>;

pub struct Real {
    small: Small,
    states: Vec<AccountState>,
}

impl Real {
    fn judge(&self, parent: Node, step: &Step, me: Node) -> (Option<Account>, Taken) {
        let small = &self.small.0[parent as usize];
        let before = &self.states[parent as usize];
        let real = before.apply(&write(before, small, step, me));
        let small = rules::apply(&rules::ALL, small, step, me);
        let same = match (&real, &small) {
            (Ok(real), Some(small)) => alike(real, small),
            (Err(_), None) => true,
            _ => false,
        };
        assert!(same, "{step:?} on {parent}: {small:?} but {real:?}");
        (small, real)
    }
}

impl Keeper for Real {
    fn begin() -> Self {
        let first = StepDraft::begin(T0, |draft| {
            let draft = adding(draft, P1).secrets(&secrets(0));
            (draft.password(&sk("password", 0))).recovery(&sk("recovery", 0))
        });
        let first = AccountState::begin(&first).unwrap();
        let with_t = adding(StepDraft::after(&first, T0), T).sign(&device(P1));
        let first = first.apply(&with_t).unwrap();
        assert!(alike(&first, &FIRST));
        Self {
            small: Small::begin(),
            states: vec![first],
        }
    }

    fn step(&mut self, _: &Rules, parent: Node, step: &Step, me: Node) -> Option<Account> {
        let (small, real) = self.judge(parent, step, me);
        let account = small?;
        self.small.0.push(account);
        self.states.push(real.expect("they are alike"));
        Some(account)
    }

    fn takes(&mut self, held: &[Node], offered: &[Node], expected: bool) -> bool {
        let state = |row: &[Node]| &self.states[*row.last().expect("no row is empty") as usize];
        let (held, new) = (state(held), state(offered));
        let steps: Vec<Signed> = new.steps().iter().map(|s| Signed::clone(s)).collect();
        let taken = match held.offer(&steps).expect("each step counts") {
            Offer::Newer(after) | Offer::Replaces(after) => {
                assert_eq!(after, *new);
                true
            }
            Offer::Known | Offer::Parted => false,
        };
        assert_eq!(taken, expected);
        taken
    }
}

/// Two steps after the first, not three as over the small rules: each
/// step costs several signatures here.
fn on_the_real_rules(root: bool, has_recovery: bool) {
    let all = alone(runs(rules::ALL, 2, 2));
    let all = all.filter(|run| run.root == root && run.has_recovery == has_recovery);
    holds::<Real>(all, 500);
}

#[test]
fn ways_model_real_rules_with_a_server_put_back() {
    on_the_real_rules(false, true);
}

#[test]
fn ways_model_real_rules_with_a_server_put_back_and_the_recovery_key_lost() {
    on_the_real_rules(false, false);
}

#[test]
fn ways_model_real_rules_with_root() {
    on_the_real_rules(true, true);
}

#[test]
fn ways_model_real_rules_with_root_and_the_recovery_key_lost() {
    on_the_real_rules(true, false);
}

/// Every step there is, allowed or not, on a few accounts.
#[test]
fn ways_model_has_the_real_rules() {
    let mut real = Real::begin();
    let step = Step {
        signer: T,
        way: Way::Password,
        add: 0,
        remove: 0,
        renew: true,
        recovery: true,
        stop: false,
        late: false,
        copy: NONE,
    };
    let waiting = real.step(&rules::ALL, 0, &step, 1).map(|_| 1).unwrap();
    let with_p2 = Step {
        signer: P1,
        way: Way::None,
        add: 1 << P2,
        renew: false,
        recovery: false,
        ..step
    };
    real.step(&rules::ALL, waiting, &with_p2, 2).unwrap();
    let mut counted = [0, 0];
    for parent in [0, 2] {
        for n in 0..1 << 10 {
            let bit = |at: u32| n >> at & 1 == 1;
            let signer = (n & 3) as u8;
            let remove = (n >> 2 & 15) as u8;
            for (way, add) in [Way::None, Way::Password, Way::Recovery]
                .into_iter()
                .flat_map(|way| [0, 1 << P2, 1 << T2].map(move |add| (way, add)))
            {
                // Several go at once in P1's steps alone, to save time.
                if remove.count_ones() > 1 && signer != P1 {
                    continue;
                }
                let step = Step {
                    signer,
                    way,
                    add,
                    remove,
                    renew: bit(6),
                    recovery: bit(7),
                    stop: bit(8),
                    late: bit(9),
                    copy: NONE,
                };
                let (taken, _) = real.judge(parent, &step, 3);
                counted[usize::from(taken.is_some())] += 1;
            }
        }
    }
    assert!(counted[0] > 1_000 && counted[1] > 100, "{counted:?}");
}
