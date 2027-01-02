//! Limits by number: how many texts a member sends and how many people they
//! wake in an hour, in one community. They are counted where sending tokens
//! are given out, which is signed in already, and for a text sent signed in
//! as it is stored, so the server learns nothing about who writes sealed.

use moose_crypto::tokens::Class;

use crate::allowances::{Allowance, What};

/// How long somebody who joined counts as new (seconds).
pub(crate) const NEW_SECONDS: u64 = 24 * 60 * 60;
/// Units of text given out to one person in an hour: in one channel, and in all
/// of them together. However many devices they have, and however often what
/// they were given ended. A unit is a SEND or SEND_FILES token, or 4 KiB begun
/// of a text sent signed in.
const TEXTS: Texts = Texts {
    in_channel: 300,
    in_all: 2400,
};
/// Of somebody new: a few times what one device fetches by itself (9 for each
/// channel), so that their app has tokens wherever they may write.
const NEW_TEXTS: Texts = Texts {
    in_channel: 100,
    in_all: 1200,
};
/// Times a member has those woken in an hour who hear of every text: one is for
/// what they wrote within some seconds.
const WAKES_HERE: f64 = 1200.0;
/// Mention tokens a person gets an hour, those their devices fetch by
/// themselves (3 each time) among them. A sealed
/// request that wakes people
/// names nobody the server could stop, so this bounds how many one member can
/// send.
const MENTIONS: f64 = 40.0;
const NEW_MENTIONS: f64 = 12.0;

/// PIN tokens a member gets an hour beyond the free ones: each is a list that
/// stays until the channel goes.
const PINS: f64 = 60.0;

/// Texts an account sends in an hour in all its conversations together, and how
/// many conversations it starts and items it puts into inboxes in a day.
const TALKS: f64 = 600.0;
const NEW_TALKS: f64 = 200.0;
const BEGUN: f64 = 20.0;
const INBOX_ITEMS: f64 = 20.0;

/// What an account may have of `class`, one that is for no space; fewer where
/// it is `new`.
pub(crate) fn by_line(class: Class, new: bool) -> Allowance {
    let (what, most) = match class {
        Class::Begin => (What::Begun, BEGUN),
        Class::Inbox => (What::InboxItems, INBOX_ITEMS),
        // One for each text, wherever it is sent.
        Class::Wake => (What::Wakes, f64::from(TEXTS.in_all) + TALKS),
        Class::ReadTalk => return super::sealed::pass::allowance(),
        _ if new => (What::NewTalks, NEW_TALKS),
        _ => (What::Talks, TALKS),
    };
    Allowance::everywhere(what, most)
}

/// How many units of text one person gets in an hour.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Texts {
    pub(crate) in_channel: u32,
    pub(crate) in_all: u32,
}

/// The units of text a person gets; fewer where they are `new`.
pub(crate) fn texts(new: bool) -> Texts {
    if new { NEW_TEXTS } else { TEXTS }
}

/// Times a member may have others woken in `space`, by tokens or signed in.
pub(crate) fn wakes_here(space: u64) -> Allowance {
    Allowance::in_space(What::WakesHere, space, WAKES_HERE)
}

/// How many PIN tokens a member who may pin gets in `space`.
pub(crate) fn pins(space: u64) -> Allowance {
    Allowance::in_space(What::Pins, space, PINS)
}

/// How many mention tokens a member gets in `space`; fewer where they are
/// `new`.
pub(crate) fn mentions(space: u64, new: bool) -> Allowance {
    if new {
        Allowance::in_space(What::NewMentions, space, NEW_MENTIONS)
    } else {
        Allowance::in_space(What::Mentions, space, MENTIONS)
    }
}
