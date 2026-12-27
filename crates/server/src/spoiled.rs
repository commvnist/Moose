//! Commits that break a channel's encryption. The server orders commits it
//! can't read, so a member whose changed app makes ones nobody can follow
//! would have the group replaced each time, and keep a channel silent. An
//! app that finds a commit wrong for everybody says so (`CommitRefused`).
//! Once most of the people there who are online did, it counts against the
//! commit's author, and after [`STRIKES`] of those within a day that
//! member's devices change the group no more for the rest of it. They read
//! and send on; the others change the group.
//!
//! It takes a majority, and at least two people, so nobody can have another
//! stopped alone. Who may remove people or manage the community is never
//! stopped, nor is anyone while nobody else online could change the group. A
//! refusal counts only while whoever made it is a member, and is taken back
//! when their account here is suspended or deleted.
//!
//! Starting a group again leaves no commit to refuse: whoever starts one that
//! lets nobody in, again and again, is held to [`STARTS`] a day in each group, under the same
//! exceptions.
//!
//! All of it is in memory, in each process apart, and forgotten by a restart.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::time::Instant;

use moose_core::community::Community;
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1::{self as pb, ErrorCode};

use crate::community::{CommunityService, Failure};
use crate::error::{ApiError, ServerError};
use crate::identity::Session;
use crate::limits::Limiter;

/// So many commits of one member that most refused, within [`DAY`], end
/// their changes to that group.
pub const STRIKES: usize = 3;
/// How often a member may start one group again within [`DAY`].
pub const STARTS: usize = 20;
/// The least people whose refusals count.
const PEOPLE: usize = 2;
const DAY: u64 = 24 * 60 * 60;
/// How long after another group took its place a commit is still refused:
/// the first who finds it wrong starts that one at once.
const REPLACED_SECONDS: u64 = 120;
/// Refusals each device may send an hour, over all groups of a space.
const REFUSALS_PER_HOUR: f64 = 30.0;
/// Groups remembered at once; past it the one untouched for longest goes.
const GROUPS: usize = 4096;

/// A commit and who refused it.
struct Commit {
    epoch: u64,
    by: PublicKey,
    at: u64,
    /// It starts the group again.
    starts: bool,
    refused: BTreeSet<PublicKey>,
    /// Someone said it is wrong in itself, not just unreadable to them.
    wrong: bool,
    /// It counts among its author's strikes.
    struck: bool,
}

/// A commit most people refused.
struct Strike {
    epoch: u64,
    at: u64,
    refused: BTreeSet<PublicKey>,
    /// How many people were online there, but for its author.
    online: usize,
    /// The author's first unreadable one: what an app makes too whose group
    /// went another way, as after a restore. It counts for nothing.
    forgiven: bool,
}

impl Strike {
    fn stands(&self, now: u64, counts: &impl Fn(&PublicKey) -> bool) -> bool {
        !self.forgiven
            && now < self.at + DAY
            && enough(
                self.refused.iter().filter(|p| counts(p)).count(),
                self.online,
            )
    }
}

fn enough(refused: usize, online: usize) -> bool {
    refused >= PEOPLE && refused * 2 > online
}

#[derive(Default)]
struct Group {
    last: Option<Commit>,
    /// The one before, where `last` started the group again.
    replaced: Option<Commit>,
    strikes: HashMap<PublicKey, Vec<Strike>>,
    starts: HashMap<PublicKey, Vec<u64>>,
    touched: u64,
}

impl Group {
    fn forget(&mut self, now: u64) {
        self.strikes.retain(|_, all| {
            all.retain(|s| now < s.at + DAY);
            !all.is_empty()
        });
        self.starts.retain(|_, all| {
            all.retain(|at| now < at + DAY);
            !all.is_empty()
        });
    }
}

/// What this process remembers, by space and group.
pub struct Spoiled {
    groups: Mutex<HashMap<(u64, u64), Group>>,
    refusals: Limiter<(u64, PublicKey)>,
}

impl Default for Spoiled {
    fn default() -> Self {
        Self {
            groups: Mutex::default(),
            refusals: Limiter::new(REFUSALS_PER_HOUR / 3600.0, REFUSALS_PER_HOUR),
        }
    }
}

