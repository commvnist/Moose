//! Restoring: what to do where the server went back to an older state.
//!
//! Its database was put back from a backup older than what this device holds.
//! Where it only lacks what it once took, this device gives that back
//! (`giving`). Where it went on without it, its log parted from this one:
//! this device reads it back to there (`split`) and finds what is missing
//! (`lacking`). The owner says once for all that it counts all the same, and
//! each device goes over to it then (`starting`).
//!
//! That state is private here. The engine reaches it through its own methods,
//! and what is done here reads and changes engine state through
//! [`host::RestoringHost`] (which gives the inputs it reads and the effects
//! it asks for) and [`host::RestoringView`] where it only reads. The
//! `impl Engine` wrappers in this file still have full access to the engine's
//! fields.

use std::collections::BTreeSet;

use moose_core::community::Id;
#[cfg(test)]
use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, ErrorCode, Signed};

use crate::{ClientError, Engine};

use giving::{Giving, Restored};
use host::{RestoringHost, RestoringView};
use lacking::WentOn;

pub(crate) mod giving;
pub(crate) mod host;
pub(crate) mod lacking;
mod replies;
pub(crate) mod split;
pub(crate) mod starting;
pub(crate) mod words;

/// How this engine's log and groups compare with the server's.
#[derive(Default)]
pub(crate) struct Restoring {
    told: Restored,
    /// Changes the server lacks, being given back on this connection.
    giving: Option<Giving>,
    /// The server doesn't know this member's join: when to look again.
    join_at: Option<u64>,
    /// How often it was looked for.
    join_looks: usize,
    differs: bool,
    /// Other keys took the place of this member's there.
    pub(crate) replaced: bool,
    /// The server's log, being read back to where it parts from this one,
    /// and whether it was on this connection.
    pub(crate) split: Option<split::Split>,
    pub(crate) split_looked: bool,
    /// When it is asked for again, as it couldn't be had.
    pub(crate) split_at: Option<u64>,
    /// It was, and can't be followed.
    pub(crate) unreadable: bool,
    /// The log that went on without changes that this device knows, or that
    /// others do.
    pub(crate) parted: Option<lacking::Parted>,
    /// The person starts over from there.
    pub(crate) starting: Option<starting::Starting>,
    lost_known: starting::Lost,
    /// The slots whose group the server lost, until a group holds this
    /// device there again.
    lost: BTreeSet<Id>,
}

impl Restoring {
    /// What was under way ends with the connection: the next one compares
    /// the logs afresh.
    pub(crate) fn disconnected(&mut self) {
        self.giving = None;
        self.join_at = None;
        self.split = None;
        self.split_looked = false;
        self.split_at = None;
        self.unreadable = false;
        self.starting_disconnected();
    }
}

impl Engine {
    pub(crate) fn with_restoring<T>(
        &mut self,
        f: impl FnOnce(&mut Restoring, &mut RestoringHost<'_>) -> T,
    ) -> T {
        let mut restoring = std::mem::take(&mut self.restoring);
        let result = f(&mut restoring, &mut RestoringHost::new(self));
        self.restoring = restoring;
        result
    }

    pub(crate) fn restoring_disconnected(&mut self) {
        self.restoring.disconnected();
    }

    /// As while changes are given back to a server that lacks them.
    #[cfg(test)]
    pub(crate) fn seem_giving_back(&mut self) {
        self.restoring.seem_giving();
    }

    pub(crate) fn set_restoring_replaced(&mut self, replaced: bool) {
        self.restoring.replaced = replaced;
    }
}

impl Engine {
    #[cfg(test)]
    pub(crate) fn read_split_anew(&mut self) {
        self.with_restoring(|restoring, host| restoring.read_split_anew(host));
    }

    #[cfg(test)]
    pub(crate) fn look_for_split(&mut self) -> bool {
        self.with_restoring(|restoring, host| restoring.look_for_split(host))
    }

    pub(crate) fn split_read(&mut self, page: Option<pb::Entries>) {
        self.with_restoring(|restoring, host| restoring.split_read(host, page));
    }

    pub(crate) fn split_kept_from_me(&mut self) {
        self.with_restoring(|restoring, host| restoring.split_kept_from_me(host));
    }

    #[cfg(test)]
    pub(crate) fn split_asks_after(&self) -> Option<u64> {
        self.restoring.split_asks_after()
    }

    #[cfg(test)]
    pub(crate) fn cannot_read_split(&mut self) {
        self.with_restoring(|restoring, host| restoring.cannot_read_split(host));
    }
}

impl Engine {
    pub(crate) fn compare_heads(&mut self, head: Option<&pb::Head>) {
        self.with_restoring(|restoring, host| restoring.compare_heads(host, head));
    }

