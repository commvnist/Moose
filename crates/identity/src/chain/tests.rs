use super::*;

const T0: u64 = 1_800_000_000;
const DAY: u64 = 24 * 60 * 60;

/// The account's own key, devices and ways, by numbers that never mean two
/// things.
const ID: u8 = 1;
const P1: u8 = 2;
const P2: u8 = 3;
const T: u8 = 4;
const T2: u8 = 5;
/// The first password's key and the first recovery key, and what came later.
const W: u8 = 100;
const R: u8 = 150;

fn sk(n: u8) -> SigningKey {
    SigningKey::from_seed(&[n; 32])
}

fn pk(n: u8) -> PublicKey {
    sk(n).public()
}

fn secrets(n: u8) -> Secrets {
    let seal = x25519_dalek::StaticSecret::from([n; 32]);
    Secrets {
        seal_key: *x25519_dalek::PublicKey::from(&seal).as_bytes(),
        vault_id: [n; 16],
        kept: [n; 32],
    }
}

impl StepDraft {
    fn with(self, device: u8) -> Self {
        self.with_kind(device, DeviceKind::App)
    }

    fn with_kind(self, device: u8, kind: DeviceKind) -> Self {
        let consent = consent(&self.account, &sk(device));
        self.add(&pk(device), consent, vec![device; 73], kind)
    }

    /// A new password and new secrets, both by one number.
    fn renew(self, n: u8) -> Self {
        self.password(&sk(W + n)).secrets(&secrets(n))
    }

    /// What no honest app writes.
    fn but(mut self, change: impl FnOnce(&mut AccountStep)) -> Self {
        change(&mut self.step);
        self
    }

    /// Signed by one device, and by a way where there is one.
    fn by(self, device: u8, way: Option<u8>) -> Signed {
        match way {
            Some(way) => self.sign_with(&sk(device), &sk(way)),
            None => self.sign(&sk(device)),
        }
    }
}

fn first_by(id: u8, change: impl FnOnce(StepDraft) -> StepDraft) -> Signed {
    StepDraft::begin_by(&sk(id), T0, |draft| {
        let draft = draft.with(P1).renew(0).recovery(&sk(R));
        change(draft)
    })
}

fn first() -> AccountState {
    AccountState::begin(&first_by(ID, |d| d)).unwrap()
}

/// What `change` makes of the next step.
fn next(
    state: &AccountState,
    device: u8,
    way: Option<u8>,
    change: impl FnOnce(StepDraft) -> StepDraft,
) -> Signed {
    change(StepDraft::after(state, T0)).by(device, way)
}

/// With P2 and the stolen T, which P1 let in.
fn three() -> AccountState {
    let state = first();
    let state = state
        .apply(&next(&state, P1, None, |d| d.with(P2)))
        .unwrap();
    state.apply(&next(&state, P1, None, |d| d.with(T))).unwrap()
}

fn chain(state: &AccountState) -> Vec<Signed> {
    state.steps().iter().map(|s| Signed::clone(s)).collect()
}

fn listed(state: &AccountState) -> BTreeSet<PublicKey> {
    state.devices().keys().copied().collect()
}

fn keys(all: &[u8]) -> BTreeSet<PublicKey> {
    all.iter().map(|n| pk(*n)).collect()
}

type Change = Box<dyn FnOnce(StepDraft) -> StepDraft>;

fn change(f: impl FnOnce(StepDraft) -> StepDraft + 'static) -> Change {
    Box::new(f)
}

const BAD: StepError = StepError::Signature(KeyError::BadSignature);

