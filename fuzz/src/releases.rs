//! What the operator's program reads of a release before it trusts it, and the
//! signature by which it does.

use moose_host::release::history;
use moose_host::release::notice;
use moose_host::release::signature::{self, Keys};

use crate::reach::reached;

/// A file and its signature, made by ssh-keygen with the key in `SIGNERS`.
pub const SUMS: &[u8] = include_bytes!("../../crates/host/src/release/kept/SHA256SUMS");
pub const SIGNATURE: &[u8] = include_bytes!("../../crates/host/src/release/kept/SHA256SUMS.sig");
pub const NOTICE: &[u8] = include_bytes!("../../crates/host/src/release/kept/RELEASE");
pub const LIST: &[u8] = include_bytes!("../../crates/host/src/release/kept/RELEASES");
const SIGNERS: &str = include_str!("../../crates/host/src/release/kept/signers");

pub fn release(data: &[u8]) {
    // Without the lines around it there is one way to write a signature.
    if let Ok(read) = signature::read_data(data) {
        assert_eq!(signature::write_data(&read), data);
        reached("signature's data");
    }
    if signature::read(data).is_ok() {
        reached("signature");
    }
    // Only the one signature there is fits, however its lines are broken.
    let keys = Keys::read(SIGNERS).expect("the key of the tests");
    if signature::check(SUMS, &[data.to_vec()], &keys, 1).is_ok() {
        assert_eq!(signature::read(data), signature::read(SIGNATURE));
        reached("good");
    }
    // Nor does it fit anything else.
    if data != SUMS {
        assert!(signature::check(data, &[SIGNATURE.to_vec()], &keys, 1).is_err());
    }
    let is_plain = |name: &String| !name.contains('/') && !name.starts_with(['.', '-']);
    if let Ok(sums) = notice::sums(data) {
        assert!(!sums.is_empty() && sums.keys().all(is_plain));
        assert!(sums.values().all(|sum| sum.len() == 64));
        reached("sums");
    }
    if let Ok(notice) = notice::notice(data) {
        assert!(notice.sizes.keys().all(is_plain));
        assert!(notice.back_to.is_none_or(|back| back <= notice.version));
        reached("notice");
    }
    // There is one way to write a list of releases, and each of its lines is
    // one that goes on from those before it.
    if let Ok(read) = history::lines(data) {
        let known = read.seen_after(None);
        assert!(read.goes_on_from(&known).is_ok() && known.has(&read));
        if let Some(at) = data[..data.len() - 1].iter().rposition(|b| *b == b'\n') {
            let shorter = history::lines(&data[..=at]).expect("a list without its last line");
            assert!(read.goes_on_from(&shorter.seen_after(None)).is_ok());
            assert!(shorter.number() + 1 == read.number());
            reached("list");
        }
    }
    let _ = history::read(data, history::BEGIN.as_bytes(), "");
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = Keys::read(text);
        let _ = signature::needed(text);
    }
}
