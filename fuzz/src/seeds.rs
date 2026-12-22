//! The inputs the targets start from (examples/seeds.rs writes them).

mod log;

pub type Seeds = Vec<(&'static str, Vec<u8>)>;

/// Each target's seeds, by name.
pub fn all() -> Vec<(&'static str, Seeds)> {
    vec![("log_entry", log::entries())]
}
