//! What the engine puts out, and the clock it does so by.

/// The time as last given.
#[derive(Clone, Copy, Default)]
pub(crate) struct Clock {
    /// Unix seconds: what is signed is dated by it, and what others dated
    /// held against it.
    pub(crate) now: u64,
    /// What waits count in, ms: it runs with the clock given and never goes
    /// back, as whatever waits would wait for as long as that did.
    pub(crate) now_ms: u64,
    /// How far that is ahead of the clock given, once that was set back.
    pub(crate) set_back_ms: u64,
}

/// The engine's way out.
#[derive(Default)]
pub(crate) struct Out {
    pub(crate) clock: Clock,
}
