//! An account: an id and a chain of signed steps.
//!
//! The id is a public key whose private half signs step 0 and is then thrown
//! away, so nothing stands above the rules here. Every step names the one
//! before it. A device signs it, and the account's server, the logs it stands
//! in and every app judge it by [`AccountState::apply`]:
//!
//! | What a step does | Who signs |
//! |---|---|
//! | adds a device, signs its own device out | a listed device |
//! | adds its own device | that device, and a way |
//! | takes off another device, brings a new password or recovery key | a listed device or one that adds itself, and a way |
//!
//! A *way* is the password's key or the recovery key ([`crate::ways`]). What
//! stands in the last row is a *renewal*: it always brings a new password key
//! and new secrets, so nobody who was taken off knows what counts afterwards.
//! A recovery key that the old one brings counts at once. One that the
//! password brings waits for [`WAIT`], and not at all once the device that
//! brought it is gone.
//!
//! Two chains of one account can part, when a server was put back to an older
//! state or two devices signed at once. The one held stays, unless the other
//! was renewed after the parting and the one held wasn't
//! ([`AccountState::offer`]).
//!
//! Dates are the signers' own. Nothing here knows the time: whoever takes a
//! step in asks [`AccountState::ahead_of`] first.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use moose_proto::v1::{self as pb, AccountStep, DeviceKind, Signed};
use moose_proto::{MAX_NUMBER, Message};
use sha2::{Digest, Sha256};

use moose_crypto::keys::{KeyError, PublicKey, Purpose, SigningKey};
use moose_crypto::sealed_box;

/// The most steps a chain has.
pub const MAX_STEPS: usize = 256;
/// From this number on a step needs a way's signature, so that a device alone
/// can't use up those that take it off.
pub const WAYS_ONLY_FROM: usize = 192;
/// The most devices listed at a time.
pub const MAX_DEVICES: usize = 20;
/// The longest body of a step: room for one that takes off every device and
/// brings all there is to bring.
pub const MAX_STEP_BYTES: usize = 2048;
/// How long a recovery key waits that the password brought, in seconds.
pub const WAIT: u64 = 7 * 24 * 60 * 60;
/// How far a step may be dated ahead of a clock that is right, in seconds.
pub const CLOCK_SLACK: u64 = 5 * 60;
/// What is sealed for the account's own devices beside each.
const MAX_SEALED: usize = 128;

pub type StepHash = [u8; 32];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum StepError {
    #[error("the step can't be read")]
    Malformed,
    #[error("the step or the chain is too long")]
    TooLong,
    #[error("the step is another account's")]
    OtherAccount,
    #[error("the step doesn't follow on the last one")]
    Order,
    #[error("the step is dated before the last one, or beyond every calendar")]
    Date,
    #[error("the step is signed by a device that the account doesn't list")]
    UnknownDevice,
    #[error("the step is approved by a key that is no way of the account's")]
    UnknownWay,
    #[error("the step needs the password or the recovery key")]
    NeedsWay,
    #[error("the step needs a new password and new secrets")]
    NeedsRenewal,
    #[error("the step does what can't be done together, or nothing")]
    Contradiction,
    #[error("a key or secret in the step was used before")]
    UsedBefore,
    #[error("the step adds a device of a kind that the account can't have")]
    Kind,
    #[error("the account would list more devices than it may")]
    TooManyDevices,
    #[error("a new recovery key waits already")]
    Waits,
    #[error("a signature in the step is not good: {0}")]
    Signature(#[from] KeyError),
}

/// Which of the two ways.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WayKind {
    Password,
    Recovery,
}

/// A device that the chain lists now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// The device that let it in. None for the account's first, and for one
    /// that came in by a way.
    pub let_in_by: Option<PublicKey>,
    pub kind: DeviceKind,
    /// What the account's own devices know of it.
    pub sealed: Vec<u8>,
    /// Unix seconds.
    pub added_at: u64,
    /// The number of the step that added it.
    pub added_in: u32,
}

