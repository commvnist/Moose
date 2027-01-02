//! Accounts as their chains say: what steps that come from outside are to the
//! chain held, and who is known here to be further than the log has them.
//!
//! A message, a key of a call, a leaf or an attestation only names an account
//! and a device. Whether that is so is asked here ([`Whose`]) or of the log.
//! The engine's part is in `engine/accounts.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use moose_core::chain::{AccountState, Offer};
use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_e2ee::encryption::Opened;
use moose_proto::Message as _;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

/// What steps that came are to the chain held here.
#[derive(Clone, Debug)]
pub enum Took {
    /// Held here already, all of them.
    Known,
    /// They go another way, which gives way to the chain held.
    Older,
    /// They take it further, or take its place by a renewal: this is it now.
    Newer(Arc<AccountState>),
    /// They go another way, and neither gives way. The one held stays.
    Parted,
    /// They are dated ahead of this device's clock, and count for nothing.
    Ahead,
    /// They don't hold, or begin after the end of what is held.
    Wrong,
}

/// How many steps both begin with.
pub(crate) fn common(one: &AccountState, other: &AccountState) -> usize {
    let same = one.steps().iter().zip(other.steps());
    same.take_while(|(a, b)| a.body == b.body).count()
}

/// Whether `further` is what `held` becomes for whoever is shown it.
pub(crate) fn goes_on(held: &AccountState, further: &AccountState) -> bool {
    matches!(
        held.offer_all(further),
        Ok(Offer::Newer(_) | Offer::Replaces(_))
    )
}

/// What `steps` are to who holds `held` at `now`.
pub fn take(held: &AccountState, steps: &[Signed], now: u64) -> Took {
    match held.offer(steps) {
        Ok(Offer::Known) => Took::Known,
        Ok(Offer::Newer(next) | Offer::Replaces(next)) if next.ahead_of(now) => Took::Ahead,
        Ok(Offer::Newer(next) | Offer::Replaces(next)) => Took::Newer(Arc::new(next)),
        Ok(Offer::Parted) => match gives_way(held, steps) {
            true => Took::Older,
            false => Took::Parted,
        },
        Err(_) => Took::Wrong,
    }
}

/// Whether the chain that `steps`, parted from `held`, belong to becomes
/// `held` for whoever holds it.
fn gives_way(held: &AccountState, steps: &[Signed]) -> bool {
    let first = steps.first().and_then(read);
    let Some(from) = first.and_then(|step| usize::try_from(step.number).ok()) else {
        return false;
    };
    let mut theirs = held.signed();
    theirs.truncate(from);
    theirs.extend_from_slice(steps);
    AccountState::replay(&theirs).is_ok_and(|theirs| goes_on(&theirs, held))
}

fn read(step: &Signed) -> Option<pb::AccountStep> {
    pb::AccountStep::decode(step.body.as_slice()).ok()
}

/// Whether the account that `change` brings is dated ahead of `now`. Within a
/// chain no date goes back, so the last one says it.
pub(crate) fn brings_ahead(change: &Change, now: u64) -> bool {
    let card;
    let steps = match change {
        Change::Found(found) => &found.steps,
        Change::Join(join) => &join.steps,
        Change::Account(account) => &account.steps,
        Change::AddBot(pb::AddBot { card: Some(c), .. })
        | Change::EditBot(pb::EditBot { card: Some(c), .. }) => {
            card = pb::BotCard::decode(c.body.as_slice()).unwrap_or_default();
            &card.steps
        }
        _ => return false,
    };
    let last = steps.last().and_then(read);
    last.is_some_and(|last| last.made_at > now.saturating_add(moose_core::chain::CLOCK_SLACK))
}

/// The chains that came from outside the log and go further than it.
#[derive(Default)]
pub(crate) struct Accounts {
    further: BTreeMap<PublicKey, Arc<AccountState>>,
    /// Whose parted chain was told.
    parted: BTreeSet<PublicKey>,
}

impl Accounts {
    /// The newest chain known here of `who`.
    pub(crate) fn newest<'a>(
        &'a self,
        log: Option<&'a Community>,
        who: &PublicKey,
    ) -> Option<&'a Arc<AccountState>> {
        let further = self.further.get(who);
        further.or_else(|| log.and_then(|c| c.account(who)))
    }

    /// Notes that `account` goes this far, which the log may not yet.
    pub(crate) fn goes_to(&mut self, account: Arc<AccountState>) {
        self.further.insert(*account.account(), account);
    }

    /// After the log took steps of `who`: what was known beside it goes where
    /// the log is as far. Returns whether the log went another way, which is
    /// not followed.
    pub(crate) fn log_moved(&mut self, log: &Community, who: &PublicKey) -> bool {
        let (Some(further), Some(logged)) = (self.further.get(who), log.account(who)) else {
            return false;
        };
        if goes_on(logged, further) {
            return false;
        }
        let parted = !logged.reaches(further.number(), further.head()) && !goes_on(further, logged);
        if !parted {
            self.further.remove(who);
        }
        parted
    }

    /// Notes that `who`'s chain parted; whether that is news.
    pub(crate) fn parted(&mut self, who: PublicKey) -> bool {
        self.parted.insert(who)
    }
}

/// Who signed what came, by the log and by what is known beside it.
#[derive(Clone, Copy)]
pub(crate) struct Whose<'a> {
    pub(crate) log: Option<&'a Community>,
    pub(crate) accounts: &'a Accounts,
}

impl<'a> Whose<'a> {
    /// The sequence of the newest entry all this goes by.
    pub(crate) fn head(&self) -> Option<u64> {
        self.log.map(|c| c.head_sequence)
    }

    /// Whether `device` is the member `who`'s now: what it signs from here on
    /// is theirs.
    pub(crate) fn lists(&self, who: &PublicKey, device: &PublicKey) -> bool {
        let further = self.accounts.further.get(who);
        self.log.is_some_and(|c| c.lists_device(who, device))
            && further.is_none_or(|a| a.device(device).is_some())
    }

    /// Whether `device` sent as `who`, a member or one who left, what the
    /// server dates `at` ([`Community::sender_known`]).
    pub(crate) fn sent(&self, who: &PublicKey, device: &PublicKey, at: u64) -> bool {
        let further = self.accounts.further.get(who);
        self.log.is_some_and(|c| c.sender_known(who, device, at))
            && further.is_none_or(|a| a.had_device(device, at))
    }

    /// [`Whose::sent`], of a message: what one opened without the group's
    /// member list must show, since whoever holds the group's keys can seal
    /// one in any name.
    pub(crate) fn wrote(&self, opened: &Opened, at: u64) -> bool {
        self.sent(&opened.identity, &opened.device, at)
    }
}
