//! The inputs the targets start from (examples/seeds.rs writes them).

mod chain;
mod engine;
mod identities;
mod items;
mod lies;
mod log;
mod messages;
mod raw;
mod reaches;
mod releases;
mod requests;
mod saved;
mod seals;
mod server;

use std::path::Path;

use crate::reach::watch;
use crate::records::push;

pub type Seeds = Vec<(&'static str, Vec<u8>)>;
/// A target's name, its seeds by name and what takes them.
pub type Target = (&'static str, Seeds, fn(&[u8]));

pub fn all() -> Vec<Target> {
    vec![
        ("log_entry", log::entries(), |data| {
            drop(crate::log::entry(data))
        }),
        ("log_raw", raw::log(), crate::raw::log),
        (
            "identity",
            identities::identity(),
            crate::identities::identity,
        ),
        ("chain", chain::chain(), crate::chain::chain),
        ("text_forms", identities::texts(), crate::texts::text),
        ("mls_in", messages::handed(), crate::group::handed),
        (
            "message_open",
            messages::messages(),
            crate::messages::message,
        ),
        ("keyring", messages::keyring(), crate::messages::keyring),
        ("sealed", seals::sealed(), crate::seals::sealed),
        ("items", items::items(), crate::items::items),
        ("engine", engine::engine(), crate::engine::engine),
        ("engine_lies", lies::lies(), crate::engine::engine),
        ("peer", server::peer(), crate::server::peer),
        ("http_in", server::http_in(), crate::server::http_in),
        (
            "client_frame",
            server::client_frame(),
            crate::server::client_frame,
        ),
        ("copy", server::copy(), crate::server::copy),
        ("pages", requests::pages(), crate::requests::pages),
        ("requests", requests::requests(), crate::requests::requests),
        ("releases", releases::releases(), crate::releases::release),
        ("saved", saved::saved(), crate::saved::saved),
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

/// Before a target runs: the seeds in the repository are those written here,
/// and each gets to its reader (`reaches`), so a format that changed can't
/// leave the target feeding a closed door. With `MOOSE_FUZZ_REACHES` set it
/// prints what each gets to instead.
pub fn check(target: &str) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("seeds")
        .join(target);
    let all = all();
    let (_, seeds, run) = all
        .iter()
        .find(|(name, ..)| *name == target)
        .expect("a target has seeds");
    let kept = std::fs::read_dir(&folder)
        .expect("the seeds are there")
        .count();
    assert_eq!(kept, seeds.len(), "seeds/{target} holds others: {AGAIN}");
    // What a target prepares once gets to more than its first seed does.
    for (name, input) in seeds {
        // Before fuzzing starts nothing else says which one failed; where
        // others read the output, that stays unsaid.
        if std::env::var_os("CI").is_none() {
            eprintln!("Seed {target}/{name}");
        }
        run(input);
    }
    for (name, input) in seeds {
        let kept = std::fs::read(folder.join(name)).unwrap_or_default();
        assert!(
            kept == *input,
            "seeds/{target}/{name} is out of date: {AGAIN}"
        );
        let seen = watch(|| run(input));
        if std::env::var_os("MOOSE_FUZZ_REACHES").is_some() {
            println!("REACH {target}/{name}: {seen:?}");
            continue;
        }
        let marks = reaches::REACHES
            .iter()
            .find(|m| (m.0, m.1) == (target, *name));
        for what in marks.expect("it says what a seed gets to").2 {
            assert!(
                seen.contains(*what),
                "{target}/{name} no longer gets to: {what} ({seen:?})"
            );
        }
    }
}

const AGAIN: &str = "cargo run --manifest-path fuzz/Cargo.toml --example seeds";
