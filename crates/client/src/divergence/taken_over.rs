//! What a failover leaves behind on this device.
//!
//! The server that takes a conversation over goes on from the copy it held,
//! which may lack the newest messages and changes to the encryption. So a
//! device that follows forgets what it held by number, reads again, and finds
//! what became of the messages it still names: those it sent, and what waiting
//! edits, replies and deletions are of.
//!
//! A number, a server's name and a space can each be given twice, so none of
//! them says which message is meant. In this order, these do:
//! - its ref or hash, where the message at that number opens here;
//! - whether that message was there before the failover ([`Left::before`]);
//! - that the hub has none by that number;
//! - for what wasn't looked up, that it lies below one shown to have been
//!   copied: copies go by number, across channels.
//!
//! The stay a number was given in is named by the log entry that began it
//! ([`Stay`]). What a hub says of how far its copy went decides only what is
//! said to the app and sent again where nothing can be read. What can't be
//! told is never guessed: it is given back to the person.
//!
//! The numbers in question are looked up by the fifty around each, as any
//! member might, never alone: that would tell the server whose they are.
//!
//! All that is still to be settled is one record ([`Unsettled`]), saved with
//! the engine's state, for every failover since the last one settled. It ends
//! only by what the log, the messages or the app say.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::community::{
    ChannelKind, Community, Given, Id, JoinPolicy, MESSAGE_TIMER, Verification, entry_hash,
};
use moose_core::keys::{PublicKey, random_bytes};
use moose_core::names::{OTHER_PLACEHOLDER, PLACEHOLDER};
use moose_core::permissions::Permissions;
use moose_e2ee::encryption::{Opened, message_ref};
use moose_proto::Message as _;
use moose_proto::v1::{
    self as pb, DeletedByAuthor, FailoverEnd, GoneMessage as Gone, SentAgain, SentBefore, Signed,
    Stay, client_frame::Request, community_entry::Change,
};

use super::Divergence;
use super::host::{DivergenceHost, DivergenceView};
use crate::messages::own_changes::says_the_same;
use crate::{
    BACK_PAGE, Event, Keep, MAX_PINS, Outgoing, Pending, Queued, SentText, Signing, ThreadRef,
    decode_entry, requests::unanswered::Asked, rich,
};

/// What this device sent longer ago is given back to the person rather than
/// sent again by itself.
const SENDS_AGAIN_SECONDS: u64 = 7 * 86_400;
/// The numbers looked up at once, and how often per channel: enough for all of
/// this device's texts.
const BLOCK: u64 = MAX_PINS as u64;
const BLOCKS: usize = crate::SENT_KEPT + 50;
/// How many pages back a message from before the failover is looked for.
const PAGES: u32 = 20;
/// How long channels that this device can't read yet are waited for.
const NOT_READY_MS: u64 = 30_000;
/// The most kept of what was deleted, of deletions heard, of texts' numbers,
/// and of texts sent again.
const GONE_KEPT: usize = 1_000;
const DELETIONS_KEPT: usize = 200;
const NUMBERS_KEPT: usize = 2_000;
const AGAIN_KEPT: usize = 200;
const TOLD_KEPT: usize = 1_000;
/// The most lost changes told of one by one at once.
const TOLD_AT_ONCE: usize = 10;
/// The most ways in shown as left open.
const LEFT_OPEN_KEPT: usize = 100;
/// For how long after a failover what others say was lost to it is told.
const CARRIED_TOLD_SECONDS: u64 = 30 * 86_400;
const ENDS_KEPT: usize = 64;
/// The stay of a text that 0.17.2 noted, until [`Engine::restore_unsettled`].
pub(crate) const UNNAMED: u64 = u64::MAX;
/// No message's number is above this.
const ALL: u64 = (1 << 53) - 1;

const LOST: &str =
    "The server this was sent to failed, and the one that took over doesn't have it.";
const UNSURE: &str = "The server this was sent to failed, and it can't be told here whether the one that took over has it.";
const EDIT_LOST: &str = "The server failed, and the one that took over doesn't have it. Save it again if the message should say this.";
const EDIT_OLDER: &str = "The server failed, and the message was changed since. Look at what it says now before you save this again.";
const REACTIONS_LOST: &str = "Reactions and votes of yours from just before the server failed may be lost. Look whether they are as you want them.";
const QUOTE_LOST: &str = "The server that took over doesn't have the message you replied to, or it can't be told here. Your reply goes without it.";
const PINS_LOST: &str =
    "The server failed before your change to the pinned messages reached it. Make it again.";
const FILES_LOST: &str = "The server that took over doesn't have the files of a message you sent just before the other one failed. The message was sent again without them. Send the files again.";
pub(crate) const TIME_LEFT: &str =
    "This message was to disappear, and what is left of its time is too short to send it again.";
const REMOVAL_OVER: &str = "Something a moderator had taken away just before the server failed, a member or a way in, was decided otherwise since. It isn't taken away again. Look whether that is right.";
const REMOVAL_LOST: &str = "Somebody had been removed or timed out, or an invite ended, just before the server failed, and the one that took over doesn't know it. Ask a moderator to do it again.";
const RIGHTS_LOST: &str = "Changes to roles, permissions, devices, channels or settings made just before the server failed may be lost. Look them over.";
pub(crate) const MAY_BE_DELETED: &str = "The conversation went to another server, and a moderator may have deleted this at the one before. Send it again if it should be here.";
const CHANNEL_WAS_DELETED: &str = "The server this was sent to failed. This channel had been deleted there just before, and is there again. Send it again if it should be here.";
const MORE_LOST: &str = "More changes like these were lost as the server failed. Look over members, roles, channels, invites and settings.";
const DELETION_LOST: &str = "The server that took over still has a message that a moderator had deleted just before the other one failed. It is hidden here. Ask a moderator to delete it again.";
const DELETION_UNSURE: &str = "A moderator had deleted a message just before the server failed, and it can't be told here whether the one that took over still has it. If it shows, delete it again.";
const OWN_DELETION_UNSURE: &str = "You had deleted a message just before the server failed, and it can't be told here whether the one that took over still has it. If it shows on another device, delete it there again.";
const DELETION_TOO_LATE: &str = "The server that took over doesn't have a message you had deleted just before the other one failed. Should its sender's app send it again, delete it again.";

/// See the module.
#[derive(Default)]
pub(crate) struct Unsettled {
    /// The hubs that failovers left since, oldest first.
    left: Vec<LeftHub>,
    channels: BTreeMap<Id, Settling>,
    /// Messages deleted before that the hub may still have.
    gone: Vec<Gone>,
    /// Moderators' deletions, until it is known whether the message is there.
    to_delete: Vec<Gone>,
    /// How far the copies of failovers settled went, by log sequence, as
    /// messages showed.
    ends: BTreeMap<u64, u64>,
    /// This device's texts sent again.
    again: VecDeque<SentAgain>,
    /// How far the hub says its copy went at least, by the log sequence of
    /// each failover.
    said: BTreeMap<u64, u64>,
    /// From where on it says that the numbers are its own, by the same.
    own_from: BTreeMap<u64, u64>,
    /// Until when channels that can't be read yet are waited for, and that
    /// they were.
    wait_until: Option<u64>,
    waited: bool,
    /// Texts that others may have meant to be gone, and what is said as they
    /// are given back; found anew each time.
    doubted: BTreeMap<[u8; 16], &'static str>,
    /// Lost changes the person was told of, by the start of the hash.
    told: VecDeque<Vec<u8>>,
    /// The entries behind [`Engine::left_open`].
    left_open: Vec<Signed>,
    /// The deletions behind [`Engine::still_there`].
    still_there: Vec<Gone>,
    /// Others' lost changes that this member had no right to make: looked at
    /// again once they may have it.
    for_rights: Vec<Signed>,
}

/// What another member had taken away just before the server failed, and stands
/// at the one that took over: a way in, or what they had no right to take away
/// here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOpen {
    /// For [`Engine::let_be`].
    pub id: Vec<u8>,
    pub way: WayIn,
    /// Who had closed it, by the key they have here, and their name.
    pub by: PublicKey,
    pub by_name: String,
    /// For [`WayIn::Taken`]: what [`Engine::take_again`] takes.
    pub takes: Option<Takes>,
    /// For [`WayIn::Given`]: what it gives back. Whom nothing but their being
    /// away keeps out comes back by an invite alone: that it doesn't do.
    pub gives: Option<Takes>,
    /// It doesn't count as that member was let in again here since; else as
    /// `by` may not do it here any more.
    pub let_in_again: bool,
    /// The same in words.
    pub text: String,
}

/// What is taken of whom or what, each with its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Takes {
    pub what: Taking,
    /// By the key they have here.
    pub member: Option<(PublicKey, String)>,
    /// The roles taken from them, or the one that this is about.
    pub roles: Vec<(Id, String)>,
    /// The channel or, where it says so, category.
    pub place: Option<(Id, String, bool)>,
    /// Those lost, of what may be done there or by the role.
    pub permissions: Permissions,
    /// When a time-out ends.
    pub until: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Taking {
    /// Somebody's being here.
    #[default]
    Member,
    /// The same, for good.
    Ban,
    Timeout,
    /// Roles of a member.
    Roles,
    /// A whole role.
    Role,
    /// Permissions of a role.
    Permissions,
    /// Those of a role or member in one place.
    Overwrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WayIn {
    /// The hash of the invite's code.
    Invite([u8; 32]),
    /// Anybody may join.
    Joining,
    /// Somebody's being here, or a right: whoever took it away may not do that
    /// here any more.
    Taken,
    /// The other way: somebody is out, or without a role, that they had been
    /// given back before an earlier takeover.
    Given,
}

/// What is said of a failover, and what instead where the server went back to
/// an older state: tried in this order.
const IN_WORDS_OF_A_RESTORE: [(&str, &str); 11] = [
    (
        "failed, and the one that took over doesn't",
        "was put back to an older state, which doesn't",
    ),
    ("It is the one that took over", "This is on it"),
    ("the server that took over", "the server"),
    ("The server that took over", "The server"),
    ("the one that took over", "it"),
    ("The one that took over", "It"),
    ("the other one failed", "it was put back to an older state"),
    (
        "the old server failed",
        "the server was put back to an older state",
    ),
    (
        "the server failed",
        "the server was put back to an older state",
    ),
    (
        "The server failed",
        "The server was put back to an older state",
    ),
    (
        "The server this was sent to failed",
        "The server this was sent to was put back to an older state",
    ),
];

/// A message that another moderator deleted just before the server failed,
/// and that the one that took over still has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StillThere {
    /// For [`Engine::let_be`].
    pub id: Vec<u8>,
    pub channel: Id,
    /// Its number at this server, where that is known.
    pub message: Option<u64>,
    /// Its [`crate::Message::reference`], where that is known.
    pub reference: Option<[u8; 16]>,
    /// Who had deleted it.
    pub by: Option<PublicKey>,
}

pub(crate) struct LeftHub {
    stay: Stay,
    way: Left,
    /// The newest message shown to have been copied from there.
    copied: u64,
    /// The stay is on a side of the log that lost: how far that side had
    /// copied, where known.
    void: Option<Option<u64>>,
    /// What the hubs since say of how far their copies went.
    said: Option<u64>,
    /// What was queued as it was left, by send id: that names messages by
    /// its numbers, and what was queued since doesn't.
    waiting: BTreeSet<[u8; 16]>,
}

/// How a conversation left a hub: the failover's sequence, and when it was
/// signed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Left {
    from: u64,
    signed_at: u64,
}

/// A move the log holds.
pub(crate) struct Move {
    to: Stay,
    pub(crate) failover: bool,
    pub(crate) signed_at: u64,
}

pub(crate) enum Settling {
    Unread(Box<Reading>),
    /// The app was told how far, and hasn't said yet that it kept what
    /// follows.
    Told(u64),
}

/// What the hub that counts now has in a channel, as far as it was looked at.
#[derive(Default)]
pub(crate) struct Reading {
    /// The newest number known here as the hub before was left.
    newest: u64,
    /// The channel's newest page was read on this connection, and was all.
    begun: bool,
    whole: bool,
    /// The server gives no history here.
    refused: bool,
    asking: bool,
    rows: BTreeMap<u64, Row>,
    /// The first number of each block looked up.
    blocks: BTreeSet<u64>,
    backs: BTreeMap<Ask, Back>,
}

pub(crate) struct Row {
    /// Its ref and hash; None where it can't be opened.
    opened: Option<([u8; 16], [u8; 32])>,
    /// For each way a hub in question was left: whether it was there before.
    /// None where that can't be told.
    before: Vec<(Left, Option<bool>)>,
    deletion: bool,
    /// This member's edit or reaction, and the number it names.
    change: Option<(Named, u64)>,
    /// What this member's message says.
    says: Option<pb::Content>,
}

/// What is looked at next in a channel.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Ask {
    /// The numbers from this one on.
    Block(u64),
    /// Back to a message that was copied.
    Copied,
    /// What was sent since the failover in this thread (0: the channel).
    Since(u64),
}

#[derive(Default)]
pub(crate) struct Back {
    before: u64,
    pages: u32,
    over: bool,
    /// It went no further, though there is more.
    cut: bool,
}

/// How a message is named besides its number.
#[derive(Clone, Copy)]
pub(crate) enum Name {
    Ref([u8; 16]),
    Hash([u8; 32]),
}

/// The message an edit or reaction is of, by its ref, and the emoji.
pub(crate) type Named = ([u8; 16], String);

/// What a number given by a hub before names at the one that counts now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Place {
    /// The same message, or one deleted since.
    Stands,
    /// Another one, or none.
    Lost,
    /// That can't be told.
    Unknown,
}

/// Whether what names other messages goes to the hub that counts now.
pub(crate) enum Goes {
    Yes,
    /// There is nothing left for it to do; for a change, the hub has as much
    /// under this number, which the next one may lack again.
    Over(Option<u64>),
    /// The person is told why not.
    No(&'static str),
}

/// What the person is told of once for a channel, whatever it was of.
#[derive(Default)]
pub(crate) struct Told {
    /// A reply goes without the message it answers.
    quote: bool,
    /// A reaction doesn't go again.
    reactions: bool,
}

/// A text of this device that the hub lacks, or may lack.
pub(crate) struct Dropped {
    text: SentText,
    /// The hub it was sent to, in [`Unsettled::left`].
    hub: usize,
    /// It may have been copied, and deleted since.
    doubtful: bool,
    /// The hub has it, where nobody sees it: it goes as a new one.
    anew: bool,
}

/// A number that a moderator deleted a message by.
pub(crate) struct Deleted {
    id: u64,
    stay: Stay,
    /// The log sequence it was before.
    after: u64,
    /// The log that counts holds it.
    logged: bool,
    /// This device's own log held it: another's word only puts in doubt.
    held: bool,
}

impl Left {
    /// Whether a message stored at `server_time`, whose sender's newest log
    /// entry was `gossip`, was there before.
    fn before(&self, server_time: u64, gossip: &Signed, log: &[Signed]) -> bool {
        // A copy ends before anybody can fail over to it, whatever a sender
        // says: else one member could have others' lost texts pass for deleted.
        if server_time > self.signed_at {
            return false;
        }
        let head = decode_entry(gossip).map_or(0, |e| e.sequence);
        // From there on another one, if it is a change the copy lacked.
        let ours = usize::try_from(head).ok().and_then(|at| log.get(at));
        head < self.from || ours.is_some_and(|ours| entry_hash(ours) != entry_hash(gossip))
    }
}

impl LeftHub {
    /// Up to which number all it gave names the same now, or something
    /// deleted since.
    fn through(&self) -> u64 {
        match self.void {
            Some(copied) => copied.unwrap_or(0).min(self.copied),
            None => self.copied,
        }
    }
}

impl Reading {
    fn looked_up(&self, id: u64) -> bool {
        self.blocks.contains(&(id - id % BLOCK))
    }

    /// Whether a deletion above `id` can't be opened: it may be of that.
    fn hides(&self, id: u64) -> bool {
        let above = self.rows.range(id.saturating_add(1)..);
        { above }.any(|(_, row)| row.opened.is_none() && row.deletion)
    }

    /// The newest message here shown to have been there before `way`.
    fn last_before(&self, way: Left) -> Option<u64> {
        let mut rows = self.rows.iter().rev();
        rows.find(|(_, row)| row.before(way) == Some(true))
            .map(|(id, _)| *id)
    }

    /// The number of the message with ref `of`, among those looked at.
    fn number_of(&self, of: [u8; 16]) -> Option<u64> {
        let mut rows = self.rows.iter();
        rows.find(|(_, row)| row.is(Name::Ref(of)) == Some(true))
            .map(|(id, _)| *id)
    }

    /// This member's latest change there of what `text` changes, or, where
    /// `text` is an edit, the message itself.
    fn latest(&self, text: &Queued) -> Option<(u64, &Row)> {
        let (named, target) = (names(&text.content)?, target(&text.content)?);
        let mut rows = self.rows.iter().rev();
        let latest = rows.find(|(_, row)| match &row.change {
            // One that names a number its message lost is of nothing here.
            Some((what, number)) => *what == named && *number == target,
            None => named.1.is_empty() && row.is(Name::Ref(named.0)) == Some(true),
        });
        latest.map(|(id, row)| (*id, row))
    }
}

impl Reading {
    /// This member's latest edit there of the text `t`, newer than the one
    /// whose words it says.
    fn latest_edit(&self, t: &SentText) -> Option<(u64, &pb::Edit)> {
        let text = self.rows.get(&t.id)?;
        let (of, _) = text.opened?;
        let newer = self.rows.range(t.text.edited_in.max(t.id) + 1..).rev();
        let mut newer = newer.filter_map(|(id, row)| match row.says.as_ref()?.kind.as_ref()? {
            pb::content::Kind::Edit(e) => {
                let (named, target) = row.change.as_ref()?;
                ((&named.0, *target) == (&of, t.id)).then_some((*id, e))
            }
            _ => None,
        });
        newer.next()
    }

    /// Has `t` say what it does there before any edit, once all between it
    /// and the edit it says was looked at: an edit there is among the rows.
    fn begins_again(&self, t: &mut SentText) -> bool {
        let back = self.backs.get(&Ask::Copied);
        let read = self.whole || back.is_some_and(|b| b.over && b.before <= t.id);
        let mut blocks = t.id / BLOCK..=t.text.edited_in / BLOCK;
        let all =
            t.text.thread.is_none() && read || blocks.all(|n| self.blocks.contains(&(n * BLOCK)));
        let says = self.rows.get(&t.id).and_then(|row| row.says.as_ref());
        says.filter(|_| all)
            .is_some_and(|says| t.begins_again(says))
    }
}

impl Row {
    fn is(&self, name: Name) -> Option<bool> {
        let (reference, hash) = self.opened.as_ref()?;
        Some(match name {
            Name::Ref(of) => *reference == of,
            Name::Hash(of) => *hash == of,
        })
    }

    fn before(&self, way: Left) -> Option<bool> {
        let of = self.before.iter().find(|(w, _)| *w == way);
        of.and_then(|(_, before)| *before)
    }
}

impl Unsettled {
    /// The newest message shown to be the same at every hub before and this
    /// one; None where nothing shows any.
    fn shown_through(&self) -> Option<u64> {
        let all = self.left.iter().map(LeftHub::through);
        all.min().filter(|&copied| copied != 0)
    }

    /// As [`Unsettled::shown_through`], as the hub says.
    fn said_through(&self) -> Option<u64> {
        let all: Option<Vec<u64>> = self.left.iter().map(|l| l.said).collect();
        all?.into_iter().min()
    }

    /// What the number `id`, given in `channel` in the stay `at` to the
    /// message named so, names now.
    fn place(&self, channel: Id, at: usize, id: u64, name: Option<Name>) -> Place {
        let left = &self.left[at];
        let same = |same| if same { Place::Stands } else { Place::Lost };
        let reading = match self.channels.get(&channel) {
            Some(Settling::Unread(reading)) => Some(reading),
            _ => None,
        };
        if let Some(row) = reading.and_then(|r| r.rows.get(&id)) {
            if let Some(is) = name.and_then(|name| row.is(name)) {
                return same(is);
            }
            match row.before(left.way) {
                Some(false) => return Place::Lost,
                // From before a split both sides may have given the number.
                Some(true) if left.void.is_none() => return Place::Stands,
                _ => {}
            }
        } else if reading.is_some_and(|r| r.looked_up(id)) {
            return Place::Lost;
        }
        if id <= left.through() {
            Place::Stands
        } else {
            Place::Unknown
        }
    }

    /// The newest message of `reading` that was there before all failovers.
    fn last_before(&self, reading: &Reading) -> Option<u64> {
        let first = self.left.iter().map(|l| l.way);
        reading.last_before(first.min_by_key(|way| way.from)?)
    }

    /// How far the copy of the failover at `from` went, as messages showed:
    /// one from before an earlier failover passed this one, too.
    fn end(&self, from: u64) -> Option<u64> {
        let left = self.left.iter();
        let left = left.filter(|l| l.void.is_none() && l.way.from <= from);
        let all = left.map(|l| l.copied).chain(self.ends.get(&from).copied());
        all.max().filter(|&copied| copied != 0)
    }

    /// Whether what `id` named at log sequence `since` it names still, for
    /// all that is shown, after those of `failovers` that came later.
    fn stands_since(&self, failovers: &[u64], since: u64, id: u64) -> bool {
        let mut later = failovers.iter().filter(|&&from| from > since);
        later.all(|&from| self.end(from).is_some_and(|copied| id <= copied))
    }

    fn at(&self, stay: &Stay) -> Option<usize> {
        self.left.iter().position(|l| l.stay == *stay)
    }

    /// Texts queued as the hub of each was left: which hub.
    fn waiting_of(&self) -> BTreeMap<[u8; 16], usize> {
        let left = self.left.iter().enumerate();
        left.flat_map(|(at, l)| l.waiting.iter().map(move |id| (*id, at)))
            .collect()
    }

    fn unread(&mut self, channel: Id) -> Option<&mut Reading> {
        match self.channels.get_mut(&channel) {
            Some(Settling::Unread(reading)) => Some(reading),
            _ => None,
        }
    }

    /// Whether what waits in `channel` waits until it is known what the hub
    /// that took over holds.
    pub(crate) fn holds(&self, channel: Id) -> bool {
        matches!(self.channels.get(&channel), Some(Settling::Unread(_)))
    }

