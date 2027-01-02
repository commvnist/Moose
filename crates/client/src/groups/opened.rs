//! Channels an entry opened against the rules for new entries.
//!
//! A server that keeps the rules refuses such an entry, but one that
//! doesn't can give it to every app, and a replay takes it, or members would
//! part. So each app follows the log a second time from the first such entry
//! on, without what breaks the rules ([`Shadow`]). While anyone sees a
//! channel there and not here, or would once they join or get a role, what
//! this person writes in it waits, or the person sends anyway; and no link
//! leads back from what those let in have the keys of ([`super::links`]). As long as no entry breaks them there is no second state,
//! and nothing waits.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use moose_core::community::{Community, EVERYONE, Effect, Id, Joined, LetIn, OpenedBy, Shadow};
use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, Signed};

use super::{Around, Groups};

/// Whether entries are judged so at all. Off, nothing is judged or kept, and
/// nothing waits: the server's own refusal is what there is.
pub const HOLDS_OPENED: bool = true;

/// How a channel is open against the rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    /// Who made the oldest entry that lets anyone in there now.
    pub by: PublicKey,
    /// Where that let someone join, and so did whoever else is outside: why
    /// they shouldn't be here. Taking them out of the channel is of no use
    /// then, only out of the community.
    pub joined: Option<Joined>,
    let_in: LetIn,
}

impl Opening {
    /// Who sees the channel and shouldn't, but for this person.
    pub fn outside(&self) -> &BTreeSet<PublicKey> {
        &self.let_in.people
    }

    /// Whether everyone who joins sees it as well.
    pub fn is_to_everyone(&self) -> bool {
        self.let_in.roles.contains(&EVERYONE)
    }

    /// Stands for whom it is open to, for [`crate::Engine::send_anyway`]: another
    /// once that is anyone else. A page holds it exactly.
    pub fn mark(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for who in &self.let_in.people {
            who.as_bytes().hash(&mut hasher);
        }
        self.let_in.roles.hash(&mut hasher);
        hasher.finish() >> 11
    }
}

/// Whom the person sends to anyway in a channel, or who was let in before this
/// device came, which they aren't asked about.
#[derive(Debug, Default, PartialEq, Eq)]
struct Accepted {
    /// The log's head when they last chose to; 0: never.
    at: u64,
    let_in: LetIn,
}

pub(crate) struct Openings {
    /// [`HOLDS_OPENED`]; this module's tests say it themselves.
    on: bool,
    /// The log sequence from which entries are judged: the first that broke
    /// the rules, or the next one.
    pub(crate) judges_from: u64,
    /// From where a log that goes on otherwise is judged; 0: this device hasn't
    /// had the whole log yet, and the person is told of nothing in it.
    pub(crate) judged_first: u64,
    /// What was accepted counts for the log up to here (exclusive), whoever
    /// was let in by then.
    judged_to: u64,
    /// The state without what broke the rules, once an entry has.
    shadow: Option<Shadow>,
    accepted: BTreeMap<Id, Accepted>,
    /// The channels open to anyone not accepted.
    open: BTreeMap<Id, Opening>,
    /// From which entry on, and up to which (exclusive), somebody saw a channel
    /// who was let in so, accepted or not; no end: they do still. Until the
    /// channel's group has gone past that ([`Openings::past`]).
    seen: BTreeMap<Id, (u64, Option<u64>)>,
    /// While a known log is replayed, which finds `open` once it is done.
    replays: bool,
}

impl Default for Openings {
    fn default() -> Self {
        Self::new(HOLDS_OPENED || cfg!(test))
    }
}

impl Openings {
    fn new(on: bool) -> Self {
        Self {
            on,
            judges_from: 0,
            judged_first: 0,
            judged_to: 0,
            shadow: None,
            accepted: BTreeMap::new(),
            open: BTreeMap::new(),
            seen: BTreeMap::new(),
            replays: false,
        }
    }

    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        Self::restored_as(HOLDS_OPENED || cfg!(test), state)
    }

    fn restored_as(on: bool, state: &pb::ClientState) -> Self {
        let mut openings = Self::new(on);
        if on {
            openings.judges_from = state.judges_from;
            openings.judged_to = state.judged_to;
            openings.judged_first = state.judged_first;
            let seen = state.seen_open.iter();
            let seen = seen.map(|s| (s.channel, (s.from, (s.to != 0).then_some(s.to))));
            openings.seen = seen.collect();
            let accepted = state.opened_anyway.iter().map(|o| {
                let people = o.people.iter();
                let let_in = LetIn {
                    people: people
                        .filter_map(|p| PublicKey::from_bytes(p).ok())
                        .collect(),
                    roles: o.roles.iter().copied().collect(),
                };
                (o.channel, Accepted { at: o.at, let_in })
            });
            openings.accepted = accepted.collect();
        }
        openings
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        state.judges_from = self.judges_from;
        state.judged_to = self.judged_to;
        state.judged_first = self.judged_first;
        let accepted = self.accepted.iter();
        let accepted = accepted.map(|(&channel, a)| pb::OpenedAnyway {
            channel,
            at: a.at,
            people: a.let_in.people.iter().map(|p| p.to_vec()).collect(),
            roles: a.let_in.roles.iter().copied().collect(),
        });
        state.opened_anyway = accepted.collect();
        let seen = self.seen.iter();
        let seen = seen.map(|(&channel, &(from, to))| pb::SeenOpen {
            channel,
            from,
            to: to.unwrap_or(0),
        });
        state.seen_open = seen.collect();
    }

    /// Whether the entry `sequence` is judged.
    fn judges(&self, sequence: u64) -> bool {
        self.on && sequence >= self.judges_from
    }

    /// Whether the person is told of what is open.
    fn started(&self) -> bool {
        self.judged_first != 0
    }

    /// The log is known whole for the first time. What is open by then is no
    /// news to the person, but links and keys go by it.
    pub(crate) fn start(&mut self, community: Option<&Community>, me: &PublicKey) {
        let Some(c) = community.filter(|_| self.on && !self.started()) else {
            return;
        };
        self.judged_first = 1;
        if let Some(shadow) = &self.shadow {
            let open = shadow.let_in(c, &BTreeMap::new()).into_iter();
            let accepted = open.map(|(channel, let_in)| (channel, Accepted { at: 0, let_in }));
            self.accepted = accepted.collect();
        }
        self.look_back(c, me);
    }

    /// Whoever was accepted and isn't let in any longer is asked for again.
    fn drop_accepted(&mut self, c: &Community) {
        let Some(shadow) = self.shadow.as_ref().filter(|_| !self.accepted.is_empty()) else {
            return;
        };
        let open = shadow.let_in(c, &BTreeMap::new());
        self.accepted.retain(|channel, Accepted { let_in, .. }| {
            let Some(open) = open.get(channel) else {
                return false;
            };
            let_in.people.retain(|who| open.people.contains(who));
            let_in.roles.retain(|role| open.roles.contains(role));
            !let_in.is_empty()
        });
    }

    /// The log is about to be replayed from its first entry.
    pub(crate) fn replay(&mut self) {
        self.replays = true;
        self.shadow = None;
        self.open.clear();
    }

    /// It is replayed.
    pub(crate) fn replayed(&mut self, community: Option<&Community>, me: &PublicKey) {
        self.replays = false;
        if let Some(c) = community.filter(|_| self.started()) {
            self.look_back(c, me);
        }
    }

    /// [`Openings::look`], where the entries before weren't each looked at.
    fn look_back(&mut self, c: &Community, me: &PublicKey) {
        let known: BTreeSet<Id> = self.seen.keys().copied().collect();
        self.look(c, me);
        for (channel, (from, _)) in &mut self.seen {
            if !known.contains(channel) {
                // Since when isn't known: at most since an entry broke the
                // rules.
                *from = self.judges_from;
            }
        }
    }

    /// The group of `channel` stands under the log entry `head`, and nothing
    /// before that is asked about any more.
    pub(super) fn past(&mut self, channel: Id, head: u64) {
        let seen = self.seen.get(&channel);
        if seen.is_some_and(|(_, to)| to.is_some_and(|to| to <= head)) {
            self.seen.remove(&channel);
        }
    }

    /// Whether somebody saw `channel` who was let in against the rules, as the
    /// log was up to its entry `head`.
    pub(super) fn was_open(&self, channel: Id, head: u64) -> bool {
        let seen = self.seen.get(&channel);
        seen.is_some_and(|&(from, to)| from <= head && to.is_none_or(|to| head < to))
    }

    /// Notes which channels somebody besides `me` sees from now on, or no more,
    /// who was let in against the rules.
    fn see(&mut self, c: &Community, me: &PublicKey) {
        let next = c.head_sequence;
        let Some(shadow) = &self.shadow else {
            self.seen
                .values_mut()
                .for_each(|(_, to)| _ = to.get_or_insert(next));
            return;
        };
        let all = shadow.let_in(c, &BTreeMap::new());
        let is_seen = |let_in: &LetIn| let_in.people.iter().any(|who| who != me);
        let seen: BTreeSet<Id> = (all.iter().filter(|(_, l)| is_seen(l)))
            .map(|(&channel, _)| channel)
            .collect();
        for (channel, (_, to)) in &mut self.seen {
            if !seen.contains(channel) {
                to.get_or_insert(next);
            }
        }
        for channel in seen {
            self.seen.entry(channel).or_insert((next, None)).1 = None;
        }
    }

    /// Finds anew which channels are open, and to whom besides `me`: nobody
    /// is kept from their own words.
    fn look(&mut self, c: &Community, me: &PublicKey) {
        self.open.clear();
        self.see(c, me);
        let Some(shadow) = &self.shadow else {
            return;
        };
        let accepted = self.accepted.iter();
        let accepted = accepted.map(|(&channel, a)| (channel, a.let_in.clone()));
        let mut open = shadow.let_in(c, &accepted.collect());
        open.retain(|_, let_in| {
            let_in.people.remove(me);
            // A role nobody holds who shouldn't see it shows it to nobody.
            !let_in.people.is_empty() || let_in.roles.contains(&EVERYONE)
        });
        let mut by = shadow.opened_by(c, &open);
        for (channel, let_in) in open {
            let opened = by.remove(&channel);
            let OpenedBy { by, joined } = opened.unwrap_or(OpenedBy {
                by: c.owner,
                joined: None,
            });
            let opening = Opening { by, joined, let_in };
            self.open.insert(channel, opening);
        }
    }
}

