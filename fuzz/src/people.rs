//! The people of every target, with keys that never change, and the
//! signatures an input can't hold: a `Signed` whose signature is empty is
//! signed here by whoever its body names.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use moose_crypto::keys::{PublicKey, Purpose, Signer, SigningKey};
use moose_identity::chain::{AccountState, WayKind, consent, way_proof};
use moose_identity::recovery::RecoveryKey;
use moose_identity::secrets::Secrets;
use moose_proto::Message;
use moose_proto::v1::{self as pb, AccountStep, AddDevice, DeviceKind, Signed};

/// Who may write: the first four are members of the fixed communities, the
/// fifth may join, the sixth is a bot, and the last two lend others their
/// devices.
pub const PEOPLE: usize = 8;
pub const JOINER: usize = 4;
pub const BOT: usize = 5;
pub const SPARE: usize = 6;

/// When every account was made, before the fixed logs begin.
const MADE_AT: u64 = 90_000;

pub struct Person {
    n: usize,
    /// Signs the first step of the chain.
    account: SigningKey,
    pub device: SigningKey,
    /// The way that the password gives.
    pub password: SigningKey,
    pub recovery: RecoveryKey,
    /// What a renewal brings.
    pub next_password: SigningKey,
    pub next_recovery: RecoveryKey,
    pub secrets: Secrets,
    /// Devices that come onto the account later.
    more: [SigningKey; 3],
}

impl Person {
    /// The account's id.
    pub fn public(&self) -> PublicKey {
        self.account.public()
    }

    pub fn id(&self) -> Vec<u8> {
        self.public().to_vec()
    }

    /// This person's device, signing for them.
    pub fn signer(&self) -> Signer<'_> {
        Signer {
            account: self.public(),
            device: &self.device,
        }
    }

    /// The step the account begins with, unsigned. It lists the one device; a
    /// bot has no ways.
    pub fn first_step(&self) -> AccountStep {
        let bot = self.n == BOT;
        let way = |key: PublicKey| (!bot).then(|| way(&key));
        AccountStep {
            account: self.id(),
            made_at: MADE_AT,
            signer: self.id(),
            add: vec![AddDevice {
                sealed: if bot { vec![] } else { vec![7; 73] },
                ..adding(
                    &self.device.public(),
                    if bot {
                        DeviceKind::Bot
                    } else {
                        DeviceKind::App
                    },
                )
            }],
            password: way(self.password.public()),
            recovery: way(self.recovery.signing_key().public()),
            secrets: (!bot).then(|| traces(&self.secrets, self.n as u8)),
            ..Default::default()
        }
    }

    /// The step after the last one that `signer` takes, unsigned. Its place
    /// is filled in by [`step`].
    pub fn next_step(&self, signer: &SigningKey) -> AccountStep {
        AccountStep {
            account: self.id(),
            signer: signer.public().to_vec(),
            ..Default::default()
        }
    }

    /// Such a step that only adds a device more: the `n`th of three.
    pub fn another_step(&self, signer: &SigningKey, n: usize) -> AccountStep {
        AccountStep {
            add: vec![adding(&self.more[n].public(), DeviceKind::App)],
            ..self.next_step(signer)
        }
    }

    /// The account after its first step.
    pub fn chain(&self) -> &'static Arc<AccountState> {
        static CHAINS: OnceLock<Vec<Arc<AccountState>>> = OnceLock::new();
        let chains = CHAINS.get_or_init(|| {
            let begun = |person: &Person| {
                let body = person.first_step().encode_to_vec();
                let signed = step(&body, None).expect("it names its signers");
                Arc::new(AccountState::begin(&signed).expect("the fixed account stands"))
            };
            people().iter().map(begun).collect()
        });
        &chains[self.n]
    }

    pub fn steps(&self) -> Vec<Signed> {
        self.chain().signed()
    }
}

/// A way for a step to bring, without its proof.
pub fn way(key: &PublicKey) -> pb::Way {
    pb::Way {
        key: key.to_vec(),
        proof: vec![],
    }
}

/// A device for a step to add, without its consent.
pub fn adding(device: &PublicKey, kind: DeviceKind) -> AddDevice {
    AddDevice {
        key: device.to_vec(),
        kind: kind.into(),
        ..Default::default()
    }
}

/// What a step says of `secrets`, with `n` for the vault's key and its copies.
pub fn traces(secrets: &Secrets, n: u8) -> pb::Secrets {
    pb::Secrets {
        seal_key: secrets.newest().seal_key().to_vec(),
        vault_id: vec![n; 16],
        kept: vec![n; 32],
    }
}

pub fn people() -> &'static [Person; PEOPLE] {
    static PEOPLE_: OnceLock<[Person; PEOPLE]> = OnceLock::new();
    PEOPLE_.get_or_init(|| {
        std::array::from_fn(|n| {
            let seed = |what: u8| [what * 16 + n as u8 + 1; 32];
            Person {
                n,
                account: SigningKey::from_seed(&seed(0)),
                device: SigningKey::from_seed(&seed(1)),
                recovery: RecoveryKey::from_seed(seed(2)),
                next_recovery: RecoveryKey::from_seed(seed(3)),
                password: SigningKey::from_seed(&seed(4)),
                next_password: SigningKey::from_seed(&seed(5)),
                secrets: Secrets::first(seed(6)),
                more: [7, 8, 9].map(|what| SigningKey::from_seed(&seed(what))),
            }
        })
    })
}

