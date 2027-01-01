//! Members' statuses in this place: what the others say of themselves, and
//! what the app has this member say; and the round trips the member devices
//! shared, kept to place a conversation's hub ([`moose_core::placement`]).
//!
//! The app keeps the person's choice for all their devices and gives it here
//! once it has read it ([`Engine::set_status`]); this module brings what the
//! server holds in step with it. The newer choice stays, and of several
//! devices one posts. Whether the member appears offline is the server's to
//! keep, since it tells the others who is connected.
//!
//! The statuses, the rows and measurements they are kept in, and what this
//! connection read or posted are private here. The engine reaches them only
//! through its own methods, and the presence logic reads and changes engine
//! state through [`host::PresenceHost`] (which gives the inputs it reads and
//! the effects it asks for); the `impl Engine` wrappers in this file still
//! have full access to the engine's fields.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::keys::PublicKey;
use moose_core::member::is_member_address;
use moose_core::names;
use moose_core::status::{self, SEALED_BYTES, Status};
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::member_status::State;
use moose_proto::v1::{self as pb, ErrorCode};

use crate::random_below;
use crate::{Engine, Event, Keep, Pending};
use host::{PresenceHost, PresenceView};
pub(crate) use placement::Measured;

mod host;
mod placement;
mod replies;

/// How many held statuses one request names.
const PAGE: usize = 500;
/// Above this many members the statuses are asked for within
/// [`SPREAD_MS`], at random, and going away by itself isn't posted.
const MANY: usize = 1_000;
const SPREAD_MS: u64 = 30_000;
/// What every device of a person would post at once, each posts within this,
/// at random, unless another was faster.
const TURN_MS: u64 = 3_000;
/// How long going away by itself holds, and how much of it is left when it
/// is posted again: it ends though no updated app is there to say so.
const AWAY_SECONDS: u64 = 4 * 3_600;
const AWAY_LEFT_SECONDS: u64 = 3_600;
/// Pauses before a refused request is made again.
const LIMITED_MS: u64 = 10_000;
const AGAIN_MS: u64 = 60_000;
/// How often the same status is posted within a minute, and how long it then
/// waits: a server that goes on giving out an older one would otherwise have
/// it posted without end.
const POSTS: u32 = 4;
const POSTS_WITHIN_MS: u64 = 60_000;
const POSTED_OFTEN_MS: u64 = 60 * 60 * 1000;
/// How long a server that wasn't told whether its member appears offline
/// waits for it, and this device before it lets on that it is there.
pub(crate) const UNDECIDED_MS: u64 = 10_000;

/// Where a [`Wish`] comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The person has just chosen it on this device.
    Chosen,
    /// Read, on this connection, from what all their devices share.
    Read,
    /// Kept here from before: another device may have changed it since. It
    /// hides this member, but neither shows them nor is posted.
    Kept,
}

/// What the app has this member show here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    /// `None`: nothing (someone they blocked is here). Its `changed_at` is
    /// when it was chosen.
    pub status: Option<Status>,
    /// The others are told they are offline.
    pub hidden: bool,
    /// Its state is Away only because no device is in use, or Online again
    /// since one is: the first of them posts it, for a few hours.
    pub automatic: bool,
}

struct Row {
    tag: Vec<u8>,
    sealed: Vec<u8>,
    /// What it opened to.
    opened: Option<Status>,
}

/// Who is online, as far as this connection knows.
#[derive(Default)]
pub(crate) struct Online {
    /// Members with a device connected, as the server last said.
    pub(crate) members: BTreeSet<PublicKey>,
    /// Who is online was asked on this connection.
    pub(crate) asked: bool,
    /// The server answered that on this connection: `online` is known.
    pub(crate) known: bool,
}

/// Who is there, what the members say of themselves, and the round trips
/// their devices shared.
#[derive(Default)]
pub(crate) struct Presence {
    pub(crate) online: Online,
    pub(crate) measured: Measured,
    pub(crate) statuses: Box<Statuses>,
}

#[derive(Default)]
pub(crate) struct Statuses {
    /// The app shows and sets statuses ([`Engine::use_statuses`]).
    used: bool,
    /// This server keeps them.
    served: bool,
    rows: BTreeMap<PublicKey, Row>,
    /// When the newest one seen of each member was set, and by which of
    /// their devices: an older one served again isn't shown.
    newest: BTreeMap<PublicKey, (u64, PublicKey)>,
    reading: Reading,
    /// Some may open now that didn't.
    reopen: bool,
    /// When the next part of one ends, Unix seconds by the server's clock.
    ends_at: Option<u64>,
    wish: Option<(Wish, Source)>,
    /// Chosen on this device, and its words aren't there yet.
    owed: Option<Status>,
    /// Its own went out meanwhile under an older one.
    under_older: bool,
    /// Another device may post the same before this time.
    turn_at: u64,
    posting: bool,
    again_at: u64,
    /// How often the status wished for was posted since the time given, and
    /// until when it isn't.
    posts: (u64, u32),
    rests_until: u64,
    /// Whether the server says this member is offline, where it told.
    pub(crate) hidden: Option<bool>,
    /// Since when this connection is signed in (ms).
    since: Option<u64>,
    /// A text of this member's own was seen here.
    pub(crate) introduced: bool,
    idle: bool,
    idle_told: bool,
}

/// How far this connection has read what the server holds.
#[derive(Default)]
enum Reading {
    #[default]
    Not,
    /// This member's own, first.
    Own,
    /// Its own is known. The rest from after this key, at the time given;
    /// `asked`: it is on its way.
    Rest {
        after: Vec<u8>,
        at: u64,
        asked: bool,
    },
    All,
}

impl Statuses {
    pub(crate) fn disconnected(&mut self) {
        self.reading = Reading::Not;
        self.wish = None;
        self.posting = false;
        self.again_at = 0;
        self.hidden = None;
        self.since = None;
        self.idle_told = false;
        self.served = false;
    }

    /// Built anew, it is used as `before` was.
    pub(crate) fn goes_on_as(&mut self, before: &Self) {
        self.used = before.used;
        self.idle = before.idle;
    }

    fn count_post(&mut self, now: u64) {
        let (since, count) = self.posts;
        self.posts = if now < since + POSTS_WITHIN_MS {
            (since, count + 1)
        } else {
            (now, 1)
        };
        if self.posts.1 >= POSTS {
            self.posts = (0, 0);
            self.rests_until = now + POSTED_OFTEN_MS;
        }
    }

    /// What the server has of `member`, where it opens and none newer was
    /// seen here.
    fn there(&self, member: &PublicKey) -> Option<&Status> {
        let there = self.rows.get(member)?.opened.as_ref()?;
        (!self.outdated(member)).then_some(there)
    }

    /// Whether what the server has of `member` is older than one seen here.
    fn outdated(&self, member: &PublicKey) -> bool {
        let there = self.rows.get(member).and_then(|r| r.opened.as_ref());
        there
            .zip(self.newest.get(member))
            .is_some_and(|(there, (at, _))| there.changed_at < *at)
    }

    fn own_known(&self) -> bool {
        matches!(self.reading, Reading::Rest { .. } | Reading::All)
    }

    /// Whether this member is to appear offline, as far as the app knows:
    /// what it kept from before says only that they do.
    fn wished_hidden(&self) -> Option<bool> {
        let (wish, from) = self.wish.as_ref()?;
        (wish.hidden || *from != Source::Kept).then_some(wish.hidden)
    }

    pub(crate) fn reopen(&mut self) {
        self.reopen = true;
    }

    #[cfg(test)]
    pub(crate) fn is_reopened(&self) -> bool {
        self.reopen
    }
}

/// `status` as it counts at `now` (Unix seconds): a part whose time is over
/// is as if never set.
fn settled(status: &Status, now: u64) -> Status {
    let mut s = status.clone();
    s.state = status.state_at(now);
    if s.state != status.state {
        s.state_until = 0;
    }
    if s.text_until != 0 && now >= s.text_until {
        s.text_until = 0;
        s.text.clear();
        s.emoji.clear();
    }
    s
}

/// Whether `shown` already says what `wish` asks for.
fn agrees(wish: &Wish, shown: &Status, now: u64) -> bool {
    let Some(wanted) = &wish.status else {
        return false;
    };
    let wanted = settled(wanted, now);
    if wish.automatic {
        same_words(&wanted, shown) && wanted.state == shown.state
    } else {
        wanted.says(shown)
    }
}

/// Whether `shown` is what `wanted` was before it changed by itself: its
/// words, and no state the person chose for good.
fn only_lapsed(wanted: &Status, shown: &Status) -> bool {
    let by_itself = match shown.state {
        State::Online => true,
        State::Away => shown.state_until != 0,
        State::DoNotDisturb => false,
    };
    by_itself && same_words(wanted, shown)
}

fn same_words(a: &Status, b: &Status) -> bool {
    (&a.text, &a.emoji, a.text_until, a.own_text) == (&b.text, &b.emoji, b.text_until, b.own_text)
}

/// The key before `key`, so that a range after it starts with `key`.
fn before(key: &PublicKey) -> Vec<u8> {
    let mut bytes = key.to_vec();
    for byte in bytes.iter_mut().rev() {
        let (less, borrow) = byte.overflowing_sub(1);
        *byte = less;
        if !borrow {
            break;
        }
    }
    bytes
}

impl Statuses {
    /// The app shows and sets statuses, so they are read, and the server is
    /// told when it isn't known yet whether this member appears offline.
    /// Call it before connecting.
    fn use_statuses(&mut self) {
        self.used = true;
    }

    /// What this member shows here, and where the app has it from. Before a
    /// connection it may give what it kept, so that whoever appears offline
    /// stays so; then, on every connection, what it read since signing in
    /// there: until then nothing is posted, and nobody is shown again.
    fn set_status(&mut self, host: &mut PresenceHost<'_>, wish: Wish, from: Source, now_ms: u64) {
        host.set_time(now_ms);
        let view = host.view();
        // What was read before this connection may have changed since.
        let from = match from {
            Source::Read if !view.signed_in() => Source::Kept,
            from => from,
        };
        let same = |(before, _): &(Wish, Source)| {
            let words = match (&before.status, &wish.status) {
                (Some(a), Some(b)) => a.state == b.state && same_words(a, b),
                (a, b) => a.is_none() && b.is_none(),
            };
            words && before.hidden == wish.hidden
        };
        if from == Source::Chosen || !self.wish.as_ref().is_some_and(same) {
            (self.posts, self.rests_until) = ((0, 0), 0);
        }
        match from {
            Source::Chosen => {
                self.owed.clone_from(&wish.status);
                self.again_at = 0;
            }
            // Another device's choice has come after the one owed.
            Source::Read
                if (self.owed.as_ref())
                    .is_some_and(|o| wish.status.as_ref().is_none_or(|w| !o.says(w))) =>
            {
                self.owed = None;
            }
            _ => {}
        }
        // One device of several posts what all of them learn.
        let wait = if from == Source::Chosen {
            0
        } else {
            random_below(TURN_MS)
        };
        self.turn_at = view.now_ms() + wait;
        self.wish = Some((wish, from));
        self.raise_wish(&view);
        let me = view.identity();
        self.own_settled(&view, &me);
    }

