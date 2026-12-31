//! Moose's shared core, kept as a compatibility crate that re-exports the
//! split core crates: crypto, identity, log, MLS wire checks and e2ee.
//!
//! The server depends on the lower crates directly so it never links e2ee.

pub use moose_crypto::{chance, keys, tokens};
pub use moose_e2ee::{
    attachment, bot_commands, call_keys, encryption, names, report, status, told,
};
pub use moose_identity::{
    account, address, device_lock, helpers, identity, inbox, link, member, qr,
};
pub use moose_log::{automod, community, deletion, gossip, permissions, placement, wait};
