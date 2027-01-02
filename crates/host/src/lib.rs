//! `moose-host`, the program of whoever runs a Moose server on a machine of
//! their own. It installs the server, starts and stops it, updates it and goes
//! back when that fails, backs it up and restores it. `deploy/install.sh` only
//! fetches it, checks who signed it, and starts it.
//!
//! What is here:
//!
//! - [`machine`]: the border to the world. Only there is a file touched, a
//!   program started or a clock read (`scripts/host-borders.mjs`). Everything
//!   else takes a [`machine::Machine`], so tests run it on one that is made up
//!   and break it at every step (`machine::made_up`, `walk`).
//! - [`state`]: what is known of the server, and the journal of a change under
//!   way, in two places with a checksum each; the two locks.
//! - [`pipe`]: what flows from one program into the next, counted and summed.
//! - [`release`]: who signed a release, getting its files, which version a
//!   server takes and when, and how this program renews itself.
//! - [`key`], [`backup`], [`keep`], [`copies`]: the key that opens backups,
//!   making one, which ones stay, and copies on another machine.
//! - [`sets`], [`switch`]: the files, settings and image that run together, and
//!   the one way from one such set to another.
//! - [`install`], [`uninstall`]: from nothing to the first set, and back.
//! - [`run`], [`tick`]: the containers, and the run each minute, which ends what
//!   was cut off and keeps the server as its owner wants it.
//! - [`settings`], [`change`], [`private`], [`update`]: the owner's `.env`, and
//!   the commands that change the server.
//! - [`restore`], [`rollback`], [`export`]: going back to a backup or to the
//!   version before, and going on with the server on another machine.
//! - [`told`]: what the owner's app says of the machine.
//! - [`doctor`], [`logs`], [`accounts`], [`notice`]: what an owner looks at and
//!   asks for at the keyboard.
//! - [`words`], [`output`], [`log`]: what a person types, and what they are told.
//!
//! Rules for all of it: no shell starts a program, only a list of arguments; no
//! secret is in an argument, in the log or in a [`fault::Fault`]; a file with a
//! secret has mode 600 from the moment it exists; whatever comes from outside
//! is read up to a limit.

#![deny(unsafe_code)]

pub mod accounts;
pub mod backup;
pub mod change;
pub mod commands;
pub mod copies;
pub mod doctor;
pub mod export;
pub mod fault;
pub mod install;
pub mod keep;
pub mod key;
pub mod log;
pub mod logs;
pub mod machine;
pub mod notice;
pub mod output;
pub mod pipe;
pub mod places;
pub mod private;
pub mod release;
pub mod restore;
pub mod rollback;
pub mod run;
pub mod sets;
pub mod settings;
pub mod state;
pub mod switch;
pub mod tick;
pub mod time;
pub mod told;
pub mod uninstall;
pub mod update;
pub mod words;

#[cfg(test)]
mod running_tests;
#[cfg(test)]
pub mod walk;
