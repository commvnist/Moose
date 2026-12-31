//! Attachment sizes, padding and public checks shared with the server.
//! Sealing and opening live in moose-e2ee.

use sha2::{Digest, Sha256};

/// Plaintext bytes per chunk.
pub const CHUNK: usize = 64 * 1024;
/// Bytes a chunk's seal adds.
pub const TAG: usize = 16;
/// A sealed chunk's size, but for the final one, which may be shorter.
pub const SEALED_CHUNK: usize = CHUNK + TAG;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum AttachmentError {
    /// A chunk didn't open under the file's key at its place, or the file
    /// ends without its final chunk, or goes on after it.
    #[error("the file doesn't open under its key")]
    Unopenable,
}

/// The number of chunks a file of `plain` bytes is sealed in.
pub fn chunks(plain: u64) -> u64 {
    plain.div_ceil(CHUNK as u64).max(1)
}

/// The sealed size of a file of `plain` bytes.
pub fn sealed_len(plain: u64) -> u64 {
    plain + TAG as u64 * chunks(plain)
}

/// The length a file of `len` bytes is padded to before sealing (Padmé,
/// Nikitin et al., PETS 2019): the low bits below the top
/// `floor(log2(floor(log2 len))) + 1` bits are rounded up, so a padded
/// length leaks O(log log len) bits and adds at most about 12%.
pub fn padme(len: u64) -> u64 {
    if len < 2 {
        return len;
    }
    let e = u64::from(len.ilog2());
    let s = u64::from(e.ilog2()) + 1;
    let mask = (1u64 << (e - s)) - 1;
    // Lengths within `mask` of u64::MAX don't round up; they stay as they
    // are (no file is near that size, and fetch_len refuses them).
    len.checked_add(mask).map_or(len, |up| up & !mask)
}

/// The sealed length a reader fetches for a file of `size` bytes padded to
/// `padded_size` (0 for a file sent unpadded); `None` when the padded size
/// is not `padme(size)`, or the sealed length overflows, so a sender can't make a reader fetch more than
/// the file's size allows.
pub fn fetch_len(size: u64, padded_size: u64) -> Option<u64> {
    match padded_size {
        0 => checked_sealed_len(size),
        p if p == padme(size) => checked_sealed_len(p),
        _ => None,
    }
}

fn checked_sealed_len(plain: u64) -> Option<u64> {
    plain.checked_add(TAG as u64 * chunks(plain))
}

/// What the server keeps of a file's read secret: its SHA-256, so the
/// server can check a reader's secret without being able to give it out.
pub fn read_hash(secret: &[u8]) -> [u8; 32] {
    Sha256::digest(secret).into()
}
