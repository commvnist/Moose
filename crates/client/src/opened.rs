//! Channels an entry opened against the rules for new entries.
//!
//! A server that keeps the rules refuses such an entry, but one that
//! doesn't can give it to every app, and a replay takes it, or members would
//! part. So each app also judges the entries that came since it first could:
//! where one opened a channel, what this person writes there waits until
//! nobody who was let in so sees it any longer, or the person sends anyway;
//! and those let in get no keys. Someone who saw the channel before settles
//! only whom an entry of theirs names: whoever they take out is gone, and
//! whoever they newly allow to see it sees it by right, for as long as that
//! stands. Each entry is judged once: what stands is kept with the state.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{Community, EVERYONE, Effect, Id, Subject};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed, set_overwrite, set_overwrite::Target};

use crate::{Engine, Event, Outgoing};

/// How a channel was opened against the rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    /// Who did it.
    pub by: PublicKey,
    /// The entry that did.
    pub sequence: u64,
    /// Who saw the channel before, or came to see it first by an entry of
    /// one who did.
    entitled: BTreeSet<PublicKey>,
    /// Whom it let in and one who is entitled has newly allowed since, each
    /// with the roles (or for themselves: none) that were: they are entitled
    /// while one of those lets them see it.
    granted: BTreeMap<PublicKey, BTreeSet<Option<Id>>>,
    /// Who else sees it now.
    outside: BTreeSet<PublicKey>,
    /// Whom it let in, now or for a while.
    gone: BTreeSet<PublicKey>,
    /// It let everyone see it, also who joins later.
    everyone: bool,
    /// Nobody else has seen it yet: who does may come later.
    unused: bool,
}

impl Opening {
    /// Whether anyone who isn't entitled to sees the channel, or may. Else
    /// it is over, and only who was let in is kept, as they may come back.
    fn stands(&self) -> bool {
        self.unused || self.everyone || !self.outside.is_empty()
    }

    fn is_entitled(&self, member: &PublicKey) -> bool {
        self.entitled.contains(member) || self.granted.contains_key(member)
    }

    /// Who sees the channel and shouldn't.
    pub fn outside(&self) -> &BTreeSet<PublicKey> {
        &self.outside
    }

    /// Whether everyone who joins sees it as well.
    pub fn is_to_everyone(&self) -> bool {
        self.everyone
    }

    /// `old` goes on as `new`.
    fn rekey(&mut self, old: &PublicKey, new: PublicKey) {
        for keys in [&mut self.entitled, &mut self.outside, &mut self.gone] {
            if keys.remove(old) {
                keys.insert(new);
            }
        }
        if let Some(by) = self.granted.remove(old) {
            self.granted.insert(new, by);
        }
    }

    /// Leaves out what no longer lets anyone see the channel.
    fn drop_grants(&mut self, c: &Community, channel: Id) {
        self.granted.retain(|member, by| {
            by.retain(|by| match by {
                None => allows(c, channel, &Subject::Member(*member)),
                Some(role) if *role == EVERYONE => everyone_sees(c, channel),
                Some(role) => {
                    let held = c.members.get(member);
                    held.is_some_and(|m| m.roles.contains(role))
                        && allows(c, channel, &Subject::Role(*role))
                }
            });
            !by.is_empty()
        });
    }

