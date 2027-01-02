//! Limits by number: how many texts a member sends and how many people they
//! wake in an hour, in one community. They are counted where sending tokens
//! are given out, which is signed in already, and for a text sent signed in
//! as it is stored, so the server learns nothing about who writes sealed.

use crate::allowances::{Allowance, What};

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

/// Units of text a member may send in `space`; fewer where they are `new`.
pub(crate) fn texts(space: u64, new: bool) -> Allowance {
    if new {
        Allowance::in_space(What::NewTexts, space, NEW_TEXTS)
    } else {
        Allowance::in_space(What::Texts, space, TEXTS)
    }
}

/// The same for mention tokens.
pub(crate) fn mentions(space: u64, new: bool) -> Allowance {
    if new {
        Allowance::in_space(What::NewMentions, space, NEW_MENTIONS)
    } else {
        Allowance::in_space(What::Mentions, space, MENTIONS)
    }
}
