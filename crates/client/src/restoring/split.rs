//! A server whose log parted from this one: it went back to an older state and
//! on from there without changes this device holds. Following it could undo a
//! removal, and a server can go back whenever it likes: so this device reads
//! its log back to where the two part, and goes over to it only as
//! `starting` says ([`Engine::went_on`]).
//!
//! [`Engine::went_on`]: crate::Engine::went_on

use moose_core::community::{Onward, entry_hash};
use moose_proto::v1::{self as pb, Signed, client_frame::Request};

use super::Restoring;
use super::host::{RestoringHost, RestoringView};
use crate::{Community, ENTRIES_PAGE, Pending, decode_entry};

/// How far back the first look goes, each next one going four times as far.
const BACK: u64 = 16;

/// How long the person isn't told that the logs differ while this looks.
pub(crate) const LOOKS_MS: u64 = 30_000;

/// The server's log read back to where it parts from this one.
#[derive(Default)]
pub(crate) struct Split {
    /// Entries are asked for from the one after this.
    after: u64,
    back: u64,
    /// Those from where the logs part, once that is found.
    entries: Vec<Signed>,
    found: bool,
    /// This log up to there, and on with those.
    theirs: Option<Box<Onward>>,
    /// When the person is told all the same, unless they were.
    pub(crate) tell_at: Option<u64>,
}

/// When the server's log is asked for again after it couldn't be had.
const AGAIN_MS: u64 = 60_000;

impl Restoring {
    pub(super) fn read_split_anew(&mut self, host: &mut RestoringHost<'_>) {
        (self.split, self.split_looked) = (None, false);
        self.unreadable = false;
        self.look_for_split(host);
    }

    /// The server went on from entry `after` with `entry`.
    pub(super) fn went_on_from(
        &self,
        view: &RestoringView<'_>,
        after: u64,
        entry: &Signed,
    ) -> Option<Box<Onward>> {
        let after = usize::try_from(after).ok()?;
        let base = Community::replay(view.log().get(..=after)?).ok()?;
        let ours = view.community().cloned()?;
        let since = view.log().get(after + 1..)?;
        let mut theirs = Box::new(Onward::new(base, ours, since));
        theirs.take(entry).ok()?;
        Some(theirs)
    }

    /// Reads the server's log back to where it parts from this one, once on
    /// a connection. Whether that is under way.
    pub(super) fn look_for_split(&mut self, host: &mut RestoringHost<'_>) -> bool {
        if self.split.is_some() {
            return true;
        }
        let Some(c) = host.community().cloned() else {
            return false;
        };
        if !host.signed_in() || self.split_looked {
            return false;
        }
        self.split_looked = true;
        self.split = Some(Split {
            after: c.head_sequence.saturating_sub(BACK),
            back: BACK,
            tell_at: Some(host.now_ms() + LOOKS_MS),
            ..Split::default()
        });
        self.ask_split(host);
        true
    }

    pub(super) fn ask_split(&mut self, host: &mut RestoringHost<'_>) {
        let Some(split) = &self.split else {
            return;
        };
        let after = split.after + split.entries.len() as u64;
        host.request(
            self,
            Pending::Split,
            Request::GetEntries(pb::GetEntries {
                after,
                from_start: false,
                limit: ENTRIES_PAGE,
            }),
        );
    }

    /// More of the server's log, or none (`None`).
    pub(super) fn split_read(&mut self, host: &mut RestoringHost<'_>, page: Option<pb::Entries>) {
        let Some(mut split) = self.split.take() else {
            return;
        };
        let Some(page) = page else {
            self.split_looked = false;
            self.split_at = Some(host.now_ms() + AGAIN_MS);
            return self.tell_restored(host);
        };
        if !split.found {
            let ours = usize::try_from(split.after).ok();
            let ours = ours.and_then(|at| host.log().get(at)).map(entry_hash);
            let first = page.entries.first().and_then(decode_entry);
            let follows = first.is_some_and(|e| {
                ours.is_some_and(|hash| e.previous_hash.as_slice() == hash.as_slice())
            });
            if !follows {
                if split.after == 0 {
                    return self.cannot_read_split(host);
                }
                split.back = split.back.saturating_mul(4);
                split.after = split.after.saturating_sub(split.back);
                self.split = Some(split);
                return self.ask_split(host);
            }
            split.found = true;
        }
        host.take_beside_lost(&page);
        let got = page.entries.len();
        for entry in page.entries {
            // What both hold is behind where they part.
            let at = split.after + 1;
            if split.entries.is_empty() {
                let ours = usize::try_from(at).ok().and_then(|at| host.log().get(at));
                if ours.is_some_and(|o| entry_hash(o) == entry_hash(&entry)) {
                    split.after = at;
                    continue;
                }
                let Some(theirs) = self.went_on_from(&host.view(), split.after, &entry) else {
                    return self.cannot_read_split(host);
                };
                split.theirs = Some(theirs);
            } else if !split
                .theirs
                .as_mut()
                .is_some_and(|c| c.take(&entry).is_ok())
            {
                return self.cannot_read_split(host);
            }
            split.entries.push(entry);
        }
        // However long it is: to end this somewhere would shut out those who
        // know what is missing, and whoever writes there could bring it about.
        let read = split.after + split.entries.len() as u64;
        if got > 0 && page.head.is_some_and(|h| h.sequence > read) {
            self.split = Some(split);
            return self.ask_split(host);
        }
        match split.theirs {
            Some(theirs) => self.parted(host, split.after, split.entries, theirs),
            None => self.cannot_read_split(host),
        }
    }

    /// The server gives its log to members, and doesn't take this one for one:
    /// asking again would bring the same. Known there again, as the join is
    /// looked for or on the next connection, it is read anew.
    pub(super) fn split_kept_from_me(&mut self, host: &mut RestoringHost<'_>) {
        if self.split.take().is_none() {
            return;
        }
        if host.member() {
            // Removed without having heard of it: that answer says so.
            host.fetch_entries(self);
        }
        self.tell_restored(host);
    }

    /// After which entry the server's log is asked for.
    #[cfg(test)]
    pub(super) fn split_asks_after(&self) -> Option<u64> {
        let split = self.split.as_ref()?;
        Some(split.after + split.entries.len() as u64)
    }

    /// The server's log can't be followed from this one.
    pub(super) fn cannot_read_split(&mut self, host: &mut RestoringHost<'_>) {
        self.unreadable = true;
        self.tell_restored(host);
    }
}
