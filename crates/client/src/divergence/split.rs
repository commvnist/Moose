//! A server whose log parted from this one. Where a failover explains that,
//! the rule for such splits says which side counts: a copy that took the
//! conversation over lacked changes this device holds, and nobody but the
//! failed hub, which may never come back, could say so. This device then
//! finds where the two part by itself, and follows the side that won
//! ([`Engine::give_way`]).
//!
//! Where nothing explains it, the server went back to an older state and on
//! from there without changes this device holds. Following it could undo a
//! removal, and a server can go back whenever it likes: so the person is told
//! what is missing and decides ([`Engine::went_on`], lacking.rs).

use moose_core::community::{Onward, Side, entry_hash, winning_side};
use moose_proto::v1::{self as pb, Signed, client_frame::Request};

use super::Divergence;
use super::host::{DivergenceHost, DivergenceView};
use crate::{Community, ENTRIES_PAGE, Pending, decode_entry, is_failover};

/// How far back the first look goes, each next one going four times as far.
const BACK: u64 = 16;

/// How long the person isn't told that the logs differ while this looks.
pub(crate) const LOOKS_MS: u64 = 30_000;

const TOO_OLD: &str = "This conversation can't go on at the other server: its copy is from before the conversation was moved or changed hands. Wait until its own server is back.";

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
    theirs: Option<Theirs>,
    /// When the person is told all the same, unless they were.
    pub(crate) tell_at: Option<u64>,
}

pub(crate) enum Theirs {
    /// A failover explains it.
    Won(Box<Community>),
    /// Nothing does.
    WentOn(Box<Onward>),
}

impl Theirs {
    fn take(&mut self, entry: &Signed) -> bool {
        match self {
            Theirs::Won(theirs) => theirs.apply(entry).is_ok(),
            Theirs::WentOn(theirs) => theirs.take(entry).is_ok(),
        }
    }
}

/// When the server's log is asked for again after it couldn't be had.
const AGAIN_MS: u64 = 60_000;

impl Divergence {
    pub(super) fn read_split_anew(&mut self, host: &mut DivergenceHost<'_>) {
        (self.restoring.split, self.restoring.split_looked) = (None, false);
        self.restoring.unreadable = false;
        self.look_for_split(host);
    }

    /// The server went on where no failover explains it.
    pub(super) fn went_on_from(
        &self,
        view: &DivergenceView<'_>,
        after: u64,
        entry: &Signed,
    ) -> Option<Theirs> {
        let after = usize::try_from(after).ok()?;
        let base = Community::replay(view.log().get(..=after)?).ok()?;
        let ours = view.community().cloned()?;
        let since = view.log().get(after + 1..)?;
        let mut theirs = Theirs::WentOn(Box::new(Onward::new(base, ours, since)));
        theirs.take(entry).then_some(theirs)
    }

    /// Reads the server's log back to where it parts from this one, once on
    /// a connection. Whether that is under way.
    pub(super) fn look_for_split(&mut self, host: &mut DivergenceHost<'_>) -> bool {
        if self.restoring.split.is_some() {
            return true;
        }
        let Some(c) = host.community().cloned() else {
            return false;
        };
        if !host.signed_in() || self.restoring.split_looked {
            return false;
        }
        self.restoring.split_looked = true;
        self.restoring.split = Some(Split {
            after: c.head_sequence.saturating_sub(BACK),
            back: BACK,
            tell_at: Some(host.now_ms() + LOOKS_MS),
            ..Split::default()
        });
        self.ask_split(host);
        true
    }

