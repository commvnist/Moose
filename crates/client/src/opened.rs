//! Channels an entry opened against the rules for new entries.
//!
//! A server that keeps the rules refuses such an entry, but one that
//! doesn't can give it to every app, and a replay takes it, or members would
//! part. So each app also judges the entries that came since it first could:
//! where one opened a channel, what this person writes there waits until
//! someone who saw the channel before sets who sees it, whoever came in is
//! out again, or the person sends anyway; and those let in get no keys.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{Community, Id};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::{self as pb, Signed, set_overwrite::Target};

use crate::{Engine, Event, Outgoing};

/// How a channel was opened against the rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    /// Who did it.
    pub by: PublicKey,
    /// The entry that did.
    pub sequence: u64,
    /// Who saw the channel before.
    before: BTreeSet<PublicKey>,
    /// Who it let in.
    came: BTreeSet<PublicKey>,
}

#[derive(Default)]
pub(crate) struct Openings {
    /// The log sequence from which entries are judged; 0: none yet.
    pub(crate) judges_from: u64,
    channels: BTreeMap<Id, Opening>,
    /// For each channel, the newest entry the person sent anyway after.
    anyway: BTreeMap<Id, u64>,
}

impl Openings {
    pub(crate) fn restored(judges_from: u64, anyway: &[pb::OpenedAnyway]) -> Self {
        Self {
            judges_from,
            channels: BTreeMap::new(),
            anyway: anyway.iter().map(|o| (o.channel, o.sequence)).collect(),
        }
    }

    pub(crate) fn saved(&self) -> Vec<pb::OpenedAnyway> {
        let anyway = self.anyway.iter();
        anyway
            .map(|(&channel, &sequence)| pb::OpenedAnyway { channel, sequence })
            .collect()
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
        opening.filter(|o| o.sequence > anyway)
    }

    /// Whether `member` is in `channel` only by such an opening.
    pub(crate) fn let_in(&self, channel: Id, member: &PublicKey) -> bool {
        self.of(channel).is_some_and(|o| !o.before.contains(member))
    }
}

/// Who sees `channel` at `now`.
fn viewers(c: &Community, channel: Id, now: u64) -> BTreeSet<PublicKey> {
    let members = c.members.keys().copied();
    members
        .filter(|m| {
            let permissions = c.channel_permissions(m, channel, now);
            permissions.contains(Permissions::VIEW_CHANNEL)
        })
        .collect()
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
    /// Judges `entry`, the next of the log, before it is applied: the
    /// channels it opens against the rules, with who sees each now.
    pub(crate) fn judge_opening(
        &self,
        sequence: u64,
        entry: &Signed,
    ) -> Vec<(Id, BTreeSet<PublicKey>)> {
        let from = self.openings.judges_from;
        let Some(c) = self.community.as_ref().filter(|_| from != 0) else {
            return Vec::new();
        };
        if sequence < from {
            return Vec::new();
        }
        let opened = c.opened_against_rules(entry).into_iter();
        opened
            .map(|channel| (channel, viewers(c, channel, c.head_time)))
            .collect()
    }

    /// After an entry: those channels wait from here on. Answers those that
    /// no longer do.
    pub(crate) fn openings_after(
        &mut self,
        entry: &pb::CommunityEntry,
        opened: Vec<(Id, BTreeSet<PublicKey>)>,
    ) -> Vec<Id> {
        if opened.is_empty() && self.openings.channels.is_empty() {
            return Vec::new();
        }
        let (Some(c), Some(change)) = (&self.community, &entry.change) else {
            return Vec::new();
        };
        let Ok(author) = PublicKey::from_bytes(&entry.author) else {
            return Vec::new();
        };
        let now = c.head_time;
        let mut settled = Vec::new();
        for (&channel, opening) in &self.openings.channels {
            let entitled = opening.before.contains(&author)
                || c.acts_as_owner(&author)
                || c.base_permissions(&author)
                    .contains(Permissions::ADMINISTRATOR);
            let sees = |m: &PublicKey| {
                let permissions = c.channel_permissions(m, channel, now);
                permissions.contains(Permissions::VIEW_CHANNEL)
            };
            if !c.channels.contains_key(&channel)
                || entitled && sets_access(c, change, channel)
                || !opening.came.is_empty() && !opening.came.iter().any(sees)
            {
                settled.push(channel);
            }
        }
        // One this very entry opens stays.
        settled.retain(|channel| opened.iter().all(|(id, _)| id != channel));
        for channel in &settled {
            self.openings.channels.remove(channel);
            self.openings.anyway.remove(channel);
        }
        for (channel, mut before) in opened {
            // Whoever an earlier one let in hasn't seen it by right since.
            if let Some(earlier) = self.openings.of(channel) {
                before.retain(|m| earlier.before.contains(m));
            }
            let sees = viewers(c, channel, now);
            let opening = Opening {
                by: author,
                sequence: entry.sequence,
                came: sees.difference(&before).copied().collect(),
                before,
            };
            self.openings.channels.insert(channel, opening);
        }
        settled
    }

    /// Whether `next`, queued in `channel`, waits for the person: words
    /// they wrote. A deletion takes words away, and the rest carries none.
    pub(crate) fn waits_for_person(&self, channel: Id, next: &Outgoing) -> bool {
        matches!(next, Outgoing::Text(text) if text.deletes.is_empty())
            && self.openings.of(channel).is_some()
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
        assert!(opened.came.contains(&bob.public()));
        assert!(r.e.openings.let_in(channel, &bob.public()));
        assert!(!r.e.openings.let_in(channel, &by.public()));
        says(&mut r, "secret");
        let entry = r.signed(&by, sight(channel, everyone, true), None);
        // What waited there goes on.
        assert!(r.e.take_entry(&entry).contains(&channel));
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
