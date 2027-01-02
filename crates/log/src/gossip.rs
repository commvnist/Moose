//! Head gossip and attestation clocks: how a client catches up with a log
//! head it learns from another member, and how long it trusts a community
//! without hearing from its owner or two moderators.
//!
//! Every sealed message carries its sender's newest server-accepted entry,
//! and every member's device signs an hourly attestation of its head. A server that
//! withholds an entry from some members is caught when one of them hears of
//! a later head: the client fetches the entries in between from the server,
//! asks the sender for whatever the server does not supply, accepts the
//! head only once the chain replays from its own log, and re-submits what
//! the server lacked. A made-up or conflicting entry stops no one: an entry
//! that does not replay is ignored, and one that conflicts with the
//! server's is the server's word against an author who signed two.

use std::collections::BTreeMap;

use moose_proto::v1::{Signed, SpaceKind};

use crate::community::{
    Attested, Community, EntryError, Hash, Id, MAX_ENTRY_BYTES, entry_hash, equivocation,
};
use crate::permissions::Permissions;
use moose_crypto::keys::PublicKey;

/// A head another member says it holds: from a message's gossiped entry
/// (whole) or from an attestation (sequence and hash only).
#[derive(Clone, Debug)]
pub struct Heard<'a> {
    pub sequence: u64,
    pub hash: Hash,
    /// The entry itself, when gossiped; none for an attestation.
    pub entry: Option<&'a Signed>,
}

impl<'a> Heard<'a> {
    /// The head a gossiped entry names. Refuses an entry that does not
    /// decode or whose signature does not verify; whether the device that
    /// signed it is its author's, replaying it tells.
    pub fn gossiped(entry: &'a Signed) -> Result<Self, EntryError> {
        let (opened, _) = crate::community::open_entry(entry)?;
        Ok(Self {
            sequence: opened.sequence,
            hash: entry_hash(entry),
            entry: Some(entry),
        })
    }

    pub fn attested(attested: &Attested) -> Self {
        Self {
            sequence: attested.head_sequence,
            hash: attested.head_hash,
            entry: None,
        }
    }
}

/// What a heard head asks of this client before [`catch_up`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    /// This client's log already holds that head.
    Nothing,
    /// The entries after `after`, up to and including `through`: first
    /// from the server, then whatever it lacks from the member heard.
    Entries { after: u64, through: u64 },
    /// The log holds another entry at that sequence. `equivocator` is the
    /// author, when the heard entry and the held one are both signed by it
    /// over the same predecessor; otherwise the heard head is not this
    /// community's and stops no one.
    Conflict { equivocator: Option<PublicKey> },
}

/// What hearing of a head needs. `log` is this client's whole log, entry
/// `i` at sequence `i`; `community` is its replay.
pub fn need(community: &Community, log: &[Signed], heard: &Heard) -> Need {
    if heard.sequence > community.head_sequence {
        return Need::Entries {
            after: community.head_sequence,
            through: heard.sequence,
        };
    }
    let held = usize::try_from(heard.sequence)
        .ok()
        .and_then(|i| log.get(i));
    match held {
        Some(held) if entry_hash(held) == heard.hash => Need::Nothing,
        held => Need::Conflict {
            equivocator: held.zip(heard.entry).and_then(|(a, b)| equivocation(a, b)),
        },
    }
}

/// How a catch-up ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The log now reaches the heard head.
    Reached,
    /// The server supplied, at the heard sequence, another entry whose
    /// chain replays; the log follows the server's.
    FollowedServer,
    /// Neither the server nor the member supplied a chain that replays to
    /// the heard head. The member's message is shown as "sent with an
    /// invalid community state"; nothing else changes.
    Unreached,
}

/// The result of [`catch_up`]: the advanced replay and what to do next.
#[derive(Debug)]
pub struct CatchUp {
    pub community: Community,
    /// The entries appended to the log, in order.
    pub appended: Vec<Signed>,
    /// Entries only the member supplied, to re-submit to the server (with
    /// this client's attestation of the new head). If the server refuses
    /// them while supplying nothing at their sequence, it is hiding
    /// changes, and the client stops sending in the community.
    pub resubmit: Vec<Signed>,
    /// The author of a heard entry that conflicts with the server's, when
    /// the two prove it signed both.
    pub equivocator: Option<PublicKey>,
    pub outcome: Outcome,
}