    pub(super) fn ask_split(&mut self, host: &mut DivergenceHost<'_>) {
        let Some(split) = &self.restoring.split else {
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
                reads_take_over: true,
            }),
        );
    }

    /// More of the server's log, or none (`None`).
    pub(super) fn split_read(&mut self, host: &mut DivergenceHost<'_>, page: Option<pb::Entries>) {
        let Some(mut split) = self.restoring.split.take() else {
            return;
        };
        let Some(page) = page else {
            self.restoring.split_looked = false;
            self.restoring.split_at = Some(host.now_ms() + AGAIN_MS);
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
                self.restoring.split = Some(split);
                return self.ask_split(host);
            }
            split.found = true;
        }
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
                let theirs = match self.wins_from(host, split.after, &entry) {
                    Some(theirs) => Some(Theirs::Won(Box::new(theirs))),
                    // A replica is judged by its hub's log alone.
                    None if host.is_reading() => None,
                    None => self.went_on_from(&host.view(), split.after, &entry),
                };
                let Some(theirs) = theirs else {
                    return self.cannot_read_split(host);
                };
                split.theirs = Some(theirs);
            } else if !split.theirs.as_mut().is_some_and(|c| c.take(&entry)) {
                return self.cannot_read_split(host);
            }
            split.entries.push(entry);
        }
        // However long it is: to end this somewhere would shut out those who
        // know what is missing, and whoever writes there could bring it about.
        let read = split.after + split.entries.len() as u64;
        if got > 0 && page.head.is_some_and(|h| h.sequence > read) {
            self.restoring.split = Some(split);
            return self.ask_split(host);
        }
        if let Some(Theirs::WentOn(theirs)) = split.theirs {
            return self.parted(host, split.after, split.entries, theirs);
        }
        let gone_way = !split.entries.is_empty()
            && host.give_way(
                self,
                pb::Superseded {
                    entries: split.entries,
                    ..Default::default()
                },
            );
        if !gone_way {
            self.cannot_read_split(host);
        }
    }

    /// The server gives its log to members, and doesn't take this one for one:
    /// asking again would bring the same. Known there again, as the join is
    /// looked for or on the next connection, it is read anew.
    pub(super) fn split_kept_from_me(&mut self, host: &mut DivergenceHost<'_>) {
        if self.restoring.split.take().is_none() {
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
        let split = self.restoring.split.as_ref()?;
        Some(split.after + split.entries.len() as u64)
    }

    /// The server's log can't be followed from this one.
    pub(super) fn cannot_read_split(&mut self, host: &mut DivergenceHost<'_>) {
        self.restoring.unreadable = true;
        self.tell_restored(host);
    }

    /// This log up to `after` and on with `entry`, where that is a failover
    /// that wins against what this log holds from there.
    pub(super) fn wins_from(
        &self,
        host: &DivergenceHost<'_>,
        after: u64,
        entry: &Signed,
    ) -> Option<Community> {
        if !is_failover(entry) {
            return None;
        }
        let after = usize::try_from(after).ok()?;
        let mut at_fork = Community::replay(host.log().get(..=after)?).ok()?;
        self.failover_wins(&host.view(), &at_fork, entry).ok()?;
        at_fork.apply(entry).ok()?;
        Some(at_fork)
    }

    /// The conversation as the copy whose log ends at `head` has it, which
    /// may lack changes this device holds: a failover to it is signed on that.
    /// Err where this device's log rules one out.
    pub(super) fn as_copied(
        &self,
        view: &DivergenceView<'_>,
        head: Option<&pb::Head>,
    ) -> Result<Community, &'static str> {
        let c = view.community().ok_or(TOO_OLD)?;
        let Some(head) = head.filter(|h| h.sequence < c.head_sequence) else {
            return Ok(c.clone());
        };
        let at = usize::try_from(head.sequence).map_err(|_| TOO_OLD)?;
        if entry_hash(&view.log()[at]).as_slice() != head.hash.as_slice() {
            return Err(TOO_OLD);
        }
        Community::replay(&view.log()[..=at]).map_err(|_| TOO_OLD)
    }

    /// Whether failover `entry`, signed on `copied`, wins against what this
    /// device's log holds past that: else no other member would follow it.
    pub(super) fn failover_wins(
        &self,
        view: &DivergenceView<'_>,
        copied: &Community,
        entry: &Signed,
    ) -> Result<(), &'static str> {
        let from = usize::try_from(copied.head_sequence + 1).map_err(|_| TOO_OLD)?;
        let lost: Vec<Signed> = view.log().iter().skip(from).cloned().collect();
        let theirs = std::slice::from_ref(entry);
        if lost.is_empty() || winning_side(copied, &lost, theirs) == Some(Side::Theirs) {
            Ok(())
        } else {
            Err(TOO_OLD)
        }
    }

    /// The copy took this device's own failover `entry`, signed on a log
    /// shorter than this one: gives way to it.
    pub(super) fn took_over_a_shorter_log(
        &mut self,
        host: &mut DivergenceHost<'_>,
        entry: &Signed,
    ) -> bool {
        let shorter = decode_entry(entry).is_some_and(|e| e.sequence < host.log().len() as u64);
        shorter
            && is_failover(entry)
            && host.give_way(
                self,
                pb::Superseded {
                    entries: vec![entry.clone()],
                    ..Default::default()
                },
            )
    }
}
