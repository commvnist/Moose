//! The people of every target, with keys that never change, and the
//! signatures an input can't hold: a `Signed` whose signature is empty is
//! signed here by whoever its body names.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use moose_crypto::keys::{Purpose, Signer, SigningKey};
use moose_identity::identity::{RecoveryKey, issue_device_certificate};
use moose_proto::Message;
use moose_proto::v1::{self as pb, Signed};

/// Who may write: the first four are members of the fixed communities, the
/// fifth may join, the sixth is a bot, and the last two are keys to rotate to.
pub const PEOPLE: usize = 8;
pub const JOINER: usize = 4;
pub const BOT: usize = 5;
pub const SPARE: usize = 6;

pub struct Person {
    pub key: SigningKey,
    pub device: SigningKey,
    pub recovery: RecoveryKey,
    /// The one a recovery change goes to.
    pub next_recovery: RecoveryKey,
}

impl Person {
    pub fn id(&self) -> Vec<u8> {
        self.key.public().to_vec()
    }

    /// This person's device, signing for them.
    pub fn signer(&self) -> Signer<'_> {
        Signer {
            account: self.key.public(),
            device: &self.device,
        }
    }

    pub fn certificate(&self) -> Signed {
        issue_device_certificate(&self.key, self.device.public(), "Laptop", 1)
    }

    /// This person's document, unsigned.
    pub fn document(&self, version: u64) -> pb::IdentityDocument {
        pb::IdentityDocument {
            identity_key: self.id(),
            recovery: Some(self.recovery.public()),
            address: "someone@home.example".into(),
            devices: vec![self.certificate()],
            version,
            display_name: "Someone".into(),
            ..Default::default()
        }
    }

    pub fn signed_document(&self, version: u64) -> Signed {
        self.key.sign(
            Purpose::IdentityDocument,
            self.document(version).encode_to_vec(),
        )
    }
}

/// What person `by` signs of standing behind the member key of person `member`.
pub fn binding(by: usize, member: usize) -> pb::MemberBinding {
    let document = people()[by].document(1);
    pb::MemberBinding {
        identity_key: document.identity_key,
        member_key: people()[member].id(),
        recovery: document.recovery,
        address: document.address,
        display_name: document.display_name,
        version: document.version,
        salt: moose_identity::member::salt(&people()[member].key).to_vec(),
    }
}

pub fn people() -> &'static [Person; PEOPLE] {
    static PEOPLE_: OnceLock<[Person; PEOPLE]> = OnceLock::new();
    PEOPLE_.get_or_init(|| {
        std::array::from_fn(|n| {
            let seed = |what: u8| [what * 16 + n as u8 + 1; 32];
            Person {
                key: SigningKey::from_seed(&seed(0)),
                device: SigningKey::from_seed(&seed(1)),
                recovery: RecoveryKey::from_seed(seed(2)),
                next_recovery: RecoveryKey::from_seed(seed(3)),
            }
        })
    })
}

/// The person whose identity key `id` is.
pub fn person(id: &[u8]) -> Option<&'static Person> {
    static BY_KEY: OnceLock<BTreeMap<Vec<u8>, usize>> = OnceLock::new();
    let by_key = BY_KEY.get_or_init(|| {
        people()
            .iter()
            .enumerate()
            .map(|(n, p)| (p.id(), n))
            .collect()
    });
    by_key.get(id).map(|&n| &people()[n])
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

/// Signs `signed`, unless it holds a signature, with the identity key
/// `named` reads from its body.
pub fn by_identity<M: Message + Default>(
    signed: &mut Signed,
    purpose: Purpose,
    named: impl FnOnce(&M) -> &[u8],
) {
    if signed.signature.is_empty()
        && let Ok(body) = M::decode(signed.body.as_slice())
    {
        signed_by(signed, person(named(&body)).map(|p| &p.key), purpose);
    }
}

/// Signs an identity document, and what it holds.
pub fn document(signed: &mut Signed) {
    if !signed.signature.is_empty() {
        return;
    }
    let Ok(mut body) = pb::IdentityDocument::decode(signed.body.as_slice()) else {
        return;
    };
    let unsigned = |s: &Signed| s.signature.is_empty();
    if body.devices.iter().any(unsigned) || body.recovery_changes.iter().any(unsigned) {
        for device in &mut body.devices {
            by_identity(
                device,
                Purpose::DeviceCertificate,
                |c: &pb::DeviceCertificate| &c.identity_key,
            );
        }
        body.recovery_changes.iter_mut().for_each(recovery_change);
        signed.body = body.encode_to_vec();
    }
    let signer = person(&body.identity_key).map(|p| &p.key);
    signed_by(signed, signer, Purpose::IdentityDocument);
}

/// Signs with a recovery key: the first one where there is no signature, the
/// next one where it is a single byte.
fn by_recovery(
    signed: &mut Signed,
    purpose: Purpose,
    whose: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) {
    if signed.signature.len() > 1 {
        return;
    }
    let Some(person) = whose(&signed.body).and_then(|id| person(&id)) else {
        return;
    };
    let recovery = if signed.signature.is_empty() {
        &person.recovery
    } else {
        &person.next_recovery
    };
    signed_by(signed, Some(&recovery.signing_key()), purpose);
}

pub fn recovery_change(signed: &mut Signed) {
    by_recovery(signed, Purpose::RecoveryChange, |body| {
        Some(pb::RecoveryChange::decode(body).ok()?.identity_key)
    });
}

pub fn rotation(signed: &mut Signed) {
    by_recovery(signed, Purpose::RotationStatement, |body| {
        Some(pb::RotationStatement::decode(body).ok()?.old_identity_key)
    });
}

pub fn hand_over(signed: &mut Signed) {
    by_recovery(signed, Purpose::HandOver, |body| {
        Some(pb::HandOver::decode(body).ok()?.from)
    });
}

/// Signs a bot's card by its device, and the document it holds by its identity.
pub fn card(signed: &mut Signed) {
    if !signed.signature.is_empty() {
        return;
    }
    let Ok(mut body) = pb::BotCard::decode(signed.body.as_slice()) else {
        return;
    };
    let Some(own) = &mut body.identity_document else {
        return;
    };
    let Ok(named) = pb::IdentityDocument::decode(own.body.as_slice()) else {
        return;
    };
    document(own);
    signed.body = body.encode_to_vec();
    let signer = person(&named.identity_key).map(|p| &p.device);
    signed_by(signed, signer, Purpose::BotCard);
}
