//! What a member is called: here alone, for the member list, the bans, the
//! links, the log's page, bots and what the engine says itself.
//!
//! - Everybody is called what the log says, also once they left, for they signed
//!   that themselves. Nothing a text says changes it.
//! - One whom only entries know that the log lost is called what those said,
//!   while this app runs.
//!
//! A nickname stands before the name wherever members have one.

use std::collections::HashMap;

use moose_core::community::{Community, open_card, open_entry};
use moose_core::identity::{Document, verify_document};
use moose_core::keys::PublicKey;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::{Around, Names};
use crate::decode_entry;

/// What a log last said of somebody.
#[derive(Clone, Debug, Default)]
pub struct Last {
    name: String,
    pub address: String,
    /// The nickname they had, plain or sealed under the names key.
    pub nickname: String,
    pub sealed_nickname: Vec<u8>,
}

impl Last {
    fn says(&mut self, document: Document, name: Option<String>) {
        self.address = document.address.to_string();
        self.name = name.unwrap_or(document.display_name);
    }
}

/// What the log last said of everybody, read on as it grows.
#[derive(Default)]
pub(crate) struct LogNames {
    /// How many entries were read, and the signature of the last of them.
    read: usize,
    last: Vec<u8>,
    of: HashMap<PublicKey, Last>,
    /// The same of entries the log doesn't hold.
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
            Some(change) => {
                if matches!(change, Change::Join(_)) {
                    // Nobody keeps a nickname over leaving and joining again.
                    if let Some(last) = known(&entry.author).and_then(|who| self.of.get_mut(&who)) {
                        (last.nickname, last.sealed_nickname) = Default::default();
                    }
                }
                if let Some((document, name)) = brings(change) {
                    let last = self.of.entry(document.identity_key).or_default();
                    last.says(document, name);
                }
            }
            None => {}
        }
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
            if let Some((document, name)) = brings(change) {
                let last = self.lost.entry(document.identity_key).or_default();
                last.says(document, name);
            }
        }
    }
}

impl Names {
    /// What `member` is called, wherever they are: here, gone, or under another
    /// key since. None where nothing here gives them a name.
    pub(crate) fn called(&self, around: &Around<'_>, member: &PublicKey) -> Option<String> {
        self.called_in(around, around.community(), member)
    }

    /// The same, by the record `c` of who is here.
    pub(crate) fn called_in(
        &self,
        around: &Around<'_>,
        c: Option<&Community>,
        member: &PublicKey,
    ) -> Option<String> {
        let name = match c.and_then(|c| c.members.get(member)) {
            Some(m) => {
                let name = &m.identity.document().display_name;
                m.bot.as_ref().map_or(name, |b| &b.name).clone()
            }
            None => self.last_said(around, member)?.name,
        };
        (!name.is_empty()).then_some(name)
    }

    /// What the log last said of `member`, also once they left, or what the
    /// entries it lost said where it never knew them.
    pub(crate) fn last_said(&self, around: &Around<'_>, member: &PublicKey) -> Option<Last> {
        let mut names = self.log_names.borrow_mut();
        names.read_on(around.log());
        names
            .of
            .get(member)
            .or_else(|| names.lost.get(member))
            .cloned()
    }

    /// Entries that this log doesn't hold: whom only they know has a name all
    /// the same.
    pub(crate) fn names_in_lost<'a>(&self, entries: impl IntoIterator<Item = &'a Signed>) {
        self.log_names.borrow_mut().lost(entries);
    }
}
#[cfg(test)]
mod tests;