    /// After `change`, which `before` says was by someone entitled or not.
    fn moved(&mut self, c: &Community, channel: Id, change: &Change, before: &Before) {
        let sees_it = viewers(c, channel, c.head_time);
        self.drop_grants(c, channel);
        let everyone = everyone_sees(c, channel);
        self.everyone &= everyone;
        if before.right {
            // Whoever is newly allowed to see it is meant to.
            let to = match subject(change) {
                who if everyone && !before.everyone => {
                    let named = who == Some(Subject::Role(EVERYONE));
                    (named || !self.stands()).then_some(Some(EVERYONE))
                }
                Some(who) if !before.allowed && allows(c, channel, &who) => Some(match who {
                    Subject::Role(role) => Some(role),
                    Subject::Member(_) => None,
                }),
                _ => None,
            };
            if let Some(to) = to {
                let named = |m: &&PublicKey| match to {
                    None => subject(change) == Some(Subject::Member(**m)),
                    Some(EVERYONE) => true,
                    Some(role) => c.members.get(*m).is_some_and(|m| m.roles.contains(&role)),
                };
                for member in self.gone.iter().filter(named) {
                    self.granted.entry(*member).or_default().insert(to);
                }
            }
            if sets_access(c, change, channel) {
                self.unused = false;
            }
        }
        // Whoever loses what let them see the channel, and sees it still, may
        // do so by what this opened.
        if self.stands() {
            for (member, by) in &before.ways {
                let left = ways(c, channel, member);
                if !by.is_subset(&left) && sees_it.contains(member) && !sees_all(c, member) {
                    self.entitled.remove(member);
                    self.gone.insert(*member);
                }
            }
        }
        let stood = self.stands();
        let mut outside: BTreeSet<_> = sees_it.into_iter().collect();
        outside.retain(|m| !self.granted.contains_key(m));
        if stood {
            outside.retain(|m| !self.entitled.contains(m));
            if before.right {
                // Whoever comes by this entry comes by right.
                let known = |m: &PublicKey| self.outside.contains(m) || self.gone.contains(m);
                let new: Vec<_> = outside.iter().filter(|m| !known(m)).copied().collect();
                outside.retain(known);
                self.entitled.extend(new);
            }
        } else {
            let (back, rest) = outside.into_iter().partition(|m| self.gone.contains(m));
            outside = back;
            if !outside.is_empty() {
                self.entitled = rest;
            }
        }
        self.unused &= outside.is_empty();
        let earlier = std::mem::replace(&mut self.outside, outside);
        self.gone.extend(earlier);
        self.gone.extend(self.outside.iter().copied());
        if !self.stands() {
            self.entitled.clear();
        }
    }
}

/// A channel opened before, as an entry finds it.
#[derive(Default)]
struct Before {
    /// Whether the entry's author may let people in there.
    right: bool,
    /// Whether everyone sees it.
    everyone: bool,
    /// Whether whom the entry names is allowed to see it.
    allowed: bool,
    /// For everyone who is entitled, and was before it was opened, what lets
    /// them see it: what is set for them alone, or for a role they hold.
    ways: BTreeMap<PublicKey, BTreeSet<Option<Id>>>,
}

/// What [`Engine::judge_opening`] finds before an entry is applied.
#[derive(Default)]
pub(crate) struct Judged {
    /// The channels it opens against the rules, with who sees each and
    /// whether everyone does.
    opened: Vec<(Id, BTreeSet<PublicKey>, bool)>,
    /// Those opened before.
    before: BTreeMap<Id, Before>,
}

#[derive(Default)]
pub(crate) struct Openings {
    /// The log sequence from which entries are judged; 0: none yet.
    pub(crate) judges_from: u64,
    /// Up to where they were (exclusive).
    judged_to: u64,
    channels: BTreeMap<Id, Opening>,
    /// For each channel, the newest entry the person sent anyway after.
    anyway: BTreeMap<Id, u64>,
}

