//! Looking through the commits of a slot's group, a page at a time, for one
//! that lets this device in.

use moose_core::community::Id;
use moose_proto::v1 as pb;

use super::Groups;
use super::place::{Looked, Looking, Seek, Started};
use crate::{Candidate, STARTS_NOTED, replaces};

impl Groups {
    /// Takes in one page of a look through the commits of the slot's group
    /// ([`crate::Engine::look_through`]).
    pub(crate) fn looked_at(&mut self, slot: Id, mut seek: Seek, page: &pb::Commits) -> Looking {
        let there = page.commits.iter().filter(|c| c.epoch >= seek.next);
        let there: Vec<_> = there.cloned().collect();
        seek.found.extend(Candidate::among(&there));
        // Each that began while this device is out, not only the first.
        let out = &mut self.slots.entry(slot).or_default().outside;
        if let Some((before, noted)) = &mut out.stood_at {
            let starts = there.iter().filter(|c| c.epoch >= *noted);
            let starts = starts.filter(|c| replaces(slot, c));
            let starts = starts.filter_map(|c| Started::of(c, *before));
            out.started_by.extend(starts);
            let more = out.started_by.len().saturating_sub(STARTS_NOTED);
            out.started_by.drain(..more);
            *noted = there.last().map_or(*noted, |c| c.epoch + 1).max(*noted);
        }
        let s = self.slots.entry(slot).or_default();
        let last = there.last().map(|c| c.epoch + 1);
        // The server may order one while it puts the page together, which
        // then lacks it. Lacking it twice, it is gone.
        let lacks = last.is_none() && seek.next < page.epoch && !seek.asked_again;
        if lacks || last.is_some_and(|last| last < page.epoch) {
            seek.next = last.unwrap_or(seek.next);
            seek.asked_again = lacks;
            let next = seek.next;
            s.seek = Some(seek);
            return Looking::On(next);
        }
        // What it went on from was looked through before.
        let before = s
            .looked
            .filter(|l| l.log == seek.log && l.until >= seek.from);
        s.looked = Some(Looked {
            from: before.map_or(seek.from, |l| l.from.min(seek.from)),
            until: page.epoch,
            log: seek.log,
        });
        if seek.starts && seek.found.is_empty() {
            return Looking::Start;
        }
        Looking::Join(seek.found)
    }
}
