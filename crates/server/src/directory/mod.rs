//! Directory: this server's identity documents, profiles, inboxes and what
//! it knows of other servers' people.
//!
//! It owns the identities and inbox tables and is the only service that
//! publishes or fetches identity documents and inbox items.

pub mod elsewhere;
pub mod identity;
pub mod inbox;
pub mod profile;