impl Openings {
    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        let keys = |keys: &[Vec<u8>]| {
            let keys = keys.iter().map(|k| PublicKey::from_bytes(k));
            keys.collect::<Result<BTreeSet<_>, _>>().ok()
        };
        let granted = |all: &[pb::OpeningGrant]| {
            let mut granted = BTreeMap::<_, BTreeSet<_>>::new();
            for g in all {
                let member = PublicKey::from_bytes(&g.member).ok()?;
                granted.entry(member).or_default().insert(g.role);
            }
            Some(granted)
        };
        let opening = |o: &pb::ChannelOpening| {
            let opening = Opening {
                by: PublicKey::from_bytes(&o.by).ok()?,
                sequence: o.sequence,
                entitled: keys(&o.entitled)?,
                outside: keys(&o.outside)?,
                gone: keys(&o.gone)?,
                granted: granted(&o.granted)?,
                everyone: o.everyone,
                unused: o.unused,
            };
            Some((o.channel, opening))
        };
        let channels: Option<_> = state.openings.iter().map(opening).collect();
        let anyway = state.opened_anyway.iter();
        Self {
            judges_from: state.judges_from,
            // What can't be read is judged again.
            judged_to: if channels.is_some() {
                state.judged_to
            } else {
                0
            },
            channels: channels.unwrap_or_default(),
            anyway: anyway.map(|o| (o.channel, o.sequence)).collect(),
        }
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        let keys = |keys: &BTreeSet<PublicKey>| keys.iter().map(|k| k.to_vec()).collect();
        state.judges_from = self.judges_from;
        state.judged_to = self.judged_to;
        let channels = self.channels.iter();
        state.openings = channels
            .map(|(&channel, o)| pb::ChannelOpening {
                channel,
                sequence: o.sequence,
                by: o.by.to_vec(),
                entitled: keys(&o.entitled),
                outside: keys(&o.outside),
                gone: keys(&o.gone),
                unused: o.unused,
                everyone: o.everyone,
                granted: (o.granted.iter())
                    .flat_map(|(member, by)| by.iter().map(|&role| (member.to_vec(), role)))
                    .map(|(member, role)| pb::OpeningGrant { member, role })
                    .collect(),
            })
            .collect();
        let anyway = self.anyway.iter();
        state.opened_anyway = anyway
            .map(|(&channel, &sequence)| pb::OpenedAnyway { channel, sequence })
            .collect();
    }

    /// Whether the entry `sequence` is still to be judged.
    fn judges(&self, sequence: u64) -> bool {
        self.judges_from != 0 && sequence >= self.judges_from.max(self.judged_to)
    }

    /// The log is known up to `head`: what comes after is judged.
    pub(crate) fn start(&mut self, head: u64) {
        if self.judges_from == 0 {
            self.judges_from = head + 1;
        }
    }

    /// How `channel` was opened, unless the person sends there anyway.
    pub(crate) fn of(&self, channel: Id) -> Option<&Opening> {
        let anyway = self.anyway.get(&channel).copied().unwrap_or(0);
        let opening = self.channels.get(&channel);
        opening.filter(|o| o.sequence > anyway && o.stands())
    }

    /// Whether `member` is in `channel` only by such an opening.
    pub(crate) fn let_in(&self, channel: Id, member: &PublicKey) -> bool {
        self.of(channel).is_some_and(|o| !o.is_entitled(member))
    }
}

/// Who sees `channel` at `now`.
fn viewers(c: &Community, channel: Id, now: u64) -> BTreeSet<PublicKey> {
    let members = c.members.keys().copied();
    members.filter(|m| sees(c, m, channel, now)).collect()
}

fn sees(c: &Community, member: &PublicKey, channel: Id, now: u64) -> bool {
    let permissions = c.channel_permissions(member, channel, now);
    permissions.contains(Permissions::VIEW_CHANNEL)
}

/// Whether `who` sees every channel there is.
fn sees_all(c: &Community, who: &PublicKey) -> bool {
    c.acts_as_owner(who) || (c.base_permissions(who)).contains(Permissions::ADMINISTRATOR)
}

/// Whether everyone who holds no role sees `channel`.
fn everyone_sees(c: &Community, channel: Id) -> bool {
    let permissions = c.role_permissions(EVERYONE, channel);
    permissions.contains(Permissions::VIEW_CHANNEL)
}

/// Whether what is set in `channel` for `who` allows them to see it.
fn allows(c: &Community, channel: Id, who: &Subject) -> bool {
    let channel = c.channels.get(&channel);
    let set = channel.and_then(|ch| c.overwrites_of(ch).get(who));
    set.is_some_and(|o| o.allow.contains(Permissions::VIEW_CHANNEL))
}

/// What is set in `channel` that lets `member` see it: for them alone
/// (none), or for a role they hold; [`EVERYONE`] where they see every one.
fn ways(c: &Community, channel: Id, member: &PublicKey) -> BTreeSet<Option<Id>> {
    let roles = c.members.get(member).into_iter().flat_map(|m| &m.roles);
    let roles = roles.filter(|&&role| allows(c, channel, &Subject::Role(role)));
    let alone = allows(c, channel, &Subject::Member(*member)).then_some(None);
    let every = sees_all(c, member).then_some(Some(EVERYONE));
    let set = roles.map(|&role| Some(role));
    set.chain(alone).chain(every).collect()
}

/// Whom `change` sets something for.
fn subject(change: &Change) -> Option<Subject> {
    let Change::SetOverwrite(o) = change else {
        return None;
    };
    Some(match o.subject.as_ref()? {
        set_overwrite::Subject::Role(role) => Subject::Role(*role),
        set_overwrite::Subject::Member(m) => Subject::Member(PublicKey::from_bytes(m).ok()?),
    })
}

/// Whether `change` can let someone into a channel who is a member already.
fn may_let_in(change: &Change) -> bool {
    !matches!(
        change,
        Change::Join(_)
            | Change::Leave(_)
            | Change::Kick(_)
            | Change::Ban(_)
            | Change::Unban(_)
            | Change::SetNickname(_)
            | Change::DeleteMessage(_)
            | Change::RotateIdentity(_)
            | Change::UpdateIdentity(_)
            | Change::CreateInvite(_)
            | Change::RevokeInvite(_)
    )
}