    /// Takes in that the hub has message `m`, opened as `o` or not.
    pub(crate) fn read(
        &mut self,
        m: &pb::StoredMessage,
        o: Option<&Opened>,
        me: &PublicKey,
        log: &[Signed],
    ) {
        let Some(Settling::Unread(reading)) = self.channels.get_mut(&m.channel) else {
            return;
        };
        let mut before = Vec::new();
        for left in &mut self.left {
            let way = left.way;
            let gossip = o.and_then(|o| o.gossip.as_ref());
            let own = self.own_from.range(way.from..).map(|(_, first)| *first);
            let own = own.min();
            let was = match gossip {
                _ if m.server_time > way.signed_at => Some(false),
                Some(gossip) => Some(way.before(m.server_time, gossip, log)),
                None if m.control => Some(false),
                None => None,
            };
            // Whoever wrote it needn't have heard of the failover.
            let was = was.map(|was| was && own.is_none_or(|first| m.id < first));
            if was == Some(true) {
                left.copied = left.copied.max(m.id);
            }
            before.push((way, was));
        }
        let mine = o.filter(|o| o.identity == *me);
        let change = mine.and_then(|o| Some((names(&o.content)?, target(&o.content)?)));
        let row = Row {
            says: mine.map(|o| o.content.clone()),
            opened: o.map(|o| (message_ref(&o.identity, &o.nonce), o.id)),
            before,
            deletion: m.deletion,
            change,
        };
        reading.rows.insert(m.id, row);
    }

    /// Keys came for `channel`: what didn't open is looked up again.
    pub(crate) fn keys_came(&mut self, channel: Id) {
        let Some(reading) = self.unread(channel) else {
            return;
        };
        let closed = reading.rows.iter().filter(|(_, row)| row.opened.is_none());
        let closed: Vec<u64> = closed.map(|(id, _)| *id).collect();
        for id in closed {
            reading.rows.remove(&id);
            reading.blocks.remove(&(id - id % BLOCK));
        }
        reading.backs.clear();
    }

    /// The app kept what follows from how far the copy went in `channel`.
    fn kept(&mut self, channel: Id) -> bool {
        let told = matches!(self.channels.get(&channel), Some(Settling::Told(_)));
        if told {
            self.channels.remove(&channel);
        }
        told
    }

    /// Goes on with what is still to be looked up on the next connection.
    pub(crate) fn disconnected(&mut self) {
        (self.wait_until, self.waited) = (None, false);
        for settling in self.channels.values_mut() {
            if let Settling::Unread(reading) = settling {
                (reading.begun, reading.refused, reading.asking) = (false, false, false);
            }
        }
    }

    pub(crate) fn wakeup(&self) -> Option<u64> {
        self.wait_until
    }

    fn saved(&self, lost: [&[Signed]; 3]) -> Option<pb::Unsettled> {
        let [lost, before, carried] = lost.map(<[Signed]>::to_vec);
        let left = self.left.iter().map(|l| pb::HubLeft {
            stay: Some(l.stay.clone()),
            from: l.way.from,
            signed_at: l.way.signed_at,
            copied: l.copied,
            waiting: l.waiting.iter().map(|id| id.to_vec()).collect(),
            void: l.void.is_some(),
            void_copied: l.void.flatten(),
        });
        let channels = self.channels.iter().map(|(&channel, s)| match s {
            Settling::Told(copied) => pb::SettlingChannel {
                channel,
                told: true,
                copied: *copied,
                newest: 0,
            },
            Settling::Unread(reading) => pb::SettlingChannel {
                channel,
                newest: reading.newest,
                ..Default::default()
            },
        });
        let saved = pb::Unsettled {
            left: left.collect(),
            channels: channels.collect(),
            lost,
            lost_before: before,
            lost_carried: carried,
            gone: self.gone.clone(),
            to_delete: self.to_delete.clone(),
            ended: {
                let ends = self.ends.iter();
                ends.map(|(&from, &copied)| FailoverEnd { from, copied })
                    .collect()
            },
            sent_again: self.again.iter().cloned().collect(),
            told: self.told.iter().cloned().collect(),
            left_open: self.left_open.clone(),
            still_there: self.still_there.clone(),
            for_rights: self.for_rights.clone(),
        };
        (saved != pb::Unsettled::default()).then_some(saved)
    }

    fn restored(saved: pb::Unsettled) -> Self {
        let left = saved.left.into_iter().map(|l| LeftHub {
            stay: l.stay.unwrap_or_default(),
            way: Left {
                from: l.from,
                signed_at: l.signed_at,
            },
            copied: l.copied,
            void: l.void.then_some(l.void_copied),
            said: None,
            waiting: l
                .waiting
                .iter()
                .filter_map(|id| id.as_slice().try_into().ok())
                .collect(),
        });
        let channels = saved.channels.into_iter().map(|c| {
            let settling = if c.told {
                Settling::Told(c.copied)
            } else {
                Settling::Unread(Box::new(Reading {
                    newest: c.newest,
                    ..Default::default()
                }))
            };
            (c.channel, settling)
        });
        Self {
            channels: channels.collect(),
            left: left.collect(),
            ends: { saved.ended.iter() }.map(|e| (e.from, e.copied)).collect(),
            gone: saved.gone,
            to_delete: saved.to_delete,
            again: saved.sent_again.into(),
            said: BTreeMap::new(),
            own_from: BTreeMap::new(),
            wait_until: None,
            waited: false,
            doubted: BTreeMap::new(),
            told: saved.told.into(),
            left_open: saved.left_open,
            still_there: saved.still_there,
            for_rights: saved.for_rights,
        }
    }
}

/// Stands for the emoji of a vote, so that it counts as a reaction does and
/// never as an edit. No emoji is like it.
const VOTE: &str = "\u{1}vote";

/// The message an edit, reaction or vote is of, by its ref, and the emoji.
pub(crate) fn names(content: &pb::Content) -> Option<Named> {
    let (of, emoji) = match content.kind.as_ref()? {
        pb::content::Kind::Edit(e) if !e.deleted => (&e.target_ref, String::new()),
        pb::content::Kind::Reaction(r) => (&r.target_ref, r.emoji.clone()),
        pb::content::Kind::PollVote(v) => (&v.target_ref, VOTE.into()),
        _ => return None,
    };
    Some((of.as_slice().try_into().ok()?, emoji))
}

/// The number of the message an edit or reaction is of.
pub(crate) fn target(content: &pb::Content) -> Option<u64> {
    match &content.kind {
        Some(pb::content::Kind::Edit(e)) => Some(e.target),
        Some(pb::content::Kind::Reaction(r)) => Some(r.target),
        Some(pb::content::Kind::PollVote(v)) => Some(v.target),
        _ => None,
    }
}

/// The message a moderator's `change` deletes, by channel and number.
pub(crate) fn deleted_by(change: &Change) -> Option<(Id, u64)> {
    let Change::DeleteMessage(d) = change else {
        return None;
    };
    let id = <[u8; 8]>::try_from(d.message_id.as_slice()).ok()?;
    Some((d.channel, u64::from_be_bytes(id)))
}

/// What no log takes over from one that lost, though it took a right or a way
/// in away (core's `Community::narrowed_by_lost` takes the rest): it is made
/// again one by one, or the person is told.
pub(crate) fn goes_by_hand(entry: &Signed) -> bool {
    matches!(
        decode_entry(entry).and_then(|e| e.change),
        Some(
            Change::RevokeInvite(_)
                | Change::SetCommunity(_)
                | Change::MoveRole(_)
                | Change::EditChannel(_)
                | Change::DeleteChannel(_)
                | Change::EditBot(_)
                | Change::ReplicaSet(_)
                | Change::TakeOver(_)
                | Change::ChangeRecovery(_)
        )
    )
}

/// What of a lost change by `author` is made again: what it took away of
/// somebody's being here or of a way in, where `c` lacks it still.
fn taken_away(c: &Community, change: &Change, author: &PublicKey, now: u64) -> Option<Change> {
    let there = |member: &[u8]| {
        let member = PublicKey::from_bytes(member).ok();
        member.and_then(|m| c.members.get(&m))
    };
    let lacks = match change {
        Change::Leave(_) => {
            let member = author.to_vec();
            return there(&member).is_some().then(|| {
                Change::Kick(pb::Kick {
                    member,
                    ..Default::default()
                })
            });
        }
        Change::Kick(k) => there(&k.member).is_some(),
        Change::Ban(b) => {
            let member = PublicKey::from_bytes(&b.member).ok();
            member.is_some_and(|m| !c.bans.contains_key(&m))
        }
        Change::Timeout(t) => {
            let shorter = there(&t.member).is_some_and(|m| m.timeout_until < t.until);
            !t.approve && t.until > now && shorter
        }
        Change::RevokeInvite(i) => {
            let hash = i.code_hash.as_slice().try_into().ok();
            let invite = hash.and_then(|hash: [u8; 32]| c.invites.get(&hash));
            invite.is_some_and(|i| !i.revoked && (i.expires_at == 0 || i.expires_at > now))
        }
        Change::SetCommunity(s) => {
            let closed = pb::JoinPolicy::InviteOnly as i32;
            let closes = s.join_policy == Some(closed) && c.join_policy == JoinPolicy::Open;
            return closes.then(|| {
                Change::SetCommunity(pb::SetCommunity {
                    join_policy: Some(closed),
                    ..Default::default()
                })
            });
        }
        _ => false,
    };
    lacks.then(|| change.clone())
}

/// Whether `later`, by `by`, ends what the lost `change` by `author` had taken
/// away: only what undoes it does, not whatever else is said of the same
/// person.
pub(crate) fn undoes(later: &Change, by: &PublicKey, change: &Change, author: &PublicKey) -> bool {
    match (change, later) {
        (Change::Ban(b), Change::Unban(u)) => b.member == u.member,
        (Change::Kick(k), Change::Join(_)) => k.member == by.as_bytes(),
        (Change::Leave(_), Change::Join(_)) => author == by,
        (Change::Timeout(a), Change::Timeout(b)) => a.member == b.member && !b.approve,
        (Change::SetCommunity(_), Change::SetCommunity(s)) => s.join_policy.is_some(),
        _ => false,
    }
}

/// [`LeftOpen::id`] of what `signed` gave. It may stand there for what it took
/// too, by the start of its hash.
fn given_id(signed: &Signed) -> Vec<u8> {
    entry_hash(signed)[8..16].to_vec()
}

/// Whether `change` may give this member a right they lacked.
fn gives_rights(change: &Change) -> bool {
    matches!(
        change,
        Change::SetMemberRoles(_)
            | Change::EditRole(_)
            | Change::MoveRole(_)
            | Change::SetOverwrite(_)
            | Change::EditChannel(_)
            | Change::TakeOver(_)
            | Change::SetCommunity(_)
    )
}

/// The way in that `change` closes.
fn way_in(change: &Change) -> Option<WayIn> {
    Some(match change {
        Change::RevokeInvite(i) => WayIn::Invite(i.code_hash.as_slice().try_into().ok()?),
        Change::SetCommunity(s) if s.join_policy.is_some() => WayIn::Joining,
        _ => return None,
    })
}

/// What the person may have done again of the lost `change` by `author`, whose
/// entry has `hash`.
fn takes_again(
    c: &Community,
    hash: &[u8; 32],
    change: &Change,
    author: &PublicKey,
    now: u64,
) -> Option<Change> {
    if c.undone_there(hash) {
        return None;
    }
    let (change, author) = (c.as_now(change), c.now_known_as(author));
    taken_away(c, &change, &author, now).or_else(|| c.still_takes(hash, &change))
}

/// [`StillThere::id`]: the message's ref, or else its number and stay.
fn name_of_gone(gone: &Gone) -> Vec<u8> {
    if !gone.message_ref.is_empty() {
        return gone.message_ref.clone();
    }
    let since = gone.stay.as_ref().map_or(0, |stay| stay.since);
    [gone.channel, gone.id, since]
        .map(u64::to_be_bytes)
        .concat()
}

/// Whether `s` closes joining and does nothing else, as one made again does.
pub(crate) fn only_closes(s: &pb::SetCommunity) -> bool {
    *s == pb::SetCommunity {
        join_policy: Some(pb::JoinPolicy::InviteOnly as i32),
        ..Default::default()
    }
}

/// What becomes of a lost change. One at a time, so its size is no matter.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Again {
    Over,
    Make(Change),
    /// Until it is known what was written there.
    Waits,
    /// The person decides.
    Tell(String),
}

/// What stands for the name of somebody who has none here.
const SOMEONE: &str = "someone";
/// One who left and whom nothing here names.
pub(crate) const GONE: &str = "someone who isn't here any more";

/// `who`, as [`Engine::who`] says it, at the head of a sentence. A name stays as
/// it is.
pub(crate) fn first(who: &str) -> String {
    match who.strip_prefix(SOMEONE) {
        Some(rest)
            if [" unnamed (", " (", " who isn't here"]
                .iter()
                .any(|is| rest.starts_with(is)) =>
        {
            format!("Someone{rest}")
        }
        _ => who.to_owned(),
    }
}

/// What [`LeftOpen::text`] says of `who`, forgiven by `by` before an earlier
/// takeover; None is this member.
fn given_text(what: Taking, who: Option<&str>, by: Option<&str>, roles: &[&str]) -> String {
    let (who, is) = match who {
        Some(who) => (first(who), "is"),
        None => ("You".to_owned(), "are"),
    };
    let by = by.unwrap_or("you");
    match what {
        Taking::Ban => format!(
            "{who} {is} banned here, though {by} had lifted that before an earlier takeover."
        ),
        Taking::Member => format!(
            "{who} {is} not a member here, though they had been let in again before an earlier takeover. Invite them if they should be here."
        ),
        _ => {
            let (role, it) = match roles {
                [_] => ("role", "it"),
                _ => ("roles", "them"),
            };
            format!(
                "{who} {is} without the {role} {} here, though {by} had given {it} back before an earlier takeover.",
                roles.join(", ")
            )
        }
    }
}

/// The settings the lost `s` by `who` made that nothing in `later` made anew, by name
/// and value, where `c` has others.
fn settings_lost(c: &Community, s: &pb::SetCommunity, later: &[&Change], who: &str) -> Vec<String> {
    let later = later.iter().filter_map(|change| match change {
        Change::SetCommunity(s) => Some(s),
        _ => None,
    });
    let days = |days: u32| match days {
        0 => "for good".to_owned(),
        1 => "for 1 day".to_owned(),
        _ => format!("for {days} days"),
    };
    let after = |seconds: u32| match seconds {
        0 => String::new(),
        s => {
            let units = [
                (86_400, "day"),
                (3_600, "hour"),
                (60, "minute"),
                (1, "second"),
            ];
            let (n, unit) = { units.into_iter() }
                .find(|(n, _)| s % n == 0)
                .map_or((s, "second"), |(n, unit)| (s / n, unit));
            format!("after {n} {unit}{}", if n == 1 { "" } else { "s" })
        }
    };
    let mut told = Vec::new();
    if let Some(lost) = s.retention_days.filter(|&days| days != c.retention_days)
        && !later.clone().any(|s| s.retention_days.is_some())
    {
        told.push(format!(
            "Just before the server failed, {who} set messages to be kept {}. That was lost: they are kept {}. Set it again if it should be so.",
            days(lost),
            days(c.retention_days),
        ));
    }
    if let Some(lost) = s.message_timer_seconds.filter(|&t| t != c.message_timer)
        && !later.clone().any(|s| s.message_timer_seconds.is_some())
    {
        told.push(format!(
            "Just before the server failed, {who} set messages {}. That was lost: they {}. Set it again if it should be so.",
            match after(lost).as_str() {
                "" => "not to disappear".to_owned(),
                after => format!("to disappear {after}"),
            },
            match after(c.message_timer).as_str() {
                "" => "don't disappear".to_owned(),
                after => format!("disappear {after}"),
            },
        ));
    }
    told
}

/// Whether what `change` by `author` took of rights, or of a member's devices,
/// is taken in `c` as well.
fn holds_rights(c: &Community, change: &Change, author: &PublicKey) -> bool {
    use pb::set_overwrite::{Subject, Target};
    let key = |k: &[u8]| PublicKey::from_bytes(k).ok();
    match change {
        Change::EditRole(r) => {
            (c.roles.get(&r.role).zip(r.permissions)).is_none_or(|(role, now)| {
                role.permissions
                    .minus(Permissions::from_bits(now))
                    .is_empty()
            })
        }
        Change::DeleteRole(r) => !c.roles.contains_key(&r.role),
        Change::MoveRole(r) => {
            let at = c.role_order.iter().position(|&role| role == r.role);
            at.is_none_or(|at| at as u64 <= u64::from(r.position))
        }
        Change::SetMemberRoles(s) => {
            let member = key(&s.member).and_then(|m| c.members.get(&m));
            member.is_none_or(|m| m.roles.iter().all(|r| s.roles.contains(r)))
        }
        Change::SetOverwrite(o) => {
            let all = match o.target {
                Some(Target::Channel(id)) => c.channels.get(&id).map(|c| &c.overwrites),
                Some(Target::Category(id)) => c.categories.get(&id).map(|c| &c.overwrites),
                None => None,
            };
            let subject = match &o.subject {
                Some(Subject::Role(role)) => Some(moose_core::community::Subject::Role(*role)),
                Some(Subject::Member(m)) => key(m).map(moose_core::community::Subject::Member),
                None => None,
            };
            all.zip(subject).is_none_or(|(all, subject)| {
                let here = all.get(&subject).copied().unwrap_or_default();
                let (allow, deny) = (
                    Permissions::from_bits(o.allow),
                    Permissions::from_bits(o.deny),
                );
                here.allow.minus(allow).is_empty() && deny.minus(here.deny).is_empty()
            })
        }
        // Whose overwrites it has, and how often one may send.
        Change::EditChannel(e) => c.channels.get(&e.channel).is_none_or(|here| {
            e.synced_with_category
                .is_none_or(|synced| synced == here.synced)
                && e.category.is_none_or(|of| of == here.category.unwrap_or(0))
                && e.slowmode_seconds
                    .is_none_or(|s| s <= here.slowmode_seconds)
        }),
        Change::SetCommunity(s) => {
            let level = |level: i32| match pb::VerificationLevel::try_from(level) {
                Ok(pb::VerificationLevel::Wait) => Verification::Wait,
                Ok(pb::VerificationLevel::Approval) => Verification::Approval,
                _ => Verification::None,
            };
            let automod = s.automod.as_ref();
            s.verification_level
                .is_none_or(|l| level(l) == c.verification)
                && automod.is_none_or(|a| a.rules == c.automod)
        }
        Change::RemoveBot(b) => key(&b.bot).is_none_or(|b| !c.members.contains_key(&b)),
        Change::EditBot(b) => {
            let bot = key(&b.bot).and_then(|m| c.members.get(&m)?.bot.as_ref());
            bot.is_none_or(|bot| {
                bot.grants.iter().all(|(channel, held)| {
                    let given = b.grants.iter().find(|g| g.channel == *channel);
                    let given = given.map_or(0, |g| g.permissions);
                    held.minus(Permissions::from_bits(given)).is_empty()
                })
            })
        }
        Change::TakeOver(_) => c.owner == *author,
        // Whoever has apps write one sees to its being made again.
        Change::ChangeRecovery(r) => {
            let named = r.statement.as_ref();
            let named = named.and_then(|s| pb::RecoveryChange::decode(&s.body[..]).ok());
            let known = named.and_then(|n| Some((key(&n.identity_key)?, n.new_recovery?)));
            known.is_none_or(|(who, recovery)| {
                let member = c.members.get(&who);
                member.is_none_or(|m| {
                    let here = &m.identity.document().recovery;
                    here.sign_key.as_bytes()[..] == recovery.sign_key[..]
                        && here.seal_key[..] == recovery.seal_key[..]
                })
            })
        }
        Change::UpdateIdentity(u) => {
            let lost = u.document.as_ref();
            let lost = lost.and_then(|d| moose_core::identity::verify_document(d).ok());
            let known = lost.and_then(|d| Some((c.members.get(&d.identity_key)?, d.version)));
            known.is_none_or(|(m, version)| m.identity.document().version >= version)
        }
        // Their devices make it again, or this one does or tells of it by name.
        _ => true,
    }
}

/// The other messages `text` names, by number.
fn named_by(text: &Queued) -> Vec<(u64, Name)> {
    let of = |id: u64, of: &[u8]| Some((id, Name::Ref(of.try_into().unwrap_or_default())));
    let root = text.thread.map(|root| (root.id, Name::Hash(root.hash)));
    let deletes = text.deletes.iter().map(|(id, of)| (*id, Name::Ref(*of)));
    let other = match &text.content.kind {
        Some(pb::content::Kind::Edit(e)) if !e.deleted => of(e.target, &e.target_ref),
        Some(pb::content::Kind::Reaction(r)) => of(r.target, &r.target_ref),
        Some(pb::content::Kind::PollVote(v)) => of(v.target, &v.target_ref),
        Some(pb::content::Kind::PostState(s)) => of(s.target, &s.target_ref),
        _ => rich::shown(&text.content)
            .and_then(|s| s.reply_to)
            .filter(|_| text.deletes.is_empty())
            .and_then(|to| match &text.content.kind {
                Some(pb::content::Kind::Text(t)) => of(to, &t.reply_ref),
                _ => None,
            }),
    };
    deletes.chain(root).chain(other).collect()
}

/// Where the numbers given in `stay` go on by `moves`, which take everything
/// along until a failover, and how that stay was left then. None where the
/// log holds no such stay.
fn follow(moves: &[Move], stay: &Stay) -> Option<(Stay, Option<Left>)> {
    let next = match stay.since {
        0 => 0,
        _ => moves.iter().position(|m| m.to == *stay)? + 1,
    };
    let mut at = stay.clone();
    for m in &moves[next..] {
        if m.failover {
            let way = Left {
                from: m.to.since,
                signed_at: m.signed_at,
            };
            return Some((at, Some(way)));
        }
        at = m.to.clone();
    }
    Some((at, None))
}

/// When the entry `sequence` of a log that lost to one of `moves` was made, as
/// it says itself, `at`; what was lost was made before the failover.
fn made_at(moves: &[Move], sequence: u64, at: u64) -> u64 {
    let mut failovers = moves.iter().rev().filter(|m| m.failover);
    let split = failovers.find(|m| m.to.since <= sequence);
    split.map_or(at, |m| at.min(m.signed_at))
}

