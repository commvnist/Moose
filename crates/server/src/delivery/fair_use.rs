//! Limits by number: how many texts a member sends and how many people they
//! wake in an hour, in one community. They are counted where sending tokens
//! are given out, which is signed in already, and for a text sent signed in
//! as it is stored, so the server learns nothing about who writes sealed.
//!
//! Counted in memory in each process apart, as the allowance of bytes is.

use std::time::Instant;

use moose_crypto::keys::PublicKey;

use crate::limits::Limiter;

/// How long somebody who joined counts as new (seconds).
pub(crate) const NEW_SECONDS: u64 = 24 * 60 * 60;
/// Units of text a member has an hour, and at once. A unit is a SEND or
/// SEND_FILES token, or 4 KiB begun of a text sent signed in.
const TEXTS: f64 = 600.0;
const NEW_TEXTS: f64 = 200.0;
/// Mention tokens a member gets an hour beyond the free ones. A sealed
/// message that wakes people names nobody the server could stop, so this
/// bounds how many one member can send.
const MENTIONS: f64 = 30.0;
const NEW_MENTIONS: f64 = 5.0;

/// One allowance for each community a member is in.
type Allowance = Limiter<(u64, PublicKey)>;

/// An allowance for members, and a smaller one for those who are new.
struct Pair {
    member: (Allowance, f64),
    new: (Allowance, f64),
}

impl Pair {
    fn new(member: f64, new: f64) -> Self {
        let of = |most: f64| (Limiter::new(most / 3600.0, most), most);
        Self {
            member: of(member),
            new: of(new),
        }
    }

    /// The allowance and the most it holds.
    fn of(&self, new: bool) -> &(Allowance, f64) {
        if new { &self.new } else { &self.member }
    }

    fn take(&self, space: u64, member: &PublicKey, new: bool, units: u32) -> Result<(), u64> {
        let (allowance, most) = self.of(new);
        // A limiter takes more than it holds for all that it holds.
        if f64::from(units) > *most {
            return Err(3600);
        }
        allowance.take_amount(&(space, *member), Instant::now(), f64::from(units))
    }

    fn give_back(&self, space: u64, member: &PublicKey, new: bool, units: u32) {
        let (allowance, _) = self.of(new);
        allowance.give_back_amount(&(space, *member), Instant::now(), f64::from(units));
    }
}

/// What members may still send and wake.
pub struct FairUse {
    texts: Pair,
    mentions: Pair,
}

impl Default for FairUse {
    fn default() -> Self {
        Self::new()
    }
}

impl FairUse {
    pub fn new() -> Self {
        Self {
            texts: Pair::new(TEXTS, NEW_TEXTS),
            mentions: Pair::new(MENTIONS, NEW_MENTIONS),
        }
    }

    /// Takes `units` of text from what `member` may send in `space`, all or
    /// none. Refused, it says how many seconds until there is that much.
    pub fn take_texts(
        &self,
        space: u64,
        member: &PublicKey,
        new: bool,
        units: u32,
    ) -> Result<(), u64> {
        self.texts.take(space, member, new, units)
    }

    /// Puts back what [`FairUse::take_texts`] took, where the text didn't go.
    pub(crate) fn give_back_texts(&self, space: u64, member: &PublicKey, new: bool, units: u32) {
        self.texts.give_back(space, member, new, units);
    }

    /// The same for mention tokens.
    pub fn take_mentions(
        &self,
        space: u64,
        member: &PublicKey,
        new: bool,
        units: u32,
    ) -> Result<(), u64> {
        self.mentions.take(space, member, new, units)
    }
}
