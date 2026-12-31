//! What a member is called, and how certain that is: here alone, for the
//! member list, the bans, the links, the log's page, bots and what the engine
//! says itself.
//!
//! - Whoever takes part under their identity is called what the log says, also
//!   once they left, for they signed that themselves. Nothing is uncertain
//!   about it, whatever a text says.
//! - The log's name for a member key is worth nothing: whoever holds the key can
//!   write any. What the member wrote names them ([`super::behind`]), with how
//!   far that is known, wherever they are. A key that was a member key once stays
//!   one, whatever address its document names later, and so does the one its
//!   member changes to.
//! - One whom only a log knew that lost to another is called what that one said,
//!   by the same two rules, while this app runs.
//!
//! A nickname stands before the name wherever members have one. It is the
//! community's, so the doubt about who they are stands beside it as well.

use std::collections::HashMap;

use moose_core::community::{Community, key_replaced, open_card, open_entry};
use moose_core::identity::{Document, verify_document};
use moose_core::keys::PublicKey;
use moose_core::member::is_member_address;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::Names;
use super::behind::Unsure;
use super::host::NamesView;
use crate::decode_entry;

/// What a member is called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Called {
    /// None where nothing this device read gives a name that may be theirs.
    pub name: Option<String>,
    pub unsure: Option<Unsure>,
}

/// What a log last said of somebody.
#[derive(Clone, Debug, Default)]
pub struct Last {
    /// Empty for a member key, whose document may say anything there.
    name: String,
    pub address: String,
    /// Any document of theirs was a member key's, or one of the key they had
    /// before.
    pub member_key: bool,
    /// The nickname they had, plain or sealed under the names key.
    pub nickname: String,
    pub sealed_nickname: Vec<u8>,
}

impl Last {
    fn says(&mut self, document: Document, name: Option<String>) {
        self.member_key |= is_member_address(&document.address);
        self.address = document.address.to_string();
        self.name = match self.member_key {
            true => String::new(),
            false => name.unwrap_or(document.display_name),
        };
    }
}

/// What the log last said of everybody, read on as it grows.
#[derive(Default)]
pub(crate) struct LogNames {
    /// How many entries were read, and the signature of the last of them.
    read: usize,
    last: Vec<u8>,
    of: HashMap<PublicKey, Last>,
    /// The same of entries that lost to the log.
    lost: HashMap<PublicKey, Last>,
}

/// The document that `change` brings, and the name beside it.
fn brings(change: Change) -> Option<(Document, Option<String>)> {
    let document = match change {
        Change::Found(f) => f.owner_document,
        Change::Join(j) => j.identity_document,
        Change::UpdateIdentity(u) => u.document,
        Change::RotateIdentity(r) => r.new_document,
        Change::AddBot(a) => {
            // Nobody but the bot signs what it is called.
            let card = open_card(&a.card?).ok()?;
            return Some((card.identity.document().clone(), Some(card.name)));
        }
        _ => return None,
    };
    Some((verify_document(&document?).ok()?, None))
}

impl LogNames {
    fn read_on(&mut self, log: &[Signed]) {
        let there = self.read.checked_sub(1).map(|at| log.get(at));
        if there.is_some_and(|signed| signed.is_none_or(|s| s.signature != self.last)) {
            // Another log took the place of the one read.
            (self.read, self.of) = (0, HashMap::new());
        }
        for signed in &log[self.read..] {
            self.entry(signed);
        }
        self.read = log.len();
        self.last = log.last().map_or_else(Vec::new, |s| s.signature.clone());
    }

    /// The log verified it as it was applied.
    fn entry(&mut self, signed: &Signed) {
        let Some(entry) = decode_entry(signed) else {
            return;
        };
        let known = |key: &[u8]| PublicKey::from_bytes(key).ok();
        match entry.change {
            Some(Change::SetNickname(n)) => {
                if let Some(last) = known(&n.member).and_then(|who| self.of.get_mut(&who)) {
                    (last.nickname, last.sealed_nickname) = (n.nickname, n.sealed_nickname);
                }
            }
            Some(Change::EditBot(b)) => {
                let card = b.card.as_ref();
                let card = card.and_then(|c| pb::BotCard::decode(c.body.as_slice()).ok());
                let bot = known(&b.bot).and_then(|who| self.of.get_mut(&who));
                if let (Some(last), Some(card)) = (bot, card) {
                    last.name = card.name;
                }
            }
            Some(Change::LostBranch(lost)) => self.lost(&lost.entries),
            Some(change) => {
                let of_member_key = self.replaces_member_key(&change);
                if matches!(change, Change::Join(_)) {
                    // Nobody keeps a nickname over leaving and joining again.
                    if let Some(last) = known(&entry.author).and_then(|who| self.of.get_mut(&who)) {
                        (last.nickname, last.sealed_nickname) = Default::default();
                    }
                }
                if let Some((document, name)) = brings(change) {
                    let last = self.of.entry(document.identity_key).or_default();
                    last.member_key |= of_member_key;
                    last.says(document, name);
                }
            }
            None => {}
        }
    }