/// The stay by which what had a number at log sequence `at` goes now: moves
/// since that took everything along changed none.
fn numbered_at(moves: &[Move], at: u64) -> Stay {
    let stay = stay_at(moves, at);
    follow(moves, &stay).map_or(stay, |(now, _)| now)
}

/// The stay in which log entry `sequence` was made.
fn stay_at(moves: &[Move], sequence: u64) -> Stay {
    let before = moves.iter().rev().find(|m| m.to.since < sequence);
    before.map_or_else(Stay::default, |m| m.to.clone())
}

/// Who of `all` is there most often, `me` last: nobody has others' forgotten
/// by saying much.
fn has_most<'a>(all: impl Iterator<Item = &'a Vec<u8>>, me: &PublicKey) -> Vec<u8> {
    let mut times = BTreeMap::<&Vec<u8>, usize>::new();
    all.for_each(|by| *times.entry(by).or_default() += 1);
    let most = times
        .into_iter()
        .max_by_key(|(by, n)| (*n, *by != me.as_bytes()));
    most.map_or_else(Vec::new, |(by, _)| by.clone())
}

/// Drops the oldest of too many, of whoever made most of them.
fn trim_open(all: &mut Vec<Signed>, me: &PublicKey) {
    while all.len() > LEFT_OPEN_KEPT {
        let by = |signed: &Signed| decode_entry(signed).map_or_else(Vec::new, |e| e.author);
        let authors: Vec<_> = all.iter().map(by).collect();
        let most = has_most(authors.iter(), me);
        let oldest = authors.iter().position(|by| *by == most);
        all.remove(oldest.unwrap_or(0));
    }
}

/// Drops the oldest of too many, those another member only spoke of first.
fn trim_gone(all: &mut Vec<Gone>, me: &PublicKey) {
    let mut over = all.len().saturating_sub(GONE_KEPT);
    all.retain(|g| {
        let drops = over > 0 && !g.held && g.id != 0;
        over -= usize::from(drops);
        !drops
    });
    while all.len() > GONE_KEPT {
        let most = has_most(all.iter().map(|g| &g.by), me);
        let oldest = all.iter().position(|g| g.by == most);
        all.remove(oldest.unwrap_or(0));
    }
}

impl Divergence {
    // -- Which hub, and how it was left ---------------------------------------

    /// The moves the log holds, oldest first.
    pub(crate) fn moves(&self, view: &DivergenceView<'_>) -> Vec<Move> {
        let moves = view.log().iter().filter_map(|signed| {
            let e = decode_entry(signed)?;
            let Some(Change::HubMove(m)) = e.change else {
                return None;
            };
            let hub = moose_core::address::Host::parse(&m.to_domain).ok()?;
            Some(Move {
                to: Stay {
                    hub: hub.to_string(),
                    space: m.space,
                    since: e.sequence,
                },
                failover: m.reason == pb::MoveReason::Failover as i32,
                signed_at: e.created_at,
            })
        });
        moves.collect()
    }

    /// The log's failovers, by their sequence.
    pub(super) fn failovers(&self, view: &DivergenceView<'_>) -> Vec<u64> {
        let moves = self.moves(view).into_iter();
        moves.filter(|m| m.failover).map(|m| m.to.since).collect()
    }

    /// The stay the log ends in: no entry names another server.
    pub(crate) fn log_stay(&self) -> Stay {
        Stay::default()
    }

    /// The stay this device is in: what it hears and says now goes by its
    /// numbers.
    pub(crate) fn here(&self, view: &DivergenceView<'_>) -> Stay {
        match self.stay.unwrap_or(0) {
            // Where it was founded no entry names.
            0 => Stay::default(),
            since => Stay {
                hub: moose_core::address::Host::parse(view.server_name())
                    .map_or_else(|_| view.server_name().to_owned(), |hub| hub.to_string()),
                space: view.space(),
                since,
            },
        }
    }

    /// This engine goes from the stay `from` to the one its log ends in.
    pub(crate) fn moved_from(&mut self, host: &mut DivergenceHost<'_>, from: &Stay) {
        host.sealing_moved(self);
        self.stay = Some(self.log_stay().since);
        let moves = self.moves(&host.view());
        self.follow_numbers(host, &moves);
        if let Some((stay, Some(way))) = follow(&moves, from) {
            self.leave_hub(host, stay, way, None);
            self.read_anew(host);
        }
    }

    /// This engine, rebuilt on the side of a split that won, goes from the
    /// stay `from` to the one that side ends in. `lost` is what its log lost,
    /// from entry `split` on, and `before` the moves it held.
    pub(crate) fn gave_way(
        &mut self,
        host: &mut DivergenceHost<'_>,
        from: &Stay,
        before: &[Move],
        split: u64,
        lost: &[Signed],
    ) {
        host.sealing_moved(self);
        self.stay = Some(self.log_stay().since);
        for o in host.queues_mut().values_mut().flat_map(|q| q.iter_mut()) {
            if let Outgoing::Text(text) = o {
                text.tried_at = text.tried_at.min(split.saturating_sub(1));
            }
        }
        // What the lost side's hubs had copied goes by its own failovers.
        let gone: Vec<&Move> = before.iter().filter(|m| m.to.since >= split).collect();
        let moves = self.moves(&host.view());
        let off = |stay: &Stay| stay.since >= split && follow(&moves, stay).is_none();
        let had = |stay: &Stay| {
            let to_it = gone.iter().filter(|m| m.failover);
            let to_it = to_it.filter(|m| m.to.since <= stay.since);
            let ends = to_it.map(|m| self.unsettled.end(m.to.since));
            let ends: Option<Vec<u64>> = ends.collect();
            Some(ends?.into_iter().min().unwrap_or(ALL))
        };
        let voids = self.unsettled.left.iter().map(|l| {
            if l.void.is_none() && off(&l.stay) {
                Some(had(&l.stay))
            } else {
                l.void
            }
        });
        let (voids, had) = (voids.collect::<Vec<_>>(), had(from));
        self.unsettled.ends.retain(|&end, _| end < split);
        let way = gone.first().map(|first| Left {
            from: split,
            signed_at: first.signed_at,
        });
        let mut voids = voids.into_iter();
        self.unsettled.left.retain_mut(|l| {
            l.void = voids.next().flatten();
            let ended = match (l.void, way) {
                (None, _) => follow(&moves, &l.stay).and_then(|(_, way)| way),
                (_, Some(way)) if way.from < l.way.from => Some(way),
                _ => Some(l.way),
            };
            l.way = ended.unwrap_or(l.way);
            ended.is_some()
        });
        self.follow_numbers(host, &moves);
        if let Some(way) = way.filter(|_| off(from)) {
            self.leave_hub(host, from.clone(), way, Some(had));
        }
        for stay in [from, &stay_at(before, split)] {
            if let Some((stay, Some(way))) = follow(&moves, stay) {
                self.leave_hub(host, stay, way, None);
            }
        }
        self.note_lost_deletions(host, lost, before, true);
        // What was opened there no number names from here on.
        for opening in host
            .channels_mut()
            .values_mut()
            .flat_map(|c| c.openings_mut())
        {
            if opening.last >= split {
                let both = opening.since < split;
                opening.since = if both { opening.since } else { u64::MAX };
                opening.last = opening.since;
            }
        }
        self.read_anew(host);
    }

    /// What was given a number in a stay before goes by the same one where a
    /// move took everything along.
    pub(super) fn follow_numbers(&mut self, host: &mut DivergenceHost<'_>, moves: &[Move]) {
        let (hub, space) = (host.server_name().to_owned(), host.space());
        let here = self.here(&host.view());
        for t in host.sent_mut() {
            if let Some((stay, _)) = follow(moves, &t.stay())
                && stay.since != t.since
            {
                (t.hub, t.space, t.since) = if stay == here {
                    (hub.clone(), space, stay.since)
                } else {
                    (stay.hub, stay.space, stay.since)
                };
            }
        }
        let moved: BTreeMap<u64, u64> = {
            let from = moves.iter().map(|m| m.to.clone());
            let all = from.chain([Stay::default()]);
            all.filter_map(|stay| Some((stay.since, follow(moves, &stay)?.0.since)))
                .collect()
        };
        for opening in host
            .channels_mut()
            .values_mut()
            .flat_map(|c| c.openings_mut())
        {
            for since in [&mut opening.since, &mut opening.last] {
                *since = moved.get(since).copied().unwrap_or(*since);
            }
        }
        let u = &mut self.unsettled;
        let all = self.deleted_lately.iter_mut().map(|d| &mut d.stay);
        let all = all.chain(self.sent_before.iter_mut().map(|b| &mut b.stay));
        let all = all.chain(u.gone.iter_mut().map(|g| &mut g.stay));
        let all = all.chain(u.to_delete.iter_mut().map(|g| &mut g.stay));
        for stay in all.chain(u.again.iter_mut().map(|a| &mut a.stay)) {
            if let Some((to, _)) = follow(moves, &stay.clone().unwrap_or_default()) {
                *stay = Some(to);
            }
        }
    }

    /// The conversation left `stay` by `way`, on a side that lost (`void`) or
    /// by a failover: the record of what is to be settled begins, or goes on.
    /// What waits names messages by the numbers of the hub left last.
    pub(super) fn leave_hub(
        &mut self,
        host: &mut DivergenceHost<'_>,
        stay: Stay,
        way: Left,
        void: Option<Option<u64>>,
    ) {
        let known: BTreeSet<[u8; 16]> = {
            let left = self.unsettled.left.iter();
            left.flat_map(|l| l.waiting.iter().copied()).collect()
        };
        let queued = host.queues().values().flatten();
        let queued = queued.filter_map(|o| match o {
            Outgoing::Text(t) if !known.contains(&t.send_id) => Some(t.send_id),
            _ => None,
        });
        let waiting: BTreeSet<[u8; 16]> = queued.collect();
        match self.unsettled.at(&stay) {
            Some(at) => self.unsettled.left[at].waiting.extend(waiting),
            None => self.unsettled.left.push(LeftHub {
                stay: stay.clone(),
                way,
                copied: 0,
                void,
                said: None,
                waiting,
            }),
        }
        let deletions = host.take_waiting_deletions(None);
        self.deletions_wait(host, deletions, &stay);
        // Hidden by the numbers of that hub.
        let (hidden, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.unsettled.gone)
            .into_iter()
            .partition(|g| g.id != 0 && g.stay.as_ref() == Some(&stay));
        self.unsettled.gone = gone;
        let hidden = hidden.into_iter().map(|g| Gone { again: false, ..g });
        self.unsettled.to_delete.extend(hidden);
        let mut pins = Vec::new();
        for (&channel, queue) in host.queues_mut().iter_mut() {
            let all = queue.len();
            queue.retain(|o| !matches!(o, Outgoing::Pins(_)));
            if queue.len() < all {
                pins.push(channel);
            }
        }
        for channel in pins {
            self.tell_lost_here(host, Some(channel), PINS_LOST);
        }
    }

    /// The person's deletions as a moderator that never reached the hub of
    /// `stay`.
    pub(super) fn deletions_wait(
        &mut self,
        host: &mut DivergenceHost<'_>,
        deletions: Vec<(Id, u64, Option<[u8; 16]>)>,
        stay: &Stay,
    ) {
        for (channel, id, of) in deletions {
            let of = of.or_else(|| self.reference_then(&host.view(), channel, id, stay));
            self.unsettled.to_delete.push(Gone {
                channel,
                id,
                message_ref: of.map_or_else(Vec::new, |of| of.to_vec()),
                by: host.identity().to_vec(),
                again: false,
                stay: Some(stay.clone()),
                held: true,
                untold: true,
            });
        }
    }

    /// The ref of the message that was given number `id` of `channel` in
    /// `stay`, where this device wrote or opened it. What it opened on a side
    /// of the log that lost it knows no more: both sides begin at the same
    /// sequence, which is all an opening is kept with.
    pub(crate) fn reference_at(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        id: u64,
        stay: &Stay,
    ) -> Option<[u8; 16]> {
        let known = self.holds_stay(view, stay);
        self.noted_at(view, channel, id, stay)
            .or_else(|| known.then(|| self.opened_at(view, channel, id, stay.since))?)
    }

    /// What this device sent or has waiting in `channel` that names messages by
    /// the numbers of another hub than the log's, and the ref of the message
    /// that has number `id` at the log's.
    pub(crate) fn named_elsewhere(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        id: u64,
    ) -> (BTreeSet<[u8; 16]>, Option<[u8; 16]>) {
        let there = self.log_stay();
        let sent = view.sent().iter();
        let sent = sent.filter(|t| t.channel == channel && t.stay() != there);
        let left = self.unsettled.left.iter().filter(|l| l.stay != there);
        let waiting = left.flat_map(|l| l.waiting.iter().copied());
        let mut all: BTreeSet<_> = sent.map(|t| t.text.send_id).chain(waiting).collect();
        // The log is read past a failover before this device goes there: what
        // waits is of the hub it is still at.
        let here = self.here(view);
        let here = follow(&self.moves(view), &here).map_or(here, |(stay, _)| stay);
        if here != there {
            let queued = view.queues().get(&channel).into_iter();
            all.extend(queued.flatten().filter_map(|o| match o {
                Outgoing::Text(t) => Some(t.send_id),
                _ => None,
            }));
        }
        (all, self.reference_at(view, channel, id, &there))
    }

    /// The same while `stay` is being left, on a side that lost too: all that
    /// was opened until now was opened on that side.
    pub(super) fn reference_then(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        id: u64,
        stay: &Stay,
    ) -> Option<[u8; 16]> {
        let noted = self.noted_at(view, channel, id, stay);
        noted.or_else(|| self.opened_at(view, channel, id, stay.since))
    }

    /// Whether the log holds `stay`: that move, at that place.
    pub(super) fn holds_stay(&self, view: &DivergenceView<'_>, stay: &Stay) -> bool {
        if stay.since == 0 {
            return true;
        }
        let at = usize::try_from(stay.since).ok();
        let entry = at.and_then(|at| view.log().get(at)).and_then(decode_entry);
        let Some(Change::HubMove(m)) = entry.and_then(|e| e.change) else {
            return false;
        };
        m.space == stay.space
            && moose_core::address::Host::parse(&m.to_domain)
                .is_ok_and(|hub| hub.to_string() == stay.hub)
    }

    pub(super) fn noted_at(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        id: u64,
        stay: &Stay,
    ) -> Option<[u8; 16]> {
        let mut sent = view.sent().iter().filter(|t| t.channel == channel);
        if let Some(t) = sent.find(|t| t.id == id && t.stay() == *stay) {
            return Some(view.reference_of(&t.text));
        }
        let mut again = self.unsettled.again.iter();
        let same =
            |a: &&SentAgain| (a.channel, a.id) == (channel, id) && a.stay.as_ref() == Some(stay);
        let send_id = <[u8; 16]>::try_from(again.find(same)?.send_id.as_slice()).ok()?;
        Some(message_ref(&view.identity(), &send_id))
    }

    pub(super) fn opened_at(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        id: u64,
        since: u64,
    ) -> Option<[u8; 16]> {
        let mut opened = view.channels().get(&channel)?.openings();
        let then = |o: &&crate::FirstOpening| [o.since, o.last].contains(&since);
        opened
            .find(|o| o.id == id && then(o))
            .and_then(|o| o.reference)
    }

    /// The number the message with ref `of` has in `channel` at this hub,
    /// where it was seen there.
    pub(super) fn number_here(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        of: [u8; 16],
    ) -> Option<u64> {
        if let Some(Settling::Unread(reading)) = self.unsettled.channels.get(&channel)
            && let Some(id) = reading.number_of(of)
        {
            return Some(id);
        }
        let here = self.stay.unwrap_or(0);
        let mut opened = view.channels().get(&channel)?.openings();
        opened
            .find(|o| o.reference == Some(of) && o.last == here)
            .map(|o| o.id)
    }

    /// Every channel is to be read again at the hub that counts now.
    pub(super) fn read_anew(&mut self, host: &mut DivergenceHost<'_>) {
        for l in &mut self.unsettled.left {
            // It may hold less of an earlier one than the hub left last did.
            (l.copied, l.said) = (0, None);
        }
        let mut channels: BTreeSet<Id> = host.text_channel_ids().into_iter().collect();
        channels.extend(host.sent().iter().map(|t| t.channel));
        channels.extend(self.sent_before.iter().map(|b| b.channel));
        channels.extend(self.deleted_lately.iter().map(|d| d.channel));
        channels.extend(self.unsettled.to_delete.iter().map(|g| g.channel));
        channels.extend(self.unsettled.channels.keys());
        for channel in channels {
            let known = match self.unsettled.channels.get(&channel) {
                Some(Settling::Unread(reading)) => reading.newest,
                _ => 0,
            };
            let seen = host
                .channels()
                .get(&channel)
                .and_then(|ch| ch.newest_seen());
            let sent = host.sent().iter().filter(|t| t.channel == channel);
            let sent = sent.map(|t| t.id).max();
            let reading = Reading {
                newest: known.max(seen.unwrap_or(0)).max(sent.unwrap_or(0)),
                ..Default::default()
            };
            let unread = Settling::Unread(Box::new(reading));
            self.unsettled.channels.insert(channel, unread);
        }
        self.unsettled.said.clear();
        self.unsettled.own_from.clear();
        self.forget_numbers(host);
        // An app of a version that doesn't know this number drops it.
        let entry = host.log().last().and_then(decode_entry);
        let since = entry.map_or(0, |e| e.created_at).max(host.now());
        self.times_read_anew = since.max(self.times_read_anew + 1);
        host.event(Event::ReadAnew);
        host.keep(self, Keep::State);
    }

    /// Another number after each [`Event::ReadAnew`] that a failover followed
    /// brings, not one said again at a start; 0 before the first. It is in
    /// the same saved state as the numbers of messages it is about.
    pub fn times_read_anew(&self, _view: &DivergenceView<'_>) -> u64 {
        self.times_read_anew
    }

    /// The numbers the old hub gave mean other messages now, or none.
    pub(super) fn forget_numbers(&mut self, host: &mut DivergenceHost<'_>) {
        for ch in host.channels_mut().values_mut() {
            ch.forget_numbers();
        }
        host.forget_missing_keys();
        host.forget_every_out_at();
    }

    /// Whether a member deleted `channel`, rather than that it went with a log
    /// that lost.
    pub(super) fn was_deleted(&self, view: &DivergenceView<'_>, channel: Id) -> bool {
        let there = |c: &Community| c.channels.contains_key(&channel);
        let deletes = |e: &Signed| {
            let change = decode_entry(e).and_then(|e| e.change);
            matches!(change, Some(Change::DeleteChannel(d)) if d.channel == channel)
        };
        !view.community_field().as_ref().is_none_or(there) && view.log().iter().any(deletes)
    }

    /// When a member deleted `channel`, where a failover lost that: this one,
    /// as this device's own log had it, and any.
    pub(super) fn deletion_was_lost(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
    ) -> (Option<u64>, Option<u64>) {
        let moves = self.moves(view);
        let held = self.lost_branch.iter().chain(&self.lost_before);
        let held = held.map(|e| (e, true));
        let lost = held.chain(self.lost_carried.iter().map(|e| (e, false)));
        let (mut own, mut any) = (None, None);
        for (entry, held) in lost {
            let Ok((e, author)) = moose_core::community::open_entry(entry) else {
                continue;
            };
            if !matches!(&e.change, Some(Change::DeleteChannel(d)) if d.channel == channel) {
                continue;
            }
            let at = Some(made_at(&moves, e.sequence, e.created_at));
            any = any.max(at);
            if held && author == view.identity() {
                own = own.max(at);
            }
        }
        (own, any)
    }

    // -- The record, saved ----------------------------------------------------

    /// Goes on with what a saved state left to settle. The app hears it again:
    /// it may have closed before it kept what follows.
    pub(crate) fn restore_unsettled(
        &mut self,
        host: &mut DivergenceHost<'_>,
        mut state: pb::ClientState,
    ) {
        self.times_read_anew = state.times_read_anew;
        let mut saved = state.unsettled.take().unwrap_or_default();
        self.lost_branch = std::mem::take(&mut saved.lost);
        self.lost_before = std::mem::take(&mut saved.lost_before);
        self.lost_carried = std::mem::take(&mut saved.lost_carried);
        let lost: Vec<Signed> = self
            .lost_branch
            .iter()
            .chain(&self.lost_before)
            .chain(&self.lost_carried)
            .cloned()
            .collect();
        host.names_in_lost(self, &lost);
        self.unsettled = Unsettled::restored(saved);
        self.deleted_lately = std::mem::take(&mut state.deleted_lately).into();
        self.sent_before = std::mem::take(&mut state.sent_before);
        self.stay = state.stay_since;
        if self.stay.is_none() && !host.log().is_empty() {
            self.takes_over_0_17_2(host);
            return;
        }
        if self.unsettled.channels.is_empty() {
            return;
        }
        host.event(Event::ReadAnew);
        for (&channel, settling) in &self.unsettled.channels {
            if let Settling::Told(id) = settling {
                host.event(Event::CopiedThrough {
                    channel,
                    id: Some(*id),
                    refused: false,
                });
            }
        }
    }

    /// 0.17.2 named stays by server and space alone: each is the latest one
    /// there begun when what it noted was taken. It settled no failover, so
    /// what is noted of before the latest is settled now.
    pub(super) fn takes_over_0_17_2(&mut self, host: &mut DivergenceHost<'_>) {
        let moves = self.moves(&host.view());
        let named = |hub: &str, space: u64, at: u64| {
            let hub = moose_core::address::Host::parse(hub).map(|hub| hub.to_string());
            let hub = hub.unwrap_or_default();
            let mut there = moves.iter().rev().filter(|m| m.signed_at <= at);
            there
                .find(|m| m.to.hub == hub && m.to.space == space)
                .map_or(0, |m| m.to.since)
        };
        for t in host.sent_mut().iter_mut().filter(|t| t.since == UNNAMED) {
            t.since = named(&t.hub, t.space, t.taken_at);
        }
        let here = named(host.server_name(), host.space(), u64::MAX);
        self.stay = Some(here);
        if moves
            .last()
            .is_some_and(|m| m.failover && m.to.since == here)
        {
            self.moved_from(host, &stay_at(&moves, here));
        }
    }

    pub(crate) fn save_unsettled(&self, _view: &DivergenceView<'_>, state: &mut pb::ClientState) {
        state.times_read_anew = self.times_read_anew;
        state.stay_since = self.stay;
        let lost = [&self.lost_branch, &self.lost_before, &self.lost_carried];
        state.unsettled = self.unsettled.saved(lost.map(Vec::as_slice));
        state.deleted_lately = self.deleted_lately.iter().cloned().collect();
        state.sent_before = self.sent_before.clone();
    }