impl Spoiled {
    /// `by`'s commit to `group` at `epoch` was stored.
    pub(crate) fn ordered(
        &self,
        of: (u64, u64),
        epoch: u64,
        by: PublicKey,
        starts: bool,
        now: u64,
    ) {
        let mut groups = self.groups.lock().expect("spoiled lock");
        if groups.len() >= GROUPS && !groups.contains_key(&of) {
            let oldest = groups
                .iter()
                .min_by_key(|(_, g)| g.touched)
                .map(|(k, _)| *k);
            oldest.map(|k| groups.remove(&k));
        }
        let group = groups.entry(of).or_default();
        group.touched = now;
        group.forget(now);
        let before = group.last.replace(Commit {
            epoch,
            by,
            at: now,
            starts,
            refused: BTreeSet::new(),
            wrong: false,
            struck: false,
        });
        group.replaced = before.filter(|b| starts && !b.starts);
        // The first of a channel's groups replaces none.
        if starts && epoch > 0 {
            let all = group.starts.entry(by).or_default();
            all.push(now);
            let more = all.len().saturating_sub(STARTS);
            all.drain(..more);
        }
    }

    /// `who` refuses the commit at `epoch`, of which `online` people beside
    /// its author could: false where it isn't one to refuse any more.
    fn refuse(
        &self,
        of: (u64, u64),
        epoch: u64,
        who: PublicKey,
        unreadable: bool,
        now: u64,
        online: impl Fn(&PublicKey, u64) -> Option<usize>,
    ) -> bool {
        let mut groups = self.groups.lock().expect("spoiled lock");
        let Some(group) = groups.get_mut(&of) else {
            return false;
        };
        let last = group
            .last
            .as_mut()
            .filter(|c| c.epoch == epoch && !c.starts);
        let replaced = group.replaced.as_mut();
        let late = replaced.filter(|c| c.epoch == epoch && now <= c.at + REPLACED_SECONDS);
        let Some(commit) = last.or(late).filter(|c| c.by != who) else {
            return false;
        };
        let Some(online) = online(&commit.by, commit.at) else {
            return false;
        };
        commit.refused.insert(who);
        commit.wrong |= !unreadable;
        let strikes = group.strikes.entry(commit.by).or_default();
        if commit.struck {
            if let Some(strike) = strikes.iter_mut().find(|s| s.epoch == epoch) {
                strike.refused.insert(who);
            }
        } else if enough(commit.refused.len(), online) {
            commit.struck = true;
            strikes.push(Strike {
                epoch,
                at: now,
                refused: commit.refused.clone(),
                online,
                forgiven: !commit.wrong && strikes.iter().all(|s| !s.forgiven),
            });
            let more = strikes.len().saturating_sub(4 * STRIKES);
            strikes.drain(..more);
            tracing::info!(
                group = of.1,
                epoch,
                "most members online refused a change to a channel's encryption"
            );
        }
        group.touched = now;
        true
    }

    /// Whether `who` broke the group, or started it again, too often of late.
    /// `counts`: whose refusals still do.
    fn stopped(
        &self,
        of: (u64, u64),
        who: &PublicKey,
        starts: bool,
        now: u64,
        counts: impl Fn(&PublicKey) -> bool,
    ) -> bool {
        let groups = self.groups.lock().expect("spoiled lock");
        let Some(group) = groups.get(&of) else {
            return false;
        };
        let strikes = group.strikes.get(who).into_iter().flatten();
        let started = group.starts.get(who).into_iter().flatten();
        strikes.filter(|s| s.stands(now, &counts)).count() >= STRIKES
            || starts && started.filter(|at| now < **at + DAY).count() >= STARTS
    }

    /// Takes back every refusal of `identity`, whose account here ended.
    pub(crate) fn withdraw(&self, identity: &PublicKey) {
        let mut groups = self.groups.lock().expect("spoiled lock");
        for group in groups.values_mut() {
            for strike in group.strikes.values_mut().flatten() {
                strike.refused.remove(identity);
            }
            for commit in group.last.iter_mut().chain(&mut group.replaced) {
                commit.refused.remove(identity);
            }
        }
    }

    /// How many strikes each member has, by space and group: for tests.
    pub fn strikes(&self) -> Vec<((u64, u64), PublicKey, usize)> {
        let groups = self.groups.lock().expect("spoiled lock");
        let of = |all: &Vec<Strike>| all.iter().filter(|s| !s.forgiven).count();
        let all = groups
            .iter()
            .flat_map(|(at, g)| g.strikes.iter().map(move |(who, all)| (*at, *who, of(all))));
        all.filter(|(.., n)| *n > 0).collect()
    }
}

/// Whether they may remove people or manage the community: never stopped.
fn manages(c: &Community, who: &PublicKey) -> bool {
    let any = Permissions::KICK_MEMBERS
        .union(Permissions::BAN_MEMBERS)
        .union(Permissions::MANAGE_SERVER);
    c.base_permissions(who).intersects(any)
}

