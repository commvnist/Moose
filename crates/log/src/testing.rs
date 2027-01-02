//! Test fixtures shared by the log and end-to-end encryption tests: a log under
//! construction, and the changes those tests write into it.

use moose_crypto::keys::{PublicKey, Signer};
pub use moose_identity::testing::Person;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change as PbChange};

use crate::community::{
    Applied, Community, EntryError, Id, invite_code_hash, open_entry, sign_entry, sign_entry_with,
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
