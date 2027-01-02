//! Test fixtures shared by the log and end-to-end encryption tests: a person
//! with an identity, a device and a recovery key, a log under construction, and the
//! changes those tests write into it.

use moose_crypto::keys::{PublicKey, Signer, SigningKey};
use moose_identity::address::Address;
use moose_identity::identity::{
    DocumentContent, RecoveryKey, issue_device_certificate, sign_document,
};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change as PbChange};

use crate::community::{
    Applied, Community, EntryError, Id, invite_code_hash, open_entry, sign_entry, sign_entry_with,
};

pub struct Person {
    pub key: SigningKey,
    /// The device that signs for them, which each of their documents lists.
    pub device: SigningKey,
    pub recovery: RecoveryKey,
}

impl Clone for Person {
    fn clone(&self) -> Self {
        Self {
            key: SigningKey::from_seed(&self.key.to_seed()),
            device: SigningKey::from_seed(&self.device.to_seed()),
            recovery: RecoveryKey::parse(&self.recovery.to_display()).unwrap(),
        }
    }
}

impl Person {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            key: SigningKey::generate(),
            device: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
        }
    }

    pub fn id(&self) -> PublicKey {
        self.key.public()
    }

    /// This person's device, signing for them.
    pub fn signer(&self) -> Signer<'_> {
        self.signer_as(&self.key)
    }

    /// This person's device, signing for the account whose key is `key`, such
    /// as the one they moved to.
    pub fn signer_as(&self, key: &SigningKey) -> Signer<'_> {
        Signer {
            account: key.public(),
            device: &self.device,
        }
    }

    pub fn document_by(&self, key: &SigningKey, version: u64) -> Signed {
        self.document_listing(key, version, &[self.device.public()], &[])
    }

    pub fn document_listing(
        &self,
        key: &SigningKey,
        version: u64,
        devices: &[PublicKey],
        revoked: &[PublicKey],
    ) -> Signed {
        let certificate = |d: &PublicKey| issue_device_certificate(key, *d, "", 1);
        sign_document(
            key,
            &DocumentContent {
                recovery: self.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: devices.iter().map(certificate).collect(),
                revoked: revoked.to_vec(),
                version,
            },
        )
    }

    pub fn document(&self) -> Signed {
        self.document_by(&self.key, 1)
    }
}

/// A log under construction and the state it replays to.
#[derive(Clone)]
pub struct Log {
    pub entries: Vec<Signed>,
    pub state: Community,
    pub time: u64,
}

impl Log {
    pub fn found(owner: &Person) -> Self {
        Self::found_kind(owner, pb::SpaceKind::Community)
    }

    pub fn found_kind(owner: &Person, kind: pb::SpaceKind) -> Self {
        let change = PbChange::Found(pb::Found {
            everyone: None,
            names_key_id: Default::default(),
            sealed_name: Default::default(),
            name: "Friends".into(),
            owner_document: Some(owner.document()),
            kind: kind as i32,
        });
        let first = sign_entry(owner.signer(), 0, None, 1000, change);
        let (state, _) = Community::found(&first).unwrap();
        Log {
            entries: vec![first],
            state,
            time: 1000,
        }
    }

    pub fn next(&mut self, author: Signer<'_>, change: PbChange) -> Signed {
        self.time += 10;
        sign_entry(
            author,
            self.state.head_sequence + 1,
            Some(self.state.head_hash),
            self.time,
            change,
        )
    }

    pub fn try_key(&mut self, author: Signer<'_>, change: PbChange) -> Result<Applied, EntryError> {
        let signed = self.next(author, change);
        let applied = self.state.apply(&signed)?;
        self.entries.push(signed);
        Ok(applied)
    }

    pub fn try_by(&mut self, author: &Person, change: PbChange) -> Result<Applied, EntryError> {
        self.try_key(author.signer(), change)
    }

    pub fn by(&mut self, author: &Person, change: PbChange) -> Applied {
        self.try_by(author, change).unwrap()
    }

    /// Adds a member through a fresh invite created by `inviter`.
    pub fn admit(&mut self, inviter: &Person, person: &Person) {
        let code = person.id().to_vec();
        self.by(inviter, invite(&code, 0, 0));
        self.by(person, join(person, &code));
    }
}

pub fn invite(code: &[u8], expires_at: u64, max_uses: u32) -> PbChange {
    PbChange::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        expires_at,
        max_uses,
        ..Default::default()
    })
}

pub fn invite_for(code: &[u8], invitee: &Person) -> PbChange {
    PbChange::CreateInvite(pb::CreateInvite {
        code_hash: invite_code_hash(code).to_vec(),
        invitee: invitee.id().to_vec(),
        ..Default::default()
    })
}

pub fn join(person: &Person, code: &[u8]) -> PbChange {
    PbChange::Join(pb::Join {
        invite_code: code.to_vec(),
        identity_document: Some(person.document()),
        ..Default::default()
    })
}

pub fn channel(name: &str, category: Id) -> PbChange {
    PbChange::CreateChannel(pb::CreateChannel {
        forum: false,
        library: false,
        sealed_name: Default::default(),
        sealed_topic: Default::default(),
        kind: pb::ChannelKind::Text as i32,
        name: name.into(),
        category,
        topic: String::new(),
        position: 0,
        ..Default::default()
    })
}

pub fn kick(member: &Person) -> PbChange {
    PbChange::Kick(pb::Kick {
        member: member.id().to_vec(),
        ..Default::default()
    })
}

pub fn ban(member: &Person) -> PbChange {
    PbChange::Ban(pb::Ban {
        suspend: false,
        sealed_reason: Default::default(),
        member: member.id().to_vec(),
        reason: String::new(),
    })
}

pub fn rotate(statement: Signed, new_document: Signed) -> PbChange {
    PbChange::RotateIdentity(pb::RotateIdentity {
        statement: Some(statement),
        new_document: Some(new_document),
    })
}

pub fn offer(log: &Log, owner: &Person, to: PublicKey) -> PbChange {
    PbChange::SetCommunity(log.state.offer(&owner.recovery, &to).unwrap())
}

pub fn take_over(from: &Person) -> PbChange {
    PbChange::TakeOver(pb::TakeOver {
        from: from.id().to_vec(),
    })
}

pub fn time_out(member: &Person, until: u64) -> PbChange {
    PbChange::Timeout(pb::Timeout {
        member: member.id().to_vec(),
        until,
        ..Default::default()
    })
}

pub fn with_step(author: &Person, entry: &Signed, step: pb::NamesKeyStep) -> Signed {
    let mut entry = open_entry(entry).unwrap().0;
    entry.names_key = Some(step);
    let body = entry.encode_to_vec();
    author
        .device
        .sign(moose_crypto::keys::Purpose::CommunityEntry, body)
}

pub fn sign_entry_with_step(
    author: Signer<'_>,
    sequence: u64,
    head_hash: Option<[u8; 32]>,
    at: u64,
    change: PbChange,
    step: pb::NamesKeyStep,
) -> Signed {
    sign_entry_with(
        author,
        sequence,
        head_hash,
        at,
        change,
        Some(step),
        Vec::new(),
    )
}
