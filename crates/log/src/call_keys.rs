//! Public call-key limits shared with the server. Sealing and opening live in
//! moose-e2ee.

/// The most bytes of what one device tells another at once.
pub const MESSAGE_MOST: usize = 4096;
/// To how many devices one request goes at most.
pub const REQUEST_MOST: usize = 500;
