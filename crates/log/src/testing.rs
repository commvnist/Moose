//! Test fixtures shared by the log and end-to-end encryption tests: a log under
//! construction, and the changes those tests write into it.

use moose_crypto::keys::{PublicKey, Purpose, Signer, SigningKey};
use moose_identity::proof::{DAY, day_of};
pub use moose_identity::testing::Person;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change as PbChange};

use crate::community::{
    Applied, Community, EntryError, Hash, Id, invite_code_hash, invite_code_key, invite_proof,
    mask_consent, open_entry, sign_approved, sign_entry, sign_entry_with, sign_founding,
};
use crate::names::SEALED_OWN_NAME;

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
            sealed_own_name: sealed_name(),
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

    /// As [`Self::next`], approved by `way`.
    pub fn next_with(
        &mut self,
        author: Signer<'_>,
        way: Option<&SigningKey>,
        change: PbChange,
    ) -> Signed {
        self.time += 10;
        let (next, head) = (self.state.head_sequence + 1, Some(self.state.head_hash));
        let way = way.map(|way| (way, &self.state.root_hash));
        sign_approved(author, way, next, head, self.time, change, None)
    }

    /// `author` writes `change`, and approves it by their password where the log
    /// asks for that.
    pub fn try_by(&mut self, author: &Person, change: PbChange) -> Result<Applied, EntryError> {
        let asks = self
            .state
            .would_need_second(&author.id(), &change, self.time + 10);
        let way = asks.then_some(&author.password);
        self.try_with(author, way, change)
    }

    /// As [`Self::try_by`], approved by `way` or by nothing.
    pub fn try_with(
        &mut self,
        author: &Person,
        way: Option<&SigningKey>,
        change: PbChange,
    ) -> Result<Applied, EntryError> {
        let signed = self.next_with(author.signer(), way, change);
        let applied = self.state.apply(&signed)?;
        self.entries.push(signed);
        Ok(applied)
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

/// `change` by `who`, approved by their password where it may give power, which
/// only the log itself can tell for sure. `root`: its founding entry's hash.
pub fn sign_by(
    who: &Person,
    root: &Hash,
    sequence: u64,
    previous_hash: Option<Hash>,
    created_at: u64,
    change: PbChange,
) -> Signed {
    let may_give = match &change {
        PbChange::SetCommunity(c) => c.offer_to.as_ref().is_some_and(|to| !to.is_empty()),
        PbChange::CreateRole(_)
        | PbChange::EditRole(_)
        | PbChange::MoveRole(_)
        | PbChange::SetMemberRoles(_)
        | PbChange::Deputy(_)
        | PbChange::NewAddress(_)
        | PbChange::NewBeginning(_) => true,
        _ => false,
    };
    let way = may_give.then_some((&who.password, root));
    sign_approved(
        who.signer(),
        way,
        sequence,
        previous_hash,
        created_at,
        change,
        None,
    )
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
        sealed_name: sealed_name(),
        ..Default::default()
    })
}

/// A person's name sealed under a key that nobody has.
pub fn sealed_name() -> Vec<u8> {
    vec![7; SEALED_OWN_NAME]
}

pub fn channel(name: &str, category: Id) -> PbChange {
    PbChange::CreateChannel(pb::CreateChannel {
        forum: false,
        library: false,
        name_hash: Default::default(),
        topic_hash: Default::default(),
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
        reason_hash: Default::default(),
        member: member.id().to_vec(),
        reason: String::new(),
    })
}

/// What was added to somebody's account after its first `skip` steps.
pub fn steps(person: &Person, skip: usize) -> PbChange {
    PbChange::Account(person.state.to_proto(skip))
}

pub fn offer(to: PublicKey) -> PbChange {
    crate::community::offer_to(&to)
}

/// The owner's deputy: `who`, or nobody.
pub fn deputy(who: Option<PublicKey>) -> PbChange {
    PbChange::Deputy(pb::NameDeputy {
        member: who.map(|who| who.to_vec()).unwrap_or_default(),
    })
}

/// The server is at `address`, or stays where it is.
pub fn new_address(address: &str, server: &PublicKey) -> PbChange {
    PbChange::NewAddress(pb::NewAddress {
        address: address.into(),
        server_key: if address.is_empty() {
            Vec::new()
        } else {
            server.to_vec()
        },
    })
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
    let approved = !entry.approver.is_empty();
    let signed = author
        .device
        .sign(Purpose::CommunityEntry, entry.encode_to_vec());
    match approved {
        true => author
            .password
            .sign_second(Purpose::CommunityEntry, signed)
            .unwrap(),
        false => signed,
    }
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

/// The code of the invite for `who` after `others`.
fn code(who: &PublicKey, others: usize) -> Vec<u8> {
    [who.to_vec(), others.to_be_bytes().to_vec()].concat()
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
        let first = sign_founding(signer, &owner.root, 1000, found);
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
            root.map(|root| (root, &self.state.root_hash)),
            self.state.head_sequence + 1,
            Some(self.state.head_hash),
            self.state.dated(self.time),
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

    /// `who`'s proof of the code of the last invite, by [`Self::joining`], if they
    /// join next.
    pub fn code_proof(&self, who: &PublicKey) -> Vec<u8> {
        let (root, head) = (self.state.root_hash, self.state.head_hash);
        invite_proof(&code(who, self.state.invites.len() - 1), &root, who, &head)
    }

    /// An invite by `inviter`, and the join by it that is next.
    pub fn joining(&mut self, inviter: &Masked, who: &Masked) -> PbChange {
        let code = code(&who.mask, self.state.invites.len());
        let invite = PbChange::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(&code).to_vec(),
            code_key: invite_code_key(&code).public().to_vec(),
            expires_at: day_of(self.time) + 7 * DAY,
            max_uses: 1,
            ..Default::default()
        });
        self.try_masked(&inviter.mask, &inviter.key, None, invite)
            .unwrap();
        PbChange::Join(pb::Join {
            code_proof: self.code_proof(&who.mask),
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
