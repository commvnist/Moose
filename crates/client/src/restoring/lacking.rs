//! What a log lacks of what somebody knows, where the server was put back to an
//! older state and the log went on from there: what whoever owns the community
//! is shown before they start over from there ([`super::starting`]).
//!
//! Nobody is asked, and every app follows by itself, only where both of these
//! hold:
//!
//! - Every entry the log lacks is of a kind that takes nothing from anybody
//!   and decides nothing (names, looks, new invites), or what it did is so
//!   there by now. What is named is found by comparing how things stand in
//!   both ([`Community::lacked_by`]). A kind of change that nothing here
//!   speaks of counts as missing, so that one added later isn't passed over in
//!   silence.
//! - Whatever is so there was made so by somebody who may, by what this
//!   device holds: each entry since is judged by this record
//!   ([`moose_core::community::Onward`]).

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher};

use moose_core::community::{
    By, Hash, JoinPolicy, Lack, Lacked, Member, Onward, Stands, Subject, Undue, Word, entry_hash,
    open_entry,
};
use moose_core::keys::PublicKey;
use moose_core::names;
use moose_core::permissions::Permissions;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::Restoring;
use super::host::RestoringView;
use super::starting::Starting;
use super::words::{GONE, first};
use crate::messages::deletions::deleted_by;
use crate::{Community, Id};

/// The most named on one line, of what weighs least and of the rest.
const ON_A_LINE: usize = 5;
const ON_A_HEAVY_LINE: usize = 50;
/// As many changes are worked out at once; the next once those are made.
const AT_ONCE: usize = 1000;
/// Where [`Item::weight`] is this or more, it weighs least.
const LIGHT: u8 = 6;
/// And of what took nothing away.
const ALSO_LISTED: usize = 5;
/// The most told to somebody once the log counts.
const TOLD: usize = 3;

/// A log that went on without changes that somebody knows.
pub(crate) struct Parted {
    /// The last entry both hold, and the record there.
    pub(super) after: u64,
    pub(super) base: Box<Community>,
    /// The log's entries since, and the record they make.
    pub(super) entries: Vec<Signed>,
    pub(super) onward: Box<Onward>,
    /// What it lacks, and the record with it.
    pub(super) lost: Vec<Signed>,
    pub(super) ours: Box<Community>,
    /// The log is this device's own: others handed in what it lacks.
    pub(super) given: bool,
    /// The messages moderators deleted there since.
    pub(super) deleted: BTreeSet<(Id, u64)>,
    pub(super) lacking: Lacking,
}

#[derive(Default)]
pub(crate) struct Lacking {
    pub(super) is: WentOn,
    /// Somebody has to say that the log counts all the same.
    pub(super) weighs: bool,
    /// What this device does again, of what the person wants.
    pub(super) again: VecDeque<Change>,
    items: Vec<Item>,
    /// The things that each line says, by the line's id.
    said: HashMap<String, Vec<u64>>,
}

impl Lacking {
    /// What the person chose by ticking the lines `done`: what of it stays
    /// undone, and what is undone besides. What they have to see to by hand
    /// has no tick, and they are told of it in the end.
    pub(super) fn chosen(&self, done: &[String]) -> (BTreeSet<u64>, BTreeSet<u64>) {
        let ticked: BTreeSet<u64> = { done.iter() }
            .filter_map(|id| self.said.get(id))
            .flatten()
            .copied()
            .collect();
        let of = |by_right: bool| {
            let items = { self.items.iter() }
                .filter(move |i| i.by_right == by_right && i.again == Again::Here);
            items.map(|i| i.missing.mark())
        };
        (
            of(false).filter(|mark| !ticked.contains(mark)).collect(),
            of(true).filter(|mark| ticked.contains(mark)).collect(),
        )
    }

    /// What whoever started over has to see to by hand.
    pub(super) fn left_to_me(&self) -> Vec<String> {
        let left = { self.items.iter() }
            .filter(|item| matches!(item.again, Again::You | Again::Here) && !item.by_right);
        let all = lines(left, |_| ON_A_HEAVY_LINE).into_iter();
        all.map(|(_, MissingChange { text, undue, .. })| match undue {
            true => format!("{text}. That was done after the server was put back to an older state. Look whether it should be so, and change it if not."),
            false => format!("{text}. That is undone, as the server was put back to an older state. Look whether it should be so, and do it again if so."),
        })
        .collect()
    }

    /// What wasn't done again as `who` started over.
    pub(super) fn no_longer_counts(&self, who: &str) -> Vec<String> {
        let missing = self.items.iter().filter(|item| !item.undue);
        let all = lines(missing, |_| ON_A_LINE);
        let more: usize = all.iter().skip(TOLD).map(|(_, line)| line.count).sum();
        let more = more + self.is.others;
        let mut named: Vec<String> = { all.into_iter().take(TOLD) }
            .map(|(_, line)| line.text)
            .collect();
        match more {
            0 => {}
            1 => named.push("1 other change".to_owned()),
            n => named.push(format!("{n} other changes")),
        }
        if named.is_empty() {
            return Vec::new();
        }
        vec![format!(
            "{who} started over after the server was put back to an older state. This no longer counts: {}.",
            named.join("; ")
        )]
    }
}

/// One thing that is missing there, or was done there since.
pub(crate) struct Item {
    missing: Missing,
    /// Whose doing it is, where the sentence says so.
    by: Option<PublicKey>,
    /// 0 for who owns it, and so on to [`LIGHT`].
    weight: u8,
    /// It is about somebody this device knows: named before others.
    known: bool,
    said: Said,
    at: u64,
    is_in: bool,
    undue: bool,
    by_right: bool,
    again: Again,
}

/// A sentence, apart where another of its kind has other words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Said {
    before: String,
    what: String,
    after: String,
}

impl Said {
    fn new(before: String, what: String, after: &str) -> Self {
        let after = after.to_owned();
        Self {
            before,
            what,
            after,
        }
    }
}

/// Who is out, who owns it, whom it is offered to, whose keys count, who gets
/// in, what they may, and the rest.
fn weight_of(lacked: &Lacked) -> u8 {
    match lacked {
        Lacked::Banned(_) | Lacked::Removed(_) | Lacked::Left(_) | Lacked::BannedOut(_) => 0,
        Lacked::Owner => 1,
        Lacked::Offer(_) => 2,
        Lacked::Keys(..) | Lacked::Recovery(_) | Lacked::Devices(_) => 3,
        Lacked::TimedOut(_) | Lacked::Invite(_) | Lacked::Joining | Lacked::Verification => 4,
        Lacked::Roles(_)
        | Lacked::Grants(_)
        | Lacked::RoleDeleted(_)
        | Lacked::Role(_)
        | Lacked::RoleOrder
        | Lacked::InChannel(..)
        | Lacked::InCategory(..) => 5,
        Lacked::Automod | Lacked::Retention | Lacked::Timer | Lacked::Channel(_) => LIGHT,
    }
}

fn weight_of_undue(undue: &Undue) -> u8 {
    match undue {
        Undue::Owner => 1,
        Undue::Offered(_) => 2,
        Undue::Keys(_) | Undue::Recovery(_) => 3,
        Undue::Member(_)
        | Undue::Gone(_)
        | Undue::Banned(_)
        | Undue::Unbanned(_)
        | Undue::TimedOut(_)
        | Undue::Approved(_)
        | Undue::Invite(_)
        | Undue::Joining
        | Undue::Verification => 4,
        Undue::Role(..)
        | Undue::RoleTaken(..)
        | Undue::May(_)
        | Undue::RoleMade(_)
        | Undue::RoleDeleted(_)
        | Undue::RoleOrder
        | Undue::InChannel(..)
        | Undue::InCategory(..)
        | Undue::Placed(_)
        | Undue::Grants(_) => 5,
        Undue::ChannelMade(_)
        | Undue::ChannelDeleted(_)
        | Undue::CategoryDeleted(_)
        | Undue::Automod
        | Undue::Retention
        | Undue::Timer
        | Undue::Messages(_)
        | Undue::Else(_) => LIGHT,
    }
}

/// `items` by weight and time, many of one kind by one person on one line,
/// each naming at most what `names` says of its weight. With the weight.
fn lines<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    names: impl Fn(u8) -> usize,
) -> Vec<(u8, MissingChange)> {
    let all = lines_of(items, names).into_iter();
    all.map(|(weight, line, _)| (weight, line)).collect()
}

/// [`lines`] with what each says.
fn lines_of<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    names: impl Fn(u8) -> usize,
) -> Vec<(u8, MissingChange, Vec<&'a Item>)> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut all: Vec<(u64, Vec<&Item>)> = Vec::new();
    for item in items {
        let Said { before, after, .. } = &item.said;
        let by = item.by.filter(|_| !before.is_empty());
        let (undue, is_in, again, weight) = (item.undue, item.is_in, &item.again, item.weight);
        let right = item.by_right;
        let key = format!("{weight} {undue} {is_in} {right} {again:?} {by:?}\n{before}\n{after}");
        let mut id = DefaultHasher::new();
        key.hash(&mut id);
        let line = *at.entry(key).or_insert(all.len());
        match all.get_mut(line) {
            Some((_, line)) => line.push(item),
            None => all.push((id.finish(), vec![item])),
        }
    }
    let mut lines: Vec<_> = { all.into_iter() }
        .map(|(id, mut alike)| {
            alike.sort_by_key(|item| !item.known);
            let one = alike[0];
            let line = MissingChange {
                id: format!("{id:016x}"),
                text: together(&alike, names(one.weight)),
                at: alike.iter().map(|item| item.at).max().unwrap_or(0),
                count: alike.len(),
                is_in: one.is_in,
                undue: one.undue,
                by_right: one.by_right,
                again: one.again.clone(),
            };
            (one.weight, line, alike)
        })
        .collect();
    lines.sort_by_key(|(weight, m, _)| (*weight, m.by_right, !m.is_in, std::cmp::Reverse(m.at)));
    lines
}

/// "Ada removed Ben, Cara and 3 others".
fn together(alike: &[&Item], most: usize) -> String {
    let mut whats: Vec<(&str, usize)> = Vec::new();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for item in alike {
        let what = item.said.what.as_str();
        let at = *seen.entry(what).or_insert(whats.len());
        match whats.get_mut(at) {
            Some((_, times)) => *times += 1,
            None => whats.push((what, 1)),
        }
    }
    let more: usize = whats.iter().skip(most).map(|(_, times)| times).sum();
    let mut named: Vec<String> = { whats.iter().take(most) }
        .map(|(what, times)| match times {
            1 => (*what).to_owned(),
            n => format!("{what} ({n} times)"),
        })
        .collect();
    match more {
        0 => {}
        1 => named.push("1 other".to_owned()),
        n => named.push(format!("{n} others")),
    }
    let last = named.pop().unwrap_or_default();
    let what = match named.is_empty() {
        true => last,
        false => format!("{} and {last}", named.join(", ")),
    };
    let Said { before, after, .. } = &alike[0].said;
    first(&format!("{before}{what}{after}"))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Missing {
    State(Lacked),
    /// The messages this moderator deleted.
    Deletions(PublicKey),
    /// What is so there and not here.
    Undue(Undue),
}

impl Missing {
    fn mark(&self) -> u64 {
        let mut mark = DefaultHasher::new();
        self.hash(&mut mark);
        mark.finish()
    }
}

/// What a log that went on from an older state lacks of what this device knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WentOn {
    /// Another one each time that this says something else: what
    /// [`Engine::start_over`] is told that the person saw.
    ///
    /// [`Engine::start_over`]: crate::Engine::start_over
    pub id: String,
    pub decides: Decides,
    /// What somebody had taken away, or decided, and counts there no more.
    pub missing: Vec<MissingChange>,
    /// How many other changes it lacks that aren't so there by now, and
    /// what a few of them did.
    pub others: usize,
    pub also: Vec<String>,
    /// It is still being found out: nothing can be decided yet.
    pub looking: bool,
    /// The server's log was read, so that it can be followed.
    pub readable: bool,
    /// The person started over, and this device is at it.
    pub starting: bool,
    /// This device follows the log already: what it lacks is known to others.
    pub given: bool,
    /// The owner started over without knowing all that this device does.
    pub knew_less: bool,
    /// Who started over without being the owner, or on a device they took off
    /// their account, by what this device knows.
    pub not_the_owner: Option<String>,
}

/// Who says whether the log counts all the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Decides {
    You,
    /// Whoever owns it, or the other one in a conversation of two.
    Owner(String),
    /// Whoever owns it isn't in there.
    #[default]
    Nobody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingChange {
    /// Another one for each line. It stays while more of the same comes.
    pub id: String,
    /// "Ada removed Cara".
    pub text: String,
    /// When, in Unix seconds; 0 where that isn't known. The last time, where
    /// it was often.
    pub at: u64,
    /// How many things of one kind this says.
    pub count: usize,
    /// Somebody, or a device, that is out here is in there, and reads along
    /// until removed again.
    pub is_in: bool,
    /// Nothing is missing: it was done there since. `again` says who undoes
    /// it.
    pub undue: bool,
    /// By somebody who may: it stays unless the person wants otherwise.
    pub by_right: bool,
    pub again: Again,
}

/// Who does it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Again {
    /// This device, as the person starts over, if they want it.
    Here,
    /// The app of whom it is about, by itself.
    Theirs(String),
    /// The person, by hand.
    You,
    /// It comes with starting over ([`super::starting`]).
    Itself,
    Nobody,
}

/// The records compared, `ours` and `theirs` also with their names opened.
pub(crate) struct Both<'a> {
    base: &'a Community,
    ours: &'a Community,
    theirs: &'a Community,
    here: &'a Community,
    there: &'a Community,
    /// As both last were.
    then: &'a Community,
    onward: &'a Onward,
    /// What the person chose, once they started over.
    starting: Option<&'a Starting>,
}

