use super::*;

const KEY: [u8; 32] = [7; 32];

/// What opening gives, by length, so a failure prints no file.
fn opened_len(sealed: &[u8]) -> Result<usize, AttachmentError> {
    open(&KEY, sealed).map(|v| v.len())
}

fn file(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

#[test]
fn a_file_of_any_size_opens_to_its_bytes_and_seals_to_its_sealed_len() {
    for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 3 * CHUNK + 5] {
        let plain = file(len);
        let sealed = seal(&KEY, &plain);
        assert_eq!(sealed.len() as u64, sealed_len(len as u64), "len {len}");
        assert_eq!(open(&KEY, &sealed).unwrap(), plain, "len {len}");
    }
}

#[test]
fn sealed_len_adds_a_tag_per_started_chunk() {
    assert_eq!(sealed_len(0), 16);
    assert_eq!(sealed_len(1), 17);
    assert_eq!(sealed_len(CHUNK as u64), CHUNK as u64 + 16);
    assert_eq!(sealed_len(CHUNK as u64 + 1), CHUNK as u64 + 1 + 32);
    assert_eq!(sealed_len(100_000_000), 100_024_416);
}

#[test]
fn a_file_cut_off_at_a_chunk_boundary_does_not_open() {
    let sealed = seal(&KEY, &file(3 * CHUNK));
    assert_eq!(
        opened_len(&sealed[..2 * SEALED_CHUNK]),
        Err(AttachmentError::Unopenable)
    );
}

#[test]
fn a_file_with_a_chunk_dropped_from_the_middle_does_not_open() {
    let sealed = seal(&KEY, &file(3 * CHUNK + 5));
    let mut dropped = sealed[..SEALED_CHUNK].to_vec();
    dropped.extend_from_slice(&sealed[2 * SEALED_CHUNK..]);
    assert_eq!(opened_len(&dropped), Err(AttachmentError::Unopenable));
}

#[test]
fn a_file_with_two_chunks_swapped_does_not_open() {
    let sealed = seal(&KEY, &file(3 * CHUNK + 5));
    let mut swapped = sealed[SEALED_CHUNK..2 * SEALED_CHUNK].to_vec();
    swapped.extend_from_slice(&sealed[..SEALED_CHUNK]);
    swapped.extend_from_slice(&sealed[2 * SEALED_CHUNK..]);
    assert_eq!(opened_len(&swapped), Err(AttachmentError::Unopenable));
}

#[test]
fn a_file_with_a_sealed_chunk_appended_does_not_open() {
    let sealed = seal(&KEY, &file(2 * CHUNK));
    let mut longer = sealed.clone();
    longer.extend_from_slice(&sealed[..SEALED_CHUNK]);
    assert_eq!(opened_len(&longer), Err(AttachmentError::Unopenable));
}

#[test]
fn a_flipped_bit_or_another_key_does_not_open() {
    let mut sealed = seal(&KEY, &file(CHUNK + 9));
    assert_eq!(
        open(&[8; 32], &sealed).map(|v| v.len()),
        Err(AttachmentError::Unopenable)
    );
    sealed[CHUNK + 20] ^= 1;
    assert_eq!(opened_len(&sealed), Err(AttachmentError::Unopenable));
}

#[test]
fn nothing_at_all_does_not_open() {
    assert_eq!(opened_len(&[]), Err(AttachmentError::Unopenable));
}