    /// The channels where what the app keeps by number isn't settled after a
    /// failover: from [`Event::ReadAnew`] on, until [`Event::CopiedThrough`]
    /// says that nobody knows, or the app that it kept what follows from a
    /// known one ([`Engine::copied_through_kept`]).
    pub fn unsettled_channels(&self, _view: &DivergenceView<'_>) -> Vec<Id> {
        self.unsettled.channels.keys().copied().collect()
    }

    /// The app has kept what follows from the [`Event::CopiedThrough`] of
    /// `channel`; it is told of it at every start until then.
    pub fn copied_through_kept(&mut self, host: &mut DivergenceHost<'_>, channel: Id) {
        if self.unsettled.kept(channel) {
            host.keep(self, Keep::State);
        }
    }

    // -- Groups that went on at the old hub -----------------------------------

    /// The slot's group doesn't go on: where that is because it did so at a
    /// hub that failed, its keys may not be those others hold.
    pub(crate) fn doubt_group(&mut self, host: &mut DivergenceHost<'_>, slot: Id) {
        let doubted = self.stood_before_a_failover(&host.view(), slot);
        let group = host.group_mut(slot);
        if let Some(group) = group.filter(|_| doubted) {
            group.doubt_keys();
        }
    }

    /// Whether the slot's group hasn't gone on since the latest failover. A
    /// move while the hub answers takes every group along as it stands.
    pub(crate) fn stood_before_a_failover(&self, view: &DivergenceView<'_>, slot: Id) -> bool {
        // Asked for each message: no look through the log.
        let failed = view
            .community_field()
            .as_ref()
            .and_then(|c| c.failed_over_at);
        let group = view.group_of(slot);
        failed
            .zip(group)
            .is_some_and(|(failed, group)| group.head().is_none_or(|h| h.sequence < failed))
    }

    // -- Deletions the hub may lack -------------------------------------------

    /// The sender `by` deleted message `id` with ref `reference`, by message
    /// `at` in `channel`.
    pub(crate) fn heard_deletion(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        at: u64,
        (id, reference): (u64, [u8; 16]),
        by: &PublicKey,
    ) {
        let here = self.here(&host.view());
        // Anybody can say so of any message, and only its sender's word counts:
        // whose it is shows once it is there ([`Engine::is_gone`]). This
        // member's own has no edits to go again.
        if *by == host.identity() {
            host.sent_mut()
                .retain(|t| names(&t.text.content).is_none_or(|(of, _)| of != reference));
        }
        let same = |of: &[u8], who: &[u8]| of == reference && who == by.as_bytes();
        (self.unsettled.gone).retain(|g| g.id != 0 || !same(&g.message_ref, &g.by));
        // Read once more, it says nothing of what came after it.
        let since = |d: &DeletedByAuthor| {
            same(&d.message_ref, &d.by) && d.stay.as_ref() == Some(&here) && d.at > at
        };
        if self.deleted_lately.iter().any(since) {
            return;
        }
        self.deleted_lately.retain(|d| !same(&d.message_ref, &d.by));
        self.deleted_lately.push_back(DeletedByAuthor {
            channel,
            stay: Some(here.clone()),
            at,
            message_ref: reference.to_vec(),
            by: by.to_vec(),
            message_id: id,
        });
        if self.deleted_lately.len() > DELETIONS_KEPT {
            // Reading back brings old ones after newer ones.
            let most = has_most(self.deleted_lately.iter().map(|d| &d.by), &host.identity());
            let all = self.deleted_lately.iter().enumerate();
            let theirs = all.filter(|(_, d)| d.by == most);
            let oldest = theirs.min_by_key(|(_, d)| (d.stay.as_ref() == Some(&here), d.at));
            let oldest = oldest.map_or(0, |(i, _)| i);
            self.deleted_lately.remove(oldest);
        }
    }

    /// Whether message `m`, opened as `o`, was deleted before at a hub that
    /// failed, which the one that took over may not know.
    pub(crate) fn is_gone(
        &self,
        view: &DivergenceView<'_>,
        m: &pb::StoredMessage,
        o: &Opened,
    ) -> bool {
        let u = &self.unsettled;
        if u.gone.is_empty() && u.to_delete.is_empty() && self.deleted_lately.is_empty() {
            return false;
        }
        let of = message_ref(&o.identity, &o.nonce);
        let here = Some(self.here(view));
        let by_sender = |r: &[u8], by: &[u8]| r == of && by == o.identity.as_bytes();
        let numbered =
            |g: &Gone| g.message_ref.is_empty() && (g.channel, g.id) == (m.channel, m.id);
        // Whoever may delete it again has to see it.
        let may = self.may_delete(view, m.channel);
        let by_hand = |g: &Gone| !g.held || may && !g.by.is_empty() && !self.deleted_here(view, g);
        let gone = u.gone.iter().any(|g| match g.id {
            0 => by_sender(&g.message_ref, &g.by),
            _ => (g.message_ref == of || numbered(g) && g.stay == here) && !by_hand(g),
        });
        let mut lately = self.deleted_lately.iter();
        // Stored after its deletion, it was sent again.
        let since = |d: &DeletedByAuthor| d.stay != here || m.id > d.at;
        gone || lately.any(|d| by_sender(&d.message_ref, &d.by) && since(d))
            || u.to_delete.iter().filter(|g| !by_hand(g)).any(|g| {
                g.message_ref == of || numbered(g) && self.place_of(view, g) == Place::Stands
            })
    }

    /// Whether `gone` names a message of `channel` that this member deleted at
    /// a hub before, and that the one here was not yet asked to delete.
    pub(super) fn may_be_back(&self, view: &DivergenceView<'_>, gone: &Gone, channel: Id) -> bool {
        let elsewhere = gone.stay.as_ref() != Some(&self.here(view));
        gone.channel == channel && gone.id != 0 && elsewhere && self.deleted_here(view, gone)
    }

    /// Whether this member made the deletion `gone` as a moderator, and this
    /// device's own log held it.
    pub(super) fn deleted_here(&self, view: &DivergenceView<'_>, gone: &Gone) -> bool {
        gone.held && gone.by == view.identity().as_bytes()
    }

    /// [`Engine::is_gone`] said so of `m`: its sender's app sent it again
    /// without knowing of the deletion, which so is made once more by whoever
    /// may.
    pub(crate) fn delete_gone(
        &mut self,
        host: &mut DivergenceHost<'_>,
        m: &pb::StoredMessage,
        o: &Opened,
    ) {
        let of = message_ref(&o.identity, &o.nonce);
        let here = Some(self.here(&host.view()));
        let (me, may) = (host.identity(), self.may_delete(&host.view(), m.channel));
        let mut gone = self.unsettled.gone.iter_mut();
        let moderated = gone.find(|g| g.id != 0 && g.held && g.message_ref == of);
        if let Some(g) = moderated.filter(|g| g.id != m.id || g.stay != here) {
            let mine = g.held && g.by == me.as_bytes();
            (g.id, g.stay, g.again) = (m.id, here, mine && may);
            if !mine {
                // For whoever gets the right to delete it later.
                let gone = g.clone();
                self.marks_still_there(host, &gone, m.id);
            }
            host.keep(self, Keep::State);
            if self
                .unsettled
                .gone
                .iter()
                .any(|g| g.message_ref == of && g.again)
            {
                self.delete_again(host);
                return host.submit_next(self);
            }
        } else {
            let lost =
                |g: &Gone| g.id == 0 && g.message_ref == of && o.identity.as_bytes() == &g.by[..];
            let since = |d: &DeletedByAuthor| {
                let same = d.message_ref == of && o.identity.as_bytes() == &d.by[..];
                same && (d.stay != here || m.id > d.at)
            };
            let deleted =
                self.unsettled.gone.iter().any(lost) || self.deleted_lately.iter().any(since);
            if !deleted || o.identity != host.identity() {
                return;
            }
            self.unsettled.gone.retain(|g| !lost(g));
            // It stays gone here until the server has deleted it.
            let before = m.id.saturating_sub(1);
            self.heard_deletion(host, m.channel, before, (m.id, of), &o.identity);
        }
        if o.identity != host.identity() {
            return;
        }
        let thread = match &o.content.kind {
            Some(pb::content::Kind::Text(t)) if t.thread != 0 => {
                let hash = t.thread_hash.as_slice().try_into().ok();
                hash.map(|hash| ThreadRef { id: t.thread, hash })
            }
            _ => None,
        };
        let queued = host.queues().get(&m.channel).into_iter();
        let mut queued = queued.flatten();
        if queued.any(|o| matches!(o, Outgoing::Text(t) if t.deletes.contains(&(m.id, of)))) {
            return;
        }
        let now = host.now_ms();
        host.delete_message(self, m.channel, &[(m.id, of)], thread, Signing::Never, now);
    }

    /// The hub won't delete message `id` of `channel`, which had been deleted
    /// at the one before: it is asked no more, and the message shows here too,
    /// as the others see it. Whether it was such a one.
    pub(crate) fn stays_undeleted(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        id: u64,
    ) -> bool {
        let here = Some(self.here(&host.view()));
        let mut stays = false;
        for g in &mut self.unsettled.gone {
            if g.again && (g.channel, g.id) == (channel, id) && g.stay == here {
                (g.again, g.held) = (false, false);
                stays = true;
            }
        }
        for d in &mut self.deleted_lately {
            let same = (d.channel, d.message_id) == (channel, id) && d.stay == here;
            if same && d.at < id {
                d.at = id;
                stays = true;
            }
        }
        if stays {
            host.keep(self, Keep::State);
            host.load_messages(self, channel, vec![id]);
        }
        stays
    }

    /// Message `m`, opened as `o`, is one that somebody else had deleted before
    /// a server failed, and that came again since: its sender's app didn't
    /// know. It is marked, and whoever may delete it is told.
    pub(crate) fn deleted_one_came(
        &mut self,
        host: &mut DivergenceHost<'_>,
        m: &pb::StoredMessage,
        o: &Opened,
    ) {
        let of = message_ref(&o.identity, &o.nonce);
        let (me, here) = (host.identity(), Some(self.here(&host.view())));
        let others = |g: &Gone| {
            let mine = g.held && g.by == me.as_bytes();
            g.id != 0 && g.message_ref == of && !g.by.is_empty() && !mine
        };
        // Told of as that is settled, which may not show where it came.
        if let Some(gone) = self.unsettled.to_delete.iter().find(|g| others(g)) {
            let gone = gone.clone();
            return self.marks_still_there(host, &gone, m.id);
        }
        let gone = self.unsettled.gone.iter_mut().find(|g| others(g));
        let Some(g) = gone.filter(|g| (g.id, &g.stay) != (m.id, &here)) else {
            return;
        };
        (g.id, g.stay) = (m.id, here.clone());
        let gone = g.clone();
        let mut marked = self.unsettled.still_there.iter();
        let first = !marked.any(|g| g.channel == m.channel && g.stay == here);
        self.marks_still_there(host, &gone, m.id);
        if first && self.may_delete(&host.view(), m.channel) {
            let who = self.names_of(&host.view(), &[&gone]);
            self.tell_lost_here(host,
                Some(m.channel),
                format!("{who} had deleted a message here just before the server failed, and that deletion was lost. The app of its sender sent it again, so it shows here. It is marked, and so is any other like it. Delete it again if it should go."),
            );
        }
        host.keep(self, Keep::State);
    }

    /// A moderator deleted message `id` of `channel` at the hub the log names.
    pub(crate) fn deletion_landed(&mut self, host: &mut DivergenceHost<'_>, channel: Id, id: u64) {
        let stay = self.log_stay();
        let there = Some(stay.clone());
        let same = |g: &Gone| (g.channel, g.id) == (channel, id) && g.stay == there;
        let gone = self.unsettled.gone.iter().find(|g| same(g));
        let of = gone.and_then(|g| <[u8; 16]>::try_from(g.message_ref.as_slice()).ok());
        let of = of.or_else(|| self.reference_at(&host.view(), channel, id, &stay));
        self.unsettled.gone.retain(|g| !same(g));
        if let Some(of) = of {
            // Nor does it go again from here.
            let me = host.identity();
            let is_it = |t: &Queued| t.deletes.is_empty() && message_ref(&me, &t.send_id) == of;
            host.drop_queued(self, channel, is_it);
            host.sent_mut()
                .retain(|t| t.channel != channel || t.stay() == stay || !is_it(&t.text));
            let queued = host.queues().get(&channel).into_iter();
            let mut queued = queued.flatten();
            if queued.any(|o| matches!(o, Outgoing::Text(t) if is_it(t))) {
                // It is with the server already.
                self.unsettled.gone.push(Gone {
                    channel,
                    id,
                    message_ref: of.to_vec(),
                    stay: there.clone(),
                    held: true,
                    ..Default::default()
                });
            }
        } else {
            // It may be one that waits here to go again, by the number it had.
            let again = self.unsettled.again.iter();
            let again = again.filter(|a| (a.channel, a.id) == (channel, id));
            let again: BTreeSet<Vec<u8>> = again.map(|a| a.send_id.clone()).collect();
            let is_it = |t: &Queued| again.contains(&t.send_id[..]);
            let queued = host.queues().get(&channel).into_iter();
            let queued = queued.flatten().filter_map(|o| match o {
                Outgoing::Text(t) if is_it(t) => Some(t.clone()),
                _ => None,
            });
            let queued: Vec<Queued> = queued.collect();
            host.drop_queued(self, channel, is_it);
            for text in queued {
                if !host.is_queued(&text.send_id) {
                    host.unsent(self, channel, &text, UNSURE);
                }
            }
        }
        self.unsettled.to_delete.retain(|g| !same(g));
        let again = |c: &Change| {
            matches!(c, Change::DeleteMessage(d) if d.channel == channel
                && d.message_id == id.to_be_bytes())
        };
        // Another member's app was first.
        host.changes_mut()
            .retain(|a| a.made.is_some() || !again(&a.change));
        for b in &mut self.sent_before {
            if b.channel == channel && b.stay == there {
                b.ids.retain(|&of| of != id);
            }
        }
    }

    /// The hub has no message `id` in `channel` to delete: it is gone, and
    /// stays so should its sender's app send it again.
    pub(crate) fn nothing_to_delete(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        id: u64,
    ) {
        let here = Some(self.here(&host.view()));
        self.unsettled.gone.retain_mut(|g| {
            let same = (g.channel, g.id) == (channel, id) && g.stay == here;
            g.again &= !same;
            !same || !g.message_ref.is_empty()
        });
        host.sent_mut()
            .retain(|t| (t.channel, t.id) != (channel, id) || Some(t.stay()) != here);
        self.own_deleted(host, channel, |of| of == id);
        host.event(Event::MessageDeleted { channel, id });
        host.keep(self, Keep::State);
    }

    /// The hub has not all of the messages the deletion `text` names, and
    /// deleted none: each goes alone, and what isn't there alone is gone.
    pub(crate) fn nothing_deleted(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        text: &Queued,
    ) {
        host.done_with(self, channel, text);
        if let [(id, _)] = text.deletes[..] {
            return self.nothing_to_delete(host, channel, id);
        }
        for named in &text.deletes {
            let now = host.now_ms();
            host.delete_message(self, channel, &[*named], text.thread, text.signing, now);
        }
    }

    /// This member deleted its messages `ids` of `channel` at this hub.
    pub(crate) fn own_deleted(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        ids: impl Fn(u64) -> bool,
    ) {
        let here = Some(self.here(&host.view()));
        for b in &mut self.sent_before {
            if b.channel == channel && b.stay == here {
                b.ids.retain(|&id| !ids(id));
            }
        }
    }

    /// Notes moderators' deletions in `entries` of a log that lost to a
    /// failover: `held` by this device's own, which held `moves`, or carried
    /// over by another member's, which this one only tells of.
    pub(crate) fn note_lost_deletions(
        &mut self,
        host: &mut DivergenceHost<'_>,
        entries: &[Signed],
        moves: &[Move],
        held: bool,
    ) {
        for entry in entries {
            let Ok((e, author)) = moose_core::community::open_entry(entry) else {
                continue;
            };
            let Some((channel, id)) = e.change.as_ref().and_then(deleted_by) else {
                continue;
            };
            let stay = stay_at(moves, e.sequence);
            let mut to_delete = self.unsettled.to_delete.iter_mut();
            let same = |g: &&mut Gone| {
                (g.channel, g.id) == (channel, id) && g.stay.as_ref() == Some(&stay)
            };
            if let Some(known) = to_delete.find(same) {
                known.untold = false;
                continue;
            }
            let of = match held {
                true => self.reference_then(&host.view(), channel, id, &stay),
                false => self.reference_at(&host.view(), channel, id, &stay),
            };
            let message_ref = of.map_or_else(Vec::new, |of| of.to_vec());
            let done = |g: &Gone| {
                let named = !message_ref.is_empty() && g.message_ref == message_ref;
                let same = named || g.again && (g.channel, g.id) == (channel, id);
                g.id != 0 && same && (g.held || !held)
            };
            if self.unsettled.gone.iter().any(done) {
                continue;
            }
            self.unsettled.to_delete.push(Gone {
                channel,
                id,
                message_ref,
                by: author.to_vec(),
                again: false,
                stay: Some(stay),
                held,
                untold: false,
            });
        }
        let me = host.identity();
        trim_gone(&mut self.unsettled.to_delete, &me);
    }

    /// Which of the entries that `entry`, about to be taken into the log,
    /// carries over from the side that lost don't count here
    /// ([`Community::passed_over`]).
    pub(crate) fn passed_over(
        &self,
        view: &DivergenceView<'_>,
        entry: &pb::CommunityEntry,
    ) -> Vec<Signed> {
        let (Some(Change::LostBranch(carried)), Some(c)) = (&entry.change, &view.community_field())
        else {
            return Vec::new();
        };
        c.passed_over(&carried.entries, entry.created_at)
    }

    /// `entries` were carried over, which the log lost to its latest failover,
    /// and `passed_over` of them don't count.
    pub(crate) fn lost_were_carried(
        &mut self,
        host: &mut DivergenceHost<'_>,
        entries: &[Signed],
        passed_over: &[Signed],
    ) {
        let mut moves = self.moves(&host.view());
        let latest = moves.iter().rposition(|m| m.failover);
        moves.truncate(latest.unwrap_or(0));
        self.note_lost_deletions(host, entries, &moves, false);
        let by_hand = entries.iter().filter(|e| goes_by_hand(e));
        let ended = |lost: &&Signed| {
            let open = |e: &Signed| {
                let entry = decode_entry(e)?;
                Some((PublicKey::from_bytes(&entry.author).ok()?, entry.change?))
            };
            let after = entries.iter().skip_while(|e| e != lost).skip(1);
            open(lost).is_some_and(|(author, change)| {
                let mut after = after.filter_map(open);
                after.any(|(by, later)| undoes(&later, &by, &change, &author))
            })
        };
        let passed_over = passed_over.iter().filter(|e| !ended(e) && !goes_by_hand(e));
        self.lost_carried
            .extend(by_hand.chain(passed_over).cloned());
        self.given_before = None;
        if !host.fetching_entries() {
            self.looks_for_given(host);
        }
    }

    /// Looks through the log for what had been given back before an earlier
    /// server failed and doesn't count here, unless it was since the last part
    /// of a lost side came.
    pub(crate) fn looks_for_given(&mut self, host: &mut DivergenceHost<'_>) {
        let Some(c) = host
            .community_field()
            .as_ref()
            .filter(|_| self.given_before.is_none())
        else {
            return;
        };
        let given = c.given_before(host.log());
        if !given.is_empty() {
            host.event(Event::CommunityChanged);
        }
        self.given_before = Some(given);
    }

    /// Of those, what is still so and this member may give, each said once: by
    /// whom, and the change that gives it, if one does.
    pub(super) fn may_give(
        &self,
        view: &DivergenceView<'_>,
    ) -> Vec<(Vec<u8>, PublicKey, Given, Option<Change>)> {
        let Some(c) = view.community_field().as_ref() else {
            return Vec::new();
        };
        let mut all: Vec<(Vec<u8>, PublicKey, Given, Option<Change>)> = Vec::new();
        // Said of the last who gave it.
        for (signed, given) in self.given_before.iter().flatten().rev() {
            let id = given_id(signed);
            let now = decode_entry(signed).and_then(|entry| {
                let by = PublicKey::from_bytes(&entry.author).ok()?;
                Some((by, c.lacks_given(&entry.change?, &by)?))
            });
            let Some((by, now)) = now.filter(|_| !self.unsettled.told.contains(&id)) else {
                continue;
            };
            let may = |change: &Change| self.takes(view, &mut c.clone(), change);
            let (given, change) = match (given, now) {
                (Given::Unban(_), Given::Unban(who)) => {
                    let member = who.to_vec();
                    let change = Change::Unban(pb::Unban { member });
                    if !may(&change) {
                        continue;
                    }
                    (Given::Unban(who), Some(change))
                }
                (Given::Join(_), Given::Join(who)) => {
                    let mine = c.base_permissions(&view.identity());
                    if !mine.contains(Permissions::KICK_MEMBERS) {
                        continue;
                    }
                    (Given::Join(who), None)
                }
                (Given::Roles(_, gave), Given::Roles(who, lacks)) => {
                    let Some(member) = c.members.get(&who) else {
                        continue;
                    };
                    let with = |more: &BTreeSet<Id>| {
                        Change::SetMemberRoles(pb::SetMemberRoles {
                            member: who.to_vec(),
                            roles: member.roles.union(more).copied().collect(),
                        })
                    };
                    let mut roles: BTreeSet<Id> = gave.intersection(&lacks).copied().collect();
                    roles.retain(|role| may(&with(&[*role].into())));
                    if roles.is_empty() {
                        continue;
                    }
                    let change = with(&roles);
                    (Given::Roles(who, roles), Some(change))
                }
                _ => continue,
            };
            if !all.iter().any(|(_, _, said, _)| *said == given) {
                all.push((id, by, given, change));
            }
        }
        all
    }