/// A recovery key that waits for its day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub key: PublicKey,
    /// Unix seconds; from [`Waiting::due`] on the key counts.
    pub since: u64,
    /// The device that brought it.
    pub by: PublicKey,
}

impl Waiting {
    pub fn due(&self) -> u64 {
        self.since.saturating_add(WAIT)
    }
}

/// The recovery keys that the account's vault key is sealed for since its last
/// renewal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SealedFor {
    pub counts: PublicKey,
    pub waits: Option<PublicKey>,
}

/// The public traces of the account's newest secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Secrets {
    /// What is sent to the person is sealed to this X25519 key.
    pub seal_key: [u8; 32],
    /// [`crate::ways::vault_id`] of the vault key that is right.
    pub vault_id: [u8; 16],
    /// SHA-256 over the password's record and the wrapped vault keys.
    pub kept: [u8; 32],
}

/// What a chain offered by somebody is to who holds another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// It holds nothing new.
    Known,
    /// It goes on from the one held.
    Newer(AccountState),
    /// It parted from the one held and takes its place. What the one held has
    /// after the parting never was: a device added there isn't listed.
    Replaces(AccountState),
    /// It parted from the one held, which stays.
    Parted,
}

/// A device that left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Left {
    let_in_by: Option<PublicKey>,
    /// When the step is dated that took it off.
    at: u64,
}

/// An account after the steps taken so far, which it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountState {
    account: PublicKey,
    steps: Vec<Arc<Signed>>,
    hashes: Vec<StepHash>,
    made_at: u64,
    bot: bool,
    devices: BTreeMap<PublicKey, Device>,
    gone: BTreeMap<PublicKey, Left>,
    /// Every key this chain ever named as the account, a device or a way: none
    /// comes a second time, in whatever place.
    used: BTreeSet<PublicKey>,
    used_seal_keys: BTreeSet<[u8; 32]>,
    used_vault_ids: BTreeSet<[u8; 16]>,
    password: Option<PublicKey>,
    recovery: Option<PublicKey>,
    /// The newest recovery key where the password alone brought it, whether it
    /// waits or counts by now.
    by_password: Option<Waiting>,
    sealed_for: Option<SealedFor>,
    secrets: Option<Secrets>,
    /// The number of the last renewal; 0 where there was none.
    renewal: usize,
    owes_renewal: bool,
    browser: Option<u64>,
}

pub fn step_hash(body: &[u8]) -> StepHash {
    Sha256::digest(body).into()
}

fn key(bytes: &[u8]) -> Result<PublicKey, StepError> {
    PublicKey::from_bytes(bytes).map_err(|_| StepError::Malformed)
}

fn open(signed: &Signed) -> Result<AccountStep, StepError> {
    if signed.body.len() > MAX_STEP_BYTES {
        return Err(StepError::TooLong);
    }
    AccountStep::decode(signed.body.as_slice()).map_err(|_| StepError::Malformed)
}

fn consent_body(account: &PublicKey, device: &PublicKey) -> Vec<u8> {
    [account.as_bytes().as_slice(), device.as_bytes()].concat()
}

/// A new device's signature that it may be listed for `account`.
pub fn consent(account: &PublicKey, device: &SigningKey) -> Vec<u8> {
    let body = consent_body(account, &device.public());
    device.sign(Purpose::DeviceConsent, body).signature
}

/// All of fixed length. `previous` is zeros for step 0, which no step's hash is.
fn proof_body(account: &PublicKey, kind: WayKind, number: u32, previous: &[u8]) -> Vec<u8> {
    let kind = match kind {
        WayKind::Password => 1,
        WayKind::Recovery => 2,
    };
    let mut hash = [0; 32];
    if previous.len() == hash.len() {
        hash.copy_from_slice(previous);
    }
    [
        account.as_bytes().as_slice(),
        &[kind],
        &number.to_be_bytes(),
        &hash,
    ]
    .concat()
}

