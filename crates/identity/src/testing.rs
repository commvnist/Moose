//! For tests and the measuring of a log: a person with an account, its devices
//! and both of its ways.

use moose_crypto::keys::{PublicKey, Signer, SigningKey};
use moose_proto::v1::{DeviceKind, Signed};

use crate::account::VaultKey;
use crate::chain::{AccountState, Secrets as Traces, StepDraft, consent};
use crate::details::Details;
use crate::recovery::RecoveryKey;
use crate::secrets::Secrets;
use crate::ways::vault_id;

/// Somebody and all that they hold.
pub struct Person {
    /// What they are called where they come in. Their account doesn't say it.
    pub name: String,
    /// The device that signs for them.
    pub device: SigningKey,
    /// The password's key.
    pub password: SigningKey,
    pub recovery: RecoveryKey,
    pub secrets: Secrets,
    pub vault: VaultKey,
    pub state: AccountState,
    /// When their next step is made, Unix seconds.
    pub at: u64,
    /// What [`Person::step`] let in and hasn't signed out yet.
    passing: Option<SigningKey>,
}

fn again(key: &SigningKey) -> SigningKey {
    SigningKey::from_seed(&key.to_seed())
}

impl Clone for Person {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            device: again(&self.device),
            password: again(&self.password),
            recovery: RecoveryKey::parse(&self.recovery.to_display()).expect("its own"),
            secrets: self.secrets.clone(),
            vault: VaultKey::from_bytes(*self.vault.as_bytes()),
            state: self.state.clone(),
            at: self.at,
            passing: self.passing.as_ref().map(again),
        }
    }
}

fn traces(secrets: &Secrets, vault: &VaultKey) -> Traces {
    Traces {
        seal_key: secrets.newest().seal_key(),
        vault_id: vault_id(vault),
        kept: [0; 32],
    }
}

/// `device` in `draft`, which it agrees to.
pub fn adding(draft: StepDraft, device: &SigningKey, label: &str, secrets: &Secrets) -> StepDraft {
    let (key, account) = (device.public(), *draft.account());
    let details = Details {
        label: label.into(),
        added_at: 1,
        started_from: None,
    };
    let sealed = details.seal(secrets, &key);
    draft.add(&key, consent(&account, device), sealed, DeviceKind::App)
}

