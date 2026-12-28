//! What an app saved, damaged on its disk or by a write cut short.

use moose_client::Engine;
use moose_proto::Message;
use moose_proto::v1::{self as pb};

use crate::engine::settled_by;
use crate::hub::HOME;
use crate::patch::patched;
use crate::reach::reached;
use crate::records::Records;

/// What a record damages; its bytes are [`patched`] changes. Those with a
/// place start with two bytes for which one.
pub const STATE: u8 = 0;
/// A value the groups are kept in.
pub const STORE: u8 = 1;
/// That one is gone, and as many after it as its next byte says.
pub const STORE_GONE: u8 = 2;
/// A group's keys and where it starts.
pub const GROUP: u8 = 3;
/// The log ends early.
pub const LOG: u8 = 4;
const KINDS: u8 = 5;

/// The first byte says whose state it is ([`settled_by`]).
pub fn saved(data: &[u8]) {
    let Some((&which, rest)) = data.split_first() else {
        return;
    };
    settled_by(which, |whole| {
        let mut state = pb::ClientState::decode(whole).expect("the state is whole");
        let mut bytes = None;
        let mut groups_alone = true;
        for (tag, change) in Records(rest).take(20) {
            let kind = tag % KINDS;
            groups_alone &= matches!(kind, STORE | STORE_GONE | GROUP);
            if kind == STATE {
                let whole = bytes.get_or_insert_with(|| state.encode_to_vec());
                *whole = patched(whole, change);
                continue;
            }
            let Some((&[low, high], change)) = change.split_first_chunk() else {
                continue;
            };
            let at = usize::from(u16::from_le_bytes([low, high]));
            match kind {
                STORE if !state.store.is_empty() => {
                    let at = at % state.store.len();
                    state.store[at].value = patched(&state.store[at].value, change);
                }
                STORE_GONE if !state.store.is_empty() => {
                    let from = at % state.store.len();
                    let many = 1 + usize::from(change.first().copied().unwrap_or(0));
                    let to = (from + many).min(state.store.len());
                    state.store.drain(from..to);
                }
                GROUP if !state.saved_groups.is_empty() => {
                    let at = at % state.saved_groups.len();
                    let group = patched(&state.saved_groups[at].encode_to_vec(), change);
                    if let Ok(group) = pb::SavedGroup::decode(group.as_slice()) {
                        state.saved_groups[at] = group;
                    }
                }
                LOG => state.log.truncate(at),
                _ => {}
            }
        }
        let bytes = bytes.unwrap_or_else(|| state.encode_to_vec());
        let engine = Engine::restore(&bytes, HOME).ok();
        reached(match &engine {
            Some(_) => "loads",
            None => "doesn't load",
        });
        assert!(
            engine.is_some() || !groups_alone,
            "a damaged group closes everything"
        );
        engine
    });
}