#[test]
fn chain_begins_with_one_device_and_both_ways() {
    let state = first();
    assert_eq!(*state.account(), pk(ID));
    assert_eq!((state.number(), state.made_at()), (0, T0));
    assert_eq!(listed(&state), keys(&[P1]));
    assert_eq!(state.device(&pk(P1)).unwrap().let_in_by, None);
    assert_eq!(state.which_way(&pk(W), T0), Some(WayKind::Password));
    assert_eq!(state.which_way(&pk(R), T0), Some(WayKind::Recovery));
    assert_eq!(state.which_way(&pk(P1), T0), None);
    assert_eq!(state.secrets(), Some(&secrets(0)));
    assert!(!state.owes_renewal() && !state.is_bot());

    let cases: Vec<(&str, Change, StepError)> = vec![
        (
            "no device",
            change(|d| d.but(|s| s.add.clear())),
            StepError::Contradiction,
        ),
        (
            "two devices",
            change(|d| d.with(P2)),
            StepError::Contradiction,
        ),
        (
            "no password",
            change(|d| d.but(|s| s.password = None)),
            StepError::NeedsWay,
        ),
        (
            "no recovery key",
            change(|d| d.but(|s| s.recovery = None)),
            StepError::NeedsWay,
        ),
        (
            "no secrets",
            change(|d| d.but(|s| s.secrets = None)),
            StepError::NeedsWay,
        ),
        (
            "one key for both ways",
            change(|d| d.recovery(&sk(W))),
            StepError::UsedBefore,
        ),
        (
            "the device's key as a way",
            change(|d| d.recovery(&sk(P1))),
            StepError::UsedBefore,
        ),
        (
            "the account's key as a way",
            change(|d| d.recovery(&sk(ID))),
            StepError::UsedBefore,
        ),
        (
            "the account's key as a device",
            change(|d| d.but(|s| s.add.clear()).with(ID)),
            StepError::UsedBefore,
        ),
        (
            "a later number",
            change(|d| d.but(|s| s.number = 1)),
            StepError::Order,
        ),
        (
            "one before",
            change(|d| d.but(|s| s.previous = vec![0; 32])),
            StepError::Order,
        ),
        (
            "a removal",
            change(|d| d.remove(&pk(P2))),
            StepError::Contradiction,
        ),
        (
            "an approver",
            change(|d| d.but(|s| s.approver = pk(W).to_vec())),
            StepError::Contradiction,
        ),
        (
            "a device of no kind",
            change(|d| d.but(|s| s.add[0].kind = 0)),
            StepError::Kind,
        ),
        (
            "a device of an unknown kind",
            change(|d| d.but(|s| s.add[0].kind = 9)),
            StepError::Kind,
        ),
        (
            "a bot with ways",
            change(|d| d.but(|s| s.add[0].kind = DeviceKind::Bot.into())),
            StepError::Kind,
        ),
        (
            "a date beyond all",
            change(|d| d.but(|s| s.made_at = u64::MAX)),
            StepError::Date,
        ),
        (
            "much sealed",
            change(|d| d.but(|s| s.add[0].sealed = vec![0; 129])),
            StepError::TooLong,
        ),
        (
            "a seal key that anybody opens",
            change(|d| d.but(|s| s.secrets.as_mut().unwrap().seal_key = vec![0; 32])),
            StepError::Malformed,
        ),
        (
            "a short vault id",
            change(|d| d.but(|s| s.secrets.as_mut().unwrap().vault_id = vec![0; 15])),
            StepError::Malformed,
        ),
        (
            "a proof for the other way",
            change(|d| {
                d.but(|s| s.password = s.recovery.take())
                    .recovery(&sk(R + 1))
            }),
            BAD,
        ),
    ];
    for (what, change, error) in cases {
        let signed = first_by(ID, change);
        assert_eq!(AccountState::begin(&signed), Err(error), "{what}");
    }

    // Signed by another, as another, or twice.
    let other = first_by(ID, |d| d.but(|s| s.account = pk(T).to_vec()));
    assert_eq!(AccountState::begin(&other), Err(StepError::UnknownDevice));
    let good = first_by(ID, |d| d);
    let forged = sk(T).sign(Purpose::AccountStep, good.body.clone());
    assert_eq!(AccountState::begin(&forged), Err(BAD));
    let twice = sk(W).sign_second(Purpose::AccountStep, good.clone());
    assert_eq!(
        AccountState::begin(&twice.unwrap()),
        Err(StepError::Signature(KeyError::Second))
    );
    let other_kind = sk(ID).sign(Purpose::CommunityEntry, good.body.clone());
    assert_eq!(AccountState::begin(&other_kind), Err(BAD));
    // Keys of small order, for which a signature can hold for many texts.
    for low in [[0; 32], {
        let mut one = [0; 32];
        one[0] = 1;
        one
    }] {
        let mut signed = first_by(ID, |d| {
            d.but(|s| (s.account, s.signer) = (low.to_vec(), low.to_vec()))
        });
        let mut body = AccountStep::decode(signed.body.as_slice()).unwrap();
        body.signer = low.to_vec();
        signed.body = body.encode_to_vec();
        signed.signature = [low, [0; 32]].concat();
        assert_eq!(AccountState::begin(&signed), Err(BAD));
        let bad = [low, [0; 32]].concat();
        type Place = fn(&mut AccountStep) -> (&mut Vec<u8>, &mut Vec<u8>);
        let places: [Place; 3] = [
            |s| {
                let add = &mut s.add[0];
                (&mut add.key, &mut add.consent)
            },
            |s| {
                let way = s.password.as_mut().unwrap();
                (&mut way.key, &mut way.proof)
            },
            |s| {
                let way = s.recovery.as_mut().unwrap();
                (&mut way.key, &mut way.proof)
            },
        ];
        for place in places {
            let signed = first_by(ID, |d| {
                d.but(|s| {
                    let (key, proof) = place(s);
                    *key = low.to_vec();
                    proof.clone_from(&bad);
                })
            });
            assert_eq!(AccountState::begin(&signed), Err(BAD));
        }
    }
}

