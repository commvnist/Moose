//! Key links: each step of a channel's group leaves, at the server, the key
//! before it sealed under the key after it ([`moose_e2ee::links`]). So whoever
//! has come into the group reads back from there to the first message, with
//! nobody else there to ask.
//!
//! - *Made* with each commit, by who makes it. Where a channel's run in another
//!   group begins that isn't known until the server has said where, so there
//!   whoever began the group puts it right after.
//! - *Checked* by every app that holds both keys as it takes the commit. Where
//!   no link leads where it should, one puts a good one there beside it, at a
//!   moment drawn by chance, so that few do. As the group begins anew, it is
//!   looked at whether those of the steps before are still there: a server put
//!   back to a backup lost them. That is asked signed in, as the link is put:
//!   by a pass it would show whose that is.
//! - *Walked* from the nearest key held back to what is lacking. A key found so
//!   is one to try ([`moose_e2ee::encryption::HeldKey::unchecked`]). Where no
//!   link leads on, the members are asked for the keys ([`super::told_keys`]).
//! - *Withheld* for the steps taken while somebody saw the channel who was let
//!   in against the rules ([`super::opened`]). They have the key of such a step,
//!   and a link would give them, and a server that is with them, all before it.
//!   Of a step that this device wasn't there for it doesn't know, and puts none.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::Id;
use moose_e2ee::encryption::{Group, LinkFound};
use moose_proto::v1 as pb;

use super::missing_keys::MissingKeys;
use super::{Around, ChannelGroups, Groups};
use crate::{Pending, Request, random_below};

/// Within how long a link that is lacking is put there by somebody (ms).
pub(crate) const MENDED_WITHIN_MS: u64 = 10 * 60 * 1000;
/// How many steps are looked at, and put right, at once: as many links as the
/// server takes in one request.
const LOOKED_AT_ONCE: u64 = 64;
/// As many links stand for one step; the server takes no more. Two of them are
/// for who may manage the channel, which this device leaves to the server.
const PLACES: usize = 6;
/// How many steps further back than what is lacking is walked: what is read
/// next lacks those.
const WALKED_ON: u64 = 256;
/// When a walk that ended goes on, as somebody may have put a link there: after
/// this, and twice as long each time, so many times (ms).
const WALKED_AGAIN_MS: u64 = 15 * 60 * 1000;
const MAX_DOUBLINGS: u32 = 5;

/// Where no link led on from, how often, and when last (ms).
#[derive(Clone, Copy, Default)]
struct Ended {
    times: u32,
    at: u64,
}

impl Ended {
    fn due(self) -> u64 {
        let doubled = self.times.saturating_sub(1).min(MAX_DOUBLINGS);
        self.at + (WALKED_AGAIN_MS << doubled)
    }
}

/// One channel's links.
#[derive(Default)]
pub(crate) struct Links {
    /// Links are asked for to walk along, or to look at.
    walks: bool,
    looks: bool,
    ended: BTreeMap<u64, Ended>,
    /// When to walk again from one of those.
    again_at: Option<u64>,
    /// The walk under way is such a one: from which of those.
    anew: Option<u64>,
    /// The steps of pin lists that lack their key.
    of_pins: BTreeSet<u64>,
    /// The steps whose link is to be looked at, and when (ms). Those one is put
    /// for stay until the server has it.
    due: BTreeMap<u64, u64>,
    /// The steps whose link the server is asked to take.
    putting: BTreeSet<u64>,
    /// The steps whose link isn't put there, whoever lacks it.
    withheld: BTreeSet<u64>,
    /// The steps this device was there for, from the first to the last of each
    /// run.
    taken: Vec<(u64, u64)>,
}

/// One channel's, as they are saved.
#[derive(Debug, Default)]
pub(crate) struct Saved {
    pub(crate) due: Vec<u64>,
    pub(crate) withheld: Vec<u64>,
    pub(crate) taken: Vec<u64>,
}

impl Saved {
    pub(crate) fn is_empty(&self) -> bool {
        self.due.is_empty() && self.withheld.is_empty() && self.taken.is_empty()
    }
}