    /// Whether this device is used, in the space 0 of its account's home,
    /// which tells the account's devices whether any is
    /// ([`Event::AccountActivity`]).
    fn set_idle(&mut self, host: &mut PresenceHost<'_>, idle: bool, now_ms: u64) {
        host.set_time(now_ms);
        self.idle = idle;
    }

    /// Whether this server keeps statuses; false before signing in.
    fn statuses_served(&self) -> bool {
        self.served
    }

    /// Whether the server tells others this member is offline; `None`
    /// before it said.
    fn status_hidden(&self) -> Option<bool> {
        self.hidden
    }

    /// What `member` says of themselves now; `None` where they said
    /// nothing, or nothing that counts.
    fn status_of(&self, view: &PresenceView<'_>, member: &PublicKey) -> Option<Status> {
        let status = self.there(member)?;
        Some(settled(status, view.server_now()))
    }

    /// What the server is told at sign-in.
    fn hidden_said(&self) -> pb::Hidden {
        if !self.used {
            return pb::Hidden::No;
        }
        match self.wished_hidden() {
            None => pb::Hidden::NotKnown,
            Some(true) => pb::Hidden::Yes,
            Some(false) => pb::Hidden::No,
        }
    }

    #[cfg(test)]
    fn seem_offline(&mut self) {
        self.hidden = Some(true);
    }

    /// As right after signing in, before the app said whether they do.
    #[cfg(test)]
    fn seem_undecided(&mut self, view: &PresenceView<'_>) {
        (self.used, self.hidden) = (true, None);
        self.since = Some(view.now_ms());
    }

    /// Whether this member appears offline; `None` while that isn't known
    /// and still may be.
    fn appears_offline(&self, view: &PresenceView<'_>) -> Option<bool> {
        if let Some(hidden) = self.wished_hidden() {
            return Some(hidden);
        }
        let undecided = self
            .since
            .is_some_and(|at| view.now_ms() < at.saturating_add(UNDECIDED_MS));
        match self.hidden {
            Some(true) => Some(true),
            _ if self.used && undecided => None,
            _ => Some(false),
        }
    }

    /// When [`Engine::appears_offline`] stops waiting for the app (ms).
    fn statuses_undecided_until(&self, view: &PresenceView<'_>) -> Option<u64> {
        self.appears_offline(view)
            .is_none()
            .then_some(self.since? + UNDECIDED_MS)
    }

    /// Signed in.
    fn statuses_ready(&mut self, view: &PresenceView<'_>, served: bool, hidden: bool) {
        let relaying = view.relaying();
        // What the home that passes this on says is of itself; the hub's
        // refusal tells where it keeps none.
        self.served = served || relaying;
        self.hidden = (served && !relaying).then_some(hidden);
        self.since = Some(view.now_ms());
    }

    /// What the person chose on this device is newer than what the server is
    /// known to hold, whatever their devices' clocks say.
    fn raise_wish(&mut self, view: &PresenceView<'_>) {
        let me = view.identity();
        if !self.own_known() {
            return;
        }
        let there = self.there(&me).map(Status::chosen_at);
        let there = there.or_else(|| Some(self.newest.get(&me)?.0));
        let Some((wish, from)) = &mut self.wish else {
            return;
        };
        if *from == Source::Kept || *from == Source::Read && self.owed.is_none() {
            return;
        }
        if let (Some(status), Some(at)) = (&mut wish.status, there) {
            status.changed_at = status.changed_at.max(at.saturating_add(1));
        }
    }

    /// Whether this member's own row, sealed under an older names key, goes
    /// out again under the newest: it was set after that was named.
    fn reseals(&self, view: &PresenceView<'_>) -> bool {
        let row = self.rows.get(&view.identity());
        let (Some(c), Some(row)) = (view.community(), row) else {
            return false;
        };
        let Some(id) = c.names_key_newest else {
            return false;
        };
        // The key it would go out under: that one, or one that opens it.
        let Some(held) = view.newest_names_key_held() else {
            return false;
        };
        let step = c.names_steps.get(&names::check_of(&id));
        let after = step.is_some_and(|step| {
            let set = row.opened.as_ref().map_or(0, |s| s.changed_at);
            set / 1_000 > step.at
        });
        !row.sealed.starts_with(&names::check(&held))
            && view.names_keys().get(&id).is_some()
            && (after || self.under_older)
    }

    /// Reads and posts what is due.
    fn statuses_due(&mut self, host: &mut PresenceHost<'_>) {
        if !host.view().signed_in() {
            return;
        }
        if host.view().space() == 0 && self.served && self.idle != self.idle_told {
            let idle = self.idle;
            self.idle_told = idle;
            host.request(Pending::Idle, Request::SetIdle(pb::SetIdle { idle }));
        }
        if !host.view().member() || !self.used {
            return;
        }
        if std::mem::take(&mut self.reopen) {
            self.reopen_statuses(host);
        }
        let server_now = host.view().server_now();
        if self.ends_at.is_some_and(|at| server_now >= at) {
            self.next_end(&host.view());
            host.event(Event::StatusesChanged);
        }
        if !self.served {
            return;
        }
        host.look_for_names_key();
        self.read_statuses(host);
        self.post_status(host);
    }

    // -- Reading ------------------------------------------------------------

    fn read_statuses(&mut self, host: &mut PresenceHost<'_>) {
        let me = host.view().identity();
        let (after, through) = match &mut self.reading {
            reading @ Reading::Not => {
                *reading = Reading::Own;
                (before(&me), me.to_vec())
            }
            Reading::Rest { after, at, asked } if !*asked && host.view().now_ms() >= *at => {
                *asked = true;
                (after.clone(), Vec::new())
            }
            _ => return,
        };
        let within = |k: &&PublicKey| {
            k.as_bytes().as_slice() > after.as_slice()
                && (through.is_empty() || k.as_bytes().as_slice() <= through.as_slice())
        };
        let mut held: Vec<PublicKey> = self
            .rows
            .keys()
            .filter(within)
            .take(PAGE + 1)
            .copied()
            .collect();
        let more = held.len() > PAGE;
        held.truncate(PAGE);
        let through = match held.last() {
            Some(last) if more => last.to_vec(),
            _ => through,
        };
        let have = held.iter().map(|k| self.rows[k].tag.clone());
        let have = have.collect();
        host.request(
            Pending::Statuses {
                after: after.clone(),
                through: through.clone(),
                held,
            },
            Request::GetStatuses(pb::GetStatuses {
                after,
                through,
                have,
            }),
        );
    }

    fn statuses_read(
        &mut self,
        host: &mut PresenceHost<'_>,
        after: Vec<u8>,
        through: Vec<u8>,
        held: Vec<PublicKey>,
        answer: pb::Statuses,
    ) {
        // An empty one: all that was asked for.
        let reached = if answer.through.is_empty() {
            through
        } else {
            answer.through
        };
        let within = |k: &PublicKey| reached.is_empty() || k.to_vec() <= reached;
        for (i, member) in held.iter().enumerate() {
            let kept = answer
                .kept
                .get(i / 8)
                .is_some_and(|byte| byte >> (i % 8) & 1 == 1);
            if !kept && within(member) {
                self.rows.remove(member);
            }
        }
        for row in answer.rows {
            self.take_status(host, row);
        }
        let first = matches!(self.reading, Reading::Own);
        let view = host.view();
        self.reading = if first {
            let many = view.community().is_some_and(|c| c.members.len() > MANY);
            let wait = if many { random_below(SPREAD_MS) } else { 0 };
            Reading::Rest {
                after: Vec::new(),
                at: view.now_ms() + wait,
                asked: false,
            }
        } else if reached.is_empty() || reached <= after {
            Reading::All
        } else {
            Reading::Rest {
                after: reached,
                at: 0,
                asked: false,
            }
        };
        if first {
            self.raise_wish(&view);
            let me = view.identity();
            self.own_settled(&view, &me);
        }
        self.next_end(&view);
        host.event(Event::StatusesChanged);
    }

    /// The server didn't give them.
    fn statuses_refused(&mut self, view: &PresenceView<'_>, code: ErrorCode) {
        let first = matches!(self.reading, Reading::Own);
        match code {
            ErrorCode::Unavailable | ErrorCode::Internal => {
                let at = view.now_ms() + AGAIN_MS;
                match &mut self.reading {
                    // The rest brings this member's own too.
                    reading if first => {
                        *reading = Reading::Rest {
                            after: Vec::new(),
                            at,
                            asked: false,
                        };
                    }
                    Reading::Rest {
                        at: next, asked, ..
                    } => {
                        *next = at;
                        *asked = false;
                    }
                    _ => {}
                }
            }
            // It keeps none.
            _ => self.served = false,
        }
    }

    /// One changed.
    fn status_changed(&mut self, host: &mut PresenceHost<'_>, row: pb::StatusRow) {
        if self.used {
            self.take_status(host, row);
            self.next_end(&host.view());
            host.event(Event::StatusesChanged);
        }
    }

    fn take_status(&mut self, host: &mut PresenceHost<'_>, row: pb::StatusRow) {
        let Ok(member) = PublicKey::from_bytes(&row.member) else {
            return;
        };
        let known = |c: &moose_core::community::Community| c.members.contains_key(&member);
        if !host.view().community().is_some_and(known) {
            return;
        }
        if row.sealed.len() != SEALED_BYTES || row.tag.len() > 32 {
            self.rows.remove(&member);
            return;
        }
        let row = Row {
            tag: row.tag,
            opened: None,
            sealed: row.sealed,
        };
        self.rows.insert(member, row);
        self.open_status(host, &member);
    }

    fn open_status(&mut self, host: &mut PresenceHost<'_>, member: &PublicKey) {
        let Some(row) = self.rows.get_mut(member) else {
            return;
        };
        let opened = {
            let view = host.view();
            let Some(c) = view.community() else {
                return;
            };
            status::open_signed(c, view.names_keys(), member, &row.sealed)
        };
        let mut newer = false;
        if let Some((status, device)) = &opened {
            let newest = self.newest.get(member);
            if newest.is_none_or(|(at, _)| *at < status.changed_at) {
                let set = (status.changed_at, *device);
                self.newest.insert(*member, set);
                newer = true;
            }
        }
        row.opened = opened.map(|(status, _)| status);
        if newer {
            host.keep(Keep::Soon);
        }
        self.own_settled(&host.view(), member);
    }