/// Advances `community` toward a heard head with the entries the server
/// supplied (`from_server`, in order from the head) and then those the
/// member supplied (`from_member`, any range). The server's chain is
/// followed as far as it replays; the member's entries fill in only where
/// the server's stop, and only if they reach the heard head.
pub fn catch_up(
    community: &Community,
    heard: &Heard,
    from_server: &[Signed],
    from_member: &[Signed],
) -> CatchUp {
    let mut state = community.clone();
    let mut appended = Vec::new();
    let mut at_heard = None;
    for entry in from_server {
        let Ok(applied) = state.apply(entry) else {
            break;
        };
        if applied.sequence == heard.sequence {
            at_heard = Some(entry);
        }
        appended.push(entry.clone());
    }
    if let Some(servers) = at_heard {
        let ours = entry_hash(servers) == heard.hash;
        return CatchUp {
            community: state,
            appended,
            resubmit: Vec::new(),
            equivocator: if ours {
                None
            } else {
                heard.entry.and_then(|h| equivocation(servers, h))
            },
            outcome: if ours {
                Outcome::Reached
            } else {
                Outcome::FollowedServer
            },
        };
    }
    // Fill in from the member, on a copy, so a chain that does not reach
    // the heard head leaves only the server's part applied.
    let mut chain = MemberChain::new(&state);
    chain.extend(heard, from_member);
    if chain.reaches(heard) {
        let MemberChain { filled, entries } = chain;
        appended.extend(entries.iter().cloned());
        return CatchUp {
            community: filled,
            appended,
            resubmit: entries,
            equivocator: None,
            outcome: Outcome::Reached,
        };
    }
    unreached(state, appended)
}

/// A chain a member supplies toward a heard head, replayed on a copy of
/// the replay as its parts arrive, so each part costs only its own
/// entries.
#[derive(Clone, Debug)]
pub struct MemberChain {
    /// The replay with the chain applied so far.
    filled: Community,
    /// The entries applied, in order: those to give back to the server.
    entries: Vec<Signed>,
}

impl MemberChain {
    /// An empty chain on top of `community`.
    pub fn new(community: &Community) -> Self {
        Self {
            filled: community.clone(),
            entries: Vec::new(),
        }
    }

    /// Applies each of `part`'s entries that comes next in the chain and
    /// is not past the heard head; an entry that does not decode, is out
    /// of place or is past the head is skipped, and the part stops at the
    /// first that does not replay, or that its author wasn't entitled to by
    /// the rules for entries passed on. A server takes such an entry where
    /// a member with the power vouches for it; a client vouches for what
    /// others name without asking its member, so it never does for these.
    pub fn extend<'e>(&mut self, heard: &Heard, part: impl IntoIterator<Item = &'e Signed>) {
        for entry in part {
            let Ok((opened, author)) = crate::community::open_entry(entry) else {
                continue;
            };
            if opened.sequence != self.filled.head_sequence + 1 || opened.sequence > heard.sequence
            {
                continue;
            }
            let refused = self.filled.check_relayed(entry, &author).is_err();
            if refused || self.filled.apply(entry).is_err() {
                break;
            }
            self.entries.push(entry.clone());
        }
    }

    /// Whether the chain reaches the heard head.
    pub fn reaches(&self, heard: &Heard) -> bool {
        self.filled.head_sequence == heard.sequence && self.filled.head_hash == heard.hash
    }

    /// The sequence the chain replays through.
    pub fn head_sequence(&self) -> u64 {
        self.filled.head_sequence
    }

    /// The entries applied, in order.
    pub fn entries(&self) -> &[Signed] {
        &self.entries
    }
}

