//! One function per fuzz target: each takes any bytes, hands them to the
//! readers of one kind of thing others send, and panics where a promise of
//! theirs is broken. A signature or a seal would stop changed bytes at the
//! first check, so most targets take the bytes as the content and sign or
//! seal it themselves, with fixed keys.

pub mod chain;
pub mod engine;
pub mod group;
pub mod hub;
pub mod identities;
pub mod items;
pub mod log;
pub mod messages;
pub mod mutate;
pub mod patch;
pub mod people;
pub mod raw;
pub mod reach;
pub mod records;
pub mod releases;
pub mod requests;
pub mod saved;
pub mod sealing;
pub mod seals;
pub mod seeds;
pub mod server;
pub mod texts;

/// A target's whole program: how its input is built ([`mutate::Shape`]) and
/// the function that takes it.
#[macro_export]
macro_rules! target {
    ($shape:ident $(($head:expr))?, $run:path) => {
        libfuzzer_sys::fuzz_target!(
            init: $crate::seeds::check(env!("CARGO_BIN_NAME")),
            |data: &[u8]| {
                $run(data);
            }
        );
        libfuzzer_sys::fuzz_mutator!(|data: &mut [u8], size: usize, max: usize, seed: u32| {
            let shape = $crate::mutate::Shape::$shape $(($head))?;
            $crate::mutate::mutate(shape, data, size, max, seed, libfuzzer_sys::fuzzer_mutate)
        });
    };
}