impl Both<'_> {
    /// Whether the person wants `missing` done again, or undone. Before they
    /// said so, whether this device can do it is to be found out.
    fn wants(&self, missing: &Missing, by_right: bool) -> bool {
        self.starting.is_none_or(|starting| {
            let mark = missing.mark();
            match by_right {
                true => starting.undo.contains(&mark),
                false => !starting.leave.contains(&mark),
            }
        })
    }
}

pub(crate) struct Entry {
    at: Id,
    made: u64,
    author: PublicKey,
    /// None: of a kind this version doesn't know.
    change: Option<Change>,
}

fn key(bytes: &[u8]) -> Option<PublicKey> {
    PublicKey::from_bytes(bytes).ok()
}

impl Restoring {
    /// Who says whether the log counts all the same.
    fn decides(&self, view: &RestoringView<'_>, parted: &Parted, here: &Community) -> Decides {
        let (ours, theirs) = (&*parted.ours, parted.onward.there());
        let me = view.identity();
        // Whether `who` may say so there as well.
        let can = |who: &PublicKey| {
            let there = theirs.key_here(who, ours);
            there.is_some_and(|there| {
                theirs.may_begin_anew(&there) || theirs.offered_to == Some(there)
            }) || ours.owner_since(who, &parted.lost).is_some_and(|since| {
                let time = view.now().max(theirs.head_time);
                theirs.handed_to(who, &since, None, time)
            })
        };
        if ours.may_begin_anew(&me) {
            return match theirs.is_member(&me) && can(&me) {
                true => Decides::You,
                false => Decides::Nobody,
            };
        }
        match ours.acts_as_owner(&ours.owner) && can(&ours.owner) {
            true => Decides::Owner(self.who_in(view, here, &ours.owner)),
            false => Decides::Nobody,
        }
    }

    /// What the log lacks, and what of it this device does again.
    pub(super) fn lacking(&self, view: &RestoringView<'_>, parted: &Parted) -> Lacking {
        let (ours, theirs) = (&*parted.ours, parted.onward.there());
        let mut found = Lacking::default();
        // With what was removed here still in it, which has its name there.
        let there = names::shown(theirs, view.names_keys());
        let then = names::shown(&parted.base, view.names_keys());
        let here = names::shown(ours, view.names_keys());
        let onward = &parted.onward;
        let now = view.now();
        let starting = self.starting.as_ref().filter(|s| s.is_for(parted));
        let decides = self.decides(view, parted, &here);
        let mine = decides == Decides::You;
        found.is.readable = true;
        found.is.decides = decides;
        found.is.starting = starting.is_some();
        found.is.given = parted.given;
        match ours.word_on(theirs, &parted.entries) {
            Word::Nothing | Word::Counts(_) => {}
            Word::KnewLess(_) => found.is.knew_less = true,
            Word::NotTheOwner(who) => {
                found.is.not_the_owner = Some(self.name_of(view, parted, &who));
            }
        }
        let mut lacks = ours.lacked_by(theirs, &parted.base, now);
        lacks.sort_by_key(|lack| weight_of(&lack.what));
        let stands = onward.stands(&lacks, now);
        let both = Both {
            onward,
            base: &parted.base,
            ours,
            theirs,
            here: &here,
            there: &there,
            then: &then,
            starting,
        };
        let opened = |signed: &Signed| {
            let (entry, author) = open_entry(signed).ok()?;
            Some(Entry {
                at: entry.sequence,
                made: entry.created_at,
                author,
                change: entry.change,
            })
        };
        let lost: Vec<Entry> = parted.lost.iter().filter_map(opened).collect();
        let mut next = theirs.clone();
        for lack in &lacks {
            let made = lost.iter().rfind(|entry| both.did(entry, &lack.what));
            let by = made.map(|entry| entry.author);
            let said = self.text_of(view, &both, lack, by);
            let missing = Missing::State(lack.what.clone());
            let again = match both.wants(&missing, false) {
                true => self.again(view, &both, lack, &lost, &mut next, &mut found.again),
                false => Again::Nobody,
            };
            found.weighs = true;
            found.items.push(Item {
                missing,
                by,
                weight: weight_of(&lack.what),
                known: true,
                said,
                at: made.map_or(0, |entry| entry.made),
                is_in: matches!(
                    lack.what,
                    Lacked::Banned(_)
                        | Lacked::Removed(_)
                        | Lacked::Left(_)
                        | Lacked::Keys(_, false)
                        | Lacked::Devices(_)
                ),
                undue: false,
                by_right: false,
                again,
            });
        }
        self.deletions_lacked(view, parted, &both, &lost, &mut next, &mut found);
        self.undue(view, &both, &stands, &lost, &mut next, &mut found);
        for entry in &lost {
            if both.is_so_there(entry, &lacks) {
                continue;
            }
            found.weighs = true;
            found.is.others += 1;
            if found.is.also.len() < ALSO_LISTED {
                let did = entry
                    .change
                    .as_ref()
                    .and_then(|c| self.did(view, &both, entry, c));
                found.is.also.extend(did);
            }
        }
        let names = |weight| match weight < LIGHT {
            true => ON_A_HEAVY_LINE,
            false => ON_A_LINE,
        };
        if mine {
            let (shown, marks) = lines_and_marks(&found.items, names);
            (found.is.missing, found.said) = (shown, marks);
        }
        let mut is = DefaultHasher::new();
        for line in &found.is.missing {
            line.id.hash(&mut is);
            // More of the same by whoever may not do it doesn't count as
            // something else: nobody could start over while they go on.
            (!line.undue).then_some(&line.text).hash(&mut is);
        }
        let tip = parted.lost.last().map(entry_hash);
        (tip, parted.after, found.is.others).hash(&mut is);
        found.is.id = format!("{:016x}", is.finish());
        found
    }

    /// Whoever has `key` in the log of `parted`.
    pub(super) fn name_of(
        &self,
        view: &RestoringView<'_>,
        parted: &Parted,
        key: &PublicKey,
    ) -> String {
        let (ours, theirs) = (&*parted.ours, parted.onward.there());
        let (c, key) = match ours.key_here(key, theirs) {
            Some(here) => (ours, here),
            None => (theirs, *key),
        };
        self.who_in(view, &names::shown(c, view.names_keys()), &key)
    }

    /// The invites this person made that the log lacks.
    pub(super) fn own_invites_lost(&self, view: &RestoringView<'_>, parted: &Parted) -> usize {
        let (ours, theirs) = (&*parted.ours, parted.onward.there());
        let me = view.identity();
        let lost = parted.lost.iter().filter_map(|signed| {
            let (entry, author) = open_entry(signed).ok()?;
            let Some(Change::CreateInvite(i)) = entry.change else {
                return None;
            };
            let hash = Hash::try_from(i.code_hash.as_slice()).ok()?;
            let stood = ours.invites.get(&hash).is_some_and(|i| !i.revoked);
            (author == me && stood && !theirs.invites.contains_key(&hash)).then_some(())
        });
        lost.count()
    }

    /// The messages moderators deleted that nobody deleted there. Whoever starts
    /// over deletes them again for all of them.
    pub(super) fn deletions_lacked(
        &self,
        view: &RestoringView<'_>,
        parted: &Parted,
        both: &Both,
        lost: &[Entry],
        next: &mut Community,
        found: &mut Lacking,
    ) {
        struct Of {
            at: u64,
            count: usize,
            again: Again,
        }
        let mut of: Vec<(PublicKey, Of)> = Vec::new();
        let gone = |id: u64| {
            let mut lost = view.numbers_lost().iter();
            lost.any(|lost| id > lost.after && id <= lost.through)
        };
        for entry in lost {
            let Some(message) = entry.change.as_ref().and_then(deleted_by) else {
                continue;
            };
            // Its channel is deleted there, or was never made, or the server
            // lost the message too.
            let there = message.0 <= parted.after && both.theirs.channels.contains_key(&message.0);
            if parted.deleted.contains(&message) || !there || gone(message.1) {
                continue;
            }
            found.weighs = true;
            let again = match both.wants(&Missing::Deletions(entry.author), false) {
                true => {
                    let change = Change::DeleteMessage(pb::DeleteMessage {
                        channel: message.0,
                        message_id: message.1.to_be_bytes().to_vec(),
                    });
                    self.who_does(view, both, change, true, next, &mut found.again)
                }
                false => Again::Nobody,
            };
            match of.iter_mut().find(|(by, _)| *by == entry.author) {
                Some((_, of)) => (of.at, of.count) = (entry.made, of.count + 1),
                None => of.push((
                    entry.author,
                    Of {
                        at: entry.made,
                        count: 1,
                        again,
                    },
                )),
            }
        }
        for (by, Of { at, count, again }) in of {
            let who = self.name(view, both, &by);
            let what = match count {
                1 => "a message".to_owned(),
                n => format!("{n} messages"),
            };
            found.items.push(Item {
                missing: Missing::Deletions(by),
                by: Some(by),
                weight: LIGHT,
                known: true,
                said: Said::new(format!("{who} deleted "), what, ""),
                at,
                is_in: false,
                undue: false,
                by_right: false,
                again,
            });
        }
    }

    pub(super) fn name(&self, view: &RestoringView<'_>, both: &Both, key: &PublicKey) -> String {
        if let Some(key) = both.ours.key_here(key, both.theirs) {
            return self.who_in(view, both.here, &key);
        }
        match both.theirs.key_here(key, both.ours) {
            Some(key) => self.who_in(view, both.there, &key),
            None => match both.then.key_here(key, both.theirs) {
                Some(key) => self.who_in(view, both.then, &key),
                None => self.who_in(view, both.here, key),
            },
        }
    }

    /// Who does it again; into `again` what this device does, each on `next`,
    /// the server's record after those before it.
    pub(super) fn again(
        &self,
        view: &RestoringView<'_>,
        both: &Both,
        lack: &Lack,
        lost: &[Entry],
        next: &mut Community,
        again: &mut VecDeque<Change>,
    ) -> Again {
        let me = view.identity();
        let person = |key: &PublicKey| match both.ours.key_here(key, both.theirs) {
            Some(key) if key == me => None,
            _ => Some(self.name(view, both, key)),
        };
        // Which change it takes, made by this device or by hand.
        let (change, here) = match (&lack.what, &lack.again) {
            (_, Some(change)) => (change.clone(), true),
            // Signed by whom it is about, so that their own app hands it in
            // again.
            (Lacked::Keys(who, true) | Lacked::Devices(who), _) => {
                return person(who).map_or(Again::Here, Again::Theirs);
            }
            // The key it replaced counts there no more, so that nobody can
            // hand it in: whoever has the new one has to go.
            (Lacked::Keys(..), _) => (removes(lack.there), false),
            (Lacked::Recovery(_), _) if !both.recovery_as_before(lack.there) => {
                (removes(lack.there), false)
            }
            (Lacked::Recovery(who), _) => {
                if let Some(name) = person(who) {
                    return Again::Theirs(name);
                }
                let own = lost.iter().rev().filter(|entry| entry.author == me);
                let changes = own.filter_map(|entry| entry.change.clone());
                let kept = { changes }.find(|c| matches!(c, Change::ChangeRecovery(_)));
                let Some(kept) = kept else {
                    return Again::You;
                };
                (kept, true)
            }
            (Lacked::Owner, _) => return Again::Itself,
            (Lacked::Channel(channel), _) => {
                let channel = *channel;
                (Change::DeleteChannel(pb::DeleteChannel { channel }), false)
            }
            _ => {
                let manages =
                    |c: &Community| c.base_permissions(&me).contains(Permissions::MANAGE_ROLES);
                return match manages(both.theirs) {
                    true => Again::You,
                    false => Again::Nobody,
                };
            }
        };
        self.who_does(view, both, change, here, next, again)
    }

    /// Who makes `change`: this device by itself if it may (`here`), or else the
    /// person by hand.
    pub(super) fn who_does(
        &self,
        view: &RestoringView<'_>,
        both: &Both,
        change: Change,
        here: bool,
        next: &mut Community,
        again: &mut VecDeque<Change>,
    ) -> Again {
        // The rest is found out once these are made.
        if here && again.len() >= AT_ONCE {
            return Again::Here;
        }
        if here && self.takes(view, next, &change) {
            again.push_back(change);
            return Again::Here;
        }
        let time = view.now().max(both.theirs.head_time);
        match !here && both.theirs.takes_from(&view.identity(), &change, time) {
            true => Again::You,
            false => Again::Nobody,
        }
    }

