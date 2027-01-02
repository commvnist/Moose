use moose_crypto::keys::PublicKey;
use moose_identity::chain::{AccountState, WAIT};
use moose_proto::Message;
use moose_proto::v1::{self as pb, AccountStep, AddDevice, DeviceKind};

use super::{Seeds, input};
use crate::chain::{OTHER, SIGNED, STEP};
use crate::people::{self, people, traces};

const T0: u64 = 1_000_000;

/// A device by its number: each of the people lends one. The first of them
/// lends the account's own key.
fn device(n: usize) -> Vec<u8> {
    people()[n].device.public().to_vec()
}

fn way(key: PublicKey) -> Option<pb::Way> {
    Some(people::way(&key))
}

fn password(n: usize) -> PublicKey {
    people()[n].password.public()
}

fn recovery(n: usize) -> PublicKey {
    people()[n].recovery.signing_key().public()
}

fn secrets(n: u8) -> Option<pb::Secrets> {
    Some(traces(&people()[usize::from(n)].secrets, n))
}

fn add(n: usize, kind: DeviceKind) -> Vec<AddDevice> {
    vec![AddDevice {
        sealed: vec![7; 73],
        ..people::adding(&people()[n].device.public(), kind)
    }]
}

fn first() -> AccountStep {
    AccountStep {
        account: people()[0].id(),
        made_at: T0,
        signer: people()[0].id(),
        add: add(0, DeviceKind::App),
        password: way(password(0)),
        recovery: way(recovery(0)),
        secrets: secrets(0),
        display_name: "Someone".into(),
        login_name: "someone".into(),
        ..Default::default()
    }
}

/// The step that `signer` takes; its place is filled in later.
fn next(signer: usize) -> AccountStep {
    AccountStep {
        account: people()[0].id(),
        made_at: T0,
        signer: device(signer),
        ..Default::default()
    }
}

fn letting_in(by: usize, n: usize) -> AccountStep {
    AccountStep {
        add: add(n, DeviceKind::Browser),
        ..next(by)
    }
}

fn renewal(signer: usize, approver: PublicKey, n: u8) -> AccountStep {
    AccountStep {
        approver: approver.to_vec(),
        password: way(password(n.into())),
        secrets: secrets(n),
        ..next(signer)
    }
}

pub fn chain() -> Seeds {
    let steps = |all: &[(u8, AccountStep)]| {
        let records: Vec<_> = all
            .iter()
            .map(|(tag, s)| (*tag, s.encode_to_vec()))
            .collect();
        input(&[], &records)
    };
    let removal = |n| AccountStep {
        remove: vec![device(1)],
        ..renewal(0, password(0), n)
    };
    let waiting = AccountStep {
        recovery: way(recovery(1)),
        ..renewal(1, password(0), 1)
    };
    let itself = AccountStep {
        add: add(2, DeviceKind::App),
        remove: vec![device(0), device(1)],
        made_at: T0 + WAIT,
        ..renewal(2, recovery(1), 2)
    };
    let bot = AccountStep {
        add: add(0, DeviceKind::Bot),
        password: None,
        recovery: None,
        secrets: None,
        ..first()
    };
    let begun = people::step(&first().encode_to_vec(), None).expect("its keys are known");
    let state = AccountState::begin(&begun).expect("it begins");
    let renamed = AccountStep {
        display_name: "Else".into(),
        ..next(0)
    };
    let renamed = people::step(&renamed.encode_to_vec(), Some(&state)).expect("so are its");
    let both = |step: &AccountStep| [(STEP, step.clone()), (OTHER, step.clone())];
    let base = [both(&first()), both(&letting_in(0, 1))].concat();
    vec![
        (
            "removed",
            steps(&[
                (STEP, first()),
                (STEP, letting_in(0, 1)),
                (STEP, removal(1)),
            ]),
        ),
        (
            "recovery waits and counts",
            steps(&[
                (STEP, first()),
                (STEP, letting_in(0, 1)),
                (STEP, waiting),
                (STEP, itself),
            ]),
        ),
        (
            "signed out",
            steps(&[
                (STEP, first()),
                (STEP, letting_in(0, 1)),
                (
                    STEP,
                    AccountStep {
                        remove: vec![device(1)],
                        ..next(1)
                    },
                ),
            ]),
        ),
        ("bot", steps(&[(STEP, bot)])),
        (
            "removal wins",
            steps(
                &[
                    base.clone(),
                    vec![(STEP, letting_in(1, 3)), (OTHER, removal(1))],
                ]
                .concat(),
            ),
        ),
        (
            "parted",
            steps(
                &[
                    base.clone(),
                    vec![(STEP, renewal(1, password(0), 2)), (OTHER, removal(1))],
                ]
                .concat(),
            ),
        ),
        (
            "newer",
            steps(&[base, vec![(OTHER, letting_in(0, 2))]].concat()),
        ),
        (
            "ended",
            steps(&[
                (STEP, first()),
                (STEP, letting_in(0, 1)),
                (
                    STEP,
                    AccountStep {
                        remove: vec![device(1)],
                        ..next(1)
                    },
                ),
                // It isn't let in again.
                (STEP, letting_in(0, 1)),
                (STEP, letting_in(0, 2)),
            ]),
        ),
        (
            "as it is",
            input(
                &[],
                &[
                    (SIGNED, begun.encode_to_vec()),
                    (SIGNED, renamed.encode_to_vec()),
                ],
            ),
        ),
        (
            "signed",
            input(
                &[],
                &[
                    (STEP, first().encode_to_vec()),
                    (
                        SIGNED,
                        pb::Signed {
                            body: next(0).encode_to_vec(),
                            signature: vec![1; 64],
                            second: vec![2; 64],
                        }
                        .encode_to_vec(),
                    ),
                ],
            ),
        ),
    ]
}