/// A new way's signature that it is one of `account`'s from step `number` on,
/// which follows on the step with the hash `previous`.
pub fn way_proof(
    account: &PublicKey,
    kind: WayKind,
    number: u32,
    previous: &[u8],
    way: &SigningKey,
) -> Vec<u8> {
    let body = proof_body(account, kind, number, previous);
    way.sign(Purpose::WayProof, body).signature
}

fn detached(body: Vec<u8>, signature: &[u8]) -> Signed {
    Signed {
        body,
        signature: signature.to_vec(),
        second: Vec::new(),
    }
}

/// What a step brings, read and checked for its form.
struct Brought {
    device: Option<(PublicKey, Device)>,
    password: Option<PublicKey>,
    recovery: Option<PublicKey>,
    secrets: Option<Secrets>,
}

impl Brought {
    /// Checks everything that needs nothing from before but the account's id.
    fn read(
        step: &AccountStep,
        account: &PublicKey,
        let_in_by: Option<PublicKey>,
    ) -> Result<Self, StepError> {
        let device = match step.add.as_slice() {
            [] => None,
            [add] => {
                let kind = DeviceKind::try_from(add.kind).map_err(|_| StepError::Kind)?;
                if kind == DeviceKind::Unspecified {
                    return Err(StepError::Kind);
                }
                if add.sealed.len() > MAX_SEALED {
                    return Err(StepError::TooLong);
                }
                let device = Device {
                    let_in_by,
                    kind,
                    sealed: add.sealed.clone(),
                    added_at: step.made_at,
                    added_in: step.number,
                };
                Some((key(&add.key)?, device))
            }
            _ => return Err(StepError::Contradiction),
        };
        let way = |way: &Option<pb::Way>| way.as_ref().map(|w| key(&w.key)).transpose();
        let (password, recovery) = (way(&step.password)?, way(&step.recovery)?);
        let secrets = (step.secrets.as_ref().map(Secrets::read)).transpose()?;
        // One key has one place.
        let named = [device.as_ref().map(|(key, _)| *key), password, recovery];
        let mut apart = BTreeSet::from([*account]);
        if !named.into_iter().flatten().all(|key| apart.insert(key)) {
            return Err(StepError::UsedBefore);
        }
        Ok(Self {
            device,
            password,
            recovery,
            secrets,
        })
    }

    /// Checks that the new keys' holders agree to where they stand.
    fn verify(&self, step: &AccountStep, account: &PublicKey) -> Result<(), StepError> {
        if let (Some((key, _)), [add]) = (&self.device, step.add.as_slice()) {
            let body = consent_body(account, key);
            key.verify(Purpose::DeviceConsent, &detached(body, &add.consent))?;
        }
        for (key, way, kind) in [
            (&self.password, &step.password, WayKind::Password),
            (&self.recovery, &step.recovery, WayKind::Recovery),
        ] {
            if let (Some(key), Some(way)) = (key, way) {
                let body = proof_body(account, kind, step.number, &step.previous);
                key.verify(Purpose::WayProof, &detached(body, &way.proof))?;
            }
        }
        Ok(())
    }
}

impl Secrets {
    fn read(secrets: &pb::Secrets) -> Result<Self, StepError> {
        let bad = |_| StepError::Malformed;
        Ok(Self {
            seal_key: sealed_box::seal_key(&secrets.seal_key).ok_or(StepError::Malformed)?,
            vault_id: secrets.vault_id.as_slice().try_into().map_err(bad)?,
            kept: secrets.kept.as_slice().try_into().map_err(bad)?,
        })
    }
}