impl Person {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self::at(1)
    }

    /// The same, called `name`.
    pub fn named(name: &str) -> Self {
        let name = name.into();
        Self {
            name,
            ..Self::new()
        }
    }

    /// Whose account begins at `at`.
    pub fn at(at: u64) -> Self {
        let (device, password) = (SigningKey::generate(), SigningKey::generate());
        let (secrets, vault) = (Secrets::generate(), VaultKey::generate());
        let recovery = RecoveryKey::generate();
        let first = StepDraft::begin(at, |draft| {
            adding(draft, &device, "laptop", &secrets)
                .password(&password)
                .recovery(&recovery.signing_key())
                .secrets(&traces(&secrets, &vault))
        });
        let state = AccountState::begin(&first).expect("made as the rules say");
        Self {
            name: "Someone".into(),
            device,
            password,
            recovery,
            secrets,
            vault,
            state,
            at,
            passing: None,
        }
    }

    /// A bot's account, which has one device and no way.
    pub fn bot(at: u64) -> Self {
        let mut bot = Self::at(at);
        let first = StepDraft::begin(at, |draft| {
            let agrees = consent(draft.account(), &bot.device);
            draft.add(&bot.device.public(), agrees, vec![], DeviceKind::Bot)
        });
        bot.state = AccountState::begin(&first).expect("made as the rules say");
        bot
    }

    pub fn id(&self) -> PublicKey {
        *self.state.account()
    }

    pub fn signer(&self) -> Signer<'_> {
        self.by(&self.device)
    }

    /// Another device, signing for them, whether it is theirs or not.
    pub fn by<'a>(&self, device: &'a SigningKey) -> Signer<'a> {
        Signer {
            account: self.id(),
            device,
        }
    }

    /// The next step, as `change` has it, by `device` and a way where there is
    /// one. It isn't taken.
    pub fn draft(
        &self,
        device: &SigningKey,
        way: Option<&SigningKey>,
        change: impl FnOnce(StepDraft) -> StepDraft,
    ) -> Signed {
        let draft = change(StepDraft::after(&self.state, self.at));
        match way {
            Some(way) => draft.sign_with(device, way),
            None => draft.sign(device),
        }
    }

    /// Takes a step that the rules allow, and returns it.
    pub fn take(&mut self, step: Signed) -> Signed {
        self.state = self.state.apply(&step).expect("the rules allow it");
        step
    }

    /// Lets in a new device by the one that signs.
    pub fn add_device(&mut self) -> SigningKey {
        let new = SigningKey::generate();
        self.let_in(&new);
        new
    }

    pub fn let_in(&mut self, new: &SigningKey) -> Signed {
        let step = self.draft(&self.device, None, |draft| {
            adding(draft, new, "phone", &self.secrets)
        });
        self.take(step)
    }

    /// New secrets and a new password, approved by `way`, with what `change`
    /// adds.
    pub fn renew_by(
        &mut self,
        way: &SigningKey,
        change: impl FnOnce(StepDraft) -> StepDraft,
    ) -> Signed {
        let (password, secrets) = (SigningKey::generate(), self.secrets.renewed());
        let vault = VaultKey::generate();
        let step = self.draft(&self.device, Some(way), |draft| {
            change(draft)
                .password(&password)
                .secrets(&traces(&secrets, &vault))
        });
        (self.password, self.secrets, self.vault) = (password, secrets, vault);
        self.take(step)
    }

    /// A renewal by the password, without `off`.
    pub fn renew(&mut self, off: &[PublicKey]) -> Signed {
        let way = again(&self.password);
        self.renew_by(&way, |draft| off.iter().fold(draft, StepDraft::remove))
    }

    /// Comes back on a new device by the recovery key, and takes off every
    /// other one.
    pub fn come_back(&mut self) -> Signed {
        let (way, secrets) = (self.recovery.signing_key(), self.secrets.clone());
        let off: Vec<PublicKey> = self.state.devices().keys().copied().collect();
        let new = SigningKey::generate();
        self.device = again(&new);
        self.renew_by(&way, |draft| {
            let draft = off.iter().fold(draft, StepDraft::remove);
            adding(draft, &new, "tablet", &secrets)
        })
    }

    /// Takes `device` off.
    pub fn remove(&mut self, device: &PublicKey) -> Signed {
        self.renew(&[*device])
    }

    /// Any step, for where it only matters that there is one more: a device
    /// comes, and goes again with the next.
    pub fn step(&mut self) -> Signed {
        self.comes_or_goes(None)
    }

    /// The same, approved by the password.
    pub fn approved_step(&mut self) -> Signed {
        let way = again(&self.password);
        self.comes_or_goes(Some(&way))
    }

    /// The device that the last [`Person::step`] let in, if it let one in.
    pub fn passing(&self) -> Vec<PublicKey> {
        self.passing.iter().map(SigningKey::public).collect()
    }

    fn comes_or_goes(&mut self, way: Option<&SigningKey>) -> Signed {
        match self.passing.take() {
            Some(gone) => {
                let key = gone.public();
                let step = self.draft(&gone, way, |draft| draft.remove(&key));
                self.take(step)
            }
            None => {
                let new = SigningKey::generate();
                let step = if self.state.is_bot() {
                    let step = self.draft(&self.device, way, |draft| {
                        let agrees = consent(draft.account(), &new);
                        draft.add(&new.public(), agrees, vec![], DeviceKind::Bot)
                    });
                    self.take(step)
                } else {
                    let step = self.draft(&self.device, way, |draft| {
                        adding(draft, &new, "passing", &self.secrets)
                    });
                    self.take(step)
                };
                self.passing = Some(new);
                step
            }
        }
    }
}

#[cfg(test)]
mod tests;
