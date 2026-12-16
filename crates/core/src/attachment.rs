//! Sealing attachments: a file is cut into chunks of [`CHUNK`] bytes, each
//! sealed with ChaCha20-Poly1305 under the file's own key. The nonce is the
//! chunk's index (8 bytes, big-endian), three zero bytes and a flag that is
//! 1 only on the final chunk, so a reader detects chunks reordered, dropped
//! or cut off at the end (the STREAM construction). An empty file is one
//! empty final chunk.
//!
//! The server computes sealed sizes with [`sealed_len`], so it judges a
//! file's size limit the way every app seals.

use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce, Tag};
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

fn nonce(index: u64, last: bool) -> Nonce {
    let mut n = [0u8; 12];
    n[..8].copy_from_slice(&index.to_be_bytes());
    n[11] = u8::from(last);
    Nonce::from(n)
}

/// Seals chunk `index` of a file in place, appending its tag. `chunk` is
/// at most [`CHUNK`] bytes, and shorter only when `last`.
pub fn seal_chunk(key: &[u8; 32], index: u64, last: bool, chunk: &mut Vec<u8>) {
    debug_assert!(chunk.len() <= CHUNK && (last || chunk.len() == CHUNK));
    let cipher = ChaCha20Poly1305::new(key.into());
    let tag = cipher
        .encrypt_in_place_detached(&nonce(index, last), &[], chunk)
        .expect("ChaCha20-Poly1305 seals any chunk under 256 GiB");
    chunk.extend_from_slice(&tag);
}

/// Opens sealed chunk `index` in place, removing its tag.
pub fn open_chunk(
    key: &[u8; 32],
    index: u64,
    last: bool,
    chunk: &mut Vec<u8>,
) -> Result<(), AttachmentError> {
    if chunk.len() < TAG || chunk.len() > SEALED_CHUNK {
        return Err(AttachmentError::Unopenable);
    }
    let at = chunk.len() - TAG;
    let tag = Tag::clone_from_slice(&chunk[at..]);
    chunk.truncate(at);
    ChaCha20Poly1305::new(key.into())
        .decrypt_in_place_detached(&nonce(index, last), &[], chunk, &tag)
        .map_err(|_| AttachmentError::Unopenable)
}

/// Seals a whole file.
pub fn seal(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(sealed_len(plain.len() as u64) as usize);
    let n = chunks(plain.len() as u64);
    for index in 0..n {
        let start = index as usize * CHUNK;
        let end = (start + CHUNK).min(plain.len());
        let mut chunk = plain[start..end].to_vec();
        seal_chunk(key, index, index + 1 == n, &mut chunk);
        out.extend_from_slice(&chunk);
    }
    out
}

/// What the server keeps of a file's read secret: its SHA-256, so the
/// server can check a reader's secret without being able to give it out.
pub fn read_hash(secret: &[u8]) -> [u8; 32] {
    Sha256::digest(secret).into()
}

/// Opens a whole sealed file.
pub fn open(key: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>, AttachmentError> {
    if sealed.is_empty() {
        return Err(AttachmentError::Unopenable);
    }
    let pieces: Vec<&[u8]> = sealed.chunks(SEALED_CHUNK).collect();
    let mut out = Vec::with_capacity(sealed.len());
    for (index, piece) in pieces.iter().enumerate() {
        let mut chunk = piece.to_vec();
        open_chunk(key, index as u64, index + 1 == pieces.len(), &mut chunk)?;
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