    /// The newest one seen of each member, for the saved state.
    fn statuses_seen(&self) -> Vec<pb::StatusSeen> {
        let newest = self.newest.iter();
        let seen = newest.map(|(member, (at, device))| pb::StatusSeen {
            member: member.to_vec(),
            changed_at: *at,
            device: device.to_vec(),
        });
        seen.collect()
    }

    /// Takes in what was saved of that, for whoever the log has now.
    fn statuses_were_seen(&mut self, view: &PresenceView<'_>, saved: &[pb::StatusSeen]) {
        let Some(c) = view.community() else { return };
        let seen = saved.iter().filter_map(|s| {
            let member = PublicKey::from_bytes(&s.member).ok()?;
            let device = PublicKey::from_bytes(&s.device).ok()?;
            let document = c.members.get(&member)?.identity.document();
            document.device(&device).ok()?;
            Some((member, (s.changed_at, device)))
        });
        self.newest = seen.collect();
    }

    /// Where what is there of this member's own is what this device wants,
    /// whichever device posted it, it is this one's from here on.
    fn own_settled(&mut self, view: &PresenceView<'_>, member: &PublicKey) {
        if *member != view.identity() {
            return;
        }
        let now = view.server_now();
        if !self.own_known() {
            return;
        }
        if self.outdated(member) {
            return;
        }
        let shown = self.there(member);
        let shown = shown.map_or_else(Status::default, |s| settled(s, now));
        let Some((wish, _)) = &mut self.wish else {
            return;
        };
        let same = agrees(wish, &shown, now);
        let Some(wanted) = &mut wish.status else {
            return;
        };
        let settled = settled(wanted, now);
        if same || only_lapsed(&settled, &shown) {
            wanted.changed_at = wanted.changed_at.max(shown.chosen_at());
        }
        if same_words(&settled, &shown) {
            self.owed = None;
        }
    }

    fn reopen_statuses(&mut self, host: &mut PresenceHost<'_>) {
        let shut: Vec<PublicKey> = self
            .rows
            .iter()
            .filter(|(_, row)| row.opened.is_none())
            .map(|(member, _)| *member)
            .collect();
        for member in &shut {
            self.open_status(host, member);
        }
        if !shut.is_empty() {
            self.next_end(&host.view());
            host.event(Event::StatusesChanged);
        }
    }

    /// After an entry of the log: whoever is out has no status here, and one
    /// counts by the devices its member has now.
    fn statuses_after(&mut self, host: &mut PresenceHost<'_>, entry: &pb::CommunityEntry) {
        if self.rows.is_empty() && self.newest.is_empty() {
            return;
        }
        let opened = {
            let view = host.view();
            let Some(c) = view.community() else { return };
            match &entry.change {
                Some(
                    Change::Kick(_) | Change::Ban(_) | Change::Leave(_) | Change::RotateIdentity(_),
                ) => {
                    let members: BTreeSet<_> = c.members.keys().collect();
                    self.rows.retain(|k, _| members.contains(k));
                    self.newest.retain(|k, _| members.contains(k));
                    None
                }
                Some(Change::UpdateIdentity(_)) => {
                    let Ok(author) = PublicKey::from_bytes(&entry.author) else {
                        return;
                    };
                    // Nor does one a device set that is gone outrank theirs.
                    let document = c.members.get(&author).map(|m| m.identity.document());
                    let newest = &mut self.newest;
                    if let (Some(document), Some((_, device))) = (document, newest.get(&author))
                        && document.device(device).is_err()
                    {
                        newest.remove(&author);
                    }
                    Some(author)
                }
                _ => None,
            }
        };
        if let Some(author) = opened {
            self.open_status(host, &author);
        }
    }

    fn next_end(&mut self, view: &PresenceView<'_>) {
        let now = view.server_now();
        let opened = self.rows.values().filter_map(|r| r.opened.as_ref());
        self.ends_at = opened
            .flat_map(|s| [s.state_until, s.text_until])
            .filter(|&at| at > now)
            .min();
    }

    // -- Posting --------------------------------------------------------------

    /// The status to post now, if any; within, `None` to take the one there
    /// away.
    fn status_to_post(&self, view: &PresenceView<'_>) -> Option<Option<Status>> {
        let me = view.identity();
        let ((wish, from), c) = (self.wish.as_ref()?, view.community()?);
        if !self.own_known() || *from == Source::Kept {
            return None;
        }
        let row = self.rows.get(&me);
        let Some(wanted) = &wish.status else {
            return row.map(|_| None);
        };
        // The app checks that first; none could be sealed, however often.
        if !wanted.fits() {
            return None;
        }
        // The members don't know yet who this one is.
        let own = c.members.get(&me)?.identity.document();
        if is_member_address(&own.address) && !self.introduced {
            return None;
        }
        view.newest_names_key_held()?;
        if self
            .waits_for_key(view)
            .is_some_and(|at| view.now_ms() < at)
        {
            return None;
        }
        // One older than others saw shows nobody anything, whatever it says:
        // a server restored from a backup has it.
        let outdated = self.outdated(&me);
        let reseals = !wish.hidden && (outdated || self.reseals(view));
        let now = view.server_now();
        let mut wanted = settled(wanted, now);
        let there = self.there(&me);
        let shown = there.map_or_else(Status::default, |s| settled(s, now));
        let words = same_words(&wanted, &shown);
        if wish.hidden {
            // Only what the person does shows them to be there.
            if self.owed.is_none() || words && !outdated {
                return None;
            }
        } else if wish.automatic {
            let away = wanted.state == State::Away;
            let holds =
                !away || shown.state_until == 0 || shown.state_until > now + AWAY_LEFT_SECONDS;
            if agrees(wish, &shown, now) && holds && !reseals {
                return None;
            }
            if c.members.len() > MANY && words && !reseals {
                return None;
            }
            wanted.state_until = if away { now + AWAY_SECONDS } else { 0 };
        } else if agrees(wish, &shown, now) && !reseals {
            return None;
        }
        let newest = self.newest.get(&me).map_or(0, |(at, _)| *at);
        if there.is_some_and(|t| t.chosen_at() > wanted.changed_at) {
            // Another device's choice is newer; this one hears of it. What
            // changed by itself since the choice counts as of the choice.
            return None;
        }
        let chosen_at = wanted.changed_at;
        wanted.changed_at = chosen_at.max(newest.saturating_add(1));
        wanted.raised = wanted.changed_at - chosen_at;
        Some(Some(wanted))
    }

    /// Until when a status waits for the log's newest names key (ms). Past
    /// that it goes out under the newest this device holds, and again once
    /// the other comes.
    fn waits_for_key(&self, view: &PresenceView<'_>) -> Option<u64> {
        Some(view.newest_missing()?.until())
    }

    /// Whether the server is to be told of appearing offline or not.
    fn hidden_to_post(&self) -> Option<bool> {
        let hidden = self.wished_hidden()?;
        (self.hidden != Some(hidden)).then_some(hidden)
    }

    fn post_status(&mut self, host: &mut PresenceHost<'_>) {
        if self.posting || host.view().now_ms() < self.again_at || host.view().is_reading() {
            return;
        }
        let hidden = self.hidden_to_post();
        // Shown again only together with what is to be seen then.
        if hidden == Some(false) && !self.own_known() {
            return;
        }
        let due = hidden.is_some() || host.view().now_ms() >= self.turn_at;
        let due = due && host.view().now_ms() >= self.rests_until;
        let status = self.status_to_post(&host.view()).filter(|_| due);
        if status.is_none() && hidden.is_none() {
            return;
        }
        let sealed = match &status {
            Some(Some(status)) => {
                let view = host.view();
                let (Some(c), Some(key)) = (view.community(), view.newest_names_key_held()) else {
                    return;
                };
                status::seal(c, &key, view.device_signing_key(), status)
            }
            Some(None) => Some(Vec::new()),
            None => None,
        };
        if sealed.is_none() && hidden.is_none() {
            // More than a status holds: the app checks that first.
            return;
        }
        if status.is_some() {
            self.under_older = host.view().newest_missing().is_some();
            self.count_post(host.view().now_ms());
        }
        let me = host.view().identity();
        let replaces = self.rows.get(&me).map(|r| r.tag.clone());
        self.posting = true;
        host.request(
            Pending::Status {
                sealed: sealed.clone(),
                hidden,
            },
            Request::SetStatus(pb::SetStatus {
                replaces: replaces.unwrap_or_default(),
                sealed,
                hidden,
            }),
        );
    }

    /// The server took it, or says what is there instead.
    fn status_kept(
        &mut self,
        host: &mut PresenceHost<'_>,
        sealed: Option<Vec<u8>>,
        hidden: Option<bool>,
        answer: pb::StatusKept,
    ) {
        self.posting = false;
        if hidden.is_some() {
            self.hidden = hidden;
        }
        let Some(sent) = sealed else {
            host.event(Event::StatusesChanged);
            return;
        };
        if answer.taken {
            self.owed = None;
        }
        let row = pb::StatusRow {
            member: host.view().identity().to_vec(),
            tag: answer.tag,
            sealed: if answer.taken { sent } else { answer.sealed },
        };
        self.status_changed(host, row);
    }

    fn status_refused(&mut self, view: &PresenceView<'_>, code: ErrorCode) {
        self.posting = false;
        let wait = if code == ErrorCode::RateLimited {
            LIMITED_MS
        } else {
            AGAIN_MS
        };
        self.again_at = view.now_ms() + wait;
    }

    /// A text of this member's own was seen here.
    fn seen_from(&mut self, view: &PresenceView<'_>, sender: &PublicKey) {
        if !self.introduced && *sender == view.identity() {
            self.introduced = true;
        }
    }

