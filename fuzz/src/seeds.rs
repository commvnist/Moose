//! The inputs the targets start from (examples/seeds.rs writes them).

mod engine;
mod identities;
mod items;
mod log;
mod messages;
mod raw;
mod seals;
mod server;

use crate::records::push;

pub type Seeds = Vec<(&'static str, Vec<u8>)>;

/// Each target's seeds, by name.
pub fn all() -> Vec<(&'static str, Seeds)> {
    vec![
        ("log_entry", log::entries()),
        ("log_raw", raw::log()),
        ("identity", identities::identity()),
        ("text_forms", identities::texts()),
        ("mls_in", messages::handed()),
        ("message_open", messages::messages()),
        ("keyring", messages::keyring()),
        ("sealed", seals::sealed()),
        ("items", items::items()),
        ("engine", engine::engine()),
        ("peer", server::peer()),
        ("http_in", server::http_in()),
        ("client_frame", server::client_frame()),
        ("copy", server::copy()),
    ]
}

/// An input: how it starts, then its records.
fn input<B: AsRef<[u8]>>(head: &[u8], records: &[(u8, B)]) -> Vec<u8> {
    let mut out = head.to_vec();
    for (tag, bytes) in records {
        push(&mut out, *tag, bytes.as_ref());
    }
    out
}
