//! An account's chain of steps with the ways into it, and what belongs to an
//! account: addresses, its vault, device linking, inbox items and the proof of
//! whose a mask is.

pub mod account;
pub mod address;
pub mod chain;
pub mod details;
pub mod device_lock;
pub mod inbox;
pub mod link;
pub mod pieces;
pub mod proof;
pub mod qr;
pub mod recovery;
pub mod secrets;
#[doc(hidden)]
pub mod testing;
pub mod ways;