    /// When there is something to do next (ms).
    fn statuses_wakeup(&self, view: &PresenceView<'_>) -> Option<u64> {
        if !view.signed_in() || !view.member() || !self.used {
            return None;
        }
        let ahead = view.server_now().cast_signed() - view.now().cast_signed();
        let here = |at: u64| {
            let at = at.saturating_add_signed(-ahead).saturating_mul(1_000);
            view.waits_until(at)
        };
        let ends = self.ends_at.map(here);
        if !self.served {
            return ends;
        }
        let reads = match &self.reading {
            Reading::Rest { at, asked, .. } if !asked => Some(*at),
            _ => None,
        };
        let posts = (!self.posting && !view.is_reading())
            .then(|| {
                let hidden = self.hidden_to_post();
                if hidden.is_some_and(|h| h || self.own_known()) {
                    return Some(self.again_at);
                }
                self.status_to_post(view)
                    .map(|_| self.again_at.max(self.turn_at).max(self.rests_until))
            })
            .flatten();
        let key = self.waits_for_key(view).filter(|_| self.wish.is_some());
        let renews = self.wish.as_ref().map(|(wish, _)| wish);
        let renews = renews.filter(|w| w.automatic && !w.hidden);
        let renews = renews.and_then(|_| {
            let own = self.rows.get(&view.identity())?.opened.as_ref()?;
            let from = own.state_until.checked_sub(AWAY_LEFT_SECONDS)?;
            Some(here(from)).filter(|&at| at > view.now_ms())
        });
        ends.into_iter()
            .chain(reads)
            .chain(posts)
            .chain(renews)
            .chain(key.filter(|&at| at > view.now_ms()))
            .min()
    }
}

impl Engine {
    // Status callbacks can enqueue requests and events. PresenceHost swaps no
    // state back and never enters Statuses, so a callback cannot re-enter it;
    // still never call this while Statuses is already borrowed.
    fn with_statuses<T>(&mut self, f: impl FnOnce(&mut Statuses, &mut PresenceHost<'_>) -> T) -> T {
        let mut statuses = std::mem::take(&mut self.presence.statuses);
        let result = f(&mut statuses, &mut PresenceHost::new(self));
        self.presence.statuses = statuses;
        result
    }

    /// The app shows and sets statuses, so they are read, and the server is
    /// told when it isn't known yet whether this member appears offline.
    /// Call it before connecting.
    pub fn use_statuses(&mut self) {
        self.presence.statuses.use_statuses();
    }

    /// What this member shows here, and where the app has it from. Before a
    /// connection it may give what it kept, so that whoever appears offline
    /// stays so; then, on every connection, what it read since signing in
    /// there: until then nothing is posted, and nobody is shown again.
    pub fn set_status(&mut self, wish: Wish, from: Source, now_ms: u64) {
        self.with_statuses(|statuses, host| statuses.set_status(host, wish, from, now_ms));
        self.pump();
    }

    /// Whether this device is used, in the space 0 of its account's home,
    /// which tells the account's devices whether any is
    /// ([`Event::AccountActivity`]).
    pub fn set_idle(&mut self, idle: bool, now_ms: u64) {
        self.with_statuses(|statuses, host| statuses.set_idle(host, idle, now_ms));
        self.pump();
    }

    /// Whether this server keeps statuses; false before signing in.
    pub fn statuses_served(&self) -> bool {
        self.presence.statuses.statuses_served()
    }

    /// Whether the server tells others this member is offline; `None`
    /// before it said.
    pub fn status_hidden(&self) -> Option<bool> {
        self.presence.statuses.status_hidden()
    }

    /// What `member` says of themselves now; `None` where they said
    /// nothing, or nothing that counts.
    pub fn status_of(&self, member: &PublicKey) -> Option<Status> {
        self.presence
            .statuses
            .status_of(&PresenceView::new(self), member)
    }

    /// What the server is told at sign-in.
    pub(crate) fn hidden_said(&self) -> pb::Hidden {
        self.presence.statuses.hidden_said()
    }

    #[cfg(test)]
    pub(crate) fn seem_offline(&mut self) {
        self.presence.statuses.seem_offline();
    }

    /// As right after signing in, before the app said whether they do.
    #[cfg(test)]
    pub(crate) fn seem_undecided(&mut self) {
        self.with_statuses(|statuses, host| statuses.seem_undecided(&host.view()));
    }

    /// Whether this member appears offline; `None` while that isn't known
    /// and still may be.
    pub(crate) fn appears_offline(&self) -> Option<bool> {
        self.presence
            .statuses
            .appears_offline(&PresenceView::new(self))
    }

    /// When [`Engine::appears_offline`] stops waiting for the app (ms).
    pub(crate) fn statuses_undecided_until(&self) -> Option<u64> {
        self.presence
            .statuses
            .statuses_undecided_until(&PresenceView::new(self))
    }

    /// Signed in.
    pub(crate) fn statuses_ready(&mut self, served: bool, hidden: bool) {
        self.with_statuses(|statuses, host| statuses.statuses_ready(&host.view(), served, hidden));
    }

    /// Reads and posts what is due.
    pub(crate) fn statuses_due(&mut self) {
        self.with_statuses(|statuses, host| statuses.statuses_due(host));
    }

    pub(crate) fn statuses_read(
        &mut self,
        after: Vec<u8>,
        through: Vec<u8>,
        held: Vec<PublicKey>,
        answer: pb::Statuses,
    ) {
        self.with_statuses(|statuses, host| {
            statuses.statuses_read(host, after, through, held, answer)
        });
    }

    /// The server didn't give them.
    pub(crate) fn statuses_refused(&mut self, code: ErrorCode) {
        self.with_statuses(|statuses, host| statuses.statuses_refused(&host.view(), code));
    }

    /// One changed.
    pub(crate) fn status_changed(&mut self, row: pb::StatusRow) {
        self.with_statuses(|statuses, host| statuses.status_changed(host, row));
    }

    /// The newest one seen of each member, for the saved state.
    pub(crate) fn statuses_seen(&self) -> Vec<pb::StatusSeen> {
        self.presence.statuses.statuses_seen()
    }

    /// Takes in what was saved of that, for whoever the log has now.
    pub(crate) fn statuses_were_seen(&mut self, saved: &[pb::StatusSeen]) {
        self.with_statuses(|statuses, host| statuses.statuses_were_seen(&host.view(), saved));
    }

    /// After an entry of the log: whoever is out has no status here, and one
    /// counts by the devices its member has now.
    pub(crate) fn statuses_after(&mut self, entry: &pb::CommunityEntry) {
        self.with_statuses(|statuses, host| statuses.statuses_after(host, entry));
    }

    /// The server took it, or says what is there instead.
    pub(crate) fn status_kept(
        &mut self,
        sealed: Option<Vec<u8>>,
        hidden: Option<bool>,
        answer: pb::StatusKept,
    ) {
        self.with_statuses(|statuses, host| statuses.status_kept(host, sealed, hidden, answer));
    }

    pub(crate) fn status_refused(&mut self, code: ErrorCode) {
        self.with_statuses(|statuses, host| statuses.status_refused(&host.view(), code));
    }

    /// A text of this member's own was seen here.
    pub(crate) fn seen_from(&mut self, sender: &PublicKey) {
        self.with_statuses(|statuses, host| statuses.seen_from(&host.view(), sender));
    }

    /// When there is something to do next (ms).
    pub(crate) fn statuses_wakeup(&self) -> Option<u64> {
        self.presence
            .statuses
            .statuses_wakeup(&PresenceView::new(self))
    }

    /// Sets what the server last said of this member's hidden status, for
    /// tests that need to start from a known appearance.
    #[cfg(test)]
    pub(crate) fn set_statuses_hidden(&mut self, hidden: Option<bool>) {
        self.presence.statuses.hidden = hidden;
    }
}
#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use crate::names::lost::KEY_WAIT_MS;
    use moose_core::identity::{
        add_device, issue_device_certificate, next_document, revoke_device,
    };
    use moose_core::keys::SigningKey;
    use moose_core::member;
    use moose_proto::Message as _;
    use moose_proto::v1::event::Event as E;
    use moose_proto::v1::response::Result as Reply;
    use moose_proto::v1::server_frame::Frame;

    use super::*;
    use crate::names::names_keys::Read;

    /// What a server does with statuses, for devices that are connected.
    #[derive(Clone, Default)]
    struct Server {
        rows: BTreeMap<Vec<u8>, pb::StatusRow>,
        hidden: BTreeSet<Vec<u8>>,
        tags: u64,
        /// The posts it was asked for, and those it took.
        asked: usize,
        taken: usize,
        /// Every request but its first kind, as it came.
        seen: Vec<Request>,
    }

    fn frame(frame: Frame) -> Vec<u8> {
        let frame = Some(frame);
        pb::ServerFrame { space: 0, frame }.encode_to_vec()
    }

    fn event(event: E) -> Vec<u8> {
        frame(Frame::Event(pb::Event { event: Some(event) }))
    }

    impl Server {
        /// Answers `request` by `me`: the answer, and what all are told.
        fn answer(&mut self, me: &[u8], request: Request) -> Option<(Reply, Option<E>)> {
            self.seen.push(request.clone());
            match request {
                Request::GetStatuses(g) => {
                    let all = self.rows.iter();
                    let within = all.filter(|(k, _)| {
                        **k > g.after && (g.through.is_empty() || **k <= g.through)
                    });
                    let within: Vec<_> = within.map(|(_, row)| row.clone()).collect();
                    let mut kept = vec![0u8; g.have.len().div_ceil(8)];
                    for (i, tag) in g.have.iter().enumerate() {
                        if within.iter().any(|r| r.tag == *tag) {
                            kept[i / 8] |= 1 << (i % 8);
                        }
                    }
                    let rows = within.into_iter().filter(|r| !g.have.contains(&r.tag));
                    let mut rows: Vec<_> = rows.collect();
                    let more = rows.len() > 2;
                    rows.truncate(2);
                    let through = rows.last().filter(|_| more).map(|r| r.member.clone());
                    let through = through.unwrap_or_default();
                    let answer = pb::Statuses {
                        rows,
                        kept,
                        through,
                    };
                    Some((Reply::Statuses(answer), None))
                }
                Request::SetStatus(s) => {
                    match s.hidden {
                        Some(true) => self.hidden.insert(me.to_vec()),
                        Some(false) => self.hidden.remove(me),
                        None => false,
                    };
                    let Some(sealed) = s.sealed else {
                        return Some((Reply::StatusKept(pb::StatusKept::default()), None));
                    };
                    self.asked += 1;
                    let there = self.rows.get(me).cloned().unwrap_or_default();
                    if there.tag != s.replaces {
                        let answer = pb::StatusKept {
                            taken: false,
                            tag: there.tag,
                            sealed: there.sealed,
                        };
                        return Some((Reply::StatusKept(answer), None));
                    }
                    self.taken += 1;
                    let row = self.put(me, sealed);
                    let answer = pb::StatusKept {
                        taken: true,
                        tag: row.tag.clone(),
                        sealed: Vec::new(),
                    };
                    let told = pb::StatusChanged { row: Some(row) };
                    Some((Reply::StatusKept(answer), Some(E::StatusChanged(told))))
                }
                Request::SetIdle(_) | Request::Attest(_) => Some((Reply::Ok(pb::Empty {}), None)),
                Request::GetAttestations(_) => {
                    Some((Reply::Attestations(pb::Attestations::default()), None))
                }
                _ => None,
            }
        }

