//! Notify: content-free Web Push, the Android app's own line, and missed
//! wakes for devices that vanished without closing their connection.

pub mod missed;
pub(crate) mod places;
pub mod public_only;
pub mod push;
pub mod push_line;