/// The person whose account `id` is.
pub fn person(id: &[u8]) -> Option<&'static Person> {
    static BY_ID: OnceLock<BTreeMap<Vec<u8>, usize>> = OnceLock::new();
    let by_id = BY_ID.get_or_init(|| {
        people()
            .iter()
            .enumerate()
            .map(|(n, p)| (p.id(), n))
            .collect()
    });
    by_id.get(id).map(|&n| &people()[n])
}

/// The key whose public half an input names: of an account, a device or a
/// way.
pub fn holder(public: &[u8]) -> Option<&'static SigningKey> {
    static HOLDERS: OnceLock<BTreeMap<Vec<u8>, SigningKey>> = OnceLock::new();
    let holders = HOLDERS.get_or_init(|| {
        let all = people().iter().flat_map(|p| {
            let same = |key: &SigningKey| SigningKey::from_seed(&key.to_seed());
            let more = p.more.iter().map(same);
            let others = [
                same(&p.account),
                same(&p.device),
                same(&p.password),
                same(&p.next_password),
                p.recovery.signing_key(),
                p.next_recovery.signing_key(),
            ];
            others.into_iter().chain(more)
        });
        all.map(|key| (key.public().to_vec(), key)).collect()
    });
    holders.get(public)
}

/// An unsigned `Signed`, for an input: whoever its body names signs it.
pub fn unsigned(body: &impl Message) -> Signed {
    Signed {
        body: body.encode_to_vec(),
        signature: vec![],
        second: Vec::new(),
    }
}

fn signed_by(signed: &mut Signed, key: Option<&SigningKey>, purpose: Purpose) {
    if let Some(key) = key {
        *signed = key.sign(purpose, std::mem::take(&mut signed.body));
    }
}

/// The step in `body` as its signers would send it: what an input can't hold,
/// its place after `before` and the signatures, is filled in where it is
/// empty.
pub fn step(body: &[u8], before: Option<&AccountState>) -> Option<Signed> {
    let mut step = AccountStep::decode(body).ok()?;
    if let Some(before) = before
        && step.previous.is_empty()
    {
        step.previous = before.head().to_vec();
        step.number = before.number() + 1;
        if step.made_at == 0 {
            step.made_at = before.made_at();
        }
    }
    if let Ok(account) = PublicKey::from_bytes(&step.account) {
        for add in step.add.iter_mut().filter(|add| add.consent.is_empty()) {
            if let Some(key) = holder(&add.key) {
                add.consent = consent(&account, key);
            }
        }
        for (way, kind) in [
            (&mut step.password, WayKind::Password),
            (&mut step.recovery, WayKind::Recovery),
        ] {
            if let Some(way) = way
                && way.proof.is_empty()
                && let Some(key) = holder(&way.key)
            {
                way.proof = way_proof(&account, kind, step.number, &step.previous, key);
            }
        }
    }
    let signed = holder(&step.signer)?.sign(Purpose::AccountStep, step.encode_to_vec());
    match holder(&step.approver) {
        Some(way) => way.sign_second(Purpose::AccountStep, signed),
        None => Some(signed),
    }
}

/// Signs each of `steps` that holds no signature as the next after those
/// before it, the first after `held`.
pub fn steps(steps: &mut [Signed], held: Option<&AccountState>) {
    let mut state = held.cloned();
    for signed in steps {
        if signed.signature.is_empty()
            && let Some(complete) = step(&signed.body, state.as_ref())
        {
            *signed = complete;
        }
        let next = state.as_ref().and_then(|state| state.apply(signed).ok());
        // A chain may also begin anew, to part from the one held.
        state = next.or_else(|| AccountState::begin(signed).ok()).or(state);
    }
}

/// Signs with a recovery key: the first one where there is no signature, the
/// next one where it is a single byte.
pub fn hand_over(signed: &mut Signed) {
    let from = pb::HandOver::decode(signed.body.as_slice());
    let Some(person) = from.ok().and_then(|body| person(&body.from)) else {
        return;
    };
    let recovery = match signed.signature.len() {
        0 => &person.recovery,
        1 => &person.next_recovery,
        _ => return,
    };
    signed_by(signed, Some(&recovery.signing_key()), Purpose::HandOver);
}

/// Signs a bot's card by the device it names, and the steps it holds.
pub fn card(signed: &mut Signed) {
    if !signed.signature.is_empty() {
        return;
    }
    let Ok(mut body) = pb::BotCard::decode(signed.body.as_slice()) else {
        return;
    };
    steps(&mut body.steps, None);
    signed.body = body.encode_to_vec();
    signed_by(signed, holder(&body.device), Purpose::BotCard);
}

/// An inbox item as its sender's device would sign it, which it names where it
/// names none.
pub fn item(bytes: &[u8]) -> Signed {
    let mut signed = Signed {
        body: bytes.to_vec(),
        signature: vec![],
        second: Vec::new(),
    };
    if let Ok(mut item) = pb::InboxItem::decode(bytes) {
        if item.device.is_empty()
            && let Some(sender) = person(&item.sender)
        {
            item.device = sender.device.public().to_vec();
            signed.body = item.encode_to_vec();
        }
        signed_by(&mut signed, holder(&item.device), Purpose::InboxItem);
    }
    signed
}