    /// What somebody had done, by `by` where that is known.
    pub(super) fn text_of(
        &self,
        view: &RestoringView<'_>,
        both: &Both,
        lack: &Lack,
        by: Option<PublicKey>,
    ) -> Said {
        let by = by.map_or_else(|| "Somebody".to_owned(), |by| self.name(view, both, &by));
        let whose = |key: &PublicKey| match self.name(view, both, key) {
            you if you == "You" => ("You".to_owned(), "your"),
            name => (name, "their"),
        };
        let person = |key: &PublicKey| match self.name(view, both, key).as_str() {
            "You" => "you".to_owned(),
            name => name.to_owned(),
        };
        let bot = |key: &PublicKey| {
            let there = both.theirs.key_here(key, both.ours);
            there.is_some_and(|key| both.theirs.is_bot(&key))
        };
        let role = |id: &Id| match both.there.roles.get(id) {
            Some(role) if *id != 0 => format!("the role {}", role.name),
            _ => "everyone's role".to_owned(),
        };
        let subject = |subject: &Subject| match subject {
            Subject::Role(id) => role(id),
            Subject::Member(who) => person(who),
        };
        let channel = |id: &Id| {
            let channel = both.there.channels.get(id);
            format!("the channel {}", channel.map_or("", |c| c.name.as_str()))
        };
        let said = |did: &str, what: String| Said::new(format!("{by} {did}"), what, "");
        let own = |who: String, did: &str| Said::new(String::new(), who, did);
        match &lack.what {
            Lacked::Banned(who) | Lacked::BannedOut(who) => said("banned ", person(who)),
            Lacked::Removed(who) if bot(who) => said("removed the bot ", person(who)),
            Lacked::Removed(who) => said("removed ", person(who)),
            Lacked::Left(who) => own(whose(who).0, " left"),
            Lacked::TimedOut(who) => said("timed out ", person(who)),
            Lacked::Keys(who, before) => {
                let (who, their) = whose(who);
                let then = match before {
                    true => "the old ones count again there".to_owned(),
                    false => format!("whoever has others is there in {their} place"),
                };
                own(who, &format!(" changed {their} keys, and {then}"))
            }
            Lacked::Recovery(who) => {
                let (who, their) = whose(who);
                let did = format!(" replaced {their} recovery key, and another one counts there");
                own(who, &did)
            }
            Lacked::Devices(who) => {
                own(whose(who).0, " removed a device, which counts again there")
            }
            Lacked::Roles(who) => said("took roles from ", person(who)),
            Lacked::Grants(who) => said("took permissions from the bot ", person(who)),
            Lacked::RoleDeleted(id) => said("deleted ", role(id)),
            Lacked::Role(id) => said("took permissions from ", role(id)),
            Lacked::RoleOrder => said("changed the order of the roles", String::new()),
            Lacked::InChannel(id, who) => said(
                "changed what ",
                format!("{} may do in {}", subject(who), channel(id)),
            ),
            Lacked::InCategory(id, who) => {
                let category = both.there.categories.get(id);
                let name = category.map_or("", |c| c.name.as_str());
                let may = format!("{} may do in the category {name}", subject(who));
                said("changed what ", may)
            }
            Lacked::Owner => own(whose(&both.ours.owner).0, " became the owner"),
            Lacked::Offer(to) => said("no longer offered the community to ", person(to)),
            Lacked::Invite(hash) => {
                let invite = both.theirs.invites.get(hash);
                let maker = invite.map_or_else(|| GONE.to_owned(), |i| person(&i.creator));
                let what = format!("an invite made by {maker}");
                // Used up here, nobody ended it.
                match both.ours.invites.get(hash).is_some_and(|i| !i.revoked) {
                    true => Said::new("No use is left of ".to_owned(), what, ""),
                    false => said("ended ", what),
                }
            }
            Lacked::Joining => said("let people join by invite only", String::new()),
            Lacked::Verification => said("had new members checked more", String::new()),
            Lacked::Automod => said("changed the automatic moderation", String::new()),
            Lacked::Retention => said("set how long messages are kept", String::new()),
            Lacked::Timer => said("set after how long messages disappear", String::new()),
            Lacked::Channel(id) => said("deleted ", channel(id)),
        }
    }

    /// What was done there since. What somebody did who may weighs nothing, and
    /// is only shown to whoever decides.
    pub(super) fn undue(
        &self,
        view: &RestoringView<'_>,
        both: &Both,
        all: &[Stands],
        lost: &[Entry],
        next: &mut Community,
        found: &mut Lacking,
    ) {
        let mut whose = HashMap::new();
        for stands in all {
            let what = &stands.what;
            let (by_right, weight) = (stands.by_right(), weight_of_undue(what));
            if by_right && weight >= LIGHT {
                continue;
            }
            found.weighs |= !by_right;
            let by = stands.by.map(|by| {
                let author = whose.entry(by.author);
                &*author.or_insert_with(|| self.unentitled(view, both, by, lost))
            });
            let missing = Missing::Undue(what.clone());
            let again = match both.wants(&missing, by_right) {
                true => self.undoes(view, both, what, next, found),
                false => Again::Nobody,
            };
            let about = match what {
                Undue::Role(who, _) | Undue::Member(who) | Undue::Gone(who) => Some(who),
                Undue::Banned(who) | Undue::TimedOut(who) => Some(who),
                _ => None,
            };
            found.items.push(Item {
                missing,
                by: stands.by.map(|by| by.author),
                weight,
                known: about.is_some_and(|who| both.ours.knew_person(who, both.theirs)),
                said: self.done(view, both, stands, by.map_or("somebody", String::as_str)),
                at: stands.by.map_or(0, |by| by.at),
                is_in: !by_right && matches!(what, Undue::Member(_) | Undue::Keys(_)),
                undue: true,
                by_right,
                again,
            });
        }
    }

    /// Who undoes `what`; into `found` what this device does.
    pub(super) fn undoes(
        &self,
        view: &RestoringView<'_>,
        both: &Both,
        what: &Undue,
        next: &mut Community,
        found: &mut Lacking,
    ) -> Again {
        // Whether somebody else has their place is theirs to say.
        let by_hand = matches!(what, Undue::Keys(_) | Undue::Recovery(_));
        match both.onward.undo(what, next) {
            Some(change) => self.who_does(view, both, change, !by_hand, next, &mut found.again),
            None if matches!(what, Undue::Owner) => Again::Nobody,
            None => Again::You,
        }
    }

    /// Whoever wrote something there, and why it isn't theirs to do.
    pub(super) fn unentitled(
        &self,
        view: &RestoringView<'_>,
        both: &Both,
        by: By,
        lost: &[Entry],
    ) -> String {
        let key = by.author;
        let name = self.name(view, both, &key);
        if by.by_right {
            return name;
        }
        if let Some(here) = both.ours.key_here(&key, both.theirs) {
            if here != key {
                return match name == "You" {
                    true => "whoever has keys that aren't yours here any more".to_owned(),
                    false => format!("whoever has keys of {name} that aren't theirs here"),
                };
            }
            let may = |c: &Community, key: &PublicKey| c.base_permissions(key);
            let less = may(both.base, &key).minus(may(both.ours, &here));
            let had = both.base.acts_as_owner(&key) && !both.ours.acts_as_owner(&here);
            return match had || !less.is_empty() {
                true if name == "You" => "You, who may not do that any more,".to_owned(),
                true => format!("{name}, who may not do that any more,"),
                false => name,
            };
        }
        let out = |what: Lacked| lost.iter().rfind(|entry| both.did(entry, &what));
        let by_whom = |entry: &Entry| match self.name(view, both, &entry.author) {
            name if name == "You" => "you".to_owned(),
            name => name,
        };
        if let Some(entry) = out(Lacked::Banned(key)) {
            format!("{name}, whom {} banned,", by_whom(entry))
        } else if let Some(entry) = out(Lacked::Removed(key)) {
            format!("{name}, whom {} removed,", by_whom(entry))
        } else if both.ours.knew_person(&key, both.theirs) {
            format!("{name}, who is no longer in here,")
        } else {
            format!("{name}, whom this device knows nothing of,")
        }
    }

    pub(super) fn done(
        &self,
        view: &RestoringView<'_>,
        both: &Both,
        stands: &Stands,
        by: &str,
    ) -> Said {
        let person = |key: &PublicKey| match self.name(view, both, key).as_str() {
            "You" => "you".to_owned(),
            name => name.to_owned(),
        };
        let its = |key: &PublicKey| match self.name(view, both, key) {
            you if you == "You" => "your".to_owned(),
            name => format!("{name}'s"),
        };
        // What was made there has its name there, what is gone from there here.
        let role = |id: &Id| match both.there.roles.get(id).or(both.here.roles.get(id)) {
            Some(role) if *id != 0 => format!("the role {}", role.name),
            _ => "everyone's role".to_owned(),
        };
        let channel = |id: &Id| {
            let found = both.there.channels.get(id).or(both.here.channels.get(id));
            format!("the channel {}", found.map_or("", |c| c.name.as_str()))
        };
        let category = |id: &Id| {
            let found = { both.there.categories.get(id) }.or(both.here.categories.get(id));
            format!("the category {}", found.map_or("", |c| c.name.as_str()))
        };
        let subject = |subject: &Subject| match subject {
            Subject::Role(id) => role(id),
            Subject::Member(who) => person(who),
        };
        let said = |did: &str, what: String| Said::new(format!("{by} {did}"), what, "");
        let own = |who: String, did: &str| Said::new(String::new(), who, did);
        match &stands.what {
            Undue::Member(who) if both.theirs.is_bot(who) => said("added the bot ", person(who)),
            Undue::Member(who) => {
                let did = match both.ours.bans.contains_key(who) {
                    true => ", who is banned, got in",
                    false if stands.by_right() => " joined",
                    false => " got in by a way that was closed",
                };
                own(self.name(view, both, who), did)
            }
            Undue::Gone(who)
                if stands
                    .by
                    .is_some_and(|by| both.same_person(&by.author, who)) =>
            {
                let place = match self.name(view, both, who) == "You" {
                    true => "your",
                    false => "their",
                };
                said(&format!("left in {place} place"), String::new())
            }
            Undue::Gone(who) => said("removed ", person(who)),
            Undue::Banned(who) => said("banned ", person(who)),
            Undue::Unbanned(who) => said("unbanned ", person(who)),
            Undue::TimedOut(who) => said("timed out ", person(who)),
            Undue::Approved(who) => said("approved ", person(who)),
            Undue::Keys(who) => {
                let place = match self.name(view, both, who) == "You" {
                    true => "your",
                    false => "their",
                };
                Said::new(
                    "Somebody made new keys for ".to_owned(),
                    person(who),
                    &format!(" by a recovery key that was replaced, and is there in {place} place"),
                )
            }
            Undue::Recovery(who) => Said::new(
                "Another recovery key than ".to_owned(),
                its(who),
                " own counts for them there",
            ),
            Undue::Owner => own(
                self.name(view, both, &both.theirs.owner),
                " took over the community, though it isn't offered to them by what this device knows",
            ),
            Undue::Offered(to) => said("offered the community to ", person(to)),
            Undue::Role(who, id) => {
                let all = both.theirs.roles.get(id);
                let all = all.is_some_and(|r| r.permissions.contains(Permissions::ADMINISTRATOR));
                match all {
                    true => Said::new(
                        format!("{by} made "),
                        person(who),
                        &format!(" an administrator, by {}", role(id)),
                    ),
                    false => Said::new(format!("{by} gave {} to ", role(id)), person(who), ""),
                }
            }
            Undue::RoleTaken(who, id) => said(&format!("took {} from ", role(id)), person(who)),
            Undue::May(id) => Said::new(format!("{by} changed what "), role(id), " may do"),
            Undue::RoleMade(id) => said("made ", role(id)),
            Undue::RoleDeleted(id) => said("deleted ", role(id)),
            Undue::RoleOrder => said("changed the order of the roles", String::new()),
            Undue::InChannel(id, who) => said(
                "changed what ",
                format!("{} may do in {}", subject(who), channel(id)),
            ),
            Undue::InCategory(id, who) => said(
                "changed what ",
                format!("{} may do in {}", subject(who), category(id)),
            ),
            Undue::Placed(id) => Said::new(format!("{by} changed how "), channel(id), " is set"),
            Undue::ChannelMade(id) => said("made ", channel(id)),
            Undue::ChannelDeleted(id) => said("deleted ", channel(id)),
            Undue::CategoryDeleted(id) => said("deleted ", category(id)),
            Undue::Grants(bot) => Said::new(format!("{by} let the bot "), person(bot), " do more"),
            Undue::Invite(_) => said("made ", "an invite that still works".to_owned()),
            Undue::Joining => match both.theirs.join_policy {
                JoinPolicy::Open => said("let anybody join", String::new()),
                JoinPolicy::InviteOnly => said("let people join by invite only", String::new()),
            },
            Undue::Verification => said("changed how new members are checked", String::new()),
            Undue::Automod => said("changed the automatic moderation", String::new()),
            Undue::Retention => said("changed how long messages are kept", String::new()),
            Undue::Timer => said("changed after how long messages disappear", String::new()),
            Undue::Messages(_) => match stands.by.map_or(1, |by| by.bits) {
                1 => said("deleted ", "a message".to_owned()),
                n => said("deleted ", format!("{n} messages")),
            },
            Undue::Else(_) => match stands.by.map_or(1, |by| by.bits) {
                1 => said("changed ", "something else".to_owned()),
                n => said("changed ", format!("{n} other things")),
            },
        }
    }

    /// What `entry`, which took nothing away, did. None where that has no
    /// short words.
    pub(super) fn did(
        &self,
        view: &RestoringView<'_>,
        both: &Both,
        entry: &Entry,
        change: &Change,
    ) -> Option<String> {
        let (at, here) = (&entry.at, both.here);
        let channel = |id: &Id| Some(here.channels.get(id)?.name.clone());
        let person = |bytes: &[u8]| Some(self.name(view, both, &key(bytes)?));
        let did = match change {
            _ if both.another_has_the_key(&entry.author) => {
                "is somebody else by the server's state".to_owned()
            }
            Change::CreateChannel(_) => format!("made the channel {}", channel(at)?),
            Change::CreateCategory(_) => {
                format!("made the category {}", here.categories.get(at)?.name)
            }
            Change::CreateRole(_) => format!("made the role {}", here.roles.get(at)?.name),
            Change::Join(_) => "joined".to_owned(),
            Change::EditChannel(e) => format!("changed the channel {}", channel(&e.channel)?),
            Change::SetMemberRoles(s) => {
                format!("changed the roles of {}", person(&s.member)?)
            }
            Change::Unban(u) => format!("unbanned {}", person(&u.member)?),
            _ => return None,
        };
        Some(first(&format!(
            "{} {did}",
            self.name(view, both, &entry.author)
        )))
    }
}

