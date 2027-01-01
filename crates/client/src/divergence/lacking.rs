//! What a server that was put back to an older state, and went on from there,
//! lacks of what this device knows, and that the person goes on with it.
//!
//! Nobody is asked only where both of these hold:
//!
//! - Every entry the server lacks is of a kind that takes nothing from anybody
//!   and decides nothing (names, looks, others' new invites), or what it did
//!   is so there by now. What is named is found by comparing how things stand
//!   in both ([`Community::lacked_by`]). A kind of change that nothing here
//!   speaks of counts as missing, so that one added later isn't passed over in
//!   silence.
//! - Whatever is so there was made so by somebody who may, by what this
//!   device holds: each entry the server took since is judged by this record
//!   ([`moose_core::community::Onward`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::mem::Discriminant;

use moose_core::community::{
    By, Hash, JoinPolicy, Lack, Lacked, Member, Onward, Stands, Subject, Undue, entry_hash,
    open_entry,
};
use moose_core::keys::PublicKey;
use moose_core::names;
use moose_core::permissions::Permissions;
use moose_proto::v1::{self as pb, Signed, community_entry::Change};

use super::Divergence;
use super::host::{DivergenceHost, DivergenceView};
use super::taken_over::{GONE, deleted_by, first};
use crate::{Community, Event, Id};

/// The most lines of what weighs least. The others are all there: whoever may
/// not do something could otherwise hide it behind many small things.
const LISTED: usize = 20;
/// The most named on one line, of what weighs least and of the rest.
const ON_A_LINE: usize = 5;
const ON_A_HEAVY_LINE: usize = 50;
/// Of many alike by one person, how many are looked at one by one for who
/// undoes them, until the person goes on.
const TRIED: usize = 100;
/// Where [`Item::weight`] is this or more, it weighs least.
const LIGHT: u8 = 5;
/// And of what took nothing away.
const ALSO_LISTED: usize = 5;
/// The most members asked for whether they may do it again, and named.
const ASKED: usize = 20;
const NAMED: usize = 3;

/// The server's log where it went on without changes that this one holds.
pub(crate) struct Parted {
    /// The last entry both hold, and the record there.
    after: u64,
    /// The server's next.
    first: Hash,
    base: Box<Community>,
    /// The server's record, and what of it counts here.
    onward: Box<Onward>,
    /// The messages moderators deleted there since.
    deleted: BTreeSet<(Id, u64)>,
    lacking: Lacking,
}

#[derive(Default)]
pub(crate) struct Lacking {
    is: WentOn,
    /// All of it, by which the person's yes holds for no more than was shown.
    all: All,
    /// What this device does again.
    again: Vec<Change>,
    items: Vec<Item>,
}

/// With whose doing it is, where that is known and they may not.
type All = BTreeMap<Missing, Option<Act>>;

/// What the person goes on without, at the server whose log parts from this
/// one after the entry numbered `after` with `first`.
#[derive(Default)]
pub(crate) struct Agreed {
    after: u64,
    first: Hash,
    all: BTreeSet<Missing>,
    acts: HashSet<Act>,
}

impl Agreed {
    fn to(&mut self, all: &All) {
        self.all.extend(all.keys().cloned());
        self.acts.extend(all.values().flatten().copied());
    }

    fn at(parted: &Parted) -> Self {
        Self {
            after: parted.after,
            first: parted.first,
            ..Self::default()
        }
    }

    fn is_for(&self, parted: &Parted) -> bool {
        (self.after, self.first) == (parted.after, parted.first)
    }

    /// Whether `all` is nothing new to somebody who agreed to this: once they
    /// know that somebody does there what they may not, more of the same
    /// doesn't ask again. Whoever does it could otherwise keep everybody from
    /// going on, and so from being removed.
    fn covers(&self, all: &All) -> bool {
        all.iter().all(|(what, act)| {
            self.all.contains(what)
                || act.is_some_and(|act| {
                    self.acts.contains(&act)
                        || !act.weighs && self.acts.iter().any(|known| known.who == act.who)
                })
        })
    }
}

/// A kind of thing done by somebody who may not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Act {
    /// By the key this record first knew them by. None for all those who came
    /// there since: each could bring another.
    who: Option<PublicKey>,
    kind: Discriminant<Undue>,
    /// It is about rights over others.
    manages: bool,
    weighs: bool,
}

/// One thing that is missing there, or was done there by whoever may not.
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

const MANAGING: [Permissions; 6] = [
    Permissions::ADMINISTRATOR,
    Permissions::KICK_MEMBERS,
    Permissions::BAN_MEMBERS,
    Permissions::MANAGE_ROLES,
    Permissions::MANAGE_CHANNELS,
    Permissions::MANAGE_SERVER,
];

fn manages(may: Permissions) -> bool {
    MANAGING.iter().any(|p| may.contains(*p))
}

/// Who owns it, whom it is offered to, whose keys count, who is in, what they
/// may, and the rest.
fn weight_of(lacked: &Lacked) -> u8 {
    match lacked {
        Lacked::Owner => 0,
        Lacked::Offer(_) => 1,
        Lacked::Keys(..) | Lacked::Recovery(_) | Lacked::Devices(_) => 2,
        Lacked::Banned(_)
        | Lacked::Removed(_)
        | Lacked::Left(_)
        | Lacked::BannedOut(_)
        | Lacked::TimedOut(_)
        | Lacked::Invite(_)
        | Lacked::Joining
        | Lacked::Verification => 3,
        Lacked::Roles(_)
        | Lacked::Grants(_)
        | Lacked::RoleDeleted(_)
        | Lacked::Role(_)
        | Lacked::RoleOrder
        | Lacked::InChannel(..)
        | Lacked::InCategory(..)
        | Lacked::Webhook(_)
        | Lacked::WebhookAddress(_)
        | Lacked::Copy(_)
        | Lacked::CopiesOnHomes => 4,
        Lacked::Automod | Lacked::Retention | Lacked::Timer | Lacked::Channel(_) => LIGHT,
    }
}