/// Each case: who signs, with which way, what the step does, and how it ends.
type Case = (&'static str, u8, Option<u8>, Change, Result<(), StepError>);

fn judge(state: &AccountState, cases: Vec<Case>) {
    for (what, device, way, change, result) in cases {
        let signed = next(state, device, way, change);
        let before = state.clone();
        let taken = state.apply(&signed);
        assert_eq!(*state, before);
        assert_eq!(taken.map(drop), result, "{what}");
    }
}

#[test]
fn chain_a_device_alone_does_what_harms_nobody() {
    let needs_way = || Err(StepError::NeedsWay);
    judge(
        &three(),
        vec![
            ("adds a device", T, None, change(|d| d.with(T2)), Ok(())),
            (
                "adds a browser",
                T,
                None,
                change(|d| d.with_kind(T2, DeviceKind::Browser)),
                Ok(()),
            ),
            ("signs out", T, None, change(|d| d.remove(&pk(T))), Ok(())),
            (
                "does nothing",
                P1,
                None,
                change(|d| d),
                Err(StepError::Contradiction),
            ),
            (
                "adds two",
                P1,
                None,
                change(|d| d.with(T2).with(9)),
                Err(StepError::Contradiction),
            ),
            (
                "adds a bot",
                P1,
                None,
                change(|d| d.with_kind(T2, DeviceKind::Bot)),
                Err(StepError::Kind),
            ),
            (
                "removes another",
                T,
                None,
                change(|d| d.remove(&pk(P1)).renew(1)),
                needs_way(),
            ),
            (
                "changes the password",
                T,
                None,
                change(|d| d.renew(1)),
                needs_way(),
            ),
            (
                "changes the secrets",
                T,
                None,
                change(|d| d.secrets(&secrets(1))),
                needs_way(),
            ),
            (
                "changes the recovery key",
                T,
                None,
                change(|d| d.recovery(&sk(R + 1)).renew(1)),
                needs_way(),
            ),
            (
                "signs out and takes another along",
                T,
                None,
                change(|d| d.remove(&pk(T)).remove(&pk(P1))),
                Err(StepError::Contradiction),
            ),
            (
                "signs out and puts another in its place",
                T,
                None,
                change(|d| d.remove(&pk(T)).with(T2)),
                Err(StepError::Contradiction),
            ),
            (
                "one that isn't listed adds another",
                T2,
                None,
                change(|d| d.with(9)),
                Err(StepError::UnknownDevice),
            ),
            (
                "one that isn't listed adds itself",
                T2,
                None,
                change(|d| d.with(T2)),
                needs_way(),
            ),
            (
                "the account's own key",
                ID,
                None,
                change(|d| d.with(9)),
                Err(StepError::UnknownDevice),
            ),
            (
                "a way in a device's place",
                W,
                None,
                change(|d| d.with(9)),
                Err(StepError::UnknownDevice),
            ),
        ],
    );
}

#[test]
fn chain_a_way_approves_only_a_whole_renewal() {
    let needs_renewal = || Err(StepError::NeedsRenewal);
    let mut cases: Vec<Case> = vec![];
    for way in [W, R] {
        cases.extend([
            (
                "removes another",
                P1,
                Some(way),
                change(|d| d.remove(&pk(T)).renew(1)),
                Ok(()),
            ),
            (
                "changes the password",
                P1,
                Some(way),
                change(|d| d.renew(1)),
                Ok(()),
            ),
            (
                "changes the recovery key",
                P1,
                Some(way),
                change(|d| d.recovery(&sk(R + 1)).renew(1)),
                Ok(()),
            ),
            (
                "a new device adds itself",
                T2,
                Some(way),
                change(|d| d.with(T2)),
                Ok(()),
            ),
            (
                "a new device takes all others off",
                T2,
                Some(way),
                change(|d| {
                    let d = d.with(T2).renew(1);
                    d.remove(&pk(P1)).remove(&pk(P2)).remove(&pk(T))
                }),
                Ok(()),
            ),
            (
                "what a device alone may do",
                P1,
                Some(way),
                change(|d| d.with(T2)),
                Ok(()),
            ),
            (
                "signs out",
                P1,
                Some(way),
                change(|d| d.remove(&pk(P1))),
                Ok(()),
            ),
            (
                "removes and renews nothing",
                P1,
                Some(way),
                change(|d| d.remove(&pk(T))),
                needs_renewal(),
            ),
            (
                "removes and keeps the secrets",
                P1,
                Some(way),
                change(|d| d.remove(&pk(T)).password(&sk(W + 1))),
                needs_renewal(),
            ),
            (
                "removes and keeps the password",
                P1,
                Some(way),
                change(|d| d.remove(&pk(T)).secrets(&secrets(1))),
                needs_renewal(),
            ),
            (
                "a new password without secrets",
                P1,
                Some(way),
                change(|d| d.password(&sk(W + 1))),
                needs_renewal(),
            ),
            (
                "a new recovery key alone",
                P1,
                Some(way),
                change(|d| d.recovery(&sk(R + 1))),
                needs_renewal(),
            ),
            (
                "takes itself off with another",
                P1,
                Some(way),
                change(|d| d.remove(&pk(P1)).remove(&pk(T)).renew(1)),
                Err(StepError::Contradiction),
            ),
            (
                "adds itself and takes itself off",
                T2,
                Some(way),
                change(|d| d.with(T2).remove(&pk(T2)).renew(1)),
                Err(StepError::UnknownDevice),
            ),
            (
                "removes one twice",
                P1,
                Some(way),
                change(|d| d.remove(&pk(T)).remove(&pk(T)).renew(1)),
                Err(StepError::Contradiction),
            ),
            (
                "removes one that isn't there",
                P1,
                Some(way),
                change(|d| d.remove(&pk(T2)).renew(1)),
                Err(StepError::UnknownDevice),
            ),
            (
                "one that isn't listed adds another",
                T2,
                Some(way),
                change(|d| d.with(9)),
                Err(StepError::UnknownDevice),
            ),
            (
                "a way in a device's place",
                way,
                Some(way),
                change(|d| d.renew(1)),
                Err(StepError::UnknownDevice),
            ),
            (
                "a way that adds itself as a device",
                way,
                Some(way),
                change(move |d| d.with(way)),
                Err(StepError::UsedBefore),
            ),
        ]);
    }
    for (what, not_a_way) in [
        ("a device", P1),
        ("another device", P2),
        ("the account's key", ID),
        ("a stranger", 99),
        ("the key that the step brings", W + 1),
    ] {
        cases.push((
            what,
            P1,
            Some(not_a_way),
            change(|d| d.renew(1)),
            Err(StepError::UnknownWay),
        ));
    }
    judge(&three(), cases);

    let state = three();
    let after = state
        .apply(&next(&state, P1, Some(W), |d| d.remove(&pk(T)).renew(1)))
        .unwrap();
    assert_eq!(listed(&after), keys(&[P1, P2]));
    assert_eq!(after.secrets(), Some(&secrets(1)));
    assert_eq!(after.which_way(&pk(W), T0), None);
    assert_eq!(after.which_way(&pk(W + 1), T0), Some(WayKind::Password));
    judge(
        &after,
        vec![
            (
                "the password before",
                T2,
                Some(W),
                change(|d| d.with(T2)),
                Err(StepError::UnknownWay),
            ),
            (
                "the device that was taken off",
                T,
                None,
                change(|d| d.with(T2)),
                Err(StepError::UnknownDevice),
            ),
        ],
    );
}

#[test]
fn chain_no_key_comes_twice() {
    let state = three();
    let state = state
        .apply(&next(&state, P1, Some(W), |d| d.remove(&pk(T)).renew(1)))
        .unwrap();
    let way = Some(W + 1);
    let used = || Err(StepError::UsedBefore);
    judge(
        &state,
        vec![
            (
                "a device that left",
                P1,
                None,
                change(|d| d.with(T)),
                used(),
            ),
            (
                "one that left, by a way",
                T,
                way,
                change(|d| d.with(T)),
                used(),
            ),
            ("a listed device", P1, None, change(|d| d.with(P2)), used()),
            ("its own device", P1, None, change(|d| d.with(P1)), used()),
            (
                "an old way as a device",
                P1,
                None,
                change(|d| d.with(W)),
                used(),
            ),
            (
                "the account as a device",
                P1,
                None,
                change(|d| d.with(ID)),
                used(),
            ),
            (
                "the same password key",
                P1,
                way,
                change(|d| d.password(&sk(W + 1)).secrets(&secrets(2))),
                used(),
            ),
            (
                "the first password key",
                P1,
                way,
                change(|d| d.password(&sk(W)).secrets(&secrets(2))),
                used(),
            ),
            (
                "the recovery key as a password",
                P1,
                way,
                change(|d| d.password(&sk(R)).secrets(&secrets(2))),
                used(),
            ),
            (
                "a device as the recovery key",
                P1,
                way,
                change(|d| d.recovery(&sk(T)).renew(2)),
                used(),
            ),
            (
                "one new key for both ways",
                P1,
                way,
                change(|d| d.recovery(&sk(W + 2)).renew(2)),
                used(),
            ),
            (
                "one new key for a way and a device",
                P1,
                way,
                change(|d| d.with(W + 2).renew(2)),
                used(),
            ),
            (
                "the first secrets",
                P1,
                way,
                change(|d| d.password(&sk(W + 2)).secrets(&secrets(0))),
                used(),
            ),
            (
                "the same seal key",
                P1,
                way,
                change(|d| {
                    d.password(&sk(W + 2)).secrets(&Secrets {
                        seal_key: secrets(1).seal_key,
                        ..secrets(2)
                    })
                }),
                used(),
            ),
            (
                "the same vault key",
                P1,
                way,
                change(|d| {
                    d.password(&sk(W + 2)).secrets(&Secrets {
                        vault_id: secrets(1).vault_id,
                        ..secrets(2)
                    })
                }),
                used(),
            ),
            ("all new", P1, way, change(|d| d.renew(2)), Ok(())),
        ],
    );
}

#[test]
fn chain_consents_and_proofs_stand_for_one_place() {
    let state = three();
    let other = AccountState::begin(&first_by(9, |d| d)).unwrap();
    // The same account, where another step came third.
    let two = AccountState::replay(&chain(&state)[..2]).unwrap();
    let apart = two.apply(&next(&two, P1, None, |d| d.with(9))).unwrap();
    let proofs = |from: &AccountState| {
        let draft = StepDraft::after(from, T0).renew(1).recovery(&sk(R + 1));
        (draft.step.password.unwrap(), draft.step.recovery.unwrap())
    };
    let with = |(password, recovery): (pb::Way, pb::Way)| {
        let draft = StepDraft::after(&state, T0).renew(1);
        let draft = draft.but(|s| (s.password, s.recovery) = (Some(password), Some(recovery)));
        state.apply(&draft.by(P1, Some(R))).map(drop)
    };
    let (password, recovery) = proofs(&state);
    assert_eq!(with((password.clone(), recovery.clone())), Ok(()));
    for elsewhere in [&other, &two, &apart] {
        let (moved_password, moved_recovery) = proofs(elsewhere);
        assert_eq!(with((moved_password, recovery.clone())), Err(BAD));
        assert_eq!(with((password.clone(), moved_recovery)), Err(BAD));
    }
    assert_eq!(with((recovery, password)), Err(BAD));

    let consenting = |consent: Vec<u8>| {
        let draft = StepDraft::after(&state, T0);
        let draft = draft.add(&pk(T2), consent, vec![], DeviceKind::App);
        state.apply(&draft.by(P1, None)).map(drop)
    };
    assert_eq!(consenting(consent(&pk(ID), &sk(T2))), Ok(()));
    assert_eq!(consenting(consent(&pk(9), &sk(T2))), Err(BAD));
    assert_eq!(consenting(consent(&pk(ID), &sk(P1))), Err(BAD));
    assert_eq!(
        consenting(vec![]),
        Err(StepError::Signature(KeyError::BadSignatureLength))
    );
    // What the device signs for anything else is no consent.
    let body = consent_body(&pk(ID), &pk(T2));
    let signed = sk(T2).sign(Purpose::WayProof, body);
    assert_eq!(consenting(signed.signature), Err(BAD));
}

#[test]
fn chain_both_signatures_have_to_be_good() {
    let state = three();
    let renewal = || StepDraft::after(&state, T0).renew(1);
    let good = renewal().by(P1, Some(W));
    assert!(state.apply(&good).is_ok());
    let second = || StepError::Signature(KeyError::Second);
    let signed_by = |device: u8, way: u8| {
        let signed = sk(device).sign(Purpose::AccountStep, good.body.clone());
        sk(way).sign_second(Purpose::AccountStep, signed).unwrap()
    };
    for (what, signed, error) in [
        (
            "no approval",
            Signed {
                second: vec![],
                ..good.clone()
            },
            second(),
        ),
        ("another device's", signed_by(P2, W), BAD),
        ("another way's", signed_by(P1, R), BAD),
        (
            "an approval nobody is named for",
            {
                let plain = StepDraft::after(&state, T0).with(9).by(P1, None);
                sk(W).sign_second(Purpose::AccountStep, plain).unwrap()
            },
            second(),
        ),
        (
            "the device's in both places",
            Signed {
                second: good.signature.clone(),
                ..good.clone()
            },
            BAD,
        ),
        (
            "a short one",
            Signed {
                signature: good.signature[..63].to_vec(),
                ..good.clone()
            },
            StepError::Signature(KeyError::BadSignatureLength),
        ),
        (
            "another body",
            Signed {
                body: [good.body.as_slice(), &[0x80, 0x01, 0x00]].concat(),
                ..good.clone()
            },
            BAD,
        ),
    ] {
        let taken = state.apply(&signed).map(drop);
        if what == "another body" {
            assert!(taken.is_err(), "{what}");
        } else {
            assert_eq!(taken, Err(error), "{what}");
        }
    }
}

#[test]
fn chain_steps_follow_on_in_number_and_date() {
    let state = three();
    let more = |d: StepDraft| d.with(9);
    let order = || Err(StepError::Order);
    judge(
        &state,
        vec![
            (
                "a number twice",
                P1,
                None,
                change(move |d| more(d).but(|s| s.number = 2)),
                order(),
            ),
            (
                "a number left out",
                P1,
                None,
                change(move |d| more(d).but(|s| s.number = 4)),
                order(),
            ),
            (
                "the highest number",
                P1,
                None,
                change(move |d| more(d).but(|s| s.number = u32::MAX)),
                order(),
            ),
            (
                "another one before",
                P1,
                None,
                change(move |d| more(d).but(|s| s.previous[0] ^= 1)),
                order(),
            ),
            (
                "none before",
                P1,
                None,
                change(move |d| more(d).but(|s| s.previous.clear())),
                order(),
            ),
            (
                "another account",
                P1,
                None,
                change(move |d| more(d).but(|s| s.account = pk(9).to_vec())),
                Err(StepError::OtherAccount),
            ),
            (
                "an earlier date",
                P1,
                None,
                change(move |d| more(d).but(|s| s.made_at = T0 - 1)),
                Err(StepError::Date),
            ),
            (
                "the highest date",
                P1,
                None,
                change(move |d| more(d).but(|s| s.made_at = u64::MAX)),
                Err(StepError::Date),
            ),
            ("the same date", P1, None, change(more), Ok(())),
        ],
    );
    // The last date there is can't turn the seven days over.
    let last = next(&state, P1, Some(W), |d| {
        d.recovery(&sk(R + 1))
            .renew(1)
            .but(|s| s.made_at = MAX_NUMBER)
    });
    let state = state.apply(&last).unwrap();
    assert!(state.waiting(MAX_NUMBER).is_some());
    assert_eq!(state.waiting(MAX_NUMBER).unwrap().due(), MAX_NUMBER + WAIT);
    // A clock that is behind dates the next step as the last one.
    let draft = StepDraft::after(&state, 5);
    assert_eq!(draft.step.made_at, MAX_NUMBER);
    assert!(state.ahead_of(T0) && !three().ahead_of(T0));
    assert!(!three().ahead_of(T0 - CLOCK_SLACK) && three().ahead_of(T0 - CLOCK_SLACK - 1));
    assert!(!state.ahead_of(u64::MAX));
}

/// The state after `steps`, each dated so many seconds after the beginning.
fn after(mut state: AccountState, steps: Vec<(u64, u8, Option<u8>, Change)>) -> AccountState {
    for (at, device, way, change) in steps {
        let signed = change(StepDraft::after(&state, T0 + at)).by(device, way);
        state = state.apply(&signed).unwrap();
    }
    state
}

#[test]
fn chain_recovery_by_old_key_at_once() {
    let state = after(
        three(),
        vec![(0, P1, Some(R), change(|d| d.recovery(&sk(R + 1)).renew(1)))],
    );
    assert_eq!(state.which_way(&pk(R + 1), T0), Some(WayKind::Recovery));
    assert_eq!(state.which_way(&pk(R), T0), None);
    assert_eq!(state.waiting(T0), None);
}

#[test]
fn chain_recovery_waits_seven_days() {
    let asked = |device| {
        after(
            three(),
            vec![(
                DAY,
                device,
                Some(W),
                change(|d| d.recovery(&sk(R + 1)).renew(1)),
            )],
        )
    };
    let state = asked(T);
    let due = T0 + DAY + WAIT;
    assert_eq!(state.waiting(due - 1).unwrap().by, pk(T));
    assert_eq!(state.waiting(due), None);
    assert_eq!(state.which_way(&pk(R), due - 1), Some(WayKind::Recovery));
    assert_eq!(state.which_way(&pk(R + 1), due - 1), None);
    assert_eq!(state.which_way(&pk(R), due), None);
    assert_eq!(state.which_way(&pk(R + 1), due), Some(WayKind::Recovery));
    let by = |at: u64, way: u8| {
        let draft = StepDraft::after(&state, T0 + at).with(T2);
        state.apply(&draft.by(T2, Some(way))).map(drop)
    };
    assert_eq!(by(DAY + WAIT - 1, R), Ok(()));
    assert_eq!(by(DAY + WAIT - 1, R + 1), Err(StepError::UnknownWay));
    assert_eq!(by(DAY + WAIT, R), Err(StepError::UnknownWay));
    assert_eq!(by(DAY + WAIT, R + 1), Ok(()));

    // While it waits no other joins it, unless the device that brought it goes.
    let again = |d: StepDraft| d.recovery(&sk(R + 2)).renew(2);
    judge(
        &state,
        vec![
            (
                "a second",
                P1,
                Some(W + 1),
                change(again),
                Err(StepError::Waits),
            ),
            (
                "a second as its device goes",
                P1,
                Some(W + 1),
                change(move |d| again(d).remove(&pk(T))),
                Ok(()),
            ),
            (
                "the same again",
                P1,
                Some(W + 1),
                change(|d| d.recovery(&sk(R + 1)).renew(2).remove(&pk(T))),
                Err(StepError::UsedBefore),
            ),
            ("by the old one", P1, Some(R), change(again), Ok(())),
            (
                "the key that waits approves nothing",
                P1,
                Some(R + 1),
                change(|d| d.renew(2)),
                Err(StepError::UnknownWay),
            ),
        ],
    );

    // What ends the wait, and what doesn't.
    for (what, device, way, step, ends) in [
        ("another by the old key", P1, Some(R), change(again), true),
        (
            "the device that asked is taken off",
            P1,
            Some(W + 1),
            change(|d| d.remove(&pk(T)).renew(2)),
            true,
        ),
        (
            "the device that asked signs out",
            T,
            None,
            change(|d| d.remove(&pk(T))),
            true,
        ),
        (
            "another recovery key by the old one",
            P1,
            Some(R),
            change(again),
            true,
        ),
        (
            "another device is taken off",
            P1,
            Some(W + 1),
            change(|d| d.remove(&pk(P2)).renew(2)),
            false,
        ),
        (
            "another device signs out",
            P2,
            None,
            change(|d| d.remove(&pk(P2))),
            false,
        ),
        (
            "another password",
            P1,
            Some(W + 1),
            change(|d| d.renew(2)),
            false,
        ),
        (
            "another device comes",
            P1,
            None,
            change(|d| d.with(9)),
            false,
        ),
    ] {
        let state = after(asked(T), vec![(2 * DAY, device, way, step)]);
        let counts = state.which_way(&pk(R + 1), T0 + 30 * DAY);
        assert_eq!(counts.is_none(), ends, "{what}");
        assert_eq!(state.waiting(T0 + 2 * DAY).is_none(), ends, "{what}");
    }

    // Once it counts, that the device which brought it leaves changes nothing.
    let state = after(
        asked(P2),
        vec![(20 * DAY, P2, None, change(|d| d.remove(&pk(P2))))],
    );
    assert_eq!(
        state.which_way(&pk(R + 1), T0 + 20 * DAY),
        Some(WayKind::Recovery)
    );
    assert_eq!(state.which_way(&pk(R), T0 + 20 * DAY), None);
}

/// The chain remembers that the password alone brought the recovery key, also
/// once it counts, and what the last renewal sealed the vault key for.
#[test]
fn chain_recovery_wait_ends_with_its_device() {
    let sealed = |state: &AccountState| {
        let of = state.sealed_for().unwrap();
        (of.counts, of.waits)
    };
    let brought = |state: &AccountState| state.recovery_by_password().map(|w| w.key);
    let asked = || -> (u64, u8, Option<u8>, Change) {
        let asks = change(|d| d.recovery(&sk(R + 1)).renew(1));
        (0, T, Some(W), asks)
    };
    let state = after(three(), vec![asked()]);
    assert_eq!(sealed(&state), (pk(R), Some(pk(R + 1))));
    assert_eq!(brought(&state), Some(pk(R + 1)));

    // Taken off in time, the device takes its key along.
    let off = change(|d| d.remove(&pk(T)).renew(2));
    let ended = after(three(), vec![asked(), (WAIT - 1, P1, Some(W + 1), off)]);
    assert_eq!((sealed(&ended), brought(&ended)), ((pk(R), None), None));
    let at = T0 + 2 * WAIT;
    assert_eq!(ended.way(WayKind::Recovery, at), Some(pk(R)));

    // From that day on it is too late.
    let off = change(|d| d.remove(&pk(T)).renew(2));
    let late = after(three(), vec![asked(), (WAIT, P1, Some(W + 1), off)]);
    assert_eq!(sealed(&late), (pk(R + 1), None));
    assert_eq!(brought(&late), Some(pk(R + 1)));
    assert_eq!(late.way(WayKind::Recovery, at), Some(pk(R + 1)));

    // A step that seals nothing anew leaves that as it was.
    let joins = change(|d| d.with(9));
    let state = after(three(), vec![asked(), (WAIT, P1, None, joins)]);
    assert_eq!(sealed(&state), (pk(R), Some(pk(R + 1))));
    assert_eq!(brought(&state), Some(pk(R + 1)));

    // One that the recovery key brings needs no telling.
    let another = change(|d| d.recovery(&sk(R + 2)).renew(2));
    let state = after(three(), vec![asked(), (DAY, P1, Some(R), another)]);
    assert_eq!((sealed(&state), brought(&state)), ((pk(R + 2), None), None));
}

/// Whoever finds an old recovery key signs nothing with it as of before it was
/// replaced: not after the steps held, nor in place of them.
#[test]
fn chain_an_old_recovery_key_signs_nothing_dated_back() {
    let new = || change(|d| d.recovery(&sk(R + 1)).renew(1));
    let joins = || change(|d| d.with(9));
    let at_once = after(three(), vec![(DAY, P1, Some(R), new())]);
    let waited = after(
        three(),
        vec![(DAY, P1, Some(W), new()), (DAY + WAIT, P1, None, joins())],
    );
    for state in [at_once, waited] {
        for (at, result) in [
            (state.made_at() - 1, StepError::Date),
            (state.made_at(), StepError::UnknownWay),
        ] {
            let back = StepDraft::after(&state, 0)
                .renew(5)
                .but(|s| s.made_at = at)
                .by(T, Some(R));
            assert_eq!(state.apply(&back).map(drop), Err(result));
        }
        let instead = after(
            three(),
            vec![(DAY - 1, T, Some(R), change(|d| d.remove(&pk(P1)).renew(5)))],
        );
        assert_eq!(state.offer(&chain(&instead)), Ok(Offer::Parted));
    }
}

#[test]
fn chain_signing_out_owes_a_renewal() {
    let state = after(three(), vec![(0, T, None, change(|d| d.remove(&pk(T))))]);
    assert!(state.owes_renewal());
    let state = after(state, vec![(0, P2, None, change(|d| d.with(T2)))]);
    assert!(state.owes_renewal());
    let state = after(state, vec![(0, P1, Some(W), change(|d| d.renew(1)))]);
    assert!(!state.owes_renewal());
    // The last device may leave, and a new one still comes in by a way.
    let state = after(
        first(),
        vec![
            (0, P1, None, change(|d| d.remove(&pk(P1)))),
            (0, P2, Some(W), change(|d| d.with(P2))),
        ],
    );
    assert_eq!(listed(&state), keys(&[P2]));
}

#[test]
fn chain_who_let_whom_in() {
    // P1 let in P2 and T; T let in T2, which let in 6, which let in 7.
    let state = after(
        three(),
        vec![
            (0, T, None, change(|d| d.with(T2))),
            (0, T2, None, change(|d| d.with(6))),
            (0, 6, None, change(|d| d.with(7))),
            (0, 8, Some(W), change(|d| d.with(8))),
            (0, 8, None, change(|d| d.with(9))),
            (0, T2, None, change(|d| d.remove(&pk(T2)))),
        ],
    );
    assert_eq!(state.let_in_by(&pk(T)), keys(&[6, 7]));
    assert_eq!(state.let_in_by(&pk(T2)), keys(&[6, 7]));
    assert_eq!(state.let_in_by(&pk(P1)), keys(&[P2, T, 6, 7]));
    assert_eq!(state.let_in_by(&pk(8)), keys(&[9]));
    assert_eq!(state.let_in_by(&pk(7)), keys(&[]));
    assert_eq!(state.device(&pk(8)).unwrap().let_in_by, None);
    assert_eq!(state.device(&pk(9)).unwrap().let_in_by, Some(pk(8)));
}

/// What a browser was told, its server could read, until an app makes all of it
/// anew.
#[test]
fn chain_a_browser_is_known_until_an_app_renews() {
    let at = |state: &AccountState, later: u64, by, way, change: Change| {
        let step = change(StepDraft::after(state, T0 + later)).by(by, way);
        state.apply(&step).unwrap()
    };
    let browser = |n| change(move |d| d.with_kind(n, DeviceKind::Browser));
    let in_browser = first_by(ID, |d| {
        d.but(|s| s.add[0].kind = DeviceKind::Browser.into())
    });
    let made = AccountState::begin(&in_browser).unwrap();
    assert_eq!(made.browser_at(), Some(T0), "made in one");

    let state = first();
    assert_eq!(state.browser_at(), None);
    let state = at(&state, 1, P1, None, change(|d| d.with(P2)));
    assert_eq!(state.browser_at(), None, "an app comes");
    let state = at(&state, 2, P1, None, browser(T));
    assert_eq!(state.browser_at(), Some(T0 + 2), "let in by an app");
    let more = at(&state, 3, T, None, change(|d| d.with(T2)));
    assert_eq!(more.browser_at(), Some(T0 + 2), "nothing is typed there");
    let typed = at(&state, 4, T, Some(W), change(|d| d.renew(1)));
    assert_eq!(
        typed.browser_at(),
        Some(T0 + 4),
        "a renewal in it ends nothing"
    );
    let left = at(&state, 5, T, None, change(|d| d.remove(&pk(T))));
    assert_eq!(left.browser_at(), Some(T0 + 2), "nor that it leaves");
    for state in [&state, &typed, &left] {
        let way = state.way(WayKind::Recovery, T0).map(|_| R);
        let renewed = at(state, 6, P1, way, change(|d| d.renew(2)));
        assert_eq!(renewed.browser_at(), None);
        let again = at(&renewed, 7, T2, Some(W + 2), browser(T2));
        assert_eq!(again.browser_at(), Some(T0 + 7), "by the password");
    }
    let app = at(&state, 8, T2, Some(R), change(|d| d.with(T2).renew(1)));
    assert_eq!(app.browser_at(), None, "a new app that renews as it comes");
}

#[test]
fn chain_a_bot_has_no_ways_and_no_people() {
    let bot = |change: fn(StepDraft) -> StepDraft| {
        StepDraft::begin_by(&sk(ID), T0, |d| change(d.with_kind(P1, DeviceKind::Bot)))
    };
    let state = AccountState::begin(&bot(|d| d)).unwrap();
    assert!(state.is_bot());
    assert!(AccountState::begin(&bot(|d| d.secrets(&secrets(0)))).is_ok());
    for with_way in [
        bot(|d| d.password(&sk(W))),
        bot(|d| d.recovery(&sk(R))),
        bot(|d| d.renew(0).recovery(&sk(R))),
    ] {
        assert_eq!(AccountState::begin(&with_way), Err(StepError::Kind));
    }
    judge(
        &state,
        vec![
            (
                "another of its kind",
                P1,
                None,
                change(|d| d.with_kind(P2, DeviceKind::Bot)),
                Ok(()),
            ),
            (
                "a person's device",
                P1,
                None,
                change(|d| d.with(P2)),
                Err(StepError::Kind),
            ),
            (
                "gives itself a password",
                P1,
                None,
                change(|d| d.renew(1)),
                Err(StepError::NeedsWay),
            ),
            (
                "by a way it never had",
                P1,
                Some(W),
                change(|d| d.renew(1)),
                Err(StepError::UnknownWay),
            ),
        ],
    );
}

#[test]
fn chain_ends_and_devices_are_counted() {
    let mut state = first();
    for n in 10..10 + MAX_DEVICES as u8 - 1 {
        let step = next(&state, P1, None, |d| d.with(n));
        state.advance(&step).unwrap();
    }
    assert_eq!(state.devices().len(), MAX_DEVICES);
    let taking_all_off = |d: StepDraft| {
        let devices: Vec<_> = state.devices().keys().copied().collect();
        let d = d.with(T2).renew(1).recovery(&sk(R + 1));
        let d = d.but(|s| s.add[0].sealed = vec![1; MAX_SEALED]);
        devices.iter().fold(d, |d, device| d.remove(device))
    };
    assert_eq!(
        state.apply(&next(&state, P1, None, |d| d.with(T2))),
        Err(StepError::TooManyDevices)
    );
    // The largest step there is fits.
    let largest = next(&state, T2, Some(R), taking_all_off);
    assert_eq!(listed(&state.apply(&largest).unwrap()), keys(&[T2]));
    let padded = Signed {
        body: vec![0; MAX_STEP_BYTES + 1],
        ..largest
    };
    assert_eq!(state.apply(&padded), Err(StepError::TooLong));

    // A device goes, another comes, and so on.
    let mut fresh = (30..=200).filter(|n| ![W, W + 1, R, R + 1].contains(n));
    let mut last = 9 + MAX_DEVICES as u8 - 1;
    let mut another = |state: &AccountState, way: Option<u8>| {
        if state.device(&pk(last)).is_some() {
            next(state, last, way, |d| d.remove(&pk(last)))
        } else {
            last = fresh.next().unwrap();
            next(state, P1, way, |d| d.with(last))
        }
    };
    while state.steps().len() < WAYS_ONLY_FROM {
        let step = another(&state, None);
        state.advance(&step).unwrap();
    }
    judge(
        &state,
        vec![
            (
                "a device alone",
                P1,
                None,
                change(|d| d.with(250)),
                Err(StepError::NeedsWay),
            ),
            (
                "signs out alone",
                P1,
                None,
                change(|d| d.remove(&pk(P1))),
                Err(StepError::NeedsWay),
            ),
            (
                "takes one off",
                P1,
                Some(W),
                change(|d| d.remove(&pk(10)).renew(1)),
                Ok(()),
            ),
        ],
    );
    while state.steps().len() < MAX_STEPS {
        let step = another(&state, Some(W));
        state.advance(&step).unwrap();
    }
    let more = another(&state, Some(W));
    assert_eq!(state.apply(&more), Err(StepError::TooLong));
    let all = chain(&state);
    assert_eq!(AccountState::replay(&all), Ok(state.clone()));
    let longer = [all, vec![more]].concat();
    assert_eq!(AccountState::replay(&longer), Err(StepError::TooLong));
    assert_eq!(state.offer(&longer), Err(StepError::TooLong));
}

fn replaces(offer: Result<Offer, StepError>) -> AccountState {
    match offer {
        Ok(Offer::Replaces(state)) => state,
        other => panic!("{other:?}"),
    }
}

#[test]
fn chain_offer_goes_on_from_what_is_held() {
    let (old, new) = (first(), three());
    let all = chain(&new);
    assert_eq!(new.offer(&[]), Ok(Offer::Known));
    assert_eq!(new.offer(&all), Ok(Offer::Known));
    assert_eq!(new.offer(&all[..1]), Ok(Offer::Known));
    assert_eq!(new.offer(&all[1..2]), Ok(Offer::Known));
    for from in 0..=1 {
        assert_eq!(old.offer(&all[from..]), Ok(Offer::Newer(new.clone())));
    }
    // A gap, another order, a step that fails at the end.
    assert_eq!(old.offer(&all[2..]), Err(StepError::Order));
    let turned = [all[0].clone(), all[2].clone(), all[1].clone()];
    assert_eq!(old.offer(&turned), Err(StepError::Order));
    let mut broken = all.clone();
    broken[2].signature[0] ^= 1;
    assert_eq!(old.offer(&broken), Err(BAD));
    assert_eq!(AccountState::replay(&broken), Err(BAD));
    // What is held already is kept as it was first proven.
    let mut junk = all.clone();
    junk[1].signature = vec![1, 2, 3];
    junk[1].second = vec![4];
    assert_eq!(new.offer(&junk), Ok(Offer::Known));
    // Which step let a device in is known by its number and hash.
    assert!(new.reaches(2, new.head()) && !old.reaches(2, new.head()));
    assert!(!new.reaches(1, new.head()) && !new.reaches(u32::MAX, new.head()));
}

#[test]
fn chain_offer_that_shares_nothing_is_refused() {
    let state = three();
    let other = first_by(9, |d| d);
    assert_eq!(state.offer(&[other]), Err(StepError::OtherAccount));
    // A second beginning under the same id, though it is signed well.
    let again = AccountState::begin(&first_by(ID, |d| d.but(|s| s.made_at += 1))).unwrap();
    let renewed = after(again, vec![(0, P1, Some(W), change(|d| d.renew(1)))]);
    assert_eq!(state.offer(&chain(&renewed)), Err(StepError::Order));
    assert_eq!(renewed.offer(&chain(&state)), Err(StepError::Order));
    assert_eq!(AccountState::replay(&[]), Err(StepError::Order));
    let middle = &chain(&state)[1..];
    assert!(AccountState::replay(middle).is_err());
}

#[test]
fn chain_offer_prefers_a_renewal_once() {
    let base = three();
    let removed = after(
        base.clone(),
        vec![(5, P1, Some(W), change(|d| d.remove(&pk(T)).renew(1)))],
    );
    let slipped_in = after(
        base.clone(),
        vec![
            (1, T, None, change(|d| d.with(T2))),
            (2, T2, None, change(|d| d.with(9))),
        ],
    );
    let taken = replaces(slipped_in.offer(&chain(&removed)));
    assert_eq!(taken, removed);
    assert_eq!(listed(&taken), keys(&[P1, P2]));
    // From the parting on is enough.
    assert_eq!(
        slipped_in.offer(&chain(&removed)[3..]),
        Ok(Offer::Replaces(removed.clone()))
    );
    assert_eq!(removed.offer(&chain(&slipped_in)), Ok(Offer::Parted));
    // Two that were both renewed, or neither: each keeps its own.
    let too = after(
        base.clone(),
        vec![(1, P2, Some(W), change(|d| d.remove(&pk(P1)).renew(2)))],
    );
    let named = after(base, vec![(1, P1, None, change(|d| d.with(9)))]);
    for (held, offered) in [(&removed, &too), (&slipped_in, &named)] {
        assert_eq!(held.offer(&chain(offered)), Ok(Offer::Parted));
        assert_eq!(offered.offer(&chain(held)), Ok(Offer::Parted));
    }
    // A broken step is no parting: nobody is told of two chains for it.
    let mut broken = chain(&slipped_in);
    broken[3].signature[0] ^= 1;
    assert_eq!(removed.offer(&broken), Err(BAD));
}

/// A removal comes back after a restore though a harmless step stood before it.
#[test]
fn chain_offer_finds_the_renewal_wherever_it_stands() {
    let base = after(first(), vec![(0, P1, None, change(|d| d.with(T)))]);
    let removed = after(
        base.clone(),
        vec![
            (1, P1, None, change(|d| d.with(P2))),
            (2, P1, Some(W), change(|d| d.remove(&pk(T)).renew(1))),
            (3, P2, None, change(|d| d.with(9))),
        ],
    );
    let restored = after(base.clone(), vec![(9, T, None, change(|d| d.with(T2)))]);
    assert_eq!(replaces(restored.offer(&chain(&removed))), removed);
    // Nor is it held up by a device that only signed in with a way.
    let restored = after(base, vec![(9, T2, Some(W), change(|d| d.with(T2)))]);
    assert_eq!(replaces(restored.offer(&chain(&removed))), removed);
}

#[test]
fn chain_old_way_undoes_nothing() {
    let base = three();
    for renewal in [
        change(|d| d.remove(&pk(T)).renew(1)),
        change(|d| d.renew(1)),
        change(|d| d.recovery(&sk(R + 1)).renew(1)),
    ] {
        let held = after(
            base.clone(),
            vec![
                (1, P1, Some(R), renewal),
                (2, P1, None, change(|d| d.with(8))),
            ],
        );
        for way in [W, R] {
            for step in [
                change(|d| d.remove(&pk(P1)).remove(&pk(P2)).renew(3)),
                change(|d| d.renew(3).recovery(&sk(R + 3))),
            ] {
                let old = after(base.clone(), vec![(1, T, Some(way), step)]);
                assert_eq!(held.offer(&chain(&old)), Ok(Offer::Parted));
            }
        }
        // Nor after the renewal: there the old password is no way.
        let late = StepDraft::after(&held, T0).with(T2).by(T2, Some(W));
        assert_eq!(held.apply(&late), Err(StepError::UnknownWay));
    }
}

/// xorshift64, so that each run is the same.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) as usize % n
    }
}

