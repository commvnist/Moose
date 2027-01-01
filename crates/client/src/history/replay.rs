//! The log held, and what replaying it gave.

use moose_core::community::Community;
use moose_e2ee::encryption::ReaderTracker;
use moose_proto::v1::Signed;

/// What nearly every module reads. Only the engine's log sequence changes it.
pub(crate) struct Replay {
    /// The log, entry `i` at sequence `i`.
    pub(crate) log: Vec<Signed>,
    /// The log replayed.
    pub(crate) community: Option<Community>,
    /// Each channel's readers, and what each entry changed in them, so a
    /// commit's readers can be found for the head it names.
    pub(crate) tracker: ReaderTracker,
    /// An entry joined the log since [`crate::Engine::take_log_moved`] last
    /// answered: the app saves the engine then, so a reload while the
    /// community's servers can't be reached finds the log it showed.
    pub(crate) log_moved: bool,
}