impl Spoiled {
    /// Whether the others are to go first in changing `group`: a removal's
    /// new key never waits for someone who may not make it.
    pub(crate) fn goes_last(
        &self,
        of: (u64, u64),
        who: &PublicKey,
        c: &Community,
        now: u64,
    ) -> bool {
        self.stopped(of, who, false, now, |p| c.is_member(p)) && !manages(c, who)
    }
}

impl crate::delivery::Delivery {
    /// Whether `who` may not change `group` for now: their changes broke it,
    /// or they started it again, too often within a day.
    pub(crate) async fn is_stopped(
        &self,
        community: &CommunityService,
        group: u64,
        who: &PublicKey,
        starts: bool,
        now: u64,
    ) -> bool {
        let of = (community.space(), group);
        // Before the costlier questions: hardly anyone ever is.
        if !self.events.spoiled.stopped(of, who, starts, now, |_| true) {
            return false;
        }
        let Some(view) = community.group(group) else {
            return false;
        };
        let online = self.people_online(community, &view);
        let stopped = community.inspect(|c| {
            let sends = |p: &PublicKey| {
                let may = |ch: &u64| {
                    c.channel_permissions(p, *ch, now)
                        .contains(Permissions::SEND_MESSAGES)
                };
                view.channels.iter().any(may)
            };
            !manages(c, who)
                && online.iter().any(|p| p != who && sends(p))
                && self
                    .events
                    .spoiled
                    .stopped(of, who, starts, now, |p| c.is_member(p))
        });
        stopped.await.unwrap_or(false)
    }

    /// The people with a device connected here that reads in the group.
    fn people_online(
        &self,
        community: &CommunityService,
        view: &crate::community::GroupView,
    ) -> BTreeSet<PublicKey> {
        let readers = view.readers.devices.iter();
        readers
            .filter(|(device, _)| self.events.is_connected(community.space(), device))
            .map(|(_, owner)| *owner)
            .collect()
    }

