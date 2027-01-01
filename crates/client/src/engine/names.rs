//! The engine's part in names: what it lends them, and what the app asks
//! about members.

use crate::names::Around;
use crate::names::called::{Called, Last};
use crate::*;

impl Engine {
    /// What names are read by.
    pub(crate) fn names_around(&self) -> Around<'_> {
        Around {
            me: self.keys.identity.public(),
            community: self.replay.community.as_ref(),
            log: &self.replay.log,
        }
    }

    /// What `member` is called, wherever they are: here, gone, or under another
    /// key since.
    pub fn called(&self, member: &PublicKey) -> Called {
        self.names.called(&self.names_around(), member)
    }

    /// The same, by the record `c` of who is here.
    pub(crate) fn called_in(&self, c: Option<&Community>, member: &PublicKey) -> Called {
        self.names.called_in(&self.names_around(), c, member)
    }

    /// Whether `member` is a key made for this community, whose name is in what
    /// they wrote and not in the log. So is one that only what they wrote shows.
    pub fn is_member_key(&self, member: &PublicKey) -> bool {
        self.names.is_member_key(&self.names_around(), member)
    }

    /// What the log last said of `member`, also once they left, or one that lost
    /// to it where it never knew them.
    pub fn last_said(&self, member: &PublicKey) -> Option<Last> {
        self.names.last_said(&self.names_around(), member)
    }

    /// Entries that this log doesn't hold: whom only they know has a name all
    /// the same.
    pub(crate) fn names_in_lost<'a>(&self, entries: impl IntoIterator<Item = &'a Signed>) {
        self.names.names_in_lost(entries);
    }

    /// Who stands behind `member`, as the texts this device opened show it:
    /// nobody where that isn't known or not certain.
    pub fn member_profile(&self, member: &PublicKey) -> Option<&moose_core::member::Profile> {
        self.names.member_profile(&self.names_around(), member)
    }

    /// The name of whoever stands behind `member`, as far as one was seen who
    /// may be them.
    pub fn name_behind(&self, member: &PublicKey) -> Option<&str> {
        self.names.name_behind(&self.names_around(), member)
    }

    /// Whether anything named somebody else as `member`, who may be using their
    /// key.
    pub fn doubted(&self, member: &PublicKey) -> bool {
        self.names.doubted(&self.names_around(), member)
    }

    /// Whether nothing shows that the name of `member` is theirs, and nothing
    /// contradicts it.
    pub fn unconfirmed(&self, member: &PublicKey) -> bool {
        self.names.unconfirmed(&self.names_around(), member)
    }
}