        fn put(&mut self, member: &[u8], sealed: Vec<u8>) -> pb::StatusRow {
            self.tags += 1;
            let row = pb::StatusRow {
                member: member.to_vec(),
                tag: self.tags.to_be_bytes().to_vec(),
                sealed,
            };
            if row.sealed.is_empty() {
                self.rows.remove(member);
            } else {
                self.rows.insert(member.to_vec(), row.clone());
            }
            row
        }

        /// Everything `reads` asks is answered, until nothing is due now.
        fn serve(&mut self, reads: &mut [&mut Read]) {
            loop {
                let mut any = false;
                for i in 0..reads.len() {
                    let now = reads[i].e.now_ms();
                    reads[i].e.tick(now);
                    for (id, request) in reads[i].requests() {
                        let me = reads[i].e.identity().to_vec();
                        let Some((reply, told)) = self.answer(&me, request) else {
                            continue;
                        };
                        any = true;
                        if let Some(told) = told {
                            for r in reads.iter_mut() {
                                r.e.receive(&event(told.clone()), now).unwrap();
                            }
                        }
                        let answer = response(id, reply);
                        reads[i].e.receive(&answer, now).unwrap();
                    }
                }
                if !any {
                    return;
                }
            }
        }

        fn status(&self, r: &Read, who: &PublicKey) -> Option<Status> {
            let row = self.rows.get(who.as_bytes().as_slice())?;
            status::open(r.log(), r.e.names_keys(), who, &row.sealed)
        }
    }

    fn response(request_id: u64, reply: Reply) -> Vec<u8> {
        frame(Frame::Response(pb::Response {
            request_id,
            result: Some(reply),
        }))
    }

    /// `r` as an app that shows statuses, signed in to a server with them.
    fn connect(r: &mut Read, hidden: bool) {
        r.e.use_statuses();
        r.e.set_member(true);
        r.e.set_signed_in(true);
        r.e.statuses_ready(true, hidden);
    }

    fn wish(state: State, text: &str) -> Wish {
        let changed_at = 1_750_000_000_000;
        let status = Status {
            changed_at,
            state,
            text: text.into(),
            own_text: true,
            ..Status::default()
        };
        Wish {
            status: Some(status),
            ..Wish::default()
        }
    }

    fn away_by_itself() -> Wish {
        Wish {
            automatic: true,
            ..wish(State::Away, "")
        }
    }

    fn pass(r: &mut Read, ms: u64) {
        let now = r.e.now_ms() + ms;
        r.e.tick(now);
    }

    fn give(r: &mut Read, wish: Wish, chosen: bool) {
        let from = if chosen { Source::Chosen } else { Source::Read };
        let now = r.e.now_ms();
        r.e.set_status(wish, from, now);
    }

    /// Another device of the same person's, with the same log.
    fn twin(r: &Read) -> Read {
        let e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        let mut twin = r.beside(e);
        let now = r.e.now_ms();
        twin.e.set_time(now);
        twin.requests();
        twin
    }

