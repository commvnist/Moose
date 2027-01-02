//! Directory: this server's identity documents, profiles and inboxes.
//!
//! It owns the identities, profiles and inbox tables. The account routes also
//! publish and fetch identity documents at `/.well-known/moose/id/{name}`
//! (`account.rs`, `account/doors.rs`), storing them through this service.

pub mod identity;
pub mod inbox;
pub mod profile;