/// The entry a message gossips: the newest in `log` that leaves a message its
/// room. One that brings an account's steps may be too long, and whoever
/// hears of the entry before it learns of it with the next, or by an
/// attestation.
pub fn to_gossip(log: &[Signed]) -> Option<&Signed> {
    log.iter().rev().find(|e| e.body.len() <= MAX_ENTRY_BYTES)
}

/// Whether the sender of a message that names the entry at `head` of `log`
/// lacks the one at `later`: with it they'd have named another, unless every
/// one since is too long for a message ([`to_gossip`]).
pub fn message_lacks(log: &[Signed], head: u64, later: u64) -> bool {
    let at = |sequence: u64| usize::try_from(sequence).unwrap_or(usize::MAX);
    let since = at(head.saturating_add(1))..at(later.saturating_add(1)).min(log.len());
    let since = log.get(since).unwrap_or_default();
    since.iter().any(|e| e.body.len() <= MAX_ENTRY_BYTES)
}

/// The most encoded bytes of entries one answer carries: with the largest
/// gossiped entry and the sealing around it, an answer always fits a sealed
/// message.
pub const MAX_ANSWER_BYTES: usize = 40 * 1024;

/// The entries of `log` after `after` through `through`, as many as fit
/// [`MAX_ANSWER_BYTES`], to answer a member's request; a receiver that needs more asks
/// again from where this ends. One that fits no message ends it: that one is
/// the server's to give.
pub fn answer(log: &[Signed], after: u64, through: u64) -> Vec<Signed> {
    let start = usize::try_from(after.saturating_add(1)).unwrap_or(usize::MAX);
    let end = usize::try_from(through.saturating_add(1))
        .unwrap_or(usize::MAX)
        .min(log.len());
    let mut out = Vec::new();
    let mut size = 0;
    for entry in log.get(start..end).unwrap_or_default() {
        size += prost_len(entry);
        if size > MAX_ANSWER_BYTES {
            break;
        }
        out.push(entry.clone());
    }
    out
}

/// An entry's exact cost inside an `EntriesDelivery`.
fn prost_len(entry: &Signed) -> usize {
    use moose_proto::Message as _;
    moose_proto::v1::EntriesDelivery {
        entries: vec![entry.clone()],
    }
    .encoded_len()
}

fn unreached(community: Community, appended: Vec<Signed>) -> CatchUp {
    CatchUp {
        community,
        appended,
        resubmit: Vec::new(),
        equivocator: None,
        outcome: Outcome::Unreached,
    }
}

// -- Attestation clocks ---------------------------------------------------------

/// After this long without the attestations [`moderator_last_seen`] counts,
/// the client warns.
pub const WARN_AFTER_SECONDS: u64 = 24 * 60 * 60;
/// After this long, sending in channels @everyone cannot view asks first.
pub const PAUSE_AFTER_SECONDS: u64 = 7 * 24 * 60 * 60;

/// How far ahead (seconds) of whoever judges it an attestation may be
/// dated: past this it counts for nothing, or it would keep its signer
/// recently seen until its time.
pub const ATTESTED_AHEAD_SECONDS: u64 = 300;

/// The permissions whose holders' attestations keep a community trusted:
/// those who can remove a reader.
pub const MODERATION: Permissions = Permissions::KICK_MEMBERS
    .union(Permissions::BAN_MEMBERS)
    .union(Permissions::MANAGE_ROLES);

/// How far to trust a community's log, from its moderators' attestations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Fine,
    /// The server hasn't shown recent activity from the owner or two other
    /// moderators.
    Warn,
    /// Nor for a week: sending in channels @everyone cannot view waits for
    /// the person's word, or for the owner or two moderators.
    Paused,
}

