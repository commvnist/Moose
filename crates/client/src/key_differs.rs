//! Friends telling each other of a key that differs (decision record 0016).
//!
//! An app that finds somebody known by a key other than the one they show in
//! a community tells the friends who are there too, sealed in their direct
//! conversation. It is one friend's word: the app that hears it looks for
//! itself what of it is so, and nothing changes by it.

use moose_core::keys::PublicKey;
use moose_proto::v1 as pb;

use crate::{Engine, Event, Outgoing};

/// Somebody whom a friend's app knows by another key than they show in a
/// community.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyDiffers {
    /// The founding entry's hash of the community where they are a member.
    pub community_root: [u8; 32],
    /// The key they are a member there by.
    pub member: PublicKey,
    /// The identity key the friend's app knows them by, and the recovery key
    /// named with it.
    pub identity: PublicKey,
    pub recovery: PublicKey,
}

impl KeyDiffers {
    fn read(m: &pb::KeyDiffers) -> Option<Self> {
        Some(Self {
            community_root: m.community_root.as_slice().try_into().ok()?,
            member: PublicKey::from_bytes(&m.member).ok()?,
            identity: PublicKey::from_bytes(&m.identity).ok()?,
            recovery: PublicKey::from_bytes(&m.recovery).ok()?,
        })
    }
}

impl Engine {
    /// Tells the other person of this direct conversation. Answers whether it
    /// is on its way: nothing is told in any other, nor before this device is
    /// in step here.
    pub fn tell_key_differs(&mut self, told: &KeyDiffers, now_ms: u64) -> bool {
        let Some(&(channel, _)) = self.text_channels().first() else {
            return false;
        };
        let ready = self.channels.get(&channel).is_some_and(|ch| ch.ready);
        if !self.is_direct() || !self.member || !self.signed_in || !ready || self.is_reading() {
            return false;
        }
        self.set_time(now_ms);
        let kind = pb::content::Kind::KeyDiffers(pb::KeyDiffers {
            community_root: told.community_root.to_vec(),
            member: told.member.to_vec(),
            identity: told.identity.to_vec(),
            recovery: told.recovery.to_vec(),
        });
        let content = Outgoing::Control(pb::Content { kind: Some(kind) });
        let ch = self.channels.entry(channel).or_default();
        ch.outbox.push_back(content);
        self.sync_channel(channel);
        self.pump();
        true
    }

    /// Whether the other members here may know who this account is: always
    /// under its identity, under a member key once a text carried its profile.
    pub fn may_be_known(&self) -> bool {
        self.own_profile.is_empty() || !self.profile_sent.is_empty()
    }

    fn is_direct(&self) -> bool {
        (self.community.as_ref()).is_some_and(|c| c.kind == pb::SpaceKind::Direct)
    }

    /// `sender` told so. One that isn't whole, or came in a place other than a
    /// direct conversation, says nothing.
    pub(crate) fn heard_key_differs(&mut self, sender: PublicKey, m: &pb::KeyDiffers) {
        if sender == self.identity() || !self.is_direct() {
            return;
        }
        if let Some(told) = KeyDiffers::read(m) {
            self.events.push(Event::KeyDiffers(Box::new(told)));
        }
    }
}