/// [`lines`] as they are shown, and the things each says.
fn lines_and_marks(
    items: &[Item],
    names: impl Fn(u8) -> usize,
) -> (Vec<MissingChange>, HashMap<String, Vec<u64>>) {
    let mut marks: HashMap<String, Vec<u64>> = HashMap::new();
    let mut shown = Vec::new();
    for (_, line, alike) in lines_of(items, names) {
        let all = alike.iter().map(|item| item.missing.mark()).collect();
        marks.insert(line.id.clone(), all);
        shown.push(line);
    }
    (shown, marks)
}

pub(super) fn deletes(signed: &Signed) -> Option<(Id, u64)> {
    deleted_by(&open_entry(signed).ok()?.0.change?)
}

fn removes(member: Option<PublicKey>) -> Change {
    Change::Kick(pb::Kick {
        member: member.map_or_else(Vec::new, |key| key.to_vec()),
        ..Default::default()
    })
}

impl Both<'_> {
    /// Whether the member `there` has the recovery key they had where the two
    /// part, so that the one they changed it to can follow it.
    fn recovery_as_before(&self, there: Option<PublicKey>) -> bool {
        let of = |c: &Community, key: &PublicKey| {
            let member = c.members.get(key)?;
            Some(member.identity.recovery())
        };
        there.is_some_and(|there| {
            let before = self.base.key_here(&there, self.theirs);
            let before = before.and_then(|key| of(self.base, &key));
            before.is_some() && before == of(self.theirs, &there)
        })
    }

    fn same_person(&self, a: &PublicKey, b: &PublicKey) -> bool {
        a == b
            || (self.ours.key_here(a, self.theirs).is_some()
                && self.ours.key_here(a, self.theirs) == self.ours.key_here(b, self.theirs))
            || (self.theirs.key_here(a, self.ours).is_some()
                && self.theirs.key_here(a, self.ours) == self.theirs.key_here(b, self.ours))
    }

    /// Whether `entry` did `what`, so that it is told by whom: the newest
    /// that did is.
    fn did(&self, entry: &Entry, what: &Lacked) -> bool {
        use pb::set_overwrite::{Subject as Whose, Target};
        let Some(change) = &entry.change else {
            return false;
        };
        let about = |bytes: &[u8], who: &PublicKey| {
            key(bytes).is_some_and(|key| self.same_person(&key, who))
        };
        let own = |who: &PublicKey| self.same_person(&entry.author, who);
        let set = |is: &dyn Fn(&pb::SetCommunity) -> bool| match change {
            Change::SetCommunity(s) => is(s),
            _ => false,
        };
        let whose = |o: &pb::SetOverwrite, subject: &Subject| match (&o.subject, subject) {
            (Some(Whose::Role(a)), Subject::Role(b)) => a == b,
            (Some(Whose::Member(a)), Subject::Member(b)) => about(a, b),
            _ => false,
        };
        match (what, change) {
            (Lacked::Banned(who) | Lacked::BannedOut(who), Change::Ban(b)) => about(&b.member, who),
            (Lacked::Removed(who), Change::Kick(k)) => about(&k.member, who),
            (Lacked::Removed(who), Change::RemoveBot(b)) => about(&b.bot, who),
            (Lacked::TimedOut(who), Change::Timeout(t)) => about(&t.member, who) && !t.approve,
            (Lacked::Left(who), Change::Leave(_))
            | (Lacked::Keys(who, _), Change::RotateIdentity(_))
            | (Lacked::Recovery(who), Change::ChangeRecovery(_))
            | (Lacked::Devices(who), Change::UpdateIdentity(_)) => own(who),
            (Lacked::Owner, Change::TakeOver(_)) => true,
            (Lacked::Roles(who), Change::SetMemberRoles(s)) => about(&s.member, who),
            (Lacked::Grants(who), Change::EditBot(b)) => about(&b.bot, who),
            (Lacked::RoleDeleted(id), Change::DeleteRole(r)) => r.role == *id,
            (Lacked::Role(id), Change::EditRole(r)) => r.role == *id && r.permissions.is_some(),
            (Lacked::RoleOrder, Change::MoveRole(_)) => true,
            (Lacked::InChannel(id, who), Change::SetOverwrite(o)) => {
                o.target == Some(Target::Channel(*id)) && whose(o, who)
            }
            (Lacked::InCategory(id, who), Change::SetOverwrite(o)) => {
                o.target == Some(Target::Category(*id)) && whose(o, who)
            }
            (Lacked::InChannel(id, _), Change::EditChannel(e)) => e.channel == *id,
            (Lacked::Offer(_), _) => set(&|s| s.offer_to.is_some()),
            (Lacked::Invite(hash), Change::RevokeInvite(i)) => i.code_hash == hash,
            (Lacked::Joining, _) => set(&|s| s.join_policy.is_some()),
            (Lacked::Verification, _) => set(&|s| s.verification_level.is_some()),
            (Lacked::Automod, _) => set(&|s| s.automod.is_some()),
            (Lacked::Retention, _) => set(&|s| s.retention_days.is_some()),
            (Lacked::Timer, _) => set(&|s| s.message_timer_seconds.is_some()),
            (Lacked::Channel(id), Change::DeleteChannel(d)) => d.channel == *id,
            _ => false,
        }
    }

    /// Whether what `entry` gave or made is so there, or what it took is told
    /// by the states compared (`lacks`, or that nothing of it is missing).
    fn is_so_there(&self, entry: &Entry, lacks: &[Lack]) -> bool {
        use pb::set_overwrite::Target;
        let Some(change) = &entry.change else {
            return false;
        };
        let (ours, theirs) = (self.ours, self.theirs);
        // Whose key it is there isn't who it was here.
        if self.another_has_the_key(&entry.author) {
            return false;
        }
        // Of a member both have; gone from either is for the people compared.
        let member = |bytes: &[u8], same: &dyn Fn(&Member, &Member) -> bool| {
            let Some(key) = key(bytes) else {
                return false;
            };
            let here = ours.key_here(&key, theirs).map(|key| &ours.members[&key]);
            let there = theirs.key_here(&key, ours).map(|key| &theirs.members[&key]);
            match (here, there) {
                (Some(here), Some(there)) => same(here, there),
                _ => true,
            }
        };
        // Taken here, it is listed already.
        let listed = |is: &dyn Fn(&Lacked) -> bool| lacks.iter().any(|lack| is(&lack.what));
        let may = |id: &Id| match (ours.roles.get(id), theirs.roles.get(id)) {
            (Some(here), Some(there)) => here.permissions.minus(there.permissions).is_empty(),
            _ => true,
        };
        let known = |m: &Member| -> BTreeSet<Id> {
            let all = [self.base, ours, theirs];
            let both = |id: &Id| all.iter().all(|c| c.roles.contains_key(id));
            m.roles.iter().copied().filter(both).collect()
        };
        let channel = |id: &Id| match (ours.channels.get(id), theirs.channels.get(id)) {
            (Some(a), Some(b)) => {
                let of = |c: &moose_core::community::Channel| {
                    (
                        c.category,
                        c.synced,
                        c.slowmode_seconds,
                        c.overwrites.clone(),
                    )
                };
                of(a) == of(b)
            }
            _ => true,
        };
        match change {
            // Told by the people compared.
            Change::Leave(_)
            | Change::Kick(_)
            | Change::Ban(_)
            | Change::RemoveBot(_)
            | Change::RotateIdentity(_)
            | Change::ChangeRecovery(_)
            // A device added is listed again by its own app.
            | Change::UpdateIdentity(_)
            // So does it bind its key again.
            | Change::BindIdentity(_)
            // By the ways in.
            | Change::RevokeInvite(_)
            // Only in older logs, and taking nothing.
            | Change::CreateWebhook(_)
            | Change::DeleteWebhook(_)
            | Change::RotateWebhook(_)
            | Change::DeleteChannel(_)
            // By the rights.
            | Change::DeleteRole(_)
            | Change::MoveRole(_)
            | Change::TakeOver(_)
            // Stated again by whoever starts over now.
            | Change::NewBeginning(_)
            // By themselves.
            | Change::DeleteMessage(_)
            // Names and places alone.
            | Change::SetNickname(_)
            | Change::EditCategory(_)
            // The first entry, which both hold.
            | Change::Found(_) => true,
            Change::EditRole(r) => may(&r.role),
            Change::SetMemberRoles(s) => {
                member(&s.member, &|here, there| known(here).is_subset(&known(there)))
            }
            Change::SetOverwrite(o) => match &o.target {
                Some(Target::Channel(id)) => {
                    channel(id) || listed(&|l| matches!(l, Lacked::InChannel(at, _) if at == id))
                }
                Some(Target::Category(id)) => {
                    let of = |c: &Community| c.categories.get(id).map(|c| c.overwrites.clone());
                    of(ours) == of(theirs)
                        || of(ours).is_none()
                        || of(theirs).is_none()
                        || listed(&|l| matches!(l, Lacked::InCategory(at, _) if at == id))
                }
                None => false,
            },
            Change::EditChannel(e) => {
                let looks = e.category.is_none()
                    && e.synced_with_category.is_none()
                    && e.slowmode_seconds.is_none();
                looks || channel(&e.channel)
            }
            Change::DeleteCategory(d) => {
                !(self.base.categories.contains_key(&d.category)
                    && theirs.categories.contains_key(&d.category))
            }
            Change::Timeout(t) => {
                member(&t.member, &|here, there| {
                    let over = |m: &Member| m.timeout_until <= self.now();
                    (here.approved, over(here)) == (there.approved, over(there))
                }) || listed(&|l| {
                    matches!(l, Lacked::TimedOut(who)
                        if key(&t.member).is_some_and(|key| self.same_person(&key, who)))
                })
            }
            Change::CreateChannel(_) => ours.channels.get(&entry.at).is_none_or(|_| {
                let made = &self.here.channels[&entry.at];
                let same = |o: &moose_core::community::Channel| {
                    (&o.name, o.kind) == (&made.name, made.kind)
                };
                self.there.channels.values().any(same)
            }),
            Change::CreateCategory(_) => self.here.categories.get(&entry.at).is_none_or(|made| {
                let mut all = self.there.categories.values();
                all.any(|o| o.name == made.name)
            }),
            Change::CreateRole(_) => self.here.roles.get(&entry.at).is_none_or(|made| {
                let mut all = self.there.roles.values();
                all.any(|o| o.name == made.name)
            }),
            // Whoever made it is told, and makes another.
            Change::CreateInvite(_) => true,
            Change::Join(_) => {
                !ours.has_person(&entry.author, theirs) || theirs.knew_person(&entry.author, ours)
            }
            Change::Unban(u) => key(&u.member).is_some_and(|key| {
                ours.bans.contains_key(&key) || !theirs.bans.contains_key(&key)
            }),
            Change::AddBot(_) | Change::EditBot(_) => {
                let here = ours.members.iter().filter_map(|(key, m)| Some((key, m.bot.as_ref()?)));
                { here }.all(|(key, bot)| match theirs.members.get(key) {
                    Some(there) => there.bot.as_ref().is_some_and(|there| {
                        bot.grants.iter().all(|(id, may)| {
                            let given = there.grants.get(id).copied().unwrap_or_default();
                            may.minus(given).is_empty() || !theirs.channels.contains_key(id)
                        })
                    }),
                    None => theirs.been_members.contains(key),
                })
            }
            // No log takes one.
            Change::HubMove(_) | Change::ReplicaSet(_) | Change::LostBranch(_) => true,
            Change::SetCommunity(s) => self.set_there(s, lacks),
        }
    }

    /// Whether the log there bound the member key `who` to another person than
    /// the one here did.
    fn another_has_the_key(&self, who: &PublicKey) -> bool {
        let there = self.theirs.bound.get(who);
        there.is_some_and(|there| self.ours.bound.get(who).is_some_and(|here| here != there))
    }

    fn now(&self) -> u64 {
        self.ours.head_time.max(self.theirs.head_time)
    }

    fn set_there(&self, s: &pb::SetCommunity, lacks: &[Lack]) -> bool {
        let (ours, theirs) = (self.ours, self.theirs);
        let listed = |is: &dyn Fn(&Lacked) -> bool| lacks.iter().any(|lack| is(&lack.what));
        let one = |set: bool, same: bool, what: Lacked| !set || same || listed(&|l| *l == what);
        one(
            s.join_policy.is_some(),
            ours.join_policy == theirs.join_policy,
            Lacked::Joining,
        ) && one(
            s.verification_level.is_some(),
            ours.verification == theirs.verification,
            Lacked::Verification,
        ) && one(
            s.automod.is_some(),
            ours.automod == theirs.automod,
            Lacked::Automod,
        ) && one(
            s.retention_days.is_some(),
            ours.retention_days == theirs.retention_days,
            Lacked::Retention,
        ) && one(
            s.message_timer_seconds.is_some(),
            ours.message_timer == theirs.message_timer,
            Lacked::Timer,
        ) && (s.offer_to.is_none()
            || ours.offered_to == theirs.offered_to
            || listed(&|l| matches!(l, Lacked::Offer(_) | Lacked::Owner)))
    }
}

#[cfg(test)]
mod tests {
    use moose_core::community::{beginning, invite_code_hash};
    use moose_core::identity::{RecoveryKey, sign_recovery_change, sign_rotation};
    use moose_core::keys::SigningKey;
    use moose_proto::v1::ErrorCode;
    use moose_proto::v1::client_frame::Request;
    use moose_proto::v1::response::Result as Reply;

    use super::*;
    use crate::names::names_keys::document_for;
    use crate::names::names_keys::{Read, channel};
    use crate::signing::{first_certificate, listing, sign_entry, updates};
    use crate::{Event, Pending};