impl AccountState {
    /// The account that step 0 begins.
    pub fn begin(signed: &Signed) -> Result<Self, StepError> {
        let step = open(signed)?;
        let account = key(&step.account)?;
        if step.number != 0 || !step.previous.is_empty() {
            return Err(StepError::Order);
        }
        if step.made_at > MAX_NUMBER {
            return Err(StepError::Date);
        }
        if step.signer != step.account {
            return Err(StepError::UnknownDevice);
        }
        if !step.approver.is_empty() || !step.remove.is_empty() {
            return Err(StepError::Contradiction);
        }
        let brought = Brought::read(&step, &account, None)?;
        let Some((_, device)) = &brought.device else {
            return Err(StepError::Contradiction);
        };
        // A bot has no ways, and everybody else has both.
        let bot = device.kind == DeviceKind::Bot;
        let all = brought.password.is_some() && brought.recovery.is_some();
        let none = brought.password.is_none() && brought.recovery.is_none();
        if bot && !none {
            return Err(StepError::Kind);
        }
        if !bot && !(all && brought.secrets.is_some()) {
            return Err(StepError::NeedsWay);
        }
        account.verify(Purpose::AccountStep, signed)?;
        brought.verify(&step, &account)?;
        let browser = (device.kind == DeviceKind::Browser).then_some(step.made_at);
        let mut state = Self {
            account,
            steps: vec![],
            hashes: vec![],
            made_at: step.made_at,
            bot,
            devices: BTreeMap::new(),
            gone: BTreeMap::new(),
            used: BTreeSet::from([account]),
            used_seal_keys: BTreeSet::new(),
            used_vault_ids: BTreeSet::new(),
            password: None,
            recovery: brought.recovery,
            by_password: None,
            sealed_for: brought.recovery.map(|counts| SealedFor {
                counts,
                waits: None,
            }),
            secrets: None,
            renewal: 0,
            owes_renewal: false,
            browser,
        };
        state.used.extend(brought.recovery);
        state.keep(signed, &step, brought);
        Ok(state)
    }

    /// The account after all of `steps`, from step 0 on.
    pub fn replay(steps: &[Signed]) -> Result<Self, StepError> {
        if steps.len() > MAX_STEPS {
            return Err(StepError::TooLong);
        }
        let (first, rest) = steps.split_first().ok_or(StepError::Order)?;
        let mut state = Self::begin(first)?;
        for step in rest {
            state.advance(step)?;
        }
        Ok(state)
    }

    /// The account after one more step. Whether its date lies ahead is the
    /// caller's to ask ([`Self::ahead_of`]).
    pub fn apply(&self, signed: &Signed) -> Result<Self, StepError> {
        let mut state = self.clone();
        state.advance(signed)?;
        Ok(state)
    }