/// The newest time by which the owner, or two other current moderators, had
/// attested a head this client's log holds. One moderator's word isn't
/// enough: the change a server hides may be that one's own removal. `me`,
/// this client's member, counts only as the owner: their own word says
/// nothing of what the server hides from them.
///
/// `attestations` pairs each signer with its verified attestation; one by a
/// device the signer doesn't have here, or has no more, one whose head is not
/// in `log` (not yet caught up, or made up) or one dated
/// further ahead of `now` than [`ATTESTED_AHEAD_SECONDS`] counts for
/// nothing. An owner who took the community over attested the head they
/// took it on by that entry: the owner before counts as one no more, and
/// nothing else of the new one need have come yet.
pub fn moderator_last_seen(
    community: &Community,
    log: &[Signed],
    attestations: &[(PublicKey, Attested)],
    me: &PublicKey,
    now: u64,
) -> Option<u64> {
    let mut newest: BTreeMap<PublicKey, u64> = BTreeMap::new();
    let counted = attestations
        .iter()
        .filter(|(_, a)| !dated_ahead(a, now))
        .filter(|(signer, _)| community.base_permissions(signer).intersects(MODERATION))
        .filter(|(signer, a)| community.lists_device(signer, &a.device))
        .filter(|(_, a)| {
            usize::try_from(a.head_sequence)
                .ok()
                .and_then(|i| log.get(i))
                .is_some_and(|e| entry_hash(e) == a.head_hash)
        });
    for (signer, a) in counted {
        let at = newest.entry(*signer).or_default();
        *at = a.created_at.max(*at);
    }
    let owners = newest
        .extract_if(.., |signer, _| community.acts_as_owner(signer))
        .map(|(_, at)| at)
        .next()
        .max(
            community
                .taken_over_at
                .filter(|&at| community.acts_as_owner(&community.owner) && !ahead(at, now)),
        );
    newest.remove(me);
    let mut others: Vec<u64> = newest.into_values().collect();
    others.sort_unstable();
    owners.max(others.into_iter().nth_back(1))
}

/// Whether an attestation is dated further ahead of `now` than any counts.
pub fn dated_ahead(attested: &Attested, now: u64) -> bool {
    ahead(attested.created_at, now)
}

fn ahead(at: u64, now: u64) -> bool {
    at > now.saturating_add(ATTESTED_AHEAD_SECONDS)
}

/// The trust to show at `now` in a log of `kind`, given the last moderator
/// attestation and when this client joined (a new member is not warned
/// before it could have heard one). A direct conversation, where a kick
/// leaves no one to hide it from, only warns, after a week.
pub fn trust(kind: SpaceKind, now: u64, last_seen: Option<u64>, joined_at: u64) -> Trust {
    let since = last_seen.unwrap_or(joined_at).max(joined_at);
    let age = now.saturating_sub(since);
    match kind {
        SpaceKind::Direct if age > PAUSE_AFTER_SECONDS => Trust::Warn,
        SpaceKind::Direct => Trust::Fine,
        _ if age > PAUSE_AFTER_SECONDS => Trust::Paused,
        _ if age > WARN_AFTER_SECONDS => Trust::Warn,
        _ => Trust::Fine,
    }
}

/// Whether sending in `channel` pauses at this trust.
pub fn sending_paused(community: &Community, channel: Id, trust: Trust) -> bool {
    trust == Trust::Paused && may_pause(community, channel)
}

/// Whether sending in `channel` ever pauses: only where a hidden kick would
/// leak something, in community channels @everyone cannot view and in group
/// conversations, whose channels are closed to everyone not invited.
pub fn may_pause(community: &Community, channel: Id) -> bool {
    community.kind == SpaceKind::Group || !community.everyone_may_view(channel)
}

/// Whether anyone reads `channel` whose removal a server could be hiding
/// from `me`: somebody besides them and whoever acts as the owner.
pub fn others_read(community: &Community, channel: Id, me: &PublicKey, now: u64) -> bool {
    community.members.keys().any(|who| {
        who != me
            && !community.acts_as_owner(who)
            && community
                .channel_permissions(who, channel, now)
                .contains(Permissions::VIEW_CHANNEL)
    })
}

/// How many members besides `me` and the owner could remove a member: two of
/// them seen lately stand in for the owner.
pub fn other_moderators(community: &Community, me: &PublicKey) -> usize {
    let counts = |who: &&PublicKey| {
        *who != me
            && !community.acts_as_owner(who)
            && community.base_permissions(who).intersects(MODERATION)
    };
    community.members.keys().filter(counts).count()
}

#[cfg(test)]
mod tests;