/// Changed bytes never count and never panic, and a step whose signatures fit
/// what was changed keeps the account's promises or is refused.
#[test]
fn chain_takes_no_changed_step() {
    let state = after(
        three(),
        vec![(0, T, Some(W), change(|d| d.recovery(&sk(R + 1)).renew(1)))],
    );
    let good = next(&state, P1, Some(R), |d| d.remove(&pk(T)).renew(2).with(T2));
    assert!(state.apply(&good).is_ok());
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    for round in 0..1_500 {
        let mut signed = good.clone();
        for _ in 0..=dice.below(3) {
            let at = dice.below(signed.body.len());
            match dice.below(4) {
                0 => signed.body.truncate(at.max(1)),
                1 => signed.body.insert(at, dice.below(256) as u8),
                2 => drop(signed.body.remove(at)),
                _ => signed.body[at] ^= 1 << dice.below(8),
            }
            if signed.body.is_empty() {
                break;
            }
        }
        if signed.body == good.body {
            continue;
        }
        assert!(state.apply(&signed).is_err(), "round {round}");
        assert!(state.offer(std::slice::from_ref(&signed)).is_err());
        assert!(AccountState::begin(&signed).is_err());
        // As if its signers had meant it.
        let signed = sk(P1).sign(Purpose::AccountStep, signed.body);
        let signed = sk(R).sign_second(Purpose::AccountStep, signed).unwrap();
        if let Ok(after) = state.apply(&signed) {
            assert!(after.devices().len() <= MAX_DEVICES);
            assert!(after.device(&pk(P1)).is_some());
            // Cut short it may do less, but never half a renewal.
            let renewed = after.secrets() != state.secrets();
            let password = after.which_way(&pk(W + 1), T0).is_none();
            assert_eq!(password, renewed);
            assert!(renewed || after.device(&pk(T)).is_some());
        }
    }
}
