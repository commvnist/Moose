//! A community and what names are lent of it, for tests of names' rules that
//! build no engine.

use moose_core::community::{Community, invite_code_hash};
use moose_core::keys::PublicKey;
use moose_core::names::{self, NamesKey};
use moose_core::testing::Person;
use moose_e2ee::encryption::{GroupMode, ReaderTracker};
use moose_proto::v1::{self as pb, community_entry::Change};

use super::Around;
use super::names_keys::channel;
use crate::Id;
use crate::history::Replay;
use crate::layout::{Layout, Seen};
use crate::out::Clock;
use crate::session::Session;
use crate::signing::{sign_entry, sign_entry_with};

/// Unix seconds.
const NOW: u64 = 2_000;

/// A community of `owner`, whose names are sealed under `first`.
pub(crate) struct Place {
    pub(crate) owner: Person,
    pub(crate) first: NamesKey,
    replay: Replay,
    layout: Layout,
    /// This device's session, signed in as a member.
    pub(crate) session: Session,
}

impl Place {
    pub(crate) fn new() -> Self {
        let owner = Person::new();
        let (first, id) = names::new_key(owner.secrets.newest());
        let found = Change::Found(pb::Found {
            name: "Friends".into(),
            steps: owner.state.signed(),
            names_key_id: id.to_vec(),
            sealed_own_name: names::seal_own_name(&first, &owner.name),
            ..Default::default()
        });
        let log = vec![sign_entry(&owner, 0, None, 1_000, found)];
        let (community, _) = Community::found(&log[0]).unwrap();
        let mut session = Session::default();
        session.set_signed_in(true);
        session.set_member(true);
        Self {
            owner,
            first,
            replay: Replay {
                log,
                community: Some(community),
                tracker: ReaderTracker::with_history(),
                log_moved: false,
            },
            layout: Layout::new(GroupMode::PerChannel),
            session,
        }
    }

    pub(crate) fn community(&self) -> &Community {
        self.replay.community.as_ref().unwrap()
    }

    /// `change` by `author`, taken into the log.
    pub(crate) fn write(&mut self, author: &Person, change: Change) {
        let c = self.replay.community.as_mut().unwrap();
        let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
        let entry = sign_entry_with(author, next, head, 1_000, change, None);
        c.apply(&entry).unwrap();
        self.replay.log.push(entry);
    }

    fn by_owner(&mut self, change: Change) {
        let owner = self.owner.clone();
        self.write(&owner, change);
    }

    pub(crate) fn admit(&mut self) -> Person {
        let who = Person::new();
        let code = who.id().to_vec();
        self.by_owner(Change::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(&code).to_vec(),
            ..Default::default()
        }));
        let join = pb::Join {
            invite_code: code,
            steps: who.state.signed(),
            sealed_name: names::seal_own_name(&self.first, &who.name),
            ..Default::default()
        };
        self.write(&who, Change::Join(join));
        who
    }

    /// A new text channel that the owner and `readers` of `members` see.
    pub(crate) fn channel(&mut self, members: &[&Person], readers: &[PublicKey]) -> Id {
        self.by_owner(channel("room"));
        let id = self.community().head_sequence;
        for member in members {
            if readers.contains(&member.id()) {
                continue;
            }
            let member = member.id().to_vec();
            self.by_owner(Change::SetOverwrite(pb::SetOverwrite {
                target: Some(pb::set_overwrite::Target::Channel(id)),
                subject: Some(pb::set_overwrite::Subject::Member(member)),
                allow: 0,
                deny: moose_core::permissions::Permissions::VIEW_CHANNEL.0,
            }));
        }
        id
    }

    pub(crate) fn clock() -> Clock {
        Clock {
            now: NOW,
            now_ms: NOW * 1000,
            ..Default::default()
        }
    }

    /// What names are lent, the clock at `now_ms`.
    pub(crate) fn around(&self, now_ms: u64) -> Around<'_> {
        Around {
            secrets: &self.owner.secrets,
            account: &self.owner.state,
            session: &self.session,
            seen: Seen {
                layout: &self.layout,
                replay: &self.replay,
                me: self.owner.id(),
                device: self.owner.device.public(),
                now: now_ms / 1000,
            },
            clock: Clock {
                now: now_ms / 1000,
                now_ms,
                ..Default::default()
            },
        }
    }
}