    /// Takes one more step; changes nothing where it is refused.
    fn advance(&mut self, signed: &Signed) -> Result<(), StepError> {
        let step = open(signed)?;
        if step.account != self.account.as_bytes() {
            return Err(StepError::OtherAccount);
        }
        let number = self.steps.len();
        if number >= MAX_STEPS {
            return Err(StepError::TooLong);
        }
        if usize::try_from(step.number) != Ok(number) || step.previous != self.head() {
            return Err(StepError::Order);
        }
        if step.made_at < self.made_at || step.made_at > MAX_NUMBER {
            return Err(StepError::Date);
        }
        let signer = key(&step.signer)?;
        let approver = match step.approver.as_slice() {
            [] => None,
            bytes => {
                let way = key(bytes)?;
                let kind = self.which_way(&way, step.made_at);
                Some((way, kind.ok_or(StepError::UnknownWay)?))
            }
        };
        if approver.is_none() && number >= WAYS_ONLY_FROM {
            return Err(StepError::NeedsWay);
        }

        let listed = self.devices.contains_key(&signer);
        let brought = Brought::read(&step, &self.account, listed.then_some(signer))?;
        let adds_itself = (brought.device.as_ref()).is_some_and(|(key, _)| *key == signer);
        if !listed && !adds_itself {
            return Err(StepError::UnknownDevice);
        }
        if !listed && approver.is_none() {
            return Err(StepError::NeedsWay);
        }

        let mut removed = BTreeSet::new();
        for bytes in &step.remove {
            let device = key(bytes)?;
            if !self.devices.contains_key(&device) {
                return Err(StepError::UnknownDevice);
            }
            if !removed.insert(device) {
                return Err(StepError::Contradiction);
            }
        }
        let new_keys = brought.password.is_some() || brought.secrets.is_some();
        let renews = new_keys || brought.recovery.is_some();
        if removed.contains(&signer) {
            // Signing out is all that such a step does.
            let more = renews || brought.device.is_some();
            if more || removed.len() > 1 {
                return Err(StepError::Contradiction);
            }
        } else if renews || !removed.is_empty() {
            if approver.is_none() {
                return Err(StepError::NeedsWay);
            }
            if brought.password.is_none() || brought.secrets.is_none() {
                return Err(StepError::NeedsRenewal);
            }
        } else if brought.device.is_none() {
            return Err(StepError::Contradiction);
        }

        if let Some((_, device)) = &brought.device {
            if (device.kind == DeviceKind::Bot) != self.bot {
                return Err(StepError::Kind);
            }
            if self.devices.len() - removed.len() >= MAX_DEVICES {
                return Err(StepError::TooManyDevices);
            }
        }
        let device = brought.device.as_ref().map(|(key, _)| *key);
        let brings = brought.device.as_ref().map(|(_, device)| device.kind);
        let signs = self.devices.get(&signer).map(|device| device.kind);
        let (renewed, signs) = (brought.secrets.is_some(), signs.or(brings));
        let in_browser = brings == Some(DeviceKind::Browser)
            || (approver.is_some() && signs == Some(DeviceKind::Browser));
        let named = [device, brought.password, brought.recovery];
        if named.iter().flatten().any(|key| self.used.contains(key)) {
            return Err(StepError::UsedBefore);
        }
        if let Some(secrets) = &brought.secrets
            && (self.used_seal_keys.contains(&secrets.seal_key)
                || self.used_vault_ids.contains(&secrets.vault_id))
        {
            return Err(StepError::UsedBefore);
        }

        let mut recovery = self.way(WayKind::Recovery, step.made_at);
        // What still waits goes with the device that brought it.
        let waits = |w: &Waiting| step.made_at < w.due();
        let mut by_password = (self.by_password).filter(|w| !(waits(w) && removed.contains(&w.by)));
        match (brought.recovery, approver) {
            (Some(new), Some((_, WayKind::Recovery))) => {
                recovery = Some(new);
                by_password = None;
            }
            (Some(_), _) if by_password.as_ref().is_some_and(waits) => {
                return Err(StepError::Waits);
            }
            (Some(key), _) => {
                by_password = Some(Waiting {
                    key,
                    since: step.made_at,
                    by: signer,
                });
            }
            (None, _) => {}
        }

        match &approver {
            Some((way, _)) => signer.verify_both(Purpose::AccountStep, way, signed)?,
            None => signer.verify(Purpose::AccountStep, signed)?,
        };
        brought.verify(&step, &self.account)?;

        // Nothing fails from here on.
        for device in &removed {
            if let Some(was) = self.devices.remove(device) {
                let left = Left {
                    let_in_by: was.let_in_by,
                    at: step.made_at,
                };
                self.gone.insert(*device, left);
            }
        }
        if removed.contains(&signer) {
            self.owes_renewal = !self.bot;
        }
        (self.recovery, self.by_password) = (recovery, by_password);
        self.used.extend(brought.recovery);
        if in_browser {
            self.browser = Some(step.made_at);
        } else if renewed {
            self.browser = None;
        }
        if renewed {
            self.sealed_for = self.recovery.map(|counts| SealedFor {
                counts,
                waits: self.waiting(step.made_at).map(|w| w.key),
            });
            self.renewal = number;
            self.owes_renewal = false;
        }
        self.keep(signed, &step, brought);
        Ok(())
    }

    /// Takes over what a step that counts brings, but for the recovery key.
    fn keep(&mut self, signed: &Signed, step: &AccountStep, brought: Brought) {
        if let Some((key, device)) = brought.device {
            self.used.insert(key);
            self.devices.insert(key, device);
        }
        if let Some(password) = brought.password {
            self.used.insert(password);
            self.password = Some(password);
        }
        if let Some(secrets) = brought.secrets {
            self.used_seal_keys.insert(secrets.seal_key);
            self.used_vault_ids.insert(secrets.vault_id);
            self.secrets = Some(secrets);
        }
        self.made_at = step.made_at;
        self.hashes.push(step_hash(&signed.body));
        self.steps.push(Arc::new(signed.clone()));
    }