    /// The asking device can't go on with the commit it names, which is wrong
    /// for everybody. Taken only from one whose log is this server's, and that
    /// followed the group up to that very commit: after a restore, apps may
    /// hold a group that went another way.
    pub async fn commit_refused(
        &self,
        community: &CommunityService,
        session: &Session,
        r: &pb::CommitRefused,
        now: u64,
    ) -> Result<(), Failure> {
        community.catch_up().await?;
        let not_that = || {
            Failure::from(ApiError::new(
                ErrorCode::NotFound,
                "That isn't the group's last change, or your app didn't follow it up to there.",
            ))
        };
        let view = community.group(r.group).ok_or_else(not_that)?;
        if view.readers.devices.get(&session.device) != Some(&session.identity) {
            return Err(ApiError::not_permitted().into());
        }
        let key = (community.space(), session.device);
        self.events
            .spoiled
            .refusals
            .take(&key, Instant::now())
            .map_err(|wait| {
                ApiError::new(
                    ErrorCode::RateLimited,
                    format!("Slow down. Try again {}.", moose_core::wait::after(wait)),
                )
            })?;
        let before = r.epoch.checked_sub(1).ok_or_else(not_that)?;
        let same: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM group_commits
                     WHERE space = $1 AND channel = $2 AND epoch = $3 AND sha256(commit) = $5)
                 AND EXISTS (SELECT 1 FROM governance_log
                     WHERE space = $1 AND sequence = $4 AND hash = $6)
                 AND EXISTS (SELECT 1 FROM group_commits
                     WHERE space = $1 AND channel = $2 AND epoch = $3 + 1 AND head_sequence <= $4)",
        )
        .bind(i64::try_from(community.space()).unwrap_or(i64::MAX))
        .bind(i64::try_from(r.group).unwrap_or(i64::MAX))
        .bind(i64::try_from(before).unwrap_or(i64::MAX))
        .bind(i64::try_from(r.head_sequence).unwrap_or(i64::MAX))
        .bind(&r.before)
        .bind(&r.head_hash)
        .fetch_one(&self.pool)
        .await
        .map_err(ServerError::from)?;
        if !same {
            return Err(not_that());
        }
        let people = self.people_online(community, &view);
        let taken = community
            .inspect(|c| {
                let of = (community.space(), r.group);
                self.events.spoiled.refuse(
                    of,
                    r.epoch,
                    session.identity,
                    r.unreadable,
                    now,
                    |by, at| {
                        // Who joined since was in no group before it.
                        let was =
                            |p: &PublicKey| c.members.get(p).is_some_and(|m| m.joined_at <= at);
                        was(&session.identity)
                            .then(|| people.iter().filter(|p| *p != by && was(p)).count())
                    },
                )
            })
            .await;
        if taken != Some(true) {
            return Err(not_that());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moose_core::keys::SigningKey;

    const AT: (u64, u64) = (0, 7);

    fn people<const N: usize>() -> [PublicKey; N] {
        std::array::from_fn(|_| SigningKey::generate().public())
    }

    /// `by` changes the group at `epoch`, and `who` of four online refuse it.
    fn broken(
        s: &Spoiled,
        epoch: u64,
        by: PublicKey,
        who: &[PublicKey],
        unreadable: bool,
        now: u64,
    ) {
        s.ordered(AT, epoch, by, false, now);
        for &p in who {
            assert!(s.refuse(AT, epoch, p, unreadable, now, |_, _| Some(4)));
        }
    }

    fn stopped(s: &Spoiled, who: &PublicKey, now: u64) -> bool {
        s.stopped(AT, who, false, now, |_| true)
    }

    #[test]
    fn three_refused_changes_within_a_day_stop_a_member_until_the_day_is_over() {
        let (s, [bad, a, b, c]) = (Spoiled::default(), people());
        for n in 0..3 {
            assert!(!stopped(&s, &bad, 100 * n));
            broken(&s, n, bad, &[a, b, c], false, 100 * n);
        }
        assert!(stopped(&s, &bad, 300));
        assert!(
            !s.stopped((0, 8), &bad, false, 300, |_| true),
            "another group"
        );
        assert!(!stopped(&s, &a, 300));
        assert!(stopped(&s, &bad, DAY - 1));
        assert!(!stopped(&s, &bad, DAY));
    }

    #[test]
    fn a_first_unreadable_change_counts_for_nothing_but_one_that_is_wrong_does() {
        let (s, [bad, a, b, c]) = (Spoiled::default(), people());
        for n in 0..3 {
            broken(&s, n, bad, &[a, b, c], true, n);
        }
        assert_eq!(s.strikes(), [(AT, bad, 2)]);
        assert!(!stopped(&s, &bad, 5));
        broken(&s, 3, bad, &[a, b, c], true, 3);
        assert!(stopped(&s, &bad, 5));
        // One that a restore left behind has one such change, and no more.
        broken(&s, 4, a, &[b, c, bad], true, 4);
        assert!(s.strikes().iter().all(|(_, who, _)| *who == bad));
    }

    #[test]
    fn a_block_ends_once_those_who_still_count_are_no_majority() {
        let (s, [bad, a, b, c]) = (Spoiled::default(), people());
        for n in 0..3 {
            broken(&s, n, bad, &[a, b, c], false, n);
        }
        assert!(stopped(&s, &bad, 5));
        assert!(
            !s.stopped(AT, &bad, false, 5, |p| *p != c),
            "c is no member"
        );
        s.withdraw(&a);
        assert!(!stopped(&s, &bad, 5));
    }

    #[test]
    fn a_change_is_refused_until_shortly_after_another_group_took_its_place() {
        let (s, [bad, a, b, c]) = (Spoiled::default(), people());
        let refuse = |who, epoch, now| s.refuse(AT, epoch, who, false, now, |_, _| Some(3));
        s.ordered(AT, 4, bad, false, 0);
        assert!(refuse(a, 4, 0));
        s.ordered(AT, 5, a, true, 1);
        assert!(!refuse(b, 5, 2), "a new group is no change of one");
        assert!(refuse(b, 4, REPLACED_SECONDS + 1));
        assert!(!refuse(c, 4, REPLACED_SECONDS + 2));
        assert_eq!(s.strikes(), [(AT, bad, 1)]);
        s.ordered(AT, 6, a, false, 3);
        assert!(!refuse(c, 4, 3));
    }

    #[test]
    fn who_starts_a_group_again_and_again_starts_it_no_more_that_day() {
        let (s, [bad, a]) = (Spoiled::default(), people());
        for n in 0..STARTS as u64 {
            assert!(!s.stopped(AT, &bad, true, n, |_| true));
            s.ordered(AT, n + 1, bad, true, n);
        }
        assert!(s.stopped(AT, &bad, true, 50, |_| true));
        assert!(
            !s.stopped(AT, &bad, false, 50, |_| true),
            "changes it as any other"
        );
        assert!(!s.stopped(AT, &a, true, 50, |_| true));
        assert!(!s.stopped(AT, &bad, true, DAY + 50, |_| true));
    }

    #[test]
    fn no_more_groups_are_remembered_than_fit() {
        let (s, [who]) = (Spoiled::default(), people());
        for n in 0..GROUPS as u64 + 10 {
            s.ordered((0, n), 1, who, false, n);
        }
        let groups = s.groups.lock().unwrap();
        assert_eq!(groups.len(), GROUPS);
        assert!(!groups.contains_key(&(0, 0)) && groups.contains_key(&(0, GROUPS as u64)));
    }
}