/// Has `state`, whose log goes on otherwise from the entry `base`, judge that
/// from as far back as this device ever judged: what was opened before may
/// have been closed in what is lost.
pub(crate) fn goes_on_otherwise(state: &mut pb::ClientState, base: u64) {
    if state.judged_first != 0 {
        state.judges_from = state.judged_first;
    }
    state.judges_from = state.judges_from.min(base + 1);
    state.judged_to = state.judged_to.min(base + 1);
    state.opened_anyway.retain(|o| o.at <= base);
    state.seen_open.retain(|s| s.from <= base);
    for seen in &mut state.seen_open {
        if seen.to > base {
            seen.to = 0;
        }
    }
}

/// Whether `entry` makes a role or place, or deletes a channel.
fn adds_or_drops(entry: &pb::CommunityEntry) -> bool {
    use pb::community_entry::Change;
    matches!(
        entry.change,
        Some(
            Change::CreateRole(_)
                | Change::CreateCategory(_)
                | Change::CreateChannel(_)
                | Change::DeleteChannel(_)
        )
    )
}

/// The state an entry finds, where it takes that to judge it.
pub(crate) struct Judged(Option<Box<Community>>);

impl Groups {
    /// Judges `signed`, the next of the log, before it is applied; `entry`
    /// is what it holds.
    pub(crate) fn judge_opening(
        &self,
        around: &Around<'_>,
        signed: &Signed,
        entry: &pb::CommunityEntry,
    ) -> Judged {
        let judges = self.openings.judges(entry.sequence);
        let community = around.seen.replay.community.as_ref().filter(|_| judges);
        let before = community.filter(|c| match &self.openings.shadow {
            None => c.breaks_sight(signed),
            Some(shadow) => {
                let change = entry.change.as_ref();
                change.is_some_and(|c| shadow.needs_before(c)) || c.breaks_sight(signed)
            }
        });
        Judged(before.map(|c| Box::new(c.clone())))
    }

    /// After an entry, with what [`Groups::judge_opening`] made of it.
    /// Answers the channels where nothing waits any longer.
    pub(crate) fn openings_after(
        &mut self,
        around: &Around<'_>,
        entry: &pb::CommunityEntry,
        effect: &Effect,
        Judged(before): Judged,
    ) -> Vec<Id> {
        let me = around.seen.me;
        let openings = &mut *self.openings;
        let Some(c) = around.seen.replay.community.as_ref() else {
            return Vec::new();
        };
        if !openings.judges(entry.sequence) {
            return Vec::new();
        }
        let before = before.as_deref();
        if openings.shadow.is_none() {
            openings.shadow = before.map(Shadow::of);
        }
        let later = entry.sequence >= openings.judged_to;
        if later {
            openings.judged_to = entry.sequence + 1;
        }
        let Some(shadow) = &mut openings.shadow else {
            openings.judges_from = entry.sequence + 1;
            return Vec::new();
        };
        shadow.follow(before, c, entry, effect);
        // Nothing else moves who sees what.
        let moves = before.is_some() || !matches!(effect, Effect::None) || adds_or_drops(entry);
        if !moves {
            return Vec::new();
        }
        if later {
            openings.drop_accepted(c);
        }
        if openings.shadow.as_ref().is_some_and(Shadow::is_even) {
            openings.shadow = None;
            openings.judges_from = entry.sequence + 1;
        }
        // What is open is nothing to tell of before the whole log is there, but
        // what is over by then counts for the group's steps of that time.
        if !openings.started() {
            openings.see(c, &me);
            return Vec::new();
        }
        // What was known before is looked at once it is replayed.
        if openings.replays && !later {
            return Vec::new();
        }
        let waited: Vec<Id> = openings.open.keys().copied().collect();
        openings.look(c, &me);
        let still = |channel: &Id| openings.open.contains_key(channel);
        waited.into_iter().filter(|ch| !still(ch)).collect()
    }

    /// The channels that are open against the rules, with how.
    pub(crate) fn openings(&self) -> impl Iterator<Item = (&Id, &Opening)> {
        self.openings.open.iter()
    }

    /// How `channel` is open against the rules, where what is written there
    /// waits for that.
    pub(crate) fn opening(&self, channel: Id) -> Option<&Opening> {
        self.openings.open.get(&channel)
    }

    /// Whether `member` is in `channel` only as it was opened so.
    pub(crate) fn let_in(&self, channel: Id, member: &PublicKey) -> bool {
        let opening = self.opening(channel);
        opening.is_some_and(|o| o.let_in.people.contains(member))
    }

    /// Who gets no keys of what was said in `channel` before: they see it only
    /// as it was opened so, also where the person sends to them anyway.
    pub(super) fn get_no_keys(&self, around: &Around<'_>, channel: Id) -> BTreeSet<PublicKey> {
        let openings = &self.openings;
        let mut people = match self.opening(channel) {
            Some(opening) => opening.let_in.people.clone(),
            None => BTreeSet::new(),
        };
        let accepted = openings.accepted.contains_key(&channel);
        let shadow = openings.shadow.as_ref().filter(|_| accepted);
        if let Some((shadow, c)) = shadow.zip(around.seen.replay.community.as_ref()) {
            let anyway = shadow.let_in(c, &BTreeMap::new()).remove(&channel);
            people.extend(anyway.into_iter().flat_map(|o| o.people));
        }
        people
    }