    /// What the chain in `steps` is to who holds this one. `steps` follow on
    /// each other and may begin anywhere up to where this chain ends; to take
    /// its place they have to reach back to the parting.
    ///
    /// The other chain wins where it was renewed after the parting and this
    /// one wasn't. So a removal that comes back after a restore beats what a
    /// device signed without it, wherever in its chain it stands, and nobody
    /// who knows an old way undoes a renewal. Every log and app decides alike.
    pub fn offer(&self, steps: &[Signed]) -> Result<Offer, StepError> {
        if steps.len() > MAX_STEPS || steps.iter().any(|s| s.body.len() > MAX_STEP_BYTES) {
            return Err(StepError::TooLong);
        }
        let Some(first) = steps.first() else {
            return Ok(Offer::Known);
        };
        let first = open(first)?;
        if first.account != self.account.as_bytes() {
            return Err(StepError::OtherAccount);
        }
        let from = usize::try_from(first.number).map_err(|_| StepError::Order)?;
        let held = self.hashes.get(from..).ok_or(StepError::Order)?;
        let same = (steps.iter().zip(held))
            .take_while(|(step, hash)| step_hash(&step.body) == **hash)
            .count();
        let new = &steps[same..];
        let parting = from + same;
        if new.is_empty() {
            return Ok(Offer::Known);
        }
        if parting == 0 {
            // The id's own key is gone after step 0, so there is one beginning.
            return Err(StepError::Order);
        }
        let parted = parting < self.steps.len();
        let mut other = match parted {
            true => self.before(parting)?,
            false => self.clone(),
        };
        for step in new {
            other.advance(step)?;
        }
        Ok(if !parted {
            Offer::Newer(other)
        } else if self.renewal < parting && other.renewal >= parting {
            Offer::Replaces(other)
        } else {
            Offer::Parted
        })
    }

    /// What all of `other`'s chain is to who holds this one ([`Self::offer`]).
    pub fn offer_all(&self, other: &Self) -> Result<Offer, StepError> {
        if self.account == other.account && self.reaches(other.number(), other.head()) {
            return Ok(Offer::Known);
        }
        self.offer(&other.signed())
    }

    /// The whole chain, as it is sent.
    pub fn signed(&self) -> Vec<Signed> {
        self.signed_after(0)
    }

    /// As it is sent to who holds the first `skip` steps.
    pub fn to_proto(&self, skip: usize) -> pb::Account {
        pb::Account {
            account: self.account.to_vec(),
            steps: self.signed_after(skip),
        }
    }

    /// The chain without its first `skip` steps.
    pub fn signed_after(&self, skip: usize) -> Vec<Signed> {
        let steps = self.steps.iter().skip(skip);
        steps.map(|step| Signed::clone(step)).collect()
    }

    /// This account as it was before step `number`, which isn't 0.
    fn before(&self, number: usize) -> Result<Self, StepError> {
        let (first, rest) = self.steps[..number].split_first().ok_or(StepError::Order)?;
        let mut state = Self::begin(first)?;
        for step in rest {
            state.advance(step)?;
        }
        Ok(state)
    }

    /// The account's id.
    pub fn account(&self) -> &PublicKey {
        &self.account
    }

    /// All steps, from step 0 on.
    pub fn steps(&self) -> &[Arc<Signed>] {
        &self.steps
    }

    /// The hash of the newest step.
    pub fn head(&self) -> &StepHash {
        self.hashes.last().expect("step 0 is always there")
    }

    /// The newest step's number.
    pub fn number(&self) -> u32 {
        (self.steps.len() - 1) as u32
    }