    #[test]
    fn a_status_is_posted_once_the_app_has_read_the_choice() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let me = r.e.identity();
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        pass(&mut r, 60_000);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 0);
        give(&mut r, wish(State::DoNotDisturb, "busy"), true);
        server.serve(&mut [&mut r]);
        let there = server.status(&r, &me).unwrap();
        assert_eq!(there.state, State::DoNotDisturb);
        assert_eq!(r.e.status_of(&me), Some(there));
        // Read again on the next connection, it is there already.
        r.e.disconnected();
        connect(&mut r, false);
        give(&mut r, wish(State::DoNotDisturb, "busy"), false);
        pass(&mut r, TURN_MS);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
        // Nothing chosen anywhere: nothing to say, and none is kept.
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        let nothing = Wish {
            status: Some(Status::default()),
            ..Wish::default()
        };
        give(&mut r, nothing, false);
        pass(&mut r, TURN_MS);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 0);
    }

    #[test]
    fn what_others_say_is_read_in_pages_kept_and_let_go() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let others: Vec<SigningKey> = (0..5).map(|_| SigningKey::generate()).collect();
        for other in &others {
            r.admit(other);
        }
        // Statuses count by the devices of each member's document, and
        // these have none: only this member's own opens.
        let me = r.e.identity();
        let key = r.e.newest_names_key_held().unwrap();
        let own = |text: &str, at: u64| {
            let status = Status {
                changed_at: at,
                text: text.into(),
                own_text: true,
                ..Status::default()
            };
            status::seal(r.log(), &key, &r.e.keys().device, &status).unwrap()
        };
        let (newer, older) = (own("newer", 9), own("older", 8));
        for other in &others {
            server.put(other.public().as_bytes(), newer.clone());
        }
        server.put(me.as_bytes(), newer.clone());
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        assert_eq!(r.e.presence.statuses.rows.len(), 6);
        assert_eq!(r.e.status_of(&me).unwrap().text, "newer");
        assert_eq!(r.e.status_of(&others[0].public()), None);

        // One of them gone and one changed while away.
        server.rows.remove(others[1].public().as_bytes().as_slice());
        let tag = server.put(others[2].public().as_bytes(), newer).tag;
        r.e.disconnected();
        connect(&mut r, false);
        server.seen.clear();
        server.serve(&mut [&mut r]);
        assert_eq!(r.e.presence.statuses.rows.len(), 5);
        assert_eq!(r.e.presence.statuses.rows[&others[2].public()].tag, tag);
        let have = server.seen.iter().map(|q| match q {
            Request::GetStatuses(g) => g.have.len(),
            _ => 0,
        });
        assert!(have.sum::<usize>() >= 6);

        // An older one served again isn't shown.
        let row = server.put(me.as_bytes(), older);
        let told = event(E::StatusChanged(pb::StatusChanged { row: Some(row) }));
        let now = r.e.now_ms();
        r.e.receive(&told, now).unwrap();
        assert_eq!(r.e.status_of(&me), None);

        // Whoever is put out is forgotten.
        let by = r.owner_key();
        let kick = pb::Kick {
            member: others[0].public().to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::Kick(kick), None);
        assert!(!r.e.presence.statuses.rows.contains_key(&others[0].public()));
    }

    #[test]
    fn a_status_goes_with_the_device_or_the_member_it_was_of() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let (me, by, phone) = (r.e.identity(), r.owner_key(), SigningKey::generate());
        let write = |r: &mut Read, document: &pb::Signed| {
            let update = pb::UpdateIdentity {
                document: Some(document.clone()),
            };
            r.write(&r.owner_key(), Change::UpdateIdentity(update), None);
        };
        let document = r.e.keys().document.clone();
        let certificate = issue_device_certificate(&by, phone.public(), "Phone", 1);
        let with = next_document(&by, &document, |c| add_device(c, &certificate)).unwrap();
        write(&mut r, &with);
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        let key = r.e.newest_names_key_held().unwrap();
        let status = wish(State::Away, "lunch").status.unwrap();
        let sealed = status::seal(r.log(), &key, &phone, &status).unwrap();
        let now = r.e.now_ms();
        let mut told = |r: &mut Read, who: &PublicKey| {
            let row = server.put(who.as_bytes(), sealed.clone());
            let told = event(E::StatusChanged(pb::StatusChanged { row: Some(row) }));
            r.e.receive(&told, now).unwrap();
        };
        told(&mut r, &me);
        assert_eq!(r.e.status_of(&me).unwrap().text, "lunch");
        let without = next_document(&by, &with, |c| revoke_device(c, &phone.public()));
        write(&mut r, &without.unwrap());
        assert_eq!(r.e.status_of(&me), None);

        // One of somebody who isn't in the community isn't kept.
        let stranger = SigningKey::generate().public();
        told(&mut r, &stranger);
        assert!(!r.e.presence.statuses.rows.contains_key(&stranger));
    }

    #[test]
    fn a_status_is_posted_after_its_own_is_read_and_in_its_turn() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        r.requests();
        give(&mut r, wish(State::Away, "lunch"), true);
        let now = r.e.now_ms();
        r.e.tick(now);
        let posts = |(_, q): &(u64, Request)| matches!(q, Request::SetStatus(_));
        assert!(!r.requests().iter().any(posts));

        // One this device only heard of waits for its turn.
        r.e.disconnected();
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        r.e.presence.statuses.wish = Some((wish(State::Away, "lunch"), Source::Read));
        r.e.presence.statuses.turn_at = r.e.now_ms() + 1_000;
        pass(&mut r, 999);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 0);
        pass(&mut r, 1);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
    }

    /// Appear offline and new words, chosen on the phone while a laptop slept.
    #[test]
    fn what_a_device_kept_from_before_hides_but_never_shows_nor_is_posted() {
        let (mut phone, mut server) = (Read::owned(), Server::default());
        let me = phone.e.identity();
        connect(&mut phone, false);
        give(&mut phone, wish(State::Online, "at work"), true);
        server.serve(&mut [&mut phone]);
        let mut laptop = twin(&phone);
        let mut home = wish(State::Online, "gone home");
        home.hidden = true;
        // The phone's clock is behind.
        home.status.as_mut().unwrap().changed_at -= 5_000;
        give(&mut phone, home.clone(), true);
        server.serve(&mut [&mut phone]);
        assert_eq!((server.asked, server.hidden.len()), (2, 1));

        // What it knew, before it signs in and while its home can't be
        // reached though this community answers.
        let kept = wish(State::Online, "at work");
        let now = laptop.e.now_ms();
        laptop.e.use_statuses();
        // Given as read before there was a connection: it isn't.
        for from in [Source::Read, Source::Kept] {
            laptop.e.set_signed_in(false);
            laptop.e.set_status(kept.clone(), from, now);
            assert_eq!(laptop.e.hidden_said(), pb::Hidden::NotKnown);
            connect(&mut laptop, true);
            assert_eq!(laptop.e.appears_offline(), Some(true));
            laptop.e.set_status(kept.clone(), Source::Kept, now);
            for _ in 0..3 {
                pass(&mut laptop, UNDECIDED_MS);
                server.serve(&mut [&mut laptop]);
            }
            assert_eq!((server.asked, server.hidden.len()), (2, 1));
            assert_eq!(server.status(&laptop, &me).unwrap().text, "gone home");
            // Nor where it is newer than what is there.
            let mut newer = kept.clone();
            newer.status.as_mut().unwrap().changed_at += 60_000;
            laptop.e.set_status(newer, Source::Kept, now);
            pass(&mut laptop, UNDECIDED_MS);
            server.serve(&mut [&mut laptop]);
            assert_eq!((server.asked, server.hidden.len()), (2, 1));
            laptop.e.disconnected();
        }
        // Read at last, it is the phone's: nothing to post.
        connect(&mut laptop, true);
        give(&mut laptop, home.clone(), false);
        pass(&mut laptop, TURN_MS);
        server.serve(&mut [&mut laptop]);
        assert_eq!((server.asked, server.hidden.len()), (2, 1));
        // An older choice still being read never comes above it.
        let mut old = wish(State::DoNotDisturb, "at work");
        old.hidden = true;
        old.status.as_mut().unwrap().changed_at -= 9_000;
        give(&mut laptop, old, false);
        let raised = laptop
            .e
            .presence
            .statuses
            .wish
            .as_ref()
            .unwrap()
            .0
            .status
            .as_ref();
        assert_eq!(raised.unwrap().changed_at, 1_750_000_000_000 - 9_000);

        // Hidden, it is told at once.
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        let now = r.e.now_ms();
        r.e.set_status(home, Source::Kept, now);
        assert_eq!(r.e.hidden_said(), pb::Hidden::Yes);
        server.serve(&mut [&mut r]);
        assert_eq!((server.asked, server.hidden.len()), (0, 1));
    }

    #[test]
    fn coming_back_shows_the_choice_again_after_going_away_by_itself() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let me = r.e.identity();
        connect(&mut r, false);
        give(&mut r, wish(State::Online, "lunch"), true);
        server.serve(&mut [&mut r]);
        for state in [State::Away, State::Online, State::Away] {
            let automatic = Wish {
                automatic: true,
                ..wish(state, "lunch")
            };
            give(&mut r, automatic, false);
            pass(&mut r, TURN_MS);
            server.serve(&mut [&mut r]);
            assert_eq!(server.status(&r, &me).unwrap().state, state);
        }
        // Read by an app started since.
        let mut other = twin(&r);
        connect(&mut other, false);
        give(&mut other, wish(State::Online, "lunch"), false);
        pass(&mut other, TURN_MS);
        server.serve(&mut [&mut other]);
        assert_eq!(server.status(&r, &me).unwrap().state, State::Online);
    }

    #[test]
    fn a_status_waits_for_the_newest_names_key_and_goes_again_once_it_comes() {
        for later in [false, true] {
            let (mut r, mut server) = (Read::owned(), Server::default());
            let old = r.e.newest_names_key_held().unwrap();
            let bob = SigningKey::generate();
            r.admit(&bob);
            // Bob names a key and tells nobody.
            let held = moose_core::names::NamesKeys::of(r.log(), [old]);
            let (key, step) = names::next_step(&bob, r.log(), &held);
            let mut nickname = Change::SetNickname(pb::SetNickname {
                member: bob.public().to_vec(),
                nickname: "Bobby".into(),
                ..Default::default()
            });
            names::seal_change(&mut nickname, &key, true);
            r.write(&bob, nickname, Some(step));
            connect(&mut r, false);
            let named_at = r.log().names_steps.values().next().unwrap().at;
            let mut lunch = wish(State::Away, "lunch");
            let changed_at = (named_at + 5) * 1_000;
            if later {
                lunch.status.as_mut().unwrap().changed_at = changed_at;
            }
            give(&mut r, lunch.clone(), true);
            server.serve(&mut [&mut r]);
            assert_eq!(server.asked, 0);
            assert_eq!(r.e.statuses_wakeup(), Some(r.e.now_ms() + KEY_WAIT_MS));
            pass(&mut r, KEY_WAIT_MS);
            server.serve(&mut [&mut r]);
            assert_eq!(server.asked, 1);
            let me = r.e.identity().to_vec();
            assert!(server.rows[&me].sealed.starts_with(&names::check(&old)));
            if later {
                // Started again since: it goes by when the status was set.
                r = twin(&r);
                connect(&mut r, false);
                give(&mut r, lunch, false);
                server.serve(&mut [&mut r]);
                assert_eq!(server.asked, 1);
            }
            r.e.offer_names_key(key);
            if later {
                pass(&mut r, TURN_MS);
            }
            server.serve(&mut [&mut r]);
            assert_eq!(server.asked, 2);
            assert!(server.rows[&me].sealed.starts_with(&names::check(&key)));
            pass(&mut r, KEY_WAIT_MS);
            server.serve(&mut [&mut r]);
            assert_eq!(server.asked, 2);
        }

        // Nor does it wait where the key comes in time.
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        give(&mut r, wish(State::Away, "lunch"), true);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
    }

    #[test]
    fn a_member_who_goes_on_naming_keys_nobody_is_told_keeps_no_status_back() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let bob = SigningKey::generate();
        r.admit(&bob);
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        let start = r.e.now_ms();
        let old = r.e.newest_names_key_held().unwrap();
        let mut posted = None;
        for n in 0..12 {
            let held = moose_core::names::NamesKeys::of(r.log(), [old]);
            let (_, step) = names::next_step(&bob, r.log(), &held);
            let nickname = Change::SetNickname(pb::SetNickname {
                member: bob.public().to_vec(),
                nickname: format!("Bob {n}"),
                ..Default::default()
            });
            r.write(&bob, nickname, Some(step));
            if n == 0 {
                give(&mut r, wish(State::Away, "lunch"), true);
            }
            pass(&mut r, KEY_WAIT_MS - 60_000);
            server.serve(&mut [&mut r]);
            if posted.is_none() && server.asked > 0 {
                posted = Some(r.e.now_ms() - start);
            }
        }
        assert!(posted.is_some_and(|at| at <= 3 * KEY_WAIT_MS), "{posted:?}");
    }

    /// Whoever went first may have been told the second key, or named it.
    #[test]
    fn a_status_waits_anew_for_each_names_key_that_is_missing() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let bob = SigningKey::generate();
        r.admit(&bob);
        let name = |r: &mut Read, held: &[names::NamesKey], nickname: &str| {
            let held = moose_core::names::NamesKeys::of(r.log(), held.iter().copied());
            let (key, step) = names::next_step(&bob, r.log(), &held);
            let mut change = Change::SetNickname(pb::SetNickname {
                member: bob.public().to_vec(),
                nickname: nickname.into(),
                ..Default::default()
            });
            names::seal_change(&mut change, &key, true);
            if let (Change::SetNickname(c), false) = (&mut change, nickname == "Bobby") {
                c.nickname = names::OTHER_PLACEHOLDER.into();
            }
            r.write(&bob, change, Some(step));
            key
        };
        let old = r.e.newest_names_key_held().unwrap();
        let first = name(&mut r, &[old], "Bobby");
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        pass(&mut r, KEY_WAIT_MS - 1_000);
        server.serve(&mut [&mut r]);
        let second = name(&mut r, &[old, first], "Rob");
        give(&mut r, wish(State::Away, "lunch"), true);
        pass(&mut r, KEY_WAIT_MS - 1_000);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 0);
        // The first alone isn't what it waits for.
        r.e.offer_names_key(first);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 0);
        r.e.offer_names_key(second);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
        let me = r.e.identity().to_vec();
        assert!(server.rows[&me].sealed.starts_with(&names::check(&second)));
    }

    /// Each change by itself puts the row above the one before.
    #[test]
    fn a_choice_counts_by_when_it_was_made_not_by_what_changed_by_itself_since() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let me = r.e.identity();
        connect(&mut r, false);
        give(&mut r, wish(State::Online, "lunch"), true);
        server.serve(&mut [&mut r]);
        let chosen = server.status(&r, &me).unwrap().changed_at;
        for state in [State::Away, State::Online, State::Away] {
            let automatic = Wish {
                automatic: true,
                ..wish(state, "lunch")
            };
            give(&mut r, automatic, false);
            pass(&mut r, TURN_MS);
            server.serve(&mut [&mut r]);
        }
        let there = server.status(&r, &me).unwrap();
        assert!(there.changed_at > chosen + 1);
        assert_eq!(there.chosen_at(), chosen);
        // Another device's, made since, from the vault: here, and by an app
        // started after that.
        for restarted in [false, true] {
            let (mut r, mut server) = (twin(&r), server.clone());
            connect(&mut r, false);
            if restarted {
                r = twin(&r);
                connect(&mut r, false);
            }
            let mut older = wish(State::DoNotDisturb, "early");
            older.status.as_mut().unwrap().changed_at = chosen - 1;
            give(&mut r, older, false);
            pass(&mut r, TURN_MS);
            server.serve(&mut [&mut r]);
            assert_eq!(server.status(&r, &me).unwrap().text, "lunch");
            let mut newer = wish(State::DoNotDisturb, "in a meeting");
            newer.status.as_mut().unwrap().changed_at = chosen + 1;
            give(&mut r, newer, false);
            pass(&mut r, TURN_MS);
            server.serve(&mut [&mut r]);
            let shown = server.status(&r, &me).unwrap();
            assert_eq!(shown.text, "in a meeting");
            assert!(shown.changed_at > there.changed_at);
            assert_eq!(shown.chosen_at(), chosen + 1);
        }
    }

    #[test]
    fn a_status_of_a_device_since_removed_hides_none_set_after() {
        let mut r = Read::owned();
        let (me, by, phone) = (r.e.identity(), r.owner_key(), SigningKey::generate());
        let mut server = Server::default();
        let document = r.e.keys().document.clone();
        let certificate = issue_device_certificate(&by, phone.public(), "Phone", 1);
        let with = next_document(&by, &document, |c| add_device(c, &certificate)).unwrap();
        let without = next_document(&by, &with, |c| revoke_device(c, &phone.public())).unwrap();
        let update = |document: &pb::Signed| {
            Change::UpdateIdentity(pb::UpdateIdentity {
                document: Some(document.clone()),
            })
        };
        r.write(&by, update(&with), None);
        connect(&mut r, false);
        let key = r.e.newest_names_key_held().unwrap();
        let far = Status {
            changed_at: u64::MAX,
            ..wish(State::Away, "lost").status.unwrap()
        };
        let real = wish(State::Online, "found").status.unwrap();
        let seal = |status, device| status::seal(r.log(), &key, device, status).unwrap();
        let (far, real) = (seal(&far, &phone), seal(&real, &r.e.keys().device));
        for sealed in [far, real.clone()] {
            let row = server.put(me.as_bytes(), sealed);
            let told = event(E::StatusChanged(pb::StatusChanged { row: Some(row) }));
            let now = r.e.now_ms();
            r.e.receive(&told, now).unwrap();
        }
        assert_eq!(r.e.status_of(&me), None);
        // Nor where the app was closed when the device was removed.
        let mut closed = twin(&r);
        r.write(&by, update(&without), None);
        assert_eq!(r.e.status_of(&me).unwrap().text, "found");
        connect(&mut closed, false);
        let mut told = |closed: &mut Read| {
            let row = server.put(me.as_bytes(), real.clone());
            let told = event(E::StatusChanged(pb::StatusChanged { row: Some(row) }));
            let now = closed.e.now_ms();
            closed.e.receive(&told, now).unwrap();
        };
        told(&mut closed);
        assert_eq!(closed.e.status_of(&me), None);
        let mut closed = twin(&closed);
        closed.write(&by, update(&without), None);
        connect(&mut closed, false);
        told(&mut closed);
        assert_eq!(closed.e.status_of(&me).unwrap().text, "found");
    }

    /// The others saw a newer one than a server has that was restored from a
    /// backup, and are shown nothing older.
    #[test]
    fn a_status_older_than_one_seen_is_posted_again() {
        let mut nothing = wish(State::Online, "");
        nothing.status.as_mut().unwrap().own_text = false;
        let hidden = Wish {
            hidden: true,
            ..nothing.clone()
        };
        // The same words as before the backup, none, and none said while
        // appearing offline.
        let cases = [
            (wish(State::DoNotDisturb, "busy"), false),
            (nothing, false),
            (hidden, true),
        ];
        for (n, restarted) in (0..6).map(|n| (n / 2, n % 2 == 1)) {
            let (last, chosen) = cases[n].clone();
            let (mut r, mut server) = (Read::owned(), Server::default());
            let me = r.e.identity();
            connect(&mut r, false);
            give(&mut r, wish(State::DoNotDisturb, "busy"), true);
            server.serve(&mut [&mut r]);
            let backup = server.rows.clone();
            for text in ["free", "busy"] {
                pass(&mut r, 60_000);
                give(&mut r, wish(State::DoNotDisturb, text), true);
                server.serve(&mut [&mut r]);
            }
            let seen = server.status(&r, &me).unwrap();
            assert_eq!(seen.text, "busy");

            server.rows = backup;
            r.e.disconnected();
            if restarted {
                r = twin(&r);
            }
            let asked = server.asked;
            connect(&mut r, false);
            server.serve(&mut [&mut r]);
            assert_eq!(r.e.status_of(&me), None, "case {n}, {restarted}");
            let text = last.status.as_ref().unwrap().text.clone();
            give(&mut r, last, chosen);
            pass(&mut r, TURN_MS);
            server.serve(&mut [&mut r]);
            let there = server.status(&r, &me).unwrap();
            let newer = there.changed_at > seen.changed_at;
            assert!(newer, "case {n}, restarted: {restarted}");
            assert_eq!(there.text, text);
            assert_eq!(r.e.status_of(&me), Some(there));
            assert_eq!(server.asked, asked + 1, "once");
        }
    }

    /// A server that gives out an older status whatever it is asked, either
    /// as its answer or right after it took the newer one.
    #[test]
    fn a_status_the_server_keeps_older_is_posted_a_few_times_an_hour() {
        for takes in [false, true] {
            let (mut r, mut server) = (Read::owned(), Server::default());
            let me = r.e.identity();
            connect(&mut r, false);
            give(&mut r, wish(State::DoNotDisturb, "old"), true);
            server.serve(&mut [&mut r]);
            let old = server.rows[me.as_bytes().as_slice()].clone();
            pass(&mut r, 60_000);
            give(&mut r, wish(State::DoNotDisturb, "busy"), true);
            server.serve(&mut [&mut r]);

            let told = E::StatusChanged(pb::StatusChanged {
                row: Some(old.clone()),
            });
            let now = r.e.now_ms();
            r.e.receive(&event(told.clone()), now).unwrap();
            let keeps = |r: &mut Read, ms: u64| {
                let mut posts = 0;
                for _ in 0..50 {
                    let asked = r.requests();
                    for (id, request) in asked {
                        let Request::SetStatus(s) = request else {
                            continue;
                        };
                        posts += u32::from(s.sealed.is_some());
                        let answer = pb::StatusKept {
                            taken: takes,
                            tag: old.tag.clone(),
                            sealed: if takes {
                                Vec::new()
                            } else {
                                old.sealed.clone()
                            },
                        };
                        let now = r.e.now_ms();
                        r.e.receive(&response(id, Reply::StatusKept(answer)), now)
                            .unwrap();
                        r.e.receive(&event(told.clone()), now).unwrap();
                    }
                    pass(r, ms);
                }
                posts
            };
            // Beside the first, which it took.
            assert_eq!(keeps(&mut r, 1_000), POSTS - 1, "takes: {takes}");
            assert_eq!(
                r.e.statuses_wakeup(),
                Some(r.e.presence.statuses.rests_until),
                "nothing before"
            );
            // Given again by the app, it is still the same.
            give(&mut r, wish(State::DoNotDisturb, "busy"), false);
            assert_eq!(keeps(&mut r, 1_000), 0, "takes: {takes}");
            // An hour on, and at once for another choice.
            pass(&mut r, POSTED_OFTEN_MS);
            assert_eq!(keeps(&mut r, 1_000), POSTS, "takes: {takes}");
            give(&mut r, wish(State::DoNotDisturb, "lunch"), true);
            assert_eq!(keeps(&mut r, 1_000), POSTS, "takes: {takes}");
        }
    }

    #[test]
    fn going_away_by_itself_is_not_posted_where_there_are_many() {
        for (many, posts) in [(false, 1), (true, 0)] {
            let (mut r, mut server) = (Read::owned(), Server::default());
            let me = r.e.identity();
            let c = r.e.community_mut().as_mut().unwrap();
            let one = c.members[&me].clone();
            while many && c.members.len() <= MANY {
                c.members
                    .insert(SigningKey::generate().public(), one.clone());
            }
            connect(&mut r, false);
            server.serve(&mut [&mut r]);
            pass(&mut r, SPREAD_MS);
            server.serve(&mut [&mut r]);
            let mut away = away_by_itself();
            away.status.as_mut().unwrap().own_text = false;
            give(&mut r, away, false);
            pass(&mut r, TURN_MS);
            server.serve(&mut [&mut r]);
            assert_eq!(server.asked, posts);
        }
    }

    #[test]
    fn words_over_before_they_were_taken_show_nobody_to_be_there() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        // Their words now: none, instead of the profile's.
        give(&mut r, wish(State::Online, ""), true);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
        let mut hidden = wish(State::Online, "back at two");
        hidden.hidden = true;
        hidden.status.as_mut().unwrap().text_until = r.e.now() + 60;
        r.e.presence.statuses.posting = true;
        give(&mut r, hidden, true);
        // The server had refused what was under way.
        pass(&mut r, 59_000);
        r.e.status_refused(ErrorCode::Unavailable);
        assert!(r.e.presence.statuses.owed.is_some());
        pass(&mut r, AGAIN_MS);
        server.serve(&mut [&mut r]);
        assert_eq!(r.e.status_hidden(), Some(true));
        assert_eq!(server.asked, 1);
    }

    #[test]
    fn of_two_devices_the_newer_choice_stays_in_any_order() {
        let mut first = Read::owned();
        let me = first.e.identity();
        for round in 0..1_000u64 {
            let (mut a, mut b) = (twin(&first), twin(&first));
            let mut server = Server::default();
            connect(&mut a, false);
            connect(&mut b, false);
            server.serve(&mut [&mut a, &mut b]);
            let older = wish(State::Away, "older");
            let mut newer = wish(State::DoNotDisturb, "newer");
            newer.status.as_mut().unwrap().changed_at += 1 + round;
            give(&mut a, older, true);
            give(&mut b, newer.clone(), true);
            // Requests, answers and events, each device's in its order and
            // the two devices' interleaved at random.
            let mut waiting: [VecDeque<Vec<u8>>; 2] = Default::default();
            let mut asked: [VecDeque<(u64, Request)>; 2] = Default::default();
            let mut shared = false;
            let mut steps = 0;
            loop {
                steps += 1;
                assert!(steps < 500, "no end in sight");
                for (i, r) in [&mut a, &mut b].into_iter().enumerate() {
                    asked[i].extend(r.requests());
                }
                let mut ready: Vec<(usize, bool)> = Vec::new();
                for i in 0..2 {
                    ready.extend((!waiting[i].is_empty()).then_some((i, true)));
                    ready.extend((!asked[i].is_empty()).then_some((i, false)));
                }
                if ready.is_empty() {
                    if shared {
                        break;
                    }
                    // The first device hears of the choice made on the other.
                    shared = true;
                    give(&mut a, newer.clone(), false);
                    pass(&mut a, TURN_MS);
                    continue;
                }
                let (i, arrives) = ready[random_below(ready.len() as u64) as usize];
                if arrives {
                    let frame = waiting[i].pop_front().unwrap();
                    let r = if i == 0 { &mut a } else { &mut b };
                    let now = r.e.now_ms();
                    r.e.receive(&frame, now).unwrap();
                } else {
                    let (id, request) = asked[i].pop_front().unwrap();
                    if let Some((reply, told)) = server.answer(me.as_bytes(), request) {
                        for queue in &mut waiting {
                            queue.extend(told.clone().map(event));
                        }
                        waiting[i].push_back(response(id, reply));
                    }
                }
            }
            let there = server.status(&a, &me).unwrap();
            assert_eq!(there.text, "newer", "round {round}");
            for r in [&a, &b] {
                assert_eq!(r.e.status_of(&me).unwrap().text, "newer");
            }
            assert!(server.taken <= 4, "{} posts", server.taken);
        }
        first.requests();
    }

    #[test]
    fn one_who_appears_offline_does_nothing_by_themselves() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let me = r.e.identity();
        connect(&mut r, false);
        give(&mut r, wish(State::Away, "lunch"), true);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
        let hidden = |mut w: Wish| {
            w.hidden = true;
            w
        };
        assert_eq!(r.e.hidden_said(), pb::Hidden::No);
        give(&mut r, hidden(wish(State::Online, "lunch")), true);
        assert_eq!(r.e.hidden_said(), pb::Hidden::Yes);
        server.serve(&mut [&mut r]);
        assert_eq!((server.asked, server.hidden.len()), (1, 1));
        assert_eq!(r.e.status_hidden(), Some(true));
        // Learnt from another device, or by itself: nothing.
        give(&mut r, hidden(wish(State::Online, "home")), false);
        pass(&mut r, TURN_MS);
        server.serve(&mut [&mut r]);
        give(&mut r, hidden(away_by_itself()), false);
        pass(&mut r, TURN_MS);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
        // The person's own words, which show them to be there.
        give(&mut r, hidden(wish(State::Online, "back at two")), true);
        server.serve(&mut [&mut r]);
        assert_eq!(server.status(&r, &me).unwrap().text, "back at two");
        // Shown again together with what there is to see.
        server.seen.clear();
        give(&mut r, wish(State::Online, "back"), true);
        server.serve(&mut [&mut r]);
        let posts = server.seen.iter().filter_map(|q| match q {
            Request::SetStatus(s) => Some((s.hidden, s.sealed.is_some())),
            _ => None,
        });
        assert_eq!(posts.collect::<Vec<_>>(), [(Some(false), true)]);
        assert!(server.hidden.is_empty());
        r.e.disconnected();
        assert_eq!(r.e.hidden_said(), pb::Hidden::NotKnown);
    }

    #[test]
    fn a_device_that_does_not_know_yet_shows_nobody() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        // Its own status isn't read yet, so it doesn't come back into view.
        give(&mut r, wish(State::Online, ""), false);
        r.e.presence.statuses.hidden = Some(true);
        r.requests();
        let now = r.e.now_ms();
        r.e.tick(now);
        let posts = |(_, q): &(u64, Request)| matches!(q, Request::SetStatus(_));
        assert!(!r.requests().iter().any(posts));
        r.e.disconnected();
        connect(&mut r, true);
        give(&mut r, wish(State::Online, "x"), false);
        server.serve(&mut [&mut r]);
        assert_eq!(r.e.status_hidden(), Some(false));
    }

    fn attests(server: &Server) -> usize {
        let seen = server.seen.iter();
        seen.filter(|q| matches!(q, Request::Attest(_))).count()
    }

    #[test]
    fn an_owner_who_appears_offline_attests_once_a_day_where_nobody_else_did() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        // Not before it is known, and at once then.
        server.serve(&mut [&mut r]);
        assert_eq!(attests(&server), 0);
        assert!(r.e.trust_wakeup().is_some_and(|at| at > r.e.now_ms()));
        let shown = wish(State::Online, "");
        let mut told = twin(&r);
        connect(&mut told, false);
        told.e.set_now_ms(r.e.now_ms());
        told.e.attest_if_due();
        give(&mut told, shown, false);
        assert_eq!(told.e.trust_wakeup(), Some(told.e.now_ms()));
        let hidden = Wish {
            hidden: true,
            ..wish(State::Online, "")
        };
        give(&mut r, hidden, false);
        server.serve(&mut [&mut r]);
        assert_eq!(attests(&server), 1);
        for _ in 0..19 {
            pass(&mut r, 3_600_000);
            server.serve(&mut [&mut r]);
        }
        assert_eq!(attests(&server), 1);
        for _ in 0..2 {
            pass(&mut r, 3_600_000);
            server.serve(&mut [&mut r]);
        }
        assert_eq!(attests(&server), 2);
        give(&mut r, wish(State::Online, ""), false);
        pass(&mut r, 3_600_000);
        server.serve(&mut [&mut r]);
        assert_eq!(attests(&server), 3);

        // Someone who isn't in charge never does.
        let (mut r, mut server) = (Read::joined(), Server::default());
        connect(&mut r, true);
        server.serve(&mut [&mut r]);
        pass(&mut r, UNDECIDED_MS);
        server.serve(&mut [&mut r]);
        assert_eq!(attests(&server), 0);
        assert!(r.e.attestations_loaded());
        // Nobody said, and the server didn't either: as before.
        let (mut r, mut server) = (Read::joined(), Server::default());
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        assert_eq!(attests(&server), 0);
        pass(&mut r, UNDECIDED_MS);
        server.serve(&mut [&mut r]);
        assert_eq!(attests(&server), 1);
    }

    #[test]
    fn going_away_by_itself_lapses_and_is_renewed_while_true() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        let me = r.e.identity();
        connect(&mut r, false);
        give(&mut r, away_by_itself(), false);
        pass(&mut r, TURN_MS);
        server.serve(&mut [&mut r]);
        let there = server.status(&r, &me).unwrap();
        assert_eq!(there.state_until, r.e.now() + AWAY_SECONDS);
        pass(&mut r, 2 * 3_600_000);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
        let renews = r.e.statuses_wakeup().unwrap();
        assert_eq!(renews, (there.state_until - AWAY_LEFT_SECONDS) * 1_000);
        let wait = renews - r.e.now_ms();
        pass(&mut r, wait);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 2);
        // Its app closed: it ends though nobody says so.
        r.e.presence.statuses.wish = None;
        let end = r.e.statuses_wakeup().unwrap();
        assert_eq!(r.e.status_of(&me).unwrap().state, State::Away);
        r.e.take();
        let wait = end - r.e.now_ms();
        pass(&mut r, wait);
        assert_eq!(r.e.status_of(&me).unwrap().state, State::Online);
        assert!(r.e.take().1.contains(&Event::StatusesChanged));
    }

    #[test]
    fn nothing_is_said_where_the_others_do_not_know_who_it_is() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        // Its place in the log is held by a member key.
        let me = r.e.identity();
        let document = r.e.keys().document.clone();
        let next = next_document(&r.owner_key(), &document, |content| {
            content.address = member::address(&me);
        });
        let change = Change::UpdateIdentity(pb::UpdateIdentity {
            document: Some(next.unwrap()),
        });
        let by = r.owner_key();
        r.write(&by, change, None);
        connect(&mut r, false);
        give(&mut r, wish(State::Away, "lunch"), true);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 0);
        r.e.seen_from(&SigningKey::generate().public());
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 0);
        r.e.seen_from(&me);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
        assert!(twin(&r).e.presence.statuses.introduced);
        // Someone they blocked came: it goes, and stays gone.
        give(&mut r, Wish::default(), false);
        pass(&mut r, TURN_MS);
        server.serve(&mut [&mut r]);
        assert!(server.rows.is_empty());
        assert_eq!(r.e.status_of(&me), None);
        pass(&mut r, 60_000);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 2);
    }

    #[test]
    fn a_status_that_does_not_fit_is_never_due() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        give(&mut r, wish(State::Away, "a\u{1}"), true);
        let now = r.e.now_ms();
        assert!(r.e.statuses_wakeup().is_none_or(|at| at > now));
        pass(&mut r, TURN_MS);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 0);
        give(&mut r, wish(State::Away, "a"), true);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);
    }

    #[test]
    fn a_refused_post_waits_and_an_older_server_is_left_alone() {
        let (mut r, mut server) = (Read::owned(), Server::default());
        connect(&mut r, false);
        server.serve(&mut [&mut r]);
        give(&mut r, wish(State::Away, "one"), true);
        let refuse = |r: &mut Read, code: ErrorCode| {
            let mut asked = r.requests().into_iter();
            let status = |q: &Request| matches!(q, Request::SetStatus(_) | Request::GetStatuses(_));
            let (id, _) = asked.find(|(_, q)| status(q)).unwrap();
            let error = pb::Error {
                code: code.into(),
                ..Default::default()
            };
            let now = r.e.now_ms();
            r.e.receive(&response(id, Reply::Error(error)), now)
                .unwrap();
        };
        refuse(&mut r, ErrorCode::RateLimited);
        assert!(r.requests().is_empty());
        assert_eq!(r.e.statuses_wakeup(), Some(r.e.now_ms() + LIMITED_MS));
        pass(&mut r, LIMITED_MS);
        server.serve(&mut [&mut r]);
        assert_eq!(server.asked, 1);

        let mut r = Read::owned();
        connect(&mut r, false);
        r.e.statuses_due();
        r.e.pump();
        refuse(&mut r, ErrorCode::Malformed);
        assert!(!r.e.statuses_served());
        give(&mut r, wish(State::Away, "one"), true);
        assert!(r.requests().is_empty());
    }

    /// One look at what is due, with all of it due at once. A names key that
    /// the log names and this device lacks is looked for before the post,
    /// which then waits for it and only says that the member isn't offline.
    #[test]
    fn what_is_due_tells_idleness_looks_for_the_names_key_then_reads_then_posts() {
        for lacked in [false, true] {
            let mut r = Read::owned();
            let me = r.e.identity();
            connect(&mut r, false);
            r.e.presence.statuses.idle = true;
            r.e.presence.statuses.hidden = Some(true);
            r.e.presence.statuses.reading = Reading::Rest {
                after: Vec::new(),
                at: 0,
                asked: false,
            };
            r.e.presence.statuses.ends_at = Some(0);
            let chosen = wish(State::DoNotDisturb, "busy");
            r.e.presence.statuses.wish = Some((chosen.clone(), Source::Chosen));
            if lacked {
                r.e.community_mut().as_mut().unwrap().names_key_newest = Some([7; 16]);
            }
            r.e.clear_queued_requests();
            r.e.out.drop_events();

            r.e.statuses_due();

            assert_eq!(r.e.out.events(), &[Event::StatusesChanged]);
            let queued = r.e.out.requests.queued_requests().iter();
            let queued: Vec<&Request> = queued.map(|(_, _, request)| request).collect();
            let [idle, read, Request::SetStatus(post)] = queued[..] else {
                panic!("{queued:?}");
            };
            assert_eq!(idle, &Request::SetIdle(pb::SetIdle { idle: true }));
            let all_the_rest = pb::GetStatuses::default();
            assert_eq!(read, &Request::GetStatuses(all_the_rest));
            assert_eq!((post.replaces.len(), post.hidden), (0, Some(false)));
            let posted = post.sealed.as_ref().map(|sealed| {
                status::open(r.log(), r.e.names_keys(), &me, sealed).expect("it opens")
            });
            assert_eq!(
                posted,
                chosen.status.filter(|_| !lacked),
                "lacked: {lacked}"
            );
        }
    }

    #[test]
    fn the_home_is_told_whether_this_device_is_used() {
        let mut r = Read::owned();
        connect(&mut r, false);
        let now = r.e.now_ms();
        r.requests();
        let told = |r: &mut Read| -> Vec<bool> {
            let all = r.requests().into_iter();
            all.filter_map(|(_, q)| match q {
                Request::SetIdle(s) => Some(s.idle),
                _ => None,
            })
            .collect()
        };
        r.e.set_idle(false, now);
        assert!(told(&mut r).is_empty());
        r.e.set_idle(true, now);
        r.e.set_idle(true, now);
        assert_eq!(told(&mut r), [true]);
        r.e.disconnected();
        connect(&mut r, false);
        r.e.tick(now);
        assert_eq!(told(&mut r), [true]);
        let active = pb::AccountActivity { active: true };
        let heard = event(E::AccountActivity(active));
        r.e.take();
        r.e.receive(&heard, now).unwrap();
        assert_eq!(r.e.take().1, [Event::AccountActivity { active: true }]);
    }
}