    /// [`Engine::left_open`] for those.
    pub(super) fn given_open(&self, view: &DivergenceView<'_>) -> Vec<LeftOpen> {
        let shown = view.shown_community();
        let role = |id: &Id| Some((*id, shown.as_ref()?.roles.get(id)?.name.clone()));
        let open = |(id, by, given, _): (Vec<u8>, PublicKey, Given, Option<Change>)| {
            let (what, who, roles) = match &given {
                Given::Unban(who) => (Taking::Ban, who, Vec::new()),
                Given::Join(who) => (Taking::Member, who, Vec::new()),
                Given::Roles(who, roles) => {
                    (Taking::Roles, who, roles.iter().filter_map(role).collect())
                }
            };
            let called = |key: &PublicKey| (*key != view.identity()).then(|| self.who(view, key));
            let names: Vec<&str> = roles.iter().map(|(_, name)| name.as_str()).collect();
            let text = given_text(what, called(who).as_deref(), called(&by).as_deref(), &names);
            LeftOpen {
                id,
                way: WayIn::Given,
                by: view
                    .community_field()
                    .as_ref()
                    .map_or(by, |c| c.now_known_as(&by)),
                by_name: self.who(view, &by),
                takes: None,
                gives: Some(Takes {
                    what,
                    member: Some((*who, self.who(view, who))),
                    roles,
                    ..Takes::default()
                }),
                let_in_again: false,
                text,
            }
        };
        self.may_give(view).into_iter().map(open).collect()
    }

    /// Every message moderators deleted, as the log held here says, by
    /// channel and id: but for numbers that a failover may have given to
    /// another message since.
    pub fn deleted_by_log(&self, view: &DivergenceView<'_>) -> Vec<(Id, u64)> {
        let failovers = self.failovers(view);
        let deleted = view.log().iter().filter_map(|entry| {
            let entry = decode_entry(entry)?;
            let (channel, id) = deleted_by(entry.change.as_ref()?)?;
            let u = &self.unsettled;
            let stands = u.stands_since(&failovers, entry.sequence, id);
            stands.then_some((channel, id))
        });
        deleted.collect()
    }

    /// What the number of `gone` names now.
    pub(super) fn place_of(&self, view: &DivergenceView<'_>, gone: &Gone) -> Place {
        let (u, id) = (&self.unsettled, gone.id);
        let stay = gone.stay.clone().unwrap_or_default();
        if stay == self.here(view) {
            return Place::Stands;
        }
        if let Some(at) = u.at(&stay) {
            let of = <[u8; 16]>::try_from(gone.message_ref.as_slice()).ok();
            return u.place(gone.channel, at, id, of.map(Name::Ref));
        }
        // Heard of once all was settled.
        let known = follow(&self.moves(view), &stay).is_some();
        if known && u.stands_since(&self.failovers(view), stay.since, id) {
            Place::Stands
        } else {
            Place::Unknown
        }
    }

    /// Settles those deletions in `channel`: a message the hub has is hidden
    /// here and deleted again, one it lacks is hidden and deleted should its
    /// sender's app send it again.
    pub(super) fn settle_deletions(&mut self, host: &mut DivergenceHost<'_>, channel: Id) {
        let (these, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.unsettled.to_delete)
            .into_iter()
            .partition(|g| g.channel == channel);
        self.unsettled.to_delete = others;
        let gone = std::mem::take(&mut self.unsettled.gone);
        let (back, gone): (Vec<_>, Vec<_>) = gone.into_iter().partition(|g| {
            let of = <[u8; 16]>::try_from(g.message_ref.as_slice());
            self.may_be_back(&host.view(), g, channel)
                && of.is_ok_and(|of| self.number_here(&host.view(), channel, of).is_some())
        });
        self.unsettled.gone = gone;
        let these = these.into_iter().chain(back);
        let here = self.here(&host.view());
        // What a hub before lacked, this one may have. One that opens goes by
        // what it is ([`Engine::is_gone`]).
        let u = &self.unsettled;
        let closed = |id: &u64| match u.channels.get(&channel) {
            Some(Settling::Unread(r)) => r.rows.get(id).is_some_and(|row| row.opened.is_none()),
            _ => false,
        };
        let before = u.gone.iter().filter(|g| g.channel == channel && g.held);
        let mut before = before.filter(|g| !g.again && g.stay.as_ref() != Some(&here));
        if before.any(|g| closed(&g.id)) {
            self.tell_lost_here(host, Some(channel), DELETION_UNSURE);
        }
        self.unsettled.doubted.clear();
        let mut others = Vec::new();
        for mut gone in these {
            let (id, stay) = (gone.id, gone.stay.clone().unwrap_or_default());
            let known = <[u8; 16]>::try_from(gone.message_ref.as_slice()).ok();
            let of = known.or_else(|| self.reference_at(&host.view(), channel, id, &stay));
            gone.message_ref = of.map_or_else(Vec::new, |of| of.to_vec());
            if !gone.held {
                others.push(self.doubt_deletion(host, gone, of));
                continue;
            }
            // A thread's root takes its replies with it.
            let mut sent = std::mem::take(host.sent_mut());
            sent.retain(|t| {
                let there = t.channel == channel && t.stay() == stay;
                let named = t.id == id || t.text.thread.is_some_and(|r| r.id == id);
                let same = t.channel == channel && of == Some(host.reference_of(&t.text));
                !(there && named || same && t.stay() != here)
            });
            *host.sent_mut() = sent;
            if let Some(of) = of {
                let me = host.identity();
                host.drop_queued(self, channel, |t| {
                    t.deletes.is_empty() && message_ref(&me, &t.send_id) == of
                });
                let sent = host.sent().iter().find(|t| {
                    t.channel == channel && t.stay() == here && host.reference_of(&t.text) == of
                });
                // This device's own, sent again before this was known.
                let sent = sent.filter(|_| self.deleted_here(&host.view(), &gone));
                if let Some((id, thread)) = sent.map(|t| (t.id, t.text.thread)) {
                    let now = host.now_ms();
                    host.delete_message(self, channel, &[(id, of)], thread, Signing::Never, now);
                    continue;
                }
            }
            let there = of.and_then(|of| self.number_here(&host.view(), channel, of));
            let place = there.map_or_else(|| self.place_of(&host.view(), &gone), |_| Place::Stands);
            match place {
                Place::Stands => {
                    let id = there.unwrap_or(id);
                    if gone.message_ref.is_empty()
                        && let Some(reading) = self.unsettled.unread(channel)
                        && let Some((of, _)) = reading.rows.get(&id).and_then(|row| row.opened)
                    {
                        gone.message_ref = of.to_vec();
                    }
                    let may = self.may_delete(&host.view(), channel);
                    if !self.deleted_here(&host.view(), &gone) {
                        self.marks_still_there(host, &gone, id);
                        if may {
                            // It has to be seen to be deleted again.
                            let gone = Gone {
                                id,
                                stay: Some(here.clone()),
                                ..gone
                            };
                            self.unsettled.gone.push(gone.clone());
                            others.push((gone, Place::Stands));
                            continue;
                        }
                    }
                    host.event(Event::MessageDeleted { channel, id });
                    if !may {
                        self.tell_lost_here(host, Some(channel), DELETION_LOST);
                    }
                    self.unsettled.gone.push(Gone {
                        id,
                        stay: Some(here.clone()),
                        again: may,
                        ..gone
                    });
                }
                Place::Lost if of.is_some() => self.unsettled.gone.push(gone),
                Place::Lost => {
                    if gone.untold {
                        self.tell_lost_here(host, Some(channel), DELETION_TOO_LATE);
                    } else if !self.deleted_here(&host.view(), &gone) {
                        others.push((gone, Place::Lost));
                    }
                }
                Place::Unknown => {
                    if self.may_delete(&host.view(), channel)
                        && !self.deleted_here(&host.view(), &gone)
                    {
                        others.push((gone.clone(), Place::Unknown));
                    } else {
                        self.tell_lost_here(host, Some(channel), DELETION_UNSURE);
                    }
                    if of.is_some() {
                        self.unsettled.gone.push(gone);
                    }
                }
            }
        }
        let me = host.identity();
        trim_gone(&mut self.unsettled.gone, &me);
        self.tell_of_deletions(host, channel, &others);
        self.delete_again(host);
    }

    /// Another member's log held that a moderator deleted a message, `gone`
    /// with ref `of`, which this device never saw: it deletes and hides
    /// nothing for that. What this device sent and the hub lacks is given back
    /// rather than sent again. Gives what is to be told of it.
    pub(super) fn doubt_deletion(
        &mut self,
        host: &mut DivergenceHost<'_>,
        gone: Gone,
        of: Option<[u8; 16]>,
    ) -> (Gone, Place) {
        let channel = gone.channel;
        let sent = host.sent().iter().filter(|t| t.channel == channel);
        let sent = sent.filter(|t| {
            let there = Some(t.stay()) == gone.stay;
            let named = t.id == gone.id || t.text.thread.is_some_and(|r| r.id == gone.id);
            there && named || of == Some(host.reference_of(&t.text))
        });
        let mut doubted: Vec<[u8; 16]> = sent.map(|t| t.text.send_id).collect();
        let queued = host.queues().get(&channel).into_iter();
        doubted.extend(
            queued
                .flatten()
                .filter_map(|o| match o {
                    Outgoing::Text(t) if t.deletes.is_empty() => Some(t),
                    _ => None,
                })
                .filter(|t| of == Some(host.reference_of(t)))
                .map(|t| t.send_id),
        );
        let doubted = doubted.into_iter().map(|id| (id, MAY_BE_DELETED));
        self.unsettled.doubted.extend(doubted);
        let there = of.and_then(|of| self.number_here(&host.view(), channel, of));
        let place = there.map_or_else(|| self.place_of(&host.view(), &gone), |_| Place::Stands);
        let gone = match place {
            Place::Stands => Gone {
                id: there.unwrap_or(gone.id),
                stay: Some(self.here(&host.view())),
                ..gone
            },
            _ => gone,
        };
        if place == Place::Stands {
            self.marks_still_there(host, &gone, gone.id);
        }
        if of.is_some() {
            // Its sender's app may send it again.
            self.unsettled.gone.push(gone.clone());
        }
        (gone, place)
    }

    /// Tells whoever may delete messages of `channel` once of what `others`
    /// deleted there, and what became of those messages.
    pub(super) fn tell_of_deletions(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        others: &[(Gone, Place)],
    ) {
        // One known by its ref is marked should it come.
        let quiet = |(g, place): &&(Gone, Place)| *place != Place::Lost || g.message_ref.is_empty();
        let others: Vec<_> = others.iter().filter(quiet).collect();
        if others.is_empty() || !self.may_delete(&host.view(), channel) {
            return;
        }
        let all: Vec<&Gone> = others.iter().map(|(g, _)| g).collect();
        let who = self.names_of(&host.view(), &all);
        let n = all.len();
        let count = |of: Place| others.iter().filter(|(_, place)| *place == of).count();
        let these = |k: usize| match k {
            _ if n == 1 => "the message".to_owned(),
            _ if k == n => "all of them".to_owned(),
            k => format!("{k} of them"),
        };
        let mut said = match n {
            1 => format!(
                "{who} had deleted a message here just before the server failed, and that deletion was lost."
            ),
            n => format!(
                "{who} had deleted {n} messages here just before the server failed, and those deletions were lost."
            ),
        };
        let there = count(Place::Stands);
        if there > 0 {
            let shows = if there == 1 { "it shows" } else { "they show" };
            said += &format!(
                " The one that took over still has {}, so {shows} here, marked.",
                these(there)
            );
        }
        if count(Place::Unknown) > 0 {
            said += &format!(
                " It can't be told here whether the one that took over still has {}.",
                these(count(Place::Unknown))
            );
        }
        if count(Place::Lost) > 0 {
            said += &format!(
                " The one that took over doesn't have {}, but the app of whoever wrote it may send it again.",
                these(count(Place::Lost))
            );
        }
        said += match n {
            1 => " Delete it again if it should go.",
            _ => " Delete them again if they should go.",
        };
        self.tell_lost_here(host, Some(channel), said);
    }

    /// Who deleted `all`.
    pub(super) fn names_of(&self, view: &DivergenceView<'_>, all: &[&Gone]) -> String {
        let mut who: Vec<String> = Vec::new();
        for gone in all {
            let by = PublicKey::from_bytes(&gone.by).ok();
            let name = by.map_or_else(|| "A moderator".to_owned(), |by| self.who(view, &by));
            if !who.contains(&name) {
                who.push(name);
            }
        }
        match &who[..] {
            [one] => first(one),
            [one, two] => format!("{one} and {two}"),
            [one, two, ..] => format!("{one}, {two} and others"),
            [] => String::new(),
        }
    }

    /// The hub has the message of `gone`, which somebody else had deleted, as
    /// `id`: see [`Engine::still_there`].
    pub(super) fn marks_still_there(
        &mut self,
        host: &mut DivergenceHost<'_>,
        gone: &Gone,
        id: u64,
    ) {
        let here = self.here(&host.view());
        let mut gone = Gone {
            id,
            stay: Some(here.clone()),
            ..gone.clone()
        };
        if gone.message_ref.is_empty() {
            let known = self.reference_at(&host.view(), gone.channel, id, &here);
            gone.message_ref = known.map_or_else(Vec::new, |of| of.to_vec());
        }
        let named = |g: &Gone| !g.message_ref.is_empty() && g.message_ref == gone.message_ref;
        let same = |g: &Gone| (g.channel, g.id, &g.stay) == (gone.channel, id, &gone.stay);
        let me = host.identity();
        let all = &mut self.unsettled.still_there;
        let is_it = |g: &Gone| g.channel == gone.channel && (named(g) || same(g));
        // What this device's own log held counts before another's word.
        let held = all.iter().find(|g| g.held && is_it(g)).cloned();
        all.retain(|g| !is_it(g));
        if let Some(held) = held.filter(|_| !gone.held) {
            gone = Gone {
                by: held.by,
                held: true,
                message_ref: match held.message_ref.is_empty() {
                    true => gone.message_ref,
                    false => held.message_ref,
                },
                ..gone
            };
        }
        all.push(gone);
        trim_gone(all, &me);
        host.keep(self, Keep::State);
        host.event(Event::CommunityChanged);
    }

    /// Messages that others deleted just before the server failed, and that
    /// are there again: for whoever may delete them, until they are deleted
    /// or let be. Shown at the message, so that nobody takes it for a new one.
    pub fn still_there(&self, view: &DivergenceView<'_>) -> Vec<StillThere> {
        let here = Some(self.here(view));
        let all = self.unsettled.still_there.iter();
        all.filter(|g| self.may_delete(view, g.channel))
            .map(|g| StillThere {
                id: name_of_gone(g),
                channel: g.channel,
                message: (g.stay == here).then_some(g.id),
                reference: g.message_ref.as_slice().try_into().ok(),
                by: PublicKey::from_bytes(&g.by).ok(),
            })
            .filter(|s| s.message.is_some() || s.reference.is_some())
            .collect()
    }

    /// Ways in that others closed just before the server failed, and that
    /// stand open since, and what they had no right to take away here: for
    /// whoever may take it away, until it is, or is let be.
    pub fn left_open(&self, view: &DivergenceView<'_>) -> Vec<LeftOpen> {
        let mut given = self.given_open(view);
        if self.unsettled.left_open.is_empty() {
            return given;
        }
        let Some(c) = view.community_field().as_ref() else {
            return Vec::new();
        };
        let all = self.unsettled.left_open.iter();
        let taken = all.filter_map(|signed| {
            let entry = decode_entry(signed)?;
            let by = PublicKey::from_bytes(&entry.author).ok()?;
            let change = entry.change?;
            let way = way_in(&change).unwrap_or(WayIn::Taken);
            let again = takes_again(c, &entry_hash(signed), &change, &by, view.now())?;
            self.takes(view, &mut c.clone(), &again).then_some(())?;
            let own = self.their_app(view, c, &again, &by);
            let let_in_again = way == WayIn::Taken && c.outweighed(&change);
            let takes = (way == WayIn::Taken).then(|| self.what_it_takes(view, c, &again));
            let member = takes.as_ref().and_then(|takes| takes.member.as_ref());
            let text = match way {
                WayIn::Taken => {
                    let did = self.what_it_did(view, &c.as_now(&change))?;
                    let why = match member.filter(|_| let_in_again) {
                        Some((_, who)) => format!("{who} was let in again since"),
                        None => "no longer had the right to".to_owned(),
                    };
                    let by = first(&self.who(view, &by));
                    format!("{by} {did} just before the old server failed, but {why}.")
                }
                _ => self.was_lost(view, &change, &by, own)?,
            };
            Some(LeftOpen {
                id: entry_hash(signed)[..8].to_vec(),
                way,
                by: c.now_known_as(&by),
                by_name: self.who(view, &by),
                takes,
                gives: None,
                let_in_again,
                text: self.in_words_of_what_happened(view, text),
            })
        });
        let mut all: Vec<LeftOpen> = taken.collect();
        all.append(&mut given);
        all
    }

    /// What `again` takes, in parts.
    pub(super) fn what_it_takes(
        &self,
        view: &DivergenceView<'_>,
        c: &Community,
        again: &Change,
    ) -> Takes {
        use pb::set_overwrite::{Subject, Target};
        let shown = view.shown_community();
        let shown = shown.as_ref().map_or(c, |shown| shown);
        let member = |key: &[u8]| {
            let key = PublicKey::from_bytes(key).ok()?;
            Some((key, self.who(view, &key)))
        };
        let role = |id: Id| Some((id, shown.roles.get(&id)?.name.clone()));
        let mut takes = Takes::default();
        match again {
            Change::Kick(k) => (takes.what, takes.member) = (Taking::Member, member(&k.member)),
            Change::Ban(b) => (takes.what, takes.member) = (Taking::Ban, member(&b.member)),
            Change::Timeout(t) => {
                (takes.what, takes.member) = (Taking::Timeout, member(&t.member));
                takes.until = t.until;
            }
            Change::SetMemberRoles(s) => {
                (takes.what, takes.member) = (Taking::Roles, member(&s.member));
                let who = takes
                    .member
                    .as_ref()
                    .and_then(|(who, _)| c.members.get(who));
                let less = who.into_iter().flat_map(|m| &m.roles);
                let less = less.filter(|id| !s.roles.contains(id));
                takes.roles = less.filter_map(|id| role(*id)).collect();
            }
            Change::DeleteRole(r) => {
                takes.what = Taking::Role;
                takes.roles.extend(role(r.role));
            }
            Change::EditRole(r) => {
                takes.what = Taking::Permissions;
                takes.roles.extend(role(r.role));
                let here = c.roles.get(&r.role).map(|r| r.permissions);
                let left = Permissions::from_bits(r.permissions.unwrap_or_default());
                takes.permissions = here.unwrap_or(Permissions::NONE).minus(left);
            }
            Change::SetOverwrite(o) => {
                takes.what = Taking::Overwrite;
                let (id, name, here) = match o.target {
                    Some(Target::Channel(id)) => (
                        id,
                        shown.channels.get(&id).map(|c| c.name.clone()),
                        c.channels.get(&id).map(|there| c.overwrites_of(there)),
                    ),
                    Some(Target::Category(id)) => (
                        id,
                        shown.categories.get(&id).map(|c| c.name.clone()),
                        c.categories.get(&id).map(|c| &c.overwrites),
                    ),
                    None => return takes,
                };
                let category = matches!(o.target, Some(Target::Category(_)));
                takes.place = Some((id, name.unwrap_or_default(), category));
                let whose = match &o.subject {
                    Some(Subject::Role(id)) => {
                        takes.roles.extend(role(*id));
                        moose_core::community::Subject::Role(*id)
                    }
                    Some(Subject::Member(key)) => {
                        takes.member = member(key);
                        let Some((key, _)) = &takes.member else {
                            return takes;
                        };
                        moose_core::community::Subject::Member(*key)
                    }
                    None => return takes,
                };
                let here = here.and_then(|all| all.get(&whose)).copied();
                let here = here.unwrap_or_default();
                let allowed = here.allow.minus(Permissions::from_bits(o.allow));
                let denied = Permissions::from_bits(o.deny).minus(here.deny);
                takes.permissions = allowed.union(denied);
            }
            _ => {}
        }
        takes
    }

