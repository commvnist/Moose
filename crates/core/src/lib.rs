//! Moose's shared core.
//!
//! The server and every client run this same code, so that every party
//! derives the same answers from the same signed data: who a device belongs
//! to, what a community looks like, and who may read it.

pub mod account;
pub mod address;
pub mod attachment;
pub mod automod;
pub mod bot_commands;
pub mod call_keys;
pub mod chance;
pub mod community;
pub mod deletion;
pub mod device_lock;
pub mod encryption;
pub mod gossip;
pub mod helpers;
pub mod identity;
pub mod inbox;
pub mod keys;
pub mod link;
pub mod member;
pub mod names;
pub mod permissions;
pub mod placement;
pub mod qr;
pub mod report;
mod sealed_box;
pub mod status;
pub mod tokens;
pub mod told;
pub mod wait;
