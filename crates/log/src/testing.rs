//! Test fixtures shared by the log and end-to-end encryption tests: a log under
//! construction, and the changes those tests write into it.

use moose_crypto::keys::{PublicKey, Signer, SigningKey};
pub use moose_identity::testing::Person;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change as PbChange};

use crate::community::{
    Applied, Community, EntryError, Id, invite_code_hash, invite_code_key, invite_proof,
    mask_consent, open_entry, sign_approved, sign_entry, sign_entry_with,
};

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
            steps: owner.state.signed(),
            kind: kind as i32,
            ..Default::default()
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
        steps: person.state.signed(),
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

/// What was added to somebody's account after its first `skip` steps.
pub fn steps(person: &Person, skip: usize) -> PbChange {
    PbChange::Account(person.state.to_proto(skip))
}

pub fn offer(log: &Log, owner: &Person, to: PublicKey) -> PbChange {
    PbChange::SetCommunity(log.state.offer(&owner.recovery, &to, log.time).unwrap())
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
    sign_entry_with(author, sequence, head_hash, at, change, Some(step))
}

/// Somebody in a conversation by a mask: its root and its keys there.
pub struct Masked {
    pub mask: PublicKey,
    pub root: SigningKey,
    /// The key of the device that signs for them.
    pub key: SigningKey,
}

impl Masked {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let (root, key) = (SigningKey::generate(), SigningKey::generate());
        Self {
            mask: root.public(),
            root,
            key,
        }
    }

    /// `key` as `mask` lists it where `space` founded the conversation.
    pub fn listing(
        space: &PublicKey,
        mask: &PublicKey,
        key: &SigningKey,
        sealed_proof: Vec<u8>,
    ) -> pb::MaskDevice {
        pb::MaskDevice {
            key: key.public().to_vec(),
            consent: mask_consent(space, mask, key),
            sealed_proof,
        }
    }
}

/// As long as the shortest sealed proof, and nothing in it.
pub fn no_proof() -> Vec<u8> {
    vec![0; 8 + 24 + 1024 + 16]
}

impl Log {
    /// A conversation that `owner` founds by their mask, with a names key whose
    /// id is `names_key_id`.
    pub fn found_masked(owner: &Masked, kind: pb::SpaceKind, names_key_id: [u8; 16]) -> Self {
        Self::found_proven(owner, kind, names_key_id, no_proof())
    }

    /// The same, with a proof of whose mask it is.
    pub fn found_proven(
        owner: &Masked,
        kind: pb::SpaceKind,
        names_key_id: [u8; 16],
        sealed_proof: Vec<u8>,
    ) -> Self {
        let found = pb::Found {
            kind: kind as i32,
            name: "Friends".into(),
            names_key_id: names_key_id.to_vec(),
            root: owner.mask.to_vec(),
            devices: vec![Masked::listing(
                &owner.mask,
                &owner.mask,
                &owner.key,
                sealed_proof,
            )],
            ..Default::default()
        };
        let signer = Signer {
            account: owner.mask,
            device: &owner.key,
        };
        let change = PbChange::Found(found);
        let first = sign_approved(signer, Some(&owner.root), 0, None, 1000, change, None);
        let (state, _) = Community::found(&first).unwrap();
        Log {
            entries: vec![first],
            state,
            time: 1000,
        }
    }

    /// The next entry, by `key` for `mask`, approved by `root` if there is one.
    pub fn next_masked(
        &mut self,
        mask: &PublicKey,
        key: &SigningKey,
        root: Option<&SigningKey>,
        change: PbChange,
    ) -> Signed {
        self.time += 10;
        sign_approved(
            Signer {
                account: *mask,
                device: key,
            },
            root,
            self.state.head_sequence + 1,
            Some(self.state.head_hash),
            self.time,
            change,
            None,
        )
    }

    /// Takes that entry, if it stands.
    pub fn try_masked(
        &mut self,
        mask: &PublicKey,
        key: &SigningKey,
        root: Option<&SigningKey>,
        change: PbChange,
    ) -> Result<Applied, EntryError> {
        let signed = self.next_masked(mask, key, root, change);
        let applied = self.state.apply(&signed)?;
        self.entries.push(signed);
        Ok(applied)
    }

    /// How `key` is listed for `mask` here.
    pub fn listing(&self, mask: &PublicKey, key: &SigningKey) -> pb::MaskDevice {
        let space = self.state.mask_space().expect("the members go by masks");
        Masked::listing(space, mask, key, no_proof())
    }

    /// An invite by `inviter`, and the join by it that is next.
    pub fn joining(&mut self, inviter: &Masked, who: &Masked) -> PbChange {
        let code = SigningKey::generate().public().to_vec();
        let invite = PbChange::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(&code).to_vec(),
            code_key: invite_code_key(&code).public().to_vec(),
            ..Default::default()
        });
        self.try_masked(&inviter.mask, &inviter.key, None, invite)
            .unwrap();
        let (root, head) = (self.state.root_hash, self.state.head_hash);
        PbChange::Join(pb::Join {
            code_proof: invite_proof(&code, &root, &who.mask, &head),
            code_hash: invite_code_hash(&code).to_vec(),
            root: who.mask.to_vec(),
            devices: vec![self.listing(&who.mask, &who.key)],
            ..Default::default()
        })
    }

    /// Adds `who` by an invite of `inviter`.
    pub fn admit_masked(&mut self, inviter: &Masked, who: &Masked) {
        let join = self.joining(inviter, who);
        self.try_masked(&who.mask, &who.key, Some(&who.root), join)
            .unwrap();
    }
}