    /// Whether `change` moves a member from a member key to a new one.
    fn replaces_member_key(&self, change: &Change) -> bool {
        let Change::RotateIdentity(change) = change else {
            return false;
        };
        let was = key_replaced(change);
        let said = was.map(|was| [self.of.get(&was), self.lost.get(&was)]);
        said.is_some_and(|said| said.into_iter().flatten().any(|last| last.member_key))
    }

    /// Entries that no log verified.
    fn lost<'a>(&mut self, entries: impl IntoIterator<Item = &'a Signed>) {
        for signed in entries {
            let Ok((entry, _)) = open_entry(signed) else {
                continue;
            };
            let Some(change) = entry.change else {
                continue;
            };
            let of_member_key = self.replaces_member_key(&change);
            if let Some((document, name)) = brings(change) {
                // Of nobody but themselves, as nothing checked what it replaces.
                let own = entry.author == document.identity_key.as_bytes();
                let last = self.lost.entry(document.identity_key).or_default();
                last.member_key |= of_member_key && own;
                last.says(document, name);
            }
        }
    }
}

impl Names {
    /// What `member` is called, wherever they are: here, gone, or under another
    /// key since.
    pub(crate) fn called(&self, view: &NamesView<'_>, member: &PublicKey) -> Called {
        self.called_in(view, view.community(), member)
    }

    /// The same, by the record `c` of who is here.
    pub(crate) fn called_in(
        &self,
        view: &NamesView<'_>,
        c: Option<&Community>,
        member: &PublicKey,
    ) -> Called {
        match self.log_name(view, c, member) {
            Some(name) => Called {
                name: (!name.is_empty()).then_some(name),
                unsure: None,
            },
            None => self.called_behind(view, member),
        }
    }

    /// The name that the log has for an identity; None for a member key, and for
    /// whoever it never knew.
    fn log_name(
        &self,
        view: &NamesView<'_>,
        c: Option<&Community>,
        member: &PublicKey,
    ) -> Option<String> {
        let here = c.and_then(|c| c.members.get(member));
        if here.is_some_and(|m| is_member_address(&m.identity.document().address))
            || self.is_member_key(view, member)
        {
            return None;
        }
        match here {
            Some(m) => {
                let name = &m.identity.document().display_name;
                Some(m.bot.as_ref().map_or(name, |b| &b.name).clone())
            }
            None => Some(self.last_said(view, member)?.name),
        }
    }

    /// Whether `member` is a key made for this community, whose name is in what
    /// they wrote and not in the log. So is one that only what they wrote shows.
    pub(crate) fn is_member_key(&self, view: &NamesView<'_>, member: &PublicKey) -> bool {
        let c = view.community();
        let here = c.and_then(|c| c.members.get(member));
        let said = self.in_logs(view, member, |last| last.member_key);
        here.is_some_and(|m| is_member_address(&m.identity.document().address))
            || c.is_some_and(|c| c.bound.contains_key(member))
            || said.contains(&Some(true))
            || (said == [None, None] && self.behind.contains_key(member))
    }

    /// Whether `member` takes part under their identity, behind which nobody
    /// else can stand.
    pub(crate) fn is_identity(&self, view: &NamesView<'_>, member: &PublicKey) -> bool {
        self.log_name(view, view.community(), member).is_some()
    }

    /// What the log last said of `member`, also once they left, or one that lost
    /// to it where it never knew them.
    pub(crate) fn last_said(&self, view: &NamesView<'_>, member: &PublicKey) -> Option<Last> {
        self.in_logs(view, member, Last::clone)
            .into_iter()
            .flatten()
            .next()
    }

    /// `what` the log last said of `member`, and the same of what those said that
    /// lost to it.
    fn in_logs<T>(
        &self,
        view: &NamesView<'_>,
        member: &PublicKey,
        what: impl Fn(&Last) -> T,
    ) -> [Option<T>; 2] {
        let mut names = self.log_names.borrow_mut();
        names.read_on(view.log());
        [names.of.get(member), names.lost.get(member)].map(|last| last.map(&what))
    }

    /// Entries that this log doesn't hold: whom only they know has a name all
    /// the same.
    pub(crate) fn names_in_lost<'a>(&self, entries: impl IntoIterator<Item = &'a Signed>) {
        self.log_names.borrow_mut().lost(entries);
    }
}
#[cfg(test)]
mod tests;
