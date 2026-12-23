//! Names whose key is gone for good. The key a community's names are sealed
//! with comes from the identity that named it, so someone who made one,
//! changed their keys and had nobody there to hand it back holds none, and
//! no message brings it. Where that is sure, they may name a new key on
//! top of none, and write the names again under it.
//!
//! It is sure only where nobody else could hold the key and send it: the
//! log, which its members signed, has this account as its only member, with
//! this device alone; and each text channel's group, as far as the server
//! has ordered it, holds this device alone. Nor may anything still be on
//! its way: entries, commits, or the channels' newest messages. A server
//! that keeps an entry back from this device can't have one signed here
//! stand beside it. If the older key turns up after all, whoever holds both
//! joins them ([`crate::leaving`]).

use moose_core::community::Community;
use moose_core::identity::{self, Document};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1 as pb;

use crate::{Engine, Id, Pending};

impl Engine {
    /// Whether names here can't be opened any more by anyone, and this
    /// person may write them again: true until this device holds every names
    /// key the log names, or someone else comes.
    pub fn names_lost(&self) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        let lacks = |id| self.names_keys.get(id).is_none();
        c.names_ids.iter().any(lacks) && self.nobody_else_holds_names(c)
    }

    fn nobody_else_holds_names(&self, c: &Community) -> bool {
        let me = self.identity();
        let log = c.kind == pb::SpaceKind::Community
            && c.members.keys().eq([&me])
            && c.base_permissions(&me).contains(Permissions::MANAGE_SERVER)
            && c.members[&me]
                .identity
                .document()
                .is_only(self.device_key());
        // One listed since, which the log doesn't hold yet, counts too.
        let own = identity::verify_document(&self.keys.document);
        log && own.is_ok_and(|d| d.is_only(self.device_key()))
            && self.log_is_settled()
            && self.names_keys_waiting.is_empty()
            && self.reads_all_alone(c)
    }

    /// Nothing says that this device's log is behind, or another than the
    /// one others follow.
    fn log_is_settled(&self) -> bool {
        self.signed_in
            && self.member
            && !self.is_reading()
            && !self.fetching_entries
            && !self.giving_back()
            && !self.log_differs()
            && self.lost_branch.is_empty()
            && self.heads_settled()
    }

    /// Whether this device is alone in the group of every text channel, and
    /// has read what was last written there.
    fn reads_all_alone(&self, c: &Community) -> bool {
        let mut texts = crate::telling::text_channels(c).peekable();
        texts.peek().is_some() && texts.all(|ch| self.reads_alone(ch))
    }

    fn reads_alone(&self, channel: Id) -> bool {
        let asked = self.requests.values().map(|(p, _)| p);
        let mut asked = asked.chain(self.queue.iter().map(|(_, p, _)| p));
        let Some(slot) = self.slot_of(channel) else {
            return false;
        };
        let (Some(s), Some(ch)) = (self.slots.get(&slot), self.channels.get(&channel)) else {
            return false;
        };
        let alone = [(self.identity(), self.device_key())];
        let group = s.group.as_ref().filter(|g| g.is_active());
        group.is_some_and(|g| {
            g.members() == alone
                && g.head()
                    .is_some_and(|h| h.sequence >= self.slot_newest(slot))
        }) && !s.unordered
            && s.beyond.is_none()
            && ch.ready
            && ch.newest_read
            && ch.early.is_empty()
            && !asked.any(|p| match p {
                Pending::Commits { slot: of, .. } => *of == slot,
                Pending::ControlRows { channel: of } => *of == channel,
                _ => false,
            })
    }
}

trait Only {
    /// Whether `device` is the only one listed.
    fn is_only(&self, device: PublicKey) -> bool;
}

impl Only for Document {
    fn is_only(&self, device: PublicKey) -> bool {
        let listed = self.devices.iter().map(|d| d.device_key);
        let mut listed = listed.filter(|d| !self.revoked.contains(d));
        listed.next() == Some(device) && listed.next().is_none()
    }
}
