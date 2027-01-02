//! State saved by `93f0d7e4c`, before the engine's channels and group slots
//! were split among its modules, restores and is saved back unchanged.
//!
//! The files are what that commit wrote after restoring them: states its own
//! tests made, chosen to hold every saved field between them, and one with the
//! three that no test made added by hand. A file is named after its hub. The
//! device's store comes in no order of its own, so it is sorted by key in the
//! files and before comparing.

use moose_client::Engine;
use moose_core::secrets::Secrets;
use moose_proto::Message as _;
use moose_proto::v1::ClientState;

#[test]
fn state_saved_before_the_split_is_saved_back_the_same() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/saved_state");
    let mut seen = 0;
    for file in std::fs::read_dir(dir).unwrap() {
        let file = file.unwrap();
        let name = file.file_name().into_string().unwrap();
        let (_, hub) = name.split_once('~').unwrap();
        let saved = std::fs::read(file.path()).unwrap();
        // The account's secrets came after that commit.
        let mut before = ClientState::decode(saved.as_slice()).unwrap();
        before.secrets = Secrets::first([1; 32]).renewed().to_bytes().to_vec();
        let saved = before.encode_to_vec();
        let engine = Engine::restore(&saved, hub).unwrap();
        let mut again = ClientState::decode(engine.snapshot().as_slice()).unwrap();
        again.store.sort_by(|a, b| a.key.cmp(&b.key));
        assert_eq!(again, before, "{name}");
        assert!(again.encode_to_vec() == saved, "{name}: other bytes");
        seen += 1;
    }
    assert_eq!(seen, 16);
}