    /// Whether `by`'s own app makes `change` again by itself: not where they
    /// are gone, or may not any more.
    pub(super) fn their_app(
        &self,
        view: &DivergenceView<'_>,
        c: &Community,
        change: &Change,
        by: &PublicKey,
    ) -> &'static str {
        // A leave goes again as one, whoever may remove members.
        let leaves = matches!(change, Change::Kick(k) if k.member == by.as_bytes());
        match c.is_member(by) && (leaves || c.takes_from(by, change, view.next_time(c))) {
            true => "Their own app does it again once it is back.",
            false => "",
        }
    }

    /// The person has done again what [`Engine::left_open`] names `id`: only
    /// what it took away, whatever else that change did. As
    /// [`Engine::change`].
    pub fn take_again(&mut self, host: &mut DivergenceHost<'_>, id: &[u8], now_ms: u64) -> bool {
        let Some(c) = &host.community_field() else {
            return false;
        };
        let mut all = self.unsettled.left_open.iter();
        let Some(signed) = all.find(|signed| entry_hash(signed)[..8] == *id) else {
            let mut given = self.may_give(&host.view()).into_iter();
            let change = given.find(|(of, ..)| of == id).and_then(|given| given.3);
            return change.is_some_and(|change| host.changed(self, change, now_ms));
        };
        let entry = decode_entry(signed);
        let again = entry.and_then(|entry| {
            let by = PublicKey::from_bytes(&entry.author).ok()?;
            takes_again(c, &entry_hash(signed), &entry.change?, &by, host.now())
        });
        again.is_some_and(|again| host.changed(self, again, now_ms))
    }

    /// The person leaves what [`Engine::left_open`] or
    /// [`Engine::still_there`] names `id` as it is.
    pub fn let_be(&mut self, host: &mut DivergenceHost<'_>, id: &[u8]) {
        let given = self.given_before.iter().flatten();
        let given = given.map(|(signed, _)| given_id(signed));
        let given: Vec<_> = given.filter(|of| of == id).collect();
        let u = &mut self.unsettled;
        u.told.extend(given);
        u.left_open.retain(|signed| entry_hash(signed)[..8] != *id);
        u.still_there.retain(|g| name_of_gone(g) != id);
        // Nor is it marked again should it come once more.
        let me = host.identity();
        let mine = |g: &Gone| g.held && g.by == me.as_bytes();
        u.gone
            .retain(|g| g.id == 0 || mine(g) || name_of_gone(g) != id);
        host.keep(self, Keep::State);
        host.event(Event::CommunityChanged);
    }

    /// `change` by `by` landed: what it settles of those isn't shown again,
    /// should it be undone later.
    pub(crate) fn settles_what_was_left(
        &mut self,
        host: &mut DivergenceHost<'_>,
        change: &Change,
        by: &PublicKey,
    ) {
        let u = &self.unsettled;
        if u.left_open.is_empty() && u.still_there.is_empty() && u.for_rights.is_empty() {
            return;
        }
        if gives_rights(change) && !host.fetching_entries() {
            self.looks_again_with_rights(host);
        }
        let here = Some(self.here(&host.view()));
        let u = &mut self.unsettled;
        if let Some((channel, id)) = deleted_by(change) {
            u.still_there
                .retain(|g| (g.channel, g.id, &g.stay) != (channel, id, &here));
        }
        let c = host.community_field().as_ref();
        u.left_open.retain(|signed| {
            let Some(entry) = decode_entry(signed) else {
                return false;
            };
            let author = PublicKey::from_bytes(&entry.author).ok();
            let (Some(author), Some(lost), Some(c)) = (author, entry.change, c) else {
                return false;
            };
            let again = takes_again(c, &entry_hash(signed), &lost, &author, host.now());
            let (lost, author) = (c.as_now(&lost), c.now_known_as(&author));
            again.is_some() && !undoes(change, by, &lost, &author)
        });
    }

    /// What this member had no right to make again is looked at anew: they
    /// may have it now.
    pub(super) fn looks_again_with_rights(&mut self, host: &mut DivergenceHost<'_>) {
        let entries = std::mem::take(&mut self.unsettled.for_rights);
        if entries.is_empty() {
            return;
        }
        let named = |signed: &Signed| entry_hash(signed)[..8].to_vec();
        let these: BTreeSet<Vec<u8>> = entries.iter().map(named).collect();
        self.unsettled.told.retain(|hash| !these.contains(hash));
        self.lost_carried.extend(entries);
        self.make_lost_changes_again(host);
    }

    pub(super) fn may_delete(&self, view: &DivergenceView<'_>, channel: Id) -> bool {
        let me = view.identity();
        view.community_field().as_ref().is_some_and(|c| {
            c.channel_permissions(&me, channel, view.now())
                .contains(Permissions::MANAGE_MESSAGES)
        })
    }

    /// Submits those deletions, until the log shows them.
    pub(super) fn delete_again(&mut self, host: &mut DivergenceHost<'_>) {
        let again: Vec<_> = {
            let gone = self.unsettled.gone.iter().filter(|g| g.again);
            gone.map(|g| (g.channel, g.id, g.message_ref.as_slice().try_into().ok()))
                .collect()
        };
        for (channel, id, of) in again {
            let change = Change::DeleteMessage(pb::DeleteMessage {
                channel,
                message_id: id.to_be_bytes().to_vec(),
            });
            let asked = host.changes().iter().chain(host.submitted());
            if self.may_delete(&host.view(), channel) && !{ asked }.any(|a| a.change == change) {
                host.changes_mut().push_back(Asked {
                    of,
                    ..change.into()
                });
            }
        }
    }

    // -- Finding where the copy ended -----------------------------------------

    /// The log is as new as the hub's, and says in which stay this device is:
    /// the hub may be the one it was at before a failover, come back.
    pub(crate) fn settling_starts(&mut self, host: &mut DivergenceHost<'_>) {
        if host.fetching_entries() {
            return;
        }
        let since = self.log_stay().since;
        if *self.stay.get_or_insert(since) != since {
            self.moved_from(host, &self.here(&host.view()));
        }
        self.hear_what_the_hub_says(host);
        let unread = self.unsettled.channels.iter();
        let unread = unread.filter(|(_, s)| matches!(s, Settling::Unread(_)));
        if self.unsettled.left.is_empty() {
            // The hub before counts after all, and all its numbers.
            for channel in unread.map(|(&id, _)| id).collect::<Vec<_>>() {
                self.settle_deletions(host, channel);
                self.tell_copied(host, channel, Some(ALL), false);
            }
        }
        self.delete_again(host);
        self.make_lost_changes_again(host);
        self.looks_again_with_rights(host);
        self.settle_taken_over(host);
    }

    /// How far the copies went since each hub was left, where the one that
    /// counts says so of every failover since.
    pub(super) fn hear_what_the_hub_says(&mut self, host: &mut DivergenceHost<'_>) {
        if self.unsettled.left.is_empty() {
            return;
        }
        let failovers = self.failovers(&host.view());
        let u = &mut self.unsettled;
        for l in &mut u.left {
            let since = failovers.iter().filter(|&&from| from >= l.way.from);
            let said: Option<Vec<u64>> = since.map(|from| u.said.get(from).copied()).collect();
            let least = said.map(|said| said.into_iter().min().unwrap_or(ALL));
            l.said = match l.void {
                Some(copied) => least.zip(copied).map(|(least, copied)| least.min(copied)),
                None => least,
            };
        }
    }

    /// The newest page of `channel` was read, all there is (`whole`) or not,
    /// or can't be (`refused`).
    pub(crate) fn newest_was_read(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        refused: bool,
        whole: bool,
    ) {
        host.channels_mut()
            .entry(channel)
            .or_default()
            .set_whole(whole);
        if let Some(reading) = self.unsettled.unread(channel) {
            (reading.begun, reading.refused) = (true, refused);
            (reading.whole, reading.asking) = (whole, reading.asking && !refused);
            self.settle_taken_over(host);
        }
        self.make_lost_changes_again(host);
        host.submit_next(self);
    }

    /// The numbers in question in `channel`: the stay that gave each, and what
    /// it names there; and whether each is looked up wherever it lies, since a
    /// copy may lack one below its newest. What is too old to go again isn't.
    pub(super) fn numbers_in_question(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
    ) -> Vec<(usize, u64, Option<Name>, bool)> {
        let u = &self.unsettled;
        let mut all = Vec::new();
        let named = |at: usize, text: &Queued, always: bool| {
            let named = named_by(text).into_iter();
            named.map(move |(id, name)| (at, id, Some(name), always))
        };
        for t in view.sent().iter().filter(|t| t.channel == channel) {
            if let Some(at) = u.at(&t.stay()) {
                let new = self.is_recent(view, t);
                all.push((at, t.id, Some(Name::Ref(view.reference_of(&t.text))), new));
                let edit = Some(t.text.edited_in).filter(|&edit| edit != 0);
                all.extend(edit.map(|edit| (at, edit, None, new)));
                all.extend(named(at, &t.text, new));
            }
        }
        let waiting = u.waiting_of();
        let queued = view.queues().get(&channel).into_iter();
        for o in queued.flatten() {
            if let Outgoing::Text(t) = o
                && let Some(&at) = waiting.get(&t.send_id)
            {
                all.extend(named(at, t, true));
            }
        }
        for g in u.to_delete.iter().filter(|g| g.channel == channel) {
            let of = <[u8; 16]>::try_from(g.message_ref.as_slice()).ok();
            let at = g.stay.as_ref().and_then(|stay| u.at(stay));
            all.extend(at.map(|at| (at, g.id, of.map(Name::Ref), true)));
        }
        // A hub before lacked these; this one may have them again.
        let last = u.left.len().checked_sub(1);
        for g in u.gone.iter().filter(|g| self.may_be_back(view, g, channel)) {
            let of = <[u8; 16]>::try_from(g.message_ref.as_slice()).ok();
            all.extend(last.map(|at| (at, g.id, of.map(Name::Ref), true)));
        }
        // A reply this member deleted is seen by nobody here who doesn't open
        // its thread.
        let me = view.identity();
        let own = |d: &&DeletedByAuthor| d.channel == channel && d.by == me.as_bytes();
        for d in self.deleted_lately.iter().filter(own) {
            let of = <[u8; 16]>::try_from(d.message_ref.as_slice()).ok();
            let at = d.stay.as_ref().and_then(|stay| u.at(stay));
            let at = at.filter(|&at| d.at > u.left[at].through());
            all.extend(at.map(|at| (at, d.message_id, of.map(Name::Ref), true)));
        }
        for b in self.sent_before.iter().filter(|b| b.channel == channel) {
            if let Some(at) = b.stay.as_ref().and_then(|stay| u.at(stay)) {
                all.extend(b.ids.iter().map(|&id| (at, id, None, false)));
            }
        }
        all
    }

    /// Whether the text `t` is new enough to go again by itself.
    pub(super) fn is_recent(&self, view: &DivergenceView<'_>, t: &SentText) -> bool {
        t.taken_at == 0 || view.now().saturating_sub(t.taken_at) <= SENDS_AGAIN_SECONDS
    }

    /// What is still to be looked at in `channel` before it is settled.
    pub(super) fn next_question(&self, view: &DivergenceView<'_>, channel: Id) -> Option<Ask> {
        let u = &self.unsettled;
        let Some(Settling::Unread(reading)) = u.channels.get(&channel) else {
            return None;
        };
        let asked = |ask: Ask| reading.backs.get(&ask).is_some_and(|back| back.over);
        if reading.blocks.len() < BLOCKS {
            let numbers = self.numbers_in_question(view, channel).into_iter();
            let open = numbers.filter(|&(at, id, _, always)| {
                let looked = reading.rows.contains_key(&id) || reading.looked_up(id);
                !looked && (always || id > u.left[at].through())
            });
            // This device's own first, should there be too many.
            let own = |id: u64| view.sent().iter().any(|t| t.id == id);
            if let Some((_, id)) = open.map(|(_, id, ..)| (own(id), id)).max() {
                return Some(Ask::Block(id - id % BLOCK));
            }
        }
        let known = reading.newest != 0 && Some(reading.newest) <= u.shown_through();
        let known = known || reading.whole || asked(Ask::Copied);
        if !known && !u.left.is_empty() && u.last_before(reading).is_none() {
            return Some(Ask::Copied);
        }
        // Later changes of what a lost or waiting one changes.
        let lost = view.sent().iter().filter(|t| t.channel == channel);
        let lost = lost.filter_map(|t| {
            let at = u.at(&t.stay())?;
            let name = Name::Ref(view.reference_of(&t.text));
            let stands = u.place(channel, at, t.id, Some(name)) == Place::Stands;
            (!stands).then_some((at, &t.text))
        });
        let waiting = u.waiting_of();
        let queued = view.queues().get(&channel).into_iter();
        let queued = queued.flatten().filter_map(|o| match o {
            Outgoing::Text(t) => Some((*waiting.get(&t.send_id)?, t)),
            _ => None,
        });
        let changes = lost
            .chain(queued)
            .filter(|(_, t)| names(&t.content).is_some());
        let mut threads = changes.filter_map(|(at, t)| match t.thread {
            None => Some(0),
            Some(root) => {
                let name = Some(Name::Hash(root.hash));
                let there = u.place(channel, at, root.id, name) == Place::Stands;
                there.then_some(root.id)
            }
        });
        let since = threads.find(|&t| !(asked(Ask::Since(t)) || t == 0 && reading.whole));
        since.map(Ask::Since)
    }

    pub(super) fn look(&mut self, host: &mut DivergenceHost<'_>, channel: Id, ask: Ask) {
        let Some(reading) = self.unsettled.unread(channel) else {
            return;
        };
        reading.asking = true;
        let begins = match ask {
            Ask::Copied if reading.newest != 0 => reading.newest + 1,
            _ => 0,
        };
        let before = reading.backs.get(&ask).map_or(begins, |back| back.before);
        let mut history = pb::GetHistory {
            channel,
            before,
            limit: BACK_PAGE,
            control: pb::ControlRows::Without.into(),
            ..Default::default()
        };
        match ask {
            Ask::Block(first) => {
                history.ids = (first.max(1)..first + BLOCK).collect();
                history.limit = MAX_PINS as u32;
            }
            Ask::Since(thread) => history.thread = thread,
            Ask::Copied => {}
        }
        let pending = Pending::Numbers { channel, ask };
        host.request(self, pending, Request::GetHistory(history));
    }

    /// The answer to [`Engine::look`], only for what the record needs: the
    /// app hears of these messages as it reads the channel.
    pub(crate) fn numbers_looked_at(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        ask: Ask,
        page: &[pb::StoredMessage],
    ) {
        let me = host.identity();
        for m in page.iter().filter(|m| m.deleted_hash.is_empty()) {
            let opened = {
                let group = host.slot_of(channel).and_then(|slot| host.group_mut(slot));
                let opened = group.and_then(|g| g.open_history(&m.envelope, m.epoch).ok());
                opened.filter(|o| o.channel == channel)
            };
            self.unsettled.read(m, opened.as_ref(), &me, host.log());
        }
        let last = self.unsettled.left.iter().map(|l| l.way.signed_at).max();
        let there = match self.unsettled.channels.get(&channel) {
            Some(Settling::Unread(reading)) => self.unsettled.last_before(reading).is_some(),
            _ => false,
        };
        let oldest = page.iter().map(|m| m.id).min();
        let Some(reading) = self.unsettled.unread(channel) else {
            return;
        };
        reading.asking = false;
        let found = match ask {
            Ask::Block(first) => {
                reading.blocks.insert(first);
                return self.settle_taken_over(host);
            }
            Ask::Copied => there,
            Ask::Since(_) => {
                let before = |m: &pb::StoredMessage| last.is_none_or(|last| m.server_time <= last);
                page.iter().any(before)
            }
        };
        let back = reading.backs.entry(ask).or_default();
        back.pages += 1;
        back.before = oldest.unwrap_or(0);
        let more = !found && page.len() >= BACK_PAGE as usize;
        back.cut = more && back.pages >= PAGES;
        back.over = !more || back.cut;
        self.settle_taken_over(host);
    }

    // -- Settling -------------------------------------------------------------

    pub(super) fn tell_copied(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        id: Option<u64>,
        refused: bool,
    ) {
        match id {
            Some(id) => {
                let told = Settling::Told(id);
                self.unsettled.channels.insert(channel, told);
            }
            None => {
                self.unsettled.channels.remove(&channel);
            }
        }
        host.event(Event::CopiedThrough {
            channel,
            id,
            refused,
        });
    }

    /// Goes on with what is to be looked at, and settles what is known. Where
    /// the hub doesn't say how far its copy went, any channel may show that it
    /// went further, so they are settled together once all are that can be.
    pub(crate) fn settle_taken_over(&mut self, host: &mut DivergenceHost<'_>) {
        if !host.signed_in() || host.fetching_entries() {
            return;
        }
        self.settle_late_deletions(host);
        if self.unsettled.left.is_empty() {
            return;
        }
        let apart = self.unsettled.said_through().is_some();
        let (mut done, mut unsure, mut busy, mut waits) = (Vec::new(), Vec::new(), false, false);
        let unread = self.unsettled.channels.iter();
        let unread = unread.filter(|(_, s)| matches!(s, Settling::Unread(_)));
        for channel in unread.map(|(&channel, _)| channel).collect::<Vec<_>>() {
            let ch = host.channels().get(&channel);
            let (ready, deletions) =
                ch.map_or((false, false), |c| (c.ready(), c.asking_deletions()));
            let reads = host.reads_texts(channel);
            let Some(reading) = self.unsettled.unread(channel) else {
                continue;
            };
            if !reads || reading.refused {
                done.push(channel);
            } else if !reading.begun {
                (busy, waits) = (busy || ready, waits || !ready);
            } else if reading.asking || deletions {
                busy = true;
            } else if let Some(ask) = self.next_question(&host.view(), channel) {
                self.look(host, channel, ask);
                busy = true;
            } else if self.is_unsure(&host.view(), channel) {
                unsure.push(channel);
            } else {
                done.push(channel);
            }
        }
        if busy && !apart {
            return;
        }
        if (waits || !unsure.is_empty()) && !self.unsettled.waited {
            // Keys may still come.
            let until = host.now_ms() + NOT_READY_MS;
            self.unsettled.waited =
                host.now_ms() >= *self.unsettled.wait_until.get_or_insert(until);
        }
        if self.unsettled.waited {
            self.unsettled.wait_until = None;
            done.append(&mut unsure);
        } else if !apart && (waits || !unsure.is_empty()) {
            return;
        }
        if done.is_empty() {
            return;
        }
        for channel in done {
            self.settle_channel(host, channel);
        }
        self.settled(host);
        self.make_lost_changes_again(host);
        host.keep(self, Keep::State);
        host.submit_next(self);
    }

    /// Whether a key still to come may tell more of what is in question.
    pub(super) fn is_unsure(&self, view: &DivergenceView<'_>, channel: Id) -> bool {
        let u = &self.unsettled;
        let Some(Settling::Unread(reading)) = u.channels.get(&channel) else {
            return false;
        };
        let closed = |id: u64| {
            reading
                .rows
                .get(&id)
                .is_some_and(|row| row.opened.is_none())
        };
        let numbers = self.numbers_in_question(view, channel).into_iter();
        { numbers }.any(|(at, id, name, _)| {
            let place = u.place(channel, at, id, name);
            (place == Place::Unknown && closed(id)) || (place == Place::Lost && reading.hides(id))
        })
    }

    pub(crate) fn settling_tick(&mut self, host: &mut DivergenceHost<'_>) {
        let due = |at: u64| host.now_ms() >= at;
        if self.unsettled.wait_until.is_some_and(due) {
            // Whatever it finds, the wait is over: one left standing would
            // have the app called without end.
            (self.unsettled.wait_until, self.unsettled.waited) = (None, true);
            self.settle_taken_over(host);
        }
    }

    /// Deletions another member carried over after their channel was settled.
    pub(super) fn settle_late_deletions(&mut self, host: &mut DivergenceHost<'_>) {
        let late = self.unsettled.to_delete.iter().map(|g| g.channel);
        let late: BTreeSet<Id> = late.filter(|c| !self.unsettled.holds(*c)).collect();
        if late.is_empty() {
            return;
        }
        for channel in late {
            self.settle_deletions(host, channel);
        }
        host.keep(self, Keep::State);
        host.submit_next(self);
    }

    /// Nothing is left to look at: the hubs before are done with.
    pub(super) fn settled(&mut self, host: &mut DivergenceHost<'_>) {
        let failovers = self.failovers(&host.view());
        let u = &mut self.unsettled;
        if (u.channels.values()).any(|s| matches!(s, Settling::Unread(_))) {
            return;
        }
        for from in failovers {
            // One an app from before the record settled says nothing.
            if u.left
                .iter()
                .any(|l| l.void.is_none() && l.way.from <= from)
            {
                let copied = u.end(from).unwrap_or(0);
                u.ends.insert(from, copied);
            }
        }
        u.left.clear();
        while u.ends.len() > ENDS_KEPT {
            u.ends.pop_first();
        }
    }

    /// Settles `channel` by what is known of it now. Each of this device's
    /// texts that the hub lacks goes again, once, by the id it had. What was
    /// meant to be gone by now stays gone; what may have been deleted since,
    /// or can't go again as it was, is given back to the person, as is what
    /// waits for a message the hub lacks or that can't be told from another.
    pub(super) fn settle_channel(&mut self, host: &mut DivergenceHost<'_>, channel: Id) {
        // Deletions by number alone, which what this device sent may be.
        let unnamed = self.unsettled.to_delete.iter();
        let unnamed = unnamed.filter(|g| g.channel == channel && g.message_ref.is_empty());
        let unnamed = unnamed.map(|g| {
            let stay = g.stay.clone().unwrap_or_default();
            Deleted {
                id: g.id,
                after: stay.since + 1,
                stay,
                logged: false,
                held: g.held,
            }
        });
        let unnamed = unnamed.collect();
        self.settle_deletions(host, channel);
        // Its messages were meant to be gone.
        if self.was_deleted(&host.view(), channel) {
            host.sent_mut().retain(|t| t.channel != channel);
        } else {
            let (own, any) = self.deletion_was_lost(&host.view(), channel);
            let before = |t: &SentText, at: Option<u64>| {
                t.channel == channel && t.taken_at != 0 && Some(t.taken_at) <= at
            };
            host.sent_mut().retain(|t| !before(t, own));
            let doubted = host.sent().iter().filter(|t| before(t, any));
            let doubted = doubted.map(|t| (t.text.send_id, CHANNEL_WAS_DELETED));
            self.unsettled.doubted.extend(doubted.collect::<Vec<_>>());
        }
        self.only_last_changes(host, channel);
        let dropped = self.what_the_hub_lacks(host, channel, unnamed);
        self.numbers_go_on(host, channel);
        let mut told = Told::default();
        let again = self.sends_again(host, channel, dropped, &mut told);
        self.sort_outbox(host, channel, again, &mut told);
        if told.quote {
            self.tell_lost_here(host, Some(channel), QUOTE_LOST);
        }
        if told.reactions {
            self.tell_lost_here(host, Some(channel), REACTIONS_LOST);
        }
        let reading = self.unsettled.unread(channel);
        let refused = reading.as_ref().is_some_and(|r| r.refused);
        let back = reading.and_then(|r| r.backs.remove(&Ask::Copied));
        let cut = back.is_some_and(|back| back.cut);
        // Others' messages here may have been copied further than those of the
        // channels that could be read.
        let unknown = refused || cut || !host.reads_texts(channel);
        let shown = self.unsettled.shown_through().filter(|_| !unknown);
        let shared = shown.or(self.unsettled.said_through());
        self.tell_copied(host, channel, shared, refused);
        host.sync_channel(self, channel);
    }

    /// Lets go of this device's edits and reactions that a later one of its
    /// own of the same message took the place of.
    pub(super) fn only_last_changes(&mut self, host: &mut DivergenceHost<'_>, channel: Id) {
        let waiting = host.queues().get(&channel).into_iter();
        let waiting = waiting.flatten().filter_map(|o| match o {
            Outgoing::Text(t) => names(&t.content),
            _ => None,
        });
        let mut later: BTreeSet<Named> = waiting.collect();
        let mut last = Vec::new();
        for t in std::mem::take(host.sent_mut()).into_iter().rev() {
            let named = names(&t.text.content).filter(|_| t.channel == channel);
            if named.is_none_or(|named| later.insert(named)) {
                last.push(t);
            }
        }
        *host.sent_mut() = last.into_iter().rev().collect();
    }

    /// Takes this device's texts that the hub lacks from the noted ones, and
    /// has the others go by the hub's name. `deleted`: numbers a moderator
    /// deleted by what a failover lost.
    pub(super) fn what_the_hub_lacks(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        mut deleted: Vec<Deleted>,
    ) -> Vec<Dropped> {
        let (hub, space) = (host.server_name().to_owned(), host.space());
        let since = self.stay.unwrap_or(0);
        let closed = !host.reads_texts(channel);
        let (mut dropped, mut kept) = (Vec::new(), VecDeque::new());
        let lost = self.own_texts_lost(&host.view(), channel);
        let mut unknown_words = Vec::new();
        for mut t in std::mem::take(host.sent_mut()) {
            let u = &self.unsettled;
            let at = u.at(&t.stay()).filter(|_| t.channel == channel);
            let (Some(at), Some(Settling::Unread(reading))) = (at, u.channels.get(&channel)) else {
                kept.push_back(t);
                continue;
            };
            let name = Name::Ref(host.reference_of(&t.text));
            let looked = reading.looked_up(t.id) || reading.rows.contains_key(&t.id);
            // The copy of a server that failed 15 minutes later or more held
            // what is older, where nothing can be looked up.
            let long_ago =
                !looked && t.taken_at != 0 && t.taken_at + 30 * 60 < u.left[at].way.signed_at;
            let stands = u.place(channel, at, t.id, Some(name)) == Place::Stands || long_ago;
            // An edit it says may be lost all the same, or be another device's
            // that this one hasn't heard of.
            let has = |edit| u.place(channel, at, edit, None) == Place::Stands;
            let mut known = !stands || t.takes_back(has) || reading.begins_again(&mut t);
            if let Some((id, edit)) = reading.latest_edit(&t).filter(|_| stands) {
                t.takes(id, edit);
                known = true;
            }
            if !known {
                // What it says there isn't known.
                unknown_words.push(t);
            } else if stands
                && !long_ago
                && self.names_a_lost_one(&host.view(), channel, at, &t.text, reading, &lost)
            {
                // It is of nothing here. Under its send id the hub has it.
                dropped.push(Dropped {
                    anew: true,
                    doubtful: false,
                    text: t,
                    hub: at,
                });
            } else if stands {
                (t.hub, t.space, t.since) = (hub.clone(), space, since);
                kept.push_back(t);
            } else {
                // It goes again with its newest words.
                t.earlier.clear();
                // The hub knows one it has by its send id: only what may have
                // been deleted there since is in doubt.
                let said = u.left[at].said.is_some_and(|said| t.id <= said);
                let unknown = !looked && !reading.refused && !said;
                dropped.push(Dropped {
                    anew: false,
                    doubtful: closed || unknown || reading.hides(t.id),
                    text: t,
                    hub: at,
                });
            }
        }
        *host.sent_mut() = kept;
        for t in unknown_words {
            self.sent_long_before(host, &t);
        }
        if dropped.is_empty() {
            return dropped;
        }
        // A copy may have had one, and a moderator deleted it there.
        let moves = self.moves(&host.view());
        let logged = host.log().iter().filter_map(decode_entry).filter_map(|e| {
            let (of, id) = deleted_by(e.change.as_ref()?)?;
            (of == channel).then(|| Deleted {
                id,
                after: e.sequence,
                stay: numbered_at(&moves, e.sequence),
                logged: true,
                held: true,
            })
        });
        deleted.extend(logged);
        dropped.retain_mut(|d| {
            let left = &self.unsettled.left[d.hub];
            let of = host.reference_of(&d.text.text);
            let mut gone = false;
            for deletion in deleted.iter().filter(|x| x.id == d.text.id) {
                let (after, held) = (deletion.after, deletion.held);
                // Until that server failed the number was this text's own. A
                // side that lost may have had a stay of the same name.
                let own = deletion.stay == left.stay && (!deletion.logged || after < left.way.from);
                if !own && after <= left.way.from {
                    continue;
                }
                let there = match own {
                    true => Some(of),
                    false => self.reference_at(&host.view(), channel, deletion.id, &deletion.stay),
                };
                match there {
                    Some(there) if there != of => {}
                    // The number may have been given anew by then.
                    None if deletion.id > left.through() || held => d.doubtful = true,
                    _ if held => gone = true,
                    _ => {
                        let id = d.text.text.send_id;
                        self.unsettled.doubted.insert(id, MAY_BE_DELETED);
                    }
                }
            }
            !gone
        });
        dropped
    }

    /// The refs of this device's texts in `channel` that the hub lacks.
    pub(super) fn own_texts_lost(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
    ) -> BTreeSet<[u8; 16]> {
        let own = view.sent().iter().filter(|t| t.channel == channel);
        let lost = own.filter_map(|t| {
            let (at, of) = (self.unsettled.at(&t.stay())?, view.reference_of(&t.text));
            let place = self.unsettled.place(channel, at, t.id, Some(Name::Ref(of)));
            (place == Place::Lost).then_some(of)
        });
        lost.collect()
    }

    /// Whether `text`, which the hub has, is a change of a message or an answer
    /// in a thread that has lost its number there: nobody sees it so. `lost`:
    /// this device's own that go again.
    pub(super) fn names_a_lost_one(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        at: usize,
        text: &Queued,
        reading: &Reading,
        lost: &BTreeSet<[u8; 16]>,
    ) -> bool {
        let thread = text.thread.is_some();
        if !text.deletes.is_empty() || names(&text.content).is_none() && !thread {
            return false;
        }
        // Not there, it may as well be older than what is kept.
        let kept = view
            .community_field()
            .as_ref()
            .is_some_and(|c| c.retention_days == 0);
        let kept = kept && text.lasting.after == 0;
        let left = &self.unsettled.left[at];
        named_by(text).into_iter().any(|(id, name)| {
            let again = match name {
                Name::Ref(of) => lost.contains(&of) || reading.number_of(of).is_some(),
                Name::Hash(_) => false,
            };
            let another = reading.rows.contains_key(&id) || id > left.through();
            let place = self.unsettled.place(channel, at, id, Some(name));
            // A reply says its own words without the one it quotes.
            let counts = thread || matches!(name, Name::Ref(_));
            counts && place == Place::Lost && (again || another || kept)
        })
    }

    /// Has the deletions heard and the texts noted by number alone go by the
    /// hub's name, and says how many of those it lacks.
    pub(super) fn numbers_go_on(&mut self, host: &mut DivergenceHost<'_>, channel: Id) {
        let here = Some(self.here(&host.view()));
        let me = host.identity();
        let (mut there, mut unsure) = (Vec::new(), false);
        let u = &mut self.unsettled;
        for mut d in std::mem::take(&mut self.deleted_lately) {
            let at = d.stay.as_ref().and_then(|stay| u.at(stay));
            match at.filter(|_| d.channel == channel) {
                Some(at) if d.at > u.left[at].through() => {
                    if let Some(Settling::Unread(reading)) = u.channels.get(&channel)
                        && d.by == me.as_bytes()
                        && let Ok(of) = <[u8; 16]>::try_from(&d.message_ref[..])
                    {
                        // One this device has no key for goes by its number.
                        let name = Some(Name::Ref(of));
                        let by_number = || {
                            let id = d.message_id;
                            let place = u.place(channel, at, id, name);
                            let is_there = reading.rows.contains_key(&id);
                            unsure |= is_there && place == Place::Unknown;
                            (is_there && place == Place::Stands).then_some(id)
                        };
                        let id = reading.number_of(of).or_else(by_number);
                        there.extend(id.map(|id| (id, of)));
                    }
                    u.gone.push(Gone {
                        channel,
                        message_ref: d.message_ref,
                        by: d.by,
                        ..Default::default()
                    });
                }
                Some(_) => {
                    d.stay = here.clone();
                    self.deleted_lately.push_back(d);
                }
                None => self.deleted_lately.push_back(d),
            }
        }
        trim_gone(&mut u.gone, &me);
        let (mut lost, mut unknown) = (0, 0);
        for b in &mut self.sent_before {
            let at = b.stay.as_ref().and_then(|stay| u.at(stay));
            let Some(at) = at.filter(|_| b.channel == channel) else {
                continue;
            };
            b.ids.retain(|&id| {
                let place = u.place(channel, at, id, None);
                lost += usize::from(place == Place::Lost);
                unknown += usize::from(place == Place::Unknown);
                place == Place::Stands
            });
            b.stay = here.clone();
        }
        self.sent_before.retain(|b| !b.ids.is_empty());
        if unsure {
            self.tell_lost_here(host, Some(channel), OWN_DELETION_UNSURE);
        }
        // Deleted on one of this member's devices, and the hub doesn't know.
        for named in there {
            let now = host.now_ms();
            host.delete_message(self, channel, &[named], None, Signing::Never, now);
        }
        let what = |n: usize| match n {
            1 => "a message or change".to_owned(),
            _ => format!("{n} messages or changes"),
        };
        if lost > 0 {
            let what = what(lost);
            self.tell_lost_here(host,
                Some(channel),
                format!("The server that took over doesn't have {what} you sent before the other one failed. This device no longer has the text to send again."),
            );
        }
        if unknown > 0 {
            let what = what(unknown);
            self.tell_lost_here(host,
                Some(channel),
                format!("It can't be told here whether the server that took over has {what} you sent before the other one failed. Look whether anything is missing."),
            );
        }
    }

    /// Of `dropped`, what goes again; the rest is over or given back.
    pub(super) fn sends_again(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        mut dropped: Vec<Dropped>,
        told: &mut Told,
    ) -> Vec<Queued> {
        let me = host.identity().to_vec();
        // A text whose deletion waits, or was lost with it, stays gone.
        let named = |t: &Queued| t.deletes.iter().map(|(_, of)| *of).collect::<Vec<_>>();
        let queued = host.queues().get(&channel).into_iter();
        let queued = queued.flatten().filter_map(|o| match o {
            Outgoing::Text(t) => Some(t),
            _ => None,
        });
        let queued: Vec<&Queued> = queued.collect();
        let waiting: BTreeSet<[u8; 16]> = queued.iter().map(|t| t.send_id).collect();
        let lost = dropped.iter().map(|d| &d.text.text);
        let mut deleted: BTreeSet<[u8; 16]> =
            queued.into_iter().chain(lost).flat_map(named).collect();
        let gone = self.unsettled.gone.iter();
        let gone = gone.filter(|g| g.id != 0 && g.held || g.id == 0 && g.by == me);
        deleted.extend(gone.filter_map(|g| <[u8; 16]>::try_from(&g.message_ref[..]).ok()));
        let days = host
            .community_field()
            .as_ref()
            .map_or(0, |c| c.retention_days);
        let head = host
            .community_field()
            .as_ref()
            .map_or(0, |c| c.head_sequence);
        let mut again: Vec<Queued> = Vec::new();
        self.edits_go_along(host, channel, &mut dropped, &waiting);
        for Dropped {
            text: t,
            hub,
            doubtful,
            anew,
        } in dropped
        {
            let mut text = t.text.clone();
            let kept = t.taken_at.saturating_add(u64::from(days) * 86_400);
            let began = text.began(t.taken_at);
            let until = began.saturating_add(text.lasting.after.into());
            let timed = text.lasting.after != 0;
            let over = (timed && began != 0 && host.now() >= until)
                || (days != 0 && t.taken_at != 0 && host.now() >= kept);
            if over || deleted.contains(&host.reference_of(&text)) {
                continue;
            }
            if waiting.contains(&text.send_id) {
                continue;
            }
            let old = !self.is_recent(&host.view(), &t);
            let deletes = !text.deletes.is_empty();
            let doubted = self.unsettled.doubted.get(&text.send_id).copied();
            let doubtful = doubtful || doubted.is_some();
            let why = doubted.unwrap_or(if doubtful { UNSURE } else { LOST });
            let changes = names(&text.content).is_some();
            match self.repoint(&host.view(), channel, hub, Some(t.id), &mut text, told) {
                Goes::Yes if changes => {
                    let why = if doubtful { UNSURE } else { EDIT_LOST };
                    self.not_again(host, channel, &text, why, told);
                    continue;
                }
                Goes::Yes => {}
                Goes::Over(there) => {
                    if let Some(id) = there {
                        host.note_sent_at(self, channel, id, &text, t.taken_at);
                    }
                    continue;
                }
                Goes::No(why) => {
                    if !self.reacts_to_a_deleted_one(&host.view(), channel, &text) {
                        self.not_again(host, channel, &text, why, told);
                    }
                    continue;
                }
            }
            if text.says_nothing() {
                continue;
            }
            if (old || doubtful) && !deletes {
                host.unsent(self, channel, &text, why);
                continue;
            }
            let first = [t.text.queued_at, t.taken_at];
            let first = first.into_iter().filter(|&at| at != 0).min();
            if let Some(pb::content::Kind::Text(body)) = &mut text.content.kind {
                if body.first_sent_at == 0 {
                    body.first_sent_at = first.unwrap_or(0);
                }
                // Its files went with the server.
                let files = !body.attachments.is_empty();
                // So did a version's, which is nothing without them.
                let version = body.library_version.is_some() || body.library_addition.is_some();
                if version || body.body.is_empty() && files {
                    host.unsent(self, channel, &text, LOST);
                    continue;
                }
                body.attachments.clear();
                if timed {
                    // It keeps the time it began with.
                    text.lasting.since = began.max(1);
                    if text.stays(host.now()).is_none() {
                        host.unsent(self, channel, &text, TIME_LEFT);
                        continue;
                    }
                }
                if files {
                    self.tell_lost_here(host, Some(channel), FILES_LOST);
                }
            }
            if anew {
                text.send_id = random_bytes();
            }
            text.secrets.clear();
            // The hub may have it all the same.
            text.tried = true;
            text.tried_at = head;
            text.pay = crate::Pay::first(text.signing);
            let stay = self.unsettled.left[hub].stay.clone();
            self.knows_number(host, channel, t.id, text.send_id, stay);
            again.push(text);
        }
        again
    }

    /// A text of `dropped` says what this device's edits made of it, lost with
    /// it or waiting still, whether it goes again or is given back. Not one
    /// that is `waiting` itself.
    pub(super) fn edits_go_along(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        dropped: &mut Vec<Dropped>,
        waiting: &BTreeSet<[u8; 16]>,
    ) {
        let known = self.unsettled.waiting_of();
        let (mut edits, mut rest) = (Vec::new(), Vec::new());
        for d in std::mem::take(dropped) {
            match d.text.text.edits() {
                Some(_) => edits.push(d),
                None => rest.push(d),
            }
        }
        *dropped = rest;
        for d in edits {
            if !self.edit_goes_along(&host.view(), dropped, &d.text.text, waiting) {
                dropped.push(d);
            }
        }
        let queue = host.queues_mut().entry(channel).or_default();
        for o in std::mem::take(queue) {
            if let Outgoing::Text(text) = &o
                && known.contains_key(&text.send_id)
                && self.edit_goes_along(&host.view(), dropped, text, waiting)
            {
                host.done_with(self, channel, text);
                continue;
            }
            host.queues_mut().entry(channel).or_default().push_back(o);
        }
    }

    /// Whether `asked` is an edit of a text in `texts`, which now says so.
    pub(super) fn edit_goes_along(
        &self,
        view: &DivergenceView<'_>,
        texts: &mut [Dropped],
        asked: &Queued,
        waiting: &BTreeSet<[u8; 16]>,
    ) -> bool {
        let Some((_, of)) = asked.edits() else {
            return false;
        };
        let mut texts = texts.iter_mut().map(|d| &mut d.text.text);
        let said = texts.find(|t| view.reference_of(t) == of && !waiting.contains(&t.send_id));
        let (Some(said), Some(pb::content::Kind::Edit(edit))) = (said, &asked.content.kind) else {
            return false;
        };
        let text = matches!(said.content.kind, Some(pb::content::Kind::Text(_)));
        if text {
            said.takes_edit(edit);
        }
        text
    }

    /// Whether `text` is a reaction to a message of this member's that they
    /// deleted, and that isn't there. Another's word for one of theirs shows
    /// nothing while the message isn't there to tell whose it was.
    pub(super) fn reacts_to_a_deleted_one(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        text: &Queued,
    ) -> bool {
        let Some((of, emoji)) = names(&text.content) else {
            return false;
        };
        let me = view.identity();
        let lately = self.deleted_lately.iter().map(|d| (&d.by, &d.message_ref));
        let gone = self.unsettled.gone.iter().filter(|g| g.id == 0);
        let said = lately.chain(gone.map(|g| (&g.by, &g.message_ref)));
        let mut said = said.filter(|(by, _)| *by == me.as_bytes()).map(|(_, r)| r);
        !emoji.is_empty() && said.any(|r| *r == of) && self.number_here(view, channel, of).is_none()
    }

    /// `text` doesn't go again: it is given back, or if it is a reaction,
    /// told of with the others.
    pub(super) fn not_again(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        text: &Queued,
        why: &str,
        told: &mut Told,
    ) {
        use pb::content::Kind;
        if let Some(Kind::Reaction(_) | Kind::PollVote(_)) = &text.content.kind {
            told.reactions = true;
        } else {
            host.unsent(self, channel, text, why);
        }
    }

    /// Keeps in mind which of this device's texts had number `id` in `stay`,
    /// though it is no longer among those sent there.
    pub(super) fn knows_number(
        &mut self,
        _host: &mut DivergenceHost<'_>,
        channel: Id,
        id: u64,
        send_id: [u8; 16],
        stay: Stay,
    ) {
        self.unsettled.again.push_back(SentAgain {
            channel,
            id,
            send_id: send_id.to_vec(),
            stay: Some(stay),
        });
        while self.unsettled.again.len() > AGAIN_KEPT {
            self.unsettled.again.pop_front();
        }
    }

    /// A moderator deletes message `id` of `channel`: where it is this
    /// device's own, the deletion may be lost to a failover and the text come
    /// again from another of the member's devices.
    pub(crate) fn own_one_goes(&mut self, host: &mut DivergenceHost<'_>, channel: Id, id: u64) {
        let stay = self.log_stay();
        let mut sent = host.sent().iter();
        let own = sent.find(|t| t.channel == channel && t.id == id && t.stay() == stay);
        if let Some(send_id) = own.map(|t| t.text.send_id) {
            self.knows_number(host, channel, id, send_id, stay);
        }
    }

    /// Puts `again` before what waits in `channel`, and has what was queued
    /// at a hub before go to the messages it was for, or gives it back.
    pub(super) fn sort_outbox(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        again: Vec<Queued>,
        told: &mut Told,
    ) {
        let known = self.unsettled.waiting_of();
        let queue = host.queues_mut().entry(channel).or_default();
        let waiting = std::mem::take(queue);
        // One that asks for keys may be with the server, and stays first.
        let (mut first, mut outbox) = (VecDeque::new(), VecDeque::new());
        for o in waiting {
            let mut text = match o {
                Outgoing::Text(text) => text,
                Outgoing::Pins(_) => {
                    outbox.push_back(o);
                    continue;
                }
                Outgoing::Control(_) | Outgoing::NamesKey => {
                    first.push_back(o);
                    continue;
                }
            };
            let Some(&hub) = known.get(&text.send_id) else {
                // Queued since: it names messages of this hub.
                outbox.push_back(Outgoing::Text(text));
                continue;
            };
            if let Some(why) = self.unsettled.doubted.get(&text.send_id) {
                host.give_up_text(self, channel, &text, *why);
                continue;
            }
            match self.repoint(&host.view(), channel, hub, None, &mut text, told) {
                Goes::Yes => outbox.push_back(Outgoing::Text(text)),
                Goes::Over(there) => {
                    if let Some(id) = there {
                        host.note_sent_at(self, channel, id, &text, host.now());
                    }
                    host.done_with(self, channel, &text);
                }
                Goes::No(why) => {
                    host.give_up(self, channel, &text);
                    self.not_again(host, channel, &text, why, told);
                }
            }
        }
        first.extend(again.into_iter().map(Outgoing::Text));
        first.append(&mut outbox);
        first.append(host.queues_mut().entry(channel).or_default());
        *host.queues_mut().entry(channel).or_default() = first;
    }

    /// Has `text`, made at the hub `at`, name only messages the hub that
    /// counts now is known to hold. A reply goes without the message it
    /// answers. `sent_as`: the number the hub `at` gave it, if it did.
    pub(super) fn repoint(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        at: usize,
        sent_as: Option<u64>,
        text: &mut Queued,
        told: &mut Told,
    ) -> Goes {
        let u = &self.unsettled;
        let place = |id: u64, name: Name| u.place(channel, at, id, Some(name));
        let no = |place: Place| match place {
            Place::Unknown => Goes::No(UNSURE),
            _ => Goes::No(LOST),
        };
        if !text.deletes.is_empty() {
            let places = text
                .deletes
                .iter()
                .map(|(id, of)| place(*id, Name::Ref(*of)));
            let places: Vec<Place> = places.collect();
            if places.contains(&Place::Unknown) {
                return Goes::No(UNSURE);
            }
            let mut places = places.into_iter();
            text.deletes
                .retain(|_| places.next() == Some(Place::Stands));
            // What the hub never had needs no deletion.
            return if text.deletes.is_empty() {
                Goes::Over(None)
            } else {
                Goes::Yes
            };
        }
        if let Some(root) = text.thread {
            let root = place(root.id, Name::Hash(root.hash));
            if root != Place::Stands {
                return no(root);
            }
        }
        let thread = text.thread.map(|root| root.id);
        let other = named_by(text).into_iter();
        let other =
            { other }.find(|(id, name)| Some(*id) != thread || matches!(name, Name::Ref(_)));
        let Some((id, name)) = other else {
            return Goes::Yes;
        };
        let mut stands = place(id, name);
        // Sent again by its own device, it has another number.
        let again = match (stands, name, u.channels.get(&channel)) {
            (Place::Lost, Name::Ref(of), Some(Settling::Unread(r))) => r.number_of(of),
            _ => None,
        };
        if let Some(id) = again {
            stands = Place::Stands;
            match &mut text.content.kind {
                Some(pb::content::Kind::Edit(e)) => e.target = id,
                Some(pb::content::Kind::Reaction(r)) => r.target = id,
                Some(pb::content::Kind::PollVote(v)) => v.target = id,
                Some(pb::content::Kind::PostState(s)) => s.target = id,
                Some(pb::content::Kind::Text(t)) => t.reply_to = id.to_be_bytes().to_vec(),
                _ => {}
            }
        }
        if let Some(pb::content::Kind::Text(t)) = &mut text.content.kind {
            if stands != Place::Stands {
                t.reply_to.clear();
                t.reply_ref.clear();
                told.quote = true;
            }
            return Goes::Yes;
        }
        if stands != Place::Stands {
            return no(stands);
        }
        let Some(Settling::Unread(reading)) = u.channels.get(&channel) else {
            return Goes::Yes;
        };
        if let Some((id, row)) = reading.latest(text) {
            let own = row.is(Name::Ref(view.reference_of(text))) == Some(true);
            let says = row.says.as_ref();
            if own || says.is_some_and(|says| says_the_same(says, &text.content)) {
                // Whichever device sent that one: the next hub may lack it.
                return Goes::Over(row.change.is_some().then_some(id));
            }
            let copied = row.before(u.left[at].way) == Some(true);
            if row.change.is_some() && (!copied || sent_as.is_some_and(|of| id > of)) {
                return Goes::No(EDIT_OLDER);
            }
        }
        let since = reading.backs.get(&Ask::Since(thread.unwrap_or(0)));
        if since.is_some_and(|back| back.cut) || reading.refused {
            return Goes::No(UNSURE);
        }
        Goes::Yes
    }

    /// The person is told that `text`, an edit or a reaction, was lost.
    pub(crate) fn change_was_lost(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Id,
        text: &Queued,
    ) {
        let mut told = Told::default();
        self.not_again(host, channel, text, EDIT_LOST, &mut told);
        if told.reactions {
            self.tell_lost_here(host, Some(channel), REACTIONS_LOST);
        }
    }

    /// Notes the number of a text that `Engine::sent` has no more room for.
    pub(crate) fn sent_long_before(&mut self, _host: &mut DivergenceHost<'_>, t: &SentText) {
        let stay = Some(t.stay());
        let of = |b: &&mut SentBefore| b.channel == t.channel && b.stay == stay;
        match self.sent_before.iter_mut().find(of) {
            Some(before) => before.ids.push(t.id),
            None => self.sent_before.push(SentBefore {
                channel: t.channel,
                stay: stay.clone(),
                ids: vec![t.id],
            }),
        }
        let kept: usize = self.sent_before.iter().map(|b| b.ids.len()).sum();
        if kept > NUMBERS_KEPT {
            let first = |b: &&mut SentBefore| b.ids.first().copied().unwrap_or(0);
            if let Some(oldest) = self.sent_before.iter_mut().min_by_key(first) {
                oldest.ids.remove(0);
            }
            self.sent_before.retain(|b| !b.ids.is_empty());
        }
    }

    // -- What the losing side of a split took away ----------------------------

    /// Has what the lost sides took away hold here too, where no entry
    /// carries it over ([`goes_by_hand`], and all that was lost to a failover
    /// before the latest): each removal and each end of a way in that this
    /// member made, as this device's own log held it, is made again until the
    /// log shows it. Only what undid it later, in what was lost or in the log
    /// since, stands before it, and that is said: so whoever was banned and
    /// unbanned again, both lost, ends as not banned.
    ///
    /// What others made is never signed here by itself: when it was made is
    /// their own word, and they may have lost the right to it since. Their
    /// apps make it again; whoever may do it too is told what it was, and
    /// decides. Of what another member carried over only they are told.
    pub(crate) fn make_lost_changes_again(&mut self, host: &mut DivergenceHost<'_>) {
        let held = std::mem::take(&mut self.lost_before).into_iter();
        let carried = std::mem::take(&mut self.lost_carried).into_iter();
        let lost = held.map(|e| (e, true)).chain(carried.map(|e| (e, false)));
        let lost: Vec<(Signed, bool)> = lost.collect();
        host.names_in_lost(self, lost.iter().map(|(signed, _)| signed));
        let Some(mut c) = host.community_field().clone().filter(|_| !lost.is_empty()) else {
            return;
        };
        let moves = self.moves(&host.view());
        let open = |signed: &Signed| {
            let (entry, author) = moose_core::community::open_entry(signed).ok()?;
            Some((entry.sequence, entry.created_at, entry.change?, author))
        };
        // This device's own may have been carried over too.
        let mut known = BTreeSet::new();
        let lost = lost.into_iter();
        let mut lost: Vec<_> = lost
            .filter(|(signed, _)| known.insert(entry_hash(signed)))
            .filter_map(|(signed, held)| {
                let (at, made, change, author) = open(&signed)?;
                let made = made_at(&moves, at, made);
                Some(((at, made, change, author), signed, held))
            })
            .collect();
        lost.sort_by_key(|((at, made, ..), ..)| (*made, *at));
        // Decided anew below, by what was written there meanwhile.
        host.changes_mut()
            .retain(|a| a.made.is_some() || !matches!(a.change, Change::DeleteChannel(_)));
        let first = lost.iter().map(|((at, ..), ..)| *at).min().unwrap_or(0);
        let first = usize::try_from(first).unwrap_or(usize::MAX);
        let since: Vec<_> = host.log().iter().skip(first).filter_map(open).collect();
        let me = host.identity();
        let (mut over, mut left_out, mut rights) = (false, false, false);
        let (mut told, mut left_open, mut for_rights) = (Vec::new(), Vec::new(), Vec::new());
        for (i, ((at, made, change, author), signed, held)) in lost.iter().enumerate() {
            if let Some((channel, id)) = deleted_by(change) {
                let mut to_delete = self.unsettled.to_delete.iter_mut();
                let same = |g: &&mut Gone| g.held && (g.channel, g.id) == (channel, id);
                if let Some(gone) = to_delete.find(same).filter(|_| *held) {
                    gone.untold = true;
                }
                continue;
            }
            let hash = entry_hash(signed)[..8].to_vec();
            if self.unsettled.told.contains(&hash) {
                continue;
            }
            let later = lost[i + 1..].iter().map(|(later, ..)| later);
            let later = later.chain(since.iter().filter(|later| later.1 >= *made));
            let later: Vec<_> = later.collect();
            let changes: Vec<&Change> = later.iter().map(|(_, _, change, _)| change).collect();
            let mine = *held && *author == me;
            let again = match change {
                Change::DeleteChannel(d) if mine => {
                    self.deletes_channel_again(&host.view(), &c, d.channel, *made)
                }
                Change::DeleteChannel(d) if !c.channels.contains_key(&d.channel) => Again::Over,
                Change::DeleteChannel(_) => Again::Make(change.clone()),
                _ => match taken_away(&c, change, author, host.now()) {
                    Some(Change::Kick(_)) if mine && matches!(change, Change::Leave(_)) => {
                        Again::Make(change.clone())
                    }
                    Some(change) => Again::Make(change),
                    None => Again::Over,
                },
            };
            let ends = |(_, _, later, by): &(u64, u64, Change, PublicKey)| {
                undoes(later, by, change, author)
            };
            // Passed over by the log itself, which no joining since decides.
            let recent = moves.iter().rev().find(|m| m.failover && m.to.since <= *at);
            let recent = recent
                .is_some_and(|m| host.now() < m.signed_at.saturating_add(CARRIED_TOLD_SECONDS));
            let passed_over = !*held && !goes_by_hand(signed);
            let joins = |later: &Change| matches!(later, Change::Join(_));
            let undone =
                { later.iter() }.any(|later| ends(later) && !(passed_over && joins(&later.2)));
            if passed_over && !undone {
                self.unsettled.told.push_back(hash);
                let takes = || takes_again(&c, &entry_hash(signed), change, author, host.now());
                match change {
                    _ if !recent => {}
                    Change::Unban(_) | Change::Join(_) => {
                        told.extend(self.stays_out(&host.view(), &c, change, author));
                    }
                    _ if takes().is_some() => {
                        left_open.push(signed.clone());
                    }
                    _ => {}
                }
                continue;
            }
            let again = match again {
                Again::Over => again,
                _ if undone => {
                    over |= *held;
                    Again::Over
                }
                Again::Make(change) if mine => match self.takes(&host.view(), &mut c, &change) {
                    true => Again::Make(change),
                    false => match change {
                        Change::DeleteChannel(d) => {
                            Again::Tell(self.channel_is_back(&host.view(), d.channel))
                        }
                        _ => {
                            left_out = true;
                            Again::Over
                        }
                    },
                },
                _ => again,
            };
            if mine && matches!(again, Again::Make(_) | Again::Waits) {
                self.lost_before.push(signed.clone());
                let asked = host.changes().iter().chain(host.submitted());
                if let Again::Make(again) = again
                    && !{ asked }.any(|a| a.change == again)
                {
                    host.changes_mut().push_back(again.into());
                }
                continue;
            }
            // Said once, as nothing of it is left to make here.
            self.unsettled.told.push_back(hash);
            let may = |change: &Change| self.takes(&host.view(), &mut c.clone(), change);
            let mut lacks_right = false;
            match again {
                Again::Tell(what) if *held || recent && self.may_manage(&host.view(), &c) => {
                    told.push(what)
                }
                Again::Tell(_) => lacks_right = true,
                Again::Make(again) => {
                    let may = may(&again);
                    left_out |= *held && !may;
                    if !(*held || recent) {
                    } else if way_in(change).is_some() {
                        // Listed for whoever may close it.
                        if !self.unsettled.left_open.contains(signed) {
                            left_open.push(signed.clone());
                        }
                    } else if may {
                        let own = self.their_app(&host.view(), &c, &again, author);
                        told.extend(self.was_lost(&host.view(), change, author, own));
                    } else {
                        lacks_right = true;
                    }
                }
                _ => {}
            }
            if undone || !(*held || recent) {
                continue;
            }
            let mut said = false;
            if let Change::SetCommunity(s) = change {
                let settings = settings_lost(&c, s, &changes, &self.who(&host.view(), author));
                if *held || self.may_manage(&host.view(), &c) {
                    said = !settings.is_empty();
                    told.extend(settings);
                } else {
                    lacks_right |= !settings.is_empty();
                }
            }
            if !holds_rights(&c, change, author) {
                match may(change)
                    .then(|| self.was_lost(&host.view(), change, author, ""))
                    .flatten()
                {
                    Some(what) => told.push(what),
                    None => {
                        rights |= *held && !said;
                        lacks_right = true;
                    }
                }
            }
            if lacks_right && recent {
                for_rights.push(signed.clone());
            }
        }
        for_rights.append(&mut self.unsettled.for_rights);
        for_rights.truncate(LEFT_OPEN_KEPT);
        self.unsettled.for_rights = for_rights;
        if !left_open.is_empty() {
            self.unsettled.left_open.append(&mut left_open);
            trim_open(&mut self.unsettled.left_open, &me);
            host.event(Event::CommunityChanged);
        }
        while self.unsettled.told.len() > TOLD_KEPT {
            self.unsettled.told.pop_front();
        }
        let all = [
            (over, REMOVAL_OVER),
            (left_out, REMOVAL_LOST),
            (rights, RIGHTS_LOST),
            (told.len() > TOLD_AT_ONCE, MORE_LOST),
        ];
        for (_, what) in all.into_iter().filter(|(told, _)| *told) {
            self.tell_lost_here(host, None, what);
        }
        for what in told.into_iter().take(TOLD_AT_ONCE) {
            self.tell_lost_here(host, None, what);
        }
        host.keep(self, Keep::State);
    }

    /// What was lost to a failover: the app keeps each until it was read, as
    /// many come at once and none comes twice.
    pub(super) fn tell_lost_here(
        &mut self,
        host: &mut DivergenceHost<'_>,
        channel: Option<Id>,
        message: impl Into<String>,
    ) {
        let mut message = message.into();
        let shown = channel.and_then(|id| {
            let c = host.shown_community().filter(|c| !c.is_conversation())?;
            Some(c.channels.get(&id)?.name.clone())
        });
        if let Some(name) = shown {
            message = format!("In {name}: {message}");
        }
        let message = self.in_words_of_what_happened(&host.view(), message);
        host.event(Event::ChangeLost { message });
    }

    /// Whether `c` takes `change` by this member next, which it then holds.
    pub(crate) fn takes(
        &self,
        view: &DivergenceView<'_>,
        c: &mut Community,
        change: &Change,
    ) -> bool {
        let entry = moose_core::community::sign_entry(
            view.signing_key(),
            c.head_sequence + 1,
            Some(c.head_hash),
            view.next_time(c),
            change.clone(),
        );
        let taken = c.check_new(&entry);
        taken.and_then(|()| c.apply(&entry).map(|_| ())).is_ok()
    }

    pub(super) fn may_manage(&self, view: &DivergenceView<'_>, c: &Community) -> bool {
        let mine = c.base_permissions(&view.identity());
        mine.contains(Permissions::MANAGE_SERVER)
    }

    /// Somebody was let in again just before the server failed, by whoever may
    /// not do that here any more, or though they were out by something else too:
    /// said to those who may let them in.
    pub(crate) fn stays_out(
        &self,
        view: &DivergenceView<'_>,
        c: &Community,
        change: &Change,
        author: &PublicKey,
    ) -> Option<String> {
        let mine = c.base_permissions(&view.identity());
        let (who, may) = match &c.as_now(change) {
            Change::Join(_) => (c.now_known_as(author), Permissions::KICK_MEMBERS),
            Change::Unban(u) => (
                PublicKey::from_bytes(&u.member).ok()?,
                Permissions::BAN_MEMBERS,
            ),
            _ => return None,
        };
        (mine.contains(may) && !c.is_member(&who)).then(|| {
            format!(
                "{} had been let in again just before the server failed, which doesn't count here. Invite them if they should be here.",
                first(&self.who(view, &who))
            )
        })
    }

    /// What people call `member` here, with the word that says so where it isn't
    /// certain who they are.
    pub(crate) fn who(&self, view: &DivergenceView<'_>, member: &PublicKey) -> String {
        match view.shown_community() {
            Some(c) => self.who_in(view, &c, member),
            None if *member == view.identity() => "You".to_owned(),
            None => GONE.to_owned(),
        }
    }

    /// The same, of the record `shown`, its names opened: a nickname, or else what
    /// they are called ([`Engine::called`]).
    pub(crate) fn who_in(
        &self,
        view: &DivergenceView<'_>,
        shown: &Community,
        member: &PublicKey,
    ) -> String {
        if *member == view.identity() {
            return "You".to_owned();
        }
        let here = shown.members.get(member);
        let nickname = here.map(|m| m.nickname.as_str());
        let nickname = nickname.filter(|n| !matches!(*n, "" | PLACEHOLDER | OTHER_PLACEHOLDER));
        let called = view.called_in(Some(shown), member);
        let name = nickname.map(str::to_owned).or(called.name);
        let address = moose_core::member::address(member);
        let mark = address.name().get(2..8).unwrap_or_default();
        match (name, called.unsure.map(crate::Unsure::words)) {
            (Some(name), None) => name,
            (Some(name), Some(word)) => format!("{name} ({word})"),
            (None, Some(word)) => format!("{SOMEONE} ({mark}, {word})"),
            (None, None) if here.is_some() => format!("{SOMEONE} unnamed ({mark})"),
            (None, None) => GONE.to_owned(),
        }
    }

    /// Says that the lost `change` by `author` isn't so any more, by what it
    /// was; `then`: what comes of it by itself. None where it has no name.
    pub(super) fn was_lost(
        &self,
        view: &DivergenceView<'_>,
        change: &Change,
        author: &PublicKey,
        then: &str,
    ) -> Option<String> {
        let did = self.what_it_did(view, change)?;
        let who = first(&self.who(view, author));
        let then = match then {
            "" => String::new(),
            _ if *author == view.identity() => String::new(),
            then => format!(" {then}"),
        };
        Some(format!(
            "{who} {did} just before the server failed, and the one that took over doesn't know it.{then} Look whether it should be so, and do it yourself if it can't wait."
        ))
    }

    /// What is said of a failover, where the log holds none: the server went
    /// back to an older state, and the person went on with it.
    pub(super) fn in_words_of_what_happened(
        &self,
        view: &DivergenceView<'_>,
        said: String,
    ) -> String {
        if self.moves(view).iter().any(|m| m.failover) {
            return said;
        }
        let now = IN_WORDS_OF_A_RESTORE.iter();
        now.fold(said, |said, (of_a_failover, of_this)| {
            said.replace(of_a_failover, of_this)
        })
    }

    /// What `change` did, in words that follow whoever made it. None where it
    /// has no name.
    pub(super) fn what_it_did(&self, view: &DivergenceView<'_>, change: &Change) -> Option<String> {
        self.what_it_did_in(view, &view.shown_community()?, change)
    }

    /// The same, by the names in the record `c`.
    pub(super) fn what_it_did_in(
        &self,
        view: &DivergenceView<'_>,
        c: &Community,
        change: &Change,
    ) -> Option<String> {
        use pb::set_overwrite::{Subject, Target};
        let of = |key: &[u8]| {
            let key = PublicKey::from_bytes(key).ok();
            key.map_or_else(|| "somebody".to_owned(), |key| self.who_in(view, c, &key))
        };
        let channel = |id: Id| {
            let name = c.channels.get(&id).map(|c| c.name.as_str());
            format!("the channel {}", name.unwrap_or("that is gone"))
        };
        let role = |id: Id| match c.roles.get(&id) {
            Some(role) if id != 0 => format!("the role {}", role.name),
            _ => "everyone's role".to_owned(),
        };
        Some(match change {
            Change::Leave(_) => "left".to_owned(),
            Change::Kick(k) => format!("removed {}", of(&k.member)),
            Change::Ban(b) => format!("banned {}", of(&b.member)),
            Change::Timeout(t) => format!("timed out {}", of(&t.member)),
            Change::RevokeInvite(i) => {
                let hash = <[u8; 32]>::try_from(i.code_hash.as_slice()).ok();
                let invite = hash.and_then(|hash| c.invites.get(&hash))?;
                format!(
                    "ended an invite made by {}",
                    self.who(view, &invite.creator)
                )
            }
            Change::SetCommunity(s) if s.join_policy.is_some() => {
                "let people join by invite only".to_owned()
            }
            Change::SetCommunity(_) => {
                "changed how new members are checked, or the automatic moderation".to_owned()
            }
            Change::ReplicaSet(r) if r.remove.is_empty() => {
                "ended the copies on the members' own servers".to_owned()
            }
            Change::ReplicaSet(r) => format!("ended the copy on {}", r.remove.join(", ")),
            Change::DeleteChannel(d) => format!("deleted {}", channel(d.channel)),
            Change::EditChannel(e) => format!("changed {}", channel(e.channel)),
            Change::EditRole(r) => format!("took permissions from {}", role(r.role)),
            Change::DeleteRole(r) => format!("deleted {}", role(r.role)),
            Change::MoveRole(r) => format!("moved {}", role(r.role)),
            Change::SetMemberRoles(s) => format!("took roles from {}", of(&s.member)),
            Change::SetOverwrite(o) => {
                let place = match o.target {
                    Some(Target::Channel(id)) => channel(id),
                    Some(Target::Category(id)) => {
                        format!("the category {}", c.categories.get(&id)?.name)
                    }
                    None => return None,
                };
                let whose = match &o.subject {
                    Some(Subject::Role(id)) => role(*id),
                    Some(Subject::Member(m)) => of(m),
                    None => return None,
                };
                format!("changed what {whose} may do in {place}")
            }
            Change::RemoveBot(b) => format!("removed the bot {}", of(&b.bot)),
            Change::EditBot(b) => format!("changed what the bot {} may do", of(&b.bot)),
            _ => return None,
        })
    }

    /// This member's lost deletion of `channel`, made at `made`: made again only where all
    /// there is was read, and nothing of it is newer, since that would go with
    /// it.
    pub(super) fn deletes_channel_again(
        &self,
        view: &DivergenceView<'_>,
        c: &Community,
        channel: Id,
        made: u64,
    ) -> Again {
        let Some(there) = c.channels.get(&channel) else {
            return Again::Over;
        };
        let again = Change::DeleteChannel(pb::DeleteChannel { channel });
        if there.kind != ChannelKind::Text {
            return Again::Make(again);
        }
        let back = || Again::Tell(self.channel_is_back(view, channel));
        if !view.reads_texts(channel) {
            return back();
        }
        let ch = view.channels().get(&channel);
        let Some((ch, whole)) = ch.and_then(|ch| Some((ch, ch.whole()?))) else {
            return Again::Waits;
        };
        if self.unsettled.holds(channel) {
            return Again::Waits;
        }
        let writes = view
            .queues()
            .get(&channel)
            .is_some_and(|q| q.iter().any(|o| matches!(o, Outgoing::Text(_))));
        match whole && !writes && ch.written_at() <= made {
            true => Again::Make(again),
            false => back(),
        }
    }

    pub(super) fn channel_is_back(&self, view: &DivergenceView<'_>, channel: Id) -> String {
        let c = view.shown_community();
        let name = c.and_then(|c| Some(c.channels.get(&channel)?.name.clone()));
        format!(
            "The channel {} was deleted just before the server failed, and is there again. Something may have been written there since, so it isn't deleted again by itself. Delete it if it should go.",
            name.unwrap_or_default(),
        )
    }
}