    /// Whether the chain holds the step `number` with this hash: what a device
    /// that was just let in asks of the first chain it is shown.
    pub fn reaches(&self, number: u32, hash: &StepHash) -> bool {
        usize::try_from(number).is_ok_and(|n| self.hashes.get(n) == Some(hash))
    }

    /// The newest step's date, in Unix seconds.
    pub fn made_at(&self) -> u64 {
        self.made_at
    }

    /// Whether the newest step is dated ahead of `now`. Nobody takes such a
    /// chain in: it would let a recovery key count too soon, and keep every
    /// step with the right date out.
    pub fn ahead_of(&self, now: u64) -> bool {
        self.made_at > now.saturating_add(CLOCK_SLACK)
    }

    pub fn device(&self, key: &PublicKey) -> Option<&Device> {
        self.devices.get(key)
    }

    /// Whether `key` is a device that left.
    pub fn was_device(&self, key: &PublicKey) -> bool {
        self.gone.contains_key(key)
    }

    /// When the step is dated that took `key` off.
    pub fn removed_at(&self, key: &PublicKey) -> Option<u64> {
        self.gone.get(key).map(|left| left.at)
    }

    /// Whether `key` is a device listed now, or was taken off no earlier than
    /// `at`, give or take what clocks may differ by.
    pub fn had_device(&self, key: &PublicKey, at: u64) -> bool {
        self.devices.contains_key(key)
            || self
                .removed_at(key)
                .is_some_and(|left| at <= left.saturating_add(CLOCK_SLACK))
    }

    /// Every device that is listed now or was.
    pub fn devices_ever(&self) -> impl Iterator<Item = &PublicKey> {
        self.devices.keys().chain(self.gone.keys())
    }

    /// The devices listed now.
    pub fn devices(&self) -> &BTreeMap<PublicKey, Device> {
        &self.devices
    }

    /// The listed devices that `device` let in, also through others, whether
    /// those are still listed or not.
    pub fn let_in_by(&self, device: &PublicKey) -> BTreeSet<PublicKey> {
        let listed = self.devices.iter().map(|(key, d)| (key, &d.let_in_by));
        let left = self.gone.iter().map(|(key, left)| (key, &left.let_in_by));
        let all: Vec<_> = listed.chain(left).collect();
        let mut found = BTreeSet::from([*device]);
        // Each round finds one at least, and there are at most MAX_STEPS.
        loop {
            let before = found.len();
            for (key, by) in &all {
                if by.is_some_and(|by| found.contains(&by)) {
                    found.insert(**key);
                }
            }
            if found.len() == before {
                break;
            }
        }
        found.retain(|key| key != device && self.devices.contains_key(key));
        found
    }

    /// The way's key that counts for what is signed at `at`, which isn't
    /// before the newest step. A bot has none.
    pub fn way(&self, kind: WayKind, at: u64) -> Option<PublicKey> {
        match (kind, &self.by_password) {
            (WayKind::Password, _) => self.password,
            (WayKind::Recovery, Some(waiting)) if at >= waiting.due() => Some(waiting.key),
            (WayKind::Recovery, _) => self.recovery,
        }
    }

    /// Which way `key` is for what is signed at `at`, if it is one.
    pub fn which_way(&self, key: &PublicKey, at: u64) -> Option<WayKind> {
        [WayKind::Password, WayKind::Recovery]
            .into_iter()
            .find(|kind| self.way(*kind, at) == Some(*key))
    }

    /// The recovery key that still waits at `at`.
    pub fn waiting(&self, at: u64) -> Option<&Waiting> {
        self.by_password.as_ref().filter(|w| at < w.due())
    }

    /// The account's newest recovery key where the password alone brought it,
    /// whether it waits or counts by now.
    pub fn recovery_by_password(&self) -> Option<&Waiting> {
        self.by_password.as_ref()
    }

    /// The recovery keys that the newest renewal sealed the vault key for.
    /// Which of them counts is for [`Self::way`] to say. None for a bot.
    pub fn sealed_for(&self) -> Option<&SealedFor> {
        self.sealed_for.as_ref()
    }

