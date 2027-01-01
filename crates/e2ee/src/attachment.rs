//! Sealing and opening attachments in chunks; sizes and checks live in
//! moose-log.

use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce, Tag};

pub use moose_log::attachment::*;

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
