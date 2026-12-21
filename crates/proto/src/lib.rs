//! Generated Protocol Buffers types for ComVOIP's `moose.v1` package.

pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/moose.v1.rs"));
}

pub use prost::Message;

/// The size of every part of a `SubmitCommitPart` upload but the last:
/// the server refuses any other, so clients split at exactly this.
pub const COMMIT_PART_BYTES: usize = 8 * 1024 * 1024;
