//! What a member is called: here alone, for the member list, the bans, the
//! links, the log's page, bots and what the engine says itself.
//!
//! - Everybody is called what the log says, also once they left: the name they
//!   gave when they came, or another that an entry gave them since. It is
//!   sealed under a names key; to who holds none that opens it they have no
//!   name. Nothing a text says changes it.
//! - A bot is called what its card says, until an entry names it.
//! - One whom only entries know that the log lost is called what those said,
//!   while this app runs.

use std::collections::HashMap;

use moose_core::chain::{AccountState, Offer};
use moose_core::community::{Community, open_card, open_entry};
use moose_core::keys::PublicKey;
use moose_core::names;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::{Around, Names};
use crate::decode_entry;

/// What a log last said of somebody.
#[derive(Clone, Debug, Default)]
struct Last {
    /// What a bot's card says.
    card: String,
    /// The name they have, sealed.
    sealed: Vec<u8>,
}

/// What the log last said of everybody, read on as it grows.
#[derive(Default)]
pub(crate) struct LogNames {
    /// How many entries were read, and the signature of the last of them.
    read: usize,
    last: Vec<u8>,
    of: HashMap<PublicKey, Last>,
    /// The same of entries the log doesn't hold.
    lost: HashMap<PublicKey, (AccountState, Last)>,
}

fn key(bytes: &[u8]) -> Option<PublicKey> {
    PublicKey::from_bytes(bytes).ok()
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
        match entry.change {
            Some(Change::SetNickname(n)) => {
                if let Some(last) = key(&n.member).and_then(|who| self.of.get_mut(&who)) {
                    last.sealed = n.sealed_nickname;
                }
            }
            Some(Change::EditBot(b)) => {
                let card = b.card.as_ref();
                let card = card.and_then(|c| pb::BotCard::decode(c.body.as_slice()).ok());
                let bot = key(&b.bot).and_then(|who| self.of.get_mut(&who));
                if let (Some(last), Some(card)) = (bot, card) {
                    last.card = card.name;
                }
            }
            Some(Change::AddBot(a)) => {
                if let Some(card) = a.card.and_then(|c| open_card(&c).ok()) {
                    let last = self.of.entry(*card.account.account()).or_default();
                    last.card = card.name;
                }
            }
            Some(Change::Found(pb::Found {
                sealed_own_name: sealed,
                ..
            })) => self.comes(&entry.author, sealed),
            // Nobody keeps another name over leaving and joining again.
            Some(Change::Join(pb::Join {
                sealed_name: sealed,
                ..
            })) => self.comes(&entry.author, sealed),
            _ => {}
        }
    }

    fn comes(&mut self, author: &[u8], sealed: Vec<u8>) {
        if let Some(who) = key(author) {
            let card = String::new();
            self.of.insert(who, Last { card, sealed });
        }
    }

    /// Entries that no log verified. `held` are the accounts the log knows:
    /// steps may go on from theirs.
    fn lost<'a>(
        &mut self,
        held: Option<&Community>,
        entries: impl IntoIterator<Item = &'a Signed>,
    ) {
        for signed in entries {
            if let Ok((entry, author)) = open_entry(signed) {
                self.lost_one(held, entry, author);
            }
        }
    }

    fn lost_one(
        &mut self,
        held: Option<&Community>,
        entry: pb::CommunityEntry,
        author: PublicKey,
    ) -> Option<()> {
        let signer = key(&entry.device)?;
        // Who they are, the steps that show it, and what they are called.
        let (who, steps, said) = match entry.change? {
            Change::Found(f) => (author, f.steps, Some(f.sealed_own_name)),
            Change::Join(j) => (author, j.steps, Some(j.sealed_name)),
            Change::Account(a) => (key(&a.account)?, a.steps, None),
            // Of others only the log knows who may name them.
            Change::SetNickname(n) if n.member == author.as_bytes() => {
                let (account, last) = self.lost.get_mut(&author)?;
                account.device(&signer)?;
                last.sealed = n.sealed_nickname;
                return Some(());
            }
            Change::AddBot(a) => {
                // Nobody but the bot signs what it is called.
                let card = open_card(&a.card?).ok()?;
                let (bot, name) = (card.account, card.name);
                let last = Last {
                    card: name,
                    sealed: Vec::new(),
                };
                self.lost.insert(*bot.account(), (bot, last));
                return Some(());
            }
            _ => return None,
        };
        let before = self.lost.get(&who);
        let known = before.map(|(account, _)| account);
        let known = known.or_else(|| held.and_then(|c| c.account(&who)).map(|a| &**a));
        let account = match known.map(|account| (account, account.offer(&steps))) {
            Some((_, Ok(Offer::Newer(next) | Offer::Replaces(next)))) => next,
            Some((account, Ok(Offer::Known))) => account.clone(),
            Some(_) => return None,
            None => AccountState::replay(&steps).ok()?,
        };
        if *account.account() != who {
            return None;
        }
        let last = match said {
            Some(sealed) => {
                account.device(&signer)?;
                let card = String::new();
                Last { card, sealed }
            }
            None => before.map(|(_, last)| last.clone()).unwrap_or_default(),
        };
        self.lost.insert(who, (account, last));
        Some(())
    }
}

impl Names {
    /// What `member` is called, here or gone. None where nothing here gives
    /// them a name, or none that this device reads.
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
        let last = match c.and_then(|c| c.members.get(member)) {
            Some(m) => Last {
                card: m.bot.as_ref().map_or_else(String::new, |b| b.name.clone()),
                sealed: m.sealed_nickname.clone(),
            },
            None => self.last_said(around, member)?,
        };
        let name = names::open_own_name(&self.names_keys, &last.sealed);
        [name, last.card].into_iter().find(|name| !name.is_empty())
    }

    /// What the log last said of `member`, also once they left, or what the
    /// entries it lost said where it never knew them.
    fn last_said(&self, around: &Around<'_>, member: &PublicKey) -> Option<Last> {
        let mut names = self.log_names.borrow_mut();
        names.read_on(around.log());
        let lost = || names.lost.get(member).map(|(_, last)| last);
        names.of.get(member).or_else(lost).cloned()
    }

    /// Entries that this log doesn't hold: whom only they know has a name all
    /// the same.
    pub(crate) fn names_in_lost<'a>(
        &self,
        around: &Around<'_>,
        entries: impl IntoIterator<Item = &'a Signed>,
    ) {
        let mut names = self.log_names.borrow_mut();
        names.lost(around.community(), entries);
    }
}
#[cfg(test)]
mod tests;