    const A: Permissions = Permissions::SEND_MESSAGES;
    const B: Permissions = Permissions::ATTACH_FILES;
    const C: Permissions = Permissions::EMBED_LINKS;

    /// The server's record from where the two part on.
    struct There {
        after: u64,
        state: Community,
        entries: Vec<Signed>,
    }

    impl There {
        fn at(r: &Read) -> Self {
            There {
                after: r.log().head_sequence,
                state: r.log().clone(),
                entries: Vec::new(),
            }
        }

        fn write(&mut self, by: &SigningKey, change: Change) -> Signed {
            let c = &self.state;
            let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
            let entry = sign_entry(by, next, head, c.head_time, change);
            self.state.apply(&entry).unwrap();
            self.entries.push(entry.clone());
            entry
        }

        /// This device reads it; whether it follows it.
        fn is_read(&self, r: &mut Read) -> bool {
            (r.e.restoring.parted, r.e.restoring.split) = (None, None);
            r.e.found_to_differ();
            r.e.restoring.split = None;
            r.e.reads_on(self.after, self.entries.clone());
            r.log().head_hash == self.state.head_hash
        }
    }

    fn lacks(r: &Read) -> WentOn {
        r.e.went_on().unwrap()
    }

    /// The lines ticked unless the person wants otherwise.
    fn ticked(is: &WentOn) -> Vec<String> {
        let ticked = { is.missing.iter() }.filter(|m| m.again == Again::Here && !m.by_right);
        ticked.map(|m| m.id.clone()).collect()
    }

    /// The person starts over and wants the lines `done`, and the server takes
    /// each step. What was done again or undone, before they said that the log
    /// counts.
    fn starts(r: &mut Read, there: &mut There, done: &[String]) -> Vec<Change> {
        let id = lacks(r).id;
        assert!(r.e.start_over(&id, done), "{:?}", lacks(r));
        let (mut made, mut said) = (Vec::new(), false);
        while let Some(change) = a_step(r, there) {
            match change {
                Change::NewBeginning(_) => said = true,
                change => {
                    assert!(!said, "what says that it counts comes last");
                    made.push(change);
                }
            }
        }
        assert!(said, "{made:?} {:?}", r.e.events());
        made
    }

    /// The server takes the next step, if there is one.
    fn a_step(r: &mut Read, there: &mut There) -> Option<Change> {
        // The connection takes so many requests a second.
        r.e.tick(r.e.now_ms() + 2_000);
        let mut asked = r.requests().into_iter();
        let entry = asked.find_map(|(_, request)| match request {
            Request::SubmitEntry(s) => s.entry,
            _ => None,
        })?;
        there.state.apply(&entry).unwrap();
        there.entries.push(entry.clone());
        r.answer(
            |p| matches!(p, Pending::StartOver),
            Reply::EntryAccepted(pb::EntryAccepted::default()),
        );
        open_entry(&entry).unwrap().0.change
    }

    /// The server's log is read once more; whether this device follows it.
    fn follows(r: &mut Read, there: &There) -> bool {
        r.e.restoring.split = None;
        r.e.reads_on(there.after, there.entries.clone());
        r.log().head_hash == there.state.head_hash
    }

    /// The person wants what is ticked, and starts over: what this device did
    /// before it followed.
    fn starts_over(r: &mut Read, there: &mut There) -> Vec<Change> {
        let done = ticked(&lacks(r));
        let made = starts(r, there, &done);
        assert!(follows(r, there));
        assert!(r.e.went_on().is_none());
        made
    }

    fn asked(r: &Read) -> Vec<Change> {
        r.e.changes().iter().map(|a| a.change.clone()).collect()
    }

    fn kick(who: PublicKey) -> Change {
        removes(Some(who))
    }

    fn of(who: &SigningKey, roles: &[Id]) -> Change {
        Change::SetMemberRoles(pb::SetMemberRoles {
            member: who.public().to_vec(),
            roles: roles.to_vec(),
        })
    }

    fn makes_role(name: &str, may: Permissions) -> Change {
        Change::CreateRole(pb::CreateRole {
            name: name.into(),
            permissions: may.0,
            ..Default::default()
        })
    }

    fn edits(role: u64, may: Permissions) -> Change {
        Change::EditRole(pb::EditRole {
            role,
            permissions: Some(may.0),
            ..Default::default()
        })
    }