    /// Lets in whoever `channel` is open to, as the person chose to send
    /// there, if they are still who [`Opening::mark`] stood for; anyone else
    /// let in there is asked for again. Whether it did.
    #[must_use]
    pub(crate) fn accept_opening(&mut self, around: &Around<'_>, channel: Id, mark: u64) -> bool {
        let community = around.seen.replay.community.as_ref();
        let Some(head) = community.map(|c| c.head_sequence) else {
            return false;
        };
        let asked = self.openings.open.get(&channel);
        if asked.is_none_or(|o| o.mark() != mark) {
            return false;
        }
        let opening = self.openings.open.remove(&channel).expect("as above");
        let accepted = self.openings.accepted.entry(channel).or_default();
        accepted.at = head;
        accepted.let_in.people.extend(opening.let_in.people);
        accepted.let_in.roles.extend(opening.let_in.roles);
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::{Engine, Outgoing};
    use moose_core::permissions::Permissions;
    use moose_core::testing::Person;
    use moose_proto::Message as _;
    use moose_proto::v1::community_entry::Change;
    use moose_proto::v1::set_overwrite::{Subject, Target};

    use super::*;
    const VIEW: Permissions = Permissions::VIEW_CHANNEL;
    use crate::names::names_keys::Read;
    use crate::signing::{me_of, sign_card};
    use crate::{Pending, Request};

    fn sees(c: &Community, who: &PublicKey, channel: Id) -> bool {
        c.channel_permissions(who, channel, 0).contains(VIEW)
    }

    /// Sets what `who` may do about seeing `channel`.
    pub(crate) fn sight(channel: Id, who: Subject, allow: bool) -> Change {
        let view = Permissions::VIEW_CHANNEL.0;
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(Target::Channel(channel)),
            subject: Some(who),
            allow: if allow { view } else { 0 },
            deny: if allow { 0 } else { view },
        })
    }

    pub(crate) fn member(who: &Person) -> Subject {
        Subject::Member(who.id().to_vec())
    }

    /// The owner's app, a channel only the owner sees, and Mallory, who
    /// manages roles.
    pub(crate) fn private() -> (Read, Person, Person) {
        let mut r = Read::owned();
        let (by, mallory) = (r.owner_key(), Person::new());
        r.admit(&mallory);
        let role = Change::CreateRole(pb::CreateRole {
            name: "Keepers".into(),
            permissions: Permissions::MANAGE_ROLES.0,
            ..Default::default()
        });
        r.write(&by, role, None);
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: mallory.id().to_vec(),
            roles: vec![r.log().head_sequence],
        });
        r.write(&by, given, None);
        r.write(&by, sight(r.channel, Subject::Role(EVERYONE), false), None);
        let (log, me) = (r.log().clone(), r.e.identity());
        r.e.groups_mut().openings.start(Some(&log), &me);
        // Nothing waits for word of the moderators.
        r.e.stored_attestations(pb::Attestations::default());
        (r, by, mallory)
    }

    fn says(r: &mut Read, body: &str) {
        let (channel, now) = (r.channel, r.e.now_ms());
        r.e.send_text(channel, body, now);
    }

    #[test]
    fn what_is_written_in_a_channel_opened_unseen_waits_for_the_person() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.e.opening(channel).unwrap().clone();
        assert_eq!(first.by, mallory.id());
        says(&mut r, "secret");
        assert!(r.send_queued(99).is_none());
        // Mallory sees it now, and so sets who does by the rules.
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert_eq!(r.e.opening(channel), Some(&first));
        // Not for others than those shown.
        let now = r.e.now_ms();
        r.e.send_anyway(channel, first.mark() ^ 1, now);
        assert!(r.send_queued(99).is_none());
        r.e.send_anyway(channel, first.mark(), now);
        let (sent, _) = r.send_queued(99).unwrap();
        assert_eq!(sent.channel, channel);
        r.accept(1, now / 1_000);

        // Kept through a restart, and only for that entry.
        assert_eq!(r.e.opening(channel), None);
        agrees(&r);
        r.e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();

        r.write(&by, sight(channel, member(&mallory), false), None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
    }

    #[test]
    fn a_stale_send_anyway_does_not_pump_queued_requests() {
        let (mut r, _by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let stale = r.e.opening(channel).unwrap().mark() ^ 1;
        let now = r.e.now_ms();
        let ask = Request::GetEntries(pb::GetEntries {
            after: 5,
            ..Default::default()
        });
        r.e.request(Pending::Entries, ask.clone());
        r.e.send_anyway(channel, stale, now);
        assert!(r.e.queued_requests().iter().any(|(_, _, q)| *q == ask));
        assert!(!r.e.inflight_requests().values().any(|(_, q)| *q == ask));
        let _ = r.e.take();
        let valid = r.e.opening(channel).unwrap().mark();
        r.e.send_anyway(channel, valid, now);
        assert!(!r.e.queued_requests().iter().any(|(_, _, q)| *q == ask));
    }

    #[test]
    fn what_was_opened_before_waits_where_the_log_goes_on_otherwise() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let base = r.log().head_sequence;
        r.write(&by, sight(channel, member(&mallory), false), None);
        assert_eq!(r.e.opening(channel), None);
        // The side that closed it again is given up.
        let mut state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        state.log.truncate(base as usize + 1);
        goes_on_otherwise(&mut state, base);
        let other = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        assert_eq!(other.opening(channel).unwrap().by, mallory.id());
    }

    #[test]
    fn a_channel_opened_twice_asks_again_and_lets_neither_in() {
        let (mut r, by, mallory) = private();
        let (channel, nina) = (r.channel, Person::new());
        r.admit(&nina);
        let roles = r.log().members[&mallory.id()].roles.iter();
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.id().to_vec(),
            roles: roles.copied().collect(),
        });
        r.write(&by, given, None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let (first, now) = (r.e.opening(channel).unwrap().mark(), r.e.now_ms());
        r.write(&nina, sight(channel, member(&nina), true), None);
        let second = r.e.opening(channel).unwrap();
        // Named is who began it.
        assert_eq!(second.by, mallory.id());
        assert_ne!(second.mark(), first);
        // Whom the first let in saw it when the second came, but not by right.
        assert!(r.e.let_in(channel, &mallory.id()));
        assert!(r.e.let_in(channel, &nina.id()));
        assert!(!r.e.let_in(channel, &by.id()));

        // Sent anyway after one, the person is asked again after the next.
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.admit(&nina);
        let roles = r.log().members[&mallory.id()].roles.iter();
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.id().to_vec(),
            roles: roles.copied().collect(),
        });
        r.write(&by, given, None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.e.opening(channel).unwrap().mark();
        r.e.send_anyway(channel, first, now);
        assert_eq!(r.e.opening(channel), None);
        r.write(&nina, sight(channel, member(&nina), true), None);
        assert_eq!(r.e.opening(channel).unwrap().by, nina.id());
    }

    #[test]
    fn who_saw_a_channel_before_settles_who_sees_it() {
        let (mut r, by, mallory) = private();
        let (channel, bob) = (r.channel, Person::new());
        r.admit(&bob);
        r.write(&by, sight(channel, member(&mallory), false), None);
        let everyone = Subject::Role(EVERYONE);
        r.write(&mallory, sight(channel, everyone.clone(), true), None);
        let opened = r.e.opening(channel).unwrap();
        assert!(opened.outside().contains(&bob.id()));
        assert!(r.e.let_in(channel, &bob.id()));
        assert!(!r.e.let_in(channel, &by.id()));
        says(&mut r, "secret");
        // It names nobody anew: Bob saw it as much before.
        r.write(&by, sight(channel, everyone.clone(), true), None);
        assert!(r.e.opening(channel).is_some());
        // Bob is meant to see it, but not whoever joins.
        r.write(&by, sight(channel, member(&bob), true), None);
        assert!(!r.e.let_in(channel, &bob.id()));
        let waits = r.e.opening(channel).unwrap();
        assert!(waits.outside().is_empty() && waits.is_to_everyone());
        assert!(r.send_queued(99).is_none());
        let entry = r.signed(&by, sight(channel, everyone, false), None);
        // What waited there goes on.
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
        assert!(r.send_queued(99).is_some());
    }

    fn role(r: &mut Read, by: &Person, holders: &[&Person]) -> Id {
        let new = Change::CreateRole(pb::CreateRole {
            name: "Readers".into(),
            ..Default::default()
        });
        r.write(by, new, None);
        let role = r.log().head_sequence;
        for who in holders {
            let held = r.log().members[&who.id()].roles.iter().copied();
            gives(r, by, who, held.chain([role]).collect());
        }
        role
    }

    fn gives(r: &mut Read, by: &Person, who: &Person, roles: Vec<Id>) {
        let member = who.id().to_vec();
        let given = Change::SetMemberRoles(pb::SetMemberRoles { member, roles });
        r.write(by, given, None);
    }

    /// As the page writes it: all that is set for `who` at once.
    fn sets(channel: Id, who: Subject, allow: Permissions, deny: Permissions) -> Change {
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(Target::Channel(channel)),
            subject: Some(who),
            allow: allow.0,
            deny: deny.0,
        })
    }

    /// [`private`], where Mallory let herself and Eve in, and the owner has
    /// written since.
    fn two_let_in() -> (Read, Person, Person, Person) {
        let (mut r, by, mallory) = private();
        let (channel, eve) = (r.channel, Person::new());
        r.admit(&eve);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        r.write(&mallory, sight(channel, member(&eve), true), None);
        says(&mut r, "secret");
        (r, by, mallory, eve)
    }

    /// What waits goes to nobody the owner didn't take out.
    fn waits_for(r: &mut Read, who: &[&Person]) {
        let left = r.e.opening(r.channel).expect("it still waits");
        assert_eq!(*left.outside(), who.iter().map(|w| w.id()).collect());
        assert!(r.send_queued(99).is_none());
    }

    #[test]
    fn taking_out_one_of_two_lets_nothing_go_to_the_other() {
        let (mut r, by, mallory, eve) = two_let_in();
        let (channel, none) = (r.channel, Permissions::NONE);
        r.write(&by, sets(channel, member(&mallory), none, none), None);
        waits_for(&mut r, &[&eve]);
        // Nor does it change anything that she may do less there.
        let (view, files) = (Permissions::VIEW_CHANNEL, Permissions::ATTACH_FILES);
        r.write(&by, sets(channel, member(&eve), view, files), None);
        waits_for(&mut r, &[&eve]);
        r.e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        assert!(r.e.let_in(channel, &eve.id()));
        let entry = r.signed(&by, sets(channel, member(&eve), none, none), None);
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn changing_what_one_of_two_may_do_lets_nothing_go() {
        let (mut r, by, mallory, eve) = two_let_in();
        let (view, files) = (Permissions::VIEW_CHANNEL, Permissions::ATTACH_FILES);
        r.write(&by, sets(r.channel, member(&eve), view, files), None);
        waits_for(&mut r, &[&mallory, &eve]);
        let bob = Person::new();
        r.admit(&bob);
        // Letting in somebody else says nothing of them either.
        r.write(&by, sight(r.channel, member(&bob), true), None);
        waits_for(&mut r, &[&mallory, &eve]);
        assert!(!r.e.let_in(r.channel, &bob.id()));
    }

    #[test]
    fn whoever_is_newly_allowed_is_entitled_while_that_stands() {
        let (mut r, by, mallory, eve) = two_let_in();
        let channel = r.channel;
        r.write(&by, sight(channel, member(&mallory), false), None);
        let readers = role(&mut r, &by, &[&eve]);
        waits_for(&mut r, &[&eve]);
        let readers = Subject::Role(readers);
        r.write(&by, sight(channel, readers.clone(), true), None);
        assert_eq!(r.e.opening(channel), None);
        assert!(!r.e.let_in(channel, &eve.id()));
        r.e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        // Out of that again, she still sees it as Mallory let her in.
        let clear = sets(
            channel,
            readers.clone(),
            Permissions::NONE,
            Permissions::NONE,
        );
        r.write(&by, clear, None);
        assert_eq!(r.e.opening(channel).unwrap().outside(), &[eve.id()].into());
        // The same once the role is taken from her.
        r.write(&by, sight(channel, readers, true), None);
        assert_eq!(r.e.opening(channel), None);
        gives(&mut r, &by, &eve, vec![]);
        assert_eq!(r.e.opening(channel).unwrap().outside(), &[eve.id()].into());
        // Taken out and let in by the owner, she sees it by right.
        let clear = sets(channel, member(&eve), Permissions::NONE, Permissions::NONE);
        r.write(&by, clear, None);
        assert_eq!(r.e.opening(channel), None);
        r.write(&by, sight(channel, member(&eve), true), None);
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn whoever_was_let_in_by_a_role_and_for_themselves_is_out_once_both_are_gone() {
        let (mut r, by, mallory) = private();
        let (channel, eve, dana) = (r.channel, Person::new(), Person::new());
        r.admit(&eve);
        r.admit(&dana);
        let readers = Subject::Role(role(&mut r, &by, &[&eve, &dana]));
        r.write(&mallory, sight(channel, readers.clone(), true), None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        r.write(&mallory, sight(channel, member(&eve), true), None);
        says(&mut r, "secret");
        r.write(&by, sight(channel, member(&mallory), false), None);
        waits_for(&mut r, &[&eve, &dana]);
        let none = Permissions::NONE;
        r.write(&by, sets(channel, member(&eve), none, none), None);
        waits_for(&mut r, &[&eve, &dana]);
        // Dana is kept out for herself, the role still lets Eve in.
        r.write(&by, sight(channel, member(&dana), false), None);
        waits_for(&mut r, &[&eve]);
        // One change of the role settles it for all who hold it.
        r.write(&by, sets(channel, readers.clone(), none, none), None);
        assert_eq!(r.e.opening(channel), None);
        // What the owner allows the role, all who hold it see by right.
        r.write(&by, sight(channel, readers, true), None);
        r.write(&by, sets(channel, member(&dana), none, none), None);
        assert_eq!(r.e.opening(channel), None);
    }

    /// Dana reads there by a role; Mallory opens the channel to everyone.
    #[test]
    fn whoever_loses_what_let_them_read_there_sees_it_by_what_was_opened() {
        let (mut r, by, mallory) = private();
        let (channel, dana) = (r.channel, Person::new());
        r.admit(&dana);
        let readers = role(&mut r, &by, &[&dana]);
        r.write(&by, sight(channel, Subject::Role(readers), true), None);
        let everyone = Subject::Role(EVERYONE);
        r.write(&mallory, sight(channel, everyone.clone(), true), None);
        says(&mut r, "secret");
        waits_for(&mut r, &[&mallory]);
        gives(&mut r, &by, &dana, vec![]);
        waits_for(&mut r, &[&mallory, &dana]);
        r.write(&by, sight(channel, member(&mallory), false), None);
        waits_for(&mut r, &[&dana]);
        gives(&mut r, &by, &dana, vec![readers]);
        // With the way everyone had closed, the readers stay by right.
        r.write(&by, sight(channel, member(&dana), true), None);
        r.write(&by, sight(channel, everyone, false), None);
        assert_eq!(r.e.opening(channel), None);
        assert!(r.send_queued(99).is_some());
    }

    #[test]
    fn an_administrator_no_more_sees_it_by_what_was_opened() {
        let (mut r, by, mallory) = private();
        let (channel, dana) = (r.channel, Person::new());
        r.admit(&dana);
        let admin = Change::EditRole(pb::EditRole {
            role: role(&mut r, &by, &[&dana]),
            permissions: Some(Permissions::ADMINISTRATOR.0),
            ..Default::default()
        });
        r.write(&by, admin, None);
        let everyone = Subject::Role(EVERYONE);
        r.write(&mallory, sight(channel, everyone, true), None);
        says(&mut r, "secret");
        waits_for(&mut r, &[&mallory]);
        gives(&mut r, &by, &dana, vec![]);
        waits_for(&mut r, &[&mallory, &dana]);
    }

    /// Open to everyone and shut again, by right, it is what it was.
    #[test]
    fn whoever_was_let_in_waits_out_what_everyone_sees_for_a_while() {
        let (mut r, by, mallory, eve) = two_let_in();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        r.write(&by, sight(channel, everyone.clone(), true), None);
        assert_eq!(r.e.opening(channel), None);
        r.write(&by, sight(channel, everyone, false), None);
        waits_for(&mut r, &[&mallory, &eve]);
    }

    #[test]
    fn what_nobody_uses_yet_is_over_once_the_owner_shuts_it() {
        let (mut r, by, mallory) = private();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        r.write(&by, sight(channel, member(&mallory), false), None);
        r.write(&mallory, sight(channel, everyone.clone(), true), None);
        says(&mut r, "secret");
        waits_for(&mut r, &[]);
        // Whoever joins would see it.
        r.write(
            &by,
            sets(
                channel,
                member(&mallory),
                Permissions::NONE,
                Permissions::VIEW_CHANNEL,
            ),
            None,
        );
        waits_for(&mut r, &[]);
        r.write(&by, sight(channel, everyone, false), None);
        assert_eq!(r.e.opening(channel), None);
        assert!(r.send_queued(99).is_some());
    }

    #[test]
    fn a_channel_is_as_before_once_whoever_was_let_in_is_gone() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
        let kick = pb::Kick {
            member: mallory.id().to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::Kick(kick), None);
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn a_channel_waits_while_anyone_let_in_sees_it_and_again_once_one_is_back() {
        let (mut r, by, mallory) = private();
        let (channel, eve) = (r.channel, Person::new());
        r.admit(&eve);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        says(&mut r, "secret");
        // By the rules, as Mallory sees it now.
        r.write(&mallory, sight(channel, member(&eve), true), None);
        r.write(&mallory, Change::Leave(pb::Leave {}), None);
        assert!(r.e.opening(channel).is_some());
        assert!(r.e.let_in(channel, &eve.id()));
        assert!(r.send_queued(99).is_none());
        let entry = r.signed(&eve, Change::Leave(pb::Leave {}), None);
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
        r.join(&eve);
        assert!(r.e.opening(channel).is_some());

        // Whoever comes by someone entitled is, and settles it as well.
        let (nina, view) = (Person::new(), Subject::Role(EVERYONE));
        r.admit(&nina);
        let role = Change::CreateRole(pb::CreateRole {
            name: "Lead".into(),
            permissions: Permissions::ADMINISTRATOR.0,
            ..Default::default()
        });
        r.write(&by, role, None);
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.id().to_vec(),
            roles: vec![r.log().head_sequence],
        });
        r.write(&by, given, None);
        assert!(!r.e.let_in(channel, &nina.id()));
        assert!(r.e.opening(channel).is_some());
        // Eve isn't whom she names.
        r.write(&nina, sight(channel, view, false), None);
        assert!(r.e.opening(channel).is_some());
        r.write(&nina, sight(channel, member(&eve), false), None);
        assert_eq!(r.e.opening(channel), None);
    }

    fn kicks(who: &Person) -> Change {
        Change::Kick(pb::Kick {
            member: who.id().to_vec(),
            ..Default::default()
        })
    }

    #[test]
    fn an_opening_that_is_over_is_gone_once_someone_entitled_lets_people_in() {
        let view = |permissions: Permissions| {
            Change::EditRole(pb::EditRole {
                role: EVERYONE,
                permissions: Some(permissions.0),
                ..Default::default()
            })
        };
        for kicked_first in [true, false] {
            let (mut r, by, mallory) = private();
            let (channel, nina) = (r.channel, Person::new());
            r.admit(&Person::new());
            // Hidden by what everyone may do, and from Mallory's role.
            let keepers = *r.log().members[&mallory.id()].roles.first().unwrap();
            let role = Change::EditRole(pb::EditRole {
                role: keepers,
                permissions: Some(Permissions::MANAGE_ROLES.0 | Permissions::VIEW_CHANNEL.0),
                ..Default::default()
            });
            r.write(&by, role, None);
            r.write(&by, sight(channel, Subject::Role(keepers), false), None);
            let everyone = r.log().roles[&EVERYONE].permissions;
            let seen = everyone.union(Permissions::VIEW_CHANNEL);
            let hidden = Permissions(seen.0 & !Permissions::VIEW_CHANNEL.0);
            r.write(&by, view(hidden), None);
            let clear = Change::SetOverwrite(pb::SetOverwrite {
                target: Some(Target::Channel(channel)),
                subject: Some(Subject::Role(EVERYONE)),
                ..Default::default()
            });
            r.write(&by, clear, None);
            r.write(&mallory, sight(channel, member(&mallory), true), None);
            assert!(r.e.opening(channel).is_some());
            if kicked_first {
                r.write(&by, kicks(&mallory), None);
                assert_eq!(r.e.opening(channel), None);
                assert!(r.e.groups().openings.shadow.is_some());
            }
            r.write(&by, view(seen), None);
            if kicked_first {
                assert_eq!(r.e.opening(channel), None);
            } else {
                // She sees it still as she let herself in.
                assert!(r.e.opening(channel).is_some());
                r.write(&by, kicks(&mallory), None);
                assert_eq!(r.e.opening(channel), None);
            }
            r.admit(&nina);
            assert_eq!(r.e.opening(channel), None);
            if kicked_first {
                // Also Mallory sees it by right now.
                r.join(&mallory);
                assert_eq!(r.e.opening(channel), None);
            }
            says(&mut r, "hello");
            assert!(r.send_queued(99).is_some());
        }
    }

    #[test]
    fn a_channel_is_as_before_once_whoever_opened_it_closes_it() {
        let (mut r, _, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
        let entry = r.signed(&mallory, sight(channel, member(&mallory), false), None);
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
    }

    /// The rest of the queue goes on past what waits.
    #[test]
    fn a_deletion_and_a_key_pass_what_waits_and_the_words_keep_their_order() {
        let (mut r, _, mallory) = private();
        let (channel, now) = (r.channel, r.e.now_ms());
        says(&mut r, "before");
        r.send_queued(9).unwrap();
        r.accept(7, now / 1_000);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        says(&mut r, "one");
        says(&mut r, "two");
        let head = r.log().head_sequence;
        assert!(r.send_queued(head).is_none());
        let named = [(7, [1; 16])];
        r.e.delete_message(channel, &named, None, crate::Signing::Never, now);
        let queued = &mut r.e.outbox_mut().queue_mut(channel);
        if let Some(Outgoing::Text(deletion)) = queued.back_mut() {
            deletion.signed = true;
        }
        queued.push_back(Outgoing::Control(pb::Content::default()));
        r.e.pass_waiting(channel);
        let bodies = |r: &Read| -> Vec<String> {
            let queued = r.e.outbox().queue(channel).iter();
            queued
                .map(|o| match o {
                    Outgoing::Text(t) if t.deletes.is_empty() => t.body().to_owned(),
                    Outgoing::Text(_) => "deletion".into(),
                    _ => "key".into(),
                })
                .collect()
        };
        assert_eq!(bodies(&r), ["deletion", "key", "one", "two"]);
        r.e.pass_waiting(channel);
        assert_eq!(bodies(&r), ["deletion", "key", "one", "two"]);
        let (sent, _) = r.send_queued(head).unwrap();
        assert_eq!(sent.deletes.len(), 1);
    }

    #[test]
    fn a_restart_judges_from_the_first_entry_that_broke_the_rules() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        let kept = |r: &Read| pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        r.write(&by, sight(channel, Subject::Role(EVERYONE), false), None);
        // Nothing so far: only what comes next.
        assert_eq!(kept(&r).judges_from, r.log().head_sequence + 1);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.log().head_sequence;
        r.admit(&Person::new());
        let mut state = kept(&r);
        assert_eq!(state.judges_from, first);
        let restored = |state: &pb::ClientState| {
            Engine::restore(&state.encode_to_vec(), "chat.example").unwrap()
        };
        assert_eq!(restored(&state).opening(channel), r.e.opening(channel));
        // A log further on than the state is judged as well.
        let entry = r.signed(&by, sight(channel, member(&mallory), false), None);
        state.log.push(entry.clone());
        assert_eq!(restored(&state).opening(channel), None);
        r.e.take_entry(&entry);
        assert_eq!(kept(&r).judges_from, r.log().head_sequence + 1);
    }

    /// The changes of a channel's group from then may come after that.
    #[test]
    fn when_a_channel_was_seen_is_known_after_a_restart_until_its_group_is_past_it() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let from = r.log().head_sequence;
        r.write(&by, sight(channel, member(&by), true), None);
        r.write(&by, sight(channel, member(&mallory), false), None);
        let to = r.log().head_sequence;
        assert_eq!(r.e.opening(channel), None);
        let mut again = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        for e in [&mut r.e, &mut again] {
            let openings = &mut e.groups_mut().openings;
            let was_open =
                |o: &Openings| (from - 1..=to).map(|at| o.was_open(channel, at)).collect();
            let seen: Vec<bool> = was_open(openings);
            assert_eq!(seen, [false, true, true, false]);
            openings.past(channel, to - 1);
            assert_eq!(seen, was_open(openings));
            openings.past(channel, to);
            assert!(openings.seen.is_empty());
        }
    }

    /// A device that comes later isn't told of it, and goes by it all the same:
    /// it puts no links that the others leave out, and tells no keys.
    #[test]
    fn new_device_judges_the_log_from_its_first_entry() {
        let (mut r, by, mallory) = private();
        let (channel, ivan) = (r.channel, Person::new());
        r.admit(&ivan);
        let role = role(&mut r, &by, &[]);
        r.write(&mallory, sight(channel, Subject::Role(role), true), None);
        let mut state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        (state.judges_from, state.judged_first, state.judged_to) = (0, 0, 0);
        (state.opened_anyway, state.seen_open) = (Vec::new(), Vec::new());
        let mut new = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        let (log, me) = (r.log().clone(), new.identity());
        new.groups_mut().openings.start(Some(&log), &me);
        assert_eq!(new.opening(channel), None);
        // The role is given by who may, later on.
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: ivan.id().to_vec(),
            roles: vec![role],
        });
        let entry = r.signed(&by, given, None);
        r.e.take_entry(&entry);
        new.take_entry(&entry);
        let head = r.log().head_sequence;
        for e in [&r.e, &new] {
            let was_open = |at| e.groups().openings.was_open(channel, at);
            assert_eq!([head - 1, head].map(was_open), [false, true]);
            let none = e.groups().get_no_keys(&e.groups_around(), channel);
            assert_eq!(none, [ivan.id()].into());
        }
        assert_eq!(new.opening(channel), None);
    }

    /// A phone that comes on for the first time takes the whole log, and then the
    /// changes of the group that were made while the channel stood open.
    #[test]
    fn what_was_over_before_a_device_had_the_log_counts_for_the_steps_of_then() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let from = r.log().head_sequence;
        r.write(&by, sight(channel, member(&mallory), false), None);
        let to = r.log().head_sequence;
        r.write(&by, sight(channel, member(&by), true), None);
        let mut new = crate::engine::tests::engine();
        for entry in r.e.log().to_vec() {
            new.take_entry(&entry);
        }
        let log = new.community().unwrap().clone();
        assert_eq!(log.head_sequence, r.log().head_sequence);
        assert!(!new.groups().openings.started());
        let seen = |e: &Engine| [from - 1, from, to].map(|at| was_open(e, channel, at));
        fn was_open(e: &Engine, channel: Id, at: u64) -> bool {
            e.groups().openings.was_open(channel, at)
        }
        assert_eq!(seen(&new), [false, true, false]);
        let me = new.identity();
        new.groups_mut().openings.start(Some(&log), &me);
        assert_eq!(seen(&new), [false, true, false]);
        assert_eq!(new.opening(channel), None);
        let again = Engine::restore(&new.snapshot(), "chat.example").unwrap();
        assert_eq!(seen(&again), [false, true, false]);
    }

    /// As the app is with [`HOLDS_OPENED`] off.
    #[test]
    fn turned_off_nothing_waits_and_nothing_is_kept() {
        let (mut r, _, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
        // What an app that held it kept is left out as well.
        let kept = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        *r.e.groups_mut().openings = Openings::restored_as(false, &kept);
        assert_eq!(r.e.opening(channel), None);
        let (log, me) = (r.log().clone(), r.e.identity());
        r.e.groups_mut().openings.start(Some(&log), &me);
        r.write(
            &mallory,
            sight(channel, Subject::Role(EVERYONE), true),
            None,
        );
        assert_eq!(r.e.opening(channel), None);
        assert!(!r.e.let_in(channel, &mallory.id()));
        says(&mut r, "hello");
        assert!(r.send_queued(99).is_some());
        let state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        assert_eq!((state.judges_from, state.judged_to), (0, 0));
        assert!(state.opened_anyway.is_empty());
    }

    #[test]
    fn what_was_opened_before_this_app_judged_is_left_alone() {
        let (mut r, _, mallory) = private();
        let (channel, head) = (r.channel, r.log().head_sequence);
        r.e.groups_mut().openings.judges_from = head + 2;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert_eq!(r.e.opening(channel), None);
        // Nor does knowing the log further move where it began.
        let (log, me) = (r.log().clone(), r.e.identity());
        r.e.groups_mut().openings.start(Some(&log), &me);
        assert_eq!(r.e.groups().openings.judges_from, head + 2);
    }

    /// [`Read::write`], and the state kept is what judging the whole log
    /// anew finds, also after a restart.
    fn step(r: &mut Read, by: &Person, change: Change) {
        r.write(by, change, None);
        agrees(r);
    }

    fn agrees(r: &Read) {
        let mut state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        for anew in [false, true] {
            if anew {
                state.judges_from = 1;
            }
            let other = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
            assert_eq!(other.groups().openings.open, r.e.groups().openings.open);
            assert_eq!(
                other.groups().openings.accepted,
                r.e.groups().openings.accepted
            );
            assert_eq!(
                other.groups().openings.judges_from,
                r.e.groups().openings.judges_from
            );
        }
        let mut other = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        other.switch_mode(true).unwrap();
        assert_eq!(other.groups().openings.open, r.e.groups().openings.open);
        assert_eq!(
            other.groups().openings.accepted,
            r.e.groups().openings.accepted
        );
    }

    fn admitted<const N: usize>(r: &mut Read) -> [Person; N] {
        std::array::from_fn(|_| {
            let who = Person::new();
            r.admit(&who);
            who
        })
    }

    fn clear(channel: Id, who: Subject) -> Change {
        sets(channel, who, Permissions::NONE, Permissions::NONE)
    }

    fn may(role: Id, permissions: Permissions) -> Change {
        Change::EditRole(pb::EditRole {
            role,
            permissions: Some(permissions.0),
            ..Default::default()
        })
    }

    fn keepers(r: &Read, mallory: &Person) -> Id {
        *r.log().members[&mallory.id()].roles.first().unwrap()
    }

    #[test]
    fn whoever_reads_by_a_role_no_more_waits_once_let_in() {
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let readers = role(&mut r, &by, &[&dana]);
        step(&mut r, &by, sight(channel, Subject::Role(readers), true));
        step(&mut r, &mallory, sight(channel, member(&mallory), true));
        says(&mut r, "secret");
        gives(&mut r, &by, &dana, vec![]);
        step(&mut r, &mallory, sight(channel, member(&dana), true));
        step(&mut r, &by, clear(channel, member(&mallory)));
        waits_for(&mut r, &[&dana]);
    }

    #[test]
    fn whoever_was_let_in_and_is_back_waits() {
        let (mut r, by, mallory) = private();
        let (channel, [eve, dana]) = (r.channel, admitted(&mut r));
        step(&mut r, &mallory, sight(channel, member(&eve), true));
        step(&mut r, &mallory, sight(channel, member(&dana), true));
        says(&mut r, "secret");
        step(&mut r, &by, kicks(&dana));
        waits_for(&mut r, &[&eve]);
        r.join(&dana);
        agrees(&r);
        step(&mut r, &by, clear(channel, member(&eve)));
        waits_for(&mut r, &[&dana]);
    }

    #[test]
    fn whoever_gets_a_role_let_in_waits() {
        let (mut r, by, mallory) = private();
        let (channel, [eve, nina]) = (r.channel, admitted(&mut r));
        let guests = role(&mut r, &by, &[&eve]);
        step(
            &mut r,
            &mallory,
            sight(channel, Subject::Role(guests), true),
        );
        says(&mut r, "secret");
        gives(&mut r, &by, &nina, vec![guests]);
        gives(&mut r, &by, &eve, vec![]);
        agrees(&r);
        waits_for(&mut r, &[&nina]);

        // Held by nobody at first, and somebody else let in by right.
        let (mut r, by, mallory) = private();
        let (channel, [bob, nina]) = (r.channel, admitted(&mut r));
        let guests = role(&mut r, &by, &[]);
        step(
            &mut r,
            &mallory,
            sight(channel, Subject::Role(guests), true),
        );
        says(&mut r, "secret");
        // Which shows it to nobody yet.
        assert!(r.e.groups().openings.shadow.is_some());
        assert_eq!(r.e.opening(channel), None);
        gives(&mut r, &by, &nina, vec![guests]);
        step(&mut r, &by, sight(channel, member(&bob), true));
        waits_for(&mut r, &[&nina]);
    }

    /// Mallory may set for Dana what she can do already, as on a server that
    /// keeps the rules: what that is worth later is nobody's doing but the
    /// owner's.
    #[test]
    fn whoever_reads_there_anyway_is_not_let_in_by_being_allowed_to() {
        for (dana_first, everywhere) in [(true, false), (false, false), (false, true)] {
            let (mut r, by, mallory) = private();
            let (channel, [dana]) = (r.channel, admitted(&mut r));
            let readers = role(&mut r, &by, &[&dana]);
            if everywhere {
                // By a role that sees every channel, as nobody else does.
                let keepers = keepers(&r, &mallory);
                let everyone = r.log().roles[&EVERYONE].permissions;
                step(
                    &mut r,
                    &by,
                    may(keepers, Permissions::MANAGE_ROLES.union(VIEW)),
                );
                step(&mut r, &by, sight(channel, Subject::Role(keepers), false));
                step(&mut r, &by, may(readers, VIEW));
                step(&mut r, &by, may(EVERYONE, everyone.minus(VIEW)));
                step(&mut r, &by, clear(channel, Subject::Role(EVERYONE)));
            } else {
                step(&mut r, &by, sight(channel, Subject::Role(readers), true));
            }
            assert!(sees(r.log(), &dana.id(), channel));
            let allowed = r.signed(&mallory, sight(channel, member(&dana), true), None);
            assert_eq!(r.log().check_new(&allowed), Ok(()));
            let mut let_in = [&mallory, &dana];
            if dana_first {
                let_in.reverse();
            }
            for who in let_in {
                step(&mut r, &mallory, sight(channel, member(who), true));
            }
            waits_for(&mut r, &[&mallory]);
            step(&mut r, &by, clear(channel, member(&mallory)));
            gives(&mut r, &by, &dana, vec![]);
            agrees(&r);
            assert_eq!(r.e.opening(channel), None);
        }
    }

    fn category(r: &mut Read, by: &Person) -> Id {
        let new = pb::CreateCategory {
            name: "Rooms".into(),
            ..Default::default()
        };
        step(r, by, Change::CreateCategory(new));
        r.log().head_sequence
    }

    fn in_category(category: Id, who: Subject, allow: bool) -> Change {
        let Change::SetOverwrite(set) = sight(0, who, allow) else {
            unreachable!()
        };
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(Target::Category(category)),
            ..set
        })
    }

    fn clear_in_category(category: Id, who: Subject) -> Change {
        let Change::SetOverwrite(set) = in_category(category, who, true) else {
            unreachable!()
        };
        Change::SetOverwrite(pb::SetOverwrite { allow: 0, ..set })
    }

    fn moves(channel: Id, category: Option<Id>, synced: bool) -> Change {
        Change::EditChannel(pb::EditChannel {
            channel,
            category,
            synced_with_category: Some(synced),
            ..Default::default()
        })
    }

    #[test]
    fn nothing_by_right_opens_a_channel_that_was_shut_again() {
        let (mut r, by, mallory) = private();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        let [bob, eve, dana] = admitted(&mut r);
        let staff = role(&mut r, &by, &[&dana]);
        let admins = role(&mut r, &by, &[]);
        step(&mut r, &by, may(admins, Permissions::ADMINISTRATOR));
        step(&mut r, &by, sight(channel, Subject::Role(staff), true));
        step(&mut r, &mallory, sight(channel, everyone.clone(), true));
        waits_for(&mut r, &[&mallory, &bob, &eve]);
        step(&mut r, &by, sight(channel, everyone.clone(), false));
        assert!(r.e.groups().openings.shadow.is_none());
        gives(&mut r, &by, &bob, vec![staff]);
        agrees(&r);
        assert_eq!(r.e.opening(channel), None);
        gives(&mut r, &by, &bob, vec![admins]);
        assert_eq!(r.e.opening(channel), None);
        let rooms = category(&mut r, &by);
        step(&mut r, &by, in_category(rooms, everyone, false));
        step(&mut r, &by, in_category(rooms, member(&eve), true));
        step(&mut r, &by, moves(channel, Some(rooms), true));
        assert!(sees(r.log(), &eve.id(), channel));
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn what_a_role_may_do_elsewhere_opens_nothing_here() {
        let (mut r, by, mallory) = private();
        let (channel, [bob]) = (r.channel, admitted(&mut r));
        let fans = role(&mut r, &by, &[&bob]);
        let everyone = Subject::Role(EVERYONE);
        step(&mut r, &mallory, may(fans, VIEW));
        assert_eq!(r.e.opening(channel), None);
        // Nor once the owner opens the channel to that role.
        step(&mut r, &by, sight(channel, Subject::Role(fans), true));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &by, clear(channel, Subject::Role(fans)));
        // Whoever gets a role let in sees it by right with everyone.
        step(&mut r, &mallory, sight(channel, Subject::Role(fans), true));
        waits_for(&mut r, &[&bob]);
        step(&mut r, &by, sight(channel, everyone.clone(), true));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &by, sight(channel, everyone, false));
        waits_for(&mut r, &[&bob]);
    }

    #[test]
    fn whoever_sees_it_by_two_roles_together_waits() {
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let muted = role(&mut r, &by, &[&dana]);
        let guests = role(&mut r, &by, &[&dana]);
        step(&mut r, &by, sight(channel, member(&mallory), false));
        step(&mut r, &by, sight(channel, Subject::Role(EVERYONE), true));
        step(&mut r, &by, sight(channel, Subject::Role(muted), false));
        // Either role alone sees what it should.
        step(
            &mut r,
            &mallory,
            sight(channel, Subject::Role(guests), true),
        );
        waits_for(&mut r, &[&dana]);
        gives(&mut r, &by, &dana, vec![guests]);
        assert_eq!(r.e.opening(channel), None);
        gives(&mut r, &by, &dana, vec![muted, guests]);
        agrees(&r);
        waits_for(&mut r, &[&dana]);
    }

    #[test]
    fn whoever_is_let_in_by_what_a_role_may_do_or_who_holds_it_waits() {
        // Hidden by what everyone may do.
        let hidden = |r: &mut Read, by: &Person, mallory: &Person| {
            let (channel, keepers) = (r.channel, keepers(r, mallory));
            let everyone = r.log().roles[&EVERYONE].permissions;
            step(r, by, may(keepers, Permissions::MANAGE_ROLES.union(VIEW)));
            step(r, by, sight(channel, Subject::Role(keepers), false));
            step(r, by, may(EVERYONE, everyone.minus(VIEW)));
            step(r, by, clear(channel, Subject::Role(EVERYONE)));
        };
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let fans = role(&mut r, &by, &[&dana]);
        hidden(&mut r, &by, &mallory);
        step(&mut r, &mallory, may(fans, VIEW));
        waits_for(&mut r, &[&dana]);
        step(
            &mut r,
            &by,
            may(fans, VIEW.union(Permissions::ATTACH_FILES)),
        );
        waits_for(&mut r, &[&dana]);
        step(&mut r, &by, may(fans, Permissions::NONE));
        step(&mut r, &by, may(fans, VIEW));
        assert_eq!(r.e.opening(channel), None);

        // By getting a role that sees it.
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let readers = role(&mut r, &by, &[]);
        step(&mut r, &by, sight(channel, Subject::Role(readers), true));
        gives(&mut r, &mallory, &dana, vec![readers]);
        agrees(&r);
        waits_for(&mut r, &[&dana]);
        gives(&mut r, &by, &dana, vec![]);
        gives(&mut r, &by, &dana, vec![readers]);
        assert_eq!(r.e.opening(channel), None);

        // By losing one that is kept out, taken from them or deleted.
        for deleted in [false, true] {
            let (mut r, by, mallory) = private();
            let (channel, [dana]) = (r.channel, admitted(&mut r));
            let muted = role(&mut r, &by, &[&dana]);
            step(&mut r, &by, sight(channel, member(&mallory), false));
            step(&mut r, &by, sight(channel, Subject::Role(EVERYONE), true));
            step(&mut r, &by, sight(channel, Subject::Role(muted), false));
            if deleted {
                let gone = pb::DeleteRole { role: muted };
                step(&mut r, &mallory, Change::DeleteRole(gone));
            } else {
                gives(&mut r, &mallory, &dana, vec![]);
            }
            agrees(&r);
            waits_for(&mut r, &[&dana]);
            step(&mut r, &by, sight(channel, member(&dana), true));
            assert_eq!(r.e.opening(channel), None);
        }
    }

    #[test]
    fn whoever_is_let_in_by_moving_a_channel_waits() {
        let (mut r, by, mallory) = private();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        let [eve] = admitted(&mut r);
        let keepers = keepers(&r, &mallory);
        let manages = Permissions::MANAGE_ROLES.union(Permissions::MANAGE_CHANNELS);
        step(&mut r, &by, may(keepers, manages));
        let rooms = category(&mut r, &by);
        step(&mut r, &by, in_category(rooms, everyone.clone(), false));
        step(&mut r, &by, in_category(rooms, member(&eve), true));
        step(&mut r, &by, moves(channel, Some(rooms), false));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &mallory, moves(channel, None, true));
        waits_for(&mut r, &[&eve]);
        // Mallory allows it for the category, then for the channel, which
        // follows it no more.
        step(&mut r, &mallory, in_category(rooms, member(&mallory), true));
        waits_for(&mut r, &[&mallory, &eve]);
        let files = Permissions::ATTACH_FILES;
        let none = Permissions::NONE;
        step(
            &mut r,
            &by,
            sets(channel, everyone, none, VIEW.union(files)),
        );
        waits_for(&mut r, &[&mallory, &eve]);
        step(&mut r, &by, clear(channel, member(&mallory)));
        waits_for(&mut r, &[&eve]);
        // Where the owner puts it, what they set there is by right, but not
        // what Mallory did.
        step(&mut r, &by, moves(channel, None, true));
        waits_for(&mut r, &[&mallory]);
        step(&mut r, &by, clear_in_category(rooms, member(&mallory)));
        assert_eq!(r.e.opening(channel), None);
    }

    /// Someone may see a channel and yet not move it.
    #[test]
    fn a_move_against_the_rules_by_one_who_sees_it_waits() {
        let (mut r, by, _) = private();
        let (channel, everyone) = (r.channel, Subject::Role(EVERYONE));
        let [nina, eve] = admitted(&mut r);
        let movers = role(&mut r, &by, &[&nina]);
        step(&mut r, &by, may(movers, Permissions::MANAGE_CHANNELS));
        step(&mut r, &by, sight(channel, member(&nina), true));
        let rooms = category(&mut r, &by);
        step(&mut r, &by, in_category(rooms, everyone, false));
        step(&mut r, &by, in_category(rooms, member(&nina), true));
        step(&mut r, &by, in_category(rooms, member(&eve), true));
        step(&mut r, &nina, moves(channel, Some(rooms), true));
        waits_for(&mut r, &[&eve]);
        assert_eq!(r.e.opening(channel).unwrap().by, nina.id());
    }

    #[test]
    fn a_bot_let_in_waits_as_a_person_does() {
        let (mut r, by, mallory) = private();
        let (channel, keepers) = (r.channel, keepers(&r, &mallory));
        let manages = Permissions::MANAGE_ROLES.union(Permissions::MANAGE_SERVER);
        step(&mut r, &by, may(keepers, manages));
        let adds = |bot: &Person| {
            let grant = pb::ChannelGrant {
                channel,
                permissions: VIEW.0,
            };
            Change::AddBot(pb::AddBot {
                card: Some(sign_card(bot)),
                grants: vec![grant],
            })
        };
        let [theirs, ours] = [Person::bot(1), Person::bot(1)];
        step(&mut r, &mallory, sight(channel, member(&mallory), true));
        let bot = adds(&theirs);
        step(&mut r, &mallory, bot);
        let bot = adds(&ours);
        step(&mut r, &by, bot);
        says(&mut r, "secret");
        waits_for(&mut r, &[&mallory, &theirs]);
        step(&mut r, &by, clear(channel, member(&mallory)));
        waits_for(&mut r, &[&theirs]);
        let bot = theirs.id().to_vec();
        step(&mut r, &by, Change::RemoveBot(pb::RemoveBot { bot }));
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn a_second_way_in_hides_no_first() {
        // By the channel, then by the community.
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let fans = role(&mut r, &by, &[&dana]);
        step(&mut r, &mallory, sight(channel, Subject::Role(fans), true));
        step(&mut r, &mallory, may(fans, VIEW));
        waits_for(&mut r, &[&dana]);

        // By what kept a role out, then that role.
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let muted = role(&mut r, &by, &[&dana]);
        step(&mut r, &by, sight(channel, member(&mallory), false));
        step(&mut r, &by, sight(channel, Subject::Role(EVERYONE), true));
        step(&mut r, &by, sight(channel, Subject::Role(muted), false));
        step(&mut r, &mallory, clear(channel, Subject::Role(muted)));
        let gone = pb::DeleteRole { role: muted };
        step(&mut r, &mallory, Change::DeleteRole(gone));
        waits_for(&mut r, &[&dana]);

        // By everyone, then by a role that sees every channel.
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let everyone = Subject::Role(EVERYONE);
        let staff = role(&mut r, &by, &[]);
        let keepers = keepers(&r, &mallory);
        let all = r.log().roles[&EVERYONE].permissions;
        step(
            &mut r,
            &by,
            may(keepers, Permissions::MANAGE_ROLES.union(VIEW)),
        );
        step(&mut r, &by, sight(channel, member(&mallory), false));
        step(&mut r, &by, may(staff, VIEW));
        step(&mut r, &by, may(EVERYONE, all.minus(VIEW)));
        step(&mut r, &by, clear(channel, everyone.clone()));
        step(&mut r, &mallory, sight(channel, everyone.clone(), true));
        gives(&mut r, &mallory, &dana, vec![staff]);
        step(&mut r, &mallory, clear(channel, everyone));
        waits_for(&mut r, &[&dana]);
    }

    #[test]
    fn a_channel_put_in_a_category_that_was_opened_waits() {
        for moved in [false, true] {
            let (mut r, by, mallory) = private();
            let [eve] = admitted(&mut r);
            let rooms = category(&mut r, &by);
            step(
                &mut r,
                &by,
                in_category(rooms, Subject::Role(EVERYONE), false),
            );
            step(&mut r, &mallory, in_category(rooms, member(&eve), true));
            assert!(r.e.groups().openings.open.is_empty());
            if moved {
                let channel = r.channel;
                step(&mut r, &by, moves(channel, Some(rooms), true));
            } else {
                let new = pb::CreateChannel {
                    name: "plans".into(),
                    category: rooms,
                    ..Default::default()
                };
                step(&mut r, &by, Change::CreateChannel(new));
                r.channel = r.log().head_sequence;
            }
            let channel = r.channel;
            let opening = r.e.opening(channel).unwrap();
            assert_eq!(opening.by, mallory.id());
            assert_eq!(*opening.outside(), [eve.id()].into());
            // The same once the channel keeps for itself what was set there.
            let files = Permissions::ATTACH_FILES;
            let none = Permissions::NONE;
            step(&mut r, &by, sets(channel, member(&mallory), none, files));
            let opening = r.e.opening(r.channel).unwrap();
            assert_eq!(opening.by, mallory.id());
            step(&mut r, &by, clear_in_category(rooms, member(&eve)));
            assert!(r.e.let_in(r.channel, &eve.id()));
            step(&mut r, &by, clear(channel, member(&eve)));
            assert!(r.e.groups().openings.shadow.is_none());
        }
    }

    #[test]
    fn what_was_set_against_the_rules_waits_again_when_it_counts_again() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        let rooms = category(&mut r, &by);
        step(
            &mut r,
            &by,
            in_category(rooms, Subject::Role(EVERYONE), false),
        );
        step(&mut r, &mallory, sight(channel, member(&mallory), true));
        step(&mut r, &by, moves(channel, Some(rooms), true));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &by, moves(channel, None, false));
        waits_for(&mut r, &[&mallory]);
    }

    /// The owner sets more for whoever was let in: what they change alone.
    #[test]
    fn changing_something_else_makes_nothing_right() {
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let (guests, other) = (role(&mut r, &by, &[]), role(&mut r, &by, &[]));
        step(&mut r, &by, sight(channel, Subject::Role(guests), true));
        gives(&mut r, &mallory, &dana, vec![guests]);
        waits_for(&mut r, &[&dana]);
        gives(&mut r, &by, &dana, vec![guests, other]);
        agrees(&r);
        waits_for(&mut r, &[&dana]);
        // Mallory gives one role for another that sees as much.
        step(&mut r, &by, sight(channel, Subject::Role(other), true));
        gives(&mut r, &by, &dana, vec![other]);
        gives(&mut r, &by, &dana, vec![]);
        gives(&mut r, &by, &dana, vec![other]);
        agrees(&r);
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &mallory, sight(channel, member(&mallory), true));
        gives(&mut r, &mallory, &dana, vec![guests]);
        agrees(&r);
        waits_for(&mut r, &[&mallory]);
        // Taken by both, it is gone: given anew it lets Dana in.
        gives(&mut r, &mallory, &dana, vec![]);
        gives(&mut r, &mallory, &dana, vec![other]);
        waits_for(&mut r, &[&mallory, &dana]);
    }

    /// A member's roles are judged one by one, given before taken.
    #[test]
    fn a_role_given_for_another_is_judged_by_itself() {
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let (old, new) = (role(&mut r, &by, &[&dana]), role(&mut r, &by, &[]));
        for role in [old, new] {
            step(&mut r, &by, sight(channel, Subject::Role(role), true));
        }
        step(&mut r, &mallory, sight(channel, member(&mallory), true));
        // One for another that sees as much, as the rules allow.
        gives(&mut r, &mallory, &dana, vec![new]);
        step(&mut r, &by, clear(channel, member(&mallory)));
        assert!(r.e.groups().openings.shadow.is_none());

        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        let (old, new) = (role(&mut r, &by, &[&dana]), role(&mut r, &by, &[]));
        step(&mut r, &by, sight(channel, Subject::Role(old), true));
        let other = Change::CreateChannel(pb::CreateChannel {
            name: "other".into(),
            ..Default::default()
        });
        step(&mut r, &by, other);
        let other = r.log().head_sequence;
        step(&mut r, &by, sight(other, Subject::Role(EVERYONE), false));
        step(&mut r, &by, sight(other, Subject::Role(new), true));
        gives(&mut r, &mallory, &dana, vec![new]);
        assert_eq!(r.e.opening(channel), None);
        assert!(r.e.let_in(other, &dana.id()));
        gives(&mut r, &by, &dana, vec![]);
        assert!(r.e.groups().openings.shadow.is_none());
        gives(&mut r, &mallory, &dana, vec![old]);
        agrees(&r);
        waits_for(&mut r, &[&dana]);
    }

    #[test]
    fn sending_anyway_accepts_those_let_in_and_whoever_holds_their_role() {
        let (mut r, by, mallory) = private();
        let (channel, [eve, dana, bob]) = (r.channel, admitted(&mut r));
        let fans = role(&mut r, &by, &[&dana]);
        step(&mut r, &mallory, sight(channel, member(&mallory), true));
        step(&mut r, &mallory, sight(channel, Subject::Role(fans), true));
        let anyway = |r: &mut Read| {
            let (mark, now) = (r.e.opening(channel).unwrap().mark(), r.e.now_ms());
            r.e.send_anyway(channel, mark, now);
            assert_eq!(r.e.opening(channel), None);
            agrees(r);
        };
        anyway(&mut r);
        gives(&mut r, &by, &bob, vec![fans]);
        assert_eq!(r.e.opening(channel), None);
        // Mallory still lets nobody else in.
        step(&mut r, &mallory, sight(channel, member(&eve), true));
        waits_for(&mut r, &[&eve]);
        anyway(&mut r);
        // Out and in again.
        step(&mut r, &by, clear(channel, member(&eve)));
        step(&mut r, &by, clear(channel, Subject::Role(fans)));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &mallory, sight(channel, member(&eve), true));
        step(&mut r, &mallory, sight(channel, Subject::Role(fans), true));
        waits_for(&mut r, &[&eve, &dana, &bob]);
    }

    /// The log is replayed when the server's groups change.
    #[test]
    fn a_replay_starts_from_nothing() {
        let (mut r, by, mallory) = private();
        let (channel, [dana]) = (r.channel, admitted(&mut r));
        step(&mut r, &mallory, sight(channel, member(&dana), true));
        step(&mut r, &by, sight(channel, Subject::Role(EVERYONE), true));
        r.e.switch_mode(true).unwrap();
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &by, sight(channel, Subject::Role(EVERYONE), false));
        waits_for(&mut r, &[&dana]);
    }

    /// Mallory's own app, where she let herself in: her words go out. Once
    /// Eve is in too they wait, and name Eve alone.
    #[test]
    fn whoever_was_let_in_isn_t_kept_from_their_own_words() {
        let mut r = Read::joined();
        let me = me_of(&r.e);
        let (by, channel, [eve]) = (r.owner_key(), r.channel, admitted(&mut r));
        let role = Change::CreateRole(pb::CreateRole {
            name: "Keepers".into(),
            permissions: Permissions::MANAGE_ROLES.0,
            ..Default::default()
        });
        r.write(&by, role, None);
        let keepers = r.log().head_sequence;
        gives(&mut r, &by, &me, vec![keepers]);
        r.write(&by, sight(channel, Subject::Role(EVERYONE), false), None);
        let log = r.log().clone();
        r.e.groups_mut().openings.start(Some(&log), &me.id());
        r.write(&me, sight(channel, member(&me), true), None);
        assert!(r.e.groups().openings.shadow.is_some());
        assert_eq!(r.e.opening(channel), None);
        // By the rules, as she sees it now, but not without the first.
        r.write(&me, sight(channel, member(&eve), true), None);
        let opening = r.e.opening(channel).unwrap();
        assert_eq!(*opening.outside(), [eve.id()].into());
        agrees(&r);
    }

    /// The remedy is another there: they are removed.
    #[test]
    fn whoever_joined_against_the_rules_is_told_apart_and_whose_invite_it_was() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&by, sight(channel, Subject::Role(EVERYONE), true), None);
        r.write(&by, may(EVERYONE, VIEW | Permissions::CREATE_INVITE), None);
        let invites = |code: &[u8]| {
            Change::CreateInvite(pb::CreateInvite {
                code_hash: moose_core::community::invite_code_hash(code).to_vec(),
                ..Default::default()
            })
        };
        let timeout = |who: &Person, until| {
            Change::Timeout(pb::Timeout {
                member: who.id().to_vec(),
                until,
                ..Default::default()
            })
        };
        let [eve, bob, carol] = [(); 3].map(|()| Person::new());
        let until = r.e.now() + 3_600;
        // Each joins by the invite whose code is their key.
        step(&mut r, &mallory, invites(eve.id().as_bytes()));
        step(&mut r, &by, timeout(&mallory, until));
        assert_eq!(r.e.opening(channel), None);
        step(&mut r, &mallory, invites(bob.id().as_bytes()));
        assert_eq!(r.e.opening(channel), None);
        // Made before, by one who is only timed out.
        r.join(&eve);
        agrees(&r);
        assert_eq!(r.e.opening(channel), None);
        r.join(&bob);
        agrees(&r);
        let opening = r.e.opening(channel).unwrap();
        assert_eq!(opening.by, mallory.id());
        assert_eq!(opening.joined, Some(Joined::ByTimedOut));
        step(&mut r, &by, kicks(&bob));
        assert_eq!(r.e.opening(channel), None);

        r.admit(&carol);
        step(&mut r, &by, timeout(&carol, until));
        step(&mut r, &carol, Change::Leave(pb::Leave {}));
        r.join(&carol);
        agrees(&r);
        let opening = r.e.opening(channel).unwrap();
        assert_eq!(opening.by, carol.id());
        assert_eq!(opening.joined, Some(Joined::TimedOut));
        step(&mut r, &by, kicks(&carol));
        assert_eq!(r.e.opening(channel), None);

        step(&mut r, &by, kicks(&eve));
        let ban = pb::Ban {
            member: mallory.id().to_vec(),
            ..Default::default()
        };
        step(&mut r, &by, Change::Ban(ban));
        r.join(&eve);
        agrees(&r);
        let opening = r.e.opening(channel).unwrap();
        assert_eq!(opening.by, mallory.id());
        assert_eq!(opening.joined, Some(Joined::ByBanned));

        // Beside someone let in otherwise, that is what it is about.
        let [dana, fred] = admitted(&mut r);
        let lead = role(&mut r, &by, &[&dana]);
        step(&mut r, &by, may(lead, Permissions::MANAGE_ROLES));
        step(&mut r, &by, sight(channel, member(&dana), false));
        step(&mut r, &by, sight(channel, member(&fred), false));
        step(&mut r, &dana, sight(channel, member(&fred), true));
        let opening = r.e.opening(channel).unwrap();
        assert_eq!(*opening.outside(), [eve.id(), fred.id()].into());
        assert_eq!((opening.by, opening.joined), (dana.id(), None));
    }

    #[test]
    fn a_new_role_sees_what_everyone_was_let_into() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        step(
            &mut r,
            &mallory,
            sight(channel, Subject::Role(EVERYONE), true),
        );
        let new = role(&mut r, &by, &[]);
        assert!(r.e.opening(channel).unwrap().let_in.roles.contains(&new));
        agrees(&r);
        let gone = pb::DeleteChannel { channel };
        step(&mut r, &by, Change::DeleteChannel(gone));
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn whoever_began_it_is_named_also_once_they_left() {
        let (mut r, by, mallory) = private();
        let (channel, [eve, dana]) = (r.channel, admitted(&mut r));
        let helpers = role(&mut r, &by, &[&eve]);
        step(&mut r, &by, may(helpers, Permissions::MANAGE_ROLES));
        step(&mut r, &mallory, sight(channel, member(&eve), true));
        step(&mut r, &eve, sight(channel, member(&dana), true));
        step(&mut r, &mallory, Change::Leave(pb::Leave {}));
        assert_eq!(r.e.opening(channel).unwrap().by, mallory.id());
        // Of what Eve did alone, she is.
        step(&mut r, &by, clear(channel, member(&eve)));
        assert_eq!(r.e.opening(channel).unwrap().by, eve.id());
    }
}