/// Whether `change` sets who sees `channel`.
fn sets_access(c: &Community, change: &Change, channel: Id) -> bool {
    match change {
        Change::EditChannel(e) => {
            e.channel == channel && (e.category.is_some() || e.synced_with_category.is_some())
        }
        Change::SetOverwrite(o) => match o.target {
            Some(Target::Channel(id)) => id == channel,
            Some(Target::Category(id)) => c
                .channels
                .get(&channel)
                .is_some_and(|ch| ch.synced && ch.category == Some(id)),
            None => false,
        },
        _ => false,
    }
}

impl Engine {
    /// Judges `signed`, the next of the log, before it is applied; `entry`
    /// is what it holds.
    pub(crate) fn judge_opening(&self, signed: &Signed, entry: &pb::CommunityEntry) -> Judged {
        let judges = self.openings.judges(entry.sequence);
        let Some(c) = self.community.as_ref().filter(|_| judges) else {
            return Judged::default();
        };
        let now = c.head_time;
        let opened = c.opened_against_rules(signed).into_iter();
        let opened = opened.map(|ch| (ch, viewers(c, ch, now), everyone_sees(c, ch)));
        let mut judged = Judged {
            opened: opened.collect(),
            before: BTreeMap::new(),
        };
        let Some(change) = entry.change.as_ref().filter(|c| may_let_in(c)) else {
            return judged;
        };
        let author = PublicKey::from_bytes(&entry.author).ok();
        let author = author.filter(|a| c.members.contains_key(a));
        // A channel moved elsewhere takes all that is set there at once.
        let one_by_one = !matches!(change, Change::EditChannel(_));
        for (&channel, o) in &self.openings.channels {
            let right = author.is_some_and(|a| {
                let may = if o.stands() {
                    o.is_entitled(&a)
                } else {
                    sees(c, &a, channel, now)
                };
                may || sees_all(c, &a)
            });
            // Whoever does it themselves knows what they do.
            let entitled = (o.entitled.iter())
                .filter(|m| one_by_one && o.stands() && author.as_ref() != Some(m));
            let ways = entitled.map(|m| (*m, ways(c, channel, m)));
            let before = Before {
                right,
                everyone: everyone_sees(c, channel),
                allowed: subject(change).is_some_and(|who| allows(c, channel, &who)),
                ways: ways.collect(),
            };
            judged.before.insert(channel, before);
        }
        judged
    }

    /// After an entry: those channels wait from here on. Answers those that
    /// no longer do.
    pub(crate) fn openings_after(
        &mut self,
        entry: &pb::CommunityEntry,
        effect: &Effect,
        judged: Judged,
    ) -> Vec<Id> {
        if !self.openings.judges(entry.sequence) {
            return Vec::new();
        }
        self.openings.judged_to = entry.sequence + 1;
        let Judged { opened, mut before } = judged;
        if opened.is_empty() && self.openings.channels.is_empty() {
            return Vec::new();
        }
        let (Some(c), Some(change)) = (&self.community, &entry.change) else {
            return Vec::new();
        };
        let Ok(author) = PublicKey::from_bytes(&entry.author) else {
            return Vec::new();
        };
        let moves = !matches!(
            effect,
            Effect::None
                | Effect::IdentityDisputed(_)
                | Effect::HubMoved(_)
                | Effect::ReplicasChanged
                | Effect::MessageDeleted { .. }
        );
        let (mut settled, mut resumed) = (Vec::new(), Vec::new());
        for (&channel, opening) in &mut self.openings.channels {
            if !c.channels.contains_key(&channel) {
                settled.push(channel);
                continue;
            }
            if !moves {
                continue;
            }
            if let Effect::IdentityRotated { old, new } = effect {
                opening.rekey(old, *new);
            }
            let stood = opening.stands();
            let before = before.remove(&channel).unwrap_or_default();
            opening.moved(c, channel, change, &before);
            if stood && !opening.stands() {
                resumed.push(channel);
                if before.right && sets_access(c, change, channel) {
                    self.openings.anyway.remove(&channel);
                }
            }
        }
        // One this very entry opens stays.
        settled.retain(|channel| opened.iter().all(|(id, ..)| id != channel));
        for channel in &settled {
            self.openings.channels.remove(channel);
            self.openings.anyway.remove(channel);
        }
        for (channel, mut entitled, everyone) in opened {
            // Whoever an earlier one let in hasn't seen it by right since.
            let mut to_everyone = !everyone && everyone_sees(c, channel);
            if let Some(earlier) = self.openings.of(channel) {
                entitled.retain(|m| earlier.is_entitled(m));
                to_everyone |= earlier.everyone;
            }
            let (granted, mut gone) = (self.openings.channels.remove(&channel))
                .map(|o| (o.granted, o.gone))
                .unwrap_or_default();
            entitled.retain(|m| !granted.contains_key(m));
            let mut outside = viewers(c, channel, c.head_time);
            outside.retain(|m| !entitled.contains(m) && !granted.contains_key(m));
            gone.extend(outside.iter().copied());
            gone.retain(|m| !entitled.contains(m));
            let opening = Opening {
                by: author,
                sequence: entry.sequence,
                entitled,
                granted,
                unused: outside.is_empty(),
                everyone: to_everyone,
                outside,
                gone,
            };
            self.openings.channels.insert(channel, opening);
        }
        settled.extend(resumed);
        settled
    }

