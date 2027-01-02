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

use moose_core::chain::{AccountState, Offer};
use moose_core::community::{Community, open_card, open_entry};
use moose_core::keys::PublicKey;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::{Around, Names};
use crate::decode_entry;

/// What a log last said of somebody.
#[derive(Clone, Debug, Default)]
pub struct Last {
    name: String,
    pub login_name: String,
    /// The nickname they had, plain or sealed under the names key.
    pub nickname: String,
    pub sealed_nickname: Vec<u8>,
}

impl Last {
    fn says(&mut self, account: &AccountState, name: Option<&str>) {
        account.login_name().clone_into(&mut self.login_name);
        name.unwrap_or(account.display_name())
            .clone_into(&mut self.name);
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
    lost: HashMap<PublicKey, (AccountState, Last)>,
}

/// The steps that `change` brings of an account, and the name beside them.
fn brings(change: Change, author: &PublicKey) -> Option<(PublicKey, Vec<Signed>, Option<String>)> {
    Some(match change {
        Change::Found(f) => (*author, f.steps, None),
        Change::Join(j) => (*author, j.steps, None),
        Change::Account(a) => (PublicKey::from_bytes(&a.account).ok()?, a.steps, None),
        Change::AddBot(a) => {
            // Nobody but the bot signs what it is called.
            let card = open_card(&a.card?).ok()?;
            let account = card.account;
            (*account.account(), account.signed(), Some(card.name))
        }
        _ => return None,
    })
}

impl LogNames {
    fn read_on(&mut self, c: Option<&Community>, log: &[Signed]) {
        let there = self.read.checked_sub(1).map(|at| log.get(at));
        if there.is_some_and(|signed| signed.is_none_or(|s| s.signature != self.last)) {
            // Another log took the place of the one read.
            (self.read, self.of) = (0, HashMap::new());
        }
        for signed in &log[self.read..] {
            self.entry(signed);
        }
        if self.read < log.len()
            && let Some(c) = c
        {
            for (who, last) in &mut self.of {
                // A bot is called what its card says.
                if let Some(account) = c.account(who).filter(|a| !a.is_bot()) {
                    last.says(account, None);
                }
            }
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
            Some(Change::AddBot(a)) => {
                if let Some(card) = a.card.and_then(|c| open_card(&c).ok()) {
                    let last = self.of.entry(*card.account.account()).or_default();
                    last.says(&card.account, Some(&card.name));
                }
            }
            Some(Change::Found(_) | Change::Join(_)) => {
                if let Some(who) = known(&entry.author) {
                    // Nobody keeps a nickname over leaving and joining again.
                    self.of.insert(who, Last::default());
                }
            }
            Some(_) => {}
            None => {}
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
            let Ok((entry, author)) = open_entry(signed) else {
                continue;
            };
            let Some((who, steps, name)) = entry.change.and_then(|c| brings(c, &author)) else {
                continue;
            };
            let before = self.lost.get(&who).map(|(account, _)| account);
            let before = before.or_else(|| held.and_then(|c| c.account(&who)).map(|a| &**a));
            let account = match before.map(|a| a.offer(&steps)) {
                Some(Ok(Offer::Newer(next) | Offer::Replaces(next))) => next,
                Some(_) => continue,
                None => match AccountState::replay(&steps) {
                    Ok(account) => account,
                    Err(_) => continue,
                },
            };
            if *account.account() != who {
                continue;
            }
            let mut last = Last::default();
            last.says(&account, name.as_deref());
            self.lost.insert(who, (account, last));
        }
    }
}

impl Names {
    /// What `member` is called, here or gone. None where nothing here gives them a name.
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
                let bot = m.bot.as_ref().map(|b| b.name.as_str());
                let account = m.account.known();
                let name = bot.or_else(|| account.map(|account| account.display_name()));
                name.unwrap_or_default().to_owned()
            }
            None => self.last_said(around, member)?.name,
        };
        (!name.is_empty()).then_some(name)
    }

    /// What the log last said of `member`, also once they left, or what the
    /// entries it lost said where it never knew them.
    pub(crate) fn last_said(&self, around: &Around<'_>, member: &PublicKey) -> Option<Last> {
        let mut names = self.log_names.borrow_mut();
        names.read_on(around.community(), around.log());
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
