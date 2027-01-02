//! Moose's shared core, kept as a compatibility crate that re-exports the
//! split core crates: crypto, identity, log, MLS wire checks and e2ee.
//!
//! The server depends on the lower crates directly so it never links e2ee.

pub use moose_crypto::{chance, keys, tokens, wake};
pub use moose_e2ee::{
    attachment, bot_commands, call_keys, encryption, links, masks, names, report, status, told,
};
pub use moose_identity::{
    account, address, chain, details, device_lock, inbox, link, pieces, proof, qr, recovery,
    secrets, ways,
};
pub use moose_log::{automod, community, deletion, gossip, permissions, sets, wait};

/// People with accounts and the logs they are in, for tests.
#[doc(hidden)]
pub mod testing {
    pub use moose_identity::testing::*;
    #[cfg(feature = "test-fixtures")]
    pub use moose_log::testing::*;
}