    /// Whether `next`, queued in `channel`, waits for the person: words
    /// they wrote. A deletion takes words away, an edit of a message deleted
    /// since says none, and the rest carries none.
    pub(crate) fn waits_for_person(&self, channel: Id, next: &Outgoing) -> bool {
        self.openings.of(channel).is_some()
            && matches!(next, Outgoing::Text(text)
                if text.deletes.is_empty() && !self.says_nothing(channel, text))
    }

    /// Puts what doesn't wait for the person before what does in `channel`'s
    /// queue, each in its order.
    pub(crate) fn pass_waiting(&mut self, channel: Id) {
        let Some(ch) = self.channels.get(&channel) else {
            return;
        };
        let queued = ch.outbox.iter();
        let waits: Vec<bool> = queued.map(|o| self.waits_for_person(channel, o)).collect();
        if waits.is_sorted() {
            return;
        }
        let ch = self.channels.get_mut(&channel).expect("as above");
        let mut waits = waits.into_iter();
        let (held, next): (Vec<_>, Vec<_>) =
            (ch.outbox.drain(..)).partition(|_| waits.next().expect("one for each"));
        ch.outbox.extend(next.into_iter().chain(held));
    }

    /// How `channel` was opened against the rules, where what is written
    /// there waits for that.
    pub fn opening(&self, channel: Id) -> Option<&Opening> {
        self.openings.of(channel)
    }

    /// The person chose to send in `channel` though the entry `sequence`
    /// opened it; one that opens it later asks again.
    pub fn send_anyway(&mut self, channel: Id, sequence: u64, now_ms: u64) {
        self.set_time(now_ms);
        let asked = self.openings.of(channel);
        if asked.is_none_or(|o| o.sequence != sequence) {
            return;
        }
        self.openings.anyway.insert(channel, sequence);
        self.keep(crate::Keep::State);
        self.events.push(Event::CommunityChanged);
        self.sync_channel(channel);
        self.pump();
    }
}

#[cfg(test)]
mod tests {
    use moose_core::community::EVERYONE;
    use moose_core::keys::SigningKey;
    use moose_proto::Message as _;
    use moose_proto::v1::set_overwrite::Subject;

    use super::*;
    use crate::names_keys::Read;

    /// Sets what `who` may do about seeing `channel`.
    fn sight(channel: Id, who: Subject, allow: bool) -> Change {
        let view = Permissions::VIEW_CHANNEL.0;
        Change::SetOverwrite(pb::SetOverwrite {
            target: Some(Target::Channel(channel)),
            subject: Some(who),
            allow: if allow { view } else { 0 },
            deny: if allow { 0 } else { view },
        })
    }

    fn member(who: &SigningKey) -> Subject {
        Subject::Member(who.public().to_vec())
    }

