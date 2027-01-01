//! Moose's signed community log, replay, permissions, group assignment,
//! automod rules, public limits and checks.

pub mod attachment;
pub mod automod;
pub mod call_keys;
pub mod community;
pub mod deletion;
pub mod encryption;
pub mod gossip;
pub mod names;
pub mod permissions;
pub mod placement;
pub mod report;
pub mod status;
#[cfg(any(test, feature = "test-fixtures"))]
#[doc(hidden)]
pub mod testing;
pub mod wait;
