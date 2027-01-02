//! Test fixtures shared by the log and end-to-end encryption tests: a log under
//! construction, and the changes those tests write into it.

use moose_crypto::keys::{PublicKey, Purpose, Signer, SigningKey};
pub use moose_identity::testing::Person;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change as PbChange};

use crate::community::{
    Applied, Community, EntryError, Hash, Id, invite_code_hash, open_entry, sign_approved,
    sign_entry, sign_entry_with,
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