impl Queued {
    fn says_nothing(&self) -> bool {
        let Some(pb::content::Kind::Text(t)) = &self.content.kind else {
            return false;
        };
        let of_library =
            t.library_item.is_some() || t.library_version.is_some() || t.library_addition.is_some();
        t.body.is_empty() && t.attachments.is_empty() && t.command.is_none() && !of_library
    }

    /// When the time it stays began, taken by a server at `taken_at`; 0 where
    /// that isn't known.
    pub(crate) fn began(&self, taken_at: u64) -> u64 {
        if self.lasting.since != 0 {
            return self.lasting.since;
        }
        let known = [self.queued_at, taken_at].into_iter().filter(|&at| at != 0);
        known.min().unwrap_or(0)
    }

    /// When its time began for this device's note of it, taken at `taken_at`.
    pub(crate) fn kept_from(&self, taken_at: u64) -> u64 {
        match self.lasting.since {
            since if since != 0 && !self.content_is_of_another() => since,
            _ => taken_at,
        }
    }

    /// Whether it is an edit or a reaction, whose time is its message's.
    pub(crate) fn content_is_of_another(&self) -> bool {
        !matches!(self.content.kind, Some(pb::content::Kind::Text(_)))
    }

    /// The time its message is sealed with at `now`, 0 for good: for a text
    /// sent again what is left of the time it began with. None where that is
    /// less than can be said, so that it would stay too long.
    pub(crate) fn stays(&self, now: u64) -> Option<u32> {
        if self.content_is_of_another() || self.lasting.after == 0 || self.lasting.since == 0 {
            return Some(self.lasting.after);
        }
        let until = self.lasting.since.saturating_add(self.lasting.after.into());
        let left = u32::try_from(until.saturating_sub(now)).ok()?;
        let left = left.min(self.lasting.after);
        MESSAGE_TIMER.contains(&left).then_some(left)
    }
}