impl Links {
    /// What belongs to one connection: another one walks anew, and looks again
    /// at what wasn't put for sure.
    pub(super) fn disconnected(&mut self) {
        *self = Self {
            due: std::mem::take(&mut self.due),
            withheld: std::mem::take(&mut self.withheld),
            taken: std::mem::take(&mut self.taken),
            ..Self::default()
        };
    }

    /// From each held step that has lacking ones before it, the first of
    /// those.
    fn holes(&self, missing: &MissingKeys, group: &Group, channel: Id) -> BTreeMap<u64, u64> {
        let mut lacking = missing.lacking(group, channel);
        lacking.extend(&self.of_pins);
        let mut holes = BTreeMap::new();
        for epoch in lacking {
            if let Some(from) = group.held_after(channel, epoch) {
                holes.entry(from).or_insert(epoch);
            }
        }
        holes
    }

    /// This device is there as the channel is at step `to`.
    pub(crate) fn take(&mut self, to: u64) {
        match self.taken.last_mut() {
            Some((from, last)) if (*from..=*last).contains(&to) => {}
            Some((_, last)) if last.checked_add(1) == Some(to) => *last = to,
            _ => self.taken.push((to, to)),
        }
    }

    /// Whether this device puts a link for step `to`, where one is lacking.
    fn mends(&self, to: u64) -> bool {
        let there = self
            .taken
            .iter()
            .any(|(from, last)| (*from..=*last).contains(&to));
        there && !self.withheld.contains(&to)
    }

    fn plan(&mut self, to: u64, at: u64) {
        self.due.entry(to).or_insert(at);
    }

    fn next_look(&self) -> Option<u64> {
        self.due.values().min().copied().filter(|_| !self.looks)
    }
}

/// What a look at a channel's links found.
struct LookedAt {
    /// The first step looked at.
    down_to: u64,
    /// Where the look goes on.
    next: Option<u64>,
}

/// Goes down from `through` while links are lacking, over `links`, which are
/// all there are of the steps from `lowest` on. The link a run of the channel
/// begins with says nothing of those before it, so a good one ends the look
/// only elsewhere. Adds those to put there to `put`, as many as go at once.
fn look(
    group: &Group,
    (space, channel): (u64, Id),
    (through, lowest): (u64, u64),
    links: &[pb::KeyLink],
    mends: impl Fn(u64) -> bool,
    put: &mut Vec<pb::KeyLink>,
) -> LookedAt {
    let begins = group.segment_start(channel);
    let mut at = through;
    loop {
        let standing = || links.iter().filter(|l| l.to_epoch == at).count();
        let next = match group.judge_links(space, channel, at, links) {
            _ if !mends(at) => None,
            LinkFound::Unknown => None,
            LinkFound::Good { from } => (begins == Some(at)).then_some(from),
            LinkFound::Lacking(link) => {
                let from = link.from_epoch;
                if standing() < PLACES {
                    put.push(link);
                }
                Some(from)
            }
        };
        let next = next.filter(|next| *next > 0);
        let ends = next.is_none_or(|next| next < lowest) || put.len() as u64 == LOOKED_AT_ONCE;
        if ends {
            return LookedAt { down_to: at, next };
        }
        at = next.expect("seen above");
    }
}

impl ChannelGroups {
    /// Those to be looked at are due at once: that was long ago.
    pub(super) fn restore_links(&mut self, due: &[u64], withheld: &[u64], taken: &[u64]) {
        self.links.due = due.iter().map(|&to| (to, 0)).collect();
        self.links.withheld = withheld.iter().copied().collect();
        let (runs, _) = taken.as_chunks();
        self.links.taken = runs.iter().map(|&[from, last]| (from, last)).collect();
    }
}

impl Groups {
    pub(crate) fn links_saved(&self, channel: Id) -> Saved {
        let Some(ch) = self.channels.get(&channel) else {
            return Saved::default();
        };
        let links = &ch.groups.links;
        Saved {
            due: links.due.keys().copied().collect(),
            withheld: links.withheld.iter().copied().collect(),
            taken: (links.taken.iter())
                .flat_map(|(from, last)| [*from, *last])
                .collect(),
        }
    }