    /// The owner's app, a channel only the owner sees, and Mallory, who
    /// manages roles.
    fn private() -> (Read, SigningKey, SigningKey) {
        let mut r = Read::owned();
        let (by, mallory) = (r.owner_key(), SigningKey::generate());
        r.admit(&mallory);
        let role = Change::CreateRole(pb::CreateRole {
            name: "Keepers".into(),
            permissions: Permissions::MANAGE_ROLES.0,
            ..Default::default()
        });
        r.write(&by, role, None);
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: mallory.public().to_vec(),
            roles: vec![r.log().head_sequence],
        });
        r.write(&by, given, None);
        r.write(&by, sight(r.channel, Subject::Role(EVERYONE), false), None);
        let head = r.log().head_sequence;
        r.e.openings.start(head);
        // Nothing waits for word of the moderators.
        r.e.attestations_failed();
        r.e.attest_failed();
        (r, by, mallory)
    }

    fn says(r: &mut Read, body: &str) {
        let (channel, now) = (r.channel, r.e.now_ms);
        r.e.send_text(channel, body, now);
    }

    #[test]
    fn what_is_written_in_a_channel_opened_unseen_waits_for_the_person() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.e.opening(channel).unwrap().clone();
        assert_eq!(first.by, mallory.public());
        assert_eq!(first.sequence, r.log().head_sequence);
        says(&mut r, "secret");
        assert!(r.send_queued(99).is_none());
        // Mallory sees it now, and so sets who does by the rules.
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert_eq!(r.e.opening(channel), Some(&first));
        // Not for another entry than the one shown.
        let now = r.e.now_ms;
        r.e.send_anyway(channel, first.sequence - 1, now);
        assert!(r.send_queued(99).is_none());
        r.e.send_anyway(channel, first.sequence, now);
        let (sent, _) = r.send_queued(99).unwrap();
        assert_eq!(sent.channel, channel);
        r.accept(1, now / 1_000);

        // Kept through a restart, and only for that entry.
        let mut kept = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        assert_eq!(kept.opening(channel), None);
        assert!(kept.openings.channels.contains_key(&channel));
        kept.openings.anyway.clear();
        assert_eq!(kept.opening(channel), Some(&first));

        r.write(&by, sight(channel, member(&mallory), false), None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert!(r.e.opening(channel).is_some());
    }

    #[test]
    fn a_channel_opened_twice_asks_again_and_lets_neither_in() {
        let (mut r, by, mallory) = private();
        let (channel, nina) = (r.channel, SigningKey::generate());
        r.admit(&nina);
        let roles = r.log().members[&mallory.public()].roles.iter();
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.public().to_vec(),
            roles: roles.copied().collect(),
        });
        r.write(&by, given, None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let (first, now) = (r.e.opening(channel).unwrap().sequence, r.e.now_ms);
        r.write(&nina, sight(channel, member(&nina), true), None);
        let second = r.e.opening(channel).unwrap();
        assert_eq!(second.by, nina.public());
        assert!(second.sequence > first);
        // Whom the first let in saw it when the second came, but not by right.
        assert!(r.e.openings.let_in(channel, &mallory.public()));
        assert!(r.e.openings.let_in(channel, &nina.public()));
        assert!(!r.e.openings.let_in(channel, &by.public()));

        // Sent anyway after one, the person is asked again after the next.
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.admit(&nina);
        let roles = r.log().members[&mallory.public()].roles.iter();
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.public().to_vec(),
            roles: roles.copied().collect(),
        });
        r.write(&by, given, None);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.e.opening(channel).unwrap().sequence;
        r.e.send_anyway(channel, first, now);
        assert_eq!(r.e.opening(channel), None);
        r.write(&nina, sight(channel, member(&nina), true), None);
        assert_eq!(r.e.opening(channel).unwrap().by, nina.public());
    }

    #[test]
    fn who_saw_a_channel_before_settles_who_sees_it() {
        let (mut r, by, mallory) = private();
        let (channel, bob) = (r.channel, SigningKey::generate());
        r.admit(&bob);
        r.write(&by, sight(channel, member(&mallory), false), None);
        let everyone = Subject::Role(EVERYONE);
        r.write(&mallory, sight(channel, everyone.clone(), true), None);
        let opened = r.e.opening(channel).unwrap();
        assert!(opened.outside.contains(&bob.public()));
        assert!(r.e.openings.let_in(channel, &bob.public()));
        assert!(!r.e.openings.let_in(channel, &by.public()));
        says(&mut r, "secret");
        // It names nobody anew: Bob saw it as much before.
        r.write(&by, sight(channel, everyone.clone(), true), None);
        assert!(r.e.opening(channel).is_some());
        // Bob is meant to see it, but not whoever joins.
        r.write(&by, sight(channel, member(&bob), true), None);
        assert!(!r.e.openings.let_in(channel, &bob.public()));
        let waits = r.e.opening(channel).unwrap();
        assert!(waits.outside().is_empty() && waits.is_to_everyone());
        assert!(r.send_queued(99).is_none());
        let entry = r.signed(&by, sight(channel, everyone, false), None);
        // What waited there goes on.
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
        assert!(r.send_queued(99).is_some());
    }

    fn role(r: &mut Read, by: &SigningKey, holders: &[&SigningKey]) -> Id {
        let new = Change::CreateRole(pb::CreateRole {
            name: "Readers".into(),
            ..Default::default()
        });
        r.write(by, new, None);
        let role = r.log().head_sequence;
        for who in holders {
            let held = r.log().members[&who.public()].roles.iter().copied();
            gives(r, by, who, held.chain([role]).collect());
        }
        role
    }

    fn gives(r: &mut Read, by: &SigningKey, who: &SigningKey, roles: Vec<Id>) {
        let member = who.public().to_vec();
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
    fn two_let_in() -> (Read, SigningKey, SigningKey, SigningKey) {
        let (mut r, by, mallory) = private();
        let (channel, eve) = (r.channel, SigningKey::generate());
        r.admit(&eve);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        r.write(&mallory, sight(channel, member(&eve), true), None);
        says(&mut r, "secret");
        (r, by, mallory, eve)
    }

    /// What waits goes to nobody the owner didn't take out.
    fn waits_for(r: &mut Read, who: &[&SigningKey]) {
        let left = r.e.opening(r.channel).expect("it still waits");
        assert_eq!(left.outside, who.iter().map(|w| w.public()).collect());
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
        assert!(r.e.openings.let_in(channel, &eve.public()));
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
        let bob = SigningKey::generate();
        r.admit(&bob);
        // Letting in somebody else says nothing of them either.
        r.write(&by, sight(r.channel, member(&bob), true), None);
        waits_for(&mut r, &[&mallory, &eve]);
        assert!(!r.e.openings.let_in(r.channel, &bob.public()));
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
        assert!(!r.e.openings.let_in(channel, &eve.public()));
        r.e = Engine::restore(&r.e.snapshot(), "chat.example").unwrap();
        // Out of that again, she still sees it as Mallory let her in.
        let clear = sets(
            channel,
            readers.clone(),
            Permissions::NONE,
            Permissions::NONE,
        );
        r.write(&by, clear, None);
        assert_eq!(r.e.opening(channel).unwrap().outside, [eve.public()].into());
        // The same once the role is taken from her.
        r.write(&by, sight(channel, readers, true), None);
        assert_eq!(r.e.opening(channel), None);
        gives(&mut r, &by, &eve, vec![]);
        assert_eq!(r.e.opening(channel).unwrap().outside, [eve.public()].into());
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
        let (channel, eve, dana) = (r.channel, SigningKey::generate(), SigningKey::generate());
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
        let (channel, dana) = (r.channel, SigningKey::generate());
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
        let (channel, dana) = (r.channel, SigningKey::generate());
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
            member: mallory.public().to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::Kick(kick), None);
        assert_eq!(r.e.opening(channel), None);
    }

    #[test]
    fn a_channel_waits_while_anyone_let_in_sees_it_and_again_once_one_is_back() {
        let (mut r, by, mallory) = private();
        let (channel, eve) = (r.channel, SigningKey::generate());
        r.admit(&eve);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        says(&mut r, "secret");
        // By the rules, as Mallory sees it now.
        r.write(&mallory, sight(channel, member(&eve), true), None);
        r.write(&mallory, Change::Leave(pb::Leave {}), None);
        assert!(r.e.opening(channel).is_some());
        assert!(r.e.openings.let_in(channel, &eve.public()));
        assert!(r.send_queued(99).is_none());
        let entry = r.signed(&eve, Change::Leave(pb::Leave {}), None);
        assert!(r.e.take_entry(&entry).contains(&channel));
        assert_eq!(r.e.opening(channel), None);
        r.join(&eve);
        assert!(r.e.opening(channel).is_some());

        // Whoever comes by someone entitled is, and settles it as well.
        let (nina, view) = (SigningKey::generate(), Subject::Role(EVERYONE));
        r.admit(&nina);
        let role = Change::CreateRole(pb::CreateRole {
            name: "Lead".into(),
            permissions: Permissions::ADMINISTRATOR.0,
            ..Default::default()
        });
        r.write(&by, role, None);
        let given = Change::SetMemberRoles(pb::SetMemberRoles {
            member: nina.public().to_vec(),
            roles: vec![r.log().head_sequence],
        });
        r.write(&by, given, None);
        assert!(!r.e.openings.let_in(channel, &nina.public()));
        assert!(r.e.opening(channel).is_some());
        // Eve isn't whom she names.
        r.write(&nina, sight(channel, view, false), None);
        assert!(r.e.opening(channel).is_some());
        r.write(&nina, sight(channel, member(&eve), false), None);
        assert_eq!(r.e.opening(channel), None);
    }

    fn kicks(who: &SigningKey) -> Change {
        Change::Kick(pb::Kick {
            member: who.public().to_vec(),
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
            let (channel, nina) = (r.channel, SigningKey::generate());
            r.admit(&SigningKey::generate());
            // Hidden by what everyone may do, and from Mallory's role.
            let keepers = *r.log().members[&mallory.public()].roles.first().unwrap();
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
                assert_eq!(r.e.openings.channels.len(), 1);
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

    /// Whoever comes after it was over came by right.
    #[test]
    fn what_is_over_keeps_only_who_was_let_in() {
        let (mut r, by, mallory) = private();
        let (channel, bob) = (r.channel, SigningKey::generate());
        r.admit(&bob);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        r.write(&by, kicks(&mallory), None);
        let kept = &r.e.openings.channels[&channel];
        assert!(kept.entitled.is_empty() && kept.outside.is_empty());
        assert_eq!(kept.gone, [mallory.public()].into());
        let state = r.e.snapshot();
        let state = pb::ClientState::decode(state.as_slice()).unwrap();
        assert_eq!(state.openings[0].entitled.len(), 0);
        r.e = Engine::restore(&state.encode_to_vec(), "chat.example").unwrap();
        r.join(&mallory);
        let back = r.e.opening(channel).unwrap();
        assert_eq!(back.outside, [mallory.public()].into());
        assert_eq!(back.entitled, [by.public()].into());
        r.write(&by, kicks(&mallory), None);
        assert_eq!(r.e.opening(channel), None);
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
        let (channel, now) = (r.channel, r.e.now_ms);
        says(&mut r, "before");
        r.send_queued(9).unwrap();
        r.accept(7, now / 1_000);
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        says(&mut r, "one");
        says(&mut r, "two");
        let head = r.log().head_sequence;
        assert!(r.send_queued(head).is_none());
        let named = [(7, [1; 16])];
        r.e.delete_message(channel, &named, None, crate::Signing::IfNeeded, now);
        let queued = &mut r.e.channels.get_mut(&channel).unwrap().outbox;
        if let Some(Outgoing::Text(deletion)) = queued.back_mut() {
            deletion.signed = true;
        }
        queued.push_back(Outgoing::Control(pb::Content::default()));
        r.e.pass_waiting(channel);
        let bodies = |r: &Read| -> Vec<String> {
            let queued = r.e.channels[&channel].outbox.iter();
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
    fn a_restart_judges_only_what_came_since() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        let first = r.e.opening(channel).unwrap().clone();
        let head = r.log().head_sequence;
        let mut state = pb::ClientState::decode(r.e.snapshot().as_slice()).unwrap();
        assert_eq!(state.judged_to, head + 1);
        // What is kept counts, not the log again.
        state.openings[0].sequence = 1;
        let restored = |state: &pb::ClientState| {
            Engine::restore(&state.encode_to_vec(), "chat.example").unwrap()
        };
        assert_eq!(restored(&state).opening(channel).unwrap().sequence, 1);
        state.openings[0].sequence = first.sequence;
        assert_eq!(restored(&state).opening(channel), Some(&first));
        // A log further on than the state is judged from there.
        let entry = r.signed(&by, sight(channel, member(&mallory), false), None);
        state.log.push(entry);
        assert_eq!(restored(&state).opening(channel), None);
        // What can't be read is judged again.
        state.log.pop();
        state.openings[0].by = vec![1];
        assert_eq!(restored(&state).opening(channel), Some(&first));
    }

    #[test]
    fn what_was_opened_before_this_app_judged_is_left_alone() {
        let (mut r, _, mallory) = private();
        let (channel, head) = (r.channel, r.log().head_sequence);
        r.e.openings.judges_from = head + 2;
        r.write(&mallory, sight(channel, member(&mallory), true), None);
        assert_eq!(r.e.opening(channel), None);
        // Nor does knowing the log further move where it began.
        r.e.openings.start(head + 9);
        assert_eq!(r.e.openings.judges_from, head + 2);
    }
}