    /// None for a bot that named none.
    pub fn secrets(&self) -> Option<&Secrets> {
        self.secrets.as_ref()
    }

    /// Whether a device signed out that knows the newest secrets.
    pub fn owes_renewal(&self) -> bool {
        self.owes_renewal
    }

    /// When a browser last came onto the account or used one of its ways, Unix
    /// seconds; None where an app renewed the account since. The page that a
    /// browser runs comes from the server, which could read there what is
    /// typed. Devices say of themselves what they are, so this is for the
    /// account's own people to be told, and nothing else goes by it.
    pub fn browser_at(&self) -> Option<u64> {
        self.browser
    }

    pub fn is_bot(&self) -> bool {
        self.bot
    }
}

/// A step that is being made. Whether it counts is for
/// [`AccountState::apply`] to say.
pub struct StepDraft {
    account: PublicKey,
    step: AccountStep,
}

impl StepDraft {
    /// Step 0 of a new account, with what `fill` adds to it. The key that
    /// signs it is made here and wiped: nobody ever has it.
    pub fn begin(made_at: u64, fill: impl FnOnce(Self) -> Self) -> Signed {
        Self::begin_by(&SigningKey::generate(), made_at, fill)
    }

    fn begin_by(key: &SigningKey, made_at: u64, fill: impl FnOnce(Self) -> Self) -> Signed {
        let account = key.public();
        let step = AccountStep {
            account: account.to_vec(),
            made_at,
            ..Default::default()
        };
        fill(Self { account, step }).sign(key)
    }

    /// The step after `state`'s newest. Where the clock says less than that
    /// one's date, it has the same.
    pub fn after(state: &AccountState, now: u64) -> Self {
        let step = AccountStep {
            account: state.account.to_vec(),
            number: state.number() + 1,
            previous: state.head().to_vec(),
            made_at: now.max(state.made_at),
            ..Default::default()
        };
        Self {
            account: state.account,
            step,
        }
    }

    /// The account's id, for what a new device signs ([`consent`]).
    pub fn account(&self) -> &PublicKey {
        &self.account
    }

    pub fn add(
        mut self,
        device: &PublicKey,
        consent: Vec<u8>,
        sealed: Vec<u8>,
        kind: DeviceKind,
    ) -> Self {
        self.step.add.push(pb::AddDevice {
            key: device.to_vec(),
            consent,
            sealed,
            kind: kind.into(),
        });
        self
    }

    pub fn remove(mut self, device: &PublicKey) -> Self {
        self.step.remove.push(device.to_vec());
        self
    }

    fn proven(&self, way: &SigningKey, kind: WayKind) -> pb::Way {
        pb::Way {
            key: way.public().to_vec(),
            proof: way_proof(
                &self.account,
                kind,
                self.step.number,
                &self.step.previous,
                way,
            ),
        }
    }

    pub fn password(mut self, way: &SigningKey) -> Self {
        self.step.password = Some(self.proven(way, WayKind::Password));
        self
    }

    pub fn recovery(mut self, way: &SigningKey) -> Self {
        self.step.recovery = Some(self.proven(way, WayKind::Recovery));
        self
    }

    pub fn secrets(mut self, secrets: &Secrets) -> Self {
        self.step.secrets = Some(pb::Secrets {
            seal_key: secrets.seal_key.to_vec(),
            vault_id: secrets.vault_id.to_vec(),
            kept: secrets.kept.to_vec(),
        });
        self
    }

    /// Signed by `device` alone.
    pub fn sign(mut self, device: &SigningKey) -> Signed {
        self.step.signer = device.public().to_vec();
        device.sign(Purpose::AccountStep, self.step.encode_to_vec())
    }

    /// Signed by `device`, and approved by `way`.
    pub fn sign_with(mut self, device: &SigningKey, way: &SigningKey) -> Signed {
        self.step.approver = way.public().to_vec();
        let signed = self.sign(device);
        way.sign_second(Purpose::AccountStep, signed)
            .expect("a step may have a second signature")
    }
}

#[cfg(test)]
mod tests;