    fn overwrites(
        target: pb::set_overwrite::Target,
        role: u64,
        allow: Permissions,
        deny: Permissions,
    ) -> Change {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(target),
            subject: Some(pb::set_overwrite::Subject::Role(role)),
            allow: allow.0,
            deny: deny.0,
        })
    }

    /// Each kind of change that takes rights, lost by a server put back to an
    /// older state that gave something else since: it is named, and made
    /// again without taking what was given.
    #[test]
    fn rights_taken_before_a_restore_are_named_and_taken_again_and_nothing_else() {
        use pb::set_overwrite::Target;
        for case in [
            "a role's permissions",
            "twice of one role",
            "given back",
            "a role",
            "a role given more since",
            "a member's role",
            "in a channel",
            "in a category",
            "somebody else's",
        ] {
            let mut r = Read::owned();
            let by = r.owner_key();
            let (eve, dave) = (SigningKey::generate(), SigningKey::generate());
            r.admit(&eve);
            r.admit(&dave);
            let mut makes = |change| {
                r.write(&by, change, None);
                r.log().head_sequence
            };
            let extra = makes(makes_role("extra", Permissions::NONE));
            let admins = makes(makes_role("admins", Permissions::ALL));
            let role = makes(makes_role("helpers", A.union(B)));
            let category = makes(Change::CreateCategory(pb::CreateCategory {
                name: "all".into(),
                ..Default::default()
            }));
            let inside = makes(Change::CreateChannel(pb::CreateChannel {
                name: "inside".into(),
                category,
                ..Default::default()
            }));
            makes(of(&dave, &[role]));
            makes(of(&eve, &[admins]));
            let deletes = Change::DeleteRole(pb::DeleteRole { role });
            let (here, all) = (Target::Channel(r.channel), Target::Category(category));
            let none = Permissions::NONE;
            let other = channel("other");
            let (lost, since, again) = match case {
                "a role's permissions" | "somebody else's" => (
                    vec![edits(role, B)],
                    edits(role, A.union(B).union(C)),
                    Some(edits(role, B.union(C))),
                ),
                "twice of one role" => (
                    vec![edits(role, B), edits(role, none)],
                    edits(role, A.union(B).union(C)),
                    Some(edits(role, C)),
                ),
                "given back" => (vec![edits(role, B), edits(role, A.union(B))], other, None),
                "a role" => (vec![deletes.clone()], other, Some(deletes)),
                "a role given more since" => (
                    vec![deletes],
                    edits(role, A.union(B).union(C)),
                    Some(edits(role, C)),
                ),
                "a member's role" => (
                    vec![of(&dave, &[])],
                    of(&dave, &[role, extra]),
                    Some(of(&dave, &[extra])),
                ),
                "in a channel" => (
                    vec![overwrites(here, role, none, A)],
                    overwrites(here, role, C, none),
                    Some(overwrites(here, role, C, A)),
                ),
                _ => (
                    vec![overwrites(all, role, none, A)],
                    overwrites(all, role, C, none),
                    Some(overwrites(all, role, C, A)),
                ),
            };
            assert!(r.log().channels[&inside].synced);
            let mut there = There::at(&r);
            let whose = if case == "somebody else's" { &eve } else { &by };
            for change in &lost {
                r.write(whose, change.clone(), None);
            }
            there.write(&by, since);
            let followed = there.is_read(&mut r);
            assert_eq!(followed, again.is_none(), "{case}");
            if again.is_some() {
                let is = lacks(&r);
                let missing: Vec<_> = is.missing.iter().filter(|m| !m.by_right).collect();
                assert_eq!((missing.len(), is.others), (1, 0), "{case} {is:?}");
                assert_eq!(missing[0].again, Again::Here, "{case}");
                let made = starts_over(&mut r, &mut there);
                assert_eq!(made, Vec::from_iter(again), "{case}");
            }
            assert_eq!(r.log().head_hash, there.state.head_hash, "{case}");
            assert!(asked(&r).is_empty(), "{case}");
        }
    }

    /// Nobody is asked where the server lacks only names, looks and new invites. Every other kind of change asks.
    #[test]
    fn only_what_takes_nothing_and_decides_nothing_is_passed_over() {
        let community = |set| Change::SetCommunity(set);
        for (what, asks) in [
            ("a name", false),
            ("a look", false),
            ("a channel's name", false),
            ("another's invite", false),
            ("own invite", false),
            ("a new role", true),
            ("a new channel", true),
            ("a role given", true),
            ("somebody joined", true),
            ("somebody unbanned", true),
            ("a removal", true),
            ("a deletion", true),
            ("a deletion by its author", true),
        ] {
            let mut r = Read::owned();
            let by = r.owner_key();
            let [eve, dave, bea] = [(); 3].map(|()| SigningKey::generate());
            r.admit(&eve);
            r.write(&by, makes_role("admins", Permissions::ALL), None);
            let admins = r.log().head_sequence;
            r.write(&by, of(&eve, &[admins]), None);
            r.write(&by, makes_role("free", Permissions::NONE), None);
            let free = r.log().head_sequence;
            let ban = Change::Ban(pb::Ban {
                member: dave.public().to_vec(),
                ..Default::default()
            });
            r.write(&by, ban, None);
            let invite = |code: &[u8]| {
                Change::CreateInvite(pb::CreateInvite {
                    code_hash: invite_code_hash(code).to_vec(),
                    ..Default::default()
                })
            };
            r.write(&by, invite(b"open"), None);
            let mut there = There::at(&r);
            let (who, change) = match what {
                "a name" => (
                    &eve,
                    Change::SetNickname(pb::SetNickname {
                        member: eve.public().to_vec(),
                        nickname: "Eve".into(),
                        ..Default::default()
                    }),
                ),
                "a look" => (
                    &eve,
                    community(pb::SetCommunity {
                        icon: Some(vec![1; 32]),
                        ..Default::default()
                    }),
                ),
                "a channel's name" => (
                    &eve,
                    Change::EditChannel(pb::EditChannel {
                        channel: r.channel,
                        name: Some("talk".into()),
                        ..Default::default()
                    }),
                ),
                "another's invite" => (&eve, invite(b"new")),
                "own invite" => (&by, invite(b"new")),
                "a new role" => (&eve, makes_role("new", Permissions::NONE)),
                "a new channel" => (&eve, channel("new")),
                "a role given" => (&by, of(&eve, &[admins, free])),
                "somebody joined" => (
                    &bea,
                    Change::Join(pb::Join {
                        invite_code: b"open".to_vec(),
                        identity_document: Some(document_for(&r.e, &bea)),
                        ..Default::default()
                    }),
                ),
                "somebody unbanned" => (
                    &eve,
                    Change::Unban(pb::Unban {
                        member: dave.public().to_vec(),
                    }),
                ),
                "a removal" => (&by, kick(eve.public())),
                _ => (
                    if what == "a deletion" { &eve } else { &by },
                    Change::DeleteMessage(pb::DeleteMessage {
                        channel: r.channel,
                        message_id: 5u64.to_be_bytes().to_vec(),
                    }),
                ),
            };
            if what == "a copy" {
                for code in [&b"open"[..], eve.public().as_bytes()] {
                    let open = Change::RevokeInvite(pb::RevokeInvite {
                        code_hash: invite_code_hash(code).to_vec(),
                    });
                    r.write(&by, open, None);
                }
                there = There::at(&r);
            }
            r.write(who, change, None);
            there.write(&by, channel("meanwhile"));
            assert_eq!(!there.is_read(&mut r), asks, "{what}");
            if asks {
                let is = lacks(&r);
                assert_eq!(is.decides, Decides::You, "{what}");
                assert_eq!(is.missing.len() + is.others, 1, "{what} {is:?}");
            }
        }
    }

    /// Where the server lacks more by the time the person has started over, it is
    /// done again as well, and where it lacks less, no more than is missing.
    #[test]
    fn what_goes_on_there_while_somebody_starts_over_is_seen_to() {
        for more in [false, true] {
            let mut r = Read::owned();
            let by = r.owner_key();
            let (eve, dave) = (SigningKey::generate(), SigningKey::generate());
            r.admit(&eve);
            r.admit(&dave);
            r.write(&by, makes_role("helpers", A.union(B)), None);
            let role = r.log().head_sequence;
            r.write(&by, makes_role("others", B), None);
            let others = r.log().head_sequence;
            let mut there = There::at(&r);
            r.write(&by, kick(eve.public()), None);
            r.write(&by, edits(role, B), None);
            r.write(&by, edits(others, Permissions::NONE), None);
            // It has the last of these already.
            there.write(&by, edits(others, Permissions::NONE));
            assert!(!there.is_read(&mut r));
            let is = lacks(&r);
            let named = is.missing.iter().filter(|m| !m.by_right);
            assert_eq!(named.map(|m| m.count).sum::<usize>(), 2);
            assert!(r.e.start_over(&is.id, &ticked(&is)));
            // Somebody is faster than the first step.
            let asked = r.requests();
            let steps = asked
                .iter()
                .filter(|(_, r)| matches!(r, Request::SubmitEntry(_)));
            assert_eq!(steps.count(), 1);
            match more {
                true => there.write(&by, edits(others, B)),
                false => there.write(&by, kick(eve.public())),
            };
            let stale = pb::Error {
                code: ErrorCode::StaleHead as i32,
                ..Default::default()
            };
            r.answer(|p| matches!(p, Pending::StartOver), Reply::Error(stale));
            assert!(!follows(&mut r, &there), "nobody said so yet");
            let mut made: Vec<Change> = std::iter::from_fn(|| a_step(&mut r, &mut there)).collect();
            assert!(matches!(made.pop(), Some(Change::NewBeginning(_))));
            let expected = match more {
                true => vec![
                    kick(eve.public()),
                    edits(role, B),
                    edits(others, Permissions::NONE),
                ],
                false => vec![edits(role, B)],
            };
            assert_eq!(made.len(), expected.len(), "{made:?}");
            assert!(expected.iter().all(|e| made.contains(e)), "{made:?}");
            assert!(follows(&mut r, &there));
        }
    }

    /// What the person leaves out stays as it is there, and what somebody did
    /// who may is undone where they want it.
    #[test]
    fn only_what_the_person_ticks_is_done() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let [eve, dave, bea] = [(); 3].map(|()| SigningKey::generate());
        r.admit(&eve);
        r.admit(&dave);
        let mut there = There::at(&r);
        r.write(&by, kick(eve.public()), None);
        r.write(
            &by,
            Change::Ban(pb::Ban {
                member: dave.public().to_vec(),
                ..Default::default()
            }),
            None,
        );
        there.write(&by, invites(b"bea"));
        there.write(&bea, joins(&bea, b"bea"));
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        let line = |text: &str| {
            let found = is.missing.iter().find(|m| m.text.contains(text));
            found.unwrap_or_else(|| panic!("{text}: {is:?}"))
        };
        assert!(is.missing[0].is_in);
        assert!(!line("removed").by_right && !line("banned").by_right);
        let joined = line(" joined");
        assert!(joined.by_right && joined.again == Again::Here);
        let done = [line("banned").id.clone(), joined.id.clone()];
        let made = starts(&mut r, &mut there, &done);
        assert!(follows(&mut r, &there));
        assert_eq!(made.len(), 2, "{made:?}");
        let c = r.log();
        assert!(c.bans.contains_key(&dave.public()));
        assert!(c.is_member(&eve.public()) && !c.is_member(&bea.public()));
    }

    /// An app that was closed half way goes on where it was, with what the
    /// person chose.
    #[test]
    fn an_app_closed_half_way_goes_on() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let [eve, dave, ada] = [(); 3].map(|()| SigningKey::generate());
        for (one, name) in [(&eve, "Eve"), (&dave, "Dave"), (&ada, "Ada")] {
            comes_as(&mut r, one, name);
        }
        r.write(&by, makes_role("helpers", A), None);
        r.write(&by, of(&dave, &[r.log().head_sequence]), None);
        let mut there = There::at(&r);
        let ban = pb::Ban {
            member: ada.public().to_vec(),
            ..Default::default()
        };
        r.write(&by, kick(eve.public()), None);
        r.write(&by, Change::Ban(ban), None);
        r.write(&by, of(&dave, &[]), None);
        there.write(&by, channel("meanwhile"));
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        let ban = is.missing.iter().find(|m| m.text.contains("banned"));
        assert!(r.e.start_over(&is.id, &[ban.unwrap().id.clone()]));
        let first = a_step(&mut r, &mut there);
        assert!(matches!(first, Some(Change::Ban(_))), "{first:?}");
        // As the app starts again: what it kept, and nothing that is under way.
        let kept = r.e.restoring.starting.as_ref().unwrap().saved();
        let kept = crate::restoring::starting::Starting::of(kept).unwrap();
        (r.e.restoring.starting, r.e.restoring.parted) = (Some(kept), None);
        r.requests();
        assert!(!follows(&mut r, &there));
        assert!(lacks(&r).starting);
        let next = a_step(&mut r, &mut there);
        assert!(matches!(next, Some(Change::NewBeginning(_))), "{next:?}");
        assert!(follows(&mut r, &there));
        assert!(r.e.restoring.starting.is_none());
        assert!(r.log().is_member(&eve.public()), "they left that as it is");
    }

    /// The server went back to before this device was added to the owner's
    /// account: its document goes first, as the log takes nothing else of it.
    #[test]
    fn a_device_the_log_no_longer_lists_puts_its_document_there_first() {
        let mut r = Read::owned();
        let (by, mine) = (r.owner_key(), r.e.keys().device.public());
        let eve = SigningKey::generate();
        r.admit(&eve);
        let phone = SigningKey::generate().public();
        let without = listing(&r.e, 2, &[phone], &[]);
        r.write(&by, updates(without), None);
        let mut there = There::at(&r);
        let with = listing(&r.e, 3, &[phone, mine], &[]);
        r.e.keys_mut().document = with.clone();
        r.write(&by, updates(with.clone()), None);
        r.write(&by, kick(eve.public()), None);
        let other = Change::SetNickname(pb::SetNickname {
            member: eve.public().to_vec(),
            nickname: "still here".into(),
            ..Default::default()
        });
        there.write(&eve, other);
        assert!(!there.is_read(&mut r));
        let made = starts_over(&mut r, &mut there);
        assert_eq!(made, [updates(with), kick(eve.public())]);
    }

    /// Only whoever owns the community is shown what is missing and can start
    /// over; a member's app follows once they did, and not before.
    #[test]
    fn a_member_waits_for_the_owner_and_then_follows() {
        let mut r = Read::joined();
        let by = r.owner_key();
        let [eve, mallory] = [(); 2].map(|()| SigningKey::generate());
        comes_as(&mut r, &eve, "Eve");
        with_mallory(&mut r, &mallory);
        let mut there = There::at(&r);
        r.write(&by, kick(eve.public()), None);
        there.write(&by, channel("meanwhile"));
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        assert!(matches!(is.decides, Decides::Owner(_)), "{is:?}");
        assert!(is.missing.is_empty() && is.readable);
        assert!(!r.e.start_over(&is.id, &[]), "it isn't theirs to say");
        let all = r.e.log()[usize::try_from(there.after).unwrap() + 1..].to_vec();
        let says = |there: &mut There, who: &SigningKey, known: &[Signed]| {
            for said in beginning::beginnings(there.after, known) {
                let (next, head) = (there.state.head_sequence + 1, Some(there.state.head_hash));
                let at = there.state.head_time;
                let entry = sign_entry(who, next, head, at, Change::NewBeginning(said));
                there.state.apply(&entry)?;
                there.entries.push(entry);
            }
            Ok::<(), moose_core::community::EntryError>(())
        };
        // Nobody else can, administrator or not: no log takes it.
        assert!(says(&mut there, &mallory, &all).is_err());
        assert!(!there.is_read(&mut r));
        // The owner, without knowing what this app does.
        let mut less = There::at(&r);
        less.write(&by, channel("another"));
        says(&mut there, &by, &less.entries).unwrap();
        assert!(!there.is_read(&mut r));
        assert!(lacks(&r).knew_less);
        says(&mut there, &by, &all).unwrap();
        r.e.events_mut().clear();
        assert!(there.is_read(&mut r));
        assert!(r.log().is_member(&eve.public()));
        let told = r.e.events().iter().any(|e| {
            matches!(e, Event::ChangeLost { message }
                if message.contains("removed Eve") && message.contains("no longer counts"))
        });
        assert!(told, "{:?}", r.e.events());
    }

    /// The community was handed to this person in what the server lost, or
    /// offered to them before and taken over in it: they can start over, and
    /// own it there then.
    #[test]
    fn whoever_became_the_owner_in_what_was_lost_starts_over() {
        for offered_before in [false, true] {
            let recovery = RecoveryKey::generate();
            let mut ada = Read::owned_with(&recovery);
            let by = ada.owner_key();
            let mut r = ada.beside(crate::engine::tests::engine_of(&RecoveryKey::generate()));
            for entry in ada.e.log() {
                r.e.take_entry(entry);
            }
            let me = SigningKey::from_seed(&r.e.keys().identity.to_seed());
            let eve = SigningKey::generate();
            let both = |ada: &mut Read, r: &mut Read, who: &SigningKey, change: Change| {
                ada.write(who, change, None);
                let entry = ada.e.log().last().unwrap().clone();
                r.e.take_entry(&entry);
            };
            both(&mut ada, &mut r, &by, invites(b"me"));
            let join = Change::Join(pb::Join {
                invite_code: b"me".to_vec(),
                identity_document: Some(document_for(&r.e, &me)),
                ..Default::default()
            });
            both(&mut ada, &mut r, &me, join);
            both(&mut ada, &mut r, &by, invites(b"eve"));
            both(&mut ada, &mut r, &eve, joins(&eve, b"eve"));
            r.e.set_member(true);
            r.e.set_signed_in(true);
            let mut there = There::at(&r);
            let offer = ada.log().offer(&recovery, &me.public()).unwrap();
            both(&mut ada, &mut r, &by, Change::SetCommunity(offer));
            if offered_before {
                there = There::at(&r);
            }
            let from = by.public().to_vec();
            both(
                &mut ada,
                &mut r,
                &me,
                Change::TakeOver(pb::TakeOver { from }),
            );
            assert_eq!(r.log().owner, me.public());
            both(&mut ada, &mut r, &me, kick(eve.public()));
            there.write(
                &eve,
                Change::SetNickname(pb::SetNickname {
                    member: eve.public().to_vec(),
                    nickname: "still here".into(),
                    ..Default::default()
                }),
            );
            assert!(!there.is_read(&mut r));
            let is = lacks(&r);
            assert_eq!(is.decides, Decides::You, "{is:?}");
            let owner = is.missing.iter().find(|m| m.text == "You became the owner");
            assert_eq!(owner.unwrap().again, Again::Itself);
            let id = is.id.clone();
            assert!(r.e.start_over(&id, &ticked(&is)));
            let first = a_step(&mut r, &mut there);
            match offered_before {
                true => assert!(matches!(first, Some(Change::TakeOver(_))), "{first:?}"),
                false => assert!(
                    matches!(&first, Some(Change::NewBeginning(b)) if b.owner_since.is_some()),
                    "{first:?}"
                ),
            }
            assert_eq!(there.state.owner, me.public());
            // That alone says nothing of what the log lacks.
            assert!(!there.is_read(&mut ada));
            assert!(!follows(&mut r, &there));
            let rest: Vec<Change> = std::iter::from_fn(|| a_step(&mut r, &mut there)).collect();
            assert_eq!(rest[0], kick(eve.public()), "{rest:?}");
            assert!(follows(&mut r, &there));
            // And whoever owned it before follows them.
            assert!(there.is_read(&mut ada));
        }
    }

    /// The server didn't answer, or takes long: it is asked again, and the
    /// person is never told to join anew for that.
    #[test]
    fn a_log_that_could_not_be_had_is_asked_for_again() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let eve = SigningKey::generate();
        r.admit(&eve);
        r.write(&by, kick(eve.public()), None);
        r.e.found_to_differ();
        assert!(r.e.restoring.split.is_some());
        let looks = |r: &Read| {
            let is = r.e.went_on();
            is.is_none_or(|is| is.looking && !is.readable)
        };
        // Longer than the person is left without a word.
        let later = r.e.now_ms() + crate::restoring::split::LOOKS_MS;
        r.e.tick(later);
        assert!(r.e.went_on().is_some() && looks(&r));
        let shown = r.e.went_on().unwrap_or_default();
        assert!(!r.e.start_over(&shown.id, &[]));
        for _ in 0..3 {
            r.e.split_read(None);
            assert!(r.e.restoring.split.is_none() && looks(&r));
            let at = r.e.restoring_wakeup().unwrap();
            r.e.tick(at);
            assert!(r.e.restoring.split.is_some(), "asked again");
        }
        // What can't be followed is another matter.
        r.e.cannot_read_split();
        let is = r.e.went_on().unwrap();
        assert!(!is.looking && !is.readable);
    }

    /// Whom it is about is named, whichever record has them.
    #[test]
    fn who_counts_there_by_other_keys_is_named_and_removed_by_those() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let (cara, recovery) = (SigningKey::generate(), RecoveryKey::generate());
        let document = |key: &SigningKey, version| known_by(key, &recovery, version);
        let code = Change::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(b"cara").to_vec(),
            ..Default::default()
        });
        r.write(&by, code, None);
        let join = Change::Join(pb::Join {
            invite_code: b"cara".to_vec(),
            identity_document: Some(document(&cara, 1)),
            ..Default::default()
        });
        r.write(&cara, join, None);
        let mut there = There::at(&r);
        r.write(&by, kick(cara.public()), None);
        let new = SigningKey::generate();
        let now = r.log().head_time;
        there.write(
            &new,
            Change::RotateIdentity(pb::RotateIdentity {
                statement: Some(sign_rotation(&recovery, cara.public(), new.public(), now)),
                new_document: Some(document(&new, 2)),
            }),
        );
        assert!(!there.is_read(&mut r), "never in silence");
        let is = lacks(&r);
        let [missing] = &is.missing[..] else {
            panic!("{is:?}");
        };
        assert_eq!(missing.text, "You removed Cara");
        assert!(missing.is_in && missing.again == Again::Here);
        assert_eq!(starts_over(&mut r, &mut there), [kick(new.public())]);
    }

    /// What `r` is told was done by nobody who may, and what it does once its
    /// person starts over.
    fn undue(there: &mut There, r: &mut Read) -> (Vec<(String, Again)>, Vec<Change>) {
        assert!(!there.is_read(r), "never in silence");
        let is = lacks(r);
        let told = is.missing.iter().filter(|m| m.undue && !m.by_right);
        let told = told.map(|m| (m.text.clone(), m.again.clone())).collect();
        (told, starts_over(r, there))
    }

    fn invites(code: &[u8]) -> Change {
        Change::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(code).to_vec(),
            ..Default::default()
        })
    }

    fn joins(who: &SigningKey, code: &[u8]) -> Change {
        Change::Join(pb::Join {
            invite_code: code.to_vec(),
            identity_document: Some(crate::names::names_keys::document_of(who, 1)),
            ..Default::default()
        })
    }

    /// An invite that was used up is no invite that somebody ended.
    #[test]
    fn a_used_up_invite_is_not_said_to_be_ended() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let eve = SigningKey::generate();
        let once = Change::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(b"once").to_vec(),
            max_uses: 1,
            ..Default::default()
        });
        r.write(&by, once, None);
        let mut there = There::at(&r);
        r.write(&eve, joins(&eve, b"once"), None);
        r.write(&by, kick(eve.public()), None);
        there.write(&by, channel("meanwhile"));
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        let [missing] = &is.missing[..] else {
            panic!("{is:?}");
        };
        assert_eq!(missing.text, "No use is left of an invite made by you");
    }

    /// Whoever was offered the community and isn't any more takes it over at
    /// a server that was put back to before the offer was ended. They can't say
    /// that it counts.
    #[test]
    fn an_offer_taken_back_and_taken_up_there_hands_nothing_over() {
        let recovery = RecoveryKey::generate();
        let mut r = Read::owned_with(&recovery);
        let by = r.owner_key();
        let mallory = SigningKey::generate();
        r.admit(&mallory);
        let offer = r.log().offer(&recovery, &mallory.public()).unwrap();
        r.write(&by, Change::SetCommunity(offer), None);
        assert_eq!(r.log().offered_to, Some(mallory.public()));
        let mut there = There::at(&r);
        let ends = pb::SetCommunity {
            offer_to: Some(Vec::new()),
            ..Default::default()
        };
        r.write(&by, Change::SetCommunity(ends), None);
        assert_eq!(r.log().offered_to, None);
        let takes = pb::TakeOver {
            from: by.public().to_vec(),
        };
        there.write(&mallory, Change::TakeOver(takes));
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        assert_eq!(is.decides, Decides::Nobody, "{is:?}");
        assert!(!r.e.start_over(&is.id, &[]));
        let lost = r.e.log()[usize::try_from(there.after).unwrap() + 1..].to_vec();
        for said in beginning::beginnings(there.after, &lost) {
            there.write(&mallory, Change::NewBeginning(said));
        }
        assert!(!there.is_read(&mut r), "by somebody who isn't the owner");
        assert!(lacks(&r).not_the_owner.is_some());
    }

    /// Whoever may not manage members any more by what this device knows gives
    /// somebody else that place at a server that was put back.
    #[test]
    fn an_accomplice_is_named_and_loses_what_they_were_given() {
        for case in [
            "removed",
            "removed, leaves",
            "demoted",
            "demoted, leaves",
            "banned",
            "leaves",
        ] {
            let mut r = Read::owned();
            let by = r.owner_key();
            let [mallory, eve] = [(); 2].map(|()| SigningKey::generate());
            r.admit(&mallory);
            r.admit(&eve);
            let mut makes = |change| {
                r.write(&by, change, None);
                r.log().head_sequence
            };
            let admins = makes(makes_role("admins", Permissions::ALL));
            let helpers = makes(makes_role("helpers", Permissions::ALL));
            makes(of(&mallory, &[admins]));
            let mut there = There::at(&r);
            match case.split(',').next().unwrap() {
                "removed" => r.write(&by, kick(mallory.public()), None),
                "demoted" => r.write(&by, of(&mallory, &[]), None),
                "banned" => {
                    let ban = pb::Ban {
                        member: mallory.public().to_vec(),
                        ..Default::default()
                    };
                    r.write(&by, Change::Ban(ban), None);
                }
                // They may: a name is all that the server lacks.
                _ => r.write(&by, edits_name(admins), None),
            }
            there.write(&mallory, of(&eve, &[helpers]));
            if case.ends_with("leaves") {
                there.write(&mallory, Change::Leave(pb::Leave::default()));
            }
            if case == "leaves" {
                assert!(there.is_read(&mut r), "{case}");
                continue;
            }
            let (told, asks) = undue(&mut there, &mut r);
            let [(text, again)] = &told[..] else {
                panic!("{case} {told:?}");
            };
            assert!(
                text.contains("an administrator, by the role helpers"),
                "{case} {text}"
            );
            assert_eq!(*again, Again::Here, "{case}");
            assert!(asks.contains(&of(&eve, &[])), "{case} {asks:?}");
        }
    }

    fn known_by(key: &SigningKey, recovery: &RecoveryKey, version: u64) -> Signed {
        known_as("Cara", key, recovery, version)
    }

    fn known_as(name: &str, key: &SigningKey, recovery: &RecoveryKey, version: u64) -> Signed {
        let address = format!("{}@home.example", name.to_lowercase());
        let content = moose_core::identity::DocumentContent {
            recovery: recovery.public(),
            address: moose_core::address::Address::parse(&address).unwrap(),
            display_name: name.into(),
            devices: vec![first_certificate(key)],
            revoked: vec![],
            version,
        };
        moose_core::identity::sign_document(key, &content)
    }

    fn edits_name(role: u64) -> Change {
        Change::EditRole(pb::EditRole {
            role,
            name: Some("admins of old".into()),
            ..Default::default()
        })
    }

    /// Whoever holds a recovery key that was replaced takes the account by it,
    /// and then says themself that it is another now.
    #[test]
    fn an_account_taken_by_a_replaced_recovery_key_is_named() {
        let mut r = Read::owned();
        let (cara, new) = (SigningKey::generate(), SigningKey::generate());
        let [old, own] = [(); 2].map(|()| RecoveryKey::generate());
        r.write(&r.owner_key(), invites(b"cara"), None);
        let join = Change::Join(pb::Join {
            invite_code: b"cara".to_vec(),
            identity_document: Some(known_by(&cara, &old, 1)),
            ..Default::default()
        });
        r.write(&cara, join, None);
        let mut there = There::at(&r);
        let now = r.log().head_time;
        let changes = |of: &SigningKey| {
            Change::ChangeRecovery(pb::ChangeRecovery {
                statement: Some(sign_recovery_change(&old, of.public(), own.public(), now)),
            })
        };
        r.write(&cara, changes(&cara), None);
        let takes = Change::RotateIdentity(pb::RotateIdentity {
            statement: Some(sign_rotation(&old, cara.public(), new.public(), now)),
            new_document: Some(known_by(&new, &old, 2)),
        });
        there.write(&new, takes);
        there.write(&new, changes(&new));
        let (told, _) = undue(&mut there, &mut r);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].0.contains("by a recovery key that was replaced"),
            "{told:?}"
        );
        assert!(matches!(told[0].1, Again::You), "{told:?}");
    }

    /// Whoever gets in by a way that was closed since is named and removed.
    #[test]
    fn whoever_came_in_by_a_closed_way_is_named_and_removed() {
        for case in ["an invite", "anybody", "by an invite of somebody removed"] {
            let mut r = Read::owned();
            let by = r.owner_key();
            let [mallory, eve] = [(); 2].map(|()| SigningKey::generate());
            r.admit(&mallory);
            let policy = |to: pb::JoinPolicy| {
                Change::SetCommunity(pb::SetCommunity {
                    join_policy: Some(to as i32),
                    ..Default::default()
                })
            };
            match case {
                "an invite" => r.write(&by, invites(b"way"), None),
                "anybody" => r.write(&by, policy(pb::JoinPolicy::Open), None),
                _ => {}
            }
            let mut there = There::at(&r);
            let revokes = Change::RevokeInvite(pb::RevokeInvite {
                code_hash: invite_code_hash(b"way").to_vec(),
            });
            match case {
                "an invite" => r.write(&by, revokes, None),
                "anybody" => r.write(&by, policy(pb::JoinPolicy::InviteOnly), None),
                _ => r.write(&by, kick(mallory.public()), None),
            }
            if case.ends_with("removed") {
                there.write(&mallory, invites(b"way"));
            }
            let code: &[u8] = if case == "anybody" { b"" } else { b"way" };
            there.write(&eve, joins(&eve, code));
            let (told, asks) = undue(&mut there, &mut r);
            let is = |text: &str| told.iter().any(|(told, _)| told.contains(text));
            assert!(is("got in by a way that was closed"), "{case} {told:?}");
            assert!(asks.contains(&kick(eve.public())), "{case} {asks:?}");
        }
    }

    /// What people do on both sides is given the same numbers. Nothing of it
    /// is taken for something that nobody may.
    #[test]
    fn what_everybody_may_is_not_named_though_both_gave_out_the_same_numbers() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let [eve, dave, new] = [(); 3].map(|()| SigningKey::generate());
        r.admit(&eve);
        r.admit(&dave);
        r.write(&by, makes_role("admins", Permissions::ALL), None);
        let admins = r.log().head_sequence;
        r.write(&by, of(&eve, &[admins]), None);
        let mut there = There::at(&r);
        let made = there.after + 1;
        r.write(&by, makes_role("here", Permissions::NONE), None);
        r.write(&by, channel("here"), None);
        r.write(&by, of(&dave, &[made]), None);
        // The numbers there are of other things.
        there.write(&eve, channel("there"));
        let role = makes_role("there", A.union(Permissions::ADMINISTRATOR));
        there.write(&eve, role);
        there.write(&eve, of(&dave, &[made + 1]));
        let place = pb::set_overwrite::Target::Channel(made);
        there.write(&eve, overwrites(place, made + 1, C, B));
        there.write(&eve, invites(b"there"));
        there.write(&new, joins(&new, b"there"));
        there.write(&eve, edits(made + 1, B));
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        assert!(is.missing.iter().all(|m| !m.undue || m.by_right), "{is:?}");
    }

    /// What was given to somebody by a role that isn't here any more is named
    /// only where whoever gave it may not.
    #[test]
    fn a_deleted_role_given_more_by_somebody_removed_loses_that() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let mallory = SigningKey::generate();
        r.admit(&mallory);
        r.write(&by, makes_role("admins", Permissions::ALL), None);
        let admins = r.log().head_sequence;
        r.write(&by, makes_role("helpers", A), None);
        let role = r.log().head_sequence;
        r.write(&by, of(&mallory, &[admins]), None);
        let mut there = There::at(&r);
        r.write(&by, Change::DeleteRole(pb::DeleteRole { role }), None);
        r.write(&by, kick(mallory.public()), None);
        there.write(&mallory, edits(role, A.union(B)));
        let (told, asks) = undue(&mut there, &mut r);
        assert_eq!(told.len(), 1, "{told:?}");
        let last = asks.iter().rfind(|c| matches!(c, Change::EditRole(_)));
        assert_eq!(last, Some(&edits(role, Permissions::NONE)));
    }

    fn comes_as(r: &mut Read, key: &SigningKey, name: &str) {
        r.write(&r.owner_key(), invites(name.as_bytes()), None);
        let join = Change::Join(pb::Join {
            invite_code: name.as_bytes().to_vec(),
            identity_document: Some(known_as(name, key, &RecoveryKey::generate(), 1)),
            ..Default::default()
        });
        r.write(key, join, None);
    }

    /// `mallory` is an administrator. By which role, and one below it.
    fn with_mallory(r: &mut Read, mallory: &SigningKey) -> (Id, Id) {
        let by = r.owner_key();
        comes_as(r, mallory, "Mallory");
        r.write(&by, makes_role("admins", Permissions::ALL), None);
        let admins = r.log().head_sequence;
        r.write(&by, makes_role("helpers", Permissions::ALL), None);
        let helpers = r.log().head_sequence;
        r.write(&by, of(mallory, &[admins]), None);
        (admins, helpers)
    }

    /// Who owns the place, who manages it and who is in stand first, whatever
    /// was done since and by however many.
    #[test]
    fn what_weighs_is_named_before_the_many_that_do_not() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let [mallory, eve] = [(); 2].map(|()| SigningKey::generate());
        let (admins, helpers) = with_mallory(&mut r, &mallory);
        r.admit(&eve);
        let many: Vec<SigningKey> = (0..22).map(|_| SigningKey::generate()).collect();
        for one in &many {
            r.admit(one);
            r.write(&by, of(one, &[admins]), None);
        }
        let mut there = There::at(&r);
        for one in &many {
            r.write(&by, of(one, &[]), None);
        }
        r.write(&by, kick(mallory.public()), None);
        there.write(&mallory, of(&eve, &[helpers]));
        for n in 0..25 {
            there.write(&mallory, channel(&format!("c{n}")));
        }
        for one in &many {
            there.write(one, channel("more"));
        }
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        let texts: Vec<&str> = is.missing.iter().map(|m| m.text.as_str()).collect();
        assert!(texts[0].ends_with(" removed Mallory"), "{texts:?}");
        assert!(
            texts
                .iter()
                .any(|t| t.contains("an administrator, by the role helpers"))
        );
        let roles = is
            .missing
            .iter()
            .find(|m| m.text.contains("took roles from"));
        assert_eq!(roles.unwrap().count, 22, "{texts:?}");
        let lines = is
            .missing
            .iter()
            .filter(|m| m.text.contains(" made the channel "));
        let made: usize = lines.clone().map(|m| m.count).sum();
        assert_eq!((lines.count(), made), (1 + 22, 25 + 22), "{texts:?}");
        assert_eq!(is.others, 0);

        // By one person they are one line.
        there.entries.truncate(1 + 25);
        there.state = {
            let at = usize::try_from(there.after).unwrap();
            let mut state = Community::replay(&r.e.log()[..=at]).unwrap();
            there
                .entries
                .iter()
                .for_each(|e| drop(state.apply(e).unwrap()));
            state
        };
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        let made = is
            .missing
            .iter()
            .rfind(|m| m.text.contains(" made the channel "));
        let made = made.unwrap();
        assert!(
            made.text.ends_with("the channel c4 and 20 others"),
            "{made:?}"
        );
        assert_eq!((made.count, is.others), (25, 0));
    }

    /// Whoever goes on doing there what they may not keeps nobody from starting
    /// over, and so from removing them: more of the same is undone with the
    /// rest. Something of another weight is shown before.
    #[test]
    fn whoever_goes_on_without_a_right_keeps_nobody_from_starting_over() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let [mallory, dave, eve] = [(); 3].map(|()| SigningKey::generate());
        let (admins, helpers) = with_mallory(&mut r, &mallory);
        r.admit(&dave);
        r.admit(&eve);
        r.write(&by, of(&dave, &[admins]), None);
        let mut there = There::at(&r);
        r.write(&by, kick(mallory.public()), None);
        r.write(&by, of(&dave, &[]), None);
        there.write(&mallory, invites(b"0"));
        assert!(!there.is_read(&mut r));
        let shown = lacks(&r).id;
        // As they read it.
        for n in 1..=9_u8 {
            let entry = there.write(&mallory, invites(&[n]));
            r.e.parted_goes_on(&entry);
        }
        assert_eq!(lacks(&r).missing.iter().map(|m| m.count).sum::<usize>(), 12);
        assert_eq!(lacks(&r).id, shown, "what they saw still holds");
        let one = SigningKey::generate();
        let others: [(&SigningKey, Change, &str); 3] = [
            (
                &mallory,
                of(&eve, &[helpers]),
                "somebody is made an administrator",
            ),
            (&dave, channel("dave"), "by somebody else"),
            (&one, joins(&one, &[3]), "somebody got in"),
        ];
        for (who, change, what) in others {
            let shown = lacks(&r).id;
            let entry = there.write(who, change);
            r.e.parted_goes_on(&entry);
            assert!(!r.e.start_over(&shown, &[]), "{what}");
            assert_ne!(lacks(&r).id, shown, "{what}");
        }
        there.write(&mallory, channel("light"));
        assert!(!follows(&mut r, &there));
        let is = lacks(&r);
        // More of the same, also by others who came by that way.
        for n in 20..30_u8 {
            let one = SigningKey::generate();
            for (who, change) in [(&mallory, invites(&[n])), (&one, joins(&one, &[n]))] {
                let entry = there.write(who, change);
                r.e.parted_goes_on(&entry);
            }
        }
        assert_eq!(lacks(&r).id, is.id);
        r.e.events_mut().clear();
        let made = starts(&mut r, &mut there, &ticked(&is));
        assert!(follows(&mut r, &there), "{:?}", lacks(&r));
        assert_eq!(made[0], kick(mallory.public()));
        let kicks = made.iter().filter(|c| matches!(c, Change::Kick(_)));
        assert_eq!(kicks.count(), 12);
        let ends = made.iter().filter(|c| matches!(c, Change::RevokeInvite(_)));
        assert_eq!(ends.count(), 20);
        let told = r.e.events().iter().any(|e| {
            matches!(e, Event::ChangeLost { message } if message.contains("made the channel light."))
        });
        assert!(told, "{:?}", r.e.events());
    }

    /// However much was written there, the owner can start
    /// over: one person could write that much.
    #[test]
    fn a_server_that_took_more_than_twenty_thousand_entries_since_can_be_started_over_from() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let mallory = SigningKey::generate();
        let (_, helpers) = with_mallory(&mut r, &mallory);
        let eve = SigningKey::generate();
        r.admit(&eve);
        let mut there = There::at(&r);
        let mut log = r.e.log().to_vec();
        r.write(&by, kick(mallory.public()), None);
        for n in 0..20_500_u32 {
            there.write(&mallory, invites(&n.to_be_bytes()));
        }
        there.write(&mallory, of(&eve, &[helpers]));
        log.extend(there.entries.iter().cloned());
        let head_of = |there: &There| pb::Head {
            sequence: there.state.head_sequence,
            hash: there.state.head_hash.to_vec(),
            ..Default::default()
        };
        let head = head_of(&there);
        let reads = |r: &mut Read, log: &[Signed], head: &pb::Head| {
            let at = std::time::Instant::now();
            while let Some(after) = r.e.split_asks_after() {
                let from = usize::try_from(after).unwrap() + 1;
                let page = log.iter().skip(from).take(500).cloned().collect();
                r.e.split_read(Some(pb::Entries {
                    entries: page,
                    head: Some(head.clone()),
                }));
            }
            eprintln!("read and judged in {:?}", at.elapsed());
        };
        r.e.found_to_differ();
        r.e.read_split_anew();
        reads(&mut r, &log, &head);
        let is = lacks(&r);
        assert!(is.readable);
        assert!(is.missing.iter().any(|m| m.count == 20_500), "{is:?}");
        assert!(
            is.missing
                .iter()
                .any(|m| m.text.contains("an administrator"))
        );
        // Ending each of those invites would take a day.
        let most = is.missing.iter().filter(|m| m.count < 20_500);
        let most: Vec<String> = most.map(|m| m.id.clone()).collect();
        let before = there.entries.len();
        let made = starts(&mut r, &mut there, &most);
        assert_eq!(made[0], kick(mallory.public()));
        log.extend(there.entries[before..].iter().cloned());
        reads(&mut r, &log, &head_of(&there));
        assert_eq!(r.log().head_hash, there.state.head_hash);
    }

    /// Cara replaced their keys, and somebody leaves there by the old ones:
    /// it is told, as is anything refused that has no words of its own.
    #[test]
    fn whoever_is_out_by_keys_they_replaced_is_named() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let (cara, new, recovery) = (
            SigningKey::generate(),
            SigningKey::generate(),
            RecoveryKey::generate(),
        );
        let mallory = SigningKey::generate();
        with_mallory(&mut r, &mallory);
        r.write(&by, invites(b"cara"), None);
        let join = Change::Join(pb::Join {
            invite_code: b"cara".to_vec(),
            identity_document: Some(known_by(&cara, &recovery, 1)),
            ..Default::default()
        });
        r.write(&cara, join, None);
        let mut there = There::at(&r);
        let now = r.log().head_time;
        let rotates = Change::RotateIdentity(pb::RotateIdentity {
            statement: Some(sign_rotation(&recovery, cara.public(), new.public(), now)),
            new_document: Some(known_by(&new, &recovery, 2)),
        });
        r.write(&new, rotates, None);
        r.write(&by, of(&mallory, &[]), None);
        there.write(&cara, Change::Leave(pb::Leave::default()));
        let (told, _) = undue(&mut there, &mut r);
        let [(text, again)] = &told[..] else {
            panic!("{told:?}");
        };
        assert!(text.ends_with(" left in their place"), "{text}");
        assert_eq!(*again, Again::You);

        let mut r = Read::owned();
        let by = r.owner_key();
        with_mallory(&mut r, &mallory);
        let mut there = There::at(&r);
        r.write(&by, of(&mallory, &[]), None);
        for name in ["one", "two"] {
            there.write(
                &mallory,
                Change::CreateCategory(pb::CreateCategory {
                    name: name.into(),
                    ..Default::default()
                }),
            );
        }
        let (told, _) = undue(&mut there, &mut r);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].0.ends_with("changed 2 other things"), "{told:?}");
    }

    /// A long log there is judged in a time that a person can wait for.
    #[test]
    fn many_entries_are_judged_and_what_nobody_may_among_them_is_found() {
        let mut r = Read::owned();
        let by = r.owner_key();
        let [mallory, eve] = [(); 2].map(|()| SigningKey::generate());
        r.admit(&mallory);
        r.admit(&eve);
        r.write(&by, makes_role("admins", Permissions::ALL), None);
        let admins = r.log().head_sequence;
        r.write(&by, makes_role("helpers", A), None);
        let helpers = r.log().head_sequence;
        r.write(&by, of(&mallory, &[admins]), None);
        let mut there = There::at(&r);
        r.write(&by, kick(mallory.public()), None);
        for n in 0..3_000_u32 {
            there.write(&by, invites(&n.to_be_bytes()));
        }
        there.write(&mallory, of(&eve, &[helpers]));
        there.write(&mallory, Change::Leave(pb::Leave::default()));
        let (told, _) = undue(&mut there, &mut r);
        assert_eq!(told.len(), 1, "{told:?}");
    }

    /// A lost note of who a member key belongs to is made again by their app;
    /// a server that has the key for somebody else is followed by nobody unasked.
    #[test]
    fn a_member_key_is_nobody_elses_unasked_on_a_server_put_back() {
        use crate::names::behind::tests::{binding, binds, comes, people};
        let [key, ada, eve] = people();
        for (theirs, follows) in [(None, true), (Some(&ada), true), (Some(&eve), false)] {
            let mut r = Read::owned();
            comes(&mut r, &key);
            let mut there = There::at(&r);
            there.write(&r.owner_key(), channel("meanwhile"));
            if let Some(who) = theirs {
                let c = std::mem::replace(&mut there.state, r.log().clone());
                r.e.set_community(Some(c));
                let entry = binding(&r, &key, who);
                let c = r.e.community_mut().replace(there.state).unwrap();
                there.state = c;
                there.state.apply(&entry).unwrap();
                there.entries.push(entry);
            }
            binds(&mut r, &key, &ada);
            assert_eq!(there.is_read(&mut r), follows, "{}", theirs.is_some());
            if !follows {
                let is = lacks(&r);
                assert!(is.missing.is_empty(), "{is:?}");
                assert!(
                    is.also[0].ends_with("is somebody else by the server's state"),
                    "{is:?}"
                );
            }
        }
    }

    /// The log has no name for whoever takes part under a member key: they are
    /// named by what they wrote, or by their key, whether they did it or it was
    /// done to them.
    #[test]
    fn members_of_other_servers_are_named_by_what_they_wrote() {
        use crate::names::behind::tests::{binds, comes, people, reads, says_as};
        let mut r = Read::owned();
        let owner = r.owner_key();
        let [ada, dee, one] = people();
        for key in [&ada, &dee] {
            comes(&mut r, key);
        }
        binds(&mut r, &ada, &one);
        reads(&mut r.e, &ada, &says_as("Ada", &one, &ada));
        let address = r.log().members[&dee.public()].identity.document();
        let mark = address.address.name()[2..8].to_owned();
        let mut there = There::at(&r);
        there.write(&owner, channel("meanwhile"));
        r.write(&owner, kick(ada.public()), None);
        r.write(&owner, kick(dee.public()), None);
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        let [line] = &is.missing[..] else {
            panic!("{is:?}");
        };
        let named = ["Ada".to_owned(), format!("someone unnamed ({mark})")];
        let [a, b] = &named;
        let either = [(a, b), (b, a)];
        let either = either.map(|(a, b)| format!("You removed {a} and {b}"));
        assert!(either.contains(&line.text), "{line:?}");

        let mut r = Read::owned();
        for key in [&ada, &dee] {
            comes(&mut r, key);
        }
        binds(&mut r, &ada, &one);
        reads(&mut r.e, &ada, &says_as("Ada", &one, &ada));
        let address = r.log().members[&dee.public()].identity.document();
        let mark = address.address.name()[2..8].to_owned();
        let mut there = There::at(&r);
        there.write(&r.owner_key(), channel("meanwhile"));
        for key in [&ada, &dee] {
            r.write(key, Change::Leave(pb::Leave::default()), None);
        }
        assert!(!there.is_read(&mut r));
        let is = lacks(&r);
        let texts: Vec<_> = is.missing.iter().map(|m| m.text.to_lowercase()).collect();
        let [text] = &texts[..] else {
            panic!("{is:?}");
        };
        assert!(text.ends_with(" left"), "{is:?}");
        for name in ["ada".to_owned(), format!("someone unnamed ({mark})")] {
            assert!(text.contains(&name), "{is:?}");
        }
    }

    /// The next entry of a server that went on without what is known here is
    /// no broken change: what differs is told of by itself.
    #[test]
    fn an_entry_of_another_log_is_not_said_to_break_the_rules() {
        let mut r = Read::owned();
        let owner = r.owner_key();
        let mut there = There::at(&r);
        r.write(&owner, channel("here"), None);
        there.write(&owner, channel("there"));
        let next = there.write(&owner, channel("next"));
        r.e.events_mut().clear();
        r.e.take_entry(&next);
        assert!(r.e.log_differs());
        let told = |e: &Event| matches!(e, Event::Failed { .. });
        assert!(!r.e.events().iter().any(told), "{:?}", r.e.events());
    }

    /// Nothing goes to a server whose record is another, nor before what
    /// removes somebody is done.
    #[test]
    fn no_text_goes_before_whoever_was_removed_is_out() {
        let mut r = Read::owned();
        let eve = SigningKey::generate();
        r.admit(&eve);
        let sends = |r: &mut Read| {
            let head = r.log().head_sequence;
            r.e.send_text(r.channel, "hello", r.e.now_ms());
            r.send_queued(head).is_some()
        };
        assert!(sends(&mut r));
        r.e.restoring.split_looked = true;
        r.e.found_to_differ();
        assert!(!sends(&mut r));
        r.e.compare_heads(None);
        assert!(sends(&mut r));
        for waits in [false, true] {
            let gone = kick(eve.public());
            match waits {
                false => {
                    let asked = r.e.made_now(gone);
                    r.e.changes_mut().push_back(asked);
                }
                true => {
                    r.e.clear_changes();
                    *r.e.submitted_mut() = Some(r.e.made_now(gone));
                    r.e.set_submitting(true);
                }
            }
            assert!(!sends(&mut r), "{waits}");
        }
        r.e.clear_submitted();
        r.e.set_submitting(false);
        assert!(sends(&mut r));
    }
}
