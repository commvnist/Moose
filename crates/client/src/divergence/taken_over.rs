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
    ChannelKind, Community, FAILOVER_AFTER_SECONDS, Given, Id, JoinPolicy, MESSAGE_TIMER,
    Verification, entry_hash,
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
const REMOVAL_LOST: &str = "Somebody had been removed or timed out, or an invite or webhook ended, just before the server failed, and the one that took over doesn't know it. Ask a moderator to do it again.";
const RIGHTS_LOST: &str = "Changes to roles, permissions, devices, channels or settings made just before the server failed may be lost. Look them over.";
pub(crate) const MAY_BE_DELETED: &str = "The conversation went to another server, and a moderator may have deleted this at the one before. Send it again if it should be here.";
const CHANNEL_WAS_DELETED: &str = "The server this was sent to failed. This channel had been deleted there just before, and is there again. Send it again if it should be here.";
const MORE_LOST: &str = "More changes like these were lost as the server failed. Look over members, roles, channels, invites, webhooks and settings.";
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
    /// A deleted webhook that is there again.
    Webhook(Id),
    /// A webhook whose old address works again.
    WebhookAddress(Id),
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

    /// The hub says how far the copies of failovers went.
    pub(crate) fn hub_says(&mut self, takeovers: &[pb::Takeover]) {
        let copied = |t: &pb::Takeover| t.copied.min(t.first.saturating_sub(1));
        self.said = takeovers.iter().map(|t| (t.entry, copied(t))).collect();
        self.own_from = takeovers.iter().map(|t| (t.entry, t.first)).collect();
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
                | Change::DeleteWebhook(_)
                | Change::RotateWebhook(_)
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
        Change::DeleteWebhook(w) => c.webhooks.contains_key(&w.webhook),
        // Only this person's own: whoever chose the address can post there.
        Change::RotateWebhook(w) => {
            let webhook = c.webhooks.get(&w.webhook);
            webhook.is_some_and(|here| here.token_hash != w.token_hash[..])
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
        (Change::RotateWebhook(a), Change::RotateWebhook(b)) => a.webhook == b.webhook,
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
        Change::DeleteWebhook(w) => WayIn::Webhook(w.webhook),
        Change::RotateWebhook(w) => WayIn::WebhookAddress(w.webhook),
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

/// What becomes of a lost change.
pub(crate) enum Again {
    Over,
    Make(Change),
    /// Until it is known what was written there.
    Waits,
    /// The person decides.
    Tell(String),
}

/// What of the servers `lost` ended copies on keeps one still, in `c`, though
/// none of the changes `later` asked for it.
fn copies_again(c: &Community, lost: &pb::ReplicaSet, later: &[&Change]) -> Again {
    let later = later.iter().filter_map(|change| match change {
        Change::ReplicaSet(r) => Some(r),
        _ => None,
    });
    let (on, off) = (pb::ReplicaHomes::On as i32, pb::ReplicaHomes::Off as i32);
    let added = |host: &String| later.clone().any(|r| r.add.contains(host));
    let named = |host: &&String| c.replica_servers.iter().any(|h| h.to_string() == **host);
    let still = lost.remove.iter().filter(named).filter(|host| !added(host));
    let hub = c.hub.as_ref().map(|hub| hub.domain.to_string());
    let (hub, remove): (Vec<_>, Vec<_>) =
        still.cloned().partition(|host| Some(host) == hub.as_ref());
    let homes = lost.homes == off && c.replicas_on_homes && !later.clone().any(|r| r.homes == on);
    if homes || !remove.is_empty() {
        let homes = if c.replicas_on_homes && !homes {
            on
        } else {
            off
        };
        return Again::Make(Change::ReplicaSet(pb::ReplicaSet {
            remove,
            homes,
            ..Default::default()
        }));
    }
    match hub.first() {
        Some(host) => Again::Tell(format!(
            "The server {host} was to keep no copy of this any more just before the other one failed. It is the one that took over, so it holds everything. Move this to another server if it shouldn't."
        )),
        None => Again::Over,
    }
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

    /// The stay the log ends in.
    pub(crate) fn log_stay(&self, view: &DivergenceView<'_>) -> Stay {
        let c = view.community_field().as_ref();
        let last = c.and_then(|c| Some((c.hub.as_ref()?, c.hub_moved_at?)));
        last.map_or_else(Stay::default, |(hub, since)| Stay {
            hub: hub.domain.to_string(),
            space: hub.space,
            since,
        })
    }

    /// The stay this device is in: what it hears and says now goes by its
    /// numbers.
    pub(crate) fn here(&self, view: &DivergenceView<'_>) -> Stay {
        match self.stay.unwrap_or(0) {
            // Where it was founded no entry names.
            0 => Stay::default(),
            since => Stay {
                hub: moose_core::address::Host::parse(view.hub_name())
                    .map_or_else(|_| view.hub_name().to_owned(), |hub| hub.to_string()),
                space: view.hub_space(),
                since,
            },
        }
    }

    /// This engine goes from the stay `from` to the one its log ends in.
    pub(crate) fn moved_from(&mut self, host: &mut DivergenceHost<'_>, from: &Stay) {
        host.sealing_moved(self);
        self.stay = Some(self.log_stay(&host.view()).since);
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
        self.stay = Some(self.log_stay(&host.view()).since);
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
        let (hub, space) = (host.hub_name().to_owned(), host.hub_space());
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
        let there = self.log_stay(view);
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
        let here = named(host.hub_name(), host.hub_space(), u64::MAX);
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

    /// Whether the slot's group went on at the hub a failover left, while
    /// another stands at the same step here: whoever moves a group on here
    /// holds the failover, and says so.
    pub(crate) fn group_forked(
        &self,
        view: &DivergenceView<'_>,
        slot: Id,
        page: &pb::Commits,
    ) -> bool {
        let Some(group) = view.ordered_group(slot) else {
            return false;
        };
        !view.is_reading()
            && page.epoch == group.epoch()
            && self.moved_between(
                view,
                group.head().map_or(0, |h| h.sequence),
                page.head_sequence,
            )
    }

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

    /// Whether the conversation moved after entry `from`, at `to` or before.
    pub(crate) fn moved_between(&self, view: &DivergenceView<'_>, from: u64, to: u64) -> bool {
        let latest = view.community_field().as_ref().and_then(|c| c.hub_moved_at);
        if latest.is_none_or(|at| at <= from) {
            return false;
        }
        let at = |sequence: u64| usize::try_from(sequence).unwrap_or(usize::MAX);
        let entries = view.log().iter().take(at(to).saturating_add(1));
        let mut entries = entries
            .skip(at(from).saturating_add(1))
            .filter_map(decode_entry);
        entries.any(|e| matches!(e.change, Some(Change::HubMove(_))))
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
        let stay = self.log_stay(&host.view());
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
        if host.is_reading() || host.fetching_entries() || host.moved_away() {
            return;
        }
        let since = self.log_stay(&host.view()).since;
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
        if !host.signed_in() || host.fetching_entries() || host.is_reading() {
            return;
        }
        if host.moved_away() {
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
        let (hub, space) = (host.hub_name().to_owned(), host.hub_space());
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
            let long_ago = !looked
                && t.taken_at != 0
                && t.taken_at + 2 * FAILOVER_AFTER_SECONDS < u.left[at].way.signed_at;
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
            // Its number is of the hub that failed.
            text.relay = None;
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
        let stay = self.log_stay(&host.view());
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
            text.relay = None;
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
                Goes::No(why) if text.relay.is_none() => {
                    host.give_up(self, channel, &text);
                    self.not_again(host, channel, &text, why, told);
                }
                Goes::No(_) => host.give_up(self, channel, &text),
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

    /// Whether a moderator may have deleted `text`, which a server took
    /// without this device hearing of it: under a number not known here, and
    /// the server the conversation moved to since doesn't know that it had it.
    pub(crate) fn deleted_unanswered(
        &self,
        view: &DivergenceView<'_>,
        channel: Id,
        text: &Queued,
    ) -> bool {
        let tried = text.tried_at;
        let moved = view.community_field().as_ref().and_then(|c| c.hub_moved_at);
        let is_text = matches!(text.content.kind, Some(pb::content::Kind::Text(_)));
        if !text.tried || tried == 0 || !is_text || moved.is_none_or(|at| at <= tried) {
            return false;
        }
        let since = view
            .log()
            .iter()
            .skip(usize::try_from(tried).unwrap_or(usize::MAX));
        let mut deleted = since
            .filter_map(decode_entry)
            .filter(|e| e.sequence > tried);
        let (moves, of) = (self.moves(view), view.reference_of(text));
        // One seen here is none of those whose names aren't known.
        let seen = self.number_here(view, channel, of).is_some();
        deleted.any(|e| match e.change.as_ref().and_then(deleted_by) {
            Some((there, id)) if there == channel => {
                let named = self.reference_at(view, channel, id, &numbered_at(&moves, e.sequence));
                named.map_or(!seen, |named| named == of)
            }
            _ => false,
        })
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
                Change::ReplicaSet(r) => copies_again(&c, r, &changes),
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
        let webhook = |id: Id| {
            let name = c.webhooks.get(&id).map(|w| w.name.as_str());
            format!("the webhook {}", name.unwrap_or("that is gone"))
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
            Change::DeleteWebhook(w) => format!("deleted {}", webhook(w.webhook)),
            Change::RotateWebhook(w) => format!(
                "gave {} a new address, as whoever knows the old one can post there",
                webhook(w.webhook)
            ),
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

#[cfg(test)]
mod tests {
    use moose_core::address::Host;
    use moose_core::community::{Community, sign_entry, sign_reachability};
    use moose_core::keys::{SigningKey, random_bytes};
    use moose_proto::Message as _;
    use moose_proto::v1::server_frame::Frame;

    use super::*;
    use crate::Engine;
    use crate::divergence::restored::Restored;
    use crate::is_failover;
    use crate::messages::timer::Lasting;
    use crate::names::names_keys::{Read, channel};
    use crate::{Pending, Reply};

    const HOUR: u64 = 3_600;
    const DAY: u32 = 86_400;

    /// What `events` say of how far the copy went in each channel.
    fn copied(events: &[Event]) -> Vec<(Id, Option<u64>)> {
        let copied = events.iter().filter_map(|e| match e {
            Event::CopiedThrough { channel, id, .. } => Some((*channel, *id)),
            _ => None,
        });
        copied.collect()
    }

    fn has_a_group(r: &mut Read, channel: Id) {
        if r.e
            .slots_mut()
            .entry(channel)
            .or_default()
            .group()
            .is_none()
        {
            let head = moose_e2ee::encryption::Head {
                sequence: 1,
                hash: [0; 32],
            };
            let group = r.e.device().create_group(channel, 0, head).unwrap();
            *r.e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
        }
    }

    /// The hub that took over, by what it holds.
    #[derive(Default)]
    struct Hub {
        rows: BTreeMap<u64, pb::StoredMessage>,
        /// It gives no history.
        refuses: bool,
        asked: usize,
        /// It says how far the copies of failovers went, oldest first, and
        /// that the numbers after are given to nothing else (0: the usual).
        says: Vec<u64>,
        gap: u64,
        /// It says that its own numbers begin here instead.
        first: Option<u64>,
    }

    impl Hub {
        /// A message nobody here opens.
        fn holds(&mut self, r: &Read, id: u64, server_time: u64) {
            let row = pb::StoredMessage {
                id,
                channel: r.channel,
                server_time,
                envelope: vec![1; 40],
                ..Default::default()
            };
            self.rows.insert(id, row);
        }

        /// One this member's other device sent, its log as `r` has it.
        fn takes(&mut self, r: &mut Read, id: u64, content: pb::Content, at: u64) {
            let send_id = random_bytes();
            self.takes_as(r, id, content, at, send_id);
        }

        fn takes_as(
            &mut self,
            r: &mut Read,
            id: u64,
            content: pb::Content,
            at: u64,
            send_id: [u8; 16],
        ) {
            has_a_group(r, r.channel);
            let group =
                r.e.slots_mut()
                    .get_mut(&r.channel)
                    .unwrap()
                    .group_mut()
                    .take()
                    .unwrap();
            // Who wrote before a failover held no entry from it on.
            let later =
                |e: &&Signed| is_failover(e) && decode_entry(e).is_some_and(|e| e.created_at >= at);
            let held = r.e.log().iter().take_while(|e| !later(e));
            let gossip = held.last().cloned();
            let sealed =
                r.e.device()
                    .seal_once(&group, r.channel, content, gossip, at, send_id);
            let epoch = group.epoch();
            *r.e.slots_mut().get_mut(&r.channel).unwrap().group_mut() = Some(group);
            self.holds(r, id, at);
            let row = self.rows.get_mut(&id).unwrap();
            row.envelope = sealed.unwrap();
            row.epoch = epoch;
        }

        /// The same in the thread of message `root`.
        fn takes_in(&mut self, r: &mut Read, root: u64, id: u64, content: pb::Content, at: u64) {
            self.takes(r, id, content, at);
            self.rows.get_mut(&id).unwrap().thread = root;
        }

        fn page(&self, asked: &pb::GetHistory) -> Reply {
            if self.refuses {
                return Reply::Error(pb::Error {
                    code: pb::ErrorCode::NotPermitted as i32,
                    ..Default::default()
                });
            }
            let before = if asked.before == 0 {
                u64::MAX
            } else {
                asked.before
            };
            let rows = self.rows.range(..before).rev();
            let rows = rows.filter(|(_, m)| m.channel == asked.channel);
            let rows = rows.filter(|(id, m)| match asked.ids.is_empty() {
                true if asked.deletions => m.deletion && **id > asked.after,
                true => m.thread == asked.thread,
                false => asked.ids.contains(id),
            });
            let only = asked.control == i32::from(pb::ControlRows::Only);
            let messages = rows
                .filter(|(_, m)| !only && !m.pins)
                .take(if asked.ids.is_empty() {
                    asked.limit as usize
                } else {
                    asked.ids.len()
                })
                .map(|(_, m)| m.clone());
            Reply::Messages(pb::Messages {
                messages: messages.collect(),
                control_apart: true,
                ..Default::default()
            })
        }

        fn signs_in(&self, r: &mut Read) {
            let says = r.e.failovers().into_iter().zip(&self.says);
            let says = says.map(|(entry, &copied)| pb::Takeover {
                entry,
                copied,
                first: (self.first)
                    .unwrap_or(copied + if self.gap == 0 { 1 << 24 } else { self.gap }),
            });
            r.e.divergence.unsettled.hub_says(&says.collect::<Vec<_>>());
            r.e.set_signed_in(true);
            r.e.set_member(true);
            r.e.set_fetching_entries(false);
            r.e.caught_up();
        }

        /// `r`'s app is in step here and reads its channel, until it asks
        /// for no more.
        fn read(&mut self, r: &mut Read) -> Vec<Event> {
            let channel = r.channel;
            self.reads(r, &[channel])
        }

        fn reads(&mut self, r: &mut Read, channels: &[Id]) -> Vec<Event> {
            self.signs_in(r);
            for &channel in channels {
                has_a_group(r, channel);
                r.e.channels_mut()
                    .entry(channel)
                    .or_default()
                    .set_ready(true);
                r.e.ask_newest(channel);
            }
            self.answers(r)
        }

        fn answers(&mut self, r: &mut Read) -> Vec<Event> {
            let mut events = Vec::new();
            for _ in 0..400 {
                r.e.pump();
                let (frames, mut new) = r.e.take();
                events.append(&mut new);
                let mut answered = false;
                for frame in frames {
                    let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
                    let Some(Request::GetHistory(asked)) = frame.request else {
                        continue;
                    };
                    let response = pb::Response {
                        request_id: frame.request_id,
                        result: Some(self.page(&asked)),
                    };
                    let answer = pb::ServerFrame {
                        frame: Some(Frame::Response(response)),
                        space: frame.space,
                    };
                    let now = r.e.now_ms();
                    r.e.receive(&answer.encode_to_vec(), now).unwrap();
                    (answered, self.asked) = (true, self.asked + 1);
                }
                let waits =
                    r.e.queued_requests()
                        .iter()
                        .any(|(_, _, q)| matches!(q, Request::GetHistory(_)));
                let next = match r.e.divergence.unsettled.wakeup() {
                    _ if answered || waits => r.e.now_ms() + 200,
                    // For keys to come.
                    Some(until) => until,
                    None => break,
                };
                r.e.set_time(next);
                r.e.settling_tick();
            }
            events.append(&mut r.e.take().1);
            events
        }

        /// `id` comes as it is stored.
        fn live(&self, r: &mut Read, id: u64) {
            let event = pb::event::Event::Message(self.rows[&id].clone());
            let event = pb::Event { event: Some(event) };
            let space = r.e.space();
            let frame = pb::ServerFrame {
                frame: Some(Frame::Event(event)),
                space,
            };
            let now = r.e.now_ms();
            r.e.receive(&frame.encode_to_vec(), now).unwrap();
        }
    }

    fn text(body: &str) -> pb::Content {
        Queued::text(body).content
    }

    fn reaction(target: u64, of: [u8; 16]) -> pb::Content {
        let kind = pb::content::Kind::Reaction(pb::Reaction {
            target,
            target_ref: of.to_vec(),
            emoji: "A".into(),
            ..Default::default()
        });
        pb::Content { kind: Some(kind) }
    }

    fn edit(target: u64, of: [u8; 16], body: &str) -> pb::Content {
        pb::Content {
            kind: Some(pb::content::Kind::Edit(pb::Edit {
                target,
                target_ref: of.to_vec(),
                body: body.into(),
                deleted: body == rich::DELETED,
                ..Default::default()
            })),
        }
    }

    /// A text `r`'s device sent to the hub it is at, stored there as `id`.
    fn sent(r: &mut Read, id: u64, body: &str, taken_at: u64) {
        note(r, id, Queued::text(body), taken_at);
    }

    fn note(r: &mut Read, id: u64, text: Queued, taken_at: u64) {
        let (hub, space, since) = (
            r.e.hub_name().to_owned(),
            r.e.hub_space(),
            r.e.divergence.stay.unwrap_or(0),
        );
        r.e.sent_mut().push_back(SentText {
            hub,
            space,
            since,
            id,
            channel: r.channel,
            text,
            taken_at,
            earlier: Vec::new(),
            unread: false,
        });
    }

    fn waiting(r: &Read) -> Vec<String> {
        let texts =
            r.e.outbox()
                .queue(r.channel)
                .iter()
                .filter_map(|o| match o {
                    Outgoing::Text(t) if !t.deletes.is_empty() => Some("a deletion".to_owned()),
                    Outgoing::Text(t) if !t.said().is_empty() => Some(t.said().to_owned()),
                    Outgoing::Text(_) => Some("a reaction".to_owned()),
                    _ => None,
                });
        texts.collect()
    }

    /// The words of the messages and edits given back to the person.
    fn given_back(events: &[Event]) -> Vec<String> {
        let unsent = events.iter().filter_map(|event| match event {
            Event::Failed {
                unsent: Some(u), ..
            } => Some(u.text.body.clone()),
            Event::EditRefused { edit, .. } => Some(edit.edit.body.clone()),
            _ => None,
        });
        unsent.collect()
    }

    fn shown(events: &[Event]) -> Vec<String> {
        let shown = events.iter().filter_map(|event| match event {
            Event::Message(m) => Some(m.text.clone()),
            _ => None,
        });
        shown.collect()
    }

    /// The community may move to b.example and home.example.
    fn with_copies() -> Read {
        let mut r = Read::owned();
        copies(&mut r);
        r
    }

    fn copies(r: &mut Read) {
        let by = r.owner_key();
        let copies = pb::ReplicaSet {
            add: vec!["b.example".into(), "home.example".into(), C.0.into()],
            homes: pb::ReplicaHomes::Off.into(),
            ..Default::default()
        };
        r.write(&by, Change::ReplicaSet(copies), None);
    }

    /// The one this member joined by is for anyone: no server may keep a copy
    /// while it is open.
    fn ends_its_invite(r: &mut Read) {
        let code = r.e.identity().to_vec();
        let revoke = pb::RevokeInvite {
            code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
        };
        let by = r.owner_key();
        r.write(&by, Change::RevokeInvite(revoke), None);
    }

    /// `who` joins by an invite for them alone.
    fn admits(r: &mut Read, who: &SigningKey) {
        let invite = pb::CreateInvite {
            code_hash: moose_core::community::invite_code_hash(&who.public().to_vec()).to_vec(),
            invitee: who.public().to_vec(),
            ..Default::default()
        };
        let by = r.owner_key();
        r.write(&by, Change::CreateInvite(invite), None);
        r.join(who);
    }

    fn failover_to(
        to: (&str, u64),
        by: &SigningKey,
        at: &Community,
        hub: &str,
        now: u64,
    ) -> Signed {
        let hub = Host::parse(hub).unwrap();
        let since = now - FAILOVER_AFTER_SECONDS;
        let report = sign_reachability(by, at, &hub, since, now);
        let moved = Change::HubMove(pb::HubMove {
            space: to.1,
            to_domain: to.0.into(),
            reason: pb::MoveReason::Failover as i32,
            base_sequence: at.head_sequence,
            reachability: vec![report],
        });
        sign_entry(by, at.head_sequence + 1, Some(at.head_hash), now, moved)
    }

    fn failover(by: &SigningKey, at: &Community, hub: &str, now: u64) -> Signed {
        failover_to(("home.example", 9), by, at, hub, now)
    }

    /// The hub fails now, and `r` follows its conversation to `to`.
    fn fails_over(r: &mut Read, to: (&str, u64)) {
        let (by, now) = (r.owner_key(), r.e.now());
        let hub = r.e.hub_name().to_owned();
        let moved = failover_to(to, &by, r.log(), &hub, now);
        r.e.take_entry(&moved);
        r.e.move_to(to.0, to.1).unwrap();
    }

    /// The conversation moves to `to`, which its hub hands everything.
    fn moves(r: &mut Read, to: (&str, u64)) {
        let by = r.owner_key();
        let moved = Change::HubMove(pb::HubMove {
            space: to.1,
            to_domain: to.0.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: r.log().head_sequence,
            reachability: vec![],
        });
        r.write(&by, moved, None);
        r.e.move_to(to.0, to.1).unwrap();
    }

    const HOME: (&str, u64) = ("home.example", 9);
    const B: (&str, u64) = ("b.example", 7);
    const C: (&str, u64) = ("c.example", 5);

    fn restarts(r: &mut Read) {
        let now = r.e.now_ms();
        let hub = r.e.hub_name().to_owned();
        r.e = Engine::restore(&r.e.snapshot(), &hub).unwrap();
        r.e.set_time(now);
    }

    fn deletes(id: u64, channel: Id) -> Change {
        Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        })
    }

    fn asked(r: &Read) -> Vec<Change> {
        let all = r.e.changes().iter().chain(r.e.submitted());
        all.map(|a| a.change.clone()).collect()
    }

    /// It is a community wherever it is, and only a conversation isn't.
    #[test]
    fn a_community_keeps_what_makes_it_one_at_another_server() {
        let mut r = with_copies();
        let (channel, by) = (r.channel, r.owner_key());
        let talk = pb::CreateChannel {
            kind: pb::ChannelKind::Voice.into(),
            name: "talk".into(),
            ..Default::default()
        };
        r.write(&by, Change::CreateChannel(talk), None);
        let all = r.log().channels.iter();
        let talk = all.clone().find(|(_, c)| c.kind == ChannelKind::Voice);
        let talk = *talk.unwrap().0;
        r.e.set_sealed_sending(true);
        r.e.device_mut().carry_token_key([1; 32]);
        fails_over(&mut r, HOME);
        r.e.set_signed_in(true);
        r.e.set_member(true);
        assert!(r.e.is_call_channel(talk) && !r.e.is_call_channel(channel));
        assert!(r.e.seals_in(channel) && r.e.seals_deletions(channel));
        r.requests();
        r.e.ask_posts();
        r.e.pump();
        let asked = r.requests().into_iter();
        let posts = |q: &Request| matches!(q, Request::GetWebhookPosts(_));
        assert_eq!(asked.filter(|(_, q)| posts(q)).count(), 1);
        assert!(r.e.relay_through("home.example", 9).is_err());
    }

    /// What another server took over may lack the texts that were there: the
    /// next tells who their sender is all the same.
    #[test]
    fn a_text_after_a_failover_tells_who_its_sender_is() {
        let mut r = with_copies();
        r.e.set_own_profile(vec![5; 300]);
        let says = |r: &mut Read, id: u64| {
            *r.e.slots_mut().entry(r.channel).or_default().busy_mut() = true;
            let text = Queued::text("hello");
            r.e.outbox_mut()
                .queue_mut(r.channel)
                .push_back(Outgoing::Text(text));
            let head = r.log().head_sequence;
            let (_, opened) = r.send_queued(head).expect("a message");
            r.accept(id, r.e.now());
            opened.profile.len()
        };
        assert_ne!(says(&mut r, 1), 0);
        let group =
            r.e.slots_mut()
                .get_mut(&r.channel)
                .unwrap()
                .group_mut()
                .take();
        group.unwrap().delete(r.e.device()).unwrap();
        fails_over(&mut r, HOME);
        let (mut hub, now) = (Hub::default(), r.e.now());
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.read(&mut r);
        assert_ne!(says(&mut r, 1_000), 0);
    }

    /// What the app says once stands after a split too.
    #[test]
    fn giving_way_forgets_nothing_the_app_set() {
        let mut r = Read::owned();
        let by = r.owner_key();
        r.e.set_sealed_sending(true);
        r.e.set_profile_key(vec![7; 32]);
        r.e.set_member_profile(vec![8]);
        r.e.stop_while_away(true);
        r.e.set_relaying(false, r.e.now_ms());
        r.e.set_open_channel(Some(r.channel));
        let side = pb::Superseded {
            entries: vec![r.signed(&by, channel("theirs"), None)],
            ..Default::default()
        };
        assert!(r.e.give_way(side));
        assert!(r.e.seals_in(r.channel) && r.e.strict_away());
        assert_eq!(r.e.profile_key().as_slice(), [7; 32]);
        assert_eq!(r.e.own_profile().as_slice(), [8]);
        assert_eq!(r.e.open_channel(), Some(r.channel));
        assert!(!r.e.relays_posts());
    }

    /// A file that waits for tokens keeps its handle, so the next file asked
    /// for may not get the same one: the app tells them apart by it.
    #[test]
    fn a_waiting_file_s_handle_is_not_given_out_again_after_giving_way() {
        let mut r = Read::owned();
        let by = r.owner_key();
        r.e.set_sealed_sending(true);
        let (ch, now) = (r.channel, r.e.now_ms());
        let waiting = r.e.create_upload(ch, 10, vec![1; 32], None, false, now);
        let side = pb::Superseded {
            entries: vec![r.signed(&by, channel("theirs"), None)],
            ..Default::default()
        };
        assert!(r.e.give_way(side));
        let next = r.e.create_upload(ch, 10, vec![2; 32], None, false, now);
        r.e.take();
        r.e.disconnected();
        let refused: Vec<u64> = (r.e.take().1.into_iter())
            .filter_map(|e| match e {
                Event::UploadRefused { handle, .. } => Some(handle),
                _ => None,
            })
            .collect();
        assert_eq!(refused, [waiting, next]);
        assert_ne!(waiting, next);
    }

    #[test]
    fn a_lost_text_goes_again_unless_it_was_deleted_is_over_or_from_long_ago() {
        let mut r = with_copies();
        let now = r.e.now();
        let lasting = |body: &str, after| {
            let mut text = Queued::text(body);
            text.lasting = Lasting::text(after);
            text
        };
        // The copy had it, and it isn't there: deleted.
        sent(&mut r, 5, "copied", now - 8 * u64::from(DAY));
        sent(&mut r, 109, "lost", now - 600);
        let day = u64::from(DAY);
        note(
            &mut r,
            110,
            lasting("its timer is over", DAY),
            now - 2 * day,
        );
        note(&mut r, 111, lasting("its timer runs", 10 * DAY), now - 600);
        sent(&mut r, 112, "from long ago", now - SENDS_AGAIN_SECONDS - 1);
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.takes(&mut r, 100, text("there"), now - HOUR);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r), ["lost", "its timer runs"]);
        assert_eq!(given_back(&events), ["from long ago"]);
        // Once: what is at the hub that counts now stays noted for it alone.
        let noted: Vec<_> = {
            let sent = r.e.sent().iter();
            sent.map(|t| (t.id, t.hub.clone(), t.space)).collect()
        };
        assert_eq!(noted, [(5, HOME.0.to_owned(), HOME.1)]);
    }

    /// Something between that no key opens may be a deletion.
    #[test]
    fn a_text_below_a_message_that_cant_be_opened_is_for_the_person_to_decide() {
        let mut r = with_copies();
        let now = r.e.now();
        sent(&mut r, 9, "perhaps deleted", now - 600);
        sent(&mut r, 12, "lost", now - 600);
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.holds(&r, 1, now - HOUR);
        hub.holds(&r, 10, now - 300);
        hub.rows.get_mut(&10).unwrap().deletion = true;
        // So that something opens.
        hub.takes(&mut r, 13, text("since"), now + 5);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r), ["lost"]);
        assert_eq!(given_back(&events), ["perhaps deleted"]);
    }

    #[test]
    fn nobody_can_have_others_lost_texts_pass_for_copied() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let old = r.e.log()[1].clone();
        let lost = r.signed(&by, channel("lost"), None);
        r.write(&by, channel("moved"), None);
        let left = Left {
            from: 2,
            signed_at: 1_000,
        };
        let log = &r.e.log();
        assert!(left.before(900, &old, log));
        // Its sender held a change the copy lacked.
        assert!(left.before(900, &lost, log));
        assert!(!left.before(900, &log[2], log));
        // Sent since, whatever it says.
        assert!(!left.before(1_001, &old, log));
    }

    #[test]
    fn a_move_made_while_the_hub_was_there_reads_and_sends_nothing_again() {
        let mut r = with_copies();
        let (channel, by, now) = (r.channel, r.owner_key(), r.e.now());
        sent(&mut r, 9, "taken", now);
        r.e.channels_mut()
            .entry(channel)
            .or_default()
            .seen_mut()
            .insert(9);
        let base = r.log().head_sequence;
        let moved = Change::HubMove(pb::HubMove {
            space: 7,
            to_domain: "b.example".into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: base,
            reachability: vec![],
        });
        r.write(&by, moved, None);
        r.e.take();
        r.e.move_to("b.example", 7).unwrap();
        r.e.settling_starts();
        assert!(!r.e.take().1.contains(&Event::ReadAnew));
        assert!(!r.e.divergence.unsettled.holds(channel) && r.e.unsettled_channels().is_empty());
        assert!(
            r.e.channels()[&channel].seen().contains(&9) && r.e.outbox().queue(channel).is_empty()
        );
        let t = &r.e.sent()[0];
        assert_eq!((t.id, t.hub.as_str(), t.space), (9, "b.example", 7));
    }

    /// Nothing is to be settled after a start, nor with each entry that
    /// comes: that costs the same however long the log is.
    #[test]
    fn with_nothing_to_settle_the_log_isnt_gone_through() {
        let decoded = |entries: u32, moved: bool| {
            let mut r = with_copies();
            let by = r.owner_key();
            for n in 0..entries {
                r.write(&by, deletes(n.into(), r.channel), None);
            }
            if moved {
                fails_over(&mut r, HOME);
                let mut hub = Hub::default();
                let since = r.e.now() - HOUR;
                hub.takes(&mut r, 1_000, text("there"), since);
                hub.read(&mut r);
                r.e.copied_through_kept(r.channel);
            }
            assert!(r.e.divergence.unsettled.left.is_empty());
            let mut counts = [0; 2];
            for n in &mut counts {
                let before = crate::DECODED.get();
                r.e.settling_starts();
                *n = crate::DECODED.get() - before;
            }
            counts
        };
        for moved in [false, true] {
            let (few, many) = (decoded(3, moved), decoded(300, moved));
            assert_eq!(few, many, "{moved}");
            assert!(few[0] <= 3 && few[1] == 0, "{few:?}");
        }
    }

    /// A moderator's deletion this device heard of, though the copy never
    /// did, and a time after which the community keeps nothing.
    #[test]
    fn what_a_moderator_deleted_or_is_kept_no_longer_isnt_sent_again() {
        let mut r = with_copies();
        let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
        sent(&mut r, 108, "deleted", now - 600);
        sent(&mut r, 109, "lost", now - 600);
        sent(&mut r, 110, "too old to keep", now - 86_400);
        r.write(&by, deletes(108, channel), None);
        r.e.community_mut().as_mut().unwrap().retention_days = 1;
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.takes(&mut r, 100, text("there"), now - HOUR);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r), ["lost"]);
        assert!(given_back(&events).is_empty());
    }

    /// The second is followed before what the first left was settled.
    #[test]
    fn a_text_lost_to_the_first_of_two_failovers_goes_again() {
        let mut r = with_copies();
        let now = r.e.now();
        sent(&mut r, 100, "lost", now - 60);
        fails_over(&mut r, B);
        restarts(&mut r);
        r.e.set_time((now + 2_000) * 1_000);
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("before"), now - HOUR);
        // Others' at b, one with the number the lost one had.
        for id in 91..=110 {
            hub.takes(&mut r, id, text("between"), now + 60);
        }
        let times = r.e.times_read_anew();
        fails_over(&mut r, HOME);
        assert!(r.e.times_read_anew() > times);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r), ["lost"]);
        // What the app kept from the first hub holds up to there.
        assert_eq!(copied(&events), [(r.channel, Some(90))]);
        assert!(given_back(&events).is_empty());
    }

    #[test]
    fn a_text_sent_to_a_hub_whose_failover_doesnt_count_goes_again() {
        let mut r = with_copies();
        let (now, by) = (r.e.now(), r.owner_key());
        let before = r.log().clone();
        let old = r.e.hub_name().to_owned();
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("before"), now - HOUR);
        // Of two failovers the one that hashes lower counts. Ours hashes high
        // enough that one of theirs is always lower.
        let ours = (0..20)
            .map(|later| failover_to(B, &by, &before, &old, now + later))
            .max_by_key(entry_hash)
            .unwrap();
        let theirs = (0..200)
            .map(|later| failover_to(HOME, &by, &before, &old, now + later))
            .find(|theirs| entry_hash(theirs) < entry_hash(&ours))
            .unwrap();
        r.e.take_entry(&ours);
        r.e.move_to(B.0, B.1).unwrap();
        hub.read(&mut r);
        r.e.copied_through_kept(r.channel);
        sent(&mut r, 91, "written at b", now + 30);
        let side = pb::Superseded {
            entries: vec![theirs],
            ..Default::default()
        };
        assert!(r.e.give_way(side));
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("before"), now - HOUR);
        r.e.set_time((now + 300) * 1_000);
        // Another's, with its number.
        hub.takes(&mut r, 91, text("another"), now + 290);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r), ["written at b"]);
        assert_eq!(copied(&events), [(r.channel, Some(90))]);
    }

    #[test]
    fn what_a_lost_log_removed_is_kept_until_the_log_shows_it() {
        let mut r = Read::owned();
        let eve = SigningKey::generate();
        admits(&mut r, &eve);
        copies(&mut r);
        let (now, by) = (r.e.now(), r.owner_key());
        let base = r.log().clone();
        let kick = Change::Kick(pb::Kick {
            member: eve.public().to_vec(),
            ..Default::default()
        });
        r.write(&by, kick, None);
        let old = r.e.hub_name().to_owned();
        let ours = failover(&by, &base, &old, now);
        assert!(r.e.took_over_a_shorter_log(&ours));
        assert!(r.log().is_member(&eve.public()));
        // Closed before it was carried, and again before the log had it.
        for _ in 0..2 {
            restarts(&mut r);
            assert_eq!(
                r.e.divergence.lost_branch.len(),
                1,
                "the removal is still to come"
            );
            Hub::default().read(&mut r);
            let carries = |c: &Change| matches!(c, Change::LostBranch(_));
            assert_eq!(asked(&r).iter().filter(|c| carries(c)).count(), 1);
        }
        let carried = asked(&r);
        let carried = carried.iter().find(|c| matches!(c, Change::LostBranch(_)));
        r.write(&by, carried.unwrap().clone(), None);
        r.e.clear_changes_and_submitted();
        r.e.caught_up();
        assert!(r.e.divergence.lost_branch.is_empty() && !r.log().is_member(&eve.public()));
    }

    /// The first failover's losses weren't carried when the next one came,
    /// after which no entry can carry them.
    #[test]
    fn a_removal_lost_to_the_first_of_two_failovers_is_made_again() {
        let mut r = Read::owned();
        let eve = SigningKey::generate();
        admits(&mut r, &eve);
        copies(&mut r);
        let (now, by) = (r.e.now(), r.owner_key());
        let base = r.log().clone();
        let member = eve.public().to_vec();
        let kick = Change::Kick(pb::Kick {
            member,
            ..Default::default()
        });
        r.write(&by, kick.clone(), None);
        let old = r.e.hub_name().to_owned();
        let first = failover_to(B, &by, &base, &old, now);
        assert!(r.e.took_over_a_shorter_log(&first));
        r.e.set_time((now + 2_000) * 1_000);
        fails_over(&mut r, HOME);
        for _ in 0..2 {
            restarts(&mut r);
            Hub::default().read(&mut r);
            assert_eq!(asked(&r).iter().filter(|c| **c == kick).count(), 1);
        }
        r.write(&by, kick, None);
        r.e.clear_changes_and_submitted();
        r.e.caught_up();
        assert!(r.e.divergence.lost_before.is_empty() && asked(&r).is_empty());
    }

    #[test]
    fn what_a_moderator_deleted_before_the_failover_stays_gone() {
        let mut r = with_copies();
        let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
        let base = r.log().clone();
        let mut hub = Hub::default();
        hub.takes(&mut r, 8, text("deleted"), now - HOUR);
        hub.takes(&mut r, 9, text("there"), now - HOUR);
        // One the copy has, and one it lacks.
        r.write(&by, deletes(8, channel), None);
        r.write(&by, deletes(12, channel), None);
        let old = r.e.hub_name().to_owned();
        let ours = failover(&by, &base, &old, now);
        assert!(r.e.took_over_a_shorter_log(&ours));
        restarts(&mut r);
        let events = hub.read(&mut r);
        assert_eq!(shown(&events), ["there"]);
        let deleted = Event::MessageDeleted { channel, id: 8 };
        assert!(events.contains(&deleted));
        assert!(!events.contains(&Event::MessageDeleted { channel, id: 12 }));
        let again = asked(&r);
        assert!(again.contains(&deletes(8, channel)), "for everybody");
        assert!(!again.contains(&deletes(12, channel)));
        // The hub has it still at the next start.
        restarts(&mut r);
        assert_eq!(shown(&hub.read(&mut r)), ["there"]);
        assert!(asked(&r).contains(&deletes(8, channel)));
        r.write(&by, deletes(8, channel), None);
        assert!(!asked(&r).contains(&deletes(8, channel)));
    }

    /// Deleted on another device, which hasn't come back yet.
    #[test]
    fn what_its_sender_deleted_before_the_failover_stays_gone() {
        let mut r = with_copies();
        let now = r.e.now();
        let id = random_bytes();
        let of = message_ref(&r.e.identity(), &id);
        let mut hub = Hub::default();
        hub.takes_as(&mut r, 8, text("deleted"), now - HOUR, id);
        hub.takes(&mut r, 9, text("there"), now - HOUR);
        let mut old = Hub::default();
        old.takes(&mut r, 12, edit(8, of, rich::DELETED), now - 60);
        old.live(&mut r, 12);
        fails_over(&mut r, HOME);
        for _ in 0..2 {
            restarts(&mut r);
            assert_eq!(shown(&hub.read(&mut r)), ["there"]);
        }
    }

    /// The app keeps rows by numbers of the hub before until it hears of
    /// each channel, and has kept what follows.
    #[test]
    fn an_app_closed_before_a_channel_was_settled_is_told_after_all() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.takes(&mut r, 6, text("there"), now - HOUR);
        let times = r.e.times_read_anew();
        assert!(times >= now);
        restarts(&mut r);
        assert_eq!(r.e.take().1, [Event::ReadAnew]);
        assert_eq!(r.e.times_read_anew(), times);
        let told = Event::CopiedThrough {
            channel,
            id: Some(6),
            refused: false,
        };
        assert!(hub.read(&mut r).contains(&told));
        // Closed before it had kept that.
        restarts(&mut r);
        assert_eq!(r.e.unsettled_channels(), [channel]);
        assert_eq!(r.e.take().1, [Event::ReadAnew, told]);
        r.e.copied_through_kept(channel);
        restarts(&mut r);
        assert!(r.e.unsettled_channels().is_empty() && r.e.take().1.is_empty());
    }

    /// Nothing the hub has from before opens near its newest messages.
    #[test]
    fn where_the_copy_ended_is_found_below_thousands_of_messages_sent_since() {
        for before in [0, 1, 40, 4_321] {
            let mut r = with_copies();
            let now = r.e.now();
            sent(&mut r, before + 1, "lost", now - 60);
            fails_over(&mut r, HOME);
            let mut hub = Hub::default();
            for id in 1..before {
                // Now and then a number belongs to another channel.
                if id % 7 != 3 {
                    hub.holds(&r, id, now - HOUR);
                }
            }
            if before != 0 {
                hub.takes(&mut r, before, text("last"), now - HOUR);
            }
            for id in before + 1..before + 9_000 {
                hub.holds(&r, id, now + 5);
            }
            hub.takes(&mut r, before + 1, text("another's"), now + 5);
            hub.takes(&mut r, before + 9_000, text("newest"), now + 6);
            r.e.set_time((now + 60) * 1_000);
            let events = hub.read(&mut r);
            let known = (before != 0).then_some(before);
            assert_eq!(copied(&events), [(r.channel, known)]);
            assert_eq!(waiting(&r), ["lost"], "{before}");
            assert!(hub.asked < 60, "{}", hub.asked);
        }
    }

    #[test]
    fn where_nothing_says_how_far_the_copy_went_the_app_hears_that_once() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        fails_over(&mut r, HOME);
        let mut hub = Hub {
            refuses: true,
            ..Hub::default()
        };
        hub.takes(&mut r, 6, text("there"), now - HOUR);
        let told = Event::CopiedThrough {
            channel,
            id: None,
            refused: true,
        };
        assert!(hub.read(&mut r).contains(&told));
        assert!(r.e.unsettled_channels().is_empty());
        restarts(&mut r);
        assert!(r.e.take().1.is_empty() && copied(&hub.read(&mut r)).is_empty());
        // Where the hub says it, it is known all the same.
        let mut r = with_copies();
        fails_over(&mut r, HOME);
        (hub.says, hub.asked) = (vec![6], 0);
        assert_eq!(copied(&hub.read(&mut r)), [(r.channel, Some(6))]);
    }

    #[test]
    fn a_person_hears_of_texts_lost_that_this_device_no_longer_has() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        for id in 101..=305 {
            // What else it asks isn't answered here.
            r.e.clear_queued_requests();
            r.e.send_text(channel, &format!("text {id}"), (now + 5 * id) * 1_000);
            let head = r.log().head_sequence;
            r.send_queued(head).unwrap();
            r.accept(id, now + 5 * id);
        }
        let group =
            r.e.slots_mut()
                .get_mut(&channel)
                .unwrap()
                .group_mut()
                .take();
        group.unwrap().delete(r.e.device()).unwrap();
        fails_over(&mut r, HOME);
        restarts(&mut r);
        let mut hub = Hub::default();
        hub.takes(&mut r, 100, text("there"), now - HOUR);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r).len(), crate::SENT_KEPT);
        let told = events
            .iter()
            .any(|e| matches!(e, Event::ChangeLost { message } if message.contains("5 messages")));
        assert!(told, "{events:?}");
    }

    /// An edit of a message sent since, which history doesn't show opened.
    #[test]
    fn what_was_queued_after_following_goes_as_it_is() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.holds(&r, 95, now + 5);
        let later = (now + 60) * 1_000;
        r.e.set_time(later);
        let of = |id| (id, [3; 16]);
        r.e.send_content(channel, edit(95, of(95).1, "right"), None, later);
        r.e.delete_message(channel, &[of(96)], None, Signing::Never, later);
        restarts(&mut r);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r), ["right", "a deletion"]);
        assert!(given_back(&events).is_empty());
    }

    /// What was queued before names messages by the numbers of the hub before.
    #[test]
    fn what_was_queued_before_goes_to_its_message_or_back_to_the_person() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        for id in [80, 95] {
            let of = [id as u8; 16];
            r.e.send_content(
                channel,
                edit(id, of, &format!("edit {id}")),
                None,
                now * 1_000,
            );
        }
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.holds(&r, 80, now - HOUR);
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.holds(&r, 95, now + 5);
        restarts(&mut r);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r), ["edit 80"]);
        assert_eq!(given_back(&events), ["edit 95"]);
    }

    #[test]
    fn a_reaction_to_a_message_that_came_while_it_read_anew_goes() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        let id = random_bytes();
        hub.takes_as(&mut r, 91, text("live"), now + 5, id);
        r.e.set_time((now + 10) * 1_000);
        hub.live(&mut r, 91);
        assert_eq!(shown(&r.e.take().1), ["live"]);
        let reaction = pb::content::Kind::Reaction(pb::Reaction {
            target: 91,
            target_ref: message_ref(&r.e.identity(), &id).to_vec(),
            emoji: "A".into(),
            ..Default::default()
        });
        let reaction = pb::Content {
            kind: Some(reaction),
        };
        r.e.send_content(channel, reaction, None, (now + 10) * 1_000);
        hub.rows.remove(&91);
        hub.read(&mut r);
        assert_eq!(waiting(&r), ["a reaction"]);
    }

    #[test]
    fn a_disappearing_text_sent_again_keeps_the_time_it_began_with() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        let day = u64::from(DAY);
        for (id, body, after) in [(101, "ten days", 10 * DAY), (102, "three days", 3 * DAY)] {
            let mut text = Queued::text(body);
            text.lasting = Lasting::text(after);
            (text.queued_at) = now - 5 * day / 2;
            note(&mut r, id, text, now - 5 * day / 2);
        }
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.takes(&mut r, 100, text("there"), now - 4 * day);
        let events = hub.read(&mut r);
        // Half a day is less than a message can be given.
        assert_eq!(given_back(&events), ["three days"]);
        assert_eq!(waiting(&r), ["ten days"]);
        restarts(&mut r);
        r.e.set_signed_in(true);
        r.e.set_member(true);
        r.e.set_time((now + day) * 1_000);
        let (told, opened) = r.send_queued(1).unwrap();
        let left = 13 * DAY / 2;
        assert_eq!(
            (opened.disappears_after, told.disappears_after),
            (left, Some(left))
        );
        // And once more, should that hub fail too.
        r.accept(200, now + day);
        r.e.server_clock_mut()
            .heard(now + 15 * day / 2, now + 15 * day / 2);
        r.e.tick((now + 15 * day / 2) * 1_000);
        assert!(r.e.sent().iter().all(|t| t.id != 200), "{channel}");
    }

    #[test]
    fn a_text_seen_in_history_before_its_answer_came_is_noted_as_sent() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        r.e.send_text(channel, "seen", now * 1_000);
        r.send_queued(1).unwrap();
        r.e.channels_mut()
            .get_mut(&channel)
            .unwrap()
            .seen_mut()
            .insert(9);
        r.accept(9, now);
        assert_eq!(r.e.sent().iter().map(|t| t.id).collect::<Vec<_>>(), [9]);
    }

    /// A server's processes may store a number after a higher one was copied.
    #[test]
    fn a_text_missing_below_where_the_copy_ended_goes_again() {
        let mut r = with_copies();
        let now = r.e.now();
        for (id, body) in [(120, "far below"), (197, "passed over"), (199, "there")] {
            sent(&mut r, id, body, now - HOUR);
        }
        let there = r.e.sent()[2].text.send_id;
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        for id in [100, 196, 200] {
            hub.takes(&mut r, id, text("another's"), now - HOUR);
        }
        hub.takes_as(&mut r, 199, text("there"), now - HOUR, there);
        hub.read(&mut r);
        assert_eq!(waiting(&r), ["far below", "passed over"]);
    }

    #[test]
    fn a_state_of_0_17_2_settles_the_failover_it_followed() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        sent(&mut r, 100, "lost", now - 60);
        r.e.send_text(channel, "waits", now * 1_000);
        fails_over(&mut r, HOME);
        let full = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        assert!(full.unsettled.is_some());
        let mut older = full.clone();
        older.unsettled = None;
        (older.deleted_lately, older.sent_before) = Default::default();
        older.stay_since = None;
        older.sent[0].since = None;
        assert_eq!((full.sent.len(), full.sent[0].since), (1, Some(0)));
        r.e = Engine::restore(&older.encode_to_vec(), HOME.0).unwrap();
        r.e.set_time((now + 60) * 1_000);
        assert_eq!(waiting(&r), ["waits"]);
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        let events = hub.read(&mut r);
        assert!(events.contains(&Event::ReadAnew));
        assert_eq!(waiting(&r), ["lost", "waits"]);
        assert_eq!(copied(&events), [(channel, Some(90))]);
        // Settled once.
        restarts(&mut r);
        r.e.copied_through_kept(channel);
        r.e.take();
        assert!(!hub.read(&mut r).contains(&Event::ReadAnew));
        assert_eq!(waiting(&r), ["lost", "waits"]);
    }

    /// Whoever the copy still takes for a member, though they were removed,
    /// takes nobody along who knows it.
    #[test]
    fn a_failover_by_somebody_removed_wins_against_no_log_that_says_so() {
        let mut e = crate::engine::tests::engine();
        let bob_engine = crate::engine::tests::engine();
        let bob = bob_engine.keys();
        let by = SigningKey::from_seed(&e.keys().identity.to_seed());
        let now = 1_700_000_000;
        let code = b"for bob".to_vec();
        let changes = [
            (
                &by,
                Change::Found(pb::Found {
                    name: "Chat".into(),
                    owner_document: Some(e.keys().document.clone()),
                    kind: pb::SpaceKind::Group.into(),
                    ..Default::default()
                }),
            ),
            (
                &by,
                Change::CreateInvite(pb::CreateInvite {
                    code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                    ..Default::default()
                }),
            ),
            (
                &bob.identity,
                Change::Join(pb::Join {
                    invite_code: code,
                    identity_document: Some(bob.document.clone()),
                    ..Default::default()
                }),
            ),
            (
                &by,
                Change::Kick(pb::Kick {
                    member: bob.identity.public().to_vec(),
                    ..Default::default()
                }),
            ),
        ];
        let mut log: Vec<Signed> = Vec::new();
        for (author, change) in changes {
            let previous = log.last().map(entry_hash);
            log.push(sign_entry(author, log.len() as u64, previous, now, change));
        }
        let mut state = pb::ClientState::decode(e.snapshot().as_slice()).unwrap();
        state.log = log;
        state.space = 3;
        e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        let copied = Community::replay(&e.log()[..3]).unwrap();
        let theirs = failover(&bob.identity, &copied, "chat.example", now);
        assert!(copied.clone().apply(&theirs).is_ok(), "the copy takes it");
        assert!(e.failover_wins(&copied, &theirs).is_err());
        assert!(!e.took_over_a_shorter_log(&theirs));
        let ours = failover(&by, &copied, "chat.example", now);
        assert!(e.failover_wins(&copied, &ours).is_ok());
        assert!(e.took_over_a_shorter_log(&ours));
        assert_eq!(
            e.divergence.lost_branch.len(),
            1,
            "the removal is carried over"
        );
    }

    #[test]
    fn another_log_is_told_of_only_once_no_failover_explains_it() {
        for explained in [false, true] {
            let mut r = with_copies();
            let by = r.owner_key();
            let copied = r.log().clone();
            let (hub, now) = (r.e.hub_name().to_owned(), r.e.now());
            let theirs = if explained {
                failover(&by, &copied, &hub, now)
            } else {
                r.signed(&by, channel("theirs"), None)
            };
            r.write(&by, channel("ours"), None);
            r.requests();
            r.e.take_entry(&theirs);
            r.e.pump();
            assert!(
                !std::mem::take(r.e.events_mut()).contains(&Event::Restored(Restored::Differs))
            );
            let mut entries = r.e.log()[1..].to_vec();
            *entries.last_mut().unwrap() = theirs.clone();
            let head = pb::Head {
                sequence: entries.len() as u64,
                ..Default::default()
            };
            r.answer(
                |p| matches!(p, Pending::Split),
                Reply::Entries(pb::Entries {
                    entries,
                    head: Some(head),
                }),
            );
            let events = std::mem::take(r.e.events_mut());
            let differs = events.contains(&Event::Restored(Restored::Differs));
            let won = events.iter().any(|e| matches!(e, Event::Superseded { .. }));
            assert_eq!((differs, won), (!explained, explained));
            assert_eq!(r.e.log().last() == Some(&theirs), explained);
        }
    }

    /// A server that makes up a failover, and answers on without end.
    #[test]
    fn a_log_that_doesnt_follow_on_is_asked_for_no_further() {
        for made_up in [true, false] {
            let mut r = with_copies();
            let by = r.owner_key();
            let copied = r.log().clone();
            let (hub, now) = (r.e.hub_name().to_owned(), r.e.now());
            let who = if made_up {
                SigningKey::generate()
            } else {
                r.owner_key()
            };
            let theirs = failover(&who, &copied, &hub, now);
            r.write(&by, channel("ours"), None);
            r.requests();
            r.e.found_to_differ();
            r.e.pump();
            let mut entries = r.e.log()[1..].to_vec();
            *entries.last_mut().unwrap() = theirs;
            let mut pages = 0;
            while r
                .e
                .inflight_requests()
                .values()
                .any(|(p, _)| matches!(p, Pending::Split))
                && pages < 9
            {
                let junk = Signed {
                    body: vec![7; 50],
                    ..Default::default()
                };
                let page = pb::Entries {
                    entries: std::mem::replace(&mut entries, vec![junk; 500]),
                    head: Some(pb::Head {
                        sequence: moose_proto::MAX_NUMBER,
                        ..Default::default()
                    }),
                };
                r.answer(|p| matches!(p, Pending::Split), Reply::Entries(page));
                pages += 1;
                let next = r.e.now_ms() + 1_000;
                r.e.set_time(next);
                r.e.pump();
            }
            assert_eq!(pages, if made_up { 1 } else { 2 });
            let events = r.e.take().1;
            assert!(events.contains(&Event::Restored(Restored::Differs)));
        }
    }

    /// It lands as this app, whose log is longer than the copy's, signs in.
    #[test]
    fn a_failover_heard_while_the_log_is_fetched_isnt_passed_over() {
        let mut r = with_copies();
        let by = r.owner_key();
        let copied = r.log().clone();
        let (hub, now) = (r.e.hub_name().to_owned(), r.e.now());
        let theirs = failover(&by, &copied, &hub, now);
        r.write(&by, channel("ours"), None);
        r.e.fetch_entries();
        assert!(r.e.fetching_entries());
        r.e.event(Some(pb::event::Event::EntryAppended(theirs)));
        assert!(r.e.divergence.restoring.split.is_some());
    }

    #[test]
    fn a_server_slow_to_show_its_log_doesnt_keep_the_warning_back() {
        let mut r = with_copies();
        let now = r.e.now_ms();
        r.e.found_to_differ();
        assert!(!r.e.take().1.contains(&Event::Restored(Restored::Differs)));
        assert!(r.e.next_wakeup().unwrap() <= now + 30_000);
        r.e.tick(now + 30_000);
        assert!(r.e.take().1.contains(&Event::Restored(Restored::Differs)));
    }

    /// Two hubs as they take over, with the copy's end at 90: one that gives
    /// the numbers above anew, and one that says so and gives none of them.
    fn both() -> [Hub; 2] {
        let says = Hub {
            says: vec![90],
            ..Hub::default()
        };
        [Hub::default(), says]
    }

    /// What is told besides messages given back.
    fn told(events: &[Event]) -> Vec<&'static str> {
        let all = [
            FILES_LOST,
            QUOTE_LOST,
            PINS_LOST,
            REMOVAL_LOST,
            REMOVAL_OVER,
            RIGHTS_LOST,
            DELETION_LOST,
            DELETION_UNSURE,
            OWN_DELETION_UNSURE,
            DELETION_TOO_LATE,
            REACTIONS_LOST,
        ];
        let said = events.iter().filter_map(|e| match e {
            Event::ChangeLost { message } => all.into_iter().find(|m| message.ends_with(m)),
            _ => None,
        });
        said.collect()
    }

    #[test]
    fn a_moderators_deletion_that_waited_hits_no_other_message() {
        for mut hub in both() {
            let mut r = with_copies();
            let (channel, now) = (r.channel, r.e.now());
            r.e.set_member(true);
            r.e.set_signed_in(true);
            for id in [80, 95] {
                assert!(r.e.change(deletes(id, channel), now * 1_000));
            }
            fails_over(&mut r, HOME);
            restarts(&mut r);
            hub.takes(&mut r, 80, text("meant"), now - HOUR);
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            let another = if hub.says.is_empty() { 95 } else { 1 << 24 };
            hub.takes(&mut r, another, text("another's"), now + 5);
            r.e.set_time((now + 60) * 1_000);
            assert!(asked(&r).is_empty());
            let events = hub.read(&mut r);
            assert_eq!(asked(&r), [deletes(80, channel)]);
            assert!(!events.contains(&Event::MessageDeleted { channel, id: 95 }));
            assert_eq!(told(&events), [DELETION_TOO_LATE]);
        }
    }

    /// Hidden by its number after one failover; the copy of the next lacks it.
    #[test]
    fn what_is_hidden_by_number_hides_no_other_message_after_the_next_failover() {
        for says in [false, true] {
            let mut r = with_copies();
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            let base = r.log().clone();
            r.write(&by, deletes(95, channel), None);
            r.write(&by, deletes(80, channel), None);
            let old = r.e.hub_name().to_owned();
            let ours = failover_to(B, &by, &base, &old, now);
            assert!(r.e.took_over_a_shorter_log(&ours));
            let mut hub = Hub::default();
            for id in [80, 95, 96] {
                hub.takes_as(&mut r, id, text("there"), now - HOUR, [id as u8; 16]);
            }
            if says {
                hub.says = vec![96];
            }
            hub.read(&mut r);
            assert!(asked(&r).contains(&deletes(95, channel)));
            r.e.set_time((now + 2_000) * 1_000);
            fails_over(&mut r, HOME);
            let mut hub = Hub::default();
            hub.takes_as(&mut r, 80, text("there"), now - HOUR, [80; 16]);
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            if says {
                hub.says = vec![96, 90];
            } else {
                hub.takes(&mut r, 95, text("another's"), now + 2_005);
            }
            r.e.set_time((now + 2_060) * 1_000);
            let events = hub.read(&mut r);
            let expected: &[&str] = if says {
                &["there"]
            } else {
                &["there", "another's"]
            };
            assert_eq!(shown(&events), expected);
            let again = asked(&r);
            assert!(again.contains(&deletes(80, channel)));
            assert!(!again.contains(&deletes(95, channel)));
            assert!(events.contains(&Event::MessageDeleted { channel, id: 80 }));
            assert!(!events.contains(&Event::MessageDeleted { channel, id: 95 }));
        }
    }

    /// The newest message that was copied is a reply in a thread; and the
    /// channel's keys take their time.
    #[test]
    fn a_lost_deletion_is_made_again_wherever_the_message_is() {
        for (says, late) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut r = with_copies();
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            let base = r.log().clone();
            r.write(&by, deletes(97, channel), None);
            let old = r.e.hub_name().to_owned();
            let ours = failover(&by, &base, &old, now);
            assert!(r.e.took_over_a_shorter_log(&ours));
            let mut hub = Hub::default();
            hub.takes(&mut r, 80, text("root"), now - HOUR);
            hub.takes_in(&mut r, 80, 97, text("deleted"), now - 60);
            if says {
                hub.says = vec![90];
            }
            if late {
                hub.signs_in(&mut r);
                r.e.tick((now + 60) * 1_000);
                r.e.tick((now + 120) * 1_000);
                assert!(!asked(&r).contains(&deletes(97, channel)));
            }
            let events = hub.read(&mut r);
            assert!(asked(&r).contains(&deletes(97, channel)), "{says} {late}");
            assert!(told(&events).is_empty());
        }
    }

    #[test]
    fn rights_taken_away_before_the_first_of_two_failovers_are_told_of() {
        let kinds = both()
            .into_iter()
            .chain(both())
            .zip([true, true, false, false]);
        for (mut hub, lost) in kinds {
            if !hub.says.is_empty() {
                // Of each failover.
                hub.says = vec![90, 90];
            }
            let mut r = with_copies();
            let (now, by) = (r.e.now(), r.owner_key());
            let role = pb::CreateRole {
                name: "helpers".into(),
                permissions: Permissions::MANAGE_MESSAGES.0,
                ..Default::default()
            };
            r.write(&by, Change::CreateRole(role), None);
            let role = r
                .log()
                .roles
                .iter()
                .find(|(_, role)| role.name == "helpers");
            let role = *role.unwrap().0;
            let base = r.log().clone();
            let fewer = pb::EditRole {
                role,
                permissions: Some(if lost { 0 } else { Permissions::ALL.0 }),
                ..Default::default()
            };
            r.write(&by, Change::EditRole(fewer), None);
            let old = r.e.hub_name().to_owned();
            let first = failover_to(B, &by, &base, &old, now);
            assert!(r.e.took_over_a_shorter_log(&first));
            r.e.set_time((now + 2_000) * 1_000);
            fails_over(&mut r, HOME);
            let events = hub.read(&mut r);
            let said = said(&events);
            assert_eq!(said.len(), usize::from(lost), "{said:?}");
            let named = |s: &String| s.contains("You took permissions from the role helpers");
            assert!(said.iter().all(named), "{said:?}");
        }
    }

    /// Only what undoes a removal ends it: whatever else is said of the same
    /// person, by themselves above all, doesn't.
    #[test]
    fn a_lost_removal_is_over_only_where_it_was_undone() {
        let unban = |m: &[u8]| Change::Unban(pb::Unban { member: m.to_vec() });
        let ban = |m: &[u8]| {
            Change::Ban(pb::Ban {
                member: m.to_vec(),
                ..Default::default()
            })
        };
        let kick = |m: &[u8]| {
            Change::Kick(pb::Kick {
                member: m.to_vec(),
                ..Default::default()
            })
        };
        let hold = |m: &[u8], until| {
            Change::Timeout(pb::Timeout {
                member: m.to_vec(),
                until,
                ..Default::default()
            })
        };
        // What was lost, whether they were let in again since, what came
        // since, and whether the removal is made again.
        for (case, again) in [
            ("ban", true),
            ("ban, they leave", true),
            ("ban, held for an hour", true),
            ("ban, removed and back", true),
            ("ban, banned there and let in", false),
            ("ban and its end", false),
            ("kick", true),
            ("kick, held for an hour", true),
            ("kick, removed and back", false),
            ("hold", true),
            ("hold, made short", false),
        ] {
            let mut r = Read::owned();
            let eve = SigningKey::generate();
            admits(&mut r, &eve);
            copies(&mut r);
            let (now, by) = (r.e.now(), r.owner_key());
            let base = r.log().clone();
            let m = eve.public().to_vec();
            let lost = match case.split([',', ' ']).next().unwrap() {
                "ban" => ban(&m),
                "kick" => kick(&m),
                _ => hold(&m, now + 90_000),
            };
            r.write(&by, lost.clone(), None);
            if case == "ban and its end" {
                r.write(&by, unban(&m), None);
            }
            let old = r.e.hub_name().to_owned();
            let first = failover_to(B, &by, &base, &old, now);
            assert!(r.e.took_over_a_shorter_log(&first));
            let back = |r: &mut Read| {
                let invite = pb::CreateInvite {
                    code_hash: moose_core::community::invite_code_hash(b"again").to_vec(),
                    invitee: m.clone(),
                    ..Default::default()
                };
                r.write(&by, Change::CreateInvite(invite), None);
                let join = pb::Join {
                    invite_code: b"again".to_vec(),
                    identity_document: Some(crate::names::names_keys::document_for(&r.e, &eve)),
                    ..Default::default()
                };
                r.write(&eve, Change::Join(join), None);
            };
            match case.split_once(", ").map_or("", |(_, since)| since) {
                "they leave" => r.write(&eve, Change::Leave(pb::Leave {}), None),
                "held for an hour" => r.write(&by, hold(&m, now + 3_600), None),
                "removed and back" => {
                    r.write(&by, kick(&m), None);
                    back(&mut r);
                }
                "banned there and let in" => {
                    r.write(&by, ban(&m), None);
                    r.write(&by, unban(&m), None);
                    back(&mut r);
                }
                "made short" => r.write(&by, hold(&m, now + 60), None),
                _ => {}
            }
            r.e.set_time((now + 2_000) * 1_000);
            fails_over(&mut r, HOME);
            let events = Hub::default().read(&mut r);
            assert_eq!(asked(&r).contains(&lost), again, "{case}");
            let said = told(&events).contains(&REMOVAL_OVER);
            assert_eq!(said, !again, "{case}");
            assert_eq!(r.e.divergence.lost_before.is_empty(), !again, "{case}");
            if again {
                r.write(&by, lost, None);
                r.e.clear_changes_and_submitted();
                r.e.caught_up();
                assert!(r.e.divergence.lost_before.is_empty() && asked(&r).is_empty());
            }
        }
    }

    /// What ends an invite or a webhook no entry carries over, not even after
    /// one failover; this member's own are made again where this device's log
    /// lost them, and told of where another's did.
    #[test]
    fn a_way_in_closed_just_before_the_failover_is_closed_again() {
        for carried in [false, true] {
            let mut r = with_copies();
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            for n in [1, 2] {
                let hook = pb::CreateWebhook {
                    channel,
                    name: format!("hook {n}"),
                    token_hash: vec![n; 32],
                    ..Default::default()
                };
                r.write(&by, Change::CreateWebhook(hook), None);
            }
            let hooks: Vec<Id> = r.log().webhooks.keys().copied().collect();
            let code_hash = moose_core::community::invite_code_hash(b"open").to_vec();
            let invite = pb::CreateInvite {
                code_hash: code_hash.clone(),
                code_key: SigningKey::generate().public().to_vec(),
                ..Default::default()
            };
            r.write(&by, Change::CreateInvite(invite), None);
            let policy = |to: pb::JoinPolicy| {
                Change::SetCommunity(pb::SetCommunity {
                    join_policy: Some(to.into()),
                    ..Default::default()
                })
            };
            r.write(&by, policy(pb::JoinPolicy::Open), None);
            let base = r.log().clone();
            let ends = [
                Change::RevokeInvite(pb::RevokeInvite { code_hash }),
                Change::DeleteWebhook(pb::DeleteWebhook { webhook: hooks[0] }),
                Change::RotateWebhook(pb::RotateWebhook {
                    webhook: hooks[1],
                    token_hash: vec![3; 32],
                }),
                policy(pb::JoinPolicy::InviteOnly),
            ];
            let from = r.e.log().len();
            for end in &ends {
                r.write(&by, end.clone(), None);
            }
            let lost = r.e.log()[from..].to_vec();
            let old = r.e.hub_name().to_owned();
            let first = failover_to(B, &by, &base, &old, now);
            if carried {
                // This device never heard of them.
                r.e.log_mut().truncate(from);
                r.e.set_community(Some(base));
                r.e.take_entry(&first);
                r.e.move_to(B.0, B.1).unwrap();
                let entries = Change::LostBranch(pb::LostBranch { entries: lost });
                r.write(&by, entries, None);
            } else {
                assert!(r.e.took_over_a_shorter_log(&first));
            }
            for again in [false, true] {
                restarts(&mut r);
                let said = said(&Hub::default().read(&mut r));
                let asked = asked(&r);
                for end in &ends {
                    assert_eq!(asked.contains(end), !carried, "{end:?}");
                }
                assert!(said.is_empty(), "{said:?}");
                // Shown for as long as they stand open, after a restart too.
                let open = r.e.left_open();
                assert_eq!(open.len(), if carried { 4 } else { 0 }, "{again}");
            }
            r.e.clear_changes_and_submitted();
            for end in ends {
                r.write(&by, end, None);
            }
            r.e.caught_up();
            let made = |c: &Change| !matches!(c, Change::LostBranch(_));
            assert!(!asked(&r).iter().any(made));
            assert!(
                r.e.divergence.lost_before.is_empty() && r.e.divergence.lost_carried.is_empty()
            );
        }
    }

    /// All that is said besides messages given back.
    fn said(events: &[Event]) -> Vec<String> {
        let said = events.iter().filter_map(|e| match e {
            Event::ChangeLost { message } => Some(message.clone()),
            Event::Failed {
                message,
                unsent: None,
                ..
            } => Some(message.clone()),
            _ => None,
        });
        said.collect()
    }

    /// `change`, by `by`, is in this device's log alone as the hub fails over
    /// to b.example.
    fn loses(r: &mut Read, by: &SigningKey, changes: &[Change]) -> Vec<Signed> {
        let (base, now, owner) = (r.log().clone(), r.e.now(), r.owner_key());
        let from = r.e.log().len();
        for change in changes {
            r.write(by, change.clone(), None);
        }
        let lost = r.e.log()[from..].to_vec();
        let old = r.e.hub_name().to_owned();
        let moved = failover_to(B, &owner, &base, &old, now);
        assert!(r.e.took_over_a_shorter_log(&moved));
        lost
    }

    /// A failover may undo the entry that bound a key, or bring one that this
    /// app never had: what was certain stays so, and what was seen of somebody else
    /// does too, whatever the log says that they all end up with. One who comes
    /// only now has that log alone.
    #[test]
    fn who_is_behind_a_key_follows_the_log_that_counts() {
        use crate::names::behind::tests::{binds, comes, member, people, reads, says, seen};
        let [key, ada, eve] = people();
        let (honest, made_up) = (Some(&ada), Some(&eve));
        let is = Some(ada.public());
        let (certain, unconfirmed) = ((is, false, true), (None, false, true));
        let (doubted, nobody) = ((is, true, true), (None, true, false));
        for (lost, now, here, newcomer) in [
            (None, None, unconfirmed, unconfirmed),
            (honest, None, certain, unconfirmed),
            (None, honest, certain, certain),
            (honest, honest, certain, certain),
            (made_up, honest, doubted, certain),
            (made_up, None, nobody, unconfirmed),
            // Whoever has the key bound it first, as with one that was stolen
            // before anything bound it: nobody takes it for Ada, here or anywhere.
            (honest, made_up, nobody, nobody),
        ] {
            let mut r = Read::owned();
            comes(&mut r, &key);
            copies(&mut r);
            let (base, time, owner) = (r.log().clone(), r.e.now(), r.owner_key());
            if let Some(who) = lost {
                binds(&mut r, &key, who);
            }
            reads(&mut r.e, &key, &says(&ada, 1, &key));
            let old = r.e.hub_name().to_owned();
            let moved = failover_to(B, &owner, &base, &old, time);
            match lost {
                Some(_) => assert!(r.e.took_over_a_shorter_log(&moved)),
                None => {
                    r.e.take_entry(&moved);
                    assert_eq!(r.log().head_hash, entry_hash(&moved));
                }
            }
            assert!(r.log().bound.is_empty());
            if let Some(who) = now {
                binds(&mut r, &key, who);
            }
            let what = (lost.is_some(), now.is_some());
            assert_eq!(seen(&r.e, &key), here, "{what:?}");
            restarts(&mut r);
            assert_eq!(seen(&r.e, &key), here, "{what:?}");
            // One who comes only now, and reads the same.
            let mut late = r.beside(crate::engine::tests::engine());
            late.e.set_community(r.e.community().cloned());
            reads(&mut late.e, &key, &says(&ada, 1, &key));
            assert_eq!(seen(&late.e, &key), newcomer, "{what:?}");
            // Their app binds it again where that was lost.
            let mut own = member().0;
            own.e.keys_mut().identity = SigningKey::from_seed(&key.to_seed());
            own.e.set_community(r.e.community().cloned());
            own.e.set_member_profile(says(&ada, 1, &key));
            assert_eq!(own.e.own_commitment().is_empty(), now.is_some());
            // At once: whoever else has the key could be first.
            let at = own.e.binding_wakeup().map(|at| at - own.e.now_ms());
            assert_eq!(at.is_some(), now.is_none(), "{what:?}");
            assert!(at.is_none_or(|at| at < 5_000), "{at:?}");
            // And who was too late learns it.
            assert_eq!(own.e.own_key_taken(), newcomer == nobody);
        }
    }

    /// Every way a name is first seen under a member key, and all that can happen
    /// to that key and its member then: what is shown changes only by what the
    /// member's own app writes and by what they sign.
    #[test]
    fn a_name_is_as_certain_as_it_was_whatever_happens_to_its_key() {
        use crate::names::behind::tests::*;
        use crate::names::behind::{Unsure, Written};
        const ADA: &str = "Ada";
        const NEW: &str = "Ada (not confirmed yet)";
        const DOUBTED: &str = "Ada (may be someone else)";
        const NOBODY: &str = "nobody (may be someone else)";
        const EACH: usize = 9;

        struct Now {
            r: Read,
            key: SigningKey,
            recovery: moose_core::identity::RecoveryKey,
            ada: SigningKey,
            /// The log before anything bound the key.
            unbound: Community,
            at: u64,
        }
        // Whose text is read, what it says, and whether the key was bound to Ada
        // (or somebody else) before.
        let way = |n: usize| -> (&str, Now) {
            let mut r = Read::owned();
            let [key, ada, eve] = people();
            let recovery = moose_core::identity::RecoveryKey::generate();
            comes_with(&mut r, &key, &recovery);
            let role = pb::CreateRole {
                name: "helpers".into(),
                ..Default::default()
            };
            let by = r.owner_key();
            r.write(&by, Change::CreateRole(role), None);
            let role = r.log().head_sequence;
            r.write(&by, PeopleRun::roles(&key, &[role]), None);
            copies(&mut r);
            let (unbound, at) = (r.log().clone(), r.e.now());
            let head = r.e.log().last().cloned();
            r.e.advance_now(1_000);
            match n {
                1 | 2 => {}
                7 => binds(&mut r, &key, &eve),
                _ => binds(&mut r, &key, &ada),
            }
            let first = r.first;
            let old = |r: &mut Read, server_time| {
                let head = head.as_ref();
                let written = Written { server_time, head };
                let plain = moose_core::member::profile(&ada, &named(ADA, &ada), &key.public());
                let field = moose_core::names::Field::Profile;
                let sealed = moose_core::names::seal(&first, field, &plain);
                r.e.offer_profile(&key.public(), &[], &sealed, &written);
            };
            let ours = says_as(ADA, &ada, &key);
            let theirs = says_as("Eve", &eve, &key);
            let what = match n {
                0 => {
                    reads(&mut r.e, &key, &ours);
                    "by a profile that opens the binding"
                }
                1 => {
                    reads(&mut r.e, &key, &ours);
                    "with nothing bound yet"
                }
                2 => {
                    old(&mut r, at);
                    r.e = from_before(&r.e);
                    r.e.set_now(at + 1_000);
                    "in a state of 0.17.2"
                }
                3 => {
                    old(&mut r, at);
                    "by a text from before the binding"
                }
                4 => {
                    old(&mut r, at + 9_000);
                    "by a text without a salt since"
                }
                5 => {
                    reads(&mut r.e, &key, &ours);
                    reads(&mut r.e, &key, &theirs);
                    "certain, then contradicted"
                }
                6 => {
                    old(&mut r, at);
                    reads(&mut r.e, &key, &theirs);
                    "unconfirmed, then contradicted"
                }
                7 => {
                    reads(&mut r.e, &key, &ours);
                    "with the key bound to somebody else"
                }
                _ => {
                    reads(&mut r.e, &key, &theirs);
                    "by somebody else's text alone"
                }
            };
            let now = Now {
                r,
                key,
                recovery,
                ada,
                unbound,
                at,
            };
            (what, now)
        };
        // At first and after all that settles nothing; once their app bound the key
        // again; once it wrote; and once they changed keys elsewhere, where this
        // key stayed, and what they signed was read.
        let shows: [[&str; 4]; EACH] = [
            [ADA, ADA, ADA, ADA],
            [NEW, ADA, ADA, NEW],
            [ADA, ADA, ADA, ADA],
            [NEW, NEW, ADA, ADA],
            [NOBODY, NOBODY, ADA, ADA],
            [DOUBTED, DOUBTED, DOUBTED, DOUBTED],
            [NOBODY, NOBODY, DOUBTED, DOUBTED],
            [NOBODY, DOUBTED, DOUBTED, NOBODY],
            [NOBODY, NOBODY, DOUBTED, NOBODY],
        ];
        type Event = (&'static str, fn(&mut Now));
        let settle_nothing: [Event; 8] = [
            ("a start", |_| {}),
            ("a year", |n| n.r.e.advance_now(365 * 86_400)),
            ("leaving", |n| {
                n.r.write(&n.key, Change::Leave(pb::Leave {}), None);
            }),
            ("being removed", |n| {
                let by = n.r.owner_key();
                let kick = pb::Kick {
                    member: n.key.public().to_vec(),
                    ..Default::default()
                };
                n.r.write(&by, Change::Kick(kick), None);
            }),
            ("being banned", |n| {
                let by = n.r.owner_key();
                let ban = pb::Ban {
                    member: n.key.public().to_vec(),
                    ..Default::default()
                };
                n.r.write(&by, Change::Ban(ban), None);
            }),
            ("leaving and coming back", |n| {
                n.r.write(&n.key, Change::Leave(pb::Leave {}), None);
                comes_with(&mut n.r, &n.key, &n.recovery);
            }),
            ("a failover that lost the binding", |n| n.fails()),
            ("one that lost it, and another", |n| {
                n.fails();
                n.fails();
            }),
        ];
        impl Now {
            fn fails(&mut self) {
                let owner = self.r.owner_key();
                // Long after the one before, whatever a start made of the time.
                self.at += 10 * FAILOVER_AFTER_SECONDS;
                let now = self.r.e.now().max(self.at);
                let base = self.unbound.clone();
                let hub = base.hub.as_ref().map(|hub| hub.domain.to_string());
                let old = hub.unwrap_or_else(|| "chat.example".to_owned());
                let to = if old == B.0 { C } else { B };
                let moved = failover_to(to, &owner, &base, &old, now);
                self.r.e.set_now(now);
                if !self.r.e.took_over_a_shorter_log(&moved) {
                    self.r.e.take_entry(&moved);
                }
                assert_eq!(self.r.log().head_hash, entry_hash(&moved));
                self.r.e.set_now(now);
                assert!(self.r.log().bound.is_empty());
                self.unbound = self.r.log().clone();
            }
        }
        for (n, [first, bound_again, wrote, elsewhere]) in shows.into_iter().enumerate() {
            let is = |now: &mut Now, expected: &str, of: &str| {
                let (what, _) = way(n);
                let key = now.key.public();
                assert_eq!(shown(&now.r.e, &key), expected, "seen {what}, {of}");
                restarts(&mut now.r);
                assert_eq!(
                    shown(&now.r.e, &key),
                    expected,
                    "seen {what}, {of}, a start"
                );
            };
            for (of, event) in settle_nothing {
                let (_, mut now) = way(n);
                event(&mut now);
                is(&mut now, first, of);
            }
            // Bound again after a failover, and then heard of.
            let (_, mut now) = way(n);
            now.fails();
            binds(&mut now.r, &now.key, &now.ada);
            is(&mut now, bound_again, "bound again");
            let ours = says_as(ADA, &now.ada, &now.key);
            reads(&mut now.r.e, &now.key, &ours);
            is(&mut now, wrote, "wrote again");
            now.fails();
            is(&mut now, wrote, "wrote again, and one more failover");

            // Other keys, where this one stayed.
            let (_, mut now) = way(n);
            let later = SigningKey::generate();
            reads(&mut now.r.e, &now.key, &says_as(ADA, &later, &now.key));
            let both = now.r.e.both_behind(&now.key.public());
            let counts = both.map_or(later.public(), |(counts, _)| counts.identity_key);
            let settled = now
                .r
                .e
                .settle_behind(&now.key.public(), &counts, &later.public(), true);
            assert_eq!(settled, elsewhere != NOBODY, "{n}");
            is(&mut now, elsewhere, "keys changed where this one stays");

            // Other keys, by which they take part here from now on.
            for owns in [false, true] {
                let (what, mut now) = way(n);
                let (old, member) = (
                    now.key.public(),
                    now.r.log().members[&now.key.public()].clone(),
                );
                assert!(!member.roles.is_empty() && now.at < now.r.e.now());
                if owns {
                    now.r.e.community_mut().as_mut().unwrap().owner = old;
                }
                let [fresh, later] = people();
                let statement =
                    moose_core::identity::sign_rotation(&now.recovery, old, fresh.public(), 2);
                let rotation = pb::RotateIdentity {
                    statement: Some(statement),
                    new_document: Some(moose_core::member::document(
                        &fresh,
                        now.recovery.public(),
                        &named(ADA, &later),
                    )),
                };
                let c = now.r.log();
                let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
                let salt = moose_core::member::salt(&fresh);
                let binding =
                    moose_core::member::commitment(&salt, &fresh.public(), &later.public());
                let entry = moose_core::community::sign_entry_with(
                    &fresh,
                    next,
                    head,
                    now.r.e.now(),
                    Change::RotateIdentity(rotation),
                    None,
                    binding.to_vec(),
                );
                now.r.e.take_entry(&entry);
                let c = now.r.log();
                assert_eq!(c.head_hash, entry_hash(&entry), "{what}");
                let new = &c.members[&fresh.public()];
                assert_eq!(new.roles, member.roles, "{what}");
                assert_eq!(new.joined_at, member.joined_at, "{what}");
                assert_eq!(c.acts_as_owner(&fresh.public()), owns, "{what}");
                assert!(!c.members.contains_key(&old));
                let unread = now.r.e.called(&fresh.public()).unsure;
                assert_eq!(
                    unread,
                    (first != NOBODY).then_some(Unsure::Unread),
                    "{what}"
                );
                reads(&mut now.r.e, &fresh, &says_as(ADA, &later, &fresh));
                assert_eq!(shown(&now.r.e, &fresh.public()), ADA, "{what}");
                if !owns {
                    is(&mut now, first, "the old key once there is a new one");
                    assert_eq!(shown(&now.r.e, &fresh.public()), ADA, "{what}");
                }
            }
        }
    }

    /// The log has no name for whoever takes part under a member key: they are
    /// named by what they wrote, or by their key, with the word beside it.
    #[test]
    fn what_a_failure_undid_names_members_by_what_they_wrote_and_how_certain_that_is() {
        use crate::names::behind::tests::*;
        let mut run = PeopleRun::new(1);
        let admin = SigningKey::from_seed(&run.people[0].to_seed());
        let r = &mut run.r;
        let [ada, bo, cy, dee, one, two] = people();
        for key in [&ada, &bo, &cy, &dee] {
            comes(r, key);
        }
        binds(r, &ada, &one);
        binds(r, &cy, &one);
        reads(&mut r.e, &ada, &says_as("Ada", &one, &ada));
        reads(&mut r.e, &bo, &says_as("Bo", &two, &bo));
        reads(&mut r.e, &cy, &says_as("Eve", &two, &cy));
        let mark = |key: &SigningKey| {
            let address = r.log().members[&key.public()].identity.document();
            address.address.name()[2..8].to_owned()
        };
        let names = [
            "Ada".to_owned(),
            "Bo (not confirmed yet)".to_owned(),
            format!("someone ({}, may be someone else)", mark(&cy)),
            format!("someone unnamed ({})", mark(&dee)),
        ];
        let all = [&ada, &bo, &cy, &dee];
        let kicks = all.map(|key| {
            Change::Kick(pb::Kick {
                member: key.public().to_vec(),
                ..Default::default()
            })
        });
        passed_over_of(r, &admin, kicks.to_vec());
        let open = r.e.left_open();
        assert_eq!(open.len(), all.len());
        for ((key, name), open) in all.iter().zip(&names).zip(&open) {
            let member = open.takes.clone().unwrap().member.unwrap();
            assert_eq!(member, (key.public(), name.clone()));
            let said = format!(" removed {name} just before");
            assert!(open.text.contains(&said), "{}", open.text);
        }
        // Who did something, at the head of what is said of it.
        for (key, name) in all.iter().zip(&names) {
            let said = r.e.was_lost(&kicks[0], &key.public(), "").unwrap();
            let head = match name.strip_prefix("someone") {
                Some(rest) => format!("Someone{rest} removed Ada "),
                None => format!("{name} removed Ada "),
            };
            assert!(said.starts_with(&head), "{said}");
        }
    }

    /// A ban stands for somebody who isn't here, and so may a lost invitation
    /// back: what they wrote names them still.
    #[test]
    fn whoever_left_is_named_by_what_they_wrote_and_how_certain_that_is() {
        use crate::names::behind::tests::*;
        let mut r = Read::owned();
        let [ada, bo, cy, dee, one, two] = people();
        for key in [&ada, &bo, &cy, &dee] {
            comes(&mut r, key);
        }
        binds(&mut r, &ada, &one);
        binds(&mut r, &cy, &one);
        reads(&mut r.e, &ada, &says_as("Ada", &one, &ada));
        reads(&mut r.e, &bo, &says_as("Bo", &two, &bo));
        reads(&mut r.e, &cy, &says_as("Eve", &two, &cy));
        let document = r.log().members[&cy.public()].identity.document();
        let mark = document.address.name()[2..8].to_owned();
        for key in [&ada, &bo, &cy, &dee] {
            r.write(key, Change::Leave(pb::Leave {}), None);
        }
        let doubted = format!("omeone ({mark}, may be someone else)");
        let gone = "omeone who isn't here any more";
        let names = [
            ("Ada".to_owned(), "Ada".to_owned()),
            (
                "Bo (not confirmed yet)".to_owned(),
                "Bo (not confirmed yet)".to_owned(),
            ),
            (format!("s{doubted}"), format!("S{doubted}")),
            (format!("s{gone}"), format!("S{gone}")),
        ];
        let (c, owner) = (r.log().clone(), r.owner_key().public());
        for (key, (within, first)) in [&ada, &bo, &cy, &dee].iter().zip(names) {
            let member = key.public().to_vec();
            let ban = Change::Ban(pb::Ban {
                member: member.clone(),
                ..Default::default()
            });
            let said = r.e.was_lost(&ban, &owner, "").unwrap();
            assert!(
                said.starts_with(&format!("You banned {within} just")),
                "{said}"
            );
            let unban = Change::Unban(pb::Unban { member });
            let said = r.e.stays_out(&c, &unban, &owner).unwrap();
            assert!(
                said.starts_with(&format!("{first} had been let in")),
                "{said}"
            );
        }
    }

    /// Its member's app writes it again by itself.
    #[test]
    fn a_lost_entry_that_only_bound_a_member_key_is_nothing_to_tell() {
        use crate::names::behind::tests::{binding, comes};
        let mut r = Read::owned();
        let (key, ada) = (SigningKey::generate(), SigningKey::generate());
        comes(&mut r, &key);
        copies(&mut r);
        let (base, now, owner) = (r.log().clone(), r.e.now(), r.owner_key());
        let lost = binding(&r, &key, &ada);
        r.e.take_entry(&lost);
        assert_eq!(r.log().bound.len(), 1);
        let old = r.e.hub_name().to_owned();
        let moved = failover_to(B, &owner, &base, &old, now);
        assert!(r.e.took_over_a_shorter_log(&moved));
        assert!(r.log().bound.is_empty());
        let events = Hub::default().read(&mut r);
        assert_eq!(said(&events), [""; 0]);
        assert!(r.e.left_open().is_empty());
        let again = |c: &Change| matches!(c, Change::BindIdentity(_));
        assert!(!asked(&r).iter().any(again));
    }

    /// A removal that a failover carried over is one that a server put back to
    /// before that lacks.
    #[test]
    fn a_removal_carried_over_is_named_where_a_restored_server_lacks_it() {
        let mut r = Read::owned();
        let dave = SigningKey::generate();
        admits(&mut r, &dave);
        copies(&mut r);
        let by = r.owner_key();
        let kick = Change::Kick(pb::Kick {
            member: dave.public().to_vec(),
            ..Default::default()
        });
        let lost = loses(&mut r, &by, std::slice::from_ref(&kick));
        r.e.clear_changes_and_submitted();
        let (after, mut theirs) = (r.log().head_sequence, r.log().clone());
        assert!(theirs.is_member(&dave.public()));
        let entries = Change::LostBranch(pb::LostBranch { entries: lost });
        r.write(&by, entries, None);
        assert!(!r.log().is_member(&dave.public()));
        r.e.take();
        let meanwhile = sign_entry(
            &by,
            after + 1,
            Some(theirs.head_hash),
            r.log().head_time,
            crate::names::names_keys::channel("meanwhile"),
        );
        theirs.apply(&meanwhile).unwrap();
        r.e.found_to_differ();
        r.e.divergence.restoring.split = None;
        r.e.reads_on(after, vec![meanwhile]);
        let is = r.e.went_on().expect("it is asked");
        assert_eq!(is.missing.len(), 1, "{is:?}");
        assert!(is.missing[0].is_in && is.missing[0].again == crate::Again::Here);
    }

    #[test]
    fn a_setting_that_was_lost_is_named_with_its_value() {
        let set = |retention_days, message_timer_seconds| {
            Change::SetCommunity(pb::SetCommunity {
                retention_days,
                message_timer_seconds,
                ..Default::default()
            })
        };
        for (lost, since, expected) in [
            (set(Some(30), None), None, "kept for 30 days"),
            (set(None, Some(86_400)), None, "disappear after 1 day."),
            (set(Some(30), None), Some(set(Some(7), None)), ""),
        ] {
            let mut r = with_copies();
            let by = r.owner_key();
            loses(&mut r, &by, std::slice::from_ref(&lost));
            if let Some(since) = since {
                r.write(&by, since, None);
            }
            let events = Hub::default().read(&mut r);
            let said = said(&events);
            assert_eq!(said.len(), usize::from(!expected.is_empty()), "{said:?}");
            assert!(said.iter().all(|s| s.contains(expected)), "{said:?}");
            assert!(!asked(&r).contains(&lost));
            // Once.
            restarts(&mut r);
            assert!(self::said(&Hub::default().read(&mut r)).is_empty());
        }
    }

    /// What was written there since would go with it.
    #[test]
    fn a_lost_channel_deletion_is_made_again_only_where_nothing_was_written_since() {
        for case in [
            "nothing",
            "a text",
            "a reply",
            "more than was read",
            "no key",
        ] {
            let mut r = with_copies();
            let (now, by, first) = (r.e.now(), r.owner_key(), r.channel);
            r.write(&by, channel("old plans"), None);
            let plans = r.log().head_sequence;
            sent(&mut r, 80, "of old", now - 60);
            r.e.sent_mut().back_mut().unwrap().channel = plans;
            let deletion = Change::DeleteChannel(pb::DeleteChannel { channel: plans });
            loses(&mut r, &by, std::slice::from_ref(&deletion));
            r.e.set_time((now + 60) * 1_000);
            let mut hub = Hub::default();
            r.channel = plans;
            hub.takes(&mut r, 70, text("root"), now - HOUR);
            match case {
                "a text" => hub.takes(&mut r, 99, text("since"), now + 30),
                "a reply" => hub.rows.get_mut(&70).unwrap().last_reply_at = now + 30,
                "more than was read" => {
                    for id in 100..400 {
                        hub.takes(&mut r, id, text("of old"), now - HOUR);
                    }
                }
                _ => {}
            }
            r.channel = first;
            let mut events = hub.read(&mut r);
            assert!(!asked(&r).contains(&deletion), "{case}: not known yet");
            if case == "no key" {
                assert!(said(&events).is_empty() && !r.e.divergence.lost_before.is_empty());
                continue;
            }
            events.append(&mut hub.reads(&mut r, &[first, plans]));
            let again = case == "nothing";
            assert_eq!(asked(&r).contains(&deletion), again, "{case}");
            let said = said(&events);
            assert_eq!(said.len(), usize::from(!again), "{case} {said:?}");
            assert!(said.iter().all(|s| s.contains("old plans")), "{said:?}");
            assert_eq!(r.e.divergence.lost_before.is_empty(), !again);
            // It was meant to be gone.
            assert!(r.e.sent().iter().all(|t| t.channel != plans));
            assert!(given_back(&events).is_empty());
            if !again {
                continue;
            }
            // Somebody writes there before it goes.
            r.e.disconnected();
            r.channel = plans;
            hub.takes(&mut r, 120, text("since"), now + 90);
            r.channel = first;
            r.e.clear_submitted();
            r.e.set_submitting(false);
            hub.reads(&mut r, &[first, plans]);
            assert!(!asked(&r).contains(&deletion));
        }
    }

    /// Else that server goes on getting everything.
    #[test]
    fn a_server_that_was_to_keep_no_copy_is_taken_off_again() {
        let set = |add: &[&str], remove: &[&str]| {
            let all = |of: &[&str]| of.iter().map(|h| (*h).to_owned()).collect();
            Change::ReplicaSet(pb::ReplicaSet {
                add: all(add),
                remove: all(remove),
                homes: pb::ReplicaHomes::Off.into(),
            })
        };
        let c = "c.example";
        for (lost, since, again, names) in [
            (set(&[], &[c]), vec![], Some(set(&[], &[c])), ""),
            (
                set(&[], &[c]),
                vec![set(&[], &[c]), set(&[c], &[])],
                None,
                "",
            ),
            // The one that took over.
            (set(&[], &[B.0]), vec![], None, B.0),
            (set(&[], &[c, B.0]), vec![], Some(set(&[], &[c])), ""),
        ] {
            let mut r = with_copies();
            let by = r.owner_key();
            loses(&mut r, &by, std::slice::from_ref(&lost));
            for change in since {
                r.write(&by, change, None);
            }
            let mut events = Vec::new();
            for _ in 0..2 {
                restarts(&mut r);
                events.append(&mut Hub::default().read(&mut r));
                let sets = asked(&r).into_iter();
                let sets: Vec<_> = sets
                    .filter(|c| matches!(c, Change::ReplicaSet(_)))
                    .collect();
                assert_eq!(sets, Vec::from_iter(again.clone()));
            }
            let said = said(&events);
            assert_eq!(said.len(), usize::from(!names.is_empty()), "{said:?}");
            assert!(said.iter().all(|s| s.contains(names)));
            if let Some(again) = again {
                r.e.clear_changes_and_submitted();
                r.write(&by, again, None);
                Hub::default().read(&mut r);
                let carries = |c: &Change| matches!(c, Change::LostBranch(_));
                assert!(r.e.divergence.lost_before.is_empty() && asked(&r).iter().all(carries));
            }
        }
    }

    /// An admin besides the owner, with a webhook of the owner's.
    fn with_an_admin() -> (Read, SigningKey, Id) {
        let mut r = Read::owned();
        let eve = SigningKey::generate();
        admits(&mut r, &eve);
        copies(&mut r);
        let by = r.owner_key();
        let role = pb::CreateRole {
            name: "helpers".into(),
            permissions: Permissions::ALL.0,
            ..Default::default()
        };
        r.write(&by, Change::CreateRole(role), None);
        let role = r.log().head_sequence;
        let hook = pb::CreateWebhook {
            channel: r.channel,
            name: "news".into(),
            token_hash: vec![1; 32],
            ..Default::default()
        };
        r.write(&by, Change::CreateWebhook(hook), None);
        let hook = r.log().head_sequence;
        let roles = pb::SetMemberRoles {
            member: eve.public().to_vec(),
            roles: vec![role],
        };
        r.write(&by, Change::SetMemberRoles(roles), None);
        (r, eve, hook)
    }

    fn offers(r: &mut Read, entries: Vec<Signed>) {
        let side = pb::LostBranch { entries };
        r.e.event(Some(pb::event::Event::LostBranch(side)));
    }

    /// One dated later than now would else be offered every second, and all
    /// other changes would wait behind it.
    #[test]
    fn a_lost_side_the_server_takes_only_later_holds_up_nothing_else() {
        let (mut r, eve, _) = with_an_admin();
        r.e.set_signed_in(true);
        r.e.set_member(true);
        let now = r.e.now();
        loses(&mut r, &eve, &[self::channel("plans")]);
        // As an app started with its clock behind.
        r.e.set_now(now - 7_200);
        r.e.set_now_ms((now - 7_200) * 1_000);
        r.e.take();
        r.e.carry_lost_branch();
        r.e.submit_next();
        let carries = |r: &Read| {
            let lost = |c: &Change| matches!(c, Change::LostBranch(_));
            asked(r).iter().any(lost)
        };
        for told in [vec!["later".to_owned()], vec![]] {
            assert!(carries(&r));
            let later = pb::Error {
                code: pb::ErrorCode::NotPermitted.into(),
                message: "later".into(),
                ..Default::default()
            };
            r.e.pump();
            r.answer(|p| matches!(p, Pending::Submit(_)), Reply::Error(later));
            assert_eq!(said(&r.e.take().1), told);
            assert!(!carries(&r) && !r.e.divergence.lost_branch.is_empty());
            let other = self::channel("other");
            r.e.changes_mut().push_back(other.clone().into());
            r.e.submit_next();
            assert_eq!(asked(&r), [other]);
            r.e.clear_changes_and_submitted();
            r.e.set_submitting(false);
            r.e.clear_pending_requests();
            let at = r.e.divergence.carries_at.unwrap();
            assert!(r.e.next_wakeup().unwrap() <= at);
            r.e.tick(at - 1);
            assert!(!carries(&r));
            r.e.tick(at);
        }
        assert!(carries(&r));
    }

    /// Whoever's it is, the whole side goes over at once; what counts for
    /// nothing here is listed for who may do it.
    #[test]
    fn what_somebody_may_not_do_any_more_is_carried_over_and_listed() {
        let role_of =
            |r: &Read, eve: &SigningKey| *r.log().members[&eve.public()].roles.first().unwrap();
        for case in [
            "may still",
            "lost the role",
            "the role is gone",
            "the role gives less",
            "timed out",
            "removed",
            "let in again",
        ] {
            for first in [false, true] {
                let (mut r, eve, _) = with_an_admin();
                let people: [SigningKey; 3] = std::array::from_fn(|_| SigningKey::generate());
                { people.iter() }.for_each(|p| admits(&mut r, p));
                let by = r.owner_key();
                let kick = |who: &SigningKey| {
                    Change::Kick(pb::Kick {
                        member: who.public().to_vec(),
                        ..Default::default()
                    })
                };
                let role = role_of(&r, &eve);
                let (base, now) = (r.log().clone(), r.e.now());
                let from = r.e.log().len();
                if !first {
                    r.write(&by, kick(&people[0]), None);
                }
                r.write(&eve, kick(&people[1]), None);
                r.write(&by, kick(&people[2]), None);
                let lost = r.e.log()[from..].to_vec();
                let old = r.e.hub_name().to_owned();
                let moved = failover_to(B, &by, &base, &old, now);
                assert!(r.e.took_over_a_shorter_log(&moved));
                let since = match case {
                    "lost the role" => Some(Change::SetMemberRoles(pb::SetMemberRoles {
                        member: eve.public().to_vec(),
                        roles: vec![],
                    })),
                    "the role is gone" => Some(Change::DeleteRole(pb::DeleteRole { role })),
                    "the role gives less" => Some(Change::EditRole(pb::EditRole {
                        role,
                        permissions: Some(Permissions::MANAGE_SERVER.0),
                        ..Default::default()
                    })),
                    "timed out" => Some(Change::Timeout(pb::Timeout {
                        member: eve.public().to_vec(),
                        until: now + 600,
                        ..Default::default()
                    })),
                    "removed" => Some(kick(&eve)),
                    _ => None,
                };
                if let Some(since) = since {
                    r.write(&by, since, None);
                }
                if case == "let in again" {
                    r.write(&by, kick(&people[1]), None);
                    // By another invite than the one used up.
                    let who = &people[1];
                    let key = who.public();
                    let joined = r.e.log().iter().filter_map(decode_entry);
                    let mut joined = joined.filter(|e| e.author == key.to_vec());
                    let Some(Change::Join(mut join)) = joined.next().and_then(|e| e.change) else {
                        panic!("they joined");
                    };
                    join.invite_code = b"back".to_vec();
                    let invite = pb::CreateInvite {
                        code_hash: moose_core::community::invite_code_hash(b"back").to_vec(),
                        invitee: key.to_vec(),
                        ..Default::default()
                    };
                    r.write(&by, Change::CreateInvite(invite), None);
                    r.write(who, Change::Join(join), None);
                }
                let mut hub = Hub::default();
                let events = hub.read(&mut r);
                let at = format!("{case} {first}");
                assert!(said(&events).is_empty(), "{at} {:?}", said(&events));
                let entries = lost.clone();
                let carries = Change::LostBranch(pb::LostBranch { entries });
                assert_eq!(asked(&r), std::slice::from_ref(&carries), "{at}");
                r.write(&by, carries, None);
                r.e.clear_changes_and_submitted();
                hub.read(&mut r);
                assert!(asked(&r).is_empty(), "{at} {:?}", asked(&r));
                let there = |who: &SigningKey| r.log().is_member(&who.public());
                assert!(!there(&people[2]) && first == there(&people[0]), "{at}");
                let counts = case == "may still";
                assert_eq!(there(&people[1]), !counts, "{at}");
                let open = r.e.left_open();
                assert_eq!(open.len(), usize::from(!counts), "{at} {open:?}");
                if let [open] = &open[..] {
                    assert_eq!((open.way, open.by), (WayIn::Taken, eve.public()));
                    let again = open.text.contains("let in again");
                    assert_eq!(again, case == "let in again", "{at} {}", open.text);
                }
            }
        }
    }

    /// The role that a change among it names was made there as well.
    #[test]
    fn a_ban_after_a_role_was_made_and_used_is_carried_over_and_nobody_accused() {
        for used in ["given", "denied something"] {
            for theirs in [false, true] {
                let mut r = if theirs {
                    Read::joined()
                } else {
                    Read::owned()
                };
                if theirs {
                    ends_its_invite(&mut r);
                }
                let (carol, dave) = (SigningKey::generate(), SigningKey::generate());
                let by = r.owner_key();
                admits(&mut r, &carol);
                admits(&mut r, &dave);
                copies(&mut r);
                let role = |name: &str| {
                    Change::CreateRole(pb::CreateRole {
                        name: name.into(),
                        ..Default::default()
                    })
                };
                let gets = |role| {
                    Change::SetMemberRoles(pb::SetMemberRoles {
                        member: carol.public().to_vec(),
                        roles: vec![role],
                    })
                };
                r.write(&by, role("regular"), None);
                let regular = r.log().head_sequence;
                r.write(&by, gets(regular), None);
                let made = r.log().head_sequence + 1;
                let uses = match used {
                    "given" => gets(made),
                    _ => Change::SetOverwrite(pb::SetOverwrite {
                        target: Some(pb::set_overwrite::Target::Channel(r.channel)),
                        subject: Some(pb::set_overwrite::Subject::Role(made)),
                        deny: Permissions::SEND_MESSAGES.0,
                        ..Default::default()
                    }),
                };
                let ban = Change::Ban(pb::Ban {
                    member: dave.public().to_vec(),
                    ..Default::default()
                });
                let lost = loses(&mut r, &by, &[role("guests"), uses, ban]);
                r.e.take();
                let events = Hub::default().read(&mut r);
                let at = format!("{used} {theirs}");
                assert!(said(&events).is_empty(), "{at} {:?}", said(&events));
                let carries = Change::LostBranch(pb::LostBranch { entries: lost });
                assert_eq!(asked(&r), std::slice::from_ref(&carries), "{at}");
                r.write(&by, carries, None);
                assert!(!r.log().is_member(&dave.public()), "{at}");
                let told = said(&r.e.take().1);
                assert!(told.is_empty(), "{at} {told:?}");
            }
        }
    }

    /// Taken away by whoever may not do that here any more: it stands, and is
    /// listed for who may, also when they get the right later, for one press.
    #[test]
    fn what_its_author_may_not_take_away_here_is_listed_for_who_may() {
        for owned in [true, false] {
            let mut r = if owned { Read::owned() } else { Read::joined() };
            if !owned {
                ends_its_invite(&mut r);
            }
            let (eve, carol) = (SigningKey::generate(), SigningKey::generate());
            admits(&mut r, &eve);
            admits(&mut r, &carol);
            copies(&mut r);
            let by = r.owner_key();
            let role = pb::CreateRole {
                name: "helpers".into(),
                permissions: Permissions::KICK_MEMBERS.0,
                ..Default::default()
            };
            r.write(&by, Change::CreateRole(role), None);
            let role = r.log().head_sequence;
            let gets = |who: &[u8], roles: &[Id]| {
                Change::SetMemberRoles(pb::SetMemberRoles {
                    member: who.to_vec(),
                    roles: roles.to_vec(),
                })
            };
            let eves = eve.public().to_vec();
            r.write(&by, gets(&eves, &[role]), None);
            let kick = Change::Kick(pb::Kick {
                member: carol.public().to_vec(),
                ..Default::default()
            });
            let lost = loses(&mut r, &eve, std::slice::from_ref(&kick));
            (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
            r.write(&by, gets(&eves, &[]), None);
            r.e.take();
            let carried = Change::LostBranch(pb::LostBranch { entries: lost });
            r.write(&by, carried, None);
            assert!(r.log().is_member(&carol.public()));
            let mut hub = Hub::default();
            hub.read(&mut r);
            if !owned {
                assert!(r.e.left_open().is_empty());
                restarts(&mut r);
                let me = r.e.identity().to_vec();
                r.write(&by, gets(&me, &[role]), None);
                hub.read(&mut r);
            }
            restarts(&mut r);
            hub.read(&mut r);
            let open = r.e.left_open();
            assert_eq!(open.len(), 1, "{owned} {open:?}");
            assert_eq!((open[0].way, open[0].by), (WayIn::Taken, eve.public()));
            assert!(
                open[0].text.contains("no longer had the right"),
                "{}",
                open[0].text
            );
            assert!(r.e.take_again(&open[0].id, r.e.now_ms()));
            let again = asked(&r).into_iter().find(|c| matches!(c, Change::Kick(_)));
            r.write(&by, again.unwrap(), None);
            assert!(r.e.left_open().is_empty() && !r.log().is_member(&carol.public()));
        }
    }

    /// What was carried in from a side that lost: the changes `all` of `by`, which
    /// don't count here.
    fn passed_over_of(r: &mut Read, by: &SigningKey, all: Vec<Change>) -> Vec<Signed> {
        let role = r.log().members[&by.public()].roles.clone();
        let lost = loses(r, by, &all);
        (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
        let owner = r.owner_key();
        r.write(&owner, PeopleRun::roles(by, &[]), None);
        let entries = lost.clone();
        r.write(&owner, Change::LostBranch(pb::LostBranch { entries }), None);
        r.e.make_lost_changes_again();
        assert!(!role.is_empty());
        lost
    }

    /// What the side itself undid later is not left open, though that came with
    /// another part.
    #[test]
    fn what_a_later_part_undoes_is_not_left_open() {
        for nth in 0..3 {
            let mut run = PeopleRun::new(1);
            let owner = run.r.owner_key();
            let [admin, carol] = [0, 1].map(|n| SigningKey::from_seed(&run.people[n].to_seed()));
            let r = &mut run.r;
            let member = carol.public().to_vec();
            let timeout = |until| {
                Change::Timeout(pb::Timeout {
                    member: member.clone(),
                    until,
                    ..Default::default()
                })
            };
            let (takes, gives) = match nth {
                0 => (
                    Change::Ban(pb::Ban {
                        member: member.clone(),
                        ..Default::default()
                    }),
                    Change::Unban(pb::Unban {
                        member: member.clone(),
                    }),
                ),
                1 => (timeout(r.e.now() + 86_400), timeout(0)),
                _ => (
                    PeopleRun::roles(&carol, &[]),
                    PeopleRun::roles(&carol, &[run.regular]),
                ),
            };
            let base = r.log().clone();
            let from = r.e.log().len();
            r.write(&admin, takes, None);
            r.write(&owner, gives, None);
            let lost: Vec<Signed> = r.e.log()[from..].to_vec();
            let old = r.e.hub_name().to_owned();
            let moved = failover_to(B, &owner, &base, &old, r.e.now());
            assert!(r.e.took_over_a_shorter_log(&moved));
            (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
            r.write(&owner, PeopleRun::roles(&admin, &[]), None);
            for (part, left) in lost.chunks(1).zip([1, 0]) {
                let entries = part.to_vec();
                r.write(&owner, Change::LostBranch(pb::LostBranch { entries }), None);
                r.e.make_lost_changes_again();
                assert_eq!(r.e.left_open().len(), left, "{nth}");
            }
        }
    }

    /// Who was forgiven before an earlier server failed, and is out or without a
    /// role all the same, stands there until the owner does it or leaves it so.
    #[test]
    fn what_was_given_back_before_an_earlier_server_failed_is_listed() {
        for nth in 0..3 {
            let mut run = PeopleRun::new(1);
            let owner = run.r.owner_key();
            let [admin, carol, dave] =
                [0, 1, 2].map(|n| SigningKey::from_seed(&run.people[n].to_seed()));
            let (r, regular) = (&mut run.r, run.regular);
            let member = carol.public().to_vec();
            let code = b"again".to_vec();
            let invite = pb::CreateInvite {
                code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                invitee: member.clone(),
                ..Default::default()
            };
            r.write(&owner, Change::CreateInvite(invite), None);
            let unbans = Change::Unban(pb::Unban {
                member: member.clone(),
            });
            let joins = Change::Join(pb::Join {
                invite_code: code,
                identity_document: Some(PeopleRun::document(1, &carol)),
                ..Default::default()
            });
            let (by, takes, gives) = match nth {
                0 => {
                    let ban = pb::Ban {
                        member: member.clone(),
                        ..Default::default()
                    };
                    (&owner, Change::Ban(ban), unbans.clone())
                }
                1 => {
                    let roles = PeopleRun::roles(&carol, &[regular]);
                    (&owner, PeopleRun::roles(&carol, &[]), roles)
                }
                _ => {
                    let kick = pb::Kick {
                        member: member.clone(),
                        ..Default::default()
                    };
                    (&carol, Change::Kick(kick), joins)
                }
            };
            let fails = |r: &mut Read, base: &Community, to| {
                let old = r.e.hub_name().to_owned();
                let moved = failover_to(to, &owner, base, &old, r.e.now());
                assert!(r.e.took_over_a_shorter_log(&moved));
                (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
            };
            let carries = |entries: &[Signed]| {
                Change::LostBranch(pb::LostBranch {
                    entries: entries.to_vec(),
                })
            };
            let (base, from) = (r.log().clone(), r.e.log().len());
            r.write(&admin, takes, None);
            r.write(by, gives, None);
            let first: Vec<Signed> = r.e.log()[from..].to_vec();
            fails(r, &base, B);
            let (base, from) = (r.log().clone(), r.e.log().len());
            let next = base.head_sequence + 1;
            let alone = carries(&first[..1]);
            let alone = sign_entry(&dave, next, Some(base.head_hash), r.e.now(), alone);
            // Who had taken it could not there.
            let timeout = pb::Timeout {
                member: admin.public().to_vec(),
                until: r.e.now() + 86_400,
                ..Default::default()
            };
            r.write(&owner, Change::Timeout(timeout), None);
            r.write(&owner, carries(&first), None);
            let real: Vec<Signed> = r.e.log()[from..].to_vec();
            fails(r, &base, C);
            r.write(&owner, carries(&[alone]), None);
            assert!(r.e.left_open().is_empty(), "{nth}");
            r.write(&owner, carries(&real), None);
            r.e.make_lost_changes_again();
            let open = r.e.left_open();
            assert_eq!(open.len(), 1, "{nth}");
            assert_eq!((open[0].way, open[0].by), (WayIn::Given, by.public()));
            let gives = open[0].gives.clone().unwrap();
            assert_eq!(gives.member.unwrap().0, carol.public());
            let what = [Taking::Ban, Taking::Roles, Taking::Member][nth];
            assert_eq!(gives.what, what);
            assert!(nth == 2 || open[0].text.contains(" though you had "));
            // Looked for anew, as when the app starts, it is the same.
            r.e.divergence.given_before = None;
            r.e.looks_for_given();
            assert_eq!(r.e.left_open(), open);
            assert_eq!(r.e.take_again(&open[0].id, r.e.now_ms()), nth < 2);
            match nth {
                0 => assert_eq!(asked(r), [unbans]),
                1 => {
                    let back = PeopleRun::roles(&carol, &[regular]);
                    assert_eq!(asked(r), std::slice::from_ref(&back));
                    r.write(&owner, back, None);
                    assert!(r.e.left_open().is_empty());
                }
                _ => assert_eq!(asked(r), []),
            }
            r.e.let_be(&open[0].id);
            assert!(r.e.left_open().is_empty(), "{nth}");
        }
    }

    /// The sentences read right of this member, of somebody without a name and of
    /// several roles.
    #[test]
    fn what_was_given_back_before_reads_right() {
        let nameless = format!("{SOMEONE} (abcdef)");
        let (carol, nameless) = (Some("Carol"), Some(nameless.as_str()));
        for (what, who, by, roles, says) in [
            (
                Taking::Ban,
                carol,
                None,
                &[][..],
                "Carol is banned here, though you had lifted that before an earlier takeover.",
            ),
            (
                Taking::Ban,
                nameless,
                nameless,
                &[],
                "Someone (abcdef) is banned here, though someone (abcdef) had lifted that before an earlier takeover.",
            ),
            (
                Taking::Roles,
                None,
                carol,
                &["Helper"],
                "You are without the role Helper here, though Carol had given it back before an earlier takeover.",
            ),
            (
                Taking::Roles,
                carol,
                None,
                &["A", "B"],
                "Carol is without the roles A, B here, though you had given them back before an earlier takeover.",
            ),
            (
                Taking::Member,
                carol,
                carol,
                &[],
                "Carol is not a member here, though they had been let in again before an earlier takeover. Invite them if they should be here.",
            ),
        ] {
            assert_eq!(given_text(what, who, by, roles), says);
        }
    }

    /// The press takes what whoever may not here would have taken, and leaves
    /// what was given since; the parts of it are told with their names.
    #[test]
    fn a_press_takes_what_was_taken_there_and_nothing_given_since() {
        let mut run = PeopleRun::new(1);
        let owner = run.r.owner_key();
        let [admin, carol] = [0, 1].map(|n| SigningKey::from_seed(&run.people[n].to_seed()));
        let (r, regular) = (&mut run.r, run.regular);
        passed_over_of(r, &admin, vec![PeopleRun::roles(&carol, &[])]);
        let role = pb::CreateRole {
            name: "more".into(),
            ..Default::default()
        };
        r.write(&owner, Change::CreateRole(role), None);
        let more = r.log().head_sequence;
        r.write(&owner, PeopleRun::roles(&carol, &[regular, more]), None);
        let open = r.e.left_open();
        let takes = open[0].takes.clone().unwrap();
        assert_eq!(takes.what, Taking::Roles);
        assert_eq!(takes.member.unwrap().0, carol.public());
        assert_eq!(takes.roles, [(regular, "regulars".to_owned())]);
        assert!(!open[0].let_in_again && open.len() == 1);
        assert!(r.e.take_again(&open[0].id, r.e.now_ms()));
        assert_eq!(asked(r), [PeopleRun::roles(&carol, &[more])]);
        // Taken and given again since, it is the owner's own doing.
        r.write(&owner, PeopleRun::roles(&carol, &[more]), None);
        r.write(&owner, PeopleRun::roles(&carol, &[regular]), None);
        assert!(r.e.left_open().is_empty());
    }

    /// Somebody who changed keys on the side that lost was removed there by one
    /// who may not here; with their key here, and the one there. They may be
    /// here by that as well.
    fn removed_by_the_key_changed_to(also_here: bool) -> (PeopleRun, PublicKey, SigningKey) {
        let mut run = PeopleRun::new(1);
        let admin = SigningKey::from_seed(&run.people[0].to_seed());
        let there = SigningKey::from_seed(&[77; 32]);
        let here = run.people[1].public();
        let now = run.r.e.now();
        let recovery = PeopleRun::recovery(1);
        let statement = moose_core::identity::sign_rotation(&recovery, here, there.public(), now);
        let rotates = Change::RotateIdentity(pb::RotateIdentity {
            statement: Some(statement),
            new_document: Some(PeopleRun::document(1, &there)),
        });
        let (base, owner) = (run.r.log().clone(), run.r.owner_key());
        let from = run.r.e.log().len();
        run.r.write(&there, rotates, None);
        let kick = Change::Kick(pb::Kick {
            member: there.public().to_vec(),
            ..Default::default()
        });
        run.r.write(&admin, kick, None);
        let entries = run.r.e.log()[from..].to_vec();
        let old = run.r.e.hub_name().to_owned();
        let moved = failover_to(B, &owner, &base, &old, now);
        assert!(run.r.e.took_over_a_shorter_log(&moved));
        (
            run.r.e.divergence.lost_branch,
            run.r.e.divergence.lost_before,
        ) = Default::default();
        run.r.write(&owner, PeopleRun::roles(&admin, &[]), None);
        if also_here {
            let code = b"other".to_vec();
            let invite = pb::CreateInvite {
                code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                invitee: there.public().to_vec(),
                ..Default::default()
            };
            run.r.write(&owner, Change::CreateInvite(invite), None);
            let join = pb::Join {
                invite_code: code,
                identity_document: Some(PeopleRun::document(1, &there)),
                ..Default::default()
            };
            run.r.write(&there, Change::Join(join), None);
        }
        run.r
            .write(&owner, Change::LostBranch(pb::LostBranch { entries }), None);
        run.r.e.make_lost_changes_again();
        (run, here, there)
    }

    /// One who changed keys is who they are, by the name they have.
    #[test]
    fn one_who_changed_keys_is_listed_by_who_they_are_here() {
        let (mut run, here, _) = removed_by_the_key_changed_to(false);
        let open = run.r.e.left_open();
        let takes = open[0].takes.as_ref().unwrap();
        let (who, name) = takes.member.clone().unwrap();
        assert_eq!((who, &name[..]), (here, "Person 1"));
        assert!(
            open[0].text.contains("removed Person 1 just"),
            "{}",
            open[0].text
        );
        assert!(run.r.e.take_again(&open[0].id.clone(), run.r.e.now_ms()));
        let asked = asked(&run.r);
        assert!(matches!(&asked[..], [Change::Kick(k)] if k.member == here.to_vec()));
    }

    /// Here by the other key as well, they are listed until they are out by
    /// both.
    #[test]
    fn one_who_is_here_by_two_keys_is_listed_until_out_by_both() {
        let (mut run, here, there) = removed_by_the_key_changed_to(true);
        let owner = run.r.owner_key();
        for left in [1, 0] {
            let open = run.r.e.left_open();
            assert_eq!(open.len(), 1, "{left}");
            run.r.e.clear_changes_and_submitted();
            assert!(run.r.e.take_again(&open[0].id, run.r.e.now_ms()));
            let [again] = &asked(&run.r)[..] else {
                panic!("one at a time");
            };
            run.r.write(&owner, again.clone(), None);
            let still = [here, there.public()].map(|key| run.r.log().is_member(&key));
            assert_eq!(still.iter().filter(|here| **here).count(), left);
        }
        assert!(run.r.e.left_open().is_empty());
    }

    /// Nobody has what others took away forgotten by taking much away.
    #[test]
    fn many_by_one_member_push_only_their_own_from_the_list() {
        let (one, many) = (SigningKey::generate(), SigningKey::generate());
        let by = |who: &SigningKey, n: u64| {
            let leaves = Change::Leave(pb::Leave {});
            sign_entry(who, n, Some([1; 32]), 1_000, leaves)
        };
        let mut all = vec![by(&one, 1)];
        all.extend((2..140).map(|n| by(&many, n)));
        trim_open(&mut all, &SigningKey::generate().public());
        assert_eq!(all.len(), LEFT_OPEN_KEPT);
        assert_eq!(all[0], by(&one, 1));
        assert_eq!(all[1], by(&many, 41));
    }

    /// An app that reads the log for the first time a month later lists nothing
    /// of it any more.
    #[test]
    fn what_was_passed_over_long_ago_is_not_listed() {
        for (days, listed) in [(29, 1), (31, 0)] {
            let mut run = PeopleRun::new(1);
            let [admin, carol] = [0, 1].map(|n| SigningKey::from_seed(&run.people[n].to_seed()));
            let r = &mut run.r;
            let kick = Change::Kick(pb::Kick {
                member: carol.public().to_vec(),
                ..Default::default()
            });
            let lost = passed_over_of(r, &admin, vec![kick]);
            r.e.divergence.unsettled.left_open.clear();
            r.e.divergence.unsettled.told.clear();
            r.e.advance_now(days * 86_400);
            let passed = lost.clone();
            r.e.lost_were_carried(&lost, &passed);
            r.e.make_lost_changes_again();
            assert_eq!(r.e.left_open().len(), listed, "{days}");
        }
    }

    /// As large as one gets, a part that this side carried itself is carried
    /// on.
    #[test]
    fn a_side_that_carried_a_full_part_is_carried_over_whole() {
        let mut run = PeopleRun::new(1);
        let (owner, now) = (run.r.owner_key(), run.r.e.now());
        let r = &mut run.r;
        let topic = |n: usize, length: usize| {
            Change::CreateChannel(pb::CreateChannel {
                name: format!("channel-{n:02}"),
                topic: "t".repeat(length),
                ..Default::default()
            })
        };
        let base = r.log().clone();
        let from = r.e.log().len();
        r.write(&owner, topic(0, 900), None);
        let one = moose_proto::Message::encoded_len(&r.e.log()[from]);
        let each = (LOST_PART - one) / 11 - (one - 900);
        (1..12).for_each(|n| r.write(&owner, topic(n, each), None));
        let first = r.e.log()[from..].to_vec();
        let size: usize = first.iter().map(moose_proto::Message::encoded_len).sum();
        assert!((LOST_PART - 100..=LOST_PART).contains(&size), "{size}");
        let old = r.e.hub_name().to_owned();
        let moved = failover_to(C, &owner, &base, &old, now);
        assert!(r.e.took_over_a_shorter_log(&moved));
        (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
        let carries = Change::LostBranch(pb::LostBranch { entries: first });
        let kick = Change::Kick(pb::Kick {
            member: run.people[1].public().to_vec(),
            ..Default::default()
        });
        // By another, as this app makes its own again.
        let (base, from) = (r.log().clone(), r.e.log().len());
        r.write(&owner, carries, None);
        r.write(&run.people[0], kick, None);
        assert!(moose_proto::Message::encoded_len(&r.e.log()[from]) > LOST_PART);
        let old = r.e.hub_name().to_owned();
        assert!(r.e.took_over_a_shorter_log(&failover_to(B, &owner, &base, &old, now)));
        while run.reads() {}
        assert!(!run.r.log().is_member(&run.people[1].public()));
        assert!(run.said.is_empty(), "{:?}", run.said);
    }

    const LOST_PART: usize = crate::LOST_PART_BYTES;

    /// Posts that waited while no app was there are asked for once the log is
    /// read, which says who may pass them on.
    #[test]
    fn an_app_that_starts_with_no_log_asks_for_the_posts_that_wait() {
        let (r, _, webhook) = with_an_admin();
        let (channel, log) = (r.channel, r.e.log().to_vec());
        let keys = crate::Keys {
            identity: r.owner_key(),
            device: SigningKey::from_seed(&r.e.keys().device.to_seed()),
            document: r.e.keys().document.clone(),
            certificate: r.e.keys().certificate.clone(),
        };
        let mut e = Engine::new(keys, r.e.hub_name(), crate::Intent::SignIn).unwrap();
        e.set_time(r.e.now_ms());
        let posts = |e: &mut Engine| {
            e.pump();
            let asks = |p: &Pending| matches!(p, Pending::WebhookPosts);
            e.inflight_requests().values().any(|(p, _)| asks(p))
        };
        let ready = pb::Ready {
            member: true,
            ..Default::default()
        };
        e.server_ready(ready);
        assert!(!posts(&mut e), "asked for before anything says what it may");
        let head = pb::Head {
            sequence: log.len() as u64 - 1,
            hash: entry_hash(log.last().unwrap()).to_vec(),
            ..Default::default()
        };
        e.entries(pb::Entries {
            entries: log,
            head: Some(head),
        });
        assert!(posts(&mut e));
        e.take_posts(vec![pb::WebhookPost {
            id: 5,
            webhook,
            channel,
            content: "build failed".into(),
            received_at: 0,
        }]);
        assert_eq!(e.outbox().queue(channel).len(), 1);
    }

    /// Each of many things lost is told of, and stays until it is read.
    #[test]
    fn all_that_was_lost_at_once_is_told_of() {
        let mut r = with_copies();
        let by = r.owner_key();
        let set = |retention_days, message_timer_seconds| {
            Change::SetCommunity(pb::SetCommunity {
                retention_days,
                message_timer_seconds,
                ..Default::default()
            })
        };
        r.write(&by, set(None, Some(86_400)), None);
        loses(&mut r, &by, &[set(Some(30), None), set(None, Some(0))]);
        let events = Hub::default().read(&mut r);
        let lost = events.iter().filter_map(|e| match e {
            Event::ChangeLost { message } => Some(message.as_str()),
            _ => None,
        });
        let lost: Vec<&str> = lost.collect();
        assert_eq!(lost.len(), 2, "{lost:?}");
        assert!(lost[1].contains("not to disappear") && lost[1].contains("they disappear after"));
    }

    /// Readers see when it was first sent, also after a second failover.
    #[test]
    fn a_text_sent_again_says_when_it_was_first_sent() {
        let mut r = with_copies();
        let first = r.e.now() - 600;
        sent(&mut r, 100, "lost", first);
        for to in [HOME, B] {
            fails_over(&mut r, to);
            Hub::default().read(&mut r);
            let Some(Outgoing::Text(t)) = r.e.outbox().queue(r.channel).front() else {
                panic!("it goes again");
            };
            let Some(pb::content::Kind::Text(text)) = &t.content.kind else {
                panic!("it is a text");
            };
            assert_eq!(text.first_sent_at, first);
            let again = Queued {
                queued_at: r.e.now(),
                ..t.clone()
            };
            let mut hub = Hub::default();
            let now = r.e.now();
            hub.takes(&mut r, 150, again.content.clone(), now);
            let events = hub.read(&mut r);
            let shown = events.iter().find_map(|e| match e {
                Event::Message(m) if m.text == "lost" => Some(m.first_sent_at),
                _ => None,
            });
            assert_eq!(shown, Some(first));
            r.e.outbox_mut().queue_mut(r.channel).clear();
            note(&mut r, 160, again, now);
        }
    }

    /// Whatever it names besides.
    #[test]
    fn a_number_the_new_hub_gives_itself_was_never_copied() {
        let mut r = with_copies();
        let now = r.e.now();
        sent(&mut r, 150, "lost", now - 60);
        fails_over(&mut r, HOME);
        let entry = r.e.failovers()[0];
        let mut hub = Hub {
            says: vec![300],
            first: Some(151),
            ..Hub::default()
        };
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.takes(&mut r, 200, text("new"), now - 30);
        hub.read(&mut r);
        assert_eq!(r.e.divergence.unsettled.said[&entry], 150);
        let copied = &r.e.divergence.unsettled.ends;
        assert!(copied.values().all(|&end| end < 151), "{copied:?}");
    }

    /// Refused for good, it is made again by hand and asked for no more.
    #[test]
    fn a_lost_side_the_server_never_takes_is_offered_once() {
        let (mut r, _, _) = with_an_admin();
        r.e.set_signed_in(true);
        r.e.set_member(true);
        let carol = SigningKey::generate();
        admits(&mut r, &carol);
        let kick = Change::Kick(pb::Kick {
            member: carol.public().to_vec(),
            ..Default::default()
        });
        let by = r.owner_key();
        loses(&mut r, &by, std::slice::from_ref(&kick));
        r.e.take();
        Hub::default().read(&mut r);
        r.e.submit_next();
        r.e.pump();
        assert!(matches!(asked(&r)[..], [Change::LostBranch(_)]));
        let never = pb::Error {
            code: pb::ErrorCode::NotPermitted.into(),
            message: "never".into(),
            ..Default::default()
        };
        r.answer(|p| matches!(p, Pending::Submit(_)), Reply::Error(never));
        assert_eq!(said(&r.e.take().1), ["never"]);
        assert_eq!(asked(&r), [kick]);
        assert!(r.e.divergence.lost_branch.is_empty());
        r.e.carry_lost_branch();
        assert_eq!(asked(&r).len(), 1);
    }

    /// Whoever chose a webhook's address can post there.
    #[test]
    fn a_webhook_never_gets_an_address_somebody_else_chose() {
        for held in [true, false] {
            let (mut r, eve, webhook) = with_an_admin();
            let rotate = Change::RotateWebhook(pb::RotateWebhook {
                webhook,
                token_hash: vec![3; 32],
            });
            let lost = loses(&mut r, &eve, std::slice::from_ref(&rotate));
            if !held {
                (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
                r.e.lost_were_carried(&lost, &[]);
            }
            let events = Hub::default().read(&mut r);
            assert!(!asked(&r).contains(&rotate));
            let said = said(&events);
            assert!(said.is_empty(), "{held} {said:?}");
            let open = r.e.left_open();
            assert_eq!(open.len(), 1, "{held}");
            assert_eq!(open[0].way, WayIn::WebhookAddress(webhook));
            assert!(open[0].text.contains("news"));
        }
    }

    /// Whatever a server says was lost, this member's app does none of it that
    /// didn't count when it was made.
    #[test]
    fn what_a_server_says_was_lost_counts_only_where_it_did_as_it_was_made() {
        for case in [
            "no failover",
            "a stranger",
            "a member without rights",
            "out of order",
            "the owner",
        ] {
            let mut r = Read::owned();
            let eve = SigningKey::generate();
            admits(&mut r, &eve);
            copies(&mut r);
            let by = r.owner_key();
            let hook = pb::CreateWebhook {
                channel: r.channel,
                name: "news".into(),
                token_hash: vec![1; 32],
                ..Default::default()
            };
            r.write(&by, Change::CreateWebhook(hook), None);
            let webhook = r.log().head_sequence;
            let who = match case {
                "a member without rights" => &eve,
                "the owner" | "out of order" => &by,
                _ => &SigningKey::generate(),
            };
            let (base, now) = (r.log().clone(), r.e.now());
            let open = pb::JoinPolicy::InviteOnly.into();
            let changes = [
                Change::RotateWebhook(pb::RotateWebhook {
                    webhook,
                    token_hash: vec![9; 32],
                }),
                Change::DeleteWebhook(pb::DeleteWebhook { webhook }),
                Change::SetCommunity(pb::SetCommunity {
                    join_policy: Some(open),
                    ..Default::default()
                }),
                Change::Kick(pb::Kick {
                    member: eve.public().to_vec(),
                    ..Default::default()
                }),
            ];
            let mut entries = Vec::new();
            let (mut at, mut hash) = (base.head_sequence, base.head_hash);
            for change in changes {
                entries.push(sign_entry(who, at + 1, Some(hash), now, change));
                (at, hash) = (at + 1, entry_hash(entries.last().unwrap()));
            }
            if case == "out of order" {
                entries.remove(0);
            }
            if case != "no failover" {
                fails_over(&mut r, B);
            }
            let mut hub = Hub::default();
            hub.read(&mut r);
            offers(&mut r, entries.clone());
            hub.read(&mut r);
            let asked = asked(&r);
            if case == "the owner" {
                assert_eq!(asked, [Change::LostBranch(pb::LostBranch { entries })]);
            } else {
                assert_eq!(asked, [], "{case}");
            }
            assert!(
                r.e.divergence.lost_before.is_empty() && r.e.divergence.lost_carried.is_empty()
            );
        }
    }

    /// This device's log lost it, and another member carried it over.
    #[test]
    fn what_was_lost_and_carried_over_as_well_doesnt_undo_itself() {
        let policy = |to: pb::JoinPolicy| {
            Change::SetCommunity(pb::SetCommunity {
                join_policy: Some(to.into()),
                ..Default::default()
            })
        };
        let mut r = with_copies();
        let by = r.owner_key();
        r.write(&by, policy(pb::JoinPolicy::Open), None);
        let closed = policy(pb::JoinPolicy::InviteOnly);
        let entries = loses(&mut r, &by, std::slice::from_ref(&closed));
        let carried = Change::LostBranch(pb::LostBranch { entries });
        r.write(&by, carried, None);
        let events = Hub::default().read(&mut r);
        assert!(said(&events).is_empty(), "{:?}", said(&events));
        let again = asked(&r).into_iter().filter(|c| *c == closed);
        assert_eq!(again.count(), 1);
    }

    /// Both sides of a split begin at the same place in the log.
    #[test]
    fn a_deletion_on_the_side_that_lost_hits_nothing_on_the_other() {
        let mut r = with_copies();
        let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
        let (base, old) = (r.log().clone(), r.e.hub_name().to_owned());
        let ours = failover_to(B, &by, &base, &old, now);
        let theirs = (0..200)
            .map(|later| failover_to(HOME, &by, &base, &old, now + later))
            .find(|theirs| entry_hash(theirs) < entry_hash(&ours))
            .unwrap();
        r.e.take_entry(&ours);
        r.e.move_to(B.0, B.1).unwrap();
        r.e.settling_starts();
        // Of a message this device never saw.
        r.write(&by, deletes(95, channel), None);
        r.e.take();
        let side = pb::Superseded {
            entries: vec![theirs],
            ..Default::default()
        };
        assert!(r.e.give_way(side));
        r.e.set_time((now + 300) * 1_000);
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.takes(&mut r, 95, text("another's"), now + 250);
        for _ in 0..2 {
            let events = hub.read(&mut r);
            assert!(!events.contains(&Event::MessageDeleted { channel, id: 95 }));
            assert!(asked_deletions(&r).is_empty());
            r.e.set_time((now + 400) * 1_000);
        }
        let of = r.e.reference_at(channel, 95, &r.e.here());
        assert!(of.is_some());
        assert!(
            !r.e.divergence
                .unsettled
                .gone
                .iter()
                .any(|g| g.message_ref == of.unwrap())
        );
    }

    /// Another of this member's devices sent it again first.
    #[test]
    fn a_text_whose_deletion_lands_while_it_waits_isnt_sent() {
        for with_server in [false, true] {
            let mut r = with_copies();
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            let queued = Queued::text("waits");
            let id = queued.send_id;
            let ch = r.e.channels_mut().entry(channel).or_default();
            ch.set_ready(true);
            ch.set_newest_read(true);
            let mut hub = Hub::default();
            hub.takes_as(&mut r, 95, text("waits"), now, id);
            hub.read(&mut r);
            r.e.outbox_mut()
                .queue_mut(channel)
                .push_back(Outgoing::Text(queued));
            if with_server {
                r.send_queued(r.log().head_sequence).unwrap();
            }
            r.write(&by, deletes(95, channel), None);
            if !with_server {
                assert!(waiting(&r).is_empty());
                continue;
            }
            // Its number there is the one it is stored under now.
            hub.takes_as(&mut r, 96, text("waits"), now, id);
            r.e.take();
            hub.live(&mut r, 96);
            assert!(shown(&r.e.take().1).is_empty());
        }
    }

    /// The hub that took over seemed to lack it.
    #[test]
    fn an_edit_of_a_text_the_hub_had_all_the_same_is_given_back() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        let first = Queued::text("first words");
        let of = r.e.reference_of(&first);
        note(&mut r, 100, first, now - 5);
        note(
            &mut r,
            101,
            Queued {
                queued_at: now - 4,
                ..Queued::new(edit(100, of, "last words"))
            },
            now - 4,
        );
        fails_over(&mut r, B);
        Hub::default().read(&mut r);
        assert_eq!(waiting(&r), ["last words"]);
        restarts(&mut r);
        let send_id = match r.e.outbox().queue(channel).front() {
            Some(Outgoing::Text(t)) => t.send_id,
            _ => panic!("it waits"),
        };
        // Whatever the clocks say, the message itself shows which it is.
        for (words, told) in [("first words", true), ("last words", false)] {
            for (closes, seen) in [(false, false), (true, false), (false, true)] {
                let before = r.e.snapshot();
                r.e.set_time((now + 60) * 1_000);
                if seen {
                    let mut hub = Hub::default();
                    hub.takes_as(&mut r, 400, text(words), now - 5, send_id);
                    hub.read(&mut r);
                }
                r.send_queued(r.log().head_sequence).unwrap();
                r.accept(400, now + if told { 60 } else { 5 });
                assert!(r.e.outbox().queue(channel).is_empty());
                let mut hub = Hub::default();
                hub.takes_as(&mut r, 400, text(words), now - 5, send_id);
                if closes {
                    // It isn't among the newest any more.
                    (401..600).for_each(|id| hub.holds(&r, id, now));
                    restarts(&mut r);
                }
                let events = hub.read(&mut r);
                let edits = events.iter().filter_map(|e| match e {
                    Event::EditRefused { edit, message } => Some((&edit.edit, message.as_str())),
                    _ => None,
                });
                let edits: Vec<_> = edits
                    .map(|(e, why)| (e.target, &e.target_ref[..], &e.body[..], why))
                    .collect();
                let edit = (400, &of[..], "last words", EDIT_LOST);
                assert_eq!(edits, Vec::from_iter(told.then_some(edit)), "{closes}");
                // Only once.
                restarts(&mut r);
                assert!(edits_back(&hub.read(&mut r)).is_empty());
                r.e = Engine::restore(&before, B.0).unwrap();
            }
        }
    }

    /// The edit is heard of before the message itself is read.
    #[test]
    fn a_text_the_hub_had_all_the_same_keeps_the_words_of_a_later_edit() {
        let mut r = with_copies();
        let now = r.e.now();
        let first = Queued::text("first words");
        let of = r.e.reference_of(&first);
        note(&mut r, 100, first, now - 5);
        let edited = Queued {
            queued_at: now - 4,
            ..Queued::new(edit(100, of, "last words"))
        };
        note(&mut r, 101, edited, now - 4);
        fails_over(&mut r, B);
        Hub::default().read(&mut r);
        let send_id = match r.e.outbox().queue(r.channel).front() {
            Some(Outgoing::Text(t)) => t.send_id,
            _ => panic!("it waits"),
        };
        r.e.set_time((now + 60) * 1_000);
        r.send_queued(r.log().head_sequence).unwrap();
        r.accept(400, now + 60);
        let mut hub = Hub::default();
        let newer = edit(400, of, "newer words");
        hub.takes_as(&mut r, 401, newer, now + 61, random_bytes());
        hub.read(&mut r);
        assert!(r.e.sent().iter().any(|t| t.id == 400 && t.unread));
        hub.takes_as(&mut r, 400, text("first words"), now - 5, send_id);
        let events = hub.read(&mut r);
        assert!(r.e.sent().iter().all(|t| !t.unread));
        assert!(edits_back(&events).is_empty());
        fails_over(&mut r, HOME);
        r.e.set_time((now + 7_200) * 1_000);
        Hub::default().read(&mut r);
        assert_eq!(waiting(&r), ["newer words"]);
    }

    /// The hub took it and no answer came; its message has another number at
    /// the next one, which holds the change all the same, naming the old.
    #[test]
    fn an_unanswered_change_of_a_message_that_came_again_is_told_of() {
        for kind in [0, 1] {
            for moved in [true, false] {
                let mut r = with_copies();
                let (channel, now) = (r.channel, r.e.now());
                let send_id = random_bytes();
                let of = message_ref(&r.e.identity(), &send_id);
                let mut mine = Queued::placed(change_of(kind, 90, of, 1), None);
                (mine.tried, mine.queued_at) = (true, now - 50);
                let change = mine.send_id;
                r.e.outbox_mut()
                    .queue_mut(channel)
                    .push_back(Outgoing::Text(mine));
                fails_over(&mut r, B);
                r.e.set_time((now + 60) * 1_000);
                let mut hub = Hub::default();
                let number = if moved { 2_000 } else { 90 };
                hub.takes_as(&mut r, number, text("first"), now + 30, send_id);
                hub.read(&mut r);
                assert_eq!(waiting(&r).len(), 1, "{kind} {moved}");
                r.send_queued(r.log().head_sequence).unwrap();
                hub.takes_as(&mut r, 95, change_of(kind, 90, of, 1), now - 50, change);
                r.accept(95, now - 50);
                let events = hub.read(&mut r);
                let back = (moved && kind == 0).then_some(("words 1", EDIT_LOST));
                assert_eq!(edits_back(&events), Vec::from_iter(back), "{moved}");
                let lost = usize::from(moved && kind == 1);
                assert_eq!(told(&events), vec![REACTIONS_LOST; lost], "{moved}");
            }
        }
    }

    /// Anybody can say that a message was deleted by its sender.
    #[test]
    fn a_made_up_deletion_silences_nothing() {
        for flood in [false, true] {
            for kind in [None, Some(0), Some(1)] {
                let mut r = with_copies();
                let (channel, now) = (r.channel, r.e.now());
                let me = r.e.identity();
                let send_id = random_bytes();
                let of = message_ref(&me, &send_id);
                let mut hub = Hub::default();
                hub.takes_as(&mut r, 90, text("mine"), now - HOUR, send_id);
                match kind {
                    None => r.e.heard_deletion(channel, 120, (90, of), &me),
                    Some(kind) => {
                        let mut own = Queued::placed(change_of(kind, 90, of, 1), None);
                        own.queued_at = now - 50;
                        note(&mut r, 120, own, now - 50);
                    }
                }
                let carol = SigningKey::generate().public();
                r.e.heard_deletion(channel, 121, (90, of), &carol);
                let many = if flood { DELETIONS_KEPT as u64 + 5 } else { 0 };
                for n in 0..many {
                    let of = random_bytes();
                    r.e.heard_deletion(channel, 122 + n, (90, of), &carol);
                }
                fails_over(&mut r, HOME);
                r.e.set_time((now + 60) * 1_000);
                let events = hub.read(&mut r);
                match kind {
                    None => {
                        assert!(shown(&events).is_empty(), "{flood}");
                        assert_eq!(waiting(&r), ["a deletion"], "{flood}");
                    }
                    Some(0) => assert_eq!(edits_back(&events), [("words 1", EDIT_LOST)]),
                    Some(_) => assert_eq!(told(&events), [REACTIONS_LOST]),
                }
            }
        }
    }

    #[test]
    fn nobody_has_others_deletions_forgotten_by_saying_many() {
        let [me, bob, eve] = [0; 3].map(|_| SigningKey::generate().public());
        let gone = |by: &PublicKey| Gone {
            by: by.to_vec(),
            message_ref: random_bytes::<16>().to_vec(),
            ..Default::default()
        };
        let mut all = vec![gone(&me), gone(&bob)];
        let first = all.clone();
        all.extend((0..GONE_KEPT).map(|_| gone(&eve)));
        trim_gone(&mut all, &me);
        assert_eq!(all.len(), GONE_KEPT);
        assert_eq!(all[..2], first);
    }

    /// The first stood for the last, so it is that which the next hub may lack.
    #[test]
    fn a_change_made_twice_is_told_of_once_the_one_that_stood_is_lost() {
        for kind in [0, 1] {
            let mut r = with_copies();
            let now = r.e.now();
            let send_id = random_bytes();
            let of = message_ref(&r.e.identity(), &send_id);
            let mut hub = Hub::default();
            hub.takes_as(&mut r, 80, text("first"), now - HOUR, send_id);
            for (id, n) in [(90, 1), (91, 2), (92, 1)] {
                let mut own = Queued::placed(change_of(kind, 80, of, n), None);
                own.queued_at = now - 60 + id;
                let nonce = own.send_id;
                note(&mut r, id, own, now - 60);
                if id == 90 {
                    hub.takes_as(&mut r, id, change_of(kind, 80, of, n), now - 60, nonce);
                }
            }
            fails_over(&mut r, B);
            r.e.set_time((now + 60) * 1_000);
            let events = hub.read(&mut r);
            assert!(edits_back(&events).is_empty() && told(&events).is_empty());
            hub.rows.remove(&90);
            fails_over(&mut r, HOME);
            r.e.set_time((now + 7_200) * 1_000);
            let events = hub.read(&mut r);
            let back = (kind == 0).then_some(("words 1", EDIT_LOST));
            assert_eq!(edits_back(&events), Vec::from_iter(back));
            assert_eq!(told(&events).len(), usize::from(kind == 1));
        }
    }

    /// Its person was told, and didn't make them again.
    #[test]
    fn a_text_goes_again_without_the_words_of_an_edit_lost_before() {
        // More than this device keeps the words of, too.
        for (edits, copied) in [(2, 0), (2, 1), (2, 2), (7, 0), (7, 1), (7, 5)] {
            let mut r = with_copies();
            let now = r.e.now();
            let first = Queued::text("first");
            let (send_id, of) = (first.send_id, r.e.reference_of(&first));
            let mut hub = Hub::default();
            hub.takes_as(&mut r, 80, text("first"), now - 100, send_id);
            note(&mut r, 80, first, now - 100);
            for n in 1..=edits {
                let id = 80 + 5 * n as u64;
                let words = change_of(0, 80, of, n);
                let nonce = random_bytes();
                hub.takes_as(&mut r, id, words.clone(), now - 60, nonce);
                hub.live(&mut r, id);
                note(
                    &mut r,
                    id,
                    Queued {
                        send_id: nonce,
                        ..Queued::placed(words, None)
                    },
                    now - 60,
                );
                if n > copied {
                    hub.rows.remove(&id);
                }
            }
            // This says how far the copy went.
            let last = 80 + 5 * copied as u64;
            hub.takes(&mut r, last + 1, text("copied"), now - 50);
            r.e.take();
            fails_over(&mut r, B);
            restarts(&mut r);
            r.e.set_time((now + 60) * 1_000);
            let events = hub.read(&mut r);
            assert_eq!(
                edits_back(&events).len(),
                usize::from(copied < edits),
                "{edits} {copied}"
            );
            hub.rows.clear();
            fails_over(&mut r, HOME);
            restarts(&mut r);
            r.e.set_time((now + 7_200) * 1_000);
            hub.read(&mut r);
            let stood = match copied {
                0 => "first".to_owned(),
                n => format!("words {n}"),
            };
            assert_eq!(waiting(&r), [stood], "{edits} {copied}");
        }
    }

    /// An edit of it that stands may be where nobody looked.
    #[test]
    fn a_text_takes_its_first_words_only_once_all_its_edits_were_looked_for() {
        let row = Row {
            opened: None,
            before: Vec::new(),
            deletion: false,
            change: None,
            says: Some(text("first")),
        };
        let mut reading = Reading::default();
        reading.rows.insert(80, row);
        let mut r = Read::owned();
        let mut said = Queued::text("words 7");
        said.edited_in = 160;
        note(&mut r, 80, said, 0);
        let mut t = r.e.sent_mut().pop_back().unwrap();
        for block in [50, 150] {
            reading.blocks.insert(block);
            assert!(!reading.begins_again(&mut t), "{block}");
        }
        reading.blocks.insert(100);
        assert!(reading.begins_again(&mut t));
        assert_eq!(
            (crate::said(&t.text.content), t.text.edited_in),
            ("first", 0)
        );
    }

    /// `to` becomes the hub in the log; this device isn't there yet.
    fn hub_is(r: &mut Read, to: (&str, u64)) {
        let by = r.owner_key();
        let moved = Change::HubMove(pb::HubMove {
            space: to.1,
            to_domain: to.0.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: r.log().head_sequence,
            reachability: vec![],
        });
        r.write(&by, moved, None);
    }

    /// A device that was away reads all of the log before it goes to the hub
    /// that counts now.
    #[test]
    fn an_edit_that_waits_isnt_dropped_for_another_message_with_its_number() {
        let mut r = with_copies();
        let (channel, by, now) = (r.channel, r.owner_key(), r.e.now());
        let send_id = random_bytes();
        let of = message_ref(&r.e.identity(), &send_id);
        let mut mine = Queued::placed(change_of(0, 90, of, 1), None);
        mine.queued_at = now - 50;
        r.e.outbox_mut()
            .queue_mut(channel)
            .push_back(Outgoing::Text(mine));
        let hub_name = r.e.hub_name().to_owned();
        let moved = failover_to(B, &by, r.log(), &hub_name, now);
        r.e.take_entry(&moved);
        r.write(&by, deletes(90, channel), None);
        r.e.move_to(B.0, B.1).unwrap();
        r.e.set_time((now + 60) * 1_000);
        let mut hub = Hub::default();
        hub.takes_as(&mut r, 2_000, text("first"), now + 30, send_id);
        hub.read(&mut r);
        assert_eq!(waiting(&r), ["words 1"]);
    }

    #[test]
    fn a_text_deleted_before_its_server_failed_isnt_sent_to_the_next() {
        for moved in [false, true] {
            for deleted in [90, 91] {
                let mut r = with_copies();
                let (channel, by, now) = (r.channel, r.owner_key(), r.e.now());
                sent(&mut r, 90, "mine", now - 60);
                if moved {
                    hub_is(&mut r, B);
                }
                r.write(&by, deletes(deleted, channel), None);
                let hub_name = if moved { B.0 } else { r.e.hub_name() }.to_owned();
                let failed = failover_to(HOME, &by, r.log(), &hub_name, now);
                r.e.take_entry(&failed);
                r.e.move_to(HOME.0, HOME.1).unwrap();
                r.e.set_time((now + 60) * 1_000);
                let events = Hub::default().read(&mut r);
                let goes = usize::from(deleted != 90);
                assert_eq!(waiting(&r).len(), goes, "{moved} {deleted}");
                assert!(given_back(&events).is_empty(), "{moved} {deleted}");
            }
        }
    }

    /// Both sides had a server from the same entry on.
    #[test]
    fn a_text_isnt_taken_for_one_deleted_on_a_side_that_lost() {
        let (mut r, eve, _) = with_an_admin();
        let (channel, by, now) = (r.channel, r.owner_key(), r.e.now());
        let (base, hub_name) = (r.log().clone(), r.e.hub_name().to_owned());
        // The lower hash counts: the highest of many has one below it.
        let ours = (0..50)
            .map(|later| failover_to(HOME, &by, &base, &hub_name, now + later))
            .max_by_key(entry_hash)
            .unwrap();
        let theirs = (0..200)
            .map(|later| failover_to(C, &by, &base, &hub_name, now + later))
            .find(|theirs| entry_hash(theirs) < entry_hash(&ours));
        r.e.set_time((now + 200) * 1_000);
        r.e.take_entry(&ours);
        r.e.move_to(HOME.0, HOME.1).unwrap();
        r.write(&eve, deletes(90, channel), None);
        assert!(r.e.give_way(pb::Superseded {
            entries: vec![theirs.unwrap()],
            ..Default::default()
        }));
        assert_eq!(r.e.hub_name(), C.0);
        moves(&mut r, B);
        let now = r.e.now();
        sent(&mut r, 90, "mine", now);
        fails_over(&mut r, HOME);
        r.e.set_time((now + 60) * 1_000);
        Hub::default().read(&mut r);
        assert_eq!(waiting(&r), ["mine"]);
    }

    /// Both are there, and nobody sees either.
    #[test]
    fn an_edited_reply_whose_thread_was_lost_is_given_back_once() {
        let mut r = with_copies();
        let now = r.e.now();
        let mut hub = Hub::default();
        hub.takes(&mut r, 80, text("root"), now - HOUR);
        let hash = {
            let row = hub.rows[&80].clone();
            let group =
                r.e.slots_mut()
                    .get_mut(&r.channel)
                    .unwrap()
                    .group_mut()
                    .as_mut();
            let opened = group.unwrap().open_history(&row.envelope, row.epoch);
            opened.unwrap().id
        };
        let mut reply = Queued::text("first");
        reply.thread = Some(ThreadRef { id: 80, hash });
        let of = r.e.reference_of(&reply);
        let changed = Queued::placed(change_of(0, 90, of, 1), reply.thread);
        for (id, text) in [(90, reply), (95, changed)] {
            hub.takes_as(&mut r, id, text.content.clone(), now - 60, text.send_id);
            hub.rows.get_mut(&id).unwrap().thread = 80;
            note(&mut r, id, text, now - 60);
        }
        hub.takes(&mut r, 97, text("there"), now - 50);
        hub.rows.remove(&80);
        fails_over(&mut r, HOME);
        r.e.set_time((now + 60) * 1_000);
        let events = hub.read(&mut r);
        assert!(waiting(&r).is_empty());
        assert_eq!(given_back(&events), ["words 1"]);
    }

    /// Its thread is looked at once, before that begins.
    #[test]
    fn a_deleted_reply_that_comes_again_before_all_is_settled_is_marked() {
        let (mut r, eve, _) = with_an_admin();
        let (channel, now) = (r.channel, r.e.now());
        let mut hub = Hub::default();
        hub.takes(&mut r, 80, text("root"), now - HOUR);
        let send_id = random_bytes();
        hub.takes_as(&mut r, 90, text("rude"), now - 60, send_id);
        hub.rows.get_mut(&90).unwrap().thread = 80;
        let opens = |hub: &mut Hub, r: &mut Read| {
            r.e.channels_mut()
                .entry(channel)
                .or_default()
                .set_ready(true);
            r.e.load_thread(channel, 80, 0);
            hub.answers(r);
        };
        hub.signs_in(&mut r);
        opens(&mut hub, &mut r);
        loses(&mut r, &eve, &[deletes(90, channel)]);
        r.e.set_time((now + 60) * 1_000);
        hub.rows.remove(&90);
        hub.takes_as(&mut r, 2_000, text("rude"), now + 60, send_id);
        hub.rows.get_mut(&2_000).unwrap().thread = 80;
        opens(&mut hub, &mut r);
        for settled in [false, true] {
            assert_eq!(r.e.divergence.unsettled.to_delete.is_empty(), settled);
            let there: Vec<_> = r.e.still_there().iter().map(|s| s.message).collect();
            assert_eq!(there, [Some(2_000)], "{settled}");
            hub.read(&mut r);
        }
    }

    /// This one was away, and first hears of the edit at the next hub.
    #[test]
    fn a_text_goes_again_with_what_another_device_made_of_it() {
        let mut r = with_copies();
        let now = r.e.now();
        let first = Queued::text("first");
        let (send_id, of) = (first.send_id, r.e.reference_of(&first));
        let mut hub = Hub::default();
        hub.takes_as(&mut r, 80, text("first"), now - 100, send_id);
        note(&mut r, 80, first, now - 100);
        hub.takes(&mut r, 85, change_of(0, 80, of, 1), now - 60);
        fails_over(&mut r, B);
        r.e.set_time((now + 60) * 1_000);
        hub.read(&mut r);
        hub.rows.clear();
        fails_over(&mut r, HOME);
        r.e.set_time((now + 7_200) * 1_000);
        hub.read(&mut r);
        assert_eq!(waiting(&r), ["words 1"]);
    }

    /// The side that counts deleted a message by an entry with the number of
    /// one that this device tried the text at.
    #[test]
    fn a_text_tried_on_the_side_that_lost_may_have_been_deleted_on_the_other() {
        for deleted in [true, false] {
            let mut r = with_copies();
            let (channel, by, now) = (r.channel, r.owner_key(), r.e.now());
            let base = r.log().clone();
            for name in ["one", "two", "three", "four"] {
                r.write(&by, self::channel(name), None);
            }
            let mut mine = Queued::text("unanswered");
            (mine.tried, mine.tried_at) = (true, r.log().head_sequence);
            r.e.outbox_mut()
                .queue_mut(channel)
                .push_back(Outgoing::Text(mine));
            let old = r.e.hub_name().to_owned();
            let moved = failover_to(B, &by, &base, &old, now);
            assert!(r.e.took_over_a_shorter_log(&moved));
            if deleted {
                r.write(&by, deletes(85, channel), None);
            }
            assert!(r.log().head_sequence <= base.head_sequence + 4);
            let Some(Outgoing::Text(mine)) = r.e.outbox().queue(channel).front() else {
                panic!("it waits");
            };
            assert_eq!(r.e.deleted_unanswered(channel, mine), deleted);
        }
    }

    /// The server took it just after the message had gone.
    #[test]
    fn a_lost_reaction_to_an_own_deleted_message_is_not_told_of() {
        for deleted in [true, false] {
            let mut r = with_copies();
            let (channel, now, me) = (r.channel, r.e.now(), r.e.identity());
            let of = message_ref(&me, &random_bytes::<16>());
            if deleted {
                r.e.heard_deletion(channel, 120, (90, of), &me);
            }
            let mut own = Queued::placed(change_of(1, 90, of, 1), None);
            own.queued_at = now - 50;
            note(&mut r, 121, own, now - 50);
            fails_over(&mut r, HOME);
            r.e.set_time((now + 60) * 1_000);
            let events = Hub::default().read(&mut r);
            assert_eq!(told(&events).len(), usize::from(!deleted));
        }
    }

    /// The one before took it, and this device never heard under which number.
    #[test]
    fn a_text_a_moderator_may_have_deleted_unanswered_isnt_sent_to_the_next_server() {
        // Which message was deleted, and whether that and the move came since.
        for (deleted, moves, goes) in [
            (None, true, false),
            (Some("another"), true, true),
            (None, false, true),
            (Some("before"), true, true),
        ] {
            let mut r = with_copies();
            let (channel, by, now) = (r.channel, r.owner_key(), r.e.now());
            let mut hub = Hub::default();
            hub.takes(&mut r, 80, text("another's"), now - 60);
            hub.live(&mut r, 80);
            if deleted == Some("before") {
                r.write(&by, deletes(70, channel), None);
            }
            r.e.outbox_mut()
                .queue_mut(channel)
                .push_back(Outgoing::Text(Queued::text("unanswered")));
            r.send_queued(r.log().head_sequence).unwrap();
            restarts(&mut r);
            match deleted {
                None => r.write(&by, deletes(85, channel), None),
                Some("another") => r.write(&by, deletes(80, channel), None),
                Some(_) => {}
            }
            if moves {
                super::tests::moves(&mut r, B);
            }
            hub.read(&mut r);
            r.e.take();
            let sent = r.send_queued(r.log().head_sequence);
            assert_eq!(sent.is_some(), goes, "{deleted:?} {moves}");
            assert_eq!(r.e.outbox().queue(channel).is_empty(), !goes);
        }
    }

    /// A reply is seen by nobody here who doesn't open its thread, so whether
    /// it is there again is asked.
    #[test]
    fn a_deleted_reply_that_is_there_again_is_deleted_again() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        let id = random_bytes();
        let of = message_ref(&r.e.identity(), &id);
        let mut hub = Hub::default();
        hub.takes(&mut r, 80, text("root"), now - HOUR);
        hub.takes_as(&mut r, 90, text("deleted"), now - HOUR, id);
        hub.rows.get_mut(&90).unwrap().thread = 80;
        let mut old = Hub::default();
        old.takes(&mut r, 120, edit(90, of, rich::DELETED), now - 60);
        old.live(&mut r, 120);
        r.e.take();
        fails_over(&mut r, HOME);
        assert_eq!(shown(&hub.read(&mut r)), ["root"]);
        let queued = r.e.outbox().queue(channel).iter();
        let deletes = queued.filter_map(|o| match o {
            Outgoing::Text(t) => Some(t.deletes.clone()),
            _ => None,
        });
        assert_eq!(deletes.collect::<Vec<_>>(), [[(90, of)]]);
    }

    /// The next server has the deletion, and the author's other device, which
    /// never heard of it, sent the text again meanwhile.
    #[test]
    fn a_deleted_text_sent_again_before_this_device_came_is_deleted_again() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        let id = random_bytes();
        let of = message_ref(&r.e.identity(), &id);
        let mut old = Hub::default();
        old.takes(&mut r, 90, edit(80, of, rich::DELETED), now - 60);
        old.live(&mut r, 90);
        r.e.take();
        fails_over(&mut r, HOME);
        let mut hub = Hub::default();
        hub.takes_as(&mut r, 2_000, text("deleted"), now - HOUR, id);
        assert!(shown(&hub.read(&mut r)).is_empty());
        let queued = r.e.outbox().queue(channel).iter();
        let deletes = queued.filter_map(|o| match o {
            Outgoing::Text(t) => Some(t.deletes.clone()),
            _ => None,
        });
        assert_eq!(deletes.collect::<Vec<_>>(), [[(2_000, of)]]);
    }

    /// Asked at each start, it would be refused and told of each time.
    #[test]
    fn a_deletion_the_next_server_refuses_for_good_is_asked_for_once() {
        for (moderated, code, asks) in [
            (false, pb::ErrorCode::NotPermitted, false),
            (true, pb::ErrorCode::NotPermitted, false),
            (true, pb::ErrorCode::Internal, true),
        ] {
            let mut r = with_copies();
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            let id = random_bytes();
            let of = message_ref(&r.e.identity(), &id);
            let mut hub = Hub::default();
            hub.takes(&mut r, 80, text("stays"), now - HOUR);
            hub.takes_as(&mut r, 90, text("deleted"), now - HOUR, id);
            hub.reads(&mut r, &[channel]);
            r.e.take();
            if moderated {
                let (base, old) = (r.log().clone(), r.e.hub_name().to_owned());
                r.write(&by, deletes(90, channel), None);
                let ours = failover(&by, &base, &old, now);
                assert!(r.e.took_over_a_shorter_log(&ours));
            } else {
                let mut old = Hub::default();
                old.takes(&mut r, 120, edit(90, of, rich::DELETED), now - 60);
                old.live(&mut r, 120);
                fails_over(&mut r, HOME);
            }
            r.e.take();
            assert_eq!(shown(&hub.read(&mut r)), ["stays"]);
            let refused = Reply::Error(pb::Error {
                code: code.into(),
                message: "You can't delete that.".into(),
                ..Default::default()
            });
            let waits = |r: &Read| {
                let all = r.e.outbox().queue(channel).iter();
                all.filter(|o| matches!(o, Outgoing::Text(t) if !t.deletes.is_empty()))
                    .count()
            };
            if moderated {
                // What its log held besides goes first.
                let submit = |p: &Pending| matches!(p, Pending::Submit(_));
                let carries = |a: &Asked| matches!(a.change, Change::LostBranch(_));
                r.e.pump();
                while r.e.submitted().is_some_and(carries) {
                    r.answer(submit, refused.clone());
                    r.e.submit_next();
                    r.e.pump();
                }
                r.e.take();
                r.answer(submit, refused);
            } else {
                // It asks the log first whether that says why.
                for _ in 0..2 {
                    r.e.set_fetching_entries(false);
                    let queued = r.e.outbox().queue(channel).front();
                    let Some(Outgoing::Text(t)) = queued else {
                        panic!("no deletion waits")
                    };
                    let sent = Pending::Send {
                        channel,
                        slot: channel,
                        send_id: t.send_id.to_vec(),
                        hash: [0; 32],
                        paid: Vec::new(),
                        repeat: false,
                        emptied: false,
                        names_key: None,
                    };
                    r.e.request(sent, Request::SendMessage(pb::SendMessage::default()));
                    r.e.pump();
                    r.answer(|p| matches!(p, Pending::Send { .. }), refused.clone());
                }
            }
            let events = r.e.take().1;
            let refusals = events.iter().filter(|e| {
                matches!(e, Event::DeletionRefused { id: 90, message, .. } if message.contains("delete"))
            });
            assert_eq!(
                refusals.count(),
                usize::from(!asks),
                "{moderated} {events:?}"
            );
            // The hub has the old server's deletion, too, which is read again.
            hub.takes(&mut r, 85, edit(90, of, rich::DELETED), now - 60);
            hub.rows.get_mut(&85).unwrap().deletion = !moderated;
            if moderated {
                hub.rows.remove(&85);
            }
            for start in 0..3 {
                restarts(&mut r);
                let events = hub.read(&mut r);
                assert_eq!(
                    shown(&events).iter().any(|t| t == "deleted"),
                    !asks,
                    "{start}"
                );
                assert_eq!(asked(&r).contains(&deletes(90, channel)), asks);
                assert_eq!(waits(&r), 0, "{start}");
                assert!(told(&events).is_empty(), "{start}");
            }
        }
    }

    /// Until it is sent, each start reads the message again.
    #[test]
    fn a_deletion_that_waits_is_not_made_a_second_time() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        let id = random_bytes();
        let of = message_ref(&r.e.identity(), &id);
        let mut hub = Hub::default();
        hub.takes_as(&mut r, 90, text("deleted"), now - HOUR, id);
        let mut old = Hub::default();
        old.takes(&mut r, 120, edit(90, of, rich::DELETED), now - 60);
        old.live(&mut r, 120);
        r.e.take();
        fails_over(&mut r, HOME);
        for start in 0..4 {
            assert!(shown(&hub.read(&mut r)).is_empty());
            let queued = r.e.outbox().queue(channel).iter();
            let deletes = queued.filter_map(|o| match o {
                Outgoing::Text(t) => Some(t.deletes.clone()),
                _ => None,
            });
            assert_eq!(deletes.collect::<Vec<_>>(), [[(90, of)]], "{start}");
            restarts(&mut r);
        }
    }

    /// Nobody here can tell whether it was that text.
    #[test]
    fn a_text_that_waits_is_given_back_once_its_number_is_deleted() {
        for id in [100, 101] {
            let mut r = with_copies();
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            sent(&mut r, 100, "perhaps deleted", now - 5);
            fails_over(&mut r, B);
            let mut hub = Hub::default();
            // The hub has something at that number, which doesn't open.
            hub.takes(&mut r, id, text("closed"), now - 5);
            hub.rows.get_mut(&id).unwrap().envelope = vec![1; 40];
            hub.read(&mut r);
            assert_eq!(waiting(&r), ["perhaps deleted"]);
            r.write(&by, deletes(id, channel), None);
            let back = given_back(&r.e.take().1);
            let is_it = id == 100;
            assert_eq!(back.len(), usize::from(is_it));
            assert_eq!(waiting(&r).is_empty(), is_it);
        }
    }

    /// The first hub to take over lacked it, and the next may have it.
    #[test]
    fn a_deletion_that_met_nothing_is_told_of_where_the_next_hub_may_have_it() {
        for closed in [false, true] {
            let mut r = with_copies();
            let (channel, now) = (r.channel, r.e.now());
            r.e.delete_as_moderator(channel, 100, Some([4; 16]), now * 1_000);
            fails_over(&mut r, B);
            let events = Hub::default().read(&mut r);
            assert!(told(&events).is_empty() && asked(&r).is_empty());
            fails_over(&mut r, HOME);
            let mut hub = Hub::default();
            hub.takes(&mut r, 100, text("of somebody"), now - HOUR);
            if closed {
                hub.rows.get_mut(&100).unwrap().envelope = vec![1; 40];
            }
            let events = hub.read(&mut r);
            let said: &[&str] = if closed { &[DELETION_UNSURE] } else { &[] };
            assert_eq!(told(&events), said);
        }
    }

    /// What the hub says of its own numbers is no proof of what one names.
    #[test]
    fn a_deletion_never_goes_by_what_the_hub_says_of_its_numbers() {
        for named in [false, true] {
            let mut r = with_copies();
            let (channel, now) = (r.channel, r.e.now());
            let of = named.then_some([4; 16]);
            r.e.delete_as_moderator(channel, 120, of, now * 1_000);
            fails_over(&mut r, HOME);
            let mut hub = Hub {
                says: vec![100],
                ..Hub::default()
            };
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            hub.takes(&mut r, 120, text("another's"), now + 5);
            r.e.set_time((now + 60) * 1_000);
            let events = hub.read(&mut r);
            assert_eq!(shown(&events), ["there", "another's"]);
            assert!(asked(&r).is_empty());
            let said: &[&str] = if named { &[] } else { &[DELETION_TOO_LATE] };
            assert_eq!(told(&events), said);
        }
    }

    /// The hub at b.example failed, and later has it again: as the same space,
    /// but from an older copy.
    #[test]
    fn a_hub_that_comes_back_at_its_old_address_is_another() {
        for restarted in [false, true] {
            let mut r = with_copies();
            fails_over(&mut r, B);
            let mut hub = Hub::default();
            let since = r.e.now() - HOUR;
            hub.takes(&mut r, 80, text("there before"), since);
            hub.read(&mut r);
            r.e.copied_through_kept(r.channel);
            r.e.set_time((r.e.now() + 2_000) * 1_000);
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            sent(&mut r, 95, "lost", now - 60);
            r.e.disconnected();
            assert!(r.e.change(deletes(96, channel), now * 1_000));
            let times = r.e.times_read_anew();
            // This device is away for both.
            let hubs = [B.0.to_owned(), HOME.0.to_owned()];
            for (to, from) in [HOME, B].into_iter().zip(&hubs) {
                let moved = failover_to(to, &by, r.log(), from, r.e.now());
                r.e.take_entry(&moved);
                r.e.set_time((r.e.now() + 2_000) * 1_000);
            }
            assert!(r.e.moved_away().is_none());
            if restarted {
                restarts(&mut r);
            }
            let mut hub = Hub::default();
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            let since = r.e.now() - 5;
            for id in [95, 96] {
                hub.takes(&mut r, id, text("another's"), since);
            }
            let events = hub.read(&mut r);
            assert!(r.e.times_read_anew() > times);
            assert_eq!(copied(&events), [(channel, Some(90))]);
            assert_eq!(waiting(&r), ["lost"]);
            assert!(asked(&r).is_empty(), "{restarted}");
            assert_eq!(told(&events), [DELETION_TOO_LATE]);
        }
    }

    /// Whoever sent it sends it again after the failover, under a number of
    /// its own.
    #[test]
    fn what_a_moderator_deleted_stays_deleted_when_it_is_sent_again() {
        for landed in [false, true] {
            for restarted in [false, true] {
                let mut r = with_copies();
                let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
                let mut hub = Hub::default();
                let id = random_bytes();
                hub.takes_as(&mut r, 95, text("deleted"), now - 60, id);
                hub.read(&mut r);
                let base = r.log().clone();
                let old = r.e.hub_name().to_owned();
                if landed {
                    r.write(&by, deletes(95, channel), None);
                    let first = failover_to(HOME, &by, &base, &old, now);
                    assert!(r.e.took_over_a_shorter_log(&first));
                } else {
                    r.e.disconnected();
                    assert!(r.e.change(deletes(95, channel), now * 1_000));
                    fails_over(&mut r, HOME);
                }
                if restarted {
                    restarts(&mut r);
                }
                let mut hub = Hub::default();
                hub.takes(&mut r, 90, text("there"), now - HOUR);
                let events = hub.read(&mut r);
                assert!(told(&events).is_empty() && asked_deletions(&r).is_empty());
                r.e.set_time((now + 60) * 1_000);
                hub.takes_as(&mut r, 101, text("deleted"), now + 60, id);
                hub.live(&mut r, 101);
                assert!(shown(&r.e.take().1).is_empty());
                assert_eq!(asked_deletions(&r), [deletes(101, channel)]);
            }
        }
    }

    /// The first hub to take over lacked the message with its deletion; the
    /// next has it, far above what is read by itself.
    #[test]
    fn a_deletion_one_hub_had_no_message_for_is_made_at_the_next() {
        let mut r = with_copies();
        let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
        let mut hub = Hub::default();
        let id = random_bytes();
        hub.takes_as(&mut r, 95, text("deleted"), now - 60, id);
        hub.read(&mut r);
        let (base, old) = (r.log().clone(), r.e.hub_name().to_owned());
        r.write(&by, deletes(95, channel), None);
        let first = failover_to(HOME, &by, &base, &old, now);
        assert!(r.e.took_over_a_shorter_log(&first));
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.read(&mut r);
        assert!(asked_deletions(&r).is_empty());

        r.e.set_time((now + 60) * 1_000);
        fails_over(&mut r, B);
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.takes_as(&mut r, 95, text("deleted"), now - 60, id);
        for id in 1_001..1_200 {
            hub.takes(&mut r, id, text("newer"), now + 61);
        }
        let events = hub.read(&mut r);
        assert!(!shown(&events).contains(&"deleted".to_owned()));
        assert_eq!(asked_deletions(&r), [deletes(95, channel)]);
    }

    /// The hub in between gave the number of a text it lacked to another
    /// message, which was deleted there.
    #[test]
    fn a_deletion_of_a_number_given_anew_leaves_what_had_it_before() {
        let mut r = with_copies();
        let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
        sent(&mut r, 100, "lost", now - 60);
        let id = (80, [9; 16]);
        note(
            &mut r,
            101,
            Queued::placed(edit(id.0, id.1, "edited"), None),
            now - 60,
        );
        fails_over(&mut r, HOME);
        r.write(&by, deletes(100, channel), None);
        r.write(&by, deletes(80, channel), None);
        // Nothing says that these numbers named the same there.
        assert_eq!(r.e.sent().len(), 2);
        r.e.set_time((now + 60) * 1_000);
        fails_over(&mut r, B);
        let mut hub = Hub::default();
        hub.takes(&mut r, 105, text("from before both"), now - HOUR);
        let events = hub.read(&mut r);
        assert_eq!(given_back(&events), ["lost", "edited"]);
    }

    /// A move takes the numbers along, and what this device knows of them.
    #[test]
    fn what_a_number_names_is_known_after_a_move_and_not_after_a_failover() {
        let mut r = with_copies();
        let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
        let mut hub = Hub::default();
        let id = random_bytes();
        hub.takes_as(&mut r, 95, text("one"), now - 60, id);
        hub.read(&mut r);
        let of = message_ref(&r.e.identity(), &id);
        assert_eq!(r.e.reference_at(channel, 95, &r.e.here()), Some(of));
        let first = r.e.here();
        let moved = Change::HubMove(pb::HubMove {
            space: B.1,
            to_domain: B.0.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: r.log().head_sequence,
            reachability: vec![],
        });
        r.write(&by, moved, None);
        r.e.move_to(B.0, B.1).unwrap();
        restarts(&mut r);
        let second = r.e.here();
        assert_ne!(first, second);
        assert_eq!(r.e.reference_at(channel, 95, &second), Some(of));
        fails_over(&mut r, HOME);
        assert_eq!(r.e.reference_at(channel, 95, &r.e.here()), None);
        assert_eq!(r.e.reference_at(channel, 95, &second), Some(of));
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.takes(&mut r, 95, text("another's"), now + 5);
        r.e.set_time((now + 60) * 1_000);
        hub.read(&mut r);
        let there = r.e.reference_at(channel, 95, &r.e.here());
        assert!(there.is_some() && there != Some(of));
    }

    fn asked_deletions(r: &Read) -> Vec<Change> {
        let mut all = asked(r);
        all.retain(|c| matches!(c, Change::DeleteMessage(_)));
        all
    }

    /// An older server refuses a deletion that names one it lacks beside one
    /// it has.
    #[test]
    fn of_a_deletion_refused_for_one_message_the_others_are_deleted() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        let named = [(94, [7; 16]), (95, [8; 16])];
        r.e.delete_message(channel, &named, None, Signing::Known, now * 1_000);
        let head = r.log().head_sequence;
        r.send_queued(head).unwrap();
        r.answer(|p| matches!(p, Pending::Send { .. }), not_found());
        assert_eq!(waiting(&r), ["a deletion", "a deletion"]);
        assert!(r.e.take().1.is_empty());
        let (sent, _) = r.send_queued(head).unwrap();
        assert_eq!(sent.deletes.iter().map(|d| d.id).collect::<Vec<_>>(), [94]);
        let accepted = pb::MessageAccepted {
            id: 99,
            server_time: now,
            deleted: vec![94],
        };
        let sends = |p: &Pending| matches!(p, Pending::Send { .. });
        r.answer(sends, Reply::MessageAccepted(accepted));
        r.e.take();
        r.send_queued(head).unwrap();
        r.answer(sends, not_found());
        assert!(waiting(&r).is_empty());
        let events = r.e.take().1;
        assert!(events.contains(&Event::MessageDeleted { channel, id: 95 }));
        assert!(!events.contains(&Event::MessageDeleted { channel, id: 94 }));
    }

    /// A move after the failover, to a server that says nothing of it.
    #[test]
    fn a_deletion_in_the_log_is_said_of_no_number_a_later_hub_may_give() {
        let mut r = with_copies();
        let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
        r.write(&by, deletes(80, channel), None);
        r.write(&by, deletes(95, channel), None);
        fails_over(&mut r, HOME);
        let mut hub = both().into_iter().nth(1).unwrap();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.read(&mut r);
        let moved = Change::HubMove(pb::HubMove {
            space: B.1,
            to_domain: B.0.into(),
            reason: pb::MoveReason::Manual as i32,
            base_sequence: r.log().head_sequence,
            reachability: vec![],
        });
        r.write(&by, moved, None);
        r.e.move_to(B.0, B.1).unwrap();
        hub.says.clear();
        hub.read(&mut r);
        assert_eq!(r.e.deleted_by_log(), [(channel, 80)]);
    }

    /// The other device sends its text again, or the hub has it still.
    #[test]
    fn a_text_of_another_own_device_deleted_here_stays_deleted() {
        for mut hub in both() {
            for copied in [true, false] {
                let mut r = with_copies();
                let (channel, now) = (r.channel, r.e.now());
                let id = random_bytes();
                let of = message_ref(&r.e.identity(), &id);
                r.e.delete_message(channel, &[(80, of)], None, Signing::Known, now * 1_000);
                let head = r.log().head_sequence;
                r.send_queued(head).unwrap();
                let accepted = pb::MessageAccepted {
                    id: 95,
                    server_time: now,
                    deleted: vec![80],
                };
                let sends = |p: &Pending| matches!(p, Pending::Send { .. });
                r.answer(sends, Reply::MessageAccepted(accepted));
                // The deletion was lost.
                r.e.sent_mut().clear();
                r.e.take();
                fails_over(&mut r, HOME);
                hub.rows.clear();
                let (number, at) = if copied {
                    (80, now - HOUR)
                } else {
                    (1 << 25, now + 5)
                };
                hub.takes(&mut r, 90, text("there"), now - HOUR);
                hub.takes_as(&mut r, number, text("deleted"), at, id);
                r.e.set_time((now + 60) * 1_000);
                assert_eq!(shown(&hub.read(&mut r)), ["there"]);
                assert_eq!(waiting(&r), ["a deletion"], "{copied}");
            }
        }
    }

    /// The numbers in lost entries are of the hub their own failover left,
    /// where one may be this device's text, copied from the hub before.
    #[test]
    fn a_deletion_carried_over_may_be_of_a_text_from_the_hub_before() {
        for mut hub in both() {
            let mut r = with_copies();
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            sent(&mut r, 100, "lost", now - 60);
            let hubs = [r.e.hub_name().to_owned(), B.0.to_owned()];
            for (to, from) in [B, HOME].into_iter().zip(&hubs) {
                let moved = failover_to(to, &by, r.log(), from, r.e.now());
                r.e.take_entry(&moved);
                r.e.set_time((r.e.now() + 2_000) * 1_000);
            }
            // Away for both.
            r.e.move_to(HOME.0, HOME.1).unwrap();
            let lost = r.signed(&by, deletes(100, channel), None);
            r.e.lost_were_carried(&[lost], &[]);
            if !hub.says.is_empty() {
                // The second copy had less of it.
                hub.says = vec![100, 90];
            }
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            let events = hub.read(&mut r);
            assert!(waiting(&r).is_empty());
            assert_eq!(given_back(&events), ["lost"]);
        }
    }

    #[test]
    fn a_lost_version_is_given_back_and_a_lost_item_goes_again() {
        for mut hub in both() {
            let mut r = with_copies();
            let now = r.e.now();
            // Neither has notes, and the version names its files.
            let (mut item, mut version) = (Queued::text(""), Queued::text(""));
            if let Some(pb::content::Kind::Text(t)) = &mut item.content.kind {
                t.title = "Kit".into();
                t.library_item = Some(Default::default());
            }
            if let Some(pb::content::Kind::Text(t)) = &mut version.content.kind {
                t.title = "1.0".into();
                t.library_version = Some(Default::default());
            }
            note(&mut r, 96, item, now - 60);
            note(&mut r, 97, version, now - 60);
            fails_over(&mut r, HOME);
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            let events = hub.read(&mut r);
            assert_eq!(given_back(&events), [""]);
            let again = waiting(&r);
            assert_eq!(again.len(), 1);
        }
    }

    #[test]
    fn a_text_in_a_thread_that_was_copied_isnt_missed() {
        for mut hub in both() {
            let mut r = with_copies();
            let now = r.e.now();
            let mut reply = Queued::text("with a file");
            hub.rows.clear();
            hub.takes(&mut r, 80, text("root"), now - HOUR);
            let hash = {
                let row = hub.rows[&80].clone();
                let group =
                    r.e.slots_mut()
                        .get_mut(&r.channel)
                        .unwrap()
                        .group_mut()
                        .as_mut();
                let opened = group.unwrap().open_history(&row.envelope, row.epoch);
                opened.unwrap().id
            };
            reply.thread = Some(ThreadRef { id: 80, hash });
            if let Some(pb::content::Kind::Text(t)) = &mut reply.content.kind {
                t.attachments.push(Default::default());
            }
            let (id, content) = (reply.send_id, reply.content.clone());
            note(&mut r, 97, reply, now - 60);
            fails_over(&mut r, HOME);
            hub.takes_as(&mut r, 97, content, now - 60, id);
            hub.rows.get_mut(&97).unwrap().thread = 80;
            let events = hub.read(&mut r);
            assert!(waiting(&r).is_empty() && told(&events).is_empty());
            assert!(given_back(&events).is_empty());
            assert_eq!((r.e.sent().len(), r.e.sent()[0].space), (1, HOME.1));
        }
    }

    #[test]
    fn a_lost_edit_in_a_thread_is_given_back_with_what_became_of_its_message() {
        for mut hub in both() {
            for changed in [true, false] {
                hub.rows.clear();
                let mut r = with_copies();
                let now = r.e.now();
                hub.takes(&mut r, 80, text("root"), now - HOUR);
                let hash = {
                    let row = hub.rows[&80].clone();
                    let group =
                        r.e.slots_mut()
                            .get_mut(&r.channel)
                            .unwrap()
                            .group_mut()
                            .as_mut();
                    let opened = group.unwrap().open_history(&row.envelope, row.epoch);
                    opened.unwrap().id
                };
                let mut lost = Queued::text("");
                (lost.content, lost.queued_at) = (edit(85, [8; 16], "lost edit"), now + 100);
                lost.thread = Some(ThreadRef { id: 80, hash });
                note(&mut r, 95, lost, now + 100);
                r.e.set_time((now + 400) * 1_000);
                fails_over(&mut r, HOME);
                hub.takes(&mut r, 90, text("there"), now - HOUR);
                hub.holds(&r, 85, now - HOUR);
                hub.rows.get_mut(&85).unwrap().thread = 80;
                if changed {
                    let edit = edit(85, [8; 16], "elsewhere");
                    hub.takes_in(&mut r, 80, 1 << 25, edit, now + 401);
                }
                r.e.set_time((now + 410) * 1_000);
                let events = hub.read(&mut r);
                assert!(waiting(&r).is_empty(), "{changed}");
                let why = if changed { EDIT_OLDER } else { EDIT_LOST };
                assert_eq!(edits_back(&events), [("lost edit", why)], "{changed}");
            }
        }
    }

    #[test]
    fn a_channel_deleted_since_keeps_nothing_open() {
        for mut hub in both() {
            let mut r = with_copies();
            let (by, now) = (r.owner_key(), r.e.now());
            r.write(&by, channel("short-lived"), None);
            let all = r.log().channels.keys().copied();
            let other = all.filter(|c| *c != r.channel).max().unwrap();
            sent(&mut r, 95, "of old", now - 60);
            r.e.sent_mut().back_mut().unwrap().channel = other;
            fails_over(&mut r, HOME);
            let gone = pb::DeleteChannel { channel: other };
            r.write(&by, Change::DeleteChannel(gone), None);
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            let events = hub.read(&mut r);
            assert!(given_back(&events).is_empty());
            r.e.copied_through_kept(r.channel);
            r.e.copied_through_kept(other);
            assert!(r.e.unsettled_channels().is_empty());
            assert!(r.e.divergence.unsettled.left.is_empty() && r.e.sent().is_empty());
        }
    }

    /// The app drops what this names from what it keeps.
    #[test]
    fn a_deletion_in_the_log_is_said_only_of_a_number_that_still_names_it() {
        for mut hub in both() {
            let mut r = with_copies();
            let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
            r.write(&by, deletes(80, channel), None);
            r.write(&by, deletes(95, channel), None);
            assert_eq!(r.e.deleted_by_log().len(), 2);
            fails_over(&mut r, HOME);
            assert!(r.e.deleted_by_log().is_empty());
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            hub.read(&mut r);
            restarts(&mut r);
            let said = r.e.deleted_by_log();
            // Whatever the hub says of its own numbers.
            assert!(said.contains(&(channel, 80)));
            assert!(!said.contains(&(channel, 95)));
            r.write(&by, deletes(200, channel), None);
            assert!(r.e.deleted_by_log().contains(&(channel, 200)));
        }
    }

    /// Between the copy's promised end and the hub's own numbers, what is
    /// there is the same, and what isn't is lost.
    #[test]
    fn what_the_copy_had_above_its_promised_end_stands() {
        let mut r = with_copies();
        let now = r.e.now();
        for (id, body) in [(95, "copied too"), (96, "lost")] {
            sent(&mut r, id, body, now - 60);
        }
        let there = r.e.sent()[0].text.send_id;
        fails_over(&mut r, HOME);
        let mut hub = both().into_iter().nth(1).unwrap();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.takes_as(&mut r, 95, text("copied too"), now - 60, there);
        // What was read up to there stays read.
        assert_eq!(copied(&hub.read(&mut r)), [(r.channel, Some(95))]);
        assert_eq!(waiting(&r), ["lost"]);
        // Nothing in question: nothing is looked up.
        let mut r = with_copies();
        fails_over(&mut r, HOME);
        hub.asked = 0;
        hub.read(&mut r);
        let asked = std::mem::take(&mut hub.asked);
        assert_eq!(copied(&hub.read(&mut r)), []);
        hub.asked = 0;
        r.e.disconnected();
        r.e.copied_through_kept(r.channel);
        hub.read(&mut r);
        assert_eq!(asked, hub.asked, "as many as on any connection");
    }

    #[test]
    fn a_reply_goes_without_a_message_that_was_lost_and_a_pin_is_told_of() {
        for mut hub in both() {
            let mut r = with_copies();
            let (channel, now) = (r.channel, r.e.now());
            let mut reply = Queued::text("an answer");
            if let Some(pb::content::Kind::Text(t)) = &mut reply.content.kind {
                t.reply_to = 95u64.to_be_bytes().to_vec();
                t.reply_ref = vec![5; 16];
            }
            r.e.outbox_mut()
                .queue_mut(channel)
                .push_back(Outgoing::Text(reply));
            let pins = pb::content::Kind::Pins(pb::PinList::default());
            let pins = pb::Content { kind: Some(pins) };
            r.e.outbox_mut()
                .queue_mut(channel)
                .push_back(Outgoing::Pins(pins));
            fails_over(&mut r, HOME);
            assert_eq!(told(&r.e.take().1), [PINS_LOST]);
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            let events = hub.read(&mut r);
            assert_eq!(told(&events), [QUOTE_LOST]);
            assert_eq!(r.e.outbox().queue(channel).len(), 1);
            let Some(Outgoing::Text(t)) = r.e.outbox().queue(channel).front() else {
                panic!("it waits");
            };
            assert!(rich::shown(&t.content).unwrap().reply_to.is_none());
        }
    }

    // -- What the word of a hub isn't good for ---------------------------------

    /// It says nothing of one of two failovers, as after a version before.
    #[test]
    fn a_failover_the_hub_says_nothing_of_is_read_from_the_messages() {
        for known in [0, 1] {
            let mut r = with_copies();
            let now = r.e.now();
            sent(&mut r, 95, "lost", now - 60);
            let hubs = [r.e.hub_name().to_owned(), B.0.to_owned()];
            let by = r.owner_key();
            for (to, from) in [B, HOME].into_iter().zip(&hubs) {
                let moved = failover_to(to, &by, r.log(), from, r.e.now());
                r.e.take_entry(&moved);
                r.e.set_time((r.e.now() + 2_000) * 1_000);
            }
            r.e.move_to(HOME.0, HOME.1).unwrap();
            let mut hub = Hub::default();
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            hub.takes(&mut r, 95, text("another's"), now + 5);
            r.e.set_time((r.e.now() + 60) * 1_000);
            let entry = r.e.failovers()[known];
            let says = pb::Takeover {
                entry,
                copied: 95,
                first: 1 << 24,
            };
            hub.signs_in(&mut r);
            r.e.divergence.unsettled.hub_says(&[says]);
            r.e.settling_starts();
            assert!(r.e.divergence.unsettled.said_through().is_none());
            r.e.channels_mut()
                .entry(r.channel)
                .or_default()
                .set_ready(true);
            r.e.ask_newest(r.channel);
            let events = hub.answers(&mut r);
            assert_eq!(copied(&events), [(r.channel, Some(90))]);
            assert_eq!(waiting(&r), ["lost"]);
        }
    }

    /// It says so only as the conversation is opened: whoever read the copy
    /// as it became the hub opens it again first.
    #[test]
    fn a_reader_of_the_copy_settles_nothing_before_it_opens_it_again() {
        let mut r = with_copies();
        let (now, by) = (r.e.now(), r.owner_key());
        sent(&mut r, 95, "lost", now - 60);
        let old = r.e.hub_name().to_owned();
        r.e.read_at(HOME.0, HOME.1).unwrap();
        r.e.set_signed_in(true);
        let moved = failover_to(HOME, &by, r.log(), &old, now);
        r.e.take_entry(&moved);
        let (_, events) = r.e.take();
        let (domain, space) = (HOME.0.to_owned(), HOME.1);
        assert!(events.contains(&Event::Moved { domain, space }));
        r.e.move_to(HOME.0, HOME.1).unwrap();
        assert!(!r.e.signed_in());
        r.e.settling_starts();
        assert!(r.e.divergence.unsettled.holds(r.channel) && copied(&r.e.take().1).is_empty());
        r.e.open_space(now * 1_000);
        let opens = r.requests().into_iter();
        assert!({ opens }.any(|(_, q)| matches!(q, Request::OpenSpace(_))));
        let mut hub = both().into_iter().nth(1).unwrap();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        assert_eq!(copied(&hub.read(&mut r)), [(r.channel, Some(90))]);
        assert_eq!(waiting(&r), ["lost"]);
    }

    /// The server can't read what these are of, and takes them.
    #[test]
    fn a_change_of_a_message_the_hub_lacks_is_held_back_here() {
        for mut hub in both() {
            let mut r = with_copies();
            let (channel, now) = (r.channel, r.e.now());
            for content in [edit(95, [5; 16], "edited"), reaction(95, [5; 16])] {
                let queued = Queued::placed(content, None);
                r.e.outbox_mut()
                    .queue_mut(channel)
                    .push_back(Outgoing::Text(queued));
            }
            fails_over(&mut r, HOME);
            hub.takes(&mut r, 90, text("there"), now - HOUR);
            if hub.says.is_empty() {
                hub.takes(&mut r, 95, text("another's"), now + 5);
            }
            r.e.set_time((now + 60) * 1_000);
            let events = hub.read(&mut r);
            assert!(waiting(&r).is_empty());
            let refused = events.iter().filter_map(|e| match e {
                Event::EditRefused { message, .. } => Some(message.as_str()),
                _ => None,
            });
            assert_eq!(refused.collect::<Vec<_>>(), [LOST]);
            assert_eq!(told(&events), [REACTIONS_LOST]);
        }
    }

    #[test]
    fn a_deletion_of_what_the_hub_lacks_is_done() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        let named = [(94, [7; 16])];
        r.e.delete_message(channel, &named, None, Signing::Known, now * 1_000);
        let head = r.log().head_sequence;
        r.send_queued(head).unwrap();
        r.answer(|p| matches!(p, Pending::Send { .. }), not_found());
        assert!(waiting(&r).is_empty());
        let events = r.e.take().1;
        assert!(events.contains(&Event::MessageDeleted { channel, id: 94 }));
        assert!(said(&events).is_empty() && given_back(&events).is_empty());
    }

    fn not_found() -> Reply {
        Reply::Error(pb::Error {
            code: pb::ErrorCode::NotFound.into(),
            message: "This message was lost.".into(),
            ..Default::default()
        })
    }

    /// Swept there since it was looked up, say.
    #[test]
    fn a_moderators_deletion_the_hub_finds_nothing_for_is_over() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        assert!(r.e.change(deletes(95, channel), now * 1_000));
        fails_over(&mut r, HOME);
        let mut hub = both().into_iter().nth(1).unwrap();
        hub.takes(&mut r, 95, text("meant"), now - 60);
        hub.read(&mut r);
        assert_eq!(asked(&r), [deletes(95, channel)]);
        r.e.take();
        r.answer(|p| matches!(p, Pending::Submit(_)), not_found());
        assert_eq!(asked(&r), []);
        assert!(r.e.divergence.unsettled.gone.iter().all(|g| !g.again));
        let events = r.e.take().1;
        assert!(events.contains(&Event::MessageDeleted { channel, id: 95 }));
        assert!(said(&events).is_empty() && given_back(&events).is_empty());
        restarts(&mut r);
        hub.rows.clear();
        hub.read(&mut r);
        assert!(asked(&r).is_empty());
    }

    /// Too high a number for what was copied, and too low a one for the
    /// hub's own.
    #[test]
    fn numbers_that_arent_true_lose_nothing_and_hit_nothing() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        assert!(r.e.change(deletes(120, channel), now * 1_000));
        sent(&mut r, 95, "lost", now - 60);
        fails_over(&mut r, HOME);
        let mut hub = Hub {
            says: vec![100],
            gap: 10,
            ..Hub::default()
        };
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.holds(&r, 120, now - 5);
        let events = hub.read(&mut r);
        assert_eq!(waiting(&r), ["lost"]);
        r.e.set_time((now + 60) * 1_000);
        r.e.settling_tick();
        let mut events = [events, r.e.take().1].concat();
        events.append(&mut hub.read(&mut r));
        assert!(!asked(&r).contains(&deletes(120, channel)));
        assert_eq!(told(&events), [DELETION_UNSURE]);
    }

    /// The keys that may show what became of a text come by what is sent.
    #[test]
    fn asking_for_keys_doesnt_wait_until_it_is_known_what_the_hub_holds() {
        let mut r = with_copies();
        let (channel, now) = (r.channel, r.e.now());
        sent(&mut r, 95, "lost", now - 60);
        r.e.outbox_mut()
            .queue_mut(channel)
            .push_back(Outgoing::Text(Queued::text("queued")));
        fails_over(&mut r, HOME);
        let nothing = pb::Content::default();
        r.e.outbox_mut()
            .queue_mut(channel)
            .push_back(Outgoing::Control(nothing));
        r.e.set_signed_in(true);
        r.e.set_member(true);
        let head = r.log().head_sequence;
        let (sent, _) = r.send_queued(head).expect("it goes");
        assert!(sent.control && waiting(&r) == ["queued"]);
        // Nor does its answer count for a text that goes again meanwhile.
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("there"), now - HOUR);
        hub.read(&mut r);
        assert_eq!(waiting(&r), ["lost", "queued"]);
        r.accept(101, now);
        assert_eq!(waiting(&r), ["lost", "queued"]);
    }

    /// `changes` by `by`, dated `at`, as if the hub before had taken them.
    fn made_up(r: &Read, by: &SigningKey, changes: &[Change], at: u64) -> Vec<Signed> {
        let base = r.log().failover_base.as_deref().unwrap();
        let (mut sequence, mut hash) = (base.head_sequence, base.head_hash);
        let mut entries = Vec::new();
        for change in changes {
            let entry = sign_entry(by, sequence + 1, Some(hash), at, change.clone());
            (sequence, hash) = (sequence + 1, entry_hash(&entry));
            entries.push(entry);
        }
        entries
    }

    /// Whoever lost the right to it since could date it as they like: nothing
    /// somebody else wrote is made again here by itself, wherever it comes
    /// from. The person who may is told who did what.
    #[test]
    fn what_somebody_else_took_away_is_told_by_name_and_never_signed() {
        for way in ["held", "carried", "offered"] {
            for ahead in [false, true] {
                let (mut r, eve, webhook) = with_an_admin();
                let by = r.owner_key();
                r.write(&by, channel("old plans"), None);
                let (plans, first) = (r.log().head_sequence, r.channel);
                let now = r.e.now();
                sent(&mut r, 80, "of old", now - 60);
                r.e.sent_mut().back_mut().unwrap().channel = plans;
                let copies = |add: &[&str], remove: &[&str]| {
                    let all = |of: &[&str]| of.iter().map(|h| (*h).to_owned()).collect();
                    Change::ReplicaSet(pb::ReplicaSet {
                        add: all(add),
                        remove: all(remove),
                        homes: pb::ReplicaHomes::Off.into(),
                    })
                };
                let changes = [
                    Change::DeleteChannel(pb::DeleteChannel { channel: plans }),
                    copies(&[], &[C.0]),
                    Change::DeleteWebhook(pb::DeleteWebhook { webhook }),
                ];
                let at = if ahead { now + 10 * 365 * 86_400 } else { now };
                if way == "held" {
                    let (base, old) = (r.log().clone(), r.e.hub_name().to_owned());
                    let moved = failover_to(B, &by, &base, &old, now);
                    let mut hash = base.head_hash;
                    for (n, change) in (1..).zip(&changes) {
                        let sequence = base.head_sequence + n;
                        let entry = sign_entry(&eve, sequence, Some(hash), at, change.clone());
                        hash = entry_hash(&entry);
                        r.e.take_entry(&entry);
                    }
                    assert!(r.e.took_over_a_shorter_log(&moved));
                } else {
                    fails_over(&mut r, B);
                    r.write(&by, copies(&[], &[C.0]), None);
                    r.write(&by, copies(&[C.0], &[]), None);
                }
                let roles = pb::SetMemberRoles {
                    member: eve.public().to_vec(),
                    roles: vec![],
                };
                r.write(&by, Change::SetMemberRoles(roles), None);
                let entries = made_up(&r, &eve, &changes, at);
                match way {
                    "carried" => {
                        let carried = Change::LostBranch(pb::LostBranch { entries });
                        r.write(&eve, carried, None);
                    }
                    "offered" => offers(&mut r, entries),
                    _ => {}
                }
                r.e.set_time((now + 60) * 1_000);
                let mut hub = Hub::default();
                r.channel = plans;
                hub.takes(&mut r, 70, text("root"), now - HOUR);
                r.channel = first;
                let mut events = Vec::new();
                for _ in 0..2 {
                    events.append(&mut hub.reads(&mut r, &[first, plans]));
                    let made = |c: &Change| !matches!(c, Change::LostBranch(_));
                    assert!(!asked(&r).iter().any(made), "{way} {:?}", asked(&r));
                    restarts(&mut r);
                }
                let said = said(&events).join(" ");
                let told = way != "offered";
                let times = said.matches("Someone deleted the channel old plans");
                assert_eq!(times.count(), usize::from(told), "{way} {said}");
                let open = r.e.left_open().into_iter().map(|l| l.way);
                let expected = Vec::from_iter(told.then_some(WayIn::Webhook(webhook)));
                assert_eq!(Vec::from_iter(open), expected, "{way}");
                // The text sent there isn't dropped without a word.
                let back = given_back(&events).contains(&"of old".to_owned());
                let waits = r.e.outbox().queue(plans).len() == 1;
                assert!(back || waits, "{way}");
            }
        }
    }

    /// Nor is a message deleted, or hidden from whoever may delete it.
    #[test]
    fn a_message_somebody_else_deleted_is_shown_to_whoever_may_delete_it_again() {
        for held in [true, false] {
            let (mut r, eve, _) = with_an_admin();
            let (channel, now) = (r.channel, r.e.now());
            let deletion = deletes(90, channel);
            let mut hub = Hub::default();
            hub.takes(&mut r, 90, text("rude"), now - 60);
            hub.live(&mut r, 90);
            let lost = loses(&mut r, &eve, std::slice::from_ref(&deletion));
            if !held {
                (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
                r.e.divergence.unsettled.to_delete.clear();
                r.e.lost_were_carried(&lost, &[]);
            }
            r.e.take();
            r.e.set_time((now + 60) * 1_000);
            let events = hub.read(&mut r);
            assert!(asked_deletions(&r).is_empty(), "{held}");
            let hidden = Event::MessageDeleted { channel, id: 90 };
            assert!(!events.contains(&hidden), "{held}");
            assert!(shown(&events).contains(&"rude".to_owned()), "{held}");
            let said = said(&events);
            let told = |s: &&String| s.contains("Someone had deleted a message here");
            assert_eq!(said.iter().filter(told).count(), 1, "{said:?}");
            // At the message too, until it is deleted or let be.
            restarts(&mut r);
            let there = r.e.still_there();
            assert_eq!(there.len(), 1);
            assert_eq!((there[0].channel, there[0].message), (channel, Some(90)));
            assert_eq!(there[0].by, Some(eve.public()));
            if held {
                r.e.let_be(&there[0].id);
            } else {
                let by = r.owner_key();
                r.write(&by, deletes(90, channel), None);
            }
            assert!(r.e.still_there().is_empty());
        }
    }

    /// A way in that somebody else had closed is shown to whoever may close
    /// it: until it is closed again, or let be, and never again after that.
    #[test]
    fn a_way_in_left_open_is_shown_until_it_is_closed_or_let_be() {
        for how in ["closed", "let be", "no rights"] {
            let (mut r, eve, webhook) = with_an_admin();
            let by = r.owner_key();
            let joining = |policy: pb::JoinPolicy| {
                Change::SetCommunity(pb::SetCommunity {
                    join_policy: Some(policy.into()),
                    ..Default::default()
                })
            };
            let (open, closed) = (
                joining(pb::JoinPolicy::Open),
                joining(pb::JoinPolicy::InviteOnly),
            );
            r.write(&by, open.clone(), None);
            let deleted = Change::DeleteWebhook(pb::DeleteWebhook { webhook });
            loses(&mut r, &eve, &[closed.clone(), deleted.clone()]);
            Hub::default().read(&mut r);
            let ways = |r: &Read| Vec::from_iter(r.e.left_open().into_iter().map(|l| l.way));
            assert_eq!(ways(&r), [WayIn::Joining, WayIn::Webhook(webhook)]);
            restarts(&mut r);
            Hub::default().read(&mut r);
            assert_eq!(ways(&r), [WayIn::Joining, WayIn::Webhook(webhook)]);
            match how {
                "closed" => {
                    // By anybody, and opened again on purpose later.
                    r.write(&eve, closed, None);
                    assert_eq!(ways(&r), [WayIn::Webhook(webhook)]);
                    r.write(&by, open, None);
                    assert_eq!(ways(&r), [WayIn::Webhook(webhook)]);
                    r.write(&by, deleted, None);
                }
                "let be" => {
                    for l in r.e.left_open() {
                        r.e.let_be(&l.id);
                    }
                    restarts(&mut r);
                    Hub::default().read(&mut r);
                }
                _ => {
                    // This device is a member's without rights from now on.
                    let plain = SigningKey::generate();
                    r.e.keys_mut().identity = plain;
                }
            }
            assert!(ways(&r).is_empty(), "{how}");
        }
    }

    /// This member's own word on when, too, with a clock that was ahead.
    #[test]
    fn a_channel_with_texts_from_after_the_failover_isnt_deleted_again() {
        for ahead in [0, 10 * 365 * 86_400] {
            let mut r = with_copies();
            let (now, by, first) = (r.e.now(), r.owner_key(), r.channel);
            r.write(&by, channel("old plans"), None);
            let plans = r.log().head_sequence;
            let (base, old) = (r.log().clone(), r.e.hub_name().to_owned());
            let deletion = Change::DeleteChannel(pb::DeleteChannel { channel: plans });
            let entry = sign_entry(
                &by,
                base.head_sequence + 1,
                Some(base.head_hash),
                now + ahead,
                deletion.clone(),
            );
            r.e.take_entry(&entry);
            let moved = failover_to(B, &by, &base, &old, now);
            assert!(r.e.took_over_a_shorter_log(&moved));
            r.e.set_time((now + 60) * 1_000);
            let mut hub = Hub::default();
            r.channel = plans;
            hub.takes(&mut r, 70, text("since"), now + 30);
            r.channel = first;
            let events = hub.reads(&mut r, &[first, plans]);
            assert!(!asked(&r).contains(&deletion), "{ahead}");
            assert_eq!(said(&events).len(), 1);
        }
    }

    fn post_of(webhook: Id, body: &str) -> pb::Content {
        let mut post = text(body);
        if let Some(pb::content::Kind::Text(t)) = &mut post.kind {
            t.webhook = Some(pb::WebhookMark { webhook });
        }
        post
    }

    /// Its webhook was deleted long after, or the server alone says there is
    /// one.
    #[test]
    fn a_post_of_a_webhook_that_is_gone_is_nobodys_own_words() {
        let (mut r, _, webhook) = with_an_admin();
        let (by, now) = (r.owner_key(), r.e.now());
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, post_of(webhook, "news"), now - 60);
        hub.takes(&mut r, 91, post_of(999, "made up"), now - 60);
        hub.takes(&mut r, 92, text("own words"), now - 60);
        let mut looks = |r: &mut Read| {
            let marks = hub.read(r).into_iter().filter_map(|e| match e {
                Event::Message(m) => {
                    let gone = format!("{m:?}").contains("webhook_gone: true");
                    Some((m.id, m.webhook, gone))
                }
                _ => None,
            });
            let mut marks: Vec<_> = marks.collect();
            marks.sort_unstable();
            marks
        };
        let known = [
            (90, Some(webhook), false),
            (91, None, true),
            (92, None, false),
        ];
        assert_eq!(looks(&mut r), known);
        let gone = pb::DeleteWebhook { webhook };
        r.write(&by, Change::DeleteWebhook(gone), None);
        restarts(&mut r);
        let known = [(90, None, true), (91, None, true), (92, None, false)];
        assert_eq!(looks(&mut r), known);
    }

    /// Once this device has a post it is this device's to pass on: should the
    /// hub fail before others have it, it goes to the next, whose posts have
    /// numbers of their own.
    #[test]
    fn a_webhooks_post_lost_to_a_failover_is_passed_on_again() {
        for old in [false, true] {
            let (mut r, _, webhook) = with_an_admin();
            let (channel, now) = (r.channel, r.e.now());
            let post = Queued {
                relay: Some((webhook, 5)),
                queued_at: now - 5,
                ..Queued::new(post_of(webhook, "build failed"))
            };
            let days = if old { SENDS_AGAIN_SECONDS } else { 0 };
            note(&mut r, 100, post, now - 5 - days);
            assert_eq!(r.e.sent().back().unwrap().channel, channel);
            fails_over(&mut r, B);
            let events = Hub::default().read(&mut r);
            assert!(given_back(&events).is_empty(), "nobody here wrote it");
            if old {
                assert_eq!(said(&events).len(), 1);
                continue;
            }
            assert_eq!(waiting(&r), ["build failed"]);
            restarts(&mut r);
            let head = r.log().head_sequence;
            let (sent, opened) = r.send_queued(head).unwrap();
            assert_eq!(sent.webhook_post, 0);
            let Some(pb::content::Kind::Text(t)) = opened.content.kind else {
                panic!("a text");
            };
            assert_eq!(t.webhook.map(|w| w.webhook), Some(webhook));
        }
    }

    /// A full page of posts means that there are more.
    #[test]
    fn a_hub_cant_have_an_app_pass_on_posts_without_end() {
        let (mut r, _, webhook) = with_an_admin();
        let channel = r.channel;
        has_a_group(&mut r, channel);
        r.e.set_signed_in(true);
        r.e.set_member(true);
        let (began, mut id, mut passed_on) = (r.e.now_ms(), 0, 0);
        r.e.ask_posts();
        for second in 0..3_600 {
            r.e.tick(began + second * 1_000);
            for _ in 0..100 {
                r.e.pump();
                let asked = r.requests();
                let posts = |q: &Request| matches!(q, Request::GetWebhookPosts(_));
                if !asked.iter().any(|(_, q)| posts(q)) {
                    break;
                }
                let posts = (0..20).map(|n| pb::WebhookPost {
                    id: id + n,
                    webhook,
                    channel,
                    content: "again".into(),
                    received_at: 0,
                });
                let posts = pb::WebhookPosts {
                    posts: posts.collect(),
                };
                let asks = |p: &Pending| matches!(p, Pending::WebhookPosts);
                r.answer(asks, Reply::WebhookPosts(posts));
                id += 20;
                passed_on += std::mem::take(r.e.outbox_mut().queue_mut(channel)).len();
                r.e.news();
                r.e.relayed_one();
            }
        }
        // What webhooks may send is less.
        assert!((7_000..8_000).contains(&passed_on), "{passed_on}");
    }

    /// Both sides' groups went on from the same step, so that neither reads
    /// the other's next change: nobody broke anything. So where the server was
    /// restored and took other changes since.
    #[test]
    fn after_a_failover_nobody_is_named_for_a_change_that_doesnt_open() {
        // It stayed; the hub failed; it moved while the hub answered.
        for (how, differs) in [(0, false), (1, false), (2, false), (0, true)] {
            let (mut r, admin, _) = with_an_admin();
            let (slot, by) = (r.channel, admin.public());
            let head = moose_e2ee::encryption::Head {
                sequence: r.log().head_sequence,
                hash: r.log().head_hash,
            };
            let group = r.e.device().create_group(slot, 0, head).unwrap();
            *r.e.slots_mut().entry(slot).or_default().group_mut() = Some(group);
            match how {
                0 => {}
                1 => fails_over(&mut r, B),
                _ => moves(&mut r, B),
            }
            r.e.set_signed_in(true);
            r.e.set_member(true);
            if differs {
                r.e.found_to_differ();
            }
            let group = r.e.slots()[&slot].group().as_ref().unwrap();
            let (epoch, id) = (group.epoch(), group.group_id());
            let mut commit = vec![0, 1, 0, 2, 16];
            commit.extend(id);
            commit.extend(epoch.to_be_bytes());
            commit.extend([3, 0, 0, 0]);
            *r.e.slots_mut().get_mut(&slot).unwrap().busy_mut() = false;
            r.e.get_commits(slot, epoch, 0, false);
            r.e.pump();
            let page = pb::Commits {
                commits: vec![pb::GroupCommit {
                    epoch,
                    commit,
                    head_sequence: r.log().head_sequence,
                    sent_by: by.to_vec(),
                    ..Default::default()
                }],
                epoch: epoch + 1,
                head_sequence: r.log().head_sequence,
                ..Default::default()
            };
            r.answer(
                |p| matches!(p, Pending::Commits { .. }),
                Reply::Commits(page),
            );
            let noted = r.e.slots()[&slot].outside().breaks().len();
            assert_eq!(noted, usize::from(how != 1 && !differs), "{how}");
        }
    }

    fn change_of(kind: usize, target: u64, of: [u8; 16], n: usize) -> pb::Content {
        let mut content = match kind {
            0 => edit(target, of, &format!("words {n}")),
            _ => reaction(target, of),
        };
        if let Some(pb::content::Kind::Reaction(r)) = &mut content.kind {
            r.remove = n == 2;
        }
        content
    }

    /// The edits given back, and why.
    fn edits_back(events: &[Event]) -> Vec<(&str, &str)> {
        let edits = events.iter().filter_map(|e| match e {
            Event::EditRefused { edit, message } => Some((&edit.edit.body[..], &message[..])),
            _ => None,
        });
        edits.collect()
    }

    /// No clock says whether it came after what another device made of the
    /// message: the person decides, who is told whether that changed since.
    #[test]
    fn a_lost_change_is_told_of_and_never_goes_again_by_itself() {
        // What the hub has besides: nothing, one from before the failover, one
        // from since, and the same from since.
        let there = [
            (None, Some(EDIT_LOST)),
            (Some((85, 1)), Some(EDIT_LOST)),
            (Some((2_000, 1)), Some(EDIT_OLDER)),
            (Some((2_000, 2)), None),
        ];
        for ((theirs, why), ahead) in { there }.into_iter().flat_map(|t| [(t, 0), (t, 5_000)]) {
            for kind in [0, 1] {
                let mut r = with_copies();
                let now = r.e.now();
                let mut hub = Hub::default();
                let send_id = random_bytes();
                hub.takes_as(&mut r, 80, text("first"), now - 100, send_id);
                let of = message_ref(&r.e.identity(), &send_id);
                if let Some((id @ 85, n)) = theirs {
                    hub.takes(&mut r, id, change_of(kind, 80, of, n), now - 60);
                }
                hub.takes(&mut r, 88, text("copied"), now - 55);
                // Two of them: the first is of no more account.
                for (id, n) in [(90, 1), (91, 2)] {
                    let mut own = Queued::placed(change_of(kind, 80, of, n), None);
                    own.queued_at = now - 50 + ahead;
                    note(&mut r, id, own, now - 50);
                }
                // One of another message, too.
                let mut other = Queued::placed(change_of(1, 88, [7; 16], 1), None);
                other.queued_at = now;
                note(&mut r, 92, other, now - 45);
                fails_over(&mut r, B);
                r.e.set_time((now + 60) * 1_000);
                if let Some((id @ 2_000, n)) = theirs {
                    hub.takes(&mut r, id, change_of(kind, 80, of, n), now + 50);
                }
                let events = hub.read(&mut r);
                let case = format!("{kind} {theirs:?} {ahead}");
                assert!(waiting(&r).is_empty(), "{case}");
                let back = why.filter(|_| kind == 0).map(|why| ("words 2", why));
                assert_eq!(edits_back(&events), Vec::from_iter(back), "{case}");
                assert_eq!(told(&events), [REACTIONS_LOST], "{case}");
                // The next one that fails has nothing left to tell of.
                fails_over(&mut r, HOME);
                r.e.set_time((now + 7_200) * 1_000);
                let events = hub.read(&mut r);
                assert!(edits_back(&events).is_empty(), "{case}");
                assert!(told(&events).is_empty(), "{case}");
            }
        }
    }

    /// Whatever the clocks said: what the server took last are its words.
    #[test]
    fn a_text_goes_again_with_the_words_it_had_last() {
        // Another device's edit came after this one's, before it, or before
        // it and heard only later; or this one's still waits.
        for (own, theirs, says) in [
            (Some(91), 92, "words 2"),
            (Some(92), 91, "words 1"),
            (None, 91, "words 1"),
        ] {
            for again in [false, true] {
                let mut r = with_copies();
                let (channel, now) = (r.channel, r.e.now());
                let mut hub = Hub::default();
                let mut first = Queued::text("first");
                first.queued_at = now - 60;
                let of = r.e.reference_of(&first);
                note(&mut r, 90, first, now - 60);
                let mine = Queued::placed(change_of(0, 90, of, 1), None);
                hub.takes(&mut r, theirs, change_of(0, 90, of, 2), now - 40);
                if let Some(id) = own {
                    note(&mut r, id, mine.clone(), now - 50);
                }
                hub.live(&mut r, theirs);
                if again {
                    // An older one is read once more after a start.
                    hub.takes(&mut r, 90, change_of(0, 90, of, 3), now - 55);
                    restarts(&mut r);
                    hub.live(&mut r, 90);
                }
                if own.is_none() {
                    r.e.outbox_mut()
                        .queue_mut(channel)
                        .push_back(Outgoing::Text(mine));
                }
                hub.rows.clear();
                fails_over(&mut r, B);
                r.e.set_time((now + 60) * 1_000);
                let events = hub.read(&mut r);
                assert_eq!(waiting(&r), [says], "{own:?} {theirs} {again}");
                assert!(edits_back(&events).is_empty(), "{own:?} {theirs} {again}");
            }
        }
    }

    /// It never went, so nobody has seen it: it goes, but where the message
    /// was changed meanwhile the person decides.
    #[test]
    fn a_change_that_waited_goes_unless_another_came_since() {
        for kind in [0, 1] {
            for changed in [false, true] {
                let mut r = with_copies();
                let (channel, now) = (r.channel, r.e.now());
                let mut hub = Hub::default();
                let send_id = random_bytes();
                hub.takes_as(&mut r, 80, text("first"), now - 100, send_id);
                let of = message_ref(&r.e.identity(), &send_id);
                let mine = Queued::placed(change_of(kind, 80, of, 1), None);
                r.e.outbox_mut()
                    .queue_mut(channel)
                    .push_back(Outgoing::Text(mine));
                fails_over(&mut r, B);
                r.e.set_time((now + 60) * 1_000);
                if changed {
                    hub.takes(&mut r, 2_000, change_of(kind, 80, of, 2), now + 50);
                }
                let events = hub.read(&mut r);
                assert_eq!(waiting(&r).len(), usize::from(!changed), "{kind}");
                let back = (changed && kind == 0).then_some(("words 1", EDIT_OLDER));
                assert_eq!(edits_back(&events), Vec::from_iter(back));
                assert_eq!(told(&events).len(), usize::from(changed && kind == 1));
            }
        }
    }

    /// The text went again by the device that wrote it, with another number:
    /// the edit given back names that one.
    #[test]
    fn a_lost_edit_names_its_text_where_another_device_sent_it_again() {
        let mut r = with_copies();
        let now = r.e.now();
        let mut hub = Hub::default();
        let send_id = random_bytes();
        let of = message_ref(&r.e.identity(), &send_id);
        let mut edited = Queued::placed(change_of(0, 90, of, 1), None);
        edited.queued_at = now - 50;
        note(&mut r, 91, edited, now - 50);
        fails_over(&mut r, B);
        r.e.set_time((now + 60) * 1_000);
        hub.takes_as(&mut r, 2_000, text("first"), now + 30, send_id);
        let events = hub.read(&mut r);
        assert!(waiting(&r).is_empty());
        let targets = events.iter().filter_map(|e| match e {
            Event::EditRefused { edit, .. } => Some(edit.edit.target),
            _ => None,
        });
        assert_eq!(targets.collect::<Vec<_>>(), [2_000]);
    }

    /// It would pass for a new one.
    #[test]
    fn a_message_somebody_else_deleted_that_comes_again_is_marked_and_told_once() {
        for held in [true, false] {
            for live in [true, false] {
                let (mut r, eve, _) = with_an_admin();
                let (channel, now) = (r.channel, r.e.now());
                let mut hub = Hub::default();
                let ids = [random_bytes(), random_bytes()];
                for (n, send_id) in ids.into_iter().enumerate() {
                    let id = 90 + n as u64;
                    hub.takes_as(&mut r, id, text(&format!("rude {n}")), now - 60, send_id);
                }
                hub.read(&mut r);
                let lost = loses(&mut r, &eve, &[deletes(90, channel), deletes(91, channel)]);
                if !held {
                    (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
                    r.e.divergence.unsettled.to_delete.clear();
                    r.e.lost_were_carried(&lost, &[]);
                }
                hub.rows.clear();
                r.e.take();
                r.e.set_time((now + 60) * 1_000);
                let mut events = hub.read(&mut r);
                assert!(r.e.still_there().is_empty() && said(&events).is_empty());
                restarts(&mut r);
                for (n, send_id) in ids.into_iter().enumerate() {
                    let id = 2_000 + n as u64;
                    hub.takes_as(&mut r, id, text(&format!("rude {n}")), now + 60, send_id);
                    if live {
                        hub.live(&mut r, id);
                    }
                }
                events = hub.read(&mut r);
                let shown = shown(&events);
                assert!(shown.contains(&"rude 0".into()), "{held} {live}");
                assert_eq!(said(&events).len(), 1, "{:?}", said(&events));
                assert!(asked_deletions(&r).is_empty());
                let there = r.e.still_there();
                let there: Vec<_> = there.iter().map(|s| s.message).collect();
                assert_eq!(there, [Some(2_000), Some(2_001)], "{held} {live}");
                // Let be, it stays so.
                let id = r.e.still_there()[0].id.clone();
                r.e.let_be(&id);
                restarts(&mut r);
                let events = hub.read(&mut r);
                assert!(said(&events).is_empty());
                assert_eq!(r.e.still_there().len(), 1);
            }
        }
    }

    #[test]
    fn many_lost_deletions_are_told_of_once_for_each_channel() {
        for held in [true, false] {
            let (mut r, eve, _) = with_an_admin();
            let (channel, now) = (r.channel, r.e.now());
            let mut hub = Hub::default();
            for id in 100..140 {
                hub.takes(&mut r, id, text(&format!("rude {id}")), now - 60);
                hub.live(&mut r, id);
            }
            let all: Vec<Change> = (100..140).map(|id| deletes(id, channel)).collect();
            let lost = loses(&mut r, &eve, &all);
            if !held {
                (r.e.divergence.lost_branch, r.e.divergence.lost_before) = Default::default();
                r.e.divergence.unsettled.to_delete.clear();
                r.e.lost_were_carried(&lost, &[]);
            }
            r.e.take();
            r.e.set_time((now + 60) * 1_000);
            let said = said(&hub.read(&mut r));
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains("deleted 40 messages") && said[0].contains("all of them"));
            assert_eq!(r.e.still_there().len(), 40);
        }
    }

    /// This member becomes a moderator only after the failover.
    #[test]
    fn who_gets_the_right_later_is_told_of_what_was_lost() {
        let (mut r, eve, webhook) = with_an_admin();
        let (channel, now, by) = (r.channel, r.e.now(), r.owner_key());
        r.write(&by, self::channel("old plans"), None);
        let plans = r.log().head_sequence;
        let me = SigningKey::generate();
        admits(&mut r, &me);
        r.e.keys_mut().identity = SigningKey::from_seed(&me.to_seed());
        let mut hub = Hub::default();
        hub.takes(&mut r, 90, text("rude"), now - 60);
        hub.live(&mut r, 90);
        let lost = [
            deletes(90, channel),
            Change::DeleteWebhook(pb::DeleteWebhook { webhook }),
            Change::DeleteChannel(pb::DeleteChannel { channel: plans }),
        ];
        loses(&mut r, &eve, &lost);
        r.e.take();
        r.e.set_time((now + 60) * 1_000);
        hub.read(&mut r);
        assert!(r.e.still_there().is_empty() && r.e.left_open().is_empty());
        restarts(&mut r);
        assert!(
            !said(&hub.read(&mut r))
                .iter()
                .any(|s| s.contains("old plans"))
        );
        let role = *{ r.log().roles.keys() }.max().unwrap();
        let roles = pb::SetMemberRoles {
            member: me.public().to_vec(),
            roles: vec![role],
        };
        r.write(&by, Change::SetMemberRoles(roles), None);
        let events = r.e.take().1;
        let told = |events: &[Event]| {
            let all = said(events).into_iter();
            all.filter(|s| s.contains("old plans")).count()
        };
        assert_eq!(told(&events), 1);
        assert_eq!(r.e.left_open().len(), 1);
        assert_eq!(r.e.still_there().len(), 1);
        restarts(&mut r);
        assert_eq!(told(&hub.read(&mut r)), 0);
    }

    fn speaks_of_a_failover(said: &str) -> bool {
        ["failed", "took over"].iter().any(|w| said.contains(w))
    }

    /// Whatever this file says of a failover, whoever words it.
    #[test]
    fn after_a_restore_nothing_is_said_of_a_server_that_failed() {
        let (r, ..) = with_an_admin();
        let code = include_str!("taken_over.rs");
        let code = &code[..code.find("\nmod tests {").unwrap()];
        let table = code.find("const IN_WORDS_OF_A_RESTORE").unwrap();
        let after = table + code[table..].find("\n];").unwrap();
        let lines = code[..table].lines().chain(code[after..].lines());
        let lines = lines.filter(|line| !line.trim_start().starts_with("//"));
        let said = lines.flat_map(|line| line.split('"').skip(1).step_by(2));
        let said: Vec<&str> = said.filter(|s| speaks_of_a_failover(s)).collect();
        assert!(said.len() >= 25, "{}", said.len());
        for said in said {
            let now = r.e.in_words_of_what_happened(said.to_owned());
            assert!(!speaks_of_a_failover(&now), "{said}\n{now}");
        }
    }

    #[test]
    fn what_a_restore_left_open_is_not_put_down_to_a_failover() {
        let (mut r, eve, webhook) = with_an_admin();
        let (by, channel) = (r.owner_key(), r.channel);
        let carol = SigningKey::generate();
        admits(&mut r, &carol);
        let role = r.log().members[&eve.public()].roles.iter().next().copied();
        let role = role.unwrap();
        let member = carol.public().to_vec();
        let roles = |roles| {
            Change::SetMemberRoles(pb::SetMemberRoles {
                member: member.clone(),
                roles,
            })
        };
        r.write(&by, roles(vec![role]), None);
        let code_hash = moose_core::community::invite_code_hash(b"open").to_vec();
        let invite = pb::CreateInvite {
            code_hash: code_hash.clone(),
            code_key: SigningKey::generate().public().to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::CreateInvite(invite), None);
        let policy = |to: pb::JoinPolicy| {
            Change::SetCommunity(pb::SetCommunity {
                join_policy: Some(to.into()),
                ..Default::default()
            })
        };
        r.write(&by, policy(pb::JoinPolicy::Open), None);
        let kick = pb::Kick {
            member: member.clone(),
            ..Default::default()
        };
        let ban = pb::Ban {
            member: member.clone(),
            ..Default::default()
        };
        let timeout = pb::Timeout {
            member: member.clone(),
            until: r.e.now() + 600,
            ..Default::default()
        };
        let edit = pb::EditRole {
            role,
            permissions: Some(0),
            ..Default::default()
        };
        let denies = pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Member(member.clone())),
            deny: Permissions::VIEW_CHANNEL.0,
            ..Default::default()
        };
        let rotate = pb::RotateWebhook {
            webhook,
            token_hash: vec![3; 32],
        };
        let revoke = pb::RevokeInvite { code_hash };
        let delete = pb::DeleteWebhook { webhook };
        // Each with how many it leaves open: what took rights only where a
        // member carried it over, which takes a failover.
        let lost = [
            (&carol, Change::Leave(pb::Leave {}), 1),
            (&by, Change::Kick(kick), 1),
            (&by, Change::Ban(ban), 1),
            (&by, Change::Timeout(timeout), 1),
            (&by, Change::RevokeInvite(revoke), 1),
            (&by, Change::DeleteWebhook(delete), 1),
            (&by, Change::RotateWebhook(rotate), 1),
            (&by, policy(pb::JoinPolicy::InviteOnly), 1),
            (&by, Change::EditRole(edit), 0),
            (&by, Change::DeleteRole(pb::DeleteRole { role }), 0),
            (&by, roles(vec![]), 0),
            (&by, Change::SetOverwrite(denies), 0),
        ];
        for (who, change, count) in lost {
            let (base, from) = (r.log().clone(), r.e.log().len());
            r.write(who, change.clone(), None);
            r.e.divergence.unsettled.left_open = r.e.log_mut().split_off(from);
            r.e.set_community(Some(base));
            let open = r.e.left_open();
            assert_eq!(open.len(), count, "{change:?} {open:?}");
            for open in open {
                assert!(!speaks_of_a_failover(&open.text), "{}", open.text);
                let older = open.text.contains("was put back to an older state");
                assert!(older, "{}", open.text);
            }
        }
    }

    /// Nobody waits for the app of somebody who is gone, or may not any more.
    #[test]
    fn only_somebody_who_still_may_is_said_to_do_it_again() {
        for since in ["here", "no roles", "gone"] {
            let (mut r, eve, webhook) = with_an_admin();
            let by = r.owner_key();
            let lost = Change::DeleteWebhook(pb::DeleteWebhook { webhook });
            loses(&mut r, &eve, &[lost]);
            let member = eve.public().to_vec();
            match since {
                "here" => {}
                "gone" => {
                    let kick = pb::Kick {
                        member,
                        ..Default::default()
                    };
                    r.write(&by, Change::Kick(kick), None);
                }
                _ => {
                    let roles = pb::SetMemberRoles {
                        member,
                        roles: vec![],
                    };
                    r.write(&by, Change::SetMemberRoles(roles), None);
                }
            }
            Hub::default().read(&mut r);
            let open = r.e.left_open();
            let theirs = open[0].text.contains("Their own app does it again");
            assert_eq!(theirs, since == "here", "{since} {}", open[0].text);
        }
    }

    /// The time to ask for more came while nothing could be asked.
    #[test]
    fn a_wait_for_more_posts_that_is_over_wakes_the_app_once() {
        for how in 0..4 {
            let (mut r, ..) = with_an_admin();
            r.e.set_signed_in(true);
            r.e.set_member(true);
            r.e.set_posts_until(r.e.now_ms() + (crate::POSTS_AT_ONCE + 2) * crate::POST_MS);
            r.e.ask_posts();
            let at = r.e.posts_at().unwrap();
            match how {
                0 => r.e.set_asking_posts(true),
                1 => r.e.set_signed_in(false),
                2 => r.e.set_relays(false),
                _ => {}
            }
            r.e.tick(at);
            assert_eq!(r.e.posts_at(), None, "{how}");
            let mut asked = r.requests().into_iter();
            let posts = |(_, q): (_, Request)| matches!(q, Request::GetWebhookPosts(_));
            assert_eq!(asked.any(posts), how == 3);
        }
    }

    /// Whatever became of what was waited for.
    #[test]
    fn a_wait_that_is_over_wakes_the_app_once() {
        for how in 0..4 {
            let mut r = with_copies();
            let (channel, now) = (r.channel, r.e.now());
            sent(&mut r, 100, "said", now - 60);
            fails_over(&mut r, B);
            r.e.set_signed_in(true);
            r.e.set_fetching_entries(false);
            let at = r.e.now_ms() + 1_000;
            r.e.divergence.unsettled.wait_until = Some(at);
            match how {
                0 => r.e.set_fetching_entries(true),
                1 => r.e.set_reading(Some(("b.example".into(), 7))),
                2 => r.e.divergence.unsettled.left.clear(),
                _ => {
                    let reading = r.e.divergence.unsettled.unread(channel).unwrap();
                    (reading.begun, reading.asking) = (true, true);
                }
            }
            r.e.tick(at);
            assert_eq!(r.e.divergence.unsettled.wakeup(), None, "{how}");
        }
    }

    /// Two of this member's devices make the same again.
    #[test]
    fn what_another_device_made_again_first_is_no_error() {
        let joining = |policy: pb::JoinPolicy| {
            Change::SetCommunity(pb::SetCommunity {
                join_policy: Some(policy.into()),
                ..Default::default()
            })
        };
        for which in 0..3 {
            let mut r = with_copies();
            let by = r.owner_key();
            r.write(&by, channel("old"), None);
            let old = r.log().head_sequence;
            r.write(&by, joining(pb::JoinPolicy::Open), None);
            let lost = match which {
                0 => Change::DeleteChannel(pb::DeleteChannel { channel: old }),
                1 => joining(pb::JoinPolicy::InviteOnly),
                _ => Change::ReplicaSet(pb::ReplicaSet {
                    remove: vec![C.0.into()],
                    homes: pb::ReplicaHomes::Off.into(),
                    ..Default::default()
                }),
            };
            r.e.set_signed_in(true);
            r.e.set_member(true);
            r.e.changes_mut().push_back(lost.clone().into());
            // The other one's lands before this one's goes out.
            r.write(&by, lost, None);
            r.requests();
            r.e.submit_next();
            r.e.pump();
            let submits = |q: &Request| matches!(q, Request::SubmitEntry(_));
            assert!(!r.requests().iter().any(|(_, q)| submits(q)), "{which}");
        }
    }

    // -- Any order of it all ---------------------------------------------------

    /// What is true of a message, whatever servers and numbers say.
    struct Said {
        channel: Id,
        /// The words of a text or an edit, each another's.
        body: String,
        content: pb::Content,
        /// The message it edits, reacts to or answers in a thread.
        of: Option<[u8; 16]>,
        thread: bool,
        /// One of this person's two devices sent it, and a hub took it.
        mine: bool,
        /// Another moderator's deletion of it.
        by_eve: Option<[u8; 32]>,
        /// Which device's log held that, and knew the message.
        marked_by: Option<usize>,
        /// This person deleted it, too.
        ours: bool,
        /// A hub took it a second time.
        again: bool,
        /// Which device was there as it came again, a reply in a thread.
        came: Option<usize>,
        /// Somebody meant it to be gone.
        deleted: bool,
        /// This person deleted it on a device that didn't know it.
        unseen: bool,
        /// Nobody here has its key.
        closed: bool,
        /// How many a hub took before it, whatever the clocks said.
        nth: usize,
        /// The message it answers by quoting it.
        quotes: Option<[u8; 16]>,
    }

    /// One conversation, the server it is at, and one person's app on two
    /// devices.
    struct Run {
        r: Read,
        /// The other device's, what it heard, and which of them `r` is.
        other: Read,
        others: Vec<Event>,
        which: usize,
        /// How far each one's clock is off, in seconds, and the messages each
        /// has heard.
        off: [i64; 2],
        knows: [BTreeSet<[u8; 16]>; 2],
        channels: [Id; 2],
        chance: u64,
        hub: Hub,
        /// What any hub took so far.
        stored: BTreeSet<[u8; 16]>,
        /// Which message each number of this hub is.
        ids: BTreeMap<u64, [u8; 16]>,
        next: u64,
        at: (String, u64),
        all: BTreeMap<[u8; 16], Said>,
        /// All the app heard, and what since it last read all anew.
        events: Vec<Event>,
        story: Vec<String>,
        /// An admin who means harm.
        eve: SigningKey,
        /// What waits in a device's outbox, tried without an answer or never.
        waits: BTreeSet<[u8; 16]>,
        /// What this hub deleted, by which it knows a late try.
        marks: BTreeSet<[u8; 16]>,
        /// How much hubs took.
        taken: usize,
    }

    impl Run {
        fn new(seed: u64) -> Self {
            let (mut r, eve, _) = with_an_admin();
            let by = r.owner_key();
            r.write(&by, channel("second"), None);
            let channels = [r.channel, r.log().head_sequence];
            r.e.set_signed_in(true);
            r.e.set_member(true);
            // At the log's head: else nothing is opened as it comes.
            let head = moose_e2ee::encryption::Head::of(r.log());
            for channel in channels {
                let group = r.e.device().create_group(channel, 0, head).unwrap();
                *r.e.slots_mut().entry(channel).or_default().group_mut() = Some(group);
            }
            let at = (r.e.hub_name().to_owned(), r.e.hub_space());
            let second = Engine::restore(&r.e.snapshot(), &at.0).unwrap();
            let mut other = r.beside(second);
            other.e.set_time(r.e.now_ms());
            other.e.set_signed_in(true);
            other.e.set_member(true);
            let mut hub = Hub::default();
            for r in [&mut r, &mut other] {
                hub.reads(r, &channels);
            }
            Self {
                r,
                other,
                others: Vec::new(),
                which: 0,
                off: [0; 2],
                knows: Default::default(),
                channels,
                chance: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
                hub,
                stored: BTreeSet::new(),
                ids: BTreeMap::new(),
                next: 1,
                at,
                all: BTreeMap::new(),
                events: Vec::new(),
                story: Vec::new(),
                eve,
                waits: BTreeSet::new(),
                marks: BTreeSet::new(),
                taken: 0,
            }
        }

        fn any(&mut self, below: u64) -> u64 {
            self.chance ^= self.chance << 13;
            self.chance ^= self.chance >> 7;
            self.chance ^= self.chance << 17;
            (self.chance >> 11) % below
        }

        fn later(&mut self, seconds: u64) {
            let next = (self.r.e.now() + seconds) * 1_000;
            self.r.e.set_time(next);
        }

        fn heard(&mut self) {
            let events = self.r.e.take().1;
            self.events.extend(events);
        }

        /// The person goes on with the other device, which hears of what the
        /// log took meanwhile.
        fn takes_the_other(&mut self) {
            self.heard();
            std::mem::swap(&mut self.r, &mut self.other);
            std::mem::swap(&mut self.events, &mut self.others);
            self.which ^= 1;
            self.story.push(format!("device {}", self.which));
            self.r.e.set_time(self.other.e.now_ms());
            if self.any(3) == 0 {
                let off = [0, 40, 600, 40_000_000, -40, -600, -100_000];
                self.off[self.which] = off[self.any(7) as usize];
                self.story.push(format!("off by {}", self.off[self.which]));
            }
            let known = self.r.e.log().len();
            for entry in &self.other.e.log()[known..] {
                self.r.e.take_entry(entry);
            }
            assert!(self.r.log().head_hash == self.other.log().head_hash);
            self.heard();
        }

        /// The other device is at this server, and hears of `id`.
        fn hears_too(&mut self, id: u64) {
            let e = &self.other.e;
            let there = e.log().len() == self.r.e.log().len()
                && e.moved_away().is_none()
                && e.divergence.stay.unwrap_or(0) == e.log_stay().since;
            if there && self.any(3) != 0 {
                self.other.e.set_time(self.r.e.now_ms());
                self.hub.live(&mut self.other, id);
                self.others.extend(self.other.e.take().1);
                let of = self.ids[&id];
                let said = &self.all[&of];
                let opened = self.other.e.channels()[&said.channel].seen().contains(&id);
                if opened && !said.closed {
                    self.knows[self.which ^ 1].insert(of);
                }
            }
        }

        /// The hub stores a message as `content`, in the thread of `root`.
        fn stores(&mut self, send_id: [u8; 16], content: pb::Content, root: u64) -> u64 {
            let (id, now) = (self.next, self.r.e.now());
            self.next += 1 + self.any(3);
            self.all.get_mut(&send_id).unwrap().again = !self.stored.insert(send_id);
            let first = self.r.channel;
            self.r.channel = self.all[&send_id].channel;
            self.hub.takes_as(&mut self.r, id, content, now, send_id);
            self.r.channel = first;
            let row = self.hub.rows.get_mut(&id).unwrap();
            row.thread = root;
            if self.all[&send_id].closed {
                row.envelope = vec![1; 40];
            }
            self.ids.insert(id, send_id);
            id
        }

        /// A text at this hub that stands there, opens, and is in no thread.
        fn a_text(&mut self, channel: Id, mine: bool) -> Option<(u64, [u8; 16])> {
            let there = self.ids.iter().filter(|(_, of)| {
                let said = &self.all[*of];
                said.channel == channel
                    && (said.mine || !mine)
                    && !(said.closed || said.deleted || said.of.is_some())
            });
            let there: Vec<_> = there.map(|(id, of)| (*id, *of)).collect();
            let nth = self.any(there.len().max(1) as u64) as usize;
            there.get(nth).copied()
        }

        /// The same of a reply in a thread, and the thread.
        fn a_reply(&mut self, channel: Id, mine: bool) -> Option<(u64, [u8; 16], ThreadRef)> {
            let there = self.ids.iter().filter_map(|(id, of)| {
                let said = &self.all[of];
                let root = self.hub.rows[id].thread;
                let first = self.ids.get(&root)?;
                let opens = !(said.closed || said.deleted || self.all[first].closed);
                let is_one = said.thread && said.of == Some(*first) && (said.mine || !mine);
                (said.channel == channel && is_one && opens).then_some((*id, *of, root))
            });
            let there: Vec<_> = there.collect();
            let nth = self.any(there.len().max(1) as u64) as usize;
            let (id, of, root) = there.get(nth).copied()?;
            Some((id, of, self.thread_of(channel, root)))
        }

        fn thread_of(&mut self, channel: Id, id: u64) -> ThreadRef {
            let row = self.hub.rows[&id].clone();
            let group = self
                .r
                .e
                .slots_mut()
                .get_mut(&channel)
                .unwrap()
                .group_mut()
                .as_mut();
            let opened = group.unwrap().open_history(&row.envelope, row.epoch);
            let hash = opened.unwrap().id;
            ThreadRef { id, hash }
        }

        fn nth(&mut self) -> usize {
            self.taken += 1;
            self.taken
        }

        /// Somebody else says that a message was deleted by its sender, which
        /// anybody can, or that hundreds were.
        fn makes_up_a_deletion(&mut self) {
            let texts: Vec<_> = self.ids.iter().map(|(id, of)| (*id, *of)).collect();
            let nth = self.any(texts.len().max(1) as u64) as usize;
            let Some(&(id, of)) = texts.get(nth) else {
                return;
            };
            self.story.push(format!("a deletion of {id} made up"));
            let named = message_ref(&self.r.e.identity(), &of);
            let (channel, by) = (self.all[&of].channel, self.eve.public());
            let many = if self.any(4) == 0 { 250 } else { 0 };
            for n in 0..=many {
                let of = if n == 0 { named } else { random_bytes() };
                (self.r.e).heard_deletion(channel, self.next, (id, of), &by);
                self.next += 1;
            }
        }

        /// Somebody writes at the hub that counts. `here`: this device is
        /// there, too.
        fn writes(&mut self, here: bool) {
            self.later(1);
            let mine = here && self.any(2) == 0;
            let channel = self.channels[usize::from(self.any(4) == 0)];
            let body = format!("text {}", self.all.len());
            let mut queued = Queued::text(&body);
            let (kind, me) = (self.any(8), self.r.e.identity());
            let mut thread = None;
            let of = match kind {
                0 | 1 if mine && self.any(3) == 0 => {
                    let reply = self.a_reply(channel, kind == 0);
                    thread = reply.map(|(.., root)| root);
                    reply.map(|(id, of, _)| (id, of))
                }
                0 | 1 if mine => self.a_text(channel, kind == 0),
                2 => self.a_text(channel, false),
                _ => None,
            };
            let quotes = (kind == 3).then(|| self.a_text(channel, false)).flatten();
            if let Some((id, of)) = quotes
                && let Some(pb::content::Kind::Text(t)) = &mut queued.content.kind
            {
                t.reply_to = id.to_be_bytes().to_vec();
                t.reply_ref = message_ref(&me, &of).to_vec();
            }
            if let Some((id, of)) = of {
                let named = message_ref(&me, &of);
                match kind {
                    0 => queued = Queued::placed(edit(id, named, &body), thread),
                    1 => {
                        let mut content = reaction(id, named);
                        if let Some(pb::content::Kind::Reaction(r)) = &mut content.kind {
                            r.remove = self.any(2) == 0;
                        }
                        queued = Queued::placed(content, thread);
                    }
                    _ => queued.thread = Some(self.thread_of(channel, id)),
                }
            }
            queued.send_id = random_bytes();
            queued.queued_at = self.r.e.now();
            if mine {
                queued.queued_at = self.r.e.now().saturating_add_signed(self.off[self.which]);
            }
            // Taken without an answer, never taken, or not sent yet, as behind
            // one of those.
            let behind = mine && !self.r.e.outbox().queue(channel).is_empty();
            let waits = match self.any(8) {
                _ if behind => 2,
                waits if mine => waits,
                _ => 7,
            };
            let said = Said {
                channel,
                body,
                content: queued.content.clone(),
                of: of.map(|(_, of)| of),
                thread: kind == 2 && of.is_some(),
                mine,
                by_eve: None,
                marked_by: None,
                ours: false,
                again: false,
                deleted: false,
                unseen: false,
                closed: self.any(8) == 0 && waits > 2,
                nth: self.nth(),
                came: None,
                quotes: quotes.map(|(_, of)| of),
            };
            self.all.insert(queued.send_id, said);
            let root = queued.thread.map_or(0, |root| root.id);
            if waits < 3 {
                (queued.tried, queued.tried_at) = match waits {
                    2 => (false, 0),
                    _ => (true, self.r.log().head_sequence),
                };
                self.waits.insert(queued.send_id);
                self.knows[self.which].insert(queued.send_id);
                let of = of.map(|(id, _)| id);
                let mut line = format!("written in {channel}, kind {kind} of {of:?}, waits");
                if waits == 0 {
                    let id = self.stores(queued.send_id, queued.content.clone(), root);
                    line = format!("{id} {line} for an answer");
                    self.hears_too(id);
                }
                self.story.push(line);
                self.r
                    .e
                    .outbox_mut()
                    .queue_mut(channel)
                    .push_back(Outgoing::Text(queued));
                return;
            }
            let id = self.stores(queued.send_id, queued.content.clone(), root);
            let closed = self.all[&queued.send_id].closed;
            self.story.push(format!(
                "{id} written in {channel}, mine {mine}, kind {kind} of {of:?}, closed {closed}",
                of = of.map(|(id, _)| id)
            ));
            if mine {
                self.notes(id, channel, queued);
                self.hub.live(&mut self.r, id);
            } else if here && self.any(4) != 0 {
                self.hub.live(&mut self.r, id);
            }
            if here {
                self.hears_too(id);
            }
            self.heard();
        }

        fn notes(&mut self, id: u64, channel: Id, mut queued: Queued) {
            self.knows[self.which].insert(queued.send_id);
            let now = self.r.e.now();
            // As `Engine::note_sent_at` does.
            (queued.edit, queued.edited_in) = (None, 0);
            note(&mut self.r, id, queued, now);
            self.r.e.sent_mut().back_mut().unwrap().channel = channel;
        }

        /// `of` is meant to be gone, and with it what is of it.
        fn is_gone(&mut self, of: [u8; 16]) {
            self.all.get_mut(&of).unwrap().deleted = true;
            let of_it = self.all.iter().filter(|(_, s)| s.of == Some(of));
            for of in of_it.map(|(id, _)| *id).collect::<Vec<_>>() {
                self.is_gone(of);
            }
        }

        /// The hub drops message `id`, and its thread with it.
        fn drops(&mut self, id: u64) {
            let with_it = self.ids.iter().filter(|(at, _)| {
                let row = &self.hub.rows[*at];
                **at == id || row.thread == id
            });
            self.marks.extend(with_it.map(|(_, of)| *of));
            self.hub.rows.remove(&id);
            self.hub.rows.retain(|_, row| row.thread != id);
            self.ids.retain(|id, _| self.hub.rows.contains_key(id));
        }

        /// The person deletes a message as a moderator; the server has it
        /// before it fails or not.
        fn deletes(&mut self) {
            self.later(1);
            let texts = self.ids.iter().filter(|(_, of)| {
                let said = &self.all[*of];
                said.of.is_none() || said.thread
            });
            let texts: Vec<_> = texts.map(|(id, of)| (*id, *of)).collect();
            let nth = self.any(texts.len().max(1) as u64) as usize;
            let Some(&(id, of)) = texts.get(nth) else {
                return;
            };
            let channel = self.all[&of].channel;
            if self.any(3) == 0 {
                self.makes_up_a_deletion();
            }
            if self.any(3) == 0 {
                let entry = self.r.signed(&self.eve, deletes(id, channel), None);
                if self.r.log().clone().apply(&entry).is_ok() {
                    self.story.push(format!("{id} deleted by the admin"));
                    self.is_gone(of);
                    let knows = self.r.e.reference_at(channel, id, &self.r.e.here());
                    let which = knows.map(|_| self.which);
                    let said = self.all.get_mut(&of).unwrap();
                    (said.by_eve, said.marked_by) = (Some(entry_hash(&entry)), which);
                    self.r.e.take_entry(&entry);
                    self.drops(id);
                    self.heard();
                    return;
                }
            }
            let waits = self.r.e.outbox().queue(channel).iter();
            let waits = waits
                .filter(|o| matches!(o, Outgoing::Text(t) if t.send_id == of))
                .count();
            if self.all[&of].mine && waits == 0 && self.any(3) == 0 {
                return self.takes_back(id, of);
            }
            let seen = self.r.e.reference_at(channel, id, &self.r.e.here());
            let said = self.all.get_mut(&of).unwrap();
            (said.ours, said.unseen) = (true, seen.is_none());
            let (reaches, knows) = (self.any(2) == 0, self.any(2) == 0);
            self.story.push(format!("{id} deleted, reaches {reaches}"));
            self.is_gone(of);
            if reaches {
                let by = self.r.owner_key();
                self.r.write(&by, deletes(id, channel), None);
                self.all.get_mut(&of).unwrap().by_eve = None;
                self.drops(id);
            } else {
                self.r.e.set_signed_in(false);
                let me = self.r.e.identity();
                let of = knows.then(|| message_ref(&me, &of));
                let now = self.r.e.now_ms();
                self.r.e.delete_as_moderator(channel, id, of, now);
            }
            self.heard();
        }

        /// The person deletes their own message, and the server hears it.
        fn takes_back(&mut self, id: u64, of: [u8; 16]) {
            self.story.push(format!("{id} taken back"));
            self.all.get_mut(&of).unwrap().ours = true;
            self.is_gone(of);
            let channel = self.all[&of].channel;
            let row = self.deletion_of(channel, id, of);
            self.deletion_taken(channel, row, id, of);
            self.drops(id);
            self.heard();
        }

        /// This device hears that its deletion of `of` was stored as `row`.
        fn deletion_taken(&mut self, channel: Id, row: u64, id: u64, of: [u8; 16]) {
            let me = self.r.e.identity();
            let named = message_ref(&me, &of);
            self.r.e.heard_deletion(channel, row, (id, named), &me);
            self.r.e.forget_sent(channel, &named);
            self.hub.live(&mut self.r, row);
            self.hears_too(row);
        }

        /// The hub stores the deletion of `id` by its sender.
        fn deletion_of(&mut self, channel: Id, id: u64, of: [u8; 16]) -> u64 {
            let named = message_ref(&self.r.e.identity(), &of);
            let content = edit(id, named, rich::DELETED);
            let send_id = random_bytes();
            let said = Said {
                channel,
                body: rich::DELETED.into(),
                content: content.clone(),
                of: Some(of),
                thread: false,
                mine: false,
                by_eve: None,
                marked_by: None,
                ours: false,
                again: false,
                came: None,
                deleted: true,
                unseen: false,
                closed: false,
                nth: self.nth(),
                quotes: None,
            };
            self.all.insert(send_id, said);
            let row = self.stores(send_id, content, 0);
            self.hub.rows.get_mut(&row).unwrap().deletion = true;
            row
        }

        /// The admin deleted it, and the log lost that.
        fn hers_was_lost(&self, said: &Said) -> bool {
            let root = said.of.filter(|_| said.thread);
            if root.is_some_and(|of| self.hers_was_lost(&self.all[&of])) {
                return true;
            }
            let held = |hash| self.r.e.log().iter().any(|e| entry_hash(e) == hash);
            said.by_eve.is_some_and(|hash| !held(hash))
        }

        /// The app of whoever wrote what the admin deleted heard nothing of
        /// that, and sends it again.
        fn comes_again(&mut self) {
            let there: BTreeSet<[u8; 16]> = self.ids.values().copied().collect();
            let gone = self.all.iter().filter(|(send_id, said)| {
                let first = said.of.is_none() && said.quotes.is_none();
                let root = said.of.is_some_and(|of| there.contains(&of));
                let first = first || said.thread && root && self.is_here();
                let waits = self.waits.contains(*send_id);
                // Her app goes by a deletion that the log still has.
                let held = |hash| self.r.e.log().iter().any(|e| entry_hash(e) == hash);
                self.hers_was_lost(said)
                    && !said.by_eve.is_some_and(held)
                    && first
                    && !(said.closed || waits || there.contains(*send_id))
            });
            let gone = gone.map(|(of, s)| (*of, s.content.clone(), s.of));
            let gone: Vec<_> = gone.collect();
            for (send_id, content, root) in gone {
                let root = root.and_then(|of| self.ids.iter().find(|(_, at)| **at == of));
                let root = root.map_or(0, |(id, _)| *id);
                let id = self.stores(send_id, content, root);
                if root != 0 {
                    // Nobody looks into the thread: it is heard as it comes.
                    self.all.get_mut(&send_id).unwrap().came = Some(self.which);
                    self.hub.live(&mut self.r, id);
                }
                self.story.push(format!("a deleted one came again as {id}"));
                if self.is_here() && self.any(2) == 0 {
                    self.hub.live(&mut self.r, id);
                }
            }
            self.heard();
        }

        /// The conversation is at `to` now, by a copy that lacks the newest
        /// messages and some between.
        fn is_a_copy(&mut self, to: (&str, u64)) {
            self.at = (to.0.to_owned(), to.1);
            let before = self.next;
            let lacks = self.any(6) as usize;
            let mut lost: Vec<u64> = self.ids.keys().rev().take(lacks).copied().collect();
            let copied = self.ids.keys().rev().nth(lacks).copied().unwrap_or(0);
            for id in self.ids.keys().copied().collect::<Vec<_>>() {
                if id < copied && self.any(8) == 0 {
                    lost.push(id);
                }
            }
            for id in &lost {
                self.hub.rows.remove(id);
                self.ids.remove(id);
            }
            // An older server goes on right after what it has.
            let old = self.any(2) == 0;
            self.next = if old { copied + 1 } else { before + 1_000 };
            self.story
                .push(format!("fails over to {to:?}, lost {lost:?}, old {old}"));
        }

        /// What it says of itself may be wrong either way, or missing.
        fn says_anything(&mut self) {
            let failovers = self.r.e.failovers().len();
            self.hub.says = match self.any(4) {
                0 => vec![],
                n => (0..failovers)
                    .map(|_| (self.next + 40 * (n - 1)).saturating_sub(self.any(80)))
                    .collect(),
            };
            self.hub.gap = 1 + self.any(100);
            self.heard();
        }

        /// The hub fails, with a copy at `to`; or it moves there.
        fn goes_to(&mut self, to: (&str, u64), fails: bool) {
            self.later(if fails { 2_000 } else { 5 });
            let (by, now) = (self.r.owner_key(), self.r.e.now());
            let moved = if fails {
                failover_to(to, &by, self.r.log(), &self.at.0, now)
            } else {
                let moved = pb::HubMove {
                    space: to.1,
                    to_domain: to.0.into(),
                    reason: pb::MoveReason::Manual as i32,
                    base_sequence: self.r.log().head_sequence,
                    reachability: vec![],
                };
                self.r.signed(&by, Change::HubMove(moved), None)
            };
            if self.r.log().clone().apply(&moved).is_err() {
                return;
            }
            self.r.e.take_entry(&moved);
            // No server tells the next of those.
            self.marks.clear();
            if fails {
                self.is_a_copy(to);
            } else {
                self.at = (to.0.to_owned(), to.1);
                self.story.push(format!("moves to {to:?}"));
            }
            self.says_anything();
        }

        /// The hub fails, and two copies take over: this device's app goes on
        /// at `loses` until it hears that `wins` counts.
        fn splits(&mut self, loses: (&str, u64), wins: (&str, u64)) {
            self.later(2_000);
            let (by, now) = (self.r.owner_key(), self.r.e.now());
            let (base, hub) = (self.r.log().clone(), self.at.0.clone());
            let ours = failover_to(loses, &by, &base, &hub, now);
            let theirs = (0..200)
                .map(|later| failover_to(wins, &by, &base, &hub, now + later))
                .find(|theirs| entry_hash(theirs) < entry_hash(&ours));
            let Some(theirs) = theirs else { return };
            if base.clone().apply(&ours).is_err() || base.clone().apply(&theirs).is_err() {
                return;
            }
            let there = (self.hub.rows.clone(), self.ids.clone(), self.next);
            self.r.e.take_entry(&ours);
            self.is_a_copy(loses);
            self.says_anything();
            match self.any(3) {
                0 => {}
                1 => self.follows(),
                _ => self.reads(),
            }
            let here = self.is_here();
            for _ in 0..self.any(6) {
                self.writes(here);
            }
            if here && self.any(2) == 0 {
                self.deletes();
            }
            (self.hub.rows, self.ids, self.next) = there;
            self.marks.clear();
            self.later(300);
            self.story.push("the other side counts".into());
            self.is_a_copy(wins);
            let side = pb::Superseded {
                entries: vec![theirs],
                ..Default::default()
            };
            assert!(self.r.e.give_way(side));
            self.says_anything();
        }

        fn is_here(&self) -> bool {
            let e = &self.r.e;
            e.moved_away().is_none() && e.divergence.stay.unwrap_or(0) == e.log_stay().since
        }

        /// The admin says that what they make up now was lost to the latest
        /// failover, dated as they like, whether or not they are one still.
        fn lies(&mut self) {
            let Some(base) = self.r.log().failover_base.as_deref() else {
                return;
            };
            let mut base = base.clone();
            if self.any(2) == 0 {
                let roles = pb::SetMemberRoles {
                    member: self.eve.public().to_vec(),
                    roles: vec![],
                };
                let by = self.r.owner_key();
                let taken = self.r.signed(&by, Change::SetMemberRoles(roles), None);
                if self.r.log().clone().apply(&taken).is_ok() {
                    self.r.e.take_entry(&taken);
                }
            }
            let years = self.any(3) * 365 * 86_400;
            let ids: Vec<u64> = self.ids.keys().copied().collect();
            let id = ids.get(self.any(ids.len().max(1) as u64) as usize);
            let changes = [
                Change::DeleteChannel(pb::DeleteChannel {
                    channel: self.channels[1],
                }),
                deletes(id.copied().unwrap_or(1), self.channels[0]),
                Change::ReplicaSet(pb::ReplicaSet {
                    remove: vec![C.0.into()],
                    homes: pb::ReplicaHomes::Off.into(),
                    ..Default::default()
                }),
            ];
            let mut entries = Vec::new();
            for change in changes {
                let entry = sign_entry(
                    &self.eve,
                    base.head_sequence + 1,
                    Some(base.head_hash),
                    self.r.e.now() + years,
                    change,
                );
                if base.apply(&entry).is_ok() {
                    entries.push(entry);
                }
            }
            let carries = self.any(2) == 0;
            let made = entries.len();
            self.story
                .push(format!("{made} lies, {years} ahead, carried {carries}"));
            if !carries {
                return offers(&mut self.r, entries);
            }
            let carried = Change::LostBranch(pb::LostBranch { entries });
            let carried = self.r.signed(&self.eve, carried, None);
            if self.r.log().clone().apply(&carried).is_ok() {
                self.r.e.take_entry(&carried);
            }
        }

        /// This device's app comes to where the conversation is.
        fn follows(&mut self) {
            self.story.push("the app follows".into());
            if self.r.e.moved_away().is_some() {
                let (hub, space) = self.at.clone();
                self.r.e.move_to(&hub, space).unwrap();
            }
            if self.any(3) == 0 {
                self.heard();
                restarts(&mut self.r);
            }
            self.later(1);
            self.heard();
        }

        fn reads(&mut self) {
            self.follows();
            self.story.push("reads".into());
            for _ in 0..2 {
                let events = self.hub.reads(&mut self.r, &self.channels);
                self.events.extend(events);
                self.later(61);
            }
            for channel in self.channels {
                self.r.e.copied_through_kept(channel);
            }
        }

        /// The number `id` that this device names is of `of` here.
        fn is_meant(&self, id: u64, of: [u8; 16]) {
            let there = self.ids.get(&id);
            let there = there.is_none_or(|there| *there == of);
            assert!(there, "{id} is another's");
        }

        /// The hub takes what waits. None of it may be meant for another
        /// message.
        fn takes_what_waits(&mut self) {
            let line = format!(
                "waits: {:?} {:?}",
                self.channels.map(|channel| {
                    self.r.channel = channel;
                    self.r.e.channels_mut().entry(channel).or_default();
                    waiting(&self.r)
                }),
                asked_deletions(&self.r)
            );
            self.r.channel = self.channels[0];
            self.story.push(line);
            let by = self.r.owner_key();
            for change in asked(&self.r) {
                if let Some((_, id)) = deleted_by(&change) {
                    if let Some(of) = self.ids.get(&id).copied() {
                        assert!(self.all[&of].deleted, "{id} is another's");
                        assert!(
                            self.all[&of].ours || self.all[&of].by_eve.is_none(),
                            "{id} was hers to delete"
                        );
                        self.all.get_mut(&of).unwrap().by_eve = None;
                        self.drops(id);
                    }
                } else if !matches!(change, Change::LostBranch(_)) {
                    // Nothing of the kind was this member's.
                    let taken = matches!(change, Change::DeleteChannel(_) | Change::ReplicaSet(_));
                    assert!(!taken, "made again: {change:?}");
                    continue;
                }
                let entry = self.r.signed(&by, change.clone(), None);
                if self.r.log().clone().apply(&entry).is_err() {
                    // Carried since.
                    continue;
                }
                self.r.write(&by, change, None);
            }
            self.r.e.clear_changes_and_submitted();
            for channel in self.channels {
                if self.r.e.divergence.unsettled.holds(channel) {
                    continue;
                }
                let texts = std::mem::take(self.r.e.outbox_mut().queue_mut(channel)).into_iter();
                let texts: Vec<Queued> = texts
                    .filter_map(|o| match o {
                        Outgoing::Text(t) => Some(t),
                        _ => None,
                    })
                    .collect();
                // A change goes once.
                let changes =
                    |t: &Queued| names(&t.content).is_some() && !self.waits.contains(&t.send_id);
                assert!(!texts.iter().any(changes), "a change goes again");
                for t in texts {
                    self.takes_text(channel, t);
                }
            }
            self.heard();
        }

        fn takes_text(&mut self, channel: Id, t: Queued) {
            if t.deletes.is_empty() {
                self.waits.remove(&t.send_id);
                if self.r.e.deleted_unanswered(channel, &t) {
                    self.r.e.give_up_text(channel, &t, MAY_BE_DELETED);
                    return;
                }
                if self.marks.contains(&t.send_id) {
                    return;
                }
                let said = &self.all[&t.send_id];
                let (of, quotes) = (said.of, said.quotes);
                if matches!(&t.content.kind, Some(pb::content::Kind::Text(_)))
                    && let Some(to) = rich::shown(&t.content).and_then(|shown| shown.reply_to)
                {
                    self.is_meant(to, quotes.expect("it was a reply"));
                }
                let target = match &t.content.kind {
                    Some(pb::content::Kind::Edit(e)) => Some(e.target),
                    Some(pb::content::Kind::Reaction(r)) => Some(r.target),
                    _ => t.thread.map(|root| root.id),
                };
                if let Some((target, of)) = target.zip(of) {
                    self.is_meant(target, of);
                }
                let known = self.ids.iter().find(|(_, of)| **of == t.send_id);
                let known = known.map(|(id, _)| *id);
                let root = t.thread.map_or(0, |root| root.id);
                let id = known.unwrap_or_else(|| self.stores(t.send_id, t.content.clone(), root));
                if known.is_none() {
                    let nth = self.nth();
                    let said = self.all.get_mut(&t.send_id).unwrap();
                    (said.content, said.nth) = (t.content.clone(), nth);
                }
                self.notes(id, channel, t.clone());
                if known.is_some() {
                    self.r.e.was_there(channel, id, &t);
                    let events = self.hub.answers(&mut self.r);
                    self.events.extend(events);
                }
                self.hub.live(&mut self.r, id);
                self.hears_too(id);
                return;
            }
            let me = self.r.e.identity();
            for (id, of) in t.deletes {
                let named = self.ids.get(&id).copied();
                if let Some(named) = named.filter(|n| message_ref(&me, n) == of) {
                    assert!(self.all[&named].deleted, "{id} is another's");
                    let row = self.deletion_of(channel, id, named);
                    self.deletion_taken(channel, row, id, named);
                    self.drops(id);
                }
            }
        }

        /// What this person made of a message last, on whichever device, is
        /// what everybody sees of it, or they were told.
        fn newest_stand(&self, given_back: &[String], failed: impl Fn(Id) -> bool) {
            for (id, of) in &self.ids {
                let text = &self.all[of];
                let root = self.ids.get(&self.hub.rows[id].thread);
                let reply = text.thread && root.is_some() && root == text.of.as_ref();
                if text.of.is_some() && !reply || text.closed || text.deleted {
                    continue;
                }
                for edits in [true, false] {
                    let changes = |s: &Said| {
                        let kind = names(&s.content).map(|(_, emoji)| emoji.is_empty());
                        s.mine && s.of == Some(*of) && !s.thread && kind == Some(edits)
                    };
                    let all: Vec<&Said> = self.all.values().filter(|s| changes(s)).collect();
                    let Some(newest) = all.iter().max_by_key(|s| s.nth) else {
                        continue;
                    };
                    if all.iter().any(|s| s.closed) {
                        continue;
                    }
                    // One that names its old number is of nothing here.
                    let names_it = |s: &Said| match &s.content.kind {
                        Some(pb::content::Kind::Edit(e)) => e.target == *id,
                        Some(pb::content::Kind::Reaction(r)) => r.target == *id,
                        _ => false,
                    };
                    let mut there = self.ids.values().rev().map(|of| &self.all[of]);
                    let last = there.find(|s| changes(s) && names_it(s));
                    let stands = match last {
                        Some(last) => says_the_same(&last.content, &newest.content),
                        None => edits && crate::said(&text.content) == newest.body,
                    };
                    let told = match edits {
                        true => given_back.contains(&newest.body),
                        false => failed(text.channel),
                    };
                    assert!(stands || told, "{id}: {:?} isn't the last", newest.body);
                }
            }
        }

        fn check(&self) {
            let there: BTreeSet<[u8; 16]> = self.ids.values().copied().collect();
            let both = || self.events.iter().chain(&self.others);
            let given_back = given_back(&both().cloned().collect::<Vec<_>>());
            let anew = self.events.iter().rposition(|e| *e == Event::ReadAnew);
            let since = &self.events[anew.unwrap_or(0)..];
            let shown = shown(since);
            // An edit of a text that goes again goes with it.
            let words: BTreeSet<&str> = {
                let there = there.iter().map(|of| crate::said(&self.all[of].content));
                there.collect()
            };
            let failed = |of: Id| {
                let channel = self.r.log().channels.get(&of);
                let said = channel.map(|c| format!("In {}: {REACTIONS_LOST}", c.name));
                both().any(|e| match e {
                    Event::ChangeLost { message } => {
                        Some(message) == said.as_ref() || message == REACTIONS_LOST
                    }
                    _ => false,
                })
            };
            for (send_id, said) in &self.all {
                let is_there = there.contains(send_id);
                let changes = said.of.is_some() && !said.thread;
                let emoji = |said: &Said| names(&said.content).map(|(_, emoji)| emoji);
                let mut mine = self.all.iter().filter(|(_, s)| s.mine && s.of == said.of);
                // Nobody can tell what was made of one that is gone, nor what
                // it said before the newest edit.
                let reaction = emoji(said).is_some_and(|emoji| !emoji.is_empty());
                let twice =
                    |(_, s): (&[u8; 16], &Said)| emoji(s) == emoji(said) && s.nth > said.nth;
                let moot =
                    changes && (said.of.is_some_and(|of| !there.contains(&of)) || mine.any(twice));
                if said.mine && !said.deleted && !moot {
                    let kept = is_there
                        || given_back.contains(&said.body)
                        // With the words it was edited to.
                        || self.all.values().any(|edit| {
                            edit.of == Some(*send_id) && given_back.contains(&edit.body)
                        })
                        || changes && words.contains(said.body.as_str())
                        // `newest_stand` looks whether that is the last.
                        || self.all.iter().any(|(id, s)| {
                            there.contains(id)
                                && (s.mine && s.of == said.of && !s.thread)
                                && says_the_same(&s.content, &said.content)
                        })
                        || reaction && failed(said.channel);
                    assert!(kept, "{:?} is lost, and nobody was told", said.body);
                }
                if is_there && !said.deleted && !said.closed && !changes && !said.thread {
                    let body = crate::said(&said.content);
                    assert!(shown.iter().any(|s| s == body), "{body:?} isn't shown");
                }
                // Nobody comes to a thread whose first message is gone.
                let row = self.ids.iter().find(|(_, of)| *of == send_id);
                let root = row.map(|(id, _)| self.hub.rows[id].thread);
                let first = match (said.of, root) {
                    (Some(of), Some(root)) if said.thread => self.ids.get(&root) == Some(&of),
                    (of, _) => of.is_none_or(|of| there.contains(&of)),
                };
                // Sent again by the other device, it can't be told from a new one.
                let unknown = said.unseen || said.again && (said.closed || said.thread);
                let hers = self.hers_was_lost(said) && !said.ours;
                if is_there && said.deleted && !changes && first && !hers && !unknown {
                    let me = self.r.e.identity();
                    let named = Some(message_ref(&me, send_id));
                    let marks = [&self.r, &self.other].map(|r| r.e.still_there());
                    let is_it = |s: &StillThere| match s.reference {
                        None => s.message == row.map(|(id, _)| *id),
                        of => of == named,
                    };
                    let marked = marks.iter().flatten().any(is_it);
                    let told = marked || !told(&both().cloned().collect::<Vec<_>>()).is_empty();
                    assert!(told, "{:?} is still there", said.body);
                }
                if is_there
                    && (!said.thread || said.came == Some(self.which) && first)
                    && hers
                    && said.marked_by == Some(self.which)
                    && !said.closed
                {
                    let me = self.r.e.identity();
                    let named = Some(message_ref(&me, send_id));
                    let marked = self.r.e.still_there();
                    let marked = marked.iter().any(|s| s.reference == named);
                    assert!(marked, "{:?} is there again unmarked", said.body);
                }
            }
            self.newest_stand(&given_back, failed);
            let seen = |of: &[u8; 16]| {
                let row = self.ids.iter().find(|(_, there)| *there == of);
                row.is_some_and(|(id, _)| {
                    let text = &self.all[of];
                    let root = self.ids.get(&self.hub.rows[id].thread);
                    !text.thread || root.is_some() && root == text.of.as_ref()
                })
            };
            // Where its text is lost too, or is a reply in a thread that is,
            // the device that sent that gives it back with these words, and
            // may not be the one that edited it.
            for (body, _) in edits_back(&both().cloned().collect::<Vec<_>>()) {
                let times = |all: &[String]| all.iter().filter(|b| *b == body).count();
                let edit = self.all.values().find(|s| s.body == body).unwrap();
                let apart = [&self.events, &self.others].map(|all| self::given_back(all));
                let most = match edit.of.as_ref().is_some_and(seen) {
                    true => times(&given_back),
                    false => apart.iter().map(|all| times(all)).max().unwrap(),
                };
                assert_eq!(most, 1, "{body:?} was told of twice");
            }
            for e in since {
                if let Event::MessageDeleted { id, .. } = e
                    && let Some(of) = self.ids.get(id)
                {
                    assert!(self.all[of].deleted, "{id} is hidden");
                }
            }
        }
    }

    fn runs() -> Vec<u64> {
        let Ok(asked) = std::env::var("MOOSE_FAILOVERS") else {
            // An edited reply in a lost thread, on two devices.
            return (0..300).chain([49_142, 209_097]).collect();
        };
        let seed = |s: &str| s.parse().unwrap();
        match asked.split_once("..") {
            Some((from, to)) => (seed(from)..seed(to)).collect(),
            None => vec![seed(&asked)],
        }
    }

    /// The run of `seed`: which way it went, and its story if it failed.
    fn goes(seed: u64) -> (u64, Option<String>) {
        use std::hash::{Hash, Hasher};
        let _drawn = moose_core::chance::Seeded::by(seed);
        let mut run = Run::new(seed);
        let went = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for _ in 0..1 + run.any(3) {
                if run.any(2) == 0 {
                    run.takes_the_other();
                }
                for _ in 0..1 + run.any(12) {
                    let here = run.is_here();
                    run.writes(here);
                    if run.any(4) == 0 {
                        run.takes_the_other();
                    }
                }
                let here = run.is_here();
                for _ in 0..run.any(3) {
                    if here {
                        run.deletes();
                    }
                }
                let to = if run.at.0 == B.0 { HOME } else { B };
                if run.any(3) == 0 {
                    run.goes_to(to, false);
                }
                let others: Vec<_> = { [B, HOME, C].into_iter() }
                    .filter(|to| to.0 != run.at.0)
                    .collect();
                if run.any(3) == 0 {
                    run.splits(others[0], others[1]);
                } else {
                    run.goes_to(others[0], true);
                }
                if run.any(3) == 0 {
                    run.lies();
                }
                if run.any(3) == 0 {
                    run.comes_again();
                }
                match run.any(3) {
                    // Away for it.
                    0 => {}
                    1 => run.follows(),
                    _ => {
                        run.reads();
                        if run.any(2) == 0 {
                            run.takes_what_waits();
                        }
                    }
                }
            }
            run.writes(false);
            for _ in 0..4 {
                run.reads();
                run.takes_what_waits();
                run.takes_the_other();
            }
            for _ in 0..2 {
                run.comes_again();
                run.reads();
                run.takes_what_waits();
                run.takes_the_other();
            }
            // Each device has seen what came again by now.
            for _ in 0..2 {
                run.reads();
                run.takes_what_waits();
                run.check();
                run.takes_the_other();
            }
        }));
        run.heard();
        let mut way = std::hash::DefaultHasher::new();
        // The encryption groups draw their keys by themselves, and with them
        // the hashes of what is sealed.
        let all = format!("{:?} {:?} {:?}", run.story, run.events, run.others);
        for (nth, part) in all.split("hash: [").enumerate() {
            let from = if nth == 0 { 0 } else { part.find(']').unwrap() };
            part[from..].hash(&mut way);
        }
        (way.finish(), went.err().map(|_| run.story.join("; ")))
    }

    /// Else a run that failed couldn't be looked into, nor a mending shown.
    #[test]
    fn each_run_goes_the_same_way_whenever_it_is_run() {
        let ways = || (0..40).map(|seed| goes(seed).0).collect::<Vec<_>>();
        let first = ways();
        assert_eq!(first, ways());
        assert_eq!(first.iter().collect::<BTreeSet<_>>().len(), first.len());
    }

    /// One to three failovers with moves between, to servers that may come
    /// back at the same address, lack messages anywhere, give numbers again
    /// and say wrong things of it all, some of them two at once of which one
    /// counts in the end; and an app that is there for some of it. In two
    /// channels, with edits, reactions, threads, and messages nobody here has
    /// the key of. `MOOSE_FAILOVERS=17` runs that one alone, `100..200` those.
    #[test]
    fn in_any_order_nothing_is_lost_in_silence_and_no_other_message_is_hit() {
        let (mut failed, mut ways) = (Vec::new(), 0);
        for seed in runs() {
            let (way, story) = goes(seed);
            ways = way ^ u64::rotate_left(ways, 1);
            failed.extend(story.map(|story| format!("{seed}: {story}")));
        }
        println!("went the way {ways:x}");
        assert!(
            failed.is_empty(),
            "{} failed:\n{}",
            failed.len(),
            failed.join("\n")
        );
    }

    /// The owner's app through a failover on whose losing side people were
    /// removed, banned, timed out, given and denied a role, and let in again.
    struct PeopleRun {
        r: Read,
        /// The admin, then four who have the regulars' role, then one who has
        /// no right to anything and makes sides up; each by the key they have
        /// where the log is.
        people: Vec<SigningKey>,
        /// All that each of them ever had.
        keys: Vec<Vec<PublicKey>>,
        rotated: u8,
        regular: Id,
        chance: u64,
        said: Vec<String>,
        story: Vec<String>,
    }

    /// Whom `signed` puts out, lets in, bans or unbans.
    fn decides_on(signed: &Signed) -> Option<Vec<u8>> {
        let entry = decode_entry(signed)?;
        match entry.change? {
            Change::Kick(k) => Some(k.member),
            Change::Ban(b) => Some(b.member),
            Change::Unban(u) => Some(u.member),
            Change::Join(_) => Some(entry.author),
            _ => None,
        }
    }

    impl PeopleRun {
        fn new(seed: u64) -> Self {
            let (mut r, eve, _) = with_an_admin();
            let by = r.owner_key();
            let role = pb::CreateRole {
                name: "regulars".into(),
                ..Default::default()
            };
            r.write(&by, Change::CreateRole(role), None);
            let regular = r.log().head_sequence;
            // Whoever is to give it stands above it.
            let above = pb::MoveRole {
                role: *r.log().members[&eve.public()].roles.first().unwrap(),
                position: 2,
            };
            r.write(&by, Change::MoveRole(above), None);
            let mut people = vec![eve];
            for n in 0..5 {
                let who = SigningKey::generate();
                let code = who.public().to_vec();
                let invite = pb::CreateInvite {
                    code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                    invitee: who.public().to_vec(),
                    ..Default::default()
                };
                r.write(&by, Change::CreateInvite(invite), None);
                let join = pb::Join {
                    invite_code: code,
                    identity_document: Some(Self::document(n + 1, &who)),
                    ..Default::default()
                };
                r.write(&who, Change::Join(join), None);
                if n < 4 {
                    r.write(&by, Self::roles(&who, &[regular]), None);
                }
                people.push(who);
            }
            let keys = people.iter().map(|who| vec![who.public()]).collect();
            Self {
                r,
                people,
                keys,
                rotated: 0,
                regular,
                chance: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1,
                said: Vec::new(),
                story: Vec::new(),
            }
        }

        fn any(&mut self, below: usize) -> usize {
            self.chance ^= self.chance << 13;
            self.chance ^= self.chance >> 7;
            self.chance ^= self.chance << 17;
            (self.chance >> 11) as usize % below
        }

        fn recovery(nth: usize) -> moose_core::identity::RecoveryKey {
            moose_core::identity::RecoveryKey::from_seed([nth as u8 + 1; 32])
        }

        fn document(nth: usize, who: &SigningKey) -> Signed {
            let content = moose_core::identity::DocumentContent {
                recovery: Self::recovery(nth).public(),
                address: moose_core::address::Address::parse("someone@home.example").unwrap(),
                display_name: format!("Person {nth}"),
                devices: vec![],
                revoked: vec![],
                version: 1,
            };
            moose_core::identity::sign_document(who, &content)
        }

        /// Somebody changes their key where the log is.
        fn changes_keys(&mut self, at: &str) {
            let nth = 1 + self.any(4);
            let old = self.people[nth].public();
            if !self.r.log().is_member(&old) {
                return;
            }
            self.rotated += 1;
            let new = SigningKey::from_seed(&[self.rotated; 32]);
            let (recovery, now) = (Self::recovery(nth), self.r.e.now());
            let statement = moose_core::identity::sign_rotation(&recovery, old, new.public(), now);
            let change = Change::RotateIdentity(pb::RotateIdentity {
                statement: Some(statement),
                new_document: Some(Self::document(nth, &new)),
            });
            assert!(self.tries(&new, change));
            self.keys[nth].push(new.public());
            self.people[nth] = new;
            self.story.push(format!("{at}: {nth} changes keys"));
        }

        fn copy(all: &[SigningKey]) -> Vec<SigningKey> {
            { all.iter() }
                .map(|key| SigningKey::from_seed(&key.to_seed()))
                .collect()
        }

        /// The community was taken over before, and some of what was lost is
        /// yet to be carried.
        fn taken_over_before(&mut self) -> Vec<Signed> {
            let (base, now, owner) = (self.r.log().clone(), self.r.e.now(), self.r.owner_key());
            let (from, people) = (self.r.e.log().len(), Self::copy(&self.people));
            for _ in 0..1 + self.any(5) {
                self.step("before");
            }
            let lost = self.r.e.log()[from..].to_vec();
            if lost.is_empty() {
                return lost;
            }
            self.people = people;
            let old = self.r.e.hub_name().to_owned();
            let moved = failover_to(C, &owner, &base, &old, now);
            assert!(self.r.e.took_over_a_shorter_log(&moved));
            // Another's app does it.
            (
                self.r.e.divergence.lost_branch,
                self.r.e.divergence.lost_before,
            ) = Default::default();
            let part = self.any(lost.len() + 1);
            if part > 0 {
                let entries = lost[..part].to_vec();
                assert!(self.tries(&owner, Change::LostBranch(pb::LostBranch { entries })));
            }
            self.story.push(format!("before: {part} carried"));
            self.reads();
            self.said.clear();
            self.r.e.divergence.unsettled.left_open.clear();
            lost
        }

        fn roles(who: &SigningKey, roles: &[Id]) -> Change {
            Change::SetMemberRoles(pb::SetMemberRoles {
                member: who.public().to_vec(),
                roles: roles.to_vec(),
            })
        }

        /// The server takes `change` by `by`, or refuses it.
        fn tries(&mut self, by: &SigningKey, change: Change) -> bool {
            let entry = self.r.signed(by, change.clone(), None);
            let mut c = self.r.log().clone();
            let taken = c.check_new(&entry).is_ok() && c.apply(&entry).is_ok();
            if taken {
                self.r.write(by, change, None);
            }
            taken
        }

        /// The owner or the admin decides something about one of the others, or
        /// one of those changes their key.
        fn step(&mut self, at: &str) {
            if self.any(8) == 0 {
                return self.changes_keys(at);
            }
            let by = match self.any(2) {
                0 => self.r.owner_key(),
                _ => SigningKey::from_seed(&self.people[0].to_seed()),
            };
            let nth = 1 + self.any(4);
            let who = SigningKey::from_seed(&self.people[nth].to_seed());
            let member = who.public().to_vec();
            let until = self.r.e.now() + 100_000 * (1 + self.any(3) as u64);
            let timeout = |member, until| {
                Change::Timeout(pb::Timeout {
                    member,
                    until,
                    ..Default::default()
                })
            };
            let (what, done) = match self.any(8) {
                0 | 1 => {
                    let kick = pb::Kick {
                        member,
                        ..Default::default()
                    };
                    ("removes", self.tries(&by, Change::Kick(kick)))
                }
                2 => {
                    let ban = pb::Ban {
                        member,
                        ..Default::default()
                    };
                    ("bans", self.tries(&by, Change::Ban(ban)))
                }
                3 => ("times out", self.tries(&by, timeout(member, until))),
                4 => ("ends the timeout of", self.tries(&by, timeout(member, 0))),
                5 => {
                    let has = self.r.log().members.get(&who.public());
                    let has = has.is_some_and(|m| m.roles.contains(&self.regular));
                    let roles = if has { vec![] } else { vec![self.regular] };
                    let done = self.tries(&by, Self::roles(&who, &roles));
                    (
                        if has {
                            "takes the role of"
                        } else {
                            "gives a role to"
                        },
                        done,
                    )
                }
                _ if self.r.log().is_member(&who.public()) => return,
                // Let in again, by a code of its own.
                _ => {
                    let unban = pb::Unban {
                        member: member.clone(),
                    };
                    self.tries(&by, Change::Unban(unban));
                    let code: [u8; 16] = random_bytes();
                    let invite = pb::CreateInvite {
                        code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                        invitee: member,
                        ..Default::default()
                    };
                    let join = pb::Join {
                        invite_code: code.to_vec(),
                        identity_document: Some(Self::document(nth, &who)),
                        ..Default::default()
                    };
                    let done = self.tries(&by, Change::CreateInvite(invite))
                        && self.tries(&who, Change::Join(join));
                    ("lets in", done)
                }
            };
            if done {
                let author = match by.public() == self.people[0].public() {
                    true => "admin",
                    false => "owner",
                };
                self.story.push(format!("{at}: {author} {what} {nth}"));
            }
        }

        /// The app is in step with the server, which takes what it asks for.
        fn reads(&mut self) -> bool {
            let events = Hub::default().read(&mut self.r);
            self.said.extend(said(&events));
            let asks = asked(&self.r);
            self.r.e.clear_changes_and_submitted();
            self.r.e.clear_pending_requests();
            self.r.e.set_submitting(false);
            let owner = self.r.owner_key();
            for change in &asks {
                let taken = self.tries(&owner, change.clone());
                self.story.push(match change {
                    Change::LostBranch(l) => format!("carries {}: {taken}", l.entries.len()),
                    _ => format!("asks for something else: {taken}"),
                });
            }
            !asks.is_empty()
        }

        /// Somebody without rights carries what they like of the lost side,
        /// and that they left. Whether with what was left of the split before.
        fn lies(&mut self, base: &Community, lost: &[Signed], before: &[Signed]) -> bool {
            let mut c = base.clone();
            let real = self.any(lost.len() + 1);
            for signed in &lost[..real] {
                c.apply(signed).unwrap();
            }
            let liar = SigningKey::from_seed(&self.people[5].to_seed());
            let mut entries = lost[..real].to_vec();
            let left = c.left_to_carry(before).to_vec();
            let also = !left.is_empty() && self.any(2) == 0;
            if also {
                let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
                let carries = Change::LostBranch(pb::LostBranch { entries: left });
                let carries = sign_entry(&liar, next, head, self.r.e.now(), carries);
                c.apply(&carries).unwrap();
                entries.push(carries);
                self.story
                    .push("another has what was left of before".into());
            }
            if self.any(3) > 0 {
                let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
                let leaves = Change::Leave(pb::Leave {});
                entries.push(sign_entry(&liar, next, head, self.r.e.now(), leaves));
            }
            if entries.is_empty() {
                return false;
            }
            let of = entries.len();
            if self.any(2) == 0 {
                offers(&mut self.r, entries);
                self.story.push(format!("is offered {real} of {of}"));
            } else {
                let carries = Change::LostBranch(pb::LostBranch { entries });
                let taken = self.tries(&liar, carries);
                self.story
                    .push(format!("another carries {real} of {of}: {taken}"));
            }
            also
        }

        /// How many ended out, were let in again, and are listed.
        fn goes(&mut self) -> [usize; 3] {
            let before = match self.any(3) {
                0 => self.taken_over_before(),
                _ => Vec::new(),
            };
            let (base, now, owner) = (self.r.log().clone(), self.r.e.now(), self.r.owner_key());
            let from = self.r.e.log().len();
            let people = Self::copy(&self.people);
            for _ in 0..1 + self.any(12) {
                self.step("there");
                let entries = self.r.log().left_to_carry(&before).to_vec();
                if !entries.is_empty() && self.any(3) == 0 {
                    let carries = Change::LostBranch(pb::LostBranch { entries });
                    assert!(self.tries(&owner, carries));
                    self.story
                        .push("there: the rest of before is carried".into());
                }
            }
            let lost = self.r.e.log()[from..].to_vec();
            if lost.is_empty() {
                return [0; 3];
            }
            self.people = people;
            let end = self.r.log().clone();
            let old = self.r.e.hub_name().to_owned();
            let moved = failover_to(B, &owner, &base, &old, now);
            assert!(self.r.e.took_over_a_shorter_log(&moved));
            let since = self.r.e.log().len();
            let quiet = self.any(2) == 0;
            // What didn't count there may where another side has it.
            let mut early = false;
            for _ in 0..self.any(5) {
                if !quiet && self.any(3) == 0 {
                    let eve = SigningKey::from_seed(&self.people[0].to_seed());
                    if self.tries(&owner, Self::roles(&eve, &[])) {
                        self.story.push("the admin is none any more".into());
                    }
                }
                if !quiet {
                    for _ in 0..self.any(3) {
                        self.step("here");
                    }
                }
                if self.any(2) == 0 {
                    early |= self.lies(&base, &lost, &before);
                }
                if self.any(3) == 0 {
                    restarts(&mut self.r);
                    self.story.push("starts anew".into());
                }
                if self.any(2) == 0 {
                    self.reads();
                }
            }
            let mut rounds = 0;
            while self.reads() {
                rounds += 1;
                assert!(rounds < 20, "it asks again and again");
            }
            let here = self.r.log().clone();
            assert!(here.left_to_carry(&lost).is_empty(), "not all is carried");
            let open = self.r.e.left_open();
            if quiet && before.is_empty() {
                assert!(open.is_empty(), "{open:?}");
                assert!(self.said.is_empty(), "{:?}", self.said);
            }
            let mut inner = Vec::new();
            for signed in &lost {
                match decode_entry(signed).and_then(|e| e.change) {
                    Some(Change::LostBranch(part)) => inner.extend(part.entries),
                    _ => inner.push(signed.clone()),
                }
            }
            let listed: Vec<_> = { inner.iter() }
                .filter(|signed| open.iter().any(|o| o.id == entry_hash(signed)[..8]))
                .filter_map(decides_on)
                .collect();
            let told = |what: &str| self.said.iter().any(|said| said.contains(what));
            let told = told("had been let in again") || told(MORE_LOST);
            let decided: Vec<_> = { self.r.e.log()[since..].iter() }
                .filter_map(decides_on)
                .collect();
            let mut went = [0, 0, open.len()];
            for (nth, keys) in self.keys[..5].iter().enumerate() {
                let any = |all: &[Vec<u8>]| keys.iter().any(|key| all.contains(&key.to_vec()));
                if any(&decided) {
                    continue;
                }
                let named = any(&listed);
                let member =
                    |c: &Community| keys.iter().find_map(|key| c.members.get(key).cloned());
                let banned = |c: &Community| keys.iter().any(|key| c.bans.contains_key(key));
                let (was, there, now) = (member(&base), member(&end), member(&here));
                match (&was, &there) {
                    (_, None) => {
                        went[0] += 1;
                        let known = now.is_none() || named;
                        assert!(known, "{nth} is in, and nothing says so");
                    }
                    (Some(was), Some(m)) => {
                        went[1] += usize::from(m.joined_sequence != was.joined_sequence);
                        let known = now.is_some() || named || told || early;
                        assert!(known, "{nth} is out, and nothing says so");
                    }
                    // Out before the split already.
                    (None, Some(_)) => {}
                }
                let bans = (banned(&end), banned(&here));
                let known = bans.0 == bans.1 || banned(&base) || named || told;
                let known = known || early && bans.1;
                assert!(known, "{nth} is banned there, here: {bans:?}");
                if let (true, Some(was), Some(there), Some(now)) = (quiet, was, there, now) {
                    if was.timeout_until <= self.r.e.now() && !early {
                        assert_eq!(there.timeout_until, now.timeout_until, "{nth}");
                    }
                    let had = &was.roles;
                    let still = had.intersection(&there.roles).copied().collect();
                    assert!(now.roles == still || !before.is_empty(), "{nth}");
                }
            }
            went
        }
    }

    /// Whoever was out in the end where the community was is out here too, or
    /// the owner has it listed; whoever was let in again is in, or that is
    /// said. Whatever was decided here meanwhile, whoever carries what, in
    /// parts or made up, and however often the app starts anew.
    /// `MOOSE_FAILOVERS` as for the messages.
    #[test]
    fn in_any_order_nobody_removed_comes_back_unnoticed_and_nobody_let_in_stays_out() {
        let (mut failed, mut went) = (Vec::new(), [0; 3]);
        let seeds = runs();
        for &seed in &seeds {
            let _drawn = moose_core::chance::Seeded::by(seed);
            let mut run = PeopleRun::new(seed + 1);
            let goes = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.goes()));
            match goes {
                Ok(of) => (0..3).for_each(|i| went[i] += of[i]),
                Err(why) => {
                    let why = why.downcast_ref::<String>().cloned();
                    let why = why.unwrap_or_default();
                    failed.push(format!("{seed}: {why}: {}", run.story.join("; ")));
                }
            }
        }
        println!("out, let in again, listed: {went:?}");
        assert!(
            failed.is_empty(),
            "{} failed:\n{}",
            failed.len(),
            failed.join("\n")
        );
        // Else it shows nothing.
        let enough = went.iter().all(|n| *n > 20);
        assert!(seeds.len() < 300 || enough, "{went:?}");
    }
}