fn weight_of_undue(undue: &Undue) -> u8 {
    match undue {
        Undue::Owner => 0,
        Undue::Offered(_) => 1,
        Undue::Keys(_) | Undue::Recovery(_) => 2,
        Undue::Member(_)
        | Undue::Gone(_)
        | Undue::Banned(_)
        | Undue::Unbanned(_)
        | Undue::TimedOut(_)
        | Undue::Approved(_)
        | Undue::Invite(_)
        | Undue::Joining
        | Undue::Verification => 3,
        Undue::Role(..)
        | Undue::RoleTaken(..)
        | Undue::May(_)
        | Undue::RoleMade(_)
        | Undue::RoleDeleted(_)
        | Undue::RoleOrder
        | Undue::InChannel(..)
        | Undue::InCategory(..)
        | Undue::Placed(_)
        | Undue::Grants(_)
        | Undue::Webhook(_)
        | Undue::WebhookAddress(_)
        | Undue::Copy(_)
        | Undue::CopiesOnHomes
        | Undue::Hub => 4,
        Undue::ChannelMade(_)
        | Undue::ChannelDeleted(_)
        | Undue::CategoryDeleted(_)
        | Undue::WebhookDeleted(_)
        | Undue::Automod
        | Undue::Retention
        | Undue::Timer
        | Undue::CopyEnded(_)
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
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut all: Vec<Vec<&Item>> = Vec::new();
    for item in items {
        let Said { before, after, .. } = &item.said;
        let by = item.by.filter(|_| !before.is_empty());
        let (undue, is_in, again, weight) = (item.undue, item.is_in, &item.again, item.weight);
        let key = format!("{weight} {undue} {is_in} {again:?} {by:?}\n{before}\n{after}");
        let line = *at.entry(key).or_insert(all.len());
        match all.get_mut(line) {
            Some(line) => line.push(item),
            None => all.push(vec![item]),
        }
    }
    let mut lines: Vec<_> = { all.into_iter() }
        .map(|mut alike| {
            alike.sort_by_key(|item| !item.known);
            let one = alike[0];
            let line = MissingChange {
                text: together(&alike, names(one.weight)),
                at: alike.iter().map(|item| item.at).max().unwrap_or(0),
                count: alike.len(),
                is_in: one.is_in,
                undue: one.undue,
                again: one.again.clone(),
            };
            (one.weight, line)
        })
        .collect();
    lines.sort_by_key(|(weight, m)| (*weight, !m.is_in, std::cmp::Reverse(m.at)));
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

const LOOK: &str = "That was done after the server was put back to an older state.";

/// What the person hears once they went on: what waits for them, and what they
/// weren't shown before they `agreed`.
fn afterwards(items: &[Item], agreed: &Agreed) -> Vec<String> {
    let by_hand = |item: &&Item| item.again == Again::You;
    let unseen = |item: &&Item| !by_hand(item) && !agreed.all.contains(&item.missing);
    let said = lines(items.iter().filter(by_hand), |_| ON_A_HEAVY_LINE);
    let mut left: Vec<String> = { said.into_iter() }
        .map(|(_, MissingChange { text, undue, .. })| match undue {
            true => format!("{text}. {LOOK} Look whether it should be so, and change it if not."),
            false => format!(
                "{text}. That is undone, as the server was put back to an older state. Look whether it should be so, and do it again if so."
            ),
        })
        .collect();
    let said = lines(items.iter().filter(unseen), |_| ON_A_HEAVY_LINE);
    left.extend(said.into_iter().map(|(_, line)| {
        let text = line.text;
        let then = match line.again {
            Again::Here => "This app undoes it now.".to_owned(),
            Again::Theirs(who) => format!("The app of {who} undoes it."),
            Again::Ask(who) => format!("Ask {} to undo it.", who.join(" or ")),
            _ => "Nobody there can undo it.".to_owned(),
        };
        format!("{text}. {LOOK} {then}")
    }));
    left
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Missing {
    State(Lacked),
    /// An entry whose doing isn't so there.
    Entry(Hash),
    /// What is so there by nobody who may, and how often.
    Undue(Undue, u64),
}

/// What comes with the server's state as the person goes on with it.
#[derive(Default)]
pub(crate) struct Chosen {
    pub(crate) again: Vec<Change>,
    pub(crate) left: Vec<String>,
}

/// What a server that went back to an older state, and on from there, lacks
/// of what this device knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WentOn {
    /// Another one each time that this says something else: what
    /// [`Engine::go_on`] is told that the person saw.
    pub id: String,
    /// What somebody had taken away, or decided, and counts there no more.
    pub missing: Vec<MissingChange>,
    /// How many other changes it lacks that aren't so there by now, and
    /// what a few of them did.
    pub others: usize,
    pub also: Vec<String>,
    /// How many other things were done there by whoever may not.
    pub others_done: usize,
    /// It is still being found out: nothing can be decided yet.
    pub looking: bool,
    /// The server's log was read, so that it can be followed.
    pub readable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingChange {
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
    /// Nothing is missing: it was done there, by somebody who may not by what
    /// this device knows. `again` says who undoes it.
    pub undue: bool,
    pub again: Again,
}

/// Who does it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Again {
    /// This device, as soon as the person goes on.
    Here,
    /// The app of who did it, by itself.
    Theirs(String),
    /// The person, by hand.
    You,
    /// Some who may.
    Ask(Vec<String>),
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
    /// Nobody is told to ask them: they did there what they may not, or it
    /// isn't certain who they are, or that they may be in there.
    doubted: BTreeSet<PublicKey>,
}

pub(crate) struct Entry {
    at: Id,
    hash: Hash,
    made: u64,
    author: PublicKey,
    /// None: of a kind this version doesn't know.
    change: Option<Change>,
}

fn key(bytes: &[u8]) -> Option<PublicKey> {
    PublicKey::from_bytes(bytes).ok()
}

impl Divergence {
    /// What the server lacks where it went back to an older state and on
    /// from there, while the person hasn't said whether to go on with it.
    /// Until then this device shows what it has, and sends nothing.
    pub fn went_on(&self) -> Option<WentOn> {
        if !self.log_differs() || self.restored() != crate::Restored::Differs {
            return None;
        }
        let parted = self.restoring.parted.as_ref();
        Some(parted.map_or_else(
            || WentOn {
                looking: !self.restoring.unreadable,
                ..WentOn::default()
            },
            |parted| parted.lacking.is.clone(),
        ))
    }

    /// The person goes on with the server's state as [`Engine::went_on`] says
    /// it as `id`: asked again should it lack more by the time it is
    /// followed. This device does again what they may. False where nothing
    /// is to be decided, or not yet, or it says something else by now.
    pub fn go_on(&mut self, host: &mut DivergenceHost<'_>, id: &str) -> bool {
        if !self.log_differs() {
            return false;
        }
        let shown = self.restoring.parted.as_ref();
        let Some(parted) = shown.filter(|parted| parted.lacking.is.id == id) else {
            return false;
        };
        let mut agreed = { self.restoring.agreed.take() }
            .filter(|agreed| agreed.is_for(parted))
            .unwrap_or_else(|| Agreed::at(parted));
        agreed.to(&parted.lacking.all);
        self.restoring.agreed = Some(agreed);
        self.read_split_anew(host);
        true
    }

    /// The server's log was read from `after` on, where it parts from this
    /// one, up to where `onward` is.
    pub(crate) fn parted(
        &mut self,
        host: &mut DivergenceHost<'_>,
        after: u64,
        entries: Vec<Signed>,
        onward: Box<Onward>,
    ) {
        let both = usize::try_from(after)
            .ok()
            .and_then(|at| host.log().get(..=at));
        let Some(Ok(base)) = both.map(Community::replay) else {
            return self.cannot_read_split(host);
        };
        host.names_in_lost(self, &entries);
        let mut parted = Parted {
            after,
            first: entries.first().map(entry_hash).unwrap_or_default(),
            base: Box::new(base),
            onward,
            deleted: entries.iter().filter_map(deletes).collect(),
            lacking: Lacking::default(),
        };
        let agreed = self.restoring.agreed.take();
        let agreed = agreed.filter(|agreed| agreed.is_for(&parted));
        let lacking = self.lacking(&host.view(), &parted, agreed.is_some());
        parted.lacking = lacking;
        // Whom it doesn't know goes on by a new invite.
        let known = parted.onward.there().is_member(&host.identity());
        let lacks = &parted.lacking.all;
        let agrees = agreed.as_ref().is_some_and(|agreed| agreed.covers(lacks));
        if known && (lacks.is_empty() || agrees) {
            let side = pb::Superseded {
                entries,
                space: host.hub_space(),
                ..Default::default()
            };
            let chosen = Chosen {
                again: parted.lacking.again.clone(),
                left: match &agreed {
                    Some(agreed) => afterwards(&parted.lacking.items, agreed),
                    None => Vec::new(),
                },
            };
            if host.go_on_with(self, side, chosen) {
                return;
            }
        }
        self.restoring.agreed = agreed;
        self.restoring.parted = Some(parted);
        self.tell_restored(host);
        host.event(Event::CommunityChanged);
    }

    /// The server took `entry` meanwhile: it may be what was missing.
    pub(crate) fn parted_goes_on(&mut self, host: &mut DivergenceHost<'_>, entry: &Signed) {
        let Some(mut parted) = self.restoring.parted.take() else {
            return;
        };
        if parted.onward.take(entry).is_ok() {
            parted.deleted.extend(deletes(entry));
            host.names_in_lost(self, [entry]);
            let mut lacking = self.lacking(&host.view(), &parted, false);
            let before = &parted.lacking;
            let id = std::mem::replace(&mut lacking.is.id, before.is.id.clone());
            if lacking.is != before.is || lacking.all != before.all {
                // What was shown can still be agreed to where that holds for
                // this as well.
                let mut shown = Agreed::at(&parted);
                shown.to(&before.all);
                if !shown.covers(&lacking.all) {
                    lacking.is.id = id;
                }
                host.event(Event::CommunityChanged);
            }
            parted.lacking = lacking;
        }
        let all = &parted.lacking.all;
        let agreed = self.restoring.agreed.as_ref();
        let agrees = agreed.is_some_and(|agreed| agreed.is_for(&parted) && agreed.covers(all));
        let settled = all.is_empty() || agrees;
        self.restoring.parted = Some(parted);
        if settled && self.restoring.split.is_none() {
            self.read_split_anew(host);
        }
    }

    /// `goes_on`: the person may have agreed to it, so that all is wanted that
    /// this device does then.
    pub(super) fn lacking(
        &self,
        view: &DivergenceView<'_>,
        parted: &Parted,
        goes_on: bool,
    ) -> Lacking {
        let theirs = parted.onward.there();
        let mut found = Lacking::default();
        found.is.readable = true;
        found.is.id = format!("{:x}", crate::random_below(u64::MAX));
        let Some(ours) = &view.community() else {
            return found;
        };
        // With what was removed here still in it, which has its name there.
        let there = names::shown(theirs, view.names_keys());
        let then = names::shown(&parted.base, view.names_keys());
        let here = names::shown(ours, view.names_keys());
        let me = view.identity();
        let onward = &parted.onward;
        let lacks = ours.lacked_by(theirs, &parted.base, &me, view.now());
        let undue = onward.stands(&lacks, view.now());
        let about = lacks.iter().filter_map(|lack| lack.there);
        let targets = undue.iter().filter_map(|stands| match stands.what {
            Undue::Member(who) | Undue::Keys(who) | Undue::Recovery(who) => Some(who),
            _ => None,
        });
        let authors = undue.iter().filter_map(|stands| Some(stands.by?.author));
        let both = Both {
            onward,
            doubted: about.chain(targets).chain(authors).collect(),
            base: &parted.base,
            ours,
            theirs,
            here: &here,
            there: &there,
            then: &then,
        };
        let from = usize::try_from(parted.after + 1).unwrap_or(usize::MAX);
        let opened = |signed: &Signed| {
            let (entry, author) = open_entry(signed).ok()?;
            Some(Entry {
                at: entry.sequence,
                hash: entry_hash(signed),
                made: entry.created_at,
                author,
                change: entry.change,
            })
        };
        let lost: Vec<Entry> = view.log().iter().skip(from).filter_map(opened).collect();
        let mut next = theirs.clone();
        for lack in &lacks {
            let made = lost.iter().rfind(|entry| both.did(entry, &lack.what));
            let by = made.map(|entry| entry.author);
            let said = self.text_of(view, &both, lack, by);
            let again = self.again(view, &both, lack, &lost, &mut next, &mut found.again);
            let missing = Missing::State(lack.what.clone());
            found.all.insert(missing.clone(), None);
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
                again,
            });
        }
        self.deletions_lacked(view, parted, &both, &lost, &mut found);
        self.undue(view, &both, &undue, &lost, &mut next, &mut found, goes_on);
        for entry in &lost {
            if both.is_so_there(entry, &me, &lacks) {
                continue;
            }
            found.all.insert(Missing::Entry(entry.hash), None);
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
        let mut light = 0;
        for (weight, line) in lines(&found.items, names) {
            light += usize::from(weight >= LIGHT);
            if light <= LISTED {
                found.is.missing.push(line);
            } else if line.undue {
                found.is.others_done += line.count;
            } else {
                found.is.others += line.count;
            }
        }
        found
    }

    /// The messages moderators deleted that nobody deleted there: each app
    /// deletes its own again.
    pub(super) fn deletions_lacked(
        &self,
        view: &DivergenceView<'_>,
        parted: &Parted,
        both: &Both,
        lost: &[Entry],
        found: &mut Lacking,
    ) {
        let mut of: Vec<(PublicKey, u64, usize, Hash)> = Vec::new();
        for entry in lost {
            let Some(message) = entry.change.as_ref().and_then(deleted_by) else {
                continue;
            };
            // Its channel is deleted there.
            if parted.deleted.contains(&message) || !both.theirs.channels.contains_key(&message.0) {
                continue;
            }
            found.all.insert(Missing::Entry(entry.hash), None);
            match of.iter_mut().find(|(by, ..)| *by == entry.author) {
                Some((_, at, n, _)) => (*at, *n) = (entry.made, *n + 1),
                None => of.push((entry.author, entry.made, 1, entry.hash)),
            }
        }
        for (by, at, n, hash) in of {
            let who = self.name(view, both, &by);
            let what = match n {
                1 => "a message".to_owned(),
                n => format!("{n} messages"),
            };
            found.items.push(Item {
                missing: Missing::Entry(hash),
                by: Some(by),
                weight: LIGHT,
                known: true,
                said: Said::new(format!("{who} deleted "), what, ""),
                at,
                is_in: false,
                undue: false,
                again: match by == view.identity() {
                    true => Again::Here,
                    false => Again::Theirs(who),
                },
            });
        }
    }

    pub(super) fn name(&self, view: &DivergenceView<'_>, both: &Both, key: &PublicKey) -> String {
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
        view: &DivergenceView<'_>,
        both: &Both,
        lack: &Lack,
        lost: &[Entry],
        next: &mut Community,
        again: &mut Vec<Change>,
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
            (Lacked::Owner, _) => {
                let owner = both.theirs.owner;
                let is_here = both.onward.here().key_here(&owner, both.theirs);
                return match is_here.is_none() || both.doubted.contains(&owner) {
                    true => Again::Nobody,
                    false => Again::Ask(vec![self.name(view, both, &owner)]),
                };
            }
            (Lacked::Channel(channel), _) => {
                let channel = *channel;
                (Change::DeleteChannel(pb::DeleteChannel { channel }), false)
            }
            (Lacked::WebhookAddress(webhook), _) => {
                let webhook = *webhook;
                (Change::DeleteWebhook(pb::DeleteWebhook { webhook }), false)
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
        self.who_does(view, both, change, here, lack.there, next, again)
    }

    /// Who makes `change`: this device by itself if it may (`here`), or else
    /// somebody by hand, but for `about`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn who_does(
        &self,
        view: &DivergenceView<'_>,
        both: &Both,
        change: Change,
        here: bool,
        about: Option<PublicKey>,
        next: &mut Community,
        again: &mut Vec<Change>,
    ) -> Again {
        let me = view.identity();
        if here && self.takes(view, next, &change) {
            again.push(change);
            return Again::Here;
        }
        let theirs = both.theirs;
        let time = view.now().max(theirs.head_time);
        if !here && theirs.takes_from(&me, &change, time) {
            return Again::You;
        }
        let manages =
            |who: &PublicKey| theirs.acts_as_owner(who) || manages(theirs.base_permissions(who));
        let others = theirs.members.keys();
        let others = others.filter(|who| **who != me && Some(**who) != about && manages(who));
        // Who may there by what somebody gave them who may not is no help.
        let others =
            others.filter(|who| !both.doubted.contains(who) && both.onward.is_as_there(who, time));
        let may = others
            .take(ASKED)
            .filter(|who| theirs.takes_from(who, &change, time));
        let names: Vec<String> = may
            .take(NAMED)
            .map(|who| self.name(view, both, who))
            .collect();
        match names.is_empty() {
            true => Again::Nobody,
            false => Again::Ask(names),
        }
    }

    /// What somebody had done, by `by` where that is known.
    pub(super) fn text_of(
        &self,
        view: &DivergenceView<'_>,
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
        let webhook = |id: &Id| {
            let webhook = both.there.webhooks.get(id);
            format!("the webhook {}", webhook.map_or("", |w| w.name.as_str()))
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
            Lacked::Webhook(id) => said("deleted ", webhook(id)),
            Lacked::WebhookAddress(id) => Said::new(
                format!("{by} gave "),
                webhook(id),
                " a new address, as whoever knows the old one can post there",
            ),
            Lacked::Joining => said("let people join by invite only", String::new()),
            Lacked::Verification => said("had new members checked more", String::new()),
            Lacked::Automod => said("changed the automatic moderation", String::new()),
            Lacked::Retention => said("set how long messages are kept", String::new()),
            Lacked::Timer => said("set after how long messages disappear", String::new()),
            Lacked::Channel(id) => said("deleted ", channel(id)),
            Lacked::Copy(host) => said("ended the copy on ", host.to_string()),
            Lacked::CopiesOnHomes => said(
                "ended the copies on the members' own servers",
                String::new(),
            ),
        }
    }

    /// What was done there by nobody who may, by what this device knows.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn undue(
        &self,
        view: &DivergenceView<'_>,
        both: &Both,
        all: &[Stands],
        lost: &[Entry],
        next: &mut Community,
        found: &mut Lacking,
        goes_on: bool,
    ) {
        let mut whose = HashMap::new();
        let mut like: HashMap<Act, (usize, Again)> = HashMap::new();
        for stands in all {
            let what = &stands.what;
            let by = stands.by.map(|by| {
                let author = whose.entry(by.author);
                let author = author.or_insert_with(|| {
                    let who = both.ours.first_known_as(&by.author, both.theirs);
                    (who, self.unentitled(view, both, by, lost))
                });
                &*author
            });
            let act = |who| Act {
                who,
                kind: std::mem::discriminant(what),
                manages: match what {
                    Undue::Role(_, id) | Undue::May(id) | Undue::RoleMade(id) => {
                        let role = both.theirs.roles.get(id);
                        role.is_some_and(|role| manages(role.permissions))
                    }
                    _ => false,
                },
                weighs: weight_of_undue(what) < LIGHT,
            };
            let act = by.map(|(who, _)| act(*who));
            let tried = act.filter(|_| !goes_on).and_then(|act| like.get(&act));
            let again = match tried {
                Some((n, again)) if *n >= TRIED => again.clone(),
                _ => self.undoes(view, both, what, next, found),
            };
            if let Some(act) = act {
                let n = like.get(&act).map_or(0, |(n, _)| *n);
                like.insert(act, (n + 1, again.clone()));
            }
            let about = match what {
                Undue::Role(who, _) | Undue::Member(who) | Undue::Gone(who) => Some(who),
                Undue::Banned(who) | Undue::TimedOut(who) => Some(who),
                _ => None,
            };
            let missing = Missing::Undue(what.clone(), stands.by.map_or(0, |by| by.bits));
            found.all.insert(missing.clone(), act);
            found.items.push(Item {
                missing,
                by: stands.by.map(|by| by.author),
                weight: weight_of_undue(what),
                known: about.is_some_and(|who| both.ours.knew_person(who, both.theirs)),
                said: self.done(view, both, stands, by.map_or("somebody", |(_, by)| by)),
                at: stands.by.map_or(0, |by| by.at),
                is_in: matches!(what, Undue::Member(_) | Undue::Keys(_)),
                undue: true,
                again,
            });
        }
    }

    /// Who undoes `what`; into `found` what this device does.
    pub(super) fn undoes(
        &self,
        view: &DivergenceView<'_>,
        both: &Both,
        what: &Undue,
        next: &mut Community,
        found: &mut Lacking,
    ) -> Again {
        // Whether somebody else has their place is theirs to say.
        let by_hand = matches!(
            what,
            Undue::Keys(_) | Undue::Recovery(_) | Undue::WebhookAddress(_)
        );
        let about = match what {
            Undue::Member(who) | Undue::Keys(who) | Undue::Recovery(who) => Some(*who),
            Undue::Role(who, _) | Undue::TimedOut(who) => Some(*who),
            _ => None,
        };
        match both.onward.undo(what, next) {
            Some(change) => {
                self.who_does(view, both, change, !by_hand, about, next, &mut found.again)
            }
            None if matches!(what, Undue::Owner | Undue::Hub) => Again::Nobody,
            None => Again::You,
        }
    }

    /// Whoever wrote something there, and why it isn't theirs to do.
    pub(super) fn unentitled(
        &self,
        view: &DivergenceView<'_>,
        both: &Both,
        by: By,
        lost: &[Entry],
    ) -> String {
        let key = by.author;
        let name = self.name(view, both, &key);
        if let Some(here) = both.ours.key_here(&key, both.theirs) {
            if here != key {
                return match name == "You" {
                    true => "whoever has keys that aren't yours here any more".to_owned(),
                    false => format!("whoever has keys of {name} that aren't theirs here"),
                };
            }
            let may = |c: &Community, key: &PublicKey| c.base_permissions(key);
            let less = may(both.base, &key).minus(may(both.onward.here(), &here));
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
        view: &DivergenceView<'_>,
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
        let webhook = |id: &Id| {
            let found = both.there.webhooks.get(id).or(both.here.webhooks.get(id));
            format!("the webhook {}", found.map_or("", |w| w.name.as_str()))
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
            Undue::Webhook(id) => said("made ", webhook(id)),
            Undue::WebhookAddress(id) => Said::new(
                format!("{by} gave "),
                webhook(id),
                " a new address, and can post there",
            ),
            Undue::WebhookDeleted(id) => said("deleted ", webhook(id)),
            Undue::Joining => match both.theirs.join_policy {
                JoinPolicy::Open => said("let anybody join", String::new()),
                JoinPolicy::InviteOnly => said("let people join by invite only", String::new()),
            },
            Undue::Verification => said("changed how new members are checked", String::new()),
            Undue::Automod => said("changed the automatic moderation", String::new()),
            Undue::Retention => said("changed how long messages are kept", String::new()),
            Undue::Timer => said("changed after how long messages disappear", String::new()),
            Undue::Copy(host) => Said::new(format!("{by} let "), host.to_string(), " keep a copy"),
            Undue::CopyEnded(host) => said("ended the copy on ", host.to_string()),
            Undue::CopiesOnHomes => said(
                "changed whether the members' own servers keep copies",
                String::new(),
            ),
            Undue::Hub => match &both.theirs.hub {
                Some(hub) => said("moved the conversation to ", hub.domain.to_string()),
                None => said("moved the conversation", String::new()),
            },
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
        view: &DivergenceView<'_>,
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
            Change::CreateWebhook(_) => {
                format!("made the webhook {}", here.webhooks.get(at)?.name)
            }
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

fn deletes(signed: &Signed) -> Option<(Id, u64)> {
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
            (Lacked::Webhook(id), Change::DeleteWebhook(w)) => w.webhook == *id,
            (Lacked::WebhookAddress(id), Change::RotateWebhook(w)) => w.webhook == *id,
            (Lacked::Joining, _) => set(&|s| s.join_policy.is_some()),
            (Lacked::Verification, _) => set(&|s| s.verification_level.is_some()),
            (Lacked::Automod, _) => set(&|s| s.automod.is_some()),
            (Lacked::Retention, _) => set(&|s| s.retention_days.is_some()),
            (Lacked::Timer, _) => set(&|s| s.message_timer_seconds.is_some()),
            (Lacked::Channel(id), Change::DeleteChannel(d)) => d.channel == *id,
            (Lacked::Copy(host), Change::ReplicaSet(r)) => r.remove.contains(&host.to_string()),
            (Lacked::CopiesOnHomes, Change::ReplicaSet(r)) => {
                r.homes == pb::ReplicaHomes::Off as i32
            }
            _ => false,
        }
    }

    /// Whether what `entry` gave or made is so there, or what it took is told
    /// by the states compared (`lacks`, or that nothing of it is missing).
    /// What only its author has to do with counts for nobody else.
    fn is_so_there(&self, entry: &Entry, me: &PublicKey, lacks: &[Lack]) -> bool {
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
            | Change::DeleteWebhook(_)
            | Change::RotateWebhook(_)
            | Change::DeleteChannel(_)
            // By the rights.
            | Change::DeleteRole(_)
            | Change::MoveRole(_)
            | Change::TakeOver(_)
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
            Change::CreateWebhook(_) => self.here.webhooks.get(&entry.at).is_none_or(|made| {
                let mut all = self.there.webhooks.values();
                all.any(|o| o.name == made.name)
            }),
            // Somebody else's says nothing to this person.
            Change::CreateInvite(i) => {
                entry.author != *me
                    || <Hash>::try_from(i.code_hash.as_slice()).is_ok_and(|hash| {
                        ours.invites.get(&hash).is_none_or(|i| i.revoked)
                            || theirs.invites.contains_key(&hash)
                    })
            }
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
            Change::HubMove(_) => {
                let at = |c: &Community| c.hub.as_ref().map(|h| (h.domain.clone(), h.space));
                at(ours) == at(theirs)
            }
            Change::ReplicaSet(_) => {
                ours.replica_servers.is_subset(&theirs.replica_servers)
                    && (theirs.replicas_on_homes || !ours.replicas_on_homes)
            }
            Change::LostBranch(_) => {
                let end = |c: &Community| {
                    let carried = c.carried.as_ref()?;
                    Some(carried.end()?.head_hash)
                };
                end(ours) == end(theirs)
            }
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
impl Divergence {
    /// The server's log is read from `after` on, `entries` all of it.
    pub(crate) fn reads_on(
        &mut self,
        host: &mut DivergenceHost<'_>,
        after: u64,
        entries: Vec<Signed>,
    ) {
        let at = usize::try_from(after).unwrap();
        let base = Community::replay(&host.log()[..=at]).unwrap();
        let ours = host.community().cloned().unwrap();
        let mut onward = Box::new(Onward::new(base, ours, &host.log()[at + 1..]));
        for entry in &entries {
            onward.take(entry).unwrap();
        }
        self.parted(host, after, entries, onward);
    }
}

#[cfg(test)]
mod tests {
    use moose_core::community::{invite_code_hash, sign_entry};
    use moose_core::identity::{RecoveryKey, sign_recovery_change, sign_rotation};
    use moose_core::keys::SigningKey;

    use super::*;
    use crate::names::names_keys::document_for;
    use crate::names::names_keys::{Read, channel};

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
            (
                r.e.divergence.restoring.parted,
                r.e.divergence.restoring.split,
            ) = (None, None);
            r.e.found_to_differ();
            r.e.divergence.restoring.split = None;
            r.e.reads_on(self.after, self.entries.clone());
            r.log().head_hash == self.state.head_hash
        }
    }

    fn lacks(r: &Read) -> WentOn {
        r.e.went_on().unwrap()
    }

    fn goes_on(r: &mut Read) -> bool {
        let shown = r.e.went_on().unwrap_or_default();
        r.e.go_on(&shown.id)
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
                assert_eq!((is.missing.len(), is.others), (1, 0), "{case} {is:?}");
                assert_eq!(is.missing[0].again, Again::Here, "{case}");
                assert!(asked(&r).is_empty(), "{case}");
                assert!(goes_on(&mut r));
                r.e.divergence.restoring.split = None;
                r.e.reads_on(there.after, there.entries.clone());
            }
            assert_eq!(r.log().head_hash, there.state.head_hash, "{case}");
            assert_eq!(asked(&r), Vec::from_iter(again), "{case}");
            assert!(r.e.divergence.lost_before.is_empty(), "{case}");
        }
    }

    /// Nobody is asked where the server lacks only names, looks and others'
    /// new invites. Every other kind of change asks.
    #[test]
    fn only_what_takes_nothing_and_decides_nothing_is_passed_over() {
        let community = |set| Change::SetCommunity(set);
        for (what, asks) in [
            ("a name", false),
            ("a look", false),
            ("a channel's name", false),
            ("another's invite", false),
            ("own invite", true),
            ("a new role", true),
            ("a new channel", true),
            ("a role given", true),
            ("somebody joined", true),
            ("somebody unbanned", true),
            ("a copy", true),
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
                "a copy" => (
                    &by,
                    Change::ReplicaSet(pb::ReplicaSet {
                        add: vec!["b.example".into()],
                        homes: pb::ReplicaHomes::Off as i32,
                        ..Default::default()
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
                assert_eq!(is.missing.len() + is.others, 1, "{what} {is:?}");
            }
        }
    }

    /// The person's yes is to what was shown: where the server lacks more by
    /// the time it is followed, they are asked again, and not where it lacks
    /// less.
    #[test]
    fn going_on_holds_for_no_more_than_was_shown() {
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
            let named = |r: &Read| lacks(r).missing.iter().map(|m| m.count).sum::<usize>();
            assert_eq!(named(&r), 2);
            assert!(goes_on(&mut r));
            r.e.divergence.restoring.split = None;
            match more {
                // By when it is read, the role has that permission again.
                true => there.write(&by, edits(others, B)),
                false => there.write(&by, kick(eve.public())),
            };
            r.e.reads_on(there.after, there.entries.clone());
            let followed = r.log().head_hash == there.state.head_hash;
            assert_eq!(followed, !more);
            if more {
                assert_eq!(named(&r), 3);
                // Nor does it hold for the next time it is read.
                assert!(!there.is_read(&mut r));
            }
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
        assert!(r.e.divergence.restoring.split.is_some());
        let looks = |r: &Read| {
            let is = r.e.went_on();
            is.is_none_or(|is| is.looking && !is.readable)
        };
        // Longer than the person is left without a word.
        let later = r.e.now_ms() + crate::divergence::split::LOOKS_MS;
        r.e.tick(later);
        assert!(r.e.went_on().is_some() && looks(&r));
        assert!(!goes_on(&mut r));
        for _ in 0..3 {
            r.e.split_read(None);
            assert!(r.e.divergence.restoring.split.is_none() && looks(&r));
            let at = r.e.restoring_wakeup().unwrap();
            r.e.tick(at);
            assert!(r.e.divergence.restoring.split.is_some(), "asked again");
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
        assert!(goes_on(&mut r));
        r.e.divergence.restoring.split = None;
        r.e.reads_on(there.after, there.entries.clone());
        assert_eq!(asked(&r), [kick(new.public())]);
    }

    /// What `r` is told was done by nobody who may, and what it undoes once
    /// its person goes on.
    fn undue(there: &There, r: &mut Read) -> (Vec<(String, Again)>, Vec<Change>) {
        assert!(!there.is_read(r), "never in silence");
        let is = lacks(r);
        let told = is.missing.iter().filter(|m| m.undue);
        let told = told.map(|m| (m.text.clone(), m.again.clone())).collect();
        assert!(goes_on(r));
        r.e.divergence.restoring.split = None;
        r.e.reads_on(there.after, there.entries.clone());
        assert_eq!(r.log().head_hash, there.state.head_hash);
        (told, asked(r))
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
    /// a server that was put back to before the offer was ended.
    #[test]
    fn an_offer_taken_back_and_taken_up_there_is_named() {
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
        let (told, asks) = undue(&there, &mut r);
        let [(text, again)] = &told[..] else {
            panic!("{told:?}");
        };
        assert!(text.contains("took over the community"), "{text}");
        assert_eq!((again, asks), (&Again::Nobody, vec![]));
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
            let (told, asks) = undue(&there, &mut r);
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
            devices: vec![],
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
        let (told, _) = undue(&there, &mut r);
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
            let (told, asks) = undue(&there, &mut r);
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
        assert!(is.missing.iter().all(|m| !m.undue), "{is:?}");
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
        let (told, asks) = undue(&there, &mut r);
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
        let recovery = RecoveryKey::generate();
        let mut r = Read::owned_with(&recovery);
        let by = r.owner_key();
        let [mallory, eve, ada] = [(); 3].map(|()| SigningKey::generate());
        let (admins, helpers) = with_mallory(&mut r, &mallory);
        r.admit(&eve);
        r.admit(&ada);
        let many: Vec<SigningKey> = (0..22).map(|_| SigningKey::generate()).collect();
        for one in &many {
            r.admit(one);
            r.write(&by, of(one, &[admins]), None);
        }
        let offer = r.log().offer(&recovery, &ada.public()).unwrap();
        r.write(&by, Change::SetCommunity(offer), None);
        let mut there = There::at(&r);
        for one in &many {
            r.write(&by, of(one, &[]), None);
        }
        r.write(&by, kick(mallory.public()), None);
        let from = by.public().to_vec();
        r.write(&ada, Change::TakeOver(pb::TakeOver { from }), None);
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
        assert!(texts[0].ends_with("became the owner"), "{texts:?}");
        assert!(texts[2].ends_with(" removed Mallory"), "{texts:?}");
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
        assert_eq!(lines.count(), LISTED, "{texts:?}");
        assert_eq!((is.others, is.others_done), (0, 25 + 22 - made));
        assert!(is.others_done > 0);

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
        assert_eq!((made.count, is.others, is.others_done), (25, 0, 0));
    }

    /// Whoever goes on doing there what they may not keeps nobody from going
    /// on, and so from removing them; what they did meanwhile is undone and
    /// told. Something of another weight is asked about, once.
    #[test]
    fn whoever_goes_on_without_a_right_keeps_nobody_from_going_on() {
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
        assert!(r.e.go_on(&shown), "what they saw still holds");
        // As the server's log is read again.
        let follows = |r: &mut Read, there: &There| {
            r.e.divergence.restoring.split = None;
            r.e.reads_on(there.after, there.entries.clone());
            r.log().head_hash == there.state.head_hash
        };
        let again = |r: &mut Read, there: &There, what: &str| {
            assert!(!follows(r, there), "{what}");
            assert!(goes_on(r), "{what}");
        };
        there.write(&mallory, of(&eve, &[helpers]));
        again(&mut r, &there, "somebody is made an administrator");
        there.write(&dave, channel("dave"));
        again(&mut r, &there, "by somebody else");
        let one = SigningKey::generate();
        there.write(&one, joins(&one, &[3]));
        again(&mut r, &there, "somebody got in");
        // More of the same, also by others who came by that way.
        for n in 20..30_u8 {
            there.write(&mallory, invites(&[n]));
            let one = SigningKey::generate();
            there.write(&one, joins(&one, &[n]));
        }
        there.write(&mallory, channel("light"));
        r.e.events_mut().clear();
        assert!(follows(&mut r, &there), "{:?}", lacks(&r));
        let asks = asked(&r);
        assert_eq!(asks[0], kick(mallory.public()));
        let kicks = asks.iter().filter(|c| matches!(c, Change::Kick(_)));
        assert_eq!(kicks.count(), 12);
        let ends = asks.iter().filter(|c| matches!(c, Change::RevokeInvite(_)));
        assert_eq!(ends.count(), 20);
        let told: Vec<&String> = { r.e.events().iter() }
            .filter_map(|e| match e {
                Event::ChangeLost { message } => Some(message),
                _ => None,
            })
            .collect();
        let is_told = |text: &str| told.iter().any(|m| m.contains(text));
        assert!(
            is_told("made an invite that still works (10 times). That was"),
            "{told:?}"
        );
        assert!(is_told("made the channel light."), "{told:?}");
    }

    /// However much was written there, whoever knows what is missing can go
    /// on: one person could write that much.
    #[test]
    fn a_server_that_took_more_than_twenty_thousand_entries_since_can_be_gone_on_with() {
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
        let head = pb::Head {
            sequence: there.state.head_sequence,
            hash: there.state.head_hash.to_vec(),
            ..Default::default()
        };
        let reads = |r: &mut Read| {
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
        reads(&mut r);
        let is = lacks(&r);
        assert!(is.readable);
        assert!(is.missing.iter().any(|m| m.count == 20_500), "{is:?}");
        assert!(
            is.missing
                .iter()
                .any(|m| m.text.contains("an administrator"))
        );
        // A press reads it anew.
        assert!(goes_on(&mut r));
        reads(&mut r);
        assert_eq!(r.log().head_hash, there.state.head_hash);
        assert_eq!(asked(&r)[0], kick(mallory.public()));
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
        let (told, _) = undue(&there, &mut r);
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
        let (told, _) = undue(&there, &mut r);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].0.ends_with("changed 2 other things"), "{told:?}");
    }

    /// Nobody is told to ask whoever did there what they may not, nor whom
    /// they gave the right to help.
    #[test]
    fn nobody_is_told_to_ask_whoever_may_not_do_it() {
        for helps in [false, true] {
            let mut r = Read::joined();
            let by = r.owner_key();
            let [mallory, eve, ada, cara] = [(); 4].map(|()| SigningKey::generate());
            let (admins, helpers) = with_mallory(&mut r, &mallory);
            for (one, name) in [(&eve, "Eve"), (&ada, "Ada"), (&cara, "Cara")] {
                comes_as(&mut r, one, name);
            }
            r.write(&by, of(&ada, &[admins]), None);
            let mut there = There::at(&r);
            r.write(&by, of(&mallory, &[]), None);
            r.write(&by, kick(cara.public()), None);
            if !helps {
                r.write(&by, of(&ada, &[]), None);
            }
            there.write(&mallory, of(&eve, &[helpers]));
            assert!(!there.is_read(&mut r));
            let is = lacks(&r);
            let asked: Vec<&Vec<String>> = { is.missing.iter() }
                .filter_map(|m| match &m.again {
                    Again::Ask(who) => Some(who),
                    _ => None,
                })
                .collect();
            assert!(asked.len() >= 3, "{is:?}");
            for name in ["Mallory", "Eve", "Ada", "Someone"] {
                let named = asked.iter().any(|who| who.iter().any(|who| who == name));
                let may = name == "Someone" || helps && name == "Ada";
                assert_eq!(named, may, "{name} {is:?}");
            }
        }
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
        let (told, _) = undue(&there, &mut r);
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
        r.e.divergence.restoring.split_looked = true;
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
