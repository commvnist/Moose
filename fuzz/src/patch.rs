//! Changes to bytes that are made anew in each run (what MLS makes can't be
//! fixed), so an input holds the changes: each two bytes for where, one for
//! how, and one more.

pub fn patched(bytes: &[u8], patches: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    for patch in patches.as_chunks::<4>().0 {
        let [low, high, how, value] = *patch;
        if out.is_empty() {
            break;
        }
        let at = usize::from(u16::from_le_bytes([low, high])) % out.len();
        match how % 4 {
            0 => out[at] ^= value,
            1 => out[at] = value,
            2 => out.truncate(at),
            _ => out.insert(at, value),
        }
    }
    out
}