    pub(crate) fn join_lost(&mut self) -> bool {
        self.with_restoring(|restoring, host| restoring.join_lost(host))
    }

    pub(crate) fn restores_no_more(&mut self) {
        self.restoring.restores_no_more();
    }

    pub(crate) fn look_for_join(&mut self) {
        self.with_restoring(|restoring, host| restoring.look_for_join(host));
    }

    pub(crate) fn join_still_lost(&mut self) {
        self.with_restoring(|restoring, host| restoring.join_still_lost(host));
    }

    pub(crate) fn give_own_keys(&mut self, head: &pb::Head) {
        self.with_restoring(|restoring, host| restoring.give_own_keys(host, head));
    }

    pub(crate) fn join_found(&mut self, e: pb::Entries) {
        self.with_restoring(|restoring, host| restoring.join_found(host, e));
    }

    pub(crate) fn giving_back(&self) -> bool {
        self.restoring.giving_back()
    }

    pub(crate) fn log_differs(&self) -> bool {
        self.restoring.log_differs()
    }

    pub fn restored(&self) -> Restored {
        self.restoring.restored()
    }

    pub(crate) fn found_to_differ(&mut self) {
        self.with_restoring(|restoring, host| restoring.found_to_differ(host));
    }

    pub(crate) fn restoring_wakeup(&self) -> Option<u64> {
        self.restoring.restoring_wakeup()
    }

    pub(crate) fn restoring_tick(&mut self) {
        self.with_restoring(|restoring, host| restoring.restoring_tick(host));
    }

    pub(crate) fn given_back(&mut self) {
        self.with_restoring(|restoring, host| restoring.given_back(host));
    }

    pub(crate) fn give_back_refused(&mut self, code: ErrorCode) {
        self.with_restoring(|restoring, host| restoring.give_back_refused(host, code));
    }

    pub(crate) fn giving_look_failed(&mut self) {
        self.with_restoring(|restoring, host| restoring.giving_look_failed(host));
    }

    pub(crate) fn give_back_from(&mut self, head: Option<&pb::Head>) -> bool {
        self.with_restoring(|restoring, host| restoring.give_back_from(host, head))
    }

    pub(crate) fn other_log(&self, entry: &Signed) -> bool {
        let view = RestoringView::new(self);
        self.restoring.other_log(&view, entry)
    }

    pub(crate) fn group_lost(&self, slot: Id, page: &pb::Commits) -> bool {
        let view = RestoringView::new(self);
        self.restoring.group_lost(&view, slot, page)
    }

    pub(crate) fn let_go_of_lost(
        &mut self,
        slot: Id,
        page: &pb::Commits,
    ) -> Result<(), ClientError> {
        self.with_restoring(|restoring, host| restoring.let_go_of_lost(host, slot, page))
    }

    pub(crate) fn lost_no_more(&mut self, slot: Id) {
        self.with_restoring(|restoring, host| restoring.lost_no_more(host, slot));
    }

    pub(crate) fn tell_restored(&mut self) {
        self.with_restoring(|restoring, host| restoring.tell_restored(host));
    }
}

impl Engine {
    /// What the log lacks where the server went back to an older state and on
    /// from there, until whoever owns it says that it counts all the same.
    /// Until then a device that knows more shows what it has, and sends
    /// nothing.
    pub fn went_on(&self) -> Option<WentOn> {
        self.restoring.went_on()
    }

    /// The person starts the community over from the server's state, which
    /// [`Engine::went_on`] said as `id`. This device does again what the lines
    /// `done` say. False where that isn't theirs to say, or something else is
    /// missing by now.
    pub fn start_over(&mut self, id: &str, done: &[String]) -> bool {
        let starts = self.with_restoring(|restoring, host| restoring.start_over(host, id, done));
        if starts {
            self.pump();
        }
        starts
    }

    pub(crate) fn lost_was_given(&mut self) {
        self.restoring.lost_was_given();
    }

    pub(crate) fn look_at_lost(&mut self) {
        self.with_restoring(|restoring, host| restoring.look_at_lost(host));
    }

    pub(crate) fn parted_goes_on(&mut self, entry: &Signed) {
        self.with_restoring(|restoring, host| restoring.parted_goes_on(host, entry));
    }

    #[cfg(test)]
    pub(crate) fn reads_on(&mut self, after: u64, entries: Vec<Signed>) {
        self.with_restoring(|restoring, host| restoring.reads_on(host, after, entries));
    }
}

#[cfg(test)]
impl Engine {
    pub(crate) fn who(&self, member: &PublicKey) -> String {
        let view = RestoringView::new(self);
        self.restoring.who(&view, member)
    }
}