    /// What to ask the server for, so that `channel`'s older messages open:
    /// those noted as missing, and its pin lists of the steps `pins`. Nothing
    /// where no link led on, and it is too soon to look again: then the keys
    /// are asked for of the members.
    #[must_use]
    pub(crate) fn walk_back(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        pins: BTreeSet<u64>,
    ) -> Option<(Pending, Request)> {
        if !around.seen.reads_history(channel) {
            return None;
        }
        let now = around.clock.now_ms;
        let slot = around.seen.slot_of(channel)?;
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref())?;
        let ch = &mut self.channels.entry(channel).or_default().groups;
        ch.links.of_pins.extend(pins);
        ch.links
            .of_pins
            .retain(|epoch| !group.holds_confirmed_key(channel, *epoch));
        let holes = ch.links.holes(&ch.missing, group, channel);
        let links = &mut ch.links;
        links.ended.retain(|from, _| holes.contains_key(from));
        let ended = &links.ended;
        ch.stays.nothing_leads_to(|epoch| {
            let from = group.held_after(channel, epoch);
            from.is_some_and(|from| ended.contains_key(&from))
        });
        let due = |from: &u64| ended.get(from).map_or(0, |ended| ended.due());
        links.again_at = ended.keys().map(due).filter(|at| *at > now).min();
        if links.walks {
            return None;
        }
        let mut next = holes.iter().rev().filter(|(from, _)| due(from) <= now);
        let (&from, &first) = next.next()?;
        // The key there may be a false one that a link led to, past the way that
        // is right: again from above it.
        links.anew = ended.contains_key(&from).then_some(from);
        let through = match links.anew {
            Some(from) => group.surely_held_from(channel, from).unwrap_or(from),
            None => from,
        };
        links.walks = true;
        let above = first.saturating_sub(WALKED_ON);
        let pending = Pending::LinksWalked {
            channel,
            through,
            above,
        };
        Some((pending, asks(channel, through, above)))
    }

    /// The server gave `came` of `channel`'s links that lead from steps after
    /// `above` up to `through`. Whether that brought keys.
    #[must_use = "messages may open"]
    pub(crate) fn walked(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        (through, above): (u64, u64),
        came: &pb::KeyLinks,
    ) -> bool {
        let slot = around.seen.slot_of(channel);
        let slot = slot.and_then(|slot| self.slots.get_mut(&slot));
        let ch = &mut self.channels.entry(channel).or_default().groups;
        ch.links.walks = false;
        let anew = ch.links.anew.take();
        let Some(group) = slot.and_then(|s| s.group.as_mut()) else {
            return false;
        };
        let lowest = lowest(came, above);
        let found = group.walk(around.session.space(), channel, &came.links, lowest);
        ch.missing.keys_found(&found);
        let holes = ch.links.holes(&ch.missing, group, channel);
        let ends = |from: &u64| {
            // The link of the last step given may lead past where they end.
            let goes_on = came.more && *from == lowest && *from < through;
            (lowest.min(through)..=through).contains(from) && !goes_on || anew == Some(*from)
        };
        for from in holes.into_keys().filter(ends) {
            let ended = ch.links.ended.entry(from).or_default();
            ended.times += 1;
            ended.at = around.clock.now_ms;
        }
        !found.is_empty()
    }

    /// The server gave none, and would give none to the same question now.
    pub(crate) fn not_walked(&mut self, channel: Id, through: u64, now: u64) {
        let links = &mut self.channels.entry(channel).or_default().groups.links;
        links.walks = false;
        let from = links.anew.take().unwrap_or(through);
        let ended = links.ended.entry(from).or_default();
        ended.times += 1;
        ended.at = now;
    }

    /// The slot's group took a step by a commit for which the server has
    /// `links`; `None`: by this device's own, which went with what links it could
    /// make. Under which log entry the group says itself, and not the server.
    pub(crate) fn check_links(
        &mut self,
        around: &Around<'_>,
        slot: Id,
        links: Option<&[pb::KeyLink]>,
    ) {
        let Some(group) = self.slots.get(&slot).and_then(|s| s.group.as_ref()) else {
            return;
        };
        let head = group.head().map_or(0, |h| h.sequence);
        let (space, now) = (around.session.space(), around.clock.now_ms);
        for channel in group.channels() {
            let Some(to) = group.channel_epoch(channel) else {
                continue;
            };
            let was_open = self.openings.was_open(channel, head);
            self.openings.past(channel, head);
            let of_channel = &mut self.channels.entry(channel).or_default().groups.links;
            of_channel.take(to);
            if was_open {
                of_channel.withheld.insert(to);
                continue;
            }
            if !around.seen.reads_history(channel) {
                continue;
            }
            let found = group.judge_links(space, channel, to, links.unwrap_or_default());
            let looks = match found {
                LinkFound::Unknown => false,
                _ if group.segment_start(channel) == Some(to) => true,
                found => links.is_some() && matches!(found, LinkFound::Lacking(_)),
            };
            if looks {
                of_channel.plan(to, now + random_below(MENDED_WITHIN_MS));
            }
        }
    }

    /// The slot's group carries `channels` from now on. Each one's first step
    /// there has no link yet to the last one in the group before, as whoever
    /// began this one didn't know then where it starts: they put it there now,
    /// and any other looks later whether it is there.
    pub(crate) fn link_first_steps(&mut self, around: &Around<'_>, slot: Id, channels: &[Id]) {
        let Some(s) = self.slots.get(&slot) else {
            return;
        };
        let (Some(group), now) = (&s.group, around.clock.now_ms) else {
            return;
        };
        let head = group.head().map_or(0, |h| h.sequence);
        for &channel in channels {
            let (Some(start), Some(to)) =
                (group.segment_start(channel), group.channel_epoch(channel))
            else {
                continue;
            };
            let links = &mut self.channels.entry(channel).or_default().groups.links;
            let found = group.judge_links(around.session.space(), channel, start, &[]);
            let was_open = self.openings.was_open(channel, head);
            self.openings.past(channel, head);
            links.take(to);
            if was_open {
                links.withheld.extend([start, to]);
            } else if !matches!(found, LinkFound::Unknown) && around.seen.reads_history(channel) {
                let wait = if s.begun_here {
                    0
                } else {
                    random_below(MENDED_WITHIN_MS)
                };
                links.plan(start, now + wait);
            }
        }
    }

    /// The links to ask for, as it is time to look whether they are good, of
    /// the channels that are `ready`.
    #[must_use]
    pub(crate) fn looks_at_links(
        &mut self,
        around: &Around<'_>,
        ready: impl Fn(Id) -> bool,
    ) -> Vec<(Pending, Request)> {
        let now = around.clock.now_ms;
        let mut asked = Vec::new();
        for (&channel, ch) in self.channels.iter_mut().filter(|(id, _)| ready(**id)) {
            let links = &mut ch.groups.links;
            let mut due = links.due.iter().rev().filter(|(_, at)| **at <= now);
            let Some((&through, _)) = due.next().filter(|_| !links.looks) else {
                continue;
            };
            if !around.seen.reads_history(channel) {
                links.due.clear();
                continue;
            }
            links.looks = true;
            let above = through.saturating_sub(LOOKED_AT_ONCE);
            let pending = Pending::LinksLookedAt { channel, through };
            let look = pb::GetKeyLinks {
                channel,
                through,
                above,
                look: true,
                ..Default::default()
            };
            asked.push((pending, Request::GetKeyLinks(look)));
        }
        asked
    }

    /// The server gave `came`, the links of `channel` up to `through`: those
    /// to put beside them.
    #[must_use]
    pub(crate) fn links_to_put(
        &mut self,
        around: &Around<'_>,
        channel: Id,
        through: u64,
        came: &pb::KeyLinks,
    ) -> Option<Request> {
        let slot = around.seen.slot_of(channel);
        let slot = slot.and_then(|slot| self.slots.get(&slot));
        let group = slot.and_then(|s| s.group.as_ref());
        let links = &mut self.channels.entry(channel).or_default().groups.links;
        links.looks = false;
        // One not in the group now looks again once it is.
        let Some(group) = group.filter(|g| g.channel_epoch(channel).is_some()) else {
            let again = around.clock.now_ms + MENDED_WITHIN_MS;
            links.due.insert(through, again);
            return None;
        };
        let (of, now) = ((around.session.space(), channel), around.clock.now_ms);
        let lowest = lowest(came, through.saturating_sub(LOOKED_AT_ONCE));
        let (mut from, mut put) = (Some(through), Vec::new());
        // And all others that are due of those given.
        while let Some(at) = from.filter(|_| (put.len() as u64) < LOOKED_AT_ONCE) {
            let mends = |to| links.mends(to);
            let found = look(group, of, (at, lowest), &came.links, mends, &mut put);
            links.due.retain(|to, _| !(found.down_to..=at).contains(to));
            if let Some(next) = found.next {
                links.due.insert(next, now);
            }
            let mut below = links.due.range(lowest..found.down_to).rev();
            from = below.find(|(_, due)| **due <= now).map(|(&to, _)| to);
        }
        if put.is_empty() {
            return None;
        }
        // Until it is known that the server has them.
        links.looks = true;
        links.putting = put.iter().map(|link| link.to_epoch).collect();
        links.due.extend(links.putting.iter().map(|&to| (to, now)));
        Some(Request::PutKeyLinks(pb::PutKeyLinks { links: put }))
    }

    /// The server took the links of `channel` it was given, or never will, and
    /// so they are `done`; or it didn't, and they are looked at again later.
    pub(crate) fn links_were_put(&mut self, channel: Id, done: bool, now: u64) {
        let links = &mut self.channels.entry(channel).or_default().groups.links;
        links.looks = false;
        for to in std::mem::take(&mut links.putting) {
            if done {
                links.due.remove(&to);
            } else {
                links.due.insert(to, now + MENDED_WITHIN_MS);
            }
        }
    }

    /// The server gave no links to look at: they are looked at later, or
    /// never where that is `for_good`.
    pub(crate) fn not_looked_at(&mut self, channel: Id, through: u64, for_good: bool, now: u64) {
        let links = &mut self.channels.entry(channel).or_default().groups.links;
        links.looks = false;
        if for_good {
            links.due.remove(&through);
        } else {
            links.due.insert(through, now + MENDED_WITHIN_MS);
        }
    }

    /// When to walk or look again, of the channels that are `ready`.
    pub(crate) fn links_wakeup(&self, ready: impl Fn(Id) -> bool) -> Option<u64> {
        let all = self.channels.iter().filter(|(id, _)| ready(**id));
        all.flat_map(|(_, ch)| [ch.groups.links.again_at, ch.groups.links.next_look()])
            .flatten()
            .min()
    }

    /// The channels that are `ready` where it is time to walk again.
    #[must_use]
    pub(crate) fn walks_due(&self, now: u64, ready: impl Fn(Id) -> bool) -> Vec<Id> {
        let due = |ch: &super::ChannelKeys| ch.groups.links.again_at.is_some_and(|at| at <= now);
        let all = self.channels.iter().filter(|(id, _)| ready(**id));
        all.filter(|(_, ch)| due(ch)).map(|(&id, _)| id).collect()
    }
}

fn asks(channel: Id, through: u64, above: u64) -> Request {
    Request::GetKeyLinks(pb::GetKeyLinks {
        channel,
        through,
        above,
        ..Default::default()
    })
}

/// From which step on `came` holds all that stand, of those asked for after
/// `above`. The server gives a step whole.
fn lowest(came: &pb::KeyLinks, above: u64) -> u64 {
    let given = came.links.iter().map(|l| l.to_epoch).min();
    given.filter(|_| came.more).unwrap_or(above + 1)
}
