//! Test fixtures shared by the log and end-to-end encryption tests: a person
//! with an identity and recovery key, a log under construction, and the
//! changes those tests write into it.

use moose_crypto::keys::{PublicKey, SigningKey};
use moose_identity::address::{Address, Host};
use moose_identity::identity::{DocumentContent, RecoveryKey, sign_document};
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change as PbChange};

use crate::community::{
    Applied, Community, EntryError, Id, invite_code_hash, open_entry, sign_entry, sign_entry_with,
    sign_reachability,
};

pub struct Person {
    pub key: SigningKey,
    pub recovery: RecoveryKey,
}

impl Clone for Person {
    fn clone(&self) -> Self {
        Self {
            key: SigningKey::from_seed(&self.key.to_seed()),
            recovery: RecoveryKey::parse(&self.recovery.to_display()).unwrap(),
        }
    }
}

impl Person {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            key: SigningKey::generate(),
            recovery: RecoveryKey::generate(),
        }
    }

    pub fn id(&self) -> PublicKey {
        self.key.public()
    }

    pub fn document_by(&self, key: &SigningKey, version: u64) -> Signed {
        sign_document(
            key,
            &DocumentContent {
                recovery: self.recovery.public(),
                address: Address::parse("someone@home.example").unwrap(),
                display_name: "Someone".into(),
                devices: vec![],
                revoked: vec![],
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
        let first = sign_entry(&owner.key, 0, None, 1000, change);
        let (state, _) = Community::found(&first).unwrap();
        Log {
            entries: vec![first],
            state,
            time: 1000,
        }
    }

    pub fn next(&mut self, author: &SigningKey, change: PbChange) -> Signed {
        self.time += 10;
        sign_entry(
            author,
            self.state.head_sequence + 1,
            Some(self.state.head_hash),
            self.time,
            change,
        )
    }

    pub fn try_key(
        &mut self,
        author: &SigningKey,
        change: PbChange,
    ) -> Result<Applied, EntryError> {
        let signed = self.next(author, change);
        let applied = self.state.apply(&signed)?;
        self.entries.push(signed);
        Ok(applied)
    }

    pub fn try_by(&mut self, author: &Person, change: PbChange) -> Result<Applied, EntryError> {
        self.try_key(&author.key, change)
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

pub fn community_copies(add: &[&str], remove: &[&str]) -> PbChange {
    PbChange::ReplicaSet(pb::ReplicaSet {
        add: add.iter().map(|d| d.to_string()).collect(),
        remove: remove.iter().map(|d| d.to_string()).collect(),
        homes: pb::ReplicaHomes::Off as i32,
    })
}

pub fn community_kept_on_b() -> (Log, [Person; 4]) {
    let people = [Person::new(), Person::new(), Person::new(), Person::new()];
    let mut log = Log::found(&people[0]);
    for (n, person) in people[1..].iter().enumerate() {
        let code = [n as u8];
        log.by(&people[0], invite_for(&code, person));
        log.by(person, join(person, &code));
    }
    log.by(&people[0], community_copies(&["b.example"], &[]));
    (log, people)
}

pub fn failover(to: &str, space: u64, base_sequence: u64, reports: Vec<Signed>) -> PbChange {
    PbChange::HubMove(pb::HubMove {
        space,
        to_domain: to.into(),
        reason: pb::MoveReason::Failover as i32,
        base_sequence,
        reachability: reports,
    })
}

pub fn report(log: &Log, member: &Person, since_before: u64) -> Signed {
    let at = log.time + 10;
    sign_reachability(
        &member.key,
        &log.state,
        &Host::parse("a.example").unwrap(),
        at - since_before,
        at,
    )
}

pub fn after_fork(log: &Log, at_fork: &Log) -> Vec<Signed> {
    log.entries[at_fork.entries.len()..].to_vec()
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
        .key
        .sign(moose_crypto::keys::Purpose::CommunityEntry, body)
}

pub fn sign_entry_with_step(
    author: &SigningKey,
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
